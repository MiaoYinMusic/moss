//! Echoes for a purpose. Wet is set by measurement with the music of `tests/music.rs`.

use crate::Preset;
use crate::presets::{BASS, DRUMS, GUITAR, KEYS, VOCALS, WHOLE_MIX};

const SYNC: u16 = 0;
const NOTE: u16 = 1;
const TIME: u16 = 2;
const FEEDBACK: u16 = 3;
const PING_PONG: u16 = 4;
const LOW_CUT: u16 = 6;
const HIGH_CUT: u16 = 7;
const MODULATION: u16 = 8;
const WET: u16 = 11;
const CHARACTER: u16 = 12;
const DRIVE: u16 = 13;
const RATE: u16 = 14;
const DIFFUSION: u16 = 15;
const DUAL: u16 = 16;
const RIGHT_NOTE: u16 = 17;
const RIGHT_TIME: u16 = 18;
const WIDTH: u16 = 20;
const DUCKING: u16 = 23;

const TAPE: f64 = 1.;
const ANALOG: f64 = 2.;

/// Places in the list of notes.
const SIXTEENTH_DOTTED: f64 = 8.;
const EIGHTH_DOTTED: f64 = 11.;
const QUARTER: f64 = 13.;
const HALF: f64 = 16.;

pub const PRESETS: &[Preset] = &[
    Preset {
        name: "Vocal Slap",
        good_for: "One close echo that thickens a voice",
        category: VOCALS,
        knobs: &[
            (CHARACTER, TAPE),
            (SYNC, 0.),
            (TIME, 110.),
            (FEEDBACK, 8.),
            (LOW_CUT, 200.),
            (HIGH_CUT, 5000.),
            (MODULATION, 20.),
            (DRIVE, 3.),
            (WET, 22.),
        ],
    },
    Preset {
        name: "Vocal Quarter",
        good_for: "Lead voice. Comes up only in the gaps",
        category: VOCALS,
        knobs: &[
            (NOTE, QUARTER),
            (FEEDBACK, 30.),
            (LOW_CUT, 250.),
            (HIGH_CUT, 5000.),
            (DIFFUSION, 15.),
            (DUCKING, 10.),
            (WET, 40.),
        ],
    },
    // Input is open here. With 0 it would be silent until somebody draws the curve.
    Preset {
        name: "Vocal Throw",
        good_for: "Echoes for one word: automate Input",
        category: VOCALS,
        knobs: &[
            (CHARACTER, TAPE),
            (NOTE, QUARTER),
            (FEEDBACK, 45.),
            (LOW_CUT, 300.),
            (HIGH_CUT, 4500.),
            (DRIVE, 6.),
            (WET, 40.),
        ],
    },
    Preset {
        name: "Lead Dotted",
        good_for: "Guitar or synth melody",
        category: GUITAR,
        knobs: &[
            (NOTE, EIGHTH_DOTTED),
            (LOW_CUT, 150.),
            (HIGH_CUT, 7000.),
            (MODULATION, 10.),
            (WIDTH, 50.),
            (DUCKING, 6.),
            (WET, 28.),
        ],
    },
    Preset {
        name: "Guitar Dual",
        good_for: "Rhythm guitar, another time on each side",
        category: GUITAR,
        knobs: &[
            (NOTE, EIGHTH_DOTTED),
            (DUAL, 1.),
            (RIGHT_NOTE, QUARTER),
            (LOW_CUT, 150.),
            (HIGH_CUT, 6000.),
            (WET, 30.),
        ],
    },
    Preset {
        name: "Guitar Ambient",
        good_for: "Slow chords that float",
        category: GUITAR,
        knobs: &[
            (CHARACTER, TAPE),
            (NOTE, QUARTER),
            (DUAL, 1.),
            (FEEDBACK, 55.),
            (LOW_CUT, 120.),
            (HIGH_CUT, 4000.),
            (MODULATION, 30.),
            (DIFFUSION, 60.),
            (WET, 35.),
        ],
    },
    Preset {
        name: "Drum Ping",
        good_for: "Hats and percussion, from side to side",
        category: DRUMS,
        knobs: &[
            (NOTE, SIXTEENTH_DOTTED),
            (FEEDBACK, 60.),
            (PING_PONG, 1.),
            (LOW_CUT, 150.),
            (HIGH_CUT, 18000.),
            (WET, 38.),
        ],
    },
    Preset {
        name: "Snare Room",
        good_for: "A small room behind a snare",
        category: DRUMS,
        knobs: &[
            (SYNC, 0.),
            (TIME, 45.),
            (FEEDBACK, 25.),
            (LOW_CUT, 200.),
            (HIGH_CUT, 7000.),
            (DIFFUSION, 100.),
            (WET, 30.),
        ],
    },
    Preset {
        name: "Bass Safe",
        good_for: "Movement in a bass without mud",
        category: BASS,
        knobs: &[
            (FEEDBACK, 20.),
            (LOW_CUT, 200.),
            (HIGH_CUT, 4000.),
            (MODULATION, 30.),
            (WIDTH, 30.),
            (DUCKING, 3.),
            (WET, 66.),
        ],
    },
    Preset {
        name: "Dub Echo",
        good_for: "Long and dirty. Play with Note and Feedback",
        category: WHOLE_MIX,
        knobs: &[
            (CHARACTER, TAPE),
            (NOTE, EIGHTH_DOTTED),
            (FEEDBACK, 85.),
            (LOW_CUT, 250.),
            (HIGH_CUT, 3000.),
            (MODULATION, 40.),
            (DRIVE, 12.),
            (WET, 30.),
        ],
    },
    Preset {
        name: "Synth Width",
        good_for: "Makes a mono synth wide, no echo",
        category: KEYS,
        knobs: &[
            (SYNC, 0.),
            (TIME, 17.),
            (DUAL, 1.),
            (RIGHT_TIME, 23.),
            (FEEDBACK, 0.),
            (LOW_CUT, 150.),
            (HIGH_CUT, 20000.),
            (MODULATION, 15.),
            (WET, 40.),
        ],
    },
    Preset {
        name: "Pad Cloud",
        good_for: "Pads whose echoes become a room",
        category: KEYS,
        knobs: &[
            (NOTE, HALF),
            (FEEDBACK, 70.),
            (LOW_CUT, 200.),
            (HIGH_CUT, 6000.),
            (MODULATION, 40.),
            (DIFFUSION, 100.),
            (WET, 35.),
        ],
    },
    Preset {
        name: "Old Pedal",
        good_for: "Guitar. Dark and a little unsteady",
        category: GUITAR,
        knobs: &[
            (CHARACTER, ANALOG),
            (SYNC, 0.),
            (TIME, 330.),
            (FEEDBACK, 45.),
            (LOW_CUT, 100.),
            (HIGH_CUT, 20000.),
            (MODULATION, 25.),
            (RATE, 0.8),
            (WET, 30.),
        ],
    },
];
