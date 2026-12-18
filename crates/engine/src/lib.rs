//! Audio thread, transport, mixing and plugin processing.

mod automation;
mod bounce;
mod clips;
mod clock;
mod devices;
mod engine;
mod graph;
mod input;
mod latency;
mod live;
mod metronome;
mod mixer;
mod monitor;
mod output;
mod performance;
mod plan;
mod playhead;
mod processor;
mod realtime;
mod renderer;
mod resample;
mod routing;
mod test_synth;
mod track;
mod voice;

pub use bounce::{LONGEST_TAIL_SECONDS, Rendered, render_offline};
pub use clips::FRAME_EPSILON;
pub use clock::{host_time, host_time_from_nanos};
pub use devices::{DeviceInfo, EngineError, input_devices, output_devices};
pub use engine::{Engine, EngineOptions, Meters, OutputInfo};
pub use input::{AudioInput, InputInfo, OfflineInput, Segment, Take, TakeHandle, TakeStatus};
pub use latency::{has_input, input_delay, plays_on_speakers};
pub use live::LiveInput;
pub use plan::{
    Fade, MAX_SENDS, MAX_TRACKS, Plan, PlanAutomation, PlanClip, PlanControl, PlanNote,
    PlanParameter, PlanPrints, PlanSend, PlanTrack, RemoteFader, Tap, TrackKey,
};
pub use playhead::Heard;
pub use processor::{
    AudioProcessor, MAX_BLOCK, MAX_EVENTS, MAX_LATENCY, NoteEvent, NoteKind, Transport,
};
pub use realtime::{AudioThreadGuard, CheckedAllocator, allocation_violations};
pub use test_synth::TestSynth;
pub use track::MAX_SLOTS;
pub use voice::{VoiceIn, VoiceOut};
