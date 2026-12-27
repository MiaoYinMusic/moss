//! Values that change over time: what automation plays.

use std::sync::Arc;

use crate::project::logarithms::Logarithms;
use crate::{MAX_VOLUME_DB, MIN_VOLUME_DB, Point, Ticks};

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

/// How far the line from one point to the next is bent. Above zero it moves the most
/// at its beginning, and below zero at its end. At 1 and -1 it is almost a corner.
///
/// Songs store this number, so its shape must never change.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bend(f64);

impl Bend {
    pub const STRAIGHT: Self = Self(0.0);
    /// As for the fades of regions, which have the same shape.
    const SHARPEST: f64 = 0.9;

    /// `None` if it is not from -1 to 1.
    pub fn new(bend: f64) -> Option<Self> {
        (-1.0..=1.0).contains(&bend).then_some(Self(bend))
    }

    pub fn get(self) -> f64 {
        self.0
    }

    pub fn is_straight(self) -> bool {
        self == Self::STRAIGHT
    }

    /// The share of its way that a line has made after this share of its time. If it is
    /// straight, both are the same to the last bit.
    pub fn way(self, time: f64) -> f64 {
        let bend = Self::SHARPEST * self.0;
        time * (1.0 + bend) / (1.0 + bend * (2.0 * time - 1.0))
    }

    /// The opposite of [`Self::way`].
    pub(crate) fn time(self, way: f64) -> f64 {
        Self(-self.0).way(way)
    }

    /// The bend of a line that has made this share of its way after a share of its time,
    /// between its ends. The sharpest one if none bends so far.
    pub fn through(time: f64, way: f64) -> Self {
        let bend = (way - time) / (way + time - 2.0 * way * time) / Self::SHARPEST;
        Self(bend.clamp(-1.0, 1.0))
    }

    /// The bend of a part of the line, between two shares of its time.
    fn part(self, from: f64, to: f64) -> Self {
        let bend = Self::SHARPEST * self.0;
        let part = self.0 * (to - from) / (1.0 + bend * (from + to - 1.0));
        Self(part.clamp(-1.0, 1.0))
    }

    /// The bend of the line of which these two are the parts before and after this share of
    /// its time. `None` if there is no such line.
    pub(crate) fn whole(left: Self, right: Self, time: f64) -> Option<Self> {
        let bend = left.0 / (time + Self::SHARPEST * left.0 * (1.0 - time));
        let whole = Self(bend.clamp(-1.0, 1.0));
        let is = |part: Self, it: Self| (part.0 - it.0).abs() < 1e-9;
        let fits = is(whole.part(0.0, time), left) && is(whole.part(time, 1.0), right);
        fits.then_some(whole)
    }
}

/// A value over the time of the project. Before the first point it is that of
/// the first one, and after the last point that of the last one.
///
/// Copies share the points, so they cost nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    /// Sorted by time, and never empty. Of several at one time, the last counts.
    /// Each with the bend of the line that leaves it.
    points: Arc<[(Ticks, f64, Bend)]>,
    motion: Motion,
}

impl Curve {
    /// All lines are straight. See [`Self::bent`].
    pub fn new(motion: Motion, points: impl IntoIterator<Item = (Ticks, f64)>) -> Option<Self> {
        let points = points.into_iter();
        Self::bent(motion, points.map(|(t, value)| (t, value, Bend::STRAIGHT)))
    }

    /// `None` without points. They may come in any order; of those at the same
    /// time, the last one counts.
    pub fn bent(
        motion: Motion,
        points: impl IntoIterator<Item = (Ticks, f64, Bend)>,
    ) -> Option<Self> {
        let mut points: Vec<_> = points.into_iter().collect();
        points.sort_by_key(|p| p.0);
        (!points.is_empty()).then(|| Self {
            points: points.into(),
            motion,
        })
    }

    /// Of points in their order.
    pub(crate) fn of(motion: Motion, points: &[Point]) -> Option<Self> {
        Self::bent(motion, points.iter().map(|p| (p.tick, p.value, p.bend)))
    }

    pub fn motion(&self) -> Motion {
        self.motion
    }

    pub fn points(&self) -> &[(Ticks, f64, Bend)] {
        &self.points
    }

    /// The value at a time, which may lie between two ticks.
    pub fn at(&self, tick: f64) -> f64 {
        self.at_with(tick, Logarithms::OF_THE_SYSTEM)
    }

    pub(crate) fn at_with(&self, tick: f64, logarithms: Logarithms) -> f64 {
        let next = self.points.partition_point(|p| p.0 as f64 <= tick);
        let Some(&(from, before, bend)) = next.checked_sub(1).and_then(|i| self.points.get(i))
        else {
            return self.points[0].1;
        };
        let Some(&(to, after, _)) = self.points.get(next) else {
            return before;
        };
        let share = (tick - from as f64) / (to - from) as f64;
        let share = bend.way(share);
        self.motion.between_with(before, after, share, logarithms)
    }

    /// The part from one time to another as points of its own, with one at each end. It
    /// has the same course, also if this cuts a bent line. If the last ones share a
    /// time, the curve jumps there.
    pub fn cut(&self, from: Ticks, to: Ticks) -> Vec<(Ticks, f64, Bend)> {
        self.cut_with(from, to, Logarithms::OF_THE_SYSTEM)
    }

    pub(crate) fn cut_with(
        &self,
        from: Ticks,
        to: Ticks,
        logarithms: Logarithms,
    ) -> Vec<(Ticks, f64, Bend)> {
        let at = |tick| self.at_with(tick as f64, logarithms);
        let points = &self.points;
        let first = points.partition_point(|p| p.0 <= from);
        let last = points.partition_point(|p| p.0 <= to);
        let mut part = vec![(from, at(from), self.bend_at(from, to))];
        let bend = |i| self.bend_after(i, from, to);
        part.extend((first..last).map(|i| (points[i].0, points[i].1, bend(i))));
        if part.last().is_some_and(|p| p.0 < to) {
            part.push((to, at(to), Bend::STRAIGHT));
        }
        part
    }

    /// The bend of the line that leaves this point, or of its part between two times.
    /// Straight if there is no line.
    pub(crate) fn bend_after(&self, point: usize, from: Ticks, to: Ticks) -> Bend {
        match (self.points[point], self.points.get(point + 1)) {
            ((start, _, bend), Some(&(end, ..))) if start < end => {
                let share =
                    |tick: Ticks| (tick.clamp(start, end) - start) as f64 / (end - start) as f64;
                bend.part(share(from), share(to))
            }
            _ => Bend::STRAIGHT,
        }
    }

    /// The bend of the line at one time, from there to its end or to another time if that
    /// comes first.
    pub(crate) fn bend_at(&self, from: Ticks, to: Ticks) -> Bend {
        let next = self.points.partition_point(|p| p.0 <= from);
        let before = next.checked_sub(1);
        before.map_or(Bend::STRAIGHT, |i| self.bend_after(i, from, to))
    }

    /// The value approaching a tick from the left, before any jump there.
    pub(crate) fn before(&self, tick: Ticks) -> f64 {
        let i = self.points.partition_point(|p| p.0 < tick);
        if i == 0 {
            self.points[0].1
        } else if self.motion == Motion::Step {
            self.points[i - 1].1
        } else if let Some(&(at, value, _)) = self.points.get(i)
            && at == tick
        {
            value
        } else {
            self.at(tick as f64)
        }
    }

    /// Whether it has the same value during all of this time, ends included.
    pub fn is_level(&self, from: f64, to: f64) -> bool {
        let first = self.points.partition_point(|p| p.0 as f64 <= from);
        let last = self.points.partition_point(|p| p.0 as f64 <= to);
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
        self.between_with(from, to, share, Logarithms::OF_THE_SYSTEM)
    }

    fn between_with(self, from: f64, to: f64, share: f64, logarithms: Logarithms) -> f64 {
        if from == to {
            return from;
        }
        match self {
            Self::Fader => {
                let [a, b] = [from, to].map(|decibels| position(decibels, logarithms));
                self::decibels(a + (b - a) * share, logarithms)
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
    position(decibels, Logarithms::OF_THE_SYSTEM)
}

fn position(decibels: f64, logarithms: Logarithms) -> f64 {
    if decibels <= MIN_VOLUME_DB {
        0.0
    } else if decibels <= -20.0 {
        0.3 * (logarithms.pow10)((decibels + 20.0) / 40.0)
    } else {
        0.3 + 0.7 * (decibels.min(MAX_VOLUME_DB) + 20.0) / 26.0
    }
}

/// The opposite of [`fader_position`]. The lowest end is [`MIN_VOLUME_DB`], which is
/// silence.
pub fn fader_decibels(position: f64) -> f64 {
    decibels(position, Logarithms::OF_THE_SYSTEM)
}

fn decibels(position: f64, logarithms: Logarithms) -> f64 {
    let position = position.clamp(0.0, 1.0);
    let decibels = if position <= 0.3 {
        40.0 * (logarithms.log10)(position / 0.3) - 20.0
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
    use crate::demo::SplitMix64;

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
    fn a_line_can_be_bent_as_far_as_a_region_fade() {
        let bends = [
            (0.5, 0.725),
            (-0.5, 0.275),
            (1.0, 0.95),
            (-1.0, 0.05),
            (0.0, 0.5),
        ];
        for (bend, way) in bends {
            let bend = Bend::new(bend).unwrap();
            for (motion, from, to) in [
                (Motion::Straight, -1.0, 1.0),
                (Motion::Straight, 0.75, 0.25),
                (Motion::Fader, -60.0, 0.0),
                (Motion::Fader, 3.0, -40.0),
            ] {
                let points = [(100, from, bend), (300, to, Bend::STRAIGHT)];
                let curve = Curve::bent(motion, points).unwrap();
                // On a fader this is about its travel and not about decibels.
                let height = |value| match motion {
                    Motion::Fader => fader_position(value),
                    _ => value,
                };
                let travel = height(to) - height(from);
                let half = (height(curve.at(200.0)) - height(from)) / travel;
                assert!((half - way).abs() < 1e-12, "{bend:?} {motion:?}: {half}");
                assert!((curve.at(100.0) - from).abs() < 1e-12);
                assert_eq!([curve.at(300.0), curve.at(1e9)], [to, to]);
            }
        }
        for (bend, fade) in [(1.0, 99), (-1.0, -99), (0.0, 0)] {
            for x in [0.0, 0.1, 0.4, 0.9, 1.0] {
                let way = Bend::new(bend).unwrap().way(f64::from(x));
                let gain = crate::FadeType::Out.gain(x, fade, true);
                assert!((way - f64::from(gain)).abs() < 1e-6, "{bend} at {x}: {way}");
            }
        }
        for wrong in [f64::NAN, f64::INFINITY, 1.0 + f64::EPSILON, -1.1] {
            assert_eq!(Bend::new(wrong), None);
        }
    }

    #[test]
    fn a_line_can_be_bent_through_any_place_between_its_ends() {
        for time in [0.01, 0.3, 0.5, 0.9] {
            for bend in [-1.0, -0.4, 0.0, 0.7, 1.0] {
                let way = Bend(bend).way(time);
                let found = Bend::through(time, way);
                assert!((found.0 - bend).abs() < 1e-9, "{bend} at {time}: {found:?}");
                assert!((Bend(bend).time(way) - time).abs() < 1e-12);
            }
            assert_eq!(
                [0.0, 1.0].map(|way| Bend::through(time, way).0),
                [-1.0, 1.0]
            );
        }
    }

    #[test]
    fn a_line_without_a_bend_keeps_every_bit() {
        let mut rng = SplitMix64(1);
        for _ in 0..10_000 {
            let share = random(&mut rng);
            assert_eq!(Bend::STRAIGHT.way(share).to_bits(), share.to_bits());
        }
    }

    fn random(rng: &mut SplitMix64) -> f64 {
        rng.below(1 << 53) as f64 / (1u64 << 53) as f64
    }

    #[test]
    fn a_part_of_a_curve_has_the_same_course() {
        for seed in 0..200 {
            let mut rng = SplitMix64(seed);
            let motion = [Motion::Straight, Motion::Fader, Motion::Step][seed as usize % 3];
            let points: Vec<_> = (0..6)
                .map(|_| {
                    // Now and then two at one time, so that it jumps.
                    let tick = rng.below(40) as Ticks * 25;
                    // Nothing between silence and -96 dB can be stored, so stay above.
                    let value = match motion {
                        Motion::Fader => random(&mut rng) * 66.0 - 60.0,
                        _ => random(&mut rng),
                    };
                    (tick, value, Bend(random(&mut rng) * 2.0 - 1.0))
                })
                .collect();
            let whole = Curve::bent(motion, points).unwrap();
            let mut ends = [0; 3].map(|_| rng.below(1_100) as Ticks - 50);
            ends.sort_unstable();
            let [from, middle, to] = ends;
            let left = whole.cut(from, middle);
            let right = whole.cut(middle, to);
            assert_eq!((left[0].0, left.last().unwrap().0), (from, middle));
            assert_eq!((right[0].0, right.last().unwrap().0), (middle, to));
            assert!(left.last().unwrap().2.is_straight());
            let both = Curve::bent(motion, left.into_iter().chain(right)).unwrap();
            for _ in 0..200 {
                let tick = from as f64 + random(&mut rng) * (to - from) as f64;
                let travel = |value| match motion {
                    Motion::Fader => fader_position(value),
                    _ => value,
                };
                let off = travel(whole.at(tick)) - travel(both.at(tick));
                assert!(off.abs() < 1e-12, "seed {seed} at {tick}: {off}");
            }
        }
    }

    #[test]
    fn two_parts_of_a_line_make_it_whole_again() {
        let mut rng = SplitMix64(3);
        for _ in 0..10_000 {
            let line = Bend(random(&mut rng) * 2.0 - 1.0);
            let cut = (1.0 + rng.below(999) as f64) / 1_000.0;
            let [left, right] = [line.part(0.0, cut), line.part(cut, 1.0)];
            let whole = Bend::whole(left, right, cut).unwrap();
            assert!((whole.0 - line.0).abs() < 1e-9, "{line:?} at {cut}");
            assert_eq!(Bend::whole(left, Bend(right.0 + 1e-6), cut), None);
        }
        let straight = [Bend::STRAIGHT; 2];
        assert_eq!(
            Bend::whole(straight[0], straight[1], 0.3),
            Some(straight[0])
        );
        assert_eq!(Bend::whole(Bend(-0.9), Bend(0.9), 0.01), None);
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
