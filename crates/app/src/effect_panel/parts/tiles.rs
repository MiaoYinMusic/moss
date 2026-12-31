//! Four tiles at the foot of a large window, each for a part of the sound whose knobs do not all
//! have room at once, and the row with the knobs of one of them, which takes their place.

use super::look::{self, DIM, INK, Slot, lit};
use super::{Frame, heading, over, placed};
use crate::effect_panel::family::{Layout, Open};
use crate::effect_panel::{Panel, instrument::named};
use crate::widgets::icons::{Icon, icon};
use crate::widgets::parameters::{Parameters, centered, name_of};
use crate::widgets::words::Text;
use crate::widgets::{Opening, glide_if};
use gpui::{App, Context, CursorStyle, Div, Role, Stateful, Window, div, prelude::*, px, rgb};
use gpui::{FontWeight, rgba};
use std::cell::Cell;
use std::rc::Rc;

/// Behind a picture.
const FIELD: u32 = 0x111213;
/// A tile under the pointer.
const HOVER: u32 = 0x393d3e;
/// The name of the part whose row is open.
const LIT: u32 = 0xc3f69c;

/// A part of the sound.
#[derive(Clone, Copy)]
pub(in crate::effect_panel) struct Tile {
    pub name: Text,
    /// Two numbers that it says. A choice stands there without its name.
    pub says: [u16; 2],
    /// How wide its picture is in its row, in a high window and in a low one.
    pub wide: [f32; 2],
}

impl Tile {
    pub const fn new(name: Text, says: [u16; 2]) -> Self {
        Self {
            name,
            says,
            wide: [156., 126.],
        }
    }

    pub const fn wide(mut self, wide: [f32; 2]) -> Self {
        self.wide = wide;
        self
    }
}

/// The row of a part: where its picture is, and what is free beside it, as high as the row.
#[derive(Clone, Copy)]
pub(in crate::effect_panel) struct Row {
    pub part: u8,
    pub picture: Frame,
    pub rest: Frame,
}

fn is_low((_, _, _, height): Frame) -> bool {
    height < 80.
}

impl Row {
    fn new(part: u8, tile: &Tile, layout: Layout) -> Self {
        let (x, y, _, h) = layout.cards();
        let low = is_low(layout.cards());
        let (left, height, gap) = if low {
            (156., 48., 6.)
        } else {
            (172., 68., 9.)
        };
        let wide = tile.wide[usize::from(low)];
        let picture = (x + left, y + (h - height) * 0.5, wide, height);
        let from = picture.0 + wide + gap;
        let rest = (from, y, cross(layout).0 - gap - from, h);
        Self {
            part,
            picture,
            rest,
        }
    }
}

fn places(layout: Layout) -> [Frame; 4] {
    Layout::split(layout.cards(), None)
}

fn picture_of(tile: Frame) -> Frame {
    let (x, y, ..) = tile;
    match is_low(tile) {
        true => (x + 129., y + 8., 76., 44.),
        false => (x + 127., y + 32., 76., 48.),
    }
}

/// The button of a part in the row of another one.
fn tab(layout: Layout, part: u8) -> Frame {
    let (x, y, ..) = layout.cards();
    let (left, top, [first, second], height) = match is_low(layout.cards()) {
        true => (x + 6., y + 1., [62., 82.], 28.),
        false => (x + 7., y + 14., [78., 78.], 30.),
    };
    let top = top + 30. * f32::from(part / 2);
    match part % 2 {
        0 => (left, top, first, height),
        _ => (left + first, top, second, height),
    }
}

fn cross(layout: Layout) -> Frame {
    let (x, y, w, h) = layout.cards();
    let right = if is_low(layout.cards()) { 6. } else { 7. };
    (x + w - right - 24., y + (h - 24.) * 0.5, 24., 24.)
}

/// A tile and the button in the row are one stop for Tab, which keeps the keys while the one takes
/// the place of the other.
pub(in crate::effect_panel) fn key_of(part: u8) -> String {
    format!("part-{part}")
}

/// What is seen of the tiles and of the row. The pictures and the controls are two views and keep
/// the same one.
#[derive(Default)]
pub(in crate::effect_panel) struct Change {
    opening: Opening,
    way: Cell<f32>,
    /// The part that is open, or was open last: its row is still seen while it goes.
    part: Cell<u8>,
}

impl Change {
    /// In each frame, before something of it is drawn.
    pub fn go(&self, open: Option<u8>, w: &mut Window, cx: &App) {
        if let Some(part) = open {
            self.part.set(part);
        }
        self.way.set(self.opening.way(open.is_some(), w, cx));
    }

    /// The part whose row is seen, or nothing for the tiles, and how much of them. The tiles have
    /// gone before the row comes, and the other way round.
    pub fn seen(&self) -> (Option<u8>, f32) {
        let way = self.way.get().clamp(0., 1.);
        match way < 0.5 {
            true => (None, 1. - 2. * way),
            false => (Some(self.part.get()), 2. * way - 1.),
        }
    }
}

fn layer(seen: f32) -> Div {
    div().absolute().inset_0().opacity(seen)
}

/// The controls of the four tiles, or of the row that has taken their place. `beside` draws what
/// stands beside the picture of a row, such as [`knobs`]. A window that uses this names its tiles
/// in `Alive::tiles`.
pub(in crate::effect_panel) fn controls(
    panel: &Panel,
    layout: Layout,
    beside: impl FnOnce(Row) -> Div,
    cx: &Context<Panel>,
) -> Div {
    let (_, live) = panel.family.as_ref().expect("a family window");
    let live = live.read(cx);
    let Some(tiles) = live.tiles() else {
        return div();
    };
    let (part, seen) = live.change.seen();
    let layer = match part {
        None => {
            let tiles = tiles.iter().zip(places(layout)).enumerate();
            layer(seen).children(tiles.map(|(n, (it, at))| tile(panel, n as u8, it, at, cx)))
        }
        Some(part) => {
            let row = Row::new(part, &tiles[usize::from(part)], layout);
            let tabs = tiles.iter().enumerate();
            let tabs = tabs.map(|(n, it)| {
                let n = n as u8;
                placed(tab(layout, n)).child(button(panel, n, it, n == part, cx))
            });
            let close = centered()
                .rounded(px(5.))
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff0a)))
                .child(icon(Icon::Close, 16., rgb(INK).into()));
            let close = named(close, "part-close".into(), t!("Close"));
            let close = panel.pressed(close, "part-close", cx, |p, _, _, cx| {
                p.show(
                    Open {
                        part: None,
                        ..p.open
                    },
                    cx,
                );
            });
            layer(seen).child(
                over::around(&panel.layers.row)
                    .children(tabs)
                    .child(beside(row))
                    .child(placed(cross(layout)).child(close)),
            )
        }
    };
    // What goes away takes no press any more.
    let is_going = part.is_some() != panel.open.part.is_some();
    layer.when(is_going, |d| d.child(placed(layout.cards()).occlude()))
}

fn opens(panel: &Panel, face: Stateful<Div>, part: u8, cx: &Context<Panel>) -> Stateful<Div> {
    panel.pressed(face, &key_of(part), cx, move |p, _, _, cx| {
        p.show(
            Open {
                part: Some(part),
                ..p.open
            },
            cx,
        );
    })
}

/// What a tile says of a number.
fn said(params: &Parameters, id: u16) -> String {
    let p = params.parameter(id);
    match p.items() {
        Some(_) => params.says(id),
        None => format!("{} {}", name_of(p), params.says(id)),
    }
}

fn tile(panel: &Panel, part: u8, tile: &Tile, at: Frame, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let low = is_low(at);
    let says = tile
        .says
        .map(|id| (said(params, id), look::is_quiet(params, id)));
    let value = format!("{}, {}", says[0].0, says[1].0);
    let wide = picture_of(at).0 - at.0 - 16.;
    let (left, top, first, step) = match low {
        true => (8., 6., 22., 16.),
        false => (10., 8., 38., 20.),
    };
    let lines = says.into_iter().enumerate().map(|(n, (text, is_quiet))| {
        let is_long = low || (n == 0 && text.chars().count() > 14);
        placed((left, first + step * n as f32, wide, 16.))
            .truncate()
            .text_size(px(if is_long { 11. } else { 12. }))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(if n == 0 { INK } else { DIM }))
            .when(is_quiet, |line| line.opacity(0.45))
            .child(text)
    });
    let name = tile.name.look_up();
    let arrow = icon(Icon::ChevronRight, 12., rgb(INK).into());
    let face = div()
        .rounded(px(7.))
        .cursor_pointer()
        .child(placed((left, top, wide, 16.)).child(heading(name)))
        .when(!low, |face| {
            face.child(placed((at.2 - 23., 10., 12., 12.)).child(arrow))
        })
        .children(lines);
    let face = named(face, key_of(part), name).aria_value(value);
    placed(at).child(opens(panel, face, part, cx))
}

fn button(
    panel: &Panel,
    part: u8,
    tile: &Tile,
    is_open: bool,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    let name = tile.name.look_up();
    let face = centered()
        .rounded(px(5.))
        .cursor_pointer()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(if is_open { LIT } else { INK }))
        .when(!is_open, |face| face.hover(|s| s.bg(rgba(0xffffff0a))))
        .child(div().max_w_full().px(px(2.)).truncate().child(name));
    let face = named(face, key_of(part), name);
    let face = face.role(Role::Tab).aria_selected(is_open);
    opens(panel, face, part, cx)
}

/// Knobs beside each other in this frame of a row. In a low window the name and the value of each
/// stand at the right of its ring.
pub(in crate::effect_panel) fn knobs(
    params: &Parameters,
    at: Frame,
    on: bool,
    slots: impl IntoIterator<Item: Into<Slot>>,
) -> Div {
    let low = is_low(at);
    placed(at).flex().children(slots.into_iter().map(|slot| {
        let slot = slot.into();
        let cell = div().h_full().min_w_0();
        let cell = match slot.width {
            Some(wide) => cell.w(px(wide)).flex_none(),
            None => cell.flex_1(),
        };
        cell.child(match low {
            true => flat_knob(params, &slot, on),
            false => look::knob(params, &slot, on),
        })
    }))
}

fn flat_knob(params: &Parameters, slot: &Slot, on: bool) -> Div {
    let id = slot.id;
    let root = centered().relative().size_full();
    if let Some(editor) = params.editor(id) {
        return root.px(px(4.)).child(editor);
    }
    let line = || {
        div()
            .h(px(18.))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(11.))
    };
    let ink = match params.holds(id) {
        true => look::signal(on, look::HELD_TEXT),
        false => rgb(DIM).into(),
    };
    let name = div()
        .min_w_0()
        .truncate()
        .child(name_of(params.parameter(id)));
    let name = line()
        .text_color(ink)
        .child(name)
        .children(look::automation(params, id, on))
        .children(look::hand_tag(params, id));
    let text = div()
        .flex_1()
        .min_w_0()
        .child(name)
        .child(line().child(look::value(params, id, on)));
    let face = div()
        .size_full()
        .flex()
        .items_center()
        .gap(px(5.))
        .pl(px(4.))
        .rounded(px(5.))
        .cursor(CursorStyle::ResizeUpDown)
        .child(look::dial(params, slot, on))
        .child(text);
    root.child(params.ring_knob(face, id))
}

/// The faces of the tiles or of the row, below the controls. `picture` draws the one of a part,
/// and is told whether that is the one in the row.
pub(in crate::effect_panel) fn faces(
    tiles: &[Tile; 4],
    layout: Layout,
    change: &Rc<Change>,
    picture: impl Fn(u8, Frame, bool) -> Div,
    w: &mut Window,
    cx: &mut App,
) -> Div {
    let (part, seen) = change.seen();
    let light = light(part, layout, w, cx);
    let shown = |part: u8, at: Frame, is_row: bool| {
        let field = placed(at).rounded(px(5.)).bg(rgb(FIELD));
        [field, picture(part, at, is_row)]
    };
    let layer = layer(seen);
    let Some(part) = part else {
        let tiles = places(layout).into_iter().enumerate();
        return layer.children(tiles.map(|(n, at)| {
            let face = lit(placed(at)).id(("tile", n));
            let face = face.hover(|s| s.bg(rgb(HOVER)));
            let picture = shown(n as u8, picture_of(at), false);
            div().child(face).children(picture)
        }));
    };
    let row = Row::new(part, &tiles[usize::from(part)], layout);
    layer
        .child(lit(placed(layout.cards())))
        .children(light)
        .children(shown(part, row.picture, true))
}

/// Behind the name of the open part. It slides to the next one, and with Reduce Motion it comes
/// and goes where it is.
fn light(part: Option<u8>, layout: Layout, w: &mut Window, cx: &mut App) -> Vec<Div> {
    let parts = [0, 1, 2, 3].map(|n: u8| {
        let is_open = part == Some(n);
        let way = glide_if(part.is_some(), ("part-light", n as usize), is_open, w, cx);
        (tab(layout, n), way)
    });
    let face = |at: Frame| {
        placed(at)
            .rounded(px(5.))
            .bg(look::power(true).1)
            .debug_selector(|| "part-light".into())
    };
    if cx.reduce_motion() {
        return parts.map(|(at, way)| face(at).opacity(way)).into();
    }
    let all: f32 = parts.iter().map(|(_, way)| way).sum();
    if all < 0.01 {
        return Vec::new();
    }
    let mean =
        |of: fn(&Frame) -> f32| parts.iter().map(|(at, way)| of(at) * way).sum::<f32>() / all;
    let at = (
        mean(|at| at.0),
        mean(|at| at.1),
        mean(|at| at.2),
        mean(|at| at.3),
    );
    vec![face(at)]
}
