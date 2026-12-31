//! The window of the Wave Synth: a page for the whole sound, one for each part of it, and what
//! belongs to all of them.

#[cfg(all(feature = "offscreen", feature = "capture"))]
mod bench;
mod effects;
mod envelope;
mod filter;
mod lfo;
mod library;
mod light;
mod macros;
mod matrix;
mod menus;
mod modulation;
mod oscillator;
mod presets;
mod rings;
mod sources;
mod stage;
#[cfg(test)]
mod tests;
mod voices;

use super::instrument::named;
use super::*;
use crate::presenters::wave_synth::{group_name, knob_title};
use crate::widgets::icons::{Icon, icon};
use crate::widgets::words::{self, Text};
#[cfg(all(feature = "offscreen", feature = "capture"))]
pub(crate) use bench::measure;
pub(super) use effects::Moved;
use gpui::{FontWeight, Stateful};
pub(super) use library::watch as watch_presets;
pub use library::{install as install_presets, refresh as refresh_presets};
use light::Light;
pub(super) use matrix::Matrix;
pub(super) use menus::{TABLES, WaveMenu};
pub(super) use modulation::{amounts, amounts_of};
use moss_effects::{Kind, Unit};
use moss_project_session::instrument_presets::Sound;
use moss_project_session::wave_synth::{Modulation, SOURCES, TARGETS, View};
pub(super) use presets::Browser;
pub(super) use rings::Rings;
pub(super) use stage::Live;
use widgets::Opening;
use widgets::parameters::{Movement, button, name_of, value_of};

/// How wide and high the window is.
pub(super) const SIZE: (f32, f32) = (1064., 672.);
/// Where the tabs in the title are.
const TABS: std::ops::Range<f32> = 379.0..685.;
/// What the names in the title leave free on their right: the tabs and all behind them.
pub(super) const BEHIND_NAMES: f32 = SIZE.0 - TABS.start;
/// Where Level begins.
const LEVEL: f32 = 820.;

/// Of the project, beside the values of the knobs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WaveView {
    pub sound: Sound,
    pub modulations: Vec<Modulation>,
}

/// Where something is in the window: x, y, width and height.
type Frame = (f32, f32, f32, f32);

/// On the way from one to the other.
fn between(from: Frame, to: Frame, way: f32) -> Frame {
    let on = |from: f32, to: f32| from + (to - from) * way;
    let (x, y) = (on(from.0, to.0), on(from.1, to.1));
    (x, y, on(from.2, to.2), on(from.3, to.3))
}

const STAGE: Frame = (12., 44., 1040., 296.);
const SMALL_STAGE: Frame = (12., 44., 332., 112.);
const MACROS: Frame = (12., 348., 1040., 148.);
const SMALL_MACROS: Frame = (352., 44., 700., 112.);
/// The cards of a part, from left to right.
const WHOLE: Frame = (12., 206., 1040., 334.);
const OSC: [Frame; 2] = [(12., 206., 532., 334.), (552., 206., 500., 334.)];
const HALVES: [Frame; 2] = [(12., 206., 516., 334.), (536., 206., 516., 334.)];
const FILTER: [Frame; 2] = [(12., 206., 584., 334.), (604., 206., 448., 334.)];
/// The large picture of a table.
const TABLE: Frame = (24., 252., 508., 226.);
/// How high the large picture of an envelope or LFO is.
const SOURCE_HEIGHT: f32 = 178.;
/// What the filter lets through.
const RESPONSE: Frame = (24., 252., 560., 144.);
/// Where all pages but the first one and the Matrix have their own controls.
const PAGE: Frame = (12., 164., 1040., 498.);
/// The last line of a part.
const LAST: Frame = (12., 624., 1040., 38.);

/// On the Stage.
const VOICES: Frame = (884., 55., 156., 26.);

/// The tile of a part on the first page, counted from the left.
fn tile(n: usize) -> Frame {
    (12. + 209.4 * n as f32, 504., 202.4, 82.)
}

fn placed((x, y, w, h): Frame) -> Div {
    area(x, y, w, h)
}

/// What is inside of the frame, at the places that it has in the window.
fn within(frame: Option<Frame>, content: Div) -> Div {
    let Some((x, y, w, h)) = frame else {
        return content;
    };
    let whole = area(-x, -y, SIZE.0, SIZE.1).child(content);
    area(x, y, w.max(0.), h.max(0.))
        .overflow_hidden()
        .child(whole)
}

/// What a Stage at this place leaves of the small macros beside it.
fn beside((x, _, w, _): Frame) -> Frame {
    let (_, top, _, high) = SMALL_MACROS;
    let left = x + w + 8.;
    (left, top, STAGE.0 + STAGE.2 - left, high)
}

/// A picture that moves by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Picture {
    Stage,
    /// The table of an oscillator.
    Table(usize),
    /// The voices of an oscillator.
    Unison(usize),
    Sub,
    Noise,
    /// Which keys sound.
    Keys,
    Filter,
    /// Of a part on the first page.
    Tile(usize),
    /// Of an envelope or LFO, on its tile and beside a part.
    Source(usize),
    Large(usize),
    /// Of the effect at this place.
    EffectTile(usize),
    /// Of the effect that is open.
    Effect(usize),
}

/// What is open. An envelope or LFO is a place in [`SOURCES`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Sound,
    /// A is 0.
    Osc(usize),
    Sub,
    Filter,
    Voices,
    Source(usize),
    Effects,
    Matrix,
    Presets,
}

/// The parts with a button of their own.
const PARTS: [(Text, Page); 5] = [
    (n!("Osc A"), Page::Osc(0)),
    (n!("Osc B"), Page::Osc(1)),
    (n!("Sub + Noise"), Page::Sub),
    (n!("Filter"), Page::Filter),
    (n!("Voices"), Page::Voices),
];

/// What moves by itself in this window, as far as it is in the picture that is drawn now.
#[derive(Default)]
pub(super) struct Motion {
    /// From the large Stage to the small one, which leaves room for a page.
    pub opening: Opening,
    way: f32,
    tabs: Option<Light>,
    parts: Option<Light>,
}

/// What somebody has open, which stays for the next time.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Open {
    page: Page,
    /// The envelope or LFO beside the filter, where nothing else belongs.
    filter: usize,
    /// The one that lies on the picture of an oscillator, beside its knobs.
    cover: Option<usize>,
    /// The effect that is open on the page Effects.
    effect: usize,
    /// What the list of the presets has. The arrows go through it.
    shelf: presets::Shelf,
    /// What was pressed for the page: it opens from there.
    door: Frame,
}

impl Default for Open {
    fn default() -> Self {
        Self {
            page: Page::Sound,
            filter: 1,
            cover: None,
            effect: 0,
            shelf: presets::Shelf::default(),
            door: STAGE,
        }
    }
}

impl Open {
    fn at(self, page: Page) -> Self {
        Self {
            page,
            cover: None,
            ..self
        }
    }

    fn is_part(self) -> bool {
        !matches!(
            self.page,
            Page::Sound | Page::Effects | Page::Matrix | Page::Presets
        )
    }

    /// Whether the Stage and the macros are small, to leave room for the page.
    fn has_small_stage(self) -> bool {
        self.is_part() || matches!(self.page, Page::Effects | Page::Presets)
    }

    /// Whether the tiles of the envelopes and LFOs are on this page.
    fn has_modulators(self) -> bool {
        self.page == Page::Sound || self.is_part()
    }

    /// What opens this page on the first one.
    fn door(self) -> Frame {
        match self.page {
            Page::Osc(osc) => tile(osc),
            Page::Sub => tile(2),
            Page::Filter => tile(3),
            Page::Effects => tile(4),
            Page::Source(source) => Self::default().modulator(source),
            Page::Voices => VOICES,
            Page::Presets => presets::NAME,
            Page::Sound | Page::Matrix => STAGE,
        }
    }

    /// The place of the tab that is lit.
    fn tab(self) -> usize {
        match self.page {
            Page::Effects => 1,
            Page::Matrix => 2,
            _ => 0,
        }
    }

    /// What is uncovered of the page while it opens. `None` for all of it.
    fn uncovered(self, way: f32) -> Option<Frame> {
        let opens = self.has_small_stage() && way != 1.;
        opens.then(|| {
            let (x, y, w, h) = between(self.door, PAGE, way);
            // The name of the sound is on the Stage, and nothing covers that.
            let (_, top, _, high) = between(STAGE, SMALL_STAGE, way);
            let below = y.max(top + high + 8.);
            (x, below, w, (y + h - below).max(0.))
        })
    }

    /// The tile of an envelope or LFO.
    fn modulator(self, source: usize) -> Frame {
        let y = if self.page == Page::Sound { 594. } else { 548. };
        (12. + 149.72 * source as f32, y, 141.7, 68.)
    }

    /// What lies behind the controls that belong together.
    fn cards(self) -> Vec<Frame> {
        let parts = match self.page {
            Page::Sound => (0..5).map(tile).chain([MACROS]).collect(),
            Page::Osc(_) => OSC.to_vec(),
            Page::Sub => HALVES.to_vec(),
            Page::Filter => FILTER.to_vec(),
            Page::Voices | Page::Source(_) => vec![WHOLE],
            Page::Effects => {
                let tiles = (0..7).map(effects::tile);
                return tiles.chain([SMALL_MACROS, effects::CARD]).collect();
            }
            Page::Presets => return vec![SMALL_MACROS, presets::CARD],
            Page::Matrix => return Vec::new(),
        };
        let around = self.is_part().then_some([SMALL_MACROS, LAST]);
        let modulators = (0..sources::TILES).map(|source| self.modulator(source));
        let around = around.into_iter().flatten().chain(modulators);
        parts.into_iter().chain(around).collect()
    }

    fn pictures(self) -> Vec<(Picture, Frame)> {
        let tiles = |n| {
            let (x, y, ..) = tile(n);
            (Picture::Tile(n), (x + 104., y + 30., 88., 44.))
        };
        let stage = (Picture::Stage, SMALL_STAGE);
        let sources = (0..sources::TILES).map(|source| {
            let (x, y, ..) = self.modulator(source);
            (Picture::Source(source), (x + 9., y + 28., 123.7, 32.))
        });
        let large = self.source().map(|source| {
            let (x, y, w, _) = match self.page {
                Page::Osc(_) => OSC[0],
                Page::Filter => FILTER[1],
                _ => WHOLE,
            };
            let frame = (x + 12., y + 46., w - 24., SOURCE_HEIGHT);
            (Picture::Large(source), frame)
        });
        let own: Vec<_> = match self.page {
            Page::Sound => (0..5).map(tiles).chain([(Picture::Stage, STAGE)]).collect(),
            Page::Osc(osc) => {
                let table = self.table().map(|osc| (Picture::Table(osc), TABLE));
                let unison = (Picture::Unison(osc), (944., 450., 96., 70.));
                [stage, unison].into_iter().chain(table).collect()
            }
            Page::Sub => {
                let [sub, noise] = HALVES.map(|(x, y, w, _)| (x + 12., y + 46., w - 24., 144.));
                vec![stage, (Picture::Sub, sub), (Picture::Noise, noise)]
            }
            Page::Voices => vec![stage, (Picture::Keys, (24., 252., 1016., 132.))],
            Page::Filter => vec![stage, (Picture::Filter, RESPONSE)],
            Page::Source(_) => vec![stage],
            Page::Presets => return vec![stage],
            Page::Effects => {
                let tiles = (0..7).map(|n| (Picture::EffectTile(n), effects::picture(n)));
                let large = (Picture::Effect(self.effect), effects::PICTURE);
                return tiles.chain([stage, large]).collect();
            }
            Page::Matrix => return Vec::new(),
        };
        own.into_iter().chain(sources).chain(large).collect()
    }

    /// What is open the next time after the window was closed. The presets are not: they have a
    /// search and the way back to a sound, and both are gone.
    pub(super) fn left(self) -> Self {
        match self.page {
            Page::Presets => self.at(Page::Sound),
            _ => self,
        }
    }

    /// The oscillator whose table is open, if nothing covers it.
    fn table(self) -> Option<usize> {
        match (self.page, self.cover) {
            (Page::Osc(osc), None) => Some(osc),
            _ => None,
        }
    }

    /// Where the keys and the voices that sound are said.
    fn playing(self) -> Option<Frame> {
        match self.page {
            Page::Sound => Some((512., 58., 500., 20.)),
            Page::Effects | Page::Matrix | Page::Presets => None,
            _ => Some((600., 171., 446., 20.)),
        }
    }

    /// The envelope or LFO that can be edited.
    fn source(self) -> Option<usize> {
        match self.page {
            Page::Source(source) => Some(source),
            Page::Filter => Some(self.filter),
            Page::Osc(_) => self.cover,
            _ => None,
        }
    }

    /// What is open after a click on an envelope or LFO: it goes beside the part, if there is
    /// room for it. A second click uncovers the picture of an oscillator.
    fn with_source(self, source: usize) -> Self {
        match self.page {
            Page::Filter => Self {
                filter: source,
                ..self
            },
            Page::Osc(_) => Self {
                cover: (self.cover != Some(source)).then_some(source),
                ..self
            },
            _ => self.at(Page::Source(source)),
        }
    }
}

/// Whether the title is free here, so that it moves the window.
pub(super) fn holds_panel(x: Pixels) -> bool {
    x > px(42.) && x < px(LEVEL) && !(px(TABS.start)..px(TABS.end)).contains(&x)
}

fn parameter(id: u16) -> &'static Parameter {
    let found = Instrument::WaveSynth.parameter(id);
    found.unwrap_or_else(|| panic!("no knob {id}"))
}

/// The value of a knob in words.
fn said(params: &Parameters, id: u16) -> String {
    value_of(parameter(id), params.value(id))
}

/// The ids of an oscillator begin here. A is 0.
fn oscillator_id(osc: usize) -> u16 {
    4100 + 30 * osc as u16
}

/// The group of a knob in the language of the window, such as “Osc A”.
fn group_of(id: u16) -> &'static str {
    group_name(parameter(id).group)
}

/// The colour of what moves knobs, wherever it is.
fn source_color(source: usize) -> Hsla {
    match source {
        0..7 => theme::track([6, 2, 7, 0, 4, 3, 1][source]).wave,
        // The macros.
        7..11 => theme::track(5).wave,
        _ => theme::text(),
    }
}

/// Holds controls that belong together. A screen reader says its name.
fn card(frame: Frame, name: &'static str) -> Stateful<Div> {
    placed(frame)
        .id(gpui::SharedString::from(format!("card-{name}")))
        .role(gpui::Role::Group)
        .aria_label(name)
}

fn heading(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .flex_none()
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

/// Under the pointer, on a card.
fn lit_softly(style: StyleRefinement) -> StyleRefinement {
    style.bg(theme::control_hover().opacity(0.3))
}

/// The switch of a part.
fn power(params: &Parameters, id: u16) -> Stateful<Div> {
    let on = params.value(id) != 0.;
    let (color, behind) = match on {
        true => (theme::accent(), theme::accent_soft()),
        false => (theme::text_dim(), theme::control()),
    };
    let face = centered().relative().flex_none().size(px(22.));
    let face = face.rounded_full().cursor_pointer().bg(behind);
    let name = format!("{} {}", group_of(id), name_of(parameter(id)));
    let switch = params.knob(face.child(icon(Icon::Power, 15., color)), id);
    switch.aria_label(name)
}

/// The first line of a card: its switch, if it has one, and its name.
fn first_line(params: &Parameters, switch: u16) -> Div {
    let line = area(12., 10., 200., 24.).flex().items_center().gap(px(8.));
    (line.child(power(params, switch))).child(heading(group_of(switch)))
}

/// A number or a choice in a field of its own, below its name.
fn field(params: &Parameters, id: u16) -> Div {
    let name = div().text_size(px(11.)).text_color(theme::text_dim());
    let value = div().w(px(88.)).max_w_full().h(px(26.));
    centered()
        .size_full()
        .flex_col()
        .gap(px(9.))
        .child(name.child(name_of(parameter(id))))
        .child(value.child(params.control(id, true)))
}

/// Knobs and fields beside each other.
fn row(params: &Parameters, frame: Div, ids: &[u16]) -> Div {
    frame.flex().children(ids.iter().map(|&id| {
        let cell = div().flex_1().min_w_0().h_full();
        cell.child(match parameter(id).kind {
            // Few steps, which one reads and not sees.
            Kind::Range {
                unit: Unit::Factor | Unit::Count | Unit::Semitones | Unit::WholeSemitones,
                ..
            }
            | Kind::Choice(_)
            | Kind::List { .. } => field(params, id),
            Kind::Switch => {
                let switch = div().w(px(88.)).h(px(26.)).child(params.control(id, true));
                centered().size_full().child(switch)
            }
            Kind::Range { .. } => params.control(id, false),
        })
    }))
}

impl Panel {
    pub(super) fn is_wave(&self) -> bool {
        self.data.effect == Face::Instrument(Instrument::WaveSynth)
    }

    /// Opens a page. What somebody was turning on the last one is done, and what the hand holds
    /// has nothing below it any more.
    fn go(&mut self, open: Open, cx: &mut Context<Self>) {
        let ids = |all: &[Parameter]| all.iter().map(|p| p.id).collect::<Vec<_>>();
        let knobs = ids(self.data.effect.parameters());
        let edit = (self.parameters).update(cx, |p, cx| p.finish_hidden(&knobs, cx));
        if let Some(edit) = edit {
            cx.emit(self.event(edit, cx));
        }
        if let Some(pairs) = self.amounts.clone() {
            let edit = pairs.update(cx, |p, cx| p.finish_hidden(&ids(amounts()), cx));
            edit.into_iter().for_each(|edit| self.turned(&edit, cx));
        }
        let door = match self.wave.page {
            Page::Sound => open.door(),
            _ => self.wave.door,
        };
        // The Matrix has no Stage, so there is nothing to come from or to go to.
        if [self.wave.page, open.page].contains(&Page::Matrix) {
            self.motion.opening.forget();
        }
        self.wave = Open { door, ..open };
        self.browser = Browser::default();
        self.menu = None;
        self.refused = None;
        self.reveal.want(None);
        if open.page != Page::Effects {
            self.moved = None;
        }
        if let Some(rings) = &self.rings {
            rings.update(cx, |rings, _| rings.leave());
        }
        self.follow(cx);
        cx.notify();
    }

    /// What Escape does: first it uncovers the picture of an oscillator, then it goes back to the
    /// page Sound. Returns false if that one is open.
    pub(super) fn close_part(&mut self, cx: &mut Context<Self>) -> bool {
        if self.wave.page == Page::Presets && self.cancel_presets(cx) {
            return true;
        }
        let next = match self.wave {
            Open {
                page: Page::Sound, ..
            } => return false,
            Open {
                cover: Some(_),
                page: Page::Osc(_),
                ..
            } => Open {
                cover: None,
                ..self.wave
            },
            _ => self.wave.at(Page::Sound),
        };
        self.go(next, cx);
        true
    }

    /// Whether the plain keys are for this page.
    pub(super) fn takes_keys(&self) -> bool {
        matches!(self.wave.page, Page::Effects | Page::Matrix | Page::Presets)
    }

    /// What the keys do while the last press was in this window. Returns false if the key is for
    /// somebody else.
    pub(super) fn page_key(
        &mut self,
        event: &KeyDownEvent,
        is_typing: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        if is_typing {
            // These do nothing in a text.
            let is_free = matches!(key.key.as_str(), "up" | "down") && !key.modifiers.modified();
            return is_free && self.browser.has_focus(w, cx) && self.preset_key(event, w, cx);
        }
        if key.key == "tab"
            && key.modifiers.control
            && (cfg!(target_os = "macos") || !key.modifiers.alt && !key.modifiers.platform)
            && self.is_wave()
        {
            let pages = [Page::Sound, Page::Effects, Page::Matrix];
            let now = pages.iter().position(|page| *page == self.wave.page);
            let on = if key.modifiers.shift { 2 } else { 1 };
            self.go(self.wave.at(pages[(now.unwrap_or(0) + on) % 3]), cx);
            return true;
        }
        match self.wave.page {
            Page::Effects => self.effect_key(event, cx),
            Page::Matrix => self.matrix_key(event, w, cx),
            Page::Presets => self.preset_key(event, w, cx),
            _ => false,
        }
    }

    /// Before each picture.
    pub(super) fn move_on(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let open = self.wave;
        let part = PARTS.iter().position(|(_, page)| *page == open.page);
        let parts = open.is_part();
        self.browser.look(w, cx);
        self.motion.way = self.motion.opening.way(open.has_small_stage(), w, cx);
        self.motion.tabs = Some(Light::new("wave-tabs", 3, Some(open.tab()), w, cx));
        self.motion.parts = parts.then(|| Light::new("wave-parts", PARTS.len(), part, w, cx));
    }

    /// The pictures show what the controls say.
    pub(super) fn follow(&self, cx: &mut Context<Self>) {
        if let Some(live) = &self.live {
            let mut values = self.parameters.read(cx).values().clone();
            self.with_moved(&mut values, cx);
            live.update(cx, |live, cx| {
                live.follow(values, self.wave, &self.data.wave, cx)
            });
        }
    }

    /// What a note of the Wave Synth does now.
    pub(super) fn hear(&self, view: Option<View>, cx: &mut Context<Self>) {
        if let Some(live) = &self.live {
            live.update(cx, |live, cx| live.hear(view, cx));
        }
    }

    /// Something that opens a page.
    fn opens(
        &self,
        element: Div,
        name: &str,
        text: &'static str,
        open: Open,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        // The driver takes an ID without spaces only.
        let id = format!("wave-{}", name.replace(" + ", "-").replace(' ', "-"));
        let marks = self
            .rings
            .as_ref()
            .map(|rings| rings.read(cx).marks.clone());
        let door = marks.map(|marks| {
            let note = move |b: Rect, (), _: &mut Window, _: &mut App| {
                marks.doors.borrow_mut().push((b, open));
            };
            canvas(|_, _, _| (), note).absolute().inset_0()
        });
        named(element.children(door), id, text).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |p, _, _, cx| p.go(open, cx)),
        )
    }

    pub(super) fn wave_header(&self, cx: &Context<Self>) -> Option<[Div; 2]> {
        if !self.is_wave() {
            return None;
        }
        let light = self.motion.tabs.as_ref()?;
        let tabs = [
            (t!("Sound" as synth), Page::Sound, Icon::Wave),
            (t!("Effects"), Page::Effects, Icon::Mixer),
            (t!("Matrix"), Page::Matrix, Icon::Globals),
        ];
        let width = (TABS.end - TABS.start - 6.) / 3.;
        let tabs = tabs.into_iter().enumerate();
        let tabs = tabs.map(|(n, (text, of, sign))| {
            let lit = self.wave.tab() == n;
            let face = light
                .button(n)
                .gap(px(6.))
                .child(icon(sign, 15., light.ink(n)))
                .child(text);
            let open = self.wave.at(of);
            let tab = self.opens(face, &format!("{of:?}"), text, open, cx);
            let tab = tab.role(gpui::Role::Tab).aria_selected(lit);
            let tab = tab.font_weight(FontWeight::SEMIBOLD);
            div().w(px(width)).h_full().child(tab)
        });
        let tabs = area(TABS.start, 5., TABS.end - TABS.start, 24.)
            .flex()
            .gap(px(3.))
            .child(light.behind())
            .children(tabs);
        Some([tabs, self.level(cx)])
    }

    fn level(&self, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        let id = 4000;
        let unit = parameter(id).to_unit(params.value(id)) as f32;
        let slider = area(42., 6., 104., 22.).cursor_pointer().child(
            area(5., 9., 94., 4.).rounded_full().bg(theme::lcd()).child(
                area(0., 0., 94. * unit, 4.)
                    .rounded_full()
                    .bg(theme::accent()),
            ),
        );
        let thumb = area(94. * unit - 1., 5., 12., 12.);
        let slider = slider.child(area(5., 9., 94., 6.).children(params.place(id)));
        let pull = Pull::new(format!("knob-{id}"), Some((id, 94.)), None);
        let slider = params.handle(slider.child(thumb.rounded_full().bg(theme::text())), pull);
        let value = match params.editor(id) {
            Some(editor) => editor,
            None => div()
                .text_right()
                .whitespace_nowrap()
                .child(said(params, id)),
        };
        area(LEVEL, 0., 208., TITLE)
            .child(
                area(0., 9., 40., 16.)
                    .text_color(theme::text_dim())
                    .child(name_of(parameter(id))),
            )
            .child(slider)
            .children(params.mark(id))
            .child(
                area(148., 4., 52., 26.)
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(value),
            )
    }

    pub(super) fn wave_page(&self, cx: &Context<Self>) -> Div {
        let body = div().absolute().inset_0();
        let page = match self.wave.page {
            Page::Sound => return self.sound(body, cx),
            Page::Matrix => return self.matrix(body, cx),
            Page::Effects => self.effects(div(), cx),
            Page::Presets => self.preset_page(div(), cx),
            page => {
                let body = self.part(div(), cx);
                let params = self.parameters.read(cx);
                match page {
                    Page::Osc(osc) => self.oscillator(body, osc, cx),
                    Page::Sub => self.sub(body, params),
                    Page::Filter => self.filter(body, cx),
                    Page::Voices => self.voices(body, params),
                    Page::Source(source) => {
                        let whole = card(WHOLE, words::text("", SOURCES[source]));
                        body.child(self.source(whole, WHOLE.2, source, cx))
                    }
                    _ => body,
                }
            }
        };
        let macros = match self.wave.page {
            Page::Presets => self.sound_card(div(), cx),
            _ => self.macros(div(), cx),
        };
        let macros = within(self.stage_on_its_way().map(beside), macros);
        let page = within(self.wave.uncovered(self.motion.way), page);
        body.child(self.stage_title(cx)).child(macros).child(page)
    }

    /// Where the Stage is while it gets smaller or larger.
    fn stage_on_its_way(&self) -> Option<Frame> {
        let goal = f32::from(u8::from(self.wave.has_small_stage()));
        let way = self.motion.way;
        (way != goal).then(|| between(STAGE, SMALL_STAGE, way))
    }

    /// The whole sound: the Stage, the macros, and a tile for each part.
    fn sound(&self, body: Div, cx: &Context<Self>) -> Div {
        // Lies on the words about the voices.
        let voices = div()
            .cursor_pointer()
            .rounded(px(5.))
            .hover(lit_softly)
            .child(area(136., 5., 16., 16.).child(icon(Icon::ChevronRight, 16., theme::text())));
        let name = n!("Voices");
        let open = self.wave.at(Page::Voices);
        let voices = self.opens(voices, name.0, name.look_up(), open, cx);
        let stage = div()
            .child(self.stage_title(cx))
            .child(placed(VOICES).child(voices));
        let stage = within(self.stage_on_its_way(), stage);
        self.modulators(self.tiles(self.macros(body.child(stage), cx), cx), cx)
    }

    /// What all parts have around them.
    fn part(&self, body: Div, cx: &Context<Self>) -> Div {
        let page = self.wave.page;
        let back = self.opens(
            button("", false)
                .gap(px(4.))
                .child(icon(Icon::Back, 13., theme::text()))
                .child(t!("Sound" as synth)),
            "back",
            t!("Back"),
            self.wave.at(Page::Sound),
            cx,
        );
        let light = self.motion.parts.as_ref();
        let parts = PARTS.into_iter().enumerate();
        let parts = parts.filter_map(|(n, (name, of))| {
            let (text, lit) = (name.look_up(), page == of);
            let face = light?.button(n).px(px(12.)).child(text);
            let part = self.opens(face, name.0, text, self.wave.at(of), cx);
            let part = part
                .role(gpui::Role::Tab)
                .aria_selected(lit)
                .when(!lit, |d| d.hover(|s| s.bg(theme::control_hover())));
            Some(div().h_full().child(part))
        });
        let line = area(12., 169., 700., 24.).flex().gap(px(4.));
        let line = line.children(light.map(Light::behind));
        let line = line.child(div().w(px(82.)).h_full().child(back));
        let line = line.child(
            div()
                .w(px(1.))
                .h(px(16.))
                .mx(px(6.))
                .my(px(4.))
                .bg(theme::divider()),
        );
        let last = card(LAST, t!("Modulation"))
            .child(
                area(14., 11., 90., 16.)
                    .text_color(theme::text_dim())
                    .child(t!("Modulation")),
            )
            .child(self.other_sources(cx))
            .child(area(950., 7., 80., 24.).child({
                let text = t!("Matrix");
                let face =
                    button("", false)
                        .gap(px(6.))
                        .child(icon(Icon::Globals, 14., theme::text()));
                let open = self.wave.at(Page::Matrix);
                // The tab in the title has the name.
                self.opens(face.child(text), "modulations", text, open, cx)
            }));
        self.modulators(body.child(line.children(parts)).child(last), cx)
    }

    /// A tile for each part of the sound. It shows what matters most and opens the part.
    fn tiles(&self, body: Div, cx: &Context<Self>) -> Div {
        let params = self.parameters.read(cx);
        let off = |id| (params.value(id) == 0.).then(|| t!("Off").to_owned());
        let osc = |osc| {
            let id = oscillator_id(osc);
            let position = format!("{} {}", name_of(parameter(id + 2)), said(params, id + 2));
            [said(params, id + 1), off(id).unwrap_or(position)]
        };
        let sub = off(4160).map_or_else(
            || said(params, 4161),
            |off| format!("{} {off}", group_of(4160)),
        );
        let noise = off(4170).map_or_else(
            || said(params, 4171),
            |off| format!("{} {off}", group_of(4170)),
        );
        let filter = [
            said(params, 4201),
            off(4200).unwrap_or_else(|| said(params, 4202)),
        ];
        let tiles = [
            (n!("Osc A"), Page::Osc(0), osc(0)),
            (n!("Osc B"), Page::Osc(1), osc(1)),
            (n!("Sub + Noise"), Page::Sub, [sub, noise]),
            (n!("Filter"), Page::Filter, filter),
            (n!("Effects"), Page::Effects, self.effects_said(params)),
        ];
        body.children(
            tiles
                .into_iter()
                .enumerate()
                .map(|(i, (name, page, lines))| {
                    let text = name.look_up();
                    // The tab in the title has the name of the last one.
                    let id = if page == Page::Effects {
                        "effects"
                    } else {
                        name.0
                    };
                    let open = self.wave.at(page);
                    let [first, second] = lines;
                    let line = |y, line| area(10., y, 92., 16.).truncate().child(line);
                    let face = div()
                        .rounded(px(7.))
                        .cursor_pointer()
                        .child(area(10., 8., 160., 16.).child(heading(text)))
                        .child(area(178., 8., 16., 16.).child(icon(
                            Icon::ChevronRight,
                            16.,
                            theme::text_dim(),
                        )))
                        .child(line(34., first))
                        .child(line(53., second).text_color(theme::text_dim()));
                    let tile = self.opens(face, id, text, open, cx);
                    placed(self::tile(i)).child(tile.hover(lit_softly))
                }),
        )
    }
}

/// Something in a picture that a hand pulls. Each of the two ways can turn a knob, over its whole
/// range within so many points.
struct Pull {
    key: String,
    ids: Vec<u16>,
    ways: [Option<(u16, f32)>; 2],
}

impl Pull {
    /// To the right and up, the value grows.
    fn new(key: String, across: Option<(u16, f32)>, up: Option<(u16, f32)>) -> Self {
        let ways = [across, up.map(|(id, travel)| (id, -travel))];
        let ids = ways.iter().flatten().map(|way| way.0).collect();
        Self { key, ids, ways }
    }
}

impl widgets::parameters::Handle for Pull {
    fn key(&self) -> String {
        self.key.clone()
    }
    fn ids(&self) -> &[u16] {
        &self.ids
    }
    fn drag(&self) -> Box<Movement> {
        let ways = self.ways;
        let mut units = [None; 2];
        Box::new(move |params, delta, _, held| {
            let mut turns = held.to_vec();
            for ((way, unit), delta) in ways.iter().zip(&mut units).zip([delta.x, delta.y]) {
                let Some((id, travel)) = *way else { continue };
                if delta == px(0.) && unit.is_none() {
                    continue;
                }
                let knob = parameter(id);
                let from = unit.unwrap_or_else(|| knob.to_unit(params.value(id)));
                let to = (from + f64::from(delta / px(travel))).clamp(0., 1.);
                *unit = Some(to);
                turns.retain(|turn| turn.0 != id);
                turns.push((id, knob.from_unit(to)));
            }
            turns
        })
    }
}
