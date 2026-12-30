//! What LFOs, the third envelope, chance and the player do to a voice.

use super::*;

/// How much louder each frame of [`ramp`] is than the one before.
const RISE: f64 = 4e-6;

/// It says how far it has been read.
fn ramp(key: u8) -> Sample {
    let mut zone = sample(1, 240000, |i| i as f64 * RISE);
    zone.0.zone.root = key;
    zone
}
fn steady(key: u8) -> Sample {
    let mut zone = sample(1, 240000, |_| 0.5);
    zone.0.zone.root = key;
    zone
}

/// How many semitones it plays above its root, around this frame.
fn pitch(x: &[f64], at: usize) -> f64 {
    12. * ((x[at + 96] - x[at - 96]) / (192. * RISE)).log2()
}

/// All sources say something that stays: what each says, by its number.
fn sources() -> [(usize, f64); 7] {
    [
        (0, 1.),
        (1, 1.),
        (3, 1.),
        (4, -0.5),
        (5, 0.6),
        (6, 1.),
        (7, 1.),
    ]
}
const KEY: u8 = 96;
/// Two square LFOs that stand still at their top, and an envelope that stays there.
const STILL: [(u16, f64); 6] = [
    (2060, 4.),
    (2061, 0.),
    (2070, 4.),
    (2071, 0.),
    (2057, 100.),
    (2005, 0.),
];

/// Plays the note that all sources know.
fn sound(knobs: &[(u16, f64)], zone: Sample, frames: usize) -> [Vec<f64>; 2] {
    let knobs = [&STILL[..], knobs].concat();
    let note = event(0, KEY, On { velocity: 0.5 });
    let events = [control(0, 1, 1.), event(0, 0, Pressure(1.)), note];
    let sides = Player::new(&knobs, vec![zone]).play(frames, &events);
    sides.map(|side| side.into_iter().map(f64::from).collect())
}

/// Those of a target that are there, with what they do at half of their way.
fn amounts(target: u16) -> Vec<(u16, f64, f64)> {
    let known = |id| Instrument::Sampler.parameter(id);
    let all = sources().into_iter().filter_map(|(source, says)| {
        let id = 7000 + 10 * source as u16 + target;
        Some((id, known(id)?.from_unit(0.75), says))
    });
    all.collect()
}

#[test]
fn each_amount_to_pitch_and_start_reaches_its_number() {
    // Without the vibrato of the wheel.
    let no_vibrato = (2049, 0.);
    let all = amounts(0);
    assert_eq!(all.len(), 6);
    for (id, amount, says) in all {
        let [x, _] = sound(&[no_vibrato, (id, amount)], ramp(KEY), 12000);
        let pitch = pitch(&x, 2000);
        assert!((pitch - amount * says).abs() < 0.02, "{id}: {pitch:.3}");
    }
    let all = amounts(4);
    assert_eq!(all.len(), 4);
    for (id, amount, says) in all {
        let [x, _] = sound(&[no_vibrato, (2047, 30.), (id, amount)], ramp(KEY), 1000);
        let start = (x[500] / RISE - 500.) / 2400.;
        let wanted = (30. + amount * says).clamp(0., 100.);
        assert!(
            (start - wanted).abs() < 0.01,
            "{id}: {start:.2} %, not {wanted}"
        );
    }
}

#[test]
fn each_amount_to_level_takes_away_and_to_pan_moves() {
    let all = amounts(2);
    assert_eq!(all.len(), 7);
    for (id, amount, says) in all {
        for amount in [amount, -amount] {
            let [x, _] = sound(&[(id, amount)], steady(KEY), 12000);
            let up = match id {
                7042 => 0.5,
                7052 => 96. / 127.,
                _ => says,
            };
            let wanted = -amount.abs() * if amount > 0. { 1. - up } else { up };
            let level = db(x[11000] / 0.5);
            assert!(
                (level - wanted).abs() < 0.01,
                "{id}, {amount}: {level:.2} dB"
            );
        }
    }
    let all = amounts(3);
    assert_eq!(all.len(), 4);
    for (id, amount, says) in all {
        let [left, right] = sound(&[(id, amount)], steady(KEY), 12000);
        let wanted = amount * says * 0.01;
        assert!((left[11000] - 0.5 * (1. - wanted)).abs() < 1e-4, "{id}");
        assert!((right[11000] - 0.5).abs() < 1e-6, "{id}");
    }
}

#[test]
fn each_amount_to_cutoff_moves_it_as_far_as_the_knob_would() {
    let filter = |cutoff, more: (u16, f64)| {
        let knobs = [(2000, 0.), (2001, cutoff), (2003, 0.), (2004, 0.), more];
        let mut zone = tone(1000., 96000, 0.5);
        zone.0.zone.root = KEY;
        let [x, _] = sound(&knobs, zone, 24000);
        db(fit(&x[12000..], 1000., RATE).0)
    };
    let all = amounts(1);
    assert_eq!(all.len(), 6);
    for (id, _, says) in all {
        // It is an octave.
        let moved = filter(800., (id, 12. / says));
        let wanted = filter(1600., (id, 0.));
        assert!(
            (moved - wanted).abs() < 0.01,
            "{id}: {moved:.2}, {wanted:.2} dB"
        );
    }
}

#[test]
fn nothing_makes_a_sound_louder_than_its_knob() {
    let level = |id| (7000..7080).contains(&id) && id % 10 == 2;
    let all = Instrument::Sampler.parameters().iter();
    let ids: Vec<_> = all.map(|knob| knob.id).filter(|id| level(*id)).collect();
    assert_eq!(ids.len(), 8);
    for id in ids {
        for amount in [-24., 24.] {
            for (shape, velocity) in [(0., 1.), (4., 0.2), (5., 0.7)] {
                let knobs = [(2060, shape), (2070, shape), (2005, 0.), (id, amount)];
                let mut player = Player::new(&knobs, vec![steady(60)]);
                let note = event(100, 60, On { velocity });
                let x = player.left(48000, &[note, control(20000, 1, 1.)]);
                assert!(peak(&x) <= 0.5 * (1. + 1e-6), "{id}, {amount}, {shape}");
            }
        }
    }
}

#[test]
fn an_lfo_begins_with_the_note_or_lies_on_the_song() {
    // 12 semitones at 2 Hz: up after an eighth of a second, and down after three.
    let knobs = |mode| [(7000, 12.), (2064, mode)];
    let checked = |mode, start: usize| {
        let mut player = Player::new(&knobs(mode), vec![ramp(60)]);
        player.frame = start;
        let x = player.left(48000, &[on(0, 60)]);
        [pitch(&x, 6000), pitch(&x, 18000)]
    };
    // Its way through the smoothing is 6 ms late.
    let near = |[up, down]: [f64; 2], wanted: f64| {
        assert!(
            (up - wanted).abs() < 0.4 && (down + wanted).abs() < 0.4,
            "{up}, {down}"
        );
    };
    for start in [0, 12000, 7777] {
        near(checked(1., start), 12.);
    }
    near(checked(0., 0), 12.);
    near(checked(0., 24000), 12.);
    // Half of a cycle later.
    near(checked(0., 12000), -12.);
}

#[test]
fn a_synced_lfo_follows_the_tempo_and_once_ends() {
    // 1/8 is a quarter of a second at 120 BPM.
    let knobs = [(7000, 12.), (2062, 1.), (2063, 10.)];
    let x = play(&knobs, vec![ramp(60)], 48000, &[on(0, 60)]);
    for (at, wanted) in [(3000, 12.), (9000, -12.), (15000, 12.)] {
        assert!(
            (pitch(&x, at) - wanted).abs() < 0.8,
            "{at}: {:.2}",
            pitch(&x, at)
        );
    }
    let once = [knobs[0], knobs[1], knobs[2], (2064, 2.), (2060, 2.)];
    let x = play(&once, vec![ramp(60)], 48000, &[on(0, 60)]);
    assert!((pitch(&x, 6300)).abs() < 0.8, "{:.2}", pitch(&x, 6300));
    for at in [13500, 30000, 40000] {
        assert!(
            (pitch(&x, at) - 12.).abs() < 0.02,
            "{at}: {:.2}",
            pitch(&x, at)
        );
    }
}

#[test]
fn fade_in_brings_an_lfo() {
    let still = [(2060, 4.), (2061, 0.), (7000, 12.), (2065, 500.)];
    let x = play(&still, vec![ramp(60)], 48000, &[on(0, 60)]);
    for (at, wanted) in [(6000, 3.), (12000, 6.), (30000, 12.)] {
        assert!(
            (pitch(&x, at) - wanted).abs() < 0.05,
            "{at}: {:.2}",
            pitch(&x, at)
        );
    }
}

#[test]
fn a_square_to_level_does_not_click() {
    let knobs = [(2060, 4.), (2061, 5.), (7002, 24.)];
    let x = play(&knobs, vec![tone(60., 96000, 0.7)], 48000, &[on(0, 60)]);
    let click = click(&x, 1000, RATE);
    assert!(click <= -50., "{click:.1} dB");
}

#[test]
fn chance_is_the_same_at_the_same_place() {
    let knobs = [(7020, 12.), (7022, 24.), (7023, 100.)];
    let hit = |start: usize| {
        let mut player = Player::new(&knobs, vec![ramp(60)]);
        player.frame = start;
        player.play(4000, &[on(0, 60)])
    };
    // Sixteenth notes.
    let hits: Vec<_> = (0..32).map(|i| hit(6000 * i)).collect();
    assert!(hits.iter().enumerate().all(|(i, x)| hit(6000 * i) == *x));
    let alike = (0..32).flat_map(|a| (0..a).map(move |b| (a, b)));
    assert!(alike.into_iter().all(|(a, b)| hits[a] != hits[b]));
}

#[test]
fn the_third_envelope_has_its_own_times() {
    let knobs = [
        (7030, 24.),
        (2055, 100.),
        (2056, 200.),
        (2057, 50.),
        (2058, 50.),
        (2009, 6000.),
    ];
    let x = play(&knobs, vec![ramp(60)], 48000, &[on(0, 60), off(24000, 60)]);
    for (at, wanted) in [(2400, 12.), (4800, 23.7), (20000, 12.)] {
        assert!(
            (pitch(&x, at) - wanted).abs() < 0.4,
            "{at}: {:.2}",
            pitch(&x, at)
        );
    }
}

#[test]
fn a_new_note_hears_the_start_settings_of_its_frame() {
    let mut held = steady(60);
    held.0.zone.keys = (60, 60);
    held.0.zone.pan = -1.;
    let mut next = ramp(64);
    next.0.id = ZoneId::from_raw(2);
    next.0.zone.keys = (64, 64);
    next.0.zone.pan = 1.;
    let render = |block, shape, amount, change, strike| {
        let knobs = [
            (2047, 50.),
            (2060, shape),
            (2064, 1.),
            (7004, amount),
            (2074, 0.),
            (7012, 12.),
        ];
        let mut player = Player::new(&knobs, vec![held.clone(), next.clone()]);
        player.block = block;
        let mut events = vec![on(0, 60)];
        events.extend(change);
        if strike {
            events.push(on(100, 64));
        }
        player.play(1024, &events)
    };
    for block in [1, 64, 512] {
        for (shape, amount, change) in [
            (2., 40., turn(100, 2060, 3.)),
            (3., 0., turn(100, 7004, 40.)),
        ] {
            let [left, right] = render(block, shape, amount, Some(change), true);
            let [held_alone, _] = render(block, shape, amount, Some(change), false);
            let [_, preset] = render(block, 3., 40., None, true);
            assert_eq!(right[150..], preset[150..], "{block}, {shape}, {amount}");
            assert_eq!(left, held_alone, "{block}, {shape}, {amount}");
        }
    }
}
