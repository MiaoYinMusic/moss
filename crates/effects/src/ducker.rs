//! Lets an effect step back while somebody sings, and come up in the gaps. The input is
//! compared with its own loudest moment of the last seconds and not with a threshold, so this
//! works at every level.

/// Decibels below the loudest moment where the ducking begins, and where it is complete.
const BEGINS: f64 = -30.;
const COMPLETE: f64 = -18.;

pub(crate) struct Ducker {
    /// How many seconds the loudest moment is remembered. If they are few, the noise between two
    /// phrases soon counts as loud.
    memory: f64,
    /// The peak of the input, falling with 30 ms, and with the memory.
    now: f64,
    loudest: f64,
    /// Decibels.
    pub reduction: f64,
    gain: f64,
}

impl Ducker {
    pub fn new(memory: f64) -> Self {
        Self {
            memory,
            now: 0.,
            loudest: 0.,
            reduction: 0.,
            gain: 1.,
        }
    }

    pub fn age(&mut self, seconds: f64) {
        self.loudest *= (-seconds / self.memory).exp();
    }

    /// `peak` comes from the cell before, and this one lasts so many seconds. `most` is in
    /// decibels, `release` in seconds. Gives the gain at the beginning and at the end of it.
    pub fn begin_cell(&mut self, peak: f32, lasts: f64, most: f64, release: f64) -> [f64; 2] {
        if most == 0. && self.reduction == 0. {
            (self.now, self.loudest) = (0., 0.);
            return [std::mem::replace(&mut self.gain, 1.), 1.];
        }
        let fall = |seconds: f64| (-lasts / seconds).exp();
        self.now = (self.now * fall(0.030)).max(peak.into());
        self.loudest = (self.loudest * fall(self.memory)).max(peak.into());
        let mut wanted = 0.;
        if self.now > 1e-6 {
            let level = 20. * (self.now / self.loudest).log10();
            let share = ((level - BEGINS) / (COMPLETE - BEGINS)).clamp(0., 1.);
            wanted = most * share * share * (3. - 2. * share);
        } else {
            self.now = 0.;
        }
        let time = if wanted > self.reduction {
            0.010
        } else {
            // 90 % of the way take the whole release.
            release / 2.3
        };
        self.reduction = wanted + fall(time) * (self.reduction - wanted);
        if wanted == 0. && self.reduction < 1e-3 {
            self.reduction = 0.;
        }
        let gain = crate::db(-self.reduction);
        [std::mem::replace(&mut self.gain, gain), gain]
    }
}
