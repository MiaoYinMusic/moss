//! The wave tables: 64 frames, and each of them in ten levels with fewer and fewer
//! harmonics, so that high notes read one without wrong tones.

use super::transform::transform;
use std::{f64::consts::TAU, sync::OnceLock};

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

/// The cosine and the sine part of each harmonic. The place 0 is not used.
pub type Spectrum = [[f64; 2]; harmonics(0) + 1];

pub struct Table {
    /// Level by level, and in each of them frame by frame.
    samples: Box<[f32]>,
    steep: [[f32; FRAMES]; LEVELS],
}

impl Table {
    /// All frames from their harmonics, equally loud. `spectrum` gets 0 for the first frame and
    /// 1 for the last.
    pub fn new(spectrum: impl Fn(f64) -> Spectrum) -> Self {
        let last = (FRAMES - 1) as f64;
        let spectra: Vec<_> = (0..FRAMES).map(|i| spectrum(i as f64 / last)).collect();
        let mut samples = Vec::with_capacity(START[LEVELS]);
        let mut steep = [[0.; FRAMES]; LEVELS];
        for level in 0..LEVELS {
            let n = size(level);
            for (spectrum, steep) in spectra.iter().zip(&mut steep[level]) {
                let power: f64 = (spectrum[1..].iter())
                    .map(|[cosine, sine]| (cosine * cosine + sine * sine) * 0.5)
                    .sum();
                let gain = 0.5 / power.max(1e-12).sqrt();
                let mut wave = vec![[0.; 2]; n];
                for k in 1..=harmonics(level) {
                    let [cosine, sine] = spectrum[k];
                    wave[k] = [cosine * gain, -sine * gain];
                }
                transform(&mut wave, 1.);
                samples.extend((0..n + 3).map(|i| wave[(i + n - 1) % n][0] as f32));
                let slopes = (0..n).map(|i| (wave[(i + 1) % n][0] - wave[i][0]).abs());
                *steep = (slopes.fold(0., f64::max) * n as f64 / TAU) as f32;
            }
        }
        Self {
            samples: samples.into(),
            steep,
        }
    }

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
    Table::new(|_| {
        let mut spectrum = [[0.; 2]; harmonics(0) + 1];
        spectrum[1] = [0., 1.];
        spectrum
    })
}

#[cfg(test)]
mod tests;
