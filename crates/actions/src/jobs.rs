//! Session owns the render queue. Only take results belonging to this desk.
use crate::{
    Desk, Problem,
    actions::{Act, Action, action},
    names::Thing,
    stage::{Regions, Stage, TrackRef},
    words::Position,
};
use moss_model::{SlotId, TrackId};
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
    action::<Bounce>(
        "bounce_in_place",
        "Files",
        r#"{"regions":"r3","name":"Printed"}"#,
    ),
    action::<Export>("export", "Files", r#"{"from":"1","to":"2"}"#),
    action::<Measure>("measure", "Files", r#"{"from":"1","to":"2"}"#),
];
pub(crate) enum Work {
    Parameter(SlotId, u32, f64),
    Place(BounceSource, InPlaceOptions),
    Export(Option<BounceSource>, BounceRange),
    Measure(Option<TrackId>, BounceRange, usize),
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

/// Measure peak, RMS and spectrum in dBFS for a track after pan or the full mix. Send alone.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Measure {
    track: Option<TrackRef>,
    from: Option<Position>,
    to: Option<Position>,
}
impl Act for Measure {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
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
    Rendering(JobId, Option<(Temporary, usize)>),
    Reading(Arc<AtomicUsize>, mpsc::Receiver<Result<Value, String>>),
}
struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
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
    pub fn start(&mut self, s: &mut Session, work: Work) -> Result<Option<u64>, Problem> {
        let mut temporary = None;
        let job = match work {
            Work::Parameter(id, p, v) => {
                s.set_plugin_parameter(id, p, v)
                    .map_err(|e| Problem::new(e.to_string()))?;
                return Ok(None);
            }
            Work::Place(src, options) => s.bounce_in_place(src, options),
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
                let temp = Temporary(folder(
                    std::env::temp_dir(),
                    &format!("moss-measure-{}", std::process::id()),
                )?);
                let result = render(
                    s,
                    &temp.0,
                    track.map(|id| BounceSource::Tracks(vec![id])),
                    range,
                );
                temporary = Some((temp, frames));
                result
            }
        }
        .map_err(|e| Problem::new(e.to_string()))?;
        self.next += 1;
        self.pending
            .insert(self.next, Pending::Rendering(job, temporary));
        Ok(Some(self.next))
    }
}

impl Desk {
    /// After Session::tick, poll one job. The final result or failure is returned once.
    pub fn job(&mut self, s: &mut Session, number: u64) -> Result<Value, Problem> {
        let pending = self
            .jobs
            .pending
            .remove(&number)
            .ok_or_else(|| Problem::new("choose a pending job number from perform"))?;
        let running =
            |fraction: Option<f32>| json!({"job":number,"progress":fraction,"finished":false});
        let done = |result: Result<Value, String>| {
            json!({
                "job":number, "finished":true,
                "result":result.as_ref().ok(), "error":result.as_ref().err()
            })
        };
        match pending {
            Pending::Rendering(id, temp) => {
                if let Some((_, job)) = s.bounce_jobs().find(|(other, _)| *other == id) {
                    let scale = if temp.is_some() { 0.8 } else { 1. };
                    self.jobs
                        .pending
                        .insert(number, Pending::Rendering(id, temp));
                    return Ok(running(job.fraction.map(|v| v * scale)));
                }
                let result = s.take_finished_job(id).ok_or_else(|| {
                    Problem::new("the session result has already been collected. Poll Desk before take_finished")
                })?;
                let result = match result {
                    Ok(r) => r,
                    Err(e) => return Ok(done(Err(e))),
                };
                if let Some((temp, frames)) = temp {
                    let path = result
                        .files
                        .first()
                        .ok_or_else(|| Problem::new("render the range again to get a file"))?
                        .clone();
                    let progress = Arc::new(AtomicUsize::new(0));
                    let worker = progress.clone();
                    let (send, receive) = mpsc::channel();
                    std::thread::Builder::new()
                        .name("Measure".into())
                        .spawn(move || {
                            let answer = meter::measure(&path, frames, &worker);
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
                    "tracks":tracks, "regions":regions, "files":result.files,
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
            Some(Pending::Rendering(id, _)) => s.cancel(*id),
            Some(Pending::Reading(progress, _)) => {
                progress.store(usize::MAX, Relaxed);
                true
            }
            None => false,
        }
    }
}
