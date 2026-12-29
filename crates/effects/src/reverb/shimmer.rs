//! Lifts a part of the tail by an octave on each trip through the tank.
//!
//! Two of the lines are read a second time at double speed, in grains that begin half a grain
//! after each other and fade into each other. A grain is a whole number of samples, so nothing
//! has to be read between two of them.

use super::Part;
use crate::cells::{CELL, Glide, Ring, STEPS, Slope};
use moss_sound_kit::sine;
use std::array::from_fn;

const LINES: usize = 2;
/// In seconds.
const GRAIN: f64 = 0.090;
/// Above it, a sound at double speed would come back as noise.
const HIGHEST: f64 = 6000.;

pub(super) struct Shimmer {
    rings: [Ring; LINES],
    low: [[f32; 2]; LINES],
    pole: f32,
    /// Samples, a multiple of 4.
    grain: usize,
    /// The part of the lines that climbs.
    pub share: Glide<1>,
    /// How loud the first of the two grains of each line is. The other one has the rest.
    window: [Slope; LINES],
    /// The frame from which on the rings are up to date.
    since: Option<usize>,
}

impl Shimmer {
    pub fn new(rate: f64) -> Self {
        Self {
            rings: from_fn(|_| Ring::new(GRAIN * rate)),
            low: Default::default(),
            pole: crate::pole(HIGHEST, rate) as f32,
            grain: (GRAIN * rate / 4.) as usize * 4,
            share: Default::default(),
            window: Default::default(),
            since: None,
        }
    }

    pub fn reset(&mut self) {
        self.share.finish();
        self.since = None;
    }

    /// Where the first grain of a line is at a frame. They take turns, so that their fades do
    /// not come at the same time.
    fn place(&self, line: usize, clock: usize) -> usize {
        (clock + line * self.grain / 4) % self.grain
    }

    pub fn begin_cell(&mut self, clock: usize) {
        self.share.begin_cell();
        if !self.share.is_moving && self.share.now == [0.] {
            self.since = None;
            return;
        }
        if self.since.is_none() {
            (self.since, self.low) = (Some(clock), Default::default());
        }
        for x in self.low.as_flattened_mut() {
            *x = if x.abs() < 1e-15 { 0. } else { *x };
        }
        self.window = from_fn(|line| {
            let place = self.place(line, clock - clock % CELL) as f64;
            let window = |place: f64| 0.5 - 0.5 * sine(place / self.grain as f64 + 0.25);
            Slope::new(window(place), window(place + CELL as f64))
        });
    }

    /// Changes what comes out of the first lines.
    #[inline(always)]
    pub fn run(&mut self, lines: &mut [[f32; CELL]], part: &Part) {
        let Some(since) = self.since else {
            return;
        };
        let n = part.frames;
        let steps = &STEPS[part.at..part.at + n];
        for (i, line) in lines[..LINES].iter_mut().enumerate() {
            let line = &mut line[..n];
            let mut dull = [0f32; CELL];
            let [mut a, mut b] = self.low[i];
            for (y, x) in dull.iter_mut().zip(&*line) {
                a += self.pole * (x - a);
                b += self.pole * (a - b);
                *y = b;
            }
            self.low[i] = [a, b];
            self.rings[i].put(part.clock, &dull[..n]);

            let first = self.place(i, part.clock);
            let grains = [first, (first + self.grain / 2) % self.grain].map(|place| {
                let mut sound = [0f32; CELL];
                // A grain begins one length ago and has caught up at its end.
                let left = (self.grain - place).min(n);
                let start = part.clock as isize - (self.grain - place) as isize;
                self.rings[i].octave(start, since, &mut sound[..left]);
                let start = part.clock as isize + left as isize - self.grain as isize;
                self.rings[i].octave(start, since, &mut sound[left..n]);
                sound
            });
            for t in 0..n {
                let window = self.window[i].at(steps[t]);
                let high = window * grains[0][t] + (1. - window) * grains[1][t];
                line[t] += self.share.at(0, steps[t]) * (high - line[t]);
            }
        }
    }
}
