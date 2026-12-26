//! The keys for zooming, their hints and the Zoom tool in the Tracks area.

use super::*;
use crate::timeline::viewport::Viewport;

const NONE: Modifiers = Modifiers {
    control: false,
    alt: false,
    shift: false,
    platform: false,
    function: false,
};

fn view(r: &mut Rig) -> Viewport {
    r.timeline(|t| t.viewport)
}

#[gpui::test]
fn command_plus_and_minus_zoom_sideways_but_not_while_typing(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    // With Musical Typing, the letters are notes, but these keys stay.
    for typing in [false, true] {
        if typing {
            r.press("cmd-k", false);
        }
        assert_eq!(r.is_shown("musical-typing"), typing);
        let before = view(&mut r);
        r.press("cmd-=", false);
        let once = view(&mut r);
        assert!(once.ticks_per_px() < before.ticks_per_px());
        assert_eq!(once.track_height(), before.track_height());
        // From the keypad, and from keyboards with a key for "+".
        r.press("cmd-+", false);
        assert!(view(&mut r).ticks_per_px() < once.ticks_per_px());
        r.press("cmd--", false);
        r.press("cmd--", false);
        assert!((view(&mut r).ticks_per_px() - before.ticks_per_px()).abs() < 1e-6);
    }
    r.press("cmd-k", false);
    r.edit_tempo();
    let before = view(&mut r);
    r.press("cmd-=", false);
    assert_eq!(view(&mut r), before);
}

#[gpui::test]
fn the_zoom_sliders_name_their_keys(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    // The bar is narrow between two panels in the smallest window.
    for (width, side) in [(1440., None), (1120., Some(Side::People))] {
        r.cx.simulate_resize(size(px(width), px(480.)));
        r.shell.clone().update(r.cx, |shell, cx| {
            shell.layout.side = side;
            cx.notify();
        });
        r.frames();
        for (slider, tip) in [
            (
                "zoom-horizontal",
                "Zoom Horizontal   ⌘← ⌘→ or ⌘− ⌘+. Or hold ⌃⌥ and drag around an area",
            ),
            ("zoom-vertical", "Zoom Vertical   ⌘↑ ⌘↓"),
        ] {
            let at = r.center(slider);
            r.cx.simulate_mouse_move(at, None, NONE);
            r.cx.executor().advance_clock(Duration::from_secs(1));
            r.frames();
            assert!(r.is_shown(tip), "{slider} at {width}");
        }
    }
}
