use std::collections::BTreeMap;
use std::fmt;

use ulid::Ulid;

use crate::{Bpm, Ticks};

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
    pub(crate) tracks: BTreeMap<TrackId, Track>,
    pub(crate) clips: BTreeMap<ClipId, Clip>,
}

impl Project {
    pub fn bpm(&self) -> Bpm {
        self.bpm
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
