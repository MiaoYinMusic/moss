//! Who did what, and undoing it.

use std::collections::{HashMap, HashSet};

use crate::editor::{EditError, Editor};
use crate::table::{Entry, Record};
use crate::value::Birth;
use crate::{
    Author, Automated, Change, ChangeId, ChangeKind, ClipId, CompId, Document, Field, ObjectId,
    PersonId, SendId, SlotId, SourceId, Take, TakeFolderId, TrackId, Value,
};

#[derive(Clone, Copy)]
enum UndoBy {
    Keyboard,
    History,
    Agent(u64),
}

#[derive(Default)]
pub(crate) struct History {
    /// In the order in which they arrived here.
    pub steps: Vec<Step>,
    places: HashMap<ChangeId, usize>,
    /// What I have done and not undone. This and `redo` follow from the steps, so
    /// they are still there when the project is opened again.
    undo: Vec<ChangeId>,
    /// What I have undone: the changes that undid it.
    redo: Vec<ChangeId>,
}

pub(crate) struct Step {
    pub change: Change,
    /// What each of its writes replaced, if it is one of mine.
    pub before: Vec<Option<Entry>>,
    pub number: Option<u64>,
}

/// Which of one's own changes undo looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoScope {
    /// All but the mixer and plug-in settings. What Cmd-Z does.
    Edits,
    Everything,
}

/// One line of the history window.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryEntry {
    pub id: ChangeId,
    /// Show changes of the same agent task as one line.
    pub author: Author,
    pub kind: ChangeKind,
    pub label: String,
    pub is_undone: bool,
    /// When it was made, in milliseconds since 1970.
    pub unix_ms: u64,
}

impl UndoScope {
    fn includes(self, kind: &ChangeKind) -> bool {
        self == Self::Everything || !matches!(kind, ChangeKind::Mixer | ChangeKind::Plugin)
    }
}

impl History {
    pub fn contains(&self, id: ChangeId) -> bool {
        self.places.contains_key(&id)
    }

    pub fn step(&self, id: ChangeId) -> Option<&Step> {
        self.places.get(&id).map(|place| &self.steps[*place])
    }

    pub fn arrived_since(&self, id: ChangeId, start: usize) -> Option<&Change> {
        let place = *self.places.get(&id)?;
        (place >= start).then(|| &self.steps[place].change)
    }

    pub fn set_number(&mut self, id: ChangeId, number: u64) {
        if let Some(place) = self.places.get(&id) {
            self.steps[*place].number = Some(number);
        }
    }

    pub fn push(&mut self, step: Step, me: PersonId) {
        let id = step.change.id;
        if step.change.author.person == me {
            let is_agent = step.change.author.agent.is_some();
            match &step.change.kind {
                ChangeKind::Undo(undone) => {
                    self.undo.retain(|other| !undone.contains(other));
                    if !is_agent {
                        self.redo.push(id);
                    }
                }
                ChangeKind::Redo(undo) => {
                    self.redo.retain(|other| other != undo);
                    let mut again = self.undone_by(*undo).to_vec();
                    // Cmd-Z does not take back what an agent has done.
                    again.retain(|id| {
                        let step = self.step(*id);
                        step.is_some_and(|step| step.change.author.agent.is_none())
                    });
                    again.sort_unstable();
                    self.undo.extend(again);
                }
                _ if is_agent => {}
                ChangeKind::Edit | ChangeKind::GoBack(_) => {
                    self.redo.clear();
                    self.undo.push(id);
                }
                ChangeKind::Mixer | ChangeKind::Plugin => {
                    // Turning a knob must not cost the redo of an edit.
                    let mut redo = std::mem::take(&mut self.redo);
                    redo.retain(|undo| self.is_in(UndoScope::Edits, *undo));
                    self.redo = redo;
                    self.undo.push(id);
                }
                ChangeKind::Save | ChangeKind::Automatic | ChangeKind::Other(..) => {}
            }
        }
        self.places.insert(id, self.steps.len());
        self.steps.push(step);
    }

    fn undone_by(&self, undo: ChangeId) -> &[ChangeId] {
        match self.step(undo).map(|step| &step.change.kind) {
            Some(ChangeKind::Undo(undone)) => undone,
            _ => &[],
        }
    }

    /// Two people can create the same pitch row or group membership without
    /// knowing of each other. What either of them wrote before this step stays
    /// when it is undone. The entry that the step replaced here is not enough:
    /// an earlier change can arrive later.
    fn earlier_births(&self, step: &Step) -> HashMap<ObjectId, Entry> {
        let shared = |value: &Value| {
            matches!(
                value,
                Value::Birth(Birth::PitchNote { .. } | Birth::Membership { .. })
            )
        };
        let objects: HashSet<_> = (step.change.writes.iter())
            .filter(|write| write.field == Field::BIRTH && shared(&write.value))
            .map(|write| write.object)
            .collect();
        let mut births: HashMap<ObjectId, Entry> = HashMap::new();
        if objects.is_empty() {
            return births;
        }
        let earlier = self.steps.iter().map(|other| &other.change);
        for change in earlier.filter(|change| change.id < step.change.id) {
            for write in &change.writes {
                if write.field != Field::BIRTH
                    || !objects.contains(&write.object)
                    || births
                        .get(&write.object)
                        .is_some_and(|birth| birth.stamp > change.id)
                {
                    continue;
                }
                let birth = Entry {
                    value: write.value.clone(),
                    stamp: change.id,
                    origin: write.origin.unwrap_or(change.id),
                };
                births.insert(write.object, birth);
            }
        }
        births
    }

    /// Whether `scope` includes a change, or what that change undid.
    fn is_in(&self, scope: UndoScope, id: ChangeId) -> bool {
        match self.step(id).map(|step| &step.change.kind) {
            Some(ChangeKind::Undo(ids)) => ids.iter().any(|id| self.is_in(scope, *id)),
            Some(kind) => scope.includes(kind),
            None => false,
        }
    }

    fn next_undo(&self, scope: UndoScope) -> Option<&Step> {
        let id = self.undo.iter().rfind(|id| self.is_in(scope, **id))?;
        self.step(*id)
    }

    /// The undo that redo would take back now, and what it undid, the newest
    /// first.
    fn next_redo(&self, scope: UndoScope) -> Option<(&Step, &[ChangeId])> {
        let id = self.redo.iter().rfind(|id| self.is_in(scope, **id))?;
        Some((self.step(*id)?, self.undone_by(*id)))
    }

    /// As everybody sees them: in the order of the server, then what it has not
    /// got yet.
    fn in_order(&self) -> Vec<&Step> {
        let mut steps: Vec<_> = self.steps.iter().collect();
        steps.sort_by_key(|step| step.number.unwrap_or(u64::MAX));
        steps
    }
}

impl Step {
    pub fn new(change: Change, before: Vec<Option<Entry>>) -> Self {
        Self {
            change,
            before,
            number: None,
        }
    }

    /// Objects that the change created.
    fn born(&self) -> HashSet<ObjectId> {
        let writes = self.change.writes.iter();
        // A pitch row has a shared identity. Undo its individual fields,
        // including a replacement after a split, never the shared identity.
        let births = writes.filter(|write| {
            write.field == Field::BIRTH
                && !matches!(write.value, Value::Birth(Birth::PitchNote { .. }))
        });
        births.map(|write| write.object).collect()
    }
}

/// A value to put back.
struct Restored {
    object: ObjectId,
    field: Field,
    value: Value,
    origin: ChangeId,
}

impl Restored {
    fn new(object: ObjectId, field: Field, before: Option<&Entry>) -> Self {
        Self {
            object,
            field,
            value: before.map_or(Value::Unset, |entry| entry.value.clone()),
            origin: before.map_or(ChangeId::NOBODY, |entry| entry.origin),
        }
    }
}

impl Editor {
    /// What Cmd-Z would undo now, for the menu.
    pub fn undo_label(&self, scope: UndoScope) -> Option<&str> {
        Some(&self.history.next_undo(scope)?.change.label)
    }

    pub fn redo_label(&self, scope: UndoScope) -> Option<&str> {
        let (_, undone) = self.history.next_redo(scope)?;
        Some(&self.history.step(*undone.first()?)?.change.label)
    }

    /// Undoes the newest change that I have made and not undone yet, whole or
    /// not at all. Returns its label.
    ///
    /// If somebody else has built on it, this fails with
    /// [`EditError::UndoBlocked`]. [`Self::skip_undo`] then goes on to the step
    /// before.
    pub fn undo(&mut self, scope: UndoScope) -> Result<String, EditError> {
        loop {
            let step = self.history.next_undo(scope);
            let change = &step.ok_or(EditError::NothingToUndo)?.change;
            let (id, label) = (change.id, change.label.clone());
            self.undo_steps(&[id], &format!("Undo {label}"), UndoBy::Keyboard)?;
            if !self.history.undo.contains(&id) {
                return Ok(label);
            }
            // Nothing of it was left: somebody went back to before it.
            self.history.undo.retain(|other| *other != id);
        }
    }

    /// Makes undo leave out the step that it would take next.
    pub fn skip_undo(&mut self, scope: UndoScope) {
        let step = self.history.next_undo(scope);
        if let Some(id) = step.map(|step| step.change.id) {
            self.history.undo.retain(|other| *other != id);
        }
    }

    /// Undoes single changes from the history window: one of mine, or all of one
    /// task of an agent that worked for me. What I have done on top of it myself
    /// goes with it; what somebody else has done makes it fail.
    pub fn undo_changes(&mut self, ids: &[ChangeId]) -> Result<(), EditError> {
        self.undo_selected(ids, UndoBy::History)
    }

    /// Undo only the requested task. A later task of the same agent could
    /// have overwritten a person's intervening edit. It must go first.
    pub fn undo_agent_changes(
        &mut self,
        ids: &[ChangeId],
        agent: crate::Agent,
        task: u64,
    ) -> Result<(), EditError> {
        self.set_agent(Some(agent));
        let result = self.undo_selected(ids, UndoBy::Agent(task));
        self.set_agent(None);
        result
    }

    fn can_undo(&self, id: ChangeId, by: UndoBy) -> bool {
        let Some(step) = self.history.step(id) else {
            return false;
        };
        let author = &step.change.author;
        author.person == self.me
            && match by {
                UndoBy::Keyboard => author.agent.is_none(),
                UndoBy::History => true,
                UndoBy::Agent(task) => author.agent.as_ref().is_some_and(|a| {
                    a.task == task && self.agent.as_ref().is_some_and(|who| who.name == a.name)
                }),
            }
    }

    fn undo_selected(&mut self, ids: &[ChangeId], by: UndoBy) -> Result<(), EditError> {
        let mine = |id: &ChangeId| self.can_undo(*id, by);
        if ids.is_empty() || !ids.iter().all(mine) {
            return Err(EditError::Impossible(
                "only your own changes can be undone; use “Go Back to Here” to undo those of others",
            ));
        }
        let mut ids = ids.to_vec();
        ids.sort_unstable_by(|a, b| b.cmp(a));
        let label = self.history.step(ids[0]).map(|s| s.change.label.clone());
        let label = format!("Undo {}", label.unwrap_or_default());
        self.undo_steps(&ids, &label, by)
    }

    /// Does again what was undone last, exactly. Returns its label.
    pub fn redo(&mut self, scope: UndoScope) -> Result<String, EditError> {
        loop {
            let next = self.history.next_redo(scope);
            let (step, undone) = next.ok_or(EditError::NothingToRedo)?;
            let (undo, undone) = (step.change.id, undone.to_vec());
            let newest = undone.first().and_then(|id| self.history.step(*id));
            let label = newest.map(|step| step.change.label.clone());
            let label = label.unwrap_or_default();
            let values = (step.change.writes.iter().zip(&step.before))
                .map(|(write, before)| Restored::new(write.object, write.field, before.as_ref()))
                .collect();
            let by = if undone.iter().any(|id| self.is_my_agent(*id)) {
                UndoBy::History
            } else {
                UndoBy::Keyboard
            };
            self.edit(ChangeKind::Redo(undo), &format!("Redo {label}"), |editor| {
                for id in &undone {
                    editor.check_untouched(*id, by)?;
                }
                let first = undone.first().copied().unwrap_or(undo);
                editor.restore(first, values, &HashSet::new())
            })?;
            if !self.history.redo.contains(&undo) {
                return Ok(label);
            }
            self.history.redo.retain(|other| *other != undo);
        }
    }

    /// `ids` are sorted, newest first.
    fn undo_steps(&mut self, ids: &[ChangeId], label: &str, by: UndoBy) -> Result<(), EditError> {
        self.edit(ChangeKind::Undo(ids.to_vec()), label, |editor| {
            for id in ids {
                editor.check_untouched(*id, by)?;
            }
            for id in ids {
                let Some(step) = editor.history.step(*id) else {
                    continue;
                };
                let born = step.born();
                let shared = editor.history.earlier_births(step);
                let values = (step.change.writes.iter().zip(&step.before))
                    .filter_map(|(write, before)| {
                        let object = write.object;
                        let is_pitch = matches!(write.value, Value::Birth(Birth::PitchNote { .. }));
                        if write.field == Field::BIRTH && (is_pitch || shared.contains_key(&object))
                        {
                            let now = editor.document.entry(object, Field::BIRTH)?;
                            let earlier = shared.get(&object);
                            return (now.origin == *id && earlier.is_some())
                                .then(|| Restored::new(object, Field::BIRTH, earlier));
                        }
                        if write.field == Field::BIRTH {
                            return Some(Restored {
                                object,
                                field: Field::DELETED,
                                value: Value::Flag(true),
                                origin: *id,
                            });
                        }
                        // If the value is older than this step, somebody has
                        // taken it back already.
                        let now = editor.document.entry(object, write.field)?;
                        let restored_route = matches!(step.change.kind, ChangeKind::GoBack(_))
                            && write.origin == Some(now.origin);
                        (!born.contains(&object) && (now.origin >= *id || restored_route))
                            .then(|| Restored::new(object, write.field, before.as_ref()))
                    })
                    .collect();
                editor.restore(*id, values, &born)?;
            }
            Ok(())
        })
    }

    /// Writes the values, unless somebody's clip would lose its track or its
    /// notes. `born` are the objects that go away with it.
    fn restore(
        &mut self,
        id: ChangeId,
        values: Vec<Restored>,
        born: &HashSet<ObjectId>,
    ) -> Result<(), EditError> {
        let visible: Vec<_> = self.project.clips().map(|c| (c.id, c.track)).collect();
        let used = self.takes_in_comps(born);
        let placed: Vec<_> = (values.iter())
            .filter(|v| matches!(v.field, Field::DELETED | Field::PLACEMENT | Field::SOURCE))
            .map(|value| ClipId(value.object))
            .collect();
        for value in values {
            self.put_from(value.object, value.field, value.value, Some(value.origin));
        }
        self.settle();

        let is_deleted = |clip: ClipId| {
            let record = self.document.record(clip.0);
            record.is_none_or(Record::is_deleted)
        };
        for (clip, track) in visible {
            if self.project.clip(clip).is_some() || is_deleted(clip) {
                continue;
            }
            // It vanished with its track. That is meant if the track was there
            // before this step and the clip, too.
            let placement = self.document.entry(clip.0, Field::PLACEMENT);
            let is_later = placement.is_some_and(|p| p.origin > id && !self.is_mine(p.origin));
            if born.contains(&track.0) || is_later {
                let what = format!("has put {} on that track", self.describe(clip.0));
                return Err(self.blocked(self.creator(clip.0), what));
            }
        }
        for (comp, stroke) in used {
            if self
                .document
                .record(comp.0)
                .is_some_and(|r| !r.is_deleted())
            {
                let what = format!("uses its take in {}", self.describe(comp.0));
                return Err(self.blocked(self.creator(stroke), what));
            }
        }
        let clips = self.project.clips().map(|clip| clip.id);
        for clip in clips.chain(self.project.hidden.iter().copied()) {
            if let Some(entry) = self.document.entry(clip.0, Field::TAKE)
                && let Value::Object(take) = entry.value
                && born.contains(&take)
                && !is_deleted(clip)
            {
                let what = format!("uses its take in {}", self.describe(clip.0));
                return Err(self.blocked(Some(entry.origin), what));
            }
        }
        for clip in self.project.clips() {
            if born.contains(&clip.source.0) {
                let what = format!("uses its notes in {}", self.describe(clip.id.0));
                return Err(self.blocked(self.creator(clip.id.0), what));
            }
        }
        // Their track is deleted, but it may come back.
        for clip in &self.project.hidden {
            let Some(record) = self.document.record(clip.0) else {
                continue;
            };
            let source = record.object(Field::SOURCE);
            if source.is_some_and(|source| born.contains(&source)) {
                let what = format!("uses its notes in {}", self.describe(clip.0));
                return Err(self.blocked(self.creator(clip.0), what));
            }
        }
        for clip in placed {
            let is_clip = self.birth(clip.0) == Some(&Birth::Clip);
            if is_clip && !is_deleted(clip) && self.project.clip(clip).is_none() {
                let what = format!("has deleted the track of {}", self.describe(clip.0));
                let track = match self.document.value(clip.0, Field::PLACEMENT) {
                    Value::Placement(placement) => placement.track.0,
                    _ => clip.0,
                };
                let who = self.document.entry(track, Field::DELETED).map(|e| e.origin);
                return Err(self.blocked(who, what));
            }
        }
        Ok(())
    }

    /// Where comps play takes that are about to go away, with the stroke that chose
    /// them. Not in comps that go away themselves.
    fn takes_in_comps(&self, born: &HashSet<ObjectId>) -> Vec<(CompId, ObjectId)> {
        let mut used = Vec::new();
        let folders = self.project.take_folders.values();
        for comp in folders.flat_map(|folder| &folder.comps) {
            let strokes = self.project.comp_parts.get(&comp.id);
            for part in &comp.parts {
                if !born.contains(&part.take.0) || born.contains(&comp.id.0) {
                    continue;
                }
                let chose = |stroke: &&ObjectId| match self.birth(**stroke) {
                    Some(Birth::CompPart { take, .. }) => *take == Some(part.take),
                    _ => false,
                };
                let stroke = strokes.into_iter().flatten().rev().find(chose);
                used.extend(stroke.map(|stroke| (comp.id, *stroke)));
            }
        }
        used
    }

    /// Fails if somebody else has changed later what step `id` wrote, or
    /// something about the objects that it created or split.
    fn check_untouched(&self, id: ChangeId, by: UndoBy) -> Result<(), EditError> {
        let Some(step) = self.history.step(id) else {
            return Ok(());
        };
        let is_mine = |origin| self.can_undo(origin, by);
        // Moss notes some things about a plug-in by itself, for whoever runs it.
        let is_automatic = |origin| {
            let step = self.history.step(origin);
            step.is_some_and(|step| step.change.kind == ChangeKind::Automatic)
        };
        let theirs = |origin: ChangeId| origin > id && !is_mine(origin) && !is_automatic(origin);
        let check = |object: ObjectId, entry: &Entry| {
            if !theirs(entry.origin) {
                return Ok(());
            }
            let what = format!("has changed {} since", self.describe(object));
            Err(self.blocked(Some(entry.origin), what))
        };
        let check_all = |object: ObjectId| {
            let record = self.document.record(object);
            let mut entries = record.into_iter().flat_map(Record::entries);
            entries.try_for_each(|(_, entry)| check(object, entry))
        };

        let born = step.born();
        // Whoever has moved one half of a split clip did not mean the whole.
        let has_new_clips = born.iter().any(|o| self.birth(*o) == Some(&Birth::Clip));
        for write in &step.change.writes {
            let object = write.object;
            if matches!(write.value, Value::Birth(Birth::PitchNote { .. })) {
                continue;
            }
            let is_clip = || self.birth(object) == Some(&Birth::Clip);
            if born.contains(&object) {
                if write.field == Field::BIRTH {
                    check_all(object)?;
                }
            } else if has_new_clips && is_clip()
                || write.field == Field::PITCH_PART && write.value == Value::Flag(true)
            {
                // The same holds for the parts of a pitch note.
                check_all(object)?;
            } else if let Some(entry) = self.document.entry(object, write.field) {
                check(object, entry)?;
            }
        }
        for object in born.iter().copied() {
            match self.birth(object) {
                Some(Birth::Midi { .. }) => {
                    let notes = self.project.notes(SourceId(object));
                    notes.iter().try_for_each(|note| check_all(note.id.0))?;
                    let controls = self.project.controls(SourceId(object));
                    (controls.iter()).try_for_each(|control| check_all(control.id.0))?;
                }
                Some(Birth::Recording(_)) => {
                    let events = self.project.events.get(&SourceId(object));
                    for from in events.into_iter().flat_map(|events| events.pitches.keys()) {
                        check_all(ObjectId::pitch(SourceId(object), *from))?;
                    }
                    let markers = events.iter().flat_map(|events| &events.flex);
                    markers
                        .into_iter()
                        .try_for_each(|marker| check_all(marker.id.0))?;
                }
                Some(Birth::TakeFolder { .. }) => {
                    // Also what was recorded over the same region at the same time.
                    let folder = self.project.take_folder(TakeFolderId(object));
                    let takes = folder.into_iter().flat_map(|folder| &folder.takes);
                    let created = |take: &Take| {
                        let record = self.document.record(take.id.0)?;
                        Some(record.created())
                    };
                    let mut others = takes.filter_map(created).filter(|it| !is_mine(*it));
                    if let Some(other) = others.next() {
                        let what = "has recorded another take".to_owned();
                        return Err(self.blocked(Some(other), what));
                    }
                }
                Some(Birth::Comp { .. }) => {
                    let parts = self.project.comp_parts.get(&CompId(object));
                    let mut live = parts.into_iter().flatten().filter(|part| {
                        self.document
                            .record(**part)
                            .is_some_and(|record| !record.is_deleted())
                    });
                    live.try_for_each(|part| check_all(*part))?;
                }
                Some(Birth::Track(_)) => {
                    let track = TrackId(object);
                    // Also MIDI effects, and an instrument that lost against another.
                    let slots = self.project.slots.values();
                    for slot in slots.filter(|slot| slot.track == track) {
                        check_all(slot.id.0)?;
                        let mut zones = self.project.zones(slot.id);
                        zones.try_for_each(|(zone, _)| check_all(zone.0))?;
                    }
                    let groups = self.project.groups.memberships.iter();
                    let mut groups = groups.filter(|(_, member)| *member == track);
                    groups.try_for_each(|(group, track)| {
                        check_all(ObjectId::membership(*group, *track))
                    })?;
                    let sends = self.project.sends(track);
                    sends.iter().try_for_each(|send| check_all(send.id.0))?;
                    for of in self.project.automated(track) {
                        let points = self.project.points(of);
                        points.iter().try_for_each(|point| check_all(point.id.0))?;
                    }
                    self.check_unused_bus(track, &born, &theirs)?;
                }
                Some(Birth::Send { .. }) => {
                    let points = self.project.points(Automated::Level(SendId(object)));
                    points.iter().try_for_each(|point| check_all(point.id.0))?;
                }
                Some(Birth::Group) => {
                    let members = self.project.groups.memberships.iter();
                    let mut members = members.filter(|(group, _)| *group == object);
                    members.try_for_each(|(group, track)| {
                        check_all(ObjectId::membership(*group, *track))
                    })?;
                }
                Some(Birth::Slot(_)) => {
                    for (zone, _) in self.project.zones(SlotId(object)) {
                        check_all(zone.0)?;
                    }
                    for of in self.project.automated_knobs(SlotId(object)) {
                        let points = self.project.points(of);
                        points.iter().try_for_each(|point| check_all(point.id.0))?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Fails if somebody else has sent something into a bus that is about to go.
    fn check_unused_bus(
        &self,
        bus: TrackId,
        born: &HashSet<ObjectId>,
        theirs: &impl Fn(ChangeId) -> bool,
    ) -> Result<(), EditError> {
        let outputs = self.project.tracks.values().filter_map(|track| {
            let (_, to) = track.wanted_output?;
            let entry = self.document.entry(track.id.0, Field::OUTPUT)?;
            Some((track.id, to, entry.origin))
        });
        let sends = self.project.sends.values().filter_map(|send| {
            let chosen = self.document.entry(send.id.0, Field::SEND_TO);
            let origin = match chosen {
                Some(entry) if entry.value != Value::Unset => entry.origin,
                _ => self.creator(send.id.0)?,
            };
            Some((send.track, send.to, origin))
        });
        for slot in self.project.slots.values() {
            if let Some((since, source)) = slot.wanted_side_chain
                && source == bus
                && !born.contains(&slot.track.0)
                && theirs(since)
            {
                return Err(self.blocked(
                    Some(since),
                    format!("uses {} as a side chain", self.describe(bus.0)),
                ));
            }
        }
        for track in self.project.tracks.values() {
            if let Some((since, source, _, _)) = track.wanted_input
                && source == bus
                && !born.contains(&track.id.0)
                && theirs(since)
            {
                return Err(self.blocked(
                    Some(since),
                    format!("uses an output of {}", self.describe(bus.0)),
                ));
            }
        }
        for (track, to, origin) in outputs.chain(sends) {
            if to == bus && !born.contains(&track.0) && theirs(origin) {
                let what = format!("has sent {} into that bus", self.describe(track.0));
                return Err(self.blocked(Some(origin), what));
            }
        }
        Ok(())
    }

    fn blocked(&self, who: Option<ChangeId>, what: String) -> EditError {
        let author = who
            .and_then(|who| self.history.step(who))
            .map(|step| &step.change.author);
        let what = match self.agent.is_none() && who.is_some_and(|who| self.is_mine(who)) {
            // "You have", but "Anna has".
            true => what
                .replacen("has ", "have ", 1)
                .replacen("uses ", "use ", 1),
            false => what,
        };
        EditError::UndoBlocked {
            label: self.label_of_draft().to_owned(),
            who: match author {
                Some(author) => self.author_name(author),
                None => "Somebody".to_owned(),
            },
            what,
        }
    }

    /// "You", a name, or "Claude, for Anna".
    pub fn author_name(&self, author: &Author) -> String {
        let person = match self.agent.is_none() && author.person == self.me {
            true => "You".to_owned(),
            false => self.person_name(author.person),
        };
        match &author.agent {
            Some(agent) => format!("{}, for {person}", agent.name),
            None => person,
        }
    }

    /// Also for somebody whose name is not known yet.
    pub fn name_of(&self, person: PersonId) -> String {
        self.person_name(person)
    }

    pub(crate) fn person_name(&self, id: PersonId) -> String {
        let person = self.project.person(id);
        let name = person.map(|p| p.name.as_str()).filter(|n| !n.is_empty());
        name.unwrap_or("somebody else").to_owned()
    }

    fn is_mine(&self, id: ChangeId) -> bool {
        let author = self.history.step(id).map(|step| &step.change.author);
        author.is_some_and(|a| a.person == self.me && a.agent.is_none())
    }

    fn is_my_agent(&self, id: ChangeId) -> bool {
        let author = self.history.step(id).map(|step| &step.change.author);
        author.is_some_and(|a| a.person == self.me && a.agent.is_some())
    }

    pub(crate) fn birth(&self, object: ObjectId) -> Option<&Birth> {
        self.document.record(object)?.birth()
    }

    fn creator(&self, object: ObjectId) -> Option<ChangeId> {
        let birth = self.document.entry(object, Field::BIRTH);
        birth.map(|entry| entry.origin)
    }

    /// An object in words, for messages.
    fn describe(&self, object: ObjectId) -> String {
        if object == ObjectId::PROJECT {
            return "the project".to_owned();
        }
        if object == TrackId::OUTPUT.0 {
            return "the main output".to_owned();
        }
        if object.as_signature().is_some() {
            return "the time signature".to_owned();
        }
        let kind = match self.birth(object) {
            Some(Birth::Track(_)) => "the track",
            Some(Birth::Slot(device)) => return format!("the plug-in “{}”", device.name()),
            Some(Birth::Clip) => "the region",
            Some(Birth::Zone(_)) => "the sample zone",
            Some(Birth::Group) => "the group",
            Some(Birth::Membership { group, .. }) => {
                return match self.birth(*group) {
                    Some(Birth::Group) => format!("the members of {}", self.describe(*group)),
                    _ => "the members of a group".to_owned(),
                };
            }
            Some(Birth::Note { .. } | Birth::Control { .. } | Birth::Midi { .. }) => {
                return "the notes".to_owned();
            }
            Some(Birth::Recording(_)) => return "the recording".to_owned(),
            Some(Birth::PitchNote { .. }) => return "the pitch note".to_owned(),
            Some(Birth::FlexMarker { .. }) => return "the flex markers".to_owned(),
            Some(Birth::TakeFolder { .. }) => return "the take folder".to_owned(),
            Some(Birth::Take { .. }) => "the take",
            Some(Birth::Comp { .. }) => "the comp",
            Some(Birth::CompPart { comp, .. }) => {
                // A damaged stroke could even point back to itself.
                return match self.birth(comp.0) {
                    Some(Birth::Comp { .. }) => self.describe(comp.0),
                    _ => "the comp".to_owned(),
                };
            }
            Some(Birth::Send { to, .. }) => {
                let bus = self.project.track(*to).map_or("a bus", |bus| &bus.name);
                return format!("the send to “{bus}”");
            }
            Some(Birth::Point { .. }) => return "the automation".to_owned(),
            Some(Birth::Version(_)) => "the version",
            Some(Birth::Print(_)) => "the render",
            Some(Birth::Marker { .. }) => "the marker",
            Some(Birth::SongSection { .. }) => "the arrangement section",
            Some(Birth::Person) => "the name",
            None => "it",
        };
        let name = self.document.record(object).map(|r| r.text(Field::NAME));
        match name.filter(|name| !name.is_empty()) {
            Some(name) => format!("{kind} “{name}”"),
            None => kind.to_owned(),
        }
    }

    /// All changes, the oldest first.
    pub fn history(&self) -> Vec<HistoryEntry> {
        let mut undone = HashSet::new();
        for step in &self.history.steps {
            match &step.change.kind {
                ChangeKind::Undo(ids) => undone.extend(ids.iter().copied()),
                ChangeKind::Redo(undo) => {
                    for id in self.history.undone_by(*undo) {
                        undone.remove(id);
                    }
                }
                _ => {}
            }
        }
        let steps = self.history.in_order().into_iter();
        steps
            .map(|step| HistoryEntry {
                id: step.change.id,
                author: step.change.author.clone(),
                kind: step.change.kind.clone(),
                label: step.change.label.clone(),
                is_undone: undone.contains(&step.change.id),
                unix_ms: step.change.id.unix_ms(),
            })
            .collect()
    }

    /// Changes that wrote the same value as somebody else's, while neither knew
    /// of the other, also if one has been undone since. The history window marks
    /// them, because one of the two did not get what they wanted.
    ///
    /// It reads the whole history.
    pub fn conflicts(&self) -> HashSet<ChangeId> {
        let mut conflicts = HashSet::new();
        let mut writers: HashMap<(ObjectId, Field), Vec<&Step>> = HashMap::new();
        for step in self.history.in_order() {
            let change = &step.change;
            for write in &change.writes {
                let writers = writers.entry((write.object, write.field)).or_default();
                // They are in the order of the server, so the first one that the
                // author knew ends the search.
                for other in writers.iter().rev() {
                    if other.number.is_some_and(|number| number <= change.seen) {
                        break;
                    }
                    if other.change.author.person != change.author.person {
                        conflicts.extend([other.change.id, change.id]);
                    }
                }
                writers.push(step);
            }
        }
        conflicts
    }

    /// Makes the project again what it was right after the change `id`, with
    /// the notes and plug-in settings of everybody. This is a new change, which
    /// can be undone. "Revert to" does the same with the changes of kind
    /// [`ChangeKind::Save`].
    pub fn go_back_to(&mut self, id: ChangeId) -> Result<(), EditError> {
        let steps = self.history.in_order();
        let Some(last) = steps.iter().position(|step| step.change.id == id) else {
            return Err(EditError::Impossible(
                "this step is not in the history of the project",
            ));
        };
        let mut past = Document::default();
        for step in &steps[..=last] {
            past.merge(&step.change);
        }
        let mut values = Vec::new();
        for (object, record) in self.document.objects() {
            // Only the project itself, the main output and time signatures are never
            // created.
            let is_fixed = object == ObjectId::PROJECT
                || object == TrackId::OUTPUT.0
                || object.as_signature().is_some();
            match record.birth() {
                // Renders are never wrong, and people stay who they are.
                Some(Birth::Version(_) | Birth::Print(_) | Birth::Person) => continue,
                Some(_) if past.entry(object, Field::BIRTH).is_none() => {
                    values.push((object, Field::DELETED, Value::Flag(true)));
                    continue;
                }
                // The rest of it is still on its way, or only a newer Moss knows it.
                None if !is_fixed => continue,
                _ => {}
            }
            // Only the length of a pitch note can be born again.
            let is_pitch = matches!(record.birth(), Some(Birth::PitchNote { .. }));
            for (field, _) in record.entries() {
                if field != Field::BIRTH || is_pitch {
                    values.push((object, field, past.value(object, field).clone()));
                }
            }
        }
        // A table has no order, but a change should not depend on chance.
        values.sort_by_key(|(object, field, _)| (*object, *field));
        self.edit(ChangeKind::GoBack(id), "Go Back", |editor| {
            for (object, field, value) in values {
                // A restored connection must win exactly the same circles as before.
                if matches!(
                    field,
                    Field::OUTPUT
                        | Field::SEND_TO
                        | Field::SIDE_CHAIN
                        | Field::STRIP
                        | Field::INPUT
                ) && matches!(value, Value::Object(_) | Value::Strip(..))
                    && let Some(entry) = past.entry(object, field)
                    && editor
                        .document
                        .entry(object, field)
                        .is_none_or(|now| now.origin != entry.origin || now.value != value)
                {
                    editor.put_from(object, field, value, Some(entry.origin));
                } else {
                    editor.put(object, field, value);
                }
            }
            Ok(())
        })
    }
}
