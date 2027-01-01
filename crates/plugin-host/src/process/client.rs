//! The app's side of a plugin process.

use std::cell::Cell;
use std::collections::VecDeque;
use std::io::{self, Read};
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, mpsc};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};
use std::{env, fmt, pin};

use futures_channel::oneshot;
use moss_audio_engine::AudioProcessor;
#[cfg(target_os = "macos")]
use objc2::MainThreadMarker;
#[cfg(target_os = "macos")]
use objc2_app_kit::{NSApplication, NSRunningApplication};

use super::executable;
use super::protocol::{self, Reply, ReplyLength, Request};
use super::remote::{RemoteProcessor, Timing, TimingCounters};
use super::shared_memory::{QUIT, SENDS_NOTES, SharedMemory, TAKES_NOTES};
use super::{CLOSING_TIME, KeyPress, Socket, VARIABLE};
use crate::parameters::normalized;
use crate::state::State;
use crate::{AudioConfig, Format, MAX_PARAMETERS, ParameterInfo, PluginInfo, TimedEdit};

const OFFLINE_TIMEOUT: Duration = Duration::from_secs(20);

/// A plugin counts as hanging after this time without a sign of life.
const PATIENCE: Duration = Duration::from_secs(3);

/// How often to look whether a silent process is still there.
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// Why a request was not fulfilled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginError {
    /// No process could be started for the plugin.
    NotStarted(String),
    /// Moss kept the plugin from running. It is not the plugin's fault. Contains why.
    NotAllowed(String),
    /// The plugin is running, but refused. Contains why.
    Refused(String),
    /// The process has ended. Contains how.
    Ended(String),
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PluginError::NotStarted(why) => write!(f, "cannot start a plugin process: {why}"),
            PluginError::NotAllowed(why) | PluginError::Refused(why) => f.write_str(why),
            PluginError::Ended(how) => write!(f, "the plugin {how}"),
        }
    }
}

impl std::error::Error for PluginError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Health {
    Running,
    /// The plugin has not reacted for a few seconds. It may recover.
    NotResponding,
    /// The process has crashed or was stopped. Contains how.
    Ended(String),
}

/// A plugin in a process of its own.
///
/// No method here waits for the plugin. Requests are sent at once; their futures
/// only wait for the reply, on any executor, and need not be polled for the
/// request to be fulfilled.
///
/// Dropping it closes the plugin, as soon as its audio processor is gone too.
pub struct PluginProcess {
    info: PluginInfo,
    output_names: Vec<String>,
    link: Arc<Link>,
    main_thread: Watch,
    audio_thread: Watch,
    flush: Watch,
}

impl PluginProcess {
    /// Starts a process and loads a plugin there. Dropping the future cancels
    /// that.
    ///
    /// The program is started again for this, so its `main` must begin with
    /// [`run_child_if_requested`](crate::run_child_if_requested).
    pub async fn load(
        info: &PluginInfo,
        config: AudioConfig,
    ) -> Result<(Self, Box<dyn AudioProcessor>), PluginError> {
        Self::load_routed(info, config, false, false).await
    }

    /// Loads a separate instance for a bounce. Use its processor on a render
    /// thread only. It waits up to 20 seconds per block regardless of the
    /// callback deadline. Discard the render if `timing().late` or
    /// `timing().refused` is nonzero.
    pub async fn load_offline(
        info: &PluginInfo,
        config: AudioConfig,
    ) -> Result<(Self, Box<dyn AudioProcessor>), PluginError> {
        Self::load_routed(info, config, true, false).await
    }

    pub async fn load_routed(
        info: &PluginInfo,
        config: AudioConfig,
        offline: bool,
        side_chain: bool,
    ) -> Result<(Self, Box<dyn AudioProcessor>), PluginError> {
        Self::load_with_outputs(info, config, offline, side_chain, 0).await
    }

    pub async fn load_with_outputs(
        info: &PluginInfo,
        config: AudioConfig,
        offline: bool,
        side_chain: bool,
        outputs: u16,
    ) -> Result<(Self, Box<dyn AudioProcessor>), PluginError> {
        Self::open(info, config, offline, side_chain, outputs, None).await
    }

    pub(crate) async fn open(
        info: &PluginInfo,
        config: AudioConfig,
        offline: bool,
        side_chain: bool,
        outputs: u16,
        stderr: Option<std::process::Stdio>,
    ) -> Result<(Self, Box<dyn AudioProcessor>), PluginError> {
        #[cfg(target_os = "linux")]
        unavailable()?;
        let link = Link::start(info.id.format, outputs, stderr).map_err(|error| {
            match crate::file_limit_message(&error) {
                Some(why) => PluginError::NotAllowed(why.into()),
                None => PluginError::NotStarted(error.to_string()),
            }
        })?;
        let link = Arc::new(link);
        link.process
            .shared
            .side_chain
            .store(side_chain.into(), Ordering::Release);
        let names = link
            .request(Request::Load(info.clone(), config, offline))
            .await?;
        let processor = RemoteProcessor::new(link.clone(), offline.then_some(OFFLINE_TIMEOUT));
        let this = Self {
            info: info.clone(),
            output_names: String::from_utf8_lossy(&names)
                .lines()
                .take(16)
                .map(str::to_owned)
                .collect(),
            link,
            main_thread: Watch::default(),
            audio_thread: Watch::default(),
            flush: Watch::default(),
        };
        Ok((this, Box::new(processor)))
    }

    pub fn output_names(&self) -> &[String] {
        &self.output_names
    }

    pub fn has_side_chain(&self) -> bool {
        self.link
            .process
            .shared
            .has_side_chain
            .load(Ordering::Acquire)
            != 0
    }

    /// Whether it has an input for notes. As an effect it then hears those of the
    /// track.
    pub fn takes_notes(&self) -> bool {
        self.has_note_port(TAKES_NOTES)
    }

    /// Whether it has an output for notes, which the effects behind it hear.
    pub fn sends_notes(&self) -> bool {
        self.has_note_port(SENDS_NOTES)
    }

    fn has_note_port(&self, port: u32) -> bool {
        let ports = &self.link.process.shared.note_ports;
        ports.load(Ordering::Acquire) & port != 0
    }

    pub fn info(&self) -> &PluginInfo {
        &self.info
    }

    /// The latest delay reported by the plugin, in frames. Bound it before
    /// using it to size a buffer, as a broken plugin can report any number.
    pub fn latency(&self) -> u32 {
        self.link.process.shared.latency.load(Ordering::Acquire)
    }

    /// The reported tail after input stops, in samples at the project rate.
    pub fn tail_frames(&self) -> u32 {
        self.link.process.shared.tail.load(Ordering::Acquire)
    }

    /// The process id, for example to look at it with other tools.
    pub fn id(&self) -> u32 {
        self.link.process.child().id()
    }

    /// Call regularly: a plugin that hangs is only noticed between two calls.
    pub fn health(&self) -> Health {
        let process = &self.link.process;
        if let Some(how) = process.ended.get() {
            return Health::Ended(how.clone());
        }
        let shared = &process.shared;
        let heartbeat = shared.heartbeat.load(Ordering::Relaxed);
        let setting = shared.setting.load(Ordering::Relaxed);
        let unfinished = if !shared.is_idle() {
            Some(shared.finished())
        } else {
            (setting != 0).then_some(setting)
        };
        let flush = shared.flush.load(Ordering::Relaxed);
        let flush = (flush % 2 == 1).then_some(flush);
        // All have to look every time.
        if self.main_thread.is_stuck(Some(heartbeat))
            | self.audio_thread.is_stuck(unfinished)
            | self.flush.is_stuck(flush)
        {
            Health::NotResponding
        } else {
            Health::Running
        }
    }

    pub(crate) fn finish_check(&self, deadline: Instant) -> Result<(), String> {
        self.link.close();
        loop {
            if let Some(status) = self
                .link
                .process
                .child()
                .try_wait()
                .map_err(|e| e.to_string())?
            {
                return if status.success() {
                    Ok(())
                } else {
                    Err(status.to_string())
                };
            }
            if Instant::now() >= deadline {
                self.kill();
                return Err("Timed out".into());
            }
            thread::sleep(Duration::from_millis(2));
        }
    }

    pub(crate) fn block_nanos(&self) -> u64 {
        self.link
            .process
            .shared
            .plugin_nanos
            .load(Ordering::Relaxed)
    }

    pub fn timing(&self) -> Timing {
        self.link.process.timing.read()
    }

    /// Not all edits are reported, so closing the editor also counts as one.
    pub fn changes(&self) -> u32 {
        let shared = &self.link.process.shared;
        shared
            .changes
            .load(Ordering::Relaxed)
            .wrapping_add(shared.editor_closes.load(Ordering::Relaxed))
    }

    /// Whether the user pressed Cmd-Q in a window of the plugin since the last
    /// call.
    pub fn take_quit_request(&self) -> bool {
        let process = &self.link.process;
        process.shared.quit_requested.swap(0, Ordering::Relaxed) == QUIT && self.is_live()
    }

    /// Drains unused editor shortcuts in order. Call from the app's event loop.
    pub fn take_keys(&self) -> Vec<KeyPress> {
        let keys = self.link.process.shared.keys.take();
        if keys.is_empty() || self.is_live() {
            keys
        } else {
            Vec::new()
        }
    }

    fn is_live(&self) -> bool {
        let process = &self.link.process;
        !process.has_ended()
            && !process.killed.load(Ordering::Relaxed)
            // The supervisor may still be reading the last reply after a crash.
            && matches!(process.child().try_wait(), Ok(None))
    }

    pub fn is_editor_open(&self) -> bool {
        self.link.process.shared.editor_open.load(Ordering::Relaxed) != 0
    }

    /// Opens the editor in a window of its own, or brings it to the front.
    pub fn open_editor(&self) -> impl Future<Output = Result<(), PluginError>> + use<> {
        // Only the active app can pass that on. The plugin process takes it.
        #[cfg(target_os = "macos")]
        if let Some(main_thread) = MainThreadMarker::new()
            && let Some(plugin) =
                NSRunningApplication::runningApplicationWithProcessIdentifier(self.id() as i32)
        {
            NSApplication::sharedApplication(main_thread).yieldActivationToApplication(&plugin);
        }
        let reply = self.link.request(Request::OpenEditor);
        async { reply.await.map(drop) }
    }

    pub fn close_editor(&self) -> impl Future<Output = Result<(), PluginError>> + use<> {
        let reply = self.link.request(Request::CloseEditor);
        async { reply.await.map(drop) }
    }

    /// Changes when the plugin asks to refresh parameter titles or values.
    pub fn parameter_revision(&self) -> u32 {
        self.link
            .process
            .shared
            .parameter_revision
            .load(Ordering::Acquire)
    }

    /// Editor callbacks since the last poll. A move can arrive without a touch.
    pub fn take_edits(&self) -> Vec<TimedEdit> {
        let edits = self.link.process.shared.edits.take();
        if edits.is_empty() || self.is_live() {
            edits
        } else {
            Vec::new()
        }
    }

    /// The first 20,000 parameter slots, omitting unusable or repeated ids.
    pub fn parameters(
        &self,
    ) -> impl Future<Output = Result<Vec<ParameterInfo>, PluginError>> + use<> {
        let reply = self.link.request(Request::Parameters);
        async move { protocol::decode_parameters(&reply.await?).ok_or_else(bad_parameter_reply) }
    }

    pub(crate) fn check_parameters(
        &self,
    ) -> impl Future<
        Output = Result<(Vec<ParameterInfo>, std::collections::HashSet<u32>), PluginError>,
    > + use<> {
        let reply = self.link.request(Request::Parameters);
        async move { protocol::decode_catalog(&reply.await?).ok_or_else(bad_parameter_reply) }
    }

    /// Current normalized values in request order. Unknown ids fail the request.
    pub fn parameter_values(
        &self,
        ids: &[u32],
    ) -> impl Future<Output = Result<Vec<f64>, PluginError>> + use<> {
        let count = ids.len();
        let reply =
            (count <= MAX_PARAMETERS).then(|| self.link.request(Request::Values(ids.to_vec())));
        async move {
            let bytes = reply
                .ok_or_else(|| {
                    PluginError::Refused("Request at most 20,000 parameters at once.".into())
                })?
                .await?;
            if bytes.len() != 8 * count {
                return Err(bad_parameter_reply());
            }
            bytes
                .as_chunks::<8>()
                .0
                .iter()
                .map(|bytes| protocol::decode_value(bytes))
                .collect::<Option<_>>()
                .ok_or_else(bad_parameter_reply)
        }
    }

    /// Format a normalized value using the plugin's display units.
    pub fn text_of(
        &self,
        id: u32,
        value: f64,
    ) -> impl Future<Output = Result<String, PluginError>> + use<> {
        let reply = normalized(value).map(|v| self.link.request(Request::TextOf(id, v)));
        async move {
            let bytes = reply.ok_or_else(bad_value)?.await?;
            String::from_utf8(bytes).map_err(|_| bad_parameter_reply())
        }
    }

    /// Parse display text to a normalized value using the plugin.
    pub fn value_of(
        &self,
        id: u32,
        text: &str,
    ) -> impl Future<Output = Result<f64, PluginError>> + use<> {
        let reply =
            (text.len() <= 127 * 3 && !text.contains('\0') && text.encode_utf16().count() <= 127)
                .then(|| self.link.request(Request::ValueOf(id, text.to_owned())));
        async move {
            let bytes = reply
                .ok_or_else(|| {
                    PluginError::Refused(
                        "Enter at most 127 UTF-16 units without null characters.".into(),
                    )
                })?
                .await?;
            protocol::decode_value(&bytes).ok_or_else(bad_parameter_reply)
        }
    }

    /// Edit a writable parameter. Finite values are clamped to 0..=1.
    pub fn set_parameter(
        &self,
        id: u32,
        value: f64,
    ) -> impl Future<Output = Result<(), PluginError>> + use<> {
        let reply = normalized(value).map(|v| self.link.request(Request::SetParameter(id, v)));
        async move { reply.ok_or_else(bad_value)?.await.map(drop) }
    }

    /// Asks for the plugin's settings, for [`load_state`](Self::load_state).
    ///
    /// Two saves of the same settings can differ, so do not compare the bytes.
    pub fn save_state(&self) -> impl Future<Output = Result<Vec<u8>, PluginError>> + use<> {
        let reply = self.link.request(Request::SaveState);
        let id = self.info.id;
        async move {
            let bytes = reply.await?;
            // Both the recovery copy and the user's file may depend on this reply.
            State::decode_for(&bytes, id)
                .map_err(|error| PluginError::Refused(error.to_string()))?;
            Ok(bytes)
        }
    }

    /// Restores settings saved by the same plugin, on any machine.
    ///
    /// Damaged data and data of other plugins is refused.
    pub fn load_state(
        &self,
        state: Vec<u8>,
    ) -> impl Future<Output = Result<(), PluginError>> + use<> {
        let reply = self.link.request(Request::LoadState(state));
        async { reply.await.map(drop) }
    }

    /// Keeps a way to close the connection if audio stops before the next callback.
    pub fn retirement(&self) -> RetiredPlugin {
        RetiredPlugin(Arc::downgrade(&self.link))
    }

    /// Ends the process at once. The plugin gets no chance to clean up.
    pub fn kill(&self) {
        self.link.process.kill();
    }
}

fn bad_value() -> PluginError {
    PluginError::Refused("Enter a finite parameter value between 0 and 1.".into())
}

fn bad_parameter_reply() -> PluginError {
    PluginError::Refused(
        "The plug-in returned damaged parameter data. Reload it and try again.".into(),
    )
}

/// A removed plugin may still be in the engine's queue when the stream fails.
pub struct RetiredPlugin(std::sync::Weak<Link>);

impl RetiredPlugin {
    pub fn still_in_use(&self) -> bool {
        self.0.strong_count() != 0
    }

    pub fn close(self) {
        if let Some(link) = self.0.upgrade() {
            link.close();
            // The engine may keep the sender alive even after the socket closes.
            let _ = link.requests.send(None);
        }
    }
}

impl Drop for PluginProcess {
    fn drop(&mut self) {
        // It would not react to being closed either, and its window would stay on
        // the screen meanwhile.
        if self.health() == Health::NotResponding {
            self.kill();
        } else {
            // The engine can keep the rest alive for a while.
            drop(self.close_editor());
        }
    }
}

/// Waits for a future, for programs without an executor. `None` if it is not
/// ready after `timeout`.
pub fn wait_for<T>(future: impl Future<Output = T>, timeout: Duration) -> Option<T> {
    struct Unpark(Thread);

    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    let deadline = Instant::now() + timeout;
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut future = pin::pin!(future);
    loop {
        if let Poll::Ready(result) = future.as_mut().poll(&mut Context::from_waker(&waker)) {
            return Some(result);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        thread::park_timeout(remaining);
    }
}

/// Notices when a counter stops.
struct Watch {
    seen: Cell<(Option<u32>, Instant)>,
}

impl Default for Watch {
    fn default() -> Self {
        Self {
            seen: Cell::new((None, Instant::now())),
        }
    }
}

impl Watch {
    /// Whether the counter has had the same value for longer than [`PATIENCE`].
    /// `None` stands for a counter that has no reason to change.
    fn is_stuck(&self, value: Option<u32>) -> bool {
        let (last_value, since) = self.seen.get();
        if value != last_value {
            self.seen.set((value, Instant::now()));
            return false;
        }
        value.is_some() && since.elapsed() > PATIENCE
    }
}

#[cfg(target_os = "linux")]
fn unavailable() -> Result<(), PluginError> {
    Err(PluginError::NotStarted(
        "plug-ins are not available on Linux yet".into(),
    ))
}

/// The connection to a plugin process. Dropping it closes the process.
pub struct Link {
    pub process: Arc<Process>,
    socket: Socket,
    /// Drained by a thread, because writing blocks while the plugin hangs.
    requests: mpsc::Sender<Option<Request>>,
}

impl Link {
    fn start(
        format: Format,
        outputs: u16,
        stderr: Option<std::process::Stdio>,
    ) -> io::Result<Self> {
        if env::var_os(VARIABLE).is_some() {
            // Without this check, a program that forgets the call in `main` would
            // start copies of itself without end.
            return Err(io::Error::other(
                "main() must call run_child_if_requested() first",
            ));
        }
        let (socket, theirs) = super::socket_pair()?;
        socket.set_read_timeout(Some(LOOK_INTERVAL))?;
        let mut writer = socket.try_clone()?;
        let reader = socket.try_clone()?;
        let (shared, memory) = SharedMemory::with_outputs(outputs)?;
        // Taking the place of stdin and stdout is the one way to pass on
        // descriptors that the standard library offers.
        let mut command = executable::command()?;
        command
            // A child can register process-local Audio Units before entering main's event loop.
            .env(
                VARIABLE,
                match format {
                    Format::AudioUnit => "au",
                    Format::Vst3 | Format::Clap => "1",
                },
            )
            .stdin(super::as_stdio(theirs))
            .stdout(memory)
            .stderr(stderr.unwrap_or_else(std::process::Stdio::inherit));
        let child = super::spawn(command)?;
        let process = Arc::new(Process::new(shared, child));

        let (requests, outgoing) = mpsc::channel::<Option<Request>>();
        let this = Self {
            process: process.clone(),
            socket,
            requests,
        };
        thread::Builder::new().spawn(move || {
            while let Ok(Some(request)) = outgoing.recv() {
                if request.write(&mut writer).is_err() {
                    break;
                }
            }
        })?;
        thread::Builder::new().spawn(move || process.supervise(reader))?;
        Ok(this)
    }

    fn request(
        &self,
        request: Request,
    ) -> impl Future<Output = Result<Vec<u8>, PluginError>> + use<> {
        let (sender, reply) = oneshot::channel();
        {
            // Held while sending, so that requests and replies stay in order.
            let mut pending = self.process.pending();
            // Once the process has ended, nobody would answer. Dropping the sender
            // tells the future.
            if self.process.ended.get().is_none() {
                pending.push_back((request.reply_limit(), sender));
                // Fails if the process is just ending, which is dealt with below.
                let _ = self.requests.send(Some(request));
            }
        }
        let process = self.process.clone();
        async move {
            match reply.await {
                Ok(reply) => reply.map_err(PluginError::Refused),
                Err(oneshot::Canceled) => Err(PluginError::Ended(
                    process.ended.get().cloned().unwrap_or_default(),
                )),
            }
        }
    }

    fn close(&self) {
        self.process.closed.store(true, Ordering::Relaxed);
        // Reaches the other copies of the socket too, also one that is blocked.
        // It fails if the process is gone already.
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.close();
    }
}

/// What the threads of a link share. Outlives it until the process is gone.
pub struct Process {
    pub shared: SharedMemory,
    pub timing: TimingCounters,
    child: Mutex<Child>,
    /// Who waits for the next replies, in order.
    pending: Mutex<VecDeque<(ReplyLength, oneshot::Sender<Reply>)>>,
    killed: AtomicBool,
    /// The app has closed the connection.
    closed: AtomicBool,
    /// Set when the process is gone, to a text such as "crashed (signal: 11)".
    ended: OnceLock<String>,
}

impl Process {
    fn new(shared: SharedMemory, child: Child) -> Self {
        Self {
            shared,
            child: Mutex::new(child),
            pending: Mutex::default(),
            killed: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            ended: OnceLock::new(),
            timing: TimingCounters::default(),
        }
    }

    /// Real-time safe.
    pub fn has_ended(&self) -> bool {
        self.ended.get().is_some()
    }

    fn pending(&self) -> MutexGuard<'_, VecDeque<(ReplyLength, oneshot::Sender<Reply>)>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn child(&self) -> MutexGuard<'_, Child> {
        self.child.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn kill(&self) {
        self.killed.store(true, Ordering::Relaxed);
        // Fails if it has ended by itself.
        let _ = self.child().kill();
    }

    /// Passes on replies until the process is gone.
    fn supervise(&self, socket: Socket) {
        let mut replies = Replies {
            socket,
            process: self,
            drain_until: None,
        };
        let limit = || self.pending().front().map(|(limit, _)| *limit);
        while let Ok(reply) = protocol::read_reply(&mut replies, limit) {
            let Some((_, waiting)) = self.pending().pop_front() else {
                break;
            };
            // Fails if nobody is interested any more.
            let _ = waiting.send(reply);
        }
        // A malformed reply ends the connection even if the writer is still busy.
        let _ = replies.socket.shutdown(std::net::Shutdown::Both);
        drop(replies);
        let how = self.wait_for_end();
        let mut pending = self.pending();
        let _ = self.ended.set(how);
        pending.clear();
        drop(pending);
        self.shared.wake_app();
    }

    /// Call when the socket is closed, so that the process is about to end.
    fn wait_for_end(&self) -> String {
        // The process has a time limit itself. This one is for the case that the
        // plugin has broken even that.
        let deadline = Instant::now() + CLOSING_TIME + Duration::from_secs(1);
        loop {
            let status = self.child().try_wait();
            match status {
                Ok(Some(_)) if self.killed.load(Ordering::Relaxed) => return "was stopped".into(),
                Ok(Some(_)) if self.closed.load(Ordering::Relaxed) => return "was closed".into(),
                Ok(Some(status)) => return format!("crashed ({status})"),
                // Nobody else waits for it, so this does not happen.
                Err(error) => return format!("is out of reach ({error})"),
                Ok(None) => {}
            }
            if Instant::now() >= deadline {
                let _ = self.child().kill();
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // If either thread failed to start, there is no supervisor to reap it.
        if !self.has_ended() {
            let child = self.child.get_mut().unwrap_or_else(PoisonError::into_inner);
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Reads from a plugin process until that has ended.
///
/// The connection may stay open longer: a plugin can have made a copy of its
/// process, which keeps everything that was open.
struct Replies<'a> {
    /// Has a read timeout of [`LOOK_INTERVAL`].
    socket: Socket,
    process: &'a Process,
    drain_until: Option<Instant>,
}

impl Read for Replies<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            // Asked before reading, so that a last reply is not lost.
            if self.drain_until.is_none() && !matches!(self.process.child().try_wait(), Ok(None)) {
                // A copy can keep writing even after the original has exited.
                self.drain_until = Some(Instant::now() + LOOK_INTERVAL);
                self.socket.set_nonblocking(true)?;
            }
            if self.drain_until.is_some_and(|end| Instant::now() >= end) {
                return Ok(0);
            }
            match self.socket.read(buffer) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if self.drain_until.is_some() {
                        return Ok(0);
                    }
                }
                result => return result,
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::io::Write;
    use std::process::{Command, Stdio};

    use moss_audio_engine::{NoteEvent, NoteKind};

    use super::*;
    use crate::process::shared_memory::ReceivedBlock;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    // No supervisor. The test supplies replies and decides when the child exits.
    fn process() -> Process {
        let shared = SharedMemory::for_test();
        let child = Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        Process::new(shared, child)
    }

    fn plugin() -> PluginProcess {
        let (socket, peer) = UnixStream::pair().unwrap();
        let child = Command::new("/bin/cat")
            .stdin(OwnedFd::from(peer))
            .spawn()
            .unwrap();
        let (requests, _) = mpsc::channel();
        PluginProcess {
            output_names: vec![],
            info: PluginInfo {
                path: Default::default(),
                id: [7; 16].into(),
                clap_id: String::new(),
                name: String::new(),
                vendor: String::new(),
                version: String::new(),
                categories: String::new(),
            },
            link: Arc::new(Link {
                process: Arc::new(Process::new(SharedMemory::for_test(), child)),
                socket,
                requests,
            }),
            main_thread: Watch::default(),
            audio_thread: Watch::default(),
            flush: Watch::default(),
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_load_is_refused_before_any_process_starts() {
        let info = plugin().info.clone();
        let config = AudioConfig {
            sample_rate: 48_000.0,
            buffer_frames: 256,
        };

        let loaded = wait_for(
            PluginProcess::load_with_outputs(&info, config, false, false, 0),
            Duration::from_secs(5),
        );

        let Some(Err(PluginError::NotStarted(why))) = loaded else {
            panic!("{:?}", loaded.map(|result| result.err()));
        };
        assert_eq!(why, "plug-ins are not available on Linux yet");
    }

    #[test]
    fn a_failed_stream_cannot_keep_a_removed_child_alive() {
        let plugin = plugin();
        let processor = RemoteProcessor::new(plugin.link.clone(), None);
        let process = plugin.link.process.clone();
        let removed = plugin.retirement();
        drop(plugin);
        assert!(removed.still_in_use());
        assert!(process.child().try_wait().unwrap().is_none());
        removed.close();
        let deadline = Instant::now() + Duration::from_secs(30);
        while process.child().try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
        drop(processor);
    }

    const TRANSPORT: moss_audio_engine::Transport = moss_audio_engine::Transport {
        playing: true,
        bpm: 120.0,
        position_beats: 0.0,
        time_signature: (4, 4),
        bar_start_beats: 0.0,
        bar: 0,
        position_samples: 0,
        continuous_samples: 0,
        loop_beats: None,
    };

    fn key(offset: u32, key: u8, on: bool) -> NoteEvent {
        let kind = match on {
            true => NoteKind::On { velocity: 1.0 },
            false => NoteKind::Off,
        };
        NoteEvent { offset, key, kind }
    }

    fn offline_effect() -> (PluginProcess, RemoteProcessor) {
        let plugin = plugin();
        let shared = &plugin.link.process.shared;
        shared
            .note_ports
            .store(TAKES_NOTES | SENDS_NOTES, Ordering::Relaxed);
        let processor = RemoteProcessor::new(plugin.link.clone(), Some(OFFLINE_TIMEOUT));
        assert!(processor.takes_notes() && processor.sends_notes());
        (plugin, processor)
    }

    /// The effect answers after the callback has run out of time.
    fn render(
        plugin: &PluginProcess,
        processor: &mut RemoteProcessor,
        notes: &[NoteEvent],
        sent: &[NoteEvent],
        refused: bool,
    ) -> [f32; 32] {
        let (mut left, mut right) = ([0.; 32], [0.; 32]);
        let deadline = Instant::now();
        assert!(processor.begin(&TRANSPORT, notes, deadline, &left, &right));
        assert!(!processor.finish(deadline, &mut left, &mut right));
        let shared = &plugin.link.process.shared;
        assert!(shared.serve(Duration::ZERO, |mut block| {
            assert_eq!(block.notes, notes);
            for event in sent {
                block.left[event.offset as usize] = 0.5;
                block.right[event.offset as usize] = 0.5;
            }
            block.sent.write(sent);
            shared.refused.store(refused.into(), Ordering::Relaxed);
        }));
        assert!(processor.finish(Instant::now(), &mut left, &mut right));
        assert_eq!(left, right);
        assert_eq!(plugin.timing().late, 0);
        left
    }

    #[test]
    fn a_render_waits_for_the_sound_and_notes_of_an_effect() {
        let (plugin, mut processor) = offline_effect();
        let notes = [key(3, 60, true), key(23, 60, false)];
        let sent = [key(5, 72, true), key(25, 72, false)];
        let sound = render(&plugin, &mut processor, &notes, &sent, false);
        let mut expected = [0.; 32];
        expected[5] = 0.5;
        expected[25] = 0.5;
        assert_eq!(sound, expected);
        assert_eq!(processor.sent_notes(), sent);
        assert_eq!(plugin.timing().refused, 0);
    }

    #[test]
    fn a_refused_block_still_ends_a_held_note() {
        let (plugin, mut processor) = offline_effect();
        let start = [key(3, 60, true)];
        render(&plugin, &mut processor, &start, &start, false);
        assert_eq!(processor.sent_notes(), start);
        let end = [key(19, 60, false)];
        let sent = [end[0], key(20, 61, true)];
        let sound = render(&plugin, &mut processor, &end, &sent, true);
        assert_eq!(sound, [0.; 32]);
        assert_eq!(processor.sent_notes(), sent);
        assert_eq!(plugin.timing().refused, 1);
        // Reading the refused block again would strike the second key twice.
        let release = [key(7, 61, false)];
        render(&plugin, &mut processor, &[], &release, false);
        assert_eq!(processor.sent_notes(), release);
    }

    #[test]
    fn a_refused_first_note_counts_even_without_sound() {
        for on in [true, false] {
            let (plugin, mut processor) = offline_effect();
            render(&plugin, &mut processor, &[key(9, 60, on)], &[], true);
            assert_eq!(plugin.timing().refused, 1);
        }
    }

    /// Plugins may refuse blocks until they are ready, which is what the time before a
    /// render is for.
    #[test]
    fn a_refused_block_counts_from_the_first_sound_on() {
        let plugin = plugin();
        let wait = Duration::from_secs(30);
        let mut processor = RemoteProcessor::new(plugin.link.clone(), Some(wait));
        // `None` refuses the block.
        let mut play = |input: f32, answer: Option<f32>| {
            let shared = &plugin.link.process.shared;
            thread::scope(|scope| {
                scope.spawn(|| {
                    let answer = |block: ReceivedBlock| {
                        block.left.fill(answer.unwrap_or(1.0));
                        shared
                            .refused
                            .store(answer.is_none().into(), Ordering::Relaxed);
                    };
                    while !shared.serve(wait, answer) {}
                });
                let (mut left, mut right) = ([input], [input]);
                processor.process(&TRANSPORT, &[], Instant::now(), &mut left, &mut right);
                let timing = plugin.timing();
                (left, timing.refused, timing.unusable)
            })
        };
        assert_eq!(play(0.0, None), ([0.0], 0, 0));
        assert_eq!(play(0.0, Some(1.0)), ([1.0], 0, 0));
        assert_eq!(play(0.0, None), ([0.0], 1, 0));
        assert_eq!(play(0.5, None), ([0.0], 2, 0));
        assert_eq!(play(0.5, Some(1.0)), ([1.0], 2, 0));
        // The engine makes silence of these.
        for (count, value) in (1..).zip([f32::INFINITY, f32::NAN, -2e6]) {
            assert_eq!(play(0.5, Some(value)).2, count);
        }
        assert_eq!(play(0.5, Some(-1.0)), ([-1.0], 2, 3));
    }

    /// Hands over a block that nobody waits for, or only takes note of one.
    fn play(processor: &mut RemoteProcessor) -> Vec<NoteEvent> {
        let mut sound = [[1.0; 512]; 2];
        let [left, right] = &mut sound;
        let deadline = Instant::now() + Duration::from_millis(1);
        processor.process(&TRANSPORT, &[], deadline, left, right);
        processor.sent_notes().to_vec()
    }

    /// Does what the plugin does with a block.
    fn serve(plugin: &PluginProcess, sent: &[NoteEvent]) {
        let shared = &plugin.link.process.shared;
        assert!(shared.serve(Duration::ZERO, |mut block| block.sent.write(sent)));
    }

    #[test]
    fn notes_of_late_blocks_and_ends_of_a_silent_or_dead_plugin_are_told() {
        let plugin = plugin();
        let process = &plugin.link.process;
        let mut processor = RemoteProcessor::new(plugin.link.clone(), None);
        assert!(!processor.takes_notes() && !processor.sends_notes());
        process
            .shared
            .note_ports
            .store(SENDS_NOTES, Ordering::Relaxed);
        assert!(!plugin.takes_notes() && plugin.sends_notes());
        assert!(!processor.takes_notes() && processor.sends_notes());

        assert_eq!(play(&mut processor), []);
        assert_eq!(play(&mut processor), [], "still busy");
        serve(&plugin, &[key(3, 60, true), key(500, 61, true)]);
        assert_eq!(play(&mut processor), [key(0, 60, true), key(0, 61, true)]);
        serve(&plugin, &[key(9, 60, false)]);
        // The same block is told once.
        assert_eq!(play(&mut processor), [key(0, 60, false)]);

        // The other key is down for a second at most.
        let mut told = Vec::new();
        for _ in 0..100 {
            told.extend(play(&mut processor));
        }
        assert_eq!(told, [key(0, 61, false)]);
        serve(&plugin, &[key(0, 61, false), key(0, 62, true)]);
        assert_eq!(play(&mut processor), [key(0, 62, true)]);

        process.ended.set("crashed".into()).unwrap();
        assert_eq!(play(&mut processor), [key(0, 62, false)]);
        assert_eq!(play(&mut processor), []);
    }

    #[test]
    fn a_plugin_that_was_switched_off_tells_nothing_old() {
        let plugin = plugin();
        let mut processor = RemoteProcessor::new(plugin.link.clone(), None);
        play(&mut processor);
        serve(&plugin, &[key(0, 60, true)]);
        play(&mut processor);
        serve(&plugin, &[key(0, 64, true)]);
        processor.silence();
        assert_eq!(play(&mut processor), []);
        serve(&plugin, &[key(0, 60, false), key(0, 60, true)]);
        assert_eq!(play(&mut processor), [key(0, 60, true)]);
    }

    #[test]
    fn offline_timeout_and_busy_blocks_each_count_once() {
        let plugin = plugin();
        let timeout = Duration::from_secs(1);
        let mut processor = RemoteProcessor::new(plugin.link.clone(), Some(timeout));
        let start = Instant::now();
        // The dummy child never acknowledges the first block.
        for count in 1..=2 {
            let (mut left, mut right) = ([1.0], [2.0]);
            processor.process(&TRANSPORT, &[], start, &mut left, &mut right);
            assert_eq!((left, right), ([0.0], [0.0]));
            assert_eq!(plugin.timing().late, count);
            assert_eq!(plugin.timing().blocks, 0);
        }
        assert!(start.elapsed() >= timeout);
        assert!(!plugin.link.process.shared.is_idle());
    }

    #[test]
    fn callback_size_reaches_the_plugin_mapping() {
        let plugin = plugin();
        let mut processor = RemoteProcessor::new(plugin.link.clone(), None);
        let frames = &plugin.link.process.shared.buffer_frames;
        for size in [512, 32] {
            processor.begin_callback(size);
            assert_eq!(frames.load(Ordering::Relaxed), size as u32);
        }
    }

    #[test]
    fn idle_edits_only_count_as_stuck_when_the_same_one_is_pending() {
        let plugin = plugin();
        let shared = &plugin.link.process.shared;
        shared.setting.store(1, Ordering::Relaxed);
        assert_eq!(plugin.health(), Health::Running);
        let age = || {
            let watch = &plugin.audio_thread.seen;
            watch.set((watch.get().0, Instant::now() - 2 * PATIENCE));
        };
        age();
        shared.setting.store(2, Ordering::Relaxed);
        assert_eq!(plugin.health(), Health::Running);
        age();
        assert_eq!(plugin.health(), Health::NotResponding);
        shared.setting.store(0, Ordering::Relaxed);
        assert_eq!(plugin.health(), Health::Running);
    }

    /// The plug-in of a bypassed slot gets no blocks, and its window can turn its knobs.
    #[test]
    fn a_call_without_a_block_counts_as_stuck_when_the_same_one_goes_on() {
        let plugin = plugin();
        let shared = &plugin.link.process.shared;
        let health = || {
            shared.heartbeat.fetch_add(1, Ordering::Relaxed);
            plugin.health()
        };
        let age = || {
            let watch = &plugin.flush.seen;
            watch.set((watch.get().0, Instant::now() - 2 * PATIENCE));
        };
        for (count, late) in [
            (u32::MAX, Health::NotResponding),
            // The next one has begun between two looks.
            (1, Health::NotResponding),
            (2, Health::Running),
        ] {
            shared.flush.store(count, Ordering::Relaxed);
            assert_eq!(health(), Health::Running, "{count}");
            age();
            assert_eq!(health(), late, "{count}");
        }
    }

    #[test]
    fn closing_between_polls_counts_as_a_change() {
        let plugin = plugin();
        let shared = &plugin.link.process.shared;
        let before = plugin.changes();
        assert!(!shared.publish_editor(true));
        assert!(shared.publish_editor(false));
        assert!(!shared.publish_editor(false));
        assert!(!plugin.is_editor_open());
        assert_eq!(plugin.changes(), before + 1);
    }

    #[test]
    fn an_unsupervised_child_is_reaped() {
        let process = process();
        let pid = process.child().id() as i32;
        drop(process);
        // SAFETY: only this test waits for this child. Reap it even on failure.
        let result = unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) };
        assert_eq!(result, -1);
        assert_eq!(
            io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
    }

    #[test]
    fn an_exited_child_cannot_start_a_parameter_ride() {
        let plugin = plugin();
        let process = &plugin.link.process;
        let edit = crate::ParameterEdit::Moved(7, 0.75);
        process.shared.edits.record(edit);
        assert_eq!(plugin.take_edits()[0].edit, edit);
        process.child().kill().unwrap();
        process.child().wait().unwrap();
        process.shared.edits.record(edit);
        assert!(plugin.take_edits().is_empty());
    }

    #[test]
    fn quit_needs_the_exact_request_from_a_live_child() {
        let plugin = plugin();
        let process = &plugin.link.process;
        let ask = |word| {
            process.shared.quit_requested.store(word, Ordering::Relaxed);
            plugin.take_quit_request()
        };
        let quit = u32::from_le_bytes(*b"QUIT");
        assert!(!ask(1));
        assert!(!ask(u32::MAX));
        assert!(ask(quit));
        assert!(!plugin.take_quit_request());
        process.child().kill().unwrap();
        process.child().wait().unwrap();
        assert!(!ask(quit));
        process.ended.set("crashed".into()).unwrap();
        assert!(!ask(quit));
    }

    #[test]
    fn a_successful_save_must_contain_this_plugins_state() {
        let plugin = plugin();
        let state = State {
            component: b"hello",
            controller: b"",
        };
        let good = state.encode(&plugin.info.id.class);
        let save = |body| {
            let request = plugin.save_state();
            let (_, sender) = plugin.link.process.pending().pop_front().unwrap();
            sender.send(Ok(body)).unwrap();
            wait_for(request, Duration::ZERO).unwrap()
        };
        for bad in [
            vec![],
            good[..good.len() - 1].to_vec(),
            state.encode(&[0; 16]),
        ] {
            assert!(matches!(save(bad), Err(PluginError::Refused(_))));
        }
        assert_eq!(save(good.clone()), Ok(good));
    }

    #[test]
    fn a_readable_socket_cannot_hide_a_dead_child() {
        let process = process();
        let (socket, mut copy) = UnixStream::pair().unwrap();
        let mut replies = Replies {
            socket,
            process: &process,
            drain_until: None,
        };
        process.child().wait().unwrap();
        copy.write_all(b"ab").unwrap();
        let mut byte = [0];
        replies.read_exact(&mut byte).unwrap();
        assert_eq!(byte, [b'a']);
        assert!(replies.drain_until.is_some());
        replies.drain_until = Some(Instant::now());
        assert_eq!(replies.read(&mut byte).unwrap(), 0);
    }

    #[test]
    fn a_counter_is_stuck_only_after_a_while() {
        let watch = Watch::default();
        let wait_long = || {
            let (value, _) = watch.seen.get();
            watch.seen.set((value, Instant::now() - 2 * PATIENCE));
        };
        wait_long();
        assert!(!watch.is_stuck(Some(0)));
        assert!(!watch.is_stuck(Some(0)));
        wait_long();
        assert!(watch.is_stuck(Some(0)));
        assert!(!watch.is_stuck(Some(1)));
        // Without a reason to change, time does not count.
        assert!(!watch.is_stuck(None));
        wait_long();
        assert!(!watch.is_stuck(None));
        assert!(!watch.is_stuck(Some(1)));
    }
}
