//! The light behind the one of some buttons that is open. It slides to the next one.

use super::*;
use gpui::rgb;
use parts::pages::name_color;
use std::{cell::RefCell, rc::Rc};
use widgets::{glide, light_at, mix};

/// Of a row of buttons, for the picture that is drawn now.
pub(in crate::effect_panel) struct Light {
    /// How much of the light each one has.
    parts: Vec<f32>,
    places: Rc<RefCell<Vec<Rect>>>,
    /// Whether the Synth is on. Else the light is grey.
    on: bool,
    /// With Reduce Motion, each has a light of its own, which comes or goes where it is.
    fades: bool,
}

impl Light {
    /// `id` stays the same, and `lit` is the place of the one that is open, if there is one.
    pub fn new(
        id: &'static str,
        count: usize,
        lit: Option<usize>,
        on: bool,
        w: &mut Window,
        cx: &mut App,
    ) -> Self {
        let parts = (0..count).map(|n| glide((id, n), lit == Some(n), w, cx));
        Self {
            parts: parts.collect(),
            places: Rc::new(RefCell::new(vec![Rect::default(); count])),
            on,
            fades: cx.reduce_motion(),
        }
    }

    /// Of the words on the button at this place.
    pub fn ink(&self, n: usize) -> Hsla {
        let [dark, lit] = [false, true].map(|is_open| name_color(is_open, self.on));
        mix(dark, lit, self.parts[n]).into()
    }

    /// The button at this place, which knows where it is. Its face is in [`Self::behind`].
    pub fn button(&self, n: usize) -> Div {
        let places = self.places.clone();
        let note = move |b, _: &mut Window, _: &mut App| places.borrow_mut()[n] = b;
        let note = canvas(note, |_, (), _, _| ()).absolute().inset_0();
        let button = look::raised(centered())
            .relative()
            .rounded(px(5.))
            .cursor_pointer();
        button.text_color(self.ink(n)).child(note)
    }

    /// Where the light was drawn last.
    #[cfg(test)]
    pub fn at(&self) -> Rect {
        light_at(&self.places.borrow(), &self.parts).unwrap().0
    }

    /// The faces of all of them and the light. The words come above.
    pub fn behind(&self) -> gpui::Canvas<()> {
        let (parts, places, fades) = (self.parts.clone(), self.places.clone(), self.fades);
        let (dark, lit) = (theme::control(), Hsla::from(rgb(look::lit_field(self.on))));
        let paint = move |_, (), w: &mut Window, _: &mut App| {
            let places = places.borrow();
            let mut face = |b: Rect, color: Hsla| {
                w.paint_quad(gpui::fill(b, color).corner_radii(px(5.)));
            };
            for (b, part) in places.iter().zip(&parts) {
                let part = if fades { *part } else { 0. };
                face(*b, mix(dark, lit, part).into());
            }
            if let Some((light, part)) = light_at(&places, &parts).filter(|_| !fades) {
                face(light, lit.opacity(part));
            }
        };
        canvas(|_, _, _| (), paint).absolute().inset_0()
    }
}
