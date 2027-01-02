//! Define ticks, tempo and time signatures.

pub(super) mod bars;
pub(super) mod chord;
pub(super) mod groove;
pub(super) mod key;
pub(super) mod tempo;

use std::fmt;

/// Musical time or duration, in ticks. Always counted in quarter notes, so a
/// time signature moves bar lines but never content.
pub type Ticks = i64;

/// Fine enough to cut audio with: 1.6 samples at 120 bpm.
pub const TICKS_PER_QUARTER: Ticks = 15_360;
pub const TICKS_PER_WHOLE: Ticks = TICKS_PER_QUARTER * 4;

/// What people see and type is in coarser ticks, 960 to the quarter note, as in
/// Logic Pro. This many of ours make one of those.
pub const TICKS_PER_SHOWN_TICK: Ticks = TICKS_PER_QUARTER / 960;

/// Nothing in a project may end later than this, some 39 hours at 120 bpm.
/// Views and the engine may size buffers by a clip's length.
pub const MAX_TIME: Ticks = 1 << 32;

/// Samples per second of everything in a project. All numbers of frames in this
/// crate count these.
pub const SAMPLE_RATE: f64 = 48_000.0;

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
        sample_rate * 60.0 / (self.0 * TICKS_PER_QUARTER as f64)
    }
}

impl Default for Bpm {
    fn default() -> Self {
        Self(120.0)
    }
}

/// A time signature, such as 7/8: seven beats to the bar, each an eighth note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeSignature {
    beats: u8,
    unit: u8,
}

impl TimeSignature {
    pub const MAX_BEATS: u8 = 99;
    /// The note values that a beat can have.
    pub const UNITS: [u8; 6] = [1, 2, 4, 8, 16, 32];

    /// `None` if there is no such signature.
    pub fn new(beats: u8, unit: u8) -> Option<Self> {
        let valid = (1..=Self::MAX_BEATS).contains(&beats) && Self::UNITS.contains(&unit);
        valid.then_some(Self { beats, unit })
    }

    /// Beats in a bar.
    pub fn beats(self) -> u8 {
        self.beats
    }

    /// The note value of a beat: 8 for an eighth note.
    pub fn unit(self) -> u8 {
        self.unit
    }

    pub fn beat_length(self) -> Ticks {
        TICKS_PER_WHOLE / Ticks::from(self.unit)
    }

    pub fn bar_length(self) -> Ticks {
        self.beat_length() * Ticks::from(self.beats)
    }

    /// How many beats belong together: three in 6/8, 9/8, 12/8 and the like, otherwise one.
    pub fn beats_in_group(self) -> u8 {
        let has_threes = self.unit >= 8 && self.beats > 3 && self.beats.is_multiple_of(3);
        if has_threes { 3 } else { 1 }
    }

    pub fn group_length(self) -> Ticks {
        self.beat_length() * Ticks::from(self.beats_in_group())
    }

    /// `beat` is counted from zero at the start of a bar. It may lie in another bar, before
    /// or after that one.
    pub fn weight(self, beat: i64) -> Weight {
        match beat.rem_euclid(self.beats.into()) {
            0 => Weight::Strong,
            beat if beat % i64::from(self.beats_in_group()) == 0 => Weight::Medium,
            _ => Weight::Weak,
        }
    }
}

/// How much a beat stands out. Those of 6/8 are strong, weak, weak, medium, weak, weak, and
/// those of 4/4 strong and three times medium.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight {
    /// It opens a bar.
    Strong,
    /// It opens a group, or there are no groups.
    Medium,
    Weak,
}

impl Default for TimeSignature {
    fn default() -> Self {
        Self { beats: 4, unit: 4 }
    }
}

impl fmt::Display for TimeSignature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.beats, self.unit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_quarter_at_120_bpm_is_half_a_second() {
        let spt = Bpm::default().samples_per_tick(48_000.0);
        assert!((spt * TICKS_PER_QUARTER as f64 - 24_000.0).abs() < 1e-9);
    }

    #[test]
    fn bpm_rejects_non_finite_numbers_and_clamps() {
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(Bpm::new(invalid), None);
        }
        assert_eq!(Bpm::new(0.0).map(Bpm::get), Some(Bpm::MIN));
        assert_eq!(Bpm::new(1e9).map(Bpm::get), Some(Bpm::MAX));
    }

    #[test]
    fn signatures_have_whole_ticks_and_sensible_limits() {
        for unit in TimeSignature::UNITS {
            let signature = TimeSignature::new(7, unit).unwrap();
            assert_eq!(
                signature.beat_length() * Ticks::from(unit),
                TICKS_PER_WHOLE,
                "{signature}"
            );
        }
        assert_eq!(
            TimeSignature::new(7, 8).unwrap().bar_length(),
            7 * TICKS_PER_QUARTER / 2
        );
        assert_eq!(TimeSignature::new(0, 4), None);
        assert_eq!(TimeSignature::new(99, 4).unwrap().beats(), 99);
        assert_eq!(TimeSignature::new(100, 4), None);
        assert_eq!(TimeSignature::new(4, 3), None);
        assert_eq!(TimeSignature::new(4, 0), None);
    }

    #[test]
    fn eighths_and_shorter_beats_go_in_threes_if_there_are_more_than_three() {
        let in_group =
            |beats, unit| (TimeSignature::new(beats, unit)).map(TimeSignature::beats_in_group);
        for (beats, unit) in [(6, 8), (9, 8), (12, 8), (15, 8), (6, 16), (12, 16), (6, 32)] {
            assert_eq!(in_group(beats, unit), Some(3), "{beats}/{unit}");
        }
        for (beats, unit) in [
            (4, 4),
            (3, 4),
            (6, 4),
            (6, 2),
            (3, 8),
            (5, 8),
            (7, 8),
            (8, 8),
        ] {
            assert_eq!(in_group(beats, unit), Some(1), "{beats}/{unit}");
        }
        // A count-in counts the bars before the song backwards.
        let six_eight = TimeSignature::new(6, 8).unwrap();
        let before = [-6, -5, -4, -3, -2, -1].map(|beat| six_eight.weight(beat));
        use Weight::{Medium, Strong, Weak};
        assert_eq!(before, [Strong, Weak, Weak, Medium, Weak, Weak]);
    }
}
