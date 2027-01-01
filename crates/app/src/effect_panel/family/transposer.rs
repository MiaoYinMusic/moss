//! The Transposer shows which key each strike becomes, with the scale on the lower keyboard.

use super::*;
use gpui::{FontWeight, rgb};
use live::{Picture, Wants};
use look::{Ring::*, Slot};
use moss_effects::Kind;
use moss_project_model::{KeySignature, MidiChain, MidiEffect, PlayNote, TICKS_PER_QUARTER, Ticks};
use own::{Own, Turned};
use parts::notes::Keys;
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
const BY: u16 = 3020;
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
        let (root, tones) = chain.scale(0).expect("the window's Transposer");
        Self {
            by: number(heard, BY) as i32,
            root,
            tones,
            song_key: chain.song_key(0),
            own: number(heard, MORE) == OWN_NOTES,
        }
    }

    fn contains(self, key: i32) -> bool {
        self.tones & (1 << (key - i32::from(self.root)).rem_euclid(12)) != 0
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
        let routes = std::array::from_fn(|i| {
            let after_transpose = i32::from(FROM) + i as i32 + setting.by;
            Route {
                to: keys[i],
                corrected: setting.tones != 0 && !setting.contains(after_transpose),
            }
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

#[derive(Default)]
struct Transposer {
    last: RefCell<Option<Asked>>,
}

impl Transposer {
    fn follow(&self, heard: &BTreeMap<u16, f64>, song_key: KeySignature) -> Wants {
        let mut last = self.last.borrow_mut();
        let before = last.as_ref();
        if before.is_some_and(|it| it.heard == *heard && it.map.setting.song_key == song_key) {
            return Wants::default();
        }
        let map = Map::of(heard, song_key);
        let controls = |map: &Map| (map.setting.song_key, map.lower_from);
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

    fn map(&self) -> Ref<'_, Map> {
        Ref::map(self.last.borrow(), |last| {
            &last.as_ref().expect("a map has been asked").map
        })
    }
}

impl Alive for Transposer {
    fn hear(&mut self, news: &News, _: Open) -> Wants {
        let at = (news.song.beat * TICKS_PER_QUARTER as f64).round() as Ticks;
        let song_key = news.ask.chain().map(|chain| chain.song_key(at));
        self.follow(news.heard, song_key.unwrap_or_default())
    }

    fn pictures(&self, shown: &Shown, _: Layout) -> Vec<Picture> {
        let map = self.shown_map(shown.heard);
        vec![
            pictures::keyboards(&map, shown.is_on),
            pictures::ruler(map.setting.by, shown.is_on),
        ]
    }

    fn words(&self, shown: &Shown, _: Layout) -> Vec<(Frame, Div)> {
        pictures::words(&self.shown_map(shown.heard), shown.is_on)
    }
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
        .child(pictures::lower_control(panel, map.lower(), cx))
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
    let outside = look::pictured_tabs(params, OUTSIDE, on, pictures::outside_icon);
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
