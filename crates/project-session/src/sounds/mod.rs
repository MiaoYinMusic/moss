//! Part A: where sound comes from. Files in memory, the plugins in the slots,
//! renders for the others, the bounce and the import.
//!
//! The project says what there should be, and every tick goes a step towards it.
//! Nothing waits: what takes time is a [`background_task`] or the answer of a plugin.
//!
//! * `controls.rs`: what the window calls.
//! * `plugins/mod.rs`: the interface to plugins, and the real ones.
//! * `plugins/slots.rs`: which plugins run here, and where in the engine. `plugins/live_instance.rs` is one
//!   of them, `plugins/processor_connection.rs` the way of its processor into the engine and out again,
//!   and `plugins/state_saver.rs` puts its settings into the project.
//! * `plugins/built_in_effects.rs`: Moss's own effects, which need no plugin.
//! * `freeze.rs` makes the files of frozen tracks, and `frozen_tracks.rs` plays them instead of
//!   their plug-ins.
//! * `audio_cache.rs`: audio files, from the disk into memory.
//! * `file_overviews.rs`: waveforms and facts for the files in view.
//! * `shared_renders.rs` makes files for collaborators. `export/mod.rs` queues mixes, stems
//!   and in-place audio for `export/bounce.rs`. Both use copies from `export/offline_plugins.rs`.
//! * `import.rs`: audio files, from anywhere into the project. `dropped_sample.rs` listens to those
//!   for a Sampler, and `sample_search.rs` finds loops and keys later.

mod availability;
mod controls;
mod dropped_sample;
pub use availability::UnavailableAudio;
pub(crate) use background_task::Task;
pub(crate) use export::bounce::remove_old_measurements;
mod audio_cache;
mod export;
mod file_overviews;
pub(crate) mod freeze;
mod frozen_tracks;
mod held_zones;
mod import;
mod plugins;
mod preview;
mod sample_search;
mod sampler;
mod shared_renders;
pub use sampler::{LoopWay, SampleTarget, SliceAt, SliceBy, recorded_tempos, slice_tempo};
mod background_task;
mod temporary_file;

use std::collections::{BTreeMap, BTreeSet, TryReserveError};
use std::rc::Rc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use moss_audio_engine::offline_frames;
use moss_media_files::Peaks;
use moss_plugin_host::Timing;
use moss_project_model::{
    Alternative, ChangeId, Dirty, FileHash, PersonId, Project, Slot, SlotId, TrackId,
};

pub use audio_cache::{Analysis, Pitches};
pub use controls::{
    BounceRange, FileState, NamedRange, NamedRanges, SlotState, SlotStatus, range_of_regions,
};
pub use export::join::Joined;
pub use export::levels::*;
pub use file_overviews::FileOverview;
pub use freeze::FreezeState;
use freeze::strips_of;
pub(crate) use plugins::parameter_recording::RecordedAutomation;
pub use plugins::{LoadedPlugin, PluginHost, Reply, SystemPlugins};
pub use preview::Listening;
pub(crate) use preview::Preview;

use crate::playback_plan::{Material, Need, Samples, Shape};
use crate::state::Core;
use crate::{Job, JobKind, SAMPLE_RATE, SessionError};
use audio_cache::Files;
use controls::Import;
use export::bounce::Bouncing;
pub use export::*;
use frozen_tracks::FrozenTracks;
use import::Imports;
pub use import::{FileImport, SampleUse};
pub use plugins::slots::BuildWait;
use plugins::slots::Slots;
pub(crate) use plugins::slots::still_looking_for;
pub use sample_search::SampleSearch;
use shared_renders::Renders;

fn render_memory_error(_: TryReserveError) -> SessionError {
    SessionError::say("There is not enough memory to render this range. Choose a shorter range.")
}

/// What a [`Sounds::tick`] has to know from elsewhere.
pub(crate) struct Surroundings<'a> {
    /// What edits have changed since the last tick.
    pub dirty: &'a Dirty,
    /// The files that the plan uses, those that are heard next first.
    pub needs: &'a [Need],
    /// Files just downloaded or recorded into the store.
    pub arrived: &'a [FileHash],
    /// Render for the others only if there are others.
    pub is_shared: bool,
    pub sharing: &'a crate::sharing::Sharing,
    /// Who is in this alternative now, without me.
    pub here: &'a BTreeSet<PersonId>,
    /// Who else is connected, and in which alternative.
    pub elsewhere: &'a BTreeMap<PersonId, ChangeId>,
    /// A recording runs, or is not in the project yet.
    pub is_recording: bool,
}

/// What the plan has to take into account now.
#[derive(Debug, Default)]
pub(crate) struct News {
    /// Files that are in memory now.
    pub files: Vec<FileHash>,
    /// Tracks with plugins that have begun or ceased to play, or that the user has
    /// taken in hand or let go, and those that a file has begun or ceased to replace.
    pub tracks: Vec<TrackId>,
}

#[derive(Default)]
pub(crate) struct Sounds {
    files: Files,
    overviews: file_overviews::Overviews,
    slots: Slots,
    frozen: FrozenTracks,
    last_touched: Option<(SlotId, u32)>,
    renders: Renders,
    bouncing: std::collections::VecDeque<Bouncing>,
    /// Only jobs ordered after the refusal can be retries.
    retry_after: Option<u64>,
    next_job: u64,
    measurements: export::levels::Measurements,
    joins: export::join::Joins,
    finished: Vec<(JobId, Result<BounceResult, String>)>,
    imports: Imports,
    /// Each [`FileImport`] and [`SampleSearch`] has a copy.
    pending_file_jobs: Rc<()>,
    /// What the window was told.
    shown: Vec<Job>,
}

/// How long a project that closes waits for the next answer of its plugins about their last
/// settings, and for an import. It does not count while the disk still writes an answer.
const LAST_WORDS: Duration = Duration::from_secs(2);
/// How long it waits for all answers together. The window stands still meanwhile.
const ALL_LAST_WORDS: Duration = Duration::from_secs(10);

/// How long to wait for plugins of which one may be slow, and another one may never answer.
struct Patience {
    /// The least that was missing until now, see [`Slots::unsaved`].
    least: [usize; 3],
    /// The last answer, or the last moment in which the disk was writing one.
    since: Instant,
    until: Instant,
}

impl Patience {
    fn new(left: [usize; 3], now: Instant) -> Self {
        Self {
            least: left,
            since: now,
            until: now + ALL_LAST_WORDS,
        }
    }

    /// Whether to wait on, with so much missing now.
    fn lasts(&mut self, left: [usize; 3], is_writing: bool, now: Instant) -> bool {
        // Some plugins change something all the time. That is no progress.
        if left < self.least {
            (self.least, self.since) = (left, now);
        }
        // No plug-in can hurry the disk.
        if is_writing {
            self.since = now;
        }
        now < self.until.min(self.since + LAST_WORDS)
    }
}

/// The wait for the last settings of the plug-ins, see
/// [`ask_for_settings`](crate::Session::ask_for_settings).
pub struct SettingsWait(Patience);

impl Sounds {
    pub(crate) fn look_at_slots(&mut self) {
        self.slots.look_again();
    }

    /// Once, when the project is there.
    pub fn open(&mut self, core: &mut Core) {
        // An old project can have settings missing even for a plug-in that
        // never rendered anything. Just looking at it must not make an edit.
        self.slots.unset_at_open = unset_slots(core.editor.project());
        self.files = Files::open(&core.store);
        self.frozen.open(core);
        self.slots.set_frozen(self.frozen.without_plugins());
        self.imports.open(core);
        export::bounce::report_interrupted(core);
    }

    /// Makes plugins and files fit the project, and collects what threads have
    /// done. The engine is told about processors here; `Session::tick` sends the
    /// plan afterwards.
    pub fn tick(&mut self, core: &mut Core, around: &Surroundings) -> News {
        core.tick_preview();
        let has_edits = !around.dirty.tracks.is_empty();

        let project = core.editor.project();
        for &track in &around.dirty.tracks {
            if project
                .track(track)
                .is_some_and(|t| t.flex == Some(moss_project_model::FlexMode::Pitch))
            {
                for clip in project.clips_on(track) {
                    for section in project.sections(clip) {
                        if let Some(rec) = project.recording(section.source) {
                            self.files.request_pitch(rec.file);
                        }
                    }
                }
            }
        }
        let mut files = Vec::new();
        for (file, sound) in self.imports.tick(core).unwrap_or_default() {
            self.files.insert(file, sound);
            files.push(file);
        }
        self.files
            .check_recording_memory(core, has_edits || !files.is_empty());
        let urgent = self.bouncing.front().map_or(&[][..], Bouncing::needs);
        let needs = urgent.iter().chain(around.needs);
        let needs = needs
            .chain(self.renders.needs())
            .chain(self.measurements.needs())
            .chain(self.joins.needs())
            .chain(self.frozen.needs())
            .cloned();
        files.extend(self.files.tick(core, needs, around.arrived));
        self.start_file(core);
        self.tick_overviews(core, has_edits);

        let changed = self.slots.revision != core.plugins.revision();
        if changed {
            self.slots.revision = core.plugins.revision();
            self.slots.finish_rides(core);
            self.renders.build_changed(Instant::now());
        }
        let mut frozen = std::mem::take(&mut self.frozen);
        let mut moved = frozen.tick(core, self, around);
        self.frozen = frozen;
        self.slots.set_frozen(self.frozen.without_plugins());
        let mut asked = self.renders.wait_for_first.clone();
        let project = core.editor.project();
        asked.extend(self.freezing().flat_map(|id| strips_of(project, id)));
        let mut tracks = self.slots.tick(
            core,
            changed || has_edits || !files.is_empty(),
            around.is_shared,
            around.arrived,
            &self.files,
            &plugins::slots::NeedFirst {
                tracks: &asked,
                bounce: self.bouncing.iter().any(|job| job.freezes().is_none()),
            },
        );
        self.tick_parameters(core, false);
        if around.is_shared {
            self.share_parameter_names(core, around.dirty);
        }
        // A recording gets all the power that there is.
        let is_busy = !self.bouncing.is_empty() || core.transport.recording;
        let mut renders = std::mem::take(&mut self.renders);
        renders.tick(core, self, around, is_busy);
        for file in renders.made.drain(..) {
            self.files.add_to_store(file);
        }
        self.renders = renders;
        if !self.bouncing.is_empty() && self.slots.knows_all() {
            for job in &mut self.bouncing {
                job.settled(core);
            }
        }
        if let Some(mut bouncing) = self.bouncing.pop_front() {
            if let Some(track) = bouncing.asks_for_settings(around.is_recording) {
                for strip in strips_of(core.editor.project(), track) {
                    self.slots.hurry_on(strip);
                }
            }
            let waits = *bouncing.late() == Late::Wait && bouncing.freezes().is_none();
            let retry = waits && self.retry_after.is_some_and(|after| bouncing.id.0 > after);
            if let Some(result) = bouncing.tick(core, self, around.sharing, retry) {
                if retry && result.is_ok() {
                    self.retry_after = None;
                }
                if result.is_ok()
                    && let Some((track, key, sound)) = bouncing.take_frozen()
                {
                    self.frozen.insert(core, track, key, sound);
                    moved.push(track);
                }
                if let Ok(result) = &result {
                    for &hash in &result.recordings {
                        self.files.add_to_store(hash);
                    }
                }
                core.changed.jobs = true;
                let result = result.map_err(|error| {
                    if waits && matches!(error, SessionError::Late(_)) {
                        self.retry_after.get_or_insert(self.next_job);
                    }
                    bouncing.report_failure(core, error)
                });
                self.finished.push((bouncing.id, result));
            } else {
                self.bouncing.push_front(bouncing);
            }
        }
        self.tick_levels(core, around.sharing);
        self.tick_joins(core, around.sharing, &mut files);
        self.tell_jobs(core);
        core.changed.tracks |= !moved.is_empty();
        tracks.extend(moved);
        News { files, tracks }
    }

    /// Says when a progress display has to be drawn again.
    fn tell_jobs(&mut self, core: &mut Core) {
        let mut jobs = self.jobs(core.editor.project());
        for job in &mut jobs {
            // A percent of a long bounce takes seconds.
            let steps = match job.kind {
                JobKind::Bouncing => 1_000.0,
                _ => 100.0,
            };
            job.fraction = job.fraction.map(|fraction| (fraction * steps).round());
        }
        if jobs != self.shown {
            self.shown = jobs;
            core.changed.jobs = true;
        }
    }

    pub fn is_settled(&self, needs: &[Need]) -> Result<bool, SessionError> {
        self.files.is_settled(needs)
    }

    /// Files that the project needs and the store does not have, the most urgent
    /// first. The other part downloads them.
    pub fn missing(&self) -> Vec<FileHash> {
        // Settings are small, and nothing sounds without them.
        let settings = self.slots.missing().chain(self.renders.missing());
        let heard = settings.chain(self.files.missing());
        heard.chain(self.renders.inputs()).collect()
    }

    pub fn peaks(&self, file: FileHash) -> Option<Arc<Peaks>> {
        self.files.peaks(file)
    }

    pub fn all_peaks(&self) -> impl Iterator<Item = (FileHash, Arc<Peaks>)> {
        self.files.all_peaks()
    }

    pub fn analysis(&self, file: FileHash) -> Option<Arc<Analysis>> {
        self.files.analysis(file)
    }

    pub fn slot_state(&self, core: &Core, slot: SlotId) -> SlotState {
        self.slots.state(core, slot)
    }

    pub fn plugin_timings(&self) -> impl Iterator<Item = Timing> {
        self.slots.timings()
    }

    pub fn plugin_dropouts(&self, project: &Project) -> (u64, Option<TrackId>) {
        self.slots.plugin_dropouts(project)
    }

    /// Why a plug-in that does not run here is not heard, and whether that will change.
    /// Only for one that is not in what is played.
    pub fn why_not_heard(&self, core: &Core, slot: &Slot) -> String {
        let project = core.editor.project();
        let name = slot.device.name();
        if slot.bypassed {
            return format!("“{name}” is bypassed.");
        }
        if slot.device.needs_update() {
            return format!("“{name}” needs a newer Moss.");
        }
        if let Some(why) = plugins::built_in_effects::unknown_in(slot, project) {
            return why;
        }
        match self.slot_state(core, slot.id).status {
            SlotStatus::Crashed(why) => return format!("“{name}” failed. {why}"),
            SlotStatus::Searching => return still_looking_for(name),
            _ => {}
        }
        let gone = format!(
            "“{name}” is missing here and cannot be heard on this {computer}.",
            computer = crate::computer!()
        );
        let Some(owner) = slot.owner.filter(|owner| *owner != core.editor.me()) else {
            return gone;
        };
        let segments = project.segments(slot.track);
        let has_files = project
            .first_segment(slot.track)
            .iter()
            .any(|other| other.id == slot.id)
            || segments.iter().any(|it| it.through.contains(&slot.id));
        if !has_files {
            return format!(
                "{gone} Moss sends the sound of plug-ins on tracks to the others, but not of \
                 those on buses and Stereo Out."
            );
        }
        if self.renders.here().contains(&owner) {
            return format!(
                "“{name}” is not heard yet. Its sound is on its way, try again in a few seconds."
            );
        }
        let who = core.editor.name_of(owner);
        let there = self.renders.elsewhere().get(&owner);
        let alternatives = core.editor.alternatives();
        let there = there.map(|id| (*id, alternatives.iter().find(|it| it.id == *id)));
        match there {
            None => format!(
                "“{name}” is not heard here. Its sound comes from {who}, who is not connected."
            ),
            Some((ChangeId::MAIN, _)) => format!(
                "“{name}” is not heard here. Its sound comes from {who}, who is in Main now."
            ),
            Some((_, Some(Alternative { name: there, .. }))) => format!(
                "“{name}” is not heard here. Its sound comes from {who}, who is in “{there}” now."
            ),
            Some((_, None)) => format!(
                "“{name}” is not heard here. Its sound comes from {who}, who is in another \
                 alternative now."
            ),
        }
    }

    /// The knobs and levels of one of Moss's own effects, while it runs.
    pub fn controls(&self, slot: SlotId) -> Option<&moss_effects::Controls> {
        self.slots.controls(slot)
    }

    pub fn instrument_shown(&self, slot: SlotId) -> Option<moss_instruments::wave::View> {
        self.slots.instrument_shown(slot)
    }

    pub fn sampler_shown(&self, slot: SlotId) -> Option<moss_instruments::sampler::View> {
        self.slots.sampler_shown(slot)
    }

    pub fn drums_shown(&self, slot: SlotId) -> Option<moss_instruments::drums::View> {
        self.slots.drums_shown(slot)
    }

    /// Opens the window of a plugin or brings it to the front.
    pub fn open_window(&mut self, core: &mut Core, slot: SlotId) -> Result<(), SessionError> {
        self.slots.open_window(core, slot)
    }

    pub fn close_window(&mut self, slot: SlotId) {
        self.slots.close_window(slot);
    }

    /// Starts a plugin again that has crashed, with its newest known settings.
    pub fn restart(&mut self, core: &mut Core, slot: SlotId) -> Result<(), SessionError> {
        self.slots.restart(core, slot)
    }

    /// Renders the regions of a track now, also in a project that is not shared.
    pub fn render(&mut self, core: &mut Core, track: TrackId) -> Result<(), SessionError> {
        self.renders.ask(core, track)?;
        self.slots.hurry();
        Ok(())
    }

    /// Puts a file into the project and a region on `track` at `at`.
    pub fn import(&mut self, core: &mut Core, import: Import) -> Result<(), SessionError> {
        self.imports.add(core, import)
    }

    /// The keys of all files that jobs are going to write, see [`export::file_key`].
    fn reserved(&self) -> BTreeSet<std::path::PathBuf> {
        self.bouncing.iter().flat_map(Bouncing::reserved).collect()
    }

    fn enqueue(&mut self, core: &Core, request: Request) -> Result<JobId, SessionError> {
        let tempo = core.editor.project().tempo();
        for piece in &request.pieces {
            let (start, end) = piece.range;
            let frames = offline_frames(tempo, start..end, SAMPLE_RATE).round() as u64;
            let has_tempo = request.include_tempo && tempo.steady(start, end).is_some();
            request.format.check_wav_frames(frames, has_tempo)?;
        }
        let reserved = self.reserved();
        let mut paths = request.pieces.iter().filter_map(|p| p.path.as_deref());
        if paths.any(|path| reserved.contains(&export::file_key(path))) {
            return Err(SessionError::say(
                "Moss is already writing that file. Choose another name.",
            ));
        }
        // It asks only the plug-ins of its track, and never goes on without a sound.
        if !matches!(request.purpose, Purpose::Freeze(_)) {
            self.slots.hurry();
        }
        self.next_job += 1;
        let id = JobId(self.next_job);
        let bouncing = Bouncing::new(id, core, self, request);
        self.bouncing.push_back(bouncing);
        Ok(id)
    }

    /// The tracks that are on their way into a file.
    fn freezing(&self) -> impl Iterator<Item = TrackId> {
        self.bouncing.iter().filter_map(Bouncing::freezes)
    }

    fn cancel(&mut self, core: &mut Core, id: JobId) -> bool {
        if self.cancel_join(core, id) {
            return true;
        }
        if self.measurements.cancel(id) {
            core.changed.jobs = true;
            return true;
        }
        let Some(index) = self.bouncing.iter().position(|job| job.id == id) else {
            return false;
        };
        let name = self.bouncing[index].job().name;
        self.bouncing.remove(index);
        core.changed.jobs = true;
        let text = format!("Cancelled “{name}”.");
        core.notice(&text);
        self.finished.push((id, Err(text)));
        true
    }

    /// Loading, importing, rendering and bouncing.
    pub fn jobs(&self, project: &Project) -> Vec<Job> {
        let mut jobs: Vec<_> = self.bouncing.iter().map(Bouncing::job).collect();
        jobs.extend(self.measurements.jobs());
        jobs.extend(self.joins.jobs());
        jobs.extend(self.imports.jobs());
        jobs.extend(self.renders.jobs(project));
        jobs.extend(self.files.jobs());
        jobs.extend(self.frozen.jobs(project));
        jobs
    }

    /// The project goes on in another folder, with copies of all files that were
    /// complete. What is under way has to come into that one.
    pub fn store_changed(&mut self, core: &mut Core) {
        self.overviews.store_changed();
        self.frozen.store_changed(core);
        self.files.store_changed(&core.store);
        self.slots.store_changed();
        self.renders.store_changed();
        self.imports.store_changed(core);
        self.joins.store_changed();
        for bounce in &mut self.bouncing {
            bounce.store_changed(core);
        }
    }
}

/// Going to another alternative.
impl Sounds {
    /// Fails while something is under way that ends with an edit of the song.
    pub fn check_leaving(&self) -> Result<(), SessionError> {
        if let Some(import) = self.imports.jobs().next() {
            return Err(SessionError::Say(format!(
                "Wait until “{}” is imported.",
                import.name
            )));
        }
        let mut jobs = self.bouncing.iter().map(Bouncing::job);
        let job = jobs.next().or_else(|| self.measurements.jobs().next());
        if let Some(job) = job.or_else(|| self.joins.jobs().next()) {
            return Err(SessionError::Say(format!(
                "Moss is still working on “{}”. Wait until it is finished, or cancel it.",
                job.name
            )));
        }
        // They land when the agent or the window asks for them, so nothing else here knows of them.
        if Rc::strong_count(&self.pending_file_jobs) > 1 {
            return Err(SessionError::say(
                "Moss is importing a file or listening to samples. Try again when that is done.",
            ));
        }
        Ok(())
    }

    /// The names and the tracks of the plug-ins that did not give their last settings when they
    /// were asked, see [`finish_settings`](crate::Session::finish_settings).
    pub fn unsaved_plugins(&self) -> impl Iterator<Item = (&str, &str)> {
        self.slots
            .unsaved_plugins()
            .map(|(_, plugin, track)| (plugin, track))
    }

    /// Whoever holds a knob lets go of it, and the ride is written.
    pub fn end_parameter_rides(&mut self, core: &mut Core) {
        self.tick_parameters(core, true);
    }

    /// The last edits have taken their files away from frozen tracks, but only in this song.
    pub fn leave_frozen(&mut self, core: &mut Core) {
        self.frozen.give_up_edited(core);
    }

    /// A new alternative is open, with copies of the files of frozen tracks.
    pub fn fork_song(&mut self, core: &mut Core) {
        self.retry_after = None;
        self.frozen.store_changed(core);
        self.slots.begin_histories();
    }

    /// Another song is open. Plug-ins that both songs have go on running. In those of `moved`,
    /// the former song has left a controller somewhere of which this one does not know.
    pub fn song_changed(&mut self, core: &mut Core, moved: &BTreeSet<SlotId>) {
        self.renders = Renders::default();
        self.retry_after = None;
        self.frozen.open(core);
        self.slots.set_frozen(self.frozen.without_plugins());
        self.slots.unset_at_open = unset_slots(core.editor.project());
        self.slots.song_changed(core.editor.project(), moved);
        self.slots.begin_histories();
    }
}

/// Plug-ins of which the project does not say how they sound.
fn unset_slots(project: &Project) -> BTreeSet<SlotId> {
    let tracks = project.strips_in_order().into_iter();
    let slots = tracks.flat_map(|track| project.slots(track.id));
    slots
        .filter(|slot| slot.device.plugin().is_some() && slot.state.is_none())
        .map(|slot| slot.id)
        .collect()
}

impl crate::Session {
    /// The project closes. Fetches settings that a plugin has not told yet, see [`Patience`],
    /// and writes them into the project. Returns what could not be imported any more, nor be
    /// kept for the next time, and the plug-in losses to tell the user about.
    pub(crate) fn close_sounds(
        &mut self,
        tell_unsaved: bool,
    ) -> (Vec<String>, Vec<(String, String)>) {
        self.sounds.bouncing.clear();
        self.sounds.joins = Default::default();
        self.sounds.tick_parameters(&mut self.core, true);
        self.sounds.renders = Renders::default();
        self.sounds.overviews = Default::default();
        self.sounds.files = Files::default();
        self.sounds.frozen = FrozenTracks::default();
        self.finish_open_plugin_settings(true);
        // Of a song that is on no disk, nothing is left to open again.
        let unsaved = if tell_unsaved && self.core.editor.folder().is_some() {
            self.core
                .profile
                .not_yet_named(&self.core.editor, self.sounds.slots.unsaved_plugins())
        } else {
            Vec::new()
        };
        self.sounds.slots.save_stats(&self.core);
        self.sounds.slots = Slots::default();
        let imports = std::mem::take(&mut self.sounds.imports);
        (imports.close(&self.core), unsaved)
    }

    /// An open editor can have changes even if the plug-in has reported none.
    pub(crate) fn finish_open_plugin_settings(&mut self, closing: bool) -> bool {
        self.sounds.slots.look_in_open_editors(&self.core);
        self.finish_settings(closing)
    }

    /// The ticks bring the answers. `None` if the project has all of them already.
    pub(crate) fn request_settings(&mut self) -> Option<SettingsWait> {
        let patience = self.hurry_settings();
        (!self.sounds.slots.is_saved()).then_some(SettingsWait(patience))
    }

    /// Whether a plug-in can still answer, see [`ask_for_settings`](Self::ask_for_settings).
    pub fn awaits_settings(&self, wait: &mut SettingsWait) -> bool {
        let slots = &self.sounds.slots;
        !slots.is_saved()
            && wait
                .0
                .lasts(slots.unsaved(), slots.is_writing(), Instant::now())
    }

    fn hurry_settings(&mut self) -> Patience {
        self.sounds.slots.discard_superseded_saves(&self.core);
        self.sounds.slots.hurry();
        Patience::new(self.sounds.slots.unsaved(), Instant::now())
    }

    /// Wait for pending settings and, when closing, imports.
    pub(crate) fn finish_settings(&mut self, closing: bool) -> bool {
        let mut changed = false;
        let mut patience = self.hurry_settings();
        while (!self.sounds.slots.is_saved() || (closing && !self.sounds.imports.is_empty()))
            && patience.lasts(
                self.sounds.slots.unsaved(),
                self.sounds.slots.is_writing(),
                Instant::now(),
            )
        {
            if self.sounds.slots.is_setting() {
                self.sounds.tick_parameters(&mut self.core, closing);
                // The usual session ticks stop while closing. Send the next knob
                // as soon as the previous snapshot has reached the project.
                self.turn_waiting_parameters();
            }
            changed |= self.sounds.slots.save(&mut self.core);
            if closing {
                self.sounds.imports.tick(&mut self.core);
            }
            thread::sleep(Duration::from_millis(1));
        }
        changed || !self.sounds.slots.is_saved()
    }
}

impl Material for Sounds {
    fn samples(&self, file: FileHash, shape: &Shape) -> Option<Samples> {
        self.files.samples(file, shape)
    }

    fn plays_live(&self, track: TrackId) -> bool {
        self.slots.plays_live(track)
    }

    fn frozen(&self, track: TrackId) -> Option<Arc<[f32]>> {
        self.frozen.sound(track)
    }

    fn file_state(&self, file: FileHash) -> FileState {
        self.files.state(file)
    }

    fn is_here(&self, file: FileHash) -> bool {
        self.files.is_here(file)
    }

    fn place_of(&self, slot: SlotId) -> Option<usize> {
        self.slots.place_of(slot)
    }

    fn is_in_hand(&self, slot: SlotId) -> bool {
        self.slots.is_in_hand(slot)
    }
}

#[cfg(test)]
mod tests;
