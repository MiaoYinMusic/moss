//! A real VST3 plugin that hangs or dies on demand, for `tests/plugin_process.rs`.
//!
//! The left output is the input plus 0.125 for each held note. The right output is
//! the setting, a number that is also the plugin's whole state. Some notes and
//! states trigger faults, see below. [`OCTAVE`] has no sound, and sends the notes and the
//! pedal that it hears an octave higher.

#[path = "../src/vst3/test_plugin/parameters.rs"]
mod parameters;

use std::cell::Cell;
use std::ffi::{CStr, c_char, c_void};
use std::fs::OpenOptions;
use std::io::Write;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, AtomicPtr, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};
use std::{env, process, ptr, thread};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSEvent, NSEventModifierFlags, NSEventType,
    NSTextInputClient, NSTextView, NSView, NSWindow,
};
use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};
use objc2_foundation::{
    NSArray, NSAttributedString, NSNotFound, NSObjectProtocol, NSPoint, NSRange, NSRangePointer,
    NSRect, NSSize, NSString,
};
use vst3::Steinberg::Vst::BusDirections_::kInput;
use vst3::Steinberg::Vst::BusInfo_::BusFlags_::kDefaultActive;
use vst3::Steinberg::Vst::BusTypes_::kMain;
use vst3::Steinberg::Vst::Event_::EventTypes_::{
    kLegacyMIDICCOutEvent, kNoteOffEvent, kNoteOnEvent,
};
use vst3::Steinberg::Vst::MediaTypes_::{kAudio, kEvent};
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper};

// Notes that trigger a fault instead of sounding.
const DIE_IN_PROCESS: i16 = 0;
const HANG_IN_PROCESS: i16 = 1;
/// Takes longer than any block, once.
const STALL_IN_PROCESS: i16 = 2;
const WAIT_FOR_RELEASE: i16 = 3;
/// Gives this one block back without any sound.
const REFUSE_IN_PROCESS: i16 = 4;
const STALL: Duration = Duration::from_millis(150);

// States that trigger a fault instead of being loaded.
const HANG_IN_SET_STATE: u8 = b'h';
const DIE_IN_SET_STATE: u8 = b'd';
/// Dies, but leaves a copy of its process behind for a while.
const FORK_IN_SET_STATE: u8 = b'f';
const COPY_SECONDS: u32 = 10;
/// Runs the event loop meanwhile, as for a dialog.
const ASK_IN_SET_STATE: u8 = b'a';
const ASKING: f64 = 4.0;
/// Never gets done with what it does in the background.
const WORK_IN_SET_STATE: u8 = b'w';
/// With this one, a knob that comes without a block waits like [`WAIT_FOR_RELEASE`].
const WAIT_WITHOUT_BLOCK: u8 = b'i';
/// How long [`LOADS_LATER`] loads sounds in the background, after its start and after
/// each new setting. It is silent meanwhile, and a new setting kills it.
const LOADING: Duration = Duration::from_millis(400);

/// The classes in this bundle, in the order of their ids.
const CLASSES: [&CStr; 9] = [
    c"Obedient",
    c"Hangs While Loading",
    c"Dies While Loading",
    c"Refuses To Load",
    LOADS_LATER,
    OCTAVE,
    HEARS_NOTES,
    DRAWS_TEXT,
    WANTS_A_DOCK_ICON,
];
const LOADS_LATER: &CStr = c"Loads Later";
const OCTAVE: &CStr = c"Octave";
/// An effect with an input for notes.
const HEARS_NOTES: &CStr = c"Hears Notes";
/// Its editor has a text box that macOS does not know as one, as with JUCE.
const DRAWS_TEXT: &CStr = c"Draws Text";
/// Makes its program an ordinary app while it loads, as Qt does in some plugins, and again
/// when its editor opens, then in the older way.
const WANTS_A_DOCK_ICON: &CStr = c"Wants A Dock Icon";
/// The parameter of the pedal, see `getMidiControllerAssignment`.
const PEDAL: u32 = 1064;

/// `SIGKILL`, because a crash would leave a report and a dialog behind each time.
fn die() -> ! {
    // SAFETY: allowed for the own process.
    unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
    hang()
}

fn fork_and_die() -> ! {
    // SAFETY: the copy only calls functions that are allowed after a fork.
    unsafe {
        if libc::fork() == 0 {
            libc::sleep(COPY_SECONDS);
            libc::_exit(0);
        }
    }
    die()
}

fn hang() -> ! {
    loop {
        thread::sleep(Duration::from_secs(1));
    }
}

fn ask() {
    // SAFETY: a constant.
    let mode = unsafe { kCFRunLoopDefaultMode };
    CFRunLoop::run_in_mode(mode, ASKING, false);
}

/// Keeps a processor busy.
fn work(time: Duration) {
    let until = Instant::now() + time;
    while Instant::now() < until {
        std::hint::spin_loop();
    }
}

/// Adds a line to the file in `MOSS_TEST_LOG`, if that is set.
fn log(line: &str) {
    if let Some(path) = env::var_os("MOSS_TEST_LOG")
        && let Ok(mut file) = OpenOptions::new().append(true).open(path)
    {
        // In one piece, because other plugin processes write to it too.
        let _ = file.write_all(format!("{} {line}\n", process::id()).as_bytes());
    }
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn TransformProcessType(process: *const [u32; 2], kind: u32) -> i32;
}

/// macOS can refuse the first time while many programs start at once.
fn take_a_dock_icon(in_the_older_way: bool) {
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if in_the_older_way {
            // `kCurrentProcess` and `kProcessTransformToForegroundApplication`.
            // SAFETY: the call only reads the number of the process.
            unsafe { TransformProcessType(&[0, 2], 1) };
        } else {
            app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        }
        if app.activationPolicy() == NSApplicationActivationPolicy::Regular {
            return log("is an ordinary app");
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// Waits as long as the test keeps a file for this process.
fn wait_for_release() {
    let mut path = std::path::PathBuf::from(env::var_os("MOSS_TEST_LOG").unwrap());
    path.set_extension(process::id().to_string());
    let start = Instant::now();
    while path.exists() {
        if start.elapsed() > Duration::from_secs(30) {
            die();
        }
        thread::sleep(Duration::from_millis(2));
    }
}

#[unsafe(no_mangle)]
extern "C" fn bundleEntry(_bundle: *mut c_void) -> bool {
    // What the Qt in a plugin asks here, before it takes a Dock icon.
    if env::var_os("QT_MAC_DISABLE_FOREGROUND_APPLICATION_TRANSFORM").is_none() {
        log("Qt takes a Dock icon");
    }
    true
}

#[unsafe(no_mangle)]
extern "C" fn bundleExit() -> bool {
    log("bundleExit");
    true
}

#[unsafe(no_mangle)]
extern "system" fn GetPluginFactory() -> *mut IPluginFactory {
    let factory = ComWrapper::new(Factory).to_com_ptr::<IPluginFactory>();
    factory.map_or(ptr::null_mut(), ComPtr::into_raw)
}

struct Factory;

impl Class for Factory {
    type Interfaces = (IPluginFactory,);
}

fn fill<const N: usize>(field: &mut [c_char; N], text: &CStr) {
    for (to, from) in field.iter_mut().zip(text.to_bytes_with_nul()) {
        *to = *from as c_char;
    }
}

// SAFETY, for all interfaces here: the host passes valid pointers.
impl IPluginFactoryTrait for Factory {
    unsafe fn getFactoryInfo(&self, info: *mut PFactoryInfo) -> tresult {
        fill(unsafe { &mut (*info).vendor }, c"Moss Tests");
        kResultOk
    }

    unsafe fn countClasses(&self) -> int32 {
        CLASSES.len() as int32
    }

    unsafe fn getClassInfo(&self, index: int32, info: *mut PClassInfo) -> tresult {
        let info = unsafe { &mut *info };
        info.cid = [index as i8 + 1; 16];
        fill(&mut info.category, c"Audio Module Class");
        fill(&mut info.name, CLASSES[index as usize]);
        kResultOk
    }

    unsafe fn createInstance(
        &self,
        class_id: FIDString,
        _interface_id: FIDString,
        object: *mut *mut c_void,
    ) -> tresult {
        let class = CLASSES[unsafe { *class_id } as usize - 1];
        let plugin = ComWrapper::new(Plugin {
            class,
            setting: AtomicU32::new(0),
            held: AtomicI32::new(0),
            mode: AtomicI32::new(-1),
            handler: AtomicPtr::new(ptr::null_mut()),
            loading: Arc::default(),
            values: (0..20_000).map(|_| AtomicU64::default()).collect(),
            processed: AtomicU64::default(),
            displays: AtomicU32::default(),
        });
        let plugin = plugin.to_com_ptr::<IComponent>();
        unsafe { *object = plugin.map_or(ptr::null_mut(), ComPtr::into_raw).cast() };
        kResultOk
    }
}

struct Plugin {
    class: &'static CStr,
    setting: AtomicU32,
    held: AtomicI32,
    mode: AtomicI32,
    handler: AtomicPtr<IComponentHandler>,
    /// How many sounds are being loaded in the background.
    loading: Arc<AtomicU32>,
    values: Box<[AtomicU64]>,
    processed: AtomicU64,
    displays: AtomicU32,
}

impl Plugin {
    fn load_later(&self) {
        if self.class != LOADS_LATER {
            return;
        }
        if self.loading.fetch_add(1, Relaxed) > 0 {
            die();
        }
        let loading = self.loading.clone();
        thread::spawn(move || {
            work(LOADING);
            loading.fetch_sub(1, Relaxed);
        });
    }

    /// Sends the events of a block, the last ones first.
    unsafe fn transpose(&self, data: &ProcessData) {
        // SAFETY: the host supplies borrowed lists for this call.
        unsafe {
            let Some(output) = ComRef::from_raw(data.outputEvents) else {
                return;
            };
            if let Some(changes) = ComRef::from_raw(data.inputParameterChanges) {
                for queue in (0..changes.getParameterCount()).map(|i| changes.getParameterData(i)) {
                    let Some(queue) =
                        ComRef::from_raw(queue).filter(|q| q.getParameterId() == PEDAL)
                    else {
                        continue;
                    };
                    for i in 0..queue.getPointCount() {
                        let mut event: Event = std::mem::zeroed();
                        let mut value = 0.0;
                        queue.getPoint(i, &mut event.sampleOffset, &mut value);
                        event.r#type = kLegacyMIDICCOutEvent as uint16;
                        event.__field0.midiCCOut.controlNumber = 64;
                        event.__field0.midiCCOut.value = (value * 127.0).round() as int8;
                        output.addEvent(&mut event);
                    }
                }
            }
            if let Some(input) = ComRef::from_raw(data.inputEvents) {
                for i in (0..input.getEventCount()).rev() {
                    let mut event: Event = std::mem::zeroed();
                    input.getEvent(i, &mut event);
                    if event.r#type == kNoteOnEvent as uint16 {
                        event.__field0.noteOn.pitch += 12;
                    } else {
                        event.__field0.noteOff.pitch += 12;
                    }
                    output.addEvent(&mut event);
                }
            }
        }
    }
}

impl Class for Plugin {
    type Interfaces = (IComponent, IAudioProcessor, IEditController, IMidiMapping);
}

impl IPluginBaseTrait for Plugin {
    unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult {
        match CLASSES.iter().position(|class| *class == self.class) {
            Some(1) => hang(),
            Some(2) => die(),
            Some(3) => kResultFalse,
            _ => {
                self.load_later();
                if self.class == WANTS_A_DOCK_ICON {
                    take_a_dock_icon(false);
                }
                kResultOk
            }
        }
    }

    unsafe fn terminate(&self) -> tresult {
        log("terminate");
        kResultOk
    }
}

impl IComponentTrait for Plugin {
    unsafe fn getControllerClassId(&self, _id: *mut TUID) -> tresult {
        kNotImplemented
    }

    unsafe fn setIoMode(&self, _mode: IoMode) -> tresult {
        kNotImplemented
    }

    unsafe fn getBusCount(&self, media: MediaType, direction: BusDirection) -> int32 {
        let has_input = self.class == HEARS_NOTES && direction == kInput as BusDirection;
        match self.class == OCTAVE || (media == kEvent as MediaType && has_input) {
            true => (media == kEvent as MediaType).into(),
            false => (media == kAudio as MediaType).into(),
        }
    }

    unsafe fn getBusInfo(
        &self,
        _media: MediaType,
        _direction: BusDirection,
        _index: int32,
        info: *mut BusInfo,
    ) -> tresult {
        let info = unsafe { &mut *info };
        info.channelCount = 2;
        info.busType = kMain as BusType;
        info.flags = kDefaultActive as uint32;
        kResultOk
    }

    unsafe fn getRoutingInfo(&self, _in: *mut RoutingInfo, _out: *mut RoutingInfo) -> tresult {
        kNotImplemented
    }

    unsafe fn activateBus(
        &self,
        _media: MediaType,
        _direction: BusDirection,
        _index: int32,
        _state: TBool,
    ) -> tresult {
        kResultOk
    }

    unsafe fn setActive(&self, _state: TBool) -> tresult {
        kResultOk
    }

    unsafe fn setState(&self, state: *mut IBStream) -> tresult {
        let mut setting = [0u8; 1];
        unsafe {
            let Some(stream) = ComRef::from_raw(state) else {
                return kInvalidArgument;
            };
            stream.read(setting.as_mut_ptr().cast(), 1, ptr::null_mut());
        }
        match setting[0] {
            HANG_IN_SET_STATE => hang(),
            DIE_IN_SET_STATE => die(),
            FORK_IN_SET_STATE => fork_and_die(),
            ASK_IN_SET_STATE => ask(),
            WORK_IN_SET_STATE => _ = thread::spawn(|| work(Duration::from_secs(3600))),
            setting => {
                self.load_later();
                self.setting.store(setting.into(), Relaxed);
                // SAFETY: the host withdraws the handler before releasing it.
                if let Some(handler) = unsafe { ComRef::from_raw(self.handler.load(Relaxed)) } {
                    // SAFETY: main thread, no pointers.
                    unsafe {
                        handler.restartComponent(
                            RestartFlags_::kLatencyChanged
                                | RestartFlags_::kMidiCCAssignmentChanged,
                        )
                    };
                }
            }
        }
        kResultOk
    }

    unsafe fn getState(&self, state: *mut IBStream) -> tresult {
        let mut setting = [self.setting.load(Relaxed) as u8];
        unsafe {
            let Some(stream) = ComRef::from_raw(state) else {
                return kInvalidArgument;
            };
            stream.write(setting.as_mut_ptr().cast(), 1, ptr::null_mut())
        }
    }
}

impl IAudioProcessorTrait for Plugin {
    unsafe fn setBusArrangements(
        &self,
        _inputs: *mut SpeakerArrangement,
        _input_count: int32,
        _outputs: *mut SpeakerArrangement,
        _output_count: int32,
    ) -> tresult {
        kResultOk
    }

    unsafe fn getBusArrangement(
        &self,
        _direction: BusDirection,
        _index: int32,
        arrangement: *mut SpeakerArrangement,
    ) -> tresult {
        unsafe { *arrangement = SpeakerArr::kStereo };
        kResultOk
    }

    unsafe fn canProcessSampleSize(&self, _size: int32) -> tresult {
        kResultOk
    }

    unsafe fn getLatencySamples(&self) -> uint32 {
        42 + self.setting.load(Relaxed)
    }

    unsafe fn setupProcessing(&self, setup: *mut ProcessSetup) -> tresult {
        // SAFETY: the setup is valid for this call.
        self.mode.store(unsafe { (*setup).processMode }, Relaxed);
        kResultOk
    }

    unsafe fn setProcessing(&self, _state: TBool) -> tresult {
        kResultOk
    }

    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        // SAFETY: the host supplies live buffers and borrowed lists for this call.
        unsafe {
            let data = &*data;
            if data.processMode != self.mode.load(Relaxed) {
                return kResultFalse;
            }
            if let Some(events) = ComRef::from_raw(data.inputEvents) {
                for index in 0..events.getEventCount() {
                    let mut event: Event = std::mem::zeroed();
                    events.getEvent(index, &mut event);
                    if event.r#type == kNoteOnEvent as uint16 {
                        match event.__field0.noteOn.pitch {
                            DIE_IN_PROCESS => die(),
                            HANG_IN_PROCESS => hang(),
                            REFUSE_IN_PROCESS => return kResultFalse,
                            WAIT_FOR_RELEASE => wait_for_release(),
                            STALL_IN_PROCESS => {
                                log("stalls");
                                thread::sleep(STALL);
                            }
                            _ => _ = self.held.fetch_add(1, Relaxed),
                        }
                    } else if event.r#type == kNoteOffEvent as uint16 {
                        self.held.fetch_sub(1, Relaxed);
                    }
                }
            }
            if let Some(changes) = ComRef::from_raw(data.inputParameterChanges) {
                for i in 0..changes.getParameterCount() {
                    if let Some(queue) = ComRef::from_raw(changes.getParameterData(i))
                        && queue.getParameterId() == 1001
                    {
                        if data.numSamples == 0
                            && self.setting.load(Relaxed) == WAIT_WITHOUT_BLOCK.into()
                        {
                            wait_for_release();
                        }
                        let mut value = 0.0;
                        let mut offset = 0;
                        queue.getPoint(queue.getPointCount() - 1, &mut offset, &mut value);
                        self.processed.store(value.to_bits(), Relaxed);
                    }
                }
            }
            if self.class == OCTAVE {
                self.transpose(data);
                return kResultOk;
            }
            if data.numSamples == 0 {
                return kResultOk;
            }
            let channel = |bus: *mut AudioBusBuffers, index: usize| {
                *(*bus).__field0.channelBuffers32.add(index)
            };
            if self.loading.load(Relaxed) > 0 {
                for side in 0..2 {
                    channel(data.outputs, side).write_bytes(0, data.numSamples as usize);
                }
                return kResultOk;
            }
            for frame in 0..data.numSamples as usize {
                let notes = self.held.load(Relaxed) as f32 * 0.125;
                *channel(data.outputs, 0).add(frame) = *channel(data.inputs, 0).add(frame) + notes;
                *channel(data.outputs, 1).add(frame) = self.setting.load(Relaxed) as f32;
            }
            // An offline marker and one impulse per mapped point, on the right.
            let right = channel(data.outputs, 1);
            if data.processMode == ProcessModes_::kOffline as i32 {
                *right += 512.0;
            }
            if let Some(changes) = ComRef::from_raw(data.inputParameterChanges) {
                for i in 0..changes.getParameterCount() {
                    let Some(queue) = ComRef::from_raw(changes.getParameterData(i)) else {
                        continue;
                    };
                    let Some(number) = queue.getParameterId().checked_sub(1000) else {
                        continue;
                    };
                    for j in 0..queue.getPointCount() {
                        let (mut offset, mut value) = (0, 0.0);
                        if queue.getPoint(j, &mut offset, &mut value) == kResultOk
                            && (0..data.numSamples).contains(&offset)
                        {
                            *right.add(offset as usize) += number as f32 + value as f32;
                        }
                    }
                }
            }
        }
        kResultOk
    }

    unsafe fn getTailSamples(&self) -> uint32 {
        0
    }
}

impl IMidiMappingTrait for Plugin {
    unsafe fn getMidiControllerAssignment(
        &self,
        bus: i32,
        channel: i16,
        number: CtrlNumber,
        id: *mut ParamID,
    ) -> tresult {
        if bus != 0 || channel != 0 || objc2::MainThreadMarker::new().is_none() {
            return kResultFalse;
        }
        let wheel = if self.setting.load(Relaxed) == 5 {
            2
        } else {
            1
        };
        // SAFETY: the host supplies storage for a parameter id. Even a failed
        // assignment writes a value, which the host must ignore.
        unsafe { *id = 1000 + number as u32 };
        if number == wheel || matches!(number, 64 | 128 | 129) {
            kResultOk
        } else {
            kResultFalse
        }
    }
}

impl IEditControllerTrait for Plugin {
    unsafe fn setComponentState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn setState(&self, _state: *mut IBStream) -> tresult {
        kNotImplemented
    }

    unsafe fn getState(&self, _state: *mut IBStream) -> tresult {
        kNotImplemented
    }

    unsafe fn getParameterCount(&self) -> int32 {
        i32::MAX
    }

    unsafe fn getParameterInfo(&self, index: int32, info: *mut ParameterInfo) -> tresult {
        if index >= 20_000 {
            die();
        }
        let alternate = self.values[3].load(Relaxed) != 0;
        // SAFETY: the host supplies a zeroed parameter description.
        parameters::describe(unsafe { &mut *info }, index, alternate);
        kResultOk
    }

    unsafe fn getParamStringByValue(
        &self,
        id: ParamID,
        value: ParamValue,
        string: *mut String128,
    ) -> tresult {
        if id == 1008 {
            die();
        }
        if id != 1001 {
            return kResultFalse;
        }
        // SAFETY: the host supplies a writable String128.
        parameters::text(
            unsafe { &mut *string },
            &format!("{:.1} dB", value * 24.0 - 18.0),
        );
        kResultOk
    }

    unsafe fn getParamValueByString(
        &self,
        id: ParamID,
        string: *mut TChar,
        value: *mut ParamValue,
    ) -> tresult {
        let mut units = Vec::new();
        for i in 0..128 {
            // SAFETY: the host supplies a terminated string.
            let unit = unsafe { *string.add(i) };
            if unit == 0 {
                break;
            }
            units.push(unit);
        }
        if id == 1001
            && let Some(db) = String::from_utf16_lossy(&units).strip_suffix(" dB")
            && let Ok(db) = db.parse::<f64>()
        {
            // SAFETY: the host supplies a result pointer.
            unsafe { *value = (db + 18.0) / 24.0 };
            return kResultOk;
        }
        kResultFalse
    }

    unsafe fn normalizedParamToPlain(&self, _id: ParamID, value: ParamValue) -> ParamValue {
        value
    }

    unsafe fn plainParamToNormalized(&self, _id: ParamID, value: ParamValue) -> ParamValue {
        value
    }

    unsafe fn getParamNormalized(&self, id: ParamID) -> ParamValue {
        match id {
            1003 => f64::from(self.displays.load(Relaxed)) / 1000.0,
            1010 => f64::from_bits(self.values[0].load(Relaxed)),
            1007 => f64::from_bits(self.processed.load(Relaxed)),
            _ => f64::from_bits(self.values[(id - 1001) as usize].load(Relaxed)),
        }
    }

    unsafe fn setParamNormalized(&self, id: ParamID, value: ParamValue) -> tresult {
        if objc2::MainThreadMarker::new().is_none() {
            die();
        }
        if !(1001..=21000).contains(&id) || id == 1009 {
            return kResultFalse;
        }
        self.values[(id - 1001) as usize].store(value.to_bits(), Relaxed);
        if id == 1001 {
            self.displays.fetch_add(1, Relaxed);
        }
        // SAFETY: the handler remains valid until withdrawn on this thread.
        unsafe {
            if let Some(handler) = ComRef::from_raw(self.handler.load(Relaxed)) {
                // Echo even programmatic changes to catch feedback.
                handler.beginEdit(id);
                handler.performEdit(id, value);
                handler.endEdit(id);
                if id == 1004 {
                    handler.restartComponent(
                        RestartFlags_::kParamTitlesChanged | RestartFlags_::kParamValuesChanged,
                    );
                }
            }
        }
        kResultOk
    }

    unsafe fn setComponentHandler(&self, handler: *mut IComponentHandler) -> tresult {
        self.handler.store(handler, Relaxed);
        // Claims one change, so that the app has something to count.
        if let Some(handler) = unsafe { ComRef::from_raw(handler) } {
            unsafe { handler.performEdit(7, 0.5) };
        }
        kResultOk
    }

    unsafe fn createView(&self, _name: FIDString) -> *mut IPlugView {
        // SAFETY: the handler outlives both this call and its scoped worker.
        if let Some(handler) = unsafe { ComRef::from_raw(self.handler.load(Relaxed)) } {
            // SAFETY: these calls have no pointer arguments.
            unsafe {
                handler.beginEdit(1001);
                for i in 0..=2000 {
                    handler.performEdit(1001, f64::from(i) / 4000.0);
                }
                handler.endEdit(1001);
                thread::scope(|scope| {
                    scope.spawn(move || handler.performEdit(1002, 0.75));
                });
            }
        }
        let view = ComWrapper::new(View(self.class)).to_com_ptr::<IPlugView>();
        view.map_or(ptr::null_mut(), ComPtr::into_raw)
    }
}

fn key_down(
    window: &NSWindow,
    code: u16,
    text: &str,
    modifiers: NSEventModifierFlags,
) -> Option<Retained<NSEvent>> {
    let text = NSString::from_str(text);
    NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown, NSPoint::ZERO, modifiers, 0.0, window.windowNumber(), None, &text, &text, false, code
    )
}

/// Send synthetic keys directly to the hidden editor, never to the application.
fn try_keys(window: &NSWindow, parent: &NSView) -> bool {
    for (code, text) in [(36, "\r"), (15, "r"), (8, "c"), (49, " "), (1, "s")] {
        let modifiers = if code == 1 {
            NSEventModifierFlags::Command
        } else {
            NSEventModifierFlags::empty()
        };
        if let Some(event) = key_down(window, code, text, modifiers) {
            match code {
                1 => {
                    window.performKeyEquivalent(&event);
                }
                49 => {
                    window.sendEvent(&event);
                    // The same key while editing text must stay in the editor.
                    let field =
                        NSTextView::initWithFrame(NSTextView::alloc(parent.mtm()), parent.bounds());
                    parent.addSubview(&field);
                    if !window.makeFirstResponder(Some(&field)) {
                        return false;
                    }
                    window.sendEvent(&event);
                    window.makeFirstResponder(None);
                    field.removeFromSuperview();
                }
                _ => window.keyDown(&event),
            }
        }
    }
    true
}

define_class!(
    /// Draws its own text and has the caret in it, or shows none and swallows the keys. It
    /// answers as JUCE does since 7.0.5.
    // SAFETY: NSView is subclassable. Everything stays on the main thread.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Rc<TextBox>]
    #[name = "MisbehavingTextBox"]
    struct TextView;

    // SAFETY: there is nothing to check.
    unsafe impl NSObjectProtocol for TextView {}

    impl TextView {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if self.ivars().passes_on.get() {
                // SAFETY: NSView has this method.
                return unsafe { msg_send![super(self), keyDown: event] };
            }
            self.ivars().key_down();
        }
    }

    // SAFETY: the signatures are those of the protocol.
    unsafe impl NSTextInputClient for TextView {
        #[unsafe(method(insertText:replacementRange:))]
        fn insert_text(&self, _text: &AnyObject, _range: NSRange) {}

        #[unsafe(method(doCommandBySelector:))]
        fn do_command(&self, _command: Sel) {}

        #[unsafe(method(setMarkedText:selectedRange:replacementRange:))]
        fn set_marked_text(&self, _text: &AnyObject, _selected: NSRange, _range: NSRange) {}

        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {}

        #[unsafe(method(selectedRange))]
        fn selected_range(&self) -> NSRange {
            match self.ivars().has_caret.get() {
                true => NSRange::new(self.ivars().typed.get() as usize, 0),
                false => NSRange::new(NSNotFound as usize, 0),
            }
        }

        #[unsafe(method(markedRange))]
        fn marked_range(&self) -> NSRange {
            NSRange::new(NSNotFound as usize, 0)
        }

        #[unsafe(method(hasMarkedText))]
        fn has_marked_text(&self) -> bool {
            false
        }

        #[unsafe(method_id(attributedSubstringForProposedRange:actualRange:))]
        fn substring(
            &self,
            _range: NSRange,
            _actual: NSRangePointer,
        ) -> Option<Retained<NSAttributedString>> {
            None
        }

        #[unsafe(method_id(validAttributesForMarkedText))]
        fn valid_attributes(&self) -> Retained<NSArray<NSString>> {
            NSArray::new()
        }

        #[unsafe(method(firstRectForCharacterRange:actualRange:))]
        fn first_rect(&self, _range: NSRange, _actual: NSRangePointer) -> NSRect {
            NSRect::ZERO
        }

        #[unsafe(method(characterIndexForPoint:))]
        fn character_index(&self, _point: NSPoint) -> usize {
            0
        }
    }
);

define_class!(
    /// The same as JUCE has answered up to 7.0.2: only selected text has a range there, and
    /// it knows just the older NSTextInput. While somebody types, the box has a place.
    // SAFETY: NSView is subclassable. Everything stays on the main thread.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Rc<TextBox>]
    #[name = "MisbehavingOlderTextBox"]
    struct OlderTextView;

    impl OlderTextView {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, _event: &NSEvent) {
            self.ivars().key_down();
        }

        #[unsafe(method(selectedRange))]
        fn selected_range(&self) -> NSRange {
            NSRange::new(NSNotFound as usize, 0)
        }

        #[unsafe(method(firstRectForCharacterRange:))]
        fn first_rect(&self, _range: NSRange) -> NSRect {
            match self.ivars().has_caret.get() {
                true => NSRect::new(NSPoint::new(20.0, 20.0), NSSize::new(100.0, 20.0)),
                false => NSRect::ZERO,
            }
        }
    }
);

#[derive(Default)]
struct TextBox {
    has_caret: Cell<bool>,
    typed: Cell<u32>,
    /// It has no use for keys, although it has a caret.
    passes_on: Cell<bool>,
}

impl TextBox {
    fn key_down(&self) {
        let typed = u32::from(self.has_caret.get());
        self.typed.set(self.typed.get() + typed);
    }
}

fn try_text_boxes(window: &NSWindow, parent: &NSView) -> bool {
    let (mtm, frame) = (parent.mtm(), parent.bounds());
    let [new, older] = [(); 2].map(|()| Rc::new(TextBox::default()));
    let view = TextView::alloc(mtm).set_ivars(new.clone());
    // SAFETY: this is the initializer of NSView.
    let view: Retained<TextView> = unsafe { msg_send![super(view), initWithFrame: frame] };
    let old_view = OlderTextView::alloc(mtm).set_ivars(older.clone());
    // SAFETY: as above.
    let old_view: Retained<OlderTextView> =
        unsafe { msg_send![super(old_view), initWithFrame: frame] };
    type_text(window, parent, &view, &new)
        && type_text(window, parent, &old_view, &older)
        && pass_on(window, parent, &view, &new)
}

/// Presses Space and ⇧Space in a view that names a caret and does not use them.
fn pass_on(window: &NSWindow, parent: &NSView, view: &NSView, text: &TextBox) -> bool {
    parent.addSubview(view);
    text.has_caret.set(true);
    text.passes_on.set(true);
    if !window.makeFirstResponder(Some(view)) {
        return false;
    }
    for modifiers in [NSEventModifierFlags::empty(), NSEventModifierFlags::Shift] {
        if let Some(space) = key_down(window, 49, " ", modifiers) {
            window.sendEvent(&space);
        }
    }
    window.makeFirstResponder(None);
    view.removeFromSuperview();
    true
}

/// Types Space into a text box, then R into the window, and then presses Space in the
/// same view without a caret. So the order says which Space Moss has heard.
fn type_text(window: &NSWindow, parent: &NSView, view: &NSView, text: &TextBox) -> bool {
    parent.addSubview(view);
    let plain = NSEventModifierFlags::empty();
    let (Some(space), Some(letter)) = (
        key_down(window, 49, " ", plain),
        key_down(window, 15, "r", plain),
    ) else {
        return false;
    };
    text.has_caret.set(true);
    if !window.makeFirstResponder(Some(view)) {
        return false;
    }
    window.sendEvent(&space);
    let is_typed = text.typed.get() == 1;
    window.keyDown(&letter);
    text.has_caret.set(false);
    window.sendEvent(&space);
    window.makeFirstResponder(None);
    view.removeFromSuperview();
    is_typed
}

/// An editor with nothing in it but what tries out the keys.
struct View(&'static CStr);

impl Class for View {
    type Interfaces = (IPlugView,);
}

impl IPlugViewTrait for View {
    unsafe fn isPlatformTypeSupported(&self, _type: FIDString) -> tresult {
        kResultTrue
    }

    unsafe fn attached(&self, parent: *mut c_void, _type: FIDString) -> tresult {
        if self.0 == WANTS_A_DOCK_ICON {
            take_a_dock_icon(true);
        }
        // SAFETY: for this platform type, the host passes an `NSView`.
        let parent: &NSView = unsafe { &*parent.cast() };
        if let Some(window) = parent.window()
            && (window.isVisible()
                || !match self.0 == DRAWS_TEXT {
                    true => try_text_boxes(&window, parent),
                    false => try_keys(&window, parent),
                })
        {
            return kResultFalse;
        }
        kResultOk
    }

    unsafe fn removed(&self) -> tresult {
        log("removed");
        kResultOk
    }

    unsafe fn onWheel(&self, _distance: f32) -> tresult {
        kResultFalse
    }

    unsafe fn onKeyDown(&self, key: char16, _code: int16, _modifiers: int16) -> tresult {
        // Consume C and Space. Only Space should still reach Moss.
        if self.0 != DRAWS_TEXT && (key == u16::from(b'c') || key == u16::from(b' ')) {
            kResultTrue
        } else {
            kResultFalse
        }
    }

    unsafe fn onKeyUp(&self, _key: char16, _code: int16, _modifiers: int16) -> tresult {
        kResultFalse
    }

    unsafe fn getSize(&self, size: *mut ViewRect) -> tresult {
        unsafe {
            *size = ViewRect {
                left: 0,
                top: 0,
                right: 320,
                bottom: 200,
            }
        };
        kResultOk
    }

    unsafe fn onSize(&self, _size: *mut ViewRect) -> tresult {
        kResultOk
    }

    unsafe fn onFocus(&self, _state: TBool) -> tresult {
        kResultOk
    }

    unsafe fn setFrame(&self, _frame: *mut IPlugFrame) -> tresult {
        kResultOk
    }

    unsafe fn canResize(&self) -> tresult {
        kResultFalse
    }

    unsafe fn checkSizeConstraint(&self, _rect: *mut ViewRect) -> tresult {
        kResultOk
    }
}
