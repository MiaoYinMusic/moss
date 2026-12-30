//! Floating editors for the effects that run inside Moss. The project owns the
//! values. A panel only takes over a parameter for the duration of a gesture.

mod controls;

mod instrument;
mod preview;
pub use preview::SamplePreview;
mod midi;
use instrument::Selection;
use moss_project_model::{BuiltIn, Device, MidiEffect};
use moss_project_session::Instrument;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    Fx(Effect),
    Midi(MidiEffect),
    Instrument(Instrument),
}
impl Face {
    fn name(self) -> &'static str {
        match self {
            Self::Fx(e) => e.name(),
            Self::Midi(e) => e.name(),
            Self::Instrument(i) => i.name(),
        }
    }
    fn presets(self) -> Vec<moss_project_session::Preset> {
        moss_project_session::presets(&match self {
            Self::Fx(effect) => Device::BuiltIn(BuiltIn {
                effect: effect.number(),
                name: effect.name().into(),
            }),
            Self::Midi(effect) => Device::MidiFx(effect),
            Self::Instrument(instrument) => Device::Instrument {
                number: instrument.number(),
                name: instrument.name().into(),
            },
        })
    }
    fn parameters(self) -> &'static [Parameter] {
        match self {
            Self::Fx(e) => e.parameters(),
            Self::Midi(e) => moss_project_session::midi_parameters(e),
            Self::Instrument(i) => i.parameters(),
        }
    }
    fn parameter(self, id: u16) -> Option<&'static Parameter> {
        match self {
            Self::Instrument(i) => i.parameter(id),
            _ => self.parameters().iter().find(|p| p.id == id),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ZoneView {
    pub analysis: Option<Arc<moss_project_session::Analysis>>,
    pub tempo: (f64, bool),
    pub id: moss_project_model::ZoneId,
    pub zone: moss_project_model::Zone,
    /// As up to 0.2.14: the fade of its loop lies inside the loop, and always has room.
    pub has_old_loop: bool,
    pub name: String,
    pub samples: Option<Arc<[f32]>>,
    pub peaks: Option<Arc<moss_project_session::Peaks>>,
    pub state: moss_project_session::FileState,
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
        let small = |z: &Self| (z.id, z.zone, z.tempo);
        small(self) == small(other)
            && self.name == other.name
            && self.state == other.state
            && same(&self.analysis, &other.analysis)
            && same(&self.samples, &other.samples)
            && same(&self.peaks, &other.peaks)
    }
}
mod eq;
mod layout;
mod paint;
mod spectrum;

#[cfg(feature = "capture")]
mod capture;
#[cfg(feature = "capture")]
pub(crate) use capture::capture;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gpui::{
    App, Bounds, Context, CursorStyle, Div, Entity, EventEmitter, Hsla, KeyDownEvent, MouseButton,
    MouseDownEvent, Pixels, Point, Size, StyleRefinement, Window, canvas, div, point, prelude::*,
    px, size,
};
use moss_effects::{Effect, Meters, Parameter};

use crate::project_window::layout::BELOW_TITLE_ROW;
use crate::{widgets, widgets::theme};
use paint::Monitor;
use spectrum::Spectrum;
use widgets::parameters::{Edit, Parameters, area, centered};
use widgets::{Menus, inside};

#[derive(Clone, Debug, PartialEq)]
pub struct PanelData {
    pub slot: u128,
    pub effect: Face,
    pub zones: Vec<ZoneView>,
    /// The name of the strip containing this slot.
    pub track: String,
    pub side_chain: Option<String>,
    pub bypassed: bool,
    /// Plain values, keyed by parameter number. Missing values use the factory setting.
    pub values: BTreeMap<u16, f64>,
    /// Parameters with project automation curves.
    pub automated: BTreeSet<u16>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PanelEvent {
    DropSamples(gpui::ExternalPaths),
    DropFile(crate::timeline::files::MovingFile),
    Preset(u128, usize),
    Chord(u128, u8, Vec<u8>),
    Play(u128, u8, bool),
    Preview(moss_project_model::ZoneId, bool),
    StopSample(u128),
    Slice(moss_project_model::ZoneId, moss_project_model::SliceEdit),
    Zone(moss_project_model::ZoneId, moss_project_model::Zone),
    Remove(moss_project_model::ZoneId),
    Map(u128),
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
    Bypass {
        slot: u128,
        bypassed: bool,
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

type Pos = Point<Pixels>;
type Rect = Bounds<Pixels>;

#[derive(Default)]
pub struct Panels {
    held_keys: u128,
    // Back to front. The empty part of the layer has no hitbox.
    stack: Vec<Floating>,
    moving: Option<(u128, Pos)>,
}

struct Floating {
    slot: u128,
    effect: Face,
    origin: Option<Pos>,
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
        let PanelData { slot, effect, .. } = data;
        if let Some(view) = self.get(slot) {
            if view.effect == effect {
                view.panel.update(cx, |p, cx| p.sync(data, cx));
                self.raise(slot, cx);
                return;
            }
            self.close(slot, cx);
        }
        let panel = cx.new(|cx| Panel::new(data, cx));
        cx.subscribe(&panel, |this, _, event, cx| {
            if let PanelEvent::Close { slot } = event {
                this.close(*slot, cx);
            }
            cx.emit(event.clone());
        })
        .detach();
        self.stack.push(Floating {
            slot,
            effect,
            origin: None,
            panel,
        });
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
        if let Some(i) = self.stack.iter().position(|f| f.slot == slot) {
            let view = self.stack.remove(i);
            if view.effect == Face::Instrument(Instrument::Sampler) {
                cx.emit(PanelEvent::StopSample(slot));
            }
            if self.moving.is_some_and(|m| m.0 == slot) {
                self.moving = None;
            }
            if let Some(event) = view
                .panel
                .update(cx, |p, cx| p.parameters.update(cx, |p, _| p.finish()))
            {
                cx.emit(PanelEvent::edit(slot, event));
            }
            // Nobody else hears that the button comes up.
            if let Some(key) = view.panel.update(cx, |p, _| p.selection.playing.take()) {
                cx.emit(PanelEvent::Play(slot, key, false));
            }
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
                .is_some_and(|o| Rect::new(o, dimensions(f.effect)).contains(&point))
        })
    }

    pub fn is_open(&self, slot: u128) -> bool {
        self.get(slot).is_some()
    }

    /// Whether the presets of a panel are open, or the list of a parameter.
    pub fn has_menu(&self, cx: &App) -> bool {
        let mut panels = self.stack.iter().map(|f| f.panel.read(cx));
        panels.any(|p| p.has_menu(cx) || p.parameters.read(cx).has_menu())
    }

    /// Returns false if none is. Then the key is for somebody else.
    pub fn menu_key(&self, event: &KeyDownEvent, window: &mut Window, cx: &mut App) -> bool {
        let mut panels = self.stack.iter().rev().map(|f| &f.panel);
        panels.any(|panel| {
            panel.update(cx, |p, cx| {
                p.menu_key(event, window, cx)
                    || p.parameters.update(cx, |p, cx| p.menu_key(event, cx))
            })
        })
    }

    /// The same samples can be in the other song.
    pub fn song_changed(&self, cx: &mut App) {
        for f in &self.stack {
            f.panel.update(cx, |p, cx| p.stop_waiting(cx));
        }
    }

    pub fn close_menus(&self, window: &mut Window, cx: &mut App) {
        for f in &self.stack {
            f.panel.update(cx, |p, cx| {
                p.close_menu(window, cx);
                p.parameters.update(cx, |p, cx| p.close_menu(cx));
            });
        }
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
                self.close(slot, cx);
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

    /// Apply heard values in plain units, leaving held controls alone.
    pub fn set_values(&mut self, slot: u128, values: &BTreeMap<u16, f64>, cx: &mut App) {
        if let Some(f) = self.get(slot) {
            f.panel.update(cx, |p, cx| {
                if p.parameters.update(cx, |p, _| p.update_values(values)) {
                    p.changed(cx);
                }
            });
        }
    }

    /// Where the song is now. A panel that does not show the tempo leaves it alone.
    pub fn set_tempo(&mut self, slot: u128, bpm: f64, cx: &mut App) {
        if let Some(f) = self.get(slot) {
            f.panel.update(cx, |p, cx| {
                let has_notes = matches!(f.effect, Face::Fx(Effect::Delay | Effect::Reverb));
                if p.tempo != bpm && has_notes {
                    p.tempo = bpm;
                    cx.notify();
                }
                for view in &mut p.data.zones {
                    if !view.tempo.1 && view.tempo.0 != bpm {
                        view.tempo.0 = bpm;
                        cx.notify();
                    }
                }
            });
        }
    }

    pub fn set_meters(&mut self, slot: u128, meters: Meters, cx: &mut App) {
        if let Some(f) = self.get(slot)
            && let Some(m) = f.panel.read(cx).monitor.clone()
        {
            m.update(cx, |m, cx| m.update(meters, cx));
        }
    }

    /// A snapshot of the most recent output, oldest sample first.
    pub fn set_sound(&mut self, slot: u128, sound: &[f32], sample_rate: f64, cx: &mut App) {
        if let Some(f) = self.get(slot)
            && f.effect == Face::Fx(Effect::Eq)
        {
            f.panel.update(cx, |p, cx| {
                if (8000.0..=384000.).contains(&sample_rate) && sample_rate != p.rate {
                    p.rate = sample_rate;
                    p.changed(cx);
                }
                if let Some(spectrum) = &p.spectrum {
                    spectrum.update(cx, |s, cx| {
                        s.update(sound, p.rate, std::time::Instant::now(), cx)
                    });
                }
            });
        }
    }
}

fn dimensions(effect: Face) -> Size<Pixels> {
    let (w, h) = match effect {
        Face::Midi(MidiEffect::Arpeggiator) => (576., 300.),
        Face::Midi(MidiEffect::Chord) => (612., 296.),
        Face::Midi(_) => (492., 202.),
        Face::Instrument(Instrument::Synth | Instrument::WaveSynth) => (900., 520.),
        Face::Instrument(Instrument::Drums) => (610., 438.),
        Face::Instrument(Instrument::Sampler) => (900., 664.),
        Face::Fx(Effect::Eq) => (900., 474.),
        Face::Fx(Effect::Compressor) => (740., 440.),
        Face::Fx(Effect::Gate) => (520., 444.),
        Face::Fx(Effect::Reverb) => (900., 476.),
        Face::Fx(Effect::Delay) => (900., 473.),
        Face::Fx(Effect::Limiter) => (416., 336.),
        Face::Fx(Effect::Gain) => (366., 399.),
    };
    size(px(w), px(h))
}

const TITLE: f32 = 34.;

/// Below the title of the window. A panel that is higher scrolls.
fn room(window: &Window) -> Pixels {
    window.viewport_size().height - px(BELOW_TITLE_ROW)
}

impl Render for Panels {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let mut layer = div().absolute().inset_0();
        for (index, f) in self.stack.iter_mut().enumerate() {
            let slot = f.slot;
            let extent = dimensions(f.effect);
            let offset = px(28. * (index % 6) as f32);
            let initial = point(
                (viewport.width - extent.width) * 0.5 + offset,
                (viewport.height - extent.height) * 0.5 + offset,
            );
            let at = inside(f.origin.unwrap_or(initial), extent, viewport);
            f.origin = Some(at);
            let instrument = matches!(f.effect, Face::Instrument(_) | Face::Midi(_));
            let frame = div()
                .absolute()
                .left(at.x)
                .top(at.y)
                .w(extent.width)
                .h(extent.height.min(room(window)))
                .id(format!("effect-{slot}"))
                .debug_selector(move || format!("effect-{slot}"))
                .rounded(px(10.))
                .shadow_lg()
                .bg(theme::panel())
                .border_1()
                .border_color(theme::outline())
                .occlude()
                .capture_any_mouse_down(cx.listener(move |this, e: &MouseDownEvent, w, cx| {
                    this.raise(slot, cx);
                    let local = e.position - at;
                    if e.button == MouseButton::Left
                        && local.y < px(TITLE)
                        && local.x > px(42.)
                        && local.x < extent.width - px(if instrument { 250. } else { 38. })
                    {
                        this.moving = Some((slot, local));
                        cx.notify();
                    }
                    w.prevent_default();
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
            layer = layer.child(
                frame
                    .when(extent.height <= room(window), |d| {
                        d.child(f.panel.read(cx).displays())
                    })
                    .child(f.panel.clone().cached(full)),
            );
        }
        if let Some((slot, offset)) = self.moving {
            let view = cx.weak_entity();
            layer = layer.child(widgets::pointer_tracker(move |pos, w, cx| {
                let _ = view.update(cx, |this, cx| {
                    if let Some(pos) = pos {
                        if let Some(f) = this.stack.iter_mut().find(|f| f.slot == slot) {
                            let next =
                                inside(pos - offset, dimensions(f.effect), w.viewport_size());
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
    rate: f64,
    parameters: Entity<Parameters>,
    monitor: Option<Entity<Monitor>>,
    spectrum: Option<Entity<Spectrum>>,
    curves: eq::Curves,
    /// Beats in a minute where the song is, for times that are notes.
    tempo: f64,
    /// The band of an EQ whose other knobs are shown, from 0 on.
    band: usize,

    selection: Selection,
}

impl EventEmitter<PanelEvent> for Panel {}

impl PanelData {
    fn sync_parameters(&mut self, p: &mut Parameters) -> bool {
        let changed = p.sync(&self.values, &self.automated);
        // Keep only extra data such as stored chords.
        self.values
            .retain(|&id, _| self.effect.parameter(id).is_none());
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
            Edit::Menu { id, at } => Self::OpenMenu { slot, knob: id, at },
        }
    }
}

impl Panel {
    fn new(mut data: PanelData, cx: &mut Context<Self>) -> Self {
        let parameters = cx.new(|cx| {
            let mut p = Parameters::new(
                data.effect.parameters(),
                (data.effect == Face::Fx(Effect::Eq)).then_some(eq::choice_position),
                cx,
            );
            data.sync_parameters(&mut p);
            p
        });
        cx.subscribe(&parameters, |this, _, edit: &Edit, cx| {
            this.changed(cx);
            cx.emit(PanelEvent::edit(this.data.slot, edit.clone()));
        })
        .detach();
        cx.observe(&parameters, |_, _, cx| cx.notify()).detach();
        let monitor = match data.effect {
            Face::Fx(Effect::Gate | Effect::Compressor | Effect::Gain | Effect::Limiter) => {
                Some(cx.new(|cx| Monitor::new(data.effect, parameters.read(cx).values())))
            }
            _ => None,
        };
        let spectrum =
            (data.effect == Face::Fx(Effect::Eq)).then(|| cx.new(|_| Spectrum::default()));
        let rate = 48000.;
        let mut curves = eq::Curves::default();
        if spectrum.is_some() {
            curves.update(parameters.read(cx).values(), rate);
        }
        Self {
            data,
            preview: None,
            rate,
            monitor,
            spectrum,
            curves,
            tempo: 120.,
            band: 2,
            parameters,
            selection: Selection::default(),
        }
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

    fn displays(&self) -> Div {
        let full = StyleRefinement::default().size_full();
        div()
            .absolute()
            .inset_0()
            .when_some(self.monitor.clone(), |d, m| {
                d.child(paint::monitor_area(self.data.effect).child(m.cached(full.clone())))
            })
            .when_some(self.spectrum.clone(), |d, s| {
                d.child(area(10., 69., 720., 162.).bg(theme::lcd()).rounded(px(6.)))
                    .child(
                        eq::plot_area()
                            .debug_selector(|| "spectrum".into())
                            .bg(theme::lcd())
                            .child(s.cached(full)),
                    )
            })
    }

    fn value(&self, id: u16, cx: &App) -> f64 {
        self.parameters.read(cx).value(id)
    }

    fn sync(&mut self, mut data: PanelData, cx: &mut Context<Self>) {
        let changed = self.parameters.update(cx, |p, _| data.sync_parameters(p));
        if self.data != data || changed {
            self.sync_zones(&data.zones);
            self.data = data;
            self.zones_changed(cx);
            self.changed(cx);
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        if self.data.effect == Face::Instrument(Instrument::Sampler) {
            self.cancel_hidden_cut(cx);
            if !self.has_release(cx)
                && let Some(edit) = self
                    .parameters
                    .update(cx, |p, cx| p.finish_hidden(&[2009, 2013], cx))
            {
                cx.emit(PanelEvent::edit(self.data.slot, edit));
            }
        }
        if self.data.effect == Face::Fx(Effect::Eq) {
            self.curves
                .update(self.parameters.read(cx).values(), self.rate);
        } else if self.data.effect == Face::Fx(Effect::Compressor)
            && let Some(m) = &self.monitor
        {
            self.parameters
                .update(cx, |p, cx| m.update(cx, |m, cx| m.follow(p.values(), cx)));
        }
        cx.notify();
    }
}
