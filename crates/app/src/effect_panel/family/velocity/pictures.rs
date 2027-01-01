//! The shared velocity scale, the two plots and the pictures in the cards.

use super::*;
use crate::effect_panel::pull::Pull;
use drawing::{Shape, edged, filled, ringed_spot};
use gpui::{FontWeight, linear_color_stop, linear_gradient, rgb, rgba};
use look::{DIM, GREEN, INK, SILVER};
use midi::{GRID, PALE, STRONG, Sheet, between_greens, says_keys};
use parts::notes::ALL;
use parts::tags::{Side, names};
use std::cell::OnceCell;

const HISTORY: Frame = (44., 90., 320., 138.);
const CURVE_PLOT: Frame = (392., 90., 140., 138.);
const PLOT: Frame = (44., 90., 488., 156.);
const FLOOR: f32 = HISTORY.1 + HISTORY.3;
const AXIS: f32 = 242.;
const MARKS: [u8; 5] = [1, 32, 64, 96, 127];

pub(super) fn description() -> Div {
    div().child(
        placed(PLOT)
            .id("velocity-plots")
            .role(gpui::Role::Group)
            .aria_label(t!("Input and output velocities")),
    )
}

pub(super) fn velocity_y(velocity: u8) -> f32 {
    FLOOR - f32::from(velocity - 1) * HISTORY.3 / 126.
}

pub(super) fn curve_x(input: u8) -> f32 {
    CURVE_PLOT.0 + f32::from(input - 1) * CURVE_PLOT.2 / 126.
}

pub(super) fn curve_point(input: u8, output: u8) -> (f32, f32) {
    (curve_x(input), velocity_y(output))
}

/// Both plots share the limit lines. The keyboard and histogram have their own cache entries.
pub(super) fn plot(pairs: &[Pair], curve: Rc<[(u8, u8)]>, shown: &Shown) -> Picture {
    let on = shown.is_on;
    let heard = |id| number(shown.heard, id) as u8;
    let limits = [heard(MINIMUM), heard(MAXIMUM)];
    let center = has_center(shown.heard).then(|| heard(CENTER));
    let mut of = vec![
        f64::from(limits[0]),
        f64::from(limits[1]),
        f64::from(center.unwrap_or(0)),
        pairs.len() as f64,
    ];
    for pair in pairs {
        of.extend([pair.input, pair.output, u8::from(pair.inside)].map(f64::from));
    }
    of.extend(
        curve
            .iter()
            .flat_map(|&(x, y)| [f64::from(x), f64::from(y)]),
    );
    let pairs = pairs.to_vec();
    Picture {
        at: PLOT,
        of,
        draw: Box::new(move |b| {
            let sheet = Sheet::new(b, PLOT, 532.);
            let mut shapes = grid(sheet);
            history(&mut shapes, sheet, &pairs, on);
            let path: Vec<_> = curve.iter().map(|&(x, y)| curve_point(x, y)).collect();
            if curve.iter().any(|(input, output)| input != output) {
                shapes.extend(wedge(sheet, &path, on));
            }
            for limit in limits {
                let y = velocity_y(limit);
                shapes.extend(sheet.line(&[(44., y), (532., y)], 1.25, rgba(0xc4cbcaad)));
            }
            shapes.extend(sheet.line(&path, 2., signal(on, GREEN)));
            shapes.extend(center_axis(sheet, &curve, center));
            let dots = (KEPT - pairs.len()..)
                .zip(&pairs)
                .filter_map(|(n, &pair)| limit_dot(n, pair, limits));
            shapes.extend(
                dots.flat_map(|(x, y)| ringed_spot(sheet.at(x, y), 2.5, 1.5, signal(on, PALE))),
            );
            shapes
        }),
    }
}

fn grid(sheet: Sheet) -> Vec<Shape> {
    let mut grid = Vec::new();
    for mark in MARKS {
        let y = velocity_y(mark);
        for (x, _, wide, _) in [HISTORY, CURVE_PLOT] {
            grid.extend(sheet.line(&[(x, y), (x + wide, y)], 1., rgba(GRID)));
        }
        grid.extend(sheet.upright(curve_x(mark), [CURVE_PLOT.1, FLOOR], rgba(GRID)));
    }
    for x in [44., 124., 204., 284.] {
        grid.extend(sheet.upright(x, [HISTORY.1, FLOOR], rgba(STRONG)));
    }
    grid.extend(sheet.line(
        &[(392., FLOOR), (532., CURVE_PLOT.1)],
        1.25,
        rgba(0xffffff46),
    ));
    grid
}

fn history(shapes: &mut Vec<Shape>, sheet: Sheet, pairs: &[Pair], on: bool) {
    let first = KEPT - pairs.len();
    for (n, &pair) in (first..).zip(pairs) {
        let ink = rgb(if n + 1 == KEPT { INK } else { SILVER });
        shapes.extend(sheet.bar(input_bar(n, pair), 1., ink));
        let color = between_greens(n as f32 / (KEPT - 1) as f32, on);
        let bar = output_bar(n, pair);
        if pair.inside {
            shapes.extend(column(sheet, bar, color));
        } else {
            shapes.extend(outline(sheet, bar, color));
        }
    }
}

fn outline(sheet: Sheet, (x, y, w, h): Frame, color: Hsla) -> impl Iterator<Item = Shape> {
    let right = x + w;
    let foot = y + h;
    [
        ((x, y), (right, y)),
        ((x, y), (x, foot)),
        ((right, y), (right, foot)),
        ((x, foot), (right, foot)),
    ]
    .into_iter()
    .filter_map(move |(a, b)| sheet.line(&[a, b], 1., color))
}

fn input_bar(n: usize, pair: Pair) -> Frame {
    let x = HISTORY.0 + n as f32 * 20. + 3.;
    let top = velocity_y(pair.input);
    (x, top, 2., FLOOR + 1. - top)
}

pub(super) fn playing(pair: Option<Pair>) -> Picture {
    let of = pair
        .map(|pair| [pair.input, pair.output, u8::from(pair.inside)].map(f64::from))
        .map(Vec::from)
        .unwrap_or_default();
    Picture {
        at: PLOT,
        of,
        draw: Box::new(move |b| {
            let Some(pair) = pair else {
                return Vec::new();
            };
            let sheet = Sheet::new(b, PLOT, 532.);
            let color: Hsla = rgb(PALE).into();
            let bar = output_bar(KEPT - 1, pair);
            let mut shapes: Vec<_> = if pair.inside {
                sheet.bar(bar, 1., color).into_iter().collect()
            } else {
                outline(sheet, bar, color).collect()
            };
            let (x, y) = curve_point(pair.input, pair.output);
            shapes.extend(ringed_spot(sheet.at(x, y), 4., 1.5, color));
            shapes
        }),
    }
}

pub(super) fn output_bar(n: usize, pair: Pair) -> Frame {
    let x = HISTORY.0 + n as f32 * 20. + 7.;
    let top = velocity_y(pair.output);
    (x, top, 10., FLOOR + 1. - top)
}

pub(super) fn limit_dot(n: usize, pair: Pair, limits: [u8; 2]) -> Option<(f32, f32)> {
    let (x, top, wide, _) = output_bar(n, pair);
    (pair.inside && limits.contains(&pair.output)).then_some((x + wide * 0.5, top))
}

fn column(sheet: Sheet, at: Frame, color: Hsla) -> impl Iterator<Item = Shape> {
    let fade = linear_gradient(
        180.,
        linear_color_stop(color.opacity(0.8), 0.),
        linear_color_stop(color.opacity(0.19), 1.),
    );
    let (x, y, w, h) = at;
    sheet
        .bar(at, 1., fade)
        .into_iter()
        .chain(sheet.bar((x, y, w, h.min(2.)), 1., color))
}

fn wedge(sheet: Sheet, path: &[(f32, f32)], on: bool) -> Option<Shape> {
    let path: Vec<_> = path
        .iter()
        .copied()
        .chain([(532., CURVE_PLOT.1), (392., FLOOR)])
        .map(|(x, y)| sheet.at(x, y))
        .collect();
    let fade = linear_gradient(
        180.,
        linear_color_stop(signal(on, GREEN).opacity(0.25), 0.),
        linear_color_stop(signal(on, midi::TEAL).opacity(0.07), 1.),
    );
    filled(&path, fade)
}

fn center_axis(sheet: Sheet, curve: &[(u8, u8)], center: Option<u8>) -> Vec<Shape> {
    let mut shapes: Vec<_> = sheet
        .line(&[(392., AXIS), (532., AXIS)], 1., rgba(STRONG))
        .into_iter()
        .collect();
    for value in MARKS {
        shapes.extend(sheet.upright(curve_x(value), [AXIS - 3., AXIS + 3.], rgb(SILVER)));
    }
    if let Some(center) = center
        && let Some(span) = curve
            .windows(2)
            .find(|pair| (pair[0].0..=pair[1].0).contains(&center))
    {
        let [(a, first), (b, last)] = [span[0], span[1]];
        let part = f32::from(center - a) / f32::from(b - a);
        let top = velocity_y(first) + part * (velocity_y(last) - velocity_y(first));
        shapes.extend(sheet.upright(curve_x(center), [top, AXIS - 4.], rgba(0xffffff46)));
    }
    shapes
}

pub(super) fn key_track(shown: &Shown, strip: Frame) -> Picture {
    let track = number(shown.heard, KEY_TRACK) as f32;
    Picture {
        at: strip,
        of: vec![track.into()],
        draw: Box::new(move |b| {
            if track == 0. {
                return Vec::new();
            }
            let mid = b.center().y;
            let white = rgb(INK);
            let dark = rgb(0x101213);
            let points: Vec<_> = ALL
                .places(b)
                .map(|(key, _, rect)| {
                    let change = (f32::from(key) - 60.) * track / 64.;
                    let y = mid - (b.size.height * 0.5 - px(2.5)) * (change / 64.).clamp(-1., 1.);
                    point(rect.center().x, y)
                })
                .collect();
            let mut line = edged(&points, 1.5, dark, white);
            if let Some(c) = ALL.place(b, 60) {
                let at = point(c.center().x, mid);
                line.extend(ringed_spot(at, 2., 1., white));
            }
            line
        }),
    }
}

pub(super) fn histogram(pairs: &[Pair], on: bool, (x, y, ..): Frame) -> Picture {
    let at = (x + 8., y + 28., 72., 36.);
    let mut bins = [0_u8; 16];
    for pair in pairs {
        bins[usize::from((pair.output - 1) / 8)] += 1;
    }
    Picture {
        at,
        of: bins.map(f64::from).into(),
        draw: Box::new(move |b| {
            let sheet = Sheet::new(b, (0., 0., 72., 36.), 72.);
            let peak = f32::from(bins.into_iter().max().unwrap_or(0));
            let step = 66. / 16.;
            let green = signal(on, GREEN);
            let mut shapes: Vec<_> = look::ground(b).into_iter().collect();
            for (n, count) in bins.into_iter().enumerate().filter(|&(_, count)| count > 0) {
                let height = 27. * f32::from(count) / peak;
                let frame = (3. + n as f32 * step, 32. - height, step - 1., height);
                shapes.extend(column(sheet, frame, green));
            }
            shapes
        }),
    }
}

pub(super) fn axis_words() -> Vec<(Frame, Div)> {
    MARKS
        .into_iter()
        .map(|v| {
            let at = (14., velocity_y(v) - 8., 24., 16.);
            let label = div()
                .text_right()
                .text_size(px(11.))
                .line_height(px(16.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(DIM))
                .child(v.to_string());
            (at, label)
        })
        .collect()
}

pub(super) fn legends(on: bool) -> [(Frame, Div); 2] {
    let legend = |x, width, name, color: Hsla, ink: Hsla| {
        let sign = div()
            .w(px(width))
            .h(px(10.))
            .rounded(px(1.))
            .flex_none()
            .bg(color);
        let at = (x, AXIS - 9., 62., 18.);
        let word = div()
            .h_full()
            .flex()
            .items_center()
            .gap(px(6.))
            .whitespace_nowrap()
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(ink)
            .child(sign)
            .child(name);
        (at, word)
    };
    [
        legend(46., 2., t!("Input"), rgb(SILVER).into(), rgb(INK).into()),
        legend(110., 8., t!("Output"), signal(on, GREEN), signal(on, PALE)),
    ]
}

pub(super) fn keys(state: State, keys: &[u8], inside: bool) -> (Frame, Div) {
    let at = (174., AXIS - 9., 190., 18.);
    let words = div()
        .h_full()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(10.));
    let pass = || {
        look::word(t!("Pass Through"))
            .whitespace_nowrap()
            .debug_selector(|| "velocity-pass-through".into())
    };
    let (width, most) = if inside { (190., 3) } else { (98., 1) };
    let words = words
        .children((!inside).then(pass))
        .child(says_keys(state, keys, width, most));
    (at, words)
}

pub(super) fn readout(last: Pair, layout: Layout, on: bool) -> (Frame, Div) {
    let (x, y, w, h) = layout.stage_end();
    let at = (x, y + (h - 24.) * 0.5, w, 24.);
    let text = div()
        .h_full()
        .flex()
        .items_center()
        .justify_end()
        .whitespace_nowrap()
        .text_size(px(18.))
        .line_height(px(24.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(signal(on, GREEN))
        .child(format!("{} → {}", last.input, last.output));
    (at, text)
}

pub(super) fn grips(params: &Parameters, own: &Velocity, shown: &Shown) -> Div {
    use look::Way::{Across, Up};

    let canvas = (12., 80., 536., 176.);
    let origin = point(px(canvas.0), px(canvas.1));
    let at = |x, y| point(px(x), px(y));
    let local = |mut rect: Rect| {
        rect.origin -= origin;
        rect
    };
    let now = params.values();
    // What decides on which side something stands, so that nothing jumps during a pull.
    let at_press = shown.before.unwrap_or(now);
    let limit_y = |values, id| velocity_y(number(values, id) as u8);
    let apart = limit_y(at_press, MAXIMUM) - limit_y(at_press, MINIMUM);
    let side = if apart.abs() < 24. { 532. } else { 378. };
    let maximum = at(side, limit_y(now, MAXIMUM));
    let minimum = at(378., limit_y(now, MINIMUM));

    let center = at(curve_x(number(now, CENTER) as u8), AXIS);
    let key = own.curve_key(shown);
    // The curve that one sees, with the Curve of the hand.
    let with_curve = |values: &BTreeMap<_, _>| {
        let mut heard = shown.heard.clone();
        heard.insert(CURVE, values[&CURVE]);
        heard
    };
    let heard = with_curve(now);
    let curve = at(curve_x(64), velocity_y(touch(&heard, key, 64)));
    let center_pull = Pull::to("center".into(), vec![CENTER], center, |at| {
        let value = 1. + (f32::from(at.x) - 392.) * 126. / 140.;
        vec![(CENTER, f64::from(value.round()))]
    });
    let curve_pull = curve_pull(heard, key, curve);

    let mut taken = taken(own.pairs(own.state(shown.is_on)), &own.curve(shown));
    // On the side of the diagonal where the curve is, and away from it.
    let curve_side = match touch(&with_curve(at_press), key, 64) {
        ..64 => Side::At(curve - origin + at(2., 22.)),
        _ => Side::EndsAt(curve - origin + at(-2., -22.)),
    };
    let mut tags = Vec::new();
    for (id, at, side) in [
        (MAXIMUM, maximum, Side::Left),
        (MINIMUM, minimum, Side::Left),
        (CENTER, center, Side::Left),
        (CURVE, curve, curve_side),
    ] {
        let mut tag = look::name(params, at - origin, &[id]).side(side);
        let held = tag.is_held || tag.hand.is_some();
        if id == CURVE && tag.is_quiet && !held {
            taken.push(Rect::centered_at(at, size(px(16.), px(16.))));
            continue;
        }
        if !held {
            tag.says[0].1.clear();
        }
        tags.push(tag);
    }

    let mut grips = [
        (
            MAXIMUM,
            maximum,
            Up,
            limit_pull(MAXIMUM, "maximum", maximum),
        ),
        (
            MINIMUM,
            minimum,
            Up,
            limit_pull(MINIMUM, "minimum", minimum),
        ),
        (CENTER, center, Across, center_pull),
        (CURVE, curve, Up, curve_pull),
    ];
    grips.sort_by_key(|(id, ..)| params.holds(*id));
    let names = names(tags, taken.into_iter().map(local).collect()).size_full();
    div()
        .child(placed(canvas).child(names))
        .children(grips.map(|(_, at, way, pull)| look::grip_at(params, at, way, pull)))
}

fn limit_pull(id: u16, name: &str, from: Pos) -> Pull {
    Pull::to(name.into(), vec![id], from, move |at| {
        let value = 1. + (228. - f32::from(at.y)) * 126. / 138.;
        vec![(id, f64::from(value.round()))]
    })
}

fn curve_pull(values: BTreeMap<u16, f64>, key: u8, from: Pos) -> Pull {
    let before = number(&values, CURVE);
    let outputs = OnceCell::new();
    Pull::to("curve".into(), vec![CURVE], from, move |at| {
        let outputs = outputs.get_or_init(|| {
            let mut values = values.clone();
            std::array::from_fn(|n| {
                values.insert(CURVE, n as f64 - 100.);
                touch(&values, key, 64)
            })
        });
        vec![(CURVE, curve_for(outputs, at.y.into(), before))]
    })
}

fn taken(pairs: &[Pair], curve: &[(u8, u8)]) -> Vec<Rect> {
    let mut taken: Vec<_> = (KEPT - pairs.len()..)
        .zip(pairs)
        .flat_map(|(n, &pair)| [input_bar(n, pair), output_bar(n, pair)].map(live::bounds))
        .collect();
    let diagonal = [(1, 1), (127, 127)];
    for ends in diagonal.windows(2).chain(curve.windows(2)) {
        let [a, b] = [ends[0], ends[1]];
        let ((x0, y0), (x1, y1)) = (curve_point(a.0, a.1), curve_point(b.0, b.1));
        let pieces = ((x1 - x0).max((y1 - y0).abs()) / 6.).ceil().max(1.) as usize;
        for n in 0..pieces {
            let part = n as f32 / pieces as f32;
            let next = (n + 1) as f32 / pieces as f32;
            let x = x0 + (x1 - x0) * part;
            let edge = x0 + (x1 - x0) * next;
            let y = y0 + (y1 - y0) * part;
            let end = y0 + (y1 - y0) * next;
            taken.push(live::bounds((
                x - 1.,
                y.min(end) - 1.,
                edge - x + 2.,
                (end - y).abs() + 2.,
            )));
        }
    }
    taken.extend(
        [(46., 62.), (110., 62.), (174., 190.)]
            .map(|(x, width)| live::bounds((x, AXIS - 9., width, 18.))),
    );
    taken
}
