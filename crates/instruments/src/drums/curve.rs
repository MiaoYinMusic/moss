//! The curve that makes a sound denser: x / √(1 + (g·x)²), where g is how hard it is pushed. Its
//! level is chosen so that a drum stays about as loud, whatever the drive.

use super::step::{FRAMES, Lane, Line};
use moss_sound_kit::settle;

/// So many times the sound goes into the curve.
pub fn push(drive: f64) -> f64 {
    crate::db(drive) - 1.
}

/// What is quiet gets louder by this.
pub fn lift(drive: f64) -> f64 {
    let push = push(drive) / 5.;
    (1. + push * push).sqrt()
}

/// How hard a sound is pushed, and how much louder it is behind that.
#[derive(Clone, Copy, Debug, Default)]
pub struct Push {
    push: Line,
    lift: Line,
}

/// The two numbers for [`plain`].
pub fn ends(drive: f64) -> [f32; 2] {
    [push(drive) as f32, lift(drive) as f32]
}

impl Push {
    pub fn still(drive: f64) -> Self {
        let [push, lift] = ends(drive).map(Line::still);
        Self { push, lift }
    }

    /// After it has arrived.
    pub fn rest(self) -> Self {
        Self {
            push: Line::still(self.push.end()),
            lift: Line::still(self.lift.end()),
        }
    }

    pub fn then(self, drive: f64) -> Self {
        let [push, lift] = ends(drive);
        Self {
            push: self.push.then(push),
            lift: self.lift.then(lift),
        }
    }
}

/// At the rate of the song, for sounds that have no high tones: a skin folds under -70 dB, and
/// noise that folds is noise. Others go through [`Drive`].
#[inline(always)]
pub fn plain(lane: &mut Lane, [push, lift]: [f32; 2]) {
    for x in lane {
        let pushed = *x * push;
        *x = *x / (1. + pushed * pushed).sqrt() * lift;
    }
}

/// At twice the rate, and between two samples the mean of the curve, which takes away more of
/// what would fold: F(b) - F(a) over b - a, with F = √(1 + (g·x)²) / g². That is the same as
/// (a + b) over the sum of both roots, which also works without any push. After Julian Parker and others,
/// Reducing the aliasing of nonlinear waveshaping using continuous-time convolution (2016).
///
/// Two of `L` belong to a side of the sound. The filters are those of the Wave Synth, here
/// all beside each other. The way through takes 3.4 frames.
#[derive(Clone, Copy, Debug)]
pub struct Drive<const L: usize> {
    /// What went into each filter of the chains, and behind them what came out.
    up: [[f32; L]; 5],
    down: [[f32; L]; 5],
    /// The last sample of each side, and its root.
    last: [[f32; 2]; L],
}

const FIRST: [f32; 4] = [0.147_382_41, 0.454_002_22, 0.732_671_8, 0.948_280_9];
const SECOND: [f32; 4] = [0.039_713_51, 0.295_352_83, 0.602_654_8, 0.845_266_9];

#[inline(always)]
fn chain<const L: usize>(states: &mut [[f32; L]; 5], odd: usize, mut x: [f32; L]) -> [f32; L] {
    for i in 0..4 {
        let mut y = [0.; L];
        for l in 0..L {
            let c = if l % 2 == odd { FIRST[i] } else { SECOND[i] };
            y[l] = states[i][l] + c * (x[l] - states[i + 1][l]);
        }
        states[i] = x;
        x = y;
    }
    states[4] = x;
    x
}

impl<const L: usize> Default for Drive<L> {
    fn default() -> Self {
        Self {
            up: [[0.; L]; 5],
            down: [[0.; L]; 5],
            last: [[0., 1.]; L],
        }
    }
}

impl<const L: usize> Drive<L> {
    /// Each side twice.
    #[inline(always)]
    pub fn next(&mut self, x: [f32; L], [push, lift]: [f32; 2]) -> [f32; L] {
        // The second chain gives the first of the two samples.
        let b = chain(&mut self.up, 1, x);
        let (mut a, mut roots, mut before) = ([0.; L], [0.; L], [0.; L]);
        for l in 0..L {
            let pushed = b[l] * push;
            roots[l] = (1. + pushed * pushed).sqrt();
        }
        for (side, last) in self.last.iter_mut().take(L / 2).enumerate() {
            let (first, second) = (2 * side, 2 * side + 1);
            [a[first], before[first]] = *last;
            [a[second], before[second]] = [b[first], roots[first]];
            *last = [b[second], roots[second]];
        }
        let mut y = [0.; L];
        for l in 0..L {
            y[l] = (a[l] + b[l]) / (before[l] + roots[l]);
        }
        let z = chain(&mut self.down, 0, y);
        let mut sides = [0.; L];
        for side in 0..L / 2 {
            let sum = 0.5 * lift * (z[2 * side] + z[2 * side + 1]);
            (sides[2 * side], sides[2 * side + 1]) = (sum, sum);
        }
        sides
    }

    /// Between two steps.
    pub fn settle(&mut self) {
        settle(self.up.iter_mut().chain(&mut self.down).flatten());
        settle(self.last.iter_mut().map(|[x, _]| x));
    }
}

impl Drive<2> {
    pub fn mono(&mut self, lane: &mut Lane, push: &Push) {
        for (i, x) in lane.iter_mut().enumerate() {
            [*x, _] = self.next([*x; 2], [push.push.at(i), push.lift.at(i)]);
        }
        self.settle();
    }
}

impl Drive<4> {
    /// `first` says which frame of the step the lanes begin with.
    pub fn stereo(&mut self, left: &mut [f32], right: &mut [f32], push: &Push, first: usize) {
        for (i, (l, r)) in left.iter_mut().zip(right).enumerate() {
            let i = first + i;
            [*l, _, *r, _] = self.next([*l, *l, *r, *r], [push.push.at(i), push.lift.at(i)]);
        }
        if first + left.len() == FRAMES {
            self.settle();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wave::transform;

    /// The part of a tone that comes back at wrong places under 16 kHz, in decibels.
    fn folded(hertz: f64, drive: f64) -> f64 {
        const N: usize = 1 << 15;
        let place = (hertz * N as f64 / 48000.) as usize | 1;
        let tone = |i: usize| moss_sound_kit::sine((place * i % N) as f64 / N as f64) as f32;
        let (mut curve, push) = (Drive::<2>::default(), Push::still(drive));
        let mut wave = Vec::new();
        for step in 0..2 * N / FRAMES {
            let mut lane = std::array::from_fn(|i| tone(step * FRAMES + i));
            curve.mono(&mut lane, &push);
            wave.extend(lane.map(|x| [f64::from(x), 0.]));
        }
        let mut wave = wave.split_off(N);
        transform(&mut wave, -1.);
        let (mut good, mut bad) = (0., 0.);
        for (k, [a, b]) in wave.iter().enumerate().take(16000 * N / 48000).skip(20) {
            let power = a * a + b * b;
            *(if k % place == 0 { &mut good } else { &mut bad }) += power;
        }
        10. * (bad / good).log10()
    }

    #[test]
    fn little_folds_even_with_the_most_drive() {
        for (hertz, most) in [(809., -90.), (2500., -50.), (5000., -40.)] {
            let folded = folded(hertz, 24.);
            assert!(folded < most, "{hertz} Hz: {folded:.1} dB");
        }
    }

    #[test]
    fn no_drive_changes_nothing_but_the_time() {
        let mut curve = Drive::<4>::default();
        let push = Push::still(0.);
        let mut most = 0_f32;
        for step in 0..100 {
            let tone = |frame: f64| (frame * 1000. * std::f64::consts::TAU / 48000.).sin() as f32;
            let frame = |i: usize| (step * FRAMES + i) as f64;
            let mut left: Lane = std::array::from_fn(|i| tone(frame(i)));
            let mut right = left.map(|x| -0.5 * x);
            // In two parts, as at the end of a block.
            let ([a, b], [c, d]) = (halves(&mut left), halves(&mut right));
            curve.stereo(a, c, &push, 0);
            curve.stereo(b, d, &push, 16);
            if step > 10 {
                for i in 0..FRAMES {
                    most = most.max((left[i] - tone(frame(i) - 3.41)).abs());
                    assert!((right[i] + 0.5 * left[i]).abs() < 1e-5);
                }
            }
        }
        assert!(most < 0.01, "{most}");
    }

    fn halves(lane: &mut Lane) -> [&mut [f32]; 2] {
        let (a, b) = lane.split_at_mut(16);
        [a, b]
    }
}
