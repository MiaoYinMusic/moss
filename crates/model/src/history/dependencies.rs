//! What later music depends on even when none of its own fields change.

use super::*;
use crate::{Note, SongSection, Ticks};

fn place(sections: &[SongSection], tick: Ticks) -> (Option<crate::SongSectionId>, Ticks) {
    let i = sections.partition_point(|s| s.start + s.length <= tick);
    match sections.get(i) {
        Some(s) => (Some(s.id), tick - s.start),
        None => (
            None,
            tick - sections.last().map_or(0, |s| s.start + s.length),
        ),
    }
}

fn plays(zone: &crate::Zone, n: &Note) -> bool {
    (zone.keys.0..=zone.keys.1).contains(&n.key)
        && (zone.velocities.0..=zone.velocities.1).contains(&n.velocity)
}

impl Editor {
    /// Whether undoing this step moves music with the sections. One that was added at the
    /// end, split or resized is only another frame around the same music.
    fn moves_with_sections(
        &self,
        step: ChangeId,
        old: &[SongSection],
        new: &[SongSection],
    ) -> bool {
        let Some(step) = self.history.step(step) else {
            return false;
        };
        let born = step.born();
        let writes = step
            .change
            .writes
            .iter()
            .filter(|w| self.is_section(w.object) && !born.contains(&w.object));
        let fields: HashSet<_> = writes.map(|w| w.field).collect();
        if fields.contains(&Field::ORDER) || fields.contains(&Field::DELETED) {
            return true;
        }
        // A copy pushes away what comes after it.
        let is_pushed = |s: &SongSection| {
            let now = new.iter().find(|now| now.id == s.id);
            now.is_some_and(|now| now.start != s.start)
        };
        !fields.contains(&Field::LEFT)
            && !fields.contains(&Field::RIGHT)
            && old.iter().any(is_pushed)
    }

    /// Later music has to stay in its part of the arrangement, and needs the instrument
    /// and the sample zones that it was written for.
    pub(super) fn check_destinations(
        &self,
        before: &Project,
        later: &LaterWrites,
        step: ChangeId,
    ) -> Result<(), EditError> {
        let after = &self.project;
        let (old, new) = (before.song_sections(), after.song_sections());
        let is_elsewhere = |tick| place(old, tick) != place(new, tick);
        let moves = old != new && self.moves_with_sections(step, old, new);
        let conflict = |who, object| {
            let field = match later.keys.contains(&object) {
                true => Field::KEY_SIGNATURE,
                false => Field::SIGNATURE,
            };
            let what = self.describe_field(object, field);
            self.blocked(
                Some(who),
                format!("has placed {what} in that part of the arrangement"),
            )
        };

        if old != new {
            for (&object, &who) in &later.objects {
                let tick = match self.birth(object) {
                    Some(Birth::SongSection { .. }) => {
                        old.iter().find(|s| s.id.0 == object).map(|s| s.start)
                    }
                    _ if !moves => None,
                    Some(Birth::Marker { tick, .. } | Birth::Point { tick, .. }) => {
                        let record = self.document.record(object).filter(|r| !r.is_deleted());
                        record.map(|r| r.integer(Field::START).unwrap_or(*tick))
                    }
                    _ => object.as_signature(),
                };
                if tick.is_some_and(is_elsewhere) {
                    return Err(conflict(who, object));
                }
            }
        }
        // A border in the middle of something long can also go to another place.
        let is_torn = |from, to| {
            let mut borders = old.iter().chain(new).map(|s| s.start);
            is_elsewhere(from)
                || borders.any(|border| border > from && border < to && is_elsewhere(border))
        };
        for chord in before.chords().iter().filter(|_| moves) {
            if let Some(&who) = later.objects.get(&chord.id.0)
                && is_torn(chord.start, chord.end())
            {
                return Err(conflict(who, chord.id.0));
            }
        }
        for clip in before.clips() {
            let placed = later.objects.get(&clip.id.0).copied();
            if let Some(who) = placed
                && moves
                && is_torn(clip.start, clip.repeats_until)
            {
                return Err(conflict(who, clip.id.0));
            }
            // A region can be played by the instrument of another track.
            let instrument = |p: &Project| p.instrument(clip.sound_from).map(|slot| slot.id);
            let Some(played_by) = instrument(before).filter(|_| clip.kind == TrackKind::Instrument)
            else {
                continue;
            };
            let lost = instrument(after) != Some(played_by);
            let zones: Vec<_> = (before.zones(played_by))
                .filter(|(id, zone)| after.zone(*id).is_none_or(|(_, z)| z != *zone))
                .collect();
            if !lost && zones.is_empty() {
                continue;
            }
            let silences = |note: &Note| {
                lost || zones.iter().any(|(id, zone)| {
                    plays(zone, note) && after.zone(*id).is_none_or(|(_, z)| !plays(z, note))
                })
            };
            // All notes of a new region are new there.
            let placed = placed.filter(|_| later.placed.contains(&clip.id));
            let notes = before.notes(clip.source);
            let who = (notes.iter().filter(|note| silences(note)))
                .find_map(|note| later.objects.get(&note.id.0).copied().or(placed));
            if let Some(who) = who {
                let target = if lost { "instrument" } else { "sample zone" };
                return Err(self.blocked(
                    Some(who),
                    format!(
                        "has written notes in {} for that {target}",
                        self.describe(clip.id.0)
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Regions that stay as long as they are after the undo of these changes, because
    /// later notes reach that far.
    pub fn kept_edges(&self, ids: &[ChangeId]) -> BTreeSet<ClipId> {
        let Some(&first) = ids.iter().min() else {
            return BTreeSet::new();
        };
        let is_later = |object: ObjectId| {
            let record = self.document.record(object);
            record.is_some_and(|r| r.entries().any(|(_, entry)| entry.origin > first))
        };
        let writes = ids
            .iter()
            .filter_map(|id| self.history.step(*id))
            .flat_map(|s| &s.change.writes);
        writes
            .filter(|w| w.field == Field::RIGHT)
            .filter_map(|w| self.project.clip(ClipId(w.object)))
            .filter(|c| c.kind == TrackKind::Instrument && c.is_open_ended && c.pinned.is_none())
            .filter(|c| {
                let record = self.document.record(c.source.0);
                let length = record.and_then(|r| r.integer(Field::LENGTH));
                let notes = self.project.notes(c.source);
                length.is_some_and(|length| {
                    notes
                        .iter()
                        .any(|note| note.end() > length && is_later(note.id.0))
                })
            })
            .map(|c| c.id)
            .collect()
    }
}

impl Editor {
    // The arrangement could not carry a deleted object along. Use its section and
    // offset as they were when it disappeared, including for a marker at a border.
    pub(super) fn restore_places(
        &mut self,
        id: ChangeId,
        deleted: Vec<ObjectId>,
        notices: &mut LeftOut,
    ) {
        let Some(step) = self.history.step(id) else {
            return;
        };
        if deleted.is_empty() || !matches!(step.change.kind, ChangeKind::Edit) {
            return;
        }
        let at = self.history.places[&id];
        let is_removal = |w: &Write| self.is_section(w.object) && w.deletes();
        let removals = step.change.writes.iter().filter(|w| is_removal(w));
        let removed: HashSet<_> = removals.map(|w| w.object).collect();
        for (start, deleted) in self.placed_since(at, deleted) {
            let (known, later) = self.history.steps.split_at(start);
            let is_moved = |w: &Write| {
                self.is_section(w.object) && matches!(w.field, Field::ORDER | Field::DELETED)
            };
            if !later.iter().flat_map(|s| &s.change.writes).any(is_moved) {
                continue;
            }
            let known = known.iter();
            let writes = known.flat_map(|s| s.change.writes.iter().map(|w| (s.change.id, w)));
            // Whoever moved what this step had removed did not know that its section was gone.
            let writes = writes.filter(|(_, w)| !(w.deletes() && removed.contains(&w.object)));
            let old = self.sections_of(writes);
            // A copy can itself have been taken back earlier in this very
            // undo. Moving a border alone does not move what it encloses.
            let new = self.project.song_sections();
            if !old.iter().map(|s| s.id).eq(new.iter().map(|s| s.id)) {
                self.follow_sections(&old, deleted, notices);
            }
        }
    }

    /// After how many steps these objects, which the one at `at` has deleted, were last
    /// where they are now. Somebody who did not know that they were gone can have moved them
    /// with their section later, or back.
    fn placed_since(&self, at: usize, objects: Vec<ObjectId>) -> BTreeMap<usize, Vec<ObjectId>> {
        struct Was<'a> {
            stamp: ChangeId,
            value: &'a Value,
            until: Option<usize>,
        }
        let is_place = |field| matches!(field, Field::PLACEMENT | Field::START);
        let entry = |object| {
            let record = self.document.record(object);
            let mut entries = record.into_iter().flat_map(Record::entries);
            entries.find(|(field, _)| is_place(*field)).map(|(_, e)| e)
        };
        let value = |object| entry(object).map_or(&Value::Unset, |entry| &entry.value);
        let unset = || Was {
            stamp: ChangeId::NOBODY,
            value: &Value::Unset,
            until: None,
        };
        let mut was: HashMap<_, _> = objects.iter().map(|id| (*id, unset())).collect();
        for (place, step) in self.history.steps[..at].iter().enumerate() {
            let writes = step.change.writes.iter().filter(|w| is_place(w.field));
            for write in writes {
                let Some(was) = was.get_mut(&write.object) else {
                    continue;
                };
                if was.stamp < step.change.id {
                    if was.value == value(write.object) {
                        was.until = Some(place);
                    }
                    (was.stamp, was.value) = (step.change.id, &write.value);
                }
            }
        }
        let mut since = BTreeMap::<_, Vec<_>>::new();
        for object in objects {
            let was = &was[&object];
            let start = match was.until {
                _ if was.value == value(object) => at,
                Some(place) => place,
                None => {
                    let place = entry(object).and_then(|e| self.history.place(e.origin));
                    place.map_or(at, |place| at.max(place + 1))
                }
            };
            since.entry(start).or_default().push(object);
        }
        since
    }

    // A section move has no placement writes for anything deleted at the
    // time. When taking the move back, carry along any placements restored after the `last`
    // change that moved or moved back. What was there before is in what it wrote.
    pub(super) fn follow_restored(&mut self, id: ChangeId, last: ChangeId, old: &[SongSection]) {
        let new = self.project.song_sections();
        if old == new || !self.moves_with_sections(id, old, new) {
            return;
        }
        let mut restored = Vec::new();
        for (object, record) in self.document.objects() {
            let Some(deletion) = record.entry(Field::DELETED) else {
                continue;
            };
            if deletion.stamp <= last || record.is_deleted() {
                continue;
            }
            let Some(step) = self.history.step(deletion.stamp) else {
                continue;
            };
            if matches!(step.change.kind, ChangeKind::Undo(_))
                && step.change.writes.iter().any(|w| {
                    w.object == object
                        && matches!(w.field, Field::PLACEMENT | Field::START)
                        && record
                            .entry(w.field)
                            .is_some_and(|e| e.origin < last && self.history.contains(e.stamp))
                })
            {
                restored.push(object);
            }
        }
        self.follow_sections(old, restored, &mut Vec::new());
    }

    fn follow_sections(
        &mut self,
        old: &[SongSection],
        deleted: Vec<ObjectId>,
        notices: &mut LeftOut,
    ) {
        for object in deleted {
            let Some(record) = self.document.record(object).filter(|r| !r.is_deleted()) else {
                continue;
            };
            let (tick, field) = match record.birth() {
                Some(Birth::Clip) => {
                    let Some(c) = self.project.clip(ClipId(object)) else {
                        continue;
                    };
                    (c.start, Field::PLACEMENT)
                }
                Some(
                    Birth::Marker { tick, .. }
                    | Birth::Point { tick, .. }
                    | Birth::Chord { start: tick, .. },
                ) => (record.integer(Field::START).unwrap_or(*tick), Field::START),
                _ => continue,
            };
            let new = self.project.song_sections();
            let (home, offset) = place(old, tick);
            let target = match home {
                None if new.len() >= old.len() => tick,
                None => new.last().map_or(0, |s| s.start + s.length) + offset,
                Some(home) => {
                    let Some(s) = new.iter().find(|s| s.id == home) else {
                        let who = self
                            .document
                            .entry(home.0, Field::DELETED)
                            .map(|e| e.origin);
                        let why = self.blocked(who, "has removed its section".into());
                        if let EditError::UndoBlocked { who, what, .. } = why {
                            notices.push((
                                self.things([(object, field)]),
                                format!("Restored at its old position because {who} {what}"),
                            ));
                        }
                        continue;
                    };
                    s.start + offset
                }
            };
            if target == tick {
                continue;
            }
            let origin = record.entry(field).map_or(record.created(), |e| e.origin);
            let delta = target - tick;
            let value = match record.raw(field) {
                Value::Placement(p) => Value::Placement(crate::Placement {
                    at: p.at + delta,
                    ..*p
                }),
                _ => Value::Integer(target),
            };
            if let Some(entry) = record.entry(Field::LOOP)
                && let Value::Loop(crate::Loop::Until(end)) = entry.value
            {
                self.put_from(
                    object,
                    Field::LOOP,
                    Value::Loop(crate::Loop::Until(end + delta)),
                    Some(entry.origin),
                );
            }
            self.put_from(object, field, value, Some(origin));
        }
        self.settle();
    }

    /// Whether one of these changes has edited the music that `copied` has made. Then it is
    /// the same edit, made again there, and goes with the first one.
    fn is_made_again(&self, ids: &[ChangeId], copied: ChangeId) -> bool {
        let births = self.history.step(copied).into_iter();
        let births = births.flat_map(|step| step.born());
        let copies: HashSet<_> = births
            .filter(|o| matches!(self.birth(*o), Some(Birth::Midi { .. })))
            .collect();
        let later = ids.iter().filter(|id| **id > copied);
        let steps = later.filter_map(|id| self.history.step(*id));
        let mut written = steps.flat_map(|step| &step.change.writes);
        written.any(|w| self.music_of(w.object).is_some_and(|m| copies.contains(&m)))
    }

    // A successful table write need not reach the music. Check the placements that
    // played the edited source, even if the last one has since got its own copy.
    pub(super) fn check_result(
        &self,
        id: ChangeId,
        ids: &[ChangeId],
        keep: &Mask,
        by: UndoBy,
    ) -> Result<(), EditError> {
        let Some(step) = self.history.step(id) else {
            return Ok(());
        };
        let mut clips = BTreeSet::new();
        let mut sources = HashSet::new();
        for w in &step.change.writes {
            if keep.contains(&(w.object, w.field)) {
                continue;
            }
            match self.birth(w.object) {
                Some(Birth::Clip) => {
                    clips.insert(w.object);
                }
                Some(Birth::Note { source, .. } | Birth::Control { source, .. }) => {
                    sources.insert(source.0);
                }
                _ => {}
            }
        }
        if !sources.is_empty() {
            // Only the source in use at this step matters. Earlier aliases
            // that were already independent never played this edit.
            let mut at = HashMap::new();
            for s in &self.history.steps[..self.history.places[&id]] {
                for w in &s.change.writes {
                    if w.field == Field::SOURCE {
                        let old = at.entry(w.object).or_insert((s.change.id, &w.value));
                        if old.0 < s.change.id {
                            *old = (s.change.id, &w.value);
                        }
                    }
                }
            }
            for (object, (_, value)) in at {
                if let Value::Object(source) = value
                    && sources.contains(source)
                {
                    clips.insert(object);
                }
            }
        }
        for object in clips {
            let Some(record) = self.document.record(object) else {
                continue;
            };
            let later = |field| {
                record
                    .entry(field)
                    .filter(|e| self.later_work(e.origin, id, by))
            };
            let track = match record.raw(Field::PLACEMENT) {
                Value::Placement(p) => p.track.0,
                _ => continue,
            };
            let hidden = self
                .document
                .entry(track, Field::DELETED)
                .filter(|e| e.value == Value::Flag(true) && self.later_work(e.origin, id, by));
            let gone = later(Field::DELETED).filter(|e| {
                e.value == Value::Flag(true)
                    && !step
                        .change
                        .writes
                        .iter()
                        .any(|w| w.object == object && w.deletes())
            });
            let changed = later(Field::SOURCE).filter(|_| !sources.is_empty());
            let stretched = record
                .object(Field::SOURCE)
                .filter(|source| sources.contains(source))
                .and_then(|source| self.document.entry(source, Field::LENGTH))
                .filter(|e| {
                    self.later_work(e.origin, id, by)
                        && later(Field::RIGHT).is_some_and(|r| r.origin == e.origin)
                });
            if let Some(e) = gone.or(hidden).or(changed).or(stretched) {
                if self.is_made_again(ids, e.origin) {
                    continue;
                }
                return Err(self.blocked(
                    Some(e.origin),
                    format!("has changed where {} plays", self.describe(object)),
                ));
            }
        }
        Ok(())
    }
}
