//! The controls of the Wave Synth: the face of the family at the places that they always had.

use super::*;
use moss_effects::Unit;
use parts::look::Ring;

/// Around a ring, for the arcs of what moves the knob.
const PLACE: f32 = 42.;

/// A ring so wide with its name and its value. The arcs lie around `place`, which is wider than the
/// ring. `has_marks` is for a large one that has no arcs, because both lie at the same place.
pub(super) fn knob(params: &Parameters, id: u16, ring: Ring, place: f32, has_marks: bool) -> Div {
    let root = centered().relative().size_full().flex_col();
    if let Some(editor) = params.editor(id) {
        return root.child(editor);
    }
    let on = !params.is_off();
    let ink = match params.holds(id) {
        true => look::signal(on, look::HELD_TEXT),
        false => gpui::rgb(look::DIM).into(),
    };
    let name = centered()
        .gap(px(4.))
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(ink)
        .child(params.name(id))
        .children(look::automation(params, id, on));
    let ring = centered()
        .relative()
        .size(px(place))
        .child(look::ring(params, &(id, ring).into(), has_marks, on))
        .children(params.place(id));
    let value = div().text_size(px(12.)).line_height(px(17.));
    let face = centered()
        .relative()
        .size_full()
        .flex_col()
        .gap(px(6.))
        .rounded(px(5.))
        .cursor(CursorStyle::ResizeUpDown)
        .child(name)
        .child(ring)
        .child(value.child(look::value(params, id, on)));
    root.child(params.knob(face, id))
}

/// What a field holds without its name. It fills the element around it.
pub(super) fn field(params: &Parameters, id: u16) -> Div {
    match params.parameter(id).kind {
        Kind::Switch => {
            let root = centered().size_full();
            root.child(look::own_switch(params, id).size_full())
        }
        Kind::Range { .. } => look::number(params, id).h_full(),
        Kind::Choice(_) | Kind::List { .. } => look::choice_without_place(params, id).h_full(),
    }
}

/// The same below its name.
pub(super) fn named_field(params: &Parameters, id: u16) -> Div {
    let name = div().text_size(px(11.)).text_color(gpui::rgb(look::DIM));
    let value = div().w(px(88.)).max_w_full().h(px(26.));
    centered()
        .size_full()
        .flex_col()
        .gap(px(9.))
        .child(name.child(params.name(id)))
        .child(value.child(field(params, id)))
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
            | Kind::List { .. } => named_field(params, id),
            Kind::Switch => {
                let switch = div().w(px(88.)).h(px(26.)).child(field(params, id));
                centered().size_full().child(switch)
            }
            Kind::Range { .. } => knob(params, id, Ring::Small, PLACE, false),
        })
    }))
}

/// The switch of a part, which has the name of its group.
pub(super) fn power(params: &Parameters, id: u16) -> Stateful<Div> {
    let (is_lit, on) = (params.value(id) != 0., !params.is_off());
    let (ink, behind) = match is_lit {
        true => (
            look::signal(on, look::LIT),
            gpui::rgb(look::lit_field(on)).into(),
        ),
        false => look::power(false),
    };
    let face = centered().relative().flex_none().size(px(22.));
    let face = face.rounded_full().cursor_pointer().bg(behind);
    let name = format!("{} {}", group_of(id), name_of(parameter(id)));
    let switch = params.knob(face.child(icon(Icon::Power, 15., ink)), id);
    switch.aria_label(name)
}

/// The first line of a card: its switch and its name.
pub(super) fn first_line(params: &Parameters, switch: u16) -> Div {
    let line = area(12., 10., 200., 24.).flex().items_center().gap(px(8.));
    (line.child(power(params, switch))).child(heading(group_of(switch)))
}
