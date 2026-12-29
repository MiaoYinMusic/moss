//! The window of the Wave Synth.

use super::automation::has_wave_synth;
use super::*;

#[gpui::test]
fn the_panel_opens_from_the_strip(cx: &mut TestAppContext) {
    if !has_wave_synth("wave_synth::the_panel_opens_from_the_strip", &["en"]) {
        return;
    }
    let mut r = Rig::new(cx);
    let slot = r.wave_synth().raw();
    let [strip, panel] = ["slot", "effect"].map(|it| &*format!("{it}-{slot}").leak());
    r.pick(0, Modifiers::default());
    r.tick();
    r.click_and_draw(strip);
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
