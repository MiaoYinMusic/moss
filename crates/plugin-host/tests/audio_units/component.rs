//! A test Audio Unit that is registered only in child processes. Its factory
//! returns a `TestUnit`, whose first field must be the method table.
#![allow(
    non_upper_case_globals,
    reason = "match the SDK selector and property names"
)]
use objc2::rc::Retained;
use objc2_audio_toolbox::*;
use objc2_core_audio_types::*;
use objc2_core_foundation::{CFRetained, CFString};
use objc2_foundation::{NSArray, NSDictionary, NSLocale, NSString};
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

// Named, because an example includes this file from another folder.
#[path = "view.rs"]
mod view;

pub const LEVEL: u32 = 0x9000_0001;
const GAIN: u32 = u32::from_be_bytes(*b"gain");
const TONE: u32 = u32::from_be_bytes(*b"tone");
const CRASH: u32 = u32::from_be_bytes(*b"exit");
const HANG: u32 = u32::from_be_bytes(*b"hang");
const MONO: u32 = u32::from_be_bytes(*b"mono");
const MUSIC: u32 = u32::from_be_bytes(*b"midi");
/// Is busy with itself for a moment in the third block.
const BUSY: u32 = u32::from_be_bytes(*b"busy");
/// Does not get done with the third block.
const LATE: u32 = u32::from_be_bytes(*b"late");
/// Sends the notes that it hears an octave higher.
const OCTAVE: u32 = u32::from_be_bytes(*b"octv");
/// Like OCTAVE, but busy in the third block, after it has sent its notes.
const BUSY_OCTAVE: u32 = u32::from_be_bytes(*b"boct");
/// Like BUSY_OCTAVE, but sends each note as soon as it gets it.
const FORWARD: u32 = u32::from_be_bytes(*b"fwrd");
/// Has a view, and tells its size as the text of the parameter. Setting the
/// parameter makes the view ask for another size.
const VIEW: u32 = u32::from_be_bytes(*b"view");
/// Names its parameter after the first language that macOS gives to the process.
const LANGUAGE: u32 = u32::from_be_bytes(*b"lang");
/// Its sound is 1 while it computes in an audio workgroup, otherwise 0.
const WORKGROUP: u32 = u32::from_be_bytes(*b"wkgp");
const MODES: [u32; 14] = [
    GAIN,
    TONE,
    CRASH,
    HANG,
    MONO,
    MUSIC,
    BUSY,
    LATE,
    OCTAVE,
    BUSY_OCTAVE,
    FORWARD,
    VIEW,
    LANGUAGE,
    WORKGROUP,
];

pub fn id(code: [u8; 4]) -> [u8; 16] {
    let mode = u32::from_be_bytes(code);
    assert!(MODES.contains(&mode));
    let mut id = *b"aufxgainMssT\0\0\0\0";
    id[..4].copy_from_slice(match mode {
        TONE => b"aumu",
        MUSIC | OCTAVE | BUSY_OCTAVE | FORWARD => b"aumf",
        _ => b"aufx",
    });
    id[4..8].copy_from_slice(&code);
    id
}

pub fn register() {
    for mode in MODES {
        let class = id(mode.to_be_bytes());
        let mut desc = AudioComponentDescription {
            componentType: u32::from_be_bytes(class[..4].try_into().unwrap()),
            componentSubType: mode,
            componentManufacturer: u32::from_be_bytes(*b"MssT"),
            componentFlags: 0,
            componentFlagsMask: 0,
        };
        let name = CFString::from_str("Moss: Fixture");
        // SAFETY: register only this process's own factory. Never let an
        // installed component with the same codes stand in for the fixture.
        unsafe {
            let registered =
                AudioComponentRegister(NonNull::from(&mut desc), &name, 1, Some(factory));
            assert!(!registered.is_null());
            assert_eq!(
                registered,
                AudioComponentFindNext(ptr::null_mut(), NonNull::from(&mut desc))
            );
        }
    }
}

#[repr(C)]
struct TestUnit {
    interface: AudioComponentPlugInInterface,
    mode: u32,
    instance: AudioUnit,
    list_change: (AudioUnitPropertyListenerProc, *mut c_void),
    gain: AtomicU32,
    input: Option<AURenderCallbackStruct>,
    host: Option<HostCallbackInfo>,
    output: Option<MidiOutput>,
    offline: bool,
    busy: Option<std::ops::Range<f64>>,
    refusals: u32,
    max: u32,
    sample: f64,
    keys: [f32; 128],
    notes: [(u32, u32, u32, u32); 64],
    count: usize,
    events: [Event; 64],
    changes: usize,
}

/// `AUMIDIOutputCallbackStruct`, without the bindings of Core MIDI.
#[repr(C)]
#[derive(Clone, Copy)]
struct MidiOutput {
    call:
        unsafe extern "C-unwind" fn(*mut c_void, *const AudioTimeStamp, u32, *const c_void) -> i32,
    data: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Event {
    scope: u32,
    element: u32,
    id: u32,
    kind: u32,
    offset: u32,
    duration: u32,
    start: f32,
    end: f32,
}

#[unsafe(export_name = "MossTestFactory")]
unsafe extern "C-unwind" fn factory(
    desc: NonNull<AudioComponentDescription>,
) -> *mut AudioComponentPlugInInterface {
    // SAFETY: the registrar provides the requested description to this factory.
    let mode = unsafe { desc.as_ref().componentSubType };
    Box::into_raw(Box::new(TestUnit {
        interface: AudioComponentPlugInInterface {
            Open: open,
            Close: close,
            Lookup: lookup,
            reserved: ptr::null_mut(),
        },
        mode,
        instance: ptr::null_mut(),
        list_change: (None, ptr::null_mut()),
        gain: AtomicU32::new(1f32.to_bits()),
        input: None,
        host: None,
        output: None,
        offline: false,
        busy: None,
        refusals: 0,
        max: 0,
        sample: 0.,
        keys: [0.; 128],
        notes: [(0, 0, 0, 0); 64],
        count: 0,
        events: [Event::default(); 64],
        changes: 0,
    }))
    .cast()
}

unsafe extern "C-unwind" fn open(data: NonNull<c_void>, instance: AudioUnit) -> i32 {
    // SAFETY: the factory allocated the instance, and Open precedes all other calls.
    unsafe { (*data.cast::<TestUnit>().as_ptr()).instance = instance };
    0
}
unsafe extern "C-unwind" fn close(unit: NonNull<c_void>) -> i32 {
    // SAFETY: paired once with factory, after all audio is stopped.
    unsafe { drop(Box::from_raw(unit.cast::<TestUnit>().as_ptr())) };
    0
}

unsafe extern "C-unwind" fn lookup(selector: i16) -> AudioComponentMethod {
    let method = match selector as u32 {
        kAudioUnitInitializeSelect | kAudioUnitUninitializeSelect => initialize as *const (),
        kAudioUnitGetPropertyInfoSelect => info as *const (),
        kAudioUnitGetPropertySelect => get as *const (),
        kAudioUnitAddPropertyListenerSelect => listen as *const (),
        kAudioUnitRemovePropertyListenerWithUserDataSelect => remove as *const (),
        kAudioUnitSetPropertySelect => set as *const (),
        kAudioUnitGetParameterSelect => read as *const (),
        kAudioUnitSetParameterSelect => write as *const (),
        kAudioUnitScheduleParametersSelect => schedule as *const (),
        kAudioUnitRenderSelect => render as *const (),
        kMusicDeviceMIDIEventSelect => midi as *const (),
        kAudioUnitResetSelect => reset as *const (),
        _ => return None,
    };
    // SAFETY: AudioToolbox casts the erased pointer back to its selector's
    // exact function signature before invoking it.
    unsafe { std::mem::transmute::<*const (), AudioComponentMethod>(method) }
}

type Unit = *mut TestUnit;
extern "C" fn initialize(_: Unit) -> i32 {
    0
}

unsafe extern "C" fn listen(
    unit: Unit,
    property: u32,
    callback: AudioUnitPropertyListenerProc,
    data: *mut c_void,
) -> i32 {
    if property == kAudioUnitProperty_ParameterList {
        // SAFETY: this fixture uses one list listener on the main thread.
        unsafe { (*unit).list_change = (callback, data) };
    }
    0
}

unsafe extern "C" fn remove(
    unit: Unit,
    property: u32,
    _: AudioUnitPropertyListenerProc,
    data: *mut c_void,
) -> i32 {
    // SAFETY: like listen. A new listener may already have replaced this one.
    unsafe {
        if property == kAudioUnitProperty_ParameterList && (*unit).list_change.1 == data {
            (*unit).list_change = (None, ptr::null_mut());
        }
    }
    0
}

unsafe extern "C" fn info(
    unit: Unit,
    property: u32,
    _: u32,
    _: u32,
    size: *mut u32,
    writable: *mut u8,
) -> i32 {
    // SAFETY: the live instance, and optional writable property metadata.
    unsafe {
        let bytes = match property {
            kAudioUnitProperty_ParameterList => 4,
            kAudioUnitProperty_CocoaUI if (*unit).mode == VIEW => 16,
            _ => return -10879,
        };
        if !size.is_null() {
            *size = bytes
        }
        if !writable.is_null() {
            *writable = 0
        }
    }
    0
}

unsafe extern "C" fn get(
    unit: Unit,
    property: u32,
    _: u32,
    _: u32,
    out: *mut c_void,
    size: *mut u32,
) -> i32 {
    // SAFETY: selector arguments are the live instance and the caller's
    // matching property buffer. Read only immutable or atomic fields.
    unsafe {
        match property {
            kAudioUnitProperty_ElementCount => out.cast::<u32>().write(1),
            kAudioUnitProperty_ParameterList => {
                *size = 4;
                out.cast::<u32>().write(LEVEL);
            }
            kAudioUnitProperty_ParameterInfo => {
                let mut p: AudioUnitParameterInfo = std::mem::zeroed();
                p.flags = AudioUnitParameterOptions::Flag_IsReadable
                    | AudioUnitParameterOptions::Flag_IsWritable
                    | AudioUnitParameterOptions::Flag_CanRamp;
                p.maxValue = 2.;
                p.defaultValue = 1.;
                let name = match (*unit).mode {
                    LANGUAGE => NSLocale::preferredLanguages().objectAtIndex(0).to_string(),
                    _ => "Gain".to_owned(),
                };
                for (to, from) in p.name.iter_mut().zip(name.bytes()) {
                    *to = from as i8;
                }
                out.cast::<AudioUnitParameterInfo>().write(p);
            }
            kAudioUnitProperty_Latency => {
                let gain = f32::from_bits((*unit).gain.load(Relaxed));
                out.cast::<f64>()
                    .write(if gain > 1. { 96. } else { 48. } / 48000.);
            }
            kAudioUnitProperty_TailTime => out.cast::<f64>().write(0.025),
            kAudioUnitProperty_MIDIOutputCallbackInfo
                if matches!((*unit).mode, OCTAVE | BUSY_OCTAVE | FORWARD) =>
            {
                let names = NSArray::from_retained_slice(&[NSString::from_str("Octave")]);
                out.cast::<*mut NSArray<NSString>>()
                    .write(Retained::into_raw(names));
            }
            kAudioUnitProperty_CocoaUI if (*unit).mode == VIEW => {
                let (bundle, class) = view::factory();
                out.cast::<[*mut c_void; 2]>().write([
                    Retained::into_raw(bundle).cast(),
                    Retained::into_raw(class).cast(),
                ]);
            }
            kAudioUnitProperty_ParameterStringFromValue if (*unit).mode == VIEW => {
                let text = CFRetained::into_raw(CFString::from_str(&view::shown()));
                (*out.cast::<AudioUnitParameterStringFromValue>()).outString = text.as_ptr();
            }
            kAudioUnitProperty_ClassInfo => out
                .cast::<*mut NSDictionary>()
                .write(Retained::into_raw(NSDictionary::new())),
            _ => return -10879,
        }
    }
    0
}

unsafe extern "C" fn set(
    unit: Unit,
    property: u32,
    _: u32,
    _: u32,
    data: *const c_void,
    _: u32,
) -> i32 {
    // SAFETY: configuration is complete before rendering. Values have the
    // C layout specified for each property.
    unsafe {
        match property {
            kAudioUnitProperty_StreamFormat => {
                if (*unit).mode == MONO
                    && (*data.cast::<AudioStreamBasicDescription>()).mChannelsPerFrame != 1
                {
                    return -10868;
                }
            }
            kAudioUnitProperty_MaximumFramesPerSlice => (*unit).max = *data.cast(),
            kAudioUnitProperty_OfflineRender => (*unit).offline = *data.cast::<u32>() != 0,
            kAudioUnitProperty_SetRenderCallback => (*unit).input = Some(*data.cast()),
            kAudioUnitProperty_HostCallbacks => (*unit).host = Some(*data.cast()),
            kAudioUnitProperty_MIDIOutputCallback => (*unit).output = Some(*data.cast()),
            kAudioUnitProperty_ClassInfo => return -50,
            _ => return -10879,
        }
    }
    0
}

unsafe extern "C" fn read(unit: Unit, _: u32, _: u32, _: u32, out: *mut f32) -> i32 {
    // SAFETY: out is a writable parameter value. Gain is atomic.
    unsafe { *out = f32::from_bits((*unit).gain.load(Relaxed)) };
    0
}
#[repr(C)]
struct Notification {
    kind: AudioUnitEventType,
    parameter: AudioUnitParameter,
}
unsafe extern "C" {
    fn AUEventListenerNotify(
        listener: AUEventListenerRef,
        object: *mut c_void,
        event: *const Notification,
    ) -> i32;
}

unsafe extern "C" fn write(unit: Unit, _: u32, _: u32, _: u32, value: f32, _: u32) -> i32 {
    // SAFETY: the live instance shares only this atomic with the UI.
    unsafe {
        (*unit).gain.store(value.to_bits(), Relaxed);
        if (*unit).mode == VIEW {
            view::ask();
        }
        // A special control value simulates a gesture originating in the unit.
        if value == 0.75
            && let (Some(callback), data) = (*unit).list_change
        {
            callback(
                NonNull::new(data).unwrap(),
                (*unit).instance,
                kAudioUnitProperty_ParameterList,
                0,
                0,
            );
        }
        if value == 0.25 {
            use AudioUnitEventType as Kind;
            for kind in [
                Kind::BeginParameterChangeGesture,
                Kind::ParameterValueChange,
                Kind::EndParameterChangeGesture,
            ] {
                let event = Notification {
                    kind,
                    parameter: AudioUnitParameter {
                        mAudioUnit: (*unit).instance,
                        mParameterID: LEVEL,
                        mScope: 0,
                        mElement: 0,
                    },
                };
                assert_eq!(
                    AUEventListenerNotify(ptr::null_mut(), ptr::null_mut(), &event),
                    0
                );
            }
        }
    }
    0
}
unsafe extern "C" fn schedule(unit: Unit, events: *const Event, count: u32) -> i32 {
    if count > 64 {
        return -50;
    }
    // SAFETY: bounded copy into the render thread's private array.
    unsafe {
        (*unit).changes = count as usize;
        ptr::copy_nonoverlapping(events, (&raw mut (*unit).events).cast(), count as usize)
    };
    0
}

impl MidiOutput {
    unsafe fn send(self, stamp: *const AudioTimeStamp, notes: &[(u32, u32, u32, u32)]) {
        // SAFETY: the host keeps the callback alive, and there are at most 64 notes.
        unsafe {
            // One `MIDIPacketList` with a packet for each note: the time, the number of
            // bytes, and the bytes, padded to 16.
            let mut list = [0u8; 4 + 64 * 16];
            list[..4].copy_from_slice(&(notes.len() as u32).to_ne_bytes());
            let packets = list[4..].as_chunks_mut::<16>().0.iter_mut();
            for (packet, &(at, status, key, velocity)) in packets.zip(notes) {
                packet[..8].copy_from_slice(&u64::from(at).to_ne_bytes());
                packet[8..10].copy_from_slice(&3u16.to_ne_bytes());
                let is_note = matches!(status, 0x80 | 0x90);
                let key = key + if is_note { 12 } else { 0 };
                packet[10..13].copy_from_slice(&[status, key, velocity].map(|v| v as u8));
            }
            (self.call)(self.data, stamp, 0, list.as_ptr().cast());
            // The host has no use for a second output.
            (self.call)(self.data, stamp, 1, list.as_ptr().cast());
        }
    }
}

unsafe extern "C" fn midi(unit: Unit, status: u32, a: u32, b: u32, offset: u32) -> i32 {
    // SAFETY: MIDI and render run serially on the audio thread.
    unsafe {
        let i = (*unit).count;
        if i == 64 {
            return -50;
        }
        (*unit).notes[i] = (offset, status, a, b);
        (*unit).count += 1;
        if (*unit).mode == FORWARD
            && let Some(output) = (*unit).output
        {
            output.send(ptr::null(), &[(*unit).notes[i]]);
        }
    }
    0
}
unsafe extern "C" fn reset(unit: Unit, _: u32, _: u32) -> i32 {
    // SAFETY: called only between renders.
    unsafe { (*unit).keys = [0.; 128] };
    0
}

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioWorkIntervalCreate(name: *const i8, clock: u32, data: *mut c_void) -> *mut c_void;
    fn os_workgroup_join(group: *mut c_void, token: *mut [u32; 10]) -> i32;
    fn os_workgroup_leave(group: *mut c_void, token: *mut [u32; 10]);
    fn os_release(object: *mut c_void);
}

/// macOS takes a thread that is in a workgroup into no other one.
fn is_in_a_workgroup() -> bool {
    // SAFETY: the token has the size of macOS's, and the thread leaves what it joins.
    unsafe {
        let clock = libc::OS_CLOCK_MACH_ABSOLUTE_TIME;
        let other = AudioWorkIntervalCreate(c"test".as_ptr(), clock, ptr::null_mut());
        assert!(!other.is_null());
        let mut token = [0; 10];
        let result = os_workgroup_join(other, &mut token);
        if result == 0 {
            os_workgroup_leave(other, &mut token);
        }
        os_release(other);
        result == libc::EALREADY
    }
}

unsafe extern "C" fn render(
    unit: Unit,
    flags: NonNull<AudioUnitRenderActionFlags>,
    stamp: NonNull<AudioTimeStamp>,
    _: u32,
    frames: u32,
    list: *mut AudioBufferList,
) -> i32 {
    // SAFETY: the registrar dispatches with the factory's live pointer.
    // The render thread owns the event arrays. Buffers span frames samples.
    unsafe {
        let mode = (*unit).mode;
        if mode == CRASH {
            libc::_exit(23)
        }
        if mode == HANG {
            // Simulate a missed watchdog deadline without monopolizing a core.
            std::thread::sleep(std::time::Duration::from_secs(20));
        }
        if (mode == MONO && !(*unit).offline)
            || frames > (*unit).max
            || stamp.as_ref().mSampleTime != (*unit).sample
        {
            return -50;
        }
        let notes = &(&(*unit).notes)[..(*unit).count];
        if mode != FORWARD
            && let Some(output) = (*unit).output
        {
            output.send(stamp.as_ptr(), notes);
        }
        // Count from the first key so the lead-in does not use up the busy block.
        if (*unit).busy.is_none()
            && (matches!(mode, BUSY | LATE)
                || (matches!(mode, BUSY_OCTAVE | FORWARD) && notes.iter().any(|n| n.1 == 0x90)))
        {
            let start = (*unit).sample + 2. * f64::from(frames);
            (*unit).busy = Some(start..start + f64::from(frames));
        }
        if (*unit)
            .busy
            .as_ref()
            .is_some_and(|range| range.contains(&(*unit).sample))
            && (*unit).refusals < 3
        {
            (*unit).refusals += 1;
            if mode != LATE && (*unit).offline {
                // Keep the scheduled notes for the next try.
                return kAudioUnitErr_CannotDoInCurrentContext;
            }
            // The host goes on without this slice.
            (*unit).sample += frames as f64;
            (*unit).count = 0;
            (*unit).changes = 0;
            return match mode {
                LATE => kAudioUnitErr_RenderTimeout,
                _ => kAudioUnitErr_CannotDoInCurrentContext,
            };
        }
        (*unit).refusals = 0;
        (*unit).sample += frames as f64;
        if let Some(cb) = (*unit).input {
            let status = cb.inputProc.unwrap()(
                NonNull::new(cb.inputProcRefCon).unwrap(),
                flags,
                stamp,
                0,
                frames,
                list,
            );
            if status != 0 {
                return status;
            }
        }
        let Some(host) = (*unit).host else { return -50 };
        let mut bpm = 0.;
        host.beatAndTempoProc.unwrap()(host.hostUserData, ptr::null_mut(), &mut bpm);
        if bpm != 120. || moss_audio_engine::allocation_violations() != 0 {
            return -50;
        }
        let mut gain = f32::from_bits((*unit).gain.load(Relaxed));
        let inside = (mode == WORKGROUP).then(is_in_a_workgroup);
        for frame in 0..frames {
            for j in 0..(*unit).count {
                let (at, status, key, velocity) = (*unit).notes[j];
                if at == frame && matches!(status, 0x90 | 0x80) {
                    (*unit).keys[key as usize] = if status == 0x90 {
                        velocity as f32 / 127.
                    } else {
                        0.
                    };
                }
            }
            for j in 0..(*unit).changes {
                let event = (*unit).events[j];
                if frame < event.offset {
                    continue;
                }
                gain = if event.kind == 1 {
                    f32::from_bits(event.duration)
                } else {
                    let t = ((frame - event.offset) as f32 / event.duration as f32).min(1.);
                    event.start + (event.end - event.start) * t
                };
            }
            let mut tone = 0.;
            if matches!(mode, TONE | MUSIC) {
                for key in 0..128 {
                    let hz = 440. * 2f32.powf((key as f32 - 69.) / 12.);
                    tone += (*unit).keys[key]
                        * 0.1
                        * ((stamp.as_ref().mSampleTime as f32 + frame as f32)
                            * hz
                            * std::f32::consts::TAU
                            / 48000.)
                            .cos();
                }
            }
            for ch in 0..(*list).mNumberBuffers as usize {
                let buf = (&raw mut (*list).mBuffers).cast::<AudioBuffer>().add(ch);
                let sample = (*buf).mData.cast::<f32>().add(frame as usize);
                let input = if mode == TONE { 0. } else { *sample };
                *sample = inside.map_or((input + tone) * gain, f32::from);
            }
        }
        (*unit).count = 0;
        if (*unit).changes != 0 {
            (*unit).gain.store(gain.to_bits(), Relaxed);
        }
        (*unit).changes = 0;
    }
    0
}
