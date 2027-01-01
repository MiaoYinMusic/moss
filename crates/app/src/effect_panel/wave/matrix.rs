//! All modulations in a list, a line for each: what moves which knob, and how far. The last line is
//! for a new one.

use super::*;
use crate::presenters::wave_synth::{FIRST_AMOUNT, amount_text};
use gpui::{ScrollStrategy, UniformListScrollHandle, uniform_list};
use moss_project_session::wave_synth::is_centred;

/// The card, and where the list begins in it.
const CARD: Frame = (12., 44., 1040., 616.);
const HEADER: f32 = 38.;
const LINE: f32 = 48.;
/// So many lines have room.
const ROOM: f32 = 12. * LINE;
/// The columns: where each begins and how wide it is.
const COLUMNS: [(f32, f32); 6] = [
    (28., 180.),
    (240., 180.),
    (440., 270.),
    (724., 108.),
    (844., 128.),
    (986., 26.),
];
/// The bar of an amount.
const BAR: f32 = 200.;
/// A line of a menu, and how wide it is.
const ITEM: f32 = 26.;
const WIDTH: f32 = 150.;
/// So many lines have room below each other.
const DEEP: usize = 22;

/// A source and a target.
pub(in crate::effect_panel) type Pair = (usize, usize);

/// What a line has, from left to right.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd)]
pub(super) enum Column {
    #[default]
    Source,
    Target,
    Amount,
    Direction,
    Via,
    /// Takes a pair off, or makes the new one.
    Last,
}

impl Column {
    const ALL: [Self; 6] = [
        Self::Source,
        Self::Target,
        Self::Amount,
        Self::Direction,
        Self::Via,
        Self::Last,
    ];

    /// For the ids of its places.
    fn name(self) -> &'static str {
        ["source", "target", "amount", "direction", "via", "last"][self as usize]
    }

    /// The next one to the left or to the right. The line for a new pair has no value.
    fn beside(self, back: bool, is_new: bool) -> Self {
        let all = Self::ALL.into_iter();
        let mut all = all.filter(|it| !is_new || *it < Self::Amount || *it == Self::Last);
        match back {
            true => all.rfind(|it| *it < self),
            false => all.find(|it| *it > self),
        }
        .unwrap_or(self)
    }
}

/// What the list shows beside the project.
#[derive(Default)]
pub(in crate::effect_panel) struct Matrix {
    /// The line that the keys are for, and the place in it. `None` inside is the last line.
    pub(super) marked: Option<(Option<Pair>, Column)>,
    /// What the last line has so far.
    new: (Option<usize>, Option<usize>),
    scroll: UniformListScrollHandle,
    rail: widgets::Rail,
}

#[cfg(test)]
impl Matrix {
    pub fn marked_pair(&self) -> Option<Pair> {
        self.marked?.0
    }
}

/// Something that a menu chooses. Without a pair, it is for the new one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::effect_panel) enum Cell {
    Source(Option<Pair>),
    Target(Option<Pair>),
    Via(Pair),
}

enum Entry {
    Title(&'static str),
    Item(usize),
    Gap,
}

impl Cell {
    fn columns(self) -> Vec<Vec<Entry>> {
        match self {
            Self::Target(_) => targets(),
            Self::Source(_) => sources(0),
            Self::Via(_) => {
                let mut columns = sources(1);
                columns[0].splice(0..0, [Entry::Item(0), Entry::Gap]);
                columns
            }
        }
    }

    /// Its items as the keys go through them, and how many are beside each other.
    pub(super) fn items(self) -> (Vec<Option<usize>>, usize) {
        let columns = self.columns();
        let deep = columns.iter().map(Vec::len).max().unwrap_or(0);
        let mut items = Vec::new();
        for row in 0..deep {
            items.extend(columns.iter().map(|column| match column.get(row) {
                Some(Entry::Item(item)) => Some(*item),
                _ => None,
            }));
        }
        (items, columns.len())
    }
}

/// The envelopes, the LFOs, the macros and the others, counted from here.
fn sources(first: usize) -> Vec<Vec<Entry>> {
    let kinds = [0..3, 3..7, 7..11, 11..SOURCES.len()];
    let column = |kind: std::ops::Range<usize>| kind.map(|n| Entry::Item(n + first)).collect();
    kinds.map(column).into()
}

/// The targets below the names of their groups, which stay together.
fn targets() -> Vec<Vec<Entry>> {
    let mut groups: Vec<(&str, Vec<usize>)> = Vec::new();
    for (target, id) in TARGETS.iter().enumerate() {
        let name = parameter(*id).group;
        match groups.iter_mut().find(|group| group.0 == name) {
            Some(group) => group.1.push(target),
            None => groups.push((name, vec![target])),
        }
    }
    let mut columns: Vec<Vec<Entry>> = vec![Vec::new()];
    for (name, targets) in groups {
        if columns
            .last()
            .is_some_and(|it| it.len() + targets.len() + 1 > DEEP)
        {
            columns.push(Vec::new());
        }
        if let Some(column) = columns.last_mut() {
            let title = (!name.is_empty()).then_some(Entry::Title(name));
            column.extend(title);
            column.extend(targets.into_iter().map(Entry::Item));
        }
    }
    columns
}

/// A cell with the face of a button.
fn filled(cell: Stateful<Div>) -> Stateful<Div> {
    look::raised(cell).bg(theme::control())
}

impl Panel {
    /// The pairs from top to bottom, and `None` for the last line.
    fn lines(&self) -> Vec<Option<Pair>> {
        let all = self.data.wave.modulations.iter();
        let mut all: Vec<_> = all.map(|m| (m.source, m.target)).collect();
        all.sort_by_key(|(source, target)| (*target, *source));
        all.into_iter().map(Some).chain([None]).collect()
    }

    /// Marks a line and brings it into view.
    fn mark_line(&mut self, line: Option<Pair>, column: Column, cx: &mut Context<Self>) {
        self.matrix.marked = Some((line, column));
        let mut lines = self.lines();
        if !lines.contains(&line) {
            // It comes with the next picture.
            lines.push(line);
            lines.sort_by_key(|line| line.map_or((usize::MAX, 0), |(s, t)| (t, s)));
        }
        if let Some(place) = lines.iter().position(|it| *it == line) {
            let scroll = &self.matrix.scroll;
            scroll.scroll_to_item(place, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    /// Gives a line another source or target. If the pair is there already, its line is marked
    /// instead, and nothing changes.
    fn put_pair(&mut self, old: Option<Pair>, new: Pair, column: Column, cx: &mut Context<Self>) {
        let is_there = self.modulation(new.0, new.1).is_some();
        match old {
            _ if is_there => {}
            Some(old) => cx.emit(PanelEvent::Reassign {
                slot: self.data.slot,
                old,
                new,
            }),
            None => {
                let first = Modulation {
                    source: new.0,
                    target: new.1,
                    amount: FIRST_AMOUNT,
                    both: is_centred(new.0),
                    via: None,
                };
                self.assign(first, cx);
            }
        }
        if old.is_none() {
            self.matrix.new = (None, None);
        }
        self.mark_line(Some(new), column, cx);
    }

    pub(super) fn choose_cell(&mut self, cell: Cell, item: usize, cx: &mut Context<Self>) {
        match cell {
            Cell::Source(None) => self.matrix.new.0 = Some(item),
            Cell::Target(None) => self.matrix.new.1 = Some(item),
            Cell::Source(Some(old)) => {
                self.put_pair(Some(old), (item, old.1), Column::Source, cx);
            }
            Cell::Target(Some(old)) => {
                self.put_pair(Some(old), (old.0, item), Column::Target, cx);
            }
            Cell::Via((source, target)) => {
                if let Some(now) = self.modulation(source, target) {
                    let via = item.checked_sub(1);
                    self.assign(Modulation { via, ..now }, cx);
                }
            }
        }
    }

    /// What a press or Return does in this place.
    fn use_cell(
        &mut self,
        line: Option<Pair>,
        column: Column,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mark_line(line, column, cx);
        let now = line.and_then(|(source, target)| self.modulation(source, target));
        let cell = match (column, line, now) {
            (Column::Source, ..) => Cell::Source(line),
            (Column::Target, ..) => Cell::Target(line),
            (Column::Via, Some(pair), _) => Cell::Via(pair),
            (Column::Direction, _, Some(now)) => {
                return self.assign(
                    Modulation {
                        both: !now.both,
                        ..now
                    },
                    cx,
                );
            }
            (Column::Amount, Some(pair), Some(_)) => {
                let Some(amounts) = self.amounts.clone() else {
                    return;
                };
                let id = modulation::amount_id(pair.0, pair.1);
                return amounts.update(cx, |p, cx| p.type_value(id, w, cx));
            }
            (Column::Last, Some(pair), _) => return self.remove_line(pair, cx),
            (Column::Last, None, _) => {
                if let (Some(source), Some(target)) = self.matrix.new {
                    self.put_pair(None, (source, target), Column::Amount, cx);
                }
                return;
            }
            _ => return,
        };
        // Below its place.
        let place = self.lines().iter().position(|it| *it == line);
        let scrolled = self.matrix.scroll.0.borrow().base_handle.offset().y;
        let y = CARD.1 + HEADER + LINE * (place.unwrap_or(0) + 1) as f32 - 9.;
        let at = point(px(CARD.0 + COLUMNS[column as usize].0), px(y) + scrolled);
        let chosen = match (cell, line, now) {
            (Cell::Source(_), Some((source, _)), _) => Some(source),
            (Cell::Target(_), Some((_, target)), _) => Some(target),
            (Cell::Via(_), _, Some(now)) => Some(now.via.map_or(0, |via| via + 1)),
            (Cell::Source(_), ..) => self.matrix.new.0,
            (Cell::Target(_), ..) => self.matrix.new.1,
            _ => None,
        };
        let marked = cell
            .items()
            .0
            .iter()
            .position(|it| it.is_some() && *it == chosen);
        self.open_menu(menus::Of::Matrix(cell, at), marked, cx);
    }

    fn remove_line(&mut self, pair: Pair, cx: &mut Context<Self>) {
        let lines = self.lines();
        // The keys go on with the line that takes its place.
        let next = lines.iter().position(|it| *it == Some(pair));
        let next = next
            .and_then(|place| lines.get(place + 1).copied())
            .flatten();
        self.matrix.marked = Some((next, Column::Source));
        cx.emit(PanelEvent::Unassign {
            slot: self.data.slot,
            pair,
        });
        cx.notify();
    }

    /// Marks a line with a key.
    fn step_to(&mut self, place: usize, column: Column, cx: &mut Context<Self>) {
        self.reveal.want(Some(format!("line-{place}")));
        self.mark_line(self.lines()[place], column, cx);
    }

    /// Returns false for a key that does nothing here.
    pub(super) fn matrix_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if event.keystroke.modifiers.modified() {
            return false;
        }
        let lines = self.lines();
        let marked = self.matrix.marked;
        let place = marked.and_then(|(line, _)| lines.iter().position(|it| *it == line));
        let (line, column) = marked.unwrap_or_default();
        match event.keystroke.key.as_str() {
            "down" => {
                let next = place.map_or(0, |place| (place + 1).min(lines.len() - 1));
                self.step_to(next, column, cx);
            }
            "up" => {
                let next = place.map_or(lines.len() - 1, |place| place.saturating_sub(1));
                self.step_to(next, column, cx);
            }
            "left" | "right" if let Some(place) = place => {
                let back = event.keystroke.key == "left";
                self.step_to(place, column.beside(back, line.is_none()), cx);
            }
            "enter" if place.is_some() && !widgets::is_held(event, cx) => {
                self.use_cell(line, column, w, cx);
                self.show_mark();
            }
            "backspace" | "delete" if !widgets::is_held(event, cx) => {
                if let (Some(_), Some(pair)) = (place, line) {
                    self.remove_line(pair, cx);
                }
            }
            "left" | "right" | "enter" | "backspace" | "delete" => {}
            _ => return false,
        }
        true
    }

    pub(super) fn matrix(&self, body: Div, cx: &Context<Self>) -> Div {
        let titles = [
            t!("Source"),
            t!("Target"),
            t!("Amount"),
            t!("Direction"),
            t!("Via"),
        ];
        let titles = titles.into_iter().zip(COLUMNS).map(|(title, (x, width))| {
            let title = div().truncate().child(title);
            area(x, 11., width, 16.).child(title.text_color(theme::text_dim()))
        });
        let count = self.data.wave.modulations.len() + 1;
        let lines = cx.processor(|p, range: std::ops::Range<usize>, _, cx| {
            let lines = p.lines();
            let lines = range.filter_map(|n| Some(p.line(n, *lines.get(n)?, cx)));
            lines.collect::<Vec<_>>()
        });
        let list = uniform_list("matrix", count, lines).track_scroll(&self.matrix.scroll);
        let list = area(0., HEADER, CARD.2, ROOM).child(list.size_full());
        // Without it nobody sees that there are more lines, with the one for a new pair at the end.
        let rail = area(CARD.2 - 14., HEADER, 10., ROOM);
        let rail = rail.child((self.matrix.rail).draw(&self.matrix.scroll.0.borrow().base_handle));
        let page = look::lit(card(CARD, t!("Matrix")));
        body.child(page.children(titles).child(list).child(rail))
            .children(self.matrix_menu(cx))
    }

    /// A place of a line that a press uses.
    fn cell(
        &self,
        (n, line): (usize, Option<Pair>),
        column: Column,
        label: String,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let id = format!("matrix-{}-{n}", column.name());
        let is_marked = self.matrix.marked == Some((line, column));
        named(div(), id, label)
            .flex()
            .items_center()
            .rounded(px(5.))
            .cursor_pointer()
            .border_1()
            .border_color(match is_marked {
                true => theme::accent(),
                false => gpui::transparent_black(),
            })
            .hover(|s| s.bg(theme::control_hover()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |p, _, w, cx| p.use_cell(line, column, w, cx)),
            )
    }

    fn line(&self, n: usize, line: Option<Pair>, cx: &Context<Self>) -> Div {
        let at = |column: Column| {
            let (x, width) = COLUMNS[column as usize];
            area(x - 8., 12., width, 24.)
        };
        let cell = |column, label| self.cell((n, line), column, label, cx);
        let is_marked = self.matrix.marked.is_some_and(|marked| marked.0 == line);
        let divider = area(14., 0., CARD.2 - 28., 1.).bg(theme::divider());
        let arrow = area(212., 16., 16., 16.);
        let row = div().relative().w_full().h(px(LINE)).child(divider);
        let row = row.children(self.reveal.mark(&format!("line-{n}")));
        let row = row.child(arrow.child(icon(Icon::OneWay, 16., theme::text_dim())));
        let behind = area(6., 3., CARD.2 - 12., LINE - 5.).rounded(px(6.));
        let row = row.when(is_marked, |row| {
            row.child(behind.bg(theme::accent().opacity(0.08)))
        });
        let modulation = line.and_then(|(source, target)| self.modulation(source, target));
        let Some(m) = modulation else {
            let new = self.matrix.new;
            let field = |column, title: &'static str, chosen: Option<String>| {
                let dim = theme::text_dim();
                let color = if chosen.is_some() { theme::text() } else { dim };
                let text = chosen.unwrap_or_else(|| title.into());
                let face = cell(column, text.clone())
                    .px(px(10.))
                    .map(filled)
                    .text_color(color)
                    .child(div().flex_1().min_w_0().truncate().child(text));
                at(column).child(face.child(icon(Icon::TriangleDown, 12., dim)))
            };
            let source = new.0.map(|source| self.source_name(source));
            let target = new.1.and_then(|target| knob_title(TARGETS[target]));
            let can_add = new.0.is_some() && new.1.is_some();
            let color = match can_add {
                true => theme::text(),
                false => theme::text_dim(),
            };
            let add = cell(Column::Last, t!("Add").into())
                .justify_center()
                .gap(px(6.))
                .map(filled)
                .text_color(color)
                .child(icon(Icon::Plus, 13., color))
                .child(t!("Add"));
            let (x, width) = COLUMNS[Column::Direction as usize];
            return row
                .child(field(Column::Source, t!("Source"), source))
                .child(field(Column::Target, t!("Target"), target))
                .child(area(x - 8., 12., width, 24.).child(add));
        };
        let color = source_color(m.source);
        let name = self.source_name(m.source);
        let own = words::text("", SOURCES[m.source]);
        // A macro that somebody has named has both names.
        let given = (name != own).then(|| name.clone());
        let source = cell(Column::Source, name.clone())
            .pl(px(24.))
            .gap(px(9.))
            .child(div().flex_none().text_color(color).child(own))
            .children(given.map(|given| div().min_w_0().truncate().child(given)));
        let grip = area(8., 6., 7., 12.);
        let grip = grip.child(self.grip(&format!("line-{n}"), m.source, cx));
        let target = knob_title(TARGETS[m.target]).unwrap_or_default();
        let pair = t!(
            "{source} to {target}",
            source = name,
            target = target.clone()
        );
        let to = cell(Column::Target, target.clone()).px(px(8.));
        let to = to.child(div().truncate().child(target));
        let (sign, text) = match m.both {
            true => (Icon::ZoomHorizontal, t!("Both Ways")),
            false => (Icon::OneWay, t!("One Way")),
        };
        let direction = cell(Column::Direction, text.into())
            .justify_center()
            .gap(px(6.))
            .map(filled)
            .child(icon(sign, 14., theme::text()))
            .child(text);
        let via = m.via.map(|via| self.source_name(via));
        let via_color = m.via.map_or(theme::text_dim(), source_color);
        let via = via.unwrap_or_else(|| t!("Off").into());
        let through = cell(Column::Via, via.clone())
            .px(px(8.))
            .map(filled)
            .text_color(via_color)
            .child(div().flex_1().min_w_0().truncate().child(via))
            .child(icon(Icon::TriangleDown, 12., theme::text_dim()));
        let remove = cell(Column::Last, t!("Remove {pair}", pair))
            .justify_center()
            .child(icon(Icon::Close, 13., theme::text_dim()));
        row.child(at(Column::Source).child(source).child(grip))
            .child(at(Column::Target).child(to))
            .child(at(Column::Amount).child(self.amount(n, m, pair, cx)))
            .child(at(Column::Direction).child(direction))
            .child(at(Column::Via).child(through))
            .child(at(Column::Last).child(remove))
    }

    /// A bar that a hand pulls, and its number.
    fn amount(&self, n: usize, m: Modulation, pair: String, cx: &Context<Self>) -> Div {
        let Some(amounts) = &self.amounts else {
            return div();
        };
        let id = modulation::amount_id(m.source, m.target);
        let params = amounts.read(cx);
        let color = source_color(m.source);
        let bar = canvas(
            |_, _, _| (),
            move |b: Rect, (), w, _| {
                let at = |amount: f32| {
                    let x = b.left() + px(4.) + px(BAR * (0.5 + 0.005 * amount));
                    point(x, b.center().y)
                };
                let line = |w: &mut Window, from: Pos, to: Pos, high: f32, color: Hsla| {
                    let line = Rect::from_corners(from, to);
                    let line = Rect::centered_at(line.center(), size(line.size.width, px(high)));
                    w.paint_quad(gpui::fill(line, color).corner_radii(px(high * 0.5)));
                };
                line(w, at(-100.), at(100.), 6., theme::lcd());
                let amount = m.amount as f32;
                let [from, to] = match m.both {
                    true => [-0.5 * amount, 0.5 * amount],
                    false => [0., amount],
                };
                let (left, right) = (from.min(to), from.max(to));
                line(w, at(left), at(right), 6., color);
                let middle = Rect::centered_at(at(0.), size(px(1.5), px(14.)));
                w.paint_quad(gpui::fill(middle, theme::text()));
                let ends = [Some(to), m.both.then_some(from)];
                for end in ends.into_iter().flatten() {
                    dot(w, at(end), 4., color);
                }
            },
        );
        let is_marked = self.matrix.marked == Some((Some((m.source, m.target)), Column::Amount));
        let grabbed = amounts.clone();
        let bar = area(0., 0., BAR + 8., 24.).child(bar.size_full());
        let id_text = format!("matrix-{}-{n}", Column::Amount.name());
        let selector = id_text.clone();
        let handle = div()
            .absolute()
            .inset_0()
            .rounded(px(5.))
            .border_1()
            .border_color(match (params.hand(id), is_marked) {
                (Some(_), _) => theme::other_hand(),
                (None, true) => theme::accent(),
                (None, false) => gpui::transparent_black(),
            })
            .id(gpui::SharedString::from(id_text.clone()))
            .debug_selector(move || selector.clone())
            .accessibility_id(id_text.clone())
            .role(gpui::Role::Slider)
            .aria_label(pair.clone())
            .aria_value(amount_text(m.amount))
            .aria_numeric_value(m.amount)
            .aria_min_numeric_value(-100.)
            .aria_max_numeric_value(100.)
            .when_some(params.description(&[id]), |handle, description| {
                handle.aria_description(description)
            })
            .cursor(CursorStyle::ResizeLeftRight)
            // The wheel is for the list.
            .on_any_mouse_down(cx.listener(move |p, e: &MouseDownEvent, w, cx| {
                p.mark_line(Some((m.source, m.target)), Column::Amount, cx);
                let pull = Pull::new(format!("amount-{id}"), Some((id, BAR)), None);
                grabbed.update(cx, |p, cx| p.grab(pull, e, w, cx));
            }));
        let number = match params.editor(id) {
            Some(editor) => editor,
            None => div()
                .font_weight(FontWeight::MEDIUM)
                .child(amount_text(m.amount)),
        };
        div()
            .relative()
            .size_full()
            .child(bar)
            .child(widgets::findable(handle, id_text, pair))
            .child(
                area(BAR + 14., 0., 56., 24.)
                    .flex()
                    .items_center()
                    .child(number),
            )
            .children(
                params
                    .hand_tag(id)
                    .map(|tag| tag.absolute().top(px(-6.)).left(px(0.))),
            )
            .children(params.mark(id))
    }

    /// The menu of a place in the list, if one is open.
    fn matrix_menu(&self, cx: &Context<Self>) -> Option<gpui::Deferred> {
        let menu = self.menu.as_ref()?;
        let menus::Of::Matrix(cell, at) = menu.of else {
            return None;
        };
        let columns = cell.columns();
        let beside = columns.len();
        let deep = columns.iter().map(Vec::len).max().unwrap_or(0);
        let mut lines = Vec::new();
        for (column, entries) in columns.into_iter().enumerate() {
            for (row, entry) in entries.into_iter().enumerate() {
                let place = area(
                    6. + WIDTH * column as f32,
                    6. + ITEM * row as f32,
                    WIDTH - 4.,
                    ITEM - 1.,
                );
                lines.push(match entry {
                    Entry::Gap => continue,
                    Entry::Title(name) => {
                        let title = div().px(px(8.)).pt(px(7.)).text_size(px(11.));
                        let title = title.text_color(theme::text_dim());
                        place.child(title.child(group_name(name)))
                    }
                    Entry::Item(item) => {
                        let (name, color) = self.item(cell, item);
                        let line = self.menu_line(format!("item-{item}"), name.clone(), item, cx);
                        let line = line.child(div().truncate().child(name)).text_color(color);
                        place.child(menu.keys.line(row * beside + column, line))
                    }
                });
            }
        }
        let wide = WIDTH * beside as f32 + 8.;
        let high = ITEM * deep as f32 + 12.;
        // Where there is room, below its place.
        let x = f32::from(at.x).min(SIZE.0 - wide - 12.);
        let y = f32::from(at.y).min(SIZE.1 - high - 8.);
        let menu = self.menu_box((x, y, wide, high), cx);
        Some(gpui::deferred(menu.children(lines)))
    }

    /// The name of an item in a menu, and its colour.
    fn item(&self, cell: Cell, item: usize) -> (String, Hsla) {
        let source = |source| (self.source_name(source), source_color(source));
        match (cell, item) {
            (Cell::Target(_), item) => {
                let name = name_of(parameter(TARGETS[item]));
                (name.into(), theme::text())
            }
            (Cell::Source(_), item) => source(item),
            (Cell::Via(_), 0) => (t!("Off").into(), theme::text()),
            (Cell::Via(_), item) => source(item - 1),
        }
    }
}
