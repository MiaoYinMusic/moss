//! MIDI inserts use song ticks everywhere, including when an instrument is
//! rendered from a source whose own clock starts at zero.
mod arpeggiator;
mod lights;
mod mapping;
mod numbers;
mod playback;
mod presets;
pub use arpeggiator::MidiLines;
pub use lights::{MidiLight, MidiLightKind, MidiLights};
pub use mapping::{EchoEnd, EchoRow, echo_row, touch};
pub use playback::{MidiInput, MidiPlayer, MidiScore};
pub use presets::MidiPreset;

use crate::{
    Automated, Bars, Curve, Device, Keys, Performance, PlayNote, Project, Slot, SlotId, TempoMap,
    Ticks, TrackId,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, ops::RangeInclusive};

pub const MAX_MIDI_FX: usize = 8;

/// Stored in the document. Append only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MidiEffect {
    Arpeggiator,
    Chord,
    Transposer,
    Velocity,
    NoteRepeater,
    Randomizer,
}

#[derive(Clone, Copy, Debug)]
pub struct MidiKnob {
    pub id: u16,
    pub name: &'static str,
    pub min: i32,
    pub max: i32,
    pub default: i32,
    pub choices: &'static [&'static str],
}

const fn knob(id: u16, name: &'static str, min: i32, max: i32, default: i32) -> MidiKnob {
    MidiKnob {
        id,
        name,
        min,
        max,
        default,
        choices: &[],
    }
}
const fn menu(
    id: u16,
    name: &'static str,
    choices: &'static [&'static str],
    default: i32,
) -> MidiKnob {
    MidiKnob {
        choices,
        ..knob(id, name, 0, choices.len() as i32 - 1, default)
    }
}

// A menu or a range never changes again: an automation curve stores where it stands between the
// two ends. What is new gets a number of its own, behind the others, because the player finds
// the numbers by their place in the table.
const SWITCH: &[&str] = &["Off", "On"];
const RATES: &[&str] = &[
    "1/4 D", "1/4", "1/4 T", "1/8 D", "1/8", "1/8 T", "1/16 D", "1/16", "1/16 T", "1/32 D", "1/32",
    "1/32 T",
];
const STEPS: [Ticks; 12] = [
    23040, 15360, 10240, 11520, 7680, 5120, 5760, 3840, 2560, 2880, 1920, 1280,
];
const ARP: &[MidiKnob] = &[
    menu(
        3000,
        "Order",
        &["Up", "Down", "Up & Down", "Random", "As Played"],
        0,
    ),
    menu(3001, "Rate", RATES, 7),
    knob(3002, "Octaves", 1, 4, 1),
    knob(3003, "Length", 1, 100, 80),
    knob(3004, "Swing", 50, 75, 50),
    menu(3005, "Latch", SWITCH, 0),
    knob(3006, "Seed", 0, 65535, 1),
    menu(
        4000,
        "Variation",
        &[
            "Straight",
            "There and Back",
            "Outside In",
            "Leapfrog",
            "Low Pedal",
            "High Pedal",
            "Twice",
            "Shuffled",
            "Shuffled Once",
        ],
        0,
    ),
    menu(
        4001,
        "Restart",
        &["Bar", "2 Bars", "4 Bars", "8 Bars", "Song", "Chord"],
        0,
    ),
    knob(4002, "Catch", 0, 120, 48),
    knob(4003, "Legato", 0, 100, 0),
    knob(4004, "Chance", 0, 100, 100),
    knob(4005, "Steps", 1, MIDI_STEPS as i32, 16),
    // Zero is as long as Steps.
    knob(4006, "Velocity Steps", 0, MIDI_STEPS as i32, 0),
    knob(4008, "Pitch Steps", 0, MIDI_STEPS as i32, 0),
];
/// Places in [`ARP`].
mod arp {
    pub const ORDER: usize = 0;
    pub const RATE: usize = 1;
    pub const OCTAVES: usize = 2;
    pub const LENGTH: usize = 3;
    pub const SWING: usize = 4;
    pub const LATCH: usize = 5;
    pub const SEED: usize = 6;
    pub const VARIATION: usize = 7;
    pub const RESTART: usize = 8;
    pub const CATCH: usize = 9;
    pub const LEGATO: usize = 10;
    pub const CHANCE: usize = 11;
    pub const STEPS: usize = 12;
    pub const VELOCITY_STEPS: usize = 13;
    pub const PITCH_STEPS: usize = 14;

    /// Choices of Restart.
    pub const SONG: i32 = 4;
    pub const CHORD: i32 = 5;
}

/// The most steps of a pattern that somebody draws for the arpeggiator.
pub const MIDI_STEPS: usize = 32;

/// What each step of a drawn pattern has. Every step of every lane is a field of its own, so
/// two people can draw at once. A step that nobody has drawn is not stored, and is neutral.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StepLane {
    /// One of [`Self::KINDS`].
    Kind,
    /// Percent of the velocity of the key. Zero is silent.
    Velocity,
    /// Percent of Length.
    Length,
    /// Semitones.
    Pitch,
    /// How often it strikes.
    Hits,
    /// Percent.
    Chance,
}

/// Choices of [`StepLane::KINDS`].
mod step {
    pub const NOTE: i32 = 0;
    pub const REST: i32 = 1;
    pub const TIE: i32 = 2;
    pub const CHORD: i32 = 3;
    pub const LOW: i32 = 4;
    pub const HIGH: i32 = 5;
}

impl StepLane {
    pub const ALL: [Self; 6] = [
        Self::Kind,
        Self::Velocity,
        Self::Length,
        Self::Pitch,
        Self::Hits,
        Self::Chance,
    ];
    pub const KINDS: [&str; 6] = ["Note", "Rest", "Tie", "Chord", "Low", "High"];
    /// The same as one letter each, to write a rhythm as a word such as `x.xxC-LH`.
    pub const LETTERS: &str = "x.-CLH";

    pub fn name(self) -> &'static str {
        match self {
            Self::Kind => "Step",
            Self::Velocity => "Velocity",
            Self::Length => "Step Length",
            Self::Pitch => "Pitch",
            Self::Hits => "Hits",
            Self::Chance => "Step Chance",
        }
    }

    /// The kind of step with this letter.
    pub fn kind(letter: char) -> Option<i32> {
        Some(Self::LETTERS.find(letter)? as i32)
    }

    /// What a step can have.
    pub fn range(self) -> RangeInclusive<i32> {
        match self {
            Self::Kind => 0..=Self::KINDS.len() as i32 - 1,
            Self::Velocity => 0..=200,
            Self::Length => 1..=200,
            Self::Pitch => -24..=24,
            Self::Hits => 1..=8,
            Self::Chance => 0..=100,
        }
    }

    /// What a step has that nobody has drawn.
    pub fn neutral(self) -> i32 {
        match self {
            Self::Kind | Self::Pitch => 0,
            Self::Velocity | Self::Length | Self::Chance => 100,
            Self::Hits => 1,
        }
    }

    /// The field of the first step. The others follow it.
    const fn first(self) -> u16 {
        4032 + self as u16 * MIDI_STEPS as u16
    }

    /// The field of a step, counted from zero.
    pub fn id(self, step: usize) -> u16 {
        debug_assert!(step < MIDI_STEPS);
        self.first() + step as u16
    }

    /// The number of the arpeggiator that says how long all lanes are, and the one that says it
    /// for this lane alone, if there is one. At zero it says nothing.
    pub fn lengths(self) -> (u16, Option<u16>) {
        let own = match self {
            Self::Velocity => Some(4006),
            Self::Pitch => Some(4008),
            _ => None,
        };
        (4005, own)
    }

    /// The lane and the step that a field of the arpeggiator belongs to.
    pub fn of(id: u16) -> Option<(Self, usize)> {
        let place = usize::from(id.checked_sub(Self::Kind.first())?);
        let lane = Self::ALL.get(place / MIDI_STEPS)?;
        Some((*lane, place % MIDI_STEPS))
    }
}

/// Steps of an arpeggiator that somebody draws, in one lane.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawnSteps {
    pub slot: SlotId,
    pub lane: StepLane,
    /// What each step gets, counted from zero.
    pub values: BTreeMap<usize, i32>,
}

impl DrawnSteps {
    /// The fields of the slot and what they get. `None` for a step that is neutral again.
    pub(crate) fn fields(&self) -> impl Iterator<Item = (u16, Option<f64>)> + '_ {
        let values = self.values.iter().filter(|(step, _)| **step < MIDI_STEPS);
        values.map(|(step, value)| {
            let is_drawn = *value != self.lane.neutral();
            (self.lane.id(*step), is_drawn.then(|| f64::from(*value)))
        })
    }

    fn write_to(&self, knobs: &mut BTreeMap<u16, f64>) {
        for (id, value) in self.fields() {
            match value {
                Some(value) => knobs.insert(id, value),
                None => knobs.remove(&id),
            };
        }
    }
}

const CHORD: &[MidiKnob] = &[
    menu(3010, "Mode", &["Transpose", "Per Key"], 0),
    knob(3011, "Voice 1", -24, 25, 0),
    knob(3012, "Voice 2", -24, 25, 4),
    knob(3013, "Voice 3", -24, 25, 7),
    knob(3014, "Voice 4", -24, 25, 25),
    knob(3015, "Voice 5", -24, 25, 25),
    knob(3016, "Voice 6", -24, 25, 25),
    // From the first note to the last one, in ticks.
    knob(4256, "Strum", 0, 960, 0),
    menu(
        4257,
        "Strum Direction",
        &[
            "Low to High",
            "High to Low",
            "Alternate 1/8",
            "Alternate 1/16",
        ],
        0,
    ),
    knob(4258, "Velocity Tilt", -100, 100, 0),
    menu(
        4259,
        "Voicing",
        &["As Set", "Close", "Open", "Close and Bass", "Open and Bass"],
        0,
    ),
    knob(4260, "Lowest Note", 24, 96, 55),
    knob(4261, "Low Key", 0, 127, 0),
    knob(4262, "High Key", 0, 127, 127),
];
/// Places in [`CHORD`].
mod chord {
    pub const MODE: usize = 0;
    pub const VOICES: std::ops::RangeInclusive<usize> = 1..=6;
    pub const STRUM: usize = 7;
    pub const DIRECTION: usize = 8;
    pub const TILT: usize = 9;
    pub const VOICING: usize = 10;
    pub const LOWEST: usize = 11;
    pub const LOW_KEY: usize = 12;
}

const TRANSPOSE: &[MidiKnob] = &[
    knob(3020, "Transpose", -24, 24, 0),
    menu(
        3021,
        "Scale",
        &[
            "Chromatic",
            "Major",
            "Minor",
            "Major Pentatonic",
            "Minor Pentatonic",
            "Dorian",
            "Mixolydian",
        ],
        0,
    ),
    menu(
        3022,
        "Root",
        &[
            "C", "C♯", "D", "E♭", "E", "F", "F♯", "G", "A♭", "A", "B♭", "B",
        ],
        0,
    ),
    menu(
        4288,
        "Outside Notes",
        &["Nearest ↓", "Nearest ↑", "Leave Out"],
        0,
    ),
    // Anything but Off counts instead of Scale, whose menu can never get longer.
    menu(
        4289,
        "More Scales",
        &[
            "Off",
            "Song Key",
            "Own Notes",
            "Harmonic Minor",
            "Melodic Minor",
            "Phrygian",
            "Lydian",
            "Locrian",
            "Major Blues",
            "Minor Blues",
            "Phrygian Dominant",
            "Hungarian Minor",
            "Whole Tone",
            "Half-Whole",
            "Hirajoshi",
            "In-sen",
        ],
        0,
    ),
    knob(4290, "Scale Steps", -14, 14, 0),
    menu(4291, "Own C", SWITCH, 1),
    menu(4292, "Own C♯", SWITCH, 0),
    menu(4293, "Own D", SWITCH, 1),
    menu(4294, "Own E♭", SWITCH, 0),
    menu(4295, "Own E", SWITCH, 1),
    menu(4296, "Own F", SWITCH, 1),
    menu(4297, "Own F♯", SWITCH, 0),
    menu(4298, "Own G", SWITCH, 1),
    menu(4299, "Own A♭", SWITCH, 0),
    menu(4300, "Own A", SWITCH, 1),
    menu(4301, "Own B♭", SWITCH, 0),
    menu(4302, "Own B", SWITCH, 1),
];
/// Places in [`TRANSPOSE`], and the scales, a bit for each tone from the root on.
mod transpose {
    pub const BY: usize = 0;
    pub const SCALE: usize = 1;
    pub const ROOT: usize = 2;
    pub const OUTSIDE: usize = 3;
    pub const MORE: usize = 4;
    pub const STEPS: usize = 5;
    pub const OWN: usize = 6;

    pub const SONG_KEY: i32 = 1;
    pub const OWN_NOTES: i32 = 2;
    /// The first one is Chromatic.
    pub const SCALES: [u16; 7] = [0, 0xab5, 0x5ad, 0x295, 0x4a9, 0x6ad, 0x6b5];
    /// The first three have none of their own.
    pub const MORE_SCALES: [u16; 16] = [
        0, 0, 0, 0x9ad, 0xaad, 0x5ab, 0xad5, 0x56b, 0x29d, 0x4e9, 0x5b3, 0x9cd, 0x555, 0x6db,
        0x18d, 0x4a3,
    ];
}

const VELOCITY: &[MidiKnob] = &[
    knob(3030, "Scale", 0, 200, 100),
    knob(3031, "Fixed", 0, 127, 0),
    knob(3032, "Minimum", 1, 127, 1),
    knob(3033, "Maximum", 1, 127, 127),
    knob(3034, "Key Track", -127, 127, 0),
    knob(4320, "Curve", -100, 100, 0),
    knob(4321, "Dynamics", 0, 200, 100),
    knob(4322, "Center", 1, 127, 80),
    knob(4323, "Low Key", 0, 127, 0),
    knob(4324, "High Key", 0, 127, 127),
];
/// Places in [`VELOCITY`].
mod velocity {
    pub const SCALE: usize = 0;
    pub const FIXED: usize = 1;
    pub const LEAST: usize = 2;
    pub const MOST: usize = 3;
    pub const TRACK: usize = 4;
    pub const CURVE: usize = 5;
    pub const DYNAMICS: usize = 6;
    pub const CENTER: usize = 7;
    pub const LOW_KEY: usize = 8;
}

const REPEAT: &[MidiKnob] = &[
    knob(3040, "Repeats", 1, 16, 3),
    menu(3041, "Interval", RATES, 4),
    knob(3042, "Velocity Step", -127, 127, -15),
    knob(3043, "Pitch", -24, 24, 0),
    // What each echo keeps of the one before.
    knob(4352, "Velocity Ratio", 0, 100, 100),
    knob(4353, "Spacing", 50, 150, 100),
    knob(4354, "Chance", 0, 100, 100),
    knob(4355, "Seed", 0, 65535, 1),
    knob(4356, "Low Key", 0, 127, 0),
    knob(4357, "High Key", 0, 127, 127),
];
/// Places in [`REPEAT`].
mod repeat {
    use crate::Ticks;

    pub const REPEATS: usize = 0;
    pub const INTERVAL: usize = 1;
    pub const VELOCITY: usize = 2;
    pub const PITCH: usize = 3;
    pub const RATIO: usize = 4;
    pub const SPACING: usize = 5;
    pub const CHANCE: usize = 6;
    pub const SEED: usize = 7;
    pub const LOW_KEY: usize = 8;

    /// Half of a 1/32.
    pub const HALF: Ticks = 960;
}

const RANDOM: &[MidiKnob] = &[
    knob(3050, "Pitch", 0, 24, 0),
    knob(3051, "Random Velocity", 0, 127, 12),
    knob(3052, "Delay", 0, 960, 0),
    knob(3053, "Seed", 0, 65535, 1),
    knob(4384, "Chance", 0, 100, 100),
    knob(4385, "Human Timing", 0, 60, 0),
    knob(4386, "Human Velocity", 0, 30, 0),
    menu(
        4387,
        "Repeat Every",
        &["Never", "1 Bar", "2 Bars", "4 Bars", "8 Bars"],
        0,
    ),
    knob(4388, "Low Key", 0, 127, 0),
    knob(4389, "High Key", 0, 127, 127),
];
/// Places in [`RANDOM`].
mod random {
    use crate::Ticks;

    pub const PITCH: usize = 0;
    pub const VELOCITY: usize = 1;
    pub const DELAY: usize = 2;
    pub const SEED: usize = 3;
    pub const CHANCE: usize = 4;
    pub const TIMING: usize = 5;
    pub const TOUCH: usize = 6;
    pub const EVERY: usize = 7;
    pub const LOW_KEY: usize = 8;

    /// Half of a 1/16.
    pub const HALF: Ticks = 1920;
}

impl MidiEffect {
    pub const ALL: [Self; 6] = [
        Self::Arpeggiator,
        Self::Chord,
        Self::Transposer,
        Self::Velocity,
        Self::NoteRepeater,
        Self::Randomizer,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Arpeggiator => "Arpeggiator",
            Self::Chord => "Chord",
            Self::Transposer => "Transposer",
            Self::Velocity => "Velocity",
            Self::NoteRepeater => "Note Repeater",
            Self::Randomizer => "Randomizer",
        }
    }
    pub fn knobs(self) -> &'static [MidiKnob] {
        match self {
            Self::Arpeggiator => ARP,
            Self::Chord => CHORD,
            Self::Transposer => TRANSPOSE,
            Self::Velocity => VELOCITY,
            Self::NoteRepeater => REPEAT,
            Self::Randomizer => RANDOM,
        }
    }
    /// What a field of this effect can hold, also one that is no knob: the pitches of Chord for
    /// one key, and the drawn steps of the arpeggiator.
    pub fn range(self, id: u16) -> Option<RangeInclusive<i32>> {
        if let Some(knob) = self.knobs().iter().find(|knob| knob.id == id) {
            return Some(knob.min..=knob.max);
        }
        match self {
            Self::Arpeggiator => StepLane::of(id).map(|(lane, _)| lane.range()),
            Self::Chord => CHORD_KEYS.contains(&id).then_some(0..=127),
            _ => None,
        }
    }
    /// Where such a field stands as long as the song does not say it. The pitches of Chord for one
    /// key stand nowhere.
    pub fn usual(self, id: u16) -> Option<i32> {
        if let Some(knob) = self.knobs().iter().find(|knob| knob.id == id) {
            return Some(knob.default);
        }
        let (lane, _) = StepLane::of(id).filter(|_| self == Self::Arpeggiator)?;
        Some(lane.neutral())
    }
    /// The numbers of Scale and More Scales of the Transposer.
    pub(crate) const SCALES: (u16, u16) = (3021, 4289);
    /// The place of Low Key in [`Self::knobs`]. High Key stands behind it.
    fn keys(self) -> Option<usize> {
        match self {
            Self::Chord => Some(chord::LOW_KEY),
            Self::Velocity => Some(velocity::LOW_KEY),
            Self::NoteRepeater => Some(repeat::LOW_KEY),
            Self::Randomizer => Some(random::LOW_KEY),
            Self::Arpeggiator | Self::Transposer => None,
        }
    }
}

impl Device {
    pub fn midi_effect(&self) -> Option<MidiEffect> {
        if let Self::MidiFx(fx) = self {
            Some(*fx)
        } else {
            None
        }
    }
}

/// One active effect, as the audio thread reads it.
#[derive(Clone, Debug, PartialEq)]
struct Stage {
    effect: MidiEffect,
    /// The pitches of Chord for each key. Everything else is in `values`, `curves` or `pattern`.
    knobs: BTreeMap<u16, f64>,
    /// In the order of [`MidiEffect::knobs`], which only ever gets longer.
    values: Vec<i32>,
    /// What moves by itself, with its place in `values`.
    curves: Vec<(usize, Curve)>,
    /// How many of its kind stand before it in the rack. Those that are off count, too, or
    /// switching one off would change the luck of the next.
    ordinal: u8,
    /// Only the arpeggiator has one.
    pattern: Option<Box<arpeggiator::Pattern>>,
    /// Chance leaves nothing out. Only in a picture that also shows what is not heard.
    lets_all: bool,
}

impl Stage {
    fn new(
        effect: MidiEffect,
        mut knobs: BTreeMap<u16, f64>,
        curves: Vec<(usize, Curve)>,
        ordinal: u8,
    ) -> Self {
        let value = |p: &MidiKnob| {
            let v = knobs.get(&p.id).copied().unwrap_or(p.default.into());
            (v.round() as i32).clamp(p.min, p.max)
        };
        let values = effect.knobs().iter().map(value).collect();
        let pattern = (effect == MidiEffect::Arpeggiator)
            .then(|| arpeggiator::Pattern::new(&knobs))
            .flatten();
        knobs.retain(|id, _| effect == MidiEffect::Chord && CHORD_KEYS.contains(id));
        Self {
            values,
            pattern,
            effect,
            knobs,
            curves,
            ordinal,
            lets_all: false,
        }
    }

    /// The number at this place in the table of the effect. Does not allocate.
    fn value(&self, index: usize, tick: Ticks) -> i32 {
        for (of, curve) in &self.curves {
            if *of == index {
                let p = &self.effect.knobs()[index];
                let v = p.min as f64 + curve.at(tick as f64) * (p.max - p.min) as f64;
                return (v.round() as i32).clamp(p.min, p.max);
            }
        }
        self.values[index]
    }

    fn is_arp(&self) -> bool {
        self.effect == MidiEffect::Arpeggiator
    }

    /// Whether its scale is that of the song, now or as soon as a curve says so.
    fn can_hear_key(&self) -> bool {
        let more = transpose::MORE;
        let is_moved = || self.curves.iter().any(|(of, _)| *of == more);
        self.effect == MidiEffect::Transposer
            && (self.values[more] == transpose::SONG_KEY || is_moved())
    }

    fn can_hear_bars(&self) -> bool {
        let reaches = |index: usize, least: i32| {
            let Some((_, curve)) = self.curves.iter().find(|(of, _)| *of == index) else {
                return self.values[index] >= least;
            };
            // A curve replaces the standing value, and never goes beyond its points.
            let p = &self.effect.knobs()[index];
            curve.points().iter().any(|&(_, value, _)| {
                let v = p.min as f64 + value * (p.max - p.min) as f64;
                v.round() as i32 >= least
            })
        };
        match self.effect {
            MidiEffect::Arpeggiator => true,
            MidiEffect::Chord => reaches(chord::STRUM, 1) && reaches(chord::DIRECTION, 2),
            MidiEffect::Randomizer => reaches(random::EVERY, 1),
            _ => false,
        }
    }

    fn luck(&self, seed: usize, tick: Ticks) -> numbers::Luck {
        numbers::Luck {
            seed: self.value(seed, tick),
            ordinal: self.ordinal,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MidiChain {
    stages: Vec<Stage>,
    bars: Bars,
    /// Those of the song if a Transposer can follow them. All other chains have the same score
    /// whatever its key is.
    keys: Keys,
    /// That of the song if there is an arpeggiator, for the same reason.
    tempo: TempoMap,
}

impl MidiChain {
    /// One effect without a song: in 4/4, in C major and at 120 BPM.
    pub fn alone(effect: MidiEffect, knobs: &BTreeMap<u16, f64>) -> Self {
        Self {
            stages: vec![Stage::new(effect, knobs.clone(), Vec::new(), 0)],
            bars: Bars::default(),
            keys: Keys::default(),
            tempo: TempoMap::default(),
        }
    }

    /// The same chain, but Chance leaves nothing out. So it strikes a key whenever the chain
    /// itself does, and more often. A note can end earlier, with the next strike of its key.
    pub fn letting_all(mut self) -> Self {
        for stage in &mut self.stages {
            stage.lets_all = true;
        }
        self
    }

    /// What it makes of these notes until this time.
    pub fn plays(&self, notes: &[PlayNote], until: Ticks) -> Vec<PlayNote> {
        let mut music = Performance::default();
        music.notes.extend_from_slice(notes);
        self.clone().process(&mut music, [until]);
        music.notes
    }

    /// A held C major seventh for the panel: where sixteen steps begin and the last one ends,
    /// and their notes. Keep the order of the strikes different from the pitch order so that
    /// As Played has a distinct shape.
    pub fn arpeggio_preview(knobs: &BTreeMap<u16, f64>) -> ([Ticks; 17], Vec<PlayNote>) {
        let chain = Self::alone(MidiEffect::Arpeggiator, knobs);
        let mut lines = [0; 17];
        for i in 1..lines.len() {
            lines[i] = chain.line_after(0, lines[i - 1]);
        }
        let end = lines[16];
        let held = [60, 67, 64, 71].map(|key| PlayNote {
            hold: Default::default(),
            start: 0,
            end,
            key,
            velocity: 100,
        });
        (lines, chain.plays(&held, end))
    }
}

impl Project {
    /// Separate from the rack whose first slot is the instrument.
    pub fn midi_slots(&self, track: TrackId) -> &[Slot] {
        self.midi_strips.get(&track).map_or(&[], Vec::as_slice)
    }
    pub fn has_midi_fx(&self, track: TrackId) -> bool {
        self.midi_slots(track).iter().any(|s| !s.bypassed)
    }
    /// Whether a new key of the song can change the notes of a track: its scale can be that of
    /// the song, now or as soon as its curve says so.
    pub fn can_hear_key(&self, track: TrackId) -> bool {
        let slots = self.midi_slots(track).iter().filter(|slot| !slot.bypassed);
        slots
            .filter_map(|slot| self.midi_stage(slot, &|_| None, None))
            .any(|stage| stage.can_hear_key())
    }
    /// Whether a new time signature can change the notes of a track.
    pub fn can_hear_bars(&self, track: TrackId) -> bool {
        let slots = self.midi_slots(track).iter().filter(|slot| !slot.bypassed);
        slots
            .filter_map(|slot| self.midi_stage(slot, &|_| None, None))
            .any(|stage| stage.can_hear_bars())
    }
    pub fn midi_chain(&self, track: TrackId) -> Option<MidiChain> {
        self.midi_chain_with(track, |_| None, None)
    }
    /// What a slot has besides its knobs, with the steps that somebody draws.
    pub fn midi_fields(
        &self,
        slot: &Slot,
        drawn: Option<&DrawnSteps>,
    ) -> Option<BTreeMap<u16, f64>> {
        let effect = slot.device.midi_effect()?;
        let mut fields = slot.knobs.clone();
        if let Some(drawn) = drawn.filter(|drawn| drawn.slot == slot.id) {
            drawn.write_to(&mut fields);
        }
        fields.retain(|id, _| effect.range(*id).is_some());
        for knob in effect.knobs() {
            fields.remove(&knob.id);
        }
        Some(fields)
    }
    /// The chain with knobs that somebody holds, from 0 to 1, and with the steps that somebody
    /// draws. The song does not have them yet.
    pub fn midi_chain_with(
        &self,
        track: TrackId,
        held: impl Fn(Automated) -> Option<f64>,
        drawn: Option<&DrawnSteps>,
    ) -> Option<MidiChain> {
        if !self.has_midi_fx(track) {
            return None;
        }
        let stages: Vec<_> = { self.midi_slots(track).iter() }
            .filter(|slot| !slot.bypassed)
            .filter_map(|slot| self.midi_stage(slot, &held, drawn))
            .collect();
        Some(MidiChain {
            // Also if somebody only holds the menu.
            keys: if stages.iter().any(Stage::can_hear_key) {
                self.keys().clone()
            } else {
                Keys::default()
            },
            tempo: if stages.iter().any(Stage::is_arp) {
                self.tempo().clone()
            } else {
                TempoMap::default()
            },
            stages,
            bars: self.bars().clone(),
        })
    }

    fn midi_stage(
        &self,
        slot: &Slot,
        held: &impl Fn(Automated) -> Option<f64>,
        drawn: Option<&DrawnSteps>,
    ) -> Option<Stage> {
        let effect = slot.device.midi_effect()?;
        let before = self.midi_slots(slot.track).iter();
        let before = before.take_while(|other| other.id != slot.id);
        let same = before.filter(|other| other.device.midi_effect() == Some(effect));
        let mut knobs = slot.knobs.clone();
        let mut curves = Vec::new();
        for (index, k) in effect.knobs().iter().enumerate() {
            let of = Automated::Knob(slot.id, k.id);
            if let Some(v) = held(of) {
                knobs.insert(k.id, k.min as f64 + v * (k.max - k.min) as f64);
            } else if let Some(c) = self.heard_curve(of) {
                curves.push((index, c.clone()));
            }
        }
        if let Some(drawn) = drawn.filter(|drawn| drawn.slot == slot.id) {
            drawn.write_to(&mut knobs);
        }
        Some(Stage::new(effect, knobs, curves, same.count() as u8))
    }

    /// One effect in this song, for the pictures in its window: with the numbers that somebody
    /// holds or draws just now, and also if the effect is off. `None` for a slot without one.
    pub fn midi_chain_of(
        &self,
        slot: &Slot,
        held: impl Fn(Automated) -> Option<f64>,
        drawn: Option<&DrawnSteps>,
    ) -> Option<MidiChain> {
        Some(MidiChain {
            stages: vec![self.midi_stage(slot, &held, drawn)?],
            bars: self.bars().clone(),
            keys: self.keys().clone(),
            tempo: self.tempo().clone(),
        })
    }

    /// What one effect makes of these notes until this time. The player itself calculates it.
    pub fn midi_preview(
        &self,
        slot: &Slot,
        held: impl Fn(Automated) -> Option<f64>,
        drawn: Option<&DrawnSteps>,
        notes: &[PlayNote],
        until: Ticks,
    ) -> Option<Vec<PlayNote>> {
        Some(self.midi_chain_of(slot, held, drawn)?.plays(notes, until))
    }

    /// How many active effects stand before this one, as [`MidiLight`] counts them. `None` if
    /// it is off itself.
    pub fn midi_place(&self, slot: SlotId) -> Option<usize> {
        let slot = self.slot(slot).filter(|slot| !slot.bypassed)?;
        let active = self.midi_slots(slot.track).iter().filter(|s| !s.bypassed);
        active.into_iter().position(|other| other.id == slot.id)
    }
}

/// The pitches that Chord plays for each key: six fields for each of the 128.
pub const CHORD_KEYS: std::ops::Range<u16> = 3100..3100 + 6 * 128;

/// First of six independent fields per input key. Absent voices are silent.
pub fn chord_start(key: u8) -> u16 {
    CHORD_KEYS.start + 6 * u16::from(key)
}

#[cfg(test)]
mod tests;
