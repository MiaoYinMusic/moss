//! Sample Rate and Bits: how a sample gets old.

use super::*;

const RATE_KNOB: u16 = 2052;
const BITS: u16 = 2053;

/// The mean power between two frequencies.
fn band(power: &[f64], low: f64, high: f64) -> f64 {
    let bin = |hz: f64| (hz / RATE * power.len() as f64 * 2.) as usize;
    let bins = &power[bin(low)..bin(high)];
    bins.iter().sum::<f64>() / bins.len() as f64
}

/// The lower half of the spectrum.
fn heard(knobs: &[(u16, f64)], sample: Sample, key: u8) -> Vec<f64> {
    let x = play(knobs, vec![sample], 2000 + (1 << 16), &[on(0, key)]);
    let mut power = spectrum(&x[2000..]);
    power.truncate(1 << 15);
    power
}

#[test]
fn off_is_the_file() {
    let grains = noise(9000, 3);
    let x = play(
        &[(RATE_KNOB, 48000.), (BITS, 16.)],
        vec![sample(1, 9000, |i| grains[i])],
        9000,
        &[on(0, 60)],
    );
    // The start has an edge.
    for i in 100..8900 {
        assert_eq!(x[i], f64::from(grains[i] as f32), "{i}");
    }
}

#[test]
fn values_are_held_and_the_grain_moves_with_the_key() {
    // How many frames of the song a value lasts at 6 kHz.
    for (key, frames) in [(48, 16), (60, 8), (72, 4)] {
        let grains = noise(48000, 5);
        let sample = sample(1, 48000, |i| grains[i]);
        let x = play(&[(RATE_KNOB, 6000.)], vec![sample], 8000, &[on(0, key)]);
        let steps = x[1000..7000].windows(2).filter(|x| x[0] != x[1]).count();
        // Each step is rounded on both sides, so it takes up to two frames.
        let values = 6000 / frames;
        assert!((values..=2 * values + 2).contains(&steps), "{key}: {steps}");
    }
}

/// All that is neither the tone nor one of its mirrors at the rate of the values, in dB.
fn folded(rate: f64, semitones: u8, hz: f64) -> f64 {
    let speed = (f64::from(semitones) / 12.).exp2();
    let power = heard(&[(RATE_KNOB, rate)], tone(hz, 200000, 0.5), 60 + semitones);
    let width = 8. * RATE / (1 << 16) as f64;
    let [mut right, mut wrong] = [0.; 2];
    for (i, power) in power.iter().enumerate() {
        let at = i as f64 * RATE / (1 << 16) as f64;
        let is_near = |place: f64| (at - place.abs()).abs() < width;
        let is_right = (0..30).any(|k| {
            let middle = f64::from(k) * rate * speed;
            is_near(middle + hz * speed) || is_near(middle - hz * speed)
        });
        if at < 20000. {
            *(if is_right { &mut right } else { &mut wrong }) += power;
        }
    }
    10. * (wrong / right).log10()
}

#[test]
fn little_of_the_grain_folds() {
    let cases = [
        (12000., 0, 1000., -38.),
        (12000., 7, 1000., -38.),
        (26000., 1, 1000., -38.),
        (12000., 7, 4000., -22.),
        (18000., 3, 6000., -22.),
        (26000., 1, 5000., -22.),
        (32000., 3, 9000., -22.),
    ];
    for (rate, semitones, hz, most) in cases {
        let folded = folded(rate, semitones, hz);
        println!("{rate} Hz, +{semitones} st, {hz} Hz: {folded:.1} dB");
        assert!(folded < most, "{rate}, {semitones}, {hz}: {folded:.1}");
    }
}

#[test]
fn an_old_sample_stays_dull_on_higher_keys() {
    let grains = noise(200000, 11);
    for semitones in [0, 3, 5, 7] {
        let sample = sample(1, 200000, |i| grains[i]);
        let power = heard(&[(RATE_KNOB, 26000.)], sample, 60 + semitones);
        let top = 10. * (band(&power, 16000., 20000.) / band(&power, 500., 2000.)).log10();
        println!("+{semitones} st: {top:.1} dB");
        assert!(top < -9., "{semitones}: {top:.1}");
    }
}

#[test]
fn the_knobs_leave_the_plain_sound_without_a_step() {
    let of = |knobs: &[_]| play(knobs, vec![tone(1000., 48000, 0.5)], 24000, &[on(0, 60)]);
    let plain = of(&[]);
    let near = of(&[(RATE_KNOB, 47000.), (BITS, 15.9)]);
    let away = db(rms(&difference(&near, &plain)) / rms(&plain));
    println!("47 kHz and 15.9 bits: {away:.1} dB");
    assert!(away < -50.);
    // Nor do they click while they turn.
    for (id, to) in [(RATE_KNOB, 6000.), (RATE_KNOB, 30000.), (BITS, 9.)] {
        let mut player = Player::new(&[], vec![tone(60., 96000, 0.7)]);
        player.left(20123, &[on(0, 60)]);
        let there = player.left(20000, &[turn(0, id, to)]);
        // What is heard while it turns is no louder than the grain itself.
        let [early, late] = [&there[..5000], &there[10000..]].map(|x| click(x, 1000, RATE));
        assert!(early < late + 3., "{id}, {to}: {early:.1}, {late:.1}");
    }
}

#[test]
fn few_bits_are_few_steps() {
    let x = play(
        &[(BITS, 4.)],
        vec![tone(200., 24000, 0.9)],
        24000,
        &[on(0, 60)],
    );
    assert!(x[100..23000].iter().all(|x| (x * 8.).fract() == 0.));
    let grains = noise(24000, 9);
    let of = |bits| {
        let sample = sample(1, 24000, |i| grains[i]);
        let x = play(&[(BITS, bits)], vec![sample], 24000, &[on(0, 60)]);
        let file: Vec<_> = grains.iter().map(|x| f64::from(*x as f32)).collect();
        db(rms(&difference(&x[100..23000], &file[100..23000])))
    };
    // A step of 2 / 2^bits, which is wrong by its width / √12.
    for bits in [6., 8., 12.] {
        let wanted = db(2. / f64::exp2(bits) / 12f64.sqrt());
        assert!((of(bits) - wanted).abs() < 0.5, "{bits}: {}", of(bits));
    }
}
