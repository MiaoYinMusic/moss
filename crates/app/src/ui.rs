//! Small widgets shared by the transport bar and the plugin panel.

use gpui::{Div, ElementId, SharedString, Stateful, div, prelude::*, px};

use crate::theme;

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    toggle(id, label, false)
}

/// A button that stays lit while `on`.
pub fn toggle(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    let (color, hover) = if on {
        (theme::accent(), theme::accent())
    } else {
        (theme::control(), theme::control_hover())
    };
    div()
        .id(id)
        .flex_none()
        .h(px(24.0))
        .px_2()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .bg(color)
        .hover(move |style| style.bg(hover))
        .cursor_pointer()
        .child(label.into())
}
