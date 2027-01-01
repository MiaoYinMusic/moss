//! The window of the Arpeggiator: what the held keys become, and below it on the same columns the
//! pattern that does it, which one draws.

use super::*;
use crate::widgets::parameters::{Lines, name_of};
use drawing::Shape;
use gesture::{Hand, Phase};
use gpui::{FontWeight, rgb};
use live::{Picture, Wants};
use look::{DIM, INK, Ring::*, Share, Slot, signal};
use moss_effects::Parameter;
use moss_project_model::{MIDI_STEPS, MidiChain, MidiEffect, StepLane, TICKS_PER_QUARTER, Ticks};
use parts::pages::{Pages, pages};
use parts::strikes::{Down, State, Strikes};
use parts::{Frame, notes::ticks_note, placed, tags};
use pass::{Asked, Pass, walk};
use pattern::Touch;
use sketch::{Ink, Sketch};
use std::rc::Rc;

#[cfg(any(test, feature = "capture"))]
mod bench;
#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures;
#[cfg(test)]
mod hand_tests;
mod pass;
mod pattern;
mod pictures;
#[cfg(test)]
mod sound_tests;
#[cfg(test)]
mod tests;

const ORDER: u16 = 3000;
const RATE: u16 = 3001;
const OCTAVES: u16 = 3002;
const LENGTH: u16 = 3003;
const SWING: u16 = 3004;
const LATCH: u16 = 3005;
const SEED: u16 = 3006;
const VARIATION: u16 = 4000;
const RESTART: u16 = 4001;
const CATCH: u16 = 4002;
const LEGATO: u16 = 4003;
const CHANCE: u16 = 4004;
const STEPS: u16 = 4005;
const VELOCITY_STEPS: u16 = 4006;
const PITCH_STEPS: u16 = 4008;

const RANDOM: f64 = 3.;
const SHUFFLED: f64 = 7.;
const SONG: f64 = 4.;
const AT_CHORD: f64 = 5.;

/// The roll, the pattern and the row of steps have the same edges at the left and the right.
const LEFT: f32 = 60.;
const RIGHT: f32 = 796.;
/// The roll.
const TOP: f32 = 83.;
const BASE: f32 = 147.;
/// The pattern, and below it the row of steps.
const BAR: f32 = 165.;
const FOOT: f32 = 265.;
/// Where a pitch stands that stays as it is.
const MIDDLE: f32 = (BAR + FOOT) * 0.5;
const CELL: f32 = 24.;
/// The middle of the numbers of the steps.
const RULER: f32 = 298.;
/// The fewest columns that one sees.
const COLUMNS: usize = 16;
/// The name of the scale of the columns: their width in points.
const COLUMN: &str = "column";

/// "Left Hand, Right Hand" has room in front of the keys that are held.
const LAYOUT: Layout = Layout::PLAIN.with_preset_width(358.);

pub(in crate::effect_panel) const ARPEGGIATOR: Family = Family {
    sizes: |_| &[LAYOUT],
    title: |_, _, _| Vec::new(),
    aside: |_| None,
    stage,
    cards,
    notes,
    live: || Box::new(Arpeggio::default()),
    sketch,
    own: None,
};

/// The lanes with their names, in the order of their tabs.
fn lanes() -> [&'static str; 6] {
    [
        t!("Step"),
        t!("Velocity"),
        t!("Step Length"),
        t!("Pitch"),
        t!("Hits"),
        t!("Step Chance"),
    ]
}

/// What of the pattern is open: the lane, and the column at which the keys are. It is not in the
/// song.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place {
    lane: StepLane,
    column: usize,
}

impl Place {
    fn of(open: Open) -> Self {
        let Some(chosen) = open.chosen else {
            return Self {
                lane: StepLane::Velocity,
                column: 0,
            };
        };
        let [lane, column] = [chosen >> 8, chosen & 0xff].map(|n| n as usize);
        Self {
            lane: StepLane::ALL[lane.min(StepLane::ALL.len() - 1)],
            column: column.min(MIDI_STEPS - 1),
        }
    }

    fn open(self, open: Open) -> Open {
        let chosen = (self.lane as u128) << 8 | self.column as u128;
        Open {
            chosen: Some(chosen),
            ..open
        }
    }
}

/// The numbers and the lanes, as the song or a curve has them.
#[derive(Clone, Copy)]
struct Numbers<'a>(&'a BTreeMap<u16, f64>);

impl Numbers<'_> {
    fn get(self, id: u16) -> f64 {
        let usual = || parameter(id).default;
        self.0.get(&id).copied().unwrap_or_else(usual)
    }

    fn count(self, id: u16) -> usize {
        self.get(id).round().max(0.) as usize
    }

    fn step(self, lane: StepLane, step: usize) -> i32 {
        let (least, most) = lane.range().into_inner();
        let value = self.0.get(&lane.id(step));
        value.map_or(lane.neutral(), |v| (v.round() as i32).clamp(least, most))
    }

    fn is_drawn(self, lane: StepLane) -> bool {
        (0..MIDI_STEPS).any(|step| self.step(lane, step) != lane.neutral())
    }

    fn length(self, lane: StepLane) -> usize {
        let own = lane.lengths().1.map_or(0, |id| self.count(id));
        if own == 0 { self.count(STEPS) } else { own }
    }

    /// The longest lane has room, and never less than sixteen steps.
    fn columns(self) -> usize {
        let lengths = [STEPS, VELOCITY_STEPS, PITCH_STEPS].map(|id| self.count(id));
        lengths
            .into_iter()
            .fold(COLUMNS, usize::max)
            .min(MIDI_STEPS)
    }

    /// The pitches, or else the order, come from a die.
    fn is_random(self) -> bool {
        self.get(ORDER) == RANDOM || self.get(VARIATION) >= SHUFFLED
    }

    fn is_chancy(self) -> bool {
        self.get(CHANCE) < 100. || self.is_drawn(StepLane::Chance)
    }
}

fn parameter(id: u16) -> &'static Parameter {
    let all = Face::Midi(MidiEffect::Arpeggiator).parameters();
    all.iter().find(|p| p.id == id).expect("one of its numbers")
}

/// How wide a column is when nobody pulls.
fn column_width(columns: usize) -> f32 {
    (RIGHT - LEFT) / if columns > COLUMNS { 32. } else { 16. }
}

/// So many columns have room, also the one that the edge cuts.
fn columns_in_sight(columns: usize, width: f32) -> usize {
    columns.min(((RIGHT - LEFT) / width).ceil() as usize)
}

/// A chord in an order that is not that of its pitches, so that As Played looks different from Up.
fn example() -> Vec<Down> {
    let down = |key| Down {
        key,
        velocity: 100,
        tick: 0,
    };
    [60, 67, 64, 71].map(down).to_vec()
}

/// The keys of one hand.
#[derive(Default)]
struct Keys {
    held: Vec<Down>,
    /// What was held after the last strike.
    last: Vec<Down>,
    /// All that came since the hand was up. With Latch this is what the effect holds.
    all: Vec<Down>,
}

impl Keys {
    fn follow(&mut self, held: &[Down]) {
        if held == self.held {
            return;
        }
        let is_old = |down: &&Down| self.held.contains(down);
        if !held.iter().any(|down| is_old(&down)) && !held.is_empty() {
            self.all.clear();
        }
        for down in held.iter().filter(|down| !self.held.contains(down)) {
            self.all.retain(|old| old.key != down.key);
            self.all.push(*down);
            self.last = held.to_vec();
        }
        self.held = held.to_vec();
    }

    fn shown(&self, latches: bool) -> &[Down] {
        match (latches, self.held.is_empty()) {
            (true, _) => &self.all,
            (false, true) => &self.last,
            (false, false) => &self.held,
        }
    }
}

/// Where the player is on the page.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Now {
    column: usize,
    /// Of the lane Step, as the player says it.
    step: usize,
    /// In steps from the left edge. `None` while the song stands, because the keyboard has a clock
    /// of its own.
    playhead: Option<f64>,
}

struct Arpeggio {
    strikes: Strikes,
    keys: Keys,
    /// What the picture is made of: these keys and what becomes of them.
    shown: Vec<Down>,
    state: State,
    asked: Option<Asked>,
    pass: Pass,
    /// Ticks.
    step: Ticks,
    now: Option<Now>,
    touch: Option<Touch>,
    /// What a key has written since the last news. A second one can come before the next ones.
    written: Option<(StepLane, usize, i32)>,
    /// What the controls last had of the song.
    told: Told,
}

/// What the controls show that is in no number of the table.
#[derive(Default, PartialEq)]
struct Told {
    /// The places of the lanes on which something is drawn.
    drawn: Vec<usize>,
    /// The values of the lane that is open, in the order of the columns.
    values: Vec<i32>,
    swung: Option<pass::Swung>,
}

impl Default for Arpeggio {
    fn default() -> Self {
        Self {
            strikes: Strikes::new(0),
            keys: Keys::default(),
            shown: example(),
            state: State::Example,
            asked: None,
            pass: Pass::default(),
            step: 1,
            now: None,
            touch: None,
            written: None,
            told: Told::default(),
        }
    }
}

impl Arpeggio {
    /// It plays now, also in a pause of the pattern and while only Latch holds the keys.
    fn plays(&self, latches: bool) -> bool {
        self.strikes.state() == State::Playing || latches && self.strikes.step.is_some()
    }

    fn now(&self, place: Option<Ticks>) -> Option<Now> {
        let step = self.strikes.step?;
        let from = self.asked.as_ref()?.from;
        let playhead = place.map(|place| (place - from) as f64 / self.step as f64);
        // The pattern can stand on the page more than once.
        let is_here = |column: &usize| {
            let is_past = playhead.is_none_or(|now| self.pass.lines[*column] <= now);
            self.pass.kinds[*column] == step && is_past
        };
        let mut columns = (0..self.pass.kinds.len()).filter(is_here);
        let column = match playhead {
            Some(_) => columns.next_back(),
            None => columns.next(),
        };
        Some(Now {
            column: column?,
            step,
            playhead,
        })
    }
}

impl Alive for Arpeggio {
    fn hear(&mut self, news: &News, open: Open) -> Wants {
        let numbers = Numbers(news.heard);
        self.written = None;
        let latches = numbers.get(LATCH) != 0.;
        let is_lit = self.strikes.hear(news);
        self.keys.follow(&self.strikes.held);
        let plays = self.plays(latches);
        let state = match (plays, self.keys.all.is_empty()) {
            (_, true) => State::Example,
            (true, _) => State::Playing,
            (false, _) => State::LastPlayed,
        };
        let keys = match state {
            State::Example => example(),
            _ => self.keys.shown(latches).to_vec(),
        };

        let chain = news.ask.chain();
        let chain = chain.unwrap_or_else(|| MidiChain::alone(MidiEffect::Arpeggiator, news.heard));
        let place = (news.song.beat * TICKS_PER_QUARTER as f64).round() as Ticks;
        let in_song = news.song.is_playing && plays;
        let chord = keys.iter().map(|down| down.tick).min();
        let chord = chord.filter(|_| in_song && numbers.get(RESTART) == AT_CHORD);
        let count = numbers.columns();
        let Some(from) = chain.page_at(place.max(0), chord, count) else {
            return Wants::default();
        };
        let asked = Asked {
            chain,
            keys,
            from,
            is_chord: chord.is_some(),
            count,
            lane: Place::of(open).lane,
            is_chancy: numbers.is_chancy(),
        };
        let mut is_new = false;
        if self.asked.as_ref() != Some(&asked) {
            if let Some((pass, step)) = asked.answer() {
                is_new = pass != self.pass;
                (self.pass, self.step) = (pass, step);
            }
            self.shown.clone_from(&asked.keys);
            self.asked = Some(asked);
        }
        let now = plays.then(|| self.now(in_song.then_some(place)));
        let now = (now.flatten(), state);
        is_new |= is_lit || now != (self.now, self.state);
        (self.now, self.state) = now;
        let lane = Place::of(open).lane;
        let lanes = StepLane::ALL.into_iter().enumerate();
        let drawn = lanes.filter(|(_, lane)| numbers.is_drawn(*lane));
        let steps = self.pass.steps.iter();
        let told = Told {
            drawn: drawn.map(|(n, _)| n).collect(),
            values: steps.map(|step| numbers.step(lane, *step)).collect(),
            swung: self.pass.swung,
        };
        let controls = told != self.told;
        self.told = told;
        Wants {
            pictures: is_new,
            controls,
        }
    }

    fn scales(&self, shown: &Shown) -> Vec<(&'static str, f32)> {
        vec![(COLUMN, column_width(Numbers(shown.heard).columns()))]
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        pictures::all(self, shown, layout)
    }

    fn words(&self, shown: &Shown, _: Layout) -> Vec<(Frame, Div)> {
        let mut words = vec![(KEYS, self.says_keys())];
        let octaves = pictures::Heights::of(&self.pass).octaves();
        words.extend(octaves.into_iter().map(|(key, y)| {
            let name = crate::piano_roll::key_name(key);
            ((12., y - 8., 42., 16.), label(name))
        }));
        if self.pass.bars.is_empty() && !self.pass.lines.is_empty() {
            // On a ground of its own, because a line of the grid goes through the middle.
            let word = look::word(t!("No Notes")).px(px(6.)).bg(rgb(tags::GROUND));
            let word = word.debug_selector(|| "no-notes".into());
            let at = (LEFT, (TOP + BASE) * 0.5 - 8., RIGHT - LEFT, 16.);
            words.push((at, div().flex().justify_center().child(word)));
        }
        let width = shown.scale(COLUMN);
        words.extend(self.touch.map(|touch| {
            let lane = Place::of(shown.open).lane;
            let end = pattern::end_of_lane(lane, Numbers(shown.heard), width);
            pattern::tag(touch, end, width)
        }));
        words
    }
}

/// Where the keys stand that go in, before the line that follows them.
const KEYS: Frame = (390., 56., 151., 20.);

impl Arpeggio {
    /// The word of the state and the keys, as many as have room.
    fn says_keys(&self) -> Div {
        // A letter of 11 points, and the gap behind a name.
        const LETTER: f32 = 7.5;
        const GAP: f32 = 5.;
        let word = self.state.word();
        let of_word = |letter: char| if letter.is_ascii() { 6.2 } else { 11.5 };
        let mut room = KEYS.2 - word.chars().map(of_word).sum::<f32>() - 8.;
        let names = (self.shown.iter()).map(|down| crate::piano_roll::key_name(down.key));
        let names: Vec<_> = names.collect();
        let wide = |name: &String| name.chars().count() as f32 * LETTER + GAP;
        let all: f32 = names.iter().map(wide).sum();
        if all > room {
            room -= 3. * LETTER;
        }
        let fits = names.iter().take_while(|name| {
            room -= wide(name);
            room >= -GAP
        });
        let mut said: Vec<_> = fits.cloned().collect();
        if said.len() < names.len() {
            said.push(format!("+{}", names.len() - said.len()));
        }
        let keys = said.into_iter().map(|name| div().flex_none().child(name));
        let keys = div()
            .flex()
            .gap(px(GAP))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(INK))
            .debug_selector(|| "keys-in".into())
            .children(keys);
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .whitespace_nowrap()
            .text_size(px(11.))
            .child(look::word(word).flex_none())
            .child(keys)
    }
}

/// The first sixteen steps as a skyline of the highest note that sounds.
fn sketch(values: &BTreeMap<u16, f64>, (width, height): (f32, f32)) -> Sketch {
    const PLACES: u8 = 64;
    let asked = Asked {
        chain: MidiChain::alone(MidiEffect::Arpeggiator, values),
        keys: example(),
        from: 0,
        is_chord: false,
        count: COLUMNS,
        lane: StepLane::Kind,
        is_chancy: false,
    };
    let bars = asked
        .answer()
        .map(|(pass, _)| pass.bars)
        .unwrap_or_default();
    let wide = width / f32::from(PLACES);
    let tops = (0..PLACES).map(|n| {
        let now = (f64::from(n) + 0.25) * COLUMNS as f64 / f64::from(PLACES);
        let sounds = bars.iter().filter(|bar| bar.from <= now && bar.to > now);
        let highest = sounds
            .map(|bar| (f32::from(bar.key) - 66.) / 24. + (f32::from(bar.velocity) - 90.) / 130.);
        let highest = highest.fold(-1., f32::max).clamp(-1., 1.);
        (f32::from(n) * wide, height * (0.5 - 0.42 * highest))
    });
    let mut places = vec![(0., height * 0.92)];
    places.extend(tops.flat_map(|(x, y)| [(x, y), (x + wide, y)]));
    places.push((width, height * 0.92));
    Sketch::default().surface(places, Ink::Front)
}

fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let numbers = Numbers(shown.heard);
    let mut notes = BTreeMap::<u16, Note>::new();

    let on = shown.is_on;
    let values = shown.values.clone();
    let sign = move |item: usize| {
        let others = [(ORDER, item as f64), (VARIATION, 0.), (OCTAVES, 1.)];
        steps_of_walk(&walk(&values, &others), (36., 16.), on)
    };
    notes.entry(ORDER).or_default().lines = Lines::Signs(Rc::new(sign));

    let late = t!("How late a chord can come and still play the step");
    let catch = ticks_note(
        shown.values.get(&CATCH).copied().unwrap_or(0.),
        shown.song.bpm,
    );
    let tip = catch.tip.iter().map(String::as_str).chain([late]);
    let tip = Some(tip.collect::<Vec<_>>().join(" · "));
    notes.insert(CATCH, Note { tip, ..catch });

    for id in [VELOCITY_STEPS, PITCH_STEPS] {
        let note = notes.entry(id).or_default();
        if Numbers(shown.values).get(id) == 0. {
            note.says = Some(t!("As Steps").into());
        }
        let names = [n!("As Steps").0, t!("As Steps")];
        let as_steps = move |text: &str| names.iter().any(|name| text.eq_ignore_ascii_case(name));
        note.typed = Some(Rc::new(move |text| as_steps(text.trim()).then_some(0.)));
    }
    if !numbers.is_random() && !numbers.is_chancy() {
        let quiet = t!("Works with Random, Shuffled or Chance");
        notes.entry(SEED).or_default().quiet = Some(quiet);
    }
    notes
}

/// The notes of a walk from left to right, each a small block.
fn steps_of_walk(keys: &[u8], (width, height): (f32, f32), on: bool) -> Div {
    let low = keys.iter().copied().min().unwrap_or(0);
    let range = keys
        .iter()
        .copied()
        .max()
        .unwrap_or(0)
        .saturating_sub(low)
        .max(1);
    let step = (width - 4.) / keys.len().max(1) as f32;
    let high = if height > 20. { 4. } else { 3. };
    let blocks = keys.iter().enumerate().map(|(n, key)| {
        let up = f32::from(key - low) / f32::from(range);
        let y = (2. + (1. - up) * (height - 4. - high)).round();
        let color = pictures::between_greens(n as f32 / 7., on);
        let at = (
            (2. + step * n as f32).round(),
            y,
            (step.floor() - 1.).max(2.),
            high,
        );
        placed(at).rounded(px(1.)).bg(color)
    });
    div().relative().w(px(width)).h(px(height)).children(blocks)
}

fn stage(panel: &Panel, _: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let numbers = Numbers(params.values());
    let open = Place::of(panel.open);
    let order = div()
        .text_size(px(11.))
        .text_color(rgb(DIM))
        .child(name_of(parameter(ORDER)));
    let latch = look::switch(params, LATCH, n!("Latch"));
    let with_hands: Vec<_> = (StepLane::ALL.into_iter().enumerate())
        .filter(|(_, lane)| *lane != open.lane)
        .filter(|(_, lane)| (lane.lengths().1).is_some_and(|id| params.hand(id).is_some()))
        .map(|(n, _)| n)
        .collect();
    let row = Pages {
        name: n!("Lane"),
        names: lanes().map(Into::into).to_vec(),
        chosen: open.lane as usize,
        dots: &panel.own::<Arpeggio>(cx).told.drawn,
        hands: &with_hands,
    };
    let choose = |panel: &mut Panel, lane: usize, cx: &mut Context<Panel>| {
        let lane = StepLane::ALL[lane];
        let place = Place {
            lane,
            ..Place::of(panel.open)
        };
        panel.show(place.open(panel.open), cx);
    };
    let row = pages(panel, (24., 307., 516., 24.), row, choose, cx);
    let length = open.lane.lengths().1.map(|id| {
        let whole = Share {
            id,
            width: 148.,
            has_name: true,
        };
        placed((556., 307., 148., 24.)).child(look::shares(params, [whole], 5.))
    });
    let width = panel.scale(COLUMN, cx);
    div()
        .child(placed((551., 58., 1., 16.)).child(look::divider().size_full()))
        .child(
            placed((557., 54., 37., 24.))
                .flex()
                .items_center()
                .justify_end()
                .child(order),
        )
        .child(placed((602., 54., 134., 24.)).child(look::choice(params, ORDER).w_full()))
        .child(placed((744., 54., 52., 24.)).child(latch.px_0().w_full()))
        .children(scale_of(open.lane))
        .children(ruler(numbers, width))
        .child(pattern::area(panel, cx))
        .child(row)
        .children(length)
        .child(placed((708., 307., 88., 24.)).child(look::datum(params, STEPS)))
}

const REST: i32 = 1;
const TIE: i32 = 2;
/// The rows of the lane Step from the top down, as places in [`StepLane::KINDS`]: High, Chord,
/// Note, Low, Tie and Rest.
const ROWS: [i32; 6] = [5, 3, 0, 4, 2, 1];

fn kinds() -> [&'static str; 6] {
    [
        t!("Note"),
        t!("Rest"),
        t!("Tie"),
        t!("Chord"),
        t!("Low"),
        t!("High"),
    ]
}

/// A value of this lane as one reads it.
fn says(lane: StepLane, value: i32) -> String {
    match lane {
        StepLane::Kind => kinds()[value.clamp(0, 5) as usize].into(),
        StepLane::Hits => value.to_string(),
        StepLane::Pitch => t!("{value} st", value = format!("{value:+}")),
        _ => format!("{value} %"),
    }
}

/// Where a value of this lane has the upper edge of its bar, and a kind its middle.
fn height_of(lane: StepLane, value: i32) -> f32 {
    let (least, most) = lane.range().into_inner();
    let high = FOOT - BAR;
    match lane {
        StepLane::Kind => {
            let row = ROWS.iter().position(|kind| *kind == value).unwrap_or(5);
            BAR + (row as f32 + 0.5) * high / 6.
        }
        StepLane::Hits => FOOT - value as f32 * high / 8.,
        _ => FOOT - high * (value - least) as f32 / (most - least) as f32,
    }
}

/// Names of some values at the left of the pattern.
fn scale_of(lane: StepLane) -> impl Iterator<Item = Div> {
    let marks = match lane {
        StepLane::Kind => ROWS.to_vec(),
        StepLane::Hits => vec![8, 6, 4, 2, 1],
        StepLane::Chance => vec![100, 50, 0],
        StepLane::Pitch => vec![24, 0, -24],
        StepLane::Velocity | StepLane::Length => vec![200, 100, *lane.range().start()],
    };
    marks.into_iter().map(move |value| {
        let text = match lane {
            StepLane::Pitch if value > 0 => format!("+{value}"),
            StepLane::Pitch => value.to_string().replace('-', "−"),
            _ => says(lane, value),
        };
        let middle = match lane {
            // In the middle of its block.
            StepLane::Hits => height_of(lane, value) + (FOOT - BAR) / 16.,
            _ => height_of(lane, value),
        };
        let y = middle.clamp(BAR + 6., FOOT - 6.);
        placed((12., y - 8., 42., 16.)).child(label(text))
    })
}

/// Left of the pictures, on the height of what it names.
fn label(says: impl IntoElement) -> Div {
    div()
        .text_right()
        .text_size(px(11.))
        .text_color(rgb(DIM))
        .child(says)
}

/// The numbers of the steps. Narrow columns have room only for each fourth one.
fn ruler(numbers: Numbers, width: f32) -> impl Iterator<Item = Div> {
    let columns = columns_in_sight(numbers.columns(), width);
    let each = if width < 30. { 4 } else { 1 };
    (0..columns).step_by(each).filter_map(move |column| {
        let x = LEFT + (column as f32 + 0.5) * width;
        let ink = if column % 4 == 0 { INK } else { DIM };
        let number = div()
            .text_center()
            .text_size(px(11.))
            .text_color(rgb(ink))
            .child((column + 1).to_string());
        (x < RIGHT - 6.).then(|| placed((x - 12., RULER - 8., 24., 16.)).child(number))
    })
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let (left, top, ..) = layout.knobs();
    let dials = [
        (RATE, Large, 110.),
        (OCTAVES, Middle, 88.),
        (LENGTH, Middle, 88.),
        (SWING, Middle, 88.),
        (LEGATO, Small, 74.),
        (CHANCE, Small, 74.),
    ];
    let dials = dials.map(|(id, ring, width)| Slot::new(id, ring).wide(width));
    let field = |x: f32, y: f32, width: f32| placed((x - left, y - top, width, 24.));
    let keys = walk(params.values(), &[]);
    let walk = field(546., 364., 58.)
        .rounded(px(5.))
        .bg(rgb(tags::GROUND))
        .debug_selector(|| "walk".into())
        .child(steps_of_walk(&keys, (58., 24.), on));
    let card = look::lit_card(layout.knobs(), n!("Arpeggiator"))
        .child(placed((0., 0., 522., 124.)).child(look::knobs(params, on, dials)))
        .child(walk)
        .child(field(608., 364., 188.).child(look::datum(params, VARIATION)))
        .child(field(546., 394., 250.).child(look::datum(params, RESTART)))
        .child(field(546., 424., 129.).child(look::datum(params, CATCH)))
        .child(field(679., 424., 89.).child(look::datum(params, SEED)))
        .child(field(772., 424., 24.).child(look::die(panel, SEED, cx)));
    div().child(card)
}
