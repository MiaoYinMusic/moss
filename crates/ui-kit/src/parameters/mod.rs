//! Plain values and gestures shared by parameter panels.
use crate::{self as widgets, MenuKey, MenuKeys, theme, words};
use gpui::{
    App, Bounds, Context, Div, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    MouseMoveEvent, Pixels, Point, Window, canvas, div, prelude::*, px,
};
use moss_sound_kit::{Kind, Parameter};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

type Pos = Point<Pixels>;
type Values = BTreeMap<u16, f64>;
type ChoicePosition = fn(u16, f32) -> (f32, f32);
type Changes = Vec<(u16, f64)>;
/// Where the rings and the fields of numbers were drawn last, for somebody who draws on them.
pub type Places = Rc<RefCell<BTreeMap<u16, gpui::Bounds<Pixels>>>>;

#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    Turn { values: Changes, finished: bool },
    Reset(Vec<u16>),
    Menu { id: u16, at: Pos },
}

/// A click on a choice that shows a list of its own.
pub struct OwnList(pub u16);

struct Editing {
    id: u16,
    editor: widgets::Editor,
    previous: Option<FocusHandle>,
}

/// Receives the last step, total travel and the previous preview.
pub type Movement = dyn FnMut(&Parameters, Pos, Pos, &[(u16, f64)]) -> Changes;
struct Drag {
    id: u16,
    key: Option<String>,
    held: Vec<u16>,
    last: Pos,
    distance: Pos,
    turns: Changes,
    movement: Box<Movement>,
}

impl Drag {
    fn holds(&self, id: u16) -> bool {
        (self.key.is_none() && self.id == id)
            || self.held.contains(&id)
            || self.turns.iter().any(|t| t.0 == id)
    }
}

/// The open list of a parameter with a few choices.
struct Choices {
    id: u16,
    keys: MenuKeys,
}

pub struct Parameters {
    catalog: &'static [Parameter],
    values: Values,
    automated: BTreeSet<u16>,
    edit: Option<Editing>,
    drag: Option<Drag>,
    choices: Option<Choices>,
    watching: bool,
    choice_position: Option<ChoicePosition>,
    own_lists: &'static [u16],
    places: Option<Places>,
    view: gpui::WeakEntity<Self>,
}

impl EventEmitter<Edit> for Parameters {}
impl EventEmitter<OwnList> for Parameters {}

/// The name of a parameter of Moss in the language of the window. A plug-in of another maker
/// can have the same one, but keeps its own words.
pub fn name_of(p: &Parameter) -> &'static str {
    match p.kind {
        // The keys of a song, or how much stronger notes get.
        Kind::Range { .. } if p.name == "Scale" => crate::t!("Scale" as amount),
        // The menu of the Mixer, or how much of an effect one hears.
        Kind::Range { .. } if p.name == "Mix" => crate::t!("Mix" as amount),
        // An automation mode, or that the Arpeggiator holds its notes.
        Kind::Switch if p.name == "Latch" => crate::t!("Latch" as arpeggiator),
        // A button for a plug-in, or where a pattern begins anew.
        Kind::Choice(_) if p.name == "Restart" => crate::t!("Restart" as arpeggiator),
        // To follow the playhead, or how late a chord still counts.
        Kind::Range { .. } if p.name == "Catch" => crate::t!("Catch" as arpeggiator),
        _ => words::text("", p.name),
    }
}

/// The same for a value.
pub fn value_of(p: &Parameter, value: f64) -> String {
    match p.kind {
        Kind::Range { .. } => p.text(value),
        Kind::Choice(items) | Kind::List { items, .. } => {
            let item = items.get(p.item(value));
            item.map_or_else(|| p.text(value), |item| item_of(p, item).into())
        }
        Kind::Switch if p.clamp(value) == 0. => crate::t!("Off").into(),
        Kind::Switch => crate::t!("On").into(),
    }
}

/// The same for an item of a menu. Each word that means something else elsewhere is here.
fn item_of(p: &Parameter, item: &'static str) -> &'static str {
    let is_channel = p.name == "Channels";
    let is_voicing = p.name == "Voicing";
    match () {
        // What a warp does to a wave, and not to a pitch.
        () if p.name == "Warp" && item == "Bend" => crate::t!("Bend" as warp),
        // Not the arrows on the keyboard.
        () if is_channel && item == "Left" => crate::t!("Left" as channel),
        () if is_channel && item == "Right" => crate::t!("Right" as channel),
        // One note at a time, and not one channel.
        () if p.name == "Play Mode" && item == "Mono" => crate::t!("Mono" as notes),
        // The Gate's mode has a different label from the Sampler's Gate switch.
        () if p.name == "Mode" && item == "Gate" => crate::t!("Gate" as gate),
        // How the notes of a chord lie, and not what one does with a window.
        () if is_voicing && item == "Close" => crate::t!("Close" as voicing),
        () if is_voicing && item == "Open" => crate::t!("Open" as voicing),
        // The notes one after the other, or a line that does not bend.
        () if p.name == "Variation" && item == "Straight" => crate::t!("Straight" as arpeggiator),
        () => words::text("", item),
    }
}

/// What somebody types for a value, in English or as `value_of` says it.
fn typed(p: &Parameter, text: &str) -> Option<f64> {
    let shown = || (p.items()?.iter()).position(|item| item_of(p, item) == text);
    p.parse(text).or_else(|| Some(p.value_of(shown()?)))
}

/// A long list of choices stands in columns.
fn columns(items: usize) -> usize {
    if items > 7 { 3 } else { 1 }
}

fn unknown(id: u16) -> ! {
    panic!("unknown parameter {id}")
}

impl Parameters {
    /// A custom menu position leaves a choice field free to drag or double-click.
    /// Panics if two parameters have the same ID.
    pub fn new(
        catalog: &'static [Parameter],
        choice_position: Option<ChoicePosition>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut values = Values::new();
        for p in catalog {
            assert!(
                values.insert(p.id, p.default).is_none(),
                "duplicate parameter {}",
                p.id
            );
        }
        Self {
            catalog,
            values,
            automated: BTreeSet::new(),
            edit: None,
            drag: None,
            choices: None,
            watching: false,
            choice_position,
            own_lists: &[],
            places: None,
            view: cx.weak_entity(),
        }
    }

    fn parameter(&self, id: u16) -> &'static Parameter {
        self.catalog
            .iter()
            .find(|p| p.id == id)
            .unwrap_or_else(|| unknown(id))
    }
    /// Panics for an unknown parameter ID.
    pub fn value(&self, id: u16) -> f64 {
        *self.values.get(&id).unwrap_or_else(|| unknown(id))
    }
    pub fn values(&self) -> &Values {
        &self.values
    }
    fn held(&self, id: u16) -> bool {
        self.edit.as_ref().is_some_and(|e| e.id == id)
            || self.drag.as_ref().is_some_and(|d| d.holds(id))
    }

    /// A full update uses the default for each missing value.
    pub fn sync(&mut self, values: &Values, automated: &BTreeSet<u16>) -> bool {
        let mut changed = self.automated != *automated;
        self.automated.clone_from(automated);
        for p in self.catalog {
            if !self.held(p.id) {
                changed |= self.put(
                    p.id,
                    p.clamp(values.get(&p.id).copied().unwrap_or(p.default)),
                );
            }
        }
        changed
    }

    /// Apply a partial update without touching held values.
    pub fn update_values(&mut self, values: &Values) -> bool {
        let mut changed = false;
        for (&id, &v) in values {
            if !self.held(id)
                && let Some(p) = self.catalog.iter().find(|p| p.id == id)
            {
                changed |= self.put(id, p.clamp(v));
            }
        }
        changed
    }

    fn put(&mut self, id: u16, v: f64) -> bool {
        if self.value(id) == v {
            return false;
        }
        self.values.insert(id, v);
        true
    }

    fn turn(&mut self, values: Changes, finished: bool, cx: &mut Context<Self>) {
        for &(id, v) in &values {
            self.put(id, v);
        }
        cx.emit(Edit::Turn { values, finished });
        cx.notify();
    }
    fn reset(&mut self, ids: Vec<u16>, cx: &mut Context<Self>) {
        for &id in &ids {
            self.put(id, self.parameter(id).default);
        }
        cx.emit(Edit::Reset(ids));
        cx.notify();
    }

    fn watch(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.watching {
            return;
        }
        self.watching = true;
        cx.observe_window_activation(w, |p, w, cx| {
            if !w.is_window_active() {
                p.release(cx)
            }
        })
        .detach();
        cx.on_release_in(w, |p, w, cx| p.cancel_edit(w, cx))
            .detach();
    }

    fn active(&self, key: &str) -> bool {
        self.drag
            .as_ref()
            .is_some_and(|d| d.key.as_deref() == Some(key))
    }

    fn moved(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(mut d) = self.drag.take() else {
            return;
        };
        let scale = if e.modifiers.shift { 0.1 } else { 1. };
        let delta = (e.position - d.last) * scale;
        d.last = e.position;
        if delta != Pos::default() {
            d.distance += delta;
            let turns = (d.movement)(self, delta, d.distance, &d.turns);
            if turns.iter().any(|&(id, v)| self.value(id) != v) {
                d.turns.clone_from(&turns);
                self.turn(turns, false, cx);
            }
        }
        self.drag = Some(d);
    }

    /// The owner must take and deliver the last preview before dropping the panel.
    /// Dropping it alone loses the final edit.
    #[must_use]
    pub fn finish(&mut self) -> Option<Edit> {
        let d = self.drag.take()?;
        (!d.turns.is_empty()).then_some(Edit::Turn {
            values: d.turns,
            finished: true,
        })
    }

    /// What a hand turns.
    pub fn in_hand(&self) -> Option<u16> {
        self.drag.as_ref().map(|drag| drag.id)
    }

    /// Somebody else has taken away what a hand turns. Nothing more comes of it.
    pub fn let_go(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        cx.notify();
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &self.drag else { return };
        if d.key.is_none() && d.turns.is_empty() && self.parameter(d.id).items().is_some() {
            self.open_choices(d.id, cx);
        }
        if let Some(edit) = self.finish() {
            cx.emit(edit);
        }
        cx.notify();
    }

    fn open_choices(&mut self, id: u16, cx: &mut Context<Self>) {
        if self.own_lists.contains(&id) {
            cx.emit(OwnList(id));
            return;
        }
        let keys = MenuKeys::at(self.parameter(id).item(self.value(id)));
        self.choices = Some(Choices { id, keys });
    }

    /// For these choices the owner shows the list when [`OwnList`] comes, and calls
    /// [`Self::choose`].
    pub fn set_own_lists(&mut self, ids: &'static [u16]) {
        self.own_lists = ids;
    }

    /// From now on each knob says where it is, and has room around its ring. The owner takes out
    /// those that are not drawn any more.
    pub fn say_places(&mut self) -> Places {
        self.places.get_or_insert_default().clone()
    }

    /// Lies on something that turns this knob, and says where that is.
    pub fn place(&self, id: u16) -> Option<gpui::Canvas<()>> {
        let places = self.places.clone()?;
        let note = canvas(
            |_, _, _| (),
            move |b: Bounds<Pixels>, (), w, _| {
                // It may be covered, or on a page that opens only now.
                if w.content_mask().bounds.contains(&b.center()) {
                    places.borrow_mut().insert(id, b);
                }
            },
        );
        Some(note.absolute().inset_0())
    }

    /// Panics for an unknown parameter ID.
    pub fn choose(&mut self, id: u16, item: usize, cx: &mut Context<Self>) {
        self.choices = None;
        self.turn(vec![(id, self.parameter(id).value_of(item))], true, cx);
    }

    /// Whether the list of a choice is open. It does not take the focus, so the owner
    /// has to give it the keys.
    pub fn has_menu(&self) -> bool {
        self.choices.is_some()
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.choices = None;
        cx.notify();
    }

    /// Returns false if no list is open. Otherwise nobody else may get the key.
    pub fn menu_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(Choices { id, keys }) = &self.choices else {
            return false;
        };
        let id = *id;
        let count = self.items(id).len();
        match keys.press_in_columns(event, &vec![true; count], columns(count), cx) {
            Some(MenuKey::Choose(item)) => self.choose(id, item, cx),
            Some(MenuKey::Close) => self.close_menu(cx),
            None => cx.notify(),
        }
        true
    }

    /// What a choice offers, and nothing for the other kinds.
    fn items(&self, id: u16) -> &'static [&'static str] {
        self.parameter(id).items().unwrap_or_default()
    }

    /// Deliver the returned edit before the change that hides these controls.
    /// Panics if asked to accept a custom field with no parameter ID.
    #[must_use]
    pub fn finish_hidden(&mut self, ids: &[u16], cx: &mut Context<Self>) -> Option<Edit> {
        if self
            .drag
            .as_ref()
            .is_some_and(|d| ids.contains(&d.id) || ids.iter().any(|&id| d.holds(id)))
        {
            cx.notify();
            return self.finish();
        }
        let id = self.edit.as_ref()?.id;
        if !ids.contains(&id) {
            return None;
        }
        let e = self.edit.take()?;
        let value = typed(self.parameter(id), e.editor.field.read(cx).text().trim());
        cx.notify();
        let value = value?;
        self.put(id, value);
        Some(Edit::Turn {
            values: vec![(id, value)],
            finished: true,
        })
    }

    /// A custom field uses an ID outside the parameter table.
    pub fn open_field(
        &mut self,
        id: u16,
        text: String,
        w: &mut Window,
        cx: &mut Context<Self>,
        accept: impl Fn(&mut Self, &str, &mut Context<Self>) -> bool + 'static,
    ) {
        self.watch(w, cx);
        let previous = w.focused(cx);
        let editor = widgets::Editor::open(text, w, cx, accept, |p| p.edit = None);
        self.edit = Some(Editing {
            id,
            editor,
            previous,
        });
    }

    fn listener<E: 'static>(
        &self,
        f: impl Fn(&mut Self, &E, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl Fn(&E, &mut Window, &mut App) + 'static {
        let view = self.view.clone();
        move |e, w, cx| {
            let _ = view.update(cx, |p, cx| f(p, e, w, cx));
        }
    }
    fn cancel_edit(&mut self, w: &mut Window, cx: &mut App) {
        if let Some(e) = self.edit.take()
            && e.editor.field.focus_handle(cx).is_focused(w)
        {
            if let Some(previous) = e.previous {
                previous.focus(w, cx);
            } else {
                w.blur(cx);
            }
        }
    }

    fn wheel(&mut self, id: u16, e: &gpui::ScrollEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.held(id) {
            return;
        }
        let p = self.parameter(id);
        let dy = crate::vertical_wheel(e.delta.pixel_delta(px(12.)), e.modifiers);
        if dy == px(0.) || p.kind == Kind::Switch {
            return;
        }
        let value = self.value(id);
        let next = if let Some(items) = p.items() {
            let next = p.item(value) as f64 + f64::from(dy / px(1.)).signum();
            p.value_of(next.clamp(0., (items.len() - 1) as f64) as usize)
        } else {
            let travel = px(if e.modifiers.shift { 6000. } else { 600. });
            p.from_unit(p.to_unit(value) + f64::from(dy / travel))
        };
        if next != value {
            self.turn(vec![(id, next)], true, cx);
        }
    }

    fn tracker(&self) -> Option<gpui::Canvas<()>> {
        self.drag.as_ref()?;
        let view = self.view.clone();
        Some(
            canvas(
                |_, _, _| (),
                move |_, (), window, _| {
                    crate::follow_drag(window, move |event, _, cx| {
                        let _ = view.update(cx, |p, cx| match event {
                            Some(e) => p.moved(e, cx),
                            None => p.release(cx),
                        });
                    });
                },
            )
            .absolute(),
        )
    }

    pub fn editor(&self, id: u16) -> Option<Div> {
        let e = self.edit.as_ref().filter(|e| e.id == id)?;
        Some(
            div()
                .w_full()
                .h(px(26.))
                .text_color(theme::text())
                .on_mouse_down_out(self.listener(move |_, _, w, cx| {
                    // Capture runs before the tab press. Wait for its subscriber too,
                    // so the owner can finish fields that disappear.
                    cx.defer_in(w, move |_, w, cx| {
                        cx.defer_in(w, move |p, w, cx| {
                            if p.edit.as_ref().is_some_and(|e| e.id == id) {
                                p.cancel_edit(w, cx);
                                cx.notify();
                            }
                        })
                    });
                }))
                .child(e.editor.field.clone()),
        )
    }

    fn dot(&self, id: u16) -> Option<Div> {
        let dot = div().size(px(5.)).rounded_full().bg(theme::cycle());
        self.automated.contains(&id).then_some(dot)
    }

    pub fn mark(&self, id: u16) -> Option<Div> {
        let dot = self.dot(id)?;
        Some(dot.absolute().top(px(4.)).left(px(5.)))
    }
}

mod controls;
pub use controls::{Handle, area, around, button, centered, circle, ring};

mod envelope;
pub use envelope::EnvelopeKnobs;
pub use moss_sound_kit::envelope_level;

#[cfg(test)]
mod tests;
