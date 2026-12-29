//! The delay that lets a device hear what comes, and what its detector hears for Listen.

use super::LOOKAHEAD_MS;
use crate::{Frame, millis};

pub(super) fn frames(choice: f64, rate: f64) -> usize {
    millis(LOOKAHEAD_MS[choice as usize], rate)
}

/// Another time fades in. It waits until everything that it needs has come in.
pub(super) struct Lookahead {
    ring: Box<[[Frame; 2]]>,
    at: usize,
    /// How many frames of the ring are of now.
    known: usize,
    now: usize,
    before: usize,
    wanted: usize,
    left: usize,
    fade: usize,
}

impl Lookahead {
    pub fn new(rate: f64) -> Self {
        let longest = LOOKAHEAD_MS.map(|ms| millis(ms, rate)).into_iter().max();
        Self {
            ring: vec![[[0.; 2]; 2]; longest.unwrap_or(0) + 1].into(),
            at: 0,
            known: 0,
            now: 0,
            before: 0,
            wanted: 0,
            left: 0,
            fade: 0,
        }
    }

    pub fn set(&mut self, frames: usize, glide: usize) {
        self.wanted = frames;
        if glide == 0 {
            (self.now, self.left) = (frames, 0);
        } else {
            self.fade = glide;
        }
    }

    /// Takes the sound and the key of now, and gives those of then.
    #[inline]
    pub fn push(&mut self, x: Frame, key: Frame) -> [Frame; 2] {
        if self.now == 0 && self.wanted == 0 && self.left == 0 {
            return [x, key];
        }
        self.pass([x, key])
    }

    fn pass(&mut self, x: [Frame; 2]) -> [Frame; 2] {
        let n = self.ring.len();
        self.ring[self.at] = x;
        self.known = (self.known + 1).min(n);
        if self.left == 0 && self.now != self.wanted && self.known > self.wanted {
            self.before = std::mem::replace(&mut self.now, self.wanted);
            self.left = self.fade;
        }
        let read = |late: usize| {
            let i = self.at + n - late;
            self.ring[if i >= n { i - n } else { i }]
        };
        let mut y = read(self.now);
        if self.left > 0 {
            self.left -= 1;
            let old = self.left as f64 / self.fade as f64;
            for (y, before) in y
                .iter_mut()
                .flatten()
                .zip(read(self.before).into_iter().flatten())
            {
                *y += old * (before - *y);
            }
        }
        self.at = if self.at + 1 == n { 0 } else { self.at + 1 };
        if self.now == 0 && self.wanted == 0 && self.left == 0 {
            self.clear();
        }
        y
    }

    /// Keeps the time.
    pub fn clear(&mut self) {
        self.ring.fill([[0.; 2]; 2]);
        (self.at, self.known, self.left) = (0, 0, 0);
        self.now = self.wanted;
    }
}
