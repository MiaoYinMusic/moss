//! Make the sound of the metronome. The renderer decides when it clicks.

use std::f32::consts::TAU;

const BAR_HZ: f32 = 1_760.0;
const BEAT_HZ: f32 = 1_175.0;
const GAIN: f32 = 0.25;
const LENGTH_SECONDS: f32 = 0.03;

/// The sound of the metronome: a short blip, higher at the start of a bar.
///
/// It begins at full level, so its first sample marks the exact time.
pub(crate) struct Metronome {
    sample_rate: f32,
    hz: f32,
    /// Seconds since the last strike.
    age: f32,
}

impl Metronome {
    pub fn new(sample_rate: f64) -> Self {
        Self {
            sample_rate: sample_rate as f32,
            hz: 0.0,
            age: LENGTH_SECONDS,
        }
    }

    pub fn strike(&mut self, opens_bar: bool) {
        self.hz = if opens_bar { BAR_HZ } else { BEAT_HZ };
        self.age = 0.0;
    }

    /// Adds what is left of the last strike.
    pub fn add_to(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right) {
            let remaining = 1.0 - self.age / LENGTH_SECONDS;
            if remaining <= 0.0 {
                return;
            }
            let sample = GAIN * remaining.powi(4) * (TAU * self.hz * self.age).cos();
            *l += sample;
            *r += sample;
            self.age += 1.0 / self.sample_rate;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_starts_immediately_and_mixes_into_both_channels() {
        let mut click = Metronome::new(48_000.0);
        let (mut left, mut right) = ([0.125], [0.5]);
        click.add_to(&mut left, &mut right);
        assert_eq!((left, right), ([0.125], [0.5]));

        click.strike(true);
        click.add_to(&mut left, &mut right);
        assert!(left[0] > 0.125);
        assert_eq!(left[0] - 0.125, right[0] - 0.5);
        let peak = left[0] - 0.125;
        let (mut left, mut right) = ([0.0; 16], [0.0; 16]);
        click.add_to(&mut left, &mut right);
        assert!(left.iter().all(|sample| sample.abs() < peak));
    }
}
