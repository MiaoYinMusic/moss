//! Rounding and chance for notes. Whole numbers only, so that every computer plays the same.

use crate::Ticks;

/// The nearest whole number to `a / b`, halves up. `b` is above zero.
pub(super) fn rounded(a: i64, b: i64) -> i64 {
    (2 * a + b).div_euclid(2 * b)
}

/// The finish of SplitMix64.
fn mix(x: u64) -> u64 {
    let x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    let x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

/// What chance depends on: the seed and which one of its kind the effect is in the rack, so
/// that two with the same seed do not do the same. Never what was played before.
#[derive(Clone, Copy, Debug)]
pub(super) struct Luck {
    pub seed: i32,
    pub ordinal: u8,
}

impl Luck {
    /// For the numbers that 0.2.10 to 0.2.13 have, too. The first effect of its kind draws the
    /// same as there.
    pub fn old(self, tick: Ticks, key: u8) -> u64 {
        let seed = self.seed as u64 | u64::from(self.ordinal) << 16;
        mix((tick as u64).wrapping_mul(0x9e3779b97f4a7c15) ^ seed << 8 ^ u64::from(key))
    }

    /// `number` is the ID of the number that asks. So no two of them go together.
    pub fn draw(self, tick: Ticks, key: u8, number: u16, copy: u16) -> u64 {
        let place = mix((tick as u64).wrapping_add(0x9e3779b97f4a7c15));
        let who = self.seed as u64 | u64::from(key) << 16 | u64::from(self.ordinal) << 24;
        mix(place ^ (who | u64::from(number) << 32 | u64::from(copy) << 48))
    }
}

/// A number around zero in the shape of a bell, with a deviation of 37837.
pub(super) fn bell(draw: u64) -> i64 {
    let parts = [0, 16, 32, 48].map(|bits| (draw >> bits & 0xffff) as i64);
    parts.iter().sum::<i64>() - 2 * 0xffff
}

/// A number from 0 to `n` - 1.
pub(super) fn below(draw: u64, n: i64) -> i64 {
    (((draw >> 32) * n as u64) >> 32) as i64
}
