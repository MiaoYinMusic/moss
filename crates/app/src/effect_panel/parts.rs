//! The parts that the windows of Moss's own devices are made of.

use super::{Rect, paint};
use crate::widgets::icons::{Icon, icon};
use crate::widgets::parameters::{Parameters, area, around, centered, name_of, ring};
use crate::widgets::theme;
use gpui::{Div, FontWeight, Stateful, StyleRefinement, Window, div, prelude::*, px, size};
use moss_effects::{Kind, Unit};

pub(super) mod arcs;
pub(super) mod shapes;
// Only the examples use all of these until a device has its window.
#[cfg_attr(not(any(test, feature = "capture")), expect(dead_code))]
pub(super) mod light;
#[cfg_attr(not(any(test, feature = "capture")), expect(dead_code))]
pub(super) mod look;
#[cfg_attr(not(any(test, feature = "capture")), expect(dead_code))]
pub(super) mod notes;
#[cfg_attr(not(any(test, feature = "capture")), expect(dead_code))]
pub(super) mod over;
#[cfg_attr(not(any(test, feature = "capture")), expect(dead_code))]
pub(super) mod pages;
#[cfg_attr(not(any(test, feature = "capture")), expect(dead_code))]
pub(super) mod reduction;
#[cfg_attr(not(any(test, feature = "capture")), expect(dead_code))]
pub(super) mod strikes;
#[cfg_attr(not(any(test, feature = "capture")), expect(dead_code))]
pub(super) mod tags;
#[cfg_attr(not(any(test, feature = "capture")), expect(dead_code))]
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

/// The switch of a part with this name.
pub(super) fn power(params: &Parameters, id: u16, part: &str) -> Stateful<Div> {
    let on = params.value(id) != 0.;
    let (color, behind) = match on {
        true => (theme::accent(), theme::accent_soft()),
        false => (theme::text_dim(), theme::control()),
    };
    let face = centered().relative().flex_none().size(px(22.));
    let face = face.rounded_full().cursor_pointer().bg(behind);
    let name = format!("{part} {}", name_of(params.parameter(id)));
    let switch = params.knob(face.child(icon(Icon::Power, 15., color)), id);
    switch.aria_label(name)
}

/// The first line of a card: its switch, if it has one, and its name.
pub(super) fn first_line(params: &Parameters, switch: u16, part: &'static str) -> Div {
    let line = area(12., 10., 200., 24.).flex().items_center().gap(px(8.));
    (line.child(power(params, switch, part))).child(heading(part))
}

/// A number or a choice in a field of its own, below its name.
pub(super) fn field(params: &Parameters, id: u16) -> Div {
    let name = div().text_size(px(11.)).text_color(theme::text_dim());
    let value = div().w(px(88.)).max_w_full().h(px(26.));
    centered()
        .size_full()
        .flex_col()
        .gap(px(9.))
        .child(name.child(name_of(params.parameter(id))))
        .child(value.child(params.control(id, true)))
}

/// Knobs and fields beside each other.
pub(super) fn row(params: &Parameters, frame: Div, ids: &[u16]) -> Div {
    frame.flex().children(ids.iter().map(|&id| {
        let cell = div().flex_1().min_w_0().h_full();
        cell.child(match params.parameter(id).kind {
            // Few steps, which one reads and not sees.
            Kind::Range {
                unit: Unit::Factor | Unit::Count | Unit::Semitones | Unit::WholeSemitones,
                ..
            }
            | Kind::Choice(_)
            | Kind::List { .. } => field(params, id),
            Kind::Switch => {
                let switch = div().w(px(88.)).h(px(26.)).child(params.control(id, true));
                centered().size_full().child(switch)
            }
            Kind::Range { .. } => params.control(id, false),
        })
    }))
}

/// Shows a part in small, and opens it.
pub(super) fn tile(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .rounded(px(7.))
        .cursor_pointer()
        .child(area(10., 8., 160., 16.).child(heading(text)))
        .child(area(178., 8., 16., 16.).child(icon(Icon::ChevronRight, 16., theme::text_dim())))
}

/// A knob with marks around it.
pub(super) fn large_ring(b: Rect, unit: f32, line: f32, w: &mut Window) {
    const MARKS: usize = 30;
    let inside = Rect::centered_at(b.center(), size(px(76.), px(76.)));
    ring(inside, unit, line, w);
    for n in 0..=MARKS {
        let at = n as f32 / MARKS as f32;
        let (end, color) = match n % 5 {
            0 => (44.5, theme::text_dim()),
            _ => (42.5, theme::text_dim().opacity(0.45)),
        };
        let mark = [around(b, at, 40.5), around(b, at, end)];
        paint::path(w, mark, 1.2, color);
    }
}
