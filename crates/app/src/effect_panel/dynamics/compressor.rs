//! The window of the Compressor: the last eight quarters, an example of its times, and its curve.

use super::*;
use crate::widgets::icons::Icon;
use crate::widgets::parameters::{name_of, value_of};
use family::Open;
use family::live::Wants;
use moss_effects::{Slice, answer, compressor_curve, compressor_knee};
use parts::look::{Ring, Slot, Way};
use parts::tags::{Side, names};
use pull::Pull;
use sketch::{Ink, Sketch};
use std::rc::Rc;

const THRESHOLD: u16 = 0;
const RATIO: u16 = 1;
const KNEE: u16 = 2;
const ATTACK: u16 = 3;
const RELEASE: u16 = 4;
const AUTO_RELEASE: u16 = 5;
const MAKEUP: u16 = 6;
const AUTO_GAIN: u16 = 7;
const MIX: u16 = 8;
const DETECTOR: u16 = 10;
const LINK: u16 = 11;
const CHARACTER: u16 = 20;
const RANGE: u16 = 24;
const HOLD: u16 = 25;
const LOOKAHEAD: u16 = 26;

/// All that the curve depends on.
const CURVE: [u16; 8] = [
    THRESHOLD, RATIO, KNEE, MAKEUP, AUTO_GAIN, MIX, CHARACTER, RANGE,
];
/// What the example depends on, too.
const TIMES: [u16; 7] = [
    ATTACK,
    RELEASE,
    AUTO_RELEASE,
    DETECTOR,
    LINK,
    HOLD,
    LOOKAHEAD,
];

/// Every picture shows 60 dB, with a line every 12.
const SEEN: f32 = 60.;
const EVERY: f32 = 12.;
/// At this Range or above nothing is held back.
const NO_RANGE: f64 = 60.;
/// The slope of the highest Ratio, 30:1.
const STEEPEST: f64 = 1. - 1. / 30.;

/// The name of a preset has all the room that the longest notice beside it leaves. Only "Duck to
/// Side Chain" needs more, so it is a little smaller.
const LAYOUT: Layout = Layout::EFFECT.with_preset_width(302.);

pub(in crate::effect_panel) const COMPRESSOR: Family = Family {
    sizes: |_| &[LAYOUT],
    title: |panel, layout, cx| vec![panel.title_side_chain(layout, cx)],
    aside: |_| None,
    stage,
    cards,
    notes,
    live: || Box::new(Compressor::default()),
    sketch,
    own: None,
};

/// The pictures, with places in the window.
struct Plots {
    history: Frame,
    example: Frame,
    curve: Frame,
}

impl Plots {
    fn of(layout: Layout) -> Self {
        let (x, y, ..) = layout.stage();
        let plot = |left, width| (x + left, y + TOP, width, HIGH);
        Self {
            history: plot(LEFT, PAST),
            example: plot(FROM, EXAMPLE),
            curve: plot(BEND, WIDE),
        }
    }
}

// Where they are in the stage: their top and height, and the left end and width of each.
const TOP: f32 = 48.;
const HIGH: f32 = 136.;
const LEFT: f32 = 45.;
const PAST: f32 = 363.;
const FROM: f32 = 431.;
/// The first part of the example shows Attack and the second one Release, neither with even
/// seconds: each point is a part longer than the one before.
const EXAMPLE: f32 = 174.;
const SPLIT: f32 = 85.;
const BEND: f32 = 629.;
const WIDE: f32 = 149.;
const RIGHT: f32 = BEND + WIDE;
/// Between the history and the example, where the grip of the threshold covers neither.
const GAP: f32 = 419.;
/// How high the grips of Attack and Release are, and the lines from the top to them end.
const ATTACKS: f32 = 118.;
const RELEASES: f32 = 158.;

// The curve.

/// What comes out for a steady tone, in dB.
fn out(values: &Values, input: f64) -> f64 {
    compressor_curve(&|id| values[&id], input)
}

/// What a tone gets that is far below the threshold: Makeup Gain, Auto Gain and Mix.
fn lift(values: &Values) -> f64 {
    const DEEP: f64 = -200.;
    out(values, DEEP) - DEEP
}

/// By how much the loudest steady tone is over the threshold, as the knee counts it.
fn over(values: &Values) -> f64 {
    let steepest = [
        (RATIO, 30.),
        (MAKEUP, 0.),
        (AUTO_GAIN, 0.),
        (MIX, 100.),
        (RANGE, NO_RANGE),
    ];
    -out(&with(values, &steepest), 0.) / STEEPEST
}

/// Where the loudest steady tone comes out if the curve is so steep, from 0 for 1:1 on.
fn end(values: &Values, slope: f64) -> f64 {
    out(&with(values, &[(RATIO, 1. / (1. - slope))]), 0.)
}

/// The place of the grip of Ratio, from 0 at the top to 1 at the foot of the curve, and further if
/// the curve ends outside. It is the end of the curve, unless that says nothing about Ratio.
fn ratio_place(values: &Values, slope: f64) -> f64 {
    let over = over(values);
    if values[&MIX] > 0. && over > 0. && values[&RANGE] >= over {
        -end(values, slope) / f64::from(SEEN)
    } else {
        (over / f64::from(SEEN)).clamp(0.32, 0.98) * slope / STEEPEST
    }
}

fn slope(values: &Values) -> f64 {
    1. - 1. / values[&RATIO]
}

/// The Ratio that has its grip there. The place goes down with it, however Auto Gain and Mix are.
fn ratio_at(values: &Values, place: f64) -> f64 {
    let (mut low, mut high) = (0., STEEPEST);
    // At its ends it has a whole number.
    if place <= ratio_place(values, low) {
        return 1.;
    }
    if place >= ratio_place(values, high) {
        return 30.;
    }
    for _ in 0..30 {
        let middle = (low + high) * 0.5;
        if ratio_place(values, middle) < place {
            low = middle;
        } else {
            high = middle;
        }
    }
    1. / (1. - (low + high) * 0.5)
}

// The example: a tone of 0.15 seconds and then a quiet one.

const HIT: f64 = 0.15;

/// The level of the example at a time in seconds.
fn hit(time: f64) -> f64 {
    if time <= HIT {
        -6.
    } else {
        -48. + 42. * (-(time - HIT) / 0.018).exp()
    }
}

/// The Attack whose grip is so far from the left, in points.
fn attack_time(x: f32) -> f64 {
    0.1 * 2000_f64.powf(f64::from(x / SPLIT))
}

fn attack_place(ms: f64) -> f32 {
    SPLIT * ((ms / 0.1).ln() / 2000_f64.ln()) as f32
}

fn release_time(x: f32) -> f64 {
    5. * 600_f64.powf(f64::from((x - SPLIT) / (EXAMPLE - SPLIT)))
}

fn release_place(ms: f64) -> f32 {
    SPLIT + (EXAMPLE - SPLIT) * ((ms / 5.).ln() / 600_f64.ln()) as f32
}

/// The rate at which the device works out the begin of the example, up to 0.1 seconds after the
/// tone. The shortest Attack is only five frames of it. What comes later is slow and long, so there
/// a quarter of the rate looks the same.
const RATES: [f64; 2] = [48_000., 12_000.];

/// The places of the example from the left, in points, and what the device does at each.
fn example(values: &Values, rates: [f64; 2]) -> Vec<(f32, Slice)> {
    let places = (0..=190).map(|n| EXAMPLE * n as f32 / 190.);
    let time = |x: f32| match x < SPLIT {
        true => HIT.min(attack_time(x) / 1000.),
        false => HIT + release_time(x) / 1000.,
    };
    let (places, times): (Vec<_>, Vec<_>) = places.map(|x| (x, time(x))).unzip();
    let (begin, rest) = times.split_at(times.partition_point(|time| *time < HIT + 0.1));
    let value = |id| values[&id];
    let answer = |rate, times| answer(Effect::Compressor, &value, rate, times, &hit, None);
    let slices = answer(rates[0], begin)
        .into_iter()
        .chain(answer(rates[1], rest));
    places.into_iter().zip(slices).collect()
}

/// What is taken away from a hit, and its curve before it.
fn sketch(values: &Values, (width, height): (f32, f32)) -> Sketch {
    let value = |id| values[&id];
    let (third, foot) = (width * 0.34, height - 2.);
    let curve = (0..=26).map(|n| {
        let way = n as f32 / 26.;
        let input = f64::from(48. * way - 48.);
        let up = (1. + compressor_curve(&value, input) as f32 / 48.).clamp(0., 1.);
        (1. + (third - 1.) * way, foot - (foot - 1.) * up)
    });
    let ways: Vec<_> = (0..=38).map(|n| n as f32 / 38.).collect();
    let times: Vec<_> = ways.iter().map(|&way| 0.56 * f64::from(way)).collect();
    let slices = answer(Effect::Compressor, &value, RATES[1], &times, &hit, None);
    let taken = ways.iter().zip(slices).map(|(way, slice)| {
        let down = (slice.reduction / 14.).clamp(0., 1.);
        let left = third + 6.;
        (left + (width - left - 2.) * way, 2. + (height - 5.) * down)
    });
    Sketch::default()
        .line(vec![(1., foot), (third, 1.)], 1., Ink::Behind)
        .line(curve.collect(), 1.5, Ink::Front)
        .line(taken.collect(), 1.4, Ink::Front)
}

/// The fields of these have room for three digits.
const SHORT: [u16; 3] = [HOLD, LOW_CUT, FREQUENCY];

fn short(knob: &Parameter, value: f64) -> String {
    let step = 10_f64.powi(value.max(100.).log10().floor() as i32 - 2);
    let is_long = SHORT.contains(&knob.id) && value >= 100.;
    value_of(
        knob,
        if is_long {
            (value / step).round() * step
        } else {
            value
        },
    )
}

fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let mut notes = BTreeMap::<u16, Note>::new();
    let is_off = |text: &str| text.eq_ignore_ascii_case("off") || text == t!("Off");
    for (id, off) in [(RANGE, NO_RANGE), (LOW_CUT, 0.)] {
        let note = notes.entry(id).or_default();
        note.says = (shown.values[&id] == off).then(|| t!("Off").into());
        note.typed = Some(Rc::new(move |text| is_off(text).then_some(off)));
    }
    for id in SHORT {
        let knob = Effect::Compressor
            .parameter(id)
            .expect("a Compressor has it");
        let value = shown.values[&id];
        let (says, exact) = (short(knob, value), value_of(knob, value));
        if says != exact {
            let note = notes.entry(id).or_default();
            note.says = Some(says);
            note.tip = Some(format!("{} {exact}", name_of(knob)));
        }
    }
    notes.entry(LOW_CUT).or_default().name = Some(t!("Low Cut"));
    if shown.heard[&CHARACTER].round() == 1. {
        let bend = compressor_knee(&|id| if id == KNEE { 0. } else { shown.heard[&id] });
        let says = t!("Opto bends over at least {db} dB", db = bend);
        notes.entry(KNEE).or_default().tip = Some(says);
    }
    notes
}

// The hands.

/// Where the grips are, from the left top corner of the stage.
struct Grips {
    threshold: Pos,
    attack: Pos,
    release: Pos,
    knee: Pos,
    ratio: Pos,
}

/// How high a level lies in the stage, inside of the pictures.
fn height(db: f64) -> f32 {
    TOP + HIGH * down(db as f32, SEEN)
}

/// Where the curve begins to bend, in dB.
fn bend(values: &Values) -> f64 {
    values[&THRESHOLD] - compressor_knee(&|id| values[&id]) * 0.5
}

impl Grips {
    fn of(values: &Values) -> Self {
        let at = |x: f32, y: f32| point(px(x), px(y));
        let bend = bend(values).max(f64::from(-SEEN));
        let ratio = ratio_place(values, slope(values)).clamp(0., 1.) as f32;
        Self {
            threshold: at(GAP, height(values[&THRESHOLD])),
            attack: at(FROM + attack_place(values[&ATTACK]), ATTACKS),
            release: at(FROM + release_place(values[&RELEASE]), RELEASES),
            knee: at(RIGHT + WIDE * bend as f32 / SEEN, height(out(values, bend))),
            ratio: at(RIGHT, TOP + HIGH * ratio),
        }
    }
}

fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let clear = |panel: &mut Panel, cx: &mut Context<Panel>| {
        panel.tell(cx, |own: &mut Compressor| own.pass.clear_max());
    };
    let plots = Plots::of(layout);
    let (x, y, w, h) = plots.curve;
    let inputs = [48_u8, 24, 0].map(|db| {
        let middle = x + w * (1. - f32::from(db) / SEEN);
        placed((middle - 24., y + h + 7., 48., 16.))
            .child(axis_word(level_word(-f32::from(db))).text_center())
    });
    let (x, y, w, h) = plots.example;
    let example = axis_word(t!("Example"))
        .text_center()
        .text_color(rgb(look::INK));
    div()
        .children(level_words(plots.history, (0., SEEN), EVERY))
        .children(inputs)
        .child(placed((x, y + h + 7., w, 16.)).child(example))
        .child(grips(params, layout))
        .child(status(panel, layout, clear, cx))
}

fn grips(params: &Parameters, layout: Layout) -> Div {
    let values = params.values();
    let at = Grips::of(values);
    let inside = |left: f32, width: f32| {
        let corner = point(px(left + 6.), px(TOP + 6.));
        Rect::new(corner, size(px(width - 12.), px(HIGH - 12.)))
    };
    let name = |at, id| look::name(params, at, &[id]);
    let beside = |x: f32, y: f32| point(px(x), px(y));
    let threshold = f32::from(at.threshold.y);
    let threshold = if threshold < 70. {
        threshold + 16.
    } else {
        threshold - 16.
    };
    let knee = f32::from(at.knee.y) + 36.;
    let below = knee + 21. < TOP + HIGH - 14.;
    let ratio = if below { knee + 21. } else { knee - 18. };
    let names = names(
        vec![
            name(at.threshold, THRESHOLD)
                .side(Side::EndsAt(beside(LEFT + PAST - 6., threshold)))
                .within(inside(LEFT, PAST)),
            name(at.attack, ATTACK)
                .side(Side::At(beside(f32::from(at.attack.x) - 47., 137.)))
                .within(inside(FROM, EXAMPLE)),
            name(at.release, RELEASE)
                .side(Side::At(beside(f32::from(at.release.x) - 40., 175.5)))
                .within(Rect::new(
                    beside(FROM + 6., TOP + 6.),
                    size(px(EXAMPLE - 12.), px(HIGH - 6.)),
                )),
            name(at.knee, KNEE)
                .side(Side::At(beside(f32::from(at.knee.x) - 20., knee)))
                .within(inside(BEND, WIDE)),
            name(at.ratio, RATIO)
                .side(Side::EndsAt(beside(RIGHT - 6., ratio)))
                .within(inside(BEND, WIDE)),
        ],
        Vec::new(),
    );
    let turn = |id: u16, from: Pos, way: Way, value: Box<dyn Fn(Pos) -> f64>| {
        let key = format!("compressor-{id}");
        let pull = Pull::to(key, vec![id], from, move |to| vec![(id, value(to - from))]);
        (from, way, pull)
    };
    // How far the hand has gone, in the unit of the picture. From a place outside, where the grip
    // waits at the edge, the number goes on from what it is and does not jump.
    let decibels = |points: Pixels, whole: f32| f64::from(points / px(whole) * SEEN);
    let (level, begin) = (values[&THRESHOLD], bend(values));
    let (attack, release) = (
        attack_place(values[&ATTACK]),
        release_place(values[&RELEASE]),
    );
    let (held, place) = (values.clone(), ratio_place(values, slope(values)));
    let threshold = turn(
        THRESHOLD,
        at.threshold,
        Way::Up,
        Box::new(move |by| level - decibels(by.y, HIGH)),
    );
    let others = [
        turn(
            ATTACK,
            at.attack,
            Way::Across,
            Box::new(move |by| attack_time(attack + f32::from(by.x))),
        ),
        turn(
            RELEASE,
            at.release,
            Way::Across,
            Box::new(move |by| release_time(release + f32::from(by.x))),
        ),
        turn(
            KNEE,
            at.knee,
            Way::Across,
            Box::new(move |by| 2. * (level - begin - decibels(by.x, WIDE))),
        ),
        turn(
            RATIO,
            at.ratio,
            Way::Up,
            Box::new(move |by| ratio_at(&held, place + f64::from(by.y / px(HIGH)))),
        ),
    ];
    let (start, width) = (beside(LEFT, 0.), RIGHT - LEFT);
    let (from, way, pull) = threshold;
    let line = point(start.x, from.y);
    placed(layout.stage())
        .child(names.size_full())
        .child(look::line_grip(params, line, width, from, way, pull))
        .children(others.map(|(from, way, pull)| look::grip_at(params, from, way, pull)))
}

// The knobs.

/// How wide the cards of Character and Detector are.
const CARDS: [f32; 2] = [280., 508.];

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let beside = |width: f32, button: Stateful<Div>| div().w(px(width)).child(button.w_full());
    let auto_release = look::switch(params, AUTO_RELEASE, n!("Auto Release"));
    let auto_gain = look::switch(params, AUTO_GAIN, n!("Auto Gain"));
    let matching = match_loudness(panel, cx);
    let dials = [
        Slot::new(THRESHOLD, Ring::Large).wide(100.),
        Slot::new(RATIO, Ring::Large).wide(97.),
        Slot::new(KNEE, Ring::Small).wide(72.),
        Slot::new(ATTACK, Ring::Middle).wide(96.),
        Slot::new(RELEASE, Ring::Middle)
            .wide(169.)
            .beside(beside(88., auto_release)),
        Slot::new(MAKEUP, Ring::Middle)
            .wide(188.)
            .beside(beside(102., auto_gain))
            .beside(beside(102., matching)),
        Slot::new(MIX, Ring::Small).wide(74.),
    ];
    let row = look::knob_row(layout.knobs(), n!("Compressor"), params, on, dials);
    let [character, detector] = Layout::split(layout.cards(), Some(CARDS));
    let head = |name| placed((8., 8., 72., 16.)).child(parts::heading(name));
    let at = |x, y, width, control: Div| placed((x, y, width, 24.)).child(control);
    let button =
        |x, width, control: Stateful<Div>| placed((x, 39., width, 24.)).child(control.w_full());
    let character = look::open_card(character, n!("Character"))
        .child(head(t!("Character")))
        .child(at(80., 9., 192., look::tabs(params, CHARACTER)))
        .child(at(80., 39., 98., look::datum(params, RANGE)))
        .child(at(182., 39., 90., look::datum(params, HOLD)));
    let filter = look::list_and_number(params, n!("Filter 2"), [FILTER, FREQUENCY], 6.);
    let headphones = Some(Icon::Headphones);
    let listen = look::monitor(params, LISTEN, headphones, n!("Listen"));
    let delta = look::monitor(params, DELTA, None, n!("Delta"));
    let detector = look::open_card(detector, n!("Detector"))
        .child(head(t!("Detector")))
        .child(at(82., 9., 96., look::tabs(params, DETECTOR)))
        .child(at(182., 9., 109., look::datum(params, LOW_CUT)))
        .child(at(295., 9., 205., filter))
        .child(at(82., 39., 130., look::datum(params, LINK)))
        .child(at(216., 39., 120., look::datum(params, LOOKAHEAD)))
        .child(button(340., 84., listen))
        .child(button(428., 72., delta));
    div().child(row).child(character).child(detector)
}

/// Listens to the song for Makeup Gain. How far that is stands beside Max, but while the notice of
/// Listen or Delta has that place, it stands here.
fn match_loudness(panel: &Panel, cx: &Context<Panel>) -> Stateful<Div> {
    let (key, name) = ("match", n!("Match Loudness"));
    let slot = panel.data.slot;
    let Some(Listening::Heard(n, all)) = panel.listening else {
        let start = move |_: &mut Panel, cx: &mut Context<Panel>| {
            cx.emit(PanelEvent::MatchLoudness { slot });
        };
        return look::action(panel, key, name, false, start, cx);
    };
    let says = match panel.own::<Compressor>(cx).monitors.contains(&true) {
        true => format!("{n} / {all} s"),
        false => name.look_up().into(),
    };
    let end = move |_: &mut Panel, cx: &mut Context<Panel>| {
        cx.emit(PanelEvent::StopListening { slot });
    };
    look::running(panel, key, name, says.into(), end, cx)
}

// What moves.

#[derive(Default)]
pub(super) struct Compressor {
    pass: Pass,
    /// Whether one hears Listen or Delta, also from a curve.
    monitors: [bool; 2],
}

/// What comes out while neither Listen nor Delta is on. With one of them on, nobody hears it, so
/// the device does not measure it.
fn unmonitored(values: &Values, reading: &Reading) -> f32 {
    let whole = lift(&with(values, &[(MIX, 100.)]));
    let gain = 10_f64.powf((whole - f64::from(reading.begins)) / 20.);
    let mixed = 1. + values[&MIX] / 100. * (gain - 1.);
    reading.input + 20. * mixed.log10() as f32
}

impl Alive for Compressor {
    fn forget(&mut self) {
        self.pass = Pass::default();
    }

    fn hear(&mut self, news: &News, _: Open) -> Wants {
        let heard = |p: &Parameter| (p.id, news.heard.get(&p.id).copied().unwrap_or(p.default));
        let heard: Values = Effect::Compressor.parameters().iter().map(heard).collect();
        let monitors = [LISTEN, DELTA].map(|id| heard[&id] != 0.);
        let controls = std::mem::replace(&mut self.monitors, monitors) != monitors;
        let output = |reading: &Reading| match monitors {
            [false, false] => reading.output,
            _ => unmonitored(&heard, reading),
        };
        Wants {
            pictures: self.pass.hear(news, |now| [now.level, 0.], output),
            controls,
        }
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let plots = Plots::of(layout);
        let lines = || grid_lines(0., SEEN, EVERY);
        let uprights = steps(0., SEEN, EVERY).map(|(_, way)| (1. - way, false));
        let mut pictures = self.pass.pictures(plots.history, SEEN, EVERY, shown);
        pictures.push(range(plots.history, shown));
        pictures.push(grid(plots.example, Vec::new(), lines()));
        pictures.push(grid(plots.curve, uprights.collect(), lines()));
        pictures.push(example_picture(plots.example, shown));
        pictures.push(curve(plots.curve, shown));
        let level = self.pass.level().filter(|level| *level >= -SEEN);
        pictures.push(at_level(plots.curve, shown, level, None));
        pictures.push(threshold(layout, shown));
        let [character, spectrum] = small_plots(layout);
        pictures.push(small_curve(character, shown));
        pictures.push(at_level(character, shown, level, Some(2.6)));
        pictures.push(detector(spectrum, shown));
        pictures
    }

    fn grounds(&self, _: &Shown, layout: Layout) -> Vec<Frame> {
        Layout::split(layout.cards(), Some(CARDS)).to_vec()
    }

    fn words(&self, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        let history = Plots::of(layout).history;
        let mut words = Vec::from(self.pass.status_words(layout, shown.is_on));
        words.extend(self.pass.beat_words(history));
        words.push(legend(history, shown));
        let (x, y, w, h) = history;
        words.extend(self.pass.nothing_yet((x + w * 0.5, y + h * 0.5)));
        words.extend(range_word(history, shown));
        words
    }
}

/// The places of the small pictures in the two cards.
fn small_plots(layout: Layout) -> [Frame; 2] {
    let cards = Layout::split(layout.cards(), Some(CARDS));
    let [(left, y, ..), (right, ..)] = cards;
    [
        (left + 8., y + 28., 68., 36.),
        (right + 8., y + 28., 70., 36.),
    ]
}

/// What is heard, bright, and the setting behind it if a curve has taken the sound elsewhere.
fn both(heard: Option<Shape>, set: Option<Shape>) -> impl Iterator<Item = Shape> {
    set.into_iter().chain(heard)
}

fn set_ink() -> Hsla {
    gpui::white().opacity(0.55)
}

/// The most that Range lets the device take away, as a line in the history.
fn range(at: Frame, shown: &Shown) -> Picture {
    let on = shown.is_on;
    let range = shown.heard[&RANGE];
    Picture {
        at,
        of: vec![range],
        draw: Box::new(move |b| {
            let y = b.top() + b.size.height * down(-range as f32, SEEN);
            let gold = look::signal(on, look::GOLD).opacity(0.6);
            let line = (range < NO_RANGE).then(|| level(b, y, 1., gold));
            line.flatten().into_iter().collect()
        }),
    }
}

/// The middle of the word of Range: below its line, but not on the legend.
fn range_middle(line: f32, foot: f32) -> f32 {
    let lowest = foot - LEGEND - 9.;
    if line + 13. <= lowest {
        line + 13.
    } else {
        lowest.min(line - 13.)
    }
}

fn range_word((x, y, _, h): Frame, shown: &Shown) -> Option<(Frame, Div)> {
    let range = shown.heard[&RANGE];
    if range >= NO_RANGE {
        return None;
    }
    let line = y + h * down(-range as f32, SEEN);
    let middle = range_middle(line, y + h);
    let knob = Effect::Compressor.parameter(RANGE)?;
    let says = format!("{} {}", t!("Range"), value_of(knob, range));
    let word = tag(says, look::signal(shown.is_on, look::GOLD));
    let row = div().flex().child(word);
    Some(((x + 6., middle - 8., 160., 16.), row))
}

fn example_picture(at: Frame, shown: &Shown) -> Picture {
    let on = shown.is_on;
    let values = shown.heard.clone();
    let of = [&CURVE[..], &TIMES].concat();
    Picture {
        at,
        of: numbers(&values, &of),
        draw: Box::new(move |b| {
            let places = example(&values, RATES);
            let line = |level: fn(&Slice) -> f32| -> Vec<Pos> {
                let place = |(x, slice): &(f32, Slice)| {
                    let y = b.size.height * down(level(slice), SEEN);
                    b.origin + point(px(*x), y)
                };
                places.iter().map(place).collect()
            };
            let signals = Signals {
                input: &line(|slice| decibels(slice.input)),
                output: &line(|slice| decibels(slice.output)),
                reduction: &line(|slice| -slice.reduction),
                key: None,
            };
            let mut shapes: Vec<_> = upright(b, b.left() + px(SPLIT), 1., rgba(0xffffff30))
                .into_iter()
                .collect();
            shapes.extend(signals.shapes(b, on, true));
            // From the top to each grip.
            let guide = |x: f32, y: f32| {
                let ends = [b.top(), b.top() + px(y - TOP)];
                let ends = ends.map(|y| point(b.left() + px(x), y));
                straight(&ends, 1., rgba(0xe4ebec75))
            };
            shapes.extend(guide(attack_place(values[&ATTACK]), ATTACKS));
            shapes.extend(guide(release_place(values[&RELEASE]), RELEASES));
            shapes
        }),
    }
}

/// Where an input and an output stand in a picture of the curve.
fn place(b: Rect, input: f64, output: f64) -> Pos {
    let across = 1. - down(input as f32, SEEN);
    let down = down(output as f32, SEEN);
    b.origin + point(b.size.width * across, b.size.height * down)
}

fn curve_line(values: &Values, b: Rect, gaps: u32) -> Vec<Pos> {
    let input = |n| f64::from(SEEN) * (f64::from(n) / f64::from(gaps) - 1.);
    (0..=gaps)
        .map(|n| place(b, input(n), out(values, input(n))))
        .collect()
}

fn curve(at: Frame, shown: &Shown) -> Picture {
    let on = shown.is_on;
    let (set, heard) = (shown.values.clone(), shown.heard.clone());
    let mut of = numbers(&heard, &CURVE);
    of.extend(numbers(&set, &CURVE));
    Picture {
        at,
        of,
        draw: Box::new(move |b| {
            let line = curve_line(&heard, b, 160);
            let lift = lift(&heard);
            let even = (0..=160).rev().map(|n| {
                let input = f64::from(SEEN) * (f64::from(n) / 160. - 1.);
                place(b, input, input + lift)
            });
            let taken: Vec<_> = line.iter().copied().chain(even).collect();
            let gold = look::signal(on, look::GOLD);
            let gold = gpui::linear_gradient(
                90.,
                gpui::linear_color_stop(gold.opacity(0.016), 0.),
                gpui::linear_color_stop(gold.opacity(0.41), 1.),
            );
            let unity = [b.bottom_left(), b.top_right()];
            let mut shapes: Vec<_> = straight(&unity, 1.3, rgba(0xffffff52))
                .into_iter()
                .chain(drawing::filled(&taken, gold))
                .collect();
            let is_moved = numbers(&set, &CURVE) != numbers(&heard, &CURVE);
            let setting = is_moved.then(|| curve_line(&set, b, 160));
            let setting = setting.and_then(|line| straight(&line, 1.4, set_ink()));
            let line = straight(&line, 2.3, look::signal(on, look::GREEN));
            shapes.extend(both(line, setting));
            // The grip of Ratio stands beside the end of the curve where that says nothing of it.
            let grip = ratio_place(&set, slope(&set)).clamp(0., 1.) as f32;
            let end = down(out(&set, 0.) as f32, SEEN);
            if (grip - end).abs() * HIGH > 1. {
                let ends = [end, grip].map(|y| point(b.right(), b.top() + b.size.height * y));
                shapes.extend(straight(&ends, 1., rgba(0xd7dad988)));
            }
            shapes
        }),
    }
}

/// What the detector hears just now, on the curve: with a cross through the picture, or only a dot
/// with this radius in the small one.
fn at_level(at: Frame, shown: &Shown, level: Option<f32>, small: Option<f32>) -> Picture {
    let on = shown.is_on;
    let level = level.filter(|_| on);
    let values = shown.heard.clone();
    let mut of = vec![level.map_or(1., f64::from)];
    if level.is_some() {
        of.extend(numbers(&values, &CURVE));
    }
    Picture {
        at,
        of,
        draw: Box::new(move |b| {
            let Some(level) = level.map(f64::from) else {
                return Vec::new();
            };
            let output = out(&values, level);
            match small {
                None => working_point(b, place(b, level, output), on),
                Some(radius) => {
                    let at = place(small_inside(b), level, output);
                    let dot = drawing::spot(at, radius, look::signal(on, look::HELD_TEXT));
                    dot.into_iter().collect()
                }
            }
        }),
    }
}

/// The part of the small picture that has the 60 dB.
fn small_inside(b: Rect) -> Rect {
    let corner = b.origin + point(px(0.), px(3.));
    Rect::new(corner, size(b.size.width, b.size.height - px(6.)))
}

fn small_curve(at: Frame, shown: &Shown) -> Picture {
    let on = shown.is_on;
    let values = shown.heard.clone();
    Picture {
        at,
        of: numbers(&values, &CURVE),
        draw: Box::new(move |b| {
            let inside = small_inside(b);
            let unity = [inside.bottom_left(), inside.top_right()];
            let mut shapes = Vec::from_iter(look::ground(b));
            shapes.extend(straight(&unity, 1., rgba(0xffffff44)));
            shapes.extend(small_line(&curve_line(&values, inside, 74), b, on));
            shapes
        }),
    }
}

/// The threshold through all three pictures: the bright line is what is heard.
fn threshold(layout: Layout, shown: &Shown) -> Picture {
    let (x, y, ..) = layout.stage();
    let [set, heard] = [shown.values, shown.heard].map(|values| values[&THRESHOLD]);
    let ink = look::signal(shown.is_on, 0xeef2f1).opacity(0.81);
    Picture {
        at: (x + LEFT, y + TOP, RIGHT - LEFT, HIGH),
        of: vec![set, heard],
        draw: Box::new(move |b| {
            let line = |db: f64, width, color: Hsla| {
                let y = b.top() + b.size.height * down(db as f32, SEEN);
                level(b, y, width, color)
            };
            let setting = (set != heard).then(|| line(set, 1.4, set_ink())).flatten();
            both(line(heard, 1.35, ink), setting).collect()
        }),
    }
}

/// Hidden pictures of the window. A real device plays what they show.
#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures {
    use super::*;
    use crate::effect_panel::capture::{FamilyCapture, open_list};
    use bench::{Bench, Sound, drums, guitars, kick, preset, voice};

    const PLAIN: FamilyCapture =
        FamilyCapture::new(Face::Fx(Effect::Compressor), LAYOUT, &COMPRESSOR);
    const DRUMS: FamilyCapture = FamilyCapture {
        prepare: Some(|panels, data, cx| drum_bus(panels, data, &[], cx)),
        ..PLAIN
    };

    pub(in crate::effect_panel) const ROWS: &[(&str, FamilyCapture)] = &[
        ("effect-compressor", DRUMS),
        (
            "effect-compressor-voice",
            FamilyCapture {
                prepare: Some(|panels, data, cx| {
                    let data = preset(data, ("Vocal Level", "Vocals"), &[]);
                    let heard = data.values.clone();
                    play(panels, data, &heard, &voice, cx);
                }),
                ..PLAIN
            },
        ),
        (
            "effect-compressor-parallel",
            FamilyCapture {
                prepare: Some(|panels, data, cx| {
                    let data = preset(data, ("Parallel Drums", "Drums"), &[]);
                    let heard = data.values.clone();
                    play(panels, data, &heard, &drums, cx);
                }),
                ..PLAIN
            },
        ),
        (
            "effect-compressor-list",
            FamilyCapture {
                input: Some(|panels, w, cx| open_list(panels, FILTER, w, cx)),
                ..DRUMS
            },
        ),
        (
            "effect-compressor-presets",
            FamilyCapture {
                input: Some(|panels, w, cx| {
                    panels.update(cx, |panels, cx| panels.search(w, cx));
                }),
                ..DRUMS
            },
        ),
        (
            "effect-compressor-pulled",
            FamilyCapture {
                prepare: Some(|panels, data, cx| {
                    drum_bus(panels, data, &[(THRESHOLD, -34.)], cx);
                }),
                input: Some(hold_threshold),
                ..PLAIN
            },
        ),
        // A curve has taken Threshold from where it is set.
        (
            "effect-compressor-curve",
            FamilyCapture {
                prepare: Some(|panels, mut data, cx| {
                    data.automated = [THRESHOLD].into();
                    let data = preset(data, ("Drum Bus", "Drums"), &[]);
                    let heard = with(&data.values, &[(THRESHOLD, -36.)]);
                    play(panels, data, &heard, &drums, cx);
                }),
                ..PLAIN
            },
        ),
        (
            "effect-compressor-listen",
            FamilyCapture {
                prepare: Some(|panels, mut data, cx| {
                    data.side_chain = Some("Kick".into());
                    drum_bus(panels, data, &[(LISTEN, 1.), (RANGE, 9.)], cx);
                }),
                ..PLAIN
            },
        ),
        (
            "effect-compressor-matching",
            FamilyCapture {
                prepare: Some(|panels, data, cx| {
                    let slot = data.slot;
                    drum_bus(panels, data, &[], cx);
                    panels.set_listening(slot, Some(Listening::Heard(3, 5)), cx);
                }),
                ..PLAIN
            },
        ),
        (
            "effect-compressor-failed",
            FamilyCapture {
                prepare: Some(|panels, data, cx| {
                    let slot = data.slot;
                    drum_bus(panels, data, &[], cx);
                    let why = crate::widgets::words::say(
                        "The Compressor has heard nothing. Play a part with sound, while it is on and its track is not frozen.",
                    );
                    panels.set_listening(slot, Some(Listening::Failed(why)), cx);
                }),
                ..PLAIN
            },
        ),
        // Somebody else holds what the design shows, and everything at once.
        (
            "effect-compressor-hand",
            FamilyCapture {
                family: &OTHERS,
                ..DRUMS
            },
        ),
        (
            "effect-compressor-hands",
            FamilyCapture {
                family: &ALL_OTHERS,
                prepare: Some(|panels, data, cx| {
                    drum_bus(panels, data, &[(FILTER, 1.), (LISTEN, 1.)], cx);
                }),
                ..PLAIN
            },
        ),
        // Two bars, and then the song has stopped.
        (
            "effect-compressor-rest",
            FamilyCapture {
                prepare: Some(|panels, data, cx| {
                    let data = preset(data, ("Drum Bus", "Drums"), &[]);
                    let slot = data.slot;
                    let mut bench = Bench::new(Effect::Compressor, &data.values);
                    panels.set_data(vec![data], cx);
                    bench.show(7.98, (&drums, None), slot, panels, cx);
                    bench.stand(9_600, &|_| [0.; 2]);
                    bench.tell(|news| panels.hear(slot, news, cx));
                }),
                ..PLAIN
            },
        ),
        (
            "effect-compressor-live",
            FamilyCapture {
                prepare: Some(|panels, data, cx| {
                    let data = preset(data, ("Drum Bus", "Drums"), &[(RATIO, 4.)]);
                    let slot = data.slot;
                    let mut bench = Bench::new(Effect::Compressor, &data.values);
                    panels.set_data(vec![data], cx);
                    bench.show(7.98, (&drums, None), slot, panels, cx);
                    bench.stand(9_600, &|_| [0.; 2]);
                    bench.tell(|news| panels.hear(slot, news, cx));
                    bench.stand(9_600, &guitars);
                    bench.tell(|news| panels.hear(slot, news, cx));
                }),
                ..PLAIN
            },
        ),
        // Nothing has sounded since the window was opened.
        (
            "effect-compressor-fresh",
            FamilyCapture {
                prepare: Some(|panels, data, cx| {
                    let data = preset(data, ("Drum Bus", "Drums"), &[]);
                    let slot = data.slot;
                    let bench = Bench::new(Effect::Compressor, &data.values);
                    panels.set_data(vec![data], cx);
                    bench.tell(|news| panels.hear(slot, news, cx));
                }),
                ..PLAIN
            },
        ),
    ];

    const OTHERS: Family = Family {
        notes: |shown| held_by_anna(shown, &[THRESHOLD, RANGE, AUTO_RELEASE]),
        ..COMPRESSOR
    };
    pub(super) const ALL_OTHERS: Family = Family {
        notes: |shown| {
            let all = Effect::Compressor.parameters().iter();
            held_by_anna(shown, &all.map(|knob| knob.id).collect::<Vec<_>>())
        },
        ..COMPRESSOR
    };

    fn held_by_anna(shown: &Shown, ids: &[u16]) -> BTreeMap<u16, Note> {
        let mut notes = notes(shown);
        for id in ids {
            notes.entry(*id).or_default().hand = Some("Anna".into());
        }
        notes
    }

    /// A hand has the line of the threshold.
    fn hold_threshold(panels: &Entity<Panels>, w: &mut Window, cx: &mut App) {
        let at = |panel: &Panel, w: &Window, cx: &App| {
            let (x, y, ..) = panel.layout(w).expect("the layout").stage();
            point(px(x), px(y)) + Grips::of(panel.parameters.read(cx).values()).threshold
        };
        bench::press(panels, at, w, cx);
    }

    fn drum_bus(
        panels: &mut Panels,
        data: PanelData,
        changes: &[(u16, f64)],
        cx: &mut Context<Panels>,
    ) {
        let data = preset(
            data,
            ("Drum Bus", "Drums"),
            &[&[(RATIO, 4.)], changes].concat(),
        );
        let heard = data.values.clone();
        play(panels, data, &heard, &drums, cx);
    }

    /// Two bars, and then most of the first one again.
    fn play(
        panels: &mut Panels,
        data: PanelData,
        heard: &Values,
        sound: &Sound,
        cx: &mut Context<Panels>,
    ) {
        let (slot, key) = (data.slot, data.side_chain.is_some());
        let mut bench = Bench::new(Effect::Compressor, heard);
        panels.set_data(vec![data], cx);
        let sounds = (sound, key.then_some(&kick as &Sound));
        bench.show(8., sounds, slot, panels, cx);
        bench.at = 0;
        bench.show(3.06, sounds, slot, panels, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::bench::{Bench, RATE, drums, kick};
    use super::test_parts::{paint, parameters, peak, room, silence, tone, width};
    use super::*;
    use crate::effect_panel::family::homes::{self, Look};
    use crate::effect_panel::tests::{center, click};
    use crate::ui_tests::automation::in_each_language;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    const DEVICE: Face = Face::Fx(Effect::Compressor);
    const VCA: f64 = 2.;
    const CHARACTERS: [f64; 3] = [0., 1., VCA];

    fn values(changes: &[(u16, f64)]) -> Values {
        test_parts::values(DEVICE, changes)
    }

    #[gpui::test]
    fn another_alternative_begins_with_an_empty_history(cx: &mut TestAppContext) {
        use crate::effect_panel::family::ask_tests::Desk;
        use moss_project_model::ChangeId;
        use std::time::Duration;

        let (mut desk, _) = Desk::with(Instrument::Synth, cx);
        let slot = desk.insert(Effect::Compressor);
        let knobs = [
            (THRESHOLD, Some(-50.)),
            (RATIO, Some(10.)),
            (LOOKAHEAD, Some(5.)),
        ];
        desk.rig.turn_knobs(slot, &knobs).unwrap();
        desk.run();
        let other = desk.rig.new_alternative("Slow").unwrap();
        let device = desk.rig.effect_number(slot).unwrap();
        desk.open(slot, &COMPRESSOR, cx);

        for (closed, alternative) in [(true, ChangeId::MAIN), (false, other)] {
            desk.play();
            desk.frame(200, cx);
            desk.frame(200, cx);
            desk.own(slot, cx, |own: &Compressor| {
                assert!(own.pass.last.is_some());
                assert!(own.pass.max.is_some_and(|db| db > 0.));
                assert!(own.pass.now.is_some());
            });
            if closed {
                cx.update(|cx| {
                    desk.effects
                        .panels
                        .update(cx, |p, cx| p.close(slot.raw(), cx))
                });
            }
            // The device has played more than this window has read, even after it has gone quiet.
            desk.rig.play_for(Duration::from_millis(400));
            desk.rig.stop();
            desk.rig.play_for(Duration::from_millis(500));
            desk.rig.open_alternative(alternative).unwrap();
            cx.update(|cx| desk.effects.panels.update(cx, |p, cx| p.song_changed(cx)));
            assert_eq!(desk.rig.effect_number(slot), Some(device));

            if closed {
                desk.rig.play_for(Duration::from_secs(1));
                desk.open(slot, &COMPRESSOR, cx);
            }
            desk.frame(40, cx);
            desk.own(slot, cx, |own: &Compressor| {
                assert!(own.pass.last.is_none());
                assert!(own.pass.highest_level().is_none());
                assert!(own.pass.max.is_none());
                assert!(own.pass.now.is_none());
            });
        }

        // What the song plays before the window opens again is its own.
        cx.update(|cx| {
            desk.effects
                .panels
                .update(cx, |p, cx| p.close(slot.raw(), cx))
        });
        desk.rig.open_alternative(ChangeId::MAIN).unwrap();
        cx.update(|cx| desk.effects.panels.update(cx, |p, cx| p.song_changed(cx)));
        desk.play();
        desk.rig.play_for(Duration::from_millis(400));
        desk.rig.stop();
        desk.open(slot, &COMPRESSOR, cx);
        desk.frame(40, cx);
        desk.own(slot, cx, |own: &Compressor| {
            assert!(own.pass.last.is_some())
        });
    }

    #[test]
    fn the_curve_ends_where_the_device_plays_it() {
        for character in CHARACTERS {
            for changes in [
                vec![],
                vec![(RATIO, 30.), (KNEE, 0.), (MAKEUP, 6.)],
                vec![(THRESHOLD, -30.), (AUTO_GAIN, 1.), (MIX, 40.)],
                vec![(THRESHOLD, -40.), (RATIO, 10.), (RANGE, 9.), (KNEE, 24.)],
            ] {
                let values = with(&values(&changes), &[(CHARACTER, character)]);
                for input in [-12., -26., -50.] {
                    let mut bench = Bench::new(Effect::Compressor, &values);
                    bench.play(4 * 48_000, &tone(input), None);
                    bench.controls.meters();
                    let heard = peak(&bench.play(4_800, &tone(input), None));
                    // Opto hears the mean of a wave, too, and so another level than its peak.
                    let level = 20. * f64::from(bench.controls.meters().level).log10();
                    assert!((level - input).abs() < 0.1 || character == 1. && level < input);
                    let drawn = input + out(&values, level) - level;
                    let off = (heard - drawn).abs();
                    assert!(off < 0.2, "{values:?} {input} dB: {heard} and not {drawn}");
                }
            }
        }
    }

    /// What the window has drawn as the line of the output.
    fn green(changes: &[(u16, f64)]) -> Vec<f32> {
        let mut bench = Bench::new(Effect::Compressor, &values(changes));
        let mut window = Compressor::default();
        for _ in 0..60 {
            bench.play(1_600, &drums, Some(&kick));
            bench.tell(|news| window.hear(news, Open::default()));
        }
        let lines = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = lines.clone();
        let read = move |piece: &Piece<4>, _| {
            let runs = piece.runs().into_iter();
            let all = runs.flat_map(|run| run.columns.into_iter());
            seen.borrow_mut()
                .extend(all.map(|(_, levels)| levels[OUTPUT]));
            Vec::new()
        };
        for piece in window.pass.history.pieces((0., 0., 800., 1.), &[], read) {
            (piece.draw)(Rect::default());
        }
        lines.take()
    }

    #[test]
    fn with_listen_on_the_green_line_is_the_sound_without_listen() {
        for changes in [
            vec![(THRESHOLD, -30.), (MAKEUP, 5.)],
            vec![(THRESHOLD, -40.), (AUTO_GAIN, 1.), (MIX, 60.), (ATTACK, 1.)],
        ] {
            let sound = green(&changes);
            assert!(sound.len() > 350);
            for monitor in [LISTEN, DELTA] {
                let line = green(&[&changes[..], &[(monitor, 1.)]].concat());
                assert_eq!(line.len(), sound.len());
                let off = sound.iter().zip(&line).map(|(a, b)| (a - b).abs());
                let mut off: Vec<_> = off.collect();
                off.sort_by(f32::total_cmp);
                // Only where a hit comes in the middle of a slice one cannot know it better.
                let [nearly_all, all] = [off[off.len() * 97 / 100], off[off.len() - 1]];
                let what = format!("{monitor}: {nearly_all} and {all} dB away");
                assert!(nearly_all < 0.3 && all < 2., "{what}");
            }
        }
    }

    #[test]
    fn the_example_is_what_the_device_does_at_the_rate_of_a_song() {
        for character in CHARACTERS {
            for attack in [0.1, 0.3, 10., 200.] {
                for (release, auto) in [(5., 0.), (150., 1.), (3000., 0.)] {
                    let values = values(&[
                        (CHARACTER, character),
                        (THRESHOLD, -30.),
                        (ATTACK, attack),
                        (RELEASE, release),
                        (AUTO_RELEASE, auto),
                    ]);
                    let (quick, whole) = (example(&values, RATES), example(&values, [RATE; 2]));
                    for ((x, quick), (_, whole)) in quick.iter().zip(&whole) {
                        let off = (quick.reduction - whole.reduction).abs();
                        // One point of the picture.
                        assert!(
                            off < SEEN / HIGH,
                            "{character} {attack} {release} at {x}: {off} dB away"
                        );
                    }
                }
            }
        }
    }

    fn open<'a>(
        cx: &'a mut TestAppContext,
        changes: &[(u16, f64)],
    ) -> (Entity<Panels>, &'a mut VisualTestContext) {
        test_parts::open(cx, DEVICE, &COMPRESSOR, changes)
    }

    fn set(panels: &Entity<Panels>, changes: &[(u16, f64)], cx: &mut VisualTestContext) {
        test_parts::set(panels, DEVICE, changes, cx);
    }

    const PIECES: std::ops::Range<usize> = 1..9;
    const HEAD: usize = 9;
    const EXAMPLE_LINES: usize = 13;
    const CURVE_LINE: usize = 14;
    const POINT: usize = 15;
    const THRESHOLD_LINE: usize = 16;
    const SMALL_CURVE: usize = 17;
    const SMALL_POINT: usize = 18;
    const ALL: usize = 20;

    #[gpui::test]
    fn the_reduction_and_both_dots_follow_a_live_tone_until_it_stops(cx: &mut TestAppContext) {
        let changes = [(THRESHOLD, -24.), (ATTACK, 1.), (KNEE, 0.)];
        let (panels, cx) = open(cx, &changes);
        let mut bench = Bench::new(Effect::Compressor, &values(&changes));
        let show = |bench: &Bench, cx: &mut VisualTestContext| {
            panels.update(cx, |p, cx| bench.tell(|news| p.hear(7, news, cx)));
            paint(cx);
            assert!(cx.debug_bounds("reduction").is_some());
            cx.read(|cx| {
                let panel = panels.read(cx).get(7).unwrap().panel.read(cx);
                let live = panel.family.as_ref().unwrap().1.read(cx);
                assert!(!live.shown().song.is_playing);
                let number = panel
                    .own::<Compressor>(cx)
                    .pass
                    .now
                    .as_ref()
                    .map(|now| now.most);
                let dots = [POINT, SMALL_POINT]
                    .map(|id| (!live.kept.shapes(id).is_empty()).then(|| live.kept.made_of(id)[0]));
                (number, dots)
            })
        };
        let mut before = 0.;
        for db in [-12., -6.] {
            bench.stand(9_600, &tone(db));
            let (number, dots) = show(&bench, cx);
            let reduction = number.unwrap();
            assert!(reduction > before + 2.);
            before = reduction;
            assert!(dots.into_iter().all(|dot| (dot.unwrap() - db).abs() < 0.1));
        }
        bench.stand(9_600, &silence);
        assert_eq!(show(&bench, cx), (None, [None; 2]));
    }

    #[gpui::test]
    fn only_the_beat_of_now_is_drawn_again_and_at_rest_nothing(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[]);
        let live = cx.read(|cx| {
            let panel = panels.read(cx).get(7).unwrap().panel.read(cx);
            panel.family.as_ref().unwrap().1.clone()
        });
        let mut before = [0; ALL];
        // Which pictures were made since the last time.
        let mut made = |cx: &mut VisualTestContext| -> Vec<usize> {
            paint(cx);
            let kept = |n| cx.read(|cx| live.read(cx).kept.times_made(n));
            assert_eq!(kept(ALL), 0);
            let now = std::array::from_fn(kept);
            let last = std::mem::replace(&mut before, now);
            (0..ALL).filter(|&n| now[n] != last[n]).collect()
        };
        assert_eq!(made(cx).len(), ALL);
        // Nobody plays: one number makes the pictures that show it, and no other.
        set(&panels, &[(ATTACK, 30.)], cx);
        assert_eq!(made(cx), [EXAMPLE_LINES]);
        set(&panels, &[(ATTACK, 30.), (THRESHOLD, -30.)], cx);
        let curves = [EXAMPLE_LINES, CURVE_LINE, THRESHOLD_LINE, SMALL_CURVE];
        assert_eq!(made(cx), curves);

        let values = values(&[(ATTACK, 30.), (THRESHOLD, -30.)]);
        let mut bench = Bench::new(Effect::Compressor, &values);
        let tell = |bench: &Bench, cx: &mut VisualTestContext| {
            panels.update(cx, |p, cx| bench.tell(|news| p.hear(7, news, cx)));
        };
        tell(&bench, cx);
        let history: Vec<_> = (0..HEAD).collect();
        assert_eq!(made(cx), history, "it has bars now, and stands");
        // As the song begins, all of the history has its colors back.
        bench.at = 5 * 6_000;
        bench.play(1_600, &tone(-12.), None);
        tell(&bench, cx);
        let all: Vec<_> = PIECES.chain([HEAD, POINT, SMALL_POINT]).collect();
        assert_eq!(made(cx), all);
        bench.play(1_600, &tone(-20.), None);
        tell(&bench, cx);
        assert_eq!(made(cx), [2, HEAD, POINT, SMALL_POINT]);
        bench.stand(9_600, &silence);
        tell(&bench, cx);
        assert_eq!(made(cx), all);
        for _ in 0..10 {
            bench.stand(1_600, &silence);
            tell(&bench, cx);
            assert!(made(cx).is_empty());
        }
        assert_eq!(cx.update(|w, cx| w.simulate_next_frame(cx)), 0);
    }

    fn grip(id: u16) -> &'static str {
        format!("compressor-{id}").leak()
    }

    const GRIPS: [(u16, Way); 5] = [
        (THRESHOLD, Way::Up),
        (ATTACK, Way::Across),
        (RELEASE, Way::Across),
        (KNEE, Way::Across),
        (RATIO, Way::Up),
    ];

    #[gpui::test]
    fn every_grip_stays_under_the_hand(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[]);
        let params = parameters(&panels, cx);
        let none = Modifiers::none();
        for character in CHARACTERS {
            for (auto_gain, mix) in [(0., 100.), (1., 100.), (0., 50.), (1., 50.)] {
                let base = [
                    (CHARACTER, character),
                    (AUTO_GAIN, auto_gain),
                    (MIX, mix),
                    (THRESHOLD, -40.),
                    (RATIO, 2.),
                    (KNEE, 12.),
                    (ATTACK, 0.2),
                    (RELEASE, 8.),
                ];
                for (id, way) in GRIPS {
                    for by in [5., -5., 20., -20., 60.] {
                        set(&panels, &base, cx);
                        let before = cx.read(|cx| params.read(cx).values().clone());
                        let from = center(cx, grip(id));
                        let way = match way {
                            Way::Up => point(px(0.), px(by)),
                            _ => point(px(by), px(0.)),
                        };
                        cx.simulate_mouse_down(from, MouseButton::Left, none);
                        cx.simulate_mouse_move(from + way, MouseButton::Left, none);
                        paint(cx);
                        // It follows its own way. Knee goes along the curve at the same time.
                        let off = center(cx, grip(id)) - from - way;
                        let off = if way.x == px(0.) { off.y } else { off.x }.abs();
                        let now = cx.read(|cx| params.read(cx).values().clone());
                        cx.simulate_mouse_up(from + way, MouseButton::Left, none);
                        let what = format!("{id} by {by}, {character} {auto_gain} {mix}");
                        let turned = now.iter().filter(|(id, value)| before[id] != **value);
                        let turned: Vec<_> = turned.map(|(id, _)| *id).collect();
                        assert_eq!(turned, [id], "{what}");
                        let knob = Effect::Compressor.parameter(id).unwrap();
                        let is_at_its_end = [-1e9, 1e9].map(|end| knob.clamp(end)).contains(&now[&id])
                            // An Opto has a knee of its own below that.
                            || id == KNEE && character == 1. && now[&id] < 10.;
                        assert!(off < px(1.) || is_at_its_end, "{what}: {off:?} away");
                    }
                }
            }
        }
    }

    #[gpui::test]
    fn a_pull_that_escape_ends_leaves_no_step(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[]);
        let params = parameters(&panels, cx);
        let none = Modifiers::none();
        let before = cx.read(|cx| params.read(cx).values().clone());
        for (id, _) in GRIPS {
            let mut events = cx.events(&panels);
            let from = center(cx, grip(id));
            let to = from + point(px(-7.), px(7.));
            cx.simulate_mouse_down(from, MouseButton::Left, none);
            cx.simulate_mouse_move(to, MouseButton::Left, none);
            assert_ne!(cx.read(|cx| params.read(cx).value(id)), before[&id]);
            panels.update(cx, |panels, cx| assert!(panels.escape(cx)));
            cx.simulate_mouse_up(to, MouseButton::Left, none);
            paint(cx);
            assert_eq!(cx.read(|cx| params.read(cx).values().clone()), before);
            let mut last = None;
            while let Ok(event) = events.try_recv() {
                let ends = matches!(&event, PanelEvent::Turn { finished: true, .. });
                assert!(!ends, "{event:?} would be a step");
                last = Some(event);
            }
            let given_up = PanelEvent::LetGo {
                slot: 7,
                knobs: vec![id],
            };
            assert_eq!(last, Some(given_up));
        }
    }

    #[test]
    fn the_grips_of_each_preset_leave_each_other_room() {
        for preset in DEVICE.presets() {
            let at = Grips::of(&values(
                &preset
                    .to_sound()
                    .unwrap()
                    .knobs
                    .into_iter()
                    .collect::<Vec<_>>(),
            ));
            let all = [at.threshold, at.attack, at.release, at.knee, at.ratio];
            for (n, a) in all.iter().enumerate() {
                for b in &all[n + 1..] {
                    let away = *a - *b;
                    let is_free = away.x.abs() >= px(24.) || away.y.abs() >= px(24.);
                    assert!(is_free, "{}: {a:?} and {b:?}", preset.name);
                }
            }
        }
    }

    fn looks() -> [Look; 2] {
        [&[][..], &[(FILTER, 1.)]].map(|values| Look {
            values,
            ..Look::default()
        })
    }

    #[gpui::test]
    fn every_number_of_the_compressor_stands_once_in_its_window(cx: &mut TestAppContext) {
        const TEST: &str = "effect_panel::dynamics::compressor::tests::every_number_of_the_compressor_stands_once_in_its_window";
        homes::every_number_has_one_home(TEST, DEVICE, &COMPRESSOR, &looks(), cx);
    }

    #[gpui::test]
    fn nothing_of_the_compressor_vanishes_without_retina(cx: &mut TestAppContext) {
        homes::nothing_vanishes_without_retina(DEVICE, &COMPRESSOR, &looks(), cx);
    }

    /// The window of a test has no font. So a Latin letter counts as 0.6 of the size, which is more
    /// than most words need, and a Chinese one as all of it.
    #[gpui::test]
    fn the_words_fit_in_both_languages(cx: &mut TestAppContext) {
        const TEST: &str =
            "effect_panel::dynamics::compressor::tests::the_words_fit_in_both_languages";
        if !in_each_language(TEST, &["en", "zh-Hans"]) {
            return;
        }
        let (panels, cx) = open(cx, &[(FILTER, 1.), (RANGE, 59.9)]);
        let params = parameters(&panels, cx);
        let longest = |id: u16| {
            let knob = Effect::Compressor.parameter(id).unwrap();
            let numbers = [-1e9, 1e9, 12.34, 99.94, 456.7, 1234.5, 12_345.6];
            numbers.into_iter().fold(0_f32, |most, number| {
                most.max(width(&short(knob, knob.clamp(number)), 11.))
            })
        };
        let mut tight = Vec::new();
        let mut fits = |what: &str, needed: f32, room: f32| {
            if needed > room {
                tight.push(format!("{what} needs {needed} and has {room}"));
            }
        };
        // A field has its name, its longest number, space around them and perhaps a triangle.
        for id in [RANGE, HOLD, LOW_CUT, LINK, LOOKAHEAD] {
            let knob = Effect::Compressor.parameter(id).unwrap();
            let name = cx.read(|cx| params.read(cx).name(id).to_string());
            let name = width(&name, 11.) + 4.;
            let triangle = if knob.items().is_some() { 15. } else { 0. };
            let field = room(&format!("knob-{id}"), cx) - 12.;
            let needed = name + longest(id) + triangle;
            fits(&format!("the field {id}"), needed, field);
        }
        // The name, the longest filter with its triangle, and the frequency with a line before it.
        let filter = width(t!("Filter 2"), 11.) + longest(FILTER) + longest(FREQUENCY);
        let field = room("knob-21", cx) + room("knob-22", cx);
        fits("the filter", filter + 39., field);
        for (button, name, sign) in [
            ("tab-10-0", t!("Peak"), 0.),
            ("tab-10-1", t!("RMS"), 0.),
            ("tab-20-0", t!("Digital"), 0.),
            ("tab-20-1", t!("Opto"), 0.),
            ("tab-20-2", t!("VCA"), 0.),
            ("knob-5", t!("Auto Release"), 0.),
            ("knob-7", t!("Auto Gain"), 0.),
            ("match", t!("Match Loudness"), 0.),
            ("match", "5 / 5 s", 0.),
            ("knob-23", t!("Listen"), 20.),
            ("knob-28", t!("Delta"), 0.),
        ] {
            // Its corners are round, so it needs four points at each side.
            let needed = width(name, 11.) + sign;
            fits(name, needed, room(button, cx) - 8.);
        }
        for (name, size, room) in [
            (t!("Character"), 13., 72.),
            (t!("Detector"), 13., 72.),
            (t!("Example"), 11., EXAMPLE),
        ] {
            fits(name, width(name, size), room);
        }
        // With its cross, up to the reduction.
        let all = moss_project_session::MatchLoudness::SECONDS;
        let listening = width(&t!("Listening {n} / {all} s", n = all, all), 11.);
        let row = reduction_frame(LAYOUT).0 - 8. - LAYOUT.stage_end().0;
        fits("how far it is", listening + 40., row);
        let max = width(t!("Max"), 12.) + width("−60.0 dB", 12.);
        fits("Max with its number", max + 12., 101.);
        // The words below the history stand a quarter apart.
        let bar = width(&format!("{} 99", t!("Bar")), 11.);
        fits("a bar", bar, PAST / 8.);
        assert!(tight.is_empty(), "\n{}", tight.join("\n"));
    }

    #[test]
    fn a_field_shows_three_digits_of_a_long_number() {
        let says = |id, value| short(Effect::Compressor.parameter(id).unwrap(), value);
        assert_eq!(says(HOLD, 456.7), "457 ms");
        assert_eq!(says(HOLD, 45.6), "45.6 ms");
        assert_eq!(says(LOW_CUT, 60.), "60 Hz");
        assert_eq!(says(FREQUENCY, 12_345.6), "12.3 kHz");
        assert_eq!(says(THRESHOLD, -23.5), "−23.5 dB");
    }

    #[test]
    fn the_word_of_range_covers_neither_its_line_nor_the_legend() {
        for line in 0..=HIGH as i32 {
            let line = line as f32;
            let middle = range_middle(line, HIGH);
            assert!((middle - line).abs() >= 9., "{line}: {middle}");
            assert!(middle + 8. <= HIGH - LEGEND, "{line}: {middle}");
        }
    }

    #[gpui::test]
    fn a_filter_that_is_off_shows_no_frequency(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[]);
        assert!(cx.debug_bounds("knob-22").is_none());
        set(&panels, &[(FILTER, 1.)], cx);
        assert!(cx.debug_bounds("knob-22").is_some());
    }

    /// At each number, also of those on buttons and tabs. Its grip is violet by the same note.
    #[cfg(feature = "capture")]
    #[gpui::test]
    fn the_hand_of_somebody_else_stands_at_every_number(cx: &mut TestAppContext) {
        let (panels, cx) = test_parts::open(cx, DEVICE, &captures::ALL_OTHERS, &[]);
        set(&panels, &[(FILTER, 1.)], cx);
        for knob in Effect::Compressor.parameters() {
            let hand = format!("hand-{}", knob.id).leak();
            assert!(cx.debug_bounds(hand).is_some(), "{} has none", knob.name);
        }
    }

    #[gpui::test]
    fn who_matches_the_loudness_sees_how_far_it_is_and_why_it_fails(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[]);
        let mut events = cx.events(&panels);
        let mut click = |key: &'static str, cx: &mut VisualTestContext| {
            click(cx, key);
            events.try_recv().ok()
        };
        let say = |listening: Option<Listening>, cx: &mut VisualTestContext| {
            panels.update(cx, |panels, cx| panels.set_listening(7, listening, cx));
            paint(cx);
        };
        let has = |key: &'static str, cx: &mut VisualTestContext| cx.debug_bounds(key).is_some();
        let (starts, ends) = (
            Some(PanelEvent::MatchLoudness { slot: 7 }),
            Some(PanelEvent::StopListening { slot: 7 }),
        );
        assert_eq!(click("match", cx), starts);
        say(Some(Listening::Heard(3, 5)), cx);
        assert_eq!(click("match", cx), ends);
        assert_eq!(click("listening", cx), ends);
        // What everybody hears is more important, and then the button says how far it is.
        set(&panels, &[(DELTA, 1.)], cx);
        assert!(has("monitor-notice", cx) && !has("listening", cx));
        // Why it has failed stands nowhere else.
        say(Some(Listening::Failed("Play the part first.".into())), cx);
        assert!(has("listening", cx) && !has("monitor-notice", cx));
        assert_eq!(click("match", cx), starts);
        assert_eq!(click("listening", cx), ends);
        say(None, cx);
        assert!(has("monitor-notice", cx));
    }

    /// Here every text has one line, so only a real picture shows that it lies over the grips.
    #[gpui::test]
    fn a_long_reason_leaves_the_reduction_free(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[]);
        let why = "The Compressor has heard nothing. Play a part with sound, while it is on and its track is not frozen.";
        panels.update(cx, |panels, cx| {
            panels.set_listening(7, Some(Listening::Failed(why.into())), cx);
        });
        paint(cx);
        let reduction = cx.debug_bounds("max").unwrap().left() - px(129.);
        assert!(cx.debug_bounds("listening").unwrap().right() <= reduction);
    }

    #[gpui::test]
    fn a_click_on_max_and_on_the_notice_begins_anew(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[(LISTEN, 1.), (DELTA, 1.)]);
        let params = parameters(&panels, cx);
        let max = |cx: &mut VisualTestContext| {
            cx.read(|cx| {
                let panel = panels.read(cx).get(7).unwrap().panel.read(cx);
                panel.own::<Compressor>(cx).pass.max
            })
        };
        let values = values(&[(THRESHOLD, -30.), (LISTEN, 1.), (DELTA, 1.)]);
        let mut bench = Bench::new(Effect::Compressor, &values);
        panels.update(cx, |p, cx| {
            bench.show(0.5, (&tone(-6.), None), 7, p, cx);
        });
        paint(cx);
        assert!(max(cx).unwrap() > 5.);
        click(cx, "max");
        assert_eq!(max(cx), None);

        let notice = cx.debug_bounds("monitor-notice").unwrap();
        let cross = point(notice.right() - px(17.), notice.center().y);
        cx.simulate_click(cross, Modifiers::none());
        paint(cx);
        let heard = [LISTEN, DELTA].map(|id| cx.read(|cx| params.read(cx).value(id)));
        assert_eq!(heard, [0., 0.]);
        assert!(cx.debug_bounds("monitor-notice").is_none());
    }

    #[test]
    fn levels_are_joined_by_a_straight_line_in_decibels() {
        struct TwoSlices;

        impl Ask for TwoSlices {
            fn slices(&self, _: &mut u64) -> Vec<(Option<f64>, EffectSlice)> {
                vec![
                    (
                        Some(0.005),
                        EffectSlice {
                            input: 0.1,
                            ..EffectSlice::default()
                        },
                    ),
                    (
                        Some(0.045),
                        EffectSlice {
                            input: 1.,
                            ..EffectSlice::default()
                        },
                    ),
                ]
            }
        }

        let mut compressor = Compressor::default();
        let heard = BTreeMap::new();
        let news = News {
            song: Song {
                beat: 0.045,
                bpm: 120.,
                rate: 24_000.,
                is_playing: true,
            },
            ask: &TwoSlices,
            ..News::quiet(&heard)
        };
        compressor.hear(&news, Open::default());
        let levels = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = levels.clone();
        let read = move |piece: &Piece<4>, _| {
            let runs = piece.runs();
            let columns = runs.iter().flat_map(|run| &run.columns);
            seen.borrow_mut()
                .extend(columns.map(|(_, levels)| levels[INPUT].round()));
            Vec::new()
        };
        let pieces = compressor
            .pass
            .history
            .pieces((0., 0., 800., 10.), &[], read);
        (pieces[0].draw)(Rect::default());
        assert_eq!(*levels.borrow(), [-20., -15., -10., -5., 0.]);
    }

    #[gpui::test]
    fn the_browser_below_leaves_the_reduction_in_sight(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[]);
        let panel = cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone());
        cx.update(|w, cx| panel.update(cx, |p, cx| p.search(w, cx)));
        paint(cx);
        assert!(cx.read(|cx| panel.read(cx).is_browsing()));
        let reduction = cx.debug_bounds("reduction").unwrap();
        let browser = cx.debug_bounds("search-presets").unwrap();
        // The browser begins eight points above its search.
        assert!(reduction.bottom() <= browser.top() - px(8.));
    }

    #[gpui::test]
    fn a_switch_and_one_button_of_a_row_each_turn_their_number(cx: &mut TestAppContext) {
        let (panels, cx) = open(cx, &[(CHARACTER, 0.), (AUTO_RELEASE, 0.)]);
        let mut events = cx.events(&panels);
        for (button, turned) in [
            ("knob-5", (AUTO_RELEASE, 1.)),
            ("tab-20-1", (CHARACTER, 1.)),
        ] {
            click(cx, button);
            let Ok(PanelEvent::Turn { knobs, .. }) = events.try_recv() else {
                panic!("{button} should turn a number")
            };
            assert_eq!(knobs, [turned]);
        }
    }

    #[gpui::test]
    fn a_line_is_a_grip_along_its_whole_width(cx: &mut TestAppContext) {
        let (view, cx) = open(cx, &[(THRESHOLD, -24.)]);
        let params = parameters(&view, cx);
        let line = cx.debug_bounds(grip(THRESHOLD)).unwrap();
        assert_eq!(line.size, size(px(RIGHT - LEFT), px(15.)));
        let threshold = |cx: &mut VisualTestContext| cx.read(|cx| params.read(cx).value(THRESHOLD));
        let left = MouseButton::Left;
        let none = Modifiers::none();
        let middle = line.center().y;
        let places = [
            (line.left() + px(2.), middle, true),
            (line.center().x, middle - px(6.), true),
            (line.right() - px(2.), middle + px(6.), true),
            (line.center().x, middle - px(8.), false),
            (line.center().x, middle + px(8.), false),
        ];
        for (x, y, is_on_it) in places {
            let before = threshold(cx);
            let at = point(x, y);
            cx.simulate_mouse_down(at, left, none);
            cx.simulate_mouse_move(at + point(px(0.), px(10.)), left, none);
            let is_pulled = threshold(cx) < before;
            params.update(cx, |params, cx| params.escape(cx));
            cx.simulate_mouse_up(at, left, none);
            paint(cx);
            assert_eq!(is_pulled, is_on_it, "at {at:?}");
            assert_eq!(threshold(cx), before);
        }
    }
}
