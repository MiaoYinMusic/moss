//! The names beside the grips of a picture, and where they have room.

use super::look::{DIM, HELD_TEXT, VIOLET};
use crate::effect_panel::drawing::{made_for, straight};
use crate::effect_panel::{Pos, Rect};
use gpui::{
    AnyElement, AvailableSpace, ContentMask, Div, FontWeight, Hsla, Pixels, ShapedLine,
    SharedString, Size, Stateful, TextAlign, TextRun, canvas, div, fill, point, prelude::*, px,
    rgb, rgba, size,
};

const LINE: f32 = 16.;
const INSET: f32 = 4.;
/// Behind each word on a picture.
pub(in crate::effect_panel) const GROUND: u32 = 0x131716;
const LEADER: u32 = 0xb4c0bb80; // From a grip to its name.

/// Where a name stands if there is room.
#[derive(Clone, Copy)]
pub(in crate::effect_panel) enum Side {
    Right,
    Left,
    Above,
    #[cfg_attr(all(not(test), feature = "capture"), expect(dead_code))]
    Below,
    /// With the middle of its left end here.
    At(Pos),
    /// With the middle of its right end here.
    EndsAt(Pos),
}

/// What stands beside a grip. `look::name` makes it from the numbers that the grip turns.
pub(in crate::effect_panel) struct Name {
    pub at: Pos,
    /// The numbers that it tells of, with their names and values.
    pub ids: Vec<u16>,
    pub says: Vec<(String, String)>,
    /// Somebody else has it in the hand: their name.
    pub hand: Option<SharedString>,
    pub is_held: bool,
    /// It has no effect now.
    pub is_quiet: bool,
    pub side: Side,
    /// Nothing lies on the place of one, but another name can lie where a layer of sound ends.
    pub has_grip: bool,
    pub has_leader: bool,
    /// If there is no other room, it lies over what is taken.
    pub is_needed: bool,
    /// The color of the values, such as that of the layer that they belong to.
    pub ink: u32,
    /// What a hand pulls, if that is the name itself. It lies below the words and is as large.
    pub handle: Option<Stateful<Div>>,
    /// It can stand anywhere in here. Far from its grip a line leads to it. Without bounds it
    /// stands beside its grip or not at all.
    pub bounds: Option<Rect>,
}

impl Name {
    pub fn side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }

    pub fn without_grip(mut self) -> Self {
        self.has_grip = false;
        self
    }

    pub fn without_leader(mut self) -> Self {
        self.has_leader = false;
        self
    }

    pub fn needed(mut self) -> Self {
        self.is_needed = true;
        self
    }

    pub fn ink(mut self, ink: u32) -> Self {
        self.ink = ink;
        self
    }

    /// `bounds` lie in the canvas of `names`.
    pub fn within(mut self, bounds: Rect) -> Self {
        self.bounds = Some(bounds);
        self
    }

    /// The words as texts, for a name that has a place of its own and looks for none.
    pub fn texts(&self) -> impl Iterator<Item = Div> {
        let words = self.words().into_iter();
        words
            .filter(|(text, ..)| !text.is_empty())
            .map(|(text, weight, color)| {
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .font_weight(weight)
                    .text_color(color)
                    .child(text.trim().to_owned())
            })
    }

    /// The words, each with its weight and color.
    fn words(&self) -> Vec<(String, FontWeight, Hsla)> {
        let (medium, bold) = (FontWeight::MEDIUM, FontWeight::SEMIBOLD);
        let color = |ink: u32| match (self.is_held, &self.hand) {
            (true, _) => rgb(HELD_TEXT).into(),
            (_, Some(_)) => VIOLET,
            _ => rgb(ink).into(),
        };
        let mut words = Vec::new();
        for (n, (name, value)) in self.says.iter().enumerate() {
            let before = if n == 0 { "" } else { "   " };
            let after = if name.is_empty() || value.is_empty() {
                ""
            } else {
                " "
            };
            words.push((format!("{before}{name}{after}"), medium, color(DIM)));
            if !value.is_empty() {
                let ink = if self.is_quiet { DIM } else { self.ink };
                words.push((value.clone(), bold, color(ink)));
            }
        }
        if let Some(hand) = &self.hand {
            words.push((format!("   {hand}"), bold, VIOLET));
        }
        words
    }
}

/// A name that has room.
struct Placed {
    at: Rect,
    line: ShapedLine,
    /// From its grip.
    leader: Option<[Pos; 2]>,
    /// The handle, and with the name of somebody else what a test finds of it.
    over: Vec<AnyElement>,
}

/// The names that have room, and always that of a grip in a hand, here or that of somebody else.
/// `taken` is what they must not cover, inside this canvas. Only one that is needed can.
pub(in crate::effect_panel) fn names(
    names: Vec<Name>,
    taken: Vec<Rect>,
) -> impl IntoElement + Styled {
    let place = move |b: Rect, w: &mut gpui::Window, cx: &mut gpui::App| {
        // A frame whose children are all placed in it has no size of its own.
        debug_assert!(
            !b.is_empty(),
            "nobody sees names on a canvas without a size"
        );
        let lines: Vec<_> = names.iter().map(|name| shaped(name, w)).collect();
        let grips = names.iter().zip(&lines).map(|(name, line)| Grip {
            at: name.at,
            name: size(line.width + px(2. * INSET), px(LINE)),
            has_grip: name.has_grip,
            is_needed: name.is_needed,
            is_held: name.is_held,
            is_of_others: name.hand.is_some() && !name.is_held,
            side: name.side,
            bounds: name.bounds,
        });
        let grips: Vec<_> = grips.collect();
        let places = name_places(&grips, taken, Rect::new(Pos::default(), b.size));
        let mut all: Vec<_> = names.into_iter().zip(lines).map(Some).collect();
        let placed = places.into_iter().map(|(index, mut at)| {
            let (name, line) = all[index].take().expect("each name has one place");
            // Words of a canvas have no place that a test could ask for.
            #[cfg(test)]
            let name = Name {
                handle: name.handle.or_else(|| {
                    let says = format!("tag-{}", name.says[0].0);
                    Some(div().id(index).size_full().debug_selector(|| says))
                }),
                ..name
            };
            let leader = name
                .has_leader
                .then(|| leader(&grips[index], at))
                .flatten()
                .map(|end| [name.at, end].map(|at| b.origin + at));
            at.origin += b.origin;
            let found = |id: u16| {
                let found = div().debug_selector(move || format!("hand-{id}"));
                found.size_full().into_any_element()
            };
            let ids = name.ids.into_iter().filter(|_| name.hand.is_some());
            let handle = name
                .handle
                .map(|handle| handle.block_mouse_except_scroll().into_any_element());
            let mut over: Vec<_> = handle.into_iter().chain(ids.map(found)).collect();
            for part in &mut over {
                let room = at.size.map(AvailableSpace::Definite);
                part.prepaint_as_root(at.origin, room, w, cx);
            }
            Placed {
                at,
                line,
                leader,
                over,
            }
        });
        placed.collect::<Vec<_>>()
    };
    let paint = |b: Rect, placed: Vec<Placed>, w: &mut gpui::Window, cx: &mut gpui::App| {
        w.with_content_mask(Some(ContentMask { bounds: b }), |w| {
            for ends in placed.iter().filter_map(|name| name.leader) {
                let line = || straight(&ends, 1., rgba(LEADER));
                if let Some((line, color)) = made_for(w.scale_factor(), line) {
                    w.paint_path(line, color);
                }
            }
            for Placed { at, line, over, .. } in placed {
                w.paint_quad(fill(at, rgb(GROUND)).corner_radii(px(3.)));
                for mut part in over {
                    part.paint(w, cx);
                }
                let at = at.origin + point(px(INSET), px(0.));
                line.paint(at, px(LINE), TextAlign::Left, None, w, cx).ok();
            }
        });
    };
    canvas(place, paint)
}

fn shaped(name: &Name, w: &gpui::Window) -> ShapedLine {
    let words = name.words();
    let run = |(text, weight, color): &(String, FontWeight, Hsla)| TextRun {
        len: text.len(),
        font: gpui::Font {
            weight: *weight,
            ..crate::widgets::font()
        },
        color: *color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let runs: Vec<_> = words.iter().map(run).collect();
    let text: String = words.into_iter().map(|(text, ..)| text).collect();
    let system = w.text_system();
    system.shape_line(text.into(), px(11.), &runs, None)
}

#[derive(Clone, Copy)]
struct Grip {
    at: Pos,
    name: Size<Pixels>,
    has_grip: bool,
    is_needed: bool,
    is_held: bool,
    /// Somebody else holds it, and one's own hand does not.
    is_of_others: bool,
    side: Side,
    bounds: Option<Rect>,
}

/// Names clear the grips, each other and what is `taken`. That of a grip in the hand comes first,
/// and then those that somebody else holds.
fn name_places(grips: &[Grip], taken: Vec<Rect>, within: Rect) -> Vec<(usize, Rect)> {
    // Even a grip later in the list needs its whole target free.
    let real = grips.iter().filter(|grip| grip.has_grip);
    let mut others: Vec<_> = real.map(|grip| target(grip.at)).collect();
    let mut order: Vec<_> = grips.iter().enumerate().collect();
    order.sort_by_key(|(_, grip)| (!grip.is_held, !grip.is_of_others));
    let mut placed = Vec::new();
    for (index, grip) in order {
        let free = place(grip, &[&taken[..], &others].concat(), within);
        let over = || place(grip, &others, within).filter(|_| grip.is_needed);
        if let Some(place) = free.or_else(over) {
            others.push(place);
            placed.push((index, place));
        }
    }
    placed
}

fn place(grip: &Grip, taken: &[Rect], within: Rect) -> Option<Rect> {
    let is_free = |b: &Rect| taken.iter().all(|other| !b.intersects(other));
    let first = beside(grip);
    let is_sure = grip.is_held || grip.is_of_others;
    let at_any_rate = |within| is_sure.then(|| moved_into(first[0], within));
    let Some(bounds) = grip.bounds else {
        let mut fitting = first.iter().copied().filter(|&b| fits(b, within));
        let place = match grip.is_held {
            // It does not jump during a pull.
            true => fitting.next(),
            false => fitting.find(is_free),
        };
        return place.or_else(|| at_any_rate(within));
    };
    let bounds = bounds.intersect(&within);
    let mut best = None::<(f32, Rect)>;
    for (n, wanted) in (first.iter().copied().chain(farther(grip))).enumerate() {
        let place = moved_into(wanted, bounds);
        let way = place.origin - wanted.origin;
        // A place that was given and not only a side is moved for nothing.
        let is_given = n == 0 && matches!(grip.side, Side::At(_) | Side::EndsAt(_));
        // The next place in line is as good as this one a point away.
        let cost = match is_given {
            true => 0.,
            false => n as f32 + f32::from(way.x.abs() + way.y.abs()),
        };
        if is_free(&place) && best.is_none_or(|(least, _)| cost < least) {
            best = Some((cost, place));
        }
    }
    let place = best.map(|(_, place)| place);
    place.or_else(|| at_any_rate(bounds))
}

fn moved_into(b: Rect, bounds: Rect) -> Rect {
    let x = b.left().min(bounds.right() - b.size.width);
    let y = b.top().min(bounds.bottom() - b.size.height);
    Rect::new(point(x.max(bounds.left()), y.max(bounds.top())), b.size)
}

/// The end of the line from a grip to its name, if one would not see that they belong together. In
/// the hand both are bright, and a line could run below the names that make room.
fn leader(grip: &Grip, name: Rect) -> Option<Pos> {
    let at = grip.at;
    let end = point(at.x.clamp(name.left(), name.right()), name.center().y);
    (!grip.is_held && (end - at).magnitude() > 23.).then_some(end)
}

fn target(at: Pos) -> Rect {
    Rect::centered_at(at, size(px(16.), px(16.)))
}

/// The side that was asked for and then the others: right, left, above, below.
fn beside(grip: &Grip) -> Vec<Rect> {
    let Grip { at, name, .. } = *grip;
    let away = px(14.); // Half the grip and six points of space.
    let x = at.x - name.width * 0.5;
    let y = at.y - name.height * 0.5;
    let mut sides = vec![
        point(at.x + away, y),
        point(at.x - away - name.width, y),
        point(x, at.y - away - name.height),
        point(x, at.y + away),
    ];
    match grip.side {
        Side::Right => {}
        Side::Left => sides.swap(0, 1),
        Side::Above => sides[..3].rotate_right(1),
        Side::Below => sides.rotate_right(1),
        Side::At(at) => sides.insert(0, point(at.x, at.y - name.height * 0.5)),
        Side::EndsAt(at) => sides.insert(0, point(at.x - name.width, at.y - name.height * 0.5)),
    }
    let place = |origin| Rect::new(origin, name);
    sides.into_iter().map(place).collect()
}

/// Up to 180 above and below: at the right, at the left and in the middle.
fn farther(grip: &Grip) -> impl Iterator<Item = Rect> {
    let sides = beside(&Grip {
        side: Side::Right,
        ..*grip
    });
    let middle = Rect::new(point(sides[2].left(), sides[0].top()), grip.name);
    let sides = [sides[0], sides[1], middle];
    (1..=10).flat_map(move |n| {
        [-18., 18.].into_iter().flat_map(move |step| {
            let far = point(px(0.), px(n as f32 * step));
            sides.map(|b| Rect::new(b.origin + far, b.size))
        })
    })
}

fn fits(b: Rect, within: Rect) -> bool {
    b.left() >= within.left()
        && b.right() <= within.right()
        && b.top() >= within.top()
        && b.bottom() <= within.bottom()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    fn grip(x: f32, y: f32, width: f32, height: f32) -> Grip {
        Grip {
            at: point(px(x), px(y)),
            name: size(px(width), px(height)),
            has_grip: true,
            is_needed: false,
            is_held: false,
            is_of_others: false,
            side: Side::Right,
            bounds: None,
        }
    }

    fn places(grips: &[Grip], taken: &[Rect], within: Rect) -> Vec<Option<Rect>> {
        let mut places = vec![None; grips.len()];
        for (index, place) in name_places(grips, taken.to_vec(), within) {
            places[index] = Some(place);
        }
        places
    }

    /// With their name it is longer than it was a moment ago, and must not go for want of room.
    #[test]
    fn the_name_of_a_grip_that_somebody_else_holds_is_always_there() {
        let within = rect(0., 0., 100., 26.);
        for bounds in [None, Some(within)] {
            let crowd = [20., 50., 80.].map(|x| Grip {
                bounds,
                ..grip(x, 13., 40., 10.)
            });
            assert_eq!(places(&crowd, &[], within), [None; 3], "there is no room");
            let mut others = crowd;
            others[0].is_of_others = true;
            let there = places(&others, &[], within);
            assert!(there[0].is_some_and(|place| fits(place, within)));
            // One's own is the first to choose.
            others[2].is_held = true;
            let order = name_places(&others, Vec::new(), within);
            let order: Vec<_> = order.into_iter().map(|(index, _)| index).collect();
            assert_eq!(order, [2, 0]);
        }
    }

    #[test]
    fn a_name_that_is_needed_lies_over_the_drawing_only_if_there_is_no_other_room() {
        let needed = |x| Grip {
            is_needed: true,
            ..grip(x, 15., 40., 10.)
        };
        let one = needed(20.);
        let drawing = [rect(30., 0., 70., 22.)];
        let with_room = rect(0., 0., 100., 50.);
        let below = Some(rect(0., 29., 40., 10.));
        assert_eq!(places(&[one], &drawing, with_room), [below]);
        let low = rect(0., 0., 100., 30.);
        let beside = Some(rect(34., 10., 40., 10.));
        assert_eq!(places(&[one], &drawing, low), [beside]);
        // But never over another grip.
        assert_eq!(places(&[one, needed(54.)], &drawing, low), [None; 2]);
    }

    #[test]
    fn a_name_can_lie_where_a_layer_without_a_grip_ends() {
        let (layer, grip) = (grip(20., 50., 40., 10.), grip(50., 50., 40., 10.));
        let within = rect(0., 0., 200., 100.);
        let beside = Some(rect(34., 45., 40., 10.));
        assert_ne!(places(&[layer, grip], &[], within)[0], beside);
        let other = Grip {
            has_grip: false,
            ..grip
        };
        assert_eq!(places(&[layer, other], &[], within)[0], beside);
    }

    #[test]
    fn a_name_tries_right_left_above_and_below_in_order() {
        let grip = grip(50., 50., 20., 10.);
        // Right and bottom can meet the edge of the picture.
        let within = rect(0., 0., 84., 74.);
        let sides = [
            rect(64., 45., 20., 10.),
            rect(16., 45., 20., 10.),
            rect(40., 26., 20., 10.),
            rect(40., 64., 20., 10.),
        ];
        for (n, place) in sides.into_iter().enumerate() {
            assert_eq!(places(&[grip], &sides[..n], within), [Some(place)]);
        }
        assert_eq!(places(&[grip], &sides, within), [None]);
        assert_eq!(
            places(&[grip], &[], rect(0., 0., 83., 74.)),
            [Some(sides[1])],
        );
        // The side that it asks for comes first, and then these four.
        for (side, first) in [(Side::Left, 1), (Side::Above, 2), (Side::Below, 3)] {
            let grip = Grip { side, ..grip };
            assert_eq!(places(&[grip], &[], within), [Some(sides[first])]);
            let next = [Some(sides[0])];
            assert_eq!(places(&[grip], &sides[first..=first], within), next);
        }
        for (side, left) in [
            (Side::At(point(px(3.), px(20.))), 3.),
            (Side::EndsAt(point(px(43.), px(20.))), 23.),
        ] {
            let own = Grip { side, ..grip };
            let place = rect(left, 15., 20., 10.);
            assert_eq!(places(&[own], &[], within), [Some(place)]);
        }
    }

    #[test]
    fn a_given_place_is_moved_into_the_bounds_and_not_given_up() {
        let given = Grip {
            side: Side::At(point(px(80.), px(120.))),
            bounds: Some(rect(0., 0., 100., 200.)),
            ..grip(60., 60., 40., 16.)
        };
        let within = rect(0., 0., 400., 200.);
        let place = rect(60., 112., 40., 16.);
        assert_eq!(places(&[given], &[], within), [Some(place)]);
    }

    #[test]
    fn a_name_stays_in_its_bounds_and_points_to_its_grip() {
        let within = rect(0., 0., 400., 200.);
        let bounds = rect(100., 40., 60., 100.);
        let grip = Grip {
            bounds: Some(bounds),
            ..grip(200., 90., 50., 16.)
        };
        // At the right it would stand outside, so it is at the right end of its bounds.
        let place = rect(110., 82., 50., 16.);
        assert_eq!(places(&[grip], &[], within), [Some(place)]);
        assert_eq!(leader(&grip, place), Some(point(px(160.), px(90.))));
        // Something in its way moves it up or down, and it still stays inside.
        for taken in [rect(100., 80., 60., 20.), rect(100., 40., 60., 70.)] {
            let place = places(&[grip], &[taken], within)[0].unwrap();
            assert!(fits(place, bounds), "{place:?}");
            assert!(!place.intersects(&taken), "{place:?}");
        }
        assert_eq!(places(&[grip], &[bounds], within), [None]);
        let held = Grip {
            is_held: true,
            ..grip
        };
        assert_eq!(places(&[held], &[bounds], within), [Some(place)]);
        assert_eq!(leader(&held, place), None);

        // Beside its grip a name needs no line.
        for place in beside(&grip) {
            assert_eq!(leader(&grip, place), None);
        }
        assert_eq!(leader(&grip, rect(180., 105., 50., 16.)), None);
        let below = rect(180., 106., 50., 16.);
        assert_eq!(leader(&grip, below), Some(point(px(200.), px(114.))));
    }

    #[test]
    fn a_name_leaves_room_for_a_later_grip() {
        let grips = [grip(50., 50., 20., 10.), grip(72., 50., 20., 10.)];
        assert_eq!(
            places(&grips, &[], rect(0., 0., 120., 100.)),
            [
                Some(rect(16., 45., 20., 10.)),
                Some(rect(86., 45., 20., 10.))
            ],
        );
    }

    #[test]
    fn the_held_name_gets_its_first_place_even_without_room() {
        let within = rect(0., 0., 100., 100.);
        let held = Grip {
            is_held: true,
            ..grip(50., 50., 20., 14.)
        };
        let grips = [grip(20., 30., 20., 14.), held];
        assert_eq!(
            places(&grips, &[within], within),
            [None, Some(rect(64., 43., 20., 14.))],
        );
    }

    #[test]
    fn the_first_name_gets_a_place_both_could_use() {
        let a = grip(50., 50., 20., 12.);
        let b = grip(50., 60., 20., 12.);
        let within = rect(0., 0., 100., 100.);
        assert_eq!(
            places(&[a, b], &[], within),
            [
                Some(rect(64., 44., 20., 12.)),
                Some(rect(16., 54., 20., 12.))
            ],
        );
        assert_eq!(
            places(&[b, a], &[], within),
            [
                Some(rect(64., 54., 20., 12.)),
                Some(rect(16., 44., 20., 12.))
            ],
        );
    }
}
