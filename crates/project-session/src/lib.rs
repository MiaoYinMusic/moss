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
//! Each of the three parts gets the [`Core`](state::Core), which has what they share.
//! `session/mod.rs` calls them in order and gives each what it needs from another.

mod automation;
mod device;
pub mod drums;
mod effects;
pub mod eq_bands;
pub use device::{FactoryDevice, GROUPS};
pub mod instrument_presets;
mod voice_chat;
pub mod wave_synth;
pub use effects::{
    midi_parameters, modulations, parameter as built_in_parameter,
    parameters as built_in_parameters, standing_at,
};
pub use moss_project_model::MidiEffect;
mod error;
#[path = "../../file_sync.rs"]
mod file_sync;
mod match_loudness;
pub use match_loudness::MatchLoudness;
mod midi_files;
pub use midi_files::{MidiImport, MidiPreview};
mod midi_pictures;
mod playback_plan;
mod plugin_favorites;
mod plugin_ownership;
mod profile;
mod recording;
mod session;
mod sharing;
mod sounds;
mod state;
mod take_audition;
mod templates;
mod transport;
mod tried_presets;
mod wording;

pub use automation::{AutomationMode, Movable, parameter_title, thin_automation};
pub use error::SessionError;
pub use moss_instruments::sampler;
pub use moss_instruments::{Instrument, PADS, offer_wave_synth};
pub use playback_plan::RegionSound;
pub use plugin_favorites::{FavoritesFile, PluginFavorites, PluginGroup, catalog_key};
pub use profile::{Profile, SavedServer};
pub use recording::{
    InterruptedRecording, Keyboards, LiveEvent, PreviousPass, RecordingPreview, TestedInput,
};
pub use session::{AgentEdit, SavedProject, Session, StackView, TrackSetup, TracksToAdd};
pub use sharing::{
    FollowState, Hand, MissingFiles, Others, PersonState, PreparedJoin, Sent, ShareTarget,
    SharedAs, SharedCopy, SharingState, SharingStatus,
};
pub use sounds::{
    Analysis, BounceRange, BounceResult, BounceSource, BuildWait, Destination, ExportOptions,
    FileFormat, FileImport, FileKind, FileLevels, FileOverview, FileRate, FileState,
    FilesPerBounce, FreezeState, GainMethod, GainProcess, GainTarget, InPlaceOptions, JobId,
    Joined, Late, LevelResult, Listening, LoadedPlugin, LoopWay, Meter as LevelMeter,
    NO_BOUNCE_IN_PLACE, NameTemplate, NamedRange, NamedRanges, Normalize, Pitches, PluginHost,
    RegionLevels, RenderOptions, Reply, SampleSearch, SampleTarget, SampleUse, SettingsWait,
    SliceAt, SliceBy, SlotState, SlotStatus, SourceAction, SystemPlugins, UnavailableAudio,
    has_regions, range_of_regions, recorded_tempos, slice_tempo,
};
pub use state::{
    Changed, FinishedRecording, InputMonitoring, Job, JobKind, KEYBOARD_TRANSPOSE, Notice, Offer,
    Output, Preferences, Setup, Silence, TrackState, transposed,
};
pub use take_audition::AuditionedTake;
pub use templates::{PreparedTemplate, SavingTemplate, Template, TemplateCopy};
pub use transport::{Audition, Transport};
pub use voice_chat::{CallState, CallStatus, Caller, MOST_VOLUME_DB};

// What the window needs from the crates below, so that it can name it.
pub use moss_audio_engine::{
    DeviceInfo, Meters, OfflineInput, OutputInfo, input_devices, output_devices,
};
pub use moss_effects::{
    Effect, EqBand, EqChannels, EqCurve, EqType, Kind, Loudness, Meters as EffectMeters, Parameter,
    Slice as EffectSlice, Unit, compressor_curve, side_filter_response,
};
pub use moss_media_files::{Channel, FileFacts, Format, Peaks, WRITES_M4A};
pub use moss_midi_input::{InputId, InputInfo, Message as MidiMessage, MidiEvent};
pub use moss_plugin_host::{
    AudioConfig, Health, KeyPress, ParameterEdit, ParameterInfo, PluginError, PluginInfo, TimedEdit,
};
pub use moss_time_stretch::{HOP as PITCH_HOP, Transient};

/// The rate at which everything is played, rendered and bounced: that of the
/// project. The device may have another one.
pub const SAMPLE_RATE: f64 = moss_project_model::SAMPLE_RATE;

/// A change of more bytes than this cannot be shared.
pub const MAX_CHANGE: usize = moss_sharing::MAX_CHANGE;

// So that unit tests can use the same fakes as the tests of the whole crate.
#[cfg(test)]
extern crate self as moss_project_session;
#[cfg(test)]
#[path = "../../test-support/links.rs"]
mod links;
#[cfg(test)]
#[path = "../tests/support.rs"]
mod support;
#[cfg(test)]
#[path = "../tests/support/server.rs"]
mod test_server;
