//! What is a little different at each hit, and the same on every computer.

use moss_sound_kit::scatter;

/// Belongs to one hit.
pub struct Chance {
    seed: u32,
    /// From 0 to 1.
    amount: f64,
}

impl Chance {
    /// `place` is that of the hit in its bar. `amount` is Vary, in percent.
    pub fn new(place: u32, pad: usize, amount: f64) -> Self {
        // With 0 all hits are the one that has the first place.
        let place = if amount == 0. { 0 } else { place };
        Self {
            // The first pad at the first place must not get 0, from which no noise comes.
            seed: scatter(scatter(place) ^ (pad as u32 + 1)),
            amount: amount * 0.01,
        }
    }

    /// Where the noise with this number starts.
    pub fn stream(&self, number: u32) -> u32 {
        scatter(self.seed ^ number) | 1
    }

    /// Mostly near 0 and at most 1 away from it, and all of that by the amount.
    pub fn swing(&self, number: u32) -> f64 {
        let first = scatter(self.seed ^ scatter(number + 1));
        let sum = f64::from(first) + f64::from(scatter(first ^ 1));
        (sum / 4294967296. - 1.) * self.amount
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_swing_goes_as_far_to_both_sides_and_is_mostly_small() {
        let swings: Vec<_> = (0..256)
            .flat_map(|place| (0..16).map(move |pad| Chance::new(place, pad, 100.)))
            .flat_map(|chance| [0, 1, 2, 3].map(|number| chance.swing(number)))
            .collect();
        let count = swings.len() as f64;
        let mean = swings.iter().sum::<f64>() / count;
        let power = swings.iter().map(|x| x * x).sum::<f64>() / count;
        assert!(mean.abs() < 0.01, "{mean}");
        // That of a triangle from -1 to 1.
        assert!((power - 1. / 6.).abs() < 0.01, "{power}");
        assert!(swings.iter().all(|x| x.abs() <= 1.));
    }
}
