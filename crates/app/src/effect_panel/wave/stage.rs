//! What moves by itself: all pictures of the window, below its controls. While a note sounds only
//! this is drawn again. The controls show what is set, and these pictures what is heard.

use super::sources::ENVELOPES;
use super::*;
use crate::piano_roll::key_name;
use crate::widgets::editor_paint::rect;
use gpui::{Background, Path, PathBuilder};
use moss_project_session::wave_synth::{
    Modulation, Response, TARGETS, View, Wave, cycle, filtered, level_gain,
};
use std::collections::{HashMap, VecDeque};

/// How many waves the Stage has. Each new one pushes the others back.
const WAVES: usize = 40;
/// The points of a wave.
pub(super) const POINTS: usize = 128;
/// Of C3, the note that the pictures of still sounds show.
const HERTZ: f64 = 261.63;

/// A line or a surface of a picture.
pub(super) type Shape = (Path, Background);

/// The shapes of a picture, until something in it changes.
#[derive(Default)]
struct Kept {
    of: Option<(Rect, Vec<f64>)>,
    shapes: Vec<Shape>,
}

pub(in crate::effect_panel) struct Live {
    /// As set, or as a curve of the song has it.
    pub(super) values: BTreeMap<u16, f64>,
    pub(super) open: Open,
    pub(super) modulations: Vec<Modulation>,
    /// What a note does now. `None` while nothing sounds.
    pub(super) view: Option<View>,
    /// The sound as it was in the last pictures, the newest at the end.
    waves: VecDeque<Vec<f32>>,
    /// Counts the changes of `waves`.
    moment: u32,
    /// What stays the same while a note sounds, and beside it what does not.
    kept: HashMap<(Picture, bool), Kept>,
    opening: Opening,
}

impl Live {
    pub fn new(values: &BTreeMap<u16, f64>, open: Open, wave: &WaveView, opening: Opening) -> Self {
        let mut live = Self {
            values: values.clone(),
            open,
            modulations: wave.modulations.clone(),
            view: None,
            waves: VecDeque::new(),
            moment: 0,
            kept: HashMap::new(),
            opening,
        };
        live.rest();
        live
    }

    /// The knobs or the page have changed.
    pub fn follow(
        &mut self,
        values: BTreeMap<u16, f64>,
        open: Open,
        wave: &WaveView,
        cx: &mut Context<Self>,
    ) {
        let is_same = self.open == open && self.modulations == wave.modulations;
        if is_same && self.values == values {
            return;
        }
        self.values = values;
        self.modulations.clone_from(&wave.modulations);
        if !is_same {
            self.kept.clear();
        }
        self.open = open;
        if self.view.is_none() {
            self.rest();
        }
        cx.notify();
    }

    /// What a note does now, some times in a second.
    pub fn hear(&mut self, view: Option<View>, cx: &mut Context<Self>) {
        // The LFOs go on without a note, but nobody hears them.
        let view = view.filter(|view| view.voices > 0);
        if view == self.view {
            return;
        }
        self.view = view;
        match self.view {
            Some(view) => {
                self.waves.pop_front();
                let loud = view.envelopes[0].level;
                let wave = self.wave(0.);
                self.waves
                    .push_back(wave.into_iter().map(|x| x * loud).collect());
                self.moment += 1;
            }
            None => self.rest(),
        }
        cx.notify();
    }

    /// Nothing sounds. Behind the wave as it is set stand those further in its table.
    fn rest(&mut self) {
        let last = (WAVES - 1) as f64;
        let further = |n| 30. * (1. - n as f64 / last);
        self.waves = (0..WAVES).map(|n| self.wave(further(n))).collect();
        self.moment += 1;
    }

    /// Where a knob is heard: as set, or where the newest note moves it.
    pub(super) fn heard(&self, id: u16) -> f64 {
        let place = TARGETS.iter().position(|target| *target == id);
        match (&self.view, place) {
            (Some(view), Some(place)) => parameter(id).from_unit(view.moved[place].into()),
            _ => self.set(id),
        }
    }

    pub(super) fn set(&self, id: u16) -> f64 {
        self.values[&id]
    }

    /// A number of voices, octaves or semitones, as it is heard.
    pub(super) fn count(&self, id: u16) -> f64 {
        self.set(id).round()
    }

    pub(super) fn is_on(&self, id: u16) -> bool {
        self.set(id) != 0.
    }

    /// As it is heard or as it is set.
    pub(super) fn at(&self, id: u16, is_heard: bool) -> f64 {
        if is_heard {
            self.heard(id)
        } else {
            self.set(id)
        }
    }

    /// The filter as it is heard for the newest note, or as it is set for a note on C3.
    pub(super) fn filter_as(&self, is_heard: bool) -> Response {
        let at = |id| self.at(id, is_heard);
        Response {
            kind: self.set(4201) as usize,
            cutoff: at(4202),
            resonance: at(4203),
            key_track: at(4205),
            mix: at(4206),
            up: (self.view.filter(|_| is_heard)).map_or(0., |view| view.up.into()),
        }
    }

    /// The semitones of an oscillator above the note.
    fn pitch(&self, osc: usize, is_heard: bool) -> f64 {
        let id = oscillator_id(osc);
        12. * self.count(id + 5) + self.count(id + 6) + 0.01 * self.at(id + 7, is_heard)
    }

    /// A cycle of an oscillator at a position of its table.
    pub(super) fn cycle(&self, osc: usize, position: f64, is_heard: bool) -> Vec<f32> {
        let [own, other] = [osc, 1 - osc].map(|osc| Wave {
            table: self.set(oscillator_id(osc) + 1) as usize,
            position: self.at(oscillator_id(osc) + 2, is_heard),
            pitch: self.pitch(osc, is_heard),
        });
        let id = oscillator_id(osc);
        let own = Wave { position, ..own };
        let warp = self.set(id + 3) as usize;
        cycle(own, warp, self.at(id + 4, is_heard), other, POINTS)
    }

    /// A cycle of all that sounds together, as loud as each part is, through the filter.
    pub(super) fn wave(&self, further: f64) -> Vec<f32> {
        let pitches = [0, 1].map(|osc| self.pitch(osc, true));
        let is_on = [0, 1].map(|osc| self.is_on(oscillator_id(osc)));
        // The window is one cycle of the first that sounds.
        let pitch = pitches[usize::from(!is_on[0] && is_on[1])];
        let has_filter = self.is_on(4200);
        let (mut dry, mut wet) = (vec![0.; POINTS], vec![0.; POINTS]);
        let mut add = |cycle: Vec<f32>, semitones: f64, level: f64, switch: u16| {
            let speed = 2_f64.powf(semitones / 12.);
            let sum = match has_filter && self.is_on(switch) {
                true => &mut wet,
                false => &mut dry,
            };
            for (i, sum) in sum.iter_mut().enumerate() {
                let at = i as f64 * speed;
                let (from, part) = (at as usize, at.fract() as f32);
                let [a, b] = [from, from + 1].map(|i| cycle[i % POINTS]);
                *sum += (a + (b - a) * part) * level_gain(level) as f32;
            }
        };
        for osc in 0..2 {
            let id = oscillator_id(osc);
            if is_on[osc] {
                let position = (self.heard(id + 2) + further).min(100.);
                let wave = self.cycle(osc, position, true);
                let level = self.heard(id + 15);
                add(wave, pitches[osc] - pitch, level, 4207 + osc as u16);
            }
        }
        if self.is_on(4160) {
            let octave = 12. * self.count(4162);
            add(self.sub(), octave - pitch, self.heard(4163), 4209);
        }
        if wet.iter().any(|x| *x != 0.) {
            let filter = self.filter_as(true);
            let hertz = HERTZ * 2_f64.powf((filter.up + pitch) / 12.);
            for (sum, wet) in dry.iter_mut().zip(filtered(&wet, &filter, hertz)) {
                *sum += wet;
            }
        }
        dry
    }

    /// Sine, triangle, saw and square are the corners of the first table, which ends there also for
    /// a shape of a newer Moss.
    pub(super) fn sub(&self) -> Vec<f32> {
        let wave = Wave {
            table: 0,
            position: self.set(4161).min(3.) * 100. / 3.,
            pitch: 0.,
        };
        cycle(wave, 0, 0., wave, POINTS)
    }

    pub(super) fn modulation(&self, source: usize, target: usize) -> Option<Modulation> {
        modulation::find(&self.modulations, source, target)
    }

    /// The colour of what moves a knob most.
    pub(super) fn color_of(&self, id: u16) -> Hsla {
        let moves = self.modulations.iter().filter(|m| TARGETS[m.target] == id);
        let most = moves.max_by(|a, b| a.amount.abs().total_cmp(&b.amount.abs()));
        most.map_or_else(theme::accent, |m| source_color(m.source))
    }

    /// Where a picture is, once it has been drawn.
    pub(super) fn bounds(&self, picture: Picture) -> Option<Rect> {
        let mut layers = [false, true]
            .map(|moves| self.kept.get(&(picture, moves)))
            .into_iter();
        layers.find_map(|kept| kept?.of.as_ref().map(|(b, _)| *b))
    }

    /// The numbers that a picture was made of.
    #[cfg(test)]
    pub(super) fn made_of(&self, picture: (Picture, bool)) -> Vec<f64> {
        self.kept[&picture].of.clone().unwrap().1
    }

    /// Paints what is kept of a picture, and makes it again only if one of the numbers that it
    /// shows is another one.
    pub(super) fn keep(
        &mut self,
        picture: (Picture, bool),
        b: Rect,
        of: Vec<f64>,
        w: &mut Window,
        make: impl FnOnce(&Self) -> Vec<Shape>,
    ) {
        let mut kept = self.kept.remove(&picture).unwrap_or_default();
        let of = Some((b, of));
        if kept.of != of {
            kept.shapes = make(self);
            kept.of = of;
        }
        for (path, color) in &kept.shapes {
            w.paint_path(path.clone(), *color);
        }
        self.kept.insert(picture, kept);
    }

    fn paint(&mut self, picture: Picture, b: Rect, w: &mut Window, cx: &mut App) {
        match picture {
            Picture::Stage => {
                let of = vec![self.moment.into()];
                self.keep((picture, true), b, of, w, |live| live.stage(b));
            }
            Picture::Table(osc) => self.table(picture, osc, b, w),
            Picture::Unison(osc) => self.unison(picture, osc, b, w),
            Picture::Sub => self.sub_wave(picture, b, w),
            Picture::Noise => self.noise(picture, b, w),
            Picture::Keys => self.keys(b, w),
            Picture::Tile(part @ (0 | 1)) => self.table(picture, part, b, w),
            Picture::Filter | Picture::Tile(3) => self.filter(picture, b, w),
            Picture::Tile(4) => {
                if let Some(effect) = self.last_effect() {
                    self.effect(picture, effect, b, w, cx);
                }
            }
            Picture::EffectTile(place) => {
                let effect = self.effect_at(place);
                self.effect(picture, effect, b, w, cx);
            }
            Picture::Effect(effect) => self.effect(picture, effect, b, w, cx),
            Picture::Tile(_) => {
                self.noise(picture, b, w);
                self.sub_wave(picture, b, w);
            }
            Picture::Source(source) | Picture::Large(source) => match source < ENVELOPES {
                true => self.envelope(picture, source, b, w),
                false => self.lfo(picture, source, b, w),
            },
        }
    }

    /// The waves behind each other, each in front of what lies behind it.
    fn stage(&self, b: Rect) -> Vec<Shape> {
        let (width, height) = (f32::from(b.size.width), f32::from(b.size.height));
        // A small one has every second wave, and the others go on the way there.
        let room = (height - SMALL_STAGE.3) / (STAGE.3 - SMALL_STAGE.3);
        let room = room.clamp(0., 1.);
        let inset = 12. + 12. * room;
        let mut shapes = Vec::new();
        for (n, wave) in self.waves.iter().enumerate() {
            let there = if n % 2 == 0 { room } else { 1. };
            if there == 0. {
                continue;
            }
            let near = n as f32 / (WAVES - 1) as f32;
            let points: Vec<_> = (wave.iter().enumerate())
                .map(|(i, y)| {
                    let x = i as f32 / (POINTS - 1) as f32;
                    // They meet at both ends.
                    let open = (std::f32::consts::PI * x).sin().max(0.).powf(0.87);
                    // Loud sounds stay inside.
                    let y = 0.42 * (near - 0.5) - 0.34 * (1.2 * y).tanh();
                    b.origin
                        + point(
                            px(inset + x * (width - 2. * inset)),
                            px(height * (0.56 + open * y)),
                        )
                })
                .collect();
            shapes.extend(below(
                &points,
                b.bottom(),
                theme::lcd().opacity(0.82 * there),
            ));
            let hue = (155. - 65. * near) / 360.;
            let color = gpui::hsla(hue, 0.62, 0.42 + 0.28 * near, (0.3 + 0.6 * near) * there);
            if n + 1 < WAVES {
                shapes.extend(curve(&points, 0.8 + 0.4 * near, color));
                continue;
            }
            for (wide, strength) in [(10., 0.06), (5., 0.12), (2.8, 0.3)] {
                shapes.extend(curve(&points, wide, color.opacity(strength)));
            }
            shapes.extend(curve(&points, 1.7, gpui::hsla(hue, 0.9, 0.82, 1.)));
        }
        shapes
    }

    /// The keys that sound, and how many notes.
    fn playing(&self) -> Div {
        const MOST: usize = 5;
        let dim = |text| div().text_color(theme::text_dim()).child(text);
        let keys = self.view.map_or(0, |view| view.keys);
        let names = (0..128).filter(|key| keys >> key & 1 == 1).map(key_name);
        let names: Vec<_> = names.collect();
        let more = names.len().checked_sub(MOST).filter(|more| *more > 0);
        let mut shown: Vec<_> = names.into_iter().take(MOST).collect();
        shown.extend(more.map(|more| format!("+{more}")));
        let voices = self.view.map_or(0, |view| view.voices);
        // Mono and Legato have one.
        let all = if self.is_on(4002) {
            1
        } else {
            self.count(4001) as usize
        };
        let meter = canvas(
            |_, _, _| (),
            move |b: Rect, (), w, _| {
                for n in 0..all {
                    let bar = Rect::new(
                        b.origin + point(px(4. * n as f32), px(0.)),
                        size(px(2.5), b.size.height),
                    );
                    let color = if n < voices {
                        theme::accent()
                    } else {
                        theme::lit()
                    };
                    rect(w, bar, color);
                }
            },
        );
        div()
            .flex()
            .justify_end()
            .items_center()
            .gap(px(10.))
            .whitespace_nowrap()
            .when(!shown.is_empty(), |d| {
                let keys = div().flex().gap(px(8.)).text_color(theme::accent());
                let keys = keys.children(shown.into_iter().map(|key| div().child(key)));
                d.child(dim(t!("Playing"))).child(keys)
            })
            .child(meter.w(px(4. * all as f32)).h(px(10.)))
            .child(dim(t!("Voices")))
            .child(t!("{current} of {all}", current = voices, all))
    }
}

/// A smooth line through these points.
pub(super) fn curve(points: &[Pos], width: f32, color: impl Into<Background>) -> Option<Shape> {
    let (first, rest) = points.split_first()?;
    let mut line = PathBuilder::stroke(px(width));
    line.move_to(*first);
    for pair in rest.windows(2) {
        line.curve_to((pair[0] + pair[1]) * 0.5, pair[0]);
    }
    line.line_to(*points.last()?);
    Some((line.build().ok()?, color.into()))
}

/// A cycle of a sound, small in a list.
pub(super) fn sketch(cycle: &[f32], color: Hsla) -> gpui::Canvas<()> {
    let last = cycle.len().saturating_sub(1).max(1) as f32;
    let cycle = cycle.iter().enumerate();
    let places: Vec<_> = cycle
        .map(|(n, y)| (n as f32 / last, 0.5 - 0.42 * y))
        .collect();
    canvas(
        |_, _, _| (),
        move |b: Rect, (), w, _| {
            let place =
                |(x, y): &(f32, f32)| b.origin + point(b.size.width * *x, b.size.height * *y);
            let points: Vec<_> = places.iter().map(place).collect();
            if let Some((path, color)) = curve(&points, 1.2, color) {
                w.paint_path(path, color);
            }
        },
    )
}

/// A line that keeps its corners.
pub(super) fn straight(points: &[Pos], width: f32, color: impl Into<Background>) -> Option<Shape> {
    let (first, rest) = points.split_first()?;
    let mut line = PathBuilder::stroke(px(width));
    line.move_to(*first);
    rest.iter().for_each(|point| line.line_to(*point));
    Some((line.build().ok()?, color.into()))
}

/// The surface between a line and the ground.
pub(super) fn below(points: &[Pos], ground: Pixels, color: impl Into<Background>) -> Option<Shape> {
    let (first, last) = (points.first()?, points.last()?);
    let mut line = PathBuilder::fill();
    line.move_to(point(first.x, ground));
    points.iter().for_each(|point| line.line_to(*point));
    line.line_to(point(last.x, ground));
    line.close();
    Some((line.build().ok()?, color.into()))
}

/// A place on a line, with a dark ring around it.
pub(super) fn dot(w: &mut Window, at: Pos, radius: f32, color: Hsla) {
    for (radius, color) in [(radius + 1.5, theme::lcd()), (radius, color)] {
        let b = Rect::centered_at(at, size(px(2. * radius), px(2. * radius)));
        w.paint_quad(gpui::fill(b, color).corner_radii(px(radius)));
    }
}

impl Render for Live {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let live = cx.entity();
        let open = self.open;
        let way = self.opening.way(open.has_small_stage(), w, cx);
        let stage = between(STAGE, SMALL_STAGE, way);
        let picture = |(picture, frame): (Picture, Frame)| {
            let live = live.clone();
            let canvas = canvas(
                |_, _, _| (),
                move |b, (), w, cx| live.update(cx, |live, cx| live.paint(picture, b, w, cx)),
            );
            let frame = placed(frame).rounded(px(6.)).bg(theme::lcd());
            frame.child(canvas.size_full())
        };
        let card = |frame| placed(frame).rounded(px(7.)).bg(theme::card());
        let uncovered = open.uncovered(way);
        // The first page lies there until the one that opens has covered it.
        let first = uncovered.map(|_| {
            let first = open.at(Page::Sound);
            let pictures = first.pictures().into_iter();
            let pictures = pictures.filter(|(it, _)| *it != Picture::Stage);
            div()
                .children(first.cards().into_iter().map(card))
                .children(pictures.map(&picture))
        });
        let cards = open.cards().into_iter();
        let cards = cards.filter(|frame| *frame != SMALL_MACROS).map(card);
        let pictures = open.pictures().into_iter();
        let pictures = pictures.filter(|(it, _)| *it != Picture::Stage);
        let playing = open.playing().map(|frame| {
            let line = self.playing().size_full();
            placed(frame).child(line)
        });
        // On the first page this line is on the Stage.
        let (on_stage, below) = match open.page {
            Page::Sound => (playing, None),
            _ => (None, playing),
        };
        let page = div()
            .children(cards)
            .children(pictures.map(&picture))
            .children(open.table().map(|osc| self.positions(osc)))
            .children((open.page == Page::Filter).then(|| self.cutoffs()))
            .children(below);
        let page = within(uncovered, page).when(uncovered.is_some(), |page| {
            page.rounded(px(7.)).bg(theme::panel())
        });
        let stage = (open.page != Page::Matrix).then(|| {
            let macros = open.has_small_stage().then(|| card(beside(stage)));
            let on_stage = on_stage.map(|line| within(Some(stage), div().child(line)));
            div()
                .children(macros)
                .child(picture((Picture::Stage, stage)))
                .children(on_stage)
        });
        div()
            .size_full()
            .relative()
            .text_size(px(12.))
            .text_color(theme::text())
            .line_height(px(16.))
            .children(first)
            .children(stage)
            .child(page)
    }
}
