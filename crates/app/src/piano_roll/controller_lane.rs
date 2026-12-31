//! The strip below the notes: the velocities, or the events of one MIDI controller.
//!
//! A gesture in it always stands for a [`ControlEdit`], also while the button is
//! still down. What is drawn then is the result of that edit, so it cannot differ
//! from what is written in the end.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use moss_project_model::{Control, ControlId, ControlKind, Hold, NewControl, passed_controls};
use moss_ui_kit::words::Text;

use super::controllers::{self, PEDAL};
use super::pedal::{self, Edge, Press};
use super::*;

/// Between the edge of the strip and the end of the travel, so that a point there
/// can be seen.
pub(super) const MARGIN: f32 = 5.0;
pub(super) const HEIGHT: f32 = 60.0;
const LOWEST: f32 = 40.0;
/// So close to a point or a line, the pointer means it.
const REACH: f32 = 6.0;
/// So close to its middle, a pitch bend goes there.
const DETENT: f32 = 3.0;
/// The width of what the pencil writes without a grid.
const FINE: f64 = 4.0;

/// A change to the events of one controller in a region. All times are those of the
/// source.
#[derive(Clone, Debug, PartialEq)]
pub enum ControlEdit {
    /// Takes the place of the events between the first and the last new one.
    Add(Vec<NewControl>),
    /// See [`Editor::place_controls`](moss_project_model::Editor::place_controls).
    Place(Vec<Control>),
    /// See [`Editor::draw_controls`](moss_project_model::Editor::draw_controls).
    Draw {
        range: Range<Ticks>,
        steps: Vec<(Ticks, f64, Hold)>,
    },
    /// `up` lets go of a pedal that was pressed before the region began.
    Delete {
        ids: Vec<ControlId>,
        up: Option<Ticks>,
    },
    ThinOut(Range<Ticks>),
}

impl ControlEdit {
    /// What becomes of the events of a region that ends at `end`. `before` is the value
    /// that it begins with, and new events have the id 0.
    fn applied(
        &self,
        list: &[Control],
        kind: ControlKind,
        before: Option<f32>,
        end: Ticks,
    ) -> Vec<Control> {
        let new = |tick, amount| Control {
            id: ControlId::from_raw(0),
            hold: Default::default(),
            tick,
            kind,
            amount,
            bend: Default::default(),
        };
        let mut all = list.to_vec();
        match self {
            Self::Add(added) => {
                if let Some((first, last)) = added.first().zip(added.last()) {
                    all.retain(|c| !(first.tick..=last.tick).contains(&c.tick));
                }
                all.extend(added.iter().map(|c| new(c.tick, c.amount)));
            }
            Self::Place(placed) => {
                let mut gone = passed_controls(list, placed);
                gone.extend(placed.iter().map(|c| c.id));
                all.retain(|c| !gone.contains(&c.id));
                all.extend_from_slice(placed);
            }
            Self::Draw { range, steps } => {
                let at = |tick| {
                    let last = list.iter().rfind(|c| c.tick < tick);
                    last.map(|c| c.amount).or(before)
                };
                all.retain(|c| !range.contains(&c.tick));
                let mut now = at(range.start);
                let mut steps: Vec<_> = steps.iter().map(|s| (s.0, s.1 as f32)).collect();
                if range.end < end && !all.iter().any(|c| c.tick == range.end) {
                    steps.extend(at(range.end).map(|was| (range.end, was)));
                }
                for (tick, amount) in steps {
                    if now.replace(amount) != Some(amount) {
                        all.push(new(tick, amount));
                    }
                }
            }
            Self::Delete { ids, .. } => all.retain(|c| !ids.contains(&c.id)),
            Self::ThinOut(_) => {}
        }
        all.sort_by_key(|c| (c.tick, c.id));
        all
    }
}

pub(super) enum Menu {
    /// Everything the strip can show, at the left of it.
    Kinds,
    /// What can be done with its events.
    Commands(Pt),
}

pub(super) struct Strip {
    pub is_open: bool,
    pub height: f32,
    /// `None` shows the velocities. It stays when another region is chosen.
    pub kind: Option<ControlKind>,
    /// Whether keys and menus mean its events, and not the notes.
    pub is_active: bool,
    pub selected: BTreeSet<ControlId>,
    /// Times from the first one.
    pub clipboard: Arc<[NewControl]>,
    pub menu: Option<Menu>,
    /// The event whose value is being typed.
    pub field: Option<(Control, widgets::Editor)>,
    /// The last click has made a point. Another one does not mean its value.
    has_made: bool,

    // What it shows of the region. All that follows comes from its content.
    pub events: Vec<Control>,
    pub presses: Vec<Press>,
    /// `None` if nothing in the project says it.
    pub before: Option<f32>,
}

impl Default for Strip {
    fn default() -> Self {
        Self {
            is_open: true,
            height: HEIGHT,
            kind: None,
            is_active: false,
            selected: BTreeSet::new(),
            clipboard: Arc::default(),
            menu: None,
            field: None,
            has_made: false,
            events: Vec::new(),
            presses: Vec::new(),
            before: None,
        }
    }
}

impl Strip {
    /// Whose events keys and menus mean, if not the notes.
    pub fn active(&self) -> Option<ControlKind> {
        self.kind.filter(|_| self.is_open && self.is_active)
    }

    /// A press is selected as a whole, by any of its events.
    pub fn has_press(&self, press: &Press) -> bool {
        press.events.iter().any(|c| self.selected.contains(&c.id))
    }

    fn select_events(&mut self, events: &[Control]) {
        self.selected.extend(events.iter().map(|c| c.id));
    }

    pub(super) fn selected_events(&self) -> Vec<Control> {
        let events = self.events.iter();
        events
            .filter(|c| self.selected.contains(&c.id))
            .copied()
            .collect()
    }

    fn selected_presses(&self) -> impl Iterator<Item = &Press> {
        self.presses.iter().filter(|press| self.has_press(press))
    }

    /// One that was pressed before the region began cannot move in it.
    fn moving_presses(&self) -> impl Iterator<Item = &Press> {
        self.selected_presses().filter(|press| press.down.is_some())
    }
}

pub(super) enum StripDrag {
    /// The selected events, by one of them.
    Events {
        anchor: Control,
        later: Ticks,
        /// As a part of the travel.
        up: f32,
        is_vertical: Option<bool>,
        was_aside: bool,
        copy: bool,
    },
    /// An event that is not there yet.
    New {
        from: Control,
        now: Control,
        was_aside: bool,
    },
    /// What the pencil has gone over: where each step begins and ends, and its value.
    Course(BTreeMap<Ticks, (Ticks, f32)>),
    /// The selected presses, by one that begins here.
    Presses {
        anchor: Ticks,
        later: Ticks,
        copy: bool,
    },
    Edge {
        press: Press,
        edge: Edge,
        to: Ticks,
    },
    /// A press that is not there yet, as a click would make it and as it is now.
    Hold {
        tapped: Range<Ticks>,
        now: Range<Ticks>,
    },
    /// Adds to what was selected with Shift.
    Band {
        before: BTreeSet<ControlId>,
    },
}

/// Where the pointer has been in a drag.
#[derive(Clone, Copy)]
pub(super) struct Way {
    pub pressed: Pt,
    /// At the last look.
    pub from: Pt,
    pub to: Pt,
    pub modifiers: Modifiers,
}

/// What a point in the strip means for the pointer.
pub(super) enum Under {
    Event(Control),
    /// The value that holds there.
    Line,
    Press(Press, Option<Edge>),
    Nothing,
}

impl PianoRoll {
    /// The part of the source that the region plays.
    pub(super) fn region(&self) -> Range<Ticks> {
        self.content.as_ref().map_or(0..0, |c| {
            (c.region.0 - c.offset).max(0)..(c.region.1 - c.offset).max(0)
        })
    }

    /// After each change of the content or of what the strip shows.
    pub(super) fn refresh_strip(&mut self) {
        let region = self.region();
        let strip = &mut self.strip;
        let Some((kind, c)) = strip.kind.zip(self.content.as_ref()) else {
            strip.events.clear();
            strip.presses.clear();
            strip.selected.clear();
            strip.before = None;
            return;
        };
        let is_inside = |c: &&Control| {
            // A pedal can be let go right where the region ends.
            region.contains(&c.tick) || kind == PEDAL && c.tick == region.end
        };
        let events = c.controls.iter().filter(|c| c.kind == kind);
        strip.events = events.filter(is_inside).copied().collect();
        let known = c.before.get(&kind).copied();
        strip.before = known.or(kind.is_held().then_some(0.0));
        strip.presses = match kind {
            PEDAL => pedal::presses(&strip.events, region, strip.before.unwrap_or(0.0)),
            _ => Vec::new(),
        };
        let ids: BTreeSet<_> = strip.events.iter().map(|c| c.id).collect();
        strip.selected.retain(|id| ids.contains(id));
    }

    pub(super) fn show_in_strip(&mut self, kind: Option<ControlKind>, cx: &mut Context<Self>) {
        self.cancel(cx);
        self.strip.is_open = true;
        self.strip.is_active = kind.is_some();
        self.strip.kind = kind;
        self.strip.selected.clear();
        self.strip.field = None;
        if kind.is_some() {
            self.selected.clear();
        }
        self.refresh_strip();
    }

    /// The kinds of which the region has events.
    pub(super) fn kinds_in_region(&self) -> BTreeSet<ControlKind> {
        let region = self.region();
        let controls = self.content.iter().flat_map(|c| c.controls.iter());
        controls
            .filter(|c| region.contains(&c.tick) && controllers::is_midi(c.kind))
            .map(|c| c.kind)
            .collect()
    }

    /// Selects events of the strip after an edit.
    pub fn select_controls(&mut self, ids: &[ControlId], cx: &mut Context<Self>) {
        self.cancel(cx);
        self.selected.clear();
        self.strip.is_active = true;
        self.strip.selected = ids.iter().copied().collect();
        let presses: Vec<_> = self.strip.selected_presses().cloned().collect();
        for press in presses {
            self.strip.select_events(&press.events);
        }
        self.refresh_strip();
        cx.notify();
    }

    pub(super) fn emit_controls(
        &self,
        verb: Text,
        kind: ControlKind,
        edit: ControlEdit,
        cx: &mut Context<Self>,
    ) {
        let verb = verb.0;
        cx.emit(RollEvent::Controls {
            verb,
            kind,
            edit,
            cut: None,
        });
    }

    // ---- geometry --------------------------------------------------------

    fn travel(&self) -> f32 {
        (f32::from(self.areas.strip.size.height) - 2.0 * MARGIN).max(1.0)
    }

    pub(super) fn strip_y(&self, kind: ControlKind, amount: f32) -> Pixels {
        let height = controllers::height(kind, amount);
        self.areas.strip.bottom() - px(MARGIN + height * self.travel())
    }

    pub(super) fn strip_x(&self, tick: Ticks) -> Pixels {
        self.x((tick + self.offset()) as f64)
    }

    /// The value where the pointer is. Near the middle of those that have one, it is
    /// the middle.
    fn amount_at(&self, kind: ControlKind, y: Pixels, m: Modifiers) -> f32 {
        let height = (f32::from(self.areas.strip.bottom() - y) - MARGIN) / self.travel();
        controllers::at_height(kind, self.detent(kind, height, m))
    }

    fn detent(&self, kind: ControlKind, height: f32, m: Modifiers) -> f32 {
        let middle = controllers::middle(kind).map(|it| controllers::height(kind, it));
        middle
            .filter(|it| !m.control && (it - height).abs() * self.travel() < DETENT)
            .unwrap_or(height)
    }

    /// Whether the pointer can make the strip higher or lower here.
    pub(super) fn on_strip_edge(&self, p: Pt) -> bool {
        let top = self.areas.strip.top();
        self.strip.is_open
            && (p.y - top).abs() <= px(3.0)
            && (self.areas.keys.left()..self.areas.strip.right()).contains(&p.x)
    }

    pub(super) fn set_strip_height(&mut self, height: f32) {
        let room = f32::from(self.areas.lanes.size.height + self.areas.strip.size.height);
        self.strip.height = height.min(room * 0.75).max(LOWEST);
    }

    pub(super) fn under_strip(&self, kind: ControlKind, p: Pt) -> Under {
        let tick = self.tick(p.x) - self.offset() as f64;
        if kind == PEDAL {
            return self.press_under(p);
        }
        let events = &self.strip.events;
        let reach = f64::from(REACH) * self.viewport.ticks_per_px();
        let first = events.partition_point(|c| (c.tick as f64) < tick - reach);
        let near = events[first..]
            .iter()
            .take_while(|c| c.tick as f64 <= tick + reach);
        let distance = |c: &Control| {
            (point(self.strip_x(c.tick), self.strip_y(kind, c.amount)) - p).magnitude()
        };
        let nearest = near.min_by(|a, b| distance(a).total_cmp(&distance(b)));
        if let Some(event) = nearest.filter(|c| distance(c) <= f64::from(REACH)) {
            return Under::Event(*event);
        }
        let region = self.region();
        match self.value_at(tick.floor() as Ticks) {
            Some(value)
                if (region.start as f64..region.end as f64).contains(&tick)
                    && (self.strip_y(kind, value) - p.y).abs() <= px(REACH) =>
            {
                Under::Line
            }
            _ => Under::Nothing,
        }
    }

    fn value_at(&self, tick: Ticks) -> Option<f32> {
        let next = self.strip.events.partition_point(|c| c.tick <= tick);
        let last = next.checked_sub(1).map(|i| self.strip.events[i].amount);
        last.or(self.strip.before)
    }

    fn press_under(&self, p: Pt) -> Under {
        let presses = self.strip.presses.iter();
        // At a narrow zoom two can touch. The later one is drawn on top.
        for press in presses.rev() {
            let (left, right) = (self.strip_x(press.start), self.strip_x(press.end));
            let inside = ((right - left) / 4.0).min(px(5.0));
            if p.x < left - px(2.0) || p.x > right + px(2.0) {
                continue;
            }
            // It cannot begin anywhere else if it began before the region.
            let edge = if p.x < left + inside {
                press.down.map(|_| Edge::Start)
            } else if p.x >= right - inside {
                Some(Edge::End)
            } else {
                None
            };
            return Under::Press(press.clone(), edge);
        }
        Under::Nothing
    }

    /// The part of the grid around a time of the project. Without a grid, parts that
    /// are as narrow as one can draw by hand.
    fn cell(&self, c: &RollContent, tick: f64, is_fine: bool) -> Range<Ticks> {
        let tick = (tick.max(0.0) as Ticks).min(MAX_TIME);
        let bar = c.bars.at(tick);
        let scale = self.viewport.ticks_per_px();
        let step = match is_fine || !self.grid.is_on {
            true => ((FINE * scale) as Ticks / TICKS_PER_SHOWN_TICK + 1) * TICKS_PER_SHOWN_TICK,
            false => self.grid.step(bar.signature, scale),
        };
        let bars = step / bar.signature.bar_length();
        if bars > 1 {
            let first = bar.index / bars * bars;
            return c.bars.get(first).start..c.bars.get(first + bars).start;
        }
        let start = bar.start + (tick - bar.start) / step * step;
        start..(start + step).min(bar.end)
    }

    /// The press that a click makes here: as long as a part of the grid, as far as
    /// there is room between the others.
    fn tapped(&self, p: Pt, m: Modifiers) -> Option<Range<Ticks>> {
        let c = self.content.as_ref()?;
        let region = self.region();
        let exact = self.tick(p.x);
        let at = exact as Ticks - c.offset;
        if !region.contains(&at) {
            return None;
        }
        let cell = if self.grid.is_on && !m.control {
            self.cell(c, exact, false)
        } else {
            let start = self.snap(exact, m);
            let signature = c.bars.at(start).signature;
            start..start + self.grid.step(signature, self.viewport.ticks_per_px())
        };
        let mut range = (cell.start - c.offset).max(region.start)..(cell.end - c.offset);
        range.end = range.end.min(region.end);
        for press in &self.strip.presses {
            let span = press.span();
            if press.start <= at && at < press.end {
                return None;
            }
            // Without a moment between them, two would be one.
            if press.start > at {
                range.end = range.end.min(span.start - TICKS_PER_SHOWN_TICK);
            } else {
                range.start = range.start.max(span.end + TICKS_PER_SHOWN_TICK);
            }
        }
        (range.end - range.start >= TICKS_PER_SHOWN_TICK).then_some(range)
    }

    // ---- gestures --------------------------------------------------------

    /// Whether a press draws. Command, or Ctrl on a PC, gives the other tool for a moment.
    pub(super) fn draws(&self, m: Modifiers, cx: &App) -> bool {
        self.pencil != m.secondary(cx)
    }

    /// Ctrl selects an existing event even when it gives the Pencil beside it.
    pub(super) fn draws_in_strip(&self, under: &Under, m: Modifiers, cx: &App) -> bool {
        self.draws(m, cx)
            && !(cfg!(not(target_os = "macos"))
                && m.control
                && matches!(under, Under::Event(_) | Under::Press(..)))
    }

    pub(super) fn press_strip(
        &mut self,
        kind: ControlKind,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<StripDrag> {
        let (p, m) = (event.position, event.modifiers);
        // One thing is selected, the notes or the events.
        self.selected.clear();
        self.strip.is_active = true;
        let has_made = std::mem::take(&mut self.strip.has_made);
        let is_double = event.click_count == 2;
        let can_edit = self.editable();
        let under_pointer = self.tick(p.x) as Ticks - self.offset();
        let is_free = is_double && kind != PEDAL && self.region().contains(&under_pointer);
        let under = self.under_strip(kind, p);
        if can_edit && self.draws_in_strip(&under, m, cx) {
            let m = without_ctrl_of_press(m);
            if kind != PEDAL {
                self.strip.selected.clear();
                let mut course = BTreeMap::new();
                self.draw_course(kind, p, p, m, &mut course);
                return Some(StripDrag::Course(course));
            }
            if let Some(tapped) = self.tapped(p, m) {
                self.strip.selected.clear();
                let now = tapped.clone();
                return Some(StripDrag::Hold { tapped, now });
            }
        }
        let grabbed = match under {
            Under::Event(anchor) => {
                if is_double && !has_made && can_edit {
                    self.type_value(kind, anchor, window, cx);
                    return None;
                }
                Some((
                    vec![anchor],
                    StripDrag::Events {
                        anchor,
                        later: 0,
                        up: 0.0,
                        is_vertical: None,
                        was_aside: false,
                        copy: false,
                    },
                ))
            }
            Under::Press(press, edge) => Some((
                press.events.clone(),
                match edge.filter(|_| can_edit) {
                    Some(edge) => {
                        let to = match edge {
                            Edge::Start => press.start,
                            Edge::End => press.end,
                        };
                        StripDrag::Edge { press, edge, to }
                    }
                    None => StripDrag::Presses {
                        anchor: press.start,
                        later: 0,
                        copy: false,
                    },
                },
            )),
            under if can_edit && (is_free || matches!(under, Under::Line)) => {
                let m = without_ctrl_of_press(m);
                let region = self.region();
                let tick = self.snap(self.tick(p.x), m) - self.offset();
                let tick = tick.clamp(region.start, region.end - TICKS_PER_SHOWN_TICK);
                let amount = match under {
                    // Between two grid lines it is still on the line.
                    Under::Line if !is_double => self.value_at(tick),
                    _ => Some(self.amount_at(kind, p.y, m)),
                };
                let from = Control {
                    id: ControlId::from_raw(0),
                    hold: Default::default(),
                    tick,
                    kind,
                    amount: amount?,
                    bend: Default::default(),
                };
                self.strip.selected.clear();
                return Some(StripDrag::New {
                    from,
                    now: from,
                    was_aside: false,
                });
            }
            _ => None,
        };
        let Some((events, drag)) = grabbed else {
            if !widgets::adds_to_selection(m) {
                self.strip.selected.clear();
            }
            let before = self.strip.selected.clone();
            return Some(StripDrag::Band { before });
        };
        if !events.iter().any(|c| self.strip.selected.contains(&c.id)) {
            if !widgets::adds_to_selection(m) {
                self.strip.selected.clear();
            }
            self.strip.select_events(&events);
        }
        Some(drag)
    }

    pub(super) fn move_strip(&mut self, kind: ControlKind, drag: &mut StripDrag, way: Way) {
        let Way {
            pressed,
            from,
            to,
            modifiers: m,
        } = way;
        let delta = to - pressed;
        let region = self.region();
        // Of something that was at `tick` when the button went down.
        let later = |roll: &Self, tick: Ticks| {
            let at = (tick + roll.offset()) as f64 + roll.tick(to.x) - roll.tick(pressed.x);
            roll.snap(at, m) - roll.offset() - tick
        };
        let fine = if m.control { 0.1 } else { 1.0 };
        let up = f32::from(-delta.y) / self.travel() * fine;
        match drag {
            StripDrag::Events {
                anchor,
                later: by,
                up: raised,
                is_vertical,
                was_aside,
                copy,
            } => {
                let is_vertical = *is_vertical.get_or_insert(delta.y.abs() > delta.x.abs());
                let events = self.strip.selected_events();
                let Some((first, last)) = events.first().zip(events.last()) else {
                    return;
                };
                *copy = m.alt;
                let goes_aside = self.grid.goes_aside(delta.x.into(), m, was_aside);
                *by = match goes_aside && !(m.shift && is_vertical) {
                    true => later(self, anchor.tick).clamp(
                        (region.start - first.tick).min(0),
                        (region.end - TICKS_PER_SHOWN_TICK - last.tick).max(0),
                    ),
                    false => 0,
                };
                let heights = events.iter().map(|c| controllers::height(kind, c.amount));
                let (low, high) = heights.fold((1.0f32, 0.0f32), |(low, high), it| {
                    (low.min(it), high.max(it))
                });
                let was = controllers::height(kind, anchor.amount);
                *raised = match m.shift && !is_vertical || delta.y == px(0.0) {
                    true => 0.0,
                    false => (self.detent(kind, was + up, m) - was).clamp(-low, 1.0 - high),
                };
            }
            StripDrag::New {
                from,
                now,
                was_aside,
            } => {
                *now = *from;
                if self.grid.goes_aside(delta.x.into(), m, was_aside) {
                    now.tick = (from.tick + later(self, from.tick))
                        .clamp(region.start, region.end - TICKS_PER_SHOWN_TICK);
                }
                if delta.y != px(0.0) {
                    let height = controllers::height(kind, from.amount) + up;
                    now.amount = controllers::at_height(kind, self.detent(kind, height, m));
                }
            }
            StripDrag::Course(course) => self.draw_course(kind, from, to, m, course),
            StripDrag::Presses {
                anchor,
                later: by,
                copy,
            } => {
                *copy = m.alt;
                let moving: Vec<_> = self.strip.moving_presses().map(Press::span).collect();
                let Some((first, last)) = moving.first().zip(moving.last()) else {
                    return;
                };
                let (left, right) = match *copy {
                    true => (region.start - first.start, region.end - last.end),
                    false => self.room_for_presses(),
                };
                *by = match delta.x.abs() >= px(SIDEWAYS) {
                    true => later(self, *anchor).clamp(left.min(0), right.max(0)),
                    false => 0,
                };
            }
            StripDrag::Edge { press, edge, to } => {
                let was = match edge {
                    Edge::Start => press.start,
                    Edge::End => press.end,
                };
                let (low, high) = self.room_for_edge(press, *edge);
                *to = was + later(self, was);
                *to = (*to).clamp(low.min(was), high.max(was));
            }
            StripDrag::Hold { tapped, now } => {
                let at = self.snap(self.tick(to.x), m) - self.offset();
                let at = at.clamp(region.start, region.end);
                *now = match at >= tapped.start {
                    true => tapped.start..at.max(tapped.start + TICKS_PER_SHOWN_TICK),
                    false => at..tapped.end,
                };
            }
            StripDrag::Band { before } => {
                let mut selected = before.clone();
                let band = widgets::area_between(pressed, to);
                let is_inside = |c: &&Control| {
                    let at = point(self.strip_x(c.tick), self.strip_y(kind, c.amount));
                    band.dilate(px(2.0)).contains(&at)
                };
                if kind == PEDAL {
                    let presses = self.strip.presses.iter().filter(|press| {
                        self.strip_x(press.start) < band.right()
                            && self.strip_x(press.end) > band.left()
                    });
                    selected.extend(presses.flat_map(|press| &press.events).map(|c| c.id));
                } else {
                    let events = self.strip.events.iter().filter(is_inside);
                    selected.extend(events.map(|c| c.id));
                }
                self.strip.selected = selected;
            }
        }
    }

    fn room_for_presses(&self) -> (Ticks, Ticks) {
        pedal::room(&self.strip.presses, &self.region(), |press| {
            press.down.is_some() && self.strip.has_press(press)
        })
    }

    /// Where an edge of a press can be, with the events that go along with it.
    fn room_for_edge(&self, press: &Press, edge: Edge) -> (Ticks, Ticks) {
        let (region, span) = (self.region(), press.span());
        let presses = &self.strip.presses;
        let index = presses.partition_point(|it| it.start < press.start);
        match edge {
            Edge::Start => {
                let before = index.checked_sub(1).map(|i| presses[i].span().end);
                let free = before.map_or(region.start, |end| end + TICKS_PER_SHOWN_TICK);
                (
                    free + (press.start - span.start),
                    press.end - TICKS_PER_SHOWN_TICK,
                )
            }
            Edge::End => {
                let after = presses.get(index + 1).map(|it| it.span().start);
                let free = after.map_or(region.end, |start| start - TICKS_PER_SHOWN_TICK);
                (
                    press.start + TICKS_PER_SHOWN_TICK,
                    free - (span.end - press.end),
                )
            }
        }
    }

    /// Notes what the pencil goes over on its way between two points.
    fn draw_course(
        &self,
        kind: ControlKind,
        from: Pt,
        to: Pt,
        m: Modifiers,
        course: &mut BTreeMap<Ticks, (Ticks, f32)>,
    ) {
        let Some(c) = &self.content else { return };
        let region = self.region();
        let [start, end] = [from.x, to.x].map(|x| self.tick(x) - c.offset as f64);
        let (left, right) = (region.start as f64, (region.end - 1) as f64);
        let (first, last) = (start.min(end).max(left), start.max(end).min(right));
        let mut at = first;
        while at <= last {
            let cell = self.cell(c, at + c.offset as f64, m.control);
            let (a, b) = (cell.start - c.offset, cell.end - c.offset);
            // The hand decides where it is, and a straight line for what it has gone
            // over since the last time it was looked at.
            let time = match (a as f64..b as f64).contains(&end) {
                true => end,
                false => (a.midpoint(b) as f64).clamp(first, last),
            };
            let share = match start == end {
                true => 1.0,
                false => ((time - start) / (end - start)) as f32,
            };
            let y = from.y + (to.y - from.y) * share;
            let (a, b) = (a.max(region.start), b.min(region.end));
            // The parts are smaller while Control is down.
            course.retain(|start, (end, _)| *end <= a || *start >= b);
            course.insert(a, (b, self.amount_at(kind, y, m)));
            at = b as f64;
        }
    }

    // ---- what becomes of it ----------------------------------------------

    /// What the strip does if the button is released now.
    fn edit_of(&self, kind: ControlKind, drag: &StripDrag) -> Option<(Text, ControlEdit)> {
        Some(match drag {
            StripDrag::Events { later: 0, up, .. } if *up == 0.0 => return None,
            StripDrag::Events {
                later, up, copy, ..
            } => {
                let moved = self.strip.selected_events().into_iter().map(|c| Control {
                    tick: c.tick + later,
                    // Not even rounded if it stays at its height.
                    amount: match *up == 0.0 {
                        true => c.amount,
                        false => {
                            let height = controllers::height(kind, c.amount) + up;
                            controllers::at_height(kind, height)
                        }
                    },
                    ..c
                });
                let moved: Vec<_> = moved.collect();
                match (copy, *up == 0.0) {
                    (true, _) => (
                        n!("Copy"),
                        ControlEdit::Add(moved.iter().map(NewControl::from).collect()),
                    ),
                    (false, true) => (n!("Move"), ControlEdit::Place(moved)),
                    (false, false) => (n!("Change"), ControlEdit::Place(moved)),
                }
            }
            StripDrag::New { now, .. } => {
                (n!("Add"), ControlEdit::Add(vec![NewControl::from(now)]))
            }
            StripDrag::Course(course) => {
                let range = *course.first_key_value()?.0..course.last_key_value()?.1.0;
                let steps = course
                    .iter()
                    .map(|(at, (_, value))| (*at, f64::from(*value), Default::default()));
                let steps = steps.collect();
                (n!("Draw"), ControlEdit::Draw { range, steps })
            }
            StripDrag::Presses { later: 0, .. } => return None,
            StripDrag::Presses {
                later, copy: true, ..
            } => {
                let copied = self.copied_presses(self.strip.moving_presses());
                (n!("Copy"), course_of(&copied, *later, self.region().end)?)
            }
            StripDrag::Presses { later, .. } => {
                let events = self.strip.moving_presses().flat_map(|press| &press.events);
                let moved = events.map(|c| Control {
                    tick: c.tick + later,
                    ..*c
                });
                (n!("Move"), ControlEdit::Place(moved.collect()))
            }
            StripDrag::Edge { press, edge, to } => match edge {
                Edge::Start if *to == press.start => return None,
                Edge::End if *to == press.end => return None,
                Edge::End if press.up.is_none() => (
                    n!("Change"),
                    ControlEdit::Draw {
                        range: *to..self.region().end,
                        steps: vec![(*to, 0.0, Default::default())],
                    },
                ),
                _ => (n!("Change"), ControlEdit::Place(press.resized(*edge, *to))),
            },
            StripDrag::Hold { now, .. } => (n!("Add"), hold(now.clone())),
            StripDrag::Band { .. } => return None,
        })
    }

    /// The events of the strip, with what a gesture makes of them.
    pub(super) fn shown_events(&self, kind: ControlKind) -> Cow<'_, [Control]> {
        let events = &self.strip.events;
        let drag = match self.gesture.as_ref().map(|g| &g.drag) {
            Some(Drag::Strip(drag)) => Some(drag),
            _ => None,
        };
        match drag.and_then(|drag| self.edit_of(kind, drag)) {
            Some((_, edit)) => {
                let (before, end) = (self.strip.before, self.region().end);
                Cow::Owned(edit.applied(events, kind, before, end))
            }
            None => Cow::Borrowed(events),
        }
    }

    pub(super) fn release_strip(
        &mut self,
        kind: ControlKind,
        drag: &StripDrag,
        g: &Gesture,
        cx: &mut Context<Self>,
    ) {
        let has_moved = g.moved;
        let clicked = match drag {
            StripDrag::Events { anchor, .. } if !has_moved => vec![*anchor],
            StripDrag::Edge { press, .. }
                if cfg!(not(target_os = "macos")) && !has_moved && g.adds =>
            {
                press.events.clone()
            }
            StripDrag::Presses { anchor, .. } if !has_moved => {
                let press = self.strip.presses.iter().find(|it| it.start == *anchor);
                press.map_or(Vec::new(), |press| press.events.clone())
            }
            // A click presses the pedal where it is up.
            StripDrag::Band { .. } if kind == PEDAL && !has_moved && !g.adds && self.editable() => {
                if let Some(range) = self.tapped(g.pressed, Modifiers::default()) {
                    self.emit_controls(n!("Add"), kind, hold(range), cx);
                }
                return;
            }
            _ => {
                if let Some((verb, edit)) = self.edit_of(kind, drag).filter(|_| self.editable()) {
                    self.strip.has_made = matches!(drag, StripDrag::New { .. });
                    self.emit_controls(verb, kind, edit, cx);
                }
                return;
            }
        };
        if !g.adds {
            self.strip.selected.clear();
            self.strip.select_events(&clicked);
        } else if clicked.iter().any(|c| g.controls_before.contains(&c.id)) {
            for event in clicked {
                self.strip.selected.remove(&event.id);
            }
        }
    }

    /// Whether a gesture in the strip can go on although somebody has changed the
    /// region. It can if what it holds is still as it was.
    pub(super) fn strip_goes_on(&self, drag: &StripDrag, controls: &[Control]) -> bool {
        let held = match drag {
            StripDrag::Edge { press, .. } => press.events.clone(),
            StripDrag::Events { .. } | StripDrag::Presses { .. } => self.strip.selected_events(),
            _ => return true,
        };
        let new: BTreeMap<_, _> = controls.iter().map(|c| (c.id, c)).collect();
        held.iter().all(|c| new.get(&c.id) == Some(&c))
    }

    // ---- values that are typed -------------------------------------------

    fn type_value(
        &mut self,
        kind: ControlKind,
        event: Control,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.strip.selected = [event.id].into();
        let field = widgets::Editor::open(
            controllers::text(kind, event.amount),
            window,
            cx,
            move |roll: &mut Self, text, cx| {
                let Some(amount) = controllers::parse(kind, text) else {
                    return false;
                };
                // It can have moved or gone while somebody was typing.
                let now = roll.strip.events.iter().find(|c| c.id == event.id);
                if let Some(now) = now.filter(|c| c.amount != amount && c.kind == kind) {
                    let edit = ControlEdit::Place(vec![Control { amount, ..*now }]);
                    roll.emit_controls(n!("Change"), kind, edit, cx);
                }
                true
            },
            |roll| roll.strip.field = None,
        );
        self.strip.field = Some((event, field));
    }

    // ---- commands --------------------------------------------------------

    /// What a key does while the strip has the focus. `None` if it means the same as
    /// for the notes.
    pub(super) fn strip_command(
        &mut self,
        kind: ControlKind,
        key: &str,
        m: Modifiers,
        cx: &mut Context<Self>,
    ) -> Option<()> {
        let is_idle = self.gesture.is_none();
        let has_selection = !self.strip.selected.is_empty();
        let can_edit = is_idle && has_selection && self.editable();
        match (m.platform, m.alt, m.shift, key) {
            (true, false, false, "a") if is_idle => {
                self.strip.selected = self.strip.events.iter().map(|c| c.id).collect();
            }
            (true, false, false, "c") if is_idle && has_selection => self.copy_controls(kind, cx),
            (true, false, false, "x") if can_edit => self.cut_controls(kind, cx),
            (false, false, false, "backspace" | "delete") if can_edit => {
                self.delete_controls(kind, cx);
            }
            (false, false, false, "left" | "right") if is_idle => {
                self.neighbor_control(kind, key == "right");
            }
            (false, true, false, "left" | "right") if can_edit => {
                let step = self.step_of_strip();
                self.nudge(kind, if key == "left" { -step } else { step }, cx);
            }
            (false, true, _, "up" | "down") if can_edit && kind != PEDAL => {
                let step = if m.shift { 10 } else { 1 };
                self.raise(kind, if key == "up" { step } else { -step }, cx);
            }
            _ => return None,
        }
        Some(())
    }

    fn step_of_strip(&self) -> Ticks {
        let Some(c) = &self.content else { return 1 };
        let first = self.strip.selected_events().first().map_or(0, |c| c.tick);
        let signature = c.bars.at((c.offset + first).max(0)).signature;
        self.grid.step(signature, self.viewport.ticks_per_px())
    }

    fn nudge(&self, kind: ControlKind, by: Ticks, cx: &mut Context<Self>) {
        let region = self.region();
        let (events, (left, right)) = if kind == PEDAL {
            let presses = self.strip.moving_presses();
            let events = presses.flat_map(|press| press.events.clone()).collect();
            (events, self.room_for_presses())
        } else {
            let events = self.strip.selected_events();
            let last = region.end - TICKS_PER_SHOWN_TICK;
            let room = (events.first().zip(events.last()))
                .map_or((0, 0), |(a, b)| (region.start - a.tick, last - b.tick));
            (events, room)
        };
        let by = by.clamp(left.min(0), right.max(0));
        let moved = events.iter().map(|c| Control {
            tick: c.tick + by,
            ..*c
        });
        if by != 0 && !events.is_empty() {
            let edit = ControlEdit::Place(moved.collect());
            self.emit_controls(n!("Move"), kind, edit, cx);
        }
    }

    /// By steps as coarse as most controllers have them.
    fn raise(&self, kind: ControlKind, steps: i32, cx: &mut Context<Self>) {
        let events = self.strip.selected_events();
        let numbers = events.iter().map(|c| controllers::number(kind, c.amount));
        let (low, high) = controllers::limits(kind);
        let Some((least, most)) = numbers.clone().min().zip(numbers.max()) else {
            return;
        };
        let by = steps * ((high - low + 1) / 128);
        let by = by.clamp(low - least, high - most);
        let raised = events.iter().map(|c| Control {
            amount: controllers::amount(kind, controllers::number(kind, c.amount) + by),
            ..*c
        });
        if by != 0 {
            let edit = ControlEdit::Place(raised.collect());
            self.emit_controls(n!("Change"), kind, edit, cx);
        }
    }

    pub(super) fn delete_controls(&self, kind: ControlKind, cx: &mut Context<Self>) {
        if let Some(edit) = self.deletion(kind, self.strip.selected.clone()) {
            self.emit_controls(n!("Delete"), kind, edit, cx);
        }
    }

    pub(super) fn delete_all_controls(&self, kind: ControlKind, cx: &mut Context<Self>) {
        let ids = self.strip.events.iter().map(|c| c.id).collect();
        if let Some(edit) = self.deletion(kind, ids) {
            self.emit_controls(n!("Delete All"), kind, edit, cx);
        }
    }

    fn deletion(&self, kind: ControlKind, mut ids: BTreeSet<ControlId>) -> Option<ControlEdit> {
        let start = self.region().start;
        let mut up = None;
        // A pedal that was pressed before the region began must be let go, or it would
        // stay down when its press is deleted.
        if kind == PEDAL && self.strip.before.is_some_and(pedal::is_down) {
            let first_up = self.strip.events.iter().find(|c| !pedal::is_down(c.amount));
            match first_up {
                Some(first) if first.tick == start => {
                    ids.remove(&first.id);
                }
                Some(first) if !ids.contains(&first.id) => {}
                _ => up = Some(start),
            }
        }
        (!ids.is_empty() || up.is_some()).then(|| ControlEdit::Delete {
            ids: ids.into_iter().collect(),
            up,
        })
    }

    pub(super) fn thin_out_controls(&self, kind: ControlKind, cx: &mut Context<Self>) {
        let edit = ControlEdit::ThinOut(self.region());
        self.emit_controls(n!("Thin Out"), kind, edit, cx);
    }

    fn neighbor_control(&mut self, kind: ControlKind, next: bool) {
        // What can be selected, in order.
        let items: Vec<&[Control]> = match kind {
            PEDAL => self.strip.presses.iter().map(|p| &p.events[..]).collect(),
            _ => self.strip.events.chunks(1).collect(),
        };
        let is_selected =
            |item: &&[Control]| item.iter().any(|c| self.strip.selected.contains(&c.id));
        let index = match next {
            true => items.iter().rposition(is_selected).map_or(0, |i| i + 1),
            false => {
                let first = items.iter().position(is_selected).unwrap_or(items.len());
                first.saturating_sub(1)
            }
        };
        let Some(item) = items.get(index).filter(|item| !item.is_empty()) else {
            return;
        };
        let (ids, tick) = (item.iter().map(|c| c.id).collect(), item[0].tick);
        self.strip.selected = ids;
        let extent = self.extent();
        let x = self.viewport.x_of((tick + self.offset()) as f64);
        let dx = x.clamp(0.0, (extent.width - 8.0).max(0.0)) - x;
        self.viewport.pan(dx, 0.0, extent);
    }

    /// All events of presses, with a start or end at the region edge if needed.
    fn copied_presses<'a>(&self, presses: impl Iterator<Item = &'a Press>) -> Vec<NewControl> {
        let mut copied = Vec::new();
        for press in presses {
            if press.down.is_none()
                && press.events.first().is_none_or(|c| c.tick > press.start)
                && let Some(amount) = self.strip.before
            {
                copied.push(NewControl::new(press.start, PEDAL, amount));
            }
            copied.extend(press.events.iter().map(NewControl::from));
            if press.up.is_none() {
                copied.push(NewControl::new(press.end, PEDAL, 0.0));
            }
        }
        copied
    }

    fn controls_for_clipboard(&self, kind: ControlKind) -> Option<Arc<[NewControl]>> {
        let mut copied = match kind {
            PEDAL => self.copied_presses(self.strip.selected_presses()),
            _ => self
                .strip
                .selected_events()
                .iter()
                .map(NewControl::from)
                .collect(),
        };
        let first = copied.first()?.tick;
        for event in &mut copied {
            event.tick -= first;
        }
        Some(copied.into())
    }

    pub(super) fn copy_controls(&mut self, kind: ControlKind, cx: &mut Context<Self>) {
        if let Some(copied) = self.controls_for_clipboard(kind) {
            self.set_control_clipboard(copied, cx);
        }
    }

    pub(crate) fn set_control_clipboard(
        &mut self,
        copied: Arc<[NewControl]>,
        cx: &mut Context<Self>,
    ) {
        self.clear_clipboard(cx);
        self.strip.clipboard = copied;
    }

    pub(super) fn cut_controls(&self, kind: ControlKind, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        let Some(copied) = self.controls_for_clipboard(kind) else {
            return;
        };
        let ids = match kind {
            PEDAL => self
                .strip
                .selected_presses()
                .flat_map(|press| press.events.iter().map(|c| c.id))
                .collect(),
            _ => self.strip.selected.clone(),
        };
        if let Some(edit) = self.deletion(kind, ids) {
            cx.emit(RollEvent::Controls {
                verb: n!("Cut").0,
                kind,
                edit,
                cut: Some(copied),
            });
        }
    }

    pub(super) fn can_paste_controls(&self) -> bool {
        let head = self.playhead.round() as Ticks - self.offset();
        !self.strip.clipboard.is_empty() && self.editable() && self.region().contains(&head)
    }

    /// Into what the strip shows, at the playhead. A course of another controller keeps
    /// its shape.
    pub(super) fn paste_controls(&mut self, cx: &mut Context<Self>) {
        let copied = self.strip.clipboard.clone();
        let Some(from) = copied.first().map(|c| c.kind) else {
            return;
        };
        if self.strip.kind.is_none() || !self.strip.is_open {
            self.show_in_strip(Some(self.strip.kind.unwrap_or(from)), cx);
        }
        let Some(kind) = self.strip.kind else { return };
        let head = self.playhead.round() as Ticks - self.offset();
        let region = self.region();
        let edit = if (from, kind) == (PEDAL, PEDAL) {
            course_of(&copied, head, region.end)
        } else {
            let pasted = copied.iter().map(|c| NewControl {
                tick: c.tick + head,
                kind,
                amount: match from == kind {
                    true => c.amount,
                    false => controllers::at_height(kind, controllers::height(from, c.amount)),
                },
                hold: c.hold,
                bend: Default::default(),
            });
            // The region does not grow for events that nobody hears after it.
            let pasted = pasted
                .enumerate()
                .filter(|(i, c)| *i == 0 || c.tick < region.end);
            Some(ControlEdit::Add(pasted.map(|(_, c)| c).collect()))
        };
        if let Some(edit) = edit {
            self.emit_controls(n!("Paste"), kind, edit, cx);
        }
    }
}

/// Holds the pedal down for this time.
fn hold(range: Range<Ticks>) -> ControlEdit {
    let steps = vec![(range.start, 1.0, Default::default())];
    ControlEdit::Draw { range, steps }
}

/// Copied presses at another time. Where the last one ends, the pedal does again what
/// it did before.
fn course_of(copied: &[NewControl], later: Ticks, end: Ticks) -> Option<ControlEdit> {
    let (first, last) = copied.first().zip(copied.last())?;
    let start = first.tick + later;
    let range = start..(last.tick + later).min(end).max(start + 1);
    let steps = copied
        .iter()
        .map(|c| (c.tick + later, f64::from(c.amount), c.hold));
    let steps = steps.filter(|(tick, ..)| range.contains(tick)).collect();
    Some(ControlEdit::Draw { range, steps })
}
