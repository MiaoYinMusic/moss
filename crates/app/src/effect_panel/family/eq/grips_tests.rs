//! Compare the EQ grips and caption with the hand and the engine.

use super::caption::{self, Caption};
use super::grips::{self, Node, RANGE, THRESHOLD};
use super::plot::{BOTTOM, Curves, LEFT, Plot, RIGHT, TOP, value};
use super::plot_tests::presets;
use super::tests::{BAND, POINTS, SLOT, open, paint, set, turn};
use super::*;
use crate::effect_panel::family::ask_tests::Desk;
use crate::effect_panel::tests::{center, click, double, name_in_focus};
use crate::presenters::effects::{self, Effects};
use crate::widgets::parameters::{Handle, Movement};
use gpui::{Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext};
use moss_project_model::UndoScope;

const RATE: f64 = 48_000.;
const LEFT_BUTTON: MouseButton = MouseButton::Left;

fn points(x: f64, y: f64) -> Pos {
    point(px(x as f32), px(y as f32))
}

fn near(actual: f64, expected: f64, name: &str) {
    assert!(
        (actual - expected).abs() <= 2.,
        "{name}: {actual} vs {expected}"
    );
}

fn at_end(parameter: &Parameter, value: f64) -> bool {
    value == parameter.from_unit(0.) || value == parameter.from_unit(1.)
}

fn exercise(
    params: &Parameters,
    original: &Curves,
    mut drag: Box<Movement>,
    across: bool,
    mut visit: impl FnMut(&Curves, f64),
) {
    let mut settings = original.clone();
    let mut last = Pos::default();
    let mut turns = Vec::new();
    for delta in [
        -10., -20., -30., -40., -30., -20., -10., 0., 10., 20., 30., 40., 30., 20., 10., 0.,
    ] {
        let travel = if across {
            points(delta, 0.)
        } else {
            points(0., delta)
        };
        turns = drag(params, travel - last, travel, &turns);
        last = travel;
        let mut values = settings.values.clone();
        values.extend(turns.iter().copied());
        settings.update(&values, RATE, [0.; 8]);
        visit(&settings, delta);
    }
}

#[gpui::test]
fn each_grip_of_the_eq_stays_under_the_hand(cx: &mut TestAppContext) {
    let params = cx.update(|cx| cx.new(|cx| Parameters::new(Effect::Eq.parameters(), cx)));
    for (preset, values) in presets() {
        for (scale_db, amount) in [
            (12., value(&values, AMOUNT)),
            (6., value(&values, AMOUNT)),
            (12., 50.),
            (6., 50.),
        ] {
            let mut values = values.clone();
            values.insert(AMOUNT, amount);
            let plot = Plot { scale_db };
            let original = Curves::new(&values, RATE);
            params.update(cx, |p, _| {
                p.sync(&values, &Default::default());
            });
            cx.read(|cx| {
                let params = params.read(cx);
                for (i, band) in BANDS.into_iter().enumerate() {
                    let at = plot::places(&original, None, plot, i, None);
                    let (x, _) = at.points[i];
                    let name = format!("{preset}, band {}, ±{scale_db} dB", i + 1);
                    let node = Node::new(&values, band, plot);
                    exercise(params, &original, node.drag(), true, |settings, dx| {
                        let shown =
                            plot::places(settings, None, plot, i, Some((&values, band.frequency)));
                        near(shown.points[i].0, (x + dx).clamp(LEFT, RIGHT), &name);
                    });

                    if let Some(&id) = node.ids().get(1) {
                        exercise(params, &original, node.drag(), false, |settings, dy| {
                            let shown = plot::places(
                                settings,
                                None,
                                plot,
                                i,
                                Some((&values, band.frequency)),
                            );
                            let start = value(&values, id);
                            let number = value(&settings.values, id);
                            let p = params.parameter(id);
                            if id == band.q {
                                let target =
                                    p.clamp(start * 10_f64.powf(-dy * scale_db / (88. * 20.)));
                                assert!((number - target).abs() < 1e-8, "{name}");
                                let frequency = value(&settings.values, band.frequency);
                                let response = settings.set.band(i, frequency);
                                let on = value(&values, band.on) != 0.;
                                let linear = original.set.band(i, frequency) - dy * scale_db / 88.;
                                // The analogue inverse need not match a digital cut's change
                                // at the cutoff. Check the pointer for the linear part and the
                                // engine response for the nonlinear part.
                                let follows = on
                                    && !at_end(p, number)
                                    && (response - linear).abs() < scale_db / 88.;
                                let expected = if follows {
                                    plot.y(original.set.band(i, frequency)) + dy
                                } else {
                                    plot.y(response)
                                };
                                near(shown.points[i].1, expected.clamp(TOP, BOTTOM), &name);
                            } else if amount > 0. && !at_end(p, number) {
                                // On the first move the stored Gain of an off band takes effect.
                                let enabled_y = 139. - 88. * original.set.gain(i) / scale_db;
                                near(
                                    shown.points[i].1,
                                    (enabled_y + dy).clamp(TOP, BOTTOM),
                                    &name,
                                );
                            }
                        });
                    }

                    for (side, tip) in at.shoulders.into_iter().enumerate() {
                        let Some((x, y)) = tip else { continue };
                        let pull = grips::shoulder(&values, band, side, (x, y));
                        exercise(params, &original, pull.drag(), true, |settings, dx| {
                            let shown =
                                plot::places(settings, None, plot, i, Some((&values, band.q)));
                            let (now_x, now_y) =
                                shown.shoulders[side].expect("the shoulder in the hand");
                            let q = value(&settings.values, band.q);
                            let parameter = params.parameter(band.q);
                            let side = if side == 0 { -1. } else { 1. };
                            let touch = at.points[i].0 + side * 25.;
                            let expected = if side < 0. {
                                (x + dx).min(touch)
                            } else {
                                (x + dx).max(touch)
                            };
                            // A shoulder cannot come closer than 25 points to the node.
                            if !at_end(parameter, q) {
                                near(now_x, expected.clamp(LEFT, RIGHT), &name);
                            }
                            near(now_y, y, &name);
                        });
                    }
                    if let Some(range) = at.range {
                        let pull = grips::range(&values, band, plot, range.at);
                        exercise(params, &original, pull.drag(), false, |settings, dy| {
                            let shown =
                                plot::places(settings, None, plot, i, Some((&values, band.range)));
                            let now = shown.range.expect("the Range in the hand");
                            near(now.at.0, range.at.0, &name);
                            let value = value(&settings.values, band.range);
                            let p = params.parameter(band.range);
                            if !at_end(p, value) {
                                let raw = plot.y(original.set.gain(i) + original.set.range(i));
                                near(now.at.1, (raw + dy).clamp(TOP, BOTTOM), &name);
                            }
                        });
                    }
                }
            });
        }
    }
}

#[gpui::test]
fn the_caption_covers_no_point_and_no_curve(cx: &mut TestAppContext) {
    let params = cx.update(|cx| cx.new(|cx| Parameters::new(Effect::Eq.parameters(), cx)));
    let mut found = 0;
    let mut cases = 0;
    let plot = Plot { scale_db: 12. };
    for (preset, values) in presets() {
        for (i, band) in BANDS.into_iter().enumerate() {
            for pulled in [false, true] {
                let mut settings = Curves::new(&values, RATE);
                let mut numbers = values.clone();
                if pulled {
                    params.update(cx, |p, _| {
                        p.sync(&values, &Default::default());
                    });
                    let node = Node::new(&values, band, plot);
                    numbers.extend(cx.read(|cx| {
                        node.drag()(params.read(cx), points(18., -20.), points(18., -20.), &[])
                    }));
                    settings.update(&numbers, RATE, [0.; 8]);
                }
                params.update(cx, |p, _| {
                    p.sync(&numbers, &Default::default());
                });
                let places = plot::places(
                    &settings,
                    None,
                    plot,
                    i,
                    pulled.then_some((&values, band.frequency)),
                );
                let width = cx
                    .read(|cx| Caption::new(params.read(cx), &settings, band, true, None).width());
                cases += 1;
                let taken = caption::taken(&settings, &places, plot, i);
                let paths = caption::paths(&settings, i);
                let Some((left, top)) =
                    caption::caption_place(width, places.points[i], &taken, &paths, plot)
                else {
                    continue;
                };
                found += 1;
                let right = left + width;
                let bottom = top + 20.;
                assert!(left >= LEFT && right <= RIGHT + 1e-8 && top >= TOP && bottom <= BOTTOM);
                for (x, y) in places.taken().chain(places.range.map(|range| range.end)) {
                    assert!(x < left - 12. || x > right + 12. || y < top - 12. || y > bottom + 12.);
                }
                let travel = std::array::from_fn(|i| {
                    if value(&numbers, BANDS[i].on) == 0. {
                        0.
                    } else {
                        settings.set.range(i)
                    }
                });
                let full = settings.set.moved(travel);
                let mut own_travel = [0.; 8];
                own_travel[i] = travel[i];
                let own_full = settings.set.moved(own_travel);
                let clear = |db| {
                    let y = plot.y(db);
                    assert!(
                        y < top || y > bottom,
                        "{preset}, band {}: y={y}, caption={top}..{bottom}",
                        i + 1
                    );
                };
                for step in 0..=width.ceil() as u32 {
                    let hz = plot::hz((left + f64::from(step)).min(right));
                    for &(channels, _) in &settings.sums {
                        clear(settings.set.sum(channels, hz));
                        clear(full.sum(channels, hz));
                    }
                    if settings.set.is_heard(i) {
                        clear(settings.set.band(i, hz));
                    }
                    if travel[i] != 0. {
                        clear(own_full.band(i, hz));
                    }
                }
            }
        }
    }
    assert!(found * 10 >= cases * 9, "{found} of {cases} captions");
}

fn press(cx: &mut VisualTestContext, key: &'static str) -> Pos {
    let at = center(cx, key);
    cx.simulate_mouse_down(at, LEFT_BUTTON, Modifiers::none());
    paint(cx);
    at
}

fn drag(cx: &mut VisualTestContext, to: Pos) {
    cx.simulate_mouse_move(to, LEFT_BUTTON, Modifiers::none());
    paint(cx);
}

fn up(cx: &mut VisualTestContext, at: Pos) {
    cx.simulate_mouse_up(at, LEFT_BUTTON, Modifiers::none());
    paint(cx);
}

#[gpui::test]
fn pulling_a_band_that_is_off_turns_it_on_and_escape_turns_it_off_again(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    set(&panels, &[(BAND.on, 0.)], cx);
    let mut events = cx.events(&panels);
    let at = press(cx, "point-5");
    assert!(events.try_recv().is_err());
    let to = at + points(30., -20.);
    drag(cx, to);
    let PanelEvent::Turn {
        knobs: preview,
        finished: false,
        ..
    } = events.try_recv().unwrap()
    else {
        panic!("preview")
    };
    assert!(preview.contains(&(BAND.on, 1.)));
    assert!(
        preview
            .iter()
            .any(|&(id, v)| id == BAND.frequency && v > 1500.)
    );
    assert!(preview.iter().any(|&(id, v)| id == BAND.gain && v > 0.));
    panels.update(cx, |p, cx| assert!(p.escape(cx)));
    paint(cx);
    let PanelEvent::LetGo { knobs, .. } = events.try_recv().unwrap() else {
        panic!("cancel")
    };
    assert_eq!(knobs, [BAND.frequency, BAND.gain, BAND.on]);
    up(cx, to);
    assert!(events.try_recv().is_err());
    cx.read(|cx| {
        let p = panel.read(cx).parameters.read(cx);
        assert_eq!(p.value(BAND.on), 0.);
        assert_eq!(p.value(BAND.frequency), 1500.);
        assert_eq!(p.value(BAND.gain), 0.);
    });
    let at = press(cx, "point-5");
    let to = at + points(30., -20.);
    drag(cx, to);
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::Turn {
            slot: SLOT,
            knobs: preview.clone(),
            finished: false,
        }
    );
    up(cx, to);
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::Turn {
            slot: SLOT,
            knobs: preview,
            finished: true,
        }
    );
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn beyond_the_limits_of_the_engine_a_grip_still_follows_the_hand(cx: &mut TestAppContext) {
    let params = cx.update(|cx| cx.new(|cx| Parameters::new(Effect::Eq.parameters(), cx)));
    let plot = Plot { scale_db: 12. };
    let tilt = f64::from(EqType::Tilt as u8);
    for (own, is_range) in [
        ([(AMOUNT, 200.), (BAND.gain, -12.), (BAND.range, 20.)], true),
        ([(AMOUNT, 100.), (BAND.gain, 24.), (BAND.kind, tilt)], false),
    ] {
        let mut values = cx.read(|cx| params.read(cx).values().clone());
        values.extend(own);
        params.update(cx, |p, _| p.sync(&values, &Default::default()));
        let place = |values: &BTreeMap<u16, f64>| {
            let places = plot::places(&Curves::new(values, RATE), None, plot, index(BAND), None);
            if is_range {
                places.range.unwrap().at
            } else {
                places.points[index(BAND)]
            }
        };
        let from = place(&values);
        let mut drag = if is_range {
            grips::range(&values, BAND, plot, from).drag()
        } else {
            Node::new(&values, BAND, plot).drag()
        };
        let travel = points(0., 22.);
        let turned = cx.read(|cx| drag(params.read(cx), travel, travel, &[]));
        values.extend(turned.clone());
        near(place(&values).1, from.1 + 22., &format!("{own:?}"));

        let away = points(0., -22.);
        let back = cx.read(|cx| drag(params.read(cx), away, points(5., 0.), &turned));
        let id = if is_range { BAND.range } else { BAND.gain };
        assert!(back.contains(&(id, own.iter().find(|own| own.0 == id).unwrap().1)));
    }
}

#[gpui::test]
fn a_pull_that_turns_nothing_leaves_a_cut_off(cx: &mut TestAppContext) {
    let params = cx.update(|cx| cx.new(|cx| Parameters::new(Effect::Eq.parameters(), cx)));
    let mut values = cx.read(|cx| params.read(cx).values().clone());
    values.extend([
        (BAND.on, 0.),
        (BAND.kind, f64::from(EqType::LowCut as u8)),
        (BAND.slope, parameter(BAND.slope).value_of(0)),
    ]);
    params.update(cx, |p, _| p.sync(&values, &Default::default()));
    let mut drag = Node::new(&values, BAND, Plot { scale_db: 12. }).drag();
    cx.read(|cx| {
        let params = params.read(cx);
        let (up, aside) = (points(0., -22.), points(10., -22.));
        assert_eq!(drag(params, up, up, &[]), []);
        let turns = drag(params, points(10., 0.), aside, &[]);
        assert!(turns.contains(&(BAND.on, 1.)));
    });
}

#[gpui::test]
fn amount_0_still_lets_one_pull_the_gain(cx: &mut TestAppContext) {
    let (panels, _, cx) = open(cx);
    set(&panels, &[(AMOUNT, 0.)], cx);
    let mut events = cx.events(&panels);
    let at = press(cx, "point-5");
    let to = at + points(0., -22.);
    drag(cx, to);
    up(cx, to);
    for finished in [false, true] {
        assert_eq!(
            events.try_recv().unwrap(),
            PanelEvent::Turn {
                slot: SLOT,
                knobs: vec![(BAND.gain, 3.)],
                finished,
            }
        );
    }
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn eight_bands_at_one_frequency_can_all_be_pressed(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    let same: Vec<_> = BANDS
        .into_iter()
        .flat_map(|band| {
            [
                (band.kind, 0.),
                (band.gain, 0.),
                (band.frequency, 1_000.),
                (band.on, 1.),
            ]
        })
        .collect();
    let mut events = cx.events(&panels);
    for (i, band) in BANDS.into_iter().enumerate() {
        set(&panels, &same, cx);
        let at = press(cx, POINTS[i]);
        up(cx, at);
        assert_eq!(cx.read(|cx| chosen(panel.read(cx).open)), band);
        assert!(events.try_recv().is_err());
        // For a passive point this is now the centre of a different band.
        cx.simulate_event(MouseDownEvent {
            position: at,
            button: LEFT_BUTTON,
            click_count: 2,
            modifiers: Modifiers::none(),
            first_mouse: false,
        });
        up(cx, at);
        assert_eq!(cx.read(|cx| chosen(panel.read(cx).open)), band);
        assert!(
            cx.debug_bounds(format!("field-{}", band.frequency).leak())
                .is_some()
        );
        cx.simulate_input("3.2k");
        cx.simulate_keystrokes("enter");
        assert_eq!(
            events.try_recv().unwrap(),
            turn(SLOT, band.frequency, 3_200.)
        );
        assert!(events.try_recv().is_err());
    }
}

fn tab_to_points(panel: &Entity<Panel>, cx: &mut VisualTestContext) {
    let params = cx.read(|cx| panel.read(cx).parameters.clone());
    let focus = cx.read(|cx| params.read(cx).stop_focus("points", cx));
    for _ in 0..32 {
        if cx.update(|w, _| focus.is_focused(w)) {
            return;
        }
        cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
        paint(cx);
    }
    panic!("Tab did not reach the points");
}

#[gpui::test]
fn delete_switches_the_chosen_band_off_and_is_one_step(cx: &mut TestAppContext) {
    let (mut desk, _) = Desk::with(Instrument::Synth, cx);
    let slot = desk
        .rig
        .insert_effect(desk.track, Effect::Eq, None)
        .unwrap();
    let history = desk.rig.editor().history_len();
    let data = effects::panel(&desk.rig, slot).unwrap();
    let (panels, cx) = cx.add_window_view(|_, cx| {
        let mut panels = Panels::default();
        panels.open_as(data, Some(&EQ), cx);
        panels
    });
    cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + 480.)));
    paint(cx);
    let panel = cx.read(|cx| panels.read(cx).get(slot.raw()).unwrap().panel.clone());
    tab_to_points(&panel, cx);
    let mut events = cx.events(&panels);
    cx.simulate_keystrokes("delete backspace");
    let event = events.try_recv().unwrap();
    assert_eq!(event, turn(slot.raw(), BAND.on, 0.));
    assert!(events.try_recv().is_err());
    Effects::event(&mut desk.rig, &event).unwrap();
    assert_eq!(desk.rig.setting(slot, BAND.on), Some(0.));
    assert_eq!(desk.rig.editor().history_len(), history + 1);
    desk.rig.undo(UndoScope::Everything).unwrap();
    assert_ne!(desk.rig.setting(slot, BAND.on), Some(0.));
}

#[gpui::test]
fn the_points_share_one_stop_for_arrows_and_the_frequency_field(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    tab_to_points(&panel, cx);
    let mut events = cx.events(&panels);
    cx.simulate_keystrokes("right");
    paint(cx);
    assert_eq!(name_in_focus(cx), "Band 6, Bell");
    cx.simulate_keystrokes("right right right");
    paint(cx);
    assert_eq!(cx.read(|cx| chosen(panel.read(cx).open)), BANDS[7]);
    cx.simulate_keystrokes("left left left");
    paint(cx);
    assert_eq!(name_in_focus(cx), "Band 5, Bell");
    assert!(events.try_recv().is_err());

    let read =
        |id, cx: &VisualTestContext| cx.read(|cx| panel.read(cx).parameters.read(cx).value(id));
    for (key, id, fraction) in [
        ("up", BAND.gain, 0.01),
        ("shift-down", BAND.gain, -0.001),
        ("alt-up", BAND.q, 0.01),
        ("alt-shift-down", BAND.q, -0.001),
        ("pageup", BAND.gain, 0.1),
        ("pagedown", BAND.gain, -0.1),
    ] {
        let p = parameter(id);
        let expected = p.from_unit(p.to_unit(read(id, cx)) + fraction);
        cx.simulate_keystrokes(key);
        let PanelEvent::Turn {
            knobs,
            finished: true,
            ..
        } = events.try_recv().unwrap()
        else {
            panic!("{key}")
        };
        assert_eq!(knobs[0].0, id);
        assert!((knobs[0].1 - expected).abs() < 1e-10);
    }
    for (key, unit) in [("home", 0.), ("end", 1.)] {
        cx.simulate_keystrokes(key);
        assert_eq!(
            events.try_recv().unwrap(),
            turn(SLOT, BAND.gain, parameter(BAND.gain).from_unit(unit))
        );
    }
    cx.simulate_keystrokes("alt-backspace");
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::Reset {
            slot: SLOT,
            knobs: vec![BAND.gain]
        }
    );
    cx.simulate_keystrokes("enter");
    paint(cx);
    assert!(cx.debug_bounds("field-501").is_some());
    cx.simulate_input("3.2k");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        events.try_recv().unwrap(),
        turn(SLOT, BAND.frequency, 3_200.)
    );
    paint(cx);
    assert_eq!(name_in_focus(cx), "Band 5, Bell");
    set(&panels, &[(BAND.kind, 5.)], cx);
    cx.simulate_keystrokes("up");
    assert!(events.try_recv().is_err(), "a notch has no vertical turn");
}

#[gpui::test]
fn the_mark_of_the_threshold_stays_under_the_hand(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    let mut events = cx.events(&panels);
    let at = press(cx, THRESHOLD);
    let to = at + points(40., 0.);
    drag(cx, to);
    let mark = center(cx, THRESHOLD);
    near(
        f64::from(mark.x / px(1.)),
        f64::from(to.x / px(1.)),
        "threshold grip",
    );
    let db = cx.read(|cx| {
        let panel = panel.read(cx);
        let (_, live) = panel.family.as_ref().unwrap();
        let shown = live.read(cx).shown();
        let thickness = panel.own::<Eq>(cx).pictures(&shown, LAYOUT).pop().unwrap();
        let (x, y, w, h) = thickness.at;
        let bounds = Rect::new(point(px(x), px(y)), size(px(w), px(h)));
        let shapes = (thickness.draw)(bounds);
        let mark = shapes.last().unwrap();
        let xs: Vec<_> = drawing::places(mark)
            .into_iter()
            .map(|p| f64::from(p.x / px(1.)))
            .collect();
        let middle = (xs.iter().copied().fold(f64::INFINITY, f64::min)
            + xs.iter().copied().fold(f64::NEG_INFINITY, f64::max))
            / 2.;
        near(
            middle - f64::from(bounds.left() / px(1.)),
            103. + 40.,
            "painted Threshold mark",
        );
        shown.values[&BAND.threshold]
    });
    assert_eq!(db, -9.);
    up(cx, to);
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::Turn {
            slot: SLOT,
            knobs: vec![(BAND.threshold, -9.)],
            finished: false
        }
    );
    assert_eq!(events.try_recv().unwrap(), turn(SLOT, BAND.threshold, -9.));
}

#[gpui::test]
fn another_hand_is_violet_on_the_points_shoulders_and_range(cx: &mut TestAppContext) {
    let (panels, _, cx) = open(cx);
    set(
        &panels,
        &[(BAND.gain, 4.), (BAND.range, -6.), (BAND.q, 2.)],
        cx,
    );
    let keys = [
        "hand-on-point-5",
        "hand-on-q-left",
        "hand-on-q-right",
        "hand-on-range",
    ];
    assert!(keys.iter().all(|key| cx.debug_bounds(key).is_none()));
    let hands = [BAND.frequency, BAND.q, BAND.range]
        .map(|id| ((SLOT, id), "Anna".into()))
        .into();
    panels.update(cx, |p, cx| p.set_hands(hands, cx));
    paint(cx);
    assert!(keys.iter().all(|key| cx.debug_bounds(key).is_some()));
    click(cx, "band-3");
    paint(cx);
    assert!(cx.debug_bounds("hand-on-point-5").is_some());
}

#[gpui::test]
fn another_type_in_the_middle_of_a_pull_leaves_only_the_frequency_in_the_hand(
    cx: &mut TestAppContext,
) {
    let (panels, panel, cx) = open(cx);
    let at = press(cx, "point-5");
    drag(cx, at + points(0., -22.));
    set(&panels, &[(BAND.kind, 5.)], cx);
    let to = at + points(30., -44.);
    drag(cx, to);
    up(cx, to);
    let read = |id| cx.read(|cx| panel.read(cx).parameters.read(cx).value(id));
    assert_eq!(read(BAND.gain), 3., "a notch has none that goes on");
    assert!(read(BAND.frequency) > 1_500.);
}

#[gpui::test]
fn a_point_wheel_turns_frequency_and_each_axis_stays_written_until_release(
    cx: &mut TestAppContext,
) {
    let (panels, panel, cx) = open(cx);
    let mut events = cx.events(&panels);
    let at = center(cx, "point-5");
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Lines(point(0., 1.)),
        ..Default::default()
    });
    let PanelEvent::Turn {
        knobs,
        finished: true,
        ..
    } = events.try_recv().unwrap()
    else {
        panic!("one wheel turn")
    };
    let [(id, frequency)] = knobs[..] else {
        panic!("one number")
    };
    assert_eq!(id, BAND.frequency);
    assert_ne!(frequency, 1_500.);

    paint(cx);
    let at = press(cx, "point-5");
    drag(cx, at + points(18., 0.));
    let PanelEvent::Turn {
        knobs,
        finished: false,
        ..
    } = events.try_recv().unwrap()
    else {
        panic!("Frequency preview")
    };
    assert_eq!(knobs.len(), 1);
    assert_eq!(knobs[0].0, BAND.frequency);
    let to = at + points(0., -11.);
    drag(cx, to);
    let PanelEvent::Turn {
        knobs,
        finished: false,
        ..
    } = events.try_recv().unwrap()
    else {
        panic!("two axes")
    };
    assert_eq!(knobs, [(BAND.frequency, frequency), (BAND.gain, 1.5)]);
    up(cx, to);
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::Turn {
            slot: SLOT,
            knobs,
            finished: true
        }
    );
    assert_eq!(cx.read(|cx| chosen(panel.read(cx).open)), BAND);
}

#[gpui::test]
fn double_clicking_a_point_types_its_frequency(cx: &mut TestAppContext) {
    let (panels, _, cx) = open(cx);
    let mut events = cx.events(&panels);
    double(cx, "point-5");
    paint(cx);
    assert!(cx.debug_bounds("field-501").is_some());
    assert!(events.try_recv().is_err());
    cx.simulate_input("3.2 kHz");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        events.try_recv().unwrap(),
        turn(SLOT, BAND.frequency, 3200.)
    );
}

#[gpui::test]
fn a_horizontal_band_drag_leaves_a_collaborators_q_alone(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    let notch = f64::from(EqType::Notch as u8);
    let cut = f64::from(EqType::HighCut as u8);
    let usual = EqType::HighCut.usual_q();
    set(&panels, &[(BAND.kind, notch), (BAND.q, 10.)], cx);
    let mut events = cx.events(&panels);
    let start = press(cx, "point-5");
    let frequency = |event, finished| {
        let PanelEvent::Turn {
            knobs,
            finished: done,
            ..
        } = event
        else {
            panic!("expected a turn");
        };
        assert_eq!(done, finished);
        assert_eq!(knobs.len(), 1);
        assert_eq!(knobs[0].0, BAND.frequency);
        knobs[0].1
    };
    drag(cx, start + points(15., 0.));
    let first = frequency(events.try_recv().unwrap(), false);
    set(&panels, &[(BAND.kind, cut), (BAND.q, usual)], cx);
    let end = start + points(30., 0.);
    drag(cx, end);
    let second = frequency(events.try_recv().unwrap(), false);
    assert!(second > first && first > 1500.);
    up(cx, end);
    assert_eq!(frequency(events.try_recv().unwrap(), true), second);
    cx.read(|cx| {
        let params = panel.read(cx).parameters.read(cx);
        assert_eq!(params.value(BAND.kind), cut);
        assert_eq!(params.value(BAND.q), usual);
    });
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn a_vertical_band_drag_keeps_turning_gain_when_it_comes_back(cx: &mut TestAppContext) {
    let (panels, panel, cx) = open(cx);
    let mut events = cx.events(&panels);
    let start = press(cx, "point-5");
    set(&panels, &[(BAND.frequency, 300.), (BAND.q, 1.5)], cx);
    cx.read(|cx| {
        let params = panel.read(cx).parameters.read(cx);
        assert_eq!(params.value(BAND.frequency), 1500.);
        assert_eq!(params.value(BAND.q), 1.5);
    });
    drag(cx, start + points(0., -22.));
    let gain = |event| {
        let PanelEvent::Turn {
            knobs,
            finished: false,
            ..
        } = event
        else {
            panic!("expected a preview");
        };
        assert_eq!(knobs.len(), 1);
        assert_eq!(knobs[0].0, BAND.gain);
        knobs[0].1
    };
    assert_eq!(gain(events.try_recv().unwrap()), 3.);
    drag(cx, start);
    assert_eq!(gain(events.try_recv().unwrap()), 0.);
    up(cx, start);
    assert_eq!(events.try_recv().unwrap(), turn(SLOT, BAND.gain, 0.));
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn the_range_grip_keeps_its_leader_as_it_passes_zero(cx: &mut TestAppContext) {
    let (panels, _, cx) = open(cx);
    set(&panels, &[(BAND.gain, 0.), (BAND.range, -1.5)], cx);
    let point = center(cx, "point-5");
    let at = press(cx, RANGE);
    near(
        f64::from((point.x - at.x) / px(1.)),
        24.,
        "the Range steps aside",
    );
    for dy in [-11., -22.] {
        let to = at + points(0., dy);
        drag(cx, to);
        let grip = center(cx, RANGE);
        near(
            f64::from((grip.x - to.x) / px(1.)),
            0.,
            "the Range keeps its offset",
        );
        near(
            f64::from((grip.y - to.y) / px(1.)),
            0.,
            "the Range follows the pointer",
        );
    }
    up(cx, at + points(0., -22.));
}

#[test]
fn the_caption_leaves_out_a_plot_full_of_curves() {
    let plot = Plot { scale_db: 12. };
    let lines: Vec<_> = (-12..=12)
        .map(|db| vec![(LEFT, f64::from(db)), (RIGHT, f64::from(db))])
        .collect();
    let paths: Vec<_> = lines.iter().collect();
    assert_eq!(
        caption::caption_place(80., (200., plot.y(0.)), &[], &paths, plot),
        None
    );
}
