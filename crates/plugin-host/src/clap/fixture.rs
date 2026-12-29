//! A mono gain with a detector, a two-output instrument and a note effect without sound.
use super::abi::*;
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed},
};

pub static FAULT: AtomicUsize = AtomicUsize::new(0);

/// How much to compute for each frame, for `scripts/bench-tracks.sh`.
pub static LOAD: AtomicUsize = AtomicUsize::new(0);

/// What real plug-ins need of a processor: computing side by side, enough to fill a fast core,
/// and some memory. A slow core falls behind with both.
struct Work {
    /// A quarter of a megabyte, and nothing without a load.
    memory: Vec<[f32; 64]>,
    at: usize,
}

impl Work {
    fn new() -> Self {
        let has_load = LOAD.load(Relaxed) > 0;
        Self {
            memory: vec![[0.0; 64]; if has_load { 1024 } else { 0 }],
            at: 0,
        }
    }

    fn play(&mut self, frames: usize) {
        let length = self.memory.len();
        if length == 0 {
            return;
        }
        for _ in 0..frames {
            self.at = (self.at + 1) % length;
            let mut lanes = self.memory[(self.at + length / 2) % length];
            for _ in 0..LOAD.load(Relaxed) {
                for x in &mut lanes {
                    *x += 0.3 - *x * (0.5 + *x * 0.25);
                }
            }
            self.memory[self.at] = lanes;
        }
    }
}

struct Static<T>(T);
// SAFETY: only used for immutable descriptors pointing at static strings.
unsafe impl<T> Sync for Static<T> {}
static FX: Static<[*const c_char; 3]> = Static([
    c"audio-effect".as_ptr(),
    c"compressor".as_ptr(),
    ptr::null(),
]);
static SYNTH: Static<[*const c_char; 3]> =
    Static([c"instrument".as_ptr(), c"synthesizer".as_ptr(), ptr::null()]);
static NOTE_FX: Static<[*const c_char; 2]> = Static([c"note-effect".as_ptr(), ptr::null()]);
const fn descriptor(id: &CStr, name: &CStr, features: *const *const c_char) -> PluginDescriptor {
    PluginDescriptor {
        version: VERSION,
        id: id.as_ptr(),
        name: name.as_ptr(),
        vendor: c"Moss".as_ptr(),
        url: ptr::null(),
        manual_url: ptr::null(),
        support_url: ptr::null(),
        plugin_version: c"1".as_ptr(),
        description: ptr::null(),
        features,
    }
}
static DESCRIPTORS: Static<[PluginDescriptor; 3]> = Static([
    descriptor(c"org.moss.gain", c"Gain", FX.0.as_ptr()),
    descriptor(c"org.moss.synth", c"Synth", SYNTH.0.as_ptr()),
    descriptor(c"org.moss.octave", c"Octave", NOTE_FX.0.as_ptr()),
]);
extern "C" fn count(_: *const PluginFactory) -> u32 {
    3
}
extern "C" fn get(_: *const PluginFactory, i: u32) -> *const PluginDescriptor {
    DESCRIPTORS
        .0
        .get(i as usize)
        .map_or(ptr::null(), ptr::from_ref)
}
pub static FACTORY: PluginFactory = PluginFactory {
    get_plugin_count: Some(count),
    get_plugin_descriptor: Some(get),
    create_plugin: Some(create),
};

/// Announces a latency without asking for a restart.
pub const ONLY_TELLS_LATENCY: u32 = 1;
/// Asks for a restart in every activation.
pub const NEVER_CONTENT: u32 = 2;
/// The first parameter is a meter.
pub const METER: u32 = 4;
/// Saves nothing and refuses to read that.
pub const NO_SETTINGS: u32 = 8;
/// The note effect has an input for sound, as one that finds the notes in it.
pub const LISTENS: u32 = 16;
/// Cannot process anything now.
pub const REFUSES: u32 = 32;

#[derive(Default)]
pub struct Trace {
    pub state: AtomicU32,
    pub errors: AtomicU32,
    pub threads: [AtomicUsize; 16],
    pub states: [AtomicU32; 16],
    pub events: [AtomicU64; 16],
    pub values: [AtomicU64; 16],
    pub event_count: AtomicUsize,
    pub dialect: AtomicU32,
    pub steady: AtomicU64,
    pub flags: AtomicU32,
    pub calls: AtomicU32,
    pub ticks: AtomicU32,
    pub gestures: AtomicU32,
    pub bad: AtomicU32,
    /// Habits of real frameworks, see the constants.
    pub habits: AtomicU32,
    pub floating: AtomicU32,
    pub shown: AtomicU32,
    pub closed: AtomicU32,
    pub silent: AtomicU64,
    /// The first sample that the note effect has heard.
    pub sample: AtomicU32,
}

struct Data {
    host: *const Host,
    instrument: bool,
    /// Sends the notes that it hears an octave higher, and everything else as it is.
    octave: bool,
    trace: Arc<Trace>,
    values: [AtomicU64; 3],
    /// Fault 6: what the main thread has heard of them so far, as in Six Sines.
    known: [AtomicU64; 3],
    latency: AtomicU32,
    offline: AtomicU32,
    voice: AtomicU32,
    /// Only the audio thread asks for it.
    work: Mutex<Work>,
}

fn data<'a>(p: *const Plugin) -> &'a Data {
    // SAFETY: create installs this box and destroy releases it last.
    unsafe { &*(*p).data.cast::<Data>() }
}

#[cfg(test)]
pub fn trace(p: &Plugin) -> Arc<Trace> {
    data(p).trace.clone()
}

impl Data {
    fn check(&self, slot: usize, audio: bool, allowed: u32) {
        let t = &self.trace;
        let state = t.state.load(Relaxed);
        // SAFETY: the host and its thread check table live through destroy.
        unsafe {
            let h = &*self.host;
            let ext =
                h.get_extension.unwrap()(h, EXT_THREAD_CHECK.as_ptr()).cast::<HostThreadCheck>();
            t.threads[slot].store(libc::pthread_self() as usize, Relaxed);
            t.states[slot].store(state, Relaxed);
            if allowed & (1 << state) == 0
                || (*ext).is_audio_thread.unwrap()(h) != audio
                || (*ext).is_main_thread.unwrap()(h) == audio
            {
                t.errors.fetch_add(1, Relaxed);
            }
        }
    }
    fn tell(&self) {
        for (known, v) in self.known.iter().zip(&self.values) {
            known.store(v.load(Relaxed), Relaxed)
        }
    }
    fn has(&self, habit: u32) -> bool {
        self.trace.habits.load(Relaxed) & habit != 0
    }
    fn value(&self, i: usize) -> f64 {
        f64::from_bits(self.values[i].load(Relaxed))
    }
}

extern "C" fn create(
    _: *const PluginFactory,
    host: *const Host,
    id: *const c_char,
) -> *const Plugin {
    // SAFETY: the host passes a terminated id. Descriptor ids are static.
    let Some(d) = DESCRIPTORS
        .0
        .iter()
        .find(|d| unsafe { CStr::from_ptr(id) == CStr::from_ptr(d.id) })
    else {
        return ptr::null();
    };
    let trace = Arc::<Trace>::default();
    trace.dialect.store(DIALECT_CLAP | DIALECT_MIDI, Relaxed);
    let data = Box::new(Data {
        host,
        instrument: ptr::eq(d, &DESCRIPTORS.0[1]),
        octave: ptr::eq(d, &DESCRIPTORS.0[2]),
        trace,
        values: [1f64, 0., 0.].map(|v| AtomicU64::new(v.to_bits())),
        known: [1f64, 0., 0.].map(|v| AtomicU64::new(v.to_bits())),
        latency: AtomicU32::default(),
        offline: AtomicU32::default(),
        voice: AtomicU32::default(),
        work: Mutex::new(Work::new()),
    });
    Box::into_raw(Box::new(Plugin {
        descriptor: d,
        data: Box::into_raw(data).cast(),
        init: Some(init),
        activate: Some(activate),
        deactivate: Some(deactivate),
        destroy: Some(destroy),
        start_processing: Some(start),
        stop_processing: Some(stop),
        reset: Some(reset),
        process: Some(process),
        get_extension: Some(extension),
        on_main_thread: Some(callback),
    }))
}

// State 0 before init, 1 inactive, 2 active, 3 processing.
extern "C" fn init(p: *const Plugin) -> bool {
    let d = data(p);
    d.check(0, false, 1);
    d.trace.state.store(1, Relaxed);
    // SAFETY: host callbacks are available during init.
    unsafe {
        let h = &*d.host;
        h.request_callback.unwrap()(h);
        let timers =
            h.get_extension.unwrap()(h, EXT_TIMER_SUPPORT.as_ptr()).cast::<HostTimerSupport>();
        if !timers.is_null() {
            (*timers).register_timer.unwrap()(h, 1, &mut 0);
        }
    }
    true
}
extern "C" fn destroy(p: *const Plugin) {
    data(p).check(1, false, 2);
    // SAFETY: both boxes came from create and are released once.
    unsafe {
        let p = Box::from_raw(p.cast_mut());
        drop(Box::from_raw(p.data.cast::<Data>()));
    }
}
extern "C" fn activate(p: *const Plugin, _: f64, _: u32, _: u32) -> bool {
    let d = data(p);
    d.check(2, false, 2);
    d.latency.store(d.value(1) as u32 * 16, Relaxed);
    if d.has(NEVER_CONTENT) {
        // SAFETY: host lives until destroy.
        unsafe { (*d.host).request_restart.unwrap()(d.host) }
    }
    d.trace.state.store(2, Relaxed);
    true
}
extern "C" fn deactivate(p: *const Plugin) {
    let d = data(p);
    d.check(3, false, 4);
    d.trace.state.store(1, Relaxed)
}
extern "C" fn start(p: *const Plugin) -> bool {
    let d = data(p);
    d.check(4, true, 4);
    d.trace.state.store(3, Relaxed);
    true
}
extern "C" fn stop(p: *const Plugin) {
    let d = data(p);
    d.check(5, true, 8);
    d.trace.state.store(2, Relaxed)
}
extern "C" fn reset(p: *const Plugin) {
    let d = data(p);
    d.check(6, true, 12);
    d.voice.store(0, Relaxed)
}
extern "C" fn callback(p: *const Plugin) {
    let d = data(p);
    d.check(7, false, 14);
    d.trace.calls.fetch_add(1, Relaxed);
}
extern "C" fn timer(p: *const Plugin, _: u32) {
    data(p).trace.ticks.fetch_add(1, Relaxed);
}
extern "C" fn latency(p: *const Plugin) -> u32 {
    let d = data(p);
    d.check(8, false, 12);
    d.latency.load(Relaxed)
}
extern "C" fn tail(_: *const Plugin) -> u32 {
    u32::MAX
}
extern "C" fn render(p: *const Plugin, mode: i32) -> bool {
    let d = data(p);
    d.check(9, false, 2);
    d.offline.store(u32::from(mode == RENDER_OFFLINE), Relaxed);
    true
}

fn name(buf: &mut [c_char], name: &str) {
    for (b, c) in buf.iter_mut().zip(name.bytes()) {
        *b = c as c_char
    }
}
extern "C" fn ports(p: *const Plugin, input: bool) -> u32 {
    let d = data(p);
    d.check(10, false, 2);
    if d.trace.bad.load(Relaxed) == 1 {
        return u32::MAX;
    }
    if d.octave {
        return u32::from(input && d.has(LISTENS));
    }
    match (input, d.instrument) {
        (true, true) => 0,
        (true, false) => 3,
        (false, _) => 1 + u32::from(d.instrument) + u32::from(d.value(1) > 0.),
    }
}
extern "C" fn port(_: *const Plugin, i: u32, input: bool, out: *mut AudioPortInfo) -> bool {
    // SAFETY: host supplies one writable port descriptor.
    let info = unsafe { &mut *out };
    info.id = i;
    info.channel_count = if input && i == 2 {
        4
    } else if i == 0 {
        1
    } else {
        2
    };
    if i == 0 {
        info.flags = AUDIO_PORT_IS_MAIN
    }
    name(&mut info.name, if i == 0 { "Main" } else { "Extra" });
    true
}
extern "C" fn notes(p: *const Plugin, input: bool) -> u32 {
    let d = data(p);
    u32::from((input || d.octave) && d.trace.dialect.load(Relaxed) != 0)
}
extern "C" fn note(p: *const Plugin, _: u32, _: bool, out: *mut NotePortInfo) -> bool {
    // SAFETY: host supplies one writable descriptor.
    unsafe { (*out).supported_dialects = data(p).trace.dialect.load(Relaxed) }
    true
}

extern "C" fn params(p: *const Plugin) -> u32 {
    match data(p).trace.bad.load(Relaxed) {
        2 => u32::MAX,
        3 => 10,
        _ => 3,
    }
}
extern "C" fn info(p: *const Plugin, i: u32, out: *mut ParamInfo) -> bool {
    let d = data(p);
    d.check(11, false, 14);
    // SAFETY: host supplies a writable parameter descriptor.
    let a = unsafe { &mut *out };
    a.id = i;
    a.cookie = p.cast_mut().cast();
    a.flags = PARAM_IS_AUTOMATABLE;
    a.max_value = 2.;
    a.default_value = 0.;
    name(&mut a.module, "Main/A");
    match i {
        0 => {
            name(&mut a.name, "Gain");
            a.default_value = 1.;
            if d.has(METER) {
                a.flags = PARAM_IS_READONLY
            }
        }
        1 => {
            name(&mut a.name, "Delay");
            a.flags |= PARAM_IS_STEPPED;
            a.max_value = 4.
        }
        2 => {
            name(&mut a.name, "Mode");
            a.flags |= PARAM_IS_STEPPED | PARAM_IS_ENUM
        }
        3 => a.id = 0,
        4 => a.min_value = 3.,
        5 => a.default_value = f64::NAN,
        6 => a.max_value = f64::INFINITY,
        7 => a.name.fill(65),
        8 => a.id = INVALID_ID,
        _ => a.max_value = 0.,
    }
    true
}
extern "C" fn value(p: *const Plugin, id: u32, out: *mut f64) -> bool {
    let d = data(p);
    d.check(12, false, 14);
    if id >= 3 {
        return false;
    }
    let v = if FAULT.load(Relaxed) == 6 {
        f64::from_bits(d.known[id as usize].load(Relaxed))
    } else {
        d.value(id as usize)
    };
    // SAFETY: writable result.
    unsafe { *out = v }
    true
}
extern "C" fn text(_: *const Plugin, _: u32, v: f64, out: *mut c_char, n: u32) -> bool {
    let Ok(s) = CString::new(v.to_string()) else {
        return false;
    };
    if s.as_bytes_with_nul().len() > n as usize {
        return false;
    }
    // SAFETY: length including null fits the host buffer.
    unsafe { ptr::copy_nonoverlapping(s.as_ptr(), out, s.as_bytes_with_nul().len()) }
    true
}
extern "C" fn parse(_: *const Plugin, _: u32, s: *const c_char, out: *mut f64) -> bool {
    // SAFETY: host supplies terminated text and a writable result.
    unsafe {
        let Ok(v) = CStr::from_ptr(s).to_string_lossy().parse() else {
            return false;
        };
        *out = v;
    }
    true
}
extern "C" fn save(p: *const Plugin, s: *const OutputStream) -> bool {
    let d = data(p);
    d.check(13, false, 14);
    d.tell();
    if d.has(NO_SETTINGS) {
        return true;
    }
    for v in &d.values {
        let bytes = v.load(Relaxed).to_le_bytes();
        for part in bytes.chunks(3) {
            // SAFETY: the stream borrows this chunk only for write.
            if unsafe { (*s).write.unwrap()(s, part.as_ptr().cast(), part.len() as u64) }
                != part.len() as i64
            {
                return false;
            }
        }
    }
    true
}
extern "C" fn load(p: *const Plugin, s: *const InputStream) -> bool {
    if FAULT.load(Relaxed) == 4 {
        return true;
    }
    let d = data(p);
    d.check(14, false, 14);
    for v in &d.values {
        let mut bytes = [0; 8];
        for part in bytes.chunks_mut(5) {
            // SAFETY: each chunk is writable for the requested length.
            if unsafe { (*s).read.unwrap()(s, part.as_mut_ptr().cast(), part.len() as u64) }
                != part.len() as i64
            {
                return false;
            }
        }
        v.store(u64::from_le_bytes(bytes), Relaxed);
    }
    d.tell();
    let new = d.value(1) as u32 * 16;
    if latency(p) != new {
        // SAFETY: host and its tables live until destroy.
        unsafe {
            let h = &*d.host;
            if d.has(ONLY_TELLS_LATENCY) {
                d.latency.store(new, Relaxed);
                let table = h.get_extension.unwrap()(h, EXT_LATENCY.as_ptr());
                (*table.cast::<HostLatency>()).changed.unwrap()(h)
            } else {
                h.request_restart.unwrap()(h)
            }
        }
    }
    true
}

fn apply(p: *const Plugin, i: usize, event: *const EventHeader, out: *const OutputEvents) {
    let d = data(p);
    let t = &d.trace;
    let mut payload = 0.;
    // SAFETY: the host builds the typed events and keeps the lists alive.
    unsafe {
        match (*event).kind {
            EVENT_PARAM_VALUE => {
                let e = &*event.cast::<ParamValueEvent>();
                if e.cookie != p.cast_mut().cast() {
                    t.errors.fetch_add(1, Relaxed);
                }
                payload = e.value;
                if let Some(slot) = d.values.get(e.param_id as usize) {
                    let changed = slot.swap(e.value.to_bits(), Relaxed) != e.value.to_bits();
                    if changed && e.param_id == 1 {
                        (*d.host).request_restart.unwrap()(d.host)
                    }
                }
                (*out).try_push.unwrap()(out, event);
            }
            EVENT_NOTE_ON => {
                let e = &*event.cast::<NoteEvent>();
                match e.key {
                    key @ 0..=1 => {
                        if key == 0 {
                            libc::kill(libc::getpid(), libc::SIGKILL);
                        }
                        // Another thread can be the one that gets the signal.
                        loop {
                            std::thread::park()
                        }
                    }
                    _ => d.voice.store((e.velocity as f32).to_bits(), Relaxed),
                }
                payload = e.velocity;
            }
            EVENT_NOTE_OFF => d.voice.store(0, Relaxed),
            EVENT_NOTE_EXPRESSION => payload = (*event.cast::<NoteExpressionEvent>()).value,
            EVENT_MIDI => {
                let [a, b, c] = (*event.cast::<MidiEvent>()).data;
                payload = f64::from(u32::from_be_bytes([0, a, b, c]));
            }
            _ => {}
        }
    }
    // SAFETY: the input event remains live until process or flush returns.
    let event = unsafe { &*event };
    if i < t.events.len() {
        t.events[i].store(
            (u64::from(event.time) << 16) | u64::from(event.kind),
            Relaxed,
        );
        t.values[i].store(payload.to_bits(), Relaxed);
    }
}

fn transpose(event: *const EventHeader, out: *const OutputEvents) {
    // SAFETY: the host builds the typed events and keeps the lists alive.
    unsafe {
        let push = (*out).try_push.unwrap();
        match (*event).kind {
            EVENT_NOTE_ON | EVENT_NOTE_OFF => {
                let mut e = *event.cast::<NoteEvent>();
                e.key += 12;
                push(out, ptr::from_ref(&e).cast());
            }
            EVENT_MIDI | EVENT_NOTE_EXPRESSION => _ = push(out, event),
            _ => {}
        }
    }
}

fn emit(d: &Data, out: *const OutputEvents) {
    if d.trace.gestures.swap(0, Relaxed) == 0 {
        return;
    }
    let mut g = ParamGestureEvent {
        header: EventHeader {
            size: size_of::<ParamGestureEvent>() as u32,
            time: 1,
            kind: EVENT_PARAM_GESTURE_BEGIN,
            flags: 0,
            space_id: 0,
        },
        param_id: 0,
    };
    let mut v = ParamValueEvent {
        header: EventHeader {
            size: size_of::<ParamValueEvent>() as u32,
            time: 2,
            kind: EVENT_PARAM_VALUE,
            ..g.header
        },
        param_id: 0,
        cookie: ptr::null_mut(),
        key: -1,
        note_id: -1,
        channel: -1,
        port_index: -1,
        value: 1.5,
    };
    // SAFETY: all records are live for the duration of each push.
    unsafe {
        let push = (*out).try_push.unwrap();
        push(out, ptr::from_ref(&g).cast());
        push(out, ptr::from_ref(&v).cast());
        g.header.kind = EVENT_PARAM_GESTURE_END;
        g.header.time = 3;
        push(out, ptr::from_ref(&g).cast());
        v.header.flags = EVENT_DONT_RECORD;
        v.header.time = 4;
        v.value = 1.;
        push(out, ptr::from_ref(&v).cast());
        v.header.flags = 0;
        v.value = f64::NAN;
        push(out, ptr::from_ref(&v).cast());
        v.value = 5.;
        push(out, ptr::from_ref(&v).cast());
        v.value = 1.;
        v.header.time = u32::MAX;
        push(out, ptr::from_ref(&v).cast());
        v.header.time = 5;
        v.header.size = 1;
        push(out, ptr::from_ref(&v).cast());
        v.header.kind = 99;
        push(out, ptr::from_ref(&v).cast());
    }
}

extern "C" fn flush(p: *const Plugin, input: *const InputEvents, out: *const OutputEvents) {
    let d = data(p);
    d.check(15, true, 12);
    // SAFETY: the host supplies a complete event list during flush.
    unsafe {
        for i in 0..(*input).size.unwrap()(input) {
            apply(p, i as usize, (*input).get.unwrap()(input, i), out)
        }
    }
}

extern "C" fn process(p: *const Plugin, block: *const Process) -> i32 {
    match FAULT.load(Relaxed) {
        1 => {
            use std::io::Write;
            let mut stderr = std::io::stderr().lock();
            let _ = stderr.write_all(&[b'x'; 256 * 1024]);
            let _ = stderr.write_all(b"\nfixture\t stopped\n");
            std::process::exit(77)
        }
        2 => loop {
            std::thread::park()
        },
        _ => (),
    }
    let d = data(p);
    d.check(15, true, 8);
    let t = &d.trace;
    if t.habits.load(Relaxed) & REFUSES != 0 {
        return PROCESS_ERROR;
    }
    // SAFETY: the host supplies the declared port layout and frames and
    // keeps event lists and transport valid for this block.
    unsafe {
        let b = &*block;
        let mut work = d.work.lock().expect("nothing panics");
        work.play(b.frames as usize);
        drop(work);
        t.steady.store(b.steady_time as u64, Relaxed);
        if let Some(ctx) = b.transport.as_ref() {
            t.flags.store(ctx.flags, Relaxed)
        }
        if b.input_count == 3 {
            t.silent.store(
                (*b.inputs.add(1)).constant_mask | ((*b.inputs.add(2)).constant_mask << 8),
                Relaxed,
            )
        }
        let input = b.in_events;
        let count = (*input).size.unwrap()(input);
        t.event_count.store(count as usize, Relaxed);
        if d.octave {
            if d.has(LISTENS) {
                let sample = match b.input_count {
                    1 => *(*(*b.inputs).data32),
                    _ => f32::NAN,
                };
                t.sample.store(sample.to_bits(), Relaxed);
            }
            // The last ones first.
            for i in (0..count).rev() {
                let event = (*input).get.unwrap()(input, i);
                apply(p, i as usize, event, b.out_events);
                transpose(event, b.out_events);
            }
            return PROCESS_CONTINUE;
        }
        let mut i = 0;
        for frame in 0..b.frames as usize {
            while i < count {
                let event = (*input).get.unwrap()(input, i);
                if (*event).time as usize > frame {
                    break;
                }
                apply(p, i as usize, event, b.out_events);
                i += 1;
            }
            let sample = if FAULT.load(Relaxed) == 3 {
                f32::NAN
            } else if d.instrument {
                f32::from_bits(d.voice.load(Relaxed))
            } else {
                let main = *(*(*b.inputs).data32).add(frame);
                let aux = (*b.inputs.add(1)).data32;
                main + (*(*aux).add(frame) + *(*aux.add(1)).add(frame)) * 0.5
            } * d.value(0) as f32;
            for j in 0..b.output_count as usize {
                let port = &*b.outputs.add(j);
                for k in 0..port.channel_count as usize {
                    *(*port.data32.add(k)).add(frame) =
                        sample + j as f32 + k as f32 + d.offline.load(Relaxed) as f32;
                }
            }
        }
        emit(d, b.out_events);
    }
    PROCESS_CONTINUE
}

extern "C" fn supports(p: *const Plugin, api: *const c_char, floating: bool) -> bool {
    // SAFETY: host passes a terminated API name.
    floating == (data(p).trace.floating.load(Relaxed) != 0)
        && unsafe { CStr::from_ptr(api) } == WINDOW_API_COCOA
}
extern "C" fn gui_size(_: *const Plugin, w: *mut u32, h: *mut u32) -> bool {
    // SAFETY: both outputs point to host locals.
    unsafe {
        *w = 200;
        *h = 90
    }
    true
}
extern "C" fn parent(_: *const Plugin, parent: *const Window) -> bool {
    use objc2_app_kit::NSTextField;
    use objc2_foundation::NSString;
    let Some(main) = objc2::MainThreadMarker::new() else {
        return false;
    };
    let label = NSTextField::labelWithString(&NSString::from_str("Moss CLAP"), main);
    label.sizeToFit();
    // SAFETY: the host retains this Cocoa view until GUI destruction.
    unsafe { (&*(*parent).view.cast::<objc2_app_kit::NSView>()).addSubview(&label) }
    true
}
extern "C" fn yes(_: *const Plugin) -> bool {
    true
}
extern "C" fn show(p: *const Plugin) -> bool {
    let t = &data(p).trace;
    t.shown.fetch_add(1, Relaxed);
    // Like nih-plug, whose attached view needs no call.
    t.floating.load(Relaxed) != 0
}
extern "C" fn close(p: *const Plugin) {
    data(p).trace.closed.fetch_add(1, Relaxed);
}
extern "C" fn extension(_: *const Plugin, id: *const c_char) -> *const c_void {
    fn table<T>(t: &'static T) -> *const c_void {
        ptr::from_ref(t).cast()
    }
    // SAFETY: initialized host supplies a terminated extension name.
    let id = unsafe { CStr::from_ptr(id) };
    if id == EXT_PARAMS {
        return table(&PluginParams {
            count: Some(params),
            get_info: Some(info),
            get_value: Some(value),
            value_to_text: Some(text),
            text_to_value: Some(parse),
            flush: Some(flush),
        });
    }
    if id == EXT_AUDIO_PORTS {
        return table(&PluginAudioPorts {
            count: Some(ports),
            get: Some(port),
        });
    }
    if id == EXT_NOTE_PORTS {
        return table(&PluginNotePorts {
            count: Some(notes),
            get: Some(note),
        });
    }
    if id == EXT_STATE {
        return table(&PluginState {
            save: Some(save),
            load: Some(load),
        });
    }
    if id == EXT_TIMER_SUPPORT {
        return table(&PluginTimerSupport {
            on_timer: Some(timer),
        });
    }
    if id == EXT_LATENCY {
        return table(&PluginLatency { get: Some(latency) });
    }
    if id == EXT_TAIL {
        return table(&PluginTail { get: Some(tail) });
    }
    if id == EXT_RENDER {
        return table(&PluginRender {
            has_hard_realtime_requirement: None,
            set: Some(render),
        });
    }
    if id == EXT_GUI {
        return table(&PluginGui {
            is_api_supported: Some(supports),
            get_preferred_api: None,
            create: Some(supports),
            destroy: Some(close),
            set_scale: None,
            get_size: Some(gui_size),
            can_resize: None,
            get_resize_hints: None,
            adjust_size: None,
            set_size: None,
            set_parent: Some(parent),
            set_transient: None,
            suggest_title: None,
            show: Some(show),
            hide: Some(yes),
        });
    }
    ptr::null()
}
