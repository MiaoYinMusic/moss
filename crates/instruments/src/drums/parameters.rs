//! The knobs of the Drums, and where each of them stands in the table.

use super::sounds;
use moss_sound_kit::{Parameter, Unit::*, choice, list, percent, range};

pub const PADS: [(u8, &str); 16] = [
    (36, "Kick"),
    (38, "Snare"),
    (37, "Rim"),
    (39, "Clap"),
    (42, "Closed Hat"),
    (44, "Pedal Hat"),
    (46, "Open Hat"),
    (40, "Tight Snare"),
    (41, "Low Tom"),
    (45, "Mid Tom"),
    (50, "High Tom"),
    (56, "Cowbell"),
    (49, "Crash"),
    (51, "Ride"),
    (54, "Tambourine"),
    (82, "Shaker"),
];

/// The pad of a key. Some have two.
pub fn pad_of(key: u8) -> Option<usize> {
    let key = match key {
        35 => 36,
        43 => 41,
        47 => 45,
        48 => 50,
        57 => 49,
        53 | 59 => 51,
        70 => 82,
        _ => key,
    };
    PADS.iter().position(|p| p.0 == key)
}

/// The knobs of a pad.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Of {
    // Five that all versions have.
    Tune,
    Decay,
    Tone,
    Level,
    Pan,
    // The others, in the order of their ids.
    Sound,
    Strike,
    Body,
    Noise,
    NoiseDecay,
    Sweep,
    SweepTime,
    Attack,
    Hold,
    Drive,
    Filter,
    Room,
    Velocity,
    VelTone,
    Choke,
}

/// The knobs of the kit, in the order of their ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum All {
    Vary,
    RoomDecay,
    RoomLevel,
    RoomGate,
    Glue,
    Drive,
    LoFi,
    Level,
}

const PAD: usize = PADS.len();
// The table holds five old knobs for each pad, then those of the kit, then the new ones for
// each pad.
const OLD: usize = 5;
const KIT: usize = All::Level as usize + 1;
const NEW: usize = Of::Choke as usize + 1 - OLD;
/// The knobs that the Drums had up to 0.2.14.
pub const FIRST_ONES: usize = PAD * OLD;
pub const COUNT: usize = PAD * (OLD + NEW) + KIT;

const FIRST_ID: u16 = 2100;
const KIT_ID: u16 = 2180;
/// Each pad has room for 20. Up to 2999 the rest is kept for the Drums.
const NEW_ID: u16 = 2200;
const ROOM_OF_PAD: u16 = 20;

const GROUPS: &[&str] = &["Off", "1", "2", "3", "4", "5", "6", "7", "8"];
/// The list of sounds never gets more room.
const MOST_SOUNDS: u16 = 128;

const fn of_pad(pad: usize, k: usize) -> Parameter {
    const PAN: [f64; PAD] = [
        0., 0., -10., 8., -20., -20., -20., 0., 28., 0., -25., 25., -30., 25., 12., -15.,
    ];
    const SOUND: [f64; PAD] = [
        0., 5., 10., 12., 21., 22., 23., 6., 13., 14., 15., 20., 26., 27., 30., 31.,
    ];
    const ROOM: [f64; PAD] = [
        10., 25., 25., 30., 20., 20., 20., 20., 30., 30., 30., 20., 20., 15., 20., 20.,
    ];
    let id = if k < OLD {
        FIRST_ID + (OLD * pad + k) as u16
    } else {
        NEW_ID + ROOM_OF_PAD * pad as u16 + (k - OLD) as u16
    };
    // The hats end each other.
    let group = if pad >= 4 && pad <= 6 { 1. } else { 0. };
    let mut knob = match k {
        0 => range(id, "Tune", Semitones, -12., 0., 12., 0.),
        1 => range(id, "Decay", Percent, 10., 115., 220., 100.),
        2 => percent(id, "Tone", 50.),
        3 => range(id, "Level", Decibels, -60., -27., 6., 0.),
        4 => range(id, "Pan", Percent, -100., 0., 100., PAN[pad]),
        5 => list(id, "Sound", &sounds::NAMES, MOST_SOUNDS, SOUND[pad]),
        6 => range(id, "Strike", Decibels, -60., -24., 12., 0.),
        7 => range(id, "Body", Decibels, -60., -24., 12., 0.),
        8 => range(id, "Noise", Decibels, -60., -24., 12., 0.),
        9 => range(id, "Noise Decay", Percent, 25., 100., 400., 100.),
        10 => range(id, "Sweep", Semitones, -48., 0., 48., 0.),
        11 => range(id, "Sweep Time", Percent, 12.5, 100., 800., 100.),
        12 => range(id, "Attack", Milliseconds, 0., 3., 99., 0.),
        13 => range(id, "Hold", Milliseconds, 0., 30., 510., 0.),
        14 => range(id, "Drive", Decibels, 0., 12., 24., 0.),
        15 => range(id, "Filter", Percent, -100., 0., 100., 0.),
        16 => percent(id, "Room", ROOM[pad]),
        17 => range(id, "Velocity", Decibels, 0., 30., 60., 40.),
        18 => percent(id, "Vel Tone", 50.),
        _ => choice(id, "Choke", GROUPS, group),
    };
    knob.group = PADS[pad].1;
    knob
}

const fn of_kit(k: usize) -> Parameter {
    let id = KIT_ID + k as u16;
    match k {
        0 => percent(id, "Vary", 35.),
        1 => range(id, "Room Decay", Seconds, 0.1, 0.3, 1.1, 0.4),
        2 => range(id, "Room Level", Decibels, -60., -27., 6., 0.),
        3 => range(id, "Room Gate", Milliseconds, 0., 30., 510., 0.),
        4 => percent(id, "Glue", 15.),
        5 => range(id, "Drive", Decibels, 0., 12., 24., 6.),
        6 => percent(id, "Lo-Fi", 0.),
        _ => range(id, "Level", Decibels, -60., -27., 6., 0.),
    }
}

/// Songs hold the ids, which go up. All numbers here are fixed with the first release that has
/// them, because a song keeps only what differs from the default.
pub static KNOBS: [Parameter; COUNT] = {
    let mut all = [percent(0, "", 0.); COUNT];
    let mut n = 0;
    while n < COUNT {
        all[n] = if n < FIRST_ONES {
            of_pad(n / OLD, n % OLD)
        } else if n < FIRST_ONES + KIT {
            of_kit(n - FIRST_ONES)
        } else {
            let n = n - FIRST_ONES - KIT;
            of_pad(n / NEW, OLD + n % NEW)
        };
        n += 1;
    }
    all
};

/// The knob of a pad in [`KNOBS`].
pub const fn of(pad: usize, of: Of) -> usize {
    let k = of as usize;
    if k < OLD {
        pad * OLD + k
    } else {
        FIRST_ONES + KIT + pad * NEW + k - OLD
    }
}

/// Where a knob stands in [`KNOBS`]. Without a search, because the audio thread asks for each
/// point of a curve, and the window for all knobs after each edit.
pub fn place(id: u16) -> Option<usize> {
    const KIT_END: u16 = KIT_ID + KIT as u16;
    match id {
        FIRST_ID..KIT_END => Some(usize::from(id - FIRST_ID)),
        NEW_ID.. => {
            let id = usize::from(id - NEW_ID);
            let (pad, k) = (id / usize::from(ROOM_OF_PAD), id % usize::from(ROOM_OF_PAD));
            (pad < PAD && k < NEW).then_some(FIRST_ONES + KIT + pad * NEW + k)
        }
        _ => None,
    }
}

/// Where all knobs are, for the audio thread.
pub struct Knobs {
    values: [f64; COUNT],
    /// Counts up for each pad when one of its knobs moves.
    changes: [u32; PAD],
}

impl Knobs {
    pub fn new(values: [f64; COUNT]) -> Self {
        Self {
            values,
            changes: [0; PAD],
        }
    }

    pub fn set(&mut self, place: usize, value: f64) {
        self.values[place] = value;
        let pad = if place < FIRST_ONES {
            place / OLD
        } else if place < FIRST_ONES + KIT {
            return;
        } else {
            (place - FIRST_ONES - KIT) / NEW
        };
        self.changes[pad] = self.changes[pad].wrapping_add(1);
    }

    pub fn pad(&self, pad: usize, knob: Of) -> f64 {
        self.values[of(pad, knob)]
    }

    pub fn kit(&self, knob: All) -> f64 {
        self.values[FIRST_ONES + knob as usize]
    }

    pub fn changes(&self, pad: usize) -> u32 {
        self.changes[pad]
    }
}

const KITS: [(&str, f64, f64, f64); 6] = [
    ("Studio", 0., 100., 50.),
    ("Dry Pocket", -1., 58., 38.),
    ("Bright Club", 2., 90., 82.),
    ("Deep Room", -4., 154., 37.),
    ("Tin Roof", 5., 69., 93.),
    ("Soft Tape", -2., 113., 15.),
];

pub fn kit_names() -> Vec<&'static str> {
    KITS.iter().map(|kit| kit.0).collect()
}

/// Knobs with their values. The kits still know only the first ones.
pub fn kit(index: usize) -> Option<Vec<(u16, f64)>> {
    let (_, tune, decay, tone) = *KITS.get(index)?;
    let knobs = KNOBS[..FIRST_ONES].iter().enumerate();
    let value = |i: usize, default| match i % OLD {
        0 if i == 0 => tune * 0.6,
        0 => tune,
        1 => decay,
        2 => tone,
        _ => default,
    };
    Some(knobs.map(|(i, p)| (p.id, value(i, p.default))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_id_leads_to_its_knob_and_no_other_does() {
        assert!(KNOBS.is_sorted_by(|a, b| a.id < b.id));
        for id in 0..=u16::MAX {
            let wanted = KNOBS.iter().position(|knob| knob.id == id);
            assert_eq!(place(id), wanted, "{id}");
        }
    }

    #[test]
    fn the_player_finds_each_knob_by_its_name() {
        let mut knobs = Knobs::new(std::array::from_fn(|n| n as f64));
        let name = |place: f64| {
            let knob = &KNOBS[place as usize];
            (knob.id, knob.group, knob.name)
        };
        assert_eq!(name(knobs.pad(0, Of::Tune)), (2100, "Kick", "Tune"));
        assert_eq!(name(knobs.pad(15, Of::Pan)), (2179, "Shaker", "Pan"));
        assert_eq!(name(knobs.pad(0, Of::Sound)), (2200, "Kick", "Sound"));
        assert_eq!(name(knobs.pad(1, Of::VelTone)), (2233, "Snare", "Vel Tone"));
        assert_eq!(name(knobs.pad(15, Of::Choke)), (2514, "Shaker", "Choke"));
        assert_eq!(name(knobs.kit(All::Vary)), (2180, "", "Vary"));
        assert_eq!(name(knobs.kit(All::Level)), (2187, "", "Level"));
        for (place, pad) in [(0, 0), (79, 15), (88, 0), (COUNT - 1, 15)] {
            let before = knobs.changes(pad);
            knobs.set(place, 0.);
            assert_eq!(knobs.changes(pad), before + 1);
        }
    }

    /// Only then do the audio thread and a window go the same way with a knob.
    #[test]
    fn curved_ranges_have_a_ratio_of_a_power_of_two() {
        for knob in &KNOBS {
            let moss_sound_kit::Kind::Range { min, mid, max, .. } = knob.kind else {
                continue;
            };
            let octaves = ((max - mid) / (mid - min)).log2();
            assert!((octaves - octaves.round()).abs() < 1e-9, "{}", knob.name);
        }
    }
}
