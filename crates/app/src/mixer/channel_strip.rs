//! Views and events only. The owner applies edits and sends the new data back.

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    App, Bounds, ClickEvent, Context, Div, Entity, EventEmitter, Hsla, Modifiers, MouseButton,
    MouseDownEvent, Pixels, Point, ScrollEvent, ScrollHandle, Stateful, StyleRefinement, Window,
    canvas, div, fill, point, prelude::*, px, relative, rgb, size,
};

use moss_project_model::{InputChannels, MIN_VOLUME_DB, Tap, fader_decibels, fader_position};
use moss_project_session::{AutomationMode, Silence};

use crate::commands::{ArmTrack, Command, MonitorTrack, held};
pub use crate::mixer::plugin_menu::PluginChoice;
use crate::mixer::plugin_menu::{Dismiss, PluginCatalog, PluginMenu, Target};
use crate::settings::input_name;
use crate::timeline::track_header::ink;
use crate::widgets::icons::{Icon, icon};
use crate::{widgets, widgets::theme};

pub const WIDTH: f32 = 112.;
const MAX_FX: usize = 8;
const ROW: f32 = 21.;
const PAN_HEIGHT: f32 = 44.;
const ROUTING: f32 = ROW * 3.;
const MIN_FADER: f32 = 120.;
const FOOT: f32 = 84.;
const CAP: f32 = 11.;
const MIN_BELOW_RACK: f32 = ROUTING + PAN_HEIGHT + MIN_FADER + FOOT;

#[derive(Clone, Debug, PartialEq)]
pub struct StripData {
    pub closed: Option<bool>,
    pub stack: Option<u128>,
    pub track: u128,
    pub name: String,
    pub color: Hsla,
    pub kind: StripKind,
    pub slots: Vec<SlotData>,
    pub sends: Vec<SendData>,
    /// The name of the strip that the sound goes to. The main output has none.
    pub output: Option<String>,
    pub automation: AutomationData,
    /// Where the fader is now, which a curve or a hand may have moved.
    pub volume_db: f32,
    pub pan: f32,
    /// Also changes with a curve or a hand, perhaps on a stack around it.
    pub silence: Option<Silence>,
    pub soloed: bool,
    pub armed: Option<bool>,
    pub monitoring: bool,
    /// What an audio track records from.
    pub input: Option<InputChannels>,
    /// Linear amplitudes, with 1.0 at 0 dBFS.
    pub levels: [f32; 2],
    pub peak_db: f32,
    pub selected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripKind {
    Folder,
    Instrument,
    Audio,
    /// Tracks and sends go into it.
    Bus,
    /// Stereo Out, where everything ends.
    Output,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SendData {
    pub id: u128,
    /// The name of the bus.
    pub to: String,
    /// Minus infinity is off.
    pub level_db: f32,
    pub tap: Tap,
    pub bypassed: bool,
}

/// Where everything on a strip is that a curve or a hand can move.
#[derive(Clone, Debug, PartialEq)]
pub struct Positions {
    pub volume_db: f32,
    pub pan: f32,
    pub silence: Option<Silence>,
    /// The levels of the sends, in their order.
    pub sends: Vec<f32>,
}

/// What the automation of a track does on this computer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AutomationData {
    pub mode: AutomationMode,
    /// Something on it has a curve.
    pub has_curves: bool,
    /// Switched off for everybody: the curves are there, and nothing follows them.
    pub is_ignored: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotData {
    pub id: u128,
    pub name: String,
    pub instrument: bool,
    pub can_key: bool,
    pub outputs: usize,
    pub connected: usize,
    pub midi: bool,
    pub bypassed: bool,
    pub state: SlotState,
    pub locked_by: Option<String>,
    /// For an effect that changes hands together with this instrument.
    pub taken_with: Option<String>,
    pub window_open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlotState {
    Loading,
    Ready,
    Crashed(String),
    Missing(String),
    /// Moss is still looking for it.
    Searching,
    NeedsUpdate,
    Late,
    /// Its track plays a file, so it is not heard and cannot be changed.
    Frozen,
}

/// Positions are zero-based within the effects, after removal for a move.
/// An instrument has its own slot at position zero.
#[derive(Clone, Debug, PartialEq)]
pub enum StripEvent {
    Select(u128),
    InstrumentOutput {
        track: u128,
        add: bool,
    },
    /// With `finished: false` the fader is in a hand. Every gesture ends with
    /// `finished: true`. That alone is a click, the wheel or a typed value.
    SetVolume {
        track: u128,
        db: f32,
        finished: bool,
    },
    SetPan {
        track: u128,
        pan: f32,
        finished: bool,
    },
    SetSendLevel {
        send: u128,
        db: f32,
        finished: bool,
    },
    BypassSend {
        send: u128,
        bypassed: bool,
    },
    SetMute {
        track: u128,
        muted: bool,
    },
    SetSolo {
        track: u128,
        soloed: bool,
    },
    ClearSolo,
    SetMonitoring {
        track: u128,
        on: bool,
    },
    SetArmed {
        track: u128,
        armed: bool,
        /// And disarm all others.
        exclusive: bool,
    },
    Rename {
        track: u128,
        name: String,
    },
    SetFollowTempo {
        track: u128,
        follow: bool,
    },
    AddPlugin {
        track: u128,
        choice: PluginChoice,
        position: usize,
    },
    ReplacePlugin {
        slot: u128,
        choice: PluginChoice,
    },
    RemovePlugin {
        slot: u128,
    },
    BypassPlugin {
        slot: u128,
        bypassed: bool,
    },
    MovePlugin {
        slot: u128,
        track: u128,
        position: usize,
    },
    OpenPlugin {
        slot: u128,
    },
    RestartPlugin {
        slot: u128,
    },
    /// Makes a plug-in of somebody else mine.
    TakeOverPlugin {
        slot: u128,
    },
    ResetPeak {
        track: u128,
    },
    /// The menu of a send, or of the empty slot below them.
    OpenSends {
        track: u128,
        send: Option<u128>,
        at: Point<Pixels>,
    },
    /// The menu with the places that the sound can go to.
    SideChain {
        slot: u128,
        at: Point<Pixels>,
    },
    OpenOutputs {
        track: u128,
        at: Point<Pixels>,
    },
    /// The menu with Read, Touch, Latch and Write.
    OpenAutomation {
        track: u128,
        at: Point<Pixels>,
    },
    /// The menu of the input slot.
    OpenInputs {
        track: u128,
        at: Point<Pixels>,
    },
    SetInput {
        track: u128,
        input: InputChannels,
    },
    /// The right button, on no slot. Also selects the track.
    OpenMenu {
        track: u128,
        at: Point<Pixels>,
    },
}

impl StripData {
    pub fn positions(&self) -> Positions {
        Positions {
            volume_db: self.volume_db,
            pan: self.pan,
            silence: self.silence,
            sends: self.sends.iter().map(|send| send.level_db).collect(),
        }
    }

    /// Returns whether that changes anything.
    pub fn set_positions(&mut self, new: &Positions) -> bool {
        self.follow(new, None)
    }

    fn follow(&mut self, new: &Positions, held: Option<Field>) -> bool {
        let mut changed = self.silence != new.silence;
        self.silence = new.silence;
        let mut apply = |field, value: &mut f32, next| {
            if Some(field) != held && *value != next {
                *value = next;
                changed = true;
            }
        };
        apply(Field::Volume, &mut self.volume_db, new.volume_db);
        apply(Field::Pan, &mut self.pan, new.pan);
        for (send, level) in self.sends.iter_mut().zip(&new.sends) {
            apply(Field::Send(send.id), &mut send.level_db, *level);
        }
        changed
    }

    fn value_mut(&mut self, field: Field) -> Option<&mut f32> {
        match field {
            Field::Volume => Some(&mut self.volume_db),
            Field::Pan => Some(&mut self.pan),
            Field::Send(id) => self
                .sends
                .iter_mut()
                .find(|s| s.id == id)
                .map(|s| &mut s.level_db),
            Field::Name => None,
        }
    }

    fn effects(&self) -> impl Iterator<Item = &SlotData> {
        self.slots.iter().filter(|s| !s.instrument && !s.midi)
    }

    pub(crate) fn rows(&self) -> RackRows {
        RackRows {
            midi: if self.kind == StripKind::Instrument {
                (self.slots.iter().filter(|s| s.midi).count() + 1).min(MAX_FX)
            } else {
                0
            },
            effects: (self.effects().count() + 1).min(MAX_FX),
            sends: self.sends.len(),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RackRows {
    midi: usize,
    effects: usize,
    sends: usize,
}

impl RackRows {
    pub fn include(mut self, other: Self) -> Self {
        self.midi = self.midi.max(other.midi);
        self.effects = self.effects.max(other.effects);
        self.sends = self.sends.max(other.sends);
        self
    }

    fn height(self) -> f32 {
        // Input, effects, sends and a shallower empty send slot.
        7. + ROW * (1 + self.midi + self.effects + self.sends) as f32 + 16.
    }

    fn first_slots(midi: usize) -> Self {
        Self {
            midi,
            effects: 1,
            sends: 0,
        }
    }

    pub(crate) fn minimum_height(self) -> f32 {
        MIN_BELOW_RACK + self.minimum_rack_height()
    }

    fn minimum_rack_height(self) -> f32 {
        Self::first_slots(self.midi.min(1)).height()
    }

    /// Leave room for all MIDI inserts when opening the mixer, if the window fits them.
    pub(crate) fn preferred_height(self) -> f32 {
        MIN_BELOW_RACK + Self::first_slots(self.midi).height() + 1.
    }

    fn space(self) -> Div {
        div()
            .h(px(self.height()))
            .min_h(px(self.minimum_rack_height()))
    }
}

/// Keep the expensive controls and the small meter in separate cache entries.
/// GPUI also invalidates ancestors of a notified view.
pub struct ChannelStrip {
    controls: Entity<Controls>,
    meter: Entity<Meter>,
    rows: RackRows,
}

impl EventEmitter<StripEvent> for ChannelStrip {}
impl EventEmitter<StripEvent> for Controls {}
impl EventEmitter<StripEvent> for Meter {}

impl ChannelStrip {
    pub fn new(data: StripData, cx: &mut Context<Self>) -> Self {
        let rows = data.rows();
        let meter = cx.new(|_| Meter::new(&data));
        let controls = cx.new(|_| Controls {
            data,
            rows,
            scroll: ScrollHandle::new(),
            catalog: Rc::default(),
            drag: Rc::default(),
            edit: None,
            menu: None,
            group: Default::default(),
            group_menu: None,
            document: None,
        });
        cx.subscribe(&controls, |_, _, event, cx| cx.emit(event.clone()))
            .detach();
        cx.subscribe(&meter, |_, _, event, cx| cx.emit(event.clone()))
            .detach();
        Self {
            controls,
            meter,
            rows,
        }
    }

    pub(crate) fn align(&mut self, rows: RackRows, scroll: &ScrollHandle, cx: &mut Context<Self>) {
        self.rows = rows;
        self.controls.update(cx, |controls, _| {
            controls.rows = rows;
            controls.scroll = scroll.clone();
        });
    }

    pub fn set_data(&mut self, data: StripData, cx: &mut Context<Self>) {
        self.update(data.rows(), data, cx);
    }

    pub(crate) fn update(&mut self, rows: RackRows, mut data: StripData, cx: &mut Context<Self>) {
        self.rows = rows;
        self.meter.update(cx, |meter, cx| {
            if meter.track != data.track {
                *meter = Meter::new(&data);
                cx.notify();
            } else {
                meter.update(data.levels, data.peak_db, Instant::now(), cx);
            }
        });
        self.controls.update(cx, |controls, cx| {
            // Levels have their own view. A meter change must not rebuild the inserts.
            controls.data.levels = data.levels;
            controls.data.peak_db = data.peak_db;
            let same = controls.data.track == data.track;
            if let Some(drag) = controls.drag.get() {
                // A send may have moved to another row during a shared edit.
                if same && let Some(value) = data.value_mut(drag.field) {
                    *value = drag.value;
                } else {
                    controls.finish(cx);
                }
            }
            if controls.rows == rows && controls.data == data {
                return;
            }
            let deleted = matches!(controls.edit, Some((Field::Send(id), _))
                if !data.sends.iter().any(|s| s.id == id));
            if !same || deleted {
                controls.edit = None;
            }
            if !same || controls.data.slots != data.slots || controls.data.kind != data.kind {
                controls.menu = None;
            }
            controls.data = data;
            controls.rows = rows;
            cx.notify();
        });
    }

    /// Faders follow curves, and the other copy of this strip. Emits no event.
    pub(crate) fn follow(&self, positions: &Positions, cx: &mut App) {
        self.controls.update(cx, |controls, cx| {
            if controls
                .data
                .follow(positions, controls.drag.get().map(|d| d.field))
            {
                cx.notify();
            }
        });
    }

    pub fn set_catalog(&self, catalog: Rc<PluginCatalog>, cx: &mut App) {
        self.controls.update(cx, |controls, cx| {
            if let Some((_, menu)) = &controls.menu {
                menu.update(cx, |menu, cx| menu.set_catalog(catalog.clone(), cx));
            }
            controls.catalog = catalog;
        });
    }

    /// Ends a drag, because nobody will paint the strip any more, and only a painted one follows
    /// the pointer. Whoever calls this passes the event on: what comes from a strip that is
    /// dropped does not arrive.
    pub(crate) fn let_go(&self, cx: &mut App) -> Option<StripEvent> {
        self.controls.update(cx, |controls, _| {
            let drag = controls.drag.take()?;
            controls.changed(drag.field, drag.value, true)
        })
    }

    pub(super) fn shows_menu(&self, cx: &App) -> bool {
        let controls = self.controls.read(cx);
        controls.menu.is_some()
            || controls
                .group_menu
                .as_ref()
                .is_some_and(|(_, panel)| !panel.read(cx).settings_open())
    }

    pub(crate) fn close_popups(&self, cx: &mut App) {
        self.controls.update(cx, |controls, cx| {
            controls.menu = None;
            controls.group_menu = None;
            cx.notify();
        });
    }

    pub fn set_levels(&self, levels: [f32; 2], peak_db: f32, cx: &mut App) {
        self.meter.update(cx, |meter, cx| {
            meter.update(levels, peak_db, Instant::now(), cx)
        });
    }
}

impl Render for ChannelStrip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let folder = self.controls.read(cx).data.kind == StripKind::Folder;
        let full = StyleRefinement::default().size_full();
        div()
            .relative()
            .flex_none()
            .w(px(WIDTH))
            .h_full()
            .min_h(px(self.rows.minimum_height()))
            .child(self.controls.clone().cached(full.clone()))
            // The meter and the fader must gain height together when the rack fits.
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .child(self.rows.space())
                    .child(div().flex_none().h(px(ROUTING + PAN_HEIGHT)))
                    .child(
                        div()
                            .flex_1()
                            .min_h(px(MIN_FADER + 26.))
                            .mr(px(7.))
                            .ml_auto()
                            .w(px(46.))
                            .when(!folder, |d| d.child(self.meter.clone().cached(full))),
                    )
                    .child(div().flex_none().h(px(FOOT - 26.))),
            )
    }
}

pub(crate) fn fraction(db: f32) -> f32 {
    fader_position(db.into()) as f32
}

/// At the bottom it is off.
pub(crate) fn decibels(fraction: f32) -> f32 {
    match fader_decibels(fraction.into()) {
        MIN_VOLUME_DB => f32::NEG_INFINITY,
        db => db as f32,
    }
}

pub(crate) fn db_text(db: f32) -> String {
    if !db.is_finite() {
        return "−∞".into();
    }
    // A value on a curve can be a little beside zero.
    match (db * 10.).round() / 10. {
        0. => "0.0".into(),
        db => format!("{}{db:.1}", if db > 0. { "+" } else { "" }),
    }
}

fn pan_number(pan: f32) -> i32 {
    (pan * if pan < 0. { 64. } else { 63. }).round() as i32
}

/// As the strip shows it, with 0 in the middle.
pub(crate) fn pan_text(pan: f32) -> String {
    match pan_number(pan) {
        0 => "0".into(),
        number => format!("{number:+}"),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Volume,
    Pan,
    Send(u128),
    Name,
}

#[derive(Clone, Copy)]
struct Drag {
    field: Field,
    last_y: Pixels,
    // Keep travel below the first audible dB, so small Shift moves add up.
    position: f32,
    value: f32,
    travel: f32,
}

struct Controls {
    data: StripData,
    rows: RackRows,
    scroll: ScrollHandle,
    catalog: Rc<PluginCatalog>,
    document: Option<gpui::WeakEntity<crate::project_window::workspace::Workspace>>,
    group: crate::mixer::GroupSlot,
    group_menu: Option<(Point<Pixels>, Entity<crate::mixer::GroupPanel>)>,
    menu: Option<(Point<Pixels>, Entity<PluginMenu>)>,
    edit: Option<(Field, widgets::Editor)>,
    drag: Rc<Cell<Option<Drag>>>,
}

impl Controls {
    fn ink(&self) -> Hsla {
        ink(self.data.silence)
    }

    fn field(&self, field: Field) -> Option<Entity<crate::widgets::text_field::TextField>> {
        self.edit
            .as_ref()
            .filter(|(f, _)| *f == field)
            .map(|(_, e)| e.field.clone())
    }

    fn edit(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        let value = match field {
            Field::Volume | Field::Send(_) => {
                let Some(db) = self.data.value_mut(field).copied() else {
                    return;
                };
                db.to_string()
            }
            Field::Pan => pan_number(self.data.pan).to_string(),
            Field::Name => self.data.name.clone(),
        };
        let editor = widgets::Editor::open(
            value,
            window,
            cx,
            move |this: &mut Self, text, cx| {
                match field {
                    Field::Name => {
                        let track = this.data.track;
                        if text.is_empty() {
                            return false;
                        }
                        // Also if it has the name already: the other selected tracks
                        // get it, too.
                        cx.emit(StripEvent::Rename {
                            track,
                            name: text.into(),
                        });
                    }
                    Field::Volume | Field::Send(_) => {
                        let Ok(db) = text.parse::<f32>() else {
                            return false;
                        };
                        if db.is_nan()
                            || db > 6.
                            || (!db.is_finite() && !text.eq_ignore_ascii_case("-inf"))
                        {
                            return false;
                        }
                        this.change(field, db, true, cx);
                    }
                    Field::Pan => {
                        let Ok(value @ -64..=63) = text.parse::<i32>() else {
                            return false;
                        };
                        this.change(
                            field,
                            value as f32 / if value < 0 { 64. } else { 63. },
                            true,
                            cx,
                        );
                    }
                }
                true
            },
            |this| this.edit = None,
        );
        self.edit = Some((field, editor));
    }

    fn change(&mut self, field: Field, value: f32, finished: bool, cx: &mut Context<Self>) {
        if let Some(event) = self.changed(field, value, finished) {
            cx.emit(event);
            cx.notify();
        }
    }

    /// Puts it there, and returns what others have to hear of it.
    fn changed(&mut self, field: Field, value: f32, finished: bool) -> Option<StripEvent> {
        let track = self.data.track;
        *self.data.value_mut(field)? = value;
        Some(match field {
            Field::Volume => StripEvent::SetVolume {
                track,
                db: value,
                finished,
            },
            Field::Pan => StripEvent::SetPan {
                track,
                pan: value,
                finished,
            },
            Field::Send(send) => StripEvent::SetSendLevel {
                send,
                db: value,
                finished,
            },
            Field::Name => return None,
        })
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.drag.take() {
            self.change(drag.field, drag.value, true, cx);
        }
    }

    fn press(
        &mut self,
        field: Field,
        event: &MouseDownEvent,
        travel: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish(cx);
        if event.modifiers.alt {
            return self.change(field, 0., true, cx);
        }
        if event.click_count == 2 {
            return self.edit(field, window, cx);
        }
        let Some(value) = self.data.value_mut(field).copied() else {
            return;
        };
        self.drag.set(Some(Drag {
            field,
            last_y: event.position.y,
            position: if field == Field::Pan {
                value
            } else {
                fraction(value)
            },
            travel,
            value,
        }));
        // Holding still must override a curve, even before the first move.
        self.change(field, value, false, cx);
    }

    fn drag(&mut self, position: Option<Point<Pixels>>, fine: bool, cx: &mut Context<Self>) {
        let Some(position) = position else {
            return self.finish(cx);
        };
        let Some(mut drag) = self.drag.get() else {
            return;
        };
        let dy = (drag.last_y - position.y) / px(drag.travel);
        drag.last_y = position.y;
        let step = dy * if fine { 0.1 } else { 1. };
        if step == 0. {
            return;
        }
        let field = drag.field;
        let min = if field == Field::Pan { -1. } else { 0. };
        drag.position = (drag.position + step).clamp(min, 1.);
        let next = if field == Field::Pan {
            drag.position
        } else {
            decibels(drag.position)
        };
        let changed = next != drag.value;
        drag.value = next;
        self.drag.set(Some(drag));
        if changed {
            self.change(field, next, false, cx);
        }
    }

    fn wheel(&mut self, field: Field, event: &ScrollEvent, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(12.));
        let dy = widgets::vertical_wheel(delta, event.modifiers);
        if dy == px(0.) || delta.x.abs() > dy.abs() {
            return;
        }
        cx.stop_propagation();
        if self.drag.get().is_some() {
            return;
        }
        let Some(value) = self.data.value_mut(field).copied() else {
            return;
        };
        let step = dy / px(if event.modifiers.shift { 6000. } else { 600. });
        let db = decibels(fraction(value) + step);
        self.change(field, db, true, cx);
    }

    fn pan(&self, cx: &Context<Self>) -> Div {
        let pan = self.data.pan;
        let number = pan_text(pan);
        let ink = self.ink();
        let arc = match self.data.silence {
            Some(_) => theme::text_dim(),
            None => theme::accent(),
        };
        let mut row = div()
            .h(px(PAN_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .justify_center();
        if let Some(field) = self.field(Field::Pan) {
            return row.px_2().child(field);
        }
        let knob = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let middle = bounds.center();
                for (radius, color) in [(15., theme::lcd()), (12., theme::lit())] {
                    let rect = Bounds::centered_at(middle, size(px(radius * 2.), px(radius * 2.)));
                    window.paint_quad(fill(rect, color).corner_radii(px(radius)));
                }
                for i in -16i32..=16 {
                    let a = i as f32 / 16.;
                    let angle = a * 2.35;
                    let lit = a >= pan.min(0.) && a <= pan.max(0.);
                    let color = if lit { arc } else { theme::lcd() };
                    let at = middle + point(px(17. * angle.sin()), px(-17. * angle.cos()));
                    let dot = fill(Bounds::centered_at(at, size(px(2.), px(2.))), color);
                    window.paint_quad(dot.corner_radii(px(1.)));
                }
                let angle = pan * 2.35;
                for i in 5..=11 {
                    let at =
                        middle + point(px(i as f32 * angle.sin()), px(-i as f32 * angle.cos()));
                    window.paint_quad(fill(Bounds::centered_at(at, size(px(2.), px(2.))), ink));
                }
            },
        )
        .size(px(38.));
        row = row.child(
            div()
                .id("pan")
                .debug_selector(|| "pan".into())
                .flex()
                .items_center()
                .cursor_row_resize()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, e, w, cx| this.press(Field::Pan, e, 80., w, cx)),
                )
                .child(knob)
                .child(div().w(px(28.)).text_center().text_color(ink).child(number)),
        );
        row
    }

    fn fader(&self, cx: &Context<Self>) -> Stateful<Div> {
        let view = cx.weak_entity();
        let value = fraction(self.data.volume_db);
        let handle = match self.data.silence {
            Some(_) => theme::handle_silent(),
            None => theme::handle(),
        };
        let drawing = canvas(
            |bounds, w, _| w.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                let travel = bounds.size.height - px(2. * CAP);
                let y = |v| bounds.bottom() - px(CAP) - travel * v;
                let x = bounds.left() + px(23.);
                let rect = |v, w, h| Bounds::centered_at(point(x, y(v)), size(px(w), px(h)));
                window.paint_quad(
                    fill(rect(0.5, 6., travel.into()), theme::lcd()).corner_radii(px(3.)),
                );
                for db in [-60., -40., -30., -20., -15., -10., -5., 0., 3., 6.] {
                    for offset in [-14., 14.] {
                        let at = point(x + px(offset), y(fraction(db)));
                        window.paint_quad(fill(
                            Bounds::centered_at(at, size(px(7.), px(1.))),
                            theme::text_dim().opacity(0.6),
                        ));
                    }
                }
                window.paint_quad(fill(rect(value, 24., 24.), theme::lcd()).corner_radii(px(6.)));
                window.paint_quad(fill(rect(value, 22., 22.), handle).corner_radii(px(5.)));
                window.paint_quad(fill(rect(value, 14., 2.), theme::window()));
                window.on_mouse_event(move |e: &MouseDownEvent, phase, w, cx| {
                    if phase.bubble() && e.button == MouseButton::Left && hitbox.is_hovered(w) {
                        let _ = view.update(cx, |this, cx| {
                            this.press(Field::Volume, e, travel.into(), w, cx)
                        });
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        div()
            .id("fader")
            .debug_selector(|| "fader".into())
            .flex_1()
            .min_h(px(MIN_FADER))
            .relative()
            .w(px(65.))
            .ml(px(5.))
            .cursor_row_resize()
            .on_scroll(cx.listener(|this, e, _, cx| this.wheel(Field::Volume, e, cx)))
            .child(drawing)
            .child(
                div()
                    .absolute()
                    .top(px(CAP))
                    .bottom(px(CAP))
                    .right_0()
                    .w(px(23.))
                    .children([6., 0., -5., -10., -15., -20., -30., -60.].map(|db| {
                        let text = if db > 0. {
                            format!("+{db}")
                        } else {
                            db.to_string()
                        };
                        div()
                            .absolute()
                            .w_full()
                            .top(relative(1. - fraction(db)))
                            .mt(px(-6.))
                            .text_right()
                            .text_size(px(10.))
                            .line_height(px(12.))
                            .text_color(if db == 0. {
                                theme::text()
                            } else {
                                theme::text_dim()
                            })
                            .child(text)
                    })),
            )
    }

    fn switches(&self, cx: &Context<Self>) -> Div {
        let d = &self.data;
        let track = d.track;
        let button = |label: &'static str, on, lit| {
            widgets::toggle_in(lit, label, label, on)
                .w(px(if d.kind == StripKind::Audio { 23. } else { 28. }))
                .h(px(20.))
                .px_0()
                .rounded_full()
                .when(d.selected && !on, |d| d.bg(theme::panel()))
                .when(!on, |d| d.text_color(self.ink()))
        };
        let muted = d.silence == Some(Silence::Muted);
        let is_output = d.kind == StripKind::Output;
        let mut switches = div()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(1.))
            .h(px(28.))
            .child(
                button("M", muted, theme::mute())
                    .when(!is_output, |d| d.rounded_r_none())
                    .when(d.silence.is_some() && !muted, |d| {
                        d.text_color(theme::mute())
                            .border_1()
                            .border_color(theme::mute())
                    })
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(StripEvent::SetMute {
                            track,
                            muted: !muted,
                        })
                    })),
            );
        if !is_output {
            let soloed = d.soloed;
            let solo = button("S", soloed, theme::cycle()).rounded_l_none();
            switches =
                switches.child(solo.on_click(cx.listener(move |_, e: &ClickEvent, _, cx| {
                    cx.emit(if e.modifiers().alt {
                        StripEvent::ClearSolo
                    } else {
                        StripEvent::SetSolo {
                            track,
                            soloed: !soloed,
                        }
                    })
                })));
            let player = d.slots.iter().filter(|slot| slot.instrument);
            let player = player.filter_map(|slot| slot.locked_by.as_ref()).next();
            if let Some(player) = player.filter(|_| d.armed == Some(false)) {
                // As in the track's header.
                switches = switches.child(
                    div()
                        .id("strip-locked")
                        .debug_selector(|| "strip-locked".into())
                        .w(px(28.))
                        .ml(px(4.))
                        .flex()
                        .justify_center()
                        .child(icon(Icon::Lock, 13., theme::text_dim()))
                        .tooltip(widgets::tip(t!(
                            "Only {who} can play this instrument",
                            who = player
                        ))),
                );
            } else if let Some(armed) = d.armed {
                let record = button("R", armed, theme::alarm()).ml(px(4.));
                let record = record.when(d.kind == StripKind::Audio, |d| d.rounded_r_none());
                let record = record.when(!armed, |d| d.text_color(theme::alarm()));
                let record = record.tooltip(widgets::tip(record_tip()));
                switches = switches.child(record.on_click(cx.listener(
                    move |_, event: &ClickEvent, _, cx| {
                        cx.emit(StripEvent::SetArmed {
                            track,
                            armed: !armed,
                            exclusive: event.modifiers().alt,
                        })
                    },
                )));
            }
        }
        if d.kind == StripKind::Audio {
            let on = !d.monitoring;
            let monitor =
                button("I", !on, theme::cycle())
                    .rounded_l_none()
                    .tooltip(widgets::tip(monitor_tip()))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(StripEvent::SetMonitoring { track, on })
                    }));
            switches = switches.child(monitor);
        }
        switches
    }

    fn footer(&self, cx: &Context<Self>) -> Div {
        let d = &self.data;
        let track = d.track;
        let is_output = d.kind == StripKind::Output;
        let volume = div()
            .id("volume")
            .debug_selector(|| "volume".into())
            .w(px(46.))
            .h(px(22.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.))
            .bg(theme::lcd())
            .text_color(self.ink())
            .cursor_row_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e, w, cx| this.press(Field::Volume, e, 180., w, cx)),
            )
            .on_scroll(cx.listener(|this, e, _, cx| this.wheel(Field::Volume, e, cx)))
            .child(db_text(d.volume_db));
        let name = d.name.clone();
        let is_selected = self.group.selected == Some(true);
        // The gray of a silent track is hard to read on the green of a selected one.
        let ink = match is_selected {
            true => theme::text(),
            false => self.ink(),
        };
        let label = div()
            .id("strip-name")
            .debug_selector(|| "strip-name".into())
            .when(is_selected, |label| label.bg(theme::accent_soft()))
            .w_full()
            .px_1()
            .h(px(25.))
            .line_height(px(25.))
            .text_color(ink)
            .cursor_pointer()
            .tooltip(widgets::tip(name))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if !is_output
                        && let Some(doc) = this.document.as_ref().and_then(|d| d.upgrade())
                    {
                        doc.update(cx, |w, cx| {
                            w.name_click(
                                moss_project_model::TrackId::from_raw(track),
                                event.click_count == 2,
                                cx,
                            )
                        });
                    }
                    if event.click_count == 2 && !is_output {
                        this.edit(Field::Name, window, cx);
                    } else {
                        if let Some(doc) = this.document.as_ref().and_then(|d| d.upgrade()) {
                            crate::mixer::select_strips(&doc, track, event.modifiers, cx);
                            return;
                        }
                        cx.emit(StripEvent::Select(track));
                    }
                }),
            )
            .flex()
            .items_center()
            .justify_center()
            .gap(px(5.))
            .when_some(d.closed, |label, closed| {
                label.child(
                    div()
                        .id("stack-disclosure")
                        .flex_none()
                        .cursor_pointer()
                        .child(icon(
                            if closed {
                                Icon::TriangleRight
                            } else {
                                Icon::TriangleDown
                            },
                            16.,
                            ink,
                        ))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if let Some(doc) = this.document.as_ref().and_then(|d| d.upgrade())
                                {
                                    doc.update(cx, |w, cx| {
                                        w.toggle_stack(
                                            moss_project_model::TrackId::from_raw(track),
                                            true,
                                            e.modifiers.alt,
                                            cx,
                                        )
                                    });
                                }
                            }),
                        ),
                )
            })
            .children(match d.kind {
                StripKind::Instrument => Some(icon(Icon::Keys, 14.0, theme::text_dim())),
                StripKind::Audio => Some(icon(Icon::Wave, 14.0, theme::text_dim())),
                StripKind::Bus | StripKind::Output | StripKind::Folder => None,
            })
            .child(div().min_w_0().truncate().child(d.name.clone()));
        div()
            .flex_none()
            .h(px(FOOT))
            .flex()
            .flex_col()
            .child(div().h(px(26.)).pl(px(7.)).flex().items_center().child(
                match self.field(Field::Volume) {
                    Some(field) => div().w(px(55.)).child(field).into_any_element(),
                    None => volume.into_any_element(),
                },
            ))
            .child(self.switches(cx))
            .child(match self.field(Field::Name) {
                Some(field) => field.into_any_element(),
                None => label.into_any_element(),
            })
            .child(div().mt_auto().h(px(4.)).bg(match d.silence {
                Some(_) => theme::text_dim(),
                None => d.color,
            }))
    }

    fn add_to_selected(&self, event: &StripEvent, cx: &mut Context<Self>) -> bool {
        let StripEvent::AddPlugin {
            track,
            choice,
            position,
        } = event
        else {
            return false;
        };
        let Some(doc) = self.document.as_ref().and_then(|d| d.upgrade()) else {
            return false;
        };
        let track = moss_project_model::TrackId::from_raw(*track);
        let mut ids = doc.read(cx).session().selected_strips(track);
        if ids.len() < 2 || choice.instrument {
            return false;
        }
        ids.sort_by_key(|&id| id != track);
        let index = Some(*position);
        let slots = if let Some(effect) = choice.built_in {
            doc.update(cx, |w, cx| {
                w.change(cx, |s| s.insert_builtin_effects(&ids, effect, index))
            })
        } else if let Some(fx) = choice.midi {
            doc.update(cx, |w, cx| {
                w.change(cx, |s| {
                    s.insert_effects(&ids, moss_project_model::Device::MidiFx(fx), index)
                })
            })
        } else {
            let Some(library) = crate::settings::plugins_tab::library(cx) else {
                return false;
            };
            let Ok(plugin) = choice.key.parse::<moss_plugin_host::PluginId>() else {
                return false;
            };
            let Some(info) = library.read(cx).find(plugin).filter(|p| !p.is_instrument()) else {
                return false;
            };
            let device = moss_project_session::SystemPlugins::describe(info);
            let slots = doc.update(cx, |w, cx| {
                w.change(cx, |s| s.insert_effects(&ids, device, index))
            });
            if slots.is_some()
                && let Err(error) = library.update(cx, |lib, cx| {
                    cx.notify();
                    lib.used(plugin)
                })
            {
                doc.update(cx, |w, cx| {
                    w.complain(
                        n!(
                            "Could not save the recent plug-ins list. {error}",
                            error = error
                        ),
                        cx,
                    )
                });
            }
            slots
        };
        if let Some(slot) = slots.and_then(|slots| slots.first().copied()) {
            cx.emit(StripEvent::OpenPlugin { slot: slot.raw() });
        }
        true
    }

    fn show_menu(
        &mut self,
        target: Target,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = cx.new(|cx| PluginMenu::new(target, self.catalog.clone(), window, cx));
        cx.subscribe(&menu, |this, _, event: &Dismiss, cx| {
            this.menu = None;
            if let Some(event) = &event.0
                && !this.add_to_selected(event, cx)
            {
                cx.emit(event.clone());
            }
            cx.notify();
        })
        .detach();
        self.menu = Some((at, menu));
        cx.notify();
    }

    fn slot(
        &self,
        track: u128,
        instrument: bool,
        midi: bool,
        position: usize,
        data: Option<&SlotData>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let target = Target {
            midi,
            track,
            instrument,
            position,
            slot: data.cloned(),
        };
        let empty = if midi {
            n!("MIDI FX")
        } else if instrument {
            n!("Instrument")
        } else {
            n!("Audio FX")
        };
        let id = data.map_or_else(|| empty.0.to_owned(), |s| format!("slot-{}", s.id));
        let mut row = div()
            .id(id.clone())
            .debug_selector(|| id)
            .group("slot")
            .relative()
            .flex_none()
            .w_full()
            .h(px(19.))
            .rounded(px(5.))
            .flex()
            .items_center()
            .text_size(px(11.))
            .line_height(px(18.))
            .cursor_pointer();
        let menu = target.clone();
        let open_menu = cx.listener(move |this, e: &MouseDownEvent, w, cx| {
            if widgets::wants_menu(e) {
                cx.stop_propagation();
                this.show_menu(menu.clone(), e.position, w, cx);
            }
        });
        row = row.on_any_mouse_down(open_menu);
        let count = if midi {
            self.data.slots.iter().filter(|s| s.midi).count()
        } else {
            self.data.effects().count()
        };
        if !instrument || data.is_none() {
            row = row
                .drag_over::<Moving>(move |style, moving, _, _| {
                    if moving.midi == midi && moving.allows(track, instrument, count) {
                        style.border_t_2().border_color(theme::accent())
                    } else {
                        style
                    }
                })
                .on_drop(cx.listener(move |_, moving: &Moving, _, cx| {
                    if moving.midi == midi && moving.allows(track, instrument, count) {
                        let position = position.min(if moving.track == track {
                            count.saturating_sub(1)
                        } else {
                            count
                        });
                        if moving.track != track || moving.position != position {
                            cx.emit(StripEvent::MovePlugin {
                                slot: moving.slot,
                                track,
                                position,
                            });
                        }
                    }
                }));
        }
        let label = data.map_or_else(|| empty.look_up().to_owned(), SlotData::label);
        row = widgets::findable(
            row,
            if midi && data.is_some() {
                "midi-fx-slot"
            } else if midi {
                "midi-fx-add"
            } else if instrument {
                "instrument-slot"
            } else {
                "effect-slot"
            },
            label,
        );
        let Some(slot) = data else {
            return row
                .bg(theme::lcd())
                .text_color(theme::text_dim())
                .justify_center()
                .hover(|d| d.bg(theme::control_hover()).text_color(theme::text()))
                .on_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                    this.show_menu(target.clone(), e.position(), w, cx)
                }))
                .child(empty.look_up());
        };
        Self::filled_slot(row, slot, target, cx)
    }

    fn filled_slot(
        mut row: Stateful<Div>,
        slot: &SlotData,
        target: Target,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let locked = slot.locked_by.is_some();
        let color = slot.color();
        let tip = slot.tip();
        let label = slot.label();
        let instrument = target.instrument;
        let slot_id = slot.id;
        let bypassed = slot.bypassed;
        let can_bypass =
            slot.state != SlotState::NeedsUpdate && (!locked || !(instrument || slot.midi));
        // A frozen one says that it does not open, and offers to unfreeze its track.
        let can_open = !locked
            && matches!(
                slot.state,
                SlotState::Ready | SlotState::Late | SlotState::Frozen
            );
        let bypass = move |cx: &mut Context<Self>| {
            cx.emit(StripEvent::BypassPlugin {
                slot: slot_id,
                bypassed: !bypassed,
            })
        };
        row = row
            .bg(color)
            .when(slot.window_open, |d| {
                d.border_1().border_color(theme::text())
            })
            .when(slot.is_off(), |d| d.text_color(theme::text_dim()))
            .tooltip(widgets::tip(tip))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .px_1()
                    .text_center()
                    .truncate()
                    .when(can_bypass, |d| d.group_hover("slot", |d| d.opacity(0.)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .when(locked, |d| d.child(icon(Icon::Lock, 11.0, theme::text())))
                    .child(div().min_w_0().truncate().child(label)),
            );
        if !can_bypass {
            if locked && slot.state == SlotState::NeedsUpdate {
                return row;
            }
            return row.on_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                this.show_menu(target.clone(), e.position(), w, cx);
            }));
        }
        let menu = target.clone();
        let part = |id: &'static str, shape: Icon| {
            div()
                .id(id)
                .w(px(20.))
                .flex_none()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(color)
                .opacity(0.)
                .group_hover("slot", |d| d.opacity(1.))
                .hover(|d| d.bg(theme::lcd()))
                .rounded(px(5.))
                .child(icon(shape, 11.0, theme::text()))
        };
        let mut center = div()
            .id("editor")
            .flex_1()
            .min_w_0()
            .h_full()
            .text_center()
            .truncate()
            .opacity(0.)
            .group_hover("slot", |d| d.opacity(1.))
            .child(if locked {
                slot.label()
            } else {
                slot.name.clone()
            })
            .on_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                if e.modifiers().alt {
                    bypass(cx);
                } else if can_open {
                    cx.emit(StripEvent::OpenPlugin { slot: slot_id });
                } else if locked {
                    this.show_menu(menu.clone(), e.position(), w, cx);
                }
            }));
        if !locked {
            let moving = Moving {
                midi: slot.midi,
                track: target.track,
                slot: slot_id,
                instrument,
                position: target.position,
                name: slot.name.clone(),
            };
            center = center.on_drag(moving, |moving, _, _, cx| {
                cx.new(|_| widgets::Tip(moving.name.clone()))
            });
        }
        row.child(part("power", Icon::Power).on_click(cx.listener(move |_, _, _, cx| bypass(cx))))
            .child(center)
            .child(part("change", Icon::Chevron).on_click(cx.listener(
                move |this, e: &ClickEvent, w, cx| {
                    if e.modifiers().alt {
                        bypass(cx);
                    } else {
                        this.show_menu(target.clone(), e.position(), w, cx);
                    }
                },
            )))
    }

    fn inserts(&self, cx: &Context<Self>) -> Stateful<Div> {
        let d = &self.data;
        let track = d.track;
        let mut rack = div()
            .flex_none()
            .h(px(self.rows.height()))
            .flex()
            .flex_col()
            .px(px(7.))
            .pt(px(7.))
            .gap(px(2.));
        if self.rows.midi > 0 {
            let mut section = div()
                .flex_none()
                .h(px(ROW * self.rows.midi as f32 - 2.))
                .justify_end()
                .flex()
                .flex_col()
                .gap(px(2.));
            if d.kind == StripKind::Instrument {
                let slots = d
                    .slots
                    .iter()
                    .filter(|s| s.midi)
                    .map(Some)
                    .chain([None])
                    .take(MAX_FX);
                section = section.children(
                    slots
                        .enumerate()
                        .map(|(i, s)| self.slot(track, false, true, i, s, cx)),
                );
            }
            rack = rack.child(section);
        }
        rack = match d.kind {
            StripKind::Instrument => {
                let instrument = d.slots.iter().find(|s| s.instrument);
                let slot = self.slot(track, true, false, 0, instrument, cx);
                if let Some(info) = instrument.filter(|s| s.outputs > 1) {
                    let button = |add: bool| {
                        let enabled = if add {
                            info.connected + 1 < info.outputs
                        } else {
                            info.connected > 0
                        };
                        let (id, label, tip) = if add {
                            ("add-output-bus", "+", t!("Add Instrument Output"))
                        } else {
                            (
                                "remove-output-bus",
                                "−",
                                t!("Remove Last Instrument Output"),
                            )
                        };
                        widgets::findable(
                            div().relative().debug_selector(|| id.into()).id(id),
                            id,
                            tip,
                        )
                        .flex_none()
                        .w(px(17.))
                        .h(px(19.))
                        .rounded(px(4.))
                        .bg(theme::lcd())
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(14.))
                        .child(label)
                        .tooltip(widgets::tip(tip))
                        .when(!enabled, |d| d.text_color(theme::text_dim()))
                        .when(enabled, |d| {
                            d.cursor_pointer()
                                .hover(|d| d.bg(theme::control_hover()))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(StripEvent::InstrumentOutput { track, add });
                                }))
                        })
                    };
                    rack.child(
                        div()
                            .flex()
                            .gap(px(1.))
                            .child(div().flex_1().min_w_0().child(slot))
                            .child(button(false))
                            .child(button(true)),
                    )
                } else {
                    rack.child(slot)
                }
            }
            StripKind::Audio => rack.child(input_slot(track, d.input.unwrap_or_default(), cx)),
            StripKind::Folder => rack,
            StripKind::Bus => rack.child(strip_caption(t!("Bus"))),
            StripKind::Output => rack.child(strip_caption(t!("Stereo Out"))),
        };
        let effects = d.effects().map(Some).chain([None]).take(MAX_FX);
        rack = rack.child(
            div()
                .flex_none()
                .h(px(ROW * self.rows.effects as f32 - 2.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(
                    effects
                        .enumerate()
                        .map(|(i, slot)| self.slot(track, false, false, i, slot, cx)),
                ),
        );
        if d.kind != StripKind::Output {
            let empty = menu_slot("new-send", t!("Sends"), cx, move |at, _| {
                StripEvent::OpenSends {
                    track,
                    send: None,
                    at,
                }
            })
            .h(px(14.))
            .line_height(px(14.))
            .bg(theme::lcd())
            .text_color(theme::text_dim());
            rack = rack
                .children(d.sends.iter().map(|send| self.send(send, cx)))
                .child(empty);
        }
        let scroll = self.scroll.clone();
        self.rows
            .space()
            .id("rack")
            .debug_selector(|| "rack".into())
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.scroll)
            .on_scroll(move |event, window, cx| {
                let delta = event.delta.pixel_delta(window.line_height());
                let end = scroll.max_offset().y;
                if end <= px(0.) || delta.y == px(0.) {
                    return;
                }
                // A wheel event invalidates just one strip. The other cached
                // racks share its offset and need to be painted too.
                window.refresh();
                // A short mixer scrolls as well. It waits until the rack is at its end.
                let before = scroll.offset().y - delta.y;
                let has_moved = if delta.y < px(0.) {
                    before > -end
                } else {
                    before < px(0.)
                };
                if has_moved && delta.y.abs() >= delta.x.abs() {
                    cx.stop_propagation();
                }
            })
            .child(rack)
    }

    fn send(&self, send: &SendData, cx: &Context<Self>) -> Stateful<Div> {
        let track = self.data.track;
        let id = send.id;
        let field = Field::Send(id);
        let row = div()
            .id(format!("send-{id}"))
            .debug_selector(|| format!("send-{id}"))
            .flex_none()
            .h(px(19.))
            .flex()
            .items_center()
            .gap(px(2.));
        if let Some(editor) = self.field(field) {
            return row.child(editor);
        }
        let held = self.drag.get().is_some_and(|d| d.field == field);
        let bypassed = send.bypassed;
        let name = menu_slot("send-slot", &send.to, cx, move |at, alt| {
            if alt {
                StripEvent::BypassSend {
                    send: id,
                    bypassed: !bypassed,
                }
            } else {
                StripEvent::OpenSends {
                    track,
                    send: Some(id),
                    at,
                }
            }
        })
        .flex_1()
        .min_w_0()
        .bg(theme::card())
        .when(bypassed, |d| d.text_color(theme::text_dim()))
        .tooltip(widgets::tip(format!(
            "{} · {} dB",
            send.to,
            db_text(send.level_db)
        )));
        let level = fraction(send.level_db);
        let color = send.color();
        let knob = div()
            .id("send-level")
            .debug_selector(|| "send-level".into())
            .relative()
            .flex_none()
            .w(px(22.))
            .h_full()
            .cursor_row_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e, w, cx| this.press(field, e, 150., w, cx)),
            )
            .on_scroll(cx.listener(move |this, e, _, cx| this.wheel(field, e, cx)))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        paint_send(bounds.center(), level, color, window);
                    },
                )
                .size_full(),
            );
        row.child(name.when(held, |d| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(5.))
                    .bg(theme::lcd())
                    .text_color(color)
                    .text_center()
                    .child(format!("{} dB", db_text(send.level_db))),
            )
        }))
        .child(widgets::findable(knob, "send-level", send.to.clone()))
    }

    fn routing(&self, cx: &Context<Self>) -> Div {
        let d = &self.data;
        let track = d.track;
        let mut rows = div()
            .flex_none()
            .h(px(ROUTING))
            .px(px(7.))
            .flex()
            .flex_col()
            .gap(px(2.));
        if !matches!(d.kind, StripKind::Output | StripKind::Folder) {
            let output = d.output.as_deref().unwrap_or(t!("Stereo Out"));
            rows = rows.child(
                menu_slot("output-slot", output, cx, move |at, _| {
                    StripEvent::OpenOutputs { track, at }
                })
                .tooltip(widgets::tip(output.to_owned())),
            );
        }
        let group = &self.group;
        let label = group.label();
        let slot = widgets::findable(
            div()
                .id("group-slot")
                .debug_selector(|| "group-slot".into()),
            "group-slot",
            label.clone(),
        )
        .relative()
        .flex_none()
        .h(px(19.))
        .px_1()
        .flex()
        .gap_1()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .bg(theme::lcd())
        .text_size(px(11.))
        .text_color(if group.active && !group.colours.is_empty() {
            theme::text()
        } else {
            theme::text_dim()
        })
        .hover(|s| s.bg(theme::lit()))
        .cursor_pointer()
        .tooltip(widgets::tip(group.tip()))
        .children(
            group
                .colours
                .iter()
                .take(3)
                .map(|&c| div().flex_none().size(px(7.)).rounded_full().bg(rgb(c))),
        )
        .child(div().min_w_0().truncate().child(label))
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            let Some(doc) = this.document.as_ref().and_then(|d| d.upgrade()) else {
                return;
            };
            let menu = cx.new(|cx| crate::mixer::GroupPanel::new(doc, track, window, cx));
            cx.observe(&menu, |_, _, cx| cx.notify()).detach();
            cx.subscribe(&menu, |this, _, _: &gpui::DismissEvent, cx| {
                this.group_menu = None;
                cx.notify();
            })
            .detach();
            this.group_menu = Some((event.position(), menu));
            cx.notify();
        }));
        rows = rows.child(slot);
        let (label, color) = d.automation.label();
        rows.child(
            menu_slot("automation-slot", label, cx, move |at, _| {
                StripEvent::OpenAutomation { track, at }
            })
            .mt_auto()
            .mb(px(2.))
            .bg(theme::lcd())
            .text_color(color),
        )
    }
}

impl AutomationData {
    fn label(self) -> (&'static str, Hsla) {
        crate::timeline::track_header::mode(self.mode, self.is_ignored, self.has_curves)
    }
}

impl SendData {
    fn color(&self) -> Hsla {
        if self.bypassed {
            theme::text_dim()
        } else if self.tap == Tap::PostPan {
            theme::accent()
        } else {
            theme::mute()
        }
    }
}

fn paint_send(center: Point<Pixels>, level: f32, color: Hsla, window: &mut Window) {
    let at = |level: f32, radius: f32| {
        let angle = (level * 2. - 1.) * 2.35;
        center + point(px(radius * angle.sin()), px(-radius * angle.cos()))
    };
    let face = Bounds::centered_at(center, size(px(12.), px(12.)));
    window.paint_quad(fill(face, theme::lit()).corner_radii(px(6.)));
    for (end, color) in [(1., theme::lcd()), (level, color)] {
        if end > 0. {
            let mut arc = gpui::PathBuilder::stroke(px(2.));
            arc.move_to(at(0., 8.));
            arc.arc_to(
                point(px(8.), px(8.)),
                px(0.),
                end * 4.7 > std::f32::consts::PI,
                true,
                at(end, 8.),
            );
            if let Ok(path) = arc.build() {
                window.paint_path(path, color);
            }
        }
    }
    let dot = Bounds::centered_at(at(level, 4.), size(px(2.), px(2.)));
    window.paint_quad(fill(dot, theme::text()).corner_radii(px(1.)));
}

fn menu_slot(
    id: &'static str,
    label: &str,
    cx: &Context<Controls>,
    action: impl Fn(Point<Pixels>, bool) -> StripEvent + Copy + 'static,
) -> Stateful<Div> {
    // A click reports the pointer, which can be anywhere inside the row.
    let corner = Rc::new(Cell::new(Point::default()));
    let bounds = corner.clone();
    let menu = corner.clone();
    let slot = div()
        .id(id)
        .debug_selector(|| id.into())
        .relative()
        .flex_none()
        .h(px(19.))
        .px_1()
        .rounded(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(11.))
        .line_height(px(18.))
        .cursor_pointer()
        .bg(theme::control_hover())
        .hover(|d| d.bg(theme::lit()))
        .child(
            canvas(move |b, _, _| bounds.set(b.bottom_left()), |_, _, _, _| ())
                .absolute()
                .inset_0(),
        )
        .on_any_mouse_down(cx.listener(move |_, event: &MouseDownEvent, _, cx| {
            if widgets::wants_menu(event) {
                cx.stop_propagation();
                cx.emit(action(menu.get(), false));
            }
        }))
        .on_click(cx.listener(move |_, event: &ClickEvent, _, cx| {
            if widgets::is_primary_click(event.modifiers()) {
                cx.emit(action(corner.get(), event.modifiers().alt));
            }
        }));
    widgets::findable(slot, id, label.to_owned())
        .child(div().min_w_0().truncate().child(label.to_owned()))
}

/// Where the sound of an audio track comes from. The others in a shared project have
/// their own devices, so everybody chooses for themselves.
fn input_slot(track: u128, input: InputChannels, cx: &Context<Controls>) -> Stateful<Div> {
    menu_slot("input-slot", &input_name(input), cx, move |at, _| {
        StripEvent::OpenInputs { track, at }
    })
    .gap(px(4.))
    .tooltip(widgets::tip(t!("What this track records from")))
    .child(icon(Icon::Chevron, 9.0, theme::text_dim()))
}

fn strip_caption(text: &'static str) -> Div {
    div()
        .h(px(19.))
        .text_size(px(11.))
        .line_height(px(19.))
        .text_center()
        .text_color(theme::text_dim())
        .child(text)
}

impl SlotData {
    /// It does nothing at the moment.
    fn is_off(&self) -> bool {
        self.bypassed || self.state == SlotState::Frozen
    }

    fn color(&self) -> Hsla {
        if matches!(self.state, SlotState::Crashed(_)) {
            rgb(0xb0403a).into()
        } else if matches!(self.state, SlotState::Missing(_) | SlotState::NeedsUpdate)
            && !self.bypassed
        {
            rgb(0x685337).into()
        } else if self.locked_by.is_some() {
            theme::control_hover()
        } else if self.is_off() {
            theme::lcd()
        } else if self.midi {
            rgb(0x5460a1).into()
        } else if self.instrument {
            rgb(0x2c6e58).into()
        } else {
            rgb(0x35628f).into()
        }
    }

    fn label(&self) -> String {
        let name = &match &self.locked_by {
            Some(owner) => format!("{owner} · {}", self.name),
            None => self.name.clone(),
        };
        match self.state {
            SlotState::NeedsUpdate => t!("Update Moss · {name}", name),
            SlotState::Loading | SlotState::Searching => format!("… {name}"),
            SlotState::Crashed(_) => format!("! {name}"),
            SlotState::Missing(_) => format!("? {name}"),
            SlotState::Late => t!("Late · {name}", name),
            SlotState::Ready | SlotState::Frozen => name.clone(),
        }
    }

    fn tip(&self) -> String {
        let state = match &self.state {
            SlotState::Crashed(reason) => Some(reason.clone()),
            SlotState::Missing(reason) => Some(t!("Missing. {reason}", reason)),
            SlotState::NeedsUpdate => Some(t!("Needs a newer Moss").into()),
            SlotState::Loading => Some(t!("Loading…").into()),
            SlotState::Searching => Some(t!("Moss is still looking for plug-ins.").into()),
            SlotState::Late => Some(t!("Late audio blocks").into()),
            SlotState::Frozen => Some(t!("Frozen").into()),
            SlotState::Ready => None,
        };
        let parts = [
            Some(self.name.clone()),
            (self.locked_by.as_ref()).map(|who| t!("Locked by {who}", who)),
            self.bypassed.then(|| t!("Bypassed").into()),
            state,
        ];
        parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
    }
}

struct Moving {
    midi: bool,
    track: u128,
    slot: u128,
    instrument: bool,
    position: usize,
    name: String,
}

impl Moving {
    fn allows(&self, track: u128, instrument: bool, count: usize) -> bool {
        self.instrument == instrument && (instrument || self.track == track || count < MAX_FX)
    }
}

impl Render for Controls {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.document.is_none()
            && let Some(Some(shell)) = window.root::<crate::project_window::ProjectWindow>()
        {
            let doc = shell.read(cx).document.clone();
            self.document = Some(doc.downgrade());
            cx.observe(&doc, |this, doc, cx| {
                let w = doc.read(cx);
                if !w.is_closed() {
                    let next = crate::mixer::GroupSlot::read(w, this.data.track);
                    if next != this.group {
                        this.group = next;
                        cx.notify();
                    }
                }
            })
            .detach();
        }
        if let Some(doc) = self.document.as_ref().and_then(|d| d.upgrade())
            && !doc.read(cx).is_closed()
        {
            self.group = crate::mixer::GroupSlot::read(doc.read(cx), self.data.track);
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .text_size(px(12.))
            .text_color(theme::text())
            .border_r_1()
            .border_color(theme::border())
            .bg(if self.data.selected {
                theme::control()
            } else if self.group.selected == Some(true) {
                theme::also_selected()
            } else {
                theme::panel()
            })
            .on_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                if widgets::wants_menu(event) {
                    let (track, at) = (this.data.track, event.position);
                    if let Some(doc) = this.document.as_ref().and_then(|d| d.upgrade()) {
                        doc.update(cx, |w, cx| {
                            w.select_for_menu(moss_project_model::TrackId::from_raw(track), cx)
                        });
                    }
                    cx.emit(StripEvent::OpenMenu { track, at });
                }
            }))
            .when_else(
                self.data.kind == StripKind::Folder,
                |d| d.child(self.rows.space()),
                |d| d.child(self.inserts(cx)),
            )
            .child(self.routing(cx))
            .when_else(
                self.data.kind == StripKind::Folder,
                |d| d.child(div().flex_none().h(px(PAN_HEIGHT))),
                |d| d.child(self.pan(cx)),
            )
            .child(self.fader(cx))
            .child(self.footer(cx))
            // The release can arrive in the same frame as the press.
            .child({
                let drag = self.drag.clone();
                let view = cx.weak_entity();
                widgets::pointer_tracker(move |position, window, cx| {
                    if drag.get().is_some() {
                        let _ = view.update(cx, |this, cx| {
                            this.drag(position, window.modifiers().shift, cx)
                        });
                    }
                })
            })
            .when_some(self.group_menu.clone(), |d, (at, menu)| {
                let at = if menu.read(cx).settings_open() {
                    let size = window.viewport_size();
                    point((size.width - px(610.)) / 2., (size.height - px(396.)) / 2.)
                } else {
                    at
                };
                d.child(widgets::popup_at(at, menu.clone(), move |_, w, cx| {
                    menu.update(cx, |menu, cx| menu.dismiss(w, cx));
                }))
            })
            .when_some(self.menu.clone(), |d, (at, menu)| {
                d.child(widgets::popup_at(at, menu.clone(), move |_, w, cx| {
                    menu.update(cx, |menu, cx| menu.dismiss(None, w, cx));
                }))
            })
    }
}

#[derive(Clone, Copy)]
struct Bar {
    level: f32,
    peak: f32,
    held_until: Instant,
}

impl Bar {
    fn update(&mut self, amplitude: f32, last: Instant, now: Instant) -> bool {
        let (level, peak) = (self.level, self.peak);
        let target = fraction(20. * amplitude.max(0.).log10());
        let fall = |start| now.saturating_duration_since(start).as_secs_f32() * 0.8;
        self.level = target.max(level - fall(last));
        if target >= peak {
            self.held_until = now + Duration::from_secs(1);
        }
        self.peak = self.level.max(peak - fall(last.max(self.held_until)));
        self.level != level || self.peak != peak
    }
}

struct Meter {
    visible: Rc<Cell<bool>>,
    track: u128,
    bars: [Bar; 2],
    peak_db: f32,
    last: Instant,
}

impl Meter {
    fn new(data: &StripData) -> Self {
        let last = Instant::now();
        let bars = data.levels.map(|amplitude| {
            let mut bar = Bar {
                level: 0.,
                peak: 0.,
                held_until: last,
            };
            bar.update(amplitude, last, last);
            bar
        });
        Self {
            visible: Rc::new(Cell::new(true)),
            track: data.track,
            bars,
            peak_db: data.peak_db,
            last,
        }
    }

    fn update(&mut self, levels: [f32; 2], peak_db: f32, now: Instant, cx: &mut Context<Self>) {
        let mut changed = self.peak_db != peak_db;
        self.peak_db = peak_db;
        for (bar, level) in self.bars.iter_mut().zip(levels) {
            changed |= bar.update(level, self.last, now);
        }
        self.last = now;
        // Keep history even off screen. Scrolling changes the bounds or clip
        // mask, so GPUI will repaint the cached meter when it comes into view.
        if changed && self.visible.get() {
            cx.notify();
        }
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        for bar in &mut self.bars {
            bar.peak = bar.level;
        }
        self.peak_db = f32::NEG_INFINITY;
        cx.emit(StripEvent::ResetPeak { track: self.track });
        cx.notify();
    }
}

fn meter_color(level: f32) -> Hsla {
    if level >= fraction(0.) {
        theme::alarm()
    } else if level >= fraction(-6.) {
        theme::cycle()
    } else {
        theme::accent()
    }
}

impl Render for Meter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bars = self.bars;
        let visible = self.visible.clone();
        let drawing = canvas(
            move |bounds, window, _| {
                let mask = window.content_mask().bounds;
                visible.set(bounds.left() < mask.right() && bounds.right() > mask.left());
            },
            move |bounds, _, window, _| {
                let y = |v| bounds.bottom() - bounds.size.height * v;
                for (i, bar) in bars.into_iter().enumerate() {
                    let x = bounds.center().x + px(4. + i as f32 * 9.);
                    let rect = |top, bottom| Bounds::new(point(x, top), size(px(7.), bottom - top));
                    let well = fill(rect(bounds.top(), bounds.bottom()), theme::lcd());
                    window.paint_quad(well.corner_radii(px(2.)));
                    let mut start = 0.;
                    for end in [fraction(-6.), fraction(0.), 1.] {
                        if bar.level > start {
                            window.paint_quad(fill(
                                rect(y(end.min(bar.level)), y(start)),
                                meter_color(start),
                            ));
                        }
                        start = end;
                    }
                    if bar.peak > 0. {
                        window.paint_quad(fill(
                            rect(y(bar.peak) - px(1.), y(bar.peak) + px(1.)),
                            meter_color(bar.peak),
                        ));
                    }
                }
            },
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .text_size(px(12.))
            .text_color(theme::text())
            .child(div().flex_1().py(px(CAP)).child(drawing.size_full()))
            .child(
                div().h(px(26.)).flex().items_center().child(
                    div()
                        .id("peak")
                        .debug_selector(|| "peak".into())
                        .w_full()
                        .h(px(22.))
                        .rounded(px(5.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .bg(if self.peak_db > 0. {
                            rgb(0xb53e40).into()
                        } else {
                            theme::lcd()
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.reset(cx)))
                        .child(db_text(self.peak_db)),
                ),
            )
    }
}

fn record_tip() -> String {
    t!(
        "Record Enable ({key}) · {alt}-click to disarm other tracks",
        key = Command::of::<ArmTrack>().key_hint(),
        alt = held(Modifiers::alt())
    )
}

fn monitor_tip() -> String {
    t!(
        "Input Monitoring ({key})",
        key = Command::of::<MonitorTrack>().key_hint()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mixer::examples::{catalog, strip};
    use gpui::{Modifiers, ScrollDelta, TestAppContext, VisualTestContext};

    #[test]
    #[cfg(target_os = "macos")]
    fn track_switch_tips_name_the_mac_keys() {
        assert_eq!(
            record_tip(),
            "Record Enable (⌃R) · ⌥-click to disarm other tracks"
        );
        assert_eq!(monitor_tip(), "Input Monitoring (⌃I)");
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn track_switch_tips_name_the_pc_keys() {
        assert_eq!(
            record_tip(),
            "Record Enable (Ctrl+Shift+R) · Alt-click to disarm other tracks"
        );
        assert_eq!(monitor_tip(), "Input Monitoring (Shift+I)");
    }

    #[test]
    fn a_level_beside_zero_has_no_sign() {
        let texts = [-0.04, 0.04, -0.06, 1.5, f32::NEG_INFINITY].map(db_text);
        assert_eq!(texts, ["0.0", "0.0", "-0.1", "+1.5", "−∞"]);
    }

    #[test]
    fn fader_scale_and_pan_endpoints() {
        assert_eq!(decibels(0.), f32::NEG_INFINITY);
        assert!(fraction(-20.) < 0.5);
        assert_eq!(fraction(f32::NEG_INFINITY), 0.);
        for db in [-80., -40., -20., -6.5, 0., 6.] {
            assert!((decibels(fraction(db)) - db).abs() < 0.0001);
        }
        assert_eq!(
            [pan_number(-1.), pan_number(0.), pan_number(1.)],
            [-64, 0, 63]
        );
    }

    #[test]
    fn meter_holds_for_a_second_then_releases_even_at_irregular_intervals() {
        let start = Instant::now();
        let mut bar = Bar {
            level: 0.,
            peak: 0.,
            held_until: start,
        };
        assert!(bar.update(1., start, start));
        let at = |ms| start + Duration::from_millis(ms);
        assert!(bar.update(0., start, at(900)));
        assert!(bar.level > 0. && bar.level < bar.peak);
        assert_eq!(bar.peak, fraction(0.));
        bar.update(0., at(900), at(1050));
        assert!((fraction(0.) - bar.peak - 0.04).abs() < 0.0001);
        bar.update(0., at(1050), at(3000));
        assert_eq!((bar.peak, bar.level), (0., 0.));
        assert!(!bar.update(0., at(3000), at(3100)));
        assert_eq!(meter_color(fraction(0.)), theme::alarm());
        assert_eq!(meter_color(fraction(-6.)), theme::cycle());
        assert_ne!(meter_color(fraction(-6.1)), theme::cycle());
    }

    fn setup(cx: &mut TestAppContext, i: usize) -> (Entity<ChannelStrip>, &mut VisualTestContext) {
        cx.update(crate::commands::bind_keys);
        let (view, cx) = cx.add_window_view(|_, cx| {
            let view = ChannelStrip::new(strip(i), cx);
            view.set_catalog(catalog(), cx);
            view
        });
        cx.simulate_resize(size(px(420.), px(530.)));
        (view, cx)
    }

    fn center(cx: &mut VisualTestContext, id: &'static str) -> Point<Pixels> {
        cx.debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"))
            .center()
    }

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        let p = center(cx, id);
        cx.simulate_click(p, Modifiers::default());
    }

    fn enter(cx: &mut VisualTestContext, id: &'static str, text: &str) {
        let position = center(cx, id);
        cx.simulate_event(MouseDownEvent {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
            click_count: 2,
            first_mouse: false,
        });
        cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::default());
        cx.simulate_input(text);
        cx.simulate_keystrokes("enter");
    }

    #[gpui::test]
    fn drag_previews_and_a_single_commit_outside_the_strip(cx: &mut TestAppContext) {
        let (strip, cx) = setup(cx, 0);
        let mut events = cx.events(&strip);
        let start = center(cx, "fader");
        let none = Modifiers::default();
        cx.simulate_mouse_down(start, MouseButton::Left, none);
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::SetVolume {
                track: 0,
                db: -6.5,
                finished: false
            }
        );
        let to = start + point(px(190.), px(-20.));
        cx.simulate_mouse_move(
            to,
            MouseButton::Left,
            Modifiers {
                shift: true,
                ..none
            },
        );
        let StripEvent::SetVolume {
            db: fine,
            finished: false,
            ..
        } = events.try_recv().unwrap()
        else {
            panic!()
        };
        assert!(fine > -6.5 && fine < -6.);
        let end = to - point(px(0.), px(20.));
        cx.simulate_mouse_move(end, MouseButton::Left, none);
        let StripEvent::SetVolume {
            db,
            finished: false,
            ..
        } = events.try_recv().unwrap()
        else {
            panic!()
        };
        assert!(db > fine + 1.);
        cx.simulate_mouse_up(end, MouseButton::Left, none);
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::SetVolume {
                track: 0,
                db,
                finished: true
            }
        );
        cx.simulate_mouse_move(start, None, none);
        assert!(events.try_recv().is_err());
        cx.simulate_click(start, Modifiers { alt: true, ..none });
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::SetVolume {
                track: 0,
                db: 0.,
                finished: true
            }
        );
        cx.simulate_event(ScrollEvent {
            position: start,
            delta: ScrollDelta::Lines(point(0., -1.)),
            ..Default::default()
        });
        assert!(
            matches!(events.try_recv(),Ok(StripEvent::SetVolume{db,finished:true,..}) if db<0.)
        );
    }

    #[gpui::test]
    fn holding_still_overrides_only_the_held_control(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx, 1);
        let mut events = cx.events(&view);
        for (id, field) in [
            ("fader", Field::Volume),
            ("pan", Field::Pan),
            ("send-level", Field::Send(101)),
        ] {
            let mut initial = strip(1);
            initial.sends.truncate(1);
            view.update(cx, |v, cx| v.set_data(initial.clone(), cx));
            cx.run_until_parked();
            let at = center(cx, id);
            let none = Modifiers::default();
            let event = |finished| match field {
                Field::Volume => StripEvent::SetVolume {
                    track: 1,
                    db: -1.,
                    finished,
                },
                Field::Pan => StripEvent::SetPan {
                    track: 1,
                    pan: 0.,
                    finished,
                },
                _ => StripEvent::SetSendLevel {
                    send: 101,
                    db: -12.,
                    finished,
                },
            };
            cx.simulate_mouse_down(at, MouseButton::Left, none);
            assert_eq!(events.try_recv().unwrap(), event(false));
            let positions = |cx: &VisualTestContext| {
                cx.read(|cx| view.read(cx).controls.read(cx).data.positions())
            };
            let mut next = Positions {
                volume_db: -20.,
                pan: 1.,
                silence: Some(Silence::Muted),
                sends: vec![-30.],
            };
            view.update(cx, |v, cx| v.follow(&next, cx));
            let mut expected = next.clone();
            match field {
                Field::Volume => expected.volume_db = -1.,
                Field::Pan => expected.pan = 0.,
                _ => expected.sends[0] = -12.,
            }
            assert_eq!(positions(cx), expected);
            next.volume_db = 4.;
            next.pan = -1.;
            next.sends[0] = 0.;
            initial.set_positions(&next);
            view.update(cx, |v, cx| v.set_data(initial, cx));
            cx.simulate_mouse_up(at, MouseButton::Left, none);
            assert_eq!(events.try_recv().unwrap(), event(true));
            view.update(cx, |v, cx| v.follow(&next, cx));
            assert_eq!(positions(cx), next);
            assert!(events.try_recv().is_err());
        }
    }

    #[gpui::test]
    fn send_follows_a_fader_curve_and_keeps_its_identity(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx, 1);
        let mut events = cx.events(&view);
        let mut data = strip(1);
        data.sends.truncate(1);
        view.update(cx, |v, cx| v.set_data(data, cx));
        cx.run_until_parked();
        let from = center(cx, "send-level");
        let none = Modifiers::default();
        let level = |db, finished| StripEvent::SetSendLevel {
            send: 101,
            db,
            finished,
        };
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        assert_eq!(events.try_recv().unwrap(), level(-12., false));
        let fine = from - point(px(0.), px(15.));
        cx.simulate_mouse_move(
            fine,
            MouseButton::Left,
            Modifiers {
                shift: true,
                ..none
            },
        );
        let db = decibels(fraction(-12.) + 0.01);
        assert_eq!(events.try_recv().unwrap(), level(db, false));
        let mut reordered = strip(1);
        reordered.sends.reverse();
        view.update(cx, |v, cx| v.set_data(reordered, cx));
        cx.run_until_parked();
        cx.read(|cx| {
            let data = &view.read(cx).controls.read(cx).data;
            assert_eq!(data.positions().sends, [f32::NEG_INFINITY, db]);
        });
        let end = fine - point(px(30.), px(15.));
        cx.simulate_mouse_move(end, MouseButton::Left, none);
        let db = decibels(fraction(-12.) + 0.01 + 0.1);
        assert_eq!(events.try_recv().unwrap(), level(db, false));
        cx.simulate_mouse_up(end, MouseButton::Left, none);
        assert_eq!(events.try_recv().unwrap(), level(db, true));
        assert!(events.try_recv().is_err());
    }

    #[cfg(not(target_os = "macos"))]
    #[gpui::test]
    fn shift_wheel_turns_a_fader_in_finer_steps(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx, 1);
        let mut events = cx.events(&view);
        let mut data = strip(1);
        data.sends.truncate(1);
        view.update(cx, |v, cx| v.set_data(data, cx));
        cx.run_until_parked();
        let position = center(cx, "send-level");
        cx.simulate_event(ScrollEvent {
            position,
            modifiers: Modifiers::shift(),
            delta: ScrollDelta::Lines(point(1., 0.)),
            ..Default::default()
        });
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::SetSendLevel {
                send: 101,
                db: decibels(fraction(-12.) + 0.002),
                finished: true,
            }
        );
    }

    #[gpui::test]
    fn send_reset_wheel_and_typed_values_commit_once(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx, 1);
        let mut events = cx.events(&view);
        let mut data = strip(1);
        data.sends.truncate(1);
        view.update(cx, |v, cx| v.set_data(data, cx));
        cx.run_until_parked();
        let level = |db| StripEvent::SetSendLevel {
            send: 101,
            db,
            finished: true,
        };
        let position = center(cx, "send-level");
        cx.simulate_click(
            position,
            Modifiers {
                alt: true,
                ..Default::default()
            },
        );
        assert_eq!(events.try_recv().unwrap(), level(0.));
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Lines(point(0., -1.)),
            ..Default::default()
        });
        assert_eq!(
            events.try_recv().unwrap(),
            level(decibels(fraction(0.) - 0.02))
        );
        enter(cx, "send-level", "6.1");
        assert!(cx.debug_bounds("text-field").is_some());
        cx.simulate_keystrokes("escape");
        for (text, db) in [("-9.5", -9.5), ("-inf", f32::NEG_INFINITY)] {
            enter(cx, "send-level", text);
            assert_eq!(events.try_recv().unwrap(), level(db));
        }
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn release_before_the_next_frame_ends_the_hold(cx: &mut TestAppContext) {
        use gpui::{MouseUpEvent, PlatformInput};
        let (view, cx) = setup(cx, 0);
        let mut events = cx.events(&view);
        let position = center(cx, "fader");
        cx.update(|window, cx| {
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    position,
                    button: MouseButton::Left,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    position,
                    button: MouseButton::Left,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                }),
                cx,
            );
        });
        for finished in [false, true] {
            assert_eq!(
                events.try_recv().unwrap(),
                StripEvent::SetVolume {
                    track: 0,
                    db: -6.5,
                    finished
                }
            );
        }
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn double_click_closes_an_outstanding_press_before_typing(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx, 0);
        let mut events = cx.events(&view);
        let at = center(cx, "fader");
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        enter(cx, "fader", "-4");
        for (db, finished) in [(-6.5, false), (-6.5, true), (-4., true)] {
            assert_eq!(
                events.try_recv().unwrap(),
                StripEvent::SetVolume {
                    track: 0,
                    db,
                    finished
                }
            );
        }
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn text_values_validate_and_escape_does_not_commit(cx: &mut TestAppContext) {
        let (strip, cx) = setup(cx, 1);
        let mut events = cx.events(&strip);
        for (typed, db) in [("-6.5", -6.5), ("-inf", f32::NEG_INFINITY)] {
            enter(cx, "volume", typed);
            assert_eq!(
                events.try_recv().unwrap(),
                StripEvent::SetVolume {
                    track: 1,
                    db,
                    finished: true
                }
            );
        }
        for (id, typed) in [("volume", "6.01"), ("volume", "NaN"), ("pan", "64")] {
            enter(cx, id, typed);
            assert!(cx.debug_bounds("text-field").is_some());
            cx.simulate_keystrokes("escape");
            assert!(events.try_recv().is_err());
        }
        for (typed, pan) in [("-64", -1.), ("+63", 1.)] {
            enter(cx, "pan", typed);
            assert_eq!(
                events.try_recv().unwrap(),
                StripEvent::SetPan {
                    track: 1,
                    pan,
                    finished: true
                }
            );
        }
        enter(cx, "strip-name", "Vox");
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::Rename {
                track: 1,
                name: "Vox".into()
            }
        );
    }

    #[gpui::test]
    fn instrument_outputs_can_be_added_and_removed_from_the_strip(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx, 0);
        let mut data = strip(0);
        data.slots[0].outputs = 3;
        data.slots[0].connected = 1;
        let track = data.track;
        view.update(cx, |v, cx| v.set_data(data, cx));
        cx.run_until_parked();
        let mut events = cx.events(&view);
        for (id, add) in [("add-output-bus", true), ("remove-output-bus", false)] {
            click(cx, id);
            assert_eq!(
                events.try_recv().unwrap(),
                StripEvent::InstrumentOutput { track, add }
            );
        }
    }

    #[gpui::test]
    fn a_future_slot_explains_why_only_removal_is_available(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx, 0);
        let mut data = strip(0);
        let slot = &mut data.slots[2];
        slot.state = SlotState::NeedsUpdate;
        assert!(slot.label().contains("Update Moss"));
        assert!(slot.tip().contains("newer Moss"));
        view.update(cx, |v, cx| v.set_data(data, cx));
        cx.run_until_parked();
        let mut events = cx.events(&view);
        click(cx, "slot-3");
        assert!(cx.debug_bounds("menu-Bypass").is_none());
        assert!(cx.debug_bounds("menu-Take Over").is_none());
        click(cx, "menu-No Plug-in");
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::RemovePlugin { slot: 3 }
        );
    }

    #[gpui::test]
    fn slot_parts_lock_and_restart(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx, 0);
        let mut events = cx.events(&view);
        // Somebody else's, so there is nothing to open.
        click(cx, "slot-2");
        assert!(events.try_recv().is_err());
        assert!(cx.debug_bounds("menu-Bypass").is_some());
        click(cx, "menu-Take Over");
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::TakeOverPlugin { slot: 2 }
        );
        click(cx, "slot-3");
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::OpenPlugin { slot: 3 }
        );
        let fx = center(cx, "slot-3");
        cx.simulate_click(
            fx,
            Modifiers {
                alt: true,
                ..Default::default()
            },
        );
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::BypassPlugin {
                slot: 3,
                bypassed: true
            }
        );
        let power = fx - point(px(40.), px(0.));
        cx.simulate_click(power, Modifiers::default());
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::BypassPlugin {
                slot: 3,
                bypassed: true
            }
        );
        let menu = fx + point(px(40.), px(0.));
        cx.simulate_click(menu, Modifiers::default());
        click(cx, "menu-No Plug-in");
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::RemovePlugin { slot: 3 }
        );
        let data = strip(1);
        assert!(data.slots[0].tip().ends_with("The process ended."));
        view.update(cx, |v, cx| v.set_data(data, cx));
        cx.run_until_parked();
        let menu = center(cx, "slot-11") + point(px(40.), px(0.));
        cx.simulate_click(menu, Modifiers::default());
        click(cx, "menu-Restart");
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::RestartPlugin { slot: 11 }
        );
    }

    #[test]
    fn a_failed_start_is_not_a_crash() {
        let mut data = strip(1);
        let slot = &mut data.slots[0];
        slot.state = SlotState::Crashed("It did not start.".into());
        assert_eq!(slot.tip(), format!("{} · It did not start.", slot.name));
    }

    #[test]
    fn a_plug_in_that_moss_is_still_looking_for_is_not_missing() {
        let mut data = strip(1);
        let slot = &mut data.slots[0];
        slot.state = SlotState::Searching;
        let tip = format!("{} · Moss is still looking for plug-ins.", slot.name);
        assert_eq!(slot.tip(), tip);
        assert_eq!(slot.label(), format!("… {}", slot.name));
    }

    #[gpui::test]
    fn search_has_focus_filters_by_kind_and_folders_support_arrows(cx: &mut TestAppContext) {
        let (strip, cx) = setup(cx, 5);
        let mut events = cx.events(&strip);
        click(cx, "Instrument");
        cx.simulate_input("Chorus");
        cx.simulate_keystrokes("enter");
        assert!(events.try_recv().is_err());
        cx.simulate_keystrokes("escape");
        assert!(cx.debug_bounds("text-field").is_none());
        click(cx, "Audio FX");
        cx.simulate_input("forest EQ 398");
        cx.simulate_keystrokes("enter");
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::AddPlugin {
                track: 5,
                choice: catalog().choices[398].clone(),
                position: 0
            }
        );
        click(cx, "Instrument");
        for _ in moss_project_session::Instrument::known() {
            cx.simulate_keystrokes("down");
        }
        cx.simulate_keystrokes("down down right left right down up enter");
        assert!(
            matches!(events.try_recv(),Ok(StripEvent::AddPlugin {choice,..}) if choice.instrument && choice.category=="Keys")
        );
        click(cx, "Audio FX");
        assert!(cx.debug_bounds("menu-Moss").is_some());
        for _ in moss_project_session::Effect::ALL {
            cx.simulate_keystrokes("down");
        }
        cx.simulate_keystrokes("down enter");
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::AddPlugin {
                track: 5,
                choice: catalog().choices[7].clone(),
                position: 0
            }
        );
    }

    #[cfg(not(target_os = "macos"))]
    #[gpui::test]
    fn ctrl_click_on_an_output_slot_opens_the_same_picker_as_a_plain_click(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = setup(cx, 1);
        let mut events = cx.events(&view);
        let bounds = cx.debug_bounds("output-slot").unwrap();
        cx.simulate_click(bounds.center(), Modifiers::control());
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::OpenOutputs {
                track: 1,
                at: bounds.bottom_left()
            }
        );
    }

    #[gpui::test]
    fn slot_menus_open_at_the_lower_left_and_option_bypasses(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx, 1);
        let mut data = strip(1);
        data.sends.truncate(1);
        view.update(cx, |v, cx| v.set_data(data, cx));
        cx.run_until_parked();
        let mut events = cx.events(&view);
        let track = 1;
        for id in [
            "input-slot",
            "send-slot",
            "new-send",
            "output-slot",
            "automation-slot",
        ] {
            let bounds = cx.debug_bounds(id).unwrap();
            let at = bounds.bottom_left();
            let event = match id {
                "input-slot" => StripEvent::OpenInputs { track, at },
                "send-slot" => StripEvent::OpenSends {
                    track,
                    send: Some(101),
                    at,
                },
                "new-send" => StripEvent::OpenSends {
                    track,
                    send: None,
                    at,
                },
                "output-slot" => StripEvent::OpenOutputs { track, at },
                _ => StripEvent::OpenAutomation { track, at },
            };
            cx.simulate_click(bounds.center(), Modifiers::default());
            assert_eq!(events.try_recv().unwrap(), event, "{id}");
        }
        let name = center(cx, "send-slot");
        cx.simulate_click(
            name,
            Modifiers {
                alt: true,
                ..Default::default()
            },
        );
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::BypassSend {
                send: 101,
                bypassed: true
            }
        );
        assert!(events.try_recv().is_err());
    }

    #[cfg(feature = "drive")]
    #[gpui::test]
    fn drive_can_find_each_send_by_its_bus_name(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx, 1);
        let controls = cx.update(|window, cx| {
            cx.set_global(widgets::Registry::default());
            window.refresh();
            window.draw(cx).clear(cx);
            cx.remove_global::<widgets::Registry>().0
        });
        let mut events = cx.events(&view);
        for (id, text) in [
            ("send-slot", "Room"),
            ("send-level", "Room"),
            ("send-slot", "Long Echo"),
            ("send-level", "Long Echo"),
            ("new-send", "Sends"),
            ("output-slot", "Stereo Out"),
            ("automation-slot", "Touch"),
        ] {
            let control = controls
                .iter()
                .find(|c| c.id == id && c.text == text)
                .unwrap();
            assert!(!control.bounds.is_empty());
            if id == "send-slot" {
                cx.simulate_click(control.bounds.center(), Modifiers::default());
                assert_eq!(
                    events.try_recv().unwrap(),
                    StripEvent::OpenSends {
                        track: 1,
                        send: Some(if text == "Room" { 101 } else { 102 }),
                        at: control.bounds.bottom_left(),
                    }
                );
            }
        }
    }

    #[test]
    fn send_taps_and_automation_modes_have_distinct_colours() {
        let mut send = strip(1).sends.remove(0);
        assert_eq!(send.color(), theme::accent());
        for tap in [Tap::PostFader, Tap::PreFader] {
            send.tap = tap;
            assert_eq!(send.color(), theme::mute());
        }
        send.bypassed = true;
        assert_eq!(send.color(), theme::text_dim());
        assert_eq!(
            AutomationData::default().label(),
            ("Read", theme::text_dim())
        );
        for (i, label, color) in [
            (0, "Read", theme::accent()),
            (1, "Touch", theme::cycle()),
            (2, "Latch", theme::cycle()),
            (3, "Write", theme::alarm()),
        ] {
            let mut automation = strip(i).automation;
            assert_eq!(automation.label(), (label, color));
            automation.is_ignored = true;
            assert_eq!(automation.label(), ("Off", theme::text_dim()));
            automation.is_ignored = false;
            assert_eq!(automation.label(), (label, color));
        }
    }

    #[gpui::test]
    fn bus_has_effects_sends_and_solo_but_no_recording(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx, 6);
        let mut events = cx.events(&view);
        for id in ["input-slot", "Instrument", "R"] {
            assert!(cx.debug_bounds(id).is_none(), "{id}");
        }
        for id in ["Audio FX", "pan", "output-slot", "automation-slot", "S"] {
            assert!(cx.debug_bounds(id).is_some(), "{id}");
        }
        click(cx, "new-send");
        assert!(matches!(
            events.try_recv(),
            Ok(StripEvent::OpenSends {
                track: 6,
                send: None,
                ..
            })
        ));
    }

    #[gpui::test]
    fn moss_effects_work_without_a_scan_and_never_appear_as_instruments(cx: &mut TestAppContext) {
        use moss_project_session::Effect;
        let (view, cx) = setup(cx, 5);
        let mut events = cx.events(&view);
        view.update(cx, |v, cx| v.set_catalog(Rc::default(), cx));
        click(cx, "Instrument");
        for name in ["menu-Moss", "menu-Synth", "menu-Drums", "menu-Sampler"] {
            assert!(cx.debug_bounds(name).is_some());
        }
        assert!(cx.debug_bounds("menu-Gain").is_none());
        cx.simulate_keystrokes("escape");
        assert!(events.try_recv().is_err());
        click(cx, "Audio FX");
        let heading = cx.debug_bounds("menu-Moss").unwrap();
        assert!(heading.bottom() <= cx.debug_bounds("menu-Gain").unwrap().top());
        click(cx, "menu-Moss");
        cx.simulate_keystrokes("up enter");
        let StripEvent::AddPlugin {
            track: 5,
            choice,
            position: 0,
        } = events.try_recv().unwrap()
        else {
            panic!()
        };
        assert_eq!(choice.built_in, Some(Effect::Gain));
        assert_eq!(choice.key, "moss:0");
        view.update(cx, |v, cx| v.set_data(strip(0), cx));
        cx.run_until_parked();
        let menu = center(cx, "slot-3") + point(px(40.), px(0.));
        cx.simulate_click(menu, Modifiers::default());
        cx.simulate_input("moss REV");
        cx.simulate_keystrokes("enter");
        let StripEvent::ReplacePlugin { slot: 3, choice } = events.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(choice.built_in, Some(Effect::Reverb));
        assert_eq!(choice.key, "moss:3");
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn output_has_no_track_actions_and_reset_names_the_output(cx: &mut TestAppContext) {
        let (strip, cx) = setup(cx, 7);
        let mut events = cx.events(&strip);
        for id in ["Audio FX", "pan", "automation-slot"] {
            assert!(cx.debug_bounds(id).is_some(), "missing {id}");
        }
        for id in [
            "Instrument",
            "S",
            "R",
            "new-send",
            "send-slot",
            "output-slot",
        ] {
            assert!(cx.debug_bounds(id).is_none());
        }
        click(cx, "peak");
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::ResetPeak { track: 7 }
        );
        click(cx, "M");
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::SetMute {
                track: 7,
                muted: true
            }
        );
    }

    #[gpui::test]
    fn a_live_scan_preserves_the_query_and_selection_by_key(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx, 0);
        let mut events = cx.events(&view);
        let at = center(cx, "slot-3") + point(px(39.), px(0.));
        cx.simulate_click(at, Modifiers::default());
        cx.simulate_input("chorus");
        cx.simulate_keystrokes("down");
        let mut next = catalog();
        let updated = Rc::get_mut(&mut next).unwrap();
        updated.choices.push(PluginChoice {
            name: "Chorus 001".into(),
            key: "new".into(),
            ..updated.choices[3].clone()
        });
        updated.choices.reverse();
        updated.scanning = None;
        view.update(cx, |v, cx| v.set_catalog(next, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::ReplacePlugin {
                slot: 3,
                choice: catalog().choices[107].clone()
            }
        );
    }

    #[gpui::test]
    fn a_full_rack_has_no_empty_slot_and_a_locked_instrument_can_only_be_taken_over(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = setup(cx, 0);
        let mut data = strip(0);
        data.slots[0].locked_by = Some("Mira".into());
        data.armed = Some(false);
        for id in 4..=9 {
            data.slots.push(SlotData {
                id,
                ..data.slots[2].clone()
            });
        }
        view.update(cx, |v, cx| v.set_data(data, cx));
        cx.run_until_parked();
        let mut events = cx.events(&view);
        assert!(cx.debug_bounds("Audio FX").is_none());
        assert!(cx.debug_bounds("slot-9").is_some());
        assert!(cx.debug_bounds("strip-locked").is_some() && cx.debug_bounds("R").is_none());
        let at = center(cx, "slot-1");
        cx.simulate_click(
            at,
            Modifiers {
                alt: true,
                ..Default::default()
            },
        );
        assert!(events.try_recv().is_err());
        for row in ["menu-Bypass", "menu-No Plug-in"] {
            assert!(cx.debug_bounds(row).is_none());
        }
        // Typing finds nothing, and does not hide it.
        cx.simulate_input("eq");
        assert!(cx.debug_bounds("menu-Take Over").is_some());
        cx.simulate_keystrokes("escape");
        assert!(cx.debug_bounds("menu-Take Over").is_none());
        cx.simulate_click(at + point(px(40.), px(0.)), Modifiers::default());
        cx.simulate_keystrokes("enter");
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::TakeOverPlugin { slot: 1 }
        );
        click(cx, "slot-9");
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::OpenPlugin { slot: 9 }
        );
    }

    #[gpui::test]
    fn the_right_button_opens_the_menu_of_a_slot_or_of_the_track(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx, 0);
        let mut events = cx.events(&view);
        let right = |cx: &mut VisualTestContext, at| {
            let none = Modifiers::default();
            cx.simulate_mouse_down(at, MouseButton::Right, none);
            cx.simulate_mouse_up(at, MouseButton::Right, none);
        };
        let slot = center(cx, "slot-3");
        right(cx, slot);
        assert!(events.try_recv().is_err());
        click(cx, "menu-No Plug-in");
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::RemovePlugin { slot: 3 }
        );
        crate::ui_tests::context_click(cx, slot);
        assert!(cx.debug_bounds("menu-No Plug-in").is_some());
        // Another press just closes it.
        right(cx, slot);
        assert!(cx.debug_bounds("menu-No Plug-in").is_none());
        assert!(events.try_recv().is_err());
        let at = center(cx, "pan");
        right(cx, at);
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::OpenMenu { track: 0, at }
        );
    }

    #[gpui::test]
    fn pan_drag_and_option_reset(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx, 1);
        let mut events = cx.events(&view);
        let from = center(cx, "pan");
        let to = from + point(px(0.), px(40.));
        let none = Modifiers::default();
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::SetPan {
                track: 1,
                pan: 0.,
                finished: false
            }
        );
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        for finished in [false, true] {
            assert_eq!(
                events.try_recv().unwrap(),
                StripEvent::SetPan {
                    track: 1,
                    pan: -0.5,
                    finished
                }
            );
        }
        cx.simulate_click(from, Modifiers { alt: true, ..none });
        assert_eq!(
            events.try_recv().unwrap(),
            StripEvent::SetPan {
                track: 1,
                pan: 0.,
                finished: true
            }
        );
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn only_changed_meters_notify(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx, 5);
        let changes = Rc::new(Cell::new(0));
        cx.update(|_, cx| {
            let strip = view.read(cx);
            let meter = strip.meter.clone();
            let controls = strip.controls.clone();
            let count = changes.clone();
            cx.observe(&meter, move |_, _| count.set(count.get() + 1))
                .detach();
            cx.observe(&controls, |_, _| {
                panic!("redrew controls for a meter change")
            })
            .detach();
        });
        for _ in 0..3 {
            view.update(cx, |v, cx| v.set_levels([1., 0.5], 0., cx));
            cx.run_until_parked();
        }
        assert_eq!(changes.get(), 1);
    }

    #[gpui::test]
    fn a_clipped_meter_keeps_history_without_requesting_a_frame(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx, 5);
        cx.simulate_resize(size(px(50.), px(530.)));
        cx.run_until_parked();
        let meter = cx.read(|cx| view.read(cx).meter.clone());
        let notifications = Rc::new(Cell::new(0));
        cx.update(|_, cx| {
            let count = notifications.clone();
            cx.observe(&meter, move |_, _| count.set(count.get() + 1))
                .detach();
        });
        view.update(cx, |v, cx| v.set_levels([1., 0.], 0., cx));
        assert_eq!(notifications.get(), 0);
        cx.simulate_resize(size(px(200.), px(530.)));
        cx.run_until_parked();
        assert_eq!(cx.read(|cx| meter.read(cx).bars[0].peak), fraction(0.));
        view.update(cx, |v, cx| v.set_levels([1., 1.], 0., cx));
        assert_eq!(notifications.get(), 1);
    }
}
