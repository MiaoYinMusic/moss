//! The filter and the drive.

use super::*;
use moss_instruments::sampler::{filter_response, velocity_gain};

const LOW: (u16, f64) = (2000, 0.);
const NO_ENVELOPE: (u16, f64) = (2003, 0.);

/// The tones that `x` consists of, played once with these knobs and once without.
fn gain(knobs: &[(u16, f64)], hz: f64, rate: f64) -> f64 {
    let level = |knobs: &[(u16, f64)]| {
        let zone = sample(1, 96000, |i| 0.25 * wave(hz, i));
        let x = Player::at(rate, knobs, vec![zone]).left(24000, &[on(0, 60)]);
        fit(&x[12000..], hz, rate).0
    };
    db(level(knobs) / level(&[]))
}

/// What a filter of two poles does before anybody samples it.
fn analog(cutoff: f64, resonance: f64, hz: f64) -> f64 {
    let (way, damping) = (hz / cutoff, 1.65 - 0.0155 * resonance);
    -10. * ((1. - way * way).powi(2) + (damping * way).powi(2)).log10()
}

#[test]
fn cutoff_is_right_at_every_rate() {
    for rate in [44100., 48000., 192000.] {
        for hz in [500., 980., 1020., 2000.] {
            let gain = gain(&[LOW, NO_ENVELOPE, (2001, 1000.), (2002, 100.)], hz, rate);
            let wanted = analog(1000., 100., hz);
            assert!(
                (gain - wanted).abs() < 0.3,
                "{hz} Hz at {rate}: {gain:.2}, {wanted:.2}"
            );
        }
        let gain = gain(&[LOW, NO_ENVELOPE, (2001, 16000.)], 8000., rate);
        let wanted = analog(16000., 15., 8000.);
        assert!(
            (gain - wanted).abs() < 0.5,
            "{rate}: {gain:.2}, {wanted:.2}"
        );
    }
}

#[test]
fn a_slope_has_12_or_24_db() {
    for (slope, wanted) in [(0., 12.), (1., 24.)] {
        for (kind, near, far) in [(0., 4000., 8000.), (2., 125., 62.5)] {
            let knobs = [(2000, kind), NO_ENVELOPE, (2001, 700.), (2050, slope)];
            let fall = gain(&knobs, near, RATE) - gain(&knobs, far, RATE);
            assert!((fall - wanted).abs() < 1., "{slope}, {kind}: {fall:.1} dB");
        }
    }
}

#[test]
fn the_picture_is_the_filter() {
    for pass in 0..4 {
        for slope in 0..2 {
            let knobs = [
                (2000, pass as f64),
                NO_ENVELOPE,
                (2001, 3000.),
                (2002, 70.),
                (2050, slope as f64),
            ];
            for hz in [300., 2500., 3000., 5000., 15000.] {
                let drawn = filter_response(pass, slope, 3000., 70., hz);
                let plays = gain(&knobs, hz, RATE);
                assert!(
                    (plays - drawn).abs() < 0.1,
                    "{pass}, {slope}, {hz}: {plays}, {drawn}"
                );
            }
        }
    }
}

#[test]
fn drive_does_not_fold() {
    let x = play(
        &[(2051, 12.)],
        vec![tone(3100., 96000, 1.)],
        80000,
        &[on(0, 60)],
    );
    let wrong = wrong_tones(&x[12000..][..65536], 3100., RATE);
    assert!(wrong <= -80., "{wrong:.1} dB");
}

/// As loud as people hear it, in LUFS.
fn loudness(x: &[f64]) -> f64 {
    let mut y = x.to_vec();
    for ([b0, b1, b2], [a1, a2]) in [
        (
            [1.53512485958697, -2.69169618940638, 1.19839281085285],
            [-1.69065929318241, 0.73248077421585],
        ),
        ([1., -2., 1.], [-1.99004745483398, 0.99007225036621]),
    ] {
        let (mut z1, mut z2) = (0., 0.);
        for v in &mut y {
            let out = b0 * *v + z1;
            z1 = b1 * *v - a1 * out + z2;
            z2 = b2 * *v - a2 * out;
            *v = out;
        }
    }
    // Both sides are the same.
    -0.691 + 10. * (2. * rms(&y).powi(2)).log10()
}

/// Noise that is as loud in each octave.
fn pink(frames: usize) -> Vec<f64> {
    let mut lows = [0.; 3];
    let parts = [
        (0.99765, 0.0990460),
        (0.96300, 0.2965164),
        (0.57000, 1.0526913),
    ];
    let white = noise(frames, 11).into_iter().map(|x| {
        for (low, (keep, add)) in lows.iter_mut().zip(parts) {
            *low = keep * *low + add * x;
        }
        lows.iter().sum::<f64>() + 0.1848 * x
    });
    white.collect()
}

/// A little of it must not take anything away, and the most of it no treble.
#[test]
fn drive_leaves_the_top_of_a_quiet_sound() {
    for rate in [44100., 48000., 96000., 192000.] {
        for drive in [0.25, 0.5, 0.75, 1., 1.3, 3., 6., 12.] {
            let level = |hz: f64| {
                let zone = vec![sample(1, 48000, |i| 0.001 * wave(hz, i))];
                let x = Player::at(rate, &[(2051, drive)], zone).left(16000, &[on(0, 60)]);
                fit(&x[8000..], hz, rate).0
            };
            let middle = level(1000.);
            for hz in [5000., 10000., 14000., 16000.] {
                let change = db(level(hz) / middle);
                let most = if drive < 5. { 0.15 } else { 1.2 };
                assert!(
                    change.abs() < most,
                    "{rate}, {drive} dB, {hz} Hz: {change:.2}"
                );
            }
        }
    }
}

/// Samples as people have them, close to full scale, and a quiet noise. A quiet copy of each has
/// to keep its loudness, too, and a zone that is turned up.
#[test]
fn drive_stays_as_loud() {
    let whole = |samples: Vec<Sample>| {
        let (sound, data) = samples.into_iter().next().unwrap();
        let most = data.iter().fold(0f32, |most, x| most.max(x.abs()));
        let data = data.iter().map(|x| x * 0.89 / most).collect::<Vec<_>>();
        let zone = Zone::new(sound.zone.file, data.len() as u64 / 2);
        (Sound::new(sound.id, zone), data.into())
    };
    let quiet = |wanted: f64| {
        let pink = pink(96000);
        let level = 10f64.powf((wanted - loudness(&pink)) / 20.);
        sample(1, 96000, |i| level * pink[i])
    };
    let materials: [(&str, Sample); 8] = [
        ("low drum", whole(music::low_drum())),
        ("drum loop", whole(music::drum_loop(94., 1.6))),
        ("snare", whole(music::snares(1))),
        ("bass", whole(music::string_bass())),
        ("voice", whole(music::voice(1.))),
        ("strings", whole(music::strings())),
        ("noise at -14", quiet(-14.)),
        ("noise at -18", quiet(-18.)),
    ];
    let mut wrong = vec![];
    for (way, file, zone) in [
        ("", 1., 0.),
        (", quiet", 0.126, 0.),
        (", turned up", 0.126, 18.),
    ] {
        for drive in [3., 6., 12., 18., 24.] {
            let mut all = 0.;
            for (name, (sound, data)) in &materials {
                let data: Vec<_> = data.iter().map(|x| x * file).collect();
                let mut sound = *sound;
                sound.zone.gain_db = zone;
                let zone: Sample = (sound, data.into());
                let of = |drive| {
                    let mut player = Player::new(&[(2051, drive), (2040, 1.)], vec![zone.clone()]);
                    music::programme(&player.play(96000, &[on(0, 60)]))
                };
                let change = of(drive) - of(0.);
                println!("{drive} dB, {name}{way}: {change:+.2} LU");
                let most = match drive {
                    ..=12. => 1.5,
                    ..=18. => 2.,
                    _ => 3.,
                };
                if change.abs() > most {
                    wrong.push(format!("{name}{way}, {drive} dB: {change:+.1}"));
                }
                all += change / materials.len() as f64;
            }
            println!("{drive} dB, all{way}: {all:+.2} LU");
            if all.abs() > 1. {
                wrong.push(format!("all{way}, {drive} dB: {all:+.1}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A soft layer hardly touches the clip and a hard one does, so each gets back what it loses.
#[test]
fn drive_keeps_the_balance_of_two_layers() {
    let layer = |id, level, velocities| {
        let mut layer = sample(id, 48000, |i| level * wave(220., i));
        layer.0.zone.velocities = velocities;
        layer
    };
    let layers = vec![layer(1, 0.1, (1, 80)), layer(2, 0.9, (81, 127))];
    for drive in [0., 3., 6., 12., 24.] {
        // Velocity itself changes nothing.
        let knobs = [(2051, drive), (2005, 0.)];
        let level = |velocity: f32| {
            let velocity = velocity / 127.;
            let note = event(0, 60, On { velocity });
            let x = Player::new(&knobs, layers.clone()).left(48000, &[note]);
            db(rms(&x[4800..38400]))
        };
        let apart = level(110.) - level(40.);
        println!("{drive} dB: the layers are {apart:.2} dB apart");
        assert!((apart - 19.08).abs() < 0.5, "{drive} dB: {apart:.2}");
    }
}

/// The second slice gets much louder later, so Drive gives back more there.
#[test]
fn drive_goes_from_slice_to_slice_without_a_click() {
    let file = sample(1, 96000, |i| {
        let way = (i.saturating_sub(48000) as f64 / 9600.).min(1.);
        (0.1 + 0.8 * way * way * (3. - 2. * way)) * wave(60., i)
    });
    let slices = [0, 1].map(|n: u8| {
        let mut slice = file.clone();
        slice.0.id = ZoneId::from_raw(100 + u128::from(n));
        let zone = &mut slice.0.zone;
        (zone.start, zone.end) = (48000 * u64::from(n), 48000 * u64::from(n + 1));
        zone.root = 36 + n;
        zone.keys = (zone.root, zone.root);
        slice
    });
    for drive in [6., 12., 24.] {
        let knobs = [(2051, drive), (2040, 2.)];
        let x = play(&knobs, slices.to_vec(), 60000, &[on(0, 36), on(48000, 37)]);
        let click = click(&x[..49000], 47000, RATE);
        println!("{drive} dB: {click:.1} dB");
        assert!(click <= -58., "{drive} dB: {click:.1} dB");
        // Later it is as loud as if there were no other slice of the file.
        let alone = play(&knobs, slices[1..].to_vec(), 12000, &[on(0, 37)]);
        let [x, alone] = [&x[57600..59200], &alone[9600..11200]].map(|x| db(rms(x)));
        assert!((x - alone).abs() < 0.1, "{drive} dB: {x:.2}, {alone:.2}");
    }
}

#[test]
fn drive_adds_no_constant_part_and_no_thump() {
    // A wave that is not the same upside down.
    let half = |i| 0.8 * wave(60., i).max(0.) - 0.8 / std::f64::consts::PI;
    let x = play(
        &[(2051, 12.)],
        vec![sample(1, 96000, half)],
        72000,
        &[on(0, 60)],
    );
    // 30 cycles.
    let constant = x[48000..].iter().sum::<f64>() / 24000.;
    assert!(db(constant.abs()) < -60., "{:.0} dB", db(constant.abs()));

    let sub = |i: usize| 0.9 * wave(45., i);
    let x = play(
        &[(2051, 12.)],
        vec![sample(1, 96000, sub)],
        24000,
        &[on(0, 60)],
    );
    let gain = 10f64.powf(0.6);
    let hard = gain - 1. / gain;
    let clip = |x: f64| x / (1. + (hard * x).powi(2)).sqrt();
    let rms = |of: &dyn Fn(usize) -> f64| {
        let power = (0..96000).map(|i| of(i).powi(2)).sum::<f64>();
        (power / 96000.).sqrt()
    };
    let level = rms(&sub) / rms(&|i| clip(sub(i)));
    let wanted: Vec<_> = (0..240).map(|i| level * clip(sub(i))).collect();
    let more = db(peak(&x[..240]) / peak(&wanted));
    assert!(more <= 1.5, "{more:.1} dB");
}

#[test]
fn a_voice_changes_its_path_without_a_click() {
    let filter: &[(u16, f64)] = &[LOW, NO_ENVELOPE, (2001, 12000.)];
    let cases: [(&str, Knobs, u16, f64); 6] = [
        ("filter comes", &filter[1..], 2000, 0.),
        ("filter goes", filter, 2000, 3.),
        ("another filter", filter, 2000, 2.),
        ("steeper", filter, 2050, 1.),
        ("drive comes", &[], 2051, 6.),
        ("drive goes", &[(2051, 6.)], 2051, 0.),
    ];
    for (name, knobs, id, to) in cases {
        for frame in [20000, 20123, 20321] {
            let zone = vec![tone(60., 96000, 0.7)];
            let x = play(knobs, zone, 48000, &[on(0, 60), turn(frame, id, to)]);
            let click = click(&x, 19900, RATE);
            assert!(click <= -58., "{name}: {click:.1} dB");
        }
    }
}

#[test]
fn nothing_is_left_for_the_next_note() {
    let knobs = [LOW, (2050, 1.), (2002, 90.), (2051, 18.), (2009, 10.)];
    let mut player = Player::new(&knobs, vec![tone(100., 96000, 0.8)]);
    let note = [on(0, 60), off(9600, 60)];
    let first = player.play(64 * 1500, &note);
    for side in &first {
        assert!(peak(&side.iter().map(|x| f64::from(*x)).collect::<Vec<_>>()) > 0.1);
        assert!(side[48000..].iter().all(|x| *x == 0.));
    }
    assert!(player.play(64 * 1500, &note) == first);
}

#[test]
fn a_softer_note_is_as_much_quieter_as_its_line() {
    let heard = |amount, velocity| {
        let note = event(0, 60, On { velocity });
        play(
            &[(2005, amount)],
            vec![tone(431., 9000, 0.5)],
            9000,
            &[note],
        )
    };
    for amount in [0., 65., 100.] {
        let hard = heard(amount, 1.);
        for velocity in [0.1, 0.5, 0.9] {
            let gain = velocity_gain(velocity.into(), amount);
            let soft = heard(amount, velocity);
            let is_near = |(soft, hard): (&f64, &f64)| (soft - gain * hard).abs() < 1e-6;
            assert!(soft.iter().zip(&hard).all(is_near), "{amount} {velocity}");
        }
    }
    assert_eq!(
        [0., 100.].map(|amount| velocity_gain(0.25, amount)),
        [1., 0.25]
    );
}
