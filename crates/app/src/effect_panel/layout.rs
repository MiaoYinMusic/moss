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
                .child(params.row(area(12., 213., 342., 29.), &[4, 5])),
            Face::Fx(Effect::Limiter) => body
                .child(params.row(area(12., 188., 392., 84.), &[0, 1, 2]))
                .child(area(266., 275., 138., 26.).child(params.control(3, false))),
            Face::Fx(Effect::Compressor) => body
                .child(params.row(area(276., 46., 452., 90.), &[0, 1, 2, 6, 8]))
                .child(params.row(area(276., 141., 452., 90.), &[3, 4, 11, 12]))
                .child(params.row(area(276., 238., 452., 35.), &[5, 7]))
                .child(params.row(area(276., 280., 452., 52.), &[10, 20]))
                .child(params.row(area(12., 342., 716., 86.), &[21, 22, 23])),
            Face::Fx(Effect::Gate) => body
                .child(params.row(area(12., 190., 496., 78.), &[0, 1, 5]))
                .child(params.row(area(12., 272., 496., 78.), &[2, 3, 4]))
                .child(params.row(area(12., 354., 496., 78.), &[21, 22, 23])),
            Face::Fx(Effect::Reverb) => body
                .child(self.picture(cx, area(12., 46., 498., 76.)))
                .child(area(518., 46., 138., 76.).child(params.control(0, false)))
                .child(params.card(area(12., 130., 318., 111.), t!("Space"), &[1, 2, 3]))
                .child(params.card(area(338., 130., 318., 111.), t!("Tone"), &[4, 5, 6]))
                .child(params.card(area(12., 249., 318., 111.), t!("Texture"), &[7, 8, 9]))
                .child(params.card(area(338., 249., 318., 111.), t!("Mix"), &[10, 11])),
            Face::Fx(Effect::Delay) => body
                .child(self.picture(cx, area(12., 46., 876., 58.)))
                .child(params.card(area(12., 112., 314., 111.), t!("Timing"), &[2, 18, 5]))
                .child(params.row(area(334., 112., 554., 51.), &[0, 1, 16, 17]))
                .child(params.row(area(334., 172., 554., 51.), &[12, 9, 4, 22]))
                .child(params.card(area(12., 231., 314., 111.), t!("Tone"), &[6, 7, 13]))
                .child(params.card(area(334., 231., 314., 111.), t!("Movement"), &[8, 14, 15]))
                .child(params.card(area(656., 231., 232., 111.), t!("Ducking"), &[23, 24]))
                .child(params.card(area(12., 350., 876., 111.), t!("Mix"), &[21, 3, 20, 10, 11])),
            Face::Fx(Effect::Eq) => body,
        }
    }

    fn picture(&self, cx: &App, frame: Div) -> Div {
        let values = self.parameters.read(cx).values().clone();
        let delay = self.data.effect == Face::Fx(Effect::Delay);
        let tempo = self.tempo;
        frame.bg(theme::lcd()).rounded(px(6.)).child(
            canvas(
                |_, _, _| (),
                move |b, _, w, cx| {
                    if delay {
                        echoes(b, &values, tempo, w, cx);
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

fn echoes(b: Rect, v: &BTreeMap<u16, f64>, tempo: f64, w: &mut Window, cx: &mut App) {
    let value = |id| v.get(&id).copied().unwrap_or_default();
    let is_synced = value(0) > 0.;
    let times = moss_effects::delay_times(&value, tempo);
    // Synced echoes are drawn in beats.
    let unit = if is_synced { 60_000. / tempo } else { 1. };
    let longest = times[0].max(times[1]) / unit;
    let span = if is_synced {
        2f64.powf((longest * 5.).max(1.).log2().ceil())
    } else {
        (longest * 5. / 250.).ceil() * 250.
    };
    let left = b.left() + px(28.);
    let right = b.right() - px(75.);
    let base = |side: usize| b.top() + px(24. + side as f32 * 25.);
    let color = |side| {
        if side == 0 {
            theme::mute()
        } else {
            theme::accent()
        }
    };
    for (side, name) in ["L", "R"].into_iter().enumerate() {
        let (base, color) = (base(side), color(side));
        label(w, cx, name.into(), b.left() + px(9.), base - px(9.), color);
        paint::horizontal(w, left, right, base, theme::lit());
        let dry = px(18. * value(10) as f32 / 100.);
        vertical(w, left, base - dry, base, theme::text_dim());
    }
    for echo in moss_effects::delay_echoes(&value, tempo) {
        let at = echo.ms / unit;
        if at > span {
            break;
        }
        let x = left + (right - left) * (at / span) as f32;
        let level = 10f64.powf(echo.gain_db / 20.).min(1.);
        let height = px(19. * level.sqrt() as f32);
        let corner = point(x, base(echo.side) - height);
        rect(w, Rect::new(corner, size(px(3.), height)), color(echo.side));
    }
    let span = if is_synced {
        t!("{span} beats", span)
    } else {
        t!("{span} ms", span)
    };
    label(w, cx, span, right + px(9.), b.center().y, theme::text_dim());
}
