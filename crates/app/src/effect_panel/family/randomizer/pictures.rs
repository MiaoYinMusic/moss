//! The note columns, the field of offsets and the four grips on its edges.

use super::*;
use crate::effect_panel::pull::Pull;
use drawing::{Shape, filled, ringed_spot};
use gpui::{FontWeight, rgb, rgba};
use look::Way::{Across, Up};
use look::{DIM, GREEN, INK, SILVER};
use midi::{Cell, GRID, PALE, STRONG, Sheet, TEAL, between_greens, says_keys};
use parts::tags::{Side, names};

pub(super) const PLOT: Frame = (44., 86., 492., 161.);
const LEFT: f32 = 397.;
const RIGHT: f32 = 520.;
const TOP: f32 = 103.;
const BOTTOM: f32 = 221.;
const MIDDLE: f32 = (TOP + BOTTOM) / 2.;
const FLOOR: f32 = 226.;
const AXIS: f32 = 242.;
/// The dark ring around a dot, and how far a dot reaches with it.
const DOT_RING: f32 = 1.5;
const DOT: f32 = 2.75 + DOT_RING;
const MARKS: [u8; 5] = [1, 32, 64, 96, 127];

#[derive(Clone, Copy)]
pub(super) struct Field {
    ms: f32,
    ticks: f32,
    limit: f32,
    zero: f32,
}

impl Field {
    pub(super) fn new(shown: &Shown, ms: f32, limit: f32) -> Self {
        // At a press the cross must stay at the same origin as the scale.
        let own = shown.own::<Randomizer>();
        let heard = own
            .latest_at_press
            .unwrap_or_else(|| own.latest_shown(own.state(shown.is_on)));
        let set = extent(shown.before.unwrap_or(shown.values));
        let zero = if [heard, set] == [0; 2] {
            (LEFT + RIGHT) / 2.
        } else {
            LEFT
        };
        Self {
            ms,
            ticks: ms / ms_per_tick(shown.song.bpm) as f32,
            limit,
            zero,
        }
    }

    pub(super) fn shown(shown: &Shown) -> Self {
        Self::new(shown, shown.scale(TIME_SCALE), shown.scale(VELOCITY_SCALE))
    }

    fn dx(self) -> f32 {
        (RIGHT - self.zero) / self.ticks
    }

    fn dy(self) -> f32 {
        (MIDDLE - TOP) / self.limit
    }

    pub(super) fn x(self, delay: f32) -> f32 {
        (self.zero + delay * self.dx()).clamp(self.zero, RIGHT)
    }

    pub(super) fn y(self, change: f32) -> f32 {
        (MIDDLE - change * self.dy()).clamp(TOP, BOTTOM)
    }

    pub(super) fn grip(self, id: u16, value: f32) -> (f32, f32) {
        match id {
            TIMING => (self.x(4. * value), 233.),
            TOUCH => (534., self.y(value)),
            DELAY => (self.x(value), 91.),
            VELOCITY => (382., self.y(value)),
            _ => unreachable!("one of the four grips"),
        }
    }

    fn value(self, id: u16, at: Pos) -> f64 {
        let ticks = (f32::from(at.x) - self.zero) / self.dx();
        let change = (MIDDLE - f32::from(at.y)) / self.dy();
        let value = match id {
            TIMING => ticks / 4.,
            DELAY => ticks,
            _ => change,
        };
        f64::from(value.round())
    }

    pub(super) fn dots(self, throws: &[Throw]) -> impl Iterator<Item = (usize, (f32, f32))> + '_ {
        throws.iter().enumerate().filter_map(move |(n, throw)| {
            let out = throw.out?;
            let x = self.x(shown_ticks(out.delay));
            let y = self.y(f32::from(throw.change(out)));
            Some((n, (x, y)))
        })
    }
}

fn note_top(throws: &[Throw], shown: &Shown) -> f32 {
    if number(shown.heard, PITCH) != 0
        || throws
            .iter()
            .any(|throw| throw.out.is_some_and(|out| throw.pitch(out) != 0))
    {
        118.
    } else {
        92.
    }
}

fn velocity_y(velocity: u8, top: f32) -> f32 {
    FLOOR - f32::from(velocity.saturating_sub(1)) * (FLOOR - top) / 126.
}

fn column_x(n: usize) -> f32 {
    44. + 20. * n as f32
}

pub(super) fn plot(throws: &[Throw], state: State, shown: &Shown) -> Picture {
    let field = Field::shown(shown);
    let top = note_top(throws, shown);
    let on = shown.is_on;
    let example = state == State::Example;
    let amounts = AMOUNTS.map(|id| number(shown.heard, id) as f32);
    let mut of = [field.ms, field.ticks, field.limit, field.zero, top]
        .into_iter()
        .map(f64::from)
        .collect::<Vec<_>>();
    of.extend(amounts.map(f64::from));
    of.extend([on, example].map(|yes| f64::from(u8::from(yes))));
    for throw in throws {
        of.extend([throw.input, u8::from(throw.passes())].map(f64::from));
        of.extend(
            throw
                .out
                .map_or([-1.; 2], |out| [f64::from(out.velocity), out.delay as f64]),
        );
    }
    let throws = throws.to_vec();
    Picture {
        at: PLOT,
        of,
        draw: Box::new(move |b| {
            let sheet = Sheet::new(b, PLOT, 536.);
            let mut shapes = grid(sheet, top);
            shapes.extend(marks(sheet, &throws, field, top, on));
            if !throws.last().is_some_and(|throw| throw.passes()) {
                shapes.extend(measure(sheet));
            }
            density(&mut shapes, sheet, field, amounts, on);
            edges(&mut shapes, sheet, field, amounts, on);
            cross(&mut shapes, sheet, field);
            let dots = if example {
                throws.len()
            } else {
                throws.len().saturating_sub(1)
            };
            for (n, (x, y)) in field.dots(&throws[..dots]) {
                let color = between_greens(n as f32 / 15., on);
                shapes.extend(ringed_spot(sheet.at(x, y), DOT - DOT_RING, DOT_RING, color));
            }
            shapes
        }),
    }
}

pub(super) fn playing(
    throws: &[Throw],
    state: State,
    shown: &Shown,
    lit: impl FnOnce(Throw) -> bool,
) -> Picture {
    let latest = throws.last().copied().filter(|_| state != State::Example);
    let marks = latest.and_then(|throw| {
        let out = throw.out?;
        let field = Field::shown(shown);
        let x = field.x(shown_ticks(out.delay));
        let y = field.y(f32::from(throw.change(out)));
        let bar =
            lit(throw).then(|| output_bar(throws.len() - 1, out, field, note_top(throws, shown)));
        Some((x, y, bar, throw.passes()))
    });
    let mut of = Vec::new();
    if let Some((x, y, bar, pass)) = marks {
        of.extend([x, y].map(f64::from));
        if let Some((x, y, width, height)) = bar {
            of.extend([x, y, width, height].map(f64::from));
            of.push(f64::from(u8::from(pass)));
        }
    }
    Picture {
        at: PLOT,
        of,
        draw: Box::new(move |b| {
            let Some((x, y, bar, pass)) = marks else {
                return Vec::new();
            };
            let sheet = Sheet::new(b, PLOT, 536.);
            let color: Hsla = rgb(PALE).into();
            let mut shapes = ringed_spot(sheet.at(x, y), 4.25, DOT_RING, color);
            if let Some(bar) = bar {
                if pass {
                    shapes.extend(sheet.outline(bar, color));
                } else {
                    shapes.extend(sheet.bar(bar, 1., color));
                }
            }
            shapes
        }),
    }
}

fn grid(sheet: Sheet, top: f32) -> Vec<Shape> {
    let mut shapes = Vec::new();
    for mark in MARKS {
        let y = velocity_y(mark, top);
        shapes.extend(sheet.line(&[(44., y), (364., y)], 1., rgba(GRID)));
    }
    for n in 0..16 {
        let color = if n % 4 == 0 { STRONG } else { GRID };
        shapes.extend(sheet.upright(column_x(n), [top, FLOOR], rgba(color)));
    }
    for n in 0..=4 {
        let step = n as f32 / 4.;
        let x = LEFT + (RIGHT - LEFT) * step;
        let y = TOP + (BOTTOM - TOP) * step;
        let color = if n == 2 { STRONG } else { GRID };
        shapes.extend(sheet.line(&[(LEFT, y), (RIGHT, y)], 1., rgba(color)));
        shapes.extend(sheet.upright(x, [TOP, BOTTOM], rgba(GRID)));
    }
    shapes
}

pub(super) fn marks(
    sheet: Sheet,
    throws: &[Throw],
    field: Field,
    top: f32,
    on: bool,
) -> Vec<Shape> {
    let mut shapes = Vec::new();
    for (n, throw) in throws.iter().enumerate() {
        let x = column_x(n);
        let y = velocity_y(throw.input, top);
        let ink = signal(on, SILVER);
        let Some(out) = throw.out else {
            shapes.extend(sheet.outline((x + 2., y, 6., FLOOR - y), ink));
            continue;
        };
        shapes.extend(sheet.bar((x + 1., y, 1.5, FLOOR - y), 0., ink));
        shapes.extend(sheet.bar((x, y - 1., 6., 2.), 1., signal(on, INK)));
        let bar = output_bar(n, out, field, top);
        let color = between_greens(n as f32 / 15., on);
        if throw.passes() {
            shapes.extend(sheet.outline(bar, color));
        } else {
            shapes.extend(sheet.column(bar, color));
        }
    }
    shapes
}

fn output_bar(n: usize, out: Out, field: Field, top: f32) -> Frame {
    let delay = (shown_ticks(out.delay) / field.ticks).clamp(0., 1.);
    let y = velocity_y(out.velocity, top);
    (column_x(n) + 3. + 10. * delay, y, 6., FLOOR + 1. - y)
}

fn measure(sheet: Sheet) -> impl Iterator<Item = Shape> {
    let ends = [182., 192.];
    let bar = sheet.line(&[(ends[0], AXIS), (ends[1], AXIS)], 1., rgb(SILVER));
    bar.into_iter().chain(
        ends.into_iter()
            .filter_map(move |x| sheet.upright(x, [AXIS - 3., AXIS + 3.], rgb(SILVER))),
    )
}

fn density(shapes: &mut Vec<Shape>, sheet: Sheet, field: Field, [a, b, d, v]: [f32; 4], on: bool) {
    let green = signal(on, GREEN);
    if a > 0. || b > 0. {
        for weight in [2., 1.4, 0.8] {
            let (rx, ry) = (weight * a, weight * b);
            if a == 0. || b == 0. {
                let line = [
                    (field.x(2. * a - rx), field.y(ry)),
                    (field.x(2. * a + rx), field.y(-ry)),
                ];
                shapes.extend(sheet.line(&line, weight * 5., green.opacity(0.26)));
            } else {
                let oval: Vec<_> = (0..=40)
                    .map(|n| {
                        let angle = std::f32::consts::TAU * n as f32 / 40.;
                        let x = field.zero + (2. * a + rx * angle.cos()) * field.dx();
                        let y = MIDDLE + ry * angle.sin() * field.dy();
                        // Kept paths have no clip of their own. The rim has room for its stroke.
                        (
                            x.clamp(LEFT - 4., RIGHT + 4.),
                            y.clamp(TOP - 4., BOTTOM + 4.),
                        )
                    })
                    .collect();
                let points: Vec<_> = oval.iter().map(|&(x, y)| sheet.at(x, y)).collect();
                shapes.extend(filled(&points, green.opacity(0.12)));
                shapes.extend(sheet.line(&oval, 1., green.opacity(0.26)));
            }
        }
    }

    let teal = signal(on, TEAL);
    let (x0, x1, y0, y1) = (field.zero, field.x(d), field.y(v), field.y(-v));
    if d > 0. && v > 0. {
        shapes.extend(sheet.block((x0, y0, x1 - x0, y1 - y0), 0., teal.opacity(0.1)));
        for y in [y0, y1] {
            shapes.extend(sheet.line(&[(x0, y), (x1, y)], 1.5, teal));
        }
        for x in [x0, x1] {
            shapes.extend(sheet.line(&[(x, y0), (x, y1)], 1.5, teal));
        }
    } else if d > 0. {
        shapes.extend(sheet.line(&[(x0, MIDDLE), (x1, MIDDLE)], 1.5, teal));
        for x in [x0, x1] {
            shapes.extend(sheet.line(&[(x, MIDDLE - 4.5), (x, MIDDLE + 4.5)], 2., teal));
        }
    } else if v > 0. {
        shapes.extend(sheet.line(&[(x0, y0), (x0, y1)], 1.5, teal));
        for y in [y0, y1] {
            shapes.extend(sheet.line(&[(x0 - 4.5, y), (x0 + 4.5, y)], 2., teal));
        }
    }
}

fn edges(shapes: &mut Vec<Shape>, sheet: Sheet, field: Field, amounts: [f32; 4], on: bool) {
    for (id, amount) in AMOUNTS.into_iter().zip(amounts) {
        let (x, y) = field.grip(id, amount);
        let color = signal(
            on,
            if matches!(id, TIMING | TOUCH) {
                GREEN
            } else {
                TEAL
            },
        );
        let line = match id {
            TIMING | DELAY => sheet.line(&[(x, TOP), (x, BOTTOM)], 1., color.opacity(0.6)),
            _ => sheet.line(&[(LEFT, y), (RIGHT, y)], 1., color.opacity(0.6)),
        };
        shapes.extend(line);
    }
}

fn cross(shapes: &mut Vec<Shape>, sheet: Sheet, field: Field) {
    let x = field.zero;
    shapes.extend(sheet.line(&[(x, TOP), (x, BOTTOM)], 1., rgba(0xc4cbca66)));
    shapes.extend(sheet.line(
        &[(f32::max(LEFT - 4.5, x - 7.), MIDDLE), (x + 7., MIDDLE)],
        1.5,
        rgb(INK),
    ));
    shapes.extend(sheet.line(&[(x, MIDDLE - 7.), (x, MIDDLE + 7.)], 1.5, rgb(INK)));
}

pub(super) fn cells_for(throws: &[Throw]) -> [Cell; 16] {
    let mut cells = [Cell::Empty; 16];
    for (cell, throw) in cells.iter_mut().zip(throws) {
        *cell = if throw.out.is_some() {
            Cell::Sounds
        } else {
            Cell::LeftOut
        };
    }
    cells
}

pub(super) fn card(throws: &[Throw], on: bool, (x, y, ..): Frame) -> Picture {
    let cells = cells_for(throws);
    Picture {
        at: (x + 8., y + 28., 60., 36.),
        of: cells
            .into_iter()
            .map(|cell| f64::from(cell as u8))
            .chain([f64::from(u8::from(on))])
            .collect(),
        draw: Box::new(move |b| midi::cells(b, &cells, on)),
    }
}

pub(super) fn milliseconds(value: f64) -> String {
    // The axis uses the same unit even when its scale reaches several seconds.
    let length = if value >= 100. {
        value.round()
    } else {
        (value * 10.).round() / 10.
    };
    t!("{length} ms", length)
}

pub(super) fn timing_limit(setting: f64, bpm: f64) -> String {
    let time = milliseconds(4. * setting * ms_per_tick(bpm));
    t!("up to {time}", time)
}

fn output_count(throws: &[Throw]) -> usize {
    throws.iter().filter(|throw| throw.out.is_some()).count()
}

pub(super) fn description(state: State) -> Div {
    let text = match state {
        State::Example => t!("The example shows changes in timing, velocity and pitch."),
        State::Playing | State::LastPlayed => {
            t!("The latest played notes show changes in timing, velocity and pitch.")
        }
    };
    div().child(
        placed(PLOT)
            .id("randomizer-plots")
            .role(gpui::Role::Group)
            .aria_label(text),
    )
}

pub(super) fn words(
    throws: &[Throw],
    state: State,
    keys: &[u8],
    shown: &Shown,
    layout: Layout,
) -> Vec<(Frame, Div)> {
    let field = Field::shown(shown);
    let top = note_top(throws, shown);
    let on = shown.is_on;
    let mut words = midi::velocity_words(&MARKS, 38., |v| velocity_y(v, top));
    words.extend(midi::legends(AXIS, on));
    if top > 92. {
        for (n, throw) in throws.iter().enumerate() {
            if let Some(out) = throw.out {
                let y = if n % 2 == 0 { 85. } else { 98. };
                let signed = midi::signed(throw.pitch(out).into());
                words.push((
                    (column_x(n) - 2., y, 24., 16.),
                    label(signed).text_center().text_color(signal(on, INK)),
                ));
            }
        }
    }

    let measure = if throws.last().is_some_and(|throw| throw.passes()) {
        (
            (182., AXIS - 8., 98., 16.),
            label(t!("Pass Through")).debug_selector(|| "randomizer-pass-through".into()),
        )
    } else {
        let scale = milliseconds(f64::from(field.ms));
        ((200., AXIS - 8., 83., 16.), label(format!("0 … {scale}")))
    };
    words.push(measure);
    words.push((
        (242., AXIS - 9., 122., 18.),
        says_keys(state, keys, 122., 2),
    ));

    let spread = field.limit.round() as i32;
    words.extend([
        (
            (362., 82., 28., 16.),
            label(format!("+{spread}")).text_right(),
        ),
        (
            (362., 224., 28., 16.),
            label(format!("−{spread}")).text_right(),
        ),
        ((field.zero - 10., 240., 20., 15.), label("0").text_center()),
        (
            (466., 240., 66., 15.),
            label(milliseconds(f64::from(field.ms))).text_right(),
        ),
    ]);
    words.push(readout(throws, state, shown, layout));
    words
}

fn label(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .whitespace_nowrap()
        .text_size(px(11.))
        .line_height(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(DIM))
        .child(text.into())
}

pub(super) fn last_numbers(last: Throw, bpm: f64) -> Option<(String, String)> {
    let out = last.out?;
    let ms = (f64::from(shown_ticks(out.delay)) * ms_per_tick(bpm)).round();
    let delay = milliseconds(ms);
    let delay = if ms > 0. { format!("+{delay}") } else { delay };
    Some((delay, midi::signed(i32::from(last.change(out)))))
}

fn readout(throws: &[Throw], state: State, shown: &Shown, layout: Layout) -> (Frame, Div) {
    let number = |value: String| {
        div()
            .flex_none()
            .text_size(px(18.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(signal(shown.is_on, GREEN))
            .child(value)
    };
    let row = div()
        .h_full()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(8.))
        .whitespace_nowrap();
    let at = layout.stage_end();
    if state != State::Example {
        let row = match throws
            .last()
            .and_then(|&last| last_numbers(last, shown.song.bpm))
        {
            Some((delay, velocity)) => row
                .child(number(delay))
                .child(look::word(t!("Velocity")).flex_none())
                .child(number(velocity)),
            None => row.child(number("—".into())),
        };
        return (at, row);
    }
    let count = output_count(throws);
    let sum: Ticks = throws
        .iter()
        .filter_map(|throw| throw.out)
        .map(|out| out.delay)
        .sum();
    let (name, value) = if sum > 0 {
        let average = f64::from(shown_ticks(sum)) * ms_per_tick(shown.song.bpm) / count as f64;
        let sign = if average < 0.05 { "" } else { "+" };
        (t!("Average"), format!("{sign}{}", milliseconds(average)))
    } else {
        (t!("Notes"), format!("{count} / 16"))
    };
    (at, row.child(look::word(name)).child(number(value)))
}

pub(super) fn grips(params: &Parameters, throws: &[Throw], shown: &Shown, field: Field) -> Div {
    let canvas = (362., 81., 186., 161.);
    let origin = point(px(canvas.0), px(canvas.1));
    let mut tags = Vec::new();
    let mut grips = Vec::new();
    let mut taken = vec![
        (362., 82., 28., 16.),
        (362., 224., 28., 16.),
        (field.zero - 4., MIDDLE - 7., 11., 14.),
    ];
    let delay = number(shown.heard, DELAY) as f32;
    let velocity = number(shown.heard, VELOCITY) as f32;
    if delay > 0. && velocity > 0. {
        taken.push((
            field.zero,
            field.y(-velocity) - 1.,
            field.x(delay) - field.zero,
            2.,
        ));
    }
    for (id, name, way) in [
        (TIMING, "human-timing", Across),
        (TOUCH, "human-velocity", Up),
        (DELAY, "delay", Across),
        (VELOCITY, "random-velocity", Up),
    ] {
        let (x, y) = field.grip(id, number(params.values(), id) as f32);
        let at = point(px(x), px(y));
        let local = at - origin;
        let side = match id {
            TIMING => Side::Left,
            DELAY if field.zero > LEFT => Side::Left,
            TOUCH => Side::EndsAt(local + point(px(14.), px(-21.))),
            DELAY => Side::Right,
            _ => Side::At(local + point(px(14.), px(16.))),
        };
        let mut tag = look::name(params, local, &[id]).side(side);
        if id == TIMING && tag.is_held {
            tag.says[0].1 = timing_limit(f64::from(number(params.values(), id)), shown.song.bpm);
            tag = tag
                .needed()
                .within(live::bounds((0., 0., canvas.2, canvas.3)));
        } else if tag.hand.is_some() && !tag.is_held {
            // The knob says the value, and here is only room for who it is.
            tag.says[0].1.clear();
        } else if !tag.is_held {
            // At rest the name alone, in the color of its line.
            let (name, value) = &mut tag.says[0];
            *value = std::mem::take(name);
            tag = tag.ink(match id {
                _ if !shown.is_on => DIM,
                TIMING | TOUCH => GREEN,
                _ => TEAL,
            });
        }
        tags.push(tag);
        let pull = Pull::to(name.into(), vec![id], at, move |at| {
            vec![(id, field.value(id, at))]
        });
        grips.push((params.holds(id), look::grip_at(params, at, way, pull)));

        let (_, y) = field.grip(id, number(shown.heard, id) as f32);
        // A name can lie on an upright line, which goes on above and below it.
        if matches!(way, Up) {
            taken.push((LEFT, y - 1., RIGHT - LEFT, 2.));
        }
    }
    taken.extend(
        field
            .dots(throws)
            .map(|(_, (x, y))| (x - DOT, y - DOT, 2. * DOT, 2. * DOT)),
    );
    let taken = taken.into_iter().map(|frame| {
        let mut rect = live::bounds(frame);
        rect.origin -= origin;
        rect
    });
    grips.sort_by_key(|(held, _)| *held);
    div()
        .child(placed(canvas).child(names(tags, taken.collect()).size_full()))
        .children(grips.into_iter().map(|(_, grip)| grip))
}
