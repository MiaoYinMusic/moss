//! Writes what is heard now into one file.

use std::time::{Duration, Instant};

use moss_engine::{Plan, Rendered, render_offline};
use moss_media::{Format, write_wav};
use moss_model::{Automated, Clip, Project, Ticks, TrackId};

use super::Sounds;
use super::api::Bounce;
use super::offline::{Ensemble, Problem};
use super::render::silence_nonsense;
use super::task::Task;
use crate::plan::{Need, Planner, RegionSound, region_sound};
use crate::state::{Core, Mix};
use crate::{Job, JobKind, SAMPLE_RATE, SessionError};

/// How long it waits for plugins that are still loading, such as right after
/// opening. Then it goes on without them, and says so.
const PATIENCE: Duration = Duration::from_secs(60);

pub(super) struct Bouncing {
    bounce: Bounce,
    since: Instant,
    step: Step,
    /// What the user should know about the result.
    remarks: Vec<String>,
}

enum Step {
    /// The last turns of knobs get into the project, plugins get ready.
    Settling,
    /// These are read from the disk.
    Reading(Vec<Need>),
    /// Copies of the plugins start.
    Preparing(Plan, Ensemble),
    Rendering(Ensemble, Task<Rendered>),
    /// Returns the peak.
    Writing(Task<f32>),
}

impl Bouncing {
    pub fn new(bounce: Bounce) -> Result<Self, SessionError> {
        let folder = bounce.path.parent().filter(|folder| folder.is_dir());
        if folder.is_none() || bounce.path.file_name().is_none() {
            return Err(SessionError::say(
                "The folder for the bounce does not exist. Choose another one.",
            ));
        }
        Ok(Self {
            bounce,
            since: Instant::now(),
            step: Step::Settling,
            remarks: Vec::new(),
        })
    }

    fn name(&self) -> String {
        let name = self.bounce.path.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }

    pub fn job(&self) -> Job {
        let fraction = match &self.step {
            Step::Rendering(_, task) => Some(0.95 * task.progress()),
            Step::Writing(_) => Some(0.95),
            _ => None,
        };
        Job {
            kind: JobKind::Bouncing,
            name: self.name(),
            fraction,
        }
    }

    /// Files to load before all others.
    pub fn needs(&self) -> &[Need] {
        match &self.step {
            Step::Reading(needs) => needs,
            _ => &[],
        }
    }

    /// Returns `None` when it is over.
    pub fn tick(mut self, core: &mut Core, sounds: &Sounds) -> Option<Self> {
        match self.go_on(core, sounds) {
            Ok(None) => Some(self),
            Ok(Some(peak)) => {
                core.notice(self.report(peak));
                None
            }
            Err(error) => {
                core.notice(format!("“{}” was not bounced. {error}", self.name()));
                None
            }
        }
    }

    fn go_on(&mut self, core: &Core, sounds: &Sounds) -> Result<Option<f32>, SessionError> {
        let (start, end) = self.bounce.range;
        // The old take is silent only for the person who sings the new one, and
        // nobody else knows about a fader that is still in a hand, or how loud this
        // computer plays.
        let mix = Mix {
            recorded: Default::default(),
            held: Default::default(),
            held_parameters: Default::default(),
            master_db: 0.0,
            ..core.mix.clone()
        };
        self.step = match &mut self.step {
            Step::Settling => {
                if !sounds.slots.is_settled() && self.since.elapsed() < PATIENCE {
                    return Ok(None);
                }
                let mut planner = Planner::for_bounce();
                planner.plan(core.editor.project(), sounds, &mix, None, false);
                let mut needs = planner.needs(start);
                needs.retain(|need| need.start < end && need.end > start);
                Step::Reading(needs)
            }
            Step::Reading(needs) => {
                if !sounds.files.is_settled(needs)? {
                    return Ok(None);
                }
                let project = core.editor.project();
                let mut planner = Planner::for_bounce();
                let plan = planner.plan(project, sounds, &mix, None, false);
                // The tempo or the version may have changed during a long stretch.
                *needs = planner.needs(start);
                needs.retain(|need| need.start < end && need.end > start);
                if !sounds.files.is_settled(needs)? {
                    return Ok(None);
                }
                self.remarks = remarks(core, sounds, &planner, (start, end));
                if end >= project.end() {
                    // A live plug-in dies away after the range. A file stops with it, so
                    // the range has to hold the tail that is in the file.
                    let clips = plan.tracks.iter().flat_map(|track| {
                        let prints = track.prints.iter().flat_map(|prints| &*prints.clips);
                        track.clips.iter().chain(prints)
                    });
                    // A sound that is cut fades a moment longer than its region.
                    let silent_from = clips.map(|clip| {
                        let moment = project
                            .tempo()
                            .after_frames(clip.end, 0.005 * SAMPLE_RATE)
                            .ceil() as Ticks;
                        let frames = project.tempo().frames_between(clip.start, clip.end);
                        let goes_on = clip.first_frame as f64 + frames;
                        let is_cut = goes_on + 1.0 < (clip.samples.len() / 2) as f64;
                        clip.end + if is_cut { moment } else { 0 }
                    });
                    self.bounce.range.1 = silent_from.max().map_or(end, |last| last.max(end));
                }
                let is_silent = |key| plan.tracks.iter().any(|t| t.key == key && t.muted);
                let mut parts = sounds.slots.parts();
                parts.retain(|part| !is_silent(part.track));
                Step::Preparing(plan, Ensemble::new(parts))
            }
            Step::Preparing(plan, ensemble) => {
                match ensemble.prepare(core) {
                    Ok(true) => {}
                    Ok(false) => return Ok(None),
                    Err(Problem::Failed(why)) => return Err(SessionError::Say(why)),
                    Err(Problem::Missing(_)) => {
                        return Err(SessionError::say(
                            "The settings of a plug-in have not arrived yet. Wait a moment, and \
                             bounce again.",
                        ));
                    }
                }
                let plan = std::mem::take(plan);
                let mut ensemble = std::mem::replace(ensemble, Ensemble::new(Vec::new()));
                let processors = ensemble.take_processors();
                let task = Task::start(move |signals| {
                    let report = |progress| signals.report(progress);
                    let range = start..end;
                    let sound = render_offline(&plan, processors, range, SAMPLE_RATE, report);
                    Ok(sound)
                });
                Step::Rendering(ensemble, task)
            }
            Step::Rendering(ensemble, task) => {
                let Some(rendered) = task.poll().transpose()? else {
                    return Ok(None);
                };
                if let Some(problem) = ensemble.problem() {
                    return Err(SessionError::Say(format!("{problem} Try again.")));
                }
                let (path, format) = (self.bounce.path.clone(), self.bounce.format);
                let mut samples = rendered.samples;
                Step::Writing(Task::start(move |signals| {
                    let peak = silence_nonsense(&mut samples);
                    if !signals.report(0.0) {
                        return Err(SessionError::say("It was cancelled."));
                    }
                    write_wav(path, &samples, SAMPLE_RATE, 2, format)?;
                    Ok(peak)
                }))
            }
            Step::Writing(task) => return task.poll().transpose(),
        };
        Ok(None)
    }

    fn report(&self, peak: f32) -> String {
        let mut report = format!("Bounced to “{}”.", self.name());
        if peak > 1.0 {
            let over = 20.0 * peak.log10();
            report += &format!(" It is too loud: {over:.1} dB over 0 dB.");
            report += match self.bounce.format {
                Format::Pcm24 => {
                    " The peaks are cut off. Turn Stereo Out down by that much, and bounce again."
                }
                // Nothing is lost, but nobody can play it like that.
                Format::Float32 => " The file keeps the peaks, but most players cut them off.",
            };
        }
        if peak == 0.0 {
            report += " There is no sound in it.";
        }
        for remark in &self.remarks {
            report += " ";
            report += remark;
        }
        report
    }
}

/// What is in the project and will be missing in the bounce.
fn remarks(
    core: &Core,
    sounds: &Sounds,
    planner: &Planner,
    (start, end): (i64, i64),
) -> Vec<String> {
    let project = core.editor.project();
    let is_heard = |track: TrackId| {
        let has_curve = project.heard_curve(Automated::Mute(track)).is_some();
        let is_muted = project.track(track).is_none_or(|track| track.muted);
        (!is_muted || has_curve) && !core.mix.solo.silences(track)
    };
    let is_heard_in_it = |clip: &&Clip| {
        is_heard(clip.track) && !clip.muted && clip.start < end && clip.repeats_until > start
    };
    let (mut missing, mut older, mut effects) = (Vec::new(), Vec::new(), Vec::new());
    for clip in project.clips().filter(is_heard_in_it) {
        let behind = planner.behind(clip);
        let silent = behind.into_iter().flat_map(|behind| &behind.missing);
        let silent = silent.filter_map(|slot| project.slot(*slot));
        effects.extend(silent.map(|slot| slot.device.name()));
        match region_sound(project, sounds, clip, behind) {
            RegionSound::NoSound | RegionSound::Loading => missing.push(&*clip.name),
            RegionSound::Older => older.push(&*clip.name),
            RegionSound::UpToDate | RegionSound::Pinned | RegionSound::WithoutEffects => {}
        }
    }
    effects.extend(silent_effects(project, sounds, is_heard));
    let remarks = [
        (missing, "Not in it, because the sound is missing here"),
        (
            older,
            "Not with the last edits, because their sound has not arrived",
        ),
        (effects, "Without these effects, which do not run here"),
    ];
    let remarks = remarks.into_iter().filter(|(names, _)| !names.is_empty());
    (remarks.map(|(names, text)| format!("{text}: {}.", list(names)))).collect()
}

/// Effects that are switched on, and neither run here nor are in the file of their
/// track. The planner knows about those that other people print.
fn silent_effects<'a>(
    project: &'a Project,
    sounds: &Sounds,
    is_heard: impl Fn(TrackId) -> bool,
) -> Vec<&'a str> {
    let mut names = Vec::new();
    for track in project.strips_in_order() {
        if !is_heard(track.id) {
            continue;
        }
        let in_file = match sounds.slots.plays_live(track.id) {
            true => Vec::new(),
            false => project.first_segment(track.id),
        };
        let segments = project.segments(track.id);
        let printed = segments.last().map_or(&[][..], |last| &last.through);
        let effects = project.slots(track.id).iter().filter(|slot| {
            !slot.bypassed
                && !printed.contains(&slot.id)
                && !slot.device.is_instrument()
                && !sounds.slots.is_playing(slot.id)
                && !in_file.iter().any(|other| other.id == slot.id)
        });
        names.extend(effects.map(|slot| slot.device.name()));
    }
    names
}

/// A few names, each once.
fn list(mut names: Vec<&str>) -> String {
    const MOST: usize = 5;
    names.sort_unstable();
    names.dedup();
    let more = names.len().saturating_sub(MOST);
    names.truncate(MOST);
    let names: Vec<_> = names.iter().map(|name| format!("“{name}”")).collect();
    match more {
        0 => names.join(", "),
        _ => format!("{} and {more} more", names.join(", ")),
    }
}
