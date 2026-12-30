//! How many notes sound, and how they follow each other.

use super::*;
use crate::widgets::editor_paint::rect;

impl Panel {
    pub(super) fn voices(&self, body: Div, params: &Parameters) -> Div {
        let title = area(12., 10., 200., 24.).flex().items_center();
        let voices = card(WHOLE, t!("Voices"))
            .child(title.child(heading(t!("Voices"))))
            .child(row(
                params,
                area(12., 204., 1016., 110.),
                &[4002, 4001, 4003, 4004, 4005, 4006],
            ));
        body.child(voices)
    }
}

impl Live {
    /// A keyboard with the keys that sound.
    pub(super) fn keys(&self, b: Rect, w: &mut Window) {
        const WHITE: usize = 75;
        let held = self.view.map_or(0, |view| view.keys);
        let is_black = |key: usize| [1, 3, 6, 8, 10].contains(&(key % 12));
        let wide = (b.size.width - px(16.)) / WHITE as f32;
        // The white keys first, because the black ones lie on them.
        for black in [false, true] {
            let mut whites = 0;
            for key in 0..128 {
                let left = b.left() + px(8.) + wide * whites as f32;
                whites += usize::from(!is_black(key));
                if is_black(key) != black {
                    continue;
                }
                let color = match (held >> key & 1 == 1, black) {
                    (true, _) => theme::accent(),
                    (false, true) => theme::lcd(),
                    (false, false) => theme::text_dim(),
                };
                let (x, width, height) = match black {
                    true => (left - wide * 0.3, wide * 0.6, 0.58),
                    false => (left, wide - px(1.), 1.),
                };
                let tall = (b.size.height - px(16.)) * height;
                let at = point(x, b.top() + px(8.));
                rect(w, Rect::new(at, size(width, tall)), color);
            }
        }
    }
}
