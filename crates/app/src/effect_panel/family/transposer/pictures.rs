//! The two keyboards, their routes and the fixed semitone ruler.

use super::*;
use crate::effect_panel::pull::Pull;
use crate::widgets::parameters::Parameters;
use drawing::{Shape, made_for, ringed_spot, spot};
use gpui::{Canvas, RenderOnce, TextRun, canvas, rgba};
use look::{DIM, GREEN, INK, signal};
use midi::{PALE, STRONG, Sheet, bow, far_middle};
use parts::notes::{Look, Marks, Touch};
use std::rc::Rc;

const ABOVE: Frame = (28., 108., 504., 68.);
const BETWEEN: Frame = (28., 176., 504., 54.);
pub(super) const BELOW: Frame = (28., 230., 504., 68.);
pub(super) const KEYBOARD: Frame = (28., 108., 504., 190.);
const RIGHT: f32 = 532.;
pub(super) const RULER_Y: f32 = 310.;
pub(super) const RULER: Frame = (28., 305., 504., 10.);
const SILVER: u32 = 0xc4cbca;

pub(super) fn ruler_x(semitones: i32) -> f32 {
    280. + 10.5 * semitones as f32
}

pub(super) fn marks_below(map: &Map) -> Marks {
    let keys = map.lower();
    let tones = keys.from..keys.from + keys.count;
    let tones = tones.filter(|&key| map.setting.contains(i32::from(key)));
    let root = |&key: &u8| !map.setting.own && key % 12 == map.setting.root;
    Marks {
        dots: tones.clone().filter(root).collect(),
        lit: tones.map(|key| (key, Look::Tone)).collect(),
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
            let mut shapes = UPPER.draw(sheet.rect(ABOVE), &Marks::default(), on);
            shapes.extend(map.lower().draw(sheet.rect(BELOW), &marks_below(&map), on));
            for key in FROM..FROM + COUNT {
                shapes.extend(route_shapes(sheet, &map, key, on));
            }
            shapes
        }),
    }
}

#[derive(Clone, Copy)]
pub(super) struct Lit {
    pub from: u8,
    pub to: Option<i16>,
    pub lower: Option<u8>,
    pub named: bool,
    corrected: bool,
}

impl Lit {
    pub fn of(way: Way, keys: Keys, sounds: bool) -> Self {
        const END: u8 = FROM + COUNT;
        let key = way.note.key;
        let from = match key {
            ..FROM => FROM + key % 12,
            END.. => FROM + 12 + key % 12,
            _ => key,
        };
        let shift = i16::from(from) - i16::from(key);
        let to = way.to.map(|to| i16::from(to) + shift);
        let lower = to.filter(|&to| {
            let first = i16::from(keys.from);
            sounds && (first..first + i16::from(keys.count)).contains(&to)
        });
        Self {
            from,
            to,
            lower: lower.map(|key| key as u8),
            named: shift == 0,
            corrected: way.corrected,
        }
    }
}

fn lit_keys(lit: &[Lit], key: impl Fn(&Lit) -> Option<u8>) -> (Vec<u8>, Vec<u8>) {
    let mut keys = Vec::new();
    let mut named = Vec::new();
    for route in lit {
        let Some(key) = key(route) else {
            continue;
        };
        if !keys.contains(&key) {
            keys.push(key);
        }
        if route.named && !named.contains(&key) {
            named.push(key);
        }
    }
    (keys, named)
}

pub(super) fn playing(map: &Map, lit: Vec<Lit>, on: bool) -> Picture {
    let lower = map.lower();
    let (above, named_above) = lit_keys(&lit, |route| Some(route.from));
    let (below, named_below) = lit_keys(&lit, |route| route.lower);
    let root = (!map.setting.own && map.setting.tones != 0).then_some(map.setting.root);
    let dots = below
        .iter()
        .copied()
        .filter(|key| root == Some(key % 12))
        .collect();
    let routes = lit.iter().flat_map(|route| {
        [
            f64::from(route.from),
            route.to.map_or(-256., f64::from),
            route.lower.map_or(-1., f64::from),
            f64::from(u8::from(route.named)),
            f64::from(u8::from(route.corrected)),
        ]
    });
    let of = if lit.is_empty() {
        Vec::new()
    } else {
        [f64::from(lower.from), root.map_or(-1., f64::from)]
            .into_iter()
            .chain(routes)
            .collect()
    };
    let marks = |keys: Vec<u8>, look| keys.into_iter().map(|key| (key, look)).collect();
    let above = Marks {
        lit: marks(above, Look::Pressed),
        ..Marks::default()
    };
    let below = Marks {
        lit: marks(below, Look::Sounds),
        dots,
        ..Marks::default()
    };
    Picture {
        at: KEYBOARD,
        of,
        draw: Box::new(move |b| {
            let sheet = Sheet::new(b, KEYBOARD, RIGHT);
            let mut shapes = UPPER.highlights(sheet.rect(ABOVE), &above, &named_above, on);
            shapes.extend(lower.highlights(sheet.rect(BELOW), &below, &named_below, on));
            for route in &lit {
                shapes.extend(connection(sheet, lower, *route, true, on));
            }
            shapes
        }),
    }
}

pub(super) fn route_shapes(sheet: Sheet, map: &Map, key: u8, on: bool) -> Vec<Shape> {
    let Route { to, corrected } = map.route(key);
    let route = Lit {
        from: key,
        to: to.map(i16::from),
        lower: None,
        corrected,
        named: true,
    };
    connection(sheet, map.lower(), route, false, on)
}

fn connection(sheet: Sheet, lower: Keys, route: Lit, bright: bool, on: bool) -> Vec<Shape> {
    let start = far_middle(UPPER, ABOVE, i16::from(route.from));
    let ink = match (bright, route.corrected || route.to.is_none()) {
        (false, false) => GREEN,
        (false, true) => SILVER,
        (true, false) => PALE,
        (true, true) => INK,
    };
    let width = if bright { 2.5 } else { 1.25 };
    let color = signal(on, ink).opacity(if bright { 1. } else { 0.65 });
    let Some(to) = route.to else {
        let cross = sheet.bar((start - 4., 198., 8., 2.), 0., color);
        let down = sheet.line(&[(start, BETWEEN.1), (start, 199.)], width, color);
        return down.into_iter().chain(cross).collect();
    };

    let end = far_middle(lower, BELOW, to);
    let line = sheet.line(&bow(BETWEEN, [start, end]), width, color);
    let foot = route.lower.map(|_| {
        let at = sheet.at(end, BELOW.1 - 3.);
        ringed_spot(at, 2.75, 1.5, signal(on, PALE))
    });
    line.into_iter().chain(foot.into_iter().flatten()).collect()
}

pub(super) fn ruler(by: i32, on: bool) -> Picture {
    Picture {
        at: RULER,
        of: vec![f64::from(by), f64::from(u8::from(on))],
        draw: Box::new(move |b| {
            const Y: f32 = RULER_Y;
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

pub(super) fn grip(params: &Parameters) -> Div {
    let x = ruler_x(params.value(BY).round() as i32);
    let at = point(px(x), px(RULER_Y));
    let value = |at: Pos| vec![(BY, f64::from(((f32::from(at.x) - 280.) / 10.5).round()))];
    let pull = Pull::to("transpose".into(), vec![BY], at, value);
    let names_at = (12., 300., 536., 20.);
    let tag_at = at - point(px(names_at.0), px(names_at.1));
    let tag = (params.holds(BY) || params.hand(BY).is_some()).then(|| {
        let name = look::name(params, tag_at, &[BY]);
        placed(names_at).child(parts::tags::names(vec![name], Vec::new()).size_full())
    });
    div()
        .children(tag)
        .child(look::grip_at(params, at, look::Way::Across, pull))
}

pub(super) fn words(
    map: &Map,
    state: State,
    ways: &[Way],
    lit: &[Lit],
    on: bool,
) -> Vec<(Frame, Div)> {
    let row = div()
        .size_full()
        .child(Row::new(map.setting, state, ways, on));
    let mut all = vec![((28., 86., 504., 16.), row)];
    let names = |keys: Keys, frame: Frame, key: fn(&Lit) -> Option<u8>| {
        let (lit, named) = lit_keys(lit, key);
        keys.names_on_dark_with(frame, &named, |key| {
            (!lit.contains(&key) || named.contains(&key)).then(|| name(key))
        })
    };
    all.extend(names(UPPER, ABOVE, |route| Some(route.from)));
    all.extend(names(map.lower(), BELOW, |route| route.lower));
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

#[derive(IntoElement)]
pub(super) struct Row {
    state: State,
    pub pairs: Vec<(String, String)>,
    pub more: Option<String>,
    pub hint: Option<&'static str>,
    on: bool,
}

impl Row {
    pub fn new(setting: Setting, state: State, ways: &[Way], on: bool) -> Self {
        let hint = match (setting.tones, setting.own, setting.by) {
            (0, true, 0) => Some(t!("No Tones · Unchanged")),
            (0, true, _) => Some(t!("No Tones · No Correction")),
            (0, false, _) => Some(t!("Click keys below to set Own Notes")),
            _ => None,
        };
        let pairs = ways
            .iter()
            .take(4)
            .map(|way| (name(way.note.key), way.to.map_or_else(|| "×".into(), name)));
        Self {
            state,
            pairs: pairs.collect(),
            more: (ways.len() > 4).then(|| format!("+{}", ways.len() - 4)),
            hint,
            on,
        }
    }
}

impl RenderOnce for Row {
    fn render(self, w: &mut Window, _: &mut App) -> impl IntoElement {
        let Self {
            state,
            pairs,
            more,
            hint,
            on,
        } = self;
        let word = state.word();
        let hint = hint.filter(|hint| {
            let width = |text: &str, weight| {
                let run = TextRun {
                    len: text.len(),
                    font: gpui::Font {
                        weight,
                        ..crate::widgets::font()
                    },
                    color: rgb(INK).into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line =
                    w.text_system()
                        .shape_line(text.to_owned().into(), px(11.), &[run], None);
                f32::from(line.width)
            };
            let normal = FontWeight::NORMAL;
            let pair_widths = pairs.iter().map(|(from, to)| {
                width(from, FontWeight::SEMIBOLD) + width("→", normal) + width(to, normal) + 8.
            });
            let all = width(word, normal)
                + pair_widths.sum::<f32>()
                + width(hint, normal)
                + more.as_deref().map_or(0., |more| width(more, normal) + 12.);
            all * 1.05 + 12. * (pairs.len() + 1) as f32 <= KEYBOARD.2
        });
        let pale = if on {
            signal(on, PALE)
        } else {
            rgb(DIM).into()
        };
        let pairs = pairs.into_iter().map(|(from, to)| {
            div()
                .flex()
                .flex_none()
                .gap(px(4.))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK))
                        .child(from),
                )
                .child(div().text_color(rgb(DIM)).child("→"))
                .child(div().text_color(pale).child(to))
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
                    .child(look::word(word))
                    .children(pairs)
                    .children(more.map(|n| div().flex_none().text_color(rgb(DIM)).child(n))),
            )
            .children(hint.map(|hint| look::word(hint).flex_none()))
    }
}

pub(super) fn lower_control(panel: &Panel, map: &Map, cx: &Context<Panel>) -> Div {
    let keys = map.lower();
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
    let key = keys.from + panel.own::<Transposer>(cx).cursor;
    let says = if map.setting.tone_is_on(key) {
        t!("in the scale")
    } else {
        t!("not in the scale")
    };
    let reader = [t!("Edit scale"), &name(key), says].join(t!(", " as list));
    let view = cx.weak_entity();
    let menu = move |key, at, cx: &mut App| {
        view.update(cx, |panel, cx| {
            cx.emit(PanelEvent::OpenMenu {
                slot: panel.data.slot,
                knob: tone_id(key),
                at,
            });
        })
        .ok();
    };
    let touch = Touch {
        id: "touch-transposer",
        keys,
        cursor: Some(key),
        menu: Some(Rc::new(menu)),
        play: midi::touched(switch_tone, cx),
    };
    midi::board(
        panel,
        BELOW,
        (EDIT_SCALE, reader),
        &TONES,
        touch,
        type_scale,
        cx,
    )
    .children(edge)
    .children(marks)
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
