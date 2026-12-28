//! Check what a window can see of the Wave Synth.

mod player;

use moss_audio_engine::NoteKind::On;
use moss_instruments::Instrument;
use moss_instruments::wave::{Part, SOURCES, Stage, TARGETS, View, Wave, cycle, pair};
use moss_instruments::wave::{lfo_value, table_picture};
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
    assert_eq!(both.voices, 2);
    assert!(is_near(both.moved[target(PAN)], 0.75));
    // Its own envelopes are 50 ms old, and those of the other note 150.
    assert!(is_near(both.envelopes[0].level, 0.25));
    assert!(is_near(both.envelopes[1].level, 0.5) && is_near(both.lfos[0], 0.2));
    // The newest one ends before the other.
    let one = see(9600, &[off(0, 64)]);
    assert_eq!(one.voices, 1);
    assert!(is_near(one.moved[target(PAN)], 0.25));
    let none = see(9600, &[off(0, 60)]);
    assert_eq!((none.voices, none.envelopes[0].stage), (0, Stage::Over));
    // The sources of the last one go on, because the effects still hear them.
    assert!(is_near(none.lfos[0], (0.1 + 2. * 0.65_f32).fract()));
    // An instrument of the old kind has nothing of all this.
    let (_, controls) = moss_instruments::create(Instrument::Synth, RATE, &[], vec![]);
    assert_eq!(controls.shown(), None);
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
