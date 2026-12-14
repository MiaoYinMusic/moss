//! Curves of automation: their points, one by one and as a whole.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

mod regions;
use super::{finite, title};
use crate::value::Birth;
use crate::{
    Automated, ChangeId, ChangeKind, Curve, Device, EditError, Editor, Field, MAX_TIME, PersonId,
    Point, PointId, Ticks, TrackId,
};
use regions::RegionLane;

/// Two values that are as near as this are the same for a curve.
const SAME: f64 = 1e-9;

/// The local history position when a gesture began. A partner's clock may
/// be behind ours, so comparing timestamps would miss late arrivals.
#[derive(Clone, Copy, Debug)]
pub struct AutomationPass(usize);

impl AutomationPass {
    fn concurrent(self, editor: &Editor, point: PointId) -> Option<ChangeId> {
        // A partner can move or restore a point we created. Check every
        // current field, using its last write including Undo and Redo.
        let record = editor.document.record(point.0)?;
        record
            .entries()
            .filter_map(|(_, entry)| {
                let change = editor.history.arrived_since(entry.stamp, self.0)?;
                (change.author.person != editor.me()).then_some(change.id)
            })
            .max()
    }

    /// Exclude the other ride, including its guards. Otherwise undoing
    /// that ride can leave its value in our guard. Unrelated edits outside
    /// the cut still determine the slope leading into it.
    pub(super) fn before_write(
        self,
        editor: &Editor,
        range: &Range<Ticks>,
        points: impl Iterator<Item = Point> + Clone,
    ) -> Vec<Point> {
        let overlapping: BTreeSet<_> = points
            .clone()
            .filter(|p| range.contains(&p.tick))
            .filter_map(|p| self.concurrent(editor, p.id))
            .collect();
        points
            .filter(|p| {
                overlapping.is_empty()
                    || self
                        .concurrent(editor, p.id)
                        .is_none_or(|id| !overlapping.contains(&id))
            })
            .collect()
    }
}

impl Editor {
    /// Keep this until the last pass of a continuous gesture.
    pub fn begin_automation(&self) -> AutomationPass {
        AutomationPass(self.history.steps.len())
    }

    /// Changes the last tempo point at or before the playhead.
    pub fn set_tempo_at(&mut self, tick: Ticks, bpm: crate::Bpm) -> Result<(), EditError> {
        let of = Automated::Tempo;
        let list = self.project.points(of);
        match list.iter().rev().find(|p| p.tick > 0 && p.tick <= tick) {
            Some(p) => self.change_points(
                of,
                &[Point {
                    value: bpm.get(),
                    ..*p
                }],
                "Change Tempo",
            ),
            None => self.set_bpm(bpm),
        }
    }

    /// None holds the value until the next point. Zero makes a linear ramp.
    pub fn bend_points(
        &mut self,
        of: Automated,
        ids: &[PointId],
        bend: Option<f64>,
    ) -> Result<(), EditError> {
        if of != Automated::Tempo {
            return Err(EditError::WrongKind(
                "choose tempo points to make a tempo ramp",
            ));
        }
        let bend = bend.map(finite).transpose()?.map(|b| b.clamp(-1., 1.));
        self.edit(ChangeKind::Edit, "Change Tempo Ramp", |editor| {
            for &id in ids {
                if crate::mixing::point(id, of, &editor.document).is_some()
                    && editor.project.bend(id) != bend
                {
                    editor.put(id, Field::BEND, bend);
                }
            }
            Ok(())
        })
    }

    /// Adds points to a curve, as times and values.
    pub fn add_points(
        &mut self,
        of: Automated,
        points: &[(Ticks, f64)],
    ) -> Result<Vec<PointId>, EditError> {
        let label = title("Add", points.len(), "Automation Point");
        self.edit(ChangeKind::Edit, &label, |editor| {
            if let Some(lane) = editor.check_automated(of)? {
                return points
                    .iter()
                    .map(|&(tick, value)| lane.add(editor, tick, value))
                    .collect();
            }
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
            if let Some(lane) = editor.check_automated(of)? {
                return lane.change(editor, points, false, label);
            }
            editor.put_points(of, points)
        })
    }

    /// Moves points to the times and values in `points`, as people drag them.
    /// Other points that the group passes on its way are deleted. Those between
    /// the moved ones stay.
    pub fn move_points(&mut self, of: Automated, points: &[Point]) -> Result<(), EditError> {
        let label = title("Move", points.len(), "Automation Point");
        self.edit(ChangeKind::Edit, &label, |editor| {
            if let Some(lane) = editor.check_automated(of)? {
                return lane.change(editor, points, true, &label);
            }
            let passed = editor.passed_points(of, points);
            editor.drop_points(of, |point| passed.contains(&point.id));
            editor.put_points(of, points)
        })
    }

    /// The points that a move as in [`Self::move_points`] deletes.
    pub fn passed_points(&self, of: Automated, moved: &[Point]) -> BTreeSet<PointId> {
        if let Ok(Some(lane)) = self.check_automated(of) {
            return lane.passed(self, moved);
        }
        passed_points(&self.project.points(of), moved)
    }

    pub fn delete_points(&mut self, of: Automated, ids: &[PointId]) -> Result<(), EditError> {
        let label = title("Delete", ids.len(), "Automation Point");
        self.edit(ChangeKind::Edit, &label, |editor| {
            if let Some(lane) = editor.check_automated(of)? {
                return lane.delete(editor, ids);
            }
            let ids: BTreeSet<_> = ids.iter().copied().collect();
            editor.drop_points(of, |point| ids.contains(&point.id));
            Ok(())
        })
    }

    /// Deletes all points of these curves.
    pub fn delete_automation(&mut self, curves: &[Automated]) -> Result<(), EditError> {
        self.edit(ChangeKind::Edit, "Delete Automation", |editor| {
            for of in curves {
                if let Some(lane) = editor.check_automated(*of)? {
                    for source in lane.sources(editor) {
                        if editor.notes_locked_by(source).is_none() {
                            editor.delete_control_kind(source, lane.kind)?;
                        }
                    }
                } else {
                    editor.drop_points(*of, |_| true);
                }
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
        self.write_automation_since(self.begin_automation(), of, range, points, fixed)
    }

    /// Like [`Self::write_automation`], preserving concurrent edits.
    pub fn write_automation_since(
        &mut self,
        pass: AutomationPass,
        of: Automated,
        range: Range<Ticks>,
        points: &[(Ticks, f64)],
        fixed: f64,
    ) -> Result<(), EditError> {
        self.write_course(pass, of, range, points, fixed, None)
            .map(drop)
    }

    /// Changes a point at the stopped playhead, or inserts one on an existing
    /// curve. Without a curve here, turning the knob only changes its setting.
    pub fn write_automation_point(
        &mut self,
        of: Automated,
        tick: Ticks,
        value: f64,
    ) -> Result<(), EditError> {
        let lane = self.check_automated(of)?;
        if self.project.heard_curve(of).is_none() {
            return Ok(());
        }
        if let Some(lane) = lane {
            return self.group("Write Automation", |editor| {
                lane.write_stopped(editor, tick, value)
            });
        }
        let points = self.project.points(of);
        if let Some(point) = points.iter().rev().find(|p| p.tick == tick) {
            self.change_points(of, &[Point { value, ..*point }], "Change Automation")
        } else {
            self.add_points(of, &[(tick, value)]).map(drop)
        }
    }

    /// Writes a recorded pass. The return to the old curve ends at the region
    /// edge at the latest. Reports the owner of the first skipped region.
    pub fn write_ride(
        &mut self,
        of: Automated,
        points: &[(Ticks, f64)],
        fixed: f64,
        return_time: Ticks,
    ) -> Result<Option<PersonId>, EditError> {
        self.write_ride_since(self.begin_automation(), of, points, fixed, return_time)
    }

    /// Like [`Self::write_ride`], preserving concurrent edits.
    pub fn write_ride_since(
        &mut self,
        pass: AutomationPass,
        of: Automated,
        points: &[(Ticks, f64)],
        fixed: f64,
        return_time: Ticks,
    ) -> Result<Option<PersonId>, EditError> {
        let (Some(first), Some(last)) = (points.first(), points.last()) else {
            return Ok(None);
        };
        let end = last.0.saturating_add(return_time.max(1));
        self.write_course(pass, of, first.0..end, points, fixed, Some(last.0))
    }

    fn write_course(
        &mut self,
        pass: AutomationPass,
        of: Automated,
        range: Range<Ticks>,
        points: &[(Ticks, f64)],
        fixed: f64,
        release: Option<Ticks>,
    ) -> Result<Option<PersonId>, EditError> {
        self.edit(ChangeKind::Edit, "Write Automation", |editor| {
            let lane = editor.check_automated(of)?;
            let range = range.start.clamp(0, MAX_TIME)..range.end.clamp(0, MAX_TIME);
            if range.is_empty() {
                return Err(EditError::OutOfRange(
                    "there is no time between the two ends",
                ));
            }
            let fixed = of.limit(finite(fixed)?);
            let mut new: Vec<_> = points.to_vec();
            new.sort_by_key(|(tick, _)| *tick);
            for (tick, value) in &mut new {
                if !range.contains(tick) {
                    return Err(EditError::OutOfRange("a point lies outside of the range"));
                }
                *value = of.limit(finite(*value)?);
            }
            if let Some(lane) = lane {
                return lane.write(editor, pass, range, new, fixed, release);
            }
            let list = editor.project.points(of);
            let list = pass.before_write(editor, &range, list.iter().copied());
            let old = Curve::new(of.motion(), list.iter().map(|p| (p.tick, p.value)));
            let was = |tick: Ticks| old.as_ref().map_or(fixed, |curve| curve.at(tick as f64));
            let (before, after) = (range.start - 1, range.end);
            let ends = [(before, was(before)), (after, was(after))];
            let is_there = |tick| list.iter().any(|point| point.tick == tick);
            let has_earlier = list.iter().any(|point| point.tick < before);
            let has_later = list.iter().any(|point| point.tick > range.end);
            for point in list.iter().filter(|p| range.contains(&p.tick)) {
                editor.put(point.id, Field::DELETED, true);
            }
            let [(before, left), (after, right)] = ends;
            let first = new.first().map_or(right, |(_, value)| *value);
            if before >= 0 && !is_there(before) && (has_earlier || differs(left, first)) {
                editor.put_point(of, before, left)?;
            }
            let last = new.last().map_or(left, |(_, value)| *value);
            if !is_there(after) && (has_later || differs(right, last)) {
                editor.put_point(of, after, right)?;
            }
            for (tick, value) in new {
                editor.put_point(of, tick, value)?;
            }
            Ok(None)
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
            if !(0.0..=1.0).contains(&tolerance) {
                return Err(EditError::OutOfRange(
                    "choose a thinning tolerance from 0 to 1",
                ));
            }
            let mut dropped = 0;
            for of in curves {
                if let Some(lane) = editor.check_automated(*of)? {
                    for source in lane.sources(editor) {
                        dropped += editor.thin_controls(source, lane.kind, tolerance)?;
                    }
                    continue;
                }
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

    fn check_automated(&self, of: Automated) -> Result<Option<RegionLane>, EditError> {
        match of {
            Automated::Tempo => {}
            Automated::Volume(track) | Automated::Pan(track) | Automated::Mute(track) => {
                self.find_track(track)?;
            }
            Automated::Level(send) => {
                self.find_send(send)?;
            }
            Automated::Knob(slot, _) => {
                if !matches!(self.find_slot(slot)?.device, Device::BuiltIn(_)) {
                    return Err(EditError::WrongKind(
                        "choose a VST3 parameter for this plug-in. Knobs belong to built-in effects",
                    ));
                }
            }
            Automated::Parameter(slot, id) => return RegionLane::of(self, slot, id),
        }
        Ok(None)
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
        for point in points {
            check_tick(point.tick)?;
            let value = of.limit(finite(point.value)?);
            let Some(old) = crate::mixing::point(point.id, of, &self.document) else {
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

fn passed_points(list: &[Point], moved: &[Point]) -> BTreeSet<PointId> {
    // A point may have disappeared during the drag. Neither end of its
    // proposed move should count towards the swept range.
    let moving: BTreeMap<_, _> = moved.iter().map(|p| (p.id, p.tick)).collect();
    let pairs = list
        .iter()
        .filter_map(|p| Some((p.tick, *moving.get(&p.id)?)));
    let before = pairs.clone().map(|(old, _)| old);
    let after = pairs.map(|(_, new)| new);
    let (Some(old_first), Some(old_last)) = (before.clone().min(), before.max()) else {
        return BTreeSet::new();
    };
    let (Some(first), Some(last)) = (after.clone().min(), after.max()) else {
        return BTreeSet::new();
    };
    let is_passed =
        |tick: Ticks| (first..old_first).contains(&tick) || (tick > old_last && tick <= last);
    let others = list.iter().filter(|point| !moving.contains_key(&point.id));
    let passed = others.filter(|point| is_passed(point.tick));
    passed.map(|point| point.id).collect()
}
