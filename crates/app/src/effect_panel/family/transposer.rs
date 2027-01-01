//! The Transposer shows which key each strike becomes, with the scale on the lower keyboard.

use super::*;
use crate::widgets::parameters::Press;
use gpui::{FontWeight, KeyDownEvent, rgb};
use live::{Picture, Wants};
use look::{Ring::*, Slot};
use moss_effects::Kind;
use moss_project_model::{KeySignature, MidiChain, MidiEffect, PlayNote, TICKS_PER_QUARTER, Ticks};
use own::{Own, Turned};
use parts::notes::Keys;
use parts::strikes::{Down, State, Strikes};
use parts::{Frame, placed};
use sketch::{Ink, Sketch};
use std::cell::{Ref, RefCell};
use std::sync::LazyLock;

#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures;
mod pictures;
#[cfg(test)]
mod tests;

const DEVICE: Face = Face::Midi(MidiEffect::Transposer);
pub(super) const BY: u16 = 3020;
const SCALE: u16 = 3021;
const ROOT: u16 = 3022;
const OUTSIDE: u16 = 4288;
const MORE: u16 = 4289;
const STEPS: u16 = 4290;
const TONES: [u16; 12] = [
    4291, 4292, 4293, 4294, 4295, 4296, 4297, 4298, 4299, 4300, 4301, 4302,
];
const SONG_KEY: f64 = 1.;
const OWN_NOTES: f64 = 2.;
const SCALE_MENU: u16 = 1;

const FROM: u8 = 60;
const COUNT: u8 = 24;
const UPPER: Keys = Keys {
    from: FROM,
    count: COUNT,
};
const EXAMPLE: [u8; 2] = [66, 69];
const EDIT_SCALE: &str = "transposer-keys";

const LAYOUT: Layout = Layout::NARROW_PLAIN.with_preset_width(320.);

/// The items of the two knobs in the order in which the one menu shows them.
const CHOICES: [(u16, usize); 22] = [
    (SCALE, 0),
    (MORE, 1),
    (MORE, 2),
    (SCALE, 1),
    (SCALE, 2),
    (MORE, 3),
    (MORE, 4),
    (SCALE, 3),
    (SCALE, 4),
    (SCALE, 5),
    (SCALE, 6),
    (MORE, 5),
    (MORE, 6),
    (MORE, 7),
    (MORE, 8),
    (MORE, 9),
    (MORE, 10),
    (MORE, 11),
    (MORE, 12),
    (MORE, 13),
    (MORE, 14),
    (MORE, 15),
];
/// Both knobs as one choice, with the names that their items have.
static MENU: LazyLock<[Parameter; 1]> = LazyLock::new(|| {
    let item = |(id, item): (u16, usize)| parameter(id).items().expect("a choice")[item];
    let items: &'static [&'static str] = Vec::leak(CHOICES.map(item).into());
    [Parameter::new(
        SCALE_MENU,
        n!("Scale").0,
        Kind::Choice(items),
        0.,
    )]
});

pub(super) const TRANSPOSER: Family = Family {
    sizes: |_| &[LAYOUT],
    title: |_, _, _| Vec::new(),
    aside: |_| None,
    stage,
    cards,
    notes,
    live: || Box::new(Transposer::default()),
    sketch,
    own: Some(Own {
        parameters: || &*MENU,
        values: |shown| [(SCALE_MENU, selected(shown.values) as f64)].into(),
        about: |_| Vec::new(),
        turn: |numbers, _| {
            let n = MENU[0].item(numbers[&SCALE_MENU]);
            let mut knobs = selection(n);
            if knobs[1].1 != 0. {
                // The parameter menu belongs to the knob that selects the current scale.
                knobs.swap(0, 1);
            }
            Turned::Knobs(knobs.into())
        },
    }),
};

fn parameter(id: u16) -> &'static Parameter {
    DEVICE
        .parameters()
        .iter()
        .find(|p| p.id == id)
        .expect("a Transposer parameter")
}

fn number(values: &BTreeMap<u16, f64>, id: u16) -> f64 {
    let p = parameter(id);
    p.clamp(values.get(&id).copied().unwrap_or(p.default))
        .round()
}

fn selected(values: &BTreeMap<u16, f64>) -> usize {
    let more = number(values, MORE) as usize;
    let knob = if more == 0 {
        (SCALE, number(values, SCALE) as usize)
    } else {
        (MORE, more)
    };
    CHOICES
        .iter()
        .position(|&choice| choice == knob)
        .expect("every scale is in the menu")
}

fn selection(index: usize) -> [(u16, f64); 2] {
    let (id, item) = CHOICES[index];
    let mut knobs = [(SCALE, 0.), (MORE, 0.)];
    knobs[usize::from(id == MORE)].1 = item as f64;
    knobs
}

fn tone_id(key: u8) -> u16 {
    TONES[usize::from(key % 12)]
}

fn name(key: u8) -> String {
    let names = parameter(ROOT).items().expect("the twelve root names");
    let tone = names[usize::from(key % 12)];
    let octave = i16::from(key) / 12 - 2;
    format!("{tone}{octave}").replace('-', "−")
}

fn song_name(key: KeySignature) -> String {
    let tonic = key.tonic().to_string().replace('#', "♯").replace('b', "♭");
    if key.is_minor() {
        t!("{tonic} minor", tonic)
    } else {
        t!("{tonic} major", tonic)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Route {
    to: Option<u8>,
    corrected: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Setting {
    by: i32,
    root: u8,
    tones: u16,
    song_key: KeySignature,
    own: bool,
}

impl Setting {
    fn of(chain: &MidiChain, heard: &BTreeMap<u16, f64>) -> Self {
        Self::at(chain, heard, 0).expect("the window's Transposer")
    }

    fn at(chain: &MidiChain, heard: &BTreeMap<u16, f64>, tick: Ticks) -> Option<Self> {
        let (root, tones) = chain.scale(tick)?;
        Some(Self {
            by: number(heard, BY) as i32,
            root,
            tones,
            song_key: chain.song_key(tick),
            own: number(heard, MORE) == OWN_NOTES,
        })
    }

    fn corrects(self, key: u8) -> bool {
        self.tones != 0 && !self.contains(i32::from(key) + self.by)
    }

    fn contains(self, key: i32) -> bool {
        self.tones & (1 << (key - i32::from(self.root)).rem_euclid(12)) != 0
    }

    fn tone_is_on(self, key: u8) -> bool {
        (!self.own && self.tones == 0) || self.contains(i32::from(key))
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Map {
    routes: [Route; COUNT as usize],
    lower_from: u8,
    setting: Setting,
}

impl Map {
    /// What one hears now, in a part of the song with this key.
    fn of(heard: &BTreeMap<u16, f64>, song_key: KeySignature) -> Self {
        let chain = MidiChain::alone(MidiEffect::Transposer, heard).with_key_at(0, song_key);
        let setting = Setting::of(&chain, heard);
        let keys = destinations::<{ COUNT as usize }>(chain);
        let routes = std::array::from_fn(|i| Route {
            to: keys[i],
            corrected: setting.corrects(FROM + i as u8),
        });
        let mut total = 0;
        let mut sent = 0;
        for (i, to) in keys.into_iter().enumerate() {
            if let Some(to) = to {
                total += i32::from(to) - (i32::from(FROM) + i as i32);
                sent += 1;
            }
        }
        let mean = if sent == 0 {
            setting.by as f32
        } else {
            total as f32 / sent as f32
        };
        let lower_from = (i32::from(FROM) + 12 * (mean / 12.).round() as i32).clamp(0, 96) as u8;
        Self {
            routes,
            lower_from,
            setting,
        }
    }

    fn lower(&self) -> Keys {
        Keys {
            from: self.lower_from,
            count: COUNT,
        }
    }

    fn route(&self, key: u8) -> Route {
        self.routes[usize::from(key - FROM)]
    }
}

/// The start ties each reply to its input, even when several keys end up on the same note.
fn destinations<const N: usize>(chain: MidiChain) -> [Option<u8>; N] {
    let input: [PlayNote; N] = std::array::from_fn(|i| PlayNote {
        start: i as Ticks,
        end: i as Ticks + 1,
        key: FROM + i as u8,
        velocity: 100,
        hold: Default::default(),
    });
    let mut out = [None; N];
    for note in chain.plays(&input, N as Ticks + 1) {
        if let Some(place) = out.get_mut(note.start as usize) {
            *place = Some(note.key);
        }
    }
    out
}

struct Asked {
    heard: BTreeMap<u16, f64>,
    map: Map,
}

#[derive(Clone, Copy)]
struct Way {
    note: Down,
    to: Option<u8>,
    corrected: bool,
}

struct Transposer {
    last: RefCell<Option<Asked>>,
    cursor: u8,
    strikes: Strikes,
    held: BTreeMap<u8, Way>,
    recent: BTreeMap<u8, Way>,
}

impl Default for Transposer {
    fn default() -> Self {
        Self {
            last: RefCell::new(None),
            cursor: 0,
            strikes: Strikes::new(1),
            held: BTreeMap::new(),
            recent: BTreeMap::new(),
        }
    }
}

impl Transposer {
    fn follow(&self, heard: &BTreeMap<u16, f64>, song_key: KeySignature) -> Wants {
        let mut last = self.last.borrow_mut();
        let before = last.as_ref();
        if before.is_some_and(|it| it.heard == *heard && it.map.setting.song_key == song_key) {
            return Wants::default();
        }
        let map = Map::of(heard, song_key);
        let controls = |map: &Map| (map.setting, map.lower_from);
        let wants = Wants {
            pictures: before.is_none_or(|it| it.map != map),
            controls: before.is_none_or(|it| controls(&it.map) != controls(&map)),
        };
        *last = Some(Asked {
            heard: heard.clone(),
            map,
        });
        wants
    }

    fn shown_map(&self, heard: &BTreeMap<u16, f64>) -> Ref<'_, Map> {
        // A window may be painted once before the player has sent its first news.
        if self.last.borrow().is_none() {
            self.follow(heard, KeySignature::default());
        }
        self.map()
    }

    /// The hand can press again before the song has answered.
    fn expect(&self, knobs: &[(u16, f64)]) {
        let now = self.last.borrow().as_ref().map(|now| {
            let heard = now.heard.clone().into_iter();
            let heard = heard.chain(knobs.iter().copied()).collect();
            (heard, now.map.setting.song_key)
        });
        if let Some((heard, song_key)) = now {
            self.follow(&heard, song_key);
        }
    }

    /// While it is off, it shows what it would do.
    fn state(&self, on: bool) -> State {
        if on {
            self.strikes.state()
        } else {
            State::Example
        }
    }

    fn ways(&self, map: &Map, state: State) -> Vec<Way> {
        match state {
            State::Example => EXAMPLE
                .map(|key| {
                    let Route { to, corrected } = map.route(key);
                    let note = Down {
                        key,
                        tick: 0,
                        velocity: 100,
                    };
                    Way {
                        note,
                        to,
                        corrected,
                    }
                })
                .into(),
            State::Playing => self
                .held
                .values()
                .filter(|way| self.strikes.held.contains(&way.note))
                .copied()
                .collect(),
            State::LastPlayed => self.recent.values().copied().collect(),
        }
    }

    fn lit(&self, map: &Map, state: State, ways: &[Way]) -> Vec<pictures::Lit> {
        if state == State::LastPlayed {
            return Vec::new();
        }
        ways.iter()
            .map(|way| {
                let sounds = state == State::Example
                    || way
                        .to
                        .is_some_and(|key| self.strikes.sounds.iter().any(|note| note.key == key));
                pictures::Lit::of(*way, map.lower(), sounds)
            })
            .collect()
    }

    fn map(&self) -> Ref<'_, Map> {
        Ref::map(self.last.borrow(), |last| {
            &last.as_ref().expect("a map has been asked").map
        })
    }
}

impl Alive for Transposer {
    fn forget(&mut self) {
        self.strikes.forget();
        self.held.clear();
        self.recent.clear();
    }

    fn hear(&mut self, news: &News, _: Open) -> Wants {
        let at = (news.song.beat * TICKS_PER_QUARTER as f64).round() as Ticks;
        let mut wants = self.follow(news.heard, news.ask.song_key(at));
        let Self {
            strikes,
            held,
            recent,
            ..
        } = self;
        wants.pictures |= strikes.hear_each(news, |strike, chain| {
            let note = strike.note;
            let setting = chain.and_then(|chain| Setting::at(chain, news.heard, note.tick));
            let way = Way {
                note,
                to: strike.out.first().map(|out| out.key),
                corrected: setting.is_some_and(|setting| setting.corrects(note.key)),
            };
            held.insert(note.key, way);
            recent.insert(note.key, way);
        });
        recent.retain(|_, way| strikes.chord.contains(&way.note));
        held.retain(|_, way| strikes.keeps(way.note));
        wants
    }

    fn pictures(&self, shown: &Shown, _: Layout) -> Vec<Picture> {
        let (map, state) = (self.shown_map(shown.heard), self.state(shown.is_on));
        let lit = self.lit(&map, state, &self.ways(&map, state));
        vec![
            pictures::keyboards(&map, shown.is_on),
            pictures::ruler(map.setting.by, shown.is_on),
            pictures::playing(&map, lit, shown.is_on),
        ]
    }

    fn words(&self, shown: &Shown, _: Layout) -> Vec<(Frame, Div)> {
        let map = self.shown_map(shown.heard);
        let state = self.state(shown.is_on);
        let ways = self.ways(&map, state);
        let lit = self.lit(&map, state, &ways);
        pictures::words(&map, state, &ways, &lit, shown.is_on)
    }
}

fn key_cursor(panel: &Panel, cx: &App) -> (Keys, u8) {
    let own = panel.own::<Transposer>(cx);
    let keys = own.shown_map(panel.parameters.read(cx).values()).lower();
    (keys, keys.from + own.cursor)
}

fn type_scale(panel: &mut Panel, event: &KeyDownEvent, cx: &mut Context<Panel>) {
    let (keys, key) = key_cursor(panel, cx);
    match Press::of(event, cx) {
        Some(Press::Click) => switch_tone(panel, key, cx),
        // It would take away what is selected in the song.
        None if matches!(event.keystroke.key.as_str(), "backspace" | "delete") => {}
        Some(press @ Press::Step { .. }) => {
            if let Some(next) = midi::next_key(press, key)
                && (keys.from..keys.from + keys.count).contains(&next)
            {
                panel.tell(cx, |own: &mut Transposer| own.cursor = next - keys.from);
            }
        }
        _ => return,
    }
    cx.stop_propagation();
}

fn switch_tone(panel: &mut Panel, key: u8, cx: &mut Context<Panel>) {
    let (setting, from) = {
        let own = panel.own::<Transposer>(cx);
        let map = own.shown_map(panel.parameters.read(cx).values());
        (map.setting, map.lower_from)
    };
    let id = tone_id(key);
    let value = |on: bool| f64::from(u8::from(on));
    let knobs = if setting.own {
        vec![(id, value(!setting.tone_is_on(key)))]
    } else {
        TONES
            .into_iter()
            .enumerate()
            .map(|(tone, knob)| {
                let on = setting.tone_is_on(tone as u8);
                (knob, value(on != (knob == id)))
            })
            .chain([(MORE, OWN_NOTES), (SCALE, 0.)])
            .collect()
    };
    panel.tell(cx, |own: &mut Transposer| {
        own.cursor = key.saturating_sub(from).min(COUNT - 1);
        own.expect(&knobs);
    });
    panel.touch_number(id);
    cx.emit(PanelEvent::ChangeKnobs {
        slot: panel.data.slot,
        label: n!("Change Scale").0,
        knobs,
    });
}

fn signed(number: i32) -> String {
    if number == 0 {
        "0".into()
    } else {
        format!("{number:+}").replace('-', "−")
    }
}

fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let chain = MidiChain::alone(MidiEffect::Transposer, shown.heard);
    let no_scale = chain.scale(0).is_some_and(|(_, tones)| tones == 0);
    let transpose = signed(number(shown.values, BY) as i32);
    let steps = signed(number(shown.values, STEPS) as i32);
    [
        (
            BY,
            Note {
                says: Some(t!("{value} st", value = transpose)),
                ..Note::default()
            },
        ),
        (
            STEPS,
            Note {
                says: Some(steps),
                quiet: no_scale.then(|| t!("There is no scale")),
                ..Note::default()
            },
        ),
        (
            SCALE_MENU,
            Note {
                lines: crate::widgets::parameters::Lines::Groups(&[3, 7, 9, 14, 18]),
                ..Note::default()
            },
        ),
    ]
    .into()
}

fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let map = panel.own::<Transposer>(cx).shown_map(params.values());
    let more = params.value(MORE);
    let (x, y, width, _) = layout.stage_end();
    let dot = look::automation(params, SCALE, on).or_else(|| look::automation(params, MORE, on));
    let root = match more {
        OWN_NOTES => None,
        SONG_KEY => Some(
            look::choice_text(song_name(map.setting.song_key))
                .debug_selector(|| "transposer-song-key".into()),
        ),
        _ => Some(look::compact_choice(
            params,
            ROOT,
            look::automation(params, ROOT, on),
        )),
    };
    let row = placed((x, y + 3., width, 24.))
        .flex()
        .justify_end()
        .gap(px(4.))
        .child(look::compact_choice(panel.numbers(cx), SCALE_MENU, dot))
        .children(root);
    div()
        .child(row)
        .child(pictures::lower_control(panel, &map, cx))
        .child(pictures::grip(params))
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let knobs = [
        Slot::new(BY, Large).wide(122.),
        Slot::new(STEPS, Middle).wide(110.),
    ];
    let (left, top, _, height) = layout.knobs();
    let title = parts::heading(params.name(OUTSIDE))
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(look::INK));
    let outside = look::pictured_tabs(params, OUTSIDE, pictures::outside_icon);
    div().child(
        look::lit_card(layout.knobs(), n!("Transposer"))
            .child(placed((0., 0., 232., height)).child(look::knobs(params, on, knobs)))
            .child(placed((258. - left, 371. - top, 278., 16.)).child(title))
            .child(placed((258. - left, 397. - top, 278., 44.)).child(outside)),
    )
}

fn sketch(values: &BTreeMap<u16, f64>, (width, height): (f32, f32)) -> Sketch {
    let keys = destinations::<12>(MidiChain::alone(MidiEffect::Transposer, values));
    let step = width / keys.len() as f32;
    let steps = keys.into_iter().enumerate().flat_map(|(i, key)| {
        let up = key.map_or(-1., |key| ((f32::from(key) - 65.5) / 8.).tanh());
        let y = height * (0.5 - 0.42 * up);
        [(i as f32 * step, y), ((i + 1) as f32 * step, y)]
    });
    Sketch::default().line(steps.collect(), 1.2, Ink::Front)
}
