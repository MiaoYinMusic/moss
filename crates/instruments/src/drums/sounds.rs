//! What each sound is made of.
//!
//! A song keeps the number of a sound, so new ones come only at the end. All numbers here are
//! fixed with the first release that has them: a song keeps only what differs.

use super::{
    body::{Body, MODES, Skin, Sweep, Tone},
    filter::Pass::{Band as Middle, High, Low},
    lines::{Cymbal, Metal},
    noise::{Band, Course, Hiss},
    strike::Strike,
};

pub struct Sound {
    pub name: &'static str,
    pub body: Body,
    /// Of the body, when its peak is 1.
    pub body_gain: f64,
    pub hiss: Option<Hiss>,
    pub cymbal: Option<Cymbal>,
    pub strike: Strike,
    /// Into the curve that all parts go through together, in decibels.
    pub drive: f64,
    /// Takes that curve at twice the rate, for a hard thing with tones so high that they would fold.
    pub is_hard: bool,
    /// So that all sounds fit each other, in decibels.
    pub level: f64,
    /// How far Vary moves the pitch, in cents.
    pub drifts: f64,
    /// Rings longer when it is struck harder.
    pub breathes: bool,
    /// How many of its hits may ring together.
    pub voices: usize,
}

impl Sound {
    pub fn is_struck(&self) -> bool {
        self.strike.push[1] > 0. || self.strike.noise[2] > 0.
    }

    /// Whether both sides differ.
    pub fn is_wide(&self) -> bool {
        self.cymbal.is_some() || self.hiss.as_ref().is_some_and(|hiss| hiss.width > 0.)
    }
}

const NOTHING: Sound = Sound {
    name: "",
    body: Body::None,
    body_gain: 1.,
    hiss: None,
    cymbal: None,
    strike: Strike {
        push: [1., 0.],
        noise: [1000., 0., 0.],
    },
    drive: 0.,
    is_hard: false,
    level: 0.,
    drifts: 6.,
    breathes: false,
    voices: 1,
};

const fn sweep(semitones: f64, time: f64) -> Sweep {
    Sweep {
        semitones,
        waits: 0.,
        time,
    }
}
/// For what has no sweep of its own, but gets one from the knob.
const STILL: Sweep = sweep(0., 0.03);

/// A membrane.
const DRUM: [f64; MODES] = [1., 1.593, 2.135, 2.295, 2.653, 2.917, 3.16, 3.5];

/// The higher a mode, the softer and shorter it is.
const fn skin(hertz: f64, seconds: f64, sweep: Sweep, peak: f64) -> Body {
    let mut gains = [0.; MODES];
    let mut times = [0.; MODES];
    let mut mode = 0;
    while mode < MODES {
        gains[mode] = 1. / (1. + 1.1 * mode as f64);
        times[mode] = seconds / (1. + 0.55 * mode as f64);
        mode += 1;
    }
    Body::Skin(Skin {
        hertz,
        ratios: DRUM,
        gains,
        seconds: times,
        sweep,
        strikes: [0., 1.],
        peak,
    })
}

const fn snare(hertz: f64, long: f64, peak: f64) -> Body {
    let mut seconds = [0.16, 0.28, 0.2, 0.3, 0.22, 0.25, 0., 0.];
    let mut mode = 0;
    while mode < MODES {
        seconds[mode] *= long;
        mode += 1;
    }
    Body::Skin(Skin {
        hertz,
        ratios: [1., 1.5, 1.88, 2.21, 2.46, 3.25, 0., 0.],
        gains: [1., 0.35, 0.5, 0.35, 0.3, 0.25, 0., 0.],
        seconds,
        sweep: sweep(0.85, 0.02),
        strikes: [0., 1.],
        peak,
    })
}

const fn bar(
    hertz: f64,
    ratios: [f64; MODES],
    gains: [f64; MODES],
    seconds: [f64; MODES],
    peak: f64,
) -> Body {
    Body::Skin(Skin {
        hertz,
        ratios,
        gains,
        seconds,
        sweep: STILL,
        strikes: [0., 1.],
        peak,
    })
}

const fn tone(hertz: f64, seconds: f64, sweep: Sweep) -> Body {
    Body::Tone(Tone {
        hertz,
        waits: 0.,
        seconds,
        sweep,
        sinks: STILL,
    })
}

const NO_BAND: Band = Band {
    pass: Middle,
    hertz: 1000.,
    quality: 1.,
    gain: 0.,
    seconds: 0.01,
};

const fn band(
    pass: super::filter::Pass,
    hertz: f64,
    quality: f64,
    gain: f64,
    seconds: f64,
) -> Band {
    Band {
        pass,
        hertz,
        quality,
        gain,
        seconds,
    }
}

/// What rings in the shell of a drum.
const fn shell(low: Band) -> Option<Hiss> {
    Some(Hiss {
        bands: [low, NO_BAND],
        course: Course::Falls,
        width: 0.,
        follows: 0.,
        tunes: 1.,
    })
}

const fn wires(low: Band, high: Band, rises: f64, follows: f64) -> Option<Hiss> {
    Some(Hiss {
        bands: [low, high],
        course: Course::Rises(rises),
        width: 0.45,
        follows,
        tunes: 0.5,
    })
}

const fn strike(push: [f64; 2], noise: [f64; 3]) -> Strike {
    Strike { push, noise }
}

const HAT: [f64; 6] = [0.15, 0.6, 1., 0.6, 0.6, 0.6];
/// Of six squares, only what is high.
const THIN: [f64; 6] = [0., 0.6, 4.2, 6., 6., 6.];
const CRASH: [f64; 6] = [0.55, 0.8, 1., 1., 1., 1.];
const RIDE: [f64; 6] = [0.35, 0.7, 1., 0.8, 0.6, 0.5];
const RIDE_SECONDS: [f64; 6] = [2.4, 2.6, 2., 1.1, 1., 0.9];

const fn cymbal(
    metal: Metal,
    pitch: f64,
    gain: f64,
    gains: [f64; 6],
    seconds: [f64; 6],
    rises: f64,
) -> Option<Cymbal> {
    let mut all = gains;
    let mut band = 0;
    while band < 6 {
        all[band] = gains[band] * gain;
        band += 1;
    }
    Some(Cymbal {
        metal,
        pitch,
        gains: all,
        seconds,
        rises,
        shaken: 0.,
    })
}

/// The lower bands of a hat are gone first.
const fn hat(metal: Metal, pitch: f64, gains: [f64; 6], seconds: f64) -> Option<Cymbal> {
    let times = [
        0.6 * seconds,
        0.75 * seconds,
        seconds,
        1.05 * seconds,
        1.05 * seconds,
        1.05 * seconds,
    ];
    cymbal(metal, pitch, 1., gains, times, 0.)
}

const fn tom(name: &'static str, hertz: f64, seconds: f64, stick: f64, level: f64) -> Sound {
    Sound {
        name,
        body: skin(hertz, seconds, sweep(2., 0.05), 2.),
        hiss: shell(band(Middle, 2.5 * hertz, 1.2, 0.35, 0.25 * seconds)),
        strike: strike([1., 0.], [3000., 0.01, stick]),
        drive: 15.,
        level,
        ..NOTHING
    }
}

const fn synth_tom(name: &'static str, hertz: f64, noise: f64, level: f64) -> Sound {
    Sound {
        name,
        body: tone(hertz, 0.5, sweep(10., 0.04)),
        hiss: shell(band(Low, 2000., 0.7, noise, 0.3)),
        level,
        ..NOTHING
    }
}

pub static SOUNDS: [Sound; 32] = [
    Sound {
        name: "Studio Kick",
        body: skin(52., 0.55, sweep(9., 0.012), 2.),
        hiss: shell(band(Middle, 420., 1.2, 0.75, 0.09)),
        strike: strike([1., 0.], [3200., 0.018, 2.6]),
        drive: 15.,
        drifts: 3.,
        level: 4.4,
        ..NOTHING
    },
    Sound {
        name: "Deep Kick",
        body: Body::Tone(Tone {
            hertz: 49.5,
            waits: 0.,
            seconds: 1.4,
            sweep: sweep(20., 0.012),
            sinks: sweep(2.3, 0.06),
        }),
        strike: strike([1., 0.5], [2800., 0.014, 1.4]),
        // A small speaker has nothing under 200 Hz and lives on the overtones of this.
        drive: 12.,
        drifts: 3.,
        level: -2.8,
        ..NOTHING
    },
    Sound {
        name: "Punch Kick",
        body: Body::Tone(Tone {
            hertz: 52.,
            waits: 0.03,
            seconds: 0.42,
            sweep: sweep(28.5, 0.022),
            sinks: STILL,
        }),
        hiss: shell(band(Low, 3000., 0.7, 0.5, 0.03)),
        strike: strike([0.8, 0.5], [3500., 0.012, 2.4]),
        drive: 12.,
        drifts: 3.,
        level: -1.2,
        ..NOTHING
    },
    Sound {
        name: "Hard Kick",
        body: tone(50., 0.6, sweep(34., 0.014)),
        strike: strike([0.8, 0.3], [4000., 0.012, 2.]),
        drive: 12.,
        drifts: 3.,
        level: -0.5,
        ..NOTHING
    },
    Sound {
        name: "Box Kick",
        body: tone(68., 0.18, sweep(12., 0.01)),
        strike: strike([1., 0.4], [3000., 0.008, 1.]),
        drifts: 3.,
        level: 3.5,
        drive: 12.,
        ..NOTHING
    },
    Sound {
        name: "Studio Snare",
        body: snare(185., 1., 1.7),
        body_gain: 0.5,
        hiss: wires(
            band(High, 1500., 0.6, 0.3, 0.3),
            band(Middle, 5200., 0.8, 0.3, 0.3),
            0.0015,
            0.55,
        ),
        strike: strike([1., 0.], [4000., 0.006, 0.6]),
        drive: 15.,
        level: 5.4,
        ..NOTHING
    },
    Sound {
        name: "Tight Snare",
        body: snare(245., 0.7, 1.7),
        body_gain: 0.5,
        hiss: wires(
            band(High, 1800., 0.6, 0.3, 0.18),
            band(Middle, 5600., 0.8, 0.3, 0.18),
            0.0015,
            0.55,
        ),
        strike: strike([1., 0.], [4500., 0.006, 0.6]),
        drive: 15.,
        level: 6.5,
        ..NOTHING
    },
    Sound {
        name: "Wire Snare",
        body: bar(
            238.,
            [1., 2., 0., 0., 0., 0., 0., 0.],
            [1., 0.6, 0., 0., 0., 0., 0., 0.],
            [0.14, 0.1, 0., 0., 0., 0., 0., 0.],
            1.4,
        ),
        body_gain: 0.5,
        // Bands on both sides of what one hears best, so that Tone moves the middle of them.
        hiss: wires(
            band(Middle, 3800., 0.9, 0.5, 0.19),
            band(Middle, 7500., 0.7, 0.2, 0.13),
            0.,
            0.,
        ),
        strike: strike([1., 0.], [4500., 0.005, 0.5]),
        drive: 15.,
        level: 5.4,
        ..NOTHING
    },
    Sound {
        name: "Punch Snare",
        body: Body::Skin(Skin {
            hertz: 190.,
            ratios: [1., 1.737, 0., 0., 0., 0., 0., 0.],
            gains: [1., 0.7, 0., 0., 0., 0., 0., 0.],
            seconds: [0.2, 0.14, 0., 0., 0., 0., 0., 0.],
            sweep: sweep(8., 0.01),
            strikes: [0., 1.],
            peak: 1.5,
        }),
        body_gain: 0.55,
        hiss: wires(
            band(Middle, 1400., 0.7, 0.4, 0.16),
            band(Middle, 6000., 0.6, 0.45, 0.28),
            0.,
            0.,
        ),
        strike: strike([0.8, 0.4], [4500., 0.008, 0.6]),
        drive: 15.,
        level: 4.5,
        ..NOTHING
    },
    Sound {
        name: "Brush",
        body: snare(185., 1., 1.7),
        body_gain: 0.06,
        hiss: wires(
            band(Middle, 3000., 0.5, 0.45, 0.25),
            band(Middle, 6000., 0.8, 0.3, 0.22),
            0.007,
            0.,
        ),
        level: -1.4,
        ..NOTHING
    },
    Sound {
        name: "Rim",
        body: bar(
            480.,
            [1., 1.63, 2.43, 3.47, 4.29, 5.12, 0., 0.],
            [1., 0.8, 0.7, 0.55, 0.45, 0.4, 0., 0.],
            [0.06, 0.06, 0.055, 0.05, 0.045, 0.04, 0., 0.],
            2.5,
        ),
        strike: strike([1., 0.], [4000., 0.002, 1.]),
        drive: 12.,
        is_hard: true,
        level: 4.6,
        ..NOTHING
    },
    Sound {
        name: "Block",
        body: bar(
            880.,
            [1., 1.46, 2.602, 3.9, 0., 0., 0., 0.],
            [1., 0.35, 0.6, 0.25, 0., 0., 0., 0.],
            [0.07, 0.05, 0.05, 0.03, 0., 0., 0., 0.],
            1.7,
        ),
        strike: strike([0.3, 0.4], [3500., 0.004, 0.6]),
        drive: 9.,
        is_hard: true,
        level: 2.1,
        ..NOTHING
    },
    Sound {
        name: "Clap",
        hiss: Some(Hiss {
            bands: [
                band(Middle, 1000., 1.6, 1., 0.16),
                band(Middle, 1000., 1.6, 0.126, 0.45),
            ],
            course: Course::Hands(3, 0.0105),
            width: 0.5,
            follows: 0.,
            tunes: 1.,
        }),
        level: 8.5,
        drive: 9.,
        ..NOTHING
    },
    tom("Low Tom", 92., 0.55, 1.2, 2.6),
    tom("Mid Tom", 134., 0.48, 1.8, 2.6),
    tom("High Tom", 178., 0.4, 2.4, 3.1),
    synth_tom("Low Synth Tom", 92., 0.15, -5.1),
    synth_tom("Mid Synth Tom", 134., 0.19, -5.6),
    synth_tom("High Synth Tom", 178., 0.24, -5.7),
    Sound {
        name: "Conga",
        body: skin(250., 0.18, sweep(0.8, 0.02), 2.),
        strike: strike([1., 0.], [2600., 0.01, 2.]),
        drive: 12.,
        level: 4.3,
        ..NOTHING
    },
    Sound {
        name: "Cowbell",
        body: Body::Skin(Skin {
            hertz: 555.,
            ratios: [1., 1.483, 3., 4.449, 5., 7.414, 7., 10.381],
            gains: [1., 0.95, 0.33, 0.32, 0.2, 0.19, 0.14, 0.135],
            seconds: [0.3, 0.3, 0.27, 0.27, 0.24, 0.24, 0.2, 0.2],
            sweep: STILL,
            strikes: [1.2, 0.015],
            peak: 5.,
        }),
        drive: 9.,
        is_hard: true,
        level: 0.4,
        ..NOTHING
    },
    Sound {
        name: "Closed Hat",
        cymbal: hat(Metal::Plate, 1.12, HAT, 0.075),
        strike: strike([1., 0.], [8000., 0.002, 0.8]),
        drive: 12.,
        breathes: true,
        level: 1.4,
        ..NOTHING
    },
    Sound {
        name: "Pedal Hat",
        cymbal: hat(Metal::Plate, 1.12, HAT, 0.15),
        strike: strike([1., 0.], [8000., 0.002, 0.3]),
        drive: 12.,
        breathes: true,
        level: -2.6,
        ..NOTHING
    },
    Sound {
        name: "Open Hat",
        cymbal: hat(Metal::Plate, 1.12, HAT, 0.6),
        strike: strike([1., 0.], [8000., 0.002, 0.8]),
        level: -3.8,
        ..NOTHING
    },
    Sound {
        name: "Closed Thin Hat",
        cymbal: hat(Metal::Squares, 1., THIN, 0.075),
        drive: 12.,
        breathes: true,
        level: 3.,
        ..NOTHING
    },
    Sound {
        name: "Open Thin Hat",
        cymbal: hat(Metal::Squares, 1., THIN, 0.6),
        level: -2.3,
        ..NOTHING
    },
    Sound {
        name: "Crash",
        cymbal: cymbal(
            Metal::Plate,
            1.,
            1.,
            CRASH,
            [2.2, 2., 1.5, 0.95, 0.95, 0.95],
            0.022,
        ),
        strike: strike([1., 0.], [5000., 0.004, 0.8]),
        voices: 3,
        level: -2.7,
        ..NOTHING
    },
    Sound {
        name: "Ride",
        // The ping of the stick: pairs of modes that beat, or it would whistle.
        body: bar(
            2700.,
            [1., 1.0023, 1.21, 1.2131, 1.52, 1.5238, 1.93, 1.9345],
            [0.7, 0.6, 1., 0.8, 0.8, 0.7, 0.6, 0.5],
            [1.1, 1., 0.9, 0.85, 0.7, 0.65, 0.5, 0.45],
            5.,
        ),
        cymbal: cymbal(Metal::Plate, 0.84, 0.6, RIDE, RIDE_SECONDS, 0.01),
        strike: strike([1., 0.], [6000., 0.003, 1.5]),
        voices: 3,
        level: -8.3,
        ..NOTHING
    },
    Sound {
        name: "Ride Bell",
        body: bar(
            620.,
            [1., 1.0045, 1.61, 1.6165, 2.18, 2.9, 3.72, 5.2],
            [0.7, 0.3, 0.9, 0.4, 0.8, 0.7, 0.6, 0.5],
            [1.3, 1.2, 1.1, 1., 0.9, 0.8, 0.65, 0.5],
            4.,
        ),
        cymbal: cymbal(Metal::Plate, 0.84, 0.45, RIDE, RIDE_SECONDS, 0.01),
        strike: strike([1., 0.], [6000., 0.003, 1.]),
        drive: 9.,
        voices: 3,
        level: -6.,
        ..NOTHING
    },
    Sound {
        name: "Thin Cymbal",
        cymbal: cymbal(
            Metal::Squares,
            1.,
            1.,
            [0.05, 0.4, 1., 1., 1., 1.],
            [1.2, 1.2, 1.1, 0.9, 0.9, 0.9],
            0.,
        ),
        voices: 3,
        level: 11.3,
        ..NOTHING
    },
    Sound {
        name: "Tambourine",
        cymbal: Some(Cymbal {
            metal: Metal::Plate,
            pitch: 1.25,
            gains: [0.05, 0.3, 1., 1., 1., 0.8],
            seconds: [0.1, 0.15, 0.2, 0.2, 0.2, 0.2],
            rises: 0.,
            shaken: 0.015,
        }),
        drive: 9.,
        level: -1.7,
        ..NOTHING
    },
    Sound {
        name: "Shaker",
        hiss: Some(Hiss {
            bands: [
                band(Middle, 5200., 1.5, 1., 0.16),
                band(Middle, 8000., 1.5, 0.8, 0.16),
            ],
            course: Course::Grains(0.015, 0.023),
            width: 0.5,
            follows: 0.,
            tunes: 1.,
        }),
        level: -4.1,
        ..NOTHING
    },
];

pub const NAMES: [&str; SOUNDS.len()] = {
    let mut names = [""; _];
    let mut n = 0;
    while n < SOUNDS.len() {
        names[n] = SOUNDS[n].name;
        n += 1;
    }
    names
};

/// The one with this number. One that only a newer Moss has sounds like the first.
pub fn sound(number: usize) -> &'static Sound {
    SOUNDS.get(number).unwrap_or(&SOUNDS[0])
}
