//! Floating editors for the effects that run inside Moss. The project owns the
//! values. A panel only takes over a parameter for the duration of a gesture.

mod controls;
mod envelope;
mod instrument;
mod preview;
pub use preview::SamplePreview;
mod midi;
use instrument::Selection;
use moss_project_model::MidiEffect;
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
    fn parameters(self) -> &'static [Parameter] {
        match self {
            Self::Fx(e) => e.parameters(),
            Self::Midi(e) => moss_project_session::midi_parameters(e),
            Self::Instrument(i) => i.parameters(),
        }
    }
    fn parameter(self, id: u16) -> Option<&'static Parameter> {
        self.parameters().iter().find(|p| p.id == id)
    }
}

#[derive(Clone, Debug)]
pub struct ZoneView {
    pub analysis: Option<Arc<moss_project_session::Analysis>>,
    pub tempo: (f64, bool),
    pub id: moss_project_model::ZoneId,
    pub zone: moss_project_model::Zone,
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
    App, Bounds, Context, CursorStyle, Div, Entity, EventEmitter, Hsla, MouseButton,
    MouseDownEvent, Pixels, Point, Size, StyleRefinement, Window, canvas, div, point, prelude::*,
    px, size,
};
use moss_effects::{Effect, Kind, Meters, Parameter};

use crate::{widgets, widgets::theme};
use controls::{Drag, Editing};
use paint::Monitor;
use spectrum::Spectrum;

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
            if let Some(event) = view.panel.update(cx, |p, _| p.dismiss()) {
                cx.emit(event);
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
                let mut changed = false;
                for (&id, &v) in values {
                    if !p.held(id)
                        && let Some(param) = p.data.effect.parameter(id)
                    {
                        changed |= p.put(id, param.clamp(v));
                    }
                }
                if changed {
                    p.changed(cx);
                }
            });
        }
    }

    pub fn sampler_tempo(&mut self, slot: u128, bpm: f64, cx: &mut App) {
        if let Some(f) = self.get(slot)
            && f.effect == Face::Instrument(Instrument::Sampler)
        {
            f.panel.update(cx, |p, cx| {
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
        Face::Instrument(Instrument::Synth) => (900., 520.),
        Face::Instrument(Instrument::Drums) => (610., 438.),
        Face::Instrument(Instrument::Sampler) => (900., 664.),
        Face::Fx(Effect::Eq) => (740., 474.),
        Face::Fx(Effect::Compressor) => (740., 440.),
        Face::Fx(Effect::Gate) => (520., 444.),
        Face::Fx(Effect::Reverb) => (668., 372.),
        Face::Fx(Effect::Delay) => (668., 354.),
        Face::Fx(Effect::Limiter) => (416., 312.),
        Face::Fx(Effect::Gain) => (366., 254.),
    };
    size(px(w), px(h))
}

fn inside(at: Pos, panel: Size<Pixels>, window: Size<Pixels>) -> Pos {
    point(
        at.x.min(window.width - panel.width).max(px(0.)),
        at.y.min(window.height - panel.height).max(px(0.)),
    )
}

const TITLE: f32 = 34.;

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
                .h(extent.height.min(viewport.height))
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
                frame.on_drop(cx.listener(|_, files: &gpui::ExternalPaths, _, cx| {
                    cx.emit(PanelEvent::DropSamples(files.clone()))
                }))
            });
            // Keep live displays in a sibling cache unless they must scroll with the controls.
            let full = StyleRefinement::default().size_full();
            layer = layer.child(
                frame
                    .when(extent.height <= viewport.height, |d| {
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
    drag: Option<Drag>,
    edit: Option<Editing>,
    choices: Option<u16>,
    monitor: Option<Entity<Monitor>>,
    spectrum: Option<Entity<Spectrum>>,
    curves: eq::Curves,
    watching: bool,
    selection: Selection,
}

impl EventEmitter<PanelEvent> for Panel {}

impl PanelData {
    fn normalize(&mut self) {
        for p in self.effect.parameters() {
            let v = self.values.entry(p.id).or_insert(p.default);
            *v = p.clamp(*v);
        }
    }
}

impl Panel {
    fn new(mut data: PanelData, cx: &mut Context<Self>) -> Self {
        data.normalize();
        let monitor = match data.effect {
            Face::Fx(Effect::Gate | Effect::Compressor | Effect::Gain | Effect::Limiter) => {
                Some(cx.new(|_| Monitor::new(&data)))
            }
            _ => None,
        };
        let spectrum =
            (data.effect == Face::Fx(Effect::Eq)).then(|| cx.new(|_| Spectrum::default()));
        let rate = 48000.;
        let mut curves = eq::Curves::default();
        if spectrum.is_some() {
            curves.update(&data.values, rate);
        }
        Self {
            data,
            preview: None,
            rate,
            monitor,
            spectrum,
            curves,
            drag: None,
            edit: None,
            choices: None,
            watching: false,
            selection: Selection::default(),
        }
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

    fn value(&self, id: u16) -> f64 {
        self.data.values[&id]
    }

    fn put(&mut self, id: u16, value: f64) -> bool {
        if self.value(id) == value {
            return false;
        }
        self.data.values.insert(id, value);
        true
    }

    fn sync(&mut self, mut data: PanelData, cx: &mut Context<Self>) {
        data.normalize();
        for (&id, value) in &mut data.values {
            if self.held(id) {
                *value = self.value(id);
            }
        }
        if self.data != data {
            self.sync_zones(&data.zones);
            self.data = data;
            self.zones_changed(cx);
            self.changed(cx);
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        if self.data.effect == Face::Instrument(Instrument::Sampler) {
            self.cancel_hidden_cut();
            if self.value(2040) != 0. {
                self.finish_release(cx);
            }
        }
        if self.data.effect == Face::Fx(Effect::Eq) {
            self.curves.update(&self.data.values, self.rate);
        } else if self.data.effect == Face::Fx(Effect::Compressor)
            && let Some(m) = &self.monitor
        {
            m.update(cx, |m, cx| m.follow(&self.data.values, cx));
        }
        cx.notify();
    }
}

fn area(x: f32, y: f32, w: f32, h: f32) -> Div {
    div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h))
}

fn centered() -> Div {
    div().flex().items_center().justify_center()
}
