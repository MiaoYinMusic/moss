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
    pub(super) fn modulators(&self, body: Div, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        body.children((0..TILES).map(|source| {
            let name = SOURCES[source];
            let text = words::text("", name);
            let first = first_id(source);
            let is_synced = source >= ENVELOPES && params.value(first + 2) != 0.;
            // Attack, or how fast it is. A whole word for the A has no room beside “Amp”.
            let attack = t!("A" as attack);
            let speed = match source {
                0 if attack.len() > 1 => said(params, first),
                0..ENVELOPES => format!("{attack} {}", said(params, first)),
                _ => said(params, first + if is_synced { 3 } else { 1 }),
            };
            let lit = self.wave.source() == Some(source);
            let face = div()
                .rounded(px(7.))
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
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .child(self.own_grip(source, cx))
                                .child(heading(text))
                                .children(amp(source)),
                        )
                        .child(div().text_color(theme::text_dim()).child(speed)),
                );
            let tile = self.opens(face, name, text, self.wave.with_source(source), cx);
            placed(self.wave.modulator(source)).child(tile.hover(lit_softly))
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
        let title = area(12., 10., 200., 24.).flex().items_center().gap(px(8.));
        let title = title.child(self.grip("open", source, cx));
        let title = title.child(heading(words::text("", SOURCES[source])));
        let card = card.child(title.children(amp(source)));
        let parts = match source < ENVELOPES {
            true => self.envelope(params, width - 24., source),
            false => self.lfo(params, width - 24., source, cx),
        };
        let refused = self.refused.map(|text| {
            let line = area(24., 50., width - 48., 16.).text_size(px(11.));
            line.text_color(theme::text()).child(text)
        });
        let menu = self.drawing_menu(first_id(source), width, cx);
        card.children(parts).children(refused).children(menu)
    }
}

/// What the first envelope does, whatever else it moves.
fn amp(source: usize) -> Option<Div> {
    let amp = div().text_color(theme::text_dim()).child(t!("Amp"));
    (source == 0).then_some(amp)
}
