//! LFOs: slow waves that move knobs. The window draws them with the same functions.

use moss_project_model::Bend;
use moss_sound_kit::sine;

/// The points of a drawn shape that are on, in the order of their times.
#[derive(Clone, Copy, Default)]
pub struct Points {
    points: [Point; 16],
    count: usize,
}

#[derive(Clone, Copy, Default)]
struct Point {
    /// From 0 to 1, as the level.
    time: f64,
    level: f64,
    /// Of the line that leaves it, from -1 to 1.
    curve: f64,
}

impl Points {
    /// Those of LFO `n`, counted from 0. `knob` tells where a knob stands, in its own unit.
    pub fn new(n: usize, knob: impl Fn(u16) -> f64) -> Self {
        let mut all = Self::default();
        let first = 4410 + 100 * n as u16;
        for on in (first..first + 64).step_by(4).filter(|on| knob(*on) != 0.) {
            let [time, level, curve] = [1, 2, 3].map(|part| knob(on + part) * 0.01);
            // Of two at the same time, the one with the higher number comes behind the other,
            // so a line can jump.
            let at = all.points[..all.count].partition_point(|other| other.time <= time);
            all.points[at..=all.count].rotate_right(1);
            all.points[at] = Point { time, level, curve };
            all.count += 1;
        }
        all
    }

    /// The points are on a circle: the last one leads to the first. A line that is bent all
    /// the way holds its level and then jumps, so 16 points are 16 steps. The others have the
    /// shapes of automation.
    fn at(&self, phase: f64) -> f64 {
        let points = &self.points[..self.count];
        let (Some(first), Some(last)) = (points.first(), points.last()) else {
            return 0.5;
        };
        let next = points.partition_point(|point| point.time <= phase);
        let (from, start) = match next.checked_sub(1) {
            Some(before) => (&points[before], points[before].time),
            None => (last, last.time - 1.),
        };
        let (to, end) = match points.get(next) {
            Some(to) => (to, to.time),
            None => (first, first.time + 1.),
        };
        if from.curve.abs() == 1. || start == end {
            return from.level;
        }
        let bend = Bend::new(from.curve).unwrap_or_default();
        from.level + (to.level - from.level) * bend.way((phase - start) / (end - start))
    }
}

/// An LFO at a phase from 0 to 1, where 1 is the end of a cycle. `shape` is the place in the
/// menu. `random` is what the shape Random has drawn for the cycle.
pub fn lfo_value(shape: usize, points: &Points, phase: f64, random: f64) -> f64 {
    match shape {
        0 => 0.5 + 0.5 * sine(phase),
        1 => 1. - (2. * phase - 1.).abs(),
        2 => phase,
        3 => 1. - phase,
        4 => f64::from(u8::from(phase < 0.5)),
        5 => random,
        _ => points.at(phase),
    }
}
