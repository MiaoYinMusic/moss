//! The machine that an echo goes through each time: its saturation and what it loses.
//!
//! The curve is x / √(1 + x²). It is taken at twice the rate, and each value is the mean of the
//! curve between two samples, so that hardly anything folds back: J. D. Parker, V. Zavalishin,
//! E. Le Bivic, "Reducing the Aliasing of Nonlinear Waveshaping Using Continuous-Time
//! Convolution" (2016). For this curve the mean is (a + b) / (√(1 + a²) + √(1 + b²)), which
//! never divides by a small number.

use super::{
    SILENCE,
    cuts::{Cuts, Factors, Filter, Keeps, matched},
    glide::{Glide, Slope},
};
use crate::Frame;
use moss_sound_kit::StereoHalf;
use std::f64::consts::{FRAC_1_SQRT_2, SQRT_2, TAU};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Character {
    #[default]
    Digital,
    Tape,
    /// A bucket brigade: the sound passes from one capacitor to the next, and the longer the
    /// time, the slower the clock and the darker the echo.
    Analog,
}

impl Character {
    /// An item that only a newer Moss has is a machine that this one cannot play. It leaves the
    /// echoes as they are.
    pub fn of(item: f64) -> Self {
        match item {
            1. => Self::Tape,
            2. => Self::Analog,
            _ => Self::Digital,
        }
    }

    /// How much power a tone loses in the low pass of the machine, as a factor.
    pub fn darkens(self, hz: f64, times: [f64; 2]) -> f64 {
        match self {
            Self::Digital => 1.,
            Self::Tape => 1. + (hz / LOSS).powi(4),
            Self::Analog => 1. + (hz / darkness(times)).powi(8),
        }
    }
}

/// Of the low pass behind the head of a tape, in Hertz.
const LOSS: f64 = 10_000.;
/// Nobody hears this, and the line takes it for silence. Without it, what decays in the filters
/// for twice the rate would get so small that a processor takes long for it.
const FLOOR: f32 = 2e-19;
/// How many frames later the curve comes out, because of the filters for twice the rate.
const LATE: f64 = 3.85;

/// The chips squeeze a sound in front of the buckets and stretch it behind them, by its own
/// level: up in so many seconds, and down in so many. Below this level they do nothing.
const ATTACK: f64 = 0.0015;
const RELEASE: f64 = 0.030;
const QUIETEST: f64 = 0.01;
/// The buckets are not even: positive halves are squeezed earlier. The factor brings the
/// steepest place of the curve, which is no longer at 0, back to 1.
const BIAS: f32 = 0.12;
const STEEPEST: f64 = 1.0053;
/// The resonances of a low pass with 24 dB for each octave and without a bump.
const RESONANCES: [f64; 2] = [0.5412, 1.3066];

/// The corner behind the buckets, for the longer side in milliseconds.
fn darkness(times: [f64; 2]) -> f64 {
    (8192. / (0.006 * times[0].max(times[1]))).clamp(2200., 8000.)
}

pub(super) struct Stage {
    rate: f64,
    /// The machine that sounds, and the one that the knob wants.
    character: Character,
    wanted: Character,
    is_wanted: bool,
    /// How hard the curve is driven, as a factor.
    drive: Glide<1>,
    /// The drive and the gain behind the curve, while they stand still.
    still: [f64; 2],
    /// A machine fades in and out: so many frames of the way are over at the end of the cell.
    faded: usize,
    way: usize,
    /// How much is heard of it, from 0 to 1.
    pub presence: Slope,

    up: StereoHalf,
    down: StereoHalf,
    /// The last sample of each side in front of the curve, and √(1 + x²) of it.
    last: [f32; 2],
    root: [f32; 2],
    loss: [Filter; 2],
    loses: Factors,
    /// The low pass behind the buckets.
    dark: Cuts,
    corner: f64,
    /// The level that the chips take a side to have, now and for the last four frames: the
    /// sound comes out of the curve so much later.
    level: [f64; 2],
    levels: [[f64; 2]; 4],
    count: usize,
    follows: [f64; 2],
}

/// The gain behind the curve. With it, a quiet echo comes back as loud as Feedback says,
/// whatever Drive is, and an echo of a voice at −20 dBFS keeps its level.
fn makeup(character: Character, drive: f64) -> f64 {
    const KEPT: f64 = 1. / 40.;
    const SQUEEZED: f64 = 1. / 9.;
    if character == Character::Analog {
        return 1.18 * ((1. + drive * SQUEEZED) / (1. + SQUEEZED)).sqrt() / drive;
    }
    let without = match character {
        Character::Digital => 1.,
        _ => 1. + KEPT,
    };
    ((1. + drive * drive * KEPT) / without).sqrt() / drive
}

fn root(x: f32) -> f32 {
    (1. + x * x).sqrt()
}

impl Stage {
    /// It fades in so many frames.
    pub fn new(rate: f64, way: usize) -> Self {
        Self {
            rate,
            character: Character::Digital,
            wanted: Character::Digital,
            is_wanted: false,
            drive: Glide::new(way),
            still: [1.; 2],
            faded: 0,
            way,
            presence: Slope::default(),
            up: StereoHalf::default(),
            down: StereoHalf::default(),
            last: [0.; 2],
            root: [1.; 2],
            loss: Default::default(),
            loses: matched(Keeps::Lows, LOSS, FRAC_1_SQRT_2, rate),
            dark: Cuts::new(rate, way, RESONANCES.map(|q| (Keeps::Lows, q))),
            corner: 8000.,
            level: [QUIETEST; 2],
            levels: [[QUIETEST; 2]; 4],
            count: 0,
            follows: [ATTACK, RELEASE].map(|seconds| 1. - (-1. / (seconds * rate)).exp()),
        }
    }

    /// The times of both sides are in milliseconds. `is_new` says that nothing sounds yet.
    pub fn set(&mut self, character: Character, times: [f64; 2], is_new: bool) {
        self.wanted = character;
        self.corner = darkness(times);
        self.dark.set([self.corner; 2], is_new);
    }

    /// Follows `set`. Drive is in decibels, Feedback a factor.
    pub fn turn(&mut self, drive: f64, feedback: f64, is_new: bool) {
        let character = self.wanted;
        // Above 100 % the loop grows until something holds it.
        self.is_wanted = character != Character::Digital || drive > 0. || feedback > 1.;
        if is_new {
            self.faded = if self.is_wanted { self.way } else { 0 };
            self.start();
        }
        if !self.is_wanted && self.faded > 0 {
            // It stays as it is until it has faded out.
            return;
        }
        let factor = crate::db(drive);
        let factor = match character {
            Character::Tape | Character::Analog => factor,
            // From nothing on, or the first decibel would already color the sound.
            Character::Digital => {
                let holds = (50. * (feedback - 1.)).min(1.);
                (factor - 1.).max(0.001).max(holds)
            }
        };
        self.drive.set([factor], is_new || self.faded == 0);
    }

    /// Takes the other machine, with nothing in it.
    fn start(&mut self) {
        self.character = self.wanted;
        (self.up, self.down) = Default::default();
        self.last = [self.bias(); 2];
        self.root = self.last.map(root);
        self.loss = Default::default();
        self.dark.set([self.corner; 2], true);
        self.level = [QUIETEST; 2];
        self.levels = [[QUIETEST; 2]; 4];
    }

    fn bias(&self) -> f32 {
        if self.character == Character::Analog {
            BIAS
        } else {
            0.
        }
    }

    pub fn begin_cell(&mut self, frames: usize) {
        if self.faded == 0 && self.is_wanted {
            self.start();
        }
        self.drive.begin_cell(frames);
        let [drive] = self.drive.now();
        self.still = [drive, makeup(self.character, drive)];
        let before = self.faded;
        self.faded = if self.is_wanted && self.character == self.wanted {
            (before + frames).min(self.way)
        } else {
            before.saturating_sub(frames)
        };
        let [from, to] = [before, self.faded].map(|faded| faded as f64 / self.way as f64);
        self.presence = Slope::new(from, to, frames);
        self.up.settle();
        self.down.settle();
        if self.bias() == 0. {
            moss_sound_kit::settle(&mut self.last);
        }
        self.loss.iter_mut().for_each(Filter::settle);
        self.dark.begin_cell(frames);
    }

    /// How much earlier the heads have to read, so that an echo stays on the beat.
    pub fn frames(&self) -> f64 {
        let loss = match self.wanted {
            Character::Digital => 0.,
            Character::Tape => SQRT_2 / (TAU * LOSS) * self.rate,
            Character::Analog => 2.613 / (TAU * self.corner) * self.rate,
        };
        if self.is_wanted {
            (LATE + loss).round()
        } else {
            0.
        }
    }

    pub fn is_on(&self) -> bool {
        self.presence != Slope::default()
    }

    /// Whether what goes around passes [`super::saturate`] in front of the curve.
    pub fn is_digital(&self) -> bool {
        self.character == Character::Digital
    }

    pub fn is_silent(&self) -> bool {
        !self.is_on()
            || self.up.is_silent(SILENCE)
                && self.down.is_silent(SILENCE)
                && self
                    .last
                    .iter()
                    .all(|x| (x - self.bias()).abs() < SILENCE as f32)
                && self.loss.iter().all(Filter::is_silent)
                && self.level == [QUIETEST; 2]
    }

    /// `new` is what comes in, `back` what goes around.
    #[inline(always)]
    pub fn run(&mut self, frame: f64, new: Frame, back: Frame) -> Frame {
        let [drive, makeup] = if self.drive.is_moving {
            let drive = self.drive.slopes[0].at(frame);
            [drive, makeup(self.character, drive)]
        } else {
            self.still
        };
        let mut x = [0, 1].map(|i| drive * new[i] + back[i] / makeup);
        let mut behind = [makeup; 2];
        if self.character == Character::Analog {
            behind = self.squeeze(&mut x).map(|level| makeup * STEEPEST * level);
        }
        let y = self.bend(x.map(|x| x as f32));
        let y = [0, 1].map(|i| behind[i] * f64::from(y[i]));
        match self.character {
            Character::Digital => y,
            Character::Tape => self.loss[0].run(&self.loses, y),
            Character::Analog => {
                let moving = self.dark.is_moving.then(|| self.dark.at(frame));
                let [a, b] = moving.as_ref().unwrap_or(&self.dark.now);
                let y = self.loss[0].run(a, y);
                self.loss[1].run(b, y)
            }
        }
    }

    /// Gives the level by which it has to be stretched again behind the curve. One follower for
    /// both: with two of them, the loop held itself at -24 dB for ever.
    #[inline(always)]
    fn squeeze(&mut self, x: &mut Frame) -> [f64; 2] {
        let before = std::mem::replace(&mut self.levels[self.count], self.level);
        self.count = (self.count + 1) % 4;
        for (x, level) in x.iter_mut().zip(&mut self.level) {
            *x /= *level;
            let follows = self.follows[usize::from(x.abs() <= *level)];
            *level = (*level + follows * (x.abs() - *level)).max(QUIETEST);
        }
        before
    }

    #[inline(always)]
    fn bend(&mut self, x: [f32; 2]) -> [f32; 2] {
        let bias = self.bias();
        let [early, late] = self
            .up
            .up(x.map(|x| x + FLOOR))
            .map(|x| x.map(|x| x + bias));
        let roots = [early.map(root), late.map(root)];
        let mean = |a: [f32; 2], b: [f32; 2], roots: [[f32; 2]; 2]| {
            [0, 1].map(|i| (a[i] + b[i]) / (roots[0][i] + roots[1][i]))
        };
        let first = mean(self.last, early, [self.root, roots[0]]);
        let second = mean(early, late, roots);
        (self.last, self.root) = (late, roots[1]);
        if bias == 0. {
            return self.down.down(first, second);
        }
        let still = bias / root(bias);
        self.down.down(
            first.map(|x| x - still + FLOOR),
            second.map(|x| x - still + FLOOR),
        )
    }
}
