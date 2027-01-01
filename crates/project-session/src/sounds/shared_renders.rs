//! Makes files for those who do not have my plug-ins: of the notes of my instruments,
//! and of what my effects make of everything else. See `track_renders.rs` in the model.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::time::{Duration, Instant};

use moss_audio_engine::{
    MAX_SLOTS, Plan, PlanAutomation, PlanParameter, PlanTrack, Rendered, Tail, render_offline_with,
};
use moss_media_files::{Format, Store, write_wav};
use moss_project_model::{
    Bars, Bpm, ChangeId, Clip, Device, EditError, FileHash, Fit, Loop, NewPrint, NewVersion,
    PassageSound, PersonId, PrintJob, Project, RenderJob, Segment, SlotId, SourceKind, Ticks,
    TrackId, TrackKind,
};

use super::background_task::{Signals, Task};
use super::export::offline_plugins::{Ensemble, Part, Problem};
use super::plugins::built_in_effects::{table_curves, unknown_in};
use super::plugins::slots::{WhyNot, why_not_here};
use super::temporary_file::TemporaryFile;
use super::{Sounds, Surroundings, render_memory_error};
use crate::effects::{effect_of, knobs_of};
use crate::playback_plan::{Need, PrintPlan, plan_controls, plan_notes, region_parameters};
use crate::state::{Core, file_hash, key_of};
use crate::{Job, JobKind, SAMPLE_RATE, SessionError};

/// A track is rendered once nobody has changed it for this long.
const REST: Duration = Duration::from_secs(1);
/// The same for effects, whose files are as long as the song. The others hear older ones
/// meanwhile.
const REST_OF_EFFECTS: Duration = Duration::from_secs(3);

/// Nobody hears what stays below: -80 dB.
const INAUDIBLE: f32 = 1e-4;

type RecipeHash = [u8; 32];
type RenderKey = (RecipeHash, Option<FileHash>);

#[derive(Default)]
pub(super) struct Renders {
    #[cfg(test)]
    pub(super) now: Option<Instant>,
    /// What is to be rendered. May be out of date until `look_at`.
    queue: Vec<Waiting>,
    /// When to compare the project with its versions again.
    look_at: Option<Instant>,
    /// When tracks were changed.
    touched: BTreeMap<TrackId, Instant>,
    // Allow two regions of one instrument to load and render together. A
    // second copy of a sampler can already cost several GB.
    current: Vec<Render>,
    /// Tracks that the user wants to have rendered.
    asked: BTreeMap<TrackId, Asked>,
    /// How often a render failed with this input.
    failures: HashMap<RenderKey, u32>,
    /// Tracks whose plug-ins have rendered silence, as the user knows.
    silent: BTreeSet<TrackId>,
    /// Those with a gap in a render, as the user knows.
    with_gap: BTreeSet<TrackId>,
    waiting_for_keys: BTreeSet<String>,
    /// Settings of others that are needed and not here yet.
    missing: BTreeMap<FileHash, RenderKey>,
    /// What goes into the effects of the queue and is not here yet.
    inputs: BTreeSet<FileHash>,
    pub(super) is_shared: bool,
    here: BTreeSet<PersonId>,
    elsewhere: BTreeMap<PersonId, ChangeId>,
    /// Files that are in the store now.
    pub made: Vec<FileHash>,
    /// Tracks with work, for which the project does not know all settings.
    pub wait_for_first: BTreeSet<TrackId>,
}

/// How far a wish of the user is.
#[derive(Default)]
struct Asked {
    /// The files of its notes can be made here.
    has_notes: bool,
    has_failed: bool,
    /// Why some of it cannot be made here.
    why: Option<String>,
    /// Whose side chain sound has to be rendered first.
    waiting_for: Option<TrackId>,
    /// What has got a new file since.
    done: BTreeSet<RecipeHash>,
}

#[derive(Clone)]
struct Waiting {
    job: Work,
    /// Of a region that needs it.
    name: String,
    /// Where such regions lie, and where their instrument is.
    tracks: BTreeSet<TrackId>,
}

#[derive(Clone)]
enum Work {
    /// The sound of notes before the first effect of somebody else.
    Notes(RenderJob),
    /// What effects make of a region.
    Effects(PrintJob),
}

struct Render {
    work: Waiting,
    bpm: Bpm,
    ensemble: Ensemble,
    step: Step,
    has_notes: bool,
}

enum Step {
    /// The files that go through effects come into memory.
    Reading(Vec<Need>),
    /// The plugins start meanwhile.
    Preparing(Plan, Range<Ticks>, Tail),
    Rendering(Task<Rendered>),
    Writing(Task<Written>),
}

struct Written {
    outputs: Vec<(u8, FileHash)>,
    file: FileHash,
    frames: u64,
    gain: f64,
    is_silent: bool,
}

impl Renders {
    /// `is_busy` says that something more urgent is being rendered.
    pub fn tick(&mut self, core: &mut Core, sounds: &Sounds, around: &Surroundings, is_busy: bool) {
        let now = Instant::now();
        #[cfg(test)]
        let now = self.now.unwrap_or(now);
        self.look_around(core, around, now);
        self.wait_for_first.clear();
        if !self.is_shared && self.asked.is_empty() {
            self.queue.clear();
            self.current.clear();
            self.look_at = None;
            self.inputs.clear();
            return;
        }
        if self.look_at.is_some_and(|at| now >= at) {
            self.look_at = None;
            self.look(core);
            self.inputs = self.find_inputs(core.editor.project(), sounds);
            self.report_missing_keys(core, sounds);
        }
        for index in (0..self.current.len()).rev() {
            let render = self.current.swap_remove(index);
            if !sounds.slots.is_unsaved_for_sharing(render.work.job.track()) {
                self.go_on(render, core, sounds);
            } else {
                self.look_at = Some(now + REST);
            }
        }
        if !is_busy && self.current.len() < 2 && !self.queue.is_empty() {
            self.start_next(core, sounds, now);
        }
        self.finish_asked(core);
    }

    fn find_inputs(&self, project: &Project, sounds: &Sounds) -> BTreeSet<FileHash> {
        let jobs = self.queue.iter().filter_map(|work| match &work.job {
            Work::Effects(job) => Some(job),
            Work::Notes(_) => None,
        });
        let needs = jobs.flat_map(|job| PrintPlan::needs(project, job));
        let files = needs.map(|need| need.file);
        files.filter(|file| !sounds.files.is_here(*file)).collect()
    }

    fn report_missing_keys(&mut self, core: &mut Core, sounds: &Sounds) {
        let project = core.editor.project();
        let mut missing = BTreeSet::new();
        for strip in project.strips_in_order() {
            if !project
                .slots(strip.id)
                .iter()
                .any(|s| project.heard_side_chain(s).is_some())
            {
                continue;
            }
            for segment in project.segments(strip.id) {
                if segment.owner.is_none_or(|owner| owner == core.editor.me()) {
                    for id in project.detector_tracks(&segment) {
                        let Some(track) = project.track(id) else {
                            continue;
                        };
                        let effects = project.detector_effects(id).into_iter();
                        for slot in effects.filter(|slot| !runs_here(core, &slot.device)) {
                            missing.insert(format!(
                                "“{}” on “{}” does not run on this {computer}, so others hear “{}” without its side chain effects. Bypass it or install it.",
                                slot.device.name(), track.name, strip.name,
                                computer = crate::computer!()
                            ));
                        }
                    }
                }
                for source in segment.through[segment.before..]
                    .iter()
                    .filter_map(|id| project.heard_side_chain(project.slot(*id)?))
                {
                    for id in project.upstream([source]) {
                        let Some(track) = project.track(id) else {
                            continue;
                        };
                        if project.passages(strip.id).iter().any(|p| {
                            let input = project.print_input(p, &segment);
                            let end = project.print_until(p, &segment, input).begins;
                            project.detector_passages(id, p.start, end).is_none()
                        }) {
                            missing.insert(format!(
                                "Waiting for the render or effect print of “{}” to print “{}” with its side chain.",
                                track.name, strip.name
                            ));
                        }
                    }
                }
            }
        }
        for work in &self.queue {
            if let Work::Effects(job) = &work.job
                && !project.detector_tracks(&job.segment).is_empty()
                && PrintPlan::needs(project, job)
                    .iter()
                    .any(|n| !sounds.files.is_here(n.file))
            {
                missing.insert(format!(
                    "Waiting for audio files to print “{}” with its side chain.",
                    work.name
                ));
            }
        }
        for message in missing.difference(&self.waiting_for_keys) {
            core.notice(message.clone());
        }
        self.waiting_for_keys = missing;
    }

    /// Who makes the sound of their own plug-ins now.
    pub fn here(&self) -> &BTreeSet<PersonId> {
        &self.here
    }

    /// Who works in another alternative meanwhile.
    pub fn elsewhere(&self) -> &BTreeMap<PersonId, ChangeId> {
        &self.elsewhere
    }

    /// Notes what has happened since the last tick.
    fn look_around(&mut self, core: &Core, around: &Surroundings, now: Instant) {
        let dirty = around.dirty;
        let project = core.editor.project();
        let is_new = (self.is_shared, &self.here) != (around.is_shared, around.here);
        if is_new {
            self.is_shared = around.is_shared;
            self.here.clone_from(around.here);
        }
        if self.elsewhere != *around.elsewhere {
            self.elsewhere.clone_from(around.elsewhere);
        }
        for file in around.arrived {
            self.missing.remove(file);
            self.inputs.remove(file);
        }
        self.touched
            .retain(|track, _| project.track(*track).is_some());
        // A version that has come marks every track that may play it. Nobody has worked
        // on those, so the next render does not have to wait.
        if !dirty.other {
            let touched = dirty.tracks.iter().map(|track| (*track, now));
            self.touched.extend(touched);
        }
        if dirty.time {
            let all = project.strips_in_order();
            self.touched.extend(all.iter().map(|track| (track.id, now)));
        }
        if is_new || !dirty.is_empty() || !around.arrived.is_empty() {
            self.look_at.get_or_insert(now + REST);
        }
        // What is in the making is not wanted any more.
        if dirty.time || !dirty.tracks.is_empty() {
            self.current
                .retain(|render| render.work.is_current(project));
        }
    }

    /// The file has to go into another store than the one it was meant for.
    pub fn store_changed(&mut self) {
        self.queue
            .extend(self.current.drain(..).map(|render| render.work));
    }

    /// Finds out what there is to do. Reads all notes.
    fn look(&mut self, core: &Core) {
        let project = core.editor.project();
        let mut regions: BTreeMap<_, (&str, BTreeSet<_>)> = BTreeMap::new();
        for clip in project.clips() {
            let found = regions.entry((clip.source, clip.sound_from));
            let (_, tracks) = found.or_insert_with(|| (&clip.name, [clip.sound_from].into()));
            tracks.insert(clip.track);
        }
        let mut queue: Vec<Waiting> = Vec::new();
        let mut blockers = self.asked.keys().map(|&track| (track, None)).collect();
        for job in self.jobs_to_do(core, &mut blockers) {
            let found = match &job {
                Work::Notes(job) => regions.get(&(job.source, job.sound_from)).cloned(),
                Work::Effects(job) => (job.passage.clips.first())
                    .and_then(|clip| project.clip(*clip))
                    .map(|clip| (&*clip.name, [clip.track].into())),
            };
            let Some((name, tracks)) = found else {
                continue;
            };
            let current = self.current.iter_mut().map(|render| &mut render.work);
            let mut known = current.chain(&mut queue);
            let key = job.key(project);
            let matches =
                |work: &&mut Waiting| work.job.recipe() == key.0 && work.job.key(project) == key;
            if let Some(same) = known.find(matches) {
                // Copies sound the same.
                same.tracks.extend(tracks);
                continue;
            }
            let track = || project.track(job.track()).map(|track| &*track.name);
            let name = Some(name).filter(|name| !name.is_empty()).or_else(track);
            queue.push(Waiting {
                name: name.unwrap_or_default().to_owned(),
                tracks,
                job,
            });
        }
        let has_failed = |work: &Waiting| self.failures.get(&work.job.key(project)) >= Some(&2);
        queue.retain(|work| (self.is_shared || self.is_asked(work)) && !has_failed(work));
        self.queue = queue;
        for (track, asked) in &mut self.asked {
            asked.waiting_for = blockers[track];
        }
        // Nobody has to send what is not needed any more.
        let waiting = self.queue.iter().map(|work| work.job.key(project));
        let waiting: BTreeSet<_> = waiting.collect();
        self.missing.retain(|_, key| waiting.contains(key));
    }

    /// What the user has asked for, what the others need of mine, and what they need of
    /// those who are not there.
    fn jobs_to_do(
        &self,
        core: &Core,
        blockers: &mut BTreeMap<TrackId, Option<TrackId>>,
    ) -> Vec<Work> {
        let (project, me) = (core.editor.project(), core.editor.me());
        let is_installed = |device: &Device| runs_here(core, device);
        let has_same_version = |device: &Device| match device {
            Device::Unknown => false,
            Device::MidiFx(_) => true,
            Device::Plugin(_) => !device.needs_update() && core.plugins.has_same_version(device),
            Device::BuiltIn(effect) => effect_of(effect).is_some(),
            Device::Instrument { number, .. } => crate::Instrument::from_number(*number).is_some(),
        };
        let is_here = |person| self.here.contains(&person);
        let asked = self.asked.iter().filter(|(_, asked)| asked.has_notes);
        let mut notes: Vec<_> = asked
            .flat_map(|(id, it)| again(project, *id, it))
            .filter(|job| {
                job.slots
                    .iter()
                    .all(|id| project.slot(*id).is_some_and(|s| is_installed(&s.device)))
            })
            .collect();
        // My own plug-ins have been updated, and I know it. The sound of somebody else
        // must not change because they are away.
        notes.extend(project.render_jobs(me, is_installed, |_| true));
        notes.extend(project.render_jobs(me, has_same_version, is_here));
        let is_wanted_again = |track, recipe: &RecipeHash| {
            let asked = self.asked.get(&track);
            asked.is_some_and(|asked| !asked.done.contains(recipe))
        };
        let mut effects =
            project.print_jobs_with_blockers(me, is_installed, |_| true, is_wanted_again, blockers);
        let others = project.print_jobs_with_blockers(
            me,
            has_same_version,
            is_here,
            is_wanted_again,
            blockers,
        );
        effects.extend(others);
        let notes = notes.into_iter().map(Work::Notes);
        let matches_build = |id: &SlotId| {
            project.slot(*id).is_some_and(|slot| {
                let build = || core.plugins.build(&slot.device).map(|(hash, _)| hash);
                unknown_in(slot, project).is_none()
                    && (slot.owner.is_none_or(|owner| owner == me) || slot.plugin_build == build())
            })
        };
        notes
            .chain(effects.into_iter().map(Work::Effects))
            .filter(|work| match work {
                Work::Notes(job) => job.slots.iter().all(matches_build),
                Work::Effects(job) => {
                    let segment = &job.segment;
                    // What comes before is in a file already.
                    segment.through[segment.before..].iter().all(matches_build)
                        // Its side chains play the instruments of Moss.
                        && (project.detector_tracks(segment).into_iter())
                            .flat_map(|track| project.detector_effects(track))
                            .all(|slot| unknown_in(slot, project).is_none())
                }
            })
            .collect()
    }

    /// Another build plays from now on. Its files are not those of the former one.
    pub fn build_changed(&mut self, now: Instant) {
        self.queue.clear();
        self.current.clear();
        self.look_at = Some(now);
    }

    fn is_asked(&self, work: &Waiting) -> bool {
        work.tracks
            .iter()
            .any(|track| self.asked.contains_key(track))
    }

    fn start_next(&mut self, core: &Core, sounds: &Sounds, now: Instant) {
        let project = core.editor.project();
        let tracks = self.queue.iter().flat_map(|work| {
            let keys = match &work.job {
                Work::Notes(_) => BTreeSet::new(),
                Work::Effects(job) => project.detector_tracks(&job.segment),
            };
            keys.into_iter().chain([work.job.track()])
        });
        self.wait_for_first
            .extend(tracks.filter(|track| sounds.slots.waits_for_first(*track)));
        let touched_at = |work: &Waiting| {
            let touched = work
                .tracks
                .iter()
                .filter_map(|track| self.touched.get(track));
            touched.max().copied()
        };
        let can_start = |work: &&Waiting| {
            if let Some(other) = self.current.first()
                && !(matches!(other.work.job, Work::Notes(_))
                    && matches!(work.job, Work::Notes(_))
                    && other.work.job.track() == work.job.track())
            {
                return false;
            }
            let key = work.job.key(project);
            let is_waiting_for_settings = self.missing.values().any(|waiting| *waiting == key);
            let (rest, is_complete) = match &work.job {
                Work::Notes(_) => (REST, true),
                Work::Effects(job) => {
                    let needs = PrintPlan::needs(project, job);
                    let is_here = |need: &Need| sounds.files.is_here(need.file);
                    let saved = project
                        .detector_tracks(&job.segment)
                        .iter()
                        .all(|id| !sounds.slots.is_unsaved_for_sharing(*id));
                    (REST_OF_EFFECTS, saved && needs.iter().all(is_here))
                }
            };
            let is_at_rest = touched_at(work).is_none_or(|at| now >= at + rest);
            !is_waiting_for_settings
                && (is_at_rest || self.is_asked(work))
                && !sounds.slots.is_unsaved_for_sharing(work.job.track())
                && is_complete
        };
        let head = core.engine.playhead() as Ticks;
        let next = self
            .queue
            .iter()
            .enumerate()
            .filter(|(_, work)| can_start(work))
            .min_by_key(|(_, work)| (work.job.distance(head), std::cmp::Reverse(touched_at(work))))
            .map(|(index, _)| index);
        let Some(next) = next else { return };
        match self.queue.remove(next).brought_up_to_date(project) {
            Some(work) => self.current.extend(Render::new(project, work)),
            // It has changed at this moment: see what it is now.
            None => self.look_at = Some(now),
        }
    }

    fn go_on(&mut self, mut render: Render, core: &mut Core, sounds: &Sounds) {
        let written = match render.go_on(core, sounds) {
            Ok(None) => return self.current.push(render),
            Ok(Some(written)) => written,
            Err(Problem::Missing(_)) if !self.is_shared => {
                let why = "The settings of a plug-in are missing in the folder of the project.";
                return self.fail(render.work, why, core);
            }
            Err(Problem::Missing(settings)) => {
                let key = render.work.job.key(core.editor.project());
                self.missing.insert(settings, key);
                // It is tried again when they have come.
                self.queue.push(render.work);
                return;
            }
            Err(Problem::Failed(why)) => return self.fail(render.work, &why, core),
        };
        self.made.push(written.file);
        self.made.extend(written.outputs.iter().map(|(_, f)| *f));
        // The last write can finish in the same tick as a new setting.
        if !render.work.is_current(core.editor.project()) {
            self.look_at = Some(Instant::now());
            return;
        }
        self.mention_silence(&render, &written, core);
        self.mention_gap(&render, core);
        let recipe = render.work.job.recipe();
        let published = match render.work.job {
            Work::Notes(job) => (core.editor)
                .publish_outputs(
                    NewVersion {
                        source: job.source,
                        is_cut: job.cut.is_some(),
                        slots: job.slots,
                        recipe: job.recipe,
                        file: written.file,
                        gain: written.gain,
                        bpm: render.bpm,
                        beat_zero: job.cut.map_or(0, |(from, _)| {
                            -(job.tempo.frames_at(from as f64).round() as i64)
                        }),
                        frames: written.frames,
                        length: job.length,
                    },
                    &job.tempo,
                    &written.outputs,
                )
                .map(|_| ()),
            Work::Effects(job) => (core.editor)
                .publish_print(&NewPrint {
                    job,
                    file: written.file,
                    gain: written.gain,
                    bpm: render.bpm,
                    frames: written.frames,
                })
                .map(|_| ()),
        };
        match published {
            Ok(()) => {
                for asked in self.asked.values_mut() {
                    asked.done.insert(recipe);
                }
                // One planning pass may have found a job that the other could not make.
                if self.asked.values().any(|asked| asked.waiting_for.is_some()) {
                    self.look_at = Some(Instant::now());
                }
            }
            Err(error @ EditError::Disk(_)) => {
                core.notice(SessionError::from(error).to_string());
                self.give_up(&render.work.tracks);
            }
            // The notes were deleted at this moment, and nobody needs it.
            Err(_) => {}
        }
    }

    /// The others would hear nothing, and the owner, whose plug-in plays live, would
    /// not notice. That is said once for each track.
    fn mention_silence(&mut self, render: &Render, written: &Written, core: &mut Core) {
        let Work::Notes(RenderJob {
            sound_from: track, ..
        }) = render.work.job
        else {
            return;
        };
        if !written.is_silent {
            self.silent.remove(&track);
            return;
        }
        let is_asked = self.is_asked(&render.work);
        if render.has_notes && (self.silent.insert(track) || is_asked) {
            let project = core.editor.project();
            let name = project.track(track).map_or("", |track| &track.name);
            let notice = format!(
                "The plug-ins on “{name}” made no sound when its notes were rendered, so others \
                 hear nothing there. Check the instrument, and then choose Track > Render Track \
                 for Others."
            );
            core.notice(notice);
        }
    }

    /// The others can hear a gap. That is said once for each track, too.
    fn mention_gap(&mut self, render: &Render, core: &mut Core) {
        let Some(gap) = render.ensemble.gap() else {
            return;
        };
        let is_asked = self.is_asked(&render.work);
        if self.with_gap.insert(render.work.job.track()) || is_asked {
            let name = &render.work.name;
            core.notice(format!(
                "{gap} when “{name}” was rendered, so others can hear a gap there. Choose Track > \
                 Render Track for Others to try again."
            ));
        }
    }

    /// What the user has asked for does not come.
    fn give_up(&mut self, tracks: &BTreeSet<TrackId>) {
        for (track, asked) in &mut self.asked {
            asked.has_failed |= tracks.contains(track);
        }
    }

    /// Tries it once more, and then gives up until something changes.
    fn fail(&mut self, work: Waiting, why: &str, core: &mut Core) {
        let key = work.job.key(core.editor.project());
        let failures = self.failures.entry(key).or_default();
        *failures += 1;
        if *failures < 2 {
            self.queue.push(work);
            return;
        }
        self.give_up(&work.tracks);
        let name = &work.name;
        core.notice(format!(
            "“{name}” could not be rendered, so others do not hear its newest sound. {why} \
             Choose Track > Render Track for Others to try again."
        ));
    }

    /// Says when tracks are done that the user has asked for.
    fn finish_asked(&mut self, core: &mut Core) {
        if self.look_at.is_some() || self.asked.is_empty() {
            return;
        }
        let current = self.current.iter().map(|render| &render.work);
        let open = self.queue.iter().chain(current);
        let open: BTreeSet<_> = open.flat_map(|work| &work.tracks).collect();
        // What steers it may still be in the making. Then it has its turn afterwards.
        let is_done = |(track, asked): &(&TrackId, &Asked)| {
            !open.contains(track)
                && asked
                    .waiting_for
                    .is_none_or(|source| !open.contains(&source))
        };
        let done: Vec<_> = self.asked.iter().filter(is_done).map(|it| *it.0).collect();
        for track in done {
            let asked = self.asked.remove(&track).unwrap_or_default();
            let project = core.editor.project();
            let Some(track_ref) = project.track(track).filter(|_| !asked.has_failed) else {
                continue;
            };
            let name = &track_ref.name;
            let is_its = |it: &Clip| !it.muted && [it.track, it.sound_from].contains(&track);
            let has_done = !asked.done.is_empty();
            let why = asked
                .why
                .filter(|_| !has_done && project.clips().any(is_its));
            let side_chain = || {
                let source = &project.track(asked.waiting_for?)?.name;
                Some(format!(
                    "Choose Track > Render Track for Others on “{source}” before rendering “{name}”."
                ))
            };
            let notice = why.or_else(side_chain).unwrap_or_else(|| {
                if has_done {
                    format!("“{name}” is rendered.")
                } else {
                    format!("There are no regions on “{name}” that can be rendered.")
                }
            });
            core.notice(notice);
        }
    }

    /// Renders a track now, also if nobody else needs it, or if there is a file
    /// already: some plugins sound different each time.
    pub fn ask(&mut self, core: &Core, track: TrackId) -> Result<(), SessionError> {
        let project = core.editor.project();
        let Some(found) = project.track(track) else {
            return Err(SessionError::say("This track has been deleted."));
        };
        if let Some(slot) = project
            .slots(track)
            .iter()
            .find(|s| !s.bypassed && s.device.needs_update())
        {
            return Err(SessionError::Say(format!(
                "“{}” needs a newer Moss.",
                slot.device.name()
            )));
        }
        let mut slots = project.slots(track).iter().filter(|slot| !slot.bypassed);
        if let Some(why) = slots.find_map(|slot| unknown_in(slot, project)) {
            return Err(SessionError::Say(why));
        }
        let name = &found.name;
        let of_notes = project.first_segment(track);
        let of_notes: Vec<_> = of_notes.iter().map(|slot| slot.id).collect();
        let later = project.segments(track);
        if found.kind == TrackKind::Instrument
            && of_notes.is_empty()
            && !project
                .instrument(track)
                .is_some_and(|s| s.device.has_knobs())
        {
            return Err(SessionError::Say(format!(
                "“{name}” has no instrument that plays. Choose one, or switch it on, and render \
                 again."
            )));
        }
        if of_notes.is_empty() && later.is_empty() {
            return Err(SessionError::Say(format!(
                "Everybody hears “{name}” already: there is no plug-in on it that belongs to one \
                 person."
            )));
        }
        let why_not = |slots: &[SlotId]| {
            let why = slots.iter().find_map(|slot| self.why_not(core, *slot));
            why.map(SessionError::from)
        };
        let of_notes = (!of_notes.is_empty()).then(|| why_not(&of_notes));
        let has_notes = matches!(of_notes, Some(None));
        let later = later
            .iter()
            .map(|it| why_not(&it.through[it.before..]).or_else(|| why_side_chains_lack(core, it)));
        let problems: Vec<_> = of_notes.into_iter().chain(later).collect();
        let is_blocked = problems.iter().all(Option::is_some);
        let why = match problems.into_iter().flatten().next() {
            Some(why) if is_blocked => return Err(why),
            why => why.map(|why| why.to_string()),
        };
        let asked = Asked {
            has_notes,
            why,
            ..Asked::default()
        };
        self.failures.clear();
        self.missing.clear();
        self.asked.insert(track, asked);
        self.look_at = Some(Instant::now());
        Ok(())
    }

    /// Why this plug-in cannot render here.
    fn why_not(&self, core: &Core, slot: SlotId) -> Option<WhyNot> {
        let why = why_not_here(core, slot)?;
        let slot = core.editor.project().slot(slot)?;
        let is_away = slot.owner.is_none_or(|owner| !self.here.contains(&owner));
        let plugin = slot.device.plugin();
        // Somebody who is not there leaves it to whoever has the same plug-in.
        let can_stand_in =
            is_away && (plugin.is_none() || core.plugins.has_same_version(&slot.device));
        (!(matches!(why, WhyNot::SomebodyElses { .. }) && can_stand_in)).then_some(why)
    }

    /// Files to load for what is being rendered.
    pub fn needs(&self) -> &[Need] {
        match self.current.first().map(|render| &render.step) {
            Some(Step::Reading(needs)) => needs,
            _ => &[],
        }
    }

    #[cfg(test)]
    pub fn is_rendering(&self) -> bool {
        !self.current.is_empty()
    }

    /// Settings without which something cannot be rendered.
    pub fn missing(&self) -> impl Iterator<Item = FileHash> {
        self.missing.keys().copied()
    }

    /// What has to go through the effects here, and is not here. Perhaps nobody hears
    /// it: there can be an older print of the whole chain.
    pub fn inputs(&self) -> impl Iterator<Item = FileHash> {
        self.inputs.iter().copied()
    }

    pub fn jobs(&self, project: &Project) -> Vec<Job> {
        let current = self.current.iter().map(|render| {
            let fraction = match &render.step {
                Step::Reading(_) | Step::Preparing(..) => None,
                Step::Rendering(task) => Some(0.95 * task.progress()),
                Step::Writing(_) => Some(0.95),
            };
            (render.work.name.clone(), fraction)
        });
        let waiting = self.queue.iter().map(|work| (work.name.clone(), None));
        let job = |(name, fraction)| Job {
            kind: JobKind::Rendering,
            name,
            fraction,
        };
        let mut jobs: Vec<_> = current.chain(waiting).map(job).collect();
        // It is not known yet which regions need it.
        if jobs.is_empty() && self.look_at.is_some() {
            let asked = self.asked.keys().filter_map(|track| project.track(*track));
            jobs.extend(asked.map(|track| job((track.name.clone(), None))));
        }
        jobs
    }
}

impl Work {
    fn distance(&self, head: Ticks) -> u64 {
        let (start, end) = match self {
            Self::Notes(job) => (job.start, job.start + job.length),
            Self::Effects(job) => (job.passage.start, job.passage.end),
        };
        head.abs_diff(head.clamp(start, end.saturating_sub(1).max(start)))
    }

    fn recipe(&self) -> RecipeHash {
        match self {
            Self::Notes(job) => job.recipe.full,
            Self::Effects(job) => job.recipe,
        }
    }

    fn key(&self, project: &Project) -> RenderKey {
        let input = match self {
            Self::Notes(_) => None,
            Self::Effects(job) => notes_file(project, &job.passage.sound),
        };
        (self.recipe(), input)
    }

    /// Where the plugins are.
    fn track(&self) -> TrackId {
        match self {
            Self::Notes(job) => job.sound_from,
            Self::Effects(job) => job.passage.track,
        }
    }
}

impl Waiting {
    fn is_current(&self, project: &Project) -> bool {
        self.clone().brought_up_to_date(project).is_some()
    }

    /// `None` if nobody needs it any more.
    fn brought_up_to_date(mut self, project: &Project) -> Option<Self> {
        match &mut self.job {
            Work::Notes(job) => {
                // It may lie elsewhere.
                let start = job.start;
                let is_it = |it: RenderJob| RenderJob { start, ..it } == *job;
                let is_heard = project.clips().any(|clip| {
                    clip.source == job.source
                        && clip.sound_from == job.sound_from
                        && clip.pinned.is_none()
                        && (project.render_passes(clip).into_iter())
                            .any(|pass| project.render_jobs_at(clip, pass).any(is_it))
                });
                is_heard.then_some(self)
            }
            Work::Effects(job) => {
                let segments = project.segments(job.passage.track).into_iter();
                let segment = { segments }.find(|it| it.through == job.segment.through)?;
                let passages = project.passages(job.passage.track).into_iter();
                let notes = |sound: &PassageSound| {
                    let pinned = matches!(
                        sound,
                        PassageSound::Notes {
                            fit: Fit::Pinned,
                            ..
                        }
                    );
                    notes_file(project, sound).map(|file| (file, pinned))
                };
                let input = notes(&job.passage.sound);
                // It may lie elsewhere.
                job.passage = { passages }.find(|passage| {
                    notes(&passage.sound) == input
                        && project.print_recipe(passage, &segment).as_ref() == Some(&job.recipe)
                })?;
                Some(self)
            }
        }
    }
}

fn notes_file(project: &Project, sound: &PassageSound) -> Option<FileHash> {
    match sound {
        PassageSound::Notes { version, .. } => project.version(*version).map(|v| v.file),
        _ => None,
    }
}

impl Render {
    /// `None` if it was deleted.
    fn new(project: &Project, work: Waiting) -> Option<Self> {
        let track = key_of(work.job.track());
        let part = |(place, slot): (usize, &SlotId)| {
            let slot = project.slot(*slot)?;
            Some(Part {
                track,
                place,
                device: slot.device.clone(),
                side_chain: slot.side_chain.is_some(),
                outputs: if place == 0 {
                    project.output_mask(slot.track)
                } else {
                    0
                },
                settings: slot.state,
                knobs: knobs_of(slot),
                tables: table_curves(slot, project),
                sounds: project.sounds(slot.id).collect(),
            })
        };
        // There is no room for more, also while it plays.
        let mut has_notes = false;
        let (parts, step): (Option<_>, _) = match &work.job {
            Work::Notes(job) => {
                let plan = plan(project, job)?;
                has_notes = plan.tracks.iter().any(|track| !track.notes.is_empty());
                let slots = job.slots.iter().take(MAX_SLOTS).enumerate();
                (
                    slots.map(part).collect(),
                    Step::Preparing(
                        plan,
                        job.cut.map_or(0, |cut| cut.0)..job.length,
                        Tail::Stopped,
                    ),
                )
            }
            Work::Effects(job) => {
                let slots = &job.segment.through[job.segment.before..];
                (
                    (PrintPlan::first_place(project, slots)..MAX_SLOTS)
                        .zip(slots)
                        .map(part)
                        .collect(),
                    Step::Reading(PrintPlan::needs(project, job)),
                )
            }
        };
        let mut parts: Vec<_> = parts?;
        if let Work::Effects(job) = &work.job {
            for id in project.detector_tracks(&job.segment) {
                let slots: Vec<_> = project.detector_effects(id).iter().map(|s| s.id).collect();
                let first = PrintPlan::first_place(project, &slots);
                for place_and_slot in (first..MAX_SLOTS).zip(&slots) {
                    let mut source = part(place_and_slot)?;
                    source.track = key_of(id);
                    parts.push(source);
                }
            }
        }
        Some(Self {
            bpm: match &work.job {
                Work::Notes(job) => job.tempo.bpm_at(0.),
                Work::Effects(job) => job.tempo.bpm_at(0.),
            },
            has_notes,
            ensemble: Ensemble::new(parts),
            step,
            work,
        })
    }

    fn go_on(&mut self, core: &Core, sounds: &Sounds) -> Result<Option<Written>, Problem> {
        self.step = match &mut self.step {
            Step::Reading(needs) => {
                if !sounds.files.is_settled(needs).map_err(failed)? {
                    return Ok(None);
                }
                let Work::Effects(job) = &self.work.job else {
                    return Err(Problem::Failed("There is nothing to read.".to_owned()));
                };
                // A local bounce may omit a missing layer. Publishing that
                // silence would keep it in the recipe even after the file arrives.
                for need in needs.iter() {
                    match sounds.files.state(need.file) {
                        crate::FileState::Ready => {}
                        crate::FileState::Damaged => {
                            let why = "One of its audio files is damaged.";
                            return Err(Problem::Failed(why.to_owned()));
                        }
                        crate::FileState::Unsupported(why) => {
                            return Err(Problem::Failed(why.to_owned()));
                        }
                        crate::FileState::Missing => return Err(Problem::Missing(need.file)),
                        _ => return Ok(None),
                    }
                }
                let found = PrintPlan::new(core.editor.project(), sounds, job);
                let print = found.ok_or_else(|| {
                    Problem::Failed("The audio in it could not be read.".to_owned())
                })?;
                Step::Preparing(print.plan, print.range, print.tail)
            }
            Step::Preparing(plan, range, tail) => {
                if !self.ensemble.prepare(core, &sounds.files)? {
                    return Ok(None);
                }
                let (plan, range, tail) = (std::mem::take(plan), range.clone(), *tail);
                let processors = self.ensemble.take_processors();
                Step::Rendering(Task::start(move |signals| {
                    let report = |progress| signals.report(progress);
                    render_offline_with(&plan, processors, range, tail, 0, SAMPLE_RATE, report)
                        .map_err(render_memory_error)
                }))
            }
            Step::Rendering(task) => {
                let Some(rendered) = task.poll() else {
                    return Ok(None);
                };
                let rendered = rendered.map_err(failed)?;
                if let Some(problem) = self.ensemble.problem(core, &sounds.slots) {
                    return Err(Problem::Failed(problem));
                }
                let store = core.store.clone();
                Step::Writing(Task::start(move |signals| {
                    keep(rendered.samples, rendered.outputs, &store, signals)
                }))
            }
            Step::Writing(task) => return task.poll().transpose().map_err(failed),
        };
        Ok(None)
    }
}

/// The regions that a track plays, whether they have a file or not, without those that
/// have got a new one since the user has asked.
fn again(project: &Project, track: TrackId, asked: &Asked) -> Vec<RenderJob> {
    project
        .clips()
        .filter(|clip| {
            clip.kind == TrackKind::Instrument && clip.sound_from == track && clip.pinned.is_none()
        })
        .flat_map(|clip| {
            project
                .render_passes(clip)
                .into_iter()
                .flat_map(move |pass| project.render_jobs_at(clip, pass))
        })
        .filter(|job| !asked.done.contains(&job.recipe.full))
        .collect()
}

/// Why these effects cannot be printed here, although they run: something that steers them does not.
/// Nothing of somebody else is among that: on a track with regions, all effects up to the last
/// plug-in are in files, and only Moss's own come behind them.
fn why_side_chains_lack(core: &Core, segment: &Segment) -> Option<SessionError> {
    let project = core.editor.project();
    let tracks = project.detector_tracks(segment).into_iter();
    let mut steering = tracks.flat_map(|track| project.detector_effects(track));
    steering.find_map(|slot| {
        let why_not_here =
            || why_not_here(core, slot.id).map(|it| SessionError::from(it).to_string());
        let why = unknown_in(slot, project).or_else(why_not_here)?;
        let (plugin, track) = (slot.device.name(), &project.track(slot.track)?.name);
        Some(format!("“{plugin}” on “{track}” does not run. {why}").into())
    })
}

fn runs_here(core: &Core, device: &Device) -> bool {
    match device {
        Device::Unknown => false,
        Device::MidiFx(_) => true,
        Device::Plugin(_) => !device.needs_update() && core.plugins.is_installed(device),
        Device::BuiltIn(effect) => effect_of(effect).is_some(),
        Device::Instrument { number, .. } => crate::Instrument::from_number(*number).is_some(),
    }
}

fn failed(error: SessionError) -> Problem {
    Problem::Failed(error.to_string())
}

/// The whole source on its own, before its fader.
fn plan(project: &Project, job: &RenderJob) -> Option<Plan> {
    let SourceKind::Midi { signature, .. } = project.source(job.source)?.kind else {
        return None;
    };
    let mut clip = (project.clips())
        .find(|clip| clip.source == job.source)?
        .clone();
    let from = job.cut.map_or(0, |(from, _)| from);
    (clip.start, clip.length, clip.repeats_until) = (from, job.length - from, job.length);
    (clip.source_start, clip.source_end) = (from, job.length);
    clip.looped = Loop::Off;
    let mut performance = project.performance_of([&clip]);
    let mut controls = Vec::new();
    for (&kind, &value) in &job.initial {
        if kind.is_parameter() {
            performance.parameters.insert(
                kind,
                moss_project_model::Curve::new(kind.motion(), [(from, value)])?,
            );
        } else {
            controls.push(moss_project_model::PlayControl {
                hold: Default::default(),
                tick: from,
                kind,
                amount: value as f32,
            });
        }
    }
    controls.append(&mut performance.controls);
    performance.controls = controls;
    if let Some(notes) = &job.midi_notes {
        performance.notes.clone_from(notes);
        if project
            .midi_chain(job.sound_from)
            .is_some_and(|c| c.has_arp())
        {
            performance
                .controls
                .retain(|c| c.kind != moss_project_model::ControlKind::Controller(64));
        }
    }
    let mut bars = Bars::default();
    bars.set(0, Some(signature));
    Some(Plan {
        tracks: vec![PlanTrack {
            key: key_of(job.sound_from),
            capture_outputs: project.output_mask(job.sound_from),
            is_instrument: true,
            gain: 1.0,
            notes: plan_notes(&performance),
            controls: plan_controls(&performance),
            automation: PlanAutomation {
                parameters: {
                    let slots = &job.slots;
                    let mut knobs: Vec<_> = region_parameters(project, job.sound_from, performance)
                        .filter_map(|(id, parameter, curve)| {
                            let slot = slots.iter().take(MAX_SLOTS).position(|s| *s == id)?;
                            Some(PlanParameter {
                                slot,
                                parameter,
                                curve,
                            })
                        })
                        .collect();
                    knobs.sort_by_key(|p| (p.slot, p.parameter));
                    knobs.into()
                },
                ..PlanAutomation::default()
            },
            ..PlanTrack::default()
        }],
        tempo: job.tempo.clone(),
        bars,
        master_gain: 1.0,
    })
}

/// Puts a render into the store. A file with 24 bits holds nothing above 0 dB, so
/// what is louder is turned down, and the gain says by how much.
fn keep(
    mut samples: Vec<f32>,
    mut outputs: Vec<(u8, Vec<f32>)>,
    store: &Store,
    signals: &Signals,
) -> Result<Written, SessionError> {
    let mut peak = silence_nonsense(&mut samples);
    for (_, pair) in &mut outputs {
        peak = peak.max(silence_nonsense(pair));
    }
    let gain = peak.max(1.0);
    let write = |samples: &mut [f32]| -> Result<FileHash, SessionError> {
        if gain > 1.0 {
            samples.iter_mut().for_each(|sample| *sample /= gain);
        }
        let file = TemporaryFile::new("wav");
        write_wav(file.path(), samples, SAMPLE_RATE, 2, Format::Pcm24)?;
        if !signals.report(1.0) {
            return Err(SessionError::say("It was cancelled."));
        }
        Ok(file_hash(store.put_file(file.path())?))
    };
    let outputs = outputs
        .into_iter()
        .map(|(pair, mut samples)| Ok((pair, write(&mut samples)?)))
        .collect::<Result<_, SessionError>>()?;
    Ok(Written {
        outputs,
        file: write(&mut samples)?,
        frames: samples.len() as u64 / 2,
        gain: f64::from(gain),
        is_silent: peak < INAUDIBLE,
    })
}

/// Some plugins give infinity or no number now and then, which no file can hold.
/// Returns the peak.
pub(super) fn silence_nonsense(samples: &mut [f32]) -> f32 {
    samples.iter_mut().fold(0.0, |peak: f32, sample| {
        if !sample.is_finite() {
            *sample = 0.0;
        }
        peak.max(sample.abs())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::{Rig, effect, instrument};
    use moss_project_model::{
        Automated, Bend, BuiltIn, ClipId, ClipTarget, ControlKind, Editor, NewControl, NewNote,
        TICKS_PER_WHOLE as BAR,
    };

    #[test]
    fn a_knob_waits_then_starts_the_nearest_regions_together() {
        let mut rig = Rig::new("Anna");
        let (track, slot) = rig.add_instrument("Keys");
        for bar in 0..16 {
            rig.edit(|e| {
                let clip = e.add_midi_clip(track, bar * BAR, BAR, "Verse")?;
                let source = e.project().clip(clip).unwrap().source;
                e.add_notes(
                    source,
                    &[moss_project_model::NewNote {
                        hold: Default::default(),
                        start: 0,
                        length: BAR,
                        key: 48 + bar as u8,
                        velocity: 100,
                    }],
                )
            })
            .unwrap();
        }
        rig.seek(12 * BAR);
        rig.until("the settings", |s| {
            s.project().slot(slot).unwrap().state.is_some()
                && !s.sounds.slots.is_unsaved(track)
                && s.playhead() as Ticks == 12 * BAR
        });
        let mut renders = Renders {
            is_shared: true,
            ..Default::default()
        };
        renders.look(&rig.core);
        assert_eq!(renders.queue.len(), 16);
        let now = Instant::now();
        renders.touched.insert(track, now);
        renders.start_next(&rig.core, &rig.sounds, now);
        assert!(renders.current.is_empty());
        renders.start_next(&rig.core, &rig.sounds, now + REST);
        renders.start_next(&rig.core, &rig.sounds, now + REST);
        assert_eq!(renders.current.len(), 2);
        for (i, render) in renders.current.iter().enumerate() {
            let Work::Notes(job) = &render.work.job else {
                panic!()
            };
            assert_eq!(job.start, (12 - i as Ticks) * BAR);
        }
        // Their files do not depend on where the regions lie.
        let clips = rig.project().clips_on(track);
        let moved = clips.map(|c| moss_project_model::ClipTarget {
            clip: c.id,
            track,
            start: c.start + BAR,
        });
        let moved: Vec<_> = moved.collect();
        rig.edit(|e| e.move_clips(&moved)).unwrap();
        let is_current = |render: &Render| render.work.is_current(rig.project());
        assert!(renders.current.iter().all(is_current));
        rig.edit(|e| e.set_slot_state(slot, FileHash([43; 32])))
            .unwrap();
        assert!(
            renders
                .current
                .iter()
                .all(|r| !r.work.is_current(rig.project()))
        );
    }

    #[test]
    fn a_render_starts_with_the_live_knob_and_expression_but_not_the_pedal() {
        let mut rig = Rig::new("Anna");
        let (track, slot) = rig.add_instrument("Organ");
        let first = rig.edit(|e| e.add_midi_clip(track, 0, BAR, "")).unwrap();
        let second = rig.edit(|e| e.add_midi_clip(track, BAR, BAR, "")).unwrap();
        let source = rig.project().clip(first).unwrap().source;
        let knob = Automated::Parameter(slot, 7);
        rig.edit(|e| e.add_points(knob, &[(1, 0.25), (BAR / 2, 0.75)]))
            .unwrap();
        let cc = |number| NewControl::new(0, ControlKind::Controller(number), 0.5);
        rig.edit(|e| e.add_controls(source, &[cc(11), cc(64)]))
            .unwrap();
        let project = rig.project();
        let job = project.render_job(project.clip(second).unwrap()).unwrap();
        let rendered = plan(project, &job).unwrap();
        let strip = &rendered.tracks[0];
        assert_eq!(strip.automation.parameters.len(), 1);
        let param = &strip.automation.parameters[0];
        assert_eq!((param.slot, param.parameter), (0, 7));
        assert_eq!(param.curve.points(), &[(0, 0.75, Bend::STRAIGHT)]);
        assert_eq!(strip.controls.len(), 1);
        assert_eq!(strip.controls[0].tick, 0);
        assert_eq!(
            strip.controls[0].kind,
            moss_audio_engine::NoteKind::Control {
                controller: 11,
                value: 0.5
            }
        );
        let work = Waiting {
            job: Work::Notes(job),
            name: String::new(),
            tracks: [track].into(),
        };
        assert!(work.is_current(project));
        rig.edit(|e| e.add_points(knob, &[(BAR - 1, 0.125)]))
            .unwrap();
        assert!(!work.is_current(rig.project()));
    }

    fn notes_through_effects(e: &mut Editor) -> (TrackId, ClipId, NewVersion) {
        let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        e.add_slot(track, Device::Plugin(instrument()), None, None)
            .unwrap();
        let gain = Device::BuiltIn(BuiltIn {
            effect: 0,
            name: "Gain".into(),
        });
        let gain = e.add_slot(track, gain, None, None).unwrap();
        e.add_points(Automated::Knob(gain, 0), &[(0, -6.0), (BAR, 0.0)])
            .unwrap();
        e.add_slot(track, Device::Plugin(effect()), None, None)
            .unwrap();
        let clip = e.add_midi_clip(track, 0, BAR, "Verse").unwrap();
        let source = e.project().clip(clip).unwrap().source;
        e.add_notes(
            source,
            &[NewNote {
                hold: Default::default(),
                start: 0,
                length: BAR,
                key: 60,
                velocity: 100,
            }],
        )
        .unwrap();
        let project = e.project();
        let notes = project.render_job(project.clip(clip).unwrap()).unwrap();
        let version = NewVersion {
            source,
            is_cut: false,
            slots: notes.slots,
            recipe: notes.recipe,
            file: FileHash([1; 32]),
            gain: 1.0,
            bpm: project.bpm(),
            beat_zero: 0,
            frames: 96_000,
            length: notes.length,
        };
        (track, clip, version)
    }

    #[test]
    fn a_print_in_progress_stops_when_the_file_of_its_notes_changes() {
        let mut rig = Rig::untitled("Anna");
        let e = &mut rig.core.editor;
        let (track, clip, mut version) = notes_through_effects(e);
        let first = e.publish_version(version.clone()).unwrap();
        let job = e
            .project()
            .print_jobs(e.me(), |_| true, |_| true, |_, _| false)
            .remove(0);
        let recipe = job.recipe;
        let work = Waiting {
            job: Work::Effects(job),
            name: String::new(),
            tracks: [track].into(),
        };
        assert!(work.is_current(e.project()));
        e.publish_version(version.clone()).unwrap();
        assert!(work.is_current(e.project()));

        let alias = e
            .copy_clips(
                &[ClipTarget {
                    clip,
                    track,
                    start: 0,
                }],
                true,
            )
            .unwrap()[0];
        e.pin_version(alias, Some(first)).unwrap();
        version.file = FileHash([2; 32]);
        e.publish_version(version).unwrap();
        let p = e.project();
        let passages = p.passages(track);
        assert_eq!(passages.len(), 2);
        let segment = &p.segments(track)[0];
        for passage in &passages {
            assert_eq!(p.print_recipe(passage, segment), Some(recipe));
        }
        assert!(!work.is_current(p));
    }

    #[test]
    fn a_print_for_a_pinned_version_does_not_take_the_place_of_its_replacement() {
        let mut rig = Rig::untitled("Ben");
        let e = &mut rig.core.editor;
        let (track, clip, mut version) = notes_through_effects(e);
        let first = e.publish_version(version.clone()).unwrap();
        e.pin_version(clip, Some(first)).unwrap();
        let mut renders = Renders {
            is_shared: true,
            ..Default::default()
        };
        renders.look(&rig.core);
        let work = renders.queue.pop().unwrap();
        let Work::Effects(job) = &work.job else {
            panic!()
        };
        let recipe = job.recipe;
        let e = &mut rig.core.editor;
        e.publish_print(&NewPrint {
            job: job.clone(),
            file: FileHash([3; 32]),
            gain: 1.0,
            bpm: version.bpm,
            frames: version.frames,
        })
        .unwrap();
        renders.current.extend(Render::new(e.project(), work));
        assert_eq!(renders.current.len(), 1);

        let alias = e
            .copy_clips(
                &[ClipTarget {
                    clip,
                    track,
                    start: 0,
                }],
                true,
            )
            .unwrap()[0];
        e.pin_version(alias, None).unwrap();
        version.file = FileHash([2; 32]);
        e.publish_version(version).unwrap();
        assert!(renders.current[0].work.is_current(e.project()));
        renders.look(&rig.core);
        let [work] = renders.queue.as_slice() else {
            panic!("the new input needs a print of its own")
        };
        let Work::Effects(job) = &work.job else {
            panic!()
        };
        assert_eq!(job.recipe, recipe);
        assert_eq!(job.passage.clips, [alias]);
    }

    #[test]
    fn replacing_a_notes_file_retries_its_failed_effect_print() {
        let mut rig = Rig::untitled("Ben");
        let (_, _, mut version) = notes_through_effects(&mut rig.core.editor);
        rig.core.editor.publish_version(version.clone()).unwrap();
        let mut renders = Renders {
            is_shared: true,
            ..Default::default()
        };
        renders.look(&rig.core);
        let failed = renders.queue.pop().unwrap();
        assert!(matches!(failed.job, Work::Effects(_)));
        let recipe = failed.job.recipe();
        renders.fail(
            failed.clone(),
            "The audio could not be read.",
            &mut rig.core,
        );
        renders.fail(failed, "The audio could not be read.", &mut rig.core);
        rig.core.editor.publish_version(version.clone()).unwrap();
        renders.look(&rig.core);
        assert!(renders.queue.is_empty());

        version.file = FileHash([2; 32]);
        rig.core.editor.publish_version(version).unwrap();
        renders.look(&rig.core);
        assert_eq!(renders.queue.len(), 1);
        assert_eq!(renders.queue[0].job.recipe(), recipe);
    }

    /// The others get the song from such a file. The region is longer than its notes.
    #[test]
    fn a_file_has_all_that_is_played_live_behind_the_notes() {
        use moss_project_model::MidiEffect::Arpeggiator;
        const LATCH: (u16, Option<f64>) = (3005, Some(1.0));
        for has_arpeggio in [false, true] {
            let mut rig = Rig::new("Anna");
            let (track, _) = rig.add_instrument("Organ");
            let clip = rig.edit(|e| {
                let clip = e.add_midi_clip(track, 0, BAR, "Verse")?;
                let source = e.project().clip(clip).unwrap().source;
                let note = moss_project_model::NewNote {
                    hold: Default::default(),
                    start: 0,
                    length: BAR / 2,
                    key: 60,
                    velocity: 100,
                };
                e.add_notes(source, &[note])?;
                let kinds = [(0, 64), (2 * BAR, 11)];
                let controls =
                    kinds.map(|(tick, n)| NewControl::new(tick, ControlKind::Controller(n), 0.5));
                e.add_controls(source, &controls)?;
                if has_arpeggio {
                    let slot = e.insert_midi_effect(track, Arpeggiator, None)?;
                    e.turn_knobs(slot, &[LATCH])?;
                }
                e.trim_right(&[(clip, 4 * BAR)])?;
                Ok(clip)
            });
            let project = rig.project();
            let clip = project.clip(clip.unwrap()).unwrap();
            let job = project.render_jobs_at(clip, 0).next().unwrap();
            assert_eq!((job.cut, job.length), (Some((0, 4 * BAR)), 4 * BAR));
            let rendered = plan(project, &job).unwrap();
            let live = project.performance(track);
            let notes = |notes: &[moss_audio_engine::PlanNote]| {
                notes
                    .iter()
                    .map(|n| (n.start, n.end, n.key))
                    .collect::<Vec<_>>()
            };
            let file = notes(&rendered.tracks[0].notes);
            assert_eq!(file, notes(&plan_notes(&live)));
            assert_eq!(file.last().unwrap().1 > 3 * BAR, has_arpeggio);
            // An arpeggio has taken the pedal for itself.
            let controls = rendered.tracks[0].controls.iter().map(|c| c.tick);
            let expected = match has_arpeggio {
                true => vec![2 * BAR],
                false => vec![0, 2 * BAR, 4 * BAR],
            };
            assert!(controls.eq(expected));
        }
    }
}
