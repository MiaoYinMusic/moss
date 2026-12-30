//! The life of one band: it glides, changes its shape, follows the sound and rests.

use super::ear::{Ear, movement};
use super::section::Row;
use super::shapes::{EqChannels, EqType, MOST, Places, Shape, angle, filters};
use super::shown::SILENCE;
use crate::Frame;
use crate::parameter::{EQ_POLES, Effect};

/// The numbers of a band.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Knobs {
    /// `None` if the band is off.
    pub shape: Option<Shape>,
    pub hz: f64,
    pub q: f64,
    /// Gain and Range with Amount in them. 0 if the type has none.
    pub gain: f64,
    pub range: f64,
    pub threshold: f64,
    /// In milliseconds.
    pub attack: f64,
    pub release: f64,
}

impl Knobs {
    /// Of a band that has these numbers in the table. `amount` multiplies what it does.
    pub fn of(v: &[f64; 11], amount: f64) -> Self {
        let [
            on,
            kind,
            hz,
            gain,
            q,
            slope,
            channels,
            range,
            threshold,
            attack,
            release,
        ] = *v;
        let kind = EqType::of(kind);
        let slopes = Effect::Eq.parameters()[5];
        let shape = Shape {
            kind,
            poles: if kind.is_cut() {
                EQ_POLES[slopes.item(slope)]
            } else {
                0
            },
            channels: EqChannels::of(channels),
        };
        let part = |number: f64, is_there: bool| {
            let number = if is_there { number * amount } else { 0. };
            number.clamp(-MOST, MOST)
        };
        Self {
            shape: (on != 0.).then_some(shape),
            hz,
            q,
            gain: part(gain, kind.has_gain()),
            range: part(range, kind.can_move()),
            threshold,
            attack,
            release,
        }
    }
    /// What moves in a straight line while the sound steers the band: the frequency in
    /// octaves, the gain in dB and Q in octaves.
    fn point(&self) -> [f64; 3] {
        [self.hz.log2(), self.gain, self.q.log2()]
    }
    /// Whether it changes nothing while it does not move.
    pub fn is_flat(&self) -> bool {
        self.shape
            .is_none_or(|shape| shape.kind.has_gain() && self.gain == 0.)
    }
    /// Whether it changes nothing, whatever it hears.
    fn is_resting(&self) -> bool {
        self.is_flat() && self.range == 0.
    }
}

/// What all bands share.
pub(super) struct Room {
    pub rate: f64,
    /// Frames in which something glides.
    pub glide: usize,
    /// Frames in which new filters run before anybody hears them.
    pub warm_up: usize,
    /// Frames from one step to the next.
    pub step: usize,
    pub places: Places,
}

/// The filters of one shape.
#[derive(Clone, Copy, Default)]
struct Set {
    shape: Option<Shape>,
    is_front: bool,
    /// Empty if they would let everything through.
    row: Row<8>,
}

impl Set {
    #[inline(always)]
    fn play(&mut self, x: Frame) -> Frame {
        let Some(shape) = self.shape else { return x };
        let row = &mut self.row;
        let [l, r] = x;
        match shape.channels {
            EqChannels::Stereo => row.tick(x),
            // One channel goes through the first lane.
            EqChannels::Left => [row.tick([l, 0.])[0], r],
            EqChannels::Right => [l, row.tick([r, 0.])[0]],
            EqChannels::Mid => {
                let mid = (l + r) * 0.5;
                let change = row.tick([mid, 0.])[0] - mid;
                [l + change, r + change]
            }
            EqChannels::Side => {
                let side = (l - r) * 0.5;
                let change = row.tick([side, 0.])[0] - side;
                [l + change, r - change]
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Band {
    /// The newest numbers, and those that are played. They differ while a change of the shape
    /// waits until the one before it has faded.
    newest: Knobs,
    knobs: Knobs,
    /// See `Knobs::point`. It gets to the numbers in `left` frames.
    now: [f64; 3],
    left: usize,
    ear: Ear,
    /// What it has last heard, in dB.
    pub level: f64,
    /// How far the sound has moved the gain, in dB.
    pub moved: f64,
    /// The gain of the newest filters.
    made: f64,
    /// The sound moves the gain, so the filters are made anew in steps.
    is_steered: bool,
    /// The one that is heard, and the one before it while it fades.
    sets: [Set; 2],
    live: usize,
    /// Frames until only the live one is heard. Before the last `fade_length` of them, only the
    /// other one is heard.
    fade: usize,
    fade_length: f64,
    /// One of the two filters in front of the other bands, the other one among them.
    changes_place: bool,
}

impl Band {
    /// Is there at once with these numbers, as if nothing had been before.
    pub fn start(&mut self, room: &Room, knobs: Knobs) {
        *self = Self {
            newest: knobs,
            ..Self::default()
        };
        self.begin(room);
    }

    pub fn newest(&self) -> &Knobs {
        &self.newest
    }
    /// Whether its new filters run, but nobody hears them yet.
    pub fn is_warming_up(&self, room: &Room) -> bool {
        self.fade > room.glide
    }
    pub fn follow(&mut self, room: &Room, knobs: Knobs) {
        self.newest = knobs;
        self.update(room);
    }

    fn update(&mut self, room: &Room) {
        let old = &self.sets[self.live];
        let was_empty = old.row.is_empty();
        if self.newest.shape != old.shape {
            if self.fade == 0 {
                self.live ^= 1;
                self.begin(room);
                let [old, new] = [self.live ^ 1, self.live].map(|i| &self.sets[i]);
                let is_empty = new.row.is_empty();
                self.changes_place = !was_empty && !is_empty && old.is_front != new.is_front;
                if !was_empty || !is_empty {
                    self.fade = room.glide + if is_empty { 0 } else { room.warm_up };
                    self.fade_length = room.glide as f64;
                }
            }
            return;
        }
        let old = std::mem::replace(&mut self.knobs, self.newest).point();
        let new = self.knobs.point();
        if was_empty {
            self.now = new;
            if self.knobs.is_resting() {
                return;
            }
            // Its own filters at 0 dB let everything through, but already follow the sound.
            self.now[1] = 0.;
            self.make(room, self.knobs.hz, self.knobs.q, 0., 0);
        }
        if old != new {
            self.left = room.glide;
            if !self.is_steered {
                self.make_still(room, room.glide);
            }
        }
    }

    /// The live set begins with the newest numbers and empty states, where the sound has moved the
    /// one before it.
    fn begin(&mut self, room: &Room) {
        self.knobs = self.newest;
        self.now = self.knobs.point();
        self.left = 0;
        self.ear.close();
        let shape = self.knobs.shape;
        let range = shape.map_or(0., |_| self.knobs.range);
        self.moved = self.moved.clamp(range.min(0.), range.max(0.));
        self.is_steered = self.moved != 0.;
        self.sets[self.live] = Set {
            shape,
            is_front: shape.is_some_and(Shape::is_front),
            row: Row::default(),
        };
        if !self.knobs.is_resting() {
            let Knobs { hz, q, gain, .. } = self.knobs;
            self.make(room, hz, q, gain + self.moved, 0);
        }
        if let Some(shape) = shape.filter(|shape| shape.kind.can_move())
            && self.knobs.range != 0.
        {
            self.ear.open(shape.channels);
            self.tune(room, shape);
        }
    }

    fn tune(&mut self, room: &Room, shape: Shape) {
        let [hz, _, q] = self.now;
        let w = angle(hz.exp2(), room.rate);
        self.ear.tune(shape.kind, w, q.exp2());
    }

    fn make_still(&mut self, room: &Room, frames: usize) {
        let Knobs { hz, q, gain, .. } = self.knobs;
        self.make(room, hz, q, gain, frames);
    }

    fn make(&mut self, room: &Room, hz: f64, q: f64, gain: f64, frames: usize) {
        let set = &mut self.sets[self.live];
        if let Some(shape) = set.shape {
            let w = angle(hz, room.rate);
            let most = gain.clamp(-MOST, MOST);
            let filters = filters(&room.places, shape, w, q, most);
            set.row.glide(frames, filters);
        }
        self.made = gain;
    }

    /// After `gone` frames. `is_asked` if somebody wants to know what the band hears.
    pub fn step(&mut self, room: &Room, gone: usize, is_asked: bool) {
        if self.fade == 0 {
            let old = &mut self.sets[self.live ^ 1];
            if old.shape.is_some() {
                *old = Set::default();
            }
            if self.newest.shape != self.sets[self.live].shape {
                self.update(room);
            }
        }
        let is_gliding = self.left != 0;
        if self.left <= gone {
            self.left = 0;
        } else {
            self.left -= gone;
        }
        if is_gliding {
            let goal = self.knobs.point();
            // The share of what is left now of what was left before.
            let share = self.left as f64 / (self.left + gone) as f64;
            for (now, goal) in self.now.iter_mut().zip(goal) {
                *now = goal + (*now - goal) * share;
            }
        }
        let moving = self.knobs.shape.filter(|shape| shape.kind.can_move());
        let is_steered = moving.is_some() && (self.knobs.range != 0. || self.moved != 0.);
        if let Some(shape) = moving.filter(|_| is_steered || is_asked) {
            if !self.ear.is_open() {
                self.ear.open(shape.channels);
            }
            self.level = self.ear.level(gone);
            self.tune(room, shape);
        } else {
            self.ear.close();
        }
        if is_steered {
            self.steer(room, gone, is_gliding);
        } else if self.is_steered {
            // The rest of the way as a still band.
            self.make_still(room, self.left.max(room.step));
        }
        self.is_steered = is_steered;
        let row = &mut self.sets[self.live].row;
        if !is_steered && self.left == 0 && !row.is_gliding() && self.knobs.is_resting() {
            row.clear();
        }
        for set in &mut self.sets {
            set.row.flush();
        }
    }

    fn steer(&mut self, room: &Room, gone: usize, is_gliding: bool) {
        let target = movement(self.level, self.knobs.threshold, self.knobs.range);
        let ms = if target.abs() > self.moved.abs() {
            self.knobs.attack
        } else {
            self.knobs.release
        };
        let rest = (-(gone as f64) / (ms * 0.001 * room.rate)).exp();
        self.moved = target + (self.moved - target) * rest;
        if target == 0. && self.moved.abs() < 0.005 {
            self.moved = 0.;
        }
        let [hz, gain, q] = self.now;
        let gain = gain + self.moved;
        // A change that nobody hears costs nothing, but in the end the gain is right.
        let is_back = self.moved == 0. && gain != self.made;
        if is_gliding || is_back || (gain - self.made).abs() > 0.005 {
            self.make(room, hz.exp2(), q.exp2(), gain, room.step);
        }
    }

    /// Whether it has something to do in front of the others, or among them.
    pub fn plays(&self, is_front: bool) -> bool {
        let live = &self.sets[self.live];
        self.fade != 0 || live.is_front == is_front && !live.row.is_empty()
    }

    #[inline(always)]
    pub fn play(&mut self, x: Frame, is_front: bool) -> Frame {
        if self.fade != 0 {
            return self.play_both(x, is_front);
        }
        let live = &mut self.sets[self.live];
        if live.is_front == is_front {
            live.play(x)
        } else {
            x
        }
    }

    /// The old filters fade into the new ones, once these have forgotten how they began. They run
    /// side by side, or one after the other if only one of them is in front of the other bands.
    /// Then the new ones are all there before the old ones go, or a cut would open meanwhile.
    #[inline(never)]
    fn play_both(&mut self, x: Frame, is_front: bool) -> Frame {
        let [old, new] = [self.live ^ 1, self.live].map(|i| {
            let set = &mut self.sets[i];
            if set.is_front == is_front {
                set.play(x)
            } else {
                x
            }
        });
        let mut share = (1. - self.fade as f64 / self.fade_length).max(0.);
        if self.changes_place {
            let is_new = self.sets[self.live].is_front == is_front;
            share = if is_new { 2. * share } else { 2. * share - 1. }.clamp(0., 1.);
        }
        if !is_front {
            self.fade -= 1;
        }
        std::array::from_fn(|i| old[i] + share * (new[i] - old[i]))
    }

    pub fn hears(&self) -> bool {
        self.ear.is_open()
    }
    /// In dB, for a picture.
    pub fn level_now(&self) -> f64 {
        if self.hears() {
            self.level
        } else {
            SILENCE.into()
        }
    }
    /// Its shape, and its frequency in radians for each frame and its Q as they glide.
    pub fn place(&self, room: &Room) -> Option<(Shape, f64, f64)> {
        let [hz, _, q] = self.now;
        let shape = self.knobs.shape?;
        Some((shape, angle(hz.exp2(), room.rate), q.exp2()))
    }
    #[inline(always)]
    pub fn listen(&mut self, chains: &[Frame; 2]) {
        self.ear.listen(chains);
    }

    /// What it has heard since the last step.
    pub fn forget(&mut self) {
        self.ear.forget();
    }

    pub fn is_silent(&self) -> bool {
        self.fade == 0
            && self.moved == 0.
            && self.newest.shape == self.sets[self.live].shape
            && self.ear.is_silent()
            && self.sets.iter().all(|set| set.row.is_silent())
    }
}
