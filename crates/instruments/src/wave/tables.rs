//! The wave tables: 64 frames, and each of them in ten levels with fewer and fewer
//! harmonics, so that high notes read one without wrong tones.

mod recipes;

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

/// The groups in this order, and where each begins.
pub const CATEGORIES: [(&str, usize); 5] = [
    ("Analog", 0),
    ("Digital", 9),
    ("Vocal", 22),
    ("Metal", 26),
    ("Texture", 32),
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
        let mut spectra: Vec<_> = (0..FRAMES).map(|i| spectrum(i as f64 / last)).collect();
        for spectrum in &mut spectra {
            let power: f64 = (spectrum[1..].iter())
                .map(|[cosine, sine]| (cosine * cosine + sine * sine) * 0.5)
                .sum();
            let gain = 0.5 / power.max(1e-12).sqrt();
            *spectrum = spectrum.map(|part| part.map(|x| x * gain));
        }
        let mut samples = Vec::with_capacity(START[LEVELS]);
        let mut steep = [[0.; FRAMES]; LEVELS];
        for level in 0..LEVELS {
            let n = size(level);
            for (pair, steep) in spectra.chunks(2).zip(steep[level].chunks_mut(2)) {
                // Two frames in one transform: the real part of the wave, and the imaginary one.
                let mut wave = vec![[0.; 2]; n];
                for k in 1..=harmonics(level) {
                    let ([a, b], [c, d]) = (pair[0][k], pair[1][k]);
                    wave[k] = [0.5 * (a + d), 0.5 * (c - b)];
                    wave[n - k] = [0.5 * (a - d), 0.5 * (c + b)];
                }
                transform(&mut wave, 1.);
                for (side, steep) in steep.iter_mut().enumerate() {
                    samples.extend((0..n + 3).map(|i| wave[(i + n - 1) % n][side] as f32));
                    let slopes = (0..n).map(|i| (wave[(i + 1) % n][side] - wave[i][side]).abs());
                    *steep = (slopes.fold(0., f64::max) * n as f64 / TAU) as f32;
                }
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
    let table = TABLES.get(number)?;
    Some(table.get_or_init(|| recipes::make(NAMES[number])))
}

/// One cycle for a small picture, in so many points, which have to be a power of two. It leaves
/// the table alone: one takes 2 MB, and a menu shows all of them.
pub fn sketch(number: usize, position: f64, points: usize) -> Vec<f32> {
    let spectrum = recipes::recipe(NAMES.get(number).unwrap_or(&NAMES[0]))(position);
    let mut wave = vec![[0.; 2]; points];
    for (k, [cosine, sine]) in spectrum.into_iter().enumerate().take(points / 2).skip(1) {
        wave[k] = [cosine, -sine];
    }
    transform(&mut wave, 1.);
    let loudest = wave
        .iter()
        .fold(1e-9, |most: f64, [x, _]| most.max(x.abs()));
    wave.iter().map(|[x, _]| (x / loudest) as f32).collect()
}

#[cfg(test)]
mod tests;
