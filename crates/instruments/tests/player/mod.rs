//! What the tests of the Wave Synth share: a player in a song, on the audio thread.
#![allow(dead_code)]

use moss_audio_engine::{
    AudioProcessor, AudioThreadGuard, CheckedAllocator, NoteEvent,
    NoteKind::{self, *},
    Transport,
};
use moss_instruments::wave::{Part, Response, SOURCES, TARGETS, pair};
use moss_instruments::{Controls, Instrument, create};
use std::time::Instant;

#[global_allocator]
static ALLOCATOR: CheckedAllocator = CheckedAllocator;

pub const RATE: f64 = 48000.;
pub const BPM: f64 = 120.;
/// In frames.
pub const BEAT: usize = 24000;

pub fn event(frame: usize, key: u8, kind: NoteKind) -> NoteEvent {
    NoteEvent {
        offset: frame as u32,
        key,
        kind,
    }
}
pub fn on(frame: usize, key: u8) -> NoteEvent {
    event(frame, key, On { velocity: 1. })
}
pub fn off(frame: usize, key: u8) -> NoteEvent {
    event(frame, key, Off)
}
pub fn turn(frame: usize, id: u32, value: f32) -> NoteEvent {
    event(frame, 0, Parameter { id, value })
}
pub fn pedal(frame: usize, value: f32) -> NoteEvent {
    let controller = 64;
    event(frame, 0, Control { controller, value })
}

pub fn source(name: &str) -> usize {
    SOURCES.iter().position(|source| *source == name).unwrap()
}
pub fn id(from: &str, to: u16, part: Part) -> u16 {
    let target = TARGETS.iter().position(|target| *target == to).unwrap();
    pair(source(from), target, part)
}
/// How much of a knob's travel a source moves, in percent.
pub fn route(from: &str, to: u16, amount: f64) -> (u16, f64) {
    (id(from, to, Part::Amount), amount)
}
pub fn both(from: &str, to: u16, is_on: bool) -> (u16, f64) {
    (
        id(from, to, Part::BothDirections),
        f64::from(u8::from(is_on)),
    )
}
pub fn via(from: &str, to: u16, other: &str) -> (u16, f64) {
    (id(from, to, Part::Via), 1. + source(other) as f64)
}

/// The filter alone, for a note on C3.
pub fn filter_of(kind: usize, cutoff: f64, resonance: f64) -> Response {
    Response {
        kind,
        cutoff,
        resonance,
        key_track: 0.,
        mix: 100.,
        up: 0.,
    }
}

/// A Wave Synth in a song, on the audio thread.
pub struct Player {
    pub synth: Box<dyn AudioProcessor>,
    pub controls: Controls,
    pub rate: f64,
    pub block: usize,
    pub bpm: f64,
    pub playing: bool,
    /// Where the song began, in beats, and how far it is.
    pub start: f64,
    pub frame: usize,
}

impl Player {
    /// Osc A plays a sine if the knobs do not say where it stands, because a sine tells most
    /// about what happens to it.
    pub fn new(knobs: &[(u16, f64)]) -> Self {
        let mut knobs = knobs.to_vec();
        if knobs.iter().all(|(id, _)| *id != 4102) {
            knobs.push((4102, 0.));
        }
        Self::at(RATE, &knobs)
    }

    pub fn at(rate: f64, knobs: &[(u16, f64)]) -> Self {
        let (synth, controls) = create(Instrument::WaveSynth, rate, knobs, vec![]);
        Self {
            synth,
            controls,
            rate,
            block: 512,
            bpm: BPM,
            playing: true,
            start: 0.,
            frame: 0,
        }
    }

    /// The next frames on both sides. The events are in order and count from here.
    pub fn play(&mut self, frames: usize, events: &[NoteEvent]) -> [Vec<f32>; 2] {
        let [mut left, mut right] = [vec![0.; frames], vec![0.; frames]];
        let blocks = left
            .chunks_mut(self.block)
            .zip(right.chunks_mut(self.block));
        for (i, (left, right)) in blocks.enumerate() {
            let start = i * self.block;
            let of_block =
                |e: &&NoteEvent| (start..start + left.len()).contains(&(e.offset as usize));
            let mut events: Vec<_> = events.iter().filter(of_block).copied().collect();
            for event in &mut events {
                event.offset -= start as u32;
            }
            let frame = self.frame + if self.playing { start } else { 0 };
            let frames_per_beat = 60. * self.rate / self.bpm;
            let position_beats = self.start + frame as f64 / frames_per_beat;
            let transport = Transport {
                playing: self.playing,
                bpm: self.bpm,
                position_beats,
                time_signature: (4, 4),
                bar_start_beats: 0.,
                bar: 0,
                // As the engine rounds it.
                position_samples: (position_beats * frames_per_beat).round() as i64,
                continuous_samples: 0,
                loop_beats: None,
            };
            let now = Instant::now();
            let _guard = AudioThreadGuard::enter();
            self.synth.process(&transport, &events, now, left, right);
        }
        self.frame += if self.playing { frames } else { 0 };
        assert!(left.iter().chain(&right).all(|x| x.abs() < 10.));
        [left, right]
    }

    pub fn left(&mut self, frames: usize, events: &[NoteEvent]) -> Vec<f32> {
        let [left, _] = self.play(frames, events);
        left
    }
}

pub fn rms(samples: &[f32]) -> f64 {
    let power: f64 = samples.iter().map(|x| f64::from(*x).powi(2)).sum();
    (power / samples.len() as f64).sqrt()
}

/// Of each bit of a sound.
pub fn hash(sound: &[Vec<f32>; 2]) -> u64 {
    let samples = sound.iter().flatten();
    let bytes = samples.flat_map(|x| x.to_bits().to_le_bytes());
    bytes.fold(0xcbf29ce484222325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    })
}
