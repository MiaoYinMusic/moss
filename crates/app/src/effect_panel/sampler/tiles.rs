//! The four small pictures below the knobs, and the row of the one that is open: the filter, the
//! envelope of the level, what Drive, Sample Rate and Bits do to a sine, and how a note goes to the
//! next one.

use super::*;
use drawing::{Shape, rounded, shaded_below, straight};
use family::live::Picture;
use gpui::{Hsla, Size as Extent};
use moss_project_session::sampler::{Stage, filter_response, stage_level, worn};
use moss_project_session::wave_synth::{Passing, Stage as Now};
use parts::look::{GREEN, Way, grip_at, sign_tabs, signal, switch, tabs};
use parts::tiles::{Row, Tile, knobs};
use pull::Pull;
use wave::PALE;

/// The filter when its envelope is at the top.
const AT_TOP: u32 = 0x5cc49c;
/// How long the notes are that go to one another.
const NOTE: u32 = 0x49ab79;
/// The sine as it is in the file.
const BEFORE: u32 = 0xffffff65;
/// Where nothing is louder or softer.
const ZERO: u32 = 0xffffff26;

pub(super) const TILES: [Tile; 4] = [
    Tile::new(n!("Filter"), [FILTER, ENV_DEPTH]).wide([156., 75.]),
    Tile::new(n!("Amp"), [AMP_ENV[0], AMP_ENV[3]])
        .short()
        .wide([520., 520.]),
    Tile::new(n!("Character"), [DRIVE, BITS]).wide([336., 322.]),
    Tile::new(n!("Play" as tile), [PLAY_MODE, GLIDE])
        .short()
        .wide([156., 107.]),
];

pub(super) fn controls(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    parts::tiles::controls(panel, layout, |row| part(panel, layout, row, cx), cx)
}

/// What stands beside the picture of an open tile, and the grips on it.
fn part(panel: &Panel, layout: Layout, row: Row, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let low = is_low(layout);
    let (x, y, w, h) = row.rest;
    // Two rows of buttons, and the knobs on their right.
    let buttons = |wide: f32, upper: Div, lower: Div| {
        let both = parts::placed((x, y + (h - 52.) * 0.5, wide, 52.))
            .flex()
            .flex_col();
        both.gap(px(4.))
            .children([upper, lower].map(|row| row.h(px(24.)).w_full()))
    };
    let knobs_from = |left: f32, ids: &[u16], wide: &[f32]| {
        let at = (x + left, y, w - left, h);
        let slots = ids.iter().enumerate();
        let slots = slots.map(|(n, id)| {
            let slot = Slot::new(*id, Small);
            let slot = match (low, *id) {
                (true, ENV_DEPTH) => slot.short(t!("Depth")),
                (true, KEY_TRACK) => slot.short(t!("Track" as filter)),
                _ => slot,
            };
            match wide.get(n) {
                Some(wide) => slot.wide(*wide),
                None => slot,
            }
        });
        knobs(params, at, on, slots)
    };
    let grips = parts::placed(row.picture);
    match row.part {
        0 => {
            let signs = [Icon::LowPass, Icon::BandPass, Icon::HighPass].map(Some);
            let signs = [signs[0], signs[1], signs[2], None];
            let wide = if low { 100. } else { 121. };
            let of_filter = [&[ENV_DEPTH, KEY_TRACK], &FILTER_ENV[..]].concat();
            let places: &[f32] = match low {
                true => &[83., 80., 86., 90., 92.],
                false => &[72., 72., 61., 61., 61.],
            };
            div()
                .child(buttons(
                    wide,
                    sign_tabs(params, FILTER, &signs),
                    sign_tabs(params, SLOPE, &[None; 2]),
                ))
                .child(knobs_from(wide + 2., &of_filter, places))
                .child(grips.child(corner(params, row)))
        }
        1 => {
            let gate = div().w(px(110.)).h(px(24.));
            let gate = gate.child(switch(params, GATE, n!("Gate")));
            let why = div().text_size(px(11.)).text_color(rgb(look::DIM));
            let why = why.child(t!("For One Shot and Slice"));
            let both = parts::placed(row.rest).flex().flex_col();
            let both = both.items_center().justify_center().gap(px(4.));
            div()
                .child(both.child(gate).child(why))
                .child(grips.children(stages(panel, row, cx)))
        }
        2 => knobs_from(0., &[DRIVE, SAMPLE_RATE, BITS], &[]),
        _ => {
            let wide = if low { 149. } else { 167. };
            let fixed = switch(params, FIXED_PITCH, n!("Fixed Pitch"));
            // Without a sign and without the space around a word, which a low row has not.
            let modes = match low {
                true => sign_tabs(params, PLAY_MODE, &[None; 3]),
                false => tabs(params, PLAY_MODE),
            };
            div()
                .child(buttons(wide, modes, div().child(fixed)))
                .child(knobs_from(
                    wide + 8.,
                    &[GLIDE, BEND_RANGE, WHEEL_VIBRATO, VOICES],
                    if low { &[92., 116., 130.] } else { &[] },
                ))
        }
    }
}

/// With a dot where the newest note is.
pub(super) fn picture(
    shown: &Shown,
    [amp_env, filter_env, _]: &[Passing; 3],
    part: u8,
    at: Frame,
    is_row: bool,
) -> Picture {
    let on = shown.is_on;
    let values = shown.values;
    let size = (at.2, at.3);
    let has_release = has_release(shown.heard);
    let mut dot = None;
    let (of, draw): (Vec<u16>, Draw) = match part {
        0 => {
            let filter = Filter::of(values, size, is_row);
            dot = filter.passing(filter_env);
            let ids = [FILTER, SLOPE, CUTOFF, RESONANCE, ENV_DEPTH];
            (ids.into(), Box::new(move |b| filter.draw(b, on)))
        }
        1 => {
            let amp = Amp::of(values, has_release, size, is_row);
            dot = amp.passing(amp_env);
            let ids = [&AMP_ENV[..], &[AMP_HOLD]].concat();
            (ids, Box::new(move |b| amp.draw(b, on)))
        }
        2 => {
            let ids = [DRIVE, SAMPLE_RATE, BITS];
            let wear = ids.map(|id| values[&id]);
            (ids.into(), Box::new(move |b| sine(b, wear, on)))
        }
        _ => {
            let ids = [PLAY_MODE, GLIDE, FIXED_PITCH];
            let step = Step::of(values);
            (ids.into(), Box::new(move |b| step.draw(b, on)))
        }
    };
    let of = of.into_iter().map(|id| values[&id]);
    let place = dot.into_iter().flat_map(|(x, y)| [x, y]).map(f64::from);
    let stages = f64::from(part == 1 && has_release);
    let of = of.chain([stages]).chain(place).collect();
    let draw = move |b: Rect| {
        let dot = dot.map(|(x, y)| b.origin + point(px(x - DOT), px(y - DOT)));
        let dot = dot.map(|corner| Rect::new(corner, size_of(2. * DOT)));
        let dot = dot.and_then(|dot| rounded(dot, px(DOT), signal(on, PALE)));
        draw(b).into_iter().chain(dot).collect()
    };
    Picture {
        at,
        of,
        draw: Box::new(draw),
    }
}

/// Half as wide as a dot.
const DOT: f32 = 2.5;

fn size_of(side: f32) -> Extent<Pixels> {
    size(px(side), px(side))
}

type Draw = Box<dyn Fn(Rect) -> Vec<Shape>>;
/// Across and down, in points from the corner of a picture.
type Spot = (f32, f32);

fn placed_in(b: Rect, line: &[Spot]) -> Vec<Pos> {
    let place = |&(x, y): &Spot| b.origin + point(px(x), px(y));
    line.iter().map(place).collect()
}

/// The ground below a line gets darker as it goes down.
fn grounds(color: Hsla) -> [Hsla; 2] {
    [color.opacity(0.4), color.opacity(0.03)]
}

/// The filter from its lowest to its highest Cutoff, and from 18 dB down to -36.
#[derive(Clone, Copy)]
pub(super) struct Filter {
    size: (f32, f32),
    /// On both sides. A grip needs more.
    pad: f32,
    pass: usize,
    slope: usize,
    cutoff: f64,
    resonance: f64,
    depth: f64,
}

const LOUDEST: f64 = 18.;
const DECIBELS: f64 = 54.;

impl Filter {
    pub(super) fn of(values: &BTreeMap<u16, f64>, size: (f32, f32), is_row: bool) -> Self {
        Self {
            size,
            pad: if is_row { 9. } else { 1. },
            pass: values[&FILTER] as usize,
            slope: values[&SLOPE] as usize,
            cutoff: values[&CUTOFF],
            resonance: values[&RESONANCE],
            depth: values[&ENV_DEPTH],
        }
    }

    fn is_off(self) -> bool {
        self.pass == FILTER_OFF as usize
    }

    fn range() -> (f64, f64) {
        match parameter(CUTOFF).kind {
            moss_effects::Kind::Range { min, max, .. } => (min, max),
            _ => unreachable!("Cutoff is a range"),
        }
    }

    fn across(self, hertz: f64) -> f32 {
        let (low, high) = Self::range();
        let way = (hertz / low).ln() / (high / low).ln();
        self.pad + (self.size.0 - 2. * self.pad) * way as f32
    }

    pub(super) fn hertz(self, x: f32) -> f64 {
        let (low, high) = Self::range();
        let way = (x - self.pad) / (self.size.0 - 2. * self.pad);
        low * (high / low).powf(f64::from(way.clamp(0., 1.)))
    }

    fn down(self, decibels: f64) -> f32 {
        let way = ((LOUDEST - decibels) / DECIBELS).clamp(0., 1.) as f32;
        3. + (self.size.1 - 6.) * way
    }

    fn decibels(self, y: f32) -> f64 {
        LOUDEST - DECIBELS * f64::from((y - 3.) / (self.size.1 - 6.))
    }

    /// The Resonance with which the corner is so loud.
    fn resonance_at(self, decibels: f64) -> f64 {
        let (mut low, mut high) = (0., 100.);
        for _ in 0..24 {
            let middle = (low + high) * 0.5;
            let is_louder =
                filter_response(self.pass, self.slope, self.cutoff, middle, self.cutoff) > decibels;
            *(if is_louder { &mut high } else { &mut low }) = middle;
        }
        // To a tenth of a percent, as the knob says it.
        (low * 10.).round() * 0.1
    }

    /// The line while the envelope moves the filter so many semitones.
    pub(super) fn line(self, semitones: f64) -> Vec<Spot> {
        let cutoff = self.cutoff * (semitones / 12.).exp2();
        let wide = self.size.0 - 2. * self.pad;
        let count = wide.ceil().max(1.) as usize;
        let spot = |n: usize| {
            let x = self.pad + wide * n as f32 / count as f32;
            let hertz = self.hertz(x);
            let loud = filter_response(self.pass, self.slope, cutoff, self.resonance, hertz);
            (x, self.down(loud))
        };
        (0..=count).map(spot).collect()
    }

    pub(super) fn corner(self) -> Spot {
        let loud = filter_response(
            self.pass,
            self.slope,
            self.cutoff,
            self.resonance,
            self.cutoff,
        );
        (self.across(self.cutoff), self.down(loud))
    }

    /// The corner where the envelope has it now. None while no note sounds, and without a filter.
    pub(super) fn passing(self, envelope: &Passing) -> Option<Spot> {
        if envelope.stage == Now::Over || self.is_off() {
            return None;
        }
        let way = self.depth * f64::from(envelope.level);
        let cutoff = self.cutoff * (way / 12.).exp2();
        Some(Self { cutoff, ..self }.corner())
    }

    fn draw(self, b: Rect, on: bool) -> Vec<Shape> {
        let zero = [0., self.size.0].map(|x| (x, self.down(0.)));
        let line = placed_in(b, &self.line(0.));
        let mut all = vec![straight(&placed_in(b, &zero), 1., gpui::rgba(ZERO))];
        all.push(shaded_below(&line, b, grounds(signal(on, GREEN))));
        all.push(straight(&line, 1.5, signal(on, PALE)));
        if self.depth != 0. && !self.is_off() {
            let line = placed_in(b, &self.line(self.depth));
            all.push(straight(&line, 1.4, signal(on, AT_TOP)));
        }
        all.into_iter().flatten().collect()
    }
}

/// Cutoff sideways and Resonance up and down.
fn corner(params: &Parameters, row: Row) -> Div {
    let filter = Filter::of(params.values(), (row.picture.2, row.picture.3), true);
    let (x, y) = filter.corner();
    let at = point(px(x), px(y));
    let turn = move |to: Pos| {
        let cutoff = match to.x == at.x {
            true => filter.cutoff,
            false => filter.hertz(to.x.into()),
        };
        // It is flat then, whatever the knob says.
        let resonance = match to.y == at.y || filter.is_off() {
            true => filter.resonance,
            false => filter.resonance_at(filter.decibels(to.y.into())),
        };
        vec![(CUTOFF, cutoff), (RESONANCE, resonance)]
    };
    let pull = Pull::to("filter-corner".into(), vec![CUTOFF, RESONANCE], at, turn);
    grip_at(params, at, Way::Round, pull)
}

/// The envelope of the level. Each time is as wide as its knob is turned, as on the envelopes of
/// the other instruments, and has some room of its own, so that two grips never lie on each other.
#[derive(Clone, Copy)]
pub(super) struct Amp {
    size: (f32, f32),
    pad: f32,
    gaps: [f32; 5],
    /// How wide a knob at its right end is.
    step: f32,
    /// How far the knobs are turned. Sustain takes no time.
    units: [f64; STAGES.len()],
    sustain: f64,
    /// Without a release it ends with the sustain.
    count: usize,
}

const STAGES: [u16; 5] = [AMP_ENV[0], AMP_HOLD, AMP_ENV[1], AMP_ENV[2], AMP_ENV[3]];

impl Amp {
    pub(super) fn of(
        values: &BTreeMap<u16, f64>,
        has_release: bool,
        size: (f32, f32),
        is_row: bool,
    ) -> Self {
        let units = STAGES.map(|id| match id == AMP_ENV[2] {
            true => 0.,
            false => parameter(id).to_unit(values[&id]),
        });
        let count = if has_release { 5 } else { 4 };
        let (pad, gap) = if is_row { (10., 25.) } else { (3., 2.) };
        let wide = size.0 - 2. * pad - gap * count as f32;
        let turned: f64 = units[..count].iter().sum();
        // All times together fill a tile. In the row a width stays what it is.
        let step = match is_row {
            true => wide / (count - 1) as f32,
            false => wide / turned.max(0.01) as f32,
        };
        Self {
            size,
            pad,
            gaps: [gap; 5],
            step,
            units,
            sustain: values[&AMP_ENV[2]] * 0.01,
            count,
        }
    }

    pub(super) fn modulation(values: &BTreeMap<u16, f64>, size: (f32, f32)) -> Self {
        Self::mod_shape(values, size, 10., [25., 0., 12., 0., 12.])
    }

    pub(super) fn thumbnail(values: &BTreeMap<u16, f64>, size: (f32, f32)) -> Self {
        Self::mod_shape(values, size, 2., [2., 0., 4., 0., 3.])
    }

    fn mod_shape(values: &BTreeMap<u16, f64>, size: (f32, f32), pad: f32, gaps: [f32; 5]) -> Self {
        let [attack, decay, sustain, release] = modulation::ENV;
        let unit = |id| parameter(id).to_unit(values[&id]);
        let units = [unit(attack), 0., unit(decay), 0., unit(release)];
        let wide = size.0 - 2. * pad - gaps.iter().sum::<f32>();
        Self {
            size,
            pad,
            gaps,
            step: wide / units.iter().sum::<f64>().max(1.) as f32,
            units,
            sustain: values[&sustain] * 0.01,
            count: 5,
        }
    }

    fn down(self, level: f64) -> f32 {
        self.size.1 - self.pad - (self.size.1 - 2. * self.pad) * level as f32
    }

    /// Where each stage begins and ends.
    pub(super) fn edges(self) -> impl Iterator<Item = (f32, f32)> {
        let mut x = self.pad;
        (0..self.count).map(move |n| {
            let from = x;
            x += self.gaps[n] + self.step * self.units[n] as f32;
            (from, x)
        })
    }

    fn level(self, stage: usize, part: f64) -> f64 {
        match stage {
            0 => stage_level(Stage::Attack, part, self.sustain),
            1 => 1.,
            2 => stage_level(Stage::Decay, part, self.sustain),
            3 => self.sustain,
            _ => stage_level(Stage::Release, part, self.sustain),
        }
    }

    /// Where a note is on its way through the stages, and how loud. A sustained one waits in the
    /// middle of its stage.
    pub(super) fn passing(self, envelope: &Passing) -> Option<Spot> {
        let (stage, way) = match envelope.stage {
            Now::Attack => (0, envelope.way),
            Now::Hold => (1, envelope.way),
            Now::Decay => (2, envelope.way),
            Now::Sustain => (3, 0.5),
            Now::Release => (4, envelope.way),
            Now::Over => return None,
        };
        let (from, to) = self.edges().nth(stage)?;
        let x = from + (to - from) * way.clamp(0., 1.);
        Some((x, self.down(envelope.level.clamp(0., 1.).into())))
    }

    pub(super) fn line(self) -> Vec<Spot> {
        let mut line = vec![(self.pad, self.down(0.))];
        for (stage, (from, to)) in self.edges().enumerate() {
            let steps = if matches!(stage, 2 | 4) { 24 } else { 1 };
            line.extend((1..=steps).map(|n| {
                let part = f64::from(n) / f64::from(steps);
                let x = from + (to - from) * part as f32;
                (x, self.down(self.level(stage, part)))
            }));
        }
        line
    }

    fn draw(self, b: Rect, on: bool) -> Vec<Shape> {
        self.shapes(b, signal(on, GREEN), signal(on, PALE))
    }

    pub(super) fn shapes(self, b: Rect, color: Hsla, edge: Hsla) -> Vec<Shape> {
        let line = placed_in(b, &self.line());
        let ground = Rect {
            size: size(b.size.width, b.size.height - px(self.pad)),
            ..b
        };
        let under = shaded_below(&line, ground, grounds(color));
        let line = straight(&line, 1.5, edge);
        [under, line].into_iter().flatten().collect()
    }
}

/// Attack, Hold, Decay with Sustain, and Release, each at the end of its stage.
fn stages(panel: &Panel, row: Row, cx: &Context<Panel>) -> Vec<Div> {
    let params = panel.parameters.read(cx);
    let has_release = has_release(heard_now(panel, cx));
    let size = (row.picture.2, row.picture.3);
    let amp = Amp::of(params.values(), has_release, size, true);
    envelope_handles(params, amp, STAGES.map(Some), AMP_ENV[1], AMP_ENV[2])
}

pub(super) fn mod_handles(params: &Parameters, amp: Amp) -> Vec<Div> {
    let [attack, decay, sustain, release] = modulation::ENV;
    envelope_handles(
        params,
        amp,
        [Some(attack), None, Some(decay), None, Some(release)],
        decay,
        sustain,
    )
}

fn envelope_handles(
    params: &Parameters,
    amp: Amp,
    ids: [Option<u16>; 5],
    decay: u16,
    sustain: u16,
) -> Vec<Div> {
    let value = |id| params.value(id);
    let edges = amp.edges().enumerate();
    edges
        .filter_map(|(stage, (from, to))| {
            let id = ids[stage].filter(|id| *id != sustain)?;
            let at = point(px(to), px(amp.down(amp.level(stage, 1.))));
            let (before, before_sustain) = (value(id), value(sustain));
            let time = move |x: Pixels| match x == at.x {
                true => before,
                false => {
                    let unit = (f32::from(x) - from - amp.gaps[stage]) / amp.step;
                    parameter(id).from_unit(f64::from(unit.clamp(0., 1.)))
                }
            };
            let is_decay = id == decay;
            let level = move |y: Pixels| match y == at.y {
                true => before_sustain,
                false => {
                    let high = amp.size.1 - 2. * amp.pad;
                    100. * f64::from((amp.size.1 - amp.pad - f32::from(y)) / high)
                }
            };
            let turn = move |to: Pos| {
                let mut turns = vec![(id, time(to.x))];
                turns.extend(is_decay.then(|| (sustain, level(to.y))));
                turns
            };
            let ids = match is_decay {
                true => vec![id, sustain],
                false => vec![id],
            };
            let pull = Pull::to(format!("amp-{id}"), ids, at, turn);
            Some(grip_at(params, at, Way::Round, pull))
        })
        .collect()
}

/// A sine as it is in the file, and as one hears it.
fn sine(b: Rect, [drive, rate, bits]: [f64; 3], on: bool) -> Vec<Shape> {
    let columns = f32::from(b.size.width).ceil() as usize;
    let [before, after] = worn(drive, rate, bits, columns + 1);
    let high = b.size.height * 0.5 - px(5.);
    let line = |wave: &[f32]| {
        let place = |(n, level): (usize, &f32)| {
            let x = b.size.width * (n as f32 / columns as f32);
            b.origin + point(x, b.size.height * 0.5 - high * level.clamp(-1., 1.))
        };
        wave.iter().enumerate().map(place).collect::<Vec<_>>()
    };
    let is_worn = [drive, rate, bits] != [0., 48_000., 16.];
    let before = is_worn.then(|| straight(&line(&before), 1.3, gpui::rgba(BEFORE)));
    let after = straight(&line(&after), 1.6, signal(on, PALE));
    before.into_iter().flatten().chain(after).collect()
}

/// Two notes, and the way of the pitch from the one to the other.
#[derive(Clone, Copy)]
struct Step {
    glide: f32,
    is_fixed: bool,
    /// The second note goes on with the sound of the first.
    is_joined: bool,
}

impl Step {
    fn of(values: &BTreeMap<u16, f64>) -> Self {
        Self {
            glide: parameter(GLIDE).to_unit(values[&GLIDE]) as f32,
            is_fixed: values[&FIXED_PITCH] != 0.,
            is_joined: values[&PLAY_MODE] == 2.,
        }
    }

    fn draw(self, b: Rect, on: bool) -> Vec<Shape> {
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        let (from, low) = (w * 0.36, h * 0.72);
        let high = if self.is_fixed { low } else { h * 0.26 };
        let to = from + w * 0.45 * self.glide;
        let gap = if self.is_joined { 0. } else { 3. };
        let note = |x: [f32; 2], y| {
            let line = placed_in(b, &x.map(|x| (x, y)));
            straight(&line, 4., signal(on, NOTE))
        };
        let way = [(3., low), (from, low), (to, high), (w - 3., high)];
        [
            note([3., from - gap], low),
            note([from, w - 3.], high),
            straight(&placed_in(b, &way), 1.5, signal(on, PALE)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}
