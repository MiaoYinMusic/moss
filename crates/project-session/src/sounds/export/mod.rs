//! File > Export and Bounce in Place. Resolve the selection and range once,
//! before the job waits behind any earlier exports.

pub(super) mod bounce;
pub(super) mod bounce_in_place;
pub(super) mod bounce_plan;
pub(super) mod join;
pub(super) mod levels;
mod names;
pub(super) mod offline_plugins;
pub(super) mod true_peak;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use moss_media_files::{Format, WRITES_M4A};
use moss_project_model::{ClipId, FileHash, MAX_TIME, Project, Ticks, TrackId};
use serde::{Deserialize, Serialize};

use crate::{BounceRange, NamedRange, NamedRanges, Session, SessionError};
pub use names::NameTemplate;

/// Why nothing can be bounced in place on this system, if that is so. The new region would be
/// silent, and what it was made from muted.
pub const NO_BOUNCE_IN_PLACE: Option<&str> = match moss_media_files::CANNOT_READ {
    None => None,
    Some(_) if cfg!(windows) => {
        Some("Bounce in Place is not available on Windows yet. Export to a file instead.")
    }
    Some(_) => Some("Bounce in Place is not available on Linux yet. Export to a file instead."),
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct JobId(pub(super) u64);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BounceResult {
    pub tracks: Vec<TrackId>,
    pub regions: Vec<ClipId>,
    /// For joins, which result replaces each selected input region.
    pub joined_from: BTreeMap<ClipId, ClipId>,
    pub files: Vec<PathBuf>,
    /// Of a bounce or an export: one for each of the files.
    pub levels: Vec<FileLevels>,
    pub recordings: Vec<FileHash>,
    pub remarks: Vec<String>,
    /// Exported alone, with the strip that blocks the sound and why.
    pub absent: Vec<(TrackId, TrackId, &'static str)>,
    pub track_remarks: Vec<(TrackId, String)>,
}

/// To a true peak of 0 dBTP. Overload protection only turns down what is above it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Normalize {
    #[default]
    Off,
    OverloadProtection,
    On,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderOptions {
    pub bypass_effects: bool,
    pub include_tail: bool,
    /// Perform the fader, pan and mute curves. Otherwise copy them for in-place audio.
    pub include_volume_pan: bool,
    pub normalize: Normalize,
}

/// What a render does where the sound of somebody else's plug-in is not here as it is
/// now. Without it there is an older one, or none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Late {
    /// Refuses once if it can arrive within seconds. The next bounce goes on with what
    /// is heard, and so does this one while the owner is away. They say so and delete
    /// nothing.
    #[default]
    Wait,
    /// Refuses, and adds how to go on.
    Refuse(&'static str),
    /// Goes on in any case.
    GoOn,
}

/// What a bounce or an export writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileFormat {
    pub kind: FileKind,
    pub rate: FileRate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Wav(Format),
    /// AAC with 256 kbit/s, see [`WRITES_M4A`].
    M4a,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileRate {
    Hz44100,
    Hz48000,
}

impl From<Format> for FileFormat {
    fn from(format: Format) -> Self {
        Self {
            kind: FileKind::Wav(format),
            rate: FileRate::Hz48000,
        }
    }
}

impl FileFormat {
    /// Of the name of its files.
    pub fn extension(self) -> &'static str {
        match self.kind {
            FileKind::Wav(_) => "wav",
            FileKind::M4a => "m4a",
        }
    }

    /// How large a file of this length gets. Exact for WAV, but for its header. The encoder of an
    /// M4A file begins with more than its rate and needs less for a thin sound, down to two
    /// thirds for a single tone. This is measured with a dense one.
    pub fn expected_bytes(self, seconds: f64) -> f64 {
        let frames = seconds
            * match self.rate {
                FileRate::Hz44100 => 44_100.0,
                FileRate::Hz48000 => 48_000.0,
            };
        match self.kind {
            FileKind::Wav(Format::Pcm16) => frames * 4.0,
            FileKind::Wav(Format::Pcm24) => frames * 6.0,
            FileKind::Wav(Format::Float32) => frames * 8.0,
            FileKind::M4a => 60_000.0 + 32_500.0 * seconds,
        }
    }

    pub(super) fn check_wav_frames(
        self,
        frames: u64,
        include_tempo: bool,
    ) -> Result<(), SessionError> {
        if let FileKind::Wav(format) = self.kind {
            let frames = match self.rate {
                FileRate::Hz48000 => frames,
                FileRate::Hz44100 => (frames * 147).div_ceil(160),
            };
            format
                .wav_riff_size(2 * frames, include_tempo)
                .map_err(|_| {
                    SessionError::say(
                        "This range exceeds the 4 GB WAV limit. Choose a shorter range.",
                    )
                })?;
        }
        Ok(())
    }

    /// The highest true peak that Overload Protection leaves alone. On brings it there, but for
    /// what rounding adds.
    pub fn highest_dbtp(self) -> f64 {
        20.0 * self.room().0.log10()
    }

    /// Whether what is above 0 dB gets lost.
    fn cuts_peaks(self) -> bool {
        match self.kind {
            FileKind::Wav(Format::Pcm16 | Format::Pcm24) => true,
            FileKind::Wav(Format::Float32) | FileKind::M4a => false,
        }
    }

    /// Whether this computer can write it.
    pub fn check(self) -> Result<(), SessionError> {
        match self.kind {
            FileKind::M4a if !WRITES_M4A => Err(SessionError::say(
                "M4A files can only be written on a Mac. Choose WAV.",
            )),
            _ => Ok(()),
        }
    }
}

/// What a meter shows for a written file, with its tail. Silence is negative infinity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FileLevels {
    /// Integrated. Also negative infinity below 0.4 seconds.
    pub loudness_lufs: f64,
    /// Before a file of whole numbers cuts it off at 0 dB.
    pub true_peak_dbtp: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct ExportOptions {
    pub range: BounceRange,
    pub format: FileFormat,
    /// A WAV file says its tempo, its beats and its time signature, if the tempo stays the same.
    pub include_tempo: bool,
    pub render: RenderOptions,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            range: BounceRange::Song,
            format: Format::Pcm24.into(),
            include_tempo: false,
            render: RenderOptions::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Destination {
    #[default]
    NewTrack,
    Replace,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilesPerBounce {
    #[default]
    One,
    Track,
    Region,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceAction {
    Leave,
    #[default]
    Mute,
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InPlaceOptions {
    /// Empty chooses the source name with “_bip”.
    pub name: String,
    pub destination: Destination,
    pub files: FilesPerBounce,
    pub source: SourceAction,
    pub tail_in_region: bool,
    pub render: RenderOptions,
}

impl Default for InPlaceOptions {
    fn default() -> Self {
        Self {
            name: String::new(),
            destination: Destination::NewTrack,
            files: FilesPerBounce::One,
            source: SourceAction::Mute,
            tail_in_region: true,
            render: RenderOptions {
                include_tail: true,
                ..RenderOptions::default()
            },
        }
    }
}

impl InPlaceOptions {
    fn changes_sources(&self) -> bool {
        self.source != SourceAction::Leave || self.destination == Destination::Replace
    }
}

#[derive(Clone, Debug)]
pub enum BounceSource {
    Tracks(Vec<TrackId>),
    Regions(Vec<ClipId>),
}

pub(super) struct Piece {
    pub name: String,
    pub range: (Ticks, Ticks),
    pub lead: super::export::bounce_plan::LeadIn,
    pub tracks: Vec<TrackId>,
    pub clips: BTreeSet<ClipId>,
    pub path: Option<PathBuf>,
}

impl Piece {
    fn mix(range: (Ticks, Ticks)) -> Self {
        Self {
            lead: Default::default(),
            name: String::new(),
            path: None,
            range,
            tracks: Vec::new(),
            clips: BTreeSet::new(),
        }
    }

    pub fn output_name(&self) -> &str {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or(&self.name)
    }

    pub fn combined(&self) -> bool {
        self.tracks.len() > 1
    }

    /// Place combined audio alongside the first source, moving out of
    /// folders that would otherwise attenuate only part of the recording.
    pub fn anchor(&self, project: &Project) -> TrackId {
        let first = self.tracks[0];
        let mut after = first;
        for folder in project.remote_faders(first) {
            if self
                .tracks
                .iter()
                .all(|&id| project.remote_faders(id).any(|p| p == folder))
            {
                break;
            }
            after = folder;
        }
        after
    }

    pub fn measured_folder(&self, project: &Project) -> Option<TrackId> {
        match self.tracks.as_slice() {
            [id] if project.stack_kind(*id) == Some(moss_project_model::StackKind::Folder) => {
                Some(*id)
            }
            _ => None,
        }
    }

    pub fn outside_route<'a>(&self, p: &'a Project) -> Option<&'a str> {
        for &bus in &self.tracks {
            let outside = |to| to != bus && !p.ancestors(to).any(|a| a == bus);
            for id in p.descendants(bus) {
                // A send to the stack can coexist with a direct output elsewhere.
                let output = p.track(id).and_then(|t| t.output);
                let sends = p.sends(id).iter().filter(|s| {
                    // Nobody has opened a new send yet.
                    let level = moss_project_model::Automated::Level(s.id);
                    !s.bypassed
                        && (s.level_db > moss_project_model::MIN_VOLUME_DB
                            || p.heard_curve(level).is_some())
                });
                let mut routes = output.into_iter().chain(sends.map(|s| s.to));
                if let Some(to) = routes.find(|&to| outside(to)) {
                    return p.track(to).map(|t| t.name.as_str());
                }
            }
        }
        None
    }

    fn check_replacement(&self, p: &Project, options: &InPlaceOptions) -> Result<(), SessionError> {
        if !options.changes_sources() {
            return Ok(());
        }
        if let Some(name) = self.outside_route(p) {
            return Err(SessionError::Say(format!(
                "A subtrack feeds “{name}” outside the stack. Bounce the subtracks separately, export the stack, or leave the sources for a muted print."
            )));
        }
        for &id in &self.tracks {
            let Some(track) = p.track(id) else { continue };
            if track.kind == moss_project_model::TrackKind::Bus {
                let members = p.with_subtracks(&[id]);
                // A track can steer a compressor in the stack while its own
                // sound goes elsewhere. The print cannot replace that sound.
                let inputs = p.audio_inputs([id]);
                if inputs.iter().any(|t| !members.contains(t))
                    || members
                        .iter()
                        .any(|&t| !inputs.contains(&t) && p.clips_on(t).next().is_some())
                {
                    return Err(SessionError::Say(format!(
                        "“{}” does not play exactly the tracks in its stack. Keep the originals, export it, or bounce its source tracks.",
                        track.name
                    )));
                }
            }
            if (options.render.include_volume_pan || self.combined())
                && p.sends(id)
                    .iter()
                    .any(|s| !s.bypassed && s.tap == moss_project_model::Tap::PreFader)
            {
                return Err(SessionError::Say(format!(
                    "“{}” has a pre-fader send. Bounce one file per track without volume and pan, or bypass the send.",
                    track.name
                )));
            }
        }
        Ok(())
    }

    pub fn all_muted(&self, project: &Project) -> bool {
        self.tracks.iter().all(|&id| {
            project.track(id).is_some_and(|t| t.muted)
                && project
                    .heard_curve(moss_project_model::Automated::Mute(id))
                    .is_none()
        })
    }
}

type AnalysisFor<'a> = dyn Fn(FileHash) -> Result<Arc<super::Analysis>, super::FileState> + 'a;
type Meter = Box<dyn FnOnce(&[f32], usize, &dyn Fn(f32) -> bool) -> Result<(), String> + Send>;
type PrepareMeter = dyn FnMut(&moss_project_model::Editor, &AnalysisFor<'_>) -> Result<Option<Meter>, String>
    + Send;

pub(super) enum Purpose {
    Mix,
    Measure(Box<PrepareMeter>),
    Export,
    Place(Placement),
    Sample(
        super::SampleTarget,
        Option<super::SliceAt>,
        ClipId,
        Option<crate::AgentEdit>,
    ),
    Freeze(super::freeze::Freeze),
}

pub(super) struct Placement {
    pub options: InPlaceOptions,
    pub tracks: bool,
    pub by: Option<crate::AgentEdit>,
}

impl Placement {
    pub fn replaces_tracks(&self) -> bool {
        self.tracks && self.options.destination == Destination::Replace
    }
}

pub(super) struct Request {
    pub pieces: Vec<Piece>,
    pub skipped_muted: bool,
    pub render: RenderOptions,
    pub format: FileFormat,
    pub include_tempo: bool,
    pub purpose: Purpose,
}

impl Request {
    /// Whether this is the mix in front of the stems, which only tells how long they are.
    pub fn is_reference(&self, piece: &Piece) -> bool {
        matches!(self.purpose, Purpose::Export) && piece.tracks.is_empty()
    }
}

impl Session {
    /// What all files of a render will lack, with the tracks that lack it: ask before
    /// the first one is written. No source means the mix, and `place` a bounce in
    /// place, which takes its range from the selection.
    pub fn unavailable_for_render(
        &self,
        source: Option<&BounceSource>,
        range: BounceRange,
        place: Option<&InPlaceOptions>,
    ) -> Result<Vec<(TrackId, super::UnavailableAudio)>, SessionError> {
        let pieces = match (source, place) {
            (None, _) => vec![Piece::mix(self.bounce_range(range)?)],
            (Some(source), Some(place)) => source.pieces(self.project(), place.files, true)?.0,
            (Some(source), None) => self.export_pieces(source, range)?.0,
        };
        let snapshot = super::export::bounce_plan::Snapshot::new(
            &self.core,
            &self.sounds,
            source.is_none(),
            place.is_some(),
        );
        let options = place.map(|o| o.render).unwrap_or_default();
        let found = pieces.iter();
        let found = found.flat_map(|piece| snapshot.unavailable_in(self, piece, options));
        Ok(found.collect())
    }

    /// For a render that was just started. The others have the default.
    pub fn set_late(&mut self, id: JobId, late: Late) {
        if let Some(job) = self.sounds.bouncing.iter_mut().find(|job| job.id == id) {
            *job.late() = late;
        }
    }

    /// See [`Self::bounce_as`].
    pub fn bounce(
        &mut self,
        path: &Path,
        range: BounceRange,
        format: Format,
    ) -> Result<JobId, SessionError> {
        let options = ExportOptions {
            range,
            format: format.into(),
            ..Default::default()
        };
        self.bounce_as(path, options)
    }

    /// Writes the mix, always with its tail and its volume. The save panel has already asked
    /// before replacing one.
    pub fn bounce_as(
        &mut self,
        path: &Path,
        options: ExportOptions,
    ) -> Result<JobId, SessionError> {
        options.format.check()?;
        let range = self.bounce_range(options.range)?;
        // A bare filename has an empty parent and goes in the current directory.
        let exists = |dir: &Path| dir.as_os_str().is_empty() || dir.is_dir();
        if !path.parent().is_some_and(exists) || path.file_name().is_none() {
            return Err(SessionError::say(
                "The folder for the bounce does not exist. Choose another one.",
            ));
        }
        let piece = Piece {
            name: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            path: Some(path.into()),
            ..Piece::mix(range)
        };
        self.enqueue(Request {
            pieces: vec![piece],
            skipped_muted: false,
            purpose: Purpose::Mix,
            format: options.format,
            include_tempo: options.include_tempo,
            render: RenderOptions {
                include_tail: true,
                include_volume_pan: true,
                normalize: options.render.normalize,
                ..Default::default()
            },
        })
    }

    /// One snapshot, one strip at a time in caller order. Stereo Out taps the mix.
    /// Prepare each meter on the session thread. Return None to wait for hit analysis.
    /// The worker receives interleaved stereo, lead-in frames and a progress callback
    /// that returns false on cancellation. No measurement files are created.
    pub fn render_measurements<F>(
        &mut self,
        tracks: &[TrackId],
        range: BounceRange,
        mut prepare: impl FnMut(
            &moss_project_model::Editor,
            &AnalysisFor<'_>,
        ) -> Result<Option<F>, String>
        + Send
        + 'static,
    ) -> Result<JobId, SessionError>
    where
        F: FnOnce(&[f32], usize, &dyn Fn(f32) -> bool) -> Result<(), String> + Send + 'static,
    {
        let range = self.bounce_range(range)?;
        if tracks.is_empty() {
            return Err(SessionError::say("Choose tracks for measurement."));
        }
        let project = self.project();
        let mut pieces = Vec::new();
        for &id in tracks {
            let strip = project
                .track(id)
                .ok_or_else(|| SessionError::say("Choose a track that is still in the song."))?;
            let mix = id == TrackId::OUTPUT;
            let clips = if strip.kind == moss_project_model::TrackKind::Bus {
                let sources = project.upstream([id]);
                project
                    .clips()
                    .filter(|c| sources.contains(&c.track))
                    .map(|c| c.id)
                    .collect()
            } else {
                project.clips_on(id).map(|c| c.id).collect()
            };
            pieces.push(Piece {
                lead: Default::default(),
                name: strip.name.clone(),
                range,
                clips,
                tracks: if mix { vec![] } else { vec![id] },
                path: None,
            });
        }
        self.enqueue(Request {
            pieces,
            skipped_muted: false,
            purpose: Purpose::Measure(Box::new(move |editor, analysis| {
                Ok(prepare(editor, analysis)?.map(|meter| Box::new(meter) as Meter))
            })),
            format: Format::Float32.into(),
            include_tempo: false,
            render: RenderOptions {
                include_volume_pan: true,
                ..Default::default()
            },
        })
    }

    pub fn export_tracks(
        &mut self,
        tracks: &[TrackId],
        folder: &Path,
        options: ExportOptions,
    ) -> Result<JobId, SessionError> {
        let source = BounceSource::Tracks(tracks.to_vec());
        self.export_named(source, folder, options, &NameTemplate::default())
    }

    pub fn export_regions(
        &mut self,
        regions: &[ClipId],
        folder: &Path,
        options: ExportOptions,
    ) -> Result<JobId, SessionError> {
        let source = BounceSource::Regions(regions.to_vec());
        self.export_named(source, folder, options, &NameTemplate::default())
    }

    /// Writes the files that [`Session::export_names`] tells for the same folder.
    pub fn export_named(
        &mut self,
        source: BounceSource,
        folder: &Path,
        options: ExportOptions,
        template: &NameTemplate,
    ) -> Result<JobId, SessionError> {
        options.format.check()?;
        names::check_folder(folder)?;
        let (mut pieces, skipped_muted) = self.export_pieces(&source, options.range)?;
        self.name_files(&mut pieces, Some(folder), template, options.format);
        if matches!(source, BounceSource::Tracks(_))
            && pieces.len() > 1
            && options.render.include_tail
            && options.render.include_volume_pan
            && !options.render.bypass_effects
        {
            // The decay threshold applies to the sum. Measure it once from the same
            // snapshot, without publishing an extra file, see [`Request::is_reference`].
            let mut reference = Piece::mix(pieces[0].range);
            reference.name = "Mix".into();
            pieces.insert(0, reference);
        }
        self.enqueue(Request {
            pieces,
            skipped_muted,
            render: options.render,
            format: options.format,
            include_tempo: options.include_tempo,
            purpose: Purpose::Export,
        })
    }

    /// Each with its part of the range, before assigning file names.
    fn export_pieces(
        &self,
        source: &BounceSource,
        range: BounceRange,
    ) -> Result<(Vec<Piece>, bool), SessionError> {
        let range = self.bounce_range(range)?;
        let (grouping, is_cut) = match source {
            BounceSource::Regions(_) => (FilesPerBounce::Region, true),
            BounceSource::Tracks(_) => (FilesPerBounce::Track, false),
        };
        let (mut pieces, skipped_muted) = source.pieces(self.project(), grouping, false)?;
        for piece in &mut pieces {
            piece.range = match is_cut {
                true => (range.0.max(piece.range.0), range.1.min(piece.range.1)),
                false => range,
            };
            if piece.range.0 >= piece.range.1 {
                return Err(SessionError::say(
                    "A selected region lies outside the range. Choose Song or adjust the cycle.",
                ));
            }
        }
        Ok((pieces, skipped_muted))
    }

    fn bounce_range(&self, range: BounceRange) -> Result<(Ticks, Ticks), SessionError> {
        let named = NamedRanges::of(self.project(), self.core.transport.cycle, &[]);
        let (start, end) = match range {
            BounceRange::Song => named.get(NamedRange::Song).unwrap_or_default(),
            BounceRange::Cycle => named.get(NamedRange::Cycle).ok_or_else(|| {
                SessionError::say("There is no cycle range. Drag one in the ruler first.")
            })?,
            BounceRange::Ticks(start, end) => (start, end),
        };
        if start < 0 || start >= end || end > MAX_TIME {
            return Err(SessionError::say(
                "There is nothing to bounce. Add a region, or choose a valid range.",
            ));
        }
        Ok((start, end))
    }

    pub fn bounce_in_place(
        &mut self,
        source: BounceSource,
        options: InPlaceOptions,
    ) -> Result<JobId, SessionError> {
        self.bounce_in_place_for(source, options, None)
    }

    pub fn bounce_in_place_for(
        &mut self,
        source: BounceSource,
        options: InPlaceOptions,
        by: Option<crate::AgentEdit>,
    ) -> Result<JobId, SessionError> {
        if let Some(why) = NO_BOUNCE_IN_PLACE {
            return Err(SessionError::say(why));
        }
        let tracks = matches!(source, BounceSource::Tracks(_));
        let (mut pieces, skipped_muted) = source.pieces(self.project(), options.files, true)?;
        if options.changes_sources() {
            let tracks = pieces.iter().flat_map(|piece| &piece.tracks).copied();
            let tracks: Vec<_> = tracks.collect();
            let tracks = self.project().with_subtracks(&tracks);
            self.core.editor.check_not_frozen(tracks)?;
        }
        for (index, piece) in pieces.iter_mut().enumerate() {
            piece.check_replacement(self.project(), &options)?;
            piece.name = match options.name.trim() {
                "" => format!("{}_bip", piece.name),
                name if index == 0 => name.to_owned(),
                name => format!("{name} {}", index + 1),
            };
        }
        self.enqueue(Request {
            pieces,
            skipped_muted,
            render: options.render,
            format: Format::Float32.into(),
            include_tempo: false,
            purpose: Purpose::Place(Placement {
                options,
                tracks,
                by,
            }),
        })
    }

    fn enqueue(&mut self, request: Request) -> Result<JobId, SessionError> {
        self.sounds.enqueue(&self.core, request)
    }

    pub fn cancel(&mut self, id: JobId) -> bool {
        self.sounds.cancel(&mut self.core, id)
    }
}

/// Whether a track plays regions, its own or those of tracks that feed it.
pub fn has_regions(project: &Project, id: TrackId) -> bool {
    project
        .audio_inputs(project.controlled_strips(id))
        .into_iter()
        .any(|source| project.clips_on(source).next().is_some())
}

impl BounceSource {
    fn pieces(
        &self,
        project: &Project,
        grouping: FilesPerBounce,
        in_place: bool,
    ) -> Result<(Vec<Piece>, bool), SessionError> {
        let mut skipped_muted = false;
        let missing =
            || SessionError::say("Choose tracks with regions, or select regions to bounce.");
        let mut tracks = Vec::new();
        let mut ids = BTreeSet::new();
        match self {
            Self::Tracks(selected) => {
                for &id in selected {
                    if id == TrackId::OUTPUT || !has_regions(project, id) {
                        let name = project.track(id).map_or("Track", |t| t.name.as_str());
                        return Err(SessionError::Say(format!(
                            "“{name}” has no regions to render separately. Choose a track with regions or a bus with inputs."
                        )));
                    }
                }
                let stacks = selected.iter().any(|&id| project.stack_kind(id).is_some());
                let selected = if stacks {
                    project
                        .track_roots(selected)
                        .into_iter()
                        .flat_map(|id| project.controlled_strips(id))
                        .collect()
                } else {
                    selected.clone()
                };
                for track in selected {
                    if project
                        .track(track)
                        .is_some_and(|t| t.kind == moss_project_model::TrackKind::Bus)
                    {
                        if in_place && grouping == FilesPerBounce::Region {
                            return Err(SessionError::say(
                                "Choose one file per track for a summing stack.",
                            ));
                        }
                    } else if project.clips_on(track).next().is_none() {
                        if stacks {
                            continue;
                        }
                        return Err(missing());
                    }
                    if !tracks.contains(&track) {
                        tracks.push(track);
                    }
                    ids.extend(project.clips_on(track).map(|clip| clip.id));
                }
            }
            Self::Regions(selected) => {
                for &id in selected {
                    let clip = project.clip(id).ok_or_else(missing)?;
                    if clip.muted {
                        skipped_muted = true;
                        continue;
                    }
                    if !tracks.contains(&clip.track) {
                        tracks.push(clip.track);
                    }
                    ids.insert(id);
                }
            }
        }
        let multiple = tracks.len() > 1;
        let mut pieces: Vec<Piece> = Vec::new();
        for track in tracks {
            let strip = project.track(track).ok_or_else(missing)?;
            if project
                .track(track)
                .is_some_and(|t| t.kind == moss_project_model::TrackKind::Bus)
            {
                if grouping == FilesPerBounce::One && multiple {
                    return Err(SessionError::say(
                        "Choose one file per track to keep summing stacks separate.",
                    ));
                }
                let sources = project.upstream([track]);
                let clips: Vec<_> = project
                    .clips()
                    .filter(|c| sources.contains(&c.track))
                    .collect();
                let Some(start) = clips.iter().map(|c| c.start).min() else {
                    continue;
                };
                let end = clips.iter().map(|c| c.repeats_until).max().unwrap_or(start);
                pieces.push(Piece {
                    lead: Default::default(),
                    name: strip.name.clone(),
                    tracks: vec![track],
                    clips: clips.iter().map(|c| c.id).collect(),
                    range: (start, end),
                    path: None,
                });
                continue;
            }
            let mut clips: Vec<_> = project
                .clips_on(track)
                .filter(|c| ids.contains(&c.id))
                .collect();
            clips.sort_by_key(|c| (c.start, c.id));
            for clip in clips {
                let name = match (self, grouping) {
                    (Self::Tracks(_), FilesPerBounce::One | FilesPerBounce::Track) => &strip.name,
                    _ if clip.name.trim().is_empty() => &strip.name,
                    _ => &clip.name,
                };
                if let Some(last) = pieces.last_mut()
                    && (grouping == FilesPerBounce::One
                        || (grouping == FilesPerBounce::Track && last.tracks.contains(&track)))
                {
                    last.range.0 = last.range.0.min(clip.start);
                    last.range.1 = last.range.1.max(clip.repeats_until);
                    last.clips.insert(clip.id);
                    if !last.tracks.contains(&track) {
                        last.tracks.push(track);
                    }
                } else {
                    pieces.push(Piece {
                        lead: Default::default(),
                        name: name.clone(),
                        tracks: vec![track],
                        clips: [clip.id].into(),
                        range: (clip.start, clip.repeats_until),
                        path: None,
                    });
                }
            }
        }
        if matches!(self, Self::Regions(_)) || grouping == FilesPerBounce::Region {
            let crossed: BTreeSet<_> = project
                .clips()
                .filter(|clip| {
                    clip.fade_type != moss_project_model::FadeType::Out && clip.fade_out_ms > 0.
                })
                .map(|clip| clip.track)
                .collect();
            for piece in &mut pieces {
                for &track in &piece.tracks {
                    if !crossed.contains(&track) {
                        continue;
                    }
                    let selected = |c: &moss_project_model::Clip| piece.clips.contains(&c.id);
                    for span in project.render_spans(track, selected, in_place) {
                        let (start, end) = project.span_range(&span);
                        piece.range.0 = piece.range.0.min(start);
                        piece.range.1 = piece.range.1.max(end);
                    }
                }
            }
        }
        if skipped_muted && pieces.is_empty() {
            return Err(SessionError::say(
                "The selected regions are muted. Unmute them first.",
            ));
        }
        if pieces.is_empty() {
            return Err(missing());
        }
        Ok((pieces, skipped_muted))
    }
}

/// Use the spelling macOS gives a file name on disk, including decomposition
/// of accented characters. Keep the original spelling for the actual file.
#[cfg(target_os = "macos")]
pub(super) fn file_key(path: &Path) -> PathBuf {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return path.into();
    };
    let lower = name.to_lowercase();
    if lower.is_ascii() {
        return path.with_file_name(lower);
    }
    use std::ffi::{OsStr, c_void};
    use std::os::unix::ffi::OsStrExt;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithBytes(
            allocator: *const c_void,
            bytes: *const u8,
            len: isize,
            encoding: u32,
            external: u8,
        ) -> *const c_void;
        fn CFStringGetFileSystemRepresentation(
            string: *const c_void,
            buffer: *mut u8,
            size: isize,
        ) -> u8;
        fn CFRelease(object: *const c_void);
    }
    const UTF8: u32 = 0x08000100;
    let mut bytes = vec![0; lower.len() * 4 + 1];
    // SAFETY: Both buffers are valid for the supplied lengths. Core Foundation
    // copies the UTF-8 input. Release the owned string once after conversion.
    let ok = unsafe {
        let value = CFStringCreateWithBytes(
            std::ptr::null(),
            lower.as_ptr(),
            lower.len() as isize,
            UTF8,
            0,
        );
        if value.is_null() {
            return path.with_file_name(lower);
        }
        let ok =
            CFStringGetFileSystemRepresentation(value, bytes.as_mut_ptr(), bytes.len() as isize);
        CFRelease(value);
        ok != 0
    };
    if ok && let Some(end) = bytes.iter().position(|&b| b == 0) {
        path.with_file_name(OsStr::from_bytes(&bytes[..end]))
    } else {
        path.with_file_name(lower)
    }
}

/// Names that differ only in case count as one, as on a Mac, so that a project
/// exports the same file names everywhere.
#[cfg(not(target_os = "macos"))]
pub(super) fn file_key(path: &Path) -> PathBuf {
    match path.file_name().and_then(|n| n.to_str()) {
        Some(name) => path.with_file_name(name.to_lowercase()),
        None => path.into(),
    }
}

impl Session {
    /// The id and progress of each explicit audio job, in queue order.
    pub fn bounce_jobs(&self) -> impl Iterator<Item = (JobId, crate::Job)> + '_ {
        self.sounds.bouncing.iter().map(|b| (b.id, b.job()))
    }

    /// Drain completions after tick signals a change in jobs. One entry per
    /// request, including errors and cancellations.
    pub fn take_finished(&mut self) -> Vec<(JobId, Result<BounceResult, String>)> {
        std::mem::take(&mut self.sounds.finished)
    }

    /// Read just this answer, leaving other callers’ results in the queue.
    pub fn take_finished_job(&mut self, id: JobId) -> Option<Result<BounceResult, String>> {
        let index = self
            .sounds
            .finished
            .iter()
            .position(|(other, _)| *other == id)?;
        Some(self.sounds.finished.remove(index).1)
    }

    pub fn cancel_bounce(&mut self) {
        if let Some(id) = self.sounds.bouncing.front().map(|b| b.id) {
            self.cancel(id);
        }
    }

    pub fn bounce_settings_path(&self) -> PathBuf {
        self.core.profile.folder().join("bounce-in-place")
    }
}
