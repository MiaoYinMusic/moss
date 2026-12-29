//! Process delay lines and feedback.

use crate::{Dsp, Frame, Ramp, Settings, flush, pole};
use std::f64::consts::TAU;

/// Reset by forgetting which samples are valid. The longest synced echo
/// can occupy 18 seconds, much too much to zero during a transport jump.
pub(super) struct Line {
    buffer: Box<[f64]>,
    cursor: usize,
    valid: usize,
    remaining: usize,
}

impl Line {
    pub fn new(length: f64) -> Self {
        Self {
            buffer: vec![0.; length.ceil() as usize + 4].into_boxed_slice(),
            cursor: 0,
            valid: 0,
            remaining: 0,
        }
    }
    pub fn reset(&mut self) {
        self.valid = 0;
        self.remaining = 0;
    }
    pub fn empty(&self) -> bool {
        self.remaining == 0
    }
    pub fn push(&mut self, x: f64) {
        // Below -300 dB there is no useful tail left to recirculate.
        let x = if x.abs() > 1e-15 { x } else { 0. };
        self.remaining = if x == 0. {
            self.remaining.saturating_sub(1)
        } else {
            self.buffer.len()
        };
        self.buffer[self.cursor] = x;
        self.cursor += 1;
        if self.cursor == self.buffer.len() {
            self.cursor = 0;
        }
        self.valid = (self.valid + 1).min(self.buffer.len());
    }
    pub fn at(&self, age: usize) -> f64 {
        if age > self.valid {
            return 0.;
        }
        let index = if self.cursor >= age {
            self.cursor - age
        } else {
            self.cursor + self.buffer.len() - age
        };
        self.buffer[index]
    }
    // Four-point Lagrange interpolation keeps repeated trips through the
    // reverb network from progressively darkening the middle register.
    pub fn cubic(&self, time: f64) -> f64 {
        let n = time as usize;
        let t = time - n as f64;
        let [a, b, c, d] = [self.at(n - 1), self.at(n), self.at(n + 1), self.at(n + 2)];
        b + t * (c - b)
            + t * (t - 1.) * ((2. - t) * (a - 2. * b + c) + (1. + t) * (b - 2. * c + d)) / 6.
    }
    pub fn read(&self, time: f64) -> f64 {
        let n = time as usize;
        let t = time - n as f64;
        let a = self.at(n);
        a + (self.at(n + 1) - a) * t
    }
}

/// Two stationary read heads. Finish the current fade before accepting
/// another destination, so rapid edits never throw away an audible head.
pub(super) struct Heads<const N: usize> {
    current: Ramp<N>,
    fade: Ramp<1>,
    next: [f64; N],
    requested: [f64; N],
    frames: usize,
}

impl<const N: usize> Heads<N> {
    pub fn set(&mut self, times: [f64; N], frames: usize, tape: bool) {
        self.requested = times;
        self.frames = frames;
        if frames == 0 {
            self.current.set(times, 0);
            self.fade.set([0.], 0);
        } else if self.fade.left == 0 {
            if tape {
                self.current.set(times, frames);
            } else if self.current.value != times {
                self.start();
            }
        }
    }
    fn start(&mut self) {
        self.current.set(self.current.value, 0);
        self.next = self.requested;
        self.fade.set([0.], 0);
        self.fade.set([1.], self.frames);
    }
    pub fn advance(&mut self) -> ([f64; N], [f64; N], f64) {
        if self.fade.left == 0 {
            return (*self.current.next(), self.next, 0.);
        }
        let mix = self.fade.next()[0];
        let result = (self.current.value, self.next, mix);
        if self.fade.left == 0 {
            self.current.set(self.next, 0);
            if self.next != self.requested {
                self.start();
            }
        }
        result
    }
}

#[derive(Default)]
pub(super) struct Tone {
    low: f64,
    high: f64,
}
impl Tone {
    pub fn empty(&self) -> bool {
        self.low == 0. && self.high == 0.
    }
    pub fn filter(&mut self, x: f64, hp: f64, lp: f64) -> f64 {
        self.low = flush(self.low + hp * (x - self.low));
        self.high = flush(self.high + lp * (x - self.low - self.high));
        self.high
    }
}

pub(super) struct Delay {
    lines: [Line; 2],
    tone: [Tone; 2],
    heads: Heads<2>,
    controls: Ramp<7>,
    phase: f64,
    speed: f64,
}

impl Delay {
    pub fn new(rate: f64) -> Self {
        Self {
            lines: std::array::from_fn(|_| Line::new(rate * 18.01)),
            tone: Default::default(),
            heads: Default::default(),
            controls: Default::default(),
            phase: 0.,
            speed: TAU * 0.37 / rate,
        }
    }
}

fn saturate(x: f64) -> f64 {
    // Unity slope up to -2 dB. Even runaway feedback stays below 1.6.
    let excess = x.abs() - 0.8;
    if excess <= 0. {
        x
    } else {
        (0.8 + 0.8 * excess / (0.8 + excess)).copysign(x)
    }
}

impl Dsp for Delay {
    fn has_pending_echo(&self) -> bool {
        // Only the part that the read heads can still reach matters.
        self.lines.iter().enumerate().any(|(i, line)| {
            let time = self.heads.requested[i].max(self.heads.current.value[i]);
            let depth = self.controls.target[4].max(self.controls.value[4]);
            line.buffer.len() - line.remaining < (time + depth).ceil() as usize
        })
    }

    fn listens(&self, v: &[f64]) -> bool {
        v[0] != 0.
    }
    fn at_rest(&self) -> bool {
        self.lines.iter().all(Line::empty) && self.tone.iter().all(Tone::empty)
    }
    fn reset(&mut self) {
        for line in &mut self.lines {
            line.reset();
        }
        self.tone = Default::default();
        self.phase = 0.;
    }
    fn configure(&mut self, v: &[f64], s: Settings) {
        let note = v[1] as usize;
        let beats = (1 << (note / 3)) as f64 / 16. * [2. / 3., 1., 1.5][note % 3];
        let time = s.rate
            * if v[0] == 0. {
                v[2] * 0.001
            } else {
                beats * 60. / s.bpm
            };
        // Offset shortens one side, leaving the other exactly on the beat.
        let offset = v[5] * 0.01;
        self.heads.set(
            [time * (1. - offset.max(0.)), time * (1. + offset.min(0.))],
            s.glide,
            v[9] == 0.,
        );
        self.controls.set(
            [
                v[3] * 0.01,
                v[4],
                pole(v[6], s.rate),
                pole(v[7], s.rate),
                v[8] * 0.00003 * s.rate,
                v[10] * 0.01,
                v[11] * 0.01,
            ],
            s.glide,
        );
    }
    fn tick(&mut self, x: Frame) -> Frame {
        let &[feedback, ping, hp, lp, depth, dry, wet] = self.controls.next();
        let (a, b, mix) = self.heads.advance();
        let offset = if depth == 0. {
            0.
        } else {
            depth * self.phase.sin()
        };
        self.phase += self.speed;
        if self.phase >= TAU {
            self.phase -= TAU;
        }
        let mut echo = [0.; 2];
        for i in 0..2 {
            let delta = if i == 0 { offset } else { -offset };
            let line = &self.lines[i];
            let y = line.read((a[i] + delta).max(1.));
            echo[i] = if mix == 0. {
                y
            } else {
                y + mix * (line.read((b[i] + delta).max(1.)) - y)
            };
        }
        let input = [x[0] + 0.5 * ping * (x[1] - x[0]), x[1] * (1. - ping)];
        for i in 0..2 {
            let repeat = echo[i] + ping * (echo[1 - i] - echo[i]);
            let filtered = self.tone[i].filter(repeat, hp, lp);
            self.lines[i].push(input[i] + saturate(feedback * filtered));
        }
        [x[0] * dry + echo[0] * wet, x[1] * dry + echo[1] * wet]
    }
}

impl<const N: usize> Default for Heads<N> {
    fn default() -> Self {
        Self {
            current: Default::default(),
            fade: Default::default(),
            next: [0.; N],
            requested: [0.; N],
            frames: 0,
        }
    }
}
