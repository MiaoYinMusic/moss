//! Sounds for the tests of all parts.

use std::f32::consts::TAU;

use super::*;

/// Amplitude of the voice at its loudest.
const AMPLITUDE: f32 = 0.3;
pub const PITCH: f32 = 150.;

/// Tones like a vowel at 150 Hz, three syllables in a second. They change in
/// loudness by 14 dB.
pub fn voice(frames: usize) -> Vec<[f32; FRAME]> {
    frames_of(frames, |t| {
        let tones: f32 = [(1., 0.5), (2., 0.3), (4., 0.25), (5., 0.15), (11., 0.05)]
            .iter()
            .map(|(n, a)| a * (TAU * PITCH * n * t).sin())
            .sum();
        tones * AMPLITUDE * (0.6 - 0.4 * (TAU * 3. * t).cos())
    })
}

pub fn sine(frames: usize, hz: f32, amplitude: f32) -> Vec<[f32; FRAME]> {
    frames_of(frames, |t| amplitude * (TAU * (hz * t).fract()).sin())
}

fn frames_of(frames: usize, sound: impl Fn(f32) -> f32) -> Vec<[f32; FRAME]> {
    (0..frames)
        .map(|f| std::array::from_fn(|i| sound((f * FRAME + i) as f32 / RATE as f32)))
        .collect()
}

/// Random numbers that are the same in every run.
pub fn random(mut seed: u32) -> impl FnMut() -> u32 {
    move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    }
}

pub fn noise(frames: usize, amplitude: f32) -> Vec<[f32; FRAME]> {
    let mut next = random(7);
    (0..frames)
        .map(|_| std::array::from_fn(|_| next() as i32 as f32 / i32::MAX as f32 * amplitude))
        .collect()
}

#[cfg(target_os = "macos")]
pub fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32).sqrt()
}

/// The largest step from one sample to the next.
#[cfg(target_os = "macos")]
pub fn step(samples: &[f32]) -> f32 {
    samples
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0., f32::max)
}
