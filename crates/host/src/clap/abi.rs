//! The C interface of CLAP 1.2.11, as far as Moss uses it.
//!
//! Written after <https://github.com/free-audio/clap>, whose licence is:
//!
//! MIT License
//!
//! Copyright (c) 2021 Alexandre BIQUE
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.
//!
//! The names are those of C without `clap_`. Functions are optional, because
//! nothing stops a plug-in from leaving one out. The thread that may call each is
//! in brackets.

use std::ffi::{CStr, c_char, c_void};

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub revision: u32,
}

pub const VERSION: Version = Version {
    major: 1,
    minor: 2,
    revision: 11,
};

// ---- the library ----------------------------------------------------------------

/// The symbol is a [`PluginEntry`], not a function.
pub const ENTRY: &CStr = c"clap_entry";
pub const PLUGIN_FACTORY: &CStr = c"clap.plugin-factory";

#[repr(C)]
pub struct PluginEntry {
    /// Compatible if its major number is at least 1.
    pub version: Version,
    /// Gets the path of the bundle. After `false`, nothing else may be called.
    pub init: Option<unsafe extern "C" fn(path: *const c_char) -> bool>,
    pub deinit: Option<unsafe extern "C" fn()>,
    /// The result belongs to the library.
    pub get_factory: Option<unsafe extern "C" fn(id: *const c_char) -> *const c_void>,
}

#[repr(C)]
pub struct PluginFactory {
    pub get_plugin_count: Option<unsafe extern "C" fn(*const PluginFactory) -> u32>,
    pub get_plugin_descriptor:
        Option<unsafe extern "C" fn(*const PluginFactory, index: u32) -> *const PluginDescriptor>,
    pub create_plugin: Option<
        unsafe extern "C" fn(
            *const PluginFactory,
            *const Host,
            plugin_id: *const c_char,
        ) -> *const Plugin,
    >,
}

#[repr(C)]
pub struct PluginDescriptor {
    pub version: Version,
    /// Never null, as the name. The others can be null or empty.
    pub id: *const c_char,
    pub name: *const c_char,
    pub vendor: *const c_char,
    pub url: *const c_char,
    pub manual_url: *const c_char,
    pub support_url: *const c_char,
    pub plugin_version: *const c_char,
    pub description: *const c_char,
    /// Ends with a null.
    pub features: *const *const c_char,
}

// ---- the plug-in ----------------------------------------------------------------

#[repr(C)]
pub struct Plugin {
    pub descriptor: *const PluginDescriptor,
    pub data: *mut c_void,
    /// [main] After `false`, only `destroy` may be called.
    pub init: Option<unsafe extern "C" fn(*const Plugin) -> bool>,
    /// [main, inactive]
    pub destroy: Option<unsafe extern "C" fn(*const Plugin)>,
    /// [main, inactive] Latency and ports stay the same until `deactivate`.
    pub activate: Option<
        unsafe extern "C" fn(
            *const Plugin,
            sample_rate: f64,
            min_frames: u32,
            max_frames: u32,
        ) -> bool,
    >,
    /// [main, active]
    pub deactivate: Option<unsafe extern "C" fn(*const Plugin)>,
    /// [audio, active, not processing]
    pub start_processing: Option<unsafe extern "C" fn(*const Plugin) -> bool>,
    /// [audio, active, processing]
    pub stop_processing: Option<unsafe extern "C" fn(*const Plugin)>,
    /// [audio, active] Clears all sound, as if no note had ever been played.
    pub reset: Option<unsafe extern "C" fn(*const Plugin)>,
    /// [audio, active, processing]
    pub process: Option<unsafe extern "C" fn(*const Plugin, *const Process) -> i32>,
    /// [any thread] Not before `init`.
    pub get_extension: Option<unsafe extern "C" fn(*const Plugin, *const c_char) -> *const c_void>,
    /// [main] After `request_callback`.
    pub on_main_thread: Option<unsafe extern "C" fn(*const Plugin)>,
}

#[repr(C)]
pub struct Host {
    pub version: Version,
    pub data: *mut c_void,
    pub name: *const c_char,
    pub vendor: *const c_char,
    pub url: *const c_char,
    pub host_version: *const c_char,
    /// [any thread]
    pub get_extension: Option<unsafe extern "C" fn(*const Host, *const c_char) -> *const c_void>,
    /// [any thread] Deactivate and activate again, as soon as possible.
    pub request_restart: Option<unsafe extern "C" fn(*const Host)>,
    /// [any thread]
    pub request_process: Option<unsafe extern "C" fn(*const Host)>,
    /// [any thread]
    pub request_callback: Option<unsafe extern "C" fn(*const Host)>,
}

// ---- sound ----------------------------------------------------------------------

pub const PROCESS_ERROR: i32 = 0;
pub const PROCESS_CONTINUE: i32 = 1;
pub const PROCESS_CONTINUE_IF_NOT_QUIET: i32 = 2;
pub const PROCESS_TAIL: i32 = 3;
pub const PROCESS_SLEEP: i32 = 4;

#[repr(C)]
pub struct Process {
    /// Goes up by the length of each block. -1 if there is no such clock.
    pub steady_time: i64,
    pub frames: u32,
    /// Null: free running, without a host's transport.
    pub transport: *const Transport,
    pub inputs: *const AudioBuffer,
    pub outputs: *mut AudioBuffer,
    /// As many as the plug-in has ports.
    pub input_count: u32,
    pub output_count: u32,
    /// Sorted by time.
    pub in_events: *const InputEvents,
    pub out_events: *const OutputEvents,
}

#[repr(C)]
pub struct AudioBuffer {
    /// One pointer for each channel.
    pub data32: *mut *mut f32,
    pub data64: *mut *mut f64,
    pub channel_count: u32,
    pub latency: u32,
    /// A bit for each channel whose samples are all the same.
    pub constant_mask: u64,
}

// ---- events ---------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct EventHeader {
    /// Of the whole event with this header.
    pub size: u32,
    /// In frames from the start of the block.
    pub time: u32,
    /// [`CORE_EVENTS`] for those below.
    pub space_id: u16,
    pub kind: u16,
    pub flags: u32,
}

pub const CORE_EVENTS: u16 = 0;

pub const EVENT_NOTE_ON: u16 = 0;
pub const EVENT_NOTE_OFF: u16 = 1;
pub const EVENT_NOTE_CHOKE: u16 = 2;
pub const EVENT_NOTE_END: u16 = 3;
pub const EVENT_NOTE_EXPRESSION: u16 = 4;
pub const EVENT_PARAM_VALUE: u16 = 5;
pub const EVENT_PARAM_MOD: u16 = 6;
pub const EVENT_PARAM_GESTURE_BEGIN: u16 = 7;
pub const EVENT_PARAM_GESTURE_END: u16 = 8;
pub const EVENT_TRANSPORT: u16 = 9;
pub const EVENT_MIDI: u16 = 10;

pub const EVENT_IS_LIVE: u32 = 1 << 0;
/// The plug-in changed a value by itself, such as after a MIDI controller.
pub const EVENT_DONT_RECORD: u32 = 1 << 1;

/// On, off, choke and end.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NoteEvent {
    pub header: EventHeader,
    /// -1 for none or for all, as the next three.
    pub note_id: i32,
    pub port_index: i16,
    pub channel: i16,
    pub key: i16,
    /// 0 to 1.
    pub velocity: f64,
}

pub const EXPRESSION_VOLUME: i32 = 0;
pub const EXPRESSION_PAN: i32 = 1;
/// In semitones, from -120 to 120.
pub const EXPRESSION_TUNING: i32 = 2;
pub const EXPRESSION_VIBRATO: i32 = 3;
pub const EXPRESSION_EXPRESSION: i32 = 4;
pub const EXPRESSION_BRIGHTNESS: i32 = 5;
/// 0 to 1.
pub const EXPRESSION_PRESSURE: i32 = 6;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NoteExpressionEvent {
    pub header: EventHeader,
    pub expression: i32,
    pub note_id: i32,
    pub port_index: i16,
    pub channel: i16,
    pub key: i16,
    pub value: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ParamValueEvent {
    pub header: EventHeader,
    pub param_id: u32,
    /// Of [`ParamInfo`], or null.
    pub cookie: *mut c_void,
    pub note_id: i32,
    pub port_index: i16,
    pub channel: i16,
    pub key: i16,
    /// In the range of the parameter, not from 0 to 1.
    pub value: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ParamGestureEvent {
    pub header: EventHeader,
    pub param_id: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct MidiEvent {
    pub header: EventHeader,
    pub port_index: u16,
    pub data: [u8; 3],
}

pub const TRANSPORT_HAS_TEMPO: u32 = 1 << 0;
pub const TRANSPORT_HAS_BEATS: u32 = 1 << 1;
pub const TRANSPORT_HAS_SECONDS: u32 = 1 << 2;
pub const TRANSPORT_HAS_TIME_SIGNATURE: u32 = 1 << 3;
pub const TRANSPORT_IS_PLAYING: u32 = 1 << 4;
pub const TRANSPORT_IS_RECORDING: u32 = 1 << 5;
pub const TRANSPORT_IS_LOOP_ACTIVE: u32 = 1 << 6;
pub const TRANSPORT_IS_WITHIN_PRE_ROLL: u32 = 1 << 7;

/// Beats and seconds are integers: this many are one beat, or one second.
pub const TIME_FACTOR: f64 = (1_i64 << 31) as f64;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Transport {
    pub header: EventHeader,
    pub flags: u32,
    pub position_beats: i64,
    pub position_seconds: i64,
    pub tempo: f64,
    /// For each frame, until the next transport event.
    pub tempo_increment: f64,
    pub loop_start_beats: i64,
    pub loop_end_beats: i64,
    pub loop_start_seconds: i64,
    pub loop_end_seconds: i64,
    pub bar_start: i64,
    /// The bar at position zero has the number 0.
    pub bar_number: i32,
    pub time_signature_numerator: u16,
    pub time_signature_denominator: u16,
}

#[repr(C)]
pub struct InputEvents {
    pub context: *mut c_void,
    pub size: Option<unsafe extern "C" fn(*const InputEvents) -> u32>,
    pub get: Option<unsafe extern "C" fn(*const InputEvents, index: u32) -> *const EventHeader>,
}

#[repr(C)]
pub struct OutputEvents {
    pub context: *mut c_void,
    /// Copies the event. `false` if there is no room for it.
    pub try_push: Option<unsafe extern "C" fn(*const OutputEvents, *const EventHeader) -> bool>,
}

// ---- ports ----------------------------------------------------------------------

pub const INVALID_ID: u32 = u32::MAX;
pub const NAME_SIZE: usize = 256;
pub const PATH_SIZE: usize = 1024;

pub const EXT_AUDIO_PORTS: &CStr = c"clap.audio-ports";
/// The main port has the index 0.
pub const AUDIO_PORT_IS_MAIN: u32 = 1 << 0;

/// Ports may change only while the plug-in is inactive.
#[repr(C)]
pub struct PluginAudioPorts {
    /// [main]
    pub count: Option<unsafe extern "C" fn(*const Plugin, is_input: bool) -> u32>,
    /// [main]
    pub get: Option<
        unsafe extern "C" fn(*const Plugin, index: u32, is_input: bool, *mut AudioPortInfo) -> bool,
    >,
}

#[repr(C)]
pub struct AudioPortInfo {
    pub id: u32,
    pub name: [c_char; NAME_SIZE],
    pub flags: u32,
    pub channel_count: u32,
    pub port_type: *const c_char,
    pub in_place_pair: u32,
}

#[repr(C)]
pub struct HostAudioPorts {
    /// [main]
    pub is_rescan_flag_supported: Option<unsafe extern "C" fn(*const Host, flag: u32) -> bool>,
    /// [main]
    pub rescan: Option<unsafe extern "C" fn(*const Host, flags: u32)>,
}

pub const AUDIO_PORTS_RESCAN_NAMES: u32 = 1 << 0;

pub const EXT_NOTE_PORTS: &CStr = c"clap.note-ports";
/// [`NoteEvent`] and [`NoteExpressionEvent`].
pub const DIALECT_CLAP: u32 = 1 << 0;
/// [`MidiEvent`].
pub const DIALECT_MIDI: u32 = 1 << 1;
pub const DIALECT_MIDI_MPE: u32 = 1 << 2;
pub const DIALECT_MIDI2: u32 = 1 << 3;

#[repr(C)]
pub struct PluginNotePorts {
    /// [main]
    pub count: Option<unsafe extern "C" fn(*const Plugin, is_input: bool) -> u32>,
    /// [main]
    pub get: Option<
        unsafe extern "C" fn(*const Plugin, index: u32, is_input: bool, *mut NotePortInfo) -> bool,
    >,
}

#[repr(C)]
pub struct NotePortInfo {
    pub id: u32,
    /// Bits.
    pub supported_dialects: u32,
    /// One of them.
    pub preferred_dialect: u32,
    pub name: [c_char; NAME_SIZE],
}

#[repr(C)]
pub struct HostNotePorts {
    /// [main] The dialects that the host can send and receive.
    pub supported_dialects: Option<unsafe extern "C" fn(*const Host) -> u32>,
    /// [main]
    pub rescan: Option<unsafe extern "C" fn(*const Host, flags: u32)>,
}

pub const NOTE_PORTS_RESCAN_ALL: u32 = 1 << 0;

// ---- parameters -----------------------------------------------------------------

pub const EXT_PARAMS: &CStr = c"clap.params";

/// Only whole numbers. The plug-in cuts off the rest.
pub const PARAM_IS_STEPPED: u32 = 1 << 0;
pub const PARAM_IS_HIDDEN: u32 = 1 << 2;
pub const PARAM_IS_READONLY: u32 = 1 << 3;
pub const PARAM_IS_BYPASS: u32 = 1 << 4;
pub const PARAM_IS_AUTOMATABLE: u32 = 1 << 5;
pub const PARAM_IS_ENUM: u32 = 1 << 16;

#[repr(C)]
pub struct ParamInfo {
    pub id: u32,
    pub flags: u32,
    /// Helps the plug-in to find the parameter. Valid until a rescan of everything.
    pub cookie: *mut c_void,
    pub name: [c_char; NAME_SIZE],
    /// With `/` between the parts.
    pub module: [c_char; PATH_SIZE],
    pub min_value: f64,
    pub max_value: f64,
    pub default_value: f64,
}

#[repr(C)]
pub struct PluginParams {
    /// [main]
    pub count: Option<unsafe extern "C" fn(*const Plugin) -> u32>,
    /// [main]
    pub get_info: Option<unsafe extern "C" fn(*const Plugin, index: u32, *mut ParamInfo) -> bool>,
    /// [main]
    pub get_value: Option<unsafe extern "C" fn(*const Plugin, id: u32, *mut f64) -> bool>,
    /// [main]
    pub value_to_text: Option<
        unsafe extern "C" fn(
            *const Plugin,
            id: u32,
            value: f64,
            *mut c_char,
            capacity: u32,
        ) -> bool,
    >,
    /// [main]
    pub text_to_value:
        Option<unsafe extern "C" fn(*const Plugin, id: u32, *const c_char, *mut f64) -> bool>,
    /// [audio if active, otherwise main] Never at the same time as `process`.
    pub flush:
        Option<unsafe extern "C" fn(*const Plugin, *const InputEvents, *const OutputEvents)>,
}

pub const PARAM_RESCAN_VALUES: u32 = 1 << 0;
pub const PARAM_RESCAN_TEXT: u32 = 1 << 1;
pub const PARAM_RESCAN_INFO: u32 = 1 << 2;
/// Only while inactive.
pub const PARAM_RESCAN_ALL: u32 = 1 << 3;

#[repr(C)]
pub struct HostParams {
    /// [main]
    pub rescan: Option<unsafe extern "C" fn(*const Host, flags: u32)>,
    /// [main]
    pub clear: Option<unsafe extern "C" fn(*const Host, id: u32, flags: u32)>,
    /// [any thread but audio]
    pub request_flush: Option<unsafe extern "C" fn(*const Host)>,
}

// ---- state ----------------------------------------------------------------------

pub const EXT_STATE: &CStr = c"clap.state";

#[repr(C)]
pub struct PluginState {
    /// [main]
    pub save: Option<unsafe extern "C" fn(*const Plugin, *const OutputStream) -> bool>,
    /// [main]
    pub load: Option<unsafe extern "C" fn(*const Plugin, *const InputStream) -> bool>,
}

#[repr(C)]
pub struct HostState {
    /// [main]
    pub mark_dirty: Option<unsafe extern "C" fn(*const Host)>,
}

#[repr(C)]
pub struct InputStream {
    pub context: *mut c_void,
    /// The number of bytes read, 0 at the end, -1 for an error.
    pub read: Option<unsafe extern "C" fn(*const InputStream, *mut c_void, size: u64) -> i64>,
}

#[repr(C)]
pub struct OutputStream {
    pub context: *mut c_void,
    /// The number of bytes written, -1 for an error.
    pub write: Option<unsafe extern "C" fn(*const OutputStream, *const c_void, size: u64) -> i64>,
}

// ---- time -----------------------------------------------------------------------

pub const EXT_LATENCY: &CStr = c"clap.latency";

#[repr(C)]
pub struct PluginLatency {
    /// [main, active] In frames.
    pub get: Option<unsafe extern "C" fn(*const Plugin) -> u32>,
}

#[repr(C)]
pub struct HostLatency {
    /// [main, while activating]
    pub changed: Option<unsafe extern "C" fn(*const Host)>,
}

pub const EXT_TAIL: &CStr = c"clap.tail";

#[repr(C)]
pub struct PluginTail {
    /// [main, audio] In frames. `i32::MAX` and above: without end.
    pub get: Option<unsafe extern "C" fn(*const Plugin) -> u32>,
}

#[repr(C)]
pub struct HostTail {
    /// [audio]
    pub changed: Option<unsafe extern "C" fn(*const Host)>,
}

pub const EXT_RENDER: &CStr = c"clap.render";
pub const RENDER_REALTIME: i32 = 0;
pub const RENDER_OFFLINE: i32 = 1;

#[repr(C)]
pub struct PluginRender {
    /// [main]
    pub has_hard_realtime_requirement: Option<unsafe extern "C" fn(*const Plugin) -> bool>,
    /// [main]
    pub set: Option<unsafe extern "C" fn(*const Plugin, mode: i32) -> bool>,
}

pub const EXT_TIMER_SUPPORT: &CStr = c"clap.timer-support";

#[repr(C)]
pub struct PluginTimerSupport {
    /// [main]
    pub on_timer: Option<unsafe extern "C" fn(*const Plugin, timer_id: u32)>,
}

#[repr(C)]
pub struct HostTimerSupport {
    /// [main]
    pub register_timer:
        Option<unsafe extern "C" fn(*const Host, period_ms: u32, timer_id: *mut u32) -> bool>,
    /// [main]
    pub unregister_timer: Option<unsafe extern "C" fn(*const Host, timer_id: u32) -> bool>,
}

// ---- checks ---------------------------------------------------------------------

pub const EXT_THREAD_CHECK: &CStr = c"clap.thread-check";

#[repr(C)]
pub struct HostThreadCheck {
    /// [any thread]
    pub is_main_thread: Option<unsafe extern "C" fn(*const Host) -> bool>,
    /// [any thread]
    pub is_audio_thread: Option<unsafe extern "C" fn(*const Host) -> bool>,
}

pub const EXT_LOG: &CStr = c"clap.log";
pub const LOG_WARNING: i32 = 2;
pub const LOG_ERROR: i32 = 3;
pub const LOG_FATAL: i32 = 4;
pub const LOG_HOST_MISBEHAVING: i32 = 5;
pub const LOG_PLUGIN_MISBEHAVING: i32 = 6;

#[repr(C)]
pub struct HostLog {
    /// [any thread]
    pub log: Option<unsafe extern "C" fn(*const Host, severity: i32, *const c_char)>,
}

// ---- the window -----------------------------------------------------------------

pub const EXT_GUI: &CStr = c"clap.gui";
/// Sizes are in points, and `set_scale` is not used.
pub const WINDOW_API_COCOA: &CStr = c"cocoa";

#[repr(C)]
pub struct Window {
    pub api: *const c_char,
    /// An `NSView`.
    pub view: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct GuiResizeHints {
    pub can_resize_horizontally: bool,
    pub can_resize_vertically: bool,
    pub preserve_aspect_ratio: bool,
    pub aspect_ratio_width: u32,
    pub aspect_ratio_height: u32,
}

/// All on the main thread. First `create`, then `get_size`, `set_parent` and
/// `show`, at last `destroy`.
#[repr(C)]
pub struct PluginGui {
    pub is_api_supported:
        Option<unsafe extern "C" fn(*const Plugin, api: *const c_char, is_floating: bool) -> bool>,
    pub get_preferred_api: Option<
        unsafe extern "C" fn(
            *const Plugin,
            api: *mut *const c_char,
            is_floating: *mut bool,
        ) -> bool,
    >,
    pub create:
        Option<unsafe extern "C" fn(*const Plugin, api: *const c_char, is_floating: bool) -> bool>,
    pub destroy: Option<unsafe extern "C" fn(*const Plugin)>,
    pub set_scale: Option<unsafe extern "C" fn(*const Plugin, scale: f64) -> bool>,
    pub get_size:
        Option<unsafe extern "C" fn(*const Plugin, width: *mut u32, height: *mut u32) -> bool>,
    pub can_resize: Option<unsafe extern "C" fn(*const Plugin) -> bool>,
    pub get_resize_hints: Option<unsafe extern "C" fn(*const Plugin, *mut GuiResizeHints) -> bool>,
    /// Finds the nearest possible size, and changes nothing.
    pub adjust_size:
        Option<unsafe extern "C" fn(*const Plugin, width: *mut u32, height: *mut u32) -> bool>,
    pub set_size: Option<unsafe extern "C" fn(*const Plugin, width: u32, height: u32) -> bool>,
    pub set_parent: Option<unsafe extern "C" fn(*const Plugin, *const Window) -> bool>,
    /// Only of a window of its own, as the next one.
    pub set_transient: Option<unsafe extern "C" fn(*const Plugin, *const Window) -> bool>,
    pub suggest_title: Option<unsafe extern "C" fn(*const Plugin, *const c_char)>,
    pub show: Option<unsafe extern "C" fn(*const Plugin) -> bool>,
    pub hide: Option<unsafe extern "C" fn(*const Plugin) -> bool>,
}

/// All on any thread.
#[repr(C)]
pub struct HostGui {
    pub resize_hints_changed: Option<unsafe extern "C" fn(*const Host)>,
    /// `true` accepts the size, and `set_size` does not follow.
    pub request_resize: Option<unsafe extern "C" fn(*const Host, width: u32, height: u32) -> bool>,
    pub request_show: Option<unsafe extern "C" fn(*const Host) -> bool>,
    pub request_hide: Option<unsafe extern "C" fn(*const Host) -> bool>,
    /// After `was_destroyed`, the host must still call `destroy`.
    pub closed: Option<unsafe extern "C" fn(*const Host, was_destroyed: bool)>,
}

/// Compared with the headers of CLAP 1.2.11 by a C compiler.
#[cfg(target_pointer_width = "64")]
const _: () = {
    use std::mem::{offset_of as at, size_of as size};
    assert!(size::<PluginEntry>() == 40);
    assert!(size::<PluginFactory>() == 24);
    assert!(size::<PluginDescriptor>() == 88 && at!(PluginDescriptor, features) == 80);
    assert!(size::<Plugin>() == 96 && at!(Plugin, process) == 72);
    assert!(size::<Host>() == 88 && at!(Host, get_extension) == 56);
    assert!(size::<Process>() == 64 && at!(Process, in_events) == 48);
    assert!(size::<AudioBuffer>() == 32);
    assert!(size::<EventHeader>() == 16 && at!(EventHeader, flags) == 12);
    assert!(size::<NoteEvent>() == 40 && at!(NoteEvent, velocity) == 32);
    assert!(size::<NoteExpressionEvent>() == 40 && at!(NoteExpressionEvent, value) == 32);
    assert!(size::<ParamValueEvent>() == 56 && at!(ParamValueEvent, value) == 48);
    assert!(size::<ParamGestureEvent>() == 20);
    assert!(size::<MidiEvent>() == 24 && at!(MidiEvent, data) == 18);
    assert!(size::<Transport>() == 104 && at!(Transport, bar_number) == 96);
    assert!(size::<InputEvents>() == 24 && size::<OutputEvents>() == 16);
    assert!(size::<AudioPortInfo>() == 288 && at!(AudioPortInfo, port_type) == 272);
    assert!(size::<NotePortInfo>() == 268);
    assert!(size::<ParamInfo>() == 1320 && at!(ParamInfo, min_value) == 1296);
    assert!(size::<PluginParams>() == 48 && size::<HostParams>() == 24);
    assert!(size::<InputStream>() == 16 && size::<OutputStream>() == 16);
    assert!(size::<Window>() == 16 && size::<GuiResizeHints>() == 12);
    assert!(size::<PluginGui>() == 120 && at!(PluginGui, set_parent) == 80);
    assert!(size::<HostGui>() == 40);
};
