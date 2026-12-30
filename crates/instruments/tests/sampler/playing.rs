//! What a player does with keys, wheels and the pedal.

use super::*;

/// How much louder each frame of [`ramp`] is than the one before.
const RISE: f64 = 4e-6;

/// It says how far it has been read.
fn ramp(id: u8) -> Sample {
    sample(id, 240000, |i| i as f64 * RISE)
}

/// How many semitones it plays above its root, around this frame.
fn pitch(x: &[f64], at: usize) -> f64 {
    let speed = (x[at + 480] - x[at - 480]) / (960. * RISE);
    12. * speed.log2()
}

fn assert_pitch(x: &[f64], at: usize, wanted: f64) {
    let pitch = pitch(x, at);
    assert!(
        (pitch - wanted).abs() < 0.05,
        "{at}: {pitch:.3}, not {wanted}"
    );
}

/// Two zones with a border below key 60.
fn two() -> Vec<Sample> {
    let [mut low, mut high] = [ramp(1), ramp(2)];
    low.0.zone.keys = (0, 59);
    (low.0.zone.root, high.0.zone.root) = (48, 72);
    high.0.zone.keys = (60, 127);
    vec![low, high]
}

const CLASSIC: (u16, f64) = (2040, 0.);
const SLICE: (u16, f64) = (2040, 2.);
const MONO: (u16, f64) = (2041, 1.);
const LEGATO: (u16, f64) = (2041, 2.);
const GLIDE: (u16, f64) = (2042, 200.);
const GATE: (u16, f64) = (2046, 1.);
const NO_RELEASE: (u16, f64) = (2009, 0.);

#[test]
fn a_glide_is_halfway_after_half_of_its_time() {
    for mode in [MONO, LEGATO] {
        let x = play(
            &[mode, GLIDE],
            vec![ramp(1)],
            48000,
            &[on(0, 48), on(9600, 60)],
        );
        assert_pitch(&x, 4800, -12.);
        assert_pitch(&x, 9600 + 4800, -6.);
        assert_pitch(&x, 9600 + 9600 + 600, 0.);
    }
}

#[test]
fn legato_goes_on_in_the_sample_and_mono_begins_anew() {
    let keys = [on(0, 48), on(9600, 60)];
    let x = play(&[LEGATO], vec![ramp(1)], 24000, &keys);
    assert!(x.windows(2).all(|x| x[1] >= x[0]));
    let x = play(&[MONO], vec![ramp(1)], 24000, &keys);
    assert!(x[10000] < x[9599] * 0.2);
}

#[test]
fn a_key_that_is_still_down_gets_the_sound_back() {
    let keys = [on(0, 60), on(9600, 67), off(19200, 67)];
    for mode in [MONO, LEGATO] {
        let x = play(&[mode], vec![ramp(1)], 48000, &keys);
        assert_pitch(&x, 14400, 7.);
        assert_pitch(&x, 24000, 0.);
        // It does not begin again.
        assert!(x[24000] > x[19200]);
    }
}

#[test]
fn a_mono_or_legato_press_returns_to_the_held_key_after_switching_to_poly() {
    let keys = [on(0, 48), on(9600, 72), off(19200, 72)];
    for mode in [MONO, LEGATO] {
        let expected = play(&[mode], two(), 28800, &keys);
        let events = [keys[0], keys[1], turn(14400, 2041, 0.), keys[2]];
        let x = play(&[mode], two(), 28800, &events);
        assert!(x[20000..] == expected[20000..], "{mode:?}");
    }
}

#[test]
fn a_poly_press_does_not_restrike_a_held_key_after_switching_to_mono_or_legato() {
    let keys = [on(0, 48), on(9600, 72), off(19200, 72)];
    let expected = play(&[], two(), 28800, &keys);
    for (id, mode) in [MONO, LEGATO] {
        let events = [keys[0], keys[1], turn(14400, id, mode), keys[2]];
        let x = play(&[], two(), 28800, &events);
        assert!(x[20000..] == expected[20000..], "{mode}");
    }
}

#[test]
fn legato_over_two_zones_changes_the_sample() {
    let keys = [on(0, 48), on(9600, 72), off(19200, 72)];
    let x = play(&[LEGATO, CLASSIC], two(), 48000, &keys);
    for (start, end) in [(0, 9600), (9600, 19200), (19200, 28800)] {
        let place = x[end - 1] / RISE;
        let wanted = (end - 1 - start) as f64;
        assert!((place - wanted).abs() < 1., "{start}: {place}");
    }
}

#[test]
fn a_hit_does_not_come_again_when_another_one_ends() {
    let keys = [on(0, 48), on(9600, 72), off(19200, 72)];
    let x = play(&[MONO, SLICE, GATE, NO_RELEASE], two(), 48000, &keys);
    assert!(x[19000] > 0.03);
    assert!(peak(&x[19200 + 300..]) == 0.);
}

#[test]
fn one_shot_and_slice_listen_to_a_key_only_with_gate() {
    let keys = [on(0, 60), off(9600, 60)];
    for mode in [1., 2.] {
        let knobs = [(2040, mode), NO_RELEASE];
        let x = play(&knobs, vec![ramp(1)], 24000, &keys);
        assert_pitch(&x, 20000, 0.);
        let x = play(&[knobs[0], knobs[1], GATE], vec![ramp(1)], 24000, &keys);
        assert!(x[9599] > 0.03 && peak(&x[9600 + 300..]) == 0.);
        let pedal = [control(0, 64, 1.), keys[0], keys[1], control(19200, 64, 0.)];
        let x = play(&[knobs[0], knobs[1], GATE], vec![ramp(1)], 24000, &pedal);
        assert!(x[19199] > 0.07 && peak(&x[19200 + 300..]) == 0.);
    }
}

#[test]
fn hold_and_decay_end_on_time() {
    let steady = || vec![sample(1, 96000, |_| 0.5)];
    let knobs = [(2054, 100.), (2007, 400.), (2008, 0.)];
    let x = play(&knobs, steady(), 48000, &[on(0, 60)]);
    assert!(x[..4800].iter().all(|x| *x == 0.5));
    assert!(x[4900] < 0.5);
    let end = x.iter().rposition(|x| *x != 0.).unwrap() as i64;
    assert!((end - (4800 + 19200)).abs() <= 48, "{end}");
    let x = play(&knobs[1..], steady(), 48000, &[on(0, 60)]);
    let end = x.iter().rposition(|x| *x != 0.).unwrap() as i64;
    assert!((end - 19200).abs() <= 48, "{end}");
}

#[test]
fn start_begins_in_the_file() {
    let file = noise(48000, 5);
    let zone = sample(1, 48000, |i| file[i]);
    let x = play(&[(2047, 37.)], vec![zone], 24000, &[on(0, 60)]);
    // It comes in half a millisecond.
    for i in 24..24000 {
        assert!(x[i] == f64::from(file[17760 + i] as f32), "{i}");
    }
}

#[test]
fn a_start_behind_a_loop_is_a_place_in_it() {
    let mut zone = ramp(1);
    zone.0.zone.sustain = Some((48000, 96000));
    // Frame 216000 is 168000 behind the start of the loop.
    let x = play(&[(2047, 90.)], vec![zone], 24000, &[on(0, 60)]);
    let place = x[1000] / RISE;
    assert!((place - (48000. + 24000. + 1000.)).abs() < 1., "{place}");
}

#[test]
fn one_shot_and_slice_start_behind_the_loop() {
    for mode in [1., 2.] {
        for bounce in [false, true] {
            for reverse in [false, true] {
                let mut zone = ramp(1);
                zone.0.zone.sustain = Some((48000, 96000));
                zone.0.zone.reverse = reverse;
                zone.0.bounce = bounce;
                let x = play(&[(2040, mode), (2047, 90.)], vec![zone], 2000, &[on(0, 60)]);
                let place = if reverse { 22999. } else { 217000. };
                assert!(
                    (x[1000] / RISE - place).abs() < 1.,
                    "{mode}, {bounce}, {reverse}"
                );
            }
        }
    }
}

#[test]
fn fixed_pitch_plays_the_file_on_every_key() {
    let root = play(&[(2045, 1.)], vec![ramp(1)], 9600, &[on(0, 60)]);
    for key in [24, 61, 100] {
        assert!(play(&[(2045, 1.)], vec![ramp(1)], 9600, &[on(0, key)]) == root);
    }
}

#[test]
fn the_wheels_and_tune_move_the_pitch() {
    let bend = |frame, value| event(frame, 0, PitchBend(value));
    let events = [bend(0, 1.), on(0, 60), bend(24000, -0.5)];
    let x = play(&[(2043, 12.), (2044, -7.)], vec![ramp(1)], 48000, &events);
    assert_pitch(&x, 4800, 5.);
    assert_pitch(&x, 40000, -13.);

    let wheel = [control(0, 1, 1.), on(0, 60)];
    let x = play(&[(2049, 100.)], vec![ramp(1)], 48000, &wheel);
    // 5.5 Hz: up after 2182 frames, and down after 6545.
    let pitch = |at: usize| 12. * ((x[at + 96] - x[at - 96]) / (192. * RISE)).log2();
    for (at, wanted) in [(2182, 1.), (4364, 0.), (6545, -1.)] {
        assert!((pitch(at) - wanted).abs() < 0.08, "{at}: {:.3}", pitch(at));
    }
}
