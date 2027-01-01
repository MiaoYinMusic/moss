//! Echoes of one or both sides, that go around in a loop.
//!
//! The settings move on a grid of 64 frames that lies on the song. Within a cell everything
//! goes in straight lines.

mod cuts;
mod diffusion;
mod echoes;
mod glide;
mod heads;
mod line;
pub(super) mod presets;
mod stage;
mod sway;
#[cfg(test)]
mod tests;

use crate::{Dsp, Frame, Seen, Settings, ducker::Ducker};
use cuts::{Cuts, Filter, Keeps};
use diffusion::{Diffusion, Places};
pub use echoes::{Echo, delay_echoes, delay_times};
use glide::{CELL, Cell, Glide, Slope, smooth};
use heads::Heads;
use line::Line;
pub use presets::PRESETS;
use stage::{Character, Stage};
use std::f64::consts::FRAC_1_SQRT_2;
use sway::{Movement, Sway};

/// Below this, −300 dB, there is no useful tail left to go around again. Smaller numbers would
/// make a processor slow.
const SILENCE: f64 = 1e-15;
/// In seconds: a dotted whole note at 20 BPM, and room for what sways.
const LONGEST: f64 = 18.1;
/// How long a knob takes to where it was turned.
const GLIDE: f64 = 0.020;
/// For so many seconds the loudest moment of the input counts for Ducking. With 5, noise 50 dB
/// below a voice pushes the echoes down again before the next phrase.
const MEMORY: f64 = 20.;

/// What the knobs say, in the units of the sound.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Knobs {
    /// Milliseconds.
    times: [f64; 2],
    feedback: f64,
    ping_pong: f64,
    /// Hertz.
    cuts: [f64; 2],
    movement: Movement,
    glides: bool,
    dry: f64,
    wet: f64,
    character: Character,
    /// Decibels.
    drive: f64,
    diffusion: f64,
    width: f64,
    input: f64,
    freezes: bool,
    /// Decibels, and seconds.
    ducking: f64,
    release: f64,
}

/// What goes in straight lines from one value to the next.
const LEVELS: usize = 9;

impl Knobs {
    fn new(value: &dyn Fn(u16) -> f64, bpm: f64) -> Self {
        let share = |id| value(id) * 0.01;
        let character = Character::of(value(12));
        Self {
            times: delay_times(value, bpm),
            feedback: share(3),
            ping_pong: value(4),
            cuts: [value(6), value(7)],
            movement: Movement {
                depth: share(8),
                speed: value(14),
                is_tape: character == Character::Tape,
            },
            glides: character != Character::Digital || value(9) == 0.,
            dry: share(10),
            wet: share(11),
            character,
            drive: value(13),
            diffusion: share(15),
            width: share(20),
            input: share(21),
            freezes: value(22) != 0.,
            ducking: value(23),
            release: value(24) * 0.001,
        }
    }

    /// At the ends of their ranges the cuts are off.
    fn levels(&self, holds: bool) -> [f64; LEVELS] {
        let is_on = |is_on: bool| f64::from(u8::from(is_on));
        [
            self.feedback,
            self.ping_pong,
            self.dry,
            self.wet,
            is_on(self.cuts[0] > 20.),
            is_on(self.cuts[1] < 20000.),
            self.width,
            self.input,
            is_on(holds),
        ]
    }
}

/// What Freeze does. A curve sends its value also while the song stands. If that began a hold, a
/// passage under a frozen curve would play a held silence.
#[derive(Clone, Copy, PartialEq)]
enum Hold {
    Off,
    /// It was on where the song began, or without a sound to hold. It has to go off first.
    Refused,
    On,
}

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
    /// All settings are others since then, such as those of a preset.
    is_other: bool,
    /// So many frames of this cell are over, and so many it has.
    done: usize,
    frames: usize,
    /// Where the first cell after a start or a jump of the song begins.
    landed: i64,

    line: Line,
    heads: Heads,
    sway: Sway,
    diffusion: Diffusion,
    levels: Glide<LEVELS>,
    cuts: Cuts,
    filters: [Filter; 2],
    /// The constant part of each side, and how fast it is followed.
    constant: Frame,
    follows: f64,
    stage: Stage,
    hold: Hold,
    /// The frames of the loop that is held.
    held: [usize; 2],
    ducker: Ducker,
    /// So many frames it has slept, and up to where on the clock they are counted.
    skipped: i64,
    counted_to: i64,
    /// The loudest sample of the input in this cell so far.
    peak: f32,
    ducked: Slope,
    /// What a window sees of the part that has just run: the echoes alone.
    wet: [[f32; 2]; CELL],
}

impl Delay {
    pub fn new(rate: f64) -> Self {
        // In whole cells.
        let glide = (GLIDE * rate / CELL as f64).round() as usize * CELL;
        Self {
            rate,
            knobs: Knobs::default(),
            is_turned: false,
            is_new: true,
            is_playing: false,
            is_elsewhere: false,
            is_other: false,
            done: 0,
            frames: 0,
            landed: 0,
            line: Line::new(LONGEST * rate),
            heads: Heads::new(rate, glide),
            sway: Sway::new(rate),
            diffusion: Diffusion::new(rate, glide),
            levels: Glide::new(glide),
            cuts: Cuts::new(
                rate,
                glide,
                [Keeps::Highs, Keeps::Lows].map(|keeps| (keeps, FRAC_1_SQRT_2)),
            ),
            filters: Default::default(),
            constant: [0.; 2],
            follows: crate::pole(5., rate),
            stage: Stage::new(rate, glide),
            hold: Hold::Off,
            held: [1; 2],
            ducker: Ducker::new(MEMORY),
            skipped: 0,
            counted_to: 0,
            peak: 0.,
            ducked: Slope::still(1.),
            wet: [[0.; 2]; CELL],
        }
    }

    fn begin_cell(&mut self, clock: i64) {
        let border = clock - clock.rem_euclid(CELL as i64);
        // The callback decides where in a cell the first sound finds it, so it always begins at
        // its border. Only a song can begin anywhere.
        let start = border.max(self.landed);
        let end = border + CELL as i64;
        let frames = (end - start) as usize;
        (self.done, self.frames) = ((clock - start) as usize, frames);
        let cell = Cell {
            frames,
            from: start as f64 / self.rate,
            to: end as f64 / self.rate,
            is_elsewhere: std::mem::take(&mut self.is_elsewhere),
        };
        let is_new = std::mem::take(&mut self.is_new);
        let is_turned = std::mem::take(&mut self.is_turned) || is_new;
        if is_turned {
            self.take(is_new, cell);
        }
        let knobs = &self.knobs;
        self.levels.begin_cell(frames);
        self.cuts.begin_cell(frames);
        self.filters.iter_mut().for_each(Filter::settle);
        self.constant.iter_mut().for_each(settle);
        self.stage.begin_cell(frames);
        let at = self.heads.at();
        self.sway.begin_cell(cell, knobs.movement, is_turned, at);
        let is_jump = cell.is_elsewhere || std::mem::take(&mut self.is_other);
        self.heads.begin_cell(frames, knobs.glides, is_jump);
        let sway = self
            .sway
            .slopes
            .map_or([0.; 2], |sway| sway.map(|s| s.from));
        let places = Places {
            times: knobs.times,
            at: self.heads.place(),
            new_head: self
                .heads
                .fade
                .filter(|(_, fade)| fade.from == 0.)
                .map(|(next, _)| next),
            sway,
            stand: self.heads.stand(),
        };
        self.diffusion
            .begin_cell(frames, knobs.diffusion, &places, &self.line);
        // The first cell after sleep already counts its frames before the wake-up.
        let skipped = std::mem::take(&mut self.skipped) - self.done as i64;
        if skipped > 0 {
            self.ducker.age(skipped as f64 / self.rate);
        }
        let peak = std::mem::take(&mut self.peak);
        let lasts = cell.to - cell.from;
        let [from, to] = self
            .ducker
            .begin_cell(peak, lasts, knobs.ducking, knobs.release);
        self.ducked = Slope::new(from, to, frames);
    }

    /// Follows the knobs from this cell on.
    fn take(&mut self, is_new: bool, cell: Cell) {
        let knobs = &self.knobs;
        let times = knobs.times.map(|ms| (ms * 0.001 * self.rate).round());
        if !knobs.freezes {
            self.hold = Hold::Off;
        } else if self.hold == Hold::Off {
            let sounds = self.line.sounds_within(times);
            self.hold = if cell.is_elsewhere || is_new || !sounds {
                Hold::Refused
            } else {
                Hold::On
            };
            self.held = times.map(|frames| frames as usize);
        }
        self.levels.set(knobs.levels(self.hold == Hold::On), is_new);
        self.cuts.set(knobs.cuts, is_new);
        self.stage.set(knobs.character, knobs.times, is_new);
        self.stage.turn(knobs.drive, knobs.feedback, is_new);
        let late = self.stage.frames();
        self.heads.set(times.map(|frames| (frames - late).max(2.)));
        if is_new {
            self.heads.arrive();
            let at = self.heads.at();
            self.sway.arrive(knobs.movement, cell.from, at);
            self.diffusion.arrive(knobs.diffusion, knobs.times);
        }
    }
}

/// Between two cells.
fn settle(x: &mut f64) {
    if x.abs() < SILENCE {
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

/// From one to the other. Exact at both ends.
#[inline(always)]
fn between(a: Frame, b: Frame, share: f64) -> Frame {
    if share == 1. {
        b
    } else {
        [0, 1].map(|i| a[i] + share * (b[i] - a[i]))
    }
}

impl Dsp for Delay {
    const CELL: usize = CELL;

    fn begin_cells(&mut self, song: Option<i64>, clock: i64) -> Option<i64> {
        // Count the gap before the clock takes the new place of the song.
        self.skipped += clock - self.counted_to;
        self.counted_to = clock;
        let was_playing = std::mem::replace(&mut self.is_playing, song.is_some());
        if was_playing != song.is_some() {
            self.is_elsewhere = true;
            if self.hold == Hold::On {
                self.hold = Hold::Refused;
                self.is_turned = true;
            }
        }
        let place = song?;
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
        self.landed = place + (self.frames - self.done) as i64;
        self.counted_to = place;
        Some(place)
    }

    fn listens_to_tempo(&self, v: &[f64]) -> bool {
        v[0] != 0.
    }

    fn configure(&mut self, v: &[f64], s: Settings) {
        // 19 is free.
        let value = |id: u16| v[usize::from(if id < 19 { id } else { id - 1 })];
        self.knobs = Knobs::new(&value, s.bpm);
        self.is_turned = true;
        self.is_other |= s.is_other;
        self.is_new |= s.glide == 0;
    }

    fn tick(&mut self, _: Frame) -> Frame {
        unreachable!("it works in cells")
    }

    fn run(&mut self, clock: i64, l: &mut [f32], r: &mut [f32]) {
        self.skipped += clock - self.counted_to;
        self.counted_to = clock + l.len() as i64;
        let mut at = 0;
        while at < l.len() {
            if self.done == self.frames {
                self.begin_cell(clock + at as i64);
            }
            let to = l.len().min(at + self.frames - self.done);
            let (l, r) = (&mut l[at..to], &mut r[at..to]);
            if self.knobs.ducking > 0. {
                self.peak = self.peak.max(crate::peak(l)).max(crate::peak(r));
            }
            // The last frame of a cell is the end of its lines.
            for (i, (l, r)) in l.iter_mut().zip(r).enumerate() {
                let x = [f64::from(*l), f64::from(*r)];
                let (y, wet) = self.frame((self.done + 1 + i) as f64, x);
                [*l, *r] = y.map(|y| y as f32);
                self.wet[at + i] = wet.map(|wet| wet as f32);
            }
            self.done += to - at;
            at = to;
        }
    }

    fn has_pending_echo(&self) -> bool {
        // Only the part that the heads can still reach matters.
        let sway = self.sway.slopes.map_or(0., |_| sway::FARTHEST * self.rate);
        self.hold == Hold::On
            || self.line.sounds_within([self.heads.farthest() + sway; 2])
            || !self.diffusion.is_silent()
    }

    fn at_rest(&self) -> bool {
        self.hold != Hold::On
            && self.line.is_empty()
            && self.heads.stand()
            && self.levels.is_still()
            && self.filters.iter().all(Filter::is_silent)
            && self.constant == [0.; 2]
            && self.diffusion.is_silent()
            && self.stage.is_silent()
    }

    fn reset(&mut self) {
        self.line.forget();
        self.diffusion.forget();
        self.filters = Default::default();
        self.constant = [0.; 2];
        self.hold = Hold::Off;
        self.ducker = Ducker::new(MEMORY);
        (self.skipped, self.counted_to) = (0, 0);
        self.peak = 0.;
        self.is_new = true;
        (self.done, self.frames) = (0, 0);
        self.landed = 0;
    }

    /// All of it is silent by now, and only the ducker remembers how loud the voice was.
    fn sleep(&mut self) {
        self.is_new = true;
        self.done = self.frames;
    }

    fn seen(&mut self) -> Seen {
        Seen {
            reduction: self.ducker.reduction as f32,
            ..Seen::default()
        }
    }

    fn is_held(&self) -> bool {
        self.hold == Hold::On
    }

    fn picture(&self, i: usize, _: &[f32], _: &[f32]) -> [f32; 2] {
        self.wet[i]
    }
}

impl Delay {
    /// What comes out, and the echoes in it.
    #[inline(always)]
    fn frame(&mut self, frame: f64, x: Frame) -> (Frame, Frame) {
        let [feedback, ping_pong, dry, wet, low, high, width, input, hold] =
            self.levels.slopes.map(|slope| slope.at(frame));
        let mut heard = self.read(frame);

        let moving = self.cuts.is_moving.then(|| self.cuts.at(frame));
        let cuts = moving.as_ref().unwrap_or(&self.cuts.now);
        for ((filter, cut), share) in self.filters.iter_mut().zip(cuts).zip([low, high]) {
            if share == 0. {
                *filter = Filter::default();
            } else {
                heard = between(heard, filter.run(cut, heard), share);
            }
        }

        let machine = smooth(self.stage.presence.at(frame));
        let mut moving = [0.; 2];
        for i in 0..2 {
            moving[i] = heard[i] - self.constant[i];
            self.constant[i] += self.follows * moving[i];
            // A curve adds a constant part of its own, and nobody hears it.
            heard[i] -= machine * self.constant[i];
        }
        // Without the last factor, the highest tones would go around a little louder each time.
        let loops = feedback * (1. - 0.5 * self.follows);
        let back = [0, 1].map(|i| loops * (moving[i] + ping_pong * (moving[1 - i] - moving[i])));
        let new = [
            input * (x[0] + 0.5 * ping_pong * (x[1] - x[0])),
            input * x[1] * (1. - ping_pong),
        ];
        let clean = [0, 1].map(|i| saturate(back[i]));
        let mut next = [0, 1].map(|i| new[i] + clean[i]);
        if machine > 0. {
            let back = between(clean, back, self.stage.takes_all(frame));
            next = between(next, self.stage.run(frame, new, back), machine);
        }
        if hold > 0. {
            // The line writes itself again, one loop later.
            let [l, r] = [0, 1].map(|i| self.line.at(self.held[i], i));
            let again = [l + ping_pong * (r - l), r + ping_pong * (l - r)];
            next = between(next, again, hold);
        }
        self.line.put(next);

        let wet = wet * self.ducked.at(frame);
        let side = 0.5 * (1. - width) * (heard[1] - heard[0]);
        let wet = [(heard[0] + side) * wet, (heard[1] - side) * wet];
        ([0, 1].map(|i| x[i] * dry + wet[i]), wet)
    }

    /// What the heads read, clear or washed.
    #[inline(always)]
    fn read(&mut self, frame: f64) -> Frame {
        let sway = self
            .sway
            .slopes
            .map_or([0.; 2], |sway| sway.map(|s| s.at(frame)));
        let at = [0, 1].map(|side| self.heads.slopes[side].at(frame) + sway[side]);
        let next = (self.heads.fade.as_ref()).map(|(next, fade)| {
            (
                [next[0] + sway[0], next[1] + sway[1]],
                smooth(fade.at(frame)),
            )
        });
        let read = |line: &Line, earlier: Frame, next: Option<(Frame, f64)>| {
            [0, 1].map(|side| {
                let read = |at: f64| line.between((at - earlier[side]).max(2.), side);
                let sound = read(at[side]);
                next.map_or(sound, |(next, fade)| {
                    sound + fade * (read(next[side]) - sound)
                })
            })
        };
        if !self.diffusion.is_on() {
            return read(&self.line, [0.; 2], next);
        }
        let earlier = self.diffusion.earlier.map(|slope| slope.at(frame));
        let wash_next = next.filter(|_| !self.diffusion.wash_old_head);
        let washed = read(&self.line, earlier, wash_next);
        let washed = self.diffusion.run(frame, washed);
        let presence = smooth(self.diffusion.presence.at(frame));
        if presence == 1. {
            washed
        } else {
            between(read(&self.line, [0.; 2], next), washed, presence)
        }
    }
}
