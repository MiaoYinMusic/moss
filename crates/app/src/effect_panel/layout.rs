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
                .child(self.picture(cx, area(12., 46., 728., 60.)))
                .child(area(748., 46., 140., 60.).child(params.control(0, false)))
                .child(params.card(area(12., 114., 434., 111.), t!("Space"), &[1, 2, 12]))
                .child(params.card(area(454., 114., 434., 111.), t!("Timing"), &[3, 16, 17]))
                .child(params.card(
                    area(12., 233., 876., 111.),
                    t!("Tone"),
                    &[13, 14, 4, 15, 5, 6],
                ))
                .child(params.card(area(12., 352., 382., 111.), t!("Texture"), &[7, 8, 9, 21]))
                .child(params.card(area(402., 352., 191., 111.), t!("Ducking"), &[18, 19]))
                .child(params.card(area(601., 352., 287., 111.), t!("Mix"), &[20, 10, 11])),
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
        let tempo = self.tempo;
        frame.bg(theme::lcd()).rounded(px(6.)).child(
            canvas(
                |_, _, _| (),
                move |b, _, w, cx| {
                    if delay {
                        echoes(b, &values, w, cx);
                    } else {
                        tail(b, &values, tempo, w, cx);
                    }
                },
            )
            .size_full(),
        )
    }
}

fn tail(b: Rect, v: &BTreeMap<u16, f64>, tempo: f64, w: &mut Window, cx: &mut App) {
    let value = |id| v.get(&id).copied().unwrap_or_default();
    let echoes = moss_effects::reverb_echoes(&value, tempo);
    let decay = |hertz| moss_effects::reverb_decay(&value, hertz);
    let (pre, from) = (echoes.pre_ms * 0.001, echoes.tail_from_ms * 0.001);
    let middle = decay(1000.);
    let span = (from + middle).ceil();
    let x = |time: f64| b.left() + px(10.) + (b.size.width - px(20.)) * (time / span) as f32;
    let base = b.bottom() - px(18.);
    let height = px(36.);
    let wet = value(11) * 0.01;
    // 60 dB from the top to the bottom.
    let tall = |db: f64| height * (1. + (db + 20. * wet.log10()) / 60.).clamp(0., 1.) as f32;
    vertical(
        w,
        x(0.),
        base - height * (value(10) as f32 / 100.),
        base,
        theme::text_dim(),
    );
    for i in 0..240 {
        let time = i as f64 / 240. * middle;
        let scatter = 0.45 + 0.55 * ((i * 31 % 79) as f32 / 79.);
        let height = tall(echoes.late_db - 60. * time / middle) * scatter;
        let at = x(from + time);
        vertical(w, at, base - height, base, theme::mute().opacity(0.55));
    }
    // Lows and highs, that last longer or shorter.
    for (hertz, color) in [(100., theme::cycle()), (8000., theme::accent())] {
        let last = decay(hertz).min(span - from);
        let line = [0., last].map(|time| {
            let db = echoes.late_db - 60. * time / decay(hertz);
            point(x(from + time), base - tall(db))
        });
        paint::path(w, line, 1.2, color);
    }
    for (time, gain) in echoes.first.into_iter().flatten() {
        if gain != 0. {
            let height = tall(echoes.early_db + 20. * gain.abs().log10());
            vertical(w, x(time * 0.001), base - height, base, theme::text());
        }
    }
    vertical(w, x(pre), base - px(3.), base, theme::text_dim());
    paint::horizontal(w, x(0.), x(span), base, theme::lit());
    for i in 0..=4 {
        let t = span * i as f64 / 4.;
        label(
            w,
            cx,
            format!("{t} s"),
            x(t) - px(if i == 4 { 22. } else { 0. }),
            base + px(9.),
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
