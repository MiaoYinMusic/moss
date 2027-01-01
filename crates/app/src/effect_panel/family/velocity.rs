//! Velocity at rest: the strikes and the transfer curve that the MIDI player gives.

use super::*;
use live::{Picture, Wants};
use look::{Ring::*, Slot, signal};
use moss_project_model::{MidiChain, MidiEffect, PlayNote, Ticks, touch};
use parts::notes::{example_key, range_card, range_picture};
use parts::says::say_off;
use parts::{Frame, heading, placed};
use sketch::{Ink, Sketch};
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
const CURVE: u16 = 4320;
const DYNAMICS: u16 = 4321;
const CENTER: u16 = 4322;
const LOW: u16 = 4323;
const HIGH: u16 = 4324;
const RANGE: [u16; 2] = [LOW, HIGH];

fn number(values: &BTreeMap<u16, f64>, id: u16) -> i32 {
    let knob = MidiEffect::Velocity
        .knobs()
        .iter()
        .find(|knob| knob.id == id)
        .expect("one of Velocity's numbers");
    let value = values.get(&id).copied().unwrap_or(f64::from(knob.default));
    (value.round() as i32).clamp(knob.min, knob.max)
}

/// The longest preset names get 197 points, and "127 → 127" has its own 178 points.
const LAYOUT: Layout = Layout::NARROW.with_preset_width(326.);

pub(in crate::effect_panel) const VELOCITY: Family = Family {
    sizes: |_| &[LAYOUT],
    title: |_, _, _| Vec::new(),
    aside: |_| None,
    stage: |_, _, _| pictures::description(),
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
}

#[derive(Default)]
struct Touches {
    pairs: Vec<Pair>,
    /// Input and output at the key of the last pair.
    curve: Vec<(u8, u8)>,
}

impl Touches {
    fn of(heard: &BTreeMap<u16, f64>) -> Self {
        const STRIKES: [u8; 16] = [
            106, 37, 68, 24, 84, 56, 118, 45, 96, 31, 60, 81, 121, 40, 66, 92,
        ];
        const OFFSETS: [i16; 16] = [-12, 0, 4, 7, -17, -5, 0, 12, -12, 4, 7, 16, -5, 0, 7, 19];

        // Nothing but its numbers counts, so the song has no say in it.
        let chain = MidiChain::alone(MidiEffect::Velocity, heard);
        let [low, high] = RANGE.map(|id| number(heard, id) as u8);
        let root = example_key(low, high);
        let tracks = number(heard, KEY_TRACK) != 0 && low <= high;
        let key = |offset: i16| {
            if tracks {
                (i16::from(root) + offset).clamp(i16::from(low), i16::from(high)) as u8
            } else {
                root
            }
        };
        let inputs = OFFSETS.map(key).into_iter().zip(STRIKES);
        let pairs = Self::play(&chain, inputs, low..=high);
        let Some(last) = pairs.last() else {
            return Self::default();
        };
        let key = last.key;
        let all = Self::play(&chain, (1..=127).map(|input| (key, input)), low..=high);
        let all: Vec<_> = all.iter().map(|pair| (pair.input, pair.output)).collect();
        let curve = smoothed(&all);
        Self { pairs, curve }
    }

    /// One note at a time, with a gap so two strikes of the same key stay separate.
    fn play(
        chain: &MidiChain,
        inputs: impl IntoIterator<Item = (u8, u8)>,
        range: std::ops::RangeInclusive<u8>,
    ) -> Vec<Pair> {
        let notes: Vec<_> = inputs
            .into_iter()
            .enumerate()
            .map(|(n, (key, velocity))| {
                let start = 2 * n as Ticks;
                PlayNote {
                    start,
                    end: start + 1,
                    key,
                    velocity,
                    hold: Default::default(),
                }
            })
            .collect();
        let until = notes.len() as Ticks * 2;
        let mut played = chain.clone().plays(&notes, until);
        played.sort_by_key(|note| note.start);
        debug_assert_eq!(notes.len(), played.len());
        notes
            .iter()
            .zip(played)
            .map(|(input, played)| {
                debug_assert_eq!((input.start, input.key), (played.start, played.key));
                Pair {
                    key: input.key,
                    input: input.velocity,
                    output: played.velocity,
                    inside: range.contains(&input.key),
                }
            })
            .collect()
    }

    fn last(&self) -> Option<Pair> {
        self.pairs.last().copied()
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
        add(&all[from..=from + APART], &mut points);
    }
    points
}

#[derive(Default)]
struct Velocity {
    /// What the strikes are made of.
    of: Option<BTreeMap<u16, f64>>,
    touches: Rc<Touches>,
}

impl Alive for Velocity {
    fn hear(&mut self, news: &News, _: Open) -> Wants {
        if self.of.as_ref() == Some(news.heard) {
            return Wants::default();
        }
        self.touches = Rc::new(Touches::of(news.heard));
        self.of = Some(news.heard.clone());
        Wants::pictures(true)
    }

    fn grounds(&self, layout: Layout) -> Vec<Frame> {
        card_frames(layout).to_vec()
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let [keys, limits] = card_frames(layout);
        let range = range_picture(shown, keys, RANGE, Vec::new());
        let track = pictures::key_track(shown, range.at);
        vec![
            pictures::plot(self.touches.clone(), shown),
            range,
            track,
            pictures::histogram(&self.touches, shown.is_on, limits),
        ]
    }

    fn words(&self, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        let mut words = pictures::axis_words();
        if let Some(last) = self.touches.last() {
            words.push(pictures::readout(last, layout, shown.is_on));
            words.push(pictures::example(last));
        }
        words.extend(pictures::legends(shown.is_on));
        words
    }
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
        let value = number(shown.values, id);
        let signed = if value == 0 {
            "0".into()
        } else {
            format!("{value:+}").replace('-', "−")
        };
        notes.entry(id).or_default().says = Some(format!("{signed}{suffix}"));
    }

    let mut quiet = |id, why| notes.entry(id).or_default().quiet = Some(why);
    if heard(FIXED) != 0 {
        for id in [CURVE, DYNAMICS, CENTER, SCALE] {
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
