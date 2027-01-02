//! The Gate window: its history, the example of its times, and the two sides of its transfer.

use super::*;
use crate::widgets::icons::Icon;
use family::Open;
use family::live::Wants;
use parts::look::{Ring, Slot, Way};
use parts::says::{say_off, say_short};
use parts::tags::{Side, names};
use pictures::{NEARLY_ALL, PRE};
use pull::Pull;
use sketch::{Ink, Sketch};

mod pictures;

#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures;
#[cfg(test)]
mod tests;

const THRESHOLD: u16 = 0;
const HYSTERESIS: u16 = 1;
const ATTACK: u16 = 2;
const HOLD: u16 = 3;
const RELEASE: u16 = 4;
const RANGE: u16 = 5;
const MODE: u16 = 24;
const LOOKAHEAD: u16 = 26;

const LAYOUT: Layout = Layout::EFFECT.with_preset_width(302.);
const CARDS: [f32; 2] = [266., 522.];
const SEEN: &str = "seen";

pub(in crate::effect_panel) const GATE: Family = Family {
    sizes: |_| &[LAYOUT],
    title: |panel, layout, cx| vec![panel.title_side_chain(layout, cx)],
    aside: |_| None,
    stage,
    cards,
    notes,
    live: || Box::new(Gate::default()),
    sketch,
    own: None,
};

// Places from the left top corner of the stage.
const TOP: f32 = 48.;
const HIGH: f32 = 136.;
const LEFT: f32 = 45.;
const PAST: f32 = 288.;
const FROM: f32 = 355.;
const EXAMPLE: f32 = 270.;
const BEND: f32 = 647.;
const WIDE: f32 = 131.;
const RIGHT: f32 = BEND + WIDE;
const OPEN_BAR: f32 = 4.;

/// A shorter Hold would close between two crests of a low note, so the device holds so many
/// milliseconds.
const SHORTEST_HOLD: f64 = 25.;
/// How many milliseconds each choice of Lookahead has.
const AHEAD: [f64; 3] = [0., 1., 5.];

struct Plots {
    history: Frame,
    example: Frame,
    transfer: Frame,
}

impl Plots {
    fn of(layout: Layout) -> Self {
        let (x, y, ..) = layout.stage();
        let plot = |left, width| (x + left, y + TOP, width, HIGH);
        Self {
            history: plot(LEFT, PAST),
            example: plot(FROM, EXAMPLE),
            transfer: plot(BEND, WIDE),
        }
    }
}

/// The two levels of the detector and the amount taken off one side of them.
#[derive(Clone, Copy)]
struct Levels {
    threshold: f64,
    close: f64,
    range: f64,
    duck: bool,
}

impl Levels {
    fn of(values: &Values) -> Self {
        let threshold = values[&THRESHOLD];
        Self {
            threshold,
            close: threshold - values[&HYSTERESIS],
            range: values[&RANGE],
            duck: values[&MODE] == 1.,
        }
    }

    fn high(self) -> f64 {
        (self.threshold + 3.).max((-3_f64).min(self.threshold + 14.))
    }

    fn low(self) -> f64 {
        self.close - 6.
    }

    fn steady(self) -> f64 {
        (-3_f64).min(self.threshold + 3.)
    }

    /// What is heard during the hit and after it, before the gain of the Gate.
    fn input(self, key: bool) -> [f64; 2] {
        if self.duck && key {
            [self.steady(); 2]
        } else {
            [self.high(), self.low()]
        }
    }

    fn floor(self, key: bool) -> f64 {
        let [hit, after] = self.input(key);
        (if self.duck { hit } else { after }) - self.range
    }

    /// What is left of the sound in dB after a part of the way to the other side of the threshold.
    fn gain(self, way: f64) -> f64 {
        let floor = 10_f64.powf(-self.range / 20.);
        let opened = floor + (1. - floor) * way;
        let gain = if self.duck {
            1. + floor - opened
        } else {
            opened
        };
        20. * gain.log10()
    }

    fn span(self) -> f32 {
        if self.close < -60. { 108. } else { 72. }
    }
}

fn every(seen: f32) -> f32 {
    if seen > 90. { 18. } else { 12. }
}

fn height(db: f64, seen: f32) -> f32 {
    TOP + HIGH * down(db as f32, seen)
}

#[derive(Default)]
struct Gate {
    pass: Pass,
    listen: bool,
}

impl Alive for Gate {
    fn forget(&mut self) {
        self.pass = Pass::default();
    }

    fn hear(&mut self, news: &News, _: Open) -> Wants {
        let listen = news.heard.get(&LISTEN).is_some_and(|value| *value != 0.);
        let controls = std::mem::replace(&mut self.listen, listen) != listen;
        let output = |reading: &Reading| match listen {
            true => reading.input - reading.begins,
            false => reading.output,
        };
        let dot = |now: Now| [now.level, now.reduction];
        Wants {
            pictures: self.pass.hear(news, dot, output),
            controls,
        }
    }

    fn scales(&self, shown: &Shown) -> Vec<(&'static str, f32)> {
        let spans = [shown.values, shown.heard].map(|values| Levels::of(values).span());
        vec![(SEEN, spans[0].max(spans[1]))]
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let plots = Plots::of(layout);
        let seen = shown.scale(SEEN);
        let every = every(seen);
        let lines = || grid_lines(0., seen, every);
        let uprights = steps(0., seen, every).map(|(_, way)| (1. - way, false));
        let mut pictures = self.pass.pictures(plots.history, seen, every, shown);
        let (x, y, w, h) = plots.history;
        let strip = (x, y + h - 1., w, OPEN_BAR);
        pictures.extend(self.pass.history.pieces(strip, &[], {
            let on = shown.is_on;
            move |piece, b| pictures::open_strip(piece, b, on)
        }));
        pictures.push(grid(plots.example, Vec::new(), lines()));
        pictures.push(grid(plots.transfer, uprights.collect(), lines()));
        pictures.push(pictures::example_picture(plots.example, shown));
        pictures.push(pictures::transfer(plots.transfer, shown, false));
        pictures.push(pictures::point_at(plots.transfer, shown, &self.pass));
        pictures.push(pictures::rails(layout, shown));
        let [mode, detector_at] = small_plots(layout);
        pictures.push(pictures::transfer(mode, shown, true));
        pictures.push(detector(detector_at, shown));
        pictures
    }

    fn grounds(&self, _: &Shown, layout: Layout) -> Vec<Frame> {
        Layout::split(layout.cards(), Some(CARDS)).to_vec()
    }

    fn words(&self, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        let plots = Plots::of(layout);
        let (x, y, w, h) = plots.history;
        let mut words = status_words(layout, shown, self.pass.now.map(|now| now.most));
        words.extend(self.pass.beat_words(plots.history));
        words.push(legend(plots.history, shown));
        let seen = shown.scale(SEEN);
        let set = Levels::of(shown.values);
        let heard = Levels::of(shown.heard);
        let rails = [set.threshold, set.close, heard.threshold, heard.close];
        let center = TOP + h * 0.5;
        let middle = [center, 89., 128., 150.]
            .into_iter()
            .find(|middle| {
                rails
                    .iter()
                    .all(|db| (height(*db, seen) - middle).abs() > 20.)
            })
            .unwrap_or(center);
        words.extend(self.pass.nothing_yet((x + w * 0.5, y + middle - TOP)));
        let (x, y, w, h) = plots.transfer;
        words.extend(
            steps(0., seen, every(seen))
                .step_by(2)
                .filter(|(db, _)| *db >= -seen)
                .map(|(db, way)| {
                    let middle = x + w * (1. - way);
                    let word = axis_word(level_word(db)).text_center();
                    ((middle - 24., y + h + 7., 48., 16.), word)
                }),
        );
        words
    }
}

fn reduction_frame(layout: Layout) -> Frame {
    let (x, y, w, h) = layout.stage_end();
    (x + w - 116., y, 116., h)
}

fn notice_frame(layout: Layout) -> Frame {
    let (start, y, ..) = layout.stage_end();
    let (number, _, _, h) = reduction_frame(layout);
    (start, y + 3., number - 80. - start, h - 6.)
}

fn status_words(layout: Layout, shown: &Shown, reduction: Option<f32>) -> Vec<(Frame, Div)> {
    let reduction = reduction.filter(|_| shown.is_on);
    let frame = reduction_frame(layout);
    let (number, y, _, h) = frame;
    let listening = shown.is_on && shown.heard[&LISTEN] != 0.;
    let (says, green) = state(Levels::of(shown.heard).duck, reduction);
    let state = div()
        .debug_selector(|| "gate-state".into())
        .whitespace_nowrap()
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(15.))
        .text_color(rgb(if green { look::GREEN } else { look::DIM }))
        .child(says);
    let (start, _, width, _) = notice_frame(layout);
    let start = if listening { start + width } else { start };
    let row = div()
        .size_full()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(8.))
        .child(state)
        .when(!listening, |row| {
            row.child(div().flex_none().w(px(1.)).h(px(16.)).bg(rgba(0xffffff20)))
                .child(
                    axis_word(t!("Reduction"))
                        .text_color(rgb(look::DIM))
                        .flex_none(),
                )
        });
    let color = if reduction.is_some_and(|db| db >= 0.05) {
        look::GOLD
    } else {
        look::DIM
    };
    let reduction = parts::reduction::number(reduction, shown.is_on)
        .text_center()
        .text_color(rgb(color));
    vec![
        ((start, y, number - 8. - start, h), row),
        (frame, reduction),
    ]
}

fn state(duck: bool, reduction: Option<f32>) -> (&'static str, bool) {
    match reduction {
        Some(db) if is_open(db) => (t!("Open" as gate), !duck),
        Some(_) if duck => (t!("Ducking" as gate), true),
        Some(_) => (t!("Closed" as gate), false),
        None => ("—", false),
    }
}

/// As the number beside the word says it.
fn is_open(reduction: f32) -> bool {
    tenths(reduction) < 10
}

fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let seen = panel.scale(SEEN, cx);
    let plots = Plots::of(layout);
    let (x, y, w, h) = plots.example;
    let example = axis_word(t!("Example"))
        .text_center()
        .text_color(rgb(look::INK));
    let notice = notice(panel, cx).map(|notice| {
        placed(notice_frame(layout))
            .flex()
            .justify_end()
            .child(notice)
    });
    div()
        .children(level_words(plots.history, (0., seen), every(seen)))
        .child(placed((x, y + h + 7., w, 16.)).child(example))
        .child(grips(params, layout, seen, panel.data.side_chain.is_some()))
        .children(notice)
}

const GRIPS: [u16; 6] = [THRESHOLD, HYSTERESIS, RANGE, ATTACK, HOLD, RELEASE];

fn place(x: f32, y: f32) -> Pos {
    point(px(x), px(y))
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::new(place(x, y), size(px(w), px(h)))
}

fn grip_places(values: &Values, seen: f32, key: bool) -> [Pos; 6] {
    let levels = Levels::of(values);
    let times = pictures::Times::of(values);
    let [attack, hold, release] = times.grips;
    let [hit, low] = levels.input(key);
    let time = |id| values[&id];
    let closes = NEARLY_ALL * time(RELEASE) - (SHORTEST_HOLD - time(HOLD)).max(0.);
    let opened = |x| {
        let since = (times.at(x) - PRE) * 1000. + AHEAD[time(LOOKAHEAD) as usize];
        1. - left(since, time(ATTACK))
    };
    let closed = opened(release) * left(closes, time(RELEASE));
    let floor = levels.floor(key);
    let y = |db| height(db, seen).min(175.);
    [
        place(344., height(levels.threshold, seen)),
        place(53., height(levels.close, seen)),
        place(637., height(floor, seen)),
        place(attack, y(hit + levels.gain(opened(attack)))),
        place(hold, y(low + levels.gain(opened(hold)))),
        place(release, y(low + levels.gain(closed))),
    ]
}

/// The part of the way that a side of the threshold has still to go after a time. The device has
/// two poles in a row, each with half of Attack or Release.
fn left(time: f64, whole: f64) -> f64 {
    let times = 2. * time.max(0.) / whole;
    (1. + times) * (-times).exp()
}

/// Each rail gets its side of the middle, up to the distance that a hand can reach it from.
fn rail_targets(open: f32, close: f32) -> [Frame; 2] {
    let middle = (open + close) * 0.5;
    let bottom = (open + 7.).min(middle.max(close - 6.));
    let top = (close - 6.).max(middle.min(open + 7.));
    [
        (LEFT, open - 7., RIGHT - LEFT, bottom - (open - 7.)),
        (LEFT, top, RIGHT - LEFT, close + 6. - top),
    ]
}

fn grips(params: &Parameters, layout: Layout, seen: f32, key: bool) -> Div {
    let values = params.values();
    let at = grip_places(values, seen, key);
    let [threshold, hysteresis, range, _, _, _] = at;
    let [open, close, floor] = [threshold, hysteresis, range].map(|p| f32::from(p.y));
    let history = rect(50., 51., 279., 124.);
    let example = rect(FROM, 50., EXAMPLE, 136.);
    let transfer = rect(650., 50., 126., 132.);
    let threshold_y = if open < 68. { open + 17. } else { open - 16. };
    let hysteresis_y = if close > 157. {
        close - 17.
    } else {
        close + 16.
    };
    let range_y = [floor, close + 13., open - 13., close - 13., 60., 172.]
        .into_iter()
        .find(|y| (60. ..=172.).contains(y) && (y - open).abs() >= 12. && (y - close).abs() >= 12.)
        .unwrap_or(floor);
    let labels = [
        (214., threshold_y, history),
        (63., hysteresis_y, history),
        (651., range_y, transfer),
        (356., 176., example),
        (447., 176., example),
        (530., 176., example),
    ];
    let names_at = GRIPS
        .into_iter()
        .zip(at)
        .zip(labels)
        .map(|((id, at), (x, y, b))| {
            let name = look::name(params, at, &[id])
                .side(Side::At(place(x, y)))
                .within(b);
            if [ATTACK, HOLD, RELEASE].contains(&id) {
                name.without_leader()
            } else {
                name
            }
        });
    let taken = [
        rect(LEFT, TOP + HIGH - LEGEND, PAST, LEGEND),
        rect(0., 38., 42., 154.),
        rect(0., 190., 796., 22.),
    ];
    let rails = [open, close]
        .into_iter()
        .flat_map(|y| [rect(LEFT, y - 1., PAST, 2.), rect(BEND, y - 1., WIDE, 2.)]);
    let names = names(names_at.collect(), taken.into_iter().chain(rails).collect());
    let maps = pictures::Times::of(values);
    let pull = |id, from, key, map: Option<(pictures::TimeMap, f64)>| {
        let start = values[&id];
        Pull::to(key, vec![id], from, move |to| {
            let by = to - from;
            let value = if let Some((map, offset)) = map {
                if by.x == px(0.) {
                    start
                } else {
                    map.turn(start + offset, by.x) - offset
                }
            } else {
                let db = f64::from(by.y / px(HIGH) * seen);
                start + if id == THRESHOLD { -db } else { db }
            };
            vec![(id, value)]
        })
    };
    let rails = [THRESHOLD, HYSTERESIS]
        .into_iter()
        .zip(at)
        .zip(rail_targets(open, close))
        .map(|((id, from), target)| {
            let pull = pull(id, from, format!("gate-rail-{id}"), None);
            look::grip_rail(params, target, pull)
        });
    let maps = [
        None,
        None,
        None,
        Some((maps.attack, 0.)),
        Some((maps.hold, 10.)),
        Some((maps.release, 0.)),
    ];
    let bars = GRIPS
        .into_iter()
        .zip(at)
        .zip(maps)
        .map(|((id, from), map)| {
            let way = if map.is_some() { Way::Across } else { Way::Up };
            look::grip_at(params, from, way, pull(id, from, format!("gate-{id}"), map))
        });
    placed(layout.stage())
        .child(names.size_full())
        .children(rails)
        .children(bars)
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let dials = [
        Slot::new(THRESHOLD, Ring::Large).wide(148.),
        Slot::new(RANGE, Ring::Large).wide(148.),
        Slot::new(HYSTERESIS, Ring::Small).wide(116.),
        Slot::new(ATTACK, Ring::Middle).wide(128.),
        Slot::new(HOLD, Ring::Middle).wide(128.),
        Slot::new(RELEASE, Ring::Middle).wide(128.),
    ];
    let row = look::knob_row(
        layout.knobs(),
        n!("Gate"),
        params,
        !panel.data.bypassed,
        dials,
    );
    let [mode, detector] = Layout::split(layout.cards(), Some(CARDS));
    let head = |name| placed((8., 8., 72., 16.)).child(parts::heading(name));
    let at = |x, y, width, control: Div| placed((x, y, width, 24.)).child(control);
    let mode = look::open_card(mode, n!("Mode"))
        .child(head(t!("Mode")))
        .child(at(84., 24., 174., look::tabs(params, MODE)));
    let filter = look::list_and_number(params, n!("Filter 2"), [FILTER, FREQUENCY], 7.);
    let listen = look::monitor(params, LISTEN, Some(Icon::Headphones), n!("Listen"));
    let detector = look::open_card(detector, n!("Detector"))
        .child(head(t!("Detector")))
        .child(at(86., 9., 164., look::datum(params, LOW_CUT)))
        .child(at(254., 9., 260., filter))
        .child(at(86., 39., 164., look::datum(params, LOOKAHEAD)))
        .child(placed((254., 39., 260., 24.)).child(listen.w_full()));
    div().child(row).child(mode).child(detector)
}

fn small_plots(layout: Layout) -> [Frame; 2] {
    let [(left, y, ..), (right, ..)] = Layout::split(layout.cards(), Some(CARDS));
    [
        (left + 8., y + 28., 68., 36.),
        (right + 8., y + 28., 70., 36.),
    ]
}

fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let mut notes = BTreeMap::<u16, Note>::new();
    for id in [LOW_CUT, FREQUENCY] {
        let knob = Effect::Gate.parameter(id).expect("a Gate has it");
        say_short(notes.entry(id).or_default(), knob, shown.values[&id]);
    }
    let low = notes.entry(LOW_CUT).or_default();
    low.name = Some(t!("Low Cut"));
    say_off(low, 0., shown.values[&LOW_CUT]);
    if shown.values[&HOLD] < SHORTEST_HOLD {
        notes.entry(HOLD).or_default().tip = Some(t!("Holds at least 25 ms").into());
    }
    notes
}

fn sketch(values: &Values, (width, height): (f32, f32)) -> Sketch {
    pictures::sketch(values, width, height)
}
