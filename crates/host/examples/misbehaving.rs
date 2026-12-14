//! A real VST3 plugin that hangs or dies on demand, for `tests/plugin_process.rs`.
//!
//! The left output is the input plus 0.125 for each held note. The right output is
//! the setting, a number that is also the plugin's whole state. Some notes and
//! states trigger faults, see below.

use std::ffi::{CStr, c_char, c_void};
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, AtomicPtr, AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};
use std::{env, process, ptr, thread};

use objc2::MainThreadOnly;
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSTextView, NSView, NSWindow};
use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};
use objc2_foundation::{NSPoint, NSString};
use vst3::Steinberg::Vst::BusInfo_::BusFlags_::kDefaultActive;
use vst3::Steinberg::Vst::BusTypes_::kMain;
use vst3::Steinberg::Vst::Event_::EventTypes_::{kNoteOffEvent, kNoteOnEvent};
use vst3::Steinberg::Vst::MediaTypes_::kAudio;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper};

// Notes that trigger a fault instead of sounding.
const DIE_IN_PROCESS: i16 = 0;
const HANG_IN_PROCESS: i16 = 1;
/// Takes longer than any block, once.
const STALL_IN_PROCESS: i16 = 2;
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
/// How long [`LOADS_LATER`] loads sounds in the background, after its start and after
/// each new setting. It is silent meanwhile, and a new setting kills it.
const LOADING: Duration = Duration::from_millis(400);

/// The classes in this bundle, in the order of their ids.
const CLASSES: [&CStr; 5] = [
    c"Obedient",
    c"Hangs While Loading",
    c"Dies While Loading",
    c"Refuses To Load",
    LOADS_LATER,
];
const LOADS_LATER: &CStr = c"Loads Later";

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

#[unsafe(no_mangle)]
extern "C" fn bundleEntry(_bundle: *mut c_void) -> bool {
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

    unsafe fn getBusCount(&self, media: MediaType, _direction: BusDirection) -> int32 {
        (media == kAudio as MediaType).into()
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
        0
    }

    unsafe fn getParameterInfo(&self, _index: int32, _info: *mut ParameterInfo) -> tresult {
        kNotImplemented
    }

    unsafe fn getParamStringByValue(
        &self,
        _id: ParamID,
        _value: ParamValue,
        _string: *mut String128,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn getParamValueByString(
        &self,
        _id: ParamID,
        _string: *mut TChar,
        _value: *mut ParamValue,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn normalizedParamToPlain(&self, _id: ParamID, value: ParamValue) -> ParamValue {
        value
    }

    unsafe fn plainParamToNormalized(&self, _id: ParamID, value: ParamValue) -> ParamValue {
        value
    }

    unsafe fn getParamNormalized(&self, _id: ParamID) -> ParamValue {
        0.0
    }

    unsafe fn setParamNormalized(&self, _id: ParamID, _value: ParamValue) -> tresult {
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
        let view = ComWrapper::new(View).to_com_ptr::<IPlugView>();
        view.map_or(ptr::null_mut(), ComPtr::into_raw)
    }
}

/// Send synthetic keys directly to the hidden editor, never to the application.
fn try_keys(window: &NSWindow, parent: &NSView) -> bool {
    for (code, text) in [(36, "\r"), (15, "r"), (8, "c"), (49, " "), (1, "s")] {
        let modifiers = if code == 1 {
            NSEventModifierFlags::Command
        } else {
            NSEventModifierFlags::empty()
        };
        let text = NSString::from_str(text);
        if let Some(event) = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown, NSPoint::ZERO, modifiers, 0.0, window.windowNumber(), None, &text, &text, false, code
        ) {
            match code {
                1 => { window.performKeyEquivalent(&event); }
                49 => {
                    window.sendEvent(&event);
                    // The same key while editing text must stay in the editor.
                    let field = NSTextView::initWithFrame(NSTextView::alloc(parent.mtm()), parent.bounds());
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

/// An empty editor.
struct View;

impl Class for View {
    type Interfaces = (IPlugView,);
}

impl IPlugViewTrait for View {
    unsafe fn isPlatformTypeSupported(&self, _type: FIDString) -> tresult {
        kResultTrue
    }

    unsafe fn attached(&self, parent: *mut c_void, _type: FIDString) -> tresult {
        // SAFETY: for this platform type, the host passes an `NSView`.
        let parent: &NSView = unsafe { &*parent.cast() };
        if let Some(window) = parent.window()
            && (window.isVisible() || !try_keys(&window, parent))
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
        if key == u16::from(b'c') || key == u16::from(b' ') {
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
