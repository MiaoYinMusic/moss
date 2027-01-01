//! Curves of automation: their points, one by one and as a whole.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

mod follow;
mod regions;
mod stretches;

use super::{finite, title};
use crate::change::MixEdit;
use crate::project::value::Birth;
use crate::{
    Automated, Bend, ChangeId, ChangeKind, Curve, Document, EditError, Editor, Field, MAX_TIME,
    Motion, PersonId, Point, PointId, Ticks, TrackId,
};
pub use follow::{RegionAutomation, Standing};
use regions::RegionLane;
pub(super) use stretches::Stretch;

/// Two values that are as near as this are the same for a curve.
const SAME: f64 = 1e-9;

/// The newest change that was here when a gesture began. A partner's clock may
/// be behind ours, so comparing timestamps would miss late arrivals. The log
/// keeps the order of arrival, so this still holds after a restart.
#[derive(Clone, Copy, Debug)]
pub struct AutomationPass(pub Option<ChangeId>);

pub(super) struct AutomationWrite {
    start: usize,
    rides: BTreeSet<ChangeId>,
}

impl AutomationPass {
    pub(super) fn writing(
        self,
        editor: &Editor,
        ride: Option<(Automated, &Range<Ticks>)>,
    ) -> AutomationWrite {
        let place = self.0.and_then(|id| editor.history.place(id));
        let start = place.map_or(0, |place| place + 1);
        let mut rides = BTreeSet::new();
        if let Some((of, range)) = ride {
            // A ride can cross this whole range without a sample inside it.
            let overlaps = |change: &crate::Change| {
                change.mix_edits().any(|edit| {
                    matches!(edit, MixEdit::Ride(target, span)
                        if target == of && span.start < range.end && range.start < span.end)
                })
            };
            for step in &editor.history.steps[start..] {
                let change = &step.change;
                if change.author.person == editor.me() {
                    continue;
                }
                let redone = match change.kind {
                    ChangeKind::Redo(undo) => editor.history.undone_by(undo),
                    _ => &[],
                };
                if overlaps(change)
                    || redone
                        .iter()
                        .filter_map(|id| editor.history.step(*id))
                        .any(|step| overlaps(&step.change))
                {
                    rides.insert(change.id);
                }
            }
        }
        AutomationWrite { start, rides }
    }
}

impl AutomationWrite {
    fn concurrent(&self, editor: &Editor, point: PointId) -> Option<ChangeId> {
        // A partner can move or restore a point we created. Check every
        // current field, using its last write including Undo and Redo.
        // A ride also bends the line that it cuts, whose point is not its own.
        let record = editor.document.record(point.0)?;
        record
            .entries()
            .filter(|(field, _)| *field != Field::LINE_BEND)
            .filter_map(|(_, entry)| {
                let change = editor.history.arrived_since(entry.stamp, self.start)?;
                (change.author.person != editor.me()).then_some(change.id)
            })
            .max()
    }

    /// The live points this write may replace, and the curve it cuts.
    /// A partner's ride stays live but must not leave its value in our guard.
    pub(super) fn before_write(
        &self,
        editor: &Editor,
        range: &Range<Ticks>,
        points: &[Point],
        motion: Motion,
        read_point: impl Fn(PointId, &Document) -> Option<Point>,
    ) -> (Vec<Point>, Option<Curve>) {
        let mut overlapping = self.rides.clone();
        overlapping.extend(
            points
                .iter()
                .filter(|p| range.contains(&p.tick))
                .filter_map(|p| self.concurrent(editor, p.id)),
        );
        if overlapping.is_empty() {
            return (points.to_vec(), Curve::of(motion, points));
        }
        let mut origins = BTreeSet::new();
        let mut kept = Vec::with_capacity(points.len());
        for &point in points {
            let Some(id) = self
                .concurrent(editor, point.id)
                .filter(|id| overlapping.contains(id))
            else {
                kept.push(point);
                continue;
            };
            origins.insert(id);
            // A redo makes a ride visible with a new stamp, but its bend keeps the old origin.
            if let Some(step) = editor.history.step(id)
                && let ChangeKind::Redo(undo) = step.change.kind
                && let Some(record) = editor.document.record(point.id.0)
            {
                let undone = editor.history.undone_by(undo);
                let redone = record.entries().filter_map(|(field, entry)| {
                    (field != Field::LINE_BEND && entry.stamp == id).then_some(entry.origin)
                });
                origins.extend(
                    redone
                        .chain([record.created()])
                        .filter(|id| undone.contains(id)),
                );
            }
        }
        if origins.is_empty() || motion == Motion::Step {
            let curve = Curve::of(motion, &kept);
            return (kept, curve);
        }
        // A cut changes the bend and can hide the other end of the old line.
        let deleted: BTreeSet<_> = origins
            .iter()
            .filter_map(|id| editor.history.step(*id))
            .flat_map(|step| &step.change.writes)
            .filter(|write| write.deletes())
            .map(|write| write.object)
            .filter(|&id| {
                editor.document.record(id).is_some_and(|record| {
                    matches!(
                        record.birth(),
                        Some(Birth::Point { .. } | Birth::Control { .. })
                    ) && !origins.contains(&record.created())
                        && record.is_deleted()
                        && record
                            .entry(Field::DELETED)
                            .is_some_and(|entry| origins.contains(&entry.origin))
                })
            })
            .collect();
        let cut: BTreeSet<_> = kept
            .iter()
            .map(|p| p.id.0)
            .chain(deleted.iter().copied())
            .filter(|&id| {
                editor
                    .document
                    .entry(id, Field::LINE_BEND)
                    .is_some_and(|entry| origins.contains(&entry.origin))
            })
            .collect();
        if cut.is_empty() && deleted.is_empty() {
            let curve = Curve::of(motion, &kept);
            return (kept, curve);
        }
        let mut prior = Document::default();
        for &id in &deleted {
            if let Some(record) = editor.document.record(id) {
                for (field, entry) in record.entries() {
                    if field != Field::DELETED && (field != Field::LINE_BEND || !cut.contains(&id))
                    {
                        prior.write(id, field, entry.clone());
                    }
                }
            }
        }
        // What somebody has taken back does not count any more. The step that took it back does.
        let undone = editor.history.undone();
        for step in &editor.history.steps {
            let change = &step.change;
            for write in &change.writes {
                let origin = write.origin.unwrap_or(change.id);
                if (write.field == Field::LINE_BEND && cut.contains(&write.object)
                    || write.field == Field::DELETED && deleted.contains(&write.object))
                    && !origins.contains(&origin)
                    && !undone.includes(change.id, (write.object, write.field))
                {
                    prior.write(write.object, write.field, write.entry(change.id));
                }
            }
        }
        let mut reference = kept.clone();
        for point in &mut reference {
            if cut.contains(&point.id.0) {
                point.bend = prior
                    .record(point.id.0)
                    .map_or(Bend::STRAIGHT, |record| record.bend());
            }
        }
        reference.extend(
            deleted
                .into_iter()
                .filter_map(|id| read_point(PointId(id), &prior)),
        );
        reference.sort_by_key(|point| (point.tick, point.id));
        (kept, Curve::of(motion, &reference))
    }
}

#[derive(Clone, Copy)]
enum End {
    Return,
    Hold,
    Ride(Ticks),
}

// An isolated point one tick before a jump keeps the previous value
// from spreading backwards. When the ride itself is selected, remove
// its last sample too and let the two outside values meet.
fn cut_count(range: &Range<Ticks>, ticks: impl Iterator<Item = Ticks>) -> usize {
    let mut count = 0;
    let mut incoming = false;
    let mut at_end = false;
    for t in ticks {
        if range.contains(&t) {
            count += 1;
            incoming = t == range.end - 1;
        }
        at_end |= t == range.end;
    }
    if count == 1 && incoming && at_end {
        0
    } else {
        count
    }
}

impl Editor {
    /// Keep this until the last pass of a continuous gesture.
    pub fn begin_automation(&self) -> AutomationPass {
        AutomationPass(self.history.steps.last().map(|step| step.change.id))
    }

    /// Adds points to a curve, as times and values. A bent line that they cut goes on
    /// behind each of them. A value that somebody chooses goes through [`Self::limit`] before.
    pub fn add_points(
        &mut self,
        of: Automated,
        points: &[(Ticks, f64)],
    ) -> Result<Vec<PointId>, EditError> {
        let points: Vec<_> = points.iter().map(|&(t, value)| (t, value, None)).collect();
        self.insert_points(of, &points)
    }

    /// Like [`Self::add_points`] for a course, which has its own lines from its first to
    /// its last point.
    pub fn add_course(
        &mut self,
        of: Automated,
        points: &[(Ticks, f64, Bend)],
    ) -> Result<Vec<PointId>, EditError> {
        let last = points.iter().map(|p| p.0).max();
        let own = |(tick, value, bend)| (tick, value, (Some(tick) != last).then_some(bend));
        let points: Vec<_> = points.iter().copied().map(own).collect();
        self.insert_points(of, &points)
    }

    fn insert_points(
        &mut self,
        of: Automated,
        points: &[(Ticks, f64, Option<Bend>)],
    ) -> Result<Vec<PointId>, EditError> {
        let label = match of {
            Automated::Tempo => title(points.len(), "Add Tempo Point", "Add {n} Tempo Points"),
            _ => title(
                points.len(),
                "Add Automation Point",
                "Add {n} Automation Points",
            ),
        };
        self.edit(ChangeKind::Edit, &label, |editor| {
            // A pasted course is like one that was drawn.
            let ticks = points.iter().map(|p| p.0);
            if let Some((first, last)) = ticks.clone().min().zip(ticks.max())
                && first < last
            {
                editor.note_mix(MixEdit::Ride(of, first..last.saturating_add(1)));
            }
            if let Some(lane) = editor.check_automated(of)? {
                return lane.insert(editor, points);
            }
            let ticks = points.iter().map(|p| (p.0, p.2));
            let bends = editor.cut_lines(&editor.project.points(of), of.motion(), ticks);
            let points = points.iter().zip(bends);
            points
                .map(|(p, bend)| editor.put_line(of, p.0, p.1, bend))
                .collect()
        })
    }

    /// Cuts the lines of a curve at the times of new points. Returns the bends for these:
    /// their own, or else that of what is behind the cut.
    fn cut_lines(
        &mut self,
        list: &[Point],
        motion: Motion,
        new: impl Iterator<Item = (Ticks, Option<Bend>)> + Clone,
    ) -> Vec<Bend> {
        let curve = Curve::of(motion, list);
        let ticks: BTreeSet<_> = new.clone().map(|(tick, _)| tick).collect();
        let next = |tick: Ticks| {
            let mut later = ticks.range(tick.saturating_add(1)..);
            later.next().copied().unwrap_or(MAX_TIME)
        };
        for (i, point) in list.iter().enumerate() {
            // The last one gets a line only now, which nobody has bent.
            let end = list.get(i + 1).map(|next| next.tick);
            let has_line = end.or(ticks.last().copied()) > Some(point.tick);
            if let Some(curve) = curve.as_ref().filter(|_| has_line) {
                self.bend_line(point, curve.bend_after(i, point.tick, next(point.tick)));
            }
        }
        let rest = |tick| curve.as_ref().map(|c| c.bend_at(tick, next(tick)));
        new.map(|(tick, own)| own.or_else(|| rest(tick)).unwrap_or_default())
            .collect()
    }

    /// Gives points the times, values and bends that they have in `points`, and nothing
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

    /// Moves points to the times and values in `points`, as people drag them. They keep
    /// the bends that they have there.
    /// Other points that the group passes on its way are deleted. Those between
    /// the moved ones stay.
    pub fn move_points(&mut self, of: Automated, points: &[Point]) -> Result<(), EditError> {
        let label = match of {
            Automated::Tempo => title(points.len(), "Move Tempo Point", "Move {n} Tempo Points"),
            _ => title(
                points.len(),
                "Move Automation Point",
                "Move {n} Automation Points",
            ),
        };
        self.edit(ChangeKind::Edit, &label, |editor| {
            if let Some(lane) = editor.check_automated(of)? {
                return lane.change(editor, points, true, &label);
            }
            let passed = editor.passed_points(of, points);
            editor.delete_from(of, |point| passed.contains(&point.id));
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
        let label = match of {
            Automated::Tempo => title(ids.len(), "Delete Tempo Point", "Delete {n} Tempo Points"),
            _ => title(
                ids.len(),
                "Delete Automation Point",
                "Delete {n} Automation Points",
            ),
        };
        self.edit(ChangeKind::Edit, &label, |editor| {
            if let Some(lane) = editor.check_automated(of)? {
                return lane.delete(editor, ids);
            }
            let ids: BTreeSet<_> = ids.iter().copied().collect();
            editor.delete_from(of, |point| ids.contains(&point.id));
            Ok(())
        })
    }

    fn delete_from(&mut self, of: Automated, goes: impl Fn(&Point) -> bool) {
        match of {
            Automated::Tempo => self.drop_tempo(goes),
            _ => self.drop_points(of, goes),
        }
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
                    editor.note_mix(MixEdit::Ride(*of, 0..MAX_TIME));
                    editor.delete_from(*of, |_| true);
                }
            }
            Ok(())
        })
    }

    /// Join the two sides of a cut without extending a slope into the
    /// rest of the song. Count removed points, not the new boundary points.
    pub fn delete_automation_range(
        &mut self,
        of: Automated,
        range: Range<Ticks>,
        fixed: f64,
    ) -> Result<usize, EditError> {
        self.group("Delete Automation", |e| {
            if range.is_empty() || range.start < 0 || range.end > MAX_TIME {
                return Err(EditError::OutOfRange(
                    "choose an end after the start and inside the project",
                ));
            }
            if let Some(lane) = e.check_automated(of)? {
                return lane.cut(e, range, fixed);
            }
            let old = e.project.points(of);
            let count = cut_count(&range, old.iter().map(|p| p.tick));
            if count > 0 {
                e.write_automation(of, range, &[], fixed)?;
            }
            Ok(count)
        })
    }

    /// Like [`Self::write_automation`], with bent lines. If it holds, the final value stays
    /// up to the next point strictly after the write.
    pub fn write_lines(
        &mut self,
        of: Automated,
        range: Range<Ticks>,
        points: &[(Ticks, f64, Bend)],
        fixed: f64,
        holds: bool,
    ) -> Result<(), EditError> {
        let end = if holds { End::Hold } else { End::Return };
        self.write_course(self.begin_automation(), of, range, points, fixed, end)
            .map(drop)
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
        self.write_course(pass, of, range, &straight(points), fixed, End::Return)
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
            let value = self.limit(of, finite(value)?);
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
        let ride = End::Ride(last.0);
        self.write_course(pass, of, first.0..end, &straight(points), fixed, ride)
    }

    fn write_course(
        &mut self,
        pass: AutomationPass,
        of: Automated,
        range: Range<Ticks>,
        points: &[(Ticks, f64, Bend)],
        fixed: f64,
        end: End,
    ) -> Result<Option<PersonId>, EditError> {
        self.edit(ChangeKind::Edit, "Write Automation", |editor| {
            let lane = editor.check_automated(of)?;
            let range = range.start.clamp(0, MAX_TIME)..range.end.clamp(0, MAX_TIME);
            if range.is_empty() {
                return Err(EditError::OutOfRange(
                    "there is no time between the two ends",
                ));
            }
            // The standing value can come from a newer Moss.
            let fixed = of.limit(finite(fixed)?);
            let mut new: Vec<_> = points.to_vec();
            new.sort_by_key(|p| p.0);
            for (tick, value, bend) in &mut new {
                if !range.contains(tick) {
                    return Err(EditError::OutOfRange("a point lies outside of the range"));
                }
                *value = editor.limit(of, finite(*value)?);
                check_bend(of.motion(), *bend)?;
            }
            editor.note_mix(MixEdit::Ride(of, range.clone()));
            let write = pass.writing(editor, Some((of, &range)));
            if let Some(lane) = lane {
                return lane.write(editor, &write, range, new, fixed, end);
            }
            if of == Automated::Tempo {
                // It begins at the start of the song and has ramps.
                return Err(EditError::WrongKind(
                    "the tempo is not written like a fader. Write its changes with write_tempo",
                ));
            }
            let points = editor.project.points(of);
            let (list, old) =
                write.before_write(editor, &range, &points, of.motion(), |id, doc| {
                    crate::project::mixing::point(id, of, doc)
                });
            let was = |tick: Ticks| old.as_ref().map_or(fixed, |curve| curve.at(tick as f64));
            let bend = |from, to| (old.as_ref()).map_or(Bend::STRAIGHT, |c| c.bend_at(from, to));
            let (before, after) = (range.start - 1, range.end);
            let ends = [(before, was(before)), (after, was(after))];
            let is_there = |tick| list.iter().any(|point| point.tick == tick);
            let has_earlier = list.iter().any(|point| point.tick < before);
            let has_later = list.iter().any(|point| point.tick > range.end);
            // The incoming side of a jump at the start belongs to what comes before,
            // unless the new course begins with a jump of its own.
            let jumps = new.get(1).is_some_and(|p| p.0 == range.start);
            let incoming = list
                .windows(2)
                .find(|pair| pair.iter().all(|p| p.tick == range.start))
                .filter(|_| !new.is_empty() && !jumps)
                .map(|pair| pair[0].id);
            for point in list.iter().filter(|p| range.contains(&p.tick)) {
                if Some(point.id) != incoming {
                    editor.put(point.id, Field::DELETED, true);
                } else {
                    // It had no line of its own, and gets one if the new course begins later.
                    editor.bend_line(point, Bend::STRAIGHT);
                }
            }
            let [(before, left), (after, right)] = ends;
            // The line that is cut goes on behind the range.
            let rest = bend(after, MAX_TIME);
            editor.bend_before_write(&points, &list, before, old.as_ref());
            let first = new.first().map_or(right, |p| p.1);
            if before >= 0
                && !is_there(before)
                && (new.is_empty() || has_earlier || differs(left, first))
            {
                editor.put_point(of, before, left)?;
            }
            let last = new.last().map_or(left, |p| p.1);
            if matches!(end, End::Hold) {
                for p in list.iter().filter(|p| p.tick == after) {
                    editor.put(p.id, Field::DELETED, true);
                }
                let next = list.iter().find(|p| p.tick > after).map(|p| p.tick);
                if let Some(next) = next {
                    editor.put_point(of, next - 1, last)?;
                }
                // The held value counts as written, too.
                editor.note_mix(MixEdit::Ride(of, after..next.unwrap_or(MAX_TIME)));
            } else {
                // Even one tick of interpolation can let several samples through
                // before a silent range ends. Put both sides of a fader jump at
                // the boundary.
                let returns = matches!(end, End::Return);
                let fader = returns && of.motion() == crate::Motion::Fader;
                let jump = fader && new.last().is_some_and(|p| p.0 == after - 1) && last != right;
                let mut boundary: Vec<_> = list.iter().filter(|p| p.tick == after).collect();
                if jump {
                    for point in boundary {
                        editor.put(point.id, Field::DELETED, true);
                    }
                    editor.put_point(of, after, last)?;
                    editor.put_line(of, after, right, rest)?;
                } else if returns && boundary.len() > 1 {
                    // Only the outgoing side of a jump belongs to the next range.
                    boundary.pop();
                    for point in boundary {
                        editor.put(point.id, Field::DELETED, true);
                    }
                } else if !is_there(after) && (new.is_empty() || has_later || differs(right, last))
                {
                    editor.put_line(of, after, right, rest)?;
                }
            }
            for (tick, value, bend) in new {
                editor.put_line(of, tick, value, bend)?;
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
                let mut goes = BTreeSet::new();
                // A bent line keeps both of its ends.
                for points in points.chunk_by(|a, _| a.bend.is_straight()) {
                    let course: Vec<_> = points.iter().map(|p| (p.tick, p.value)).collect();
                    goes.extend(left_out(points, of.thinned(&course, tolerance)));
                }
                if *of == Automated::Tempo {
                    for end in editor.project.ends_of_tempo_ramps() {
                        goes.remove(&end);
                    }
                }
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
                if matches!(of, Automated::Pan(_)) {
                    self.audio_path(track)?;
                } else {
                    self.find_track(track)?;
                }
            }
            Automated::Level(send) => {
                self.find_send(send)?;
            }
            Automated::Knob(slot, id) => {
                let found = self.find_slot(slot)?;
                if let Some(fx) = found.device.midi_effect() {
                    self.check_slot(&found)?;
                    if !fx.knobs().iter().any(|k| k.id == id) {
                        return Err(EditError::OutOfRange("choose a MIDI knob to automate"));
                    }
                }
                if !found.device.has_knobs() {
                    return Err(EditError::WrongKind(
                        "choose a plug-in parameter for this plug-in. Knobs belong to built-in effects",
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
        self.put_line(of, tick, value, Bend::STRAIGHT)
    }

    /// A point with the bend of the line to the next one.
    pub(super) fn put_line(
        &mut self,
        of: Automated,
        tick: Ticks,
        value: f64,
        bend: Bend,
    ) -> Result<PointId, EditError> {
        check_tick(tick)?;
        check_bend(of.motion(), bend)?;
        let value = of.limit(finite(value)?);
        let id = PointId(self.new_id());
        self.put(id, Field::BIRTH, Birth::Point { of, tick, value });
        self.put(id, Field::LINE_BEND, bend);
        Ok(id)
    }

    /// What is no bend stays as it is until the line gets one.
    pub(super) fn bend_line(&mut self, point: &Point, bend: Bend) {
        if bend != point.bend {
            self.put(point.id, Field::LINE_BEND, bend);
        }
    }

    pub(super) fn bend_before_write(
        &mut self,
        points: &[Point],
        kept: &[Point],
        before: Ticks,
        old: Option<&Curve>,
    ) {
        let end = |points: &[Point]| points.partition_point(|p| p.tick <= before);
        // If the other ride comes first, its guard still ends the line in the song.
        if let Some(point) = points[..end(points)].last()
            && kept[..end(kept)].last().is_some_and(|p| p.id == point.id)
            && let Some(old) = old
        {
            self.bend_line(point, old.bend_at(point.tick, before));
        }
    }

    fn put_points(&mut self, of: Automated, points: &[Point]) -> Result<(), EditError> {
        for point in points {
            check_tick(point.tick)?;
            check_bend(of.motion(), point.bend)?;
            let value = self.limit(of, finite(point.value)?);
            let Some(old) = crate::project::mixing::point(point.id, of, &self.document) else {
                continue;
            };
            if point.tick != old.tick {
                self.put(point.id, Field::START, point.tick);
            }
            if point.value != old.value && value != old.value {
                self.put(point.id, Field::AMOUNT, value);
            }
            self.bend_line(&old, point.bend);
        }
        Ok(())
    }

    pub(super) fn drop_points(&mut self, of: Automated, goes: impl Fn(&Point) -> bool) {
        for point in self.project.points(of).iter().filter(|point| goes(point)) {
            self.put(point.id, Field::DELETED, true);
        }
    }

    /// Copies a curve, for a copy of what it moves.
    pub(super) fn copy_points(&mut self, from: Automated, to: Automated) -> Result<(), EditError> {
        for point in self.project.points(from).iter() {
            self.put_line(to, point.tick, point.value, point.bend)?;
        }
        Ok(())
    }
}

fn straight(points: &[(Ticks, f64)]) -> Vec<(Ticks, f64, Bend)> {
    let points = points.iter();
    points
        .map(|&(t, value)| (t, value, Bend::STRAIGHT))
        .collect()
}

fn differs(a: f64, b: f64) -> bool {
    (a - b).abs() > SAME
}

pub(super) fn check_bend(motion: Motion, bend: Bend) -> Result<(), EditError> {
    match motion == Motion::Step && !bend.is_straight() {
        true => Err(EditError::WrongKind(
            "this curve switches at its points and has no lines. Leave out the bend",
        )),
        false => Ok(()),
    }
}

fn check_tick(tick: Ticks) -> Result<(), EditError> {
    match (0..=MAX_TIME).contains(&tick) {
        true => Ok(()),
        false => Err(EditError::OutOfRange(
            "a point must lie between the start of the project and its longest time",
        )),
    }
}

/// The points that go when only the places `kept` of a row of straight lines stay. Of equal
/// points the first stays, but at the end of the row the one that begins a bent line.
pub(super) fn left_out(row: &[Point], mut kept: Vec<(Ticks, f64)>) -> Vec<PointId> {
    let place = |point: &Point| (point.tick, point.value);
    let is_kept = |end: &Point| !end.bend.is_straight() && kept.last() == Some(&place(end));
    let mut points = row;
    if let Some((_, others)) = row.split_last().filter(|(end, _)| is_kept(end)) {
        points = others;
        kept.pop();
    }
    let mut kept = kept.into_iter().peekable();
    let gone = points
        .iter()
        .filter(|point| kept.next_if(|next| *next == place(point)).is_none());
    gone.map(|point| point.id).collect()
}

pub(super) fn passed_points(list: &[Point], moved: &[Point]) -> BTreeSet<PointId> {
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
