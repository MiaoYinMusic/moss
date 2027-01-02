//! The window of the Chord against what the Chord plays.

use super::*;
use family::{homes, homes::Look as State};
use gpui::{Pixels, TestAppContext};
use midi::bench::held;
use parts::notes::{Look, Marks};
use pictures::{Plot, marks_above, marks_below};

pub(super) const DEVICE: Face = Face::Midi(MidiEffect::Chord);

pub(super) type Desk<'a> = midi::desk::Desk<'a, Chords>;

pub(super) fn open<'a>(cx: &'a mut TestAppContext, own: &[(u16, f64)]) -> Desk<'a> {
    Desk::open(cx, (MidiEffect::Chord, &CHORD), own)
}

/// C and D have a chord in Per Key, and the other keys have none.
pub(super) fn two_keys() -> Vec<(u16, f64)> {
    chords_of(&[(60, &[60, 64, 67, 71]), (62, &[62, 65, 69])])
}

pub(super) fn having(marks: &Marks, look: Look) -> Vec<u8> {
    let all = marks.lit.iter().filter(|(_, lit)| *lit == look);
    let mut keys: Vec<_> = all.map(|(key, _)| *key).collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}

impl Desk<'_> {
    pub fn above(&self, look: Look) -> Vec<u8> {
        self.with_shown(|own, shown| having(&marks_above(own, shown), look))
    }

    pub fn below(&self, look: Look) -> Vec<u8> {
        self.with_shown(|own, shown| having(&marks_below(own, shown), look))
    }

    pub fn message(&self) -> Option<String> {
        self.with_shown(|own, shown| own.message(shown))
    }

    pub fn plot(&self) -> Plot {
        self.with_shown(Plot::of)
    }

    /// What a song gets for a key that is struck at this beat.
    fn struck(&mut self, key: u8, beat: f64) -> Vec<moss_project_model::PlayNote> {
        let mut note = held(key, beat, beat + 2.);
        note.velocity = 96;
        self.bench.notes = vec![note];
        let mut notes = self.bench.sounds();
        notes.sort_by_key(|note| (note.key, note.start));
        notes.dedup_by_key(|note| note.key);
        notes
    }

    pub fn show(&mut self, key: u8) {
        self.panel
            .update(self.cx, |panel, cx| choose(panel, key, cx));
        self.hear();
    }
}

fn looks() -> [State; 3] {
    let look = |values| State {
        values,
        ..State::default()
    };
    [
        look(&[(VOICING, 1.), (STRUM, 30.)]),
        look(&[(MODE, 1.)]),
        look(&[(RANGE[0], 90.), (RANGE[1], 20.)]),
    ]
}

#[gpui::test]
fn every_number_of_chord_has_one_place(cx: &mut TestAppContext) {
    const TEST: &str = concat!(
        "effect_panel::family::chord::tests::",
        "every_number_of_chord_has_one_place"
    );
    homes::every_number_has_one_home(TEST, DEVICE, &CHORD, &looks(), cx);
}

#[gpui::test]
fn nothing_of_chord_vanishes_without_retina(cx: &mut TestAppContext) {
    homes::nothing_vanishes_without_retina(DEVICE, &CHORD, &looks(), cx);
}

/// What is green, its bars and the line back are the notes that a song gets for the same key.
#[gpui::test]
fn the_lower_keys_are_what_the_player_plays(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[]);
    let usual = desk.bench.values.clone();
    let presets = DEVICE.presets().iter();
    let mut all: Vec<_> = presets
        .map(|preset| (preset.name.as_ref(), preset.to_sound().unwrap().knobs))
        .collect();
    assert!(all.len() >= 19);
    all.push(("Per Key", two_keys().into_iter().collect()));
    for (name, knobs) in all {
        desk.bench.values.clone_from(&usual);
        desk.bench.values.extend(knobs);
        for key in [60, 38, 79] {
            desk.show(key);
            let notes = desk.struck(key, 0.);
            let keys: Vec<_> = notes.iter().map(|note| note.key).collect();
            let is_named = desk.own(|own| own.stroke.key);
            assert_eq!(is_named, key);
            assert_eq!(desk.below(Look::Sounds), keys, "{name}, {key}");

            desk.rest();
            let plot = desk.plot();
            let bars: Vec<_> = plot.bars().collect();
            assert_eq!(bars.len(), notes.len());
            let numbers = desk.bench.values.clone();
            let strum = Numbers(&numbers).get(STRUM);
            let points = pictures::PLOT.2 / pictures::span(strum, 120.);
            let ms = |start: Ticks| start as f32 * 500. / TICKS_PER_QUARTER as f32;
            for (note, (x, _, _, high)) in notes.iter().zip(&bars) {
                let at = pictures::PLOT.0 + ms(note.start) * points;
                assert!((x - at).abs() < 0.1, "{name}, {key}: {x} for {at}");
                let loud = f32::from(note.velocity) / 127.;
                assert!((high - 3. - 10. * loud).abs() < 0.01, "{name}, {key}");
            }

            // The stroke that comes after this one.
            let direction = Numbers(&numbers).get(DIRECTION);
            let later = [0., 0., 0.5, 0.25][direction as usize];
            let from = (later * TICKS_PER_QUARTER as f64) as Ticks;
            let next: Vec<_> = desk
                .struck(key, later)
                .iter()
                .map(|n| n.start - from)
                .collect();
            let first: Vec<_> = notes.iter().map(|note| note.start).collect();
            let back = desk.own(|own| own.stroke.back.clone());
            match next == first {
                true => assert!(back.is_empty(), "{name}"),
                false => assert_eq!(back, next, "{name}"),
            }
        }
    }
}

#[gpui::test]
fn the_hint_goes_with_the_first_change(cx: &mut TestAppContext) {
    let hint = t!("Click keys to build the chord");
    let mut desk = open(cx, &[]);
    assert_eq!(desk.message().as_deref(), Some(hint));
    desk.set(&[(STRUM, 200.)]);
    assert_eq!(desk.message().as_deref(), Some(hint));
    desk.set(&[(VOICES[3], 11.)]);
    assert_eq!(desk.message(), None);
    desk.set(&[(VOICES[3], OFF)]);
    assert_eq!(desk.message().as_deref(), Some(hint));
    let without: Vec<_> = VOICES.iter().map(|id| (*id, OFF)).collect();
    desk.set(&without);
    let add = t!("Click a key below to add a note");
    assert_eq!(desk.message().as_deref(), Some(add));
    desk.set(&[(RANGE[0], 90.), (RANGE[1], 100.)]);
    desk.show(40);
    assert_eq!(desk.message().as_deref(), Some(t!("Pass Through")));
    assert_eq!(desk.below(Look::Sounds), [40]);
}

#[gpui::test]
fn a_key_with_a_chord_shows_the_hint_until_notes_play(cx: &mut TestAppContext) {
    let mut desk = open(cx, &two_keys());
    assert_eq!(
        desk.message().as_deref(),
        Some(t!("Click keys to build the chord"))
    );
    assert!(desk.cx.debug_bounds("between-keys").is_some());
    desk.bench.notes = vec![held(60, 0., 4.)];
    desk.play_to(1.);
    assert!(desk.cx.debug_bounds("between-keys").is_none());
}

#[gpui::test]
fn velocity_tilt_has_room_for_its_name_alone_at_rest(cx: &mut TestAppContext) {
    // From the highest note to the lowest one, the name of Strum is far away.
    let mut desk = open(cx, &[(DIRECTION, 1.)]);
    let tag = desk.cx.debug_bounds("tag-Velocity Tilt").unwrap();
    let grip = desk.cx.debug_bounds("tilt").unwrap();
    let y = grip.center().y - px(126. - 110.);
    assert!((tag.center().y - y).abs() < px(0.5));
    assert!((tag.size.width - px(8. + 13. * 0.6 * 11.)).abs() < px(0.5));

    desk.panels.update(desk.cx, |panels, cx| {
        panels.set_hands([((7, TILT), "Anna".into())].into(), cx);
    });
    desk.paint();
    let held = desk.cx.debug_bounds("tag-Velocity Tilt").unwrap();
    assert!(held.size.width > tag.size.width);
    assert!(desk.cx.debug_bounds("tag-Strum").is_none());
    desk.panels.update(desk.cx, |panels, cx| {
        panels.set_hands(
            [((7, TILT), "Anna".into()), ((7, STRUM), "Ben".into())].into(),
            cx,
        );
    });
    desk.paint();
    assert!(desk.cx.debug_bounds("tag-Strum").is_some());

    desk.panels.update(desk.cx, |panels, cx| {
        panels.set_hands(BTreeMap::new(), cx);
    });
    desk.set(&[(DIRECTION, 0.), (STRUM, 480.)]);
    desk.rest();
    assert!(desk.cx.debug_bounds("tag-Strum").is_some());
    assert!(desk.cx.debug_bounds("tag-Velocity Tilt").is_none());
}

#[gpui::test]
fn a_key_with_a_chord_has_its_dot_until_the_chord_goes(cx: &mut TestAppContext) {
    let mut desk = open(cx, &two_keys());
    let dots = |desk: &Desk| desk.with_shown(|own, shown| marks_above(own, shown).dots);
    assert_eq!(dots(&desk), [60, 62]);
    let asleep = desk.above(Look::Asleep);
    assert!(asleep.contains(&61) && !asleep.contains(&62));
    // The chord that one edits is that of the key that is open.
    assert_eq!(desk.below(Look::Sounds), [60, 64, 67, 71]);
    desk.show(62);
    assert_eq!(desk.below(Look::Sounds), [62, 65, 69]);

    // What a song says has no numbers any more for a chord that is gone.
    for id in chord_start(62)..chord_start(63) {
        desk.bench.values.remove(&id);
    }
    desk.hear();
    assert_eq!(dots(&desk), [60]);
    assert!(desk.below(Look::Sounds).is_empty());
    desk.set(&[(RANGE[0], 61.)]);
    assert!(dots(&desk).is_empty());
    desk.set(&[(MODE, 0.)]);
    assert!(dots(&desk).is_empty());
    assert!(desk.above(Look::Asleep).is_empty());
}

/// A window behind two others waits some pictures for its news.
#[gpui::test]
fn no_key_has_a_chord_of_the_alternative_before(cx: &mut TestAppContext) {
    let mut desk = open(cx, &two_keys());
    (desk.panels).update(desk.cx, |panels, cx| panels.song_changed(cx));
    desk.paint();
    let dots = desk.with_shown(|own, shown| marks_above(own, shown).dots);
    assert!(dots.is_empty(), "{dots:?}");
    let voices = (desk.cx).read(|cx| desk.panel.read(cx).numbers(cx).values().clone());
    assert!(voices.values().all(|pitch| *pitch == NONE), "{voices:?}");
}

#[gpui::test]
fn a_key_without_a_chord_says_that_it_is_silent(cx: &mut TestAppContext) {
    let mut desk = open(cx, &two_keys());
    let hint = t!("Click keys to build the chord");
    assert_eq!(desk.message().as_deref(), Some(hint));
    desk.show(64);
    let key = "E3";
    assert_eq!(
        desk.message(),
        Some(t!("No chord on {key}, it is silent", key))
    );
    assert!(desk.below(Look::Sounds).is_empty());
    assert!(desk.plot().grips().is_none());
    desk.bench.notes = vec![held(64, 0., 4.)];
    assert!(desk.bench.sounds().is_empty());
}

/// Every grip, its name and all words stand inside of the stage.
#[gpui::test]
fn all_numbers_at_both_ends_stay_in_the_stage(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[]);
    let usual = desk.bench.values.clone();
    let ends = |p: &Parameter| match p.kind {
        Kind::Range { min, max, .. } => [min, max],
        Kind::Choice(items) | Kind::List { items, .. } => [0., items.len() as f64 - 1.],
        Kind::Switch => [0., 1.],
    };
    for parameter in DEVICE.parameters() {
        for value in ends(parameter) {
            desk.bench.values.clone_from(&usual);
            desk.set(&[(STRUM, 480.), (parameter.id, value)]);
            let (x, y, w, h) = LAYOUT.stage();
            let inside = |(left, top, wide, high): Frame| {
                left >= x && top >= y && left + wide <= x + w && top + high <= y + h
            };
            let words = desk.with_shown(|own, shown| own.words(shown, LAYOUT));
            for (at, _) in words {
                assert!(inside(at), "{} {value}: {at:?}", parameter.name);
            }
            let grips = desk.plot().grips();
            for (x, y) in grips.into_iter().flat_map(|(a, b)| [a, b]) {
                let at = (x - 12., y - 12., 24., 24.);
                assert!(inside(at), "{} {value}: {at:?}", parameter.name);
            }
        }
    }
}

/// At rest nothing is made again, and a strum leaves the keyboards as they are.
#[gpui::test]
fn only_what_has_changed_is_drawn_again(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[(STRUM, 100.)]);
    desk.rest();
    let before = desk.made();
    for _ in 0..3 {
        desk.hear();
    }
    assert_eq!(desk.made(), before);
    desk.set(&[(TILT, 50.)]);
    let after = desk.made();
    let changed: Vec<_> = (0..8).filter(|n| before[*n] != after[*n]).collect();
    assert_eq!(changed, [5], "{before:?} {after:?}");
}

/// On a display with one pixel for a point a line of less than that can fall between two.
#[gpui::test]
fn with_one_pixel_for_a_point_nothing_is_lost(cx: &mut TestAppContext) {
    static ANNA: Family = Family {
        notes: |shown| {
            let mut notes = notes(shown);
            for id in [STRUM, TILT].into_iter().chain(RANGE) {
                notes.entry(id).or_default().hand = Some("Anna".into());
            }
            notes
        },
        ..CHORD
    };
    let mut own = two_keys();
    // The softest notes have the thinnest bars.
    own.extend([
        (STRUM, 300.),
        (TILT, -100.),
        (RANGE[0], 40.),
        (RANGE[1], 80.),
    ]);
    let mut desk = Desk::open(cx, (MidiEffect::Chord, &ANNA), &own);
    let window = desk.cx.update(|w, _| w.window_handle());
    desk.cx.simulate_window_scale_factor_change(window, 1.);
    desk.bench.notes = vec![held(60, 0., 4.)];
    desk.play_to(1.);
    desk.rest();
    assert_eq!(desk.cx.update(|w, _| w.scale_factor()), 1.);
    desk.cx.read(|cx| {
        let panel = desk.panel.read(cx);
        let (_, live) = panel.family.as_ref().unwrap();
        let live = live.read(cx);
        let pictures = pictures::all(panel.own(cx), &live.shown());
        for (n, picture) in pictures.iter().enumerate() {
            let shapes = (picture.draw)(live.kept.bounds(n).unwrap());
            assert!(!shapes.is_empty(), "{n}");
            for shape in &shapes {
                let all = drawing::places(shape);
                let wide = |of: fn(&Pos) -> Pixels| {
                    let all = all.iter().map(of);
                    all.clone().max().unwrap() - all.min().unwrap()
                };
                let size = (wide(|at| at.x), wide(|at| at.y));
                assert!(size.0 >= px(1.) && size.1 >= px(1.), "{n}: {size:?}");
            }
        }
    });
    for grip in ["strum", "tilt", "line-grip-4261", "line-grip-4262"] {
        let size = desk.cx.debug_bounds(grip).expect(grip).size;
        assert!(size.width >= px(1.) && size.height >= px(1.), "{grip}");
    }
}
