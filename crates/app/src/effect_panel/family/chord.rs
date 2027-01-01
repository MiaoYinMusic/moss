//! The window of the Chord: above the key that one presses, below it the keys that sound, and
//! beside them the same notes in time. The keys below are also where one builds the chord.

use super::*;
use crate::effect_panel::instrument::named;
use crate::widgets::parameters::Press;
use drawing::Shape;
use gpui::{FocusHandle, FontWeight, KeyDownEvent, RenderOnce, rgb};
use live::{Picture, Wants};
use look::{DIM, INK, Ring::*, Slot, Way, grip_at, signal};
use midi::says_keys;
use moss_effects::{Kind, Parameter, Unit};
use moss_project_model::{MidiEffect, TICKS_PER_QUARTER, TICKS_PER_WHOLE, Ticks, chord_start};
use own::{Own, Turned};
use parts::notes::{
    Keys, Touch, example_key, key_name, range_card, range_grips, range_picture, ticks_note,
};
use parts::strikes::{Down, State, Strikes};
use parts::tags::{self, Side, names};
use parts::{Frame, placed};
use pictures::{ABOVE, BELOW};
use pull::Pull;
use sketch::{Ink, Sketch};
use std::borrow::Cow;
use std::rc::Rc;
use stroke::{Numbers, Refused, Stroke, click, moved};

#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures;
#[cfg(test)]
mod hand_tests;
mod pictures;
#[cfg(test)]
mod sound_tests;
mod stroke;
#[cfg(test)]
mod tests;

const MODE: u16 = 3010;
const VOICES: [u16; 6] = [3011, 3012, 3013, 3014, 3015, 3016];
pub(super) const STRUM: u16 = 4256;
const DIRECTION: u16 = 4257;
const TILT: u16 = 4258;
const VOICING: u16 = 4259;
const LOWEST: u16 = 4260;
/// Low Key and High Key.
const RANGE: [u16; 2] = [4261, 4262];

const HIGH_TO_LOW: f64 = 1.;
const AS_SET: f64 = 0.;
/// This Voicing and the one after it add a bass.
const CLOSE_AND_BASS: f64 = 3.;
/// One above the highest interval of a voice, and how far a voice can go to each side.
const OFF: f64 = 25.;
const FARTHEST: i32 = 24;

/// The voices of the key that is open in Per Key. Their numbers are pitches, and they belong to the
/// window: the song has the chord as a whole.
const OF_KEY: [u16; 6] = [1, 2, 3, 4, 5, 6];
/// One above the highest key.
const NONE: f64 = 128.;
static OF_KEYS: [Parameter; 6] = [
    voice(1, n!("Voice 1").0),
    voice(2, n!("Voice 2").0),
    voice(3, n!("Voice 3").0),
    voice(4, n!("Voice 4").0),
    voice(5, n!("Voice 5").0),
    voice(6, n!("Voice 6").0),
];

const fn voice(id: u16, name: &'static str) -> Parameter {
    let kind = Kind::Range {
        min: 0.,
        mid: 64.,
        max: NONE,
        unit: Unit::Key,
    };
    Parameter::new(id, name, kind, NONE)
}

/// "Sixth Below in Key" has room in front of the key that is played.
const LAYOUT: Layout = Layout::PLAIN.with_preset_width(330.);

pub(in crate::effect_panel) const CHORD: Family = Family {
    sizes: |_| &[LAYOUT],
    title: |_, _, _| Vec::new(),
    aside: |_| None,
    stage,
    cards,
    notes,
    live: || Box::new(Chords::default()),
    sketch,
    own: Some(Own {
        parameters: || &OF_KEYS,
        values: |shown| {
            let key = opened(shown.open, Numbers(shown.values));
            let chord = Numbers(shown.heard).of_key(key);
            let pitch = |n: usize| chord.get(n).map_or(NONE, |pitch| f64::from(*pitch));
            OF_KEY.into_iter().zip((0..6).map(pitch)).collect()
        },
        about: |shown| {
            let numbers = Numbers(&shown.data.values);
            let key = opened(shown.open, numbers);
            let chord = numbers.of_key(key);
            [numbers.get(MODE), f64::from(key)]
                .into_iter()
                .chain(chord.into_iter().map(f64::from))
                .collect()
        },
        turn: |voices, shown| {
            let key = opened(shown.open, Numbers(shown.values));
            let pitches = voices.values().filter(|pitch| **pitch < NONE);
            Turned::Chord(key, pitches.map(|pitch| pitch.round() as u8).collect())
        },
    }),
};

fn parameter(id: u16) -> &'static Parameter {
    let all = Face::Midi(MidiEffect::Chord).parameters();
    all.iter().find(|p| p.id == id).expect("one of its numbers")
}

/// The key that somebody has chosen, or the one that stands there before.
fn opened(open: Open, numbers: Numbers) -> u8 {
    let (low, high) = numbers.range();
    let chosen = open.chosen.map(|key| key.min(127) as u8);
    chosen.unwrap_or_else(|| example_key(low, high))
}

/// A key that somebody holds, and those of its notes that sound, each with its time after the key.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Lit {
    key: u8,
    sounds: Vec<(u8, Ticks)>,
}

struct Chords {
    strikes: Strikes,
    /// The newest one that the window has shown.
    struck: Option<Down>,
    /// A hand has chosen a key since then.
    is_chosen: bool,
    state: State,
    stroke: Stroke,
    /// What the stroke is made of.
    of: Option<(u8, BTreeMap<u16, f64>)>,
    lit: Vec<Lit>,
    /// The lowest key of both keyboards.
    from: u8,
    /// Until the next touch.
    refused: Option<Refused>,
    /// Where the arrows are on the keyboard below.
    cursor: Option<u8>,
}

impl Default for Chords {
    fn default() -> Self {
        Self {
            strikes: Strikes::new(TICKS_PER_WHOLE),
            struck: None,
            is_chosen: false,
            state: State::Example,
            stroke: Stroke::default(),
            of: None,
            lit: Vec::new(),
            from: pictures::FROM,
            refused: None,
            cursor: None,
        }
    }
}

impl Chords {
    /// The key that the window is about. In Per Key that is the one whose chord one edits, whatever
    /// the song plays. Else every key has the same chord, and it is the one that was struck last.
    fn subject(&self, open: Open, numbers: Numbers) -> (u8, State) {
        let opened = opened(open, numbers);
        let last = self.strikes.last.last().map(|strike| strike.note.key);
        let held = self.strikes.held.last().map(|down| down.key);
        if numbers.is_per_key() {
            let is_held = self.strikes.held.iter().any(|down| down.key == opened);
            let state = if is_held {
                State::Playing
            } else {
                State::Example
            };
            return (opened, state);
        }
        match (self.strikes.state(), held.or(last)) {
            (State::Playing, Some(key)) => (key, State::Playing),
            (State::LastPlayed, Some(key)) if !self.is_chosen => (key, State::LastPlayed),
            _ => (opened, State::Example),
        }
    }

    /// What the open key plays with these numbers. A hand is ahead of the last news by a picture.
    fn now(&self, numbers: Numbers) -> Cow<'_, Stroke> {
        match &self.of {
            Some((_, heard)) if heard != numbers.0 => {
                Cow::Owned(Stroke::of(numbers, self.stroke.key))
            }
            _ => Cow::Borrowed(&self.stroke),
        }
    }

    fn lit(&self) -> Vec<Lit> {
        let held = self.strikes.held.iter().map(|down| {
            let strikes = self.strikes.last.iter().rev();
            let strike = strikes.clone().find(|strike| strike.note == *down);
            let out = strike.iter().flat_map(|strike| &strike.out);
            let is_heard = |key: u8| {
                let mut sounds = self.strikes.sounds.iter();
                sounds.any(|sound| sound.key == key && sound.tick >= down.tick)
            };
            let sounds = out.filter(|note| is_heard(note.key));
            Lit {
                key: down.key,
                sounds: sounds
                    .map(|note| (note.key, note.start - down.tick))
                    .collect(),
            }
        });
        held.collect()
    }

    /// Somebody plays, this key or another one.
    fn plays(&self) -> bool {
        self.strikes.state() == State::Playing
    }

    fn keys(&self) -> Keys {
        pictures::keys(self.from)
    }
}

impl Alive for Chords {
    fn hear(&mut self, news: &News, open: Open) -> Wants {
        let numbers = Numbers(news.heard);
        let mut is_new = self.strikes.hear(news);
        let struck = self.strikes.last.last().map(|strike| strike.note);
        if struck != self.struck {
            self.struck = struck;
            self.is_chosen = false;
        }
        let (key, state) = self.subject(open, numbers);
        is_new |= std::mem::replace(&mut self.state, state) != state;
        let is_same =
            (self.of.as_ref()).is_some_and(|(of, heard)| *of == key && heard == news.heard);
        let mut controls = false;
        if !is_same {
            let stroke = Stroke::of(numbers, key);
            controls = stroke != self.stroke;
            self.stroke = stroke;
            self.of = Some((key, news.heard.clone()));
            self.refused = None;
            let from = pictures::from_for(&self.stroke, self.from);
            controls |= std::mem::replace(&mut self.from, from) != from;
        }
        let lit = self.lit();
        is_new |= lit != self.lit;
        self.lit = lit;
        Wants {
            pictures: is_new || controls,
            controls,
        }
    }

    fn scales(&self, shown: &Shown) -> Vec<(&'static str, f32)> {
        let strum = Numbers(shown.heard).get(STRUM);
        vec![(pictures::TIME, pictures::span(strum, shown.song.bpm))]
    }

    fn grounds(&self, _: &Shown, layout: Layout) -> Vec<Frame> {
        vec![layout.knobs()]
    }

    fn pictures(&self, shown: &Shown, _: Layout) -> Vec<Picture> {
        let numbers = Numbers(shown.heard);
        let mut all = pictures::all(self, shown);
        let held = self.strikes.held.iter().map(|down| down.key).collect();
        let card = range_frame(numbers.is_per_key());
        all.push(range_picture(shown, card, RANGE, held));
        all
    }

    fn words(&self, shown: &Shown, _: Layout) -> Vec<(Frame, Div)> {
        let mut words = vec![(FIRST_ROW, self.first_row(shown.is_on))];
        words.extend(pictures::names_on_keys(self, shown));
        words.extend(pictures::names_in_plot(self, shown));
        words.extend(self.message(shown).map(|says| self.between_keys(says)));
        words
    }

    fn learns(&self, shown: &Shown, key: u8) -> Option<Open> {
        let chosen = Some(key.into());
        let is_per_key = Numbers(shown.heard).is_per_key();
        is_per_key.then_some(Open {
            chosen,
            ..shown.open
        })
    }
}

/// From the preset to the tabs of Mode.
const FIRST_ROW: Frame = (362., 54., 256., 24.);

impl Chords {
    /// "Playing C3", and how the chord is called.
    fn first_row(&self, on: bool) -> Div {
        let is_about_all = self.state == State::Playing && self.strikes.held.len() > 1;
        let keys: Vec<_> = match self.of.as_ref().map(|(_, heard)| Numbers(heard)) {
            Some(numbers) if is_about_all && !numbers.is_per_key() => {
                self.strikes.held.iter().map(|down| down.key).collect()
            }
            _ => vec![self.stroke.key],
        };
        let pitches: Vec<_> = self.stroke.tones.iter().map(|tone| tone.key).collect();
        let name = moss_project_model::Chord::of_pitches(&pitches).map(|chord| {
            div()
                .flex_none()
                .text_size(px(23.))
                .line_height(px(24.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(signal(on, look::GREEN))
                .debug_selector(|| "chord-name".into())
                .child(chord.symbol())
        });
        let rule = || div().flex_none().h(px(16.)).child(look::divider());
        let before = name.is_some().then(rule);
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(12.))
            .whitespace_nowrap()
            .child(says_keys(self.state, &keys, 130., 3).flex_none())
            .children(before)
            .children(name)
            .child(rule())
    }

    /// What stands between the two keyboards, the most important first.
    fn message(&self, shown: &Shown) -> Option<String> {
        let numbers = Numbers(shown.heard);
        let key = self.stroke.key;
        if let Some(refused) = self.refused {
            return Some(refused.word().into());
        }
        if !numbers.is_inside(key) {
            return Some(t!("Pass Through").into());
        }
        let is_empty = numbers.voices(key).iter().all(Option::is_none);
        match (numbers.is_per_key(), is_empty) {
            (true, true) => {
                let key = key_name(key);
                Some(t!("No chord on {key}, it is silent", key))
            }
            (true, false) => (!self.plays()).then(|| t!("Click keys to build the chord").into()),
            (false, true) => Some(t!("Click a key below to add a note").into()),
            (false, false) => {
                let is_told = !self.plays() && has_the_voices_of_its_preset(shown);
                is_told.then(|| t!("Click keys to build the chord").into())
            }
        }
    }

    /// On the side where the lines leave more room.
    fn between_keys(&self, says: String) -> (Frame, Div) {
        let (left, _, wide, _) = ABOVE;
        let key = pictures::middle(self.keys(), self.stroke.key);
        let ends = self.stroke.tones.iter();
        let ends = ends.map(|tone| pictures::middle(self.keys(), tone.key));
        let (least, most) = ends.fold((key, key), |(least, most), x| (least.min(x), most.max(x)));
        let has_lines = !self.stroke.tones.is_empty();
        let is_right = has_lines && least - left < left + wide - most;
        let word = div()
            .px(px(5.))
            .rounded(px(3.))
            .bg(rgb(tags::GROUND))
            .text_size(px(11.))
            .line_height(px(18.))
            .text_color(rgb(DIM))
            .debug_selector(|| "between-keys".into())
            .child(says);
        let row = div().flex().whitespace_nowrap();
        let row = if is_right { row.justify_end() } else { row };
        ((left - 1., 191., wide - 2., 18.), row.child(word))
    }
}

/// Whether nobody has moved a voice since the preset came, one of ours or that of a new device.
fn has_the_voices_of_its_preset(shown: &Shown) -> bool {
    let name = &shown.data.sound.name;
    let presets = Face::Midi(MidiEffect::Chord).presets().iter();
    let preset = presets.clone().find(|preset| preset.name == *name);
    let sound = match preset.map(InstrumentPreset::to_sound) {
        Some(Ok(sound)) => sound.knobs,
        None if name.is_empty() => BTreeMap::new(),
        _ => return false,
    };
    let (now, then) = (Numbers(shown.values), Numbers(&sound));
    VOICES.iter().all(|id| now.get(*id) == then.get(*id))
}

/// A staircase of the notes that sound, from the key up to an octave and a half above it. Each step
/// leans as the strum does.
fn sketch(values: &BTreeMap<u16, f64>, (width, height): (f32, f32)) -> Sketch {
    let numbers = Numbers(values);
    let (low, high) = numbers.range();
    let root = example_key(low, high);
    let tones = Stroke::of(numbers, root).tones;
    let wide = width / tones.len().max(1) as f32;
    let strum = (numbers.get(STRUM) / 960.) as f32;
    let lean = 0.16 * strum.sqrt().min(0.64);
    let steps = tones.iter().enumerate().flat_map(|(n, tone)| {
        let up = (f32::from(tone.key) - f32::from(root)) / 18.;
        let is_down = match numbers.get(DIRECTION) {
            HIGH_TO_LOW => true,
            direction => direction > HIGH_TO_LOW && n % 2 == 1,
        };
        let lean = if is_down { -lean } else { lean };
        let x = n as f32 * wide;
        [(x, up - lean), (x + wide, up + lean)]
    });
    let place = |(x, up): (f32, f32)| (x, height * (0.92 - 0.84 * up.clamp(0., 1.)));
    Sketch::default().line(steps.map(place).collect(), 1.2, Ink::Front)
}

fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let numbers = Numbers(shown.values);
    let strum = ticks_note(numbers.get(STRUM), shown.song.bpm);
    let mut notes = BTreeMap::from([(STRUM, strum)]);
    if numbers.get(VOICING) == AS_SET {
        let quiet = t!("Works with every Voicing but As Set");
        notes.entry(LOWEST).or_default().quiet = Some(quiet);
    }
    for id in VOICES {
        let note = notes.entry(id).or_default();
        note.says = Some(interval(numbers.get(id)));
        note.typed = Some(Rc::new(read_interval));
    }
    for id in OF_KEY {
        let is_off = shown.values.get(&id).is_none_or(|pitch| *pitch >= NONE);
        let note = notes.entry(id).or_default();
        note.says = is_off.then(|| t!("Off").into());
        note.typed = Some(Rc::new(|text| is_off_word(text).then_some(NONE)));
    }
    notes
}

fn interval(semitones: f64) -> String {
    let semitones = semitones.round();
    if semitones >= OFF {
        return t!("Off").into();
    }
    let value = match semitones {
        0. => "0".into(),
        _ => format!("{semitones:+}").replace('-', "−"),
    };
    format!("{value} {}", t!("st" as short))
}

fn read_interval(text: &str) -> Option<f64> {
    if is_off_word(text) {
        return Some(OFF);
    }
    let number = text.trim().trim_start_matches('+').replace('−', "-");
    number.trim_end_matches("st").trim().parse().ok()
}

fn is_off_word(text: &str) -> bool {
    let words = [n!("Off").0, t!("Off")];
    words
        .iter()
        .any(|word| text.trim().eq_ignore_ascii_case(word))
}

/// The numbers that give these keys a chord of their own.
#[cfg(any(test, feature = "capture"))]
fn chords_of(keys: &[(u8, &[u8])]) -> Vec<(u16, f64)> {
    let chords = keys.iter().flat_map(|(key, pitches)| {
        let pitches = pitches.iter().map(|pitch| f64::from(*pitch));
        (chord_start(*key)..).zip(pitches)
    });
    [(MODE, 1.)].into_iter().chain(chords).collect()
}

/// The card Keys lies on that of the knobs. In Per Key a button needs the room below it.
fn range_frame(is_per_key: bool) -> Frame {
    (560., if is_per_key { 356. } else { 371. }, 244., 72.)
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let is_per_key = params.value(MODE) == 1.;
    let (left, top, ..) = layout.knobs();
    let dials = [
        (STRUM, Large, 114.),
        (TILT, Middle, 104.),
        (LOWEST, Middle, 100.),
    ];
    let dials = dials.map(|(id, ring, width)| Slot::new(id, ring).wide(width));
    let field = |y: f32, id| {
        let at = (340. - left, y - top, 214., 24.);
        placed(at).child(look::datum(params, id))
    };
    let card = look::open_card(layout.knobs(), n!("Chord"))
        .child(placed((0., 0., 318., 124.)).child(look::knobs(params, on, dials)))
        .child(field(379., VOICING))
        .child(field(409., DIRECTION));
    let store = is_per_key.then(|| {
        let button = look::action(panel, "store-chord", n!("Store for Key"), false, store, cx);
        placed((568., 424., 228., 24.)).child(button)
    });
    div()
        .child(card)
        .child(range_card(params, range_frame(is_per_key), RANGE, &[]))
        .children(store)
}

fn stage(panel: &Panel, _: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let is_per_key = params.value(MODE) == 1.;
    let voice = |n: usize| {
        let field = match is_per_key {
            true => look::narrow_datum(panel.numbers(cx), OF_KEY[n]),
            false => look::narrow_datum(params, VOICES[n]),
        };
        placed((24. + 92.5 * n as f32, 302., 88.5, 24.)).child(field)
    };
    let own = panel.own::<Chords>(cx);
    let (x, _, w, _) = ABOVE;
    let line = (x, pictures::LINE - 12., w, 24.);
    div()
        .child(placed((630., 54., 166., 24.)).child(look::tabs(params, MODE)))
        .child(above(panel, cx))
        .child(below(panel, cx))
        .child(range_grips(params, "line-grip", line, own.keys(), RANGE))
        .children((0..VOICES.len()).map(voice))
        .child(grips(panel, cx))
}

/// What the song and the curves say now, with the chords of the keys.
fn with_heard<T>(panel: &Panel, cx: &App, read: impl FnOnce(Numbers) -> T) -> T {
    let (_, live) = panel.family.as_ref().expect("a family window");
    read(Numbers(live.read(cx).shown().heard))
}

/// The keys of the stops for Tab.
const KEYS_ABOVE: &str = "keys-above";
const KEYS_BELOW: &str = "keys-below";

/// A keyboard. One sees the key at which the arrows are only while they are there.
#[derive(IntoElement)]
struct Board {
    focus: FocusHandle,
    touch: Touch,
}

impl RenderOnce for Board {
    fn render(self, w: &mut Window, _: &mut App) -> impl IntoElement {
        let Self { focus, mut touch } = self;
        let is_seen = focus.is_focused(w) && w.last_input_was_keyboard();
        touch.cursor = touch.cursor.filter(|_| is_seen);
        touch
    }
}

fn board(
    panel: &Panel,
    at: Frame,
    (stop, name): (&'static str, String),
    touch: Touch,
    typed: fn(&mut Panel, &KeyDownEvent, &mut Context<Panel>),
    cx: &Context<Panel>,
) -> Div {
    let params = panel.parameters.read(cx);
    let face = named(div(), stop.into(), name);
    let focus = params.stop_focus(stop, cx);
    let face = params
        .stop(face, stop, cx)
        // The edge of a key says it better than one around all of them.
        .focus_visible(|s| s)
        .on_key_down(cx.listener(move |panel, e, _, cx| typed(panel, e, cx)))
        .child(Board { focus, touch });
    placed(at).child(face)
}

/// Says the key that a hand presses, and nothing of when it lets go.
fn touched(
    press: fn(&mut Panel, u8, &mut Context<Panel>),
    cx: &Context<Panel>,
) -> Rc<parts::notes::Play> {
    let view = cx.weak_entity();
    Rc::new(move |key, velocity, cx| {
        if velocity.is_some() {
            view.update(cx, |panel, cx| press(panel, key, cx)).ok();
        }
    })
}

/// The key that the window is about, also before the next news.
fn subject(panel: &Panel, cx: &App) -> u8 {
    let own = panel.own::<Chords>(cx);
    with_heard(panel, cx, |numbers| own.subject(panel.open, numbers).0)
}

fn above(panel: &Panel, cx: &Context<Panel>) -> Div {
    let key = subject(panel, cx);
    let name = [t!("Input"), &key_name(key)].join(t!(", " as list));
    let touch = Touch {
        id: "touch-above",
        keys: panel.own::<Chords>(cx).keys(),
        cursor: Some(key),
        play: touched(choose, cx),
    };
    board(panel, ABOVE, (KEYS_ABOVE, name), touch, type_above, cx)
}

/// The window is about this key from now on, until somebody plays another one.
fn choose(panel: &mut Panel, key: u8, cx: &mut Context<Panel>) {
    panel.tell(cx, |own: &mut Chords| {
        own.refused = None;
        own.is_chosen = true;
    });
    let chosen = Some(key.into());
    let open = Open {
        chosen,
        ..panel.open
    };
    panel.show(open, cx);
}

/// Where a key of the computer brings one from here, an octave with Up and Down.
fn next_key(press: Press, from: u8) -> Option<u8> {
    let by = match press {
        Press::Step { across: 0, up, .. } => 12 * i32::from(up),
        Press::Step { across, .. } => i32::from(across),
        Press::Ten(by) => 12 * i32::from(by),
        Press::End(to) => 127 * i32::from(to),
        _ => return None,
    };
    Some((i32::from(from) + by).clamp(0, 127) as u8)
}

fn type_above(panel: &mut Panel, e: &KeyDownEvent, cx: &mut Context<Panel>) {
    let key = subject(panel, cx);
    let next = match Press::of(e, cx) {
        Some(Press::Click) => Some(key),
        Some(press) => next_key(press, key),
        None => None,
    };
    if let Some(next) = next {
        choose(panel, next, cx);
        cx.stop_propagation();
    }
}

/// The key at which the arrows are below. It stays in the picture.
fn cursor(panel: &Panel, cx: &App) -> u8 {
    let own = panel.own::<Chords>(cx);
    let last = own.from.saturating_add(pictures::COUNT - 1).min(127);
    let key = own.cursor.unwrap_or_else(|| subject(panel, cx));
    key.clamp(own.from, last)
}

fn below(panel: &Panel, cx: &Context<Panel>) -> Div {
    let own = panel.own::<Chords>(cx);
    let at = cursor(panel, cx);
    let (voice, sounds) = with_heard(panel, cx, |numbers| {
        let stroke = own.now(numbers);
        let change = click(numbers, &stroke, at).ok().flatten();
        let goes = change.filter(|(_, to)| to.is_none());
        (goes.map(|(voice, _)| voice), stroke.has(at))
    });
    let voice = voice.map(|n| crate::widgets::parameters::name_of(&OF_KEYS[n]).to_owned());
    let sounds = sounds.then(|| t!("sounds" as key).to_owned());
    let name = [t!("Output").to_owned(), key_name(at)];
    let name: Vec<_> = name.into_iter().chain(sounds).chain(voice).collect();
    let touch = Touch {
        id: "touch-below",
        keys: own.keys(),
        cursor: Some(at),
        play: touched(press_below, cx),
    };
    let name = (KEYS_BELOW, name.join(t!(", " as list)));
    board(panel, BELOW, name, touch, type_below, cx)
}

/// Adds a voice at this key, or takes that away which sounds there.
fn press_below(panel: &mut Panel, key: u8, cx: &mut Context<Panel>) {
    let pressed = subject(panel, cx);
    let change = with_heard(panel, cx, |numbers| {
        if !numbers.is_inside(pressed) {
            return Ok(None);
        }
        let change = click(numbers, &Stroke::of(numbers, pressed), key)?;
        Ok(change.map(|to| (to, moved(numbers.voices(pressed), to), numbers.is_per_key())))
    });
    let refused = change.as_ref().err().copied();
    panel.tell(cx, |own: &mut Chords| {
        own.refused = refused;
        own.cursor = Some(key);
    });
    match change {
        Ok(Some((_, chord, true))) => {
            cx.emit(PanelEvent::Chord(panel.data.slot, pressed, chord));
        }
        Ok(Some(((voice, to), _, false))) => {
            let interval = |to: u8| f64::from(to) - f64::from(pressed);
            cx.emit(PanelEvent::ChangeVoice {
                slot: panel.data.slot,
                voice: (VOICES[voice], to.map_or(OFF, interval)),
            });
        }
        Ok(None) | Err(_) => {}
    }
}

fn type_below(panel: &mut Panel, e: &KeyDownEvent, cx: &mut Context<Panel>) {
    let at = cursor(panel, cx);
    let is_plain = !e.keystroke.modifiers.modified();
    let deletes = is_plain && matches!(e.keystroke.key.as_str(), "backspace" | "delete");
    match Press::of(e, cx) {
        _ if deletes => {
            let own = panel.own::<Chords>(cx);
            if with_heard(panel, cx, |numbers| own.now(numbers).has(at)) {
                press_below(panel, at, cx);
            }
        }
        Some(Press::Click) => press_below(panel, at, cx),
        Some(press) => {
            let Some(next) = next_key(press, at) else {
                return;
            };
            panel.tell(cx, |own: &mut Chords| {
                own.refused = None;
                own.cursor = Some(next);
            });
        }
        None => return,
    }
    cx.stop_propagation();
}

/// Writes what the voices make of this key as the chord of the key itself.
fn store(panel: &mut Panel, cx: &mut Context<Panel>) {
    let key = subject(panel, cx);
    let chord = with_heard(panel, cx, |numbers| {
        let shifts = VOICES.map(|id| numbers.get(id)).into_iter();
        let pitches = shifts.filter(|shift| *shift < OFF);
        let pitches = pitches.map(|shift| i32::from(key) + shift.round() as i32);
        let chord = pitches.filter_map(|pitch| u8::try_from(pitch).ok());
        chord.filter(|pitch| *pitch < 128).collect()
    });
    cx.emit(PanelEvent::Chord(panel.data.slot, key, chord));
}

/// The grips in the plot and their names. One note alone has nothing to spread.
fn grips(panel: &Panel, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let (_, live) = panel.family.as_ref().expect("a family window");
    let shown = live.read(cx).shown();
    let plot = pictures::Plot::of(panel.own(cx), &shown);
    let mut names_of = Vec::new();
    let mut all = Vec::new();
    if let Some((strum, tilt)) = plot.grips() {
        let [strum, tilt] = [strum, tilt].map(|(x, y)| point(px(x), px(y)));
        let scale = plot.clone();
        let value = move |at: Pos| vec![(STRUM, scale.strum(at.x.into()))];
        let pull = Pull::to("strum".into(), vec![STRUM], strum, value);
        all.push(grip_at(params, strum, Way::Across, pull));
        let top = plot.top();
        let value = move |at: Pos| vec![(TILT, pictures::tilt(top, at.y.into()))];
        let pull = Pull::to("tilt".into(), vec![TILT], tilt, value);
        all.push(grip_at(params, tilt, Way::Up, pull));

        let mut tilts = look::name(params, tilt, &[TILT]);
        let is_tilted = tilts.is_held || tilts.hand.is_some();
        // Its value needs the place of the other name.
        if !is_tilted || params.holds(STRUM) || params.hand(STRUM).is_some() {
            let beside = if plot.is_down() { 18. } else { -18. };
            let end = Side::EndsAt(strum + point(px(-14.), px(beside)));
            let room = live::bounds((pictures::PLOT.0 - 33., 92., 210., 232.));
            let name = look::name(params, strum, &[STRUM]).side(end).needed();
            names_of.push(name.within(room));
        }
        if !is_tilted {
            // At rest there is only room for the name.
            tilts.says.iter_mut().for_each(|(_, value)| value.clear());
        }
        let end = Side::EndsAt(point(tilt.x - px(18.), tilt.y.min(px(110.))));
        names_of.push(tilts.side(end));
    }
    // Who holds an end of the range looks at the line, and the fields are far below.
    for id in RANGE.into_iter().filter(|id| params.holds(*id)) {
        let x = pictures::middle(panel.own::<Chords>(cx).keys(), params.value(id) as u8);
        let name = look::name(params, point(px(x), px(pictures::LINE)), &[id]);
        names_of.push(name.needed());
    }
    let names = names(names_of, plot.bars().map(live::bounds).collect());
    let names = names.absolute().inset_0().size_full();
    div()
        .child(placed((0., 0., 820., 336.)).child(names))
        .children(all)
}
