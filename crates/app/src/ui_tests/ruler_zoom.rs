//! Zooming by dragging in the ruler with ⌥.

use super::zoom::{NONE, OPTION as ALT, cursor_style, zoom_tool};
use super::*;
use crate::timeline::viewport::TRACK_HEIGHT;

/// How far the pointer is from the place of the press.
fn way(right: f32, down: f32) -> Point<Pixels> {
    point(px(right), px(down))
}

impl Rig<'_> {
    /// In the middle of the song, with room to zoom out and tracks above the view.
    fn in_the_middle(cx: &mut TestAppContext) -> Rig<'_> {
        let mut r = Rig::new(cx);
        r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-down cmd-down"));
        let at = r.at(BAR, 2);
        r.scroll(at, way(-500.0, -60.0), NONE);
        assert!(r.view().x_of(0.0) < 0.0 && r.view().y_of_track(0) < 0.0);
        r
    }

    fn hold(&mut self, at: Point<Pixels>, modifiers: Modifiers) {
        self.cx
            .simulate_mouse_down(at, MouseButton::Left, modifiers);
    }

    fn move_to(&mut self, at: Point<Pixels>, modifiers: Modifiers) {
        self.cx
            .simulate_mouse_move(at, MouseButton::Left, modifiers);
    }

    fn let_go(&mut self, at: Point<Pixels>) {
        self.cx.simulate_mouse_up(at, MouseButton::Left, NONE);
        self.frames();
    }

    /// Plays until the playhead is not in the view any more.
    fn play_out_of_view(&mut self) {
        for _ in 0..100 {
            self.advance(100);
            let playhead = self.playhead();
            if self.timeline(|t| t.viewport.x_of(playhead) > t.areas.lanes.size.width.into()) {
                return self.frames();
            }
        }
        panic!("the playhead is still in the view");
    }

    /// Plays from the start of the song, which is at the left edge.
    fn playing(cx: &mut TestAppContext) -> Rig<'_> {
        let mut r = Rig::new(cx);
        r.press("space", false);
        r.advance(100);
        assert!(r.is_playing());
        r
    }

    /// In the ruler, at this part of its width.
    fn in_ruler(&mut self, part: f32) -> Point<Pixels> {
        self.timeline(|t| {
            let seek = t.areas.seek;
            point(seek.left() + seek.size.width * part, seek.center().y)
        })
    }
}

#[gpui::test]
fn down_zooms_in_and_up_zooms_out_around_the_pressed_time(cx: &mut TestAppContext) {
    let mut r = Rig::in_the_middle(cx);
    let project = r.project(Project::clone);
    let at = r.in_seek_strip(7 * BAR);
    for down in [70.0, -70.0] {
        let before = r.view();
        r.hold(at, ALT);
        r.move_to(at + way(0.0, down), ALT);
        let view = r.view();
        let factor = before.ticks_per_px() / view.ticks_per_px();
        assert!((factor.ln() - f64::from(down) * 0.01).abs() < 1e-3);
        let moved = view.x_of((7 * BAR) as f64) - before.x_of((7 * BAR) as f64);
        assert!(moved.abs() < 0.01);
        assert_eq!(view.track_height(), before.track_height());
        assert_eq!(view.y_of_track(0), before.y_of_track(0));
        assert_eq!(cursor_style(r.cx), "ResizeUpDown");
        r.let_go(at + way(0.0, down));
        r.cx.simulate_mouse_move(at, None, ALT);
        assert_eq!(r.view(), view);
    }
    assert!(r.project(|p| *p == project), "a view is no edit");
}

#[gpui::test]
fn the_pointer_shows_the_zoom_before_the_press(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let at = r.in_seek_strip(BAR);
    r.cx.simulate_mouse_move(at, None, NONE);
    r.frames();
    let before = cursor_style(r.cx);
    for (keys, zooms) in [(ALT, true), (ZOOM, false), (NONE, false)] {
        r.cx.simulate_modifiers_change(keys);
        r.frames();
        let now = cursor_style(r.cx);
        assert_eq!(now == "ResizeUpDown", zooms);
        assert!(zooms || now == before);
    }
}

#[gpui::test]
fn the_way_back_leads_to_the_first_view_also_from_a_limit(cx: &mut TestAppContext) {
    let mut r = Rig::in_the_middle(cx);
    let before = r.view();
    let at = r.in_seek_strip(7 * BAR);
    r.hold(at, ALT);
    for (down, level) in [(5_000.0, 1.0), (-5_000.0, 0.0)] {
        r.move_to(at + way(0.0, down), ALT);
        let levels = r.view().zoom_levels(TRACK_HEIGHT);
        assert!((levels.horizontal - level).abs() < 1e-3);
        r.move_to(at + way(0.0, 2.0), ALT);
        assert_eq!(r.view(), before);
    }
    r.let_go(at);
    assert_eq!(r.view(), before);
}

#[gpui::test]
fn a_press_with_an_unsteady_hand_only_sets_the_playhead(cx: &mut TestAppContext) {
    let mut r = Rig::in_the_middle(cx);
    let before = r.view();
    let at = r.in_seek_strip(7 * BAR) + way(3.0, 0.0);
    r.hold(at, ALT);
    assert_eq!(
        r.playhead(),
        (7 * BAR) as f64,
        "at the grid, before the release"
    );
    r.move_to(at + way(0.0, 2.0), ALT);
    r.let_go(at + way(0.0, 2.0));
    assert_eq!(r.view(), before);
    assert_eq!(r.playhead(), (7 * BAR) as f64);
}

#[gpui::test]
fn moving_sideways_changes_nothing(cx: &mut TestAppContext) {
    let mut r = Rig::in_the_middle(cx);
    let before = r.view();
    let at = r.in_seek_strip(7 * BAR);
    r.hold(at, ALT);
    r.move_to(at + way(0.0, 50.0), ALT);
    let zoomed = r.view();
    assert_ne!(zoomed, before);
    for (to, view) in [
        (way(200.0, 50.0), zoomed),
        (way(-2_000.0, 50.0), zoomed),
        (way(200.0, 2.0), before),
        (way(-200.0, 0.0), before),
    ] {
        r.move_to(at + to, ALT);
        assert_eq!(r.view(), view);
        assert_eq!(r.playhead(), (7 * BAR) as f64);
    }
    r.let_go(at + way(-200.0, 0.0));
    assert_eq!(r.playhead(), (7 * BAR) as f64);
}

#[gpui::test]
fn only_the_keys_at_the_press_decide(cx: &mut TestAppContext) {
    let mut r = Rig::in_the_middle(cx);
    let before = r.view();
    let at = r.in_seek_strip(7 * BAR);
    let to = at + way(-240.0, 50.0);
    for pressed in [
        NONE,
        Modifiers { shift: true, ..ALT },
        Modifiers {
            control: true,
            ..ALT
        },
    ] {
        r.hold(at, pressed);
        r.move_to(to, ALT);
        assert_eq!(r.view(), before);
        assert_eq!(r.playhead(), (5 * BAR) as f64, "it goes along");
        r.let_go(to);
    }
    r.hold(at, ALT);
    r.move_to(to, NONE);
    assert!(r.view().ticks_per_px() < before.ticks_per_px());
    assert_eq!(r.playhead(), (7 * BAR) as f64);
}

#[gpui::test]
fn escape_brings_the_view_back_and_ends_the_drag(cx: &mut TestAppContext) {
    let mut r = Rig::in_the_middle(cx);
    let before = r.view();
    let at = r.in_seek_strip(7 * BAR);
    r.hold(at, ALT);
    r.move_to(at + way(0.0, 50.0), ALT);
    assert_ne!(r.view(), before);
    r.press("escape", false);
    assert_eq!(r.view(), before);
    r.move_to(at + way(200.0, 90.0), ALT);
    r.let_go(at + way(200.0, 90.0));
    assert_eq!(r.view(), before);
    assert_eq!(r.playhead(), (7 * BAR) as f64);
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_alt_shows_the_zoom_pointer_only_in_the_lanes(cx: &mut TestAppContext) {
    use gpui::CursorStyle;

    let mut r = Rig::with_punch((BAR, 2 * BAR), cx);
    let edge = r.in_punch_strip(BAR + T);
    let lane = r.at(BAR, 1);
    r.timeline.update(r.cx, |t, cx| {
        assert_eq!(
            t.cursor_over(edge, NONE, cx),
            Some(CursorStyle::ResizeLeftRight)
        );
        assert_eq!(t.cursor_over(edge, ZOOM, cx), None);
        assert_eq!(t.cursor_over(lane, ZOOM, cx), Some(CursorStyle::Crosshair));
    });
    r.cx.simulate_click(edge, ZOOM);
    assert!(!r.transport().punch_is_on);
}

#[gpui::test]
fn the_strips_above_the_bar_numbers_do_what_they_did(cx: &mut TestAppContext) {
    let mut r = Rig::with_punch((BAR, 2 * BAR), cx);
    let before = r.view();
    let range = (5 * BAR, 7 * BAR);
    let [from, to] = [range.0, range.1].map(|tick| r.in_cycle_strip(tick));
    r.hold(from, ALT);
    r.move_to(to + way(0.0, 50.0), ALT);
    r.let_go(to + way(0.0, 50.0));
    assert_eq!(r.cycle(), (range.0, range.1, true));
    let [from, to] = [range.0, range.1].map(|tick| r.in_punch_strip(tick));
    r.hold(from, ALT);
    r.move_to(to + way(0.0, 50.0), ALT);
    r.let_go(to + way(0.0, 50.0));
    assert_eq!(r.transport().active_punch(), Some(range));

    let at = r.in_seek_strip(4 * BAR);
    let alt_cmd = Modifiers {
        alt: true,
        ..MOUSE_COMMAND
    };
    r.hold(at, alt_cmd);
    r.move_to(at + way(0.0, 50.0), alt_cmd);
    r.let_go(at + way(0.0, 50.0));
    assert!(!r.transport().punch_is_on);

    r.press("g", false);
    r.frames();
    let at = r.in_signature_track(3 * BAR);
    r.hold(at, ALT);
    r.move_to(at + way(0.0, 50.0), ALT);
    r.let_go(at + way(0.0, 50.0));
    assert_eq!(r.view(), before);
    assert_eq!(r.playhead(), 0.0);
}

#[gpui::test]
fn the_zoom_tool_goes_back_past_a_zoom_in_the_ruler(cx: &mut TestAppContext) {
    let mut r = Rig::in_the_middle(cx);
    let before = r.view();
    let (from, to) = (r.at(6 * BAR, 2), r.at(8 * BAR, 3));
    zoom_tool(r.cx, from, to, 0);
    r.frames();
    let at = r.in_seek_strip(7 * BAR);
    r.hold(at, ALT);
    r.move_to(at + way(0.0, 50.0), ALT);
    r.let_go(at + way(0.0, 50.0));
    let at = r.at(7 * BAR, 2);
    zoom_tool(r.cx, at, at, 0);
    assert_eq!(r.view(), before);
}

#[gpui::test]
fn the_ruler_of_the_piano_roll_zooms_only_the_piano_roll(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let body = r.at(BAR / 4, 0);
    r.double_click(body);
    r.tick();
    r.frames();
    let (tracks, roll) = (r.view(), r.shell(|s| s.roll.clone()));
    let source = r.project(|p| p.clip(MIDI).unwrap().source);
    let mut notes = r.project(|p| p.notes(source).to_vec());
    notes.sort_by_key(|n| n.start);
    let ids = [notes[0].id.raw(), notes[notes.len() - 1].id.raw()];
    let places = |r: &mut Rig| {
        r.cx.read(|cx| ids.map(|id| roll.read(cx).middle_of(id).unwrap()))
    };
    let before = places(&mut r);
    // Below the bar with the menus, in the lower half of the ruler.
    let top = r.cx.debug_bounds("region-editor").unwrap().top();
    let at = point((before[0].x + before[1].x) / 2.0, top + px(61.0));
    r.hold(at, ALT);
    r.move_to(at + way(60.0, 70.0), ALT);
    r.let_go(at + way(60.0, 70.0));
    let now = places(&mut r);
    for (was, is) in before.into_iter().zip(now) {
        assert!(((is.x - at.x) / (was.x - at.x) - 0.7_f32.exp()).abs() < 0.01);
        assert_eq!(is.y, was.y);
    }
    assert_eq!(r.view(), tracks);
    assert!(r.playhead() > 0.0);
}

#[gpui::test]
fn playback_does_not_take_the_zoomed_view_away(cx: &mut TestAppContext) {
    let mut r = Rig::playing(cx);
    let at = r.in_seek_strip(4 * BAR);
    r.hold(at, ALT);
    assert!(r.playhead() >= (4 * BAR) as f64, "it goes on from there");
    r.move_to(at + way(0.0, 150.0), ALT);
    let zoomed = r.view();
    r.play_out_of_view();
    r.let_go(at + way(0.0, 150.0));
    r.advance(100);
    r.frames();
    assert_eq!(r.view(), zoomed);

    // As long as one sees the playhead, the view goes on following it.
    r.hold(at, ALT);
    r.move_to(at + way(0.0, 20.0), ALT);
    r.let_go(at + way(0.0, 20.0));
    let zoomed = r.view();
    for _ in 0..100 {
        r.advance(100);
    }
    r.frames();
    assert!(r.view().tick_at(0.0) > zoomed.tick_at(0.0));
}

#[gpui::test]
fn escape_during_playback_brings_the_view_back_for_good(cx: &mut TestAppContext) {
    let mut r = Rig::playing(cx);
    let before = r.view();
    let at = r.in_ruler(0.9);
    r.hold(at, ALT);
    r.move_to(at + way(0.0, -100.0), ALT);
    for _ in 0..40 {
        r.advance(100);
    }
    let (playhead, width) = (r.playhead(), r.timeline(|t| t.areas.lanes.size.width));
    assert!(before.x_of(playhead) > width.into());
    r.press("escape", false);
    r.advance(100);
    r.frames();
    assert_eq!(r.view(), before);
}

#[gpui::test]
fn without_a_zoom_the_page_turns_as_after_any_click(cx: &mut TestAppContext) {
    let mut r = Rig::playing(cx);
    for modifiers in [NONE, ALT] {
        let before = r.view();
        let at = r.in_ruler(0.98);
        r.cx.simulate_click(at, modifiers);
        r.advance(100);
        r.frames();
        assert!(r.view().tick_at(0.0) > before.tick_at(0.0));
    }
}
