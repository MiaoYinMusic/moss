//! Undoing chosen actions of an agent's step.
//!
//! One change has all actions of a request. To undo some of them, the history is played again
//! with a change for each action. There they are undone like steps of their own, with the same
//! rules for what was built on them, and the step here gets the same values back.

use std::time::{Duration, Instant};

use super::*;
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

/// The ids in a copy of the history where one change has become several. They follow each
/// other in time, so all later changes are that much later.
#[derive(Clone, Copy)]
struct Shift {
    of: ChangeId,
    /// How many actions there are, less one.
    by: u64,
}

impl Shift {
    fn action(self, i: usize) -> ChangeId {
        ChangeId {
            time: self.of.time + i as u64,
            ..self.of
        }
    }

    /// Where a change is in the copy. For the one with the actions it is the last of them.
    fn there(self, id: ChangeId) -> ChangeId {
        let by = if id < self.of { 0 } else { self.by };
        ChangeId {
            time: id.time + by,
            ..id
        }
    }

    fn back(self, id: ChangeId) -> ChangeId {
        let last = self.of.time + self.by;
        if id.session == self.of.session && (self.of.time..=last).contains(&id.time) {
            self.of
        } else if id > self.there(self.of) {
            ChangeId {
                time: id.time - self.by,
                ..id
            }
        } else {
            id
        }
    }
}

impl Editor {
    /// The actions of a step in the order of the request, also after an undo. None if it was
    /// no request, or one of an older version.
    pub fn actions_of(&self, id: ChangeId) -> Vec<StepAction> {
        let undone = self.history.undone();
        let actions = self.history.step(id).map(Step::actions).unwrap_or_default();
        let actions = actions.into_iter().map(|action| StepAction {
            name: action.name,
            is_undone: is_undone(id, &action.keys, &undone),
            things: self.things(action.keys),
        });
        actions.collect()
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
        let (sorted, label) = self.selected(ids, by)?;
        let (of, others) = (ids[0], &ids[1..]);
        let undone = self.history.undone();
        let step = self.history.step(of).ok_or(EditError::NothingToUndo)?;
        let task = step.change.author.agent.as_ref().map(|agent| agent.task);
        let mut left = step.actions();
        let refuse = |who: String, what: String| EditError::UndoBlocked {
            label: label.replacen("Undo ", "Undo Part of ", 1),
            who,
            what,
            blocking: None,
        };
        if left.is_empty() {
            let what = "has no list of its actions. Undo the whole step.";
            return Err(refuse("it".to_owned(), what.to_owned()));
        }
        if actions.iter().any(|n| !(1..=left.len()).contains(n)) {
            let what = format!("has only actions 1 to {}", left.len());
            return Err(refuse("it".to_owned(), what));
        }
        let mut gone: BTreeSet<usize> = actions.iter().map(|n| n - 1).collect();
        if let Some(i) = (gone.iter()).find(|i| is_undone(of, &left[**i].keys, &undone)) {
            let what = "was already undone. Read this step in the history again.";
            return Err(refuse(format!("action {}", i + 1), what.to_owned()));
        }
        if let Some(i) = gone
            .first()
            .filter(|_| gone.iter().all(|i| left[*i].keys.is_empty()))
        {
            let what = "changed nothing that is still there".to_owned();
            return Err(refuse(format!("action {}", i + 1), what));
        }
        for action in &mut left {
            action.keys.retain(|key| !undone.includes(of, *key));
        }
        // If nothing of the step stays, it is undone as a whole.
        let mut others_left = left.iter().enumerate().filter(|(i, _)| !gone.contains(i));
        let is_whole = others_left.all(|(_, action)| action.keys.is_empty());

        let shift = Shift {
            of,
            by: left.len() as u64 - 1,
        };
        let mut copy = self.with_actions_apart(shift);
        copy.set_agent(self.agent.clone());
        let (search, start) = (Instant::now(), copy.history.steps.len());
        // The first reason, and all actions that would have to go as well.
        let mut first = None;
        let refused = |first: Option<(usize, String)>, gone: &BTreeSet<usize>| {
            let (i, what) = first?;
            let all: Vec<_> = gone.iter().map(|i| i + 1).collect();
            let what = format!("{what}. Use actions:{all:?} to undo them together.");
            Some(refuse(format!("action {}", i + 1), what))
        };
        let notices = loop {
            let (needed, why) = if let Some((i, key)) = same_value(&left, &gone) {
                let of = key.map(|(object, field)| self.describe_field(object, field));
                let of = of.map_or(String::new(), |what| format!(" of {what}"));
                (i, format!("has changed the same value{of}"))
            } else {
                let mut now: Vec<_> = others.iter().map(|id| shift.there(*id)).collect();
                now.extend(gone.iter().map(|i| shift.action(*i)));
                now.sort_unstable_by(|a, b| b.cmp(a));
                // Those that stay belong to somebody else, whose work is protected.
                for i in 0..left.len() {
                    let task = task.filter(|_| gone.contains(&i));
                    copy.give_to(shift.action(i), task.unwrap_or(ANOTHER_ACTION));
                }
                match copy.undo_steps(&now, &label, by, &HashSet::new(), |_| Ok(())) {
                    Ok(notices) if first.is_none() => break notices,
                    Err(EditError::UndoBlocked {
                        what,
                        blocking: Some(id),
                        ..
                    }) if shift.back(id) == of => ((id.time - of.time) as usize, what),
                    Err(EditError::UndoBlocked {
                        label,
                        who,
                        what,
                        blocking,
                    }) if first.is_none() => {
                        return Err(EditError::UndoBlocked {
                            label,
                            who,
                            what,
                            blocking: blocking.map(|id| shift.back(id)),
                        });
                    }
                    Err(error) if first.is_none() => return Err(error),
                    _ => return Err(refused(first, &gone).unwrap_or(EditError::NothingToUndo)),
                }
            };
            first.get_or_insert((needed, why));
            if !gone.insert(needed) || search.elapsed() > SEARCH {
                return Err(refused(first, &gone).unwrap_or(EditError::NothingToUndo));
            }
        };

        let label = match is_whole {
            true => label,
            false => label.replacen("Undo ", "Undo Part of ", 1),
        };
        let writes = std::mem::take(&mut copy.history.steps[start].change.writes);
        self.edit(ChangeKind::Undo(sorted), &label, |editor| {
            for write in writes {
                let origin = write.origin.map(|id| shift.back(id));
                editor.put_from(write.object, write.field, write.value, origin);
            }
            editor.settle();
            check(&editor.project)
        })?;
        Ok(notices)
    }

    /// The same project, as if each action of a step had been a change of its own.
    fn with_actions_apart(&self, shift: Shift) -> Editor {
        let mut copy = Editor::empty(self.me, self.session(), Clock::system());
        let parts = self.history.step(shift.of).map(Step::actions);
        let parts = parts.unwrap_or_default();
        // Later undos put back what the last one of them had written.
        let origin = |id: ChangeId, object, field| {
            let wrote = |action: &Action| {
                action.keys.contains(&(object, field))
                    || field == Field::DELETED && action.keys.contains(&(object, Field::BIRTH))
            };
            let part = Some(id).filter(|id| *id == shift.of);
            let part = part.and_then(|_| parts.iter().rposition(wrote));
            part.map_or_else(|| shift.there(id), |i| shift.action(i))
        };
        for step in &self.history.steps {
            let mut change = step.change.clone();
            for w in &mut change.writes {
                w.origin = w.origin.map(|id| origin(id, w.object, w.field));
            }
            match &mut change.kind {
                ChangeKind::Undo(ids) | ChangeKind::Kept(ids) | ChangeKind::Other(_, ids) => {
                    let apart = ids.iter().flat_map(|id| match *id == shift.of {
                        true => (0..parts.len()).rev().map(|i| shift.action(i)).collect(),
                        false => vec![shift.there(*id)],
                    });
                    *ids = apart.collect();
                }
                ChangeKind::Redo(id) | ChangeKind::GoBack(id) => *id = shift.there(*id),
                _ => {}
            }
            let mut changes = Vec::new();
            if change.id == shift.of {
                let writes = std::mem::take(&mut change.writes);
                for (i, action) in step.change.actions().into_iter().enumerate() {
                    let mut part = change.clone();
                    part.id = shift.action(i);
                    let own = action.writes.into_iter().map(|at| writes[at].clone());
                    part.writes = own.collect();
                    changes.push(part);
                }
            } else {
                change.id = shift.there(change.id);
                changes.push(change);
            }
            for change in changes {
                copy.merge(change, &mut Vec::new());
                if let Some(new) = copy.history.steps.last_mut() {
                    (new.number, new.former_number) = (step.number, step.former_number);
                }
            }
        }
        copy.project = Project::of(&copy.document);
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

/// One action of a step, see [`crate::change::Action`].
struct Action {
    name: String,
    keys: Mask,
    put_back: Vec<usize>,
}

impl Step {
    fn actions(&self) -> Vec<Action> {
        let actions = self.change.actions().into_iter().map(|action| {
            let writes = action.writes.into_iter().map(|at| &self.change.writes[at]);
            Action {
                name: action.name,
                keys: writes.map(|w| (w.object, w.field)).collect(),
                put_back: action.put_back,
            }
        });
        actions.collect()
    }
}

fn is_undone(id: ChangeId, keys: &Mask, undone: &Undone) -> bool {
    !keys.is_empty() && keys.iter().all(|key| undone.includes(id, *key))
}

/// An action that stays, though nobody knows any more what a value was between it and one that
/// goes. That is the last write of the two, or there is none if one of them put it back.
fn same_value(
    actions: &[Action],
    gone: &BTreeSet<usize>,
) -> Option<(usize, Option<(ObjectId, Field)>)> {
    let kept = || (0..actions.len()).rev().filter(|i| !gone.contains(i));
    let has_put_back = |i: usize, j: usize| actions[i].put_back.contains(&j);
    let mut pairs = kept().flat_map(|i| gone.iter().map(move |j| (i, *j)));
    if let Some((i, _)) = pairs.find(|(i, j)| has_put_back(*i, *j) || has_put_back(*j, *i)) {
        return Some((i, None));
    }
    kept().find_map(|i| {
        let keys = &actions[i].keys;
        let mut later = gone.range(i..).flat_map(|later| &actions[*later].keys);
        later.find_map(|&(object, field)| {
            // What an action has made and a later one deleted has no life of its own.
            let is_same = keys.contains(&(object, field))
                || field == Field::DELETED && keys.contains(&(object, Field::BIRTH));
            is_same.then_some((i, Some((object, field))))
        })
    })
}
