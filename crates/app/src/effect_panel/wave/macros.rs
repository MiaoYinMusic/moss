//! The four macros: large knobs that a person gives names to.

use super::*;

impl Panel {
    /// Below the Stage, or small beside it.
    pub(super) fn macros(&self, body: Div, large: bool, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        let (frame, width, ring) = match large {
            true => (card(12., 348., 1040., 148., t!("Macros")), 260., 74.),
            false => (card(352., 44., 700., 112., t!("Macros")), 175., 52.),
        };
        let height = if large { 148. } else { 112. };
        body.child(frame.children((0..4).map(|n| {
            let id = 4010 + n as u16;
            let cell = area(
                width * n as f32 + (width - 120.) * 0.5,
                4.,
                120.,
                height - 8.,
            );
            cell.child(params.dial(id, ring))
        })))
    }
}
