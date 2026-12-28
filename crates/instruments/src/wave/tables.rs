//! The wave tables: 64 frames, and each of them in ten levels with fewer and fewer
//! harmonics, so that high notes read one without wrong tones.

use moss_sound_kit::sine;
use std::sync::OnceLock;

/// Songs hold the places in this list, so it only grows at its end.
#[rustfmt::skip]
pub const NAMES: [&str; 40] = [
    // Analog
    "Basic Shapes", "Pulse Width", "Soft Saw", "Hollow", "Octave Saw", "Fifth Saw",
    "Round Pulse", "Double Pulse", "Warm Clip",
    // Digital
    "Sync Saw", "Sync Square", "Sync Sine", "Sync Pulse", "FM 1:1", "FM 1:2", "FM 1:3",
    "FM 1:4", "FM 2:1", "FM Feedback", "Phase Saw", "Phase Pulse", "Phase Peak",
    // Vocal
    "Vowels", "Choir", "Low Voice", "Mouth",
    // Metal
    "Glass", "Bell Groups", "Bars", "Comb Rise", "Stretched", "Gong",
    // Texture
    "Bow", "Growl", "Drawbars", "Odd and Even", "Moving Harmonic", "Tilt", "Folded Sine",
    "Grain",
];

pub const FRAMES: usize = 64;
pub const LEVELS: usize = 10;

/// From 512 in level 0 down to one.
pub const fn harmonics(level: usize) -> usize {
    512 >> level
}

/// Samples in a cycle: eight for the highest harmonic, but never under 256.
pub const fn size(level: usize) -> usize {
    let size = 8 * harmonics(level);
    if size < 256 { 256 } else { size }
}

pub struct Table {
    /// Level by level, and in each of them frame by frame.
    samples: Box<[f32]>,
    steep: [[f32; FRAMES]; LEVELS],
}

impl Table {
    /// One cycle with the sample before it and two behind it, so sample `i` is at `i + 1` and
    /// a cubic never has to go around: `size(level) + 3` samples.
    #[inline(always)]
    pub fn cycle(&self, level: usize, frame: usize) -> &[f32] {
        let length = size(level) + 3;
        &self.samples[START[level] + frame * length..][..length]
    }

    /// The steepest place of a frame against that of a sine with the peak 1.
    pub fn steep(&self, level: usize, frame: usize) -> f32 {
        self.steep[level][frame]
    }
}

const START: [usize; LEVELS + 1] = {
    let mut start = [0; LEVELS + 1];
    let mut level = 0;
    while level < LEVELS {
        start[level + 1] = start[level] + (size(level) + 3) * FRAMES;
        level += 1;
    }
    start
};

static TABLES: [OnceLock<Table>; NAMES.len()] = [const { OnceLock::new() }; NAMES.len()];

/// For the audio thread. `None` until somebody has built it, and for a table that only a
/// newer Moss has.
pub fn ready(number: usize) -> Option<&'static Table> {
    TABLES.get(number)?.get()
}

/// Takes some milliseconds the first time, so never on the audio thread. A table stays until
/// Moss quits. `None` for one that only a newer Moss has.
pub fn build(number: usize) -> Option<&'static Table> {
    Some(TABLES.get(number)?.get_or_init(|| make(number)))
}

// Step 3 makes the forty. Until then each frame of each table is a sine.
fn make(_number: usize) -> Table {
    let mut samples = Vec::with_capacity(START[LEVELS]);
    for level in 0..LEVELS {
        let n = size(level) as i32;
        let cycle = (-1..n + 2).map(|i| sine(f64::from(i) / f64::from(n)) as f32);
        let cycle: Vec<_> = cycle.collect();
        (0..FRAMES).for_each(|_| samples.extend(&cycle));
    }
    Table {
        samples: samples.into(),
        steep: [[1.; FRAMES]; LEVELS],
    }
}

#[cfg(test)]
mod tests;
