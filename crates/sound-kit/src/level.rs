//! How loud something is: the envelope of a wave without its ripple, the largest value of the
//! last moments, decibels without the system's mathematics, and loudness as people hear it.

use crate::voice::Frame;
use std::f64::consts::{FRAC_1_SQRT_2, LN_2, LOG2_10, PI};

/// To 3e-7 dB of a power. Only for positive, normal numbers.
#[inline]
pub fn log2(x: f64) -> f64 {
    const C: [f64; 8] = [
        1.4426949948930465,
        -0.7213529313629774,
        0.48091670800016884,
        -0.3602251824607811,
        0.28728888237578487,
        -0.24927182207954415,
        0.23265257880768753,
        -0.14275973432811184,
    ];
    let root = FRAC_1_SQRT_2.to_bits() as i64;
    let whole = (x.to_bits() as i64 - root) >> 52;
    let t = f64::from_bits((x.to_bits() as i64 - (whole << 52)) as u64) - 1.;
    let q = t * t;
    let low = (C[1] * t + C[0]) + q * (C[3] * t + C[2]);
    let high = (C[5] * t + C[4]) + q * (C[7] * t + C[6]);
    whole as f64 + t * (q * q * high + low)
}

/// To 1e-6 dB of an amplitude, and cheaper than `octaves`. Exactly 1 at 0. For ±1000.
#[inline]
pub fn exp2(x: f64) -> f64 {
    // Adding 1.5 * 2^52 rounds on every processor. `round` is a call on most.
    const ROUND: f64 = 6755399441055744.;
    let whole = (x + ROUND) - ROUND;
    let t = (x - whole) * LN_2;
    let power = f64::from_bits(((1023. + whole) as i64 as u64) << 52);
    let q = t * t;
    let low = 1. + t + q * (0.5 + t * (1. / 6.));
    let high = 1. / 24. + t * (1. / 120. + t * (1. / 720.));
    power * (q * q * high + low)
}

/// Decibels of a power.
#[inline]
pub fn power_db(power: f64) -> f64 {
    10. / LOG2_10 * log2(power)
}

/// The factor for an amplitude.
#[inline]
pub fn db_gain(db: f64) -> f64 {
    exp2(db * (LOG2_10 / 20.))
}

/// The largest value of the last moments: at least as many frames as asked for, and at most 16
/// more. It falls in steps, so nothing that is heard may follow it directly.
pub struct SlidingMax {
    /// Maxima of 16 frames and the number of those 16, falling.
    ring: Box<[(u32, f64)]>,
    first: usize,
    len: usize,
    now: u32,
    count: u32,
    newest: f64,
    oldest: f64,
    window: u32,
}

const PART: usize = 16;

impl SlidingMax {
    /// Room for `most` frames.
    pub fn new(most: usize) -> Self {
        Self {
            ring: vec![(0, 0.); most.div_ceil(PART) + 2].into(),
            first: 0,
            len: 0,
            now: 0,
            count: 0,
            newest: 0.,
            oldest: 0.,
            window: most.div_ceil(PART) as u32,
        }
    }

    /// Looks this many frames back from now on.
    pub fn look(&mut self, frames: usize) {
        self.window = (frames.div_ceil(PART) as u32).min(self.ring.len() as u32 - 2);
    }

    /// The largest value with this one, for values from 0.
    #[inline]
    pub fn push(&mut self, x: f64) -> f64 {
        self.newest = if x > self.newest { x } else { self.newest };
        let largest = self.largest();
        self.count += 1;
        if self.count == PART as u32 {
            self.close();
        }
        largest
    }

    #[inline]
    pub fn largest(&self) -> f64 {
        if self.newest > self.oldest {
            self.newest
        } else {
            self.oldest
        }
    }

    #[inline(never)]
    fn close(&mut self) {
        let n = self.ring.len();
        let place = |i: usize| if i >= n { i - n } else { i };
        // From the first one that the new one covers they all go. They fall, so a few halvings
        // find it. One by one it would be a thousand steps behind a note that has died away.
        let covers = |i: usize| self.ring[place(self.first + i)].1 <= self.newest;
        let mut kept = self.len;
        if kept > 0 && covers(kept - 1) {
            let mut low = 0;
            while low < kept {
                let middle = (low + kept) / 2;
                if covers(middle) {
                    kept = middle;
                } else {
                    low = middle + 1;
                }
            }
        }
        self.ring[place(self.first + kept)] = (self.now, self.newest);
        self.len = kept + 1;
        self.now = self.now.wrapping_add(1);
        while self.now.wrapping_sub(self.ring[self.first].0) > self.window && self.len > 0 {
            self.first = place(self.first + 1);
            self.len -= 1;
        }
        self.oldest = if self.len > 0 {
            self.ring[self.first].1
        } else {
            0.
        };
        self.count = 0;
        self.newest = 0.;
    }

    /// Forgets everything, in place.
    pub fn clear(&mut self) {
        (self.first, self.len, self.count) = (0, 0, 0);
        (self.newest, self.oldest) = (0., 0.);
    }

    /// Knows the same as another one with as much room.
    pub fn copy_from(&mut self, other: &Self) {
        let n = self.ring.len();
        for i in 0..other.len {
            self.ring[i] = other.ring[(other.first + i) % n];
        }
        self.first = 0;
        (self.len, self.now, self.count) = (other.len, other.now, other.count);
        (self.newest, self.oldest) = (other.newest, other.oldest);
        self.window = other.window;
    }
}

/// The square of the envelope of both channels, without the ripple that a wave itself has.
///
/// Two chains of allpasses turn the sound by 90 degrees against each other, so the sum of
/// their squares stands still for a sine. The chains are a half-band filter with a passband
/// from 20 Hz to that much below half of the rate, moved by a quarter of the rate. After
/// R. A. Valenzuela and A. G. Constantinides, "Digital signal processing schemes for efficient
/// interpolation and decimation", 1983.
pub struct Quadrature {
    /// Coefficients of a pair: twice that of the second chain, then of the first.
    pairs: Box<[[f64; 4]]>,
    state: Box<[[[f64; 4]; 2]]>,
    late: Frame,
    count: u32,
}

/// From here on a state counts as silence.
const FLOOR: f64 = 1e-30;

impl Quadrature {
    pub fn new(rate: f64) -> Self {
        let n = if rate < 60000. {
            8
        } else if rate < 120000. {
            10
        } else {
            12
        };
        let all = half_band(n, 20. / rate);
        let pairs: Box<[_]> = (all.as_chunks::<2>().0.iter())
            .map(|&[first, second]| [second, second, first, first])
            .collect();
        Self {
            state: vec![[[0.; 4]; 2]; pairs.len() + 1].into(),
            pairs,
            late: [0.; 2],
            count: 0,
        }
    }

    #[inline]
    pub fn push(&mut self, x: Frame) -> Frame {
        let turn = (self.count & 1) as usize;
        self.count = self.count.wrapping_add(1);
        if self.count.is_multiple_of(64) {
            self.settle();
        }
        let mut v = [x[0], x[1], x[0], x[1]];
        for (i, c) in self.pairs.iter().enumerate() {
            let back = self.state[i + 1][turn];
            let old = std::mem::replace(&mut self.state[i][turn], v);
            for j in 0..4 {
                v[j] = c[j] * (v[j] + back[j]) - old[j];
            }
        }
        self.state[self.pairs.len()][turn] = v;
        let late = std::mem::replace(&mut self.late, [v[0], v[1]]);
        [
            late[0] * late[0] + v[2] * v[2],
            late[1] * late[1] + v[3] * v[3],
        ]
    }

    /// Between two of these no state gets from the floor to the numbers that are slow.
    #[inline(never)]
    fn settle(&mut self) {
        for v in self.state.as_flattened_mut().as_flattened_mut() {
            if v.abs() < FLOOR {
                *v = 0.;
            }
        }
    }

    pub fn is_silent(&self) -> bool {
        self.late == [0.; 2]
            && self
                .state
                .as_flattened()
                .as_flattened()
                .iter()
                .all(|v| *v == 0.)
    }

    pub fn clear(&mut self) {
        self.state.fill([[0.; 4]; 2]);
        self.late = [0.; 2];
        self.count = 0;
    }
}

/// Coefficients of an elliptic half-band filter from two chains of allpasses, in turn for the
/// one and the other. `edge` is the width of the transition around a quarter of the rate, as a
/// part of the rate.
fn half_band(n: usize, edge: f64) -> Vec<f64> {
    let k = ((1. - 4. * edge) * PI / 4.).tan().powi(2);
    let root = (1. - k * k).powf(0.25);
    let e = 0.5 * (1. - root) / (1. + root);
    let q = e + 2. * e.powi(5) + 15. * e.powi(9) + 150. * e.powi(13);
    let order = (2 * n + 1) as f64;
    let coefficient = |c: usize| {
        let c = c as f64;
        let (mut above, mut below) = (0., 0.5);
        for i in 0..12 {
            let sign = if i % 2 == 0 { 1. } else { -1. };
            let odd = (2 * i + 1) as f64;
            above += sign * q.powi(i * (i + 1)) * (odd * c * PI / order).sin();
            if i > 0 {
                below += sign * q.powi(i * i) * (2. * i as f64 * c * PI / order).cos();
            }
        }
        let w = (q.powf(0.25) * above / below).powi(2);
        let r = ((1. - w * k) * (1. - w / k)).sqrt() / (1. + w);
        (1. - r) / (1. + r)
    };
    (1..=n).map(coefficient).collect()
}

/// The K weighting of ITU-R BS.1770 for one channel, at every rate.
#[derive(Clone, Copy)]
pub struct KFilter {
    shelf: Biquad,
    high_pass: Biquad,
    count: u8,
}

#[derive(Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    state: [f64; 2],
}

impl Biquad {
    #[inline]
    fn push(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.state[0];
        self.state[0] = self.b[1] * x - self.a[0] * y + self.state[1];
        self.state[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

impl KFilter {
    /// The standard gives its numbers for 48 kHz only. These are the analogue ones behind them,
    /// which lead to the same at 48 kHz.
    pub fn new(rate: f64) -> Self {
        let poles = |hz: f64, q: f64| {
            let k = (PI * hz / rate).tan();
            let a0 = 1. + k / q + k * k;
            let a = [2. * (k * k - 1.) / a0, (1. - k / q + k * k) / a0];
            (k, a0, a)
        };
        let q = 0.7071752369554196;
        let (k, a0, a) = poles(1681.974450955533, q);
        let v = 10f64.powf(3.999843853973347 / 20.);
        let b = v.powf(0.4996667741545416);
        let shelf = Biquad {
            b: [
                (v + b * k / q + k * k) / a0,
                2. * (k * k - v) / a0,
                (v - b * k / q + k * k) / a0,
            ],
            a,
            state: [0.; 2],
        };
        let high_pass = Biquad {
            b: [1., -2., 1.],
            a: poles(38.13547087602444, 0.5003270373238773).2,
            state: [0.; 2],
        };
        Self {
            shelf,
            high_pass,
            count: 0,
        }
    }

    #[inline]
    pub fn push(&mut self, x: f64) -> f64 {
        self.count = self.count.wrapping_add(1);
        if self.count == 0 {
            self.settle();
        }
        self.high_pass.push(self.shelf.push(x))
    }

    /// Lets what is too quiet to matter become silence. Most processors are slow with the tiny
    /// numbers behind it.
    fn settle(&mut self) {
        for v in self.shelf.state.iter_mut().chain(&mut self.high_pass.state) {
            if v.abs() < FLOOR {
                *v = 0.;
            }
        }
    }

    pub fn is_silent(&self) -> bool {
        self.shelf.state == [0.; 2] && self.high_pass.state == [0.; 2]
    }

    pub fn clear(&mut self) {
        self.shelf.state = [0.; 2];
        self.high_pass.state = [0.; 2];
    }
}

/// Of the sum of the K-weighted mean squares of both channels.
pub fn lufs(energy: f64) -> f64 {
    -0.691 + 10. * energy.log10()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    const RATES: [f64; 6] = [44100., 48000., 88200., 96000., 176400., 192000.];

    #[test]
    fn decibels_there_and_back_need_no_system() {
        for i in -6000..=6000 {
            let x = f64::from(i) * 0.0131 + 0.003;
            let power = x.exp2();
            assert!((power_db(power) - 10. * power.log10()).abs() < 1e-6, "{x}");
            let off = 20. * (exp2(x) / power).log10();
            assert!(off.abs() < 1.5e-6, "{x}: {off} dB");
        }
        assert_eq!([exp2(0.), exp2(-3.), db_gain(0.)], [1., 0.125, 1.]);
        assert!((db_gain(-6.) - 10f64.powf(-0.3)).abs() < 1e-7);
    }

    #[test]
    fn the_envelope_of_a_sine_has_no_ripple() {
        for rate in RATES {
            for hz in [
                20.,
                23.,
                31.,
                50.,
                97.,
                440.,
                3000.,
                11000.,
                rate / 2. - 21.,
            ] {
                let mut envelope = Quadrature::new(rate);
                let (mut low, mut high) = (f64::MAX, 0f64);
                for i in 0..(rate * 1.2) as usize {
                    let x = (TAU * hz * i as f64 / rate).sin();
                    let [e, half] = envelope.push([x, 0.5 * x]);
                    assert!((half - 0.25 * e).abs() < 1e-12);
                    if i as f64 > rate {
                        (low, high) = (low.min(e), high.max(e));
                    }
                }
                let [low, high] = [low, high].map(|e| 10. * e.log10());
                assert!(high - low < 0.12, "{hz} Hz at {rate}: {low} to {high} dB");
                assert!(
                    low > -0.12 && high < 0.12,
                    "{hz} Hz at {rate}: {low} to {high}"
                );
            }
        }
    }

    #[test]
    fn an_envelope_becomes_silent_and_is_never_a_tiny_number() {
        let mut envelope = Quadrature::new(48000.);
        assert!(envelope.is_silent());
        for i in 0..4 * 48000 {
            let x = f64::from(u8::from(i < 100));
            envelope.push([x, -x]);
            let states = envelope.state.as_flattened().as_flattened();
            assert!(states.iter().all(|v| *v == 0. || v.abs() > 1e-200));
        }
        assert!(envelope.is_silent());
        envelope.push([1., 0.]);
        assert!(!envelope.is_silent());
        envelope.clear();
        assert!(envelope.is_silent());
    }

    #[test]
    fn the_sliding_maximum_never_forgets_early() {
        let mut seed = 77_u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            f64::from(seed >> 8)
        };
        for window in [1, 16, 47, 960] {
            // In between, hits that die away. Every other one covers only the end of the last.
            let dying = |i: usize| {
                let hit = [1e60, 5e58][i / 700 % 2];
                hit * (-((i % 700) as f64) / 200.).exp()
            };
            let value = |i: usize| {
                if (i / 5000).is_multiple_of(2) {
                    noise().powi(9)
                } else {
                    dying(i)
                }
            };
            let values: Vec<f64> = (0..20000).map(value).collect();
            let mut sliding = SlidingMax::new(2000);
            sliding.look(window);
            let mut copy = SlidingMax::new(2000);
            for i in 0..values.len() {
                if i == 9001 {
                    copy.copy_from(&sliding);
                }
                let found = sliding.push(values[i]);
                assert_eq!(found, sliding.largest().max(found));
                let largest = |frames: usize| {
                    let from = (i + 1).saturating_sub(frames);
                    values[from..=i].iter().fold(0., |a: f64, b| a.max(*b))
                };
                assert!(found >= largest(window + 1), "{window} at {i}");
                assert!(found <= largest(window + 32), "{window} at {i}");
                if i >= 9001 {
                    assert_eq!(copy.push(values[i]), found);
                }
            }
            sliding.clear();
            assert_eq!([sliding.largest(), sliding.push(3.)], [0., 3.]);
        }
    }

    #[test]
    fn the_weighting_of_a_sound_that_stops_has_no_tiny_numbers() {
        let mut filter = KFilter::new(48000.);
        for i in 0..2 * 48000 {
            filter.push(f64::from(u8::from(i < 4800)));
            let states = filter.shelf.state.iter().chain(&filter.high_pass.state);
            for v in states {
                assert!(*v == 0. || v.abs() > 1e-200, "{v:e} at {i}");
            }
        }
        assert!(filter.is_silent());
    }

    #[test]
    fn the_weighting_is_that_of_the_standard_at_every_rate() {
        let filter = KFilter::new(48000.);
        let table = [
            1.53512485958697,
            -2.69169618940638,
            1.19839281085285,
            -1.69065929318241,
            0.73248077421585,
            -1.99004745483398,
            0.99007225036621,
        ];
        let found = (filter.shelf.b.into_iter())
            .chain(filter.shelf.a)
            .chain(filter.high_pass.a);
        for (found, table) in found.zip(table) {
            assert!((found - table).abs() < 1e-13, "{found} {table}");
        }
        // A tone of 997 Hz with a peak of 0 dBFS in one channel is at -3.01 LUFS.
        for rate in RATES {
            let mut filter = KFilter::new(rate);
            let mut energy = 0.;
            let n = rate as usize;
            for i in 0..2 * n {
                let y = filter.push((TAU * 997. * i as f64 / rate).sin());
                energy += if i >= n { y * y } else { 0. };
            }
            let found = lufs(energy / n as f64);
            assert!((found + 3.01).abs() < 0.03, "{rate}: {found}");
        }
    }
}
