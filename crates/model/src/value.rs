//! What can stand in the table of a project.
//!
//! These types are the file format. The order of the variants and of the fields
//! must never change, and neither may the meaning of a [`Field`] number. New
//! data gets a new field or a new variant at the end. An older Moss keeps what
//! it does not understand as [`Value::Raw`] and passes it on.

use serde::{Deserialize, Serialize};

use crate::{
    CompId, FileHash, MAX_VOLUME_DB, MIN_VOLUME_DB, Motion, ObjectId, PersonId, SendId, SlotId,
    SourceId, TakeFolderId, TakeId, Ticks, TrackId, fader_decibels, fader_position,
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
    /// Of the same objects. `false`: from here on nobody has chosen a key.
    pub const KEY_SIGNATURE: Self = Self(12);
    pub const CHORD: Self = Self(13);

    // Tracks.
    pub const ORDER: Self = Self(20);
    pub const VOLUME: Self = Self(21);
    pub const PAN: Self = Self(22);
    /// Of tracks and of clips.
    pub const MUTED: Self = Self(23);
    /// The Flex mode of an audio track. Not set: Flex is off.
    pub const FLEX: Self = Self(24);
    /// An explicit destination, or true for No Output. Unset follows the stack.
    pub const OUTPUT: Self = Self(25);
    /// Whether a bus or the main output has a row in the tracks area.
    pub const SHOWN: Self = Self(26);
    pub const IGNORES_AUTOMATION: Self = Self(27);
    /// The enclosing folder or summing bus.
    pub const STACK: Self = Self(28);

    // Slots.
    pub const STRIP: Self = Self(30);
    pub const BYPASSED: Self = Self(31);
    pub const STATE: Self = Self(32);
    pub const OWNER: Self = Self(33);
    pub const SIDE_CHAIN: Self = Self(34);

    pub const INPUT: Self = Self(35);
    pub const INPUT_SLOT: Self = Self(36);
    pub const OUTPUT_NAMES: Self = Self(37);
    /// Display names for automated plug-in parameters, as id-tab-name lines.
    pub const PARAMETER_NAMES: Self = Self(38);

    // Additional stereo files of a render. Pair zero lives in VersionBirth.
    pub(crate) fn output_file(pair: u8) -> Self {
        Self(100 + u16::from(pair))
    }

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
    /// Of a comp that came with a copy of a region: that copy. Not set: somebody made it,
    /// or gave it a name.
    pub const MADE_FOR: Self = Self(54);

    // Sources, notes, controller events and points of automation. A note is
    // created with all its values in one; these replace single ones later.
    pub const LENGTH: Self = Self(60);
    pub const START: Self = Self(61);
    pub const KEY: Self = Self(62);
    pub const VELOCITY: Self = Self(63);
    pub const AMOUNT: Self = Self(64);
    pub const BEND: Self = Self(65);
    pub const TEMPO: Self = Self(66);

    // Sends. [`Self::BYPASSED`] is the fourth.
    /// Not set: the bus that it was created with.
    pub const SEND_TO: Self = Self(70);
    pub const LEVEL: Self = Self(71);
    pub const TAP: Self = Self(72);

    // A cut can leave part of a fade, and a stack of overlapping clips.
    pub const FADE_IN_BEFORE: Self = Self(73);
    pub const FADE_OUT_AFTER: Self = Self(74);
    pub const LAYER_OFFSET: Self = Self(75);
    pub const LEFT_FRACTION: Self = Self(76);
    pub const RIGHT_FRACTION: Self = Self(77);
    pub const PASS_LENGTH: Self = Self(78);

    pub const FADE_IN_CURVE: Self = Self(79);
    pub const FADE_OUT_CURVE: Self = Self(80);
    pub const FADE_TYPE: Self = Self(81);
    pub const REVERSE: Self = Self(82);
    pub const STRETCH: Self = Self(83);

    pub const TRANSPOSE: Self = Self(84);
    pub const FINE_TUNE: Self = Self(85);
    pub const ZONE: Self = Self(90);
    /// Of a note in a recording, see [`PitchNote`](crate::PitchNote).
    pub const SHIFT: Self = Self(91);
    pub const DRIFT_IN: Self = Self(92);
    pub const DRIFT_OUT: Self = Self(93);
    pub const VIBRATO: Self = Self(94);
    pub const NOTE_GAIN: Self = Self(95);
    pub const FORMANT: Self = Self(96);
    // A split or joined note exists even with all controls at their defaults.
    pub const PITCH_PART: Self = Self(97);
    pub const PITCH_END: Self = Self(98);
    // Keep a plain X fade as the fallback for an older player.
    pub const COMP_SEAM: Self = Self(99);
    pub const CROSS_LENGTH: Self = Self(86);

    /// Of a mixer group. Each switch is a value of its own.
    pub const GROUP_VOLUME: Self = Self(100);
    pub const GROUP_MUTE: Self = Self(101);
    pub const GROUP_PAN: Self = Self(102);
    pub const GROUP_SENDS: [Self; 8] = [
        Self(103),
        Self(104),
        Self(105),
        Self(106),
        Self(107),
        Self(108),
        Self(109),
        Self(110),
    ];
    pub const GROUP_COLOUR: Self = Self(111);
    pub const GROUP_REGION_SELECTION: Self = Self(112);
    pub const GROUP_QUANTIZE_LOCKED: Self = Self(113);
    pub const GROUP_SOLO: Self = Self(114);
    pub const GROUP_RECORD_ENABLE: Self = Self(115);
    pub const GROUP_AUTOMATION_MODE: Self = Self(116);
    const PARAMETERS: u16 = 1000;

    /// A knob of a built-in effect. Each is a value of its own, so that two people
    /// can turn two knobs at the same time. Not set: where the knob is at first.
    pub(crate) fn parameter(id: u16) -> Option<Self> {
        id.checked_add(Self::PARAMETERS).map(Self)
    }

    pub(crate) fn as_parameter(self) -> Option<u16> {
        self.0.checked_sub(Self::PARAMETERS)
    }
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
    Tempo(Vec<(Ticks, f64)>),
    /// The source edge this belongs to, and the remaining fraction in frames.
    Cut(Ticks, f64),
    /// Repeat spacing for this pair of source edges, until the next trim.
    PassLength {
        left: Ticks,
        right: Ticks,
        ticks: Ticks,
    },
    Zone(Box<crate::Zone>),
    Key(crate::KeySignature),
    Chord(crate::Chord),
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

impl Placement {
    /// Where the zero of the source lies, as long as the tempo is the same.
    pub(crate) fn zero(&self) -> Ticks {
        self.at - self.source_tick
    }

    pub(crate) fn later(self, by: Ticks) -> Self {
        Self {
            at: self.at + by,
            ..self
        }
    }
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
    /// A copy of the signal of a track that goes into a bus.
    Send {
        track: TrackId,
        to: TrackId,
    },
    /// A point on a curve of automation, at a time of the project.
    /// [`Field::START`] and [`Field::AMOUNT`] replace its time and value.
    Point {
        of: Automated,
        tick: Ticks,
        value: f64,
    },
    /// A part of a track behind effects that not everybody has.
    Print(Box<PrintBirth>),
    Marker {
        tick: Ticks,
        author: PersonId,
    },
    SongSection {
        length: Ticks,
    },
    Zone(SlotId),
    PitchNote {
        source: SourceId,
        from: u64,
        to: u64,
        heard: i32,
    },
    /// Of channel strips, in the mixer.
    Group,
    /// Its id is made of both, so that two people who add the same track to a group
    /// add it once.
    Membership {
        group: ObjectId,
        track: TrackId,
    },
    Chord {
        start: Ticks,
        length: Ticks,
        chord: crate::Chord,
        author: PersonId,
    },
}

/// What a curve of automation moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Automated {
    /// In decibels.
    Volume(TrackId),
    /// From -1 to 1.
    Pan(TrackId),
    /// 1 is muted, 0 is not.
    Mute(TrackId),
    /// Of a send, in decibels.
    Level(SendId),
    /// A knob of a built-in effect, from 0 to 1 of its travel.
    Knob(SlotId, u16),
    /// Normalized plug-in parameter. On instrument tracks its points live in regions.
    Parameter(SlotId, u32),
    Tempo,
}

impl Automated {
    /// How its value gets from one point to the next.
    pub fn motion(self) -> Motion {
        match self {
            Self::Volume(_) | Self::Level(_) => Motion::Fader,
            Self::Pan(_) | Self::Knob(..) | Self::Parameter(..) => Motion::Straight,
            Self::Mute(_) | Self::Tempo => Motion::Step,
        }
    }

    /// The nearest value that it can have.
    pub fn limit(self, value: f64) -> f64 {
        match self {
            Self::Volume(_) | Self::Level(_) => value.clamp(MIN_VOLUME_DB, MAX_VOLUME_DB),
            Self::Tempo => value.clamp(crate::Bpm::MIN, crate::Bpm::MAX),
            Self::Pan(_) => value.clamp(-1.0, 1.0),
            Self::Mute(_) => f64::from(value >= 0.5),
            Self::Knob(..) | Self::Parameter(..) => value.clamp(0.0, 1.0),
        }
    }

    /// The same course with fewer points. See [`thinned`](crate::thinned).
    pub fn thinned(self, points: &[(Ticks, f64)], tolerance: f64) -> Vec<(Ticks, f64)> {
        crate::thinned(points, self.motion(), |value| self.height(value), tolerance)
    }

    /// How far up this value lies where the curve is drawn, from 0 to 1. Lines
    /// between two points are straight there.
    pub fn height(self, value: f64) -> f64 {
        match self {
            Self::Volume(_) | Self::Level(_) => fader_position(value),
            Self::Tempo => (value - crate::Bpm::MIN) / (crate::Bpm::MAX - crate::Bpm::MIN),
            Self::Pan(_) => (value + 1.0) / 2.0,
            Self::Mute(_) | Self::Knob(..) | Self::Parameter(..) => value,
        }
    }

    /// The opposite of [`Self::height`].
    pub fn value_at(self, height: f64) -> f64 {
        let height = height.clamp(0.0, 1.0);
        match self {
            Self::Volume(_) | Self::Level(_) => fader_decibels(height),
            Self::Tempo => crate::Bpm::MIN + height * (crate::Bpm::MAX - crate::Bpm::MIN),
            Self::Pan(_) => height * 2.0 - 1.0,
            Self::Mute(_) => f64::from(height >= 0.5),
            Self::Knob(..) | Self::Parameter(..) => height,
        }
    }
}

/// Where a send takes the signal from. A muted track sends nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tap {
    #[default]
    PostPan,
    PostFader,
    /// After the effects.
    PreFader,
}

impl Tap {
    pub(crate) fn number(self) -> i64 {
        match self {
            Self::PostPan => 0,
            Self::PostFader => 1,
            Self::PreFader => 2,
        }
    }

    pub(crate) fn from_number(number: i64) -> Self {
        match number {
            1 => Self::PostFader,
            2 => Self::PreFader,
            _ => Self::PostPan,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackKind {
    /// Clips hold notes, played by the track's instrument plugin.
    Instrument,
    /// Clips hold audio.
    Audio,
    /// Other tracks and sends go into it. It has no clips.
    Bus,
    /// [`TrackId::OUTPUT`], which always exists and is never written down.
    Output,
    /// A remote fader with no audio path of its own.
    Folder,
}

impl TrackKind {
    /// Whether clips can be on it.
    pub fn has_clips(self) -> bool {
        matches!(self, Self::Instrument | Self::Audio)
    }
}

/// What sits in a slot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Device {
    Vst3(Plugin),
    /// Belongs to nobody: it runs on every computer, so everybody hears it and
    /// may change it.
    BuiltIn(BuiltIn),
    Instrument {
        number: u16,
        name: String,
    },
    AudioUnit(Plugin),
    MidiFx(crate::MidiEffect),
}

impl From<Plugin> for Device {
    fn from(plugin: Plugin) -> Self {
        Self::Vst3(plugin)
    }
}

impl Device {
    pub fn is_audio_unit(&self) -> bool {
        matches!(self, Self::AudioUnit(_))
    }

    pub fn vst3(&self) -> Option<&Plugin> {
        if let Self::Vst3(plugin) = self {
            Some(plugin)
        } else {
            None
        }
    }
    pub fn is_instrument(&self) -> bool {
        match self {
            Self::Vst3(plugin) | Self::AudioUnit(plugin) => plugin.is_instrument,
            Self::BuiltIn(_) | Self::MidiFx(_) => false,
            Self::Instrument { .. } => true,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Vst3(plugin) | Self::AudioUnit(plugin) => &plugin.name,
            Self::BuiltIn(effect) => &effect.name,
            Self::MidiFx(effect) => effect.name(),
            Self::Instrument { name, .. } => name,
        }
    }

    pub fn has_knobs(&self) -> bool {
        matches!(
            self,
            Self::BuiltIn(_) | Self::MidiFx(_) | Self::Instrument { .. }
        )
    }

    /// Compressor and Gate have stable built-in numbers. External effects
    /// negotiate their inputs only when the instance starts.
    pub fn accepts_side_chain(&self) -> bool {
        !self.is_instrument()
            && (self.plugin().is_some()
                || self.built_in().is_some_and(|b| matches!(b.effect, 2 | 6)))
    }

    pub fn built_in(&self) -> Option<&BuiltIn> {
        match self {
            Self::BuiltIn(effect) => Some(effect),
            Self::Vst3(_) | Self::AudioUnit(_) | Self::MidiFx(_) | Self::Instrument { .. } => None,
        }
    }

    /// Which plug-in it is, whatever its version. The formats count apart.
    pub fn class(&self) -> Option<(bool, [u8; 16])> {
        Some((self.is_audio_unit(), self.plugin()?.class_id))
    }

    pub fn plugin(&self) -> Option<&Plugin> {
        match self {
            Self::Vst3(plugin) | Self::AudioUnit(plugin) => Some(plugin),
            Self::BuiltIn(_) | Self::MidiFx(_) | Self::Instrument { .. } => None,
        }
    }
}

/// An effect that is a part of Moss. This crate knows only its number; what it
/// does, and what its knobs mean, is in `moss-effects`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuiltIn {
    pub effect: u16,
    /// For a Moss that is older than the effect.
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plugin {
    /// Raw VST3 class or AU type, subtype and manufacturer in byte order as
    /// written, followed by four zero bytes. The device supplies the format.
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
    /// Normalized VST3 value, 0 to 1. Count matching classes from zero,
    /// including bypassed slots, so that a copy can use its own plug-ins.
    Parameter {
        device: [u8; 16],
        nth: u8,
        parameter: u32,
    },
    /// The same address in the Audio Units namespace. Class bytes can coincide.
    AudioUnitParameter {
        device: [u8; 16],
        nth: u8,
        parameter: u32,
    },
}

impl ControlKind {
    pub fn is_parameter(self) -> bool {
        matches!(
            self,
            Self::Parameter { .. } | Self::AudioUnitParameter { .. }
        )
    }

    pub fn motion(self) -> Motion {
        match self {
            Self::Parameter { .. } | Self::AudioUnitParameter { .. } => Motion::Straight,
            Self::Controller(_) | Self::PitchBend | Self::Pressure => Motion::Step,
        }
    }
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrintBirth {
    /// Each with a hash of how it was set.
    pub effects: Vec<(SlotId, [u8; 32])>,
    pub recipe: [u8; 32],
    pub file: FileHash,
    pub gain: f64,
    pub bpm: f64,
    pub frames: u64,
    /// The tail comes after it.
    pub length: Ticks,
    pub pieces: Vec<PrintPiece>,
}

/// A part of a file that went into a print.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrintPiece {
    pub file: FileHash,
    /// In the print.
    pub start: Ticks,
    pub end: Ticks,
    pub first_frame: i64,
    pub frames: u64,
    pub gain_db: f64,
    pub speed: f64,
    pub fade_in_ms: f64,
    pub fade_out_ms: f64,
    /// A hash of how Flex bends the file.
    pub flex: Option<[u8; 32]>,
}

impl Value {
    pub(crate) fn append_to(&self, mut bytes: Vec<u8>) -> Vec<u8> {
        match self {
            Self::Raw(raw) => {
                bytes.extend_from_slice(raw);
                bytes
            }
            known => {
                postcard::to_extend(known, bytes).expect("values have no types that postcard lacks")
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        self.append_to(Vec::new())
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
    fn instrument_tags_append_and_future_devices_survive() {
        let slot = |device| Value::Birth(Birth::Slot(Box::new(device))).to_bytes();
        let effect = slot(Device::BuiltIn(BuiltIn {
            effect: 0,
            name: "".into(),
        }));
        let mut new = slot(Device::Instrument {
            number: 0,
            name: "".into(),
        });
        let index = effect.iter().zip(&new).position(|(a, b)| a != b).unwrap();
        assert_eq!((effect[index], new[index]), (1, 2));
        assert_eq!(Value::from_bytes(&new).to_bytes(), new);
        let midi = slot(Device::MidiFx(crate::MidiEffect::Arpeggiator));
        assert_eq!(midi[index], 4);
        assert_eq!(Value::from_bytes(&midi).to_bytes(), midi);
        new[index] = 5;
        assert_eq!(Value::from_bytes(&new), Value::Raw(new.clone().into()));
        assert_eq!(Value::from_bytes(&new).to_bytes(), new);
    }

    #[test]
    fn audio_unit_is_appended_and_unknown_slot_formats_round_trip() {
        let plugin = Plugin {
            class_id: *b"aumidls appl\0\0\0\0",
            name: "Keys".into(),
            vendor: "Maker".into(),
            version: "1".into(),
            is_instrument: true,
        };
        let bytes = |d| Value::Birth(Birth::Slot(Box::new(d))).to_bytes();
        let mut au = bytes(Device::AudioUnit(plugin.clone()));
        let vst = bytes(Device::Vst3(plugin));
        let tag = au.iter().zip(&vst).position(|(a, b)| a != b).unwrap();
        assert_eq!((vst[tag], au[tag]), (0, 3));
        assert_eq!(Value::from_bytes(&au).to_bytes(), au);
        au[tag] = 9;
        assert_eq!(Value::from_bytes(&au), Value::Raw(au.clone().into()));
        assert_eq!(Value::from_bytes(&au).to_bytes(), au);
    }

    #[test]
    fn an_unrecognized_parameter_address_round_trips_as_an_opaque_value() {
        let slot = SlotId(ObjectId::from_raw(7));
        let point = |of| {
            Value::Birth(Birth::Point {
                of,
                tick: 0,
                value: 0.75,
            })
            .to_bytes()
        };
        let mut bytes = point(Automated::Parameter(slot, 17));
        let knob = point(Automated::Knob(slot, 17));
        let tag = bytes.iter().zip(&knob).position(|(a, b)| a != b).unwrap();
        assert_eq!((knob[tag], bytes[tag]), (4, 5));
        assert_eq!(Value::from_bytes(&bytes).to_bytes(), bytes);
        bytes[tag] += 1;
        assert_eq!(Value::from_bytes(&bytes), Value::Raw(bytes.clone().into()));
        assert_eq!(Value::from_bytes(&bytes).to_bytes(), bytes);
    }

    #[test]
    fn old_readers_keep_the_new_birth_and_stretch_mode_three() {
        let birth = Value::Birth(Birth::PitchNote {
            source: SourceId::from_raw(7),
            from: 1,
            to: 2,
            heard: 6000,
        });
        let bytes = birth.to_bytes();
        assert_eq!(bytes, [11, 20, 0, 7, 1, 2, 224, 93]);
        // Simulate the last released tag (Zone, 19) being the end.
        let old = if bytes[0] == 11 && bytes[1] > 19 {
            Value::Raw(bytes.into())
        } else {
            Value::from_bytes(&bytes)
        };
        assert_eq!(Value::from_bytes(&old.to_bytes()), birth);
        let mode = Value::Integer(crate::FlexMode::Pitch.number()).to_bytes();
        assert_eq!(mode, [2, 6]);
        let old_mode = match Value::from_bytes(&mode) {
            Value::Integer(1) => Some(crate::FlexMode::Slicing),
            Value::Integer(2..) => Some(crate::FlexMode::Polyphonic),
            _ => None,
        };
        assert_eq!(old_mode, Some(crate::FlexMode::Polyphonic));
        assert_eq!(crate::FlexMode::from_number(4), old_mode);
        assert_eq!(
            crate::FlexMode::from_number(3),
            Some(crate::FlexMode::Pitch)
        );
    }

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
