//! Fitting the Piano Roll as the pane changes and zooming it by hand.

use super::*;
use crate::ui_tests::zoom::{OPTION, zoom_tool};

const VERTICAL: &str = "roll-zoom-vertical";
const HORIZONTAL: &str = "roll-zoom-horizontal";
const WIDE: f32 = 1200.0;

fn spanning() -> RollContent {
    let c = content();
    RollContent {
        id: 43,
        region: (c.offset, c.offset + 8 * BAR),
        notes: Arc::from([
            RollNote {
                key: 27,
                ..c.notes[0]
            },
            RollNote {
                key: 51,
                start: 3 * BAR,
                ..c.notes[1]
            },
            RollNote {
                key: 75,
                start: 7 * BAR,
                ..c.notes[2]
            },
        ]),
        ..c
    }
}

fn frames(r: &mut Rig) {
    for _ in 0..2 {
        r.cx.update(|window, cx| window.simulate_next_frame(cx));
        r.cx.run_until_parked();
    }
}

fn resize(r: &mut Rig, width: f32, height: f32) {
    r.cx.simulate_resize(size(px(width), px(height)));
    frames(r);
}

fn time(view: Viewport) -> (f64, f64) {
    (view.ticks_per_px(), view.tick_at(0.0))
}

fn rows(view: Viewport) -> (f32, f32) {
    (view.track_height(), view.y_of_track(0))
}

fn drag_slider(r: &mut Rig, id: &'static str, from: f32, to: f32) -> Pixels {
    let bar = r.cx.debug_bounds(id).unwrap();
    let x = |level| bar.left() + px(7.0) + (bar.size.width - px(14.0)) * level;
    let y = bar.center().y;
    let from = point(x(from), y);
    r.cx.simulate_mouse_move(from, None, NONE);
    r.drag(from, point(x(to), y), NONE);
    frames(r);
    x(to)
}

fn knob(r: &mut Rig, id: &'static str) -> Pixels {
    let bar = r.cx.debug_bounds(id).unwrap();
    r.cx.update(|window, _| {
        window
            .painted_quads()
            .iter()
            .find_map(|quad| {
                let bounds = quad.bounds.map(|p| px(p.0 / window.scale_factor()));
                (bar.contains(&bounds.center())
                    && quad.background.as_solid() == Some(widgets::theme::handle()))
                .then_some(bounds.center().x)
            })
            .unwrap()
    })
}

fn focus(r: &mut Rig) {
    r.roll
        .update_in(r.cx, |roll, window, cx| roll.focus.focus(window, cx));
}

/// Half of the strip up and down again can lose a fraction of a point.
fn came_back(view: Viewport, before: Viewport) {
    assert_eq!(time(view), time(before));
    assert_eq!(view.track_height(), before.track_height());
    assert!((view.y_of_track(0) - before.y_of_track(0)).abs() < 1e-3);
}

fn floor(r: &Rig) {
    r.read(|roll| keys_reach_bottom(roll.viewport, roll.extent().height));
}

fn keys_reach_bottom(view: Viewport, height: f32) {
    let least = (height / 128.0).max(1.0);
    assert!((view.track_height() - least).abs() < 1e-3, "{height}");
    assert!(view.y_of_track(128) >= height, "{height}");
}

#[gpui::test]
fn a_pane_grown_from_low_fits_the_same_notes_as_a_pane_opened_high(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut c = spanning();
    resize(&mut r, WIDE, 294.0);
    r.set(Some(c.clone()));
    let low = r.view();
    resize(&mut r, WIDE, 700.0);
    let high = r.view();
    let height = r.read(|roll| roll.extent().height);
    assert!((51.0 * high.track_height() - height).abs() < 0.01);
    assert!(high.track_height() > low.track_height());
    c.id += 1;
    r.set(Some(c));
    assert_eq!(r.view(), high);
}

#[gpui::test]
fn every_step_of_a_resize_fits_like_a_fresh_view(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut c = spanning();
    let mut heights = vec![294_i32];
    for step in (1..=7).cycle() {
        let next = (*heights.last().unwrap() + step).min(700);
        heights.push(next);
        if next == 700 {
            break;
        }
    }
    let fresh: Vec<_> = heights
        .iter()
        .map(|&h| {
            resize(&mut r, WIDE, h as f32);
            c.id += 1;
            r.set(Some(c.clone()));
            r.view()
        })
        .collect();
    let steps = heights.iter().zip(&fresh);
    for (&h, &expected) in steps.clone().chain(steps.rev()) {
        resize(&mut r, WIDE, h as f32);
        assert_eq!(r.view(), expected, "{h}");
    }
}

#[gpui::test]
fn each_manual_zoom_or_scroll_keeps_just_the_directions_it_changed(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut c = spanning();
    for (gesture, changes_time, changes_rows) in [
        ("time key", true, false),
        ("row key", false, true),
        ("time slider", true, false),
        ("row slider", false, true),
        ("pinch", true, false),
        ("sideways scroll", true, false),
        ("vertical scroll", false, true),
        ("zoom tool", true, true),
        ("ruler", true, false),
    ] {
        // Make room for a manual view to stay within bounds at all three sizes.
        resize(&mut r, WIDE + 140.0, 420.0);
        c.id += 1;
        r.set(Some(c.clone()));
        let fresh = r.view();
        resize(&mut r, WIDE, 380.0);
        let fitted = r.view();
        focus(&mut r);
        let lanes = r.read(|roll| roll.areas.lanes);
        let at = lanes.center();
        match gesture {
            "time key" => r.key("cmd-right"),
            "row key" => r.key("cmd-down"),
            "time slider" => {
                drag_slider(&mut r, HORIZONTAL, 0.65, 0.80);
            }
            "row slider" => {
                drag_slider(&mut r, VERTICAL, 0.55, 0.72);
            }
            "pinch" => {
                r.cx.simulate_event(PinchEvent {
                    position: at,
                    delta: 0.3,
                    modifiers: NONE,
                    phase: TouchPhase::Started,
                });
            }
            "sideways scroll" | "vertical scroll" => {
                r.cx.simulate_event(ScrollEvent {
                    position: at,
                    delta: ScrollDelta::Pixels(if changes_time {
                        point(px(-25.0), px(0.0))
                    } else {
                        point(px(0.0), px(25.0))
                    }),
                    touch_phase: TouchPhase::Started,
                    ..Default::default()
                });
            }
            "zoom tool" => zoom_tool(r.cx, at, at + point(px(200.0), px(50.0)), 0),
            "ruler" => {
                let at = point(at.x, lanes.top() - px(5.0));
                r.drag(at, at + point(px(0.0), px(55.0)), OPTION);
            }
            _ => unreachable!(),
        }
        let manual = r.view();
        assert_eq!(time(manual) != time(fitted), changes_time, "{gesture}");
        assert_eq!(rows(manual) != rows(fitted), changes_rows, "{gesture}");
        for (width, height, fit) in [(WIDE + 140.0, 420.0, fresh), (WIDE, 380.0, fitted)] {
            resize(&mut r, width, height);
            let wanted_time = if changes_time { manual } else { fit };
            let wanted_rows = if changes_rows { manual } else { fit };
            assert_eq!(time(r.view()), time(wanted_time), "{gesture} at {height}");
            assert_eq!(rows(r.view()), rows(wanted_rows), "{gesture} at {height}");
        }
    }
}

#[gpui::test]
fn a_click_goes_back_to_the_fit_for_the_new_pane_even_after_a_slider(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    resize(&mut r, WIDE, 294.0);
    let mut c = spanning();
    r.set(Some(c.clone()));
    let low = r.view();
    let at = r.read(|roll| roll.areas.lanes.center());
    zoom_tool(r.cx, at, at + point(px(250.0), px(40.0)), 0);
    assert_ne!(r.view(), low);
    resize(&mut r, WIDE, 700.0);
    let at = r.read(|roll| roll.areas.lanes.center());
    zoom_tool(r.cx, at, at, 0);
    let returned = r.view();
    c.id += 1;
    r.set(Some(c));
    assert_eq!(r.view(), returned);
    let low_note = r.at(3 * BAR, 51);
    zoom_tool(r.cx, low_note, low_note + point(px(250.0), px(40.0)), 0);
    let zoomed = r.view();
    drag_slider(&mut r, HORIZONTAL, 0.50, 0.73);
    assert_ne!(r.view(), zoomed);
    let at = r.read(|roll| roll.areas.lanes.center());
    zoom_tool(r.cx, at, at, 0);
    assert_eq!(r.view(), returned);
}

#[gpui::test]
fn a_former_manual_view_also_grows_to_show_all_the_keys(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    resize(&mut r, WIDE, 294.0);
    r.set(Some(spanning()));
    drag_slider(&mut r, VERTICAL, 0.45, 0.0);
    let low = r.view();
    let at = r.read(|roll| roll.areas.lanes.center());
    zoom_tool(r.cx, at, at + point(px(250.0), px(40.0)), 0);
    assert_ne!(r.view(), low);
    resize(&mut r, WIDE, 700.0);
    let at = r.read(|roll| roll.areas.lanes.center());
    zoom_tool(r.cx, at, at, 0);
    assert_eq!(time(r.view()), time(low));
    floor(&r);
}

#[gpui::test]
fn another_region_gets_a_new_fit_even_with_the_same_notes(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut c = spanning();
    resize(&mut r, WIDE, 294.0);
    r.set(Some(c.clone()));
    let fitted = r.view();
    let at = r.read(|roll| roll.areas.lanes.center());
    zoom_tool(r.cx, at, at + point(px(250.0), px(40.0)), 0);
    focus(&mut r);
    r.key("cmd-down");
    r.key("cmd-right");
    assert_ne!(r.view(), fitted);
    c.id += 1;
    r.set(Some(c.clone()));
    assert_eq!(r.view(), fitted);
    resize(&mut r, WIDE, 700.0);
    let at = r.read(|roll| roll.areas.lanes.center());
    let higher = r.view();
    assert!(higher.track_height() > fitted.track_height());
    zoom_tool(r.cx, at, at, 0);
    assert_eq!(r.view(), higher);
    c.id += 1;
    r.set(Some(c));
    assert_eq!(r.view(), higher);
}

#[gpui::test]
fn the_strip_refits_untouched_rows_and_keeps_the_middle_of_manual_rows(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.set(Some(spanning()));
    r.widget("roll-velocity");
    let closed = r.view();
    r.widget("roll-velocity");
    assert!(r.view().track_height() < closed.track_height());
    r.widget("roll-velocity");
    assert_eq!(r.view(), closed);

    // Opening would pan these manual rows back to the position of the old fit.
    r.roll.update(r.cx, |roll, cx| {
        let extent = roll.extent();
        roll.viewport.pan(0.0, 30.0, extent);
        cx.notify();
    });
    r.cx.run_until_parked();
    let manual = r.view();
    r.widget("roll-velocity");
    assert_eq!(r.view().track_height(), manual.track_height());
    r.widget("roll-velocity");
    came_back(r.view(), manual);

    focus(&mut r);
    r.key("cmd-down");
    let manual = r.view();
    let y = r.at(3 * BAR, 51).y;
    let height = r.read(|roll| roll.areas.lanes.size.height);
    r.widget("roll-velocity");
    let open = r.read(|roll| roll.areas.lanes.size.height);
    assert_eq!(r.view().track_height(), manual.track_height());
    assert_eq!(time(r.view()), time(manual));
    assert!((r.at(3 * BAR, 51).y - y - (open - height) / 2.0).abs() < px(0.01));
    r.widget("roll-velocity");
    came_back(r.view(), manual);
}

#[gpui::test]
fn a_note_in_the_hand_stays_there_while_the_pane_changes(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    resize(&mut r, WIDE, 380.0);
    let mut c = spanning();
    // The lowest keys would also move as soon as there is room below them.
    for (note, key) in Arc::make_mut(&mut c.notes).iter_mut().zip([0, 12, 24]) {
        note.key = key;
    }
    r.set(Some(c.clone()));
    let before = r.view();
    let from = r.at(3 * BAR + 240 * T, 12);
    let to = from + point(px(110.0), px(-40.0));
    r.drag(from, to, NONE);
    let wanted = r.edits();
    assert_eq!(wanted.len(), 1);
    r.cx.simulate_mouse_down(from, MouseButton::Left, NONE);
    r.cx.simulate_mouse_move(to - point(px(9.0), px(0.0)), MouseButton::Left, NONE);
    // Such as the key that closes the inspector.
    resize(&mut r, WIDE + 225.0, 420.0);
    assert_eq!(r.view(), before);
    r.cx.simulate_mouse_move(to, MouseButton::Left, NONE);
    r.cx.simulate_mouse_up(to, MouseButton::Left, NONE);
    assert_eq!(r.edits(), wanted);
    frames(&mut r);
    let after = r.view();
    c.id += 1;
    r.set(Some(c));
    assert_eq!(after, r.view());
    assert_ne!(time(after), time(before));
}

#[gpui::test]
fn no_notes_one_note_and_all_keys_fit_in_the_middle(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let chrome = 320.0 - r.read(|roll| roll.extent().height);
    for (case, keys) in [0..0, 60..61, 0..128].into_iter().enumerate() {
        let mut c = spanning();
        c.id += case as u128;
        c.notes = keys
            .clone()
            .map(|key| RollNote {
                id: u128::from(key) + 1,
                key,
                ..c.notes[0]
            })
            .collect();
        let (low, high) = if keys.is_empty() {
            (60, 60)
        } else {
            (keys.start, keys.end - 1)
        };
        for h in [100.0, 128.0, 129.0, 400.0, 700.0, 1200.0] {
            resize(&mut r, WIDE, chrome + h);
            c.id += 1;
            r.set(Some(c.clone()));
            r.read(|roll| {
                let lanes = roll.areas.lanes;
                let height = px(roll.viewport.track_height());
                let above = roll.y(high) - lanes.top();
                let below = lanes.bottom() - roll.y(low) - height;
                assert!((above - below).abs() < px(0.01), "{case} at {h}");
                assert!(height <= px(16.0));
                assert!(roll.viewport.y_of_track(128) >= h);
            });
        }
    }
}

#[gpui::test]
fn the_key_and_slider_cannot_zoom_out_below_the_bottom_key(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let chrome = 320.0 - r.read(|roll| roll.extent().height);
    resize(&mut r, WIDE, chrome + 100.0);
    r.set(Some(spanning()));
    focus(&mut r);
    for _ in 0..16 {
        r.key("cmd-up");
    }
    for h in [
        100.0, 127.0, 128.0, 129.0, 200.0, 300.0, 400.0, 500.0, 600.0, 700.0, 800.0, 900.0, 1000.0,
        1100.0, 1200.0,
    ] {
        resize(&mut r, WIDE, chrome + h);
        floor(&r);
        r.key("cmd-down");
        r.key("cmd-up");
        floor(&r);
        drag_slider(&mut r, VERTICAL, 0.55, 0.0);
        floor(&r);
    }
    // Check each point of height without drawing a window for each one.
    r.roll.update(r.cx, |roll, cx| {
        let origin = point(roll.areas.keys.left(), roll.areas.ruler.top());
        let width = roll.areas.keys.size.width + roll.areas.lanes.size.width;
        let extra = px(RULER) + roll.areas.strip.size.height;
        let pane = |height| Rect::new(origin, size(width, px(height) + extra));
        roll.prepare(pane(100.0));
        roll.set_zoom_level(Axis::Vertical, 0.0, cx);
        for height in 100..=1200 {
            let height = height as f32;
            roll.prepare(pane(height));
            keys_reach_bottom(roll.viewport, height);
            roll.zoom_key("down");
            roll.zoom_key("up");
            keys_reach_bottom(roll.viewport, height);
            roll.set_zoom_level(Axis::Vertical, 0.55, cx);
            roll.set_zoom_level(Axis::Vertical, 0.0, cx);
            keys_reach_bottom(roll.viewport, height);
        }
    });
}

#[gpui::test]
fn all_keys_stay_in_view_when_a_manual_view_grows_and_shrinks(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let chrome = 320.0 - r.read(|roll| roll.extent().height);
    let high = chrome + 512.0;
    let low = chrome + 204.0;
    resize(&mut r, WIDE, high);
    r.set(Some(spanning()));

    // The smaller fit is 204 / 51, the same as the old minimum of 512 / 128.
    let old_min = r.read(|roll| roll.key_heights().start);
    resize(&mut r, WIDE, low);
    assert_eq!(r.view().track_height(), old_min);

    focus(&mut r);
    for _ in 0..16 {
        r.key("cmd-up");
    }
    floor(&r);
    resize(&mut r, WIDE, high);
    floor(&r);
    resize(&mut r, WIDE, low);
    floor(&r);
    for _ in 0..2 {
        r.widget("roll-velocity");
        floor(&r);
    }

    let before = r.view();
    let at = r.read(|roll| roll.areas.lanes.center());
    zoom_tool(r.cx, at, at + point(px(250.0), px(40.0)), 0);
    assert_ne!(r.view(), before);
    resize(&mut r, WIDE, high);
    resize(&mut r, WIDE, low);
    let at = r.read(|roll| roll.areas.lanes.center());
    zoom_tool(r.cx, at, at, 0);
    assert_eq!(r.view(), before);
}

#[test]
fn the_lowest_key_label_stays_above_its_bottom_and_tall_rows_keep_centered_labels() {
    for height in [100.0_f32, 128.0, 129.0, 400.0, 700.0, 1200.0] {
        let h = px((height / 128.0).max(KEY_HEIGHTS.start));
        let top = h * 127.0;
        let y = paint::key_label_y(0, top, h);
        assert!(y + px(4.5) <= top + h, "{height}");
        let next = paint::key_label_y(12, top - h * 12.0, h);
        assert!(y - next >= px(8.0), "{height}");
    }
    for key in (0..=127).step_by(12) {
        let top = px(row(key) as f32 * 16.0);
        assert_eq!(paint::key_label_y(key, top, px(16.0)), top + px(8.0));
    }
}

#[gpui::test]
fn each_slider_keeps_the_selected_note_and_shows_the_zoom_after_redraw(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    resize(&mut r, WIDE, 380.0);
    r.set(Some(spanning()));
    r.cx.simulate_click(r.at(3 * BAR + 240 * T, 51), NONE);
    assert_eq!(r.selected(), [1]);
    let note = |r: &Rig| r.read(|roll| point(roll.x((roll.offset() + 3 * BAR) as f64), roll.y(51)));
    for (id, from, to) in [(VERTICAL, 0.55, 0.72), (HORIZONTAL, 0.65, 0.80)] {
        let before = r.view();
        let anchor = note(&r);
        let dropped = drag_slider(&mut r, id, from, to);
        assert!((note(&r) - anchor).magnitude() < 0.01);
        assert_eq!(time(r.view()) == time(before), id == VERTICAL);
        assert_eq!(rows(r.view()) == rows(before), id == HORIZONTAL);
        assert!((knob(&mut r, id) - dropped).abs() <= px(0.5));
    }
    let before = knob(&mut r, VERTICAL);
    resize(&mut r, WIDE, 700.0);
    let bar = r.cx.debug_bounds(VERTICAL).unwrap();
    let (height, row_height) = r.read(|roll| (roll.extent().height, roll.viewport.track_height()));
    let min = height / 128.0;
    let level = (row_height / min).ln() / (36.0 / min).ln();
    let wanted = bar.left() + px(7.0) + (bar.size.width - px(14.0)) * level;
    let higher = knob(&mut r, VERTICAL);
    assert!(higher < before - px(0.1));
    assert!((higher - wanted).abs() <= px(0.5));
}

#[gpui::test]
fn a_slider_leads_to_the_same_view_as_its_key(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    resize(&mut r, WIDE, 380.0);
    r.set(Some(spanning()));
    focus(&mut r);
    for has_selection in [false, true] {
        if has_selection {
            r.cx.simulate_click(r.at(3 * BAR + 240 * T, 51), NONE);
        }
        for (key, axis) in [
            ("cmd-right", Axis::Horizontal),
            ("cmd-down", Axis::Vertical),
            ("cmd-left", Axis::Horizontal),
            ("cmd-up", Axis::Vertical),
        ] {
            let before = r.view();
            r.key(key);
            let by_key = r.view();
            assert_ne!(by_key, before);
            r.roll.update(r.cx, |roll, cx| {
                let levels = roll.viewport.zoom_levels(roll.key_heights());
                roll.viewport = before;
                let level = match axis {
                    Axis::Horizontal => levels.horizontal,
                    Axis::Vertical => levels.vertical,
                };
                roll.set_zoom_level(axis, level, cx);
            });
            let by_slider = r.view();
            let middle = (WIDE / 2.0, r.read(|roll| roll.extent().height) / 2.0);
            let tick = by_key.tick_at(middle.0);
            assert!((by_slider.x_of(tick) - middle.0).abs() < 0.1, "{key}");
            assert!(
                (by_slider.y_of_track(127) - by_key.y_of_track(127)).abs() < 0.1,
                "{key}"
            );
            assert!((by_slider.track_height() - by_key.track_height()).abs() < 1e-3);
        }
    }
}

#[gpui::test]
fn the_keys_open_no_field_when_somebody_else_has_locked_the_region(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    resize(&mut r, 760.0, 360.0);
    r.widget("roll-quantize");
    frames(&mut r);
    r.set(Some(RollContent {
        locked_by: Some("Anna".into()),
        ..content()
    }));
    for key in ["up", "up", "enter"] {
        r.key(key);
    }
    assert!(r.read(|roll| roll.q_edit.is_none()));
}

#[gpui::test]
fn a_number_that_is_being_typed_survives_a_narrower_bar(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    resize(&mut r, WIDE, 360.0);
    r.widget("roll-Q-Strength");
    frames(&mut r);
    r.cx.simulate_keystrokes("7->7");
    resize(&mut r, 760.0, 360.0);
    r.cx.simulate_keystrokes("3->3 enter");
    frames(&mut r);
    assert_eq!(r.read(|roll| roll.q.strength), 0.73);
}

#[gpui::test]
fn the_zoom_sliders_leave_a_narrow_bar_first_and_then_the_fields(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    resize(&mut r, WIDE, 320.0);
    let width = r.read(|roll| f32::from(roll.areas.keys.size.width + roll.areas.lanes.size.width));
    let border = WIDE - width;
    let [edge, fields] = [paint::ZOOM_ROOM, paint::FIELDS_ROOM].map(|room| room + border);
    for (width, shown, has_fields) in [
        (WIDE, true, true),
        (edge - 1.0, false, true),
        (fields, false, true),
        (fields - 1.0, false, false),
        (edge, true, true),
    ] {
        resize(&mut r, width, 320.0);
        for field in ["roll-Q-Swing", "roll-Q-Strength", "roll-Q-Range"] {
            let is_there = r.cx.debug_bounds(field).is_some();
            assert_eq!(is_there, has_fields, "{field} at {width}");
        }
        assert_eq!(r.cx.debug_bounds(VERTICAL).is_some(), shown);
        assert_eq!(r.cx.debug_bounds(HORIZONTAL).is_some(), shown);
        let snap = r.cx.debug_bounds("roll-snap").unwrap();
        if shown {
            let vertical = r.cx.debug_bounds(VERTICAL).unwrap();
            let horizontal = r.cx.debug_bounds(HORIZONTAL).unwrap();
            assert!(snap.right() < vertical.left());
            assert!(vertical.right() < horizontal.left());
        } else {
            let before = r.view();
            focus(&mut r);
            r.key("cmd-right");
            assert!(r.view().ticks_per_px() < before.ticks_per_px());
        }
        r.widget("roll-quantize");
        frames(&mut r);
        assert!(r.cx.debug_bounds("roll-q-1/4").is_some());
        for field in [
            "roll-menu-Q-Swing",
            "roll-menu-Q-Strength",
            "roll-menu-Q-Range",
        ] {
            assert_eq!(
                r.cx.debug_bounds(field).is_some(),
                !has_fields,
                "{field} at {width}"
            );
        }
        r.key("escape");
        frames(&mut r);
    }
}

fn edit_strength(r: &mut Rig, by_keys: bool) {
    r.widget("roll-quantize");
    frames(r);
    if by_keys {
        // Q-Strength is the second-to-last line.
        for key in ["up", "up", "enter"] {
            r.key(key);
        }
    } else {
        r.widget("roll-menu-Q-Strength");
    }
    frames(r);
    assert!(r.cx.debug_bounds("text-field").is_some());
    assert!(r.cx.debug_bounds("roll-quantize").is_none());
}

fn quantize_with_strength_from_a_narrow_bar(cx: &mut TestAppContext, by_keys: bool) {
    let mut r = Rig::new(cx);
    // Only then does anything hear that it has lost the keys.
    r.cx.update(|window, _| window.activate_window());
    resize(&mut r, 760.0, 360.0);
    let mut notes = content();
    let note = &mut Arc::make_mut(&mut notes.notes)[1];
    note.start += 60 * T;
    let start = notes.offset + note.start;
    r.set(Some(notes));
    edit_strength(&mut r, by_keys);
    r.cx.simulate_keystrokes("5->5 0->0 enter");
    frames(&mut r);
    assert!(r.cx.debug_bounds("roll-quantize").is_some());
    // A key selects the first note, as a click would give the keys to the roll anyway.
    r.key("right");
    let quantize = |r: &mut Rig| {
        r.key("q");
        let edits = r.edits();
        let [RollEvent::Quantize { ids, grid, options }] = edits.as_slice() else {
            panic!("expected quantization, got {edits:?}");
        };
        assert_eq!(ids, &[1]);
        assert_ne!(start % *grid, 0);
        assert_eq!(options.strength, 0.5);
    };
    quantize(&mut r);

    edit_strength(&mut r, by_keys);
    r.cx.simulate_keystrokes("x->x enter");
    assert!(r.cx.read(|cx| {
        let (_, editor) = r.roll.read(cx).q_edit.as_ref().unwrap();
        editor.field.read(cx).is_wrong
    }));
    r.cx.simulate_keystrokes("backspace 7->7 5->5 escape");
    frames(&mut r);
    assert!(r.cx.debug_bounds("roll-quantize").is_some());
    let before = r.view();
    r.key("cmd-right");
    assert!(r.view().ticks_per_px() < before.ticks_per_px());
    quantize(&mut r);

    edit_strength(&mut r, by_keys);
    r.cx.simulate_keystrokes("2->2 5->5");
    r.widget("roll-pointer");
    frames(&mut r);
    assert!(r.cx.debug_bounds("roll-quantize").is_some());
    quantize(&mut r);
}

#[gpui::test]
fn the_mouse_can_edit_quantize_strength_in_a_narrow_bar(cx: &mut TestAppContext) {
    quantize_with_strength_from_a_narrow_bar(cx, false);
}

#[gpui::test]
fn the_menu_keys_can_edit_quantize_strength_in_a_narrow_bar(cx: &mut TestAppContext) {
    quantize_with_strength_from_a_narrow_bar(cx, true);
}

#[gpui::test]
fn a_partners_notes_only_affect_the_fit_when_the_pane_changes(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut c = spanning();
    r.set(Some(c.clone()));
    focus(&mut r);
    r.key("cmd-right");
    let manual = r.view();
    c.notes = c.notes[1..2].into();
    r.set(Some(c));
    assert_eq!(r.view(), manual);
    resize(&mut r, WIDE, 700.0);
    assert_eq!(time(r.view()), time(manual));
    assert_eq!(r.view().track_height(), 16.0);
}

#[gpui::test]
fn a_region_that_became_shorter_is_still_fitted_to_the_next_size(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    resize(&mut r, WIDE, 420.0);
    let mut c = spanning();
    r.set(Some(c.clone()));
    let before = r.view();
    c.region.1 = c.region.0 + BAR;
    c.notes = c.notes[..1].into();
    r.set(Some(c.clone()));
    assert_ne!(
        time(r.view()),
        time(before),
        "the end of the song came nearer"
    );
    resize(&mut r, WIDE + 140.0, 700.0);
    let resized = r.view();
    c.id += 1;
    r.set(Some(c));
    assert_eq!(resized, r.view());
}

#[gpui::test]
fn a_resize_refits_only_the_direction_that_changed(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    resize(&mut r, WIDE, 420.0);
    let mut c = spanning();
    c.region.1 = c.region.0 + 4 * BAR;
    c.notes = c.notes[..2].into();
    r.set(Some(c.clone()));
    let before = r.view();

    c.region.1 = c.region.0 + 8 * BAR;
    c.notes = spanning().notes;
    r.set(Some(c.clone()));
    r.widget("roll-velocity");
    let taller = r.view();
    assert_eq!(time(taller), time(before));
    assert_ne!(rows(taller), rows(before));

    Arc::make_mut(&mut c.notes)[2].key = 123;
    r.set(Some(c.clone()));
    resize(&mut r, WIDE + 140.0, 420.0);
    let wider = r.view();
    assert_eq!(rows(wider), rows(taller));
    assert_ne!(time(wider), time(taller));

    r.widget("roll-velocity");
    let resized = r.view();
    assert_eq!(time(resized), time(wider));
    assert_ne!(rows(resized), rows(wider));
    c.id += 1;
    r.set(Some(c));
    assert_eq!(resized, r.view());
}

/// Takes the upper edge of the strip and brings it to this height.
fn pull_strip(r: &mut Rig, height: f32) -> Pt {
    let strip = r.read(|roll| roll.areas.strip);
    let edge = point(strip.center().x, strip.top());
    let to = point(edge.x, strip.bottom() - px(height));
    r.cx.simulate_mouse_down(edge, MouseButton::Left, NONE);
    // The first step goes too far.
    for at in [point(to.x, to.y + px(30.0)), to] {
        r.cx.simulate_mouse_move(at, MouseButton::Left, NONE);
        frames(r);
    }
    edge
}

/// A view that somebody has chosen: with low rows, which must grow in higher lanes, or scrolled to
/// the lowest keys, which must move there.
fn choose_rows(r: &mut Rig, height: f32) {
    r.roll.update(r.cx, |roll, cx| {
        let (extent, heights) = (roll.extent(), roll.key_heights());
        let factor = height / roll.viewport.track_height();
        (roll.viewport).zoom_rows_at(0.0, factor, extent, heights);
        roll.viewport.pan(0.0, -1e4, extent);
        cx.notify();
    });
    frames(r);
    assert_eq!(r.view().track_height(), height);
}

#[gpui::test]
fn whatever_ends_a_pull_at_the_strip_gives_back_the_chosen_view(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    // Only then can it hear that another one is in front.
    r.cx.update(|window, _| window.activate_window());
    resize(&mut r, WIDE, 700.0);
    let mut c = spanning();
    let middle = |r: &Rig| r.read(|roll| roll.areas.lanes.center());
    for end in [
        "Escape",
        "the way back",
        "another window",
        "a lock",
        "a recording",
    ] {
        for (rows, is_zoomed) in [(2.0, false), (2.0, true), (9.0, false), (9.0, true)] {
            c.id += 1;
            r.set(Some(c.clone()));
            pull_strip(&mut r, 440.0);
            r.cx.simulate_mouse_up(middle(&r), MouseButton::Left, NONE);
            frames(&mut r);
            choose_rows(&mut r, rows);
            let (chosen, height) = (r.view(), r.read(|roll| roll.strip.height));
            let at = middle(&r);
            if is_zoomed {
                zoom_tool(r.cx, at, at + point(px(250.0), px(40.0)), 0);
                assert_ne!(r.view(), chosen);
            }
            let before = r.view();

            let edge = pull_strip(&mut r, 60.0);
            assert!(r.read(|roll| roll.key_heights().start) > 2.0);
            if !is_zoomed {
                assert_ne!(r.view(), before, "the lanes are higher");
            }
            match end {
                "Escape" => r.key("escape"),
                "the way back" => r.cx.simulate_mouse_move(edge, MouseButton::Left, NONE),
                "another window" => {
                    r.cx.deactivate_window();
                    r.cx.update(|window, _| window.activate_window());
                }
                "a lock" => {
                    r.set(Some(RollContent {
                        locked_by: Some("Anna".into()),
                        ..c.clone()
                    }));
                    r.set(Some(c.clone()));
                }
                "a recording" => r.roll.update(r.cx, |roll, cx| {
                    roll.set_recording_active(true, cx);
                    roll.set_recording_active(false, cx);
                }),
                _ => unreachable!(),
            }
            frames(&mut r);
            r.cx.simulate_mouse_up(edge, MouseButton::Left, NONE);
            frames(&mut r);
            assert_eq!(r.read(|roll| roll.strip.height), height, "{end}");
            assert_eq!(r.view(), before, "{end} with rows of {rows}");
            if is_zoomed {
                zoom_tool(r.cx, at, at, 0);
                assert_eq!(
                    r.view(),
                    chosen,
                    "the way back of the Zoom tool after {end}"
                );
            }
        }
    }
}

#[gpui::test]
fn a_pull_at_the_strip_ends_as_it_looks_also_outside_the_window(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    resize(&mut r, WIDE, 700.0);
    let mut c = spanning();
    for (chosen, is_released) in [(None, true), (Some(2.0), true), (Some(9.0), false)] {
        c.id += 1;
        r.set(Some(c.clone()));
        pull_strip(&mut r, 440.0);
        let inside = r.read(|roll| roll.areas.lanes.center());
        r.cx.simulate_mouse_up(inside, MouseButton::Left, NONE);
        frames(&mut r);
        if let Some(height) = chosen {
            choose_rows(&mut r, height);
        }
        let at = inside;
        zoom_tool(r.cx, at, at + point(px(250.0), px(40.0)), 0);
        pull_strip(&mut r, 60.0);
        let (view, height) = (r.view(), r.read(|roll| roll.strip.height));
        let outside = point(px(-50.0), px(2000.0));
        if is_released {
            r.cx.simulate_mouse_up(outside, MouseButton::Left, NONE);
        } else {
            // Nobody has told the window, which sees it when the pointer comes back.
            r.cx.simulate_mouse_move(inside, None, NONE);
        }
        frames(&mut r);
        assert!(r.read(|roll| roll.gesture.is_none()));
        assert_eq!(r.view(), view);
        assert_eq!(r.read(|roll| roll.strip.height), height);
        zoom_tool(r.cx, at, at, 0);
        let returned = r.view();
        match chosen {
            Some(rows) if rows > 2.5 => assert_eq!(returned.track_height(), rows),
            Some(_) => floor(&r),
            None => {
                c.id += 1;
                r.set(Some(c.clone()));
                assert_eq!(r.view(), returned);
            }
        }
    }
}

#[gpui::test]
fn a_strip_that_has_no_room_is_as_high_as_before_after_escape(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    resize(&mut r, WIDE, 700.0);
    let strip = |r: &Rig| r.read(|roll| f32::from(roll.areas.strip.size.height));
    let edge = pull_strip(&mut r, 300.0);
    r.cx.simulate_mouse_up(edge, MouseButton::Left, NONE);
    frames(&mut r);
    assert_eq!(strip(&r), 300.0);
    resize(&mut r, WIDE, 300.0);
    assert!(strip(&r) < 200.0);
    pull_strip(&mut r, 90.0);
    assert_eq!(strip(&r), 90.0);
    r.key("escape");
    resize(&mut r, WIDE, 700.0);
    assert_eq!(strip(&r), 300.0);
}
