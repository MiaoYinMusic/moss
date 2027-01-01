//! What the windows share that turn a sound down: the last eight quarters of the song, with what
//! came in, what went out and what was taken away, and the words and buttons around them.

use super::*;
use drawing::{Shape, shaded_below, straight};
use family::live::{BETWEEN_BLOCKS, Picture, SILENT, Shown};
use gpui::{FontWeight, SharedString, Stateful, rgb, rgba};
use history::{History, Piece};
use moss_project_model::{Bars, TICKS_PER_QUARTER, Ticks};
use moss_project_session::EffectSlice;
use parts::{Frame, placed};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[cfg(any(test, feature = "capture"))]
pub(super) mod bench;
pub(super) mod compressor;
#[cfg(all(feature = "offscreen", feature = "capture"))]
pub(super) mod cost;
pub(super) mod gain;
pub(super) mod gate;
pub(super) mod limiter;
#[cfg(test)]
mod test_parts;

type Values = BTreeMap<u16, f64>;

fn with(values: &Values, changes: &[(u16, f64)]) -> Values {
    let mut values = values.clone();
    values.extend(changes.iter().copied());
    values
}

fn numbers(values: &Values, ids: &[u16]) -> Vec<f64> {
    ids.iter().map(|id| values[id]).collect()
}

/// How many quarters one sees.
const QUARTERS: i64 = 8;
/// The switches that let everybody hear something else than the sound: what the detector hears,
/// and what is taken away. Each device that has them has these numbers.
pub(super) const LISTEN: u16 = 23;
pub(super) const DELTA: u16 = 28;
/// The filters of the detector.
pub(super) const LOW_CUT: u16 = 12;
pub(super) const FILTER: u16 = 21;
pub(super) const FREQUENCY: u16 = 22;

const AXIS: u32 = 0xa4a9ab; // The words along a picture.
const COMING: u32 = 0xc2cbcc; // The line of what comes in.
const LINE: u32 = 0xffffff13; // A line behind a picture.
const GROUND: [u32; 2] = [0x97ea79, 0x42a578]; // Below what goes out, at its top and its foot.
/// How strong the lines are of the pass before, and of a song that stands.
const PAST_STRENGTH: f32 = 0.42;

/// What the device has done to one slice, in dB. The output and the reduction are those of this
/// input, also if they come later.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Reading {
    pub input: f32,
    pub output: f32,
    /// What the detector has found.
    pub level: f32,
    /// The most of this slice.
    pub reduction: f32,
    /// What was taken away as it began. Its peak is mostly there or when a hit comes, which is
    /// before the device grips.
    pub begins: f32,
}

impl Reading {
    /// `later` is the slice in which the sound of the first one comes out.
    fn of(came: &EffectSlice, later: &EffectSlice, before: f32) -> Self {
        Self {
            input: decibels(came.input),
            level: decibels(came.level),
            output: decibels(later.output),
            reduction: later.reduction,
            begins: later.reduction.min(before),
        }
    }
}

/// Silence is 120 dB below the top, deeper than any picture shows.
fn decibels(peak: f32) -> f32 {
    20. * peak.max(1e-6).log10()
}

/// The channels of the history.
const INPUT: usize = 0;
const OUTPUT: usize = 1;
const REDUCTION: usize = 2;
const KEY: usize = 3;

/// `later` is the slice in which the sound of the first one comes out. The detector does not count:
/// it can fall slowly behind a sound, and nobody hears what a side chain does to silence.
fn sounds(came: &EffectSlice, later: &EffectSlice) -> bool {
    came.input.max(later.output) > SILENT
}

/// When the last sound was there. Somebody can play or speak while the song stands.
#[derive(Default)]
struct Ear {
    /// Whether what sounds now is the song. In a count-in the transport already moves, but what
    /// one plays there has no place in the song.
    is_song: bool,
    heard: Option<Instant>,
}

impl Ear {
    /// Whether there is a moment of now: always while the song plays, also in a rest, and while
    /// it stands or is counted in as long as something sounds.
    fn hear(&mut self, slices: &[(Option<f64>, EffectSlice)], news: &News) -> bool {
        if let Some((at, _)) = slices.last() {
            self.is_song = at.is_some();
        }
        self.is_song &= news.song.is_playing;
        // The engine gives slices of silence, too, and the first ones of a window are old.
        if let Some(behind) = (slices.iter().rev()).position(|(_, slice)| sounds(slice, slice)) {
            let ago = behind as f64 * EffectSlice::FRAMES as f64 / news.song.rate;
            self.heard = news.now.checked_sub(Duration::from_secs_f64(ago));
        }
        let is_near = |heard| news.now.saturating_duration_since(heard) < BETWEEN_BLOCKS;
        self.is_song || self.heard.is_some_and(is_near)
    }
}

/// What one hears now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Now {
    /// The most that was taken away since the last picture.
    pub most: f32,
    /// What the detector has found last, and what was taken away then.
    pub level: f32,
    pub reduction: f32,
}

/// As a number says it. Less is not seen in a picture either.
fn tenths(db: f32) -> i32 {
    (db * 10.).round() as i32
}

/// What a device has done since its window was opened first. The moment of now is there for all
/// that one hears. The rest counts only what the song plays, because nothing else has a place.
#[derive(Default)]
pub(super) struct Pass {
    seen: u64,
    has_asked: bool,
    /// The next answer is still about another song.
    skips: bool,
    /// Slices whose sound has not come out yet, with their places in quarters.
    waiting: VecDeque<(Option<f64>, EffectSlice)>,
    history: History<4>,
    last: Option<f64>,
    /// The reduction of the last slice that came out.
    before: f32,
    beats: Vec<Beat>,
    ear: Ear,
    now: Option<Now>,
    /// The most that was taken away since somebody has cleared it.
    max: Option<f32>,
}

impl Pass {
    fn forget(&mut self) {
        *self = Self {
            seen: self.seen,
            skips: true,
            ..Self::default()
        };
    }

    /// `dot` is what moves the dot of this window, in dB, and `output` is what the line of the
    /// output shows for a reading. True if a picture or a word changes.
    pub fn hear(
        &mut self,
        news: &News,
        dot: impl Fn(Now) -> [f32; 2],
        output: impl Fn(&Reading) -> f32,
    ) -> bool {
        let Song {
            beat, bpm, rate, ..
        } = news.song;
        let length = EffectSlice::FRAMES as f64;
        let late = (f64::from(news.ask.latency()) / length).round() as usize;
        let quarters = length / rate * bpm / 60.;
        let before = self.seen_of_now(&dot);
        let mut is_new = false;
        // The first answer is from before the window was open. Only its end is now.
        let is_first = !std::mem::replace(&mut self.has_asked, true);
        let mut now = None::<Now>;
        let mut slices = news.ask.slices(&mut self.seen);
        if std::mem::take(&mut self.skips) {
            slices.clear();
        }
        let is_live = self.ear.hear(&slices, news);
        let is_song = self.ear.is_song;
        for (at, slice) in slices {
            let before = std::mem::replace(&mut self.before, slice.reduction);
            self.waiting.push_back((at, slice));
            while self.waiting.len() > late {
                let (at, came) = self.waiting.pop_front().expect("more than are late");
                let reading = Reading::of(&came, &slice, before);
                // Between two sounds of a song that stands, the last one is still now.
                if at.is_some() || !is_song && sounds(&came, &slice) {
                    let most = now.filter(|_| !is_first).map_or(0., |now| now.most);
                    now = Some(Now {
                        most: most.max(reading.reduction),
                        level: reading.level,
                        reduction: reading.reduction,
                    });
                }
                let Some(at) = at else { continue };
                if !is_first {
                    let max = self.max.unwrap_or(0.).max(reading.reduction);
                    self.max = Some(max);
                }
                // Two slices beside each other, and room for a change of the tempo.
                let is_jump = |last| at < last || at - last > 2.5 * quarters;
                if self.last.replace(at).is_some_and(is_jump) {
                    self.history.leave();
                }
                let mut levels = [0.; 4];
                levels[INPUT] = reading.input;
                levels[OUTPUT] = output(&reading);
                levels[REDUCTION] = reading.reduction;
                levels[KEY] = reading.level;
                is_new |= self.history.add(at, levels);
            }
        }
        self.now = now.or(self.now).filter(|_| is_live);
        if !is_song {
            is_new |= self.history.rest();
        }
        // Before it has heard anything, the place where the song will begin.
        let from = (self.last.unwrap_or(beat) / QUARTERS as f64).floor() as i64 * QUARTERS;
        let beats = beats(news.ask.bars(), from);
        let has_other_beats = self.beats != beats;
        self.beats = beats;
        is_new || has_other_beats || before != self.seen_of_now(&dot)
    }

    /// What one sees of [`Self::now`] and of Max.
    fn seen_of_now(&self, dot: impl Fn(Now) -> [f32; 2]) -> (Option<[i32; 3]>, Option<i32>) {
        let now = self.now.map(|now| {
            let [x, y] = dot(now);
            [now.most, x, y].map(tenths)
        });
        (now, self.max.map(tenths))
    }

    /// Max begins anew.
    pub fn clear_max(&mut self) {
        self.max = None;
    }

    /// The highest that the detector has found in all that one still sees, in dB.
    pub fn highest_level(&self) -> Option<f32> {
        self.history.highest(KEY)
    }

    /// Whether what sounds now is the song, and no count-in.
    pub fn is_song(&self) -> bool {
        self.ear.is_song
    }

    /// What the detector finds now, in dB.
    pub fn level(&self) -> Option<f32> {
        self.now.map(|now| now.level)
    }

    /// The lines behind the history, its eight beats and the line of now: always ten. One sees
    /// `seen` dB from 0 down, with a line `every` so many.
    pub fn pictures(&self, plot: Frame, seen: f32, every: f32, shown: &Shown) -> Vec<Picture> {
        let on = shown.is_on;
        let has_key = shown.data.side_chain.is_some();
        let draw = move |piece: &Piece<4>, b: Rect| trace(piece, b, seen, on, has_key);
        let of = [f64::from(seen), f64::from(u8::from(has_key))];
        self.drawn(plot, grid_lines(0., seen, every), &of, draw, on)
    }

    /// The same for a window that has other lines there. `of` is all that `draw` depends on.
    pub fn drawn(
        &self,
        plot: Frame,
        levels: Vec<(f32, u32)>,
        of: &[f64],
        draw: impl Fn(&Piece<4>, Rect) -> Vec<Shape> + Clone + 'static,
        on: bool,
    ) -> Vec<Picture> {
        let (x, y, w, h) = plot;
        let uprights = self.beats.iter().map(|beat| (beat.at, beat.opens_bar));
        let mut pictures = vec![grid(plot, uprights.collect(), levels)];
        pictures.extend(self.history.pieces(plot, of, draw));
        let head = self.history.head();
        let ink = look::signal(on, look::INK);
        pictures.push(Picture {
            at: (x + head.unwrap_or(0.) * w, y, 1., h),
            of: vec![f64::from(u8::from(head.is_some()))],
            draw: Box::new(move |b| {
                let line = head.and_then(|_| upright(b, b.left(), 1.2, ink));
                line.into_iter().collect()
            }),
        });
        pictures
    }

    /// Where one is in the song, below the history.
    pub fn beat_words(&self, (x, y, w, h): Frame) -> impl Iterator<Item = (Frame, Div)> {
        let long = if w < 40. * QUARTERS as f32 { 10 } else { 100 };
        self.beats.iter().filter_map(move |beat| {
            let (bar, number) = beat.word?;
            let (says, color) = match number {
                // From there on the word has no room.
                1 if bar < long => (format!("{} {bar}", t!("Bar")), look::INK),
                1 => (bar.to_string(), look::INK),
                _ => (format!("{bar}.{number}"), AXIS),
            };
            let word = axis_word(says).text_color(rgb(color));
            Some(((x + beat.at * w + 4., y + h + 7., 44., 16.), word))
        })
    }

    /// What stands in the history until something sounds, with its middle here.
    pub fn nothing_yet(&self, (x, y): (f32, f32)) -> Option<(Frame, Div)> {
        let is_empty = self.history.head().is_none() && self.ear.heard.is_none();
        let says = tag(t!("No Input Yet"), rgb(AXIS).into());
        let row = div().flex().justify_center().child(says);
        is_empty.then_some(((x - 60., y - 8., 120., 16.), row))
    }

    /// The numbers beside [`status`].
    pub fn status_words(&self, layout: Layout, is_on: bool) -> [(Frame, Div); 2] {
        let max = parts::reduction::text(self.max, true);
        let max = div()
            .flex()
            .justify_end()
            .whitespace_nowrap()
            .text_size(px(12.))
            .line_height(px(24.))
            .font_weight(FontWeight::SEMIBOLD)
            .font_features(widgets::even_digits())
            .text_color(look::signal(is_on, look::GOLD))
            .child(max);
        let (x, y, w, h) = max_frame(layout);
        let reduction = parts::reduction::number(self.now.map(|now| now.most), is_on).text_center();
        [
            (reduction_frame(layout), reduction),
            ((x + w - 69., y, 65., h), max),
        ]
    }
}

/// A place in the history that has a line: each quarter, and where a bar begins.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Beat {
    /// From 0 to 1 of the whole width.
    at: f32,
    opens_bar: bool,
    /// The bar and its beat, from 1 on, if this is a beat and there is room for the word.
    word: Option<(i64, i64)>,
}

/// The lines of eight quarters, with those at both ends.
fn beats(bars: &Bars, from: i64) -> Vec<Beat> {
    let start = from * TICKS_PER_QUARTER;
    let length = QUARTERS * TICKS_PER_QUARTER;
    let end = start + length;
    let mut places: BTreeSet<Ticks> = (0..=QUARTERS)
        .map(|n| start + n * TICKS_PER_QUARTER)
        .collect();
    let mut bar = bars.at(start);
    while bar.start < end {
        if bar.start > start {
            places.insert(bar.start);
        }
        bar = bars.at(bar.end);
    }
    let opens_bar = |tick| bars.at(tick).start == tick;
    // A bar comes before the beats beside it.
    let mut worded = Vec::<Ticks>::new();
    for is_bar in [true, false] {
        for &tick in places.range(start.max(0)..end.max(0)) {
            let bar = bars.at(tick);
            let is_beat = (tick - bar.start) % bar.signature.beat_length() == 0;
            let has_room = (worded.iter()).all(|other| (tick - other).abs() >= TICKS_PER_QUARTER);
            if opens_bar(tick) == is_bar && is_beat && has_room {
                worded.push(tick);
            }
        }
    }
    let beat = |&tick: &Ticks| {
        let bar = bars.at(tick);
        let number = (tick - bar.start) / bar.signature.beat_length();
        Beat {
            at: (tick - start) as f32 / length as f32,
            opens_bar: opens_bar(tick),
            word: worded
                .contains(&tick)
                .then_some((bar.index + 1, number + 1)),
        }
    };
    places.iter().map(beat).collect()
}

/// A word of 11 along a picture.
fn axis_word(says: impl Into<SharedString>) -> Div {
    div()
        .whitespace_nowrap()
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(rgb(AXIS))
        .child(says.into())
}

/// The same word where lines pass behind it.
fn tag(says: impl Into<SharedString>, color: Hsla) -> Div {
    axis_word(says)
        .px(px(4.))
        .rounded(px(3.))
        .bg(rgb(parts::tags::GROUND))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
}

/// The levels of a picture that have a line or a word, one `every` so many dB, each with its way
/// from the top at 0 to the foot at 1.
fn steps(top: f32, seen: f32, every: f32) -> impl Iterator<Item = (f32, f32)> {
    // A scale that glides can miss its end by a hair.
    let first = (top / every + 0.001).floor() as i32;
    let last = ((top - seen) / every - 0.001).ceil() as i32;
    (last..=first).rev().map(move |n| {
        let db = n as f32 * every;
        (db, down(db - top, seen))
    })
}

/// The levels at the left of a picture that shows `seen` dB from its top on.
fn level_words(
    (x, y, _, h): Frame,
    (top, seen): (f32, f32),
    every: f32,
) -> impl Iterator<Item = Div> {
    steps(top, seen, every).map(move |(db, way)| {
        let at = (x - 47., y + way * h - 8., 40., 16.);
        placed(at).child(axis_word(level_word(db)).text_right())
    })
}

/// Only 0 has its unit.
fn level_word(db: f32) -> String {
    match db.round() {
        0. => t!("{db} dB", db = 0),
        db if db > 0. => format!("+{db}"),
        db => format!("−{}", -db),
    }
}

fn upright(b: Rect, x: Pixels, width: f32, color: impl Into<Hsla>) -> Option<Shape> {
    let ends = [point(x, b.top()), point(x, b.bottom())];
    straight(&ends, width, color.into())
}

fn level(b: Rect, y: Pixels, width: f32, color: impl Into<Hsla>) -> Option<Shape> {
    let ends = [point(b.left(), y), point(b.right(), y)];
    straight(&ends, width, color.into())
}

/// The usual lines of a picture, for [`grid`].
fn grid_lines(top: f32, seen: f32, every: f32) -> Vec<(f32, u32)> {
    let ways = steps(top, seen, every).map(|(_, way)| (way, LINE));
    ways.collect()
}

/// The lines behind a picture: levels from 0 at the top to 1 at the ground, each with its color,
/// and upright ones from 0 to 1 of the width, the bright ones with `true`.
fn grid(at: Frame, uprights: Vec<(f32, bool)>, levels: Vec<(f32, u32)>) -> Picture {
    let numbers = uprights
        .iter()
        .flat_map(|&(x, is_bright)| [f64::from(x), f64::from(u8::from(is_bright))]);
    let heights = (levels.iter()).flat_map(|&(way, color)| [f64::from(way), f64::from(color)]);
    Picture {
        at,
        of: numbers.chain(heights).collect(),
        draw: Box::new(move |b| {
            let levels = (levels.iter()).filter_map(|&(way, color)| {
                level(b, b.top() + b.size.height * way, 1., rgba(color))
            });
            let uprights = uprights.iter().filter_map(|&(x, is_bright)| {
                let color = if is_bright { 0xffffff3b } else { LINE };
                upright(b, b.left() + b.size.width * x, 1., rgba(color))
            });
            levels.chain(uprights).collect()
        }),
    }
}

/// The lines of a stretch of sound, from the left to the right.
struct Signals<'a> {
    input: &'a [Pos],
    output: &'a [Pos],
    reduction: &'a [Pos],
    key: Option<&'a [Pos]>,
}

impl Signals<'_> {
    /// `is_now` is false for what was heard in the pass before, and at rest.
    fn shapes(&self, b: Rect, on: bool, is_now: bool) -> Vec<Shape> {
        let strength = if is_now { 1. } else { PAST_STRENGTH };
        let tint = |color, alpha: f32| look::signal(on, color).opacity(alpha * strength);
        let ground = [tint(GROUND[0], 0.5), tint(GROUND[1], 0.04)];
        let mut shapes: Vec<_> = straight(self.input, 1.45, tint(COMING, 0.85))
            .into_iter()
            .chain(shaded_below(self.output, b, ground))
            .chain(straight(self.output, 1.95, tint(look::GREEN, 1.)))
            .collect();
        shapes.extend(parts::reduction::strip(self.reduction, b.top(), on, is_now));
        let key = (self.key).and_then(|key| straight(key, 1., tint(look::INK, 1.)));
        shapes.extend(key);
        shapes
    }
}

/// From 0 at the top to 1 at the ground of a picture that shows so many dB.
fn down(db: f32, seen: f32) -> f32 {
    (-db / seen).clamp(0., 1.)
}

/// One beat of the history.
fn trace(piece: &Piece<4>, b: Rect, seen: f32, on: bool, has_key: bool) -> Vec<Shape> {
    let shapes = piece.runs().into_iter().flat_map(|run| {
        let line = |channel| run.line(channel, b, |db| down(db, seen));
        let key = has_key.then(|| line(KEY));
        let signals = Signals {
            input: &line(INPUT),
            output: &line(OUTPUT),
            reduction: &run.line(REDUCTION, b, |db| down(-db, seen)),
            key: key.as_deref(),
        };
        signals.shapes(b, on, run.is_now && !piece.resting)
    });
    shapes.collect()
}

/// How far the top of the legend is above the foot of the history.
const LEGEND: f32 = 22.;

/// Whose lines these are, at the foot of the history: Input, Output and the side chain.
fn legend(plot: Frame, shown: &Shown) -> (Frame, Div) {
    let (x, y, _, h) = plot;
    let color = |color| look::signal(shown.is_on, color);
    let key = shown.data.side_chain.clone();
    let word = |says: String, ink| tag(says, color(ink)).px(px(8.));
    let row = div()
        .flex()
        .gap(px(6.))
        .child(word(t!("Input").into(), 0xd8dede).flex_none())
        .child(word(t!("Output").into(), look::HELD_TEXT).flex_none())
        .children(key.map(|key| word(key, look::INK).min_w_0().truncate()));
    ((x + 6., y + h - LEGEND, 230., 16.), row)
}

/// Marks a place in a picture that moves with the sound: a cross through all of it and a dot.
fn working_point(b: Rect, at: Pos, on: bool) -> Vec<Shape> {
    let faint = rgba(0xffffff52);
    let dot = |radius, color: Hsla| drawing::spot(at, radius, color);
    let shapes = [
        upright(b, at.x, 1., faint),
        level(b, at.y, 1., faint),
        dot(6., rgb(0x101213).into()),
        dot(4.5, look::signal(on, look::HELD_TEXT)),
    ];
    shapes.into_iter().flatten().collect()
}

/// The ground and the line of a small picture, `b` high to 3 points above its foot.
fn small_line(line: &[Pos], b: Rect, on: bool) -> Vec<Shape> {
    let green = look::signal(on, look::GREEN);
    let inside = Rect::new(b.origin, size(b.size.width, b.size.height - px(3.)));
    let ground = [green.opacity(0.34), green.opacity(0.016)];
    shaded_below(line, inside, ground)
        .into_iter()
        .chain(straight(line, 1.5, green))
        .collect()
}

/// What the detector hears of each frequency, from 20 to 20000 Hz.
fn detector(at: Frame, shown: &Shown) -> Picture {
    let on = shown.is_on;
    let values = [LOW_CUT, FILTER, FREQUENCY].map(|id| (id, shown.heard[&id]));
    let rate = if shown.song.rate > 0. {
        shown.song.rate
    } else {
        48_000.
    };
    Picture {
        at,
        of: values
            .iter()
            .map(|(_, value)| *value)
            .chain([rate])
            .collect(),
        draw: Box::new(move |b| {
            let value = |id| (values.iter().find(|(known, _)| *known == id)).map_or(0., |it| it.1);
            let mut shapes = Vec::from_iter(look::ground(b));
            shapes.extend([100_f32, 1000., 10_000.].iter().filter_map(|hertz| {
                let x = b.left() + b.size.width * ((hertz / 20.).ln() / 1000_f32.ln());
                let ends = [b.top() + px(2.), b.bottom() - px(2.)];
                straight(&ends.map(|y| point(x, y)), 1., rgba(0xffffff13))
            }));
            let line: Vec<_> = (0..75)
                .map(|n| {
                    let way = n as f32 / 74.;
                    let hertz = 20. * 1000_f64.powf(f64::from(way));
                    let db = moss_effects::side_filter_response(&value, rate, hertz) as f32;
                    let up = (0.93 + db / 36.).clamp(0., 1.);
                    let y = b.bottom() - px(3.) - (b.size.height - px(6.)) * up;
                    point(b.left() + b.size.width * way, y)
                })
                .collect();
            shapes.extend(small_line(&line, b, on));
            shapes
        }),
    }
}

/// Right in the row of the preset: Reduction with its number, a line and Max with its own.
fn max_frame(layout: Layout) -> Frame {
    let (x, y, w, _) = layout.stage_end();
    (x + w - 97., y + 3., 101., 24.)
}

fn reduction_frame(layout: Layout) -> Frame {
    let (x, y, w, h) = layout.stage_end();
    (x + w - 226., y, 116., h)
}

/// The words of the preset row, whose numbers are [`Pass::status_words`]. `clear` begins Max anew.
/// While one hears something else than the sound, the notice of that has the place of a name, and
/// so has a device that listens to the song. Why that has failed goes first and can be long: draw
/// this as the last in the stage.
fn status(
    panel: &Panel,
    layout: Layout,
    clear: impl Fn(&mut Panel, &mut Context<Panel>) + 'static,
    cx: &Context<Panel>,
) -> Div {
    let (start, y, _, h) = layout.stage_end();
    let (number, ..) = reduction_frame(layout);
    let row = placed((start, y, number - 8. - start, h));
    let row = row.flex().items_center().justify_end();
    let row = match (&panel.listening, notice(panel, cx)) {
        (Some(why @ Listening::Failed(_)), _) => {
            let below = row.items_start().pt(px(3.));
            below.child(look::message(panel, why, cx))
        }
        (_, Some(notice)) => row.child(notice),
        (Some(listening), None) => row.child(look::message(panel, listening, cx)),
        (None, None) => row
            .text_color(theme::text_dim())
            .child(div().whitespace_nowrap().child(t!("Reduction"))),
    };
    let max = max_frame(layout);
    let name = t!("Max");
    let button = div()
        .size_full()
        .flex()
        .items_center()
        .px(px(4.))
        .rounded(px(5.))
        .cursor_pointer()
        .text_color(theme::text_dim())
        .hover(|s| s.bg(rgba(0xffffff0c)))
        .child(name);
    let button = instrument::named(button, "max".into(), name)
        .tooltip(widgets::tip(t!("Click to measure from now on")));
    let button = panel.pressed(button, "max", cx, move |panel, _, _, cx| clear(panel, cx));
    div()
        .child(row)
        .child(placed((max.0 - 5., y + 7., 1., 16.)).bg(rgba(0xffffff12)))
        .child(placed(max).child(button))
}

/// Says that everybody hears something else than the sound, and ends that. A device that is off
/// leaves the sound alone.
fn notice(panel: &Panel, cx: &Context<Panel>) -> Option<Stateful<Div>> {
    let (_, live) = panel.family.as_ref().filter(|_| !panel.data.bypassed)?;
    let heard = |id| live.read(cx).shown().heard.get(&id).copied();
    let has = |id| heard(id).is_some_and(|value| value != 0.);
    // With both on one hears the detector alone.
    let says = match (has(LISTEN), has(DELTA)) {
        (true, _) => t!("Everyone hears the detector"),
        (_, true) => t!("Everyone hears Delta"),
        _ => return None,
    };
    let end = |panel: &mut Panel, cx: &mut Context<Panel>| {
        panel.parameters.update(cx, |params, cx| {
            let known = [LISTEN, DELTA].into_iter();
            let known = known.filter(|id| params.values().contains_key(id));
            params.set(known.map(|id| (id, 0.)).collect(), cx);
        });
    };
    Some(look::notice(panel, "monitor-notice", says.into(), end, cx))
}

#[cfg(test)]
mod tests {
    use super::bench::{Bench, bars_of};
    use super::test_parts::{silence, tone};
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// Levels with their places in quarters.
    type Columns = Vec<(f32, [f32; 4])>;

    /// Each run in the history from the left, and whether it is of this pass.
    fn runs(pass: &Pass) -> Vec<(bool, Columns)> {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let read = seen.clone();
        let draw = move |piece: &Piece<4>, _| {
            let runs = piece.runs().into_iter().map(|run| {
                let own = run.columns.iter().filter(|(x, _)| *x >= 0.);
                let own = own.map(|&(x, levels)| (piece.number as f32 + x, levels));
                (run.is_now, own.collect())
            });
            read.borrow_mut().extend(runs);
            Vec::new()
        };
        let pieces = pass.history.pieces((0., 0., 800., 1.), &[], draw);
        for piece in &pieces {
            (piece.draw)(Rect::default());
        }
        drop(pieces);
        seen.take()
    }

    fn hear(pass: &mut Pass, bench: &Bench) -> bool {
        let dot = |now: Now| [now.level, now.reduction];
        bench.tell(|news| pass.hear(news, dot, |reading| reading.output))
    }

    fn compressor(values: &[(u16, f64)]) -> Bench {
        Bench::new(Effect::Compressor, &values.iter().copied().collect())
    }

    #[test]
    fn the_output_stands_below_the_input_that_it_comes_from() {
        let mut bench = compressor(&[(0, 0.), (1, 1.), (26, 5.)]);
        assert_eq!(bench.controls.latency(), 240);
        // In the middle of a slice, so that it comes out in the middle of the next one.
        let click = |frame: i64| [if frame == 64 * 256 + 128 { 0.5 } else { 0. }; 2];
        let mut pass = Pass::default();
        bench.play(48_000, &click, None);
        assert!(hear(&mut pass, &bench));
        let heard = runs(&pass);
        let loud = |channel: usize| -> Vec<f32> {
            let all = heard.iter().flat_map(|(_, columns)| columns);
            let loud = all.filter(|(_, levels)| (levels[channel] + 6.).abs() < 0.1);
            loud.map(|(x, _)| *x).collect()
        };
        assert_eq!(loud(INPUT).len(), 1);
        assert_eq!(loud(INPUT), loud(OUTPUT));
        assert!(!hear(&mut pass, &bench), "nothing is new");
    }

    #[test]
    fn a_loop_and_a_stop_start_no_false_line() {
        let mut bench = compressor(&[]);
        let mut pass = Pass::default();
        let (loud, quiet) = (tone(-6.), tone(-40.));
        // The song loops a quarter of a beat back, much nearer than the history itself notices.
        bench.play(24_000, &loud, None);
        hear(&mut pass, &bench);
        bench.at -= 6_000;
        bench.play(3_000, &quiet, None);
        hear(&mut pass, &bench);
        let heard = runs(&pass);
        let inputs = |now: bool| -> Vec<f32> {
            let of = heard.iter().filter(|(is_now, _)| *is_now == now);
            of.flat_map(|(_, columns)| columns.iter().map(|(_, levels)| levels[INPUT]))
                .collect()
        };
        assert!(inputs(false).iter().all(|db| (db + 6.).abs() < 0.5));
        let now = inputs(true);
        // The slice in which the song jumps has both.
        assert!(now.len() > 8 && now[1..].iter().all(|db| (db + 40.).abs() < 0.5));
        // It stands, and goes on a little later.
        bench.stand(4_800, &loud);
        assert!(hear(&mut pass, &bench), "the lines are quiet now");
        bench.stand(9_600, &silence);
        hear(&mut pass, &bench);
        bench.at += 6_000;
        bench.play(3_000, &loud, None);
        hear(&mut pass, &bench);
        let between = runs(&pass);
        let between = between.iter().filter(|(is_now, _)| *is_now);
        let mut levels = between.flat_map(|(_, columns)| columns.iter().skip(1));
        assert!(levels.all(|(_, levels)| (levels[INPUT] + 6.).abs() < 0.5));
    }

    #[test]
    fn bars_of_three_four_and_seven_eight_have_their_words() {
        let words = |beats_in_bar, unit, from| -> Vec<(f32, bool, i64, i64)> {
            let beats = beats(&bars_of(beats_in_bar, unit), from).into_iter();
            let word = |beat: Beat| {
                let (bar, number) = beat.word?;
                Some((beat.at * 8., beat.opens_bar, bar, number))
            };
            beats.filter_map(word).collect()
        };
        let three = [
            (0., true, 1, 1),
            (1., false, 1, 2),
            (2., false, 1, 3),
            (3., true, 2, 1),
            (4., false, 2, 2),
            (5., false, 2, 3),
            (6., true, 3, 1),
            (7., false, 3, 2),
        ];
        assert_eq!(words(3, 4, 0), three);
        let seven = [
            (0., true, 1, 1),
            (1., false, 1, 3),
            (2., false, 1, 5),
            (3.5, true, 2, 1),
            (5., false, 2, 4),
            (6., false, 2, 6),
            (7., true, 3, 1),
        ];
        assert_eq!(words(7, 8, 0), seven);
        // The second eight quarters begin in the third bar.
        assert_eq!(words(3, 4, 8)[0], (0., false, 3, 3));
        // Where a beat is a half note, not every line is one.
        let halves = [(0., true, 1, 1), (2., false, 1, 2), (4., false, 1, 3)];
        assert_eq!(words(3, 2, 0)[..3], halves);
        // Before the song begins there is no bar to name.
        assert!(words(4, 4, -8).is_empty());
        // Two bars of five quarters can count in.
        assert!(words(5, 4, -16).is_empty());
    }

    #[test]
    fn max_keeps_the_greatest_until_a_click() {
        let mut bench = compressor(&[(0, -30.), (1, 30.), (3, 0.1), (4, 5.)]);
        let mut pass = Pass::default();
        let (loud, quiet) = (tone(-6.), tone(-50.));
        bench.play(24_000, &loud, None);
        hear(&mut pass, &bench);
        assert!(pass.now.unwrap().most > 15.);
        assert_eq!(pass.max, None, "that was before the window was open");
        bench.play(4_800, &loud, None);
        hear(&mut pass, &bench);
        let most = pass.max.unwrap();
        assert!((most - pass.now.unwrap().most).abs() < 0.5 && most > 15.);
        for _ in 0..4 {
            bench.play(24_000, &quiet, None);
            hear(&mut pass, &bench);
        }
        assert!(pass.now.unwrap().most < 0.1);
        assert!(pass.max.unwrap() >= most);
        pass.clear_max();
        assert_eq!(pass.max, None);
        bench.play(4_800, &quiet, None);
        hear(&mut pass, &bench);
        assert!(pass.max.unwrap() < 0.1);
    }

    #[test]
    fn a_live_tone_changes_now_and_leaves_the_song_readings_alone() {
        let mut bench = compressor(&[(0, -30.), (1, 30.), (3, 0.1), (4, 5.)]);
        let mut pass = Pass::default();
        hear(&mut pass, &bench);
        bench.play(24_000, &tone(-12.), None);
        assert!(hear(&mut pass, &bench));
        bench.stand(4_800, &silence);
        hear(&mut pass, &bench);
        assert!(pass.now.is_some());
        bench.stand(9_600, &silence);
        assert!(hear(&mut pass, &bench));
        assert!(pass.now.is_none());
        let song = (runs(&pass), pass.max, pass.highest_level());
        assert!(!song.0.is_empty() && song.1.is_some() && song.2.is_some());

        bench.stand(9_600, &tone(-3.));
        assert!(hear(&mut pass, &bench));
        let now = pass.now.unwrap();
        assert!((now.level + 3.).abs() < 0.1 && now.reduction > 20.);
        assert_eq!(pass.level(), Some(now.level));
        assert!(now.most > song.1.unwrap());
        assert_eq!((runs(&pass), pass.max, pass.highest_level()), song);

        bench.stand(9_600, &silence);
        assert!(hear(&mut pass, &bench));
        assert!(pass.now.is_none());
        assert!(!hear(&mut pass, &bench));
    }

    #[test]
    fn a_detector_that_still_falls_after_a_live_sound_is_no_sound() {
        // A VCA with a release of a second.
        let mut bench = compressor(&[(4, 1_000.), (20, 2.)]);
        let mut pass = Pass::default();
        hear(&mut pass, &bench);
        bench.stand(48_000, &tone(-6.));
        hear(&mut pass, &bench);
        assert!(pass.now.is_some());
        bench.stand(9_600, &silence);
        let level = bench.controls.meters().level;
        assert!(level > SILENT, "the detector is already at rest");
        hear(&mut pass, &bench);
        assert_eq!(pass.now, None);
    }

    #[test]
    fn a_count_in_shows_what_one_plays_and_then_nothing() {
        let mut bench = compressor(&[(0, -30.), (1, 30.), (3, 0.1), (4, 5.)]);
        let mut pass = Pass::default();
        hear(&mut pass, &bench);
        // Somebody plays until the count-in begins, and louder in it.
        bench.stand(4_800, &tone(-24.));
        hear(&mut pass, &bench);
        bench.count_in(4_800, &tone(-6.));
        assert!(hear(&mut pass, &bench));
        let now = pass.now.unwrap();
        assert!((now.level + 6.).abs() < 0.1 && now.reduction > 15.);
        bench.count_in(9_600, &silence);
        assert!(hear(&mut pass, &bench));
        assert_eq!(pass.now, None);
        assert!(runs(&pass).is_empty());
        assert_eq!((pass.max, pass.highest_level()), (None, None));
        bench.count_in(4_800, &tone(-6.));
        bench.play(4_800, &silence, None);
        hear(&mut pass, &bench);
        assert!(pass.now.expect("the song plays").level < -100.);
        let heard = runs(&pass);
        assert!(!heard.is_empty());
        let mut levels = heard.iter().flat_map(|(_, columns)| columns);
        assert!(levels.all(|(_, levels)| levels[INPUT] < -100.));
    }

    #[test]
    fn what_one_played_before_the_song_is_not_in_its_first_number() {
        let mut bench = compressor(&[]);
        let mut pass = Pass::default();
        hear(&mut pass, &bench);
        bench.stand(9_600, &tone(0.));
        bench.stand(96_000, &silence);
        bench.play(4_800, &silence, None);
        hear(&mut pass, &bench);
        let most = pass.now.expect("the song plays").most;
        assert!(most < 0.1, "{most} dB");
    }

    #[test]
    fn the_first_reading_shows_live_sound_only_while_it_is_recent() {
        for is_recent in [false, true] {
            let mut bench = compressor(&[]);
            bench.stand(9_600, &tone(-6.));
            if !is_recent {
                bench.stand(9_600, &silence);
            }
            let mut pass = Pass::default();
            hear(&mut pass, &bench);
            assert_eq!(pass.now.is_some(), is_recent);
        }
    }

    #[test]
    fn before_the_first_sound_the_bars_are_those_where_the_song_will_begin() {
        let mut bench = compressor(&[]);
        let mut pass = Pass::default();
        bench.at = 20 * 24_000;
        hear(&mut pass, &bench);
        assert_eq!(pass.beats[0].word, Some((5, 1)));
    }
}
