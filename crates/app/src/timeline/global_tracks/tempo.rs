//! The tempo of the song as a line with points: input.

use std::collections::BTreeSet;

use gpui::{
    Axis, Bounds, Context, CursorStyle, EventEmitter, Modifiers, MouseDownEvent, MouseMoveEvent,
    Pixels, px,
};
use moss_project_model::{
    Automated, Bpm, MAX_TIME, Point as CurvePoint, PointId, Project, TempoPoint, Ticks,
};

use super::{GlobalTrack, Pt, Selected};
use crate::menus::Popup;
use crate::musical_time::bpm_text;
use crate::timeline::{Gesture, Timeline, Tool, passed_threshold};
use crate::widgets;

/// Between the edges of the lane and what it can show.
const MARGIN: f32 = 9.0;
/// So close to a point or a line, the pointer means it.
const REACH: f32 = 6.0;
/// Points closer together than this have no room for a handle between them.
const ROOM_FOR_HANDLE: f32 = 18.0;
/// This much of the way to the next tempo, a drag begins to make a ramp.
const RAMP_BEGINS: f64 = 0.08;

const TEMPO: Automated = Automated::Tempo;

/// The user wants to type this tempo. `None` is the one at the start of the song.
pub struct EditTempo(pub Option<PointId>);

impl EventEmitter<EditTempo> for Timeline {}

/// The tempo track as it is laid out, and the tempos between which it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TempoLane {
    pub bounds: Bounds<Pixels>,
    pub low: f64,
    pub high: f64,
}

impl TempoLane {
    fn travel(&self) -> f64 {
        f64::from(f32::from(self.bounds.size.height) - 2.0 * MARGIN).max(1.0)
    }

    pub fn y_of(&self, bpm: f64) -> Pixels {
        let height = (bpm - self.low) / (self.high - self.low);
        self.bounds.bottom() - px(MARGIN + (height * self.travel()) as f32)
    }

    /// Goes on above and below the lane.
    fn bpm_at(&self, y: Pixels) -> f64 {
        let height = f64::from(f32::from(self.bounds.bottom() - y) - MARGIN) / self.travel();
        self.low + height * (self.high - self.low)
    }
}

/// The tempos that a lane shows: all that there are, with some room to drag them.
fn range(project: &Project) -> (f64, f64) {
    let tempos = project.tempo_points().map(|point| point.bpm.get());
    let (low, high) = tempos.fold((f64::MAX, f64::MIN), |(low, high), bpm| {
        (low.min(bpm), high.max(bpm))
    });
    let room = ((high - low) * 0.2).max(15.0);
    let low = ((low - room) / 5.0).floor() * 5.0;
    let high = ((high + room) / 5.0).ceil() * 5.0;
    (low.max(Bpm::MIN), high.min(Bpm::MAX))
}

/// A drag in the tempo track.
#[derive(Clone, Copy, Debug)]
pub struct TempoDrag {
    lane: TempoLane,
    pressed: Pt,
    /// The view can move while the button is down.
    pressed_tick: f64,
    now: Pt,
    modifiers: Modifiers,
    has_moved: bool,
    kind: Kind,
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    /// The selected points, by one of them: in time, or up and down.
    Points {
        grabbed: Option<PointId>,
        along: Option<Axis>,
    },
    /// A point that is not there yet.
    New { tick: Ticks, bpm: f64 },
    /// The way that a tempo leads to the next one.
    Ramp { from: Option<PointId> },
    /// Selects the points in a range.
    Range { extend: bool },
}

impl TempoDrag {
    pub fn cursor(&self) -> CursorStyle {
        match self.kind {
            Kind::Points { .. } | Kind::New { .. } => CursorStyle::ClosedHand,
            Kind::Ramp { .. } => CursorStyle::ResizeUpDown,
            Kind::Range { .. } => CursorStyle::IBeam,
        }
    }

    /// Whole beats per minute are what one wants most of the time.
    fn rounded(&self, bpm: f64) -> f64 {
        let fine = if self.is_fine() { 10.0 } else { 1.0 };
        ((bpm * fine).round() / fine).clamp(Bpm::MIN, Bpm::MAX)
    }

    fn is_fine(&self) -> bool {
        self.modifiers.shift || self.modifiers.control
    }
}

enum Under {
    Point(Option<PointId>),
    /// Where one drags the way to the next point.
    Handle(Option<PointId>),
    /// The line after this point.
    Line(Option<PointId>),
    Nothing,
}

/// What is drawn of the tempo while it is being changed.
pub struct Shown {
    pub points: Vec<TempoPoint>,
    /// The one whose value is written next to it.
    pub grabbed: Option<Option<PointId>>,
}

/// Where the line from `a` to `b` is, from 0 at the one to 1 at the other.
pub fn way(bend: f64, along: f64) -> f64 {
    along + bend * along * (1.0 - along)
}

impl Timeline {
    /// `None` if it is hidden.
    pub fn tempo_lane(&self, cx: &Context<Self>) -> Option<TempoLane> {
        let mut rows = self.global_rows();
        let (_, bounds) = rows.find(|(track, _)| *track == GlobalTrack::Tempo)?;
        let (low, high) = match &self.gesture {
            // The scale must not run away from the hand.
            Some(Gesture::Tempo(drag)) => (drag.lane.low, drag.lane.high),
            _ => range(self.document.read(cx).project()),
        };
        Some(TempoLane { bounds, low, high })
    }

    fn tempo_points(&self, cx: &Context<Self>) -> Vec<TempoPoint> {
        self.document.read(cx).project().tempo_points().collect()
    }

    pub fn tempo_place(&self, lane: &TempoLane, tick: f64, bpm: f64) -> Pt {
        let x = lane.bounds.left() + px(self.viewport.x_of(tick));
        gpui::point(x, lane.y_of(bpm))
    }

    /// Where one drags the way from one point to the next: at the corner of a step,
    /// or in the middle of a ramp.
    pub fn ramp_handle(&self, lane: &TempoLane, a: &TempoPoint, b: &TempoPoint) -> Option<Pt> {
        let length = (b.tick - a.tick) as f64;
        let has_room = length / self.viewport.ticks_per_px() >= f64::from(ROOM_FOR_HANDLE);
        let (from, to) = (a.bpm.get(), b.bpm.get());
        (has_room && from != to).then(|| match a.bend {
            None => self.tempo_place(lane, b.tick as f64, from),
            Some(bend) => {
                let bpm = from + (to - from) * way(bend, 0.5);
                self.tempo_place(lane, a.tick as f64 + length / 2.0, bpm)
            }
        })
    }

    fn tempo_under(&self, lane: &TempoLane, p: Pt, cx: &Context<Self>) -> Under {
        let points = self.tempo_points(cx);
        let near = |at: Pt| (at - p).magnitude();
        let nearest = |places: Vec<(Pt, Option<PointId>)>| {
            let nearest = places
                .into_iter()
                .min_by(|a, b| near(a.0).total_cmp(&near(b.0)));
            nearest.filter(|(at, _)| near(*at) <= f64::from(REACH + 1.0))
        };
        let place = |it: &TempoPoint| self.tempo_place(lane, it.tick as f64, it.bpm.get());
        let all = points.iter().map(|point| (place(point), point.id));
        if let Some((_, id)) = nearest(all.collect()) {
            return Under::Point(id);
        }
        let pairs = points.iter().zip(points.iter().skip(1));
        let handles = pairs.filter_map(|(a, b)| Some((self.ramp_handle(lane, a, b)?, a.id)));
        if let Some((_, id)) = nearest(handles.collect()) {
            return Under::Handle(id);
        }
        let tick = self.tick_under(p);
        let project = self.document.read(cx).project();
        let y = lane.y_of(project.tempo().bpm_at(tick.max(0.0)).get());
        match (y - p.y).abs() <= px(REACH) && tick >= 0.0 {
            true => Under::Line(project.tempo_point_at(tick as Ticks).id),
            false => Under::Nothing,
        }
    }

    pub fn tempo_cursor(&self, p: Pt, cx: &Context<Self>) -> Option<CursorStyle> {
        let lane = self.tempo_lane(cx)?;
        Some(match self.tempo_under(&lane, p, cx) {
            Under::Point(_) => CursorStyle::OpenHand,
            _ if self.tool == Tool::Pencil => CursorStyle::Crosshair,
            Under::Handle(_) | Under::Line(_) => CursorStyle::ResizeUpDown,
            Under::Nothing => CursorStyle::Arrow,
        })
    }

    pub fn is_tempo_selected(&self, id: Option<PointId>) -> bool {
        matches!(&self.globals.selected, Selected::Tempo(ids) if ids.contains(&id))
    }

    fn select_tempo(
        &mut self,
        ids: impl IntoIterator<Item = Option<PointId>>,
        cx: &mut Context<Self>,
    ) {
        let ids = ids.into_iter().collect();
        self.select_global(Selected::Tempo(ids), cx);
    }

    pub fn press_tempo(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let (p, m) = (event.position, event.modifiers);
        let Some(lane) = self.tempo_lane(cx) else {
            return;
        };
        let under = self.tempo_under(&lane, p, cx);
        let made = self.globals.made.take();
        let is_double = event.click_count == 2;
        let project = self.document.read(cx).project();
        let creates = match self.tool {
            Tool::Pencil => event.click_count == 1,
            _ => is_double,
        };
        let is_new = creates && matches!(under, Under::Line(_) | Under::Nothing);
        let kind = if is_new {
            let tick = self.place_under(p, cx);
            // On the line, a new point changes nothing before it is dragged.
            let bpm = match under {
                Under::Line(_) => project.tempo().bpm_at(tick as f64).get(),
                _ => lane.bpm_at(p.y).round(),
            };
            Kind::New { tick, bpm }
        } else {
            match under {
                Under::Point(Some(id))
                    if widgets::deletes_with_double_click(event) && made != Some(id) =>
                {
                    return self.delete_tempo(&[Some(id)].into(), cx);
                }
                Under::Point(id) => {
                    if widgets::adds_to_selection(m) && !m.alt {
                        let mut ids = match &self.globals.selected {
                            Selected::Tempo(ids) => ids.clone(),
                            _ => BTreeSet::new(),
                        };
                        if !ids.remove(&id) {
                            ids.insert(id);
                        }
                        self.select_tempo(ids, cx);
                    } else if !self.is_tempo_selected(id) {
                        self.select_tempo([id], cx);
                    }
                    Kind::Points {
                        grabbed: id,
                        along: None,
                    }
                }
                Under::Handle(from) if is_double => return self.bend_tempo(&[from], None, cx),
                Under::Handle(from) => {
                    let points = self.tempo_points(cx);
                    self.select_tempo(ends_of(&points, from), cx);
                    Kind::Ramp { from }
                }
                Under::Line(from) => {
                    // A ramp goes up and down with both of its ends.
                    let points = self.tempo_points(cx);
                    let ends = ends_of(&points, from);
                    let is_ramp = points.iter().any(|it| it.id == from && it.bend.is_some());
                    let ends = if is_ramp { ends } else { vec![from] };
                    if !ends.iter().all(|id| self.is_tempo_selected(*id)) {
                        self.select_tempo(ends, cx);
                    }
                    Kind::Points {
                        grabbed: from,
                        along: Some(Axis::Vertical),
                    }
                }
                Under::Nothing => {
                    let extend = widgets::adds_to_selection(m);
                    if !extend || !matches!(self.globals.selected, Selected::Tempo(_)) {
                        self.select_tempo([], cx);
                    }
                    Kind::Range { extend }
                }
            }
        };
        self.gesture = Some(Gesture::Tempo(TempoDrag {
            lane,
            pressed: p,
            pressed_tick: self.tick_under(p),
            now: p,
            modifiers: m,
            has_moved: false,
            kind,
        }));
    }

    pub fn move_tempo(&self, mut drag: TempoDrag, event: &MouseMoveEvent) -> TempoDrag {
        drag.has_moved |= passed_threshold(drag.pressed, event.position);
        drag.modifiers = event.modifiers;
        drag.now = event.position;
        if let Kind::Points { along, grabbed } = &mut drag.kind
            && drag.has_moved
            && along.is_none()
        {
            let delta = drag.now - drag.pressed;
            // The start of the song stays where it is.
            let sideways = grabbed.is_some() && delta.x.abs() > delta.y.abs();
            *along = Some(match sideways {
                true => Axis::Horizontal,
                false => Axis::Vertical,
            });
        }
        drag
    }

    /// Where the selected points would be if the button were released now.
    fn dragged_tempo(&self, drag: &TempoDrag, cx: &Context<Self>) -> Vec<TempoPoint> {
        let Kind::Points {
            grabbed,
            along: Some(along),
        } = drag.kind
        else {
            return Vec::new();
        };
        let points = self.tempo_points(cx);
        let Some(anchor) = points.iter().find(|it| it.id == grabbed).copied() else {
            return Vec::new();
        };
        let is_sideways = along == Axis::Horizontal;
        let mut moved = points;
        moved.retain(|it| self.is_tempo_selected(it.id) && !(is_sideways && it.id.is_none()));
        let (Some(first), Some(last)) = (moved.first().copied(), moved.last().copied()) else {
            return Vec::new();
        };
        if is_sideways {
            let tick = anchor.tick as f64 + self.tick_under(drag.now) - drag.pressed_tick;
            let to = self.snapped(tick, drag.modifiers, cx);
            let signature = self.document.read(cx).project().bars().at(0).signature;
            let earliest = self.grid.division_in(signature).min(first.tick);
            let later = (to - anchor.tick)
                .clamp(earliest - first.tick, MAX_TIME.max(last.tick) - last.tick);
            for it in &mut moved {
                it.tick += later;
            }
            return moved;
        }
        let fine = if drag.is_fine() { 0.1 } else { 1.0 };
        let up = (drag.lane.bpm_at(drag.now.y) - drag.lane.bpm_at(drag.pressed.y)) * fine;
        let up = drag.rounded(anchor.bpm.get() + up) - anchor.bpm.get();
        for it in &mut moved {
            it.bpm = Bpm::new(it.bpm.get() + up).unwrap_or(it.bpm);
        }
        moved
    }

    /// The bend that the hand gives to the way after a point.
    fn dragged_ramp(&self, drag: &TempoDrag, a: &TempoPoint, b: &TempoPoint) -> Option<f64> {
        let (from, to) = (a.bpm.get(), b.bpm.get());
        // The middle of the ramp goes where the hand is.
        let height = (drag.lane.bpm_at(drag.now.y) - from) / (to - from);
        (height.is_finite() && height >= RAMP_BEGINS)
            .then(|| ((height - 0.5) * 4.0).clamp(-1.0, 1.0))
    }

    /// Where a new point is while it is dragged.
    fn new_tempo(&self, drag: &TempoDrag, cx: &Context<Self>) -> Option<TempoPoint> {
        let Kind::New { mut tick, mut bpm } = drag.kind else {
            return None;
        };
        let delta = drag.now - drag.pressed;
        if drag.has_moved {
            if delta.x.abs() > px(REACH) {
                let to = self.tick_under(drag.now);
                tick = self.snapped(to, drag.modifiers, cx).clamp(0, MAX_TIME);
            }
            let fine = if drag.is_fine() { 0.1 } else { 1.0 };
            let up = (drag.lane.bpm_at(drag.now.y) - drag.lane.bpm_at(drag.pressed.y)) * fine;
            bpm = drag.rounded(bpm + up);
        }
        let project = self.document.read(cx).project();
        let before = project.tempo_point_at(tick);
        Some(TempoPoint {
            id: (tick > 0).then(|| PointId::from_raw(0)),
            tick,
            bpm: Bpm::new(bpm)?,
            // In the middle of a ramp, the way goes on.
            bend: match before.tick == tick {
                true => before.bend,
                false => project.ramp_split_at(tick)[1],
            },
        })
    }

    /// The tempo, with what a drag would make of it.
    pub fn shown_tempo(&self, cx: &Context<Self>) -> Shown {
        let mut points = self.tempo_points(cx);
        let mut grabbed = None;
        let drag = match &self.gesture {
            Some(Gesture::Tempo(drag)) => drag,
            _ => return Shown { points, grabbed },
        };
        match drag.kind {
            Kind::Points { grabbed: by, along } if drag.has_moved => {
                let moved = self.dragged_tempo(drag, cx);
                let is_sideways = along == Some(Axis::Horizontal);
                let range =
                    moved.first().map_or(0, |it| it.tick)..=moved.last().map_or(0, |it| it.tick);
                let editor = self.document.read(cx).session().editor();
                let passed = editor.passed_points(TEMPO, &curve_points(&moved));
                points.retain(|it| match (is_sideways, drag.modifiers.alt) {
                    (true, true) => it.id.is_none() || !range.contains(&it.tick),
                    _ => {
                        !moved.iter().any(|new| new.id == it.id)
                            && !it.id.is_some_and(|id| passed.contains(&id))
                    }
                });
                points.extend(moved);
                grabbed = Some(by);
            }
            Kind::New { .. } => {
                if let Some(new) = self.new_tempo(drag, cx) {
                    let project = self.document.read(cx).project();
                    if let Some(before) = points.iter_mut().rfind(|it| it.tick < new.tick)
                        && !points_at(project, new.tick)
                    {
                        before.bend = project.ramp_split_at(new.tick)[0];
                    }
                    points.retain(|it| it.tick != new.tick);
                    points.push(new);
                    grabbed = Some(new.id);
                }
            }
            Kind::Ramp { from } if drag.has_moved => {
                let index = points.iter().position(|it| it.id == from);
                if let Some(index) = index
                    && let Some(next) = points.get(index + 1)
                {
                    points[index].bend = self.dragged_ramp(drag, &points[index], next);
                }
            }
            _ => {}
        }
        points.sort_by_key(|point| point.tick);
        Shown { points, grabbed }
    }

    /// What a drag is about to do, next to the pointer.
    pub fn tempo_tag(&self, cx: &Context<Self>) -> Option<(Pt, String)> {
        let Some(Gesture::Tempo(drag)) = &self.gesture else {
            return None;
        };
        let shown = self.shown_tempo(cx);
        let text = if let Some(id) = shown.grabbed {
            let point = shown.points.iter().rfind(|point| point.id == id)?;
            let position = self.position_text(point.tick, cx);
            t!(
                "{bpm} BPM   at  {position}",
                bpm = bpm_text(point.bpm),
                position
            )
        } else if let Kind::Ramp { from } = drag.kind
            && drag.has_moved
        {
            let point = shown.points.iter().find(|point| point.id == from)?;
            match point.bend {
                None => t!("Jump to the next tempo").into(),
                Some(bend) => t!(
                    "Ramp   {percent} %",
                    percent = format_args!("{:+.0}", bend * 100.0)
                ),
            }
        } else {
            return None;
        };
        Some((drag.now, text))
    }

    /// The range of a drag over the background, for drawing.
    pub fn tempo_range(&self) -> Option<(Pixels, Pixels)> {
        match &self.gesture {
            Some(Gesture::Tempo(drag)) if drag.has_moved => matches!(drag.kind, Kind::Range { .. })
                .then(|| {
                    let x = self.areas.lanes.left() + px(self.viewport.x_of(drag.pressed_tick));
                    (x.min(drag.now.x), x.max(drag.now.x))
                }),
            _ => None,
        }
    }

    pub fn release_tempo(&mut self, drag: TempoDrag, cx: &mut Context<Self>) {
        match drag.kind {
            Kind::Points { grabbed, along } if !drag.has_moved => {
                if !self.ctrl.adds_to_selection(drag.modifiers) && along.is_none() {
                    self.select_tempo([grabbed], cx);
                }
            }
            Kind::Points { along, .. } => {
                let moved = self.dragged_tempo(&drag, cx);
                match along {
                    Some(Axis::Horizontal) if drag.modifiers.alt => {
                        let changes: Vec<_> = moved.iter().map(change).collect();
                        self.write_tempo(n!("Copy Tempo Points").0, &changes, cx);
                    }
                    Some(Axis::Horizontal) => {
                        let moved = curve_points(&moved);
                        self.document
                            .update(cx, |w, cx| w.edit(cx, |e| e.move_points(TEMPO, &moved)));
                    }
                    _ => self.set_tempos(&moved, cx),
                }
            }
            Kind::New { .. } => {
                if let Some(new) = self.new_tempo(&drag, cx) {
                    self.put_tempo(new.tick, Some(new.bpm), cx);
                }
            }
            Kind::Ramp { from } if drag.has_moved => {
                let points = self.tempo_points(cx);
                let index = points.iter().position(|it| it.id == from);
                if let Some(index) = index
                    && let Some(next) = points.get(index + 1)
                {
                    let bend = self.dragged_ramp(&drag, &points[index], next);
                    self.bend_tempo(&[from], bend, cx);
                }
            }
            Kind::Range { extend } if drag.has_moved => {
                let to = self.tick_under(drag.now);
                let range = drag.pressed_tick.min(to)..=drag.pressed_tick.max(to);
                let points = self.tempo_points(cx);
                let inside = points.iter().filter(|it| range.contains(&(it.tick as f64)));
                let mut ids: BTreeSet<_> = inside.map(|it| it.id).collect();
                if extend && let Selected::Tempo(old) = &self.globals.selected {
                    ids.extend(old);
                }
                self.select_tempo(ids, cx);
            }
            Kind::Ramp { .. } | Kind::Range { .. } => {}
        }
    }

    // ---- edits -----------------------------------------------------------

    /// Puts changes of the tempo into the song, and selects them.
    fn write_tempo(
        &mut self,
        label: &str,
        changes: &[(Ticks, Bpm, Option<f64>)],
        cx: &mut Context<Self>,
    ) {
        let new = self.document.update(cx, |w, cx| {
            w.edit(cx, |e| e.group(label, |e| e.write_tempo(changes)))
        });
        let Some(new) = new else {
            return;
        };
        self.globals.made = new.first().copied();
        let has_start = changes.iter().any(|change| change.0 == 0);
        let start = has_start.then_some(None);
        self.select_tempo(new.into_iter().map(Some).chain(start), cx);
    }

    fn set_tempos(&self, points: &[TempoPoint], cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            w.edit(cx, |e| {
                e.group(n!("Change Tempo").0, |e| {
                    if let Some(start) = points.iter().find(|it| it.id.is_none()) {
                        e.set_bpm(start.bpm)?;
                    }
                    e.change_points(TEMPO, &curve_points(points), n!("Change Tempo").0)
                })
            })
        });
    }

    /// Gives the way after these points a shape, or makes a step of it.
    pub fn bend_tempo(
        &mut self,
        points: &[Option<PointId>],
        bend: Option<f64>,
        cx: &mut Context<Self>,
    ) {
        // The last one leads nowhere.
        let last = self.document.read(cx).project().tempo_points().last();
        let points = points.iter().copied();
        let points: Vec<_> = points
            .filter(|id| last.map(|it| it.id) != Some(*id))
            .collect();
        if points.is_empty() {
            return;
        }
        let ids: Vec<_> = points.iter().flatten().copied().collect();
        self.document.update(cx, |w, cx| {
            w.edit(cx, |e| {
                e.group(n!("Change Tempo Ramp").0, |e| {
                    if points.contains(&None) {
                        e.bend_tempo_start(bend)?;
                    }
                    e.bend_points(TEMPO, &ids, bend)
                })
            })
        });
    }

    pub fn delete_tempo(&mut self, points: &BTreeSet<Option<PointId>>, cx: &mut Context<Self>) {
        let ids: Vec<_> = points.iter().flatten().copied().collect();
        if !ids.is_empty() {
            self.document
                .update(cx, |w, cx| w.edit(cx, |e| e.delete_points(TEMPO, &ids)));
        }
        self.select_tempo([], cx);
    }

    /// Adds a point that changes nothing yet.
    pub fn add_tempo(&mut self, at: Ticks, cx: &mut Context<Self>) {
        let project = self.document.read(cx).project();
        let before = project.tempo_point_at(at);
        if before.tick == at {
            return self.select_tempo([before.id], cx);
        }
        self.put_tempo(at, None, cx);
    }

    fn put_tempo(&mut self, at: Ticks, bpm: Option<Bpm>, cx: &mut Context<Self>) {
        let new = (self.document).update(cx, |w, cx| w.edit(cx, |e| e.add_tempo_point(at, bpm)));
        if let Some(new) = new {
            self.globals.made = new;
            self.select_tempo([new], cx);
        }
    }

    /// Returns false if no points are selected.
    pub fn copy_tempo(&mut self, cx: &Context<Self>) -> bool {
        let points = self.tempo_points(cx);
        let selected = points.iter().filter(|it| self.is_tempo_selected(it.id));
        let mut copied: Vec<_> = selected.map(change).collect();
        let Some(first) = copied.first().map(|it| it.0) else {
            return false;
        };
        for it in &mut copied {
            it.0 -= first;
        }
        self.globals.copied_chords.clear();
        self.globals.copied = copied;
        self.automation.copied.clear();
        true
    }

    pub fn paste_tempo(&mut self, at: Ticks, cx: &mut Context<Self>) {
        let copied = self.globals.copied.iter();
        let changes: Vec<_> = copied
            .map(|(tick, bpm, bend)| (at + tick, *bpm, *bend))
            .filter(|(tick, ..)| *tick < MAX_TIME)
            .collect();
        self.write_tempo(n!("Paste Tempo Points").0, &changes, cx);
    }

    pub(super) fn tempo_popup(&mut self, p: Pt, cx: &mut Context<Self>) -> Popup {
        let at = self.place_under(p, cx);
        let under = self
            .tempo_lane(cx)
            .map(|lane| self.tempo_under(&lane, p, cx));
        let point = match under {
            Some(Under::Point(id)) if self.is_tempo_selected(id) => id,
            // On the way to the next tempo one means this way, and not all others
            // that begin at a selected point.
            Some(Under::Point(id) | Under::Handle(id) | Under::Line(id)) => {
                self.select_tempo([id], cx);
                id
            }
            _ => {
                self.select_tempo([], cx);
                self.document.read(cx).project().tempo_point_at(at).id
            }
        };
        Popup::Tempo { at, point }
    }
}

fn points_at(project: &Project, tick: Ticks) -> bool {
    project.tempo_point_at(tick).tick == tick
}

/// A point and the one after it.
fn ends_of(points: &[TempoPoint], from: Option<PointId>) -> Vec<Option<PointId>> {
    let from = points.iter().skip_while(|point| point.id != from);
    from.take(2).map(|point| point.id).collect()
}

fn change(point: &TempoPoint) -> (Ticks, Bpm, Option<f64>) {
    (point.tick, point.bpm, point.bend)
}

/// Without the start of the song, which is no point of the curve.
fn curve_points(points: &[TempoPoint]) -> Vec<CurvePoint> {
    let points = points.iter().filter_map(|point| {
        Some(CurvePoint {
            id: point.id?,
            tick: point.tick,
            value: point.bpm.get(),
            // Its ramps are changed on their own.
            bend: Default::default(),
        })
    });
    points.collect()
}
