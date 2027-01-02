//! Plain values and gestures shared by parameter panels.
use crate::{self as widgets, MenuKey, MenuKeys, theme, words};
use gpui::{
    App, Bounds, Context, Div, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Window, canvas, div, prelude::*, px,
};
use moss_sound_kit::{Kind, Parameter, Unit};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

type Pos = Point<Pixels>;
type Values = BTreeMap<u16, f64>;
type Changes = Vec<(u16, f64)>;
/// Where the rings and the fields of numbers were drawn last, for somebody who draws on them.
pub type Places = Rc<RefCell<BTreeMap<u16, Place>>>;

/// Where a knob was drawn last, and how its ring shows a value.
#[derive(Clone)]
pub struct Place {
    pub bounds: Bounds<Pixels>,
    parameter: &'static Parameter,
    turned: bool,
}

impl Place {
    pub fn unit(&self, value: f64) -> f32 {
        notes::ring_unit(self.parameter, value, self.turned)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    Turn { values: Changes, finished: bool },
    Reset(Vec<u16>),
    LetGo(Vec<u16>),
    Menu { id: u16, at: Pos },
}

/// A click on a choice that shows a list of its own.
#[derive(Clone, Copy, Debug)]
pub struct OwnList(pub u16);

struct Editing {
    id: u16,
    editor: widgets::Editor,
    previous: Option<FocusHandle>,
    initial: Option<String>,
    /// In the panel, for a number that has no place of its own there now.
    at: Option<Pos>,
}

/// Receives the last step, total travel and the previous preview.
pub type Movement = dyn FnMut(&Parameters, Pos, Pos, &[(u16, f64)]) -> Changes;
struct Drag {
    id: u16,
    /// The first two that it can turn.
    both: [Option<u16>; 2],
    key: Option<String>,
    held: Vec<u16>,
    last: Pos,
    distance: Pos,
    fine_with_shift: bool,
    ring_start: Option<Pos>,
    turns: Changes,
    song: Values,
    movement: Box<Movement>,
}

impl Drag {
    fn holds(&self, id: u16) -> bool {
        self.held.contains(&id) || self.turns.iter().any(|t| t.0 == id)
    }
}

/// The list that is open.
struct Choices {
    of: Of,
    keys: MenuKeys,
    /// Its field, in the panel. Without one the owner says where the list is.
    field: Option<Bounds<Pixels>>,
}

enum Of {
    Knob(u16),
    Own(List),
}

/// A list of the window's own, for a choice that is no parameter, such as the scale of a picture.
#[derive(Clone)]
pub struct List {
    pub items: Vec<gpui::SharedString>,
    pub chosen: Option<usize>,
    pub lines: Lines,
    pub choose: Rc<Choose>,
}

/// How a list at its field looks.
#[derive(Clone, Default)]
pub enum Lines {
    #[default]
    Names,
    /// With what this draws before the name of an item, equally wide for each. A field can show
    /// that of the chosen one. A new closure alone is no new picture: if it draws from more than
    /// the item, the window has to be drawn again for that.
    Signs(Rc<dyn Fn(usize) -> Div>),
    /// One column with a rule above these items.
    Groups(&'static [usize]),
    /// Columns of so many short names, each from the top down, such as the lengths of notes.
    Grid(usize),
}

/// Gets the number of the item. The list shows what there was when it opened, so a list of things
/// that can come and go brings their IDs along.
type Choose = dyn Fn(usize, &mut App);

pub struct Parameters {
    catalog: &'static [Parameter],
    values: Values,
    automated: BTreeSet<u16>,
    notes: BTreeMap<u16, Note>,
    stops: keys::Stops,
    whole: bool,
    wheel_units: Values,
    edit: Option<Editing>,
    drag: Option<Drag>,
    choices: Option<Choices>,
    watching: bool,
    /// The person is in another app. A list stays open meanwhile.
    is_away: bool,
    own_lists: &'static [u16],
    places: Option<Places>,
    is_framed: bool,
    is_off: bool,
    /// Those that get a control, while somebody wants to know it.
    asked: RefCell<Option<BTreeSet<u16>>>,
    origin: Rc<Cell<Pos>>,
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

/// A long list of choices stands in columns.
fn columns(items: usize) -> usize {
    if items > 7 { 3 } else { 1 }
}

/// The value of the item that is so many lines further down, or of the last one there.
fn item_beside(p: &Parameter, value: f64, lines: f64) -> f64 {
    let last = p.items().map_or(0, |items| items.len() - 1);
    p.value_of((p.item(value) as f64 + lines).clamp(0., last as f64) as usize)
}

fn near(from: Pos, to: Pos) -> bool {
    let delta = to - from;
    let (x, y) = (f32::from(delta.x), f32::from(delta.y));
    x * x + y * y < 9.
}

fn unknown(id: u16) -> ! {
    panic!("unknown parameter {id}")
}

impl Parameters {
    /// Panics if two parameters have the same ID.
    pub fn new(catalog: &'static [Parameter], cx: &mut Context<Self>) -> Self {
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
            notes: BTreeMap::new(),
            stops: keys::Stops::new(catalog, cx),
            whole: false,
            wheel_units: Values::new(),
            edit: None,
            drag: None,
            choices: None,
            watching: false,
            is_away: false,
            own_lists: &[],
            places: None,
            is_framed: false,
            is_off: false,
            asked: RefCell::default(),
            origin: Rc::default(),
            view: cx.weak_entity(),
        }
    }

    pub fn parameter(&self, id: u16) -> &'static Parameter {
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
            let value = p.clamp(values.get(&p.id).copied().unwrap_or(p.default));
            changed |= self.receive(p.id, value);
        }
        changed
    }

    /// Apply a partial update without touching held values.
    pub fn update_values(&mut self, values: &Values) -> bool {
        let mut changed = false;
        for (&id, &v) in values {
            if let Some(p) = self.catalog.iter().find(|p| p.id == id) {
                changed |= self.receive(id, p.clamp(v));
            }
        }
        changed
    }

    fn receive(&mut self, id: u16, value: f64) -> bool {
        if let Some(drag) = self.drag.as_mut().filter(|drag| drag.holds(id)) {
            drag.song.insert(id, value);
            return false;
        }
        if self.edit.as_ref().is_some_and(|edit| edit.id == id) {
            return false;
        }
        self.put(id, value)
    }

    /// The device is switched off. One can still turn everything.
    pub fn set_off(&mut self, is_off: bool) {
        self.is_off = is_off;
    }

    pub fn is_off(&self) -> bool {
        self.is_off
    }

    /// Turn the ranges of this device in whole numbers.
    pub fn set_whole(&mut self) {
        self.whole = true;
    }

    fn is_whole(&self, id: u16) -> bool {
        self.whole || self.note(id).is_some_and(|note| note.whole)
    }

    fn rounded(&self, id: u16, value: f64) -> f64 {
        if self.is_whole(id) {
            let p = self.parameter(id);
            if matches!(p.kind, Kind::Range { .. }) {
                return p.clamp(value.round());
            }
        }
        value
    }

    fn put(&mut self, id: u16, v: f64) -> bool {
        if self.value(id) == v {
            return false;
        }
        self.wheel_units.remove(&id);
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
    fn turn_once(&mut self, id: u16, value: f64, cx: &mut Context<Self>) {
        let value = self.rounded(id, value);
        if self.value(id) != value {
            self.turn(vec![(id, value)], true, cx);
        }
    }

    /// Several numbers as one finished step, such as a band that is added to a picture. Leaves out
    /// what a hand holds and what stands there already. Panics for an unknown parameter ID.
    pub fn set(&mut self, mut values: Changes, cx: &mut Context<Self>) {
        for (id, value) in &mut values {
            *value = self.rounded(*id, self.parameter(*id).clamp(*value));
        }
        values.retain(|&(id, value)| !self.held(id) && self.value(id) != value);
        if !values.is_empty() {
            self.turn(values, true, cx);
        }
    }

    /// Writes the value even if the control already shows it, so a curve can receive it.
    pub fn write(&mut self, id: u16, value: f64, cx: &mut Context<Self>) {
        if self.drag.is_none() && !self.held(id) {
            let value = self.rounded(id, self.parameter(id).clamp(value));
            self.turn(vec![(id, value)], true, cx);
        }
    }

    fn reset(&mut self, ids: Vec<u16>, cx: &mut Context<Self>) {
        for &id in &ids {
            let own = self.note(id).and_then(|note| note.usual);
            let p = self.parameter(id);
            self.put(
                id,
                self.rounded(id, own.map_or(p.default, |own| p.clamp(own))),
            );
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
            p.is_away = !w.is_window_active();
            if p.is_away {
                p.release(None, cx)
            }
        })
        .detach();
        cx.on_release_in(w, |p, w, cx| p.leave(w, cx)).detach();
    }

    fn active(&self, key: &str) -> bool {
        self.drag
            .as_ref()
            .is_some_and(|d| d.key.as_deref() == Some(key))
    }

    fn moved(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        self.follow(Some(e), cx);
    }

    /// The picture below the hand has moved and the hand has not, as when what it pulls goes on
    /// at the edge. The grip asks again what it stands for.
    pub fn ask_grip(&mut self, cx: &mut Context<Self>) {
        self.follow(None, cx);
    }

    fn follow(&mut self, e: Option<&MouseMoveEvent>, cx: &mut Context<Self>) {
        let Some(mut d) = self.drag.take() else {
            return;
        };
        let again = MouseMoveEvent {
            position: d.last,
            ..MouseMoveEvent::default()
        };
        let is_again = e.is_none();
        let e = e.unwrap_or(&again);
        let scale = if d.fine_with_shift && e.modifiers.shift {
            0.1
        } else {
            1.
        };
        let delta = (e.position - d.last) * scale;
        d.last = e.position;
        d.distance += delta;
        let near_start = d.ring_start.is_some_and(|start| near(start, e.position));
        if (is_again || delta != Pos::default()) && !near_start {
            let mut turns = (d.movement)(self, delta, d.distance, &d.turns);
            for (id, value) in &mut turns {
                *value = self.rounded(*id, *value);
            }
            if turns.iter().any(|&(id, v)| self.value(id) != v) {
                for &(id, value) in &turns {
                    d.song.entry(id).or_insert_with(|| self.value(id));
                    if let Some(turn) = d.turns.iter_mut().find(|turn| turn.0 == id) {
                        turn.1 = value;
                    } else {
                        d.turns.push((id, value));
                    }
                }
                self.turn(turns, false, cx);
            } else if d.key.is_some() && delta != Pos::default() {
                // A grip can move between steps without turning its number.
                cx.notify();
            }
        }
        self.drag = Some(d);
    }

    /// The owner must take and deliver the last preview before dropping the panel.
    /// Dropping it alone loses the final edit. `keep` is false when the device is gone.
    #[must_use]
    pub fn finish(&mut self, keep: bool) -> Option<Edit> {
        let values = self.drag.take()?.turns;
        if values.is_empty() {
            return None;
        }
        Some(if keep {
            Edit::Turn {
                values,
                finished: true,
            }
        } else {
            Edit::LetGo(values.into_iter().map(|(id, _)| id).collect())
        })
    }

    /// Where a place in the main window is in the panel, as it was drawn last.
    pub fn inside(&self, place: Pos) -> Pos {
        place - self.origin.get()
    }

    /// What a hand turns.
    pub fn in_hand(&self) -> Option<u16> {
        self.drag.as_ref().map(|drag| drag.id)
    }

    /// Whether a hand turns it, on its knob or with a grip.
    pub fn holds(&self, id: u16) -> bool {
        (self.drag.as_ref()).is_some_and(|drag| drag.id == id || drag.holds(id))
    }

    /// Whether a hand is on a grip in a picture, and not on a knob.
    pub fn pulls(&self) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.key.is_some())
    }

    /// How far this grip has travelled, including fine movement between steps.
    pub fn grip_travel(&self, key: &str) -> Option<Pos> {
        let drag = self.drag.as_ref()?;
        (drag.key.as_deref() == Some(key)).then_some(drag.distance)
    }

    /// Somebody else has taken away what a hand turns. Nothing more comes of it.
    pub fn let_go(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        cx.notify();
    }

    /// Dismiss one gesture or editor at a time.
    pub fn escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.has_menu() {
            self.close_menu(cx);
        } else if let Some(edit) = &self.edit {
            edit.editor.field.update(cx, |_, cx| {
                cx.emit(widgets::text_field::TextFieldEvent::Cancelled)
            });
        } else {
            return self.give_up_pull(cx);
        }
        true
    }

    /// Gives up the knob or grip in the hand and restores its values.
    pub fn give_up_pull(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.drag.take() else {
            return false;
        };
        self.cancel_pull(drag, cx);
        true
    }

    fn cancel_pull(&mut self, drag: Drag, cx: &mut Context<Self>) {
        let mut ids = Vec::new();
        for (id, _) in drag.turns {
            self.put(id, drag.song[&id]);
            ids.push(id);
        }
        if !ids.is_empty() {
            cx.emit(Edit::LetGo(ids));
        }
        cx.notify();
    }

    fn release(&mut self, up: Option<&MouseUpEvent>, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else { return };
        let id = drag.id;
        if let Some(start) = drag.ring_start
            && let Some(up) = up
        {
            if near(start, up.position) {
                let drag = self.drag.take().expect("ring in hand");
                self.cancel_pull(drag, cx);
                self.open_choices(id, cx);
                return;
            }
            self.moved(
                &MouseMoveEvent {
                    position: up.position,
                    modifiers: up.modifiers,
                    pressed_button: Some(MouseButton::Left),
                },
                cx,
            );
        }
        if let Some(edit) = self.finish(true) {
            cx.emit(edit);
        }
        cx.notify();
    }

    fn open_choices(&mut self, id: u16, cx: &mut Context<Self>) {
        if self.own_lists.contains(&id) {
            cx.emit(OwnList(id));
            return;
        }
        let field = self.places.as_ref().and_then(|places| {
            let place = places.borrow().get(&id)?.bounds;
            Some(place - self.origin.get())
        });
        self.choices = Some(Choices {
            of: Of::Knob(id),
            keys: MenuKeys::at(self.turned_line(id, self.parameter(id).item(self.value(id)))),
            field,
        });
    }

    /// Opens a list of the window's own at a field, whose place is that in the main window. It has
    /// the same keys as the list of a parameter.
    pub fn open_list(&mut self, field: Bounds<Pixels>, list: List, cx: &mut Context<Self>) {
        self.choices = Some(Choices {
            keys: MenuKeys::at(list.chosen.unwrap_or(0)),
            of: Of::Own(list),
            field: Some(field - self.origin.get()),
        });
        cx.notify();
    }

    /// Whether the list of this parameter is open.
    fn lists(&self, id: u16) -> bool {
        let of = self.choices.as_ref().map(|choices| &choices.of);
        matches!(of, Some(Of::Knob(knob)) if *knob == id)
    }

    /// The line of an item in the list, and the item of a line. A list runs the same way as the
    /// ring of its number.
    fn turned_line(&self, id: u16, item: usize) -> usize {
        if self.direction(id) < 0 {
            (self.items(id).len() - 1).saturating_sub(item)
        } else {
            item
        }
    }

    /// A line of the open list.
    fn choose_line(&mut self, item: usize, cx: &mut Context<Self>) {
        match self.choices.take().map(|choices| choices.of) {
            Some(Of::Knob(id)) => self.choose(id, self.turned_line(id, item), cx),
            Some(Of::Own(list)) => {
                // It can want to read these parameters.
                cx.defer(move |cx| (list.choose)(item, cx));
                cx.notify();
            }
            None => {}
        }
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
        let parameter = self.parameter(id);
        let turned = self.direction(id) < 0;
        let note = canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, (), w, _| {
                // It may be covered, or on a page that opens only now.
                if w.content_mask().bounds.contains(&bounds.center()) {
                    places.borrow_mut().insert(
                        id,
                        Place {
                            bounds,
                            parameter,
                            turned,
                        },
                    );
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
        let Some(Choices { of, keys, field }) = &self.choices else {
            return false;
        };
        let count = match of {
            Of::Knob(id) => self.items(*id).len(),
            Of::Own(list) => list.items.len(),
        };
        let pressed = match (field, self.lines(of)) {
            (None, _) => {
                let columns = columns(count);
                keys.press_in_columns(event, &vec![true; count], columns, cx)
            }
            (_, Lines::Grid(rows)) => keys.press_in_grid(event, count, rows, cx),
            _ => keys.press(event, &vec![true; count], cx),
        };
        match pressed {
            Some(MenuKey::Choose(item)) => self.choose_line(item, cx),
            Some(MenuKey::Close) => self.close_menu(cx),
            None => cx.notify(),
        }
        true
    }

    fn lines(&self, of: &Of) -> Lines {
        match of {
            Of::Knob(id) => self.note(*id).map(|note| note.lines.clone()),
            Of::Own(list) => Some(list.lines.clone()),
        }
        .unwrap_or_default()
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
            return self.finish(true);
        }
        let id = self.edit.as_ref()?.id;
        if !ids.contains(&id) {
            return None;
        }
        let e = self.edit.take()?;
        let text = e.editor.field.read(cx).text().trim();
        let value = if e.initial.as_deref() == Some(text) {
            None
        } else {
            self.read_value(id, text)
        };
        cx.notify();
        let value = value?;
        if !self.put(id, value) {
            return None;
        }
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
        // The text of a knob can be rounded, so accepting it unchanged must keep its value.
        let initial = self.values.contains_key(&id).then(|| text.clone());
        let editor = widgets::Editor::open(
            text,
            w,
            cx,
            move |p, input, cx| {
                p.edit.as_ref().and_then(|e| e.initial.as_deref()) == Some(input)
                    || accept(p, input, cx)
            },
            |p| p.edit = None,
        );
        self.edit = Some(Editing {
            id,
            editor,
            previous,
            initial,
            at: None,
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
        if crate::wheel_zooms(e.modifiers) {
            return;
        }
        let p = self.parameter(id);
        let dy = crate::vertical_wheel(e.delta.pixel_delta(px(12.)), e.modifiers)
            * self.direction(id) as f32;
        // Sideways it is for what lies behind the knob.
        if dy == px(0.) {
            return;
        }
        cx.stop_propagation();
        if self.drag.is_some() || self.held(id) || p.kind == Kind::Switch {
            return;
        }
        let value = self.value(id);
        if p.items().is_some() {
            let next = item_beside(p, value, f64::from(dy / px(1.)).signum());
            self.turn_once(id, next, cx);
        } else if let Some(own) = self.note(id).and_then(|note| note.step) {
            let step = if e.modifiers.shift {
                own.fine
            } else {
                own.plain
            };
            self.turn_once(id, p.clamp(value + f64::from(dy / px(1.)) * step), cx);
        } else {
            let travel = px(if e.modifiers.shift { 6000. } else { 600. });
            let unit = self
                .wheel_units
                .get(&id)
                .copied()
                .unwrap_or_else(|| p.to_unit(value));
            let unit = (unit + f64::from(dy / travel)).clamp(0., 1.);
            self.turn_once(id, p.from_unit(unit), cx);
            if self.is_whole(id) {
                self.wheel_units.insert(id, unit);
            }
        }
    }

    fn tracker(&self) -> Option<gpui::Canvas<()>> {
        self.drag.as_ref()?;
        let moved = self.listener(|p, event: &Option<MouseMoveEvent>, _, cx| match event {
            Some(event) => p.moved(event, cx),
            None => p.release(None, cx),
        });
        // Where it ends can be further than the last movement.
        let released = self.listener(|p, event: &MouseUpEvent, _, cx| p.release(Some(event), cx));
        let follow = move |_, (), w: &mut Window, _: &mut App| {
            let moved = move |event: Option<&MouseMoveEvent>, w: &mut Window, cx: &mut App| {
                moved(&event.cloned(), w, cx);
            };
            widgets::follow_hand(w, moved, released);
        };
        Some(canvas(|_, _, _| (), follow).absolute())
    }

    /// The field for this number, while somebody types there. Whoever draws the number asks in each
    /// picture, because that says where the field can be.
    pub fn editor(&self, id: u16) -> Option<Div> {
        if !self.is_asked() {
            self.stops.fields.borrow_mut().insert(id);
        }
        let e = self.edit.as_ref()?;
        (e.id == id && e.at.is_none()).then(|| self.editor_of(e))
    }

    /// Below a grip whose number is not seen now, or above it at the lower edge. The grip and its name
    /// stay in sight.
    fn floating_editor(&self, extent: gpui::Size<Pixels>) -> Option<Div> {
        const WIDTH: Pixels = px(100.);
        const HEIGHT: Pixels = px(26.);
        const EDGE: Pixels = px(6.);
        // Half a grip, and the gap that a list has.
        const AWAY: Pixels = px(12. + 4.);
        let e = self.edit.as_ref()?;
        let at = e.at?;
        let right = (extent.width - WIDTH - EDGE).max(EDGE);
        let x = (at.x - WIDTH * 0.5).clamp(EDGE, right);
        let below = at.y + AWAY;
        let y = if below + HEIGHT + EDGE <= extent.height {
            below
        } else {
            (at.y - AWAY - HEIGHT).max(EDGE)
        };
        let field = div().absolute().left(x).top(y).w(WIDTH).h(HEIGHT);
        Some(field.occlude().child(self.editor_of(e)))
    }

    fn editor_of(&self, e: &Editing) -> Div {
        let id = e.id;
        div()
            .w_full()
            .h(px(26.))
            .debug_selector(move || format!("field-{id}"))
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
            .child(e.editor.field.clone())
    }

    /// The automation mark, with the default color.
    pub fn dot(&self, id: u16) -> Option<Div> {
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

mod hands;

mod keys;
pub use keys::Press;

mod notes;
pub use notes::{Note, OwnStep};

mod text;
pub use text::{ms, read_ms, value_of};

#[cfg(test)]
mod tests;
