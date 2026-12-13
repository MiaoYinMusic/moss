use std::collections::BTreeMap;
use std::fmt;

use ulid::Ulid;

use crate::{Bars, Bpm, Ticks};

macro_rules! entity_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(Ulid);

        impl $name {
            pub fn generate() -> Self {
                Self(Ulid::generate())
            }

            /// A reproducible id, for synthetic projects and tests.
            pub const fn from_raw(raw: u128) -> Self {
                Self(Ulid(raw))
            }

            pub const fn raw(self) -> u128 {
                self.0.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self.0)
            }
        }
    };
}

entity_id!(
    /// Stable identity of a track.
    TrackId
);
entity_id!(
    /// Stable identity of a clip. It survives moves between tracks.
    ClipId
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    /// Clips hold notes, played by the track's instrument plugin.
    Instrument,
    /// Clips hold audio. In the spike this is a synthetic test tone.
    Audio,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub id: TrackId,
    pub name: String,
    pub kind: TrackKind,
    /// Sort key. Gaps between keys let a track be inserted without renumbering
    /// its neighbours; equal keys fall back to the id, so order is total.
    pub order: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Note {
    /// Relative to the clip start.
    pub start: Ticks,
    pub length: Ticks,
    /// MIDI key number, 0..=127.
    pub key: u8,
    /// MIDI velocity, 1..=127.
    pub velocity: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ClipContent {
    Notes(Vec<Note>),
    /// Synthetic audio. The seed picks the waveform that is drawn; the engine
    /// plays a plain sine per track instead.
    Tone {
        seed: u64,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub id: ClipId,
    pub track: TrackId,
    pub start: Ticks,
    pub length: Ticks,
    pub content: ClipContent,
}

impl Clip {
    pub fn end(&self) -> Ticks {
        self.start + self.length
    }
}

/// Entities live in flat id-keyed maps (a clip names its track, a track does
/// not own a clip list). Moving a clip is then one write of (track, start), not
/// a delete plus an insert, which is the shape a CRDT wants.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Project {
    pub(crate) bpm: Bpm,
    pub(crate) bars: Bars,
    pub(crate) tracks: BTreeMap<TrackId, Track>,
    pub(crate) clips: BTreeMap<ClipId, Clip>,
}

impl Project {
    pub fn bpm(&self) -> Bpm {
        self.bpm
    }

    /// The time signatures, and where they put the bar lines.
    pub fn bars(&self) -> &Bars {
        &self.bars
    }

    pub fn track(&self, id: TrackId) -> Option<&Track> {
        self.tracks.get(&id)
    }

    pub fn clip(&self, id: ClipId) -> Option<&Clip> {
        self.clips.get(&id)
    }

    /// Tracks in display order.
    pub fn tracks_in_order(&self) -> Vec<&Track> {
        let mut tracks: Vec<_> = self.tracks.values().collect();
        tracks.sort_by_key(|t| (t.order, t.id));
        tracks
    }

    pub fn track_count(&self) -> usize {
        self.tracks.len()
    }

    /// All clips, in id order.
    pub fn clips(&self) -> impl ExactSizeIterator<Item = &Clip> {
        self.clips.values()
    }

    /// Where the last clip ends.
    pub fn end(&self) -> Ticks {
        self.clips.values().map(Clip::end).max().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Command;

    #[test]
    fn the_project_ends_when_the_last_sounding_clip_ends() {
        let mut project = Project::default();
        let track = TrackId::from_raw(1);
        project
            .apply(Command::AddTrack(Track {
                id: track,
                name: String::new(),
                kind: TrackKind::Audio,
                order: 0,
            }))
            .unwrap();
        let long = ClipId::from_raw(1);
        for (id, start, length) in [(long, 0, 960), (ClipId::from_raw(2), 480, 240)] {
            project
                .apply(Command::AddClip(Clip {
                    id,
                    track,
                    start,
                    length,
                    content: ClipContent::Tone { seed: 0 },
                }))
                .unwrap();
        }

        assert_eq!(project.end(), 960);
        project.apply(Command::RemoveClip(long)).unwrap();
        assert_eq!(project.end(), 720);
    }

    #[test]
    fn tracks_with_equal_display_order_sort_by_id() {
        let mut project = Project::default();
        for (id, order) in [(3, 0), (2, -1), (1, 0)] {
            project
                .apply(Command::AddTrack(Track {
                    id: TrackId::from_raw(id),
                    name: String::new(),
                    kind: TrackKind::Audio,
                    order,
                }))
                .unwrap();
        }

        let ids: Vec<_> = project
            .tracks_in_order()
            .iter()
            .map(|track| track.id.raw())
            .collect();
        assert_eq!(ids, [2, 1, 3]);
    }
}
