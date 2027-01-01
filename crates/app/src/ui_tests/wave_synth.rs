//! The window of the Wave Synth.

use super::automation::has_wave_synth;
use super::question::release;
use super::*;
use crate::menus::Popup;
use crate::timeline::Tool;
use crate::widgets::parameters::value_of;
use moss_project_model::{Automated, SlotId};
use moss_project_session::wave_synth::{Modulation, modulations, unassign};
use moss_project_session::{Instrument, SlotStatus, wave_synth};

/// What the last picture of the window says to a screen reader.
pub(super) fn said(r: &mut Rig) -> String {
    r.cx.simulate_accessibility_activation();
    r.cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        window.debug_a11y_tree_json().unwrap()
    })
}

/// A window with a Wave Synth on the first track, and its panel open.
pub(super) fn opened<'a>(cx: &'a mut TestAppContext) -> (Rig<'a>, SlotId) {
    let mut r = Rig::new(cx);
    let slot = r.wave_synth();
    r.pick(0, Modifiers::default());
    r.tick();
    r.click_and_draw(format!("slot-{}", slot.raw()).leak());
    (r, slot)
}

#[gpui::test]
fn the_panel_opens_from_the_strip(cx: &mut TestAppContext) {
    if !has_wave_synth("wave_synth::the_panel_opens_from_the_strip", &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let [strip, panel] = ["slot", "effect"].map(|it| &*format!("{it}-{}", slot.raw()).leak());
    let bounds = r.cx.debug_bounds(panel).expect("the panel is open");
    assert_eq!(bounds.size, size(px(1064.), px(672.)));

    // The page stays for the next time, as long as the project is open.
    r.click_and_draw("wave-Filter");
    assert!(r.is_shown("knob-4202"));
    r.click_and_draw("effect-close");
    assert!(!r.is_shown(panel));
    r.click_and_draw(strip);
    assert!(r.is_shown("knob-4202"));
}

/// So it is in a song of somebody else, for everybody who has not asked for it.
#[gpui::test]
fn one_that_is_not_offered_has_no_window_and_says_why(cx: &mut TestAppContext) {
    let (mut r, slot) = opened(cx);
    let [strip, panel] = ["slot", "effect"].map(|it| &*format!("{it}-{}", slot.raw()).leak());
    assert!(r.is_shown(strip) && !r.is_shown(panel));
    let status = (r.document).read_with(r.cx, |d, _| d.session().slot_state(slot).status);
    let why = "Update Moss to use “Wave Synth”.";
    assert_eq!(status, SlotStatus::Crashed(why.into()));
}

#[gpui::test]
fn a_macro_gets_a_name(cx: &mut TestAppContext) {
    if !has_wave_synth("wave_synth::a_macro_gets_a_name", &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let names = |r: &mut Rig| r.project(|p| p.slot(slot).unwrap().macro_names.clone());
    r.click_and_draw("macro-name-1");
    r.press("cmd-a", false);
    r.enter_text("Brightness");
    r.tick();
    assert_eq!(names(&mut r), ["", "Brightness", "", ""]);

    // It says what it moves, and first what it moves most.
    let place = |id| wave_synth::TARGETS.iter().position(|it| *it == id).unwrap();
    for (id, amount) in [(4102, 20.), (4202, -60.), (4203, 30.)] {
        r.document.update(r.cx, |w, cx| {
            let assign =
                |e: &mut _| wave_synth::assign(e, slot, (8, place(id)), amount, None, None);
            w.edit(cx, assign).unwrap();
        });
    }
    r.tick();
    let told = said(&mut r);
    for text in [
        "Rename Brightness",
        "Filter Cutoff and 2 more",
        "Moves nothing yet",
    ] {
        assert!(told.contains(text), "{text}");
    }

    // A macro that turns up what another source does moves something, too.
    let pair = (3, place(4202));
    r.document.update(r.cx, |w, cx| {
        let assign = |e: &mut _| wave_synth::assign(e, slot, pair, 80., None, Some(9));
        w.edit(cx, assign).unwrap();
    });
    r.tick();
    let said_of_it = "LFO 1 to Filter Cutoff";
    assert_eq!(wave_synth::SOURCES[3], "LFO 1");
    assert_eq!(wave_synth::SOURCES[9], "Macro 3");
    assert!(said(&mut r).contains(said_of_it), "{said_of_it}");

    // Without a text it has its first name again.
    r.click_and_draw("macro-name-1");
    r.press("cmd-a", false);
    r.press("backspace", false);
    r.press("enter", false);
    r.tick();
    assert_eq!(names(&mut r), ["", "", "", ""]);
    assert!(said(&mut r).contains("Rename Macro 2"));
}

/// Somebody else can load another sound while the field is open.
#[gpui::test]
fn enter_alone_gives_a_macro_no_name(cx: &mut TestAppContext) {
    let test = "wave_synth::enter_alone_gives_a_macro_no_name";
    if !has_wave_synth(test, &["en", "zh-Hans"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let name = |r: &mut Rig| r.project(|p| p.slot(slot).unwrap().macro_names[0].clone());
    // The window has a word for a macro without a name, and it is not for the song.
    r.click_and_draw("macro-name-0");
    r.press("enter", false);
    r.tick();
    assert_eq!(name(&mut r), "");

    r.edit(|e| e.name_macro(slot, 0, "Wobble").unwrap());
    r.tick();
    r.click_and_draw("macro-name-0");
    assert!(!r.is_shown("macro-name-0"), "the field is open");
    r.edit(|e| e.name_macro(slot, 0, "Brightness").unwrap());
    r.tick();
    r.press("enter", false);
    r.tick();
    assert!(r.is_shown("macro-name-0"));
    assert_eq!(name(&mut r), "Brightness");
}

#[gpui::test]
fn one_gesture_is_one_step(cx: &mut TestAppContext) {
    if !has_wave_synth("wave_synth::one_gesture_is_one_step", &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let points = |r: &mut Rig| r.project(|p| wave_synth::lfo_points(p, slot, 0));
    r.click_and_draw("wave-LFO-1");
    r.click_and_draw("lfo-drawings");
    r.click_and_draw("drawing-0");
    r.tick();
    let steps = points(&mut r);
    assert_eq!(steps.len(), 4);

    // Time and level of a point, over many moves of the pointer.
    let id = 4410 + 4 * steps[1].number.unwrap();
    let from =
        r.cx.debug_bounds(format!("point-{id}").leak())
            .unwrap()
            .center();
    let shape = r.project(|p| p.slot(slot).unwrap().knobs.clone());
    r.cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    for n in 1..=5 {
        let to = from + point(px(9. * n as f32), px(6. * n as f32));
        r.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        r.tick();
    }
    let to = from + point(px(45.), px(30.));
    r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    r.tick();
    let moved = points(&mut r);
    assert!(moved[1].time > steps[1].time + 2. && moved[1].level < steps[1].level - 10.);
    r.press("cmd-z", false);
    r.tick();
    assert_eq!(r.project(|p| p.slot(slot).unwrap().knobs.clone()), shape);
    // The window shows it too, so no hand holds it any more.
    let selector: &str = format!("point-{id}").leak();
    let there = r.cx.debug_bounds(selector).unwrap().center();
    assert_eq!(there, from);
    // And the whole drawing is another one.
    r.press("cmd-z", false);
    r.tick();
    assert_eq!(points(&mut r), []);
}

#[gpui::test]
fn a_shape_is_bent_in_one_step(cx: &mut TestAppContext) {
    if !has_wave_synth("wave_synth::a_shape_is_bent_in_one_step", &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let knobs = |r: &mut Rig| r.project(|p| p.slot(slot).unwrap().knobs.clone());
    let heard = |r: &mut Rig, id| {
        let of = moss_project_model::Automated::Knob(slot, id);
        let knob = moss_project_session::Instrument::WaveSynth
            .parameter(id)
            .unwrap();
        r.document.read_with(r.cx, |w, _| {
            let place = w.session().value_of(of).unwrap();
            (knob.from_unit(place), w.session().is_held(of))
        })
    };
    r.document.update(r.cx, |w, cx| {
        let triangle = |e: &mut moss_project_model::Editor| e.turn_knobs(slot, &[(4400, Some(1.))]);
        w.edit(cx, triangle).unwrap();
    });
    r.tick();
    let before = knobs(&mut r);
    r.click_and_draw("wave-LFO-1");
    // A press belongs to the line that begins at its first corner.
    let from = r.cx.debug_bounds("line-4410").unwrap().center();
    let shift = Modifiers::shift();
    r.cx.simulate_mouse_down(from, MouseButton::Left, shift);
    for n in 1..=5 {
        let to = from + point(px(0.), px(-10. * n as f32));
        r.cx.simulate_mouse_move(to, MouseButton::Left, shift);
        r.tick();
    }
    // It is heard at once, but not yet in the song.
    assert_eq!(heard(&mut r, 4400), (6., true));
    assert_eq!(knobs(&mut r), before);
    let to = from + point(px(0.), px(-50.));
    r.cx.simulate_mouse_up(to, MouseButton::Left, shift);
    r.tick();
    let points = r.project(|p| wave_synth::lfo_points(p, slot, 0));
    let points: Vec<_> = (points.iter())
        .map(|it| [it.time, it.level, it.curve.round()])
        .collect();
    assert_eq!(points, [[0., 0., 50.], [50., 100., 0.]]);
    r.press("cmd-z", false);
    r.tick();
    assert_eq!(knobs(&mut r), before);
    for (id, value) in [(4400, 1.), (4410, 0.), (4413, 0.)] {
        assert_eq!(heard(&mut r, id), (value, false), "{id}");
    }
}

/// Somebody else loads a sound with a drawing of its own while a line of the old shape is in the
/// hand.
#[gpui::test]
fn a_bent_shape_takes_no_drawing_away(cx: &mut TestAppContext) {
    if !has_wave_synth("wave_synth::a_bent_shape_takes_no_drawing_away", &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let knobs = |r: &mut Rig| r.project(|p| p.slot(slot).unwrap().knobs.clone());
    let sine = |r: &mut Rig| r.edit(|e| e.turn_knobs(slot, &[(4400, None)]).unwrap());
    let shift = Modifiers::shift();
    r.click_and_draw("wave-LFO-1");
    // Also if the hand does not move any more.
    for is_moved in [true, false] {
        sine(&mut r);
        r.tick();
        let from = r.cx.debug_bounds("line-4410").unwrap().center();
        let to = |n: f32| from + point(px(0.), px(-10. * n));
        r.cx.simulate_mouse_down(from, MouseButton::Left, shift);
        r.cx.simulate_mouse_move(to(1.), MouseButton::Left, shift);
        r.tick();
        let points = [(0., 5.), (45., 100.), (80., 20.)].map(|(time, level)| {
            let (number, curve) = (None, 0.);
            wave_synth::LfoPoint {
                number,
                time,
                level,
                curve,
            }
        });
        r.edit(|e| wave_synth::draw_lfo(e, slot, 0, &points).unwrap());
        r.tick();
        let theirs = knobs(&mut r);
        let end = to(if is_moved { 2. } else { 1. });
        r.cx.simulate_mouse_move(end, MouseButton::Left, shift);
        r.tick();
        r.cx.simulate_mouse_up(end, MouseButton::Left, shift);
        r.tick();
        assert_eq!(knobs(&mut r), theirs, "{is_moved}");
        // The window shows it too, so no hand holds it any more. Nothing in the song has changed,
        // so it looks at the knobs only in every third tick.
        for _ in 0..3 {
            r.tick();
        }
        for point in r.project(|p| wave_synth::lfo_points(p, slot, 0)) {
            let id = 4410 + 4 * point.number.unwrap();
            assert!(r.is_shown(format!("point-{id}").leak()), "{id}");
        }
    }
}

#[gpui::test]
fn escape_closes_the_part_and_then_the_window(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_synth::escape_closes_the_part_and_then_the_window",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let panel: &str = format!("effect-{}", slot.raw()).leak();
    r.click_and_draw("wave-LFO-1");
    r.click_and_draw("lfo-drawings");
    // First what is open in the window.
    for (is_menu, is_part, is_window) in [
        (false, true, true),
        (false, false, true),
        (false, false, false),
    ] {
        r.press("escape", false);
        r.tick();
        let shown = [
            r.is_shown("drawing-0"),
            r.is_shown("lfo-picture"),
            r.is_shown(panel),
        ];
        assert_eq!(shown, [is_menu, is_part, is_window]);
    }

    // It is for the regions again after a click there.
    r.click_and_draw(format!("slot-{}", slot.raw()).leak());
    assert!(r.is_shown(panel));
    r.cx.simulate_click(point(px(300.), px(880.)), Modifiers::none());
    r.press("escape", false);
    r.tick();
    assert!(r.is_shown(panel));
}

/// The number of a target in `TARGETS`.
fn target(id: u16) -> usize {
    let mut targets = wave_synth::TARGETS.iter();
    targets.position(|target| *target == id).unwrap()
}

/// Also shows what comes of it.
fn click(r: &mut Rig, id: &'static str) {
    r.click_and_draw(id);
    r.tick();
}

/// Whether all of it is in the picture, below the title of the synth.
pub(super) fn is_in_view(r: &mut Rig, slot: SlotId, id: &'static str) -> bool {
    let panel: &str = format!("effect-{}", slot.raw()).leak();
    let [Some(panel), Some(b)] = [panel, id].map(|it| r.cx.debug_bounds(it)) else {
        return false;
    };
    b.top() >= panel.top() + px(34.) && b.bottom() <= panel.bottom()
}

/// Moves the pointer over several frames, as a hand does.
fn pull(r: &mut Rig, from: Point<Pixels>, to: Point<Pixels>) {
    for n in 1..=4 {
        let at = from + (to - from) * (n as f32 / 4.);
        r.cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        r.tick();
    }
}

#[gpui::test]
fn a_drag_assigns_and_cmd_z_takes_it_off(cx: &mut TestAppContext) {
    if !has_wave_synth("wave_synth::a_drag_assigns_and_cmd_z_takes_it_off", &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let all = |r: &mut Rig| r.project(|p| modulations(p, slot));
    r.click_and_draw("wave-Osc-A");
    let [grip, knob] = ["grip-3", "knob-4102"].map(|it| r.center(it));
    r.cx.simulate_mouse_down(grip, MouseButton::Left, Modifiers::none());
    pull(&mut r, grip, knob);
    // Nothing is in the song before the hand lets go.
    assert_eq!(all(&mut r), []);
    pull(&mut r, knob, knob - point(px(0.), px(15.)));
    r.cx.simulate_mouse_up(knob, MouseButton::Left, Modifiers::none());
    r.tick();
    let lfo = Modulation {
        source: 3,
        target: target(4102),
        amount: 40.,
        both: true,
        via: None,
    };
    assert_eq!(all(&mut r), [lfo]);
    assert!(said(&mut r).contains("Modulate with LFO 1"));
    r.press("cmd-z", false);
    r.tick();
    assert_eq!(all(&mut r), []);
}

#[gpui::test]
fn another_person_removes_it_while_i_drag(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_synth::another_person_removes_it_while_i_drag",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let pair = (1, target(4102));
    let assign = |r: &mut Rig| {
        r.document.update(r.cx, |w, cx| {
            let assign = |e: &mut _| wave_synth::assign(e, slot, pair, 50., None, None);
            w.edit(cx, assign).unwrap();
        });
        r.tick();
    };
    let amount = Automated::Knob(
        slot,
        wave_synth::pair(pair.0, pair.1, wave_synth::Part::Amount),
    );
    assign(&mut r);
    r.click_and_draw("wave-Osc-A");
    // On the arc, which goes from two thirds of the way to its end.
    let knob = r.center("knob-4102");
    let ring = r.shell(|s| s.effects.panels.clone());
    let at = ring.read_with(r.cx, |panels, cx| panels.on_arc(slot.raw(), pair, cx));
    assert!((at - knob).magnitude() > 20.);
    let amounts = |r: &mut Rig| {
        r.project(|p| modulations(p, slot))
            .iter()
            .map(|m| m.amount)
            .collect::<Vec<_>>()
    };
    let is_held = |r: &mut Rig| (r.document).read_with(r.cx, |w, _| w.session().is_held(amount));

    // Alone, it turns the amount: over the whole range within 160 points.
    r.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    pull(&mut r, at, at - point(px(0.), px(16.)));
    assert!(is_held(&mut r));
    assert_eq!(amounts(&mut r), [50.]);
    r.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    r.tick();
    let now = amounts(&mut r)[0];
    assert!((now - 70.).abs() < 0.01, "{now}");

    let at = ring.read_with(r.cx, |panels, cx| panels.on_arc(slot.raw(), pair, cx));
    r.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    pull(&mut r, at, at + point(px(0.), px(8.)));
    assert!(is_held(&mut r));
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| unassign(e, slot, pair)).unwrap();
    });
    r.tick();
    assert!(!is_held(&mut r));
    pull(&mut r, at, at + point(px(0.), px(20.)));
    r.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    r.tick();
    assert!(amounts(&mut r).is_empty());
}

#[gpui::test]
fn the_menu_does_the_same_without_a_drag(cx: &mut TestAppContext) {
    if !has_wave_synth("wave_synth::the_menu_does_the_same_without_a_drag", &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let all = |r: &mut Rig| r.project(|p| modulations(p, slot));
    let knob = Popup::Knob(Automated::Knob(slot, 4202));
    let modulate = Popup::Modulate {
        slot,
        target: target(4202),
    };
    r.click_and_draw("wave-Filter");
    let at = r.center("knob-4202");
    r.right_click(at);
    r.frames();
    assert_eq!(r.shell(|s| s.open_popup), Some(knob));
    r.click_and_draw("Modulate With");
    assert_eq!(r.shell(|s| s.open_popup), Some(modulate));
    r.click_and_draw("Env 2");
    let first = Modulation {
        source: 1,
        target: target(4202),
        amount: 25.,
        both: false,
        via: None,
    };
    assert_eq!(all(&mut r), [first]);
    let labels = [
        "Env 2   +25 %",
        "Both Ways",
        "Via",
        "Remove",
        "Modulate With",
        "Show Automation",
    ];
    assert_eq!(r.labels(knob), labels);
    r.choose(knob, "Both Ways");
    r.choose(knob, "Via");
    r.frames();
    r.click_and_draw("Velocity");
    let turned_up = Modulation {
        both: true,
        via: Some(11),
        ..first
    };
    assert_eq!(all(&mut r), [turned_up]);
    assert_eq!(r.labels(knob)[2], "Via: Velocity");
    r.choose(knob, "Remove");
    assert_eq!(all(&mut r), []);
    r.press("cmd-z", false);
    assert_eq!(all(&mut r), [turned_up]);
    // No source can move a macro.
    let of_macro = Popup::Knob(Automated::Knob(slot, 4010));
    assert_eq!(r.labels(of_macro), ["Show Automation"]);
}

#[gpui::test]
fn a_new_row_a_new_source_and_remove(cx: &mut TestAppContext) {
    if !has_wave_synth("wave_synth::a_new_row_a_new_source_and_remove", &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let all = |r: &mut Rig| r.project(|p| modulations(p, slot));
    click(&mut r, "wave-Matrix");
    // The last line chooses both and then makes the pair.
    click(&mut r, "matrix-source-0");
    click(&mut r, "item-3");
    click(&mut r, "matrix-last-0");
    assert_eq!(all(&mut r), []);
    click(&mut r, "matrix-target-0");
    let cutoff: &str = format!("item-{}", target(4202)).leak();
    click(&mut r, cutoff);
    click(&mut r, "matrix-last-0");
    let first = Modulation {
        source: 3,
        target: target(4202),
        amount: 25.,
        both: true,
        via: None,
    };
    assert_eq!(all(&mut r), [first]);

    // The bar goes over all amounts within 200 points.
    let bar = r.center("matrix-amount-0");
    r.cx.simulate_mouse_down(bar, MouseButton::Left, Modifiers::none());
    pull(&mut r, bar, bar - point(px(65.), px(0.)));
    r.cx.simulate_mouse_up(bar, MouseButton::Left, Modifiers::none());
    r.tick();
    let now = all(&mut r)[0].amount;
    assert!((now + 40.).abs() < 0.01, "{now}");
    click(&mut r, "matrix-direction-0");
    click(&mut r, "matrix-via-0");
    click(&mut r, "item-8");
    let changed = Modulation {
        amount: now,
        both: false,
        via: Some(7),
        ..first
    };
    assert_eq!(all(&mut r), [changed]);

    // Another source is one step, and takes the rest along.
    click(&mut r, "matrix-source-0");
    click(&mut r, "item-1");
    let of_envelope = Modulation {
        source: 1,
        ..changed
    };
    assert_eq!(all(&mut r), [of_envelope]);
    r.press("cmd-z", false);
    r.tick();
    assert_eq!(all(&mut r), [changed]);

    // The keys do the same: the source of the first line, and then its last place.
    for key in ["up", "up", "enter"] {
        r.press(key, false);
        r.tick();
    }
    assert!(r.is_shown("item-1"));
    for key in ["left", "down", "enter"] {
        r.press(key, false);
        r.tick();
    }
    let source = all(&mut r)[0].source;
    assert_eq!(source, 1, "one to the left and one down from LFO 1");
    for key in ["right", "right", "right", "right", "right", "enter"] {
        r.press(key, false);
        r.tick();
    }
    assert_eq!(all(&mut r), []);
    r.press("cmd-z", false);
    r.tick();
    r.press("up", false);
    r.press("backspace", false);
    r.tick();
    assert_eq!(all(&mut r), []);
}

#[gpui::test]
fn the_via_of_a_newer_moss_is_unknown_and_stays(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_synth::the_via_of_a_newer_moss_is_unknown_and_stays",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let all = |r: &mut Rig| r.project(|p| modulations(p, slot));
    let pair = (3, target(4202));
    let via = wave_synth::pair(pair.0, pair.1, wave_synth::Part::Via);
    let unknown = wave_synth::SOURCES.len();
    r.edit(|e| {
        wave_synth::assign(e, slot, pair, 40., None, None).unwrap();
        e.turn_knobs(slot, &[(via, Some(unknown as f64 + 1.))])
            .unwrap();
    });
    r.tick();
    let first = all(&mut r)[0];
    assert_eq!(first.via, Some(unknown));

    click(&mut r, "wave-Matrix");
    assert!(said(&mut r).contains("Unknown"));
    click(&mut r, "matrix-direction-0");
    let turned = Modulation {
        both: false,
        ..first
    };
    assert_eq!(all(&mut r), [turned]);
    click(&mut r, "matrix-source-0");
    click(&mut r, "item-1");
    let of_envelope = Modulation {
        source: 1,
        ..turned
    };
    assert_eq!(all(&mut r), [of_envelope]);

    click(&mut r, "wave-Sound");
    click(&mut r, "wave-Filter");
    let knob = Popup::Knob(Automated::Knob(slot, 4202));
    let at = r.center("knob-4202");
    r.right_click(at);
    r.frames();
    assert_eq!(r.labels(knob)[2], "Via: Unknown");
    r.choose(knob, "Both Ways");
    let both = Modulation {
        both: true,
        ..of_envelope
    };
    assert_eq!(all(&mut r), [both]);
    r.choose(knob, "Via: Unknown");
    r.frames();
    r.click_and_draw("Velocity");
    let chosen = Modulation {
        via: Some(11),
        ..both
    };
    assert_eq!(all(&mut r), [chosen]);
}

/// X11 does not say that a key is held. The direction must not turn back again, and the lines
/// below the one that goes must stay.
#[cfg(target_os = "linux")]
#[gpui::test]
fn a_held_key_does_one_thing_in_the_matrix(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_synth::a_held_key_does_one_thing_in_the_matrix",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let all = |r: &mut Rig| r.project(|p| modulations(p, slot));
    super::held_keys::as_on_x11(&mut r);
    assign_many(&mut r, slot, 0..3);
    click(&mut r, "wave-Matrix");
    let [first, rest @ ..] = <[_; 3]>::try_from(all(&mut r)).unwrap();
    for key in ["down", "right", "right", "right"] {
        r.press(key, false);
        release(&mut r, key);
    }
    super::held_keys::hold(&mut r, "enter");
    release(&mut r, "enter");
    let turned = Modulation {
        both: !first.both,
        ..first
    };
    assert_eq!(all(&mut r)[0], turned);
    super::held_keys::hold(&mut r, "backspace");
    assert_eq!(all(&mut r), rest);
}

#[gpui::test]
fn a_pair_that_exists_is_not_made_twice(cx: &mut TestAppContext) {
    if !has_wave_synth("wave_synth::a_pair_that_exists_is_not_made_twice", &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let all = |r: &mut Rig| r.project(|p| modulations(p, slot));
    r.document.update(r.cx, |w, cx| {
        for (source, amount) in [(1, 50.), (3, -30.)] {
            let pair = (source, target(4202));
            let assign = |e: &mut _| wave_synth::assign(e, slot, pair, amount, None, None);
            w.edit(cx, assign).unwrap();
        }
    });
    r.tick();
    let before = all(&mut r);
    assert_eq!(before.len(), 2);
    let marked = |r: &mut Rig| {
        let panels = r.shell(|s| s.effects.panels.clone());
        panels.read_with(r.cx, |panels, cx| panels.marked_pair(slot.raw(), cx))
    };
    click(&mut r, "wave-Matrix");
    // As a new one.
    click(&mut r, "matrix-source-2");
    click(&mut r, "item-3");
    click(&mut r, "matrix-target-2");
    let cutoff: &str = format!("item-{}", target(4202)).leak();
    click(&mut r, cutoff);
    click(&mut r, "matrix-last-2");
    assert_eq!(marked(&mut r), Some((3, target(4202))));
    assert_eq!(all(&mut r), before);
    // And as another source of the one that is there.
    click(&mut r, "matrix-source-1");
    click(&mut r, "item-1");
    assert_eq!(marked(&mut r), Some((1, target(4202))));
    assert_eq!(all(&mut r), before);
}

#[gpui::test]
fn an_effect_moves_and_one_step_takes_it_back(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_synth::an_effect_moves_and_one_step_takes_it_back",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let order = |r: &mut Rig| r.project(|p| wave_synth::effects_inside(p, slot).join(" "));
    let first = "Drive Chorus Phaser EQ Compressor Delay Reverb";
    r.click_and_draw("wave-Effects");
    let [reverb, drive] = ["wave-effect-6400", "wave-effect-6000"].map(|it| r.center(it));
    r.cx.simulate_mouse_down(reverb, MouseButton::Left, Modifiers::none());
    pull(&mut r, reverb, drive);
    assert_eq!(order(&mut r), first);
    r.cx.simulate_mouse_up(drive, MouseButton::Left, Modifiers::none());
    r.tick();
    let moved = "Reverb Drive Chorus Phaser EQ Compressor Delay";
    assert_eq!(order(&mut r), moved);
    assert!(r.center("wave-effect-6400").x < r.center("wave-effect-6000").x);
    r.press("cmd-z", false);
    r.tick();
    assert_eq!(order(&mut r), first);
}

/// Ctrl-Tab opens another page under the hand.
#[gpui::test]
fn nothing_happens_on_a_page_that_is_closed(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_synth::nothing_happens_on_a_page_that_is_closed",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let order = |r: &mut Rig| r.project(|p| wave_synth::effects_inside(p, slot).join(" "));
    let first = order(&mut r);
    #[cfg(not(target_os = "macos"))]
    {
        click(&mut r, "wave-Osc-A");
        r.cx.simulate_keystrokes("ctrl-alt-tab ctrl-super-tab");
        r.frames();
        assert!(r.is_shown("knob-4102"));
    }
    // A source stays in the hand, but the knob is not below it any more.
    let all = |r: &mut Rig| r.project(|p| modulations(p, slot));
    click(&mut r, "wave-Osc-A");
    let [grip, knob] = ["grip-3", "knob-4102"].map(|it| r.center(it));
    r.cx.simulate_mouse_down(grip, MouseButton::Left, Modifiers::none());
    pull(&mut r, grip, knob);
    r.press("ctrl-tab", false);
    r.frames();
    assert!(!r.is_shown("knob-4102"));
    r.cx.simulate_mouse_up(knob, MouseButton::Left, Modifiers::none());
    r.tick();
    let assigned = all(&mut r);

    click(&mut r, "wave-Effects");
    let [reverb, drive] = ["wave-effect-6400", "wave-effect-6000"].map(|it| r.center(it));
    r.cx.simulate_mouse_down(reverb, MouseButton::Left, Modifiers::none());
    pull(&mut r, reverb, drive);
    r.press("ctrl-tab", false);
    r.frames();
    r.cx.simulate_mouse_up(drive, MouseButton::Left, Modifiers::none());
    r.press("ctrl-shift-tab", false);
    r.frames();
    let place = r.center("wave-effect-6400");
    r.cx.simulate_mouse_move(drive, None, Modifiers::none());
    r.tick();
    assert_eq!((assigned, order(&mut r), place), (vec![], first, reverb));
}

fn assign_many(r: &mut Rig, slot: SlotId, which: std::ops::Range<usize>) {
    r.edit(|e| {
        for n in which {
            wave_synth::assign(e, slot, (n % 4, n / 4), 10., None, None).unwrap();
        }
    });
    r.tick();
}

#[gpui::test]
fn a_rail_goes_to_the_lines_that_have_no_room(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_synth::a_rail_goes_to_the_lines_that_have_no_room",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    // Eleven and the one for a new pair have room.
    assign_many(&mut r, slot, 0..11);
    click(&mut r, "wave-Matrix");
    let press_its_end = |r: &mut Rig| {
        let rail = r.cx.debug_bounds("rail").unwrap();
        r.click(point(rail.center().x, rail.bottom() - px(2.)));
        r.frames();
    };
    let [first, last] = ["matrix-source-0", "matrix-source-11"].map(|it| r.center(it));
    press_its_end(&mut r);
    assert_eq!(r.center("matrix-source-0"), first);
    assert_eq!(r.center("matrix-source-11"), last);

    assign_many(&mut r, slot, 11..40);
    assert!(r.is_shown("matrix-source-0") && !r.is_shown("matrix-source-40"));
    press_its_end(&mut r);
    assert!(r.is_shown("matrix-source-40") && !r.is_shown("matrix-source-0"));
}

/// The page is higher than this window, so it scrolls with the mark.
#[gpui::test]
fn the_smallest_window_shows_what_the_keys_mark(cx: &mut TestAppContext) {
    if !has_wave_synth(
        "wave_synth::the_smallest_window_shows_what_the_keys_mark",
        &["en"],
    ) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let all = |r: &mut Rig| r.project(|p| modulations(p, slot));
    assign_many(&mut r, slot, 0..40);
    r.cx.simulate_resize(MIN_WINDOW);
    r.tick();
    click(&mut r, "wave-Matrix");
    let mut show = |key: &'static str, line: usize| {
        r.press(key, false);
        r.tick();
        r.frames();
        let mark: &str = format!("matrix-source-{line}").leak();
        assert!(is_in_view(&mut r, slot, mark), "{key} to {line}");
    };
    // The last line is for a new pair.
    (0..=40).for_each(|line| show("down", line));
    (0..40).rev().for_each(|line| show("up", line));

    // The menu of the targets is higher than the window, too.
    for key in ["right", "enter"].into_iter().chain(["down"; 18]) {
        r.press(key, false);
        r.tick();
        r.frames();
    }
    let ids = (0..wave_synth::TARGETS.len()).map(|n| &*format!("item-{n}").leak());
    let seen: Vec<_> = ids.map(|id| is_in_view(&mut r, slot, id)).collect();
    let before = all(&mut r);
    r.press("enter", false);
    r.tick();
    let now = all(&mut r);
    let new = now.iter().find(|m| !before.contains(m)).unwrap();
    assert!(seen[new.target], "{}", new.target);
}

#[gpui::test]
fn names_of_effects_are_english_in_each_language(cx: &mut TestAppContext) {
    let test = "wave_synth::names_of_effects_are_english_in_each_language";
    if !has_wave_synth(test, &["en", "zh-Hans"]) {
        return;
    }
    let (mut r, _) = opened(cx);
    click(&mut r, "wave-Effects");
    let said = said(&mut r);
    for name in [
        "Drive",
        "Chorus",
        "Phaser",
        "EQ",
        "Compressor",
        "Delay",
        "Reverb",
    ] {
        assert!(said.contains(&format!("\"{name}\"")), "{name}");
    }
}

#[gpui::test]
fn keys_move_it_as_well(cx: &mut TestAppContext) {
    if !has_wave_synth("wave_synth::keys_move_it_as_well", &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let order = |r: &mut Rig| r.project(|p| wave_synth::effects_inside(p, slot).join(" "));
    let press = |r: &mut Rig, keys: &[&'static str]| {
        for key in keys {
            r.press(key, false);
            r.tick();
        }
    };
    // As the tabs in other windows, and then from Drive to the Chorus.
    press(&mut r, &["ctrl-tab", "right"]);
    assert!(r.is_shown("knob-6102"));
    press(&mut r, &["alt-right", "alt-right"]);
    assert_eq!(
        order(&mut r),
        "Drive Phaser EQ Chorus Compressor Delay Reverb"
    );
    // It stays open, and at the ends nothing happens.
    assert!(r.is_shown("knob-6102"));
    press(&mut r, &["left", "left", "left", "left", "alt-left"]);
    assert!(r.is_shown("knob-6003"));
    assert_eq!(
        order(&mut r),
        "Drive Phaser EQ Chorus Compressor Delay Reverb"
    );
    press(&mut r, &["cmd-z", "cmd-z"]);
    assert_eq!(
        order(&mut r),
        "Drive Chorus Phaser EQ Compressor Delay Reverb"
    );
    // After a press somewhere else, the arrows are for the regions again.
    r.cx.simulate_click(point(px(300.), px(880.)), Modifiers::none());
    press(&mut r, &["right"]);
    assert!(r.is_shown("knob-6003"));
}

/// As long as it is down, it is one press.
#[gpui::test]
fn a_held_escape_closes_only_the_part(cx: &mut TestAppContext) {
    if !has_wave_synth("wave_synth::a_held_escape_closes_only_the_part", &["en"]) {
        return;
    }
    let (mut r, slot) = opened(cx);
    let panel: &str = format!("effect-{}", slot.raw()).leak();
    r.click_and_draw("wave-LFO-1");
    for is_held in [false, true, true] {
        r.press("escape", is_held);
    }
    release(&mut r, "escape");
    assert!(!r.is_shown("lfo-picture") && r.is_shown(panel));

    // X11 does not say that it is held.
    #[cfg(target_os = "linux")]
    {
        super::held_keys::as_on_x11(&mut r);
        r.click_and_draw("wave-LFO-1");
        super::held_keys::hold(&mut r, "escape");
        release(&mut r, "escape");
        assert!(!r.is_shown("lfo-picture") && r.is_shown(panel));
    }

    // The next press is for the window, and not for the tool behind it.
    (r.timeline).update(r.cx, |t, _| t.tool = Tool::Scissors);
    for is_held in [false, true] {
        r.press("escape", is_held);
    }
    release(&mut r, "escape");
    assert!(!r.is_shown(panel));
    assert_eq!(r.timeline(|t| t.tool), Tool::Scissors);
    r.press("escape", false);
    assert_eq!(r.timeline(|t| t.tool), Tool::Pointer);
}

#[test]
fn one_note_at_a_time_is_no_channel() {
    if !has_wave_synth("wave_synth::one_note_at_a_time_is_no_channel", &["zh-Hans"]) {
        return;
    }
    let mode = Instrument::WaveSynth.parameter(4002).unwrap();
    let modes = [0., 1., 2.].map(|value| value_of(mode, value));
    assert_eq!(modes, ["复音", "单音", "连奏"]);
}
