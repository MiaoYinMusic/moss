//! The kits that come with the Drums.
//!
//! Each has the loudness of the others over the same beat, see `tests/drums/kits.rs`. Loading one
//! only turns knobs, so a kit may change after a release: songs keep what they have.

use super::parameters::{All, KNOBS, Of, PADS, of, of_all};
use super::sounds::NAMES;

type Knobs = &'static [(Of, f64)];
/// A pad, its sound, and its other knobs.
type Pad = (&'static str, &'static str, Knobs);

struct Kit {
    name: &'static str,
    /// What it is good for.
    purpose: &'static str,
    /// What differs from the default for all pads together,
    whole: &'static [(All, f64)],
    /// on each pad,
    each: Knobs,
    /// and on some of them.
    pads: &'static [Pad],
}

const KITS: [Kit; 14] = [
    Kit {
        name: "Studio",
        purpose: "Any song",
        whole: &[],
        each: &[],
        pads: &[],
    },
    Kit {
        name: "Dry Pocket",
        purpose: "Funk and soul",
        whole: &[
            (All::Vary, 45.),
            (All::RoomLevel, -60.),
            (All::Glue, 45.),
            (All::Drive, 12.),
            (All::Level, 3.1),
        ],
        each: &[(Of::Decay, 70.)],
        pads: &[
            ("High Tom", "High Tom", &[(Of::Tune, 3.), (Of::Decay, 55.)]),
            ("Mid Tom", "Mid Tom", &[(Of::Tune, 3.), (Of::Decay, 55.)]),
            ("Low Tom", "Low Tom", &[(Of::Tune, 3.), (Of::Decay, 55.)]),
            (
                "Kick",
                "Studio Kick",
                &[
                    (Of::Decay, 55.),
                    (Of::Strike, 4.),
                    (Of::Tune, 1.),
                    (Of::Tone, 58.),
                ],
            ),
            (
                "Snare",
                "Studio Snare",
                &[
                    (Of::Tune, 4.),
                    (Of::Decay, 55.),
                    (Of::Tone, 60.),
                    (Of::Body, 2.),
                ],
            ),
            (
                "Closed Hat",
                "Closed Hat",
                &[(Of::Decay, 60.), (Of::Tone, 62.), (Of::Tune, 1.)],
            ),
            ("Crash", "Crash", &[(Of::Level, -3.)]),
        ],
    },
    Kit {
        name: "Deep Room",
        purpose: "Rock",
        whole: &[
            (All::RoomDecay, 0.9),
            (All::Glue, 50.),
            (All::Drive, 9.),
            (All::Level, -0.7),
        ],
        each: &[(Of::Room, 40.)],
        pads: &[
            (
                "Kick",
                "Studio Kick",
                &[
                    (Of::Tune, -1.),
                    (Of::Decay, 120.),
                    (Of::Strike, 4.),
                    (Of::Room, 25.),
                ],
            ),
            (
                "Snare",
                "Studio Snare",
                &[
                    (Of::Tune, -2.),
                    (Of::Decay, 130.),
                    (Of::Body, 2.),
                    (Of::Room, 50.),
                ],
            ),
            (
                "Low Tom",
                "Low Tom",
                &[(Of::Tune, -3.), (Of::Decay, 150.), (Of::Room, 50.)],
            ),
            (
                "Mid Tom",
                "Mid Tom",
                &[(Of::Tune, -3.), (Of::Decay, 150.), (Of::Room, 50.)],
            ),
            (
                "High Tom",
                "High Tom",
                &[(Of::Tune, -3.), (Of::Decay, 150.), (Of::Room, 50.)],
            ),
            (
                "Crash",
                "Crash",
                &[(Of::Decay, 130.), (Of::Room, 30.), (Of::Level, -4.)],
            ),
        ],
    },
    Kit {
        name: "Brush Room",
        purpose: "Ballads and jazz",
        whole: &[
            (All::Drive, 11.),
            (All::Vary, 60.),
            (All::RoomDecay, 0.6),
            (All::Glue, 10.),
            (All::Level, 2.1),
        ],
        each: &[(Of::Tone, 38.), (Of::VelTone, 75.), (Of::Room, 35.)],
        pads: &[
            (
                "Kick",
                "Studio Kick",
                &[
                    (Of::Strike, -6.),
                    (Of::Noise, 0.),
                    (Of::Tone, 36.),
                    (Of::Level, -2.),
                ],
            ),
            ("Snare", "Brush", &[(Of::Level, 3.)]),
            (
                "Tight Snare",
                "Tight Snare",
                &[
                    (Of::Tune, -1.),
                    (Of::Decay, 60.),
                    (Of::Level, -5.),
                    (Of::Strike, -8.),
                    (Of::Noise, -5.),
                    (Of::Tone, 34.),
                ],
            ),
            ("Closed Hat", "Closed Hat", &[(Of::Level, -1.)]),
            (
                "Low Tom",
                "Low Tom",
                &[(Of::Level, -4.), (Of::Strike, -8.), (Of::Decay, 130.)],
            ),
            (
                "Mid Tom",
                "Mid Tom",
                &[(Of::Level, -4.), (Of::Strike, -8.), (Of::Decay, 130.)],
            ),
            (
                "High Tom",
                "High Tom",
                &[(Of::Level, -5.), (Of::Strike, -8.), (Of::Decay, 130.)],
            ),
            (
                "Crash",
                "Crash",
                &[(Of::Attack, 6.), (Of::Decay, 125.), (Of::Level, -5.)],
            ),
            ("Ride", "Ride", &[(Of::Decay, 125.), (Of::Level, -1.)]),
        ],
    },
    Kit {
        name: "Soft Tape",
        purpose: "Songwriters",
        whole: &[
            (All::Glue, 25.),
            (All::Drive, 9.),
            (All::LoFi, 10.),
            (All::Level, 0.8),
        ],
        each: &[(Of::Tone, 30.), (Of::Filter, -12.)],
        pads: &[
            (
                "Kick",
                "Studio Kick",
                &[(Of::Strike, -3.), (Of::Filter, -22.)],
            ),
            (
                "Snare",
                "Studio Snare",
                &[(Of::Tune, -2.), (Of::Decay, 85.), (Of::Filter, -20.)],
            ),
        ],
    },
    Kit {
        name: "Long Low",
        purpose: "Hip-hop",
        whole: &[
            (All::Vary, 10.),
            (All::RoomLevel, -60.),
            (All::Glue, 10.),
            (All::Drive, 10.),
            (All::Level, -0.1),
        ],
        each: &[],
        pads: &[
            (
                "Kick",
                "Deep Kick",
                &[
                    (Of::Decay, 120.),
                    (Of::Drive, 15.),
                    (Of::Strike, 4.),
                    (Of::Tone, 65.),
                ],
            ),
            ("Snare", "Wire Snare", &[]),
            ("Rim", "Block", &[(Of::Tune, 9.)]),
            ("Closed Hat", "Closed Thin Hat", &[]),
            ("Pedal Hat", "Closed Thin Hat", &[(Of::Decay, 200.)]),
            ("Open Hat", "Open Thin Hat", &[]),
            (
                "Tight Snare",
                "Wire Snare",
                &[(Of::Tune, 4.), (Of::Decay, 60.)],
            ),
            ("Low Tom", "Low Synth Tom", &[]),
            ("Mid Tom", "Mid Synth Tom", &[]),
            ("High Tom", "High Synth Tom", &[]),
            ("Crash", "Thin Cymbal", &[]),
            ("Ride", "Thin Cymbal", &[(Of::Tune, 3.), (Of::Decay, 60.)]),
        ],
    },
    Kit {
        name: "Sub Trap",
        purpose: "Trap",
        whole: &[
            (All::Vary, 10.),
            (All::RoomDecay, 0.25),
            (All::Glue, 25.),
            (All::Drive, 9.),
            (All::Level, -1.7),
        ],
        each: &[(Of::Room, 10.)],
        pads: &[
            (
                "Kick",
                "Deep Kick",
                &[
                    (Of::Decay, 180.),
                    (Of::Drive, 18.),
                    (Of::Strike, 4.),
                    (Of::Room, 0.),
                ],
            ),
            (
                "Snare",
                "Wire Snare",
                &[
                    (Of::Tune, 3.),
                    (Of::Noise, 3.),
                    (Of::Drive, 6.),
                    (Of::Level, 1.),
                ],
            ),
            ("Clap", "Clap", &[(Of::Tone, 65.), (Of::Room, 25.)]),
            (
                "Closed Hat",
                "Closed Thin Hat",
                &[(Of::Tune, 2.), (Of::Decay, 60.), (Of::Level, 5.)],
            ),
            (
                "Pedal Hat",
                "Closed Thin Hat",
                &[(Of::Tune, 5.), (Of::Decay, 45.), (Of::Level, 6.)],
            ),
            (
                "Open Hat",
                "Open Thin Hat",
                &[(Of::Tune, 2.), (Of::Decay, 55.), (Of::Level, 3.)],
            ),
            (
                "Tight Snare",
                "Clap",
                &[
                    (Of::Tune, 6.),
                    (Of::Decay, 45.),
                    (Of::Drive, 9.),
                    (Of::Level, 2.),
                ],
            ),
            (
                "Low Tom",
                "Low Synth Tom",
                &[(Of::Tune, -4.), (Of::Drive, 9.), (Of::Level, 4.)],
            ),
            (
                "Mid Tom",
                "Mid Synth Tom",
                &[(Of::Tune, -4.), (Of::Drive, 9.), (Of::Level, 4.)],
            ),
            (
                "High Tom",
                "High Synth Tom",
                &[(Of::Tune, -4.), (Of::Drive, 9.), (Of::Level, 4.)],
            ),
            ("Crash", "Thin Cymbal", &[(Of::Decay, 150.)]),
        ],
    },
    Kit {
        name: "Bright Club",
        purpose: "House",
        whole: &[
            (All::Vary, 12.),
            (All::RoomDecay, 0.3),
            (All::Glue, 45.),
            (All::Drive, 10.),
            (All::Level, 0.9),
        ],
        each: &[(Of::Tone, 60.)],
        pads: &[
            ("Kick", "Punch Kick", &[(Of::Room, 0.)]),
            ("Snare", "Punch Snare", &[]),
            ("Clap", "Clap", &[(Of::Tone, 65.), (Of::Room, 40.)]),
            ("Closed Hat", "Closed Hat", &[(Of::Tone, 65.)]),
            ("Open Hat", "Open Hat", &[(Of::Tone, 65.), (Of::Decay, 70.)]),
            (
                "Tight Snare",
                "Punch Snare",
                &[(Of::Tune, 4.), (Of::Decay, 60.)],
            ),
            ("Low Tom", "Low Synth Tom", &[]),
            ("Mid Tom", "Mid Synth Tom", &[]),
            ("High Tom", "High Synth Tom", &[]),
            ("Crash", "Crash", &[(Of::Level, -4.)]),
        ],
    },
    Kit {
        name: "Warehouse",
        purpose: "Techno",
        whole: &[
            (All::Vary, 12.),
            (All::RoomDecay, 0.8),
            (All::Glue, 45.),
            (All::Drive, 12.),
            (All::Level, 0.5),
        ],
        each: &[(Of::Tone, 42.), (Of::Room, 45.)],
        pads: &[
            ("Kick", "Hard Kick", &[(Of::Drive, 8.), (Of::Room, 45.)]),
            (
                "Snare",
                "Punch Snare",
                &[(Of::Tune, -3.), (Of::Drive, 6.), (Of::Room, 55.)],
            ),
            (
                "Clap",
                "Clap",
                &[(Of::Tune, -3.), (Of::Drive, 6.), (Of::Room, 55.)],
            ),
            (
                "Closed Hat",
                "Closed Hat",
                &[(Of::Decay, 75.), (Of::Room, 20.)],
            ),
            (
                "Pedal Hat",
                "Closed Thin Hat",
                &[(Of::Drive, 9.), (Of::Room, 30.)],
            ),
            ("Open Hat", "Open Hat", &[(Of::Decay, 80.), (Of::Room, 25.)]),
            (
                "Tight Snare",
                "Hard Kick",
                &[(Of::Tune, 12.), (Of::Decay, 30.)],
            ),
            (
                "Low Tom",
                "Low Synth Tom",
                &[(Of::Tune, -5.), (Of::Drive, 6.)],
            ),
            (
                "Mid Tom",
                "Mid Synth Tom",
                &[(Of::Tune, -5.), (Of::Drive, 6.)],
            ),
            (
                "High Tom",
                "High Synth Tom",
                &[(Of::Tune, -5.), (Of::Drive, 6.)],
            ),
            ("Crash", "Crash", &[(Of::Level, -5.), (Of::Room, 30.)]),
            ("Ride", "Ride", &[(Of::Room, 25.)]),
        ],
    },
    Kit {
        name: "Dusty Crate",
        purpose: "Boom bap",
        whole: &[
            (All::RoomDecay, 0.25),
            (All::Glue, 40.),
            (All::Drive, 9.),
            (All::LoFi, 27.),
            (All::Level, 0.7),
        ],
        each: &[(Of::Tone, 42.), (Of::Decay, 85.)],
        pads: &[
            (
                "Kick",
                "Studio Kick",
                &[(Of::Tone, 35.), (Of::Body, 2.), (Of::Drive, 6.)],
            ),
            (
                "Snare",
                "Studio Snare",
                &[(Of::Tune, -1.), (Of::Noise, 2.), (Of::Drive, 9.)],
            ),
            ("Closed Hat", "Closed Hat", &[(Of::Filter, -14.)]),
            (
                "Open Hat",
                "Open Hat",
                &[(Of::Filter, -14.), (Of::Decay, 70.)],
            ),
        ],
    },
    Kit {
        name: "Tin Roof",
        purpose: "Chiptune and small sounds",
        whole: &[
            (All::Vary, 20.),
            (All::RoomLevel, -60.),
            (All::Glue, 20.),
            (All::Drive, 12.),
            (All::LoFi, 35.),
            (All::Level, 3.7),
        ],
        each: &[(Of::Tune, 3.), (Of::Decay, 65.), (Of::Filter, 45.)],
        pads: &[
            (
                "Kick",
                "Box Kick",
                &[
                    (Of::Filter, 25.),
                    (Of::Decay, 100.),
                    (Of::Strike, 6.),
                    (Of::Drive, 9.),
                    (Of::Sweep, 10.),
                    (Of::SweepTime, 160.),
                ],
            ),
            ("Snare", "Wire Snare", &[]),
            ("Rim", "Block", &[]),
            ("Closed Hat", "Closed Thin Hat", &[]),
            ("Pedal Hat", "Closed Thin Hat", &[(Of::Tune, 7.)]),
            ("Open Hat", "Open Thin Hat", &[]),
            ("Tight Snare", "Block", &[(Of::Tune, -5.)]),
            ("Low Tom", "Low Synth Tom", &[(Of::Tune, 7.)]),
            ("Mid Tom", "Mid Synth Tom", &[(Of::Tune, 7.)]),
            ("High Tom", "High Synth Tom", &[(Of::Tune, 7.)]),
            ("Crash", "Thin Cymbal", &[]),
        ],
    },
    Kit {
        name: "Gated Hall",
        purpose: "80s pop",
        whole: &[
            (All::RoomDecay, 1.1),
            (All::RoomGate, 180.),
            (All::Glue, 30.),
            (All::Drive, 9.),
            (All::Level, -0.9),
        ],
        each: &[],
        pads: &[
            ("Kick", "Studio Kick", &[(Of::Strike, 4.), (Of::Room, 30.)]),
            ("Snare", "Punch Snare", &[(Of::Room, 70.), (Of::Level, -2.)]),
            ("Clap", "Clap", &[(Of::Room, 60.)]),
            (
                "Tight Snare",
                "Tight Snare",
                &[(Of::Room, 70.), (Of::Level, -3.)],
            ),
            ("Low Tom", "Low Synth Tom", &[(Of::Room, 70.)]),
            ("Mid Tom", "Mid Synth Tom", &[(Of::Room, 70.)]),
            (
                "High Tom",
                "High Synth Tom",
                &[(Of::Room, 70.), (Of::Level, -1.5)],
            ),
            ("Crash", "Crash", &[(Of::Level, -2.)]),
        ],
    },
    Kit {
        name: "Zap Electro",
        purpose: "Electro",
        whole: &[
            (All::Vary, 10.),
            (All::RoomDecay, 0.3),
            (All::Glue, 20.),
            (All::Drive, 9.),
            (All::Level, 0.5),
        ],
        each: &[],
        pads: &[
            (
                "Kick",
                "Box Kick",
                &[
                    (Of::Tune, -4.),
                    (Of::Sweep, 24.),
                    (Of::SweepTime, 200.),
                    (Of::Decay, 160.),
                ],
            ),
            ("Snare", "Wire Snare", &[(Of::Sweep, 12.), (Of::Drive, 6.)]),
            ("Rim", "Block", &[(Of::Tune, 5.)]),
            ("Closed Hat", "Closed Thin Hat", &[]),
            ("Pedal Hat", "Closed Thin Hat", &[(Of::Decay, 180.)]),
            ("Open Hat", "Open Thin Hat", &[(Of::Decay, 70.)]),
            (
                "Tight Snare",
                "Punch Snare",
                &[(Of::Tune, 5.), (Of::Sweep, 12.)],
            ),
            ("Low Tom", "Low Synth Tom", &[(Of::Sweep, 24.)]),
            ("Mid Tom", "Mid Synth Tom", &[(Of::Sweep, 24.)]),
            ("High Tom", "High Synth Tom", &[(Of::Sweep, 24.)]),
            ("Crash", "Thin Cymbal", &[]),
        ],
    },
    Kit {
        name: "Hand Drums",
        purpose: "Percussion beside another kit",
        whole: &[(All::Vary, 60.), (All::Drive, 11.), (All::Level, 3.4)],
        each: &[],
        pads: &[
            (
                "Kick",
                "Low Tom",
                &[(Of::Tune, -1.), (Of::Decay, 60.), (Of::Strike, 4.)],
            ),
            (
                "Snare",
                "Tight Snare",
                &[(Of::Decay, 55.), (Of::Noise, -10.), (Of::Strike, 5.)],
            ),
            ("Rim", "Block", &[]),
            (
                "Closed Hat",
                "Shaker",
                &[(Of::Tone, 60.), (Of::Choke, 0.), (Of::Level, -2.)],
            ),
            (
                "Pedal Hat",
                "Shaker",
                &[(Of::Tone, 35.), (Of::Decay, 60.), (Of::Choke, 0.)],
            ),
            (
                "Open Hat",
                "Tambourine",
                &[(Of::Choke, 0.), (Of::Level, -2.)],
            ),
            (
                "Tight Snare",
                "Conga",
                &[(Of::Tune, 6.), (Of::Decay, 40.), (Of::Strike, 6.)],
            ),
            (
                "Low Tom",
                "Conga",
                &[(Of::Tune, -5.), (Of::Decay, 150.), (Of::Level, -2.)],
            ),
            ("Mid Tom", "Conga", &[(Of::Decay, 120.), (Of::Level, -2.)]),
            ("High Tom", "Conga", &[(Of::Tune, 4.), (Of::Level, -1.5)]),
            (
                "Crash",
                "Thin Cymbal",
                &[(Of::Attack, 4.), (Of::Level, -4.)],
            ),
            ("Ride", "Ride Bell", &[]),
        ],
    },
];

pub fn names() -> Vec<&'static str> {
    KITS.iter().map(|kit| kit.name).collect()
}

/// What a kit is good for, in a few words.
pub fn kit_purpose(index: usize) -> Option<&'static str> {
    KITS.get(index).map(|kit| kit.purpose)
}

/// All knobs, also those that are where they usually are.
pub fn values(index: usize) -> Option<Vec<(u16, f64)>> {
    let kit = KITS.get(index)?;
    let mut values = KNOBS.each_ref().map(|knob| knob.default);
    for (knob, value) in kit.whole {
        values[of_all(*knob)] = *value;
    }
    for pad in 0..PADS.len() {
        for (knob, value) in kit.each {
            values[of(pad, *knob)] = *value;
        }
    }
    for (pad, sound, knobs) in kit.pads {
        let pad = PADS.iter().position(|it| it.1 == *pad);
        let sound = NAMES.iter().position(|it| it == sound);
        let (pad, sound) = pad.zip(sound).expect("a test loads all kits");
        values[of(pad, Of::Sound)] = sound as f64;
        for (knob, value) in *knobs {
            values[of(pad, *knob)] = *value;
        }
    }
    Some(KNOBS.iter().map(|knob| knob.id).zip(values).collect())
}
