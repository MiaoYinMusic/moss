//! What can stand in the table of a project.
//!
//! These types are the file format. The order of the variants and of the fields
//! must never change, and neither may the meaning of a [`Field`] number. New
//! data gets a new field or a new variant at the end. An older Moss keeps what
//! it does not understand as [`Value::Raw`] and passes it on.

use serde::{Deserialize, Serialize};

use crate::{
    CompId, FileHash, ObjectId, PersonId, SlotId, SourceId, TakeFolderId, TakeId, Ticks, TrackId,
};

/// Which value of an object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Field(pub u16);

impl Field {
    /// What the object is, and everything about it that never changes. Written
    /// once, when the object is created.
    pub const BIRTH: Self = Self(0);
    pub const DELETED: Self = Self(1);
    pub const NAME: Self = Self(2);
    pub const COLOUR: Self = Self(3);

    // The project.
    pub const BPM: Self = Self(10);
    /// Of an object whose id is made from the time at which it starts.
    pub const SIGNATURE: Self = Self(11);

    // Tracks.
    pub const ORDER: Self = Self(20);
    pub const VOLUME: Self = Self(21);
    pub const PAN: Self = Self(22);
    /// Of tracks and of clips.
    pub const MUTED: Self = Self(23);
    /// The Flex mode of an audio track. Not set: Flex is off.
    pub const FLEX: Self = Self(24);

    // Slots. Each parameter of an extension will be an object of its own, so
    // that two people can turn two knobs at the same time.
    pub const STRIP: Self = Self(30);
    pub const BYPASSED: Self = Self(31);
    pub const STATE: Self = Self(32);
    pub const OWNER: Self = Self(33);

    // Clips. 50 to 52 are kept for quantize, transpose and velocity, which will
    // be settings of a clip that do not touch the notes.
    pub const PLACEMENT: Self = Self(40);
    pub const LEFT: Self = Self(41);
    /// Not set: until the end of the source, however long it becomes.
    pub const RIGHT: Self = Self(42);
    pub const LOOP: Self = Self(43);
    pub const GAIN: Self = Self(44);
    pub const FADE_IN: Self = Self(45);
    pub const FADE_OUT: Self = Self(46);
    pub const FOLLOW_TEMPO: Self = Self(47);
    /// Not set: the newest one.
    pub const VERSION: Self = Self(48);
    /// Of clips and of takes. Of a clip that plays something from a take folder,
    /// what a Moss without take folders plays instead.
    pub const SOURCE: Self = Self(49);
    /// The take or the comp that the clip plays. Not set: the clip is no take
    /// folder, and plays its source.
    pub const TAKE: Self = Self(53);

    // Sources, notes and controller events. A note is created with all its
    // values in one; these replace single ones later.
    pub const LENGTH: Self = Self(60);
    pub const START: Self = Self(61);
    pub const KEY: Self = Self(62);
    pub const VELOCITY: Self = Self(63);
    pub const AMOUNT: Self = Self(64);
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Value {
    /// As if it had never been written.
    Unset,
    Flag(bool),
    Integer(i64),
    Number(f64),
    Text(String),
    Object(ObjectId),
    File(FileHash),
    /// Beats in a bar, and the note value of a beat.
    Signature(u8, u8),
    /// Where a plug-in slot is: the track and the position.
    Strip(TrackId, i64),
    Placement(Placement),
    Loop(Loop),
    Birth(Birth),
    /// Bytes of a newer version of Moss.
    #[serde(skip)]
    Raw(Box<[u8]>),
}

/// Where a clip is. This is one value, so that two people who drag a clip at
/// the same time never get a place that nobody chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placement {
    pub track: TrackId,
    /// The track whose instrument plays the notes. Not the same as `track` when
    /// somebody moved notes that only another person's instrument can play.
    pub sound_from: TrackId,
    /// This time of the source lies at `at` on the timeline.
    pub source_tick: Ticks,
    pub at: Ticks,
    /// The greater one lies on top where two clips start together.
    pub layer: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Loop {
    #[default]
    Off,
    /// Until the next clip on the track, or the end of the song.
    UntilNext,
    /// Until this time on the timeline.
    Until(Ticks),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Birth {
    Track(TrackKind),
    Slot(Box<Device>),
    Midi {
        copied_from: Option<SourceId>,
        /// The time signature of the source's own bars. Beat zero is always on
        /// a bar line.
        signature: (u8, u8),
    },
    Recording(Box<RecordingBirth>),
    Clip,
    Note {
        source: SourceId,
        start: Ticks,
        length: Ticks,
        key: u8,
        velocity: u8,
    },
    Control {
        source: SourceId,
        tick: Ticks,
        kind: ControlKind,
        amount: f32,
    },
    Version(Box<VersionBirth>),
    Person,
    /// Of a recording. [`Field::START`] moves it.
    FlexMarker {
        source: SourceId,
        frame: i64,
        heard_at: i64,
    },
    /// Takes and comps of one part of the song belong to it. It has a clock like
    /// a source, with this tempo.
    TakeFolder {
        bpm: f64,
    },
    /// [`Field::SOURCE`] is its recording, whose beat zero is that of the folder.
    /// [`Field::LEFT`] and [`Field::RIGHT`] say which part of it.
    Take {
        folder: TakeFolderId,
    },
    Comp {
        folder: TakeFolderId,
    },
    /// Covers what was chosen for this part of the comp before, also with
    /// silence.
    CompPart {
        comp: CompId,
        start: Ticks,
        end: Ticks,
        take: Option<TakeId>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackKind {
    /// Clips hold notes, played by the track's instrument plugin.
    Instrument,
    /// Clips hold audio.
    Audio,
}

/// What sits in a slot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Device {
    Vst3(Plugin),
}

impl Device {
    pub fn is_instrument(&self) -> bool {
        match self {
            Self::Vst3(plugin) => plugin.is_instrument,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Vst3(plugin) => &plugin.name,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plugin {
    /// The class id of the VST3 component. It identifies the plug-in on every
    /// computer; the path does not.
    pub class_id: [u8; 16],
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub is_instrument: bool,
}

/// A kind of controller event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ControlKind {
    /// A MIDI controller, 0 to 127. Its amount is 0 to 1.
    Controller(u8),
    /// From -1 to 1.
    PitchBend,
    /// Channel pressure, 0 to 1.
    Pressure,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecordingBirth {
    pub file: FileHash,
    pub frames: u64,
    pub beat_zero: i64,
    pub bpm: f64,
    pub author: PersonId,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VersionBirth {
    pub source: SourceId,
    pub slots: Vec<SlotId>,
    pub recipe: [u8; 32],
    pub music: [u8; 32],
    pub file: FileHash,
    pub gain: f64,
    pub bpm: f64,
    pub beat_zero: i64,
    pub frames: u64,
    pub length: Ticks,
}

impl Value {
    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        match self {
            Self::Raw(bytes) => bytes.to_vec(),
            known => postcard::to_stdvec(known).expect("values have no types that postcard lacks"),
        }
    }

    pub(crate) fn from_bytes(bytes: &[u8]) -> Self {
        match postcard::take_from_bytes(bytes) {
            // Something behind the value belongs to a newer version.
            Ok((value, [])) => value,
            _ => Self::Raw(bytes.into()),
        }
    }
}

impl From<bool> for Value {
    /// Everything is off until somebody switches it on, so that switching it on
    /// and off again leaves nothing behind.
    fn from(value: bool) -> Self {
        match value {
            true => Self::Flag(true),
            false => Self::Unset,
        }
    }
}

impl From<i64> for Value {
    fn from(value: i64) -> Self {
        Self::Integer(value)
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Self::Number(value)
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<FileHash> for Value {
    fn from(value: FileHash) -> Self {
        Self::File(value)
    }
}

impl From<Placement> for Value {
    fn from(value: Placement) -> Self {
        Self::Placement(value)
    }
}

impl From<Birth> for Value {
    fn from(value: Birth) -> Self {
        Self::Birth(value)
    }
}

/// `None` takes the value back.
impl<T: Into<Self>> From<Option<T>> for Value {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Unset, Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_and_what_is_unknown_is_kept() {
        let id = ObjectId::from_raw(1 << 70 | 5);
        for value in [
            Value::Unset,
            Value::Integer(-5),
            Value::Text("和弦".into()),
            Value::Loop(Loop::Until(7)),
            Value::Birth(Birth::Note {
                source: SourceId(id),
                start: 1,
                length: 2,
                key: 3,
                velocity: 4,
            }),
        ] {
            assert_eq!(Value::from_bytes(&value.to_bytes()), value);
        }
        // An unknown variant, a known one that has grown, and nothing.
        let mut longer = Value::Flag(true).to_bytes();
        longer.push(9);
        for bytes in [&[200, 1, 2, 3][..], &longer, &[]] {
            let value = Value::from_bytes(bytes);
            assert_eq!(value, Value::Raw(bytes.into()));
            assert_eq!(value.to_bytes(), bytes);
        }
    }
}
