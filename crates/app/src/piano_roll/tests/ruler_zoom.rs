//! Zooming by dragging in the ruler with ⌥.

use super::*;
use crate::ui_tests::zoom::{OPTION as ALT, cursor_style};

/// In the lower half of the ruler, a little beside a line of the grid.
fn beside_a_beat(r: &Rig) -> Pt {
    let bottom = r.read(|v| v.areas.ruler.bottom());
    point(r.at(1040 * T, 60).x, bottom - px(6.0))
}
const BEAT: RollEvent = RollEvent::GoTo(2 * BAR + 960 * T);

#[gpui::test]
fn option_drag_in_the_ruler_zooms_around_the_pressed_time_and_goes_there_once(
    cx: &mut TestAppContext,
) {
    let r = Rig::new(cx);
    let a = beside_a_beat(&r);
    for down in [70.0, -70.0] {
        let before = r.view();
        let time = r.read(|v| v.tick(a.x));
        r.cx.simulate_mouse_down(a, MouseButton::Left, ALT);
        let b = a + point(px(300.0), px(down));
        r.cx.simulate_mouse_move(b, MouseButton::Left, ALT);
        let zoomed = r.view();
        let factor = before.ticks_per_px() / zoomed.ticks_per_px();
        assert!((factor.ln() - f64::from(down) * 0.01).abs() < 1e-3);
        assert!((zoomed.x_of(time) - before.x_of(time)).abs() < 0.01);
        assert_eq!(zoomed.track_height(), before.track_height());
        assert_eq!(zoomed.y_of_track(0), before.y_of_track(0));
        assert_eq!(cursor_style(r.cx), "ResizeUpDown");
        assert!(r.take().is_empty());
        r.cx.simulate_mouse_up(b, MouseButton::Left, ALT);
        assert_eq!(r.take(), [BEAT]);
        assert_eq!(r.view(), zoomed);
    }
}

#[gpui::test]
fn the_zoom_in_the_ruler_depends_only_on_where_the_pointer_is(cx: &mut TestAppContext) {
    let r = Rig::new(cx);
    let before = r.view();
    let a = beside_a_beat(&r);
    r.cx.simulate_mouse_down(a, MouseButton::Left, ALT);
    for (right, down) in [(0.0, 5_000.0), (300.0, -5_000.0), (300.0, 40.0)] {
        // ⌥ may be let go.
        let far = a + point(px(right), px(down));
        r.cx.simulate_mouse_move(far, MouseButton::Left, NONE);
        assert_ne!(r.view(), before);
        let back = a + point(px(right), px(2.0));
        r.cx.simulate_mouse_move(back, MouseButton::Left, NONE);
        assert_eq!(r.view(), before);
    }
    r.cx.simulate_mouse_up(a, MouseButton::Left, NONE);
    assert_eq!(r.take(), [BEAT]);
    assert_eq!(r.view(), before);
}

#[gpui::test]
fn escape_undoes_the_zoom_in_the_ruler_and_goes_nowhere(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let before = r.view();
    let a = beside_a_beat(&r);
    let b = a + point(px(100.0), px(50.0));
    r.cx.simulate_mouse_down(a, MouseButton::Left, ALT);
    r.cx.simulate_mouse_move(b, MouseButton::Left, ALT);
    assert_ne!(r.view(), before);
    r.key("escape");
    assert_eq!(r.view(), before);
    r.cx.simulate_mouse_move(a, MouseButton::Left, ALT);
    r.cx.simulate_mouse_move(b, MouseButton::Left, ALT);
    r.cx.simulate_mouse_up(b, MouseButton::Left, ALT);
    assert_eq!(r.view(), before);
    assert!(r.take().is_empty());
}

#[gpui::test]
fn other_presses_in_the_ruler_do_not_zoom(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let before = r.view();
    let a = beside_a_beat(&r);
    let b = point(r.at(2740 * T, 60).x, a.y + px(50.0));
    // Pressing ⌥ later does not change what the drag does.
    for pressed in [NONE, SHIFT | ALT, CMD | ALT] {
        r.cx.simulate_mouse_down(a, MouseButton::Left, pressed);
        r.cx.simulate_mouse_move(b, MouseButton::Left, ALT);
        r.cx.simulate_mouse_up(b, MouseButton::Left, ALT);
        assert_eq!(r.take(), [RollEvent::GoTo(2 * BAR + 2640 * T)]);
        assert_eq!(r.view(), before);
    }
    let upper = point(a.x, r.read(|v| v.areas.ruler.top()) + px(5.0));
    r.drag(upper, b, ALT);
    assert!(r.take().is_empty());
    assert_eq!(r.view(), before);
}

#[gpui::test]
fn a_partner_who_changes_notes_does_not_end_the_zoom_in_the_ruler(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let a = beside_a_beat(&r);
    let down = |way: f32| a + point(px(0.0), px(way));
    r.cx.simulate_mouse_down(a, MouseButton::Left, ALT);
    r.cx.simulate_mouse_move(down(30.0), MouseButton::Left, ALT);
    let zoomed = r.view();
    let mut c = content();
    c.notes = c.notes[..2].into();
    r.set(Some(c));
    assert_eq!(r.view(), zoomed);
    r.cx.simulate_mouse_move(down(60.0), MouseButton::Left, ALT);
    assert!(r.view().ticks_per_px() < zoomed.ticks_per_px());
    r.cx.simulate_mouse_up(down(60.0), MouseButton::Left, ALT);
    assert_eq!(r.take(), [BEAT]);
}

#[gpui::test]
fn the_pointer_shows_the_zoom_only_over_the_bar_numbers(cx: &mut TestAppContext) {
    let r = Rig::new(cx);
    let (ruler, lanes) = r.read(|v| (v.areas.ruler, v.areas.lanes));
    let x = lanes.center().x;
    for (y, zooms) in [
        (ruler.top() - px(10.), false),
        (ruler.bottom() - px(5.), true),
        (ruler.top() + px(5.), false),
        (ruler.bottom() - px(5.), true),
        (lanes.top() + px(5.), false),
    ] {
        r.cx.simulate_mouse_move(point(x, y), None, ALT);
        assert_eq!(cursor_style(r.cx) == "ResizeUpDown", zooms, "{y}");
    }
}
