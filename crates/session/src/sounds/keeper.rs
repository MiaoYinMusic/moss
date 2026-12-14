//! Notices when the user has changed the settings of a plugin, and puts them into
//! the store.

use std::time::{Duration, Instant};

use moss_host::PluginError;
use moss_media::Store;
use moss_model::FileHash;

use super::live::reason;
use super::plugins::{LoadedPlugin, Reply, answer};
use super::task::Task;
use crate::state::{file_hash, media_hash};

/// A change is saved once there was none for this long.
const REST: Duration = Duration::from_secs(1);
/// Some plugins report changes all the time. Those are saved this often.
const LONGEST: Duration = Duration::from_secs(10);

/// Looks after one plugin, from the moment when it has its settings.
pub(super) struct Keeper {
    schedule: Schedule,
    /// The settings of the project, in the words of the plugin: some write the same
    /// ones in another way than they were given.
    known: Option<Vec<u8>>,
    /// The project has settings for this plugin. Otherwise it is as it starts.
    has_settings: bool,
    /// Its window was open since the last time. Plugins also report changes by
    /// themselves, for example some time after they were loaded. If these became
    /// edits, opening a project would change it, and make all renders old.
    was_open: bool,
    step: Step,
    /// The settings with these changes are needed now.
    hurry: Option<u32>,
    /// The last changes were none: it reports some without a reason, perhaps all
    /// the time.
    is_restless: bool,
    has_complained: bool,
}

enum Step {
    Idle,
    /// Asks for `known`.
    First(Reply<Vec<u8>>),
    Asking {
        reply: Reply<Vec<u8>>,
        changes: u32,
        /// What it said a moment ago.
        before: Option<Vec<u8>>,
    },
    Writing {
        file: Task<FileHash>,
        bytes: Vec<u8>,
        changes: u32,
    },
}

impl Keeper {
    pub fn new(plugin: &dyn LoadedPlugin, has_settings: bool, now: Instant) -> Self {
        Self {
            schedule: Schedule::new(plugin.changes(), now),
            known: None,
            has_settings,
            was_open: false,
            step: Step::First(plugin.save_state()),
            hurry: None,
            is_restless: false,
            has_complained: false,
        }
    }

    /// Returns new settings once they are in the store, or why that has failed.
    pub fn tick(
        &mut self,
        plugin: &dyn LoadedPlugin,
        store: &Store,
        now: Instant,
    ) -> Option<Result<FileHash, String>> {
        self.was_open |= plugin.is_editor_open();
        self.schedule.look(plugin.changes(), now);
        loop {
            match std::mem::replace(&mut self.step, Step::Idle) {
                Step::Idle => {
                    if self.hurry.is_none() && !self.schedule.is_due(now) {
                        return None;
                    }
                    self.step = self.ask(plugin, None);
                }
                Step::First(mut reply) => match answer(&mut reply) {
                    Some(settings) => self.known = settings.ok(),
                    None => {
                        self.step = Step::First(reply);
                        return None;
                    }
                },
                Step::Asking {
                    mut reply,
                    changes,
                    before,
                } => match answer(&mut reply) {
                    Some(Ok(bytes)) => {
                        self.step = self.judge(plugin, store, bytes, changes, before);
                    }
                    // Whoever looks at its health says the rest.
                    Some(Err(PluginError::Ended(_))) => {
                        self.hurry = None;
                        self.schedule.failed(now);
                        return None;
                    }
                    Some(Err(error)) => return self.fail(reason(error), now),
                    None => {
                        self.step = Step::Asking {
                            reply,
                            changes,
                            before,
                        };
                        return None;
                    }
                },
                Step::Writing {
                    file,
                    bytes,
                    changes,
                } => match file.poll() {
                    Some(Ok(file)) => {
                        self.is_restless = false;
                        self.finish(plugin, bytes, changes);
                        self.has_settings = true;
                        return Some(Ok(file));
                    }
                    Some(Err(error)) => {
                        let why = error.to_string();
                        return self.fail(why.trim_end_matches('.').to_owned(), now);
                    }
                    None => {
                        self.step = Step::Writing {
                            file,
                            bytes,
                            changes,
                        };
                        return None;
                    }
                },
            }
        }
    }

    fn ask(&self, plugin: &dyn LoadedPlugin, before: Option<Vec<u8>>) -> Step {
        Step::Asking {
            reply: plugin.save_state(),
            changes: plugin.changes(),
            before,
        }
    }

    /// Whether these settings are worth an edit.
    fn judge(
        &mut self,
        plugin: &dyn LoadedPlugin,
        store: &Store,
        bytes: Vec<u8>,
        changes: u32,
        before: Option<Vec<u8>>,
    ) -> Step {
        // Who has tried out something and gone back to the first sound has chosen it.
        // A newer version of the plugin may start with another one.
        let is_chosen = self.was_open && !self.has_settings;
        let is_new = self.known.as_ref() != Some(&bytes);
        if is_new && !self.was_open && before.is_none() {
            // Is it really another setting, or does it always say something else?
            return self.ask(plugin, Some(bytes));
        }
        let is_reliable = self.was_open || before.as_ref() == Some(&bytes);
        if !is_chosen && !(is_new && is_reliable) {
            self.is_restless = true;
            self.finish(plugin, bytes, changes);
            return Step::Idle;
        }
        let (store, content) = (store.clone(), bytes.clone());
        Step::Writing {
            file: Task::start(move |_| Ok(file_hash(store.put_bytes(&content, "state")?))),
            bytes,
            changes,
        }
    }

    fn finish(&mut self, plugin: &dyn LoadedPlugin, bytes: Vec<u8>, changes: u32) {
        self.known = Some(bytes);
        self.was_open = plugin.is_editor_open();
        self.schedule.saved(changes);
        // The number starts again after the greatest one.
        let is_enough = |wanted| changes.wrapping_sub(wanted) < u32::MAX / 2;
        if self.hurry.is_some_and(is_enough) {
            self.hurry = None;
        }
    }

    /// Returns the reason the first time.
    fn fail(&mut self, why: String, now: Instant) -> Option<Result<FileHash, String>> {
        self.hurry = None;
        self.schedule.failed(now);
        let is_first = !std::mem::replace(&mut self.has_complained, true);
        is_first.then_some(Err(why))
    }

    pub fn saved_revision(&self) -> u32 {
        self.schedule.saved
    }

    /// Saves what is not saved yet without waiting for a rest.
    pub fn hurry(&mut self, plugin: &dyn LoadedPlugin, now: Instant) {
        let changes = plugin.changes();
        self.schedule.look(changes, now);
        self.hurry = self.schedule.is_unsaved().then_some(changes);
    }

    /// Whether all that [`hurry`](Self::hurry) has asked for is done, or cannot be
    /// done.
    pub fn is_settled(&self) -> bool {
        self.hurry.is_none()
    }

    /// The settings have to go into another store than the one it has begun with.
    pub fn store_changed(&mut self) {
        // They still count as not saved, so it asks for them again.
        if let Step::Writing { .. } = self.step {
            self.step = Step::Idle;
        }
    }

    /// New settings may be in the project soon.
    pub fn is_unsaved(&self) -> bool {
        self.schedule.is_unsaved() && !self.schedule.has_failed && !self.is_restless
    }
}

/// Reads settings back. `None` if the store does not have them.
pub(super) fn read_settings(store: &Store, file: FileHash) -> Task<Option<Vec<u8>>> {
    let store = store.clone();
    Task::start(move |_| {
        let Some(path) = store.path(&media_hash(file)) else {
            return Ok(None);
        };
        match std::fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) => Err(crate::SessionError::Io(
                "The settings could not be read",
                error,
            )),
        }
    })
}

/// When to ask a plugin for its settings.
struct Schedule {
    /// The changes that the saved settings contain.
    saved: u32,
    seen: u32,
    changed_at: Instant,
    unsaved_since: Instant,
    retry_at: Instant,
    delay: Duration,
    has_failed: bool,
}

impl Schedule {
    fn new(changes: u32, now: Instant) -> Self {
        Self {
            saved: changes,
            seen: changes,
            changed_at: now,
            unsaved_since: now,
            retry_at: now,
            delay: REST,
            has_failed: false,
        }
    }

    fn look(&mut self, changes: u32, now: Instant) {
        if changes == self.seen {
            return;
        }
        if !self.is_unsaved() {
            self.unsaved_since = now;
        }
        self.seen = changes;
        self.changed_at = now;
    }

    fn is_unsaved(&self) -> bool {
        self.seen != self.saved
    }

    fn is_due(&self, now: Instant) -> bool {
        self.is_unsaved()
            && now >= self.retry_at
            && (now >= self.changed_at + REST || now >= self.unsaved_since + LONGEST)
    }

    fn saved(&mut self, changes: u32) {
        self.saved = changes;
        // Changes since then are at least as young.
        self.unsaved_since = self.changed_at;
        self.delay = REST;
        self.has_failed = false;
    }

    /// Some plugins can never save, others just need time to load a preset.
    fn failed(&mut self, now: Instant) {
        self.delay = (self.delay * 2).min(Duration::from_secs(60));
        self.retry_at = now + self.delay;
        self.has_failed = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_saved_after_a_rest_and_a_failure_is_tried_again() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut saves = Schedule::new(5, start);
        saves.look(5, at(9));
        assert!(!saves.is_due(at(9)), "as it was loaded");
        saves.look(6, at(10));
        assert!(!saves.is_due(at(10)));
        assert!(saves.is_due(at(11)));
        saves.failed(at(11));
        assert!(saves.is_unsaved());
        for (seconds, is_due) in [(12, false), (13, true)] {
            saves.look(6, at(seconds));
            assert_eq!(saves.is_due(at(seconds)), is_due);
        }
        let mut now = 13;
        for delay in [4, 8, 16, 32, 60, 60] {
            saves.failed(at(now));
            now += delay;
            assert!(!saves.is_due(at(now - 1)));
            assert!(saves.is_due(at(now)));
        }
        saves.saved(6);
        assert!(!saves.is_unsaved());
        assert!(!saves.is_due(at(now + 100)));
    }

    #[test]
    fn who_never_rests_is_saved_now_and_then() {
        let start = Instant::now();
        let at = |tenths: u64| start + Duration::from_millis(100 * tenths);
        let mut saves = Schedule::new(0, start);
        let mut saved = Vec::new();
        for tenth in 1..=250 {
            saves.look(tenth as u32, at(tenth));
            if saves.is_due(at(tenth)) {
                saves.saved(tenth as u32);
                saved.push(tenth);
            }
        }
        assert_eq!(saved, [101, 202]);
    }
}
