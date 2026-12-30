//! What has crossed in an alternative that is closed here. The open one is settled in every tick.
//! For the others, a thread reads the log, one after the other, and the song goes on meanwhile.
//!
//! What comes of it can be thrown away: it is only about the project as it was when the thread
//! began. Then nothing has happened, and it is tried again.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use moss_project_model::{ChangeId, EditConflict, EditError, Look, PersonId, Settled};

use super::pace::{Pace, Retry};
use crate::SessionError;
use crate::sounds::Task;
use crate::state::Core;

/// So many tries that an edit here has thrown away, one right after the other. Then there is a
/// pause: each of them reads the whole song.
pub(super) const IN_VAIN: u32 = 5;

#[derive(Default)]
pub(super) struct Settling {
    /// See [`moss_project_model::Editor::to_settle`].
    pub looks: BTreeMap<ChangeId, Look>,
    /// Never two: both would give the same ids to what they take back. And each needs as much
    /// memory as an open song.
    running: Option<Running>,
    /// Those that did not work at the last look, because of the disk or of this computer.
    pub failures: BTreeMap<ChangeId, Failure>,
    /// When to look again. A move does not wait for that.
    pub pace: Pace,
    /// How many tries have been thrown away since the last pause.
    in_vain: u32,
    /// The next thread does this before it reads.
    #[cfg(test)]
    pub before_reading: Option<Box<dyn FnOnce() + Send>>,
}

struct Running {
    id: ChangeId,
    look: Look,
    task: Task<Result<Settled, EditError>>,
}

pub(super) struct Failure {
    why: String,
    pub retry: Retry,
}

/// What the authors of edits here should know of a closed alternative, or why nobody can say it. Of
/// each reason they hear once, although it is tried again and again.
pub(crate) type Told = (ChangeId, Result<Vec<EditConflict>, String>);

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
        self.looks.iter().map(|(id, look)| (*id, &look.awaited))
    }

    #[cfg(test)]
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    pub fn failure(&self) -> Option<&str> {
        self.failures.values().next().map(|it| it.why.as_str())
    }

    /// Somebody waits for it, and may have mended the disk.
    pub fn try_now(&mut self) {
        for failure in self.failures.values_mut() {
            failure.retry.at = Instant::now();
        }
    }

    /// Once in a tick. `at_once` is without a pause before the next one.
    pub fn go_on(&mut self, core: &mut Core, is_recording: bool, at_once: bool) -> Option<Told> {
        let mut told = None;
        if let Some(running) = &self.running {
            let result = running.task.poll()?;
            let running = self.running.take()?;
            told = match is_recording {
                // The recording has begun since. It is compared with what has come when it ends.
                true => None,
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

    /// Settles all that is left, and waits for that. What the disk refuses stays as it is, and says
    /// so each time.
    pub fn finish(&mut self, core: &mut Core) -> Vec<Told> {
        // This one has not begun with what is here now.
        self.running = None;
        let mut told = Vec::new();
        if !core.editor.is_settled() {
            return told;
        }
        for id in self.left(core) {
            self.failures.clear();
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
        let left = self.left(core);
        self.failures.retain(|id, _| left.contains(id));
        let now = Instant::now();
        let may_work = |id: &&ChangeId| {
            let failure = self.failures.get(id);
            failure.is_none_or(|it| it.retry.at <= now)
        };
        match left.iter().find(may_work) {
            Some(id) if self.start(core, *id) => {}
            None if !left.is_empty() => self.wait_again(),
            _ => self.pace.done(),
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
        let Running { id, mut look, .. } = running;
        let settled = match result {
            Ok(Ok(settled)) => settled,
            Ok(Err(error @ EditError::Unreadable(_))) => return self.failed(id, &error.into()),
            // It is damaged or too new, and stays so until something new belongs to it.
            Ok(Err(_)) => {
                self.looks.insert(id, look);
                return None;
            }
            // The thread did not start, or it has panicked. That says nothing about the song.
            Err(error) => return self.failed(id, &error),
        };
        match core.editor.keep_settled(settled) {
            Ok(Some(kept)) => {
                self.in_vain = 0;
                look.awaited = kept.awaited;
                self.looks.insert(id, look);
                Some((id, Ok(kept.told)))
            }
            Ok(None) => {
                self.in_vain += 1;
                if self.in_vain >= IN_VAIN {
                    self.wait_again();
                }
                None
            }
            Err(error) => self.failed(id, &error.into()),
        }
    }

    /// Several that fail for the same reason give one message.
    fn failed(&mut self, id: ChangeId, error: &SessionError) -> Option<Told> {
        let why = error.to_string();
        let is_new = self.failures.values().all(|it| it.why != why);
        let retry = Retry::after(self.failures.get(&id).map(|it| &it.retry));
        let told = is_new.then(|| (id, Err(why.clone())));
        self.failures.insert(id, Failure { why, retry });
        told
    }

    /// Until the next pause.
    fn wait_again(&mut self) {
        self.in_vain = 0;
        self.pace.done();
        self.pace.changed();
    }
}
