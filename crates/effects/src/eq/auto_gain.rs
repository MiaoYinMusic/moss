//! How much louder the curve makes a usual mix. It does not listen, so a band that follows the
//! sound does not count with its movement, and a render from the middle gets the same gain.

use super::band::Knobs;
use super::shapes::{EqChannels, EqType, power};
use std::f64::consts::TAU;

const PLACES: usize = 64;

/// Of the power of a usual mix.
const MID: f64 = 0.85;
const SIDE: f64 = 0.15;

/// With more, two moves for one effect bring back what somebody has cut off on purpose.
const MOST: f64 = 12.;

pub(super) struct AutoGain {
    /// Frequencies in equal steps of octaves, as pink noise has its power, and how much they
    /// count for the ear.
    places: [(f64, f64); PLACES],
    /// What each band lets through there.
    powers: [[f64; PLACES]; 8],
    channels: [EqChannels; 8],
}

/// The K weighting of ITU-R BS.1770: a shelf for the head and a cut for the bass.
fn weight(hz: f64) -> f64 {
    const SECTIONS: [([f64; 3], [f64; 3]); 2] = [
        (
            [1.53512485958697, -2.69169618940638, 1.19839281085285],
            [1., -1.69065929318241, 0.73248077421585],
        ),
        ([1., -2., 1.], [1., -1.99004745483398, 0.99007225036621]),
    ];
    let (sin, cos) = (TAU * hz / 48000.).sin_cos();
    let power = |[a, b, c]: [f64; 3]| {
        // As a polynomial in z, turned by one frame.
        (b + (a + c) * cos).powi(2) + ((a - c) * sin).powi(2)
    };
    let sections = SECTIONS.iter();
    sections
        .map(|(num, den)| power(*num) / power(*den))
        .product()
}

impl Default for AutoGain {
    fn default() -> Self {
        let place = |i: usize| {
            let hz = 20. * 1000_f64.powf((i as f64 + 0.5) / PLACES as f64);
            (hz, weight(hz))
        };
        Self {
            places: std::array::from_fn(place),
            powers: [[1.; PLACES]; 8],
            channels: [EqChannels::Stereo; 8],
        }
    }
}

impl AutoGain {
    pub fn set(&mut self, band: usize, knobs: &Knobs) {
        let powers = &mut self.powers[band];
        let Some(shape) = knobs.shape.filter(|_| !knobs.is_flat()) else {
            *powers = [1.; PLACES];
            return;
        };
        self.channels[band] = shape.channels;
        // A narrow one would fall between two places.
        let is_narrow = knobs.q > 2. && matches!(shape.kind, EqType::Bell | EqType::Notch);
        let (q, share) = if is_narrow {
            (2., 2. / knobs.q)
        } else {
            (knobs.q, 1.)
        };
        let power = power(shape, q, knobs.gain);
        for (to, (hz, _)) in powers.iter_mut().zip(self.places) {
            *to = 1. + (power(hz / knobs.hz) - 1.) * share;
        }
    }

    /// In dB.
    pub fn gain(&self) -> f64 {
        let (mut before, mut after) = (0., 0.);
        for (i, (_, weight)) in self.places.iter().enumerate() {
            let mut all = [1.; 5];
            for (powers, channels) in self.powers.iter().zip(self.channels) {
                all[channels as usize] *= powers[i];
            }
            let [stereo, left, right, mid, side] = all;
            before += weight;
            after += weight * stereo * (left + right) * 0.5 * (MID * mid + SIDE * side);
        }
        (-10. * (after / before).max(1e-9).log10()).clamp(-MOST, MOST)
    }
}
