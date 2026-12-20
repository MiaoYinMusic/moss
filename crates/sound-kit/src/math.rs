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
#[inline]
pub fn clean(v: f64) -> f64 {
    if v.abs() > 1e-25 && v.is_finite() {
        v
    } else {
        0.
    }
}
