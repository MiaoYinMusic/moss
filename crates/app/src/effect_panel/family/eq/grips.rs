//! The points of the bands on the curve.

use super::plot::{Curves, Node, Plot};
use super::*;
use gpui::{FontWeight, rgb};
use parts::Frame;

/// The dark ground around a point, and the ink of the number on it.
const DARK: u32 = 0x101415;

/// The centres of the points from the corner of the stage, and beside them where the numbers of
/// the bands say. Points that would cover each other have moved.
pub(super) fn centres(set: &Curves, plot: Plot, chosen: usize) -> [[(f64, f64); 8]; 2] {
    let own = std::array::from_fn(|n| plot::place(&set.values, &set.set, n, plot));
    [plot::apart(own, chosen), own]
}

/// `stage` is that of the layout.
pub(super) fn points(panel: &Panel, stage: Frame, cx: &Context<Panel>) -> Div {
    let (_, live) = panel.family.as_ref().expect("a family window");
    let shown = live.read(cx).shown();
    let set = panel.own::<Eq>(cx).set(&shown);
    let open = index(chosen(panel.open));
    let [centres, _] = centres(&set, live::plot(&shown), open);
    // The chosen one lies over the others.
    let order = (0..8).filter(|n| *n != open).chain([open]);
    let points = order.map(|n| {
        let (x, y) = centres[n];
        let node = plot::state(&set.values, &set.set, n);
        let face = face(n, node, n == open, shown.is_on);
        let point = area(x as f32 - 12., y as f32 - 12., 24., 24.)
            .debug_selector(move || format!("point-{}", n + 1))
            .cursor_pointer()
            .child(face);
        controls::chooses(point, n, cx)
    });
    parts::placed(stage).children(points)
}

fn face(band: usize, node: Node, is_chosen: bool, on: bool) -> Div {
    let hue = color(band, on);
    let (size, ground, edge, width, ink) = match node {
        Node::Heard => (20., hue, rgb(DARK).into(), 0., rgb(DARK).into()),
        Node::Idle => (18., rgb(0x16191a).into(), hue, 1.6, hue),
        Node::Off => (
            18.,
            rgb(0x16191a).into(),
            rgb(0x919899).into(),
            1.,
            rgb(0xadb5b5).into(),
        ),
    };
    let ring = is_chosen.then(|| {
        let ring = if node == Node::Off { edge } else { hue };
        round(25., rgb(DARK).into())
            .border(px(1.5))
            .border_color(ring)
    });
    let dark = (!is_chosen).then(|| round(size + 3., rgb(DARK).into()));
    let disc = round(size, ground)
        .border(px(width))
        .border_color(edge)
        .text_size(px(11.))
        .font_weight(FontWeight::BOLD)
        .text_color(ink)
        .child((band + 1).to_string());
    div()
        .relative()
        .size_full()
        .children(ring)
        .children(dark)
        .child(disc)
}

/// A disc around the middle of a point.
fn round(size: f32, ground: Hsla) -> Div {
    let corner = (24. - size) / 2.;
    centered()
        .absolute()
        .top(px(corner))
        .left(px(corner))
        .size(px(size))
        .rounded_full()
        .bg(ground)
}
