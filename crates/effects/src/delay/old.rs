//! The line, the heads and the filter of the Delay until 0.2.13. Only Reverb uses them.

use crate::{Ramp, flush};

/// Reset by forgetting which samples are valid. The longest synced echo
/// can occupy 18 seconds, much too much to zero during a transport jump.
pub(crate) struct Line {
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
pub(crate) struct Heads<const N: usize> {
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
pub(crate) struct Tone {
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
