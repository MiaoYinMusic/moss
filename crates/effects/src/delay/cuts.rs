//! Low Cut and High Cut, both with 12 dB for each octave and without a bump, so that no
//! frequency can grow in the loop.
//!
//! The poles are those of the analogue filter, and the zeros give it the same level at 0 Hz, at
//! its corner and at the top of the spectrum: M. Vicanek, "Matched Second Order Digital
//! Filters" (2016).

use super::{
    SILENCE,
    glide::{Glide, Slope},
};
use std::f64::consts::TAU;

/// The factors of the input, now and one and two frames ago, and of the last two outputs.
pub(super) type Factors = [f64; 5];

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Keeps {
    Lows,
    Highs,
}

/// `q` is at least 0.5.
pub(super) fn matched(keeps: Keeps, hz: f64, q: f64, rate: f64) -> Factors {
    let w = TAU * hz.min(0.49 * rate) / rate;
    let loss = 0.5 / q;
    let a1 = -2. * (-loss * w).exp() * ((1. - loss * loss).sqrt() * w).cos();
    let a2 = (-2. * loss * w).exp();
    // The square of the level at each frequency is a mean of three numbers with these weights.
    let high = (w / 2.).sin().powi(2);
    let low = 1. - high;
    let between = 4. * low * high;
    let (at_0, at_top) = (1. + a1 + a2, 1. - a1 + a2);
    let corner = (at_0 * at_0 * low + at_top * at_top * high - 4. * a2 * between) * q * q;
    match keeps {
        Keeps::Lows => {
            let top = ((corner - at_0 * at_0 * low) / high).max(0.).sqrt();
            let b0 = (at_0 + top) / 2.;
            [b0, at_0 - b0, 0., a1, a2]
        }
        Keeps::Highs => {
            let b0 = corner.max(0.).sqrt() / (4. * high);
            [b0, -2. * b0, b0, a1, a2]
        }
    }
}

/// Two states for each side.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Filter([[f64; 2]; 2]);

impl Filter {
    #[inline(always)]
    pub fn run(&mut self, k: &Factors, x: [f64; 2]) -> [f64; 2] {
        let [z1, z2] = &mut self.0;
        let y = [k[0] * x[0] + z1[0], k[0] * x[1] + z1[1]];
        for i in 0..2 {
            z1[i] = k[1] * x[i] - k[3] * y[i] + z2[i];
            z2[i] = k[2] * x[i] - k[4] * y[i];
        }
        y
    }

    pub fn is_silent(&self) -> bool {
        self.0.as_flattened().iter().all(|x| x.abs() < SILENCE)
    }

    /// Between two cells.
    pub fn settle(&mut self) {
        self.0.as_flattened_mut().iter_mut().for_each(super::settle);
    }
}

/// Two filters in a row.
pub(super) struct Cuts {
    rate: f64,
    /// What each of them keeps, and its resonance.
    kinds: [(Keeps, f64); 2],
    /// In octaves. Halfway between the factors of two filters lies one that raises the level by
    /// up to 9 dB, so the corners move and each cell gets filters of its own.
    corners: Glide<2>,
    /// At the end of the cell.
    pub now: [Factors; 2],
    slopes: [[Slope; 5]; 2],
    pub is_moving: bool,
}

impl Cuts {
    pub fn new(rate: f64, way: usize, kinds: [(Keeps, f64); 2]) -> Self {
        Self {
            rate,
            kinds,
            corners: Glide::new(way),
            now: [[0.; 5]; 2],
            slopes: Default::default(),
            is_moving: false,
        }
    }

    /// In Hertz.
    pub fn set(&mut self, corners: [f64; 2], at_once: bool) {
        self.corners.set(corners.map(f64::log2), at_once);
        if at_once {
            self.now = self.factors();
        }
    }

    fn factors(&self) -> [Factors; 2] {
        let corners = self.corners.now().map(f64::exp2);
        [0, 1].map(|i| {
            let (keeps, q) = self.kinds[i];
            matched(keeps, corners[i], q, self.rate)
        })
    }

    pub fn begin_cell(&mut self, frames: usize) {
        self.corners.begin_cell(frames);
        self.is_moving = self.corners.is_moving;
        if self.is_moving {
            let now = self.factors();
            let from = std::mem::replace(&mut self.now, now);
            for (cut, slopes) in self.slopes.iter_mut().enumerate() {
                for (i, slope) in slopes.iter_mut().enumerate() {
                    *slope = Slope::new(from[cut][i], self.now[cut][i], frames);
                }
            }
        }
    }

    #[inline(always)]
    pub fn at(&self, frame: f64) -> [Factors; 2] {
        self.slopes
            .map(|slopes| slopes.map(|slope| slope.at(frame)))
    }
}
