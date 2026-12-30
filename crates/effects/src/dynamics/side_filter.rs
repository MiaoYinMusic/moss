//! The filters in front of the detectors, 12 dB for each octave.

use crate::{Effect, Frame, LOWEST_CUTOFF, Ramp, Settings, flush};
use std::f64::consts::{PI, SQRT_2};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Shape {
    Off,
    LowCut,
    HighCut,
}

/// A state variable filter with the response of Butterworth. Its shape and frequency glide.
#[derive(Default)]
pub(super) struct SideFilter {
    /// The frequency as the tangent, then how much of the input, the lows and the highs.
    params: Ramp<4>,
    band: Frame,
    low: Frame,
    /// Follow from the frequency.
    feedback: f64,
    scale: f64,
}

fn tangent(hz: f64, rate: f64) -> f64 {
    (PI * (hz / rate).min(0.49)).tan()
}

impl SideFilter {
    fn is_off(&self) -> bool {
        self.params.left == 0 && self.params.value[1] == 1.
    }

    pub fn set(&mut self, shape: Shape, hz: f64, s: Settings) {
        let is_first = s.glide == 0;
        let mut tan = tangent(hz.max(LOWEST_CUTOFF), s.rate);
        if shape == Shape::Off {
            // The frequency stays while it fades out.
            tan = self.params.value[0];
        } else if is_first || self.is_off() {
            (self.params.value[0], self.params.target[0]) = (tan, tan);
        }
        let is = |other| f64::from(u8::from(shape == other));
        let weights = [Shape::Off, Shape::HighCut, Shape::LowCut].map(is);
        self.params
            .set([tan, weights[0], weights[1], weights[2]], s.glide);
        self.tune(self.params.value[0]);
    }

    fn tune(&mut self, tan: f64) {
        self.feedback = SQRT_2 + tan;
        self.scale = 1. / (1. + tan * self.feedback);
    }

    #[inline]
    pub fn push(&mut self, x: Frame) -> Frame {
        if self.is_off() { x } else { self.filter(x) }
    }

    fn filter(&mut self, x: Frame) -> Frame {
        let is_moving = self.params.left > 0;
        let &[tan, dry, lows, highs] = self.params.next();
        if is_moving {
            self.tune(tan);
        }
        let y = std::array::from_fn(|i| {
            let high = (x[i] - self.feedback * self.band[i] - self.low[i]) * self.scale;
            let band = tan * high + self.band[i];
            let low = tan * band + self.low[i];
            self.band[i] = flush(tan * high + band);
            self.low[i] = flush(tan * band + low);
            dry * x[i] + lows * low + highs * high
        });
        if self.is_off() {
            self.clear();
        }
        y
    }

    pub fn is_silent(&self) -> bool {
        self.band == [0.; 2] && self.low == [0.; 2]
    }

    pub fn clear(&mut self) {
        (self.band, self.low) = ([0.; 2], [0.; 2]);
    }
}

/// What the detector of a Compressor or a Gate hears of a frequency, in dB, with Detector Low
/// Cut and Filter.
pub fn side_filter_response(values: &dyn Fn(u16) -> f64, sample_rate: f64, hz: f64) -> f64 {
    let params = Effect::Gate.parameters();
    let value = |id| {
        let of = params.iter().find(|p| p.id == id);
        of.map_or(0., |p| p.clamp(values(id)))
    };
    let at = tangent(hz, sample_rate);
    let below = |cut: f64| (at / tangent(cut.max(LOWEST_CUTOFF), sample_rate)).powi(4);
    let low_cut = |cut| -10. * (1. / below(cut)).ln_1p() / std::f64::consts::LN_10;
    let first = value(12);
    let first = if first == 0. { 0. } else { low_cut(first) };
    first
        + match value(21) as u8 {
            0 => 0.,
            1 => low_cut(value(22)),
            _ => -10. * below(value(22)).ln_1p() / std::f64::consts::LN_10,
        }
}
