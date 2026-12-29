//! What moves the heads all the time. It is a function of the place in the song, so that
//! somebody who starts in the middle, and every bounce, hears the same.

use super::glide::{Cell, Slope};
use moss_sound_kit::{scatter, sine};
use std::f64::consts::TAU;

/// Modulation goes this many seconds to each side.
const DEPTH: f64 = 0.003;
/// The rate at which it always went until 0.2.13. Faster ones go less far, or they would be a
/// bend of the pitch and no movement.
const USUAL: f64 = 0.37;
/// A head never comes closer to the newest frame than with this share of its time.
const MOST: f64 = 0.45;
/// What a change leaves between the old way and the new one dies away with this many seconds.
const SLIP: f64 = 0.3;
/// No head goes further than this many seconds.
pub(super) const FARTHEST: f64 = 0.030;

/// The knobs that count here.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Movement {
    /// From 0 to 1. For a tape, how worn the machine is.
    pub depth: f64,
    /// Turns in a second.
    pub speed: f64,
    pub is_tape: bool,
}

pub(super) struct Sway {
    rate: f64,
    movement: Movement,
    /// How many turns the phase is ahead of where the song has it.
    ahead: f64,
    slip: [f64; 2],
    /// Between two cells, in frames.
    now: [f64; 2],
    /// In this cell. `None` if nothing moves.
    pub slopes: Option<[Slope; 2]>,
}

impl Movement {
    /// Every wave that follows Rate makes a whole number of turns in one of these, so one phase
    /// is enough for all of them.
    fn turns(&self, seconds: f64) -> f64 {
        0.5 * self.speed * seconds
    }

    fn moves(&self) -> bool {
        self.is_tape || self.depth != 0.
    }

    /// How far a tape is ahead at a moment of the song, in seconds. The shares are those of the
    /// speed: 0.5 % from the capstan, less from the other wheels, and a wander.
    fn tape(&self, seconds: f64, phase: f64, side: usize) -> f64 {
        let follows = |share: f64, turns: f64, start: f64| {
            share / (TAU * 0.5 * turns * self.speed) * sine(turns * phase + start)
        };
        let alone =
            |share: f64, hz: f64, start: f64| share / (TAU * hz) * sine(hz * seconds + start);
        let mut ahead = follows(0.005, 3., 0.)
            + follows(0.002, 6., 0.2)
            + alone(0.0015, 6.3, 0.06)
            + alone(0.001, 9.7, 0.33)
            + 0.0008 * wander(0.8 * seconds);
        if side == 1 {
            ahead += follows(0.0009, 5., 0.4);
        }
        (0.1 + 0.9 * self.depth) * ahead
    }
}

/// Between −1 and 1, somewhere else at each whole number and smooth between them.
fn wander(at: f64) -> f64 {
    let whole = at.floor();
    let t = at - whole;
    let [a, b] = [0, 1].map(|next| {
        let number = (whole as i64 + next) as u32;
        f64::from(scatter(number)) / 2_f64.powi(31) - 1.
    });
    a + (b - a) * t * t * (3. - 2. * t)
}

impl Sway {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            movement: Movement::default(),
            ahead: 0.,
            slip: [0.; 2],
            now: [0.; 2],
            slopes: None,
        }
    }

    /// Of one side, in frames. `at` is its time in frames.
    fn wave(&self, seconds: f64, side: usize, at: f64) -> f64 {
        let movement = &self.movement;
        if !movement.moves() {
            return 0.;
        }
        let phase = movement.turns(seconds) + self.ahead;
        let sway = if movement.is_tape {
            // What is heard now was recorded so long ago.
            let time = at / self.rate;
            let then = phase - movement.turns(time);
            movement.tape(seconds - time, then, side) - movement.tape(seconds, phase, side)
        } else {
            let far = DEPTH * movement.depth * (USUAL / movement.speed).min(1.).sqrt();
            let far = if side == 0 { far } else { -far };
            far * sine(2. * phase)
        };
        let most = MOST * at;
        (sway * self.rate).clamp(-most, most)
    }

    /// Nothing sounds that could be heard on the way to another place.
    pub fn arrive(&mut self, movement: Movement, seconds: f64, at: [f64; 2]) {
        self.movement = movement;
        self.ahead = 0.;
        self.slip = [0.; 2];
        self.now = [0, 1].map(|side| self.wave(seconds, side, at[side]));
    }

    /// `at` are the times of both sides in frames. `has_changed` says that something else than
    /// the movement is new.
    pub fn begin_cell(&mut self, cell: Cell, movement: Movement, has_changed: bool, at: [f64; 2]) {
        let Cell { from, to, .. } = cell;
        let before = self.movement.turns(from) + self.ahead;
        let turns_faster = movement.speed != self.movement.speed;
        let is_changed = has_changed || cell.is_elsewhere || movement != self.movement;
        self.movement = movement;
        if cell.is_elsewhere {
            self.ahead = 0.;
        } else if turns_faster {
            // The phase goes on from where it is.
            let ahead = before - movement.turns(from);
            self.ahead = ahead - ahead.round();
        }
        let is_moving = movement.moves() || self.slip != [0.; 2] || self.now != [0.; 2];
        if is_moving && is_changed {
            self.slip = [0, 1].map(|side| self.now[side] - self.wave(from, side, at[side]));
        }
        if !turns_faster {
            // Once Rate stands still, the phase goes back to where the song has it, by a tenth
            // of its speed at most.
            let most = 0.1 * movement.turns(to - from);
            self.ahead -= self.ahead.clamp(-most, most);
        }
        self.slopes = is_moving.then(|| {
            let lasts = (1. - (to - from) / SLIP).max(0.);
            [0, 1].map(|side| {
                let slip = self.slip[side] * lasts;
                self.slip[side] = if slip.abs() < 1e-4 { 0. } else { slip };
                let now = self.wave(to, side, at[side]) + self.slip[side];
                let before = std::mem::replace(&mut self.now[side], now);
                Slope::new(before, now, cell.frames)
            })
        });
    }
}
