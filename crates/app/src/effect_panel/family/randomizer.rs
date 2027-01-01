//! Randomizer shows where the example notes land and how far its four amounts can move them.

use super::*;
use live::{Picture, Wants};
use look::{Ring::*, Slot, signal};
use moss_project_model::{
    MidiChain, MidiEffect, PlayNote, TICKS_PER_QUARTER, TICKS_PER_SHOWN_TICK, Ticks,
};
use parts::notes::{example_key, range_card, range_picture, ticks_note};
use parts::strikes::State;
use parts::{Frame, heading, placed};
use sketch::{Ink, Sketch};

#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures;
mod pictures;
#[cfg(test)]
mod tests;

const EFFECT: MidiEffect = MidiEffect::Randomizer;
const PITCH: u16 = 3050;
const VELOCITY: u16 = 3051;
const DELAY: u16 = 3052;
const SEED: u16 = 3053;
const CHANCE: u16 = 4384;
const TIMING: u16 = 4385;
const TOUCH: u16 = 4386;
const EVERY: u16 = 4387;
const LOW: u16 = 4388;
const HIGH: u16 = 4389;
const RANGE: [u16; 2] = [LOW, HIGH];
const AMOUNTS: [u16; 4] = [TIMING, TOUCH, DELAY, VELOCITY];
const INPUTS: [u8; 16] = [
    95, 56, 72, 58, 86, 54, 66, 51, 99, 58, 76, 62, 88, 49, 71, 57,
];

const STEP: Ticks = TICKS_PER_QUARTER / 4;
const LENGTH: Ticks = 5 * STEP / 8;
const LATEST: Ticks = (960 + 4 * 60) * TICKS_PER_SHOWN_TICK;
const TIME_SCALE: &str = "time";
const VELOCITY_SCALE: &str = "velocity";

/// Leave 202 points for the readout beside the preset controls.
const LAYOUT: Layout = Layout::NARROW.with_preset_width(302.);

pub(super) const RANDOMIZER: Family = Family {
    sizes: |_| &[LAYOUT],
    title: |_, _, _| Vec::new(),
    aside: |_| None,
    stage,
    cards,
    notes,
    live: || Box::<Randomizer>::default(),
    sketch,
    own: None,
};

fn number(values: &BTreeMap<u16, f64>, id: u16) -> i32 {
    midi::number(EFFECT, values, id)
}

fn key_range(values: &BTreeMap<u16, f64>) -> std::ops::RangeInclusive<u8> {
    let [low, high] = RANGE.map(|id| number(values, id) as u8);
    low..=high
}

fn tempo(bpm: f64) -> f64 {
    if bpm > 0. { bpm } else { 120. }
}

fn ms_per_tick(bpm: f64) -> f64 {
    60_000. / (tempo(bpm) * (TICKS_PER_QUARTER / TICKS_PER_SHOWN_TICK) as f64)
}

fn shown_ticks(ticks: Ticks) -> f32 {
    ticks as f32 / TICKS_PER_SHOWN_TICK as f32
}

fn example(values: &BTreeMap<u16, f64>) -> [PlayNote; 16] {
    let range = key_range(values);
    let key = example_key(*range.start(), *range.end());
    std::array::from_fn(|n| {
        let start = n as Ticks * STEP;
        PlayNote {
            start,
            end: start + LENGTH,
            key,
            velocity: INPUTS[n],
            hold: Default::default(),
        }
    })
}

#[derive(Clone, Copy)]
struct Throw {
    input: u8,
    key: u8,
    out: Option<Out>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Out {
    key: u8,
    velocity: u8,
    delay: Ticks,
}

impl Throw {
    fn change(self, out: Out) -> i16 {
        i16::from(out.velocity) - i16::from(self.input)
    }

    fn pitch(self, out: Out) -> i16 {
        i16::from(out.key) - i16::from(self.key)
    }
}

struct Dice {
    chain: MidiChain,
    throws: [Throw; 16],
}

impl Dice {
    fn new(chain: MidiChain, values: &BTreeMap<u16, f64>, mut asked: impl FnMut()) -> Self {
        let throws = example(values).map(|note| {
            // Each answer belongs to one input even if delays overtake each other.
            asked();
            let out = chain
                .clone()
                .plays(std::slice::from_ref(&note), note.end + LATEST + 1)
                .into_iter()
                .next()
                .filter(|out| out.key <= 127)
                .map(|out| Out {
                    key: out.key,
                    velocity: out.velocity,
                    delay: out.start - note.start,
                });
            Throw {
                input: note.velocity,
                key: note.key,
                out,
            }
        });
        Self { chain, throws }
    }
}

#[derive(Default)]
struct Randomizer {
    dice: Option<Dice>,
    bpm: f64,
    /// How late a note can be now, and how late it could be when a hand took a grip.
    latest: i32,
    latest_at_press: Option<i32>,
    #[cfg(test)]
    answers: usize,
}

impl Randomizer {
    fn state(&self, _on: bool) -> State {
        State::Example
    }

    fn throws(&self, _state: State) -> &[Throw] {
        self.dice.as_ref().map_or(&[], |dice| &dice.throws)
    }
}

fn extent(values: &BTreeMap<u16, f64>) -> i32 {
    4 * number(values, TIMING) + number(values, DELAY)
}

/// A curve can play something else than what is set, and a grip stands on what is set.
fn both<'a>(shown: &Shown<'a>) -> [&'a BTreeMap<u16, f64>; 2] {
    [shown.heard, shown.values]
}

fn time_scale(extent: i32, bpm: f64) -> f32 {
    let ticks_per_minute = tempo(bpm) * (TICKS_PER_QUARTER / TICKS_PER_SHOWN_TICK) as f64;
    let longest = f64::from(extent) * 60_000. / ticks_per_minute;
    [5., 10., 25., 50., 100., 250., 500., 1000., 2000., 4000.]
        .into_iter()
        .find(|&ms| f64::from(ms) >= longest)
        .unwrap_or(4000.)
}

impl Alive for Randomizer {
    fn holding(&mut self, grip: Option<u16>, _: bool) {
        self.latest_at_press = grip.map(|_| self.latest_at_press.unwrap_or(self.latest));
    }

    fn hear(&mut self, news: &News, _: Open) -> Wants {
        let chain = news
            .ask
            .chain()
            .unwrap_or_else(|| MidiChain::alone(EFFECT, news.heard))
            .with_knobs(news.heard);
        let changed = self.dice.as_ref().is_none_or(|dice| dice.chain != chain);
        if changed {
            let dice = Dice::new(chain, news.heard, || {
                #[cfg(test)]
                {
                    self.answers += 1;
                }
            });
            self.dice = Some(dice);
        }
        self.latest = extent(news.heard);
        let bpm = tempo(news.song.bpm);
        let tempo_changed = std::mem::replace(&mut self.bpm, bpm) != bpm;
        let changed = changed || tempo_changed;
        Wants {
            pictures: changed,
            controls: changed,
        }
    }

    fn scales(&self, shown: &Shown) -> Vec<(&'static str, f32)> {
        let latest = both(shown).map(extent).into_iter().max().unwrap_or(0);
        let time = time_scale(latest, shown.song.bpm);
        let furthest = self
            .throws(self.state(shown.is_on))
            .iter()
            .filter_map(|throw| throw.out.map(|out| throw.change(out).abs()))
            .max()
            .unwrap_or(0);
        let spread = both(shown)
            .map(|values| {
                1.25 * number(values, VELOCITY) as f32 + 2.5 * number(values, TOUCH) as f32
            })
            .into_iter()
            .fold(0., f32::max);
        let velocity = (4. * (spread.max(f32::from(furthest)) / 4.).ceil()).clamp(12., 128.);
        vec![(TIME_SCALE, time), (VELOCITY_SCALE, velocity)]
    }

    fn grounds(&self, layout: Layout) -> Vec<Frame> {
        card_frames(layout).into()
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let throws = self.throws(self.state(shown.is_on));
        let [keys, random] = card_frames(layout);
        vec![
            pictures::plot(throws, shown),
            range_picture(shown, keys, RANGE, Vec::new()),
            pictures::card(throws, shown.is_on, random),
        ]
    }

    fn words(&self, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        let state = self.state(shown.is_on);
        pictures::words(self.throws(state), state, shown, layout)
    }
}

fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let bpm = tempo(shown.song.bpm);
    let mut notes: BTreeMap<_, _> = [TIMING, DELAY]
        .map(|id| (id, ticks_note(f64::from(number(shown.values, id)), bpm)))
        .into();
    let pitch = number(shown.values, PITCH);
    notes.entry(PITCH).or_default().says = Some(t!("{value} st", value = pitch));
    let chance = number(shown.heard, CHANCE);
    let has_variation = [PITCH, VELOCITY, DELAY, TIMING, TOUCH]
        .into_iter()
        .any(|id| number(shown.heard, id) != 0);

    if key_range(shown.heard).is_empty() {
        for id in [PITCH, VELOCITY, DELAY, SEED, CHANCE, TIMING, TOUCH, EVERY] {
            notes.entry(id).or_default().quiet = Some(t!("The key range is empty"));
        }
    } else if chance == 0 {
        for id in [PITCH, VELOCITY, DELAY, SEED, TIMING, TOUCH, EVERY] {
            notes.entry(id).or_default().quiet = Some(t!("Works when Chance is above 0 %"));
        }
    } else if chance == 100 && !has_variation {
        for id in [SEED, EVERY] {
            notes.entry(id).or_default().quiet = Some(t!("Works when something is left to chance"));
        }
    }
    notes
}

fn stage(panel: &Panel, _: Layout, cx: &Context<Panel>) -> Div {
    let (_, live) = panel.family.as_ref().expect("the Randomizer window");
    let shown = live.read(cx).shown();
    let own = shown.own::<Randomizer>();
    let throws = own.throws(own.state(shown.is_on));
    let field = pictures::Field::new(
        &shown,
        panel.scale(TIME_SCALE, cx),
        panel.scale(VELOCITY_SCALE, cx),
    );
    pictures::description().child(pictures::grips(
        panel.parameters.read(cx),
        throws,
        &shown,
        field,
    ))
}

fn card_frames(layout: Layout) -> [Frame; 2] {
    Layout::split(layout.cards(), Some([224., 304.]))
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let [keys, random] = card_frames(layout);
    let knobs = [
        Slot::new(TIMING, Large).wide(126.),
        Slot::new(TOUCH, Large).wide(120.),
        Slot::new(CHANCE, Middle).wide(86.),
        Slot::new(VELOCITY, Middle).wide(122.),
        Slot::new(PITCH, Small).wide(82.).level(),
    ];
    div()
        .child(look::knob_row(
            layout.knobs(),
            n!("Randomizer"),
            params,
            !panel.data.bypassed,
            knobs,
        ))
        .child(range_card(params, keys, RANGE, &[]))
        .child(
            look::open_card(random, n!("Random"))
                .child(placed((8., 8., 60., 20.)).child(heading(t!("Random"))))
                .child(placed((76., 9., 220., 24.)).child(look::datum(params, EVERY)))
                .child(placed((76., 39., 99., 24.)).child(look::datum(params, DELAY)))
                .child(placed((179., 39., 89., 24.)).child(look::datum(params, SEED)))
                .child(placed((272., 39., 24., 24.)).child(look::die(panel, SEED, cx))),
        )
}

fn sketch(values: &BTreeMap<u16, f64>, (width, height): (f32, f32)) -> Sketch {
    let dice = Dice::new(MidiChain::alone(EFFECT, values), values, || {});
    let places = dice
        .throws
        .into_iter()
        .enumerate()
        .map(|(n, throw)| {
            let sum = throw.out.map_or(-1., |out| {
                f32::from(throw.change(out)) / 32.
                    + f32::from(throw.pitch(out)) / 12.
                    + shown_ticks(out.delay) / 192.
            });
            (
                width * n as f32 / 15.,
                height * (1. - sum.clamp(-1., 1.)) / 2.,
            )
        })
        .collect();
    Sketch::default().line(places, 1.2, Ink::Front)
}
