//! The finish of the family frame, cards and controls.

use super::{Frame, card, heading, placed};
use crate::widgets::editor_paint::path;
use crate::widgets::icons::{Icon, icon};
use crate::widgets::parameters::{Parameters, around, centered, circle, name_of, value_of};
use crate::widgets::words::Text;
use gpui::{
    Background, BoxShadow, CursorStyle, Div, FontWeight, Hsla, Stateful, Window, canvas, div, fill,
    linear_color_stop, linear_gradient, point, prelude::*, px, rgb, rgba, size,
};
use moss_effects::Kind;

const FRAME: u32 = 0x242627; // Around the stage and cards.
const EDGE: u32 = 0xffffff1c; // The frame and title seam.
const INK: u32 = 0xe8eaea; // Values and pointers.
const DIM: u32 = 0xb6bcbd; // Secondary labels.
const LEAD: u32 = 0xd4d8d9; // The names of large knobs.
const FIELD: u32 = 0x363a3c; // Stage choices and the off button.
const DATUM: u32 = 0x343839; // Compact fields.
const HOVER: u32 = 0x414548; // A field under the pointer.
const STAGE: [u32; 2] = [0x151918, 0x101213]; // The recessed stage when on.
const STAGE_OFF: [u32; 2] = [0x171819, 0x111213]; // The stage when bypassed.
const CARD: [u32; 2] = [0x303334, 0x2c2f30]; // The raised cards.
const FACE: [u32; 2] = [0x474b4e, 0x303436]; // The center of a knob.
const RIM: [u32; 2] = [0x74797b, 0x2b2e30]; // The bevel around the face.
const GRIP: u32 = 0xeef3ee; // A handle on a picture.
const DISC: u32 = 0x17191a; // The shadow under the knob.
const MARK: u32 = 0x666b6c; // A short tick around a large knob.
const SILVER: u32 = 0x9a9ea0; // The unfilled arc and long ticks.
const GREY: u32 = 0xc2c7c8; // Signals when bypassed.
pub(in crate::effect_panel) const GREEN: u32 = 0x8cc860; // Rings and pictures.
pub(in crate::effect_panel) const GOLD: u32 = 0xe6b840; // Automation dots and preset stars.
const LIT: u32 = 0xa4dc7d; // Text and icons on a lit button.
const LIT_FIELD: u32 = 0x3c5130; // Behind a lit button.
const SEAM: u32 = 0xffffff12; // Dividers and the lip below the stage.
const UPPER_LIGHT: u32 = 0xffffff09; // Light on the top of a card or field.
const FRAME_SHADOW: [u32; 2] = [0x00000055, 0x00000033]; // Near and far frame shadows.
const CARD_SHADOW: u32 = 0x00000022; // Under a card.
const STAGE_SHADOW: u32 = 0x00000077; // Inside the stage.

/// Use for signals, including gold and violet, so bypass has one palette.
pub(in crate::effect_panel) fn signal(on: bool, color: u32) -> Hsla {
    rgb(if on { color } else { GREY }).into()
}

fn gradient([top, bottom]: [u32; 2]) -> Background {
    linear_gradient(
        180.,
        linear_color_stop(rgb(top), 0.),
        linear_color_stop(rgb(bottom), 1.),
    )
}

fn shade(y: f32, blur: f32, color: u32) -> BoxShadow {
    BoxShadow::new(px(0.), px(y), rgba(color).into()).blur_radius(px(blur))
}

pub(in crate::effect_panel) fn frame(frame: Div) -> Div {
    frame.rounded(px(8.)).bg(rgb(FRAME)).shadow(vec![
        shade(10., 30., FRAME_SHADOW[0]),
        shade(2., 6., FRAME_SHADOW[1]),
        shade(0., 0., EDGE).spread_radius(px(1.)).inset(),
    ])
}

pub(in crate::effect_panel) fn title_edge() -> Hsla {
    rgba(EDGE).into()
}

pub(in crate::effect_panel) fn power(on: bool) -> (Hsla, Hsla) {
    let background = if on { LIT_FIELD } else { FIELD };
    (signal(on, LIT), rgb(background).into())
}

pub(in crate::effect_panel) fn stage(frame: Frame, on: bool) -> Div {
    placed(frame)
        .rounded(px(7.))
        .bg(gradient(if on { STAGE } else { STAGE_OFF }))
        .shadow(vec![
            shade(1., 3., STAGE_SHADOW).inset(),
            shade(1., 0., SEAM),
        ])
}

/// Marks a picture drawn before there is any real sound to show.
#[allow(dead_code)] // The example window will show this label.
pub(in crate::effect_panel) fn example(frame: Frame) -> Div {
    placed(frame)
        .text_right()
        .text_size(px(11.))
        .text_color(rgb(DIM))
        .child(t!("Example"))
}

pub(in crate::effect_panel) fn lit_card(frame: Frame, name: Text) -> Stateful<Div> {
    card(frame, name.0)
        .aria_label(name.look_up())
        .rounded(px(7.))
        .bg(gradient(CARD))
        .shadow(vec![
            shade(1., 0., UPPER_LIGHT).inset(),
            shade(1., 1., CARD_SHADOW),
        ])
}

pub(in crate::effect_panel) fn grip() -> Div {
    centered()
        .size_full()
        .cursor(CursorStyle::ResizeLeftRight)
        .child(div().w(px(5.)).h(px(16.)).rounded_full().bg(rgb(GRIP)))
}

pub(in crate::effect_panel) fn divider() -> Div {
    div().w(px(1.)).h_full().bg(rgba(SEAM))
}

#[derive(Clone, Copy)]
pub(in crate::effect_panel) enum Ring {
    Large,
    Middle,
    Small,
}

impl Ring {
    fn diameter(self) -> f32 {
        match self {
            Self::Large => 74.,
            Self::Middle => 50.,
            Self::Small => 40.,
        }
    }

    fn large(self) -> bool {
        matches!(self, Self::Large)
    }

    fn paint(self, b: super::Rect, zero: Option<f32>, unit: f32, on: bool, w: &mut Window) {
        let large = self.large();
        let line = if large { 4. } else { 3. };
        let radius = (self.diameter() - line) * 0.5;
        let face = radius - if large { 6. } else { 3.5 };
        let at = |u, r| around(b, u, r);
        let mark = |w: &mut Window, u, inner, outer, width, color| {
            path(w, [at(u, inner), at(u, outer)], width, color);
        };
        if large {
            for n in 0..=30 {
                let long = n % 5 == 0;
                let (end, width, color) = if long {
                    (9., 1.4, SILVER)
                } else {
                    (7., 1., MARK)
                };
                mark(
                    w,
                    n as f32 / 30.,
                    radius + 5.,
                    radius + end,
                    width,
                    rgb(color).into(),
                );
            }
        }
        circle(
            w,
            b.center() + point(px(0.), px(2.)),
            face + 1.,
            rgb(DISC).into(),
        );
        for (r, colors) in [(face, RIM), (face - 1.2, FACE)] {
            let disc = super::Rect::centered_at(b.center(), size(px(2. * r), px(2. * r)));
            w.paint_quad(fill(disc, gradient(colors)).corner_radii(px(r)));
        }
        for (from, to, color) in [
            (0., 1., Hsla::from(rgb(SILVER)).opacity(0.38)),
            (zero.unwrap_or(0.), unit, signal(on, GREEN)),
        ] {
            if from != to {
                path(
                    w,
                    (0..=48).map(|i| at(from + (to - from) * i as f32 / 48., radius)),
                    line,
                    color,
                );
            }
        }
        if let Some(zero) = zero {
            mark(w, zero, radius + 2.5, radius + 6., 1.5, rgb(DIM).into());
        }
        mark(
            w,
            unit,
            face * 0.4,
            face - 1.,
            if large { 3. } else { 2. },
            rgb(INK).into(),
        );
    }
}

pub(in crate::effect_panel) fn knob(params: &Parameters, id: u16, ring: Ring, on: bool) -> Div {
    let root = centered().relative().size_full();
    if let Some(editor) = params.editor(id) {
        return root.child(editor);
    }
    let p = params.parameter(id);
    let value = params.value(id);
    let unit = p.to_unit(value) as f32;
    let zero = match p.kind {
        Kind::Range { min, max, .. } if min < 0. && max > 0. => Some(p.to_unit(0.) as f32),
        _ => None,
    };
    let large = ring.large();
    let name = centered()
        .h(px(17.))
        .gap(px(4.))
        .text_size(px(if large { 12. } else { 11. }))
        .text_color(rgb(if large { LEAD } else { DIM }))
        .when(large, |d| d.font_weight(FontWeight::SEMIBOLD))
        .child(name_of(p))
        .children(params.dot(id).map(|d| d.bg(signal(on, GOLD))));
    let dial = centered()
        .relative()
        .w_full()
        .flex_1()
        .child(
            canvas(
                |_, _, _| (),
                move |b, (), w, _| ring.paint(b, zero, unit, on, w),
            )
            .size_full(),
        )
        .children(params.place(id));
    let value = centered()
        .h(px(17.))
        .text_size(px(if large { 14. } else { 12. }))
        .font_weight(FontWeight::SEMIBOLD)
        .child(value_of(p, value));
    let face = centered()
        .size_full()
        .flex_col()
        .cursor(CursorStyle::ResizeUpDown)
        .child(name)
        .child(dial)
        .child(value);
    root.child(params.knob(face, id))
}

pub(in crate::effect_panel) fn knob_row(
    frame: Frame,
    name: Text,
    params: &Parameters,
    on: bool,
    dials: &[(u16, Ring)],
) -> Stateful<Div> {
    lit_card(frame, name)
        .flex()
        .items_center()
        .children(dials.iter().enumerate().map(|(i, &(id, ring))| {
            let cell = div().relative().flex_1().min_w_0().h_full();
            cell.when(i != 0, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(gpui::relative(0.22))
                        .h(gpui::relative(0.56))
                        .child(divider()),
                )
            })
            .child(knob(params, id, ring, on))
        }))
}

pub(in crate::effect_panel) fn detail_card(
    frame: Frame,
    name: Text,
    art: gpui::Canvas<()>,
    params: &Parameters,
    ids: &[u16],
) -> Stateful<Div> {
    lit_card(frame, name)
        .p(px(8.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .w(px(116.))
                .flex_none()
                .child(heading(name.look_up()))
                .child(
                    div()
                        .h(px(36.))
                        .rounded(px(5.))
                        .bg(rgb(STAGE_OFF[1]))
                        .child(art.size_full()),
                ),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .gap(px(4.))
                .children(ids.chunks(2).map(|ids| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .children(ids.iter().map(|&id| datum(params, id)))
                })),
        )
}

pub(in crate::effect_panel) fn datum(params: &Parameters, id: u16) -> Div {
    let p = params.parameter(id);
    let face = field(params, id, DATUM, 6.)
        .justify_between()
        .when(matches!(p.kind, Kind::Range { .. }), |d| {
            d.cursor(CursorStyle::ResizeUpDown)
        })
        .child(div().truncate().text_color(rgb(DIM)).child(name_of(p)))
        .child(value(params, id));
    edited(params, id, face)
}

pub(in crate::effect_panel) fn choice(params: &Parameters, id: u16) -> Div {
    let face = field(params, id, FIELD, 10.)
        .shadow(vec![shade(1., 0., UPPER_LIGHT).inset()])
        .child(value(params, id))
        .child(icon(Icon::TriangleDown, 11., rgb(INK).into()));
    edited(params, id, face)
}

fn field(params: &Parameters, id: u16, background: u32, inset: f32) -> Div {
    centered()
        .relative()
        .size_full()
        .rounded(px(5.))
        .bg(rgb(background))
        .gap(px(4.))
        .px(px(inset))
        .text_size(px(11.))
        .cursor_pointer()
        .children(params.place(id))
}

fn value(params: &Parameters, id: u16) -> Div {
    div()
        .flex_none()
        .font_weight(FontWeight::SEMIBOLD)
        .child(value_of(params.parameter(id), params.value(id)))
}

fn edited(params: &Parameters, id: u16, face: Div) -> Div {
    let root = centered().w_full().h(px(24.));
    match params.editor(id) {
        Some(editor) => root.child(editor),
        None => root.child(params.knob(face, id).hover(|s| s.bg(rgb(HOVER)))),
    }
}
