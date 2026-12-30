//! The room in which all pads stand.
//!
//! A network of eight delays with a matrix that keeps the energy, after Jean-Marc Jot and Antoine
//! Chaigne, Digital delay networks for designing artificial reverberators (1991), behind three
//! all-passes, after Manfred Schroeder, Natural sounding artificial reverberation (1962).

use super::{
    filter::{Filters, Pass, Shape},
    step::{FRAMES, Line},
};
use crate::wave::settle;
use moss_sound_kit::octaves;

const LINES: usize = 8;
/// In milliseconds. The next prime number of frames is taken.
const DELAYS: [f64; LINES] = [9.2, 11.6, 13.8, 16.4, 19., 21.9, 24.9, 27.6];
const PASSES: [f64; 3] = [1.7, 2.9, 4.3];
const PASS: f32 = 0.62;
/// How long the gate takes to close, in seconds.
const CLOSES: f64 = 0.03;
/// And how long to open again if it was still closing, so that it does not click.
const OPENS: f64 = 0.001;

pub struct Room {
    rate: f64,
    cut: Filters<1>,
    cut_shape: Shape<1>,
    passes: [Vec<f32>; 3],
    pass_places: [usize; 3],
    /// The lines beside each other. Its length is a power of two.
    lines: Box<[[f32; LINES]]>,
    lengths: [usize; LINES],
    at: usize,
    /// What a line keeps of its last sample, and how much comes back.
    dark: [f32; LINES],
    back: [f32; LINES],
    last: [f32; LINES],
    /// By how many decibels it can have died away since the last hit, in a step and in all.
    falls: f64,
    fallen: f64,
    gate: Gate,
}

/// Until it is so quiet, also behind everything that makes it louder.
const DEPTH: f64 = 125.;

#[derive(Clone, Copy)]
struct Gate {
    /// How loud the hit was that has opened it.
    opener: f32,
    age: u32,
    /// In frames. 0 is no gate.
    stays: u32,
    open: f32,
    opens: f32,
    closes: f32,
}

fn prime(milliseconds: f64, rate: f64) -> usize {
    let is_prime = |n: usize| {
        (2..)
            .take_while(|d| d * d <= n)
            .all(|d| !n.is_multiple_of(d))
    };
    let first = (milliseconds * 0.001 * rate + 0.5) as usize;
    (first..)
        .find(|n| is_prime(*n))
        .expect("there is always one more")
}

impl Room {
    pub fn new(rate: f64) -> Self {
        let lengths = DELAYS.map(|delay| prime(delay, rate));
        let longest = lengths[LINES - 1] + 1;
        let mut cut_shape = Shape::default();
        cut_shape.set(0, Pass::High, 150., std::f64::consts::FRAC_1_SQRT_2, rate);
        Self {
            rate,
            cut: Filters::default(),
            cut_shape,
            passes: PASSES.map(|delay| vec![0.; prime(delay, rate)]),
            pass_places: [0; 3],
            lines: vec![[0.; LINES]; longest.next_power_of_two()].into(),
            lengths,
            at: 0,
            dark: [0.; LINES],
            back: [0.; LINES],
            last: [0.; LINES],
            falls: 0.,
            fallen: DEPTH,
            gate: Gate {
                opener: 0.,
                age: 0,
                stays: 0,
                open: 1.,
                opens: (1. / (OPENS * rate)) as f32,
                closes: (1. / (CLOSES * rate)) as f32,
            },
        }
    }

    pub fn silence(&mut self) {
        self.empty();
        self.fallen = DEPTH;
        self.gate.open = 1.;
        self.gate.opener = 0.;
        self.gate.stays = 0;
    }

    /// Nothing of what was sent comes back.
    fn empty(&mut self) {
        self.cut = Filters::default();
        self.passes.iter_mut().for_each(|pass| pass.fill(0.));
        self.lines.fill([0.; LINES]);
        self.last = [0.; LINES];
    }

    /// `seconds` to -60 dB. At the end of the rate it falls four times as fast, so that what is
    /// over 8 kHz has less than half of the time.
    pub fn aim(&mut self, seconds: f64) {
        for n in 0..LINES {
            let around = self.lengths[n] as f64 / (seconds * self.rate);
            let [low, high] = [1., 4.].map(|by| octaves(-9.965_784_284_662_087 * around * by));
            self.dark[n] = ((low - high) / (low + high)) as f32;
            self.back[n] = (2. * low * high / (low + high)) as f32;
        }
        self.falls = 60. * FRAMES as f64 / (seconds * self.rate);
    }

    /// `stays` is Room Gate in milliseconds. A hit that sends little does not open it again.
    pub fn hit(&mut self, sent: f32, stays: f64) {
        if sent <= 0. {
            return;
        }
        self.fallen = 0.;
        if self.gate.open == 0. {
            // The lines still hold the last moment before it closed.
            self.empty();
            self.gate.open = 1.;
            self.gate.opener = 0.;
        }
        let gate = &mut self.gate;
        if gate.opener == 0. || sent >= gate.opener * 0.25 {
            gate.opener = sent;
            gate.age = 0;
            gate.stays = (stays * 0.001 * self.rate) as u32;
        }
    }

    /// Before the first frame of a step.
    pub fn next(&mut self, sends: bool) {
        if sends {
            self.fallen = 0.;
        } else {
            self.fallen = (self.fallen + self.falls).min(DEPTH);
        }
        settle(&mut self.last);
        self.cut.settle();
    }

    pub fn is_silent(&self) -> bool {
        self.fallen >= DEPTH
    }

    /// Whether the gate is open, from 0 to 1.
    pub fn open(&self) -> f32 {
        self.gate.open
    }

    /// Adds what comes back of `send`.
    pub fn render(&mut self, send: &[f32], sides: [&mut [f32]; 2], level: Line, first: usize) {
        if self.is_silent() {
            return;
        }
        let [left, right] = sides;
        let mask = self.lines.len() - 1;
        for (i, send) in send.iter().enumerate() {
            let [mut x] = self.cut.next(&self.cut_shape, [*send]);
            for (pass, place) in self.passes.iter_mut().zip(&mut self.pass_places) {
                let old = pass[*place];
                let new = x + PASS * old;
                // Nothing so small may go around for ever.
                pass[*place] = if new.abs() < 1e-20 { 0. } else { new };
                x = old - PASS * new;
                *place += 1;
                if *place == pass.len() {
                    *place = 0;
                }
            }
            let mut v = [0.; LINES];
            for n in 0..LINES {
                let old = self.lines[(self.at.wrapping_sub(self.lengths[n])) & mask][n];
                v[n] = self.back[n] * old + self.dark[n] * self.last[n];
            }
            self.last = v;
            let open = self.gate.next();
            let level = level.at(first + i) * open;
            left[i] += (v[0] + v[2] - v[4] + v[6]) * level;
            right[i] += (v[1] - v[3] + v[5] + v[7]) * level;
            // What was there when the gate closed must not come back when it opens.
            let keeps = if open > 0. { 0.353_553_4 } else { 0. };
            let each = mixed(v);
            let row = &mut self.lines[self.at & mask];
            for n in 0..LINES {
                let sign = if n % 2 == 0 { 1. } else { -1. };
                let new = each[n] * keeps + sign * x;
                row[n] = if new.abs() < 1e-20 { 0. } else { new };
            }
            self.at = self.at.wrapping_add(1);
        }
    }
}

impl Gate {
    #[inline(always)]
    fn next(&mut self) -> f32 {
        if self.stays == 0 || self.age < self.stays {
            self.age = self.age.saturating_add(1);
            self.open = (self.open + self.opens).min(1.);
        } else {
            self.open = (self.open - self.closes).max(0.);
        }
        self.open
    }
}

/// The matrix of Hadamard: each line hears all others.
#[inline(always)]
fn mixed(v: [f32; LINES]) -> [f32; LINES] {
    let [a, b, c, d, e, f, g, h] = v;
    let [a, b, c, d, e, f, g, h] = [a + b, a - b, c + d, c - d, e + f, e - f, g + h, g - h];
    let [a, b, c, d, e, f, g, h] = [a + c, b + d, a - c, b - d, e + g, f + h, e - g, f - h];
    [a + e, b + f, c + g, d + h, a - e, b - f, c - g, d - h]
}
