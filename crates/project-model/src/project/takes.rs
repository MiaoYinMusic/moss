//! Take folders: several recordings of one part of a song, and comps that are put
//! together from them.
//!
//! A folder has a clock, like a source, and every take in it has the same beat
//! zero. So a region that is a take folder is a window like every other one, and
//! moving or cutting it knows nothing of takes.
//!
//! A comp is written as strokes, one over the other. Two people who choose
//! different parts at the same time both get what they wanted.
//!
//! A take can also be a source of notes. It is as long as the region, whatever that shows,
//! and there are no comps of such takes. Which one the region plays is said by its source, also
//! if that take has been deleted. If no take in the folder has this source, the region
//! is an ordinary one.

use std::collections::{BTreeSet, HashSet};

use crate::change_table::{Entry, Record};
use crate::project::value::{Birth, Value};
use crate::{
    Bpm, Clip, CompId, Document, Field, FileHash, MAX_TIME, ObjectId, PersonId, Project, Recording,
    SourceId, SourceKind, Stroke, TakeFolderId, TakeId, Ticks, TrackKind,
};

/// As long as two takes of a comp are mixed where they meet, see `SEAM_SECONDS` of the
/// engine.
pub(crate) const SEAM_MS: f64 = 10.;

#[derive(Clone, Debug, PartialEq)]
pub struct TakeFolder {
    pub id: TakeFolderId,
    /// Of the tracks on which it can be: it has takes of audio or of notes, never both.
    pub kind: TrackKind,
    /// Of its clock. Takes that were recorded at another tempo are stretched if
    /// the region does not follow the tempo of the project.
    pub bpm: Bpm,
    pub tempo: crate::TempoMap,
    /// At least one, the oldest first.
    pub takes: Vec<Take>,
    /// The oldest first.
    pub comps: Vec<Comp>,
    /// Where the first take begins and the last one ends.
    pub start: Ticks,
    pub end: Ticks,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Take {
    pub id: TakeId,
    /// "Take 3" if nobody has given it another one.
    pub name: String,
    pub source: SourceId,
    /// The part of the recording that belongs to it, in time of the folder. Notes have no
    /// such limits.
    pub start: Ticks,
    pub end: Ticks,
    /// Of notes: the part of the source that was played. Around it is a copy of what was there
    /// before. `None` if nobody can know it, as for what a region had before its first take.
    pub played: Option<(Ticks, Ticks)>,
    /// Who recorded it.
    pub author: PersonId,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Comp {
    pub id: CompId,
    /// "Comp A" if nobody has given it another one.
    pub name: String,
    /// Sorted, without overlaps. Between them is silence.
    pub parts: Vec<CompPart>,
}

/// In time of the folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompPart {
    pub start: Ticks,
    pub end: Ticks,
    pub take: TakeId,
}

/// What a take folder plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Choice {
    Take(TakeId),
    Comp(CompId),
}

/// What a region plays if it is a take folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Chosen {
    pub folder: TakeFolderId,
    pub choice: Choice,
}

/// A part of a region that plays one recording, in time of its source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Section {
    pub start: Ticks,
    pub end: Ticks,
    pub source: SourceId,
    /// `None` if the region is no take folder.
    pub take: Option<TakeId>,
}

/// Everything that says that it belongs to a folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Members {
    pub takes: BTreeSet<TakeId>,
    pub comps: BTreeSet<CompId>,
}

impl From<Choice> for ObjectId {
    fn from(choice: Choice) -> Self {
        match choice {
            Choice::Take(id) => id.0,
            Choice::Comp(id) => id.0,
        }
    }
}

impl TakeFolder {
    pub fn take(&self, id: TakeId) -> Option<&Take> {
        self.takes.iter().find(|take| take.id == id)
    }

    pub fn comp(&self, id: CompId) -> Option<&Comp> {
        self.comps.iter().find(|comp| comp.id == id)
    }

    /// What it plays, from its first to its last take.
    pub fn parts(&self, choice: Choice) -> Vec<CompPart> {
        match choice {
            Choice::Take(id) => self.take(id).map(Take::whole).into_iter().collect(),
            Choice::Comp(id) => self.comp(id).map_or(Vec::new(), |comp| comp.parts.clone()),
        }
    }

    pub fn name_of(&self, choice: Choice) -> &str {
        match choice {
            Choice::Take(id) => self.take(id).map_or("", |take| &take.name),
            Choice::Comp(id) => self.comp(id).map_or("", |comp| &comp.name),
        }
    }

    /// In the order of the menu: the comps, then the takes, both the newest
    /// first.
    pub fn choices(&self) -> impl Iterator<Item = Choice> {
        let comps = self.comps.iter().rev().map(|comp| Choice::Comp(comp.id));
        comps.chain(self.takes.iter().rev().map(|take| Choice::Take(take.id)))
    }

    /// The part of a stroke where its take has something to play.
    pub(crate) fn usable(&self, stroke: &Stroke) -> Option<Stroke> {
        let (first, last) = match stroke.take {
            None => (self.start, self.end),
            Some(id) => self.take(id).map(|take| (take.start, take.end))?,
        };
        let (start, end) = (stroke.start.max(first), stroke.end.min(last));
        (start < end).then_some(Stroke {
            start,
            end,
            take: stroke.take,
        })
    }

    /// What is meant by what is written. The newest take stands in for something
    /// that is deleted.
    fn choice(&self, written: ObjectId) -> Option<Choice> {
        let (take, comp) = (TakeId(written), CompId(written));
        if self.take(take).is_some() {
            return Some(Choice::Take(take));
        }
        if self.comp(comp).is_some() {
            return Some(Choice::Comp(comp));
        }
        self.takes.last().map(|take| Choice::Take(take.id))
    }
}

impl Take {
    fn whole(&self) -> CompPart {
        CompPart {
            start: self.start,
            end: self.end,
            take: self.id,
        }
    }
}

/// What lies between `start` and `end` is covered by `take`. `parts` are sorted and
/// do not overlap, before and after.
pub(crate) fn cover(parts: &mut Vec<CompPart>, start: Ticks, end: Ticks, take: Option<TakeId>) {
    if end <= start {
        return;
    }
    // Only the two ends of the stroke can leave fragments. Include
    // touching parts so the same take going on never makes a seam.
    let first = parts.partition_point(|part| part.end < start);
    let last = parts.partition_point(|part| part.start <= end);
    let covered = &parts[first..last];
    let mut left = covered
        .first()
        .filter(|p| p.start < start)
        .map(|p| CompPart { end: start, ..*p });
    let mut right = covered
        .last()
        .filter(|p| p.end > end)
        .map(|p| CompPart { start: end, ..*p });
    let middle = take.map(|take| {
        let mut part = CompPart { start, end, take };
        if let Some(before) = left
            && before.take == take
        {
            part.start = before.start;
            left = None;
        }
        if let Some(after) = right
            && after.take == take
        {
            part.end = after.end;
            right = None;
        }
        part
    });
    parts.splice(first..last, [left, middle, right].into_iter().flatten());
}

/// "A" to "Z", then "AA".
fn letters(mut index: usize) -> String {
    let mut letters = Vec::new();
    loop {
        letters.insert(0, b'A' + (index % 26) as u8);
        if index < 26 {
            break;
        }
        index = index / 26 - 1;
    }
    letters.into_iter().map(char::from).collect()
}

impl Project {
    pub fn take_folder(&self, id: TakeFolderId) -> Option<&TakeFolder> {
        self.take_folders.get(&id)
    }

    /// The takes of a region. `None` if it is an ordinary one.
    pub fn takes_of(&self, clip: &Clip) -> Option<&TakeFolder> {
        let id = clip.chosen?.folder;
        self.with_deleted
            .get(&clip.id)
            .filter(|f| f.id == id)
            .or_else(|| self.take_folder(id))
    }

    /// How many takes a region has had, for the number of the next one: that goes on counting what
    /// is deleted. An ordinary region counts as one, because it becomes the first.
    pub fn takes_ever(&self, clip: &Clip) -> usize {
        let members = clip.chosen.and_then(|it| self.members.get(&it.folder));
        members.map_or(1, |members| members.takes.len())
    }

    /// All the music that this region can play, including the other takes.
    pub(crate) fn sources_of(&self, clip: &Clip) -> impl Iterator<Item = SourceId> + '_ {
        let own = clip.source;
        let takes = self.takes_of(clip).into_iter().flat_map(|f| &f.takes);
        let others = takes.map(|t| t.source).filter(move |source| *source != own);
        std::iter::once(own).chain(others)
    }

    /// How far the edges of a region could be pulled, in time of its source. Notes
    /// have no such limit.
    pub fn limits(&self, clip: &Clip) -> Option<(Ticks, Ticks)> {
        match self.takes_of(clip) {
            Some(folder) if folder.kind == TrackKind::Audio => Some((folder.start, folder.end)),
            _ => self.source(clip.source).map(|s| (s.start, s.end)),
        }
    }

    /// What a region plays between its edges. Where a take folder has nothing to
    /// play, there is none.
    pub fn sections(&self, clip: &Clip) -> Vec<Section> {
        self.sections_with(clip, &[])
    }

    /// The same as it would be after [`Editor::comp`](crate::Editor::comp) with
    /// these strokes.
    pub fn sections_with(&self, clip: &Clip, strokes: &[Stroke]) -> Vec<Section> {
        let (first, last) = (clip.source_start, clip.source_end);
        let Some((folder, chosen)) = self.takes_of(clip).zip(clip.chosen) else {
            return vec![Section {
                start: first,
                end: last,
                source: clip.source,
                take: None,
            }];
        };
        let mut parts = folder.parts(chosen.choice);
        for stroke in strokes.iter().filter_map(|stroke| folder.usable(stroke)) {
            cover(&mut parts, stroke.start, stroke.end, stroke.take);
        }
        let sections = parts.into_iter().filter_map(|part| {
            Some(Section {
                start: part.start.max(first),
                end: part.end.min(last),
                source: folder.take(part.take)?.source,
                take: Some(part.take),
            })
        });
        sections.filter(|s| s.start < s.end).collect()
    }

    /// All recordings that a region can play: its own, or those of all its takes.
    pub fn recordings_of(&self, clip: &Clip) -> impl Iterator<Item = &Recording> {
        let folder = self.takes_of(clip);
        let single = folder.is_none().then_some(clip.source);
        let takes = folder
            .into_iter()
            .flat_map(|folder| folder.takes.iter().map(|take| take.source));
        single
            .into_iter()
            .chain(takes)
            .filter_map(move |source| self.recording(source))
    }

    /// The distinct files of those recordings, in take order.
    pub fn files_of(&self, clip: &Clip) -> Vec<FileHash> {
        let mut seen = HashSet::new();
        self.recordings_of(clip)
            .map(|recording| recording.file)
            .filter(|&file| seen.insert(file))
            .collect()
    }

    /// Returns whether only names changed. A different flex map can still
    /// change the sound, so the caller checks for source edits separately.
    pub(crate) fn refresh_take_folder(&mut self, id: TakeFolderId, document: &Document) -> bool {
        let Some(folder) = self.describe_take_folder(id, document, None) else {
            self.take_folders.remove(&id);
            return false;
        };
        let take = |t: &Take| (t.id, t.source, t.start, t.end);
        let renamed = self.take_folder(id).is_some_and(|old| {
            (old.kind, &old.tempo) == (folder.kind, &folder.tempo)
                && old.takes.iter().map(take).eq(folder.takes.iter().map(take))
                && old.comps.len() == folder.comps.len()
                && old
                    .comps
                    .iter()
                    .zip(&folder.comps)
                    .all(|(a, b)| a.id == b.id && a.parts == b.parts)
                && *old != folder
        });
        self.take_folders.insert(id, folder);
        renamed && !self.with_deleted.values().any(|folder| folder.id == id)
    }

    fn describe_take_folder(
        &self,
        id: TakeFolderId,
        document: &Document,
        playing: Option<TakeId>,
    ) -> Option<TakeFolder> {
        let Birth::TakeFolder { bpm } = document.record(id.0)?.birth()? else {
            return None;
        };
        let members = self.members.get(&id)?;
        let takes = in_order(members.takes.iter().map(|id| id.0), document);
        let takes = takes.iter().copied().enumerate();
        // Numbers go on counting what is deleted, so that nothing changes its name.
        let mut visible: Vec<_> = takes
            .clone()
            .filter(|(_, (id, record))| !record.is_deleted() || playing == Some(TakeId(*id)))
            .filter_map(|(index, (id, record))| self.describe_take(TakeId(id), index, record))
            .collect();
        // Two people can each delete what looked like the next-to-last
        // take. Keep the newest usable one, without changing the document.
        if visible.is_empty() && !document.record(id.0)?.is_deleted() {
            let newest = takes.rev().find_map(|(index, (id, record))| {
                // A recording taken back with Undo never belonged here.
                let deletion = record.entry(Field::DELETED)?;
                if deletion.origin == record.created() {
                    return None;
                }
                self.describe_take(TakeId(id), index, record)
            })?;
            if newest.1 != TrackKind::Audio {
                return None;
            }
            visible.push(newest);
        }
        let kind = visible.first()?.1;
        let takes = visible.into_iter().filter(|(_, of)| *of == kind);
        let takes: Vec<_> = takes.map(|(take, _)| take).collect();
        let start = takes.iter().map(|take| take.start).min()?;
        let end = takes.iter().map(|take| take.end).max()?;

        let comps = in_order(members.comps.iter().map(|id| id.0), document);
        let comps = comps.into_iter().enumerate();
        let comps =
            comps.filter(|(_, (_, record))| kind == TrackKind::Audio && !record.is_deleted());
        let comps = comps.map(|(index, (id, record))| Comp {
            id: CompId(id),
            name: match record.text(Field::NAME) {
                "" => format!("Comp {}", letters(index)),
                name => name.to_owned(),
            },
            parts: self.comp_of(CompId(id), &takes, document),
        });
        Some(TakeFolder {
            id,
            kind,
            bpm: Bpm::new(*bpm).unwrap_or_default(),
            tempo: document.record(id.0)?.tempo(*bpm),
            comps: comps.collect(),
            takes,
            start,
            end,
        })
    }

    /// All that a folder ever had, also those that are deleted or were taken back.
    pub(super) fn past_takes(&self, id: TakeFolderId, document: &Document) -> Vec<Take> {
        let takes = self.members.get(&id).map(|members| &members.takes);
        let takes = takes.into_iter().flatten().map(|id| id.0);
        let takes = in_order(takes, document).into_iter().enumerate();
        takes
            .filter_map(|(index, (id, record))| self.describe_take(TakeId(id), index, record))
            .map(|(take, _)| take)
            .collect()
    }

    /// `None` while its recording or its notes are not there.
    fn describe_take(
        &self,
        id: TakeId,
        index: usize,
        record: &Record,
    ) -> Option<(Take, TrackKind)> {
        let source = self.source(source_of_take(record)?)?;
        let (kind, start, end, author, played) = match &source.kind {
            SourceKind::Recording(recording) => {
                let edge = |field, whole: Ticks| record.integer(field).unwrap_or(whole);
                let start = edge(Field::LEFT, source.start).clamp(source.start, source.end - 1);
                let end = edge(Field::RIGHT, source.end).clamp(start + 1, source.end);
                (TrackKind::Audio, start, end, recording.author, None)
            }
            SourceKind::Midi { .. } => {
                let author = PersonId(record.object(Field::OWNER)?);
                let played = record
                    .integer(Field::LEFT)
                    .zip(record.integer(Field::RIGHT));
                (TrackKind::Instrument, -MAX_TIME, MAX_TIME, author, played)
            }
        };
        let name = match record.text(Field::NAME) {
            "" => format!("Take {}", index + 1),
            name => name.to_owned(),
        };
        let take = Take {
            id,
            name,
            source: source.id,
            start,
            end,
            played,
            author,
        };
        Some((take, kind))
    }

    fn comp_of(&self, id: CompId, takes: &[Take], document: &Document) -> Vec<CompPart> {
        let strokes = self.comp_parts.get(&id);
        let strokes = in_order(strokes.into_iter().flatten().copied(), document);
        let mut written: Vec<CompPart> = Vec::new();
        for (_, record) in strokes {
            if let Some(Birth::CompPart {
                start, end, take, ..
            }) = record.birth()
                && !record.is_deleted()
            {
                cover(&mut written, *start, *end, *take);
            }
        }
        let mut parts = Vec::new();
        for part in written {
            // Somebody may have deleted the take. The newest one that is there has
            // to do, so the oldest is put down first.
            let stand_ins = match takes.iter().any(|take| take.id == part.take) {
                true => &[],
                false => takes,
            };
            let chosen = takes.iter().filter(|take| take.id == part.take);
            for take in stand_ins.iter().chain(chosen) {
                let start = part.start.max(take.start);
                cover(&mut parts, start, part.end.min(take.end), Some(take.id));
            }
        }
        parts
    }

    /// What a region plays from a take folder if this is what is written about it.
    pub(crate) fn chosen(&self, region: &Record, document: &Document) -> Option<Chosen> {
        let written = region.object(Field::TAKE)?;
        let id = folder_of(written, document)?;
        let choice = match self.take_folder(id) {
            Some(folder) if folder.kind == TrackKind::Audio => folder.choice(written)?,
            _ => {
                let source = SourceId(region.object(Field::SOURCE)?);
                let mut takes = self.takes_of_notes(id, document);
                Choice::Take(takes.find(|(_, of)| *of == source)?.0)
            }
        };
        Some(Chosen { folder: id, choice })
    }

    pub(super) fn including_deleted(&self, clip: &Clip, document: &Document) -> Option<TakeFolder> {
        let Chosen {
            folder,
            choice: Choice::Take(id),
        } = clip.chosen?
        else {
            return None;
        };
        if clip.kind != TrackKind::Instrument || !document.record(id.0)?.is_deleted() {
            return None;
        }
        self.describe_take_folder(folder, document, Some(id))
    }

    /// All takes of notes that were ever in this folder, also those that are deleted.
    pub(crate) fn takes_of_notes<'a>(
        &'a self,
        folder: TakeFolderId,
        document: &'a Document,
    ) -> impl Iterator<Item = (TakeId, SourceId)> + 'a {
        let members = self.members.get(&folder);
        let takes = members.into_iter().flat_map(|members| &members.takes);
        takes.filter_map(|take| {
            let notes = document.record(take.0)?.object(Field::NOTES)?;
            Some((*take, SourceId(notes)))
        })
    }
}

/// The recording or the notes of a take.
pub(crate) fn source_of_take(take: &Record) -> Option<SourceId> {
    entry_of_take(take).and_then(|entry| match entry.value {
        Value::Object(source) => Some(SourceId(source)),
        _ => None,
    })
}

/// The same with who has written it.
pub(crate) fn entry_of_take(take: &Record) -> Option<&Entry> {
    let fields = [Field::SOURCE, Field::NOTES];
    fields.into_iter().find_map(|field| take.entry(field))
}

/// Which folder a take or a comp belongs to, also if it is deleted.
pub(crate) fn folder_of(id: ObjectId, document: &Document) -> Option<TakeFolderId> {
    match document.record(id)?.birth()? {
        Birth::Take { folder } | Birth::Comp { folder } => Some(*folder),
        _ => None,
    }
}

/// The oldest first. All computers must agree about it.
/// Whoever came first is first, after what a region had before it got takes.
fn in_order(ids: impl Iterator<Item = ObjectId>, document: &Document) -> Vec<(ObjectId, &Record)> {
    let mut records: Vec<_> = ids
        .filter_map(|id| Some((id, document.record(id)?)))
        .collect();
    records.sort_by_key(|(id, record)| (!id.is_original_take(), record.created(), *id));
    records
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_chosen_later_covers_what_was_there() {
        let [a, b] = [1, 2].map(TakeId::from_raw);
        let mut parts = Vec::new();
        let mut covered = |start, end, take| {
            cover(&mut parts, start, end, take);
            let parts = parts.iter().map(|p| (p.start, p.end, p.take));
            parts.collect::<Vec<_>>()
        };
        assert_eq!(covered(0, 100, Some(a)), [(0, 100, a)]);
        assert_eq!(covered(20, 20, Some(b)), [(0, 100, a)]);
        assert_eq!(
            covered(20, 40, Some(b)),
            [(0, 20, a), (20, 40, b), (40, 100, a)]
        );
        assert_eq!(
            covered(10, 30, Some(a)),
            [(0, 30, a), (30, 40, b), (40, 100, a)]
        );
        assert_eq!(
            covered(35, 60, None),
            [(0, 30, a), (30, 35, b), (60, 100, a)]
        );
        assert_eq!(covered(30, 60, Some(a)), [(0, 100, a)]);
        assert_eq!(covered(-5, 100, None), []);
    }

    #[test]
    fn comps_are_counted_with_letters() {
        assert_eq!(
            [0, 25, 26, 51, 52, 701, 702].map(letters),
            ["A", "Z", "AA", "AZ", "BA", "ZZ", "AAA"]
        );
    }
}
