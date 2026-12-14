//! Turns the notes of tracks whose instrument is here into files, for those who do
//! not have it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};

use moss_engine::{
    MAX_SLOTS, Plan, PlanAutomation, PlanParameter, PlanTrack, Rendered, render_offline,
};
use moss_media::{Format, Store, write_wav};
use moss_model::{
    Bars, Bpm, Device, EditError, FileHash, Loop, NewVersion, PersonId, Project, RenderJob, SlotId,
    SourceKind, TrackId, TrackKind,
};

use super::Surroundings;
use super::offline::{Ensemble, Part, Problem};
use super::slots::{Slots, WhyNot, why_not_here};
use super::task::{Signals, Task};
use super::temporary::TemporaryFile;
use crate::effects::{effect_of, knobs_of};
use crate::plan::{plan_controls, plan_notes, region_parameters};
use crate::state::{Core, file_hash, key_of};
use crate::{Job, JobKind, SAMPLE_RATE, SessionError};

/// A track is rendered once nobody has changed it for this long.
const REST: Duration = Duration::from_secs(1);

/// Nobody hears what stays below: -80 dB.
const INAUDIBLE: f32 = 1e-4;

type RecipeHash = [u8; 32];

#[derive(Default)]
pub(super) struct Renders {
    /// What is to be rendered. May be out of date until `look_at`.
    queue: Vec<Waiting>,
    /// When to compare the project with its versions again.
    look_at: Option<Instant>,
    /// When tracks were changed.
    touched: BTreeMap<TrackId, Instant>,
    current: Option<Render>,
    /// Tracks that the user wants to have rendered.
    asked: BTreeMap<TrackId, Asked>,
    /// How often these recipes did not work out.
    failures: HashMap<RecipeHash, u32>,
    /// Tracks whose plug-ins have rendered silence, as the user knows.
    silent: BTreeSet<TrackId>,
    /// Settings of others that are needed and not here yet.
    missing: BTreeMap<FileHash, RecipeHash>,
    is_shared: bool,
    online: BTreeSet<PersonId>,
}

/// How far a wish of the user is.
#[derive(Default)]
struct Asked {
    has_failed: bool,
    /// What has got a new file since.
    done: BTreeSet<RecipeHash>,
}

#[derive(Clone)]
struct Waiting {
    job: RenderJob,
    /// Of a region with these notes.
    name: String,
    /// Where such regions lie, and where their instrument is.
    tracks: BTreeSet<TrackId>,
}

struct Render {
    work: Waiting,
    bpm: Bpm,
    ensemble: Ensemble,
    step: Step,
    has_notes: bool,
}

enum Step {
    /// The plugins start meanwhile.
    Preparing(Plan),
    Rendering(Task<Rendered>),
    Writing(Task<Written>),
}

struct Written {
    file: FileHash,
    frames: u64,
    gain: f64,
    is_silent: bool,
}

impl Renders {
    /// `is_busy` says that something more urgent is being rendered.
    pub fn tick(&mut self, core: &mut Core, slots: &Slots, around: &Surroundings, is_busy: bool) {
        let now = Instant::now();
        self.look_around(core, around, now);
        if !self.is_shared && self.asked.is_empty() {
            (self.queue, self.current, self.look_at) = (Vec::new(), None, None);
            return;
        }
        if self.look_at.is_some_and(|at| now >= at) {
            self.look_at = None;
            self.look(core);
        }
        if let Some(render) = self.current.take() {
            self.go_on(render, core);
        } else if !is_busy {
            self.start_next(core, slots, now);
        }
        self.finish_asked(core);
    }

    /// Notes what has happened since the last tick.
    fn look_around(&mut self, core: &Core, around: &Surroundings, now: Instant) {
        let dirty = around.dirty;
        let project = core.editor.project();
        let is_new = (self.is_shared, &self.online) != (around.is_shared, around.online);
        if is_new {
            self.is_shared = around.is_shared;
            self.online.clone_from(around.online);
        }
        for file in around.arrived {
            self.missing.remove(file);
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
        if (dirty.time || !dirty.tracks.is_empty())
            && let Some(render) = &self.current
            && !render.work.is_current(project)
        {
            self.current = None;
        }
    }

    /// The file has to go into another store than the one it was meant for.
    pub fn store_changed(&mut self) {
        self.queue
            .extend(self.current.take().map(|render| render.work));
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
        for job in self.jobs_to_do(core) {
            let Some((name, tracks)) = regions.get(&(job.source, job.sound_from)) else {
                continue;
            };
            let current = self.current.iter_mut().map(|render| &mut render.work);
            let mut known = current.chain(&mut queue);
            if let Some(same) = known.find(|work| work.job.recipe == job.recipe) {
                // Copies sound the same.
                same.tracks.extend(tracks);
                continue;
            }
            let track = || project.track(job.sound_from).map(|track| &*track.name);
            let name = Some(*name).filter(|name| !name.is_empty()).or_else(track);
            queue.push(Waiting {
                name: name.unwrap_or_default().to_owned(),
                tracks: tracks.clone(),
                job,
            });
        }
        let has_failed = |work: &Waiting| self.failures.get(&work.job.recipe.full) >= Some(&2);
        queue.retain(|work| (self.is_shared || self.is_asked(work)) && !has_failed(work));
        self.queue = queue;
        // Nobody has to send what is not needed any more.
        let recipes: BTreeSet<_> = (self.queue.iter())
            .map(|work| work.job.recipe.full)
            .collect();
        self.missing.retain(|_, recipe| recipes.contains(recipe));
    }

    /// What the user has asked for, what the others need of mine, and what they need of
    /// those who are not there.
    fn jobs_to_do(&self, core: &Core) -> Vec<RenderJob> {
        let (project, me) = (core.editor.project(), core.editor.me());
        let is_installed = |device: &Device| match device {
            Device::Vst3(plugin) => core.plugins.is_installed(plugin),
            Device::BuiltIn(effect) => effect_of(effect).is_some(),
        };
        let has_same_version = |device: &Device| match device {
            Device::Vst3(plugin) => core.plugins.has_same_version(plugin),
            Device::BuiltIn(effect) => effect_of(effect).is_some(),
        };
        let is_online = |person| self.online.contains(&person);
        let asked = self.asked.iter();
        let mut jobs: Vec<_> = asked.flat_map(|(id, it)| again(project, *id, it)).collect();
        // My own plug-ins have been updated, and I know it. The sound of somebody else
        // must not change because they are away.
        jobs.extend(project.render_jobs(me, is_installed, |_| true));
        jobs.extend(project.render_jobs(me, has_same_version, is_online));
        jobs
    }

    fn is_asked(&self, work: &Waiting) -> bool {
        work.tracks
            .iter()
            .any(|track| self.asked.contains_key(track))
    }

    fn start_next(&mut self, core: &Core, slots: &Slots, now: Instant) {
        let touched_at = |work: &Waiting| {
            let touched = work
                .tracks
                .iter()
                .filter_map(|track| self.touched.get(track));
            touched.max().copied()
        };
        let can_start = |work: &&Waiting| {
            let is_waiting_for_settings =
                (self.missing.values()).any(|recipe| *recipe == work.job.recipe.full);
            let is_at_rest = touched_at(work).is_none_or(|at| now >= at + REST);
            !is_waiting_for_settings
                && (is_at_rest || self.is_asked(work))
                && !slots.is_unsaved(work.job.sound_from)
        };
        // What somebody has just worked on is what the others wait for. Otherwise the
        // beginning of the song comes first; of equal ones, `max_by_key` finds the last.
        let works = self.queue.iter().enumerate().rev();
        let next = (works.filter(|(_, work)| can_start(work)))
            .max_by_key(|(_, work)| touched_at(work))
            .map(|(index, _)| index);
        let Some(next) = next else { return };
        let work = self.queue.remove(next);
        let project = core.editor.project();
        if work.is_current(project) {
            self.current = Render::new(project, work);
        } else {
            // It has changed at this moment: see what it is now.
            self.look_at = Some(now);
        }
    }

    fn go_on(&mut self, mut render: Render, core: &mut Core) {
        let written = match render.go_on(core) {
            Ok(None) => return self.current = Some(render),
            Ok(Some(written)) => written,
            Err(Problem::Missing(_)) if !self.is_shared => {
                let why = "The settings of a plug-in are missing in the folder of the project.";
                return self.fail(render.work, why, core);
            }
            Err(Problem::Missing(settings)) => {
                let recipe = render.work.job.recipe.full;
                self.missing.insert(settings, recipe);
                // It is tried again when they have come.
                self.queue.push(render.work);
                return;
            }
            Err(Problem::Failed(why)) => return self.fail(render.work, &why, core),
        };
        self.mention_silence(&render, &written, core);
        let job = render.work.job;
        let version = NewVersion {
            source: job.source,
            slots: job.slots,
            recipe: job.recipe,
            file: written.file,
            gain: written.gain,
            bpm: render.bpm,
            beat_zero: 0,
            frames: written.frames,
            length: job.length,
        };
        let recipe = version.recipe.full;
        match core.editor.publish_version(version) {
            Ok(_) => (self.asked.values_mut()).for_each(|asked| _ = asked.done.insert(recipe)),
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
        let track = render.work.job.sound_from;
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

    /// What the user has asked for does not come.
    fn give_up(&mut self, tracks: &BTreeSet<TrackId>) {
        for (track, asked) in &mut self.asked {
            asked.has_failed |= tracks.contains(track);
        }
    }

    /// Tries it once more, and then gives up until something changes.
    fn fail(&mut self, work: Waiting, why: &str, core: &mut Core) {
        let failures = self.failures.entry(work.job.recipe.full).or_default();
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
        let is_done = |track: &TrackId| !open.contains(track);
        let done: Vec<_> = self.asked.keys().copied().filter(is_done).collect();
        for track in done {
            let asked = self.asked.remove(&track).unwrap_or_default();
            let name = core.editor.project().track(track).map(|t| t.name.clone());
            let Some(name) = name.filter(|_| !asked.has_failed) else {
                continue;
            };
            core.notice(match asked.done.is_empty() {
                true => format!("There are no regions on “{name}” that can be rendered."),
                false => format!("“{name}” is rendered."),
            });
        }
    }

    /// Renders a track now, also if nobody else needs it, or if there is a file
    /// already: some plugins sound different each time.
    pub fn ask(&mut self, core: &Core, track: TrackId) -> Result<(), SessionError> {
        let project = core.editor.project();
        let Some(found) = project.track(track) else {
            return Err(SessionError::say("This track has been deleted."));
        };
        let name = &found.name;
        if found.kind == TrackKind::Audio {
            return Err(SessionError::Say(format!(
                "“{name}” is an audio track, so everybody hears it already. Only software \
                 instrument tracks have to be rendered."
            )));
        }
        let slots = project.first_segment(track);
        if slots.is_empty() {
            return Err(SessionError::Say(format!(
                "“{name}” has no instrument that plays. Choose one, or switch it on, and render \
                 again."
            )));
        }
        for slot in slots {
            let why = why_not_here(core, slot.id);
            let is_away = slot.owner.is_none_or(|owner| !self.online.contains(&owner));
            let plugin = slot.device.vst3();
            // Somebody who is not there leaves it to whoever has the same plug-in.
            let can_stand_in =
                is_away && plugin.is_none_or(|plugin| core.plugins.has_same_version(plugin));
            if let Some(why) = why
                && !(matches!(why, WhyNot::SomebodyElses { .. }) && can_stand_in)
            {
                return Err(why.into());
            }
        }
        self.failures.clear();
        self.missing.clear();
        self.asked.insert(track, Asked::default());
        self.look_at = Some(Instant::now());
        Ok(())
    }

    #[cfg(test)]
    pub fn is_rendering(&self) -> bool {
        self.current.is_some()
    }

    /// Settings without which something cannot be rendered.
    pub fn missing(&self) -> impl Iterator<Item = FileHash> {
        self.missing.keys().copied()
    }

    pub fn jobs(&self, project: &Project) -> Vec<Job> {
        let current = self.current.iter().map(|render| {
            let fraction = match &render.step {
                Step::Preparing(_) => None,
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

impl Waiting {
    fn is_current(&self, project: &Project) -> bool {
        project.clips().any(|clip| {
            clip.source == self.job.source
                && clip.sound_from == self.job.sound_from
                && clip.pinned.is_none()
                && project.render_job(clip).as_ref() == Some(&self.job)
        })
    }
}

impl Render {
    /// `None` if it was deleted.
    fn new(project: &Project, work: Waiting) -> Option<Self> {
        let job = &work.job;
        let plan = plan(project, job)?;
        let part = |(place, slot): (usize, &SlotId)| {
            let slot = project.slot(*slot)?;
            Some(Part {
                track: key_of(job.sound_from),
                place,
                device: slot.device.clone(),
                settings: slot.state,
                knobs: knobs_of(slot),
            })
        };
        // There is no room for more, also while it plays.
        let slots = job.slots.iter().take(MAX_SLOTS);
        let parts: Option<_> = slots.enumerate().map(part).collect();
        Some(Self {
            bpm: plan.bpm,
            has_notes: plan.tracks.iter().any(|track| !track.notes.is_empty()),
            ensemble: Ensemble::new(parts?),
            step: Step::Preparing(plan),
            work,
        })
    }

    fn go_on(&mut self, core: &Core) -> Result<Option<Written>, Problem> {
        self.step = match &mut self.step {
            Step::Preparing(plan) => {
                if !self.ensemble.prepare(core)? {
                    return Ok(None);
                }
                let (plan, length) = (std::mem::take(plan), self.work.job.length);
                let processors = self.ensemble.take_processors();
                Step::Rendering(Task::start(move |signals| {
                    let report = |progress| signals.report(progress);
                    let range = 0..length;
                    let sound = render_offline(&plan, processors, range, SAMPLE_RATE, report);
                    Ok(sound)
                }))
            }
            Step::Rendering(task) => {
                let Some(rendered) = task.poll() else {
                    return Ok(None);
                };
                let rendered = rendered.map_err(failed)?;
                if let Some(problem) = self.ensemble.problem() {
                    return Err(Problem::Failed(problem));
                }
                let store = core.store.clone();
                Step::Writing(Task::start(move |signals| {
                    keep(rendered.samples, &store, signals)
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
        .filter_map(|clip| project.render_job(clip))
        .filter(|job| !asked.done.contains(&job.recipe.full))
        .collect()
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
    (clip.start, clip.length, clip.repeats_until) = (0, job.length, job.length);
    (clip.source_start, clip.source_end) = (0, job.length);
    clip.looped = Loop::Off;
    let mut performance = project.performance_of([&clip]);
    let mut controls = Vec::new();
    for (&kind, &value) in &job.initial {
        if matches!(kind, moss_model::ControlKind::Parameter { .. }) {
            performance
                .parameters
                .insert(kind, moss_model::Curve::new(kind.motion(), [(0, value)])?);
        } else {
            controls.push(moss_model::PlayControl {
                tick: 0,
                kind,
                amount: value as f32,
            });
        }
    }
    controls.append(&mut performance.controls);
    performance.controls = controls;
    let mut bars = Bars::default();
    bars.set(0, Some(signature));
    Some(Plan {
        tracks: vec![PlanTrack {
            key: key_of(job.sound_from),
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
        bpm: project.bpm(),
        bars,
        master_gain: 1.0,
    })
}

/// Puts a render into the store. A file with 24 bits holds nothing above 0 dB, so
/// what is louder is turned down, and the gain says by how much.
fn keep(mut samples: Vec<f32>, store: &Store, signals: &Signals) -> Result<Written, SessionError> {
    let peak = silence_nonsense(&mut samples);
    let gain = peak.max(1.0);
    if gain > 1.0 {
        samples.iter_mut().for_each(|sample| *sample /= gain);
    }
    let file = TemporaryFile::new("wav");
    write_wav(file.path(), &samples, SAMPLE_RATE, 2, Format::Pcm24)?;
    if !signals.report(1.0) {
        return Err(SessionError::say("It was cancelled."));
    }
    Ok(Written {
        file: file_hash(store.put_file(file.path())?),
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
    use crate::support::Rig;
    use moss_model::{Automated, ControlKind, NewControl, TICKS_PER_WHOLE as BAR};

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
        let cc = |number| NewControl {
            tick: 0,
            kind: ControlKind::Controller(number),
            amount: 0.5,
        };
        rig.edit(|e| e.add_controls(source, &[cc(11), cc(64)]))
            .unwrap();
        let project = rig.project();
        let job = project.render_job(project.clip(second).unwrap()).unwrap();
        let rendered = plan(project, &job).unwrap();
        let strip = &rendered.tracks[0];
        assert_eq!(strip.automation.parameters.len(), 1);
        let param = &strip.automation.parameters[0];
        assert_eq!((param.slot, param.parameter), (0, 7));
        assert_eq!(param.curve.points(), &[(0, 0.75)]);
        assert_eq!(strip.controls.len(), 1);
        assert_eq!(strip.controls[0].tick, 0);
        assert_eq!(
            strip.controls[0].kind,
            moss_engine::NoteKind::Control {
                controller: 11,
                value: 0.5
            }
        );
        let work = Waiting {
            job,
            name: String::new(),
            tracks: [track].into(),
        };
        assert!(work.is_current(project));
        rig.edit(|e| e.add_points(knob, &[(BAR - 1, 0.125)]))
            .unwrap();
        assert!(!work.is_current(rig.project()));
    }
}
