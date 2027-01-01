//! The curves of an EQ for a picture. They are those of the filters that play.

use super::auto_gain::AutoGain;
use super::band::Knobs;
use super::section::Filter;
use super::shapes::{EqChannels, MOST, Places, angle, filters};
use crate::{Effect, sample_rate_or_default};
use std::f64::consts::PI;

#[derive(Clone)]
pub struct EqCurve {
    rate: f64,
    bands: [(Knobs, Vec<Filter>); 8],
    output: f64,
}

fn design(knobs: Knobs, rate: f64) -> (Knobs, Vec<Filter>) {
    let Knobs { hz, q, gain, .. } = knobs;
    let filters = match knobs.shape.filter(|_| !knobs.is_flat()) {
        Some(shape) => filters(&Places::default(), shape, angle(hz, rate), q, gain).collect(),
        None => Vec::new(),
    };
    (knobs, filters)
}

impl EqCurve {
    /// `values` gives the number of each knob.
    pub fn new(values: impl Fn(u16) -> f64, sample_rate: f64) -> Self {
        let rate = sample_rate_or_default(sample_rate);
        let parameters = Effect::Eq.parameters();
        let v: Vec<f64> = parameters.iter().map(|p| p.clamp(values(p.id))).collect();
        let (bands, all) = v.as_chunks();
        let amount = all[2] * 0.01;
        Self {
            rate,
            bands: std::array::from_fn(|i| design(Knobs::of(&bands[i], amount), rate)),
            output: all[0],
        }
    }

    /// The same while the sound has moved the bands so far, in dB.
    pub fn moved(&self, moved: [f64; 8]) -> Self {
        let mut curve = self.clone();
        for (band, moved) in curve.bands.iter_mut().zip(moved) {
            let mut knobs = band.0;
            if moved != 0. && knobs.shape.is_some_and(|shape| shape.kind.can_move()) {
                knobs.gain = (knobs.gain + moved).clamp(-MOST, MOST);
                *band = design(knobs, self.rate);
            }
        }
        curve
    }

    fn power(&self, band: usize, hertz: f64) -> f64 {
        let x = (PI * hertz.clamp(0., self.rate * 0.5) / self.rate).sin();
        let filters = self.bands[band].1.iter();
        filters.map(|filter| filter.power(x * x)).product()
    }

    /// False for a band that is off or changes nothing.
    pub fn is_heard(&self, band: usize) -> bool {
        !self.bands[band].1.is_empty()
    }

    /// What the knobs give a band, in dB: its Gain with Amount in it, as far as its type can go.
    /// 0 for a cut and a notch.
    pub fn gain(&self, band: usize) -> f64 {
        let knobs = &self.bands[band].0;
        let gain = knobs.gain;
        knobs.shape.map_or(gain, |shape| shape.kind.limited(gain))
    }

    /// How far the sound can move a band, in dB: its Range with Amount in it.
    pub fn range(&self, band: usize) -> f64 {
        self.bands[band].0.range
    }

    /// One band alone, in dB.
    pub fn band(&self, band: usize, hertz: f64) -> f64 {
        decibels(self.power(band, hertz))
    }

    /// What these channels go through, in dB, with the Output Gain. For `Stereo` only the bands
    /// that work on both channels alike, for the others also their own bands.
    pub fn sum(&self, channels: EqChannels, hertz: f64) -> f64 {
        let is_in = |band: &usize| {
            let own = self.bands[*band].0.shape.map(|shape| shape.channels);
            own.is_some_and(|own| own == EqChannels::Stereo || own == channels)
        };
        let power: f64 = (0..8).filter(is_in).map(|i| self.power(i, hertz)).product();
        decibels(power) + self.output
    }

    /// What Auto Gain gives to this curve if it is on, in dB.
    pub fn auto_gain(&self) -> f64 {
        let mut auto_gain = AutoGain::default();
        for (i, (knobs, _)) in self.bands.iter().enumerate() {
            auto_gain.set(i, knobs);
        }
        auto_gain.gain()
    }
}

fn decibels(power: f64) -> f64 {
    10. * power.max(1e-60).log10()
}
