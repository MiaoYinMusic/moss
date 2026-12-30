//! One offline render at a time. Keep completed files private until the
//! session accepts the whole job, so cancellation cannot publish late work.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use moss_audio_engine::{FRAME_EPSILON, Plan, Rendered, SILENCE, Tail, render_offline_with};
use moss_media_files::{Format, write_wav};
use moss_project_model::{
    FreezeKey, LONGEST_TAIL_SECONDS, NewRecording, Ticks, TrackId, project_file,
};

use super::bounce_in_place;
use super::bounce_plan::{Report, Snapshot};
use super::offline_plugins::{Ensemble, Problem};
use super::true_peak::TruePeak;
use super::{BounceResult, JobId, Late, Normalize, Purpose, Request, file_key};
use crate::playback_plan::Need;
use crate::sharing::Sharing;
use crate::sounds::Sounds;
use crate::sounds::background_task::Task;
use crate::sounds::freeze;
use crate::sounds::shared_renders::silence_nonsense;
use crate::sounds::temporary_file::TemporaryFile;
use crate::state::{Core, file_hash};
use crate::{Job, JobKind, SAMPLE_RATE, SessionError};

const PATIENCE: Duration = Duration::from_secs(60);

/// -60 dB. What a stem has above it is not cut off where the mix ends.
const STEM_END: f32 = 1e-3;

pub(in crate::sounds) struct Bouncing {
    pub id: JobId,
    request: Request,
    snapshot: Snapshot,
    since: Instant,
    step: Step,
    done: usize,
    written: Vec<Written>,
    stem_samples: Option<usize>,
    result: BounceResult,
    // Dropping a completed or cancelled job removes its reminder.
    reminder: Option<TemporaryFile>,
    folder: Option<Arc<PrivateFolder>>,
}

// The writer may outlive cancellation. Only the last owner, after all
// temporary files are gone, tries to remove the new directory.
struct PrivateFolder(PathBuf);
impl Drop for PrivateFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

impl crate::Session {
    /// Only for a newly created directory dedicated to this job.
    pub fn remove_empty_render_folder(&mut self, id: JobId, folder: PathBuf) {
        if let Some(job) = self.sounds.bouncing.iter_mut().find(|b| b.id == id)
            && job
                .request
                .pieces
                .iter()
                .filter(|p| !job.request.is_reference(p))
                .all(|p| p.path.as_deref().and_then(Path::parent) == Some(&folder))
        {
            job.folder = Some(Arc::new(PrivateFolder(folder)));
        }
    }
}

enum Step {
    Settling,
    Reading(Vec<Need>),
    Preparing(Plan, Ensemble, Ticks),
    Rendering(Ensemble, Task<Rendered>),
    Writing(Task<Written>),
    /// Only for a freeze. The file is complete. Does it still sound like the track?
    Checking,
}

pub(in crate::sounds) struct Written {
    file: TemporaryFile,
    pub recording: Option<NewRecording>,
    pub peak: f32,
    hits: Vec<u64>,
    /// Only for a freeze, which plays it at once.
    samples: Option<Arc<[f32]>>,
    _folder: Option<Arc<PrivateFolder>>,
}

/// Made if it is not there.
fn freeze_folder(core: &Core) -> Result<PathBuf, SessionError> {
    let folder = core
        .freeze_folder()
        .ok_or_else(|| SessionError::say("Save the project first."))?;
    freeze::make(&folder)
        .map_err(|e| SessionError::Io("Moss cannot write into the folder of the project", e))?;
    Ok(folder)
}

fn not_written(error: SessionError) -> SessionError {
    SessionError::Say(format!(
        "{error} Check the free space on the disk, then freeze the track again."
    ))
}

const REMINDER: &str = "MOSSBOUNCE1\n";

// Keep only a display name. A project from another computer must never
// instruct us to resume a write to an arbitrary destination on this one.
fn reminder(core: &Core, request: &Request) -> Option<TemporaryFile> {
    if matches!(request.purpose, Purpose::Measure(_)) {
        return None;
    }
    let folder = core.unfinished_folder()?;
    let name = request.pieces.first()?.output_name();
    // A read-only project can still be bounced to a writable destination.
    project_file::directory(&folder).ok()?;
    let file = TemporaryFile::with_extension(&folder.join("job"), "bounce").ok()?;
    let name: String = name.chars().filter(|c| !c.is_control()).take(255).collect();
    project_file::write(file.path(), format!("{REMINDER}{name}")).ok()?;
    Some(file)
}

pub(in crate::sounds) fn report_interrupted(core: &mut Core) {
    let Some(folder) = core.unfinished_folder() else {
        return;
    };
    if project_file::check_directory(&folder).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !entry.file_name().as_encoded_bytes().starts_with(b".moss-")
            || path.extension().is_none_or(|ext| ext != "bounce")
            || !entry
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= 2048)
        {
            continue;
        }
        let Ok(text) = project_file::open(&path).and_then(std::io::read_to_string) else {
            continue;
        };
        let Some(name) = text.strip_prefix(REMINDER) else {
            continue;
        };
        core.notice(match name.trim().is_empty() {
            true => "Rendering “the project” was interrupted. Check the result before starting it \
                     again."
                .to_owned(),
            false => format!(
                "Rendering “{name}” was interrupted. Check the result before starting it again."
            ),
        });
        let _ = fs::remove_file(path);
    }
}

/// Up to version 0.2.3 a measurement went through files, in a folder with the number of
/// the process. A crash has left them there. Only for who has the lock of the project.
pub(crate) fn remove_old_measurements(project: &Path) {
    let files_in = |folder: &Path| fs::read_dir(folder).into_iter().flatten().flatten();
    for folder in files_in(project) {
        let name = folder.file_name();
        let number = name.to_str().and_then(|n| n.strip_prefix("moss-measure-"));
        let is_ours = number.is_some_and(|n| n.split(' ').all(|n| n.parse::<u32>().is_ok()));
        // Neither of the two follows a link.
        if !is_ours || !folder.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        for file in files_in(&folder.path()) {
            let path = file.path();
            if path.extension().is_some_and(|e| e == "wav" || e == "part") {
                let _ = fs::remove_file(path);
            }
        }
        // Stays if there is anything else in it.
        let _ = fs::remove_dir(folder.path());
    }
}

impl Bouncing {
    pub fn new(id: JobId, core: &Core, sounds: &Sounds, mut request: Request) -> Self {
        let mut snapshot = Snapshot::new(
            core,
            sounds,
            !matches!(request.purpose, Purpose::Export)
                && request.pieces.iter().any(|p| p.tracks.is_empty()),
            matches!(request.purpose, Purpose::Place(..) | Purpose::Sample(..)),
        );
        // A measurement changes nothing, and has its remarks.
        if matches!(request.purpose, Purpose::Measure(_)) {
            snapshot.late = Late::GoOn;
        }
        // What is left of a sound after ten seconds does not move a meter.
        let tail = match request.purpose {
            Purpose::Measure(_) => 10.,
            _ => LONGEST_TAIL_SECONDS,
        };
        for piece in &mut request.pieces {
            piece.prepare_lead(&snapshot.project, request.render, tail);
            // A freeze knows that by itself, and a meter does not look behind the end.
            let has_tail = request.render.include_tail && !request.render.bypass_effects;
            if !matches!(request.purpose, Purpose::Freeze(_) | Purpose::Measure(_))
                && has_tail
                && snapshot.rings_out(piece)
            {
                piece.play_on_while_held(&snapshot.project);
            }
        }
        if request.is_reference(&request.pieces[0]) {
            // All stems must start on the same sample, even mid-song, and die away in the same way.
            let (start, until) = (
                request.pieces[0].lead.start,
                request.pieces[0].lead.plays_on_to,
            );
            for stem in &mut request.pieces {
                (stem.lead.start, stem.lead.plays_on_to) = (start, until);
            }
        }
        Self {
            id,
            reminder: reminder(core, &request),
            folder: None,
            request,
            snapshot,
            since: Instant::now(),
            step: Step::Settling,
            done: 0,
            written: Vec::new(),
            stem_samples: None,
            result: BounceResult::default(),
        }
    }

    /// Save As can finish while the worker is still adding a recording
    /// to the original store. Restart from the same snapshot in the new one.
    pub fn store_changed(&mut self, core: &Core) {
        self.reminder = reminder(core, &self.request);
        if let Purpose::Freeze(freeze) = &mut self.request.purpose {
            freeze.start_again();
        }
        if matches!(
            self.request.purpose,
            Purpose::Place(..) | Purpose::Sample(..) | Purpose::Freeze(_)
        ) {
            self.done = 0;
            self.written.clear();
            self.result = BounceResult::default();
            self.step = Step::Settling;
        }
    }

    /// Pick up the last requested state even while another export is running.
    pub fn settled(&mut self, core: &Core) {
        self.snapshot.settle(core);
    }

    /// The track that gets a file, if this is a freeze.
    pub fn freezes(&self) -> Option<TrackId> {
        match &self.request.purpose {
            Purpose::Freeze(freeze) => Some(freeze.track),
            _ => None,
        }
    }

    /// What a finished freeze has made of its track.
    pub fn take_frozen(&mut self) -> Option<(TrackId, FreezeKey, Arc<[f32]>)> {
        let Purpose::Freeze(freeze) = &self.request.purpose else {
            return None;
        };
        Some((freeze.track, freeze.key?, self.written.pop()?.samples?))
    }

    /// The track whose plug-ins have to tell their settings now.
    pub fn asks_for_settings(&mut self, is_recording: bool) -> Option<TrackId> {
        match &mut self.request.purpose {
            Purpose::Freeze(freeze) if matches!(self.step, Step::Settling | Step::Checking) => {
                freeze.asks(is_recording).then_some(freeze.track)
            }
            _ => None,
        }
    }

    pub fn late(&mut self) -> &mut Late {
        &mut self.snapshot.late
    }

    pub fn reserved(&self, path: &Path) -> bool {
        let key = file_key(path);
        self.request
            .pieces
            .iter()
            .filter_map(|p| p.path.as_deref())
            .any(|p| file_key(p) == key)
    }

    pub fn job(&self) -> Job {
        let fraction = match &self.step {
            Step::Rendering(_, task) => Some(0.95 * task.progress()),
            Step::Writing(_) | Step::Checking => Some(0.95),
            _ if self.done > 0 || self.stem_samples.is_some() => Some(0.0),
            _ => None,
        };
        let done = self.done;
        let pieces = &self.request.pieces;
        let reference = self.is_measuring_the_end();
        let measured = usize::from(self.stem_samples.is_some());
        Job {
            kind: match self.freezes() {
                Some(_) => JobKind::Freezing,
                None => JobKind::Bouncing,
            },
            name: pieces[done + usize::from(reference)].name.clone(),
            fraction: fraction
                .map(|f| ((done + measured) as f32 + f) / (pieces.len() + measured) as f32),
        }
    }

    fn is_measuring_the_end(&self) -> bool {
        let piece = self.request.pieces.get(self.done);
        piece.is_some_and(|piece| self.request.is_reference(piece))
    }

    pub fn needs(&self) -> &[Need] {
        match &self.step {
            Step::Reading(needs) => needs,
            _ => &[],
        }
    }

    pub fn tick(
        &mut self,
        core: &mut Core,
        sounds: &Sounds,
        sharing: &Sharing,
    ) -> Option<Result<BounceResult, String>> {
        match self.go_on(core, sounds, sharing) {
            Ok(false) => None,
            // Another track of the mix is not ready or has failed. It is not in these
            // files, so each of them then ends with its own tail.
            Err(_) if self.is_measuring_the_end() => {
                self.begin_stems(sounds);
                None
            }
            Ok(true) => {
                let text = match self.request.purpose {
                    Purpose::Measure(_) => return Some(Ok(std::mem::take(&mut self.result))),
                    Purpose::Mix => self.report(self.written[0].peak),
                    Purpose::Export => {
                        let mut remarks = vec![match self.done {
                            1 => {
                                let name = self.result.files[0].file_name().unwrap_or_default();
                                format!("Exported “{}”.", name.to_string_lossy())
                            }
                            count => format!("Exported {count} audio files."),
                        }];
                        remarks.extend_from_slice(&self.result.remarks);
                        for &(id, blocked, reason) in &self.result.absent {
                            let name = |id| {
                                self.snapshot
                                    .project
                                    .track(id)
                                    .map_or("Track", |t| t.name.as_str())
                            };
                            remarks.push(format!(
                                "“{}” exported alone. Absent from the mix ({}: {reason}).",
                                name(id),
                                name(blocked)
                            ));
                        }
                        remarks.join(" ")
                    }
                    Purpose::Sample(..) => self.with_remarks("Loaded into Sampler."),
                    Purpose::Place(..) => self.with_remarks("Bounced in place."),
                    Purpose::Freeze(_) => self.result.remarks.join(" "),
                };
                if !text.is_empty() {
                    core.notice(text);
                }
                Some(Ok(std::mem::take(&mut self.result)))
            }
            Err(error) => {
                let text = self.failure(error);
                // Nothing has failed for the user. Whoever measures gets the reason.
                if !matches!(self.request.purpose, Purpose::Measure(_)) {
                    core.notice(&text);
                }
                Some(Err(text))
            }
        }
    }

    /// Drops the mix in front of the stems, see [`Request::is_reference`].
    fn begin_stems(&mut self, sounds: &Sounds) {
        self.request.pieces.remove(0);
        let first = &self.request.pieces[0];
        let needs = self.snapshot.needs(sounds, first, self.request.render);
        self.step = Step::Reading(needs);
    }

    fn failure(&self, error: SessionError) -> String {
        if matches!(self.request.purpose, Purpose::Sample(..)) {
            let name = &self.request.pieces[0].name;
            return format!("“{name}” was not converted. {error}");
        }
        if matches!(self.request.purpose, Purpose::Freeze(_)) {
            let name = &self.request.pieces[0].name;
            return format!("“{name}” was not frozen. {error}");
        }
        let export = matches!(self.request.purpose, Purpose::Export);
        let text = match self.request.pieces.get(self.done) {
            Some(piece) if matches!(self.request.purpose, Purpose::Measure(_)) => {
                return format!("“{}” was not measured. {error}", piece.name);
            }
            Some(piece) if export => format!("“{}” was not exported.", piece.output_name()),
            Some(piece) => format!("“{}” was not bounced.", piece.name),
            None if export => "The export could not be finished.".into(),
            None => "The bounce could not be finished.".into(),
        };
        if self.request.pieces.len() == 1 {
            return format!("{text} {error}");
        }
        let left = match self.request.purpose {
            Purpose::Export if self.result.files.is_empty() => "No files were exported.",
            Purpose::Export => "Some files remain in the folder.",
            _ => "Nothing was changed.",
        };
        format!("{text} {left} {error}")
    }

    fn go_on(
        &mut self,
        core: &mut Core,
        sounds: &Sounds,
        sharing: &Sharing,
    ) -> Result<bool, SessionError> {
        if matches!(self.step, Step::Settling | Step::Checking)
            && let Purpose::Freeze(freeze) = &mut self.request.purpose
        {
            if !freeze.is_settled(core, sounds)? {
                return Ok(false);
            }
            if let Step::Checking = self.step {
                freeze.check(core)?;
                return self.advance(core, sounds);
            }
            self.request.pieces = vec![freeze.begin(core)?];
            // The one from the order has older settings.
            self.snapshot = Snapshot::new(core, sounds, false, false);
            // It is to be a new one. Another frozen track steers this one with its file.
            self.snapshot.frozen.remove(&freeze.track);
            self.snapshot.late = Late::Refuse("");
        }
        let piece = &self.request.pieces[self.done];
        let options = self.request.render;
        self.step = match &mut self.step {
            Step::Checking => return Ok(false),
            Step::Settling => {
                if !matches!(self.request.purpose, Purpose::Freeze(_)) {
                    let is_ready = sounds.slots.is_settled()
                        && !sounds.frozen.is_reading(core.editor.project());
                    if !is_ready && self.since.elapsed() < PATIENCE {
                        return Ok(false);
                    }
                    self.snapshot.take_files(sounds);
                }
                self.snapshot.settle(core);
                self.snapshot.skip_unavailable(core, sounds);
                Step::Reading(self.snapshot.needs(sounds, piece, options))
            }
            Step::Reading(needs) => {
                if !sounds.files.is_settled(needs)? {
                    return Ok(false);
                }
                // Loading a print can change which fallback files are needed.
                *needs = self.snapshot.needs(sounds, piece, options);
                if !sounds.files.is_settled(needs)? {
                    return Ok(false);
                }
                let measuring = matches!(self.request.purpose, Purpose::Measure(_));
                let mut remarks = Vec::new();
                if piece.lead.limited {
                    remarks.push("The 60-second lead-in cut off an earlier attack. Render from an earlier position for the full sound.".into());
                }
                let (plan, parts, end) = self.snapshot.plan(
                    sounds,
                    piece,
                    options,
                    &mut remarks,
                    !measuring && self.request.pieces.len() > 1,
                    Report {
                        needs_files: matches!(
                            self.request.purpose,
                            Purpose::Sample(..) | Purpose::Freeze(_)
                        ),
                        measured: measuring.then_some(&mut self.result.track_remarks),
                        editor: &core.editor,
                        sharing,
                    },
                )?;
                if self.request.is_reference(piece) {
                    remarks.clear();
                }
                if let Purpose::Freeze(freeze) = &self.request.purpose
                    && let Some(why) = self.snapshot.lacks(freeze.track, &remarks)
                {
                    return Err(SessionError::Say(why));
                }
                if measuring {
                    let track = piece
                        .tracks
                        .first()
                        .copied()
                        .unwrap_or(moss_project_model::TrackId::OUTPUT);
                    self.result
                        .track_remarks
                        .extend(remarks.into_iter().map(|text| (track, text)));
                } else {
                    self.result.remarks.extend(remarks);
                }
                Step::Preparing(plan, Ensemble::new(parts), end)
            }
            Step::Preparing(plan, ensemble, end) => {
                match ensemble.prepare(core, &sounds.files) {
                    Ok(true) => {}
                    Ok(false) => return Ok(false),
                    Err(Problem::Failed(why)) => return Err(SessionError::Say(why)),
                    Err(Problem::Missing(_)) => {
                        return Err(SessionError::say(
                            "The settings of a plug-in have not arrived yet. Wait a moment and try again.",
                        ));
                    }
                }
                let meter = if let Purpose::Measure(prepare) = &mut self.request.purpose {
                    let analysis = |file| {
                        sounds
                            .analysis(file)
                            .ok_or_else(|| sounds.with_progress(sharing, file))
                    };
                    let Some(meter) =
                        prepare(&core.editor, &analysis).map_err(SessionError::Say)?
                    else {
                        return Ok(false);
                    };
                    Some(meter)
                } else {
                    None
                };
                let plan = std::mem::take(plan);
                let mut ensemble = std::mem::replace(ensemble, Ensemble::new(Vec::new()));
                let processors = ensemble.take_processors();
                let range = piece.lead.start..*end;
                let tempo = self.snapshot.project.tempo();
                let length = tempo.frames_between(piece.range.0, *end).round() as usize;
                // The frame in which the engine starts a region at this tick.
                let lead = tempo.frames_between(piece.lead.start, piece.range.0);
                let lead = (lead + FRAME_EPSILON).floor() as usize;
                let tail = match self.request.purpose {
                    Purpose::Freeze(_) => Tail::Playing {
                        may_return: piece.lead.plays_on_to.is_some(),
                    },
                    _ if piece.lead.plays_on_to.is_some() => Tail::Playing { may_return: false },
                    _ => Tail::Stopped,
                };
                let task = Task::start(move |signals| {
                    let share = if meter.is_some() { 0.8 } else { 1.0 };
                    let go_on = |progress| signals.report(share * progress);
                    let mut rendered =
                        render_offline_with(&plan, processors, range, tail, SAMPLE_RATE, go_on);
                    if !rendered.is_cancelled {
                        if let Some(meter) = meter {
                            rendered.samples.truncate(2 * rendered.tail_start);
                            silence_nonsense(&mut rendered.samples);
                            meter(&rendered.samples, lead, &|p| {
                                signals.report(share + 0.2 * p)
                            })
                            .map_err(SessionError::Say)?;
                            // Release the buffer here, before the next strip starts.
                            rendered.samples = Vec::new();
                        } else {
                            rendered.samples.drain(..2 * lead);
                            rendered.tail_start = length;
                        }
                    }
                    Ok(rendered)
                });
                Step::Rendering(ensemble, task)
            }
            Step::Rendering(ensemble, task) => {
                let Some(rendered) = task.poll().transpose()? else {
                    return Ok(false);
                };
                if let Some(problem) = ensemble.problem(core, &sounds.slots) {
                    return Err(SessionError::Say(format!(
                        "{problem} Try again. If that does not help, bypass the plug-in."
                    )));
                }
                if let Some(gap) = ensemble.gap() {
                    if let Purpose::Freeze(_) = self.request.purpose {
                        return Err(SessionError::Say(format!(
                            "{gap}. Try again. If that does not help, bypass the plug-in."
                        )));
                    }
                    let remark = format!("{gap}, so there can be a gap in it.");
                    // Several files can go through the same plug-in.
                    if !self.result.remarks.contains(&remark) {
                        self.result.remarks.push(remark);
                    }
                }
                if matches!(self.request.purpose, Purpose::Measure(_)) {
                    return self.advance(core, sounds);
                }
                let mut path = piece.path.clone();
                if matches!(self.request.purpose, Purpose::Freeze(_)) {
                    let folder = freeze_folder(core)?;
                    path = Some(folder.join("unnamed"));
                }
                let format = self.request.format;
                let store = core.store.clone();
                let bpm = self.snapshot.project.tempo().bpm_at(piece.range.0 as f64);
                let hits = matches!(
                    self.request.purpose,
                    Purpose::Sample(_, Some(crate::sounds::SliceAt::Hits), ..)
                );
                let mut samples = rendered.samples;
                let is_freeze = matches!(self.request.purpose, Purpose::Freeze(_));
                if !is_freeze && !self.snapshot.frozen.is_empty() {
                    // The file of a frozen track has all that rings on, also if the mix
                    // fades out. The plug-ins would have ended with the last sound.
                    let tempo = self.snapshot.project.tempo();
                    let (start, end) = piece.range;
                    let length = tempo.frames_between(start, end).round() as usize;
                    if let Some(tail) = samples.get(2 * length..) {
                        let length = length + frames_above(SILENCE, tail);
                        samples.truncate(2 * length);
                    }
                }
                if self.request.is_reference(piece) {
                    self.stem_samples = Some(samples.len());
                    self.begin_stems(sounds);
                    return Ok(false);
                }
                if let Some(length) = self.stem_samples {
                    // A muted strip, or a fade on Stereo Out, can end the mix earlier.
                    let heard = 2 * frames_above(STEM_END, &samples);
                    samples.resize(length.max(heard), 0.);
                } else if !options.include_tail {
                    samples.truncate(2 * rendered.tail_start);
                }
                let folder = self.folder.clone();
                Step::Writing(Task::start(move |signals| {
                    let peak = normalize(&mut samples, options.normalize);
                    if !signals.report(0.0) {
                        return Err(SessionError::say("It was cancelled."));
                    }
                    let file = match &path {
                        Some(path) => TemporaryFile::beside(path)
                            .map_err(|e| SessionError::Io("Choose a writable folder", e))?,
                        None => TemporaryFile::new("wav"),
                    };
                    write_wav(file.path(), &samples, SAMPLE_RATE, 2, format)?;
                    let recording = if path.is_none() {
                        Some(NewRecording {
                            file: file_hash(store.put_file(file.path())?),
                            frames: (samples.len() / 2) as u64,
                            beat_zero: 0,
                            bpm: Some(bpm),
                            follow_tempo: true,
                        })
                    } else {
                        None
                    };
                    let hits = if hits {
                        moss_time_stretch::transients(&samples, |p| signals.report(p))
                            .unwrap_or_default()
                            .into_iter()
                            .map(|h| h.frame)
                            .collect()
                    } else {
                        Vec::new()
                    };
                    Ok(Written {
                        _folder: folder,
                        hits,
                        file,
                        recording,
                        peak,
                        samples: is_freeze.then(|| samples.into()),
                    })
                }))
            }
            Step::Writing(task) => {
                let is_freeze = matches!(self.request.purpose, Purpose::Freeze(_));
                let written = match task.poll() {
                    None => return Ok(false),
                    Some(Err(error)) if is_freeze => return Err(not_written(error)),
                    Some(written) => written?,
                };
                if matches!(self.request.purpose, Purpose::Export)
                    && let [track] = piece.tracks.as_slice()
                    && let Some((blocked, reason)) =
                        self.snapshot.project.silent_path(*track, piece.range)
                {
                    self.result.absent.push((*track, blocked, reason));
                }
                if written.peak == 0.0 {
                    self.result.remarks.push(match self.request.purpose {
                        // The mix notice already names the file.
                        Purpose::Mix => "There is no sound in it.".into(),
                        _ => format!("There is no sound in “{}”.", piece.output_name()),
                    });
                }
                if written.peak > 1.0
                    && self.request.format == Format::Pcm24
                    && matches!(self.request.purpose, Purpose::Export)
                {
                    self.result.remarks.push(format!(
                        "“{}” clipped. Try Overload Protection Only.",
                        piece.name
                    ));
                }
                self.written.push(written);
                if !is_freeze {
                    return self.advance(core, sounds);
                }
                Step::Checking
            }
        };
        Ok(false)
    }

    fn advance(&mut self, core: &mut Core, sounds: &Sounds) -> Result<bool, SessionError> {
        self.done += 1;
        if let Some(next) = self.request.pieces.get(self.done) {
            self.step = Step::Reading(self.snapshot.needs(sounds, next, self.request.render));
            return Ok(false);
        }
        if !matches!(self.request.purpose, Purpose::Measure(_)) {
            self.finish(core)?;
        }
        Ok(true)
    }

    fn finish(&mut self, core: &mut Core) -> Result<(), SessionError> {
        if self.request.skipped_muted {
            self.result
                .remarks
                .push("Muted regions were skipped.".into());
        }
        if let Purpose::Sample(target, at, id, ref by) = self.request.purpose {
            let w = &self.written[0];
            let recording = w
                .recording
                .as_ref()
                .ok_or_else(|| SessionError::say("Load the region again."))?;
            if !self.snapshot.same_inputs(
                core.editor.project(),
                &self.request.pieces[0],
                self.request.render,
            ) {
                return Err(SessionError::say(
                    "The region, effects or tempo changed. Convert the region again.",
                ));
            }
            return crate::sounds::sampler::finish(
                core,
                &self.request.pieces[0],
                (target, at, id, by.as_ref()),
                recording,
                &w.hits,
                &mut self.result,
            );
        }
        if let Purpose::Freeze(freeze) = &self.request.purpose {
            let complete = self.written[0].file.path();
            let path = freeze
                .publish(&freeze_folder(core)?, complete)
                .map_err(|e| not_written(SessionError::Io("The file could not be saved", e)))?;
            self.result.files.push(path);
            return Ok(());
        }
        if let Purpose::Place(placement) = &self.request.purpose {
            return bounce_in_place::place(
                core,
                &self.snapshot,
                &self.request.pieces,
                &mut self.written,
                placement,
                &mut self.result,
            );
        }
        if matches!(self.request.purpose, Purpose::Export)
            && self
                .request
                .pieces
                .iter()
                .filter_map(|p| p.path.as_ref())
                .any(|path| path.symlink_metadata().is_ok())
        {
            return Err(SessionError::say(
                "A file with the same name appeared during export. Export again to choose a free name.",
            ));
        }
        let mut published: Vec<Published> = Vec::new();
        for (piece, written) in self.request.pieces.iter().zip(&self.written) {
            let Some(path) = &piece.path else { continue };
            let temp = written.file.path();
            let identity = file_id(temp);
            // A hard link fails if somebody has created the file in the meantime. Disks
            // of other systems, such as those of many USB sticks, have none.
            let result = match self.request.purpose {
                Purpose::Mix => std::fs::rename(temp, path),
                _ => {
                    std::fs::hard_link(temp, path).or_else(|error| match path.symlink_metadata() {
                        Ok(_) => Err(error),
                        Err(_) => std::fs::rename(temp, path),
                    })
                }
            };
            if let Err(e) = result {
                // A file somebody has replaced since publication is theirs.
                for Published { path, original } in published {
                    if original.is_none()
                        || file_id(&path) != original
                        || std::fs::remove_file(&path).is_err()
                    {
                        self.result.files.push(path);
                    }
                }
                return Err(SessionError::Io(
                    "Could not save the audio. Choose another folder",
                    e,
                ));
            }
            published.push(Published {
                path: path.clone(),
                original: identity,
            });
        }
        self.result
            .files
            .extend(published.into_iter().map(|file| file.path));
        Ok(())
    }

    fn report(&self, peak: f32) -> String {
        let mut report = format!("Bounced to “{}”.", self.request.pieces[0].name);
        if peak > 1.0 {
            let over = 20.0 * peak.log10();
            let loud = format!("It is too loud: {over:.1} dB over 0 dB.");
            let peaks = match self.request.format {
                Format::Pcm24 => {
                    "The peaks are cut off. Turn Stereo Out down by that much, and bounce again."
                }
                // Nothing is lost, but nobody can play it like that.
                Format::Float32 => "The file keeps the peaks, but most players cut them off.",
            };
            report = format!("{report} {loud} {peaks}");
        }
        self.with_remarks(&report)
    }

    fn with_remarks(&self, text: &str) -> String {
        let remarks = self.result.remarks.iter().map(String::as_str);
        std::iter::once(text)
            .chain(remarks)
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// How many frames there are up to the last one that is louder than this.
fn frames_above(level: f32, samples: &[f32]) -> usize {
    let last = samples.iter().rposition(|sample| sample.abs() > level);
    last.map_or(0, |sample| sample / 2 + 1)
}

struct Published {
    path: std::path::PathBuf,
    original: Option<(u64, u64)>,
}

fn file_id(path: &Path) -> Option<(u64, u64)> {
    project_file::id_at(path).ok()
}

/// 0 dBTP, less what rounding the samples to 24 bits can add between them.
const FULL_SCALE: f64 = 1. - 2e-7;

/// Returns the highest sample of the result. Above 1.0 the file clips.
fn normalize(samples: &mut [f32], mode: Normalize) -> f32 {
    let peak = silence_nonsense(samples);
    if mode == Normalize::Off || peak == 0.0 {
        return peak;
    }
    let true_peak = TruePeak::of(samples);
    if mode == Normalize::OverloadProtection && true_peak <= 1.0 {
        return peak;
    }
    let gain = FULL_SCALE / true_peak;
    let turn = |sample: f32| (f64::from(sample) * gain) as f32;
    for sample in samples {
        *sample = turn(*sample);
    }
    turn(peak)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loading_instrument_is_not_restarted_after_the_deadline() {
        let mut rig = crate::support::Rig::new("Anna");
        let (track, slot) = rig.add_instrument("Keys");
        let settings = moss_project_model::FileHash([42; 32]);
        rig.edit(|e| {
            e.set_slot_state(slot, settings)?;
            e.add_midi_clip(track, 0, 1000, "Notes")
        })
        .unwrap();
        // A shared project waits for the missing file even if the disk
        // worker finishes its lookup during the very first tick.
        rig.share().unwrap();
        let folder = rig.folder().to_owned();
        rig.export_tracks(&[track], &folder, Default::default())
            .unwrap();
        rig.until("waiting for settings", |s| {
            s.sounds.missing().contains(&settings)
        });
        assert!(!rig.sounds.slots.is_settled());
        let job = rig.sounds.bouncing.front_mut().unwrap();
        assert!(matches!(job.step, Step::Settling));
        job.since -= PATIENCE;
        rig.until("export without the missing settings", |s| {
            s.bounce_jobs().next().is_none()
        });
        let result = rig.take_finished().pop().unwrap().1.unwrap();
        assert!(result.files[0].exists());
        assert!(result.remarks.join(" ").contains("no sound"));
    }

    #[test]
    fn a_plug_in_that_never_tells_its_settings_ends_a_freeze() {
        use crate::support::Saving;
        let mut rig = crate::support::Rig::new("Anna");
        let (track, slot) = rig.add_instrument("Keys");
        rig.edit(|e| e.add_midi_clip(track, 0, 1000, "Notes"))
            .unwrap();
        rig.until("the instrument runs", |s| {
            s.sounds.slots.is_settled() && s.project().slot(slot).unwrap().state.is_some()
        });
        rig.plugin().saving.set(Saving::NoAnswer);
        rig.plugin().turn_knob(99);
        let id = rig.freeze_track(track).unwrap();
        for _ in 0..100 {
            rig.tick();
            rig.let_pass(crate::support::TICK);
        }
        let job = rig.sounds.bouncing.front_mut().unwrap();
        assert!(matches!(job.step, Step::Settling));
        let Purpose::Freeze(freeze) = &mut job.request.purpose else {
            panic!("this is another job");
        };
        *freeze.asked.as_mut().unwrap() -= PATIENCE;
        rig.until("the freeze has ended", |s| s.bounce_jobs().next().is_none());
        let why = rig.take_finished_job(id).unwrap().unwrap_err();
        assert!(why.contains("settings of “Fake Organ”"), "{why}");
        assert!(!rig.song().join("freeze").exists());
    }

    #[test]
    fn a_late_link_failure_rolls_back_earlier_files() {
        let mut rig = crate::support::Rig::new("Anna");
        let (track, _) = rig.add_instrument("Keys");
        let clips = rig
            .edit(|e| {
                Ok([
                    e.add_midi_clip(track, 0, 1000, "First")?,
                    e.add_midi_clip(track, 1000, 1000, "Last")?,
                ])
            })
            .unwrap();
        let folder = rig.folder().to_owned();
        rig.export_regions(&clips, &folder, Default::default())
            .unwrap();
        let mut job = rig.sounds.bouncing.pop_front().unwrap();
        for _ in 0..2 {
            let file = TemporaryFile::beside(&folder.join("test")).unwrap();
            job.written.push(Written {
                hits: vec![],
                samples: None,
                _folder: None,
                file,
                recording: None,
                peak: 0.5,
            });
        }
        job.request.pieces[1].path = Some(folder.join("gone/Last.wav"));
        assert!(job.finish(&mut rig.core).is_err());
        assert!(!folder.join("First.wav").exists());
    }

    #[test]
    fn overload_protection_only_turns_down_and_silence_stays_silent() {
        let full = FULL_SCALE as f32;
        let mut quiet = [-0.5, 0.25];
        normalize(&mut quiet, Normalize::OverloadProtection);
        assert_eq!(quiet, [-0.5, 0.25]);
        assert_eq!(normalize(&mut quiet, Normalize::On), full);
        assert_eq!(quiet, [-full, full / 2.]);
        let mut loud = [-2., 0.25];
        assert_eq!(normalize(&mut loud, Normalize::Off), 2.);
        assert_eq!(loud, [-2., 0.25]);
        normalize(&mut loud, Normalize::OverloadProtection);
        assert_eq!(loud, [-full, full / 8.]);
        let mut silence = [0., f32::NAN];
        normalize(&mut silence, Normalize::On);
        assert_eq!(silence, [0., 0.]);
    }
}
