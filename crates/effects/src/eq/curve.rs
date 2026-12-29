//! The curves of an EQ for a picture. They are those of the filters that play.

use super::band::Knobs;
use super::section::Filter;
use super::shapes::{EqChannels, Places, Shape, angle, filters};
use crate::{Effect, sample_rate_or_default};
use std::f64::consts::PI;

pub struct EqCurve {
    rate: f64,
    bands: [Vec<Filter>; 8],
    channels: [EqChannels; 8],
    output: f64,
}

fn decibels(power: f64) -> f64 {
    10. * power.max(1e-60).log10()
}

impl EqCurve {
    /// `values` gives the number of each knob.
    pub fn new(values: impl Fn(u16) -> f64, sample_rate: f64) -> Self {
        let rate = sample_rate_or_default(sample_rate);
        let places = Places::default();
        let parameters = Effect::Eq.parameters();
        let v: Vec<f64> = parameters.iter().map(|p| p.clamp(values(p.id))).collect();
        let knobs = |i: usize| Knobs::of(i, &v.as_chunks().0[i]);
        let filters = |i| -> Vec<Filter> {
            let Knobs { hz, q, gain, .. } = knobs(i);
            let shape = knobs(i).shape.filter(|_| !knobs(i).is_resting());
            let filters = |shape| filters(&places, shape, angle(hz, rate), q, gain);
            shape.into_iter().flat_map(filters).collect()
        };
        let channels = |shape: Option<Shape>| shape.map_or(EqChannels::Stereo, |it| it.channels);
        Self {
            rate,
            bands: std::array::from_fn(filters),
            channels: std::array::from_fn(|i| channels(knobs(i).shape)),
            output: v[32],
        }
    }

    fn power(&self, band: usize, hertz: f64) -> f64 {
        let x = (PI * hertz.clamp(0., self.rate * 0.5) / self.rate).sin();
        let filters = self.bands[band].iter();
        filters.map(|filter| filter.power(x * x)).product()
    }

    /// False for a band that is off or changes nothing.
    pub fn is_heard(&self, band: usize) -> bool {
        !self.bands[band].is_empty()
    }

    /// One band alone, in dB.
    pub fn band(&self, band: usize, hertz: f64) -> f64 {
        decibels(self.power(band, hertz))
    }

    /// All that these channels go through, in dB, with the Output Gain. For `Stereo`, only the
    /// bands that work on both channels alike.
    pub fn sum(&self, channels: EqChannels, hertz: f64) -> f64 {
        let is_in = |band: &usize| {
            let own = self.channels[*band];
            own == EqChannels::Stereo || own == channels
        };
        let power: f64 = (0..8).filter(is_in).map(|i| self.power(i, hertz)).product();
        decibels(power) + self.output
    }
}
