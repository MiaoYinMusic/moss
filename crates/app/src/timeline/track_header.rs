//! Header controls use the same geometry for hit testing and painting.

use std::collections::HashMap;

use crate::menus::{OpenMenu, Popup};
use crate::mixer::Levels;
use crate::presenters::mixing::turn;
use crate::timeline::automation;
use crate::timeline::automation::{LANE_HEIGHT, Lane};
use crate::timeline::global_tracks::Selected;
use crate::timeline::paint::{Painter, colors};
use crate::timeline::{Gesture, Timeline, passed_threshold};
use crate::widgets::icons::Icon;
use crate::widgets::theme;
use gpui::{
    App, Bounds, Context, Corners, Hsla, MouseDownEvent, Pixels, Point, Window, point, px, size,
};
use moss_project_model::{Automated, Track, TrackId, TrackKind, fader_decibels, fader_position};
use moss_project_session::{AutomationMode, Session, SessionError, Silence};

type Pt = Point<Pixels>;
type Rect = Bounds<Pixels>;

#[derive(Clone, Copy, Debug)]
enum Control {
    Order(Option<Place>),
    Volume(f64),
    Pan { initial: f64, value: f64 },
}

/// A gap between siblings. The next sibling can change while the button is down.
#[derive(Clone, Copy, Debug)]
struct Place {
    stack: Option<TrackId>,
    after: Option<TrackId>,
}

impl Place {
    /// Resolve the same gap for the insertion line and for the edit. If the
    /// preceding sibling has moved into a new stack, follow it there.
    fn resolve(
        self,
        session: &Session,
        moving: &[TrackId],
    ) -> Option<(Option<TrackId>, Option<TrackId>)> {
        let project = session.project();
        let stack = match self.after {
            Some(id) => project.track(id)?.stack,
            None => self.stack,
        };
        if let Some(id) = stack
            && (project.track(id).is_none()
                || moving.contains(&id)
                || project.ancestors(id).any(|p| moving.contains(&p)))
        {
            return None;
        }
        let siblings: Vec<_> = project
            .tracks_in_order()
            .into_iter()
            .filter(|t| t.stack == stack)
            .map(|t| t.id)
            .collect();
        let index = match self.after {
            Some(id) => siblings.iter().position(|&s| s == id)? + 1,
            None => 0,
        };
        let rest = &siblings[index..];
        if rest.starts_with(moving) {
            return None;
        }
        let below = rest.iter().copied().find(|id| !moving.contains(id));
        Some((stack, below))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct HeaderDrag {
    pub(crate) track: TrackId,
    pressed: Pt,
    control: Control,
    moved: bool,
    collapse: bool,
    keep_regions: bool,
}

impl HeaderDrag {
    pub fn ordering(&self) -> bool {
        matches!(self.control, Control::Order(_))
    }
}

struct Header {
    row: Rect,
    /// Shows what kind of track it is, in its colour.
    tile: Rect,
    name: Rect,
    /// Mute, solo, record enable and input monitoring.
    buttons: [Rect; 4],
    volume: Rect,
    pan: Rect,
    compact: bool,
}

/// What one changes a lane of automation with, next to it.
struct LaneHeader {
    lane: Lane,
    /// Shows the lanes below the track.
    triangle: Option<Rect>,
    parameter: Rect,
    mode: Option<Rect>,
    add: Option<Rect>,
    remove: Option<Rect>,
}

/// With automation, a track has one row more if it is at least as high.
const ROOM_FOR_LANE: f32 = 78.0;

/// Mute and solo share one shape, and this is half of it.
const BUTTON: (f32, f32) = (22., 19.);
const VOLUME: (f32, f32) = (51., 14.);

fn rect(at: Pt, x: f32, y: f32, width: f32, height: f32) -> Rect {
    Bounds::new(at + point(px(x), px(y)), size(px(width), px(height)))
}

impl Header {
    fn indent(&mut self, depth: usize) {
        let dx = px(9. * depth.min(4) as f32);
        self.tile.origin.x += dx;
        // Otherwise the name stays above the buttons.
        if self.compact {
            self.name.origin.x += dx;
            self.name.size.width -= dx;
        }
        if !self.compact && depth > 0 {
            let side = px(22.);
            self.tile.origin.x = self
                .tile
                .origin
                .x
                .min(self.buttons[0].left() - side - px(4.));
            self.tile.origin.y += (self.tile.size.height - side) / 2.;
            self.tile.size = size(side, side);
        }
    }

    fn flex(&self) -> Rect {
        rect(self.name.top_right(), -86., 0., 86., 18.)
    }

    fn new(t: &Timeline, index: usize) -> Self {
        let headers = t.areas.headers;
        let at = headers.origin + point(px(0.), px(t.y_of_row(index)));
        let width = headers.size.width.into();
        let height = t.viewport.track_height();
        let middle = height / 2.;
        let compact = height < 48.;
        let (w, h) = BUTTON;
        let (tile, left, buttons, y) = match compact {
            true => (18., 52., width - 8. - 4. * w - 6., middle - h / 2.),
            false if t.automation.is_shown && height >= ROOM_FOR_LANE => {
                (30., 66., 66., middle - 13.)
            }
            false => (30., 66., 66., middle + 2.),
        };
        let name = match compact {
            true => rect(at, left, middle - 9., buttons - left - 6., 18.),
            false => rect(at, left, y - 23., width - left - 10., 18.),
        };
        Self {
            row: rect(at, 0., 0., width, height + t.lanes_below(index)),
            tile: rect(at, 28., middle - tile / 2., tile, tile),
            name,
            buttons: [0., w, 2. * w + 6., 3. * w + 6.].map(|dx| rect(at, buttons + dx, y, w, h)),
            volume: rect(at, 164., y + (h - VOLUME.1) / 2., VOLUME.0, VOLUME.1),
            pan: rect(at, 221., y - 1., 21., 21.),
            compact,
        }
    }
}

impl Timeline {
    fn lane_headers(&self, row: usize, track: TrackId, cx: &App) -> Vec<LaneHeader> {
        let headers = self.areas.headers;
        let height = self.viewport.track_height();
        let editor = self.document.read(cx).session().editor();
        let lanes = self.automation_lanes(row, track, editor).into_iter();
        let header = |lane: Lane| {
            let top = f32::from(lane.bounds.top() - headers.top());
            let at = headers.origin;
            if lane.index > 0 {
                let y = top + (LANE_HEIGHT - 19.) / 2.;
                return Some(LaneHeader {
                    lane,
                    triangle: None,
                    parameter: rect(at, 66., y, 128., 19.),
                    mode: None,
                    add: Some(rect(at, 200., y, 19., 19.)),
                    remove: Some(rect(at, 222., y, 19., 19.)),
                });
            }
            let y = self.y_of_row(row) + height / 2. + 12.;
            (height >= ROOM_FOR_LANE).then(|| LaneHeader {
                lane,
                triangle: Some(rect(at, 8., y, 19., 19.)),
                parameter: rect(at, 66., y, 122., 19.),
                mode: Some(rect(at, 192., y, 50., 19.)),
                add: None,
                remove: None,
            })
        };
        lanes.filter_map(header).collect()
    }

    /// Returns whether the press was on something that belongs to a lane.
    fn press_lane_header(
        &mut self,
        row: usize,
        id: TrackId,
        p: Pt,
        cx: &mut Context<Self>,
    ) -> bool {
        let below = |b: Rect| point(b.left(), b.bottom() + px(2.));
        for header in self.lane_headers(row, id, cx) {
            let hit = |b: Option<Rect>| b.filter(|b| b.contains(&p));
            let index = header.lane.index;
            let (popup, at) = if hit(header.triangle).is_some() {
                self.toggle_selected_lanes(id, cx);
                return true;
            } else if hit(header.add).is_some() {
                self.add_automation_lane(id, cx);
                return true;
            } else if hit(header.remove).is_some() {
                self.remove_automation_lane(header.lane, cx);
                return true;
            } else if let Some(b) = hit(Some(header.parameter)) {
                let popup = Popup::Parameters {
                    track: id,
                    lane: index,
                };
                (popup, below(b))
            } else if let Some(b) = hit(header.mode) {
                (Popup::AutomationMode(id), below(b))
            } else if header.lane.index > 0 && p.y >= header.lane.bounds.top() {
                if p.y < header.lane.bounds.bottom() {
                    self.document.update(cx, |w, cx| w.select_for_menu(id, cx));
                    return true;
                }
                continue;
            } else {
                continue;
            };
            self.document.update(cx, |w, cx| w.select_for_menu(id, cx));
            cx.emit(OpenMenu { popup, at });
            return true;
        }
        false
    }

    pub fn toggle_selected_lanes(&mut self, track: TrackId, cx: &mut Context<Self>) {
        let ids = self.document.read(cx).session().selected_strips(track);
        let show = !self.automation.is_shown || !self.automation.is_open(track);
        for id in ids {
            if !self.automation.is_shown || self.automation.is_open(id) != show {
                self.toggle_automation_lanes(id, cx);
            }
        }
    }

    pub fn clear_selected_automation(&mut self, visible: bool, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let mut curves = Vec::new();
        for track in w.session().selected_tracks() {
            if visible {
                let of = self.main_curve(track, cx);
                if w.project().curve(of).is_some() {
                    curves.push(of);
                }
            } else {
                curves.extend(w.project().automated(track));
            }
        }
        self.delete_curves(&curves, cx);
    }

    /// Moves a fader or a knob of a track, until `finished`.
    fn turn(&self, of: Automated, value: f64, finished: bool, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            if finished {
                w.change(cx, |session| turn(session, of, value as f32, true));
            } else if let Err(error) = turn(w.session_mut(), of, value as f32, false) {
                w.complain(error, cx);
            }
            cx.notify();
        });
    }

    /// What was in the hand goes back to where it was.
    pub fn cancel_header(&mut self, d: HeaderDrag, cx: &mut Context<Self>) {
        let of = match d.control {
            Control::Order(_) => return,
            Control::Volume(_) => Automated::Volume(d.track),
            Control::Pan { .. } => Automated::Pan(d.track),
        };
        self.document.update(cx, |w, cx| {
            w.with_session(cx, |session| session.cancel_hold(of));
        });
    }

    pub fn set_levels(&mut self, levels: &[Levels], cx: &mut Context<Self>) {
        let mut changed = false;
        for (track, values, _) in levels {
            let id = TrackId::from_raw(*track);
            let old = self.levels.get(&id).copied().unwrap_or_default();
            // Falls slowly: a device may deliver less often than this is drawn.
            let value = [0, 1].map(|side| {
                let level = values[side].clamp(0., 1.).max(old[side] * 0.83);
                if level < 0.001 { 0. } else { level }
            });
            changed |= self.levels.insert(id, value) != Some(value);
        }
        if changed {
            cx.notify();
        }
    }

    pub fn reveal(&mut self, id: TrackId, cx: &Context<Self>) {
        if let Some(i) = self.visible_row(id, cx) {
            let extent = self.extent(cx);
            let top = self.y_of_row(i);
            let dy = top.clamp(0., (extent.height - self.viewport.track_height()).max(0.)) - top;
            self.viewport.pan(0., dy, extent);
        }
    }

    pub fn step_track(&mut self, step: isize, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let Some(id) = w.selection().track else {
            return;
        };
        if let Some(i) = self
            .visible_row(id, cx)
            .and_then(|i| i.checked_add_signed(step))
            && let Some(t) = w.session().visible_tracks(false).get(i)
        {
            let id = t.id;
            self.globals.selected = Selected::Nothing;
            self.document.update(cx, |w, cx| w.select_track(id, cx));
            self.reveal(id, cx);
        }
    }

    pub fn extend_tracks(&mut self, step: isize, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let Some(focus) = w.session().selected_track() else {
            return;
        };
        let rows = w.session().visible_tracks(false);
        let focus = w.session().visible_parent(focus, false);
        let Some(anchor) = rows.iter().position(|t| t.id == focus) else {
            return;
        };
        let edge = rows
            .iter()
            .enumerate()
            .filter(|(_, t)| w.session().strip_selected(t.id))
            .max_by_key(|(i, _)| i.abs_diff(anchor))
            .map_or(anchor, |(i, _)| i);
        let Some(next) = edge.checked_add_signed(step).and_then(|i| rows.get(i)) else {
            return;
        };
        let id = next.id;
        self.globals.selected = Selected::Nothing;
        self.document.update(cx, |w, cx| {
            w.pick_track(
                id,
                gpui::Modifiers {
                    shift: true,
                    ..Default::default()
                },
                false,
                cx,
            )
        });
        self.reveal(id, cx);
    }

    pub fn add_track(&mut self, kind: TrackKind, cx: &mut Context<Self>) {
        let after = self.document.read(cx).selection().track;
        let id = self
            .document
            .update(cx, |w, cx| w.edit(cx, |e| e.add_track(kind, "", after)));
        if let Some(id) = id {
            self.select(Some(id), vec![], cx);
            self.reveal(id, cx);
        }
        cx.notify();
    }

    pub fn duplicate_track(&mut self, cx: &mut Context<Self>) {
        let first = self.document.update(cx, |w, cx| {
            let ids = w.session().selected_tracks();
            let copies = w.change(cx, |s| {
                // The copy sounds like what one hears.
                s.keep_tried()?;
                Ok::<_, SessionError>(s.duplicate_tracks(&ids)?)
            })?;
            let first = *copies.first()?;
            w.select_tracks(first, &copies, false, cx);
            Some(first)
        });
        if let Some(id) = first {
            self.reveal(id, cx);
        }
    }

    pub fn render_track(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            let ids = w.session().selected_tracks();
            w.change(cx, |s| s.render_tracks(&ids));
        });
    }

    pub fn mute_track(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.document.read(cx).selection().track {
            self.mute(id, cx);
        }
    }

    fn mute(&self, id: TrackId, cx: &mut Context<Self>) {
        let of = Automated::Mute(id);
        let now = self.document.read(cx).session().value_of(of);
        if let Some(now) = now {
            self.turn(of, f64::from(now < 0.5), true, cx);
        }
    }

    pub fn solo_track(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            if let Some(id) = w.selection().track {
                w.toggle_solo(id, false, cx);
            }
        });
    }

    pub fn monitor_track(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            if let Some(id) = w.selection().track {
                w.toggle_monitor(id, cx);
            }
        });
    }

    pub fn arm_track(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            if let Some(id) = w.selection().track {
                w.toggle_arm(id, false, cx);
            }
        });
    }

    pub fn press_tools(&mut self, p: Pt, window: &mut Window, cx: &mut Context<Self>) {
        let [new, duplicate, automation, globals] = tool_buttons(self);
        if new.contains(&p) {
            self.new_tracks(window, cx);
        } else if duplicate.contains(&p) {
            self.duplicate_track(cx);
        } else if automation.contains(&p) {
            self.toggle_automation(cx);
        } else if globals.contains(&p) {
            self.toggle_globals(cx);
        }
    }

    pub fn press_header(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let p = event.position;
        let Some(id) = self.track_under(p, cx) else {
            return;
        };
        let Some(row) = self.row_of(id, cx) else {
            return;
        };
        if self.press_lane_header(row, id, p, cx) {
            return;
        }
        let mut layout = Header::new(self, row);
        let session = self.document.read(cx).session();
        let depth = session.project().ancestors(id).count();
        let stack = session.project().stack_kind(id).is_some();
        layout.indent(depth);
        if stack && p.x < layout.tile.left() {
            self.document.update(cx, |w, cx| {
                w.toggle_stack(id, false, event.modifiers.alt, cx)
            });
            return;
        }
        let alt = event.modifiers.alt;
        let track = self.document.read(cx).project().track(id);
        if !layout.compact
            && track.is_some_and(|t| t.kind == TrackKind::Audio)
            && layout.flex().contains(&p)
        {
            cx.emit(OpenMenu {
                popup: Popup::FlexMode(id),
                at: p,
            });
            return;
        }
        let has_regions = track.is_some_and(|track| track.kind.has_clips());
        if let Some(i) = layout.buttons.iter().position(|b| b.contains(&p))
            && (i != 2 || has_regions || stack)
            && (i != 3 || track.is_some_and(|t| t.kind == TrackKind::Audio))
        {
            match i {
                0 => self.mute(id, cx),
                1 => self.document.update(cx, |w, cx| w.toggle_solo(id, alt, cx)),
                2 => self.document.update(cx, |w, cx| w.toggle_arm(id, alt, cx)),
                _ => self.document.update(cx, |w, cx| w.toggle_monitor(id, cx)),
            }
            return;
        }
        let mut collapse = false;
        let control = if !layout.compact && layout.volume.contains(&p) {
            let value = if alt { 0. } else { volume(p, layout.volume) };
            self.turn(Automated::Volume(id), value, false, cx);
            Control::Volume(value)
        } else if !layout.compact
            && track.is_some_and(|t| t.kind != TrackKind::Folder)
            && layout.pan.contains(&p)
        {
            let of = Automated::Pan(id);
            let initial = self.document.read(cx).session().value_of(of);
            let initial = initial.unwrap_or_default();
            let value = if alt { 0. } else { initial };
            self.turn(of, value, false, cx);
            Control::Pan { initial, value }
        } else {
            self.globals.selected = Selected::Nothing;
            let m = event.modifiers;
            let selects = m.shift || m.secondary(cx);
            if layout.name.contains(&p) && !selects {
                let double = event.click_count == 2;
                self.document
                    .update(cx, |w, cx| w.name_click(id, double, cx));
                if double {
                    return self.rename_track(id, window, cx);
                }
            }
            let session = self.document.read(cx).session();
            let group = session.strip_selected(id) && session.selected_tracks().len() > 1;
            if group && !selects && p.x < layout.tile.left() {
                let ids = session.selected_tracks();
                self.document
                    .update(cx, |w, cx| w.select_tracks(id, &ids, true, cx));
                return;
            }
            collapse = group && !selects;
            if !collapse {
                self.document
                    .update(cx, |w, cx| w.pick_track(id, m, false, cx));
            }
            let session = self.document.read(cx).session();
            if !session.strip_selected(id) {
                return;
            }
            let selected: Vec<_> = session
                .visible_tracks(false)
                .into_iter()
                .filter(|t| session.strip_selected(t.id))
                .map(|t| t.id)
                .collect();
            self.moving_tracks = session.project().track_roots(&selected);
            Control::Order(None)
        };
        self.gesture = Some(Gesture::Header(HeaderDrag {
            track: id,
            pressed: p,
            control,
            moved: false,
            collapse,
            keep_regions: alt,
        }));
    }

    fn header_place(&self, track: TrackId, pressed: Pt, p: Pt, cx: &App) -> Option<Place> {
        let session = self.document.read(cx).session();
        let project = session.project();
        let rows = session.visible_tracks(false);
        let y = f32::from(p.y - self.areas.headers.top());
        let row = self.row_at(y).unwrap_or_default().min(rows.len());
        let fraction = (y - self.y_of_row(row)) / self.viewport.track_height();
        let inside = |point: Pt| point.x >= self.areas.headers.left() + px(28.);
        // A name is well to the right of the level boundary. Only deliberately
        // crossing it can change the parent at the original position.
        if (p - pressed).magnitude() < 9.
            || (rows.get(row).is_some_and(|t| t.id == track) && inside(p) == inside(pressed))
        {
            return None;
        }

        let moving: std::collections::HashSet<_> = project
            .with_subtracks(&self.moving_tracks)
            .into_iter()
            .collect();
        if let Some(t) = rows.get(row)
            && !moving.contains(&t.id)
            && project.stack_kind(t.id).is_some()
        {
            let stack = Some(t.id);
            if session.closed(t.id, false) {
                if (0.25..0.75).contains(&fraction) {
                    let after = project
                        .subtracks(t.id)
                        .iter()
                        .rev()
                        .copied()
                        .find(|id| !moving.contains(id));
                    return Some(Place { stack, after });
                }
            } else if fraction >= 0.5 {
                return Some(Place { stack, after: None });
            }
        }
        let gap = (row + usize::from(fraction >= 0.5)).min(rows.len());
        let (above, below) = rows.split_at(gap);
        let mut stack = below
            .iter()
            .find(|t| !moving.contains(&t.id))
            .and_then(|t| t.stack);
        if let Some(prev) = above.iter().rev().find(|t| !moving.contains(&t.id))
            && let Some(parent) = prev.stack
            && stack != Some(prev.id)
            && inside(p)
        {
            // At the foot of a stack the right side is still inside.
            stack = Some(parent);
        }
        let after = above
            .iter()
            .rev()
            .find(|t| t.stack == stack && !moving.contains(&t.id))
            .map(|t| t.id);
        Some(Place { stack, after })
    }

    pub fn move_header(&self, mut d: HeaderDrag, p: Pt, cx: &mut Context<Self>) -> HeaderDrag {
        d.moved |= passed_threshold(d.pressed, p);
        if !d.moved {
            return d;
        }
        match &mut d.control {
            Control::Order(place) => {
                *place = self.header_place(d.track, d.pressed, p, cx);
            }
            Control::Volume(v) => {
                *v = volume(p, Header::new(self, 0).volume);
                self.turn(Automated::Volume(d.track), *v, false, cx);
            }
            Control::Pan { initial, value } => {
                let delta = p - d.pressed;
                *value = (*initial + f32::from(delta.x - delta.y) as f64 / 64.).clamp(-1., 1.);
                self.turn(Automated::Pan(d.track), *value, false, cx);
            }
        }
        d
    }

    pub fn release_header(&mut self, d: HeaderDrag, cx: &mut Context<Self>) {
        let id = d.track;
        match d.control {
            Control::Volume(v) => return self.turn(Automated::Volume(id), v, true, cx),
            Control::Pan { value, .. } => return self.turn(Automated::Pan(id), value, true, cx),
            Control::Order(_) => {}
        }
        let moving = std::mem::take(&mut self.moving_tracks);
        self.document.update(cx, |w, cx| {
            if !d.moved && d.collapse && w.project().track(id).is_some() {
                w.select_tracks(id, &[id], d.keep_regions, cx);
            }
            if let Control::Order(Some(place)) = d.control
                && let Some((stack, below)) = place.resolve(w.session(), &moving)
            {
                w.change(cx, |s| s.move_tracks_to(&moving, stack, below));
            }
        });
    }
}

/// How far the middle of the handle stays away from the ends of its groove.
const END: f32 = VOLUME.1 / 2.;

// Match the channel strip's expanded travel near unity.
fn volume(p: Pt, area: Rect) -> f64 {
    let usable = area.size.width - px(2. * END);
    let x = f64::from((p.x - area.left() - px(END)) / usable).clamp(0., 1.);
    fader_decibels(x)
}

/// Above the headers, with Global Tracks over the + buttons.
fn tool_buttons(t: &Timeline) -> [Rect; 4] {
    let origin = point(t.areas.headers.left(), t.areas.cycle.top());
    let height = f32::from(t.areas.seek.bottom() - origin.y);
    [8., 40., 72., f32::from(t.areas.headers.size.width) - 33.]
        .map(|x| rect(origin, x, (height - 22.) / 2., 28., 22.))
}

pub fn tools(t: &Timeline, p: &mut Painter) {
    let icons = [
        (Icon::Plus, false),
        (Icon::Duplicate, false),
        (Icon::Automation, t.automation.is_shown),
        (Icon::Globals, t.globals.is_shown),
    ];
    for (b, (icon, is_on)) in tool_buttons(t).into_iter().zip(icons) {
        let (back, colour) = match is_on {
            true => (theme::accent_soft(), theme::accent()),
            false => (theme::control(), theme::text()),
        };
        p.rounded(b, 5., back);
        p.icon(icon, b.center(), 15., b, colour);
    }
}

/// What stands for a track of this kind.
pub fn icon_of(kind: TrackKind) -> Icon {
    match kind {
        TrackKind::Instrument => Icon::Keys,
        TrackKind::Audio => Icon::Wave,
        TrackKind::Folder => Icon::Folder,
        TrackKind::Bus | TrackKind::Output => Icon::Mixer,
    }
}

/// Of the name of a track and what stands beside it.
pub fn ink(silence: Option<Silence>) -> Hsla {
    match silence {
        Some(_) => theme::text_silent(),
        None => theme::text(),
    }
}

/// `bars` has the color of each stack in this frame. All that is in a stack draws its bar, but
/// whether a folder is silent can take a look at all that is in it.
pub fn paint_header(
    t: &Timeline,
    index: usize,
    number: usize,
    track: &Track,
    bars: &mut HashMap<TrackId, Hsla>,
    p: &mut Painter,
    cx: &Context<Timeline>,
) {
    let mut layout = Header::new(t, index);
    let row = layout.row;
    let headers = t.areas.headers;
    if !row.intersects(&headers) {
        return;
    }
    let w = t.document.read(cx);
    let state = w.session().track_state(track.id);
    let stack = w.project().stack_kind(track.id).is_some();
    let depth = w.project().ancestors(track.id).count();
    layout.indent(depth);
    let ready =
        w.session().live_tracks().contains(&track.id) && w.project().instrument(track.id).is_some();
    let recording = w.session().transport().recording
        && w.recording()
            .iter()
            .any(|take| w.session().visible_parent(take.track, false) == track.id);
    let value = |of| w.session().value_of(of).unwrap_or_default();
    let silence = w.session().silence(track.id);
    let selected = w.session().strip_selected(track.id);
    let ink = ink(silence);
    let visible = row.intersect(&headers);
    if selected {
        p.rect(
            row,
            if state.selected {
                theme::control()
            } else {
                theme::also_selected()
            },
        );
    }
    let middle = layout.tile.center().y;
    let number = number.to_string();
    // About 6 px for each digit, in the middle of what is left of the tile.
    let left = px(14. - 3.2 * number.len() as f32);
    let at = point(row.left() + left, middle - px(7.));
    for (level, id) in w
        .project()
        .ancestors(track.id)
        .chain([track.id].into_iter().filter(|_| stack))
        .enumerate()
    {
        let level = if id == track.id {
            depth
        } else {
            depth - 1 - level
        };
        let Some(main) = w.project().track(id) else {
            continue;
        };
        let tint = *bars.entry(id).or_insert_with(|| {
            #[cfg(test)]
            super::regions::BARS_ASKED.set(super::regions::BARS_ASKED.get() + 1);
            let is_silent = w.session().silence(id).is_some();
            colors(main.created, main.colour, is_silent).wave
        });
        p.rect(
            rect(
                row.origin,
                level.min(4) as f32 * 6.,
                0.,
                3.,
                row.size.height.into(),
            ),
            tint,
        );
    }
    if stack {
        let icon = if w.session().closed(track.id, false) {
            Icon::TriangleRight
        } else {
            Icon::TriangleDown
        };
        p.icon(
            icon,
            point(layout.tile.left() - px(13.), middle),
            16.,
            visible,
            ink,
        );
    } else {
        p.label(
            number,
            at + point(px(9. * depth.min(4) as f32), px(0.)),
            visible,
            theme::text_dim(),
        );
    }
    let tile = layout.tile;
    let width = f32::from(tile.size.width);
    let icon = icon_of(track.kind);
    let (back, front) = match silence {
        Some(_) => (theme::control_hover(), ink),
        None => {
            let back = colors(track.created, track.colour, false).wave;
            (back, theme::on(back))
        }
    };
    p.rounded(tile, width * 0.25, back);
    p.icon(icon, tile.center(), width * 0.66, visible, front);
    let locked = w
        .project()
        .instrument(track.id)
        .is_some_and(|s| s.owner.is_some_and(|id| id != w.me()));
    let mut name = layout.name;
    if !layout.compact && track.kind == TrackKind::Audio {
        let b = layout.flex();
        name.size.width -= b.size.width;
        p.rounded(b, 4., theme::control());
        let mode = track
            .flex
            .map_or(n!("Flex Off"), crate::audio_editor::mode_name)
            .look_up();
        p.label(
            format!("{mode}  ▾"),
            b.origin + point(px(5.), px(2.)),
            b.intersect(&headers),
            if track.flex.is_some() {
                ink
            } else {
                theme::text_dim()
            },
        );
    }
    p.label(
        track.name.clone(),
        name.origin + point(px(0.), px(2.)),
        name.intersect(&headers),
        ink,
    );
    let off = match selected {
        true => theme::panel(),
        false => theme::control(),
    };
    let muted = silence == Some(Silence::Muted);
    for (i, (label, on, lit)) in [
        ("M", muted, theme::mute()),
        ("S", state.soloed, theme::cycle()),
        ("R", state.armed || recording, theme::alarm()),
        ("I", state.monitoring, theme::cycle()),
    ]
    .into_iter()
    .enumerate()
    {
        let b = layout.buttons[i];
        if (i == 2 && !track.kind.has_clips() && !stack)
            || (i == 3 && track.kind != TrackKind::Audio)
        {
            continue;
        }
        if i == 2 && locked && !state.armed {
            // Nobody else can play it.
            p.icon(Icon::Lock, b.center(), 13., visible, theme::text_dim());
            continue;
        }
        let bg = if on { lit } else { off };
        let round = b.size.height / 2.;
        let mut corners = Corners::all(round);
        if i == 0 || (i == 2 && track.kind == TrackKind::Audio) {
            (corners.top_right, corners.bottom_right) = (px(0.), px(0.));
        } else if i == 1 || i == 3 {
            (corners.top_left, corners.bottom_left) = (px(0.), px(0.));
        }
        p.shape(b, corners, bg);
        let fg = if on {
            theme::on(lit)
        } else if i == 0 && silence.is_some() {
            theme::mute()
        } else if i == 2 && (ready || track.kind == TrackKind::Audio) {
            theme::alarm()
        } else {
            ink
        };
        let half = match i {
            0 => 4.8,
            3 => 1.6,
            _ => 3.8,
        };
        let at = point(b.center().x - px(half), b.center().y - px(7.));
        p.label(label, at, visible, fg);
    }
    if !muted && !state.soloed {
        let line = layout.buttons[1];
        let line = rect(line.origin, 0., 4., 1., f32::from(line.size.height) - 8.);
        p.rect(line, theme::divider());
    }
    if !layout.compact {
        let db = value(Automated::Volume(track.id));
        let pan = value(Automated::Pan(track.id));
        let groove = layout.volume;
        let levels = t.levels.get(&track.id).copied().unwrap_or_default();
        let knob = groove.left()
            + px(END)
            + (groove.size.width - px(2. * END)) * fader_position(db) as f32;
        let handle = match silence {
            Some(_) => theme::handle_silent(),
            None => theme::handle(),
        };
        p.level_groove(groove, levels, knob, handle);
        if track.kind != TrackKind::Folder {
            let round = |center: Pt, size: f32| rect(center, -size / 2., -size / 2., size, size);
            let center = layout.pan.center();
            p.rounded(round(center, 21.), 10.5, theme::lcd());
            p.rounded(round(center, 15.), 7.5, theme::lit());
            let angle = pan as f32 * 2.35;
            let dot = point(
                center.x + px(5. * angle.sin()),
                center.y - px(5. * angle.cos()),
            );
            p.rounded(round(dot, 3.), 1.5, ink);
        }
    }
    for header in t.lane_headers(index, track.id, cx) {
        paint_lane_header(t, &header, track, off, ink, p, cx);
    }
    if row.bottom() < headers.bottom() {
        p.horizontal_line(row.bottom(), row.left(), row.right(), theme::border());
    }
}

fn paint_lane_header(
    t: &Timeline,
    header: &LaneHeader,
    track: &Track,
    back: Hsla,
    ink: Hsla,
    p: &mut Painter,
    cx: &Context<Timeline>,
) {
    let w = t.document.read(cx);
    let session = w.session();
    let visible = |b: Rect| b.intersect(&t.areas.headers);
    let (of, b) = (header.lane.of, header.parameter);
    if header.lane.index > 0 {
        let row = header.lane.bounds.top();
        let headers = t.areas.headers;
        p.horizontal_line(row, headers.left(), headers.right(), theme::border());
    }
    p.rounded(b, 4., back);
    let colour = match w.project().heard_curve(of) {
        Some(_) => automation::paint::colour(of),
        None => theme::text_dim(),
    };
    p.rounded(rect(b.origin, 6., 6.5, 6., 6.), 3., colour);
    let (name, effect) = t.automation.name_of(of);
    let value = session
        .value_of(of)
        .map(|value| automation::control_text(session, of, value));
    // There is seldom room for all of it. The name of the effect comes last.
    let parts = [Some(name), value.as_deref(), effect];
    let text = parts.into_iter().flatten().collect::<Vec<_>>().join("  ");
    let mut room = visible(b);
    room.size.width -= px(16.);
    p.label(text, b.origin + point(px(17.), px(2.5)), room, ink);
    let chevron = point(b.right() - px(9.), b.center().y);
    p.icon(Icon::Chevron, chevron, 9., visible(b), theme::text_dim());
    if let Some(b) = header.triangle {
        let icon = match t.automation.is_open(track.id) {
            true => Icon::TriangleDown,
            false => Icon::TriangleRight,
        };
        p.icon(icon, b.center(), 9., visible(b), theme::text_dim());
    }
    if let Some(b) = header.mode {
        let has_curves = !w.project().automated(track.id).is_empty();
        let (text, colour) = mode(
            session.automation_mode(track.id),
            track.ignores_automation,
            has_curves,
        );
        p.rounded(b, 4., back);
        let width = match text.is_ascii() {
            true => px(text.len() as f32 * 6.),
            false => p.label_width(text),
        };
        let at = point(b.center().x - width / 2., b.top() + px(2.5));
        p.label(text, at, visible(b), colour);
    }
    for (b, icon) in [(header.add, Icon::Plus), (header.remove, Icon::Close)] {
        if let Some(b) = b {
            p.rounded(b, 4., back);
            p.icon(icon, b.center(), 11., visible(b), ink);
        }
    }
}

/// How the mode of a track is written: a warning where something can be changed.
pub fn mode(mode: AutomationMode, is_ignored: bool, has_curves: bool) -> (&'static str, Hsla) {
    let colour = match mode {
        _ if is_ignored => return (t!("Off"), theme::text_dim()),
        AutomationMode::Read if has_curves => theme::accent(),
        AutomationMode::Read => theme::text_dim(),
        AutomationMode::Touch | AutomationMode::Latch => theme::cycle(),
        AutomationMode::Write => theme::alarm(),
    };
    (mode_name(mode), colour)
}

/// As in Logic Pro, these stay English.
pub fn mode_name(mode: AutomationMode) -> &'static str {
    match mode {
        AutomationMode::Read => "Read",
        AutomationMode::Touch => "Touch",
        AutomationMode::Latch => "Latch",
        AutomationMode::Write => "Write",
    }
}

pub fn insertion(t: &Timeline, p: &mut Painter, cx: &App) {
    let Some(Gesture::Header(HeaderDrag {
        control: Control::Order(Some(place)),
        ..
    })) = t.gesture
    else {
        return;
    };
    let session = t.document.read(cx).session();
    let Some((stack, _)) = place.resolve(session, &t.moving_tracks) else {
        return;
    };
    let rows = session.visible_tracks(false);
    let mut row = 0;
    if let Some(id) = place.after.or(stack) {
        let visible = session.visible_parent(id, false);
        let Some(i) = rows.iter().position(|t| t.id == visible) else {
            return;
        };
        row = i + 1;
        if place.after.is_some() {
            // A drop after an open stack goes below its last visible child.
            while row < rows.len()
                && session
                    .project()
                    .ancestors(rows[row].id)
                    .any(|p| p == visible)
            {
                row += 1;
            }
        }
    }
    let depth = stack.map_or(0, |p| 1 + session.project().ancestors(p).count());
    let y = t.areas.headers.top() + px(t.y_of_row(row));
    let at = point(t.areas.headers.left() + px(depth.min(4) as f32 * 9.), y);
    p.rect(
        rect(at, 0., -1., (t.areas.headers.right() - at.x).into(), 2.).intersect(&t.areas.headers),
        theme::accent(),
    );
}
