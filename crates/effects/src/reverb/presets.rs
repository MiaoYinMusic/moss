//! Spaces for a purpose. Wet is set by measurement with the music of `tests/music.rs`.

use super::knob;
use crate::Preset;
use crate::presets::{BASS, DRUMS, GUITAR, KEYS, VOCALS, WHOLE_MIX};

// The ids are the places in the table.
const TYPE: u16 = knob::TYPE as u16;
const SIZE: u16 = knob::SIZE as u16;
const DECAY: u16 = knob::DECAY as u16;
const PRE_DELAY: u16 = knob::PRE_DELAY as u16;
const DAMPING: u16 = knob::DAMPING as u16;
const LOW_CUT: u16 = knob::LOW_CUT as u16;
const HIGH_CUT: u16 = knob::HIGH_CUT as u16;
const MODULATION: u16 = knob::MODULATION as u16;
const DIFFUSION: u16 = knob::DIFFUSION as u16;
const WIDTH: u16 = knob::WIDTH as u16;
const WET: u16 = knob::WET as u16;
const DISTANCE: u16 = knob::DISTANCE as u16;
const LOW_DECAY: u16 = knob::LOW_DECAY as u16;
const DAMPING_HZ: u16 = knob::DAMPING_HZ as u16;
const SYNC: u16 = knob::SYNC as u16;
const NOTE: u16 = knob::NOTE as u16;
const DUCKING: u16 = knob::DUCKING as u16;
const DUCKING_RELEASE: u16 = knob::DUCKING_RELEASE as u16;
const SHIMMER: u16 = knob::SHIMMER as u16;

const ROOM: f64 = 0.;
const HALL: f64 = 1.;
const PLATE: f64 = 2.;
const CHAMBER: f64 = 3.;
const BLOOM: f64 = 4.;
const FOIL: f64 = 5.;

pub const PRESETS: &[Preset] = &[
    Preset {
        name: "Vocal Plate",
        good_for: "Lead voice in a dense mix",
        category: VOCALS,
        knobs: &[
            (TYPE, PLATE),
            (DECAY, 1.8),
            (PRE_DELAY, 40.),
            (DISTANCE, 70.),
            (DAMPING, 45.),
            (LOW_DECAY, 80.),
            (LOW_CUT, 200.),
            (HIGH_CUT, 8000.),
            (DUCKING, 6.),
            (WET, 18.),
        ],
    },
    Preset {
        name: "Vocal Hall",
        good_for: "Ballads. Steps back while somebody sings",
        category: VOCALS,
        knobs: &[
            (TYPE, HALL),
            (DECAY, 2.6),
            (PRE_DELAY, 60.),
            (DISTANCE, 70.),
            (DAMPING, 50.),
            (LOW_DECAY, 70.),
            (LOW_CUT, 250.),
            (HIGH_CUT, 7000.),
            (DUCKING, 9.),
            (DUCKING_RELEASE, 400.),
            (WET, 20.),
        ],
    },
    Preset {
        name: "Vocal Chamber",
        good_for: "Voice close to the listener",
        category: VOCALS,
        knobs: &[
            (TYPE, CHAMBER),
            (SIZE, 80.),
            (DECAY, 1.1),
            (PRE_DELAY, 30.),
            (DISTANCE, 45.),
            (LOW_DECAY, 80.),
            (LOW_CUT, 200.),
            (HIGH_CUT, 9000.),
            (WET, 18.),
        ],
    },
    Preset {
        name: "Choir",
        good_for: "Many voices in a concert hall",
        category: VOCALS,
        knobs: &[
            (TYPE, HALL),
            (SIZE, 120.),
            (DECAY, 3.2),
            (PRE_DELAY, 30.),
            (DISTANCE, 80.),
            (DAMPING, 50.),
            (HIGH_CUT, 8000.),
            (WET, 28.),
        ],
    },
    Preset {
        name: "Drum Room",
        good_for: "Whole kit in a live room",
        category: DRUMS,
        knobs: &[
            (TYPE, ROOM),
            (SIZE, 110.),
            (DECAY, 0.6),
            (PRE_DELAY, 0.),
            (DISTANCE, 35.),
            (DAMPING, 30.),
            (LOW_DECAY, 90.),
            (LOW_CUT, 80.),
            (HIGH_CUT, 12000.),
            (DIFFUSION, 100.),
            (WET, 22.),
        ],
    },
    Preset {
        name: "Drum Ambience",
        good_for: "Air around dry drums, no tail",
        category: DRUMS,
        knobs: &[
            (TYPE, ROOM),
            (SIZE, 60.),
            (DECAY, 0.3),
            (PRE_DELAY, 0.),
            (DISTANCE, 30.),
            (DAMPING, 30.),
            (LOW_CUT, 150.),
            (HIGH_CUT, 12000.),
            (DIFFUSION, 100.),
            (WET, 18.),
        ],
    },
    Preset {
        name: "Snare Plate",
        good_for: "Bright tail on the snare",
        category: DRUMS,
        knobs: &[
            (TYPE, PLATE),
            (DECAY, 1.3),
            (PRE_DELAY, 10.),
            (DAMPING, 20.),
            (LOW_DECAY, 70.),
            (LOW_CUT, 250.),
            (HIGH_CUT, 12000.),
            (DIFFUSION, 100.),
            (WET, 20.),
        ],
    },
    Preset {
        name: "Percussion",
        good_for: "Congas, shakers and claps",
        category: DRUMS,
        knobs: &[
            (TYPE, ROOM),
            (SIZE, 150.),
            (DECAY, 1.2),
            (PRE_DELAY, 15.),
            (DISTANCE, 45.),
            (LOW_DECAY, 60.),
            (LOW_CUT, 250.),
            (HIGH_CUT, 12000.),
            (DIFFUSION, 100.),
            (WET, 20.),
        ],
    },
    Preset {
        name: "Bass Room",
        good_for: "A little space, low notes stay dry",
        category: BASS,
        knobs: &[
            (TYPE, ROOM),
            (SIZE, 70.),
            (DECAY, 0.4),
            (PRE_DELAY, 0.),
            (DISTANCE, 30.),
            (DAMPING, 60.),
            (LOW_DECAY, 50.),
            (LOW_CUT, 200.),
            (HIGH_CUT, 5000.),
            (WIDTH, 60.),
            (WET, 40.),
        ],
    },
    Preset {
        name: "Piano Hall",
        good_for: "Piano alone. Long notes stay in tune",
        category: KEYS,
        knobs: &[
            (TYPE, HALL),
            (SIZE, 90.),
            (DECAY, 2.2),
            (PRE_DELAY, 20.),
            (DAMPING, 45.),
            (HIGH_CUT, 9000.),
            (MODULATION, 0.),
            (WET, 20.),
        ],
    },
    Preset {
        name: "Acoustic Guitar",
        good_for: "Strummed or picked, without boom",
        category: GUITAR,
        knobs: &[
            (TYPE, CHAMBER),
            (DECAY, 1.4),
            (PRE_DELAY, 25.),
            (DISTANCE, 55.),
            (LOW_DECAY, 90.),
            (LOW_CUT, 180.),
            (HIGH_CUT, 9000.),
            (WET, 18.),
        ],
    },
    Preset {
        name: "Guitar Solo",
        good_for: "Lead guitar. The tail follows a 1/16 later",
        category: GUITAR,
        knobs: &[
            (TYPE, FOIL),
            (SIZE, 110.),
            (SYNC, 1.),
            (NOTE, 7.),
            (DISTANCE, 75.),
            (LOW_DECAY, 70.),
            (LOW_CUT, 250.),
            (HIGH_CUT, 6000.),
            (DUCKING, 8.),
            (WET, 22.),
        ],
    },
    Preset {
        name: "Strings",
        good_for: "Orchestra heard from the seats",
        category: KEYS,
        knobs: &[
            (TYPE, HALL),
            (SIZE, 140.),
            (DECAY, 2.8),
            (PRE_DELAY, 25.),
            (DISTANCE, 85.),
            (DAMPING, 50.),
            (LOW_DECAY, 110.),
            (LOW_CUT, 100.),
            (HIGH_CUT, 8000.),
            (WET, 28.),
        ],
    },
    Preset {
        name: "Synth Pad",
        good_for: "Pads that grow into a cloud",
        category: KEYS,
        knobs: &[
            (TYPE, BLOOM),
            (DECAY, 6.),
            (PRE_DELAY, 0.),
            (DISTANCE, 80.),
            (LOW_DECAY, 90.),
            (LOW_CUT, 180.),
            (HIGH_CUT, 9000.),
            (WET, 32.),
        ],
    },
    Preset {
        name: "Shimmer Pad",
        good_for: "A tail that climbs in octaves",
        category: KEYS,
        knobs: &[
            (TYPE, BLOOM),
            (DECAY, 11.),
            (PRE_DELAY, 0.),
            (DISTANCE, 80.),
            (LOW_DECAY, 90.),
            (LOW_CUT, 180.),
            (HIGH_CUT, 9000.),
            (SHIMMER, 45.),
            (WET, 30.),
        ],
    },
    Preset {
        name: "Cathedral",
        good_for: "Slow notes in a huge building",
        category: KEYS,
        knobs: &[
            (TYPE, HALL),
            (SIZE, 175.),
            (DECAY, 8.),
            (PRE_DELAY, 40.),
            (DISTANCE, 90.),
            (DAMPING, 100.),
            (DAMPING_HZ, 4000.),
            (LOW_DECAY, 120.),
            (HIGH_CUT, 9000.),
            (WIDTH, 130.),
            (WET, 16.),
        ],
    },
    Preset {
        name: "Mix Room",
        good_for: "Whole mix or a bus: one room for all",
        category: WHOLE_MIX,
        knobs: &[
            (TYPE, CHAMBER),
            (SIZE, 70.),
            (DECAY, 0.5),
            (PRE_DELAY, 0.),
            (DAMPING, 45.),
            (LOW_DECAY, 60.),
            (LOW_CUT, 300.),
            (HIGH_CUT, 9000.),
            (WET, 20.),
        ],
    },
];
