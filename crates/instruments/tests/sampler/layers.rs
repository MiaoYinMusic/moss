//! Soft and hard layers that blend, and recordings that take turns.

use super::*;
use moss_instruments::sampler::layer_gain;

/// It stays at this level, so what is heard says how loud it is.
fn level(id: u8, level: f64) -> Sample {
    sample(id, 48000, |_| level)
}

/// Layers of so many velocities, of which one is heard.
fn layers(size: u8, heard: usize) -> Vec<Sample> {
    let lows = (1..=127).step_by(size.into()).enumerate();
    let layers = lows.map(|(i, low)| {
        let mut layer = level(i as u8 + 1, if i == heard { 1. } else { 0. });
        layer.0.zone.velocities = (low, (low + size - 1).min(127));
        layer
    });
    layers.collect()
}

/// How loud a key at this velocity is, without the knob Velocity.
fn heard(samples: Vec<Sample>, key: u8, velocity: u8, width: f64) -> f64 {
    let hit = On {
        velocity: f32::from(velocity) / 127.,
    };
    let knobs = [(2005, 0.), (2048, width)];
    play(&knobs, samples, 600, &[event(0, key, hit)])[599]
}

#[test]
fn layers_have_the_same_power_at_every_velocity() {
    for size in [8, 30, 64] {
        for width in [0., 1., 5., 40.] {
            for velocity in (1..=127).step_by(3) {
                let count = 127usize.div_ceil(size.into());
                let gains = (0..count).map(|i| heard(layers(size, i), 60, velocity, width));
                let power: f64 = gains.map(|gain| gain * gain).sum();
                assert!(
                    (power - 1.).abs() < 1e-3,
                    "{size}, {width}, {velocity}: {power}"
                );
            }
        }
    }
}

#[test]
fn layers_blend_only_around_their_border() {
    let of = |i| move |velocity, width| heard(layers(64, i), 60, velocity, width);
    let (soft, hard) = (of(0), of(1));
    // Without the knob there is only one, as in 0.2.13.
    assert_eq!([soft(64, 0.), hard(64, 0.)], [1., 0.]);
    assert_eq!([soft(65, 0.), hard(65, 0.)], [0., 1.]);
    assert_eq!([soft(44, 40.), hard(44, 40.)], [1., 0.]);
    assert_eq!([soft(85, 40.), hard(85, 40.)], [0., 1.]);
    assert!(hard(50, 40.) > 0.2 && hard(50, 40.) < hard(60, 40.));
    assert!((soft(64, 40.) - hard(65, 40.)).abs() < 1e-3);
    // The panel draws the same.
    let drawn = layer_gain(50, (65, 127), [true, false], 40.);
    assert!((hard(50, 40.) - drawn).abs() < 1e-3);
}

#[test]
fn a_layer_without_a_neighbour_ends_where_it_ends() {
    let alone = |key, velocity| {
        let mut layers = layers(64, 0);
        // On other keys, or with other velocities between them.
        layers[1].0.zone.keys = (61, 70);
        heard(layers, key, velocity, 40.)
    };
    assert_eq!([alone(60, 64), alone(60, 65)], [1., 0.]);
    let mut apart = layers(64, 0);
    apart[1].0.zone.velocities = (70, 127);
    assert_eq!(heard(apart, 60, 66, 40.), 0.);
}

/// So many recordings that take turns. Their levels say which one is heard: 1, 2, 3 ...
fn turns(first: u8, count: u8) -> Vec<Sample> {
    let of = |i| {
        let mut turn = level(first + i, f64::from(i + 1));
        turn.0.turn_of = (i > 0).then(|| ZoneId::from_raw(first.into()));
        turn
    };
    (0..count).map(of).collect()
}

const HIT: (u16, f64) = (2040, 1.);
const SIXTEENTH: usize = 6000;

/// Which recording each of so many sixteenths plays, from this frame of the song on.
fn hits(samples: Vec<Sample>, from: usize, count: usize) -> Vec<u8> {
    let mut player = Player::new(&[HIT, (2041, 1.)], samples);
    player.frame = from;
    let keys: Vec<_> = (0..count).map(|i| on(i * SIXTEENTH, 60)).collect();
    let x = player.left(count * SIXTEENTH, &keys);
    let hits = x[SIXTEENTH / 2..].iter().step_by(SIXTEENTH);
    hits.map(|x| x.round() as u8).collect()
}

#[test]
fn no_recording_comes_twice() {
    for count in [3, 4, 16] {
        let hits = hits(turns(1, count), 0, 400);
        assert!(hits.windows(2).all(|two| two[0] != two[1]), "{hits:?}");
        for turn in 1..=count {
            let times = hits.iter().filter(|hit| **hit == turn).count();
            let fair = 400 / usize::from(count);
            assert!(times > fair / 2 && times < 2 * fair, "{turn}: {times}");
        }
    }
    let two = hits(turns(1, 2), 0, 400);
    assert!(two.windows(3).all(|x| x[0] != x[1] || x[1] != x[2]));
    // But two of them do not only go back and forth.
    assert!(two.windows(2).filter(|x| x[0] == x[1]).count() > 40);
    assert_eq!(hits(turns(1, 1), 0, 4), [1; 4]);
}

#[test]
fn turns_depend_on_the_place_in_the_song() {
    for count in [2, 3, 5] {
        let all = hits(turns(1, count), 0, 400);
        assert_eq!(all, hits(turns(1, count), 0, 400));
        // A start in the middle soon plays the same.
        let later = hits(turns(1, count), 160 * SIXTEENTH, 240);
        assert_eq!(all[200..], later[40..], "{count}");
    }
}

#[test]
fn a_jump_plays_the_turns_of_that_place() {
    let mut player = Player::new(&[HIT, (2041, 1.)], turns(1, 4));
    let keys: Vec<_> = (0..16).map(|i| on(i * SIXTEENTH, 60)).collect();
    let round = |player: &mut Player| {
        player.frame = 0;
        let x = player.left(16 * SIXTEENTH, &keys);
        let hits: Vec<_> = (0..16).map(|i| x[i * SIXTEENTH + 3000].round()).collect();
        hits
    };
    let first = round(&mut player);
    assert_eq!(first, round(&mut player));
}

#[test]
fn while_the_song_stands_turns_go_on() {
    let mut player = Player::new(&[HIT, (2041, 1.)], turns(1, 4));
    player.playing = false;
    let mut heard = [false; 4];
    for _ in 0..40 {
        let x = player.left(3000, &[on(0, 60)]);
        heard[x[2999].round() as usize - 1] = true;
    }
    assert_eq!(heard, [true; 4]);
}

#[test]
fn layers_of_a_note_take_the_same_turn() {
    let mut samples = turns(1, 5);
    for (sound, mut data) in turns(20, 5) {
        data = data.iter().map(|x| x * 8.).collect();
        samples.push((sound, data));
    }
    // The other layer has as many, so together they are 9 times as loud.
    for hit in {
        let mut player = Player::new(&[HIT, (2041, 1.)], samples);
        let keys: Vec<_> = (0..40).map(|i| on(i * SIXTEENTH, 60)).collect();
        let x = player.left(40 * SIXTEENTH, &keys);
        (0..40).map(move |i| x[i * SIXTEENTH + 3000])
    } {
        let turn = hit / 9.;
        assert!((turn - turn.round()).abs() < 1e-3, "{hit}");
    }
}

#[test]
fn legato_goes_on_in_the_recording_whose_turn_it_was() {
    let mut player = Player::new(&[(2041, 2.)], turns(1, 4));
    let x = player.left(9000, &[on(0, 60), on(4000, 62), on(6000, 64)]);
    assert!(x[1000..].iter().all(|v| (v - x[999]).abs() < 1e-3));
}
