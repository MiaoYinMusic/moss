//! What all parts of a step share.

pub const FRAMES: usize = 32;
/// Samples in a step, at twice the rate of the song.
pub const STEP: usize = 2 * FRAMES;

pub type Lane = [f32; STEP];

/// A straight line through a step. It is asked by index, so a block that ends inside of a
/// step changes no sample.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ramp {
    pub from: f32,
    /// How much it moves from one sample to the next.
    pub slope: f32,
}

impl Ramp {
    pub fn still(at: f32) -> Self {
        Self {
            from: at,
            slope: 0.,
        }
    }

    /// The line of the next step, from where this one ends.
    pub fn to(self, target: f32) -> Self {
        let from = self.at(STEP);
        Self {
            from,
            slope: (target - from) / STEP as f32,
        }
    }

    #[inline(always)]
    pub fn at(self, sample: usize) -> f32 {
        self.from + self.slope * sample as f32
    }
}

/// Ends what nobody hears any more, before the numbers get so small that a processor takes long
/// for them. Also what a broken file has made so large that it would never come back. Between two
/// steps, so it is at the same place in each block size.
pub fn settle<'a>(numbers: impl IntoIterator<Item = &'a mut f32>) {
    for x in numbers {
        // This is also false for a number that is none.
        if !(1e-20..1e12).contains(&x.abs()) {
            *x = 0.;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_can_be_heard_stays() {
        let mut numbers = [0.5, -1e-19, 1e-21, -4e11, 2e12, f32::NEG_INFINITY, f32::NAN];
        settle(&mut numbers);
        assert_eq!(numbers, [0.5, -1e-19, 0., -4e11, 0., 0., 0.]);
    }

    #[test]
    fn a_line_arrives_and_then_stands_still() {
        let mut line = Ramp::still(0.1).to(0.7);
        assert_eq!(line.at(0), 0.1);
        // The first arrival may be one rounding away.
        assert!((line.at(STEP) - 0.7).abs() < 1e-6);
        line = line.to(0.7).to(0.7);
        assert_eq!(line, Ramp::still(0.7));
    }
}
