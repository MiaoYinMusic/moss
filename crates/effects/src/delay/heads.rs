//! Where the line is read, and how that place gets somewhere else.

use super::glide::Slope;

/// A change up to this many seconds moves the head: a bend of the pitch that nobody hears.
const SMALL: f64 = 0.002;
/// So does a larger one, up to this share of the time, if the one before it came at most so
/// many seconds ago. A tempo that rises does so in steps, one for each sixteenth, and at 20 BPM
/// they are 0.75 s apart. Two notes are further apart than this share, so whoever chooses one
/// gets a crossfade.
const PART: f64 = 0.1;
const SOON: f64 = 0.8;
/// How fast a head may move: up to an octave higher or lower.
const SLOWEST: f64 = -1.;
const FASTEST: f64 = 0.5;

/// One for each side. In frames before the one that is written now. A head that stands is on a
/// whole frame, because between two of them each round would lose highs.
pub(super) struct Heads {
    rate: f64,
    /// The frames of a crossfade to another place.
    way: usize,
    at: [f64; 2],
    goal: [f64; 2],
    /// The goal when a cell last looked.
    seen: [f64; 2],
    speed: [f64; 2],
    /// Frames since the goal has changed.
    since: f64,
    /// Frames for a move that is not a glide.
    left: f64,
    is_jump: bool,
    /// The other place of a crossfade, and how many frames of it are over.
    next: Option<([f64; 2], usize)>,

    /// In this cell.
    pub slopes: [Slope; 2],
    pub fade: Option<([f64; 2], Slope)>,
}

impl Heads {
    pub fn new(rate: f64, way: usize) -> Self {
        Self {
            rate,
            way,
            at: [2.; 2],
            goal: [2.; 2],
            seen: [2.; 2],
            speed: [0.; 2],
            since: f64::INFINITY,
            left: 0.,
            is_jump: false,
            next: None,
            slopes: [Slope::still(2.); 2],
            fade: None,
        }
    }

    /// In whole frames. It counts from the next cell.
    pub fn set(&mut self, goal: [f64; 2]) {
        self.goal = goal;
    }

    /// Nothing sounds that could be heard on the way.
    pub fn arrive(&mut self) {
        (self.at, self.seen) = (self.goal, self.goal);
        self.speed = [0.; 2];
        self.since = f64::INFINITY;
        self.is_jump = false;
        self.next = None;
    }

    /// At the beginning of a cell.
    pub fn at(&self) -> [f64; 2] {
        self.at
    }

    /// The farthest place that any of them reads now or soon.
    pub fn farthest(&self) -> f64 {
        let next = self.next.map_or([0.; 2], |(next, _)| next);
        [self.at, self.goal, next]
            .as_flattened()
            .iter()
            .fold(0., |a, b| a.max(*b))
    }

    /// Where both read in this cell, if they do not move in it.
    pub fn standing(&self) -> Option<[f64; 2]> {
        let stand = self.fade.is_none() && self.slopes.iter().all(|slope| slope.step == 0.);
        stand.then(|| self.slopes.map(|slope| slope.from))
    }

    pub fn stand(&self) -> bool {
        self.next.is_none() && self.at == self.goal
    }

    /// `glides`: like a tape. `is_jump`: the song has just started or jumped, or somebody has
    /// loaded a preset. A change that comes with it belongs to the new place or sound, so there is
    /// no way to it that could be heard.
    pub fn begin_cell(&mut self, frames: usize, glides: bool, is_jump: bool) {
        self.listen(glides, is_jump);
        self.since += frames as f64;
        if self.next.is_none() && std::mem::take(&mut self.is_jump) && self.at != self.goal {
            self.next = Some((self.goal, 0));
            self.speed = [0.; 2];
        }
        self.slopes = self.at.map(Slope::still);
        self.fade = None;
        if let Some((next, done)) = self.next {
            let end = (done + frames).min(self.way);
            let [from, to] = [done, end].map(|done| done as f64 / self.way as f64);
            self.fade = Some((next, Slope::new(from, to, frames)));
            self.next = Some((next, end));
            if end == self.way {
                self.at = next;
                self.next = None;
            }
            return;
        }
        for side in 0..2 {
            let gap = self.goal[side] - self.at[side];
            if gap == 0. {
                self.speed[side] = 0.;
                continue;
            }
            let speed = self.towards(side, gap, frames as f64, glides);
            let to = if (speed * frames as f64).abs() >= gap.abs() {
                self.goal[side]
            } else {
                self.at[side] + speed * frames as f64
            };
            self.speed[side] = speed;
            self.slopes[side] = Slope::new(self.at[side], to, frames);
            self.at[side] = to;
        }
        self.left -= frames as f64;
    }

    /// Tells a change that moves the head from one that is a jump.
    fn listen(&mut self, glides: bool, is_jump: bool) {
        if self.goal == self.seen {
            return;
        }
        let far = |i: usize| (self.goal[i] - self.seen[i]).abs();
        let by = far(0).max(far(1));
        let share = (far(0) / self.seen[0]).max(far(1) / self.seen[1]);
        let moves = by <= SMALL * self.rate || share <= PART && self.since <= SOON * self.rate;
        self.is_jump |= is_jump || !glides && !moves;
        // The next step of a stair comes about as soon as this one did.
        self.left = self.since.clamp(self.way as f64, SOON * self.rate);
        self.since = 0.;
        self.seen = self.goal;
    }

    fn towards(&self, side: usize, gap: f64, frames: f64, glides: bool) -> f64 {
        if !glides {
            return (gap / self.left.max(frames)).clamp(SLOWEST, FASTEST);
        }
        let wanted = (gap / (0.150 * self.rate)).clamp(SLOWEST, FASTEST);
        let lag = 1. - (-frames / (0.030 * self.rate)).exp();
        let speed = self.speed[side] + (wanted - self.speed[side]) * lag;
        if speed.abs() < 0.0005 {
            0.0005_f64.copysign(gap)
        } else {
            speed
        }
    }
}
