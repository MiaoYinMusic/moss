//! The tail of a Reverb as a landscape: time to the right, frequency into the depth, level up. It
//! is worked out from the same numbers as the sound, in points from the corner of the stage.

use super::super::space::{depth, floor, hertz};
use super::*;
use moss_effects::{Echoes, reverb_cuts, reverb_decay, reverb_echoes};

/// Where the dry sound stands. The first milliseconds have a ruler of their own from here on.
pub(super) const DRY_X: f64 = 146.;
/// At rest no frequency rings beyond this, so that the names of the grips have room behind it.
pub(super) const REST: f64 = 675.;
/// No frequency rings beyond this while a hand pulls.
pub(super) const EDGE: f64 = 775.;
/// So far goes a sound that Freeze holds, because it has no end.
pub(super) const HELD_END: f64 = 783.;
/// So far to the right lies 16 kHz of 50 Hz.
pub(super) const LEAN: f64 = 31.;
/// From the floor up to a sound at 0 dB. A sound at −60 dB lies on the floor.
const TALL: f64 = 46.;
/// So many ridges, and four steps of the rim from one to the next.
pub(super) const RIDGES: usize = 24;
const STEPS: usize = 4 * (RIDGES - 1);
/// What the crests that run along the tail while it sounds can add to its height.
const CREST: f32 = 30.;

/// Where a time after the dry sound is on the ruler of the first milliseconds.
pub(super) fn early_x(ms: f64) -> f64 {
    DRY_X + 105. * (ms / 8.).ln_1p() / 51_f64.ln()
}

pub(super) fn early_ms(x: f64) -> f64 {
    8. * ((x - DRY_X) * 51_f64.ln() / 105.).exp_m1()
}

pub(super) fn decibels(gain: f64) -> f64 {
    20. * gain.max(1e-15).log10()
}

/// How high a level stands above its floor.
pub(super) fn lift(db: f64) -> f32 {
    (TALL * (1. + db / 60.).clamp(0., 1.)) as f32
}

/// The numbers of a Reverb and what else its tail depends on.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Numbers {
    pub values: BTreeMap<u16, f64>,
    pub bpm: f64,
    pub rate: f64,
}

impl Numbers {
    pub(super) fn of(values: &BTreeMap<u16, f64>, song: Song) -> Self {
        // What one cannot see in the picture does not make a new one.
        let is_seen = |id: u16| !matches!(id, WIDTH | DRY | DUCKING | DUCKING_RELEASE | FREEZE);
        let all = Effect::Reverb.parameters().iter().filter(|p| is_seen(p.id));
        // A preset leaves out what it does not turn.
        let value = |p: &Parameter| values.get(&p.id).copied().unwrap_or(p.default);
        let values: BTreeMap<_, _> = all.map(|p| (p.id, value(p))).collect();
        let is_synced = values[&SYNC] != 0.;
        Self {
            values,
            bpm: if is_synced { song.bpm } else { 0. },
            rate: song.rate,
        }
    }

    pub(super) fn value(&self) -> impl Fn(u16) -> f64 {
        |id| match self.values.get(&id) {
            Some(value) => *value,
            None => Effect::Reverb.parameters()[usize::from(id)].default,
        }
    }

    /// The seconds until this frequency has lost 60 dB.
    pub(super) fn seconds(&self, hertz: f64) -> f64 {
        reverb_decay(&self.value(), hertz)
    }

    pub(super) fn echoes(&self) -> Echoes {
        reverb_echoes(&self.value(), self.bpm)
    }

    /// What both cuts take from a frequency, in decibels.
    pub(super) fn cuts(&self, hertz: f64) -> f64 {
        reverb_cuts(&self.value(), self.rate, hertz)
    }

    /// The frequencies of the grips Low Decay, Decay and High Decay.
    pub(super) fn corners(&self) -> [f64; 3] {
        let [low, high] = [LOW_DECAY_HZ, DAMPING_HZ].map(|id| self.values[&id]);
        [low, (low * high).sqrt(), high]
    }

    /// For [`Picture::of`].
    pub(super) fn all(&self) -> Vec<f64> {
        let values = self.values.values().copied();
        values.chain([self.bpm, self.rate]).collect()
    }
}

/// The end of the tail at a frequency.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct End {
    pub depth: f64,
    pub seconds: f64,
}

/// What rings at a frequency.
#[derive(Clone, Copy, Debug)]
pub(super) struct Ridge {
    pub end: End,
    /// At its beginning.
    pub db: f64,
}

pub(super) struct Room {
    pub numbers: Numbers,
    pub echoes: Echoes,
    /// Where the tail begins at 50 Hz.
    pub start: f64,
    pub wet_db: f64,
    /// From the front to the back, as the rim.
    pub ridges: [Ridge; RIDGES],
    /// Where each frequency has lost 60 dB.
    pub rim: Vec<End>,
    /// Those of the rim where the grips Low Decay, Decay and High Decay stand.
    pub corners: [End; 3],
}

impl Room {
    pub(super) fn new(numbers: Numbers) -> Self {
        let echoes = numbers.echoes();
        let end = |hz: f64| End {
            depth: depth(hz),
            seconds: numbers.seconds(hz),
        };
        let steps: Vec<_> = (0..=STEPS)
            .map(|n| end(hertz(n as f64 / STEPS as f64)))
            .collect();
        let corners = numbers.corners().map(end);
        let wet_db = decibels(numbers.values[&WET] / 100.);
        let ridges = std::array::from_fn(|n| {
            let end = steps[4 * n];
            let db = wet_db + echoes.late_db + numbers.cuts(hertz(end.depth));
            Ridge { end, db }
        });
        let mut rim = steps;
        rim.extend(corners);
        rim.sort_by(|a, b| a.depth.total_cmp(&b.depth));
        Self {
            start: early_x(echoes.tail_from_ms),
            numbers,
            echoes,
            wet_db,
            ridges,
            rim,
            corners,
        }
    }

    /// How many points a second can have, so that no frequency rings beyond `edge`.
    pub(super) fn speed(&self, edge: f64) -> f64 {
        let room = |end: &End| (edge - self.x(end.depth, 0., 0.)) / end.seconds;
        self.rim.iter().map(room).fold(f64::INFINITY, f64::min)
    }

    /// Where a time after the beginning of the tail is, with so many points for a second.
    pub(super) fn x(&self, depth: f64, seconds: f64, speed: f64) -> f64 {
        self.start + LEAN * depth + speed * seconds
    }

    pub(super) fn end(&self, end: End, speed: f64) -> (f32, f32) {
        let x = self.x(end.depth, end.seconds, speed);
        (x as f32, floor(end.depth))
    }

    /// The seconds in which Bloom rises. All others are there at once.
    pub(super) fn rises(&self, end: End) -> Option<f64> {
        let arrives = (self.echoes.arrives_ms - self.echoes.pre_ms) / 1000.;
        let is_bloom = self.numbers.values[&TYPE] == BLOOM;
        is_bloom.then(|| arrives.min(0.45 * end.seconds))
    }

    /// Where a ridge is after this time.
    pub(super) fn on(&self, ridge: &Ridge, seconds: f64, speed: f64) -> (f32, f32) {
        let end = ridge.end;
        let up = self.rises(end).map_or(1., |rise| {
            // Bloom is still on its way to its full level.
            (1. + risen(seconds / rise) / 60.).max(0.)
        });
        let tall = lift(ridge.db) * (up * (1. - seconds / end.seconds)) as f32;
        let x = self.x(end.depth, seconds, speed);
        (x as f32, floor(end.depth) - tall)
    }

    /// Whether the tail has a front that one sees.
    pub(super) fn has_front(&self) -> bool {
        self.numbers.values[&TYPE] != BLOOM && self.ridges.iter().any(|ridge| lift(ridge.db) > 0.)
    }

    /// The right end of the landscape at these heights, with room for the crests on it.
    pub(super) fn right_end(&self, heights: [f32; 2], speed: f64) -> f32 {
        let [top, foot] = heights;
        let ridge = |ridge: &Ridge| {
            let ground = floor(ridge.end.depth);
            // The nearer it is to its floor, the longer a ridge is.
            let up = ground - foot.min(ground);
            let tall = lift(ridge.db) + CREST;
            (top <= ground && up <= tall).then(|| {
                let seconds = ridge.end.seconds * f64::from(1. - up / tall);
                self.x(ridge.end.depth, seconds, speed) as f32
            })
        };
        let rim = self.rim.iter().map(|end| self.end(*end, speed));
        let rim = rim
            .filter(|(_, y)| (top..=foot).contains(y))
            .map(|(x, _)| x);
        let all = self.ridges.iter().filter_map(ridge).chain(rim);
        all.fold(DRY_X as f32, f32::max).min(EDGE as f32)
    }
}

/// How far below its full level Bloom is on the way to it, from 0 to 1, in decibels.
pub(super) fn risen(way: f64) -> f64 {
    let quarter = std::f64::consts::FRAC_PI_2 * way.clamp(0., 1.);
    2. * decibels(quarter.sin())
}

/// The marks on the floor: seconds from one to the next, so that at most six fit before the edge.
pub(super) fn mark(start: f64, speed: f64) -> f64 {
    const MARKS: [f64; 10] = [0.05, 0.1, 0.2, 0.25, 0.5, 1., 2., 5., 10., 20.];
    let seen = (EDGE - start) / speed;
    let fits = MARKS.into_iter().find(|mark| 6. * mark >= seen);
    fits.unwrap_or(50.)
}
