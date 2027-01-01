//! The contract between the engine and whatever hosts a plugin.

use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};

/// Longest block ever passed to [`AudioProcessor::process`], in frames.
pub const MAX_BLOCK: usize = 512;

/// Most events ever passed with one block.
pub const MAX_EVENTS: usize = 768;

/// The longest latency of all processors of a track together, in samples, that
/// the engine can make up for.
pub const MAX_LATENCY: usize = (1 << 16) - MAX_BLOCK;

/// Whether the engine plays this sample of a processor. In place of any other there is
/// silence. Even a finite one can overflow in a feedback loop. Leaves 120 dB of headroom
/// for effects that expect a hot input.
pub fn is_usable(sample: f32) -> bool {
    sample.abs() <= 1_000_000.0
}

/// A plugin, seen from the audio thread.
///
/// The engine upholds this lifecycle, which plugin formats depend on:
///
/// 1. The processor is created and activated on the main thread.
/// 2. It is sent to the audio thread, which is then the only caller of the
///    methods below. For a file, threads take turns, one at a time.
/// 3. When replaced, it is sent back and dropped on the main thread. It is
///    never dropped on the audio thread, so `Drop` may deactivate and free.
///
/// A processor that works in this process needs only [`process`](Self::process).
/// One that has the work done elsewhere also implements [`begin`](Self::begin)
/// and [`finish`](Self::finish), so that the processors of all tracks work at
/// the same time.
pub trait AudioProcessor: Send {
    /// Before lending the processor to the audio thread, give it the counter of
    /// the track that will play it. Only processors with a deadline count here.
    fn count_late_blocks_in(&mut self, _counter: Arc<AtomicU64>) {}

    /// How long it has to run before an offline render, hearing nothing, and no
    /// faster than it would play. Plugins get ready on threads and with timers of
    /// their own, which a render would be far ahead of. The transport moves
    /// meanwhile, and then jumps back to the start.
    fn lead_in(&self) -> Duration {
        Duration::ZERO
    }

    /// During a bounce, keep rendering through a silent gap before an echo.
    /// The overall tail limit still applies.
    fn has_pending_echo(&self) -> bool {
        false
    }

    /// Called on the audio thread before a callback is split into blocks.
    fn begin_callback(&mut self, _frames: usize) {}

    /// Called on the audio thread before the next block after a stop, jump or loop.
    /// Notes that are held end. An echo or the tail of a reverb rings on.
    fn reset(&mut self) {}

    /// Called on the audio thread when no more blocks follow for a while, because
    /// it was switched off. What would still ring is out of date by then.
    fn silence(&mut self) {
        self.reset();
    }

    /// Before begin or process: by how many frames the sound of the next block is later than the
    /// position in the transport, because of the latency of what is in front of it. Whatever
    /// happens at fixed places of the song needs this, so that a file in place of the effects
    /// before it changes nothing.
    fn sound_is_late(&mut self, _frames: usize) {}

    /// Stereo detector input for the next block only, before begin or process.
    /// No call means the auxiliary input is disconnected.
    fn side_chain(&mut self, _left: &[f32], _right: &[f32]) {}

    /// Read an additional stereo pair of the last completed block. Pair zero
    /// is the ordinary return value of process. Destinations start silent.
    fn output_pair(&self, _pair: u8, _left: &mut [f32], _right: &mut [f32]) {}

    /// Processes one block in place.
    ///
    /// `left` and `right` have equal lengths, at most [`MAX_BLOCK`] and never
    /// zero. They hold the track's signal so far: an effect transforms it, an
    /// instrument overwrites it. `notes` is sorted by offset. An effect finds only its
    /// parameters there, unless it [`takes_notes`](Self::takes_notes).
    ///
    /// Runs on the audio thread: no allocation, locks or logging. A processor
    /// that has to wait for something must give up at `deadline`, or audio drops
    /// out for the whole project.
    fn process(
        &mut self,
        transport: &Transport,
        notes: &[NoteEvent],
        deadline: Instant,
        left: &mut [f32],
        right: &mut [f32],
    );

    /// Hands over a block without waiting for the result. The arguments are
    /// those of [`process`](Self::process).
    ///
    /// Returns whether it did so. Then [`finish`](Self::finish) follows, and
    /// before that nothing else. With `false`, the engine calls `process`
    /// instead. A processor that cannot take the block now, because it is busy or
    /// has crashed, also returns `true`, and silence from `finish`.
    fn begin(
        &mut self,
        _transport: &Transport,
        _notes: &[NoteEvent],
        _deadline: Instant,
        _left: &[f32],
        _right: &[f32],
    ) -> bool {
        false
    }

    /// Fetches the result of the block from [`begin`](Self::begin), and waits for
    /// it until `until` at most, which may have passed already.
    ///
    /// Returns `false` if it is not ready. The engine then looks after other
    /// tracks and asks again. From the deadline on, it has to return `true` and
    /// silence, and the next `begin` may come while the old block is still being
    /// worked on.
    fn finish(&mut self, _until: Instant, _left: &mut [f32], _right: &mut [f32]) -> bool {
        true
    }

    /// Whether it hears the notes of the track as an effect. An instrument always
    /// does. Asked before every block.
    fn takes_notes(&self) -> bool {
        false
    }

    /// Whether it has a note output. The effects behind it then hear what it sends in
    /// place of the notes before it. Many plugins have an output that they never use, so
    /// this begins with its first note after a start or a jump, unless it
    /// [`only_makes_notes`](Self::only_makes_notes).
    fn sends_notes(&self) -> bool {
        false
    }

    /// Whether it has a note output and no sound of its own. Then it is there for its
    /// notes, also as long as it sends none.
    fn only_makes_notes(&self) -> bool {
        false
    }

    /// The notes and controllers that it sent in the last block, sorted by offset, at
    /// most [`MAX_EVENTS`]. The offset is a frame of its sound, so of what went in
    /// [`latency`](Self::latency) frames before.
    ///
    /// Every key that it presses is released later, even if the plugin crashes.
    fn sent_notes(&self) -> &[NoteEvent] {
        &[]
    }

    /// How many samples later than its input the output is. Asked before every
    /// callback, so it may change. At most [`MAX_LATENCY`] is made up for.
    fn latency(&self) -> u32 {
        0
    }
}

/// Transport state at the first frame of a block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transport {
    pub playing: bool,
    pub bpm: f64,
    /// Quarter notes since the start of the project.
    pub position_beats: f64,
    /// As in 7/8: the beats in a bar, and the note value of a beat.
    pub time_signature: (u8, u8),
    /// Where the current bar starts, in quarter notes.
    pub bar_start_beats: f64,
    /// The number of that bar, from 0.
    pub bar: i32,
    /// Project position in samples at the current tempo.
    pub position_samples: i64,
    /// Samples rendered since the stream started. Never jumps or stops.
    pub continuous_samples: i64,
    /// Loop start and end in quarter notes, if looping.
    pub loop_beats: Option<(f64, f64)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoteEvent {
    /// Frame within the block.
    pub offset: u32,
    /// Zero for controllers, pitch bend and channel pressure.
    pub key: u8,
    pub kind: NoteKind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoteKind {
    /// Velocity in `0.0..=1.0`.
    On {
        velocity: f32,
    },
    Off,
    /// MIDI CC 0 through 127, with a value in `0.0..=1.0`.
    Control {
        controller: u8,
        value: f32,
    },
    /// In `-1.0..=1.0`, centred at zero.
    PitchBend(f32),
    /// Channel pressure in `0.0..=1.0`.
    Pressure(f32),
    /// A parameter of the plugin itself, from 0 to 1. Between two of these in one
    /// block, the plugin may go from one value to the next in a straight line.
    Parameter {
        id: u32,
        value: f32,
    },
}
