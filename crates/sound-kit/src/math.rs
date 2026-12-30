/// Range reduction followed by fixed polynomials keeps oscillator phases independent
/// of the OS math library. x in cycles.
#[inline]
pub fn sine(x: f64) -> f64 {
    let t = x - x.round();
    let a = std::f64::consts::TAU * (0.25 - (t.abs() - 0.25).abs()).copysign(t);
    let b = a * a;
    a * (1.
        + b * (-1. / 6.
            + b * (1. / 120.
                + b * (-1. / 5040.
                    + b * (1. / 362880. + b * (-1. / 39916800. + b / 6227020800.))))))
}

/// Frequency ratio for a shift in octaves.
#[inline]
pub fn octaves(x: f64) -> f64 {
    let x = x.clamp(-90., 90.);
    let whole = x.round();
    let t = (x - whole) * std::f64::consts::LN_2;
    let power = f64::from_bits(((1023. + whole) as u64) << 52);
    power
        * (1.
            + t * (1.
                + t * (0.5
                    + t * (1. / 6.
                        + t * (1. / 24.
                            + t * (1. / 120. + t * (1. / 720. + t * (1. / 5040. + t / 40320.))))))))
}

/// The opposite of [`octaves`], for numbers above 0.
#[inline]
pub fn log2(x: f64) -> f64 {
    // Down to a number between the roots of a half and of two.
    let root = std::f64::consts::FRAC_1_SQRT_2.to_bits();
    let whole = (x.to_bits() as i64 - root as i64) >> 52;
    let part = f64::from_bits((x.to_bits() as i64 - (whole << 52)) as u64);
    let s = (part - 1.) / (part + 1.);
    // s + s³ / 3 + s⁵ / 5 and so on, as far as an f64 can tell.
    let odd = [21., 19., 17., 15., 13., 11., 9., 7., 5., 3., 1.];
    let sum = odd.iter().fold(0., |sum, n| sum * s * s + 1. / n);
    whole as f64 + 2. * std::f64::consts::LOG2_E * s * sum
}

#[inline]
pub fn clean(v: f64) -> f64 {
    if v.abs() > 1e-25 && v.is_finite() {
        v
    } else {
        0.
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

/// Two numbers that differ in one bit become as different as any two.
#[inline]
pub fn scatter(mut x: u32) -> u32 {
    x = (x ^ (x >> 16)).wrapping_mul(0x85eb_ca6b);
    x = (x ^ (x >> 13)).wrapping_mul(0xc2b2_ae35);
    x ^ (x >> 16)
}
