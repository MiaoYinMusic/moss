//! Add a whole recording or sample already in the project.

use std::path::Path;

use crate::{ClipId, EditError, Editor, FileHash, NewRecording, Ticks, TrackId, TrackKind};

/// Where a file of the project goes when it is added to the song.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FilePlace {
    /// `None` makes a new audio track.
    pub track: Option<TrackId>,
    /// The new track goes directly below this one, or to the bottom.
    pub below: Option<TrackId>,
    pub start: Ticks,
    pub end: Ticks,
}

impl Editor {
    /// On `track` if it is an audio track with nothing from `start` to the end
    /// of the file, else on a new track directly below it.
    pub fn free_place(&self, frames: u64, track: Option<TrackId>, start: Ticks) -> FilePlace {
        let p = self.project();
        let end = start.saturating_add(p.tempo().imported_length(start, frames as usize));
        let free = track.filter(|&id| {
            p.track(id).is_some_and(|t| t.kind == TrackKind::Audio)
                && !p
                    .clips_on(id)
                    .any(|c| c.start < end && c.repeats_until > start)
        });
        FilePlace {
            track: free,
            below: track,
            start,
            end,
        }
    }

    /// One step for Undo, also with a new track.
    pub fn add_audio_file(
        &mut self,
        file: FileHash,
        frames: u64,
        place: FilePlace,
    ) -> Result<ClipId, EditError> {
        let row = self
            .audio_files()
            .into_iter()
            .find(|row| row.file == file)
            .ok_or(EditError::Impossible(
                "choose an audio file of this project",
            ))?;
        let name = if row.imported {
            Path::new(&row.name)
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or(&row.name)
        } else {
            &row.name
        };
        let recording = NewRecording {
            file,
            frames,
            beat_zero: 0,
            bpm: None,
            follow_tempo: false,
        };
        self.group("Add Audio", |e| {
            let track = match place.track {
                Some(id) => id,
                None => e.add_track(TrackKind::Audio, name, place.below)?,
            };
            let id = e.add_recording(track, recording, place.start, place.start, name)?;
            if row.imported {
                e.name_recording_file(id, &row.name)?;
            }
            Ok(id)
        })
    }
}
