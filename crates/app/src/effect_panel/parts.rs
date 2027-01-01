//! The parts that the windows of Moss's own devices are made of.

use super::Rect;
use crate::widgets::icons::{Icon, icon};
use crate::widgets::parameters::{area, around};
use crate::widgets::theme;
use gpui::{Div, FontWeight, Stateful, StyleRefinement, div, prelude::*, px};

pub(super) mod arcs;
pub(super) mod light;
pub(super) mod says;
pub(super) mod shapes;
// Some helpers still belong to the examples.
#[cfg_attr(not(any(test, feature = "capture")), expect(dead_code))]
pub(super) mod look;
pub(super) mod notes;
pub(super) mod over;
pub(super) mod pages;
pub(super) mod reduction;
pub(super) mod strikes;
#[cfg_attr(not(any(test, feature = "capture")), expect(dead_code))]
pub(super) mod tags;
pub(super) mod tiles;

/// Where something is in the window: x, y, width and height.
pub(super) type Frame = (f32, f32, f32, f32);

/// On the way from one to the other.
pub(super) fn between(from: Frame, to: Frame, way: f32) -> Frame {
    let on = |from: f32, to: f32| from + (to - from) * way;
    let (x, y) = (on(from.0, to.0), on(from.1, to.1));
    (x, y, on(from.2, to.2), on(from.3, to.3))
}

pub(super) fn placed((x, y, w, h): Frame) -> Div {
    area(x, y, w, h)
}

/// What is inside of the frame, at the places that it has in the window.
pub(super) fn within(frame: Option<Frame>, content: Div, size: (f32, f32)) -> Div {
    let Some((x, y, w, h)) = frame else {
        return content;
    };
    let whole = area(-x, -y, size.0, size.1).child(content);
    area(x, y, w.max(0.), h.max(0.))
        .overflow_hidden()
        .child(whole)
}

/// Holds controls that belong together. A screen reader says its name.
pub(super) fn card(frame: Frame, name: &'static str) -> Stateful<Div> {
    // A row of knobs and a card can have the same name. A second node with the same id is not said.
    let (x, y, ..) = frame;
    placed(frame)
        .id(gpui::SharedString::from(format!("card-{name}-{x}-{y}")))
        .role(gpui::Role::Group)
        .aria_label(name)
}

pub(super) fn heading(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .flex_none()
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

/// Under the pointer, on a card.
pub(super) fn lit_softly(style: StyleRefinement) -> StyleRefinement {
    style.bg(theme::control_hover().opacity(0.3))
}

/// Shows a part in small, and opens it.
pub(super) fn tile(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .rounded(px(7.))
        .cursor_pointer()
        .child(area(10., 8., 160., 16.).child(heading(text)))
        .child(area(178., 8., 16., 16.).child(icon(Icon::ChevronRight, 16., theme::text_dim())))
}
