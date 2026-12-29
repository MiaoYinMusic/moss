//! Arrange controls and draw effect diagrams.

use super::*;
use crate::widgets::editor_paint::{label, rect, vertical};

impl Panel {
    pub(super) fn groups(&self, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        let body = div().absolute().inset_0();
        match self.data.effect {
            Face::Midi(fx) => self.midi(fx, cx),
            Face::Instrument(kind) => self.instrument(kind, cx),
            Face::Fx(Effect::Gain) => body
                .child(params.row(area(12., 87., 342., 87.), &[0, 1, 2]))
                .child(params.row(area(12., 179., 342., 29.), &[3, 6]))
                .child(params.row(area(12., 213., 342., 29.), &[4, 5]))
                .child(params.row(area(12., 247., 342., 87.), &[8, 9, 10]))
                .child(params.row(area(12., 339., 342., 48.), &[7, 11])),
            Face::Fx(Effect::Limiter) => body
                .child(params.row(area(12., 188., 392., 84.), &[0, 1, 2]))
                .child(params.row(area(12., 276., 392., 48.), &[3, 28, 26])),
            Face::Fx(Effect::Compressor) => body
                .child(params.row(area(276., 46., 452., 90.), &[0, 1, 2, 6, 8]))
                .child(params.row(area(276., 141., 452., 90.), &[3, 25, 4, 24, 11, 12]))
                .child(params.row(area(276., 238., 452., 35.), &[5, 7, 28]))
                .child(params.row(area(276., 280., 452., 52.), &[10, 20, 26]))
                .child(params.row(area(12., 342., 716., 86.), &[21, 22, 23])),
            Face::Fx(Effect::Gate) => body
                .child(params.row(area(12., 190., 496., 78.), &[0, 1, 5]))
                .child(params.row(area(12., 272., 496., 78.), &[2, 3, 4, 24, 26]))
                .child(params.row(area(12., 354., 496., 78.), &[12, 21, 22, 23])),
            Face::Fx(Effect::Reverb) => body
                .child(self.picture(cx, area(12., 46., 498., 76.)))
                .child(area(518., 46., 138., 76.).child(params.control(0, false)))
                .child(params.card(area(12., 130., 318., 111.), t!("Space"), &[1, 2, 3]))
                .child(params.card(area(338., 130., 318., 111.), t!("Tone"), &[4, 5, 6]))
                .child(params.card(area(12., 249., 318., 111.), t!("Texture"), &[7, 8, 9]))
                .child(params.card(area(338., 249., 318., 111.), t!("Mix"), &[10, 11])),
            Face::Fx(Effect::Delay) => body
                .child(self.picture(cx, area(12., 46., 644., 58.)))
                .child(params.card(area(12., 112., 314., 111.), t!("Timing"), &[2, 3, 5]))
                .child(params.card(area(12., 231., 314., 111.), t!("Tone"), &[6, 7, 8]))
                .child(params.row(area(334., 112., 322., 51.), &[0, 1]))
                .child(params.row(area(334., 172., 322., 51.), &[4, 9]))
                .child(params.card(area(334., 231., 322., 111.), t!("Mix"), &[10, 11])),
            Face::Fx(Effect::Eq) => body,
        }
    }

    fn picture(&self, cx: &App, frame: Div) -> Div {
        let values = self.parameters.read(cx).values().clone();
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
    let span = if synced {
        t!("{span} beats", span)
    } else {
        t!("{span} ms", span)
    };
    label(w, cx, span, right + px(9.), b.center().y, theme::text_dim());
}
