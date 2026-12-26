//! The Zoom tool while ⌃⌥ are held.

use super::*;
use crate::ui_tests::zoom::{HANDS, cursor_style, draw_around, let_go, zoom_tool};

impl Rig<'_> {
    /// Whether these times fill the view, and these keys fill it or are in its middle.
    fn shows(&self, time: std::ops::Range<Ticks>, low: u8, high: u8) -> bool {
        let [left, right] = [time.start, time.end].map(|t| self.at(t, low).x);
        self.read(|r| {
            let lanes = r.areas.lanes;
            let height = px(r.viewport.track_height());
            let above = r.y(high) - lanes.top();
            let below = lanes.bottom() - r.y(low) - height;
            let margin = lanes.size.width * 0.03;
            (lanes.left()..lanes.left() + margin).contains(&left)
                && (lanes.right() - margin..=lanes.right()).contains(&right)
                && (above - below).abs() < px(0.5)
                && (above.abs() < px(0.5) || height == px(KEY_HEIGHTS.end))
        })
    }
}

#[gpui::test]
fn an_area_fills_the_view_and_clicks_go_back(cx: &mut TestAppContext) {
    let r = Rig::new(cx);
    let roll = r.roll.clone();
    r.cx.update(|_, cx| {
        cx.subscribe(&roll, |_, _: &OpenMenu, _| panic!("opened a menu"))
            .detach();
    });
    r.cx.simulate_click(r.at(1200 * T, 60), NONE);
    assert_eq!(r.selected(), [1]);
    r.take();
    let all = r.view();
    for hand in 0..HANDS.len() {
        // It begins on a note, which stays where it is.
        let (from, to) = (r.at(3000 * T, 64), r.at(960 * T, 58));
        zoom_tool(r.cx, from, to, hand);
        assert!(r.shows(960 * T..3000 * T, 58, 64), "{hand}");
        let phrase = r.view();
        let (from, to) = (r.at(960 * T, 61), r.at(1920 * T, 60));
        zoom_tool(r.cx, from, to, hand);
        assert!(r.shows(960 * T..1920 * T, 60, 61), "{hand}");
        for wanted in [phrase, all, all] {
            let at = r.at(1200 * T, 60);
            zoom_tool(r.cx, at, at + point(px(4.), px(3.)), hand);
            assert_eq!(r.view(), wanted, "{hand}");
        }
    }
    assert_eq!(r.selected(), [1]);
    assert_eq!(r.take(), []);
}

#[gpui::test]
fn a_flat_area_means_time_and_a_narrow_one_means_keys(cx: &mut TestAppContext) {
    let r = Rig::new(cx);
    let all = r.view();
    let (from, to) = (r.at(960 * T, 60), r.at(1920 * T, 60));
    zoom_tool(r.cx, from, to + point(px(0.), px(9.)), 0);
    assert!(r.view().ticks_per_px() < all.ticks_per_px());
    assert_eq!(r.view().track_height(), all.track_height());
    zoom_tool(r.cx, from, from, 0);
    zoom_tool(r.cx, from, r.at(960 * T, 62), 0);
    assert!(r.view().track_height() > all.track_height());
    assert_eq!(r.view().ticks_per_px(), all.ticks_per_px());
    zoom_tool(r.cx, from, from, 0);
    assert_eq!(r.view(), all);

    // If the keys are very low, there is nothing below them.
    r.roll.update(r.cx, |r, cx| {
        (r.viewport).zoom_rows_at(0., 0., r.extent(), KEY_HEIGHTS);
        cx.notify();
    });
    r.cx.run_until_parked();
    let low = r.view();
    let lanes = r.read(|r| r.areas.lanes);
    assert!(px(128.) < lanes.size.height - px(20.));
    let to = lanes.bottom_right();
    zoom_tool(r.cx, to - point(px(300.), px(15.)), to, 0);
    assert!(r.view().ticks_per_px() < low.ticks_per_px());
    assert_eq!(r.view().track_height(), low.track_height());
}

#[gpui::test]
fn the_tool_outlives_an_edit_but_not_escape_or_another_region(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let all = r.view();
    let (from, to) = (r.at(960 * T, 62), r.at(1920 * T, 60));
    draw_around(r.cx, from, to, 1);
    r.key("escape");
    r.cx.simulate_mouse_move(from, MouseButton::Left, NONE);
    let_go(r.cx, from, 1);
    assert_eq!(r.view(), all);

    // Somebody else has the region and moves a note in it.
    let mut c = content();
    c.locked_by = Some("Ben".into());
    r.set(Some(c.clone()));
    draw_around(r.cx, from, to, 1);
    Arc::make_mut(&mut c.notes)[0].key += 1;
    r.set(Some(c.clone()));
    let_go(r.cx, to, 1);
    assert!(r.shows(960 * T..1920 * T, 60, 62));

    // They delete a selected note. Escape must not select it again.
    r.key("cmd-a");
    assert_eq!(r.selected().len(), 3);
    draw_around(r.cx, from, to, 1);
    c.notes = c.notes[1..].into();
    r.set(Some(c.clone()));
    r.key("escape");
    let_go(r.cx, to, 1);
    assert_eq!(r.selected().len(), 2);
    r.key("right");

    // A second zoom, because the view before the first one is what the other region shows.
    zoom_tool(r.cx, from, to, 1);
    c.id += 1;
    r.set(Some(c));
    let other = r.view();
    assert!(other.ticks_per_px() >= all.ticks_per_px());
    zoom_tool(r.cx, from, from, 1);
    assert_eq!(r.view(), other);
}

#[gpui::test]
fn a_crosshair_shows_the_tool(cx: &mut TestAppContext) {
    let r = Rig::new(cx);
    let note = r.at(1200 * T, 60);
    let mut cursor = |keys| {
        r.cx.simulate_mouse_move(note, None, keys);
        cursor_style(r.cx)
    };
    assert_eq!(cursor(NONE), "OpenHand");
    let keys = Modifiers {
        control: true,
        alt: true,
        ..NONE
    };
    assert_eq!(cursor(keys), "Crosshair");

    // It stays until the release, also outside of the editor.
    draw_around(r.cx, note, note - point(px(0.), px(500.)), 1);
    assert_eq!(cursor_style(r.cx), "Crosshair");
}
