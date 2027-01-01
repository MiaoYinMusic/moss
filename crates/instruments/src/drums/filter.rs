//! Filters with 12 dB in an octave, several beside each other.
//!
//! After Vadim Zavalishin, The Art of VA Filter Design, and Andrew Simper, Solving the continuous
//! SVF equations using trapezoidal integration (2013).

use super::step::highest;
use moss_sound_kit::{settle, sine};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pass {
    Low,
    /// As loud in the middle as before.
    Band,
    High,
}

/// How each of the filters is set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape<const N: usize> {
    a: [[f32; N]; 3],
    /// How much of the input and of both states comes out.
    mix: [[f32; N]; 3],
}

impl<const N: usize> Default for Shape<N> {
    fn default() -> Self {
        Self {
            a: [[0.; N]; 3],
            mix: [[0.; N]; 3],
        }
    }
}

/// The tangent of the filters.
fn warped(hertz: f64, rate: f64) -> f64 {
    let angle = 0.5 * hertz.clamp(1., highest(rate)) / rate;
    sine(angle) / sine(0.25 + angle)
}

/// How much of the power of white noise goes through: the integral of the square of what
/// [`Shape::set`] makes.
pub fn power(pass: Pass, hertz: f64, quality: f64, rate: f64) -> f64 {
    let (g, k) = (warped(hertz, rate), 1. / quality);
    let all = 1. + k * g + g * g;
    match pass {
        Pass::Low => g / k * (1. + k * g) / all,
        Pass::Band => k * g / all,
        Pass::High => (1. + g / k) / all,
    }
}

/// What becomes of a sine at `at`: the real and the imaginary part.
pub fn response(pass: Pass, hertz: f64, quality: f64, at: f64, rate: f64) -> [f64; 2] {
    let way = warped(at, rate) / warped(hertz, rate);
    let (real, imaginary) = (1. - way * way, way / quality);
    let above = match pass {
        Pass::Low => [1., 0.],
        Pass::Band => [0., imaginary],
        Pass::High => [-way * way, 0.],
    };
    let below = real * real + imaginary * imaginary;
    [
        (above[0] * real + above[1] * imaginary) / below,
        (above[1] * real - above[0] * imaginary) / below,
    ]
}

impl<const N: usize> Shape<N> {
    pub fn set(&mut self, n: usize, pass: Pass, hertz: f64, quality: f64, rate: f64) {
        let (g, k) = (warped(hertz, rate), 1. / quality);
        let first = 1. / (1. + g * (g + k));
        let a = [first, g * first, g * g * first];
        let mix = match pass {
            Pass::Low => [0., 0., 1.],
            Pass::Band => [0., k, 0.],
            Pass::High => [1., -k, -1.],
        };
        for i in 0..3 {
            self.a[i][n] = a[i] as f32;
            self.mix[i][n] = mix[i] as f32;
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Filters<const N: usize> {
    states: [[f32; N]; 2],
}

impl<const N: usize> Default for Filters<N> {
    fn default() -> Self {
        Self {
            states: [[0.; N]; 2],
        }
    }
}

impl<const N: usize> Filters<N> {
    #[inline(always)]
    pub fn next(&mut self, shape: &Shape<N>, x: [f32; N]) -> [f32; N] {
        let ([a1, a2, a3], [m0, m1, m2]) = (&shape.a, &shape.mix);
        let [s1, s2] = &mut self.states;
        let mut out = [0.; N];
        for n in 0..N {
            let v3 = x[n] - s2[n];
            let v1 = a1[n] * s1[n] + a2[n] * v3;
            let v2 = s2[n] + a2[n] * s1[n] + a3[n] * v3;
            s1[n] = 2. * v1 - s1[n];
            s2[n] = 2. * v2 - s2[n];
            out[n] = m0[n] * x[n] + m1[n] * v1 + m2[n] * v2;
        }
        out
    }

    /// Between two steps.
    pub fn settle(&mut self) {
        settle(self.states.iter_mut().flatten());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drums::step::white;

    #[test]
    fn as_much_noise_goes_through_as_it_says() {
        for pass in [Pass::Low, Pass::Band, Pass::High] {
            for (hertz, quality) in [(700., 0.7), (5200., 1.5), (14_700., 1.5)] {
                let mut shape = Shape::<1>::default();
                shape.set(0, pass, hertz, quality, 48000.);
                let mut filters = Filters::<1>::default();
                let (mut state, mut before, mut after) = (1, 0., 0.);
                for _ in 0..1 << 20 {
                    let x = white(&mut state);
                    let [y] = filters.next(&shape, [x]);
                    before += f64::from(x * x);
                    after += f64::from(y * y);
                }
                let ratio = after / before / power(pass, hertz, quality, 48000.);
                assert!((ratio - 1.).abs() < 0.02, "{pass:?} {hertz}: {ratio}");
            }
        }
    }
}
