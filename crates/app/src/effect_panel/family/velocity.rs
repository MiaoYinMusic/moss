//! Velocity shows what each strike becomes and puts the transfer curve in the hand.

use super::*;
use live::{Picture, Wants};
use look::{Ring::*, Slot, signal};
use moss_project_model::{MidiChain, MidiEffect, PlayNote, Ticks, touch};
use parts::notes::{example_key, range_card, range_picture};
use parts::says::say_off;
use parts::strikes::{Down, State, Strikes};
use parts::{Frame, heading, placed};
use sketch::{Ink, Sketch};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures;
mod pictures;
#[cfg(test)]
mod tests;

const SCALE: u16 = 3030;
const FIXED: u16 = 3031;
const MINIMUM: u16 = 3032;
const MAXIMUM: u16 = 3033;
const KEY_TRACK: u16 = 3034;
pub(super) const CURVE: u16 = 4320;
const DYNAMICS: u16 = 4321;
const CENTER: u16 = 4322;
const LOW: u16 = 4323;
const HIGH: u16 = 4324;
const RANGE: [u16; 2] = [LOW, HIGH];
const KEPT: usize = 16;

fn number(values: &BTreeMap<u16, f64>, id: u16) -> i32 {
    midi::number(MidiEffect::Velocity, values, id)
}

/// The longest preset names get 197 points, and "127 → 127" has its own 178 points.
const LAYOUT: Layout = Layout::NARROW.with_preset_width(326.);

pub(in crate::effect_panel) const VELOCITY: Family = Family {
    sizes: |_| &[LAYOUT],
    title: |_, _, _| Vec::new(),
    aside: |_| None,
    stage,
    cards,
    notes,
    live: || Box::new(Velocity::default()),
    sketch,
    own: None,
};

#[derive(Clone, Copy)]
struct Pair {
    key: u8,
    input: u8,
    output: u8,
    inside: bool,
    at_limit: bool,
}

fn key_range(values: &BTreeMap<u16, f64>) -> std::ops::RangeInclusive<u8> {
    let [low, high] = RANGE.map(|id| number(values, id) as u8);
    low..=high
}

fn limits(values: &BTreeMap<u16, f64>) -> [u8; 2] {
    [MINIMUM, MAXIMUM].map(|id| number(values, id) as u8)
}

fn example(heard: &BTreeMap<u16, f64>) -> Vec<Pair> {
    const STRIKES: [u8; KEPT] = [
        106, 37, 68, 24, 84, 56, 118, 45, 96, 31, 60, 81, 121, 40, 66, 92,
    ];
    const OFFSETS: [i16; KEPT] = [-12, 0, 4, 7, -17, -5, 0, 12, -12, 4, 7, 16, -5, 0, 7, 19];

    let range = key_range(heard);
    let limits = limits(heard);
    let (low, high) = (*range.start(), *range.end());
    let root = example_key(low, high);
    let tracks = number(heard, KEY_TRACK) != 0 && low <= high;
    let key = |offset: i16| {
        if tracks {
            (i16::from(root) + offset).clamp(i16::from(low), i16::from(high)) as u8
        } else {
            root
        }
    };
    let notes: [PlayNote; KEPT] = std::array::from_fn(|n| {
        // Leave a gap so two strikes of the same key stay separate.
        let start = 2 * n as Ticks;
        PlayNote {
            start,
            end: start + 1,
            key: key(OFFSETS[n]),
            velocity: STRIKES[n],
            hold: Default::default(),
        }
    });
    let chain = MidiChain::alone(MidiEffect::Velocity, heard);
    let mut played = chain.plays(&notes, 2 * KEPT as Ticks);
    played.sort_by_key(|note| note.start);
    debug_assert_eq!(notes.len(), played.len());
    notes
        .iter()
        .zip(played)
        .map(|(input, played)| {
            debug_assert_eq!((input.start, input.key), (played.start, played.key));
            let inside = range.contains(&input.key);
            Pair {
                key: input.key,
                input: input.velocity,
                output: played.velocity,
                inside,
                at_limit: inside && limits.contains(&played.velocity),
            }
        })
        .collect()
}

fn remember(played: &mut Vec<Pair>, group: &mut (Ticks, BTreeSet<u8>), tick: Ticks, pair: Pair) {
    let (at, keys) = group;
    // A loop can play the same keys again at the same tick.
    if *at != tick || keys.contains(&pair.key) {
        *at = tick;
        keys.clear();
    }
    let from = played.len().saturating_sub(keys.len());
    let after = played[from..].partition_point(|old| old.key < pair.key);
    keys.insert(pair.key);
    played.insert(from + after, pair);
    if played.len() > KEPT {
        played.remove(0);
    }
}

/// The points between which a straight line is at most one step beside what is played. A line
/// through all of them would look jagged, because each is a whole number.
fn smoothed(all: &[(u8, u8)]) -> Vec<(u8, u8)> {
    const APART: usize = 6;
    fn add(piece: &[(u8, u8)], points: &mut Vec<(u8, u8)>) {
        let [(x0, y0), .., (x1, y1)] = *piece else {
            return;
        };
        let [x0, y0, x1, y1] = [x0, y0, x1, y1].map(f32::from);
        let off = |&(x, y): &(u8, u8)| {
            (y0 + (y1 - y0) * (f32::from(x) - x0) / (x1 - x0) - f32::from(y)).abs()
        };
        let far = (0..piece.len()).max_by(|&a, &b| off(&piece[a]).total_cmp(&off(&piece[b])));
        match far.filter(|&far| off(&piece[far]) > 1.) {
            Some(far) => {
                add(&piece[..=far], points);
                add(&piece[far..], points);
            }
            None => points.extend(piece.last()),
        }
    }
    let mut points = vec![all[0]];
    for from in (0..all.len() - 1).step_by(APART) {
        let piece = &all[from..=from + APART];
        if let Some(mid) = piece.iter().position(|&(input, _)| input == 64) {
            // The grip at input 64 belongs on the line even between the usual points.
            add(&piece[..=mid], &mut points);
            add(&piece[mid..], &mut points);
        } else {
            add(piece, &mut points);
        }
    }
    points
}

struct Curve {
    heard: BTreeMap<u16, f64>,
    key: Option<u8>,
    points: Rc<[(u8, u8)]>,
}

impl Curve {
    fn key(heard: &BTreeMap<u16, f64>, key: u8) -> Option<u8> {
        let range = key_range(heard);
        // Outside the range the curve is the diagonal. Inside it the pitch only
        // matters with Key Track.
        range.contains(&key).then(|| {
            if number(heard, KEY_TRACK) == 0 {
                *range.start()
            } else {
                key
            }
        })
    }

    fn new(heard: &BTreeMap<u16, f64>, key: Option<u8>) -> Self {
        let points: Rc<[(u8, u8)]> = match key {
            Some(key) => {
                let all: Vec<_> = (1..=127)
                    .map(|input| (input, touch(heard, key, input)))
                    .collect();
                smoothed(&all).into()
            }
            None => Rc::from([(1, 1), (127, 127)]),
        };
        Self {
            heard: heard.clone(),
            key,
            points,
        }
    }
}

struct Velocity {
    heard: Option<BTreeMap<u16, f64>>,
    example: Vec<Pair>,
    played: Vec<Pair>,
    group: (Ticks, BTreeSet<u8>),
    strikes: Strikes,
    curve: RefCell<Option<Curve>>,
    curve_in_hand: Option<u8>,
}

impl Default for Velocity {
    fn default() -> Self {
        Self {
            heard: None,
            example: example(&BTreeMap::new()),
            played: Vec::with_capacity(KEPT + 1),
            group: (Ticks::MIN, BTreeSet::new()),
            strikes: Strikes::new(1),
            curve: RefCell::new(None),
            curve_in_hand: None,
        }
    }
}

impl Velocity {
    fn state(&self, on: bool) -> State {
        if on {
            self.strikes.state()
        } else {
            State::Example
        }
    }

    fn pairs(&self, state: State) -> &[Pair] {
        match state {
            State::Example => &self.example,
            State::Playing | State::LastPlayed => &self.played,
        }
    }

    fn keys(&self, state: State) -> Vec<u8> {
        let notes = match state {
            State::Example => {
                return self
                    .example
                    .last()
                    .into_iter()
                    .map(|pair| pair.key)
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

    fn shown_key(&self, on: bool) -> u8 {
        self.pairs(self.state(on))
            .last()
            .map_or(60, |pair| pair.key)
    }

    fn curve_key(&self, shown: &Shown) -> u8 {
        if shown.held == Some(CURVE)
            && shown.before.is_some()
            && let Some(key) = self.curve_in_hand
        {
            return key;
        }
        self.shown_key(shown.is_on)
    }

    fn curve(&self, shown: &Shown) -> Rc<[(u8, u8)]> {
        let key = Curve::key(shown.heard, self.curve_key(shown));
        let mut curve = self.curve.borrow_mut();
        if curve
            .as_ref()
            .is_none_or(|old| old.heard != *shown.heard || old.key != key)
        {
            *curve = Some(Curve::new(shown.heard, key));
        }
        curve.as_ref().expect("the curve is ready").points.clone()
    }

    fn lit(&self, state: State) -> Option<Pair> {
        let pair = self.played.last().copied()?;
        (state == State::Playing
            && self.strikes.held.contains(&Down {
                key: pair.key,
                velocity: pair.input,
                tick: self.group.0,
            }))
        .then_some(pair)
    }
}

impl Alive for Velocity {
    fn forget(&mut self) {
        self.strikes.forget();
        self.played.clear();
        self.group = (Ticks::MIN, BTreeSet::new());
    }

    fn holding(&mut self, grip: Option<u16>, on: bool) {
        self.curve_in_hand =
            (grip == Some(CURVE)).then(|| self.curve_in_hand.unwrap_or_else(|| self.shown_key(on)));
    }

    fn hear(&mut self, news: &News, _: Open) -> Wants {
        let changed = self.heard.as_ref() != Some(news.heard);
        if changed {
            self.example = example(news.heard);
            self.heard = Some(news.heard.clone());
        }
        let mut added = false;
        let is_new = self.strikes.hear_each(news, |strike, chain| {
            let Some(out) = strike.out.first() else {
                return;
            };
            let Down {
                key,
                velocity,
                tick,
            } = strike.note;
            // A curve can have moved them since.
            let numbers = chain.map(|chain| chain.knobs_at(tick));
            let numbers = numbers.as_ref().unwrap_or(news.heard);
            let inside = key_range(numbers).contains(&key);
            let pair = Pair {
                key,
                input: velocity,
                output: out.velocity,
                inside,
                at_limit: inside && limits(numbers).contains(&out.velocity),
            };
            remember(&mut self.played, &mut self.group, tick, pair);
            added = true;
        });
        Wants {
            pictures: changed || is_new || added,
            controls: changed || added,
        }
    }

    fn grounds(&self, _: &Shown, layout: Layout) -> Vec<Frame> {
        card_frames(layout).to_vec()
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let state = self.state(shown.is_on);
        let pairs = self.pairs(state);
        let [keys, limits] = card_frames(layout);
        let lit = self
            .strikes
            .sounds
            .iter()
            .filter(|_| shown.is_on)
            .map(|note| note.key);
        let range = range_picture(shown, keys, RANGE, lit.collect());
        let track = pictures::key_track(shown, range.at);
        vec![
            pictures::plot(pairs, self.curve(shown), shown),
            pictures::playing(self.lit(state)),
            range,
            track,
            pictures::histogram(pairs, shown.is_on, limits),
        ]
    }

    fn words(&self, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        let mut words = pictures::axis_words();
        let state = self.state(shown.is_on);
        if let Some(&last) = self.pairs(state).last() {
            words.push(pictures::readout(last, layout, shown.is_on));
            words.push(pictures::keys(state, &self.keys(state), last.inside));
        }
        words.extend(pictures::legends(shown.is_on));
        words
    }
}

fn stage(panel: &Panel, _: Layout, cx: &Context<Panel>) -> Div {
    let (_, live) = panel.family.as_ref().expect("the Velocity window");
    let shown = live.read(cx).shown();
    let own = shown.own::<Velocity>();
    let params = panel.parameters.read(cx);
    pictures::description().child(pictures::grips(params, own, &shown))
}

fn curve_for(outputs: &[u8; 201], y: f32, before: i32) -> f64 {
    let wanted = 1. + (228. - f64::from(y)) * 126. / 138.;
    let distance = |output| (f64::from(output) - wanted).abs();
    outputs
        .iter()
        .zip(-100_i32..=100)
        .min_by(|&(a, bend_a), &(b, bend_b)| {
            distance(*a)
                .total_cmp(&distance(*b))
                .then_with(|| bend_a.abs_diff(before).cmp(&bend_b.abs_diff(before)))
        })
        .map_or(f64::from(before), |(_, bend)| f64::from(bend))
}

/// Whether it makes a difference where the Center is.
fn has_center(heard: &BTreeMap<u16, f64>) -> bool {
    let [dynamics, fixed, scale] = [DYNAMICS, FIXED, SCALE].map(|id| number(heard, id));
    dynamics != 100 && fixed == 0 && scale != 0
}

fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let heard = |id| number(shown.heard, id);
    let mut notes = BTreeMap::<_, Note>::new();
    say_off(
        notes.entry(FIXED).or_default(),
        0.,
        f64::from(number(shown.values, FIXED)),
    );
    for (id, suffix) in [(CURVE, " %"), (KEY_TRACK, "")] {
        let signed = midi::signed(number(shown.values, id));
        notes.entry(id).or_default().says = Some(signed + suffix);
    }

    let mut quiet = |id, why| notes.entry(id).or_default().quiet = Some(why);
    let shaping = [CURVE, DYNAMICS, CENTER, SCALE];
    if key_range(shown.heard).is_empty() {
        for id in shaping
            .into_iter()
            .chain([FIXED, KEY_TRACK, MINIMUM, MAXIMUM])
        {
            quiet(id, t!("The key range is empty"));
        }
        return notes;
    }
    if heard(MINIMUM) > heard(MAXIMUM) {
        for id in shaping.into_iter().chain([FIXED, KEY_TRACK]) {
            quiet(id, t!("Minimum is above Maximum"));
        }
        return notes;
    }
    if heard(FIXED) != 0 {
        for id in shaping {
            quiet(id, t!("Fixed replaces it"));
        }
        return notes;
    }
    let dynamics = heard(DYNAMICS);
    let scale = heard(SCALE);
    if dynamics == 0 {
        quiet(CURVE, t!("Dynamics is 0 %"));
    } else if scale == 0 {
        quiet(CURVE, t!("Scale is 0 %"));
    }
    if scale == 0 {
        quiet(DYNAMICS, t!("Scale is 0 %"));
        quiet(CENTER, t!("Scale is 0 %"));
    } else if dynamics == 100 {
        quiet(CENTER, t!("Works when Dynamics is not 100 %"));
    }
    notes
}

fn card_frames(layout: Layout) -> [Frame; 2] {
    Layout::split(layout.cards(), Some([318., 210.]))
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let [range, limits] = card_frames(layout);
    let dials = [
        Slot::new(CURVE, Large),
        Slot::new(DYNAMICS, Large).level(),
        Slot::new(CENTER, Small),
        Slot::new(SCALE, Middle).level(),
        Slot::new(FIXED, Middle),
    ];
    let field = |id, y| placed((88., y, 114., 24.)).child(look::datum(params, id));
    div()
        .child(look::knob_row(
            layout.knobs(),
            n!("Velocity"),
            params,
            on,
            dials,
        ))
        .child(range_card(params, range, RANGE, &[KEY_TRACK]))
        .child(
            look::open_card(limits, n!("Limits"))
                .child(placed((8., 8., 72., 20.)).child(heading(t!("Limits"))))
                .child(field(MINIMUM, 9.))
                .child(field(MAXIMUM, 39.)),
        )
}

fn sketch(values: &BTreeMap<u16, f64>, (width, height): (f32, f32)) -> Sketch {
    let [low, high] = RANGE.map(|id| number(values, id) as u8);
    let root: u8 = if number(values, KEY_TRACK) != 0 {
        84
    } else {
        60
    };
    let key = if low <= high {
        root.clamp(low, high)
    } else {
        root
    };
    let points = (1..=127).step_by(2).map(|input| {
        let x = f32::from(input - 1) / 126.;
        let y = f32::from(127 - touch(values, key, input)) / 126.;
        (x * width, 1. + y * (height - 2.).max(0.))
    });
    Sketch::default().line(points.collect(), 1.2, Ink::Front)
}
