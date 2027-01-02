//! How many notes sound, and how they follow each other.

use super::*;
use crate::effect_panel::parts::notes::Keys;
use crate::widgets::editor_paint::rect;

impl Panel {
    pub(super) fn voices(&self, body: Div, params: &Parameters) -> Div {
        let title = area(12., 10., 200., 24.).flex().items_center();
        let voices = card(WHOLE, t!("Voices"))
            .child(title.child(heading(t!("Voices"))))
            .child(face::row(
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
        let held = self.view.map_or(0, |view| view.keys);
        let keys = Keys {
            from: 0,
            count: 128,
        };
        let b = b.inset(px(8.));
        for sharps in [false, true] {
            for (key, sharp, place) in keys.places(b).filter(|&(_, sharp, _)| sharp == sharps) {
                let color = match (held >> key & 1 == 1, sharp) {
                    (true, _) => theme::accent(),
                    (false, true) => theme::lcd(),
                    (false, false) => theme::text_dim(),
                };
                rect(w, place, color);
            }
        }
    }
}
