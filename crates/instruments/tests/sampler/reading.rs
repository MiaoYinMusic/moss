//! How clean a sample is at another pitch.

use super::*;

#[test]
fn the_root_is_the_file() {
    let grains = noise(5000, 3);
    let file = sample(1, 5000, |i| grains[i]);
    let data = file.1.clone();
    let left = |start: usize| (start..5000).map(|i| data[2 * i]).collect::<Vec<_>>();
    for start in [0, 1850] {
        let mut zone = file.clone();
        zone.0.zone.start = start;
        let [x, _] = Player::new(&[], vec![zone.clone()]).play(5000, &[on(0, 60)]);
        // Inside of a file it comes in within half a millisecond.
        let faded = if start == 0 { 0 } else { 24 };
        let length = 5000 - start as usize;
        assert_eq!(x[faded..length], left(start as usize)[faded..]);
        zone.0.zone.reverse = true;
        let [x, _] = Player::new(&[], vec![zone]).play(length, &[on(0, 60)]);
        let mut backwards = left(start as usize);
        backwards.reverse();
        assert_eq!(x, backwards);
    }
}

#[test]
fn nothing_is_wrong_beside_a_tone() {
    for semitones in [-12, -7, -1, 1, 5, 7, 12] {
        let speed = 2f64.powf(f64::from(semitones) / 12.);
        for hz in [400., 3000., 9000., 15000., 20000., 21000.] {
            let heard = hz * speed;
            if heard > 21000. {
                continue;
            }
            let key = (60 + semitones) as u8;
            let x = play(&[], vec![tone(hz, 96000, 0.5)], 30000, &[on(0, key)]);
            let (level, rest) = fit(&x[4000..], heard, RATE);
            let rest = db(rest / level);
            let limit = if hz > 15000. { -80. } else { -85. };
            assert!(rest <= limit, "{semitones} st, {hz} Hz: {rest:.1} dB");
            if hz <= 15000. && semitones <= 5 {
                let level = db(level / 0.5);
                assert!(level.abs() < 0.15, "{semitones} st, {hz} Hz: {level:.2} dB");
            }
        }
    }
}

#[test]
fn high_keys_do_not_fold_back() {
    // All tones of a saw up to the end of the file's spectrum. 769 frames for each cycle, so
    // that what folds back does not hide behind a right tone.
    let hz = RATE / 769.;
    let tones = |i| (1..=384).map(move |n| wave(hz * f64::from(n), i) / f64::from(n));
    let cycle: Vec<f64> = (0..769).map(|i| tones(i).sum::<f64>() * 0.3).collect();
    let saw = sample(1, 1_400_000, |i| cycle[i % 769]);
    for (semitones, limit) in [(36, -85.), (40, -85.), (48, -52.), (60, -36.)] {
        let x = play(&[], vec![saw.clone()], 40000, &[on(0, 60 + semitones)]);
        let heard = hz * 2f64.powf(f64::from(semitones) / 12.);
        let wrong = wrong_tones(&x[4000..4000 + 32768], heard, RATE);
        assert!(wrong <= limit, "{semitones} st: {wrong:.1} dB");
    }
}

#[test]
fn the_end_of_a_file_is_silence_on_both_sides() {
    // A file that begins and ends at full level: before it is nothing, so the kernel rings
    // a little, and behind its end the edge goes down.
    let steady = sample(1, 4800, |_| 0.5);
    let x = play(&[], vec![steady], 6000, &[on(0, 67)]);
    let end = (4800. / 2f64.powf(7. / 12.)) as usize;
    assert!(x[100..end - 100].iter().all(|x| (x - 0.5).abs() < 1e-5));
    assert!(peak(&x) < 0.56, "{}", peak(&x));
    assert!(x[end + 245..].iter().all(|x| *x == 0.));
}

/// In a song at 44.1 kHz every key is read a little faster than the file.
#[test]
fn a_song_at_another_rate_keeps_the_top() {
    for (rate, semitones) in [(44100., 0), (48000., 1), (48000., 2), (96000., 0)] {
        for (hz, most) in [(1000., 0.05), (15000., 0.05), (18000., 0.1), (19500., 1.)] {
            let speed = 2f64.powf(f64::from(semitones) / 12.);
            let key = (60 + semitones) as u8;
            let zone = vec![tone(hz, 48000, 0.5)];
            let x = Player::at(rate, &[], zone).left(24000, &[on(0, key)]);
            let (level, _) = fit(&x[4000..], hz * speed, rate);
            let loss = db(level / 0.5);
            assert!(
                loss.abs() < most,
                "{rate}, {semitones} st, {hz} Hz: {loss:.2} dB"
            );
        }
    }
}
