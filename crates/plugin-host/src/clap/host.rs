//! Host callbacks. Only the main thread touches the timer list.
use super::abi::*;
use crate::parameters::gestures::EditQueue;
use std::cell::RefCell;
use std::ffi::{CStr, c_char, c_void};
use std::io::Write;
use std::ptr;
use std::sync::atomic::{
    AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};
use std::time::{Duration, Instant};

pub fn thread() -> usize {
    // SAFETY: pthread_self takes no arguments.
    unsafe { libc::pthread_self() as usize }
}

struct Timer {
    id: u32,
    period: Duration,
    next: Instant,
}

#[derive(Default)]
pub struct Requests {
    main: usize,
    pub audio: AtomicUsize,
    pub restart: AtomicBool,
    pub active: AtomicBool,
    pub resume: AtomicBool,
    pub callback: AtomicBool,
    pub flush: AtomicBool,
    pub process: AtomicBool,
    pub rescan: AtomicU32,
    pub changes: AtomicU32,
    /// The latency or the tail has changed.
    pub timing: AtomicBool,
    /// Until the next call on the audio thread, values from the plugin come from
    /// settings that were just loaded, not from a person.
    pub loaded: AtomicBool,
    pub setting: AtomicBool,
    pub refused: AtomicBool,
    pub edits: EditQueue,
    pub size: AtomicU64,
    pub visibility: AtomicU8,
    pub closed: AtomicU8,
    pub hints: AtomicBool,
    timers: RefCell<Vec<Timer>>,
    timer_id: AtomicU32,
    logs: [Line; 16],
}

impl Requests {
    pub fn new() -> Box<Self> {
        Box::new(Self {
            main: thread(),
            ..Self::default()
        })
    }

    pub fn host(&self) -> Box<Host> {
        Box::new(Host {
            version: VERSION,
            data: ptr::from_ref(self).cast_mut().cast(),
            name: c"Moss".as_ptr(),
            vendor: c"Moss".as_ptr(),
            url: c"".as_ptr(),
            host_version: concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr().cast(),
            get_extension: Some(extension),
            request_restart: Some(restart),
            request_process: Some(process),
            request_callback: Some(callback),
        })
    }

    pub fn due(&self) -> Vec<u32> {
        let now = Instant::now();
        self.timers
            .borrow_mut()
            .iter_mut()
            .filter_map(|t| {
                if t.next > now {
                    return None;
                }
                // Keep the rate, although the run loop looks only every 10 ms.
                t.next = (t.next + t.period).max(now);
                Some(t.id)
            })
            .collect()
    }

    pub fn registered(&self, id: u32) -> bool {
        self.timers.borrow().iter().any(|t| t.id == id)
    }

    pub fn print_logs(&self) {
        for line in &self.logs {
            if line.state.load(Acquire) != 2 {
                continue;
            }
            let bytes = line.bytes.each_ref().map(|b| b.load(Relaxed));
            let text: String = String::from_utf8_lossy(&bytes)
                .chars()
                .take_while(|c| *c != '\0')
                .filter(|c| !c.is_control())
                .collect();
            let _ = writeln!(std::io::stderr(), "CLAP: {text}");
            line.state.store(0, Release);
        }
    }
}

fn requests<'a>(host: *const Host) -> Option<&'a Requests> {
    // SAFETY: callbacks receive the host passed at creation. Both boxes
    // live until destroy returns. The plugin can also pass null.
    unsafe { host.as_ref()?.data.cast::<Requests>().as_ref() }
}

extern "C" fn main_thread(h: *const Host) -> bool {
    requests(h).is_some_and(|r| r.main == thread())
}
extern "C" fn audio_thread(h: *const Host) -> bool {
    requests(h).is_some_and(|r| r.audio.load(Relaxed) == thread())
}
extern "C" fn restart(h: *const Host) {
    if let Some(r) = requests(h) {
        r.restart.store(true, Release)
    }
}
extern "C" fn process(h: *const Host) {
    if let Some(r) = requests(h) {
        r.process.store(true, Release)
    }
}
extern "C" fn callback(h: *const Host) {
    if let Some(r) = requests(h) {
        r.callback.store(true, Release)
    }
}
extern "C" fn flush(h: *const Host) {
    if let Some(r) = requests(h) {
        r.flush.store(true, Release)
    }
}
extern "C" fn dirty(h: *const Host) {
    if let Some(r) = requests(h) {
        r.changes.fetch_add(1, Relaxed);
    }
}
// CLAP wants a restart for a new latency. Several frameworks only call this.
extern "C" fn timing(h: *const Host) {
    if let Some(r) = requests(h) {
        r.timing.store(true, Release)
    }
}
extern "C" fn rescan(h: *const Host, flags: u32) {
    if let Some(r) = requests(h) {
        r.rescan.fetch_or(flags, Release);
        if flags & PARAM_RESCAN_VALUES != 0 {
            dirty(h)
        }
        if flags & PARAM_RESCAN_ALL != 0 && r.active.load(Acquire) {
            restart(h)
        }
    }
}
extern "C" fn clear(_: *const Host, _: u32, _: u32) {} // No mappings kept in the child.
extern "C" fn ports(h: *const Host, _: u32) {
    if requests(h).is_some_and(|r| r.active.load(Acquire)) {
        restart(h)
    }
}
extern "C" fn supported(_: *const Host, flag: u32) -> bool {
    flag == AUDIO_PORTS_RESCAN_NAMES
}
extern "C" fn dialects(_: *const Host) -> u32 {
    DIALECT_CLAP | DIALECT_MIDI
}
extern "C" fn hints(h: *const Host) {
    if let Some(r) = requests(h) {
        r.hints.store(true, Release)
    }
}
extern "C" fn resize(h: *const Host, w: u32, height: u32) -> bool {
    let Some(r) = requests(h) else { return false };
    if super::editor::size(w, height).is_none() {
        return false;
    }
    r.size
        .store((u64::from(w) << 32) | u64::from(height), Release);
    true
}
extern "C" fn show(h: *const Host) -> bool {
    let Some(r) = requests(h) else { return false };
    r.visibility.store(1, Release);
    true
}
extern "C" fn hide(h: *const Host) -> bool {
    let Some(r) = requests(h) else { return false };
    r.visibility.store(2, Release);
    true
}
extern "C" fn closed(h: *const Host, destroyed: bool) {
    if let Some(r) = requests(h) {
        r.closed.store(if destroyed { 2 } else { 1 }, Release)
    }
}

extern "C" fn register(h: *const Host, ms: u32, out: *mut u32) -> bool {
    let Some(r) = requests(h).filter(|r| r.main == thread()) else {
        return false;
    };
    if out.is_null() {
        return false;
    }
    let mut timers = r.timers.borrow_mut();
    if timers.len() >= 1024 {
        return false;
    }
    let id = r.timer_id.fetch_add(1, Relaxed);
    if id == INVALID_ID || timers.iter().any(|t| t.id == id) {
        return false;
    }
    let period = Duration::from_millis(ms.max(15).into());
    timers.push(Timer {
        id,
        period,
        next: Instant::now() + period,
    });
    // SAFETY: non-null result supplied by the plugin.
    unsafe { out.write_unaligned(id) };
    true
}

extern "C" fn unregister(h: *const Host, id: u32) -> bool {
    let Some(r) = requests(h).filter(|r| r.main == thread()) else {
        return false;
    };
    let mut timers = r.timers.borrow_mut();
    let Some(i) = timers.iter().position(|t| t.id == id) else {
        return false;
    };
    timers.swap_remove(i);
    true
}

// Stderr can block. Reserve a line and leave printing to the run loop.
struct Line {
    state: AtomicU8,
    bytes: [AtomicU8; 1024],
}
impl Default for Line {
    fn default() -> Self {
        Self {
            state: AtomicU8::new(0),
            bytes: [const { AtomicU8::new(0) }; 1024],
        }
    }
}
extern "C" fn log(h: *const Host, severity: i32, msg: *const c_char) {
    if severity < LOG_WARNING || msg.is_null() {
        return;
    }
    let Some(r) = requests(h) else { return };
    let Some(line) = r
        .logs
        .iter()
        .find(|l| l.state.compare_exchange(0, 1, Acquire, Relaxed).is_ok())
    else {
        return;
    };
    for (i, b) in line.bytes.iter().enumerate() {
        // SAFETY: the message is a C string, read up to its first null.
        let c = unsafe { *msg.add(i) } as u8;
        b.store(c, Relaxed);
        if c == 0 {
            break;
        }
    }
    line.state.store(2, Release);
}

extern "C" fn extension(_: *const Host, id: *const c_char) -> *const c_void {
    if id.is_null() {
        return ptr::null();
    }
    // SAFETY: id is a C string borrowed for this call. All tables are static.
    let name = unsafe { CStr::from_ptr(id) };
    fn table<T>(t: &'static T) -> *const c_void {
        ptr::from_ref(t).cast()
    }
    match name {
        n if n == EXT_PARAMS => table(&HostParams {
            rescan: Some(rescan),
            clear: Some(clear),
            request_flush: Some(flush),
        }),
        n if n == EXT_STATE => table(&HostState {
            mark_dirty: Some(dirty),
        }),
        n if n == EXT_LATENCY => table(&HostLatency {
            changed: Some(timing),
        }),
        n if n == EXT_TAIL => table(&HostTail {
            changed: Some(timing),
        }),
        n if n == EXT_GUI => table(&HostGui {
            resize_hints_changed: Some(hints),
            request_resize: Some(resize),
            request_show: Some(show),
            request_hide: Some(hide),
            closed: Some(closed),
        }),
        n if n == EXT_THREAD_CHECK => table(&HostThreadCheck {
            is_main_thread: Some(main_thread),
            is_audio_thread: Some(audio_thread),
        }),
        n if n == EXT_LOG => table(&HostLog { log: Some(log) }),
        n if n == EXT_AUDIO_PORTS => table(&HostAudioPorts {
            is_rescan_flag_supported: Some(supported),
            rescan: Some(ports),
        }),
        n if n == EXT_NOTE_PORTS => table(&HostNotePorts {
            supported_dialects: Some(dialects),
            rescan: Some(ports),
        }),
        n if n == EXT_TIMER_SUPPORT => table(&HostTimerSupport {
            register_timer: Some(register),
            unregister_timer: Some(unregister),
        }),
        _ => ptr::null(),
    }
}
