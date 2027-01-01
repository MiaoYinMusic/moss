//! Notices when the user has changed the settings of a plugin, and puts them into
//! the store.

use std::io::{self, Read};
use std::path::Path;
#[cfg(test)]
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use moss_media_files::Store;
use moss_plugin_host::PluginError;
use moss_project_model::FileHash;

use super::live_instance::reason;
use super::{LoadedPlugin, Reply, answer};
use crate::sounds::background_task::Task;
use crate::state::{file_hash, media_hash};

/// A change is saved once there was none for this long.
pub(super) const REST: Duration = Duration::from_secs(1);
/// Some plugins report changes all the time. Those are saved this often.
pub(super) const LONGEST: Duration = Duration::from_secs(10);

/// Looks after one plugin, from the moment when it has its settings.
pub(in crate::sounds) struct PluginStateSaver {
    schedule: Schedule,
    /// The settings of the project, in the words of the plugin: some write the same
    /// ones in another way than they were given.
    known: Option<Vec<u8>>,
    /// The project has settings for this plugin. Otherwise it is as it starts.
    has_settings: bool,
    /// The project has to know how it has started, because some plugins start with
    /// another sound every time.
    first: First,
    /// Its window was open since the last time. Plugins also report changes by
    /// themselves, for example some time after they were loaded. If these became
    /// edits, opening a project would change it, and make all renders old.
    was_open: bool,
    step: Step,
    // An explicit edit is already known to be intentional. Save its exact
    // snapshot even with the window closed.
    author: Option<crate::AgentEdit>,
    /// The settings with these changes are needed now.
    hurry: Option<u32>,
    /// The last reported change did not produce new settings.
    is_restless: bool,
    /// Asked without a reported change. What it says then counts only if it says it twice.
    is_look: bool,
    /// Read again after the current snapshot. An older reply can have the same change count.
    look_after_pending: bool,
    /// `None` until a save failure has been reported.
    warned_about_route: Option<bool>,
    after_refusal: bool,
    #[cfg(test)]
    hold_next_write: Option<(Sender<()>, Receiver<()>)>,
}

enum First {
    /// The project has settings already, or cannot have these.
    Done,
    Open,
    Writing(Task<FileHash>),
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

impl PluginStateSaver {
    pub fn new(plugin: &dyn LoadedPlugin, has_settings: bool, now: Instant) -> Self {
        Self {
            schedule: Schedule::new(plugin.changes(), now),
            known: None,
            has_settings,
            first: if has_settings {
                First::Done
            } else {
                First::Open
            },
            was_open: false,
            step: Step::First(plugin.save_state()),
            author: None,
            hurry: None,
            is_restless: false,
            is_look: false,
            look_after_pending: false,
            warned_about_route: None,
            after_refusal: false,
            #[cfg(test)]
            hold_next_write: None,
        }
    }

    pub(super) fn after_refusal(plugin: &dyn LoadedPlugin, now: Instant) -> Self {
        let mut keeper = Self::new(plugin, true, now);
        keeper.after_refusal = true;
        keeper
    }

    pub(super) fn discard_pending(&mut self, plugin: &dyn LoadedPlugin, now: Instant) {
        self.step = Step::Idle;
        self.first = First::Done;
        self.author = None;
        self.hurry = None;
        self.look_after_pending = false;
        self.schedule = Schedule::new(plugin.changes(), now);
    }

    #[cfg(test)]
    pub(in crate::sounds) fn hold_next_write(&mut self) -> (Receiver<()>, Sender<()>) {
        let (started, snapshot) = mpsc::channel();
        let (release, held) = mpsc::channel();
        self.hold_next_write = Some((started, held));
        (snapshot, release)
    }

    pub fn is_baseline(&self, bytes: &[u8]) -> bool {
        self.known.as_deref() == Some(bytes)
    }

    pub fn ready(&self, plugin: &dyn LoadedPlugin) -> bool {
        // First only establishes a comparison baseline. A confirmed edit
        // supplies its own baseline, and undo can discard the old one.
        // Where that has to be what the plug-in started with, it comes first.
        matches!(self.step, Step::Idle | Step::First(_))
            && !self.waits_for_first()
            && self.author.is_none()
            && self.schedule.saved == plugin.changes()
    }

    pub fn capture(&mut self, revision: u32, state: Reply<Vec<u8>>, by: crate::AgentEdit) {
        debug_assert!(matches!(self.step, Step::Idle | Step::First(_)));
        self.hurry = Some(revision);
        self.author = Some(by);
        self.step = Step::Asking {
            reply: state,
            changes: revision,
            before: None,
        };
    }

    pub fn pending_task(&self) -> Option<u64> {
        self.author.as_ref().map(|by| by.agent.task)
    }

    pub fn take_author(&mut self) -> Option<crate::AgentEdit> {
        self.author.take()
    }

    /// Whether the project does not have the first settings yet, and can get them.
    pub fn waits_for_first(&self) -> bool {
        !matches!(self.first, First::Done)
    }

    /// Whether the user is about to replace them.
    pub fn is_changed_by_hand(&self) -> bool {
        self.was_open && self.schedule.is_unsaved()
    }

    /// Returns the settings that the plugin has started with, once they are in the
    /// store. Call it as long as the project has none.
    pub fn first(&mut self, store: &Store) -> Option<FileHash> {
        if let Some(bytes) = &self.known
            && matches!(self.first, First::Open)
        {
            let content = bytes.clone();
            self.first = First::Writing(self.write(store, content));
        }
        let First::Writing(file) = &self.first else {
            return None;
        };
        let file = file.poll()?;
        self.first = First::Done;
        self.has_settings |= file.is_ok();
        // Who cannot write says so when there is something to lose.
        file.ok()
    }

    /// Returns new settings once they are in the store, or why that has failed.
    pub fn tick(
        &mut self,
        plugin: &dyn LoadedPlugin,
        store: &Store,
        now: Instant,
        parameters_are_set: bool,
    ) -> Option<Result<FileHash, String>> {
        self.was_open |= plugin.is_editor_open();
        self.schedule.look(plugin.changes(), now);
        loop {
            match std::mem::replace(&mut self.step, Step::Idle) {
                Step::Idle => {
                    // Undo goes back to these, so they have to be there before.
                    if let First::Writing(_) = self.first {
                        return None;
                    }
                    if parameters_are_set && std::mem::take(&mut self.look_after_pending) {
                        self.look(plugin);
                    }
                    if self.hurry.is_none() && !self.schedule.is_due(now) {
                        return None;
                    }
                    self.step = Self::ask(plugin, plugin.changes(), None);
                }
                Step::First(mut reply) => match answer(&mut reply) {
                    Some(settings) => {
                        self.known = settings.ok();
                        if self.known.is_none() {
                            self.first = First::Done;
                        }
                    }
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
                        self.step = self.judge(plugin, store, bytes, changes, before, now);
                    }
                    // Whoever looks at its health says the rest.
                    Some(Err(PluginError::Ended(_))) => {
                        self.author = None;
                        self.hurry = None;
                        self.schedule.failed(now);
                        return None;
                    }
                    Some(Err(error)) => {
                        self.fail(now);
                        return Some(Err(reason(error)));
                    }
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
                        self.after_refusal = false;
                        self.known = Some(bytes);
                        self.finish(plugin, changes, now);
                        self.has_settings = true;
                        self.first = First::Done;
                        return Some(Ok(file));
                    }
                    Some(Err(error)) => {
                        self.fail(now);
                        let why = error.to_string();
                        return Some(Err(why.trim_end_matches('.').to_owned()));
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

    fn ask(plugin: &dyn LoadedPlugin, changes: u32, before: Option<Vec<u8>>) -> Step {
        Step::Asking {
            reply: plugin.save_state(),
            changes,
            before,
        }
    }

    /// Whether these settings are worth an edit.
    fn judge(
        &mut self,
        plugin: &dyn LoadedPlugin,
        store: &Store,
        mut bytes: Vec<u8>,
        changes: u32,
        mut before: Option<Vec<u8>>,
        now: Instant,
    ) -> Step {
        // Another turn can reach the host before it takes the queued
        // snapshot. If both reads return the same block, there is no
        // separate state that the agent can safely undo.
        if self.author.is_some() && plugin.changes() != changes {
            let Some(ordered) = before.take() else {
                return Step::Asking {
                    reply: plugin.save_state(),
                    changes,
                    before: Some(bytes),
                };
            };
            if ordered == bytes {
                self.author = None;
                self.was_open = true;
            }
            bytes = ordered;
        }
        let unreported = changes == self.schedule.saved;
        if self.after_refusal && unreported && self.author.is_none() && self.known.is_none() {
            // The first readable state can still be the sound left by the refusal.
            self.known = Some(bytes);
            self.finish(plugin, changes, now);
            return Step::Idle;
        }
        // Some settings are different each time, also if nobody has turned anything.
        let is_by_hand = self.was_open && !(unreported && (self.is_look || self.after_refusal));
        // Who has tried out something and gone back to the first sound has chosen it.
        // A newer version of the plugin may start with another one.
        let is_chosen = is_by_hand && !self.has_settings;
        let is_new = self.known.as_ref() != Some(&bytes);
        if self.author.is_none() && is_new && !is_by_hand && before.is_none() {
            // A report during confirmation cannot make the two snapshots agree.
            return Self::ask(plugin, changes, Some(bytes));
        }
        let is_reliable = is_by_hand || before.as_ref() == Some(&bytes);
        if self.author.is_none() && !is_chosen && !(is_new && is_reliable) {
            let unconfirmed = self.is_look && is_new && before.is_some();
            if !unreported {
                self.is_restless = true;
            }
            self.finish(plugin, changes, now);
            if unconfirmed && self.schedule.is_unsaved() {
                self.schedule.failed(now);
            }
            return Step::Idle;
        }
        Step::Writing {
            file: self.write(store, bytes.clone()),
            bytes,
            changes,
        }
    }

    fn write(&mut self, store: &Store, bytes: Vec<u8>) -> Task<FileHash> {
        let store = store.clone();
        #[cfg(test)]
        let held = self.hold_next_write.take();
        Task::start(move |_| {
            #[cfg(test)]
            if let Some((started, held)) = held {
                let _ = started.send(());
                let _ = held.recv();
            }
            Ok(file_hash(store.put_bytes(&bytes, "state")?))
        })
    }

    fn finish(&mut self, plugin: &dyn LoadedPlugin, changes: u32, now: Instant) {
        self.is_look = false;
        self.schedule.look(plugin.changes(), now);
        self.schedule.saved(changes);
        // A reply only accounts for changes up to its own revision.
        self.was_open = plugin.is_editor_open() || self.was_open && self.schedule.is_unsaved();
        // The number starts again after the greatest one.
        let is_enough = |wanted| changes.wrapping_sub(wanted) < u32::MAX / 2;
        if self.hurry.is_some_and(is_enough) {
            self.hurry = None;
        }
    }

    fn fail(&mut self, now: Instant) {
        self.author = None;
        self.hurry = None;
        self.is_look = false;
        self.schedule.failed(now);
    }

    /// The project could not write down the last settings, so they are asked for again.
    pub fn not_saved(&mut self, now: Instant) {
        self.known = None;
        self.was_open = true;
        self.schedule.saved = self.schedule.saved.wrapping_sub(1);
        self.schedule.failed(now);
    }

    /// Tell the user once, and again if a route now waits for the settings.
    pub(super) fn report_failure(&mut self, route_waits: bool) -> bool {
        if let Some(warned_about_route) = self.warned_about_route
            && (!route_waits || warned_about_route)
        {
            return false;
        }
        self.warned_about_route = Some(route_waits);
        true
    }

    pub(super) fn clear_route_warning(&mut self) {
        if let Some(warned_about_route) = &mut self.warned_about_route {
            *warned_about_route = false;
        }
    }

    /// Whether nothing is under way, so that the settings can be asked for.
    pub fn is_idle(&self) -> bool {
        matches!(self.step, Step::Idle) && !self.waits_for_first() && self.author.is_none()
    }

    pub fn is_saved(&self, plugin: &dyn LoadedPlugin) -> bool {
        self.schedule.saved == plugin.changes()
    }

    /// Somebody has turned something since the last time that it was saved. Plug-ins also
    /// report changes of their own.
    pub fn is_touched(&self, plugin: &dyn LoadedPlugin) -> bool {
        (self.was_open || plugin.is_editor_open()) && !self.is_saved(plugin)
    }

    /// Whether the last answer had nothing new in it, although it had reported a change.
    pub fn is_restless(&self) -> bool {
        self.is_restless
    }

    /// Whether it has reported changes for so long without a rest.
    pub fn is_busy(&self, so_long: Duration, now: Instant) -> bool {
        now < self.schedule.changed_at + REST && now >= self.schedule.busy_since + so_long
    }

    pub fn has_failed(&self) -> bool {
        self.schedule.has_failed
    }

    /// Another build takes over: save what it says now, whoever has changed it.
    pub fn save_for_rebuild(&mut self, plugin: &dyn LoadedPlugin) {
        let changes = plugin.changes();
        self.was_open = true;
        self.hurry = Some(changes);
        self.step = Self::ask(plugin, changes, None);
    }

    /// Saves what is not saved yet without waiting for a rest. Whoever has asked with
    /// [`look`](Self::look) still gets an answer.
    pub fn hurry(&mut self, plugin: &dyn LoadedPlugin, now: Instant) {
        let changes = plugin.changes();
        self.schedule.look(changes, now);
        self.hurry = (self.is_look || self.schedule.is_unsaved()).then_some(changes);
    }

    /// Asks for the settings although no change was reported: plug-ins do not tell all that
    /// somebody does in their windows.
    pub fn look(&mut self, plugin: &dyn LoadedPlugin) {
        self.hurry = Some(plugin.changes());
        self.is_look = true;
    }

    pub fn look_after_pending(&mut self) {
        self.look_after_pending = true;
    }

    pub fn is_hurrying(&self) -> bool {
        self.hurry.is_some()
    }

    /// Whether the requested reads and saves are done, or cannot be done.
    pub fn is_settled(&self) -> bool {
        !self.is_hurrying() && !self.look_after_pending
    }

    /// How far it is from [`is_settled`](Self::is_settled), and from having the first settings
    /// if those are due. Each answer brings it closer.
    pub fn steps_left(&self, first_is_due: bool) -> usize {
        let first = match self.first {
            First::Open if first_is_due => 2,
            First::Writing(_) if first_is_due => 1,
            _ => 0,
        };
        let next = match self.step {
            _ if self.is_settled() => 0,
            Step::Writing { .. } => 1,
            Step::Asking {
                before: Some(_), ..
            } => 2,
            Step::Asking { .. } | Step::Idle => 3,
            Step::First(_) => 4,
        };
        let final_read = if self.look_after_pending && !matches!(self.step, Step::Idle) {
            3
        } else {
            0
        };
        first + next + final_read
    }

    /// Whether the plug-in has given settings that the disk does not have yet.
    pub fn is_writing(&self) -> bool {
        matches!(&self.first, First::Writing(file) if file.is_at_work())
            || matches!(&self.step, Step::Writing { file, .. } if file.is_at_work())
    }

    /// The settings have to go into another store than the one it has begun with.
    pub fn store_changed(&mut self) {
        if let First::Writing(_) = self.first {
            self.first = First::Open;
        }
        // They still count as not saved, so it asks for them again.
        if let Step::Writing { bytes, changes, .. } = &mut self.step {
            // The live state can already contain the next person's turn.
            let bytes = std::mem::take(bytes);
            self.step = Step::Asking {
                reply: Box::pin(std::future::ready(Ok(bytes))),
                changes: *changes,
                before: None,
            };
        }
    }

    /// New settings may be in the project soon.
    pub fn is_unsaved(&self) -> bool {
        self.is_hurrying() || self.is_unsaved_with(self.was_open)
    }

    pub(super) fn is_unsaved_for_sharing(&self) -> bool {
        self.is_unsaved_with(false)
    }

    fn is_unsaved_with(&self, include_restless: bool) -> bool {
        self.author.is_some()
            || self.schedule.is_unsaved()
                && !self.schedule.has_failed
                && (!self.is_restless || include_restless)
    }
}

/// Reads settings back. `None` if the store does not have them.
pub(in crate::sounds) fn read_settings(store: &Store, file: FileHash) -> Task<Option<Vec<u8>>> {
    let store = store.clone();
    Task::start(move |_| {
        let Some(path) = store.path(&media_hash(file)) else {
            return Ok(None);
        };
        match read_no_more_than(&path, moss_plugin_host::MAX_STATE) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) => Err(crate::SessionError::Io(
                "The settings could not be read",
                error,
            )),
        }
    })
}

/// A project names a file only by its content, so this may be no settings at all. No process of
/// a plug-in takes more than `most`.
fn read_no_more_than(path: &Path, most: u64) -> io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    if size > most {
        return Err(io::Error::other("the file is larger than 2 GB"));
    }
    let mut bytes = Vec::new();
    // Only this one slot has no settings if there is not enough memory for them.
    bytes.try_reserve_exact(size as usize)?;
    file.take(most).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// When to ask a plugin for its settings.
struct Schedule {
    /// The changes that the saved settings contain.
    saved: u32,
    seen: u32,
    changed_at: Instant,
    /// The first change after the last rest.
    busy_since: Instant,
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
            busy_since: now,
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
        if now >= self.changed_at + REST {
            self.busy_since = now;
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

    /// A project names a file only by its content, which may be a long recording.
    #[test]
    fn a_file_that_is_too_large_for_settings_is_not_read() {
        let folder = crate::support::TempFolder::new("large-settings");
        let store = Store::open(folder.path()).unwrap();
        let hash = moss_media_files::Hash([7; 32]);
        let file = std::fs::File::create(folder.path().join(format!("{hash}.state"))).unwrap();
        // It takes no room on the disk.
        file.set_len(moss_plugin_host::MAX_STATE + 1).unwrap();
        let read = read_settings(&store, file_hash(hash)).wait();
        let read = read.map(|bytes| bytes.map(|bytes| bytes.len()));
        let error = read.expect_err("a file like that").to_string();
        assert!(error.contains("larger than"), "{error}");
    }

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
