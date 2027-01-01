//! From the knobs of a band to its filters.
//!
//! Match each analogue pole and zero at z = exp(s), then correct the smooth error from the
//! periodic images with one more minimum-phase section.

use super::section::{FLAT, Filter, Poly, poly};
use crate::db;
use std::f64::consts::{FRAC_1_SQRT_2, PI, TAU};

/// What a band does. The numbers are in songs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EqType {
    Bell = 0,
    LowShelf = 1,
    HighShelf = 2,
    LowCut = 3,
    HighCut = 4,
    Notch = 5,
    Tilt = 6,
}
use EqType::*;

impl EqType {
    pub const ALL: [Self; 7] = [Bell, LowShelf, HighShelf, LowCut, HighCut, Notch, Tilt];

    /// From the value of the knob, which is always one of its items.
    pub fn of(value: f64) -> Self {
        Self::ALL[(value as usize).min(Self::ALL.len() - 1)]
    }
    pub fn is_cut(self) -> bool {
        matches!(self, LowCut | HighCut)
    }
    pub fn has_gain(self) -> bool {
        !matches!(self, LowCut | HighCut | Notch)
    }
    /// A Gain or a Range in dB as far as this type can go.
    pub fn limited(self, db: f64) -> f64 {
        let most = if self == Tilt { MOST_TILT } else { MOST };
        db.clamp(-most, most)
    }
    /// Whether it can follow the sound with a Range.
    pub fn can_move(self) -> bool {
        matches!(self, Bell | LowShelf | HighShelf)
    }
    /// The Q that somebody expects who has just chosen this type. With the Q of a narrow bell,
    /// a cut or a shelf has a peak of 18 dB.
    pub fn usual_q(self) -> f64 {
        match self {
            Bell | Tilt => 1.,
            Notch => 10.,
            LowShelf | HighShelf | LowCut | HighCut => FRAC_1_SQRT_2,
        }
    }
}

/// What a band works on. The numbers are in songs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EqChannels {
    Stereo = 0,
    Left = 1,
    Right = 2,
    Mid = 3,
    Side = 4,
}

impl EqChannels {
    pub const ALL: [Self; 5] = [Self::Stereo, Self::Left, Self::Right, Self::Mid, Self::Side];
    pub fn of(value: f64) -> Self {
        Self::ALL[(value as usize).min(Self::ALL.len() - 1)]
    }
}

/// What cannot glide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Shape {
    pub kind: EqType,
    /// 1 to 8 for a cut, else 0.
    pub poles: usize,
    pub channels: EqChannels,
}

impl Shape {
    fn pairs(self) -> usize {
        self.poles.div_ceil(2).max(1)
    }
    /// These cost the ears nothing and are played before all other bands.
    pub fn is_front(self) -> bool {
        self.channels == EqChannels::Stereo && !self.kind.has_gain()
    }
}

/// Bells and shelves reach this with Amount and Range. A tilt is a shelf with twice the gain.
pub(super) const MOST: f64 = 30.;
const MOST_TILT: f64 = 12.;
/// With more, a shelf has peaks and holes of many times its gain.
const MOST_SHELF_Q: f64 = 2.;

/// The poles, zeros and the factor of pair `k`, as an analogue filter.
fn analogue(shape: Shape, k: usize, w: f64, q: f64, gain: f64) -> (Poly, Poly, f64) {
    let shelf = |shift: f64, q: f64| {
        let q = q.min(MOST_SHELF_Q);
        (Poly::resonator(w * shift, q), Poly::resonator(w / shift, q))
    };
    match shape.kind {
        Bell => {
            let a = db(gain * 0.5);
            (Poly::resonator(w, q / a), Poly::resonator(w, q * a), 1.)
        }
        LowShelf => {
            let (num, den) = shelf(db(gain * 0.5).sqrt(), q);
            (num, den, 1.)
        }
        HighShelf => {
            let a = db(gain * 0.5);
            let (num, den) = shelf(1. / a.sqrt(), q);
            (num, den, a * a)
        }
        Tilt => {
            let a = db(Tilt.limited(gain));
            let (num, den) = shelf(1. / a.sqrt(), 0.5);
            (num, den, a)
        }
        Notch => (poly(w * w, 0., 1.), Poly::resonator(w, q), 1.),
        // The pole that an odd slope has more than its pairs.
        LowCut if k == shape.poles / 2 => (poly(0., 1., 0.), poly(w, 1., 0.), 1.),
        HighCut if k == shape.poles / 2 => (poly(w, 0., 0.), poly(w, 1., 0.), 1.),
        LowCut | HighCut => {
            // Butterworth pole angles at default Q. Resonance adjusts the
            // outer pair only, so even a 48 dB/oct cut can use high Q.
            let angle = (2 * k + 1) as f64 * PI / (2 * shape.poles) as f64;
            let resonance = if k == 0 { q / FRAC_1_SQRT_2 } else { 1. };
            let den = Poly::resonator(w, resonance / (2. * angle.sin()));
            let num = match shape.kind {
                LowCut => poly(0., 0., 1.),
                _ => poly(w * w, 0., 0.),
            };
            (num, den, 1.)
        }
    }
}

fn matched(p: Poly) -> Poly {
    if p.h == 0. {
        return poly(p.l, 2. * p.l, p.l);
    }
    if p.l == 0. {
        return poly(0., 0., 4.);
    }
    let a = p.b * 0.5;
    let d = p.l - a * a;
    // A shelf can have its resonance beyond Nyquist. Don't fold it back.
    if d >= PI * PI {
        return poly(p.l, 2. * p.l, p.l);
    }
    let sum = if d >= 0. {
        2. * (-a).exp() * d.sqrt().cos()
    } else {
        (-a + (-d).sqrt()).exp() + (-a - (-d).sqrt()).exp()
    };
    let product = (-2. * a).exp();
    let scale = p.l / (1. - sum + product);
    poly(
        p.l,
        2. * (1. - product) * scale,
        (1. + sum + product) * scale,
    )
}

/// The poles and zeros at z = exp(s).
fn digital(num: Poly, den: Poly) -> Filter {
    if den.h != 0. {
        return Filter {
            num: matched(num),
            den: matched(den),
        };
    }
    // One pole. Another one and a zero at z = -1 cancel each other.
    let pole = (-den.l).exp();
    let rest = 1. - pole;
    Filter {
        num: match num.l {
            0. => poly(0., 2. * rest / den.l, 2. * rest / den.l),
            _ => poly(rest, 2. * rest, rest),
        },
        den: poly(rest, 2., 1. + pole),
    }
}

/// The spectral factor of 1 + a*x + b*x², x = sin²(w/2). Reject near
/// cancellations with a spurious resonance from an ill-conditioned fit.
fn factor(a: f64, b: f64) -> Option<Poly> {
    let h = (1. + a + b).sqrt();
    let band = (a + 2. + 2. * h).sqrt();
    let is_good = (0.001..100.).contains(&h) && band > 0.05 * h.sqrt();
    is_good.then_some(poly(1., band, h))
}

/// Solve (1+a*x+b*x²)/(1+c*x+d*x²) = `power` at four places. Each row begins with 1.
fn fit(places: [(f64, f64); 4]) -> Option<Filter> {
    let mut rows = places.map(|(x, y)| [1., x, -y, -y * x, (y - 1.) / x]);
    for i in 0..4 {
        // Without an exchange of rows, because the filters of old songs keep their bits.
        let pivot = rows[i][i];
        if pivot.abs() < 1e-12 {
            return None;
        }
        for entry in &mut rows[i][i..] {
            *entry /= pivot;
        }
        for j in (0..4).filter(|j| *j != i) {
            let scale = rows[j][i];
            for k in i..5 {
                rows[j][k] -= scale * rows[i][k];
            }
        }
    }
    let [a, b, c, d] = rows.map(|row| row[4]);
    Some(Filter {
        num: factor(a, b)?,
        den: factor(c, d)?,
    })
}

/// Frequencies where the filters are compared with the analogue ones, as sin²(w/2) and w.
/// They hold for every sample rate.
pub(super) struct Places {
    /// Clustered near Nyquist where the error grows fastest.
    fit: [(f64, f64); 4],
    test: [(f64, f64); 8],
}

impl Default for Places {
    fn default() -> Self {
        let place = |w: f64| ((w * 0.5).sin().powi(2), w);
        Self {
            fit: [0.4_f64, 0.82, 0.975, 1.].map(|x| (x, 2. * x.sqrt().asin())),
            // Up to 0.93 of Nyquist.
            test: std::array::from_fn(|i| place(PI * (i + 1) as f64 / 8.6)),
        }
    }
}

/// 0.05 dB, as a ratio of powers.
const GOOD: f64 = 1.0116;

/// Two sections whose power follows num/den at all frequencies up to Nyquist.
fn follow(places: &Places, num: Poly, den: Poly, factor: f64, w: f64) -> [Filter; 2] {
    let wanted = |w: f64| num.analog(w) / den.analog(w);
    let main = digital(num, den);
    // Keep the gain of a high shelf in its output row. A glide of a separate
    // multiplier would also boost the bass partway through a sweep.
    let louder = |filter: Filter| Filter {
        num: filter.num.times(factor),
        ..filter
    };
    let missing = places.fit.map(|(x, w)| (x, wanted(w) / main.power(x)));
    if let Some(correction) = fit(missing) {
        return [louder(main), correction];
    }
    // A first order correction still matches both endpoints.
    let h = missing[3].1.sqrt();
    let correction = Filter {
        num: poly(1., 1. + h, h),
        den: FLAT.den,
    };
    // How far off a filter is at the worst place, as a ratio above 1. More than `stop` is of
    // no interest.
    let off = |power: &dyn Fn(f64) -> f64, stop: f64| {
        let mut worst = 1_f64;
        for (x, w) in places.test {
            let ratio = power(x) / wanted(w);
            worst = worst.max(ratio).max(1. / ratio);
            if worst > stop {
                break;
            }
        }
        worst
    };
    let mut least = off(&|x| main.power(x) * correction.power(x), f64::MAX);
    let mut best = [louder(main), correction];
    if least < GOOD {
        return best;
    }
    // Shelves with a resonance near the top. One section that is fitted to the analogue
    // filter itself is often better.
    let bottom = wanted(1e-9);
    let [first, second, third, _] = places.fit.map(|place| place.1);
    for ways in [
        [w / 2., w, 0.9 * PI, PI],
        [w / 1.5, w, 0.93 * PI, PI],
        [w / 3., w / 1.4, (1.2 * w).min(0.93 * PI), PI],
        [first, second, third, PI],
    ] {
        let place = |w: f64| ((w / 2.).sin().powi(2), wanted(w) / bottom);
        let Some(mut direct) = fit(ways.map(place)) else {
            continue;
        };
        direct.num = direct.num.times(bottom.sqrt());
        let error = off(&|x| direct.power(x), least);
        if error < least {
            least = error;
            best = [louder(direct), FLAT];
        }
    }
    best
}

/// In radians for each frame.
pub(super) fn angle(hz: f64, rate: f64) -> f64 {
    (TAU * hz / rate).min(PI * 0.999)
}

/// The filters of a band, at most eight. `w` in radians for each frame, `gain` in dB.
pub(super) fn filters(
    places: &Places,
    shape: Shape,
    w: f64,
    q: f64,
    gain: f64,
) -> impl Iterator<Item = Filter> {
    (0..shape.pairs()).flat_map(move |k| {
        let (num, den, factor) = analogue(shape, k, w, q, gain);
        follow(places, num, den, factor, w)
    })
}

/// How much power the analogue filters of a band let through, at a multiple of its frequency.
pub(super) fn power(shape: Shape, q: f64, gain: f64) -> impl Fn(f64) -> f64 {
    let pairs: [_; 4] =
        std::array::from_fn(|k| (k < shape.pairs()).then(|| analogue(shape, k, 1., q, gain)));
    move |w| {
        let pairs = pairs.iter().flatten();
        let power = |(num, den, factor): &(Poly, Poly, f64)| {
            factor * factor * num.analog(w) / den.analog(w)
        };
        pairs.map(power).product()
    }
}
