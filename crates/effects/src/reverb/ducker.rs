//! Lets the reverb step back while somebody sings, and come up in the gaps. The input is
//! compared with its own loudest moment of the last seconds and not with a threshold, so this
//! works at every level. Compared with the tail, any noise of a track would duck its end.

use crate::cells::{CELL, Slope};

/// Decibels below the loudest moment where the ducking begins, and where it is complete.
const BEGINS: f64 = -30.;
const COMPLETE: f64 = -18.;

pub(super) struct Ducker {
    /// The peak of the input, falling with 30 ms and with 5 s.
    now: f64,
    loudest: f64,
    /// Decibels.
    pub reduction: f64,
    gain: f64,
    pub tail: Slope,
    /// The first sound says where a voice stands, so it gets only half of the decibels.
    pub first: Slope,
}

impl Default for Ducker {
    fn default() -> Self {
        let open = Slope::new(1., 1.);
        Self {
            now: 0.,
            loudest: 0.,
            reduction: 0.,
            gain: 1.,
            tail: open,
            first: open,
        }
    }
}

impl Ducker {
    /// `peak` comes from the last cell. `most` is in decibels, `release` in seconds.
    pub fn begin_cell(&mut self, peak: f32, most: f64, release: f64, rate: f64) {
        let fall = |seconds: f64| (-(CELL as f64) / (rate * seconds)).exp();
        self.now = (self.now * fall(0.03)).max(peak.into());
        self.loudest = (self.loudest * fall(5.)).max(peak.into());
        let mut wanted = 0.;
        if most > 0. && self.now > 1e-6 {
            let level = 20. * (self.now / self.loudest).log10();
            let share = ((level - BEGINS) / (COMPLETE - BEGINS)).clamp(0., 1.);
            wanted = most * share * share * (3. - 2. * share);
        }
        if wanted == 0. && self.reduction == 0. && self.gain == 1. {
            (self.tail, self.first) = (Slope::new(1., 1.), Slope::new(1., 1.));
            return;
        }
        let time = if wanted > self.reduction {
            0.010
        } else {
            release / 2.3
        };
        self.reduction = wanted + fall(time) * (self.reduction - wanted);
        if wanted == 0. && self.reduction < 1e-3 {
            self.reduction = 0.;
        }
        let gain = crate::db(-self.reduction);
        self.tail = Slope::new(self.gain, gain);
        self.first = Slope::new(self.gain.sqrt(), gain.sqrt());
        self.gain = gain;
    }
}
