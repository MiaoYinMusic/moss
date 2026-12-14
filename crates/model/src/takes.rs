//! Take folders: several recordings of one part of a song, and comps that are put
//! together from them.
//!
//! A folder has a clock, like a source, and every take in it has the same beat
//! zero. So a region that is a take folder is a window like every other one, and
//! moving or cutting it knows nothing of takes.
//!
//! A comp is written as strokes, one over the other. Two people who choose
//! different parts at the same time both get what they wanted.

use std::collections::BTreeSet;

use crate::table::Record;
use crate::value::Birth;
use crate::{
    Bpm, Clip, CompId, Document, Field, FileHash, ObjectId, PersonId, Project, SourceId,
    TakeFolderId, TakeId, Ticks,
};

#[derive(Clone, Debug, PartialEq)]
pub struct TakeFolder {
    pub id: TakeFolderId,
    /// Of its clock. Takes that were recorded at another tempo are stretched if
    /// the region does not follow the tempo of the project.
    pub bpm: Bpm,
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
    /// The part of the recording that belongs to it, in time of the folder.
    pub start: Ticks,
    pub end: Ticks,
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
    let mut after = Vec::with_capacity(parts.len() + 2);
    for part in parts.iter() {
        let left = CompPart {
            end: part.end.min(start),
            ..*part
        };
        let right = CompPart {
            start: part.start.max(end),
            ..*part
        };
        after.extend(
            [left, right]
                .into_iter()
                .filter(|part| part.start < part.end),
        );
    }
    after.extend(take.map(|take| CompPart { start, end, take }));
    after.sort_by_key(|part| part.start);
    // The same take going on is no seam.
    after.dedup_by(|next, part| {
        let goes_on = part.take == next.take && part.end == next.start;
        if goes_on {
            part.end = next.end;
        }
        goes_on
    });
    *parts = after;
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
        self.take_folder(clip.chosen?.folder)
    }

    /// How far the edges of a region could be pulled, in time of its source. Notes
    /// have no such limit.
    pub fn limits(&self, clip: &Clip) -> Option<(Ticks, Ticks)> {
        match self.takes_of(clip) {
            Some(folder) => Some((folder.start, folder.end)),
            None => self.source(clip.source).map(|s| (s.start, s.end)),
        }
    }

    /// What a region plays between its edges. Where a take folder has nothing to
    /// play, there is none.
    pub fn sections(&self, clip: &Clip) -> Vec<Section> {
        let (first, last) = (clip.source_start, clip.source_end);
        let Some((folder, chosen)) = self.takes_of(clip).zip(clip.chosen) else {
            return vec![Section {
                start: first,
                end: last,
                source: clip.source,
                take: None,
            }];
        };
        let parts = folder.parts(chosen.choice).into_iter();
        let sections = parts.filter_map(|part| {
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
    pub fn files_of(&self, clip: &Clip) -> Vec<FileHash> {
        let sources: Vec<_> = match self.takes_of(clip) {
            Some(folder) => folder.takes.iter().map(|take| take.source).collect(),
            None => vec![clip.source],
        };
        let mut files = Vec::new();
        for recording in sources.iter().filter_map(|source| self.recording(*source)) {
            if !files.contains(&recording.file) {
                files.push(recording.file);
            }
        }
        files
    }

    /// Finds out again what is in this folder.
    pub(crate) fn refresh_take_folder(&mut self, id: TakeFolderId, document: &Document) {
        match self.describe_take_folder(id, document) {
            Some(folder) => drop(self.take_folders.insert(id, folder)),
            None => drop(self.take_folders.remove(&id)),
        }
    }

    fn describe_take_folder(&self, id: TakeFolderId, document: &Document) -> Option<TakeFolder> {
        let Birth::TakeFolder { bpm } = document.record(id.0)?.birth()? else {
            return None;
        };
        let members = self.members.get(&id)?;
        let takes = in_order(members.takes.iter().map(|id| id.0), document);
        let takes = takes.into_iter().enumerate();
        // Numbers go on counting what is deleted, so that nothing changes its name.
        let takes: Vec<_> = takes
            .filter(|(_, (_, record))| !record.is_deleted())
            .filter_map(|(index, (id, record))| self.describe_take(TakeId(id), index, record))
            .collect();
        let start = takes.iter().map(|take| take.start).min()?;
        let end = takes.iter().map(|take| take.end).max()?;

        let comps = in_order(members.comps.iter().map(|id| id.0), document);
        let comps = comps.into_iter().enumerate();
        let comps = comps.filter(|(_, (_, record))| !record.is_deleted());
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
            bpm: Bpm::new(*bpm).unwrap_or_default(),
            comps: comps.collect(),
            takes,
            start,
            end,
        })
    }

    /// `None` while its recording is not there.
    fn describe_take(&self, id: TakeId, index: usize, record: &Record) -> Option<Take> {
        let source = self.source(SourceId(record.object(Field::SOURCE)?))?;
        let recording = self.recording(source.id)?;
        let edge = |field, whole: Ticks| record.integer(field).unwrap_or(whole);
        let start = edge(Field::LEFT, source.start).clamp(source.start, source.end - 1);
        Some(Take {
            id,
            name: match record.text(Field::NAME) {
                "" => format!("Take {}", index + 1),
                name => name.to_owned(),
            },
            source: source.id,
            start,
            end: edge(Field::RIGHT, source.end).clamp(start + 1, source.end),
            author: recording.author,
        })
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

    /// What a region plays if this is what is written about it.
    pub(crate) fn chosen(
        &self,
        written: ObjectId,
        document: &Document,
    ) -> Option<(Chosen, &TakeFolder)> {
        let id = folder_of(written, document)?;
        let folder = self.take_folder(id)?;
        let choice = folder.choice(written)?;
        Some((Chosen { folder: id, choice }, folder))
    }
}

/// Which folder a take or a comp belongs to, also if it is deleted.
pub(crate) fn folder_of(id: ObjectId, document: &Document) -> Option<TakeFolderId> {
    match document.record(id)?.birth()? {
        Birth::Take { folder } | Birth::Comp { folder } => Some(*folder),
        _ => None,
    }
}

/// The oldest first. All computers must agree about it.
fn in_order(ids: impl Iterator<Item = ObjectId>, document: &Document) -> Vec<(ObjectId, &Record)> {
    let mut records: Vec<_> = ids
        .filter_map(|id| Some((id, document.record(id)?)))
        .collect();
    records.sort_by_key(|(id, record)| (record.created(), *id));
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
