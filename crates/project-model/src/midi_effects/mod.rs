//! MIDI inserts use song ticks everywhere, including when an instrument is
//! rendered from a source whose own clock starts at zero.
mod playback;
pub use playback::{MidiInput, MidiPlayer, MidiScore};

use crate::{Automated, Bars, Curve, Device, Project, Slot, Ticks, TrackId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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
    menu(3005, "Latch", &["Off", "On"], 0),
    knob(3006, "Seed", 0, 65535, 1),
];
const CHORD: &[MidiKnob] = &[
    menu(3010, "Mode", &["Transpose", "Per Key"], 0),
    knob(3011, "Voice 1", -24, 25, 0),
    knob(3012, "Voice 2", -24, 25, 4),
    knob(3013, "Voice 3", -24, 25, 7),
    knob(3014, "Voice 4", -24, 25, 25),
    knob(3015, "Voice 5", -24, 25, 25),
    knob(3016, "Voice 6", -24, 25, 25),
];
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
];
const VELOCITY: &[MidiKnob] = &[
    knob(3030, "Scale", 0, 200, 100),
    knob(3031, "Fixed", 0, 127, 0),
    knob(3032, "Minimum", 1, 127, 1),
    knob(3033, "Maximum", 1, 127, 127),
    knob(3034, "Key Track", -127, 127, 0),
];
const REPEAT: &[MidiKnob] = &[
    knob(3040, "Repeats", 1, 16, 3),
    menu(3041, "Interval", RATES, 4),
    knob(3042, "Velocity", -127, 127, -15),
    knob(3043, "Pitch", -24, 24, 0),
];
const RANDOM: &[MidiKnob] = &[
    knob(3050, "Pitch", 0, 24, 0),
    knob(3051, "Velocity", 0, 127, 12),
    knob(3052, "Delay Ticks", 0, 960, 0),
    knob(3053, "Seed", 0, 65535, 1),
];

const ARPEGGIOS: [(&str, [i32; 7]); 8] = [
    ("Ascending", [0, 7, 1, 80, 50, 0, 1]),
    ("Falling Eighths", [1, 4, 2, 70, 50, 0, 1]),
    ("Pendulum", [2, 7, 2, 90, 50, 0, 1]),
    ("Skipping Stones", [3, 5, 2, 44, 50, 0, 73]),
    ("In Order", [4, 4, 1, 100, 50, 0, 1]),
    ("Shuffle", [0, 7, 2, 66, 62, 0, 1]),
    ("Triplet Climb", [0, 8, 3, 76, 50, 0, 1]),
    ("Held Pulse", [2, 10, 2, 58, 50, 1, 1]),
];
const CHORDS: [(&str, [i32; 6]); 8] = [
    ("Major", [0, 4, 7, 25, 25, 25]),
    ("Minor", [0, 3, 7, 25, 25, 25]),
    ("Major Seventh", [0, 4, 7, 11, 25, 25]),
    ("Minor Seventh", [0, 3, 7, 10, 25, 25]),
    ("Dominant Seventh", [0, 4, 7, 10, 25, 25]),
    ("Suspended Fourth", [0, 5, 7, 25, 25, 25]),
    ("Open Fifth", [0, 7, 12, 25, 25, 25]),
    ("Minor Ninth", [0, 3, 7, 10, 14, 25]),
];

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
    pub fn presets(self) -> Vec<&'static str> {
        match self {
            Self::Arpeggiator => ARPEGGIOS.iter().map(|p| p.0).collect(),
            Self::Chord => CHORDS.iter().map(|p| p.0).collect(),
            _ => vec![],
        }
    }
    pub fn preset(self, index: usize) -> Option<Vec<(u16, Option<f64>)>> {
        let mut values = [0; 7];
        match self {
            Self::Arpeggiator => values = ARPEGGIOS.get(index)?.1,
            Self::Chord => values[1..].copy_from_slice(&CHORDS.get(index)?.1),
            _ => return None,
        }
        Some(
            self.knobs()
                .iter()
                .zip(values)
                .map(|(k, v)| (k.id, Some(v.into())))
                .collect(),
        )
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

#[derive(Clone, Debug, PartialEq)]
struct Stage {
    effect: MidiEffect,
    knobs: BTreeMap<u16, f64>,
    curves: BTreeMap<u16, Curve>,
}

impl Stage {
    fn value(&self, index: usize, tick: Ticks) -> i32 {
        let p = self.effect.knobs()[index];
        let v = if let Some(c) = self.curves.get(&p.id) {
            p.min as f64 + c.at(tick as f64) * (p.max - p.min) as f64
        } else {
            self.knobs.get(&p.id).copied().unwrap_or(p.default.into())
        };
        (v.round() as i32).clamp(p.min, p.max)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MidiChain {
    stages: Vec<Stage>,
    bars: Bars,
}

impl MidiChain {
    /// A held C major seventh for the panel. Keep the order of the strikes
    /// different from the pitch order so that As Played has a distinct shape.
    pub fn arpeggio_preview(knobs: &BTreeMap<u16, f64>) -> Vec<crate::PlayNote> {
        let chain = Self {
            stages: vec![Stage {
                effect: MidiEffect::Arpeggiator,
                knobs: knobs.clone(),
                curves: BTreeMap::new(),
            }],
            bars: Bars::default(),
        };
        let end = 24 * crate::TICKS_PER_QUARTER;
        let mut music = crate::Performance::default();
        music
            .notes
            .extend([60, 67, 64, 71].map(|key| crate::PlayNote {
                hold: Default::default(),
                start: 0,
                end,
                key,
                velocity: 100,
            }));
        chain.process(&mut music, [end]);
        music.notes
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
    pub fn midi_chain(&self, track: TrackId) -> Option<MidiChain> {
        self.midi_chain_with(track, |_| None)
    }
    pub fn midi_chain_with(
        &self,
        track: TrackId,
        held: impl Fn(Automated) -> Option<f64>,
    ) -> Option<MidiChain> {
        if !self.has_midi_fx(track) {
            return None;
        }
        let stages = self
            .midi_slots(track)
            .iter()
            .filter(|s| !s.bypassed)
            .filter_map(|slot| {
                let effect = slot.device.midi_effect()?;
                let mut knobs = slot.knobs.clone();
                let mut curves = BTreeMap::new();
                for k in effect.knobs() {
                    let of = Automated::Knob(slot.id, k.id);
                    if let Some(v) = held(of) {
                        knobs.insert(k.id, k.min as f64 + v * (k.max - k.min) as f64);
                    } else if let Some(c) = self.heard_curve(of) {
                        curves.insert(k.id, c.clone());
                    }
                }
                Some(Stage {
                    effect,
                    knobs,
                    curves,
                })
            })
            .collect();
        Some(MidiChain {
            stages,
            bars: self.bars().clone(),
        })
    }
}

/// First of six independent fields per input key. Absent voices are silent.
pub fn chord_start(key: u8) -> u16 {
    3100 + 6 * u16::from(key)
}

#[cfg(test)]
mod tests;
