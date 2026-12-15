//! Session owns the render queue. Only take results belonging to this desk.
use crate::{
    Desk, Problem,
    actions::{Act, Action, action},
    names::Thing,
    stage::{Regions, Stage, TrackRef},
    words::Position,
};
use moss_model::{ClipId, SlotId, TrackId, TrackKind};
use moss_session::{AgentEdit, FileImport, GainMethod, GainProcess, GainTarget};
use moss_session::{
    BounceRange, BounceSource, ExportOptions, FilesPerBounce, Format, InPlaceOptions, JobId,
    Session, SourceAction,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::Relaxed},
    mpsc,
};

mod meter;

pub(crate) const ACTIONS: &[Action] = &[
    action::<Slice>("slice_region", "Sampler", r#"{"region":"r3","at":"hits"}"#),
    action::<Normalize>(
        "normalize_regions",
        "Regions",
        r#"{"regions":"r3","peak_dbfs":-3}"#,
    ),
    action::<Audio>(
        "import_audio",
        "Files",
        r#"{"path":"/path/to/Clicks.wav","at":"1"}"#,
    ),
    action::<Midi>(
        "import_midi",
        "Files",
        r#"{"path":"/path/to/Keys.mid","at":"1"}"#,
    ),
    action::<Bounce>(
        "bounce_in_place",
        "Files",
        r#"{"regions":"r3","name":"Printed"}"#,
    ),
    action::<Export>("export", "Files", r#"{"from":"1","to":"2"}"#),
    action::<Measure>("measure", "Files", r#"{"from":"1","to":"2"}"#),
];
pub(crate) enum Local {
    Solo { on: bool, linked: bool },
    Arm { on: bool, linked: bool },
    Inputs(moss_model::InputChannels),
}

impl Local {
    pub fn apply(
        self,
        s: &mut Session,
        tracks: &[TrackId],
        names: &mut crate::names::Names,
        report: &mut Value,
    ) -> Result<(), Problem> {
        let armed = |session: &Session| {
            session
                .project()
                .strips_in_order()
                .into_iter()
                .filter(|t| session.track_state(t.id).armed)
                .map(|t| t.id)
                .collect::<std::collections::BTreeSet<_>>()
        };
        let before = armed(s);
        match self {
            Self::Solo { on, linked } => {
                crate::actions::groups::solo(s, tracks, on, linked, names, report);
                return Ok(());
            }
            Self::Arm { on, linked } => {
                let active = s.groups_active();
                s.set_groups_active(linked);
                let result = s.arm_for_recording(tracks, tracks[0], on, false);
                s.set_groups_active(active);
                result
            }
            Self::Inputs(input) => s.set_track_inputs(tracks, input),
        }
        .map_err(|e| Problem::new(e.to_string()))?;
        let after = armed(s);
        report["tracks"] = tracks
            .iter()
            .map(|&id| {
                let mut state =
                    json!({"track":names.of(Thing::Track(id)),"armed":after.contains(&id)});
                if s.project()
                    .track(id)
                    .is_some_and(|t| t.kind == TrackKind::Audio)
                {
                    let input = s.track_input(id);
                    state["first"] = json!(input.first + 1);
                    state["stereo"] = json!(input.stereo);
                }
                state
            })
            .collect();
        report["moved_with"] = before
            .symmetric_difference(&after)
            .filter(|id| !tracks.contains(id))
            .map(|&id| json!({"track":names.of(Thing::Track(id)),"armed":after.contains(&id)}))
            .collect();
        Ok(())
    }
}

pub(crate) enum Work {
    Slice(ClipId, moss_session::SliceAt),
    Sample(PathBuf, SlotId),
    Import(PathBuf, Option<TrackId>, i64, bool),
    Normalize(Vec<ClipId>, GainTarget),
    Levels(ClipId),
    Parameter(SlotId, u32, f64),
    Local(Vec<TrackId>, Local),
    Place(BounceSource, InPlaceOptions),
    Export(Option<BounceSource>, BounceRange),
    Measure(Option<TrackId>, BounceRange, usize),
}

/// Import an audio file at a song position, on a new audio track unless specified.
/// Give an absolute path supplied by the person. Send alone and poll job.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Audio {
    path: PathBuf,
    at: Position,
    track: Option<TrackRef>,
}

/// Import a MIDI file on new tracks, using its tempo and meter only in an empty song.
/// Give an absolute path supplied by the person. Send alone and poll job.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Midi {
    path: PathBuf,
    at: Position,
}

impl Act for Audio {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let track = self.track.map(|t| s.track(&t)).transpose()?;
        if track.as_ref().is_some_and(|t| t.kind != TrackKind::Audio) {
            return Err(Problem::new(
                "Choose an audio track or omit track to create one.",
            ));
        }
        import(s, self.path, self.at, track.map(|t| t.id), false)
    }
}
impl Act for Midi {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        import(s, self.path, self.at, None, true)
    }
}
fn import(
    s: &mut Stage,
    path: PathBuf,
    at: Position,
    track: Option<TrackId>,
    midi: bool,
) -> Result<Value, Problem> {
    check_path(&path)?;
    *s.work = Some(Work::Import(path, track, at.read(s.bars())?, midi));
    Ok(json!({"queued":true}))
}

pub(crate) fn check_path(path: &std::path::Path) -> Result<(), Problem> {
    if !path.is_absolute()
        || path
            .components()
            .any(|p| p.as_os_str().as_encoded_bytes().starts_with(b"."))
    {
        return Err(Problem::new(
            "Give the absolute path to a file outside hidden folders.",
        ));
    }
    Ok(())
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Cuts {
    Hits,
    Flex,
}

/// Render an unmuted recording with effects onto a new Sampler track. Map up to 92 slices from C1 and write matching notes. Mute the original. Send alone and poll job.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Slice {
    region: String,
    /// Default hits. Use flex to cut at existing Flex markers.
    at: Option<Cuts>,
}
impl Act for Slice {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let clip = s.region(&self.region)?;
        if clip.kind != TrackKind::Audio || clip.muted {
            return Err(Problem::new("Choose an unmuted audio region."));
        }
        let at = match self.at.unwrap_or(Cuts::Hits) {
            Cuts::Hits => moss_session::SliceAt::Hits,
            Cuts::Flex => moss_session::SliceAt::Flex,
        };
        *s.work = Some(Work::Slice(clip.id, at));
        Ok(json!({"queued":true}))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Group {
    All,
    PerTrack,
    Individually,
}
/// Normalize audio region gain by peak in dBFS or integrated loudness in LUFS.
/// Choose one target. Default applies equal gain to all. Send alone and poll job.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Normalize {
    regions: Regions,
    peak_dbfs: Option<f64>,
    loudness_lufs: Option<f64>,
    group: Option<Group>,
}
impl Act for Normalize {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let (method, level) = match (self.peak_dbfs, self.loudness_lufs) {
            (Some(v), None) => (GainMethod::Peak, v),
            (None, Some(v)) => (GainMethod::Loudness, v),
            _ => return Err(Problem::new("Give either peak_dbfs or loudness_lufs.")),
        };
        let process = match self.group.unwrap_or(Group::All) {
            Group::All => GainProcess::AllEqually,
            Group::PerTrack => GainProcess::PerTrackEqually,
            Group::Individually => GainProcess::Individually,
        };
        let chosen = s.regions(&self.regions)?;
        let mut ids = vec![];
        for c in &chosen.clips {
            if c.kind == TrackKind::Audio {
                ids.push(c.id)
            } else {
                s.leave_out(&chosen, c, "Choose audio regions for normalization.".into())?;
            }
        }
        if ids.is_empty() {
            return Err(Problem::new("Choose audio regions for normalization."));
        }
        *s.work = Some(Work::Normalize(
            ids,
            GainTarget {
                method,
                level,
                process,
            },
        ));
        Ok(json!({"queued":true}))
    }
}

fn source(
    s: &mut Stage,
    tracks: Option<Vec<TrackRef>>,
    regions: Option<Regions>,
) -> Result<Option<BounceSource>, Problem> {
    match (tracks, regions) {
        (Some(tracks), None) => Ok(Some(BounceSource::Tracks(s.tracks(&tracks)?))),
        (None, Some(regions)) => {
            let chosen = s.regions(&regions)?;
            let mut ids = vec![];
            for c in &chosen.clips {
                if c.muted {
                    s.leave_out(&chosen, c, "unmute this region to render it".into())?;
                } else {
                    ids.push(c.id);
                }
            }
            if ids.is_empty() {
                return Err(Problem::new("choose unmuted regions to render"));
            }
            Ok(Some(BounceSource::Regions(ids)))
        }
        (None, None) => Ok(None),
        _ => Err(Problem::new("choose tracks or regions, not both")),
    }
}
fn range(s: &Stage, from: Option<Position>, to: Option<Position>) -> Result<(i64, i64), Problem> {
    let a = from.map_or(Ok(0), |p| p.read(s.bars()))?;
    let b = to.map_or(Ok(s.project().end()), |p| p.read(s.bars()))?;
    if b <= a {
        return Err(Problem::new("choose a range with its end after its start"));
    }
    Ok((a, b))
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Original {
    Mute,
    Leave,
    Delete,
}
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Per {
    One,
    Track,
    Region,
}
/// Bounce tracks or regions in place to new audio tracks. Send alone. The job completes after ticks.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Bounce {
    tracks: Option<Vec<TrackRef>>,
    regions: Option<Regions>,
    name: Option<String>,
    /// Default mute.
    original: Option<Original>,
    /// Default one combined file.
    files: Option<Per>,
    include_volume_pan: Option<bool>,
    include_tail: Option<bool>,
    bypass_effects: Option<bool>,
}
impl Act for Bounce {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let src = source(s, self.tracks, self.regions)?
            .ok_or_else(|| Problem::new("choose tracks or regions to bounce"))?;
        let mut options = InPlaceOptions {
            name: self.name.unwrap_or_default(),
            source: match self.original.unwrap_or(Original::Mute) {
                Original::Leave => SourceAction::Leave,
                Original::Mute => SourceAction::Mute,
                Original::Delete => SourceAction::Delete,
            },
            files: match self.files.unwrap_or(Per::One) {
                Per::One => FilesPerBounce::One,
                Per::Track => FilesPerBounce::Track,
                Per::Region => FilesPerBounce::Region,
            },
            ..Default::default()
        };
        options.render.include_volume_pan = self.include_volume_pan.unwrap_or(false);
        options.render.include_tail = self.include_tail.unwrap_or(true);
        options.render.bypass_effects = self.bypass_effects.unwrap_or(false);
        *s.work = Some(Work::Place(src, options));
        Ok(json!({"queued":true}))
    }
}

/// Export the mix or individual tracks or regions as WAV files in the project. Send alone.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Export {
    tracks: Option<Vec<TrackRef>>,
    regions: Option<Regions>,
    from: Option<Position>,
    to: Option<Position>,
}
impl Act for Export {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let (a, b) = range(s, self.from, self.to)?;
        *s.work = Some(Work::Export(
            source(s, self.tracks, self.regions)?,
            BounceRange::Ticks(a, b),
        ));
        Ok(json!({"queued":true}))
    }
}

/// Measure LUFS, peak, RMS and spectrum for a mix or track after pan, including region gain and fades.
/// Track and region measurements ignore solo. A mix includes solo.
/// A region alone excludes gain, fades and spectrum. MIDI notes that began before from stay silent. Send alone.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Measure {
    /// One complete audio region. Omit track, from and to.
    region: Option<String>,
    track: Option<TrackRef>,
    from: Option<Position>,
    to: Option<Position>,
}
impl Act for Measure {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        if let Some(region) = self.region {
            if self.track.is_some() || self.from.is_some() || self.to.is_some() {
                return Err(Problem::new(
                    "Give one region alone, or a mix or track range.",
                ));
            }
            let clip = s.region(&region)?;
            if clip.kind != TrackKind::Audio {
                return Err(Problem::new("Choose an audio region to measure."));
            }
            *s.work = Some(Work::Levels(clip.id));
            return Ok(json!({"queued":true}));
        }
        let (a, b) = range(s, self.from, self.to)?;
        let track = self.track.map(|t| s.track(&t)).transpose()?.map(|t| t.id);
        let frames = s.project().tempo().frames_between(a, b).round() as usize;
        *s.work = Some(Work::Measure(track, BounceRange::Ticks(a, b), frames));
        Ok(json!({"queued":true}))
    }
}

#[derive(Default)]
pub(crate) struct Jobs {
    next: u64,
    pending: BTreeMap<u64, Pending>,
}
enum Pending {
    Sample(Box<FileImport>, SlotId, u64),
    Import(Box<FileImport>, u64),
    Cancelled,
    Levels(JobId, Option<u64>),
    Rendering(JobId, Option<(Temporary, usize)>, Option<u64>),
    Reading(Arc<AtomicUsize>, mpsc::Receiver<Result<Value, String>>),
}
struct Temporary(PathBuf, Vec<PathBuf>);
impl Drop for Temporary {
    fn drop(&mut self) {
        // Only remove our private render. Never recursively delete a project folder.
        for path in &self.1 {
            let _ = std::fs::remove_file(path);
        }
        let _ = std::fs::remove_dir(&self.0);
    }
}
// A new directory keeps both mix paths and names chosen by export_tracks private.
fn folder(base: PathBuf, prefix: &str) -> Result<PathBuf, Problem> {
    for number in 1.. {
        let path = base.join(format!("{prefix} {number}"));
        match std::fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(Problem::new(format!("choose a writable folder. {e}"))),
        }
    }
    Err(Problem::new("choose a new folder"))
}
fn render(
    s: &mut Session,
    path: &std::path::Path,
    src: Option<BounceSource>,
    range: BounceRange,
) -> Result<JobId, moss_session::SessionError> {
    let mut options = ExportOptions {
        format: Format::Float32,
        range,
        ..Default::default()
    };
    options.render.include_volume_pan = true;
    match src {
        Some(BounceSource::Tracks(ids)) => s.export_tracks(&ids, path, options),
        Some(BounceSource::Regions(ids)) => s.export_regions(&ids, path, options),
        None => s.bounce(&path.join("Mix.wav"), range, options.format),
    }
}
impl Jobs {
    pub fn start(
        &mut self,
        s: &mut Session,
        work: Work,
        by: AgentEdit,
        names: &mut crate::names::Names,
        report: &mut Value,
    ) -> Result<Option<u64>, Problem> {
        let step = by.agent.task;
        let mut place = None;
        let mut temporary = None;
        let job = match work {
            Work::Local(tracks, action) => {
                action.apply(s, &tracks, names, report)?;
                return Ok(None);
            }
            Work::Parameter(id, p, v) => {
                s.set_plugin_parameter_for(id, p, v, by)
                    .map_err(|e| Problem::new(e.to_string()))?;
                return Ok(None);
            }
            Work::Slice(clip, at) => {
                place = Some(step);
                s.slice_region_for(clip, at, Some(by))
            }
            Work::Sample(path, slot) => {
                let job = FileImport::start(s, path, None, 0, false, by);
                return Ok(self.queue(Pending::Sample(Box::new(job), slot, step)));
            }
            Work::Import(path, track, at, midi) => {
                let job = FileImport::start(s, path, track, at, midi, by);
                return Ok(self.queue(Pending::Import(Box::new(job), step)));
            }
            Work::Levels(clip) => {
                let id = s.levels(clip).map_err(|e| Problem::new(e.to_string()))?;
                return Ok(self.queue(Pending::Levels(id, None)));
            }
            Work::Normalize(ids, target) => {
                let id = s
                    .normalize_regions_for(&ids, target, Some(by))
                    .map_err(|e| Problem::new(e.to_string()))?;
                return Ok(self.queue(Pending::Levels(id, Some(step))));
            }
            Work::Place(src, options) => {
                place = Some(step);
                s.bounce_in_place_for(src, options, Some(by))
            }
            Work::Export(src, range) => {
                let base = s
                    .path()
                    .ok_or_else(|| Problem::new("save the project before exporting"))?;
                let dest = folder(base, "Export")?;
                let result = render(s, &dest, src, range);
                if result.is_err() {
                    let _ = std::fs::remove_dir(dest);
                }
                result
            }
            Work::Measure(track, range, frames) => {
                let temp = Temporary(
                    folder(
                        s.path()
                            .ok_or_else(|| Problem::new("Save the project before measuring."))?,
                        &format!("moss-measure-{}", std::process::id()),
                    )?,
                    Vec::new(),
                );
                let result = s.render_measurement(&temp.0, track, range);
                temporary = Some((temp, frames));
                result
            }
        }
        .map_err(|e| Problem::new(e.to_string()))?;
        Ok(self.queue(Pending::Rendering(job, temporary, place)))
    }
    fn queue(&mut self, pending: Pending) -> Option<u64> {
        self.next += 1;
        self.pending.insert(self.next, pending);
        Some(self.next)
    }
}

impl Desk {
    /// After Session::tick, poll one job. The final result or failure is returned once.
    pub fn job(&mut self, s: &mut Session, number: u64) -> Result<Value, Problem> {
        let pending =
            self.jobs.pending.remove(&number).ok_or_else(|| {
                Problem::new("use a pending job number returned by do or measure")
            })?;
        let running =
            |fraction: Option<f32>| json!({"job":number,"progress":fraction,"finished":false});
        let done = |result: Result<Value, String>| {
            json!({
                "job":number, "finished":true,
                "result":result.as_ref().ok(), "error":result.as_ref().err()
            })
        };
        match pending {
            Pending::Cancelled => Ok(done(Err("Cancelled".into()))),
            Pending::Sample(task, slot, step) => {
                let Some(result) = task.poll_zone(s, slot) else {
                    let progress = task.progress();
                    self.jobs
                        .pending
                        .insert(number, Pending::Sample(task, slot, step));
                    return Ok(running(Some(progress)));
                };
                let answer = result.map(|id| {
                    json!({"step":step, "zone":self.names().of(Thing::Zone(id)),
                           "slot":self.names().of(Thing::Slot(slot))})
                });
                Ok(done(answer.map_err(|e| e.to_string())))
            }
            Pending::Import(task, step) => {
                let Some(result) = task.poll(s) else {
                    let progress = task.progress();
                    self.jobs
                        .pending
                        .insert(number, Pending::Import(task, step));
                    return Ok(running(Some(progress)));
                };
                Ok(done(
                    result
                        .map(|ids| {
                            let tracks = ids
                                .iter()
                                .filter_map(|id| s.project().clip(*id))
                                .map(|c| self.names().of(Thing::Track(c.track)))
                                .collect::<Vec<_>>();
                            let regions = ids
                                .into_iter()
                                .map(|id| self.names().of(Thing::Region(id)))
                                .collect::<Vec<_>>();
                            json!({"step":step,"tracks":tracks,"regions":regions})
                        })
                        .map_err(|e| e.to_string()),
                ))
            }
            Pending::Levels(id, step) => {
                let Some(result) = s.take_level_job(id) else {
                    self.jobs.pending.insert(number, Pending::Levels(id, step));
                    return Ok(running(s.level_progress(id)));
                };
                Ok(done(result.map(|levels| {
                    let Some(step) = step else {
                        // Session::levels measures exactly one region.
                        let (&clip, level) = levels
                            .regions
                            .first_key_value()
                            .expect("every completed single-region measurement has a level");
                        let db = |v: f64| v.is_finite().then(|| (v * 10.).round() / 10.);
                        return json!({
                            "region":self.names().of(Thing::Region(clip)),
                            "peak_dbfs":db(level.peak_dbfs),
                            "rms_dbfs":db(20.*level.rms.log10()),
                            "loudness_lufs":db(level.loudness_lufs)
                        });
                    };
                    let mut names = |ids: Vec<ClipId>| {
                        ids.into_iter()
                            .map(|id| self.names().of(Thing::Region(id)))
                            .collect::<Vec<_>>()
                    };
                    let changed = s.history().iter().any(|h| {
                        h.author.person == s.editor().me()
                            && h.author.agent.as_ref().is_some_and(|a| a.task == step)
                    });
                    json!({
                        "step":changed.then_some(step),
                        "limited":names(levels.limited),
                        "skipped":names(levels.skipped),
                        "measured":levels.regions.len()
                    })
                })))
            }
            Pending::Rendering(id, temp, step) => {
                if let Some((_, job)) = s.bounce_jobs().find(|(other, _)| *other == id) {
                    let scale = if temp.is_some() { 0.8 } else { 1. };
                    self.jobs
                        .pending
                        .insert(number, Pending::Rendering(id, temp, step));
                    return Ok(running(job.fraction.map(|v| v * scale)));
                }
                let result = s.take_finished_job(id).ok_or_else(|| {
                    Problem::new("the session result has already been collected. Poll Desk before take_finished")
                })?;
                let result = match result {
                    Ok(r) => r,
                    Err(e) => return Ok(done(Err(e))),
                };
                if let Some((mut temp, frames)) = temp {
                    temp.1 = result.files;
                    let [path] = temp.1.as_slice() else {
                        return Err(Problem::new(
                            "Render the range again to get one measurement file.",
                        ));
                    };
                    let path = path.clone();
                    let progress = Arc::new(AtomicUsize::new(0));
                    let worker = progress.clone();
                    let (send, receive) = mpsc::channel();
                    std::thread::Builder::new()
                        .name("Measure".into())
                        .spawn(move || {
                            let answer =
                                meter::measure(&path, frames, &worker).map(|mut levels| {
                                    levels["remarks"] = json!(result.remarks);
                                    levels
                                });
                            drop(temp);
                            let _ = send.send(answer);
                        })
                        .map_err(|e| Problem::new(format!("try measuring again. {e}")))?;
                    self.jobs
                        .pending
                        .insert(number, Pending::Reading(progress, receive));
                    return Ok(running(Some(0.8)));
                }
                let tracks: Vec<_> = result
                    .tracks
                    .iter()
                    .map(|id| self.names().of(Thing::Track(*id)))
                    .collect();
                let regions: Vec<_> = result
                    .regions
                    .iter()
                    .map(|id| self.names().of(Thing::Region(*id)))
                    .collect();
                Ok(done(Ok(json!({
                    "step":step, "tracks":tracks, "regions":regions, "files":result.files,
                    "remarks":result.remarks,
                    "recordings":result.recordings.iter().map(ToString::to_string).collect::<Vec<_>>()
                }))))
            }
            Pending::Reading(progress, rx) => match rx.try_recv() {
                Ok(answer) => Ok(done(answer)),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Ok(done(Err("measure again in a shorter range".into())))
                }
                Err(mpsc::TryRecvError::Empty) => {
                    let fraction = progress.load(Relaxed).min(100) as f32 / 500.;
                    self.jobs
                        .pending
                        .insert(number, Pending::Reading(progress, rx));
                    Ok(running(Some(0.8 + fraction)))
                }
            },
        }
    }
    /// Cancel this desk's job. Poll it once more for the final status.
    pub fn cancel(&mut self, s: &mut Session, number: u64) -> bool {
        match self.jobs.pending.get(&number) {
            Some(Pending::Import(..) | Pending::Sample(..)) => {
                self.jobs.pending.insert(number, Pending::Cancelled);
                true
            }
            Some(Pending::Cancelled) => false,
            Some(Pending::Levels(id, _) | Pending::Rendering(id, ..)) => s.cancel(*id),
            Some(Pending::Reading(progress, _)) => {
                progress.store(usize::MAX, Relaxed);
                true
            }
            None => false,
        }
    }
}
