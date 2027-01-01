//! Hands and keys on the EQ picture.

use super::caption::{self, Caption};
use super::plot::{Curves, Node as State, Plot, Pos as XY, value};
use super::*;
use crate::widgets::parameters::{Handle, Movement, Press};
use gpui::{CursorStyle, FontWeight, Modifiers, Stateful, rgba};
use look::Way;
use parts::{Frame, tags};
use pull::Pull;

const DARK: u32 = 0x101415;
const POINTS: &str = "points";

pub(super) const SHOULDERS: [&str; 2] = ["q-left", "q-right"];
pub(super) const RANGE: &str = "range";
pub(super) const THRESHOLD: &str = "threshold-mark";

fn pos((x, y): XY) -> Pos {
    point(px(x as f32), px(y as f32))
}

fn pixels(value: Pixels) -> f64 {
    f64::from(value / px(1.))
}

fn amount(values: &BTreeMap<u16, f64>) -> f64 {
    let amount = value(values, AMOUNT) / 100.;
    if amount == 0. { 1. } else { amount }
}

/// This number as far as the band can go with it. A pull begins where one sees it.
fn heard(values: &BTreeMap<u16, f64>, id: u16, kind: EqType) -> f64 {
    let amount = amount(values);
    kind.limited(value(values, id) * amount) / amount
}

fn vertical(band: EqBand, kind: EqType, slope: f64) -> Option<u16> {
    if kind.has_gain() {
        Some(band.gain)
    } else if kind.is_cut() && plot::has_q(band, kind, slope) {
        Some(band.q)
    } else {
        None
    }
}

pub(super) struct Node {
    band: EqBand,
    ids: Vec<u16>,
    was_off: bool,
    frequency: f64,
    up: Option<(u16, f64)>,
    amount: f64,
    plot: Plot,
}

impl Node {
    pub(super) fn new(values: &BTreeMap<u16, f64>, band: EqBand, plot: Plot) -> Self {
        let get = |id| value(values, id);
        let kind = EqType::of(get(band.kind));
        let up = vertical(band, kind, get(band.slope));
        let ids = std::iter::once(band.frequency).chain(up).collect();
        Self {
            band,
            ids,
            was_off: get(band.on) == 0.,
            frequency: get(band.frequency),
            up: up.map(|id| {
                (
                    id,
                    if id == band.gain {
                        heard(values, id, kind)
                    } else {
                        get(id)
                    },
                )
            }),
            amount: amount(values),
            plot,
        }
    }
}

impl Handle for Node {
    fn key(&self) -> String {
        format!("point-{}", number(self.band))
    }

    fn ids(&self) -> &[u16] {
        &self.ids
    }

    fn held(&self) -> Vec<u16> {
        self.ids
            .iter()
            .copied()
            .chain(self.was_off.then_some(self.band.on))
            .collect()
    }

    fn focus_stop(&self) -> Option<&'static str> {
        Some(POINTS)
    }

    fn drag(&self) -> Box<Movement> {
        let Self {
            band,
            was_off,
            frequency,
            up,
            amount,
            plot,
            ..
        } = *self;
        let mut gone = [false; 2];
        Box::new(move |params, delta, travel, _| {
            let mut turns = Vec::new();
            let mut turn = |id, value| turns.push((id, params.parameter(id).clamp(value)));
            gone[0] |= delta.x != px(0.);
            gone[1] |= delta.y != px(0.);
            if gone[0] {
                let hz = if travel.x == px(0.) {
                    frequency
                } else {
                    plot::hz(plot::x(frequency) + pixels(travel.x))
                };
                turn(band.frequency, hz);
            }
            // Somebody else can choose another type meanwhile.
            let kind = EqType::of(params.value(band.kind));
            if let Some((id, start)) = up
                && gone[1]
                && vertical(band, kind, params.value(band.slope)) == Some(id)
            {
                let db = plot.db(plot.y(0.) + pixels(travel.y));
                let value = if id == band.gain {
                    start + db / amount
                } else {
                    start * 10_f64.powf(db / 20.)
                };
                turn(id, value);
            }
            if was_off && !turns.is_empty() {
                turns.push((band.on, 1.));
            }
            turns
        })
    }
}

pub(super) fn shoulder(values: &BTreeMap<u16, f64>, band: EqBand, side: usize, at: XY) -> Pull {
    let h = plot::spread(value(values, band.q));
    let sign = if side == 0 { -1. } else { 1. };
    let from = pos(at);
    let q = value(values, band.q);
    Pull::to(SHOULDERS[side].into(), vec![band.q], from, move |at| {
        let dx = pixels(at.x - from.x);
        let q = if dx == 0. {
            q
        } else {
            plot::q_at(h + sign * dx)
        };
        vec![(band.q, q)]
    })
}

pub(super) fn range(values: &BTreeMap<u16, f64>, band: EqBand, plot: Plot, at: XY) -> Pull {
    let start = heard(values, band.range, EqType::of(value(values, band.kind)));
    let amount = amount(values);
    let from = pos(at);
    Pull::to(RANGE.into(), vec![band.range], from, move |at| {
        let db = plot.db(plot.y(0.) + pixels(at.y - from.y));
        vec![(band.range, start + db / amount)]
    })
}

pub(super) fn threshold_x(db: f64) -> f64 {
    7. + 160. * (1. + db / 60.)
}

fn threshold_pull(band: EqBand, db: f64) -> Pull {
    let from = pos((threshold_x(db), 19.));
    Pull::to(THRESHOLD.into(), vec![band.threshold], from, move |at| {
        vec![(band.threshold, db + pixels(at.x - from.x) * 60. / 160.)]
    })
}

/// The mark on the rail of the field. Nobody takes it while the number is typed there.
pub(super) fn threshold(params: &Parameters, band: EqBand) -> Option<Stateful<Div>> {
    let id = band.threshold;
    if params.in_use().contains(&Some(id)) && !params.holds(id) {
        return None;
    }
    let db = params.value(id);
    let held = params.holds(id);
    let face = area(threshold_x(db) as f32 - 7., 14., 14., 10.)
        .cursor(CursorStyle::ResizeLeftRight)
        .rounded(px(3.))
        .border_1()
        .border_color(rgba(0))
        .when(!held, |d| d.hover(|d| d.border_color(rgba(0xffffff66))))
        .when(held, |d| d.border_color(rgb(look::GREEN)));
    Some(params.handle(face, threshold_pull(band, db)).occlude())
}

pub(super) fn points(panel: &Panel, stage: Frame, cx: &Context<Panel>) -> Div {
    let (_, live) = panel.family.as_ref().expect("a family window");
    let shown = live.read(cx).shown();
    let eq = panel.own::<Eq>(cx);
    let set = eq.set(&shown);
    let band = chosen(panel.open);
    let n = index(band);
    let plot = live::plot(&shown);
    let places = eq.places(&shown, &set, plot, n);
    let params = panel.parameters.read(cx);
    let caption = Caption::new(params, &set, band, shown.is_on, eq.heard(&shown).now(n));
    let width = caption.width();
    let obstacles = caption::taken(&set, &places, plot, n);
    let caption_at = caption::caption_place(
        width,
        places.points[n],
        &obstacles,
        &caption::paths(&set, n),
        plot,
    );
    let make_point = |i| point_control(panel, &set, plot, places.points[i], i, i == n, cx);
    let shoulders = places
        .shoulders
        .into_iter()
        .enumerate()
        .filter_map(|(side, at)| {
            let at = at?;
            let pull = shoulder(&set.values, band, side, at);
            Some(look::grip_at(params, pos(at), Way::Across, pull))
        });
    let range = places.range.map(|place| {
        let pull = range(&set.values, band, plot, place.at);
        look::grip_at(params, pos(place.at), Way::Up, pull)
    });
    let (x, y) = places.points[n];
    let stop = area(x as f32 - 15., y as f32 - 15., 30., 30.)
        .id(POINTS)
        .debug_selector(|| POINTS.into())
        .accessibility_id(POINTS)
        .rounded_full()
        .role(gpui::Role::Group)
        .aria_label(band_name(params, band))
        .aria_value(caption.spoken())
        .aria_description(description(params, band))
        .on_key_down(cx.listener(move |panel, event, w, cx| {
            key(
                panel,
                event,
                point(px(stage.0), px(stage.1)) + pos((x, y)),
                w,
                cx,
            )
        }));
    let stop = params.stop(stop, POINTS, cx).child(make_point(n));
    let names = names(params, band, &places, caption_at, width);
    let caption = caption_at.map(|(left, top)| caption.draw(width, left, top, places.points[n]));
    parts::placed(stage)
        // First, because its line goes to the middle of the point.
        .children(caption)
        .children((0..8).filter(|&i| i != n).map(make_point))
        .children(shoulders)
        .children(range)
        .child(stop)
        .child(names)
}

fn names(
    params: &Parameters,
    band: EqBand,
    places: &plot::Places,
    caption: Option<XY>,
    width: f64,
) -> Div {
    let bounds = Rect::new(
        pos((plot::LEFT, plot::TOP)),
        size(px(plot::WIDTH as f32), px(plot::HEIGHT as f32)),
    );
    let name = |at, id| {
        look::name(params, pos(at), &[id])
            .side(tags::Side::Right)
            .within(bounds)
    };
    let q = places.shoulders[1]
        .or(places.shoulders[0])
        .map(|at| name(at, band.q));
    let range = places.range.map(|range| {
        let mut tag = name(range.at, band.range);
        if params.value(band.range) > 0. {
            tag.says[0].1.insert(0, '+');
        }
        tag
    });
    let mut taken: Vec<_> = places
        .taken()
        .map(|at| Rect::centered_at(pos(at), size(px(24.), px(24.))))
        .collect();
    taken.extend(caption.map(|at| Rect::new(pos(at), size(px(width as f32), px(20.)))));
    div()
        .absolute()
        .inset_0()
        .child(tags::names(range.into_iter().chain(q).collect(), taken).size_full())
}

fn band_name(params: &Parameters, band: EqBand) -> String {
    let name = t!("Band {n}", n = number(band));
    let kind = params.says(band.kind);
    t!("{band}, {kind}", band = name, kind)
}

fn description(params: &Parameters, band: EqBand) -> String {
    let kind = EqType::of(params.value(band.kind));
    let q = plot::has_q(band, kind, params.value(band.slope));
    let mut words = vec![params.says(band.channels), params.says(band.on)];
    for id in [
        Some(band.frequency),
        kind.has_gain().then_some(band.gain),
        q.then_some(band.q),
        kind.is_cut().then_some(band.slope),
        kind.can_move().then_some(band.range),
    ]
    .into_iter()
    .flatten()
    {
        words.push(format!("{} {}", params.name(id), params.says(id)));
    }
    words.extend(params.description(&[band.frequency, band.gain, band.q]));
    words.join(t!(", " as list))
}

fn point_control(
    panel: &Panel,
    set: &Curves,
    plot: Plot,
    (x, y): XY,
    n: usize,
    is_chosen: bool,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    let params = panel.parameters.read(cx);
    let band = BANDS[n];
    let node = Node::new(&set.values, band, plot);
    let held = params.pulls() && params.in_hand() == Some(band.frequency);
    let other = if is_chosen {
        node.ids().iter().any(|&id| params.hand(id).is_some())
    } else {
        band.ids().into_iter().any(|id| params.hand(id).is_some())
    };
    let state = plot::state(&set.values, &set.set, n);
    let face = face(n, state, is_chosen, !panel.data.bypassed, held, other);
    let corner = if is_chosen {
        (3., 3.)
    } else {
        (x as f32 - 12., y as f32 - 12.)
    };
    let control = area(corner.0, corner.1, 24., 24.)
        .cursor(CursorStyle::OpenHand)
        .group("eq-point")
        .child(face);
    params
        .handle(control, node)
        .occlude()
        .aria_label(band_name(params, band))
        .aria_description(description(params, band))
        .capture_any_mouse_down(cx.listener(move |panel, event: &MouseDownEvent, w, cx| {
            if event.button != MouseButton::Left || widgets::wants_menu(event) {
                return;
            }
            let previous = chosen(panel.open);
            // Making room on the first press can put another point here for the second one.
            if event.click_count == 2 && previous != band && !event.modifiers.alt {
                cx.stop_propagation();
                panel.parameters.update(cx, |p, cx| {
                    let node = Node::new(p.values(), previous, plot);
                    p.grab(node, event, w, cx);
                });
            } else if previous != band {
                panel.show(
                    Open {
                        chosen: Some(number(band).into()),
                        ..panel.open
                    },
                    cx,
                );
            }
        }))
}

fn key(panel: &mut Panel, event: &KeyDownEvent, at: Pos, w: &mut Window, cx: &mut Context<Panel>) {
    let key = event.keystroke.key.as_str();
    let modifiers = event.keystroke.modifiers;
    let q = modifiers
        == Modifiers {
            alt: true,
            shift: modifiers.shift,
            ..Modifiers::none()
        };
    let off = modifiers == Modifiers::none() && matches!(key, "backspace" | "delete");
    let press = if q && matches!(key, "up" | "down") {
        Some(Press::Step {
            across: 0,
            up: if key == "up" { 1 } else { -1 },
            fine: modifiers.shift,
        })
    } else {
        Press::of(event, cx)
    };
    let enter = key == "enter" && !modifiers.modified();
    if press.is_none() && !off && !enter {
        return;
    }
    cx.stop_propagation();
    let params = panel.parameters.read(cx);
    if params.in_hand().is_some() {
        return;
    }
    let band = chosen(panel.open);
    let kind = EqType::of(params.value(band.kind));
    let slope = params.value(band.slope);
    match press {
        Some(Press::Step { across, .. }) if across != 0 => {
            let next = (number(band) as i16 + i16::from(across)).clamp(1, 8) as u16;
            if next != number(band) {
                panel.show(
                    Open {
                        chosen: Some(next.into()),
                        ..panel.open
                    },
                    cx,
                );
            }
        }
        Some(press) => {
            let id = match press {
                Press::Click => Some(band.frequency),
                Press::Step { .. } if q => plot::has_q(band, kind, slope).then_some(band.q),
                _ => vertical(band, kind, slope),
            };
            if let Some(id) = id {
                panel
                    .parameters
                    .update(cx, |p, cx| p.apply(id, press, at, w, cx));
            }
        }
        None if off => {
            panel
                .parameters
                .update(cx, |p, cx| p.set(vec![(band.on, 0.)], cx));
        }
        None => {}
    }
}

fn face(band: usize, node: State, is_chosen: bool, on: bool, held: bool, other: bool) -> Div {
    let hue = color(band, on);
    let (size, ground, edge, width, ink) = match node {
        State::Heard => (20., hue, rgb(DARK).into(), 0., rgb(DARK).into()),
        State::Idle => (18., rgb(0x16191a).into(), hue, 1.6, hue),
        State::Off => (
            18.,
            rgb(0x16191a).into(),
            rgb(0x919899).into(),
            1.,
            rgb(0xadb5b5).into(),
        ),
    };
    let ring = is_chosen.then(|| {
        let ring = if node == State::Off { edge } else { hue };
        round(25., rgb(DARK).into())
            .border(px(1.5))
            .border_color(ring)
    });
    let dark = (!is_chosen).then(|| round(size + 3., rgb(DARK).into()));
    let disc = round(size, ground)
        .border(px(width))
        .border_color(edge)
        .text_size(px(11.))
        .font_weight(FontWeight::BOLD)
        .text_color(ink)
        .child((band + 1).to_string());
    let live_ring = round(26., rgba(0).into())
        .border(px(3.))
        .border_color(if other && !held {
            look::VIOLET
        } else {
            rgb(0xffffff).into()
        })
        .when(other, |d| {
            d.debug_selector(move || format!("hand-on-point-{}", band + 1))
        })
        .when(!held && !other, |d| d.opacity(0.))
        .group_hover("eq-point", |s| s.opacity(1.).border_color(rgb(0xffffff)));
    div()
        .relative()
        .size_full()
        .children(ring)
        .children(dark)
        .child(live_ring)
        .child(disc)
}

/// A disc around the middle of a point.
fn round(size: f32, ground: Hsla) -> Div {
    let corner = (24. - size) / 2.;
    centered()
        .absolute()
        .top(px(corner))
        .left(px(corner))
        .size(px(size))
        .rounded_full()
        .bg(ground)
}
