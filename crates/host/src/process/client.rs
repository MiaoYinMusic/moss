//! The app's side of a plugin process.

use std::cell::Cell;
use std::collections::VecDeque;
use std::io::{self, Read};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, mpsc};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};
use std::{env, fmt, pin};

use futures_channel::oneshot;
use moss_engine::AudioProcessor;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSRunningApplication};

use super::program;
use super::protocol::{self, Reply, Request};
use super::remote::{RemoteProcessor, Timing, TimingCounters};
use super::shared::SharedMemory;
use super::{CLOSING_TIME, VARIABLE};
use crate::{AudioConfig, PluginInfo};

/// A plugin counts as hanging after this time without a sign of life.
const PATIENCE: Duration = Duration::from_secs(3);

/// How often to look whether a silent process is still there.
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// Why a request was not fulfilled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginError {
    /// No process could be started for the plugin.
    NotStarted(String),
    /// The plugin is running, but refused. Contains why.
    Refused(String),
    /// The process has ended. Contains how.
    Ended(String),
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PluginError::NotStarted(why) => write!(f, "cannot start a plugin process: {why}"),
            PluginError::Refused(why) => f.write_str(why),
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
    latency: u32,
    link: Arc<Link>,
    main_thread: Watch,
    audio_thread: Watch,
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
        let link = Link::start().map_err(|error| PluginError::NotStarted(error.to_string()))?;
        let link = Arc::new(link);
        let reply = link.request(Request::Load(info.clone(), config)).await?;
        let latency = reply.try_into().map_or(0, u32::from_le_bytes);
        let processor = RemoteProcessor::new(link.clone());
        let this = Self {
            info: info.clone(),
            latency,
            link,
            main_thread: Watch::default(),
            audio_thread: Watch::default(),
        };
        Ok((this, Box::new(processor)))
    }

    pub fn info(&self) -> &PluginInfo {
        &self.info
    }

    /// The delay that the plugin reported when it was loaded, in frames. Nothing
    /// compensates for it yet.
    pub fn latency(&self) -> u32 {
        self.latency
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
        let unfinished = (!shared.is_idle()).then(|| shared.finished());
        // Both have to look every time.
        if self.main_thread.is_stuck(Some(heartbeat)) | self.audio_thread.is_stuck(unfinished) {
            Health::NotResponding
        } else {
            Health::Running
        }
    }

    pub fn timing(&self) -> Timing {
        self.link.process.timing.read()
    }

    /// Changes with every edit that the plugin reported, such as a turned knob.
    pub fn changes(&self) -> u32 {
        self.link.process.shared.changes.load(Ordering::Relaxed)
    }

    /// Whether the user pressed Cmd-Q in a window of the plugin since the last
    /// call.
    pub fn take_quit_request(&self) -> bool {
        let request = &self.link.process.shared.quit_requested;
        request.swap(0, Ordering::Relaxed) != 0
    }

    pub fn is_editor_open(&self) -> bool {
        self.link.process.shared.editor_open.load(Ordering::Relaxed) != 0
    }

    /// Opens the editor in a window of its own, or brings it to the front.
    pub fn open_editor(&self) -> impl Future<Output = Result<(), PluginError>> + use<> {
        // Only the active app can pass that on. The plugin process takes it.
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

    /// Asks for the plugin's settings, for [`load_state`](Self::load_state).
    ///
    /// Two saves of the same settings can differ, so do not compare the bytes.
    pub fn save_state(&self) -> impl Future<Output = Result<Vec<u8>, PluginError>> + use<> {
        self.link.request(Request::SaveState)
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

    /// Ends the process at once. The plugin gets no chance to clean up.
    pub fn kill(&self) {
        self.link.process.kill();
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

/// The connection to a plugin process. Dropping it closes the process.
pub struct Link {
    pub process: Arc<Process>,
    socket: UnixStream,
    /// Drained by a thread, because writing blocks while the plugin hangs.
    requests: mpsc::Sender<Request>,
}

impl Link {
    fn start() -> io::Result<Self> {
        if env::var_os(VARIABLE).is_some() {
            // Without this check, a program that forgets the call in `main` would
            // start copies of itself without end.
            return Err(io::Error::other(
                "main() must call run_child_if_requested() first",
            ));
        }
        let (socket, theirs) = UnixStream::pair()?;
        socket.set_read_timeout(Some(LOOK_INTERVAL))?;
        let (shared, memory) = SharedMemory::create()?;
        // Taking the place of stdin and stdout is the one way to pass on
        // descriptors that the standard library offers.
        let child = program::command()?
            .env(VARIABLE, "1")
            .stdin(OwnedFd::from(theirs))
            .stdout(memory)
            .spawn()?;
        let process = Arc::new(Process {
            shared,
            child: Mutex::new(child),
            pending: Mutex::default(),
            killed: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            ended: OnceLock::new(),
            timing: TimingCounters::default(),
        });

        let (requests, outgoing) = mpsc::channel::<Request>();
        let this = Self {
            process: process.clone(),
            socket: socket.try_clone()?,
            requests,
        };
        let mut writer = socket.try_clone()?;
        thread::spawn(move || {
            for request in outgoing {
                if request.write(&mut writer).is_err() {
                    break;
                }
            }
        });
        thread::spawn(move || process.supervise(socket));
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
                pending.push_back(sender);
                // Fails if the process is just ending, which is dealt with below.
                let _ = self.requests.send(request);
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
}

impl Drop for Link {
    fn drop(&mut self) {
        self.process.closed.store(true, Ordering::Relaxed);
        // Reaches the other copies of the socket too, also one that is blocked.
        // It fails if the process is gone already.
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
    }
}

/// What the threads of a link share. Outlives it until the process is gone.
pub struct Process {
    pub shared: SharedMemory,
    pub timing: TimingCounters,
    child: Mutex<Child>,
    /// Who waits for the next replies, in order.
    pending: Mutex<VecDeque<oneshot::Sender<Reply>>>,
    killed: AtomicBool,
    /// The app has closed the connection.
    closed: AtomicBool,
    /// Set when the process is gone, to a text such as "crashed (signal: 11)".
    ended: OnceLock<String>,
}

impl Process {
    /// Real-time safe.
    pub fn has_ended(&self) -> bool {
        self.ended.get().is_some()
    }

    fn pending(&self) -> MutexGuard<'_, VecDeque<oneshot::Sender<Reply>>> {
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
    fn supervise(&self, socket: UnixStream) {
        let mut replies = Replies {
            socket,
            process: self,
        };
        while let Ok(reply) = protocol::read_reply(&mut replies) {
            // A process that answers without being asked is out of control.
            let Some(waiting) = self.pending().pop_front() else {
                break;
            };
            // Fails if nobody is interested any more.
            let _ = waiting.send(reply);
        }
        // This is the last copy. `shutdown` alone does not always reach a process
        // that has just received a large request.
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

/// Reads from a plugin process until that has ended.
///
/// The connection may stay open longer: a plugin can have made a copy of its
/// process, which keeps everything that was open.
struct Replies<'a> {
    /// Has a read timeout of [`LOOK_INTERVAL`].
    socket: UnixStream,
    process: &'a Process,
}

impl Read for Replies<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            // Asked before reading, so that a last reply is not lost.
            let is_running = matches!(self.process.child().try_wait(), Ok(None));
            match self.socket.read(buffer) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if !is_running {
                        return Ok(0);
                    }
                }
                result => return result,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
