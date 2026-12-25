//! Recordings and samples, including those the song no longer plays.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::ops::Range;

use super::takes::folder_of;
use super::value::Birth;
use crate::{
    AudioSpan, ChangeId, ClipId, Editor, Field, FileHash, PersonId, Project, SourceId, SourceKind,
    TakeFolder, TrackId, TrackKind, Value, ZoneId,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioFile {
    pub file: FileHash,
    pub name: String,
    /// Who recorded or imported it first.
    pub author: PersonId,
    /// The change that did, which knows the time.
    pub made: ChangeId,
    /// The length known to the song. For a sample alone, the farthest end of its zones.
    pub frames: u64,
    /// The regions that can play it, with all their takes, in the order of the song.
    pub regions: Vec<ClipId>,
    /// The zones of Samplers that play it.
    pub zones: Vec<ZoneId>,
    /// What the song plays of it, sorted, without overlaps.
    pub heard: Vec<Range<u64>>,
}

impl AudioFile {
    pub fn uses(&self) -> usize {
        self.regions.len() + self.zones.len()
    }

    fn new(file: FileHash, author: PersonId, made: ChangeId, frames: u64) -> Self {
        Self {
            file,
            name: String::new(),
            author,
            made,
            frames,
            regions: Vec::new(),
            zones: Vec::new(),
            heard: Vec::new(),
        }
    }

    fn hear(&mut self, span: &AudioSpan) {
        let frame = |at: u64| {
            // The frames of a span are those after Flex, but before a tempo that changes.
            let original = span.flex.as_ref().map_or(at, |(_, map)| {
                map.frame_at(map.output_frame(at as f64)).round() as u64
            });
            original.min(self.frames)
        };
        let start = frame(span.first_frame);
        let end = frame(span.first_frame.saturating_add(span.frames));
        if start < end {
            self.heard.push(start..end);
        }
    }

    fn join_ranges(&mut self) {
        self.heard.sort_unstable_by_key(|range| range.start);
        self.heard.dedup_by(|next, last| {
            if next.start > last.end {
                return false;
            }
            last.end = last.end.max(next.end);
            true
        });
    }

    fn name_from_region(
        &mut self,
        name: &str,
        take: Option<&str>,
        track: TrackId,
        tracks: &mut HashMap<FileHash, TrackId>,
    ) {
        if !self.name.is_empty() {
            return;
        }
        if name.trim().is_empty() {
            tracks.entry(self.file).or_insert(track);
        } else {
            self.name = match take {
                Some(take) => format!("{name}, {take}"),
                None => name.to_owned(),
            };
        }
    }
}

type Files = HashMap<FileHash, AudioFile>;

impl Editor {
    /// One row per file, newest first.
    pub fn audio_files(&self) -> Vec<AudioFile> {
        let mut files = self.recordings();
        self.add_samples(&mut files);
        let mut tracks = HashMap::new();
        self.project.audio_regions(&mut files, &mut tracks);
        if files.values().any(|row| row.name.is_empty()) {
            self.deleted_region_names(&mut files, &mut tracks);
        }

        let mut rows: Vec<_> = files.into_values().collect();
        for row in &mut rows {
            if row.name.is_empty() {
                row.name = tracks
                    .get(&row.file)
                    .and_then(|id| self.document.record(id.0))
                    .map(|record| record.text(Field::NAME))
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or("Untitled")
                    .to_owned();
            }
            row.join_ranges();
        }
        rows.sort_unstable_by_key(|row| (Reverse(row.made), row.file));
        rows
    }

    fn recordings(&self) -> Files {
        let mut sources = Vec::new();
        for source in self.project.sources.values() {
            if let SourceKind::Recording(recording) = &source.kind
                && let Some(record) = self.document.record(source.id.0)
            {
                sources.push((record.created(), source.id, recording));
            }
        }
        sources.sort_unstable_by_key(|&(made, id, _)| (made, id));
        let mut files = Files::new();
        for (made, id, recording) in sources {
            let file = recording.file;
            let row = files
                .entry(file)
                .or_insert_with(|| AudioFile::new(file, recording.author, made, recording.frames));
            if row.name.is_empty()
                && let Some(name) = self.recording_file_name(id)
                && !name.trim().is_empty()
            {
                row.name = name.to_owned();
            }
        }
        files
    }

    fn add_samples(&self, files: &mut Files) {
        let mut zones = Vec::new();
        for &id in self.project.zones.keys().chain(&self.project.deleted_zones) {
            if let Some(record) = self.document.record(id.0)
                && let Value::Zone(zone) = record.raw(Field::ZONE)
                && zone.valid()
            {
                let name = self
                    .zone_name(id)
                    .unwrap_or_else(|| record.text(Field::NAME));
                zones.push((zone, record.created(), id, name));
            }
        }
        zones.sort_unstable_by_key(|&(zone, made, id, _)| (zone.file, made, id));
        for group in zones.chunk_by(|a, b| a.0.file == b.0.file) {
            let (first, made, id, _) = group[0];
            let row = files.entry(first.file).or_insert_with(|| {
                let frames = group.iter().map(|(zone, ..)| zone.end).max().unwrap_or(0);
                AudioFile::new(
                    first.file,
                    self.maker_of(id.0).unwrap_or(self.me),
                    made,
                    frames,
                )
            });
            // A region can have been made from a sample later.
            if made < row.made {
                row.made = made;
                row.author = self.maker_of(id.0).unwrap_or(self.me);
            }
            let mut names = group.iter().map(|&(_, _, _, name)| name);
            if row.name.is_empty()
                && let Some(name) = names.find(|s| !s.trim().is_empty())
            {
                row.name = name.to_owned();
            }
        }
        if !self.project.zones.is_empty() {
            self.project.sample_uses(files);
        }
    }

    fn deleted_region_names(&self, files: &mut Files, tracks: &mut HashMap<FileHash, TrackId>) {
        let mut deleted = Vec::new();
        for (id, record) in self.document.objects() {
            if matches!(record.birth(), Some(Birth::Clip))
                && let Value::Placement(place) = record.raw(Field::PLACEMENT)
                && (record.is_deleted() || self.project.track(place.track).is_none())
            {
                deleted.push((record.created(), id, place.track, record));
            }
        }
        deleted.sort_unstable_by_key(|&(made, id, ..)| Reverse((made, id)));
        for (_, _, track, record) in deleted {
            let name = record.text(Field::NAME);
            let folder = record
                .object(Field::TAKE)
                .and_then(|id| folder_of(id, &self.document))
                .and_then(|id| self.project.take_folder(id));
            if let Some(folder) = folder {
                for (file, take) in self.project.take_names(folder) {
                    if let Some(row) = files.get_mut(&file) {
                        row.name_from_region(name, take, track, tracks);
                    }
                }
            } else if let Some(source) = record.object(Field::SOURCE)
                && let Some(recording) = self.project.recording(SourceId(source))
                && let Some(row) = files.get_mut(&recording.file)
            {
                row.name_from_region(name, None, track, tracks);
            }
        }
    }
}

impl Project {
    fn sample_uses(&self, files: &mut Files) {
        for track in self.strips_in_order() {
            let Some(slot) = self.instrument(track.id) else {
                continue;
            };
            for (id, zone) in self.zones(slot.id) {
                if let Some(row) = files.get_mut(&zone.file) {
                    row.zones.push(id);
                }
            }
        }
    }

    fn audio_regions(&self, files: &mut Files, tracks: &mut HashMap<FileHash, TrackId>) {
        let mut clips: Vec<_> = self
            .clips()
            .filter(|c| c.kind == TrackKind::Audio)
            .collect();
        clips.sort_by_key(|c| c.start);
        let mut by_track = HashMap::new();
        for clip in clips {
            by_track
                .entry(clip.track)
                .or_insert_with(Vec::new)
                .push(clip);
            let takes = self.takes_of(clip).map(|folder| self.take_names(folder));
            for file in self.files_of(clip) {
                if let Some(row) = files.get_mut(&file) {
                    row.regions.push(clip.id);
                    let take = takes.as_ref().and_then(|names| *names.get(&file)?);
                    row.name_from_region(&clip.name, take, clip.track, tracks);
                }
            }
        }
        for clips in by_track.into_values() {
            for span in self.spans(clips.into_iter(), |_| true, |_| true) {
                if let Some(row) = files.get_mut(&span.file) {
                    row.hear(&span);
                }
            }
        }
    }

    /// Only a file that belongs to exactly one of several takes gets its name.
    fn take_names<'a>(&self, folder: &'a TakeFolder) -> HashMap<FileHash, Option<&'a str>> {
        let mut names = HashMap::new();
        for take in &folder.takes {
            if let Some(recording) = self.recording(take.source) {
                let name = (folder.takes.len() > 1).then_some(take.name.as_str());
                names
                    .entry(recording.file)
                    .and_modify(|n| *n = None)
                    .or_insert(name);
            }
        }
        names
    }
}
