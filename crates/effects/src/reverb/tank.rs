//! The tail: sixteen lines whose ends come back through a Hadamard matrix. It keeps the energy,
//! so the filters of the lines alone decide how long each frequency rings.

use super::shimmer::Shimmer;
use super::spaces::OUTPUT_SIGNS;
use super::{Block, LINES, Part, SILENCE, Stereo};
use crate::cells::{CELL, Glide, Ring, STEPS, Slope};
use moss_sound_kit::sine;
use std::array::from_fn;
use std::f64::consts::TAU;

/// The greatest way that Modulation moves the reading point of a line, in seconds.
pub(super) const WIDEST: f64 = 0.0012;

/// Two first-order shelves for each line: b0, b1 and a1 of the lower one with the loss of the
/// line, then the same of the upper one.
pub(super) type Loss = [f32; 6 * LINES];

/// What a line in a hold has: a quarter from the matrix, and nothing is lost.
pub(super) const NO_LOSS: Loss = {
    let mut loss = [0.; 6 * LINES];
    let mut i = 0;
    while i < LINES {
        loss[i] = 0.25;
        loss[3 * LINES + i] = 1.;
        i += 1;
    }
    loss
};

pub(super) struct Tank {
    rings: [Ring; LINES],
    low: [f32; LINES],
    high: [f32; LINES],
    pub loss: Glide<{ 6 * LINES }>,
    pub input: Glide<1>,
    /// How far the reading points move, in samples.
    pub depth: Glide<LINES>,
    sway: [Slope; LINES],
    /// How much a hold turns pairs of lines into each other. Without that, a held tail rings
    /// at the same few pitches for ever.
    pub turning: Glide<1>,
    /// Cells since that began.
    turned: usize,
    turn: [[Slope; 2]; LINES / 2],
    pub shimmer: Shimmer,
}

impl Tank {
    pub fn new(longest: f64, rate: f64) -> Self {
        Self {
            rings: from_fn(|_| Ring::new(longest + WIDEST * rate)),
            low: [0.; LINES],
            high: [0.; LINES],
            loss: Default::default(),
            input: Default::default(),
            depth: Default::default(),
            sway: Default::default(),
            turning: Default::default(),
            turned: 0,
            turn: Default::default(),
            shimmer: Shimmer::new(rate),
        }
    }

    pub fn reset(&mut self) {
        (self.low, self.high) = ([0.; LINES], [0.; LINES]);
        self.turned = 0;
        for glide in [&mut self.input, &mut self.turning] {
            glide.finish();
        }
        self.loss.finish();
        self.depth.finish();
        self.shimmer.reset();
    }

    pub fn is_steady(&self) -> bool {
        self.loss.is_done()
            && self.input.is_done()
            && self.depth.is_done()
            && self.turning.is_done()
            && self.shimmer.share.is_done()
    }

    pub fn begin_cell(&mut self, clock: usize, rate: f64) {
        self.shimmer.begin_cell(clock);
        self.loss.begin_cell();
        self.input.begin_cell();
        self.depth.begin_cell();
        self.turning.begin_cell();
        let cell = CELL as f64 / rate;
        let start = (clock / CELL) as f64 * cell;
        for (i, sway) in self.sway.iter_mut().enumerate() {
            let at = |step: f32, time: f64| match self.depth.at(i, step) {
                0. => 0.,
                depth => {
                    let cycles = (0.29 + 0.041 * i as f64) * time + i as f64 * 2.4 / TAU;
                    f64::from(depth) * sine(cycles)
                }
            };
            *sway = Slope::new(at(0., start), at(CELL as f32, start + cell));
        }
        self.turned = if self.is_turning() {
            self.turned + 1
        } else {
            0
        };
        if self.turned != 0 {
            let to = self.turned as f64 * cell;
            for (i, turn) in self.turn.iter_mut().enumerate() {
                let angle = |step: f32, time: f64| {
                    let angle = 0.25 * sine((0.05 + 0.02 * i as f64) * time);
                    f64::from(self.turning.at(0, step)) * angle
                };
                let (from, to) = (angle(0., to - cell), angle(CELL as f32, to));
                *turn = [0.25, 0.].map(|phase| Slope::new(sine(from + phase), sine(to + phase)));
            }
        }
        // What has nearly died away would cost a hundred times as much on some processors.
        for x in self.low.iter_mut().chain(&mut self.high) {
            *x = if x.abs() < 1e-15 { 0. } else { *x };
        }
    }

    /// A line can still have a sound on its way, even if its last cell was silent.
    pub fn rings(
        &self,
        clock: usize,
        age: usize,
        now: &[usize; LINES],
        next: &[usize; LINES],
    ) -> bool {
        let mut samples = [0.; CELL];
        self.rings
            .iter()
            .zip(now)
            .zip(next)
            .any(|((ring, &a), &b)| {
                let length = a.max(b).min(age);
                (0..length).step_by(CELL).any(|offset| {
                    let time = length - offset;
                    let part = &mut samples[..time.min(CELL)];
                    ring.get(clock, time, age, part);
                    crate::peak(part) > SILENCE
                })
            })
    }

    fn is_turning(&self) -> bool {
        self.turning.is_moving || self.turning.now[0] != 0.
    }

    /// Reads a line into `to`.
    #[inline(always)]
    fn read(&self, i: usize, length: usize, part: &Part, to: &mut [f32]) {
        let Slope { from, step } = self.sway[i];
        let ring = &self.rings[i];
        if from == 0. && step == 0. {
            return ring.get(part.clock, length, part.age, to);
        }
        // Cubic between four samples. The point crosses a sample at most once in a cell, so
        // there are at most two stretches with the same four neighbours.
        let base = from.min(from + step * CELL as f32).floor();
        let start = from - base;
        let time = length.wrapping_add_signed(base as isize) + 3;
        let mut near = [0f32; CELL + 4];
        let n = to.len();
        ring.get(part.clock, time, part.age, &mut near[..n + 4]);
        let steps = &STEPS[part.at..part.at + n];
        let is_past = |at: f32| start + step * at >= 1.;
        let first = is_past(steps[0]);
        let split = match is_past(steps[n - 1]) == first {
            true => n,
            false => steps
                .iter()
                .position(|at| is_past(*at) != first)
                .unwrap_or(n),
        };
        for (range, is_past) in [(0..split, first), (split..n, !first)] {
            let shift = if is_past { 0 } else { 1 };
            let near = &near[range.start + shift..range.end + shift + 3];
            let start = start - if is_past { 1. } else { 0. };
            let n = range.len();
            let (d, c, b, a) = (&near[..n], &near[1..=n], &near[2..n + 2], &near[3..n + 3]);
            let (to, steps) = (&mut to[range.clone()], &steps[range]);
            for t in 0..n {
                let x = start + step * steps[t];
                let (a, b, c, d) = (a[t], b[t], c[t], d[t]);
                let bend = (2. - x) * (a - 2. * b + c) + (1. + x) * (b - 2. * c + d);
                to[t] = b + x * (c - b) + x * (x - 1.) * bend * (1. / 6.);
            }
        }
    }

    /// Takes what the diffusion has made, and gives the sum of the lines.
    #[inline(always)]
    pub fn run(&mut self, input: &Block, part: &Part) -> Stereo {
        let n = part.frames;
        let steps = &STEPS[part.at..part.at + n];
        let mut lines: Block = [[0.; CELL]; LINES];
        for (i, line) in lines.iter_mut().enumerate() {
            let line = &mut line[..n];
            let (now, next) = (part.now.lines[i], part.next.lines[i]);
            self.read(i, now, part, line);
            if part.is_fading && now != next {
                let mut other = [0.; CELL];
                self.read(i, next, part, &mut other[..n]);
                part.fade(line, &other);
            }
        }
        self.shimmer.run(&mut lines, part);
        let output = sum(&lines, n);
        for d in [8, 4, 2, 1] {
            for i in (0..LINES).filter(|i| i & d == 0) {
                let (a, b) = lines.split_at_mut(i + d);
                for (a, b) in a[i][..n].iter_mut().zip(&mut b[0][..n]) {
                    (*a, *b) = (*a + *b, *a - *b);
                }
            }
        }
        if self.turned != 0 {
            let (a, b) = lines.split_at_mut(LINES / 2);
            for ((a, b), [cos, sin]) in a.iter_mut().zip(b).zip(self.turn) {
                for t in 0..n {
                    let c = cos.at(steps[t]);
                    let s = sin.at(steps[t]);
                    (a[t], b[t]) = (c * a[t] - s * b[t], s * a[t] + c * b[t]);
                }
            }
        }
        match self.loss.is_moving {
            true => self.lose::<true>(&mut lines, steps),
            false => self.lose::<false>(&mut lines, steps),
        }
        let gain = |t: usize| self.input.at(0, steps[t]);
        for (i, line) in lines.iter_mut().enumerate() {
            for t in 0..n {
                line[t] += gain(t) * input[i][t];
            }
            self.rings[i].put(part.clock, &line[..n]);
        }
        output
    }

    /// The filters go along the frames, so here the sixteen samples of a frame lie together.
    #[inline(always)]
    fn lose<const MOVING: bool>(&mut self, lines: &mut Block, steps: &[f32]) {
        let row =
            |of: &[f32; 6 * LINES], k: usize| -> [f32; LINES] { from_fn(|i| of[k * LINES + i]) };
        let now: [_; 6] = from_fn(|k| row(&self.loss.now, k));
        let step: [_; 6] = from_fn(|k| row(&self.loss.step, k));
        let (mut low, mut high) = (self.low, self.high);
        let mut frames = [[0f32; LINES]; CELL];
        let frames = &mut frames[..steps.len()];
        for (i, line) in lines.iter().enumerate() {
            for (frame, x) in frames.iter_mut().zip(line) {
                frame[i] = *x;
            }
        }
        for (frame, at) in frames.iter_mut().zip(steps) {
            let k = |k: usize, i: usize| match MOVING {
                true => now[k][i] + step[k][i] * at,
                false => now[k][i],
            };
            for i in 0..LINES {
                let x = frame[i];
                let y = k(0, i) * x + low[i];
                low[i] = k(1, i) * x - k(2, i) * y;
                let z = k(3, i) * y + high[i];
                high[i] = k(4, i) * y - k(5, i) * z;
                frame[i] = z;
            }
        }
        for (i, line) in lines.iter_mut().enumerate() {
            for (frame, x) in frames.iter().zip(line) {
                *x = frame[i];
            }
        }
        (self.low, self.high) = (low, high);
    }
}

/// Even lines go to the left, odd ones to the right.
#[inline(always)]
pub(super) fn sum(lines: &Block, frames: usize) -> Stereo {
    let mut output = [[0.; CELL]; 2];
    for (i, line) in lines.iter().enumerate() {
        for (y, x) in output[i & 1][..frames].iter_mut().zip(line) {
            *y += OUTPUT_SIGNS[i] * x;
        }
    }
    output
}
