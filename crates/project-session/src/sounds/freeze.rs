//! A frozen track plays one finished file: what it sounds like in front of its fader, from
//! the start of the song until its last sound has died away. What steers its effects is in that
//! too, also behind its last region.
//!
//! The files are in `<project>/freeze`, and their names say for which track they are and how
//! that sounded. This folder is the only list of frozen tracks. It belongs to one copy of the
//! project, nobody else hears about it, and an older Moss leaves it alone. A file counts as
//! soon as it has such a name, so it gets that when it is complete.
//!
//! That is the folder of Main. Each other alternative has one of its own in there, so nothing
//! that happens in one takes the file of another away. A new alternative begins with copies.
//!
//! `export/bounce.rs` renders the file like any other bounce, and `frozen_tracks.rs` plays it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{fs, io};

use moss_media_files::Format;
use moss_project_model::{ChangeId, Editor, FreezeKey, Project, TrackId, project_file};

use crate::sounds::Sounds;
use crate::sounds::export::{JobId, Piece, Purpose, RenderOptions, Request};
use crate::sounds::plugins::built_in_effects::unknown_in;
use crate::state::Core;
use crate::{SAMPLE_RATE, Session, SessionError};

/// How long its plug-ins may take to tell their settings.
const PATIENCE: Duration = Duration::from_secs(60);
const LONGEST_SECONDS: f64 = 3600.;

/// A track on the way into its file.
pub(super) struct Freeze {
    pub track: TrackId,
    /// How it sounds in the file, as soon as that is known.
    pub key: Option<FreezeKey>,
    /// When its plug-ins were asked for their settings. That happens before the render, and
    /// once more before the file gets its name.
    pub asked: Option<Instant>,
}

const FOLDER: &str = "freeze";

pub(crate) fn folder_in(project: &Path, alternative: ChangeId) -> PathBuf {
    let main = project.join(FOLDER);
    match alternative {
        ChangeId::MAIN => main,
        id => main.join(format!("{:032x}", u128::from_be_bytes(id.to_bytes()))),
    }
}

/// Of an alternative that has its folder in there.
fn main_of(folder: &Path) -> Option<&Path> {
    folder.parent().filter(|around| around.ends_with(FOLDER))
}

/// Makes the folder of an alternative if it is not there.
pub(super) fn make(folder: &Path) -> io::Result<()> {
    main_of(folder).map_or(Ok(()), project_file::directory)?;
    project_file::directory(folder)
}

pub(super) fn name_of(track: TrackId, key: FreezeKey) -> String {
    format!("{:032x}-{key}.wav", track.raw())
}

/// The strips whose plug-ins make the sound in the file of a track: its own, and those that steer
/// it.
pub(super) fn strips_of(project: &Project, track: TrackId) -> BTreeSet<TrackId> {
    let mut strips = project.steering(track);
    strips.insert(track);
    strips
}

/// Which track a file is for, and how that sounded. `None` if it is none of ours.
fn read_name(name: &str) -> Option<(TrackId, FreezeKey)> {
    let (track, key) = name.strip_suffix(".wav")?.split_once('-')?;
    let track = TrackId::from_raw(u128::from_str_radix(track, 16).ok()?);
    let key = key.parse().ok()?;
    (name_of(track, key) == name).then_some((track, key))
}

/// Follows no link.
fn all_in(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    if folder.symlink_metadata().is_ok() {
        main_of(folder).map_or(Ok(()), project_file::check_directory)?;
        project_file::check_directory(folder)?;
        for file in fs::read_dir(folder)? {
            let file = file?;
            if file.file_type()?.is_file() {
                files.push(file.path());
            }
        }
    }
    Ok(files)
}

/// The files that count.
pub(super) fn files_in(folder: &Path) -> io::Result<Vec<(TrackId, FreezeKey, PathBuf)>> {
    let named = |path: PathBuf| {
        let (track, key) = read_name(path.file_name()?.to_str()?)?;
        Some((track, key, path))
    };
    Ok(all_in(folder)?.into_iter().filter_map(named).collect())
}

/// From the folder of one alternative into that of another one.
pub(crate) fn copy(from: &Path, to: &Path) -> io::Result<()> {
    for (track, key, file) in files_in(from)? {
        make(to)?;
        project_file::copy(&file, &to.join(name_of(track, key)))?;
    }
    Ok(())
}

/// For a copy of the project.
pub(crate) fn copy_all(
    from: &Path,
    to: &Path,
    alternatives: impl IntoIterator<Item = ChangeId>,
) -> io::Result<()> {
    alternatives
        .into_iter()
        .try_for_each(|id| copy(&folder_in(from, id), &folder_in(to, id)))
}

/// Deletes what a crash has left, and the files of tracks that are gone, in the alternative
/// that is open. Only for who has the lock of the project.
pub(crate) fn tidy_up(project: &Path, editor: &Editor) {
    let folder = folder_in(project, editor.alternative());
    for file in all_in(&folder).unwrap_or_default() {
        let name = file.file_name().and_then(|name| name.to_str());
        let name = name.unwrap_or_default();
        let is_half =
            name.starts_with(".moss-") && (name.ends_with(".part") || name.ends_with(".tmp"));
        let is_gone = read_name(name).is_some_and(|(id, _)| editor.project().track(id).is_none());
        if is_half || is_gone {
            let _ = fs::remove_file(file);
        }
    }
}

impl Freeze {
    fn new(track: TrackId) -> Self {
        Self {
            track,
            key: None,
            asked: None,
        }
    }

    /// From here on, the project has to know again how the track sounds.
    pub fn start_again(&mut self) {
        *self = Self::new(self.track);
    }

    /// Whether its plug-ins have to be asked for their settings now.
    pub fn asks(&mut self, is_recording: bool) -> bool {
        if is_recording {
            // They can go on changing until it ends.
            self.asked = None;
            return false;
        }
        let is_new = self.asked.is_none();
        self.asked.get_or_insert_with(Instant::now);
        is_new
    }

    /// Whether the project knows how the track sounds.
    pub fn is_settled(&self, core: &Core, sounds: &Sounds) -> Result<bool, SessionError> {
        let Some(asked) = self.asked else {
            return Ok(false);
        };
        let project = core.editor.project();
        let strips = strips_of(project, self.track);
        // A frozen track that steers this one plays its file, but none that has just been
        // unfrozen: with its plug-ins, the sound has another place in time by some samples.
        let is_settled = !sounds.frozen.is_reading(project)
            && (strips.iter())
                .all(|id| !core.thawing.contains(id) && sounds.slots.is_settled_on(*id));
        if !is_settled && asked.elapsed() < PATIENCE {
            return Ok(false);
        }
        match strips.iter().find_map(|id| sounds.slots.unknown_on(*id)) {
            None => Ok(true),
            Some(plugin) => Err(SessionError::Say(format!(
                "The settings of “{plugin}” could not be saved. Check that it works and that \
                 there is free space on the disk, then freeze the track again."
            ))),
        }
    }

    /// What to render now.
    pub fn begin(&mut self, core: &Core) -> Result<Piece, SessionError> {
        let (piece, key) = look_at(core, self.track)?;
        self.key = Some(key);
        self.asked = None;
        Ok(piece)
    }

    /// Whether the file still sounds like the track.
    pub fn check(&self, core: &Core) -> Result<(), SessionError> {
        let (_, key) = look_at(core, self.track)?;
        match self.key == Some(key) {
            true => Ok(()),
            false => Err(SessionError::say(
                "The track, the tempo or its side chain changed meanwhile. Freeze it again.",
            )),
        }
    }

    /// Gives a complete file its name. The last one of the track goes before that, so there
    /// is never more than one.
    pub fn publish(&self, folder: &Path, complete: &Path) -> io::Result<PathBuf> {
        let key = self.key.ok_or(io::ErrorKind::InvalidInput)?;
        let path = folder.join(name_of(self.track, key));
        for (track, _, old) in files_in(folder)? {
            if track == self.track && old != path {
                fs::remove_file(old)?;
            }
        }
        project_file::replace(complete, &path)?;
        Ok(path)
    }
}

/// Why nobody can play a file instead of this track now.
pub(super) fn why_in_use(core: &Core, id: TrackId) -> Option<String> {
    let name = &core.editor.project().track(id)?.name;
    if core.mix.armed.contains(&id) || core.mix.armed_instruments.contains(&id) {
        return Some(format!("Turn off Record Enable on “{name}” to freeze it."));
    }
    if core.mix.listening.contains(&id) {
        return Some(format!(
            "Turn off Input Monitoring on “{name}” to freeze it."
        ));
    }
    core.auditions_on(id)
        .then(|| format!("Stop listening to the take on “{name}” to freeze the track."))
}

/// All of a track from the start of the song, and how it sounds now. Or why it cannot be
/// frozen.
fn look_at(core: &Core, id: TrackId) -> Result<(Piece, FreezeKey), SessionError> {
    let project = core.editor.project();
    let error = |text: String| Err(SessionError::Say(text));
    let Some(track) = project.track(id) else {
        return error("The track has been deleted.".into());
    };
    let name = &track.name;
    let clips = || project.clips_on(id).filter(|clip| !clip.muted);
    let Some(end) = clips().map(|clip| clip.repeats_until).max() else {
        return error(format!(
            "“{name}” has no regions to freeze. Muted regions do not count."
        ));
    };
    if project.tempo().frames_between(0, end) > LONGEST_SECONDS * SAMPLE_RATE {
        return error(format!(
            "“{name}” is longer than an hour. Moss cannot freeze that."
        ));
    }
    if let Some(why) = why_in_use(core, id) {
        return error(why);
    }
    if project.output_mask(id) != 0 {
        return error(format!(
            "The instrument on “{name}” plays into more than one output. Moss cannot freeze that."
        ));
    }
    let strips = strips_of(project, id).into_iter();
    let slots = strips
        .flat_map(|id| project.slots(id))
        .filter(|slot| !slot.bypassed);
    for slot in slots {
        if slot.device.needs_update() {
            let plugin = slot.device.name();
            return error(format!("“{plugin}” needs a newer Moss."));
        }
        if let Some(why) = unknown_in(slot, project) {
            return error(why);
        }
    }
    let Some(key) = project.freeze_key(id) else {
        return error(format!("Moss cannot freeze “{name}”."));
    };
    let mut piece = Piece {
        name: name.clone(),
        range: (0, end),
        lead: Default::default(),
        tracks: vec![id],
        clips: clips().map(|clip| clip.id).collect(),
        path: None,
    };
    if project.moves_after(id, end) {
        piece.lead.plays_on_to = project.freeze_end(id);
    }
    Ok((piece, key))
}

impl Session {
    /// Renders a track in front of its fader into the folder of the project. The result has
    /// the file.
    pub fn freeze_track(&mut self, track: TrackId) -> Result<JobId, SessionError> {
        let (piece, _) = look_at(&self.core, track)?;
        if self.freeze_state(track) == FreezeState::Frozen {
            return Err(SessionError::Say(format!(
                "“{}” is frozen already.",
                piece.name
            )));
        }
        if self.freeze_job(track).is_some() {
            return Err(SessionError::Say(format!(
                "“{}” is being frozen already.",
                piece.name
            )));
        }
        self.sounds.enqueue(
            &self.core,
            Request {
                pieces: vec![piece],
                skipped_muted: false,
                render: RenderOptions {
                    include_tail: true,
                    ..Default::default()
                },
                format: Format::Float32.into(),
                include_tempo: false,
                purpose: Purpose::Freeze(Freeze::new(track)),
            },
        )
    }

    /// The tracks that can play a file, among these and in their stacks.
    pub fn freeze_targets(&self, tracks: &[TrackId]) -> Vec<TrackId> {
        let mut tracks = self.project().with_subtracks(tracks);
        let project = self.project();
        tracks.retain(|id| project.track(*id).is_some_and(|it| it.kind.has_clips()));
        tracks
    }

    /// Those of them that play live, except what is on its way into a file.
    pub fn can_freeze(&self, tracks: &[TrackId]) -> Vec<TrackId> {
        let mut tracks = self.freeze_targets(tracks);
        let project = self.project();
        let is_empty = |id: &TrackId| project.clips_on(*id).all(|clip| clip.muted);
        // Nobody misses the file of an empty track beside others, whatever those do now.
        if !tracks.iter().all(is_empty) {
            tracks.retain(|id| !is_empty(id));
        }
        tracks.retain(|id| {
            self.freeze_state(*id) != FreezeState::Frozen && self.freeze_job(*id).is_none()
        });
        tracks
    }

    /// Those of them that have a file, also one that does not fit any more.
    pub fn can_unfreeze(&self, tracks: &[TrackId]) -> Vec<TrackId> {
        let mut tracks = self.freeze_targets(tracks);
        tracks.retain(|id| self.freeze_state(*id) != FreezeState::Live);
        tracks
    }

    /// All tracks that have changed since they were frozen, and can be frozen again.
    pub fn changed_since_freeze(&self) -> Vec<TrackId> {
        let all = self.project().tracks_in_order().into_iter();
        let all: Vec<_> = all.map(|track| track.id).collect();
        let mut tracks = self.can_freeze(&all);
        tracks.retain(|id| self.freeze_state(*id) == FreezeState::Changed);
        tracks
    }

    /// Freezes these tracks and those in their stacks, one after the other. If one cannot
    /// be frozen, the error says why, and the others are frozen all the same.
    pub fn freeze_tracks(&mut self, tracks: &[TrackId]) -> Result<(), SessionError> {
        let tracks = self.can_freeze(tracks);
        let results = tracks.iter().map(|&track| self.freeze_track(track));
        let problems = results.filter_map(|result| Some(result.err()?.to_string()));
        let problems: Vec<_> = problems.collect();
        match problems.is_empty() {
            true => Ok(()),
            false => Err(SessionError::Say(problems.join(" "))),
        }
    }

    /// The way of this track into its file, which can be cancelled.
    pub fn freeze_job(&self, track: TrackId) -> Option<(JobId, crate::Job)> {
        let mut jobs = self.sounds.bouncing.iter();
        let job = jobs.find(|job| job.freezes() == Some(track))?;
        Some((job.id, job.job()))
    }
}

/// Whether a track plays a file of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FreezeState {
    /// It has none, or not any more.
    #[default]
    Live,
    Frozen,
    /// It has one, but plays live again: it sounds different since, or it fits its file once
    /// more and is in use.
    Changed,
}
