use super::*;
use crate::editor_paint::{label, rect, vertical};
use gpui::{PathBuilder, WindowAppearance, fill, rgb};
use moss_effects::compressor_curve;

#[derive(Clone, Copy)]
pub(super) struct Colors {
    pub panel: Hsla,
    pub card: Hsla,
    pub text: Hsla,
    pub dim: Hsla,
    pub control: Hsla,
    pub hover: Hsla,
    pub accent: Hsla,
    pub active: Hsla,
    pub edge: Hsla,
    pub automation: Hsla,
}

impl Colors {
    pub fn dark() -> Self {
        Self {
            panel: theme::panel(),
            card: theme::card(),
            text: theme::text(),
            dim: theme::text_dim(),
            control: theme::control(),
            hover: theme::control_hover(),
            accent: theme::accent(),
            active: theme::accent_soft(),
            edge: theme::outline(),
            automation: theme::cycle(),
        }
    }

    // The plots keep a dark ground in both appearances so track colours
    // and the meter scale have the same contrast.
    pub fn new(w: &Window) -> Self {
        if matches!(
            w.appearance(),
            WindowAppearance::Light | WindowAppearance::VibrantLight
        ) {
            Self {
                panel: rgb(0xe1e4e5).into(),
                card: rgb(0xeff1f2).into(),
                text: theme::lane(),
                dim: rgb(0x51595c).into(),
                control: rgb(0xfafafa).into(),
                hover: rgb(0xc8d0d2).into(),
                accent: rgb(0x397622).into(),
                active: rgb(0xc6e4b3).into(),
                edge: rgb(0xb7bdbf).into(),
                automation: rgb(0xb47500).into(),
            }
        } else {
            Self::dark()
        }
    }
}

pub(super) fn path(w: &mut Window, points: impl IntoIterator<Item = Pos>, width: f32, color: Hsla) {
    let mut points = points.into_iter();
    let Some(start) = points.next() else {
        return;
    };
    let mut line = if width == 0. {
        PathBuilder::fill()
    } else {
        PathBuilder::stroke(px(width))
    };
    line.move_to(start);
    for point in points {
        line.line_to(point);
    }
    if width == 0. {
        line.close();
    }
    if let Ok(path) = line.build() {
        w.paint_path(path, color);
    }
}

pub(super) fn horizontal(w: &mut Window, x: Pixels, right: Pixels, y: Pixels, color: Hsla) {
    rect(
        w,
        Rect::new(point(x, w.pixel_snap(y)), size(right - x, px(1.))),
        color,
    );
}

fn circle(w: &mut Window, at: Pos, r: f32, color: Hsla) {
    let b = Rect::centered_at(at, size(px(r * 2.), px(r * 2.)));
    w.paint_quad(fill(b, color).corner_radii(px(r)));
}

pub(super) fn ring(b: Rect, unit: f32, c: Colors, w: &mut Window) {
    let at = |t: f32, r: f32| {
        let (s, cos) = (std::f32::consts::PI * (0.75 + 1.5 * t)).sin_cos();
        b.center() + point(px(r * cos), px(r * s))
    };
    circle(w, b.center(), 15., c.control);
    for (end, color) in [(1., c.dim.opacity(0.38)), (unit, c.accent)] {
        if end > 0. {
            path(
                w,
                (0..=48).map(|i| at(end * i as f32 / 48., 18.5)),
                3.,
                color,
            );
        }
    }
    path(w, [at(unit, 6.), at(unit, 14.)], 2., c.text);
}

pub(super) fn monitor_area(effect: Effect) -> Div {
    match effect {
        Effect::Compressor => area(12., 46., 254., 286.),
        Effect::Gain => area(12., 46., 342., 36.),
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
    effect: Effect,
    reading: Reading,
    values: BTreeMap<u16, f64>,
}

impl Monitor {
    pub fn new(data: &PanelData) -> Self {
        Self {
            effect: data.effect,
            reading: Reading {
                input: -90.,
                output: -90.,
                reduction: 0.,
            },
            values: data.values.clone(),
        }
    }
    pub fn update(&mut self, m: Meters, cx: &mut Context<Self>) {
        let db = |[l, r]: [f32; 2]| (20. * l.max(r).max(0.).log10()).clamp(-90., 24.);
        let mut next = self.reading;
        if self.effect != Effect::Gain {
            next.input = db(m.input);
            next.reduction = m.reduction.max(0.);
        }
        if self.effect != Effect::Compressor {
            next.output = db(m.output);
        }
        if next != self.reading {
            self.reading = next;
            cx.notify();
        }
    }
    pub fn follow(&mut self, values: &BTreeMap<u16, f64>, cx: &mut Context<Self>) {
        if [0, 1, 2, 6, 7, 8, 20]
            .iter()
            .any(|k| self.values[k] != values[k])
        {
            self.values.clone_from(values);
            cx.notify();
        }
    }
}

impl Render for Monitor {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let r = self.reading;
        let values = self.values.clone();
        let effect = self.effect;
        canvas(
            |_, _, _| (),
            move |b, _, w, cx| {
                let rows = match effect {
                    Effect::Compressor => {
                        compressor(b, &values, r.input, w, cx);
                        vec![("Reduction", r.reduction)]
                    }
                    Effect::Limiter => vec![
                        ("Input", r.input),
                        ("Reduction", r.reduction),
                        ("Output", r.output),
                    ],
                    _ => vec![("Output", r.output)],
                };
                let height = if effect == Effect::Limiter { 46. } else { 36. };
                let top = b.bottom() - px(height * rows.len() as f32);
                for (index, (name, db)) in rows.into_iter().enumerate() {
                    let y = top + px(height * (index as f32 + 0.5));
                    let left = b.left() + px(75.);
                    let right = b.right() - px(72.);
                    let reduction = name == "Reduction";
                    let fraction = if reduction { db / 24. } else { 1. + db / 60. };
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
                        format!("{db:.1} dB")
                    };
                    label(w, cx, value, right + px(10.), y, color);
                    let half = px(if effect == Effect::Limiter { 9. } else { 5. });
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

fn compressor(b: Rect, v: &BTreeMap<u16, f64>, input: f32, w: &mut Window, cx: &mut App) {
    let origin = b.origin + point(px(17.), px(18.));
    let at = |x: f64, y: f64| {
        origin
            + point(
                px(3.1 * (60. + x) as f32),
                px(-3.1 * y.clamp(-60., 0.) as f32),
            )
    };
    for i in 0..=5 {
        let db = -12. * i as f64;
        let p = at(db, db);
        vertical(w, p.x, origin.y, origin.y + px(186.), theme::grid_bar());
        horizontal(w, origin.x, origin.x + px(186.), p.y, theme::grid_bar());
        label(
            w,
            cx,
            format!("{db}"),
            p.x - px(6.),
            origin.y + px(199.),
            theme::text_dim(),
        );
    }
    path(w, [at(-60., -60.), at(0., 0.)], 1., theme::lit());
    let curve = |x| at(x, compressor_curve(&|id| v[&id], x));
    path(
        w,
        (0..=180).map(|i| curve(i as f64 / 3. - 60.)),
        2.,
        theme::accent(),
    );
    let level = f64::from(input.clamp(-60., 0.));
    let dot = curve(level);
    if input > -90. {
        circle(w, dot, 4., theme::playhead());
    }
    let x = b.right() - px(30.);
    let meter = |db| {
        Rect::from_corners(
            point(x, at(0., db).y),
            point(x + px(12.), origin.y + px(186.)),
        )
    };
    rect(w, meter(0.), theme::control());
    rect(w, meter(level), theme::mute());
    horizontal(w, x - px(4.), x + px(16.), at(0., v[&0]).y, theme::cycle());
    label(
        w,
        cx,
        "In".into(),
        x,
        origin.y + px(199.),
        theme::text_dim(),
    );
    label(
        w,
        cx,
        "Input (dB)".into(),
        origin.x + px(68.),
        origin.y + px(218.),
        theme::text_dim(),
    );
}
