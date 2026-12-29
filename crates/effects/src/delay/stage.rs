//! The machine that an echo goes through each time: its saturation and what it loses.
//!
//! The curve is x / √(1 + x²). It is taken at twice the rate, and each value is the mean of the
//! curve between two samples, so that hardly anything folds back: J. D. Parker, V. Zavalishin,
//! E. Le Bivic, "Reducing the Aliasing of Nonlinear Waveshaping Using Continuous-Time
//! Convolution" (2016). For this curve the mean is (a + b) / (√(1 + a²) + √(1 + b²)), which
//! never divides by a small number.

use super::{
    SILENCE,
    cuts::{Factors, Filter, Keeps, matched},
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
}

impl Character {
    /// An item that only a newer Moss has is a machine that this one cannot play. It leaves the
    /// echoes as they are.
    pub fn of(item: f64) -> Self {
        if item == 1. {
            Self::Tape
        } else {
            Self::Digital
        }
    }

    /// How much power a tone loses in the low pass of the machine, as a factor.
    pub fn darkens(self, hz: f64) -> f64 {
        match self {
            Self::Digital => 1.,
            Self::Tape => 1. + (hz / LOSS).powi(4),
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
    loss: Filter,
    loses: Factors,
}

/// The gain behind the curve. With it, a quiet echo comes back as loud as Feedback says,
/// whatever Drive is, and an echo of a voice at −20 dBFS keeps its level.
fn makeup(character: Character, drive: f64) -> f64 {
    const KEPT: f64 = 1. / 40.;
    let without = match character {
        Character::Digital => 1.,
        Character::Tape => 1. + KEPT,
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
            loss: Filter::default(),
            loses: matched(Keeps::Lows, LOSS, FRAC_1_SQRT_2, rate),
        }
    }

    /// Drive in decibels, Feedback as a factor. `is_new` says that nothing sounds yet.
    pub fn set(&mut self, character: Character, drive: f64, feedback: f64, is_new: bool) {
        self.wanted = character;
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
            Character::Tape => factor,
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
        (self.last, self.root) = ([0.; 2], [1.; 2]);
        self.loss = Filter::default();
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
        moss_sound_kit::settle(&mut self.last);
        self.loss.settle();
    }

    /// How much earlier the heads have to read, so that an echo stays on the beat.
    pub fn frames(&self) -> f64 {
        let loss = match self.wanted {
            Character::Digital => 0.,
            Character::Tape => SQRT_2 / (TAU * LOSS) * self.rate,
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
                && self.last.iter().all(|x| x.abs() < SILENCE as f32)
                && self.loss.is_silent()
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
        let x = [0, 1].map(|i| (drive * new[i] + back[i] / makeup) as f32);
        let y = self.bend(x).map(|y| makeup * f64::from(y));
        match self.character {
            Character::Digital => y,
            Character::Tape => self.loss.run(&self.loses, y),
        }
    }

    #[inline(always)]
    fn bend(&mut self, x: [f32; 2]) -> [f32; 2] {
        let [early, late] = self.up.up(x.map(|x| x + FLOOR));
        let roots = [early.map(root), late.map(root)];
        let mean = |a: [f32; 2], b: [f32; 2], roots: [[f32; 2]; 2]| {
            [0, 1].map(|i| (a[i] + b[i]) / (roots[0][i] + roots[1][i]))
        };
        let first = mean(self.last, early, [self.root, roots[0]]);
        let second = mean(early, late, roots);
        (self.last, self.root) = (late, roots[1]);
        self.down.down(first, second)
    }
}
