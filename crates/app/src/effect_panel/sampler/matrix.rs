//! The Sampler's modulation routes, their single keyboard stop and their motion.

use super::live::Sounding;
use super::modulation::{self, ENV_COLOR, LFOS, Motion};
use super::tiles::Amp;
use super::*;
use drawing::{Shape, rounded, spot, straight};
use family::live::{Picture, bounds};
use gpui::{FontWeight, Hsla, Modifiers};
use moss_project_session::sampler::{View, level_from, source_range};
use parts::look::{DIM, INK, VIOLET, signal};
use pull::Pull;
use std::rc::Rc;
use widgets::parameters::{Press, centered};

const SOURCES: usize = 8;
const TARGETS: usize = 5;
/// Up to this source they swing.
const RANDOM: usize = 2;
const LEVEL: usize = 2;
const START: usize = 4;
const TRACK: f32 = 66.;
const INSET: f32 = 10.;
const BROWSER: f32 = 446.;

pub(super) fn id(source: usize, target: usize) -> Option<u16> {
    if source >= SOURCES || target >= TARGETS {
        return None;
    }
    if (source, target) == (5, 1) {
        return Some(KEY_TRACK);
    }
    let id = 7000 + 10 * source as u16 + target as u16;
    Face::Instrument(Instrument::Sampler)
        .parameter(id)
        .map(|_| id)
}

pub(super) fn used(values: &BTreeMap<u16, f64>, source: usize) -> bool {
    (0..TARGETS)
        .filter_map(|target| id(source, target))
        .any(|id| values.get(&id).is_some_and(|&amount| amount != 0.))
}

pub(super) fn source_name(source: usize) -> &'static str {
    [
        t!("LFO 1"),
        t!("LFO 2"),
        t!("Random"),
        t!("Mod Env"),
        t!("Velocity"),
        t!("Key"),
        t!("Mod Wheel"),
        t!("Pressure"),
    ][source]
}

pub(super) fn source_color(on: bool, source: usize) -> Hsla {
    let color = match source {
        0..=1 => LFOS[source].color,
        3 => ENV_COLOR,
        _ => 0xcdd3d4,
    };
    signal(on, color)
}

pub(super) fn amount_text(source: usize, target: usize, amount: f64) -> String {
    let magnitude = amount.abs();
    let digits = match target {
        0 | 1 if magnitude < 1. => 2,
        0..=2 if magnitude < 10. => 1,
        _ => 0,
    };
    let number = format!("{magnitude:.digits$}");
    let number = if digits == 0 {
        &number
    } else {
        number.trim_end_matches('0').trim_end_matches('.')
    };
    let sign = if amount == 0. || (source, target) == (5, 1) {
        ""
    } else {
        match source {
            0..=RANDOM if target != LEVEL => "±",
            0..=RANDOM => "−",
            _ if amount < 0. => "−",
            _ => "+",
        }
    };
    let value = format!("{sign}{number}");
    match target {
        0 | 1 if (source, target) != (5, 1) => format!("{value} {}", t!("st" as short)),
        2 => t!("{db} dB", db = value),
        _ => t!("{value} %", value),
    }
}

/// From where to where a source takes its target. An LFO and Random swing to both sides, but Level
/// only goes down, whatever its source is.
pub(super) fn reach(source: usize, target: usize, amount: f64) -> [f64; 2] {
    let far = amount.abs();
    match (source, target) {
        (_, LEVEL) => [-far, 0.],
        (0..=RANDOM, _) => [-far, far],
        _ => [0., amount],
    }
}

fn title(target: usize) -> &'static str {
    [
        t!("Pitch"),
        t!("Cutoff"),
        t!("Level"),
        t!("Pan"),
        t!("Start Offset"),
    ][target]
}

fn full_name(source: usize, target: usize) -> String {
    let source = source_name(source);
    let target = title(target);
    t!("{source} to {target}", source, target)
}

pub(super) fn notes(shown: &Shown, notes: &mut BTreeMap<u16, Note>) {
    for cell in cells(LOW_PAGE, false) {
        let Cell {
            id, source, target, ..
        } = cell;
        let amount = shown.values[&id];
        let note = notes.entry(id).or_default();
        if id != KEY_TRACK {
            note.says = Some(amount_text(source, target, amount));
        }
        let negative = amount < 0.;
        note.typed = Some(Rc::new(move |text| read_amount(cell, negative, text)));
    }
}

fn read_amount(cell: Cell, negative: bool, text: &str) -> Option<f64> {
    let p = parameter(cell.id);
    if cell.source > RANDOM {
        return p.parse(text);
    }
    let text = text.trim();
    let sign = match text.chars().next() {
        Some('+') => 1.,
        Some('-' | '−') if cell.target != LEVEL => -1.,
        _ if negative => -1.,
        _ => 1.,
    };
    let text = text.strip_prefix('±').unwrap_or(text);
    Some(p.clamp(p.parse_unclamped(text)?.abs() * sign))
}

/// Where a source holds its target now, if the sound says that and can move there.
pub(super) fn moved(
    source: usize,
    target: usize,
    amount: f64,
    now: &View,
    motion: &Motion,
) -> Option<f64> {
    // `level` has Fade In already, but that makes the amount smaller.
    let (level, fade) = match source {
        0..=1 => motion.lfos[source]
            .swing
            .map(|swing| (swing.level, swing.fade))?,
        3 if now.count > 0 => (now.envelopes[2].level, 1.),
        _ => return None,
    };
    let (level, fade) = (f64::from(level), f64::from(fade));
    match target {
        // A note reads it once, when it begins.
        START => None,
        LEVEL if fade == 0. => Some(0.),
        LEVEL => Some(level_from(source, level / fade, amount * fade)),
        _ => Some(amount * level),
    }
}

#[derive(Clone, Copy)]
struct Cell {
    id: u16,
    source: usize,
    target: usize,
    at: Frame,
    high: f32,
}

fn rows(layout: Layout) -> (f32, f32) {
    if is_low(layout) {
        (97., 24.)
    } else {
        (122., 37.)
    }
}

fn cells(layout: Layout, browsing: bool) -> impl Iterator<Item = Cell> {
    let (top, step) = rows(layout);
    (0..SOURCES).flat_map(move |source| {
        (0..TARGETS).filter_map(move |target| {
            let x = 208. + 133. * target as f32;
            let y = top + step * source as f32;
            let high: f32 = if is_low(layout) { 20. } else { 30. };
            let hit = high.max(24.);
            let id = id(source, target)?;
            let at = (x, y + (step - hit) * 0.5, 128., hit);
            (!browsing || x + at.2 <= BROWSER).then_some(Cell {
                id,
                source,
                target,
                at,
                high,
            })
        })
    })
}

fn chosen(panel: &Panel, cells: &[Cell], cx: &App) -> u16 {
    let route = panel.own::<Sounding>(cx).route.get();
    let params = panel.parameters.read(cx);
    cells
        .iter()
        .find(|cell| Some(cell.id) == route)
        .or_else(|| cells.iter().find(|cell| params.value(cell.id) != 0.))
        .unwrap_or(&cells[0])
        .id
}

pub(super) fn choose(panel: &mut Panel, id: u16, cx: &mut Context<Panel>) {
    panel.tell(cx, |own: &mut Sounding| own.route.set(Some(id)));
}

pub(super) fn focus(panel: &Panel, id: u16, w: &mut Window, cx: &mut App) {
    panel
        .parameters
        .update(cx, |params, cx| params.give_keys(id, w, cx));
}

pub(super) fn controls(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let browsing = panel.is_browsing();
    let cells: Vec<_> = cells(layout, browsing).collect();
    let chosen = chosen(panel, &cells, cx);
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let top = if is_low(layout) { 80. } else { 102. };
    let heads = (0..TARGETS).filter_map(|target| {
        let x = 208. + 133. * target as f32;
        if browsing && x + 128. > BROWSER {
            return None;
        }
        let used = cells
            .iter()
            .any(|cell| cell.target == target && params.value(cell.id) != 0.);
        let head = centered()
            .size_full()
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD);
        Some(
            parts::placed((x, top, 128., 16.)).child(
                head.text_color(rgb(if used { INK } else { DIM }))
                    .child(title(target)),
            ),
        )
    });
    let (start, step) = rows(layout);
    let labels = (0..SOURCES).map(|source| {
        let y = start + (source as f32 + 0.5) * step;
        let color = if used(params.values(), source) {
            source_color(on, source)
        } else {
            rgb(DIM).into()
        };
        let label = div()
            .text_size(px(12.))
            .text_color(color)
            .font_weight(FontWeight::SEMIBOLD);
        parts::placed((97., y - 12., 106., 24.))
            .flex()
            .items_center()
            .child(label.child(source_name(source)))
    });
    div().children(heads).children(labels).children(
        cells
            .iter()
            .copied()
            .map(|cell| cell.control(params, cell.id == chosen, on, layout, cx)),
    )
}

impl Cell {
    fn x(self, value: f64) -> f32 {
        INSET + TRACK * parameter(self.id).to_unit(value).clamp(0., 1.) as f32
    }

    fn control(
        self,
        params: &Parameters,
        chosen: bool,
        on: bool,
        layout: Layout,
        cx: &Context<Panel>,
    ) -> Div {
        let Self {
            id,
            source,
            target,
            at,
            high,
        } = self;
        let value = params.value(id);
        let frame = parts::placed(at);
        if let Some(editor) = params.editor(id) {
            return frame.child(centered().size_full().child(editor));
        }
        let used = value != 0.;
        let color = source_color(on, source);
        let hand = params.hand(id).is_some();
        let ink = if hand { VIOLET } else { color };
        let face = div().relative().size_full().cursor(CursorStyle::OpenHand);
        let well = centered()
            .w_full()
            .h(px(high))
            .relative()
            .rounded(px(5.))
            .group("modulation-route")
            .when(hand, |face| face.border_1().border_color(VIOLET))
            .hover(|face| face.bg(color.opacity(0.08)));
        let value_text = amount_text(source, target, value);
        let word = parts::placed((64., 0., 56., high))
            .flex()
            .items_center()
            .justify_end()
            .text_color(ink)
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .when(!used, |word| {
                word.opacity(0.)
                    .group_hover("modulation-route", |s| s.opacity(1.))
            })
            .child(value_text.clone());
        let well = well.child(word);
        let face = face
            .child(centered().size_full().child(well))
            .children(params.hand_over_corner(id, 8.));
        let name = full_name(source, target);
        let p = parameter(id);
        let unit = p.to_unit(value);
        let pull = Pull::to(
            format!("route-{id}"),
            vec![id],
            Pos::default(),
            move |travel| {
                let way = f64::from((travel.x - travel.y) / px(160.));
                let value = if way == 0. {
                    value
                } else {
                    p.from_unit((unit + way).clamp(0., 1.))
                };
                vec![(id, value)]
            },
        )
        .says(format!("{name} · {value_text}"));
        let pull = if chosen { pull.with_own_keys() } else { pull };
        let grip = params
            .handle(face, pull)
            .aria_label(name)
            .aria_value(value_text)
            .capture_any_mouse_down(cx.listener(move |panel, e: &MouseDownEvent, w, cx| {
                choose(panel, id, cx);
                focus(panel, id, w, cx);
                if e.button == MouseButton::Left && e.modifiers.alt && !widgets::wants_menu(e) {
                    cx.stop_propagation();
                    panel
                        .parameters
                        .update(cx, |params, cx| params.write(id, 0., cx));
                }
            }));
        let keys = cx.listener(move |panel, event: &KeyDownEvent, w, cx| {
            self.key(panel, layout, event, w, cx)
        });
        frame.on_key_down(keys).child(grip)
    }

    fn track(self, b: Rect, amount: f64, color: Hsla) -> Vec<Shape> {
        let y = b.center().y;
        let at = |x| point(b.left() + px(x), y);
        let tick = |x, color| {
            let mid = at(x);
            let ends = [mid - point(px(0.), px(4.)), mid + point(px(0.), px(4.))];
            straight(&ends, 1., color)
        };
        if amount == 0. {
            return tick(64., rgb(0x505759).into()).into_iter().collect();
        }
        let start = self.x(0.);
        let ends = reach(self.source, self.target, amount);
        let [from, to] = ends.map(|end| self.x(end));
        // Only amounts with decimals say more, and those are near the middle.
        let says = amount_text(self.source, self.target, amount);
        let room = 128. - 13. - 6.6 * says.chars().count() as f32;
        let end = room.min(INSET + TRACK);
        let bare = straight(&[at(INSET), at(end)], 3., color.opacity(0.22));
        let bar = straight(&[at(from), at(to)], 3., color.opacity(0.82));
        let tick = tick(start, color.opacity(0.75));
        let grip = |x| [spot(at(x), 4.2, rgb(0x101213)), spot(at(x), 3.2, color)];
        [bare, bar, tick]
            .into_iter()
            .chain(
                ends.into_iter()
                    .filter(|end| *end != 0.)
                    .flat_map(|end| grip(self.x(end))),
            )
            .flatten()
            .collect()
    }

    fn key(
        self,
        panel: &mut Panel,
        layout: Layout,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Panel>,
    ) {
        let key = &event.keystroke;
        let bare = key.modifiers == Modifiers::none();
        let press = Press::of(event, cx);
        let zero = bare && matches!(key.key.as_str(), "0" | "delete" | "backspace");
        let typed = bare
            && matches!(
                key.key.as_str(),
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "-"
            );
        if press.is_none() && !zero && !typed {
            return;
        }
        cx.stop_propagation();
        let set = panel.parameters.clone();
        if set.read(cx).pulls() {
            return;
        }
        if let Some(Press::Step { across, up, .. }) = press {
            let off = if across != 0 { (0, across) } else { (-up, 0) };
            let mut row = self.source;
            let mut col = self.target;
            let browsing = panel.is_browsing();
            while let Some((r, c)) = row
                .checked_add_signed(off.0.into())
                .zip(col.checked_add_signed(off.1.into()))
            {
                if r >= SOURCES || c >= TARGETS {
                    break;
                }
                (row, col) = (r, c);
                if let Some(next) =
                    cells(layout, browsing).find(|cell| (cell.source, cell.target) == (r, c))
                {
                    choose(panel, next.id, cx);
                    focus(panel, next.id, w, cx);
                    break;
                }
            }
        } else if typed {
            set.update(cx, |params, cx| {
                params.type_from(self.id, key.key.to_string(), w, cx)
            });
        } else if zero {
            set.update(cx, |params, cx| params.write(self.id, 0., cx));
        } else if let Some(press) = press {
            let at = bounds(self.at).center();
            set.update(cx, |params, cx| params.apply(self.id, press, at, w, cx));
        }
    }
}

pub(super) fn pictures(shown: &Shown, now: &View, motion: &Motion, layout: Layout) -> [Picture; 2] {
    let (top, step) = rows(layout);
    let small = is_low(layout);
    let on = shown.is_on;
    let at = (0., 0., layout.width, top + step * SOURCES as f32);
    let amounts = shown.heard;
    let waves = LFOS.map(|lfo| lfo.wave(amounts));
    let used: [bool; SOURCES] = std::array::from_fn(|i| used(amounts, i));
    let cycles = [0, 1].map(|i| {
        let trace = if on && used[i] {
            motion.lfos[i]
        } else {
            modulation::Trace::default()
        };
        let (random, offset) = trace.cycle(waves[i]);
        let fade = LFOS[i].cycles(amounts, shown.song.bpm, motion.bar);
        (if waves[i].is_random() { random } else { 0. }, offset, fade)
    });
    let values = modulation::ENV.map(|id| amounts[&id]);
    let wells: Vec<_> = cells(layout, false)
        .map(|cell| (cell, amounts[&cell.id]))
        .collect();
    let of = LFOS
        .into_iter()
        .flat_map(|lfo| lfo.picture_numbers(amounts))
        .chain(values)
        .chain(
            cycles
                .into_iter()
                .flat_map(|(random, offset, fade)| [random.into(), offset, fade]),
        )
        .chain(used.map(|on| on as u8 as f64))
        .chain(wells.iter().map(|(_, value)| *value))
        .chain([on as u8 as f64])
        .collect();
    let thumb = move |source: usize| {
        let high = if small { 20. } else { 24. };
        bounds((
            24.,
            top + (source as f32 + 0.5) * step - high * 0.5,
            62.,
            high,
        ))
    };
    let env_box = modulation::inside(thumb(3), 2., 0.);
    let env_values = modulation::ENV.into_iter().zip(values).collect();
    let env = Amp::thumbnail(
        &env_values,
        (
            f32::from(env_box.size.width),
            f32::from(env_box.size.height),
        ),
    );
    let draw = move |b: Rect| {
        let mut shapes = Vec::new();
        for source in 0..SOURCES {
            if source > 0 {
                let y = b.top() + px(top + source as f32 * step);
                let edge = [point(b.left() + px(24.), y), point(b.right() - px(27.), y)];
                shapes.extend(straight(&edge, 1., rgb(0x1c201f)));
            }
            let mut frame = thumb(source);
            frame.origin += b.origin;
            shapes.extend(rounded(frame, px(5.), rgb(0x0c0f0f)));
            let field = modulation::inside(frame, 4., 4.);
            let ink = source_color(on, source).opacity(if used[source] { 1. } else { 0.55 });
            match source {
                0..=1 => {
                    let (random, offset, fade) = cycles[source];
                    let line = waves[source].one().line(field, [random; 2], offset, fade);
                    shapes.extend(straight(&line, 1.3, ink));
                }
                3 => {
                    let mut envelope = env_box;
                    envelope.origin += b.origin;
                    shapes.extend(env.shapes(envelope, ink.opacity(0.5), ink));
                }
                _ => shapes.extend(sign(source, field, ink)),
            }
        }
        for &(cell, value) in &wells {
            let ink = source_color(on, cell.source);
            let mut frame = bounds(cell.at);
            frame.origin += b.origin + point(px(0.), px((cell.at.3 - cell.high) * 0.5));
            frame.size.height = px(cell.high);
            let color = if value == 0. {
                rgb(0x0f1112).into()
            } else {
                ink.opacity(0.12)
            };
            shapes.extend(rounded(frame, px(5.), color));
            shapes.extend(cell.track(frame, value, ink));
        }
        shapes
    };
    let mut dots = Vec::new();
    if on {
        for i in 0..2 {
            if let Some(swing) = motion.lfos[i].swing.filter(|_| used[i]) {
                let field = modulation::inside(thumb(i), 4., 4.);
                dots.push((
                    waves[i].one().dot(field, waves[i].phase(swing)),
                    source_color(on, i),
                ));
            }
        }
        if let Some(at) = modulation::env_dot(env_box, env, &now.envelopes[2]) {
            dots.push((at, source_color(on, 3)));
        }
        for cell in cells(layout, false) {
            let amount = amounts[&cell.id];
            let moved = moved(cell.source, cell.target, amount, now, motion);
            if let Some(moved) = moved.filter(|_| amount != 0.) {
                let frame = bounds(cell.at);
                let at = point(frame.left() + px(cell.x(moved)), frame.center().y);
                dots.push((at, source_color(on, cell.source)));
            }
        }
    }
    [
        Picture {
            at,
            of,
            draw: Box::new(draw),
        },
        modulation::dots(at, dots),
    ]
}

fn sign(source: usize, b: Rect, ink: Hsla) -> Vec<Shape> {
    let place = |x: f32, y: f32| point(b.left() + b.size.width * x, b.top() + b.size.height * y);
    let line = |points: &[(f32, f32)]| {
        let points: Vec<_> = points.iter().map(|&(x, y)| place(x, y)).collect();
        straight(&points, 1.3, ink)
    };
    match source {
        2 => straight(&modulation::steps_sign(b), 1.3, ink)
            .into_iter()
            .collect(),
        4 => (0..7)
            .filter_map(|i| {
                let x = (i as f32 + 0.5) / 7.;
                straight(&[place(x, 1. - (i + 1) as f32 / 7.), place(x, 1.)], 3., ink)
            })
            .collect(),
        5 => {
            let key = |x: f32, wide: f32, foot, ink: Hsla| {
                let area = Rect::from_corners(place(x / 7., 0.), place((x + wide) / 7., foot));
                rounded(area, px(0.), ink)
            };
            let white = (0..7).map(|i| key(i as f32 + 0.07, 0.86, 1., ink));
            let black = [1., 2., 4., 5., 6.].map(|x| key(x - 0.3, 0.6, 0.6, rgb(0x0c0f0f).into()));
            white.chain(black).flatten().collect()
        }
        6 => {
            let wheel = Rect::from_corners(place(0.37, -0.19), place(0.63, 1.19));
            rounded(wheel, px(4.), ink.opacity(0.22))
                .into_iter()
                .chain(drawing::rounded_line(wheel, 4., 1., ink.opacity(0.7)))
                .chain((1..5).filter_map(|i| line(&[(0.45, i as f32 / 5.), (0.55, i as f32 / 5.)])))
                .collect()
        }
        _ => [
            line(
                &(0..=36)
                    .map(|i| {
                        let x = i as f32 / 36.;
                        let near = ((x - 0.5).abs() / 0.25).min(1.) * std::f32::consts::PI;
                        (x, 0.5 + 0.2 * (1. + near.cos()))
                    })
                    .collect::<Vec<_>>(),
            ),
            line(&[(0.5, 0.), (0.5, 0.51)]),
            line(&[(0.44, 0.36), (0.5, 0.51), (0.56, 0.36)]),
        ]
        .into_iter()
        .flatten()
        .collect(),
    }
}

/// The routes that can move each of the Sample page's three rings furthest.
pub(super) fn arcs(shown: &Shown) -> Vec<family::live::RingArc> {
    let mut all = Vec::new();
    for (target, knob) in [(0, TUNE), (1, CUTOFF), (4, START_OFFSET)] {
        let value = shown.heard[&knob];
        let knob_parameter = parameter(knob);
        let moves = (0..SOURCES)
            .filter_map(|source| {
                let route = id(source, target).filter(|&id| id != KEY_TRACK)?;
                let amount = shown.heard[&route];
                // A note reads Start Offset when it begins, and there Fade In leaves nothing.
                let is_late = target == START
                    && LFOS
                        .get(source)
                        .is_some_and(|lfo| shown.heard[&lfo.fade_in()] > 0.);
                if amount == 0. || is_late {
                    return None;
                }
                let (low, high) = source_range(source);
                let reach = [low, high].map(|end| {
                    let moved = end * amount;
                    let end = if target == 1 {
                        value * 2_f64.powf(moved / 12.)
                    } else {
                        value + moved
                    };
                    knob_parameter.to_unit(knob_parameter.clamp(end)) as f32
                });
                (reach[0] != reach[1]).then_some((source, route, amount, reach))
            })
            .collect();
        let moves = parts::arcs::furthest(moves, |it| (it.3[1] - it.3[0]).into(), |it| it.0);
        all.extend(
            moves
                .into_iter()
                .enumerate()
                .map(|(n, (source, route, amount, reach))| {
                    let source_name = source_name(source);
                    let value = amount_text(source, target, amount);
                    family::live::RingArc {
                        knob,
                        route,
                        reach,
                        offset: 2.5 + 1.5 * n as f32,
                        color: source_color(shown.is_on, source),
                        tip: t!("{source} {value}", source = source_name, value),
                    }
                }),
        );
    }
    all
}
