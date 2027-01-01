//! The keys for zooming, their hints and the Zoom tool in the Tracks area.

use super::*;
use gpui::{CursorStyle, Size};
use std::ops::Range;

pub(crate) const NONE: Modifiers = Modifiers {
    control: false,
    alt: false,
    shift: false,
    platform: false,
    function: false,
};

/// Press, moves and release of the Zoom tool: as on Linux, on the Mac, where GPUI makes a
/// press with ⌃ one of the right button, on the Mac if ⌃ is let go before the button, and
/// with a real right button.
pub(crate) const HANDS: [[(MouseButton, Modifiers); 3]; 4] = [
    [(MouseButton::Left, ZOOM); 3],
    [
        (MouseButton::Right, OPTION),
        (MouseButton::Left, ZOOM),
        (MouseButton::Right, OPTION),
    ],
    [
        (MouseButton::Right, OPTION),
        (MouseButton::Left, ZOOM),
        (MouseButton::Left, OPTION),
    ],
    [(MouseButton::Right, OPTION); 3],
];
pub(crate) const OPTION: Modifiers = Modifiers { alt: true, ..NONE };

pub(crate) fn draw_around(
    cx: &mut VisualTestContext,
    from: Point<Pixels>,
    to: Point<Pixels>,
    hand: usize,
) {
    let [(button, keys), (held, held_keys), _] = HANDS[hand];
    cx.simulate_mouse_down(from, button, keys);
    for step in 1..=4 {
        let at = from + (to - from) * (step as f32 / 4.0);
        cx.simulate_mouse_move(at, held, held_keys);
    }
}

pub(crate) fn let_go(cx: &mut VisualTestContext, at: Point<Pixels>, hand: usize) {
    let [_, _, (button, keys)] = HANDS[hand];
    cx.simulate_mouse_up(at, button, keys);
}

pub(crate) fn zoom_tool(
    cx: &mut VisualTestContext,
    from: Point<Pixels>,
    to: Point<Pixels>,
    hand: usize,
) {
    draw_around(cx, from, to, hand);
    let_go(cx, to, hand);
}

/// The pointer that the window shows now.
pub(crate) fn cursor_style(cx: &VisualTestContext) -> serde_json::Value {
    cx.read(|cx| cx.debug_state()["windows"][0]["cursor_style"].clone())
}

fn zoom(r: &mut Rig, from: Point<Pixels>, to: Point<Pixels>, hand: usize) {
    zoom_tool(r.cx, from, to, hand);
    r.frames();
}

/// Whether these times and tracks fill the lanes.
fn shows(r: &mut Rig, time: Range<Ticks>, rows: Range<usize>) -> bool {
    r.timeline(|t| {
        let Size { width, height } = t.areas.lanes.size.map(f32::from);
        let [left, right] = [time.start, time.end].map(|tick| t.viewport.x_of(tick as f64));
        let [top, bottom] = [rows.start, rows.end].map(|row| t.y_of_row(row));
        (0.0..0.03 * width).contains(&left)
            && (0.97 * width..=width).contains(&right)
            && top.abs() < 0.5
            && (bottom - height).abs() < 0.5
    })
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
        let before = r.view();
        r.press("cmd-=", false);
        let once = r.view();
        assert!(once.ticks_per_px() < before.ticks_per_px());
        assert_eq!(once.track_height(), before.track_height());
        // From the keypad, and from keyboards with a key for "+".
        r.press("cmd-+", false);
        assert!(r.view().ticks_per_px() < once.ticks_per_px());
        r.press("cmd--", false);
        r.press("cmd--", false);
        assert!((r.view().ticks_per_px() - before.ticks_per_px()).abs() < 1e-6);
    }
    r.press("cmd-k", false);
    r.edit_tempo();
    let before = r.view();
    r.press("cmd-=", false);
    assert_eq!(r.view(), before);
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_wheel_zooms_around_the_pointer(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let p = r.at(2 * BAR, 1);
    let tick = r.tick_at(p);
    let before = r.view().ticks_per_px();
    r.scroll(p, point(px(0.), px(30.)), Modifiers::control());
    let after = r.view().ticks_per_px();
    assert!(after < before);
    assert!((r.tick_at(p) - tick).abs() < 0.01);
    r.scroll(p, point(px(0.), px(-30.)), ZOOM);
    assert!((r.view().ticks_per_px() - before).abs() < 0.001);
}

#[gpui::test]
fn the_zoom_sliders_name_their_keys(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let [horizontal, vertical] = if cfg!(target_os = "macos") {
        ["⌘← ⌘→ or ⌘− ⌘+. Hold ⌃⌥", "⌘↑ ⌘↓"]
    } else {
        [
            "Ctrl+Left Ctrl+Right or Ctrl+− Ctrl++. Hold Ctrl+Alt",
            "Ctrl+Up Ctrl+Down",
        ]
    };
    let horizontal: &str =
        format!("Zoom Horizontal   {horizontal} and drag around an area, or click to go back")
            .leak();
    let vertical: &str = format!("Zoom Vertical   {vertical}").leak();
    // The bar is narrow between two panels in the smallest window.
    for (width, side) in [(1440., None), (1120., Some(Side::People))] {
        r.cx.simulate_resize(size(px(width), MIN_WINDOW.height));
        r.shell.clone().update(r.cx, |shell, cx| {
            shell.layout.side = side;
            cx.notify();
        });
        r.frames();
        for (slider, tip) in [("zoom-horizontal", horizontal), ("zoom-vertical", vertical)] {
            let at = r.center(slider);
            r.cx.simulate_mouse_move(at, None, NONE);
            r.cx.executor().advance_clock(Duration::from_secs(1));
            r.frames();
            assert!(r.is_shown(tip), "{slider} at {width}");
        }
    }
    r.cx.simulate_resize(size(px(1600.), MIN_WINDOW.height));
    r.shell.clone().update(r.cx, |shell, cx| {
        shell.layout.side = None;
        cx.notify();
    });
    r.frames();
    let region = r.at(BAR / 4, 0);
    r.click(region);
    r.press("p", false);
    r.tick();
    r.frames();
    for (slider, tip) in [
        ("roll-zoom-horizontal", horizontal),
        ("roll-zoom-vertical", vertical),
    ] {
        let at = r.center(slider);
        r.cx.simulate_mouse_move(at, None, NONE);
        r.cx.executor().advance_clock(Duration::from_secs(1));
        r.frames();
        assert!(r.is_shown(tip), "{slider}");
    }
}

#[gpui::test]
fn the_zoom_tool_fills_the_view_with_an_area_and_clicks_go_back(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let all = r.view();
    let clips = r.project(|p| p.clips().len());
    let region = r.at(100 * T, 1);
    r.click(region);
    let selected = r.selected();
    for hand in 0..HANDS.len() {
        // From a region up to an empty place: it does not matter where one begins.
        let (from, to) = (r.at(3 * BAR, 3), r.at(BAR, 1));
        zoom(&mut r, from, to, hand);
        assert!(shows(&mut r, BAR..3 * BAR, 1..4), "{hand}");
        let phrase = r.view();
        let (from, to) = (r.at(BAR, 2), r.at(BAR + BAR / 2, 3));
        zoom(&mut r, from, to, hand);
        assert!(shows(&mut r, BAR..BAR + BAR / 2, 2..4), "{hand}");
        // One zooms in to look around and to edit.
        let at = r.at(BAR, 2);
        r.scroll(at, point(px(-200.), px(0.)), NONE);
        r.press("m", false);
        for wanted in [phrase, all, all] {
            let at = r.at(BAR + BAR / 4, 2);
            zoom(&mut r, at, at + point(px(4.), px(3.)), hand);
            assert_eq!(r.view(), wanted, "{hand}");
            assert_eq!(r.shell(|s| s.open_popup), None);
        }
    }
    assert_eq!(r.project(|p| p.clips().len()), clips);
    assert_eq!(r.selected(), selected);
}

#[gpui::test]
fn a_flat_area_means_time_and_a_narrow_one_means_tracks(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let all = r.view();
    let (from, to) = (r.at(BAR, 1), r.at(2 * BAR, 1));
    zoom(&mut r, from, to + point(px(0.), px(9.)), 0);
    let time = r.view();
    assert!(time.ticks_per_px() < all.ticks_per_px());
    assert_eq!(time.track_height(), all.track_height());
    zoom(&mut r, from, from, 0);
    assert_eq!(r.view(), all);

    let to = r.at(BAR, 2);
    zoom(&mut r, from, to + point(px(9.), px(0.)), 0);
    let tracks = r.view();
    assert!(tracks.track_height() > all.track_height());
    assert_eq!(tracks.ticks_per_px(), all.ticks_per_px());
    assert_eq!(tracks.tick_at(0.), all.tick_at(0.));
    zoom(&mut r, from, from, 0);

    // The area ends at the edge of the lanes, and there are no tracks to show below the last.
    for _ in 0..4 {
        r.press("cmd-up", false);
    }
    let low = r.view();
    let count = r.project(|p| p.track_count());
    let lanes = r.timeline(|t| t.areas.lanes);
    let from = r.at(2 * BAR, count);
    let end = r.tick_at(lanes.bottom_right()) as Ticks;
    zoom(
        &mut r,
        from,
        lanes.bottom_right() + point(px(500.), px(500.)),
        0,
    );
    assert_eq!(r.view().track_height(), low.track_height());
    assert!(r.view().ticks_per_px() < low.ticks_per_px());
    let edge = r.at(end, 0).x - lanes.right();
    assert!((px(-0.03) * f32::from(lanes.size.width)..=px(0.)).contains(&edge));
}

#[gpui::test]
fn open_lanes_come_along_and_keep_their_height(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("a", false);
    let triangle = r.header(0, 17., 63.);
    r.click(triangle);
    let lane = r.timeline(|t| t.lanes_below(0));
    assert!(lane > 0.);
    let below = |r: &mut Rig| r.timeline(|t| t.y_of_row(0) + t.viewport.track_height());
    for _ in 0..3 {
        r.press("cmd-down", false);
    }
    let center = r.timeline(|t| t.areas.lanes.center());
    r.scroll(center, point(px(0.), px(5000.)), NONE);
    let all = r.view();
    let click = |r: &mut Rig| {
        let at = r.at(BAR, 1);
        zoom(r, at, at, 1);
        assert_eq!(r.view(), all);
    };

    let (from, to) = (r.at(BAR, 0), r.at(2 * BAR, 1));
    zoom(&mut r, from, to, 1);
    assert!(shows(&mut r, BAR..2 * BAR, 0..2));
    click(&mut r);

    // From the lane into the tracks below: only its own track is left out.
    let y = r.timeline(|t| t.lane_bounds(0).bottom()) + px(5.);
    let (from, to) = (point(r.at(BAR, 0).x, y), r.at(2 * BAR, 2));
    zoom(&mut r, from, to, 1);
    assert!(below(&mut r).abs() < 0.5);
    let height = r.timeline(|t| f32::from(t.areas.lanes.size.height));
    assert!((r.timeline(|t| t.y_of_row(3)) - height).abs() < 0.5);
    click(&mut r);

    // Only in the lane: it comes to the top.
    zoom(&mut r, from, point(to.x, y + px(40.)), 1);
    assert!(below(&mut r).abs() < 0.5);
    assert_eq!(r.view().track_height(), all.track_height());
    assert!(r.view().ticks_per_px() < all.ticks_per_px());
    click(&mut r);
}

#[gpui::test]
fn escape_ends_the_zoom_tool_and_the_rest_of_the_drag_does_nothing(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let all = r.view();
    let (from, to) = (r.at(BAR, 1), r.at(3 * BAR, 2));
    zoom(&mut r, from, to, 1);
    let phrase = r.view();
    assert_ne!(phrase, all);
    draw_around(r.cx, from, to, 1);
    // The view waits for the release.
    assert_eq!(r.view(), phrase);
    r.press("escape", false);
    r.cx.simulate_mouse_move(from, MouseButton::Left, ZOOM);
    let_go(r.cx, from, 1);
    assert_eq!(r.view(), phrase);
}

#[gpui::test]
fn the_zoom_tool_leaves_other_drags_and_the_headers_alone(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let all = r.view();
    let (track, start) = r.clip(DRUMS);
    let from = r.at(start + 100 * T, 1);
    let to = from + point(px(200.), px(0.));
    r.drag_moves(from, to, NONE);
    r.cx.simulate_mouse_down(to, MouseButton::Right, OPTION);
    r.cx.simulate_mouse_up(to, MouseButton::Right, OPTION);
    assert_eq!(r.clip(DRUMS), (track, start));
    r.cx.simulate_mouse_up(to, MouseButton::Left, NONE);
    assert_ne!(r.clip(DRUMS), (track, start));
    assert_eq!(r.view(), all);

    let header = r.header(1, 100., 40.);
    zoom(&mut r, header, header, 1);
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Track));
}

#[gpui::test]
fn a_click_goes_back_from_zoom_to_fit_and_z_from_the_same_view(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let all = r.view();
    let region = r.at(100 * T, 1);
    r.click(region);
    r.press("z", false);
    let fitted = r.view();
    let click = |r: &mut Rig| {
        let at = r.timeline(|t| t.areas.lanes.center());
        zoom(r, at, at, 0);
        r.view()
    };
    assert_eq!(click(&mut r), all);
    r.press("z", false);
    assert_eq!(r.view(), fitted);
    let (from, to) = (r.at(100 * T, 1), r.at(500 * T, 1));
    zoom(&mut r, from, to, 0);
    assert_eq!(click(&mut r), fitted);
    r.press("z", false);
    assert_eq!(r.view(), all);
}

#[gpui::test]
fn during_playback_and_recording_the_view_stays_where_one_has_zoomed(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.document.update(r.cx, |w, cx| {
        w.session_mut().use_offline_input(1);
        w.select_track(TrackId::from_raw(2), cx);
    });
    for (key, records) in [("space", false), ("r", true)] {
        r.press(key, false);
        r.advance(100);
        let (from, to) = (r.at(4 * BAR, 1), r.at(5 * BAR, 2));
        zoom(&mut r, from, to, 1);
        let phrase = r.view();
        assert!(phrase.x_of(r.playhead()) < 0.);
        r.advance(100);
        r.frames();
        assert!(r.is_playing());
        assert_eq!(r.transport().recording, records);
        assert_eq!(r.view(), phrase);
        r.press("space", false);
        zoom(&mut r, from, from, 1);
    }
}

#[gpui::test]
fn the_crosshair_comes_and_goes_with_the_keys(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let region = r.at(100 * T, 1);
    r.cx.simulate_mouse_move(region, None, NONE);
    r.frames();
    let cursor = |r: &mut Rig| r.timeline(|t| t.cursor);
    let before = cursor(&mut r);
    assert_ne!(before, Some(CursorStyle::Crosshair));
    for (keys, wanted) in [(ZOOM, Some(CursorStyle::Crosshair)), (NONE, before)] {
        r.cx.simulate_modifiers_change(keys);
        r.frames();
        assert_eq!(cursor(&mut r), wanted);
    }
    // In the ruler there is no such tool.
    let ruler = r.in_seek_strip(BAR);
    r.cx.simulate_mouse_move(ruler, None, ZOOM);
    assert_ne!(cursor(&mut r), Some(CursorStyle::Crosshair));
}

/// The backdrop of a menu passes a press of the right button on, so that the next menu opens.
#[gpui::test]
fn a_press_of_the_zoom_tool_next_to_a_menu_only_closes_it(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let region = r.at(BAR / 4, 0);
    r.double_click(region);
    r.tick();
    r.frames();
    let editor = r.cx.debug_bounds("region-editor").unwrap();
    let (track, header) = (r.at(100 * T, 1), r.header(1, 100., 40.));
    for at in [track, editor.center()] {
        r.right_click(region);
        assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Region));
        let before = r.view();
        zoom(&mut r, at, at, 1);
        assert_eq!(r.shell(|s| s.open_popup), None);
        assert_eq!(r.selected(), [MIDI]);
        assert_eq!(r.view(), before);
    }
    // There is no such tool over the headers.
    r.right_click(region);
    zoom(&mut r, header, header, 1);
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Track));
}

#[gpui::test]
fn the_pointer_follows_the_keys_over_an_editor_without_the_focus(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    for (row, key) in [(0, "p"), (1, "e")] {
        let region = r.at(BAR / 4, row);
        r.click(region);
        r.press(key, false);
        r.tick();
        r.frames();
        r.click(region);
        let lanes = r.cx.debug_bounds("region-editor").unwrap().center() + point(px(0.), px(20.));
        r.cx.simulate_mouse_move(lanes, None, NONE);
        r.frames();
        let before = cursor_style(r.cx);
        for (keys, has_tool) in [(ZOOM, true), (NONE, false)] {
            r.cx.simulate_modifiers_change(keys);
            r.frames();
            let now = cursor_style(r.cx);
            assert_eq!(now == "Crosshair", has_tool, "{key}: {now}");
            assert!(has_tool || now == before);
        }
        r.press(key, false);
        r.frames();
    }
}

#[gpui::test]
fn the_bar_of_the_piano_roll_fits_beside_each_panel(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let region = r.at(BAR / 4, 0);
    r.double_click(region);
    r.tick();
    r.press("cmd-a", false);
    let tools = [
        "roll-close",
        "roll-chosen",
        "roll-quantize",
        "roll-pointer",
        "roll-pencil",
        "roll-velocity",
        "roll-snap",
        "roll-menu",
    ];
    let more = ["roll-Q-Range", "roll-zoom-vertical", "roll-zoom-horizontal"];
    for side in [None, Some(Side::People), Some(Side::Audio)] {
        r.shell.clone().update(r.cx, |shell, cx| {
            shell.layout.side = side;
            cx.notify();
        });
        for width in (1120..1700).step_by(8) {
            (r.cx).simulate_resize(size(px(width as f32), MIN_WINDOW.height));
            r.frames();
            let end = width as f32 - side.map_or(0., Side::width);
            let shown = (more.into_iter()).filter(|it| r.cx.debug_bounds(it).is_some());
            let all: Vec<_> = tools.into_iter().chain(shown).collect();
            lie_apart(&mut r, end, &all);
            // The fields need no more room than there is beside the inspector alone.
            assert!(side.is_some() || all.contains(&more[0]), "{width}");
            assert_eq!(all.len() == 11, all.contains(&more[1]), "{width}");
        }
        if side == Some(Side::Audio) {
            r.cx.simulate_resize(MIN_WINDOW);
            r.frames();
            r.click_and_draw("roll-quantize");
            let last = r.cx.debug_bounds("roll-menu-Q-Range").unwrap();
            assert!(last.bottom() <= MIN_WINDOW.height);
            r.click_and_draw("roll-menu-Q-Strength");
            // While one types, the field also has the place of the number of selected notes.
            let editing: Vec<_> = (["roll-close", "roll-quantize-field"].into_iter())
                .chain(tools.into_iter().skip(3))
                .collect();
            assert!(r.is_shown("text-field"));
            assert!(!r.is_shown("roll-quantize"));
            let end = f32::from(MIN_WINDOW.width) - Side::Audio.width();
            lie_apart(&mut r, end, &editing);
            r.press("escape", false);
            r.frames();
            assert!(r.is_shown("roll-quantize"));
        }
    }
}
