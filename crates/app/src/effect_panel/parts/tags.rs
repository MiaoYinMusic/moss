//! Places for names beside the grips of a picture.

use crate::effect_panel::{Pos, Rect};
use gpui::{
    Canvas, ContentMask, FontWeight, Hsla, Pixels, Size, TextAlign, TextRun, canvas, fill, point,
    px, rgb, size,
};

use super::look::HELD;

pub(in crate::effect_panel) struct Name {
    pub at: Pos,
    pub says: String,
    pub is_held: bool,
}

pub(in crate::effect_panel) fn names(names: Vec<Name>, taken: Vec<Rect>) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |b: Rect, (), w, cx| {
            let mut font = crate::widgets::font();
            font.weight = FontWeight::MEDIUM;
            let lines: Vec<_> = names
                .into_iter()
                .map(|name| {
                    let color = if name.is_held { HELD } else { 0xb6bcbd };
                    let run = TextRun {
                        len: name.says.len(),
                        font: font.clone(),
                        color: rgb(color).into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let line = w
                        .text_system()
                        .shape_line(name.says.into(), px(11.), &[run], None);
                    let padding = px(if name.is_held { 6. } else { 0. });
                    let grip = (name.at, size(line.width + padding, px(14.)), name.is_held);
                    (grip, line)
                })
                .collect();
            let grips: Vec<_> = lines.iter().map(|(grip, _)| *grip).collect();
            let places = name_places(&grips, taken, Rect::new(Pos::default(), b.size));
            w.with_content_mask(Some(ContentMask { bounds: b }), |w| {
                for (index, mut place) in places {
                    let ((_, _, held), line) = &lines[index];
                    place.origin += b.origin;
                    if *held {
                        let dark = Hsla::from(rgb(0x101213)).opacity(0.8);
                        w.paint_quad(fill(place, dark).corner_radii(px(4.)));
                    }
                    let inset = if *held { 3. } else { 0. };
                    let at = place.origin + point(px(inset), px(0.));
                    line.paint(at, px(14.), TextAlign::Left, None, w, cx).ok();
                }
            });
        },
    )
}

fn name_places(
    grips: &[(Pos, Size<Pixels>, bool)],
    mut taken: Vec<Rect>,
    within: Rect,
) -> Vec<(usize, Rect)> {
    let mut placed = Vec::new();
    let mut rest = Vec::new();
    let mut indices = Vec::new();
    for (index, &(at, name, held)) in grips.iter().enumerate() {
        if held {
            let options = beside(at, name);
            let place = options
                .into_iter()
                .find(|&b| fits(b, within))
                .unwrap_or_else(|| {
                    let right = options[0];
                    let x = right.left().clamp(
                        within.left(),
                        (within.right() - name.width).max(within.left()),
                    );
                    let y = right.top().clamp(
                        within.top(),
                        (within.bottom() - name.height).max(within.top()),
                    );
                    Rect::new(point(x, y), name)
                });
            taken.push(place);
            taken.push(target(at));
            placed.push((index, place));
        } else {
            rest.push((at, name));
            indices.push(index);
        }
    }
    placed.extend(
        indices
            .into_iter()
            .zip(tags(&rest, &taken, within))
            .filter_map(|(i, b)| b.map(|b| (i, b))),
    );
    placed
}

fn target(at: Pos) -> Rect {
    Rect::centered_at(at, size(px(16.), px(16.)))
}

fn beside(at: Pos, name: Size<Pixels>) -> [Rect; 4] {
    let away = px(14.); // Half the grip and six points of space.
    let x = at.x - name.width * 0.5;
    let y = at.y - name.height * 0.5;
    [
        point(at.x + away, y),
        point(at.x - away - name.width, y),
        point(x, at.y - away - name.height),
        point(x, at.y + away),
    ]
    .map(|origin| Rect::new(origin, name))
}

fn fits(b: Rect, within: Rect) -> bool {
    b.left() >= within.left()
        && b.right() <= within.right()
        && b.top() >= within.top()
        && b.bottom() <= within.bottom()
}

/// Where the names of the grips have room. Each grip takes 16 × 16 around its place.
/// Names fit inside `within` and clear the grips, earlier names and anything in `taken`.
/// A name that has no room is only shown in the tip.
pub(in crate::effect_panel) fn tags(
    grips: &[(Pos, Size<Pixels>)],
    taken: &[Rect],
    within: Rect,
) -> Vec<Option<Rect>> {
    // Even a grip later in the list needs its whole target free.
    let mut occupied = taken.to_vec();
    occupied.extend(grips.iter().map(|&(at, _)| target(at)));
    grips
        .iter()
        .map(|&(at, name)| {
            let place = beside(at, name)
                .into_iter()
                .find(|&b| fits(b, within) && occupied.iter().all(|other| !b.intersects(other)));
            if let Some(b) = place {
                occupied.push(b);
            }
            place
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn a_name_tries_right_left_above_and_below_in_order() {
        let grip = (point(px(50.), px(50.)), size(px(20.), px(10.)));
        // Right and bottom can meet the edge of the picture.
        let within = rect(0., 0., 84., 74.);
        let places = [
            rect(64., 45., 20., 10.),
            rect(16., 45., 20., 10.),
            rect(40., 26., 20., 10.),
            rect(40., 64., 20., 10.),
        ];
        for (n, place) in places.into_iter().enumerate() {
            assert_eq!(tags(&[grip], &places[..n], within), [Some(place)]);
        }
        assert_eq!(tags(&[grip], &places, within), [None]);
        assert_eq!(
            tags(&[grip], &[], rect(0., 0., 83., 74.)),
            [Some(places[1])],
        );
    }

    #[test]
    fn a_name_leaves_room_for_a_later_grip() {
        let name = size(px(20.), px(10.));
        let grips = [
            (point(px(50.), px(50.)), name),
            (point(px(72.), px(50.)), name),
        ];
        assert_eq!(
            tags(&grips, &[], rect(0., 0., 120., 100.)),
            [
                Some(rect(16., 45., 20., 10.)),
                Some(rect(86., 45., 20., 10.))
            ],
        );
    }

    #[test]
    fn the_held_name_gets_its_first_place_even_without_room() {
        let within = rect(0., 0., 100., 100.);
        let name = size(px(20.), px(14.));
        let grips = [
            (point(px(20.), px(30.)), name, false),
            (point(px(50.), px(50.)), name, true),
        ];
        assert_eq!(
            name_places(&grips, vec![within], within),
            [(1, rect(64., 43., 20., 14.))],
        );
    }

    #[test]
    fn the_first_name_gets_a_place_both_could_use() {
        let name = size(px(20.), px(12.));
        let a = (point(px(50.), px(50.)), name);
        let b = (point(px(50.), px(60.)), name);
        let within = rect(0., 0., 100., 100.);
        assert_eq!(
            tags(&[a, b], &[], within),
            [
                Some(rect(64., 44., 20., 12.)),
                Some(rect(16., 54., 20., 12.))
            ],
        );
        assert_eq!(
            tags(&[b, a], &[], within),
            [
                Some(rect(64., 54., 20., 12.)),
                Some(rect(16., 44., 20., 12.))
            ],
        );
    }
}
