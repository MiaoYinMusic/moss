//! The Note Repeater's numbers and the row of its example or latest strike.

use super::*;
use live::{Picture, Wants};
use look::{Ring::*, Slot};
use midi::Cell;
use moss_project_model::{
    EchoEnd, MidiChain, MidiEffect, PlayNote, TICKS_PER_QUARTER, Ticks, TimeSignature, echo_row,
};
use parts::notes::{example_key, range_card, range_picture};
use parts::strikes::{Down, State, Strikes};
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
    midi::number(EFFECT, values, id)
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
    // The example's length depends on the first gap.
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
                    end: possible.map_or(start + length, |note| note.end),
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

    fn length(&self) -> Ticks {
        self.strike.end - self.strike.start
    }

    fn release(&self) -> Ticks {
        self.echoes
            .iter()
            .map(|echo| echo.end)
            .max()
            .unwrap_or(self.strike.end)
    }

    /// What the picture has to show. The grip of the first echo needs its place also in silence.
    fn span(&self) -> Ticks {
        let first = if self.inside {
            self.at[0] + self.length()
        } else {
            0
        };
        (self.release() - self.strike.start).max(first)
    }

    fn last(&self) -> u8 {
        self.echoes.last().map_or(0, |echo| echo.n)
    }

    fn pitch_range(&self) -> i16 {
        let key = i16::from(self.strike.key);
        self.echoes
            .iter()
            .filter(|echo| echo.has_key())
            .map(|echo| (echo.key - key).abs())
            .max()
            .unwrap_or(0)
            .max(24)
    }

    /// Which of its notes this is.
    fn sounding(&self, note: Down) -> Option<Echo> {
        let is_it = |echo: &&Echo| {
            echo.sounds && echo.start == note.tick && echo.key == i16::from(note.key)
        };
        self.echoes.iter().find(is_it).copied()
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

/// How many quarters the axis shows. It names the parts of a beat, so it has room for a whole one.
fn beats_for(end: Ticks, meter: TimeSignature) -> f32 {
    let mut beats = (meter.beat_length() as f64 / BEAT as f64).max(1.);
    while end as f64 >= beats * BEAT as f64 * 0.96 {
        beats *= 2.;
    }
    beats as f32
}

struct Repeater {
    /// The chain of the song, without the numbers that a curve has now.
    song: Option<MidiChain>,
    chain: MidiChain,
    example: Row,
    strikes: Strikes,
    played: Option<Row>,
    /// The newest strike, which came while a grip was in the hand.
    waiting: Option<Down>,
    pitched: bool,
    /// A grip is in the hand.
    is_held: bool,
    pitch_in_hand: Option<i16>,
    meter: TimeSignature,
    bpm: f64,
}

impl Default for Repeater {
    fn default() -> Self {
        let heard = BTreeMap::new();
        let chain = MidiChain::alone(EFFECT, &heard);
        let example = Row::example(&chain, &heard);
        Self {
            song: None,
            chain,
            example,
            strikes: Strikes::new(0),
            played: None,
            waiting: None,
            pitched: false,
            is_held: false,
            pitch_in_hand: None,
            meter: TimeSignature::default(),
            bpm: 0.,
        }
    }
}

impl Repeater {
    fn state(&self, on: bool) -> State {
        let Some(row) = self.played.as_ref().filter(|_| on) else {
            return State::Example;
        };
        // A note outside the range can sound beside this row.
        let Strikes { held, sounds, .. } = &self.strikes;
        let is_held = |note: &Down| (note.key, note.tick) == (row.strike.key, row.strike.start);
        if held.iter().any(is_held) || sounds.iter().any(|&note| row.sounding(note).is_some()) {
            State::Playing
        } else {
            State::LastPlayed
        }
    }

    fn row(&self, state: State) -> &Row {
        match state {
            State::Example => &self.example,
            _ => self.played.as_ref().unwrap_or(&self.example),
        }
    }

    fn lit(&self, on: bool) -> u32 {
        let mut lit = 0;
        if on && let Some(row) = &self.played {
            let sounds = self.strikes.sounds.iter();
            let echoes = sounds.filter_map(|&note| row.sounding(note));
            for echo in echoes.filter(|echo| echo.n != 0) {
                lit |= 1 << echo.n;
            }
        }
        lit
    }

    fn plot(&self, row: &Row, beats: f32) -> pictures::Plot {
        // A pull can go through 0 and back.
        let pitched = self.pitched || self.pitch_in_hand.is_some();
        pictures::Plot::new(row, beats, self.meter, pitched).with_pitch_range(self.pitch_in_hand)
    }
}

impl Alive for Repeater {
    fn forget(&mut self) {
        self.strikes.forget();
        self.played = None;
        self.waiting = None;
    }

    fn holding(&mut self, grip: Option<u16>, on: bool) {
        self.is_held = grip.is_some();
        self.pitch_in_hand = (grip == Some(PITCH)).then(|| {
            self.pitch_in_hand
                .unwrap_or_else(|| self.row(self.state(on)).pitch_range())
        });
    }

    fn hear(&mut self, news: &News, _: Open) -> Wants {
        let song = news
            .ask
            .chain()
            .unwrap_or_else(|| MidiChain::alone(EFFECT, news.heard));
        let chain = song.clone().with_knobs(news.heard);
        // A strike meets the numbers of its own time. A curve can have moved them since.
        let inside = |key, tick| {
            let [low, high] = key_range(&song.knobs_at(tick));
            (low..=high).contains(&key)
        };
        let played = self.played.as_ref().map(|row| row.strike);
        let mut has_echoes = played.is_some_and(|strike| inside(strike.key, strike.start));
        let mut newest = None;
        // One that only passes through does not take the echoes of another one away.
        let mut take = |note: Down| {
            let is_inside = inside(note.key, note.tick);
            if is_inside || !has_echoes {
                newest = Some(note);
            }
            has_echoes |= is_inside;
        };
        self.waiting.take().into_iter().for_each(&mut take);
        let moved = (self.strikes).hear_each(news, |strike, _| take(strike.note));
        let changed = self.chain != chain;
        if changed {
            self.example = Row::example(&chain, news.heard);
            self.chain = chain;
        }
        // The echoes of a strike are fixed when it comes. A curve that goes on changes the next.
        let edited = self.song.as_ref() != Some(&song);
        // Strikes keeps note-ons, so the live row keeps the example length from the strike.
        // Under a hand the picture can light up again, but its grips have to stay. Another note
        // waits until the hand lets go.
        let (held, row) = (self.is_held, self.row(self.state(true)).strike);
        let can_come = |note: &Down| !held || (note.key, note.velocity) == (row.key, row.velocity);
        self.waiting = newest.filter(|note| !can_come(note));
        let newest = newest.filter(can_come);
        let strike = newest.map(|note| (note.key, note.velocity, note.tick, self.example.length()));
        let remake = self.played.as_ref().filter(|_| edited).map(|row| {
            let strike = row.strike;
            (strike.key, strike.velocity, strike.start, row.length())
        });
        let made = strike.or(remake);
        if let Some((key, velocity, tick, length)) = made {
            let numbers = song.knobs_at(tick);
            self.played = Some(Row::new(&song, &numbers, key, velocity, tick, |_| length));
        }
        self.song = Some(song);
        self.pitched = number(news.heard, PITCH) != 0;
        let tick = self.row(self.state(true)).strike.start;
        let meter = news.ask.bars().at(tick).signature;
        let controls = changed || made.is_some() || self.meter != meter;
        let pictures = controls || moved || self.bpm != news.song.bpm;
        (self.meter, self.bpm) = (meter, news.song.bpm);
        Wants { pictures, controls }
    }

    fn scales(&self, shown: &Shown) -> Vec<(&'static str, f32)> {
        let row = self.row(self.state(shown.is_on));
        let span = if row.inside {
            let set = echo_row(shown.values, row.strike.velocity);
            row.span()
                .max(last_offset(set.count.max(1), &set.at) + row.length())
        } else {
            row.span()
        };
        vec![("beats", beats_for(span, self.meter))]
    }

    fn grounds(&self, _: &Shown, layout: Layout) -> Vec<Frame> {
        card_frames(layout).to_vec()
    }

    fn pictures(&self, shown: &Shown, layout: Layout) -> Vec<Picture> {
        let row = self.row(self.state(shown.is_on));
        let [keys, echoes] = card_frames(layout);
        let plot = self.plot(row, shown.scale("beats"));
        let sounds = self.strikes.sounds.iter().filter(|_| shown.is_on);
        let lit = sounds.map(|note| note.key).collect();
        vec![
            pictures::plot(row, plot, self.meter, shown),
            range_picture(shown, keys, RANGE, lit),
            pictures::echo_cells(row, echoes, shown.is_on),
            pictures::playing(row, plot, self.lit(shown.is_on)),
        ]
    }

    fn words(&self, shown: &Shown, layout: Layout) -> Vec<(Frame, Div)> {
        let state = self.state(shown.is_on);
        let row = self.row(state);
        let plot = self.plot(row, shown.scale("beats"));
        let mut words = pictures::axis_words(row, plot, self.meter, state);
        words.extend(pictures::measure_words(row, plot, shown));
        words.push(pictures::readout(row, self.meter, layout, shown.is_on));
        words
    }
}

fn stage(panel: &Panel, _: Layout, cx: &Context<Panel>) -> Div {
    let (_, live) = panel.family.as_ref().expect("the Note Repeater window");
    let shown = live.read(cx).shown();
    let own = shown.own::<Repeater>();
    let row = own.row(own.state(shown.is_on));
    let plot = own.plot(row, panel.scale("beats", cx));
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
        .child(pictures::grips(
            panel.parameters.read(cx),
            row,
            plot,
            &shown,
        ))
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
                .child(placed((76., 39., 111., 24.)).child(look::narrow_datum(params, STEP)))
                .child(placed((191., 39., 77., 24.)).child(look::narrow_datum(params, SEED)))
                .child(placed((272., 39., 24., 24.)).child(look::die(panel, SEED, cx))),
        )
}

fn sketch(values: &BTreeMap<u16, f64>, (width, height): (f32, f32)) -> Sketch {
    let chain = MidiChain::alone(EFFECT, values);
    let row = Row::example(&chain, values);
    let span = beats_for(row.release() - row.strike.start, TimeSignature::default()) * BEAT as f32;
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
