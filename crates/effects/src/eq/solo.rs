//! What one band hears, alone. It is no number of the song: only who listens here hears it.

use super::ear::{channels_of, part_of};
use super::section::{FLAT, Row};
use super::shapes::{EqChannels, EqType, Shape};
use crate::Frame;

/// A band and its shape.
type Part = (usize, Shape);

#[derive(Default)]
pub(super) struct Solo {
    /// The one that somebody has asked for, and how many frames that holds without another call.
    pub band: Option<usize>,
    left: usize,
    /// What is heard and what should be. Between two of them, the whole sound comes back.
    now: Option<Part>,
    goal: Option<Part>,
    share: f64,
    row: Row<2>,
}

impl Solo {
    pub fn is_on(&self) -> bool {
        self.band.is_some() || self.now.is_some()
    }
    pub fn call(&mut self, band: Option<usize>, frames: usize) {
        (self.band, self.left) = (band, frames);
    }
    /// It ends with its window, which cannot always say goodbye.
    pub fn wait(&mut self, frames: usize) {
        self.left = self.left.saturating_sub(frames);
        if self.left == 0 {
            self.band = None;
        }
    }

    /// Where the band is: its shape, its frequency in radians for each frame, and its Q.
    pub fn follow(&mut self, band: Option<(Shape, f64, f64)>, frames: usize) {
        let band = band.filter(|(shape, ..)| shape.kind != EqType::Tilt);
        self.goal = self.band.zip(band.map(|(shape, ..)| shape));
        let is_new = self.now != self.goal;
        if is_new && self.share == 0. {
            self.now = self.goal;
            self.row.clear();
        }
        if let Some((shape, w, q)) = band
            && self.now == self.goal
        {
            let filters = part_of(shape.kind, w, q).chain([FLAT]);
            self.row.glide(if is_new { 0 } else { frames }, filters);
        }
        self.row.flush();
    }

    /// `x` has come into the device, `y` would go out. `step` is the part of a fade in a frame.
    #[inline(never)]
    pub fn play(&mut self, x: Frame, y: Frame, step: f64) -> Frame {
        let Some((_, Shape { channels, .. })) = self.now else {
            return y;
        };
        let step = if self.now == self.goal { step } else { -step };
        self.share = (self.share + step).clamp(0., 1.);
        let [a, b] = self.row.tick(channels_of(channels, x));
        let alone = match channels {
            EqChannels::Stereo => [a, b],
            EqChannels::Left => [a, 0.],
            EqChannels::Right => [0., a],
            EqChannels::Mid | EqChannels::Side => [a, a],
        };
        std::array::from_fn(|i| y[i] + self.share * (alone[i] - y[i]))
    }
    pub fn is_silent(&self) -> bool {
        self.row.is_silent()
    }
    /// It goes on after a jump, but without what it has heard before.
    pub fn clear(&mut self) {
        (self.now, self.share) = (None, 0.);
        self.row.clear();
    }
}
