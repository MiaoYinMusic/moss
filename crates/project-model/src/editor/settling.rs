//! Settle crossed edits in an alternative that nobody here has open. A copy does the work on any
//! thread, and the open song only writes down what has come of it.

use std::collections::{BTreeMap, BTreeSet};

use super::{Clock, NOT_SAVED};
use crate::alternatives::{NOT_THERE, Stored};
use crate::project_folder::{LogState, Logged, ReadLater};
use crate::{ChangeId, EditConflict, EditError, Editor, PersonId};

/// What was there when a closed alternative was settled the last time. See [`Editor::to_settle`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Look {
    /// How many changes all alternatives had together.
    count: usize,
    /// Up to which number of the server they were all there. See [`Editor::seen`].
    seen: u64,
    /// Everything that belongs to this one had such a number, or can never have one.
    is_complete: bool,
    /// For whoever keeps it: [`Kept::awaited`].
    pub awaited: BTreeSet<PersonId>,
}

/// All that [`Self::settle`] needs of the open project. See [`Editor::plan_settling`].
pub struct ToSettle {
    /// To remember if it is kept, or if it can never be settled as it is now.
    pub look: Look,
    id: ChangeId,
    read: LogState,
    log: ReadLater,
    me: PersonId,
    session: u64,
    clock: Clock,
    objects: u64,
    next_number: u64,
}

/// What has come of it, for [`Editor::keep_settled`]. Nobody has it yet.
pub struct Settled {
    id: ChangeId,
    read: LogState,
    /// In the order in which an open song would have written them.
    pub(crate) records: Vec<Logged>,
    objects: u64,
    next_number: u64,
    pub(crate) kept: Kept,
}

/// What is known of a closed alternative that was settled.
pub struct Kept {
    /// What the authors of edits here should know, as [`Editor::settle_crossings`] says it for
    /// the open one. It is said only once.
    pub told: Vec<EditConflict>,
    /// Whose Moss still has to take something back there or to make it again.
    pub awaited: BTreeSet<PersonId>,
}

impl ToSettle {
    /// Reads the alternative and settles it, on any thread. This is what takes time. If it
    /// fails, nothing has happened. [`EditError::Unreadable`] is the disk. After any other error,
    /// it fails again until something new has come.
    pub fn settle(self) -> Result<Settled, EditError> {
        let log = self.log.read().map_err(EditError::Unreadable)?;
        let mut copy = Editor::read(self.me, self.session, self.clock, log, self.id)?;
        (copy.objects, copy.next_number) = (self.objects, self.next_number);
        copy.records = Some(Vec::new());
        let told = copy.settle_crossings()?;
        let records = copy.records.take().unwrap_or_default();
        let (next_number, mut awaited) = (copy.next_number, copy.awaited());
        awaited.extend(copy.who_has_more_to_do());
        Ok(Settled {
            id: self.id,
            read: self.read,
            records,
            objects: self.objects,
            next_number,
            kept: Kept { told, awaited },
        })
    }
}

impl Editor {
    /// The closed alternatives in which something may have to be settled, the oldest first, also
    /// deleted ones. `looks` are those at the ones that were settled since the server is the same.
    ///
    /// What has crossed is only decided when it has a number. So it takes a new number, and one
    /// that says something about this alternative: it was missing there at the last look, or it is
    /// that of a change that has come since. Most of the time, that is so for none of them, but
    /// this can go through the whole list of changes: do not ask in every frame.
    ///
    /// `with_open`: also the open one, for whoever needs [`Kept::awaited`] of it. Nothing else
    /// comes of that.
    pub fn to_settle(&self, looks: &BTreeMap<ChangeId, Look>, with_open: bool) -> Vec<ChangeId> {
        let mut ids: Vec<_> = self.alternatives.ids().collect();
        ids.retain(|id| {
            let last = looks.get(id).map_or(0, |look| look.seen);
            (with_open || *id != self.alternatives.open) && last != self.seen
        });
        let looks = |id: &ChangeId| looks.get(id);
        let Some(first) = ids.iter().filter_map(looks).map(|look| look.count).min() else {
            return ids;
        };
        let new: Vec<_> = self.stored().skip(first).collect();
        ids.retain(|id| {
            looks(id).is_none_or(|look| {
                let mut new = new.iter().skip(look.count - first);
                !look.is_complete || new.any(|it| self.belongs(it, *id))
            })
        });
        ids
    }

    fn belongs(&self, it: &Stored, to: ChangeId) -> bool {
        self.alternatives
            .belongs(it.change, it.change.made_in(), to)
    }

    pub(super) fn stored(&self) -> impl Iterator<Item = Stored<'_>> {
        self.alternatives.with(&self.history.steps)
    }

    fn look(&self, id: ChangeId) -> Look {
        let is_decided = |it: &Stored| match it.number {
            Some(number) => number <= self.seen,
            // The server never takes such a one.
            None => it.change.is_too_large(),
        };
        Look {
            count: self.alternatives.count() + self.history.steps.len(),
            seen: self.seen,
            is_complete: (self.stored()).all(|it| is_decided(&it) || !self.belongs(&it, id)),
            awaited: BTreeSet::new(),
        }
    }

    /// Begins to settle a closed alternative, see [`Self::settle_crossings`]. This reads nothing
    /// yet and changes nothing.
    ///
    /// Only one at a time: two copies of the same log take the same edit back under the same id.
    pub fn plan_settling(&self, id: ChangeId) -> Result<ToSettle, EditError> {
        self.between_gestures()?;
        if !self.alternatives.is_there(id) {
            return Err(NOT_THERE);
        }
        let folder = self.folder.as_ref().ok_or(NOT_SAVED)?;
        Ok(ToSettle {
            look: self.look(id),
            id,
            read: folder.log_state(),
            log: folder.read_later(),
            me: self.me,
            session: self.session,
            clock: self.clock.clone(),
            objects: self.objects,
            next_number: self.next_number,
        })
    }

    /// Writes down what a copy has settled, all of it or nothing. The open song stays as it is,
    /// also if the copy was of that one.
    ///
    /// None if it is not about the project as it is now, or if nobody can edit now, as in a
    /// gesture. Then nothing has happened, just as after an error, and it has to be planned again.
    pub fn keep_settled(&mut self, settled: Settled) -> Result<Option<Kept>, EditError> {
        // Whatever was written meanwhile can have used the same ids, or decide something else.
        let is_current =
            self.saved()?.log_state() == settled.read && self.objects == settled.objects;
        if !is_current || !self.can_settle_elsewhere() {
            return Ok(None);
        }
        if self.alternatives.open == settled.id {
            let awaited = settled.kept.awaited;
            return Ok(Some(Kept {
                told: Vec::new(),
                awaited,
            }));
        }
        let written = self.saved()?.append_settled(&settled.records);
        written.map_err(EditError::Disk)?;
        // An edit here that came to nothing can have used up more of them.
        self.next_number = self.next_number.max(settled.next_number);
        let mut touched = Vec::new();
        for record in settled.records {
            if let Logged::Change(change) = record {
                self.outgoing.push(change.clone());
                self.add(change, &mut touched);
            }
        }
        assert!(touched.is_empty(), "it was about another alternative");
        Ok(Some(settled.kept))
    }
}
