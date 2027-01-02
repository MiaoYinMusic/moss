//! The repeater's plots, grips, measures and Echoes card.

use super::*;
use crate::effect_panel::pull::Pull;
use drawing::Shape;
use gpui::{FontWeight, rgb, rgba};
use look::{DIM, GREEN, INK, SILVER, signal};
use midi::{GRID, PALE, STRONG, Sheet, between_greens, says_keys};
use parts::notes::key_name;
use parts::tags::{GROUND, Name, Side, names};
use std::cell::OnceCell;

const LEFT: f32 = 46.;
pub(super) const RIGHT: f32 = 532.;
const WIDTH: f32 = RIGHT - LEFT;
const FLOOR: f32 = 222.;
const AXIS: f32 = 242.;
pub(super) const PLOT: Frame = (42., 84., 492., 144.);
const TAGS: Frame = (12., 84., 536., 150.);
const INTERVAL_GRIP: &str = "interval";
const FULL: &[u8] = &[1, 32, 64, 96, 127];
const SHORT: &[u8] = &[1, 64, 127];

#[derive(Clone, Copy)]
pub(super) struct Plot {
    tick: Ticks,
    seen: f32,
    goal: Ticks,
    pub(super) top: f32,
    pitch_range: i16,
}

impl Plot {
    pub fn new(row: &Row, beats: f32, meter: TimeSignature, pitched: bool) -> Self {
        let tick = row.strike.start;
        Self {
            tick,
            seen: beats * BEAT as f32,
            goal: beats_for(row.span(), meter) as Ticks * BEAT,
            top: if pitched { 145. } else { 92. },
            pitch_range: if pitched { row.pitch_range() } else { 0 },
        }
    }

    pub(super) fn with_pitch_range(mut self, range: Option<i16>) -> Self {
        if self.pitch_range != 0
            && let Some(range) = range
        {
            self.pitch_range = range;
        }
        self
    }

    pub(super) fn x(self, after: Ticks) -> f32 {
        LEFT + WIDTH * after as f32 / self.seen
    }

    pub(super) fn y(self, velocity: u8) -> f32 {
        FLOOR - f32::from(velocity - 1) * (FLOOR - self.top) / 126.
    }

    fn pitch_y(self, pitch: i16) -> f32 {
        111. - 19. * (f32::from(pitch) / f32::from(self.pitch_range)).clamp(-1., 1.)
    }

    fn pitched(self) -> bool {
        self.pitch_range != 0
    }

    fn marks(self) -> &'static [u8] {
        if self.pitched() { SHORT } else { FULL }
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
        self.visible(row).map(move |(echo, x, w)| {
            let height = self.pitch_y(echo.key - root);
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

pub(super) fn plot(row: &Row, plot: Plot, meter: TimeSignature, shown: &Shown) -> Picture {
    let on = shown.is_on;
    let mut of = vec![
        f64::from(plot.seen),
        plot.goal as f64,
        f64::from(plot.pitch_range),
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
    let guides = row.inside.then(|| guides(row, plot, shown.values));
    if let Some([first, (x, y), (edge, _)]) = guides {
        of.extend([first.0, x, y, edge].map(f64::from));
    }
    let measures = measures(row, plot, shown);
    of.push(measures.len() as f64);
    of.extend(
        measures
            .iter()
            .flat_map(|measure| measure.ends.map(f64::from)),
    );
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
            if plot.pitched() {
                for (echo, at) in plot.stairs(&row) {
                    let ink = signal(on, if echo.n == 0 { SILVER } else { GREEN });
                    let ink = if echo.sounds { ink } else { ink.opacity(0.4) };
                    shapes.extend(sheet.bar(at, 1., ink));
                }
            }
            if let Some([(first, _), (x, y), (edge, _)]) = guides {
                let ink = signal(on, SILVER).opacity(0.6);
                if x != first {
                    shapes.extend(sheet.line(&[(first, y), (x, y)], 1., ink));
                }
                shapes.extend(sheet.upright(edge, [plot.top, FLOOR], ink));
            }
            let y = plot.top + 23.;
            for Measure { ends: [a, b], .. } in &measures {
                shapes.extend(sheet.line(&[(*a, y), (*b, y)], 1., rgb(DIM)));
                for x in [*a, *b] {
                    shapes.extend(sheet.upright(x, [y - 4., y + 4.], rgb(DIM)));
                }
            }
            shapes
        }),
    }
}

pub(super) fn playing(row: &Row, plot: Plot, lit: u32) -> Picture {
    let bars: Vec<_> = plot.bars(row).collect();
    let lit: Vec<_> = bars
        .iter()
        .enumerate()
        .filter(|(_, (echo, _))| lit & (1 << echo.n) != 0)
        .map(|(n, (_, (x, y, width, height)))| {
            // A later sounding stroke lies in front, even while this one is lit.
            let end = bars[n + 1..].iter().find(|(echo, _)| echo.sounds);
            let width = end.map_or(*width, |(_, at)| width.min(at.0 - *x));
            (*x, *y, width, *height)
        })
        .collect();
    Picture {
        at: PLOT,
        of: lit
            .iter()
            .flat_map(|&(x, y, w, h)| [x, y, w, h].map(f64::from))
            .collect(),
        draw: Box::new(move |b| {
            let sheet = Sheet::new(b, PLOT, RIGHT);
            lit.iter()
                .filter_map(|&at| sheet.bar(at, 1., rgb(PALE)))
                .collect()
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

pub(super) fn room_for(word: &str) -> f32 {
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
    if plot.pitched() {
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

struct Measure {
    ends: [f32; 2],
    at: Frame,
    word: String,
}

fn measures(row: &Row, plot: Plot, shown: &Shown) -> Vec<Measure> {
    if shown.held != Some(SPACING) || shown.song.bpm <= 0. {
        return Vec::new();
    }
    let y = plot.top + 23.;
    let heads: Vec<_> = bar_heads(row, plot).collect();
    let asked = usize::from(if row.inside { row.asked } else { 0 });
    row.at[..asked]
        .windows(2)
        .take(2)
        .filter_map(|gap| {
            let [a, b] = [gap[0], gap[1]].map(|tick| plot.x(tick));
            let ticks = gap[1] - gap[0];
            let length = (ticks as f64 * 60_000. / (BEAT as f64 * shown.song.bpm)).round() as i64;
            let word = t!("{length} ms", length);
            let width = room_for(&word);
            if b > RIGHT || b - a < width {
                return None;
            }
            let at = [y - 20., y + 4.]
                .map(|top| ((a + b - width) / 2., top, width, 16.))
                .into_iter()
                .find(|&at| heads.iter().all(|head| !head.intersects(&live::bounds(at))))?;
            Some(Measure {
                ends: [a, b],
                at,
                word,
            })
        })
        .collect()
}

pub(super) fn measure_words(row: &Row, plot: Plot, shown: &Shown) -> Vec<(Frame, Div)> {
    measures(row, plot, shown)
        .into_iter()
        .enumerate()
        .map(|(n, Measure { at, word, .. })| {
            let (_, line) = word_at(at.0, at.1 + 8., at.2, word, true);
            (
                at,
                line.debug_selector(move || format!("repeater-measure-{n}")),
            )
        })
        .collect()
}

/// Where the grips stand. A curve can play something else than what is set.
pub(super) fn guides(row: &Row, plot: Plot, values: &BTreeMap<u16, f64>) -> [(f32, f32); 3] {
    let set = echo_row(values, row.strike.velocity);
    let first = plot.x(set.at[0]).min(RIGHT);
    // The head has a place even when the player has left the first echo out.
    let loud =
        (i32::from(row.strike.velocity) * number(values, RATIO) + 50) / 100 + number(values, STEP);
    let y = plot.y(loud.clamp(1, 127) as u8);
    let side = if first + 25. > RIGHT { -25. } else { 25. };
    let ratio = if y > FLOOR - 24. { first + side } else { first };
    let edge = plot
        .x(last_offset(set.count, &set.at) + row.length())
        .min(RIGHT);
    let rail = plot.top + 15.;
    let lower = (edge - ratio).abs() < 24. && (rail - y).abs() < 24.;
    [
        (first, FLOOR),
        (ratio, y),
        (edge, rail + if lower { 28. } else { 0. }),
    ]
}

fn nearest(places: &[f32], wanted: f32) -> usize {
    let away = |x: f32| (x - wanted).abs();
    places
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| away(**a).total_cmp(&away(**b)))
        .map_or(0, |(n, _)| n)
}

pub(super) fn grips(params: &Parameters, row: &Row, plot: Plot, shown: &Shown) -> Div {
    use look::Way::{Across, Up};

    let at = |x, y| point(px(x), px(y));
    let origin = at(TAGS.0, TAGS.1);
    let room = live::bounds((0., 0., TAGS.2, TAGS.3));
    let mut targets = Vec::new();
    let mut tags = Vec::new();
    let mut taken: Vec<_> = measures(row, plot, shown)
        .into_iter()
        .flat_map(
            |Measure {
                 at, ends: [a, b], ..
             }| [at, (a - 1., plot.top + 19., b - a + 2., 8.)].map(live::bounds),
        )
        .collect();
    if plot.pitched() {
        taken.extend(plot.stairs(row).map(|(_, frame)| live::bounds(frame)));
        taken.extend(
            stair_words(row, plot)
                .into_iter()
                .map(|(frame, _)| live::bounds(frame)),
        );
    }

    if row.inside {
        let [(first, foot), (rx, ry), (ex, ey)] = guides(row, plot, shown.values);
        let travel = params.grip_travel(INTERVAL_GRIP);
        let velocity = row.strike.velocity;
        let interval = if let (Some(travel), Some(before)) = (travel, shown.before) {
            (plot.x(echo_row(before, velocity).at[0]).min(RIGHT) + f32::from(travel.x))
                .clamp(LEFT, RIGHT)
        } else {
            first
        };
        let interval_at = at(interval, foot);
        let values = shown.values.clone();
        let places = OnceCell::new();
        let interval_pull = Pull::to(
            INTERVAL_GRIP.into(),
            vec![INTERVAL],
            interval_at,
            move |hand| {
                let places: &[f32; 12] = places.get_or_init(|| {
                    let mut values = values.clone();
                    std::array::from_fn(|i| {
                        values.insert(INTERVAL, i as f64);
                        plot.x(echo_row(&values, velocity).at[0])
                    })
                });
                vec![(INTERVAL, nearest(places, hand.x.into()) as f64)]
            },
        );
        let ratio_at = at(rx, ry);
        let [ratio, step, repeats] =
            [RATIO, STEP, REPEATS].map(|id| f64::from(number(shown.values, id)));
        let ratio_pull = Pull::to(
            "velocity-ratio".into(),
            vec![RATIO],
            ratio_at,
            move |hand| {
                // Velocity Step alone can hold the echo at a limit. Then no place says a ratio.
                let ends = [step, f64::from(velocity) + step].map(|v| v.clamp(1., 127.));
                if ends[0] == ends[1] {
                    return vec![(RATIO, ratio)];
                }
                let dy = f64::from((px(FLOOR) - hand.y) / px(1.));
                let velocity_under_hand = 1. + dy * 126. / f64::from(FLOOR - plot.top);
                let wanted = 100. * (velocity_under_hand - step) / f64::from(velocity);
                let wanted = wanted.round().clamp(0., 100.);
                // All heads that are cut off have the same place, so it goes only with the hand.
                let wanted = match ratio_at.y - hand.y {
                    up if up > px(0.) => wanted.max(ratio),
                    up if up < px(0.) => wanted.min(ratio),
                    _ => ratio,
                };
                vec![(RATIO, wanted)]
            },
        );
        let repeats_at = at(ex, ey);
        let set = echo_row(shown.values, velocity);
        let ends = set.at.map(|tick| plot.x(tick + row.length()));
        let repeats_pull = Pull::to("repeats".into(), vec![REPEATS], repeats_at, move |hand| {
            let x = f32::from(hand.x);
            let n = if x > ends[15] {
                16
            } else {
                1 + nearest(&ends, x)
            };
            // The row can end before the last echo. Then its end still stands for all of them.
            let is_still = if set.count == 0 {
                x <= ends[1]
            } else {
                hand.x >= repeats_at.x && n <= usize::from(set.count)
            };
            vec![(REPEATS, if is_still { repeats } else { n as f64 })]
        });
        let room_at_rest = first - LEFT >= 88. && !plot.pitched() && shown.held != Some(SPACING);
        let tag_y = if ry - plot.top >= 20. { -15. } else { 15. };
        let ratio_label = Side::At(ratio_at - origin + at(18., tag_y));
        let mut grips = vec![
            (
                INTERVAL,
                interval_at,
                Across,
                Side::Above,
                interval_pull,
                false,
            ),
            (RATIO, ratio_at, Up, ratio_label, ratio_pull, room_at_rest),
            (
                REPEATS,
                repeats_at,
                Across,
                Side::Left,
                repeats_pull,
                room_at_rest,
            ),
        ];
        if plot.pitched() {
            let pitch_at = at(first, plot.pitch_y(number(shown.values, PITCH) as i16));
            let pull = Pull::to("pitch".into(), vec![PITCH], pitch_at, move |hand| {
                let dy = f64::from((px(111.) - hand.y) / px(1.));
                let value = dy * f64::from(plot.pitch_range) / 19.;
                vec![(PITCH, value.round())]
            });
            grips.push((PITCH, pitch_at, Up, Side::Left, pull, false));
        }

        for (id, at, way, side, pull, at_rest) in grips {
            let tag = look::name(params, at - origin, &[id])
                .side(side)
                .within(room)
                .without_leader();
            if at_rest || tag.is_held || tag.hand.is_some() {
                tags.push(tag);
            }
            let target = px(look::AROUND_BARS);
            taken.push(Rect::centered_at(at, size(target, target)));
            targets.push((params.holds(id), look::grip_at(params, at, way, pull)));
        }
        taken.push(live::bounds((ex - 1., plot.top, 2., FLOOR - plot.top)));
        if rx != first {
            taken.push(live::bounds((
                rx.min(first),
                ry - 1.,
                (rx - first).abs(),
                2.,
            )));
        }
    }

    let notice = notice(row, plot, &taken);
    if let Some((frame, _)) = &notice {
        taken.push(live::bounds(*frame));
    }
    taken.extend(bar_heads(row, plot));
    targets.sort_by_key(|(held, _)| *held);
    let names = names(tags, taken.into_iter().map(|b| b - origin).collect()).size_full();
    div()
        .children(notice.map(|(frame, tag)| placed(frame).child(tag)))
        .child(placed(TAGS).child(names))
        .children(targets.into_iter().map(|(_, grip)| grip))
}

fn bar_heads(row: &Row, plot: Plot) -> impl Iterator<Item = Rect> + '_ {
    plot.bars(row)
        .map(|(_, (x, y, w, _))| live::bounds((x, y - 1., w, 4.)))
}

fn notice(row: &Row, plot: Plot, taken: &[Rect]) -> Option<(Frame, impl IntoElement + use<>)> {
    let (why, value) = row.notice()?;
    let width = room_for(why) + room_for(&value) + 14.;
    let busy: Vec<_> = plot
        .bars(row)
        .map(|(_, frame)| live::bounds(frame))
        .chain(taken.iter().copied())
        .collect();
    let right = std::iter::once(RIGHT).chain(busy.iter().map(|bar| f32::from(bar.left()) - 2.));
    let preferred = (RIGHT - width, plot.top + 2., width, 16.);
    let frame = [plot.top + 2., plot.top + 20., FLOOR - 16.]
        .into_iter()
        .find_map(|y| {
            right
                .clone()
                .filter(|&right| right - width >= LEFT)
                .filter(|&right| {
                    let at = live::bounds((right - width, y, width, 16.));
                    busy.iter().all(|bar| !bar.intersects(&at))
                })
                .max_by(f32::total_cmp)
                .map(|right| (right - width, y, width, 16.))
        })
        .unwrap_or(preferred);
    let at = point(px(width), px(8.));
    let tag = Name {
        at,
        ids: Vec::new(),
        says: vec![(why.into(), value)],
        hand: None,
        is_held: false,
        is_quiet: false,
        side: Side::EndsAt(at),
        has_grip: false,
        has_leader: false,
        is_needed: false,
        ink: INK,
        handle: None,
        bounds: Some(live::bounds((0., 0., width, 16.))),
    };
    Some((frame, names(vec![tag], Vec::new()).size_full()))
}
