//! Drums in a song, told by an engine in blocks.

use moss_audio_engine::{
    AudioProcessor, AudioThreadGuard, NoteEvent,
    NoteKind::{self, *},
    Transport,
};
use moss_instruments::{Controls, Instrument, create};
use std::time::Instant;

pub const RATE: f64 = 48000.;
/// Songs count in these.
pub const BEAT: i64 = 15360;

pub struct Song {
    pub drums: Box<dyn AudioProcessor>,
    pub controls: Controls,
    pub rate: f64,
    pub block: usize,
    pub bpm: f64,
    /// Where each begins, in ticks.
    pub signatures: Vec<(i64, u8, u8)>,
    /// Where the song began, in ticks.
    pub start: i64,
    pub is_playing: bool,
    pub frame: usize,
}

impl Song {
    pub fn new(knobs: &[(u16, f64)]) -> Self {
        Self::at(RATE, knobs)
    }

    pub fn at(rate: f64, knobs: &[(u16, f64)]) -> Self {
        let (drums, controls) = create(Instrument::Drums, rate, knobs, vec![]);
        Self {
            drums,
            controls,
            rate,
            block: 512,
            bpm: 120.,
            signatures: vec![(0, 4, 4)],
            start: 0,
            is_playing: true,
            frame: 0,
        }
    }

    fn ticks_per_frame(&self) -> f64 {
        self.bpm / 60. * BEAT as f64 / self.rate
    }

    /// The frame, counted from the start of the song, in which the engine plays what is due at a
    /// tick. See `renderer/mod.rs` of the engine: at most one frame early.
    pub fn frame_of(&self, tick: i64) -> usize {
        let frames = (tick - self.start) as f64 / self.ticks_per_frame();
        (frames - 1. + 1e-6).ceil().max(0.) as usize
    }

    /// What the engine says of a block that begins at this frame.
    fn transport(&self, frame: usize) -> Transport {
        let position = self.start as f64 + frame as f64 * self.ticks_per_frame();
        let first = (position + self.ticks_per_frame() * (1. - 1e-6)) as i64;
        let is_past = |s: &&(i64, u8, u8)| s.0 <= first;
        let (from, count, unit) = *self.signatures.iter().rfind(is_past).unwrap();
        let length = i64::from(count) * 4 * BEAT / i64::from(unit);
        let start = from + (first - from) / length * length;
        let beats = |ticks: f64| ticks / BEAT as f64;
        Transport {
            playing: self.is_playing,
            bpm: self.bpm,
            position_beats: beats(position.max(start as f64)),
            time_signature: (count, unit),
            bar_start_beats: beats(start as f64),
            bar: (start / length) as i32,
            position_samples: (position / self.ticks_per_frame()).round() as i64,
            continuous_samples: frame as i64,
            loop_beats: None,
        }
    }

    /// The next frames. The events are in order, and their frames count from the start of the
    /// song.
    pub fn play(&mut self, frames: usize, events: &[(usize, u8, NoteKind)]) -> [Vec<f32>; 2] {
        let [mut left, mut right] = [vec![0.; frames], vec![0.; frames]];
        let mut at = 0;
        while at < frames {
            let length = self.block.min(frames - at);
            let begin = self.frame + at;
            let of_block = events.partition_point(|e| e.0 < begin)
                ..events.partition_point(|e| e.0 < begin + length);
            let events: Vec<_> = (events[of_block].iter())
                .map(|(frame, key, kind)| NoteEvent {
                    offset: (frame - begin) as u32,
                    key: *key,
                    kind: *kind,
                })
                .collect();
            let transport = self.transport(if self.is_playing { begin } else { 0 });
            let sides = (&mut left[at..at + length], &mut right[at..at + length]);
            let now = Instant::now();
            let _guard = AudioThreadGuard::enter();
            (self.drums).process(&transport, &events, now, sides.0, sides.1);
            at += length;
        }
        self.frame += frames;
        assert!(left.iter().chain(&right).all(|x| x.is_finite()));
        [left, right]
    }

    /// One hit at the frame where the song is, until it is over.
    pub fn hit_now(&mut self, key: u8) -> [Vec<f32>; 2] {
        let sound = self.play(96000, &[on(self.frame, key, 127)]);
        assert!(sound[0][95990..].iter().all(|x| *x == 0.));
        sound
    }

    /// One hit at the start of the song.
    pub fn hit(&mut self, key: u8, velocity: u8, seconds: f64) -> [Vec<f32>; 2] {
        let frames = (seconds * self.rate) as usize;
        self.play(frames, &[on(0, key, velocity)])
    }
}

pub fn on(frame: usize, key: u8, velocity: u8) -> (usize, u8, NoteKind) {
    let velocity = f32::from(velocity) / 127.;
    (frame, key, On { velocity })
}
pub fn turn(frame: usize, id: u16, value: f32) -> (usize, u8, NoteKind) {
    let id = id.into();
    (frame, 0, Parameter { id, value })
}

/// One hit with these knobs.
pub fn hit(knobs: &[(u16, f64)], key: u8, velocity: u8, seconds: f64) -> [Vec<f32>; 2] {
    Song::new(knobs).hit(key, velocity, seconds)
}
