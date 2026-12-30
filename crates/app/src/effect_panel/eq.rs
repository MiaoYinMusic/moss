//! Draw and edit equalizer bands.

use super::*;
use crate::widgets::editor_paint::{label, vertical};
use moss_effects::{EqBand, EqChannels, EqCurve, EqType};
use std::rc::Rc;
use widgets::parameters::{Handle, Movement};

const X: f32 = 48.;
const Y: f32 = 80.;
pub(super) const WIDTH: usize = 660;
const HEIGHT: f32 = 132.;

fn bands() -> impl Iterator<Item = EqBand> {
    (1..=8).map(EqBand::of)
}
/// The row of a band, by its place from 0 on.
fn row_y(band: usize) -> f32 {
    252. + band as f32 * 26.
}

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

/// The knob that a point moves up and down. Without a gain, that is the Q.
fn level_of(band: EqBand, kind: EqType) -> u16 {
    if kind.has_gain() { band.gain } else { band.q }
}

type Line = Rc<Vec<f32>>;

#[derive(Default)]
pub(super) struct Curves {
    last: BTreeMap<u16, f64>,
    rate: f64,
    bands: [Option<Line>; 8],
    /// What both channels go through alike, and in front of it a line for each other channel
    /// that has a band of its own.
    sums: Vec<Line>,
}

impl Curves {
    // Designing the filters costs much more than painting the paths. Keep a
    // band's samples until one of its own controls changes.
    pub(super) fn update(&mut self, values: &BTreeMap<u16, f64>, rate: f64) {
        if self.rate == rate && &self.last == values {
            return;
        }
        let curve = EqCurve::new(|id| values[&id], rate);
        let sample = |f: &dyn Fn(f64) -> f64| -> Line {
            Rc::new((0..=WIDTH).map(|x| y_at(f(hz(x as f64)))).collect())
        };
        let is_same = |id: &u16| self.last.get(id) == values.get(id);
        let amount = 2;
        for (i, band) in bands().enumerate() {
            if self.rate != rate || !is_same(&amount) || !band.ids().iter().all(is_same) {
                let line = || sample(&|hz| curve.band(i, hz));
                self.bands[i] = curve.is_heard(i).then(line);
            }
        }
        let is_used = |channels: &EqChannels| {
            let own = bands().enumerate().any(|(i, band)| {
                curve.is_heard(i) && EqChannels::of(values[&band.channels]) == *channels
            });
            own || *channels == EqChannels::Stereo
        };
        let used = EqChannels::ALL.into_iter().rev().filter(is_used);
        self.sums = used
            .map(|channels| sample(&|hz| curve.sum(channels, hz)))
            .collect();
        self.rate = rate;
        self.last.clone_from(values);
    }

    fn plot(&self) -> Div {
        let sums = self.sums.clone();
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
                    for (i, sum) in sums.iter().enumerate() {
                        let (width, color) = if i + 1 == sums.len() {
                            (2., theme::playhead())
                        } else {
                            (1., theme::text_dim())
                        };
                        let points = sum.iter().enumerate().map(|(x, &y)| at(x, y));
                        paint::path(w, points, width, color);
                    }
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
    fn type_of(&self, band: EqBand, cx: &App) -> EqType {
        EqType::of(self.value(band.kind, cx))
    }

    fn band_y(&self, band: EqBand, cx: &App) -> f32 {
        let level = level_of(band, self.type_of(band, cx));
        let value = self.value(level, cx);
        if level == band.gain {
            return y_at(value);
        }
        let unit = Effect::Eq
            .parameter(level)
            .map_or(0.5, |p| p.to_unit(value));
        HEIGHT * (1. - unit as f32)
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
        for (i, band) in bands().enumerate() {
            let on = self.value(band.on, cx) != 0.;
            let kind = self.type_of(band, cx);
            let name = Effect::Eq.parameter(band.on).map_or("", |p| p.group);
            let name = widgets::words::text("", name);
            let role = Effect::Eq.parameter(band.kind);
            let role = role.map(|p| widgets::parameters::value_of(p, self.value(band.kind, cx)));
            let tint = theme::track(i).wave;
            let choose = || {
                cx.listener(move |panel: &mut Self, _: &gpui::MouseDownEvent, _, cx| {
                    if panel.band != i {
                        panel.band = i;
                        cx.notify();
                    }
                })
            };
            let third = match kind {
                EqType::Notch => None,
                kind if kind.is_cut() => Some(band.slope),
                _ => Some(band.gain),
            };
            let q = (kind != EqType::Tilt).then_some(band.q);
            let row_knobs = [Some(band.frequency), third, q];
            let point = Point {
                band,
                level: level_of(band, kind),
                ids: row_knobs.into_iter().flatten().collect(),
            };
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
                .children(role)
                .children(params.mark(band.on));
            let x = X + x_at(self.value(band.frequency, cx)) as f32;
            let y = Y + self.band_y(band, cx);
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
            let row = row_y(i);
            body = body
                .child(
                    params
                        .knob(button, band.on)
                        .capture_any_mouse_down(choose()),
                )
                .child(params.handle(dot, point).capture_any_mouse_down(choose()))
                .child(
                    area(11., row, 716., 24.)
                        .rounded(px(5.))
                        .when(self.band == i, |row| row.bg(theme::card()))
                        .debug_selector(move || format!("band-{}", i + 1))
                        // Whatever is touched in the row belongs to this band, too.
                        .capture_any_mouse_down(choose())
                        .child(
                            area(6., 0., 128., 24.)
                                .flex()
                                .gap(px(8.))
                                .items_center()
                                .text_color(if on { theme::text() } else { theme::text_dim() })
                                .child(div().size(px(8.)).rounded_full().bg(tint))
                                .child(name),
                        ),
                );
            for (n, id) in row_knobs.into_iter().enumerate() {
                body = body.children(id.map(|id| {
                    area(154. + n as f32 * 138., row, 132., 24.).child(params.control(id, true))
                }));
            }
        }
        body.child(
            area(588., 252., 138., 206.)
                .rounded(px(7.))
                .bg(theme::card())
                .child(area(8., 6., 122., 82.).child(params.control(0, false)))
                .child(area(8., 90., 122., 82.).child(params.control(2, false)))
                .child(area(8., 176., 122., 24.).child(params.control(1, false))),
        )
        .child(self.chosen_band(cx))
    }

    /// What does not fit into its row.
    fn chosen_band(&self, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        let band = EqBand::of(self.band as u16 + 1);
        let name = Effect::Eq.parameter(band.on).map_or("", |p| p.group);
        let title = area(10., 6., 130., 18.)
            .flex()
            .gap(px(8.))
            .items_center()
            .child(
                div()
                    .size(px(8.))
                    .rounded_full()
                    .bg(theme::track(self.band).wave),
            )
            .child(widgets::words::text("", name));
        let moving = self.type_of(band, cx).can_move().then_some([
            (band.range, 2., 118.),
            (band.threshold, 79., 118.),
            (band.attack, 2., 206.),
            (band.release, 79., 206.),
        ]);
        let knobs = moving
            .into_iter()
            .flatten()
            .map(|(id, x, y)| area(x, y, 73., 84.).child(params.control(id, false)));
        area(738., 40., 154., 418.)
            .rounded(px(7.))
            .bg(theme::card())
            .child(title)
            .child(area(6., 30., 142., 38.).child(params.control(band.kind, false)))
            .child(area(6., 74., 142., 38.).child(params.control(band.channels, false)))
            .children(knobs)
    }
}

// Leave the field under the pointer for a second click to type.
pub(super) fn choice_position(id: u16, height: f32) -> (f32, f32) {
    let Some(number) = EqBand::number_of(id) else {
        return (435., 252.);
    };
    let band = EqBand::of(number);
    if id == band.kind || id == band.channels {
        return (612., if id == band.kind { 70. } else { 114. });
    }
    (435., row_y(usize::from(number) - 1).min(458. - height))
}

struct Point {
    band: EqBand,
    level: u16,
    /// The knobs in its row.
    ids: Vec<u16>,
}
impl Handle for Point {
    fn key(&self) -> String {
        format!("point-{}", self.band.on)
    }
    fn ids(&self) -> &[u16] {
        &self.ids
    }
    fn held(&self) -> Vec<u16> {
        vec![self.band.on]
    }
    fn wheel(&self) -> u16 {
        self.band.q
    }
    fn double_click(&self) -> Option<(u16, f64)> {
        Some((self.band.on, 0.))
    }
    fn drag(&self) -> Box<Movement> {
        let (band, level) = (self.band, self.level);
        Box::new(move |params, delta, _, previous| {
            let moved = |id| previous.iter().any(|k| k.0 == id);
            let enabling = moved(band.on) || params.value(band.on) == 0.;
            let mut turns = Vec::with_capacity(3);
            if enabling {
                turns.push((band.on, 1.));
            }
            let f = params.value(band.frequency);
            let freq = if delta.x == px(0.) {
                f
            } else {
                hz(x_at(f) + f64::from(delta.x / px(1.))).clamp(20., 20000.)
            };
            if moved(band.frequency) || freq != f {
                turns.push((band.frequency, freq));
            }
            if let Some(p) = Effect::Eq.parameter(level) {
                let v = params.value(level);
                let unit = p.to_unit(v) - f64::from(delta.y / px(HEIGHT));
                let next = if delta.y == px(0.) {
                    v
                } else {
                    p.from_unit(unit)
                };
                if moved(level) || next != v {
                    turns.push((level, next));
                }
            }
            turns
        })
    }
}
