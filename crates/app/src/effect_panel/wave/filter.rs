//! The filter.

use super::stage::{below, curve, dot};
use super::*;
use moss_project_session::wave_synth::filter_response;
use widgets::editor_paint::{rect, vertical};

/// What the picture shows, in decibels.
const LOUD: (f32, f32) = (24., -36.);
/// How far a hand moves up for the whole range of Resonance.
const RESONANCE: f32 = 120.;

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
        let left = card(FILTER[0], group_of(4200))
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
            .child({
                let picture = area(12., 46., RESPONSE.2, RESPONSE.3).cursor_pointer();
                let ways = (Some((4202, RESPONSE.2)), Some((4203, RESONANCE)));
                params.handle(picture, Pull::new("filter-curve".into(), ways.0, ways.1))
            })
            .child(row(
                params,
                area(12., 204., 560., 110.),
                &[4202, 4203, 4204, 4205, 4206],
            ));
        let source = self.wave.source().expect("one is always beside the filter");
        let right = card(FILTER[1], words::text("", SOURCES[source]));
        body.child(left)
            .child(self.source(right, FILTER[1].2, source, cx))
    }
}

impl Live {
    /// How loud each tone comes out of the filter, as it is heard or set. Where a knob for the
    /// cutoff has its places, the picture has the same tones.
    pub(super) fn response(&self, is_heard: bool, b: Rect) -> Vec<Pos> {
        let [cutoff, resonance] = [4202, 4203].map(|id| self.at(id, is_heard));
        let kind = self.set(4201) as usize;
        // The teeth of a comb are narrow.
        let points = (f32::from(b.size.width) / 1.5) as usize;
        let place = |n| {
            let x = n as f32 / points as f32;
            let hertz = parameter(4202).from_unit(x.into());
            let loud = filter_response(kind, cutoff, resonance, hertz) as f32;
            let y = (LOUD.0 - loud) / (LOUD.0 - LOUD.1);
            b.origin + point(b.size.width * x, b.size.height * y.clamp(0.02, 0.98))
        };
        (0..=points).map(place).collect()
    }

    pub(super) fn filter(&mut self, picture: Picture, b: Rect, w: &mut Window) {
        let is_large = picture == Picture::Filter;
        if is_large {
            let line = theme::divider().opacity(0.6);
            for hertz in [50., 100., 200., 500., 1000., 2000., 5000., 10000.] {
                let x = b.left() + b.size.width * parameter(4202).to_unit(hertz) as f32;
                vertical(w, x, b.top(), b.bottom(), line);
            }
            for n in 1..5 {
                let y = b.top() + b.size.height * (n as f32 / 5.);
                rect(
                    w,
                    Rect::new(point(b.left(), y), size(b.size.width, px(1.))),
                    line,
                );
            }
        }
        let knobs = [4200, 4201, 4202, 4203];
        let set: Vec<_> = knobs.iter().map(|id| self.set(*id)).collect();
        let heard: Vec<_> = knobs.iter().map(|id| self.heard(*id)).collect();
        let differs = set != heard;
        self.keep((picture, true), b, heard, w, |live| {
            let line = live.response(true, b);
            let color = match live.is_on(4200) {
                true => theme::accent(),
                false => theme::text_dim(),
            };
            let shade = gpui::linear_gradient(
                180.,
                gpui::linear_color_stop(color.opacity(0.34), 0.),
                gpui::linear_color_stop(color.opacity(0.04), 1.),
            );
            let shade = below(&line, b.bottom(), shade);
            let line = curve(&line, if is_large { 2.2 } else { 1.5 }, color);
            shade.into_iter().chain(line).collect()
        });
        if differs {
            self.keep((picture, false), b, set, w, |live| {
                let line = live.response(false, b);
                let line = curve(&line, 1.4, theme::text().opacity(0.55));
                line.into_iter().collect()
            });
        }
        if is_large {
            // What a hand turns, and so it stays where it is set.
            let line = self.response(false, b);
            let place = parameter(4202).to_unit(self.set(4202)) as f32;
            let at = line[(place * (line.len() - 1) as f32) as usize];
            dot(w, at, 5., theme::text());
        }
    }

    /// Below the curves: the cutoff that is set, and the one that is heard.
    pub(super) fn cutoffs(&self) -> Div {
        const WIDTH: f32 = 72.;
        let knob = parameter(4202);
        let [set, heard] = [false, true].map(|is_heard| {
            let value = self.at(4202, is_heard);
            let middle = RESPONSE.2 * knob.to_unit(value) as f32;
            let left = (middle - WIDTH * 0.5).clamp(4., RESPONSE.2 - WIDTH - 4.);
            (left, value_of(knob, value))
        });
        let label = |(left, text): (f32, String), color| {
            let label = area(left, 124., WIDTH, 16.)
                .text_center()
                .text_size(px(11.));
            label.text_color(color).child(text)
        };
        let has_room = (set.0 - heard.0).abs() > WIDTH;
        placed(RESPONSE)
            .child(label(heard, theme::accent()))
            .children(has_room.then(|| label(set, theme::text_dim())))
    }
}
