//! What moves a voice beside its key: LFOs, an envelope, chance and the hands of the player.

use super::parameters::{FIRST_AMOUNT, Knobs, amounts};
use crate::wave::voice::draw;

/// The sources, in the order of their amounts.
pub const LFO_1: usize = 0;
pub const RANDOM: usize = 2;
pub const MOD_ENV: usize = 3;
pub const VELOCITY: usize = 4;
pub const KEY: usize = 5;
pub const WHEEL: usize = 6;
pub const PRESSURE: usize = 7;
const SOURCES: usize = 8;

/// The targets. Pitch and Cutoff are in semitones, Level in decibels, Pan and Start in percent.
pub const PITCH: usize = 0;
pub const CUTOFF: usize = 1;
const LEVEL: usize = 2;
pub const PAN: usize = 3;
pub const START: usize = 4;

/// The extrema of a source in the units used to move its targets.
pub fn source_range(source: usize) -> (f64, f64) {
    match source {
        0..=RANDOM => (-1., 1.),
        VELOCITY => (-1., 0.),
        KEY => (-1., 67. / 60.),
        _ => (0., 1.),
    }
}

/// How far each source moves each target.
#[derive(Default)]
pub struct Amounts {
    of: [[f64; SOURCES]; 5],
    /// Whether any of them is not 0, and which LFOs it needs.
    pub is_any: bool,
    pub uses: [bool; 2],
}

impl Amounts {
    /// In each step, because they come smoothly.
    pub fn follow(&mut self, knobs: &Knobs) {
        (self.is_any, self.uses) = (false, [false; 2]);
        for (id, amount) in amounts(knobs) {
            let number = usize::from(id - FIRST_AMOUNT);
            let source = number / 10;
            self.of[number % 10][source] = amount;
            if amount != 0. {
                self.is_any = true;
                if let Some(uses) = self.uses.get_mut(source) {
                    *uses = true;
                }
            }
        }
    }
}

/// What the sources say to a voice.
pub struct Sources {
    /// From -1 to 1, but Mod Env, Wheel and Pressure from 0, and Velocity up to 0. Random has
    /// another one for each target.
    pub values: [f64; SOURCES],
    /// How much of each LFO has come already.
    pub fades: [f64; 2],
    /// Of the note.
    pub seed: u32,
}

impl Sources {
    fn all(&self, target: usize, amounts: &Amounts) -> impl Iterator<Item = (usize, f64, f64)> {
        let of = amounts.of[target];
        (0..SOURCES).filter(move |i| of[*i] != 0.).map(move |i| {
            let value = match i {
                RANDOM => 2. * draw(self.seed, target as u32) - 1.,
                _ => self.values[i],
            };
            (i, value, of[i] * self.fades.get(i).unwrap_or(&1.))
        })
    }

    /// In the unit of the target.
    pub fn sum(&self, target: usize, amounts: &Amounts) -> f64 {
        let all = self.all(target, amounts);
        all.map(|(_, value, amount)| value * amount).sum()
    }

    /// In decibels.
    pub fn level(&self, amounts: &Amounts) -> f64 {
        let all = self.all(LEVEL, amounts);
        all.map(|(source, value, amount)| level_from(source, value, amount))
            .sum()
    }
}

/// How many decibels a source brings to the level at this value. It only takes away, so nothing
/// gets louder than the knob says: at its top a positive amount leaves the sound alone, and at its
/// bottom a negative one.
pub fn level_from(source: usize, value: f64, amount: f64) -> f64 {
    let up = match source {
        0..=RANDOM => 0.5 + 0.5 * value,
        VELOCITY => 1. + value,
        // The lowest key is 0, and the highest is 1.
        KEY => (value * 60. + 60.) / 127.,
        _ => value,
    };
    if amount > 0. {
        -amount * (1. - up)
    } else {
        amount * up
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_to_level_only_takes_away() {
        for source in 0..SOURCES {
            for amount in [-24., 24.] {
                let mut amounts = Amounts::default();
                amounts.of[LEVEL][source] = amount;
                let level = |value, seed| {
                    let sources = Sources {
                        values: [value; SOURCES],
                        fades: [1.; 2],
                        seed,
                    };
                    sources.level(&amounts)
                };
                let (low, high) = source_range(source);
                if source == RANDOM {
                    let all = (0..1000).map(|seed| level(0., seed));
                    assert!(all.into_iter().all(|x| (-24. ..=0.).contains(&x)));
                    continue;
                }
                let ends = [level(low, 0), level(high, 0)];
                let wanted = if amount > 0. { [-24., 0.] } else { [0., -24.] };
                for (end, wanted) in ends.into_iter().zip(wanted) {
                    assert!((end - wanted).abs() < 1e-9, "{source}, {amount}: {ends:?}");
                }
            }
        }
    }
}
