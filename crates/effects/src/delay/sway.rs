//! What moves the heads all the time. It is a function of the place in the song, so that
//! somebody who starts in the middle, and every bounce, hears the same.

use super::glide::{Cell, Slope};
use moss_sound_kit::sine;

/// Modulation goes this many seconds to each side.
const DEPTH: f64 = 0.003;
/// The rate at which it always went until 0.2.13. Faster ones go less far, or they would be a
/// bend of the pitch and no movement.
const USUAL: f64 = 0.37;
/// A head never comes closer to the newest frame than with this share of its time.
const MOST: f64 = 0.45;
/// What a change leaves between the old way and the new one dies away with this many seconds.
const SLIP: f64 = 0.3;

/// The knobs that count here.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Movement {
    /// From 0 to 1.
    pub depth: f64,
    /// Turns in a second.
    pub speed: f64,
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

/// Every wave that follows Rate makes a whole number of turns in one of these, so one phase is
/// enough for all of them.
fn turns(movement: &Movement, seconds: f64) -> f64 {
    0.5 * movement.speed * seconds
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
        let Movement { depth, speed } = self.movement;
        if depth == 0. {
            return 0.;
        }
        let phase = turns(&self.movement, seconds) + self.ahead;
        let far = DEPTH * depth * (USUAL / speed).min(1.).sqrt();
        let sway = if side == 0 { far } else { -far } * sine(2. * phase);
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
        let before = turns(&self.movement, from) + self.ahead;
        let turns_faster = movement.speed != self.movement.speed;
        let is_changed = has_changed || cell.is_elsewhere || movement != self.movement;
        self.movement = movement;
        if cell.is_elsewhere {
            self.ahead = 0.;
        } else if turns_faster {
            // The phase goes on from where it is.
            let ahead = before - turns(&movement, from);
            self.ahead = ahead - ahead.round();
        }
        let is_moving = movement.depth != 0. || self.slip != [0.; 2] || self.now != [0.; 2];
        if !is_moving {
            self.follow(turns_faster, to - from);
            self.slopes = None;
            return;
        }
        if is_changed {
            self.slip = [0, 1].map(|side| self.now[side] - self.wave(from, side, at[side]));
        }
        self.follow(turns_faster, to - from);
        let lasts = (1. - (to - from) / SLIP).max(0.);
        let slopes = [0, 1].map(|side| {
            self.slip[side] *= lasts;
            if self.slip[side].abs() < 1e-4 {
                self.slip[side] = 0.;
            }
            let now = self.wave(to, side, at[side]) + self.slip[side];
            Slope::new(
                std::mem::replace(&mut self.now[side], now),
                now,
                cell.frames,
            )
        });
        self.slopes = Some(slopes);
    }

    /// Once Rate stands still, the phase goes back to where the song has it, by a tenth of its
    /// speed at most.
    fn follow(&mut self, turns_faster: bool, seconds: f64) {
        if !turns_faster {
            let most = 0.1 * turns(&self.movement, seconds);
            self.ahead -= self.ahead.clamp(-most, most);
        }
    }
}
