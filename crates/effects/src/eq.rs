//! Match each analogue pole and zero at z = exp(s), then correct the smooth
//! error from the periodic images with one more minimum-phase section.
//! Both sections use trapezoidal state-variable filters (TPT). Interpolating
//! their state transition matrices preserves contractivity during a sweep.

use crate::{Dsp, Effect, Frame, Ramp, Settings, db, flush, sample_rate_or_default};
use std::f64::consts::{FRAC_1_SQRT_2, PI, TAU};

/// Analogue: l + b*s + h*s². Digital: the same polynomial in j*tan(w/2),
/// times cos²(w/2) and a common unit delay.
#[derive(Clone, Copy)]
struct Poly {
    l: f64,
    b: f64,
    h: f64,
}

impl Poly {
    fn resonator(w: f64, q: f64) -> Self {
        Self {
            l: w * w,
            b: w / q,
            h: 1.,
        }
    }
    fn analog(self, w: f64) -> f64 {
        (self.l - self.h * w * w).powi(2) + (self.b * w).powi(2)
    }
    fn power(self, x: f64) -> f64 {
        (self.l * (1. - x) - self.h * x).powi(2) + self.b * self.b * x * (1. - x)
    }
    fn matched(self) -> Self {
        if self.h == 0. {
            return Self {
                l: self.l,
                b: 2. * self.l,
                h: self.l,
            };
        }
        if self.l == 0. {
            return Self {
                l: 0.,
                b: 0.,
                h: 4.,
            };
        }
        let a = self.b * 0.5;
        let d = self.l - a * a;
        // A shelf can have its resonance beyond Nyquist. Don't fold it back.
        if d >= PI * PI {
            return Self {
                l: self.l,
                b: 2. * self.l,
                h: self.l,
            };
        }
        let sum = if d >= 0. {
            2. * (-a).exp() * d.sqrt().cos()
        } else {
            (-a + (-d).sqrt()).exp() + (-a - (-d).sqrt()).exp()
        };
        let product = (-2. * a).exp();
        let scale = self.l / (1. - sum + product);
        Self {
            l: self.l,
            b: 2. * (1. - product) * scale,
            h: (1. + sum + product) * scale,
        }
    }

    // Spectral factor of 1 + a*x + b*x², x = sin²(w/2). Reject near
    // cancellations with a spurious resonance from an ill-conditioned fit.
    fn factor(a: f64, b: f64) -> Option<Self> {
        let h = (1. + a + b).sqrt();
        let band = (a + 2. + 2. * h).sqrt();
        if (0.001..100.).contains(&h) && band > 0.05 * h.sqrt() {
            Some(Self { l: 1., b: band, h })
        } else {
            None
        }
    }
}

#[derive(Clone, Copy)]
struct Filter {
    num: Poly,
    den: Poly,
}
impl Filter {
    fn power(self, x: f64) -> f64 {
        self.num.power(x) / self.den.power(x)
    }
    fn pair(self) -> [Self; 2] {
        let main = Self {
            num: self.num.matched(),
            den: self.den.matched(),
        };
        // Solve (1+a*x+b*x²)/(1+c*x+d*x²) = residual power at four
        // frequencies, clustered near Nyquist where the error grows fastest.
        let mut matrix = [0.4_f64, 0.82, 0.975, 1.].map(|x| {
            let w = 2. * x.sqrt().asin();
            let y = self.num.analog(w) / self.den.analog(w) / main.power(x);
            [1., x, -y, -y * x, (y - 1.) / x]
        });
        let nyquist = 1. + matrix[3][4];
        for i in 0..4 {
            let pivot = matrix[i][i];
            if pivot.abs() < 1e-12 {
                break;
            }
            for entry in &mut matrix[i][i..] {
                *entry /= pivot;
            }
            for j in 0..4 {
                if j == i {
                    continue;
                }
                let scale = matrix[j][i];
                for k in i..5 {
                    matrix[j][k] -= scale * matrix[i][k];
                }
            }
            if i == 3 {
                let [a, b, c, d] = matrix.map(|row| row[4]);
                if let (Some(num), Some(den)) = (Poly::factor(a, b), Poly::factor(c, d)) {
                    return [main, Self { num, den }];
                }
            }
        }
        // A first order correction still matches both endpoints.
        let h = nyquist.sqrt();
        [
            main,
            Self {
                num: Poly {
                    l: 1.,
                    b: 1. + h,
                    h,
                },
                den: Poly {
                    l: 1.,
                    b: 2.,
                    h: 1.,
                },
            },
        ]
    }

    fn coefficients(self) -> [f64; 6] {
        let Poly { l, b, h } = self.den;
        let g = (l * h).sqrt();
        let sum = l + b + h;
        let a = h / sum;
        let c = g / sum;
        let d = l / sum;
        let high = self.num.h / h;
        let band = (self.num.b - high * b) / g;
        let low = self.num.l / l - high;
        // Fold the high, band and low mixes into the output row.
        let feed = band * c + low * d;
        [
            2. * a - 1.,
            2. * c,
            2. * d,
            high + feed,
            band * a + low * c,
            low - feed,
        ]
    }
}

fn design(i: usize, v: &[f64], rate: f64, mut visit: impl FnMut(Filter)) {
    if v[0] == 0. {
        return;
    }
    let w = (TAU * v[1] / rate).min(PI * 0.999);
    let q = v[3];
    if i == 0 || i == 7 {
        let n = 1usize << v[2] as usize;
        for k in 0..n {
            // Butterworth pole angles at default Q. Resonance adjusts the
            // outer pair only, so even a 48 dB/oct cut can use high Q.
            let angle = (2 * k + 1) as f64 * PI / (4 * n) as f64;
            let resonance = if k == 0 { q / FRAC_1_SQRT_2 } else { 1. };
            let den = Poly::resonator(w, resonance / (2. * angle.sin()));
            let num = if i == 0 {
                Poly {
                    l: 0.,
                    b: 0.,
                    h: 1.,
                }
            } else {
                Poly {
                    l: w * w,
                    b: 0.,
                    h: 0.,
                }
            };
            for f in (Filter { num, den }).pair() {
                visit(f);
            }
        }
    } else if v[2] != 0. {
        let a = db(v[2] * 0.5);
        let (num, den) = match i {
            1 | 6 => {
                let shift = if i == 1 { a.sqrt() } else { 1. / a.sqrt() };
                let num = Poly::resonator(w * shift, q);
                (num, Poly::resonator(w / shift, q))
            }
            _ => (Poly::resonator(w, q / a), Poly::resonator(w, q * a)),
        };
        let [mut main, correction] = (Filter { num, den }).pair();
        // Keep the high shelf's gain in its output row. Ramping a separate
        // multiplier would also boost the bass partway through a sweep.
        if i == 6 {
            main.num.l *= a * a;
            main.num.b *= a * a;
            main.num.h *= a * a;
        }
        visit(main);
        visit(correction);
    }
}

/// Magnitude of the actual cascade in dB, including output gain.
pub fn eq_response(values: &dyn Fn(u16) -> f64, sample_rate: f64, hertz: f64) -> f64 {
    let rate = sample_rate_or_default(sample_rate);
    let x = (PI * hertz.clamp(0., rate * 0.5) / rate).sin().powi(2);
    let mut power = 1.;
    for (i, params) in Effect::Eq
        .parameters()
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
    {
        let v: [f64; 4] = std::array::from_fn(|j| params[j].clamp(values(params[j].id)));
        design(i, &v, rate, |filter| power *= filter.power(x));
    }
    10. * power.max(1e-60).log10() + Effect::Eq.parameters()[32].clamp(values(0))
}

const IDENTITY: [f64; 6] = [0., 0., 1., 1., 0., 0.];

#[derive(Default)]
struct Section {
    coeff: Ramp<6>,
    state: [Frame; 2],
}

impl Section {
    fn tick(&mut self, mut x: Frame) -> Frame {
        let &[a, c, d, m, n, p] = self.coeff.next();
        for (sample, [s, t]) in x.iter_mut().zip(&mut self.state) {
            let input = *sample;
            *sample = p.mul_add(*t, n.mul_add(*s, m * input));
            let diff = input - *t;
            let band = a.mul_add(*s, c * diff);
            *t = c.mul_add(*s, d.mul_add(diff, *t));
            *s = band;
        }
        x
    }
}

#[derive(Default)]
pub(super) struct Eq {
    sections: [Section; 28],
    active: u32,
    retiring: u32,
    phase: u8,
    volume: Ramp<1>,
    last: [[f64; 4]; 8],
}

impl Dsp for Eq {
    fn at_rest(&self) -> bool {
        self.sections.iter().all(|s| s.state == [[0.; 2]; 2])
    }
    fn reset(&mut self) {
        *self = Self::default();
    }
    fn configure(&mut self, v: &[f64], s: Settings) {
        let volume = db(v[32]);
        for (i, params) in v.as_chunks::<4>().0.iter().enumerate() {
            if s.glide != 0 && self.last[i] == *params {
                continue;
            }
            self.last[i].copy_from_slice(params);
            let mut index = if i == 0 { 0 } else { 6 + i * 2 };
            let end = index + if i == 0 || i == 7 { 8 } else { 2 };
            design(i, params, s.rate, |f| {
                let section = &mut self.sections[index];
                if self.active & (1 << index) == 0 {
                    section.coeff.set(IDENTITY, 0);
                }
                section.coeff.set(f.coefficients(), s.glide);
                self.retiring &= !(1 << index);
                self.active |= 1 << index;
                index += 1;
            });
            for j in index..end {
                if self.active & (1 << j) != 0 {
                    self.retiring |= 1 << j;
                    self.sections[j].coeff.set(IDENTITY, s.glide);
                }
            }
        }
        self.volume.set([volume], s.glide);
    }
    fn tick(&mut self, mut x: Frame) -> Frame {
        // f64 state has ample headroom below the -600 dB cutoff. Scrub
        // one section per sample so the hot loop stays vectorizable.
        let index = self.phase as usize;
        self.phase = (self.phase + 1) % 28;
        if self.active & (1 << index) != 0 {
            for s in self.sections[index].state.iter_mut().flatten() {
                *s = flush(*s);
            }
        }
        let mut active = self.active;
        while active != 0 {
            let i = active.trailing_zeros() as usize;
            active &= active - 1;
            let f = &mut self.sections[i];
            x = f.tick(x);
            if self.retiring & (1 << i) != 0 && f.coeff.left == 0 {
                self.retiring &= !(1 << i);
                self.active &= !(1 << i);
                f.state = [[0.; 2]; 2];
            }
        }
        let gain = self.volume.next()[0];
        [x[0] * gain, x[1] * gain]
    }
}
