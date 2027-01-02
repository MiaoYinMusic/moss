//! Keyboard gestures and focus for parameter panels.
use super::*;
use gpui::{BoxShadow, Entity, Modifiers, Stateful, rgb};
use std::cell::Cell;

pub enum Press {
    Step { across: i8, up: i8, fine: bool },
    Ten(i8),
    End(i8),
    Click,
    Usual,
}

impl Press {
    pub fn of(event: &KeyDownEvent, cx: &App) -> Option<Self> {
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        let only_shift = Modifiers {
            shift: modifiers.shift,
            ..Modifiers::none()
        };
        if modifiers == only_shift {
            let (across, up) = match key {
                "left" => (-1, 0),
                "right" => (1, 0),
                "down" => (0, -1),
                "up" => (0, 1),
                _ => (0, 0),
            };
            if across != 0 || up != 0 {
                return Some(Self::Step {
                    across,
                    up,
                    fine: modifiers.shift,
                });
            }
        }
        if modifiers == Modifiers::alt() && matches!(key, "backspace" | "delete") {
            return Some(Self::Usual);
        }
        if modifiers.modified() {
            return None;
        }
        match key {
            "pageup" => Some(Self::Ten(1)),
            "pagedown" => Some(Self::Ten(-1)),
            "home" => Some(Self::End(-1)),
            "end" => Some(Self::End(1)),
            "enter" if !crate::is_held(event, cx) => Some(Self::Click),
            _ => None,
        }
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Stop {
    Knob(u16),
    Named(String),
}

#[derive(Default)]
struct Places {
    count: Rc<Cell<usize>>,
    ids: Vec<u16>,
}

impl Places {
    fn ids<'a>(&'a self, stop: &'a Stop) -> &'a [u16] {
        match stop {
            Stop::Knob(id) => std::slice::from_ref(id),
            Stop::Named(_) => &self.ids,
        }
    }
}

pub(super) struct Stops {
    knobs: BTreeMap<u16, FocusHandle>,
    named: RefCell<BTreeMap<String, FocusHandle>>,
    /// At how many places one sees each stop in this picture, and in the last one.
    drawing: RefCell<BTreeMap<Stop, Places>>,
    drawn: RefCell<BTreeMap<Stop, Places>>,
    pub(super) before: Option<FocusHandle>,
    /// A press has brought the keys to this stop, and not Tab.
    lent: RefCell<Option<FocusHandle>>,
    /// Gets the keys if the stop that has them goes, in place of where they were before.
    pub(super) home: Option<FocusHandle>,
    /// The choices that are drawn as a row, with each item in sight.
    pub(super) rows: RefCell<BTreeSet<u16>>,
    /// The numbers whose place reads its own keys.
    pub(super) own_keys: RefCell<BTreeSet<u16>>,
    /// The numbers with a place for their field in this picture, and in the last one.
    pub(super) fields: RefCell<BTreeSet<u16>>,
    had_fields: RefCell<BTreeSet<u16>>,
}

impl Stops {
    pub(super) fn new(catalog: &[Parameter], cx: &App) -> Self {
        Self {
            knobs: catalog
                .iter()
                .map(|p| (p.id, cx.focus_handle().tab_stop(true)))
                .collect(),
            named: RefCell::default(),
            drawing: RefCell::default(),
            drawn: RefCell::default(),
            before: None,
            lent: RefCell::default(),
            home: None,
            rows: RefCell::default(),
            own_keys: RefCell::default(),
            fields: RefCell::default(),
            had_fields: RefCell::default(),
        }
    }

    fn knob(&self, w: &Window) -> Option<u16> {
        self.knobs
            .iter()
            .find_map(|(&id, focus)| focus.is_focused(w).then_some(id))
    }

    fn focused(&self, w: &Window) -> Option<Stop> {
        self.knob(w).map(Stop::Knob).or_else(|| {
            self.named
                .borrow()
                .iter()
                .find_map(|(key, focus)| focus.is_focused(w).then(|| Stop::Named(key.clone())))
        })
    }

    fn track(
        &self,
        element: Stateful<Div>,
        stop: Stop,
        ids: &[u16],
        focus: &FocusHandle,
    ) -> Stateful<Div> {
        let mut drawing = self.drawing.borrow_mut();
        let home = drawing.entry(stop).or_insert_with(|| Places {
            ids: ids.to_vec(),
            ..Places::default()
        });
        debug_assert_eq!(home.ids, ids);
        let places = home.count.clone();
        let mark = canvas(
            |_, _, _| (),
            move |bounds, (), w, _| {
                // A browser can clip a control that was still made for this frame.
                if !bounds.intersect(&w.content_mask().bounds).is_empty() {
                    places.set(places.get() + 1);
                }
            },
        )
        .absolute()
        .inset_0();
        element
            .track_focus(focus)
            // The arrows would move the regions of the song before anybody here gets them.
            .key_context("PanelKeys")
            .focus_visible(|s| {
                s.shadow(vec![
                    BoxShadow::new(px(0.), px(0.), rgb(0xe8eaea).into())
                        .spread_radius(px(2.))
                        .inset(),
                ])
            })
            .child(mark)
    }

    /// Whether one would see the field of this number at its place.
    pub(super) fn has_field(&self, id: u16) -> bool {
        let drawn = self.drawn.borrow();
        let is_seen = drawn
            .get(&Stop::Knob(id))
            .is_none_or(|it| it.count.get() > 0);
        // Without `panel` around the knobs nobody notes when a picture ends.
        let has_place = |fields: &RefCell<BTreeSet<u16>>| fields.borrow().contains(&id);
        (has_place(&self.had_fields) || has_place(&self.fields)) && is_seen
    }

    fn can_tab_to(&self, w: &Window) -> bool {
        self.focused(w).is_some_and(|stop| {
            self.drawn
                .borrow()
                .get(&stop)
                .is_none_or(|places| places.count.get() > 0)
        })
    }
}

fn restore(focus: Option<&FocusHandle>, w: &mut Window, cx: &mut App) {
    if let Some(focus) = focus {
        focus.focus(w, cx);
    } else {
        w.blur(cx);
    }
}

impl Parameters {
    /// Make a button or a picture that reads its own keys a stop for Tab.
    pub fn stop(&self, element: Stateful<Div>, key: &str, cx: &App) -> Stateful<Div> {
        self.stop_for(element, key, &[], cx)
    }

    /// One stop that reads its own keys and is the home of these parameters.
    pub fn stop_for(
        &self,
        element: Stateful<Div>,
        key: &str,
        ids: &[u16],
        cx: &App,
    ) -> Stateful<Div> {
        if let Some(asked) = &mut *self.asked.borrow_mut() {
            asked.extend(ids);
        }
        let focus = self.stop_focus(key, cx);
        let is_lent = self.stops.lent.borrow().as_ref() == Some(&focus);
        self.stops
            .track(element, Stop::Named(key.into()), ids, &focus)
            // No frame after a click, also when the next key comes.
            .when(is_lent, |element| element.focus_visible(|s| s))
            .capture_any_mouse_down(
                self.listener(move |p, _, w, cx| p.pointer_focus(&focus, false, w, cx)),
            )
    }

    /// The same for a button. `press` gets the place where a menu opens: that of the pointer, or
    /// below the button after Return.
    pub fn stop_button(
        &self,
        element: Stateful<Div>,
        key: &str,
        cx: &App,
        press: impl Fn(Pos, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let place = Rc::new(Cell::new(Pos::default()));
        let below = place.clone();
        let mark = canvas(|_, _, _| (), move |b, (), _, _| place.set(b.bottom_left()));
        let press = Rc::new(press);
        let click = press.clone();
        self.stop(element, key, cx)
            .on_mouse_down(MouseButton::Left, move |e, w, cx| {
                cx.stop_propagation();
                click(e.position, w, cx);
            })
            .on_key_down(move |e, w, cx| {
                if matches!(Press::of(e, cx), Some(Press::Click)) {
                    cx.stop_propagation();
                    press(below.get(), w, cx);
                }
            })
            .child(mark.absolute().inset_0())
    }

    /// The same for a field that opens a list of the window's own.
    pub fn stop_list(
        &self,
        element: Stateful<Div>,
        key: &str,
        cx: &App,
        list: impl Fn(&App) -> List + 'static,
    ) -> Stateful<Div> {
        let place = Rc::new(Cell::new(Bounds::default()));
        let field = place.clone();
        let mark = canvas(|_, _, _| (), move |b, (), _, _| place.set(b));
        let view = self.view.clone();
        self.stop_button(element, key, cx, move |_, _, cx| {
            let list = list(cx);
            view.update(cx, |p, cx| p.open_list(field.get(), list, cx))
                .ok();
        })
        .child(mark.absolute().inset_0())
    }

    /// The focus of the stop with this key, also while it is not drawn.
    pub fn stop_focus(&self, key: &str, cx: &App) -> FocusHandle {
        self.stops
            .named
            .borrow_mut()
            .entry(key.into())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    pub(super) fn knob_stop(&self, element: Stateful<Div>, id: u16) -> Stateful<Div> {
        self.stops
            .track(element, Stop::Knob(id), &[], &self.stops.knobs[&id])
    }

    /// Also after a press on a grip, if its knob is seen. The arrows then go on where the hand was.
    pub(super) fn focus_knob(&self, id: u16, brings: bool, w: &mut Window, cx: &mut App) {
        let knob = &self.stops.knobs[&id];
        if knob.is_rendered(w) {
            self.pointer_focus(knob, brings, w, cx);
        }
    }

    pub(super) fn focus_named(&self, key: &str, brings: bool, w: &mut Window, cx: &mut App) {
        let focus = self.stop_focus(key, cx);
        self.pointer_focus(&focus, brings, w, cx);
    }

    /// Gives the keys to the knob of this number, also if it is only drawn in the next picture.
    /// Panics for an unknown parameter ID.
    pub fn give_keys(&self, id: u16, w: &mut Window, cx: &mut App) {
        self.stops.knobs[&id].focus(w, cx);
    }

    /// The tracks keep the keys unless the grip `brings` them here.
    fn pointer_focus(&self, focus: &FocusHandle, brings: bool, w: &mut Window, cx: &mut App) {
        // GPUI would give this stop focus even when the tracks still have the keys.
        w.prevent_default();
        if brings || self.has_focus(w) {
            focus.focus(w, cx);
        }
    }

    /// Gives the keys to this stop until [`Self::return_keys`] at the next press, for a thing that
    /// a click chooses and that a few keys are about then.
    pub fn lend_keys(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        let focus = self.stop_focus(key, cx);
        if self.has_focus(w) {
            // Tab has brought them here before, and they stay.
            self.stops.lent.take();
        } else {
            self.stops.before = w.focused(cx);
            *self.stops.lent.borrow_mut() = Some(focus.clone());
            self.watch(w, cx);
        }
        focus.focus(w, cx);
    }

    /// At each press, before anything hears of it. What Tab has brought here stays. A dialog that
    /// has the keys now can still give them back to the stop, so they stay lent until then.
    pub fn return_keys(&self, w: &mut Window, cx: &mut App) {
        if self.has_lent_keys(w) {
            restore(self.stops.before.as_ref(), w, cx);
            self.stops.lent.take();
        }
    }

    /// Whether a press has brought the keys here. Nobody sees where they are then, so the stop
    /// takes only those that are about what was pressed.
    pub fn has_lent_keys(&self, w: &Window) -> bool {
        let lent = self.stops.lent.borrow();
        lent.as_ref().is_some_and(|focus| focus.is_focused(w))
    }

    /// The knob or field that has the keys.
    pub fn focused(&self, w: &Window) -> Option<u16> {
        self.stops.knob(w)
    }

    /// Whether the knob that has the keys reads them itself, so that nobody may take them first.
    pub fn reads_own_keys(&self, w: &Window) -> bool {
        (self.focused(w)).is_some_and(|id| self.stops.own_keys.borrow().contains(&id))
    }

    /// How many knobs and fields of each parameter one sees in the last picture, for the tests of
    /// a window.
    pub fn homes(&self) -> BTreeMap<u16, usize> {
        let mut homes = BTreeMap::new();
        for (stop, home) in self.stops.drawn.borrow().iter() {
            let count = home.count.get();
            if count > 0 {
                for &id in home.ids(stop) {
                    *homes.entry(id).or_default() += count;
                }
            }
        }
        homes
    }

    /// The parameters whose visible home has focus, including a named stop that stands for them.
    pub fn focused_homes(&self, w: &Window) -> Vec<u16> {
        let Some(stop) = self.stops.focused(w) else {
            return Vec::new();
        };
        self.stops
            .drawn
            .borrow()
            .get(&stop)
            .filter(|home| home.count.get() > 0)
            .map(|home| home.ids(&stop).to_vec())
            .unwrap_or_default()
    }

    /// Whether a parameter or a custom stop has the keys.
    pub fn has_focus(&self, w: &Window) -> bool {
        self.focused(w).is_some()
            || self
                .stops
                .named
                .borrow()
                .values()
                .any(|focus| focus.is_focused(w))
    }

    /// A stop that is always there gets the keys if the one that has them goes. Otherwise a Delete
    /// that was meant for it would reach the tracks.
    pub fn set_home(&mut self, focus: FocusHandle) {
        self.stops.home = Some(focus);
    }

    /// Give the keys back to where Tab came from. A number that somebody still types is given up.
    pub fn leave(&mut self, w: &mut Window, cx: &mut App) {
        self.cancel_edit(w, cx);
        if self.has_focus(w) {
            restore(self.stops.before.as_ref(), w, cx);
        }
    }

    /// Tab through only the given panels, keeping the focus that they were entered from.
    pub fn tab(of: &[&Entity<Self>], back: bool, w: &mut Window, cx: &mut App) -> bool {
        Self::tab_with(of, None, back, w, cx)
    }

    /// The same, and through a text field that lies among their knobs.
    pub fn tab_with(
        of: &[&Entity<Self>],
        field: Option<&FocusHandle>,
        back: bool,
        w: &mut Window,
        cx: &mut App,
    ) -> bool {
        let start = w.focused(cx);
        let before = of
            .iter()
            .find(|p| p.read(cx).has_focus(w))
            .map_or_else(|| start.clone(), |p| p.read(cx).stops.before.clone());
        let mut first = None;
        loop {
            if back {
                w.focus_prev(cx);
            } else {
                w.focus_next(cx);
            }
            let Some(focus) = w.focused(cx) else { break };
            if Some(&focus) == field {
                return true;
            }
            if focus.tab_stop
                && focus.is_rendered(w)
                && let Some(p) = of.iter().find(|p| p.read(cx).stops.can_tab_to(w))
            {
                p.update(cx, |p, cx| {
                    p.stops.before = before;
                    p.stops.lent.take();
                    p.watch(w, cx);
                });
                return true;
            }
            if Some(&focus) == start.as_ref() || Some(&focus) == first.as_ref() {
                break;
            }
            first.get_or_insert(focus);
        }
        restore(start.as_ref(), w, cx);
        false
    }

    /// Tab through a form: its text field and the stops with these keys that it shows, and around
    /// again. `before` gets the keys when the form goes.
    pub fn tab_in_form(
        &mut self,
        field: &FocusHandle,
        keys: &[&str],
        before: Option<FocusHandle>,
        back: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut stops = vec![field.clone()];
        stops.extend(keys.iter().filter_map(|&key| {
            let is_drawn = (self.stops.drawn.borrow()).contains_key(&Stop::Named(key.into()));
            let named = self.stops.named.borrow();
            named.get(key).filter(|_| is_drawn).cloned()
        }));
        let now = stops.iter().position(|stop| stop.is_focused(w));
        let step = if back { stops.len() - 1 } else { 1 };
        let next = now.map_or(0, |now| (now + step) % stops.len());
        self.stops.before = before.or_else(|| Some(field.clone()));
        self.watch(w, cx);
        stops[next].focus(w, cx);
    }

    pub(super) fn focus_guard(&self) -> gpui::Canvas<()> {
        let view = self.view.clone();
        canvas(
            |_, _, _| (),
            move |bounds, (), w, cx| {
                let Some(p) = view.upgrade() else { return };
                let state = p.read(cx);
                // The title can add stops after the panel element is made.
                let drawn = std::mem::take(&mut *state.stops.drawing.borrow_mut());
                let stop = state.stops.focused(w);
                let places = stop
                    .as_ref()
                    .and_then(|stop| drawn.get(stop))
                    .map(|home| home.count.clone());
                *state.stops.drawn.borrow_mut() = drawn;
                state.origin.set(bounds.origin);
                state.stops.had_fields.take();
                state.stops.fields.swap(&state.stops.had_fields);
                if state.edit.is_some() {
                    return;
                }
                if stop.is_some()
                    && places.as_ref().is_none_or(|places| places.get() == 0)
                    && let Some(focus) = w.focused(cx)
                {
                    let before = state.stops.home.as_ref().or(state.stops.before.as_ref());
                    let before = before.cloned();
                    w.defer(cx, move |w, cx| {
                        // The window's fallback may already have focused an ancestor.
                        if places.map_or_else(|| !focus.is_rendered(w), |it| it.get() == 0) {
                            restore(before.as_ref(), w, cx);
                        }
                    });
                }
            },
        )
        .absolute()
        .inset_0()
    }

    /// Apply a key only when a parameter has focus.
    pub fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.focused(w) else {
            return false;
        };
        let Some(press) = Press::of(event, cx) else {
            return false;
        };
        if self.edit.as_ref().is_some_and(|edit| edit.id == id) {
            return false;
        }
        self.pressed(id, press, None, w, cx);
        true
    }

    /// Does to a number what a key does to its knob, for a picture that is one stop and reads its
    /// own keys. A field for the number opens beside `grip`, a place in the panel. Panics for an
    /// unknown parameter ID.
    pub fn apply(
        &mut self,
        id: u16,
        press: Press,
        grip: Pos,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pressed(id, press, Some(grip), w, cx);
    }

    fn pressed(
        &mut self,
        id: u16,
        press: Press,
        grip: Option<Pos>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // One hand at a time: what it pulls could still move this one, too.
        if self.drag.is_some() {
            return;
        }
        let p = self.parameter(id);
        match press {
            // The lit one of a row has the focus, and a press on it does nothing.
            Press::Click if self.stops.rows.borrow().contains(&id) => {}
            Press::Click => match p.kind {
                Kind::Switch => self.turn_once(id, 1. - self.value(id), cx),
                Kind::Choice(_) | Kind::List { .. } => {
                    self.open_choices(id, cx);
                    cx.notify();
                }
                Kind::Range { .. } => self.type_beside(id, grip, w, cx),
            },
            // Also where the knob stands there already, because a curve can play something else.
            Press::Usual => self.reset(vec![id], cx),
            Press::End(end) => {
                let value = if end * self.direction(id) < 0 { 0. } else { 1. };
                let next = p.items().map_or_else(
                    || p.from_unit(value),
                    |items| p.value_of((items.len() - 1) * value as usize),
                );
                self.turn_once(id, next, cx);
            }
            Press::Step { across, up, fine } => self.step(id, across + up, fine, cx),
            Press::Ten(steps) => self.step(id, 10 * steps, false, cx),
        }
    }

    fn step(&mut self, id: u16, steps: i8, fine: bool, cx: &mut Context<Self>) {
        let p = self.parameter(id);
        let value = self.value(id);
        let steps = f64::from(steps * self.direction(id));
        let scale = if fine { 0.1 } else { 1. };
        let own = self.note(id).and_then(|note| note.step);
        let next = match p.kind {
            Kind::Range { .. } if let Some(own) = own => {
                p.clamp(value + steps * if fine { own.fine } else { own.plain })
            }
            Kind::Switch => f64::from(u8::from(steps > 0.)),
            Kind::Choice(_) | Kind::List { .. } => item_beside(p, value, steps),
            Kind::Range { .. } if self.is_whole(id) => p.clamp(value + steps),
            Kind::Range {
                unit: Unit::Count | Unit::WholeSemitones,
                ..
            } => p.clamp(value.round() + steps),
            Kind::Range {
                unit: Unit::Semitones,
                ..
            } => p.clamp(value + steps * scale),
            Kind::Range { .. } => p.from_unit(p.to_unit(value) + steps * scale / 100.),
        };
        self.turn_once(id, next, cx);
    }
}
