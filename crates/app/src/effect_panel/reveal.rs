//! A panel that is higher than the window scrolls. What the keys have marked has to stay in the
//! picture there, too.

use super::*;
use gpui::{Canvas, ScrollHandle};
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Default)]
pub(super) struct Reveal {
    /// Of the whole panel, below its title.
    pub scroll: ScrollHandle,
    /// What a key has marked, until a picture has it.
    wanted: Rc<RefCell<Option<String>>>,
    /// How high the first line is, if that is a title. It is whole then or not there at all.
    title: Pixels,
}

impl Reveal {
    pub fn below(title: Pixels) -> Self {
        Self {
            title,
            ..Self::default()
        }
    }

    pub fn want(&self, id: Option<String>) {
        *self.wanted.borrow_mut() = id;
    }

    /// Belongs into the element with this id, and is as large as that. If the element is wanted,
    /// the panel scrolls as far as it must.
    pub fn mark(&self, id: &str) -> Option<Canvas<()>> {
        (self.wanted.borrow().as_deref() == Some(id)).then(|| {
            let reveal = self.clone();
            let show = move |b: Rect, (), w: &mut Window, _: &mut App| reveal.show(b, w);
            canvas(|_, _, _| (), show).absolute().inset_0()
        })
    }

    fn show(&self, b: Rect, w: &mut Window) {
        self.want(None);
        let view = self.scroll.bounds();
        let above = (view.top() - b.top()).max(px(0.));
        let below = (b.bottom() - view.bottom()).max(px(0.));
        if self.scroll.max_offset().y > px(0.) && above != below {
            let offset = self.scroll.offset();
            let mut y = offset.y + above - below;
            if y > -self.title && below > px(0.) {
                y = -self.title;
            } else if y >= -self.title {
                y = px(0.);
            }
            self.scroll.set_offset(point(offset.x, y));
            w.on_next_frame(|w, _| w.refresh());
        }
    }
}
