/// Musical time or duration, in ticks.
pub type Ticks = i64;

pub const TICKS_PER_BEAT: Ticks = 960;
/// The spike is fixed to 4/4.
pub const BEATS_PER_BAR: i64 = 4;
pub const TICKS_PER_BAR: Ticks = TICKS_PER_BEAT * BEATS_PER_BAR;

/// Tempo in quarter notes per minute, always within [`Bpm::MIN`]..=[`Bpm::MAX`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bpm(f64);

impl Bpm {
    pub const MIN: f64 = 20.0;
    pub const MAX: f64 = 400.0;

    /// Clamps to the supported range. `None` if `value` is not finite.
    pub fn new(value: f64) -> Option<Self> {
        value
            .is_finite()
            .then(|| Self(value.clamp(Self::MIN, Self::MAX)))
    }

    pub fn get(self) -> f64 {
        self.0
    }

    pub fn samples_per_tick(self, sample_rate: f64) -> f64 {
        sample_rate * 60.0 / (self.0 * TICKS_PER_BEAT as f64)
    }
}

impl Default for Bpm {
    fn default() -> Self {
        Self(120.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_beat_at_120_bpm_is_half_a_second() {
        let spt = Bpm::default().samples_per_tick(48_000.0);
        assert!((spt * TICKS_PER_BEAT as f64 - 24_000.0).abs() < 1e-9);
    }

    #[test]
    fn bpm_rejects_nan_and_clamps() {
        assert_eq!(Bpm::new(f64::NAN), None);
        assert_eq!(Bpm::new(0.0).map(Bpm::get), Some(Bpm::MIN));
        assert_eq!(Bpm::new(1e9).map(Bpm::get), Some(Bpm::MAX));
    }
}
