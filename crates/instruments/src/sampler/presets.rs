//! The sounds that come with the Sampler. They only turn knobs, so any sample goes with them, and
//! songs keep what they have when a preset changes later.
//!
//! Each is about as loud as the plain sound of its Mode with the same sample and the same notes.
//! How much a filter or an envelope changes that depends on the sample, so Level lies in the middle
//! of two kinds of them, see `tests/sampler/presets.rs`. Drive changes it by less than 1 LU.

use super::KNOBS;

/// What differs from the default, by id.
type Set = &'static [(u16, f64)];

struct Preset {
    name: &'static str,
    /// What it is good for.
    good_for: &'static str,
    knobs: Set,
}

const MODE: u16 = 2040;
const CLASSIC: f64 = 0.;
const ONE_SHOT: f64 = 1.;
const SLICE: f64 = 2.;

const PLAY_MODE: u16 = 2041;
const MONO: f64 = 1.;
const LEGATO: f64 = 2.;

const FILTER: u16 = 2000;
const LOW_PASS: f64 = 0.;
const BAND_PASS: f64 = 1.;
const HIGH_PASS: f64 = 2.;

/// A slice is on any key, so that says nothing about its pitch.
const NO_KEY_TRACK: (u16, f64) = (2004, 0.);

/// Of an LFO.
const SQUARE: f64 = 4.;
const FREE: f64 = 0.;
const EIGHTH: f64 = 10.;

const PRESETS: [Preset; 17] = [
    Preset {
        name: "Classic",
        good_for: "Any sample, played like an instrument",
        knobs: &[(MODE, CLASSIC)],
    },
    Preset {
        name: "One Shot",
        good_for: "Drum hits and effects that play to their end",
        knobs: &[(MODE, ONE_SHOT)],
    },
    Preset {
        name: "Slice",
        good_for: "Loops cut into pieces",
        knobs: &[(MODE, SLICE), NO_KEY_TRACK],
    },
    Preset {
        name: "Velocity Piano",
        good_for: "Keys with soft and hard recordings",
        knobs: &[
            (2005, 90.),
            (7041, 24.),
            (2048, 16.),
            (FILTER, LOW_PASS),
            (2001, 9000.),
            (2002, 0.),
            (2003, 0.),
            (2009, 350.),
            (2014, 0.8),
        ],
    },
    Preset {
        name: "Sub Slide",
        good_for: "808 basses that slide from note to note",
        knobs: &[
            (MODE, ONE_SHOT),
            (2046, 1.),
            (PLAY_MODE, LEGATO),
            (2042, 90.),
            (2051, 6.),
            (2009, 120.),
            (2014, 1.3),
        ],
    },
    Preset {
        name: "Legato Bass",
        good_for: "Bass lines with one note at a time",
        knobs: &[
            (PLAY_MODE, LEGATO),
            (2042, 40.),
            (FILTER, LOW_PASS),
            (2050, 1.),
            (2001, 600.),
            (2003, 30.),
            (2051, 4.),
            (2014, 2.1),
        ],
    },
    Preset {
        name: "Vocal Chop",
        good_for: "Singing cut into pieces, held as long as the key",
        knobs: &[
            (MODE, SLICE),
            (2046, 1.),
            (PLAY_MODE, MONO),
            NO_KEY_TRACK,
            (2009, 60.),
            (7023, 15.),
            (2014, 4.2),
        ],
    },
    Preset {
        name: "Tight Break",
        good_for: "Drum loops with short, clean hits",
        knobs: &[
            (MODE, SLICE),
            (2046, 1.),
            (PLAY_MODE, MONO),
            NO_KEY_TRACK,
            (2009, 25.),
            (2005, 80.),
        ],
    },
    Preset {
        name: "Crate Break",
        good_for: "Drum loops like from an old sampler",
        knobs: &[
            (MODE, SLICE),
            (PLAY_MODE, MONO),
            NO_KEY_TRACK,
            (2052, 26000.),
            (2053, 12.),
            (2051, 5.),
            (2014, 0.2),
        ],
    },
    Preset {
        name: "Living Hits",
        good_for: "One drum hit that repeats without sounding like a machine",
        knobs: &[
            (MODE, ONE_SHOT),
            (7020, 0.3),
            (7021, 5.),
            (7022, 1.5),
            (FILTER, LOW_PASS),
            (2001, 15000.),
            (2002, 0.),
            (2003, 0.),
            (2014, 1.2),
        ],
    },
    Preset {
        name: "Worn Keys",
        good_for: "Lo-fi keys and melodies",
        knobs: &[
            (2052, 18000.),
            (2053, 11.),
            (2061, 0.7),
            (7000, 0.12),
            (FILTER, LOW_PASS),
            (2001, 6000.),
            (2002, 0.),
            (2003, 0.),
        ],
    },
    Preset {
        name: "Slow Pad",
        good_for: "Turning any held sound into a wide pad",
        knobs: &[
            (2006, 700.),
            (2009, 2200.),
            (FILTER, LOW_PASS),
            (2001, 4000.),
            (2002, 0.),
            (2003, 0.),
            (2061, 0.15),
            (2064, FREE),
            (7001, 10.),
            (2071, 0.11),
            (2074, FREE),
            (7013, 12.),
            (7023, 85.),
            (2014, 1.9),
        ],
    },
    Preset {
        name: "Gated Pad",
        good_for: "Making a rhythm of eighths out of long chords",
        knobs: &[
            // Else a release is there also when the gate is shut.
            (2009, 30.),
            (2060, SQUARE),
            (2062, 1.),
            (2063, EIGHTH),
            (2064, FREE),
            (7002, 24.),
            (2014, 3.),
        ],
    },
    Preset {
        name: "Glass Pluck",
        good_for: "Short, bright melodies",
        knobs: &[
            (2007, 900.),
            (2008, 0.),
            (2005, 50.),
            (FILTER, HIGH_PASS),
            (2001, 200.),
            (2002, 0.),
            (2003, 0.),
            (2056, 12.),
            (7030, 12.),
            (2014, 3.7),
        ],
    },
    Preset {
        name: "Riser",
        good_for: "Building up to the next part",
        knobs: &[
            (2006, 3500.),
            (2055, 4000.),
            (2057, 100.),
            (7030, 24.),
            (7031, 48.),
            (FILTER, LOW_PASS),
            (2050, 1.),
            (2001, 400.),
            (2003, 0.),
            (2014, 2.4),
        ],
    },
    Preset {
        name: "Moving Start",
        good_for: "Textures that begin elsewhere with each note",
        knobs: &[
            (2047, 40.),
            (2061, 0.05),
            (2064, FREE),
            (7004, 40.),
            (2006, 30.),
            (2009, 600.),
            (2014, -0.7),
        ],
    },
    Preset {
        name: "Telephone",
        good_for: "Voices from a small speaker",
        knobs: &[
            (2052, 8000.),
            (2053, 9.),
            (FILTER, BAND_PASS),
            (2001, 1200.),
            (2002, 60.),
            (2003, 0.),
            (2004, 0.),
            (2051, 6.),
            (2014, 5.6),
        ],
    },
];

pub(crate) fn names() -> Vec<&'static str> {
    PRESETS.iter().map(|preset| preset.name).collect()
}

pub(crate) fn good_for(index: usize) -> Option<&'static str> {
    Some(PRESETS.get(index)?.good_for)
}

/// All knobs, so that nothing stays from the sound before.
pub(crate) fn knobs(index: usize) -> Option<Vec<(u16, f64)>> {
    let set = PRESETS.get(index)?.knobs;
    let value = |id| set.iter().find(|knob| knob.0 == id).map(|knob| knob.1);
    let knobs = KNOBS.iter();
    Some(
        knobs
            .map(|knob| (knob.id, value(knob.id).unwrap_or(knob.default)))
            .collect(),
    )
}
