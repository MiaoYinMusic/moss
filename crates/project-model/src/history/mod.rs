//! Who did what, and undoing it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::change::Write;
use crate::change_table::{Entry, Record};
use crate::edit::slots::FIRST_STATE;
use crate::editor::{EditError, Editor};
use crate::project::build_project::slot_settings;
use crate::project::takes::{entry_of_take, folder_of, source_of_take};
use crate::project::value::Birth;
use crate::{
    Author, Automated, Change, ChangeId, ChangeKind, ChordSpan, ClipId, CompId, ControlKind,
    Document, Field, ObjectId, PersonId, Project, SendId, Slot, SlotId, SourceId, Take,
    TakeFolderId, TrackId, TrackKind, Value,
};

mod change_queries;
mod dependencies;
mod mixer_edits;
mod partial_undo;
mod single_actions;

use single_actions::{ANOTHER_ACTION, unchecked};

pub use mixer_edits::MixerEdit;
pub use partial_undo::LeftOut;
pub use single_actions::StepAction;

#[derive(Clone, Copy)]
enum UndoBy<'a> {
    Keyboard,
    History,
    Agent(&'a [u64]),
}

#[derive(Default)]
pub(crate) struct History {
    /// In the order in which they arrived here.
    pub steps: Vec<Step>,
    places: HashMap<ChangeId, usize>,
    /// Highest server number through each step, up to the first gap.
    numbered: Vec<u64>,
    /// What I have done and not undone, with local skips applied as the log is read.
    undo: Vec<ChangeId>,
    /// What I have undone: the changes that undid it.
    redo: Vec<ChangeId>,
    /// The places of my changes that this Moss looks after, see [`crate::EditConflict`].
    pub rebuilt: Vec<usize>,
    /// Changes that did not fit together with another one, and the place of the newest
    /// change that takes them back.
    pub taken_back: HashMap<ChangeId, usize>,
    kept: HashSet<ChangeId>,
    /// Steps of which an undo has taken back only some actions, also if they are here again.
    in_parts: HashSet<ChangeId>,
}

#[derive(Clone)]
pub(crate) struct Step {
    pub change: Change,
    /// What each of its writes replaced, if it is one of mine.
    pub before: Vec<Option<Entry>>,
    pub number: Option<u64>,
    /// The number from a server that the project has left.
    pub former_number: Option<u64>,
    /// It came from the server, with its number.
    pub has_arrived: bool,
    /// The change as it is stored and sent, if it was not made in Main.
    pub packed: Option<Box<Change>>,
}

/// Objects named by a history request. A controller is shared by all
/// placements of the source, so report it under each region.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum HistoryObject {
    Project,
    Track(TrackId),
    Region(ClipId),
    Slot(SlotId),
    Send(SendId),
    Group(ObjectId),
    Zone(crate::ZoneId),
    Curve(Automated),
    Controller(ClipId, crate::ControlKind),
    Tempo(Option<crate::PointId>),
    Signature(crate::Ticks),
    Key(crate::Ticks),
    Chord(crate::ChordId),
    Marker(crate::MarkerId),
    Section(crate::SongSectionId),
}

#[derive(Default)]
pub struct HistoryWrites {
    pub fields: BTreeSet<Field>,
    pub slot: Option<Box<HistorySlot>>,
    pub range: Option<(crate::Ticks, crate::Ticks)>,
    pub added: usize,
    pub changed: usize,
    pub removed: usize,
}

pub struct HistorySlot {
    /// The slot at the end of the step, for device and control names.
    pub after: Slot,
    /// For each knob written, its value with the step left out and at the end of the step.
    pub knobs: BTreeMap<u16, (Value, Value)>,
    /// Values written as a whole that still stand at the end of the step.
    pub whole: BTreeSet<u16>,
    /// Whether the step wrote the name in `after.preset`.
    pub preset_written: bool,
    pub on_bus: bool,
}

struct KnobWrites<'a> {
    latest: (ChangeId, &'a Write),
    without_step: Option<(ChangeId, &'a Write)>,
}

impl HistoryWrites {
    fn include(&mut self, t: crate::Ticks) {
        let (a, b) = self.range.get_or_insert((t, t));
        *a = (*a).min(t);
        *b = (*b).max(t);
    }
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
    /// The alternative in which it was made. Those that began later have it, too.
    pub made_in: ChangeId,
}

impl HistoryEntry {
    /// Whether the computer of its author took an edit back by itself, see
    /// [`Outcome::TakenBack`](crate::Outcome::TakenBack). It has the author of that edit.
    pub fn is_take_back(&self) -> bool {
        match &self.kind {
            ChangeKind::Undo(ids) => ids.iter().any(|id| self.id.is_behind(*id)),
            ChangeKind::Redo(undo) => self.id.is_behind(*undo),
            _ => false,
        }
    }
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

    /// The step that shows the notes that this one has only prepared.
    fn prepared_for(&self, id: ChangeId) -> Option<ChangeId> {
        let later = self.steps[self.place(id)?..].iter().map(|s| &s.change);
        let mut own = later.filter(|change| change.id.session == id.session);
        own.next().filter(|change| change.prepares_takes())?;
        own.find(|change| !change.prepares_takes()).map(|it| it.id)
    }

    pub fn arrived_since(&self, id: ChangeId, start: usize) -> Option<&Change> {
        let place = *self.places.get(&id)?;
        (place >= start).then(|| &self.steps[place].change)
    }

    pub fn set_number(&mut self, id: ChangeId, number: u64) {
        if let Some(place) = self.places.get(&id) {
            if self.steps[*place].number == Some(number) {
                return;
            }
            self.steps[*place].number = Some(number);
            self.numbered.truncate(*place);
            let mut high = self.numbered.last().copied().unwrap_or(0);
            for step in &self.steps[self.numbered.len()..] {
                let Some(n) = step.number else { break };
                high = high.max(n);
                self.numbered.push(high);
            }
        }
    }

    /// The first change that someone who has seen this much might not know.
    pub fn first_unseen(&self, seen: u64) -> usize {
        self.numbered.partition_point(|n| *n <= seen)
    }

    pub fn forget_numbers(&mut self) {
        self.numbered.clear();
        for step in &mut self.steps {
            step.former_number = step.number.take().or(step.former_number);
            step.has_arrived = false;
        }
    }

    pub fn place(&self, id: ChangeId) -> Option<usize> {
        self.places.get(&id).copied()
    }

    /// Whether it has been decided what becomes of a change that does not fit together
    /// with another one.
    pub fn is_settled(&self, id: ChangeId) -> bool {
        self.taken_back.contains_key(&id) || self.kept.contains(&id)
    }

    /// A second computer of mine has the same undo rights, but only the
    /// computer that sent the change may take it back.
    pub fn arrived(&mut self, id: ChangeId) {
        let place = self.steps.len().saturating_sub(1);
        if let Some(step) = self.steps.last_mut().filter(|s| s.change.id == id) {
            step.has_arrived = true;
            if self.rebuilt.last() == Some(&place) {
                self.rebuilt.pop();
            }
        }
    }

    pub fn push(&mut self, step: Step, me: PersonId) {
        let id = step.change.id;
        let taken_back = step.change.takes_back();
        if let Some(gone) = taken_back {
            self.taken_back.insert(gone, self.steps.len());
            self.undo.retain(|other| *other != gone);
            self.redo.retain(|undo| *undo != gone);
        }
        if let ChangeKind::Kept(about) = &step.change.kind {
            self.kept.extend(about.first());
        }
        let in_parts = step.change.undone_actions().into_iter();
        self.in_parts.extend(in_parts.map(|(id, _)| id));
        if step.change.author.person == me {
            if step.change.is_looked_after() {
                self.rebuilt.push(self.steps.len());
            }
            let is_agent = step.change.author.agent.is_some();
            match &step.change.kind {
                ChangeKind::Undo(undone) => {
                    self.undo.retain(|other| !undone.contains(other));
                    // What did not fit does not fit again.
                    if !is_agent && taken_back.is_none() {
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
                            && !self.taken_back.contains_key(id)
                            && !self.undo.contains(id)
                    });
                    again.sort_unstable();
                    self.undo.extend(again);
                    if taken_back.is_some() {
                        // I have done something since then.
                        self.undo.sort_unstable();
                    }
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
                ChangeKind::Save
                | ChangeKind::Automatic
                | ChangeKind::Kept(_)
                | ChangeKind::Other(..) => {}
            }
        }
        self.places.insert(id, self.steps.len());
        self.steps.push(step);
    }

    /// Whether Redo can bring back a step that the others never get.
    pub fn can_redo_alone(&self) -> bool {
        let undos = self.redo.iter().filter_map(|id| self.step(*id));
        let undone = undos.flat_map(|step| match &step.change.kind {
            ChangeKind::Undo(ids) => ids.as_slice(),
            _ => &[],
        });
        let mut undone = undone.filter_map(|id| self.step(*id));
        undone.any(Step::is_only_here)
    }

    #[cfg(test)]
    pub fn undo_and_redo(&self) -> [Vec<ChangeId>; 2] {
        [self.undo.clone(), self.redo.clone()]
    }

    pub fn undone_by(&self, undo: ChangeId) -> &[ChangeId] {
        match self.step(undo).map(|step| &step.change.kind) {
            Some(ChangeKind::Undo(undone)) => undone,
            _ => &[],
        }
    }

    /// The edits that an undo or a redo is about.
    fn edits_of(&self, change: &Change) -> &[ChangeId] {
        match change.kind {
            ChangeKind::Redo(undo) => self.undone_by(undo),
            _ => self.undone_by(change.id),
        }
    }

    /// Whether this is one of the steps that are taken back, or the undo or redo of one.
    fn is_gone(&self, change: &Change, gone: &HashSet<ChangeId>) -> bool {
        let mut edits = self.edits_of(change).iter();
        gone.contains(&change.id) || edits.any(|id| gone.contains(id))
    }

    /// A redo replaces the previous value only for the part it replayed.
    /// In a list, that value belongs to the oldest edit of the field. What was
    /// taken back, or took something back, does not count.
    fn replacements(&self, step: &Step, undone: &Undone) -> HashMap<(ObjectId, Field), Entry> {
        let id = step.change.id;
        let mut values = self.earlier_values(step);
        for redo in &self.steps[self.places[&id] + 1..] {
            let ChangeKind::Redo(undo) = redo.change.kind else {
                continue;
            };
            let ids = self.undone_by(undo);
            if !ids.contains(&id)
                || redo.change.takes_back().is_some()
                || self.taken_back.contains_key(&redo.change.id)
            {
                continue;
            }
            let older = ids.iter().filter(|other| **other < id);
            let older: HashSet<_> = (older.filter_map(|other| self.step(*other)))
                .flat_map(|step| step.change.writes.iter().map(|w| (w.object, w.field)))
                .collect();
            let earlier = self.earlier_values(redo);
            let places: HashMap<_, _> = (redo.change.writes.iter().zip(&redo.before))
                .filter_map(|(w, before)| match (&w.value, before) {
                    (Value::Placement(place), Some(before)) => {
                        Some((w.object, (place.at, w.origin, before)))
                    }
                    _ => None,
                })
                .collect();
            for (write, before) in redo.change.writes.iter().zip(&redo.before) {
                let key = (write.object, write.field);
                if older.contains(&key) {
                    continue;
                }
                if let Some(entry) = before
                    .iter()
                    .chain(earlier.get(&key))
                    // The other person may already have taken back an edit
                    // that arrived between our undo and redo.
                    .filter(|e| e.origin <= id || !undone.includes(e.origin, key))
                    .max_by_key(|e| e.stamp)
                {
                    let mut entry = entry.clone();
                    // The undo took the region along with its section, and its loop. The redo has
                    // put it back where it was, so the loop ends there, too.
                    if key.1 == Field::LOOP
                        && let Some((at, origin, before)) = places.get(&key.0)
                        && let Value::Placement(had_followed) = &before.value
                        && let Value::Loop(crate::Loop::Until(end)) = &mut entry.value
                        && before.stamp == entry.stamp
                        && *origin == Some(before.origin)
                    {
                        *end -= had_followed.at - at;
                    }
                    values.insert(key, entry);
                }
            }
        }
        values
    }

    /// An earlier write can arrive after ours. This includes shared pitch rows
    /// and memberships, even when an undo restored their birth.
    fn earlier_values(&self, step: &Step) -> HashMap<(ObjectId, Field), Entry> {
        let id = step.change.id;
        let later = &self.steps[self.places[&id] + 1..];
        let mut earlier = later.iter().filter(|s| s.change.id < id).peekable();
        let mut values = HashMap::new();
        if earlier.peek().is_none() {
            return values;
        }
        let fields: HashSet<_> = step
            .change
            .writes
            .iter()
            .map(|write| (write.object, write.field))
            .collect();
        for other in earlier {
            let change = &other.change;
            for write in &change.writes {
                let key = (write.object, write.field);
                if !fields.contains(&key)
                    || values
                        .get(&key)
                        .is_some_and(|entry: &Entry| entry.stamp > change.id)
                {
                    continue;
                }
                values.insert(key, write.entry(change.id));
            }
        }
        values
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

    pub fn skip_undo(&mut self, id: ChangeId) {
        self.undo.retain(|other| *other != id);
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
        steps.sort_by_key(|step| step.number_here_or_before().unwrap_or(u64::MAX));
        steps
    }

    /// Up to which number of the server the author of a change knew those before it.
    ///
    /// In a song that is not shared, whoever edits has all of them. A change from there says 0, and
    /// in a copy of a shared song, those from before have no numbers until all are on a server
    /// again. Only there, changes of several people can be without one.
    fn known_until(&self) -> impl Fn(&Change) -> u64 + use<> {
        let without = (self.steps.iter()).filter(|step| step.number_here_or_before().is_none());
        let mut people = without.map(|step| step.change.author.person);
        let first = people.next();
        let is_copy = people.any(|person| Some(person) != first);
        move |change| match change.seen {
            seen if seen > 0 && !is_copy => seen,
            _ => u64::MAX,
        }
    }

    /// What Go Back has taken out of the song, where it has not been undone itself.
    fn left_by_go_back(&self, undone: &Undone) -> HashSet<ChangeId> {
        let steps = self.in_order();
        let mut left = HashSet::new();
        // From the end, because one can have taken another one out.
        for (place, step) in steps.iter().enumerate().rev() {
            let back = &step.change;
            if let ChangeKind::GoBack(to) = back.kind
                && !left.contains(&back.id)
                && !undone.is_whole(back.id)
                && !self.taken_back.contains_key(&back.id)
                && let Some(to) = steps.iter().position(|step| step.change.id == to)
            {
                let between = steps.get(to + 1..place).unwrap_or_default();
                let was_there = between.iter().filter(|step| {
                    let number = step.number_here_or_before();
                    step.change.author.person == back.author.person
                        || number.is_some_and(|number| number <= back.seen)
                });
                left.extend(was_there.map(|step| step.change.id));
            }
        }
        left
    }

    /// Who else has deleted these, the newest of them for each. If all who had made it have
    /// taken that back, it counts, too. Not if it has been there again since, as after Go Back.
    fn other_deletes(
        &self,
        id: ChangeId,
        objects: &HashSet<ObjectId>,
        undone: &Undone,
    ) -> HashMap<ObjectId, ChangeId> {
        let (mut others, mut unmade) = (HashMap::new(), HashMap::new());
        if objects.is_empty() {
            return others;
        }
        let mut made = HashSet::new();
        // Undo and redo are in what is undone. But what a redo brings back counts from then on.
        let counts = |change: &Change, w: &Write| match change.kind {
            ChangeKind::Undo(_) => false,
            ChangeKind::Redo(_) => {
                // It can also have left there what somebody else has written. And what an action of
                // an agent has deleted can be undone again while the rest of its step stays.
                let is_redone = |maker| self.edits_of(change).contains(&maker);
                let is_gone = undone.is_whole(change.id);
                w.field == Field::DELETED && !is_gone && w.origin.is_some_and(is_redone)
            }
            _ => true,
        };
        let mut writes = Vec::new();
        for Step { change, .. } in &self.steps {
            let of_these = change.writes.iter().filter(|w| objects.contains(&w.object));
            let of_these = of_these.filter(|w| counts(change, w));
            writes.extend(of_these.map(|w| (change, w)));
        }
        // The later one counts in the song, also if it has come here before the older one.
        writes.sort_by_key(|(change, _)| change.id);
        for (change, w) in writes {
            // What was only written again still belongs to the first edit.
            let is_again = matches!(change.kind, ChangeKind::Automatic | ChangeKind::Redo(_));
            let maker = w.origin.filter(|_| is_again).unwrap_or(change.id);
            if maker == id {
                continue;
            }
            let is_undone = undone.includes(maker, (w.object, w.field));
            let is_other = matches!(
                w.value,
                Value::Birth(Birth::PitchNote { .. } | Birth::Membership { .. })
            );
            match w.field {
                Field::BIRTH if is_undone && !is_other => {
                    unmade.insert(w.object, maker);
                }
                // Two people can have made the same.
                Field::BIRTH if !is_other => drop(made.insert(w.object)),
                Field::DELETED if w.deletes() && !is_undone => {
                    others.insert(w.object, maker);
                }
                Field::DELETED if !is_undone => {
                    others.remove(&w.object);
                    unmade.remove(&w.object);
                }
                _ => {}
            }
        }
        unmade.retain(|object, _| !made.contains(object));
        unmade.extend(others);
        unmade
    }

    /// Deleting a newly created object takes back all its fields at once.
    fn covered(&self, id: ChangeId, inverse: &Change) -> Mask {
        let mut keys: Mask = inverse.writes.iter().map(|w| (w.object, w.field)).collect();
        if let Some(step) = self.step(id) {
            let mut born = step.born();
            born.retain(|object| keys.contains(&(*object, Field::DELETED)));
            keys.extend(
                step.change
                    .writes
                    .iter()
                    .filter(|w| born.contains(&w.object))
                    .map(|w| (w.object, w.field)),
            );
        }
        keys
    }

    pub(crate) fn undone(&self) -> Undone {
        self.undone_without(&HashSet::new())
    }

    /// As if these undos and redos had not been made.
    fn undone_without(&self, left: &HashSet<ChangeId>) -> Undone {
        let mut state = Undone::default();
        for step in self.in_order() {
            let change = &step.change;
            // An undo or redo that was taken back counts as little as what took it back.
            if self.taken_back.contains_key(&change.id) || left.contains(&change.id) {
                continue;
            }
            if let Some(gone) = change.takes_back().and_then(|id| self.step(id))
                && matches!(gone.change.kind, ChangeKind::Undo(_) | ChangeKind::Redo(_))
            {
                state.whole.insert(gone.change.id);
                continue;
            }
            match &change.kind {
                ChangeKind::Undo(ids) => {
                    let actions: HashMap<_, _> = change.undone_actions().into_iter().collect();
                    for &id in ids {
                        // The inverse writes are the durable record of which objects
                        // went. A birth is taken back by writing its deletion.
                        if let Some(actions) = actions.get(&id) {
                            state.actions.entry(id).or_default().extend(actions);
                        } else if change.author.agent.is_some()
                            && change.label.starts_with("Undo Part of ")
                            && self.step(id).is_some_and(|s| {
                                change.label.strip_prefix("Undo ") != Some(&s.change.label)
                            })
                        {
                            state
                                .parts
                                .entry(id)
                                .or_default()
                                .extend(self.covered(id, change));
                        } else {
                            state.whole.insert(id);
                        }
                    }
                }
                ChangeKind::Redo(undo) => {
                    if change.author.agent.is_some() {
                        state.whole.insert(*undo);
                    }
                    for &id in self.undone_by(*undo) {
                        if let Some(actions) = self.actions_undone_by(*undo, id) {
                            if let Some(gone) = state.actions.get_mut(&id) {
                                gone.retain(|i| !actions.contains(i));
                            }
                            continue;
                        }
                        let whole = state.whole.remove(&id);
                        if let Some(parts) = state.parts.get_mut(&id) {
                            if whole && let Some(original) = self.step(id) {
                                parts.extend(
                                    original.change.writes.iter().map(|w| (w.object, w.field)),
                                );
                            }
                            for key in self.covered(id, change) {
                                parts.remove(&key);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        self.include_actions(&mut state);
        for (&id, parts) in &state.parts {
            // What two actions have done and put back is not in the step.
            if state.actions.get(&id).is_some_and(|gone| !gone.is_empty()) {
                continue;
            }
            if self.step(id).is_some_and(|s| {
                s.change
                    .writes
                    .iter()
                    .all(|w| parts.contains(&(w.object, w.field)))
            }) {
                state.whole.insert(id);
            }
        }
        for step in &self.steps {
            if let ChangeKind::Redo(undo) = step.change.kind
                && self.undone_by(undo).iter().all(|id| {
                    if let Some(actions) = self.actions_undone_by(undo, *id) {
                        let gone = state.actions.get(id);
                        return gone.is_some_and(|gone| actions.iter().all(|i| gone.contains(i)));
                    }
                    state.whole.contains(id)
                        || state
                            .parts
                            .get(id)
                            .is_some_and(|parts| self.covered(*id, &step.change).is_subset(parts))
                })
            {
                state.whole.insert(step.change.id);
            }
        }
        state
    }
}

type Mask = HashSet<(ObjectId, Field)>;

#[derive(Default)]
pub(crate) struct Undone {
    whole: HashSet<ChangeId>,
    parts: HashMap<ChangeId, Mask>,
    /// Those that were undone by their numbers, see [`Change::undone_actions`].
    actions: HashMap<ChangeId, BTreeSet<usize>>,
}

impl Undone {
    pub(crate) fn is_whole(&self, id: ChangeId) -> bool {
        self.whole.contains(&id)
    }

    pub(crate) fn includes(&self, id: ChangeId, key: (ObjectId, Field)) -> bool {
        self.whole.contains(&id) || self.parts.get(&id).is_some_and(|p| p.contains(&key))
    }
}

impl Step {
    /// Until the new server has said it, the number from the one before. It is the same.
    fn number_here_or_before(&self) -> Option<u64> {
        self.number.or(self.former_number)
    }

    pub fn new(change: Change, before: Vec<Option<Entry>>) -> Self {
        Self {
            change,
            before,
            number: None,
            former_number: None,
            has_arrived: false,
            packed: None,
        }
    }

    /// The change as it is stored and sent.
    pub fn stored(&self) -> &Change {
        self.packed.as_deref().unwrap_or(&self.change)
    }

    /// It is too large for the server, so the others never get it.
    pub fn is_only_here(&self) -> bool {
        self.number.is_none() && self.stored().is_too_large()
    }

    /// Objects that the change created.
    pub fn born(&self) -> HashSet<ObjectId> {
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
    stamp: ChangeId,
}

impl Restored {
    fn new(object: ObjectId, field: Field, before: Option<&Entry>) -> Self {
        Self {
            object,
            field,
            value: before.map_or(Value::Unset, |entry| entry.value.clone()),
            origin: before.map_or(ChangeId::NOBODY, |entry| entry.origin),
            stamp: before.map_or(ChangeId::NOBODY, |entry| entry.stamp),
        }
    }
}

/// What steps after an undone one wrote, each with the newest of them.
#[derive(Default)]
struct LaterWrites {
    objects: BTreeMap<ObjectId, ChangeId>,
    /// Those of them at which a key signature was set or deleted.
    keys: BTreeSet<ObjectId>,
    /// New regions, with all the music in them.
    placed: BTreeSet<ClipId>,
    curves: BTreeMap<Automated, ChangeId>,
    lanes: BTreeMap<(SourceId, ControlKind), ChangeId>,
    /// Recordings with new flex markers.
    hits: BTreeMap<SourceId, ChangeId>,
    /// Recordings with pitch edits, and take folders with new comps.
    shaped: BTreeMap<ObjectId, ChangeId>,
    /// Fields of tracks and slots, and where sends go.
    links: BTreeMap<(ObjectId, Field), ChangeId>,
}

/// A recording that keeps its seconds has another length in another tempo. Nobody has
/// edited it for that.
fn same_region(a: &crate::Clip, b: &crate::Clip) -> bool {
    if a.time.song == b.time.song {
        return a == b;
    }
    let mut a = a.clone();
    a.repeats_until = b.repeats_until;
    a.is_same_but_for_tempo(b)
}

fn note_passes(
    clip: &crate::Clip,
    note: &crate::Note,
) -> impl Iterator<Item = (crate::Ticks, crate::Ticks)> {
    clip.passes().filter_map(move |(from, to)| {
        let zero = from - clip.source_start;
        let a = from.max(zero + note.start);
        let b = to.min(zero + note.end());
        (a < b).then_some((a, b))
    })
}

// A change anywhere on a lane may change a slope or leave a held value
// behind. Two passes are independent if separated by a flat return to
// the fixed setting on both versions of the curve.
fn same_curve(
    before: &Project,
    after: &Project,
    of: Automated,
    later: impl Fn(ObjectId) -> bool,
) -> bool {
    if of == Automated::Tempo {
        // A held tempo starts a new span. A ramp depends on both ends.
        let protected = |p: &Project| {
            let points: Vec<_> = p.tempo_points().collect();
            let mut spans = Vec::new();
            for (i, point) in points.iter().enumerate() {
                if later(point.id.map_or(ObjectId::PROJECT, |id| id.0)) {
                    let ramp = i
                        .checked_sub(1)
                        .map(|j| points[j])
                        .filter(|p| p.bend.is_some());
                    let next = points.get(i + 1);
                    spans.push((
                        ramp,
                        *point,
                        next.map(|p| p.tick),
                        next.filter(|_| point.bend.is_some()).copied(),
                    ));
                }
            }
            spans
        };
        let old = protected(before);
        if old.is_empty() {
            return before.tempo_points().eq(after.tempo_points());
        }
        return old == protected(after);
    }
    if before.track_of(of) != after.track_of(of)
        || before.heard_curve(of).is_some() != after.heard_curve(of).is_some()
    {
        return false;
    }
    let old = before.points(of);
    let new = after.points(of);
    if old == new {
        return true;
    }
    let Some(base) = before.fixed_value(of) else {
        return false;
    };
    if after.fixed_value(of) != Some(base) {
        return false;
    }
    let edge = |points: &[crate::Point]| {
        let first = points.iter().position(|p| later(p.id.0))?;
        let last = points.iter().rposition(|p| later(p.id.0))?;
        Some((first, last))
    };
    let Some((a, b)) = edge(&old) else {
        return false;
    };
    let Some((c, d)) = edge(&new) else {
        return false;
    };
    let flat = |left: &[crate::Point], right: &[crate::Point]| {
        left.last().is_none_or(|p| p.value == base) && right.first().is_none_or(|p| p.value == base)
    };
    old[a..=b] == new[c..=d]
        && (old[..a] == new[..c] || flat(&old[..a], &old[a..]) && flat(&new[..c], &new[c..]))
        && (old[b + 1..] == new[d + 1..]
            || flat(&old[..=b], &old[b + 1..]) && flat(&new[..=d], &new[d + 1..]))
}

#[derive(PartialEq)]
struct Connection {
    wanted: Option<TrackId>,
    actual: Option<TrackId>,
}

fn connections(p: &Project) -> BTreeMap<(ObjectId, Field), Connection> {
    let mut links = BTreeMap::new();
    for t in p.tracks.values() {
        let wanted = t.wanted_output.map(|(_, to)| to).or(t.output);
        links.insert(
            (t.id.0, Field::OUTPUT),
            Connection {
                wanted,
                actual: t.output,
            },
        );
        if let Some((_, source, _, _)) = t.wanted_input {
            links.insert(
                (t.id.0, Field::INPUT),
                Connection {
                    wanted: Some(source),
                    actual: t.input.map(|(from, _)| from),
                },
            );
        }
    }
    for s in p.sends.values().filter(|s| p.track(s.track).is_some()) {
        links.insert(
            (s.id.0, Field::SEND_TO),
            Connection {
                wanted: Some(s.to),
                actual: p.send(s.id).map(|s| s.to),
            },
        );
    }
    for s in p.slots.values().filter(|s| p.track(s.track).is_some()) {
        if let Some((_, from)) = s.wanted_side_chain {
            links.insert(
                (s.id.0, Field::SIDE_CHAIN),
                Connection {
                    wanted: Some(from),
                    actual: s.side_chain,
                },
            );
        }
    }
    links
}

/// Each once: a hundred regions can have the same.
fn reasons(left: LeftOut) -> Vec<String> {
    let mut reasons: Vec<String> = Vec::new();
    for (_, why) in left {
        if !reasons.contains(&why) {
            reasons.push(why);
        }
    }
    reasons
}

impl Editor {
    /// If both people undid their deletes before receiving the other's undo,
    /// each left the other's delete in place. Only the winning writer repairs it.
    pub(crate) fn restore_shared_deletes(&mut self) -> Result<(), EditError> {
        let mut left = HashSet::new();
        for step in &self.history.steps {
            let change = &step.change;
            let ChangeKind::Undo(ids) = &change.kind else {
                continue;
            };
            if !self.is_from_here(change) || change.takes_back().is_some() {
                continue;
            }
            let is_left = |w: &&crate::change::Write| {
                let now = self.document.entry(w.object, Field::DELETED);
                w.deletes()
                    && now.is_some_and(|entry| entry.stamp == change.id)
                    && !w.origin.is_some_and(|id| ids.contains(&id))
            };
            let mut mine = change.writes.iter().filter(is_left).peekable();
            if mine.peek().is_none() {
                continue;
            }
            let undone = ids.iter().filter_map(|id| self.history.step(*id));
            let deleted = undone
                .flat_map(|s| &s.change.writes)
                .filter(|w| w.deletes());
            let deleted: HashSet<_> = deleted.map(|w| w.object).collect();
            left.extend(mine.map(|w| w.object).filter(|id| deleted.contains(id)));
        }
        if left.is_empty() {
            return Ok(());
        }
        let undone = self.history.undone();
        let others = self.history.other_deletes(ChangeId::NOBODY, &left, &undone);
        let mut left: Vec<_> = left
            .into_iter()
            .filter(|id| !others.contains_key(id))
            .collect();
        left.sort_unstable();
        self.edit(ChangeKind::Automatic, "Restore Shared Deletions", |e| {
            for object in left {
                e.put_from(object, Field::DELETED, Value::Unset, Some(ChangeId::NOBODY));
            }
            Ok(())
        })
    }

    /// What Cmd-Z would undo now, for the menu.
    pub fn undo_label(&self, scope: UndoScope) -> Option<&str> {
        Some(&self.history.next_undo(scope)?.change.label)
    }

    /// The step of that label.
    pub fn next_undo(&self, scope: UndoScope) -> Option<ChangeId> {
        Some(self.history.next_undo(scope)?.change.id)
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
        let (label, reasons) = self.undo_with_reasons(scope)?;
        Ok(match reasons.first() {
            Some(why) => format!("{label} — {why}"),
            None => label,
        })
    }

    /// The same. Also says why something is not as it was before.
    pub fn undo_with_reasons(
        &mut self,
        scope: UndoScope,
    ) -> Result<(String, Vec<String>), EditError> {
        loop {
            let step = self.history.next_undo(scope);
            let change = &step.ok_or(EditError::NothingToUndo)?.change;
            let (id, label) = (change.id, change.label.clone());
            let notices = self.undo_steps(
                &[id],
                &format!("Undo {label}"),
                UndoBy::Keyboard,
                &HashSet::new(),
                |_| Ok(()),
            )?;
            if !self.history.undo.contains(&id) {
                return Ok((label, reasons(notices)));
            }
            // Nothing of it was left: somebody went back to before it.
            self.store_undo_skip(id)?;
        }
    }

    /// Leaves out the next Undo step after the disk accepts the skip, if this project has a folder.
    pub fn skip_undo(&mut self, scope: UndoScope) -> Result<(), EditError> {
        if let Some(id) = self.next_undo(scope) {
            self.store_undo_skip(id)?;
        }
        Ok(())
    }

    /// Undoes single changes from the history window: one of mine, or all of one
    /// task of an agent that worked for me. What I have done on top of it myself
    /// goes with it; what somebody else has done makes it fail. Returns why something is not
    /// as it was before.
    pub fn undo_changes(&mut self, ids: &[ChangeId]) -> Result<Vec<String>, EditError> {
        self.undo_selected(ids, UndoBy::History, |_| Ok(()))
            .map(reasons)
    }

    /// A live parameter edit saves the whole plug-in state. Recover its slot
    /// from the saved change even after the original connection has closed.
    pub fn parameter_slot(&self, id: ChangeId) -> Option<SlotId> {
        let change = &self.history.step(id)?.change;
        match change.writes.as_slice() {
            [write]
                if write.field == Field::STATE
                    && matches!(change.kind, ChangeKind::Edit | ChangeKind::Plugin) =>
            {
                Some(SlotId(write.object))
            }
            _ => None,
        }
    }

    /// Undo only the requested task. A later task of the same agent could
    /// have overwritten a person's intervening edit. It must go first.
    pub fn undo_agent_changes(
        &mut self,
        ids: &[ChangeId],
        agent: crate::Agent,
        task: u64,
    ) -> Result<(), EditError> {
        self.undo_agent_changes_checked(ids, agent, &[task], |_| Ok(()))
            .map(drop)
    }

    /// Run the session's restrictions on the settled draft, before saving it.
    pub fn undo_agent_changes_checked(
        &mut self,
        ids: &[ChangeId],
        agent: crate::Agent,
        tasks: &[u64],
        check: impl FnOnce(&Project) -> Result<(), EditError>,
    ) -> Result<LeftOut, EditError> {
        self.set_agent(Some(agent));
        let result = self.undo_selected(ids, UndoBy::Agent(tasks), check);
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
                UndoBy::Agent(tasks) => author.agent.as_ref().is_some_and(|a| {
                    tasks.contains(&a.task)
                        && self.agent.as_ref().is_some_and(|who| who.name == a.name)
                }),
            }
    }

    fn undo_selected(
        &mut self,
        ids: &[ChangeId],
        by: UndoBy,
        check: impl FnOnce(&Project) -> Result<(), EditError>,
    ) -> Result<LeftOut, EditError> {
        let (ids, label) = self.selected(ids, by)?;
        self.undo_steps(&ids, &label, by, &HashSet::new(), check)
    }

    /// The steps, newest first, and the label of their undo.
    fn selected(&self, ids: &[ChangeId], by: UndoBy) -> Result<(Vec<ChangeId>, String), EditError> {
        let mine = |id: &ChangeId| self.can_undo(*id, by);
        if ids.is_empty() || !ids.iter().all(mine) {
            return Err(EditError::Impossible(
                "only your own changes can be undone; use “Go Back to Here” to undo those of others",
            ));
        }
        let mut ids = ids.to_vec();
        ids.sort_unstable_by(|a, b| b.cmp(a));
        let step = self.history.step(ids[0]);
        let label = step.map_or("", |s| s.change.label.as_str());
        let label = match by {
            UndoBy::Agent(_) if !self.history.undone_by(ids[0]).is_empty() => {
                format!("Redo {}", label.strip_prefix("Undo ").unwrap_or(label))
            }
            UndoBy::Agent(tasks) if tasks.len() > 1 => {
                let label = format!("{} steps", tasks.len());
                format!("Undo {label}")
            }
            _ => format!("Undo {label}"),
        };
        Ok((ids, label))
    }

    /// Does again what was undone last, exactly. Returns its label.
    pub fn redo(&mut self, scope: UndoScope) -> Result<String, EditError> {
        loop {
            let next = self.history.next_redo(scope);
            let undo = next.ok_or(EditError::NothingToRedo)?.0.change.id;
            let label = match self.apart(&[undo]) {
                Some(apart) => {
                    let there = apart.there(undo);
                    self.undo_apart(&apart, |copy| copy.redo_step(there), unchecked)?
                }
                None => self.redo_step(undo)?,
            };
            if !self.history.redo.contains(&undo) {
                return Ok(label);
            }
            self.history.redo.retain(|other| *other != undo);
        }
    }

    fn redo_step(&mut self, undo: ChangeId) -> Result<String, EditError> {
        let undone = self.history.undone_by(undo).to_vec();
        let newest = undone.first().and_then(|id| self.history.step(*id));
        let label = newest.map(|step| step.change.label.clone());
        let label = label.unwrap_or_default();
        let step = self.history.step(undo).ok_or(EditError::NothingToRedo)?;
        let values = self.redo_values(step);
        let by = if undone.iter().any(|id| self.is_my_agent(*id)) {
            UndoBy::History
        } else {
            UndoBy::Keyboard
        };
        self.edit(ChangeKind::Redo(undo), &format!("Redo {label}"), |editor| {
            for id in &undone {
                editor.check_untouched(*id, by, true, &HashSet::new())?;
            }
            let chords = editor.project.chords().to_vec();
            let first = undone.first().copied().unwrap_or(undo);
            editor.restore(first, &[undo], values, &HashSet::new(), by, true)?;
            let oldest = undone.iter().copied().min().unwrap_or(undo);
            editor.check_later_chords(&chords, oldest, by, Some(undo))
        })?;
        Ok(label)
    }

    fn redo_values(&self, step: &Step) -> Vec<Restored> {
        let mut values = Vec::new();
        for (write, before) in step.change.writes.iter().zip(&step.before) {
            let object = write.object;
            // The other member may have undone the first of two simultaneous
            // additions since we gave the membership back to them.
            if matches!(write.value, Value::Birth(Birth::Membership { .. }))
                && self.document.record(object).is_some_and(Record::is_deleted)
            {
                values.push(Restored::new(object, Field::DELETED, None));
            }
            values.push(Restored::new(object, write.field, before.as_ref()));
        }
        values
    }

    /// A region can have come back and gone along with its section, and its loop. If its place is
    /// one from before now, its loop ends as far from there as it did.
    fn leave_loops(&mut self, values: &[Restored]) {
        let has_loop: HashSet<_> = { values.iter() }
            .filter(|v| v.field == Field::LOOP)
            .map(|v| v.object)
            .collect();
        let places = values.iter().filter(|v| v.field == Field::PLACEMENT);
        for object in places.map(|v| v.object).filter(|o| !has_loop.contains(o)) {
            let entry = |field| self.document.entry(object, field);
            if let Some(place) = entry(Field::PLACEMENT)
                && let Some(end) = entry(Field::LOOP)
                && let Value::Placement(now) = &place.value
                && let Value::Loop(crate::Loop::Until(until)) = end.value
                && place.stamp == end.stamp
                && place.stamp != place.origin
                && let Some(step) = self.history.step(place.origin)
                && let mut writes = step.change.writes.iter()
                && let Some(was) =
                    writes.find(|w| (w.object, w.field) == (object, Field::PLACEMENT))
                && let Value::Placement(was) = &was.value
            {
                let until = Value::Loop(crate::Loop::Until(until - (now.at - was.at)));
                let origin = end.origin;
                self.put_from(object, Field::LOOP, until, Some(origin));
            }
        }
    }

    /// An agent redoes by undoing its undo, so the same must be true as for any undo.
    fn redo_for_agent(
        &mut self,
        undo: ChangeId,
        label: &str,
        by: UndoBy,
        check: impl FnOnce(&Project) -> Result<(), EditError>,
    ) -> Result<(), EditError> {
        let step = self.history.step(undo).ok_or(EditError::NothingToRedo)?;
        let values = self.redo_values(step);
        self.edit(ChangeKind::Redo(undo), label, |editor| {
            editor.check_untouched(undo, by, false, &HashSet::new())?;
            let before = editor.keep_project();
            editor.restore(undo, &[undo], values, &HashSet::new(), by, false)?;
            editor.check_later_music(&before, undo, by)?;
            check(&editor.project)
        })
    }

    /// `ids` are sorted, newest first. What they wrote to the objects in `keep` stays.
    fn undo_steps(
        &mut self,
        ids: &[ChangeId],
        label: &str,
        by: UndoBy,
        keep: &Mask,
        check: impl FnOnce(&Project) -> Result<(), EditError>,
    ) -> Result<LeftOut, EditError> {
        if let Some(apart) = self.apart(ids) {
            let there = self.there(&apart, ids);
            let undo = |copy: &mut Self| copy.undo_steps(&there, label, by, keep, unchecked);
            return self.undo_apart(&apart, undo, check);
        }
        // A redo receipt names the edits that were reactivated. Check the
        // ownership of the receipt first (selected), then of the original steps.
        if matches!(by, UndoBy::Agent(_))
            && let [receipt] = ids
            && let Some(step) = self.history.step(*receipt)
            && let ChangeKind::Redo(undo) = step.change.kind
        {
            let original = self.history.undone_by(undo).to_vec();
            let tasks: Vec<_> = original
                .iter()
                .filter_map(|id| Some(self.history.step(*id)?.change.author.agent.as_ref()?.task))
                .collect();
            let by = UndoBy::Agent(&tasks);
            let (original, mut label) = self.selected(&original, by)?;
            let mut skip = keep.clone();
            for id in &original {
                let Some(edit) = self.history.step(*id) else {
                    return Err(EditError::NothingToUndo);
                };
                // The redo only brought back what the edit had made.
                let mut made = edit.born();
                made.retain(|id| keep.contains(&(*id, Field::DELETED)));
                let writes = edit.change.writes.iter().map(|w| (w.object, w.field));
                skip.extend(writes.filter(|(id, _)| made.contains(id)));
                if matches!(edit.change.kind, ChangeKind::Redo(_) | ChangeKind::Undo(_)) {
                    return Err(EditError::NothingToUndo);
                }
                if self.history.undone().parts.contains_key(id) {
                    let covered = self.history.covered(*id, &step.change);
                    let all = edit.change.writes.iter().map(|w| (w.object, w.field));
                    skip.extend(all.filter(|key| !covered.contains(key)));
                }
            }
            if !skip.is_empty() {
                label = label.replacen("Undo ", "Undo Part of ", 1);
            }
            return self.undo_steps(&original, &label, by, &skip, check);
        }
        let is_undo = |id: &ChangeId| !self.history.undone_by(*id).is_empty();
        if matches!(by, UndoBy::Agent(_)) && ids.iter().any(is_undo) {
            return match ids {
                [undo] if keep.is_empty() => self
                    .redo_for_agent(*undo, label, by, check)
                    .map(|()| Vec::new()),
                _ => Err(EditError::Impossible(
                    "Give the step of an undo alone to redo it in full.",
                )),
            };
        }
        if ids.iter().any(|id| {
            self.history
                .step(*id)
                .is_some_and(|s| matches!(s.change.kind, ChangeKind::Redo(_)))
        }) {
            return Err(EditError::Impossible(
                "Give a redo receipt alone, or list the original steps.",
            ));
        }
        let undone = self.history.undone();
        let result = self.edit(ChangeKind::Undo(ids.to_vec()), label, |editor| {
            let chords = editor.project.chords().to_vec();
            let (mut notices, mut gone_steps) = (LeftOut::new(), Vec::new());
            let mut came_back = HashSet::new();
            for id in ids {
                let mut skip = keep.clone();
                if let Some(parts) = undone.parts.get(id) {
                    skip.extend(parts);
                }
                let keep = &skip;
                if undone.whole.contains(id) {
                    continue;
                }
                gone_steps.push(*id);
                // After the newer ones, which can cover what somebody else wrote in between.
                editor.check_untouched(*id, by, false, keep)?;
                let before = matches!(by, UndoBy::Agent(_)).then(|| editor.keep_project());
                let Some(step) = editor.history.step(*id) else {
                    continue;
                };
                let mut born = step.born();
                let mut earlier = editor.history.replacements(step, &undone);
                // Somebody else did the same at the same time. What they made stays.
                let mut made_by_others = HashSet::new();
                for (write, before) in step.change.writes.iter().zip(&step.before) {
                    let birth = (write.object, Field::BIRTH);
                    if write.object.is_of_same_edit()
                        && write.field == Field::BIRTH
                        && (before.is_some() || earlier.contains_key(&birth))
                    {
                        born.remove(&write.object);
                        made_by_others.insert(write.object);
                    }
                }
                // And what it plays: somebody may have cut a part off it since.
                let played: HashSet<_> = (step.change.writes.iter())
                    .filter(|w| made_by_others.contains(&w.object))
                    .filter_map(|w| match w.value {
                        Value::Object(source) if w.field == Field::SOURCE => Some(source),
                        _ => None,
                    })
                    .collect();
                born.retain(|object| {
                    let mut whole = editor.part_of(*object);
                    !keep.contains(&(*object, Field::BIRTH)) && !whole.any(|o| played.contains(&o))
                });
                // When the folder itself goes away, restore the original recording.
                // A concurrent take may have been deleted in the meantime.
                earlier.retain(|(object, field), _| {
                    !matches!(*field, Field::TAKE | Field::SOURCE)
                        || editor
                            .project
                            .clip(ClipId(*object))
                            .and_then(|c| c.chosen)
                            .is_none_or(|c| !born.contains(&c.folder.0))
                });
                let deletes = step.change.writes.iter().filter(|w| w.deletes());
                let gone = deletes
                    .map(|w| w.object)
                    .filter(|id| editor.is_deleted(*id));
                let gone = gone.filter(|id| !born.contains(id)).collect();
                let others = editor.history.other_deletes(*id, &gone, &undone);
                let mut shared = Vec::new();
                let mut deleted = Vec::new();
                let values = (step.change.writes.iter().zip(&step.before))
                    .filter_map(|(write, before)| {
                        let object = write.object;
                        if keep.contains(&(object, write.field)) {
                            return None;
                        }
                        let is_pitch = matches!(write.value, Value::Birth(Birth::PitchNote { .. }));
                        let before = before
                            .as_ref()
                            .into_iter()
                            .chain(earlier.get(&(object, write.field)))
                            .max_by_key(|entry| entry.stamp);
                        let membership =
                            matches!(write.value, Value::Birth(Birth::Membership { .. }));
                        // A redo can revive simultaneous group membership after
                        // its other author has taken their addition back.
                        let before = before.filter(|e| {
                            !membership || !undone.includes(e.origin, (object, Field::BIRTH))
                        });
                        let is_shared = object.is_of_same_edit() || membership;
                        if write.field == Field::BIRTH
                            && (is_pitch || is_shared && before.is_some())
                        {
                            let now = editor.document.entry(object, Field::BIRTH)?;
                            return (now.origin == *id && before.is_some())
                                .then(|| Restored::new(object, Field::BIRTH, before));
                        }
                        if write.field == Field::BIRTH {
                            return born.contains(&object).then_some(Restored {
                                object,
                                field: Field::DELETED,
                                value: Value::Flag(true),
                                origin: *id,
                                stamp: *id,
                            });
                        }
                        // If the value is older than this step, somebody has
                        // taken it back already.
                        let now = editor.document.entry(object, write.field)?;
                        if write.deletes()
                            && now.value == Value::Flag(true)
                            && !born.contains(&object)
                        {
                            if let Some(&other) = others.get(&object) {
                                shared.push((object, other));
                                // Leave a receipt even for Cmd-Z when their delete already won.
                                let origin = if now.origin == other {
                                    ChangeId::NOBODY
                                } else {
                                    other
                                };
                                return Some(Restored {
                                    object,
                                    field: Field::DELETED,
                                    value: Value::Flag(true),
                                    origin,
                                    stamp: now.stamp,
                                });
                            }
                            if now.origin == *id || now.origin == ChangeId::NOBODY {
                                deleted.push((object, Field::DELETED));
                            }
                            return Some(Restored::new(
                                object,
                                Field::DELETED,
                                before.filter(|e| e.value != Value::Flag(true)),
                            ));
                        }
                        // Somebody else had deleted it, too, but it has been brought back
                        // since. To undo a deletion never deletes.
                        let is_gone = |value: &Value| *value == Value::Flag(true);
                        if write.deletes()
                            && before.is_some_and(|entry| is_gone(&entry.value))
                            && !is_gone(&now.value)
                        {
                            return None;
                        }
                        let restored = matches!(step.change.kind, ChangeKind::GoBack(_))
                            && write.origin == Some(now.origin);
                        if born.contains(&object) || now.origin < *id && !restored {
                            return None;
                        }
                        if object.as_signature().is_some()
                            && before.is_some_and(|entry| entry.value != Value::Unset)
                        {
                            deleted.push((object, write.field));
                        }
                        Some(Restored::new(object, write.field, before))
                    })
                    .collect::<Vec<_>>();
                if matches!(by, UndoBy::History) {
                    editor.check_intervening_writes(*id, &values, &undone)?;
                }
                // What came back with a newer step and goes back further with this one.
                let is_place = |v: &&Restored| matches!(v.field, Field::PLACEMENT | Field::START);
                let again = values.iter().filter(is_place).map(|v| (v.object, v.field));
                let again: Vec<_> = again.filter(|(id, _)| came_back.contains(id)).collect();
                // A track takes its regions along and brings them back without writing to them.
                let is_track = |id: &ObjectId| matches!(editor.birth(*id), Some(Birth::Track(_)));
                let tracks = deleted.iter().map(|(object, _)| *object).filter(is_track);
                let tracks: HashSet<_> = tracks.collect();
                if !tracks.is_empty() {
                    let place = |clip: &ClipId| editor.document.value(clip.0, Field::PLACEMENT);
                    let is_on_one = |clip: &&ClipId| match place(clip) {
                        Value::Placement(place) => tracks.contains(&place.track.0),
                        _ => false,
                    };
                    let regions = editor.project.hidden.iter().filter(is_on_one);
                    deleted.extend(regions.map(|clip| (clip.0, Field::DELETED)));
                }
                came_back.extend(deleted.iter().map(|(object, _)| *object));
                deleted.extend(again);
                for (object, other) in shared {
                    let why = editor.blocked(Some(other), "has also deleted it".into());
                    if let EditError::UndoBlocked { who, what, .. } = why {
                        let thing = editor.things([(object, Field::DELETED)]);
                        notices.push((thing, format!("{who} {what}")));
                    }
                }
                editor.restore(*id, &gone_steps, values, &born, by, false)?;
                editor.restore_places(*id, &gone_steps, deleted, &mut notices);
                if let Some(before) = before {
                    editor.check_result(*id, ids, keep, by, &mut notices)?;
                    editor.check_later_music(&before, *id, by)?;
                    if *before == editor.project
                        && notices.is_empty()
                        && let Some(step) = editor.history.step(*id)
                    {
                        let writes = step
                            .change
                            .writes
                            .iter()
                            .filter(|w| !keep.contains(&(w.object, w.field)));
                        let mut objects = Vec::new();
                        let mut winner = None;
                        for w in writes {
                            objects.push((w.object, w.field));
                            if let Some(e) = editor.document.entry(w.object, w.field)
                                && e.stamp > *id
                                && !ids.contains(&e.stamp)
                                && editor.history.contains(e.stamp)
                            {
                                winner = Some(e.stamp);
                            }
                        }
                        if !objects.is_empty() {
                            let reason = match editor
                                .blocked(winner, "already replaced this edit".into())
                            {
                                EditError::UndoBlocked { who, what, .. } if winner.is_some() => {
                                    format!("{who} {what}")
                                }
                                _ => "This part was already absent from the song.".to_owned(),
                            };
                            notices.push((editor.things(objects), reason));
                        }
                    }
                }
            }
            if let Some(oldest) = gone_steps.iter().copied().min() {
                editor.check_later_chords(&chords, oldest, by, None)?;
            }
            check(&editor.project)?;
            Ok(notices)
        });
        match result {
            Err(EditError::UndoBlocked {
                label,
                who,
                mut what,
                blocking: Some(other),
            }) if ids.contains(&other) => {
                if matches!(by, UndoBy::Agent(_)) {
                    what.push_str(". This edit blocks the combined undo.");
                    return Err(EditError::UndoBlocked {
                        label,
                        who,
                        what,
                        blocking: Some(other),
                    });
                }
                let why = "The song still uses part of this step. Undo the related edits together.";
                // The error puts the two together again.
                let (who, what) = why.split_once(' ').unwrap_or((why, ""));
                Err(EditError::UndoBlocked {
                    label: label.to_owned(),
                    who: who.to_owned(),
                    what: what.to_owned(),
                    blocking: None,
                })
            }
            result => result,
        }
    }

    /// Writes the values, unless somebody's clip would lose its track or its
    /// notes. `born` are the objects that go away with it, and `gone` the steps whose writes
    /// these values replace.
    fn restore(
        &mut self,
        id: ChangeId,
        gone: &[ChangeId],
        values: Vec<Restored>,
        born: &HashSet<ObjectId>,
        by: UndoBy,
        redo: bool,
    ) -> Result<(), EditError> {
        let takes = self.note_windows().filter(|(c, _)| c.chosen.is_some());
        let takes: Vec<_> = { takes }
            .map(|(c, source)| (c.id, source, c.source_start..c.source_end))
            .collect();
        let visible: Vec<_> = self.project.clips().map(|c| (c.id, c.track)).collect();
        let used = self.takes_in_comps(born);
        let hiding: HashSet<_> = values
            .iter()
            .filter(|v| v.field == Field::DELETED && v.value == Value::Flag(true))
            .map(|v| v.object)
            .collect();
        let placed: Vec<_> = (values.iter())
            .filter(|v| matches!(v.field, Field::DELETED | Field::PLACEMENT | Field::SOURCE))
            .map(|value| ClipId(value.object))
            .collect();
        let sections = values
            .iter()
            .any(|v| self.is_section(v.object))
            .then(|| self.project.song_sections().to_vec());
        self.leave_loops(&values);
        for value in values {
            self.put_from(value.object, value.field, value.value, Some(value.origin));
        }
        self.settle();
        if let Some(old) = sections {
            self.follow_restored(id, gone, &old);
        }

        // What somebody has added to a take that no region has any more would be gone.
        let mut shown = HashMap::<_, Vec<_>>::new();
        for (clip, source) in self.note_windows().filter(|_| !takes.is_empty()) {
            shown.entry(source).or_default().push(clip);
        }
        for (clip, source, part) in takes {
            let shown = shown.get(&source).map_or(&[][..], Vec::as_slice);
            if shown.iter().any(|c| c.id == clip) {
                continue;
            }
            let part = match shown {
                [] => crate::Ticks::MIN..crate::Ticks::MAX,
                _ => part,
            };
            let shown: Vec<_> = { shown.iter() }
                .map(|c| c.source_start..c.source_end)
                .collect();
            let mut lost = self.music_only_in(source, &part, &shown).into_iter();
            lost.try_for_each(|object| self.check_all(object, id, by, redo))?;
        }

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
                return Err(self.blocked(placement.map(|p| p.origin), what));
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
            // Also if a comp has played it instead of a take that is gone.
            let entry = self.document.entry(clip.id.0, Field::SOURCE);
            let written = entry.map(|entry| &entry.value);
            let is_born = |id: &ObjectId| born.contains(id);
            if is_born(&clip.source.0) || matches!(written, Some(Value::Object(id)) if is_born(id))
            {
                let music = match clip.kind {
                    TrackKind::Audio => "recording",
                    _ => "notes",
                };
                let what = format!("uses its {music} in {}", self.describe(clip.id.0));
                return Err(self.blocked(entry.map(|e| e.origin), what));
            }
        }
        // A punch-in keeps the previous recording as a take, even when no
        // region plays it directly any more.
        for take in self.project.members.values().flat_map(|m| &m.takes) {
            if let Some(record) = self.document.record(take.0)
                && !record.is_deleted()
                && let Some(entry) = entry_of_take(record)
                && let Value::Object(source) = entry.value
                && born.contains(&source)
            {
                let music = match self.birth(source) {
                    Some(Birth::Midi { .. }) => "notes",
                    _ => "recording",
                };
                let what = format!("uses its {music} in {}", self.describe(take.0));
                return Err(self.blocked(Some(entry.origin), what));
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
                return Err(self.blocked(
                    self.document.entry(clip.0, Field::SOURCE).map(|e| e.origin),
                    what,
                ));
            }
        }
        // To redo is to take an undo back. What counts is the step that had been undone, or the
        // oldest of them, because the undo can have shown the region again.
        let made = gone.iter().flat_map(|id| self.history.undone_by(*id)).min();
        let made = made.copied().unwrap_or(id);
        let mut lost = placed;
        lost.retain(|clip| {
            let is_clip = self.birth(clip.0) == Some(&Birth::Clip);
            is_clip && !is_deleted(*clip) && self.project.clip(*clip).is_none()
        });
        // Go Back also writes to regions that nobody has seen since their track went.
        let mut hidden = self.hidden_at(&lost, made, false);
        // It can also have hidden one itself, as in the song that it went back to.
        let undone = gone.iter().flat_map(|id| self.history.undone_by(*id));
        let mut undone: Vec<_> = undone.copied().collect();
        undone.sort_unstable();
        let mut left = lost.clone();
        for step in undone.iter().rev().filter_map(|id| self.history.step(*id)) {
            let written: HashSet<_> = step.change.writes.iter().map(|w| w.object).collect();
            let of_it: Vec<_> = left.extract_if(.., |c| written.contains(&c.0)).collect();
            hidden.extend(self.hidden_at(&of_it, step.change.id, true));
        }
        for clip in lost {
            let track = match self.document.value(clip.0, Field::PLACEMENT) {
                Value::Placement(placement) => placement.track.0,
                _ => clip.0,
            };
            if !hiding.contains(&track) && !hidden.contains(&clip) {
                let what = format!("has deleted the track of {}", self.describe(clip.0));
                let who = self.document.entry(track, Field::DELETED).map(|e| e.origin);
                return Err(self.blocked(who, what));
            }
        }
        Ok(())
    }

    /// What steps after `first` wrote, without what is undone and what may go with it.
    fn later_writes(&self, first: ChangeId, by: UndoBy) -> LaterWrites {
        let mut later = LaterWrites::default();
        let undone = self.history.undone();
        for step in self.history.in_order() {
            let id = step.change.id;
            if matches!(step.change.kind, ChangeKind::Undo(_) | ChangeKind::Redo(_))
                || !self.later_work(id, first, by)
            {
                continue;
            }
            for w in &step.change.writes {
                if undone.includes(id, (w.object, w.field)) {
                    continue;
                }
                later.objects.insert(w.object, id);
                if w.field == Field::KEY_SIGNATURE {
                    later.keys.insert(w.object);
                }
                match self.birth(w.object) {
                    Some(Birth::Track(_) | Birth::Slot(_)) => {
                        later.links.insert((w.object, w.field), id);
                    }
                    Some(Birth::Clip) if matches!(w.field, Field::BIRTH | Field::SOURCE) => {
                        later.placed.insert(ClipId(w.object));
                    }
                    // The level belongs to the bus that was receiving this send when the level
                    // was written. For a ride see `check_later_music`.
                    Some(Birth::Send { .. }) => {
                        later.links.insert((w.object, Field::SEND_TO), id);
                    }
                    Some(Birth::Control { source, kind, .. }) => {
                        later.lanes.insert((*source, *kind), id);
                    }
                    Some(Birth::FlexMarker { source, .. }) => {
                        later.hits.insert(*source, id);
                    }
                    Some(Birth::PitchNote { source, .. }) => {
                        later.shaped.insert(source.0, id);
                    }
                    Some(Birth::CompPart { comp, .. }) => {
                        if let Some(folder) = folder_of(comp.0, &self.document) {
                            later.shaped.insert(folder.0, id);
                        }
                    }
                    Some(Birth::Point { of, .. }) => {
                        later.curves.insert(*of, id);
                    }
                    _ if w.object == ObjectId::PROJECT
                        && matches!(w.field, Field::BPM | Field::BEND) =>
                    {
                        later.curves.insert(Automated::Tempo, id);
                    }
                    _ => {}
                }
            }
        }
        later
    }

    /// The rule for the undo of an agent: what later steps wrote is still there and sounds
    /// as it did `before`. The table protects single fields. But a ramp, a repeat, another
    /// region on top or a bus decides how they sound, so compare the two projects there.
    fn check_later_music(
        &self,
        before: &Project,
        first: ChangeId,
        by: UndoBy,
    ) -> Result<(), EditError> {
        let mut later = self.later_writes(first, by);
        // Restoring a track also reveals the edits that arrived while it
        // was hidden. Their first audible placement is the intended result.
        if !self.history.undone_by(first).is_empty() {
            for c in self
                .project
                .clips()
                .filter(|c| before.track(c.track).is_none())
            {
                later.objects.remove(&c.id.0);
                for n in self.project.notes(c.source).iter() {
                    later.objects.remove(&n.id.0);
                }
                later.lanes.retain(|(source, _), _| *source != c.source);
            }
        }
        if later.objects.is_empty() {
            return Ok(());
        }
        let after = &self.project;
        // Sections move the curves of a deleted track along. Nobody has heard them since, so
        // they come back with it, wherever they are now.
        later.curves.retain(|of, _| {
            let track = after.track_of(*of);
            let is_back = |id| before.track(id).is_none() && after.track(id).is_some();
            !track.is_some_and(is_back) || before.points.get(of) != after.points.get(of)
        });
        for (of, who) in &later.curves {
            if let Automated::Level(send) = of {
                let link = later.links.entry((send.0, Field::SEND_TO)).or_insert(*who);
                *link = (*link).max(*who);
            }
        }
        self.check_destinations(before, &later, first)?;
        self.check_curves(before, &later)?;
        self.check_chords(before, &later)?;
        // An undo can restore an alias as well as remove one. A new
        // occurrence of a later note changes the music in either direction.
        self.check_regions(before, after, &later)?;
        self.check_regions(after, before, &later)?;
        self.check_recordings(before, &later)?;
        self.check_routes(before, &later.links)
    }

    fn check_curves(&self, before: &Project, later: &LaterWrites) -> Result<(), EditError> {
        let after = &self.project;
        for (of, who) in &later.curves {
            if !same_curve(before, after, *of, |point| {
                later.objects.contains_key(&point)
            }) {
                let curve = match of {
                    Automated::Tempo => "tempo",
                    _ => "automation",
                };
                return Err(self.blocked(Some(*who), format!("has edited the {curve} curve")));
            }
        }
        for (&(source, kind), who) in &later.lanes {
            let lane = |p: &Project| {
                let events = p.controls(source);
                let events = events.iter().filter(|c| c.kind == kind).copied();
                // A plug-in is addressed by its place among those of the same kind.
                let clips = p.clips().filter(|c| c.source == source);
                let clips = clips.map(|c| (c.clone(), p.resolve_parameter(c.track, kind)));
                (events.collect::<Vec<_>>(), clips.collect::<Vec<_>>())
            };
            if lane(before) != lane(after) {
                return Err(self.blocked(Some(*who), "has edited the controller lane".into()));
            }
        }
        Ok(())
    }

    /// What comes back can cut a later chord, or hide it.
    fn check_chords(&self, before: &Project, later: &LaterWrites) -> Result<(), EditError> {
        let after: HashMap<_, _> = self.project.chords().iter().map(|c| (c.id, c)).collect();
        for chord in before.chords() {
            if let Some(&who) = later.objects.get(&chord.id.0)
                && after.get(&chord.id) != Some(&chord)
            {
                let what = format!("has written {}", self.describe(chord.id.0));
                return Err(self.blocked(Some(who), what));
            }
        }
        Ok(())
    }

    /// A chord that comes back must not cut or hide one that somebody else has added since the
    /// step `first`, or since it was undone by `redo`.
    fn check_later_chords(
        &self,
        before: &[ChordSpan],
        first: ChangeId,
        by: UndoBy,
        redo: Option<ChangeId>,
    ) -> Result<(), EditError> {
        let after: HashMap<_, _> = self.project.chords().iter().map(|c| (c.id, c)).collect();
        for chord in before {
            let shown = after.get(&chord.id);
            if shown.is_some_and(|now| now.length >= chord.length) {
                continue;
            }
            let Some(birth) = self.document.entry(chord.id.0, Field::BIRTH) else {
                continue;
            };
            let is_later = self.later_work(birth.origin, first, by)
                || self.has_come_since(birth.origin, redo.unwrap_or(first), by, redo.is_some());
            // The step may give the chord its own edges back.
            if is_later && !self.has_just_written(chord.id.0) {
                let what = format!("has changed {} since", self.describe(chord.id.0));
                return Err(self.blocked(Some(birth.origin), what));
            }
        }
        Ok(())
    }

    /// Regions of `before` that later steps wrote, and later notes in any region.
    fn check_regions(
        &self,
        before: &Project,
        after: &Project,
        later: &LaterWrites,
    ) -> Result<(), EditError> {
        for clip in before.clips() {
            let now = after.clip(clip.id);
            let old_notes = before.notes(clip.source);
            let notes = after.notes(clip.source);
            let changed = !now.is_some_and(|now| same_region(clip, now));
            let events =
                old_notes != notes || before.controls(clip.source) != after.controls(clip.source);
            if !changed && !events {
                continue;
            }
            let conflict = |who| {
                self.blocked(
                    Some(who),
                    format!("has edited {}", self.describe(clip.id.0)),
                )
            };
            // A new alias includes the music it places. A trim of an
            // existing region only writes its edge, not every note inside.
            if (changed || later.placed.contains(&clip.id))
                && let Some(&who) = later.objects.get(&clip.id.0)
            {
                return Err(conflict(who));
            }
            let lookup: HashMap<_, _> = match old_notes != notes {
                true => notes.iter().map(|n| (n.id, n)).collect(),
                false => HashMap::new(),
            };
            for note in old_notes.iter() {
                let Some(&who) = later.objects.get(&note.id.0) else {
                    continue;
                };
                let same_note = old_notes == notes || lookup.get(&note.id) == Some(&note);
                let same_place = !changed
                    || now.is_some_and(|c| {
                        (c.source, c.track, c.sound_from, c.muted)
                            == (clip.source, clip.track, clip.sound_from, clip.muted)
                            && note_passes(clip, note).eq(note_passes(c, note))
                    });
                if !same_note || !same_place {
                    return Err(conflict(who));
                }
            }
        }
        Ok(())
    }

    /// Recordings that later steps placed, or whose hits, pitch or comp they edited: every
    /// repeat must be heard as before, and no other region may lie on top.
    fn check_recordings(&self, before: &Project, later: &LaterWrites) -> Result<(), EditError> {
        let after = &self.project;
        // In another tempo a recording covers other beats. That is meant, and it
        // stays where it was put. Only hits leave the beats they were moved to.
        let retimed = before.tempo != after.tempo;
        let who = |p: &Project, c: &crate::Clip| {
            let sources: Vec<_> = p.sections(c).iter().map(|s| s.source).collect();
            let hits = sources.iter().filter_map(|s| later.hits.get(s)).max();
            if retimed {
                return hits.filter(|_| !c.follow_tempo);
            }
            let folder = c.chosen.map(|chosen| chosen.folder.0);
            let music = sources.iter().map(|s| s.0).chain(folder);
            let shaped = music.filter_map(|id| later.shaped.get(&id)).max();
            hits.max(shaped).max(later.objects.get(&c.id.0))
        };
        let mut tracks = BTreeSet::new();
        for p in [before, after] {
            let clips = p.clips().filter(|c| c.kind == TrackKind::Audio);
            tracks.extend(clips.filter(|c| who(p, c).is_some()).map(|c| c.track));
        }
        for track in tracks {
            let heard = |p: &Project| p.heard_spans(track, |c| who(p, c).is_some());
            let (old, new) = (heard(before), heard(after));
            let same = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
            if let Some(span) = old.get(same).or(new.get(same)) {
                let who = [before, after]
                    .into_iter()
                    .find_map(|p| who(p, p.clip(span.clip)?));
                let what = format!("has edited {}", self.describe(span.clip.0));
                return Err(self.blocked(who.copied(), what));
            }
        }
        Ok(())
    }

    fn check_routes(
        &self,
        before: &Project,
        later: &BTreeMap<(ObjectId, Field), ChangeId>,
    ) -> Result<(), EditError> {
        let old = connections(before);
        let new = connections(&self.project);
        let deleted = |link: &Connection| {
            link.wanted
                .and_then(|id| later.get(&(id.0, Field::DELETED)))
        };
        let connected = later
            .iter()
            .filter(|((_, field), _)| {
                matches!(
                    *field,
                    Field::OUTPUT
                        | Field::INPUT
                        | Field::SIDE_CHAIN
                        | Field::SEND_TO
                        | Field::STACK
                )
            })
            .map(|(_, who)| who);
        let keys = old.keys().chain(new.keys()).collect::<BTreeSet<_>>();
        for key in keys {
            let (a, b) = (old.get(key), new.get(key));
            if a == b {
                continue;
            }
            // A later deletion also writes the fallback heard on the
            // surviving strip. Compare the chosen and resolved ends.
            let unavailable = |c: &&Connection| c.actual != c.wanted;
            // Its end is there, so a later connection would close a circle.
            let circular = |c: &&Connection| {
                unavailable(c) && c.wanted.is_some_and(|to| self.project.track(to).is_some())
            };
            let blocked = a
                .filter(unavailable)
                .and_then(deleted)
                .or_else(|| b.filter(unavailable).and_then(deleted))
                .or_else(|| later.get(key))
                .or_else(|| later.get(&(key.0, Field::BIRTH)))
                .or_else(|| b.filter(circular).and_then(|_| connected.clone().max()));
            if let Some(&who) = blocked {
                return Err(self.blocked(
                    Some(who),
                    format!("has changed the routing of {}", self.describe(key.0)),
                ));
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

    fn later_work(&self, origin: ChangeId, id: ChangeId, by: UndoBy) -> bool {
        origin > id && self.is_work_of_others(origin, by)
    }

    fn is_work_of_others(&self, origin: ChangeId, by: UndoBy) -> bool {
        let step = self.history.step(origin);
        !self.can_undo(origin, by)
            && !step.is_some_and(|step| step.change.kind == ChangeKind::Automatic)
    }

    /// Whether this is of somebody else and has come after a step that had brought something back,
    /// or after a step that is redone now. That can be older than the step.
    fn has_come_since(&self, origin: ChangeId, id: ChangeId, by: UndoBy, redo: bool) -> bool {
        let kind = self.history.step(id).map(|step| &step.change.kind);
        let place = |id| self.history.place(id);
        (redo || matches!(kind, Some(ChangeKind::Undo(_) | ChangeKind::GoBack(_))))
            && place(origin) > place(id)
            && self.is_work_of_others(origin, by)
    }

    /// Every region of notes with its source, and with those of its other takes.
    fn note_windows(&self) -> impl Iterator<Item = (&crate::Clip, SourceId)> {
        let clips = self.project.clips();
        let clips = clips.filter(|clip| clip.kind == TrackKind::Instrument);
        clips.flat_map(|clip| {
            self.project
                .sources_of(clip)
                .map(move |source| (clip, source))
        })
    }

    /// Fails if somebody else has changed something about this object since step `id`.
    fn check_all(
        &self,
        object: ObjectId,
        id: ChangeId,
        by: UndoBy,
        redo: bool,
    ) -> Result<(), EditError> {
        // To redo a join gives back what it had copied then. What has come since is not in it,
        // even if it is older.
        let has_come = |origin| self.has_come_since(origin, id, by, redo);
        // To undo Go Back takes away all that it had brought back.
        let step = self.history.step(id);
        let went_back = step.is_some_and(|it| matches!(it.change.kind, ChangeKind::GoBack(_)));
        let is_music = matches!(
            self.birth(object),
            Some(Birth::Clip | Birth::Note { .. } | Birth::Control { .. })
        );
        let record = self.document.record(object);
        let mut entries = record.into_iter().flat_map(Record::entries);
        entries.try_for_each(|(field, entry)| {
            let is_later = self.later_work(entry.origin, id, by)
                || (is_music || went_back) && has_come(entry.origin);
            match is_later {
                true => Err(self.changed_since(object, field, entry.origin)),
                false => Ok(()),
            }
        })
    }

    fn changed_since(&self, object: ObjectId, field: Field, origin: ChangeId) -> EditError {
        let what = format!("has changed {} since", self.describe_field(object, field));
        self.blocked(Some(origin), what)
    }

    fn check_intervening_writes(
        &self,
        id: ChangeId,
        values: &[Restored],
        undone: &Undone,
    ) -> Result<(), EditError> {
        let by = UndoBy::History;
        let fields: HashMap<_, _> = values
            .iter()
            .filter_map(|value| {
                let key = (value.object, value.field);
                let now = self.document.entry(key.0, key.1)?;
                // The value at either end may have been put back by Undo or Redo.
                let from = id.max(value.stamp);
                (from < now.stamp && id <= now.origin && self.can_undo(now.origin, by))
                    .then_some((key, (from, now.stamp)))
            })
            .collect();
        let Some(last) = fields.values().map(|&(_, now)| now).max() else {
            return Ok(());
        };
        let left = self.history.left_by_go_back(undone);
        let changes = self.history.steps.iter().map(|step| &step.change);
        let crossed = changes
            .filter(|change| {
                id < change.id
                    && change.id < last
                    && !undone.is_whole(change.id)
                    && !left.contains(&change.id)
                    && !self.history.taken_back.contains_key(&change.id)
                    && match change.kind {
                        ChangeKind::Undo(_) | ChangeKind::Automatic => false,
                        ChangeKind::Redo(_) => change.takes_back().is_none(),
                        _ => change.author.person != self.me,
                    }
            })
            .filter_map(|change| {
                change.writes.iter().find_map(|write| {
                    let key = (write.object, write.field);
                    let origin = match change.kind {
                        ChangeKind::Redo(_) => write.origin.unwrap_or(ChangeId::NOBODY),
                        _ => change.id,
                    };
                    let &(from, to) = fields.get(&key)?;
                    (from < change.id
                        && change.id < to
                        && self.history.contains(origin)
                        && self.is_work_of_others(origin, by)
                        && !undone.includes(origin, key))
                    .then_some((change.id, write, origin))
                })
            })
            .max_by_key(|(stamp, _, _)| *stamp);
        if let Some((_, write, other)) = crossed {
            return Err(self.changed_since(write.object, write.field, other));
        }
        Ok(())
    }

    /// Fails if somebody else has changed later what step `id` wrote, or
    /// something about the objects that it created or split.
    fn check_untouched(
        &self,
        id: ChangeId,
        by: UndoBy,
        redo: bool,
        keep: &Mask,
    ) -> Result<(), EditError> {
        let Some(step) = self.history.step(id) else {
            return Ok(());
        };
        let is_mine = |origin| self.can_undo(origin, by);
        let theirs = |origin| self.later_work(origin, id, by);
        let check = |object, field, entry: &Entry| match theirs(entry.origin) {
            true => Err(self.changed_since(object, field, entry.origin)),
            false => Ok(()),
        };
        let check_all = |object| self.check_all(object, id, by, redo);

        let mut born = step.born();
        born.retain(|object| !keep.contains(&(*object, Field::BIRTH)));
        let mut hides_regions = false;
        // Whoever has moved one half of a split clip did not mean the whole.
        let has_new_clips = born.iter().any(|o| self.birth(*o) == Some(&Birth::Clip));
        // Nor whoever has gone on with a region that has the music of others since.
        let joined = self.joined_into(&step.change, &step.before);
        let is_chord = |object| matches!(self.birth(object), Some(Birth::Chord { .. }));
        let has_new_chords = born.iter().copied().any(is_chord);
        // What others have done to something while it was away is in nobody's way when it
        // comes back.
        let back = match redo {
            true => std::mem::take(&mut born),
            false => HashSet::new(),
        };
        let chord_span = [Field::START, Field::LEFT, Field::RIGHT];
        for (write, before) in step.change.writes.iter().zip(&step.before) {
            let object = write.object;
            if keep.contains(&(object, write.field)) {
                continue;
            }
            // Notes that went ahead in steps of their own count as born here. With takes,
            // `restore` asks whether another region still has them.
            if !redo
                && write.field == Field::SOURCE
                && let Value::Object(source) = write.value
                && let Some(made) = self.creator(source)
                && self.history.prepared_for(made) == Some(id)
                && { self.project.clip(ClipId(object)) }.is_none_or(|c| c.chosen.is_none())
            {
                born.insert(source);
            }
            if matches!(write.value, Value::Birth(Birth::PitchNote { .. })) {
                // A second split shortens an existing part without setting
                // PITCH_PART again. Its controls now apply to a different span.
                if before.is_some() {
                    check_all(object)?;
                }
                continue;
            }
            let is_clip = || self.birth(object) == Some(&Birth::Clip);
            // A region restored by Go Back or Undo can have new work on it
            // just like one that was created in this step.
            let hides = if redo {
                write.value == Value::Flag(true)
            } else {
                before
                    .as_ref()
                    .is_some_and(|entry| entry.value == Value::Flag(true))
            };
            if write.field == Field::DELETED && hides {
                check_all(object)?;
                born.insert(object);
                hides_regions |= matches!(self.birth(object), Some(Birth::Track(_) | Birth::Clip));
            } else if back.contains(&object) {
                if let Some(entry) = self.document.entry(object, Field::DELETED) {
                    check(object, Field::DELETED, entry)?;
                }
            } else if born.contains(&object) {
                if write.field == Field::BIRTH {
                    check_all(object)?;
                }
            } else if has_new_clips && is_clip()
                || joined.contains(&object)
                || write.field == Field::PITCH_PART && write.value == Value::Flag(true)
            {
                // The same holds for the parts of a pitch note.
                check_all(object)?;
            } else if has_new_chords && chord_span.contains(&write.field) && is_chord(object) {
                for field in chord_span {
                    if let Some(entry) = self.document.entry(object, field) {
                        check(object, field, entry)?;
                    }
                }
            } else if let Some(entry) = self.document.entry(object, write.field) {
                if write.deletes()
                    && entry.value == Value::Flag(true)
                    && !redo
                    && !self
                        .history
                        .step(entry.origin)
                        .is_some_and(|s| matches!(s.change.kind, ChangeKind::GoBack(_)))
                {
                    continue;
                }
                check(object, write.field, entry)?;
            }
        }
        if hides_regions {
            // A new note belongs to the source. Deleting its last placement
            // would make it disappear even though the region itself is untouched.
            let mut hidden = HashMap::<_, Vec<_>>::new();
            let mut kept = HashMap::<_, Vec<_>>::new();
            // Where the edge of a region is then, if this step has moved it.
            let edge = |clip: ClipId, field, now, unset| {
                let mut writes = step.change.writes.iter().zip(&step.before);
                let moved = writes.find(|(w, _)| (w.object, w.field) == (clip.0, field));
                let value = moved.map(|(write, before)| match redo {
                    true => Some(&write.value),
                    false => before.as_ref().map(|entry| &entry.value),
                });
                match value {
                    None => now,
                    Some(Some(Value::Integer(tick))) => *tick,
                    Some(_) => unset,
                }
            };
            for clip in self.project.clips() {
                if born.contains(&clip.id.0) || born.contains(&clip.track.0) {
                    if born.contains(&clip.track.0)
                        && let Some(placed) = self.document.entry(clip.id.0, Field::PLACEMENT)
                        && (theirs(placed.origin)
                            || self.has_come_since(placed.origin, id, by, redo))
                    {
                        let what = format!("has put {} on that track", self.describe(clip.id.0));
                        return Err(self.blocked(Some(placed.origin), what));
                    }
                    check_all(clip.id.0)?;
                    let part = clip.source_start..clip.source_end;
                    hidden.entry(clip.source).or_default().push(part);
                } else {
                    let left = edge(clip.id, Field::LEFT, clip.source_start, 0);
                    let right = edge(clip.id, Field::RIGHT, clip.source_end, crate::Ticks::MAX);
                    kept.entry(clip.source).or_default().push(left..right);
                }
            }
            for (source, parts) in hidden {
                let Some(kept) = kept.get(&source) else {
                    born.insert(source.0);
                    continue;
                };
                let lost = |part| self.music_only_in(source, part, kept);
                let mut lost = parts.iter().flat_map(lost);
                lost.try_for_each(&check_all)?;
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
                        let mut sounds = self.project.sounds(slot.id);
                        sounds.try_for_each(|sound| check_all(sound.id.0))?;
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
                Some(Birth::Zone(_)) => {
                    let mut turns = self.project.turns_of(crate::ZoneId(object));
                    turns.try_for_each(|sound| check_all(sound.id.0))?;
                }
                Some(Birth::Slot(_)) => {
                    for sound in self.project.sounds(SlotId(object)) {
                        check_all(sound.id.0)?;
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
            if let Some(entry) = self.document.entry(track.id.0, Field::STACK)
                && entry.value == Value::Object(bus.0)
                && !born.contains(&track.id.0)
                && theirs(entry.origin)
            {
                return Err(self.blocked(
                    Some(entry.origin),
                    format!(
                        "moved {} into {}",
                        self.describe(track.id.0),
                        self.describe(bus.0)
                    ),
                ));
            }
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
        let selected = self.agent.is_some() && who.is_some_and(|id| self.is_undoing(id));
        let what = match self.agent.is_none() && who.is_some_and(|who| self.is_mine(who)) {
            // "You have", but "Anna has".
            true => what
                .replacen("has ", "have ", 1)
                .replacen("uses ", "use ", 1),
            false => what,
        };
        EditError::UndoBlocked {
            blocking: who,
            label: self.label_of_draft().to_owned(),
            who: match author {
                Some(Author { agent: Some(a), .. }) if selected => format!("Step {}", a.task),
                Some(author) => self.author_name(author),
                None => "Somebody".to_owned(),
            },
            what: match (&self.agent, author) {
                _ if selected => what,
                (None, _) => what,
                // Each person's steps are counted separately.
                (Some(_), Some(author)) if author.person != self.me => match &author.agent {
                    Some(agent) => format!(
                        "{what}. Only they can undo that ({} {}).",
                        self.person_name(author.person),
                        agent.task
                    ),
                    None => format!("{what}. Only they can undo that."),
                },
                (Some(_), Some(Author { agent: Some(a), .. })) if a.task == ANOTHER_ACTION => what,
                (Some(_), Some(Author { agent: Some(a), .. })) => {
                    format!("{what}. Undo step {} first.", a.task)
                }
                (Some(_), _) => format!("{what}. Undo that change first."),
            },
        }
    }

    /// The change that made something, and who did. Of what comes from a template, only who
    /// began the project is known, and when.
    pub(crate) fn making_of(&self, id: ObjectId) -> Option<(ChangeId, PersonId)> {
        let birth = self.document.record(id)?.entry(Field::BIRTH)?;
        let step = self.history.step(birth.origin);
        let step = step.or_else(|| self.history.step(birth.stamp));
        Some(step.map_or((birth.stamp, self.me), |step| {
            (step.change.id, step.change.author.person)
        }))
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
        let person = self.project.person(id).map(|p| p.name.as_str());
        // Whoever has come since this alternative began is only in Main.
        let name = person.or_else(|| self.alternatives.name_in_main(id));
        let name = name.filter(|name| !name.is_empty());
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

    /// As [`Self::describe`]. One object holds the time signature and the key of a time.
    pub(crate) fn describe_field(&self, object: ObjectId, field: Field) -> String {
        match object.as_signature() {
            Some(_) if field == Field::KEY_SIGNATURE => "the key signature".to_owned(),
            _ => self.describe(object),
        }
    }

    /// An object in words, for messages.
    pub(crate) fn describe(&self, object: ObjectId) -> String {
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
            Some(Birth::Point { of, .. }) if *of == Automated::Tempo => {
                return "the tempo".to_owned();
            }
            Some(Birth::Point { .. }) => return "the automation".to_owned(),
            Some(Birth::Version(_)) => "the version",
            Some(Birth::Print(_)) => "the render",
            Some(Birth::Chord { chord, .. }) => {
                let chord = match self.document.value(object, Field::CHORD) {
                    Value::Chord(value) => value,
                    _ => chord,
                };
                return format!("the chord “{chord}”");
            }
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

    /// The writes of one task, even after undo. Read placements as they
    /// were then, so a new alias never appears in an older step's report.
    pub fn history_writes(&self, ids: &[ChangeId]) -> BTreeMap<HistoryObject, HistoryWrites> {
        use HistoryObject as H;
        let mut changes = BTreeMap::<H, HistoryWrites>::new();
        let mut fields = BTreeMap::<ObjectId, BTreeSet<Field>>::new();
        for id in ids {
            if let Some(step) = self.history.step(*id) {
                for w in &step.change.writes {
                    // Said of what is new, in case somebody else has deleted the same.
                    if (w.field, &w.value) != (Field::DELETED, &Value::Flag(false)) {
                        fields.entry(w.object).or_default().insert(w.field);
                    }
                }
            }
        }
        let ids: BTreeSet<_> = ids.iter().copied().collect();
        let Some(&last) = ids.last() else {
            return changes;
        };
        // Keep only the values the report needs. As in projects_around, edits by others
        // between changes of this task count in both views.
        let mut at = Document::default();
        let mut knobs = HashMap::<ObjectId, BTreeMap<u16, KnobWrites<'_>>>::new();
        for step in self.history.steps.iter().filter(|s| s.change.id <= last) {
            let stamp = step.change.id;
            let own = ids.contains(&stamp);
            for w in &step.change.writes {
                if let Some(knob) = w.field.as_parameter()
                    && fields
                        .get(&w.object)
                        .is_some_and(|fields| fields.contains(&w.field))
                {
                    let found =
                        knobs
                            .entry(w.object)
                            .or_default()
                            .entry(knob)
                            .or_insert(KnobWrites {
                                latest: (stamp, w),
                                without_step: None,
                            });
                    if stamp >= found.latest.0 {
                        found.latest = (stamp, w);
                    }
                    if !own && found.without_step.is_none_or(|(id, _)| stamp >= id) {
                        found.without_step = Some((stamp, w));
                    }
                    continue;
                }
                if matches!(
                    w.field,
                    Field::SOURCE | Field::NOTES | Field::TAKE | Field::PLACEMENT | Field::DELETED
                ) || (matches!(
                    w.field,
                    Field::START | Field::BIRTH | Field::STRIP | Field::PRESET
                ) || Field::MACRO_NAMES.contains(&w.field))
                    && fields.contains_key(&w.object)
                {
                    at.write(
                        w.object,
                        w.field,
                        Entry {
                            value: w.value.clone(),
                            stamp,
                            origin: stamp,
                        },
                    );
                }
            }
        }
        // The regions that show a source or a take folder.
        let mut aliases = BTreeMap::<ObjectId, Vec<_>>::new();
        for (id, r) in at.objects() {
            let Value::Placement(p) = r.raw(Field::PLACEMENT) else {
                continue;
            };
            if r.is_deleted() && !fields.contains_key(&id)
                || at.record(p.track.0).is_some_and(Record::is_deleted)
            {
                continue;
            }
            let take = r.object(Field::TAKE);
            let folder = take.and_then(|take| folder_of(take, &self.document));
            let takes = folder.and_then(|folder| self.project.members.get(&folder));
            let takes = takes.into_iter().flat_map(|members| &members.takes);
            let mut shown: Vec<_> = takes
                .filter_map(|take| Some(source_of_take(at.record(take.0)?)?.0))
                .chain(folder.map(|folder| folder.0))
                .collect();
            // A simultaneous edit can give it other notes than those of its takes.
            let own = r.object(Field::SOURCE).filter(|id| !shown.contains(id));
            let is_midi = |id: &ObjectId| matches!(self.birth(*id), Some(Birth::Midi { .. }));
            shown.extend(own.filter(|id| folder.is_none() || is_midi(id)));
            for object in shown {
                let regions = aliases.entry(object).or_default();
                regions.push((ClipId(id), p.at - p.source_tick));
            }
        }
        for (id, mut written) in fields {
            let record = at.record(id);
            if let Some(record) = record
                && let Some(after) = slot_settings(SlotId(id), record)
            {
                let mut whole = BTreeSet::new();
                let knobs = knobs
                    .remove(&id)
                    .into_iter()
                    .flatten()
                    .map(|(knob, writes)| {
                        let (stamp, after) = writes.latest;
                        // put_again marks whole writes with the change's own ID.
                        if ids.contains(&stamp) && after.origin == Some(stamp) {
                            whole.insert(knob);
                        }
                        let before = writes
                            .without_step
                            .map_or(Value::Unset, |(_, write)| write.value.clone());
                        (knob, (before, after.value.clone()))
                    })
                    .collect();
                let preset_written = record
                    .entry(Field::PRESET)
                    .is_some_and(|entry| ids.contains(&entry.stamp));
                let on_bus = matches!(
                    self.birth(after.track.0),
                    Some(Birth::Track(TrackKind::Bus))
                );
                changes.insert(
                    H::Slot(after.id),
                    HistoryWrites {
                        fields: written,
                        slot: Some(Box::new(HistorySlot {
                            after,
                            knobs,
                            whole,
                            preset_written,
                            on_bus,
                        })),
                        ..HistoryWrites::default()
                    },
                );
                continue;
            }
            let tick = |default| {
                record
                    .and_then(|r| r.integer(Field::START))
                    .unwrap_or(default)
            };
            let target = match self.birth(id) {
                Some(Birth::Track(_)) => H::Track(TrackId(id)),
                Some(Birth::Clip) => H::Region(ClipId(id)),
                Some(Birth::Slot(_)) => H::Slot(SlotId(id)),
                Some(Birth::Send { .. }) => H::Send(SendId(id)),
                Some(Birth::Marker { .. }) => H::Marker(crate::MarkerId(id)),
                Some(Birth::SongSection { .. }) => H::Section(crate::SongSectionId(id)),
                Some(Birth::Chord { .. }) => H::Chord(crate::ChordId(id)),
                Some(Birth::Group) => H::Group(id),
                Some(Birth::Membership { group, .. }) => H::Group(*group),
                Some(Birth::Zone(_)) => H::Zone(crate::ZoneId(id)),
                Some(Birth::Point { of, tick: t, .. }) => {
                    let target = if *of == Automated::Tempo {
                        H::Tempo(Some(crate::PointId(id)))
                    } else {
                        H::Curve(*of)
                    };
                    changes.entry(target).or_default().include(tick(*t));
                    target
                }
                Some(Birth::Control {
                    source,
                    kind,
                    tick: t,
                    ..
                }) => {
                    for &(clip, offset) in aliases.get(&source.0).into_iter().flatten() {
                        let lane = changes.entry(H::Controller(clip, *kind)).or_default();
                        lane.include(tick(*t) + offset);
                        lane.fields.extend(&written);
                    }
                    continue;
                }
                Some(
                    Birth::Note { source, .. }
                    | Birth::FlexMarker { source, .. }
                    | Birth::PitchNote { source, .. },
                ) => {
                    for &(clip, _) in aliases.get(&source.0).into_iter().flatten() {
                        let region = changes.entry(H::Region(clip)).or_default();
                        let added = written.contains(&Field::BIRTH);
                        let removed = written.contains(&Field::DELETED);
                        if !matches!(self.birth(id), Some(Birth::Note { .. })) {
                            // A marker or a pitch edit that came or went.
                            if added || removed {
                                region.fields.insert(Field::FLEX);
                            }
                        } else {
                            match (added, removed) {
                                (true, false) => region.added += 1,
                                (false, true) => region.removed += 1,
                                (false, false) => region.changed += 1,
                                (true, true) => {}
                            }
                        }
                        region.fields.extend(
                            written
                                .iter()
                                .filter(|&&f| !matches!(f, Field::BIRTH | Field::DELETED)),
                        );
                    }
                    continue;
                }
                Some(
                    birth @ (Birth::Take { .. } | Birth::Comp { .. } | Birth::CompPart { .. }),
                ) => {
                    let part_of = match birth {
                        Birth::CompPart { comp, .. } => comp.0,
                        _ => id,
                    };
                    let folder = folder_of(part_of, &self.document);
                    let regions = folder.and_then(|folder| aliases.get(&folder.0));
                    for &(clip, _) in regions.into_iter().flatten() {
                        let region = changes.entry(H::Region(clip)).or_default();
                        region.fields.insert(Field::TAKE);
                    }
                    continue;
                }
                _ if id == TrackId::OUTPUT.0 => H::Track(TrackId::OUTPUT),
                _ if id == ObjectId::PROJECT => {
                    for field in [Field::BPM, Field::BEND] {
                        if written.remove(&field) {
                            let tempo = changes.entry(H::Tempo(None)).or_default();
                            tempo.include(0);
                            tempo.fields.insert(field);
                        }
                    }
                    if written.is_empty() {
                        continue;
                    }
                    H::Project
                }
                _ => {
                    let Some(t) = id.as_signature() else {
                        continue;
                    };
                    if written.remove(&Field::KEY_SIGNATURE) {
                        let key = changes.entry(H::Key(t)).or_default();
                        key.fields.insert(Field::KEY_SIGNATURE);
                    }
                    if written.is_empty() {
                        continue;
                    }
                    H::Signature(t)
                }
            };
            changes.entry(target).or_default().fields.extend(written);
        }
        changes
    }

    /// Edits, oldest first. Generated sounds and plug-in metadata stay in
    /// the document without taking up space in either person's history.
    pub fn history(&self) -> Vec<HistoryEntry> {
        let undone = self.history.undone();
        (self.history.in_order())
            .into_iter()
            .filter(|step| {
                let change = &step.change;
                !is_first_state(change)
                    && !(change.kind == ChangeKind::Automatic && change.writes.iter().any(is_quiet))
            })
            .map(|step| HistoryEntry {
                id: step.change.id,
                author: step.change.author.clone(),
                kind: step.change.kind.clone(),
                label: step.change.label.clone(),
                is_undone: undone.whole.contains(&step.change.id),
                unix_ms: step.change.id.unix_ms(),
                made_in: step.stored().made_in(),
            })
            .collect()
    }

    /// Changes that gave something another value than somebody else did, while
    /// neither knew of the other, also if one has been undone since. The history
    /// window marks them, because one of the two did not get what they wanted.
    ///
    /// It reads the whole history.
    pub fn conflicts(&self) -> HashSet<ChangeId> {
        let mut conflicts = HashSet::new();
        let mut writers: HashMap<(ObjectId, Field), Vec<(&Step, &Value)>> = HashMap::new();
        let known_until = self.history.known_until();
        for step in self.history.in_order() {
            let change = &step.change;
            let known = known_until(change);
            for write in &change.writes {
                let writers = writers.entry((write.object, write.field)).or_default();
                // They are in the order of the server, so the first one that the
                // author knew ends the search.
                for (other, value) in writers.iter().rev() {
                    if other.number_here_or_before().unwrap_or(u64::MAX) <= known {
                        break;
                    }
                    if other.change.author.person != change.author.person && **value != write.value
                    {
                        conflicts.extend([other.change.id, change.id]);
                    }
                }
                writers.push((step, &write.value));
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
        // Otherwise a plug-in that was there already could sound like another one.
        for step in &steps[last + 1..] {
            for write in &step.change.writes {
                if is_first_state(&step.change)
                    && past.value(write.object, write.field) == &Value::Unset
                {
                    let entry = Entry {
                        value: write.value.clone(),
                        stamp: step.change.id,
                        origin: step.change.id,
                    };
                    past.write(write.object, write.field, entry);
                }
            }
        }
        // Nothing plays these notes yet. The recording that shows them can still be on its way.
        let prepared = steps[last + 1..].iter().map(|step| &step.change);
        let prepared = prepared.filter(|change| change.prepares_takes());
        let prepared = prepared.flat_map(|change| &change.writes);
        let prepared: HashSet<_> = prepared.map(|write| write.object).collect();
        let mut values = Vec::new();
        for (object, record) in self.document.objects() {
            if prepared.contains(&object) {
                continue;
            }
            // Only the project itself, the main output and signatures are never
            // created.
            let is_fixed = object == ObjectId::PROJECT
                || object == TrackId::OUTPUT.0
                || object.as_signature().is_some();
            match record.birth() {
                // Renders are never wrong, and people stay who they are.
                Some(Birth::Version(_) | Birth::Print(_) | Birth::Person) => continue,
                Some(Birth::Slot(d)) if d.needs_update() => continue,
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
                // The build says what plays now, so it does not go back.
                if (field != Field::BIRTH || is_pitch) && field != Field::PLUGIN_BUILD {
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
                        | Field::STACK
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

/// Generated sounds and what a plug-in says about itself.
pub(crate) fn is_quiet(write: &Write) -> bool {
    write.field == Field::PARAMETER_NAMES
        || write.field == Field::PLUGIN_BUILD
        || matches!(
            write.value,
            Value::Birth(Birth::Version(_) | Birth::Print(_))
        )
}

/// See [`Editor::set_first_state`].
fn is_first_state(change: &Change) -> bool {
    change.kind == ChangeKind::Automatic && change.label == FIRST_STATE
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Clock, FlexMode, Person, PitchEdit, PitchNote, TrackKind, UndoScope::Edits};

    fn open(id: u64) -> Editor {
        let person = Person {
            id: PersonId::from_raw(id.into()),
            name: id.to_string(),
            colour: None,
        };
        Editor::with_session(person, id, Clock::fixed(1000))
    }

    fn sync(a: &mut Editor, b: &mut Editor) {
        let changes: Vec<_> = a
            .take_outgoing()
            .into_iter()
            .chain(b.take_outgoing())
            .collect();
        for e in [&mut *a, &mut *b] {
            e.receive((e.seen() + 1..).zip(changes.iter().cloned()))
                .unwrap();
            assert_eq!(e.project(), &crate::Project::of(e.document()));
        }
        assert_eq!(a.document(), b.document());
        assert_eq!(a.project(), b.project());
    }

    #[test]
    fn history_keeps_changes_to_knob_values_only_newer_moss_can_read() {
        let (mut a, mut b) = (open(1), open(2));
        let track = a.add_track(TrackKind::Audio, "Voice", None).unwrap();
        let device = crate::Device::BuiltIn(crate::BuiltIn {
            effect: u16::MAX,
            name: "Future Echo".into(),
        });
        let slot = a.add_slot(track, device, None, None).unwrap();
        let changed = Field::parameter(10).unwrap();
        let repeated = Field::parameter(11).unwrap();
        let future = |tag| Value::Raw(Box::new([u8::MAX, tag]));
        a.group("First settings", |e| {
            e.put(slot, changed, future(1));
            e.put(slot, repeated, future(1));
            Ok(())
        })
        .unwrap();
        a.group("Next settings", |e| {
            e.put_again(slot.0, changed, future(2));
            e.put_again(slot.0, repeated, future(1));
            Ok(())
        })
        .unwrap();
        let step = a.history().last().unwrap().id;
        sync(&mut a, &mut b);
        for editor in [&a, &b] {
            let writes = editor.history_writes(&[step]);
            let history = writes[&HistoryObject::Slot(slot)].slot.as_ref().unwrap();
            assert_eq!(
                history.knobs,
                BTreeMap::from([(10, (future(1), future(2))), (11, (future(1), future(1)))])
            );
        }
    }

    #[test]
    fn undo_restores_the_name_that_arrived_late() {
        let (mut a, mut b) = (open(1), open(2));
        let track = a.add_track(TrackKind::Audio, "Start", None).unwrap();
        sync(&mut a, &mut b);
        a.rename_track(track, "First").unwrap();
        b.rename_track(track, "Second").unwrap();
        sync(&mut a, &mut b);
        assert_eq!(b.project().track(track).unwrap().name, "Second");
        b.undo(Edits).unwrap();
        sync(&mut a, &mut b);
        assert_eq!(a.project().track(track).unwrap().name, "First");
        a.undo(Edits).unwrap();
        sync(&mut a, &mut b);
        assert_eq!(b.project().track(track).unwrap().name, "Start");
    }

    #[test]
    fn undo_after_redo_does_not_bring_back_the_other_persons_undone_edit() {
        let (mut a, mut b) = (open(1), open(2));
        let track = a.add_track(TrackKind::Audio, "Start", None).unwrap();
        a.rename_track(track, "First").unwrap();
        sync(&mut a, &mut b);
        b.rename_track(track, "Second").unwrap();
        b.undo(Edits).unwrap();
        sync(&mut a, &mut b);
        a.undo(Edits).unwrap();
        sync(&mut a, &mut b);
        for _ in 0..2 {
            b.redo(Edits).unwrap();
            sync(&mut a, &mut b);
            assert_eq!(a.project().track(track).unwrap().name, "Second");
            assert!(matches!(a.redo(Edits), Err(EditError::UndoBlocked { .. })));
            b.undo(Edits).unwrap();
            sync(&mut a, &mut b);
            assert_eq!(a.project().track(track).unwrap().name, "Start");
        }
        a.redo(Edits).unwrap();
        sync(&mut a, &mut b);
        b.redo(Edits).unwrap();
        b.undo(Edits).unwrap();
        assert_eq!(b.project().track(track).unwrap().name, "First");
    }

    #[test]
    fn an_undo_that_restored_a_membership_counts_as_its_previous_birth() {
        let (mut a, mut b) = (open(1), open(2));
        let track = a.add_track(TrackKind::Audio, "Kit", None).unwrap();
        let group = a.add_group("Pair", 1, &[]).unwrap();
        sync(&mut a, &mut b);
        a.set_group_membership(group, &[track], true).unwrap();
        b.set_group_membership(group, &[track], true).unwrap();
        sync(&mut a, &mut b);
        b.undo(Edits).unwrap();
        sync(&mut a, &mut b);
        assert_eq!(a.project().group_members(group).count(), 1);
        a.undo(Edits).unwrap();
        sync(&mut a, &mut b);
        assert_eq!(b.project().group_members(group).count(), 0);
        b.redo(Edits).unwrap();
        sync(&mut a, &mut b);
        assert_eq!(a.project().group_members(group).count(), 1);
        b.undo(Edits).unwrap();
        sync(&mut a, &mut b);
        assert_eq!(a.project().group_members(group).count(), 0);
    }

    #[test]
    fn an_output_bus_needs_the_instrument_it_was_added_to() {
        let mut a = open(1);
        let track = a.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let agent = crate::Agent {
            name: "Band".into(),
            task: 1,
        };
        a.set_agent(Some(agent.clone()));
        let device = crate::Device::Instrument {
            number: 0,
            name: "Synth".into(),
        };
        let slot = a.add_slot(track, device, None, None).unwrap();
        a.set_agent(None);
        let change = a.history().last().unwrap().id;
        a.set_output_names(slot, &["Main".into(), "Room".into()])
            .unwrap();
        a.add_output_bus(track).unwrap();
        let before = a.document().clone();
        assert!(matches!(
            a.undo_agent_changes(&[change], agent.clone(), 1),
            Err(EditError::UndoBlocked { .. })
        ));
        assert_eq!(a.document(), &before);
        a.undo(UndoScope::Everything).unwrap();
        a.undo_agent_changes(&[change], agent, 1).unwrap();
    }

    #[test]
    fn automatic_output_names_survive_undo_and_redo_of_the_instrument() {
        let (mut a, mut b) = (open(1), open(2));
        let track = a.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let device = crate::Device::Instrument {
            number: 0,
            name: "Synth".into(),
        };
        let slot = a.add_slot(track, device, None, None).unwrap();
        sync(&mut a, &mut b);
        let names = ["Main", "Room"].map(str::to_owned);
        b.set_output_names(slot, &names).unwrap();
        sync(&mut a, &mut b);
        for _ in 0..2 {
            a.undo(UndoScope::Everything).unwrap();
            sync(&mut a, &mut b);
            assert!(b.project().instrument(track).is_none());
            a.redo(UndoScope::Everything).unwrap();
            sync(&mut a, &mut b);
            assert_eq!(b.project().instrument(track).unwrap().output_names, names);
        }
    }

    #[test]
    fn what_a_plug_in_has_started_with_is_no_step_of_its_own() {
        let hash = |byte| crate::FileHash([byte; 32]);
        let device = || {
            crate::Device::Plugin(crate::Plugin {
                format: crate::PluginFormat::Vst3,
                id: String::new(),
                class_id: [5; 16],
                name: "Repro-5".into(),
                vendor: "u-he".into(),
                version: "1".into(),
                is_instrument: true,
            })
        };
        let (mut a, mut b) = (open(1), open(2));
        let track = a.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let slot = a.add_slot(track, device(), None, None).unwrap();
        let inserted = a.history().last().unwrap().id;
        // Both are made before anybody knows how the original sounds.
        let copy = a.duplicate_track(track, |_| true).unwrap();
        let copied = a.project().instrument(copy).unwrap().id;
        assert_eq!(a.unset_original(copied), Some(slot));
        let steps = a.history().len();
        a.set_first_state(copied, hash(1)).unwrap();
        let state = |e: &Editor, slot| e.project().slot(slot).unwrap().state;
        assert_eq!([slot, copied].map(|s| state(&a, s)), [Some(hash(1)); 2]);
        assert_eq!(a.unset_original(copied), None);
        assert_eq!(a.history().len(), steps);
        // There is only one first state.
        a.set_first_state(slot, hash(7)).unwrap();
        assert_eq!(state(&a, slot), Some(hash(1)));
        sync(&mut a, &mut b);
        assert_eq!(state(&b, copied), Some(hash(1)));
        // It is not his.
        b.set_first_state(slot, hash(8)).unwrap();
        assert_eq!(state(&b, slot), Some(hash(1)));

        a.set_slot_state(slot, hash(2)).unwrap();
        assert_eq!(
            a.undo(UndoScope::Everything).unwrap(),
            "Change Repro-5",
            "not the copy"
        );
        assert_eq!(state(&a, slot), Some(hash(1)));
        // Back to before it was known, but the plug-in was there already.
        a.redo(UndoScope::Everything).unwrap();
        a.go_back_to(inserted).unwrap();
        assert_eq!(state(&a, slot), Some(hash(1)));
        assert!(a.project().slot(copied).is_none());
        a.undo(UndoScope::Everything).unwrap();
        a.undo(UndoScope::Everything).unwrap();
        a.undo(UndoScope::Everything).unwrap();

        // Undone before the plug-in could answer.
        a.undo(UndoScope::Everything).unwrap();
        assert!(a.project().slot(slot).is_none());
        let document = a.document().clone();
        a.set_first_state(slot, hash(3)).unwrap();
        assert!(a.document() == &document);
        a.redo(UndoScope::Everything).unwrap();
        assert_eq!(state(&a, slot), Some(hash(1)));
    }

    #[test]
    fn an_agent_is_not_given_the_step_number_of_somebody_else() {
        let (mut a, mut b) = (open(1), open(2));
        let agent = |task| crate::Agent {
            name: "Band".into(),
            task,
        };
        a.set_agent(Some(agent(1)));
        let track = a.add_track(TrackKind::Audio, "Vox", None).unwrap();
        a.set_agent(None);
        let change = a.history().last().unwrap().id;
        sync(&mut a, &mut b);
        b.set_agent(Some(agent(9)));
        b.rename_track(track, "Lead").unwrap();
        b.set_agent(None);
        sync(&mut a, &mut b);
        let blocked = a.undo_agent_changes(&[change], agent(1), 1);
        let text = blocked.unwrap_err().to_string();
        assert!(text.contains("Only they can undo that"), "{text}");
        assert!(!text.contains("step 9"), "{text}");
    }

    #[test]
    fn another_persons_controller_survives_each_loop_pass() {
        let (mut a, mut b) = (open(1), open(2));
        let track = a.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let clip = a.add_midi_clip(track, 0, 960, "Verse").unwrap();
        let source = a.project().clip(clip).unwrap().source;
        let agent = crate::Agent {
            name: "Band".into(),
            task: 1,
        };
        a.set_agent(Some(agent.clone()));
        a.loop_clips(&[clip], crate::Loop::Until(3000)).unwrap();
        a.set_agent(None);
        let step = a.history().last().unwrap().id;
        sync(&mut a, &mut b);
        b.write_controls(
            source,
            crate::ControlKind::PitchBend,
            0..900,
            &[(10, 0.5)],
            0.,
        )
        .unwrap();
        sync(&mut a, &mut b);
        let before = a.project().performance(track);
        let err = a.undo_agent_changes(&[step], agent.clone(), 1).unwrap_err();
        assert!(err.to_string().contains("Only they can undo that"));
        assert_eq!(a.project().performance(track), before);
        assert_eq!(a.document(), b.document());
        b.undo(Edits).unwrap();
        sync(&mut a, &mut b);
        a.undo_agent_changes(&[step], agent, 1).unwrap();
        sync(&mut a, &mut b);
        assert_eq!(b.project().clip(clip).unwrap().looped, crate::Loop::Off);
    }

    #[test]
    fn independent_histories_survive_interleaved_undo_and_redo() {
        let (mut a, mut b) = (open(1), open(2));
        let tracks = ["A", "B"].map(|name| a.add_track(TrackKind::Audio, name, None).unwrap());
        sync(&mut a, &mut b);
        let mut rng = crate::demo::SplitMix64(713);
        let mut depths = [0usize; 2];
        let mut ends = depths;
        for _ in 0..200 {
            let i = rng.below(2) as usize;
            let e = if i == 0 { &mut a } else { &mut b };
            match rng.below(3) {
                0 if depths[i] > 0 => {
                    e.undo(Edits).unwrap();
                    depths[i] -= 1;
                }
                1 if depths[i] < ends[i] => {
                    e.redo(Edits).unwrap();
                    depths[i] += 1;
                }
                _ => {
                    depths[i] += 1;
                    ends[i] = depths[i];
                    e.rename_track(tracks[i], &depths[i].to_string()).unwrap();
                }
            }
            sync(&mut a, &mut b);
            for (i, t) in tracks.iter().enumerate() {
                let name = &a.project().track(*t).unwrap().name;
                let expected = if depths[i] == 0 {
                    ["A", "B"][i].to_owned()
                } else {
                    depths[i].to_string()
                };
                assert_eq!(name, &expected);
            }
        }
    }

    #[test]
    fn a_restored_region_stays_when_somebody_has_edited_it() {
        for go_back in [false, true] {
            let (mut a, mut b) = (open(1), open(2));
            let track = a.add_track(TrackKind::Instrument, "Keys", None).unwrap();
            let c = a.add_midi_clip(track, 0, 61440, "Verse").unwrap();
            let here = a.history().last().unwrap().id;
            a.delete_clips(&[c]).unwrap();
            if go_back {
                a.go_back_to(here).unwrap();
            } else {
                a.undo(Edits).unwrap();
            }
            sync(&mut a, &mut b);
            b.rename_clips(&[c], "Chorus").unwrap();
            sync(&mut a, &mut b);
            let before = a.document().clone();
            let result = if go_back {
                a.undo(Edits)
            } else {
                a.redo(Edits)
            };
            assert!(
                matches!(result, Err(EditError::UndoBlocked { .. })),
                "{go_back}"
            );
            assert_eq!(&before, a.document());
            b.undo(Edits).unwrap();
            sync(&mut a, &mut b);
            if go_back {
                a.undo(Edits).unwrap();
            } else {
                a.redo(Edits).unwrap();
            }
            assert!(a.project().clip(c).is_none());
        }
    }

    #[test]
    fn redoing_a_deletion_must_not_hide_new_notes() {
        for whole_track in [false, true] {
            let (mut a, mut b) = (open(1), open(2));
            let track = a.add_track(TrackKind::Instrument, "Keys", None).unwrap();
            let clip = a.add_midi_clip(track, 0, 61440, "Verse").unwrap();
            let source = a.project().clip(clip).unwrap().source;
            if whole_track {
                a.delete_tracks(&[track]).unwrap();
            } else {
                a.delete_clips(&[clip]).unwrap();
            }
            a.undo(Edits).unwrap();
            sync(&mut a, &mut b);
            let note = crate::NewNote {
                hold: Default::default(),
                start: 0,
                length: 100,
                key: 60,
                velocity: 80,
            };
            b.add_notes(source, &[note]).unwrap();
            sync(&mut a, &mut b);
            assert!(matches!(a.redo(Edits), Err(EditError::UndoBlocked { .. })));
            assert!(a.project().clip(clip).is_some());
            b.undo(Edits).unwrap();
            sync(&mut a, &mut b);
            a.redo(Edits).unwrap();
            assert!(a.project().clip(clip).is_none());
        }
    }

    #[test]
    fn a_second_cut_stays_when_the_other_person_tunes_its_left_part() {
        let (mut a, mut b) = (open(1), open(2));
        let track = a.add_track(TrackKind::Audio, "Voice", None).unwrap();
        let recording = crate::NewRecording {
            file: crate::FileHash([1; 32]),
            frames: 96000,
            beat_zero: 0,
            bpm: None,
            follow_tempo: true,
        };
        let c = a.add_recording(track, recording, 0, 0, "").unwrap();
        a.set_track_flex(track, Some(FlexMode::Pitch)).unwrap();
        let n = PitchNote::new(0, 72000, 6000);
        a.split_pitch_note(c, n, 48000).unwrap();
        let source = a.project().clip(c).unwrap().source;
        let left = |e: &Editor| e.project().pitch_notes(source, &[])[0];
        a.split_pitch_note(c, left(&a), 24000).unwrap();
        sync(&mut a, &mut b);
        b.tune_notes(
            c,
            &[left(&b)],
            PitchEdit {
                shift: Some(100),
                ..Default::default()
            },
        )
        .unwrap();
        sync(&mut a, &mut b);
        assert!(matches!(a.undo(Edits), Err(EditError::UndoBlocked { .. })));
        assert_eq!(left(&a).to, 24000);
        b.undo(Edits).unwrap();
        sync(&mut a, &mut b);
        a.undo(Edits).unwrap();
        assert_eq!(left(&a).to, 48000);
    }
}
