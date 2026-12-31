//! Shared keyboard pictures, hit testing and the grips for a key range.

use super::{Frame, look, placed};
use crate::effect_panel::drawing::{Shape, circle_contour};
use crate::effect_panel::pull::Pull;
use crate::effect_panel::{Panel, Pos, Rect};
use crate::piano_roll::key_name;
use crate::widgets::{self, parameters::Parameters};
use gpui::{
    App, Context, Div, FontWeight, Hsla, MouseButton, MouseDownEvent, PathBuilder, Pixels,
    Stateful, Window, canvas, div, linear_color_stop, linear_gradient, point, prelude::*, px, rgb,
    size,
};

use std::cell::Cell;
use std::rc::Rc;

const EDGE: u32 = 0xe8eaea;
const OUTLINE: u32 = 0x3a3f41;
const STRIP_HEIGHT: f32 = 24.;

#[derive(Clone, Copy)]
pub(in crate::effect_panel) struct Keys {
    pub from: u8,
    pub count: u8,
}

#[derive(Default)]
pub(in crate::effect_panel) struct Marks {
    /// Keys outside are only outlines.
    pub range: Option<(u8, u8)>,
    /// Keys in a color of their own, sounding or pressed.
    pub lit: Vec<(u8, u32)>,
    pub dots: Vec<u8>,
}

fn sharp(key: u8) -> bool {
    matches!(key % 12, 1 | 3 | 6 | 8 | 10)
}

impl Keys {
    /// In note order. Paint the sharps after the naturals so they lie above them.
    pub(in crate::effect_panel) fn places(self, b: Rect) -> impl Iterator<Item = (u8, bool, Rect)> {
        let end = (u16::from(self.from) + u16::from(self.count)).min(128) as u8;
        let keys = self.from..end;
        let naturals = keys.clone().filter(|&key| !sharp(key)).count().max(1);
        let width = b.size.width / naturals as f32;
        let mut before = 0;
        keys.filter_map(move |key| {
            let sharp = sharp(key);
            let left = b.left() + width * before as f32;
            before += usize::from(!sharp);
            let (x, wide, high) = if sharp {
                (left - width * 0.3, width * 0.6, b.size.height * 0.58)
            } else {
                (left, width - px(1.), b.size.height)
            };
            let rect = Rect::new(point(x, b.top()), size(wide, high)).intersect(&b);
            (rect.size.width > px(0.) && rect.size.height > px(0.)).then_some((key, sharp, rect))
        })
    }

    pub fn draw(self, b: Rect, marks: &Marks) -> Vec<Shape> {
        let mut shapes = Vec::new();
        for (sharps, default) in [(false, [0x5d6365, 0x484d4f]), (true, [0x1b1d1e, 0x101213])] {
            let mut faces = Vec::new();
            let mut outlines = None;
            let mut dots = None;
            for (key, _, rect) in self.places(b).filter(|&(_, sharp, _)| sharp == sharps) {
                if marks
                    .range
                    .is_some_and(|(lo, hi)| !(lo..=hi).contains(&key))
                {
                    if sharp(key) {
                        // The outlines of the naturals end where a sharp lies on them.
                        face(&mut faces, rect, [0x121514; 2]);
                    }
                    let outlines = outlines.get_or_insert_with(PathBuilder::fill);
                    edge(outlines, rect, px(0.75));
                } else {
                    let colors = marks
                        .lit
                        .iter()
                        .find(|&&(note, _)| note == key)
                        .map_or(default, |&(_, color)| [color; 2]);
                    face(&mut faces, rect, colors);
                }
                if marks.dots.contains(&key) {
                    dot(dots.get_or_insert_with(PathBuilder::fill), rect);
                }
            }
            shapes.extend(fills(faces, true));
            shapes.extend(
                [(outlines, OUTLINE), (dots, EDGE)]
                    .into_iter()
                    .filter_map(|(path, color)| filled(path?, [color; 2], true)),
            );
        }
        shapes
    }

    /// The keyboard of a wide field, with light keys as on a piano. [`Self::names`] lies on it.
    /// The range of the marks has no picture here.
    pub fn wide(self, b: Rect, marks: &Marks, on: bool) -> Vec<Shape> {
        const NATURAL: [u32; 2] = [0xb8bfbe, 0xe4e8e6];
        const SHARP: [u32; 2] = [0x16191a; 2];
        let mut shapes = Vec::new();
        for (sharps, default) in [(false, NATURAL), (true, SHARP)] {
            let mut faces = Vec::new();
            let [mut edges, mut dots] = [None, None];
            for (key, _, rect) in self.places(b).filter(|&(_, sharp, _)| sharp == sharps) {
                let lit = marks.lit.iter().find(|&&(note, _)| note == key);
                let colors = lit.map_or(default, |&(_, color)| [color; 2]);
                face(&mut faces, rect, colors);
                if marks.dots.contains(&key) {
                    let up = match (sharps, key % 12) {
                        (true, _) => 8.,
                        // Above its name.
                        (_, 0) => 21.,
                        _ => 10.,
                    };
                    let middle = point(rect.center().x, rect.bottom() - px(up));
                    for (path, radius) in [(&mut edges, 3.75), (&mut dots, 2.25)] {
                        let path = path.get_or_insert_with(PathBuilder::fill);
                        circle_contour(path, middle, px(radius));
                    }
                }
            }
            shapes.extend(fills(faces, on));
            let dot = if sharps { look::HELD } else { 0x60b544 };
            shapes.extend(
                [(edges, 0x101213), (dots, dot)]
                    .into_iter()
                    .filter_map(|(path, color)| filled(path?, [color; 2], on)),
            );
        }
        shapes
    }

    /// The name of each C, at the foot of its key on a wide keyboard at this place.
    pub fn names(self, at: Frame) -> Vec<(Frame, Div)> {
        let b = Rect::new(point(px(at.0), px(at.1)), size(px(at.2), px(at.3)));
        let name = |(key, _, rect): (u8, bool, Rect)| {
            let [x, foot, wide] = [rect.left(), rect.bottom(), rect.size.width].map(f32::from);
            let text = div()
                .size_full()
                .text_center()
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(0x29302e))
                .debug_selector(move || format!("key-name-{key}"))
                .child(key_name(key));
            ((x, foot - 17., wide, 16.), text)
        };
        let all = self.places(b).filter(|(key, ..)| key % 12 == 0);
        all.map(name).collect()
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
                    [0xc1f49a, 0x8cc860]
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
}

type Play = dyn Fn(u8, Option<u8>, &mut App);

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
/// until the hand lets go. `struck` is what else a press does, such as choosing the pad.
pub(in crate::effect_panel) fn pad(
    face: Stateful<Div>,
    key: u8,
    struck: impl Fn(&mut Panel, &mut Context<Panel>) + 'static,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    let place = Rc::new(Cell::new(Rect::default()));
    let at = place.clone();
    let mark = canvas(|_, _, _| (), move |b, (), _, _| at.set(b));
    let press =
        move |p: &mut Panel, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Panel>| {
            if !widgets::wants_menu(e) {
                struck(p, cx);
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

impl RenderOnce for Touch {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { id, keys, play, .. } = self;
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
        let Finger { over, down } = *finger.read(cx);
        let edges = [(over, 1.), (self.cursor, 2.)];
        let place = Rc::new(Cell::new(Rect::default()));
        let (moved, pressed) = (place.clone(), place.clone());
        let lit = finger.clone();
        let light = move |to: Option<u8>, cx: &mut App| {
            lit.update(cx, |finger, cx| {
                if finger.over != to {
                    finger.over = to;
                    cx.notify();
                }
            });
        };
        let stop = down.map(|key| {
            let (finger, play) = (finger.clone(), play.clone());
            widgets::pointer_tracker(move |at, _, cx| {
                if at.is_none() && finger.update(cx, |finger, _| finger.down.take()).is_some() {
                    play(key, None, cx);
                }
            })
        });
        let left = light.clone();
        let paint = move |b, (), w: &mut Window, _: &mut App| {
            place.set(b);
            let mut path = PathBuilder::fill();
            for (key, width) in edges {
                if let Some(rect) = key.and_then(|key| keys.place(b, key)) {
                    edge(&mut path, rect, px(width));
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
            .on_mouse_move(move |e, _, cx| {
                light(keys.at(moved.get(), e.position).map(|(key, _)| key), cx)
            })
            .on_hover(move |is_over, _, cx| {
                if !is_over {
                    left(None, cx);
                }
            })
            .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                if let Some((key, depth)) = keys.at(pressed.get(), e.position) {
                    cx.stop_propagation();
                    finger.update(cx, |finger, cx| {
                        finger.down = Some(key);
                        cx.notify();
                    });
                    play(key, Some(velocity(depth)), cx);
                }
            })
            .child(canvas(|_, _, _| (), paint).size_full())
            .children(stop)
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

fn dot(path: &mut PathBuilder, b: Rect) {
    let radius = px(1.5).min(b.size.width * 0.4).min(b.size.height * 0.2);
    let middle = point(b.center().x, b.top() + b.size.height * 0.75);
    circle_contour(path, middle, radius);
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

pub(in crate::effect_panel) fn range_grips(
    params: &Parameters,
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
        let grip = Pull::to(format!("range-grip-{id}"), vec![id], at, move |at| {
            keys.places(b)
                .min_by_key(|&(_, _, rect)| (rect.center().x - at.x).abs())
                .map(|(key, _, _)| (id, f64::from(key)))
                .into_iter()
                .collect()
        });
        Some(look::grip_at(params, at, look::Way::Across, grip))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(width: f32) -> Rect {
        Rect::new(point(px(13.), px(9.)), size(px(width), px(24.)))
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
        let shapes = |dots| {
            let marks = Marks {
                dots,
                ..Marks::default()
            };
            keys.wide(b, &marks, true).len()
        };
        assert_eq!([Vec::new(), vec![53], vec![48, 54]].map(shapes), [2, 4, 6]);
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
