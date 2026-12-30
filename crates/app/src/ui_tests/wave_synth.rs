//! The window of the Wave Synth.

use super::automation::has_wave_synth;
use super::question::release;
use super::*;
use crate::timeline::Tool;
use crate::widgets::parameters::value_of;
use moss_project_session::{Instrument, wave_synth};

/// What the last picture of the window says to a screen reader.
fn said(r: &mut Rig) -> String {
    r.cx.simulate_accessibility_activation();
    r.cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        window.debug_a11y_tree_json().unwrap()
    })
}

/// A window with a Wave Synth on the first track, and its panel open.
fn opened<'a>(cx: &'a mut TestAppContext) -> (Rig<'a>, moss_project_model::SlotId) {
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
        // The window shows it too, so no hand holds it any more.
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
