//! The open project: its life, its edits, and the order in which the parts work.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use moss_engine::{Engine, EngineOptions, Meters, OutputInfo, Plan};
use moss_media::Store;
use moss_model::{
    Dirty, EditError, Editor, FileHash, HistoryEntry, Project, TICKS_PER_WHOLE, Ticks, TrackId,
    TrackKind, UndoScope,
};

use crate::automation::Automation;
use crate::plan::{Need, Overlay, Planner};
use crate::recording::Recording;
use crate::sharing::Sharing;
use crate::sounds::{Analysis, News, Sounds, Surroundings};
use crate::state::{Changed, Core, Mix, Output, Preferences, Setup, TrackState, key_of};
use crate::{SAMPLE_RATE, SessionError, Transport};

/// An open project with everything that makes it sound. See the
/// [crate](crate)'s introduction.
///
/// Keep it on the main thread and call [`tick`](Self::tick) about 100 times a
/// second, also while nothing plays. Dropping it is like [`close`](Self::close),
/// without the errors.
pub struct Session {
    pub(crate) core: Core,
    pub(crate) automation: Automation,
    pub(crate) sounds: Sounds,
    pub(crate) recording: Recording,
    pub(crate) sharing: Sharing,
    pub(crate) planner: Planner,
    /// See [`Planner::needs`], and the playhead for which it was computed.
    needs: (Vec<Need>, Ticks),
    overlay: Option<Overlay>,
    /// Edits that `sounds` has not seen: it makes some itself.
    unseen: Dirty,
    /// What the plan does not contain yet. Grows during a recording.
    unplanned: (Dirty, News),
    /// Where the files of a project are that is not on disk.
    temporary: Option<PathBuf>,
    last_agent_task: u64,
    agent_seen: Option<u64>,
    is_closed: bool,
}

/// Kept with a job until its one edit is ready to commit.
#[derive(Clone)]
pub struct AgentEdit {
    pub agent: moss_model::Agent,
    pub label: String,
}

pub(crate) fn job_edit<R>(
    editor: &mut Editor,
    by: Option<&AgentEdit>,
    label: &str,
    edit: impl FnOnce(&mut Editor) -> Result<R, EditError>,
) -> Result<R, EditError> {
    let Some(by) = by else {
        return editor.group_within(moss_sync::MAX_CHANGE, label, edit);
    };
    editor.set_agent(Some(by.agent.clone()));
    let result = editor.group_within(moss_sync::MAX_CHANGE, &by.label, edit);
    editor.set_agent(None);
    result
}

impl Session {
    /// Reserve before starting work. Two queued jobs can finish in either order.
    pub fn agent_edit(&mut self, name: &str, label: &str) -> AgentEdit {
        // Only opening or receiving shared history can bring in another task.
        // Retrying while a file loads should not copy and sort the whole history.
        let seen = self.editor().seen();
        if self.agent_seen != Some(seen) {
            let me = self.editor().me();
            let last = self
                .history()
                .into_iter()
                .filter(|h| h.author.person == me)
                .filter_map(|h| h.author.agent.map(|a| a.task))
                .max()
                .unwrap_or(0);
            self.last_agent_task = self.last_agent_task.max(last);
            self.agent_seen = Some(seen);
        }
        self.last_agent_task = self.last_agent_task.wrapping_add(1);
        AgentEdit {
            agent: moss_model::Agent {
                name: name.into(),
                task: self.last_agent_task,
            },
            label: label.into(),
        }
    }

    // ---- life -------------------------------------------------------------

    /// Makes a project in a new folder, such as `Song.moss`, which gives it its
    /// name.
    pub fn create(path: &Path, setup: Setup) -> Result<Self, SessionError> {
        let me = setup.profile.me().clone();
        let mut editor = Editor::create(path, me)?;
        if let Some(name) = path.file_stem().and_then(|name| name.to_str()) {
            editor.rename_project(name)?;
        }
        Self::new(editor, setup)
    }

    /// Opens a project. The string tells the user what had to be repaired. Takes
    /// some 100 ms for a large one.
    pub fn open(path: &Path, setup: Setup) -> Result<(Self, Option<String>), SessionError> {
        let me = setup.profile.me().clone();
        let (mut editor, repaired) = Editor::open(path, me.clone())?;
        // The folder remembers its person. The name and the colour may be new.
        if editor.me() == me.id && editor.project().person(me.id) != Some(&me) {
            editor.introduce(&me)?;
        }
        Ok((Self::new(editor, setup)?, repaired))
    }

    /// A project that is not on disk, such as the demo. Its files are in a
    /// temporary folder.
    pub fn with_editor(editor: Editor, setup: Setup) -> Result<Self, SessionError> {
        Self::new(editor, setup)
    }

    fn new(editor: Editor, setup: Setup) -> Result<Self, SessionError> {
        let temporary = editor.folder().is_none().then(temporary_folder);
        let store = open_store(&editor, temporary.as_deref())?;
        let is_offline = setup.output == Output::Offline;
        let engine = match setup.output {
            Output::Offline => Engine::offline(Plan::default(), SAMPLE_RATE),
            Output::Device { muted } => {
                let options = EngineOptions {
                    sample_rate: SAMPLE_RATE,
                    buffer_frames: setup.preferences.buffer_frames,
                    output: setup.preferences.output.clone(),
                    muted,
                };
                Engine::start(Plan::default(), options)
            }
        };
        let everything = Dirty {
            tracks: (editor.project().strips_in_order().iter())
                .map(|track| track.id)
                .collect(),
            time: true,
            other: true,
        };
        let local = editor.folder().map(|folder| folder.local().inputs.clone());
        let inputs = local.unwrap_or_default();
        let mut session = Self {
            core: Core {
                editor,
                engine,
                is_offline,
                store,
                profile: setup.profile,
                plugins: setup.plugins,
                keyboards: setup.keyboards,
                preferences: setup.preferences,
                note_rides: None,
                transport: Transport::default(),
                mix: Mix {
                    is_new: true,
                    inputs,
                    ..Mix::default()
                },
                jumps: 0,
                changed: Changed::default(),
            },
            automation: Automation::default(),
            sounds: Sounds::default(),
            recording: Recording::default(),
            sharing: Sharing::default(),
            planner: Planner::default(),
            needs: Default::default(),
            overlay: None,
            unseen: everything,
            unplanned: Default::default(),
            temporary,
            last_agent_task: 0,
            agent_seen: None,
            is_closed: false,
        };
        session.recording.open(&mut session.core);
        session.sounds.open(&mut session.core);
        session.sharing.open(&mut session.core);
        Ok(session)
    }

    /// Writes a copy with all files and the history, and goes on with that. The
    /// copy is not shared. Blocks while it copies.
    ///
    /// Refuses while files of the others are on their way, because they would never
    /// come into the copy: see [`files_on_their_way`](Self::files_on_their_way).
    pub fn save_as(&mut self, path: &Path) -> Result<(), SessionError> {
        let waits_for = match self.files_on_their_way() {
            0 => return self.save_as_it_is(path),
            1 => "One file of this project has".to_owned(),
            count => format!("{count} files of this project have"),
        };
        Err(SessionError::Say(format!(
            "{waits_for} not arrived from the others yet, and would be missing in the copy. \
             Wait until everything is here, and save the copy then."
        )))
    }

    /// How many recordings, renders and settings of a shared project are not on this
    /// computer yet. Reads the folder: do not ask in every frame.
    pub fn files_on_their_way(&self) -> usize {
        self.sharing.count_missing(&self.core)
    }

    /// Like [`save_as`](Self::save_as), also if files have not arrived: their
    /// regions stay silent in the copy. For somebody who does not want to wait, or if
    /// nobody is there who has them.
    pub fn save_as_it_is(&mut self, path: &Path) -> Result<(), SessionError> {
        if self.core.transport.recording {
            return Err(SessionError::say("Stop recording first."));
        }
        // One that the disk refuses lands in the copy.
        if self.recording.is_being_written() {
            return Err(SessionError::say(
                "The last recording is still being written. Try again in a moment.",
            ));
        }
        if self.recording.is_recovering() {
            return Err(SessionError::say(
                "A recording is being recovered. Try again in a moment.",
            ));
        }
        self.core.editor.save_as(path)?;
        let store = open_store(&self.core.editor, None)?;
        if let Some(temporary) = self.temporary.take() {
            // The editor knows only the files of a folder of its own.
            for file in self.core.store.list()? {
                if let Some(path) = self.core.store.path(&file) {
                    store.put_file(path)?;
                }
            }
            remove_temporary(&temporary);
        }
        self.core.store = store;
        self.recording.project_moved(&self.core);
        // Of a project that was on no disk, they are only here.
        if let Err(error) = self.core.remember_inputs() {
            self.core.notice(error.to_string());
        }
        self.sounds.store_changed(&self.core);
        self.sharing.follow(&mut self.core, false);
        self.sharing.close();
        self.core.changed.sharing = true;
        self.unseen.other = true;
        Ok(())
    }

    /// Cmd-S. Everything is on disk already; this marks the state in the history
    /// and waits for the disk.
    pub fn save(&mut self) -> Result<(), SessionError> {
        Ok(self.core.editor.save()?)
    }

    /// Ends a recording and keeps it, stops the sound, closes the plugins. Can take
    /// a second or two. Files that are still being imported go on with that when the
    /// project is opened again.
    pub fn close(mut self) -> Result<(), SessionError> {
        self.shut_down()
    }

    fn shut_down(&mut self) -> Result<(), SessionError> {
        if std::mem::replace(&mut self.is_closed, true) {
            return Ok(());
        }
        self.sounds.end_note_rides(&mut self.core);
        self.recording.close(&mut self.core);
        self.automation.close(&mut self.core);
        self.core.engine.stop();
        let mut lost = self.recording.lost();
        lost.extend(self.sounds.close(&mut self.core));
        let changes = self.core.editor.take_outgoing();
        self.sharing.send(&mut self.core, changes, &[]);
        self.sharing.close();
        if let Some(temporary) = self.temporary.take() {
            remove_temporary(&temporary);
        }
        if let Some(folder) = self.core.editor.folder_mut() {
            let flushed = folder.flush();
            flushed.map_err(|error| SessionError::Io("The project could not be saved", error))?;
        }
        match lost.is_empty() {
            true => Ok(()),
            false => Err(SessionError::Say(format!(
                "This could not be saved, because the disk refuses it: {}.",
                lost.join(", ")
            ))),
        }
    }

    /// The folder of the project. `None` if it is not on disk.
    pub fn path(&self) -> Option<PathBuf> {
        Some(self.core.editor.folder()?.path().to_owned())
    }

    /// A local preference, shared by windows on this computer.
    pub fn drag_mode(&self) -> moss_model::DragMode {
        match std::fs::read(self.core.profile.folder().join("drag-mode")).as_deref() {
            Ok(b"trim") => moss_model::DragMode::NoOverlap,
            Ok(b"cross") => moss_model::DragMode::XFade,
            _ => moss_model::DragMode::Overlap,
        }
    }

    pub fn set_drag_mode(&self, mode: moss_model::DragMode) -> Result<(), SessionError> {
        let name = match mode {
            moss_model::DragMode::Overlap => "overlap",
            moss_model::DragMode::NoOverlap => "trim",
            moss_model::DragMode::XFade => "cross",
        };
        std::fs::write(self.core.profile.folder().join("drag-mode"), name)
            .map_err(|e| SessionError::Io("Could not remember Drag mode", e))
    }

    /// What the window has put into [`set_window_state`](Self::set_window_state).
    pub fn window_state(&self) -> &[u8] {
        let folder = self.core.editor.folder();
        folder.map_or(&[], |folder| &folder.local().window)
    }

    /// Keeps this with the project, only on this computer.
    pub fn set_window_state(&mut self, state: Vec<u8>) -> Result<(), SessionError> {
        let Some(folder) = self.core.editor.folder_mut() else {
            return Ok(());
        };
        let saved = folder.update_local(|local| local.window = state);
        saved.map_err(|error| SessionError::Io("The window could not be remembered", error))
    }

    // ---- editing ----------------------------------------------------------

    pub fn project(&self) -> &Project {
        self.core.editor.project()
    }

    /// Carries out one gesture. It is on disk when this returns, and is heard and
    /// sent with the next tick. Do not undo or receive changes in here.
    pub fn edit<R>(
        &mut self,
        gesture: impl FnOnce(&mut Editor) -> Result<R, EditError>,
    ) -> Result<R, EditError> {
        gesture(&mut self.core.editor)
    }

    /// The same for gestures that depend on the hits in recordings. The second
    /// argument gives the analysis or the file state while it is unavailable.
    pub fn edit_with_hits<R>(
        &mut self,
        gesture: impl FnOnce(
            &mut Editor,
            &dyn Fn(FileHash) -> Result<Arc<Analysis>, crate::FileState>,
        ) -> Result<R, EditError>,
    ) -> Result<R, EditError> {
        let sounds = &self.sounds;
        gesture(&mut self.core.editor, &|file| {
            sounds
                .analysis(file)
                .ok_or_else(|| crate::plan::Material::file_state(sounds, file))
        })
    }

    /// For questions such as `slot_locked_by`, `undo_label`, `conflicts`, `me` and
    /// `author_name`.
    pub fn editor(&self) -> &Editor {
        &self.core.editor
    }

    /// Returns what was undone. A recording that still runs, or whose file is not
    /// complete, is what goes first.
    pub fn undo(&mut self, scope: UndoScope) -> Result<String, EditError> {
        if self.core.transport.recording {
            self.cancel_recording();
            return Ok("Record".into());
        }
        if self.recording.undo(&mut self.core) {
            return Ok("Record".into());
        }
        self.core.editor.undo(scope)
    }

    pub fn redo(&mut self, scope: UndoScope) -> Result<String, EditError> {
        if self.recording.redo(&mut self.core) {
            return Ok("Record".into());
        }
        self.core.editor.redo(scope)
    }

    /// All changes, the oldest first. Reads the whole history: ask after a change,
    /// not in every frame.
    pub fn history(&self) -> Vec<HistoryEntry> {
        self.core.editor.history()
    }

    /// After a change in the settings. Also tells the others.
    pub fn set_me(&mut self, name: &str, colour: Option<u32>) -> Result<(), SessionError> {
        self.core.profile.set_me(name, colour)?;
        let mut me = self.core.profile.me().clone();
        me.id = self.core.editor.me();
        if self.project().person(me.id) != Some(&me) {
            self.core.editor.introduce(&me)?;
        }
        Ok(())
    }

    // ---- mixer ------------------------------------------------------------

    pub fn track_state(&self, track: TrackId) -> TrackState {
        let mix = &self.core.mix;
        TrackState {
            monitoring: self.recording.explicit(track),
            input_monitoring: self.recording.monitoring(&self.core, track),
            selected: mix.selected == Some(track),
            soloed: mix.soloed.contains(&track),
            armed: mix.armed_instrument == Some(track) || mix.armed.contains(&track),
            silenced_by_solo: mix.solo.silences(track),
        }
    }

    /// Only for this computer, as everything that is in [`TrackState`].
    pub fn solo_tracks(&mut self, tracks: &[TrackId], on: bool) {
        for track in tracks {
            match on {
                true => self.core.mix.soloed.insert(*track),
                false => self.core.mix.soloed.remove(track),
            };
        }
        self.core.mix.update_solo(self.core.editor.project());
        self.core.changed.tracks = true;
    }

    pub fn solo_nothing(&mut self) {
        let all: Vec<_> = self.core.mix.soloed.iter().copied().collect();
        self.solo_tracks(&all, false);
    }

    /// How loud this computer plays. A bounce does not depend on it. In dB, -96 is
    /// silence.
    pub fn set_master_volume(&mut self, db: f64) {
        let db = db.clamp(moss_model::MIN_VOLUME_DB, moss_model::MAX_VOLUME_DB);
        self.core.mix.master_db = db;
        self.core.mix.is_new = true;
        self.core.changed.tracks = true;
    }

    pub fn master_volume(&self) -> f64 {
        self.core.mix.master_db
    }

    /// The peaks of the mix since the last call, and how busy audio is.
    pub fn take_meters(&self) -> Meters {
        self.core.engine.take_meters()
    }

    /// The peaks of a track since the last call, after its fader. 1.0 is 0 dB.
    pub fn take_track_levels(&self, track: TrackId) -> [f32; 2] {
        self.core.engine.take_track_levels(key_of(track))
    }

    // ---- devices ----------------------------------------------------------

    pub fn preferences(&self) -> &Preferences {
        &self.core.preferences
    }

    /// Uses other settings at once. If a device cannot be opened, the old ones stay.
    pub fn set_preferences(&mut self, new: Preferences) -> Result<(), SessionError> {
        self.recording.check_preferences(&self.core, &new)?;
        let old = self.core.preferences.clone();
        if (&new.output, new.buffer_frames) != (&old.output, old.buffer_frames)
            && !self.core.is_offline
        {
            let output = new.output.clone();
            self.core.engine.set_output(output, new.buffer_frames)?;
        }
        self.core.preferences = new;
        let result = self.recording.preferences_changed(&mut self.core, &old);
        if result.is_err() {
            self.core.preferences = old;
        }
        self.core.update_metronome();
        self.core.changed.devices = true;
        result
    }

    /// The output that plays now, with its latency.
    pub fn output(&self) -> &OutputInfo {
        self.core.engine.output()
    }

    /// Why nothing is heard, as a sentence.
    pub fn output_problem(&self) -> Option<&str> {
        self.core.engine.problem()
    }

    /// Silences the speakers only.
    pub fn set_muted(&mut self, muted: bool) {
        self.core.engine.set_muted(muted);
    }

    // ---- time -------------------------------------------------------------

    /// Carries on with everything that takes time. Never waits.
    ///
    /// The order matters: what comes in is in the project before plugins and files
    /// are made to fit it, and the plan is computed from the result, once.
    pub fn tick(&mut self) -> Changed {
        let core = &mut self.core;
        let problem = core.engine.problem().map(str::to_owned);

        // Somebody else may stop the room.
        self.recording.hear(core);
        self.sharing.receive(core);
        let arrived = self.sharing.take_arrived();
        self.recording.tick(core, &mut self.sounds);
        self.automation.tick(core);

        let mut dirty = core.editor.take_dirty();
        add(&mut self.unseen, &dirty);
        let before = std::mem::take(&mut self.unseen);
        let playhead = core.engine.playhead() as Ticks;
        if (playhead - self.needs.1).abs() > TICKS_PER_WHOLE {
            self.needs = (self.planner.needs(playhead), playhead);
        }
        let online = self.sharing.online();
        let around = Surroundings {
            dirty: &before,
            needs: &self.needs.0,
            arrived: &arrived,
            is_shared: self.sharing.is_shared(),
            online: &online,
        };
        let news = self.sounds.tick(core, &around);
        self.unseen = core.editor.take_dirty();
        add(&mut dirty, &self.unseen);

        if dirty.time {
            self.sharing.song_changed(core);
        }
        let changes = core.editor.take_outgoing();
        let missing = self.sounds.missing();
        self.sharing.show_recording(self.recording.main_tracks());
        self.sharing.send(core, changes, &missing);

        let changed = core.tidy_up(&dirty);
        if self.recording.tidy_monitors(core) || changed {
            self.recording.track_changed(core);
        }
        add(&mut self.unplanned.0, &dirty);
        self.unplanned.1.files.extend(&news.files);
        self.unplanned.1.tracks.extend(news.tracks);
        self.update_plan();

        // The plugins that come back close here, on the main thread.
        drop(self.core.engine.poll());

        let mut changed = std::mem::take(&mut self.core.changed);
        changed.devices |= self.core.engine.problem() != problem.as_deref();
        changed.files.extend(news.files);
        changed.files.extend(arrived);
        add(&mut changed.project, &dirty);
        changed
    }

    /// Tells the engine what to play, if that is different now.
    ///
    /// During a recording, nothing that others do may change what is heard.
    fn update_plan(&mut self) {
        let is_held = self.core.transport.recording;
        let overlay = self.recording.take_overlay();
        let (dirty, news) = &self.unplanned;
        let has_news = !(dirty.is_empty() && news.files.is_empty() && news.tracks.is_empty());
        if !self.core.mix.is_new && overlay.is_none() && (is_held || !has_news) {
            return;
        }
        if let Some(overlay) = overlay {
            self.overlay = overlay;
        }
        if !is_held {
            self.planner.forget(dirty, &news.files, &news.tracks);
            self.unplanned = Default::default();
        }
        let project = self.core.editor.project();
        let (mix, overlay) = (&self.core.mix, self.overlay.as_ref());
        let plan = (self.planner).plan(project, &self.sounds, mix, overlay, is_held);
        self.core.engine.set_plan(plan);
        let playhead = self.core.engine.playhead() as Ticks;
        self.needs = (self.planner.needs(playhead), playhead);
        self.core.mix.is_new = false;
    }

    /// Plays on for at least this long, in blocks of 256 frames, and returns what is
    /// heard, in stereo at [`SAMPLE_RATE`](crate::SAMPLE_RATE). Only with
    /// [`Output::Offline`](crate::Output::Offline), where time stands still
    /// otherwise.
    pub fn advance(&mut self, time: Duration) -> Vec<f32> {
        self.core.engine.advance(time)
    }

    /// The time on the clock of MIDI events, for tests.
    #[doc(hidden)]
    pub fn host_time(&self) -> u64 {
        self.core.engine.host_time()
    }
}

impl Core {
    /// Forgets what this computer has set on tracks that are gone. Returns whether
    /// there was something.
    fn tidy_up(&mut self, dirty: &Dirty) -> bool {
        let project = self.editor.project();
        let mix = &mut self.mix;
        mix.is_new |= !dirty.tracks.is_empty();
        let is_there = |track: &TrackId| project.track(*track).is_some();
        let soloed: BTreeSet<_> = mix.soloed.iter().copied().filter(is_there).collect();
        let is_audio = |track: &TrackId| {
            let found = project.track(*track);
            found.is_some_and(|track| track.kind == TrackKind::Audio)
        };
        let armed: BTreeSet<_> = mix.armed.iter().copied().filter(is_audio).collect();
        // Somebody else can take the instrument over. Then it cannot be played here.
        let instrument = mix.armed_instrument.filter(|id| {
            let slot = project.instrument(*id);
            let is_mine = slot.is_none_or(|slot| self.editor.slot_locked_by(slot.id).is_none());
            let track = project.track(*id);
            track.is_some_and(|track| track.kind == TrackKind::Instrument) && is_mine
        });
        let selected = mix.selected.filter(is_there);
        mix.modes.retain(|track, _| is_there(track));
        let is_same = (&soloed, &armed, selected, instrument)
            == (&mix.soloed, &mix.armed, mix.selected, mix.armed_instrument);
        mix.armed_instrument = instrument;
        (mix.soloed, mix.armed, mix.selected) = (soloed, armed, selected);
        if !dirty.tracks.is_empty() {
            mix.update_solo(project);
        }
        if is_same {
            return false;
        }
        mix.is_new = true;
        self.changed.tracks = true;
        true
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Who wants to know about errors calls `close`.
        let _ = self.shut_down();
    }
}

fn open_store(editor: &Editor, temporary: Option<&Path>) -> Result<Store, SessionError> {
    let folder = editor.folder().map(|folder| folder.files());
    let folder = folder.or(temporary.map(Path::to_owned));
    let folder = folder.unwrap_or_else(temporary_folder);
    Ok(Store::open(folder)?)
}

fn temporary_folder() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("moss-untitled-{}-{number}", std::process::id()))
}

fn remove_temporary(folder: &Path) {
    // What is left there does no harm; macOS clears it some day.
    let _ = std::fs::remove_dir_all(folder);
}

fn add(to: &mut Dirty, more: &Dirty) {
    to.tracks.extend(&more.tracks);
    to.time |= more.time;
    to.other |= more.other;
}

#[cfg(test)]
mod tests;
