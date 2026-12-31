//! How notes end. Nobody hears a click.

use super::*;

/// 60 Hz at 0.7, which lies a long way under a click.
fn bass() -> Sample {
    tone(60., 96000, 0.7)
}

#[test]
fn a_note_that_has_to_go_does_not_click() {
    let quiet = |id: u8, key: u8| {
        let mut zone = sample(id, 48000, |_| 0.);
        zone.0.zone.keys = (key, key);
        zone
    };
    let mut choked = bass();
    choked.0.zone.choke = 1;
    choked.0.zone.keys = (60, 60);
    let mut choke = quiet(2, 62);
    choke.0.zone.choke = 1;
    let mut low = bass();
    low.0.zone.keys = (60, 60);
    let cases: [(&str, Knobs, Vec<Sample>, NoteEvent); 7] = [
        ("choke", &[], vec![choked, choke], on(20200, 62)),
        (
            "stolen",
            &[(2015, 1.)],
            vec![low, quiet(2, 62)],
            on(20200, 62),
        ),
        ("all sound off", &[], vec![bass()], control(20200, 120, 0.)),
        ("release 0 ms", &[(2009, 0.)], vec![bass()], off(20200, 60)),
        ("release 5 ms", &[(2009, 5.)], vec![bass()], off(20200, 60)),
        (
            "release 25 ms",
            &[(2009, 25.)],
            vec![bass()],
            off(20200, 60),
        ),
        ("release 240 ms", &[], vec![bass()], off(20200, 60)),
    ];
    for (name, knobs, samples, end) in cases {
        let x = play(knobs, samples, 40000, &[on(0, 60), end]);
        assert!(peak(&x[..20000]) > 0.69);
        let click = click(&x, 10000, RATE);
        assert!(click <= -70., "{name}: {click:.1} dB");
        assert!(x[33000..].iter().all(|x| *x == 0.), "{name} goes on");
    }
}

#[test]
fn a_release_ends_on_time() {
    for (ms, frames) in [(0., 240), (5., 240), (25., 1200), (400., 19200)] {
        let steady = sample(1, 96000, |_| 0.5);
        let x = play(
            &[(2009, ms)],
            vec![steady],
            40000,
            &[on(0, 60), off(9000, 60)],
        );
        assert!(x[9000 + frames - 100] > 0., "{ms} ms");
        assert!(x[9000 + frames..].iter().all(|x| *x == 0.), "{ms} ms");
    }
}

#[test]
fn the_end_of_a_zone_does_not_click() {
    for (semitones, limit) in [(0, -63.), (24, -45.)] {
        let mut zone = tone(60., 96000, 0.7);
        // At the top of the wave.
        zone.0.zone.end = 40200;
        let x = play(&[], vec![zone], 48000, &[on(0, 60 + semitones)]);
        let click = click(&x, 5000, RATE);
        assert!(click <= limit, "{semitones} st: {click:.1} dB");
    }
}

/// A break: a hit at each eighth, and each a little louder than the one before.
fn hits() -> Sample {
    let grains = noise(96000, 11);
    sample(1, 96000, |i| {
        let (hit, since) = (i / 6000, i % 6000);
        grains[i] * (0.4 + hit as f64 * 0.08) * (-(since as f64) / 1100.).exp()
    })
}

fn slices(file: &Sample) -> Vec<Sample> {
    let slice = |n: u64| {
        let mut slice = file.clone();
        slice.0.id = ZoneId::from_raw(100 + u128::from(n));
        let zone = &mut slice.0.zone;
        (zone.start, zone.end) = (n * 6000, (n + 1) * 6000);
        zone.root = 36 + n as u8;
        zone.keys = (zone.root, zone.root);
        slice
    };
    (0..16).map(slice).collect()
}

#[test]
fn slices_in_order_are_the_file() {
    let file = hits();
    let notes: Vec<_> = (0..16).map(|n| on(n * 6000, 36 + n as u8)).collect();
    for knobs in [vec![(2040, 2.)], vec![(2040, 2.), (2015, 1.)]] {
        let x = play(&knobs, slices(&file), 96000, &notes);
        let whole: Vec<_> = file.1.chunks(2).map(|x| f64::from(x[0])).collect();
        let rest = db(peak(&difference(&x, &whole)));
        assert!(rest <= -120., "{rest:.1} dB");
        // A song rounds each note to a frame, so a slice can be one early or late.
        let shaken = |(n, note): (usize, &NoteEvent)| NoteEvent {
            offset: (note.offset + [1, 0, 2][n % 3]).saturating_sub(1),
            ..*note
        };
        let notes: Vec<_> = notes.iter().enumerate().map(shaken).collect();
        let x = play(&knobs, slices(&file), 96000, &notes);
        let over = db(peak(&x) / peak(&whole));
        assert!(over <= 1., "{over:.2} dB over the file");
    }
}

#[test]
fn slices_of_a_loop_go_around_as_the_loop() {
    // Whole cycles, so its end goes on at its start.
    let file = tone(60., 96000, 0.5);
    let twice: Vec<_> = (0..32).map(|n| on(n * 6000, 36 + (n % 16) as u8)).collect();
    let x = play(&[(2040, 2.)], slices(&file), 192_000, &twice);
    let whole = file.1.chunks(2).map(|x| f64::from(x[0]));
    let whole: Vec<_> = whole.clone().chain(whole).collect();
    let rest = db(peak(&difference(&x, &whole)));
    assert!(rest <= -120., "{rest:.1} dB");
}

#[test]
fn a_slice_that_begins_quietly_does_not_cut_the_one_before() {
    // The last one stops at the top of the wave, and the first one is silent.
    let file = sample(1, 96000, |i| if i < 6000 { 0. } else { 0.5 * wave(60., i) });
    let mut both = slices(&file);
    both[15].0.zone.end = 95_800;
    let x = play(&[(2040, 2.)], both, 12000, &[on(0, 51), on(5800, 36)]);
    let click = click(&x, 5000, RATE);
    assert!(click <= -60., "{click:.1} dB");
}

#[test]
fn a_slice_can_take_over_before_another_note_steals_it() {
    let file = sample(1, 96000, |i| if i < 100 { 0. } else { 0.5 });
    for moves_start in [false, true] {
        let mut kit = slices(&file);
        let mut quiet = sample(2, 48000, |_| 0.);
        quiet.0.zone.keys = (60, 60);
        kit.push(quiet);
        let mut knobs = vec![(2040, 2.), (2015, 1.)];
        let next = if moves_start {
            let zone = &mut kit[1].0.zone;
            zone.start = 0;
            // Half velocity adds 50% to Start, which puts it back at the seam.
            knobs.push((7044, -100.));
            event(6000, 37, On { velocity: 0.5 })
        } else {
            on(6000, 37)
        };
        let notes = [on(0, 36), next, on(6000, 60)];
        let x = play(&knobs, kit, 6400, &notes);
        assert_eq!(x[5999], 0.5, "{moves_start}");
        assert!(x[6000..].iter().all(|x| *x == 0.), "{moves_start}");
    }
}

#[test]
fn a_slice_alone_does_not_play_the_next_hit() {
    let file = hits();
    for n in 0..15 {
        let x = play(&[(2040, 2.)], slices(&file), 9000, &[on(0, 36 + n)]);
        let [before, behind] = [&x[5760..6000], &x[6000..]].map(peak);
        // Turned over it can be up to three times as loud. The next hit would be 200 times.
        let louder = db(behind / before);
        assert!(louder <= 10., "slice {n}: {louder:.1} dB");
    }
}

#[test]
fn layers_of_one_note_spare_each_other() {
    let layer = |id: u8, level: f64| {
        let mut zone = sample(id, 48000, |_| level);
        zone.0.zone.choke = 3;
        zone
    };
    let both = vec![layer(1, 0.25), layer(2, 0.5)];
    let x = play(&[], both, 4000, &[on(0, 60), on(2000, 60)]);
    assert_eq!((x[1000], x[3000]), (0.75, 0.75));
}

#[test]
fn a_same_frame_release_loses_its_place_before_a_held_key() {
    let layer = |key, level| {
        let mut zone = sample(key, 48000, |_| level);
        zone.0.zone.keys = (key, key);
        zone.0.zone.root = key;
        zone
    };
    let kit = vec![layer(60, 0.25), layer(62, 0.5), layer(64, 1.)];
    let notes = [on(0, 60), on(0, 62), off(0, 62), on(0, 64)];
    let x = play(&[(2015, 2.)], kit, 512, &notes);
    assert_eq!(x[511], 1.25);
}

#[test]
fn a_later_key_chokes_only_its_group_in_the_same_frame() {
    let layer = |id, key, group, level| {
        let mut zone = sample(id, 48000, |_| level);
        zone.0.zone.keys = (key, key);
        zone.0.zone.root = key;
        zone.0.zone.choke = group;
        zone
    };
    let kit = vec![
        layer(1, 60, 1, 0.25),
        layer(2, 60, 0, 0.5),
        layer(3, 62, 1, 1.),
        layer(4, 62, 1, 2.),
    ];
    let x = play(&[], kit, 512, &[on(0, 60), on(0, 62)]);
    assert_eq!(x[511], 3.5);
}

#[test]
fn more_keys_than_voices_neither_click_nor_stop() {
    // 16 keys each time, so 64 play and 16 fade. They come after whole cycles of the tone.
    let bass = |id| {
        let mut zone = sample(id, 96000, |i| 0.02 * wave(60., i));
        zone.0.zone.keys = (id, id);
        zone.0.zone.root = id;
        zone
    };
    let samples = (0..112).map(bass).collect();
    let keys = (0..112).map(|key| on(1000 + 3200 * (key / 16), key as u8));
    let x = play(&[(2006, 50.)], samples, 30000, &keys.collect::<Vec<_>>());
    let click = click(&x, 12000, RATE);
    assert!(click <= -60., "{click:.1} dB");
    // 64 of them are there in the end.
    assert!(rms(&x[24000..]) > 0.1);
}

#[test]
fn what_is_cut_by_a_bypass_does_not_come_back() {
    let mut player = Player::new(&[(2000, 0.)], vec![bass()]);
    player.left(9600, &[on(0, 60), on(0, 64), on(0, 67)]);
    player.device.silence();
    player.frame += 48000;
    assert!(player.left(9600, &[]).iter().all(|x| *x == 0.));
    // Not a rest of it is in the next note either.
    let x = player.left(9600, &[on(0, 60)]);
    let fresh = play(&[(2000, 0.)], vec![bass()], 9600, &[on(0, 60)]);
    assert_eq!(x, fresh);
}

/// 64 keys play silence, and the new ones the same level each, so that says how many are heard.
#[test]
fn every_key_of_a_chord_sounds_while_all_voices_hold_others() {
    for (layers, keys) in [(1, 16), (1, 17), (1, 30), (4, 5), (4, 10)] {
        let mut kit = vec![sample(1, 48000, |_| 0.)];
        kit[0].0.zone.keys = (0, 83);
        for i in 0..layers {
            let mut layer = sample(2 + i, 48000, |_| 0.01);
            layer.0.zone.keys = (84, 127);
            layer.0.zone.sustain = Some((0, 48000));
            kit.push(layer);
        }
        let mut player = Player::new(&[], kit);
        let held: Vec<_> = (0..64).map(|i| on(0, 20 + i)).collect();
        player.play(4800, &held);
        let chord: Vec<_> = (0..keys).map(|i| on(0, 84 + i)).collect();
        let x = player.left(4800, &chord);
        let heard = (x[4799] / 0.01).round() as u8;
        assert_eq!(heard, layers * keys, "{keys} keys with {layers} layers");
    }
}

/// What is left of voices that had to go at once must not go on in numbers that nobody hears.
#[test]
fn it_sleeps_after_a_burst_and_a_stop() {
    let hum = sample(1, 48000, |i| 0.5 * wave(100., i));
    let mut player = Player::new(&[(2009, 5.)], vec![hum]);
    let chord: Vec<_> = (0..64).map(|i| on(0, 20 + i)).collect();
    player.play(4800, &chord);
    for burst in [90, 106] {
        let more: Vec<_> = (0..16).map(|i| on(0, burst + i)).collect();
        player.play(64, &more);
    }
    player.device.reset();
    player.play(9600, &[]);
    assert!(player.left(512, &[]).iter().all(|x| *x == 0.));
}

/// A file can hold a number that is far too large, which spreads in a filter.
#[test]
fn a_broken_file_does_not_silence_the_others() {
    let mut broken = sample(1, 4800, |i| match i {
        1000 => 3e38,
        1001 => -3e38,
        _ => 0.1,
    });
    broken.0.zone.keys = (60, 60);
    let mut other = sample(2, 48000, |i| 0.5 * wave(200., i));
    other.0.zone.keys = (62, 62);
    let mut player = Player::new(&[(2000, 0.), (2051, 6.)], vec![broken, other]);
    player.play_anything(9600, &[on(0, 60), off(4800, 60)]);
    player.play_anything(48000, &[]);
    let x = player.left(9600, &[on(0, 62)]);
    assert!(peak(&x) > 0.05);
}

#[test]
fn three_fixed_pitch_strikes_are_three_times_as_loud_as_one() {
    let zone = sample(1, 48000, |_| 0.25);
    let fixed = [(2045, 1.)];
    let one = play(&fixed, vec![zone.clone()], 512, &[on(0, 60)]);
    for keys in [[60, 64, 67], [60, 60, 60]] {
        let notes = keys.map(|key| on(0, key));
        let three = play(&fixed, vec![zone.clone()], 512, &notes);
        assert_eq!(three[511], 3. * one[511], "{keys:?}");
    }
}

#[test]
fn two_keys_of_one_file_are_heard_on_both_sides() {
    let mut left = sample(1, 48000, |_| 0.25);
    let mut right = left.clone();
    right.0.id = ZoneId::from_raw(2);
    left.0.zone.keys = (60, 60);
    left.0.zone.pan = -1.;
    right.0.zone.keys = (64, 64);
    right.0.zone.root = 64;
    right.0.zone.pan = 1.;
    let [left, right] = Player::new(&[], vec![left, right]).play(512, &[on(0, 60), on(0, 64)]);
    assert_eq!([left[511], right[511]], [0.25; 2]);
}
