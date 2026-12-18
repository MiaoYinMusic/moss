//! Arrange controls and draw effect diagrams.

use super::*;
use crate::widgets::editor_paint::{label, rect, vertical};

impl Panel {
    pub(super) fn row(&self, frame: Div, ids: &[u16], cx: &Context<Self>) -> Div {
        frame.flex().gap(px(5.)).children(ids.iter().map(|&id| {
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(self.control(id, false, cx))
        }))
    }

    pub(super) fn group(
        &self,
        frame: Div,
        name: &'static str,
        ids: &[u16],
        cx: &Context<Self>,
    ) -> Div {
        // Reverb and Delay currently leave the parameter group empty.
        let title = self
            .data
            .effect
            .parameter(ids[0])
            .map(|p| p.group)
            .filter(|s| !s.is_empty())
            .unwrap_or(name);
        frame
            .bg(theme::card())
            .rounded(px(7.))
            .p(px(5.))
            .flex()
            .flex_col()
            .child(
                div()
                    .pl(px(7.))
                    .text_size(px(11.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .line_height(px(17.))
                    .text_color(theme::text_dim())
                    .child(title),
            )
            .child(self.row(div().w_full().flex_1(), ids, cx))
    }

    pub(super) fn groups(&self, cx: &Context<Self>) -> Div {
        let body = div().absolute().inset_0();
        match self.data.effect {
            Face::Midi(fx) => self.midi(fx, cx),
            Face::Instrument(kind) => self.instrument(kind, cx),
            Face::Fx(Effect::Gain) => body
                .child(self.row(area(12., 87., 342., 87.), &[0, 1, 2], cx))
                .child(self.row(area(12., 179., 342., 29.), &[3, 6], cx))
                .child(self.row(area(12., 213., 342., 29.), &[4, 5], cx)),
            Face::Fx(Effect::Limiter) => body
                .child(self.row(area(12., 188., 392., 84.), &[0, 1, 2], cx))
                .child(area(266., 275., 138., 26.).child(self.control(3, false, cx))),
            Face::Fx(Effect::Compressor) => body
                .child(self.row(area(276., 46., 452., 90.), &[0, 1, 2, 6, 8], cx))
                .child(self.row(area(276., 141., 452., 90.), &[3, 4, 11, 12], cx))
                .child(self.row(area(276., 238., 452., 35.), &[5, 7], cx))
                .child(self.row(area(276., 280., 452., 52.), &[10, 20], cx))
                .child(self.row(area(12., 342., 716., 86.), &[21, 22, 23], cx)),
            Face::Fx(Effect::Gate) => body
                .child(self.row(area(12., 190., 496., 78.), &[0, 1, 5], cx))
                .child(self.row(area(12., 272., 496., 78.), &[2, 3, 4], cx))
                .child(self.row(area(12., 354., 496., 78.), &[21, 22, 23], cx)),
            Face::Fx(Effect::Reverb) => body
                .child(self.picture(area(12., 46., 498., 76.)))
                .child(area(518., 46., 138., 76.).child(self.control(0, false, cx)))
                .child(self.group(area(12., 130., 318., 111.), "Space", &[1, 2, 3], cx))
                .child(self.group(area(338., 130., 318., 111.), "Tone", &[4, 5, 6], cx))
                .child(self.group(area(12., 249., 318., 111.), "Texture", &[7, 8, 9], cx))
                .child(self.group(area(338., 249., 318., 111.), "Mix", &[10, 11], cx)),
            Face::Fx(Effect::Delay) => body
                .child(self.picture(area(12., 46., 644., 58.)))
                .child(self.group(area(12., 112., 314., 111.), "Timing", &[2, 3, 5], cx))
                .child(self.group(area(12., 231., 314., 111.), "Tone", &[6, 7, 8], cx))
                .child(self.row(area(334., 112., 322., 51.), &[0, 1], cx))
                .child(self.row(area(334., 172., 322., 51.), &[4, 9], cx))
                .child(self.group(area(334., 231., 322., 111.), "Mix", &[10, 11], cx)),
            Face::Fx(Effect::Eq) => body,
        }
    }

    fn picture(&self, frame: Div) -> Div {
        let values = self.data.values.clone();
        let delay = self.data.effect == Face::Fx(Effect::Delay);
        frame.bg(theme::lcd()).rounded(px(6.)).child(
            canvas(
                |_, _, _| (),
                move |b, _, w, cx| {
                    if delay {
                        echoes(b, &values, w, cx);
                    } else {
                        tail(b, &values, w, cx);
                    }
                },
            )
            .size_full(),
        )
    }
}

fn tail(b: Rect, v: &BTreeMap<u16, f64>, w: &mut Window, cx: &mut App) {
    let pre = v[&3] * 0.001;
    let decay = v[&2];
    let span = (pre + decay).ceil();
    let x = |time: f64| b.left() + px(10.) + (b.size.width - px(20.)) * (time / span) as f32;
    let base = b.bottom() - px(20.);
    let height = px(45.);
    let wet = (v[&11] * 0.01).sqrt() as f32;
    let envelope = |t: f64| {
        point(
            x(pre + t),
            base - height * (wet * 0.001f32.powf((t / decay) as f32)),
        )
    };
    vertical(
        w,
        x(0.),
        base - height * (v[&10] as f32 / 100.),
        base,
        theme::text_dim(),
    );
    for i in 0..180 {
        let p = envelope(i as f64 / 180. * decay);
        let scatter = 0.45 + 0.55 * ((i * 31 % 79) as f32 / 79.);
        vertical(
            w,
            p.x,
            base - (base - p.y) * scatter,
            base,
            theme::mute().opacity(0.55),
        );
    }
    paint::path(
        w,
        (0..=240).map(|i| envelope(i as f64 / 240. * decay)),
        1.6,
        theme::mute(),
    );
    paint::horizontal(w, x(0.), x(span), base, theme::lit());
    for i in 0..=4 {
        let t = span * i as f64 / 4.;
        label(
            w,
            cx,
            format!("{t} s"),
            x(t) - px(if i == 4 { 22. } else { 0. }),
            base + px(10.),
            theme::text_dim(),
        );
    }
}

fn echoes(b: Rect, v: &BTreeMap<u16, f64>, w: &mut Window, cx: &mut App) {
    // A synced delay is drawn in beats, so no tempo estimate is needed.
    let synced = v[&0] > 0.;
    let note = v[&1] as usize;
    let time = if synced {
        (1 << (note / 3)) as f64 / 16. * [2. / 3., 1., 1.5][note % 3]
    } else {
        v[&2]
    };
    let span = if synced {
        2f64.powf((time * 5.).max(1.).log2().ceil())
    } else {
        (time * 5. / 250.).ceil() * 250.
    };
    let offset = v[&5] / 100.;
    let steps = [time * (1. - offset.max(0.)), time * (1. + offset.min(0.))];
    let ping = v[&4] != 0.;
    let left = b.left() + px(28.);
    let right = b.right() - px(75.);
    let x = |t: f64| left + (right - left) * (t / span) as f32;
    for (channel, name) in ["L", "R"].into_iter().enumerate() {
        let base = b.top() + px(24. + channel as f32 * 25.);
        let color = if channel == 0 {
            theme::mute()
        } else {
            theme::accent()
        };
        label(w, cx, name.into(), b.left() + px(9.), base - px(9.), color);
        paint::horizontal(w, left, right, base, theme::lit());
        vertical(
            w,
            left,
            base - px(18. * v[&10] as f32 / 100.),
            base,
            theme::text_dim(),
        );
        let mut t = 0.;
        let mut level = v[&11] / 100.;
        for i in 0..96 {
            let side = if ping { i % 2 } else { channel };
            t += steps[side];
            if t > span || level < 0.001 {
                break;
            }
            if side == channel {
                let h = px(19. * level.min(1.).sqrt() as f32);
                rect(w, Rect::new(point(x(t), base - h), size(px(3.), h)), color);
            }
            level *= v[&3] / 100.;
        }
    }
    let unit = if synced { "beats" } else { "ms" };
    label(
        w,
        cx,
        format!("{span} {unit}"),
        right + px(9.),
        b.center().y,
        theme::text_dim(),
    );
}
