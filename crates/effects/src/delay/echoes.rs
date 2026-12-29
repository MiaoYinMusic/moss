//! What the knobs mean: when each echo comes, on which side and how loud. The sound and the
//! picture in the window both ask here.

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
}

/// The time of each side in milliseconds.
pub fn delay_times(value: &dyn Fn(u16) -> f64, bpm: f64) -> [f64; 2] {
    times(value, bpm, 1000.)
}

/// In parts of a second.
pub(super) fn times(value: &dyn Fn(u16) -> f64, bpm: f64, parts: f64) -> [f64; 2] {
    let time = parts
        * if value(0) == 0. {
            value(2) * 0.001
        } else {
            beats(value(1) as usize) * 60. / bpm
        };
    // Offset shortens one side, leaving the other exactly on the beat.
    let offset = value(5) * 0.01;
    [time * (1. - offset.max(0.)), time * (1. + offset.min(0.))]
}

/// All echoes down to −60 dB in the order in which they come, but at most 32 of each side.
pub fn delay_echoes(value: &dyn Fn(u16) -> f64, bpm: f64) -> Vec<Echo> {
    let times = delay_times(value, bpm);
    let is_ping_pong = value(4) != 0.;
    let mut echoes = Vec::new();
    for first in 0..if is_ping_pong { 1 } else { 2 } {
        let (mut ms, mut level) = (0., value(11) * 0.01);
        for number in 0..if is_ping_pong { 64 } else { 32 } {
            let side = if is_ping_pong { number % 2 } else { first };
            ms += times[side];
            if level <= 0.001 {
                break;
            }
            echoes.push(Echo {
                ms,
                side,
                gain_db: 20. * level.log10(),
            });
            level *= value(3) * 0.01;
        }
    }
    echoes.sort_by(|a, b| a.ms.total_cmp(&b.ms));
    echoes
}
