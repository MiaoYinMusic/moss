//! Floating editors for the effects that run inside Moss. The project owns the
//! values. A panel only takes over a parameter for the duration of a gesture.

mod controls;

mod instrument;
mod preview;
use instrument::Selection;
pub use library::{install as install_presets, refresh as refresh_presets};
use moss_project_model::MidiEffect;
use moss_project_session::Instrument;
use moss_project_session::instrument_presets::{InstrumentPreset, Sound, preset_there};
pub use preview::SamplePreview;
pub use wave::WaveView;
#[cfg(all(feature = "offscreen", feature = "capture"))]
pub(crate) use {family::cost::measure, wave::measure as measure_wave_synth};

pub(crate) use moss_project_session::FactoryDevice as Face;

#[derive(Clone, Debug)]
pub struct ZoneView {
    pub analysis: Option<Arc<moss_project_session::Analysis>>,
    pub tempo: (f64, bool),
    pub id: moss_project_model::ZoneId,
    pub zone: moss_project_model::Zone,
    /// The loop runs back and forth.
    pub bounce: bool,
    /// The loop goes on after the key is up. `None` as up to 0.2.14: it does not, and its fade lies
    /// inside the loop, where there is always room.
    pub release: Option<bool>,
    /// It takes turns with this one, which decides on its keys.
    pub turn_of: Option<moss_project_model::ZoneId>,
    pub name: String,
    pub samples: Option<Arc<[f32]>>,
    pub peaks: Option<Arc<moss_project_session::Peaks>>,
    pub state: moss_project_session::FileState,
}

impl ZoneView {
    pub fn has_old_loop(&self) -> bool {
        self.release.is_none()
    }
}

/// Every slice brings the sound of its whole file. Comparing that would take
/// the window's time with each change, and another sound has another place.
impl PartialEq for ZoneView {
    fn eq(&self, other: &Self) -> bool {
        fn same<T: ?Sized>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
            match (a, b) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => a.is_none() && b.is_none(),
            }
        }
        let small = |z: &Self| (z.id, z.zone, z.tempo, z.bounce, z.release, z.turn_of);
        small(self) == small(other)
            && self.name == other.name
            && self.state == other.state
            && same(&self.analysis, &other.analysis)
            && same(&self.samples, &other.samples)
            && same(&self.peaks, &other.peaks)
    }
}
mod drawing;
mod drums;
mod dynamics;
mod family;
mod hands;
mod history;
mod keys;
mod layout;
mod library;
mod paint;
mod parts;
mod presets;
mod pull;
mod reveal;
mod sampler;
mod sketch;
mod spectrum;
mod wave;

#[cfg(feature = "capture")]
mod capture;
#[cfg(feature = "capture")]
pub(crate) use capture::capture;
#[cfg(test)]
pub(crate) mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gpui::{
    App, Bounds, Context, CursorStyle, Div, Entity, EventEmitter, Hsla, KeyDownEvent, MouseButton,
    MouseDownEvent, Pixels, Point, Size, StyleRefinement, Subscription, Window, canvas, div, point,
    prelude::*, px, size,
};
#[cfg(any(test, feature = "capture"))]
use moss_effects::Meters;
use moss_effects::{Effect, Parameter};

use crate::project_window::layout::{BARS_HEIGHT, BELOW_TITLE_ROW};
use crate::{widgets, widgets::theme};
use family::live::{Alive, Dots, Live};
pub use family::live::{Ask, News, Song};
use family::{Family, Layout};
pub use hands::Hands;
use parts::look;
use widgets::parameters::{Edit, Note, OwnList, Parameters, area, centered};
use widgets::{Menus, inside};

#[derive(Clone, Debug, PartialEq)]
pub struct PanelData {
    pub slot: u128,
    pub effect: Face,
    /// Without those of `turns`.
    pub zones: Vec<ZoneView>,
    /// The recordings that take turns with one of the zones.
    pub turns: Vec<ZoneView>,
    /// The name of the strip containing this slot.
    pub track: String,
    pub side_chain: Option<String>,
    pub bypassed: bool,
    /// Where the knobs are set for a family window, or heard for older windows.
    /// Missing values use the factory setting.
    pub values: BTreeMap<u16, f64>,
    /// Parameters with project automation curves.
    pub automated: BTreeSet<u16>,
    pub wave: WaveView,
    pub sound: Sound,
    pub is_tried: bool,
    pub fitted: Vec<(u16, Option<f64>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PanelEvent {
    DropSamples(gpui::ExternalPaths),
    DropFile(crate::timeline::files::MovingFile),
    Preset(u128, usize),
    Chord(u128, u8, Vec<u8>),
    /// With the velocity of the place that was struck, if there is one.
    Play(u128, u8, Option<u8>),
    Release(u128, u8),
    Preview(moss_project_model::ZoneId, bool),
    StopSample(u128),
    Slice(moss_project_model::ZoneId, moss_project_model::SliceEdit),
    Zone(moss_project_model::ZoneId, moss_project_model::Zone),
    Remove(moss_project_model::ZoneId),
    Map(u128),
    /// What a hand has pulled so far. Only this computer plays it, until [`Self::Zone`] or
    /// [`Self::Slice`] writes the same or [`Self::DropZones`] gives it up.
    HoldZone(moss_project_model::ZoneId, moss_project_model::Zone),
    HoldSlices(moss_project_model::ZoneId, moss_project_model::SliceEdit),
    DropZones,
    /// See [`moss_project_session::Session::set_loop`].
    Loop {
        zone: moss_project_model::ZoneId,
        way: moss_project_session::LoopWay,
        release: Option<bool>,
    },
    /// The next three ask for files first. They become new samples of this Sampler.
    AddSamples(u128),
    /// They take turns with this sample.
    AddTurns(moss_project_model::ZoneId),
    /// One file comes in the place of this one, if the sample still has it then.
    ReplaceSample(moss_project_model::ZoneId, moss_project_model::FileHash),
    /// Moss listens to this sample, or to all of a Sampler, and then changes them. This takes its
    /// time, see [`Running`]. The same event again gives it up.
    FindLoop(moss_project_model::ZoneId),
    MapByPitch(u128),
    /// Drag previews are followed by one final turn. Single edits are final.
    Turn {
        slot: u128,
        knobs: Vec<(u16, f64)>,
        finished: bool,
    },
    /// Restore the factory settings of these parameters.
    Reset {
        slot: u128,
        knobs: Vec<u16>,
    },
    /// Steps of an arpeggiator. Until it is finished, only this computer plays them.
    Draw {
        steps: moss_project_model::DrawnSteps,
        finished: bool,
    },
    /// Those that are not finished were never drawn.
    Undraw,
    /// Gives an LFO of a Wave Synth these points. The first is 0.
    DrawLfo {
        slot: u128,
        lfo: usize,
        points: Vec<moss_project_session::wave_synth::LfoPoint>,
        /// A hand has bent a shape from the menu into them.
        from_menu: bool,
    },
    /// Lets a source of a Wave Synth move a knob, or gives the pair other values.
    Assign {
        slot: u128,
        modulation: moss_project_session::wave_synth::Modulation,
    },
    /// Takes the source off the target. Both as in `Modulation`.
    Unassign {
        slot: u128,
        pair: (usize, usize),
    },
    /// Gives a pair another source or target.
    Reassign {
        slot: u128,
        old: (usize, usize),
        new: (usize, usize),
    },
    /// Puts an effect inside a Wave Synth at this place among all.
    MoveEffect {
        slot: u128,
        effect: &'static str,
        place: usize,
    },
    /// Writes these knobs in one step that Cmd-Z takes back, unlike a turn: another sound for a
    /// pad, another scale.
    ChangeKnobs {
        slot: u128,
        label: &'static str,
        knobs: Vec<(u16, f64)>,
    },
    /// A click on a key gives a voice of a Chord another interval, and Cmd-Z takes it back.
    ChangeVoice {
        slot: u128,
        voice: (u16, f64),
    },
    LoadPreset {
        slot: u128,
        preset: Box<InstrumentPreset>,
    },
    TryPreset {
        slot: u128,
        preset: Option<Box<InstrumentPreset>>,
    },
    KeepTried {
        slot: u128,
    },
    SavePreset {
        slot: u128,
        name: String,
        category: &'static str,
        replace: bool,
    },
    /// Why the files of the presets have not changed, while no browser is open that says it.
    Complain(String),
    /// The preset of the slot has another name now.
    NamePreset {
        slot: u128,
        name: String,
    },
    /// Gives up the knobs that were in a hand.
    LetGo {
        slot: u128,
        knobs: Vec<u16>,
    },
    Bypass {
        slot: u128,
        bypassed: bool,
    },
    /// Gives a macro of a Wave Synth a name, or takes it away. The first is 0.
    NameMacro {
        slot: u128,
        n: usize,
        name: String,
    },
    /// The loudness of a Limiter counts from here on.
    RestartLoudness {
        slot: u128,
    },
    /// A Compressor listens to the song for its Makeup Gain. See [`Listening`].
    MatchLoudness {
        slot: u128,
    },
    /// An EQ plays its chosen band alone now.
    Solo {
        slot: u128,
    },
    /// An EQ listens to a band's detector to set its Threshold.
    SetThreshold {
        slot: u128,
        band: u16,
    },
    /// It gives that up, or its message has been read.
    StopListening {
        slot: u128,
    },
    Close {
        slot: u128,
    },
    /// Position in window coordinates for the project automation menu.
    SideChain {
        slot: u128,
        at: Point<Pixels>,
    },
    OpenMenu {
        slot: u128,
        knob: u16,
        at: Point<Pixels>,
    },
}

impl PanelEvent {
    /// The sample whose ends, keys or loop it changes.
    pub fn zone(&self) -> Option<moss_project_model::ZoneId> {
        match *self {
            Self::Zone(zone, _) | Self::Slice(zone, _) | Self::Loop { zone, .. } => Some(zone),
            _ => None,
        }
    }
}

/// How a device does that listens to the song and then sets a knob, such as for Match Loudness.
#[derive(Clone, Debug, PartialEq)]
pub enum Listening {
    /// It has heard so many seconds of so many.
    Heard(u8, u8),
    /// Why it has set nothing.
    Failed(String),
}

/// An event of a Sampler that takes its time, and how much of it is done, in percent.
#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    pub event: PanelEvent,
    pub percent: u8,
}

type Pos = Point<Pixels>;
type Rect = Bounds<Pixels>;

#[derive(Default)]
pub struct Panels {
    /// The project window shows a menu. A click outside only closes that.
    pub has_popup: bool,
    held_keys: u128,
    // Back to front. The empty part of the layer has no hitbox.
    stack: Vec<Floating>,
    /// Counts the pictures of [`Self::set_waves`].
    turn: usize,
    /// The same for [`Self::listening`].
    family_turn: usize,
    moving: Option<(u128, Pos)>,
    /// The one that was opened or touched last, until a press outside.
    in_hand: Option<u128>,
    /// What the others hold, also in windows that are closed.
    hands: Hands,
    /// How each panel was left when it closed.
    left: BTreeMap<u128, (Face, Left)>,
}

/// What of a panel stays while it is closed.
#[derive(Default)]
struct Left {
    wave: wave::Open,
    open: family::Open,
    shelf: presets::Shelf,
    /// What a family window keeps for itself.
    alive: Option<Box<dyn Alive>>,
}

struct Floating {
    slot: u128,
    effect: Face,
    origin: Option<Pos>,
    /// As it was drawn last.
    extent: Size<Pixels>,
    panel: Entity<Panel>,
}

impl EventEmitter<PanelEvent> for Panels {}

impl Panels {
    pub fn held_keys(&mut self, keys: impl Iterator<Item = u8>, cx: &mut App) {
        let held = keys.fold(0u128, |bits, key| bits | (1 << key));
        let pressed = held & !self.held_keys;
        self.held_keys = held;
        if pressed != 0 {
            for f in self.stack.iter().rev() {
                if f.panel
                    .update(cx, |p, cx| p.learn_key(pressed.trailing_zeros() as u8, cx))
                {
                    break;
                }
            }
        }
    }

    pub fn open(&mut self, data: PanelData, cx: &mut Context<Self>) {
        let family = Family::of(data.effect);
        self.open_as(data, family, cx);
    }

    fn open_as(
        &mut self,
        data: PanelData,
        family: Option<&'static Family>,
        cx: &mut Context<Self>,
    ) {
        let PanelData { slot, effect, .. } = data;
        self.in_hand = Some(slot);
        if let Some(view) = self.get(slot) {
            if view.effect == effect {
                view.panel.update(cx, |p, cx| p.sync(data, cx));
                self.raise(slot, cx);
                // The keys are for it now, also if it was in front already.
                cx.notify();
                return;
            }
            self.close(slot, cx);
        }
        let left = self.left.remove(&slot).filter(|(of, _)| *of == effect);
        let left = left.map(|(_, left)| left).unwrap_or_default();
        let panel = cx.new(|cx| Panel::new(data, left, family, cx));
        cx.subscribe(&panel, |this, _, event, cx| {
            match *event {
                PanelEvent::Close { slot } => this.close(slot, cx),
                PanelEvent::Solo { slot } => this.end_solo_besides(slot, cx),
                _ => {}
            }
            cx.emit(event.clone());
        })
        .detach();
        let window = Floating {
            slot,
            effect,
            origin: None,
            extent: Size::default(),
            panel,
        };
        self.show_hands(&window, cx);
        self.stack.push(window);
        cx.notify();
    }

    fn get(&self, slot: u128) -> Option<&Floating> {
        self.stack.iter().find(|f| f.slot == slot)
    }

    fn raise(&mut self, slot: u128, cx: &mut Context<Self>) {
        if let Some(i) = self.stack.iter().position(|f| f.slot == slot)
            && i + 1 != self.stack.len()
        {
            let active = self.stack.remove(i);
            self.stack.push(active);
            cx.notify();
        }
    }

    pub fn close(&mut self, slot: u128, cx: &mut Context<Self>) {
        self.take_away(slot, true, cx);
    }

    /// `is_there` is false when the slot is gone or frozen, so that nothing can be kept in it.
    fn take_away(&mut self, slot: u128, is_there: bool, cx: &mut Context<Self>) {
        if let Some(i) = self.stack.iter().position(|f| f.slot == slot) {
            let view = self.stack.remove(i);
            if view.panel.read(cx).should_keep_preset() {
                cx.emit(PanelEvent::KeepTried { slot });
            }
            if view.effect == Face::Instrument(Instrument::Sampler) {
                cx.emit(PanelEvent::StopSample(slot));
            }
            if self.moving.is_some_and(|m| m.0 == slot) {
                self.moving = None;
            }
            if let Some(event) = view.panel.update(cx, |p, cx| {
                p.loading = None;
                let edit = p.parameters.update(cx, |p, _| p.finish(is_there));
                edit.map(|edit| p.event(edit, cx))
            }) {
                cx.emit(event);
            }
            if let Some(event) = view.panel.update(cx, |p, cx| {
                let edit = p.numbers.as_ref()?.update(cx, |p, _| p.finish(is_there))?;
                p.number_event(&edit, cx)
            }) {
                cx.emit(event);
            }
            let amounts = view.panel.read(cx).amounts.clone();
            let edit = amounts.and_then(|p| p.update(cx, |p, _| p.finish(is_there)));
            if let Some(edit) = edit {
                cx.emit(PanelEvent::edit(slot, edit));
            }
            let left = view.panel.update(cx, |p, cx| {
                p.let_go(is_there, cx);
                p.close_card(is_there, cx);
                p.stop_waiting(cx);
                p.leave(cx)
            });
            self.left.insert(slot, (view.effect, left));
            // Nobody would get its last words if it went before them.
            cx.defer(move |_| drop(view));
            cx.notify();
        }
    }

    pub fn sampler_at(&self, point: Pos) -> Option<moss_project_model::SlotId> {
        let top = self.panel_at(point)?;
        (top.effect == Face::Instrument(Instrument::Sampler))
            .then(|| moss_project_model::SlotId::from_raw(top.slot))
    }
    pub fn covers(&self, point: Pos) -> bool {
        self.panel_at(point).is_some()
    }
    fn panel_at(&self, point: Pos) -> Option<&Floating> {
        self.stack.iter().rev().find(|f| {
            f.origin
                .is_some_and(|o| Rect::new(o, f.extent).contains(&point))
        })
    }

    pub fn is_open(&self, slot: u128) -> bool {
        self.get(slot).is_some()
    }

    /// Whether the presets of a panel are open, or the list of a parameter.
    pub fn has_menu(&self, cx: &App) -> bool {
        let mut panels = self.stack.iter().map(|f| f.panel.read(cx));
        let has_list = |p: &Panel| p.sets().any(|p| p.read(cx).has_menu());
        panels.any(|p| p.has_menu(cx) || p.menu.is_some() || has_list(p))
    }

    /// Returns false if none is. Then the key is for somebody else.
    pub fn menu_key(&self, event: &KeyDownEvent, window: &mut Window, cx: &mut App) -> bool {
        let mut panels = self.stack.iter().rev().map(|f| &f.panel);
        panels.any(|panel| {
            panel.update(cx, |p, cx| {
                p.menu_key(event, window, cx)
                    || p.wave_menu_key(event, window, cx)
                    || p.sets()
                        .any(|p| p.update(cx, |p, cx| p.menu_key(event, cx)))
            })
        })
    }

    fn front_in_hand(&self) -> Option<&Floating> {
        self.in_hand.and_then(|slot| self.get(slot))
    }

    /// Whether the panel that has the keys has a preset browser.
    pub fn has_preset_browser(&self, cx: &App) -> bool {
        self.front_in_hand().is_some_and(|front| {
            let panel = front.panel.read(cx);
            panel.is_wave() || panel.family.is_some()
        })
    }

    /// Puts the cursor into the search of the presets there, and opens them first.
    pub fn search(&self, window: &mut Window, cx: &mut App) {
        if let Some(front) = self.front_in_hand().filter(|_| self.has_preset_browser(cx)) {
            front.panel.update(cx, |p, cx| p.search(window, cx));
        }
    }

    /// Whether the tables of a chosen preset are still being made.
    pub fn is_coming(&self, cx: &App) -> bool {
        self.stack.iter().any(|f| f.panel.read(cx).is_coming())
    }

    /// Whether a hand pulls or draws something in one of the windows.
    pub fn has_hand(&self, cx: &App) -> bool {
        self.stack.iter().any(|f| f.panel.read(cx).has_hand(cx))
    }

    /// Gives that up, as Escape does. Returns false if there is none.
    pub fn give_up_hand(&self, cx: &mut App) -> bool {
        let had_hand = self.has_hand(cx);
        for f in self.stack.iter().filter(|_| had_hand) {
            f.panel.update(cx, Panel::give_up_hand);
        }
        had_hand
    }

    /// Opens the menu of the preset that is loaded. Returns false if no browser has the keys.
    #[cfg(not(target_os = "macos"))]
    pub(crate) fn selection_menu(&self, window: &Window, cx: &mut App) -> bool {
        self.front_in_hand().is_some_and(|front| {
            let open = |p: &mut Panel, cx: &mut Context<Panel>| p.preset_selection_menu(window, cx);
            front.panel.update(cx, open)
        })
    }

    /// Gives up such presets. Returns false if there are none.
    pub fn cancel_coming(&self, cx: &mut App) -> bool {
        let was_coming = self.is_coming(cx);
        for f in self.stack.iter().filter(|_| was_coming) {
            f.panel.update(cx, |p, cx| {
                p.loading = None;
                cx.notify();
            });
        }
        was_coming
    }

    /// The same samples can be in the other song, and the same device with other values.
    pub fn song_changed(&mut self, cx: &mut App) {
        for (_, left) in self.left.values_mut() {
            if let Some(alive) = &mut left.alive {
                alive.forget();
            }
        }
        for f in &self.stack {
            f.panel.update(cx, |p, cx| {
                p.loading = None;
                p.give_up_hand(cx);
                p.give_up_numbers(cx);
                p.let_go(false, cx);
                p.close_card(false, cx);
                p.stop_waiting(cx);
                p.solo = false;
                if let Some((_, live)) = &p.family {
                    live.update(cx, Live::forget);
                    p.sync_numbers(cx);
                    p.follow_notes(cx);
                }
                cx.notify();
            });
        }
    }

    pub fn close_menus(&self, window: &mut Window, cx: &mut App) {
        for f in &self.stack {
            f.panel.update(cx, |p, cx| {
                p.close_menu(window, cx);
                p.close_wave_menu(cx);
                p.close_lists(cx);
            });
        }
    }

    /// A place on the arc that shows how far a source moves a target of a Wave Synth.
    #[cfg(test)]
    pub fn on_arc(&self, slot: u128, pair: (usize, usize), cx: &App) -> Pos {
        let panel = self.get(slot).unwrap().panel.read(cx);
        panel.rings.as_ref().unwrap().read(cx).on_arc(pair)
    }

    /// The pair whose line has the mark in the Matrix.
    #[cfg(test)]
    pub fn marked_pair(&self, slot: u128, cx: &App) -> Option<(usize, usize)> {
        let panel = self.get(slot).unwrap().panel.read(cx);
        panel.matrix.marked_pair()
    }

    /// In stacking order, with the front panel last.
    pub fn slots(&self) -> Vec<u128> {
        self.stack.iter().map(|f| f.slot).collect()
    }

    /// Refresh open editors without reordering them. Missing slots close.
    pub fn set_data(&mut self, data: Vec<PanelData>, cx: &mut Context<Self>) {
        let mut incoming: BTreeMap<_, _> = data.into_iter().map(|d| (d.slot, d)).collect();
        for slot in self.slots() {
            let Some(data) = incoming.remove(&slot) else {
                self.take_away(slot, false, cx);
                continue;
            };
            if let Some(f) = self.get(slot)
                && f.effect == data.effect
            {
                f.panel.update(cx, |p, cx| p.sync(data, cx));
            } else {
                self.open(data, cx);
            }
        }
    }

    /// What became of a preset that somebody chose, saved or renamed, or of a sample that was
    /// changed, also if the song has refused it. The window does not wait for the next tick,
    /// because Save would write into the preset before it, and a quick step would begin at the
    /// sample before the last one.
    pub fn answered(&self, data: PanelData, cx: &mut App) {
        if let Some(f) = self.get(data.slot).filter(|f| f.effect == data.effect) {
            f.panel.update(cx, |p, cx| p.sync(data, cx));
        }
    }

    /// Apply values in plain units, leaving held controls alone.
    pub fn set_values(&mut self, slot: u128, values: &BTreeMap<u16, f64>, cx: &mut App) {
        if let Some(f) = self.get(slot) {
            f.panel.update(cx, |p, cx| {
                if p.parameters.update(cx, |p, _| p.update_values(values)) {
                    p.changed(cx);
                    p.check_waiting(cx);
                    p.sync_numbers(cx);
                }
            });
        }
    }

    /// Where the song is now. A panel that does not show the tempo leaves it alone.
    pub fn set_tempo(&mut self, slot: u128, bpm: f64, cx: &mut App) {
        if let Some(f) = self.get(slot) {
            f.panel.update(cx, |p, cx| {
                let mut changed = false;
                for view in p.data.zones.iter_mut().chain(&mut p.data.turns) {
                    if !view.tempo.1 && view.tempo.0 != bpm {
                        view.tempo.0 = bpm;
                        changed = true;
                    }
                }
                if changed {
                    p.follow_family(cx);
                    p.sync_numbers(cx);
                    cx.notify();
                }
            });
        }
    }

    /// The front family and one behind it get news this frame.
    pub fn listening(&mut self, cx: &App) -> Vec<u128> {
        let families = self
            .stack
            .iter()
            .filter(|f| f.panel.read(cx).family.is_some())
            .map(|f| f.slot)
            .collect();
        turn(families, &mut self.family_turn)
            .into_iter()
            .flatten()
            .collect()
    }

    pub fn hear(&self, slot: u128, news: &News, cx: &mut App) {
        let Some(panel) = self.get(slot).map(|f| &f.panel) else {
            return;
        };
        let Some((_, live)) = &panel.read(cx).family else {
            return;
        };
        let live = live.clone();
        panel.update(cx, |panel, cx| panel.check_heard(news.heard, cx));
        let (is_noted, wants) = live.update(cx, |live, cx| live.hear(news, cx));
        if is_noted {
            panel.update(cx, |panel, cx| {
                // They can be made of what only the engine says, such as the chord of a key.
                panel.sync_numbers(cx);
                panel.follow_notes(cx);
            });
        }
        if wants.controls {
            panel.update(cx, |_, cx| cx.notify());
        }
    }

    /// What a job does that listens to the song for this slot. `None` when it has ended.
    pub fn set_listening(&self, slot: u128, listening: Option<Listening>, cx: &mut App) {
        if let Some(f) = self.get(slot) {
            f.panel.update(cx, |p, cx| {
                if p.listening != listening {
                    p.listening = listening;
                    cx.notify();
                }
            });
        }
    }

    /// Of two bands of two devices, one behind the other, often nothing would be left.
    fn end_solo_besides(&self, slot: u128, cx: &mut App) {
        for f in self.stack.iter().filter(|f| f.slot != slot) {
            f.panel.update(cx, |p, cx| {
                if std::mem::take(&mut p.solo) {
                    cx.notify();
                }
            });
        }
    }

    /// The window that asks to hear a band alone, even behind other windows. Where that cannot be
    /// any more, the wish ends, too, so that it does not come back by itself.
    pub fn solo_bands(&self, cx: &mut App) -> BTreeMap<u128, u16> {
        let mut bands = BTreeMap::new();
        for f in &self.stack {
            if !f.panel.read(cx).solo {
                continue;
            }
            match family::eq::alone(f.panel.read(cx), cx) {
                Some(band) => {
                    bands.insert(f.slot, band);
                }
                None => f.panel.update(cx, |p, cx| {
                    p.solo = false;
                    cx.notify();
                }),
            }
        }
        bands
    }

    /// Whether Set from Sound is bright, and not dim because it could only say why it does nothing.
    #[cfg(test)]
    pub fn is_threshold_ready(&self, slot: u128, cx: &App) -> bool {
        !family::eq::cannot_listen(self.get(slot).unwrap().panel.read(cx), cx)
    }

    /// What a Sampler does just now for its window. `None` when that has ended.
    pub fn set_running(&self, slot: u128, running: Option<Running>, cx: &mut App) {
        if let Some(f) = self.get(slot) {
            f.panel.update(cx, |p, cx| {
                if p.running != running {
                    p.running = running;
                    cx.notify();
                }
            });
        }
    }

    /// What the notes of the open Wave Synths do now. See [`turn`].
    pub fn set_waves(
        &mut self,
        view: impl Fn(u128) -> Option<moss_project_session::wave_synth::View>,
        cx: &mut App,
    ) {
        let is_wave = |f: &&Floating| f.panel.read(cx).live.is_some();
        let waves = self.stack.iter().filter(is_wave).collect();
        let moving = turn(waves, &mut self.turn).into_iter().flatten();
        let moving: Vec<_> = moving.map(|f| (f.slot, f.panel.clone())).collect();
        for (slot, panel) in moving {
            panel.update(cx, |p, cx| p.hear(view(slot), cx));
        }
    }
}

/// Which of these windows, the front one last, get a new picture now: the front one, and of those
/// behind it one after the other. Ten at once would take longer than a frame.
fn turn<T>(mut windows: Vec<T>, count: &mut usize) -> [Option<T>; 2] {
    let front = windows.pop();
    *count = count.wrapping_add(1);
    let index = *count % windows.len().max(1);
    [front, windows.into_iter().nth(index)]
}

/// Family controls show the setting while their pictures can follow the sound.
pub fn shows_settings(face: Face) -> bool {
    Family::of(face).is_some()
}

fn dimensions(effect: Face) -> Size<Pixels> {
    let (w, h) = match effect {
        Face::Instrument(Instrument::Synth) => (900., 520.),
        Face::Instrument(Instrument::WaveSynth) => wave::SIZE,
        Face::Instrument(Instrument::Drums | Instrument::Sampler) | Face::Midi(_) | Face::Fx(_) => {
            unreachable!("its family has the size")
        }
    };
    size(px(w), px(h))
}

const TITLE: f32 = 34.;

/// Whether a press here in the title moves the panel. Its buttons are beside.
fn holds_panel(effect: Face, x: Pixels) -> bool {
    if effect == Face::Instrument(Instrument::WaveSynth) {
        return wave::holds_panel(x);
    }
    x > px(42.) && x < dimensions(effect).width - px(250.)
}

/// Below the title of the window. A panel that is higher scrolls.
fn room(window: &Window) -> Pixels {
    window.viewport_size().height - px(BELOW_TITLE_ROW)
}

impl Render for Panels {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        // A press in a window that lies over another one is not outside of that one, so this hears
        // each press, before the pads do.
        let panels = cx.weak_entity();
        let presses = canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                    if phase.capture() {
                        let _ = panels.update(cx, |panels, cx| panels.end_copy_keys(cx));
                    }
                });
            },
        );
        let mut layer = div().absolute().inset_0().child(presses.absolute());
        for (index, f) in self.stack.iter_mut().enumerate() {
            let slot = f.slot;
            let panel = f.panel.read(cx);
            let layout = panel.layout(window);
            let extent = panel.extent(layout);
            let offset = px(28. * (index % 6) as f32);
            let initial = point(
                (viewport.width - extent.width) * 0.5 + offset,
                (viewport.height - extent.height) * 0.5 + offset,
            );
            let at = inside(f.origin.unwrap_or(initial), extent, viewport);
            f.origin = Some(at);
            f.extent = extent;
            let frame = if layout.is_some() {
                look::frame(div())
            } else if panel.is_wave() {
                look::frame_with_border(div())
            } else {
                div()
                    .rounded(px(10.))
                    .shadow_lg()
                    .bg(theme::panel())
                    .border_1()
                    .border_color(theme::outline())
            };
            let frame = frame
                .absolute()
                .left(at.x)
                .top(at.y)
                .w(extent.width)
                .h(extent.height.min(room(window)))
                .id(format!("effect-{slot}"))
                .debug_selector(move || format!("effect-{slot}"))
                .occlude()
                .capture_any_mouse_down(cx.listener(move |this, e: &MouseDownEvent, w, cx| {
                    this.raise(slot, cx);
                    if this.in_hand.replace(slot) != Some(slot) {
                        for other in this.stack.iter().filter(|f| f.slot != slot) {
                            other.panel.update(cx, |p, cx| p.give_up_keys(w, cx));
                        }
                        cx.notify();
                    }
                    let local = e.position - at;
                    if e.button == MouseButton::Left
                        && local.y < px(TITLE)
                        && this
                            .get(slot)
                            .is_some_and(|f| f.panel.read(cx).holds_title(local))
                    {
                        this.moving = Some((slot, local));
                        cx.notify();
                    }
                    w.prevent_default();
                }))
                .on_mouse_down_out(cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    let Some(panel) = this.get(slot).map(|f| f.panel.clone()) else {
                        return;
                    };
                    // Who tries a preset goes on when he starts the song in the bars above.
                    if !this.has_popup && e.position.y > px(BARS_HEIGHT) {
                        panel.update(cx, Panel::settle_preset);
                    } else if panel.read(cx).is_browsing() {
                        return;
                    }
                    if this.in_hand.take_if(|it| *it == slot).is_some() {
                        cx.notify();
                    }
                }))
                .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation());
            let frame = frame.when(f.effect == Face::Instrument(Instrument::Sampler), |frame| {
                frame
                    .on_drop(cx.listener(|_, files: &gpui::ExternalPaths, _, cx| {
                        cx.emit(PanelEvent::DropSamples(files.clone()))
                    }))
                    .on_drop(
                        cx.listener(|_, file: &crate::timeline::files::MovingFile, _, cx| {
                            cx.emit(PanelEvent::DropFile(file.clone()))
                        }),
                    )
            });
            // Keep live displays in a sibling cache unless they must scroll with the controls.
            let full = StyleRefinement::default().size_full();
            let has_room = extent.height <= room(window);
            layer = layer.child(
                frame
                    .when(has_room, |d| d.child(panel.displays()))
                    .child(f.panel.clone().cached(full))
                    .children(panel.above().filter(|_| has_room)),
            );
        }
        if let Some((slot, offset)) = self.moving {
            let view = cx.weak_entity();
            layer = layer.child(widgets::pointer_tracker(move |pos, w, cx| {
                let _ = view.update(cx, |this, cx| {
                    if let Some(pos) = pos {
                        if let Some(f) = this.stack.iter_mut().find(|f| f.slot == slot) {
                            let panel = f.panel.read(cx);
                            let extent = panel.extent(panel.layout(w));
                            let next = inside(pos - offset, extent, w.viewport_size());
                            if f.origin != Some(next) {
                                f.origin = Some(next);
                                cx.notify();
                            }
                        }
                    } else {
                        this.moving = None;
                        cx.notify();
                    }
                });
            }));
        }
        layer
    }
}

struct Panel {
    data: PanelData,
    preview: Option<SamplePreview>,
    parameters: Entity<Parameters>,
    /// Those of `Family::own`.
    numbers: Option<Entity<Parameters>>,
    /// They have changed a sample, and the song has not said yet what became of it.
    is_unanswered: bool,
    /// With the pictures below its controls.
    family: Option<(&'static Family, Entity<Live>)>,
    open: family::Open,
    dots: Option<Entity<Dots>>,
    /// The key that a hand holds in a picture of this panel.
    sounding: Option<u8>,
    /// What it does there besides.
    gesture: Option<family::gesture::Gesture>,
    /// It lets go when another window comes to the front.
    is_watching: bool,
    /// Title controls and width as drawn by this cached view.
    title_frames: Vec<Rect>,
    title_width: Pixels,

    selection: Selection,
    wave: wave::Open,
    live: Option<Entity<wave::Live>>,
    rings: Option<Entity<wave::Rings>>,
    /// How far each source moves each knob.
    amounts: Option<Entity<Parameters>>,
    /// Whose hand is where.
    at_numbers: hands::AtNumbers,
    matrix: wave::Matrix,
    moved: Option<wave::Moved>,
    browser: presets::Browser,
    shelf: presets::Shelf,
    catalog: Option<Entity<library::List>>,
    /// The last preset that somebody chose here, until `data` has it.
    loading: Option<presets::Coming>,
    motion: wave::Motion,
    reveal: reveal::Reveal,
    menu: Option<wave::WaveMenu>,
    /// Why the last press did nothing.
    refused: Option<&'static str>,
    listening: Option<Listening>,
    /// Whether this window wants to hear its chosen EQ band alone.
    solo: bool,
    running: Option<Running>,
    layers: parts::over::Layers,
    /// See [`Self::copy_after_press`]. Each other press ends it, and so do newly selected regions.
    copy_keys: Option<Subscription>,
}

impl EventEmitter<PanelEvent> for Panel {}

impl PanelData {
    /// The zones, and then the recordings that take turns with them.
    fn samples(&self) -> impl Iterator<Item = &ZoneView> {
        self.zones.iter().chain(&self.turns)
    }

    fn sync_parameters(&mut self, p: &mut Parameters, has_own: bool) -> bool {
        let changed = p.sync(&self.values, &self.automated);
        // Keep only extra data such as stored chords. The numbers of a window itself are compared
        // with what the song has, which can differ from what one sees.
        if !has_own {
            self.values
                .retain(|&id, _| self.effect.parameter(id).is_none());
        }
        self.automated.clear();
        changed
    }
}

impl PanelEvent {
    fn edit(slot: u128, edit: Edit) -> Self {
        match edit {
            Edit::Turn { values, finished } => Self::Turn {
                slot,
                knobs: values,
                finished,
            },
            Edit::Reset(knobs) => Self::Reset { slot, knobs },
            Edit::LetGo(knobs) => Self::LetGo { slot, knobs },
            Edit::Menu { id, at } => Self::OpenMenu { slot, knob: id, at },
        }
    }
}

impl Panel {
    fn new(
        mut data: PanelData,
        left: Left,
        family: Option<&'static Family>,
        cx: &mut Context<Self>,
    ) -> Self {
        let Left {
            wave,
            open,
            shelf,
            alive,
        } = left;
        let parameters = cx.new(|cx| {
            let mut p = Parameters::new(data.effect.parameters(), cx);
            if matches!(data.effect, Face::Midi(_)) {
                // The song keeps no fractions of them.
                p.set_whole();
            }
            if family.is_none() {
                p.set_framed();
            }
            data.sync_parameters(&mut p, family.is_some_and(|family| family.own.is_some()));
            p
        });
        cx.subscribe(&parameters, |p, _, list: &OwnList, cx| {
            match p.list_card(cx) {
                Some(card) => p.ask_for_card(card, cx),
                None => p.open_tables(list.0, cx),
            }
        })
        .detach();
        cx.subscribe(&parameters, |this, set, edit: &Edit, cx| {
            this.touch(&set, Some(edit), cx);
            this.changed(cx);
            cx.emit(this.event(edit.clone(), cx));
        })
        .detach();
        cx.observe(&parameters, |p, set, cx| {
            p.touch(&set, None, cx);
            // Also when a hand takes a grip or lets go of it and turns nothing.
            p.follow_family(cx);
            if !p.is_unanswered {
                p.check_waiting(cx);
            }
            cx.notify();
        })
        .detach();
        let is_whole = matches!(data.effect, Face::Midi(_));
        let numbers = family.and_then(|family| Self::new_numbers(family, is_whole, cx));
        if data.effect == Face::Instrument(Instrument::Sampler) {
            // A press in its pictures takes the keys from the tracks, and the page can change.
            let home = parameters.read(cx).stop_focus(n!("Page").0, cx);
            for set in [Some(&parameters), numbers.as_ref()].into_iter().flatten() {
                set.update(cx, |p, _| p.set_home(home.clone()));
            }
        }
        let (draw, picture): (library::Draw, _) = match family {
            _ if data.effect == Face::Instrument(Instrument::WaveSynth) => {
                (wave::preset_sketch, wave::PLACES.sizes.sketch)
            }
            // The browser is at the same side on all pages of a window.
            Some(family) => {
                let places = (family.sizes)(open)[0].preset_places();
                (family.sketch, places.sizes.sketch)
            }
            // Only for the name on the button, which has no pictures.
            None => (|_, _| sketch::Sketch::default(), (0., 0.)),
        };
        let catalog = library::watch(data.effect, draw, picture, cx);
        let family = family.map(|family| {
            let live =
                cx.new(|cx| Live::new(family, parameters.read(cx).values(), &data, open, alive));
            // The pictures are a view of their own, which is drawn again without the controls.
            cx.subscribe(&live, |_, _, _: &family::live::Arrived, cx| cx.notify())
                .detach();
            (family, live)
        });
        let dots = family.as_ref().map(|(_, live)| {
            let lists = live.read(cx).lists();
            let places = parameters.update(cx, |p, _| {
                p.set_own_lists(lists.map_or(&[], |(ids, _)| ids));
                p.say_places()
            });
            let live = live.clone();
            cx.new(|_| Dots::new(live, places))
        });
        let motion = wave::Motion::default();
        let live = (data.effect == Face::Instrument(Instrument::WaveSynth)).then(|| {
            let opening = motion.opening.clone();
            cx.new(|cx| wave::Live::new(parameters.read(cx).values(), wave, &data.wave, opening))
        });
        let rings = live.clone().map(|live| {
            let places = parameters.update(cx, |p, _| {
                p.set_own_lists(wave::TABLES);
                p.say_places()
            });
            cx.observe_self(|p, cx| p.follow_rings(cx)).detach();
            let rings = cx.new(|cx| wave::Rings::new(live, places, cx));
            cx.subscribe(&rings, |p, _, carried, cx| p.carried(carried, cx))
                .detach();
            rings
        });
        let amounts = rings.is_some().then(|| {
            let amounts = cx.new(|cx| {
                let mut p = Parameters::new(wave::amounts(), cx);
                p.sync(&wave::amounts_of(&data.wave), &data.automated);
                p
            });
            cx.subscribe(&amounts, |p, set, edit: &Edit, cx| {
                p.touch(&set, Some(edit), cx);
                p.turned(edit, cx);
            })
            .detach();
            cx.observe(&amounts, |p, set, cx| {
                p.touch(&set, None, cx);
                p.follow_notes(cx);
                cx.notify();
            })
            .detach();
            amounts
        });
        let panel = Self {
            data,
            preview: None,
            family,
            open,
            dots,
            sounding: None,
            gesture: None,
            is_watching: false,
            title_frames: Vec::new(),
            title_width: px(0.),
            parameters,
            numbers,
            is_unanswered: false,
            selection: Selection::default(),
            wave,
            live,
            rings,
            amounts,
            matrix: wave::Matrix::default(),
            at_numbers: hands::AtNumbers::default(),
            moved: None,
            browser: presets::Browser::default(),
            shelf,
            catalog,
            loading: None,
            motion,
            reveal: reveal::Reveal::default(),
            menu: None,
            refused: None,
            listening: None,
            solo: false,
            running: None,
            layers: parts::over::Layers::new(cx),
            copy_keys: None,
        };
        panel.follow_power(cx);
        panel.follow_family(cx);
        panel.sync_numbers(cx);
        panel.follow_rings(cx);
        panel
    }

    /// The buttons of a device that is off are grey.
    fn follow_power(&self, cx: &mut App) {
        for set in self.sets() {
            set.update(cx, |set, _| set.set_off(self.data.bypassed));
        }
    }

    fn leave(&self, cx: &mut App) -> Left {
        let alive = self.family.as_ref();
        Left {
            wave: self.wave.left(),
            open: self.open,
            shelf: self.shelf,
            alive: alive.map(|(_, live)| live.update(cx, |live, _| live.leave())),
        }
    }

    /// Sounds a key or a pad for as long as a hand holds it. There is one hand, so another key
    /// ends the one before. Without a velocity, nothing says how hard it was struck.
    fn strike(&mut self, key: u8, velocity: Option<u8>, cx: &mut Context<Self>) {
        if let Some(before) = self.sounding {
            self.release(before, cx);
        }
        self.sounding = Some(key);
        cx.emit(PanelEvent::Play(self.data.slot, key, velocity));
        cx.notify();
    }

    fn release(&mut self, key: u8, cx: &mut Context<Self>) {
        // It can have ended without the hand, together with its picture.
        if self.sounding == Some(key) {
            self.sounding = None;
            cx.emit(PanelEvent::Release(self.data.slot, key));
            cx.notify();
        }
    }

    /// Ends what a hand does here besides turning a knob. Returns false if that is no more than a
    /// key or a zone that sounds.
    fn let_go(&mut self, keep: bool, cx: &mut Context<Self>) -> bool {
        if let Some(key) = self.sounding {
            self.release(key, cx);
        }
        if let Some(zone) = self.selection.held.take() {
            cx.emit(PanelEvent::Preview(zone, false));
        }
        self.end_gesture(keep, cx)
    }

    fn has_hand(&self, cx: &App) -> bool {
        self.gesture.is_some()
            || self.all_sets().any(|p| p.read(cx).in_hand().is_some())
            || self.moved.is_some()
            || self
                .rings
                .as_ref()
                .is_some_and(|rings| rings.read(cx).has_source_in_hand())
    }

    fn give_up_hand(&mut self, cx: &mut Context<Self>) {
        for set in self.all_sets() {
            set.update(cx, Parameters::give_up_pull);
        }
        if self.gesture.is_some() {
            self.let_go(false, cx);
        }
        if let Some(rings) = &self.rings {
            rings.update(cx, |rings, cx| rings.put_back(cx));
        }
        if self.moved.is_some() {
            self.put_effect_back(cx);
        }
    }

    /// A gesture does not go on while the person is in another app.
    fn watch(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.family.is_none() || std::mem::replace(&mut self.is_watching, true) {
            return;
        }
        cx.observe_window_activation(w, |p, w, cx| {
            if !w.is_window_active() {
                p.let_go(true, cx);
            }
        })
        .detach();
    }

    fn event(&self, edit: Edit, cx: &App) -> PanelEvent {
        self.drawing_done(&edit, cx)
            .unwrap_or_else(|| PanelEvent::edit(self.data.slot, edit))
    }

    fn open_field(
        &self,
        id: u16,
        text: String,
        w: &mut Window,
        cx: &mut Context<Self>,
        accept: impl Fn(&mut Self, &str, &mut Context<Self>) -> bool + 'static,
    ) {
        let panel = cx.weak_entity();
        self.parameters.update(cx, |p, cx| {
            p.open_field(id, text, w, cx, move |_, input, cx| {
                panel
                    .update(cx, |p, cx| accept(p, input, cx))
                    .unwrap_or(true)
            })
        });
    }

    fn layout(&self, w: &Window) -> Option<Layout> {
        let (family, _) = self.family.as_ref()?;
        Some(family.layout(self.open, room(w)))
    }

    fn extent(&self, layout: Option<Layout>) -> Size<Pixels> {
        layout.map_or_else(|| dimensions(self.data.effect), Layout::extent)
    }

    fn show(&mut self, open: family::Open, cx: &mut Context<Self>) {
        self.finish_preset_gesture(cx);
        if let Some(part) = self.open.part.filter(|_| open.part.is_none()) {
            let tile = parts::tiles::key_of(part);
            let tile = self.parameters.read(cx).stop_focus(&tile, cx);
            let row = self.layers.row.clone();
            self.layers.leaves(&row, tile);
        }
        if (open.page, open.chosen) != (self.open.page, self.open.chosen) {
            self.close_card(true, cx);
        }
        if self.data.effect == Face::Fx(Effect::Eq)
            && self.listening.is_some()
            && family::eq::chosen(open) != family::eq::chosen(self.open)
        {
            cx.emit(PanelEvent::StopListening {
                slot: self.data.slot,
            });
        }
        self.open = open;
        self.follow_family(cx);
        self.check_waiting(cx);
        self.sync_numbers(cx);
        cx.notify();
    }

    fn follow_family(&self, cx: &mut App) {
        if let Some((_, live)) = &self.family {
            self.follow_live(live, cx);
        }
        self.follow_notes(cx);
    }

    fn follow_live(&self, live: &Entity<Live>, cx: &mut App) {
        self.parameters.update(cx, |p, cx| {
            let numbers = self.numbers.as_ref().map(|numbers| numbers.read(cx));
            let is_pulled =
                p.pulls() || self.gesture.is_some() || numbers.is_some_and(Parameters::pulls);
            let both = numbers.map(|numbers| {
                let mut both = numbers.values().clone();
                both.extend(p.values());
                both
            });
            let values = both.as_ref().unwrap_or(p.values());
            live.update(cx, |live, cx| {
                let is_browsing = self.is_browsing();
                live.follow(values, &self.data, is_browsing, self.open, is_pulled, cx);
                live.hold(p.in_hand(), self.layers.open_card(), cx);
            });
        });
    }

    /// What the window says about its numbers, and whose hand they have.
    fn follow_notes(&self, cx: &mut App) {
        let notes = self.family.as_ref();
        let notes = notes.map(|(family, live)| (family.notes)(&live.read(cx).shown()));
        let notes = notes.unwrap_or_default();
        for set in self.all_sets() {
            let mut notes = notes.clone();
            for (id, name) in self.hands_of(set, cx) {
                notes.entry(id).or_default().hand = Some(name);
            }
            set.update(cx, |p, cx| {
                if p.set_notes(notes) {
                    cx.notify();
                }
            });
        }
    }

    fn close_lists(&self, cx: &mut App) {
        for set in self.sets() {
            set.update(cx, |p, cx| p.close_menu(cx));
        }
    }

    fn displays(&self) -> Div {
        let full = StyleRefinement::default().size_full();
        div()
            .absolute()
            .inset_0()
            .children(self.live.clone().map(|live| live.cached(full.clone())))
            .children(
                self.family
                    .as_ref()
                    .map(|(_, live)| live.clone().cached(full)),
            )
    }

    /// What lies above the controls.
    fn above(&self) -> Option<Div> {
        let full = StyleRefinement::default().size_full();
        let layer = div().absolute().inset_0();
        if let Some(dots) = &self.dots {
            return Some(layer.child(dots.clone()));
        }
        Some(layer.child(self.rings.clone()?.cached(full)))
    }

    fn value(&self, id: u16, cx: &App) -> f64 {
        self.parameters.read(cx).value(id)
    }

    fn sync(&mut self, mut data: PanelData, cx: &mut Context<Self>) {
        self.is_unanswered = false;
        self.sync_amounts(&mut data, cx);
        // Whatever has ended the trial also ends the wait for the one chosen after it.
        let is_over = self.data.is_tried && !data.is_tried;
        self.loading
            .take_if(|coming| is_over || coming.tables.is_none());
        self.check_numbers(&data, cx);
        let changed = self
            .parameters
            .update(cx, |p, _| data.sync_parameters(p, self.numbers.is_some()));
        if self.data != data || changed {
            self.sync_zones(&data, cx);
            self.data = data;
            self.changed(cx);
        }
        self.check_waiting(cx);
        self.sync_numbers(cx);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.check_gesture(cx);
        self.follow_power(cx);
        self.follow_family(cx);
        self.follow(cx);
        cx.notify();
    }
}
