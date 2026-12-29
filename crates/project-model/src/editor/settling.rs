//! Settle crossed edits in an alternative that nobody here has open. A copy does the work on any
//! thread, and the open song only writes down what has come of it.

use std::collections::BTreeSet;

use super::{Clock, NOT_SAVED};
use crate::alternatives::NOT_THERE;
use crate::project_folder::{Logged, ReadLater};
use crate::{ChangeId, EditConflict, EditError, Editor, PersonId};

/// All that [`Self::settle`] needs of the open project. See [`Editor::plan_settling`].
pub struct ToSettle {
    id: ChangeId,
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
    /// Of the log that was read.
    length: u64,
    /// In the order in which an open song would have written them.
    pub(crate) records: Vec<Logged>,
    objects: u64,
    next_number: u64,
    /// The last time that the clock has given.
    last: u64,
    kept: Kept,
}

/// What is known of a closed alternative that was settled.
pub struct Kept {
    /// What the authors of edits here should know, as [`Editor::settle_crossings`] says it for
    /// the open one. It is said only once.
    pub told: Vec<EditConflict>,
    /// Whose Moss still has to take something back there, see [`Editor::awaited`].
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
        Ok(Settled {
            id: self.id,
            length: self.log.length(),
            records: copy.records.take().unwrap_or_default(),
            objects: self.objects,
            next_number: copy.next_number,
            last: copy.clock.last,
            kept: Kept {
                told,
                awaited: copy.awaited(),
            },
        })
    }
}

impl Editor {
    /// Begins to settle a closed alternative, see [`Self::settle_crossings`]. This reads nothing
    /// yet and changes nothing.
    ///
    /// Only one at a time: two copies of the same log take the same edit back under the same id.
    pub fn plan_settling(&self, id: ChangeId) -> Result<ToSettle, EditError> {
        self.between_gestures()?;
        if !self.alternatives.is_there(id) {
            return Err(NOT_THERE);
        }
        Ok(ToSettle {
            id,
            log: self.folder.as_ref().ok_or(NOT_SAVED)?.read_later(),
            me: self.me,
            session: self.session,
            clock: self.clock.clone(),
            objects: self.objects,
            next_number: self.next_number,
        })
    }

    /// Writes down what a copy has settled, all of it or nothing. The open song stays as it is.
    ///
    /// None, and nothing has happened, if it is not about the project as it is now, or if nobody
    /// can edit now, as in a gesture. Then plan it again. So it is after an error of the disk.
    pub fn keep_settled(&mut self, settled: Settled) -> Result<Option<Kept>, EditError> {
        // Whatever was written meanwhile can have used the same ids, or decide something else.
        let is_current =
            self.saved()?.log_length() == settled.length && self.objects == settled.objects;
        let is_open = self.alternatives.open == settled.id;
        if !is_current || is_open || !self.can_edit_by_itself() {
            return Ok(None);
        }
        let written = self.saved()?.append_settled(&settled.records);
        written.map_err(EditError::Disk)?;
        // Tries that came to nothing can have used up some here, too.
        self.next_number = self.next_number.max(settled.next_number);
        self.clock.see(settled.last);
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
