//! How many notes sound, and how they follow each other.

use super::*;

impl Panel {
    pub(super) fn voices(&self, body: Div, params: &Parameters) -> Div {
        let title = area(12., 10., 200., 24.).flex().items_center();
        let voices = card(12., 206., 1040., 334., t!("Voices"))
            .child(title.child(heading(t!("Voices"))))
            .child(area(12., 46., 1016., 132.).rounded(px(6.)).bg(theme::lcd()))
            .child(row(
                params,
                area(12., 204., 1016., 110.),
                &[4002, 4001, 4003, 4004, 4005, 4006],
            ));
        body.child(voices)
    }
}
