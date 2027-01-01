//! The plugin process: an app without a Dock icon that hosts one plugin.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::mem;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::parent_id;
use std::os::unix::thread::JoinHandleExt;
use std::panic::{self, AssertUnwindSafe};
use std::ptr;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use moss_audio_engine::{AudioThreadGuard, MAX_BLOCK, NoteEvent, NoteKind, Transport};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::Sel;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSApplicationActivationPolicy, NSMenu,
    NSMenuItem, NSRunningApplication, NSWorkspace,
};
use objc2_core_foundation::{
    CFAbsoluteTimeGetCurrent, CFRunLoop, CFRunLoopTimer, CFRunLoopTimerContext,
    kCFRunLoopCommonModes,
};
use objc2_foundation::{
    NSActivityOptions, NSObject, NSObjectProtocol, NSProcessInfo, NSString, ns_string,
};

use super::protocol::{self, Reply, Request};
use super::realtime::make_realtime;
use super::settling::{Settling, Usage};
use super::shared_memory::{QUIT, SharedMemory, has_signal};
use super::workgroup::Workgroup;
use super::{CLOSING_TIME, MissedNotes};
use crate::editor_window::EditorWindow;
use crate::hosted::{self, Hosted, HostedProcessor};
use crate::vst3::processor::BLOCK_EVENTS;
use crate::{AudioConfig, vst3::bundle};

/// How often the main thread looks for requests and lets the plugin work.
const TICK: Duration = Duration::from_millis(10);

/// Every how many ticks it looks whether the plugin has given this process a Dock icon,
/// which makes once a second. macOS takes 0.05 to 0.3 ms to answer.
const DOCK_TICKS: u32 = 100;

/// How soon the audio thread notices that it should stop, at the latest.
const STOP_INTERVAL: Duration = Duration::from_millis(100);

/// Time for an idle flush and retry before a state request fails.
const STATE_WAIT: Duration = Duration::from_millis(300);

/// Even a plug-in that reports no tail can have a silent gap before an echo.
const QUIET: Duration = Duration::from_secs(1);

/// How long a plugin may load in the background before it gets its settings all the
/// same, and before a render begins. The user waits for the first one.
const PATIENCE: Duration = Duration::from_secs(3);
const OFFLINE_PATIENCE: Duration = Duration::from_secs(10);

/// Runs the plugin process until the app closes the connection.
pub fn run() -> ! {
    match connect() {
        Ok((socket, shared)) => Server::run(socket, shared),
        Err(error) => {
            eprintln!("moss-host: the plugin process cannot start: {error}");
            exit_now(1)
        }
    }
}

/// Ends the process without running destructors of static variables. Those of
/// some plugins crash or hang.
fn exit_now(status: i32) -> ! {
    // SAFETY: always allowed.
    unsafe { libc::_exit(status) }
}

/// Takes over the descriptors that the app passed as stdin and stdout.
fn connect() -> io::Result<(UnixStream, SharedMemory)> {
    // The copies are not inherited by programs that a plugin starts, which could
    // otherwise keep the connection open.
    let socket = io::stdin().as_fd().try_clone_to_owned()?;
    let memory = io::stdout().as_fd().try_clone_to_owned()?;
    // Plugins print to stdout.
    let null = File::open("/dev/null")?;
    // SAFETY: all descriptors are open.
    unsafe {
        libc::dup2(null.as_raw_fd(), libc::STDIN_FILENO);
        libc::dup2(libc::STDERR_FILENO, libc::STDOUT_FILENO);
    }
    Ok((socket.into(), SharedMemory::open(&memory)?))
}

/// What the main thread works with. Lives until the process ends.
struct Server {
    shared: &'static SharedMemory,
    socket: RefCell<UnixStream>,
    /// `None` once the app has closed the connection.
    requests: Receiver<Option<Request>>,
    /// Those that have arrived and wait for their turn.
    waiting: RefCell<VecDeque<Request>>,
    /// The reply to the request before them, if it has to wait as well.
    reply: RefCell<Option<Reply>>,
    state_deadline: Cell<Option<Instant>>,
    /// The plugin may still be loading something.
    settling: RefCell<Option<Settling>>,
    is_offline: Cell<bool>,
    plugin: RefCell<Option<Rc<dyn Hosted>>>,
    audio: RefCell<Option<AudioThread>>,
    app: Retained<NSApplication>,
    /// [`tick`](Self::tick) is calling the plugin. That may run an event loop of
    /// its own, for example for a dialog, in which `tick` is called again.
    busy: Cell<bool>,
    /// Numbers of the windows that were visible at the last look.
    windows: RefCell<Vec<isize>>,
    /// See [`leave_dock`](Self::leave_dock).
    had_dock_icon: Cell<bool>,
}

impl Server {
    fn run(socket: UnixStream, shared: SharedMemory) -> ! {
        let main_thread = MainThreadMarker::new().expect("main() runs on the main thread");
        let app = NSApplication::sharedApplication(main_thread);
        // Shows windows, but has no Dock icon.
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        let shared: &'static SharedMemory = Box::leak(Box::new(shared));
        let menu_target = MenuTarget::new(shared, main_thread);
        app.setMainMenu(Some(&main_menu(&menu_target, main_thread)));
        // Otherwise macOS slows down an app without visible windows.
        let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            NSActivityOptions::UserInitiatedAllowingIdleSystemSleep
                | NSActivityOptions::LatencyCritical,
            ns_string!("processing audio"),
        );

        let requests = match socket.try_clone() {
            Ok(socket) => receive_requests(socket),
            Err(_) => exit_now(1),
        };
        let server: &'static Server = Box::leak(Box::new(Server {
            shared,
            socket: RefCell::new(socket),
            requests,
            waiting: RefCell::default(),
            reply: RefCell::default(),
            state_deadline: Cell::default(),
            settling: RefCell::default(),
            is_offline: Cell::default(),
            plugin: RefCell::default(),
            audio: RefCell::default(),
            app: app.clone(),
            busy: Cell::new(false),
            windows: RefCell::default(),
            had_dock_icon: Cell::default(),
        }));
        server.schedule_tick();
        app.run();
        // `run` only returns if a plugin has stopped the event loop.
        drop((activity, menu_target));
        server.shut_down()
    }

    /// Calls [`tick`](Self::tick) again and again from the main run loop, also
    /// while the user drags something or a plugin shows a dialog.
    fn schedule_tick(&'static self) {
        unsafe extern "C-unwind" fn tick(_timer: *mut CFRunLoopTimer, server: *mut c_void) {
            // SAFETY: set below to a server that lives forever.
            let server = unsafe { &*server.cast::<Server>() };
            // Comes first, and needs a new timer each time, because a timer does
            // not fire while it is still being handled further up the stack.
            server.schedule_tick();
            // An exception would leave the process running, but `busy` for good.
            // Those of Objective-C and C++ cannot be caught: the attempt ends the
            // process, which is just as well.
            let result = panic::catch_unwind(AssertUnwindSafe(|| {
                autoreleasepool(|_| server.tick());
            }));
            if result.is_err() {
                exit_now(1);
            }
        }
        let mut context = CFRunLoopTimerContext {
            version: 0,
            info: ptr::from_ref(self).cast_mut().cast(),
            retain: None,
            release: None,
            copyDescription: None,
        };
        // SAFETY: the callback fits the context, which is copied. Timers of the
        // main run loop fire on the main thread.
        let timer = unsafe {
            CFRunLoopTimer::new(
                None,
                CFAbsoluteTimeGetCurrent() + TICK.as_secs_f64(),
                // Fires once.
                0.0,
                0,
                0,
                Some(tick),
                &mut context,
            )
        };
        let main_loop = CFRunLoop::main().expect("there is a main run loop");
        // SAFETY: a constant.
        main_loop.add_timer(timer.as_deref(), unsafe { kCFRunLoopCommonModes });
    }

    fn tick(&self) {
        let beat = self.shared.heartbeat.fetch_add(1, Ordering::Relaxed);
        if beat.is_multiple_of(DOCK_TICKS) {
            self.leave_dock();
        }
        self.raise_new_windows();
        // Anything else could close what the plugin is using further up the stack.
        if self.busy.replace(true) {
            return;
        }
        let plugin = self.plugin.borrow().clone();
        if let Some(plugin) = plugin {
            plugin.idle(&self.shared.edits);
            if plugin.has_failed() {
                // Better than silence that nobody can explain.
                exit_now(1)
            }
            if plugin.needs_audio() {
                self.shared.wake_plugin();
            }
            self.publish(&*plugin);
        }
        while let Ok(request) = self.requests.try_recv() {
            // Nobody waits for replies any more.
            let Some(request) = request else {
                self.shut_down();
            };
            self.waiting.borrow_mut().push_back(request);
        }
        while self.go_on() {}
        // Not while the plugin or its settings load. This starts CoreAudio, which would look
        // like more loading, and settings would wait for it.
        if !self.is_settling()
            && let Some(audio) = &mut *self.audio.borrow_mut()
        {
            audio.look_after_workgroup(Workgroup::new);
        }
        self.busy.set(false);
    }

    /// Deals with the next request, or sends the reply to the last one. Returns
    /// whether there may be more to do now.
    fn go_on(&self) -> bool {
        // A save immediately after setting a parameter must see the change
        // even when the engine is stopped. Keep running the event loop.
        if self.plugin.borrow().as_ref().is_some_and(|p| p.setting()) {
            self.shared.wake_plugin();
            return false;
        }
        let is_settling = self.is_settling();
        // What is rendered before the sounds are there would be silent.
        if self.is_offline.get() && is_settling && self.reply.borrow().is_some() {
            return false;
        }
        if let Some(reply) = self.reply.take() {
            self.shared.setting.store(0, Ordering::Relaxed);
            if self
                .plugin
                .borrow()
                .as_ref()
                .is_some_and(|p| p.take_refusal())
            {
                return self.send(&Err(
                    "The processor refused the edit. Check the parameter value and try again."
                        .into(),
                ));
            }
            return self.send(&reply);
        }
        // Some plugins crash if they get settings while they load their first sound.
        let is_early = |request: &Request| is_settling && matches!(request, Request::LoadState(_));
        if self.waiting.borrow().front().is_none_or(is_early) {
            return false;
        }
        let (save_blocked, load_blocked) =
            match (self.waiting.borrow().front(), self.plugin.borrow().as_ref()) {
                (Some(Request::SaveState), Some(plugin)) => {
                    (!plugin.prepare_save(&self.shared.edits), false)
                }
                (Some(Request::LoadState(_)), Some(plugin)) => (false, !plugin.prepare_load()),
                _ => (false, false),
            };
        if save_blocked || load_blocked {
            let now = Instant::now();
            let deadline = self.state_deadline.get().unwrap_or(now + STATE_WAIT);
            if now < deadline {
                self.state_deadline.set(Some(deadline));
                if save_blocked {
                    self.shared.wake_plugin();
                }
                return false;
            }
        }
        self.state_deadline.set(None);
        let Some(request) = self.waiting.borrow_mut().pop_front() else {
            return false;
        };
        if load_blocked {
            return self.send(&Err(crate::HostError::PendingParameterEdits.to_string()));
        }
        let loads = matches!(request, Request::Load(..) | Request::LoadState(_));
        let setting = matches!(request, Request::SetParameter(..));
        let reply = self.handle(request);
        if setting && reply.is_ok() {
            // Each edit increments changes(), even with the stream stopped.
            let edit = self.shared.changes.load(Ordering::Relaxed).max(1);
            self.shared.setting.store(edit, Ordering::Relaxed);
            self.shared.wake_plugin();
            self.reply.replace(Some(reply));
            return false;
        }
        if loads && reply.is_ok() {
            let is_offline = self.is_offline.get();
            let patience = if is_offline {
                OFFLINE_PATIENCE
            } else {
                PATIENCE
            };
            let settling = Settling::new(patience, self.usage());
            self.settling.replace(Some(settling));
            // Blocks follow the reply, so a restart for these settings comes first.
            let restarts = self.plugin.borrow().as_ref().is_some_and(|p| p.setting());
            if is_offline || restarts {
                self.reply.replace(Some(reply));
                return restarts;
            }
        }
        self.send(&reply)
    }

    /// Returns `false` if the app has closed the connection, which comes next.
    fn send(&self, reply: &Reply) -> bool {
        protocol::write_reply(reply, &mut *self.socket.borrow_mut()).is_ok()
    }

    /// Whether the plugin still seems to load something.
    fn is_settling(&self) -> bool {
        let mut settling = self.settling.borrow_mut();
        if let Some(current) = &mut *settling
            && current.is_over(|| self.usage())
        {
            *settling = None;
        }
        settling.is_some()
    }

    fn usage(&self) -> Usage {
        let audio = self.audio.borrow();
        Usage::now(audio.as_ref().map(|audio| audio.thread.as_pthread_t()))
    }

    /// Some plugins turn this process into an ordinary app, for example while they load
    /// the Qt in them. The Dock would show Moss twice.
    ///
    /// Waits while a window of the plugin has the keyboard, which it might lose, and for a
    /// second look. A window that has just opened gets the keyboard a moment later, and icons
    /// that come and go within a second can pile up in the Dock (`Browser::DockHide` in Electron).
    fn leave_dock(&self) {
        let has_icon = !self.app.isActive()
            && self.app.activationPolicy() == NSApplicationActivationPolicy::Regular;
        if self.had_dock_icon.replace(has_icon) && has_icon {
            self.app
                .setActivationPolicy(NSApplicationActivationPolicy::Accessory);
            // If the plugin takes the next one at once, that stays for as long.
            self.had_dock_icon.set(false);
        }
    }

    /// Plugins open windows of their own, such as a licence dialog while loading.
    /// macOS puts those behind the windows of the active app, which is Moss then,
    /// and the user would not find them.
    ///
    /// The editor's window is in front already. Raised once more, it would cover a
    /// dialog that the plugin has opened together with it.
    fn raise_new_windows(&self) {
        let windows = self.app.windows();
        let visible: Vec<_> = windows.iter().filter(|window| window.isVisible()).collect();
        let numbers = visible.iter().map(|window| window.windowNumber()).collect();
        let before = self.windows.replace(numbers);
        for window in visible {
            let is_new = !before.contains(&window.windowNumber());
            if is_new && !EditorWindow::owns(&window) && is_app_in_front() {
                window.orderFrontRegardless();
            }
        }
    }

    /// Tells the app about the plugin.
    fn publish(&self, plugin: &dyn Hosted) {
        self.shared
            .has_side_chain
            .store(plugin.has_side_chain().into(), Ordering::Release);
        self.shared
            .note_ports
            .store(plugin.note_ports(), Ordering::Release);
        self.shared
            .latency
            .store(plugin.latency(), Ordering::Release);
        self.shared
            .parameter_revision
            .store(plugin.parameter_revision(), Ordering::Release);
        self.shared
            .tail
            .store(plugin.tail_frames(), Ordering::Release);
        let closed = self.shared.publish_editor(plugin.is_editor_open());
        self.shared
            .changes
            .store(plugin.changes(), Ordering::Relaxed);
        if closed && self.app.isActive() {
            self.activate_app();
        }
    }

    /// Returns the keyboard to the app, now that the plugin's window is closed.
    fn activate_app(&self) {
        if let Some(app) =
            NSRunningApplication::runningApplicationWithProcessIdentifier(parent_id() as i32)
        {
            self.app.yieldActivationToApplication(&app);
            app.activateWithOptions(NSApplicationActivationOptions::empty());
        }
    }

    fn handle(&self, request: Request) -> Reply {
        let done = |result: Result<(), crate::HostError>| {
            result.map(|()| Vec::new()).map_err(|e| e.to_string())
        };
        let request = match request {
            Request::Load(info, config, offline) => {
                let (plugin, processor) = hosted::load(
                    &info,
                    config,
                    offline,
                    self.shared.side_chain.load(Ordering::Acquire) != 0,
                    self.shared.output_mask(),
                )
                .map_err(|error| error.to_string())?;
                plugin.connect(&self.shared.keys);
                self.publish(&*plugin);
                let names = plugin.output_names().join("\n").into_bytes();
                self.plugin.replace(Some(plugin));
                let audio = AudioThread::start(self.shared, processor, config, offline);
                self.audio.replace(Some(audio));
                self.is_offline.set(offline);
                return Ok(names);
            }
            request => request,
        };
        let plugin = self.plugin.borrow().clone().ok_or("nothing is loaded")?;
        match request {
            Request::Load(..) => unreachable!("handled above"),
            Request::OpenEditor => {
                let result = plugin.open_editor(&self.shared.keys);
                self.publish(&*plugin);
                done(result)
            }
            Request::CloseEditor => {
                plugin.close_editor();
                self.publish(&*plugin);
                Ok(Vec::new())
            }
            Request::Parameters => Ok(protocol::encode_parameters(&plugin.catalog())),
            Request::Values(ids) => Ok(plugin
                .values(&ids)?
                .into_iter()
                .flat_map(f64::to_le_bytes)
                .collect()),
            Request::TextOf(id, value) => Ok(plugin.text_of(id, value)?.into_bytes()),
            Request::ValueOf(id, text) => Ok(plugin.value_of(id, &text)?.to_le_bytes().to_vec()),
            Request::SetParameter(id, value) => {
                plugin.set_parameter(id, value)?;
                self.publish(&*plugin);
                Ok(Vec::new())
            }
            Request::SaveState => plugin.save_state().map_err(|error| error.to_string()),
            Request::LoadState(state) => {
                let result = plugin.load_state(&state, &self.shared.edits);
                self.publish(&*plugin);
                done(result)
            }
        }
    }

    /// Closes the plugin the way it expects. [`receive_requests`] limits the time
    /// that this may take.
    fn shut_down(&self) -> ! {
        self.busy.set(true);
        let plugin = self.plugin.take();
        if let Some(plugin) = &plugin {
            plugin.close_editor();
        }
        let audio = self.audio.take();
        let processor = audio.map(AudioThread::stop);
        drop(plugin);
        drop(processor);
        bundle::shutdown();
        exit_now(0)
    }
}

fn is_app_in_front() -> bool {
    let front = NSWorkspace::sharedWorkspace().frontmostApplication();
    front.is_some_and(|front| front.processIdentifier() == parent_id() as i32)
}

/// Reads requests on a thread of its own, which works even while the plugin
/// blocks the main thread. It ends the process soon after the app is gone.
fn receive_requests(mut socket: UnixStream) -> Receiver<Option<Request>> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        while let Ok(request) = Request::read(&mut socket) {
            let _ = sender.send(Some(request));
        }
        let _ = sender.send(None);
        thread::sleep(CLOSING_TIME);
        exit_now(1)
    });
    receiver
}

/// Calls the plugin's processor whenever the app sends a block.
struct AudioThread {
    thread: JoinHandle<Box<dyn HostedProcessor>>,
    shared: &'static SharedMemory,
    stop: Arc<AtomicBool>,
    /// Where the thread finds its workgroup as soon as that is made.
    group: Arc<OnceLock<Workgroup>>,
    /// Nobody has asked macOS for it yet. A render needs none.
    needs_group: bool,
    /// The error with which macOS has refused it, until that is in the log.
    refused: Arc<AtomicI32>,
}

#[derive(Default)]
struct Activity {
    // The advertised tail starts at the last input, even if output is still ringing.
    input_quiet: u32,
    output_quiet: u32,
    keys: u128,
    pedals: u8,
    transport: Option<Transport>,
    parameter_revision: u32,
}

impl Activity {
    fn hear(&mut self, notes: &[NoteEvent]) {
        for note in notes {
            let key = 1u128 << (note.key & 127);
            match note.kind {
                NoteKind::On { .. } => self.keys |= key,
                NoteKind::Off => self.keys &= !key,
                NoteKind::Control {
                    controller: 120 | 123,
                    ..
                } => self.keys = 0,
                NoteKind::Control {
                    controller: 121, ..
                } => self.pedals = 0,
                NoteKind::Control {
                    controller: controller @ (64 | 66 | 69),
                    value,
                } => {
                    let pedal = 1 << (controller - 64);
                    self.pedals &= !pedal;
                    if value >= 0.5 {
                        self.pedals |= pedal;
                    }
                }
                _ => {}
            }
        }
    }
}

impl AudioThread {
    fn start(
        shared: &'static SharedMemory,
        mut processor: Box<dyn HostedProcessor>,
        config: AudioConfig,
        offline: bool,
    ) -> Self {
        shared
            .buffer_frames
            .store(config.buffer_frames, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        // What the plugin is told again after it has refused a block.
        let mut missed = MissedNotes::default();
        let mut notes = Vec::<NoteEvent>::with_capacity(BLOCK_EVENTS);
        let group = Arc::new(OnceLock::<Workgroup>::new());
        let refused = Arc::new(AtomicI32::new(0));
        let thread = thread::spawn({
            let (stop, group, refused) = (stop.clone(), group.clone(), refused.clone());
            move || {
                // A short block at a loop boundary says nothing about the callback rate.
                let frames = || {
                    shared
                        .buffer_frames
                        .load(Ordering::Relaxed)
                        .clamp(1, MAX_BLOCK as u32)
                };
                let period = |n| Duration::from_secs_f64(f64::from(n) / config.sample_rate);
                let mut current = frames();
                if !offline && !make_realtime(period(current)) {
                    eprintln!("moss-host: the audio thread did not become real-time");
                }
                let mut member = None;
                let mut has_asked = false;
                let mut last_block = None;
                let mut was_refused = false;
                let mut activity = Activity::default();
                let quiet_frames = (QUIET.as_secs_f64() * config.sample_rate).ceil() as u32;
                while !stop.load(Ordering::Relaxed) {
                    if !has_asked && let Some(group) = group.get() {
                        has_asked = true;
                        let _guard = AudioThreadGuard::enter();
                        let joined = group.join();
                        member = joined.inspect_err(|error| refuse(&refused, error)).ok();
                    }
                    let served = shared.serve(STOP_INTERVAL, |block| {
                        let _guard = AudioThreadGuard::enter();
                        let silence = shared.silence.swap(false, Ordering::Acquire);
                        let input = if was_refused {
                            notes.clear();
                            let all = missed.iter().chain(block.notes.iter().copied());
                            notes.extend(all.take(BLOCK_EVENTS));
                            &notes
                        } else {
                            block.notes
                        };
                        let active = !offline && {
                            if silence {
                                activity = Activity::default();
                            }
                            let transport = Transport {
                                continuous_samples: 0,
                                ..block.transport
                            };
                            let transport_changed =
                                activity.transport.replace(transport) != Some(transport);
                            let revision = shared.parameter_revision.load(Ordering::Acquire);
                            let parameters_changed =
                                mem::replace(&mut activity.parameter_revision, revision)
                                    != revision;
                            block.transport.playing
                                || transport_changed
                                || parameters_changed
                                || silence
                                || !input.is_empty()
                                || activity.keys != 0
                                || activity.pedals != 0
                                || shared.editor_open.load(Ordering::Relaxed) != 0
                                || shared.setting.load(Ordering::Relaxed) != 0
                                || has_signal(block.left, block.right)
                                || block.detector.is_some_and(|[l, r]| has_signal(l, r))
                        };
                        // Keep the thread ready for the first active block, and keep running DSP
                        // through rests so a wrong tail cannot cut off sound.
                        let _open = member
                            .as_mut()
                            .filter(|_| {
                                active
                                    || activity.output_quiet < quiet_frames
                                    || activity.input_quiet
                                        < shared
                                            .tail
                                            .load(Ordering::Acquire)
                                            .saturating_add(shared.latency.load(Ordering::Acquire))
                            })
                            .map(|m| m.begin(block.deadline));
                        if !offline {
                            activity.hear(input);
                        }
                        let next = frames();
                        // Some devices ask for a few frames more or less each time.
                        if !offline && next.abs_diff(current) > current / 8 {
                            current = next;
                            make_realtime(period(current));
                        }
                        if silence {
                            processor.silence();
                        }
                        if let Some([l, r]) = block.detector {
                            processor.side_chain(l, r);
                        }
                        processor.process(
                            &block.transport,
                            input,
                            block.deadline,
                            block.left,
                            block.right,
                        );
                        let mut sent = block.sent;
                        let sent_notes = processor.sent_notes();
                        sent.write(sent_notes);
                        let refused = processor.has_refused();
                        let look_for_sound =
                            !offline && !active && !refused && sent_notes.is_empty();
                        let frames = block.left.len();
                        let extra_sound = shared.write_outputs(&*processor, frames, look_for_sound);
                        if !offline {
                            activity.input_quiet = if active {
                                0
                            } else {
                                activity.input_quiet.saturating_add(frames as u32)
                            };
                            activity.output_quiet = if look_for_sound
                                && !extra_sound
                                && !has_signal(block.left, block.right)
                            {
                                activity.output_quiet.saturating_add(frames as u32)
                            } else {
                                0
                            };
                        }
                        if refused {
                            missed.refused(block.notes);
                        } else if was_refused {
                            missed.sent(&[]);
                        }
                        was_refused = refused;
                        shared
                            .refused
                            .store((offline && refused).into(), Ordering::Relaxed);
                    });
                    // A wake for an edit can fall between two callbacks.
                    // Allow the next block to carry it while audio is running.
                    if served {
                        last_block = Some(Instant::now());
                        // A quiet block that ran late can also hold up the next active block.
                        if !offline && shared.late_nanos.load(Ordering::Relaxed) != 0 {
                            activity.output_quiet = 0;
                        }
                    } else if last_block.is_none_or(|at| at.elapsed() >= 2 * period(current)) {
                        let _guard = AudioThreadGuard::enter();
                        shared.flush.fetch_add(1, Ordering::Relaxed);
                        processor.flush();
                        shared.flush.fetch_add(1, Ordering::Relaxed);
                    }
                }
                processor.stop();
                processor
            }
        });
        Self {
            thread,
            shared,
            stop,
            group,
            // It has no deadline, and leaves the fast cores to what plays.
            needs_group: !offline,
            refused,
        }
    }

    /// Lets another thread `make` the workgroup, and logs it if macOS refuses. Call it often.
    ///
    /// The first workgroup of a process starts CoreAudio there. That takes 20 to 200 ms, and a
    /// second or more if many processes do it at once. The plugin plays outside until then.
    fn look_after_workgroup(
        &mut self,
        make: impl FnOnce() -> io::Result<Workgroup> + Send + 'static,
    ) {
        if let Some(error) = self.take_refusal() {
            // It plays, too, but macOS leaves it on the slow cores for longer.
            eprintln!("moss-host: the plugin computes outside of a workgroup: {error}");
        }
        if mem::take(&mut self.needs_group) {
            let (group, refused) = (self.group.clone(), self.refused.clone());
            thread::spawn(move || match make() {
                Ok(made) => _ = group.set(made),
                Err(error) => refuse(&refused, &error),
            });
        }
    }

    fn take_refusal(&self) -> Option<io::Error> {
        let error = self.refused.swap(0, Ordering::Relaxed);
        (error != 0).then(|| io::Error::from_raw_os_error(error))
    }

    /// Returns the processor, so that it is dropped on the main thread. Waits for
    /// the block that is being processed.
    fn stop(self) -> Option<Box<dyn HostedProcessor>> {
        self.stop.store(true, Ordering::Relaxed);
        self.shared.wake_plugin();
        // Fails if the thread has panicked. Then there is nothing left to drop.
        self.thread.join().ok()
    }
}

/// Leaves the error for the main thread, because the audio thread must not write a log.
fn refuse(refused: &AtomicI32, error: &io::Error) {
    let error = error.raw_os_error().unwrap_or(libc::ENOTSUP);
    refused.store(error, Ordering::Relaxed);
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the class does not
    // implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = &'static SharedMemory]
    #[name = "MossPluginMenuTarget"]
    struct MenuTarget;

    // SAFETY: `NSObjectProtocol` has no safety requirements.
    unsafe impl NSObjectProtocol for MenuTarget {}

    impl MenuTarget {
        /// Quits the app, not just this process. The user sees only one app.
        #[unsafe(method(quitApp:))]
        fn quit_app(&self, _sender: *mut NSObject) {
            let shared = objc2::DefinedClass::ivars(self);
            shared.quit_requested.store(QUIT, Ordering::Relaxed);
        }
    }
);

impl MenuTarget {
    fn new(shared: &'static SharedMemory, main_thread: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(main_thread).set_ivars(shared);
        // SAFETY: the plain initialiser of `NSObject`.
        unsafe { msg_send![super(this), init] }
    }
}

/// A menu that is never visible, but gives plugin windows their shortcuts.
fn main_menu(target: &MenuTarget, main_thread: MainThreadMarker) -> Retained<NSMenu> {
    let item = |title: &str, action: Option<Sel>, key: &str| {
        // SAFETY: the actions are standard ones that AppKit sends to the window or
        // text field in front, except for `quitApp:`, whose target is set below.
        unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(main_thread),
                &NSString::from_str(title),
                action,
                &NSString::from_str(key),
            )
        }
    };
    let quit = item("Quit Moss", Some(sel!(quitApp:)), "q");
    // SAFETY: the target implements the action, and lives as long as the process.
    unsafe { quit.setTarget(Some(target)) };
    let menus = [
        vec![quit, item("Close", Some(sel!(performClose:)), "w")],
        vec![
            item("Undo", Some(sel!(undo:)), "z"),
            item("Redo", Some(sel!(redo:)), "Z"),
            item("Cut", Some(sel!(cut:)), "x"),
            item("Copy", Some(sel!(copy:)), "c"),
            item("Paste", Some(sel!(paste:)), "v"),
            item("Select All", Some(sel!(selectAll:)), "a"),
        ],
    ];
    let main_menu = NSMenu::new(main_thread);
    for items in menus {
        let menu = NSMenu::new(main_thread);
        for item in items {
            menu.addItem(&item);
        }
        let holder = item("", None, "");
        holder.setSubmenu(Some(&menu));
        main_menu.addItem(&holder);
    }
    main_menu
}

#[cfg(test)]
mod tests {
    use moss_audio_engine::{AudioProcessor, host_time_from_nanos};

    use super::super::workgroup::{Membership, has_begun, is_in_one, told};
    use super::*;

    struct Period;

    impl HostedProcessor for Period {
        fn flush(&mut self) {}
    }

    impl AudioProcessor for Period {
        fn process(
            &mut self,
            _: &Transport,
            _: &[NoteEvent],
            _: Instant,
            left: &mut [f32],
            _: &mut [f32],
        ) {
            let mut count = libc::THREAD_TIME_CONSTRAINT_POLICY_COUNT;
            let mut default = 0;
            // SAFETY: the policy is a plain C struct, and only this thread writes it.
            unsafe {
                let mut policy: libc::thread_time_constraint_policy = std::mem::zeroed();
                let result = libc::thread_policy_get(
                    libc::pthread_mach_thread_np(libc::pthread_self()),
                    libc::THREAD_TIME_CONSTRAINT_POLICY as libc::thread_policy_flavor_t,
                    (&raw mut policy).cast(),
                    &mut count,
                    &mut default,
                );
                if result == libc::KERN_SUCCESS {
                    left[0] = policy.period as f32;
                }
            }
        }
    }

    const CONFIG: AudioConfig = AudioConfig {
        sample_rate: 48_000.0,
        buffer_frames: 512,
    };
    const TRANSPORT: Transport = Transport {
        playing: false,
        bpm: 120.0,
        position_beats: 0.0,
        time_signature: (4, 4),
        bar_start_beats: 0.0,
        bar: 0,
        position_samples: 0,
        continuous_samples: 0,
        loop_beats: None,
    };

    /// Plays whether it computes in a workgroup, whether macOS knows that it does, and how much
    /// time macOS believes it has.
    struct Inside;

    impl HostedProcessor for Inside {
        fn flush(&mut self) {}
    }

    impl AudioProcessor for Inside {
        fn process(
            &mut self,
            _: &Transport,
            _: &[NoteEvent],
            _: Instant,
            left: &mut [f32],
            _: &mut [f32],
        ) {
            let is_inside = is_in_one();
            left[0] = is_inside.into();
            left[1] = (is_inside && has_begun()).into();
            left[2] = if is_inside { told() as f32 } else { 0. };
        }
    }

    /// Sends a block, and returns what the plugin has made of it.
    fn block(shared: &SharedMemory, deadline: Instant) -> [f32; 3] {
        let (mut left, mut right) = ([0.5; 3], [0.; 3]);
        let notes = std::iter::empty();
        assert!(shared.send(&TRANSPORT, notes, deadline, &left, &right, None));
        assert!(shared.receive_result(soon() + LONG, || false, &mut left, &mut right));
        left
    }

    const LONG: Duration = Duration::from_secs(30);
    const OUTSIDE: [f32; 3] = [0.; 3];

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(1)
    }

    /// Of a block that has a second: macOS hears a nearer deadline, or it takes a slow core.
    fn inside() -> [f32; 3] {
        [1., 1., host_time_from_nanos(2_000_000) as f32]
    }

    fn wait_until(mut condition: impl FnMut() -> bool) {
        let end = Instant::now() + LONG;
        while !condition() {
            assert!(Instant::now() < end, "waited too long");
        }
    }

    #[test]
    fn a_plugin_that_plays_computes_in_a_workgroup() {
        static MEMORY: OnceLock<SharedMemory> = OnceLock::new();
        let shared = MEMORY.get_or_init(SharedMemory::for_test);
        for _ in 0..2 {
            let mut audio = AudioThread::start(shared, Box::new(Inside), CONFIG, false);
            let (let_go, wait) = mpsc::channel::<()>();
            // Neither this thread nor the first block waits for the workgroup.
            audio.look_after_workgroup(move || {
                assert_eq!(
                    wait.recv_timeout(LONG),
                    Err(mpsc::RecvTimeoutError::Disconnected)
                );
                Workgroup::new()
            });
            let first = block(shared, soon());
            drop(let_go);
            wait_until(|| block(shared, soon()) != OUTSIDE);
            let next = block(shared, soon());
            shared.buffer_frames.store(32, Ordering::Relaxed);
            let shorter = block(shared, soon());
            let late = block(shared, Instant::now() - Duration::from_millis(1));
            let last = block(shared, soon());
            let refusal = audio.take_refusal();
            drop(audio.stop());
            assert_eq!(first, OUTSIDE);
            assert_eq!([next, shorter, last], [inside(); 3]);
            assert_eq!(late, [1., 1., 0.]);
            assert!(refusal.is_none(), "{refusal:?}");
        }
    }

    const FRAMES: usize = 480;
    const QUIET_BLOCKS: usize = 100;

    struct ReportsInterval {
        reports: rtrb::Producer<bool>,
        tone: Arc<AtomicBool>,
        extra_output: bool,
    }

    impl HostedProcessor for ReportsInterval {}

    impl AudioProcessor for ReportsInterval {
        fn process(
            &mut self,
            transport: &Transport,
            _: &[NoteEvent],
            _: Instant,
            left: &mut [f32],
            _: &mut [f32],
        ) {
            self.reports.push(told() != u64::MAX).unwrap();
            if transport.playing || (!self.extra_output && self.tone.load(Ordering::Relaxed)) {
                left.fill(0.5);
            }
        }

        fn output_pair(&self, pair: u8, _: &mut [f32], right: &mut [f32]) {
            if pair == 1 && self.tone.load(Ordering::Relaxed) {
                right.fill(0.5);
            }
        }
    }

    struct Schedule {
        shared: &'static SharedMemory,
        reports: rtrb::Consumer<bool>,
        tone: Arc<AtomicBool>,
        transport: Transport,
    }

    impl Schedule {
        fn block(
            &mut self,
            playing: bool,
            signal: f32,
            detector: Option<f32>,
            notes: &[NoteEvent],
        ) -> (bool, f32) {
            self.transport.playing = playing;
            let detector = detector.map(|sample| [[0.; MAX_BLOCK], [sample; MAX_BLOCK]]);
            let (mut left, mut right) = ([0.; FRAMES], [signal; FRAMES]);
            let receive_by = Instant::now() + LONG;
            assert!(self.shared.send(
                &self.transport,
                notes.iter().copied(),
                receive_by + LONG,
                &left,
                &right,
                detector.as_ref(),
            ));
            assert!(
                self.shared
                    .receive_result(receive_by, || false, &mut left, &mut right)
            );
            self.transport.continuous_samples += FRAMES as i64;
            (self.reports.pop().unwrap(), left[0])
        }

        fn quiet(&mut self, blocks: usize) -> bool {
            let mut interval = false;
            for _ in 0..blocks {
                interval = self.block(false, 0., None, &[]).0;
            }
            interval
        }
    }

    fn check_schedule(shared: &'static SharedMemory, check: impl FnOnce(&mut Schedule)) {
        let (reports, heard) = rtrb::RingBuffer::new(1);
        let tone = Arc::new(AtomicBool::new(false));
        let probe = ReportsInterval {
            reports,
            tone: tone.clone(),
            extra_output: shared.output_mask() != 0,
        };
        let mut audio = AudioThread::start(shared, Box::new(probe), CONFIG, false);
        audio.look_after_workgroup(Workgroup::new);
        let mut schedule = Schedule {
            shared,
            reports: heard,
            tone,
            transport: TRANSPORT,
        };
        let result = panic::catch_unwind(AssertUnwindSafe(|| {
            wait_until(|| schedule.block(true, 0., None, &[]).0);
            assert!(schedule.quiet(1));
            check(&mut schedule);
        }));
        drop(audio.stop());
        if let Err(error) = result {
            panic::resume_unwind(error);
        }
    }

    #[test]
    fn a_quiet_plugin_opens_an_interval_on_the_first_playing_block() {
        static MEMORY: OnceLock<SharedMemory> = OnceLock::new();
        check_schedule(MEMORY.get_or_init(SharedMemory::for_test), |schedule| {
            assert!(!schedule.quiet(QUIET_BLOCKS + 1));
            assert_eq!(schedule.block(true, 0., None, &[]), (true, 0.5));
        });
    }

    #[test]
    fn a_transport_change_opens_an_interval_while_stopped() {
        static MEMORY: OnceLock<SharedMemory> = OnceLock::new();
        check_schedule(MEMORY.get_or_init(SharedMemory::for_test), |schedule| {
            assert!(!schedule.quiet(QUIET_BLOCKS + 1));
            schedule.transport.bpm = 132.;
            assert!(schedule.quiet(1));
            assert!(!schedule.quiet(QUIET_BLOCKS + 1));

            schedule.transport.position_beats = 1.;
            schedule.transport.position_samples = 21_818;
            assert!(schedule.quiet(1));
            assert!(!schedule.quiet(QUIET_BLOCKS + 1));
        });
    }

    #[test]
    fn a_parameter_revision_opens_an_interval_while_stopped() {
        static MEMORY: OnceLock<SharedMemory> = OnceLock::new();
        let shared = MEMORY.get_or_init(SharedMemory::for_test);
        check_schedule(shared, |schedule| {
            assert!(!schedule.quiet(QUIET_BLOCKS + 1));
            shared.parameter_revision.store(1, Ordering::Release);
            assert!(schedule.quiet(1));
            assert!(!schedule.quiet(QUIET_BLOCKS + 1));
        });
    }

    #[test]
    fn a_reported_tail_and_latency_keep_the_interval_through_a_silent_gap() {
        static MEMORY: OnceLock<SharedMemory> = OnceLock::new();
        let shared = MEMORY.get_or_init(SharedMemory::for_test);
        shared
            .tail
            .store((2 * QUIET_BLOCKS * FRAMES) as u32, Ordering::Release);
        shared.latency.store(FRAMES as u32, Ordering::Release);
        check_schedule(shared, |schedule| {
            assert!(schedule.quiet(2 * QUIET_BLOCKS));
            assert!(schedule.quiet(1));
            assert!(!schedule.quiet(1));
        });
    }

    #[test]
    fn live_audio_and_side_chain_open_an_interval_on_the_first_block() {
        static MEMORY: OnceLock<SharedMemory> = OnceLock::new();
        check_schedule(MEMORY.get_or_init(SharedMemory::for_test), |schedule| {
            assert!(!schedule.quiet(QUIET_BLOCKS + 1));
            assert!(!schedule.block(false, 0., Some(0.), &[]).0);
            assert!(schedule.block(false, 0., Some(0.25), &[]).0);
            assert!(!schedule.quiet(QUIET_BLOCKS + 1));
            assert!(schedule.block(false, 0.25, None, &[]).0);
        });
    }

    #[test]
    fn a_late_quiet_block_brings_the_interval_back() {
        static MEMORY: OnceLock<SharedMemory> = OnceLock::new();
        let shared = MEMORY.get_or_init(SharedMemory::for_test);
        check_schedule(shared, |schedule| {
            assert!(!schedule.quiet(QUIET_BLOCKS + 1));
            let late = Instant::now() - Duration::from_millis(1);
            let (mut left, mut right) = ([0.; FRAMES], [0.; FRAMES]);
            assert!(shared.send(&TRANSPORT, std::iter::empty(), late, &left, &right, None));
            assert!(shared.receive_result(Instant::now() + LONG, || false, &mut left, &mut right));
            assert!(!schedule.reports.pop().unwrap());
            assert!(schedule.quiet(1));
            assert!(!schedule.quiet(QUIET_BLOCKS));
        });
    }

    #[test]
    fn held_keys_and_pedal_keep_an_interval_while_stopped() {
        static MEMORY: OnceLock<SharedMemory> = OnceLock::new();
        check_schedule(MEMORY.get_or_init(SharedMemory::for_test), |schedule| {
            assert!(!schedule.quiet(QUIET_BLOCKS + 1));
            let key = |kind| NoteEvent {
                offset: 7,
                key: 60,
                kind,
            };
            let control = |controller, value| NoteEvent {
                offset: 7,
                key: 0,
                kind: NoteKind::Control { controller, value },
            };
            let pedal = |value| control(64, value);
            let strike = key(NoteKind::On { velocity: 1. });
            assert!(schedule.block(false, 0., None, &[strike]).0);
            assert!(schedule.quiet(QUIET_BLOCKS + 1));
            assert!(
                schedule
                    .block(false, 0., None, &[pedal(1.), key(NoteKind::Off)])
                    .0
            );
            assert!(schedule.quiet(QUIET_BLOCKS + 1));
            assert!(schedule.block(false, 0., None, &[pedal(0.)]).0);
            assert!(!schedule.quiet(QUIET_BLOCKS + 1));
            let knob = key(NoteKind::Parameter { id: 1, value: 0.5 });
            assert!(schedule.block(false, 0., None, &[knob]).0);
            let hold = [strike, control(69, 1.), control(123, 0.)];
            assert!(schedule.block(false, 0., None, &hold).0);
            assert!(schedule.quiet(QUIET_BLOCKS + 1));
            assert!(schedule.block(false, 0., None, &[control(121, 0.)]).0);
            assert!(!schedule.quiet(QUIET_BLOCKS + 1));
        });
    }

    #[test]
    fn a_generator_still_makes_sound_after_a_quiet_gap() {
        static MEMORY: OnceLock<SharedMemory> = OnceLock::new();
        check_schedule(MEMORY.get_or_init(SharedMemory::for_test), |schedule| {
            assert!(!schedule.quiet(QUIET_BLOCKS + 1));
            schedule.tone.store(true, Ordering::Relaxed);
            assert_eq!(schedule.block(false, 0., None, &[]), (false, 0.5));
            assert_eq!(schedule.block(false, 0., None, &[]), (true, 0.5));
            schedule.tone.store(false, Ordering::Relaxed);
            assert!(schedule.quiet(QUIET_BLOCKS));
            assert!(!schedule.quiet(1));
        });
    }

    #[test]
    fn a_connected_extra_output_also_keeps_the_interval() {
        static MEMORY: OnceLock<SharedMemory> = OnceLock::new();
        let shared = MEMORY.get_or_init(|| SharedMemory::with_outputs(2).unwrap().0);
        check_schedule(shared, |schedule| {
            assert!(!schedule.quiet(QUIET_BLOCKS + 1));
            schedule.tone.store(true, Ordering::Relaxed);
            assert_eq!(schedule.block(false, 0., None, &[]), (false, 0.));
            let (mut left, mut right) = ([0.; FRAMES], [0.; FRAMES]);
            shared.read_output(1, &mut left, &mut right);
            assert_eq!(right, [0.5; FRAMES]);
            assert!(schedule.quiet(QUIET_BLOCKS + 1));
        });
    }

    #[test]
    fn a_plugin_editor_keeps_receiving_blocks_with_an_interval() {
        static MEMORY: OnceLock<SharedMemory> = OnceLock::new();
        let shared = MEMORY.get_or_init(SharedMemory::for_test);
        check_schedule(shared, |schedule| {
            assert!(!schedule.quiet(QUIET_BLOCKS + 1));
            shared.publish_editor(true);
            assert!(schedule.quiet(QUIET_BLOCKS + 1));
            shared.publish_editor(false);
            assert!(!schedule.quiet(QUIET_BLOCKS + 1));
            shared.setting.store(1, Ordering::Relaxed);
            assert!(schedule.quiet(1));
            shared.setting.store(0, Ordering::Relaxed);
            assert!(!schedule.quiet(QUIET_BLOCKS + 1));
        });
    }

    #[test]
    fn a_render_needs_no_workgroup() {
        static MEMORY: OnceLock<SharedMemory> = OnceLock::new();
        let shared = MEMORY.get_or_init(SharedMemory::for_test);
        let mut audio = AudioThread::start(shared, Box::new(Inside), CONFIG, true);
        let (ask, is_asked) = mpsc::channel();
        audio.look_after_workgroup(move || {
            ask.send(()).unwrap();
            Workgroup::new()
        });
        let result = block(shared, soon());
        drop(audio.stop());
        assert_eq!(result, OUTSIDE);
        assert!(is_asked.recv().is_err());
    }

    /// Stays in a workgroup of its own from its first block on.
    struct Elsewhere(Option<Membership<'static>>);

    // SAFETY: it gets the membership on the audio thread, and `stop` drops it there.
    unsafe impl Send for Elsewhere {}

    impl HostedProcessor for Elsewhere {
        fn stop(&mut self) {
            self.0 = None;
        }
    }

    impl AudioProcessor for Elsewhere {
        fn process(
            &mut self,
            _: &Transport,
            _: &[NoteEvent],
            _: Instant,
            left: &mut [f32],
            _: &mut [f32],
        ) {
            static OWN: OnceLock<Workgroup> = OnceLock::new();
            let own = OWN.get_or_init(|| Workgroup::new().unwrap());
            self.0.get_or_insert_with(|| own.join().unwrap());
            left[0] = 1.;
        }
    }

    #[test]
    fn a_plugin_that_macos_refuses_plays_and_says_so_once() {
        static MEMORY: OnceLock<SharedMemory> = OnceLock::new();
        let shared = MEMORY.get_or_init(SharedMemory::for_test);
        let processors: [Box<dyn HostedProcessor>; 2] =
            [Box::new(Inside), Box::new(Elsewhere(None))];
        // One gets no workgroup, and the other one is in another one already.
        for (processor, expected) in processors.into_iter().zip([libc::EPERM, libc::EALREADY]) {
            let mut audio = AudioThread::start(shared, processor, CONFIG, false);
            let first = block(shared, soon());
            audio.look_after_workgroup(move || match expected {
                libc::EPERM => Err(io::Error::from_raw_os_error(libc::EPERM)),
                _ => Workgroup::new(),
            });
            let mut refusal = None;
            wait_until(|| {
                assert_eq!(block(shared, soon()), first);
                refusal = audio.take_refusal();
                refusal.is_some()
            });
            assert_eq!(block(shared, soon()), first);
            let again = audio.take_refusal();
            drop(audio.stop());
            assert_eq!(refusal.unwrap().raw_os_error(), Some(expected));
            assert!(again.is_none(), "{again:?}");
        }
    }

    #[test]
    fn realtime_period_follows_the_callback_size() {
        static MEMORY: OnceLock<SharedMemory> = OnceLock::new();
        let shared = MEMORY.get_or_init(SharedMemory::for_test);
        let audio = AudioThread::start(shared, Box::new(Period), CONFIG, false);
        let period = |frames| {
            shared.buffer_frames.store(frames, Ordering::Relaxed);
            let deadline = Instant::now() + Duration::from_secs(1);
            let mut left = [0.0];
            assert!(shared.send(
                &TRANSPORT,
                std::iter::empty(),
                deadline,
                &left,
                &[0.0],
                None
            ));
            assert!(shared.receive_result(deadline, || false, &mut left, &mut [0.0]));
            left[0]
        };
        let initial = period(512);
        let similar = period(471);
        let short = period(32);
        let split = period(2048);
        drop(audio.stop());
        assert!(initial > 0.0 && short > 0.0);
        assert_eq!(similar, initial);
        assert!((initial / short - 16.0).abs() < 0.01, "{initial} / {short}");
        assert_eq!(split, initial);

        let audio = AudioThread::start(shared, Box::new(Period), CONFIG, true);
        assert_eq!(period(512), 0.0);
        assert_eq!(period(32), 0.0);
        drop(audio.stop());
    }

    struct Listener {
        heard: rtrb::Producer<NoteEvent>,
        refused: bool,
    }

    impl HostedProcessor for Listener {
        fn has_refused(&self) -> bool {
            self.refused
        }
    }

    impl AudioProcessor for Listener {
        fn process(
            &mut self,
            _: &Transport,
            notes: &[NoteEvent],
            _: Instant,
            left: &mut [f32],
            _: &mut [f32],
        ) {
            self.refused = left[0] != 0.;
            for &note in notes {
                self.heard.push(note).unwrap();
            }
        }
    }

    #[test]
    fn after_a_refusal_only_releases_and_values_come_again() {
        static MEMORY: OnceLock<SharedMemory> = OnceLock::new();
        let shared = MEMORY.get_or_init(SharedMemory::for_test);
        let event = |offset, key, kind| NoteEvent { offset, key, kind };
        let on = NoteKind::On { velocity: 1. };
        let off = NoteKind::Off;
        let pedal = NoteKind::Control {
            controller: 64,
            value: 0.,
        };
        let pressure = NoteKind::Pressure(0.5);
        let wheel = NoteKind::PitchBend(0.);
        let point = NoteKind::Parameter { id: 7, value: 0.25 };
        let first = [
            event(1, 60, off),
            event(2, 61, on),
            event(3, 62, off),
            event(4, 62, on),
            event(5, 63, off),
            event(6, 0, pedal),
            event(7, 0, pressure),
            event(8, 0, wheel),
            event(9, 0, point),
        ];
        let values = [pedal, pressure, wheel, point].map(|kind| event(0, 0, kind));
        let again = event(3, 63, on);
        for offline in [false, true] {
            let (heard, mut received) = rtrb::RingBuffer::new(32);
            let listener = Listener {
                heard,
                refused: false,
            };
            let audio = AudioThread::start(shared, Box::new(listener), CONFIG, offline);
            let mut block = |refuse: bool, notes: &[NoteEvent]| {
                let deadline = Instant::now() + Duration::from_secs(1);
                let mut left = [if refuse { 1. } else { 0. }; 16];
                let mut right = [0.; 16];
                assert!(shared.send(
                    &TRANSPORT,
                    notes.iter().copied(),
                    deadline,
                    &left,
                    &right,
                    None
                ));
                assert!(shared.receive_result(deadline, || false, &mut left, &mut right));
                assert_eq!(
                    shared.refused.load(Ordering::Relaxed) != 0,
                    offline && refuse
                );
                std::iter::from_fn(|| received.pop().ok()).collect::<Vec<_>>()
            };
            let original = block(true, &first);
            let second = block(true, &[again]);
            let third = block(false, &[]);
            let last = block(false, &[]);
            drop(audio.stop());
            assert_eq!(original, first);
            let [pedal, pressure, wheel, point] = values;
            let up = event(0, 60, off);
            assert_eq!(
                second,
                [up, event(0, 63, off), pedal, pressure, wheel, point, again]
            );
            assert_eq!(third, [up, pedal, pressure, wheel, point]);
            assert!(last.is_empty());
        }
    }
}
