//! Four tiles at the foot of a large window, each for a part of the sound whose knobs do not all
//! have room at once, and the row with the knobs of one of them, which takes their place.

use super::look::{self, DIM, INK, Slot, lit};
use super::pages::{OpenLight, name_color};
use super::{Frame, heading, over, placed};
use crate::effect_panel::family::{Layout, Open};
use crate::effect_panel::{Panel, instrument::named};
use crate::widgets::Opening;
use crate::widgets::icons::{Icon, icon};
use crate::widgets::parameters::{Parameters, centered};
use crate::widgets::words::{self, Text};
use gpui::{App, Context, CursorStyle, Div, Role, Stateful, Window, div, prelude::*, px, rgb};
use gpui::{FontWeight, rgba};
use std::cell::Cell;
use std::rc::Rc;

/// Behind a picture.
const FIELD: u32 = 0x111213;
/// A tile under the pointer.
const HOVER: u32 = 0x393d3e;

/// A part of the sound.
#[derive(Clone, Copy)]
pub(in crate::effect_panel) struct Tile {
    pub name: Text,
    /// Two numbers that it says. A choice stands there without its name.
    pub says: [u16; 2],
    /// How wide its picture is in its row, in a high window and in a low one.
    pub wide: [f32; 2],
    /// Whether its name is so short that a narrow button has room for it in any language.
    is_short: bool,
}

impl Tile {
    pub const fn new(name: Text, says: [u16; 2]) -> Self {
        Self {
            name,
            says,
            wide: [156., 126.],
            is_short: false,
        }
    }

    pub const fn wide(mut self, wide: [f32; 2]) -> Self {
        self.wide = wide;
        self
    }

    /// If both tiles of a column are so, the pictures and the knobs of a row get what is left.
    pub const fn short(mut self) -> Self {
        self.is_short = true;
        self
    }

    /// "Play" is a part of the sound here and not a button, so it can have a word of its own.
    fn says_name(&self) -> &'static str {
        words::found("tile", self.name.0).unwrap_or_else(|| self.name.look_up())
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
    fn new(part: u8, tiles: &[Tile; 4], layout: Layout) -> Self {
        let (x, y, _, h) = layout.cards();
        let low = is_low(layout.cards());
        let (height, gap) = if low { (48., 6.) } else { (68., 9.) };
        let left = left_of_tabs(low) + columns(tiles, low).iter().sum::<f32>();
        let left = left + if low { 6. } else { 9. };
        let wide = tiles[usize::from(part)].wide[usize::from(low)];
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

fn left_of_tabs(low: bool) -> f32 {
    if low { 6. } else { 7. }
}

/// How wide the two columns of buttons in a row are.
fn columns(tiles: &[Tile; 4], low: bool) -> [f32; 2] {
    let is_short = |column: usize| tiles[column].is_short && tiles[column + 2].is_short;
    let wide = match low {
        true => [62., 82.],
        false => [78., 78.],
    };
    [0, 1].map(|column| match is_short(column) {
        true => 60.,
        false => wide[column],
    })
}

/// The button of a part in the row of another one.
fn tab(layout: Layout, tiles: &[Tile; 4], part: u8) -> Frame {
    let (x, y, ..) = layout.cards();
    let low = is_low(layout.cards());
    let [first, second] = columns(tiles, low);
    let (top, height) = if low { (y + 1., 28.) } else { (y + 14., 30.) };
    let left = x + left_of_tabs(low);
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
    beside: impl Fn(Row) -> Div,
    cx: &Context<Panel>,
) -> Div {
    let (_, live) = panel.family.as_ref().expect("a family window");
    let live = live.read(cx);
    let Some(tiles) = &live.tiles() else {
        return div();
    };
    let (part, seen) = live.change.seen();
    // Whoever draws a row knows its numbers. Nobody asks as long as the others hold nothing.
    let held = |n: usize| panel.hands_in(|| drop(beside(Row::new(n as u8, tiles, layout))), cx);
    if panel.parameters.read(cx).is_asked() {
        return div().children((0..tiles.len()).map(|n| beside(Row::new(n as u8, tiles, layout))));
    }
    let held = match panel.has_hands() {
        true => [0, 1, 2, 3].map(held),
        false => Default::default(),
    };
    let has_dot = |n: u8| {
        let open = part.map(|part| &held[usize::from(part)]);
        let is_new = |id| open.is_none_or(|open| !open.contains(id));
        held[usize::from(n)].iter().any(is_new)
    };
    let layer = match part {
        None => {
            let tiles = tiles.iter().zip(places(layout)).enumerate();
            layer(seen).children(tiles.map(|(n, (it, at))| {
                let n = n as u8;
                tile(panel, n, it, at, has_dot(n), cx)
            }))
        }
        Some(part) => {
            let row = Row::new(part, tiles, layout);
            let tabs = tiles.iter().enumerate();
            let tabs = tabs.map(|(n, it)| {
                let n = n as u8;
                let at = tab(layout, tiles, n);
                let dot = placed((at.2 - 8., 2., 6., 6.));
                let dot = dot.child(look::hand_dot());
                let button = button(panel, n, it, n == part, cx);
                placed(at)
                    .child(look::say_hand(button, has_dot(n)))
                    .children(has_dot(n).then_some(dot))
            });
            let close = over::cross(panel, "part-close", cx, |p, cx| {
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
        None => format!("{} {}", params.name(id), params.says(id)),
    }
}

fn tile(
    panel: &Panel,
    part: u8,
    tile: &Tile,
    at: Frame,
    has_hand: bool,
    cx: &Context<Panel>,
) -> Div {
    let params = panel.parameters.read(cx);
    let low = is_low(at);
    let says = tile
        .says
        .map(|id| (said(params, id), look::is_quiet(params, id)));
    let value = format!("{}, {}", says[0].0, says[1].0);
    // Up to 3 before the picture: "Room Decay 0.25 s" needs nearly all of it.
    let wide = picture_of(at).0 - at.0 - 13.;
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
    let name = tile.says_name();
    let arrow = icon(Icon::ChevronRight, 12., rgb(INK).into());
    let face = div()
        .rounded(px(7.))
        .cursor_pointer()
        .child(
            placed((left, top, wide, 16.))
                .flex()
                .items_center()
                .gap(px(5.))
                .child(heading(name))
                .children(has_hand.then(look::hand_dot)),
        )
        .when(!low, |face| {
            face.child(placed((at.2 - 23., 10., 12., 12.)).child(arrow))
        })
        .children(lines);
    let face = named(face, key_of(part), name).aria_value(value);
    let face = look::say_hand(face, has_hand);
    placed(at).child(opens(panel, face, part, cx))
}

fn button(
    panel: &Panel,
    part: u8,
    tile: &Tile,
    is_open: bool,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    let name = tile.says_name();
    let face = centered()
        .rounded(px(5.))
        .cursor_pointer()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(name_color(is_open, !panel.data.bypassed))
        .when(!is_open, |face| face.hover(|s| s.bg(rgba(0xffffff0a))))
        .child(div().max_w_full().px(px(2.)).truncate().child(name));
    let face = named(face, key_of(part), name);
    let face = face.role(Role::Tab).aria_selected(is_open);
    opens(panel, face, part, cx)
}

/// Knobs beside each other in this frame of a row, without the lines of `look::knobs`. In a low
/// window the name and the value of each stand at the right of its ring.
pub(in crate::effect_panel) fn knobs(
    params: &Parameters,
    at: Frame,
    on: bool,
    slots: impl IntoIterator<Item: Into<Slot>>,
) -> Div {
    let low = is_low(at);
    placed(at).flex().children(slots.into_iter().map(|slot| {
        let slot = slot.into();
        let dial = match low {
            true => flat_knob(params, &slot, on),
            false => look::knob(params, &slot, on),
        };
        look::cell(slot, dial)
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
    let name = line()
        .text_color(ink)
        .child(look::name_in(params, slot))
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
    on: bool,
) -> Div {
    let (part, seen) = change.seen();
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
    let row = Row::new(part, tiles, layout);
    let light = OpenLight {
        id: "part-light",
        places: [0, 1, 2, 3].map(|n| tab(layout, tiles, n)).into(),
        open: part.into(),
        on,
    };
    layer
        .child(lit(placed(layout.cards())))
        .child(light)
        .children(shown(part, row.picture, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effect_panel::family::stand::open_window;
    use crate::effect_panel::tests::{center, click, name_in_focus, tab_until};
    use crate::effect_panel::{BELOW_TITLE_ROW, Face, Panels};
    use gpui::{Bounds, Entity, Modifiers, Pixels, TestAppContext, VisualTestContext, size};
    use moss_project_session::Instrument;
    use moss_project_session::drums::{Of, knobs_of_pad};
    use std::time::Duration;

    fn open(cx: &mut TestAppContext, layout: Layout) -> (Entity<Panels>, &mut VisualTestContext) {
        let face = Face::Instrument(Instrument::Drums);
        let (panels, cx) = open_window(cx, face, &crate::effect_panel::drums::DRUMS);
        cx.update(|_, cx| cx.set_reduce_motion(false));
        cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + layout.height)));
        paint(cx);
        (panels, cx)
    }

    fn panel(cx: &VisualTestContext, panels: &Entity<Panels>) -> Entity<Panel> {
        cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone())
    }

    fn paint(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
        });
    }

    fn later(cx: &mut VisualTestContext, millis: u64) -> usize {
        cx.executor().advance_clock(Duration::from_millis(millis));
        let asked = cx.update(|w, cx| w.simulate_next_frame(cx));
        cx.run_until_parked();
        asked
    }

    fn settle(cx: &mut VisualTestContext) {
        while later(cx, 16) > 0 {}
        paint(cx);
    }

    fn opened(cx: &VisualTestContext, panels: &Entity<Panels>) -> Open {
        let panel = panel(cx, panels);
        cx.read(|cx| panel.read(cx).open)
    }

    fn drawn(cx: &mut VisualTestContext) -> (usize, bool) {
        let wide = |b: Bounds<Pixels>| b.size.width > px(150.);
        let tiles = ["part-0", "part-1", "part-2", "part-3"];
        let tiles = tiles.map(|it| cx.debug_bounds(it).is_some_and(wide));
        let tiles = tiles.into_iter().filter(|it| *it).count();
        (tiles, cx.debug_bounds("part-close").is_some())
    }

    fn tab(cx: &mut VisualTestContext, panels: &Entity<Panels>, back: bool) {
        let params = panel(cx, panels);
        let params = cx.read(|cx| params.read(cx).parameters.clone());
        cx.update(|w, cx| {
            assert!(crate::widgets::parameters::Parameters::tab(
                &[&params],
                back,
                w,
                cx
            ));
        });
        paint(cx);
    }

    #[gpui::test]
    fn a_tile_opens_its_row_and_escape_brings_the_tiles_back(cx: &mut TestAppContext) {
        for layout in [Layout::LARGE, Layout::LOW] {
            let (panels, cx) = open(cx, layout);
            assert_eq!(drawn(cx), (4, false));
            click(cx, "part-1");
            settle(cx);
            assert_eq!(opened(cx, &panels).part, Some(1));
            assert_eq!(drawn(cx), (0, true));
            let shown = |cx: &mut VisualTestContext, of: Of| {
                let id = knobs_of_pad(0)[of as usize];
                cx.debug_bounds(format!("knob-{id}").leak()).is_some()
            };
            assert!(shown(cx, Of::Hold) && !shown(cx, Of::Body));
            // Another part from the row, without the tiles in between.
            click(cx, "part-0");
            paint(cx);
            assert_eq!(drawn(cx), (0, true));
            assert!(shown(cx, Of::Body) && !shown(cx, Of::Hold));
            panels.update(cx, |panels, cx| assert!(panels.escape(cx)));
            settle(cx);
            assert_eq!(opened(cx, &panels).part, None);
            assert_eq!(drawn(cx), (4, false));
            // The cross does the same.
            click(cx, "part-3");
            settle(cx);
            click(cx, "part-close");
            settle(cx);
            assert_eq!(drawn(cx), (4, false));
        }
    }

    #[gpui::test]
    fn tab_goes_from_tile_to_tile_and_return_opens_one(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, Layout::LARGE);
        tab_until(
            cx,
            |cx| tab(cx, &panels, false),
            |cx| name_in_focus(cx) == "Layers",
        );
        for name in ["Shape", "Response", "Room & Vary"] {
            tab(cx, &panels, false);
            assert_eq!(name_in_focus(cx), name);
        }
        tab(cx, &panels, true);
        cx.simulate_keystrokes("enter");
        settle(cx);
        assert_eq!(opened(cx, &panels).part, Some(2));
        assert_eq!(name_in_focus(cx), "Response", "the keys stay with the part");
        tab(cx, &panels, false);
        assert_eq!(name_in_focus(cx), "Room & Vary");
        cx.simulate_keystrokes("enter");
        settle(cx);
        assert_eq!(opened(cx, &panels).part, Some(3));
        // From a knob of the row, the tile of the part gets the keys.
        for _ in 0..2 {
            tab(cx, &panels, false);
        }
        panels.update(cx, |panels, cx| assert!(panels.escape(cx)));
        settle(cx);
        assert_eq!(name_in_focus(cx), "Room & Vary");
    }

    #[gpui::test]
    fn tiles_and_row_are_never_seen_together(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, Layout::LARGE);
        assert_eq!(later(cx, 16), 0, "at rest it asks for no frame");
        let live = panel(cx, &panels);
        let live = cx.read(|cx| live.read(cx).family.as_ref().unwrap().1.clone());
        for is_open in [true, false] {
            if is_open {
                click(cx, "part-0");
            } else {
                panels.update(cx, |panels, cx| assert!(panels.escape(cx)));
            }
            paint(cx);
            let mut last = None;
            let mut turned = 0;
            for _ in 0..60 {
                let seen = drawn(cx);
                assert!(matches!(seen, (4, false) | (0, true)), "{seen:?}");
                turned += usize::from(last.is_some_and(|last| last != seen));
                if last.is_some_and(|last| last != seen) {
                    let way = cx.read(|cx| live.read(cx).change.seen().1);
                    assert!(way < 0.5, "{way}: it comes in from nothing");
                }
                last = Some(seen);
                later(cx, 10);
                paint(cx);
            }
            assert_eq!(turned, 1);
            assert_eq!(last, Some(if is_open { (0, true) } else { (4, false) }));
            assert_eq!(cx.read(|cx| live.read(cx).change.seen().1), 1.);
            assert_eq!(later(cx, 16), 0, "at rest it asks for no frame");
        }
        // With Reduce Motion the row is there at once.
        cx.update(|_, cx| cx.set_reduce_motion(true));
        click(cx, "part-0");
        paint(cx);
        assert_eq!(drawn(cx), (0, true));
        assert_eq!(cx.read(|cx| live.read(cx).change.seen().1), 1.);
    }

    #[gpui::test]
    fn a_press_during_the_change_goes_to_what_comes(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, Layout::LARGE);
        let [first, second] = ["part-0", "part-1"].map(|it| center(cx, it));
        cx.simulate_click(first, Modifiers::none());
        paint(cx);
        assert_eq!(drawn(cx), (4, false));
        cx.simulate_click(second, Modifiers::none());
        paint(cx);
        assert_eq!(opened(cx, &panels).part, Some(0));
    }
}
