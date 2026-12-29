//! Check that the sounds that come with the Wave Synth can take each other's place in a song.

#[path = "../../instruments/tests/player/mod.rs"]
mod player;

use moss_audio_engine::{NoteEvent, NoteKind::*};
use moss_instruments::Instrument;
use moss_instruments::wave::preset::{Preset, factory};
use moss_project_session::LevelMeter;
use player::{BEAT, Player, RATE, event, off, rms};
use std::{f64::consts::TAU, thread};

const BAR: usize = 4 * BEAT;

fn knob(preset: &Preset, id: u16) -> f64 {
    let usual = || Instrument::WaveSynth.parameter(id).unwrap().default;
    preset.values.get(&id).copied().unwrap_or_else(usual)
}

fn is_poly(preset: &Preset) -> bool {
    knob(preset, 4002) == 0.
}

fn note(start: usize, length: usize, key: u8) -> [NoteEvent; 2] {
    let velocity = 0.8;
    [event(start, key, On { velocity }), off(start + length, key)]
}

/// Two bars: two chords, or a line for a sound that has only one voice. What dies away under a
/// held key is struck on each beat.
fn music(preset: &Preset) -> Vec<NoteEvent> {
    let mut events: Vec<_> = if is_poly(preset) {
        let length = if knob(preset, 4303) == 0. { BEAT } else { BAR };
        let chords = [[48, 55, 60, 64], [45, 57, 60, 65]];
        (0..2 * BAR)
            .step_by(length)
            .flat_map(|at| chords[at / BAR].map(|key| note(at, length * 9 / 10, key)))
            .flatten()
            .collect()
    } else {
        let up = if preset.category == "Bass" { 0 } else { 29 };
        let line = [33, 33, 40, 45, 43, 40, 36, 31].iter().enumerate();
        line.flat_map(|(i, key)| note(i * BEAT, BEAT * 9 / 10, key + up))
            .collect()
    };
    events.sort_by_key(|event| event.offset);
    events
}

fn with(preset: &Preset, knobs: &[(u16, f64)]) -> Player {
    let mut values = preset.values.clone();
    values.extend(knobs.iter().copied());
    Player::at(RATE, &values.into_iter().collect::<Vec<_>>())
}

fn peak([left, right]: &[Vec<f32>; 2]) -> f64 {
    let all = left.iter().chain(right);
    20. * f64::from(all.fold(0_f32, |most, x| most.max(x.abs()))).log10()
}

fn db(of: f64, to: f64) -> f64 {
    20. * (of / to).log10()
}

/// All at the same time, each with what is wrong with it.
fn check(each: impl Fn(&Preset) -> Vec<String> + Sync) {
    let wrong: Vec<_> = thread::scope(|scope| {
        let threads: Vec<_> = (factory().iter())
            .map(|preset| scope.spawn(|| each(preset)))
            .collect();
        let results = threads.into_iter().map(|thread| thread.join().unwrap());
        results.flatten().collect()
    });
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn presets_are_equally_loud() {
    check(|preset| {
        let [left, right] = with(preset, &[]).play(5 * BAR / 2, &music(preset));
        let mut meter = LevelMeter::default();
        for (left, right) in left.into_iter().zip(right) {
            meter.add(left.into(), right.into());
        }
        let levels = meter.finish();
        let is_right = (levels.loudness_lufs + 18.).abs() <= 1.5 && levels.peak_dbfs < -3.;
        report(
            is_right,
            format!(
                "{}: {:.2} LUFS, peak {:.1} dBFS",
                preset.name, levels.loudness_lufs, levels.peak_dbfs
            ),
        )
    });
}

/// And the music above stays under full scale, wherever one of them stands. So does the wheel.
#[test]
fn each_macro_changes_the_sound() {
    check(|preset| {
        let play = |knobs: &[(u16, f64)], wheel: f32| {
            let mut events = music(preset);
            events.retain(|event| event.offset < BAR as u32);
            let (controller, value) = (1, wheel);
            events.insert(0, event(0, 0, Control { controller, value }));
            with(preset, knobs).play(3 * BAR / 2, &events)
        };
        let compare = |name: &str, least: &[Vec<f32>; 2], most: &[Vec<f32>; 2]| {
            let pairs = least.iter().flatten().zip(most.iter().flatten());
            let apart: Vec<_> = pairs.map(|(a, b)| a - b).collect();
            let (change, peak) = (db(rms(&apart), rms(&least.concat())), peak(most));
            let name = format!("{}, {name}", preset.name);
            report(
                change > -12. && peak < 0.,
                format!("{name}: change {change:.1} dB, peak {peak:.1} dBFS"),
            )
        };
        let as_it_is = play(&[], 0.);
        let mut wrong = compare("Mod Wheel", &as_it_is, &play(&[], 1.));
        for (id, name) in (4010..).zip(&preset.macros) {
            let least = match knob(preset, id) {
                0. => &as_it_is,
                _ => &play(&[(id, 0.)], 0.),
            };
            wrong.extend(compare(name, least, &play(&[(id, 100.)], 0.)));
        }
        wrong
    });
}

fn report(is_right: bool, line: String) -> Vec<String> {
    println!("{line}");
    if is_right { vec![] } else { vec![line] }
}

/// What differs between the sides down there gets lost in many rooms. So a bass keeps it in the
/// middle from E0 to G1, also with the wheel up. The others do so on one key, C1 or G2 for a lead:
/// on some low keys their sides are only 8 dB softer. A macro that widens a sound widens that, too.
#[test]
fn the_lows_of_a_bass_are_in_the_middle() {
    check(|preset| {
        let apart = |key, value| {
            let controller = 1;
            let mut events = vec![event(0, 0, Control { controller, value })];
            events.extend(note(0, 2 * BAR - 1, key));
            let [left, right] = with(preset, &[]).play(2 * BAR, &events);
            let of = |sign: f32| {
                let sum = left.iter().zip(&right).map(|(l, r)| l + sign * r);
                rms(&lows(sum.collect()))
            };
            db(of(-1.), of(1.))
        };
        let notes = match preset.category.as_str() {
            "Bass" => [28, 33, 36, 40, 43]
                .map(|key| [(key, 0.), (key, 1.)])
                .concat(),
            "Lead" => vec![(55, 0.)],
            _ => vec![(36, 0.)],
        };
        let most = notes.iter().map(|(key, wheel)| apart(*key, *wheel));
        let most = most.fold(f64::NEG_INFINITY, f64::max);
        report(most < -14., format!("{}: {most:.1} dB", preset.name))
    });
}

/// Below 120 Hz, with 48 dB in an octave.
fn lows(mut sound: Vec<f32>) -> Vec<f32> {
    let w = TAU * 120. / RATE;
    for q in [0.51, 0.6, 0.9, 2.56] {
        let (alpha, cosine) = (w.sin() / (2. * q), w.cos());
        let [mut a, mut b] = [0.; 2];
        for x in &mut sound {
            let input = f64::from(*x) * (1. - cosine) / 2. / (1. + alpha);
            let y = input + a;
            a = 2. * input + 2. * cosine / (1. + alpha) * y + b;
            b = input - (1. - alpha) / (1. + alpha) * y;
            *x = y as f32;
        }
    }
    sound
}

/// Under 128 oscillators for eight notes.
#[test]
fn presets_are_not_expensive() {
    check(|preset| {
        let of = |id: u16| knob(preset, id) * knob(preset, id + 8);
        let notes = if is_poly(preset) {
            knob(preset, 4001).min(8.)
        } else {
            1.
        };
        let all = notes * (of(4100) + of(4130));
        report(all < 128., format!("{}: {all}", preset.name))
    });
}
