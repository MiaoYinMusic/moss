//! Places for names beside the grips of a picture.

use crate::effect_panel::{Pos, Rect};
use gpui::{Pixels, Size, point, px, size};

/// Where the names of the grips have room. Each grip takes 16 × 16 around its place.
/// Names fit inside `within` and clear the grips, earlier names and anything in `taken`.
/// A name that has no room is only shown in the tip.
#[allow(dead_code)] // The example window will place these names.
pub(in crate::effect_panel) fn tags(
    grips: &[(Pos, Size<Pixels>)],
    taken: &[Rect],
    within: Rect,
) -> Vec<Option<Rect>> {
    // Even a grip later in the list needs its whole target free.
    let mut occupied = taken.to_vec();
    occupied.extend(
        grips
            .iter()
            .map(|&(at, _)| Rect::centered_at(at, size(px(16.), px(16.)))),
    );
    let away = px(14.); // Half the grip and six points of space.
    grips
        .iter()
        .map(|&(at, name)| {
            let x = at.x - name.width * 0.5;
            let y = at.y - name.height * 0.5;
            let places = [
                point(at.x + away, y),
                point(at.x - away - name.width, y),
                point(x, at.y - away - name.height),
                point(x, at.y + away),
            ];
            let place = places
                .into_iter()
                .map(|origin| Rect::new(origin, name))
                .find(|b| {
                    b.left() >= within.left()
                        && b.right() <= within.right()
                        && b.top() >= within.top()
                        && b.bottom() <= within.bottom()
                        && occupied.iter().all(|other| !b.intersects(other))
                });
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
