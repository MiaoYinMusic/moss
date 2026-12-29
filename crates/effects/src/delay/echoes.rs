//! What the knobs mean: when each echo comes, on which side, how loud and how dark. The sound
//! and the picture in the window both ask here.

use super::{diffusion::blur, stage::Character};
use crate::parameter::beats;

/// One echo of a short sound in the middle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Echo {
    /// After the sound.
    pub ms: f64,
    /// 0 is left, 1 is right.
    pub side: usize,
    /// Against the sound itself.
    pub gain_db: f64,
    /// What is left of the sound lies between these, with about 3 dB less at each. They are 20
    /// and 20000 at most.
    pub low_hz: f64,
    pub high_hz: f64,
    /// Diffusion spreads it over so long a time: 0 for a clear one.
    pub blur_ms: f64,
}

/// The time of each side in milliseconds.
pub fn delay_times(value: &dyn Fn(u16) -> f64, bpm: f64) -> [f64; 2] {
    let is_synced = value(0) != 0.;
    let time = |note: u16, ms: u16| {
        if is_synced {
            beats(value(note) as usize) * 60_000. / bpm
        } else {
            value(ms)
        }
    };
    let left = time(1, 2);
    // Dual.
    let right = if value(16) != 0. { time(17, 18) } else { left };
    // Offset shortens one side, leaving the other exactly on the beat.
    let offset = value(5) * 0.01;
    [left * (1. - offset.max(0.)), right * (1. + offset.min(0.))]
}

/// All echoes down to −60 dB in the order in which they come, but at most 32 of each side.
pub fn delay_echoes(value: &dyn Fn(u16) -> f64, bpm: f64) -> Vec<Echo> {
    let times = delay_times(value, bpm);
    let is_ping_pong = value(4) != 0.;
    let character = Character::of(value(12));
    let mut echoes = Vec::new();
    for first in 0..if is_ping_pong { 1 } else { 2 } {
        let (mut ms, mut level) = (0., value(21) * value(11) * 0.0001);
        for number in 0..if is_ping_pong { 64 } else { 32 } {
            let side = if is_ping_pong { number % 2 } else { first };
            ms += times[side];
            if level <= 0.001 {
                break;
            }
            let rounds = number + 1;
            let [low_hz, high_hz] = corners(value(6), value(7), character, times, rounds);
            echoes.push(Echo {
                ms,
                side,
                gain_db: 20. * level.log10(),
                low_hz,
                high_hz,
                blur_ms: blur(value(15) * 0.01, times) * (rounds as f64).sqrt(),
            });
            level *= value(3) * 0.01;
        }
    }
    echoes.sort_by(|a, b| a.ms.total_cmp(&b.ms));
    echoes
}

/// Where a sound has lost 3 dB after so many rounds. The level of a cut at a frequency is
/// 1 / √(1 + x⁴), with x as the frequency by its corner.
fn corners(low: f64, high: f64, character: Character, times: [f64; 2], rounds: usize) -> [f64; 2] {
    // As a power, and after one of them.
    let half = 2_f64.powf(1. / rounds as f64);
    let low = if low > 20. {
        low * (half - 1.).powf(-0.25)
    } else {
        low
    };
    let falls = |hz: f64| {
        let cut = if high < 20000. {
            1. + (hz / high).powi(4)
        } else {
            1.
        };
        cut * character.darkens(hz, times)
    };
    let (mut below, mut above) = (100_f64, 20000.);
    if falls(above) > half {
        // To less than a thousandth.
        for _ in 0..14 {
            let middle = (below * above).sqrt();
            if falls(middle) > half {
                above = middle;
            } else {
                below = middle;
            }
        }
    }
    [low, above]
}
