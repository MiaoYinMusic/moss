//! Audio thread, transport, mixing and plugin processing.

mod engine;
mod latency;
mod metronome;
mod playhead;
mod processor;
mod realtime;
mod renderer;
mod schedule;
mod test_synth;

pub use engine::{Engine, EngineError, Meters, OutputInfo};
pub use processor::{AudioProcessor, MAX_BLOCK, MAX_EVENTS, NoteEvent, NoteKind, Transport};
pub use realtime::{AudioThreadGuard, CheckedAllocator, allocation_violations};
pub use renderer::Slot;
