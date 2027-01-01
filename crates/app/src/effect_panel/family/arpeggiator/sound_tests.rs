//! What is lit while the Arpeggiator sounds, against what it plays then.

use super::tests::{Desk, open};
use super::*;
use gpui::TestAppContext;
use midi::bench::held;
use pictures::Light;
use std::collections::BTreeSet;

/// C, E and G for four bars, and the song in frames of a 32nd.
fn chord(keys: &[u8], from: f64, to: f64) -> Vec<moss_project_model::PlayNote> {
    keys.iter().map(|key| held(*key, from, to)).collect()
}

impl Desk<'_> {
    fn light(&self) -> Option<Light> {
        self.with_shown(pictures::light)
    }

    fn keys(&self) -> Vec<u8> {
        self.own(|own| own.shown.iter().map(|down| down.key).collect())
    }
}

#[gpui::test]
fn the_step_that_sounds_is_lit_and_a_lane_of_another_length_is_not(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[(LENGTH, 60.), (VELOCITY_STEPS, 5.), (SWING, 60.)]);
    desk.set(&drawn(VELOCITY, &[100, 90, 80, 70, 60]));
    desk.bench.notes = chord(&[60, 64, 67], 0., 16.);
    let quarter = TICKS_PER_QUARTER as f64;
    let chain = desk.bench.chain().unwrap();
    let plays = chain
        .clone()
        .plays(&desk.bench.notes, (16. * quarter) as Ticks);
    let lines = chain.lines_from(0, 40).unwrap();
    let mut lit = BTreeSet::new();
    for n in 0..70 {
        let beat = 0.02 + f64::from(n) * 0.125;
        desk.play_to(beat);
        let tick = (beat * quarter) as Ticks;
        let line = lines.ticks.iter().filter(|line| **line <= tick).count() - 1;
        let light = desk.light().expect("it plays");
        assert_eq!(
            (light.now.step, light.now.column),
            (line % 16, line % 16),
            "{beat}"
        );
        let playhead = light.now.playhead.unwrap();
        let page = (tick - lines.ticks[line - line % 16]) as f64 / lines.step as f64;
        assert!((playhead - page).abs() < 0.01, "{playhead} at {page}");
        // The lane has gone on to another step than the row below it, and that is the one.
        let strikes = plays.iter().find(|note| note.start == lines.ticks[line]);
        let step = desk.own(|own| own.pass.steps(VELOCITY)[light.now.column]);
        assert!(light.is_in_lane);
        assert_eq!(step, line % 16 % 5);
        let value = Numbers(&desk.bench.values).step(VELOCITY, step);
        assert_eq!(i32::from(strikes.unwrap().velocity), value, "{beat}");

        // As many notes as one hears, each at its place on the page.
        let sound: BTreeSet<_> = (plays.iter())
            .filter(|note| (note.start..note.end).contains(&tick))
            .map(|note| note.key)
            .collect();
        assert_eq!(light.notes.len(), sound.len(), "{beat}");
        let bars = desk.own(|own| own.pass.bars.clone());
        let now = |bar: &&pass::Bar| bar.from <= playhead && playhead < bar.to;
        let drawn: BTreeSet<_> = bars.iter().filter(now).map(|bar| bar.key).collect();
        assert_eq!(drawn, sound, "{beat}");
        lit.extend(sound);
    }
    assert_eq!(lit.len(), 3);

    // From the keyboard, while the song stands, the player has a clock of its own.
    desk.bench.is_playing = false;
    for (length, is_known) in [(5., false), (8., true), (0., true)] {
        desk.set(&[(VELOCITY_STEPS, length)]);
        let light = desk.light().unwrap();
        assert_eq!(light.now.playhead, None);
        assert_eq!(light.is_in_lane, is_known, "{length}");
    }
}

const VELOCITY: StepLane = StepLane::Velocity;

#[gpui::test]
fn the_lit_pitch_column_shows_what_sounds_on_later_pages(cx: &mut TestAppContext) {
    let pitch = StepLane::Pitch;
    let mut desk = open(cx, &[(RESTART, SONG), (PITCH_STEPS, 5.)]);
    desk.set(&drawn(pitch, &[0, 1, 2, 3, 4]));
    desk.choose(pitch);
    desk.bench.notes = chord(&[60], 0., 16.);
    let plays = desk.bench.sounds();
    for (line, note) in plays.iter().take(48).enumerate() {
        desk.play_to(note.start as f64 / TICKS_PER_QUARTER as f64 + 0.02);
        let now = desk.light().unwrap().now;
        assert_eq!(now.column, line % 16);
        let value = desk.own(|own| own.told.values[now.column]);
        assert_eq!(i32::from(note.key) - 60, value, "line {line}");
    }
}

#[gpui::test]
fn the_picture_keeps_the_chord_when_its_first_key_comes_up(cx: &mut TestAppContext) {
    let mut desk = chord_desk(cx);
    desk.bench.notes = vec![held(60, 0.25, 1.5), held(64, 0.5, 12.)];
    check_chord(&mut desk, 0.25);
}

#[gpui::test]
fn the_picture_keeps_counting_when_chords_overlap(cx: &mut TestAppContext) {
    let mut desk = chord_desk(cx);
    desk.bench.notes = [chord(&[60, 64], 0.25, 1.75), chord(&[65, 69], 1.5, 12.)].concat();
    check_chord(&mut desk, 0.25);
}

#[gpui::test]
fn the_picture_knows_the_chord_when_playing_from_its_middle(cx: &mut TestAppContext) {
    let mut desk = chord_desk(cx);
    desk.bench.notes = vec![held(60, 0.25, 1.5), held(64, 0.5, 12.)];
    desk.bench.play_from(5.125);
    desk.hear();
    assert_eq!(desk.own(|own| own.asked.as_ref().unwrap().page.number), 16);
    check_chord(&mut desk, 5.25);
}

fn chord_desk(cx: &mut TestAppContext) -> Desk<'_> {
    let mut desk = open(cx, &[(RESTART, AT_CHORD), (VELOCITY_STEPS, 5.)]);
    desk.set(&drawn(VELOCITY, &[80, 90, 100, 110, 120]));
    desk
}

fn check_chord(desk: &mut Desk<'_>, from: f64) {
    let quarter = TICKS_PER_QUARTER as f64;
    for (line, note) in desk.bench.sounds().iter().enumerate().take(32) {
        let beat = note.start as f64 / quarter;
        if beat < from {
            continue;
        }
        desk.play_to(beat + 0.02);
        let light = desk.light().unwrap();
        assert_eq!(
            (light.now.step, light.now.column),
            (line % 16, line % 16),
            "{beat}"
        );
        let playhead = light.now.playhead.unwrap();
        let shown = desk.own(|own| {
            own.pass
                .bars
                .iter()
                .filter(|bar| bar.from <= playhead && playhead < bar.to)
                .map(|bar| (bar.key, bar.velocity))
                .collect::<Vec<_>>()
        });
        assert_eq!(shown, [(note.key, note.velocity)], "{beat}");
        assert_eq!(light.notes.len(), 1, "{beat}");
    }
}

#[gpui::test]
fn stop_empties_the_upper_layer(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[]);
    assert_eq!(desk.own(|own| own.state), State::Example);
    desk.bench.notes = chord(&[62, 65], 0., 16.);
    desk.play_to(1.3);
    assert_eq!(desk.own(|own| own.state), State::Playing);
    assert!(desk.light().is_some());
    desk.bench.stop();
    desk.hear();
    assert!(desk.light().is_none());
    assert_eq!(
        desk.own(|own| (own.now, own.state)),
        (None, State::LastPlayed)
    );
    assert_eq!(desk.keys(), [62, 65], "what was played last stays");
    let made = desk.made();
    for _ in 0..5 {
        desk.hear();
    }
    assert_eq!(desk.made(), made);
}

/// One line moves, and what lies below it stays as it is until the next step.
#[gpui::test]
fn between_two_steps_only_the_playhead_is_drawn(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[]);
    desk.bench.notes = chord(&[60, 64, 67], 0., 16.);
    desk.play_to(1.02);
    let before = desk.made();
    for n in 1..4 {
        desk.play_to(1.02 + 0.02 * f64::from(n));
    }
    let after = desk.made();
    let new: Vec<_> = (before.iter().zip(&after))
        .map(|(old, new)| new - old)
        .collect();
    assert_eq!(new, [0, 0, 0, 0, 0, 0, 3, 0]);
}

#[gpui::test]
fn with_latch_the_keys_stay_until_the_next_chord(cx: &mut TestAppContext) {
    for latches in [true, false] {
        let mut desk = open(cx, &[(LATCH, f64::from(u8::from(latches)))]);
        let chords = [chord(&[67, 60, 64], 0., 1.), chord(&[65, 62], 4., 5.)];
        desk.bench.notes = chords.concat();
        // In the order of the strikes, which is another one than that of the pitches.
        desk.bench.notes[1].start += 200;
        desk.bench.notes[2].start += 400;
        for n in 1..5 {
            desk.play_to(f64::from(n) * 0.2);
        }
        assert_eq!(desk.keys(), [67, 60, 64]);
        desk.play_to(2.5);
        assert_eq!(desk.keys(), [67, 60, 64], "the last ones stay in sight");
        let state = if latches {
            State::Playing
        } else {
            State::LastPlayed
        };
        assert_eq!(desk.own(|own| own.state), state);
        assert_eq!(desk.light().is_some(), latches);
        for n in 0..5 {
            desk.play_to(3.9 + f64::from(n) * 0.1);
        }
        let mut keys = desk.keys();
        keys.sort_unstable();
        assert_eq!(keys, [62, 65]);
    }
}
