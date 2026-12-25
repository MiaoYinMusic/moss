//! A frozen track plays one finished file: what it sounds like in front of its fader, from
//! the start of the song until its last sound has died away.
//!
//! The files are in `<project>/freeze`, and their names say for which track they are and how
//! that sounded. This folder is the only list of frozen tracks. It belongs to one copy of the
//! project, nobody else hears about it, and an older Moss leaves it alone. A file counts as
//! soon as it has such a name, so it gets that when it is complete.
//!
//! `export/bounce.rs` renders the file like any other bounce.

use std::path::{Path, PathBuf};
use std::{fs, io};

use moss_media_files::Format;
use moss_project_model::{FreezeKey, Project, TrackId, project_file};

use crate::sounds::export::{JobId, Piece, Purpose, RenderOptions, Request};
use crate::{Session, SessionError};

/// A track on the way into its file.
pub(super) struct Freeze {
    pub track: TrackId,
    pub key: FreezeKey,
}

fn name_of(track: TrackId, key: FreezeKey) -> String {
    format!("{:032x}-{key}.wav", track.raw())
}

/// Which track a file is for, and how that sounded. `None` if it is none of ours.
fn read_name(name: &str) -> Option<(TrackId, FreezeKey)> {
    let (track, key) = name.strip_suffix(".wav")?.split_once('-')?;
    let track = TrackId::from_raw(u128::from_str_radix(track, 16).ok()?);
    let key = key.parse().ok()?;
    (name_of(track, key) == name).then_some((track, key))
}

/// The files that count.
fn files_in(folder: &Path) -> io::Result<Vec<(TrackId, FreezeKey, PathBuf)>> {
    let mut files = Vec::new();
    if folder.symlink_metadata().is_err() {
        return Ok(files);
    }
    project_file::check_directory(folder)?;
    for file in fs::read_dir(folder)? {
        let file = file?;
        if file.file_type()?.is_file()
            && let Some((track, key)) = file.file_name().to_str().and_then(read_name)
        {
            files.push((track, key, file.path()));
        }
    }
    Ok(files)
}

impl Freeze {
    /// Gives a complete file its name. The last one of the track goes before that, so there
    /// is never more than one.
    pub fn publish(&self, folder: &Path, complete: &Path) -> io::Result<PathBuf> {
        let path = folder.join(name_of(self.track, self.key));
        for (track, _, old) in files_in(folder)? {
            if track == self.track && old != path {
                fs::remove_file(old)?;
            }
        }
        fs::rename(complete, &path)?;
        Ok(path)
    }
}

/// All of a track, from the start of the song.
fn piece_of(project: &Project, track: TrackId) -> Option<Piece> {
    let clips = || project.clips_on(track);
    Some(Piece {
        name: project.track(track)?.name.clone(),
        range: (0, clips().map(|clip| clip.repeats_until).max()?),
        lead: Default::default(),
        tracks: vec![track],
        clips: clips().map(|clip| clip.id).collect(),
        path: None,
    })
}

impl Session {
    /// Renders a track in front of its fader into the folder of the project. The result has
    /// the file.
    pub fn freeze_track(&mut self, track: TrackId) -> Result<JobId, SessionError> {
        let project = self.project();
        let nothing = || SessionError::say("There is nothing to freeze on this track.");
        let piece = piece_of(project, track).ok_or_else(nothing)?;
        let key = project.freeze_key(track).ok_or_else(nothing)?;
        self.sounds.enqueue(
            &self.core,
            Request {
                pieces: vec![piece],
                skipped_muted: false,
                render: RenderOptions {
                    include_tail: true,
                    ..Default::default()
                },
                format: Format::Float32,
                purpose: Purpose::Freeze(Freeze { track, key }),
            },
        )
    }
}
