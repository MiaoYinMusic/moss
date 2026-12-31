//! Draw meters and dynamics curves.

use super::*;
use crate::widgets::editor_paint::{label, rect, vertical};

pub(super) use crate::widgets::editor_paint::path;

pub(super) fn horizontal(w: &mut Window, x: Pixels, right: Pixels, y: Pixels, color: Hsla) {
    rect(
        w,
        Rect::new(point(x, w.pixel_snap(y)), size(right - x, px(1.))),
        color,
    );
}

pub(super) fn monitor_area(effect: Face) -> Div {
    match effect {
        Face::Fx(Effect::Gate) => area(12., 46., 496., 138.),
        Face::Fx(Effect::Gain) => area(12., 46., 342., 36.),
        _ => area(12., 46., 392., 138.),
    }
    .rounded(px(6.))
    .bg(theme::lcd())
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Reading {
    input: f32,
    output: f32,
    reduction: f32,
}

pub(super) struct Monitor {
    effect: Face,
    reading: Reading,
}

impl Monitor {
    pub fn new(effect: Face) -> Self {
        Self {
            effect,
            reading: Reading {
                input: -90.,
                output: -90.,
                reduction: 0.,
            },
        }
    }
    pub fn update(&mut self, m: Meters, cx: &mut Context<Self>) {
        let db = |[l, r]: [f32; 2]| (20. * l.max(r).max(0.).log10()).clamp(-90., 24.);
        let mut next = self.reading;
        if self.effect != Face::Fx(Effect::Gain) {
            next.input = db(m.input);
            next.reduction = m.reduction.max(0.);
        }
        next.output = db(m.output);
        if next != self.reading {
            self.reading = next;
            cx.notify();
        }
    }
}

impl Render for Monitor {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let r = self.reading;
        let effect = self.effect;
        canvas(
            |_, _, _| (),
            move |b, _, w, cx| {
                let rows = match effect {
                    Face::Fx(Effect::Gate | Effect::Limiter) => vec![
                        (t!("Input"), r.input, false),
                        (t!("Reduction"), r.reduction, true),
                        (t!("Output"), r.output, false),
                    ],
                    _ => vec![(t!("Output"), r.output, false)],
                };
                let height = if matches!(effect, Face::Fx(Effect::Gate | Effect::Limiter)) {
                    46.
                } else {
                    36.
                };
                let top = b.bottom() - px(height * rows.len() as f32);
                for (index, (name, db, reduction)) in rows.into_iter().enumerate() {
                    let y = top + px(height * (index as f32 + 0.5));
                    let left = b.left() + px(75.);
                    let right = b.right() - px(72.);
                    let fraction = if reduction {
                        db / if effect == Face::Fx(Effect::Gate) {
                            96.
                        } else {
                            24.
                        }
                    } else {
                        1. + db / 60.
                    };
                    let color = if reduction {
                        theme::cycle()
                    } else if db > 0. {
                        theme::alarm()
                    } else {
                        theme::accent()
                    };
                    label(w, cx, name.into(), b.left() + px(10.), y, theme::text());
                    let value = if db <= -90. {
                        "−∞ dB".into()
                    } else {
                        t!("{db} dB", db = format_args!("{db:.1}"))
                    };
                    label(w, cx, value, right + px(10.), y, color);
                    let half = px(if effect == Face::Fx(Effect::Limiter) {
                        9.
                    } else {
                        5.
                    });
                    let bar = |x, end| Rect::from_corners(point(x, y - half), point(end, y + half));
                    rect(w, bar(left, right), theme::control());
                    let length = (right - left) * fraction.clamp(0., 1.);
                    let lit = if reduction {
                        bar(right - length, right)
                    } else {
                        bar(left, left + length)
                    };
                    rect(w, lit, color);
                    for i in 1..10 {
                        vertical(
                            w,
                            left + (right - left) * (i as f32 / 10.),
                            y - half,
                            y + half,
                            theme::lcd().opacity(0.5),
                        );
                    }
                }
            },
        )
        .size_full()
    }
}
