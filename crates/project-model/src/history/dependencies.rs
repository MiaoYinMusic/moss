//! What later music depends on even when none of its own fields change.

use super::*;
use crate::change::Write;
use crate::{Note, SongSection, Ticks};

/// A section, or nothing behind the last one, and how far behind its start.
type Home = (Option<crate::SongSectionId>, Ticks);

/// What has come back, and where it stood.
#[derive(Clone, Copy)]
struct Thing {
    object: ObjectId,
    field: Field,
    tick: Ticks,
}

/// The step after which something goes with its section. Whoever has put it there with that step
/// can have seen another song.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Since {
    Left(usize),
    Put(usize),
}

impl Since {
    fn place(self) -> usize {
        match self {
            Self::Left(place) | Self::Put(place) => place,
        }
    }
}

fn place(sections: &[SongSection], tick: Ticks) -> Home {
    let i = sections.partition_point(|s| s.start + s.length <= tick);
    match sections.get(i) {
        Some(s) => (Some(s.id), tick - s.start),
        None => (
            None,
            tick - sections.last().map_or(0, |s| s.start + s.length),
        ),
    }
}

fn arrange(document: &Document, ids: &BTreeSet<ObjectId>) -> Vec<SongSection> {
    let mut project = Project::default();
    project.refresh_arrangement(document, ids.clone());
    project.song_sections().to_vec()
}

/// After only the borders have moved, or one has come: the same time, perhaps in another
/// section.
fn rehome(homes: &mut [(Thing, Home)], old: &[SongSection], new: &[SongSection]) {
    for (_, home) in homes {
        let start = match home.0 {
            None => Some(old.last().map_or(0, |s| s.start + s.length)),
            Some(id) => old.iter().find(|s| s.id == id).map(|s| s.start),
        };
        if let Some(start) = start {
            *home = place(new, start + home.1);
        }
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
        let (mut seen, mut open) = (HashSet::from([step]), vec![step]);
        while let Some(step) = open.pop().and_then(|id| self.history.step(id)) {
            // To take a step back moves what the step has moved.
            let back = self.history.edits_of(&step.change);
            if !back.is_empty() {
                let back = back.iter().filter(|id| **id < step.change.id);
                open.extend(back.filter(|id| seen.insert(**id)));
                continue;
            }
            // Another edit on the same receipt may have nothing to do with sections.
            let change = &step.change;
            if !change.writes.iter().any(|w| self.is_section(w.object)) {
                continue;
            }
            let born = step.born();
            let writes = step.change.writes.iter();
            let writes = writes.filter(|w| self.is_section(w.object) && !born.contains(&w.object));
            let writes: Vec<_> = writes.collect();
            let has = |field| writes.iter().any(|w| w.field == field);
            if has(Field::ORDER) {
                return true;
            }
            // It moves what those steps have moved whose sections it brings back or removes.
            if let ChangeKind::GoBack(to) = step.change.kind {
                let place = |id| self.history.place(id).map_or(0, |place| place + 1);
                let end = place(step.change.id).saturating_sub(1);
                let between = self.history.steps.get(place(to)..end).unwrap_or_default();
                let sections: HashSet<_> = writes.iter().map(|w| w.object).collect();
                let between = between.iter().filter(|step| {
                    let mut writes = step.change.writes.iter();
                    writes.any(|w| sections.contains(&w.object))
                });
                let between = between.map(|step| step.change.id);
                open.extend(between.filter(|id| seen.insert(*id)));
                continue;
            }
            // A copy pushes away what comes after it, and brings its music.
            let is_pushed = |s: &SongSection| {
                let now = new.iter().find(|now| now.id == s.id);
                now.is_some_and(|now| now.start != s.start)
            };
            // Music written by another action did not come with the section.
            let is_music = |w: &Write| !self.is_section(w.object);
            let actions = change.actions();
            let is_copy = if actions.is_empty() {
                change.writes.iter().any(is_music)
            } else {
                actions.iter().any(|action| {
                    action.writes(change).any(|w| self.is_section(w.object))
                        && action.writes(change).any(is_music)
                })
            };
            let has_border = has(Field::LEFT) || has(Field::RIGHT);
            let is_deleted = has(Field::DELETED);
            // Also if the two halves of a split become one again.
            if is_deleted && !has_border
                || (is_deleted || !has_border) && (is_copy || old.iter().any(is_pushed))
            {
                return true;
            }
        }
        false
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
    /// The arrangement could not carry along what this step had deleted. Puts it where it
    /// would be if it had stayed: at the same place in its section, wherever that is now.
    /// `gone` are all steps that are taken back together with this one.
    pub(super) fn restore_places(
        &mut self,
        id: ChangeId,
        gone: &[ChangeId],
        back: Vec<(ObjectId, Field)>,
        notices: &mut LeftOut,
    ) {
        let Some(at) = self.history.place(id) else {
            return;
        };
        let steps = &self.history.steps;
        let moves = |w: &Write| {
            matches!(w.field, Field::ORDER | Field::DELETED) && self.is_section(w.object)
        };
        let later = || steps[at + 1..].iter().map(|step| &step.change);
        if back.is_empty() || !later().any(|c| c.writes.iter().any(moves)) {
            return;
        }
        let back = back.into_iter().map(|(object, field)| (object, field, at));
        let mut things = self.things_at(back.collect());
        things.sort_unstable_by_key(|(since, thing)| (*since, thing.object, thing.field));
        let groups = things.chunk_by(|a, b| a.0 == b.0).map(|things| {
            let mut gone = gone.iter().copied().collect();
            self.leave_out_cancelled(at.max(things[0].0.place()), &mut gone);
            (things.to_vec(), gone)
        });
        let mut groups: Vec<_> = groups.collect();
        groups.retain(|(_, gone)| {
            later().any(|c| c.writes.iter().any(moves) && !self.history.is_gone(c, gone))
        });
        for (things, gone) in groups {
            self.follow_sections(things, &gone, notices);
        }
    }

    /// Adds the steps after this one that have moved nothing together with their undo, and
    /// each undo with its redo. That is only so if nothing else has moved sections in between,
    /// because it was built on them, and if the undo has not taken back an older step, too. What
    /// an undo has left of a step was changed by another one, which is in between.
    fn leave_out_cancelled(&self, after: usize, gone: &mut HashSet<ChangeId>) {
        let history = &self.history;
        let later = history.steps.iter().enumerate().skip(after + 1);
        let later = later.map(|(place, step)| (place, &step.change));
        let has_sections = |c: &Change| c.writes.iter().any(|w| self.is_section(w.object));
        let later: Vec<_> = later.filter(|(_, change)| has_sections(change)).collect();
        let redone = later.iter().filter_map(|(_, change)| match change.kind {
            ChangeKind::Redo(undo) => Some((change.id, undo)),
            _ => None,
        });
        let redone: HashMap<_, _> = redone.collect();
        let undos: HashSet<_> = redone.values().copied().collect();
        for (place, change) in &later {
            let ids = match redone.get(&change.id) {
                Some(undo) => std::slice::from_ref(undo),
                None if undos.contains(&change.id) => continue,
                None => history.undone_by(change.id),
            };
            if ids.is_empty() {
                continue;
            }
            // An undo can come here before its step.
            let places = || (ids.iter().map(|id| history.place(*id))).chain([Some(*place)]);
            let (Some(Some(first)), Some(Some(last))) = (places().min(), places().max()) else {
                continue;
            };
            let mut between = later.iter().filter(|(at, _)| (first..=last).contains(at));
            if first > after
                && between.all(|(_, other)| {
                    other.id == change.id || ids.contains(&other.id) || history.is_gone(other, gone)
                })
            {
                gone.extend(ids);
                gone.insert(change.id);
            }
        }
    }

    /// What an undo writes is the value of an older step. If that one is `gone` as well, it
    /// is what had been there before.
    fn value_without(&self, write: &Write, gone: &HashSet<ChangeId>) -> Value {
        let history = &self.history;
        let is_same = |w: &&Write| (w.object, w.field) == (write.object, write.field);
        let mut from = write;
        while let Some(origin) = from.origin.and_then(|id| history.step(id))
            && history.is_gone(&origin.change, gone)
        {
            let older = history.steps.iter().map(|step| &step.change);
            let older = older.filter(|c| c.id < origin.change.id && !history.is_gone(c, gone));
            let older = older.filter_map(|c| Some((c.id, c.writes.iter().find(is_same)?)));
            let Some((_, older)) = older.max_by_key(|(id, _)| *id) else {
                return Value::Unset;
            };
            from = older;
        }
        from.value.clone()
    }

    /// Moves what had come back before along when a step with sections is undone or redone,
    /// because nothing of it is written there.
    pub(super) fn follow_restored(&mut self, id: ChangeId, gone: &[ChangeId], old: &[SongSection]) {
        let new = self.project.song_sections();
        let Some(at) = self.history.place(id) else {
            return;
        };
        if old == new || !self.moves_with_sections(id, old, new) {
            return;
        }
        let is_undo = |id: &&ChangeId| !self.history.undone_by(**id).is_empty();
        let undone = gone
            .iter()
            .find(is_undo)
            .and_then(|id| self.history.place(*id));
        let mut back = Vec::new();
        // What each step has deleted: one can have a whole curve.
        let mut deletions = HashMap::<usize, HashSet<ObjectId>>::new();
        for (object, record) in self.document.objects() {
            if record.is_deleted() {
                continue;
            }
            // A region comes back by itself or with its track.
            let track = match record.raw(Field::PLACEMENT) {
                Value::Placement(place) => Some(place.track.0),
                _ => None,
            };
            let deleted = [Some(object), track].into_iter().flatten();
            let deleted = deleted.filter_map(|of| {
                let entry = self.document.entry(of, Field::DELETED)?;
                Some((of, entry))
            });
            let Some((deleted, entry)) = deleted.max_by_key(|(_, entry)| entry.stamp) else {
                continue;
            };
            let Some((_, field)) = self.place_of(object, Field::DELETED) else {
                continue;
            };
            let placed = self.document.entry(object, field);
            // Coming back, it has gone along with sections that whoever put it there did not know
            // to be moved. The step has not written that, so it is not taken back with it. The same
            // if it has gone along with an undo and its redo since.
            let has_followed = placed.is_some_and(|e| {
                let put = self.history.place(e.origin);
                let put = put.filter(|put| e.stamp >= entry.stamp && !self.is_known(at, *put));
                put.is_some_and(|put| {
                    let change = &self.history.steps[put].change;
                    let is_it = |w: &&Write| (w.object, w.field) == (object, field);
                    let written = change.writes.iter().find(is_it);
                    // If only the last action of an agent's step is undone, it is where an earlier
                    // one had put it, and has not followed anything.
                    let is_of_action = || {
                        let actions = change.actions();
                        let mut writes = actions.iter().flat_map(|action| action.writes(change));
                        writes.any(|w| is_it(&w) && w.value == e.value)
                    };
                    written.is_some_and(|w| w.value != e.value) && !is_of_action()
                })
            });
            let is_later = placed.is_some_and(|e| e.origin >= id) && !has_followed;
            if is_later || placed.is_some_and(|e| !self.history.contains(e.stamp)) {
                continue;
            }
            let Some(came_back) = self.history.place(entry.stamp) else {
                continue;
            };
            // What was there when it was undone moves back with the redo itself, and what was
            // there when the step was made with its undo.
            if undone.map_or_else(|| self.is_known(came_back, at), |undone| came_back < undone) {
                continue;
            }
            let edits = self.history.undone_by(entry.stamp).iter();
            let mut places = edits.filter_map(|id| self.history.place(*id));
            let place = places.find(|place| {
                let deletes = deletions.entry(*place).or_insert_with(|| {
                    let writes = &self.history.steps[*place].change.writes;
                    let deletes = writes.iter().filter(|w| w.deletes());
                    deletes.map(|w| w.object).collect()
                });
                (*place < at || has_followed) && deletes.contains(&deleted)
            });
            back.extend(place.map(|place| (object, field, place)));
        }
        let mut gone: HashSet<_> = gone.iter().copied().collect();
        let deleted = back
            .iter()
            .map(|(.., at)| self.history.steps[*at].change.id);
        gone.extend(deleted);
        let things = self.things_at(back);
        self.follow_sections(things, &gone, &mut Vec::new());
    }

    /// Whether the author of the step at `place` knew the one at `at`.
    fn is_known(&self, at: usize, place: usize) -> bool {
        let steps = &self.history.steps;
        let change = &steps[place].change;
        // The steps are here in the order in which they came.
        let is_from_here = self.is_by_me(&steps[place]);
        at < place && is_from_here || change.is_made_after(place, at, &steps[at])
    }

    /// Which of these regions were on a track that was gone in the song in which the step was
    /// made, or `after` it.
    pub(super) fn hidden_at(&self, clips: &[ClipId], id: ChangeId, after: bool) -> HashSet<ClipId> {
        let Some(place) = self.history.place(id).filter(|_| !clips.is_empty()) else {
            return HashSet::new();
        };
        let clips: HashSet<_> = clips.iter().copied().collect();
        let mut before = HashMap::<_, (ChangeId, &Value)>::new();
        let steps = self.history.steps.iter().enumerate();
        for (_, step) in steps.filter(|(at, _)| self.is_known(*at, place) || after && *at == place)
        {
            let id = step.change.id;
            for w in &step.change.writes {
                let is_place = w.field == Field::PLACEMENT && clips.contains(&ClipId(w.object));
                if is_place || w.field == Field::DELETED {
                    let last = before.entry((w.object, w.field));
                    let last = last.or_insert((id, &w.value));
                    if last.0 <= id {
                        *last = (id, &w.value);
                    }
                }
            }
        }
        let before = |object, field| before.get(&(object, field)).map(|(_, value)| *value);
        let is_hidden = |clip: &ClipId| match before(clip.0, Field::PLACEMENT) {
            Some(Value::Placement(placement)) => {
                before(placement.track.0, Field::DELETED) == Some(&Value::Flag(true))
            }
            _ => false,
        };
        clips.iter().copied().filter(is_hidden).collect()
    }

    /// Where these stand that were deleted in the steps at the given places, and the step from
    /// which on each has not followed its section. Whoever did not know that it was gone can
    /// have moved it with the section later, or back to where it had been before.
    fn things_at(&self, deleted: Vec<(ObjectId, Field, usize)>) -> Vec<(Since, Thing)> {
        struct Was {
            deleted: usize,
            stamp: ChangeId,
            /// The place, and the step it comes from: two can have put it at the same one.
            tick: (Option<Ticks>, ChangeId),
            /// The step that has moved it away from where it is now, before it was deleted.
            until: Option<usize>,
            /// The one that has put it there afterwards.
            since: Option<usize>,
        }
        let tick_of = |value: &Value, object| match (value, self.birth(object)) {
            (Value::Placement(place), _) => Some(place.at),
            (Value::Integer(tick), _) => Some(*tick),
            (
                _,
                Some(
                    Birth::Marker { tick, .. }
                    | Birth::Point { tick, .. }
                    | Birth::Chord { start: tick, .. },
                ),
            ) => Some(*tick),
            _ => None,
        };
        let is_place = |field| matches!(field, Field::PLACEMENT | Field::START);
        let mut was: HashMap<_, _> = (deleted.iter())
            .filter(|(object, ..)| object.as_signature().is_none())
            .map(|&(object, _, deleted)| {
                let was = Was {
                    deleted,
                    stamp: ChangeId::NOBODY,
                    tick: (tick_of(&Value::Unset, object), ChangeId::NOBODY),
                    until: None,
                    since: None,
                };
                (object, was)
            })
            .collect();
        let now = |object, field| {
            let origin = self.document.entry(object, field).map(|entry| entry.origin);
            let tick = tick_of(self.document.value(object, field), object);
            (tick, origin.unwrap_or(ChangeId::NOBODY))
        };
        let steps = &self.history.steps;
        for (place, step) in steps.iter().enumerate() {
            for w in step.change.writes.iter().filter(|w| is_place(w.field)) {
                let Some(was) = was.get_mut(&w.object) else {
                    continue;
                };
                let origin = w.origin.unwrap_or(step.change.id);
                let (tick, now) = (
                    (tick_of(&w.value, w.object), origin),
                    now(w.object, w.field),
                );
                if place > was.deleted {
                    if tick == now {
                        was.since.get_or_insert(place);
                    }
                } else if place < was.deleted && was.stamp < step.change.id {
                    if was.tick == now && tick != now {
                        was.until = Some(place);
                    }
                    (was.stamp, was.tick) = (step.change.id, tick);
                }
            }
        }

        let things = deleted.into_iter().filter_map(|(object, field, deleted)| {
            let (tick, field) = self.place_of(object, field)?;
            let thing = Thing {
                object,
                field,
                tick,
            };
            let was = was
                .get(&object)
                .filter(|was| was.tick != now(object, field));
            let since = match was.map(|was| (was.until, was.since)) {
                Some((_, Some(since))) => Since::Put(since),
                Some((Some(until), None)) => Since::Left(until.saturating_sub(1)),
                _ => Since::Left(deleted),
            };
            Some((since, thing))
        });
        things.collect()
    }

    /// Goes through all that has happened to the sections since each of these was deleted.
    /// The steps that are `gone` have never been, nor their undo and redo, so a section that
    /// was deleted together with its music takes it along, too.
    fn follow_sections(
        &mut self,
        mut things: Vec<(Since, Thing)>,
        gone: &HashSet<ChangeId>,
        notices: &mut LeftOut,
    ) {
        things.sort_unstable_by_key(|(since, thing)| (*since, thing.object, thing.field));
        let put = things.partition_point(|(since, _)| matches!(since, Since::Left(_)));
        let (left, put) = things.split_at(put);
        for things in [left].into_iter().chain(put.chunk_by(|a, b| a.0 == b.0)) {
            if !things.is_empty() {
                self.follow_sections_from(things, gone, notices);
            }
        }
        self.settle();
    }

    /// The same for some that were left, or that one step has put where they are.
    fn follow_sections_from(
        &mut self,
        things: &[(Since, Thing)],
        gone: &HashSet<ChangeId>,
        notices: &mut LeftOut,
    ) {
        let put = match things[0].0 {
            Since::Left(_) => None,
            Since::Put(place) => Some(place),
        };
        let mut things = things.iter().peekable();
        let mut homes: Vec<(Thing, Home)> = Vec::new();
        let (mut document, mut ids) = (Document::default(), BTreeSet::new());
        let mut sections = Vec::new();
        let steps = self.history.steps.iter().enumerate();
        let steps = steps.filter(|(_, step)| {
            let mut writes = step.change.writes.iter();
            writes.any(|w| self.is_section(w.object))
        });
        let is_seen = |at| put.is_some_and(|put| at == put || self.is_known(at, put));
        let (seen, steps): (Vec<_>, Vec<_>) = steps.partition(|(at, _)| is_seen(*at));
        type Gone = HashSet<ChangeId>;
        let write =
            |document: &mut Document, ids: &mut BTreeSet<_>, change: &Change, gone: &Gone| {
                let writes = change.writes.iter().filter(|w| self.is_section(w.object));
                for w in writes.filter(|_| !self.history.is_gone(change, gone)) {
                    let mut entry = w.entry(change.id);
                    entry.value = self.value_without(w, gone);
                    document.write(w.object, w.field, entry);
                    ids.insert(w.object);
                }
            };
        if put.is_some() {
            let seen: Vec<_> = seen.iter().map(|(_, step)| &step.change).collect();
            let before = self.sections_of(seen.iter().copied());
            homes.extend(
                things
                    .by_ref()
                    .map(|(_, it)| (*it, place(&before, it.tick))),
            );
            // What is undone now was still there for whoever has put them there, and they go
            // along with it. If it was undone then, too, that song is right as it was.
            let none = Gone::new();
            let gone = if self.is_any_in_force(&seen, gone) {
                gone
            } else {
                &none
            };
            for change in seen {
                write(&mut document, &mut ids, change, gone);
            }
            sections = arrange(&document, &ids);
        }
        for (at, step) in steps {
            let change = &step.change;
            while let Some((_, it)) = things.next_if(|(since, _)| since.place() < at) {
                homes.push((*it, place(&sections, it.tick)));
            }
            if self.history.is_gone(change, gone) {
                continue;
            }
            write(&mut document, &mut ids, change, gone);
            let new = arrange(&document, &ids);
            // To drag or split a border does not move the music.
            if !self.moves_with_sections(change.id, &sections, &new) {
                rehome(&mut homes, &sections, &new);
            }
            sections = new;
        }
        homes.extend(things.map(|(_, it)| (*it, place(&sections, it.tick))));
        // Part of what is gone can have been left, and what its maker has taken back goes
        // with the step that had brought it back. That moves nothing if it was at the end.
        let now = self.project.song_sections().to_vec();
        let is_same = sections.iter().map(|s| s.id).eq(now.iter().map(|s| s.id));
        let is_pushed = |s: &SongSection| now.iter().any(|n| n.id == s.id && n.start != s.start);
        if is_same || !sections.iter().any(is_pushed) {
            rehome(&mut homes, &sections, &now);
        }
        for (thing, home) in homes {
            self.put_into_section(thing, home, &now, notices);
        }
    }

    /// Whether a step that is `gone` had an effect in the song that these have made.
    fn is_any_in_force(&self, song: &[&Change], gone: &HashSet<ChangeId>) -> bool {
        let mut there = HashSet::new();
        for change in song {
            let edits = self.history.edits_of(change);
            match change.kind {
                ChangeKind::Undo(_) => there.retain(|id| !edits.contains(id)),
                ChangeKind::Redo(_) => there.extend(edits),
                _ => _ = there.insert(change.id),
            }
        }
        !there.is_disjoint(gone)
    }

    /// Where something stands that moves with the sections, and the field that says so.
    fn place_of(&self, object: ObjectId, field: Field) -> Option<(Ticks, Field)> {
        if let Some(tick) = object.as_signature() {
            return Some((tick, field));
        }
        let record = self.document.record(object).filter(|r| !r.is_deleted())?;
        Some(match record.birth()? {
            Birth::Clip => (self.project.clip(ClipId(object))?.start, Field::PLACEMENT),
            Birth::Marker { tick, .. }
            | Birth::Point { tick, .. }
            | Birth::Chord { start: tick, .. } => {
                (record.integer(Field::START).unwrap_or(*tick), Field::START)
            }
            _ => return None,
        })
    }

    /// Moves something to its place in a section, or says why it stays where it was.
    fn put_into_section(
        &mut self,
        Thing { object, field, .. }: Thing,
        (home, offset): Home,
        sections: &[SongSection],
        notices: &mut LeftOut,
    ) {
        let place = self
            .place_of(object, field)
            .zip(self.document.record(object));
        let Some(((tick, _), record)) = place else {
            return;
        };
        let start = match home {
            None => Some(sections.last().map_or(0, |s| s.start + s.length)),
            Some(home) => sections.iter().find(|s| s.id == home).map(|s| s.start),
        };
        let target = start.map(|start| start + offset);
        let why = match (target, home) {
            (Some(target), _) if target == tick => return,
            // Its time is what it is known by, and another one can be there.
            (Some(_), _) if object.as_signature().is_some() => "the sections have moved".to_owned(),
            (None, Some(home)) => {
                let who = self.document.entry(home.0, Field::DELETED);
                let who = who.and_then(|entry| self.history.step(entry.origin));
                let who = who.map(|step| self.author_name(&step.change.author));
                format!(
                    "{} removed its section",
                    who.unwrap_or("somebody".to_owned())
                )
            }
            _ => String::new(),
        };
        if !why.is_empty() {
            let why = format!("Restored at its old position because {why}.");
            notices.push((self.things([(object, field)]), why));
            return;
        }
        let Some(target) = target else { return };
        let origin = record.entry(field).map_or(record.created(), |e| e.origin);
        let delta = target - tick;
        let value = match record.raw(field) {
            Value::Placement(p) => Value::Placement(crate::Placement {
                at: p.at + delta,
                ..*p
            }),
            _ => Value::Integer(target),
        };
        let looped = record
            .entry(Field::LOOP)
            .and_then(|entry| match entry.value {
                Value::Loop(crate::Loop::Until(end)) => Some((end + delta, entry.origin)),
                _ => None,
            });
        if let Some((end, origin)) = looped {
            let until = Value::Loop(crate::Loop::Until(end));
            self.put_from(object, Field::LOOP, until, Some(origin));
        }
        self.put_from(object, field, value, Some(origin));
    }

    /// Whether the step itself has edited the music that `copied` has made. Then it is the
    /// same edit, made again there, and goes with the first one.
    fn is_made_again(&self, step: &Step, ids: &[ChangeId], copied: ChangeId) -> bool {
        let births = self.history.step(copied).into_iter();
        let births = births.flat_map(|step| step.born());
        let copies: HashSet<_> = births
            .filter(|o| matches!(self.birth(*o), Some(Birth::Midi { .. })))
            .collect();
        let again = ids.iter().filter(|id| **id > copied);
        let again = again.filter_map(|id| self.history.step(*id));
        let again = again.filter(|it| it.change.author == step.change.author);
        let mut written = again.flat_map(|step| &step.change.writes);
        written.any(|w| self.music_of(w.object).is_some_and(|m| copies.contains(&m)))
    }

    /// A successful table write need not reach the music. Looks at the regions that played
    /// the edited notes. If some still do, names those that have got their own notes since.
    /// Fails if nothing would be heard.
    pub(super) fn check_result(
        &self,
        id: ChangeId,
        ids: &[ChangeId],
        keep: &Mask,
        by: UndoBy,
        notices: &mut LeftOut,
    ) -> Result<(), EditError> {
        let Some(step) = self.history.step(id) else {
            return Ok(());
        };
        let mut clips = BTreeMap::new();
        let mut sources = HashSet::new();
        for w in &step.change.writes {
            if keep.contains(&(w.object, w.field)) {
                continue;
            }
            match self.birth(w.object) {
                Some(Birth::Clip) => {
                    clips.insert(w.object, false);
                }
                Some(Birth::Note { source, .. } | Birth::Control { source, .. }) => {
                    sources.insert(source.0);
                }
                _ => {}
            }
        }
        if !sources.is_empty() {
            let playing = self.project.clips().map(|clip| clip.source.0);
            let playing: HashSet<_> = playing.filter(|source| sources.contains(source)).collect();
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
                    clips.entry(object).or_insert(playing.contains(source));
                }
            }
        }
        for (object, is_heard_elsewhere) in clips {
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
            if is_heard_elsewhere && gone.or(hidden).is_some() {
                continue;
            }
            if let Some(e) = gone.or(hidden).or(changed).or(stretched) {
                if self.is_made_again(step, ids, e.origin) {
                    continue;
                }
                if is_heard_elsewhere && changed.is_some() {
                    let what = format!("has given {} its own notes", self.describe(object));
                    if let EditError::UndoBlocked { who, what, .. } =
                        self.blocked(Some(e.origin), what)
                    {
                        let region = self.things([(object, Field::SOURCE)]);
                        notices.push((region, format!("{who} {what}")));
                    }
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
