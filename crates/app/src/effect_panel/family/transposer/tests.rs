//! The Transposer window against the notes a region plays through it.

use super::*;
use family::homes::{self, Look};
use gpui::{Modifiers, MouseButton, TestAppContext};
use midi::bench::{Bench, held, jumping, staggered_chord};
use midi::desk::{Desk, Hands};
use moss_project_model::{Performance, PlayNote, UndoScope};

fn looks() -> [Look; 4] {
    const VALUES: [&[(u16, f64)]; 4] = [
        &[(SCALE, 2.), (ROOT, 2.)],
        &[(MORE, SONG_KEY)],
        &[(MORE, OWN_NOTES), (TONES[6], 1.)],
        &[(MORE, SONG_KEY), (OUTSIDE, 2.)],
    ];
    VALUES.map(|values| Look {
        values,
        ..Look::default()
    })
}

#[gpui::test]
fn every_number_of_the_transposer_has_one_place(cx: &mut TestAppContext) {
    const TEST: &str = concat!(
        "effect_panel::family::transposer::tests::",
        "every_number_of_the_transposer_has_one_place"
    );
    assert_eq!(DEVICE.parameters().len(), 18);
    homes::every_number_has_one_home(TEST, DEVICE, &TRANSPOSER, &looks(), cx);
}

#[gpui::test]
fn nothing_of_the_transposer_vanishes_without_retina(cx: &mut TestAppContext) {
    homes::nothing_vanishes_without_retina(DEVICE, &TRANSPOSER, &looks(), cx);
    for look in looks() {
        let mut desk = open(cx, look.values);
        with_key(&mut desk.bench, signature("D minor"));
        desk.hear();
        let window = desk.cx.window_handle();
        desk.cx.simulate_window_scale_factor_change(window, 1.);
        desk.paint();
        desk.with_shown(|own, shown| {
            for picture in own.pictures(shown, LAYOUT) {
                let shapes = drawing::made_for(1., || (picture.draw)(live::bounds(picture.at)));
                assert!(!shapes.is_empty());
                for shape in &shapes {
                    let points = drawing::places(shape);
                    let width = |axis: fn(&Pos) -> Pixels| {
                        let all = points.iter().map(axis);
                        all.clone().max().unwrap() - all.min().unwrap()
                    };
                    assert!(width(|p| p.x) >= px(1.) && width(|p| p.y) >= px(1.));
                }
            }
        });
    }
}

fn open<'a>(cx: &'a mut TestAppContext, values: &[(u16, f64)]) -> Desk<'a, Transposer> {
    Desk::open(cx, (MidiEffect::Transposer, &TRANSPOSER), values)
}

fn presets() -> Vec<(&'static str, Vec<(u16, f64)>)> {
    let all = DEVICE.presets();
    assert_eq!(all.len(), 13);
    all.iter()
        .map(|preset| {
            (
                preset.name.as_ref(),
                preset.to_sound().unwrap().knobs.into_iter().collect(),
            )
        })
        .collect()
}

fn signature(name: &str) -> KeySignature {
    KeySignature::parse(name).unwrap()
}

fn with_key(bench: &mut Bench, key: KeySignature) {
    bench.keys = vec![(0, key)];
}

fn region(from: u8, count: u8, beat: f64) -> Vec<PlayNote> {
    (0..count)
        .map(|index| {
            let start = beat + f64::from(index) / 8.;
            held(from + index, start, start + 0.0625)
        })
        .collect()
}

fn at_start(sounds: &[PlayNote], start: Ticks) -> Option<u8> {
    let mut notes = sounds.iter().filter(|note| note.start == start);
    let key = notes.next().map(|note| note.key);
    assert!(notes.next().is_none(), "{start}: {sounds:?}");
    key
}

#[gpui::test]
fn a_note_held_across_a_key_change_keeps_its_first_key_after_a_seek(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[(MORE, SONG_KEY)]);
    desk.bench.keys = vec![
        (0, signature("D minor")),
        (TICKS_PER_QUARTER, signature("F# major")),
    ];
    desk.bench.notes = vec![held(66, 0., 3.)];
    desk.bench.play_from(1.5);
    desk.hear();

    desk.own(|own| {
        let [strike] = own.strikes.last.as_slice() else {
            panic!("expected one strike");
        };
        assert_eq!(strike.note.tick, 0);
        assert_eq!(strike.note.key, 66);
        let [out] = strike.out.as_slice() else {
            panic!("expected one output note");
        };
        let [sound] = own.strikes.sounds.as_slice() else {
            panic!("expected one sounding note");
        };
        assert_eq!((out.start, out.key), (sound.tick, sound.key));
        assert_eq!((out.start, out.key), (0, 65));
    });
}

#[gpui::test]
fn the_lines_go_where_the_notes_go(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[]);
    let usual = desk.bench.values.clone();
    let mut cases = presets();
    cases.extend([
        ("Two steps", vec![(BY, 5.), (MORE, SONG_KEY), (STEPS, 2.)]),
        (
            "Leave out",
            vec![
                (BY, -11.),
                (SCALE, 2.),
                (ROOT, 1.),
                (OUTSIDE, 2.),
                (STEPS, -3.),
            ],
        ),
        (
            "Own notes",
            vec![(BY, 24.), (MORE, OWN_NOTES), (TONES[6], 1.), (STEPS, 5.)],
        ),
        (
            "No tones",
            [(BY, -9.), (MORE, OWN_NOTES), (STEPS, 14.)]
                .into_iter()
                .chain(TONES.map(|id| (id, 0.)))
                .collect(),
        ),
        (
            "Off the keyboard",
            [(MORE, OWN_NOTES), (STEPS, 14.)]
                .into_iter()
                .chain(TONES.map(|id| (id, f64::from(u8::from(id == TONES[0])))))
                .collect(),
        ),
    ]);
    let mut score = Bench::new(MidiEffect::Transposer, &[]);
    score.notes = region(FROM, COUNT, 2.);
    desk.bench.beat = 2.;
    for key in [signature("D minor"), signature("Db major")] {
        with_key(&mut desk.bench, key);
        with_key(&mut score, key);
        for (name, knobs) in &cases {
            desk.bench.values.clone_from(&usual);
            desk.set(knobs);
            score.values.clone_from(&desk.bench.values);
            let after = score.sounds();
            score.values.insert(STEPS, 0.);
            let corrected = score.sounds();
            let map = desk.own(|own| (*own.map()).clone());
            let shifts: Vec<_> = score
                .notes
                .iter()
                .filter_map(|note| {
                    Some(f32::from(at_start(&after, note.start)?) - f32::from(note.key))
                })
                .collect();
            let mean = if shifts.is_empty() {
                score.values[&BY] as f32
            } else {
                shifts.iter().sum::<f32>() / shifts.len() as f32
            };
            let octave = (60. + 12. * (mean / 12.).round()).clamp(0., 96.) as u8;
            assert_eq!(map.lower().from, octave, "{name}, {key}");
            for (index, note) in score.notes.iter().enumerate() {
                let route = map.routes[index];
                let transposed = (f64::from(note.key) + score.values[&BY]) as u8;
                assert_eq!(
                    route.to,
                    at_start(&after, note.start),
                    "{name}, {key}, {}",
                    note.key
                );
                assert_eq!(
                    route.corrected,
                    at_start(&corrected, note.start) != Some(transposed),
                    "{name}, {key}, {}",
                    note.key,
                );
            }
        }
    }
}

#[gpui::test]
fn the_green_keys_are_the_tones_that_pass(cx: &mut TestAppContext) {
    use parts::notes::Look::Tone;

    let mut desk = open(cx, &[]);
    let usual = desk.bench.values.clone();
    let mut cases = presets();
    cases.push((
        "Own",
        vec![(MORE, OWN_NOTES), (TONES[1], 1.), (TONES[0], 0.)],
    ));
    cases.push((
        "Empty",
        [(MORE, OWN_NOTES)]
            .into_iter()
            .chain(TONES.map(|id| (id, 0.)))
            .collect(),
    ));
    let mut score = Bench::new(MidiEffect::Transposer, &[]);
    for key in [signature("D minor"), signature("Db major")] {
        with_key(&mut desk.bench, key);
        with_key(&mut score, key);
        for (name, knobs) in &cases {
            desk.bench.values.clone_from(&usual);
            desk.bench.values.extend(knobs.iter().copied());
            desk.set(&[(BY, 0.), (STEPS, 0.)]);
            let (from, green) = desk.own(|own| {
                let map = own.map();
                let marks = pictures::marks_below(&map);
                let green: Vec<_> = marks
                    .lit
                    .into_iter()
                    .filter_map(|(key, look)| (look == Tone).then_some(key))
                    .collect();
                (map.lower().from, green)
            });
            score.values.clone_from(&desk.bench.values);
            score.notes = region(from, 12, 0.);
            let after = score.sounds();
            let pass: Vec<_> = score
                .notes
                .iter()
                .filter(|note| at_start(&after, note.start) == Some(note.key))
                .map(|note| note.key)
                .collect();
            let tones: Vec<_> = if pass.len() == 12 {
                Vec::new()
            } else {
                pass.iter()
                    .copied()
                    .chain(pass.iter().map(|key| key + 12))
                    .collect()
            };
            assert_eq!(green, tones, "{name}, {key}");
        }
    }
}

#[gpui::test]
fn a_key_that_is_left_out_has_a_cross(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[(MORE, SONG_KEY), (OUTSIDE, 2.)]);
    with_key(&mut desk.bench, signature("D minor"));
    desk.hear();
    desk.own(|own| {
        let map = own.map();
        let lines = |key| {
            pictures::route_shapes(
                midi::Sheet::new(live::bounds(pictures::KEYBOARD), pictures::KEYBOARD, 532.),
                &map,
                key,
                true,
            )
        };
        let cut = lines(66);
        assert_eq!(cut.len(), 2);
        let bar = drawing::places(&cut[1]);
        let left = bar.iter().map(|p| p.x).min().unwrap();
        let right = bar.iter().map(|p| p.x).max().unwrap();
        assert_eq!(right - left, px(8.));
        assert!(bar.iter().all(|p| (p.y - px(199.)).abs() <= px(1.)));
        assert_eq!(lines(69).len(), 1);
    });
}

#[gpui::test]
fn all_numbers_at_both_ends_stay_in_the_stage(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[]);
    let usual = desk.bench.values.clone();
    for parameter in DEVICE.parameters().iter().chain(&*MENU) {
        let ends = match parameter.kind {
            Kind::Range { min, max, .. } => [min, max],
            Kind::Choice(items) | Kind::List { items, .. } => [0., items.len() as f64 - 1.],
            Kind::Switch => [0., 1.],
        };
        for value in ends {
            desk.bench.values.clone_from(&usual);
            if parameter.id == SCALE_MENU {
                desk.set(&selection(value as usize));
            } else {
                desk.set(&[(parameter.id, value)]);
            }
            let (x, y, w, h) = LAYOUT.stage();
            let inside = |(left, top, wide, high): Frame| {
                left >= x && top >= y && left + wide <= x + w && top + high <= y + h
            };
            desk.with_shown(|own, shown| {
                for (at, _) in own.words(shown, LAYOUT) {
                    assert!(inside(at), "{} {value}: {at:?}", parameter.name);
                }
                for picture in own.pictures(shown, LAYOUT) {
                    assert!(
                        inside(picture.at),
                        "{} {value}: {:?}",
                        parameter.name,
                        picture.at
                    );
                    let points = (picture.draw)(live::bounds(picture.at));
                    assert!(
                        points.iter().flat_map(drawing::places).all(|at| {
                            at.x >= px(x) && at.x <= px(x + w) && at.y >= px(y) && at.y <= px(y + h)
                        }),
                        "{} {value}",
                        parameter.name
                    );
                }
            });
        }
    }
}

#[gpui::test]
fn at_rest_it_draws_nothing(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[(MORE, SONG_KEY)]);
    with_key(&mut desk.bench, signature("G major"));
    desk.hear();
    desk.rest();
    let before = desk.made();
    desk.set(&[(OUTSIDE, 2.)]);
    let after = desk.made();
    let increase: usize = after
        .iter()
        .zip(before)
        .map(|(after, before)| after - before)
        .sum();
    assert_eq!(increase, 1);
    for _ in 0..10 {
        desk.hear();
    }
    assert_eq!(desk.made(), after);
    desk.bench.notes = vec![held(66, 0., 1.)];
    desk.play_to(0.5);
    assert_eq!(desk.made()[0], after[0], "a strike leaves the map cached");
    desk.play_to(2.);
    assert_eq!(desk.made()[0], after[0], "a release leaves the map cached");
    assert_eq!(desk.own(|own| own.strikes.state()), State::LastPlayed);
    desk.with_shown(|own, shown| {
        let picture = own.pictures(shown, LAYOUT).pop().unwrap();
        assert!((picture.draw)(live::bounds(picture.at)).is_empty());
    });
    assert!(desk.cx.debug_bounds("key-name-66").is_none());
    let before = desk.made();
    desk.set(&[(OUTSIDE, 0.)]);
    let after = desk.made();
    assert_eq!(after[0], before[0] + 1);
    assert_eq!(after[2], before[2]);
    for _ in 0..10 {
        desk.hear();
    }
    assert_eq!(desk.made(), after);
}

/// The button of a row that is lit had two looks under the pointer then, which stopped the program.
#[gpui::test]
fn it_is_grey_while_it_is_off(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[(MORE, SONG_KEY)]);
    desk.bench.notes = vec![held(66, 0., 1.)];
    desk.play_to(2.);
    let mut data = desk.cx.read(|cx| desk.panel.read(cx).data.clone());
    data.bypassed = true;
    let set = |panels: &mut Panels, cx: &mut Context<Panels>| panels.set_data(vec![data], cx);
    desk.panels.update(desk.cx, set);
    desk.paint();
    desk.with_shown(|own, shown| {
        assert!(!shown.is_on);
        // It shows what it would do, and not what was played last.
        let picture = own.pictures(shown, LAYOUT).pop().unwrap();
        assert!(!(picture.draw)(live::bounds(picture.at)).is_empty());
    });
}

#[gpui::test]
fn it_makes_no_chain_while_nothing_happens(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[(MORE, SONG_KEY)]);
    let asked = desk.bench.asked.get();
    for _ in 0..10 {
        desk.hear();
    }
    assert_eq!(desk.bench.asked.get(), asked);
}

#[gpui::test]
fn one_menu_turns_two_numbers(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[(MORE, 12.)]);
    let numbers = desk
        .cx
        .read(|cx| desk.panel.read(cx).numbers.clone().unwrap());
    let mut events = desk.cx.events(&desk.panels);
    let items = MENU[0].items().unwrap();
    assert_eq!(
        items
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        22
    );
    for (index, &item) in items.iter().enumerate() {
        let [plain, more] = selection(index);
        let (id, value) = if more.1 == 0. { plain } else { more };
        desk.set(&[(SCALE, if more.1 == 0. { plain.1 } else { 4. }), more]);
        desk.cx
            .read(|cx| assert_eq!(numbers.read(cx).value(SCALE_MENU), index as f64));
        let name = parameter(id).items().unwrap()[value as usize];
        assert_eq!(item, name);
        desk.cx.update(|w, cx| {
            numbers.update(cx, |p, cx| {
                p.apply(
                    SCALE_MENU,
                    crate::widgets::parameters::Press::Click,
                    Pos::default(),
                    w,
                    cx,
                );
            })
        });
        desk.paint();
        assert_eq!(
            desk.cx.debug_bounds("options").unwrap().size.height,
            px(320.)
        );
        let enter = family::tests::key("enter");
        numbers.update(desk.cx, |p, cx| assert!(p.menu_key(&enter, cx)));
        desk.cx.run_until_parked();
        let PanelEvent::Turn {
            mut knobs,
            finished,
            ..
        } = events.try_recv().unwrap()
        else {
            panic!("the scale turns both numbers");
        };
        knobs.sort_by_key(|(id, _)| *id);
        assert_eq!(knobs, [plain, more]);
        assert!(finished);
        desk.set(&[plain, more]);
        desk.cx
            .read(|cx| assert_eq!(numbers.read(cx).value(SCALE_MENU), index as f64));

        let at = desk.cx.debug_bounds("knob-1").unwrap().center();
        desk.cx
            .simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        desk.cx.run_until_parked();
        assert_eq!(
            events.try_recv().unwrap(),
            PanelEvent::OpenMenu {
                slot: 7,
                knob: id,
                at
            }
        );
        desk.cx
            .simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    }

    let at = desk.cx.debug_bounds("knob-1").unwrap().center();
    desk.cx.simulate_click(at, Modifiers::none());
    let up = family::tests::key("up");
    for _ in 1..items.len() {
        numbers.update(desk.cx, |p, cx| assert!(p.menu_key(&up, cx)));
    }
    desk.paint();
    let first = desk.cx.debug_bounds("option-0").unwrap();
    assert!(
        desk.cx
            .debug_bounds("options")
            .unwrap()
            .contains(&first.center())
    );
    let enter = family::tests::key("enter");
    numbers.update(desk.cx, |p, cx| assert!(p.menu_key(&enter, cx)));
    desk.cx.run_until_parked();
    let PanelEvent::Turn {
        knobs, finished, ..
    } = events.try_recv().unwrap()
    else {
        panic!("the menu returns to Chromatic");
    };
    assert_eq!(knobs, [(SCALE, 0.), (MORE, 0.)]);
    assert!(finished);
}

#[gpui::test]
fn with_song_key_the_root_is_that_of_the_song(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[(MORE, SONG_KEY), (ROOT, 6.)]);
    let [minor, flat] = [signature("D minor"), signature("Db major")];
    desk.bench.keys = vec![(0, minor), (TICKS_PER_QUARTER, flat)];
    for (beat, key, name) in [(0., minor, "D"), (1., flat, "D♭")] {
        desk.bench.beat = beat;
        desk.hear();
        assert_eq!(desk.own(|own| own.map().setting.song_key), key);
        assert_eq!(
            desk.own(|own| song_name(own.map().setting.song_key)),
            if key.is_minor() {
                t!("{tonic} minor", tonic = name)
            } else {
                t!("{tonic} major", tonic = name)
            }
        );
        assert!(desk.cx.debug_bounds("knob-3022").is_none());
        assert!(desk.cx.debug_bounds("transposer-song-key").is_some());
    }
    desk.set(&[(MORE, 0.)]);
    assert!(desk.cx.debug_bounds("knob-3022").is_some());
}

#[gpui::test]
fn each_tone_says_whose_hand_it_is_in(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[(MORE, OWN_NOTES), (BY, 12.)]);
    assert!(homes::said(desk.cx).contains(t!("Edit scale")));
    for id in TONES.into_iter().chain([BY]) {
        desk.panels.update(desk.cx, |panels, cx| {
            panels.set_hands([((7, id), "Anna".into())].into(), cx);
        });
        desk.paint();
        if id == BY {
            assert!(desk.cx.debug_bounds("hand-on-transpose").is_some());
            assert!(desk.cx.debug_bounds("tag-Transpose").is_some());
        } else {
            assert!(desk.cx.debug_bounds(format!("hand-{id}").leak()).is_some());
        }
    }
}

const MINOR: &[(u16, f64)] = &[(SCALE, 2.), (ROOT, 2.), (OUTSIDE, 2.)];
type ScaleHands<'a> = Hands<'a, Transposer>;

fn hands<'a>(cx: &'a mut TestAppContext, values: &[(u16, f64)]) -> ScaleHands<'a> {
    Hands::open(cx, (MidiEffect::Transposer, &TRANSPOSER), |desk, slot| {
        let knobs: Vec<_> = values
            .iter()
            .map(|&(id, value)| (id, Some(value)))
            .collect();
        desk.rig.turn_knobs(slot, &knobs).unwrap();
    })
}

fn click(hands: &mut ScaleHands, key: u8) {
    let keys = hands.own(|own| own.map().lower());
    let place = keys
        .place(live::bounds(pictures::BELOW), keys.from + key % 12)
        .unwrap();
    let at = hands.at(place.center().x.into(), f32::from(place.bottom()) - 5.);
    hands.down(at, Modifiers::none());
    hands.up(at);
}

fn score(hands: &ScaleHands, notes: &[PlayNote]) -> Vec<PlayNote> {
    let chain = hands.desk.rig.midi_chain_of(hands.slot).unwrap();
    let performance = Performance {
        notes: notes.to_vec(),
        ..Performance::default()
    };
    chain.score(&performance, [8 * TICKS_PER_QUARTER]).notes()
}

#[gpui::test]
fn the_first_click_takes_over_the_scale_in_one_step(cx: &mut TestAppContext) {
    let mut hands = hands(cx, MINOR);
    let notes = region(FROM, COUNT, 0.);
    let before = score(&hands, &notes);
    assert_eq!(before.len(), 14);
    assert_eq!(at_start(&before, notes[0].start), Some(60));
    let knobs = |hands: &ScaleHands| {
        hands
            .desk
            .rig
            .project()
            .slot(hands.slot)
            .unwrap()
            .knobs
            .clone()
    };
    let original = knobs(&hands);
    let steps = hands.history();
    click(&mut hands, 60);
    assert_eq!(hands.history(), steps + 1);
    assert_eq!(hands.desk.rig.knob(hands.slot, MORE), Some(OWN_NOTES));
    assert_eq!(hands.desk.rig.knob(hands.slot, SCALE), Some(0.));
    let after = score(&hands, &notes);
    for note in &notes {
        let was = at_start(&before, note.start);
        let want = if note.key % 12 == 0 { None } else { was };
        assert_eq!(at_start(&after, note.start), want, "{}", note.key);
    }
    hands.undo(UndoScope::Edits);
    assert_eq!(knobs(&hands), original);
    assert_eq!(score(&hands, &notes), before);
}

#[gpui::test]
fn a_second_click_writes_one_tone(cx: &mut TestAppContext) {
    let mut hands = hands(cx, MINOR);
    click(&mut hands, 60);
    let events = &hands.desk.effects.panels;
    let mut turns = hands.cx.events(events);
    let notes = region(FROM, COUNT, 0.);
    let before = score(&hands, &notes);
    let steps = hands.history();
    click(&mut hands, 62);
    assert_eq!(hands.history(), steps + 1);
    assert_eq!(
        turns.try_recv().unwrap(),
        PanelEvent::ChangeKnobs {
            slot: hands.slot.raw(),
            label: "Change Scale",
            knobs: vec![(TONES[2], 0.)],
        }
    );
    assert!(turns.try_recv().is_err());
    let after = score(&hands, &notes);
    assert_eq!(after.len(), before.len() - 2);
    assert!(after.iter().all(|note| note.key % 12 != 2));
    hands.undo(UndoScope::Edits);
    assert_eq!(score(&hands, &notes), before);
    assert_eq!(hands.desk.rig.knob(hands.slot, TONES[0]), Some(0.));
    assert_eq!(hands.desk.rig.knob(hands.slot, MORE), Some(OWN_NOTES));
}

#[gpui::test]
fn two_clicks_before_the_song_answers_are_two_tones(cx: &mut TestAppContext) {
    let mut hands = hands(cx, MINOR);
    let steps = hands.history();
    let keys = hands.own(|own| own.map().lower());
    for key in [60, 62] {
        let place = keys.place(live::bounds(pictures::BELOW), key).unwrap();
        let at = hands.at(place.center().x.into(), f32::from(place.bottom()) - 5.);
        hands.cx.simulate_click(at, Modifiers::none());
    }
    hands.settle();
    assert_eq!(hands.history(), steps + 2);
    let tones = TONES.map(|id| hands.desk.rig.knob(hands.slot, id).unwrap());
    assert_eq!(tones, [0., 0., 0., 0., 1., 1., 0., 1., 0., 1., 1., 0.]);
}

#[gpui::test]
fn a_click_plays_like_the_same_numbers_of_an_agent(cx: &mut TestAppContext) {
    let mut hands = hands(cx, MINOR);
    let notes = region(FROM, COUNT, 0.);
    let before = score(&hands, &notes);
    click(&mut hands, 60);
    let by_hand = score(&hands, &notes);
    assert_ne!(by_hand, before);
    hands.undo(UndoScope::Edits);
    let own = TONES.into_iter().enumerate().map(|(tone, id)| {
        (
            id,
            Some(f64::from(u8::from([2, 4, 5, 7, 9, 10].contains(&tone)))),
        )
    });
    let knobs: Vec<_> = own
        .chain([(SCALE, Some(0.)), (MORE, Some(OWN_NOTES))])
        .collect();
    let slot = hands.slot;
    hands.desk.rig.turn_knobs(slot, &knobs).unwrap();
    assert_eq!(score(&hands, &notes), by_hand);
}

#[gpui::test]
fn without_a_tone_nothing_is_corrected(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[(OUTSIDE, 2.), (STEPS, 2.)]);
    for key in FROM..FROM + 12 {
        click(&mut hands, key);
    }
    let notes = region(FROM, COUNT, 0.);
    let after = score(&hands, &notes);
    assert_eq!(after, notes);
    for id in TONES {
        assert_eq!(hands.desk.rig.knob(hands.slot, id), Some(0.));
    }
    hands.own(|own| {
        let map = own.map();
        let row = pictures::Row::new(
            map.setting,
            State::Example,
            &own.ways(&map, State::Example),
            true,
        );
        assert_eq!(row.hint, Some("No Tones · Unchanged"));
    });
}

#[gpui::test]
fn one_sets_a_scale_with_the_keys_alone(cx: &mut TestAppContext) {
    use crate::effect_panel::tests::name_in_focus;
    use family::tests::Whole;

    let (whole, cx) = Whole::open(cx, DEVICE, &TRANSPOSER, None);
    let frame = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        cx.update(|w, cx| whole.shell.update(cx, |shell, cx| shell.tick(w, cx)));
        cx.run_until_parked();
    };
    frame(cx);
    for _ in 0..24 {
        cx.simulate_keystrokes("tab");
        frame(cx);
        if name_in_focus(cx).starts_with("Edit scale") {
            break;
        }
    }
    assert_eq!(name_in_focus(cx), "Edit scale, C3, in the scale");
    cx.simulate_keystrokes("left down right right up left");
    frame(cx);
    assert_eq!(name_in_focus(cx), "Edit scale, C♯4, in the scale");
    cx.simulate_keystrokes("enter");
    frame(cx);
    let knobs = |cx: &gpui::VisualTestContext| {
        cx.read(|cx| {
            let session = whole.document.read(cx).session();
            TONES.map(|id| session.knob(whole.slot, id).unwrap())
        })
    };
    let expected = std::array::from_fn(|i| if i == 1 { 0. } else { 1. });
    assert_eq!(knobs(cx), expected);
    assert_eq!(name_in_focus(cx), "Edit scale, C♯4, not in the scale");
    whole.document.update(cx, |document, cx| {
        document.change(cx, |session| {
            session.turn_knobs(whole.slot, &[(BY, Some(12.))])
        });
    });
    frame(cx);
    assert_eq!(name_in_focus(cx), "Edit scale, C♯5, not in the scale");
    cx.simulate_keystrokes("backspace z");
    frame(cx);
    assert_eq!(knobs(cx), expected);
    // A click brings the keys here, also from a number that belongs to the window alone.
    for _ in 0..24 {
        cx.simulate_keystrokes("tab");
        frame(cx);
        let name = name_in_focus(cx);
        if name.starts_with("Scale") && !name.starts_with("Scale Steps") {
            break;
        }
    }
    assert!(name_in_focus(cx).starts_with("Scale"));
    let keys = Keys {
        from: 72,
        count: 24,
    };
    let key = keys
        .place(cx.debug_bounds(EDIT_SCALE).unwrap(), 74)
        .unwrap();
    let at = gpui::point(key.center().x, key.bottom() - px(5.));
    cx.simulate_click(at, Modifiers::none());
    frame(cx);
    cx.simulate_keystrokes("right");
    frame(cx);
    assert_eq!(name_in_focus(cx), "Edit scale, E♭4, in the scale");
    cx.simulate_keystrokes("space");
    frame(cx);
    assert!(cx.read(|cx| whole.document.read(cx).session().transport().playing));
    cx.simulate_keystrokes("space");
    whole.document.update(cx, |document, _| {
        document.session_mut().seek(2 * TICKS_PER_QUARTER);
    });
    frame(cx);
    let playhead =
        |cx: &gpui::VisualTestContext| cx.read(|cx| whole.document.read(cx).session().playhead());
    let before = playhead(cx);
    assert!(before > 0.);
    for (key, note) in [
        ("end", "B5"),
        ("home", "C4"),
        ("pageup", "C5"),
        ("pagedown", "C4"),
    ] {
        cx.simulate_keystrokes(key);
        frame(cx);
        assert_eq!(
            name_in_focus(cx),
            format!("Edit scale, {note}, in the scale")
        );
        assert_eq!(playhead(cx), before);
    }
    whole.close(cx);
}

#[gpui::test]
fn a_right_click_opens_the_menu_of_that_tone_at_the_pointer(cx: &mut TestAppContext) {
    let desk = open(cx, &[]);
    let mut events = desk.cx.events(&desk.panels);
    let bounds = desk.cx.debug_bounds(EDIT_SCALE).unwrap();
    let keys = desk.own(|own| own.map().lower());
    let at = keys.place(bounds, 66).unwrap().center();
    desk.cx
        .simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    desk.cx.run_until_parked();
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::OpenMenu {
            slot: 7,
            knob: TONES[6],
            at
        }
    );
    desk.cx
        .simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    desk.cx.simulate_click(at, Modifiers::none());
    desk.cx.run_until_parked();
    assert!(matches!(
        events.try_recv().unwrap(),
        PanelEvent::ChangeKnobs { .. }
    ));
    assert!(
        events.try_recv().is_err(),
        "clicking the scale makes no sound"
    );
    desk.cx
        .simulate_click(at - point(px(0.), px(122.)), Modifiers::none());
    desk.cx.run_until_parked();
    assert!(
        events.try_recv().is_err(),
        "the upper keyboard is display only"
    );
}

#[gpui::test]
fn a_held_note_keeps_its_way_when_the_key_changes(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[(MORE, SONG_KEY)]);
    desk.bench.keys = vec![
        (0, signature("D minor")),
        (TICKS_PER_QUARTER, signature("F# major")),
    ];
    desk.bench.notes = vec![held(66, 0., 3.), held(78, 1.25, 2.75)];
    let sounds = desk.bench.sounds();
    assert_eq!(at_start(&sounds, desk.bench.notes[0].start), Some(65));
    assert_eq!(at_start(&sounds, desk.bench.notes[1].start), Some(78));
    for (beat, expected) in [(0.25, 1), (1.1, 1), (1.5, 2)] {
        desk.play_to(beat);
        desk.own(|own| {
            let map = own.map();
            let ways = own.ways(&map, State::Playing);
            let lit = own.lit(&map, State::Playing, &ways);
            assert_eq!(ways.len(), expected);
            for (way, lit) in ways.iter().zip(lit) {
                let sounds = at_start(&sounds, way.note.tick);
                assert_eq!(way.to, sounds);
                assert_eq!(lit.lower, sounds);
                assert_eq!(way.corrected, sounds != Some(way.note.key));
            }
            let row = pictures::Row::new(map.setting, State::Playing, &ways, true);
            assert_eq!(row.pairs[0], ("F♯3".to_owned(), "F3".to_owned()));
            if expected == 2 {
                assert_eq!(row.pairs[1], ("F♯4".to_owned(), "F♯4".to_owned()));
            }
        });
    }
}

/// The window hears of the strike only after a curve has gone on.
#[test]
fn an_earlier_strike_says_whether_the_scale_has_moved_it_then() {
    let effect = MidiEffect::Transposer;
    let parameters = Face::Midi(effect).parameters();
    let of = parameters.iter().find(|p| p.id == BY).unwrap();
    let own = [(MORE, SONG_KEY)];
    for [before, now] in [[1., 0.], [0., 1.]] {
        let mut bench = Bench::new(effect, &own);
        let places = [before, now].map(|value| of.to_unit(value));
        bench.song = Some(jumping(effect, &own, BY, places));
        bench.notes = vec![held(60, 0., 2.)];
        let mut transposer = Transposer::default();
        transposer.hear(&bench.news(), Open::default());
        bench.values.insert(BY, now);
        bench.play_to(1.1);
        transposer.hear(&bench.news(), Open::default());
        // C is in the key of the song, and C sharp is not.
        assert_eq!(transposer.recent[&60].corrected, before == 1., "{before}");
    }
}

#[gpui::test]
fn a_held_note_takes_the_way_that_a_turned_knob_gives_it(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[]);
    desk.bench.notes = vec![held(60, 0., 4.)];
    desk.play_to(1.);
    for by in [12., 7.] {
        // The engine replaces the player and goes on from here.
        desk.bench.values.insert(BY, by);
        desk.bench.play_from(1.);
        desk.hear();
        desk.own(|own| {
            let map = own.map();
            let ways = own.ways(&map, State::Playing);
            let to = Some(60 + by as u8);
            assert_eq!(ways.iter().map(|way| way.to).collect::<Vec<_>>(), [to]);
            assert_eq!(own.strikes.sounds[0].key, 60 + by as u8);
            assert_eq!(own.recent[&60].to, to);
            assert_eq!(own.strikes.last.len(), 1);
        });
    }
}

#[gpui::test]
fn a_note_far_away_is_drawn_in_the_octave_that_is_there(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[(SCALE, 2.), (ROOT, 2.), (BY, 12.)]);
    desk.bench.notes = vec![held(102, 0., 2.)];
    let sounds = desk.bench.sounds();
    desk.play_to(0.5);
    desk.own(|own| {
        let map = own.map();
        let ways = own.ways(&map, State::Playing);
        let lit = own.lit(&map, State::Playing, &ways);
        assert_eq!(lit.len(), 1);
        let to = at_start(&sounds, 0).unwrap();
        assert_eq!(ways[0].to, Some(to));
        assert_eq!(lit[0].from, 78);
        assert_eq!(lit[0].lower, Some(to - 24));
        let row = pictures::Row::new(map.setting, State::Playing, &ways, true);
        assert_eq!(row.pairs, [("F♯6".to_owned(), name(to))]);
    });
    assert!(desk.cx.debug_bounds("key-name-78").is_none());
    assert!(desk.cx.debug_bounds("key-name-89").is_none());
    assert!(desk.cx.debug_bounds("key-name-72").is_some());
}

#[gpui::test]
fn five_held_notes_are_four_pairs_and_a_number(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[(MORE, SONG_KEY)]);
    with_key(&mut desk.bench, signature("D minor"));
    desk.bench.notes = [69, 64, 66, 62, 72].map(|key| held(key, 0., 2.)).into();
    let earlier = held(55, 0., 0.25);
    for note in &mut desk.bench.notes {
        note.start = TICKS_PER_QUARTER / 2;
    }
    desk.bench.notes.insert(0, earlier);
    let sounds = desk.bench.sounds();
    desk.play_to(1.);
    let row = |own: &Transposer| {
        let map = own.map();
        pictures::Row::new(
            map.setting,
            own.state(true),
            &own.ways(&map, own.state(true)),
            true,
        )
    };
    let playing = desk.own(row);
    assert_eq!(playing.more.as_deref(), Some("+1"));
    let pairs = [(62, 62), (64, 64), (66, 65), (69, 69)].map(|(key, to)| {
        assert!(
            sounds
                .iter()
                .any(|note| note.start == TICKS_PER_QUARTER / 2 && note.key == to)
        );
        (name(key), name(to))
    });
    assert_eq!(playing.pairs, pairs);
    desk.with_shown(|own, shown| {
        let map = own.map();
        let lit = own.lit(&map, State::Playing, &own.ways(&map, State::Playing)[..4]);
        let pieces = |picture: Picture| {
            let shapes = (picture.draw)(live::bounds(picture.at));
            let count = shapes.iter().map(|shape| drawing::places(shape).len());
            count.sum::<usize>()
        };
        let lit = pieces(pictures::playing(&map, lit, shown.is_on));
        let still = pieces(pictures::keyboards(&map, shown.is_on));
        assert!(lit > 0 && 3 * lit < still, "{lit} beside {still}");
    });
    desk.play_to(2.25);
    assert_eq!(desk.own(|own| own.strikes.state()), State::LastPlayed);
    let last = desk.own(row);
    assert_eq!(last.pairs, pairs);
    assert_eq!(last.more.as_deref(), Some("+1"));
}

#[gpui::test]
fn last_played_shows_every_way_of_a_chord_with_staggered_strikes(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[(BY, 12.)]);
    desk.bench.play_with_keys(1.5, &staggered_chord());
    desk.hear();
    desk.own(|own| {
        let state = own.state(true);
        assert_eq!(state, State::LastPlayed);
        let ways = own.ways(&own.map(), state);
        let pairs = ways.iter().map(|way| (way.note.key, way.to));
        assert_eq!(
            pairs.collect::<Vec<_>>(),
            [(60, Some(72)), (64, Some(76)), (67, Some(79))]
        );
    });
}

#[gpui::test]
fn the_grip_of_transpose_lies_under_the_hand(cx: &mut TestAppContext) {
    let mut hands = hands(cx, &[]);
    let panels = hands.desk.effects.panels.clone();
    let mut events = hands.cx.events(&panels);
    let value = |hands: &ScaleHands| hands.desk.rig.knob(hands.slot, BY).unwrap();
    let at = |hands: &ScaleHands, n| hands.at(pictures::ruler_x(n), pictures::RULER_Y);
    let mut old = 0;
    for n in [-24, -7, 0, 24] {
        let steps = hands.history();
        let (from, to) = (at(&hands, old), at(&hands, n));
        hands.down(from, Modifiers::none());
        hands.move_to(to);
        assert_eq!(value(&hands), f64::from(n));
        let grip = hands.cx.debug_bounds("transpose").unwrap().center();
        assert!((grip.x - to.x).abs() <= px(1.));
        assert_eq!(hands.history(), steps);
        let tag = hands.cx.debug_bounds("tag-Transpose").unwrap();
        if n == 24 {
            assert!(tag.right() < to.x);
        } else {
            assert!(tag.left() > to.x);
        }
        let mut turns = Vec::new();
        while let Ok(event) = events.try_recv() {
            turns.push(event);
        }
        assert!(turns.iter().any(|event| matches!(
            event,
            PanelEvent::Turn {
                finished: false,
                ..
            }
        )));
        assert!(
            turns
                .iter()
                .all(|event| !matches!(event, PanelEvent::Turn { finished: true, .. }))
        );
        hands.up(to);
        let mut turns = Vec::new();
        while let Ok(event) = events.try_recv() {
            turns.push(event);
        }
        assert!(
            matches!(turns.as_slice(), [PanelEvent::Turn { finished: true, knobs, .. }]
            if knobs.as_slice() == [(BY, f64::from(n))])
        );
        assert_eq!(hands.history(), steps + 1);
        assert_eq!(value(&hands), f64::from(n));
        old = n;
    }
    let steps = hands.history();
    let (from, to) = (at(&hands, old), at(&hands, -7));
    hands.down(from, Modifiers::none());
    hands.move_to(to);
    assert_eq!(value(&hands), -7.);
    hands
        .cx
        .update(|_, cx| panels.update(cx, |panels, cx| assert!(panels.escape(cx))));
    hands.settle();
    hands.up(to);
    assert_eq!(value(&hands), f64::from(old));
    assert_eq!(hands.history(), steps);
}

#[gpui::test]
fn a_pull_on_the_transpose_ruler_ends_when_the_song_changes(cx: &mut TestAppContext) {
    let desk = open(cx, &[]);
    let mut events = desk.cx.events(&desk.panels);
    let from = crate::effect_panel::tests::center(desk.cx, "transpose");
    let at = |n| from + gpui::point(px(pictures::ruler_x(n) - pictures::ruler_x(0)), px(0.));
    let button = MouseButton::Left;
    let none = Modifiers::none();
    desk.cx.simulate_mouse_down(from, button, none);
    desk.cx.simulate_mouse_move(at(12), button, none);
    assert!(matches!(
        events.try_recv().unwrap(),
        PanelEvent::Turn { knobs, finished: false, .. } if knobs == [(BY, 12.)]
    ));

    desk.panels
        .update(desk.cx, |panels, cx| panels.song_changed(cx));
    desk.cx.simulate_mouse_move(at(5), button, none);
    desk.cx.simulate_mouse_up(at(5), button, none);
    while let Ok(event) = events.try_recv() {
        assert!(!matches!(event, PanelEvent::Turn { .. }), "{event:?}");
    }
}
