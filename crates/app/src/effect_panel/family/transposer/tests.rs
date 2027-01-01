//! The Transposer window against the notes a region plays through it.

use super::*;
use family::homes::{self, Look};
use gpui::{Modifiers, MouseButton, TestAppContext};
use midi::bench::{Bench, held};
use midi::desk::Desk;
use moss_project_model::PlayNote;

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
                false,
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
}

/// The button of a row that is lit had two looks under the pointer then, which stopped the program.
#[gpui::test]
fn it_is_grey_while_it_is_off(cx: &mut TestAppContext) {
    let mut desk = open(cx, &[(MORE, SONG_KEY)]);
    let mut data = desk.cx.read(|cx| desk.panel.read(cx).data.clone());
    data.bypassed = true;
    let set = |panels: &mut Panels, cx: &mut Context<Panels>| panels.set_data(vec![data], cx);
    desk.panels.update(desk.cx, set);
    desk.paint();
    desk.with_shown(|_, shown| assert!(!shown.is_on));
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
    for index in 0..items.len() {
        let [plain, more] = selection(index);
        let (id, value) = if more.1 == 0. { plain } else { more };
        desk.set(&[(SCALE, if more.1 == 0. { plain.1 } else { 4. }), more]);
        desk.cx
            .read(|cx| assert_eq!(numbers.read(cx).value(SCALE_MENU), index as f64));
        let name = parameter(id).items().unwrap()[value as usize];
        assert_eq!(items[index], name);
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
    for id in TONES {
        desk.panels.update(desk.cx, |panels, cx| {
            panels.set_hands([((7, id), "Anna".into())].into(), cx);
        });
        desk.paint();
        assert!(desk.cx.debug_bounds(format!("hand-{id}").leak()).is_some());
    }
}
