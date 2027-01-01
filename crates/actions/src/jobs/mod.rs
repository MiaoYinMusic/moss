//! Session owns the render queue. Job numbers belong to one open project.
use crate::{
    ActionRunner, Problem,
    action_context::{ActionContext, Regions, TrackRef},
    actions::{Act, Action, action, presets::PresetWork},
    musical_input::{Position, pitch},
    short_ids::Thing,
};
use moss_project_model::{ClipId, SlotId, TrackId, TrackKind, Zone, ZoneId};
use moss_project_session::eq_bands::ThresholdFromSound;
use moss_project_session::{
    AgentEdit, FileImport, FileState, GainMethod, GainProcess, GainTarget, Joined, MatchLoudness,
    SampleSearch,
};
use moss_project_session::{
    BounceRange, BounceSource, ExportOptions, FileFormat, FileKind, FileRate, FilesPerBounce,
    Format, InPlaceOptions, JobId, Late, NameTemplate, NamedRange, NamedRanges, SavingTemplate,
    Session, SessionError, SourceAction, Template,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

mod freezing;
mod measure;
mod meter;
use freezing::Freezing;
use measure::Measure;

pub(crate) const ACTIONS: &[Action] = &[
    action::<Capture>("capture_midi", "Regions", "{}"),
    action::<Slice>("slice_region", "Sampler", r#"{"region":"r3","at":"hits"}"#),
    action::<Normalize>(
        "normalize_regions",
        "Regions",
        r#"{"regions":"r3","true_peak_dbtp":-3}"#,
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
    action::<SaveTemplate>("save_template", "Files", r#"{"name":"Rock"}"#),
    action::<Measure>("measure", "Files", r#"{"from":"1","to":"2"}"#),
];
pub(crate) enum Local {
    Solo { on: bool, linked: bool },
    Arm { on: bool, linked: bool },
    Inputs(moss_project_model::InputChannels),
    Monitor(bool),
}

impl Local {
    /// These prepare a recording. They can also be the end of a request, because a failure
    /// leaves the edits before them as they are.
    pub fn may_follow_edits(&self) -> bool {
        !matches!(self, Self::Solo { .. })
    }

    pub fn apply(
        self,
        s: &mut Session,
        tracks: &[TrackId],
        names: &mut crate::short_ids::ShortIds,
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
            Self::Monitor(on) => s.monitor_tracks(tracks, on),
        }
        .map_err(|e| {
            let ids = tracks
                .iter()
                .map(|&id| names.of(Thing::Track(id)))
                .collect::<Vec<_>>();
            refused(e, &format!("{} — ", ids.join(", ")))
        })?;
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
                    state["monitoring"] = json!(s.track_state(id).monitoring);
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
    Slice(ClipId, moss_project_session::SliceAt, bool),
    /// The last is the zone that it takes turns with.
    Sample(PathBuf, SlotId, Option<ZoneId>),
    Search(Search),
    Import(Vec<PathBuf>, Option<TrackId>, i64, bool),
    Normalize(Vec<ClipId>, GainTarget),
    Levels(ClipId, std::ops::Range<i64>),
    Parameters(SlotId, Vec<(u32, f64)>),
    Preset(PresetWork),
    TakeOver(Vec<SlotId>),
    Capture,
    Freeze(Vec<TrackId>),
    Unfreeze(Vec<TrackId>),
    Local(Vec<TrackId>, Local),
    Join {
        ids: Vec<ClipId>,
        flatten: bool,
    },
    Place(BounceSource, InPlaceOptions, bool),
    Export(Option<BounceSource>, ExportOptions, NameTemplate, bool),
    Measure(Box<measure::Plan>),
    Template(String, bool),
    Threshold(SlotId, u16),
    Match(SlotId),
}

/// What a thread listens for in the samples of a Sampler.
#[derive(Clone, Copy)]
pub(crate) enum Search {
    Loop(ZoneId),
    Pitches(SlotId),
}

impl Search {
    fn start(self, s: &Session, by: AgentEdit) -> Result<SampleSearch, SessionError> {
        match self {
            Self::Loop(zone) => s.find_loop(zone, Some(by)),
            Self::Pitches(slot) => s.map_by_pitch(slot, Some(by)),
        }
    }

    /// What it has set.
    fn answer(
        self,
        s: &Session,
        names: &mut crate::short_ids::ShortIds,
        left_out: &[ZoneId],
        step: Option<u64>,
    ) -> Value {
        let project = s.project();
        match self {
            Self::Loop(id) => {
                let zone = project.zone(id).map(|(_, zone)| *zone);
                let seconds = |frames, zone: &Zone| crate::musical_input::seconds(frames, zone.end);
                json!({
                    "step": step,
                    "zone": names.of(Thing::Zone(id)),
                    "loop_seconds": zone.and_then(|zone| {
                        let (start, end) = zone.sustain?;
                        Some([seconds(start, &zone), seconds(end, &zone)])
                    }),
                    "crossfade_seconds": zone.map(|zone| seconds(zone.crossfade, &zone)),
                })
            }
            Self::Pitches(slot) => {
                let zones = project.sounds_in_order(slot).map(|sound| {
                    let zone = sound.zone;
                    let mut row = json!({
                        "zone": names.of(Thing::Zone(sound.id)),
                        "root": pitch(zone.root),
                        "cents": zone.cents,
                        "keys": [pitch(zone.keys.0), pitch(zone.keys.1)],
                    });
                    if let Some(first) = sound.turn_of {
                        row["round_robin_of"] = json!(names.of(Thing::Zone(first)));
                    }
                    row
                });
                let mut answer = json!({"step": step, "zones": zones.collect::<Vec<_>>()});
                if !left_out.is_empty() {
                    let rows = left_out.iter().map(|&id| {
                        let sound = project.sound(id);
                        let reason = match sound.map(|sound| s.file_state(sound.zone.file)) {
                            Some(FileState::Missing) => "Its file has not arrived.",
                            Some(FileState::Damaged) => "Its file is damaged.",
                            Some(FileState::Unsupported(reason)) => reason,
                            _ => "Its file, or one that takes turns with it, could not be read.",
                        };
                        json!({"zone": names.of(Thing::Zone(id)), "reason": reason})
                    });
                    answer["left_out"] = rows.collect();
                }
                answer
            }
        }
    }
}

/// Capture as Recording. Keep what the person played on a MIDI keyboard or with
/// Musical Typing during the latest playback, even after stopping. Starting playback
/// or moving the playhead during playback clears the previous performance. Returns
/// the region IDs in regions. Fails if nothing new was played. Send alone.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Capture {}

impl Act for Capture {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        *s.work = Some(Work::Capture);
        Ok(json!({}))
    }
}

/// Import audio at a song position. Give path with an optional track, or paths
/// for 1 to 64 new tracks in order, all together in one step.
/// Give an absolute path supplied by the person. Send alone and poll job.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Audio {
    path: Option<PathBuf>,
    paths: Option<Vec<PathBuf>>,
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
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let paths = match (self.path, self.paths) {
            (Some(path), None) => vec![path],
            (None, Some(paths)) if self.track.is_none() && (1..=64).contains(&paths.len()) => paths,
            _ => {
                return Err(Problem::new(
                    "Give path with an optional track, or paths with 1 to 64 files and no track.",
                ));
            }
        };
        let track = self.track.map(|t| s.track(&t)).transpose()?;
        if let Some(t) = &track
            && t.kind != TrackKind::Audio
        {
            let name = s.name_of(Thing::Track(t.id));
            return Err(Problem::new(format!(
                "{name} cannot hold recordings. Choose an audio track or omit track to create one."
            )));
        }
        import(s, paths, self.at, track.map(|t| t.id), false)
    }
}
impl Act for Midi {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        import(s, vec![self.path], self.at, None, true)
    }
}
fn import(
    s: &mut ActionContext,
    paths: Vec<PathBuf>,
    at: Position,
    track: Option<TrackId>,
    midi: bool,
) -> Result<Value, Problem> {
    for path in &paths {
        check_path(path)?;
    }
    *s.work = Some(Work::Import(paths, track, at.read(s.bars())?, midi));
    Ok(json!({"queued":true}))
}

pub(crate) fn check_path(path: &Path) -> Result<(), Problem> {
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
    /// Allow older sounds. The source recording must be available when rendered.
    #[serde(default)]
    without_missing: bool,
    region: String,
    /// Default hits. Use flex to cut at existing Flex markers.
    at: Option<Cuts>,
}
impl Act for Slice {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let clip = s.region(&self.region)?;
        if clip.kind != TrackKind::Audio || clip.muted {
            return Err(Problem::new(format!(
                "{} — Choose an unmuted audio region.",
                self.region
            )));
        }
        let at = match self.at.unwrap_or(Cuts::Hits) {
            Cuts::Hits => moss_project_session::SliceAt::Hits,
            Cuts::Flex => moss_project_session::SliceAt::Flex,
        };
        *s.work = Some(Work::Slice(clip.id, at, self.without_missing));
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
/// Replace region gains by true peak in dBTP or integrated loudness in LUFS.
/// Choose one target. The default group "all" gives every region the same gain,
/// replacing the previous balance. Send alone and poll job.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Normalize {
    regions: Regions,
    true_peak_dbtp: Option<f64>,
    loudness_lufs: Option<f64>,
    group: Option<Group>,
}
impl Act for Normalize {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let (method, level) = match (self.true_peak_dbtp, self.loudness_lufs) {
            (Some(v), None) => (GainMethod::Peak, v),
            (None, Some(v)) => (GainMethod::Loudness, v),
            _ => {
                return Err(Problem::new("Give either true_peak_dbtp or loudness_lufs."));
            }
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
    s: &mut ActionContext,
    tracks: Option<Vec<TrackRef>>,
    regions: Option<Regions>,
    range: Option<(i64, i64)>,
) -> Result<Option<BounceSource>, Problem> {
    match (tracks, regions) {
        (Some(tracks), None) => Ok(Some(BounceSource::Tracks(s.tracks(&tracks)?))),
        (None, Some(regions)) => {
            let chosen = s.regions(&regions)?;
            let mut ids = vec![];
            for c in &chosen.clips {
                if c.muted {
                    s.leave_out(&chosen, c, "unmute this region to render it".into())?;
                } else if range.is_some_and(|(from, to)| c.start >= to || c.repeats_until <= from) {
                    s.leave_out(
                        &chosen,
                        c,
                        "Outside the export range. Choose another range, or another from and to."
                            .into(),
                    )?;
                } else {
                    ids.push(c.id);
                }
            }
            if ids.is_empty() {
                return Err(Problem::new("choose unmuted regions in the render range"));
            }
            Ok(Some(BounceSource::Regions(ids)))
        }
        (None, None) => Ok(None),
        _ => Err(Problem::new("choose tracks or regions, not both")),
    }
}
fn range(
    s: &ActionContext,
    from: Option<Position>,
    to: Option<Position>,
) -> Result<(i64, i64), Problem> {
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
    /// Allow missing, downloading or outdated audio. Default false.
    #[serde(default)]
    without_missing: bool,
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
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let src = source(s, self.tracks, self.regions, None)?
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
        *s.work = Some(Work::Place(src, options, self.without_missing));
        Ok(json!({"queued":true}))
    }
}

#[derive(Clone, Copy, PartialEq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum File {
    Wav,
    M4a,
}
// As the buttons in File > Bounce.
#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Named {
    Song,
    Cycle,
    Selected,
}
impl Named {
    fn place(self, s: &ActionContext) -> Result<(i64, i64), Problem> {
        let pointing = s.pointing;
        let ranges = NamedRanges::of(s.project(), pointing.cycle, &pointing.regions);
        let (name, missing) = match self {
            Self::Song => (NamedRange::Song, "The song has no regions. Add one first."),
            Self::Cycle => (
                NamedRange::Cycle,
                "There is no cycle range. Use from and to, or ask the person to drag one in the ruler.",
            ),
            Self::Selected => (
                NamedRange::Regions,
                "No regions are selected. Use from and to, or ask the person to select some.",
            ),
        };
        ranges.get(name).ok_or_else(|| Problem::new(missing))
    }
}
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Level {
    Off,
    OverloadProtection,
    On,
}

/// Export WAV or M4A files in the project. Track stems include faders and the mix tail, even with from/to.
/// Choose strips feeding Stereo Out, including returns. Muted strips export alone. The answer has
/// the loudness and the true peak of each file. Send alone.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Export {
    /// Allow missing, downloading or outdated audio. Default false.
    #[serde(default)]
    without_missing: bool,
    tracks: Option<Vec<TrackRef>>,
    regions: Option<Regions>,
    /// In place of from and to: song, the cycle, also while it is off, or selected, which is the
    /// time from the first start to the last end of the regions that the person has selected.
    range: Option<Named>,
    from: Option<Position>,
    to: Option<Position>,
    /// How each file of tracks or regions is called: text, {name} and {number}, the one that a
    /// person sees beside the track, such as 02. Hidden buses come after them. Default {name}.
    name: Option<String>,
    /// Default wav. m4a is AAC with 256 kbit/s, and only a Mac can write it.
    file: Option<File>,
    /// 16, 24 or 32 (float), only for wav. Default 32.
    bits: Option<u32>,
    /// 44100 or 48000. Default 48000.
    sample_rate: Option<u32>,
    /// A wav file says its tempo, beats and time signature, for programs that look for loops.
    /// A file in which the tempo changes says nothing, and remarks tells it.
    #[serde(default)]
    include_tempo: bool,
    /// To a true peak of 0 dBTP, or -1 for m4a. overload_protection only turns down what is
    /// above it. Default off.
    normalize: Option<Level>,
}
impl Export {
    fn format(&self) -> Result<FileFormat, Problem> {
        let kind = match (self.file, self.bits) {
            (Some(File::M4a), None) => FileKind::M4a,
            (Some(File::M4a), Some(_)) => {
                return Err(Problem::new("An m4a file has no bits. Leave them out."));
            }
            (_, Some(16)) => FileKind::Wav(Format::Pcm16),
            (_, Some(24)) => FileKind::Wav(Format::Pcm24),
            (_, None | Some(32)) => FileKind::Wav(Format::Float32),
            _ => return Err(Problem::new("Choose 16, 24 or 32 bits.")),
        };
        let rate = match self.sample_rate {
            Some(44_100) => FileRate::Hz44100,
            None | Some(48_000) => FileRate::Hz48000,
            _ => return Err(Problem::new("Choose a sample_rate of 44100 or 48000.")),
        };
        if kind == FileKind::M4a && self.include_tempo {
            return Err(Problem::new(
                "Only a wav file can say its tempo. Leave include_tempo out.",
            ));
        }
        let format = FileFormat { kind, rate };
        format.check()?;
        Ok(format)
    }
}
impl Act for Export {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let format = self.format()?;
        let (a, b) = match self.range {
            None => range(s, self.from, self.to)?,
            Some(named) if self.from.is_none() && self.to.is_none() => named.place(s)?,
            Some(_) => return Err(Problem::new("Give either range or from and to.")),
        };
        let mut options = ExportOptions {
            range: BounceRange::Ticks(a, b),
            format,
            include_tempo: self.include_tempo,
            ..Default::default()
        };
        options.render.normalize = match self.normalize {
            None | Some(Level::Off) => moss_project_session::Normalize::Off,
            Some(Level::OverloadProtection) => moss_project_session::Normalize::OverloadProtection,
            Some(Level::On) => moss_project_session::Normalize::On,
        };
        let template = match &self.name {
            None => NameTemplate::default(),
            Some(_) if self.tracks.is_none() && self.regions.is_none() => {
                return Err(Problem::new(
                    "The mix is always called Mix. Use name with tracks or regions.",
                ));
            }
            Some(name) => name.parse().map_err(|_| {
                Problem::new("Put name together from your own text, {name} and {number}.")
            })?,
        };
        let source = source(s, self.tracks, self.regions, Some((a, b)))?;
        options.render.include_volume_pan = true;
        options.render.include_tail = matches!(source, Some(BounceSource::Tracks(_)));
        *s.work = Some(Work::Export(
            source,
            options,
            template,
            self.without_missing,
        ));
        Ok(json!({"queued":true}))
    }
}

/// Save the project as it is now as a template, which a person can begin new projects with.
/// It has no history. The project does not change. Send alone and poll job.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SaveTemplate {
    /// Shown in File > New from Template. Not a path.
    name: String,
    /// Replace a template of this name. Default false. Nobody can undo that.
    #[serde(default)]
    replace: bool,
}
impl Act for SaveTemplate {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        // Only the session knows where they are.
        let name = Template::named(Path::new(""), &self.name)?.name;
        *s.work = Some(Work::Template(name, self.replace));
        Ok(json!({"queued":true}))
    }
}

/// What the session says about the targets that `prefix` names.
fn refused(error: SessionError, prefix: &str) -> Problem {
    let why = Problem::from(error);
    Problem {
        text: format!("{prefix}{}", why.text),
        ..why
    }
}

fn save_template(s: &mut Session, name: &str, replace: bool) -> Result<SavingTemplate, Problem> {
    let mut template = s.template(name)?;
    if let Some(old) = template.existing() {
        if !replace {
            return Err(Problem::new(format!(
                r#"There is already a template named “{}”. Choose another name, or ask the person and set "replace":true."#,
                old.name
            )));
        }
        template = old;
    }
    let copy = s.copy_for(&template)?;
    match copy.missing() {
        0 => Ok(SavingTemplate::start(copy, replace)),
        files => Err(Problem::new(format!(
            "Files of the others have not arrived yet ({files}). \
             Wait until everything is here, and save the template then."
        ))),
    }
}

type Trash = fn(&Path) -> Result<(), String>;

#[derive(Default)]
pub(crate) struct Jobs {
    next: u64,
    owners: BTreeMap<u64, (moss_project_model::PersonId, String)>,
    microphone_denied: Option<&'static str>,
    trash: Option<Trash>,
    finished: std::collections::VecDeque<(u64, Value)>,
    pending: BTreeMap<u64, Pending>,
    /// Who has saved which templates, and with which [`lost_settings`](SavingTemplate), for the
    /// window.
    templates: Vec<(String, String, String)>,
}
enum Pending {
    Template(SavingTemplate),
    Plugin(std::rc::Rc<std::cell::RefCell<Value>>),
    Sample(Box<FileImport>, SlotId, Option<ZoneId>, u64),
    Search(Box<SampleSearch>, Search, u64),
    Import(Box<FileImport>, u64, Option<TrackId>),
    Cancelled,
    Freezing(Freezing),
    Threshold(Box<ThresholdFromSound>, SlotId, u64),
    Match(Box<MatchLoudness>, SlotId, u64),
    Levels(JobId, Option<u64>, String),
    Rendering(
        JobId,
        Option<Box<meter::Results>>,
        Option<u64>,
        String,
        RenderNotes,
    ),
}
const SOLO: &str = "The mix follows local solo.";
const ANYWAY: &str = r#"To render anyway, set "without_missing":true."#;

#[derive(Default)]
struct RenderNotes {
    remarks: Vec<String>,
    // Only warn about side chains if the print actually replaced their source.
    sources: BTreeMap<TrackId, Vec<ClipId>>,
    listeners: Vec<(TrackId, SlotId, TrackId)>,
}

impl RenderNotes {
    fn bounce(
        p: &moss_project_model::Project,
        src: &BounceSource,
        options: &InPlaceOptions,
        names: &mut crate::short_ids::ShortIds,
    ) -> Self {
        let mut notes = Self::default();
        let mut selected = BTreeSet::new();
        let mut tracks = BTreeSet::new();
        match src {
            BounceSource::Regions(ids) => {
                selected.extend(ids.iter().copied());
                tracks.extend(ids.iter().filter_map(|&id| p.clip(id).map(|c| c.track)));
            }
            BounceSource::Tracks(ids) => {
                tracks.extend(p.with_subtracks(ids));
                selected.extend(tracks.iter().flat_map(|&t| p.clips_on(t).map(|c| c.id)));
            }
        }
        if options.source != SourceAction::Leave {
            // The print of a listener already has what its side chain did.
            let is_printed = |id| {
                let mut clips = p.clips_on(id);
                tracks.contains(&id) && clips.all(|c| c.muted || selected.contains(&c.id))
            };
            for track in p.strips_in_order() {
                if is_printed(track.id) {
                    continue;
                }
                for slot in p.slots(track.id) {
                    if let Some(source) = slot.side_chain.filter(|id| tracks.contains(id)) {
                        notes.listeners.push((track.id, slot.id, source));
                        notes.sources.entry(source).or_insert_with(|| {
                            p.with_subtracks(&[source])
                                .into_iter()
                                .flat_map(|t| p.clips_on(t))
                                .filter(|c| !c.muted && selected.contains(&c.id))
                                .map(|c| c.id)
                                .collect()
                        });
                    }
                }
            }
        }
        if options.files == FilesPerBounce::Region || matches!(src, BounceSource::Regions(_)) {
            notes.split_notes(p, &selected, options.files, names);
        }
        notes
    }

    fn split_notes(
        &mut self,
        p: &moss_project_model::Project,
        selected: &BTreeSet<ClipId>,
        files: FilesPerBounce,
        names: &mut crate::short_ids::ShortIds,
    ) {
        let mut ends = BTreeMap::new();
        let midi = || {
            p.clips()
                .filter(|c| !c.muted && c.kind == TrackKind::Instrument)
        };
        let key = |c: &moss_project_model::Clip, edge| {
            (
                c.track,
                c.source,
                c.midi_origin(),
                c.sound_from,
                c.pinned,
                edge,
            )
        };
        for left in midi() {
            ends.insert(key(left, left.end()), left);
        }
        let mut held = Vec::new();
        for right in midi() {
            let Some(left) = ends.get(&key(right, right.start)) else {
                continue;
            };
            let (a, b) = (selected.contains(&left.id), selected.contains(&right.id));
            if !(a || b) || (a && b && files != FilesPerBounce::Region) {
                continue;
            }
            let edge = right.source_start;
            if p.notes(left.source)
                .iter()
                .any(|n| n.start < edge && n.end() > edge)
            {
                held.push((right.start, left.id, right.id));
            }
        }
        if held.is_empty() {
            return;
        }
        held.sort();
        let mut pairs: Vec<_> = (held.iter().take(8))
            .map(|&(_, a, b)| {
                let (a, b) = (names.of(Thing::Region(a)), names.of(Thing::Region(b)));
                format!("from {a} into {b}")
            })
            .collect();
        if held.len() > pairs.len() {
            pairs.push(format!("{} more", held.len() - pairs.len()));
        }
        self.remarks.push(format!(
            r#"Notes are held {}. Releases may overlap. Bounce both sides together with files "one" to keep the sound."#,
            pairs.join(", ")
        ));
    }

    fn finish(
        mut self,
        p: &moss_project_model::Project,
        names: &mut crate::short_ids::ShortIds,
    ) -> Vec<String> {
        for (track, slot, source) in self.listeners {
            if p.slot(slot).is_some()
                && (p.track(source).is_none()
                    || self.sources[&source]
                        .iter()
                        .any(|&id| p.clip(id).is_none_or(|c| c.muted)))
            {
                let (track, slot, source) = (
                    names.of(Thing::Track(track)),
                    names.of(Thing::Slot(slot)),
                    names.of(Thing::Track(source)),
                );
                self.remarks.push(format!(
                    "{track} {slot} lost side chain audio from {source}."
                ));
            }
        }
        self.remarks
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
    options: ExportOptions,
    template: &NameTemplate,
) -> Result<JobId, moss_project_session::SessionError> {
    match src {
        Some(source) => s.export_named(source, path, options, template),
        None => {
            let name = format!("Mix.{}", options.format.extension());
            s.bounce_as(&path.join(name), options)
        }
    }
}

fn changed(s: &Session, step: u64) -> bool {
    s.history().iter().any(|h| {
        h.author.person == s.editor().me()
            && h.author.agent.as_ref().is_some_and(|a| a.task == step)
    })
}

impl Jobs {
    pub fn start(
        &mut self,
        s: &mut Session,
        work: Work,
        by: AgentEdit,
        names: &mut crate::short_ids::ShortIds,
        report: &mut Value,
    ) -> Result<Option<u64>, Problem> {
        let owner = (s.editor().me(), by.agent.name.clone());
        if self.pending.len() >= 32
            && !matches!(
                work,
                Work::Local(..) | Work::Parameters(..) | Work::Capture | Work::Preset(..)
            )
        {
            return Err(Problem::new(
                "Wait for a job to finish before starting another.",
            ));
        }
        let step = by.agent.task;
        let mut place = None;
        let targets = match &work {
            Work::Slice(id, ..) | Work::Levels(id, _) => vec![Thing::Region(*id)],
            Work::Search(Search::Loop(id)) => vec![Thing::Zone(*id)],
            Work::Search(Search::Pitches(id)) => vec![Thing::Slot(*id)],
            Work::Normalize(ids, _) | Work::Join { ids, .. } => {
                ids.iter().copied().map(Thing::Region).collect()
            }
            Work::Place(src, ..) | Work::Export(Some(src), ..) => match src {
                BounceSource::Tracks(ids) => ids.iter().copied().map(Thing::Track).collect(),
                BounceSource::Regions(ids) => ids.iter().copied().map(Thing::Region).collect(),
            },
            _ => vec![],
        };
        let prefix = if targets.is_empty() {
            String::new()
        } else {
            let more = match targets.len() {
                n @ 9.. => format!(" and {} more", n - 8),
                _ => String::new(),
            };
            let ids: Vec<_> = (targets.into_iter().take(8))
                .map(|id| names.of(id))
                .collect();
            format!("{}{more} — ", ids.join(", "))
        };
        let mut missing = match &work {
            Work::Place(src, options, false) => {
                s.unavailable_for_render(Some(src), BounceRange::Song, Some(options))
            }
            Work::Export(src, options, _, false) => {
                s.unavailable_for_render(src.as_ref(), options.range, None)
            }
            Work::Slice(id, _, false) => s.unavailable_for_sample(*id),
            _ => Ok(Vec::new()),
        }
        .map_err(|e| Problem::new(format!("{prefix}{e}")))?;
        if let Work::Export(None, options, ..) = &work
            && let BounceRange::Ticks(from, to) = options.range
        {
            missing.retain(|(track, _)| s.project().needed_in_mix(*track, (from, to)));
        }
        let late = match &work {
            Work::Place(_, _, true) | Work::Export(.., true) | Work::Slice(_, _, true) => {
                Some(Late::GoOn)
            }
            Work::Place(..) | Work::Export(..) | Work::Slice(..) => Some(Late::Refuse(ANYWAY)),
            _ => None,
        };
        // First what no waiting brings.
        missing.sort_by_key(|(_, audio)| audio.percent().is_some());
        if let Some((_, audio)) = missing.first() {
            let files: BTreeSet<_> = missing.iter().map(|(_, audio)| audio.file).collect();
            let hint = if let Work::Slice(id, ..) = work
                && let Some(clip) = s.project().clip(id)
                && missing.iter().any(|(track, _)| *track == clip.track)
            {
                r#""without_missing":true still requires the source recording."#
            } else {
                ANYWAY
            };
            return Err(Problem::new(format!(
                "{prefix}{} {hint}",
                audio.message_with_total(files.len())
            )));
        }
        let mut measurements = None;
        let mut notes = RenderNotes::default();
        let solo = || {
            s.project()
                .strips_in_order()
                .iter()
                .any(|track| s.track_state(track.id).soloed)
        };
        let job = match work {
            Work::Local(tracks, action) => {
                self.prepare(s, &tracks, action, names, report)?;
                return Ok(None);
            }
            Work::Parameters(id, values) => {
                s.set_plugin_parameters_for(id, &values, by)?;
                return Ok(None);
            }
            Work::TakeOver(slots) => {
                s.take_over_plugins_for(&slots, Some(by))?;
                return Ok(None);
            }
            Work::Freeze(tracks) => {
                let freezing = Freezing::start(s, &tracks, names)?;
                return Ok(self.queue(owner, Pending::Freezing(freezing)));
            }
            Work::Unfreeze(tracks) => {
                freezing::unfreeze(s, &tracks, names, report)?;
                return Ok(None);
            }
            Work::Capture => {
                let regions = s.capture_midi_for(Some(by))?;
                report["regions"] = regions
                    .into_iter()
                    .map(|id| names.of(Thing::Region(id)))
                    .collect();
                return Ok(None);
            }
            Work::Slice(clip, at, _) => {
                place = Some(step);
                s.slice_region_for(clip, at, Some(by))
            }
            Work::Sample(path, slot, turn_of) => {
                let job = Box::new(FileImport::start_sample(s, path, by));
                return Ok(self.queue(owner, Pending::Sample(job, slot, turn_of, step)));
            }
            Work::Search(what) => {
                let search = what.start(s, by).map_err(|e| refused(e, &prefix))?;
                return Ok(self.queue(owner, Pending::Search(Box::new(search), what, step)));
            }
            Work::Import(paths, track, at, midi) => {
                let job = FileImport::start_many(s, paths, track, at, midi, by);
                return Ok(self.queue(owner, Pending::Import(Box::new(job), step, track)));
            }
            Work::Levels(clip, range) => {
                let id = s
                    .levels_in(clip, range)
                    .map_err(|e| Problem::new(format!("{prefix}{e}")))?;
                return Ok(self.queue(owner, Pending::Levels(id, None, prefix)));
            }
            Work::Normalize(ids, target) => {
                let id = s
                    .normalize_regions_for(&ids, target, Some(by))
                    .map_err(|e| refused(e, &prefix))?;
                return Ok(self.queue(owner, Pending::Levels(id, Some(step), prefix)));
            }
            Work::Join { ids, flatten } => {
                let joined = if flatten {
                    s.flatten_and_merge(&ids, Some(by))
                } else {
                    s.join_regions(&ids, Some(by))
                };
                match joined {
                    Ok(Joined::Now(regions)) => {
                        if let Some(fields) = report.as_object_mut() {
                            fields.remove("queued");
                        }
                        report["regions"] = regions
                            .into_iter()
                            .map(|id| json!(names.of(Thing::Region(id))))
                            .collect();
                        return Ok(None);
                    }
                    Ok(Joined::Later(id)) => {
                        place = Some(step);
                        Ok(id)
                    }
                    Err(e) => Err(e),
                }
            }
            Work::Place(src, options, _) => {
                place = Some(step);
                notes = RenderNotes::bounce(s.project(), &src, &options, names);
                s.bounce_in_place_for(src, options, Some(by))
            }
            Work::Export(src, options, template, _) => {
                if src.is_none() && solo() {
                    notes.remarks.push(SOLO.into());
                }
                let base = s
                    .path()
                    .ok_or_else(|| Problem::new("save the project before exporting"))?;
                let dest = folder(base, "Export")?;
                let result = render(s, &dest, src, options, &template);
                if let Ok(id) = result {
                    s.remove_empty_render_folder(id, dest);
                } else {
                    let _ = std::fs::remove_dir(dest);
                }
                result
            }
            Work::Template(name, replace) => {
                let saving = save_template(s, &name, replace)?;
                return Ok(self.queue(owner, Pending::Template(saving)));
            }
            Work::Threshold(slot, band) => {
                let listening = ThresholdFromSound::start(s, slot, band, Some(by))?;
                let pending = Pending::Threshold(Box::new(listening), slot, step);
                return Ok(self.queue(owner, pending));
            }
            Work::Match(slot) => {
                let matching = Box::new(MatchLoudness::start(s, slot, Some(by))?);
                return Ok(self.queue(owner, Pending::Match(matching, slot, step)));
            }
            Work::Preset(work) => {
                let nowhere = |_: &Path| Err("There is no Trash here.".into());
                match self.trash {
                    Some(trash) => work.run(s, by, trash, report)?,
                    None => work.run(s, by, nowhere, report)?,
                }
                return Ok(None);
            }
            Work::Measure(mut plan) => {
                if plan.tracks.contains(&TrackId::OUTPUT) && solo() {
                    plan.remarks
                        .insert(SOLO.into(), vec![names.of(Thing::Track(TrackId::OUTPUT))]);
                }
                meter::start(s, plan).map(|(id, results)| {
                    measurements = Some(Box::new(results));
                    id
                })
            }
        }
        .map_err(|e| refused(e, &prefix))?;
        if let Some(late) = late {
            s.set_late(job, late);
        }
        Ok(self.queue(
            owner,
            Pending::Rendering(job, measurements, place, prefix, notes),
        ))
    }

    /// Sets only what belongs to this Mac.
    pub fn prepare(
        &self,
        s: &mut Session,
        tracks: &[TrackId],
        action: Local,
        names: &mut crate::short_ids::ShortIds,
        report: &mut Value,
    ) -> Result<(), Problem> {
        if let Some(reason) = self.microphone_denied {
            let inputs = match action {
                Local::Arm { on: true, linked } => s.recording_inputs(tracks, tracks[0], linked)?,
                Local::Monitor(true) => tracks.to_vec(),
                _ => Vec::new(),
            };
            if !inputs.is_empty() {
                let ids = (inputs.into_iter()).map(|id| names.of(Thing::Track(id)));
                let ids = ids.collect::<Vec<_>>().join(", ");
                return Err(Problem::new(format!("{ids} — {reason}")));
            }
        }
        action.apply(s, tracks, names, report)
    }

    fn queue(
        &mut self,
        owner: (moss_project_model::PersonId, String),
        pending: Pending,
    ) -> Option<u64> {
        self.next += 1;
        self.owners.insert(self.next, owner);
        self.pending.insert(self.next, pending);
        Some(self.next)
    }
}

impl ActionRunner {
    pub fn plugin_job(
        &self,
        s: &Session,
        state: std::rc::Rc<std::cell::RefCell<Value>>,
    ) -> Result<u64, Problem> {
        let mut jobs = self.shared.jobs.borrow_mut();
        if jobs.pending.len() >= 32 {
            return Err(Problem::new("Wait for a job to finish."));
        }
        Ok(jobs
            .queue(
                (s.editor().me(), self.agent.clone()),
                Pending::Plugin(state),
            )
            .unwrap())
    }
    /// Supply the window's decision for live audio. Offline inputs need no permission.
    pub fn set_microphone_denied(&mut self, reason: Option<&'static str>) {
        self.shared.jobs.borrow_mut().microphone_denied = reason;
    }

    /// Only the window knows how a file gets into the Trash.
    pub fn set_trash(&mut self, trash: Trash) {
        self.shared.jobs.borrow_mut().trash = Some(trash);
    }

    /// For a job number that is missing or unknown.
    pub fn choose_job(&self, s: &Session) -> Problem {
        let jobs: Vec<_> = self
            .shared
            .jobs
            .borrow()
            .pending
            .keys()
            .filter(|&&n| self.owns(s, n))
            .map(u64::to_string)
            .collect();
        let list = if jobs.is_empty() {
            "none".into()
        } else {
            jobs.join(", ")
        };
        Problem::new(format!(
            r#"Give a job number from do or measure, for example {{"job":1}}. Outstanding jobs: {list}."#
        ))
    }

    /// After Session::tick, poll one job. Keep the last 100 completions, including failures.
    pub fn job(&mut self, s: &mut Session, number: u64) -> Result<Value, Problem> {
        if self.owns(s, number)
            && let Some(answer) =
                self.shared
                    .jobs
                    .borrow_mut()
                    .poll(&mut self.shared.names.borrow_mut(), s, number)
        {
            return Ok(answer);
        }
        Err(self.choose_job(s))
    }

    fn owns(&self, s: &Session, number: u64) -> bool {
        self.shared
            .jobs
            .borrow()
            .owners
            .get(&number)
            .is_some_and(|(person, name)| *person == s.editor().me() && *name == self.agent)
    }

    pub fn cancel(&mut self, s: &mut Session, number: u64) -> bool {
        self.owns(s, number) && self.shared.jobs.borrow_mut().cancel(s, number)
    }
}

impl crate::SharedRunnerState {
    /// After every Session::tick, so that jobs go on when nobody asks for them.
    pub fn collect(&self, s: &mut Session) {
        let mut jobs = self.jobs.borrow_mut();
        let pending: Vec<_> = jobs.pending.keys().copied().collect();
        for n in pending {
            jobs.poll(&mut self.names.borrow_mut(), s, n);
        }
    }

    /// The agents and the templates that they have saved since the last call, each with the
    /// plug-ins that did not give their last settings.
    pub fn take_saved_templates(&self) -> Vec<(String, String, String)> {
        std::mem::take(&mut self.jobs.borrow_mut().templates)
    }

    pub fn cancel_jobs(&self, s: &mut Session, agent: Option<&str>) {
        let mut jobs = self.jobs.borrow_mut();
        let pending: Vec<_> = jobs
            .pending
            .keys()
            .copied()
            .filter(|n| agent.is_none_or(|name| jobs.owners[n].1 == name))
            .collect();
        for n in pending {
            jobs.cancel(s, n);
        }
    }
}

impl Jobs {
    fn poll(
        &mut self,
        names: &mut crate::short_ids::ShortIds,
        s: &mut Session,
        number: u64,
    ) -> Option<Value> {
        if let Some((_, answer)) = self.finished.iter().find(|(id, _)| *id == number) {
            return Some(answer.clone());
        }
        let pending = self.pending.remove(&number)?;
        let mut answer = self
            .poll_job(names, s, number, pending)
            .unwrap_or_else(|e| json!({"job":number,"finished":true,"result":null,"error":e.text}));
        if answer["finished"] == true {
            crate::tidy_reply(&mut answer);
            if self.finished.len() == 100
                && let Some((old, _)) = self.finished.pop_front()
            {
                self.owners.remove(&old);
            }
            self.finished.push_back((number, answer.clone()));
        }
        Some(answer)
    }

    fn poll_job(
        &mut self,
        names: &mut crate::short_ids::ShortIds,
        s: &mut Session,
        number: u64,
        pending: Pending,
    ) -> Result<Value, Problem> {
        let running = |fraction: Option<f32>| match fraction {
            Some(value) => json!({"job":number,"progress":value,"finished":false}),
            None => json!({"job":number,"queued":true,"finished":false}),
        };
        let done = |result: Result<Value, String>| {
            json!({
                "job":number, "finished":true,
                "result":result.as_ref().ok(), "error":result.as_ref().err()
            })
        };
        match pending {
            Pending::Plugin(state) => {
                let mut reply = state.borrow().clone();
                reply["job"] = number.into();
                if reply["finished"] != true {
                    self.pending.insert(number, Pending::Plugin(state));
                }
                Ok(reply)
            }
            Pending::Cancelled => Ok(done(Err("Cancelled".into()))),
            Pending::Freezing(mut freezing) => {
                let Some(result) = freezing.poll(s, names) else {
                    let progress = freezing.progress(s);
                    self.pending.insert(number, Pending::Freezing(freezing));
                    return Ok(running(progress));
                };
                Ok(done(result))
            }
            Pending::Threshold(mut listening, slot, step) => {
                let Some(result) = listening.poll(s) else {
                    let progress = listening.progress();
                    let pending = Pending::Threshold(listening, slot, step);
                    self.pending.insert(number, pending);
                    return Ok(running(Some(progress)));
                };
                let slot = names.of(Thing::Slot(slot));
                let answer = result.map(|db| {
                    json!({"step":changed(s, step).then_some(step), "slot":slot, "threshold_db":db})
                });
                Ok(done(answer.map_err(|e| e.to_string())))
            }
            Pending::Match(mut matching, slot, step) => {
                let Some(result) = matching.poll(s) else {
                    let progress = matching.progress();
                    self.pending
                        .insert(number, Pending::Match(matching, slot, step));
                    return Ok(running(Some(progress)));
                };
                let slot = names.of(Thing::Slot(slot));
                let answer = result.map(|db| {
                    json!({"step":changed(s, step).then_some(step), "slot":slot, "makeup_db":db})
                });
                Ok(done(answer.map_err(|e| e.to_string())))
            }
            Pending::Template(saving) => {
                let Some(result) = saving.poll() else {
                    self.pending.insert(number, Pending::Template(saving));
                    return Ok(running(None));
                };
                let saved = match result {
                    Ok(Some(template)) => {
                        let agent = self.owners[&number].1.clone();
                        let lost = saving.lost_settings.clone();
                        let mut result = json!({"template":template.name});
                        if !lost.is_empty() {
                            result["remarks"] = json!([lost]);
                        }
                        self.templates.push((agent, template.name, lost));
                        Ok(result)
                    }
                    Ok(None) => Err("A newer save request superseded this one.".into()),
                    Err(error) => Err(error.to_string()),
                };
                Ok(done(saved))
            }
            Pending::Search(search, what, step) => {
                let Some(result) = search.poll(s) else {
                    let progress = search.progress();
                    self.pending
                        .insert(number, Pending::Search(search, what, step));
                    return Ok(running(Some(progress)));
                };
                let answer = result.map(|changed| {
                    what.answer(s, names, search.left_out(), changed.then_some(step))
                });
                Ok(done(answer.map_err(|e| e.to_string())))
            }
            Pending::Sample(task, slot, turn_of, step) => {
                let Some(result) = task.poll_zone(s, slot, turn_of) else {
                    let progress = task.progress();
                    self.pending
                        .insert(number, Pending::Sample(task, slot, turn_of, step));
                    return Ok(running(Some(progress)));
                };
                let answer = result.map(|id| {
                    json!({"step":step, "zone":names.of(Thing::Zone(id)),
                           "slot":names.of(Thing::Slot(slot))})
                });
                Ok(done(answer.map_err(|e| e.to_string())))
            }
            Pending::Import(task, step, track) => {
                let mut remarks = Vec::new();
                let Some(result) = task.poll_with_remarks(s, &mut remarks) else {
                    let progress = task.progress();
                    self.pending
                        .insert(number, Pending::Import(task, step, track));
                    return Ok(running(Some(progress)));
                };
                Ok(done(
                    result
                        .map(|ids| {
                            let tracks = ids
                                .iter()
                                .filter_map(|id| s.project().clip(*id))
                                .map(|c| names.of(Thing::Track(c.track)))
                                .collect::<Vec<_>>();
                            let regions = ids
                                .into_iter()
                                .map(|id| names.of(Thing::Region(id)))
                                .collect::<Vec<_>>();
                            if let Some(id) = track && s.project().track(id).is_none()
                                && let (Some(new), Some(region)) = (tracks.first(),regions.first()) {
                                let old = names.of(Thing::Track(id));
                                remarks.push(format!("{old} was deleted during import. Recording {region} is on new track {new}."));
                            }
                            json!({"step":step,"tracks":tracks,"regions":regions,"remarks":remarks})
                        })
                        .map_err(|e| e.to_string()),
                ))
            }
            Pending::Levels(id, step, prefix) => {
                let Some(result) = s.take_level_job(id) else {
                    self.pending
                        .insert(number, Pending::Levels(id, step, prefix));
                    return Ok(running(s.level_progress(id)));
                };
                Ok(done(result.map_err(|e| format!("{prefix}{e}")).map(
                    |levels| {
                        let Some(step) = step else {
                            // Session::levels measures exactly one region.
                            let (&clip, level) = levels
                                .regions
                                .first_key_value()
                                .expect("every completed single-region measurement has a level");
                            let db = |v: f64| v.is_finite().then(|| (v * 10.).round() / 10.);
                            return json!({
                                "region":names.of(Thing::Region(clip)),
                                "peak_dbfs":db(level.peak_dbfs),
                                "true_peak_dbtp":db(level.true_peak_dbtp),
                                "rms_dbfs":db(20.*level.rms.log10()),
                                "loudness_lufs":db(level.loudness_lufs)
                            });
                        };
                        let gains = levels
                            .gain_db
                            .into_iter()
                            .map(|(id, db)| (names.of(Thing::Region(id)), db))
                            .collect::<BTreeMap<_, _>>();
                        let mut region_names = |ids: Vec<ClipId>| {
                            ids.into_iter()
                                .map(|id| names.of(Thing::Region(id)))
                                .collect::<Vec<_>>()
                        };
                        json!({
                            "step":changed(s, step).then_some(step),
                            "gain_db":gains, "limited":region_names(levels.limited),
                            "skipped":region_names(levels.skipped),
                            "measured":levels.regions.len()
                        })
                    },
                )))
            }
            Pending::Rendering(id, measurements, step, prefix, notes) => {
                let progress = s
                    .bounce_jobs()
                    .find(|(other, _)| *other == id)
                    .map(|(_, job)| job.fraction)
                    .or_else(|| s.join_progress(id).map(Some));
                if let Some(fraction) = progress {
                    self.pending.insert(
                        number,
                        Pending::Rendering(id, measurements, step, prefix, notes),
                    );
                    return Ok(running(fraction));
                }
                let result = s.take_finished_job(id).ok_or_else(|| {
                    Problem::new("the session result has already been collected. Poll Desk before take_finished")
                })?;
                let result = match result {
                    Ok(r) => r,
                    Err(e) => {
                        return Ok(done(Err(format!("{prefix}{e}"))));
                    }
                };
                if let Some(mut results) = measurements {
                    for (track, text) in result.track_remarks {
                        let name = names.of(Thing::Track(track));
                        let ids = results.remarks.entry(text).or_default();
                        if !ids.contains(&name) {
                            ids.push(name);
                        }
                    }
                    return Ok(done(results.finish()));
                }
                let mut remarks = result.remarks;
                for (track, blocked, reason) in result.absent {
                    let strip = names.of(Thing::Track(blocked));
                    let name = names.of(Thing::Track(track));
                    remarks.push(format!(
                        "{name} exported alone. Absent from the mix ({strip}: {reason})."
                    ));
                }
                remarks.extend(notes.finish(s.project(), names));
                let tracks: Vec<_> = result
                    .tracks
                    .iter()
                    .map(|id| names.of(Thing::Track(*id)))
                    .collect();
                let regions: Vec<_> = result
                    .regions
                    .iter()
                    .map(|id| names.of(Thing::Region(*id)))
                    .collect();
                let mut answer = json!({
                    "step":step, "tracks":tracks, "regions":regions, "files":result.files,
                    "remarks":remarks,
                    "recordings":result.recordings.iter().map(ToString::to_string).collect::<Vec<_>>()
                });
                if !result.levels.is_empty() {
                    // Silence has none.
                    let db = |v: f64| v.is_finite().then(|| (v * 10.).round() / 10.);
                    let levels = result.levels.iter().map(|level| {
                        json!({
                            "loudness_lufs":db(level.loudness_lufs),
                            "true_peak_dbtp":db(level.true_peak_dbtp)
                        })
                    });
                    answer["levels"] = levels.collect();
                }
                Ok(done(Ok(answer)))
            }
        }
    }
    fn cancel(&mut self, s: &mut Session, number: u64) -> bool {
        match self.pending.get(&number) {
            Some(Pending::Plugin(state)) => {
                if state.borrow()["finished"] == true {
                    return false;
                }
                state.replace(json!({"finished":true,"error":"Cancelled"}));
                true
            }
            Some(
                Pending::Import(..)
                | Pending::Sample(..)
                | Pending::Search(..)
                | Pending::Threshold(..)
                | Pending::Match(..),
            ) => {
                self.pending.insert(number, Pending::Cancelled);
                true
            }
            Some(Pending::Template(saving)) if saving.cancel() => {
                self.pending.insert(number, Pending::Cancelled);
                true
            }
            Some(Pending::Cancelled | Pending::Template(_)) => false,
            Some(Pending::Freezing(freezing)) => freezing.cancel(s),
            Some(Pending::Levels(id, ..) | Pending::Rendering(id, ..)) => s.cancel(*id),
            None => false,
        }
    }
}
