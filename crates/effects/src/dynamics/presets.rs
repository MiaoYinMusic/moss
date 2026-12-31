//! Settings of Compressor, Limiter and Gate for a purpose. Each is measured with the music of
//! `tests/music.rs`, with peaks of -6 dBFS, and a Threshold suits a part that is as loud.

use crate::Preset;
use crate::presets::{BASS, DRUMS, GUITAR, KEYS, VOCALS, WHOLE_MIX};

/// These mean the same in more than one of them.
const DETECTOR_LOW_CUT: u16 = 12;
const FILTER: u16 = 21;
const FREQUENCY: u16 = 22;
const RANGE: u16 = 24;
const LOOKAHEAD: u16 = 26;

const LOW_CUT: f64 = 1.;
const HIGH_CUT: f64 = 2.;
const MS_1: f64 = 1.;
const MS_5: f64 = 2.;

/// Makeup Gain brings each back to the loudness of the sound without it. Two have none. Duck to
/// Side Chain is as loud as before while nothing plays there. De-Ess takes only the S sounds, and
/// would lift those that it does not reach.
pub const COMPRESSOR: &[Preset] = {
    const THRESHOLD: u16 = 0;
    const RATIO: u16 = 1;
    const KNEE: u16 = 2;
    const ATTACK: u16 = 3;
    const RELEASE: u16 = 4;
    const AUTO_RELEASE: u16 = 5;
    const MAKEUP: u16 = 6;
    const MIX: u16 = 8;
    const CHARACTER: u16 = 20;
    const HOLD: u16 = 25;
    const OPTO: f64 = 1.;
    const VCA: f64 = 2.;
    &[
        Preset {
            name: "Vocal Level",
            good_for: "Lead voice, steady and soft",
            category: VOCALS,
            knobs: &[(CHARACTER, OPTO), (RATIO, 3.), (KNEE, 10.), (MAKEUP, 3.9)],
        },
        Preset {
            name: "Vocal Peaks",
            good_for: "Catches the loudest words",
            category: VOCALS,
            knobs: &[
                (THRESHOLD, -13.),
                (KNEE, 4.),
                (ATTACK, 2.),
                (RELEASE, 45.),
                (AUTO_RELEASE, 1.),
                (MAKEUP, 3.),
            ],
        },
        Preset {
            name: "Speech",
            good_for: "Podcast and narration",
            category: VOCALS,
            knobs: &[
                (THRESHOLD, -20.),
                (RATIO, 3.),
                (KNEE, 12.),
                (ATTACK, 5.),
                (AUTO_RELEASE, 1.),
                (RANGE, 12.),
                (MAKEUP, 5.5),
            ],
        },
        Preset {
            name: "De-Ess",
            good_for: "Sharp S sounds in a voice",
            category: VOCALS,
            knobs: &[
                (THRESHOLD, -19.),
                (RATIO, 6.),
                (ATTACK, 0.5),
                (RELEASE, 60.),
                (FILTER, LOW_CUT),
                (FREQUENCY, 6500.),
                (RANGE, 6.),
                (LOOKAHEAD, MS_1),
            ],
        },
        Preset {
            name: "Drum Bus",
            good_for: "All drums together, still punchy",
            category: DRUMS,
            knobs: &[
                (CHARACTER, VCA),
                (THRESHOLD, -23.),
                (RATIO, 2.),
                (KNEE, 12.),
                (ATTACK, 30.),
                (RELEASE, 100.),
                (AUTO_RELEASE, 1.),
                (DETECTOR_LOW_CUT, 60.),
                (MAKEUP, 3.2),
            ],
        },
        Preset {
            name: "Kick Punch",
            good_for: "More hit, less boom",
            category: DRUMS,
            knobs: &[
                (CHARACTER, VCA),
                (THRESHOLD, -19.),
                (KNEE, 2.),
                (ATTACK, 25.),
                (RELEASE, 80.),
                (MAKEUP, 3.5),
            ],
        },
        Preset {
            name: "Snare Snap",
            good_for: "Lets the stick through and lifts the ring",
            category: DRUMS,
            knobs: &[
                (THRESHOLD, -21.),
                (RATIO, 6.),
                (KNEE, 2.),
                (ATTACK, 13.),
                (RELEASE, 55.),
                (AUTO_RELEASE, 1.),
                (MAKEUP, 4.5),
            ],
        },
        Preset {
            name: "Parallel Drums",
            good_for: "Crushed drums under the real ones",
            category: DRUMS,
            knobs: &[
                (THRESHOLD, -26.),
                (RATIO, 12.),
                (KNEE, 0.),
                (ATTACK, 0.3),
                (RELEASE, 45.),
                (AUTO_RELEASE, 1.),
                (MIX, 35.),
                (MAKEUP, 13.6),
            ],
        },
        Preset {
            name: "Bass Even",
            good_for: "Every note as loud as the last",
            category: BASS,
            knobs: &[
                (THRESHOLD, -15.),
                (KNEE, 8.),
                (ATTACK, 20.),
                (RELEASE, 120.),
                (MAKEUP, 4.2),
            ],
        },
        Preset {
            name: "Bass Grip",
            good_for: "Firm hold on a picked or slapped bass",
            category: BASS,
            knobs: &[
                (CHARACTER, VCA),
                (THRESHOLD, -17.),
                (RATIO, 5.),
                (KNEE, 4.),
                (ATTACK, 15.),
                (RELEASE, 90.),
                (MAKEUP, 5.4),
            ],
        },
        Preset {
            name: "Acoustic Guitar",
            good_for: "Strumming and picking, gently",
            category: GUITAR,
            knobs: &[
                (CHARACTER, OPTO),
                (THRESHOLD, -20.),
                (RATIO, 2.5),
                (KNEE, 10.),
                (ATTACK, 15.),
                (MAKEUP, 2.7),
            ],
        },
        Preset {
            name: "Electric Guitar",
            good_for: "Clean or driven rhythm",
            category: GUITAR,
            knobs: &[
                (THRESHOLD, -12.),
                (ATTACK, 12.),
                (RELEASE, 70.),
                (AUTO_RELEASE, 1.),
                (MAKEUP, 3.9),
            ],
        },
        Preset {
            name: "Piano",
            good_for: "Evens it out and keeps the touch",
            category: KEYS,
            knobs: &[
                (THRESHOLD, -14.),
                (RATIO, 2.),
                (KNEE, 18.),
                (ATTACK, 25.),
                (RELEASE, 250.),
                (AUTO_RELEASE, 1.),
                (MAKEUP, 2.3),
            ],
        },
        Preset {
            name: "Duck to Side Chain",
            good_for: "Steps back for the kick or voice in Side Chain",
            category: WHOLE_MIX,
            knobs: &[
                (THRESHOLD, -24.),
                (RATIO, 8.),
                (ATTACK, 1.),
                (RELEASE, 120.),
                (RANGE, 12.),
                (HOLD, 20.),
                (LOOKAHEAD, MS_5),
            ],
        },
        Preset {
            name: "Mix Glue",
            good_for: "Holds a whole mix together",
            category: WHOLE_MIX,
            knobs: &[
                (THRESHOLD, -15.),
                (RATIO, 2.),
                (KNEE, 10.),
                (ATTACK, 30.),
                (AUTO_RELEASE, 1.),
                (DETECTOR_LOW_CUT, 90.),
                (MAKEUP, 1.4),
            ],
        },
        Preset {
            name: "Master Gentle",
            good_for: "The last decibel of a finished song",
            category: WHOLE_MIX,
            knobs: &[
                (THRESHOLD, -14.),
                (RATIO, 1.3),
                (KNEE, 24.),
                (ATTACK, 40.),
                (RELEASE, 300.),
                (AUTO_RELEASE, 1.),
                (DETECTOR_LOW_CUT, 60.),
                (MAKEUP, 1.1),
            ],
        },
    ]
};

/// Input Gain stays at 0, because how far to push depends on the song and not on the purpose. So
/// none changes a sound that stays below its ceiling. Pushed by 12 dB, Release makes 1.3 LU
/// between the slowest and the fastest. The rest is up to Input Gain.
pub const LIMITER: &[Preset] = {
    const CEILING: u16 = 1;
    const RELEASE: u16 = 2;
    const AUTO: u16 = 3;
    const MS_6: f64 = 1.;
    &[
        Preset {
            name: "Streaming",
            good_for: "Songs for streaming services",
            category: WHOLE_MIX,
            knobs: &[(LOOKAHEAD, MS_6)],
        },
        Preset {
            name: "Lossy Safe",
            good_for: "Room for the peaks that MP3 and AAC add",
            category: WHOLE_MIX,
            knobs: &[(CEILING, -2.), (LOOKAHEAD, MS_6)],
        },
        Preset {
            name: "Pop",
            good_for: "Loud and lively",
            category: WHOLE_MIX,
            knobs: &[(RELEASE, 60.), (LOOKAHEAD, MS_6)],
        },
        Preset {
            name: "Club Loud",
            good_for: "Fastest, so the loudest at the same Input Gain",
            category: WHOLE_MIX,
            knobs: &[(RELEASE, 10.)],
        },
        Preset {
            name: "Acoustic",
            good_for: "Nobody shall hear that it works",
            category: WHOLE_MIX,
            knobs: &[(RELEASE, 300.), (LOOKAHEAD, MS_6)],
        },
        Preset {
            name: "Electronic",
            good_for: "Deep bass and hard hits",
            category: WHOLE_MIX,
            knobs: &[(RELEASE, 20.), (LOOKAHEAD, MS_6)],
        },
        Preset {
            name: "Speech",
            good_for: "Podcast and narration",
            category: VOCALS,
            knobs: &[(CEILING, -1.5), (RELEASE, 200.)],
        },
        Preset {
            name: "Drum Bus",
            good_for: "Cuts the tips of the hits",
            category: DRUMS,
            knobs: &[(CEILING, -3.), (RELEASE, 20.)],
        },
        Preset {
            name: "Vocal Peaks",
            good_for: "Single words that jump out",
            category: VOCALS,
            knobs: &[(CEILING, -3.), (RELEASE, 60.)],
        },
        Preset {
            name: "Bass Steady",
            good_for: "Holds a bass without a buzz",
            category: BASS,
            knobs: &[(CEILING, -3.), (RELEASE, 250.), (AUTO, 0.)],
        },
        Preset {
            name: "Mix Bus",
            good_for: "While you mix, so that nothing clips",
            category: WHOLE_MIX,
            knobs: &[(CEILING, -1.5), (RELEASE, 150.)],
        },
        Preset {
            name: "Safety Net",
            good_for: "Only for accidents, just below full scale",
            category: WHOLE_MIX,
            knobs: &[(CEILING, -0.3)],
        },
    ]
};

/// A Gate has its Range at another place than a Compressor.
pub const GATE: &[Preset] = {
    const THRESHOLD: u16 = 0;
    const ATTACK: u16 = 2;
    const HOLD: u16 = 3;
    const RELEASE: u16 = 4;
    const RANGE: u16 = 5;
    const MODE: u16 = 24;
    const DUCK: f64 = 1.;
    &[
        Preset {
            name: "Kick",
            good_for: "Kick drum without the rest of the kit",
            category: DRUMS,
            knobs: &[
                (THRESHOLD, -24.),
                (ATTACK, 0.5),
                (HOLD, 60.),
                (RELEASE, 80.),
                (RANGE, 20.),
                (FILTER, HIGH_CUT),
                (FREQUENCY, 200.),
                (LOOKAHEAD, MS_1),
            ],
        },
        Preset {
            name: "Snare",
            good_for: "Snare without the hi-hat",
            category: DRUMS,
            knobs: &[
                (THRESHOLD, -20.),
                (ATTACK, 0.5),
                (HOLD, 100.),
                (RELEASE, 90.),
                (RANGE, 18.),
                (FILTER, LOW_CUT),
                (FREQUENCY, 200.),
                (LOOKAHEAD, MS_1),
            ],
        },
        Preset {
            name: "Toms",
            good_for: "Lets a tom ring and closes behind it",
            category: DRUMS,
            knobs: &[
                (THRESHOLD, -30.),
                (HOLD, 120.),
                (RELEASE, 200.),
                (RANGE, 24.),
                (DETECTOR_LOW_CUT, 60.),
                (FILTER, HIGH_CUT),
                (FREQUENCY, 1000.),
                (LOOKAHEAD, MS_1),
            ],
        },
        Preset {
            name: "Hi-Hat",
            good_for: "Hi-hat without snare and kick",
            category: DRUMS,
            knobs: &[
                (THRESHOLD, -28.),
                (ATTACK, 0.2),
                (RELEASE, 60.),
                (RANGE, 15.),
                (FILTER, LOW_CUT),
                (FREQUENCY, 9000.),
                (LOOKAHEAD, MS_1),
            ],
        },
        Preset {
            name: "Tight Room",
            good_for: "Shortens the room around drums",
            category: DRUMS,
            knobs: &[
                (THRESHOLD, -28.),
                (ATTACK, 0.5),
                (HOLD, 30.),
                (RELEASE, 60.),
                (RANGE, 30.),
                (LOOKAHEAD, MS_1),
            ],
        },
        Preset {
            name: "Vocal Spill",
            good_for: "Headphones that leak into a voice",
            category: VOCALS,
            knobs: &[
                (THRESHOLD, -42.),
                (ATTACK, 2.),
                (HOLD, 150.),
                (RELEASE, 200.),
                (RANGE, 12.),
            ],
        },
        Preset {
            name: "Speech",
            good_for: "Fans and traffic between sentences",
            category: VOCALS,
            knobs: &[
                (THRESHOLD, -42.),
                (ATTACK, 3.),
                (HOLD, 250.),
                (RELEASE, 300.),
                (RANGE, 12.),
                (DETECTOR_LOW_CUT, 100.),
            ],
        },
        Preset {
            name: "Amp Hum",
            good_for: "Hum and hiss of an amplifier",
            category: GUITAR,
            knobs: &[
                (THRESHOLD, -44.),
                (ATTACK, 2.),
                (HOLD, 200.),
                (RELEASE, 400.),
                (RANGE, 40.),
            ],
        },
        Preset {
            name: "Breaths",
            good_for: "Softens breaths and does not cut them",
            category: VOCALS,
            knobs: &[
                (THRESHOLD, -38.),
                (ATTACK, 5.),
                (HOLD, 120.),
                (RELEASE, 180.),
                (RANGE, 10.),
            ],
        },
        Preset {
            name: "Kick Ducks Bass",
            good_for: "Bass steps back for the kick in Side Chain",
            category: WHOLE_MIX,
            knobs: &[
                (MODE, DUCK),
                (THRESHOLD, -16.),
                (ATTACK, 5.),
                (HOLD, 25.),
                (RELEASE, 120.),
                (RANGE, 9.),
                (LOOKAHEAD, MS_5),
            ],
        },
        Preset {
            name: "Kick Ducks Pads",
            good_for: "Pads that pump with the kick in Side Chain",
            category: WHOLE_MIX,
            knobs: &[
                (MODE, DUCK),
                (THRESHOLD, -16.),
                (ATTACK, 5.),
                (HOLD, 40.),
                (RELEASE, 140.),
                (RANGE, 14.),
                (LOOKAHEAD, MS_5),
            ],
        },
        Preset {
            name: "Voice Ducks Music",
            good_for: "Music under the speaker in Side Chain",
            category: WHOLE_MIX,
            knobs: &[
                (MODE, DUCK),
                (THRESHOLD, -36.),
                (ATTACK, 60.),
                (HOLD, 400.),
                (RELEASE, 700.),
                (RANGE, 10.),
            ],
        },
    ]
};
