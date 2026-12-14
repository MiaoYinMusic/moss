//! Views and events only. The owner applies edits and sends the new data back.

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    App, Bounds, ClickEvent, Context, Div, Entity, EventEmitter, Hsla, MouseButton, MouseDownEvent,
    Pixels, Point, ScrollEvent, Stateful, StyleRefinement, Window, canvas, div, fill, point,
    prelude::*, px, relative, rgb, size,
};

use moss_model::{InputChannels, MIN_VOLUME_DB, Tap, fader_decibels, fader_position};
use moss_session::AutomationMode;

use crate::icons::{Icon, icon};
pub use crate::plugin_menu::PluginChoice;
use crate::plugin_menu::{Dismiss, PluginCatalog, PluginMenu, Target};
use crate::{theme, ui};

pub const WIDTH: f32 = 112.;
const MAX_FX: usize = 8;
const ROW: f32 = 21.;
const PAN_HEIGHT: f32 = 46.;
const FOOT: f32 = 84.;
const CAP: f32 = 11.;

#[derive(Clone, Debug, PartialEq)]
pub struct StripData {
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
    pub muted: bool,
    pub soloed: bool,
    pub silenced_by_solo: bool,
    pub armed: Option<bool>,
    /// What an audio track records from.
    pub input: Option<InputChannels>,
    /// Linear amplitudes, with 1.0 at 0 dBFS.
    pub levels: [f32; 2],
    pub peak_db: f32,
    pub selected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripKind {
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
    pub muted: bool,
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
    Late,
}

/// Positions are zero-based within the effects, after removal for a move.
/// An instrument has its own slot at position zero.
#[derive(Clone, Debug, PartialEq)]
pub enum StripEvent {
    Select(u128),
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
    SetArmed {
        track: u128,
        armed: bool,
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
            muted: self.muted,
            sends: self.sends.iter().map(|send| send.level_db).collect(),
        }
    }

    /// Returns whether that changes anything.
    pub fn set_positions(&mut self, new: &Positions) -> bool {
        let old = self.positions();
        (self.volume_db, self.pan, self.muted) = (new.volume_db, new.pan, new.muted);
        for (send, level) in self.sends.iter_mut().zip(&new.sends) {
            send.level_db = *level;
        }
        self.positions() != old
    }

    fn effects(&self) -> impl Iterator<Item = &SlotData> {
        self.slots.iter().filter(|s| !s.instrument)
    }

    pub(crate) fn rows(&self) -> usize {
        (self.effects().count() + 1).clamp(3, MAX_FX)
    }
}

fn insert_height(rows: usize) -> f32 {
    12. + ROW * (1 + rows) as f32
}

pub(crate) fn min_height(rows: usize) -> f32 {
    insert_height(rows) + PAN_HEIGHT + 158. + FOOT
}

/// Keep the expensive controls and the small meter in separate cache entries.
/// GPUI also invalidates ancestors of a notified view.
pub struct ChannelStrip {
    controls: Entity<Controls>,
    meter: Entity<Meter>,
    rows: usize,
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
            catalog: Rc::default(),
            drag: None,
            edit: None,
            menu: None,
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

    pub(crate) fn align(&mut self, rows: usize, cx: &mut Context<Self>) {
        self.rows = rows;
        self.controls.update(cx, |controls, _| controls.rows = rows);
    }

    pub fn set_data(&mut self, data: StripData, cx: &mut Context<Self>) {
        self.update(data.rows(), data, cx);
    }

    pub(crate) fn update(&mut self, rows: usize, data: StripData, cx: &mut Context<Self>) {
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
            if controls.rows == rows && controls.data == data {
                return;
            }
            if controls.data.track != data.track {
                controls.drag = None;
                controls.edit = None;
            }
            if controls.data.track != data.track
                || controls.data.slots != data.slots
                || controls.data.kind != data.kind
            {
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
            if controls.data.set_positions(positions) {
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

    pub fn set_levels(&self, levels: [f32; 2], peak_db: f32, cx: &mut App) {
        self.meter.update(cx, |meter, cx| {
            meter.update(levels, peak_db, Instant::now(), cx)
        });
    }
}

impl Render for ChannelStrip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let full = StyleRefinement::default().size_full();
        div()
            .relative()
            .flex_none()
            .w(px(WIDTH))
            .h_full()
            .min_h(px(min_height(self.rows)))
            .child(self.controls.clone().cached(full.clone()))
            .child(
                div()
                    .absolute()
                    .top(px(insert_height(self.rows) + PAN_HEIGHT))
                    .bottom(px(FOOT - 26.))
                    .right(px(7.))
                    .w(px(46.))
                    .child(self.meter.clone().cached(full)),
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
        "−∞".into()
    } else if db > 0. {
        format!("+{db:.1}")
    } else {
        format!("{db:.1}")
    }
}

fn pan_number(pan: f32) -> i32 {
    (pan * if pan < 0. { 64. } else { 63. }).round() as i32
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Volume,
    Pan,
    Name,
}

struct Drag {
    field: Field,
    last_y: Pixels,
    value: f32,
    travel: f32,
    moved: bool,
}

struct Controls {
    data: StripData,
    rows: usize,
    catalog: Rc<PluginCatalog>,
    menu: Option<(Point<Pixels>, Entity<PluginMenu>)>,
    edit: Option<(Field, ui::Editor)>,
    drag: Option<Drag>,
}

impl Controls {
    fn field(&self, field: Field) -> Option<Entity<crate::text_field::TextField>> {
        self.edit
            .as_ref()
            .filter(|(f, _)| *f == field)
            .map(|(_, e)| e.field.clone())
    }

    fn edit(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        let value = match field {
            Field::Volume => self.data.volume_db.to_string(),
            Field::Pan => pan_number(self.data.pan).to_string(),
            Field::Name => self.data.name.clone(),
        };
        let editor = ui::Editor::open(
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
                        if text != this.data.name {
                            cx.emit(StripEvent::Rename {
                                track,
                                name: text.into(),
                            });
                        }
                    }
                    Field::Volume => {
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
        let track = self.data.track;
        if field == Field::Pan {
            self.data.pan = value;
            cx.emit(StripEvent::SetPan {
                track,
                pan: value,
                finished,
            });
        } else {
            self.data.volume_db = value;
            cx.emit(StripEvent::SetVolume {
                track,
                db: value,
                finished,
            });
        }
        cx.notify();
    }

    fn press(
        &mut self,
        field: Field,
        event: &MouseDownEvent,
        travel: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.drag = None;
        if event.modifiers.alt {
            return self.change(field, 0., true, cx);
        }
        if event.click_count == 2 {
            return self.edit(field, window, cx);
        }
        let value = if field == Field::Pan {
            self.data.pan
        } else {
            fraction(self.data.volume_db)
        };
        self.drag = Some(Drag {
            field,
            last_y: event.position.y,
            travel,
            value,
            moved: false,
        });
        cx.notify();
    }

    fn drag(&mut self, position: Option<Point<Pixels>>, fine: bool, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else { return };
        if let Some(position) = position {
            let dy = (drag.last_y - position.y) / px(drag.travel);
            drag.last_y = position.y;
            let min = if drag.field == Field::Pan { -1. } else { 0. };
            let next = (drag.value + dy * if fine { 0.1 } else { 1. }).clamp(min, 1.);
            if next == drag.value {
                return;
            }
            drag.value = next;
            drag.moved = true;
        }
        let field = drag.field;
        let value = if field == Field::Pan {
            drag.value
        } else {
            decibels(drag.value)
        };
        let moved = drag.moved;
        if position.is_none() {
            self.drag = None;
            cx.notify();
        }
        if moved {
            self.change(field, value, position.is_none(), cx);
        }
    }

    fn wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(12.));
        if delta.y == px(0.) || delta.x.abs() > delta.y.abs() {
            return;
        }
        cx.stop_propagation();
        let step = delta.y / px(if event.modifiers.shift { 6000. } else { 600. });
        let db = decibels(fraction(self.data.volume_db) + step);
        self.change(Field::Volume, db, true, cx);
    }

    fn pan(&self, cx: &Context<Self>) -> Div {
        let pan = self.data.pan;
        let value = pan_number(pan);
        let number = if value == 0 {
            "0".into()
        } else {
            format!("{value:+}")
        };
        let mut row = div()
            .h(px(PAN_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .justify_center();
        if self.data.kind == StripKind::Output {
            return row.child(strip_caption("Stereo"));
        }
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
                    let color = if lit { theme::accent() } else { theme::lcd() };
                    let at = middle + point(px(17. * angle.sin()), px(-17. * angle.cos()));
                    let dot = fill(Bounds::centered_at(at, size(px(2.), px(2.))), color);
                    window.paint_quad(dot.corner_radii(px(1.)));
                }
                let angle = pan * 2.35;
                for i in 5..=11 {
                    let at =
                        middle + point(px(i as f32 * angle.sin()), px(-i as f32 * angle.cos()));
                    window.paint_quad(fill(
                        Bounds::centered_at(at, size(px(2.), px(2.))),
                        theme::text(),
                    ));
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
                .child(div().w(px(28.)).text_center().child(number)),
        );
        row
    }

    fn fader(&self, cx: &Context<Self>) -> Stateful<Div> {
        let view = cx.weak_entity();
        let value = fraction(self.data.volume_db);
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
                window.paint_quad(fill(rect(value, 22., 22.), rgb(0xc9cdcf)).corner_radii(px(5.)));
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
            .relative()
            .w(px(65.))
            .ml(px(5.))
            .cursor_row_resize()
            .on_scroll(cx.listener(Self::wheel))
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
            ui::toggle_in(lit, label, label, on)
                .w(px(28.))
                .h(px(20.))
                .px_0()
                .rounded_full()
                .when(d.selected && !on, |d| d.bg(theme::panel()))
        };
        let muted = d.muted;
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
                    .when(d.silenced_by_solo && !muted, |d| {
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
            if let Some(armed) = d.armed {
                let record = button("R", armed, theme::alarm()).ml(px(4.));
                let record = record.when(!armed, |d| d.text_color(theme::alarm()));
                switches = switches.child(record.on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(StripEvent::SetArmed {
                        track,
                        armed: !armed,
                    })
                })));
            }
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
            .cursor_row_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e, w, cx| this.press(Field::Volume, e, 180., w, cx)),
            )
            .on_scroll(cx.listener(Self::wheel))
            .child(db_text(d.volume_db));
        let name = d.name.clone();
        let label = div()
            .id("strip-name")
            .debug_selector(|| "strip-name".into())
            .w_full()
            .px_1()
            .h(px(25.))
            .line_height(px(25.))
            .cursor_pointer()
            .tooltip(move |_, cx| cx.new(|_| ui::Tip(name.clone())).into())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if event.click_count == 2 && !is_output {
                        this.edit(Field::Name, window, cx);
                    } else {
                        cx.emit(StripEvent::Select(track));
                    }
                }),
            )
            .flex()
            .items_center()
            .justify_center()
            .gap(px(5.))
            .children(match d.kind {
                StripKind::Instrument => Some(icon(Icon::Keys, 14.0, theme::text_dim())),
                StripKind::Audio => Some(icon(Icon::Wave, 14.0, theme::text_dim())),
                StripKind::Bus | StripKind::Output => None,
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
            .child(div().mt_auto().h(px(4.)).bg(d.color))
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
            if let Some(event) = &event.0 {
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
        position: usize,
        data: Option<&SlotData>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let target = Target {
            track,
            instrument,
            position,
            slot: data.cloned(),
        };
        let empty = if instrument { "Instrument" } else { "Audio FX" };
        let id = data.map_or_else(|| empty.to_owned(), |s| format!("slot-{}", s.id));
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
            if ui::wants_menu(e) {
                cx.stop_propagation();
                this.show_menu(menu.clone(), e.position, w, cx);
            }
        });
        row = row.on_any_mouse_down(open_menu);
        let count = self.data.effects().count();
        if !instrument || data.is_none() {
            row = row
                .drag_over::<Moving>(move |style, moving, _, _| {
                    if moving.allows(track, instrument, count) {
                        style.border_t_2().border_color(theme::accent())
                    } else {
                        style
                    }
                })
                .on_drop(cx.listener(move |_, moving: &Moving, _, cx| {
                    if moving.allows(track, instrument, count) {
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
        let label = data.map_or_else(|| empty.to_owned(), SlotData::label);
        row = ui::findable(
            row,
            if instrument {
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
                .child(empty);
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
        let can_bypass = !locked || !instrument;
        let can_open = !locked && matches!(slot.state, SlotState::Ready | SlotState::Late);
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
            .when(bypassed, |d| d.text_color(theme::text_dim()))
            .tooltip(move |_, cx| cx.new(|_| ui::Tip(tip.clone())).into())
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
            // Take Over is all that can be done with it.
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
                track: target.track,
                slot: slot_id,
                instrument,
                position: target.position,
                name: slot.name.clone(),
            };
            center = center.on_drag(moving, |moving, _, _, cx| {
                cx.new(|_| ui::Tip(moving.name.clone()))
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

    fn inserts(&self, cx: &Context<Self>) -> Div {
        let d = &self.data;
        let mut rack = div()
            .h(px(insert_height(self.rows)))
            .flex_none()
            .flex()
            .flex_col()
            .px(px(7.))
            .pt(px(7.))
            .gap(px(2.));
        let track = d.track;
        rack = match d.kind {
            StripKind::Instrument => {
                let instrument = d.slots.iter().find(|s| s.instrument);
                rack.child(self.slot(track, true, 0, instrument, cx))
            }
            StripKind::Audio => rack.children(d.input.map(|input| input_slot(track, input, cx))),
            StripKind::Bus => rack.child(strip_caption("Bus")),
            StripKind::Output => rack.child(strip_caption("Stereo Out")),
        };
        for (position, slot) in d.effects().map(Some).chain([None]).take(MAX_FX).enumerate() {
            rack = rack.child(self.slot(track, false, position, slot, cx));
        }
        rack
    }
}

/// Where the sound of an audio track comes from. The others in a shared project have
/// their own devices, so everybody chooses for themselves.
fn input_slot(track: u128, input: InputChannels, cx: &Context<Controls>) -> Stateful<Div> {
    let label = input.to_string();
    let open = move |at, cx: &mut Context<Controls>| cx.emit(StripEvent::OpenInputs { track, at });
    let slot = div()
        .id("input-slot")
        .debug_selector(|| "input-slot".into())
        .relative()
        .flex_none()
        .w_full()
        .h(px(19.))
        .px_1()
        .rounded(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .text_size(px(11.))
        .line_height(px(18.))
        .cursor_pointer()
        .bg(theme::control_hover())
        .hover(|d| d.bg(theme::lit()))
        .tooltip(ui::tip("What this track records from"))
        .on_any_mouse_down(cx.listener(move |_, event: &MouseDownEvent, _, cx| {
            if ui::wants_menu(event) {
                cx.stop_propagation();
                open(event.position, cx);
            }
        }))
        .on_click(cx.listener(move |_, event: &ClickEvent, _, cx| open(event.position(), cx)));
    ui::findable(slot, "input-slot", label.clone())
        .child(div().min_w_0().truncate().child(label))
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
    fn color(&self) -> Hsla {
        if self.locked_by.is_some() {
            theme::control_hover()
        } else if matches!(self.state, SlotState::Crashed(_)) {
            rgb(0xb0403a).into()
        } else if self.bypassed {
            theme::lcd()
        } else if matches!(self.state, SlotState::Missing(_)) {
            rgb(0x685337).into()
        } else if self.instrument {
            rgb(0x2c6e58).into()
        } else {
            rgb(0x35628f).into()
        }
    }

    fn label(&self) -> String {
        let name = &self.name;
        if let Some(owner) = &self.locked_by {
            return format!("{owner} · {name}");
        }
        match self.state {
            SlotState::Loading => format!("… {name}"),
            SlotState::Crashed(_) => format!("! {name}"),
            SlotState::Missing(_) => format!("? {name}"),
            SlotState::Late => format!("Late · {name}"),
            SlotState::Ready => name.clone(),
        }
    }

    fn tip(&self) -> String {
        let mut tip = self.name.clone();
        if let Some(owner) = &self.locked_by {
            tip.push_str(&format!(" · Locked by {owner}"));
        }
        if self.bypassed {
            tip.push_str(" · Bypassed");
        }
        match &self.state {
            SlotState::Crashed(reason) => tip.push_str(&format!(" · Crashed. {reason}")),
            SlotState::Missing(reason) => tip.push_str(&format!(" · Missing. {reason}")),
            SlotState::Loading => tip.push_str(" · Loading…"),
            SlotState::Late => tip.push_str(" · Late audio blocks"),
            SlotState::Ready => {}
        }
        tip
    }
}

struct Moving {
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
            } else {
                theme::panel()
            })
            .on_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                if ui::wants_menu(event) {
                    let (track, at) = (this.data.track, event.position);
                    cx.emit(StripEvent::OpenMenu { track, at });
                }
            }))
            .child(self.inserts(cx))
            .child(self.pan(cx))
            .child(self.fader(cx))
            .child(self.footer(cx))
            .when(self.drag.is_some(), |d| {
                let view = cx.weak_entity();
                d.child(ui::pointer_tracker(move |position, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.drag(position, window.modifiers().shift, cx)
                    });
                }))
            })
            .when_some(self.menu.clone(), |d, (at, menu)| {
                d.child(ui::popup_at(at, menu.clone(), move |_, w, cx| {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mixer::examples::{catalog, strip};
    use gpui::{Modifiers, ScrollDelta, TestAppContext, VisualTestContext};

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
        assert!(data.slots[0].tip().contains("Crashed"));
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
        cx.simulate_keystrokes("down down right left right down up enter");
        assert!(
            matches!(events.try_recv(),Ok(StripEvent::AddPlugin {choice,..}) if choice.instrument && choice.category=="Keys")
        );
        click(cx, "Audio FX");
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

    #[gpui::test]
    fn output_has_no_track_actions_and_reset_names_the_output(cx: &mut TestAppContext) {
        let (strip, cx) = setup(cx, 7);
        let mut events = cx.events(&strip);
        for id in ["Audio FX", "Instrument", "S", "R"] {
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
        // The same with Control, as on a trackpad without a right button.
        cx.simulate_click(slot, Modifiers::control());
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
