//! Filters as polynomials, and the sections that play them.
//!
//! A section is a trapezoidal state-variable filter (TPT). A straight line between the state
//! matrices of two of them stays contractive, so a filter can glide at any speed.

use crate::{Frame, flush};

/// Analogue: l + b*s + h*s². Digital: the same polynomial in j*tan(w/2),
/// times cos²(w/2) and a common unit delay.
#[derive(Clone, Copy, Debug)]
pub(super) struct Poly {
    pub l: f64,
    pub b: f64,
    pub h: f64,
}

pub(super) const fn poly(l: f64, b: f64, h: f64) -> Poly {
    Poly { l, b, h }
}

impl Poly {
    pub fn resonator(w: f64, q: f64) -> Self {
        poly(w * w, w / q, 1.)
    }
    /// The square of the magnitude at `w`, as an analogue filter.
    pub fn analog(self, w: f64) -> f64 {
        (self.l - self.h * w * w).powi(2) + (self.b * w).powi(2)
    }
    /// The same as a digital one, at x = sin²(w/2).
    pub fn power(self, x: f64) -> f64 {
        (self.l * (1. - x) - self.h * x).powi(2) + self.b * self.b * x * (1. - x)
    }
    pub fn times(self, factor: f64) -> Self {
        poly(self.l * factor, self.b * factor, self.h * factor)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Filter {
    pub num: Poly,
    pub den: Poly,
}

/// Lets everything through.
pub(super) const FLAT: Filter = Filter {
    num: poly(1., 2., 1.),
    den: poly(1., 2., 1.),
};

impl Filter {
    pub fn power(self, x: f64) -> f64 {
        self.num.power(x) / self.den.power(x)
    }

    /// Two rows of the state matrix as a, c, d, and the output row m, n, p.
    pub fn coefficients(self) -> [f64; 6] {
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

#[derive(Clone, Copy, Default)]
struct Section {
    now: [f64; 6],
    step: [f64; 6],
    target: [f64; 6],
    s: Frame,
    t: Frame,
}

/// a·b + c. Apple silicon does it at once, and each section waits for the one before it: this
/// is a third of the time of a band. Without hardware for it, `mul_add` is the call of a
/// function.
#[inline(always)]
fn mul_add(a: f64, b: f64, c: f64) -> f64 {
    if cfg!(any(target_arch = "aarch64", target_feature = "fma")) {
        a.mul_add(b, c)
    } else {
        a * b + c
    }
}

impl Section {
    #[inline(always)]
    fn tick(&mut self, x: Frame) -> Frame {
        let [a, c, d, m, n, p] = self.now;
        let (s, t) = (self.s, self.t);
        let lane = |i: usize| {
            let e = x[i] - t[i];
            let new_s = mul_add(a, s[i], c * e);
            let new_t = mul_add(c, s[i], mul_add(d, e, t[i]));
            let y = mul_add(m, x[i], mul_add(n, s[i], p * t[i]));
            (new_s, new_t, y)
        };
        let [l, r] = [lane(0), lane(1)];
        self.s = [l.0, r.0];
        self.t = [l.1, r.1];
        [l.2, r.2]
    }
}

/// Up to `N` sections in a row that glide together.
#[derive(Clone, Copy)]
pub(super) struct Row<const N: usize> {
    sections: [Section; N],
    count: usize,
    left: usize,
}

impl<const N: usize> Default for Row<N> {
    fn default() -> Self {
        Self {
            sections: [Section::default(); N],
            count: 0,
            left: 0,
        }
    }
}

impl<const N: usize> Row<N> {
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
    pub fn is_gliding(&self) -> bool {
        self.left != 0
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Goes to these filters in a straight line. A section that is new is there at once, so the
    /// first filters of a row need 0 frames.
    pub fn glide(&mut self, frames: usize, filters: impl IntoIterator<Item = Filter>) {
        let mut count = 0;
        for (section, filter) in self.sections.iter_mut().zip(filters) {
            if count >= self.count {
                *section = Section::default();
            }
            section.target = filter.coefficients();
            if frames == 0 || count >= self.count {
                section.now = section.target;
                section.step = [0.; 6];
            } else {
                section.step =
                    std::array::from_fn(|i| (section.target[i] - section.now[i]) / frames as f64);
            }
            count += 1;
        }
        self.count = count;
        self.left = frames;
    }

    #[inline(always)]
    pub fn tick(&mut self, mut x: Frame) -> Frame {
        let sections = &mut self.sections[..self.count];
        if self.left != 0 {
            self.left -= 1;
            for section in &mut *sections {
                if self.left == 0 {
                    section.now = section.target;
                } else {
                    for (now, step) in section.now.iter_mut().zip(section.step) {
                        *now += step;
                    }
                }
            }
        }
        for section in sections {
            x = section.tick(x);
        }
        x
    }

    /// An f64 has ample room below the -600 dB where a state counts as silence.
    pub fn flush(&mut self) {
        for section in &mut self.sections[..self.count] {
            section.s = section.s.map(flush);
            section.t = section.t.map(flush);
        }
    }
    pub fn is_silent(&self) -> bool {
        let mut sections = self.sections[..self.count].iter();
        sections.all(|section| section.s == [0.; 2] && section.t == [0.; 2])
    }
}
