//! A Reverb that nobody hears, for the tests and the pictures of its window.

use super::*;
use moss_audio_engine::{AudioProcessor, Transport};
use moss_effects::Controls;
use std::time::{Duration, Instant};

pub(super) const SONG: Song = Song {
    beat: 0.,
    bpm: 120.,
    rate: 48_000.,
    is_playing: false,
};

pub(super) const TRANSPORT: Transport = Transport {
    playing: false,
    bpm: SONG.bpm,
    position_beats: 0.,
    time_signature: (4, 4),
    bar_start_beats: 0.,
    bar: 0,
    position_samples: 0,
    continuous_samples: 0,
    loop_beats: None,
};

/// For one picture of thirty in a second.
pub(super) const FRAMES: usize = 1600;

/// A Reverb that plays for a window.
pub(super) struct Bench {
    device: Box<dyn AudioProcessor>,
    pub controls: Controls,
    pub values: BTreeMap<u16, f64>,
    /// Its own clock, so that it can be faster than a song.
    pub now: Instant,
}

impl Ask for Bench {
    fn pair(&self, left: &mut [f32], right: &mut [f32]) -> usize {
        self.controls.recent_pair(left, right)
    }
}

impl Bench {
    pub fn new(values: BTreeMap<u16, f64>) -> Self {
        let own: Vec<_> = values.iter().map(|(&id, &value)| (id, value)).collect();
        let (device, controls) = moss_effects::create(Effect::Reverb, SONG.rate, &own);
        Self {
            device,
            controls,
            values,
            now: Instant::now(),
        }
    }

    pub fn set(&mut self, id: u16, value: f64) {
        self.controls.set(id, value);
        self.values.insert(id, value);
    }

    /// Plays this on both sides for one picture and gives what comes out.
    pub fn play(&mut self, sound: impl Fn(usize) -> f32) -> [Vec<f32>; 2] {
        let sound: Vec<_> = (0..FRAMES).map(sound).collect();
        let [mut left, mut right] = [sound.clone(), sound];
        for (left, right) in left.chunks_mut(512).zip(right.chunks_mut(512)) {
            let now = Instant::now();
            self.device.process(&TRANSPORT, &[], now, left, right);
        }
        self.now += Duration::from_secs(1) / 30;
        [left, right]
    }

    pub fn news(&self) -> News<'_> {
        News {
            heard: &self.values,
            meters: self.controls.meters(),
            song: SONG,
            now: self.now,
            ask: self,
        }
    }
}

pub(super) fn silence(_: usize) -> f32 {
    0.
}

pub(super) fn noise(n: usize) -> f32 {
    let mut x = (n as u32).wrapping_mul(2_654_435_769) ^ 0x9e37_79b9;
    x = (x ^ (x >> 15)).wrapping_mul(0x85eb_ca6b);
    x = (x ^ (x >> 13)).wrapping_mul(0xc2b2_ae35);
    (x ^ (x >> 16)) as f32 / u32::MAX as f32 * 2. - 1.
}
