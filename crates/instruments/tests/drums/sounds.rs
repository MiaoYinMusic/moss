//! The 32 sounds, each on the first pad and without the kit.

use crate::measure::*;
use crate::song::{RATE, Song, hit};
use moss_instruments::{Instrument, PADS, drums::NAMES};

// The knobs of the first pad.
const TUNE: u16 = 2100;
const TONE: u16 = 2102;
const LEVEL: u16 = 2103;
const PAN: u16 = 2104;
const SOUND: u16 = 2200;
const STRIKE: u16 = 2201;
const NOISE: u16 = 2203;
const SWEEP: u16 = 2205;
const SWEEP_TIME: u16 = 2206;
const HOLD: u16 = 2208;
const DRIVE: u16 = 2209;
const FILTER: u16 = 2210;
const VEL_TONE: u16 = 2213;

const VARY: u16 = 2180;

/// No Vary, no room, no Glue and no Kit Drive.
pub const NO_KIT: [(u16, f64); 4] = [(VARY, 0.), (2182, -60.), (2184, 0.), (2185, 0.)];

pub fn number(name: &str) -> usize {
    NAMES.iter().position(|it| *it == name).unwrap()
}

fn knobs(sound: usize, more: &[(u16, f64)]) -> Vec<(u16, f64)> {
    let mut knobs = NO_KIT.to_vec();
    knobs.push((SOUND, sound as f64));
    for (id, value) in more {
        knobs.retain(|knob| knob.0 != *id);
        knobs.push((*id, *value));
    }
    knobs
}

fn play(name: &str, more: &[(u16, f64)], velocity: u8, seconds: f64) -> Sides {
    hit(&knobs(number(name), more), 36, velocity, seconds)
}

fn is_metal(name: &str) -> bool {
    ["Hat", "Crash", "Cymbal", "Tambourine"]
        .iter()
        .any(|word| name.contains(word))
}

#[test]
fn tones_have_the_pitch_that_they_should_have() {
    let mut rows = Rows::default();
    let only_body = [(STRIKE, -60.), (NOISE, -60.)];
    for (name, wanted) in [
        ("Studio Kick", 52.),
        ("Deep Kick", 49.5),
        ("Punch Kick", 52.),
        ("Low Tom", 92.),
        ("Mid Tom", 134.),
        ("High Tom", 178.),
        ("Low Synth Tom", 92.),
        ("Mid Synth Tom", 134.),
        ("High Synth Tom", 178.),
    ] {
        for (tune, factor) in [(0., 1.), (-12., 0.5), (7., 1.498)] {
            let mut knobs = only_body.to_vec();
            knobs.push((TUNE, tune));
            let sound = play(name, &knobs, 127, 0.5);
            let hertz = pitch(&sound[0][12000..20000], RATE);
            let shown = moss_instruments::drums::pitch(number(name), tune).unwrap();
            rows.near(name, hertz / wanted / factor, 0.98..=1.02);
            rows.near(name, shown / wanted / factor, 0.99..=1.01);
        }
    }
}

#[test]
fn each_sound_dies_away_in_its_time() {
    let mut rows = Rows::default();
    for (name, range) in [
        ("Deep Kick", 0.89..=1.21),
        ("Studio Snare", 0.15..=0.25),
        ("Closed Hat", 0.04..=0.07),
        ("Open Hat", 0.35..=0.6),
        ("Crash", 1.0..=1.8),
    ] {
        let sound = play(name, &[], 127, 3.);
        rows.near(name, falls(&sound[0], 40., RATE), range);
    }
}

#[test]
fn noise_and_metal_are_as_bright_as_they_should_be() {
    let mut rows = Rows::default();
    let middle = |name, from: usize, to: usize| {
        let sound = play(name, &[], 127, 2.);
        centroid(&sound[0][from..to], RATE)
    };
    rows.near("Clap", middle("Clap", 0, 19200), 1500. ..=2800.);
    rows.near("Closed Hat", middle("Closed Hat", 0, 19200), 7000. ..=9500.);
    rows.near("Open Hat", middle("Open Hat", 0, 19200), 7000. ..=9500.);
    // What is high dies first.
    let [early, late] = [(0, 4096), (48000, 64384)].map(|(a, b)| middle("Crash", a, b));
    assert!(late < 0.5 * early, "{early} {late}");
}

#[test]
fn kicks_and_snares_are_dense_enough_for_a_small_speaker() {
    let mut rows = Rows::default();
    for (n, name) in NAMES.iter().enumerate() {
        let most = match name {
            name if name.contains("Kick") => 13.,
            name if name.contains("Snare") => 14.,
            _ => continue,
        };
        let sound = hit(&knobs(n, &[]), 36, 127, 0.5);
        rows.near(name, peak(&sound) - loudness(&sound), 0. ..=most);
    }
    for (name, most) in [("Studio Kick", 11.), ("Deep Kick", 20.)] {
        let kick = play(name, &[], 127, 0.5);
        rows.near(name, lost_on_a_small_speaker(&kick), 0. ..=most);
    }
}

#[test]
fn a_ride_is_metal_and_not_a_chord() {
    let mut rows = Rows::default();
    for (name, most) in [("Crash", 0.2), ("Ride", 0.45), ("Ride Bell", 0.75)] {
        let sound = play(name, &[], 127, 0.6);
        rows.near(
            name,
            share_of_tones(&louder(&sound)[4800..], RATE),
            0. ..=most,
        );
    }
}

/// Tones under 16 kHz that are not there at four times the rate.
#[test]
fn hard_sounds_fold_little_when_they_are_tuned_up() {
    let mut rows = Rows::default();
    for name in ["Rim", "Block", "Cowbell"] {
        let held = [(TUNE, 12.), (TONE, 100.), (STRIKE, -60.), (HOLD, 500.)];
        let tones = |rate: f64| {
            let sound = Song::at(rate, &knobs(number(name), &held)).hit(36, 127, 0.47);
            lines(&sound[0][(0.12 * rate) as usize..], 8., rate)
        };
        let [heard, wanted] = [RATE, 4. * RATE].map(tones);
        let (mut wrong, mut all) = (0., 0.);
        for part in 8..2000 {
            let near = wanted[part - 1..=part + 1].iter().copied();
            if heard[part] > 4. * near.fold(0., f64::max) {
                wrong += heard[part];
            }
            all += heard[part];
        }
        rows.near(name, 10. * (wrong / all).max(1e-12).log10(), -120. ..=-65.);
    }
}

#[test]
fn a_high_sweep_folds_little_of_its_harmonics() {
    let sound = play(
        "Hard Kick",
        &[
            (TUNE, 12.),
            (SWEEP, 48.),
            (SWEEP_TIME, 800.),
            (STRIKE, -60.),
        ],
        127,
        0.03,
    );
    // The body sweeps from 11.4 kHz and stays above 8 kHz here. The first overtone from the
    // symmetric drive is the third, above Nyquist. Energy above 12.5 kHz comes from folding.
    let folded = above(&sound[0], 12500., RATE);
    assert!(folded < -25., "{folded:.1} dB");
}

/// Vel Range means the same on each pad.
#[test]
fn soft_hits_are_softer_by_the_same_on_all_sounds() {
    let mut rows = Rows::default();
    for (n, name) in NAMES.iter().enumerate() {
        let level = |velocity| loudness(&hit(&knobs(n, &[(VEL_TONE, 0.)]), 36, velocity, 0.5));
        rows.near(name, level(32) - level(127), -19.9..=-18.9);
    }
}

#[test]
fn soft_hits_are_darker() {
    let mut rows = Rows::default();
    for (name, most) in [
        ("Closed Hat", 0.87),
        ("Open Hat", 0.87),
        ("Closed Thin Hat", 0.87),
        ("Crash", 0.87),
        ("Rim", 0.87),
        ("Block", 0.87),
        ("Conga", 0.87),
        ("Cowbell", 0.87),
        ("Punch Snare", 0.87),
        ("Wire Snare", 0.87),
        ("Ride Bell", 0.87),
        // They are more tone than noise.
        ("Studio Snare", 0.93),
        ("Tight Snare", 0.93),
        ("Ride", 0.93),
    ] {
        let middle = |velocity| centroid(&play(name, &[], velocity, 0.4)[0], RATE);
        rows.near(name, middle(32) / middle(127), 0. ..=most);
    }
    for name in [
        "Studio Kick",
        "Deep Kick",
        "Punch Kick",
        "Hard Kick",
        "Low Tom",
        "High Tom",
    ] {
        let high = |velocity| above(&play(name, &[], velocity, 0.4)[0], 1000., RATE);
        rows.near(name, high(32) - high(127), -60. ..=-5.);
    }
}

#[test]
fn tone_makes_all_sounds_brighter_but_not_louder() {
    let mut rows = Rows::default();
    for (n, name) in NAMES.iter().enumerate() {
        let at = |tone| hit(&knobs(n, &[(TONE, tone)]), 36, 127, 0.5);
        let [dark, middle, bright] = [0., 50., 100.].map(at);
        for sound in [&dark, &bright] {
            rows.near(name, loudness(sound) - loudness(&middle), -4. ..=4.);
        }
        let name = *name;
        if name.contains("Kick") || name.contains("Tom") {
            let [dark, bright] = [&dark, &bright].map(|x| above(&x[0], 1000., RATE));
            rows.near(name, bright - dark, 6. ..=60.);
        } else {
            let [dark, middle, bright] = [&dark, &middle, &bright].map(|x| centroid(&x[0], RATE));
            rows.near(name, middle / dark, 1.1..=10.);
            rows.near(name, bright / middle, 1.1..=10.);
        }
    }
}

#[test]
fn each_sound_can_stand_in_for_each_other() {
    let mut rows = Rows::default();
    for (n, name) in NAMES.iter().enumerate() {
        let sound = hit(&knobs(n, &[]), 36, 127, 0.5);
        rows.near(name, peak(&sound), -20. ..=0.);
        // What is higher takes room from all others, and nobody hears it.
        rows.near(name, peak(&sound) - loudness(&sound), 0. ..=19.);
    }
}

#[test]
fn tune_moves_what_has_no_pitch() {
    let mut rows = Rows::default();
    for (n, name) in NAMES.iter().enumerate() {
        // The others have a pitch, and that has a test of its own.
        if moss_instruments::drums::pitch(n, 0.).is_some() {
            continue;
        }
        let at = |tune| hit(&knobs(n, &[(TUNE, tune)]), 36, 127, 0.5);
        let [low, middle, high] = [-12., 0., 12.].map(at);
        let up = centroid(&high[0], RATE) / centroid(&low[0], RATE);
        rows.near(name, up, 1.2..=6.);
        // What has no room over it any more is made up for.
        for sound in [&low, &high] {
            rows.near(name, loudness(sound) - loudness(&middle), -2.5..=2.5);
        }
    }
}

#[test]
fn sounds_are_the_same_at_each_rate() {
    let mut rows = Rows::default();
    for (n, name) in NAMES.iter().enumerate() {
        let level = |rate| {
            // Only what a song at 44.1 kHz can hold.
            let sound = Song::at(rate, &knobs(n, &[])).hit(36, 127, 0.4);
            below(louder(&sound), 18000., rate)
        };
        let wanted = level(48000.);
        // At a higher rate noise has more in it that nobody hears, and that also pushes the curve
        // inside of it.
        let has_noise = is_metal(name)
            || (["Ride", "Snare", "Clap", "Brush", "Shaker"].iter())
                .any(|word| name.contains(word));
        let most = if has_noise { 1.5 } else { 0.7 };
        for rate in [44100., 96000.] {
            rows.near(
                &format!("{name} {rate}"),
                level(rate) - wanted,
                -most..=most,
            );
        }
    }
}

#[test]
fn no_knob_makes_a_sound_wild() {
    let ends = [
        (TONE, [0., 100.]),
        (TUNE, [-12., 12.]),
        (SWEEP, [-48., 48.]),
        (VARY, [0., 100.]),
        (DRIVE, [0., 24.]),
        (FILTER, [-100., 100.]),
    ];
    for rate in [44100., 48000., 96000., 192000.] {
        for (n, name) in NAMES.iter().enumerate() {
            for corner in 0..1 << ends.len() {
                let at = |(i, (id, ends)): (usize, &(u16, [f64; 2]))| (*id, ends[corner >> i & 1]);
                let knobs = knobs(n, &ends.iter().enumerate().map(at).collect::<Vec<_>>());
                let sound = Song::at(rate, &knobs).hit(36, 127, 0.1);
                let peak = peak(&sound);
                assert!(peak < 12., "{name} {rate} {corner:b}: {peak}");
            }
        }
    }
}

#[test]
fn both_sides_together_lose_little() {
    let mut rows = Rows::default();
    for (n, name) in NAMES.iter().enumerate() {
        let sound = hit(&knobs(n, &[]), 36, 127, 0.5);
        let [l, r] = &sound;
        let [middle, side] = [1., -1.].map(|sign: f32| -> Vec<f32> {
            l.iter().zip(r).map(|(l, r)| 0.5 * (l + sign * r)).collect()
        });
        let stereo = [l.clone(), r.clone()];
        let lost = loudness(&stereo) - loudness(&[middle.clone(), middle]);
        rows.near(name, lost, -0.1..=1.5);
        let low = |x: &[f32]| 1. - 10_f64.powf(above(x, 120., RATE) / 10.);
        let of_side = energy(&side) * low(&side).max(0.);
        let of_all = energy(l) + energy(r);
        rows.near(
            name,
            10. * (of_side / of_all).max(1e-12).log10(),
            -120. ..=-40.,
        );
    }
}

/// A song keeps a sound by its number, so an old one never gets another number.
#[test]
fn each_pad_has_its_own_sound() {
    let found = PADS.iter().enumerate().map(|(pad, (_, name))| {
        let id = 2200 + 20 * pad as u16;
        let knob = Instrument::Drums.parameter(id).unwrap();
        assert_eq!((knob.name, knob.group), ("Sound", *name));
        NAMES[knob.default as usize]
    });
    let wanted = [
        "Studio Kick",
        "Studio Snare",
        "Rim",
        "Clap",
        "Closed Hat",
        "Pedal Hat",
        "Open Hat",
        "Tight Snare",
        "Low Tom",
        "Mid Tom",
        "High Tom",
        "Cowbell",
        "Crash",
        "Ride",
        "Tambourine",
        "Shaker",
    ];
    assert!(found.eq(wanted));
    // Silence is silence.
    let sound = play("Studio Kick", &[(LEVEL, -60.), (PAN, 0.)], 127, 0.2);
    assert_eq!(peak(&sound), db(0.));
}
