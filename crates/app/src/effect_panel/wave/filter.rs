//! The filter.

use super::*;

impl Panel {
    pub(super) fn filter(&self, body: Div, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        let sources = [4207, 4208, 4209, 4210].map(|id| {
            let chip = button(name_of(parameter(id)), params.value(id) != 0.);
            let chip = chip
                .relative()
                .h(px(24.))
                .px(px(9.))
                .children(params.mark(id));
            params.knob(chip, id)
        });
        let left = card(12., 206., 584., 334., group_of(4200))
            .child(first_line(params, 4200))
            .child(area(112., 10., 120., 24.).child(params.control(4201, true)))
            .child(
                area(252., 10., 320., 24.)
                    .flex()
                    .justify_end()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .mr(px(6.))
                            .text_color(theme::text_dim())
                            .child(t!("Sources")),
                    )
                    .children(sources),
            )
            .child(area(12., 46., 560., 144.).rounded(px(6.)).bg(theme::lcd()))
            .child(row(
                params,
                area(12., 204., 560., 110.),
                &[4202, 4203, 4204, 4205, 4206],
            ));
        let source = self.wave.source().expect("one is always beside the filter");
        let right = card(604., 206., 448., 334., words::text("", SOURCES[source]));
        body.child(left).child(self.source(right, 448., source, cx))
    }
}
