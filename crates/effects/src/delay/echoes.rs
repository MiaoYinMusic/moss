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

/// The echoes heard on each side, down to −60 dB and in time order, at most 64 in all.
pub fn delay_echoes(value: &dyn Fn(u16) -> f64, bpm: f64) -> Vec<Echo> {
    let times = delay_times(value, bpm);
    let is_ping_pong = value(4) != 0.;
    let character = Character::of(value(12));
    let width = value(20) * 0.01;
    let first_level = value(21) * value(11) * 0.0001;
    if first_level <= 0.001 {
        return Vec::new();
    }
    let rounds = if is_ping_pong || width != 1. { 64 } else { 32 };
    let feedback = value(3) * 0.01;
    let mut taps = Vec::new();
    for first in 0..if is_ping_pong { 1 } else { 2 } {
        let (mut ms, mut level) = (0_f64, first_level);
        for number in 0..rounds {
            let side = if is_ping_pong { number % 2 } else { first };
            ms += times[side];
            // A quiet tap can still add to the other side when both arrive together.
            if level <= 0.001 && (width == 1. || is_ping_pong) {
                break;
            }
            taps.push((ms, side, level, number + 1));
            level *= feedback;
        }
    }
    taps.sort_by(|a, b| a.0.total_cmp(&b.0));
    let echo = |ms, side, level: f64, rounds| {
        let [low_hz, high_hz] = corners(value(6), value(7), character, times, rounds);
        Echo {
            ms,
            side,
            gain_db: 20. * level.log10(),
            low_hz,
            high_hz,
            blur_ms: blur(value(15) * 0.01, times) * (rounds as f64).sqrt(),
        }
    };
    if width == 1. {
        return taps
            .into_iter()
            .map(|(ms, side, level, rounds)| echo(ms, side, level, rounds))
            .collect();
    }

    let across = 0.5 * (1. - width);
    let mut echoes = Vec::new();
    // Repeated additions can put the same time a little apart.
    for together in taps.chunk_by(|a, b| (a.0 - b.0).abs() < 1e-9) {
        for side in 0..2 {
            let (mut level, mut strongest, mut rounds) = (0., 0., 0);
            for &(_, from, gain, number) in together {
                let gain = gain * if from == side { 1. - across } else { across };
                level += gain;
                // The louder tap gives a merged echo its tone and blur.
                if gain > strongest {
                    (strongest, rounds) = (gain, number);
                }
            }
            if level > 0.001 {
                echoes.push(echo(together[0].0, side, level, rounds));
                if echoes.len() == 64 {
                    return echoes;
                }
            }
        }
    }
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
