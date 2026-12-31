//! Undoing chosen actions of an agent's step.
//!
//! One change has all actions of a request. To undo some of them, the history is played again
//! with a change for each action. There they are undone like steps of their own, with the same
//! rules for what was built on them, and the step here gets the same values back. What is
//! left of such a step goes the same way, and so does the redo.

use std::borrow::Cow;
use std::time::{Duration, Instant};

use super::*;
use crate::change::{Action, MixEdit};
use crate::editor::Clock;

/// The task of the actions that stay. Steps count from 1.
pub(super) const ANOTHER_ACTION: u64 = 0;

/// How long a refused undo looks for all actions that would have to go as well. Each takes one
/// more try, and the window waits meanwhile.
const SEARCH: Duration = Duration::from_millis(250);

/// One action of a step, see [`Editor::actions_of`].
#[derive(Clone, Debug, PartialEq)]
pub struct StepAction {
    /// Such as "add_region".
    pub name: String,
    /// What it has written to, as it is placed now.
    pub things: BTreeSet<HistoryObject>,
    pub is_undone: bool,
}

/// A step that is several changes in a copy of the history.
struct Split {
    of: ChangeId,
    actions: Vec<Action>,
    /// Which of them an undo or redo is about. None if it is not about this step.
    chosen: Option<BTreeSet<usize>>,
}

/// The steps that are taken apart in a copy of the history, in their order. Their actions
/// follow each other in time, so all later changes are that much later.
pub(super) struct Apart(Vec<Split>);

impl Split {
    fn more(&self) -> u64 {
        self.actions.len() as u64 - 1
    }
}

/// Which actions have written a value, in their order, and what.
type Writers<'a> = HashMap<(ObjectId, Field), Vec<(usize, &'a Value)>>;

/// The action from which a later write had its value, if `gone` were undone then.
fn origin(writers: &Writers, write: &Write, gone: &BTreeSet<usize>) -> Option<usize> {
    let all = writers.get(&(write.object, write.field));
    let last = |is_it: &dyn Fn(usize, &Value) -> bool| {
        let mut all = all.into_iter().flatten().rev();
        all.find(|(i, value)| is_it(*i, value)).map(|(i, _)| *i)
    };
    let birth = || {
        let all = writers.get(&(write.object, Field::BIRTH))?;
        Some(all.last()?.0)
    };
    // What has moved with its section has another value.
    last(&|i, value| *value == write.value && !gone.contains(&i))
        // An undone birth can write a deletion even if the action that deleted it is gone too.
        .or_else(|| {
            write
                .deletes()
                .then(birth)
                .flatten()
                .filter(|i| gone.contains(i))
        })
        .or_else(|| last(&|_, value| *value == write.value))
        .or_else(|| last(&|i, _| !gone.contains(&i)))
        .or_else(|| last(&|_, _| true))
        .or_else(birth)
}

impl Apart {
    fn split(&self, id: ChangeId) -> Option<&Split> {
        self.0.iter().find(|split| split.of == id)
    }

    /// Where a change is in the copy. For one that is taken apart it is the last action.
    pub fn there(&self, id: ChangeId) -> ChangeId {
        let earlier = self.0.iter().take_while(|split| split.of <= id);
        ChangeId {
            time: id.time + earlier.map(Split::more).sum::<u64>(),
            ..id
        }
    }

    fn action(&self, split: &Split, i: usize) -> ChangeId {
        let last = self.there(split.of);
        ChangeId {
            time: last.time - split.more() + i as u64,
            ..last
        }
    }

    /// The change here, and which of its actions it is in the copy.
    fn back(&self, id: ChangeId) -> (ChangeId, Option<usize>) {
        let mut more = 0;
        for split in &self.0 {
            let first = split.of.time + more;
            let last = first + split.more();
            if id.session == split.of.session && (first..=last).contains(&id.time) {
                return (split.of, Some((id.time - first) as usize));
            }
            if (id.time, id.session) < (last, split.of.session) {
                break;
            }
            more += split.more();
        }
        let time = id.time - more;
        (ChangeId { time, ..id }, None)
    }

    /// Names the step here if something in the copy was in the way.
    fn error_here(&self, error: EditError, agent: bool) -> EditError {
        match error {
            EditError::UndoBlocked {
                label,
                mut who,
                what,
                blocking: Some(blocking),
            } => {
                let (id, action) = self.back(blocking);
                if agent && let Some(i) = action {
                    who.push_str(&format!(" (action {})", i + 1));
                }
                EditError::UndoBlocked {
                    label,
                    who,
                    what,
                    blocking: Some(id),
                }
            }
            error => error,
        }
    }
}

impl History {
    /// Which actions of a step an undo has taken back. None if it says nothing about that.
    pub(super) fn actions_undone_by(&self, undo: ChangeId, id: ChangeId) -> Option<Vec<usize>> {
        let undone = self.step(undo)?.change.undone_actions();
        let mut undone = undone.into_iter().filter(|(of, _)| *of == id);
        undone.next().map(|(_, actions)| actions)
    }

    /// A value is undone if all actions that wrote it are, and a step if nothing is left.
    pub(super) fn include_actions(&self, state: &mut Undone) {
        for (&id, gone) in state.actions.iter().filter(|(_, gone)| !gone.is_empty()) {
            let Some(change) = self.step(id).map(|step| &step.change) else {
                continue;
            };
            let (mut out, mut left) = (Mask::new(), Mask::new());
            for (i, action) in change.actions().iter().enumerate() {
                let keys = action.writes(change).map(|w| (w.object, w.field));
                match gone.contains(&i) {
                    true => out.extend(keys),
                    false => left.extend(keys),
                }
            }
            let parts = state.parts.entry(id).or_default();
            parts.extend(out.difference(&left));
            if left.is_subset(parts) {
                state.whole.insert(id);
            }
        }
    }

    /// Which actions of a step an undo has taken back, or a redo has done again.
    fn actions_in(&self, change: &Change, split: &Split) -> BTreeSet<usize> {
        let of = |id: &ChangeId| self.step(*id).map(|step| &step.change);
        let undo_of = |change: &Change| match &change.kind {
            ChangeKind::Redo(undo) => of(undo),
            _ => None,
        };
        // What takes back a redo names that as well.
        let undo = undo_of(change).or_else(|| match &change.kind {
            ChangeKind::Undo(ids) => ids.iter().filter_map(of).find_map(undo_of),
            _ => None,
        });
        let undo = undo.unwrap_or(change);
        let count = split.actions.len();
        let said = |change: &Change| {
            let mut actions = change.undone_actions().into_iter();
            let actions = actions.find(|(id, _)| *id == split.of);
            actions.map(|(_, actions)| actions.into_iter().filter(|i| *i < count))
        };
        if let Some(actions) = said(undo) {
            return actions.collect();
        }
        // It has taken back what was left then, or with `partly` some of that.
        let mut left: BTreeSet<_> = (0..count).collect();
        let earlier = self.place(undo.id).unwrap_or_default();
        for change in self.steps[..earlier].iter().map(|step| &step.change) {
            match undo_of(change) {
                Some(undo) => left.extend(said(undo).into_iter().flatten()),
                None => said(change).into_iter().flatten().for_each(|i| {
                    left.remove(&i);
                }),
            }
        }
        if let Some(step) = of(&split.of)
            && undo.label == part_of(&step.label)
        {
            let covered = self.covered(split.of, undo);
            left.retain(|i| {
                let mut writes = split.actions[*i].writes(step);
                writes.any(|w| covered.contains(&(w.object, w.field)))
            });
        }
        left
    }
}

/// What an undo in the copy is allowed is checked here. This is no closure, because the undo
/// calls itself with it.
pub(super) fn unchecked(_: &Project) -> Result<(), EditError> {
    Ok(())
}

/// The label of an undo that leaves something of a step.
fn part_of(label: &str) -> String {
    format!("Undo Part of {label}")
}

impl Undone {
    /// What is left of a step after some of its actions were undone: of each value what the
    /// last of the others has written.
    pub(crate) fn remaining<'a>(&self, step: &'a Step) -> Cow<'a, Step> {
        let change = &step.change;
        let Some(gone) = self.actions.get(&change.id).filter(|gone| !gone.is_empty()) else {
            return Cow::Borrowed(step);
        };
        let actions = change.actions();
        if actions.is_empty() {
            return Cow::Borrowed(step);
        }
        let key = |w: &Write| (w.object, w.field);
        let mut left = step.clone();
        let old = change.writes.iter().map(key).zip(left.before.drain(..));
        let mut before: HashMap<_, _> = old.collect();
        let mut last = BTreeMap::new();
        for (i, action) in actions.iter().enumerate().rev() {
            for w in action.writes(change) {
                // Where the step has no write, the last action put the old value back.
                before
                    .entry(key(w))
                    .or_insert_with(|| Some(w.entry(change.id)));
                if !gone.contains(&i) {
                    last.entry(key(w)).or_insert(w);
                }
            }
        }
        let writes = last
            .into_iter()
            .map(|(key, w)| (w.clone(), before.remove(&key).flatten()));
        (left.change.writes, left.before) = writes.unzip();
        Cow::Owned(left)
    }

    fn has_action(&self, step: &Change, actions: &[Action], i: usize) -> bool {
        let id = step.id;
        let mut writes = actions[i].writes(step);
        self.whole.contains(&id)
            || (self.actions.get(&id)).is_some_and(|gone| gone.contains(&i))
            || !actions[i].is_empty() && writes.all(|w| self.includes(id, (w.object, w.field)))
    }
}

impl Editor {
    /// The actions of a step in the order of the request, also after an undo. None if it was
    /// no request, or one of an older version.
    pub fn actions_of(&self, id: ChangeId) -> Vec<StepAction> {
        let Some(step) = self.history.step(id).map(|step| &step.change) else {
            return Vec::new();
        };
        let undone = self.history.undone();
        let actions = step.actions();
        let rows = actions.iter().enumerate().map(|(i, action)| StepAction {
            name: action.name.clone(),
            is_undone: undone.has_action(step, &actions, i),
            things: self.things(action.writes(step).map(|w| (w.object, w.field))),
        });
        rows.collect()
    }

    /// As [`Self::undo_agent_changes_checked`], but only `actions` of the step that the first
    /// of the `ids` made, by their numbers from 1. What the others wrote stays. Fails if one
    /// of those was built on them.
    pub fn undo_agent_actions(
        &mut self,
        ids: &[ChangeId],
        agent: crate::Agent,
        tasks: &[u64],
        actions: &[usize],
        check: impl FnOnce(&Project) -> Result<(), EditError>,
    ) -> Result<LeftOut, EditError> {
        self.set_agent(Some(agent));
        let result = self.undo_actions(ids, UndoBy::Agent(tasks), actions, check);
        self.set_agent(None);
        result
    }

    fn undo_actions(
        &mut self,
        ids: &[ChangeId],
        by: UndoBy,
        actions: &[usize],
        check: impl FnOnce(&Project) -> Result<(), EditError>,
    ) -> Result<LeftOut, EditError> {
        let (_, label) = self.selected(ids, by)?;
        let (of, others) = (ids[0], &ids[1..]);
        let step = &self
            .history
            .step(of)
            .ok_or(EditError::NothingToUndo)?
            .change;
        let task = step.author.agent.as_ref().map(|agent| agent.task);
        let all = step.actions();
        let refuse = |who: String, what: String| EditError::UndoBlocked {
            label: label.replacen("Undo ", "Undo Part of ", 1),
            who,
            what,
            blocking: None,
        };
        if all.is_empty() {
            let what = "has no list of its actions. Undo the whole step.";
            return Err(refuse("it".to_owned(), what.to_owned()));
        }
        if actions.iter().any(|n| !(1..=all.len()).contains(n)) {
            let what = format!("has only actions 1 to {}", all.len());
            return Err(refuse("it".to_owned(), what));
        }
        let mut gone: BTreeSet<usize> = actions.iter().map(|n| n - 1).collect();
        let undone = self.history.undone();
        let undone = (0..all.len()).filter(|i| undone.has_action(step, &all, *i));
        let undone: BTreeSet<_> = undone.collect();
        if let Some(i) = gone.intersection(&undone).next() {
            let what = "was already undone. Read this step in the history again.";
            return Err(refuse(format!("action {}", i + 1), what.to_owned()));
        }
        // What has written nothing is not in the way of anything.
        let first = gone.first().copied();
        gone.retain(|i| !all[*i].is_empty());
        if let Some(i) = first.filter(|_| gone.is_empty()) {
            let what = "changed nothing".to_owned();
            return Err(refuse(format!("action {}", i + 1), what));
        }

        let split = Split {
            of,
            actions: all,
            chosen: Some(gone.clone()),
        };
        let apart = self.apart_with(others, Some(split));
        let mut copy = self.taken_apart(&apart);
        let (search, start) = (Instant::now(), copy.history.steps.len());
        // The first reason, and all actions that would have to go as well.
        let mut first = None;
        let refused = |(i, what): &(usize, String), gone: &BTreeSet<usize>, timed_out| {
            let all: Vec<_> = gone.iter().map(|i| i + 1).collect();
            let caveat = if timed_out {
                " Other edits may also block the undo."
            } else {
                ""
            };
            let what = format!("{what}. Use actions:{all:?} to undo them together.{caveat}");
            refuse(format!("action {}", i + 1), what)
        };
        let notices = loop {
            let mut now = self.there(&apart, others);
            if let Some(split) = apart.split(of) {
                now.extend(gone.iter().map(|i| apart.action(split, *i)));
                // Those that stay belong to somebody else, whose work is protected.
                for i in 0..split.actions.len() {
                    let task = task.filter(|_| gone.contains(&i));
                    copy.give_to(apart.action(split, i), task.unwrap_or(ANOTHER_ACTION));
                }
            }
            now.sort_unstable_by(|a, b| b.cmp(a));
            let error = match copy.undo_steps(&now, &label, by, &HashSet::new(), unchecked) {
                Ok(notices) => match &first {
                    Some(first) => return Err(refused(first, &gone, false)),
                    None => break notices,
                },
                Err(error) => error,
            };
            if let EditError::UndoBlocked {
                what,
                blocking: Some(id),
                ..
            } = &error
                && let (id, Some(i)) = apart.back(*id)
                && id == of
                && !gone.contains(&i)
            {
                if undone.contains(&i) {
                    let what = format!("{what}, even while it is undone. Redo it first");
                    return Err(refuse(format!("action {}", i + 1), what));
                }
                gone.insert(i);
                let first = first.get_or_insert_with(|| (i, what.clone()));
                if search.elapsed() > SEARCH {
                    return Err(refused(first, &gone, true));
                }
                continue;
            }
            return Err(apart.error_here(error, true));
        };
        let made = copy.history.steps.drain(start..).next();
        if let Some(made) = made {
            self.take_over(&apart, made.change, check)?;
        }
        Ok(notices)
    }

    /// The steps whose actions an undo or redo of `ids` has to see as changes of their own.
    /// None if it can do without a copy, where [`History::undone`] knows the actions.
    pub(super) fn apart(&self, ids: &[ChangeId]) -> Option<Apart> {
        if self.history.in_parts.is_empty() {
            return None;
        }
        let apart = self.apart_with(ids, None);
        // The sections of others have taken along what is here, but not what was away.
        let has_sections = |split: &Split| {
            let step = self.history.step(split.of);
            step.is_some_and(|step| step.change.writes.iter().any(|w| self.is_section(w.object)))
        };
        let mut splits = apart.0.iter();
        let is_needed = splits.any(|split| split.chosen.is_some() || has_sections(split));
        is_needed.then_some(apart)
    }

    /// All steps that are undone in part, also those that this is not about: in the copy they
    /// would count as undone, and nothing would protect what is left of them.
    fn apart_with(&self, ids: &[ChangeId], chosen: Option<Split>) -> Apart {
        let history = &self.history;
        let undone = history.undone();
        let of = chosen.as_ref().map(|split| split.of);
        let others = history.in_parts.iter().filter(|id| Some(**id) != of);
        let splits = others.filter_map(|&id| {
            let step = &history.step(id)?.change;
            let actions = step.actions();
            let all = 0..actions.len();
            let is_gone = |i: &usize| undone.has_action(step, &actions, *i);
            let is_in_parts = all.clone().any(|i| is_gone(&i));
            let left = all
                .clone()
                .filter(|i| !actions[*i].is_empty() && !is_gone(i));
            let left: BTreeSet<_> = left.collect();
            let mut split = Split {
                of: id,
                actions,
                chosen: None,
            };
            let mut receipts = ids.iter().filter_map(|id| Some(&history.step(*id)?.change));
            let receipt = receipts.find(|change| history.edits_of(change).contains(&id));
            if ids.contains(&id) {
                split.chosen = Some(match left.is_empty() {
                    true => all.collect(),
                    false => left,
                });
            } else if let Some(receipt) = receipt {
                split.chosen = Some(history.actions_in(receipt, &split));
            } else if !is_in_parts || left.is_empty() {
                return None;
            }
            (!split.actions.is_empty()).then_some(split)
        });
        let mut splits: Vec<_> = splits.chain(chosen).collect();
        splits.sort_unstable_by_key(|split| split.of);
        Apart(splits)
    }

    /// These changes in the copy, newest first. Of a step it is what is left of it.
    pub(super) fn there(&self, apart: &Apart, ids: &[ChangeId]) -> Vec<ChangeId> {
        let there = ids.iter().flat_map(|id| match apart.split(*id) {
            Some(split) => {
                let chosen = split.chosen.iter().flatten();
                chosen.map(|i| apart.action(split, *i)).collect()
            }
            None => vec![apart.there(*id)],
        });
        let mut there: Vec<_> = there.collect();
        there.sort_unstable_by(|a, b| b.cmp(a));
        there
    }

    /// Does an undo or redo in the copy, and then here what that has written there.
    pub(super) fn undo_apart<R>(
        &mut self,
        apart: &Apart,
        undo: impl FnOnce(&mut Self) -> Result<R, EditError>,
        check: impl FnOnce(&Project) -> Result<(), EditError>,
    ) -> Result<R, EditError> {
        let mut copy = self.taken_apart(apart);
        let start = copy.history.steps.len();
        let result =
            undo(&mut copy).map_err(|error| apart.error_here(error, self.agent.is_some()))?;
        let made = copy.history.steps.drain(start..).next();
        if let Some(made) = made {
            self.take_over(apart, made.change, check)?;
        }
        Ok(result)
    }

    fn take_over(
        &mut self,
        apart: &Apart,
        change: Change,
        check: impl FnOnce(&Project) -> Result<(), EditError>,
    ) -> Result<(), EditError> {
        let mut label = change.label;
        let mut undone = BTreeMap::<ChangeId, Vec<usize>>::new();
        let kind = match change.kind {
            ChangeKind::Undo(there) => {
                let mut ids = Vec::new();
                for (id, action) in there.into_iter().map(|id| apart.back(id)) {
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                    if let Some(i) = action {
                        undone.entry(id).or_default().push(i);
                    }
                }
                ChangeKind::Undo(ids)
            }
            ChangeKind::Redo(undo) => ChangeKind::Redo(apart.back(undo).0),
            kind => kind,
        };
        let before = self.history.undone();
        let step = |id: &ChangeId| self.history.step(*id).map(|step| &step.change);
        // An undo with `partly` goes by the values.
        if (undone.keys().filter_map(step)).any(|step| label == part_of(&step.label)) {
            undone.clear();
        }
        let has_more = undone.iter().any(|(id, gone)| {
            let (Some(split), Some(step)) = (apart.split(*id), step(id)) else {
                return false;
            };
            let actions = &split.actions;
            let is_left = |i: &usize| {
                let is_gone = gone.contains(i) || before.has_action(step, actions, *i);
                !actions[*i].is_empty() && !is_gone
            };
            (0..actions.len()).any(|i| is_left(&i))
        });
        if has_more {
            label = label.replacen("Undo ", "Undo Part of ", 1);
        }
        self.edit(kind, &label, |editor| {
            for write in change.writes {
                let origin = write.origin.map(|id| apart.back(id).0);
                editor.put_from(write.object, write.field, write.value, origin);
            }
            editor.note_undone_actions(undone.into_iter().collect());
            editor.settle();
            check(&editor.project)
        })
    }

    /// The same project, as if each action of these steps had been a change of its own.
    pub(super) fn taken_apart(&self, apart: &Apart) -> Editor {
        let mut copy = Editor::empty(self.me, self.session(), Clock::system());
        let place = |id: ChangeId| apart.0.iter().position(|split| split.of == id);
        let writers = apart.0.iter().map(|split| {
            let mut writers = Writers::new();
            let step = self.history.step(split.of).map(|step| &step.change);
            for (i, action) in split.actions.iter().enumerate() {
                for w in step.into_iter().flat_map(|step| action.writes(step)) {
                    let all = writers.entry((w.object, w.field)).or_default();
                    all.push((i, &w.value));
                }
            }
            writers
        });
        let writers: Vec<_> = writers.collect();
        // Which actions of each were undone at that time.
        let mut gone = vec![BTreeSet::new(); apart.0.len()];
        for step in &self.history.steps {
            let change = &step.change;
            let mut label = change.label.clone();
            let kind = match &change.kind {
                ChangeKind::Undo(ids) => {
                    if !change.undone_actions().is_empty() {
                        label = label.replacen("Undo Part of ", "Undo ", 1);
                    }
                    let mut there = Vec::new();
                    for id in ids {
                        let Some(at) = place(*id) else {
                            there.push(apart.there(*id));
                            continue;
                        };
                        let split = &apart.0[at];
                        let actions = self.history.actions_in(change, split);
                        let all = actions.iter().map(|i| apart.action(split, *i));
                        // What takes back a change names it last, see [`Change::takes_back`].
                        match change.takes_back() == Some(*id) {
                            true => there.extend(all),
                            false => there.extend(all.rev()),
                        }
                        gone[at].extend(actions);
                    }
                    ChangeKind::Undo(there)
                }
                ChangeKind::Redo(undo) => {
                    let again = self.history.undone_by(*undo).iter();
                    for at in again.filter_map(|id| place(*id)) {
                        let again = self.history.actions_in(change, &apart.0[at]);
                        gone[at].retain(|i| !again.contains(i));
                    }
                    ChangeKind::Redo(apart.there(*undo))
                }
                ChangeKind::GoBack(id) => ChangeKind::GoBack(apart.there(*id)),
                ChangeKind::Kept(ids) => {
                    ChangeKind::Kept(ids.iter().map(|id| apart.there(*id)).collect())
                }
                ChangeKind::Other(kind, ids) => {
                    ChangeKind::Other(*kind, ids.iter().map(|id| apart.there(*id)).collect())
                }
                kind => kind.clone(),
            };
            let origin_of = |write: &Write, id: ChangeId| {
                let Some(at) = place(id) else {
                    return apart.there(id);
                };
                let of = origin(&writers[at], write, &gone[at]);
                of.map_or(apart.there(id), |i| apart.action(&apart.0[at], i))
            };
            let write_there = |write: &Write| Write {
                origin: write.origin.map(|id| origin_of(write, id)),
                ..write.clone()
            };
            // A region does not go back without the ride that it took along.
            let rides = change.mix_edits();
            let rides: Vec<_> = { rides }
                .filter(|edit| matches!(edit, MixEdit::Ride(..)))
                .collect();
            let new = |id: ChangeId, writes: Vec<Write>| {
                let mut new = Change::new(id, change.author.clone(), kind.clone(), &label);
                (new.seen, new.writes) = (change.seen, writes);
                new.notes(&rides);
                new
            };
            let mut changes = Vec::new();
            if let Some(split) = apart.split(change.id) {
                for (i, action) in split.actions.iter().enumerate() {
                    let writes = action.writes(change).map(write_there).collect();
                    let mut part = new(apart.action(split, i), writes);
                    let stays = split.chosen.as_ref().is_some_and(|it| !it.contains(&i));
                    if let Some(agent) = part.author.agent.as_mut().filter(|_| stays) {
                        agent.task = ANOTHER_ACTION;
                    }
                    changes.push(part);
                }
            } else {
                let writes = change.writes.iter().map(write_there).collect();
                let mut whole = new(apart.there(change.id), writes);
                // A section or region moves only what came with it in the same action.
                let sections = || change.writes.iter().any(|w| self.is_section(w.object));
                if (!rides.is_empty() || sections())
                    && let Some(note) = change
                        .mix_edits()
                        .find(|m| matches!(m, MixEdit::Actions(_)))
                {
                    whole.note(&note);
                }
                changes.push(whole);
            }
            for change in changes {
                copy.merge(change, &mut Vec::new());
                if let Some(new) = copy.history.steps.last_mut() {
                    (new.number, new.former_number) = (step.number, step.former_number);
                }
            }
        }
        // The person can have gone past some of them without undoing them.
        let there = |ids: &[ChangeId]| ids.iter().map(|id| apart.there(*id)).collect();
        copy.history.undo = there(&self.history.undo);
        copy.history.redo = there(&self.history.redo);
        copy.project = Project::of(&copy.document);
        copy.set_agent(self.agent.clone());
        copy
    }

    fn give_to(&mut self, id: ChangeId, task: u64) {
        let Some(place) = self.history.place(id) else {
            return;
        };
        if let Some(agent) = &mut self.history.steps[place].change.author.agent {
            agent.task = task;
        }
    }
}
