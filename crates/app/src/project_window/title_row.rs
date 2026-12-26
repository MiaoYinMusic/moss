//! The row at the top of the window. On a Mac it is the title bar, the others have one of
//! their own above it.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Context, FontWeight, IntoElement, div, prelude::*, px};

use super::ProjectWindow;
use super::layout::TITLE_ROW_HEIGHT;
use crate::{application, widgets, widgets::theme};

/// macOS has its three buttons at the left end. As much is free at the right, so that the
/// middle of the row is the middle of the window.
const SIDE: f32 = 150.0;

#[derive(Default)]
pub(super) struct TitleRow {
    is_grabbed: Rc<Cell<bool>>,
}

impl ProjectWindow {
    pub(super) fn render_title_row(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let name = application::song_name(self.document.read(cx), cx);
        let name = widgets::text("song-name", name)
            .font_weight(FontWeight::SEMIBOLD)
            .truncate();
        let row = div()
            .id("title-row")
            .debug_selector(|| "title-row".into())
            .flex_none()
            .h(px(TITLE_ROW_HEIGHT))
            .px(px(SIDE))
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::bar())
            .child(name);
        widgets::moves_window(row, &self.title_row.is_grabbed)
    }

    /// The shade of a dialog covers the row. The window can be moved all the same, as with a
    /// title bar of macOS.
    pub(super) fn render_handle(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let handle = div()
            .id("title-row-handle")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(TITLE_ROW_HEIGHT));
        self.has_dialog(cx)
            .then(|| widgets::moves_window(handle, &self.title_row.is_grabbed))
    }
}
