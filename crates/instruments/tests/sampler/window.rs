//! What a window can see of the notes that sound.

use super::*;
use moss_instruments::wave::{Points, Stage, lfo_value};

/// A tone in the middle of a longer file.
fn part() -> Sample {
    let mut sample = tone(431., 96000, 0.5);
    (sample.0.zone.start, sample.0.zone.end) = (20000, 90000);
    sample
}

#[test]
fn a_window_sees_where_each_note_is_in_its_file() {
    let mut other = part();
    other.0.id = ZoneId::from_raw(u128::MAX - 5);
    other.0.zone.reverse = true;
    other.0.zone.keys = (72, 72);
    let mut one = part();
    one.0.zone.keys = (0, 71);
    let knobs = [(2006, 100.), (2005, 0.), (2060, 4.), (2061, 1.)];
    let mut player = Player::new(&knobs, vec![one, other]);
    // The first time nothing is there yet.
    assert_eq!(player.controls.sampler_shown(), None);
    player.play(2400, &[on(0, 60), on(0, 72)]);
    let view = player.controls.sampler_shown().unwrap();
    assert_eq!(view.count, 2);
    let [newest, first] = [0, 1].map(|i| view.voices[i].unwrap());
    assert_eq!((first.zone.raw(), first.frame), (1, 22400));
    // Backwards, and an octave higher than its root.
    assert_eq!(newest.zone.raw(), u128::MAX - 5);
    assert!(
        (90000 - 4800 - newest.frame as i64).abs() <= 1,
        "{newest:?}"
    );
    // Halfway through its attack.
    assert!((first.level - 0.5).abs() < 1e-3);
    let amp = view.envelopes[0];
    assert_eq!(amp.stage, Stage::Attack);
    assert!((amp.way - 0.5).abs() < 0.01 && (amp.level - 0.5).abs() < 0.01);
    assert_eq!(view.voices[2..], [None; 14]);
    player.play(2400, &[off(0, 60), off(0, 72)]);
    let view = player.controls.sampler_shown().unwrap();
    assert_eq!(view.envelopes[0].stage, Stage::Release);
    player.play(24000, &[]);
    let view = player.controls.sampler_shown().unwrap();
    assert_eq!((view.count, view.voices), (0, [None; 16]));
}

#[test]
fn nobody_looks_nothing_is_written() {
    let mut player = Player::new(&[], vec![part()]);
    player.play(2400, &[on(0, 60)]);
    assert_eq!(player.controls.sampler_shown(), None);
    player.play(512, &[]);
    assert!(player.controls.sampler_shown().is_some());
    // After a second nobody looks any more, and what is old goes.
    player.play(96000, &[]);
    assert_eq!(player.controls.sampler_shown(), None);
}

/// So a window can draw both with one function. Random has no shape of its own.
#[test]
fn the_shapes_are_those_of_the_wave_synth() {
    let names = |instrument: Instrument, id| {
        let shapes = instrument.parameter(id).unwrap().items().unwrap();
        shapes.iter().take(5).copied().collect::<Vec<_>>()
    };
    let shapes = names(Instrument::Sampler, 2060);
    assert_eq!(shapes, names(Instrument::WaveSynth, 4400));
    for (shape, name) in shapes.iter().enumerate() {
        // One turn in eight seconds, and one amount, or it stands still.
        let knobs = [(2060, shape as f64), (2061, 0.125), (7000, 1.)];
        let mut player = Player::new(&knobs, vec![tone(431., 384_000, 0.1)]);
        player.controls.sampler_shown();
        player.play(8192, &[on(0, 60)]);
        for part in 1..46 {
            let shown = player.controls.sampler_shown().unwrap().lfos[0];
            let phase = f64::from(part * 8192) / 384_000.;
            let wanted = 2. * lfo_value(shape, &Points::default(), phase, 0.) - 1.;
            // It takes 20 ms to follow a jump, and no part ends there.
            assert!(
                (f64::from(shown) - wanted).abs() < 0.02,
                "{name} {phase}: {shown} {wanted}"
            );
            player.play(8192, &[]);
        }
    }
}
