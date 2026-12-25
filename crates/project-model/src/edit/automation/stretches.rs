//! Cut a course at its joins. The two sides of a jump share a tick.

use std::collections::BTreeSet;

use super::differs;
use crate::project::mixing::Points;
use crate::{Automated, EditError, Editor, Field, MAX_TIME, Motion, Point, Ticks};

/// The part from `from` up to but excluding `to`, played `by` ticks later.
/// A copy, also one from another lane, needs points of its own.
#[derive(Clone)]
pub(in crate::edit) struct Stretch {
    pub lane: Points,
    pub from: Ticks,
    pub to: Ticks,
    pub by: Ticks,
    pub copy: bool,
}

#[derive(Clone, Copy)]
struct Sample {
    tick: Ticks,
    value: f64,
    point: Option<Point>,
    copy: bool,
    /// Goes if its neighbours say the same: a sample that was added, and a
    /// point that is only the end of what comes before a join.
    spare: bool,
}

impl Stretch {
    fn samples(&self, out: &mut Vec<Sample>, only_arrives: bool) {
        let list = &self.lane.list;
        let curve = &self.lane.curve;
        let sample = |tick, value, point: Option<Point>| Sample {
            tick: tick + self.by,
            value,
            point,
            copy: self.copy,
            spare: point.is_none(),
        };
        let mut push = |tick, value, point| out.push(sample(tick, value, point));
        let start = list.partition_point(|p| p.tick <= self.from);
        let end = list.partition_point(|p| p.tick < self.to);
        if let Some(p) = list[..start].last().filter(|p| p.tick == self.from) {
            if self.from == 0 && self.by == 0 && !self.copy {
                for p in &list[..start] {
                    push(p.tick, p.value, Some(*p));
                }
            } else {
                push(p.tick, p.value, Some(*p));
            }
        } else {
            push(self.from, curve.at(self.from as f64), None);
        }
        for p in &list[start..end] {
            push(p.tick, p.value, Some(*p));
        }
        if self.to > MAX_TIME {
            return;
        }
        let pair = list.get(end + 1).is_some_and(|p| p.tick == self.to);
        let point = list.get(end).filter(|p| {
            p.tick == self.to && (pair || only_arrives && curve.motion() != Motion::Step)
        });
        let value = point.map_or_else(|| curve.before(self.to), |p| p.value);
        out.push(Sample {
            spare: true,
            ..sample(self.to, value, point.copied())
        });
    }
}

/// Remove only spare samples that the two neighbours already give us.
fn needed(samples: Vec<Sample>, motion: Motion) -> Vec<Sample> {
    let mut kept: Vec<Sample> = Vec::new();
    for next in samples {
        while let Some(mid) = kept.last().filter(|m| m.spare) {
            let expected = match kept.as_slice() {
                [.., prev, _] if prev.tick == mid.tick || motion == Motion::Step => prev.value,
                [.., prev, _] if mid.tick < next.tick => {
                    let share = (mid.tick - prev.tick) as f64 / (next.tick - prev.tick) as f64;
                    motion.between(prev.value, next.value, share)
                }
                _ => next.value,
            };
            if differs(mid.value, expected) {
                break;
            }
            kept.pop();
        }
        kept.push(next);
    }
    while let [.., prev, last] = kept.as_slice()
        && last.spare
        && !differs(prev.value, last.value)
    {
        kept.pop();
    }
    kept
}

impl Editor {
    /// The stretches cover the new timeline in order, without gaps.
    pub(in crate::edit) fn write_stretches(
        &mut self,
        of: Automated,
        stretches: &[Stretch],
    ) -> Result<(), EditError> {
        let starts: BTreeSet<_> = stretches
            .iter()
            .filter(|s| !s.copy)
            .map(|s| s.from)
            .collect();
        let mut samples = Vec::new();
        let mut is_emptied = false;
        for s in stretches {
            let first = samples.len();
            s.samples(&mut samples, !s.copy && !starts.contains(&s.to));
            // A ride that goes takes the corner along that it made behind itself.
            if is_emptied
                && !s.copy
                && let Some(p) = samples[first].point
            {
                samples[first].spare =
                    self.came_with_ride(&p, |span| (span.start..=span.end).contains(&p.tick));
            }
            is_emptied = s.copy && s.lane.list.is_empty();
        }
        // A line through a vacated span may already be right. Its points
        // stay there, even if another stretch needs them elsewhere as well.
        let mut used: BTreeSet<_> = samples
            .iter()
            .filter(|s| !s.copy)
            .filter_map(|s| s.point.filter(|p| p.tick == s.tick).map(|p| p.id))
            .collect();
        for s in &mut samples {
            if !s.copy
                && let Some(p) = s.point
                && p.tick != s.tick
            {
                s.copy = !used.insert(p.id);
            }
        }
        let samples = needed(samples, of.motion());
        let mut kept = BTreeSet::new();
        for group in samples.chunk_by(|a, b| a.tick == b.tick) {
            // New ids follow all previous ids of this session. A partner's
            // points may sort on either side of them.
            let order = |s: &Sample| match s.point {
                Some(p) if !s.copy => (p.id.0.session, p.id.0.number),
                _ => (self.session(), u64::MAX),
            };
            let ordered = group.iter().map(order).is_sorted();
            for s in group {
                if ordered
                    && !s.copy
                    && let Some(p) = s.point
                {
                    kept.insert(p.id);
                    if s.tick != p.tick {
                        self.put(p.id, Field::START, s.tick);
                    }
                } else {
                    let id = self.put_point(of, s.tick, s.value)?;
                    if let Some(p) = s.point {
                        let skip = [Field::BIRTH, Field::DELETED, Field::START, Field::AMOUNT];
                        self.copy_values(p.id.0, id.0, &skip);
                    }
                }
            }
        }
        // A deleted track can come back after the song was rearranged.
        if let Some(lane) = self.project.points.get(&of) {
            let points = lane.list.clone();
            for p in points.iter().filter(|p| !kept.contains(&p.id)) {
                self.put(p.id, Field::DELETED, true);
            }
        }
        Ok(())
    }
}
