//! Echoes of one or both sides, that go around in a loop.
//!
//! The settings move on a grid of 64 frames that lies on the song. Within a cell everything
//! goes in straight lines.

mod cuts;
mod echoes;
mod glide;
mod heads;
mod line;
pub(super) mod old;
mod sway;
#[cfg(test)]
mod tests;

use crate::{Dsp, Frame, Settings};
use cuts::{Cuts, Filter};
pub use echoes::{Echo, delay_echoes, delay_times};
use glide::{CELL, Cell, Glide};
use heads::Heads;
use line::Line;
use sway::{Movement, Sway};

/// In seconds: a dotted whole note at 20 BPM, and room for what sways.
const LONGEST: f64 = 18.1;
/// How long a knob takes to where it was turned.
const GLIDE: f64 = 0.020;

/// What the knobs say, in the units of the sound.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Knobs {
    /// Seconds.
    times: [f64; 2],
    feedback: f64,
    ping_pong: f64,
    /// Hertz.
    cuts: [f64; 2],
    movement: Movement,
    glides: bool,
    dry: f64,
    wet: f64,
}

impl Knobs {
    fn new(value: &dyn Fn(u16) -> f64, bpm: f64) -> Self {
        Self {
            times: echoes::times(value, bpm, 1.),
            feedback: value(3) * 0.01,
            ping_pong: value(4),
            cuts: [value(6), value(7)],
            movement: Movement {
                depth: value(8) * 0.01,
                speed: 0.37,
            },
            glides: value(9) == 0.,
            dry: value(10) * 0.01,
            wet: value(11) * 0.01,
        }
    }

    /// The numbers that go in straight lines. At the ends of their ranges the cuts are off.
    fn levels(&self) -> [f64; LEVELS] {
        let is_on = |is_on: bool| f64::from(u8::from(is_on));
        [
            self.feedback,
            self.ping_pong,
            self.dry,
            self.wet,
            is_on(self.cuts[0] > 20.),
            is_on(self.cuts[1] < 20000.),
        ]
    }
}

const LEVELS: usize = 6;

pub(super) struct Delay {
    rate: f64,
    knobs: Knobs,
    /// The knobs have changed since the last cell began.
    is_turned: bool,
    /// Nothing has sounded yet, so nothing has to glide.
    is_new: bool,
    is_playing: bool,
    /// The song has started, stopped or jumped since the last cell began.
    is_elsewhere: bool,
    /// So many frames of this cell are over, and so many it has.
    done: usize,
    frames: usize,
    /// Where the first cell after a start or a jump of the song begins.
    landed: u64,

    line: Line,
    heads: Heads,
    sway: Sway,
    levels: Glide<LEVELS>,
    cuts: Cuts,
    filters: [Filter; 2],
    /// The constant part of each side, and how fast it is followed.
    constant: Frame,
    follows: f64,
}

impl Delay {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            knobs: Knobs::default(),
            is_turned: false,
            is_new: true,
            is_playing: false,
            is_elsewhere: false,
            done: 0,
            frames: 0,
            landed: 0,
            line: Line::new(LONGEST * rate),
            heads: Heads::new(rate),
            sway: Sway::new(rate),
            levels: Glide::default(),
            cuts: Cuts::new(rate),
            filters: Default::default(),
            constant: [0.; 2],
            follows: crate::pole(5., rate),
        }
    }

    /// Frames of a glide, in whole cells.
    fn glide(&self) -> usize {
        (GLIDE * self.rate / CELL as f64).round() as usize * CELL
    }

    fn begin_cell(&mut self, clock: u64) {
        let border = clock - clock % CELL as u64;
        // The callback decides where in a cell the first sound finds it, so it always begins at
        // its border. Only a song can begin anywhere.
        let start = border.max(self.landed);
        let end = border + CELL as u64;
        (self.done, self.frames) = ((clock - start) as usize, (end - start) as usize);
        let cell = Cell {
            frames: self.frames,
            from: start as f64 / self.rate,
            to: end as f64 / self.rate,
            is_elsewhere: std::mem::take(&mut self.is_elsewhere),
        };
        let is_turned = std::mem::take(&mut self.is_turned);
        if is_turned || self.is_new {
            self.take();
        }
        if std::mem::take(&mut self.is_new) {
            self.heads.arrive();
            let (movement, at) = (self.knobs.movement, self.heads.at());
            self.sway.arrive(movement, cell.from, at);
        }
        let at = self.heads.at();
        self.sway
            .begin_cell(cell, self.knobs.movement, is_turned, at);
        self.heads
            .begin_cell(cell.frames, self.knobs.glides, cell.is_elsewhere);
        self.levels.begin_cell(cell.frames);
        self.cuts.begin_cell(cell.frames);
        self.filters.iter_mut().for_each(Filter::settle);
        self.constant.iter_mut().for_each(settle);
    }

    fn take(&mut self) {
        let frames = if self.is_new { 0 } else { self.glide() };
        self.levels.set(self.knobs.levels(), frames);
        self.cuts.set(self.knobs.cuts, frames);
        self.heads.set(
            self.knobs
                .times
                .map(|time| (time * self.rate).round().max(2.)),
        );
    }
}

/// Between two cells. No processor is slow with what is left.
fn settle(x: &mut f64) {
    if x.abs() < 1e-15 {
        *x = 0.;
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
    const CELL: usize = CELL;

    fn begin(&mut self, song: Option<i64>, clock: u64) -> Option<u64> {
        let was_playing = std::mem::replace(&mut self.is_playing, song.is_some());
        if was_playing != song.is_some() {
            self.is_elsewhere = true;
        }
        let place = song?.max(0) as u64;
        // The engine rounds the place of each block to a frame.
        if was_playing && place.abs_diff(clock) <= 2 {
            return None;
        }
        self.is_elsewhere = true;
        // Without a sound that goes on, all begins as in a bounce from here. Otherwise the lines
        // of this cell go on to their end, or what they move would jump there.
        self.is_new |= self.line.is_empty();
        if self.is_new {
            self.done = self.frames;
        }
        self.landed = place + (self.frames - self.done) as u64;
        Some(place)
    }

    fn listens(&self, v: &[f64]) -> bool {
        v[0] != 0.
    }

    fn configure(&mut self, v: &[f64], s: Settings) {
        self.knobs = Knobs::new(&|id| v[usize::from(id)], s.bpm);
        self.is_turned = true;
        self.is_new |= s.glide == 0;
    }

    fn tick(&mut self, _: Frame) -> Frame {
        unreachable!("it works in cells")
    }

    fn run(&mut self, clock: u64, l: &mut [f32], r: &mut [f32]) {
        let mut at = 0;
        while at < l.len() {
            if self.done == self.frames {
                self.begin_cell(clock + at as u64);
            }
            let to = l.len().min(at + self.frames - self.done);
            let (l, r) = (&mut l[at..to], &mut r[at..to]);
            // The last frame of a cell is the end of its lines.
            for (frame, (l, r)) in (self.done + 1..).zip(l.iter_mut().zip(r)) {
                let y = self.frame(frame as f64, [f64::from(*l), f64::from(*r)]);
                [*l, *r] = y.map(|y| y as f32);
            }
            self.done += to - at;
            at = to;
        }
    }

    fn has_pending_echo(&self) -> bool {
        // Only the part that the heads can still reach matters.
        let sway = self.sway.slopes.map_or(0., |_| 0.0045 * self.rate);
        self.line.sounds_within(self.heads.farthest() + sway)
    }

    fn at_rest(&self) -> bool {
        self.line.is_empty()
            && self.heads.stand()
            && self.levels.is_still()
            && self.filters.iter().all(Filter::is_silent)
            && self.constant == [0.; 2]
    }

    fn reset(&mut self) {
        self.line.forget();
        self.filters = Default::default();
        self.constant = [0.; 2];
        self.is_new = true;
        (self.done, self.frames) = (0, 0);
        self.landed = 0;
    }

    /// All of it is silent by now.
    fn sleep(&mut self) {
        self.is_new = true;
    }
}

impl Delay {
    #[inline(always)]
    fn frame(&mut self, frame: f64, x: Frame) -> Frame {
        let [feedback, ping_pong, dry, wet, low, high] =
            self.levels.slopes.map(|slope| slope.at(frame));
        let mut heard = [0.; 2];
        for (side, heard) in heard.iter_mut().enumerate() {
            let sway = self.sway.slopes.map_or(0., |slopes| slopes[side].at(frame));
            let read = |at: f64| self.line.between((at + sway).max(2.), side);
            *heard = read(self.heads.slopes[side].at(frame));
            if let Some((next, fade)) = &self.heads.fade {
                *heard += fade.at(frame) * (read(next[side]) - *heard);
            }
        }
        let moving = self.cuts.is_moving.then(|| self.cuts.at(frame));
        let cuts = moving.as_ref().unwrap_or(&self.cuts.now);
        for ((filter, cut), weight) in self.filters.iter_mut().zip(cuts).zip([low, high]) {
            if weight == 0. {
                *filter = Filter::default();
                continue;
            }
            let y = filter.run(cut, heard);
            heard = [0, 1].map(|i| {
                if weight == 1. {
                    y[i]
                } else {
                    heard[i] + weight * (y[i] - heard[i])
                }
            });
        }
        let mut back = [0.; 2];
        for i in 0..2 {
            let moving = heard[i] - self.constant[i];
            self.constant[i] += self.follows * moving;
            // Without this, the highest tones would go around a little louder each time.
            back[i] = moving * (1. - 0.5 * self.follows);
        }
        let input = [
            x[0] + 0.5 * ping_pong * (x[1] - x[0]),
            x[1] * (1. - ping_pong),
        ];
        self.line.put([0, 1].map(|i| {
            let back = back[i] + ping_pong * (back[1 - i] - back[i]);
            input[i] + saturate(feedback * back)
        }));
        [0, 1].map(|i| x[i] * dry + heard[i] * wet)
    }
}
