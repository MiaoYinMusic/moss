//! The Fourier transform for building tables, and for measuring what they sound like.

use moss_sound_kit::sine;
use std::sync::OnceLock;

/// Half a turn for each length, by its power of two. A table needs hundreds of transforms, but
/// only a few lengths.
static TURNS: [OnceLock<Vec<[f64; 2]>>; 32] = [const { OnceLock::new() }; 32];

/// In place, on real and imaginary parts, without scaling. `sign` is -1 from samples to
/// harmonics and 1 back. The length has to be a power of two.
pub fn transform(values: &mut [[f64; 2]], sign: f64) {
    let n = values.len();
    assert!(n.is_power_of_two());
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            values.swap(i, j);
        }
    }
    // The sine of the kit, because that of the system differs between computers.
    let turns = TURNS[n.trailing_zeros() as usize].get_or_init(|| {
        let turn = |x| [sine(x + 0.25), sine(x)];
        (0..n / 2).map(|i| turn(i as f64 / n as f64)).collect()
    });
    let mut half = 1;
    while half < n {
        for start in (0..n).step_by(2 * half) {
            for k in 0..half {
                let [x, y] = turns[k * (n / 2 / half)];
                let turn = [x, sign * y];
                let (a, b) = (values[start + k], values[start + k + half]);
                let b = [
                    b[0] * turn[0] - b[1] * turn[1],
                    b[0] * turn[1] + b[1] * turn[0],
                ];
                values[start + k] = [a[0] + b[0], a[1] + b[1]];
                values[start + k + half] = [a[0] - b[0], a[1] - b[1]];
            }
        }
        half *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_harmonic_has_one_place_and_comes_back() {
        const N: usize = 256;
        // The sine of the kit is that exact.
        let is_near = |a: f64, b: f64| (a - b).abs() < 1e-8;
        let wave: Vec<[f64; 2]> = (0..N)
            .map(|i| [0.5 * sine(3. * i as f64 / N as f64), 0.])
            .collect();
        let mut values = wave.clone();
        transform(&mut values, -1.);
        for (k, value) in values.iter_mut().enumerate() {
            *value = value.map(|x| x / N as f64);
            let wanted = match k {
                3 => -0.25,
                253 => 0.25,
                _ => 0.,
            };
            assert!(is_near(value[0], 0.) && is_near(value[1], wanted), "{k}");
        }
        transform(&mut values, 1.);
        for (back, value) in values.iter().zip(wave) {
            assert!(is_near(back[0], value[0]) && is_near(back[1], 0.));
        }
    }
}
