//! Logarithms that are the same on every computer.
//!
//! Those of the standard library come from the system. macOS, Linux and Windows round some of
//! them to another last digit. That is nothing to hear, but where such a value goes into a hash,
//! two computers would not agree about the same song. The ones here only add, multiply and
//! divide, which is the same everywhere. They calculate with twice the digits, so they nearly
//! always find the number that is the nearest to the truth.
//!
//! They take 20 times as long as those of the system. So what plays or draws a curve stays
//! with the system.

use std::f64::consts;
use std::ops::{Add, Mul};

/// Which logarithms to calculate with.
#[derive(Clone, Copy)]
pub(crate) struct Logarithms {
    pub log10: fn(f64) -> f64,
    pub pow10: fn(f64) -> f64,
}

impl Logarithms {
    /// For hashes.
    pub const SAME_EVERYWHERE: Self = Self { log10, pow10 };
    /// For all that is heard or seen, and up to 0.2.11 also for hashes.
    pub const OF_THE_SYSTEM: Self = Self {
        log10: f64::log10,
        pow10: |y| 10f64.powf(y),
    };
}

/// A number with twice the digits: the sum of both, and the second is tiny.
#[derive(Clone, Copy)]
struct Wide(f64, f64);

const LOG10_2: Wide = Wide(consts::LOG10_2, -2.8037281277851704e-18);
const LOG10_E: Wide = Wide(consts::LOG10_E, 1.098319650216765e-17);
const LN_10: Wide = Wide(consts::LN_10, -2.1707562233822494e-16);

/// The logarithm to base 10 of zero or of a normal number above it.
fn log10(x: f64) -> f64 {
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    debug_assert!(x.is_normal() && x > 0.0);
    // x = m · 2^e, and m is near 1.
    let bits = x.to_bits();
    let mut e = (bits >> 52) as f64 - 1022.0;
    let mut m = f64::from_bits(bits & ((1 << 52) - 1) | 1022 << 52);
    if m < consts::FRAC_1_SQRT_2 {
        m *= 2.0;
        e -= 1.0;
    }
    // ln m = 2s + 2/3 s³ + 2/5 s⁵ + … The later terms are so small that they need no more digits.
    let s = Wide(m - 1.0, 0.0).over(sum(m, 1.0));
    let z = s * s;
    let first = [
        Wide(0.2222222222222222, 1.2335811384723961e-17),
        Wide(0.2857142857142857, 1.586032892321652e-17),
        Wide(0.4, -2.2204460492503132e-17),
        Wide(0.6666666666666666, 3.700743415417188e-17),
        Wide(2.0, 0.0),
    ];
    let later = (5..=13).rev();
    let later = later.fold(0.0, |sum, k| sum * z.0 + 2.0 / f64::from(2 * k + 1));
    let series = first
        .into_iter()
        .fold(Wide(later, 0.0), |sum, term| term + z * sum);
    (Wide(e, 0.0) * LOG10_2 + s * series * LOG10_E).0
}

/// 10 to the power of a number between -300 and 300.
fn pow10(y: f64) -> f64 {
    debug_assert!(y.abs() <= 300.0);
    // 10^y = 2^n · e^(8r), and r is near 0.
    let n = (y * std::f64::consts::LOG2_10).round();
    let r = (Wide(y, 0.0) + Wide(-n, 0.0) * LOG10_2) * LN_10;
    let r = Wide(r.0 / 8.0, r.1 / 8.0);
    // e^r - 1 = r + 1/2 r² + 1/6 r³ + 1/24 r⁴ + …
    let later = (5..=12).rev();
    let later = later.fold(0.0, |sum, k| (sum + 1.0) * r.0 / f64::from(k));
    let first = [
        Wide(0.16666666666666666, 9.25185853854297e-18),
        Wide(0.5, 0.0),
        Wide(1.0, 0.0),
    ];
    let fourth = Wide(0.041666666666666664, 2.3129646346357427e-18) + Wide(later / 24.0, 0.0);
    let series = first.into_iter().fold(fourth, |sum, term| term + r * sum);
    // From e^r - 1 to e^2r - 1, three times.
    let above_1 = (0..3).fold(r * series, |it, _| it + it + it * it);
    let two_to_n = f64::from_bits(((n + 1023.0) as u64) << 52);
    (Wide(1.0, 0.0) + above_1).0 * two_to_n
}

/// Exact.
fn sum(a: f64, b: f64) -> Wide {
    let sum = a + b;
    let of_b = sum - a;
    Wide(sum, (a - (sum - of_b)) + (b - of_b))
}

/// Exact. The halves of the digits are multiplied one by one, because not every computer has an
/// instruction for this.
fn product(a: f64, b: f64) -> Wide {
    let halves = |x: f64| {
        let high = 134_217_729.0 * x;
        let high = high - (high - x);
        (high, x - high)
    };
    let product = a * b;
    let ((a, a_low), (b, b_low)) = (halves(a), halves(b));
    let rest = ((a * b - product) + a * b_low + a_low * b) + a_low * b_low;
    Wide(product, rest)
}

impl Wide {
    /// The first number holds as much as it can. `low` is smaller than `high`.
    fn tidy(high: f64, low: f64) -> Self {
        let sum = high + low;
        Self(sum, low - (sum - high))
    }

    fn over(self, by: Self) -> Self {
        let first = self.0 / by.0;
        let used = product(first, by.0);
        let left = ((self.0 - used.0) - used.1 + self.1) - first * by.1;
        Self::tidy(first, left / by.0)
    }
}

impl Add for Wide {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        let high = sum(self.0, other.0);
        Self::tidy(high.0, high.1 + (self.1 + other.1))
    }
}

impl Mul for Wide {
    type Output = Self;
    fn mul(self, other: Self) -> Self {
        let high = product(self.0, other.0);
        Self::tidy(high.0, high.1 + (self.0 * other.1 + self.1 * other.0))
    }
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::*;
    use crate::FileHash;

    // All numbers here come from arithmetic with 60 digits, not from this code.

    #[test]
    fn single_values_are_the_nearest_to_the_truth() {
        for (x, log) in [
            (0.0126, -1.899629454882437),
            (0.1, -1.0),
            (0.3, -0.5228787452803376),
            (consts::FRAC_1_SQRT_2.next_down(), -0.15051499783199063),
            (consts::FRAC_1_SQRT_2, -0.15051499783199057),
            (0.9999999999999999, -4.821637332766436e-17),
            (1.0, 0.0),
            (1e-300, -300.0),
            (5.0, 0.6989700043360189),
            (1.7e+300, 300.2304489213783),
        ] {
            assert_eq!(log10(x), log, "{x}");
        }
        assert_eq!(log10(0.0), f64::NEG_INFINITY);
        for (y, power) in [
            (-1.9, 0.012589254117941675),
            (-1.0, 0.1),
            (-0.3, 0.5011872336272722),
            (-1e-17, 1.0),
            (0.0, 1.0),
            (0.15051499783199057, consts::SQRT_2.next_down()),
            (1.0, 10.0),
            (3.3, 1995.2623149688789),
            (-299.5, 3.162277660168379e-300),
            (299.5, 3.162277660168379e+299),
        ] {
            assert_eq!(pow10(y), power, "{y}");
        }
    }

    #[test]
    fn ten_thousand_values_are_the_nearest_to_the_truth() {
        let hash = |value: &dyn Fn(f64) -> f64| {
            let bytes = (0..10_000).flat_map(|i| value(f64::from(i)).to_le_bytes());
            FileHash(Sha256::digest(bytes.collect::<Vec<_>>()).into()).to_string()
        };
        assert_eq!(
            hash(&|i| log10((2.0 * i + 1.0) / 20_000.0)),
            "b7dacba99ce9d152fa743eb9e4ea10d645a149f7cc1a0ef33fa24baf6ad82fcb"
        );
        assert_eq!(
            hash(&|i| pow10(-1.9 * i / 10_000.0)),
            "db4c2b53a565b22398ca9db47c5c74b0a80ccfc5b622d9bba3c10ca71e49da83"
        );
    }
}
