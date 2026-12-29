//! The window of the Wave Synth.

use super::automation::has_wave_synth;
use super::*;
use moss_project_session::wave_synth;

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

    // Without a text it has its first name again.
    r.click_and_draw("macro-name-1");
    r.press("cmd-a", false);
    r.press("backspace", false);
    r.press("enter", false);
    r.tick();
    assert_eq!(names(&mut r), ["", "", "", ""]);
    assert!(said(&mut r).contains("Rename Macro 2"));
}
