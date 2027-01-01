//! Audio thread, transport, mixing and plugin processing.

mod bounce;
mod devices;
mod engine;
mod processor;
mod renderer;
mod test_synth;
mod voice_chat;

pub use bounce::{Rendered, SILENCE, Tail, offline_frames, render_offline, render_offline_with};
pub use devices::host_clock::{host_time, host_time_from_nanos, now_nanos};
pub use devices::input::{
    AudioInput, InputInfo, OfflineInput, Segment, Take, TakeHandle, TakeStatus, open_only_inputs,
};
pub use devices::latency::{has_input, input_delay, plays_on_speakers};
#[cfg(all(target_os = "linux", feature = "test-host"))]
#[doc(hidden)]
pub use devices::test_host;
pub use devices::{DeviceInfo, EngineError, input_devices, output_devices};
pub use engine::playback_plan::{
    Fade, MAX_SENDS, MAX_TRACKS, Plan, PlanAutomation, PlanClip, PlanControl, PlanNote,
    PlanParameter, PlanPrints, PlanSend, PlanTake, PlanTrack, RemoteFader, Tap, TrackKey,
};
pub use engine::playhead::Heard;
pub use engine::realtime::{AudioThreadGuard, CheckedAllocator, allocation_violations};
pub use engine::{Engine, EngineOptions, Meters, OutputInfo};
pub use processor::{
    AudioProcessor, MAX_BLOCK, MAX_EVENTS, MAX_LATENCY, NoteEvent, NoteKind, Transport, is_usable,
};
pub use renderer::clips::FRAME_EPSILON;
pub use renderer::live_input::LiveInput;
pub use renderer::track::MAX_SLOTS;
pub use test_synth::TestSynth;
pub use voice_chat::{VoiceIn, VoiceOut};
