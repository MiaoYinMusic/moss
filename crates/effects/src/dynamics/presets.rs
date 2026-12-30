//! Settings of Compressor, Limiter and Gate for a purpose. Each is measured with the music of
//! `tests/music.rs`, with peaks of -6 dBFS, and a Threshold suits a part that is as loud.

use crate::Preset;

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
            purpose: "Lead voice, steady and soft",
            knobs: &[(CHARACTER, OPTO), (RATIO, 3.), (KNEE, 10.), (MAKEUP, 3.9)],
        },
        Preset {
            name: "Vocal Peaks",
            purpose: "Catches the loudest words",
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
            purpose: "Podcast and narration",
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
            purpose: "Sharp S sounds in a voice",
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
            purpose: "All drums together, still punchy",
            knobs: &[
                (CHARACTER, VCA),
                (THRESHOLD, -23.),
                (RATIO, 2.),
                (KNEE, 12.),
                (ATTACK, 30.),
                (RELEASE, 100.),
                (AUTO_RELEASE, 1.),
                (DETECTOR_LOW_CUT, 60.),
                (MAKEUP, 3.),
            ],
        },
        Preset {
            name: "Kick Punch",
            purpose: "More hit, less boom",
            knobs: &[
                (CHARACTER, VCA),
                (THRESHOLD, -19.),
                (KNEE, 2.),
                (ATTACK, 25.),
                (RELEASE, 80.),
                (MAKEUP, 3.9),
            ],
        },
        Preset {
            name: "Snare Snap",
            purpose: "Lets the stick through and lifts the ring",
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
            purpose: "Crushed drums under the real ones",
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
            purpose: "Every note as loud as the last",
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
            purpose: "Firm hold on a picked or slapped bass",
            knobs: &[
                (CHARACTER, VCA),
                (THRESHOLD, -17.),
                (RATIO, 5.),
                (KNEE, 4.),
                (ATTACK, 15.),
                (RELEASE, 90.),
                (MAKEUP, 5.8),
            ],
        },
        Preset {
            name: "Acoustic Guitar",
            purpose: "Strumming and picking, gently",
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
            purpose: "Clean or driven rhythm",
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
            purpose: "Evens it out and keeps the touch",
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
            purpose: "Steps back for the kick or voice in Side Chain",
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
            purpose: "Holds a whole mix together",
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
            purpose: "The last decibel of a finished song",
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
            purpose: "Songs for streaming services",
            knobs: &[(LOOKAHEAD, MS_6)],
        },
        Preset {
            name: "Lossy Safe",
            purpose: "Room for the peaks that MP3 and AAC add",
            knobs: &[(CEILING, -2.), (LOOKAHEAD, MS_6)],
        },
        Preset {
            name: "Pop",
            purpose: "Loud and lively",
            knobs: &[(RELEASE, 60.), (LOOKAHEAD, MS_6)],
        },
        Preset {
            name: "Club Loud",
            purpose: "Fastest, so the loudest at the same Input Gain",
            knobs: &[(RELEASE, 10.)],
        },
        Preset {
            name: "Acoustic",
            purpose: "Nobody shall hear that it works",
            knobs: &[(RELEASE, 300.), (LOOKAHEAD, MS_6)],
        },
        Preset {
            name: "Electronic",
            purpose: "Deep bass and hard hits",
            knobs: &[(RELEASE, 20.), (LOOKAHEAD, MS_6)],
        },
        Preset {
            name: "Speech",
            purpose: "Podcast and narration",
            knobs: &[(CEILING, -1.5), (RELEASE, 200.)],
        },
        Preset {
            name: "Drum Bus",
            purpose: "Cuts the tips of the hits",
            knobs: &[(CEILING, -3.), (RELEASE, 20.)],
        },
        Preset {
            name: "Vocal Peaks",
            purpose: "Single words that jump out",
            knobs: &[(CEILING, -3.), (RELEASE, 60.)],
        },
        Preset {
            name: "Bass Steady",
            purpose: "Holds a bass without a buzz",
            knobs: &[(CEILING, -3.), (RELEASE, 250.), (AUTO, 0.)],
        },
        Preset {
            name: "Mix Bus",
            purpose: "While you mix, so that nothing clips",
            knobs: &[(CEILING, -1.5), (RELEASE, 150.)],
        },
        Preset {
            name: "Safety Net",
            purpose: "Only for accidents, just below full scale",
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
            purpose: "Kick drum without the rest of the kit",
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
            purpose: "Snare without the hi-hat",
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
            purpose: "Lets a tom ring and closes behind it",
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
            purpose: "Hi-hat without snare and kick",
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
            purpose: "Shortens the room around drums",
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
            purpose: "Headphones that leak into a voice",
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
            purpose: "Fans and traffic between sentences",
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
            purpose: "Hum and hiss of an amplifier",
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
            purpose: "Softens breaths and does not cut them",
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
            purpose: "Bass steps back for the kick in Side Chain",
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
            purpose: "Pads that pump with the kick in Side Chain",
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
            purpose: "Music under the speaker in Side Chain",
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
