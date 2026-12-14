//! Curves of automation: their points, one by one and as a whole.

use std::collections::BTreeSet;
use std::ops::Range;

use super::{finite, title};
use crate::value::Birth;
use crate::{
    Automated, ChangeKind, Device, EditError, Editor, Field, MAX_TIME, Point, PointId, Ticks,
    TrackId,
};

/// Two values that are as near as this are the same for a curve.
const SAME: f64 = 1e-9;

impl Editor {
    /// Adds points to a curve, as times and values.
    pub fn add_points(
        &mut self,
        of: Automated,
        points: &[(Ticks, f64)],
    ) -> Result<Vec<PointId>, EditError> {
        let label = title("Add", points.len(), "Automation Point");
        self.edit(ChangeKind::Edit, &label, |editor| {
            editor.check_automated(of)?;
            let points = points.iter();
            points
                .map(|(tick, value)| editor.put_point(of, *tick, *value))
                .collect()
        })
    }

    /// Gives points the times and values that they have in `points`, and nothing
    /// else. Those that somebody else has just deleted are left out.
    pub fn change_points(
        &mut self,
        of: Automated,
        points: &[Point],
        label: &str,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, label, |editor| {
            editor.check_automated(of)?;
            editor.put_points(of, points)
        })
    }

    /// Moves points to the times and values in `points`, as people drag them.
    /// Other points that the group passes on its way are deleted. Those between
    /// the moved ones stay.
    pub fn move_points(&mut self, of: Automated, points: &[Point]) -> Result<(), EditError> {
        let label = title("Move", points.len(), "Automation Point");
        self.edit(ChangeKind::Edit, &label, |editor| {
            editor.check_automated(of)?;
            let passed = editor.passed_points(of, points);
            editor.drop_points(of, |point| passed.contains(&point.id));
            editor.put_points(of, points)
        })
    }

    /// The points that a move as in [`Self::move_points`] deletes.
    pub fn passed_points(&self, of: Automated, moved: &[Point]) -> BTreeSet<PointId> {
        let moving: BTreeSet<_> = moved.iter().map(|point| point.id).collect();
        let list = self.project.points(of);
        let before = list.iter().filter(|point| moving.contains(&point.id));
        let before = before.map(|point| point.tick);
        let after = moved.iter().map(|point| point.tick);
        let (Some(old_first), Some(old_last)) = (before.clone().min(), before.max()) else {
            return BTreeSet::new();
        };
        let (Some(first), Some(last)) = (after.clone().min(), after.max()) else {
            return BTreeSet::new();
        };
        let is_passed =
            |tick: Ticks| (first..old_first).contains(&tick) || (tick > old_last && tick <= last);
        let others = list.iter().filter(|point| !moving.contains(&point.id));
        let passed = others.filter(|point| is_passed(point.tick));
        passed.map(|point| point.id).collect()
    }

    pub fn delete_points(&mut self, of: Automated, ids: &[PointId]) -> Result<(), EditError> {
        let label = title("Delete", ids.len(), "Automation Point");
        self.edit(ChangeKind::Edit, &label, |editor| {
            editor.check_automated(of)?;
            editor.drop_points(of, |point| ids.contains(&point.id));
            Ok(())
        })
    }

    /// Deletes all points of these curves.
    pub fn delete_automation(&mut self, curves: &[Automated]) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Delete Automation", |editor| {
            for of in curves {
                editor.check_automated(*of)?;
                editor.drop_points(*of, |_| true);
            }
            Ok(())
        })
    }

    /// Replaces a part of a curve: what somebody has drawn, or a fader that was
    /// moved while the song played. Nothing changes outside of `range`.
    ///
    /// `fixed` is where the fader stands if there is no curve yet. The new curve
    /// begins and ends there.
    pub fn write_automation(
        &mut self,
        of: Automated,
        range: Range<Ticks>,
        points: &[(Ticks, f64)],
        fixed: f64,
    ) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Write Automation", |editor| {
            editor.check_automated(of)?;
            let range = range.start.clamp(0, MAX_TIME)..range.end.clamp(0, MAX_TIME);
            if range.is_empty() {
                return Err(EditError::OutOfRange(
                    "there is no time between the two ends",
                ));
            }
            let fixed = of.limit(finite(fixed)?);
            let old = editor.project.curve(of).cloned();
            let was = |tick: Ticks| old.as_ref().map_or(fixed, |curve| curve.at(tick as f64));
            let (before, after) = (range.start - 1, range.end);
            let ends = [(before, was(before)), (after, was(after))];

            let mut new: Vec<_> = points.to_vec();
            new.sort_by_key(|(tick, _)| *tick);
            for (tick, value) in &mut new {
                if !range.contains(tick) {
                    return Err(EditError::OutOfRange("a point lies outside of the range"));
                }
                *value = of.limit(finite(*value)?);
            }
            // The old curve goes on as it was, also if it was on its way from a
            // point in here to one outside.
            let list = editor.project.points(of);
            let is_there = |tick| list.iter().any(|point| point.tick == tick);
            let has_later = list.iter().any(|point| point.tick > range.end);
            editor.drop_points(of, |point| range.contains(&point.tick));
            let [(before, left), (after, right)] = ends;
            let first = new.first().map_or(right, |(_, value)| *value);
            if before >= 0 && !is_there(before) && differs(left, first) {
                editor.put_point(of, before, left)?;
            }
            let last = new.last().map_or(left, |(_, value)| *value);
            if !is_there(after) && (has_later || differs(right, last)) && after < MAX_TIME {
                editor.put_point(of, after, right)?;
            }
            for (tick, value) in new {
                editor.put_point(of, tick, value)?;
            }
            Ok(())
        })
    }

    /// Deletes the points without which the curve has the same course, to within
    /// `tolerance` of the height in which it is drawn. Returns how many those were.
    pub fn thin_automation(
        &mut self,
        curves: &[Automated],
        tolerance: f64,
    ) -> Result<usize, EditError> {
        self.edit(ChangeKind::Edit, "Thin Out Automation", |editor| {
            let mut dropped = 0;
            for of in curves {
                editor.check_automated(*of)?;
                let points = editor.project.points(*of);
                let course: Vec<_> = points.iter().map(|p| (p.tick, p.value)).collect();
                let mut kept = of.thinned(&course, tolerance).into_iter().peekable();
                // In order, so each point is either the next one to keep or goes.
                let goes = points.iter().filter(|point| {
                    let place = (point.tick, point.value);
                    kept.next_if(|next| *next == place).is_none()
                });
                let goes: BTreeSet<_> = goes.map(|point| point.id).collect();
                dropped += goes.len();
                editor.drop_points(*of, |point| goes.contains(&point.id));
            }
            Ok(dropped)
        })
    }

    /// Whether the faders and knobs of tracks follow their curves.
    pub fn ignore_automation(
        &mut self,
        tracks: &[TrackId],
        ignored: bool,
    ) -> Result<(), EditError> {
        let label = match ignored {
            true => "Turn Automation Off",
            false => "Turn Automation On",
        };
        self.edit(ChangeKind::Edit, label, |editor| {
            for track in tracks {
                editor.find_track(*track)?;
                editor.put(*track, Field::IGNORES_AUTOMATION, ignored);
            }
            Ok(())
        })
    }

    // ---- what they share -------------------------------------------------

    fn check_automated(&self, of: Automated) -> Result<(), EditError> {
        match of {
            Automated::Volume(track) | Automated::Pan(track) | Automated::Mute(track) => {
                self.find_track(track).map(drop)
            }
            Automated::Level(send) => self.find_send(send).map(drop),
            Automated::Knob(slot, _) => match self.find_slot(slot)?.device {
                Device::BuiltIn(_) => Ok(()),
                Device::Vst3(_) => Err(EditError::WrongKind(
                    "the parameters of this plug-in are automated in its regions",
                )),
            },
        }
    }

    pub(super) fn put_point(
        &mut self,
        of: Automated,
        tick: Ticks,
        value: f64,
    ) -> Result<PointId, EditError> {
        check_tick(tick)?;
        let value = of.limit(finite(value)?);
        let id = PointId(self.new_id());
        self.put(id, Field::BIRTH, Birth::Point { of, tick, value });
        Ok(id)
    }

    fn put_points(&mut self, of: Automated, points: &[Point]) -> Result<(), EditError> {
        let list = self.project.points(of);
        for point in points {
            check_tick(point.tick)?;
            let value = of.limit(finite(point.value)?);
            let Some(old) = list.iter().find(|old| old.id == point.id) else {
                continue;
            };
            if point.tick != old.tick {
                self.put(point.id, Field::START, point.tick);
            }
            if value != old.value {
                self.put(point.id, Field::AMOUNT, value);
            }
        }
        Ok(())
    }

    fn drop_points(&mut self, of: Automated, goes: impl Fn(&Point) -> bool) {
        for point in self.project.points(of).iter().filter(|point| goes(point)) {
            self.put(point.id, Field::DELETED, true);
        }
    }

    /// Copies a curve, for a copy of what it moves.
    pub(super) fn copy_points(&mut self, from: Automated, to: Automated) -> Result<(), EditError> {
        for point in self.project.points(from).iter() {
            self.put_point(to, point.tick, point.value)?;
        }
        Ok(())
    }
}

fn differs(a: f64, b: f64) -> bool {
    (a - b).abs() > SAME
}

fn check_tick(tick: Ticks) -> Result<(), EditError> {
    match (0..=MAX_TIME).contains(&tick) {
        true => Ok(()),
        false => Err(EditError::OutOfRange(
            "a point must lie between the start of the project and its longest time",
        )),
    }
}
