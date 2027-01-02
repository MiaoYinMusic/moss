//! What is lit while the Chord sounds, against what it plays then.

use super::tests::{Desk, open, two_keys};
use super::*;
use gpui::TestAppContext;
use midi::bench::held;
use parts::notes::Look;
use std::collections::BTreeSet;

impl Desk<'_> {
    /// What the song plays at this beat, and when each of these notes has begun.
    fn heard_at(&self, beat: f64) -> BTreeSet<(u8, Ticks)> {
        let tick = (beat * TICKS_PER_QUARTER as f64) as Ticks;
        let notes = self.bench.sounds().into_iter();
        let now = notes.filter(|note| (note.start..note.end).contains(&tick));
        now.map(|note| (note.key, note.start)).collect()
    }

    /// The key of which the window shows the chord.
    fn about(&self) -> (u8, State) {
        self.own(|own| (own.stroke.key, own.state))
    }

    fn lit(&self) -> BTreeSet<(u8, Ticks)> {
        self.own(|own| {
            let held = own.strikes.held.iter().zip(&own.lit);
            let sounds = held.flat_map(|(down, lit)| {
                let start = |(key, after): &(u8, Ticks)| (*key, down.tick + after);
                lit.sounds.iter().map(start).collect::<Vec<_>>()
            });
            sounds.collect()
        })
    }
}

#[gpui::test]
fn the_strum_lights_one_key_after_the_other(cx: &mut TestAppContext) {
    for direction in 0..4 {
        let mut cx = cx.clone();
        let own = [
            (STRUM, 480.),
            (DIRECTION, f64::from(direction)),
            (VOICES[3], 12.),
        ];
        let mut desk = open(&mut cx, &own);
        desk.bench.notes = vec![held(60, 0., 3.5), held(62, 4.5, 7.5)];
        let mut counts = BTreeSet::new();
        for n in 0..64 {
            let beat = 0.01 + f64::from(n) * 0.125;
            desk.play_to(beat);
            let heard = desk.heard_at(beat);
            assert_eq!(desk.lit(), heard, "{direction}, {beat}");
            let keys: Vec<_> = heard.iter().map(|(key, _)| *key).collect();
            // While nobody plays, the whole chord is bright.
            if !keys.is_empty() {
                assert_eq!(desk.below(Look::Sounds), keys, "{direction}, {beat}");
            }
            counts.insert(heard.len());
            if !heard.is_empty() {
                let key = if beat < 4. { 60 } else { 62 };
                assert_eq!(desk.above(Look::Pressed), [key]);
                // A new strike in Transpose takes the window along.
                assert_eq!(desk.own(|own| own.stroke.key), key);
                assert_eq!(desk.message(), None);
            }
        }
        assert_eq!(counts, BTreeSet::from([0, 1, 2, 3, 4]));
    }
}

#[gpui::test]
fn a_voice_that_is_turned_while_its_chord_sounds_stays_lit(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[]);
    desk.bench.notes = vec![held(60, 0., 4.)];
    desk.play_to(1.);
    let before = desk.lit();
    assert_eq!(before, desk.heard_at(1.));
    desk.bench.values.insert(VOICES[0], 5.);
    desk.bench.play_from(1.);
    desk.hear();
    assert_ne!(desk.heard_at(1.), before);
    assert_eq!(desk.lit(), desk.heard_at(1.));
}

#[gpui::test]
fn a_key_outside_goes_straight_through(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[(RANGE[0], 48.), (RANGE[1], 72.), (STRUM, 300.)]);
    desk.bench.notes = vec![held(76, 0., 2.)];
    desk.play_to(0.05);
    assert_eq!(desk.lit(), BTreeSet::from([(76, 0)]));
    assert_eq!(desk.lit(), desk.heard_at(0.05));
    assert_eq!(desk.below(Look::Sounds), [76]);
    assert_eq!(desk.message().as_deref(), Some(t!("Pass Through")));
}

#[gpui::test]
fn a_song_does_not_take_the_open_key_away(cx: &mut TestAppContext) {
    let mut desk = open(cx, &two_keys());
    desk.show(62);
    desk.bench.notes = vec![held(60, 0., 2.)];
    desk.play_to(0.05);
    assert_eq!(desk.about(), (62, State::Example));
    assert_eq!(desk.above(Look::Pressed), [60]);
    let edges = desk.with_shown(|own, shown| pictures::marks_above(own, shown).edges);
    assert_eq!(edges, [62]);
    assert_eq!(desk.below(Look::Sounds), [60, 64, 67, 71]);
    assert_eq!(desk.below(Look::Tone), [62, 65, 69]);
}

#[gpui::test]
fn in_transpose_the_key_that_is_struck_brings_its_chord(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[]);
    desk.bench.notes = vec![held(62, 0., 2.), held(67, 3., 4.)];
    desk.play_to(0.05);
    assert_eq!(desk.about(), (62, State::Playing));
    desk.play_to(2.5);
    assert_eq!(desk.about(), (62, State::LastPlayed));
    // A hand chooses another one, and the next strike brings its own.
    desk.show(65);
    assert_eq!(desk.about(), (65, State::Example));
    desk.play_to(3.05);
    assert_eq!(desk.about(), (67, State::Playing));
}

/// What sounds lies in pictures of its own, and a note that goes on makes none of them again.
#[gpui::test]
fn a_note_that_goes_on_draws_nothing_new(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[]);
    desk.bench.notes = vec![held(60, 0., 8.)];
    desk.play_to(1.);
    let before = desk.made();
    for n in 1..8 {
        desk.play_to(1. + f64::from(n) * 0.1);
    }
    assert_eq!(desk.made(), before);
}
