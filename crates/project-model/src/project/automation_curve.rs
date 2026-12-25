//! Values that change over time: what automation plays.

use std::sync::Arc;

use crate::{MAX_VOLUME_DB, MIN_VOLUME_DB, Ticks};

/// How a value gets from one point to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Motion {
    /// Decibels, in a straight line of the travel of a fader. That is also what a
    /// straight line on the screen looks like.
    Fader,
    /// In a straight line.
    Straight,
    /// At once, when the next point is reached.
    Step,
}

/// A value over the time of the project. Before the first point it is that of
/// the first one, and after the last point that of the last one.
///
/// Copies share the points, so they cost nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    /// Sorted by time, and never empty. Of several at one time, the last counts.
    points: Arc<[(Ticks, f64)]>,
    motion: Motion,
}

impl Curve {
    /// `None` without points. They may come in any order; of those at the same
    /// time, the last one counts.
    pub fn new(motion: Motion, points: impl IntoIterator<Item = (Ticks, f64)>) -> Option<Self> {
        let mut points: Vec<_> = points.into_iter().collect();
        points.sort_by_key(|(tick, _)| *tick);
        (!points.is_empty()).then(|| Self {
            points: points.into(),
            motion,
        })
    }

    pub fn motion(&self) -> Motion {
        self.motion
    }

    pub fn points(&self) -> &[(Ticks, f64)] {
        &self.points
    }

    /// The value at a time, which may lie between two ticks.
    pub fn at(&self, tick: f64) -> f64 {
        let next = self.points.partition_point(|(at, _)| *at as f64 <= tick);
        let Some(&(from, before)) = next.checked_sub(1).and_then(|i| self.points.get(i)) else {
            return self.points[0].1;
        };
        let Some(&(to, after)) = self.points.get(next) else {
            return before;
        };
        let share = (tick - from as f64) / (to - from) as f64;
        self.motion.between(before, after, share)
    }

    /// The value approaching a tick from the left, before any jump there.
    pub(crate) fn before(&self, tick: Ticks) -> f64 {
        let i = self.points.partition_point(|&(at, _)| at < tick);
        if i == 0 {
            self.points[0].1
        } else if self.motion == Motion::Step {
            self.points[i - 1].1
        } else if let Some(&(at, value)) = self.points.get(i)
            && at == tick
        {
            value
        } else {
            self.at(tick as f64)
        }
    }

    /// Whether it has the same value during all of this time, ends included.
    pub fn is_level(&self, from: f64, to: f64) -> bool {
        let first = self.points.partition_point(|(at, _)| *at as f64 <= from);
        let last = self.points.partition_point(|(at, _)| *at as f64 <= to);
        let around = first.saturating_sub(1)..(last + 1).min(self.points.len());
        let around = match self.motion {
            // It does not move towards a point that it has not reached.
            Motion::Step => around.start..last.max(around.start + 1),
            _ => around,
        };
        self.points[around]
            .windows(2)
            .all(|pair| pair[0].1 == pair[1].1)
    }
}

impl Motion {
    /// The value at this share of the way from one to another.
    pub fn between(self, from: f64, to: f64, share: f64) -> f64 {
        if from == to {
            return from;
        }
        match self {
            Self::Fader => {
                let (a, b) = (fader_position(from), fader_position(to));
                fader_decibels(a + (b - a) * share)
            }
            Self::Straight => from + (to - from) * share,
            Self::Step => from,
        }
    }
}

/// The same course with as few points as possible: where it is drawn, nothing is
/// further than `tolerance` from where it was. The ends stay.
///
/// `height` says how far up a value lies, from 0 to 1. The points are sorted.
pub fn thinned(
    points: &[(Ticks, f64)],
    motion: Motion,
    height: impl Fn(f64) -> f64,
    tolerance: f64,
) -> Vec<(Ticks, f64)> {
    if motion == Motion::Step {
        let mut steps = points.to_vec();
        steps.dedup_by(|next, kept| next.1 == kept.1);
        return steps;
    }
    // Converting to height and interpolating can round in opposite
    // directions, even for a straight line (for example pan 0, 10, 20).
    let tolerance = tolerance.max(2. * f64::EPSILON);
    let mut stays = vec![false; points.len()];
    // Between two points that stay, the one that is the furthest from a straight
    // line has to stay, too, and then each half is looked at.
    // A zigzag can put the furthest point next to the end every time.
    // After this many cuts, halve the remaining spans to bound the work.
    let budget = points.len().max(1).ilog2() * 2;
    let mut spans = vec![(0, points.len().saturating_sub(1), budget)];
    while let Some((first, last, budget)) = spans.pop() {
        let Some((from, to)) = points.get(first).zip(points.get(last)) else {
            break;
        };
        (stays[first], stays[last]) = (true, true);
        let (start, end) = (height(from.1), height(to.1));
        let length = (to.0 - from.0).max(1) as f64;
        let distance = |(tick, value): (Ticks, f64)| {
            let share = (tick - from.0) as f64 / length;
            (height(value) - start - (end - start) * share).abs()
        };
        let between = (first + 1..last).map(|index| (index, distance(points[index])));
        let furthest = between.max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((index, _)) = furthest.filter(|(_, distance)| *distance > tolerance) {
            let cut = if budget == 0 {
                first.midpoint(last)
            } else {
                index
            };
            let next = budget.saturating_sub(1);
            spans.extend([(first, cut, next), (cut, last, next)]);
        }
    }
    let kept = points.iter().zip(stays).filter(|(_, stays)| *stays);
    kept.map(|(point, _)| *point).collect()
}

/// How far up a fader is for this volume, from 0 to 1.
///
/// The lower third of its travel covers silence to -20 dB. The upper part gives
/// small changes near unity enough room, with 0 dB at 83% of the way up.
pub fn fader_position(decibels: f64) -> f64 {
    if decibels <= MIN_VOLUME_DB {
        0.0
    } else if decibels <= -20.0 {
        0.3 * 10f64.powf((decibels + 20.0) / 40.0)
    } else {
        0.3 + 0.7 * (decibels.min(MAX_VOLUME_DB) + 20.0) / 26.0
    }
}

/// The opposite of [`fader_position`]. The lowest end is [`MIN_VOLUME_DB`], which is
/// silence.
pub fn fader_decibels(position: f64) -> f64 {
    let position = position.clamp(0.0, 1.0);
    let decibels = if position <= 0.3 {
        40.0 * (position / 0.3).log10() - 20.0
    } else {
        (position - 0.3) * 26.0 / 0.7 - 20.0
    };
    decibels.clamp(MIN_VOLUME_DB, MAX_VOLUME_DB)
}

/// The factor for this volume. [`MIN_VOLUME_DB`] is silence.
pub fn gain_of(decibels: f64) -> f32 {
    match decibels > MIN_VOLUME_DB {
        true => 10f64.powf(decibels / 20.0) as f32,
        false => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve(motion: Motion, points: &[(Ticks, f64)]) -> Curve {
        Curve::new(motion, points.iter().copied()).unwrap()
    }

    #[test]
    fn a_curve_needs_few_points() {
        let height = |value: f64| value;
        let line: Vec<_> = (0..1_000).map(|i| (i * 10, i as f64 / 1_000.0)).collect();
        let thin = |points: &[(Ticks, f64)], motion| thinned(points, motion, height, 0.002);
        assert_eq!(
            thin(&line, Motion::Straight),
            [line[0], *line.last().unwrap()]
        );
        let bend: Vec<_> = (0..1_000)
            .map(|i| (i * 10, (i as f64 / 160.0).sin() / 2.0 + 0.5))
            .collect();
        let few = thin(&bend, Motion::Straight);
        assert!(few.len() < 60, "{}", few.len());
        let curve = curve(Motion::Straight, &few);
        for (tick, value) in bend {
            assert!((curve.at(tick as f64) - value).abs() <= 0.002);
        }
        let steps = [(0, 0.0), (10, 0.0), (20, 1.0), (30, 1.0), (40, 0.0)];
        let expected = [steps[0], steps[2], steps[4]];
        assert_eq!(thin(&steps, Motion::Step), expected);
        assert_eq!(thin(&steps[..1], Motion::Straight), steps[..1]);
        assert!(thin(&[], Motion::Straight).is_empty());
        // A jump between two neighbours stays one.
        let jump = [(0, 0.2), (99, 0.2), (100, 0.9), (200, 0.9)];
        assert_eq!(thin(&jump, Motion::Straight), jump);
    }

    #[test]
    fn a_curve_holds_its_ends_and_goes_straight_between_points() {
        assert_eq!(Curve::new(Motion::Straight, []), None);
        let curve = curve(Motion::Straight, &[(300, -1.0), (100, 0.0), (200, 1.0)]);
        for (tick, value) in [
            (0.0, 0.0),
            (100.0, 0.0),
            (150.5, 0.505),
            (200.0, 1.0),
            (250.0, 0.0),
            (300.0, -1.0),
            (1e12, -1.0),
        ] {
            assert!((curve.at(tick) - value).abs() < 1e-12, "{tick}");
        }
    }

    #[test]
    fn the_last_of_two_points_at_one_time_counts() {
        let curve = curve(Motion::Straight, &[(0, 0.0), (100, 1.0), (100, 5.0)]);
        assert!((curve.at(99.0) - 0.99).abs() < 1e-12);
        assert_eq!(curve.at(100.0), 5.0);
        assert_eq!(curve.at(101.0), 5.0);
    }

    #[test]
    fn steps_wait_for_the_next_point() {
        let curve = curve(Motion::Step, &[(100, 1.0), (200, 0.0)]);
        assert_eq!([0.0, 199.9, 200.0].map(|t| curve.at(t)), [1.0, 1.0, 0.0]);
        assert!(curve.is_level(100.0, 199.0));
        assert!(!curve.is_level(100.0, 200.0));
        assert!(curve.is_level(200.0, 900.0));
    }

    #[test]
    fn a_curve_is_level_only_where_nothing_moves() {
        let curve = curve(
            Motion::Straight,
            &[(100, 1.0), (200, 1.0), (300, 2.0), (400, 2.0)],
        );
        assert!(curve.is_level(0.0, 150.0));
        assert!(!curve.is_level(0.0, 250.0));
        assert!(!curve.is_level(210.0, 220.0));
        assert!(curve.is_level(300.0, 9_000.0));
        assert!(curve.is_level(500.0, 9_000.0));
    }

    #[test]
    fn a_fade_out_follows_the_travel_of_the_fader_down_to_silence() {
        let curve = curve(Motion::Fader, &[(0, 0.0), (1_000, MIN_VOLUME_DB)]);
        let half = fader_decibels(fader_position(0.0) / 2.0);
        assert!((curve.at(500.0) - half).abs() < 1e-9);
        assert_eq!(gain_of(curve.at(1_000.0)), 0.0);
        let steps = (0..=100).map(|i| curve.at(f64::from(i) * 10.0));
        assert!(steps.collect::<Vec<_>>().is_sorted_by(|a, b| a > b));
    }

    #[test]
    fn fader_positions_survive_the_round_trip() {
        for db in [MIN_VOLUME_DB, -60.0, -20.0, -19.9, -3.0, 0.0, MAX_VOLUME_DB] {
            assert!(
                (fader_decibels(fader_position(db)) - db).abs() < 1e-9,
                "{db}"
            );
        }
        assert_eq!(
            (fader_position(f64::NEG_INFINITY), fader_position(6.0)),
            (0.0, 1.0)
        );
        assert_eq!((gain_of(0.0), gain_of(f64::NAN)), (1.0, 0.0));
    }
}
