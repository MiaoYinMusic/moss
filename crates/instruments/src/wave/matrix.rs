//! What moves the knobs of a voice: an amount for each pair of a source and a target.

use super::parameters::{
    KNOBS, Part, SOURCES, TARGETS, Values, number, pair_number, pair_parameters, unpair,
};
use crate::{plain, travel::Travel};
use moss_sound_kit::Manual;

/// What each of [`SOURCES`] says, from 0 to 1.
pub type Sources = [f64; SOURCES.len()];

/// Their places.
pub const ENV_1: usize = 0;
pub const LFO_1: usize = 3;
pub const MACRO_1: usize = 7;
pub const VELOCITY: usize = 11;
pub const KEY: usize = 12;
pub const MOD_WHEEL: usize = 13;
pub const PITCH_BEND: usize = 14;
pub const PRESSURE: usize = 15;
pub const RANDOM: usize = 16;

/// A source that moves a target.
struct Route {
    source: usize,
    /// What it says when it leaves the knob alone.
    middle: f64,
    via: Option<usize>,
    /// From -1 to 1, in the travel of the knob.
    amount: f64,
}

/// A target that something moves.
struct Goal {
    target: usize,
    /// Where its knob is among all, what it says, and where it stands from 0 to 1.
    number: usize,
    value: f64,
    place: f64,
    /// Its routes end here in the list, and begin where those of the goal before end.
    end: usize,
}

/// Songs depend on this rule for ever: a target is where its knob stands, plus source × via ×
/// amount for each source, and only the sum is kept within the travel. A source that goes in
/// both directions counts from its middle.
pub struct Matrix {
    /// The three values of each pair, in the order of their ids.
    pairs: Box<[f64]>,
    revisions: Box<[u64]>,
    travels: [Travel; TARGETS.len()],
    routes: Vec<Route>,
    goals: Vec<Goal>,
    is_used: [bool; SOURCES.len()],
    /// The knobs of the voice that asked last.
    moved: Values,
    has_new_pairs: bool,
}

impl Matrix {
    pub fn new(knobs: &Values, pairs: &[Manual]) -> Self {
        Self {
            pairs: pairs.iter().map(Manual::get).collect(),
            revisions: pairs.iter().map(|_| 0).collect(),
            travels: TARGETS.map(|id| Travel::new(&KNOBS[number(id)])),
            routes: Vec::with_capacity(SOURCES.len() * TARGETS.len()),
            goals: Vec::with_capacity(TARGETS.len()),
            is_used: [false; SOURCES.len()],
            moved: Values(knobs.0),
            has_new_pairs: true,
        }
    }

    /// Takes over what a hand has changed since the last time in the pairs of a source.
    pub fn read(&mut self, source: usize, pairs: &[Manual]) {
        let all = pair_number(source, 0, Part::Amount)..pair_number(source + 1, 0, Part::Amount);
        for i in all {
            if let Some(turned) = pairs[i].changed(&mut self.revisions[i]) {
                self.pairs[i] = turned;
            }
        }
        self.has_new_pairs = true;
    }

    /// From a curve. The id may be of anything.
    pub fn turn(&mut self, id: u32, value: f32) {
        if let Some((source, target, part)) = u16::try_from(id).ok().and_then(unpair) {
            let at = pair_number(source, target, part);
            self.pairs[at] = plain(&pair_parameters()[at], value);
            self.has_new_pairs = true;
        }
    }

    /// After knobs or pairs have changed, before a voice asks.
    pub fn follow(&mut self, knobs: &Values) {
        if std::mem::take(&mut self.has_new_pairs) {
            self.list_routes();
        }
        self.moved.0 = knobs.0;
        for goal in &mut self.goals {
            goal.value = knobs.0[goal.number];
            goal.place = self.travels[goal.target].place(goal.value);
        }
    }

    fn list_routes(&mut self) {
        self.routes.clear();
        self.goals.clear();
        self.is_used = [false; SOURCES.len()];
        for target in 0..TARGETS.len() {
            let before = self.routes.len();
            for source in 0..SOURCES.len() {
                let value = |part| self.pairs[pair_number(source, target, part)];
                let via = value(Part::Via) as usize;
                // What only a newer Moss could turn up stays down.
                if value(Part::Amount) == 0. || via > SOURCES.len() {
                    continue;
                }
                let via = via.checked_sub(1);
                for source in [Some(source), via].into_iter().flatten() {
                    self.is_used[source] = true;
                }
                self.routes.push(Route {
                    source,
                    middle: value(Part::BothDirections) * 0.5,
                    via,
                    amount: value(Part::Amount) * 0.01,
                });
            }
            if self.routes.len() > before {
                self.goals.push(Goal {
                    target,
                    number: number(TARGETS[target]),
                    value: 0.,
                    place: 0.,
                    end: self.routes.len(),
                });
            }
        }
    }

    /// Whether anything asks for this source.
    pub fn uses(&self, source: usize) -> bool {
        self.is_used[source]
    }

    /// The knobs as they are for somebody with these sources.
    pub fn moved(&mut self, sources: &Sources) -> &Values {
        let mut routes = &self.routes[..];
        let mut begin = 0;
        for goal in &self.goals {
            let (own, others) = routes.split_at(goal.end - begin);
            (routes, begin) = (others, goal.end);
            let way = |route: &Route| {
                let via = route.via.map_or(1., |via| sources[via]);
                (sources[route.source] - route.middle) * via * route.amount
            };
            let sum: f64 = own.iter().map(way).sum();
            self.moved.0[goal.number] = if sum == 0. {
                goal.value
            } else {
                let place = (goal.place + sum).clamp(0., 1.);
                self.travels[goal.target].value(place)
            };
        }
        &self.moved
    }

    /// What the voice that asked last has got.
    pub fn last(&self) -> &Values {
        &self.moved
    }

    /// The same as places in the travel of each knob, from 0 to 1.
    pub fn places(&self) -> [f32; TARGETS.len()] {
        std::array::from_fn(|i| self.travels[i].place(self.moved.of(TARGETS[i])) as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::{super::parameters::pair, *};

    /// Also those of the effects, which no test hears.
    #[test]
    fn a_target_goes_as_far_as_its_knob() {
        let knobs = Values(KNOBS.each_ref().map(|knob| knob.default));
        for (way, is_at_the_end) in [(1., true), (-1., false)] {
            let amounts: Vec<_> = (0..TARGETS.len())
                .map(|target| (pair(MACRO_1, target, Part::Amount), way * 100.))
                .collect();
            let pairs = pair_parameters().iter().map(|p| Manual::new(p, &amounts));
            let mut matrix = Matrix::new(&knobs, &pairs.collect::<Vec<_>>());
            matrix.follow(&knobs);
            let mut sources = [0.; SOURCES.len()];
            assert_eq!(matrix.moved(&sources).0, knobs.0);
            sources[MACRO_1] = 1.;
            let moved = matrix.moved(&sources);
            for (i, knob) in KNOBS.iter().enumerate() {
                let wanted = if TARGETS.contains(&knob.id) {
                    knob.from_unit(f64::from(u8::from(is_at_the_end)))
                } else {
                    knob.default
                };
                assert_eq!(moved.0[i], wanted, "{} {}", knob.group, knob.name);
            }
            // The next voice may leave them where they are.
            sources[MACRO_1] = 0.;
            assert_eq!(matrix.moved(&sources).0, knobs.0);
        }
    }
}
