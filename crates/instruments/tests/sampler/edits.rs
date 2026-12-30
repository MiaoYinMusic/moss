//! Somebody changes zones while notes sound.

use super::*;
use moss_audio_engine::allocation_violations;
use std::sync::Arc;

/// Holds two keys, and what the edit says is there from a second on.
fn edited(before: Vec<Sample>, edits: &[Vec<Sample>]) -> [Vec<f64>; 2] {
    let mut player = Player::new(&[], before);
    let mut sound = player.play(48000, &[on(0, 60), on(0, 64)]);
    for edit in edits {
        player.controls.set_samples(edit.clone());
        let violations = allocation_violations();
        let more = player.play(12000, &[]);
        assert_eq!(violations, allocation_violations());
        player.controls.tick();
        for (sound, more) in sound.iter_mut().zip(more) {
            sound.extend(more);
        }
    }
    sound.map(|side| side.into_iter().map(f64::from).collect())
}

/// On the left for key 60, and on the right for key 64.
fn pair() -> [Sample; 2] {
    let make = |id: u8, key: u8, pan| {
        let mut zone = sample(id, 240000, |i| 0.7 * wave(60., i));
        zone.0.zone.keys = (key, key);
        zone.0.zone.root = key;
        zone.0.zone.pan = pan;
        zone.0.zone.sustain = Some((9600, 28800));
        zone
    };
    [make(1, 60, -1.), make(2, 64, 1.)]
}

#[test]
fn moving_a_zone_leaves_other_notes_alone() {
    let [left, right] = pair();
    let all = vec![left.clone(), right.clone()];
    let [expected, _] = edited(all.clone(), &[all.clone(), all.clone(), all.clone()]);
    let mut louder = right.clone();
    louder.0.zone.gain_db = -12.;
    louder.0.zone.sustain = Some((4800, 14400));
    // It comes to stand elsewhere among the others.
    let edits = [vec![louder, left.clone()], vec![left], all.clone()];
    let [sound, _] = edited(all, &edits);
    assert!(sound == expected);
}

#[test]
fn an_edit_does_not_click() {
    let [left, right] = pair();
    let with = |change: &dyn Fn(&mut Sound)| {
        let mut right = right.clone();
        change(&mut right.0);
        vec![left.clone(), right]
    };
    let cases: [(&str, Vec<Sample>); 9] = [
        ("gone", vec![left.clone()]),
        ("quieter", with(&|it| it.zone.gain_db = -40.)),
        ("other side", with(&|it| it.zone.pan = -1.)),
        (
            "loop ends before the place",
            with(&|it| it.zone.sustain = Some((4800, 9600))),
        ),
        ("no loop", with(&|it| it.zone.sustain = None)),
        ("back and forth", with(&|it| it.bounce = true)),
        ("fade", with(&|it| it.zone.crossfade = 9600)),
        (
            "later start",
            with(&|it| (it.zone.start, it.zone.sustain) = (30000, None)),
        ),
        (
            "early end",
            with(&|it| (it.zone.end, it.zone.sustain) = (9600, None)),
        ),
    ];
    for (name, edit) in cases {
        // There and back.
        let sides = edited(vec![left.clone(), right.clone()], &[edit, pair().into()]);
        for side in sides {
            let click = click(&side, 30000, RATE);
            assert!(click <= -58., "{name}: {click:.1} dB");
        }
    }
}

#[test]
fn a_loop_end_behind_the_place_goes_on_in_the_loop() {
    let mut zone = tone(200., 240000, 0.5);
    zone.0.zone.sustain = Some((24000, 192000));
    let mut shorter = zone.clone();
    // 7 cycles of the tone.
    shorter.0.zone.sustain = Some((24000, 25680));
    let mut player = Player::new(&[], vec![zone]);
    player.left(100000, &[on(0, 60)]);
    player.controls.set_samples(vec![shorter]);
    let x = player.left(24000, &[]);
    // Also where it changes, because the wave is the same there.
    let (level, rest) = fit(&x, 200., RATE);
    assert!(
        (level - 0.5).abs() < 1e-3 && db(rest) < -80.,
        "{level}, {:.1} dB",
        db(rest)
    );
}

#[test]
fn the_newest_of_three_edits_plays_after_a_bypass() {
    let steady = |level: f64| vec![sample(1, 48000, |_| level)];
    let mut player = Player::new(&[], steady(0.1));
    player.left(1000, &[]);
    // Nobody asks the player for sound meanwhile.
    for level in [0.2, 0.3, 0.4] {
        player.controls.set_samples(steady(level));
        player.controls.tick();
    }
    player.left(64, &[]);
    player.controls.tick();
    let x = player.left(64, &[on(0, 60)]);
    assert!((x[63] - 0.4).abs() < 1e-6, "{}", x[63]);
}

#[test]
fn an_old_map_is_freed_on_the_main_thread() {
    let old = sample(1, 48000, |_| 0.5);
    let mut player = Player::new(&[], vec![old.clone()]);
    player.left(1000, &[on(0, 60)]);
    player
        .controls
        .set_samples(vec![sample(2, 48000, |_| 0.25)]);
    // It is still read for 5 ms.
    let violations = allocation_violations();
    let x = player.left(100, &[]);
    assert!(x[99] > 0.2);
    player.controls.tick();
    assert_eq!(Arc::strong_count(&old.1), 2);
    player.left(1000, &[]);
    assert_eq!(violations, allocation_violations());
    assert_eq!(Arc::strong_count(&old.1), 2);
    player.controls.tick();
    assert_eq!(Arc::strong_count(&old.1), 1);
}

#[test]
fn editing_another_zone_leaves_both_loop_turns_alone() {
    for reverse in [false, true] {
        let mut held = tone(200., 3000, 0.5);
        held.0.zone.sustain = Some((1000, 2000));
        held.0.zone.keys = (60, 60);
        held.0.zone.reverse = reverse;
        held.0.bounce = true;
        let mut other = sample(2, 3000, |_| 0.);
        other.0.zone.keys = (64, 64);
        for edit_at in [1984, 2016, 2984, 3016] {
            let zones = vec![held.clone(), other.clone()];
            let mut plain = Player::new(&[], zones.clone());
            let mut edited = Player::new(&[], zones);
            plain.play(edit_at, &[on(0, 60)]);
            edited.play(edit_at, &[on(0, 60)]);
            let mut changed = other.clone();
            changed.0.zone.gain_db = -6.;
            edited.controls.set_samples(vec![held.clone(), changed]);
            let bits = |sides: [Vec<f32>; 2]| sides.into_iter().flatten().map(f32::to_bits);
            let heard = bits(edited.play(128, &[]));
            let expected = bits(plain.play(128, &[]));
            assert!(heard.eq(expected), "{reverse}, {edit_at}");
        }
    }
}
