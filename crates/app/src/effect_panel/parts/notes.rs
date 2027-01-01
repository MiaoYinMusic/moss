//! What windows that show notes share: keyboards, the card with a range of keys, and times that
//! follow the tempo.

use super::{Frame, heading, look, placed};
use crate::effect_panel::drawing::{Shape, circle_contour, made_for, on_edge, whole};
use crate::effect_panel::family::live::{self, Picture, Shown};
use crate::effect_panel::pull::Pull;
use crate::effect_panel::{Panel, Pos, Rect};
use crate::widgets::{
    self,
    parameters::{Note, Parameters, ms, read_ms},
};
use gpui::{
    App, Context, Div, FontWeight, Hsla, MouseButton, MouseDownEvent, PathBuilder, Pixels,
    Stateful, Window, canvas, div, linear_color_stop, linear_gradient, point, prelude::*, px, rgb,
    size,
};
use std::cell::Cell;
use std::rc::Rc;

const EDGE: u32 = 0xe8eaea;
const OUTLINE: u32 = 0x3a3f41;
/// On a bright key.
const DARK: u32 = 0x101213;
const PALE: u32 = 0xc1f49a;
const STRIP_HEIGHT: f32 = 24.;
/// So much lower lies a key that is pressed.
const TRAVEL: f32 = 3.;

#[derive(Clone, Copy)]
pub(in crate::effect_panel) struct Keys {
    pub from: u8,
    pub count: u8,
}

#[derive(Default)]
pub(in crate::effect_panel) struct Marks {
    /// Keys outside are only outlines, unless they are pressed or sound.
    pub range: Option<(u8, u8)>,
    /// The first look of a key counts.
    pub lit: Vec<(u8, Look)>,
    /// Keys with a thin green line around them.
    pub edges: Vec<u8>,
    pub dots: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::effect_panel) enum Look {
    /// Somebody holds it.
    Pressed,
    Sounds,
    /// It belongs to a chord or a scale that does not sound now.
    Tone,
    /// Nothing comes out if somebody plays it.
    Asleep,
}

impl Look {
    fn colors(self, sharp: bool) -> [u32; 2] {
        match (self, sharp) {
            (Self::Pressed, _) => [0xffffff, 0xc4cbca],
            (Self::Sounds, _) => [PALE, 0x96d269],
            (Self::Tone, false) => [0x3c5c30, 0x304f26],
            (Self::Tone, true) => [0x304f26, 0x203c1c],
            (Self::Asleep, false) => [0x393e40, 0x303436],
            (Self::Asleep, true) => [0x101213, 0x090b0c],
        }
    }
}

fn sharp(key: u8) -> bool {
    matches!(key % 12, 1 | 3 | 6 | 8 | 10)
}

impl Keys {
    fn all(self) -> std::ops::Range<u8> {
        let end = (u16::from(self.from) + u16::from(self.count)).min(128) as u8;
        self.from..end
    }

    fn naturals(self) -> usize {
        self.all().filter(|&key| !sharp(key)).count()
    }

    pub fn natural_width(self, width: f32) -> f32 {
        width * self.naturals() as f32
    }

    /// In note order. Paint the sharps after the naturals so they lie above them.
    pub(in crate::effect_panel) fn places(self, b: Rect) -> impl Iterator<Item = (u8, bool, Rect)> {
        let keys = self.all();
        let naturals = self.naturals().max(1);
        let width = b.size.width / naturals as f32;
        let mut before = 0;
        keys.filter_map(move |key| {
            let sharp = sharp(key);
            let boundary = |n: usize| on_edge(b.left() + width * n as f32);
            let left = boundary(before);
            before += usize::from(!sharp);
            let (x, wide, high) = if sharp {
                let wide = whole(width * 0.6);
                let foot = on_edge(b.top() + b.size.height * 0.58);
                (on_edge(left - wide * 0.5), wide, foot - b.top())
            } else {
                // The gaps between the keys are all of the same width.
                let right = boundary(before) - whole(px(1.));
                (left, right - left, b.size.height)
            };
            let rect = Rect::new(point(x, b.top()), size(wide, high)).intersect(&b);
            (rect.size.width > px(0.) && rect.size.height > px(0.)).then_some((key, sharp, rect))
        })
    }

    pub fn draw(self, b: Rect, marks: &Marks, on: bool) -> Vec<Shape> {
        let mut shapes = Vec::new();
        for (sharps, default) in [(false, [0x5d6365, 0x484d4f]), (true, [0x1b1d1e, 0x101213])] {
            let mut faces = Vec::new();
            let [mut outlines, mut edges, mut dots, mut dark] = [const { None }; 4];
            for (key, _, rect) in self.places(b).filter(|&(_, sharp, _)| sharp == sharps) {
                let look = marks.lit.iter().find(|(lit, _)| *lit == key);
                let look = look.map(|&(_, look)| look);
                let is_inside = (marks.range).is_none_or(|(lo, hi)| (lo..=hi).contains(&key));
                if is_inside || matches!(look, Some(Look::Pressed | Look::Sounds)) {
                    let place = key_face(rect, look);
                    let colors = look.map_or(default, |look| look.colors(sharps));
                    face(&mut faces, place, colors);
                } else {
                    if sharps {
                        // The outlines of the naturals end where a sharp lies on them.
                        face(&mut faces, rect, [0x121514; 2]);
                    }
                    let outlines = outlines.get_or_insert_with(PathBuilder::fill);
                    edge(outlines, rect, whole(px(1.)));
                }
                if marks.edges.contains(&key) {
                    let edges = edges.get_or_insert_with(PathBuilder::fill);
                    self.outline(edges, b, key, px(1.25));
                }
                if marks.dots.contains(&key) {
                    let is_bright = matches!(look, Some(Look::Pressed | Look::Sounds));
                    let dots = if is_bright { &mut dark } else { &mut dots };
                    let dots = dots.get_or_insert_with(PathBuilder::fill);
                    circle_contour(dots, dot_place(key, is_bright, rect), px(2.));
                }
            }
            shapes.extend(fills(faces, on));
            shapes.extend(
                [
                    (outlines, OUTLINE),
                    (edges, PALE),
                    (dots, EDGE),
                    (dark, DARK),
                ]
                .into_iter()
                .filter_map(|(path, color)| filled(path?, [color; 2], on)),
            );
        }
        shapes
    }

    /// Covers just the lit keys, leaving the resting keyboard in the picture below.
    pub fn highlights(self, b: Rect, marks: &Marks, named: &[u8], on: bool) -> Vec<Shape> {
        let mut dots = None;
        let mut shapes = Vec::new();
        for &(key, look) in &marks.lit {
            let Some(rect) = self.place(b, key) else {
                continue;
            };
            let mut path = PathBuilder::fill();
            let face = key_face(rect, Some(look));
            if sharp(key) {
                rectangle(&mut path, face);
            } else {
                path.add_polygon(&self.corners(b, key, face, px(0.)), true);
            }
            shapes.extend(filled(path, look.colors(sharp(key)), on));
            if marks.dots.contains(&key) {
                let at = if named.contains(&key) {
                    point(rect.center().x, rect.bottom() - px(21.))
                } else {
                    dot_place(key, false, rect)
                };
                circle_contour(dots.get_or_insert_with(PathBuilder::fill), at, px(2.));
            }
        }
        shapes.extend(dots.and_then(|dots| filled(dots, [DARK; 2], on)));
        shapes
    }

    /// A line along the edge of what one sees of this key.
    fn outline(self, path: &mut PathBuilder, b: Rect, key: u8, width: Pixels) {
        let Some(rect) = self.place(b, key) else {
            return;
        };
        for inset in [px(0.), whole(width)] {
            path.add_polygon(&self.corners(b, key, rect, inset), true);
        }
    }

    /// The outline of what one sees of a key, `inset` inside of it. The sharps lie on the naturals.
    fn corners(self, b: Rect, key: u8, rect: Rect, inset: Pixels) -> [Pos; 8] {
        let rect = rect.inset(inset);
        let beside = |other: Option<u8>| {
            let other = other.filter(|&other| sharp(other))?;
            self.place(b, other)
        };
        let (before, behind) = (beside(key.checked_sub(1)), beside(Some(key + 1)));
        let left = before.map_or(rect.left(), |sharp| sharp.right() + inset);
        let right = behind.map_or(rect.right(), |sharp| sharp.left() - inset);
        let [below_left, below_right] =
            [before, behind].map(|sharp| sharp.map_or(rect.top(), |sharp| sharp.bottom() + inset));
        [
            point(left, rect.top()),
            point(right, rect.top()),
            point(right, below_right),
            point(rect.right(), below_right),
            rect.bottom_right(),
            rect.bottom_left(),
            point(rect.left(), below_left),
            point(left, below_left),
        ]
    }

    /// The keyboard of a wide field, with light keys as on a piano. [`Self::names`] lies on it.
    /// Those in `lit` have a color of their own.
    pub fn wide(self, b: Rect, lit: &[(u8, u32)], dots: &[u8], on: bool) -> Vec<Shape> {
        const NATURAL: [u32; 2] = [0xb8bfbe, 0xe4e8e6];
        const SHARP: [u32; 2] = [0x16191a; 2];
        let mut shapes = Vec::new();
        for (sharps, default) in [(false, NATURAL), (true, SHARP)] {
            let mut faces = Vec::new();
            let [mut edges, mut middles] = [None, None];
            for (key, _, rect) in self.places(b).filter(|&(_, sharp, _)| sharp == sharps) {
                let color = lit.iter().find(|(lit, _)| *lit == key);
                let colors = color.map_or(default, |&(_, color)| [color; 2]);
                face(&mut faces, rect, colors);
                if dots.contains(&key) {
                    let middle = dot_place(key, false, rect);
                    for (path, radius) in [(&mut edges, 3.75), (&mut middles, 2.25)] {
                        let path = path.get_or_insert_with(PathBuilder::fill);
                        circle_contour(path, middle, px(radius));
                    }
                }
            }
            shapes.extend(fills(faces, on));
            let dot = if sharps { look::HELD } else { 0x60b544 };
            shapes.extend(
                [(edges, 0x101213), (middles, dot)]
                    .into_iter()
                    .filter_map(|(path, color)| filled(path?, [color; 2], on)),
            );
        }
        shapes
    }

    /// The name of each C, at the foot of its key on a wide keyboard at this place.
    pub fn names(self, at: Frame) -> Vec<(Frame, Div)> {
        let all = self.places(live::bounds(at));
        let all = all.filter(|(key, ..)| key % 12 == 0);
        all.map(|(key, _, rect)| name_on(key, key_name(key), rect, 0., 0x29302e))
            .collect()
    }

    /// The same on a dark keyboard, where those that are `bright` have a name as well.
    pub fn names_on_dark(self, at: Frame, bright: &[u8]) -> Vec<(Frame, Div)> {
        self.dark_names(at, bright, |key, is_bright| {
            is_named(key, is_bright).then(|| key_name(key))
        })
    }

    /// The names of a window with keys wide enough to name the accidentals when lit.
    pub fn names_on_dark_with(
        self,
        at: Frame,
        bright: &[u8],
        name: impl Fn(u8) -> Option<String>,
    ) -> Vec<(Frame, Div)> {
        self.dark_names(at, bright, |key, is_bright| {
            (key.is_multiple_of(12) || is_bright)
                .then(|| name(key))
                .flatten()
        })
    }

    fn dark_names(
        self,
        at: Frame,
        bright: &[u8],
        name: impl Fn(u8, bool) -> Option<String>,
    ) -> Vec<(Frame, Div)> {
        self.places(live::bounds(at))
            .filter_map(|(key, _, rect)| {
                let is_bright = bright.contains(&key);
                let ink = if is_bright { DARK } else { look::INK };
                Some(name_on(key, name(key, is_bright)?, rect, 4., ink))
            })
            .collect()
    }

    /// A violet contour follows the part of the key above its neighbors.
    pub fn hand_edge(self, b: Rect, key: u8, color: Hsla) -> Option<Shape> {
        let mut edge = PathBuilder::fill();
        self.outline(&mut edge, b, key, px(1.5));
        Some((edge.build().ok()?, color.into()))
    }

    pub fn at(self, b: Rect, at: Pos) -> Option<(u8, f32)> {
        let (key, _, rect) = self
            .places(b)
            .filter(|&(_, _, rect)| rect.contains(&at))
            .max_by_key(|&(_, sharp, _)| sharp)?;
        Some((key, (at.y - rect.top()) / rect.size.height))
    }

    pub fn place(self, b: Rect, key: u8) -> Option<Rect> {
        self.places(b)
            .find_map(|(note, _, rect)| (note == key).then_some(rect))
    }

    pub fn dot(self, b: Rect, key: u8) -> Option<Pos> {
        Some(dot_place(key, false, self.place(b, key)?))
    }

    pub fn strip(self, b: Rect, (lo, hi): (u8, u8), lit: &[u8], on: bool) -> Vec<Shape> {
        let b = Rect::new(
            b.origin,
            size(b.size.width, b.size.height.min(px(STRIP_HEIGHT))),
        );
        let mut shapes = Vec::new();
        for (sharps, outside, inside) in [
            (false, [0x242627, 0x17191a], [0x4f7a3a, 0x3c5c30]),
            (true, [0x101213; 2], [0x28441f, 0x192f16]),
        ] {
            let mut faces = Vec::new();
            for (key, _, rect) in self.places(b).filter(|&(_, sharp, _)| sharp == sharps) {
                let colors = if lit.contains(&key) {
                    [PALE, look::GREEN]
                } else if (lo..=hi).contains(&key) {
                    inside
                } else {
                    outside
                };
                face(&mut faces, rect, colors);
            }
            shapes.extend(fills(faces, on));
        }
        shapes
    }
}

/// Lies on a keyboard that `Keys::draw` painted below: a light edge on the key under the pointer
/// and a stronger one on the key that the arrows have reached.
#[derive(IntoElement)]
pub(in crate::effect_panel) struct Touch {
    pub id: &'static str,
    pub keys: Keys,
    pub cursor: Option<u8>,
    /// Gets the key that is pressed and its velocity, which is higher near the foot of the key.
    /// Gets it again with `None` when the hand lets go, wherever that is.
    pub play: Rc<Play>,
    pub menu: Option<Rc<KeyMenu>>,
}

pub(in crate::effect_panel) type Play = dyn Fn(u8, Option<u8>, &mut App);
pub(in crate::effect_panel) type KeyMenu = dyn Fn(u8, Pos, &mut App);

/// The device of this window plays what is touched.
pub(in crate::effect_panel) fn sounding(cx: &Context<Panel>) -> Rc<Play> {
    let view = cx.weak_entity();
    Rc::new(move |key, velocity, cx| {
        let play = |p: &mut Panel, cx: &mut Context<Panel>| match velocity {
            Some(_) => p.strike(key, velocity, cx),
            None => p.release(key, cx),
        };
        view.update(cx, play).ok();
    })
}

/// Plays this key as loud as the place where the pad is struck, 127 at its top and 1 at its foot,
/// until the hand lets go. `struck` is what else a press does, such as choosing the pad. With
/// Option, and while the device is off, a press does only that.
pub(in crate::effect_panel) fn pad(
    face: Stateful<Div>,
    key: u8,
    struck: impl Fn(&mut Panel, &MouseDownEvent, &mut Context<Panel>) + 'static,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    let place = Rc::new(Cell::new(Rect::default()));
    let at = place.clone();
    let mark = canvas(|_, _, _| (), move |b, (), _, _| at.set(b));
    let press =
        move |p: &mut Panel, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Panel>| {
            if widgets::wants_menu(e) {
                return;
            }
            struck(p, e, cx);
            if !e.modifiers.alt && !p.data.bypassed {
                p.strike(key, Some(pad_velocity(place.get(), e.position)), cx);
            }
        };
    face.on_mouse_down(MouseButton::Left, cx.listener(press))
        .child(mark.absolute().inset_0())
}

fn pad_velocity(pad: Rect, at: Pos) -> u8 {
    velocity((pad.bottom() - at.y) / pad.size.height)
}

fn velocity(strength: f32) -> u8 {
    (strength * 127.).round().clamp(1., 127.) as u8
}

#[derive(Default)]
struct Finger {
    over: Option<u8>,
    down: Option<u8>,
}

#[derive(IntoElement)]
struct Sliding(Touch, f32, gpui::WeakEntity<Panel>);

impl RenderOnce for Sliding {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        self.0.element(Some((self.1, self.2)), w, cx)
    }
}

impl RenderOnce for Touch {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        self.element(None, w, cx)
    }
}

impl Touch {
    /// A piano that can be played by moving a finger from one key to the next.
    pub fn sliding(self, wide: f32, cx: &Context<Panel>) -> impl IntoElement + use<> {
        Sliding(self, wide, cx.weak_entity())
    }

    fn element(
        self,
        sliding: Option<(f32, gpui::WeakEntity<Panel>)>,
        w: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let Self {
            id,
            keys,
            play,
            menu,
            ..
        } = self;
        let last = play.clone();
        let finger = w.use_keyed_state(id, cx, move |_, cx| {
            // The picture has gone from under the hand, and nobody else would end the key.
            let end = move |finger: &mut Finger, cx: &mut App| {
                if let Some(key) = finger.down.take() {
                    last(key, None, cx);
                }
            };
            cx.on_release(end).detach();
            Finger::default()
        });
        let edges = [(finger.read(cx).over, 1.), (self.cursor, 2.)];
        let place = Rc::new(Cell::new(Rect::default()));
        let seen = place.clone();
        let wide = sliding.as_ref().map(|(wide, _)| *wide);
        // As the keyboard below is drawn for this display.
        let key_at = move |at: Pos, w: &Window| {
            let b = seen.get();
            if wide.is_some_and(|wide| at.x >= b.left() + px(wide)) {
                return None;
            }
            made_for(w.scale_factor(), || keys.at(b, at))
        };
        let struck_at = key_at.clone();
        let lit = finger.clone();
        let light = move |to: Option<u8>, cx: &mut App| {
            lit.update(cx, |finger, cx| {
                if finger.over != to {
                    finger.over = to;
                    cx.notify();
                }
            });
        };
        // It always listens, because a tap can end before the next picture.
        let (hand, ended) = (finger.clone(), play.clone());
        let next_at = key_at.clone();
        let stop = widgets::pointer_tracker(move |at, w, cx| {
            let Some(down) = hand.read(cx).down else {
                return;
            };
            if let Some((_, owner)) = &sliding
                && owner.upgrade().and_then(|panel| panel.read(cx).sounding) != Some(down)
            {
                hand.update(cx, |finger, _| finger.down = None);
                return;
            }
            if let Some(at) = at {
                if sliding.is_some()
                    && let Some((key, depth)) = next_at(at, w)
                    && key != down
                {
                    hand.update(cx, |finger, _| finger.down = Some(key));
                    ended(key, Some(velocity(depth)), cx);
                }
            } else {
                hand.update(cx, |finger, _| finger.down = None);
                ended(down, None, cx);
            }
        });
        let left = light.clone();
        let paint = move |b, (), w: &mut Window, _: &mut App| {
            place.set(b);
            let mut path = PathBuilder::fill();
            for (key, width) in edges {
                if let Some(key) = key {
                    let outline = || keys.outline(&mut path, b, key, px(width));
                    made_for(w.scale_factor(), outline);
                }
            }
            if let Some((path, color)) = filled(path, [EDGE; 2], true) {
                w.paint_path(path, color);
            }
        };
        div()
            .id(id)
            .debug_selector(|| id.into())
            .size_full()
            .cursor_pointer()
            .on_mouse_move(move |e, w, cx| light(key_at(e.position, w).map(|(key, _)| key), cx))
            .on_hover(move |is_over, _, cx| {
                if !is_over {
                    left(None, cx);
                }
            })
            .on_any_mouse_down(move |e, w, cx| {
                if widgets::wants_menu(e)
                    && let Some(menu) = &menu
                {
                    if let Some((key, _)) = struck_at(e.position, w) {
                        cx.stop_propagation();
                        menu(key, e.position, cx);
                    }
                } else if e.button == MouseButton::Left
                    && let Some((key, depth)) = struck_at(e.position, w)
                {
                    cx.stop_propagation();
                    finger.update(cx, |finger, _| finger.down = Some(key));
                    play(key, Some(velocity(depth)), cx);
                }
            })
            .child(canvas(|_, _, _| (), paint).size_full())
            .child(stop)
    }
}

fn rectangle(path: &mut PathBuilder, b: Rect) {
    path.move_to(b.origin);
    path.line_to(b.top_right());
    path.line_to(b.bottom_right());
    path.line_to(b.bottom_left());
    path.close();
}

fn edge(path: &mut PathBuilder, b: Rect, width: Pixels) {
    // The inner contour cuts a hole in the fill and keeps the edge inside the key.
    rectangle(path, b);
    if b.size.width > width * 2. && b.size.height > width * 2. {
        rectangle(path, b.inset(width));
    }
}

/// How a window of one of our own devices writes it, with the minus of its numbers.
pub(in crate::effect_panel) fn key_name(key: u8) -> String {
    crate::piano_roll::key_name(key).replace('-', "−")
}

/// Whether a dark keyboard says what it is. Below C0 a name is wider than its key, and there is
/// none beside another.
fn is_named(key: u8, is_bright: bool) -> bool {
    !sharp(key) && (key.is_multiple_of(12) || is_bright && key >= 24)
}

/// The middle of the dot on a key, above its name.
fn dot_place(key: u8, is_bright: bool, b: Rect) -> Pos {
    let up = match is_named(key, is_bright) {
        true => 21.,
        false if sharp(key) => 8.,
        false => 10.,
    };
    point(b.center().x, b.bottom() - px(up))
}

/// The name of a key at its foot, in this color. It can be so much wider on each side.
fn name_on(key: u8, name: String, rect: Rect, beside: f32, ink: u32) -> (Frame, Div) {
    let [x, foot, wide] = [rect.left(), rect.bottom(), rect.size.width].map(f32::from);
    let text = div()
        .size_full()
        .flex()
        .justify_center()
        .whitespace_nowrap()
        .text_size(px(11.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(ink))
        .debug_selector(move || format!("key-name-{key}"))
        .child(name);
    ((x - beside, foot - 17., wide + 2. * beside, 16.), text)
}

fn key_face(mut rect: Rect, look: Option<Look>) -> Rect {
    if look == Some(Look::Pressed) {
        rect.origin.y += px(TRAVEL);
        rect.size.height -= px(TRAVEL);
    }
    rect
}

fn face(faces: &mut Vec<([u32; 2], PathBuilder)>, rect: Rect, colors: [u32; 2]) {
    if let Some((_, path)) = faces.iter_mut().find(|(existing, _)| *existing == colors) {
        rectangle(path, rect);
    } else {
        let mut path = PathBuilder::fill();
        rectangle(&mut path, rect);
        faces.push((colors, path));
    }
}

fn fills(faces: Vec<([u32; 2], PathBuilder)>, on: bool) -> impl Iterator<Item = Shape> {
    faces
        .into_iter()
        .filter_map(move |(colors, path)| filled(path, colors, on))
}

fn filled(path: PathBuilder, colors: [u32; 2], on: bool) -> Option<Shape> {
    let path = path.build().ok()?;
    let [top, bottom] = colors.map(|rgb_color| {
        let mut color = look::signal(on, rgb_color);
        if !on {
            // Keep the light and dark keys visible with the shared bypass tint.
            color.l = Hsla::from(rgb(rgb_color)).l;
        }
        color
    });
    let fill = if top == bottom {
        top.into()
    } else {
        linear_gradient(
            180.,
            linear_color_stop(top, 0.),
            linear_color_stop(bottom, 1.),
        )
    };
    Some((path, fill))
}

/// The two ends of a range on a keyboard at this place. `key` names them in the window.
pub(in crate::effect_panel) fn range_grips(
    params: &Parameters,
    key: &'static str,
    at: Frame,
    keys: Keys,
    ids: [u16; 2],
) -> Div {
    let height = at.3.min(STRIP_HEIGHT);
    let b = Rect::new(Pos::default(), size(px(at.2), px(height)));
    let places = ids.map(|id| keys.place(b, params.value(id).round() as u8));
    let close = match places {
        [Some(lo), Some(hi)] => (lo.center().x - hi.center().x).abs() < px(24.),
        _ => false,
    };
    let grips = ids.into_iter().zip(places).zip([-8., 8.]);
    placed(at).children(grips.filter_map(|((id, rect), offset)| {
        let x = rect?.center().x;
        // The two pictures meet at the middle, with room to press the center of each.
        let at = point(x, px(height * 0.5 + if close { offset } else { 0. }));
        let grip = Pull::to(format!("{key}-{id}"), vec![id], at, move |at| {
            keys.places(b)
                .min_by_key(|&(_, _, rect)| (rect.center().x - at.x).abs())
                .map(|(key, _, _)| (id, f64::from(key)))
                .into_iter()
                .collect()
        });
        Some(look::grip_at(params, at, look::Way::Across, grip))
    }))
}

/// All keys, for the strip in a [`range_card`].
pub(in crate::effect_panel) const ALL: Keys = Keys {
    from: 0,
    count: 128,
};

fn strip_in((x, y, w, _): Frame) -> Frame {
    (x + 44., y + 8., w - 52., STRIP_HEIGHT)
}

/// The controls of the card Keys: its name, the grips on the strip of keys, and fields for Low
/// Key, High Key and whatever is `beside` them. It is 72 high. The strip itself is a
/// [`range_picture`]. The card has no face, so name its frame in `Alive::grounds` unless it lies
/// on another card.
pub(in crate::effect_panel) fn range_card(
    params: &Parameters,
    frame: Frame,
    ids: [u16; 2],
    beside: &[u16],
) -> Div {
    let name = placed((8., 8., 36., STRIP_HEIGHT)).flex().items_center();
    // "Key Track" and "−127" need the room beside the two keys.
    let datum = if beside.is_empty() {
        look::datum
    } else {
        look::narrow_datum
    };
    let fields = ids.iter().chain(beside);
    let fields = fields.map(|&id| div().flex_1().min_w_0().child(datum(params, id)));
    let fields = placed((8., 38., frame.2 - 16., 24.))
        .flex()
        .gap(px(4.))
        .children(fields);
    let strip = strip_in(frame);
    let [low, high] = ids.map(|id| params.value(id).round() as u8);
    let has_none = low > high;
    let title = t!("Keys" as range);
    let card = look::open_card(frame, n!("Keys"))
        .aria_label(title)
        .when(has_none, |card| card.aria_description(t!("Pass Through")))
        .child(name.child(heading(title)))
        .child(fields);
    div()
        .child(card)
        .children(has_none.then(|| pass_through(strip, low, high)))
        .child(range_grips(params, "range-grip", strip, ALL, ids))
}

/// No key is inside, so the device does nothing. It stands where the two grips leave most room.
fn pass_through(strip: Frame, low: u8, high: u8) -> Div {
    let b = Rect::new(Pos::default(), size(px(strip.2), px(strip.3)));
    let middle = |key| ALL.place(b, key).map_or(0., |rect| rect.center().x.into());
    let (left, right) = (middle(high), middle(low));
    let rooms = [(0., left), (left, right), (right, strip.2)];
    let (from, to) = rooms.into_iter().fold((0., 0.), |widest, room| {
        if room.1 - room.0 > widest.1 - widest.0 {
            room
        } else {
            widest
        }
    });
    let word = div()
        .debug_selector(|| "pass-through".into())
        .text_size(px(11.))
        .text_color(rgb(EDGE))
        .child(t!("Pass Through"));
    placed((strip.0 + from, strip.1, to - from, strip.3))
        .flex()
        .items_center()
        .justify_center()
        .child(word)
}

/// The strip of keys in a [`range_card`] with this frame. The keys in `lit` sound.
pub(in crate::effect_panel) fn range_picture(
    shown: &Shown,
    frame: Frame,
    ids: [u16; 2],
    lit: Vec<u8>,
) -> Picture {
    let [low, high] = ids.map(|id| shown.heard[&id].round().clamp(0., 127.) as u8);
    let on = shown.is_on;
    let of = [&low, &high].into_iter().chain(&lit);
    Picture {
        at: strip_in(frame),
        of: of.map(|&key| f64::from(key)).collect(),
        draw: Box::new(move |b| ALL.strip(b, (low, high), &lit, on)),
    }
}

/// The key that a window shows before somebody plays: C3, or the C in the range that is nearest to
/// it, or else its lowest key.
pub(in crate::effect_panel) fn example_key(low: u8, high: u8) -> u8 {
    const MIDDLE: u8 = 60;
    if low > high || (low..=high).contains(&MIDDLE) {
        return MIDDLE;
    }
    let near = if low > MIDDLE {
        low.next_multiple_of(12)
    } else {
        high / 12 * 12
    };
    if (low..=high).contains(&near) {
        near
    } else {
        low
    }
}

/// What the control of a length in ticks says: how long that is at this tempo. One types it as a
/// time too, or as "480 ticks".
pub(in crate::effect_panel) fn ticks_note(ticks: f64, bpm: f64) -> Note {
    let per_tick = 60_000. / (bpm * 960.);
    let count = ticks.round();
    Note {
        says: Some(ms(count * per_tick)),
        tip: Some(t!("{count} ticks, follows the tempo", count)),
        typed: Some(Rc::new(move |text| {
            let ticks = if let Some(count) = text.trim().strip_suffix(t!("ticks")) {
                count.trim().parse().ok()
            } else {
                read_ms(text).map(|time| (time / per_tick).round())
            };
            ticks.filter(|count| count.is_finite())
        })),
        ..Note::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effect_panel::drawing;

    fn bounds(width: f32) -> Rect {
        Rect::new(point(px(13.), px(9.)), size(px(width), px(24.)))
    }

    #[gpui::test]
    fn the_key_under_the_pointer_is_the_key_that_plays(cx: &mut gpui::TestAppContext) {
        use crate::effect_panel::tests::tap;

        const KEYS: Keys = Keys {
            from: 36,
            count: 61,
        };
        const SCALE: f32 = 1.25;
        struct Board(Rc<Cell<Option<u8>>>);

        impl gpui::Render for Board {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let struck = self.0.clone();
                let play = move |key, velocity: Option<u8>, _: &mut App| {
                    if velocity.is_some() {
                        struck.set(Some(key));
                    }
                };
                div().w(px(400.)).h(px(60.)).child(Touch {
                    id: "keys",
                    keys: KEYS,
                    cursor: None,
                    menu: None,
                    play: Rc::new(play),
                })
            }
        }

        let struck = Rc::new(Cell::new(None));
        let (_, cx) = cx.add_window_view(|_, _| Board(struck.clone()));
        cx.simulate_resize(size(px(480.), px(120.)));
        cx.simulate_window_scale_factor_change(cx.window_handle(), SCALE);
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
        });
        let b = cx.debug_bounds("keys").unwrap();
        let mut sample = PathBuilder::fill();
        rectangle(&mut sample, b);
        let (_, sound) = filled(sample, Look::Sounds.colors(false), true).unwrap();
        let lit = |key| {
            let marks = Marks {
                lit: vec![(key, Look::Sounds)],
                ..Marks::default()
            };
            let shapes = made_for(SCALE, || KEYS.draw(b, &marks, true));
            let shape = shapes.iter().find(|shape| shape.1 == sound).unwrap();
            let corners = drawing::places(shape);
            let span = |axis: fn(&Pos) -> Pixels| {
                let ends = corners.iter().map(axis);
                (ends.clone().min().unwrap(), ends.max().unwrap())
            };
            let (left, right) = span(|at| at.x);
            let (top, bottom) = span(|at| at.y);
            Rect::from_corners(point(left, top), point(right, bottom))
        };
        let painted: Vec<_> = (KEYS.from..KEYS.from + KEYS.count)
            .map(|key| (key, lit(key)))
            .collect();
        let middle = |pixel: i32| px((pixel as f32 + 0.5) / SCALE);
        let pixel = |at: Pixels| (f32::from(at) * SCALE).round() as i32;
        for row in [pixel(b.top()) + 10, pixel(b.bottom()) - 2] {
            for column in pixel(b.left())..pixel(b.right()) {
                let at = point(middle(column), middle(row));
                let seen = painted.iter().filter(|(_, bounds)| bounds.contains(&at));
                let seen = seen.max_by_key(|(key, _)| sharp(*key)).map(|&(key, _)| key);
                tap(cx, at);
                assert_eq!(struck.take(), seen, "pixel {column}, {row}");
            }
        }
    }

    #[test]
    fn hit_testing_prefers_sharps_and_measures_height_in_the_key() {
        let keys = Keys { from: 60, count: 3 };
        let b = bounds(40.);
        let sharp = keys.place(b, 61).unwrap();
        let x = sharp.left() + px(1.);
        let at = point(x, sharp.top() + sharp.size.height * 0.25);
        assert_eq!(keys.at(b, at).map(|(key, _)| key), Some(61));
        assert!((keys.at(b, at).unwrap().1 - 0.25).abs() < 1e-6);
        let at = point(x, b.top() + b.size.height * 0.75);
        assert_eq!(keys.at(b, at), Some((60, 0.75)));
    }

    #[test]
    fn every_key_center_hits_its_key_inside_the_keyboard() {
        let all = Keys {
            from: 0,
            count: 128,
        };
        let cropped = Keys { from: 61, count: 6 };
        for (keys, width) in [(all, 750.), (cropped, 60.)] {
            let b = bounds(width);
            for key in keys.from..keys.from + keys.count {
                let rect = keys.place(b, key).unwrap();
                assert!(rect.left() >= b.left() && rect.right() <= b.right());
                assert!(rect.top() >= b.top() && rect.bottom() <= b.bottom());
                let (hit, depth) = keys.at(b, rect.center()).unwrap();
                assert_eq!(hit, key);
                assert!((depth - 0.5).abs() < 1e-6);
            }
            assert_eq!(keys.at(b, point(b.left() - px(0.5), b.center().y)), None);
            assert_eq!(keys.at(b, point(b.right(), b.center().y)), None);
        }
    }

    #[test]
    fn a_key_shows_what_it_does_and_a_pressed_one_lies_lower() {
        let keys = Keys { from: 60, count: 5 };
        let b = bounds(140.);
        let draw = |lit: &[(u8, Look)], range, edges: &[u8]| {
            let marks = Marks {
                range,
                lit: lit.to_vec(),
                edges: edges.to_vec(),
                ..Marks::default()
            };
            keys.draw(b, &marks, true)
        };
        // Whether this key alone has this look, so many points lower than it lies at rest.
        let has = |shapes: &[Shape], key: u8, look: Look, lower: f32| {
            let mut place = keys.place(b, key).unwrap();
            place.origin.y += px(lower);
            place.size.height -= px(lower);
            let mut face = PathBuilder::fill();
            rectangle(&mut face, place);
            let face = filled(face, look.colors(key == 61), true);
            let face = format!("{:?}", face.unwrap());
            shapes.iter().any(|shape| format!("{shape:?}") == face)
        };
        let lit = [
            (60, Look::Pressed),
            (61, Look::Tone),
            (62, Look::Sounds),
            (64, Look::Asleep),
            (60, Look::Tone),
        ];
        let all = draw(&lit, None, &[]);
        assert!(has(&all, 60, Look::Pressed, TRAVEL));
        for (key, look) in &lit[1..4] {
            assert!(has(&all, *key, *look, 0.), "{key}");
        }
        assert!(!has(&all, 60, Look::Tone, 0.), "the first look counts");

        // One can still see a hand on a key that the device leaves alone.
        let outside = draw(&lit, Some((63, 63)), &[]);
        assert!(has(&outside, 60, Look::Pressed, TRAVEL));
        assert!(has(&outside, 62, Look::Sounds, 0.));
        assert!(!has(&outside, 64, Look::Asleep, 0.));

        assert_eq!(draw(&[], None, &[64]).len(), draw(&[], None, &[]).len() + 1);
    }

    #[test]
    fn an_outline_is_a_whole_pixel_wide() {
        let keys = Keys { from: 60, count: 1 };
        let b = Rect::new(point(px(16.), px(8.)), size(px(40.), px(24.)));
        let outside = Marks {
            range: Some((72, 84)),
            ..Marks::default()
        };
        let edged = Marks {
            edges: vec![60],
            ..Marks::default()
        };
        for scale in [1., 1.25, 1.5, 2.] {
            for (marks, width) in [(&outside, 1.), (&edged, 1.25)] {
                let shapes = made_for(scale, || keys.draw(b, marks, true));
                let corners = drawing::places(shapes.last().unwrap());
                let expected = width * scale;
                let expected = if scale < 2. {
                    expected.round().max(1.)
                } else {
                    expected
                };
                let axes: [fn(&Pos) -> Pixels; 2] = [|at| at.x, |at| at.y];
                for axis in axes {
                    let mut ends: Vec<_> = corners.iter().map(axis).collect();
                    ends.sort_unstable();
                    ends.dedup();
                    let [outer, inner, far_inner, far_outer]: [Pixels; 4] =
                        ends.try_into().unwrap();
                    let to_pixel = |at| f32::from(at) * scale;
                    let [outer, inner, far_inner, far_outer] =
                        [outer, inner, far_inner, far_outer].map(to_pixel);
                    if scale < 2. {
                        for edge in [outer, inner, far_inner, far_outer] {
                            assert!((edge - edge.round()).abs() < 0.01, "{edge} at {scale}");
                        }
                    }
                    for thick in [inner - outer, far_outer - far_inner] {
                        assert!(
                            (thick - expected).abs() < 0.01,
                            "{width} at {scale}: {thick}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_gaps_between_the_keys_are_equal_where_one_sees_their_pixels() {
        let keys = Keys {
            from: 36,
            count: 61,
        };
        for scale in [1., 1.25] {
            for width in (300..700).step_by(4) {
                let b = Rect::new(point(px(16.), px(8.)), size(px(width as f32), px(72.)));
                let all: Vec<_> = made_for(scale, || keys.places(b).collect());
                let pixels = |at: Pixels| f32::from(at) * scale;
                for (key, _, rect) in &all {
                    for edge in [rect.left(), rect.right(), rect.top(), rect.bottom()] {
                        let off = pixels(edge) - pixels(edge).round();
                        assert!(off.abs() < 0.01, "{key} in {width}, {scale}: {rect:?}");
                    }
                }
                let of = |sharps| all.iter().filter(move |(_, sharp, _)| *sharp == sharps);
                for (this, next) in of(false).zip(of(false).skip(1)) {
                    let gap = pixels(next.2.left()) - pixels(this.2.right());
                    assert!((gap - 1.).abs() < 0.01, "{gap} in {width}, {scale}");
                }
                let widths: Vec<_> = of(true).map(|it| pixels(it.2.size.width)).collect();
                let is_equal = widths.iter().all(|wide| (wide - widths[0]).abs() < 0.01);
                assert!(is_equal, "{width}, {scale}: {widths:?}");
            }
        }
    }

    #[test]
    fn an_edge_goes_where_one_sees_the_key() {
        let keys = Keys { from: 59, count: 7 };
        let (b, inset) = (bounds(140.), px(0.5));
        for key in 59..66 {
            let rect = keys.place(b, key).unwrap();
            let corners = keys.corners(b, key, rect, inset);
            for (n, &from) in corners.iter().enumerate() {
                let to = corners[(n + 1) % corners.len()];
                for at in [from, (from + to) / 2.] {
                    assert_eq!(keys.at(b, at).unwrap().0, key, "{at:?}");
                }
            }
        }
    }

    #[test]
    fn a_time_in_ticks_is_read_as_it_is_said() {
        let note = ticks_note(480., 120.);
        assert_eq!(note.says.unwrap(), ms(250.));
        assert!(note.tip.unwrap().contains("480"));
        let read = note.typed.unwrap();
        let said = format!("480 {}", t!("ticks"));
        for text in ["250", " 250 ms", "0.25 s", &said] {
            assert_eq!(read(text), Some(480.), "{text}");
        }
        assert_eq!(read("soon"), None);
        // The same length is longer in a slower song, and one reads what one sees there.
        let slow = ticks_note(960., 60.);
        assert_eq!(slow.says.as_deref(), Some(&*ms(1000.)));
        assert_eq!(slow.typed.unwrap()(&ms(1000.)), Some(960.));
        assert_eq!(ticks_note(19., 120.).says.unwrap(), ms(9.9));
    }

    #[test]
    fn only_finite_tick_counts_can_be_typed() {
        let read = ticks_note(480., 120.).typed.unwrap();
        for count in ["NaN", "inf", "-inf", "1e999"] {
            let text = format!("{count} {}", t!("ticks"));
            assert_eq!(read(&text), None, "{text}");
        }
    }

    #[test]
    fn the_example_is_the_c_next_to_the_middle_that_the_range_has() {
        for (range, key) in [
            ((0, 127), 60),
            ((60, 60), 60),
            ((61, 127), 72),
            ((72, 80), 72),
            ((0, 59), 48),
            ((0, 11), 0),
            ((61, 71), 61),
            ((37, 47), 37),
            ((121, 127), 121),
            ((80, 40), 60),
        ] {
            assert_eq!(example_key(range.0, range.1), key, "{range:?}");
        }
    }

    #[test]
    fn a_wide_keyboard_names_each_c() {
        // C1 to B5.
        let keys = Keys {
            from: 36,
            count: 60,
        };
        let at = (42., 366., 840., 57.);
        let b = Rect::new(point(px(42.), px(366.)), size(px(840.), px(57.)));
        let names = keys.names(at);
        assert_eq!(names.len(), 5);
        for (n, ((x, y, w, h), _)) in names.into_iter().enumerate() {
            let key = keys.place(b, 36 + 12 * n as u8).unwrap();
            assert_eq!(key.left(), px(x));
            assert!((x - (42. + 168. * n as f32)).abs() < 0.01 && w <= 24.);
            assert!(
                px(y) > key.top() + key.size.height * 0.58,
                "below the sharps"
            );
            assert!(px(y + h) <= key.bottom());
        }
        assert_eq!([36, 48, 96].map(key_name), ["C1", "C2", "C6"]);
        // The dot of a root and its edge are two shapes more.
        let shapes = |dots: &[u8]| keys.wide(b, &[], dots, true).len();
        assert_eq!([&[][..], &[53], &[48, 54]].map(shapes), [2, 4, 6]);
    }

    #[test]
    fn a_dark_keyboard_names_each_c_and_the_bright_naturals() {
        let keys = Keys { from: 0, count: 49 };
        let at = (24., 225., 551., 66.);
        let named = |bright: &[u8]| {
            let key = |((x, y, w, h), _): (Frame, Div)| {
                let middle = point(px(x + w / 2.), px(y + h / 2.));
                keys.at(live::bounds(at), middle).expect("on a key").0
            };
            let names = keys.names_on_dark(at, bright).into_iter();
            names.map(key).collect::<Vec<_>>()
        };
        assert_eq!(named(&[]), [0, 12, 24, 36, 48]);
        // A sharp is too narrow, and D−1 has no room beside C−1.
        assert_eq!(named(&[14, 37, 38, 48]), [0, 12, 24, 36, 38, 48]);
    }

    #[test]
    fn no_dot_lies_on_a_name() {
        let keys = Keys {
            from: 48,
            count: 25,
        };
        let at = (24., 225., 551., 66.);
        for bright in [&[][..], &[48, 50, 61, 72]] {
            let names = keys.names_on_dark(at, bright);
            for (key, _, rect) in keys.places(live::bounds(at)) {
                let dot = dot_place(key, bright.contains(&key), rect);
                let dot = Rect::centered_at(dot, size(px(4.), px(4.)));
                let on = |((x, y, w, h), _): &(Frame, Div)| {
                    // The digits begin two points below the edge of their line.
                    let name = live::bounds((*x, y + 2., *w, h - 2.));
                    x + w / 2. == f32::from(rect.center().x) && name.intersects(&dot)
                };
                assert!(!names.iter().any(on), "{key}");
            }
        }
    }

    #[test]
    fn a_strip_groups_colors_and_a_reversed_range_has_no_inside_keys() {
        let keys = Keys {
            from: 60,
            count: 12,
        };
        let b = bounds(140.);
        let lit = [60, 61];
        assert_eq!(keys.strip(b, (60, 65), &lit, true).len(), 6);
        let outside = keys.strip(b, (0, 0), &lit, true);
        let reversed = keys.strip(b, (65, 60), &lit, true);
        assert_eq!(outside.len(), 4);
        for (outside, reversed) in outside.iter().zip(reversed.iter()) {
            assert_eq!(outside.1, reversed.1);
            assert_eq!(format!("{:?}", outside.0), format!("{:?}", reversed.0));
        }
        assert_eq!(reversed.len(), outside.len());
    }
}
