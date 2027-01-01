//! Randomizer shows where notes land and how far its four amounts can move them.

use super::*;
use live::{Picture, Wants};
use look::{Ring::*, Slot, signal};
use moss_project_model::{
    MidiChain, MidiEffect, PlayNote, TICKS_PER_QUARTER, TICKS_PER_SHOWN_TICK, Ticks,
};
use parts::notes::{example_key, range_card, range_picture, ticks_note};
use parts::strikes::{Down, State, Strikes};
use parts::{Frame, heading, placed};
use sketch::{Ink, Sketch};
use std::ops::RangeInclusive;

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
pub(super) const TIMING: u16 = 4385;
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
const REACH: Ticks = LATEST + LENGTH + 1;
const TIME_SCALE: &str = "time";
const VELOCITY_SCALE: &str = "velocity";

/// Leave 210 points for the readout beside the preset controls.
const LAYOUT: Layout = Layout::NARROW.with_preset_width(294.);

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

fn key_range(values: &BTreeMap<u16, f64>) -> RangeInclusive<u8> {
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
    tick: Ticks,
    out: Option<Out>,
    pass: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Out {
    key: u8,
    velocity: u8,
    delay: Ticks,
}

impl Throw {
    fn new(note: Down, out: Option<&PlayNote>, range: &RangeInclusive<u8>) -> Self {
        let mut throw = Self {
            input: note.velocity,
            key: note.key,
            tick: note.tick,
            out: None,
            pass: !range.contains(&note.key),
        };
        throw.take(out);
        throw
    }

    fn take(&mut self, out: Option<&PlayNote>) {
        self.out = out.map(|out| Out {
            key: out.key,
            velocity: out.velocity,
            delay: out.start - self.tick,
        });
    }

    fn passes(self) -> bool {
        self.pass
            && self
                .out
                .is_some_and(|out| (out.key, out.velocity, out.delay) == (self.key, self.input, 0))
    }

    fn ask(&mut self, chain: &MidiChain) {
        let end = self.tick + LENGTH;
        let note = PlayNote {
            start: self.tick,
            end,
            key: self.key,
            velocity: self.input,
            hold: Default::default(),
        };
        self.take(chain.clone().plays(&[note], self.tick + REACH).first());
    }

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
        let range = key_range(values);
        let throws = example(values).map(|note| {
            // Each answer belongs to one input even if delays overtake each other.
            asked();
            let input = Down {
                key: note.key,
                velocity: note.velocity,
                tick: note.start,
            };
            let mut throw = Throw::new(input, None, &range);
            throw.ask(&chain);
            throw
        });
        Self { chain, throws }
    }
}

struct Randomizer {
    dice: Option<Dice>,
    chain: Option<MidiChain>,
    strikes: Strikes,
    played: Vec<Throw>,
    range: RangeInclusive<u8>,
    bpm: f64,
    /// How late a note can be now, and how late it could be when a hand took a grip.
    latest: i32,
    latest_at_press: Option<i32>,
    #[cfg(test)]
    answers: usize,
}

impl Default for Randomizer {
    fn default() -> Self {
        Self {
            dice: None,
            chain: None,
            strikes: Strikes::new(REACH),
            played: Vec::with_capacity(INPUTS.len()),
            range: 0..=127,
            bpm: 0.,
            latest: 0,
            latest_at_press: None,
            #[cfg(test)]
            answers: 0,
        }
    }
}

impl Randomizer {
    fn state(&self, on: bool) -> State {
        if on && !self.played.is_empty() {
            self.strikes.state()
        } else {
            State::Example
        }
    }

    fn throws(&self, state: State) -> &[Throw] {
        match state {
            State::Example => self.dice.as_ref().map_or(&[], |dice| &dice.throws),
            State::Playing | State::LastPlayed => &self.played,
        }
    }

    fn keys(&self, state: State) -> Vec<u8> {
        let notes = match state {
            State::Example => {
                return self
                    .throws(state)
                    .first()
                    .map(|throw| throw.key)
                    .into_iter()
                    .collect();
            }
            State::Playing if self.strikes.held.is_empty() => &self.strikes.sounds,
            State::Playing => &self.strikes.held,
            State::LastPlayed => &self.strikes.chord,
        };
        let mut keys: Vec<_> = notes.iter().map(|note| note.key).collect();
        keys.sort_unstable();
        keys
    }

    fn lit(&self, throw: Throw) -> bool {
        throw.out.is_some_and(|out| {
            self.strikes
                .sounds
                .iter()
                .any(|note| note.key == out.key && note.tick == throw.tick + out.delay)
        })
    }

    fn latest_shown(&self, state: State) -> i32 {
        self.throws(state)
            .iter()
            .filter_map(|throw| {
                throw
                    .out
                    .map(|out| (out.delay / TICKS_PER_SHOWN_TICK) as i32)
            })
            .fold(self.latest, i32::max)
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
    fn forget(&mut self) {
        self.strikes.forget();
        self.played.clear();
    }

    fn holding(&mut self, grip: Option<u16>, on: bool) {
        self.latest_at_press = grip.map(|_| {
            self.latest_at_press
                .unwrap_or_else(|| self.latest_shown(self.state(on)))
        });
    }

    fn hear(&mut self, news: &News, _: Open) -> Wants {
        let chain = news
            .ask
            .chain()
            .unwrap_or_else(|| MidiChain::alone(EFFECT, news.heard));
        let example = chain.clone().with_knobs(news.heard);
        let range = key_range(news.heard);
        let example_changed = self.dice.as_ref().is_none_or(|dice| dice.chain != example);
        if example_changed {
            let dice = Dice::new(example, news.heard, || {
                #[cfg(test)]
                {
                    self.answers += 1;
                }
            });
            self.dice = Some(dice);
        }
        // Only the example follows the automation value at the playhead.
        let edited = self.chain.as_ref() != Some(&chain);
        if edited {
            for throw in &mut self.played {
                throw.ask(&chain);
                if self.range != range {
                    throw.pass = !range.contains(&throw.key);
                }
                #[cfg(test)]
                {
                    self.answers += 1;
                }
            }
            self.chain = Some(chain);
        }
        self.range = range;
        let mut struck = false;
        let moved = self.strikes.hear_each(news, |strike, _| {
            if self.played.len() == INPUTS.len() {
                self.played.remove(0);
            }
            self.played
                .push(Throw::new(strike.note, strike.out.first(), &self.range));
            struck = true;
            #[cfg(test)]
            {
                self.answers += 1;
            }
        });
        self.latest = extent(news.heard);
        let bpm = tempo(news.song.bpm);
        let tempo_changed = std::mem::replace(&mut self.bpm, bpm) != bpm;
        let changed = example_changed || edited || struck || tempo_changed;
        Wants {
            pictures: changed || moved,
            controls: changed,
        }
    }

    fn scales(&self, shown: &Shown) -> Vec<(&'static str, f32)> {
        let state = self.state(shown.is_on);
        let latest = self.latest_shown(state).max(extent(shown.values));
        let time = time_scale(latest, shown.song.bpm);
        let furthest = self
            .throws(state)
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

    fn grounds(&self, _: &Shown, layout: Layout) -> Vec<Frame> {
        card_frames(layout).into()
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let state = self.state(shown.is_on);
        let throws = self.throws(state);
        let [keys, random] = card_frames(layout);
        let lit = self
            .strikes
            .sounds
            .iter()
            .filter(|_| shown.is_on)
            .map(|note| note.key);
        vec![
            pictures::plot(throws, state, shown),
            range_picture(shown, keys, RANGE, lit.collect()),
            pictures::card(throws, shown.is_on, random),
            pictures::playing(throws, state, shown, |throw| self.lit(throw)),
        ]
    }

    fn words(&self, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        let state = self.state(shown.is_on);
        pictures::words(self.throws(state), state, &self.keys(state), shown, layout)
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
    let state = own.state(shown.is_on);
    let throws = own.throws(state);
    let field = pictures::Field::new(
        &shown,
        panel.scale(TIME_SCALE, cx),
        panel.scale(VELOCITY_SCALE, cx),
    );
    pictures::description(state).child(pictures::grips(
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
    let inset = 0.6;
    let width = (width - 2. * inset).max(0.);
    let height = (height - 2. * inset).max(0.);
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
                inset + width * n as f32 / 15.,
                inset + height * (1. - sum.clamp(-1., 1.)) / 2.,
            )
        })
        .collect();
    Sketch::default().line(places, 1.2, Ink::Front)
}
