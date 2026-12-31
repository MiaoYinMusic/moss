//! Settings of the EQ for a purpose. The rules for a preset stand at the table.

use super::EqType::{self, *};
use crate::Preset;
use crate::presets::{BASS, DRUMS, GUITAR, KEYS, VOCALS, WHOLE_MIX};

const fn kind(kind: EqType) -> f64 {
    kind as u8 as f64
}

/// Slopes as they are stored, see `EQ_SLOPES`.
const DB_6: f64 = 0.2;
const DB_12: f64 = 0.;
const DB_18: f64 = 0.4;
const DB_24: f64 = 1.;
const SIDE: f64 = 4.;
const MID: f64 = 3.;

/// An id is that of `EqBand`: the band, and in it 01 Frequency, 02 Gain, 03 Q, 05 Type,
/// 06 Slope, 07 Channels, 08 Range, 09 Threshold, 10 Attack and 11 Release. The first and the
/// last band have 02 Slope. They are off at first and only cut both channels, because that is
/// what Moss up to 0.2.13 plays there.
///
/// Output Gain is measured with the music of `tests/music.rs`, and so is each Threshold. It suits
/// a part with peaks of -6 dBFS: its loudest moment moves the band by most of its Range, and that
/// of a part with half the volume by a third at least.
pub const PRESETS: &[Preset] = &[
    Preset {
        name: "Vocal Clear",
        good_for: "Lead voice in a mix",
        category: VOCALS,
        knobs: &[
            (0, 0.4),
            (100, 1.),
            (101, 90.),
            (102, DB_18),
            (301, 300.),
            (302, -3.),
            (303, 1.2),
            (601, 4000.),
            (602, 2.),
            (603, 0.8),
            (701, 12000.),
            (702, 2.),
        ],
    },
    Preset {
        name: "Vocal Less Harsh",
        good_for: "Sharp voice and loud S sounds",
        category: VOCALS,
        knobs: &[
            (100, 1.),
            (101, 80.),
            (102, DB_12),
            (501, 3200.),
            (503, 2.),
            (508, -6.),
            (509, -33.),
            (601, 7000.),
            (603, 2.),
            (608, -8.),
            (609, -35.),
            (610, 2.),
            (611, 60.),
        ],
    },
    Preset {
        name: "Speech",
        good_for: "Podcast and narration",
        category: VOCALS,
        knobs: &[
            (0, 0.5),
            (100, 1.),
            (101, 80.),
            (102, DB_24),
            (301, 200.),
            (303, 1.),
            (308, -4.),
            (309, -24.),
            (601, 3000.),
            (602, 2.),
            (603, 0.7),
            (800, 1.),
            (801, 15000.),
            (802, DB_12),
        ],
    },
    Preset {
        name: "Kick Punch",
        good_for: "More body and click",
        category: DRUMS,
        knobs: &[
            (0, -1.),
            (100, 1.),
            (101, 30.),
            (102, DB_12),
            (301, 60.),
            (302, 3.),
            (303, 1.2),
            (401, 350.),
            (402, -5.),
            (403, 1.),
            (601, 4000.),
            (602, 3.),
            (603, 1.),
        ],
    },
    Preset {
        name: "Snare Body",
        good_for: "Thin snare",
        category: DRUMS,
        knobs: &[
            (0, -2.5),
            (100, 1.),
            (101, 100.),
            (102, DB_18),
            (301, 200.),
            (302, 3.),
            (303, 1.2),
            (401, 800.),
            (402, -2.),
            (403, 1.5),
            (601, 5000.),
            (602, 3.),
            (603, 0.8),
        ],
    },
    Preset {
        name: "Overheads",
        good_for: "Cymbals with less of the drums",
        category: DRUMS,
        knobs: &[
            (0, -0.5),
            (100, 1.),
            (101, 250.),
            (102, DB_12),
            (601, 3000.),
            (602, -2.),
            (603, 1.),
            (701, 10000.),
            (702, 2.),
        ],
    },
    Preset {
        name: "Drum Bus",
        good_for: "All drums together",
        category: DRUMS,
        knobs: &[
            (201, 80.),
            (202, 1.5),
            (401, 400.),
            (402, -2.),
            (403, 0.8),
            (701, 9000.),
            (702, 1.5),
        ],
    },
    Preset {
        name: "Bass Even",
        good_for: "Bass with notes that boom",
        category: BASS,
        // No low cut: it turns the overtones of a low note, and its peaks rise by up to 7 dB.
        knobs: &[
            (0, 1.),
            (301, 70.),
            (303, 1.4),
            (308, -4.),
            (309, -14.),
            (310, 20.),
            (311, 150.),
            (401, 900.),
            (402, 1.5),
            (403, 1.),
        ],
    },
    Preset {
        name: "Room for the Kick",
        good_for: "Bass. Choose the kick as Side Chain",
        category: BASS,
        knobs: &[
            (0, 1.),
            (301, 60.),
            (303, 1.2),
            (308, -8.),
            (309, -23.),
            (310, 5.),
            (311, 120.),
        ],
    },
    Preset {
        name: "Acoustic Guitar",
        good_for: "Boomy body, more strings",
        category: GUITAR,
        knobs: &[
            (0, 0.4),
            (100, 1.),
            (101, 80.),
            (102, DB_12),
            (301, 180.),
            (303, 1.2),
            (308, -4.),
            (309, -23.),
            (701, 8000.),
            (702, 2.),
        ],
    },
    Preset {
        name: "Electric Guitar",
        good_for: "Loud guitars beside a voice",
        category: GUITAR,
        knobs: &[
            (100, 1.),
            (101, 90.),
            (102, DB_18),
            (401, 400.),
            (402, -2.),
            (403, 1.),
            (601, 2500.),
            (602, 2.),
            (603, 1.),
            (800, 1.),
            (801, 9000.),
            (802, DB_12),
        ],
    },
    Preset {
        name: "Piano",
        good_for: "Clearer in a full mix",
        category: KEYS,
        knobs: &[
            (0, 1.),
            (100, 1.),
            (101, 35.),
            (102, DB_12),
            (301, 300.),
            (302, -2.),
            (303, 0.8),
            (601, 5000.),
            (602, 1.5),
            (603, 0.7),
        ],
    },
    Preset {
        name: "Room for the Voice",
        good_for: "Pads and guitars. Choose the voice as Side Chain",
        category: GUITAR,
        knobs: &[
            (501, 2500.),
            (503, 0.8),
            (507, MID),
            (508, -4.),
            (509, -29.),
        ],
    },
    Preset {
        name: "Mix Gentle",
        good_for: "A little brighter and wider",
        category: WHOLE_MIX,
        knobs: &[
            (100, 1.),
            (101, 25.),
            (102, DB_12),
            (405, kind(Tilt)),
            (401, 900.),
            (402, 0.7),
            (701, 8000.),
            (702, 1.),
            (707, SIDE),
        ],
    },
    Preset {
        name: "Mono Bass",
        good_for: "Low notes in the middle",
        category: WHOLE_MIX,
        knobs: &[
            (305, kind(LowCut)),
            (301, 120.),
            (303, std::f64::consts::FRAC_1_SQRT_2),
            // With 12 dB a sound on the left at 180 Hz comes back on the right at -6.4 dB, and
            // with 6 dB at -11.1. An octave below the corner the sides are 7 dB down, not 12.
            (306, DB_6),
            (307, SIDE),
        ],
    },
    Preset {
        name: "Telephone",
        good_for: "Small speaker as an effect",
        category: VOCALS,
        knobs: &[
            (0, 2.3),
            (100, 1.),
            (101, 350.),
            (102, DB_24),
            (501, 1800.),
            (502, 5.),
            (503, 1.),
            (800, 1.),
            (801, 3400.),
            (802, DB_24),
        ],
    },
    Preset {
        name: "Hum 50 Hz",
        good_for: "Hum where the mains have 50 Hz, as in Europe and China",
        category: GUITAR,
        knobs: &hum(50.),
    },
    Preset {
        name: "Hum 60 Hz",
        good_for: "Hum where the mains have 60 Hz, as in North America",
        category: GUITAR,
        knobs: &hum(60.),
    },
];

/// Narrow notches at the tone of the mains and its first overtones. A notch needs no gain, so
/// Moss up to 0.2.13 plays nothing on these bands. On the first and the last, it would cut.
const fn hum(mains: f64) -> [(u16, f64); 18] {
    let mut knobs = [(0, 0.); 18];
    let mut i = 0;
    while i < 6 {
        let band = (i as u16 + 2) * 100;
        knobs[3 * i] = (band + 5, kind(Notch));
        knobs[3 * i + 1] = (band + 1, mains * (i as f64 + 1.));
        knobs[3 * i + 2] = (band + 3, 30.);
        i += 1;
    }
    knobs
}
