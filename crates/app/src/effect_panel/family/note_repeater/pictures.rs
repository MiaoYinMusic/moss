//! The repeater's time and pitch plots, their words and the cells in the Echoes card.

use super::*;
use drawing::Shape;
use gpui::{FontWeight, rgb, rgba};
use look::{DIM, GREEN, INK, SILVER, signal};
use midi::{GRID, STRONG, Sheet, between_greens, says_keys};
use parts::notes::key_name;
use parts::tags::{GROUND, Name, Side, names};

const LEFT: f32 = 46.;
pub(super) const RIGHT: f32 = 532.;
const WIDTH: f32 = RIGHT - LEFT;
const FLOOR: f32 = 222.;
const AXIS: f32 = 242.;
pub(super) const PLOT: Frame = (42., 84., 492., 144.);
const FULL: &[u8] = &[1, 32, 64, 96, 127];
const SHORT: &[u8] = &[1, 64, 127];

#[derive(Clone, Copy)]
pub(super) struct Plot {
    tick: Ticks,
    seen: f32,
    goal: Ticks,
    top: f32,
    pitched: bool,
}

impl Plot {
    pub fn new(row: &Row, beats: f32, pitched: bool) -> Self {
        let tick = row.strike.start;
        Self {
            tick,
            seen: beats * BEAT as f32,
            goal: beats_for(row.release() - tick) as Ticks * BEAT,
            top: if pitched { 145. } else { 92. },
            pitched,
        }
    }

    fn x(self, after: Ticks) -> f32 {
        LEFT + WIDTH * after as f32 / self.seen
    }

    fn y(self, velocity: u8) -> f32 {
        FLOOR - f32::from(velocity - 1) * (FLOOR - self.top) / 126.
    }

    fn marks(self) -> &'static [u8] {
        if self.pitched { SHORT } else { FULL }
    }

    fn width(self, echo: Echo) -> Option<(f32, f32)> {
        let x = self.x(echo.start - self.tick);
        let end = self.x(echo.end - self.tick);
        (x < RIGHT && end > x).then(|| {
            let x = x.min(RIGHT - 1.);
            (x, (end - x).clamp(1., RIGHT - x))
        })
    }

    pub fn bars(self, row: &Row) -> impl Iterator<Item = (Echo, Frame)> + '_ {
        self.visible(row).map(move |(echo, x, width)| {
            let y = self.y(echo.velocity);
            (echo, (x, y, width, FLOOR + 1. - y))
        })
    }

    fn visible(self, row: &Row) -> impl Iterator<Item = (Echo, f32, f32)> + '_ {
        row.echoes
            .iter()
            .copied()
            .filter(|echo| echo.has_key() && echo.velocity != 0)
            .filter_map(move |echo| self.width(echo).map(|(x, width)| (echo, x, width)))
    }

    fn stairs(self, row: &Row) -> impl Iterator<Item = (Echo, Frame)> + '_ {
        let root = i16::from(row.strike.key);
        let range = row
            .echoes
            .iter()
            .map(|echo| (echo.key - root).abs())
            .max()
            .unwrap_or(24)
            .max(24);
        self.visible(row).map(move |(echo, x, w)| {
            let height = 111. - 19. * f32::from(echo.key - root) / f32::from(range);
            (echo, (x, height - 2., w, 4.))
        })
    }

    fn one_beat(self, meter: TimeSignature) -> bool {
        self.goal <= meter.beat_length()
    }

    fn bar_step(self, meter: TimeSignature) -> Ticks {
        let bar = meter.bar_length();
        let mut step = bar;
        while self.goal > 8 * step {
            step *= 2;
        }
        step
    }

    fn grid_step(self, meter: TimeSignature) -> Ticks {
        let beat = meter.beat_length();
        if self.one_beat(meter) {
            self.goal / 4
        } else if self.goal <= 32 * BEAT && self.goal <= 64 * beat {
            beat
        } else {
            self.bar_step(meter)
        }
    }

    fn divisions(self, step: Ticks) -> impl Iterator<Item = (Ticks, f32)> {
        (0..self.goal)
            .step_by(step as usize)
            .map(move |tick| (tick, self.x(tick)))
            .take_while(|&(_, x)| x <= RIGHT - 1.)
    }
}

pub(super) fn plot(row: &Row, plot: Plot, meter: TimeSignature, on: bool) -> Picture {
    let mut of = vec![
        f64::from(plot.seen),
        plot.goal as f64,
        f64::from(plot.top),
        f64::from(meter.beats()),
        f64::from(meter.unit()),
        f64::from(row.strike.key),
        f64::from(u8::from(on)),
    ];
    for echo in &row.echoes {
        of.extend([
            f64::from(echo.n),
            (echo.start - plot.tick) as f64,
            (echo.end - plot.tick) as f64,
            f64::from(echo.key),
            f64::from(echo.velocity),
            f64::from(u8::from(echo.sounds)),
        ]);
    }
    let row = row.clone();
    Picture {
        at: PLOT,
        of,
        draw: Box::new(move |b| {
            let sheet = Sheet::new(b, PLOT, RIGHT);
            let mut shapes = grid(sheet, plot, meter);
            let mut tail = LEFT;
            for (echo, at) in plot.bars(&row) {
                shapes.extend(column(sheet, at, echo, row.last(), on, at.0 < tail));
                if echo.sounds {
                    tail = tail.max(at.0 + at.2);
                }
            }
            if plot.pitched {
                for (echo, at) in plot.stairs(&row) {
                    let ink = signal(on, if echo.n == 0 { SILVER } else { GREEN });
                    let ink = if echo.sounds { ink } else { ink.opacity(0.4) };
                    shapes.extend(sheet.bar(at, 1., ink));
                }
            }
            shapes
        }),
    }
}

fn grid(sheet: Sheet, plot: Plot, meter: TimeSignature) -> Vec<Shape> {
    let mut shapes = Vec::new();
    for (tick, x) in plot.divisions(plot.grid_step(meter)) {
        let major = tick % meter.bar_length() == 0;
        let ink = if major { STRONG } else { GRID };
        shapes.extend(sheet.upright(x, [plot.top, FLOOR + 5.], rgba(ink)));
    }
    for &velocity in plot.marks() {
        let y = plot.y(velocity);
        let ink = if velocity == 64 { STRONG } else { GRID };
        shapes.extend(sheet.line(&[(LEFT, y), (RIGHT, y)], 1., rgba(ink)));
    }
    shapes
}

fn color(echo: Echo, last: u8, on: bool) -> Hsla {
    if echo.n == 0 {
        signal(on, SILVER)
    } else {
        let part = f32::from(echo.n - 1) / f32::from(last.saturating_sub(1).max(1));
        between_greens(1. - part, on)
    }
}

pub(super) fn column(
    sheet: Sheet,
    at: Frame,
    echo: Echo,
    last: u8,
    on: bool,
    overlaps: bool,
) -> Vec<Shape> {
    let ink = color(echo, last, on);
    if !echo.sounds {
        return sheet.outline(at, ink).collect();
    }
    let (x, y, width, height) = at;
    let mut shapes = Vec::new();
    if overlaps {
        shapes.extend(sheet.block(at, 0., rgb(GROUND)));
    }
    shapes.extend(sheet.column(at, ink));
    if echo.n != 0 && width >= 2. {
        shapes.extend(sheet.upright(x, [y, y + height], rgb(0x101213)));
    }
    shapes
}

pub(super) fn echo_cells(row: &Row, (x, y, ..): Frame, on: bool) -> Picture {
    let cells = row.cells();
    let of = cells.map(|cell| match cell {
        Cell::Empty => 0.,
        Cell::LeftOut => 1.,
        Cell::Sounds => 2.,
    });
    Picture {
        at: (x + 8., y + 28., 60., 36.),
        of: of.into_iter().chain([f64::from(u8::from(on))]).collect(),
        draw: Box::new(move |b| midi::cells(b, &cells, on)),
    }
}

fn word_at(x: f32, y: f32, width: f32, word: String, bright: bool) -> (Frame, Div) {
    let ink = if bright { INK } else { DIM };
    let text = div()
        .whitespace_nowrap()
        .text_size(px(11.))
        .line_height(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(ink))
        .child(word);
    ((x, y - 8., width, 16.), text)
}

fn room_for(word: &str) -> f32 {
    // The axis needs room for CJK glyphs as well as for dotted bar and beat numbers.
    1.05 * word
        .chars()
        .map(|c| if c.is_ascii() { 7.5 } else { 11.5 })
        .sum::<f32>()
}

pub(super) fn axis_words(
    row: &Row,
    plot: Plot,
    meter: TimeSignature,
    state: State,
) -> Vec<(Frame, Div)> {
    let mut words = midi::velocity_words(plot.marks(), 40., |v| plot.y(v));
    let key = row.strike.key;
    let keys_width = room_for(state.word()) + room_for(&key_name(key)) + 16.;
    let room = RIGHT - keys_width - 4.;
    let beat = meter.beat_length();
    let bar = meter.bar_length();
    let one = plot.one_beat(meter);
    let step = if one {
        plot.goal / 4
    } else if plot.goal <= 2 * bar {
        beat
    } else {
        plot.bar_step(meter)
    };
    let mut next = LEFT;
    for (tick, x) in plot.divisions(step) {
        let major = tick % bar == 0;
        let word = if one && tick != 0 {
            ["", "¼", "½", "¾"][(tick / step) as usize].to_owned()
        } else if one {
            t!("Beat {number}", number = 1)
        } else if major {
            t!("Bar {bar}", bar = tick / bar + 1)
        } else {
            format!("{}.{}", tick / bar + 1, (tick % bar) / beat + 1)
        };
        let width = room_for(&word);
        if x >= next && x + width <= room {
            words.push(word_at(x, AXIS, width, word, major));
            next = x + width + 4.;
        }
    }
    if plot.pitched {
        words.extend(stair_words(row, plot));
    }
    words.push((
        (RIGHT - keys_width, AXIS - 9., keys_width, 18.),
        says_keys(state, &[key], keys_width, 1),
    ));
    words
}

fn stair_words(row: &Row, plot: Plot) -> Vec<(Frame, Div)> {
    let mut words = Vec::new();
    let mut next = LEFT;
    let rises = row
        .echoes
        .get(1)
        .is_some_and(|echo| echo.key > i16::from(row.strike.key));
    let stairs: Vec<_> = plot.stairs(row).collect();
    for &(echo, (x, y, w, _)) in &stairs {
        let word = key_name(echo.key as u8);
        let width = room_for(&word);
        let x = (x + (w / 2.).min(16.) - width / 2.).clamp(LEFT, RIGHT - width);
        let y = y + 2. + if rises { 10. } else { -10. };
        let label = word_at(x, y, width, word, echo.sounds);
        let at = live::bounds(label.0);
        let fits = stairs
            .iter()
            .all(|&(_, stair)| !at.intersects(&live::bounds(stair)));
        if x >= next && fits {
            next = x + width + 5.;
            words.push(label);
        }
    }
    words
}

pub(super) fn echo_words(row: &Row) -> String {
    t!(row.count, "{n} echo" | "{n} echoes")
}

/// In the beats that the axis names.
pub(super) fn beat_words(row: &Row, meter: TimeSignature) -> String {
    let beats = row.offset() as f64 / meter.beat_length() as f64;
    // Nobody needs parts of a beat in a row of many bars.
    let places = if beats < 100. { 100. } else { 1. };
    let count = ((beats * places).round() / places).to_string();
    if count == "1" {
        t!("{count} beat", count)
    } else {
        t!("{count} beats", count)
    }
}

pub(super) fn readout(row: &Row, meter: TimeSignature, layout: Layout, on: bool) -> (Frame, Div) {
    let echoes = div()
        .text_size(px(18.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(signal(on, GREEN))
        .child(echo_words(row));
    let beats = div()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(DIM))
        .child(beat_words(row, meter));
    (
        layout.stage_end(),
        div()
            .h_full()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .whitespace_nowrap()
            .child(echoes)
            .child(beats),
    )
}

pub(super) fn notice(row: &Row, plot: Plot) -> Option<Div> {
    let (why, value) = row.notice()?;
    let y = plot.top;
    let at = (LEFT, y, WIDTH, FLOOR - y + 1.);
    let origin = point(px(LEFT), px(y));
    let taken: Vec<_> = plot
        .bars(row)
        .map(|(_, frame)| live::bounds(frame) - origin)
        .collect();
    let width = px(room_for(why) + room_for(&value) + 14.);
    // If the right end is busy, another gap on the same line can have the tag.
    let right = std::iter::once(px(WIDTH))
        .chain(taken.iter().map(|bar| bar.left() - px(2.)))
        .filter(|&right| {
            let at = Rect::new(point(right - width, px(2.)), size(width, px(16.)));
            at.left() >= px(0.) && taken.iter().all(|bar| !bar.intersects(&at))
        })
        .max()
        .unwrap_or(px(WIDTH));
    let at_right = point(right, px(10.));
    let tag = Name {
        at: at_right,
        ids: Vec::new(),
        says: vec![(why.into(), value)],
        hand: None,
        is_held: false,
        is_quiet: false,
        side: Side::EndsAt(at_right),
        has_grip: false,
        has_leader: false,
        is_needed: false,
        ink: INK,
        handle: None,
        bounds: Some(live::bounds((0., 0., at.2, at.3))),
    };
    Some(placed(at).child(names(vec![tag], taken).size_full()))
}
