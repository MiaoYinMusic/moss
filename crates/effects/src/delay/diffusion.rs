//! Washes an echo out until it is a room: six all-pass filters in a row for each side, which
//! keep every tone as loud as it is. M. R. Schroeder, "Natural Sounding Artificial
//! Reverberation" (1962).

use super::{SILENCE, glide::Slope, line::Line};
use crate::Frame;
use std::array::from_fn;

const STAGES: usize = 6;
/// Milliseconds at full size, for the left side and for the right.
const LENGTHS: [[f64; 2]; STAGES] = [
    [4.1, 4.5],
    [6.7, 7.3],
    [10.9, 11.5],
    [15.3, 16.7],
    [23.9, 25.3],
    [37.1, 39.3],
];
/// All of the right side, and the root of the sum of the squares, as a mean of both sides.
const TOGETHER: f64 = 104.6;
const SPREAD: f64 = 50.1;
/// They take at most this share of the time of an echo. With the most that the heads sway, no
/// head comes past the newest frame.
const SHARE: f64 = 0.5;
/// From one size to the next, 2^(-1/4). Halves would let the room jump between two tempos.
const SMALLER: f64 = 0.840_896_415_253_714_5;
const SMALLEST: f64 = 0.06;
/// The factor of the filters at full Diffusion, and the seconds from nothing to there.
const MOST: f64 = 0.75;
const RISE: f64 = 0.100;
/// The ear hears the front of a wash as its beat and not the middle of it. So the head reads
/// later than all filters together take, by this times the square of the factor and that length.
/// The front then comes between 7 ms before and 2 ms after the beat.
const FRONT: f64 = 1.4;
/// So many frames in a frame does that place move at most, while Diffusion turns.
const DRIFT: f64 = 0.03;

pub(super) struct Diffusion {
    rate: f64,
    rings: [Box<[[f32; 2]]>; STAGES],
    /// Counts the frames that went in.
    count: usize,
    /// Since so many frames, only silence went into the rings.
    quiet: usize,
    /// A share of the full one, and the frames of each filter with it.
    size: f64,
    lengths: [[usize; 2]; STAGES],
    /// How it fades in and out: so many frames of the way are over at the end of the cell.
    faded: usize,
    way: usize,
    /// These three also at the end of it.
    factor: f64,
    later: f64,
    is_on: bool,

    /// In this cell: how much is heard of it, the factor of the filters, and how many frames
    /// earlier than an echo without them the head of each side has to read.
    pub presence: Slope,
    factors: Slope,
    pub earlier: [Slope; 2],
}

/// The largest size that fits into the shorter of both times, in milliseconds. 0 if none does.
fn size(times: [f64; 2]) -> f64 {
    let room = SHARE * times[0].min(times[1]);
    let mut size = 1.;
    while size > SMALLEST && TOGETHER * size > room {
        size *= SMALLER;
    }
    if size > SMALLEST { size } else { 0. }
}

impl Diffusion {
    /// It fades in so many frames.
    pub fn new(rate: f64, way: usize) -> Self {
        let longest = LENGTHS[STAGES - 1][1] * 0.001 * rate;
        let ring = vec![[0.; 2]; (longest.ceil() as usize + 1).next_power_of_two()];
        Self {
            rate,
            rings: from_fn(|_| ring.clone().into_boxed_slice()),
            count: 0,
            quiet: usize::MAX,
            size: 0.,
            lengths: [[1; 2]; STAGES],
            faded: 0,
            way,
            factor: 0.,
            later: 0.,
            is_on: false,
            presence: Slope::default(),
            factors: Slope::default(),
            earlier: [Slope::default(); 2],
        }
    }

    pub fn is_on(&self) -> bool {
        self.is_on
    }

    pub fn is_silent(&self) -> bool {
        !self.is_on || self.quiet > self.rings[0].len()
    }

    pub fn forget(&mut self) {
        if self.quiet <= self.rings[0].len() {
            self.rings.iter_mut().for_each(|ring| ring.fill([0.; 2]));
        }
        self.quiet = usize::MAX;
    }

    fn together(&self, side: usize) -> f64 {
        self.lengths.iter().map(|sides| sides[side]).sum::<usize>() as f64
    }

    /// In whole frames: between two of them the head would lose highs.
    fn front(&self, factor: f64) -> f64 {
        let middle = 0.5 * (self.together(0) + self.together(1));
        (FRONT * factor * factor * middle).round()
    }

    fn take(&mut self, size: f64) {
        self.size = size;
        self.lengths = LENGTHS
            .map(|sides| sides.map(|ms| ((ms * size * 0.001 * self.rate).round() as usize).max(1)));
    }

    /// Nothing sounds yet. `amount` goes from 0 to 1, `times` are in milliseconds.
    pub fn arrive(&mut self, amount: f64, times: [f64; 2]) {
        let size = if amount > 0. { size(times) } else { 0. };
        self.is_on = size > 0.;
        if self.is_on {
            self.take(size);
            self.faded = self.way;
            self.factor = MOST * amount;
            self.later = self.front(self.factor);
        }
    }

    /// `standing` are the places that both heads read in this cell, or `None` while they move.
    pub fn begin_cell(
        &mut self,
        frames: usize,
        amount: f64,
        times: [f64; 2],
        standing: Option<[f64; 2]>,
        line: &Line,
    ) {
        let wanted = if amount > 0. { size(times) } else { 0. };
        if self.faded == 0 && wanted != self.size {
            self.is_on = false;
        }
        let goal = MOST * amount;
        if !self.is_on {
            let Some(at) = standing.filter(|_| wanted > 0.) else {
                return;
            };
            self.take(wanted);
            self.is_on = true;
            self.factor = 0.;
            self.faded = 0;
            self.later = self.front(goal);
            self.fill(at, line);
        }
        let stays = wanted == self.size;
        let slope = |from: &mut f64, to: f64| Slope::new(std::mem::replace(from, to), to, frames);
        let before = self.faded;
        self.faded = if stays {
            (before + frames).min(self.way)
        } else {
            before.saturating_sub(frames)
        };
        let [from, to] = [before, self.faded].map(|faded| faded as f64 / self.way as f64);
        self.presence = Slope::new(from, to, frames);
        let most = MOST * frames as f64 / (RISE * self.rate);
        let by = (goal - self.factor).clamp(-most, most);
        let factor = self.factor + if stays { by } else { 0. };
        self.factors = slope(&mut self.factor, factor);
        let most = DRIFT * frames as f64;
        let by = (self.front(goal) - self.later).clamp(-most, most);
        let later = self.later + by;
        let later = slope(&mut self.later, later);
        self.earlier = [0, 1].map(|side| Slope {
            from: self.together(side) - later.from,
            step: -later.step,
        });
    }

    /// As if it had been on all the time, with filters that change nothing.
    fn fill(&mut self, at: [f64; 2], line: &Line) {
        self.quiet = 0;
        let mask = self.rings[0].len() - 1;
        for side in 0..2 {
            let mut from = at[side] - self.together(side) + self.later;
            for (ring, lengths) in self.rings.iter_mut().zip(&self.lengths) {
                for age in 1..=lengths[side] {
                    let sound = line.between((from + age as f64).max(2.), side);
                    ring[self.count.wrapping_sub(age) & mask][side] = sound as f32;
                }
                from += lengths[side] as f64;
            }
        }
    }

    #[inline(always)]
    pub fn run(&mut self, frame: f64, x: Frame) -> Frame {
        let factor = self.factors.at(frame) as f32;
        let mut x = x.map(|x| x as f32);
        let mut loudest = 0_f32;
        for (ring, lengths) in self.rings.iter_mut().zip(&self.lengths) {
            let mask = ring.len() - 1;
            let old = [0, 1].map(|i| ring[self.count.wrapping_sub(lengths[i]) & mask][i]);
            let y = [0, 1].map(|i| old[i] - factor * x[i]);
            let new = [0, 1].map(|i| {
                let new = x[i] + factor * y[i];
                if new.abs() < SILENCE as f32 { 0. } else { new }
            });
            loudest = loudest.max(new[0].abs()).max(new[1].abs());
            ring[self.count & mask] = new;
            x = y;
        }
        self.count = self.count.wrapping_add(1);
        self.quiet = if loudest == 0. {
            self.quiet.saturating_add(1)
        } else {
            0
        };
        x.map(f64::from)
    }
}

/// How long an echo is with it: twice the deviation of its energy in time, in milliseconds. For
/// one filter that is 2 g √(2 / (1 - g²)) times its length, and the squares of all add up.
pub(super) fn blur(amount: f64, times: [f64; 2]) -> f64 {
    let factor = MOST * amount;
    2. * factor * (2. / (1. - factor * factor)).sqrt() * SPREAD * size(times)
}
