//! What has crossed in an alternative that is closed here. The open one is settled in every tick.
//! For the others, a thread reads the log, one after the other, and the song goes on meanwhile.
//!
//! What comes of it can be thrown away: it is only about the project as it was when the thread
//! began. Then nothing has happened, and it is tried again.

use std::collections::{BTreeMap, BTreeSet};

use moss_project_model::{ChangeId, EditConflict, EditError, Look, PersonId, Settled};

use super::pace::Pace;
use crate::SessionError;
use crate::sounds::Task;
use crate::state::Core;

#[derive(Default)]
pub(super) struct Settling {
    /// See [`moss_project_model::Editor::to_settle`].
    pub looks: BTreeMap<ChangeId, Look>,
    /// Whose Moss still has to take something back there, as it was at the last look.
    awaited: BTreeMap<ChangeId, BTreeSet<PersonId>>,
    /// Never two: both would give the same ids to what they take back. And each needs as much
    /// memory as an open song.
    running: Option<Running>,
    /// Why the last one did not work, if the disk or this computer is the reason.
    failure: Option<String>,
    /// When to look again. A move does not wait for that.
    pub pace: Pace,
    /// The next thread does this before it reads.
    #[cfg(test)]
    pub before_reading: Option<Box<dyn FnOnce() + Send>>,
}

struct Running {
    id: ChangeId,
    look: Look,
    task: Task<Result<Settled, EditError>>,
}

/// What the authors of edits here should know of a closed alternative.
pub(crate) type Told = (ChangeId, Vec<EditConflict>);

impl Settling {
    /// Something has got a number.
    pub fn project_changed(&mut self) {
        self.pace.changed();
    }

    /// The closed ones that are still to be settled. Goes through the whole list of changes.
    pub fn left(&self, core: &Core) -> Vec<ChangeId> {
        core.editor.to_settle(&self.looks)
    }

    /// Whose Moss still has to take something back, for each closed one.
    pub fn awaited(&self) -> impl Iterator<Item = (ChangeId, &BTreeSet<PersonId>)> {
        self.awaited.iter().map(|(id, people)| (*id, people))
    }

    #[cfg(test)]
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    /// Once in a tick. `at_once` is without a pause before the next one.
    pub fn go_on(&mut self, core: &mut Core, is_recording: bool, at_once: bool) -> Option<Told> {
        let mut told = None;
        if let Some(running) = &self.running {
            let result = running.task.poll()?;
            let running = self.running.take()?;
            told = match is_recording {
                // The recording has begun since. It is compared with what has come when it ends.
                true => self.try_again(),
                false => self.keep(core, running, result),
            };
        }
        let is_time = self.pace.is_due() || at_once && !self.pace.is_done();
        // Not in a gesture either, and never in a project that is only to be read.
        if is_time && !is_recording && core.editor.is_settled() {
            self.begin(core);
        }
        told
    }

    /// Settles all that is left, and waits for that. What the disk refuses stays as it is.
    pub fn finish(&mut self, core: &mut Core) -> Vec<Told> {
        // This one has not begun with what is here now.
        self.running = None;
        let mut told = Vec::new();
        if !core.editor.is_settled() {
            return told;
        }
        for id in self.left(core) {
            if self.start(core, id)
                && let Some(running) = self.running.take()
            {
                let result = running.task.wait();
                told.extend(self.keep(core, running, result));
            }
        }
        told
    }

    fn begin(&mut self, core: &Core) {
        let next = self.left(core).first().copied();
        if !next.is_some_and(|id| self.start(core, id)) {
            self.pace.done();
        }
    }

    fn start(&mut self, core: &Core, id: ChangeId) -> bool {
        let Ok(plan) = core.editor.plan_settling(id) else {
            return false;
        };
        let look = plan.look.clone();
        #[cfg(test)]
        let before_reading = self.before_reading.take();
        let task = Task::start(move |_| {
            #[cfg(test)]
            if let Some(work) = before_reading {
                work();
            }
            Ok(plan.settle())
        });
        self.running = Some(Running { id, look, task });
        true
    }

    fn keep(
        &mut self,
        core: &mut Core,
        running: Running,
        result: Result<Result<Settled, EditError>, SessionError>,
    ) -> Option<Told> {
        let Running { id, look, .. } = running;
        let settled = match result {
            Ok(Ok(settled)) => settled,
            Ok(Err(error @ EditError::Unreadable(_))) => return self.failed(&error.into()),
            // It is damaged or too new, and stays so until something new belongs to it.
            Ok(Err(_)) => {
                self.looks.insert(id, look);
                self.awaited.remove(&id);
                return None;
            }
            // The thread did not start, or it has panicked. That says nothing about the song.
            Err(error) => return self.failed(&error),
        };
        match core.editor.keep_settled(settled) {
            Ok(Some(kept)) => {
                self.failure = None;
                self.looks.insert(id, look);
                self.awaited.insert(id, kept.awaited);
                Some((id, kept.told))
            }
            Ok(None) => self.try_again(),
            Err(error) => self.failed(&error.into()),
        }
    }

    fn failed(&mut self, error: &SessionError) -> Option<Told> {
        self.failure = Some(error.to_string());
        self.try_again()
    }

    /// After the next pause. Somebody works, and could be faster again and again.
    fn try_again(&mut self) -> Option<Told> {
        self.pace.done();
        self.pace.changed();
        None
    }
}
