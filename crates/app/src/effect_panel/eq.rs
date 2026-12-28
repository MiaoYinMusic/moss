//! Draw and edit equalizer bands.

use super::*;
use crate::widgets::editor_paint::{label, vertical};
use moss_effects::eq_response;
use std::rc::Rc;
use widgets::parameters::{Handle, Movement};

const X: f32 = 48.;
const Y: f32 = 80.;
pub(super) const WIDTH: usize = 660;
const HEIGHT: f32 = 132.;
const BANDS: [u16; 8] = [100, 200, 300, 400, 500, 600, 700, 800];

pub(super) fn plot_area() -> Div {
    area(X, Y, WIDTH as f32, HEIGHT)
}

pub(super) fn hz(x: f64) -> f64 {
    20. * 1000f64.powf(x / WIDTH as f64)
}
pub(super) fn x_at(hz: f64) -> f64 {
    WIDTH as f64 * (hz / 20.).log10() / 3.
}
fn y_at(db: f64) -> f32 {
    HEIGHT * (0.5 - db.clamp(-24., 24.) as f32 / 48.)
}

fn cut(base: u16) -> bool {
    matches!(base, 100 | 800)
}

#[derive(Default)]
pub(super) struct Curves {
    last: BTreeMap<u16, f64>,
    rate: f64,
    bands: [Option<Rc<Vec<f32>>>; 8],
    sum: Rc<Vec<f32>>,
}

impl Curves {
    // Designing the filters costs much more than painting the paths. Keep a
    // band's samples until one of its own controls changes.
    pub(super) fn update(&mut self, values: &BTreeMap<u16, f64>, rate: f64) {
        if self.rate == rate && &self.last == values {
            return;
        }
        let sample = |f: &dyn Fn(u16) -> f64| {
            Rc::new(
                (0..=WIDTH)
                    .map(|x| y_at(eq_response(f, rate, hz(x as f64))))
                    .collect(),
            )
        };
        for (i, base) in BANDS.into_iter().enumerate() {
            if self.rate == rate && (base..base + 4).all(|id| self.last.get(&id) == values.get(&id))
            {
                continue;
            }
            self.bands[i] =
                (values[&base] != 0. && (cut(base) || values[&(base + 2)] != 0.)).then(|| {
                    sample(&|id| {
                        if (base..base + 4).contains(&id) {
                            values[&id]
                        } else {
                            0.
                        }
                    })
                });
        }
        self.sum = sample(&|id| values[&id]);
        self.rate = rate;
        self.last.clone_from(values);
    }

    fn plot(&self) -> Div {
        let sum = self.sum.clone();
        let bands = self.bands.clone();
        plot_area().child(
            canvas(
                |_, _, _| (),
                move |b, _, w, cx| {
                    grid(b, w, cx);
                    let at = |i: usize, y: f32| b.origin + point(px(i as f32), px(y));
                    for (i, curve) in bands.iter().enumerate() {
                        let Some(ys) = curve else {
                            continue;
                        };
                        let points = std::iter::once(at(0, HEIGHT / 2.))
                            .chain(ys.iter().enumerate().map(|(x, &y)| at(x, y)))
                            .chain(std::iter::once(at(WIDTH, HEIGHT / 2.)));
                        paint::path(w, points, 0., theme::track(i).wave.opacity(0.21));
                    }
                    paint::path(
                        w,
                        sum.iter().enumerate().map(|(x, &y)| at(x, y)),
                        2.,
                        theme::playhead(),
                    );
                },
            )
            .size_full(),
        )
    }
}

fn grid(b: Rect, w: &mut Window, cx: &mut App) {
    for db in [-24, -12, 0, 12, 24] {
        let y = b.top() + px(y_at(db as f64));
        let color = if db == 0 {
            theme::lit()
        } else {
            theme::grid_bar()
        };
        paint::horizontal(w, b.left(), b.right(), y, color);
        label(
            w,
            cx,
            if db == 0 {
                "0".into()
            } else {
                format!("{db:+}")
            },
            b.left() - px(32.),
            y,
            theme::text_dim(),
        );
    }
    for h in [
        20, 30, 40, 50, 60, 70, 80, 90, 100, 200, 300, 400, 500, 600, 700, 800, 900, 1000, 2000,
        3000, 4000, 5000, 6000, 7000, 8000, 9000, 10000, 20000,
    ] {
        let x = b.left() + px(x_at(h as f64) as f32);
        let major = matches!(
            h,
            20 | 50 | 100 | 200 | 500 | 1000 | 2000 | 5000 | 10000 | 20000
        );
        vertical(
            w,
            x,
            b.top(),
            b.bottom(),
            if major {
                theme::grid_bar()
            } else {
                theme::grid_beat()
            },
        );
        if major {
            let text = if h >= 1000 {
                format!("{}k", h / 1000)
            } else {
                h.to_string()
            };
            label(
                w,
                cx,
                text,
                x - px(8.),
                b.bottom() + px(10.),
                theme::text_dim(),
            );
        }
    }
}

impl Panel {
    fn band_y(&self, base: u16, cx: &App) -> f32 {
        if cut(base) {
            // Cuts have no gain. Vertical travel controls resonance on its knob law.
            let q = base + 3;
            let unit = Effect::Eq
                .parameter(q)
                .map_or(0.5, |p| p.to_unit(self.value(q, cx)));
            HEIGHT * (1. - unit as f32)
        } else {
            y_at(self.value(base + 2, cx))
        }
    }

    pub(super) fn eq(&self, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        let mut body = div().absolute().inset_0().child(self.curves.plot());
        for (x, name) in [
            (17., t!("Band")),
            (196., t!("Frequency")),
            (339., t!("Gain / Slope")),
            (492., "Q"),
        ] {
            body = body.child(
                area(x, 234., 120., 16.)
                    .text_color(theme::text_dim())
                    .text_size(px(11.))
                    .child(name),
            );
        }
        for (i, base) in BANDS.into_iter().enumerate() {
            let on = self.value(base, cx) != 0.;
            let name = Effect::Eq.parameter(base).map_or("", |p| p.group);
            let name = widgets::words::text("", name);
            let tint = theme::track(i).wave;
            let button = area(11. + 90. * i as f32, 40., 87., 23.)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .rounded(px(5.))
                .text_size(px(11.))
                .bg(if on { tint } else { theme::control() })
                .text_color(if on {
                    theme::on(tint)
                } else {
                    theme::text_dim()
                })
                .child(name)
                .children(params.mark(base));
            let x = X + x_at(self.value(base + 1, cx)) as f32;
            let y = Y + self.band_y(base, cx);
            let dot = area(x - 9., y - 9., 18., 18.)
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorStyle::OpenHand)
                .child(
                    div()
                        .size(px(12.))
                        .rounded_full()
                        .border_2()
                        .border_color(tint)
                        .bg(if on { tint } else { theme::lcd() }),
                );
            let row = 252. + i as f32 * 26.;
            body = body
                .child(params.knob(button, base))
                .child(params.handle(dot, Band([base + 1, base + 2, base + 3])))
                .child(
                    area(17., row, 128., 24.)
                        .flex()
                        .gap(px(8.))
                        .items_center()
                        .text_color(if on { theme::text() } else { theme::text_dim() })
                        .child(div().size(px(8.)).rounded_full().bg(tint))
                        .child(name),
                );
            for n in 1..=3 {
                body = body.child(
                    area(154. + (n - 1) as f32 * 138., row, 132., 24.)
                        .child(params.control(base + n, true)),
                );
            }
        }
        body.child(
            area(588., 252., 138., 206.)
                .rounded(px(7.))
                .bg(theme::card())
                .child(area(8., 52., 122., 98.).child(params.control(0, false))),
        )
    }
}

// Leave the field under the pointer for a second click to type.
pub(super) fn choice_position(id: u16, height: f32) -> (f32, f32) {
    (435., if id == 102 { 252. } else { 458. - height })
}

struct Band([u16; 3]);
impl Handle for Band {
    fn key(&self) -> String {
        format!("point-{}", self.0[0] - 1)
    }
    fn ids(&self) -> &[u16] {
        &self.0
    }
    fn held(&self) -> Vec<u16> {
        let base = self.0[0] - 1;
        vec![base, base + 1, if cut(base) { base + 3 } else { base + 2 }]
    }
    fn wheel(&self) -> u16 {
        self.0[2]
    }
    fn double_click(&self) -> Option<(u16, f64)> {
        Some((self.0[0] - 1, 0.))
    }
    fn drag(&self) -> Box<Movement> {
        let base = self.0[0] - 1;
        Box::new(move |params, delta, _, held| {
            let enabling = held.iter().any(|k| k.0 == base) || params.value(base) == 0.;
            let mut turns = Vec::with_capacity(3);
            if enabling {
                turns.push((base, 1.));
            }
            let f = params.value(base + 1);
            let freq = if delta.x == px(0.) {
                f
            } else {
                hz(x_at(f) + f64::from(delta.x / px(1.))).clamp(20., 20000.)
            };
            turns.push((base + 1, freq));
            let id = if cut(base) { base + 3 } else { base + 2 };
            if let Some(p) = Effect::Eq.parameter(id) {
                let v = params.value(id);
                let unit = p.to_unit(v) - f64::from(delta.y / px(HEIGHT));
                let next = if delta.y == px(0.) {
                    v
                } else {
                    p.from_unit(unit)
                };
                turns.push((id, next));
            }
            turns
        })
    }
}
