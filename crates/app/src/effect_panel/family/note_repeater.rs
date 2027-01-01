//! The Note Repeater's example, its ten numbers and the preset sketches.

use super::*;
use live::{Picture, Wants};
use look::{Ring::*, Slot};
use midi::Cell;
use moss_project_model::{
    EchoEnd, MidiChain, MidiEffect, PlayNote, TICKS_PER_QUARTER, Ticks, TimeSignature, echo_row,
};
use parts::notes::{example_key, range_card, range_picture};
use parts::strikes::State;
use parts::{Frame, heading, placed};
use sketch::{Ink, Sketch};

#[cfg(feature = "capture")]
pub(in crate::effect_panel) mod captures;
mod pictures;
#[cfg(test)]
mod tests;

const EFFECT: MidiEffect = MidiEffect::NoteRepeater;
const REPEATS: u16 = 3040;
const INTERVAL: u16 = 3041;
const STEP: u16 = 3042;
const PITCH: u16 = 3043;
const RATIO: u16 = 4352;
const SPACING: u16 = 4353;
const CHANCE: u16 = 4354;
const SEED: u16 = 4355;
const LOW: u16 = 4356;
const HIGH: u16 = 4357;
const RANGE: [u16; 2] = [LOW, HIGH];
const BEAT: Ticks = TICKS_PER_QUARTER;
const LAYOUT: Layout = Layout::NARROW.with_preset_width(326.);

pub(super) const REPEATER: Family = Family {
    sizes: |_| &[LAYOUT],
    title: |_, _, _| Vec::new(),
    aside: |_| None,
    stage,
    cards,
    notes,
    live: || Box::new(Repeater::default()),
    sketch,
    own: None,
};

fn number(values: &BTreeMap<u16, f64>, id: u16) -> i32 {
    let knob = EFFECT
        .knobs()
        .iter()
        .find(|knob| knob.id == id)
        .expect("one of the Note Repeater's numbers");
    let value = values.get(&id).copied().unwrap_or(f64::from(knob.default));
    (value.round() as i32).clamp(knob.min, knob.max)
}

fn key_range(values: &BTreeMap<u16, f64>) -> [u8; 2] {
    RANGE.map(|id| number(values, id) as u8)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Echo {
    n: u8,
    start: Ticks,
    end: Ticks,
    key: i16,
    velocity: u8,
    sounds: bool,
}

impl Echo {
    fn has_key(self) -> bool {
        (0..=127).contains(&self.key)
    }
}

#[derive(Clone)]
struct Row {
    strike: PlayNote,
    echoes: Vec<Echo>,
    asked: u8,
    count: u8,
    end: Option<EchoEnd>,
    at: [Ticks; 16],
    inside: bool,
}

impl Row {
    // The example's length depends on the first gap. A held note supplies its own length.
    fn new(
        chain: &MidiChain,
        heard: &BTreeMap<u16, f64>,
        key: u8,
        velocity: u8,
        tick: Ticks,
        length: impl FnOnce(Ticks) -> Ticks,
    ) -> Self {
        let timing = echo_row(heard, velocity);
        let length = length(timing.at[0]);
        let strike = PlayNote {
            start: tick,
            end: tick + length,
            key,
            velocity,
            hold: Default::default(),
        };
        let [low, high] = key_range(heard);
        let inside = (low..=high).contains(&key);
        let (last, end) = if inside {
            (timing.count, timing.end)
        } else {
            (0, None)
        };
        let until = tick + last_offset(last, &timing.at) + length + 1;
        let played = chain.clone().plays(&[strike], until);
        let all = if number(heard, CHANCE) < 100 {
            chain.clone().letting_all().plays(&[strike], until)
        } else {
            Vec::new()
        };
        let pitch = number(heard, PITCH) as i16;
        let echoes: Vec<_> = (0..=last)
            .map(|n| {
                let start = tick + last_offset(n, &timing.at);
                let sounding = played.iter().find(|note| note.start == start);
                let possible = sounding.or_else(|| all.iter().find(|note| note.start == start));
                Echo {
                    n,
                    start,
                    end: sounding.map_or(start + length, |note| note.end),
                    // The engine omits pitches with no MIDI key. They only get a cell.
                    key: possible.map_or(i16::from(key) + i16::from(n) * pitch, |note| {
                        i16::from(note.key)
                    }),
                    velocity: possible.map_or(0, |note| note.velocity),
                    sounds: sounding.is_some(),
                }
            })
            .collect();
        let count = echoes.iter().skip(1).filter(|echo| echo.sounds).count() as u8;
        Self {
            strike,
            echoes,
            asked: number(heard, REPEATS) as u8,
            count,
            end,
            at: timing.at,
            inside,
        }
    }

    fn example(chain: &MidiChain, heard: &BTreeMap<u16, f64>) -> Self {
        let [low, high] = key_range(heard);
        Self::new(chain, heard, example_key(low, high), 108, 0, |gap| {
            ((55 * gap + 50) / 100).min(BEAT / 2)
        })
    }

    fn offset(&self) -> Ticks {
        last_offset(self.last(), &self.at)
    }

    fn release(&self) -> Ticks {
        self.echoes
            .iter()
            .map(|echo| echo.end)
            .max()
            .unwrap_or(self.strike.end)
    }

    fn last(&self) -> u8 {
        self.echoes.last().map_or(0, |echo| echo.n)
    }

    fn cells(&self) -> [Cell; 16] {
        let mut cells = [Cell::Empty; 16];
        for echo in self.echoes.iter().skip(1) {
            cells[usize::from(echo.n - 1)] = if echo.sounds {
                Cell::Sounds
            } else {
                Cell::LeftOut
            };
        }
        cells
    }

    fn notice(&self) -> Option<(&'static str, String)> {
        if !self.inside {
            return Some((t!("Pass Through"), parts::notes::key_name(self.strike.key)));
        }
        let why = match self.end? {
            EchoEnd::Silent => t!("Silent"),
            EchoEnd::TooClose => t!("Too Close"),
        };
        Some((why, format!("{} / {}", self.last(), self.asked)))
    }
}

fn last_offset(n: u8, at: &[Ticks; 16]) -> Ticks {
    if n == 0 { 0 } else { at[usize::from(n - 1)] }
}

fn beats_for(end: Ticks) -> f32 {
    let mut beats = 1.;
    while end as f64 >= beats * BEAT as f64 * 0.96 {
        beats *= 2.;
    }
    beats as f32
}

struct Repeater {
    chain: MidiChain,
    example: Row,
    range: [u8; 2],
    pitched: bool,
    meter: TimeSignature,
}

impl Default for Repeater {
    fn default() -> Self {
        let heard = BTreeMap::new();
        let chain = MidiChain::alone(EFFECT, &heard);
        let example = Row::example(&chain, &heard);
        Self {
            chain,
            example,
            range: key_range(&heard),
            pitched: false,
            meter: TimeSignature::default(),
        }
    }
}

impl Repeater {
    fn state(&self, _on: bool) -> State {
        State::Example
    }

    fn row(&self, _state: State) -> &Row {
        &self.example
    }
}

impl Alive for Repeater {
    fn hear(&mut self, news: &News, _: Open) -> Wants {
        let chain = news
            .ask
            .chain()
            .unwrap_or_else(|| MidiChain::alone(EFFECT, news.heard))
            .with_knobs(news.heard);
        let mut changed = false;
        if self.chain != chain {
            let row = Row::example(&chain, news.heard);
            changed = row.echoes != self.example.echoes
                || row.inside != self.example.inside
                || row.end != self.example.end
                || (row.end.is_some() && row.asked != self.example.asked);
            self.example = row;
            self.chain = chain;
        }
        let pitched = number(news.heard, PITCH) != 0;
        let controls = changed || self.pitched != pitched;
        self.pitched = pitched;
        let tick = self.row(self.state(true)).strike.start;
        let meter = news.ask.bars().at(tick).signature;
        let range = key_range(news.heard);
        let pictures = controls || self.meter != meter || self.range != range;
        self.meter = meter;
        self.range = range;
        Wants { pictures, controls }
    }

    fn scales(&self, shown: &Shown) -> Vec<(&'static str, f32)> {
        let row = self.row(self.state(shown.is_on));
        vec![("beats", beats_for(row.release() - row.strike.start))]
    }

    fn grounds(&self, layout: Layout) -> Vec<Frame> {
        card_frames(layout).to_vec()
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let row = self.row(self.state(shown.is_on));
        let [keys, echoes] = card_frames(layout);
        let plot = pictures::Plot::new(row, shown.scale("beats"), self.pitched);
        let mut range = range_picture(shown, keys, RANGE, Vec::new());
        range.of.push(f64::from(u8::from(shown.is_on)));
        vec![
            pictures::plot(row, plot, self.meter, shown.is_on),
            range,
            pictures::echo_cells(row, echoes, shown.is_on),
        ]
    }

    fn words(&self, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        let state = self.state(shown.is_on);
        let row = self.row(state);
        let plot = pictures::Plot::new(row, shown.scale("beats"), self.pitched);
        let mut words = pictures::axis_words(row, plot, self.meter, state);
        words.push(pictures::readout(row, self.meter, layout, shown.is_on));
        words
    }
}

fn stage(panel: &Panel, _: Layout, cx: &Context<Panel>) -> Div {
    let (_, live) = panel.family.as_ref().expect("the Note Repeater window");
    let shown = live.read(cx).shown();
    let own = shown.own::<Repeater>();
    let row = own.row(own.state(shown.is_on));
    let plot = pictures::Plot::new(row, panel.scale("beats", cx), own.pitched);
    let description = format!(
        "{} · {}",
        pictures::echo_words(row),
        pictures::beat_words(row, own.meter)
    );
    div()
        .child(
            placed(pictures::PLOT)
                .id("repeater-plot")
                .role(gpui::Role::Group)
                .aria_label(description),
        )
        .children(pictures::notice(row, plot))
}

fn notes(shown: &Shown) -> BTreeMap<u16, Note> {
    let heard = |id| number(shown.heard, id);
    let interval = Note {
        turned: true,
        ..Note::default()
    };
    let mut notes = BTreeMap::from([(INTERVAL, interval)]);
    let signed = |id| midi::signed(number(shown.values, id));
    notes.entry(STEP).or_default().says = Some(signed(STEP));
    notes.entry(PITCH).or_default().says = Some(t!("{value} st", value = signed(PITCH)));

    let mut quiet = |id, why| notes.entry(id).or_default().quiet = Some(why);
    let chance = heard(CHANCE);
    let echo_knobs = [INTERVAL, REPEATS, RATIO, SPACING, PITCH, STEP, SEED];
    if heard(LOW) > heard(HIGH) {
        for id in echo_knobs.into_iter().chain([CHANCE]) {
            quiet(id, t!("The key range is empty"));
        }
    } else if chance == 0 {
        for id in echo_knobs {
            quiet(id, t!("Works when Chance is above 0 %"));
        }
    } else {
        if chance == 100 {
            quiet(SEED, t!("Works when Chance is below 100 %"));
        }
        if heard(REPEATS) == 1 {
            quiet(SPACING, t!("Works with more than one repeat"));
        }
    }
    notes
}

fn card_frames(layout: Layout) -> [Frame; 2] {
    Layout::split(layout.cards(), Some([224., 304.]))
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let [keys, echoes] = card_frames(layout);
    let dials = [
        Slot::new(INTERVAL, Large),
        Slot::new(REPEATS, Large),
        Slot::new(RATIO, Middle).level(),
        Slot::new(SPACING, Middle).level(),
        Slot::new(PITCH, Small),
    ];
    let field = |id, at| placed(at).child(look::datum(params, id));
    div()
        .child(look::knob_row(
            layout.knobs(),
            n!("Note Repeater"),
            params,
            !panel.data.bypassed,
            dials,
        ))
        .child(range_card(params, keys, RANGE, &[]))
        .child(
            look::open_card(echoes, n!("Echoes"))
                .child(placed((8., 8., 64., 20.)).child(heading(t!("Echoes"))))
                .child(field(CHANCE, (76., 9., 220., 24.)))
                .child(placed((76., 39., 117., 24.)).child(look::narrow_datum(params, STEP)))
                .child(placed((197., 39., 71., 24.)).child(look::narrow_datum(params, SEED)))
                .child(placed((272., 39., 24., 24.)).child(look::die(panel, SEED, cx))),
        )
}

fn sketch(values: &BTreeMap<u16, f64>, (width, height): (f32, f32)) -> Sketch {
    let chain = MidiChain::alone(EFFECT, values);
    let row = Row::example(&chain, values);
    let span = beats_for(row.release() - row.strike.start) * BEAT as f32;
    let mut peaks = [0_u8; 64];
    for echo in row.echoes.iter().filter(|echo| echo.sounds) {
        let at = (62. * (echo.start - row.strike.start) as f32 / span).round() as usize;
        peaks[at] = peaks[at].max(echo.velocity);
    }
    let inset = 0.6;
    let points = peaks.into_iter().enumerate().map(|(n, velocity)| {
        let x = inset + n as f32 / 63. * (width - 2. * inset).max(0.);
        let y = inset + (1. - f32::from(velocity) / 127.) * (height - 2. * inset).max(0.);
        (x, y)
    });
    Sketch::default().line(points.collect(), 1.2, Ink::Front)
}
