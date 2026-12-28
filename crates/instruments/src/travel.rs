//! The travel of a knob, both ways, with the same numbers on each computer. That of the kit
//! uses the logarithm and the power of the system, which differ in their last digits.

use moss_sound_kit::{Kind, Parameter, log2, octaves};

#[derive(Clone, Copy)]
pub struct Travel {
    min: f64,
    max: f64,
    /// How many octaves a curved range has, and what they add up to. 0 for a straight one.
    octaves: f64,
    whole: f64,
}

impl Travel {
    /// Of a knob that has a range.
    pub fn new(p: &Parameter) -> Self {
        let Kind::Range { min, mid, max, .. } = p.kind else {
            return Self {
                min: 0.,
                max: 1.,
                octaves: 0.,
                whole: 0.,
            };
        };
        let curved = if mid == (min + max) * 0.5 {
            0.
        } else {
            2. * log2((max - mid) / (mid - min))
        };
        Self {
            min,
            max,
            octaves: curved,
            whole: octaves(curved) - 1.,
        }
    }

    /// The value at a place from 0 to 1.
    pub fn value(self, place: f64) -> f64 {
        let Self { min, max, .. } = self;
        let value = if self.octaves == 0. {
            min + (max - min) * place
        } else {
            min + (max - min) * (octaves(place * self.octaves) - 1.) / self.whole
        };
        value.clamp(min, max)
    }

    /// Where the knob stands with this value.
    pub fn place(self, value: f64) -> f64 {
        let part = (value - self.min) / (self.max - self.min);
        let place = if self.octaves == 0. {
            part
        } else {
            log2(1. + part * self.whole) / self.octaves
        };
        place.clamp(0., 1.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Instrument, plain};

    #[test]
    fn a_curve_and_a_knob_agree() {
        for instrument in Instrument::ALL {
            for p in instrument.parameters() {
                for i in 0..=100_u8 {
                    let place = f32::from(i) / 100.;
                    let wanted = p.from_unit(place.into());
                    let there = plain(p, place);
                    // In the travel, because that is what one sees and hears of it.
                    let off = p.to_unit(there) - p.to_unit(wanted);
                    assert!(off.abs() < 1e-8, "{} {}: {there} {wanted}", p.group, p.name);
                    if matches!(p.kind, Kind::Range { .. }) {
                        let back = Travel::new(p).place(there);
                        assert!((back - f64::from(place)).abs() < 1e-8, "{}", p.name);
                    }
                }
            }
        }
    }
}
