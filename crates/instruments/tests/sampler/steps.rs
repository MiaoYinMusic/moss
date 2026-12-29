//! It works in steps, and nobody hears them.

use super::*;

fn phrase() -> Vec<NoteEvent> {
    let bend = |frame, value| event(frame, 0, PitchBend(value));
    vec![
        on(0, 60),
        turn(130, 2001, 700.),
        on(333, 67),
        bend(1100, 0.7),
        turn(1500, 2014, -20.),
        on(2001, 55),
        control(2100, 64, 1.),
        off(2500, 60),
        on(2900, 72),
        on(2900, 76),
        off(3100, 72),
        bend(3500, -0.2),
        control(5003, 64, 0.),
        turn(5050, 2000, 2.),
        off(6000, 67),
        turn(6500, 2014, 0.),
        control(8000, 123, 0.),
    ]
}

/// A looped tone, a second layer that runs backwards, and three slices.
fn kit() -> Vec<Sample> {
    let mut one = tone(431., 9000, 0.5);
    one.0.zone.sustain = Some((1000, 4021));
    one.0.zone.crossfade = 777;
    let grains = noise(9000, 7);
    let mut two = sample(2, 9000, |i| grains[i]);
    two.0.zone.reverse = true;
    two.0.zone.sustain = Some((3000, 3021));
    two.0.zone.pan = 0.4;
    two.0.zone.velocities = (90, 127);
    two.0.zone.start = 100;
    let mut three = one.clone();
    three.0.id = ZoneId::from_raw(3);
    three.0.bounce = true;
    three.0.zone.crossfade = 0;
    three.0.zone.keys = (62, 70);
    three.0.zone.choke = 2;
    // The first two take turns.
    let mut four = tone(619., 5000, 0.5);
    four.0.id = ZoneId::from_raw(4);
    four.0.turn_of = Some(one.0.id);
    vec![one, two, three, four]
}

#[test]
fn blocks_of_any_size_give_the_same_bits() {
    let knobs: [&[(u16, f64)]; 7] = [
        &[],
        &[(2000, 0.), (2003, 40.), (2008, 40.), (2007, 60.)],
        &[(2040, 2.), (2015, 2.), (2000, 1.)],
        &[(2015, 3.), (2009, 9.), (2006, 33.)],
        &[(2052, 21000.), (2053, 7.5), (2048, 30.)],
        &[(2041, 2.), (2042, 80.), (2050, 1.), (2000, 0.), (2051, 9.)],
        &[
            (7000, 3.),
            (7011, 9.),
            (7023, 50.),
            (7002, 9.),
            (2064, 0.),
            (2072, 1.),
            (2060, 5.),
        ],
    ];
    for (number, knobs) in knobs.into_iter().enumerate() {
        for rate in [44100., 48000., 192000.] {
            let sound = |block| {
                let mut player = Player::at(rate, knobs, kit());
                player.block = block;
                // The song starts in the middle of a step.
                player.frame = 77;
                player.play(12000, &phrase())
            };
            let one = sound(1);
            assert!(one[0].iter().any(|x| x.abs() > 0.05));
            for block in [64, 441, 512] {
                assert!(sound(block) == one, "{number}, {rate} Hz, {block}");
            }
        }
    }
}

#[test]
fn the_same_start_gives_the_same_sound_after_anything() {
    let knobs = [(2000, 0.), (2003, 40.)];
    let mut player = Player::new(&knobs, kit());
    let first = player.play(9000, &phrase()[..8]);
    player.device.silence();
    // Now it stands somewhere in a step.
    player.playing = false;
    player.play(1234, &[]);
    player.playing = true;
    player.frame = 0;
    for knob in Instrument::Sampler.parameters() {
        let set = knobs.iter().find(|(id, _)| *id == knob.id);
        player
            .controls
            .set(knob.id, set.map_or(knob.default, |it| it.1));
    }
    assert!(player.play(9000, &phrase()[..8]) == first);
}

#[test]
fn a_knob_that_jumps_does_not_click() {
    // Each comes from one end and goes to the other, with 60 Hz at 0.7.
    let open: &[(u16, f64)] = &[(2000, 0.), (2001, 20080.), (2003, 0.)];
    let closed: &[(u16, f64)] = &[(2000, 0.), (2001, 20.), (2003, 0.)];
    let cases: [(&str, Knobs, u16, f64); 4] = [
        ("Level down", &[(2014, 0.)], 2014, -60.),
        ("Level up", &[(2014, -60.)], 2014, 0.),
        ("Cutoff down", open, 2001, 20.),
        ("Cutoff up", closed, 2001, 20080.),
    ];
    for (name, knobs, id, to) in cases {
        for rate in [48000., 192000.] {
            let mut player = Player::at(rate, knobs, vec![tone(60., 96000, 0.7)]);
            let x = player.left(rate as usize, &[on(0, 60), turn(20123, id, to)]);
            let click = click(&x, 20000, rate);
            assert!(click <= -60., "{name} at {rate} Hz: {click:.1} dB");
        }
    }
}

#[test]
fn a_knob_arrives_and_counts_for_the_note_of_its_frame() {
    let steady = || sample(1, 48000, |_| 0.5);
    // It jumps when nothing sounds, also in front of a note in the same frame.
    let x = play(
        &[],
        vec![steady()],
        4000,
        &[on(1000, 60), turn(1000, 2014, -20.)],
    );
    assert!(x[..1000].iter().all(|x| *x == 0.));
    assert!(x[1000..].iter().all(|x| (x - 0.05).abs() < 1e-7));
    // Else it is there after some 20 ms and stays to the last bit.
    let x = play(
        &[],
        vec![steady()],
        6000,
        &[on(0, 60), turn(1000, 2014, -20.)],
    );
    assert!((x[1960] - 0.05).abs() < 0.01, "{}", x[1960]);
    let last = x[5999];
    assert!(x[5000..].iter().all(|x| *x == last) && (last - 0.05).abs() < 1e-7);
}
