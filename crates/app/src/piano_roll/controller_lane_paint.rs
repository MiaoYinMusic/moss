//! How the strip below the notes looks: its menu, its events, and what is written next
//! to the pointer.

use std::ops::Range;

use gpui::{ContentMask, Div, MouseDownEvent, div, fill};

use super::controller_lane::{MARGIN, Menu, Under};
use super::controllers::{self, PEDAL};
use super::pedal::{Edge, Press};
use super::*;
use crate::commands;
use crate::musical_time::Position;
use crate::widgets::editor_paint::{label, rect};
use crate::widgets::{Floating, MenuLine, Menus};
use crate::{widgets, widgets::theme};

const DOT: f32 = 7.0;
/// Dots closer than this would be a worm.
const APART: f32 = 5.0;

/// As for the automation of a track.
fn colour(kind: ControlKind) -> Hsla {
    match kind {
        ControlKind::Controller(7) => theme::cycle(),
        ControlKind::Controller(10) => theme::accent(),
        _ => theme::track(4).wave,
    }
}

impl PianoRoll {
    pub(super) fn toggle_strip(&mut self, cx: &mut Context<Self>) {
        self.cancel(cx);
        self.leave_strip();
        let old = f32::from(self.areas.lanes.size.height);
        self.strip.is_open = !self.strip.is_open;
        let by = match self.strip.is_open {
            true => -self.strip.height,
            false => self.areas.strip.size.height.into(),
        };
        // What is in the middle stays there.
        let mut extent = self.extent();
        extent.height = old + by;
        self.viewport.pan(0.0, by / 2.0, extent);
        cx.notify();
    }

    /// How many things are selected there. Two events of a pedal are one press.
    pub(super) fn selected_in_strip(&self) -> usize {
        match self.strip.active() {
            Some(PEDAL) => {
                let presses = self.strip.presses.iter();
                presses.filter(|press| self.strip.has_press(press)).count()
            }
            Some(_) => self.strip.selected.len(),
            None => 0,
        }
    }

    // ---- menus -----------------------------------------------------------

    /// The same actions as for the notes, where they mean something here.
    pub(super) fn with_strip_actions(&self, view: Div, cx: &Context<Self>) -> Div {
        use super::paint::note_action;
        let has_selection = !self.strip.selected.is_empty();
        view.when(!self.strip.events.is_empty(), |v| {
            v.on_action(note_action::<commands::SelectAll>(cx))
                .on_action(note_action::<commands::PreviousRegion>(cx))
                .on_action(note_action::<commands::NextRegion>(cx))
        })
        .when(has_selection, |v| {
            v.on_action(note_action::<commands::Copy>(cx))
        })
        .when(has_selection && self.editable(), |v| {
            v.on_action(note_action::<commands::Cut>(cx))
                .on_action(note_action::<commands::NudgeLeft>(cx))
                .on_action(note_action::<commands::NudgeRight>(cx))
                .on_action(note_action::<commands::DeleteSelection>(cx))
        })
    }

    /// The button at the left that says what the strip shows.
    pub(super) fn strip_header(&self, cx: &Context<Self>) -> Option<Div> {
        if !self.strip.is_open || self.content.is_none() {
            return None;
        }
        const ID: &str = "roll-strip";
        let name = (self.strip.kind).map_or(t!("Velocity").into(), controllers::shown_name);
        let button = div()
            .id(ID)
            .debug_selector(|| ID.to_owned())
            .relative()
            // A long name takes two lines instead of covering the events.
            .max_w(px(KEY_WIDTH - 4.0))
            .px(px(4.0))
            .py(px(2.0))
            .flex()
            .items_center()
            .gap(px(3.0))
            .rounded(px(5.0))
            .text_size(px(11.0))
            .line_height(px(13.0))
            .cursor_pointer()
            .when(matches!(self.strip.menu, Some(Menu::Kinds)), |button| {
                button.bg(theme::control_hover())
            })
            .hover(|style| style.bg(theme::control_hover()))
            .child(div().min_w_0().line_clamp(2).child(name.clone()))
            .child(div().flex_none().child(widgets::chevron()))
            .tooltip(widgets::tip(t!("Choose velocity or a controller")))
            // It is no press in the strip.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|r, _, window, cx| {
                r.focus.focus(window, cx);
                r.cancel(cx);
                r.strip.menu = Some(Menu::Kinds);
                cx.notify();
            }));
        let area = div()
            .absolute()
            .left_0()
            .bottom_0()
            .w(px(KEY_WIDTH))
            .h(px(self.strip.height))
            .pt(px(5.0))
            .pl(px(3.0))
            .flex()
            .flex_col()
            .items_start();
        Some(area.child(widgets::findable(button, ID, name)))
    }

    pub(super) fn open_strip_commands(
        &mut self,
        kind: ControlKind,
        at: Pt,
        pick: bool,
        cx: &mut Context<Self>,
    ) {
        self.cancel(cx);
        self.selected.clear();
        self.strip.is_active = true;
        // Beside the events, the selection stays: they are easy to miss.
        if pick {
            let events = match self.under_strip(kind, at) {
                Under::Event(event) => vec![event],
                Under::Press(press, _) => press.events,
                Under::Line | Under::Nothing => Vec::new(),
            };
            if !events.is_empty() && !events.iter().any(|c| self.strip.selected.contains(&c.id)) {
                self.strip.selected = events.iter().map(|c| c.id).collect();
            }
        }
        self.strip.menu = Some(Menu::Commands(at));
        cx.notify();
    }

    pub(super) fn strip_menu(&self, cx: &Context<Self>) -> Option<Div> {
        let menu = self.strip.menu.as_ref()?;
        let mut rows = self.menu_rows(cx);
        if rows.is_empty() {
            return None;
        }
        let at = match menu {
            Menu::Kinds => {
                let commands = self.lines_for_all().len();
                if commands > 0 {
                    let line = div().my_1().h(px(1.0)).bg(theme::divider());
                    rows.insert(rows.len() - commands, line.id("roll-line"));
                }
                let corner = point(self.areas.keys.left(), self.areas.strip.top());
                corner + point(px(6.0), px(0.0))
            }
            Menu::Commands(at) => *at,
        };
        let list = div()
            .min_w(px(150.0))
            .p_1()
            .floating()
            .occlude()
            .children(rows);
        let close = cx.listener(|r, _: &MouseDownEvent, _, cx| r.cancel(cx));
        Some(widgets::popup_at(at, list, close))
    }

    pub(super) fn strip_lines(&self, menu: &Menu) -> Vec<MenuLine<Self>> {
        match menu {
            Menu::Kinds => {
                let mut lines = self.lines_of_kinds();
                lines.extend(self.lines_for_all());
                lines
            }
            Menu::Commands(_) => self.lines_for_selection(),
        }
    }

    fn lines_of_kinds(&self) -> Vec<MenuLine<Self>> {
        let used = self.kinds_in_region();
        let line = |kind: Option<ControlKind>| {
            let english = kind.map_or(n!("Velocity").0.into(), controllers::name);
            let name = kind.map_or(t!("Velocity").into(), controllers::shown_name);
            let is_used = match kind {
                Some(kind) => used.contains(&kind),
                None => !self.notes.sorted.is_empty(),
            };
            let id = format!("roll-show-{}", english.to_lowercase().replace(' ', "-"));
            let is_shown = self.strip.kind == kind;
            let mut line = MenuLine::new(id, name, is_shown, move |r: &mut Self, _, cx| {
                r.show_in_strip(kind, cx);
            });
            line.end = is_used.then(|| div().size(px(5.0)).rounded_full().bg(theme::accent()));
            line
        };
        let shown = self.strip.kind.iter().copied();
        let others: BTreeSet<_> = (used.iter().copied().chain(shown))
            .filter(|kind| !controllers::COMMON.contains(kind))
            .collect();
        let kinds = controllers::COMMON.into_iter().chain(others);
        std::iter::once(None)
            .chain(kinds.map(Some))
            .map(line)
            .collect()
    }

    /// What can be done with all events of this kind.
    fn lines_for_all(&self) -> Vec<MenuLine<Self>> {
        let Some(kind) = self.strip.kind else {
            return Vec::new();
        };
        // A press can reach over the whole region without an event in it.
        let is_empty = self.strip.events.is_empty() && self.strip.presses.is_empty();
        if is_empty || !self.editable() {
            return Vec::new();
        }
        let controller = controllers::shown_name(kind);
        let delete = t!("Delete All {controller}", controller);
        let thin = t!("Thin Out {controller}", controller);
        vec![
            command("roll-delete-all", delete, move |r, cx| {
                r.delete_all_controls(kind, cx);
            }),
            command("roll-thin-out", thin, move |r, cx| {
                r.thin_out_controls(kind, cx);
            }),
        ]
    }

    fn lines_for_selection(&self) -> Vec<MenuLine<Self>> {
        let Some(kind) = self.strip.kind else {
            return Vec::new();
        };
        let has_selection = !self.strip.selected.is_empty();
        let can_edit = has_selection && self.editable();
        let mut lines = Vec::new();
        if can_edit {
            lines.push(command("roll-cut", t!("Cut").into(), move |r, cx| {
                r.copy_controls(kind, cx);
                r.delete_controls(kind, n!("Cut"), cx);
            }));
        }
        if has_selection {
            lines.push(command("roll-copy", t!("Copy").into(), move |r, cx| {
                r.copy_controls(kind, cx);
            }));
        }
        if self.can_paste_controls() {
            lines.push(command("roll-paste", t!("Paste").into(), |r, cx| {
                r.paste_controls(cx);
            }));
        }
        if can_edit {
            lines.push(command("roll-delete", t!("Delete").into(), move |r, cx| {
                r.delete_controls(kind, n!("Delete"), cx);
            }));
        }
        lines.extend(self.lines_for_all());
        lines
    }

    pub(super) fn value_field(&self) -> Option<Div> {
        const WIDTH: f32 = 64.0;
        let (event, editor) = self.strip.field.as_ref()?;
        let area = self.areas.strip;
        let x = self.strip_x(event.tick) + px(DOT);
        let x = x.min(area.right() - px(WIDTH + 4.0)).max(area.left());
        let y = self.strip_y(event.kind, event.amount) - px(12.0);
        let y = y.min(area.bottom() - px(26.0)).max(area.top());
        let field = div()
            .absolute()
            .left(x - self.areas.keys.left())
            .top(y - self.areas.ruler.top())
            .w(px(WIDTH))
            .occlude()
            .child(editor.field.clone());
        Some(field)
    }

    // ---- the pointer -----------------------------------------------------

    pub(super) fn strip_cursor(
        &self,
        kind: ControlKind,
        p: Pt,
        m: Modifiers,
        cx: &App,
    ) -> Option<CursorStyle> {
        let drag = match self.gesture.as_ref().map(|g| &g.drag) {
            Some(Drag::Strip(drag)) => Some(drag),
            Some(_) => return None,
            None => None,
        };
        if let Some(drag) = drag {
            return match drag {
                StripDrag::Events { .. } | StripDrag::New { .. } | StripDrag::Presses { .. } => {
                    Some(CursorStyle::ClosedHand)
                }
                StripDrag::Edge { .. } => Some(CursorStyle::ResizeLeftRight),
                StripDrag::Course(_) | StripDrag::Hold { .. } => Some(CursorStyle::Crosshair),
                StripDrag::Band { .. } => None,
            };
        }
        if !self.editable() {
            return None;
        }
        let under = self.under_strip(kind, p);
        let draws = self.draws_in_strip(&under, m, cx);
        match under {
            _ if kind != PEDAL && draws => Some(CursorStyle::Crosshair),
            Under::Press(_, Some(_)) => Some(CursorStyle::ResizeLeftRight),
            Under::Press(_, None) | Under::Event(_) => Some(CursorStyle::OpenHand),
            Under::Line => Some(CursorStyle::PointingHand),
            Under::Nothing if draws => Some(CursorStyle::Crosshair),
            Under::Nothing => None,
        }
    }

    /// What is written next to the pointer during a drag.
    pub(super) fn strip_tag(&self, drag: &StripDrag, c: &RollContent) -> Option<String> {
        let kind = self.strip.kind?;
        let name = controllers::shown_name(kind);
        let position = |tick| Position::of(tick + c.offset, &c.bars, self.grid.division_length());
        let value = |amount| controllers::text(kind, amount);
        let hold = |range: Range<Ticks>| {
            let length = (range.end - range.start) / TICKS_PER_SHOWN_TICK;
            t!(
                "{controller}    {position}    Length {length} ticks",
                controller = name,
                position = position(range.start),
                length
            )
        };
        Some(match drag {
            StripDrag::Events {
                anchor, later, up, ..
            } => {
                let height = controllers::height(kind, anchor.amount) + up;
                let amount = match *up == 0.0 {
                    true => anchor.amount,
                    false => controllers::at_height(kind, height),
                };
                let at = position(anchor.tick + later);
                format!("{name}  {}    {at}", value(amount))
            }
            StripDrag::New { now, .. } => {
                format!("{name}  {}    {}", value(now.amount), position(now.tick))
            }
            StripDrag::Course(course) => {
                let at = self.tick(self.gesture.as_ref()?.now.x) as Ticks - c.offset;
                let under = course.range(..=at).next_back();
                let (_, (_, amount)) = under.or_else(|| course.first_key_value())?;
                format!("{name}  {}", value(*amount))
            }
            StripDrag::Presses { anchor, later, .. } => {
                let press = self.strip.presses.iter().find(|it| it.start == *anchor)?;
                hold(press.start + later..press.end + later)
            }
            StripDrag::Edge { press, edge, to } => hold(match edge {
                Edge::Start => *to..press.end,
                Edge::End => press.start..*to,
            }),
            StripDrag::Hold { now, .. } => hold(now.clone()),
            StripDrag::Band { .. } => return None,
        })
    }

    // ---- painting --------------------------------------------------------

    /// The value under the pointer, or else where the song is, below the name.
    pub(super) fn paint_scale(&self, window: &mut Window, cx: &mut App) {
        let Some(kind) = self.strip.kind.filter(|_| self.strip.is_open) else {
            return;
        };
        let area = self.areas.strip;
        let pointer = window.mouse_position();
        let tick = match area.contains(&pointer) {
            true => self.tick(pointer.x),
            false => self.playhead,
        };
        let tick = tick as Ticks - self.offset();
        if !self.region().contains(&tick) {
            return;
        }
        let events = self.shown_events(kind);
        let next = events.partition_point(|c| c.tick <= tick);
        let last = next.checked_sub(1).map(|i| events[i].amount);
        if let Some(amount) = last.or(self.strip.before) {
            // Below a name of two lines.
            let y = (area.top() + px(44.0)).min(area.bottom() - px(9.0));
            let x = self.areas.keys.left() + px(8.0);
            let text = controllers::text(kind, amount);
            label(window, cx, text, x, y, theme::text_dim());
        }
    }

    pub(super) fn paint_strip(&self, window: &mut Window) {
        let Some(kind) = self.strip.kind.filter(|_| self.strip.is_open) else {
            return;
        };
        let area = self.areas.strip;
        let events = self.shown_events(kind);
        window.with_content_mask(Some(ContentMask { bounds: area }), |window| {
            if let Some(middle) = controllers::middle(kind) {
                let y = self.strip_y(kind, middle);
                let line = Rect::new(point(area.left(), y), size(area.size.width, px(1.0)));
                rect(window, line, theme::text_dim().opacity(0.5));
            }
            if kind == PEDAL {
                let before = self.strip.before.unwrap_or(0.0);
                let presses = super::pedal::presses(&events, self.region(), before);
                for press in &presses {
                    self.paint_press(press, window);
                }
                self.paint_steps(kind, &events, window);
            } else {
                self.paint_steps(kind, &events, window);
                self.paint_dots(kind, &events, window);
            }
        });
    }

    /// The value holds until the next event, and the last one until the region ends.
    fn paint_steps(&self, kind: ControlKind, events: &[Control], window: &mut Window) {
        let area = self.areas.strip;
        let region = self.region();
        let base = match kind {
            ControlKind::PitchBend => self.strip_y(kind, 0.0),
            _ => area.bottom(),
        };
        let [left, right] = [area.left(), area.right()];
        let first = self.tick(left) as Ticks - self.offset();
        let last = self.tick(right) as Ticks - self.offset();
        // What is in force at the left edge, then all that can be seen.
        let start = events.partition_point(|c| c.tick <= first);
        let now = start.checked_sub(1).map(|i| events[i].amount);
        let mut now = now.or(self.strip.before).map(|it| self.strip_y(kind, it));
        let mut from = self.strip_x(region.start).max(left);
        let end = self.strip_x(region.end).min(right);
        let colour = colour(kind);
        let line = px(1.5);
        let hold = |from: Pixels, to: Pixels, y: Pixels, window: &mut Window| {
            let body = Rect::from_corners(point(from, y.min(base)), point(to, y.max(base)));
            rect(window, body, colour.opacity(0.16));
            let top = Rect::new(point(from, y - line / 2.0), size(to - from, line));
            rect(window, top, colour);
        };
        let mut events = events[start..].iter().peekable();
        while let Some(event) = events.next_if(|c| c.tick <= last && c.tick < region.end) {
            let x = window.pixel_snap(self.strip_x(event.tick));
            let mut y = self.strip_y(kind, event.amount);
            let (mut top, mut bottom) = (y.min(now.unwrap_or(y)), y.max(now.unwrap_or(y)));
            // Many events can share a pixel. One line says as much as all of them.
            while let Some(next) = events
                .next_if(|c| c.tick < region.end && window.pixel_snap(self.strip_x(c.tick)) == x)
            {
                y = self.strip_y(kind, next.amount);
                (top, bottom) = (top.min(y), bottom.max(y));
            }
            if let Some(now) = now {
                hold(from, x, now, window);
            }
            let jump = Rect::from_corners(
                point(x - line / 2.0, top - line / 2.0),
                point(x + line / 2.0, bottom + line / 2.0),
            );
            rect(window, jump, colour);
            (from, now) = (x, Some(y));
        }
        if let Some(now) = now {
            hold(from, end, now, window);
        }
    }

    fn paint_dots(&self, kind: ControlKind, events: &[Control], window: &mut Window) {
        let area = self.areas.strip;
        let mut last: Option<Pixels> = None;
        for event in events {
            let x = self.strip_x(event.tick);
            if x < area.left() - px(DOT) || x > area.right() + px(DOT) {
                continue;
            }
            // New ones are what somebody is about to make.
            let is_chosen = event.id.raw() == 0 || self.strip.selected.contains(&event.id);
            if !is_chosen && last.is_some_and(|last| x - last < px(APART)) {
                continue;
            }
            last = Some(x);
            let diameter = px(if is_chosen { DOT + 2.0 } else { DOT });
            let colour = match is_chosen {
                true => theme::text(),
                false => colour(kind),
            };
            let at = point(x, self.strip_y(kind, event.amount));
            let dot = Rect::centered_at(at, size(diameter, diameter));
            window.paint_quad(
                fill(dot, colour)
                    .corner_radii(diameter / 2.0)
                    .border_widths(px(1.0))
                    .border_color(theme::lcd()),
            );
        }
    }

    fn paint_press(&self, press: &Press, window: &mut Window) {
        let area = self.areas.strip;
        let (left, right) = (self.strip_x(press.start), self.strip_x(press.end));
        if right < area.left() || left > area.right() {
            return;
        }
        let bar = Rect::from_corners(
            point(left, area.top() + px(MARGIN)),
            point(right.max(left + px(1.0)), area.bottom()),
        );
        let is_new = press.events.iter().any(|c| c.id.raw() == 0);
        let is_chosen = is_new || self.strip.has_press(press);
        let mut quad = fill(
            bar,
            colour(PEDAL).opacity(if is_chosen { 0.6 } else { 0.35 }),
        );
        if right - left > px(4.0) {
            quad = quad.corner_radii(px(2.0));
        }
        if is_chosen {
            quad = quad.border_color(theme::text()).border_widths(px(1.5));
        }
        window.paint_quad(quad);
    }
}

/// A line that does something and closes the menu.
fn command(
    id: &'static str,
    label: String,
    run: impl Fn(&mut PianoRoll, &mut Context<PianoRoll>) + 'static,
) -> MenuLine<PianoRoll> {
    MenuLine::new(id, label, false, move |r: &mut PianoRoll, _, cx| {
        r.strip.menu = None;
        run(r, cx);
    })
}
