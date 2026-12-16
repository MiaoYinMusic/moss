//! Leaving a text field in the ordinary ways.

use super::*;
use crate::commands;

type Way = (&'static str, fn(&mut Rig));

#[gpui::test]
fn leaving_a_field_opens_no_dialog(cx: &mut TestAppContext) {
    let ways: [Way; 11] = [
        ("another region", |r| {
            let at = r.at(TICKS_PER_QUARTER, 1);
            r.click(at);
        }),
        ("the ruler", |r| {
            let at = r.in_seek_strip(TICKS_PER_WHOLE);
            r.click(at);
        }),
        ("another window", |r| r.cx.deactivate_window()),
        ("Tab", |r| r.cx.simulate_keystrokes("tab")),
        ("Escape", |r| r.cx.simulate_keystrokes("escape")),
        ("Return", |r| r.cx.simulate_keystrokes("enter")),
        ("the inspector", |r| {
            r.cx.dispatch_action(commands::ToggleInspector)
        }),
        ("the mixer", |r| r.cx.dispatch_action(commands::ToggleMixer)),
        ("the editor", |r| r.cx.dispatch_action(TogglePianoRoll)),
        ("the next track", |r| {
            r.cx.dispatch_action(commands::NextTrack)
        }),
        ("another selection", |r| {
            r.document
                .update(r.cx, |w, cx| w.select(None, vec![MIDI, DRUMS], cx));
        }),
    ];
    for field in ["Transpose", "track-name", "lcd-tempo"] {
        for (way, leave) in ways {
            let mut cx = cx.new_app();
            let mut rig = Rig::new(&mut cx);
            // Only an active window tells that a field has lost the focus.
            rig.cx.update(|window, _| window.activate_window());
            let at = rig.at(TICKS_PER_QUARTER, 0);
            rig.click(at);
            rig.tick();
            let at = rig.center(field);
            rig.double_click(at);
            rig.frames();
            rig.cx.simulate_input("5");
            leave(&mut rig);
            rig.tick();
            rig.frames();
            assert!(
                rig.cx.debug_bounds("dialog").is_none(),
                "{field}, then {way}"
            );
        }
    }
}
