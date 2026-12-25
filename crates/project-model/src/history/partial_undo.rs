//! Undoing that part of an agent's step on which nobody has built.

use super::*;

/// How often [`Editor::can_undo_partly`] tries at most. Each can take some milliseconds in
/// a long song, while the window waits.
const TRIALS: usize = 64;

/// What stays of a step that is undone in part, and why.
pub type LeftOut = Vec<(BTreeSet<HistoryObject>, String)>;

/// What is undone together, or stays together.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Node {
    Object(ObjectId),
    Curve(Automated),
    /// What has gone from a track, or from any track if it is none, and what came there
    /// instead.
    Instead(Option<TrackId>),
    /// The whole song, if its sections were moved with all that is in them.
    Song,
}

/// Each points to another one in the same group, up to one that stands for all.
#[derive(Default)]
struct Links(BTreeMap<Node, Node>);

impl Links {
    fn find(&mut self, mut node: Node) -> Node {
        while let Some(&next) = self.0.get(&node) {
            // Half the way for the next one that asks.
            if let Some(&after) = self.0.get(&next) {
                self.0.insert(node, after);
            }
            node = next;
        }
        node
    }

    fn join(&mut self, a: Node, b: Node) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            self.0.insert(a, b);
        }
    }
}

impl Editor {
    /// As [`Self::undo_agent_changes_checked`], but keeps what that would fail for, and
    /// all that belongs together with it. Fails if nothing else is left.
    pub fn undo_agent_partly(
        &mut self,
        ids: &[ChangeId],
        agent: crate::Agent,
        task: u64,
        check: impl FnOnce(&Project) -> Result<(), EditError>,
    ) -> Result<LeftOut, EditError> {
        self.set_agent(Some(agent));
        let result = self.undo_partly(ids, UndoBy::Agent(&[task]), check);
        self.set_agent(None);
        result
    }

    /// Whether [`Self::undo_agent_partly`] finds anything that it can undo. Gives up early
    /// where almost nothing can go.
    pub fn can_undo_partly(&mut self, ids: &[ChangeId], agent: crate::Agent, task: u64) -> bool {
        self.set_agent(Some(agent));
        let by = UndoBy::Agent(&[task]);
        let rest = (self.selected(ids, by)).and_then(|(ids, label)| match self.apart(&ids) {
            Some(apart) => {
                let ids = self.there(&apart, &ids);
                let mut copy = self.taken_apart(&apart);
                copy.what_stays(&ids, &label, by, Some(TRIALS))
            }
            None => self.what_stays(&ids, &label, by, Some(TRIALS)),
        });
        self.set_agent(None);
        rest.is_ok()
    }

    fn undo_partly(
        &mut self,
        ids: &[ChangeId],
        by: UndoBy,
        check: impl FnOnce(&Project) -> Result<(), EditError>,
    ) -> Result<LeftOut, EditError> {
        if let Some(apart) = self.apart(ids) {
            let there = self.there(&apart, ids);
            let undo = |copy: &mut Self| copy.undo_partly(&there, by, unchecked);
            return self.undo_apart(&apart, undo, check);
        }
        let (ids, label) = self.selected(ids, by)?;
        let (keep, mut left) = self.what_stays(&ids, &label, by, None)?;
        let label = match left.is_empty() {
            true => label,
            false => label.replacen("Undo ", "Undo Part of ", 1),
        };
        left.extend(self.undo_steps(&ids, &label, by, &keep, check)?);
        Ok(left)
    }

    /// Finds out by trying. Fails if nothing can go. If there are only so many `trials`,
    /// the first part that can go is enough.
    fn what_stays(
        &mut self,
        ids: &[ChangeId],
        label: &str,
        by: UndoBy,
        mut trials: Option<usize>,
    ) -> Result<(Mask, LeftOut), EditError> {
        let mut parts = self.parts_of(ids);
        let undone = self.history.undone();
        parts.retain(|part| {
            part.iter()
                .any(|object| ids.iter().any(|id| !undone.includes(*id, *object)))
        });
        if parts.is_empty() {
            return Err(EditError::NothingToUndo);
        }
        let mut keep: Mask = parts.iter().flatten().copied().collect();
        let mut left = LeftOut::new();
        let mut first = None;
        // Most of it can usually go at once. Halve what cannot.
        let mut batches = vec![&parts[..]];
        while let Some(batch) = batches.pop() {
            for object in batch.iter().flatten() {
                keep.remove(object);
            }
            let mut can_go = false;
            let tried = self.undo_steps(ids, label, by, &keep, |_| {
                can_go = true;
                Err(EditError::NothingToUndo)
            });
            match tried {
                _ if can_go && trials.is_some() => return Ok((keep, left)),
                _ if can_go => {}
                Err(error) if trials == Some(0) => return Err(error),
                Err(EditError::UndoBlocked {
                    label,
                    who,
                    what,
                    blocking,
                }) => {
                    keep.extend(batch.iter().flatten());
                    if let [part] = batch {
                        let things = self.things(part.iter().copied());
                        left.push((things, format!("{who} {what}")));
                        first.get_or_insert(EditError::UndoBlocked {
                            label,
                            who,
                            what,
                            blocking,
                        });
                    } else {
                        let (one, other) = batch.split_at(batch.len() / 2);
                        batches.extend([other, one]);
                    }
                }
                Err(error) => return Err(error),
                Ok(_) => {}
            }
            trials = trials.map(|left| left.saturating_sub(1));
        }
        match first {
            Some(error) if left.len() == parts.len() => Err(error),
            _ => Ok((keep, left)),
        }
    }

    /// A region cannot go back without the rides that it took along. Each action of a
    /// request is looked at alone: another one may have written automation on that track.
    fn rides_with_regions(&self, step: &Step) -> Vec<(ObjectId, Automated)> {
        let change = &step.change;
        let rides: HashSet<_> = change
            .mix_edits()
            .filter_map(|edit| match edit {
                crate::change::MixEdit::Ride(of, _) => Some(of),
                _ => None,
            })
            .collect();
        if rides.is_empty() {
            return Vec::new();
        }
        let track_of = |value: &Value| match value {
            Value::Placement(placement) => Some(placement.track),
            _ => None,
        };
        let before = change.writes.iter().zip(&step.before);
        let mut was_on: HashMap<_, _> = before
            .filter_map(|(w, before)| Some((w.object, track_of(&before.as_ref()?.value)?)))
            .collect();
        let actions = change.actions();
        let mut parts: Vec<Vec<_>> = { actions.iter() }
            .map(|action| action.writes(change).collect())
            .collect();
        if parts.is_empty() {
            parts.push(change.writes.iter().collect());
        }
        let mut found = Vec::new();
        for part in parts {
            let mut moved = BTreeMap::<_, BTreeSet<_>>::new();
            for w in &part {
                if let Some(Birth::Point { of, .. }) = self.birth(w.object)
                    && rides.contains(of)
                    && let Some(track) = self.project.track_of(*of)
                {
                    moved.entry(track).or_default().insert(*of);
                }
            }
            for w in part {
                let Some(track) = track_of(&w.value) else {
                    continue;
                };
                for track in [Some(track), was_on.insert(w.object, track)] {
                    let rides = track.and_then(|track| moved.get(&track));
                    let rides = rides.into_iter().flatten();
                    found.extend(rides.map(|of| (w.object, *of)));
                }
            }
        }
        found
    }

    /// The objects that some changes wrote to, by what would be cut in half if only one
    /// of them was undone.
    fn parts_of(&self, ids: &[ChangeId]) -> Vec<Vec<(ObjectId, Field)>> {
        use Node::{Curve, Instead, Object, Song};
        let mut steps: Vec<_> = ids.iter().filter_map(|id| self.history.step(*id)).collect();
        steps.sort_unstable_by_key(|step| step.change.id);
        let writes = || (steps.iter()).flat_map(|s| s.change.writes.iter().zip(&s.before));
        let written: BTreeSet<_> = writes().map(|(write, _)| write.object).collect();
        let born: HashSet<_> = steps.iter().flat_map(|step| step.born()).collect();
        let is_gone = |w: &Write| {
            let way = matches!(w.field, Field::DELETED | Field::MUTED);
            way && w.value == Value::Flag(true) && !born.contains(&w.object)
        };
        let mut links = Links::default();

        // What belongs to a source, a take folder or a curve. Whatever came or went in
        // the step takes along what hangs on it.
        let came_or_went: HashSet<_> = (writes().map(|(write, _)| write))
            .filter(|write| write.field == Field::DELETED)
            .map(|write| write.object)
            .chain(born.iter().copied())
            .collect();
        // Separate new notes can go separately. A split, replacement or change
        // to the source itself still carries all its notes with it.
        let mut separate = HashSet::new();
        let mut together = HashSet::new();
        for &id in &written {
            if let Some(music) = self.music_of(id) {
                if born.contains(&id) && matches!(self.birth(id), Some(Birth::Note { .. })) {
                    separate.insert(music);
                } else {
                    together.insert(music);
                }
            }
        }
        for &id in &written {
            if let Some(music) = self.music_of(id)
                && (!separate.contains(&music) || together.contains(&music))
            {
                links.join(Object(id), Object(music));
            }
            let on = match self.birth(id) {
                Some(Birth::Zone(slot)) => vec![slot.0],
                Some(Birth::Send { track, to }) => vec![track.0, to.0],
                Some(Birth::Membership { group, track }) => vec![*group, track.0],
                Some(Birth::Point {
                    of: Automated::Tempo,
                    ..
                }) => Vec::new(),
                Some(Birth::Point { of, .. }) => {
                    links.join(Object(id), Curve(*of));
                    vec![(*of).into()]
                }
                _ => Vec::new(),
            };
            // The tempo at the start of the song is a value of the project.
            let on = on.into_iter();
            for other in on.filter(|o| came_or_went.contains(o) || *o == ObjectId::PROJECT) {
                links.join(Object(id), Object(other));
            }
        }
        for (write, before) in writes() {
            for value in std::iter::once(&write.value).chain(before.iter().map(|e| &e.value)) {
                let other = match value {
                    Value::Object(other) => *other,
                    Value::Placement(placement) => placement.track.0,
                    Value::Strip(track, _) => track.0,
                    _ => continue,
                };
                if came_or_went.contains(&other) {
                    links.join(Object(write.object), Object(other));
                }
            }
        }
        for step in &steps {
            // A redo does not know the rides of the steps that it does again.
            let again = match step.change.kind {
                ChangeKind::Redo(undo) => self.history.undone_by(undo),
                _ => &[],
            };
            let again = again.iter().filter_map(|id| self.history.step(*id));
            for step in again.chain([*step]) {
                for (region, ride) in self.rides_with_regions(step) {
                    links.join(Object(region), Curve(ride));
                }
            }
        }

        // Both halves of a split play one source, also if one of them got its own since.
        // A flattened folder becomes regions that play its takes.
        let all = self.history.steps.iter().flat_map(|s| &s.change.writes);
        for write in all.filter(|w| matches!(w.field, Field::SOURCE | Field::TAKE)) {
            let Value::Object(other) = write.value else {
                continue;
            };
            if !written.contains(&write.object) {
                continue;
            }
            links.join(Object(write.object), Object(other));
            if let Some(folder) = folder_of(other, &self.document) {
                links.join(Object(write.object), Object(folder.0));
                let takes = self
                    .project
                    .members
                    .get(&folder)
                    .map(|members| &members.takes);
                for take in takes.into_iter().flatten() {
                    let record = self.document.record(take.0);
                    if let Some(source) = record.and_then(source_of_take) {
                        links.join(Object(folder.0), Object(source.0));
                    }
                }
            }
        }

        // A joined region stands for others, and a bounce for what it was made from. They can
        // have been moved to another track before they were deleted.
        let mut came_from = BTreeMap::new();
        for (write, before) in writes().filter(|(write, _)| write.field == Field::PLACEMENT) {
            let place = before.as_ref().map(|entry| &entry.value);
            came_from.entry(write.object).or_insert(match place {
                Some(Value::Placement(placement)) => Some(placement.track),
                _ => None,
            });
        }
        let mut instead = BTreeMap::<_, Vec<_>>::new();
        for (write, _) in writes() {
            if let Value::Placement(placement) = write.value
                && born.contains(&write.object)
            {
                let track = Some(placement.track).filter(|track| !born.contains(&track.0));
                instead.entry(track).or_default().push(write.object);
            }
        }
        for (write, _) in writes().filter(|(write, _)| is_gone(write)) {
            let mut places = vec![None];
            match self.document.value(write.object, Field::PLACEMENT) {
                Value::Placement(placement) => places.push(Some(placement.track)),
                _ if matches!(self.birth(write.object), Some(Birth::Track(_))) => {}
                _ => continue,
            }
            places.push(came_from.get(&write.object).copied().flatten());
            for place in places {
                if let Some(new) = instead.get_mut(&place) {
                    for id in new.drain(..) {
                        links.join(Object(id), Instead(place));
                    }
                    links.join(Object(write.object), Instead(place));
                }
            }
        }

        // Markers are only heard on a track with Flex. MIDI effects that were written into
        // the notes are switched off.
        let mut players: BTreeMap<TrackId, ObjectId> = BTreeMap::new();
        for (write, _) in writes() {
            let id = write.object;
            let track = match self.birth(id) {
                Some(Birth::Track(_)) if write.field == Field::FLEX => TrackId(id),
                Some(Birth::Slot(device)) if device.midi_effect().is_some() => {
                    match self.document.value(id, Field::STRIP) {
                        Value::Strip(track, _) => *track,
                        _ => continue,
                    }
                }
                _ => continue,
            };
            links.join(Object(id), Object(*players.entry(track).or_insert(id)));
        }
        for clip in self.project.clips() {
            if let Some(&player) = players.get(&clip.sound_from) {
                links.join(Object(clip.source.0), Object(player));
            }
        }
        self.join_passes(&written, &mut links);

        // Where a chord was put, another one was cut short or has gone.
        let is_chord = |id: &&ObjectId| matches!(self.birth(**id), Some(Birth::Chord { .. }));
        let chords = written.iter().filter(is_chord);
        let mut spans: Vec<_> = chords
            .flat_map(|id| {
                let writes = writes().filter(|(write, _)| write.object == *id);
                let writes: Vec<_> = writes.map(|(w, e)| (w, e.as_ref())).collect();
                self.chord_spans(*id, &writes).map(|span| (span, *id))
            })
            .collect();
        spans.sort_unstable_by_key(|(span, id)| (span.start, *id));
        let mut last: Option<(crate::Ticks, ObjectId)> = None;
        for (span, id) in spans {
            let over = last.filter(|(end, _)| span.start < *end);
            if let Some((_, other)) = over {
                links.join(Object(id), Object(other));
            }
            last = Some((over.map_or(span.end, |(end, _)| end.max(span.end)), id));
        }

        // Sections are moved with all that is in them, which also moves what comes after.
        let is_section = |id: &ObjectId| self.is_section(*id);
        let was_there = |id: &ObjectId| {
            let birth = self.birth(*id);
            let is_placed = matches!(
                birth,
                Some(
                    Birth::Clip | Birth::Point { .. } | Birth::Marker { .. } | Birth::Chord { .. }
                )
            );
            (is_placed || is_section(id)) && !born.contains(id)
        };
        if written.iter().any(is_section) && written.iter().any(was_there) {
            for &id in &written {
                links.join(Object(id), Song);
            }
        }

        let mut parts = BTreeMap::<_, Vec<_>>::new();
        for (w, _) in writes() {
            let node = links.find(Object(w.object));
            let independent = matches!(self.birth(w.object), Some(Birth::Track(_)))
                && !came_or_went.contains(&w.object)
                && matches!(
                    w.field,
                    Field::NAME | Field::VOLUME | Field::PAN | Field::MUTED
                );
            let key = (node, independent.then_some(w.field));
            parts.entry(key).or_default().push((w.object, w.field));
        }
        parts.into_values().collect()
    }

    /// Where a chord was before these writes to it, and where it was after them, if no other
    /// one cut it.
    fn chord_spans(
        &self,
        id: ObjectId,
        writes: &[(&Write, Option<&Entry>)],
    ) -> [std::ops::Range<crate::Ticks>; 2] {
        let Some(&Birth::Chord { start, length, .. }) = self.birth(id) else {
            return [0..0, 0..0];
        };
        let integer = |value: &Value| match value {
            Value::Integer(value) => Some(*value),
            _ => None,
        };
        [false, true].map(|is_after| {
            let value = |field, unset| {
                let mut written = writes.iter().filter(|(write, _)| write.field == field);
                let value = match is_after {
                    true => written.next_back().map(|(write, _)| integer(&write.value)),
                    false => (written.next()).map(|(_, old)| integer(&old.as_ref()?.value)),
                };
                let now = || self.document.record(id).and_then(|r| r.integer(field));
                value.unwrap_or_else(now).unwrap_or(unset)
            };
            let at = value(Field::START, start);
            at.saturating_add(value(Field::LEFT, 0))..at.saturating_add(value(Field::RIGHT, length))
        })
    }

    /// The recordings of one pass got the same markers. Their group can have been
    /// unlocked since, but they still lie one above the other.
    fn join_passes(&self, written: &BTreeSet<ObjectId>, links: &mut Links) {
        let mut frames: HashMap<SourceId, BTreeSet<i64>> = HashMap::new();
        for id in written {
            if let Some(Birth::FlexMarker { source, frame, .. }) = self.birth(*id) {
                frames.entry(*source).or_default().insert(*frame);
            }
        }
        if frames.len() < 2 {
            return;
        }
        // One recording can have lost a marker, while another got a new source with the
        // markers that stay.
        for (source, frames) in &mut frames {
            frames.extend(self.project.flex(*source).points().iter().map(|p| p.frame));
        }
        let clips = self
            .project
            .clips()
            .filter(|c| frames.contains_key(&c.source));
        let mut clips: Vec<_> = clips.collect();
        clips.sort_by_key(|clip| clip.start);
        // A loop can link two different passes of the same track. A later
        // reset may even have removed all the markers they shared.
        let mut checked = HashSet::new();
        for (i, a) in clips.iter().enumerate() {
            if checked.insert(a.id)
                && let Ok(partners) = self.quantize_partners(a.id)
            {
                for id in partners {
                    checked.insert(id);
                    if let Some(b) = self.project.clip(id) {
                        links.join(Node::Object(a.source.0), Node::Object(b.source.0));
                    }
                }
            }
            let same_time = clips[i + 1..]
                .iter()
                .take_while(|b| b.start < a.repeats_until);
            for b in same_time.filter(|b| b.track != a.track) {
                if !frames[&a.source].is_disjoint(&frames[&b.source]) {
                    links.join(Node::Object(a.source.0), Node::Object(b.source.0));
                }
            }
        }
    }
}
