//! The three envelopes and four LFOs: a tile for each, and the large picture of one.

use super::*;

/// How many of `SOURCES` have a tile: the envelopes, and then the LFOs.
pub(super) const TILES: usize = 7;
pub(super) const ENVELOPES: usize = 3;

/// The first knob of an envelope or LFO.
pub(super) fn first_id(source: usize) -> u16 {
    match source.checked_sub(ENVELOPES) {
        None => 4300 + 20 * source as u16,
        Some(lfo) => 4400 + 100 * lfo as u16,
    }
}

impl Panel {
    pub(super) fn modulators(&self, body: Div, y: f32, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        body.children((0..TILES).map(|source| {
            let name = SOURCES[source];
            let text = words::text("", name);
            let first = first_id(source);
            let is_synced = source >= ENVELOPES && params.value(first + 2) != 0.;
            // Attack, or how fast it is.
            let speed = match source < ENVELOPES {
                true => said(params, first),
                false => said(params, first + if is_synced { 3 } else { 1 }),
            };
            let lit = self.wave.source() == Some(source);
            let face = div()
                .rounded(px(7.))
                .bg(theme::card())
                .cursor_pointer()
                .border_1()
                .border_color(if lit {
                    source_color(source)
                } else {
                    gpui::transparent_black()
                })
                .child(
                    area(9., 7., 124., 16.)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(heading(text))
                        .child(div().text_color(theme::text_dim()).child(speed)),
                );
            let tile = self.opens(face, name, text, self.wave.with_source(source), cx);
            area(12. + 149.72 * source as f32, y, 141.7, 68.)
                .child(tile.hover(|s| s.bg(theme::raised())))
        }))
    }

    /// The knobs and the picture of an envelope or LFO, in a card so wide.
    pub(super) fn source(
        &self,
        card: Stateful<Div>,
        width: f32,
        source: usize,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let params = self.parameters.read(cx);
        let title = area(12., 10., 200., 24.).flex().items_center();
        let card = card
            .child(title.child(heading(words::text("", SOURCES[source]))))
            .child(
                area(12., 46., width - 24., 178.)
                    .rounded(px(6.))
                    .bg(theme::lcd()),
            );
        let knobs = area(12., 234., width - 24., 90.);
        let first = first_id(source);
        card.child(match source < ENVELOPES {
            true => self.envelope_knobs(params, knobs, first),
            false => self.lfo_knobs(params, knobs, first),
        })
    }
}
