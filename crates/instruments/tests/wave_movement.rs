//! Check what moves in the Wave Synth.

mod player;

use moss_instruments::Instrument::WaveSynth;
use moss_instruments::wave::{Points, filter_response, lfo_value};
use player::*;
use std::ops::Range;

/// The places in the menu Shape.
const SINE: usize = 0;
const TRIANGLE: usize = 1;
const SAW_UP: usize = 2;
const SAW_DOWN: usize = 3;
const SQUARE: usize = 4;
const RANDOM: usize = 5;
const DRAWN: usize = 6;

/// The knobs of points with Time, Level and Curve, for the LFO with this first id.
fn drawn(lfo: u16, points: &[[f64; 3]]) -> Vec<(u16, f64)> {
    let mut knobs = vec![(lfo, DRAWN as f64)];
    for (id, [time, level, curve]) in (lfo + 10..).step_by(4).zip(points) {
        knobs.extend([
            (id, 1.),
            (id + 1, *time),
            (id + 2, *level),
            (id + 3, *curve),
        ]);
    }
    knobs
}

/// The level of a drawn shape at a phase, with the points in the first LFO.
fn level(points: &[[f64; 3]]) -> impl Fn(f64) -> f64 + use<> {
    let knobs = drawn(4400, points);
    let points = Points::new(0, |id| {
        let set = knobs.iter().find(|knob| knob.0 == id);
        set.map_or_else(|| WaveSynth.parameter(id).unwrap().default, |knob| knob.1)
    });
    move |phase| lfo_value(DRAWN, &points, phase, 0.)
}

fn is_near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn ready_shapes_begin_and_end_where_they_should() {
    let points = Points::new(0, |_| 0.);
    for (shape, wanted) in [
        (SINE, [0.5, 1., 0.5, 0., 0.5]),
        (TRIANGLE, [0., 0.5, 1., 0.5, 0.]),
        (SAW_UP, [0., 0.25, 0.5, 0.75, 1.]),
        (SAW_DOWN, [1., 0.75, 0.5, 0.25, 0.]),
        (SQUARE, [1., 1., 0., 0., 0.]),
        (RANDOM, [0.3; 5]),
        // Nobody has drawn anything yet.
        (DRAWN, [0.5; 5]),
    ] {
        for (i, wanted) in wanted.into_iter().enumerate() {
            let there = lfo_value(shape, &points, i as f64 / 4., 0.3);
            assert!((there - wanted).abs() < 1e-8, "{shape} at {i}: {there}");
        }
    }
}

#[test]
fn a_drawn_lfo_is_a_circle() {
    // The last point leads over the end to the first. They come in any order.
    let level = level(&[[70., 0., 0.], [20., 100., 0.]]);
    for (phase, wanted) in [
        (0.2, 1.),
        (0.45, 0.5),
        (0.7, 0.),
        (0.95, 0.5),
        (1., 0.6),
        (0., 0.6),
        (0.1, 0.8),
    ] {
        assert!(is_near(level(phase), wanted), "{phase}: {}", level(phase));
    }
    let one = self::level(&[[40., 30., 50.]]);
    assert!([0., 0.4, 0.7, 1.].iter().all(|x| is_near(one(*x), 0.3)));
}

#[test]
fn a_point_at_the_same_time_is_a_jump() {
    let points = [
        [0., 0., 0.],
        [50., 100., 0.],
        [50., 20., 0.],
        [100., 20., 0.],
    ];
    let level = level(&points);
    assert!(level(0.4999) > 0.999 && is_near(level(0.5), 0.2));
    assert!(is_near(level(0.25), 0.5) && is_near(level(1.), 0.2));
}

#[test]
fn a_curve_bends_like_automation() {
    for curve in [-99., -40., 0., 25., 99.] {
        let level = level(&[[0., 0., curve], [50., 100., 0.]]);
        let bend = moss_project_model::Bend::new(curve * 0.01).unwrap();
        for i in 0..50 {
            let time = f64::from(i) / 50.;
            assert!(is_near(level(time * 0.5), bend.way(time)), "{curve} {time}");
        }
    }
}

#[test]
fn sixteen_steps_fit() {
    for curve in [100., -100.] {
        let steps: Vec<_> = (0..16)
            .map(|i| [f64::from(i) * 6.25, f64::from(i * 7 % 16) * 6., curve])
            .collect();
        let level = level(&steps);
        for i in 0..1600 {
            let wanted = steps[i / 100][1] * 0.01;
            let there = level((i as f64 + 0.5) / 1600.);
            assert!(is_near(there, wanted), "{i}: {there}");
        }
    }
}

/// The places in the menu Type.
const TYPES: usize = 11;
const LOW_24: usize = 1;
const COMB: usize = 8;
const COMB_MINUS: usize = 9;
const FORMANT: usize = 10;

fn decibels(ratio: f64) -> f64 {
    20. * ratio.log10()
}

/// The filter with a Cutoff, Resonance and further knobs.
fn filter(kind: usize, cutoff: f64, resonance: f64, more: &[(u16, f64)]) -> Vec<(u16, f64)> {
    let knobs = [
        (4200, 1.),
        (4201, kind as f64),
        (4202, cutoff),
        (4203, resonance),
    ];
    [&knobs, more].concat()
}

/// How loud a sine on this key is on the left, once the filter has settled.
fn tone(knobs: &[(u16, f64)], key: f64) -> f64 {
    // An octave higher than the keys go.
    let up = if key > 127. { 1. } else { 0. };
    let all = [knobs, &[(4105, up), (4106, 0.)]].concat();
    let sound = Player::new(&all).left(28800, &[on(0, (key - 12. * up) as u8)]);
    rms(&sound[19200..])
}

fn hertz(key: f64) -> f64 {
    440. * ((key - 69.) / 12.).exp2()
}

#[test]
fn the_picture_is_the_filter() {
    let keys = || (28..=131).step_by(3).map(f64::from);
    let plain: Vec<_> = keys().map(|key| tone(&[], key)).collect();
    for kind in 0..TYPES {
        for (cutoff, resonance) in [(300., 15.), (1500., 60.), (6000., 90.)] {
            let knobs = filter(kind, cutoff, resonance, &[]);
            let [mut loudest, mut softest] = [f64::MIN, f64::MAX];
            for (key, plain) in keys().zip(&plain) {
                let picture = filter_response(kind, cutoff, resonance, hertz(key));
                let heard = decibels(tone(&knobs, key) / plain);
                (loudest, softest) = (loudest.max(heard), softest.min(heard));
                // What is that soft lies in the noise of the numbers.
                assert!(
                    (picture - heard).abs() < 0.5 || picture.max(heard) < -80.,
                    "{kind} at {cutoff} Hz, {resonance} %, key {key}: {picture:.2} and {heard:.2} dB"
                );
            }
            assert!(loudest > -12. && softest < -1., "{kind} at {cutoff} Hz");
        }
    }
}

/// Cutoff is where a comb has its first peak above the bottom of the spectrum.
#[test]
fn combs_ring_at_cutoff() {
    for (kind, peaks) in [(COMB, [1., 2., 3.]), (COMB_MINUS, [1., 3., 5.])] {
        for cutoff in [110., 440., 1760.] {
            let level = |cents: f64, times: f64| {
                filter_response(kind, cutoff, 90., cutoff * times * (cents / 1200.).exp2())
            };
            for times in peaks {
                let there = level(0., times);
                // The highest ones are a little lower than they should be.
                assert!(there > level(30., times) && there > level(-60., times));
                assert!(there > 3., "{kind} at {cutoff}: {there}");
            }
            assert!(level(0., if kind == COMB { 1.5 } else { 2. }) < -3.);
        }
    }
}

#[test]
fn the_filter_stays_finite() {
    let noise = [(4100, 0.), (4170, 1.), (4172, 100.), (4000, -18.)];
    for kind in 0..TYPES {
        for resonance in [15., 100.] {
            let knobs = filter(kind, 1000., resonance, &noise);
            let mut throws = vec![on(0, 60)];
            let mut seed = 1_u32;
            // To another place in each step, for a second.
            for step in 0..1500 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                throws.push(turn(32 * step + 7, 4202, (seed >> 8) as f32 / 16777216.));
            }
            throws.push(turn(48000, 4202, 0.5));
            // The player looks at each sample itself.
            let sound = Player::new(&knobs).left(96000, &throws);
            let quiet = Player::new(&knobs).left(96000, &[on(0, 60), turn(0, 4202, 0.5)]);
            let [after, wanted] = [&sound, &quiet].map(|sound| rms(&sound[72000..]));
            assert!(
                (after - wanted).abs() < 0.02 * wanted,
                "{kind}: {after} and {wanted}"
            );
            assert!(rms(&sound[..48000]) < 1.);
        }
    }
}

/// Two oscillators with a warp, the sub and the noise.
const RICH: [(u16, f64); 10] = [
    (4102, 60.),
    (4103, 1.),
    (4104, 70.),
    (4108, 3.),
    (4130, 1.),
    (4132, 100.),
    (4135, 1.),
    (4160, 1.),
    (4170, 1.),
    (4304, 100.),
];

#[test]
fn off_is_not_there() {
    let sound = |knobs: &[(u16, f64)]| {
        let notes = [on(0, 48), on(700, 55), off(5000, 48)];
        Player::new(&[&RICH, knobs].concat()).play(9600, &notes)
    };
    let plain = sound(&[]);
    let filtered = |more: &[_]| sound(&filter(LOW_24, 300., 70., &[&[(4204, 18.)], more].concat()));
    assert!(filtered(&[]) != plain);
    assert!(filtered(&[(4200, 0.)]) == plain);
    // Nor is it with a Mix of nothing, or if nobody goes through.
    assert!(filtered(&[(4206, 0.)]) == plain);
    let nobody = [4207, 4208, 4209, 4210].map(|id| (id, 0.));
    assert!(filtered(&nobody) == plain);
}

#[test]
fn a_switch_leads_a_source_around_the_filter() {
    let sources = [(4100, 4207), (4130, 4208), (4160, 4209), (4170, 4210)];
    for (source, way) in sources {
        let silent = sources.map(|(id, _)| (id, if id == source { 1. } else { 0. }));
        // Hardly anything comes through.
        let filter = filter(LOW_24, 20., 0., &silent);
        let sound = |way| {
            let events = [on(0, 72), turn(9600, way, 0.)];
            Player::new(&[&RICH[..], &filter].concat()).left(19200, &events)
        };
        let plain = rms(&sound(4200)[10000..]);
        assert!(plain > 0.002);
        let after = |way| rms(&sound(way)[10000..]);
        for (_, other) in sources {
            assert_eq!(after(other) > 0.9 * plain, other == way, "{source} {other}");
        }
        assert!(rms(&sound(way)[4800..9600]) < 0.1 * plain);
    }
}

#[test]
fn key_track_follows_the_note() {
    let level = |key: f64, track| {
        let cutoff = hertz(60.);
        tone(&filter(LOW_24, cutoff, 50., &[(4205, track)]), key)
    };
    let middle = level(60., 0.);
    assert!(level(84., 0.) < 0.1 * middle);
    for key in [36., 48., 72., 84.] {
        assert!(decibels(level(key, 100.) / middle).abs() < 0.1, "{key}");
        // Half of the way.
        let half = filter_response(LOW_24, hertz(60.), 50., hertz(60. + (key - 60.) * 0.5));
        let there = decibels(level(key, 50.) / middle);
        let there = there + filter_response(LOW_24, hertz(60.), 50., hertz(60.));
        assert!((there - half).abs() < 0.2, "{key}: {there} and {half}");
    }
    // C3 is where it stands still.
    assert!((level(60., 100.) - middle).abs() < 1e-6);
}

fn largest_step(samples: &[f32]) -> f32 {
    let steps = samples.windows(2).map(|pair| (pair[1] - pair[0]).abs());
    steps.fold(0., f32::max)
}

/// The song goes from one type to each other one, and back.
#[test]
fn a_new_type_does_not_click() {
    let note = |knobs: &[(u16, f64)], turns: &[_]| {
        let events = [&[on(0, 45)], turns].concat();
        let sound = Player::new(&filter(0, 500., 40., knobs)).left(9600, &events);
        largest_step(&sound[2400..])
    };
    // No type makes the wave much faster than it is.
    let limit = 1.25 * note(&[(4200, 0.)], &[]);
    for from in 0..TYPES {
        assert!(note(&[(4201, from as f64)], &[]) < 1.05 / 1.25 * limit);
        for to in 0..TYPES {
            let kind = |kind: usize| kind as f32 / 31.;
            let turns = [turn(4801, 4201, kind(to)), turn(7201, 4201, kind(from))];
            let there = note(&[(4201, from as f64)], &turns);
            assert!(there < limit, "{from} to {to}: {there} after {limit}");
        }
        let turns = [turn(4801, 4200, 0.), turn(7201, 4200, 1.)];
        let there = note(&[(4201, from as f64)], &turns);
        assert!(there < limit, "{from}, off and on: {there} after {limit}");
    }
}

/// The line of a comb is empty at first. An edge that goes into it comes back one echo later,
/// when no envelope covers it.
#[test]
fn an_echo_does_not_click() {
    // Low, and it begins where the wave is highest.
    let wave = [(4112, 90.), (4113, 0.)];
    let note = |knobs: &[(u16, f64)], events: &[_]| {
        let events = [&[on(0, 33)], events].concat();
        Player::new(&[&wave, knobs].concat()).left(24000, &events)
    };
    let plain = largest_step(&note(&[], &[])[200..]);
    for kind in [COMB, COMB_MINUS] {
        for (cutoff, resonance) in [
            (40., 100.),
            (80., 90.),
            (300., 60.),
            (1000., 90.),
            (4000., 95.),
        ] {
            let knobs = filter(kind, cutoff, resonance, &[]);
            let begins = note(&knobs, &[]);
            let settled = largest_step(&begins[19200..]);
            // Four places in a period.
            let comes = |frame| note(&knobs, &[turn(0, 4200, 0.), turn(frame, 4200, 1.)]);
            let comes = [9600, 9818, 10036, 10254].map(comes);
            for sound in [&begins].into_iter().chain(&comes) {
                let there = largest_step(&sound[200..]);
                assert!(
                    there < 2. * plain.max(settled),
                    "{kind} at {cutoff} Hz, {resonance} %: {there} after {plain} and {settled}"
                );
            }
        }
    }
}

/// Each voice has a line of its own.
#[test]
fn a_chord_in_a_comb_is_the_sum_of_its_notes() {
    let sound = |notes: &[_]| Player::new(&filter(COMB, 300., 90., &[])).left(9600, notes);
    let notes = [on(0, 40), on(1000, 47), on(2010, 55)];
    let chord = sound(&notes);
    let alone = notes.map(|note| sound(&[note]));
    for (i, chord) in chord.iter().enumerate() {
        let sum: f32 = alone.iter().map(|note| note[i]).sum();
        assert!((chord - sum).abs() < 1e-5, "{i}: {chord} and {sum}");
    }
}

#[test]
fn formants_follow_cutoff() {
    // A, E, I, O and U, where their first formant is.
    for (position, first) in [
        (0., 730.),
        (0.25, 530.),
        (0.5, 270.),
        (0.75, 570.),
        (1., 300.),
    ] {
        let cutoff = WaveSynth.parameter(4202).unwrap().from_unit(position);
        let level = |hz| filter_response(FORMANT, cutoff, 80., hz);
        let there =
            (100..1000).max_by(|a, b| level(f64::from(*a)).total_cmp(&level(f64::from(*b))));
        let there = f64::from(there.unwrap());
        assert!((there / first - 1.).abs() < 0.03, "{position}: {there}");
    }
}

/// A wave that is not the same upside down gets a constant part from Drive. It would thump
/// when the note begins and ends.
#[test]
fn drive_does_not_thump() {
    let note = |[table, position, phase]: [f64; 3], drive, key| {
        let knobs = [
            (4101, table),
            (4102, position),
            (4107, 23.24),
            (4112, phase),
            (4113, 0.),
            (4204, drive),
            (4304, 1.),
        ];
        let knobs = filter(LOW_24, 20080., 0., &knobs);
        Player::new(&knobs).left(19200, &[on(0, key), off(14400, key)])
    };
    // A period has nearly so many frames.
    for (key, period) in [(66, 128), (30, 1024)] {
        for wave in [
            [0., 0., 0.],
            [1., 50., 0.],
            [1., 50., 200.],
            [1., 100., 180.],
        ] {
            let pushes = |drive| {
                let sound = note(wave, drive, key);
                // The means of whole periods, against how loud the note is.
                let push = |frames: Range<usize>| {
                    let means = sound[frames].windows(period);
                    let means = means.map(|w| w.iter().sum::<f32>() / period as f32);
                    let push = means.fold(0_f32, |most, x| most.max(x.abs()));
                    f64::from(push) / rms(&sound[7200..14400])
                };
                [push(0..1500), push(1500..14400), push(14400..19200)]
            };
            let clean = pushes(0.);
            for drive in [6., 24.] {
                let driven = pushes(drive);
                for ((driven, clean), more) in driven.iter().zip(clean).zip([0.25, 0.04, 0.03]) {
                    assert!(
                        *driven < clean + more,
                        "{key} {wave:?} {drive} dB: {driven}"
                    );
                }
            }
        }
    }
}
