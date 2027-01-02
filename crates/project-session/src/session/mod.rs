//! The open project: its life, its edits, and the order in which the parts work.

pub(crate) mod alternatives;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use moss_audio_engine::{Engine, EngineError, EngineOptions, Meters, OutputInfo, Plan};
use moss_media_files::{MediaError, Store};
use moss_project_model::{
    Automated, ChangeId, Clip, ClipId, Device, Dirty, EditConflict, EditError, Editor, Field,
    FileHash, FolderError, HistoryEntry, InputChannels, Outcome, Project, ProjectCopy,
    ProjectFolder, SlotId, TICKS_PER_WHOLE, Ticks, TrackId, TrackKind, UndoScope, WrittenProject,
    project_file,
};

use crate::automation::Automation;
use crate::playback_plan::{Need, Overlay, Planner};
use crate::recording::{CopiedRecovery, Recording, RecoveryCopy};
use crate::sharing::{MissingFiles, SharedAs, Sharing};
use crate::sounds::{Analysis, News, Sounds, Surroundings, freeze};
use crate::state::{
    Changed, Core, FinishedRecording, Mix, Output, Preferences, Setup, Silence, TemporaryMedia,
    TrackState, file_hash, key_of, media_hash,
};
use crate::voice_chat::Call;
use crate::{FavoritesFile, Notice, Offer, SAMPLE_RATE, SessionError, Transport};

type AddedSends = (TrackId, Vec<(TrackId, moss_project_model::SendId)>);

/// Fold state belongs to this window, never to shared history.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StackView {
    closed: BTreeSet<TrackId>,
    mixer_closed: BTreeSet<TrackId>,
    independent: bool,
}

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
    pub(crate) call: Call,
    pub(crate) planner: Planner,
    /// See [`Planner::needs`], and the playhead for which it was computed.
    needs: (Vec<Need>, Ticks),
    pub(crate) overlay: Option<BTreeMap<TrackId, Overlay>>,
    /// Regions that are dragged louder or quieter. See
    /// [`hold_region_gains`](Self::hold_region_gains).
    pub(crate) held_gains: BTreeMap<ClipId, f64>,
    /// Edits that `sounds` has not seen: it makes some itself.
    unseen: Dirty,
    /// What the plan does not contain yet. Grows during a recording.
    unplanned: (Dirty, News),
    last_agent_task: u64,
    agent_seen: Option<u64>,
    /// What agents have not been told yet. See [`Session::take_crossings`].
    crossings: Vec<EditConflict>,
    /// What the window has shown already.
    told_crossings: HashSet<(Vec<ChangeId>, ChangeId, Outcome)>,
    groups_active: bool,
    /// Their edges cannot be saved. Do not try again in every tick.
    loops_failed: bool,
    pub stack_view: StackView,
    pub(crate) strip_selection: BTreeSet<TrackId>,
    // A bus selected in the mixer may never have had a row in the tracks area.
    hidden_strips: BTreeSet<TrackId>,
    is_closed: bool,
    /// The folder of a new song before its first save, until the disk has confirmed that one.
    saved_from: Option<Arc<TemporaryMedia>>,
}

struct SavingProject {
    project: ProjectCopy,
    source: Option<PathBuf>,
    /// Also of a song that was never saved: its frozen tracks are there, too.
    place: Option<PathBuf>,
    path: PathBuf,
    alternatives: Vec<ChangeId>,
    recovery: RecoveryCopy,
    unconfirmed_audio: Vec<FileHash>,
    shared_as: Option<SharedAs>,
    not_settled: Vec<(ChangeId, String)>,
    temporary: Option<Arc<TemporaryMedia>>,
    media: Vec<MediaStamp>,
    background: bool,
}

/// A copy on disk whose source session has yet to go on in it.
pub struct SavedProject {
    project: WrittenProject<(Store, CopiedRecovery)>,
    path: PathBuf,
    recovery: RecoveryCopy,
    shared_as: Option<SharedAs>,
    not_settled: Vec<(ChangeId, String)>,
    freeze_error: Option<io::Error>,
    first_save: Option<Vec<FileHash>>,
    media: Vec<MediaStamp>,
    _temporary: Option<Arc<TemporaryMedia>>,
}

/// Finished recordings and renders are published by adding or replacing directory entries.
struct MediaStamp {
    path: PathBuf,
    version: Option<(project_file::FileId, SystemTime)>,
}

impl MediaStamp {
    fn read(path: PathBuf) -> Self {
        let version = Self::version(&path);
        Self { path, version }
    }

    fn version(path: &Path) -> Option<(project_file::FileId, SystemTime)> {
        let id = project_file::id_at(path).ok()?;
        let modified = path.symlink_metadata().ok()?.modified().ok()?;
        Some((id, modified))
    }

    fn is_current(&self) -> bool {
        Self::version(&self.path) == self.version
    }
}

impl SavingProject {
    fn write(self) -> Result<SavedProject, SessionError> {
        if self.background
            && let Some(source) = &self.source
        {
            check_media_tree(&source.join("files"))?;
        }
        let mut project = self.project.write(self.recovery.has_files(), |folder| {
            let store = open_store(&folder.files())?;
            let recovery = self
                .recovery
                .write(folder.path())
                .map_err(|error| FolderError::Io(folder.path().to_owned(), error))?;
            for file in self.unconfirmed_audio {
                if !store.verify(&media_hash(file))? {
                    return Err(SessionError::Io(
                        "The recording could not be recovered",
                        io::ErrorKind::InvalidData.into(),
                    ));
                }
            }
            Ok((store, recovery))
        })?;
        let freeze_error = self
            .place
            .as_ref()
            .and_then(|from| freeze::copy_all(from, &self.path, self.alternatives).err());
        let first_save = if let Some(from) = self.temporary.as_ref().filter(|_| self.background) {
            let (folder, (store, _)) = project.parts_mut();
            let mut written = Vec::new();
            project_file::check_directory(&from.path)
                .map_err(|why| FolderError::Io(from.path.clone(), why))?;
            copy_missing(&from.path, store, &mut written)?;
            project_file::if_possible(project_file::sync_folder(&folder.files()))
                .and_then(|()| folder.flush())
                .map_err(|why| FolderError::Io(folder.path().to_owned(), why))?;
            Some(written)
        } else {
            None
        };
        Ok(SavedProject {
            project,
            path: self.path,
            recovery: self.recovery,
            shared_as: self.shared_as,
            not_settled: self.not_settled,
            freeze_error,
            first_save,
            media: self.media,
            _temporary: self.temporary,
        })
    }
}

pub(crate) const DISK_FULL: &str = "The disk is full, so the last recording is not in the \
     project yet. Free some disk space, or save the project on another disk.";

const CHANGED_MEANWHILE: &str =
    "The project changed while Moss was copying it. Choose Save As again.";

pub(crate) const STILL_WRITING: &str =
    "The last recording is still being written. Try again in a moment.";

pub(crate) fn settings_lost(plugin: &str, track: &str) -> String {
    format!("Moss did not get the last settings of “{plugin}” on “{track}”.")
}

/// How many details the window shows before a total.
const SHOWN_CROSSINGS: usize = 3;

/// Notices about a person's own edits from one round of settling alternatives.
#[derive(Default)]
struct CrossingNotices {
    place: Option<usize>,
    details: Vec<(Notice, usize)>,
    edits: HashSet<ChangeId>,
    reports: usize,
}

impl CrossingNotices {
    fn add(&mut self, notice: Notice, changes: Vec<ChangeId>, place: usize) {
        self.place = Some(place);
        self.edits.extend(changes);
        self.reports += 1;
        let mut shown = self.details.iter_mut();
        if let Some((same, count)) = shown.find(|(it, _)| it.text == notice.text) {
            *count += 1;
            // One button stands for all of them, or there is none.
            same.offer = match (same.offer.take(), notice.offer) {
                (Some(Offer::UseMine(mut all)), Some(Offer::UseMine(more))) => {
                    for lost in more {
                        if !all.contains(&lost) {
                            all.push(lost);
                        }
                    }
                    Some(Offer::UseMine(all))
                }
                _ => None,
            };
        } else if self.details.len() < SHOWN_CROSSINGS {
            self.details.push((notice, 1));
        }
    }

    fn show(self, core: &mut Core) {
        let Some(place) = self.place else {
            return;
        };
        let end = core.changed.notices.len();
        for (mut notice, n) in self.details {
            if n > 1 {
                let repeated = format!("Repeated {n} times.");
                notice.text = format!("{} {repeated}", notice.text);
            }
            core.notice(notice);
        }
        if self.reports > SHOWN_CROSSINGS {
            let n = self.edits.len();
            core.notice(format!(
                "This has happened to {n} of your edits in all. Look at Undo History."
            ));
        }
        // A later notice, such as a disk error, should still be the banner.
        core.changed.notices[place..].rotate_left(end - place);
    }
}

/// Kept with a job until its one edit is ready to commit.
#[derive(Clone)]
pub struct AgentEdit {
    pub agent: moss_project_model::Agent,
    pub label: String,
}

pub(crate) fn job_edit<R>(
    editor: &mut Editor,
    by: Option<&AgentEdit>,
    label: &str,
    edit: impl FnOnce(&mut Editor) -> Result<R, EditError>,
) -> Result<R, EditError> {
    let Some(by) = by else {
        return editor.group_within(moss_sharing::MAX_CHANGE, label, edit);
    };
    editor.set_agent(Some(by.agent.clone()));
    let result = editor.group_within(moss_sharing::MAX_CHANGE, &by.label, edit);
    editor.set_agent(None);
    result
}

/// What New Track makes. A folder has nothing to set up, and a bus no instrument.
#[derive(Clone, Debug)]
pub enum TrackSetup {
    Instrument(Option<Device>),
    Audio,
    Bus,
}

#[derive(Clone, Debug)]
pub struct TracksToAdd {
    pub setup: TrackSetup,
    /// Several get a number behind it. Without one they are named as usual.
    pub name: String,
    pub count: u16,
    pub colour: Option<u32>,
    /// `None` where a new track goes by itself.
    pub output: Option<TrackId>,
    /// The first one goes below this track, the others follow.
    pub after: Option<TrackId>,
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
            agent: moss_project_model::Agent {
                name: name.into(),
                task: self.last_agent_task,
            },
            label: label.into(),
        }
    }

    /// What these agents should know about their edits that crossed one of somebody else,
    /// such as that one was taken back, the oldest first. Each is returned once, and at
    /// most `count` at a time. The second value says how many are left.
    pub fn take_crossings(
        &mut self,
        count: usize,
        is_for: impl Fn(&moss_project_model::Agent) -> bool,
    ) -> (Vec<EditConflict>, usize) {
        let is_for = |crossing: &EditConflict| crossing.author.agent.as_ref().is_some_and(&is_for);
        let crossings = self.crossings.extract_if(.., |crossing| is_for(crossing));
        let taken = crossings.take(count).collect();
        let left = self.crossings.iter().filter(|it| is_for(it)).count();
        (taken, left)
    }

    /// Takes back what does not fit together with what others did at the same time. Tells
    /// the person in the window, and keeps it for the agent that has done it.
    fn settle_crossings(&mut self, notices: &mut CrossingNotices) {
        if self.is_in_a_recording() {
            return;
        }
        match self.core.editor.settle_crossings() {
            Ok(crossings) => self.tell(None, crossings, notices),
            // The song shows it already. What their authors should know comes in the next tick.
            Err(EditError::Disk(error)) => self.core.notice(format!(
                "Somebody else has edited the song at the same moment as you. Moss has put both \
                 together, but could not save that yet: {error}. Moss will try again. Check that \
                 the disk is connected and has free space."
            )),
            Err(error) => self.core.notice(format!(
                "Somebody else has edited the song at the same moment as you, and Moss could \
                 not put both together: {error}. Check that the music is where it belongs."
            )),
        }
    }

    /// The same in the alternatives that are closed here, some time after it has come. A thread
    /// does the work.
    fn settle_elsewhere(&mut self, notices: &mut CrossingNotices) {
        let is_recording = self.is_in_a_recording();
        let told = (self.sharing).settle_elsewhere(&mut self.core, is_recording);
        match told {
            Some((id, Ok(crossings))) => self.tell(Some(id), crossings, notices),
            Some((id, Err(why))) => {
                let why = why.trim_end_matches('.');
                self.core.notice(self.in_place(
                    Some(id),
                    format!(
                        "Moss could not put together what several people have edited there: {why}. \
                         It tries that again by itself."
                    ),
                ));
            }
            None => {}
        }
    }

    /// What the window says about an alternative, or about the open one.
    fn in_place(&self, closed: Option<ChangeId>, why: String) -> String {
        match closed {
            None => why,
            Some(ChangeId::MAIN) => format!("In Main: {why}"),
            Some(id) => {
                let alternative = self.core.alternative_name(id);
                format!("In the alternative “{alternative}”: {why}")
            }
        }
    }

    /// Nothing that is recorded over may move, and the recording itself is compared with what has
    /// come meanwhile. Nothing is settled in the middle of a gesture either, but the editor sees to
    /// that.
    fn is_in_a_recording(&self) -> bool {
        self.core.transport.recording || self.recording.is_finishing()
    }

    /// What has become of edits of this person and their agents, in the open alternative or in a
    /// closed one.
    fn tell(
        &mut self,
        closed: Option<ChangeId>,
        crossings: Vec<EditConflict>,
        notices: &mut CrossingNotices,
    ) {
        // An agent can have made hundreds of steps without a connection.
        let mut of_agents = BTreeMap::<String, usize>::new();
        for crossing in crossings {
            // If it was in the song before that was split, another alternative has the same. There,
            // names can be others, but not the edits.
            let key = (crossing.changes.clone(), crossing.theirs, crossing.outcome);
            let is_new = self.told_crossings.insert(key);
            let Some(agent) = &crossing.author.agent else {
                if is_new {
                    // An edit goes into the open alternative, not into the one that this is about.
                    let can_return = closed.is_none() && !crossing.lost.is_empty();
                    let offer = can_return.then_some(Offer::UseMine(crossing.lost));
                    let text = self.in_place(closed, crossing.text);
                    notices.add(
                        Notice { text, offer },
                        crossing.changes,
                        self.core.changed.notices.len(),
                    );
                }
                continue;
            };
            // That notes have other ids is of no interest to a person.
            if is_new && crossing.outcome != Outcome::MadeAgain {
                let count = of_agents.entry(agent.name.clone()).or_default();
                *count += 1;
                if *count <= SHOWN_CROSSINGS {
                    let agent = &agent.name;
                    let why = self.in_place(closed, crossing.text.clone());
                    self.core.notice(format!("For {agent}: {why}"));
                }
            }
            // It works in the open one, and its numbers mean nothing in another.
            if closed.is_none() {
                self.crossings.push(crossing);
            }
        }
        for (name, count) in of_agents {
            if count <= SHOWN_CROSSINGS {
                continue;
            }
            self.core.notice(match closed {
                None => format!(
                    "For {name}: This has happened to {count} of its edits in all. {name} gets \
                     the whole list when it goes on."
                ),
                Some(_) => {
                    let why = format!("This has happened to {count} of its edits in all.");
                    let why = self.in_place(closed, why);
                    format!("For {name}: {why}")
                }
            });
        }
    }

    // ---- life -------------------------------------------------------------

    /// Makes a project in a new folder, such as `Song.moss`, which gives it its
    /// name.
    pub fn create(path: &Path, setup: Setup) -> Result<Self, SessionError> {
        let me = setup.profile.me().clone();
        Editor::create(path, me)?.finish_creation(|mut editor| {
            if let Some(name) = path.file_stem().and_then(|name| name.to_str()) {
                editor.rename_project(name)?;
            }
            Self::new(editor, setup)
        })
    }

    /// Opens a project. The string tells the user what had to be repaired. Takes
    /// some 100 ms for a large one.
    pub fn open(path: &Path, setup: Setup) -> Result<(Self, Option<String>), SessionError> {
        let me = setup.profile.me().clone();
        let (editor, repaired) = Self::prepare_open(path, me)?;
        Ok((Self::new(editor, setup)?, repaired))
    }

    /// Load and lock a project on a worker before calling [`Self::with_editor`].
    pub fn prepare_open(
        path: &Path,
        me: moss_project_model::Person,
    ) -> Result<(Editor, Option<String>), SessionError> {
        // Editor::open creates the media directory if it seems to be missing.
        check_media_folder(&path.join("files"))?;
        let opened = Editor::open(path, me)?;
        crate::sounds::remove_old_measurements(path);
        freeze::tidy_up(path, &opened.0);
        Ok(opened)
    }

    /// A project that is not on disk, such as the demo. Its files are in a
    /// temporary folder.
    pub fn with_editor(editor: Editor, setup: Setup) -> Result<Self, SessionError> {
        Self::new(editor, setup)
    }

    fn new(mut editor: Editor, mut setup: Setup) -> Result<Self, SessionError> {
        setup.preferences.check_ranges();
        editor.set_combined_undo_limit(moss_sharing::MAX_CHANGE);
        editor.set_knob_end(crate::effects::knob_end);
        // Before the first edit. All later ones are dated after it.
        crate::sharing::recall_clock(&mut editor, &setup.profile);
        // The folder remembers its person. The name and the colour may be new.
        let me = setup.profile.me().clone();
        if editor.me() == me.id && editor.project().person(me.id) != Some(&me) {
            editor.introduce(&me)?;
        }
        let (files, temporary) = match editor.folder() {
            Some(folder) => (folder.files(), None),
            None => {
                let temporary = temporary_folder();
                (
                    temporary.clone(),
                    Some(Arc::new(TemporaryMedia::new(temporary))),
                )
            }
        };
        let store = open_store(&files)?;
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
                preview: Default::default(),
                is_offline,
                store,
                temporary,
                profile: setup.profile,
                plugins: setup.plugins,
                keyboards: setup.keyboards,
                preferences: setup.preferences,
                #[cfg(test)]
                is_older: false,
                note_rides: Default::default(),
                thawing: Default::default(),
                transport: Transport::default(),
                own_cycle: None,
                audition: None,
                tried: None,
                audition_tracks: Default::default(),
                private: Vec::new(),
                mix: Mix {
                    is_new: true,
                    inputs,
                    ..Mix::default()
                },
                jumps: 0,
                starts: 0,
                stops: 0,
                started_at: 0,
                changed: Changed::default(),
            },
            automation: Automation::default(),
            sounds: Sounds::default(),
            recording: Recording::default(),
            sharing: Sharing::default(),
            call: Call::default(),
            planner: Planner::default(),
            needs: Default::default(),
            overlay: None,
            held_gains: BTreeMap::new(),
            unseen: everything,
            unplanned: Default::default(),
            last_agent_task: 0,
            agent_seen: None,
            crossings: Vec::new(),
            told_crossings: HashSet::new(),
            groups_active: true,
            loops_failed: false,
            stack_view: StackView::default(),
            strip_selection: BTreeSet::new(),
            hidden_strips: BTreeSet::new(),
            is_closed: false,
            saved_from: None,
        };
        session.recording.open(&mut session.core);
        session.sounds.open(&mut session.core);
        session.sharing.open(&mut session.core);
        Ok(session)
    }

    /// Writes a copy with all files and the history, and goes on with that. The
    /// copy is not shared. Blocks while it copies.
    ///
    /// Refuses while files of the others are on their way, or disconnecting
    /// would interrupt work for the original on the sharing server.
    pub fn save_as(&mut self, path: &Path) -> Result<(), SessionError> {
        self.save_as_protecting_outgoing(path, false)
    }

    /// Nothing that somebody plays may be missing in a copy.
    pub(crate) fn check_recordings(&self) -> Result<(), SessionError> {
        if self.core.transport.recording {
            return Err(SessionError::say("Stop recording first."));
        }
        // One that the disk refuses lands in the copy.
        if self.recording.is_being_written() {
            return Err(SessionError::say(STILL_WRITING));
        }
        if self.recording.is_recovering() {
            return Err(SessionError::say(
                "A recording is being recovered. Try again in a moment.",
            ));
        }
        Ok(())
    }

    fn check_incoming(&self, without: &BTreeSet<FileHash>) -> Result<(), SessionError> {
        let missing = self.sharing.missing_in_all(&self.core);
        if missing.is_subset(without) {
            return Ok(());
        }
        Err(SessionError::Say(match missing.len() {
            1 => "One file of this project has not arrived from the others yet, and would be \
                  missing in the copy. Wait until everything is here, and save the copy then."
                .to_owned(),
            count => format!(
                "{count} files of this project have not arrived from the others yet, and would \
                 be missing in the copy. Wait until everything is here, and save the copy then."
            ),
        }))
    }

    /// How many recordings, renders and settings are missing across all alternatives of a
    /// current or former share. Reads the folder: do not ask in every frame.
    pub fn files_on_their_way(&self) -> usize {
        self.sharing.missing_in_all(&self.core).len()
    }

    /// The same files, and which of them nobody can send now. Do not ask in every frame.
    pub fn missing_files(&self) -> MissingFiles {
        self.sharing.missing_files(&self.core)
    }

    /// Like [`save_as`](Self::save_as), also if files have not arrived: their
    /// regions stay silent in the copy. For somebody who does not want to wait, or if
    /// nobody is there who has them. Still protects outgoing work.
    pub fn save_as_it_is(&mut self, path: &Path) -> Result<(), SessionError> {
        self.save_as_protecting_outgoing(path, true)
    }

    fn save_as_protecting_outgoing(
        &mut self,
        path: &Path,
        allow_missing: bool,
    ) -> Result<(), SessionError> {
        if let Some(reason) = self.prepare_to_disconnect() {
            return Err(SessionError::say(format!(
                "{reason} Wait for sharing to finish before saving a copy."
            )));
        }
        self.save_as_confirmed(path, allow_missing)
    }

    /// Waits until the disk has the song. After its first save, that includes the audio files of
    /// before, with their names. Then those of before go.
    fn flush_song(&mut self) -> Result<(), SessionError> {
        let failed = |error| SessionError::Io("The project could not be saved", error);
        if let Some(temporary) = self.saved_from.clone() {
            copy_missing(
                &temporary.path,
                &self.core.store,
                &mut self.recording.written,
            )
            .map_err(|error| match error {
                MediaError::Io(error) => failed(error),
                error => error.into(),
            })?;
        }
        let Some(folder) = self.core.editor.folder_mut() else {
            return Ok(());
        };
        if self.saved_from.is_some() {
            #[cfg(test)]
            self.recording.wait_for_disk().map_err(failed)?;
            let synced = project_file::sync_folder(&folder.files());
            project_file::if_possible(synced).map_err(failed)?;
        }
        folder.flush().map_err(failed)?;
        self.saved_from = None;
        Ok(())
    }

    /// Call only after asking about [`prepare_to_disconnect`](Self::prepare_to_disconnect).
    /// Consent to leave the original is separate from accepting missing files.
    pub fn save_as_confirmed(
        &mut self,
        path: &Path,
        allow_missing: bool,
    ) -> Result<(), SessionError> {
        let without = BTreeSet::new();
        let plan = self.plan_save_as(path, (!allow_missing).then_some(&without), false)?;
        self.save_at_once(plan)
    }

    /// Does all of [`prepare_save_as`](Self::prepare_save_as) at once. Nobody can edit before
    /// the copy is whole, but the caller waits for the disk. `shared_as` is from when the person
    /// has chosen Save As.
    pub fn save_as_without(
        &mut self,
        path: &Path,
        without: &BTreeSet<FileHash>,
        shared_as: Option<&SharedAs>,
    ) -> Result<(), SessionError> {
        self.check_shared_as(shared_as)?;
        let plan = self.plan_save_as(path, Some(without), true)?;
        self.save_at_once(plan)
    }

    /// Whoever has come to the original since then would lose it without a question. A share that
    /// has failed or ended has nobody left.
    fn check_shared_as(&self, before: Option<&SharedAs>) -> Result<(), SessionError> {
        let now = self.shared_as();
        if now.is_some() && now.as_ref() != before {
            return Err(SessionError::say(CHANGED_MEANWHILE));
        }
        Ok(())
    }

    fn save_at_once(&mut self, plan: SavingProject) -> Result<(), SessionError> {
        let mut copy = plan.write()?;
        match self.finish_save_as(&mut copy)? {
            true => Ok(()),
            false => Err(SessionError::say(CHANGED_MEANWHILE)),
        }
    }

    /// Prepares the same operation as [`save_as_confirmed`](Self::save_as_confirmed).
    /// `without` lists the files the person has agreed to leave out if still missing.
    /// The returned work can run on another thread. The session stays in the source
    /// project until [`finish_save_as`](Self::finish_save_as) accepts the result.
    pub fn prepare_save_as(
        &mut self,
        path: &Path,
        without: &BTreeSet<FileHash>,
    ) -> Result<impl FnOnce() -> Result<SavedProject, SessionError> + Send + use<>, SessionError>
    {
        let plan = self.plan_save_as(path, Some(without), true)?;
        Ok(move || plan.write())
    }

    fn plan_save_as(
        &mut self,
        path: &Path,
        without: Option<&BTreeSet<FileHash>>,
        background: bool,
    ) -> Result<SavingProject, SessionError> {
        self.check_recordings()?;
        if let Some(folder) = self.core.editor.folder() {
            if background {
                check_media_folder(&folder.files())?;
            } else {
                check_media_tree(&folder.files())?;
            }
        }
        // The others get it with the original. In the copy, everything counts as done.
        let mut notices = CrossingNotices::default();
        self.settle_crossings(&mut notices);
        let mut not_settled = Vec::new();
        for (id, told) in self.sharing.settle_all_elsewhere(&mut self.core) {
            match told {
                Ok(crossings) => self.tell(Some(id), crossings, &mut notices),
                Err(why) => not_settled.push((id, why)),
            }
        }
        notices.show(&mut self.core);
        // This song stays behind, and nobody asks the disk for it any more.
        self.finish_copies();
        // Settling can restore a region whose recording has not arrived.
        if let Some(without) = without {
            self.check_incoming(without)?;
        }
        // If this fails, a take that the disk has refused must still wait here.
        self.core.editor.write_waiting();
        let source = self.path();
        let place = self.core.place().map(Path::to_owned);
        let temporary = self
            .core
            .temporary
            .clone()
            .or_else(|| self.saved_from.clone());
        let alternatives: Vec<_> = self.alternatives().into_iter().map(|it| it.id).collect();
        let media = if background {
            let files = self.core.editor.folder().map(ProjectFolder::files);
            let freeze = place.iter().flat_map(|from| {
                alternatives
                    .iter()
                    .map(move |&id| freeze::folder_in(from, id))
            });
            files
                .into_iter()
                .chain(temporary.iter().map(|from| from.path.clone()))
                .chain(freeze)
                .map(MediaStamp::read)
                .collect()
        } else {
            Vec::new()
        };
        let editor = &mut self.core.editor;
        Ok(SavingProject {
            project: editor.prepare_copy(path)?,
            source,
            place,
            path: path.to_owned(),
            alternatives,
            recovery: self.recording.recovery_copy(),
            unconfirmed_audio: self.recording.unconfirmed_audio(),
            shared_as: self.shared_as(),
            not_settled,
            temporary,
            media,
            background,
        })
    }

    /// Returns whether the session goes on in the copy. It does not if the project has changed
    /// since [`prepare_save_as`](Self::prepare_save_as), which others can do at any time in a
    /// shared one: then the copy lacks something. Drop the result on a worker to remove an
    /// unaccepted copy or the last temporary media of a first save.
    pub fn finish_save_as(&mut self, copy: &mut SavedProject) -> Result<bool, SessionError> {
        self.check_recordings()?;
        self.check_shared_as(copy.shared_as.as_ref())?;
        if self.recording.is_waiting_for_disk(&mut self.core)
            || !self.core.editor.copy_is_current(&copy.project)
            || self.recording.recovery_copy() != copy.recovery
            || !copy.media.iter().all(MediaStamp::is_current)
        {
            return Ok(false);
        }
        let editor = &mut self.core.editor;
        let rest = if editor.is_written() {
            editor.outgoing().to_vec()
        } else {
            Vec::new()
        };
        let (store, recovery) = editor.keep_copy(&mut copy.project)?;
        let path = &copy.path;
        self.stop_file();
        self.recording.project_moved(path, recovery);
        self.sharing.send_last(&mut self.core, rest);
        for (id, why) in std::mem::take(&mut copy.not_settled) {
            let why = why.trim_end_matches('.');
            self.core.notice(self.in_place(
                Some(id),
                format!(
                    "Moss could not put together what several people have edited there: {why}. In \
                     the copy, nobody does that any more. Check in the copy that the music is \
                     where it belongs."
                ),
            ));
        }
        if let Some(error) = copy.freeze_error.take() {
            self.core.notice(format!(
                "Some tracks are not frozen in the copy, because their files could not be \
                 copied: {error}."
            ));
        }
        self.core.store = store;
        // The first save can have failed, too.
        self.saved_from = self.core.temporary.take().or(self.saved_from.take());
        let confirmed = match copy.first_save.take() {
            Some(mut written) => {
                self.recording.written.append(&mut written);
                self.saved_from = None;
                true
            }
            None => self.saved_from.is_none() || self.flush_song().is_ok(),
        };
        if !confirmed {
            self.core.notice(
                "The disk did not confirm the new project. Check the disk, and then save the \
                 project again.",
            );
        }
        // Of a project that was on no disk, they are only here.
        if let Err(error) = self.core.remember_inputs() {
            self.core.notice(error.to_string());
        }
        self.sounds.store_changed(&mut self.core);
        self.call.close(&mut self.core, &mut self.recording);
        self.sharing.follow(&mut self.core, false);
        self.sharing.close(None);
        self.sharing.open(&mut self.core);
        self.core.changed.sharing = true;
        self.unseen.other = true;
        Ok(true)
    }

    /// Cmd-S. Everything is on disk already; this marks the state in the history
    /// and waits for the disk.
    pub fn save(&mut self) -> Result<(), SessionError> {
        self.core.editor.save()?;
        self.recording.disk_is_well(&mut self.core);
        match self.saved_from {
            Some(_) => self.flush_song(),
            None => Ok(()),
        }
    }

    /// Ends a recording and keeps it, stops the sound, closes the plugins. Can take
    /// a second or two, and longer with a slow disk. Files that are still being imported
    /// go on with that when the project is opened again. The error says what the disk refuses, and
    /// which recording is not in the song but offered at the next start. Without one, the song is
    /// whole, and what comes back names new losses of plug-in settings.
    pub fn close(mut self) -> Result<Option<String>, SessionError> {
        self.shut_down(true)
    }

    fn shut_down(&mut self, tell_unsaved: bool) -> Result<Option<String>, SessionError> {
        if std::mem::replace(&mut self.is_closed, true) {
            return Ok(None);
        }
        let mut refused = Vec::from_iter(self.keep_tried().err());
        // Nobody is heard any more while the rest takes its time. The recording also ends the music.
        self.stop_file();
        self.call.close(&mut self.core, &mut self.recording);
        self.sounds.end_note_rides(&mut self.core);
        let offered = self.recording.interrupted().len();
        let known = self.core.changed.notices.len();
        self.recording.close(&mut self.core);
        // Not as a notice: the session is gone before anybody can read one.
        let mut told = Vec::new();
        if self.recording.interrupted().len() > offered {
            told.extend(self.core.changed.notices.drain(known..).map(|it| it.text));
        }
        refused.extend(self.automation.close(&mut self.core).err());
        refused.extend(self.keep_region_gains().err());
        let mut lost = self.recording.lost();
        let (files, unsaved) = self.close_sounds(tell_unsaved);
        lost.extend(files);
        if self.sharing.is_shared() {
            // What closing has changed comes after what the recording has waited for.
            self.finish_copies();
        }
        self.sharing.send_rest(&mut self.core);
        self.sharing.close(Some(&mut self.core));
        self.core.temporary = None;
        let refused = refused.into_iter().chain(self.flush_song().err());
        if let Some(temporary) = &self.saved_from {
            temporary.keep();
        }
        told.extend(refused.map(|error| error.to_string()));
        if !lost.is_empty() {
            told.push(format!(
                "This could not be saved, because the disk refuses it: {}.",
                lost.join(", ")
            ));
        }
        let is_whole = told.is_empty();
        if !unsaved.is_empty() {
            told.extend(
                unsaved
                    .iter()
                    .map(|(plugin, track)| settings_lost(plugin, track)),
            );
            // Another song can be open by the time that somebody reads it.
            let name = self.project().name();
            told.push(format!("Open “{name}” again and check the sound."));
        }
        if !is_whole {
            return Err(SessionError::Say(told.join(" ")));
        }
        Ok((!told.is_empty()).then(|| told.join(" ")))
    }

    /// The last edits go to the others when the disk here has them.
    pub(crate) fn finish_copies(&mut self) {
        let is_shared = self.sharing.is_shared();
        self.recording.finish_copies(&mut self.core, is_shared);
    }

    /// The folder of the project. `None` if it is not on disk.
    pub fn path(&self) -> Option<PathBuf> {
        Some(self.core.editor.folder()?.path().to_owned())
    }

    /// A local preference, shared by windows on this computer.
    pub fn drag_mode(&self) -> moss_project_model::DragMode {
        match std::fs::read(self.core.profile.folder().join("drag-mode")).as_deref() {
            Ok(b"trim") => moss_project_model::DragMode::NoOverlap,
            Ok(b"cross") => moss_project_model::DragMode::XFade,
            _ => moss_project_model::DragMode::Overlap,
        }
    }

    pub fn set_drag_mode(&self, mode: moss_project_model::DragMode) -> Result<(), SessionError> {
        let name = match mode {
            moss_project_model::DragMode::Overlap => "overlap",
            moss_project_model::DragMode::NoOverlap => "trim",
            moss_project_model::DragMode::XFade => "cross",
        };
        std::fs::write(self.core.profile.folder().join("drag-mode"), name)
            .map_err(|e| SessionError::Io("Could not remember Drag mode", e))
    }

    /// What the window has put into [`set_window_state`](Self::set_window_state).
    pub fn window_state(&self) -> &[u8] {
        let folder = self.core.editor.folder();
        folder.map_or(&[], |folder| &folder.local().window)
    }

    /// Additional window options that older versions do not know.
    pub fn window_extra(&self) -> &[u8] {
        self.core
            .editor
            .folder()
            .map_or(&[], |folder| &folder.local().window_extra)
    }

    /// Keeps this with the project, only on this computer.
    pub fn set_window_state(&mut self, state: Vec<u8>) -> Result<(), SessionError> {
        self.set_window_state_with_extra(state, self.window_extra().to_vec())
    }

    pub fn set_window_state_with_extra(
        &mut self,
        state: Vec<u8>,
        extra: Vec<u8>,
    ) -> Result<(), SessionError> {
        let Some(folder) = self.core.editor.folder_mut() else {
            return Ok(());
        };
        let saved = folder.update_local(|local| {
            local.window = state;
            local.window_extra = extra;
        });
        saved.map_err(|error| SessionError::Io("The window could not be remembered", error))
    }

    // ---- editing ----------------------------------------------------------

    pub fn project(&self) -> &Project {
        self.core.editor.project()
    }

    /// The song closes, and somebody still holds them.
    fn keep_region_gains(&mut self) -> Result<(), SessionError> {
        let mut gains = std::mem::take(&mut self.held_gains);
        let project = self.core.editor.project();
        gains.retain(|&id, db| project.clip(id).is_some_and(|clip| clip.gain_db != *db));
        match gains.is_empty() {
            true => Ok(()),
            false => Ok(self.edit(|e| e.set_clip_gains(&gains))?),
        }
    }

    /// What to show and play during a drag. An empty map lets go without an edit.
    pub fn hold_region_gains(&mut self, gains: BTreeMap<ClipId, f64>) {
        if self.held_gains == gains {
            return;
        }
        let project = self.core.editor.project();
        let clips = self.held_gains.keys().chain(gains.keys());
        let mut tracks: BTreeSet<_> = clips
            .filter_map(|&id| Some(project.clip(id)?.track))
            .collect();
        if gains.is_empty() {
            // Meanwhile, an edit can have planned them without a print that fits again.
            project.add_listeners(&mut tracks);
        }
        // Not as an edit, which would compute the takes that wait to land again.
        let news = &mut self.unplanned.1.tracks;
        tracks.retain(|id| !news.contains(id));
        news.extend(tracks);
        self.held_gains = gains;
        self.core.changed.region_gains = true;
    }

    /// The gain in a hand, or else the one in the project.
    pub fn region_gain(&self, clip: &Clip) -> f64 {
        let held = self.held_gains.get(&clip.id);
        held.copied().unwrap_or(clip.gain_db)
    }

    /// Carries out one gesture. It is on disk when this returns, and is heard and
    /// sent with the next tick. Do not undo or receive changes in here.
    pub fn edit<R>(
        &mut self,
        gesture: impl FnOnce(&mut Editor) -> Result<R, EditError>,
    ) -> Result<R, EditError> {
        self.core
            .editor
            .with_groups(self.groups_active, &self.strip_selection, gesture)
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
                .ok_or_else(|| crate::playback_plan::Material::file_state(sounds, file))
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
        if self.recording.undo(&mut self.core)? {
            return Ok("Record".into());
        }
        let (label, reasons) = self.core.editor.undo_with_reasons(scope)?;
        if label == "Record" {
            // It may have been stopped just now, and nobody was told of it yet.
            self.core.changed.recorded = FinishedRecording::default();
        }
        for why in reasons {
            self.core.notice(format!("Undo {label}: {why}"));
        }
        Ok(label)
    }

    /// Undoes single changes from the history window.
    pub fn undo_changes(&mut self, ids: &[moss_project_model::ChangeId]) -> Result<(), EditError> {
        for why in self.core.editor.undo_changes(ids)? {
            self.core.notice(why);
        }
        Ok(())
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

    /// This switch never goes into the project or the local settings file.
    pub fn groups_active(&self) -> bool {
        self.groups_active
    }

    pub fn set_groups_active(&mut self, active: bool) {
        self.groups_active = active;
        self.core.changed.tracks = true;
    }

    /// Keep the current focus if possible. An empty list ends a range.
    pub fn select_strips(&mut self, tracks: &[TrackId]) {
        let focus = self
            .selected_track()
            .filter(|t| tracks.is_empty() || tracks.contains(t));
        self.select_tracks(focus, tracks);
    }

    /// Set focus and membership together so the live instrument only changes once.
    pub fn select_tracks(&mut self, focus: Option<TrackId>, tracks: &[TrackId]) {
        let exists = |t: &TrackId| self.project().track(*t).is_some();
        let focus = focus
            .filter(exists)
            .or_else(|| tracks.iter().copied().find(exists));
        let ids: BTreeSet<_> = tracks.iter().copied().chain(focus).filter(exists).collect();
        self.select_track(focus);
        self.hidden_strips = ids
            .iter()
            .copied()
            .filter(|id| self.project().track(*id).is_some_and(|t| !t.is_shown))
            .collect();
        self.strip_selection = ids;
        self.core.changed.tracks = true;
    }

    /// A move keeps the selection. A row that disappears leaves the others intact.
    pub fn reconcile_tracks(&mut self) {
        if let Some(focus) = self.selected_track() {
            let visible = self.visible_parent(focus, false);
            if visible != focus && self.visible_parent(focus, true) != focus {
                let selected: Vec<_> = self
                    .selected_tracks()
                    .into_iter()
                    .map(|id| self.visible_parent(id, false))
                    .collect();
                self.select_tracks(Some(visible), &selected);
            }
        }
        let project = self.core.editor.project();
        self.hidden_strips
            .retain(|id| project.track(*id).is_some_and(|t| !t.is_shown));
        let before = self.strip_selection.len();
        self.strip_selection.retain(|id| {
            project
                .track(*id)
                .is_some_and(|t| t.is_shown || self.hidden_strips.contains(id))
        });
        if before == self.strip_selection.len()
            && self
                .selected_track()
                .is_none_or(|id| project.track(id).is_some())
        {
            return;
        }
        let focus = self
            .selected_track()
            .filter(|id| self.strip_selection.contains(id))
            .or_else(|| {
                project
                    .tracks_in_order()
                    .into_iter()
                    .chain(project.strips_in_order())
                    .find(|t| self.strip_selection.contains(&t.id))
                    .map(|t| t.id)
            });
        let remaining = std::mem::take(&mut self.strip_selection);
        self.select_track(focus);
        self.strip_selection = remaining;
        self.core.changed.tracks = true;
    }

    pub fn follows_stacks(&self) -> bool {
        !self.stack_view.independent
    }

    pub fn follow_stacks(&mut self, follow: bool) {
        self.stack_view.independent = !follow;
        self.core.changed.tracks = true;
    }

    pub fn closed(&self, id: TrackId, mixer: bool) -> bool {
        let view = &self.stack_view;
        let closed = if mixer && view.independent {
            &view.mixer_closed
        } else {
            &view.closed
        };
        closed.contains(&id) && self.project().stack_kind(id).is_some()
    }

    pub fn visible_parent(&self, id: TrackId, mixer: bool) -> TrackId {
        self.project()
            .ancestors(id)
            .filter(|&p| self.closed(p, mixer))
            .last()
            .unwrap_or(id)
    }

    pub fn visible_tracks(&self, mixer: bool) -> Vec<&moss_project_model::Track> {
        let mut rows = if mixer {
            self.project().strips_in_order()
        } else {
            self.project().tracks_in_order()
        };
        rows.retain(|t| self.visible_parent(t.id, mixer) == t.id);
        rows
    }

    pub fn toggle_stack(&mut self, id: TrackId, mixer: bool, all: bool) {
        let close = !self.closed(id, mixer);
        let ids = if all {
            self.project()
                .strips_in_order()
                .into_iter()
                .filter(|t| self.project().stack_kind(t.id).is_some())
                .map(|t| t.id)
                .collect()
        } else {
            vec![id]
        };
        let view = &mut self.stack_view;
        let closed = if mixer && view.independent {
            &mut view.mixer_closed
        } else {
            &mut view.closed
        };
        for id in ids {
            if close {
                closed.insert(id);
            } else {
                closed.remove(&id);
            }
        }
        if close && let Some(focus) = self.selected_track() {
            let next = self.visible_parent(focus, mixer);
            let mut selected: Vec<_> = self
                .selected_tracks()
                .into_iter()
                .filter(|&t| self.visible_parent(t, mixer) == t)
                .collect();
            selected.push(next);
            self.select_tracks(Some(next), &selected);
        }
        self.core.changed.tracks = true;
    }

    pub fn selected_tracks(&self) -> Vec<TrackId> {
        let Some(focus) = self.selected_track() else {
            return Vec::new();
        };
        if self.strip_selection.len() <= 1 {
            return vec![focus];
        }
        self.project()
            .track_order()
            .into_iter()
            .map(|t| t.id)
            .filter(|id| self.strip_selection.contains(id))
            .collect()
    }

    pub fn create_track_stack(
        &mut self,
        ids: &[TrackId],
        kind: moss_project_model::StackKind,
        name: &str,
        colour: Option<u32>,
    ) -> Result<TrackId, EditError> {
        self.edit(|e| {
            e.group_within(moss_sharing::MAX_CHANGE, "Create Track Stack", |e| {
                let id = e.create_track_stack(ids, kind, name)?;
                if colour.is_some() {
                    e.set_track_colour(id, colour)?;
                }
                Ok(id)
            })
        })
    }
    pub fn convert_folder_stack(&mut self, id: TrackId) -> Result<TrackId, EditError> {
        self.edit(|e| {
            e.group_within(
                moss_sharing::MAX_CHANGE,
                "Convert Folder Stack to Summing Stack",
                |e| e.convert_folder_stack(id),
            )
        })
    }
    pub fn flatten_track_stack(&mut self, id: TrackId) -> Result<Vec<TrackId>, EditError> {
        self.edit(|e| {
            e.group_within(moss_sharing::MAX_CHANGE, "Flatten Track Stack", |e| {
                e.flatten_track_stack(id)
            })
        })
    }
    /// Paste relative to the top copied row, counting folded tracks too.
    /// A stack containing a source stands for the original selection.
    pub fn paste_tracks(
        project: &Project,
        track: TrackId,
        rows: &[(TrackId, usize)],
    ) -> Result<Vec<Option<TrackId>>, EditError> {
        let top = rows.iter().map(|r| r.1).min().unwrap_or_default();
        let tracks = project.tracks_in_order();
        let back_home = rows
            .iter()
            .any(|(source, _)| project.ancestors(*source).any(|id| id == track));
        let row = tracks
            .iter()
            .position(|t| t.id == track)
            .ok_or(EditError::NoSuchTrack(track))?;
        Ok(rows
            .iter()
            .map(|&(source, i)| {
                if back_home {
                    Some(source)
                } else {
                    tracks.get(row + i - top).map(|t| t.id)
                }
            })
            .collect())
    }

    pub fn move_tracks_to(
        &mut self,
        ids: &[TrackId],
        stack: Option<TrackId>,
        below: Option<TrackId>,
    ) -> Result<(), EditError> {
        self.edit(|e| e.move_tracks_to(ids, stack, below))
    }

    pub fn strip_selected(&self, track: TrackId) -> bool {
        if self.strip_selection.is_empty() {
            self.selected_track() == Some(track)
        } else {
            self.strip_selection.contains(&track)
        }
    }

    pub fn selected_strips(&self, track: TrackId) -> Vec<TrackId> {
        if self.strip_selection.len() > 1 && self.strip_selection.contains(&track) {
            self.project()
                .strips_in_order()
                .into_iter()
                .map(|t| t.id)
                .filter(|id| self.strip_selection.contains(id))
                .collect()
        } else {
            vec![track]
        }
    }

    pub(crate) fn linked(&self, track: TrackId, setting: Field) -> BTreeSet<TrackId> {
        let mut result = if self.groups_active {
            self.project().linked_tracks(track, setting)
        } else {
            BTreeSet::from([track])
        };
        if self.strip_selection.contains(&track) {
            result.extend(
                self.strip_selection
                    .iter()
                    .copied()
                    .filter(|id| self.project().track(*id).is_some()),
            );
        }
        result
    }

    pub fn rename_tracks(&mut self, tracks: &[TrackId], name: &str) -> Result<(), EditError> {
        self.edit(|e| Self::rename_tracks_in(e, tracks, name))
    }

    /// Also used inside a larger agent edit, where names refer to the draft.
    pub fn rename_tracks_in(
        e: &mut Editor,
        tracks: &[TrackId],
        name: &str,
    ) -> Result<(), EditError> {
        let label = if tracks.len() == 1 {
            "Rename Track"
        } else {
            "Rename Tracks"
        };
        e.group_within(moss_sharing::MAX_CHANGE, label, |e| {
            let mut found = false;
            for &id in tracks {
                if id != TrackId::OUTPUT && e.project().track(id).is_some() {
                    e.rename_track(id, name)?;
                    found = true;
                }
            }
            if !found {
                return Err(EditError::WrongKind("select a track to rename"));
            }
            Ok(())
        })
    }

    /// The New Track dialog: tracks below each other with all their settings, as one step.
    pub fn add_tracks(&mut self, new: &TracksToAdd) -> Result<Vec<TrackId>, EditError> {
        let (kind, one, several) = match new.setup {
            TrackSetup::Instrument(_) => (
                TrackKind::Instrument,
                "New Software Instrument Track",
                "New Software Instrument Tracks",
            ),
            TrackSetup::Audio => (TrackKind::Audio, "New Audio Track", "New Audio Tracks"),
            TrackSetup::Bus => (TrackKind::Bus, "New Bus", "New Buses"),
        };
        let label = if new.count == 1 { one } else { several };
        self.edit(|e| {
            e.group_within(moss_sharing::MAX_CHANGE, label, |e| {
                let mut added: Vec<TrackId> = Vec::new();
                for _ in 0..new.count {
                    let name = match new.name.trim() {
                        name if name.is_empty() || new.count == 1 => name.to_owned(),
                        name => e.unused_name(name),
                    };
                    let after = added.last().copied().or(new.after);
                    let id = e.add_track(kind, &name, after)?;
                    if new.colour.is_some() {
                        e.set_track_colour(id, new.colour)?;
                    }
                    if let TrackSetup::Instrument(Some(device)) = &new.setup {
                        e.add_slot(id, device.clone(), None, None)?;
                    }
                    // Otherwise only the mixer would show it.
                    if e.project().track(id).is_some_and(|t| !t.is_shown) {
                        e.show_in_tracks(&[id], true)?;
                    }
                    if let Some(output) = new.output {
                        e.set_output(&[id], output)?;
                    }
                    added.push(id);
                }
                Ok(added)
            })
        })
    }

    /// Copy settings together below the last original, in the supplied order.
    pub fn duplicate_tracks(&mut self, tracks: &[TrackId]) -> Result<Vec<TrackId>, EditError> {
        let tracks: Vec<_> = tracks
            .iter()
            .copied()
            .filter(|&t| t != TrackId::OUTPUT && self.project().track(t).is_some())
            .collect();
        self.edit(|e| {
            Self::duplicate_tracks_in(e, &tracks, |editor, slot| {
                editor.slot_locked_by(slot.id).is_none()
            })
        })
    }

    pub fn duplicate_tracks_in(
        e: &mut Editor,
        tracks: &[TrackId],
        available: impl Fn(&Editor, &moss_project_model::Slot) -> bool,
    ) -> Result<Vec<TrackId>, EditError> {
        // A stack takes its subtracks along.
        let mut roots = e.project().track_roots(tracks);
        roots.sort_by_key(|id| tracks.iter().position(|t| t == id));
        let Some(&last) = roots.last() else {
            return Err(EditError::WrongKind("select a track to duplicate"));
        };
        let parent = e.project().track(last).and_then(|t| t.stack);
        let below = e.track_below(last);
        let label = if roots.len() == 1 {
            "Duplicate Track"
        } else {
            "Duplicate Tracks"
        };
        e.group_within(moss_sharing::MAX_CHANGE, label, |e| {
            let mut copies = Vec::new();
            for &id in &roots {
                copies.push(e.duplicate_track_with_slots(id, &available)?);
            }
            if copies.len() > 1 {
                e.move_tracks_to(&copies, parent, below)?;
            }
            Ok(copies)
        })
    }

    pub fn render_tracks(&mut self, tracks: &[TrackId]) -> Result<(), SessionError> {
        let mut requested = false;
        let mut problem = None;
        for &track in tracks {
            match self.render_track(track) {
                Ok(()) => requested = true,
                Err(error) => problem = Some(error),
            }
        }
        if requested {
            Ok(())
        } else {
            Err(problem.unwrap_or_else(|| SessionError::say("Select a track to render.")))
        }
    }

    pub fn audio_tracks(&self, ids: &[TrackId]) -> Vec<TrackId> {
        self.project()
            .tracks_in_order()
            .into_iter()
            .filter(|t| t.kind == TrackKind::Audio && ids.contains(&t.id))
            .map(|t| t.id)
            .collect()
    }

    /// Check the whole run before changing any input. During a swap, do not let
    /// a temporary collision disarm a track that will have its own input.
    pub fn set_track_inputs(
        &mut self,
        tracks: &[TrackId],
        input: InputChannels,
    ) -> Result<(), SessionError> {
        self.set_track_inputs_of(self.input_channels(), tracks, input)
    }

    /// The same for who knows already how many `channels` the device has.
    pub fn set_track_inputs_of(
        &mut self,
        channels: u16,
        tracks: &[TrackId],
        input: InputChannels,
    ) -> Result<(), SessionError> {
        let ids = self.audio_tracks(tracks);
        if ids.is_empty() {
            return Err(SessionError::say(
                "Select audio tracks to choose their inputs.",
            ));
        }
        if ids.iter().any(|t| self.core.mix.recorded.contains(t)) {
            return Err(SessionError::say("Stop recording before changing inputs."));
        }
        let room = input.room(channels);
        if ids.len() > usize::from(room) {
            return Err(SessionError::say(
                "There are too few inputs. Choose a lower input or select fewer audio tracks.",
            ));
        }
        let previous = self.core.mix.inputs.clone();
        let mut changed = Vec::new();
        let mut first = input.first;
        let mut assigned = Vec::new();
        for &id in &ids {
            let channels = InputChannels { first, ..input };
            if self.track_input(id) != channels {
                changed.push(id);
            }
            // Also if it is the same as in Settings, which can change.
            self.core.mix.inputs.insert(id, channels);
            if self.core.mix.armed.contains(&id) {
                assigned.push(channels);
            }
            first += input.count();
        }
        // Do not change monitoring, meters or arms until the settings are safe.
        if let Err(error) = self.core.remember_inputs() {
            self.core.mix.inputs = previous;
            return Err(error);
        }
        for id in changed {
            self.recording.take_input_level(&self.core, id);
        }
        let mut armed = std::mem::take(&mut self.core.mix.armed);
        armed.retain(|&id| ids.contains(&id) || !assigned.contains(&self.track_input(id)));
        self.core.mix.armed = armed;
        self.core.changed.tracks = true;
        self.recording.track_changed(&mut self.core);
        Ok(())
    }

    /// Keep the original targets while macOS asks for microphone permission.
    /// Option-click disarms the other tracks, including group members.
    pub fn arm_for_recording(
        &mut self,
        ids: &[TrackId],
        lead: TrackId,
        on: bool,
        exclusive: bool,
    ) -> Result<(), SessionError> {
        let (members, ids, lead) =
            self.recording_selection(ids, lead, !exclusive && self.groups_active)?;
        if exclusive {
            self.arm_track_exclusively(lead, on);
            if on && ids.len() > 1 {
                for id in ids {
                    self.arm_one(id, true);
                }
                self.recording.track_changed(&mut self.core);
            }
        } else {
            let selection = std::mem::replace(&mut self.strip_selection, ids);
            self.arm_linked(lead, on, &members);
            self.strip_selection = selection;
        }
        Ok(())
    }

    pub fn monitor_tracks(&mut self, tracks: &[TrackId], on: bool) -> Result<(), SessionError> {
        let audio = self.audio_tracks(tracks);
        if audio.is_empty() {
            return Err(SessionError::say(
                "Select an audio track to monitor its input.",
            ));
        }
        if on {
            // Before the first of them is on.
            (self.core.editor).check_not_frozen(audio.iter().copied())?;
        }
        for track in audio {
            self.set_monitoring(track, on)?;
        }
        Ok(())
    }

    pub fn set_flex_modes(
        &mut self,
        tracks: &[(TrackId, Option<moss_project_model::FlexMode>)],
    ) -> Result<(), EditError> {
        self.edit(|e| Self::set_flex_modes_in(e, tracks))
    }

    pub fn set_flex_modes_in(
        e: &mut Editor,
        tracks: &[(TrackId, Option<moss_project_model::FlexMode>)],
    ) -> Result<(), EditError> {
        e.group("Change Flex Mode", |e| {
            let mut found = false;
            for &(id, mode) in tracks {
                if e.project()
                    .track(id)
                    .is_some_and(|t| t.kind == TrackKind::Audio)
                {
                    e.set_track_flex(id, mode)?;
                    found = true;
                }
            }
            if !found {
                return Err(EditError::WrongKind(
                    "select an audio track to change Flex mode",
                ));
            }
            Ok(())
        })
    }

    /// The strip where the user chose the effect determines its initial mix,
    /// even when the other strips have different routing.
    pub fn insert_effects(
        &mut self,
        tracks: &[TrackId],
        device: Device,
        index: Option<usize>,
    ) -> Result<Vec<SlotId>, EditError> {
        self.edit(|e| Self::insert_effects_in(e, tracks, device, index))
    }

    pub fn insert_effects_in(
        e: &mut Editor,
        tracks: &[TrackId],
        device: Device,
        index: Option<usize>,
    ) -> Result<Vec<SlotId>, EditError> {
        if device.is_instrument() {
            return Err(EditError::WrongKind("choose an effect"));
        }
        let defaults = match (&device, tracks.first()) {
            (Device::BuiltIn(d), Some(&track)) => crate::effects::effect_of(d)
                .map(|effect| Self::effect_defaults(e.project(), track, effect))
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let label = format!("Add {}", device.name());
        e.group_for_plugins(&label, |e| {
            let (mut slots, mut locked) = (Vec::new(), None);
            for &id in tracks {
                let Some(track) = e.project().track(id) else {
                    continue;
                };
                if track.kind == TrackKind::Folder {
                    continue;
                }
                if device.midi_effect().is_some() {
                    if track.kind != TrackKind::Instrument
                        || e.project().midi_slots(id).len() >= moss_project_model::MAX_MIDI_FX
                    {
                        continue;
                    }
                    let instrument = e.project().instrument(id).map(|slot| slot.id);
                    if instrument.is_some_and(|id| e.slot_locked_by(id).is_some()) {
                        // It is refused, with the name of the owner.
                        locked = e.add_slot(id, device.clone(), index, None).err();
                        continue;
                    }
                } else if e
                    .project()
                    .slots(id)
                    .iter()
                    .filter(|s| !s.device.is_instrument())
                    .count()
                    >= moss_audio_engine::MAX_SLOTS - 1
                {
                    continue;
                }
                let slot = e.add_slot(id, device.clone(), index, None)?;
                if !defaults.is_empty() {
                    e.turn_knobs(slot, &defaults)?;
                }
                slots.push(slot);
            }
            if slots.is_empty() {
                return Err(locked.unwrap_or(EditError::WrongKind(
                    "choose a compatible, unlocked track with room for an effect",
                )));
            }
            Ok(slots)
        })
    }

    pub fn insert_builtin_effects(
        &mut self,
        tracks: &[TrackId],
        effect: crate::Effect,
        index: Option<usize>,
    ) -> Result<Vec<SlotId>, EditError> {
        self.insert_effects(tracks, crate::effects::device_of(effect), index)
    }

    /// Add one send per selected strip, regardless of how many sends it already
    /// has. Additional group members follow only at the same slot as the lead.
    pub fn add_sends(
        &mut self,
        tracks: &[TrackId],
        bus: Option<TrackId>,
    ) -> Result<TrackId, EditError> {
        Self::add_sends_in(&mut self.core.editor, tracks, bus, self.groups_active)
            .map(|(bus, _)| bus)
    }

    /// The first requested strip leads the group. Return new sends in request
    /// order, followed by the extra strips, so callers can initialise just these.
    pub fn add_sends_in(
        e: &mut Editor,
        tracks: &[TrackId],
        bus: Option<TrackId>,
        linked: bool,
    ) -> Result<AddedSends, EditError> {
        let mut seen = BTreeSet::new();
        let mut ids: Vec<_> = tracks
            .iter()
            .copied()
            .filter(|&id| seen.insert(id))
            .collect();
        if linked && let Some(&lead) = tracks.first() {
            let slot = e.project().sends(lead).len();
            if let Some(&field) = Field::GROUP_SENDS.get(slot) {
                ids.extend(
                    e.project()
                        .linked_tracks(lead, field)
                        .into_iter()
                        .filter(|&id| e.project().sends(id).len() == slot && seen.insert(id)),
                );
            }
        }
        ids.retain(|&id| {
            e.project()
                .track(id)
                .is_some_and(|t| t.kind != TrackKind::Folder)
                && id != TrackId::OUTPUT
                && e.project().sends(id).len() < moss_project_model::MAX_SENDS
                && bus.is_none_or(|b| id != b && !e.project().would_cycle(id, b))
        });
        if ids.is_empty() {
            return Err(EditError::WrongKind(
                "choose a track with room for a send that can reach this bus",
            ));
        }
        // Membership is already resolved, so a nested add_send must not expand it again.
        e.with_groups(false, &BTreeSet::new(), |e| {
            e.group("Add Send", |e| {
                let bus = match bus {
                    Some(id) => id,
                    None => e.add_track(TrackKind::Bus, "", None)?,
                };
                let mut sends = Vec::new();
                for id in ids {
                    sends.push((id, e.add_send(id, bus)?));
                }
                Ok((bus, sends))
            })
        })
    }

    pub fn set_track_outputs(
        &mut self,
        tracks: &[TrackId],
        to: Option<TrackId>,
    ) -> Result<(), EditError> {
        self.edit(|e| Self::set_track_outputs_in(e, tracks, to))
    }

    pub fn set_track_outputs_in(
        e: &mut Editor,
        tracks: &[TrackId],
        to: Option<TrackId>,
    ) -> Result<(), EditError> {
        let tracks: Vec<_> = tracks
            .iter()
            .copied()
            .filter(|&id| {
                id != TrackId::OUTPUT
                    && e.project()
                        .track(id)
                        .is_some_and(|t| t.kind != TrackKind::Folder)
                    && to.is_none_or(|b| id != b && !e.project().would_cycle(id, b))
            })
            .collect();
        if tracks.is_empty() {
            return Err(EditError::WrongKind(
                "choose an output that does not feed back into the selected tracks",
            ));
        }
        e.set_output(&tracks, to)
    }

    pub fn set_track_colour(
        &mut self,
        track: TrackId,
        colour: Option<u32>,
    ) -> Result<(), EditError> {
        let tracks = self.linked(track, Field::GROUP_COLOUR);
        self.edit(|e| {
            e.group("Change Track Colour", |e| {
                for id in tracks {
                    e.set_track_colour(id, colour)?;
                }
                Ok(())
            })
        })
    }

    /// Regions that begin and end together. No other layer of the original
    /// track is selected by a click.
    pub fn grouped_regions(&self, id: ClipId) -> Vec<ClipId> {
        let project = self.project();
        let Some(clip) = project.clip(id) else {
            return Vec::new();
        };
        let mut ids = vec![id];
        if self.groups_active {
            ids.extend(project.partners(clip));
        }
        ids
    }

    pub fn track_state(&self, track: TrackId) -> TrackState {
        let mix = &self.core.mix;
        TrackState {
            monitoring: self.recording.explicit(track),
            input_monitoring: self.recording.monitoring(&self.core, track),
            selected: mix.selected == Some(track),
            soloed: mix.soloed.contains(&track),
            armed: if self.project().stack_kind(track).is_some() {
                let mut candidates = self
                    .project()
                    .descendants(track)
                    .filter(|&id| self.can_arm(id))
                    .peekable();
                candidates.peek().is_some()
                    && candidates.all(|id| match self.core.track_kind(id) {
                        Some(TrackKind::Audio) => mix.armed.iter().any(|&other| {
                            self.core.input_of(other) == self.core.input_of(id)
                                && self
                                    .project()
                                    .ancestors(other)
                                    .any(|parent| parent == track)
                        }),
                        _ => mix.armed_instruments.contains(&id),
                    })
            } else {
                mix.armed_instruments.contains(&track) || mix.armed.contains(&track)
            },
            silenced_by_solo: mix.solo.silences(track)
                && (self.project().stack_kind(track)
                    != Some(moss_project_model::StackKind::Folder)
                    || self
                        .project()
                        .controlled_strips(track)
                        .iter()
                        .all(|&id| mix.solo.silences(id))),
        }
    }

    /// The one place that knows it, for all that show a track. Mutes count as they are at this
    /// moment, on their curve or in a hand. A solo also shuts sends.
    pub fn silence(&self, track: TrackId) -> Option<Silence> {
        let project = self.project();
        let is_off = |send| {
            let send = project.send(send);
            send.is_some_and(|it| !self.core.mix.solo.lets_through(it.track, it.to))
        };
        let is_shut = |of: Automated| {
            matches!(of, Automated::Level(send) if is_off(send))
                || self.value_of(of).is_some_and(|value| of.is_shut_at(value))
        };
        if is_shut(Automated::Mute(track)) {
            return Some(Silence::Muted);
        }
        if let Some(stack) = project.silencing_stack(track, is_shut) {
            return Some(Silence::Stack(stack));
        }
        (self.track_state(track).silenced_by_solo).then_some(Silence::Solo)
    }

    /// Only for this computer, as everything that is in [`TrackState`].
    pub fn solo_tracks(&mut self, tracks: &[TrackId], on: bool) {
        let tracks: BTreeSet<_> = tracks
            .iter()
            .flat_map(|&t| self.linked(t, Field::GROUP_SOLO))
            .filter(|&id| id != TrackId::OUTPUT)
            .collect();
        self.solo_strips(&tracks, on);
    }

    /// The caller has already resolved groups. Ignore mixer selection.
    pub fn solo_strips(&mut self, tracks: &BTreeSet<TrackId>, on: bool) {
        for track in tracks {
            if *track == TrackId::OUTPUT || self.project().track(*track).is_none() {
                continue;
            }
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
        let db = db.clamp(
            moss_project_model::MIN_VOLUME_DB,
            moss_project_model::MAX_VOLUME_DB,
        );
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

    /// The stars and groups of plug-ins on this Mac. No project has them.
    pub fn plugin_favorites(&self) -> &FavoritesFile {
        self.core.profile.plugin_favorites()
    }

    /// Uses other settings at once. If a device cannot be opened, the old ones stay.
    pub fn set_preferences(&mut self, new: Preferences) -> Result<(), SessionError> {
        self.change_preferences(new, |engine, preferences| {
            engine.set_output(preferences.output.clone(), preferences.buffer_frames)
        })
    }

    pub(crate) fn change_preferences(
        &mut self,
        mut new: Preferences,
        mut set_output: impl FnMut(&mut Engine, &Preferences) -> Result<(), EngineError>,
    ) -> Result<(), SessionError> {
        new.check_ranges();
        self.recording.check_preferences(&self.core, &new)?;
        let old = self.core.preferences.clone();
        let has_new_size = new.buffer_frames != old.buffer_frames;
        let has_new_output = !self.core.is_offline && (has_new_size || new.output != old.output);
        let closed = match has_new_size {
            true => self.recording.close_for_new_size(&mut self.core),
            false => None,
        };
        if has_new_output {
            // An error can leave nothing that plays, and the window says why.
            self.core.changed.devices = true;
            if let Err(error) = set_output(&mut self.core.engine, &new) {
                if closed.is_some() {
                    self.recording.reopen_closed(&mut self.core);
                }
                if has_new_size {
                    self.recording.reopen_call_input(&self.core);
                }
                return Err(error.into());
            }
        }
        self.core.preferences = new;
        let result = (self.recording).preferences_changed(&mut self.core, &old, closed.as_deref());
        if result.is_err() {
            self.core.preferences = old;
            if has_new_output {
                // If that fails, too, the window says why nothing plays.
                let _ = set_output(&mut self.core.engine, &self.core.preferences);
            }
            if closed.is_some() {
                self.recording.reopen_closed(&mut self.core);
            }
        }
        if has_new_size {
            self.recording.reopen_call_input(&self.core);
        }
        self.set_keyboard_transpose(self.core.preferences.keyboard_transpose);
        self.core.update_metronome();
        if !self.core.preferences.hears_call {
            self.call.close(&mut self.core, &mut self.recording);
        }
        self.call.preferences_changed(&self.core);
        self.core.changed.devices = true;
        result
    }

    /// For somebody who chooses the same input in the settings once more. With the system setting,
    /// that can be another device by now.
    pub fn choose_input_again(&mut self) -> Result<(), SessionError> {
        self.recording.input_chosen_again(&mut self.core)
    }

    /// The same for the output, if another one plays in its place.
    pub fn choose_output_again(&mut self) -> Result<(), SessionError> {
        self.core.changed.devices = true;
        Ok(self.core.engine.choose_output_again()?)
    }

    /// The output that plays now, with its latency.
    pub fn output(&self) -> &OutputInfo {
        self.core.engine.output()
    }

    /// Why nothing is heard, as a sentence.
    pub fn output_problem(&self) -> Option<&str> {
        self.core.engine.problem()
    }

    /// True once the system has refused real-time priority to the audio of this
    /// project. Sound goes on, with more dropouts.
    pub fn realtime_denied(&self) -> bool {
        self.core.engine.realtime_denied()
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
        let room_starts = self.sharing.receive(core);
        let mut notices = CrossingNotices::default();
        self.settle_crossings(&mut notices);
        self.settle_elsewhere(&mut notices);
        notices.show(&mut self.core);
        self.sharing.move_on(&mut self.core);
        self.sharing.look_at_take_backs(&mut self.core);
        if self.core.transport.playing && self.core.is_heard_alone() {
            // The room plays. Its first automation must not land where one listened alone.
            self.end_audition();
        }
        let core = &mut self.core;
        let mut arrived = self.sharing.take_arrived();
        self.recording.tick(core, &mut self.sounds);
        arrived.append(&mut self.recording.written);
        self.call.tick(core, &self.sharing, &mut self.recording);
        self.automation.tick(core);

        let mut dirty = core.editor.take_dirty();
        // Loops of 0.2.3 are there from the start, come from others or with undo.
        // They sound right without this until somebody edits their notes.
        if !core.transport.recording && !self.loops_failed && self.sharing.is_quiet() {
            if let Err(error) = core.editor.save_loop_edges() {
                self.loops_failed = true;
                core.notice(format!(
                    "Moss could not save the MIDI loop lengths. {error}. \
                     Reopen the project before editing the looped notes."
                ));
            }
            add(&mut dirty, &core.editor.take_dirty());
        }
        self.refresh_tried(!dirty.is_empty());
        self.check_held_zones();
        let core = &mut self.core;
        add(&mut self.unseen, &dirty);
        let before = std::mem::take(&mut self.unseen);
        let playhead = core.engine.playhead() as Ticks;
        if (playhead - self.needs.1).abs() > TICKS_PER_WHOLE {
            self.needs = (self.planner.needs(playhead), playhead);
        }
        let (here, elsewhere) = (self.sharing.here(core), self.sharing.elsewhere(core));
        let around = Surroundings {
            dirty: &before,
            needs: &self.needs.0,
            arrived: &arrived,
            is_shared: self.sharing.is_shared(),
            sharing: &self.sharing,
            here: &here,
            elsewhere: &elsewhere,
            is_recording: core.transport.recording || self.recording.is_being_written(),
        };
        let news = self.sounds.tick(core, &around);
        self.recording.write_down(core, &mut self.sounds);
        self.follow_held_preview();
        self.turn_waiting_parameters();
        self.unseen = self.core.editor.take_dirty();
        // A freeze can take effect while sounds ticks.
        self.refresh_tried(!self.unseen.is_empty());
        let core = &mut self.core;
        add(&mut dirty, &self.unseen);

        let is_shared = self.sharing.is_shared();
        self.recording.look_at_copies(core, is_shared);
        let mut changes = match self.recording.held_back(core) {
            Some(edit) => core.editor.take_outgoing_before(edit),
            None => core.editor.take_outgoing(),
        };
        let mut tempo = core.editor.outgoing_tempo();
        if let Some(through) = tempo
            && self.sharing.begins_with_listeners(core, room_starts)
        {
            changes.extend(self.recording.release_through(core, through));
            tempo = None;
        }
        self.sharing.look_at_time(core, tempo, dirty.time);
        let missing = self.sounds.missing();
        self.sharing.show_recording(self.recording.main_tracks());
        self.sharing.send(core, changes, &missing);

        if !dirty.tracks.is_empty() {
            self.reconcile_tracks();
        }
        let core = &mut self.core;
        let changed = core.tidy_up(&dirty);
        if self.recording.tidy_monitors(core) || changed {
            self.recording.track_changed(core);
        } else if !(dirty.tracks.is_empty() && news.tracks.is_empty()) {
            self.recording.update_keyboard(core);
        }
        add(&mut self.unplanned.0, &dirty);
        self.unplanned.1.files.extend(&news.files);
        self.unplanned.1.tracks.extend(news.tracks);
        let (edits, pending) = &self.unplanned;
        let changed = !edits.is_empty() || !pending.files.is_empty() || !pending.tracks.is_empty();
        self.check_audition(changed || !self.core.changed.files.is_empty());
        self.update_plan();

        // The plugins that come back close here, on the main thread.
        drop(self.core.engine.poll());

        let mut changed = std::mem::take(&mut self.core.changed);
        changed.held_keys = self.recording.held_changed();
        changed.devices |= self.core.engine.problem() != problem.as_deref();
        changed.files.extend(news.files);
        changed.files.extend(arrived);
        add(&mut changed.project, &dirty);
        changed
    }

    /// The next block can play the capture before tick collects its edits.
    pub(crate) fn plan_capture(&mut self, regions: &[ClipId]) {
        let project = self.core.editor.project();
        self.unplanned.1.tracks.extend(
            regions
                .iter()
                .filter_map(|&id| project.clip(id).map(|clip| clip.track)),
        );
        self.update_plan();
    }

    /// Tells the engine what to play, if that is different now.
    ///
    /// During a recording, nothing that others do may change what is heard.
    pub(crate) fn update_plan(&mut self) {
        let is_held = self.core.transport.recording;
        let overlay = self.recording.take_overlay();
        let (dirty, news) = &mut self.unplanned;
        self.recording
            .preview_takes(&mut self.core.editor, !dirty.is_empty(), &mut news.tracks);
        let has_news = !(dirty.is_empty() && news.files.is_empty() && news.tracks.is_empty());
        if !self.core.mix.is_new && overlay.is_none() && (is_held || !has_news) {
            return;
        }
        if let Some(overlay) = overlay {
            // A take can already have landed before tick collects its edits.
            if !is_held && let Some(before) = &self.overlay {
                news.tracks.extend(
                    before
                        .iter()
                        .filter_map(|(&id, pass)| pass.silences.map(|_| id)),
                );
            }
            self.overlay = (!overlay.is_empty()).then_some(overlay);
        }
        if !is_held {
            self.planner.forget(dirty, &news.files, &news.tracks);
            self.unplanned = Default::default();
        }
        let plan = {
            let project = self.recording.project_for_playback(&self.core.editor);
            let project = self.playback_project(std::borrow::Cow::Borrowed(project), !is_held);
            self.planner.plan(
                &project,
                &self.sounds,
                &self.core.mix,
                self.overlay.as_ref(),
                is_held,
            )
        };
        self.core.engine.set_plan(plan);
        self.update_needs();
        self.core.mix.is_new = false;
    }

    pub(crate) fn update_needs(&mut self) {
        let playhead = self.core.engine.playhead() as Ticks;
        self.needs = (self.planner.needs(playhead), playhead);
    }

    pub(crate) fn tried_changed(&mut self, slot: SlotId, track: TrackId) {
        self.sounds.look_at_slots();
        self.core.mix.is_new = true;
        self.core.changed.slots.insert(slot);
        let tracks = &mut self.unplanned.1.tracks;
        if !tracks.contains(&track) {
            tracks.push(track);
        }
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
        // Undo can bring the slot back, but its unfinished drawing is gone.
        if mix
            .drawn
            .as_ref()
            .is_some_and(|drawn| project.slot(drawn.slot).is_none())
        {
            mix.drawn = None;
        }
        let is_there = |track: &TrackId| project.track(*track).is_some();
        let soloed: BTreeSet<_> = mix.soloed.iter().copied().filter(is_there).collect();
        let is_audio = |track: &TrackId| {
            let found = project.track(*track);
            found.is_some_and(|track| track.kind == TrackKind::Audio)
        };
        let armed: BTreeSet<_> = mix.armed.iter().copied().filter(is_audio).collect();
        // Somebody else can take the instrument over. Then it cannot be played here.
        let before = mix.armed_instruments.len();
        mix.armed_instruments.retain(|id| {
            let slot = project.instrument(*id);
            let is_mine = slot.is_none_or(|slot| self.editor.slot_locked_by(slot.id).is_none());
            let track = project.track(*id);
            track.is_some_and(|track| track.kind == TrackKind::Instrument) && is_mine
        });
        let selected = mix.selected.filter(is_there);
        mix.modes.retain(|track, _| is_there(track));
        let is_same = before == mix.armed_instruments.len()
            && (&soloed, &armed, selected) == (&mix.soloed, &mix.armed, mix.selected);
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
        let _ = self.shut_down(false);
    }
}

fn check_media_tree(folder: &Path) -> Result<(), SessionError> {
    let error = |why| SessionError::Io("Moss could not check the media folder", why);
    check_media_folder(folder)?;
    for entry in std::fs::read_dir(folder).map_err(error)? {
        let entry = entry.map_err(error)?;
        let kind = entry.file_type().map_err(error)?;
        if kind.is_symlink() {
            return Err(SessionError::say(
                "Remove symbolic links from the media folder before copying this project.",
            ));
        }
        if kind.is_dir() {
            check_media_tree(&entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    /// Simulates another program replacing the destination after the project log is written.
    pub(crate) static REPLACE_DIR_BEFORE_OPEN_STORE: std::cell::Cell<Option<PathBuf>> =
        const { std::cell::Cell::new(None) };
}

fn open_store(folder: &Path) -> Result<Store, SessionError> {
    #[cfg(test)]
    if let Some(expected) = REPLACE_DIR_BEFORE_OPEN_STORE.take() {
        assert_eq!(folder, expected.as_path());
        std::fs::rename(folder, folder.with_file_name("moved-files")).unwrap();
        std::fs::write(folder, b"not a folder").unwrap();
    }
    check_media_folder(folder)?;
    Ok(Store::open(folder)?)
}

/// The editor knows only the files of a folder of its own. One that cannot be copied is no
/// reason to leave out the others.
fn copy_missing(from: &Path, store: &Store, written: &mut Vec<FileHash>) -> Result<(), MediaError> {
    let from = Store::open(from)?;
    let mut result = Ok(());
    for file in from.list()? {
        let restored = from
            .path(&file)
            .ok_or_else(|| MediaError::Io(io::ErrorKind::NotFound.into()))
            .and_then(|path| store.restore_file(&file, &path));
        match restored {
            // What needs it can have looked for it already.
            Ok(true) => written.push(file_hash(file)),
            Ok(false) => {}
            Err(error) => result = Err(error),
        }
    }
    result
}

pub(crate) fn check_media_folder(folder: &Path) -> Result<(), SessionError> {
    match folder.symlink_metadata() {
        Ok(entry) if entry.is_symlink() => Err(SessionError::say(
            "The media folder is a symbolic link. Replace it with a real files folder and reopen the project.",
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(SessionError::Io(
            "Moss could not check the media folder",
            error,
        )),
    }
}

fn temporary_folder() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    free_folder(&std::env::temp_dir(), &NEXT)
}

/// An earlier Moss with the same process number may have crashed. Its files belong to another
/// project.
fn free_folder(parent: &Path, next: &AtomicU64) -> PathBuf {
    loop {
        let number = next.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!("moss-untitled-{}-{number}", std::process::id()));
        if !path.exists() {
            return path;
        }
    }
}

fn add(to: &mut Dirty, more: &Dirty) {
    to.tracks.extend(&more.tracks);
    to.time |= more.time;
    to.other |= more.other;
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod group_tests {
    use super::*;
    use crate::{AutomationMode, support::Rig};
    use moss_project_model::{
        Automated::*, FileHash, InputChannels, MIN_VOLUME_DB, NewRecording, ObjectId,
        TICKS_PER_QUARTER,
    };

    fn kit() -> (Rig, ObjectId, TrackId, TrackId) {
        let mut rig = Rig::new("Anna");
        let [a, b] = ["Snare", "Room"].map(|name| {
            rig.edit(|e| e.add_track(TrackKind::Audio, name, None))
                .unwrap()
        });
        let g = rig.edit(|e| e.add_group("Kit", 1, &[a, b])).unwrap();
        (rig, g, a, b)
    }

    #[test]
    fn track_selection_survives_reorder_hide_and_deletion() {
        let (mut s, _, a, b) = kit();
        let bus = s
            .edit(|e| e.add_track(TrackKind::Bus, "Room", None))
            .unwrap();
        s.edit(|e| e.show_in_tracks(&[bus], true)).unwrap();
        s.select_tracks(Some(bus), &[a, b, bus]);
        s.edit(|e| e.move_tracks(&[bus], Some(b))).unwrap();
        s.tick();
        assert_eq!(s.selected_tracks(), [a, bus, b]);
        s.edit(|e| e.show_in_tracks(&[bus], false)).unwrap();
        s.tick();
        assert_eq!(s.selected_tracks(), [a, b]);
        assert_eq!(s.selected_track(), Some(a));
        s.edit(|e| e.delete_tracks(&[a])).unwrap();
        s.tick();
        assert_eq!(s.selected_track(), Some(b));
        assert_eq!(s.selected_tracks(), [b]);
        s.select_strips(&[bus, b]);
        s.edit(|e| e.rename_track(b, "Room mic")).unwrap();
        s.tick();
        assert!(
            s.strip_selected(bus),
            "the mixer can still select hidden buses"
        );
        s.select_track(Some(bus));
        assert_eq!(s.selected_tracks(), [bus]);
    }

    #[test]
    fn track_batches_skip_unavailable_strips_and_undo_once() {
        let (mut s, _, a, b) = kit();
        let output = TrackId::OUTPUT;
        s.select_tracks(Some(b), &[a, b]);
        s.set_groups_active(false);
        let n = s.history().len();
        s.rename_tracks(&[a, b, output], "Drums").unwrap();
        assert_eq!(s.history().len(), n + 1);
        for id in [a, b] {
            assert_eq!(s.project().track(id).unwrap().name, "Drums");
        }
        s.undo(UndoScope::Edits).unwrap();
        assert_eq!(s.project().track(a).unwrap().name, "Snare");
        assert_eq!(s.project().track(b).unwrap().name, "Room");
        let copies = s.duplicate_tracks(&[a, b, output]).unwrap();
        assert_eq!(copies.len(), 2);
        let rows = s.project().tracks_in_order();
        assert_eq!(
            rows.iter().map(|t| t.id).collect::<Vec<_>>(),
            [a, b, copies[0], copies[1]]
        );
        assert_eq!(rows[2].name, "Snare");
        assert_eq!(rows[3].name, "Room");
        s.undo(UndoScope::Edits).unwrap();
        assert_eq!(s.project().track_count(), 2);
        assert!(s.duplicate_tracks(&[output]).is_err());
        let bus = s.add_sends(&[a, output], None).unwrap();
        s.add_sends(&[a, b, bus, output], Some(bus)).unwrap();
        assert_eq!([a, b, bus].map(|t| s.project().sends(t).len()), [2, 1, 0]);
        s.undo(UndoScope::Edits).unwrap();
        assert_eq!([a, b].map(|t| s.project().sends(t).len()), [1, 0]);
        s.set_track_outputs(&[a, b, bus, output], Some(bus))
            .unwrap();
        for id in [a, b] {
            assert_eq!(s.project().track(id).unwrap().output, Some(bus));
        }
        s.undo(UndoScope::Edits).unwrap();
        for id in [a, b] {
            assert_eq!(s.project().track(id).unwrap().output, Some(output));
        }
        let fx = s
            .insert_builtin_effects(&[bus, a, b], crate::Effect::Reverb, None)
            .unwrap();
        assert_eq!(fx.len(), 3);
        let wet = crate::Effect::Reverb
            .parameters()
            .iter()
            .find(|k| k.name == "Wet")
            .unwrap()
            .id;
        for id in fx {
            assert_eq!(s.value_of(Knob(id, wet)), Some(1.));
        }
        s.undo(UndoScope::Everything).unwrap();
        for id in [a, b, bus] {
            assert!(s.project().slots(id).is_empty());
        }
        assert!(
            s.insert_effects(&[a, b], Device::MidiFx(crate::MidiEffect::ALL[0]), None)
                .is_err()
        );
    }

    #[test]
    fn selected_sum_layers_owned_instruments_and_folding_is_local() {
        let (mut s, _, _, _) = kit();
        let [a, b, c] = ["Pad", "Piano", "Solo"].map(|name| {
            s.edit(|e| e.add_track(TrackKind::Instrument, name, None))
                .unwrap()
        });
        let f = s
            .create_track_stack(&[a, b], moss_project_model::StackKind::Folder, "", None)
            .unwrap();
        let bus = s
            .create_track_stack(&[f], moss_project_model::StackKind::Summing, "", None)
            .unwrap();
        s.solo_tracks(&[f], true);
        assert!(!s.track_state(a).silenced_by_solo);
        assert!(!s.track_state(bus).silenced_by_solo);
        assert!(!s.track_state(f).silenced_by_solo);
        assert!(s.track_state(c).silenced_by_solo);
        s.solo_nothing();
        s.select_track(Some(bus));
        let mut pair = [a, b];
        pair.sort();
        assert_eq!(s.live_tracks(), pair);
        s.arm_track(c, true);
        assert_eq!(s.live_tracks(), [c]);
        s.arm_for_recording(&[bus], bus, true, true).unwrap();
        assert_eq!(s.live_tracks(), pair);
        assert!(s.track_state(bus).armed);
        s.select_track(Some(a));
        let before = s.history().len();
        s.follow_stacks(false);
        s.toggle_stack(bus, false, false);
        assert_eq!(s.selected_track(), Some(bus));
        assert_eq!(s.visible_parent(a, false), bus);
        assert_eq!(s.visible_parent(a, true), a);
        s.follow_stacks(true);
        assert_eq!(s.visible_parent(a, true), bus);
        assert_eq!(s.history().len(), before);
    }

    #[test]
    fn selected_instruments_are_armed_together_and_a_name_they_have_is_no_step() {
        let (mut s, _, a, _) = kit();
        let mut instrument = |name| {
            s.edit(|e| e.add_track(TrackKind::Instrument, name, None))
                .unwrap()
        };
        let [keys, pad, bass] = ["Keys", "Pad", "Bass"].map(&mut instrument);
        s.select_tracks(Some(pad), &[a, keys, pad]);
        s.set_groups_active(false);
        s.arm_for_recording(&[a, keys, pad], pad, true, false)
            .unwrap();
        assert!([a, keys, pad].iter().all(|&t| s.track_state(t).armed));
        assert!(!s.track_state(bass).armed);
        let mut both = [keys, pad];
        both.sort();
        assert_eq!(s.live_tracks(), both);
        assert_eq!(s.selected_tracks(), [a, keys, pad], "still selected");

        s.arm_for_recording(&[bass], bass, true, true).unwrap();
        assert_eq!(s.live_tracks(), [bass]);
        assert!(!s.track_state(a).armed);
        assert_eq!(s.selected_tracks(), [a, keys, pad]);

        let n = s.history().len();
        s.rename_tracks(&[keys], "Keys").unwrap();
        assert_eq!(s.history().len(), n);
        s.rename_tracks(&[keys, pad], "Keys").unwrap();
        assert_eq!(s.history().len(), n + 1);
        assert_eq!(s.project().track(pad).unwrap().name, "Keys");
    }

    #[test]
    fn the_lead_and_then_the_first_strip_win_each_input() {
        let (mut s, _, a, b) = kit();
        let _input = s.use_offline_input(2);
        let c = s
            .edit(|e| e.add_track(TrackKind::Audio, "Other", None))
            .unwrap();
        let mono = InputChannels {
            first: 0,
            stereo: false,
        };
        s.set_track_inputs(&[a, b], mono).unwrap();
        s.set_track_inputs(&[c], InputChannels { first: 1, ..mono })
            .unwrap();
        s.set_groups_active(false);
        for (first, last) in [(b, c), (c, b)] {
            s.arm_for_recording(&[a, first, last], a, true, false)
                .unwrap();
            assert!(s.track_state(a).armed && s.track_state(first).armed);
            assert!(!s.track_state(last).armed);
        }
    }

    #[test]
    fn consecutive_inputs_are_checked_before_any_change() {
        let (mut s, _, a, b) = kit();
        let _input = s.use_offline_input(5);
        let instrument = s
            .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
            .unwrap();
        let tracks = [b, instrument, a];
        let pair = InputChannels {
            first: 0,
            stereo: true,
        };
        s.set_track_inputs(&tracks, pair).unwrap();
        assert_eq!(s.track_input(b).first, 2);
        s.select_strips(&tracks);
        s.set_groups_active(false);
        s.arm_track(b, true);
        s.monitor_tracks(&tracks, true).unwrap();
        for id in [a, b] {
            assert!(s.track_state(id).armed);
            assert!(s.track_state(id).monitoring);
        }
        assert!(!s.track_state(instrument).monitoring);
        assert!(
            s.set_track_inputs(&tracks, InputChannels { first: 2, ..pair })
                .is_err()
        );
        assert_eq!(s.track_input(a), pair);
        assert_eq!(s.track_input(b), InputChannels { first: 2, ..pair });
        s.set_track_inputs(
            &tracks,
            InputChannels {
                first: 2,
                stereo: false,
            },
        )
        .unwrap();
        assert_eq!(s.track_input(a).first, 2);
        assert_eq!(s.track_input(b).first, 3);
        assert!(s.track_state(a).armed && s.track_state(b).armed);
        assert!(s.set_track_inputs(&[instrument], pair).is_err());
        assert!(s.monitor_tracks(&[instrument], true).is_err());
    }

    #[test]
    fn group_travel_is_from_the_press_even_at_the_limits() {
        let (mut s, g, a, b) = kit();
        s.edit(|e| e.set_volume(a, -10.)).unwrap();
        let n = s.history().len();
        s.hold(Volume(a), 5.);
        assert_eq!(s.value_of(Volume(b)), Some(6.));
        s.hold(Volume(a), f64::NEG_INFINITY);
        assert_eq!(s.value_of(Volume(b)), Some(MIN_VOLUME_DB));
        s.hold(Volume(a), -13.);
        assert_eq!(s.value_of(Volume(b)), Some(-3.));
        s.release(Volume(a)).unwrap();
        assert_eq!(s.history().len(), n + 1);
        s.undo(UndoScope::Everything).unwrap();
        assert_eq!(s.value_of(Volume(b)), Some(0.));
        assert_eq!(s.move_faders(Volume(a), -14., false, true).unwrap(), [a]);
        assert_eq!(s.value_of(Volume(b)), Some(0.));
        s.edit(|e| e.set_group_setting(g, Field::GROUP_PAN, true))
            .unwrap();
        s.edit(|e| e.set_pan(b, 0.5)).unwrap();
        s.hold(Pan(a), 0.9);
        assert_eq!(s.value_of(Pan(b)), Some(1.0));
        s.hold(Pan(a), -0.25);
        s.release(Pan(a)).unwrap();
        s.undo(UndoScope::Edits).unwrap();
        assert_eq!(s.value_of(Pan(b)), Some(0.25));
        assert_eq!(s.value_of(Pan(a)), Some(-0.25));
        s.set_groups_active(false);
        s.set_value(Mute(a), 1.).unwrap();
        assert_eq!(s.value_of(Mute(b)), Some(0.));
        s.select_strips(&[a, b]);
        s.set_value(Pan(a), 0.).unwrap();
        assert_eq!(s.value_of(Pan(b)), Some(0.5));
        s.set_groups_active(true);
        s.edit(|e| e.set_group_setting(g, Field::GROUP_PAN, false))
            .unwrap();
        s.set_value(Pan(a), 0.25).unwrap();
        assert_eq!(s.value_of(Pan(b)), Some(0.75));
        assert!(s.move_faders(Pan(a), f64::NAN, true, true).is_err());
    }

    #[test]
    fn silence_is_no_level_that_a_group_could_travel_from() {
        let (mut s, g, a, b) = kit();
        let bus = s
            .edit(|e| e.add_track(TrackKind::Bus, "Room", None))
            .unwrap();
        let [x, y] = [a, b].map(|track| s.edit(|e| e.add_send(track, bus)).unwrap());
        s.edit(|e| e.set_group_setting(g, Field::GROUP_SENDS[0], true))
            .unwrap();
        for (lead, other) in [(Volume(a), Volume(b)), (Level(x), Level(y))] {
            let mut put = |of, value| {
                s.set_groups_active(false);
                s.set_value(of, value).unwrap();
                s.set_groups_active(true);
            };
            put(lead, MIN_VOLUME_DB);
            put(other, -10.);
            s.hold(lead, -70.);
            s.hold(lead, 3.);
            s.release(lead).unwrap();
            assert_eq!(s.value_of(other), Some(-10.));
            let mut put = |of, value| {
                s.set_groups_active(false);
                s.set_value(of, value).unwrap();
                s.set_groups_active(true);
            };
            put(lead, MIN_VOLUME_DB);
            s.set_value(lead, 0.).unwrap();
            assert_eq!(s.value_of(other), Some(-10.));
            // The other way round: a silent one stays silent.
            s.set_groups_active(false);
            s.set_value(lead, -40.).unwrap();
            s.set_value(other, MIN_VOLUME_DB).unwrap();
            s.set_groups_active(true);
            s.set_value(lead, 6.).unwrap();
            assert_eq!(s.value_of(other), Some(MIN_VOLUME_DB));
            // All together come out of silence together.
            s.set_value(lead, MIN_VOLUME_DB).unwrap();
            s.set_value(lead, -12.).unwrap();
            assert_eq!(s.value_of(other), Some(-12.));
        }
    }

    #[test]
    fn group_sends_follow_the_slot_and_a_drag_keeps_its_members() {
        let (mut s, g, a, b) = kit();
        let c = s
            .edit(|e| e.add_track(TrackKind::Audio, "Kick", None))
            .unwrap();
        let bus = s
            .edit(|e| e.add_track(TrackKind::Bus, "Room", None))
            .unwrap();
        let [x, y, z] = [a, b, b].map(|track| s.edit(|e| e.add_send(track, bus)).unwrap());
        for (send, level) in [(x, -12.), (y, -9.), (z, -5.)] {
            s.edit(|e| e.set_send_level(send, level)).unwrap();
        }
        s.edit(|e| e.set_group_setting(g, Field::GROUP_SENDS[0], true))
            .unwrap();
        s.set_value(Level(x), -6.).unwrap();
        assert_eq!(s.value_of(Level(y)), Some(-3.));
        assert_eq!(s.value_of(Level(z)), Some(-5.));
        s.undo(UndoScope::Edits).unwrap();
        assert_eq!(s.value_of(Level(y)), Some(-9.));
        s.hold(Volume(a), -2.);
        s.edit(|e| e.set_group_membership(g, &[c], true)).unwrap();
        s.edit(|e| e.delete_group(g)).unwrap();
        s.tick();
        assert_eq!(s.move_faders(Volume(a), -8., true, true).unwrap(), [a, b]);
        assert_eq!(s.value_of(Volume(b)), Some(-8.));
        assert_eq!(s.value_of(Volume(c)), Some(0.));
        s.set_value(Volume(a), 0.).unwrap();
        assert_eq!(s.value_of(Volume(b)), Some(-8.));
    }

    #[test]
    fn a_send_skips_a_selected_strip_that_cannot_reach_the_bus() {
        let mut s = Rig::new("Anna");
        let a = s
            .edit(|e| e.add_track(TrackKind::Audio, "Snare", None))
            .unwrap();
        let bus = s
            .edit(|e| e.add_track(TrackKind::Bus, "Bus 1", None))
            .unwrap();
        let b = s
            .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
            .unwrap();
        let tracks = [a, b, bus];
        s.select_tracks(Some(a), &tracks);
        let n = s.history().len();

        let error = s.edit(|e| e.add_send(bus, bus)).unwrap_err();
        assert!(error.to_string().contains("round in a circle"));
        assert!(tracks.iter().all(|&t| s.project().sends(t).is_empty()));
        assert_eq!(s.history().len(), n);

        s.edit(|e| e.add_send(a, bus)).unwrap();
        assert_eq!(tracks.map(|t| s.project().sends(t).len()), [1, 1, 0]);
        for t in [a, b] {
            assert_eq!(s.project().sends(t)[0].to, bus);
        }
        assert_eq!(s.history().len(), n + 1);
        s.undo(UndoScope::Edits).unwrap();
        assert!(tracks.iter().all(|&t| s.project().sends(t).is_empty()));
        s.select_tracks(Some(bus), &[bus]);
        s.redo(UndoScope::Edits).unwrap();
        assert_eq!(tracks.map(|t| s.project().sends(t).len()), [1, 1, 0]);
    }

    #[test]
    fn changing_a_send_target_skips_selected_strips_that_would_feed_back() {
        let mut s = Rig::new("Anna");
        let [reverb, bus, downstream] = ["Reverb", "Bus 1", "Delay"]
            .map(|name| s.edit(|e| e.add_track(TrackKind::Bus, name, None)).unwrap());
        let [a, b] = ["Snare", "Room"].map(|name| {
            s.edit(|e| e.add_track(TrackKind::Audio, name, None))
                .unwrap()
        });
        s.edit(|e| e.set_output(&[bus], downstream)).unwrap();
        let tracks = [a, b, bus, downstream];
        let sends = tracks.map(|t| s.edit(|e| e.add_send(t, reverb)).unwrap());
        let [lead, _, _, blocked] = sends;
        let destinations = |s: &Rig| sends.map(|id| s.project().send(id).unwrap().to);
        s.select_tracks(Some(a), &tracks);
        let n = s.history().len();

        let error = s.edit(|e| e.set_send_target(blocked, bus)).unwrap_err();
        assert!(error.to_string().contains("round in a circle"));
        assert_eq!(destinations(&s), [reverb; 4]);
        assert_eq!(s.history().len(), n);

        s.edit(|e| e.set_send_target(lead, bus)).unwrap();
        assert_eq!(destinations(&s), [bus, bus, reverb, reverb]);
        assert_eq!(s.history().len(), n + 1);
        s.undo(UndoScope::Edits).unwrap();
        assert_eq!(destinations(&s), [reverb; 4]);
        s.select_tracks(Some(bus), &[bus]);
        s.redo(UndoScope::Edits).unwrap();
        assert_eq!(destinations(&s), [bus, bus, reverb, reverb]);
    }

    #[test]
    fn selected_strips_share_send_destinations_with_groups_off() {
        let (mut s, g, a, b) = kit();
        let c = s
            .edit(|e| e.add_track(TrackKind::Audio, "Kick", None))
            .unwrap();
        let [reverb, delay] = ["Reverb", "Delay"]
            .map(|name| s.edit(|e| e.add_track(TrackKind::Bus, name, None)).unwrap());
        let grouped = s.edit(|e| e.add_send(b, delay)).unwrap();
        s.edit(|e| e.set_group_setting(g, Field::GROUP_SENDS[0], true))
            .unwrap();
        s.set_groups_active(false);
        let tracks = [a, c, delay];
        s.select_tracks(Some(a), &tracks);

        let lead = s.edit(|e| e.add_send(a, delay)).unwrap();
        assert_eq!(tracks.map(|t| s.project().sends(t).len()), [1, 1, 0]);
        assert_eq!(s.project().sends(c)[0].to, delay);

        s.edit(|e| e.set_send_target(lead, reverb)).unwrap();
        assert_eq!(s.project().sends(c)[0].to, reverb);
        assert_eq!(s.project().send(grouped).unwrap().to, delay);
    }

    #[test]
    fn choosing_the_current_send_destination_adds_no_history_step() {
        let (mut s, g, a, b) = kit();
        let bus = s
            .edit(|e| e.add_track(TrackKind::Bus, "Room", None))
            .unwrap();
        let [lead, _] = [a, b].map(|t| s.edit(|e| e.add_send(t, bus)).unwrap());
        s.edit(|e| e.set_group_setting(g, Field::GROUP_SENDS[0], true))
            .unwrap();
        let n = s.history().len();

        s.edit(|e| e.set_send_target(lead, bus)).unwrap();
        assert_eq!(s.history().len(), n);
    }

    #[test]
    fn group_send_menu_follows_one_slot_and_skips_feedback() {
        let (mut s, g, a, b) = kit();
        let bus = s
            .edit(|e| e.add_track(TrackKind::Bus, "Bus", None))
            .unwrap();
        s.edit(|e| e.set_group_setting(g, Field::GROUP_SENDS[0], true))
            .unwrap();
        s.edit(|e| e.set_group_membership(g, &[bus], true)).unwrap();
        let x = s.edit(|e| e.add_send(a, bus)).unwrap();
        assert!(s.project().sends(bus).is_empty());
        let y = s.project().sends(b)[0].id;
        s.edit(|e| e.set_send_tap(x, moss_project_model::Tap::PreFader))
            .unwrap();
        assert_eq!(
            s.project().send(y).unwrap().tap,
            moss_project_model::Tap::PreFader
        );
        s.edit(|e| e.bypass_send(y, true)).unwrap();
        assert!(s.project().send(x).unwrap().bypassed);
        s.set_groups_active(false);
        s.edit(|e| e.bypass_send(x, false)).unwrap();
        assert!(s.project().send(y).unwrap().bypassed);
        s.set_groups_active(true);
        s.edit(|e| e.remove_send(x)).unwrap();
        assert!(s.project().sends(b).is_empty());
        s.undo(UndoScope::Edits).unwrap();
        assert!(s.project().send(x).is_some() && s.project().send(y).is_some());
    }

    #[test]
    fn group_touch_writes_separate_curves_in_one_undo() {
        let (mut s, g, a, b) = kit();
        s.edit(|e| e.set_group_setting(g, Field::GROUP_AUTOMATION_MODE, true))
            .unwrap();
        s.set_automation_mode(&[a], AutomationMode::Touch);
        assert_eq!(s.automation_mode(b), AutomationMode::Touch);
        s.edit(|e| e.set_volume(b, -2.)).unwrap();
        let before = s.history().len();
        s.play();
        s.play_for(Duration::from_millis(100));
        s.hold(Volume(a), -5.);
        s.play_for(Duration::from_millis(100));
        s.hold(Volume(a), -8.);
        s.play_for(Duration::from_millis(100));
        s.release(Volume(a)).unwrap();
        s.stop();
        assert_eq!(s.history().len(), before + 1);
        for (t, db) in [(a, -8.), (b, -10.)] {
            assert!(s.project().points(Volume(t)).iter().any(|p| p.value == db));
        }
        s.undo(UndoScope::Edits).unwrap();
        assert!(
            [a, b]
                .iter()
                .all(|&t| s.project().curve(Volume(t)).is_none())
        );
        s.set_automation_mode(&[a], AutomationMode::Read);
        s.edit(|e| e.add_points(Volume(a), &[(0, -5.)])).unwrap();
        s.hold(Volume(a), -9.);
        assert_eq!(s.value_of(Volume(b)), Some(-6.));
        s.release(Volume(a)).unwrap();
        assert_eq!(s.value_of(Volume(a)), Some(-5.));
        assert_eq!(s.value_of(Volume(b)), Some(-6.));
        assert!(s.project().curve(Volume(b)).is_none());
    }

    #[test]
    fn group_latch_can_be_cancelled_after_the_group_is_gone() {
        let (mut s, g, a, b) = kit();
        s.set_automation_mode(&[a, b], AutomationMode::Latch);
        s.play();
        s.tick();
        s.hold(Volume(a), -5.);
        s.release(Volume(a)).unwrap();
        s.play_for(Duration::from_millis(100));
        s.edit(|e| e.delete_group(g)).unwrap();
        assert!(s.is_writing(Volume(b)));
        s.cancel_hold(Volume(a));
        for t in [a, b] {
            assert!(!s.is_writing(Volume(t)));
            assert!(!s.held_tracks().contains(&t));
            assert!(s.project().points(Volume(t)).iter().any(|p| p.value == -5.));
        }
    }

    #[test]
    fn group_local_controls_do_not_share_inputs_or_survive_reopening() {
        let (mut s, g, a, b) = kit();
        for switch in [
            Field::GROUP_SOLO,
            Field::GROUP_RECORD_ENABLE,
            Field::GROUP_COLOUR,
        ] {
            s.edit(|e| e.set_group_setting(g, switch, true)).unwrap();
        }
        s.arm_track(a, true);
        assert!(s.track_state(a).armed && !s.track_state(b).armed);
        s.set_track_input(
            b,
            InputChannels {
                first: 1,
                stereo: false,
            },
        )
        .unwrap();
        s.arm_track(a, true);
        assert!(s.track_state(a).armed && s.track_state(b).armed);
        s.solo_tracks(&[a], true);
        assert!(s.track_state(b).soloed);
        s.edit(|e| e.set_group_colour(g, 0x123123)).unwrap();
        assert_eq!(s.project().track(b).unwrap().colour, Some(0x123123));
        s.set_track_colour(a, Some(0x123456)).unwrap();
        s.set_groups_active(false);
        s.open();
        assert!(s.groups_active());
        assert_eq!(s.project().group_members(g).count(), 2);
        assert!(s.project().group(g).unwrap().links(Field::GROUP_SOLO));
        assert!(!s.track_state(b).soloed && !s.track_state(a).armed);
        assert_eq!(s.project().track(b).unwrap().colour, Some(0x123456));
    }

    #[test]
    fn group_quantize_preserves_the_delay_between_microphones() {
        let (mut s, g, a, b) = kit();
        let mic = |e: &mut Editor, track, file| {
            e.add_recording(
                track,
                NewRecording {
                    file: FileHash([file; 32]),
                    frames: 48000,
                    beat_zero: 0,
                    bpm: None,
                    follow_tempo: false,
                },
                0,
                0,
                "",
            )
        };
        let (x, y) = s
            .edit(|e| e.group("Record", |e| Ok((mic(e, a, 1)?, mic(e, b, 2)?))))
            .unwrap();
        let later = s.edit(|e| mic(e, b, 3)).unwrap();
        assert!(s.grouped_regions(x).contains(&y));
        s.edit(|e| e.set_group_setting(g, Field::GROUP_QUANTIZE_LOCKED, true))
            .unwrap();
        // Whatever lies at the same place on a locked track goes along.
        assert_eq!(s.editor().quantize_partners(x).unwrap(), [y, later]);
        let grid = TICKS_PER_QUARTER / 4;
        s.edit(|e| {
            e.group("Quantize", |e| {
                e.quantize_audio(x, &[5780, 12150], grid, 1.)?;
                e.quantize_audio(y, &[5789, 12159], grid, 1.)
            })
        })
        .unwrap();
        let map = |id| s.project().flex(s.project().clip(id).unwrap().source);
        let reference = map(x);
        assert_eq!(reference, map(y));
        assert_eq!(reference, map(later));
        assert_eq!(reference.heard_at(5780.), 6000.);
        // Run the same warp used by the worker, with an actual nine-frame
        // offset. Independently snapping the two impulses would erase it.
        let render = |id, delay: usize| {
            let points: Vec<_> = map(id)
                .points()
                .iter()
                .map(|p| moss_time_stretch::Point {
                    frame: p.frame,
                    heard_at: p.heard_at,
                })
                .collect();
            let mut samples = vec![0.; 96000];
            samples[(5780 + delay) * 2] = 1.;
            let audio = moss_time_stretch::warp(
                &samples,
                &points,
                1.,
                moss_time_stretch::Method::Slicing,
                |_| true,
            )
            .unwrap();
            audio
                .as_chunks::<2>()
                .0
                .iter()
                .position(|pair| pair[0] > 0.9)
                .unwrap()
        };
        assert_eq!(render(y, 9) - render(x, 0), 9);
        s.undo(UndoScope::Edits).unwrap();
        s.set_groups_active(false);
        assert_eq!(s.grouped_regions(x), [x]);
        s.edit(|e| e.quantize_audio(x, &[5780], grid, 1.)).unwrap();
        assert!(
            s.project()
                .flex(s.project().clip(y).unwrap().source)
                .is_empty()
        );
    }
}
