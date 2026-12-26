//! The row at the top of the window: the name of the song.

use super::*;

impl Rig<'_> {
    /// A place in the row where nothing is.
    fn beside_the_name(&mut self) -> Point<Pixels> {
        let row = self.cx.debug_bounds("title-row").unwrap();
        point(row.left() + px(120.0), row.center().y)
    }
}

#[gpui::test]
fn the_name_is_in_the_middle_and_everything_else_below(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let row = r.cx.debug_bounds("title-row").unwrap();
    assert_eq!(row.origin, point(px(0.0), px(0.0)));
    assert_eq!(row.size, size(WINDOW.width, px(TITLE_ROW_HEIGHT)));
    let name = r.cx.debug_bounds("song-name").unwrap();
    assert_eq!(name.center(), row.center());
    assert!(r.cx.debug_bounds("inspector").unwrap().top() > row.bottom());

    r.document.update(r.cx, |w, cx| w.complain("No.", cx));
    r.frames();
    let ruler = r.timeline(|t| t.areas.seek.bottom());
    assert!(r.cx.debug_bounds("notice-text").unwrap().top() >= ruler);
}

/// Before the row was there, the smallest window had 480 points without its title bar.
#[gpui::test]
fn the_row_takes_nothing_away_from_the_smallest_window(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.simulate_resize(MIN_WINDOW);
    r.click_and_draw("mixer-toggle");
    let bar = r.cx.debug_bounds("title-row").unwrap().bottom() + px(56.0);
    let tracks = r.timeline(|t| t.areas.lanes.bottom()) - bar;
    let lower = MIN_WINDOW.height - bar - tracks;
    assert_eq!((tracks + lower, tracks), (px(480.0 - 56.0), px(160.0)));
}

/// GPUI has no windows to move in a test, and says so with a panic.
#[cfg(target_os = "macos")]
#[gpui::test]
#[should_panic(expected = "not implemented")]
fn the_row_moves_the_window(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let from = r.beside_the_name();
    r.drag(from, from + point(px(20.0), px(0.0)));
}

#[cfg(target_os = "macos")]
#[gpui::test]
#[should_panic(expected = "not implemented")]
fn the_row_moves_the_window_behind_a_dialog_as_well(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.dispatch_action(crate::commands::EditAlternatives);
    r.frames();
    assert!(r.is_shown("edit-alternatives"));
    let from = r.beside_the_name();
    r.drag(from, from + point(px(20.0), px(0.0)));
}

#[gpui::test]
fn a_drag_that_ends_in_the_row_does_not_move_the_window(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let to = r.beside_the_name();
    let start = r.clip(DRUMS).1;
    let from = r.at(start + 100 * T, 1);
    r.drag(from, to);
    r.cx.simulate_mouse_move(to, None, Modifiers::default());
}
