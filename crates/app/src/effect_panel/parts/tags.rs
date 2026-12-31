//! The names beside the grips of a picture, and where they have room.

use super::look::{DIM, HELD_TEXT, VIOLET};
use crate::effect_panel::{Pos, Rect};
use crate::widgets::editor_paint::path;
use gpui::{
    AnyElement, AvailableSpace, ContentMask, Div, FontWeight, Hsla, IntoElement, Pixels,
    ShapedLine, SharedString, Size, Stateful, Styled, TextAlign, TextRun, canvas, fill, point, px,
    rgb, rgba, size,
};

const LINE: f32 = 16.;
const INSET: f32 = 4.;
const GROUND: u32 = 0x131716;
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
}

/// What stands beside a grip. `look::name` makes it from the numbers that the grip turns.
pub(in crate::effect_panel) struct Name {
    pub at: Pos,
    /// Names and values.
    pub says: Vec<(String, String)>,
    /// Somebody else has it in the hand: their name.
    pub hand: Option<SharedString>,
    pub is_held: bool,
    /// It has no effect now.
    pub is_quiet: bool,
    pub side: Side,
    /// Nothing lies on the place of one, but another name can lie where a layer of sound ends.
    pub has_grip: bool,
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

    pub fn ink(mut self, ink: u32) -> Self {
        self.ink = ink;
        self
    }

    /// `bounds` lie in the canvas of `names`.
    pub fn within(mut self, bounds: Rect) -> Self {
        self.bounds = Some(bounds);
        self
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
            words.push((format!("{before}{name} "), medium, color(DIM)));
            let ink = if self.is_quiet { DIM } else { self.ink };
            words.push((value.clone(), bold, color(ink)));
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
    handle: Option<AnyElement>,
}

/// The names that have room, and always that of a grip in the hand. `taken` is what they must not
/// cover, inside this canvas.
pub(in crate::effect_panel) fn names(
    names: Vec<Name>,
    taken: Vec<Rect>,
) -> impl IntoElement + Styled {
    let place = move |b: Rect, w: &mut gpui::Window, cx: &mut gpui::App| {
        let lines: Vec<_> = names.iter().map(|name| shaped(name, w)).collect();
        let grips = names.iter().zip(&lines).map(|(name, line)| Grip {
            at: name.at,
            name: size(line.width + px(2. * INSET), px(LINE)),
            has_grip: name.has_grip,
            is_held: name.is_held,
            side: name.side,
            bounds: name.bounds,
        });
        let grips: Vec<_> = grips.collect();
        let places = name_places(&grips, taken, Rect::new(Pos::default(), b.size));
        let mut all: Vec<_> = names.into_iter().zip(lines).map(Some).collect();
        let placed = places.into_iter().map(|(index, mut at)| {
            let (name, line) = all[index].take().expect("each name has one place");
            let leader = leader(name.at, at).map(|end| [name.at, end].map(|at| b.origin + at));
            at.origin += b.origin;
            let handle = name.handle.map(|handle| {
                let mut handle = handle.into_any_element();
                let room = at.size.map(AvailableSpace::Definite);
                handle.prepaint_as_root(at.origin, room, w, cx);
                handle
            });
            Placed {
                at,
                line,
                leader,
                handle,
            }
        });
        placed.collect::<Vec<_>>()
    };
    let paint = |b: Rect, placed: Vec<Placed>, w: &mut gpui::Window, cx: &mut gpui::App| {
        w.with_content_mask(Some(ContentMask { bounds: b }), |w| {
            for ends in placed.iter().filter_map(|name| name.leader) {
                path(w, ends, 1., rgba(LEADER).into());
            }
            for Placed {
                at, line, handle, ..
            } in placed
            {
                w.paint_quad(fill(at, rgb(GROUND)).corner_radii(px(3.)));
                if let Some(mut handle) = handle {
                    handle.paint(w, cx);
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
    is_held: bool,
    side: Side,
    bounds: Option<Rect>,
}

/// Names clear the grips, each other and what is `taken`. That of a grip in the hand comes first.
fn name_places(grips: &[Grip], mut taken: Vec<Rect>, within: Rect) -> Vec<(usize, Rect)> {
    // Even a grip later in the list needs its whole target free.
    let real = grips.iter().filter(|grip| grip.has_grip);
    taken.extend(real.map(|grip| target(grip.at)));
    let mut order: Vec<_> = grips.iter().enumerate().collect();
    order.sort_by_key(|(_, grip)| !grip.is_held);
    let mut placed = Vec::new();
    for (index, grip) in order {
        if let Some(place) = place(grip, &taken, within) {
            taken.push(place);
            placed.push((index, place));
        }
    }
    placed
}

fn place(grip: &Grip, taken: &[Rect], within: Rect) -> Option<Rect> {
    let is_free = |b: &Rect| taken.iter().all(|other| !b.intersects(other));
    let first = beside(grip);
    let Some(bounds) = grip.bounds else {
        let mut fitting = first.iter().copied().filter(|&b| fits(b, within));
        return match grip.is_held {
            // It does not jump during a pull.
            true => fitting.next().or(Some(moved_into(first[0], within))),
            false => fitting.find(is_free),
        };
    };
    let bounds = bounds.intersect(&within);
    let mut best = None::<(f32, Rect)>;
    for (n, wanted) in (first.iter().copied().chain(farther(grip))).enumerate() {
        let place = moved_into(wanted, bounds);
        let way = place.origin - wanted.origin;
        // The next place in line is as good as this one a point away.
        let cost = n as f32 + f32::from(way.x.abs() + way.y.abs());
        if is_free(&place) && best.is_none_or(|(least, _)| cost < least) {
            best = Some((cost, place));
        }
    }
    let place = best.map(|(_, place)| place);
    place.or_else(|| grip.is_held.then(|| moved_into(first[0], bounds)))
}

fn moved_into(b: Rect, bounds: Rect) -> Rect {
    let x = b.left().min(bounds.right() - b.size.width);
    let y = b.top().min(bounds.bottom() - b.size.height);
    Rect::new(point(x.max(bounds.left()), y.max(bounds.top())), b.size)
}

/// The end of the line from a grip to its name, if one would not see that they belong together.
fn leader(grip: Pos, name: Rect) -> Option<Pos> {
    let end = point(grip.x.clamp(name.left(), name.right()), name.center().y);
    ((end - grip).magnitude() > 23.).then_some(end)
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
            is_held: false,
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
        let own = Grip {
            side: Side::At(point(px(3.), px(20.))),
            ..grip
        };
        assert_eq!(places(&[own], &[], within), [Some(rect(3., 15., 20., 10.))]);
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
        assert_eq!(leader(grip.at, place), Some(point(px(160.), px(90.))));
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

        // Beside its grip a name needs no line.
        for place in beside(&grip) {
            assert_eq!(leader(grip.at, place), None);
        }
        assert_eq!(leader(grip.at, rect(180., 105., 50., 16.)), None);
        let below = rect(180., 106., 50., 16.);
        assert_eq!(leader(grip.at, below), Some(point(px(200.), px(114.))));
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
