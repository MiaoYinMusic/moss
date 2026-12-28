//! Add a whole recording or sample already in the project.

use crate::{
    ClipId, EditError, Editor, Field, FileHash, NewRecording, ObjectId, Recording, SourceKind,
    Ticks, TrackId, TrackKind, Value,
};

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
    /// The frame with which a region of this file begins when it is added again: that of the
    /// first region it ever had, whatever became of that. So the count-in of a recording stays
    /// hidden. Nobody has saved its length, but the change that made the recording has it.
    pub fn first_frame(&self, file: FileHash) -> u64 {
        let mut sources = Vec::new();
        for source in self.project.sources.values() {
            if let SourceKind::Recording(recording) = &source.kind
                && recording.file == file
                && let Some((made, _)) = self.making_of(source.id.0)
            {
                sources.push((made, source.id.0, recording));
            }
        }
        let Some(&(first, _, Recording { frames, .. })) = sources.iter().min_by_key(|it| it.0)
        else {
            // A sample that no region has ever played.
            return 0;
        };
        sources.retain(|(made, ..)| *made == first);
        let writes = (self.history.step(first)).map_or(&[][..], |step| &step.change.writes);
        let value = |object: ObjectId, field| {
            let mut writes = writes.iter();
            let write = writes.find(|write| (write.object, write.field) == (object, field));
            write.map(|write| &write.value)
        };
        let mut begins = Vec::new();
        for write in writes.iter().filter(|write| write.field == Field::SOURCE) {
            let is_shown = |id| write.value == Value::Object(id);
            // The edge of a region with takes is that of all of them, so only they count.
            if let Some((.., recording)) = sources.iter().find(|(_, id, _)| is_shown(*id))
                && value(write.object, Field::TAKE).is_none()
            {
                begins.push(match value(write.object, Field::LEFT) {
                    Some(Value::Integer(left)) => recording.frame_of(*left),
                    // All of the file is shown.
                    _ => 0.,
                });
            }
        }
        if begins.is_empty() {
            // In a large song from a template, another step can have the region. This is the
            // bar line before the music.
            begins.extend(sources.iter().map(|(.., it)| it.beat_zero as f64));
        }
        let begin = begins.into_iter().fold(f64::MAX, f64::min).round();
        // Below zero, this is zero.
        Some(begin as u64).filter(|it| it < frames).unwrap_or(0)
    }

    /// On `track` if it is an audio track with nothing from `start` to the end
    /// of the file, else on a new track directly below it.
    pub fn free_place(
        &self,
        file: FileHash,
        frames: u64,
        track: Option<TrackId>,
        start: Ticks,
    ) -> FilePlace {
        let p = self.project();
        let first = self.first_frame(file);
        let end = start.saturating_add(p.tempo().imported_length(start, first..frames));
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
        let name = row.label();
        let recording = NewRecording {
            file,
            frames,
            // What the file has before that can be pulled out at the left edge.
            beat_zero: self.first_frame(file) as i64,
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
