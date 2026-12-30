//! The machine that an echo goes through each time: its saturation and what it loses.
//!
//! The curve is x / √(1 + x²). It is taken at twice the rate, and each value is the mean of the
//! curve between two samples, so that hardly anything folds back: J. D. Parker, V. Zavalishin,
//! E. Le Bivic, "Reducing the Aliasing of Nonlinear Waveshaping Using Continuous-Time
//! Convolution" (2016). For this curve the mean is (a + b) / (√(1 + a²) + √(1 + b²)), which
//! never divides by a small number. A mean of two samples loses highs, and a short filter
//! behind the curve gives them back.
//!
//! Digital has no curve until Drive asks for one. With much Feedback it only holds what would
//! come over full scale, and all below stays as it is.

use super::{
    SILENCE,
    cuts::{Cuts, Factors, Filter, Keeps, matched},
    glide::{Glide, Slope},
};
use crate::Frame;
use moss_sound_kit::{StereoHalf, octaves};
use std::f64::consts::{FRAC_1_SQRT_2, LOG2_10, SQRT_2, TAU};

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

/// From this much Feedback on, echoes can add up to more than full scale, and Digital holds
/// them. Below it [`super::saturate`] is enough.
pub(super) const HOLDS_FROM: f64 = 0.7;
/// What is below the first one passes as it is, and nothing comes over the second. The cuts turn
/// the phases of what is held there, and that needs room up to full scale.
const FREE: f64 = 0.35;
const CEILING: f64 = 0.7;
/// Both go down by this for each part of Feedback above 1, where more and more is held.
const LOWER: f64 = 1.;
/// Of the low pass behind the head of a tape, in Hertz.
const LOSS: f64 = 10_000.;
/// Nobody hears this, and the line takes it for silence. Without it, what decays in the filters
/// for twice the rate would get so small that a processor takes long for it.
const FLOOR: f32 = 2e-19;
/// So many frames the filters for twice the rate take, more for the highs.
const TWICE: f64 = 3.1;
/// And so many the curve: 0.25 for the mean and 0.5 for the filter behind it.
const BENT: f64 = 0.75;
/// The filter behind it takes so much of the mean before and of the one after each from 1.25 of
/// that one. Of the 0.47 dB that a mean loses at 10 kHz, in a song at 48 kHz, 0.04 are left, and
/// no tone gets louder than it was.
const NEIGHBORS: f32 = 0.125;
/// Next to the bias, a processor rounds what is smaller than this. Without a border there, an
/// echo of Analog would never end.
const ROUNDED: f32 = 3e-8;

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

/// Drive in decibels, how much is heard of the curve, how much Digital holds, and what is left
/// of [`FREE`] and [`CEILING`].
const KNOBS: usize = 4;

/// Two frames at twice the rate, one after the other: left, right, left, right. Four numbers at
/// once cost hardly more than one.
type Twice = [f32; 4];

/// What was there one of these frames before.
#[inline(always)]
fn earlier(before: [f32; 2], x: Twice) -> Twice {
    [before[0], before[1], x[0], x[1]]
}

#[inline(always)]
fn last(x: Twice) -> [f32; 2] {
    [x[2], x[3]]
}

/// What the knobs make of it in one frame.
#[derive(Clone, Copy, Default)]
struct Curve {
    /// How hard the curve is driven, as a factor, the gain behind it, and 1 / that.
    drive: f64,
    makeup: f64,
    lower: f64,
    color: f32,
    holds: f32,
    free: f32,
    /// 1 / the way from there to the ceiling.
    bends: f32,
}

impl Curve {
    fn new(character: Character, [drive, color, holds, room]: [f64; KNOBS]) -> Self {
        let drive = octaves(drive * (LOG2_10 / 20.));
        let drive = match character {
            Character::Tape | Character::Analog => drive,
            // From nothing on, or the first decibel would already color the sound.
            Character::Digital => (drive - 1.).max(0.001),
        };
        let makeup = makeup(character, drive);
        Self {
            drive,
            makeup,
            lower: 1. / makeup,
            color: color as f32,
            holds: holds as f32,
            free: (FREE * room) as f32,
            bends: (1. / ((CEILING - FREE) * room)) as f32,
        }
    }
}

pub(super) struct Stage {
    rate: f64,
    /// The machine that sounds, and the one that the knob wants.
    character: Character,
    wanted: Character,
    is_wanted: bool,
    /// Whether it is wanted with its curve, and not only to hold.
    is_bent: bool,
    knobs: Glide<KNOBS>,
    /// In this cell, while they stand still.
    still: Curve,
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
    /// The last two means of the curve.
    means: [[f32; 2]; 2],
    /// The last sample that went to [`Stage::hold`], how far it was over what is free, and
    /// √(1 + x²) of that.
    held: [f32; 2],
    over: [f32; 2],
    over_root: [f32; 2],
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
            is_bent: false,
            knobs: Glide::new(way),
            still: Curve::default(),
            faded: 0,
            way,
            presence: Slope::default(),
            up: StereoHalf::default(),
            down: StereoHalf::default(),
            last: [0.; 2],
            root: [1.; 2],
            means: [[0.; 2]; 2],
            held: [0.; 2],
            over: [0.; 2],
            over_root: [1.; 2],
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
        let is_digital = self.wanted == Character::Digital;
        let holds = is_digital && feedback > HOLDS_FROM;
        let colors = !is_digital || drive > 0.;
        self.is_wanted = colors || holds;
        self.is_bent = colors;
        if is_new {
            self.faded = if self.is_wanted { self.way } else { 0 };
            self.start();
        }
        if !self.is_wanted && self.faded > 0 {
            // It stays as it is until it has faded out.
            return;
        }
        let share = |is_on: bool| f64::from(u8::from(is_on));
        let room = 1. - LOWER * (feedback - 1.).max(0.);
        let knobs = [drive, share(colors), share(holds), room];
        self.knobs.set(knobs, is_new || self.faded == 0);
    }

    /// Takes the other machine, with nothing in it.
    fn start(&mut self) {
        self.character = self.wanted;
        (self.up, self.down) = Default::default();
        self.last = [self.bias(); 2];
        self.root = self.last.map(root);
        self.means = [[0.; 2]; 2];
        self.let_go();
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
        self.knobs.begin_cell(frames);
        self.still = Curve::new(self.character, self.knobs.now());
        // What does not run forgets, or the stage would never come to rest.
        if !self.knobs.is_moving && self.still.color == 0. {
            (self.last, self.root) = ([0.; 2], [1.; 2]);
            self.means = [[0.; 2]; 2];
        }
        if !self.knobs.is_moving && self.still.holds == 0. {
            self.let_go();
        }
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
        moss_sound_kit::settle(self.means.as_flattened_mut());
        moss_sound_kit::settle(&mut self.held);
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
        match (self.is_wanted, self.is_bent) {
            (false, _) => 0.,
            (true, false) => TWICE.round(),
            (true, true) => (TWICE + BENT + loss).round(),
        }
    }

    pub fn is_on(&self) -> bool {
        self.presence != Slope::default()
    }

    /// How much of what goes around comes in as it is, without [`super::saturate`].
    pub fn takes_all(&self, frame: f64) -> f64 {
        match self.character {
            Character::Digital => self.knobs.slopes[2].at(frame),
            Character::Tape | Character::Analog => 1.,
        }
    }

    pub fn is_silent(&self) -> bool {
        !self.is_on()
            || self.up.is_silent(SILENCE)
                && self.down.is_silent(SILENCE)
                && self
                    .last
                    .iter()
                    .all(|x| (x - self.bias()).abs() < SILENCE as f32)
                && (self.means.as_flattened().iter())
                    .chain(&self.held)
                    .all(|x| x.abs() < SILENCE as f32)
                && self.loss.iter().all(Filter::is_silent)
                && self.level == [QUIETEST; 2]
    }

    fn let_go(&mut self) {
        (self.held, self.over, self.over_root) = ([0.; 2], [0.; 2], [1.; 2]);
    }

    /// `new` is what comes in, `back` what goes around.
    #[inline(always)]
    pub fn run(&mut self, frame: f64, new: Frame, back: Frame) -> Frame {
        let now = if self.knobs.is_moving {
            let knobs = self.knobs.slopes.map(|slope| slope.at(frame));
            Curve::new(self.character, knobs)
        } else {
            self.still
        };
        if self.character == Character::Digital {
            let x = [0, 1].map(|i| now.drive * now.makeup * new[i] + back[i]);
            return self.digital(now, x);
        }
        let mut x = [0, 1].map(|i| now.drive * new[i] + now.lower * back[i]);
        let mut behind = [now.makeup; 2];
        if self.character == Character::Analog {
            behind = (self.squeeze(&mut x)).map(|level| now.makeup * STEEPEST * level);
        }
        let x = self.twice(x);
        let y = self.bend(x);
        let y = self.once(y);
        let y = [0, 1].map(|i| behind[i] * y[i]);
        if self.character == Character::Tape {
            return self.loss[0].run(&self.loses, y);
        }
        let moving = self.dark.is_moving.then(|| self.dark.at(frame));
        let [a, b] = moving.as_ref().unwrap_or(&self.dark.now);
        let y = self.loss[0].run(a, y);
        self.loss[1].run(b, y)
    }

    #[inline(always)]
    fn twice(&mut self, x: Frame) -> Twice {
        let [[a, b], [c, d]] = self.up.up(x.map(|x| x as f32 + FLOOR));
        [a, b, c, d]
    }

    #[inline(always)]
    fn once(&mut self, [a, b, c, d]: Twice) -> Frame {
        self.down.down([a, b], [c, d]).map(f64::from)
    }

    #[inline(always)]
    fn digital(&mut self, now: Curve, x: Frame) -> Frame {
        let mut x = self.twice(x);
        if now.color > 0. {
            let (makeup, lower) = (now.makeup as f32, now.lower as f32);
            let bent = self.bend(x.map(|x| lower * x));
            x = std::array::from_fn(|i| x[i] + now.color * (makeup * bent[i] - x[i]));
        }
        if now.holds > 0. {
            x = self.hold(now, x);
        }
        self.once(x)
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
    fn bend(&mut self, x: Twice) -> Twice {
        let bias = self.bias();
        let x = x.map(|x| x + bias);
        let roots = x.map(root);
        let (a, a_roots) = (earlier(self.last, x), earlier(self.root, roots));
        let mut mean: Twice = std::array::from_fn(|i| (a[i] + x[i]) / (a_roots[i] + roots[i]));
        if bias != 0. {
            let still = bias / root(bias);
            mean = mean.map(|mean| {
                let mean = mean - still;
                if mean.abs() < ROUNDED { FLOOR } else { mean }
            });
        }
        (self.last, self.root) = (last(x), last(roots));
        let [older, old] = self.means;
        let middle = earlier(old, mean);
        let before = earlier(older, middle);
        self.means = [last(middle), last(mean)];
        std::array::from_fn(|i| {
            (1. + 2. * NEIGHBORS) * middle[i] - NEIGHBORS * (before[i] + mean[i])
        })
    }

    /// The curve goes straight on to [`FREE`] and then bends to [`CEILING`]. Only the mean of
    /// what it takes away is taken, so nothing below it changes.
    #[inline(always)]
    fn hold(&mut self, now: Curve, x: Twice) -> Twice {
        let over = x.map(|x| (x.abs() - now.free).max(0.));
        let before = earlier(std::mem::replace(&mut self.held, last(x)), x);
        if over == [0.; 4] && self.over == [0.; 2] {
            return x;
        }
        let roots = over.map(|over| root(now.bends * over));
        let was_over = earlier(self.over, over);
        let was_root = earlier(self.over_root, roots);
        (self.over, self.over_root) = (last(over), last(roots));
        std::array::from_fn(|i| {
            let (a, b) = (before[i], x[i]);
            let is_same_side = was_over[i] > 0. && over[i] > 0. && (a > 0.) == (b > 0.);
            let (rise, way) = if is_same_side {
                (1_f32.copysign(b), 1.)
            } else {
                (over[i] - was_over[i], if a == b { 1. } else { b - a })
            };
            let share = 1. / (was_root[i] + roots[i]) - 0.5;
            b + now.holds * (rise / way) * (was_over[i] + over[i]) * share
        })
    }
}
