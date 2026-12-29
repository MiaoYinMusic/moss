//! Check what a window can see of the Wave Synth.

mod player;

use moss_audio_engine::NoteKind::On;
use moss_instruments::Instrument;
use moss_instruments::wave::{CATEGORIES, Response, filtered, lfo_value, table_picture};
use moss_instruments::wave::{Part, SOURCES, Stage, TARGETS, View, Wave, cycle, pair};
use moss_instruments::wave::{noise, table_sketch, unison};
use player::*;
use std::f64::consts::TAU;

const PAN: u16 = 4114;

fn target(id: u16) -> usize {
    TARGETS.iter().position(|target| *target == id).unwrap()
}
fn amount(from: &str, to: u16, amount: f64) -> (u16, f64) {
    let source = SOURCES.iter().position(|source| *source == from).unwrap();
    (pair(source, target(to), Part::Amount), amount)
}
fn is_near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

#[test]
fn the_window_sees_the_newest_voice() {
    let mut player = Player::new(&[
        (PAN, -100.),
        amount("Velocity", PAN, 100.),
        amount("Velocity", 6204, 50.),
        (4202, 1200.),
        (4300, 200.),
        (4320, 100.),
        (4321, 100.),
        (4322, 100.),
        (4323, 30.),
        (4400, 2.),
        (4401, 2.),
        (4405, 36.),
    ]);
    // Only a window that asks gets something, and from the next block on.
    assert_eq!(player.controls.shown(), None);
    let soft = event(0, 60, On { velocity: 0.25 });
    let loud = event(4800, 64, On { velocity: 0.75 });
    let mut see = |frames, events: &[_]| -> View {
        player.play(frames, events);
        player.controls.shown().expect("it was asked a moment ago")
    };
    let first = see(4800, &[soft]);
    assert_eq!(first.voices, 1);
    assert!(is_near(first.moved[target(PAN)], 0.25));
    // Cutoff stands in the middle, and nothing moves it.
    assert!(is_near(first.moved[target(4202)], 0.5));
    // An effect hears the newest note too.
    let center = Instrument::WaveSynth.parameter(6204).unwrap();
    let center = center.to_unit(center.default) as f32;
    assert!(is_near(first.moved[target(6204)], center + 0.125));
    let [amp, second, _] = first.envelopes;
    assert!(amp.stage == Stage::Attack && is_near(amp.way, 0.5) && is_near(amp.level, 0.5));
    assert!(second.stage == Stage::Hold || is_near(second.way, 1.));
    assert!(is_near(first.lfos[0], 0.1 + 0.2));

    let both = see(7200, &[loud]);
    assert_eq!((both.voices, both.keys), (2, 1 << 60 | 1 << 64));
    assert!(is_near(both.moved[target(PAN)], 0.75));
    // Its own envelopes are 50 ms old, and those of the other note 150.
    assert!(is_near(both.envelopes[0].level, 0.25));
    assert!(is_near(both.envelopes[1].level, 0.5) && is_near(both.lfos[0], 0.2));
    // The newest one ends before the other.
    let one = see(9600, &[off(0, 64)]);
    assert_eq!((one.voices, one.keys), (1, 1 << 60));
    assert!(is_near(one.moved[target(PAN)], 0.25));
    let none = see(9600, &[off(0, 60)]);
    assert_eq!((none.voices, none.envelopes[0].stage), (0, Stage::Over));
    assert_eq!(none.keys, 0);
    // The sources of the last one go on, because the effects still hear them.
    assert!(is_near(none.lfos[0], (0.1 + 2. * 0.65_f32).fract()));
    // An instrument of the old kind has nothing of all this.
    let (_, controls) = moss_instruments::create(Instrument::Synth, RATE, &[], vec![]);
    assert_eq!(controls.shown(), None);
}

/// One level for a whole cycle, and with Retrigger each note has its own.
#[test]
fn the_window_sees_what_random_has_drawn() {
    let mut player = Player::new(&[
        (PAN, -100.),
        amount("LFO 2", PAN, 100.),
        both("LFO 2", PAN, false),
        (4500, 5.),
        (4501, 5.),
        (4504, 1.),
    ]);
    player.controls.shown();
    // A quarter of a cycle, and then always half of one.
    let steps: [(usize, &[_]); 4] = [
        (2400, &[on(0, 62)]),
        (4800, &[]),
        (4800, &[]),
        (2400, &[on(0, 64)]),
    ];
    let levels = steps.map(|(frames, events)| {
        player.play(frames, events);
        let view = player.controls.shown().unwrap();
        assert!(is_near(view.moved[target(PAN)], view.random[1]));
        view.random[1]
    });
    let [first, same, next, other] = levels;
    let is_new = !is_near(first, next) && !is_near(next, other);
    assert!(is_near(first, same) && is_new, "{levels:?}");
}

#[test]
fn nobody_looks_nothing_is_written() {
    let mut player = Player::new(&[(PAN, -100.), amount("Velocity", PAN, 100.)]);
    player.controls.shown();
    player.play(4800, &[on(0, 60)]);
    assert!(player.controls.shown().is_some());
    // The last look was more than a second ago, so nothing old is there.
    player.play(60000, &[]);
    assert_eq!(player.controls.shown(), None);
    player.play(512, &[]);
    assert!(player.controls.shown().is_some());
}

/// How strong the first partials are.
fn partials(wave: &[f32]) -> [f64; 40] {
    std::array::from_fn(|k| {
        let sum = wave
            .iter()
            .enumerate()
            .fold([0.; 2], |[x, y], (i, sample)| {
                let angle = TAU * (k * i) as f64 / wave.len() as f64;
                let sample = f64::from(*sample);
                [x + sample * angle.cos(), y + sample * angle.sin()]
            });
        2. * sum[0].hypot(sum[1]) / wave.len() as f64
    })
}

#[test]
fn the_cycle_is_what_sounds() {
    // This key and Fine have 256 frames in a cycle.
    let key = 54;
    let fine = 1200. * (187.5_f64 / 440.).log2() + 100. * 15.;
    for warp in 0..7 {
        for (table, position, amount) in [(0, 200. / 3., 40.), (18, 35., -70.), (13, 80., 100.)] {
            let own = Wave {
                table,
                position,
                pitch: 0.,
            };
            let other = Wave {
                table: 1,
                position: 20.,
                pitch: 12.,
            };
            let picture = cycle(own, warp, amount, other, 512);
            assert_eq!(picture.len(), 512);
            let mut player = Player::new(&[
                (4000, 0.),
                (4101, table as f64),
                (4102, position),
                (4103, warp as f64),
                (4104, amount),
                (4107, fine),
                (4113, 0.),
                (4115, 100.),
                (4131, 1.),
                (4132, 20.),
                (4135, 1.),
                (4137, fine),
            ]);
            let sound = player.left(9600 + 256, &[on(0, key)]);
            let [seen, heard] = [partials(&picture), partials(&sound[9600..])];
            for (k, (seen, heard)) in seen.iter().zip(&heard).enumerate() {
                let off = (seen - heard).abs();
                assert!(off < 2e-3, "{warp} {table} {k}: {seen} and {heard}");
            }
            assert!(seen.iter().any(|partial| *partial > 0.1));
        }
    }
}

#[test]
fn a_picture_of_a_table_has_its_frames() {
    let picture = table_picture(0, 4, 128);
    assert_eq!((picture.len(), picture[0].len()), (4, 128));
    // Sine, triangle, saw and square are its corners.
    let loudest = |wave: &[f32]| wave.iter().fold(0_f32, |most, x| most.max(x.abs()));
    for (i, sample) in picture[0].iter().enumerate() {
        let sine = lfo_value(0, &Default::default(), i as f64 / 128., 0.) as f32 * 2. - 1.;
        assert!((sample / loudest(&picture[0]) - sine).abs() < 1e-3, "{i}");
    }
    let mut same = picture[3]
        .iter()
        .filter(|x| x.abs() > 0.8 * loudest(&picture[3]));
    assert!(same.by_ref().count() > 110);
    // One that only a newer Moss has looks as it sounds, like the first.
    assert_eq!(table_picture(99, 4, 128), picture);
}

/// How much two waves are alike, whatever their loudness: 1 is the same.
fn alike(a: &[f32], b: &[f32]) -> f32 {
    let sum = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
    sum(a, b) / (sum(a, a) * sum(b, b)).sqrt()
}

/// A few of them have more harmonics than such a small picture can show.
#[test]
fn a_sketch_looks_like_its_table() {
    let mut total = 0.;
    for table in 0..40 {
        let sketch = table_sketch(table, 50., 64);
        let wave = Wave {
            table,
            position: 50.,
            pitch: 0.,
        };
        let same = alike(&sketch, &cycle(wave, 0, 0., wave, 64));
        assert!(same > 0.8, "{table}: {same}");
        total += same / 40.;
        let loudest = sketch.iter().fold(0_f32, |most, x| most.max(x.abs()));
        assert!((loudest - 1.).abs() < 1e-6);
    }
    assert!(total > 0.95, "{total}");
    assert_eq!(table_sketch(99, 50., 64), table_sketch(0, 50., 64));
    let tables = Instrument::WaveSynth.parameter(4101).unwrap();
    let names = tables.items().unwrap();
    let first = CATEGORIES.map(|(_, first)| names[first]);
    assert_eq!(
        first,
        ["Basic Shapes", "Sync Saw", "Vowels", "Glass", "Bow"]
    );
}

#[test]
fn a_filtered_cycle_has_the_loudness_of_the_curve() {
    let wave = Wave {
        table: 0,
        position: 200. / 3.,
        pitch: 0.,
    };
    let saw = cycle(wave, 0, 0., wave, 128);
    let before = partials(&saw);
    for (kind, cutoff, resonance) in [
        (1, 500., 40.),
        (2, 2000., 10.),
        (8, 700., 80.),
        (10, 900., 60.),
    ] {
        let filter = filter_of(kind, cutoff, resonance);
        let after = partials(&filtered(&saw, &filter, 131.));
        for k in 1..40 {
            let gain = 10_f64.powf(filter.at(131. * k as f64) / 20.);
            assert!((after[k] - before[k] * gain).abs() < 1e-4, "{kind} {k}");
        }
    }
}

/// The filter as a window draws it for a note.
fn drawn(knobs: &[(u16, f64)], view: &View) -> Response {
    let heard = |id: u16| {
        let knob = Instrument::WaveSynth.parameter(id).unwrap();
        knob.from_unit(view.moved[target(id)].into())
    };
    Response {
        kind: knobs.iter().find(|(id, _)| *id == 4201).unwrap().1 as usize,
        cutoff: heard(4202),
        resonance: heard(4203),
        key_track: heard(4205),
        mix: heard(4206),
        up: view.up.into(),
    }
}

/// How strong a tone is, in decibels.
fn tone(sound: &[f32], hertz: f64) -> f64 {
    let last = sound.len() as f64;
    let sum = (sound.iter().enumerate()).fold([0.; 2], |[x, y], (i, sample)| {
        let slope = 0.5 - 0.5 * (TAU * i as f64 / last).cos();
        let angle = TAU * hertz * i as f64 / RATE;
        let sample = slope * f64::from(*sample);
        [x + sample * angle.cos(), y + sample * angle.sin()]
    });
    20. * (sum[0].hypot(sum[1]) / last).log10()
}

/// Also when it follows the key, or lets a part of the sound pass as it is.
#[test]
fn the_curve_is_what_the_filter_does_to_the_note() {
    const COMB: f64 = 8.;
    const FORMANT: f64 = 10.;
    for (kind, key, key_track, mix) in [
        (1., 60, 0., 100.),
        (1., 96, 100., 100.),
        (1., 36, 100., 100.),
        (3., 72, 50., 100.),
        (1., 60, 0., 0.),
        (1., 60, 0., 50.),
        (2., 60, 0., 40.),
        (5., 48, 0., 70.),
        (6., 48, 0., 30.),
        (COMB, 53, 100., 60.),
        (FORMANT, 48, 60., 50.),
    ] {
        // A square, three semitones above its key.
        let mut knobs = vec![(4102, 100.), (4201, kind), (4202, 500.), (4203, 30.)];
        knobs.extend([(4205, key_track), (4206, mix), (4006, 3.)]);
        let hear = |is_on: f64| {
            let mut player = Player::new(&[&knobs[..], &[(4200, is_on)]].concat());
            player.play(24000, &[on(0, key)]);
            player.controls.shown();
            let sound = player.left(24000, &[]);
            (sound, player.controls.shown().unwrap())
        };
        let [(plain, _), (filtered, view)] = [0., 1.].map(hear);
        let first = 440. * ((f64::from(key) + 3. - 69.) / 12.).exp2();
        for hertz in [1., 3., 5., 7.].map(|k| k * first) {
            let heard = tone(&filtered, hertz) - tone(&plain, hertz);
            let drawn = drawn(&knobs, &view).at(hertz);
            assert!(
                (heard - drawn).abs() < 0.2,
                "{kind} at {key}, Key Track {key_track}, Mix {mix}: {hertz:.0} Hz is heard at \
                 {heard:.1} dB and drawn at {drawn:.1}"
            );
        }
    }
}

#[test]
fn the_window_draws_the_unison_that_sounds() {
    assert_eq!(unison(1, 30., 100., 50.), [(0., [1.; 2])]);
    let voices = unison(5, 30., 50., 100.);
    assert_eq!(voices.len(), 5);
    assert!((voices[0].0 + 30.).abs() < 1e-6 && (voices[4].0 - 30.).abs() < 1e-6);
    // The middle one is twice as loud, and the outermost are on different sides.
    let loud = |(_, [left, right]): (f64, [f32; 2])| left.hypot(right);
    assert!((loud(voices[2]) - 2. * loud(voices[0])).abs() < 1e-5);
    assert!(voices[0].1[1] < 1e-6 && voices[4].1[0] < 1e-6);
}

/// The darker a noise, the less it changes from one point to the next.
#[test]
fn a_picture_of_noise_shows_its_color() {
    let [white, pink, brown] = [0, 1, 2].map(|color| {
        let noise = noise(color, 4096);
        alike(&noise[1..], &noise[..4095])
    });
    assert!(white.abs() < 0.05, "{white}");
    assert!((0.3..0.95).contains(&pink), "{pink}");
    assert!(brown > 0.99, "{brown}");
}
