//! An open project without its window: everything that happens between what
//! people see and the crates that do one thing each.
//!
//! ```text
//!                      ┌──────────────── Session ────────────────┐
//!  window ── edit ───► │ Editor ──► Planner ──► Engine           │ ──► ears
//!         ◄─ project ─ │   ▲  ▲        ▲                         │
//!                      │   │  └── sounds: files, plugins, renders │
//!                      │   ├───── recording: keys, microphone      │
//!                      │   └───── sharing: server, people, room    │
//!                      └──────────────────────────────────────────┘
//! ```
//!
//! [`Session`] lives on the main thread and never blocks it. What takes time
//! happens on threads of its own, and [`Session::tick`], called about 100 times a
//! second, collects the results and says what is different now.
//!
//! The three parts do not know each other. Each gets the [`Core`](state::Core),
//! which has what they share, and `session.rs` carries between them what one has
//! for another.

mod automation;
mod call;
mod effects;
pub use effects::{
    midi_parameters, parameter as built_in_parameter, parameters as built_in_parameters,
};
pub use moss_model::MidiEffect;
mod error;
mod midi_files;
mod ownership;
mod plan;
mod profile;
mod recording;
mod session;
mod sharing;
mod sounds;
mod state;
mod transport;

pub use automation::{AutomationMode, Movable};
pub use call::{CallState, CallStatus, Caller, MOST_VOLUME_DB};
pub use error::SessionError;
pub use moss_instruments::{Instrument, PADS};
pub use plan::RegionSound;
pub use profile::{Profile, SavedServer};
pub use recording::{
    InterruptedRecording, Keyboards, LiveEvent, MONITORING_NOTICE, PreviousPass, RecordingPreview,
};
pub use session::{AgentEdit, Session, StackView};
pub use sharing::{
    FollowState, PersonState, PreparedJoin, ShareTarget, SharedCopy, SharingState, SharingStatus,
};
/// What a new build of a plug-in has to wait for.
pub enum BuildWait {
    Recording,
    Bounce,
    Settings(String),
}

pub use sounds::{
    Analysis, BounceRange, BounceResult, BounceSource, Destination, ExportOptions, FileImport,
    FileState, FilesPerBounce, GainMethod, GainProcess, GainTarget, InPlaceOptions, JobId, Late,
    LevelResult, LoadedPlugin, Meter as LevelMeter, Normalize, Pitches, PluginHost, RegionLevels,
    RenderOptions, Reply, SampleTarget, SliceAt, SlotState, SlotStatus, SourceAction,
    SystemPlugins, UnavailableAudio, has_regions,
};
pub use state::{Changed, InputMonitoring, Job, JobKind, Output, Preferences, Setup, TrackState};
pub use transport::{Audition, Transport};

// What the window needs from the crates below, so that it can name it.
pub use moss_effects::{
    Effect, Kind, Meters as EffectMeters, Parameter, Unit, compressor_curve, eq_response,
};
pub use moss_engine::{
    DeviceInfo, Meters, OfflineInput, OutputInfo, input_devices, output_devices,
};
pub use moss_host::{
    AudioConfig, Health, KeyPress, ParameterEdit, ParameterInfo, PluginError, PluginInfo, TimedEdit,
};
pub use moss_media::{Format, Peaks};
pub use moss_midi::{InputId, InputInfo, MidiEvent};
pub use moss_stretch::{HOP as PITCH_HOP, Transient};

/// The rate at which everything is played, rendered and bounced: that of the
/// project. The device may have another one.
pub const SAMPLE_RATE: f64 = moss_model::SAMPLE_RATE;

/// A change of more bytes than this cannot be shared.
pub const MAX_CHANGE: usize = moss_sync::MAX_CHANGE;

// So that unit tests can use the same fakes as the tests of the whole crate.
#[cfg(test)]
extern crate self as moss_session;
#[cfg(test)]
#[path = "../tests/support.rs"]
mod support;
