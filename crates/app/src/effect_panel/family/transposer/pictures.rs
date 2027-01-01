//! The two keyboards, their routes and the fixed semitone ruler.

use super::*;
use drawing::{Shape, made_for, spot};
use gpui::{Canvas, canvas, rgba};
use look::{DIM, GREEN, INK, signal};
use midi::{PALE, STRONG, Sheet, bow, far_middle};
use parts::notes::{Look, Marks};

const ABOVE: Frame = (28., 108., 504., 68.);
const BETWEEN: Frame = (28., 176., 504., 54.);
const BELOW: Frame = (28., 230., 504., 68.);
pub(super) const KEYBOARD: Frame = (28., 108., 504., 190.);
const RIGHT: f32 = 532.;
pub(super) const RULER: Frame = (28., 305., 504., 10.);
const SILVER: u32 = 0xc4cbca;

/// Also the zero and the ends of the coming grip.
pub(super) fn ruler_x(semitones: i32) -> f32 {
    280. + 10.5 * semitones as f32
}

pub(super) fn example_out(map: &Map) -> Vec<u8> {
    EXAMPLE
        .into_iter()
        .filter_map(|key| map.route(key).to)
        .collect()
}

pub(super) fn marks_below(map: &Map) -> Marks {
    let keys = map.lower();
    let lit = example_out(map).into_iter().map(|key| (key, Look::Sounds));
    let tones = keys.from..keys.from + keys.count;
    let tones = tones.filter(|&key| map.setting.contains(i32::from(key)));
    let root = |&key: &u8| !map.setting.own && key % 12 == map.setting.root;
    Marks {
        dots: tones.clone().filter(root).collect(),
        lit: lit.chain(tones.map(|key| (key, Look::Tone))).collect(),
        ..Marks::default()
    }
}

pub(super) fn keyboards(map: &Map, on: bool) -> Picture {
    let map = map.clone();
    let keys = [
        f64::from(map.lower_from),
        f64::from(map.setting.root),
        f64::from(map.setting.tones),
        f64::from(u8::from(map.setting.own)),
        f64::from(u8::from(on)),
    ];
    let routes = map.routes.iter().flat_map(|route| {
        [
            route.to.map_or(-1., f64::from),
            f64::from(u8::from(route.corrected)),
        ]
    });
    Picture {
        at: KEYBOARD,
        of: keys.into_iter().chain(routes).collect(),
        draw: Box::new(move |b| {
            let sheet = Sheet::new(b, KEYBOARD, RIGHT);
            let above = Marks {
                lit: EXAMPLE.map(|key| (key, Look::Pressed)).into(),
                ..Marks::default()
            };
            let mut below = marks_below(&map);
            let lit = example_out(&map);
            let is_named_sharp = |key| matches!(key % 12, 1 | 3 | 6 | 8 | 10) && lit.contains(&key);
            let named_roots: Vec<_> = below
                .dots
                .iter()
                .copied()
                .filter(|&key| is_named_sharp(key))
                .collect();
            below.dots.retain(|&key| !is_named_sharp(key));
            let lower = map.lower();
            let lower_bounds = sheet.rect(BELOW);
            let mut shapes = UPPER.draw(sheet.rect(ABOVE), &above, on);
            shapes.extend(lower.draw(lower_bounds, &below, on));
            // A lit sharp has a name at its foot. Put its root dot above it as on a lit natural.
            for key in named_roots {
                if let Some(rect) = lower.place(lower_bounds, key) {
                    let at = point(rect.center().x, rect.bottom() - px(21.));
                    shapes.extend(spot(at, 2., rgb(0x101213)));
                }
            }
            for key in FROM..FROM + COUNT {
                shapes.extend(route_shapes(sheet, &map, key, false, on));
            }
            for key in EXAMPLE {
                shapes.extend(route_shapes(sheet, &map, key, true, on));
            }
            shapes
        }),
    }
}

pub(super) fn route_shapes(sheet: Sheet, map: &Map, key: u8, bright: bool, on: bool) -> Vec<Shape> {
    let Route { to, corrected } = map.route(key);
    let start = far_middle(UPPER, ABOVE, key);
    let ink = match (bright, corrected || to.is_none()) {
        (false, false) => GREEN,
        (false, true) => SILVER,
        (true, false) => PALE,
        (true, true) => INK,
    };
    let width = if bright { 2.5 } else { 1.25 };
    let color = signal(on, ink).opacity(if bright { 1. } else { 0.65 });
    let Some(to) = to else {
        let cross = sheet.bar((start - 4., 198., 8., 2.), 0., color);
        let down = sheet.line(&[(start, BETWEEN.1), (start, 199.)], width, color);
        return down.into_iter().chain(cross).collect();
    };

    let lower = map.lower();
    let end = far_middle(lower, BELOW, to);
    let line = sheet.line(&bow(BETWEEN, [start, end]), width, color);
    let seen = (lower.from..lower.from + lower.count).contains(&to);
    let foot = (bright && seen).then(|| {
        let at = sheet.at(end, BELOW.1 - 3.);
        let dark = spot(at, 4.25, rgb(0x101213));
        [dark, spot(at, 2.75, signal(on, PALE))]
    });
    let foot = foot.into_iter().flatten().flatten();
    line.into_iter().chain(foot).collect()
}

pub(super) fn ruler(by: i32, on: bool) -> Picture {
    Picture {
        at: RULER,
        of: vec![f64::from(by), f64::from(u8::from(on))],
        draw: Box::new(move |b| {
            const Y: f32 = 310.;
            let sheet = Sheet::new(b, RULER, RIGHT);
            let base = sheet.line(&[(ruler_x(-24), Y), (ruler_x(24), Y)], 1., rgba(STRONG));
            let ticks = (-24..=24).filter_map(|n| {
                let (h, color) = if n % 12 == 0 {
                    (5., rgb(SILVER).into())
                } else {
                    (2., rgba(0xffffff46))
                };
                sheet.upright(ruler_x(n) - 0.5, [Y - h, Y + h], color)
            });
            let value = (by != 0)
                .then(|| sheet.line(&[(ruler_x(0), Y), (ruler_x(by), Y)], 2., signal(on, GREEN)))
                .flatten();
            base.into_iter().chain(ticks).chain(value).collect()
        }),
    }
}

pub(super) fn words(map: &Map, on: bool) -> Vec<(Frame, Div)> {
    let mut all = vec![((28., 86., 504., 16.), example_row(map, on))];
    all.extend(UPPER.names_on_dark_with(ABOVE, &EXAMPLE, name));
    all.extend(
        map.lower()
            .names_on_dark_with(BELOW, &example_out(map), name),
    );
    all.extend([-24, -12, 0, 12, 24].map(|n| {
        let word = div()
            .w_full()
            .text_center()
            .text_size(px(11.))
            .text_color(rgb(if n == 0 { INK } else { DIM }))
            .child(signed(n));
        ((ruler_x(n) - 16., 318., 32., 16.), word)
    }));
    all
}

fn example_row(map: &Map, on: bool) -> Div {
    let hint = match (map.setting.tones, map.setting.own, map.setting.by) {
        (0, true, 0) => Some(t!("No Tones · Unchanged")),
        (0, true, _) => Some(t!("No Tones · No Correction")),
        (0, false, _) => Some(t!("Click keys below to set Own Notes")),
        _ => None,
    };
    let pairs = EXAMPLE.into_iter().map(|from| {
        let to = map.route(from).to.map_or_else(|| "×".into(), name);
        div()
            .flex()
            .flex_none()
            .gap(px(4.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(INK))
                    .child(name(from)),
            )
            .child(div().text_color(rgb(DIM)).child("→"))
            .child(
                div()
                    .text_color(if on {
                        signal(on, PALE)
                    } else {
                        rgb(DIM).into()
                    })
                    .child(to),
            )
    });
    div()
        .flex()
        .size_full()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .text_size(px(11.))
        .whitespace_nowrap()
        .child(
            div()
                .flex()
                .flex_none()
                .gap(px(12.))
                .child(look::word(t!("Example")))
                .children(pairs),
        )
        .children(hint.map(|hint| look::word(hint).min_w_0().truncate()))
}

pub(super) fn lower_control(panel: &Panel, keys: Keys, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let local = (0., 0., BELOW.2, BELOW.3);
    let places = || keys.places(live::bounds(local));
    let held: Vec<_> = places()
        .filter_map(|(key, _, _)| params.hand(tone_id(key)).map(|_| key))
        .collect();
    let edge = (!held.is_empty()).then(|| {
        canvas(
            |_, _, _| (),
            move |b, (), w, _| {
                let edges = made_for(w.scale_factor(), || {
                    held.iter()
                        .filter_map(|&key| keys.hand_edge(b, key, look::VIOLET))
                        .collect::<Vec<_>>()
                });
                for (path, color) in edges {
                    w.paint_path(path, color);
                }
            },
        )
        .absolute()
        .inset_0()
    });
    let marks = places().flat_map(|(key, _, b)| {
        let id = tone_id(key);
        let [middle, right, foot] = [b.center().x, b.right(), b.bottom()].map(f32::from);
        let dot = look::automation(params, id, on)
            .map(|dot| placed((right - 8., foot - 23., 5., 5.)).child(dot));
        let tag = look::hand_tag(params, id).map(|tag| {
            let x = (middle - 16.).clamp(0., BELOW.2 - 56.);
            placed((x, foot - 29., 56., 14.)).flex().child(tag)
        });
        [dot, tag].into_iter().flatten()
    });
    let board = midi::board_stop(
        panel,
        "transposer-keys",
        t!("Edit scale").into(),
        &TONES,
        cx,
    )
    .role(gpui::Role::Group)
    .children(edge)
    .children(marks);
    placed(BELOW).child(board)
}

pub(super) fn outside_icon(item: usize, ink: gpui::Hsla) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |b, (), w, _| {
            const AT: Frame = (0., 0., 34., 15.);
            let sheet = Sheet::new(b, AT, AT.2);
            let draw = || {
                let tracks =
                    [2.5, 13.5].map(|y| sheet.line(&[(11., y), (31., y)], 1., ink.opacity(0.55)));
                let note = spot(sheet.at(5., 7.5), 2., ink);
                let way = if item == 2 {
                    [
                        sheet.line(&[(15., 5.), (20., 10.)], 1.5, ink),
                        sheet.line(&[(20., 5.), (15., 10.)], 1.5, ink),
                    ]
                } else {
                    let y = if item == 0 { 13. } else { 2. };
                    [
                        sheet.line(&[(7., 7.5), (13., 7.5), (23., y)], 1., ink),
                        spot(sheet.at(24., y), 2., ink),
                    ]
                };
                tracks
                    .into_iter()
                    .chain([note])
                    .chain(way)
                    .flatten()
                    .collect::<Vec<_>>()
            };
            for (path, color) in made_for(w.scale_factor(), draw) {
                w.paint_path(path, color);
            }
        },
    )
}
