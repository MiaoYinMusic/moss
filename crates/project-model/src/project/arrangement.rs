//! The two named lanes above the tracks. A section's position follows from
//! its neighbours, so concurrent resizes cannot leave a gap. A border that is
//! dragged is written down on both of its sides, as the way that it has gone. So
//! two people can drag the two borders of one section at the same time.

use std::collections::BTreeSet;

use crate::change_table::Record;
use crate::project::value::Birth;
use crate::{
    Document, Field, MAX_TIME, MarkerId, ObjectId, PersonId, Project, SongSectionId, Ticks,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    pub id: MarkerId,
    pub tick: Ticks,
    pub name: String,
    pub author: PersonId,
    pub colour: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SongSection {
    pub id: SongSectionId,
    /// The sum of the lengths before it.
    pub start: Ticks,
    pub length: Ticks,
    pub name: String,
    pub colour: Option<u32>,
}

/// What is written down. Not possible as it is if two people have made one section
/// shorter from both sides.
pub(crate) fn length_of(record: &Record, first: Ticks) -> Ticks {
    let way = |field| record.integer(field).unwrap_or_default();
    (first.saturating_add(way(Field::RIGHT))).saturating_sub(way(Field::LEFT))
}

impl Project {
    /// In time order, then by id.
    pub fn markers(&self) -> &[Marker] {
        &self.markers
    }

    /// From tick zero, without gaps.
    pub fn song_sections(&self) -> &[SongSection] {
        &self.song_sections
    }

    /// Muted regions and loop repeats count too.
    pub fn song_section_has_content(&self, id: SongSectionId) -> bool {
        self.song_sections
            .iter()
            .find(|s| s.id == id)
            .is_some_and(|s| {
                self.clips()
                    .any(|c| c.start < s.start + s.length && c.repeats_until > s.start)
            })
    }

    pub(crate) fn refresh_arrangement(&mut self, doc: &Document, mut ids: BTreeSet<ObjectId>) {
        // Names of unnamed objects depend on the order of all the others.
        ids.extend(self.markers.drain(..).map(|m| m.id.0));
        ids.extend(self.song_sections.drain(..).map(|s| s.id.0));
        let mut sections = Vec::new();
        for id in ids {
            let Some(r) = doc.record(id).filter(|r| !r.is_deleted()) else {
                continue;
            };
            let name = r.text(Field::NAME).to_owned();
            let colour = r.colour().filter(|&rgb| rgb <= 0xffffff);
            match r.birth() {
                Some(Birth::Marker { tick, author }) => self.markers.push(Marker {
                    id: MarkerId(id),
                    tick: r.integer(Field::START).unwrap_or(*tick).clamp(0, MAX_TIME),
                    name,
                    author: *author,
                    colour,
                }),
                Some(Birth::SongSection { length }) => {
                    let order = r.integer(Field::ORDER).unwrap_or_default();
                    let length = length_of(r, *length).clamp(1, MAX_TIME);
                    sections.push((order, SongSectionId(id), length, name, colour));
                }
                _ => {}
            }
        }
        self.markers.sort_unstable_by_key(|m| (m.tick, m.id));
        for (i, m) in self.markers.iter_mut().enumerate() {
            if m.name.is_empty() {
                m.name = format!("Marker {}", i + 1);
            }
        }
        sections.sort_unstable_by_key(|s| (s.0, s.1));
        let mut start = 0;
        // Two legal appends can together exceed the longest project. Keep
        // each section reachable and give every later one at least one tick.
        let count = sections.len();
        for (i, (_, id, length, mut name, colour)) in sections.into_iter().enumerate() {
            let length = length.min(MAX_TIME - start - (count - i - 1) as Ticks);
            if name.is_empty() {
                name = format!("Section {}", self.song_sections.len() + 1);
            }
            self.song_sections.push(SongSection {
                id,
                start,
                length,
                name,
                colour,
            });
            start += length;
        }
    }
}
