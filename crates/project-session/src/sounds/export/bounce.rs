//! One offline render at a time. Keep completed files private until the
//! session accepts the whole job, so cancellation cannot publish late work.

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use moss_audio_engine::{
    FRAME_EPSILON, Plan, Rendered, SILENCE, Tail, offline_frames, render_offline_with,
};
use moss_media_files::{
    Format, LoopInfo, M4A_NOT_WRITTEN, MediaError, read_chunks, to_44100, write_m4a,
    write_wav_with_progress,
};
use moss_project_model::{
    FreezeKey, LONGEST_TAIL_SECONDS, NewRecording, TICKS_PER_QUARTER, TempoMap, Ticks, TrackId,
    project_file,
};

use super::bounce_in_place;
use super::bounce_plan::{Report, Snapshot};
use super::levels::Meter;
use super::offline_plugins::{Ensemble, Problem};
use super::true_peak::TruePeak;
use super::{
    BounceResult, FileFormat, FileKind, FileLevels, FileRate, JobId, Late, Normalize, Piece,
    Purpose, Request, file_key,
};
use crate::playback_plan::Need;
use crate::sharing::Sharing;
use crate::sounds::Sounds;
use crate::sounds::background_task::Task;
use crate::sounds::shared_renders::silence_nonsense;
use crate::sounds::temporary_file::TemporaryFile;
use crate::sounds::{freeze, render_memory_error};
use crate::state::{Core, file_hash};
use crate::{Job, JobKind, SAMPLE_RATE, SessionError};

const PATIENCE: Duration = Duration::from_secs(60);
// Leave room for publishing the file, including in the rounded percentage in the window.
const BEFORE_PUBLISH: f32 = 0.99;

/// -60 dB. What a stem has above it is not cut off where the mix ends.
const STEM_END: f32 = 1e-3;

pub(in crate::sounds) struct Bouncing {
    pub id: JobId,
    request: Request,
    snapshot: Snapshot,
    late: Late,
    since: Instant,
    step: Step,
    done: usize,
    written: Vec<Written>,
    stem_samples: Option<usize>,
    /// The names of files in which the tempo changes, if they were to say it.
    unsteady: Vec<String>,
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
    Writing(Task<Written>, f32),
    /// Only for a freeze. The file is complete. Does it still sound like the track?
    Checking,
}

pub(in crate::sounds) struct Written {
    file: TemporaryFile,
    pub recording: Option<NewRecording>,
    pub peak: f32,
    levels: Option<FileLevels>,
    hits: Vec<u64>,
    /// Only for a freeze, which plays it at once.
    samples: Option<Arc<[f32]>>,
    _folder: Option<Arc<PrivateFolder>>,
}

/// How many threads help with a file that somebody waits for. More than seven bring almost
/// nothing.
fn helpers() -> usize {
    thread::available_parallelism().map_or(0, |cores| (cores.get() - 1).min(7))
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
        let snapshot = Snapshot::new(
            core,
            sounds,
            !matches!(request.purpose, Purpose::Export)
                && request.pieces.iter().any(|p| p.tracks.is_empty()),
            matches!(request.purpose, Purpose::Place(..) | Purpose::Sample(..)),
        );
        // A measurement changes nothing, and has its remarks.
        let late = match request.purpose {
            Purpose::Measure(_) => Late::GoOn,
            _ => Late::Wait,
        };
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
            late,
            since: Instant::now(),
            step: Step::Settling,
            done: 0,
            written: Vec::new(),
            stem_samples: None,
            unsteady: Vec::new(),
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
        &mut self.late
    }

    pub fn reserved(&self) -> impl Iterator<Item = PathBuf> {
        let paths = self.request.pieces.iter();
        paths.filter_map(|piece| piece.path.as_deref().map(file_key))
    }

    pub fn job(&self) -> Job {
        let mix = matches!(self.request.purpose, Purpose::Mix);
        let fraction = match &self.step {
            Step::Rendering(_, task) if mix => Some(BEFORE_PUBLISH * task.progress()),
            Step::Writing(task, rendered) if mix => {
                Some(BEFORE_PUBLISH * (rendered + (1.0 - rendered) * task.progress()))
            }
            Step::Rendering(_, task) => Some(0.95 * task.progress()),
            Step::Writing(..) | Step::Checking => Some(0.95),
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
        retry: bool,
    ) -> Option<Result<BounceResult, SessionError>> {
        match self.go_on(core, sounds, sharing, retry) {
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
                    Purpose::Mix => self.report(&self.written[0]),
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
            Err(error) => Some(Err(error)),
        }
    }

    pub fn report_failure(&self, core: &mut Core, error: SessionError) -> String {
        let text = self.failure(error);
        // Nothing has failed for the user. Whoever measures gets the reason.
        if !matches!(self.request.purpose, Purpose::Measure(_)) {
            core.notice(&text);
        }
        text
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
        retry: bool,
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
            self.late = Late::Refuse("");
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
                        late: if retry { Late::GoOn } else { self.late },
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
                } else if let Some(samples) = self.stem_samples {
                    self.request
                        .format
                        .check_wav_frames((samples / 2) as u64, self.loop_info(piece).is_some())?;
                } else if !measuring {
                    // File fades can extend the required render. Rounding with a lead-in
                    // can also leave one more frame than rounding the selection alone.
                    let tempo = self.snapshot.project.tempo();
                    let lead = lead_frames(piece, tempo);
                    let frames = offline_frames(&plan.tempo, piece.lead.start..end, SAMPLE_RATE);
                    let mut frames = (frames.round() as usize).saturating_sub(lead);
                    // Tail trimming can leave just the selection.
                    if !options.include_tail || !self.snapshot.frozen.is_empty() {
                        let (start, end) = piece.range;
                        frames = frames.min(tempo.frames_between(start, end).round() as usize);
                    }
                    self.request
                        .format
                        .check_wav_frames(frames as u64, self.loop_info(piece).is_some())?;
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
                let lead = lead_frames(piece, tempo);
                let tail = match self.request.purpose {
                    Purpose::Freeze(_) => Tail::Playing {
                        may_return: piece.lead.plays_on_to.is_some(),
                    },
                    _ if piece.lead.plays_on_to.is_some() => Tail::Playing { may_return: true },
                    _ => Tail::Stopped,
                };
                let mix = matches!(self.request.purpose, Purpose::Mix);
                let format = self.request.format;
                let task = Task::start(move |signals| {
                    let fraction = Cell::new(0.0);
                    let render = mix.then(|| {
                        let writing = WriteTime::new(format, options.normalize, true, length);
                        timed_pass(&fraction, writing.total, move |p| signals.report(p))
                    });
                    let share = if meter.is_some() { 0.8 } else { 1.0 };
                    let go_on = |progress| {
                        if let Some(render) = &render {
                            render(progress)
                        } else {
                            signals.report(share * progress)
                        }
                    };
                    let mut rendered = render_offline_with(
                        &plan,
                        processors,
                        range,
                        tail,
                        helpers(),
                        SAMPLE_RATE,
                        go_on,
                    )
                    .map_err(render_memory_error)?;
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
                let rendered_fraction = task.progress();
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
                let stem_samples = self.stem_samples;
                let tail_start = rendered.tail_start;
                let tempo = self.loop_info(piece);
                if self.request.include_tempo && tempo.is_none() {
                    self.unsteady.push(piece.output_name().to_owned());
                }
                let folder = self.folder.clone();
                let measured = matches!(self.request.purpose, Purpose::Mix | Purpose::Export);
                let task = Task::start(move |signals| {
                    if !signals.report(0.0) {
                        return Err(MediaError::Cancelled.into());
                    }
                    let length = if let Some(length) = stem_samples {
                        // A muted strip, or a fade on Stereo Out, can end the mix earlier.
                        length.max(2 * frames_above(STEM_END, &samples))
                    } else if options.include_tail {
                        samples.len()
                    } else {
                        samples.len().min(2 * tail_start)
                    };
                    format.check_wav_frames((length / 2) as u64, tempo.is_some())?;
                    samples
                        .try_reserve_exact(length.saturating_sub(samples.len()))
                        .map_err(render_memory_error)?;
                    samples.resize(length, 0.);
                    let file = match &path {
                        Some(path) => TemporaryFile::beside(path)
                            .map_err(|e| SessionError::Io("Choose a writable folder", e))?,
                        None => TemporaryFile::new("wav"),
                    };
                    let (peak, levels) = write(
                        file.path(),
                        &mut samples,
                        format,
                        tempo,
                        options.normalize,
                        measured,
                        |progress| signals.report(progress),
                    )?;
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
                        levels,
                        samples: is_freeze.then(|| samples.into()),
                    })
                });
                Step::Writing(task, rendered_fraction)
            }
            Step::Writing(task, _) => {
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
                    && self.request.format.cuts_peaks()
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

    /// For a file that is to say its tempo. A tail or half a beat at its end does not count.
    fn loop_info(&self, piece: &Piece) -> Option<LoopInfo> {
        let (start, end) = piece.range;
        let project = &self.snapshot.project;
        let bpm = project.tempo().steady(start, end)?.get();
        let signature = project.bars().at(start).signature;
        let beats = ((end - start) as f64 / TICKS_PER_QUARTER as f64).round();
        self.request.include_tempo.then_some(LoopInfo {
            bpm: bpm as f32,
            beats: beats.max(1.0) as u32,
            signature: (signature.beats().into(), signature.unit().into()),
        })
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
        match self.unsteady.as_slice() {
            [] => {}
            [name] => self.result.remarks.push(format!(
                "The tempo changes in “{name}”, so the file has no tempo information."
            )),
            names => self.result.remarks.push(format!(
                "The tempo changes in {} files, so they have no tempo information.",
                names.len()
            )),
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
        let levels = self.written.iter().filter_map(|written| written.levels);
        self.result.levels.extend(levels);
        Ok(())
    }

    fn report(&self, written: &Written) -> String {
        let mut report = format!("Bounced to “{}”.", self.request.pieces[0].name);
        if let Some(FileLevels {
            loudness_lufs,
            true_peak_dbtp,
        }) = written.levels
            && true_peak_dbtp.is_finite()
        {
            // As agents get them. Adding zero takes the sign away from -0.0.
            let round = |level: f64| (10.0 * level).round() / 10.0 + 0.0;
            let (loudness, peak) = (round(loudness_lufs), round(true_peak_dbtp));
            let levels = match loudness.is_finite() {
                true => format!("Loudness {loudness:.1} LUFS, true peak {peak:.1} dBTP."),
                false => format!("True peak {peak:.1} dBTP."),
            };
            report = format!("{report} {levels}");
        }
        if written.peak > 1.0 {
            let over = 20.0 * written.peak.log10();
            let loud = format!("It is too loud: {over:.1} dB over 0 dB.");
            let peaks = match self.request.format.cuts_peaks() {
                true => {
                    "The peaks are cut off. Turn Stereo Out down by that much, and bounce again."
                }
                // Nothing is lost, but nobody can play it like that.
                false => "The file keeps the peaks, but most players cut them off.",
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

/// The frame in which the engine starts the requested range.
fn lead_frames(piece: &Piece, tempo: &TempoMap) -> usize {
    let lead = tempo.frames_between(piece.lead.start, piece.range.0);
    (lead + FRAME_EPSILON).floor() as usize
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
/// The same for 16 bits, where the noise adds more than the rounding.
const FULL_SCALE_16: f64 = 1. - 2e-4;
/// -1 dBTP. What an encoder leaves out changes the peaks a little, so lossy files need room.
const FULL_SCALE_M4A: f64 = 0.891_250_938_133_745_6;

impl FileFormat {
    /// The highest true peak that Overload Protection leaves alone, and the one at which
    /// normalizing aims.
    pub(super) fn room(self) -> (f64, f64) {
        match self.kind {
            FileKind::Wav(Format::Pcm16) => (1., FULL_SCALE_16),
            FileKind::Wav(_) => (1., FULL_SCALE),
            FileKind::M4a => (FULL_SCALE_M4A, FULL_SCALE_M4A),
        }
    }
}

struct WriteTime {
    total: f64,
    after_measure: f64,
    after_convert: f64,
    after_normalize: f64,
    after_encode: f64,
}

impl WriteTime {
    fn new(format: FileFormat, mode: Normalize, measured: bool, frames: usize) -> Self {
        // Starting estimates in seconds of work per minute of audio. Once a pass
        // runs, its own throughput determines its share of the remaining bar.
        let minutes = frames.max(1) as f64 / (SAMPLE_RATE * 60.0);
        let estimate = |seconds: f64| seconds * minutes;
        let after_encode = match (measured, format.kind, format.rate) {
            (true, FileKind::M4a, _) => estimate(0.35),
            (true, _, FileRate::Hz44100) => estimate(0.15),
            _ => 0.0,
        };
        let after_normalize = after_encode
            + estimate(match format.kind {
                FileKind::M4a => 0.65,
                FileKind::Wav(Format::Float32) => 0.05,
                FileKind::Wav(_) => 0.2,
            });
        let after_convert =
            after_normalize + estimate(if mode == Normalize::Off { 0.02 } else { 0.2 });
        let after_measure = after_convert
            + estimate(if format.rate == FileRate::Hz44100 {
                0.8
            } else {
                0.0
            });
        Self {
            total: after_measure + estimate(if measured { 0.35 } else { 0.02 }),
            after_measure,
            after_convert,
            after_normalize,
            after_encode,
        }
    }
}

fn timed_pass(done: &Cell<f64>, later: f64, report: impl Fn(f32) -> bool) -> impl Fn(f32) -> bool {
    let began = Instant::now();
    let previous = Cell::new(0.0);
    move |part| {
        let before = previous.get();
        let next = f64::from(part).clamp(before, 1.0);
        if next > before {
            let elapsed = began.elapsed().as_secs_f64();
            // Keep some room for later passes even if this one starts unusually slowly.
            let whole = (elapsed / next).clamp(1e-6, (9.0 * later).max(1e-6));
            // Apply the new estimate only to the remaining bar so it cannot move backward.
            let shown = done.get();
            let share = (next - before) / (1.0 - before + later / whole);
            done.set(shown + (1.0 - shown) * share);
            previous.set(next);
        }
        report(done.get() as f32)
    }
}

const SAMPLE_CHUNK: usize = 32_768;

fn process_chunks<T>(
    chunks: impl ExactSizeIterator<Item = T>,
    go_on: impl Fn(f32) -> bool,
    mut process: impl FnMut(T),
) -> Result<(), MediaError> {
    let total = chunks.len() as f32;
    for (i, chunk) in chunks.enumerate() {
        if !go_on(i as f32 / total) {
            return Err(MediaError::Cancelled);
        }
        process(chunk);
    }
    if !go_on(1.0) {
        return Err(MediaError::Cancelled);
    }
    Ok(())
}

/// From a render to the finished file. Leaves the samples as they are in it, and returns the
/// highest one, and what a meter shows if it is to be `measured`.
fn write(
    path: &Path,
    samples: &mut Vec<f32>,
    format: FileFormat,
    tempo: Option<LoopInfo>,
    mode: Normalize,
    measured: bool,
    go_on: impl Fn(f32) -> bool,
) -> Result<(f32, Option<FileLevels>), MediaError> {
    let time = WriteTime::new(format, mode, measured, samples.len() / 2);
    let done = Cell::new(0.0);
    let pass = |later| timed_pass(&done, later, &go_on);

    // A non-finite sample would spoil the meter and spread through the converter.
    // The loudness meter knows only the rate of the project.
    let mut meter = measured.then(Meter::default);
    process_chunks(
        samples.chunks_mut(SAMPLE_CHUNK),
        pass(time.after_measure),
        |chunk| {
            silence_nonsense(chunk);
            if let Some(meter) = &mut meter {
                for &[left, right] in chunk.as_chunks().0 {
                    meter.add(left.into(), right.into());
                }
            }
        },
    )?;
    let heard = meter.map(Meter::finish);
    let rate = match format.rate {
        FileRate::Hz48000 => SAMPLE_RATE,
        FileRate::Hz44100 => {
            let convert = pass(time.after_convert);
            *samples = to_44100(samples, &convert)?;
            if !convert(1.0) {
                return Err(MediaError::Cancelled);
            }
            44_100.0
        }
    };
    let (peak, gain) = normalize(samples, mode, format.room(), pass(time.after_normalize))?;
    let encode = pass(time.after_encode);
    match format.kind {
        FileKind::Wav(format) => {
            write_wav_with_progress(path, samples, rate, 2, format, tempo, &encode)?;
        }
        FileKind::M4a => write_m4a(path, samples, rate, &encode)?,
    }
    if !encode(1.0) {
        return Err(MediaError::Cancelled);
    }
    let Some(heard) = heard else {
        return Ok((peak, None));
    };
    let db = |level: f64| 20.0 * level.log10();
    let true_peak_dbtp = match format {
        FileFormat {
            kind: FileKind::M4a,
            ..
        } => db(true_peak_of_m4a(path, rate, samples.len() / 2, pass(0.0))?),
        FileFormat {
            rate: FileRate::Hz48000,
            ..
        } => heard.true_peak_dbtp + db(gain),
        _ => db(true_peak(samples, pass(0.0))?),
    };
    let levels = FileLevels {
        loudness_lufs: heard.loudness_lufs + db(gain),
        true_peak_dbtp,
    };
    Ok((peak, Some(levels)))
}

fn true_peak(samples: &[f32], go_on: impl Fn(f32) -> bool) -> Result<f64, MediaError> {
    let mut meter = TruePeak::default();
    process_chunks(samples.chunks(SAMPLE_CHUNK), go_on, |chunk| {
        for &[left, right] in chunk.as_chunks().0 {
            meter.add([left.into(), right.into()]);
        }
    })?;
    Ok(meter.finish())
}

/// Of a file that was just written and should have this many frames. An encoder moves the peaks,
/// and says nothing if the disk becomes full only while it closes the file.
fn true_peak_of_m4a(
    path: &Path,
    rate: f64,
    frames: usize,
    go_on: impl Fn(f32) -> bool,
) -> Result<f64, MediaError> {
    let mut meter = TruePeak::default();
    let mut found = 0;
    let read = read_chunks(path, rate, |samples, _| {
        for &[left, right] in samples.as_chunks().0 {
            meter.add([left.into(), right.into()]);
        }
        found += samples.len() / 2;
        let fraction = found as f32 / frames.max(1) as f32;
        go_on(fraction.min(1.0 - f32::EPSILON))
    });
    match read {
        Ok(()) if found == frames => {
            let peak = meter.finish();
            if !go_on(1.0) {
                return Err(MediaError::Cancelled);
            }
            Ok(peak)
        }
        Err(MediaError::Cancelled) => Err(MediaError::Cancelled),
        _ => Err(MediaError::Invalid(M4A_NOT_WRITTEN)),
    }
}

/// Returns the highest sample of the result, above 1.0 the file clips, and the gain. For the two
/// levels see [`FileFormat::room`].
fn normalize(
    samples: &mut [f32],
    mode: Normalize,
    (limit, target): (f64, f64),
    go_on: impl Fn(f32) -> bool,
) -> Result<(f32, f64), MediaError> {
    let scan = if mode == Normalize::Off { 1.0 } else { 0.1 };
    let mut peak = 0.0_f32;
    process_chunks(
        samples.chunks_mut(SAMPLE_CHUNK),
        |p| go_on(scan * p),
        |chunk| peak = peak.max(silence_nonsense(chunk)),
    )?;
    if mode == Normalize::Off || peak == 0.0 {
        return Ok((peak, 1.0));
    }
    let true_peak = true_peak(samples, |p| go_on(scan + 0.8 * p))?;
    if mode == Normalize::OverloadProtection && true_peak <= limit {
        return Ok((peak, 1.0));
    }
    let gain = target / true_peak;
    let turn = |sample: f32| (f64::from(sample) * gain) as f32;
    process_chunks(
        samples.chunks_mut(SAMPLE_CHUNK),
        |p| go_on(0.9 + 0.1 * p),
        |chunk| {
            for sample in chunk {
                *sample = turn(*sample);
            }
        },
    )?;
    Ok((turn(peak), gain))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bounce_with_a_lead_in_refuses_a_range_one_frame_over_the_wav_limit() {
        use moss_project_model::{NewNote, TrackKind};

        let mut rig = crate::support::Rig::new("Anna");
        rig.edit(|e| {
            let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
            let clip = e.add_midi_clip(track, 0, TICKS_PER_QUARTER, "Notes")?;
            let source = e.project().clip(clip).unwrap().source;
            e.add_notes(
                source,
                &[NewNote {
                    start: 0,
                    length: TICKS_PER_QUARTER,
                    key: 60,
                    velocity: 100,
                    hold: Default::default(),
                }],
            )
        })
        .unwrap();
        // At 120 BPM the range alone rounds to 536,870,905 frames, the last
        // size that fits. Including the attack and draining ten frames leaves one more.
        let from = 7;
        let path = rig.folder().join("Long.wav");
        let range = crate::BounceRange::Ticks(from, from + 343_597_379);
        rig.bounce(&path, range, Format::Float32).unwrap();
        let session: &mut crate::Session = &mut rig;
        let mut job = session.sounds.bouncing.pop_front().unwrap();
        assert_eq!(job.request.pieces[0].lead.start, 0);
        job.step = Step::Reading(Vec::new());
        let result = job.go_on(&mut session.core, &session.sounds, &session.sharing, false);
        assert!(result.unwrap_err().to_string().contains("4 GB"));
        assert!(!path.exists());
    }

    #[test]
    fn a_stem_is_refused_before_rendering_if_the_mix_length_cannot_fit() {
        use crate::{BounceRange, ExportOptions, RenderOptions};
        use moss_project_model::TrackKind;

        let mut rig = crate::support::Rig::new("Anna");
        let tracks = rig
            .edit(|e| {
                let keys = e.add_track(TrackKind::Instrument, "Keys", None)?;
                let bass = e.add_track(TrackKind::Instrument, "Bass", None)?;
                e.add_midi_clip(keys, 0, TICKS_PER_QUARTER, "Notes")?;
                e.add_midi_clip(bass, 0, TICKS_PER_QUARTER, "Notes")?;
                Ok([keys, bass])
            })
            .unwrap();
        let folder = rig.folder().to_owned();
        let options = ExportOptions {
            range: BounceRange::Ticks(0, 458_129_840),
            render: RenderOptions {
                include_tail: true,
                include_volume_pan: true,
                ..Default::default()
            },
            ..Default::default()
        };
        rig.export_tracks(&tracks, &folder, options).unwrap();
        let session: &mut crate::Session = &mut rig;
        let mut job = session.sounds.bouncing.pop_front().unwrap();
        assert!(job.is_measuring_the_end());
        job.stem_samples = Some(2 * 715_827_877);
        job.begin_stems(&session.sounds);
        let result = job.go_on(&mut session.core, &session.sounds, &session.sharing, false);
        assert!(result.unwrap_err().to_string().contains("4 GB"));
        assert!(!folder.join("Keys.wav").exists());
    }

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
                levels: None,
            });
        }
        job.request.pieces[1].path = Some(folder.join("gone/Last.wav"));
        assert!(job.finish(&mut rig.core).is_err());
        assert!(!folder.join("First.wav").exists());
    }

    #[test]
    fn a_bounce_goes_on_until_its_file_is_published() {
        use std::sync::mpsc::sync_channel;

        for publish in [true, false] {
            let mut rig = crate::support::Rig::new("Anna");
            let path = rig.folder().join("Song.wav");
            let id = rig
                .bounce(&path, crate::BounceRange::Ticks(0, 1000), Format::Pcm24)
                .unwrap();
            let file = TemporaryFile::beside(&path).unwrap();
            moss_media_files::write_wav(file.path(), &[0.25, -0.25], SAMPLE_RATE, 2, Format::Pcm24)
                .unwrap();
            let (reported, progress) = sync_channel(0);
            let (resume, waiting) = sync_channel(0);
            let task = Task::start(move |signals| {
                for fraction in [0.0, 0.8, 0.801, 0.80101, 1.0] {
                    assert!(signals.report(fraction));
                    reported.send(()).unwrap();
                    waiting.recv().unwrap();
                }
                Ok(Written {
                    file,
                    recording: None,
                    peak: 0.25,
                    levels: None,
                    hits: Vec::new(),
                    samples: None,
                    _folder: None,
                })
            });
            rig.sounds.bouncing.front_mut().unwrap().step = Step::Writing(task, 0.4);
            let mut previous = 0.0;
            for update in 0..5 {
                progress.recv_timeout(PATIENCE).unwrap();
                let changed = rig.tick();
                // Nobody sees less than a thousandth, and each one draws the window again.
                assert_eq!(changed.jobs, update != 3);
                let fraction = rig.bounce_jobs().next().unwrap().1.fraction.unwrap();
                if update == 0 {
                    assert_eq!(fraction, BEFORE_PUBLISH * 0.4);
                }
                if update == 4 {
                    assert_eq!(fraction, BEFORE_PUBLISH);
                }
                assert!(fraction > previous && fraction < 1.0, "{fraction}");
                assert!((100.0 * fraction).round() < 100.0);
                assert!(!path.exists());
                assert!(rig.take_finished_job(id).is_none());
                previous = fraction;
                if update == 4 && !publish {
                    fs::create_dir(&path).unwrap();
                }
                resume.send(()).unwrap();
            }
            rig.until("the bounce has ended", |s| s.bounce_jobs().next().is_none());
            let result = rig.take_finished_job(id).unwrap();
            if publish {
                assert_eq!(
                    result.unwrap().files.as_slice(),
                    std::slice::from_ref(&path)
                );
                assert!(path.is_file());
            } else {
                assert!(result.is_err());
                assert!(path.is_dir());
            }
        }
    }

    #[test]
    fn overload_protection_only_turns_down_and_silence_stays_silent() {
        let full = FULL_SCALE as f32;
        let normalize = |samples: &mut [f32], mode| {
            super::normalize(
                samples,
                mode,
                FileFormat::from(Format::Pcm24).room(),
                |_| true,
            )
            .unwrap()
            .0
        };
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

    fn format(kind: FileKind, rate: FileRate) -> FileFormat {
        FileFormat { kind, rate }
    }

    const RATES: [(FileRate, usize); 2] =
        [(FileRate::Hz48000, 48_000), (FileRate::Hz44100, 44_100)];
    const WAV: [FileKind; 3] = [
        FileKind::Wav(Format::Pcm16),
        FileKind::Wav(Format::Pcm24),
        FileKind::Wav(Format::Float32),
    ];

    /// 1 kHz on both sides, at this many dB for this many seconds.
    fn tone(parts: &[(f64, usize)]) -> Vec<f32> {
        let wave: [f64; 48] =
            std::array::from_fn(|i| (std::f64::consts::TAU * i as f64 / 48.0).sin());
        let part = |&(db, seconds): &(f64, usize)| {
            let gain = 10f64.powf(db / 20.0);
            (0..seconds * 48_000).flat_map(move |i| [(gain * wave[i % 48]) as f32; 2])
        };
        parts.iter().flat_map(part).collect()
    }

    /// The rate and the samples of a WAV file, read by hand, so also where Moss cannot.
    fn read_wav(path: &Path) -> (usize, Vec<f32>) {
        let bytes = fs::read(path).unwrap();
        let number = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let (mut at, mut rate, mut bits) = (12, 0, 0);
        loop {
            let (kind, data) = (&bytes[at..at + 4], at + 8);
            if kind == b"fmt " {
                rate = number(data + 4);
                bits = number(data + 12) >> 16;
            }
            if kind == b"data" {
                let data = &bytes[data..data + number(at + 4)];
                let samples = match bits {
                    16 => (data.as_chunks().0.iter())
                        .map(|&b| f32::from(i16::from_le_bytes(b)) / 32_768.0)
                        .collect(),
                    24 => (data.as_chunks().0.iter())
                        .map(|&[a, b, c]| i32::from_le_bytes([0, a, b, c]) as f32 / 2_147_483_648.0)
                        .collect(),
                    _ => (data.as_chunks().0.iter())
                        .map(|&b| f32::from_le_bytes(b))
                        .collect(),
                };
                return (rate, samples);
            }
            at = data + number(at + 4);
        }
    }

    /// Integrated loudness at any rate, after ITU-R BS.1770-5, with filters that are worked out
    /// here from their analog ones. The meter of Moss has numbers for 48 kHz only.
    fn loudness(samples: &[f32], rate: usize) -> f64 {
        // Frequency, gain in dB and quality of the shelf, then of the high pass.
        let k = |hz: f64| (std::f64::consts::PI * hz / rate as f64).tan();
        let (f, q) = (k(1681.974450955533), 0.7071752369554196);
        let high = 10f64.powf(3.999843853973347 / 20.0);
        let middle = high.powf(0.4996667741545416);
        let a0 = 1.0 + f / q + f * f;
        let shelf = [
            (high + middle * f / q + f * f) / a0,
            2.0 * (f * f - high) / a0,
            (high - middle * f / q + f * f) / a0,
            2.0 * (f * f - 1.0) / a0,
            (1.0 - f / q + f * f) / a0,
        ];
        let (f, q) = (k(38.13547087602444), 0.5003270373238773);
        let a0 = 1.0 + f / q + f * f;
        let pass = [
            1.0,
            -2.0,
            1.0,
            2.0 * (f * f - 1.0) / a0,
            (1.0 - f / q + f * f) / a0,
        ];
        let mut energy = vec![0.0; samples.len() / 2];
        for side in 0..2 {
            let mut old = [[0.0; 2]; 2];
            for (sum, frame) in energy.iter_mut().zip(samples.as_chunks::<2>().0) {
                let mut x = f64::from(frame[side]);
                for ([b0, b1, b2, a1, a2], z) in [shelf, pass].iter().zip(&mut old) {
                    let y = b0 * x + z[0];
                    *z = [b1 * x - a1 * y + z[1], b2 * x - a2 * y];
                    x = y;
                }
                *sum += x * x;
            }
        }
        let step = rate / 10;
        let blocks: Vec<f64> = (0..)
            .map_while(|i| energy.get(i * step..(i + 4) * step))
            .map(|block| block.iter().sum::<f64>() / (4 * step) as f64)
            .collect();
        let lufs = |energy: f64| -0.691 + 10.0 * energy.log10();
        let above = |gate: f64| {
            let loud: Vec<_> = blocks.iter().filter(|&&e| lufs(e) > gate).collect();
            loud.iter().copied().sum::<f64>() / loud.len() as f64
        };
        lufs(above(lufs(above(-70.0)) - 10.0))
    }

    #[test]
    fn a_file_says_how_loud_it_is() {
        // Tests 1 to 4 of EBU Tech 3341: this must be read as -23 or -33 LUFS, within 0.1.
        let signals: [(&[(f64, usize)], f64); 4] = [
            (&[(-23.0, 20)], -23.0),
            (&[(-33.0, 20)], -33.0),
            (&[(-36.0, 10), (-23.0, 60), (-36.0, 10)], -23.0),
            (
                &[
                    (-72.0, 10),
                    (-36.0, 10),
                    (-23.0, 60),
                    (-36.0, 10),
                    (-72.0, 10),
                ],
                -23.0,
            ),
        ];
        let file = TemporaryFile::new("wav");
        for (parts, expected) in signals {
            let song = tone(parts);
            for (rate, hz) in RATES {
                for kind in WAV {
                    let mut samples = song.clone();
                    let what = format!("{expected} LUFS, {hz} Hz, {kind:?}");
                    let (_, levels) = write(
                        file.path(),
                        &mut samples,
                        format(kind, rate),
                        None,
                        Normalize::Off,
                        true,
                        |_| true,
                    )
                    .unwrap();
                    let said = levels.unwrap().loudness_lufs;
                    assert!((said - expected).abs() < 0.1, "{what}: {said}");
                    let (written, samples) = read_wav(file.path());
                    assert_eq!((written, samples.len()), (hz, 2 * hz * song.len() / 96_000));
                    let read = loudness(&samples, hz);
                    assert!((read - said).abs() < 0.02, "{what}: {read}, not {said}");
                }
            }
        }
    }

    #[test]
    fn a_normalized_file_reaches_its_target_in_each_kind() {
        // Its tops lie between the samples, 3 dB above them, and above 0 dB.
        let song = |top: f64| -> Vec<f32> {
            // A hard start would ring higher than the tone behind the filter for 44.1 kHz.
            let fade = |i: i32| (f64::from(i.min(47_999 - i)) / 1_000.0).min(1.0);
            let wave = |i: i32| (std::f64::consts::FRAC_PI_4 * f64::from(2 * i + 1)).sin();
            let at = |i| top * fade(i) * wave(i);
            (0..48_000).flat_map(|i| [at(i) as f32; 2]).collect()
        };
        let file = TemporaryFile::new("wav");
        for (rate, hz) in RATES {
            for kind in WAV {
                let lowest = match kind {
                    FileKind::Wav(Format::Pcm16) => -0.005,
                    _ => -0.001,
                };
                for (top, mode) in [
                    (1.2, Normalize::OverloadProtection),
                    (1.2, Normalize::On),
                    (0.1, Normalize::On),
                ] {
                    let what = format!("{top}, {mode:?}, {hz} Hz, {kind:?}");
                    let (mut samples, chosen) = (song(top), format(kind, rate));
                    let written =
                        write(file.path(), &mut samples, chosen, None, mode, true, |_| {
                            true
                        });
                    let said = written.unwrap().1.unwrap().true_peak_dbtp;
                    let read = true_peak(&read_wav(file.path()).1, |_| true).unwrap();
                    let read = 20.0 * read.log10();
                    assert!((lowest..=0.0).contains(&read), "{what}: {read} dBTP");
                    assert!((read - said).abs() < 0.005, "{what}: {read}, not {said}");
                }
                // What is not too loud stays as it is.
                let (mut samples, chosen) = (song(0.9), format(kind, rate));
                let mode = Normalize::OverloadProtection;
                let written = write(file.path(), &mut samples, chosen, None, mode, true, |_| {
                    true
                });
                let said = written.unwrap().1.unwrap().true_peak_dbtp;
                // The meter itself may be 0.2 dB off for such a tone.
                assert!((said - 20.0 * 0.9f64.log10()).abs() < 0.2, "{said}");
            }
        }
    }

    #[test]
    fn a_broken_sample_spoils_only_itself() {
        let file = TemporaryFile::new("wav");
        let mut samples = tone(&[(-23.0, 2)]);
        (samples[48_000], samples[48_001]) = (f32::NAN, f32::INFINITY);
        let chosen = format(FileKind::Wav(Format::Pcm24), FileRate::Hz44100);
        let (_, levels) = write(
            file.path(),
            &mut samples,
            chosen,
            None,
            Normalize::Off,
            true,
            |_| true,
        )
        .unwrap();
        let levels = levels.unwrap();
        assert!((levels.loudness_lufs + 23.0).abs() < 0.1, "{levels:?}");
        // The frames around it are there.
        let near = &read_wav(file.path()).1[44_000..44_200];
        assert!(near.iter().filter(|x| **x == 0.0).count() < 10);
        // What is silent has no loudness, and nobody measures what goes into the song.
        let silent = write(
            file.path(),
            &mut vec![0.0; 96_000],
            chosen,
            None,
            Normalize::On,
            true,
            |_| true,
        );
        let (peak, levels) = silent.unwrap();
        assert_eq!(
            (peak, levels.unwrap().true_peak_dbtp),
            (0.0, f64::NEG_INFINITY)
        );
        let place = FileFormat::from(Format::Float32);
        let (mut samples, off) = (tone(&[(-23.0, 1)]), Normalize::Off);
        let written = write(file.path(), &mut samples, place, None, off, false, |_| true).unwrap();
        assert_eq!(written.1, None);
        let stopped = write(file.path(), &mut samples, chosen, None, off, false, |_| {
            false
        });
        assert!(matches!(stopped, Err(MediaError::Cancelled)));
    }

    #[test]
    fn an_m4a_file_that_ends_early_was_not_written() {
        let file = TemporaryFile::new("part");
        let song = tone(&[(-23.0, 5)]);
        let frames = song.len() / 2;
        write_m4a(file.path(), &song, SAMPLE_RATE, |_| true).unwrap();
        let read =
            |frames, is_wanted| true_peak_of_m4a(file.path(), SAMPLE_RATE, frames, |_| is_wanted);
        assert!(read(frames, true).is_ok());
        let stopped = read(frames, false);
        assert!(matches!(stopped, Err(MediaError::Cancelled)));
        let says = |frames| read(frames, true).unwrap_err().to_string();
        assert!(says(frames + 1_024).contains("Check the free space"));
        let completed = Cell::new(false);
        let result = true_peak_of_m4a(file.path(), SAMPLE_RATE, frames - 1, |fraction| {
            completed.set(completed.get() || fraction == 1.0);
            true
        });
        assert!(result.is_err());
        assert!(!completed.get());
        let whole = fs::read(file.path()).unwrap();
        for left in [whole.len() / 2, whole.len() - 100] {
            fs::write(file.path(), &whole[..left]).unwrap();
            assert!(says(frames).contains("Check the free space"), "{left}");
        }
    }

    #[test]
    fn m4a_progress_goes_forward_across_all_passes() {
        use std::cell::RefCell;

        for (rate, _) in RATES {
            let file = TemporaryFile::new("part");
            let mut samples = tone(&[(-23.0, 2)]);
            let fractions = RefCell::new(Vec::new());
            write(
                file.path(),
                &mut samples,
                format(FileKind::M4a, rate),
                None,
                Normalize::On,
                true,
                |fraction| {
                    fractions
                        .borrow_mut()
                        .push((fraction, file.path().is_file()));
                    true
                },
            )
            .unwrap();
            let fractions = fractions.into_inner();
            assert!(
                fractions.iter().map(|&(f, _)| f).is_sorted(),
                "{rate:?}: {fractions:?}"
            );
            assert_eq!(fractions.last(), Some(&(1.0, true)));
            assert!(fractions.iter().all(|&(f, exists)| exists || f < 1.0));
            for written in [false, true] {
                let mut pass = fractions
                    .iter()
                    .filter_map(|&(f, exists)| (exists == written).then_some(f));
                let first = pass.next().unwrap();
                assert!(pass.any(|f| f > first), "{rate:?}: {fractions:?}");
            }
        }
    }

    #[test]
    fn the_size_of_an_m4a_file_is_known_before() {
        let file = TemporaryFile::new("part");
        for (rate, hz) in RATES {
            for seconds in [5, 60] {
                let mut seed = 1_u32;
                let mut song = tone(&[(-12.0, seconds)]);
                // An encoder needs all its bits for noise.
                for sample in &mut song {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    *sample += 0.05 * (seed as i32 as f32 / i32::MAX as f32);
                }
                let (chosen, off) = (format(FileKind::M4a, rate), Normalize::Off);
                write(file.path(), &mut song, chosen, None, off, true, |_| true).unwrap();
                let bytes = fs::metadata(file.path()).unwrap().len() as f64;
                let share = bytes / chosen.expected_bytes(f64::from(seconds as u32));
                assert!(
                    (0.93..1.07).contains(&share),
                    "{hz} Hz, {seconds} s: {share}"
                );
            }
        }
    }

    #[test]
    fn an_m4a_file_says_its_levels_and_reaches_its_target() {
        let file = TemporaryFile::new("part");
        for (rate, hz) in RATES {
            let chosen = format(FileKind::M4a, rate);
            let mut samples = tone(&[(-36.0, 10), (-23.0, 60), (-36.0, 10)]);
            let off = Normalize::Off;
            let written =
                write(file.path(), &mut samples, chosen, None, off, true, |_| true).unwrap();
            let said = written.1.unwrap();
            assert!((said.loudness_lufs + 23.0).abs() < 0.1, "{hz} Hz: {said:?}");
            let mut read = Vec::new();
            read_chunks(file.path(), hz as f64, |samples, _| {
                read.extend_from_slice(samples);
                true
            })
            .unwrap();
            assert_eq!(read.len(), samples.len());
            let read = loudness(&read, hz);
            assert!((read - said.loudness_lufs).abs() < 0.05, "{hz} Hz: {read}");
            // The encoder makes the hard start of the tone a little higher.
            for (level, mode, expected) in [
                (6.0, Normalize::OverloadProtection, -1.0),
                // Above the target, but under 0 dB.
                (-0.2, Normalize::OverloadProtection, -1.0),
                (-3.0, Normalize::OverloadProtection, -3.0),
                (-30.0, Normalize::On, -1.0),
            ] {
                let mut samples = tone(&[(level, 5)]);
                let written = write(file.path(), &mut samples, chosen, None, mode, true, |_| {
                    true
                });
                let said = written.unwrap().1.unwrap().true_peak_dbtp;
                assert!(
                    (said - expected).abs() < 0.3,
                    "{hz} Hz, {level}: {said} dBTP"
                );
            }
        }
    }
}
