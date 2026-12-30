//! The light behind the one of some buttons that is open. It slides to the next one.

use super::*;
use std::{cell::RefCell, rc::Rc};
use widgets::{glide, mix};

/// Of a row of buttons, for the picture that is drawn now.
pub(in crate::effect_panel) struct Light {
    /// How much of the light each one has.
    parts: Vec<f32>,
    places: Rc<RefCell<Vec<Rect>>>,
    /// With Reduce Motion, each has a light of its own, which comes or goes where it is.
    fades: bool,
}

impl Light {
    /// `id` stays the same, and `lit` is the place of the one that is open, if there is one.
    pub fn new(
        id: &'static str,
        count: usize,
        lit: Option<usize>,
        w: &mut Window,
        cx: &mut App,
    ) -> Self {
        let parts = (0..count).map(|n| glide((id, n), lit == Some(n), w, cx));
        Self {
            parts: parts.collect(),
            places: Rc::new(RefCell::new(vec![Rect::default(); count])),
            fades: cx.reduce_motion(),
        }
    }

    /// Of the words on the button at this place.
    pub fn ink(&self, n: usize) -> Hsla {
        mix(theme::text(), theme::accent(), self.parts[n]).into()
    }

    /// The button at this place, which knows where it is. Its face is in [`Self::behind`].
    pub fn button(&self, n: usize) -> Div {
        let places = self.places.clone();
        let note = move |b, _: &mut Window, _: &mut App| places.borrow_mut()[n] = b;
        let note = canvas(note, |_, (), _, _| ()).absolute().inset_0();
        let button = centered().relative().rounded(px(5.)).cursor_pointer();
        button.text_color(self.ink(n)).child(note)
    }

    /// Where the light was drawn last.
    #[cfg(test)]
    pub fn at(&self) -> Rect {
        light(&self.places.borrow(), &self.parts).unwrap().0
    }

    /// The faces of all of them and the light. The words come above.
    pub fn behind(&self) -> gpui::Canvas<()> {
        let (parts, places, fades) = (self.parts.clone(), self.places.clone(), self.fades);
        let paint = move |_, (), w: &mut Window, _: &mut App| {
            let places = places.borrow();
            let mut face = |b: Rect, color: Hsla| {
                w.paint_quad(gpui::fill(b, color).corner_radii(px(5.)));
            };
            for (b, part) in places.iter().zip(&parts) {
                let part = if fades { *part } else { 0. };
                face(*b, mix(theme::control(), theme::accent_soft(), part).into());
            }
            if let Some((light, part)) = light(&places, &parts).filter(|_| !fades) {
                face(light, theme::accent_soft().opacity(part));
            }
        };
        canvas(|_, _, _| (), paint).absolute().inset_0()
    }
}

/// Where the light is, and how bright. All parts have the same spring, so between two of them it
/// goes straight from one to the other, and it can turn round to a third one. If none of them is
/// open any more, it goes out where it is.
fn light(places: &[Rect], parts: &[f32]) -> Option<(Rect, f32)> {
    let all: f32 = parts.iter().sum();
    let mean = |of: fn(&Rect) -> Pixels| {
        let sum = places.iter().zip(parts).map(|(b, part)| of(b) * *part);
        sum.fold(px(0.), |all, one| all + one) / all
    };
    (all > 0.01).then(|| {
        let (left, right) = (mean(Rect::left), mean(Rect::right));
        let (top, bottom) = (mean(Rect::top), mean(Rect::bottom));
        let place = Rect::from_corners(point(left, top), point(right, bottom));
        (place, all.min(1.))
    })
}
