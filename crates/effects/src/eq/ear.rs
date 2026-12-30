//! What a band hears of the sound, as a level that is known at once and does not ripple.

use super::section::{Filter, Row, poly};
use super::shapes::{EqChannels, EqType};
use crate::{Frame, flush};
use std::f64::consts::{FRAC_1_SQRT_2, PI};

/// Two chains of all-passes, 90° apart within 2° up to 2 kHz. The sum of the squares of both is
/// the square of the amplitude, without waiting for a period. Above, they come nearer: 58° at
/// 7 kHz cost 0.3 dB of ripple.
pub(super) struct Quadrature {
    factors: [Frame; 4],
    /// The last input and output of each all-pass, of both chains and both channels.
    inputs: [[Frame; 2]; 4],
    outputs: [[Frame; 2]; 4],
}

const POLES: [Frame; 4] = [
    [7.296, 26.292],
    [61.557, 135.465],
    [295.279, 649.809],
    [1521.349, 5482.46],
];

impl Quadrature {
    pub fn new(rate: f64) -> Self {
        let factor = |hz: f64| {
            // Above half the sample rate, an all-pass would grow for ever.
            let hz = hz.min(rate * 0.49);
            let g = (PI * hz / rate).tan();
            (g - 1.) / (g + 1.)
        };
        Self {
            factors: POLES.map(|pair| pair.map(factor)),
            inputs: Default::default(),
            outputs: Default::default(),
        }
    }

    #[inline(always)]
    pub fn tick(&mut self, x: Frame) -> [Frame; 2] {
        let mut chains = [x, x];
        for i in 0..4 {
            for (k, x) in chains.iter_mut().enumerate() {
                let c = self.factors[i][k];
                let (input, output) = (&mut self.inputs[i][k], &mut self.outputs[i][k]);
                let y = [
                    c * (x[0] - output[0]) + input[0],
                    c * (x[1] - output[1]) + input[1],
                ];
                *input = std::mem::replace(x, y);
                *output = y;
            }
        }
        chains
    }

    /// Without this, an all-pass of 7 Hz stays among subnormal numbers for ever.
    pub fn flush(&mut self) {
        for state in self.inputs.iter_mut().chain(&mut self.outputs).flatten() {
            *state = state.map(flush);
        }
    }
    pub fn is_silent(&self) -> bool {
        let mut states = self.inputs.iter().chain(&self.outputs).flatten();
        states.all(|state| *state == [0.; 2])
    }
    pub fn clear(&mut self) {
        self.inputs = Default::default();
        self.outputs = Default::default();
    }
}

/// What a band works on, as the filters of its ear hear it. A mono sound is as loud for Mid as
/// for Stereo.
#[inline(always)]
pub(super) fn channels_of(channels: EqChannels, [l, r]: Frame) -> Frame {
    match channels {
        EqChannels::Stereo => [l, r],
        EqChannels::Left => [l, 0.],
        EqChannels::Right => [r, 0.],
        EqChannels::Mid => [(l + r) * 0.5, 0.],
        EqChannels::Side => [(l - r) * 0.5, 0.],
    }
}

/// The part of the sound that a band works on. Two band-passes in a row are as wide as one
/// with the Q of the bell, but let half as much through from elsewhere. A cut lets one hear
/// what it takes away. `w` in radians for each frame.
pub(super) fn part_of(kind: EqType, w: f64, q: f64) -> impl Iterator<Item = Filter> {
    let g = (w.min(PI * 0.98) * 0.5).tan();
    let (num, b, count) = match kind {
        EqType::Bell | EqType::Notch | EqType::Tilt => {
            let b = g / (q * 0.644);
            (poly(0., b, 0.), b, 2)
        }
        EqType::LowShelf | EqType::LowCut => (poly(g * g, 0., 0.), g / FRAC_1_SQRT_2, 1),
        EqType::HighShelf | EqType::HighCut => (poly(0., 0., 1.), g / FRAC_1_SQRT_2, 1),
    };
    let den = poly(g * g, b, 1.);
    std::iter::repeat_n(Filter { num, den }, count)
}

#[derive(Default)]
pub(super) struct Ear {
    channels: Option<EqChannels>,
    /// For both chains.
    rows: [Row<2>; 2],
    /// Since the last step, of the louder channel.
    energy: f64,
    /// Radians for each frame, and Q.
    tuned: (f64, f64),
}

impl Ear {
    pub fn is_open(&self) -> bool {
        self.channels.is_some()
    }
    /// It begins without a memory of what it has heard before.
    pub fn open(&mut self, channels: EqChannels) {
        *self = Self {
            channels: Some(channels),
            ..Self::default()
        };
    }
    pub fn close(&mut self) {
        self.channels = None;
    }
    pub fn tune(&mut self, kind: EqType, w: f64, q: f64) {
        if self.tuned != (w, q) {
            self.tuned = (w, q);
            for row in &mut self.rows {
                row.glide(0, part_of(kind, w, q));
            }
        }
    }

    #[inline(always)]
    pub fn listen(&mut self, chains: &[Frame; 2]) {
        let Some(channels) = self.channels else {
            return;
        };
        let mut power = [0.; 2];
        for (row, x) in self.rows.iter_mut().zip(chains) {
            let [l, r] = row.tick(channels_of(channels, *x));
            power[0] += l * l;
            power[1] += r * r;
        }
        self.energy += power[0].max(power[1]);
    }

    /// The level of the last frames in dB. The peak of a tone counts, as in a peak meter.
    pub fn level(&mut self, frames: usize) -> f64 {
        for row in &mut self.rows {
            row.flush();
        }
        let energy = std::mem::take(&mut self.energy);
        10. * (energy / frames as f64 + 1e-12).log10()
    }
    pub fn forget(&mut self) {
        self.energy = 0.;
    }
    pub fn is_silent(&self) -> bool {
        !self.is_open() || self.rows.iter().all(Row::is_silent)
    }
}

/// How far a sound of this level moves a band, in dB: a ratio of 3:1 with a soft knee of 10 dB,
/// at most by the Range.
pub(super) fn movement(level: f64, threshold: f64, range: f64) -> f64 {
    const HALF_KNEE: f64 = 5.;
    let over = level - threshold;
    let over = if over < -HALF_KNEE {
        0.
    } else if over < HALF_KNEE {
        (over + HALF_KNEE).powi(2) / (4. * HALF_KNEE)
    } else {
        over
    };
    (over * 2. / 3.).min(range.abs()).copysign(range)
}
