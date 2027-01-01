use super::*;
use crate::{
    editor_paint::path,
    icons::{Icon, icon},
};
use gpui::{
    Bounds, CursorStyle, Hsla, MouseDownEvent, Size, Stateful, deferred, fill, point, size,
};
use std::rc::Rc;

type Rect = Bounds<Pixels>;

/// A point on a plot. Each preview includes all axes moved so far.
pub trait Handle: 'static {
    fn key(&self) -> String;
    /// The first ID names the handle. Option-click resets the whole slice.
    fn ids(&self) -> &[u16];
    /// IDs held from mouse-down, even before an axis moves.
    fn held(&self) -> Vec<u16> {
        Vec::new()
    }
    fn tip(&self) -> Option<String> {
        None
    }
    /// Whether it is where one finds its number, such as a slider, so that Tab stops there and the
    /// arrows turn it. A grip in a picture is none if its number has a knob or a field.
    fn is_knob(&self) -> bool {
        false
    }
    /// Whether its owner reads the keys at this stop, such as arrows that go to the next place.
    fn reads_keys(&self) -> bool {
        false
    }
    /// A press takes the keys from the tracks, because Delete means a thing in this picture then.
    fn brings_keys(&self) -> bool {
        false
    }
    /// Whether a press is for this handle. It leaves the others to its owner.
    fn takes(&self, _: &MouseDownEvent) -> bool {
        true
    }
    /// The stop for Tab that has the keys after a press, if it is not that of the first number.
    fn focus_stop(&self) -> Option<&'static str> {
        None
    }
    fn drag(&self) -> Box<Movement>;
    /// A direct drag uses pointer distance and leaves modifiers at the press to its owner.
    fn direct_drag(&self) -> bool {
        false
    }
    /// What the hand does instead if it has pressed with Option. Without that such a press sets the
    /// numbers back.
    fn other_drag(&self) -> Option<Box<Movement>> {
        None
    }
}

#[derive(Clone)]
enum Target {
    Knob(u16),
    Ring(u16),
    Tab(u16, usize),
    Handle(Rc<dyn Handle>),
}
impl Target {
    fn id(&self) -> u16 {
        match self {
            Self::Knob(id) | Self::Ring(id) | Self::Tab(id, _) => *id,
            Self::Handle(h) => h.ids()[0],
        }
    }
}

impl Parameters {
    fn press(
        &mut self,
        target: Target,
        e: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(&target, Target::Handle(h) if !h.takes(e)) {
            return;
        }
        let id = target.id();
        let p = self.parameter(id);
        let brings = matches!(&target, Target::Handle(h) if h.brings_keys());
        if let Target::Handle(h) = &target
            && let Some(key) = h.focus_stop()
        {
            self.focus_named(key, brings, w, cx);
        } else {
            self.focus_knob(id, brings, w, cx);
        }
        if widgets::wants_menu(e) {
            cx.emit(Edit::Menu { id, at: e.position });
            return;
        }
        if e.button != MouseButton::Left {
            return;
        }
        self.watch(w, cx);
        self.release(None, cx);
        let value = self.value(id);
        // These go from item to item. A press on any other choice opens its list.
        let is_pulled = matches!(&target, Target::Ring(_) | Target::Handle(_));
        let ring_choice = matches!(&target, Target::Ring(_)) && p.items().is_some();
        let other = match &target {
            Target::Handle(h) if e.modifiers.alt => h.other_drag(),
            _ => None,
        };
        let direct = matches!(&target, Target::Handle(h) if h.direct_drag());
        if e.modifiers.alt && other.is_none() && !direct {
            let ids = match target {
                Target::Handle(h) => h.ids().to_vec(),
                _ => vec![id],
            };
            self.reset(ids, cx);
        } else if let Target::Tab(_, index) = target {
            self.turn(vec![(id, p.value_of(index))], true, cx);
        } else if p.kind == Kind::Switch {
            self.turn(vec![(id, 1. - value)], true, cx);
        } else if e.click_count == 2 && !ring_choice && !direct {
            self.type_beside(id, Some(e.position - self.origin.get()), w, cx);
        } else if p.items().is_some() && !is_pulled {
            self.open_choices(id, cx);
            cx.notify();
        } else {
            let both = match &target {
                Target::Handle(h) => [0, 1].map(|n| h.ids().get(n).copied()),
                _ => [Some(id), None],
            };
            let (key, held, movement): (_, _, Box<Movement>) = if let Target::Handle(h) = target {
                (Some(h.key()), h.held(), other.unwrap_or_else(|| h.drag()))
            } else {
                // A choice goes from item to item of its menu, wherever their values are.
                let last = p.items().map(|items| (items.len() - 1) as f64);
                let start = last.map_or(p.to_unit(value), |last| p.item(value) as f64 / last);
                let mut unit = start;
                let direction = f64::from(self.direction(id));
                (
                    None,
                    vec![id],
                    Box::new(move |_, delta, distance, _| {
                        let (from, dy) = if ring_choice {
                            (start, distance.y)
                        } else {
                            (unit, delta.y)
                        };
                        unit = (from - f64::from(dy / px(160.)) * direction).clamp(0., 1.);
                        let value = match last {
                            Some(last) => p.value_of((unit * last).round() as usize),
                            None => p.from_unit(unit),
                        };
                        vec![(id, value)]
                    }),
                )
            };
            let song = held.iter().map(|&id| (id, self.value(id))).collect();
            self.drag = Some(Drag {
                id,
                both,
                key,
                held,
                last: e.position,
                distance: Pos::default(),
                fine_with_shift: !direct,
                ring_start: ring_choice.then_some(e.position),
                turns: vec![],
                song,
                movement,
            });
            cx.notify();
        }
    }

    /// A press on something that the owner has drawn himself. Whoever draws the panel of these
    /// parameters follows the pointer. Panics for an unknown parameter ID.
    pub fn grab(
        &mut self,
        h: impl Handle,
        e: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.press(Target::Handle(Rc::new(h)), e, w, cx);
    }

    /// Opens the field for a value. Panics for an unknown parameter ID.
    pub fn type_value(&mut self, id: u16, w: &mut Window, cx: &mut Context<Self>) {
        self.type_with(id, self.says(id), w, cx);
    }

    /// Begins editing a number with the character that was pressed in its place.
    pub fn type_from(&mut self, id: u16, text: String, w: &mut Window, cx: &mut Context<Self>) {
        if self.drag.is_some() {
            return;
        }
        self.type_with(id, text.clone(), w, cx);
        // A character supplied by the user is already a change, and typing continues after it.
        if let Some(edit) = &mut self.edit {
            edit.initial = None;
            edit.editor
                .field
                .update(cx, |field, cx| field.set_value(text, false, cx));
        }
    }

    fn type_with(&mut self, id: u16, text: String, w: &mut Window, cx: &mut Context<Self>) {
        self.open_field(id, text, w, cx, move |this, text, cx| {
            let Some(value) = this.read_value(id, text) else {
                return false;
            };
            this.turn(vec![(id, value)], true, cx);
            true
        });
    }

    /// The same at the grip if one would not see the field at the place of the number, because the
    /// knob is on another page or below the browser.
    pub(super) fn type_beside(
        &mut self,
        id: u16,
        grip: Option<Pos>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let has_field = self.stops.has_field(id);
        self.type_value(id, w, cx);
        if let Some(edit) = self.edit.as_mut().filter(|_| !has_field) {
            edit.at = grip;
        }
    }

    /// Panics for an empty ID list or an unknown parameter, including in a movement.
    pub fn handle(&self, element: Div, h: impl Handle) -> Stateful<Div> {
        assert!(!h.ids().is_empty(), "handle needs at least one parameter");
        for &id in h.ids() {
            self.parameter(id);
        }
        self.target(element, Target::Handle(Rc::new(h)))
    }
    /// Panics for an unknown parameter ID.
    pub fn knob(&self, element: Div, id: u16) -> Stateful<Div> {
        self.target(element, Target::Knob(id))
    }
    /// A choice on a ring turns while pulled, and opens on a short release.
    pub fn ring_knob(&self, element: Div, id: u16) -> Stateful<Div> {
        self.target(element, Target::Ring(id))
    }

    fn target(&self, element: Div, target: Target) -> Stateful<Div> {
        let id = target.id();
        let key = match &target {
            Target::Tab(_, i) => format!("tab-{id}-{i}"),
            Target::Handle(h) => h.key(),
            Target::Knob(_) | Target::Ring(_) => format!("knob-{id}"),
        };
        let p = self.parameter(id);
        let label = match (&target, p.items()) {
            (Target::Tab(_, i), Some(items)) => text::item_of(p, items[*i]).into(),
            _ => self.whole_name(id),
        };
        let pressed = target.clone();
        let value = self.value(id);
        let (tip, ids) = match &target {
            Target::Handle(h) => (h.tip(), h.ids()),
            _ => (None, std::slice::from_ref(&id)),
        };
        let is_short = matches!(target, Target::Knob(_) | Target::Ring(_))
            && self.note(id).is_some_and(|note| note.name.is_some());
        let tip = tip.or_else(|| is_short.then(|| label.to_string()));
        let tip = self.hint(tip, ids);
        if let Some(asked) = &mut *self.asked.borrow_mut() {
            asked.extend(ids);
        }
        // Of a choice that lies open, only the chosen item stands for it.
        let is_part = matches!(&target, Target::Tab(_, i) if p.item(value) != *i);
        let is_grip = matches!(&target, Target::Handle(h) if !h.is_knob());
        if !is_grip && !self.is_asked() {
            let mut own = self.stops.own_keys.borrow_mut();
            match &target {
                Target::Handle(h) if h.reads_keys() => own.insert(id),
                _ => own.remove(&id),
            };
        }
        let element = element.id(key.clone());
        let element = match is_part {
            true => element,
            false => self.framed(element, ids, is_grip),
        };
        let button = element
            .debug_selector(|| key.clone())
            .accessibility_id(key.clone())
            .aria_label(label.clone())
            .when_some(self.description(ids), |button, description| {
                button.aria_description(description)
            })
            .map(|button| {
                if let Target::Tab(_, i) = target {
                    return button
                        .role(gpui::Role::Tab)
                        .aria_selected(p.item(value) == i)
                        .when(p.item(value) == i, |button| {
                            button.aria_value(self.spoken(id))
                        });
                }
                let mut text = self.spoken(id);
                if let Target::Handle(ref g) = target
                    && let &[_, second] = g.ids()
                {
                    let (name, value) = (self.whole_name(second), self.spoken(second));
                    text = format!("{text}, {name} {value}");
                }
                let button = button.aria_value(text);
                match p.kind {
                    Kind::Switch => button
                        .role(gpui::Role::Switch)
                        .aria_toggled(if value == 0. {
                            gpui::Toggled::False
                        } else {
                            gpui::Toggled::True
                        }),
                    Kind::Choice(_) | Kind::List { .. } => button
                        .role(gpui::Role::ComboBox)
                        .when(!self.own_lists.contains(&id), |button| {
                            button.aria_expanded(self.lists(id))
                        }),
                    Kind::Range { min, max, .. } => button
                        .role(gpui::Role::Slider)
                        .aria_numeric_value(value)
                        .aria_min_numeric_value(min)
                        .aria_max_numeric_value(max),
                }
            })
            .on_any_mouse_down(self.listener(move |p, e, w, cx| p.press(pressed.clone(), e, w, cx)))
            .on_scroll(self.listener(move |p, e, _, cx| p.wheel(id, e, cx)));
        let button = button.when_some(tip, |button, tip| button.tooltip(widgets::tip(tip)));
        match target {
            Target::Tab(_, i) if p.item(value) == i => widgets::findable(
                self.knob_stop(button, id),
                key,
                crate::t!("{choice} selected", choice = label),
            ),
            Target::Knob(_) | Target::Ring(_) => {
                widgets::findable(self.knob_stop(button, id), key, label)
            }
            Target::Handle(h) if h.is_knob() => {
                widgets::findable(self.knob_stop(button, id), key, label)
            }
            _ => widgets::findable(button, key, label),
        }
    }

    /// Panics for an unknown parameter ID.
    pub fn control(&self, id: u16, compact: bool) -> Div {
        self.sized(id, compact, 42.)
    }

    /// A knob whose ring is so wide, with its name and its value.
    /// Panics for an unknown parameter ID.
    pub fn dial(&self, id: u16, ring: f32) -> Div {
        self.sized(id, false, ring)
    }

    fn sized(&self, id: u16, compact: bool, width: f32) -> Div {
        let p = self.parameter(id);
        let value = self.value(id);
        let root = centered().relative().size_full().flex_col();
        if let Some(editor) = self.editor(id) {
            return root.child(editor);
        }
        let name = name_of(p);
        let label = || {
            centered()
                .gap(px(4.))
                .children(self.dot(id))
                .text_size(px(11.))
                .text_color(theme::text_dim())
                .line_height(px(16.))
                .child(name)
        };
        let has_label = !compact && !matches!(p.kind, Kind::Switch);
        let corner = (!has_label).then(|| self.mark(id)).flatten();
        let face = centered().relative().size_full().rounded(px(5.));
        let element = match p.kind {
            Kind::Switch => {
                let on = value != 0.;
                face.cursor_pointer()
                    .gap(px(6.))
                    .bg(if on {
                        theme::accent_soft()
                    } else {
                        theme::control()
                    })
                    .child(
                        div()
                            .w(px(21.))
                            .h(px(12.))
                            .rounded_full()
                            .bg(if on {
                                theme::accent()
                            } else {
                                theme::text_dim()
                            })
                            .child(
                                area(if on { 10. } else { 1. }, 1., 10., 10.)
                                    .rounded_full()
                                    .bg(theme::on(if on {
                                        theme::accent()
                                    } else {
                                        theme::text_dim()
                                    })),
                            ),
                    )
                    .child(
                        self.note(id)
                            .and_then(|note| note.says.clone())
                            .unwrap_or_else(|| name.into()),
                    )
            }
            Kind::Choice(_) | Kind::List { .. } => face
                .flex_col()
                .cursor_pointer()
                .bg(theme::control())
                .when(!compact, |d| d.child(label()))
                .child(centered().gap(px(3.)).child(self.says(id)).child(icon(
                    Icon::TriangleDown,
                    12.,
                    theme::text_dim(),
                ))),
            Kind::Range { .. } if compact => face
                .cursor(CursorStyle::ResizeUpDown)
                .bg(theme::control())
                .children(self.place(id))
                .child(self.says(id)),
            Kind::Range { .. } => {
                let unit = self.unit(id);
                let quiet = self.note(id).is_some_and(|note| note.quiet.is_some());
                let gap = if self.places.is_some() { 6. } else { 2. };
                face.flex_col()
                    .cursor(CursorStyle::ResizeUpDown)
                    .gap(px(gap))
                    .child(label())
                    .child(
                        div()
                            .relative()
                            .size(px(width))
                            .when(quiet, |ring| ring.opacity(0.45))
                            .child(
                                canvas(|_, _, _| (), move |b, _, w, _| ring(b, unit, 3., w))
                                    .size_full(),
                            )
                            .children(self.place(id)),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .child(self.says(id)),
                    )
            }
        };
        root.child(
            self.knob(element.children(corner), id)
                .hover(move |s| s.bg(theme::control_hover())),
        )
    }

    fn menu(&self, choices: &Choices, extent: Size<Pixels>) -> Div {
        let id = match (&choices.of, choices.field) {
            (&Of::Knob(id), None) => id,
            (_, field) => return self.list(choices, field.unwrap_or_default(), extent),
        };
        let p = self.parameter(id);
        let items = self.items(id);
        let open = self.turned_line(id, p.item(self.value(id)));
        let cols = columns(items.len());
        let rows = items.len().div_ceil(cols);
        let width = cols as f32 * 106. + 12.;
        let height = rows as f32 * 29. + 12.;
        let x = (f32::from(extent.width) - width) * 0.5;
        let y = (f32::from(extent.height) - height) * 0.5;
        let mut menu = area(x, y, width, height)
            .occlude()
            .bg(theme::panel())
            .border_1()
            .border_color(theme::outline())
            .shadow_lg()
            .rounded(px(8.))
            .on_mouse_down_out(self.listener(|p, _, _, cx| p.close_menu(cx)));
        for i in 0..items.len() {
            let name = text::item_of(p, items[self.turned_line(id, i)]);
            let selected = open == i;
            let item = area(
                6. + (i % cols) as f32 * 106.,
                6. + (i / cols) as f32 * 29.,
                104.,
                27.,
            )
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .rounded(px(4.))
            .id(("option", i))
            .debug_selector(move || format!("option-{i}"))
            .when(selected, |d| d.text_color(theme::accent()))
            .child(name)
            .on_mouse_down(
                MouseButton::Left,
                self.listener(move |p, _, _, cx| p.choose_line(i, cx)),
            );
            let item = choices.keys.line(i, item);
            menu = menu.child(widgets::findable(item, format!("option-{i}"), name));
        }
        menu
    }

    /// Below its field, or above it where there is more room.
    fn list(&self, choices: &Choices, field: Rect, extent: Size<Pixels>) -> Div {
        const ROW: Pixels = px(26.);
        const PAD: Pixels = px(5.);
        const EDGE: Pixels = px(6.);
        const GAP: Pixels = px(4.);
        const BETWEEN: Pixels = px(3.); // The cells of a grid.
        let (items, chosen): (Vec<gpui::SharedString>, _) = match &choices.of {
            &Of::Knob(id) => {
                let p = self.parameter(id);
                let all = self.items(id);
                let lines = (0..all.len()).map(|line| all[self.turned_line(id, line)]);
                let items = lines.map(|item| text::item_of(p, item).into()).collect();
                let chosen = self.turned_line(id, p.item(self.value(id)));
                (items, Some(chosen))
            }
            Of::Own(list) => (list.items.clone(), list.chosen),
        };
        let look = self.lines(&choices.of);
        let room = (extent.height - EDGE * 2.).min(px(320.));
        let inside = match look {
            Lines::Grid(rows) => ROW * rows as f32 + BETWEEN * (rows - 1) as f32,
            _ => ROW * items.len() as f32,
        };
        let height = (inside + PAD * 2.).min(room);
        let below = field.bottom() + GAP;
        let above = field.top() - GAP - height;
        let last = (extent.height - EDGE - height).max(EDGE);
        let top = if below <= last {
            below
        } else {
            above.clamp(EDGE, last)
        };
        let line = |(i, name): (usize, gpui::SharedString)| {
            let is_chosen = chosen == Some(i);
            let line = div().flex_none().h(ROW).flex().items_center();
            let sign = match &look {
                Lines::Signs(sign) => {
                    let item = match choices.of {
                        Of::Knob(id) => self.turned_line(id, i),
                        Of::Own(_) => i,
                    };
                    Some(sign(item).flex_none())
                }
                _ => None,
            };
            let line = match look {
                Lines::Grid(_) => line
                    .w(px(58.))
                    .justify_center()
                    .bg(gpui::rgb(0x363a3c))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(name.clone()),
                _ => line
                    .px(px(8.))
                    .gap(px(8.))
                    .children(sign)
                    .child(div().flex_1().child(name.clone()))
                    .child(
                        div()
                            .w(px(12.))
                            .children(is_chosen.then(|| icon(Icon::Check, 12., theme::accent()))),
                    ),
            };
            let line = line
                .when(
                    matches!(&look, Lines::Groups(starts) if starts.contains(&i)),
                    |d| {
                        d.relative().child(
                            div()
                                .absolute()
                                .top_0()
                                .left(px(6.))
                                .right(px(6.))
                                .h(px(1.))
                                .bg(gpui::rgba(0xffffff24)),
                        )
                    },
                )
                .rounded(px(5.))
                .cursor_pointer()
                .whitespace_nowrap()
                .id(("option", i))
                .debug_selector(move || format!("option-{i}"))
                .role(gpui::Role::ListItem)
                .aria_label(name.clone())
                .aria_selected(is_chosen)
                .when(is_chosen, |d| d.text_color(theme::accent()))
                .on_mouse_down(
                    MouseButton::Left,
                    self.listener(move |p, _, _, cx| {
                        cx.stop_propagation();
                        p.choose_line(i, cx);
                    }),
                );
            widgets::findable(choices.keys.line(i, line), format!("option-{i}"), name)
        };
        let count = items.len();
        let mut lines = items.into_iter().enumerate().map(line);
        let shadow = |y: f32, blur: f32, color| {
            gpui::BoxShadow::new(px(0.), px(y), gpui::rgba(color).into()).blur_radius(px(blur))
        };
        let list = div()
            .id("options")
            .debug_selector(|| "options".into())
            .role(gpui::Role::List)
            .flex_none()
            .max_h(height)
            .p(PAD)
            .flex()
            .occlude()
            .bg(gpui::rgb(0x303335))
            .rounded(px(7.))
            .shadow(vec![
                shadow(8., 24., 0x00000099),
                shadow(0., 0., 0xffffff1c).spread_radius(px(1.)).inset(),
            ])
            .on_mouse_down_out(self.listener(|p, _, _, cx| p.close_menu(cx)));
        let list = match look {
            Lines::Grid(rows) => list
                .gap(BETWEEN)
                .children((0..count.div_ceil(rows)).map(|_| {
                    let column = div().flex().flex_col().gap(BETWEEN);
                    column.children(lines.by_ref().take(rows))
                })),
            _ => list
                .min_w(field.size.width)
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(&choices.keys.scroll)
                .children(lines),
        };
        // A list that is wider than the room at its right pushes the gap before it together.
        let before = div().min_w_0().w((field.left() - EDGE).max(px(0.)));
        div()
            .absolute()
            .left(EDGE)
            .top(top)
            .w(extent.width - EDGE * 2.)
            .flex()
            .items_start()
            .child(before)
            .child(list)
    }

    /// Panics for an unknown parameter ID.
    pub fn row(&self, frame: Div, ids: &[u16]) -> Div {
        frame.flex().gap(px(5.)).children(ids.iter().map(|&id| {
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(self.control(id, false))
        }))
    }

    /// A group of the parameters names the card, or else `name`, which is already looked up.
    /// Panics for an empty list or an unknown parameter ID.
    pub fn card(&self, frame: Div, name: &'static str, ids: &[u16]) -> Div {
        let first = ids.first().expect("card needs at least one parameter");
        let group = self.parameter(*first).group;
        let title = match group {
            "" => name,
            group => words::text("", group),
        };
        frame
            .bg(theme::card())
            .rounded(px(7.))
            .p(px(5.))
            .flex()
            .flex_col()
            .child(
                div()
                    .pl(px(7.))
                    .text_size(px(11.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .line_height(px(17.))
                    .text_color(theme::text_dim())
                    .child(title),
            )
            .child(self.row(div().w_full().flex_1(), ids))
    }

    /// Panics if the ID is unknown or does not name a choice.
    pub fn tabs(&self, frame: Div, id: u16) -> Div {
        self.each_item(frame.flex().gap(px(3.)), id, |label, on| {
            button(label, on)
                .relative()
                .flex_1()
                .h_full()
                .when(on, |d| d.children(self.mark(id)))
                .when(!on, |d| d.hover(|s| s.bg(theme::control_hover())))
        })
    }

    /// A face for each item of a choice, which a press chooses. The chosen one is the stop for Tab.
    /// Panics if the ID is unknown or does not name a choice.
    pub fn each_item(&self, frame: Div, id: u16, face: impl Fn(&'static str, bool) -> Div) -> Div {
        self.each_item_of(frame, id, usize::MAX, |_, label, on| face(label, on))
    }

    /// The same for the first `count` items, with the place of each for a button that has its own
    /// picture. A later one is there only while it is chosen, such as one that says what other
    /// numbers have made and that nobody can choose.
    pub fn each_item_of(
        &self,
        frame: Div,
        id: u16,
        count: usize,
        face: impl Fn(usize, &'static str, bool) -> Div,
    ) -> Div {
        let items = self.parameter(id).items().expect("tabs need a choice");
        if !self.is_asked() {
            self.stops.rows.borrow_mut().insert(id);
        }
        let p = self.parameter(id);
        let open = p.item(self.value(id));
        let items = items.iter().enumerate();
        let items = items.filter(|(i, _)| *i < count || *i == open);
        frame.children(items.map(|(i, &label)| {
            let label = text::item_of(p, label);
            self.target(face(i, label, open == i), Target::Tab(id, i))
        }))
    }

    pub fn panel(&self, frame: Div, extent: Size<Pixels>) -> Div {
        let menu = self.choices.as_ref().map(|open| self.menu(open, extent));
        // Not below what lies on the knobs.
        let menu = menu.map(|menu| match self.places.is_some() {
            true => deferred(menu).into_any_element(),
            false => menu.into_any_element(),
        });
        frame
            .children(menu)
            .children(self.floating_editor(extent).map(deferred))
            .children(self.tracker())
            .child(self.focus_guard())
    }
}
pub fn button(text: impl Into<gpui::SharedString>, lit: bool) -> Div {
    centered()
        .rounded(px(5.))
        .bg(if lit {
            theme::accent_soft()
        } else {
            theme::control()
        })
        .text_color(if lit { theme::accent() } else { theme::text() })
        .cursor_pointer()
        .child(text.into())
}

pub fn circle(w: &mut Window, at: Pos, r: f32, color: Hsla) {
    let b = Rect::centered_at(at, size(px(r * 2.), px(r * 2.)));
    w.paint_quad(fill(b, color).corner_radii(px(r)));
}

/// Where something is around the middle of a knob, from 0 at the bottom left to 1 at the bottom
/// right.
pub fn around(b: Rect, unit: f32, radius: f32) -> Pos {
    let (sin, cos) = (std::f32::consts::PI * (0.75 + 1.5 * unit)).sin_cos();
    b.center() + point(px(radius * cos), px(radius * sin))
}

/// A knob as wide as `b` with an arc as thick as `line`.
pub fn ring(b: Rect, unit: f32, line: f32, w: &mut Window) {
    let at = |t: f32, r: f32| around(b, t, r);
    let radius = f32::from(b.size.width) * 0.5 - line * 0.5 - 1.;
    let body = radius - line * 0.5 - 2.;
    circle(w, b.center(), body, theme::control());
    for (end, color) in [
        (1., theme::text_dim().opacity(0.38)),
        (unit, theme::accent()),
    ] {
        if end > 0. {
            path(
                w,
                (0..=48).map(|i| at(end * i as f32 / 48., radius)),
                line,
                color,
            );
        }
    }
    let hand = [at(unit, body * 0.4), at(unit, body - 1.)];
    path(w, hand, line * 2. / 3., theme::text());
}

pub fn area(x: f32, y: f32, w: f32, h: f32) -> Div {
    div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h))
}

pub fn centered() -> Div {
    div().flex().items_center().justify_center()
}
