//! What is drawn in the stage, each layer for itself, so that the light of a step leaves the
//! pattern as it is.

use super::pass::Bar;
use super::*;
use drawing::{filled, rounded, straight};
use gpui::{Background, linear_color_stop, linear_gradient, rgba};

const TEAL: u32 = 0x49ab79;
pub(super) const PALE: u32 = 0xc1f49a;
/// Of a note that sounds just now.
const SOUNDS: u32 = 0xcaff91;
const DARK_SIGN: u32 = 0x10170f;
const NEUTRAL: u32 = 0x343839;
const TIED: u32 = 0x3c5130;

const GRID: u32 = 0xffffff13;
const FOURTH: u32 = 0xffffff29;
/// Of the notes that sound, so many at most are lit.
const LIT: usize = 8;

/// From soft to loud, or from the first step to the last.
pub(super) fn between_greens(part: f32, on: bool) -> Hsla {
    let mixed = crate::widgets::mix(rgb(TEAL), rgb(PALE), part.clamp(0., 1.));
    signal(on, u32::from(mixed) >> 8)
}

/// Where the notes of a page stand in the roll.
#[derive(Clone, Copy, Debug)]
pub(super) struct Heights {
    lowest: u8,
    highest: u8,
}

impl Heights {
    pub fn of(pass: &Pass) -> Self {
        let keys = pass.bars.iter().map(|bar| bar.key);
        let (lowest, highest) =
            keys.fold((60, 72), |(low, high), key| (low.min(key), high.max(key)));
        Self { lowest, highest }
    }

    fn range(self) -> f32 {
        f32::from(self.highest - self.lowest)
    }

    pub fn y(self, key: u8) -> f32 {
        let up = f32::from(key) - f32::from(self.lowest);
        (BASE - 7. - up * (BASE - TOP - 14.) / self.range()).round()
    }

    /// The upper edge of a note that is so high.
    fn top(self, key: u8, high: f32) -> f32 {
        (self.y(key) - high * 0.5).round()
    }

    fn thick(self) -> f32 {
        (202. / self.range()).round().clamp(6., 8.)
    }

    /// Each C that has room for its name.
    pub fn octaves(self) -> Vec<(u8, f32)> {
        let mut octaves = Vec::<(u8, f32)>::new();
        for key in (self.lowest..=self.highest).filter(|key| key % 12 == 0) {
            let y = self.y(key);
            if octaves.last().is_none_or(|last| last.1 - y >= 13.) {
                octaves.push((key, y));
            }
        }
        octaves
    }
}

/// The points of the window in a picture that covers the stage.
#[derive(Clone, Copy)]
struct Sheet {
    origin: Pos,
}

/// Only what of a block lies in front of the right edge, and never less than one pixel of a
/// display that has one for a point.
pub(super) fn in_sight((x, y, w, h): Frame) -> Option<Frame> {
    let w = w.min(RIGHT - x);
    (w > 0. && h > 0.).then(|| (x.min(RIGHT - 1.), y, w.max(1.), h.max(1.)))
}

impl Sheet {
    fn at(self, x: f32, y: f32) -> Pos {
        self.origin + point(px(x), px(y))
    }

    fn rect(self, (x, y, w, h): Frame) -> Rect {
        Rect::new(self.at(x, y), size(px(w), px(h)))
    }

    fn block(self, frame: Frame, radius: f32, color: impl Into<Background>) -> Option<Shape> {
        let (x, y, w, h) = in_sight(frame)?;
        let radius = radius.min(w * 0.5).min(h * 0.5);
        rounded(self.rect((x, y, w, h)), px(radius), color)
    }

    /// From one height to another, in the middle of a pixel also where a point has only one.
    fn upright(
        self,
        x: f32,
        [top, bottom]: [f32; 2],
        color: impl Into<Background>,
    ) -> Option<Shape> {
        let x = x.round() + 0.5;
        self.line(&[(x, top), (x, bottom)], 1., color)
    }

    fn line(
        self,
        points: &[(f32, f32)],
        width: f32,
        color: impl Into<Background>,
    ) -> Option<Shape> {
        if points.iter().any(|(x, _)| *x > RIGHT + 1.) {
            return None;
        }
        let points: Vec<_> = points.iter().map(|&(x, y)| self.at(x, y)).collect();
        straight(&points, width, color)
    }
}

/// How a step looks, whether it sounds or not.
#[derive(Clone, Copy)]
struct Sign {
    kind: i32,
    color: Hsla,
}

impl Sign {
    /// With its middle there.
    fn shapes(self, sheet: Sheet, x: f32, y: f32) -> Vec<Option<Shape>> {
        let Self { kind, color } = self;
        let block = |dx: f32, dy: f32, w, h, r| {
            sheet.block(((x + dx).round(), (y + dy).round(), w, h), r, color)
        };
        let angle = |ends: f32, tip: f32| {
            let points = [(x - 5., y + ends), (x, y + tip), (x + 5., y + ends)];
            sheet.line(&points, 2., color)
        };
        match ROWS.iter().position(|row| *row == kind) {
            Some(0) => vec![angle(4., -1.), block(-5., -5., 10., 2., 1.)],
            Some(1) => [-5., -1., 3.].map(|dy| block(-5., dy, 10., 2., 1.)).into(),
            Some(2) => vec![block(-5., 0., 7., 5., 2.5), block(0., -5., 2., 8., 1.)],
            Some(3) => vec![angle(-4., 1.), block(-5., 3., 10., 2., 1.)],
            Some(4) => Vec::new(),
            _ => vec![block(-1.5, -1.5, 3., 3., 1.5)],
        }
    }
}

/// The columns of a picture, and what the steps in them are.
#[derive(Clone)]
struct Columns {
    width: f32,
    /// Those that one sees.
    count: usize,
    /// Of the lane that is open and of the lane Step.
    lengths: [usize; 2],
    lane: StepLane,
    values: Vec<i32>,
    kinds: Vec<i32>,
    sounds: Vec<bool>,
    on: bool,
}

impl Columns {
    fn of(pass: &Pass, shown: &Shown) -> Self {
        let numbers = Numbers(shown.heard);
        let lane = Place::of(shown.open).lane;
        let width = shown.scale(COLUMN);
        let count = columns_in_sight(numbers.columns(), width);
        let steps = |lane, steps: &[usize]| {
            let step = |column| steps.get(column).copied().unwrap_or(0);
            let value = |column| numbers.step(lane, step(column));
            (0..count).map(value).collect()
        };
        Self {
            width,
            count,
            lengths: [numbers.length(lane), numbers.count(STEPS)],
            lane,
            values: steps(lane, &pass.steps),
            kinds: steps(StepLane::Kind, &pass.kinds),
            sounds: (0..count)
                .map(|n| pass.sounds.get(n) == Some(&true))
                .collect(),
            on: shown.is_on,
        }
    }

    fn x(&self, column: f64) -> f32 {
        LEFT + column as f32 * self.width
    }

    /// Where the last one of them ends.
    fn right(&self) -> f32 {
        self.x(self.count as f64).min(RIGHT)
    }

    /// All that a picture of them is made of.
    fn numbers(&self) -> Vec<f64> {
        let flags = [self.on.into(), self.lane as usize, self.count];
        let flags = flags.into_iter().chain(self.lengths).map(|n| n as f64);
        let steps = self.values.iter().chain(&self.kinds).map(|v| f64::from(*v));
        let sounds = self
            .sounds
            .iter()
            .map(|sounds| f64::from(u8::from(*sounds)));
        flags
            .chain([self.width.into()])
            .chain(steps)
            .chain(sounds)
            .collect()
    }

    fn green(&self, color: u32, alpha: f32) -> Hsla {
        signal(self.on, color).opacity(alpha)
    }

    /// The ground of a step that holds on, dark enough for the sign on it also without color.
    fn tied(&self, alpha: f32) -> Hsla {
        Hsla::from(rgb(if self.on { TIED } else { 0x4b5052 })).opacity(alpha)
    }

    fn pattern(&self, sheet: Sheet) -> Vec<Option<Shape>> {
        let high = FOOT - BAR;
        let mut shapes = Vec::new();
        for column in 0..self.count {
            let x = self.x(column as f64);
            let ground = if column % 4 == 0 {
                0xffffff0c
            } else {
                0xffffff06
            };
            shapes.push(sheet.block((x + 1., BAR, self.width - 2., high), 2., rgba(ground)));
        }
        for column in 0..self.count {
            let x = self.x(column as f64);
            let value = self.values[column];
            let strong = if column >= self.lengths[0] { 0.7 } else { 1. };
            match self.lane {
                StepLane::Kind => self.kind(sheet, column, strong, &mut shapes),
                StepLane::Hits => {
                    for hit in 0..value {
                        let y = FOOT - high * (hit + 1) as f32 / 8.;
                        let color = match self.sounds[column] {
                            true => between_hits(hit, self.on).opacity(strong),
                            false => Hsla::from(rgb(look::SILVER)).opacity(0.42 * strong),
                        };
                        let at = (x + 3., y + 1., self.width - 6., high / 8. - 2.);
                        shapes.push(sheet.block(at, 2., color));
                    }
                }
                lane => {
                    let y = height_of(lane, value).round();
                    let ground = if lane == StepLane::Pitch {
                        MIDDLE
                    } else {
                        FOOT
                    };
                    let (colors, edge) = match self.sounds[column] {
                        true => (
                            [self.green(look::GREEN, 0.8), self.green(TEAL, 0.4)],
                            self.green(PALE, strong),
                        ),
                        false => {
                            let silver = Hsla::from(rgb(look::SILVER));
                            let colors = [silver.opacity(0.33), silver.opacity(0.1)];
                            (colors, silver.opacity(0.56 * strong))
                        }
                    };
                    let [far, near] = colors.map(|color| color.opacity(strong));
                    let inset = if self.width >= 36. { 5. } else { 3. };
                    let (x, w) = (x + inset, self.width - 2. * inset);
                    let down = if y > ground { 0. } else { 180. };
                    let fill = linear_gradient(
                        down,
                        linear_color_stop(far, 0.),
                        linear_color_stop(near, 1.),
                    );
                    shapes.push(sheet.block((x, y.min(ground), w, (y - ground).abs()), 2., fill));
                    let top = if y > ground { y - 2. } else { y };
                    let top = top.clamp(BAR, FOOT - 2.);
                    shapes.push(sheet.block((x, top, w, 2.), 1., edge));
                }
            }
        }
        for column in (0..self.count).step_by(4) {
            shapes.push(sheet.upright(self.x(column as f64), [BAR, FOOT], rgba(FOURTH)));
        }
        match self.lane {
            StepLane::Kind => shapes.extend((1..6).map(|row| {
                let y = (BAR + row as f32 * high / 6.).round() + 0.5;
                sheet.line(&[(LEFT, y), (self.right(), y)], 1., rgba(GRID))
            })),
            StepLane::Velocity | StepLane::Length | StepLane::Pitch => {
                let y = height_of(self.lane, self.lane.neutral()).round() + 0.5;
                shapes.push(sheet.line(&[(LEFT, y), (self.right(), y)], 1., rgba(0xffffff46)));
            }
            StepLane::Hits | StepLane::Chance => {}
        }
        shapes
    }

    /// One column of the lane Step.
    fn kind(&self, sheet: Sheet, column: usize, strong: f32, shapes: &mut Vec<Option<Shape>>) {
        let x = self.x(column as f64);
        let middle = x + self.width * 0.5;
        for kind in ROWS {
            let y = height_of(StepLane::Kind, kind).round();
            if self.values[column] != kind {
                let color = Hsla::from(rgb(look::SILVER)).opacity(0.36 * strong);
                let x = (middle - 1.).round();
                shapes.push(sheet.block((x, y - 1., 2., 2.), 1., color));
                continue;
            }
            if kind == TIE && column > 0 {
                let before = height_of(StepLane::Kind, self.values[column - 1]).round();
                let color = self.tied(strong);
                shapes.push(sheet.line(&[(x - 5., before), (x + 5., y)], 6., color));
            }
            let (color, ink) = match kind {
                REST => (rgba(0xffffff0c).into(), rgb(DIM).into()),
                TIE => (self.tied(strong), rgb(DIM).into()),
                _ => (self.green(PALE, strong), rgb(DARK_SIGN).into()),
            };
            shapes.push(sheet.block((x + 2., y - 7., self.width - 4., 14.), 3., color));
            shapes.extend(Sign { kind, color: ink }.shapes(sheet, middle, y));
        }
    }

    fn cells(&self, sheet: Sheet) -> Vec<Option<Shape>> {
        let mut shapes = Vec::new();
        for column in 0..self.count {
            let x = self.x(column as f64);
            let kind = self.kinds[column];
            let strong = if column >= self.lengths[1] { 0.7 } else { 1. };
            let is_tied = kind == TIE;
            let goes_on = self.kinds.get(column + 1) == Some(&TIE);
            let color = match kind {
                REST => rgba(0xffffff0c).into(),
                _ if is_tied || goes_on => self.tied(strong),
                _ => Hsla::from(rgb(NEUTRAL)).opacity(strong),
            };
            shapes.push(sheet.block((x + 1., FOOT, self.width - 2., CELL), 4., color));
            if is_tied && column > 0 {
                // Over the round corners of both.
                shapes.push(sheet.block((x - 5., FOOT, 10., CELL), 0., color));
            }
            let ink = match kind {
                REST => rgb(DIM).into(),
                _ if self.sounds[column] => self.green(PALE, strong),
                _ => Hsla::from(rgb(INK)).opacity(strong),
            };
            let sign = Sign { kind, color: ink };
            shapes.extend(sign.shapes(sheet, x + self.width * 0.5, FOOT + CELL * 0.5));
        }
        shapes
    }

    /// Where the pattern ends, and the lane if it has a length of its own.
    fn ends(&self, sheet: Sheet, own: bool) -> Vec<Option<Shape>> {
        let ink = || Hsla::from(rgb(INK));
        let [lane, steps] = self.lengths.map(|length| self.x(length as f64).min(RIGHT));
        let mut shapes = Vec::new();
        if own {
            shapes.extend([
                sheet.upright(lane, [BAR, FOOT], rgba(0xd7dad988)),
                sheet.line(&[(lane - 8., BAR + 0.5), (lane, BAR + 0.5)], 1., ink()),
            ]);
        }
        if !own || lane != steps {
            shapes.push(sheet.upright(steps, [BAR, FOOT], rgba(0xd7dad944)));
        }
        let foot = RULER + 7.;
        shapes.extend([
            sheet.upright(steps, [FOOT, foot], ink()),
            sheet.line(&[(steps - 9., foot - 0.5), (steps, foot - 0.5)], 1., ink()),
        ]);
        shapes
    }

    fn light(&self, sheet: Sheet, light: &Light) -> Vec<Option<Shape>> {
        let Light { now, lines, .. } = *light;
        let strong = || self.green(PALE, 0.16);
        let weak = || rgba(0xffffff13).into();
        let x = self.x(now.column as f64);
        let [from, to] = lines;
        let bent = [(from, BASE), (to, BASE), (x + self.width, BAR), (x, BAR)];
        let bent = bent.map(|(x, y)| sheet.at(x.min(RIGHT), y));
        let in_lane = |color: Hsla| {
            let at = (x + 1., BAR, self.width - 2., FOOT - BAR);
            sheet.block(at, 2., color)
        };
        let first = self.x(now.step as f64);
        let cell =
            |x: f32, color: Hsla| sheet.block((x + 1., FOOT, self.width - 2., CELL), 4., color);
        let mut shapes = vec![
            sheet.block((from, TOP, to - from, BASE - TOP), 0., strong()),
            filled(&bent, strong()),
            in_lane(if light.is_in_lane { strong() } else { weak() }),
        ];
        if now.step != now.column {
            shapes.push(cell(x, weak()));
        }
        match self.sounds.get(now.column) == Some(&true) {
            true => {
                shapes.push(cell(first, self.green(PALE, 1.)));
                let sign = Sign {
                    kind: self.kinds[now.column],
                    color: rgb(DARK_SIGN).into(),
                };
                shapes.extend(sign.shapes(sheet, first + self.width * 0.5, FOOT + CELL * 0.5));
            }
            false => shapes.push(cell(first, weak())),
        }
        shapes
    }
}

/// The blocks of the lane Hits, from below.
fn between_hits(hit: i32, on: bool) -> Hsla {
    let part = hit as f32 / 7.;
    let mixed = crate::widgets::mix(rgb(look::GREEN), rgb(PALE), part);
    signal(on, u32::from(mixed) >> 8)
}

/// The lines of the time above, bent to the columns below.
fn grid(sheet: Sheet, lines: &[f64], columns: &Columns, heights: Heights) -> Vec<Option<Shape>> {
    let octaves = heights.octaves().into_iter();
    let right = columns.right();
    let across =
        octaves.map(|(_, y)| sheet.line(&[(LEFT, y + 0.5), (right, y + 0.5)], 1., rgba(GRID)));
    let down = lines.iter().enumerate().flat_map(|(n, time)| {
        let (now, column) = (columns.x(*time).round(), columns.x(n as f64));
        let [roll, bent] = match n % 4 {
            0 => [FOURTH, 0xffffff46],
            _ => [GRID, FOURTH],
        };
        [
            sheet.upright(now, [TOP, BASE], rgba(roll)),
            sheet.line(&[(now + 0.5, BASE), (column + 0.5, BAR)], 1., rgba(bent)),
        ]
    });
    across.chain(down).collect()
}

fn note(
    sheet: Sheet,
    bar: &Bar,
    repeats: bool,
    columns: &Columns,
    heights: Heights,
) -> Option<Shape> {
    let x = columns.x(bar.from);
    let wide = columns.x(bar.to) - x;
    let high = heights.thick();
    let at = (x, heights.top(bar.key, high), wide, high);
    if bar.is_left_out {
        let wide = wide.min(RIGHT - x);
        let has_room = wide > 2.;
        let at = sheet.rect((x, at.1, wide, high));
        let color = Hsla::from(rgb(look::SILVER)).opacity(0.72);
        return has_room.then(|| drawing::rounded_line(at, 2., 1., color))?;
    }
    let loud = f32::from(bar.velocity) / 127.;
    let strong = (0.29 + 0.71 * loud) * if repeats { 0.58 } else { 1. };
    let color = between_greens((loud - 0.32) * 1.6, columns.on);
    sheet.block(at, 2., color.opacity(strong))
}

pub(super) fn all(own: &Arpeggio, shown: &Shown, layout: Layout) -> Vec<Picture> {
    let at = layout.stage();
    let sheet = move |b: Rect| Sheet {
        origin: b.origin - point(px(at.0), px(at.1)),
    };
    let pass = &own.pass;
    let columns = Columns::of(pass, shown);
    let heights = Heights::of(pass);
    let has_own = Place::of(shown.open).lane.lengths().1.is_some();
    let of_roll = [
        f64::from(u8::from(shown.is_on)),
        columns.width.into(),
        heights.lowest.into(),
        heights.highest.into(),
    ];
    let picture = |of: Vec<f64>, draw: Box<dyn Fn(Sheet) -> Vec<Option<Shape>>>| Picture {
        at,
        of,
        draw: Box::new(move |b| draw(sheet(b)).into_iter().flatten().collect()),
    };

    let lines = pass.lines.clone();
    let right = f64::from(columns.right());
    let of_grid = of_roll
        .into_iter()
        .chain([right])
        .chain(lines.iter().copied())
        .collect();
    let on_grid = columns.clone();
    let grid = picture(
        of_grid,
        Box::new(move |sheet| grid(sheet, &lines, &on_grid, heights)),
    );

    // What comes behind a pattern of fewer than sixteen steps repeats it.
    let steps = columns.lengths[1];
    let end = (pass.lines.get(steps).copied()).filter(|_| steps < COLUMNS);
    let bars = pass.bars.clone();
    let of_notes = bars.iter().flat_map(|bar| {
        let sign = if bar.is_left_out { -1. } else { 1. };
        [
            bar.from,
            bar.to,
            bar.key.into(),
            sign * f64::from(bar.velocity),
        ]
    });
    let of_notes = of_roll.into_iter().chain(end).chain(of_notes).collect();
    let in_roll = columns.clone();
    let notes = picture(
        of_notes,
        Box::new(move |sheet| {
            let repeats = |bar: &Bar| end.is_some_and(|end| bar.from >= end);
            let note = |bar: &Bar| note(sheet, bar, repeats(bar), &in_roll, heights);
            bars.iter().map(note).collect()
        }),
    );

    let drawn = columns.clone();
    let pattern = picture(
        columns.numbers(),
        Box::new(move |sheet| drawn.pattern(sheet)),
    );
    let drawn = columns.clone();
    let cells = picture(columns.numbers(), Box::new(move |sheet| drawn.cells(sheet)));
    let of_ends = (columns.lengths.into_iter().map(|n| n as f64))
        .chain([columns.width.into(), f64::from(u8::from(has_own))]);
    let drawn = columns.clone();
    let ends = picture(
        of_ends.collect(),
        Box::new(move |sheet| drawn.ends(sheet, has_own)),
    );

    let light = light(own, shown);
    let of_light = light
        .iter()
        .flat_map(|light| light.numbers(&columns))
        .collect();
    let drawn = columns.clone();
    let light = picture(
        of_light,
        Box::new(move |sheet| {
            let shapes = light.iter().flat_map(|light| light.shapes(sheet, &drawn));
            shapes.collect()
        }),
    );

    let playhead = own.now.and_then(|now| now.playhead);
    let playhead = playhead.map(|now| columns.x(now).round());
    let playhead = playhead.filter(|x| *x <= RIGHT);
    let line = picture(
        playhead.into_iter().map(f64::from).collect(),
        Box::new(move |sheet| {
            let line = |x: f32| sheet.upright(x, [TOP, BASE], rgb(0xffffff));
            playhead.into_iter().map(line).collect()
        }),
    );

    // What the hand has just drawn.
    let touch = own.touch.filter(|touch| touch.column < columns.count);
    let of_touch = touch.map(
        |Touch {
             lane,
             column,
             value,
             ..
         }| {
            [
                lane as usize as f64,
                column as f64,
                value.into(),
                columns.width.into(),
            ]
        },
    );
    let touch = picture(
        of_touch.into_iter().flatten().collect(),
        Box::new(move |sheet| {
            let drawn = touch.map(|touch| drawn_now(sheet, touch, columns.width, columns.lane));
            drawn.into_iter().flatten().collect()
        }),
    );
    vec![grid, notes, pattern, cells, ends, light, line, touch]
}

fn drawn_now(sheet: Sheet, touch: Touch, width: f32, open: StepLane) -> Vec<Option<Shape>> {
    let Touch {
        lane,
        column,
        value,
        ..
    } = touch;
    let (x, end) = pattern::ends_of(column, width);
    let (x, w) = (x + 1., end - x - 2.);
    let lit = || Hsla::from(rgba(0xffffff13));
    if lane != open {
        return vec![sheet.block((x, FOOT, w, CELL), 4., lit())];
    }
    let mut shapes = vec![sheet.block((x, BAR, w, FOOT - BAR), 2., lit())];
    if lane != StepLane::Kind {
        let y = height_of(lane, value).round().clamp(BAR, FOOT - 2.);
        shapes.push(sheet.block((x, y, w, 2.), 1., rgb(PALE)));
    }
    shapes
}

/// The step that plays now and the notes that sound.
pub(super) struct Light {
    pub now: Now,
    /// The left and the right edge of the step in the roll.
    lines: [f32; 2],
    /// The player says the step of the lane Step. Without the place in the song nobody knows
    /// where a lane is then that does not fit into it.
    pub is_in_lane: bool,
    pub notes: Vec<Frame>,
}

pub(super) fn light(own: &Arpeggio, shown: &Shown) -> Option<Light> {
    own.light(&Columns::of(&own.pass, shown), Heights::of(&own.pass))
}

impl Light {
    fn numbers(&self, columns: &Columns) -> Vec<f64> {
        let Self {
            now, lines, notes, ..
        } = self;
        let notes = notes.iter().flat_map(|&(x, y, w, h)| [x, y, w, h]);
        let numbers = lines.iter().copied().chain(notes).map(f64::from);
        let steps = [now.column, now.step].map(|n| n as f64);
        columns
            .numbers()
            .into_iter()
            .chain(steps)
            .chain(numbers)
            .collect()
    }

    fn shapes(&self, sheet: Sheet, columns: &Columns) -> Vec<Option<Shape>> {
        let mut shapes = columns.light(sheet, self);
        let color = signal(columns.on, SOUNDS);
        shapes.extend(self.notes.iter().map(|at| sheet.block(*at, 2., color)));
        shapes
    }
}

impl Arpeggio {
    fn light(&self, columns: &Columns, heights: Heights) -> Option<Light> {
        let now = self.now.filter(|now| now.column < columns.count)?;
        let line = |n: usize| {
            self.pass
                .lines
                .get(n)
                .map(|time| columns.x(*time).min(RIGHT))
        };
        let lines = [line(now.column)?, line(now.column + 1)?];
        // Each key once, with the newest of its notes that has begun.
        let time = now.playhead.unwrap_or(self.pass.lines[now.column]);
        let bar = |down: &Down| {
            let of_key = |bar: &&Bar| bar.key == down.key && !bar.is_left_out;
            let bars = self.pass.bars.iter().filter(of_key);
            let bar = bars.filter(|bar| bar.from <= time + 1e-6).next_back()?;
            let (x, high) = (columns.x(bar.from), heights.thick() + 2.);
            let wide = columns.x(bar.to) - x;
            Some((x, heights.top(bar.key, high), wide, high))
        };
        let [lane, steps] = columns.lengths;
        let newest = self.strikes.sounds.iter().rev().take(LIT);
        Some(Light {
            now,
            lines,
            is_in_lane: now.playhead.is_some() || steps.is_multiple_of(lane),
            notes: newest.filter_map(bar).collect(),
        })
    }
}
