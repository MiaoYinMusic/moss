//! The Gate's example, transfer, and the strip that says when it lets sound through.

use super::*;
use moss_effects::{Slice, answer};

const BEGIN: f32 = 373.;
pub(super) const END: f32 = 451.;
/// How much one sees before the hit, in seconds.
pub(super) const PRE: f64 = 0.006;
const FAST: f64 = 48_000.;
const FRAMES: f64 = 36_500.;

/// A grip stands where its time has gone by so often, which is nearly all of the way.
pub(super) const NEARLY_ALL: f64 = 3.;

const TRANSFER: [u16; 4] = [THRESHOLD, HYSTERESIS, RANGE, MODE];
const EXAMPLE_KNOBS: [u16; 8] = [
    THRESHOLD, HYSTERESIS, RANGE, MODE, ATTACK, HOLD, RELEASE, LOOKAHEAD,
];

#[derive(Clone, Copy)]
pub(super) struct TimeMap {
    from: f32,
    to: f32,
    low: f64,
    high: f64,
}

impl TimeMap {
    pub(super) fn place(self, value: f64) -> f32 {
        self.from + (self.to - self.from) * ((value / self.low).ln() / self.span()) as f32
    }

    pub(super) fn turn(self, value: f64, travel: Pixels) -> f64 {
        value * (self.span() * f64::from(travel / px(self.to - self.from))).exp()
    }

    fn span(self) -> f64 {
        (self.high / self.low).ln()
    }
}

/// Where the three times have their grips, and what the picture shows at a place.
pub(super) struct Times {
    pub attack: TimeMap,
    pub hold: TimeMap,
    pub release: TimeMap,
    pub grips: [f32; 3],
    /// Where the hit ends, in seconds.
    fall: f64,
    /// A place and its time, for each end of a part.
    ends: [(f32, f64); 5],
}

impl Times {
    pub(super) fn of(values: &Values) -> Self {
        let map = |from, to, low, high| TimeMap {
            from,
            to,
            low,
            high,
        };
        let attack = map(386., 434., 0.1, 200.);
        let hold = map(463., 532., 10., 2010.);
        let held = hold.place(values[&HOLD] + 10.);
        let release = map(held + 25., 608., 1., 3000.);
        let opened = attack.place(values[&ATTACK]);
        let closed = release.place(values[&RELEASE]);
        let seconds = |id, times| times * values[&id] / 1000.;
        // The hit lasts as long as the slope of the attack needs to get there.
        let way = f64::from((END - BEGIN) / (opened - BEGIN));
        let fall = PRE + way * seconds(ATTACK, NEARLY_ALL);
        let quiet = fall + seconds(HOLD, 1.);
        Self {
            attack,
            hold,
            release,
            grips: [opened, held, closed],
            fall,
            ends: [
                (FROM, 0.),
                (BEGIN, PRE),
                (END, fall),
                (held, quiet),
                (closed, quiet + seconds(RELEASE, NEARLY_ALL)),
            ],
        }
    }

    /// Each part has a scale of its own, and the last one goes on behind the grip of Release.
    pub(super) fn at(&self, x: f32) -> f64 {
        let part = self.ends[1..4].iter().filter(|(end, _)| x > *end).count();
        let [(from, start), (to, end)] = [self.ends[part], self.ends[part + 1]];
        start + (end - start) * f64::from((x - from) / (to - from))
    }
}

#[derive(Clone, Copy)]
pub(super) struct Pulse {
    levels: Levels,
    key: bool,
    fall: f64,
}

impl Pulse {
    pub(super) fn new(values: &Values, key: bool) -> Self {
        Self {
            levels: Levels::of(values),
            key,
            fall: Times::of(values).fall,
        }
    }

    pub(super) fn detector(self, time: f64) -> f64 {
        if (PRE..self.fall).contains(&time) {
            self.levels.high()
        } else {
            self.levels.low()
        }
    }

    pub(super) fn input(self, time: f64) -> f64 {
        if self.key && self.levels.duck {
            self.levels.steady()
        } else {
            self.detector(time)
        }
    }

    /// Both sides of the drop need their own sample even at the same place in the picture.
    pub(super) fn sample_time(self, time: f64, before: bool, rate: f64) -> f64 {
        let frame = (self.fall * rate).round();
        let first = if frame / rate < self.fall {
            frame + 1.
        } else {
            frame
        };
        if before {
            time.min((first - 1.) / rate)
        } else {
            time.max(first / rate)
        }
    }

    fn answer(self, values: &Values, rate: f64, times: &[f64]) -> Vec<Slice> {
        let input = |time| self.input(time);
        let key = |time| self.detector(time);
        answer(
            Effect::Gate,
            &|id| values[&id],
            rate,
            times,
            &input,
            self.key.then_some(&key as &dyn Fn(f64) -> f64),
        )
    }
}

/// The shortest Attack needs the full rate. The tail can take several seconds.
pub(super) fn example(values: &Values, key: bool) -> Vec<(f32, Slice)> {
    let times = Times::of(values);
    let pulse = Pulse::new(values, key);
    let mut places: Vec<_> = (0..=EXAMPLE as u32).map(|n| FROM + n as f32).collect();
    places.extend(times.grips);
    places.sort_by(f32::total_cmp);
    places.dedup();
    let edge = places.partition_point(|&x| x <= END);
    places.insert(edge, END);
    let last = times.at(FROM + EXAMPLE);
    let hear = |rate: f64, part: std::ops::Range<usize>| {
        let heard_at: Vec<_> = part
            .map(|i| pulse.sample_time(times.at(places[i]), i < edge, rate))
            .collect();
        pulse.answer(values, rate, &heard_at)
    };
    let slices = if last * FAST <= FRAMES {
        hear(FAST, 0..places.len())
    } else {
        let split = places.partition_point(|&x| times.at(x) < PRE + 0.014);
        let spent = times.at(places[split - 1]) * FAST;
        let rate = [24_000., 12_000., 6_000.]
            .into_iter()
            .find(|rate| spent + last * rate <= FRAMES)
            .unwrap_or(3_000.);
        let mut slices = hear(FAST, 0..split);
        slices.extend(hear(rate, split..places.len()));
        slices
    };
    places.into_iter().zip(slices).collect()
}

pub(super) fn example_picture(at: Frame, shown: &Shown) -> Picture {
    let heard = shown.heard.clone();
    let seen = shown.scale(SEEN);
    let on = shown.is_on;
    let key = shown.data.side_chain.is_some();
    let guides = grip_places(shown.values, seen, key);
    let mut of = numbers(&heard, &EXAMPLE_KNOBS);
    of.extend([f64::from(seen), f64::from(u8::from(key))]);
    of.extend(
        guides[3..]
            .iter()
            .flat_map(|p| [f64::from(p.x / px(1.)), f64::from(p.y / px(1.))]),
    );
    Picture {
        at,
        of,
        draw: Box::new(move |b| {
            let samples = example(&heard, key);
            let line = |db: fn(&Slice) -> f32| -> Vec<Pos> {
                samples
                    .iter()
                    .map(|(x, slice)| {
                        b.origin + point(px(*x - FROM), b.size.height * down(db(slice), seen))
                    })
                    .collect()
            };
            let pulse = Pulse::new(&heard, key);
            let source = |db: &dyn Fn(f64) -> f64| {
                let points = [
                    (FROM, 0.),
                    (BEGIN, 0.),
                    (BEGIN, PRE),
                    (END, PRE),
                    (END, pulse.fall),
                    (FROM + EXAMPLE, pulse.fall),
                ];
                points.map(|(x, time)| {
                    b.origin + point(px(x - FROM), b.size.height * down(db(time) as f32, seen))
                })
            };
            let input = source(&|time| pulse.input(time));
            let key = key.then(|| source(&|time| pulse.detector(time)));
            let taken = line(|slice| -slice.reduction);
            let output = line(|slice| decibels(slice.output));
            let gold = look::signal(on, look::GOLD);
            let mut shapes: Vec<_> = drawing::below(&taken, b.top(), gold.opacity(0.18))
                .into_iter()
                .chain(straight(&taken, 1.55, gold))
                .collect();
            let pulse_line = |places: &[Pos], width, color| {
                places
                    .windows(2)
                    .filter_map(|ends| straight(ends, width, color))
                    .collect::<Vec<_>>()
            };
            shapes.extend(pulse_line(
                &input,
                1.45,
                look::signal(on, COMING).opacity(0.85),
            ));
            let signals = Signals {
                input: &[],
                output: &output,
                reduction: &[],
                key: None,
            };
            shapes.extend(signals.shapes(b, on, true));
            if let Some(key) = key {
                shapes.extend(pulse_line(&key, 1., look::signal(on, look::INK)));
            }
            for grip in &guides[3..] {
                let x = b.left() + grip.x - px(FROM);
                let ends = [grip.y, px(166.)].map(|y| point(x, b.top() + y - px(TOP)));
                shapes.extend(straight(&ends, 1., rgba(0xd9dfdc70)));
            }
            shapes
        }),
    }
}

/// The part of a transfer that fits in the plot, from below the threshold, up the step, and above
/// it. With Duck on, the step goes down.
pub(super) fn segments(
    levels: Levels,
    threshold: f64,
    seen: f32,
) -> impl Iterator<Item = [(f64, f64); 2]> {
    let low = -f64::from(seen);
    let split = threshold.clamp(low, 0.);
    let [before, after] = if levels.duck {
        [0., levels.range]
    } else {
        [levels.range, 0.]
    };
    let halves = [(low, split, before), (split, 0., after)];
    let sloped = halves.map(|(from, to, taken)| {
        let from = from.max(low + taken);
        (from < to).then_some([(from, from - taken), (to, to - taken)])
    });
    let step =
        (threshold >= low && before != after && split - before.min(after) > low).then(|| {
            [
                (split, (split - before).max(low)),
                (split, (split - after).max(low)),
            ]
        });
    [sloped[0], step, sloped[1]].into_iter().flatten()
}

fn transfer_place(b: Rect, seen: f32, (input, output): (f64, f64)) -> Pos {
    b.origin
        + point(
            b.size.width * (1. - down(input as f32, seen)),
            b.size.height * down(output as f32, seen),
        )
}

fn inset(b: Rect, amount: Pixels) -> Rect {
    Rect::new(
        b.origin + point(amount, amount),
        size(b.size.width - 2. * amount, b.size.height - 2. * amount),
    )
}

pub(super) fn transfer(at: Frame, shown: &Shown, small: bool) -> Picture {
    let set = Levels::of(shown.values);
    let heard = Levels::of(shown.heard);
    let seen = shown.scale(SEEN);
    let on = shown.is_on;
    let mut of = numbers(shown.heard, &TRANSFER);
    if !small {
        of.extend(numbers(shown.values, &TRANSFER));
    }
    of.push(f64::from(seen));
    Picture {
        at,
        of,
        draw: Box::new(move |b| {
            let mut shapes: Vec<_> = small
                .then(|| look::ground(b))
                .flatten()
                .into_iter()
                .collect();
            let ink = look::signal(on, look::GREEN);
            let gold = look::signal(on, look::GOLD);
            let inside = if small { inset(b, px(3.)) } else { b };
            let at = |xy| transfer_place(inside, seen, xy);
            let low = -f64::from(seen);
            let split = heard.threshold.clamp(low, 0.);
            let [from, to] = if heard.duck {
                [split, 0.]
            } else {
                [low, split]
            };
            let far = (low + heard.range).clamp(from, to);
            let shade = [
                (from, from),
                (from, from - heard.range),
                (far, far - heard.range),
                (to, to - heard.range),
                (to, to),
            ]
            .map(at);
            let [near, deep] = [gold.opacity(0.016), gold.opacity(0.41)];
            let stops = if heard.duck {
                [near, deep]
            } else {
                [deep, near]
            };
            let gold = gpui::linear_gradient(
                90.,
                gpui::linear_color_stop(stops[0], 0.),
                gpui::linear_color_stop(stops[1], 1.),
            );
            if from < to && heard.range > 0. {
                shapes.extend(drawing::filled(&shade, gold));
            }
            let unity = [inside.bottom_left(), inside.top_right()];
            shapes.extend(straight(&unity, 1., rgba(0xffffff46)));
            let line = |levels, threshold, width, color| {
                segments(levels, threshold, seen)
                    .filter_map(move |ends| straight(&ends.map(at), width, color))
            };
            if !small {
                for db in std::iter::once(heard.threshold)
                    .chain((heard.close != heard.threshold).then_some(heard.close))
                {
                    if db >= low {
                        shapes.extend(upright(inside, at((db, 0.)).x, 1., rgba(0xffffff60)));
                    }
                }
                for (set, heard) in [(set.threshold, heard.threshold), (set.close, heard.close)] {
                    if set != heard {
                        shapes.extend(upright(inside, at((set, 0.)).x, 1., rgba(0xffffff38)));
                    }
                }
            }
            if heard.close != heard.threshold {
                shapes.extend(line(heard, heard.close, 1., ink.opacity(0.55)));
            }
            shapes.extend(line(
                heard,
                heard.threshold,
                if small { 1.65 } else { 2.15 },
                ink,
            ));
            shapes
        }),
    }
}

/// The detector and the gain that go with it. Both disappear when the song stands.
pub(super) fn point_at(at: Frame, shown: &Shown, pass: &Pass) -> Picture {
    let seen = shown.scale(SEEN);
    let reading = pass
        .level()
        .zip(pass.now)
        .filter(|_| shown.is_on && shown.song.is_playing);
    let mut of = Vec::new();
    if let Some((key, reduction)) = reading {
        of.extend([f64::from(key), f64::from(reduction), f64::from(seen)]);
    }
    Picture {
        at,
        of,
        draw: Box::new(move |b| {
            let Some((key, reduction)) = reading else {
                return Vec::new();
            };
            let (key, out) = (f64::from(key), f64::from(key - reduction));
            let at = transfer_place(b, seen, (key, out));
            let inner = inset(b, px(6.));
            let at = point(
                at.x.clamp(inner.left(), inner.right()),
                at.y.clamp(inner.top(), inner.bottom()),
            );
            let leader = Rect::new(b.origin, size(at.x - b.left(), b.size.height));
            level(leader, at.y, 1., rgba(0xffffff55))
                .into_iter()
                .chain(drawing::spot(at, 6., rgb(0x101213)))
                .chain(drawing::spot(at, 4.5, rgb(look::HELD_TEXT)))
                .collect()
        }),
    }
}

pub(super) fn rails(layout: Layout, shown: &Shown) -> Picture {
    let (x, y, ..) = layout.stage();
    let seen = shown.scale(SEEN);
    let key = shown.data.side_chain.is_some();
    let set = Levels::of(shown.values);
    let heard = Levels::of(shown.heard);
    let floor = set.floor(key);
    let lead = if set.duck {
        Times::of(shown.values).grips[1]
    } else {
        FROM + EXAMPLE
    };
    let on = shown.is_on;
    Picture {
        at: (x + LEFT, y + TOP, RIGHT - LEFT, HIGH),
        of: vec![
            set.threshold,
            set.close,
            heard.threshold,
            heard.close,
            floor,
            f64::from(seen),
            f64::from(lead),
        ],
        draw: Box::new(move |b| {
            let line = |db: f64, width, ink: Hsla| {
                let y = b.top() + b.size.height * down(db as f32, seen);
                level(b, y, width, ink)
            };
            let mut shapes = Vec::new();
            let quiet = look::signal(on, 0xeef2f1).opacity(0.34);
            for (set, heard) in [(set.close, heard.close), (set.threshold, heard.threshold)] {
                if set != heard {
                    shapes.extend(line(set, 1., quiet));
                }
            }
            if heard.close != heard.threshold {
                shapes.extend(line(
                    heard.close,
                    0.9,
                    look::signal(on, 0xd7dedc).opacity(0.66),
                ));
            }
            shapes.extend(line(
                heard.threshold,
                1.4,
                look::signal(on, 0xeef2f1).opacity(0.87),
            ));
            if floor >= -f64::from(seen) {
                let x = b.left() + px(lead - LEFT);
                let y = b.top() + b.size.height * down(floor as f32, seen);
                let leader = Rect::new(point(x, b.top()), size(px(637. - lead), b.size.height));
                shapes.extend(level(leader, y, 1., rgba(0xc4dbca80)));
            }
            shapes
        }),
    }
}

pub(super) fn open_spans(run: &history::Run<4>) -> impl Iterator<Item = (f32, f32)> + '_ {
    let step = 1. / history::COLUMNS as f32;
    run.columns
        .chunk_by(|a, b| is_open(a.1[REDUCTION]) == is_open(b.1[REDUCTION]))
        .filter_map(move |columns| {
            let (from, reading) = columns[0];
            let to = (columns.last()?.0 + step).min(1.);
            (is_open(reading[REDUCTION]) && to > 0.).then_some((from.max(0.), to))
        })
}

pub(super) fn open_strip(piece: &Piece<4>, b: Rect, on: bool) -> Vec<Shape> {
    let y = b.center().y;
    let mut shapes: Vec<_> = level(b, y, OPEN_BAR, rgba(0xffffff1b))
        .into_iter()
        .collect();
    for run in piece.runs() {
        let pale = look::signal(on, look::HELD_TEXT);
        let ink = pale.opacity(if run.is_now && !piece.resting {
            1.
        } else {
            0.42
        });
        for (from, to) in open_spans(&run) {
            let origin = point(b.left() + b.size.width * from, b.top());
            let span = Rect::new(origin, size(b.size.width * (to - from), b.size.height));
            shapes.extend(level(span, y, OPEN_BAR, ink));
        }
    }
    shapes
}

pub(super) fn sketch(values: &Values, width: f32, height: f32) -> Sketch {
    let third = width / 3.;
    let levels = Levels::of(values);
    let seen = levels.span();
    let plot = rect(1., 2., third - 1., height - 4.);
    let mut sketch = Sketch::default().line(vec![(1., height - 2.), (third, 2.)], 1., Ink::Behind);
    for segment in segments(levels, levels.threshold, seen) {
        let places = segment.map(|end| {
            let at = transfer_place(plot, seen, end);
            (f32::from(at.x), f32::from(at.y))
        });
        sketch = sketch.line(places.to_vec(), 1.4, Ink::Front);
    }
    let pulse = Pulse {
        fall: 0.19,
        ..Pulse::new(values, false)
    };
    let times: Vec<_> = (0..=46).map(|n| 0.6 * f64::from(n) / 46.).collect();
    let slices = pulse.answer(values, 12_000., &times);
    let taken = times.into_iter().zip(slices).map(|(time, slice)| {
        let x = third + 5. + (width - third - 7.) * (time / 0.6) as f32;
        let y = 2. + (height - 4.) * (slice.reduction / 42.).clamp(0., 1.);
        (x, y)
    });
    sketch.line(taken.collect(), 1.4, Ink::Front)
}
