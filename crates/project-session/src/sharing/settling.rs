//! What has crossed in an alternative that is closed here. The open one is settled in every tick.
//! For the others, a thread reads the log, one after the other, and the song goes on meanwhile.
//!
//! What comes of it can be thrown away: it is only about the project as it was when the thread
//! began. Then nothing has happened, and it is tried again.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use moss_project_model::{ChangeId, EditConflict, EditError, Look, PersonId, Settled};

use super::pace::{Pace, Retry};
use crate::SessionError;
use crate::sounds::Task;
use crate::state::Core;

/// So many tries that an edit here has thrown away, one right after the other. Then there is a
/// pause: each of them reads the whole song.
pub(super) const IN_VAIN: u32 = 5;

/// In a busy song, a look comes so long after the first new number. A move to another server gives
/// others the time for it twice, because nobody there makes up for what they have not sent before.
const LATEST: Duration = Duration::from_secs(5);
const _: () = assert!(2 * LATEST.as_secs() <= super::CATCHING_UP.as_secs());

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

impl Default for Settling {
    fn default() -> Self {
        Self {
            looks: BTreeMap::new(),
            running: None,
            failures: BTreeMap::new(),
            pace: Pace::new(LATEST),
            in_vain: 0,
            #[cfg(test)]
            before_reading: None,
        }
    }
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
    /// `with_open`: also the open one, if nobody has looked yet what others still have to do there.
    pub fn left(&self, core: &Core, with_open: bool) -> Vec<ChangeId> {
        core.editor.to_settle(&self.looks, with_open)
    }

    /// Whose Moss still has to do something, for each one that was looked at.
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

    /// The song is about to leave. Somebody may have mended the disk for that.
    pub fn move_soon(&mut self) {
        self.pace.changed();
        for failure in self.failures.values_mut() {
            failure.retry.at = Instant::now();
        }
    }

    /// Once in a tick. A song that is to move has no time for a pause, and also needs to know of
    /// the open one what others still have to do.
    pub fn go_on(&mut self, core: &mut Core, is_recording: bool, is_moving: bool) -> Option<Told> {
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
        let is_time = self.pace.is_due() || is_moving && !self.pace.is_done();
        // Not in a gesture either, and never in a project that is only to be read.
        if is_time && !is_recording && core.editor.is_settled() {
            self.begin(core, is_moving);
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
        for id in self.left(core, false) {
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

    fn begin(&mut self, core: &Core, with_open: bool) {
        let left = self.left(core, with_open);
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
            Ok(Err(error @ EditError::Unreadable(_))) => {
                return self.failed(core, id, &error.into());
            }
            // It is damaged or too new, and stays so until something new belongs to it.
            Ok(Err(_)) => {
                self.looks.insert(id, look);
                return None;
            }
            // The thread did not start, or it has panicked. That says nothing about the song.
            Err(error) => return self.failed(core, id, &error),
        };
        let closed = core.editor.closed_changes();
        match core.editor.keep_settled(settled) {
            Ok(Some(kept)) => {
                core.changed.alternatives |= core.editor.closed_changes() > closed;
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
            Err(error) => self.failed(core, id, &error.into()),
        }
    }

    /// Several that fail for the same reason give one message. The open one gives none, because
    /// nothing is to be done there.
    fn failed(&mut self, core: &Core, id: ChangeId, error: &SessionError) -> Option<Told> {
        let why = error.to_string();
        let is_new =
            id != core.editor.alternative() && self.failures.values().all(|it| it.why != why);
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
