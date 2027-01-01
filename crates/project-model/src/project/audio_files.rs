//! Recordings and samples, including those the song no longer plays.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::path::Path;

use super::takes::folder_of;
use super::value::Birth;
use crate::change::MixEdit;
use crate::{
    AudioSpan, ChangeId, ClipId, Editor, Field, FileHash, PersonId, Project, SourceId, SourceKind,
    Take, TakeFolderId, TrackId, TrackKind, Value, ZoneId,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioFile {
    pub file: FileHash,
    pub name: String,
    /// The name came from a file, even if its region or zone is gone.
    pub imported: bool,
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
    /// The other alternatives that play it, also deleted ones, which can come back, and
    /// those that only a newer Moss can read. Only if nothing here does.
    pub alternatives: Vec<ChangeId>,
    /// What the regions and zones play of it, sorted, without overlaps. Without what a
    /// crossfade plays beyond the edge of a region.
    pub heard: Vec<Range<u64>>,
}

impl AudioFile {
    /// In the open alternative.
    pub fn uses(&self) -> usize {
        self.regions.len() + self.zones.len()
    }

    /// Whether any alternative of the song plays it.
    pub fn is_used(&self) -> bool {
        self.uses() > 0 || !self.alternatives.is_empty()
    }

    /// For a region or track: the name without the ending of the file it came from.
    pub fn label(&self) -> &str {
        let stem = Path::new(&self.name).file_stem().filter(|_| self.imported);
        stem.and_then(|s| s.to_str()).unwrap_or(&self.name)
    }

    fn new(file: FileHash, author: PersonId, made: ChangeId, frames: u64) -> Self {
        Self {
            file,
            name: String::new(),
            imported: false,
            author,
            made,
            frames,
            regions: Vec::new(),
            zones: Vec::new(),
            alternatives: Vec::new(),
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

/// A region that is there or was.
struct PastRegion<'a> {
    name: &'a str,
    track: TrackId,
    source: SourceId,
    folder: Option<TakeFolderId>,
    /// A printed folder still names the files of its takes.
    is_merged: bool,
}

impl Editor {
    /// One row per file, newest first.
    pub fn audio_files(&self) -> Vec<AudioFile> {
        let mut rows = self.named_audio_files();
        if rows.iter().any(|row| row.uses() == 0) {
            self.add_uses_elsewhere(&mut rows);
        }
        rows
    }

    /// The same without [`AudioFile::alternatives`]. To find those can take reading the whole
    /// history.
    pub fn named_audio_files(&self) -> Vec<AudioFile> {
        let mut files = self.recordings();
        self.add_samples(&mut files);
        let mut tracks = HashMap::new();
        self.project.audio_regions(&mut files, &mut tracks);
        if files.values().any(|row| row.name.is_empty()) {
            self.past_names(&mut files, &mut tracks);
        }

        let mut rows: Vec<_> = files.into_values().collect();
        for row in &mut rows {
            if row.name.is_empty() {
                let name = tracks.get(&row.file).map_or("", |id| self.track_name(*id));
                row.name = match name.trim() {
                    "" => "Untitled".to_owned(),
                    _ => name.to_owned(),
                };
            }
            row.join_ranges();
        }
        rows.sort_unstable_by_key(|row| (Reverse(row.made), row.file));
        rows
    }

    /// Also of a deleted one.
    fn track_name(&self, id: TrackId) -> &str {
        self.document
            .record(id.0)
            .map_or("", |record| record.text(Field::NAME))
    }

    fn recordings(&self) -> Files {
        let mut sources = Vec::new();
        for source in self.project.sources.values() {
            if let SourceKind::Recording(recording) = &source.kind
                && let Some((made, _)) = self.making_of(source.id.0)
            {
                sources.push((made, source.id, recording));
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
                row.imported = true;
            }
        }
        files
    }

    fn add_samples(&self, files: &mut Files) {
        let mut zones = Vec::new();
        // Also deleted ones.
        for (id, record) in self.document.objects() {
            if matches!(record.birth(), Some(Birth::Zone(_)))
                && let (Value::Zone(zone), _) | (_, Value::Zone(zone)) =
                    (record.raw(Field::ZONE), record.raw(Field::TURN))
                && zone.valid()
                && let Some((made, author)) = self.making_of(id)
            {
                let id = ZoneId(id);
                let name = self
                    .zone_name(id)
                    .unwrap_or_else(|| record.text(Field::NAME));
                zones.push((zone, made, id, author, name));
            }
        }
        zones.sort_unstable_by_key(|&(zone, made, id, ..)| (zone.file, made, id));
        for group in zones.chunk_by(|a, b| a.0.file == b.0.file) {
            let (first, made, _, author, _) = group[0];
            let sample_only = !files.contains_key(&first.file);
            let row = files.entry(first.file).or_insert_with(|| {
                let frames = group.iter().map(|(zone, ..)| zone.end).max().unwrap_or(0);
                AudioFile::new(first.file, author, made, frames)
            });
            // A region can have been made from a sample later.
            if made < row.made {
                row.made = made;
                row.author = author;
            }
            let mut names = group.iter().map(|&(.., name)| name);
            if row.name.is_empty()
                && let Some(name) = names.find(|s| !s.trim().is_empty())
            {
                row.name = name.to_owned();
                row.imported = sample_only;
            }
        }
        if !self.project.zones.is_empty() {
            self.project.sample_uses(files);
        }
    }

    /// For what no region plays any more: from the region that had it, or whose take it was.
    fn past_names(&self, files: &mut Files, tracks: &mut HashMap<FileHash, TrackId>) {
        let regions = self.past_regions();
        let mut by_folder = HashMap::new();
        let mut by_source = HashMap::new();
        for region in &regions {
            by_source.entry(region.source).or_insert(region);
            if let Some(folder) = region.folder {
                by_folder.entry(folder).or_insert(region);
            } else if !region.is_merged
                && let Some(recording) = self.project.recording(region.source)
                && let Some(row) = files.get_mut(&recording.file)
            {
                row.name_from_region(region.name, None, region.track, tracks);
            }
        }
        for folder in self.project.members.keys() {
            let takes = self.project.past_takes(*folder, &self.document);
            // After Undo, or when it was flattened, the region is there without its takes.
            let had = || takes.iter().find_map(|take| by_source.get(&take.source));
            let Some(region) = by_folder.get(folder).or_else(had) else {
                continue;
            };
            // Flattening calls it after one of them.
            let name = match takes.iter().any(|take| take.name == region.name) {
                true => self.track_name(region.track),
                false => region.name,
            };
            for (file, take) in self.project.take_names(&takes) {
                if let Some(row) = files.get_mut(&file) {
                    row.name_from_region(name, take, region.track, tracks);
                }
            }
        }
    }

    /// Those that are there, and then the deleted ones, the newest first.
    fn past_regions(&self) -> Vec<PastRegion<'_>> {
        let mut regions = Vec::new();
        for (id, record) in self.document.objects() {
            if matches!(record.birth(), Some(Birth::Clip))
                && let Value::Placement(place) = record.raw(Field::PLACEMENT)
                && let Some(source) = record.object(Field::SOURCE)
            {
                let folder = record.object(Field::TAKE);
                let is_merged = record.is_deleted()
                    && record.entry(Field::DELETED).is_some_and(|deleted| {
                        record
                            .entry(Field::TAKE)
                            .is_some_and(|take| take.origin == deleted.origin)
                            && self.history.step(deleted.origin).is_some_and(|step| {
                                step.change.mix_edits().any(
                                    |edit| matches!(edit, MixEdit::Print(source) if source == id),
                                )
                            })
                    });
                let region = PastRegion {
                    name: record.text(Field::NAME),
                    track: place.track,
                    source: SourceId(source),
                    folder: folder.and_then(|id| folder_of(id, &self.document)),
                    is_merged,
                };
                let is_there = self.project.clip(ClipId(id)).is_some();
                regions.push(((is_there, record.created(), id), region));
            }
        }
        regions.sort_unstable_by_key(|(order, _)| Reverse(*order));
        regions.into_iter().map(|(_, region)| region).collect()
    }
}

impl Project {
    /// A zone alone cannot tell us how long its file is.
    pub fn recording_frames(&self, file: FileHash) -> Option<u64> {
        self.sources.values().find_map(|source| match &source.kind {
            SourceKind::Recording(r) if r.file == file => Some(r.frames),
            _ => None,
        })
    }

    /// The files that regions and Samplers play.
    pub(crate) fn files_heard(&self) -> BTreeSet<FileHash> {
        let regions = self.clips().filter(|clip| clip.kind == TrackKind::Audio);
        let mut files: BTreeSet<_> = regions.flat_map(|clip| self.files_of(clip)).collect();
        for track in self.strips_in_order() {
            if let Some(slot) = self.instrument(track.id) {
                files.extend(self.sounds(slot.id).map(|sound| sound.zone.file));
            }
        }
        files
    }

    /// With the settings of the plug-ins, but without what is rendered from them.
    pub(crate) fn files_needed(&self) -> BTreeSet<FileHash> {
        let settings = self.slots_in_use().filter_map(|slot| slot.state);
        settings.chain(self.files_heard()).collect()
    }

    fn sample_uses(&self, files: &mut Files) {
        for track in self.strips_in_order() {
            let Some(slot) = self.instrument(track.id) else {
                continue;
            };
            for crate::Sound { id, zone, .. } in self.sounds(slot.id) {
                if let Some(row) = files.get_mut(&zone.file) {
                    row.zones.push(id);
                    row.heard.push(zone.start..zone.end);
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
            let takes = self
                .takes_of(clip)
                .map(|folder| self.take_names(&folder.takes));
            for file in self.files_of(clip) {
                if let Some(row) = files.get_mut(&file) {
                    row.regions.push(clip.id);
                    let take = takes.as_ref().and_then(|names| *names.get(&file)?);
                    row.name_from_region(&clip.name, take, clip.track, tracks);
                }
            }
        }
        for clips in by_track.into_values() {
            for span in self.solve(clips.into_iter(), |c| !c.muted, |_| true, |_| {}) {
                if let Some(row) = files.get_mut(&span.file) {
                    row.hear(&span);
                }
            }
        }
    }

    /// Only a file that belongs to exactly one of several takes gets its name.
    fn take_names<'a>(&self, takes: &'a [Take]) -> HashMap<FileHash, Option<&'a str>> {
        let mut names = HashMap::new();
        for take in takes {
            if let Some(recording) = self.recording(take.source) {
                let name = (takes.len() > 1).then_some(take.name.as_str());
                names
                    .entry(recording.file)
                    .and_modify(|n| *n = None)
                    .or_insert(name);
            }
        }
        names
    }
}
