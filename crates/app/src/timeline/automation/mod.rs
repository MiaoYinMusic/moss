//! Curves of automation in the tracks area: over the regions of a track, and in
//! lanes of their own below it. They are painted in [`crate::timeline::automation::paint`].

pub(super) mod paint;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    App, Axis, Bounds, Context, CursorStyle, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, Window, px, size,
};
use moss_effects::{Kind as KnobKind, Parameter};
use moss_project_model::{
    Automated, Bend, Curve, Editor, MAX_TIME, Motion, Point as CurvePoint, PointId, Project, Slot,
    Ticks, TrackId,
};
use moss_project_session::{
    Session, built_in_parameter, thin_automation, wave_synth::is_wave_synth,
};
use moss_ui_kit::{parameters, words};

use crate::menus::Popup;
use crate::presenters::wave_synth;
use crate::timeline::global_tracks::Selected;
use crate::timeline::paint::{clip_inset, clip_title_bottom};
use crate::timeline::{Gesture, SIDEWAYS, Timeline, Tool, passed_threshold};
use crate::widgets;

type Pt = Point<Pixels>;

/// A lane below a track. It does not grow with the tracks.
pub const LANE_HEIGHT: f32 = 58.0;
/// Over the regions of lower tracks there is no room for a curve.
const MIN_TRACK_HEIGHT: f32 = 44.0;
/// Between the edge of a lane and the end of the travel of a fader.
const MARGIN: f32 = 5.0;
/// So close to a point or a line, the pointer means it.
const REACH: f32 = 6.0;
/// A shorter line has no dot, so that there is room beside it for a new point.
const ROOM_FOR_DOT: f32 = 40.0;
/// A line that goes less than this up or down is level: there is nothing to bend.
const LEVEL: f32 = 3.0;
/// How far a drawn curve may be from the hand, of the whole travel.
const TOLERANCE: f64 = 0.004;
/// The same for points that one can do without.
const REDUNDANT: f64 = 0.0005;

/// What Moss or another plug-in calls it. Only the words of Moss are looked up.
pub fn control_name(project: &Project, of: Automated, english: String) -> String {
    match of {
        Automated::Parameter(..) => english,
        Automated::Knob(slot, id) => project
            .slot(slot)
            .and_then(|slot| knob_name(slot, id))
            .unwrap_or(english),
        _ => words::say(&english),
    }
}

fn knob_name(slot: &Slot, id: u16) -> Option<String> {
    let knob = built_in_parameter(slot, id)?;
    if is_wave_synth(&slot.device) {
        return wave_synth::knob_name(slot, id);
    }
    let name = parameters::name_of(knob);
    Some(match knob.group {
        "" => name.into(),
        group => format!("{} {name}", words::text("", group)),
    })
}

/// How a value of it is written, with its unit.
pub fn control_text(session: &Session, of: Automated, value: f64) -> String {
    match knob(session.project(), of) {
        Some(it) if !matches!(it.kind, KnobKind::Range { .. }) => {
            parameters::value_of(it, it.from_unit(value))
        }
        None if matches!(of, Automated::Mute(_)) => match value >= 0.5 {
            true => t!("On").into(),
            false => t!("Off").into(),
        },
        _ => session.text_of(of, value),
    }
}

/// What a curve moves, if that is a knob of Moss.
fn knob(project: &Project, of: Automated) -> Option<&'static Parameter> {
    let Automated::Knob(slot, id) = of else {
        return None;
    };
    built_in_parameter(project.slot(slot)?, id)
}

/// A drawn curve with few points. Two items of a menu can lie closer together than
/// [`TOLERANCE`]. A line between two points of the same item stays on it, so each stretch on
/// one item is thinned alone.
fn thinned(project: &Project, of: Automated, drawn: &[(Ticks, f64)]) -> Vec<(Ticks, f64)> {
    let menu = knob(project, of).filter(|it| !matches!(it.kind, KnobKind::Range { .. }));
    let item = |value| menu.map(|it| it.from_unit(value));
    let stretches = drawn.chunk_by(|a, b| item(a.1) == item(b.1));
    stretches
        .flat_map(|stretch| of.thinned(stretch, TOLERANCE))
        .collect()
}

/// Times from the first copied point, heights, and the lines between them.
type Copied = Vec<(Ticks, f64, Bend)>;

/// How the curves are looked at and worked with in this window.
#[derive(Default)]
pub struct Automation {
    pub is_shown: bool,
    /// What is shown over the regions of a track. Otherwise it is the volume.
    over: HashMap<TrackId, Automated>,
    /// What the lanes below it show.
    below: HashMap<TrackId, Vec<Automated>>,
    /// The tracks with lanes that are not hidden.
    open: HashSet<TrackId>,
    /// The active curve and its selected points. Cut clears the points but
    /// leaves the lane active for Paste.
    selected: Option<(Automated, BTreeSet<PointId>)>,
    /// The point that the last click made.
    made: Option<PointId>,
    /// What the pencil has drawn so far.
    drawn: BTreeMap<Ticks, f64>,
    pub copied: Copied,
    /// What kind of knob they moved, with the items if it was a menu.
    copied_kind: Option<KnobKind>,
    /// The effect, if it belongs to one, and the name there.
    names: HashMap<Automated, (Option<String>, String)>,
}

impl Automation {
    fn over(&self, track: TrackId, project: &Project) -> Automated {
        let chosen = self.over.get(&track).copied();
        let is_there = |of: &Automated| project.track_of(*of) == Some(track);
        chosen.filter(is_there).unwrap_or(Automated::Volume(track))
    }

    fn below<'a>(
        &'a self,
        track: TrackId,
        project: &'a Project,
    ) -> impl Iterator<Item = Automated> + 'a {
        let is_open = self.is_shown && self.open.contains(&track);
        let lanes = self.below.get(&track).filter(|_| is_open);
        let lanes = lanes.into_iter().flatten().copied();
        // A removed main parameter falls back to Volume. Keep its other
        // lane for Undo, but show Volume only once.
        let over = self.over(track, project);
        lanes.filter(move |of| *of != over && project.track_of(*of) == Some(track))
    }

    /// The height of the lanes below this track.
    pub fn height(&self, track: TrackId, project: &Project) -> f32 {
        self.below(track, project).count() as f32 * LANE_HEIGHT
    }

    pub fn is_open(&self, track: TrackId) -> bool {
        self.open.contains(&track)
    }

    pub fn is_selected(&self, of: Automated, id: PointId) -> bool {
        self.selected_on(of).is_some_and(|ids| ids.contains(&id))
    }

    fn selected_on(&self, of: Automated) -> Option<&BTreeSet<PointId>> {
        let (curve, ids) = self.selected.as_ref()?;
        (*curve == of).then_some(ids)
    }

    /// What a lane is called, and the effect that it belongs to.
    pub fn name_of(&self, of: Automated) -> (&str, Option<&str>) {
        let name = self.names.get(&of);
        name.map_or(("", None), |(effect, name)| (name, effect.as_deref()))
    }

    pub fn deselect(&mut self) {
        self.selected = None;
    }

    pub(crate) fn follow_selection(&mut self, w: &crate::project_window::workspace::Workspace) {
        let selection = w.selection();
        if let Some((of, _)) = &self.selected
            && (!selection.regions.is_empty() || w.project().track_of(*of) != selection.track)
        {
            self.deselect();
        }
    }

    fn selected_points(&self) -> Option<(Automated, &BTreeSet<PointId>)> {
        let (of, ids) = self.selected.as_ref()?;
        (!ids.is_empty()).then_some((*of, ids))
    }

    pub fn has_selection(&self) -> bool {
        self.selected_points().is_some()
    }
}

/// How much automation is meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extent {
    /// What the selected track shows over its regions.
    Visible,
    /// All curves of the selected track.
    Track,
    Everything,
}

/// A place where one curve is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lane {
    pub track: TrackId,
    pub of: Automated,
    /// 0 is over the regions, the others are below the track.
    pub index: usize,
    pub bounds: Bounds<Pixels>,
    /// What lies at the top, as in [`Editor::end_of`](moss_project_model::Editor::end_of).
    pub end: f64,
}

impl Lane {
    /// Between the two ends of the travel.
    fn travel(&self) -> f32 {
        (f32::from(self.bounds.size.height) - 2.0 * MARGIN).max(1.0)
    }

    /// How far up in the lane this value lies, from 0 to 1. At the top also what only a newer
    /// Moss knows.
    fn height(&self, value: f64) -> f64 {
        (self.of.height(value) / self.end).min(1.0)
    }

    /// The opposite of [`Self::height`].
    fn value(&self, height: f64) -> f64 {
        self.of.value_at(height.clamp(0.0, 1.0) * self.end)
    }

    pub fn y_of(&self, value: f64) -> Pixels {
        self.y_at(self.height(value))
    }

    fn y_at(&self, height: f64) -> Pixels {
        self.bounds.bottom() - px(MARGIN + height as f32 * self.travel())
    }

    fn value_at(&self, y: Pixels) -> f64 {
        let height = f32::from(self.bounds.bottom() - y) - MARGIN;
        self.value(f64::from(height / self.travel()))
    }

    /// The value at a height. A hand comes to rest where most curves want to be.
    fn resting(&self, height: f64) -> f64 {
        let rest = match self.of {
            Automated::Volume(_) | Automated::Level(_) | Automated::Pan(_) => 0.0,
            _ => return self.value(height),
        };
        match (self.height(rest) - height).abs() * f64::from(self.travel()) < 2.0 {
            true => rest,
            false => self.value(height),
        }
    }
}

/// A drag in a lane.
#[derive(Clone, Debug)]
pub struct CurveDrag {
    pub lane: Lane,
    button: MouseButton,
    pressed: Pt,
    /// The view can move while the button is down.
    pressed_tick: f64,
    now: Pt,
    modifiers: Modifiers,
    has_moved: bool,
    was_aside: bool,
    kind: Kind,
}

#[derive(Clone, Debug)]
enum Kind {
    /// The points selected at the press, held by one of them or by the area between them.
    Points {
        ids: Rc<BTreeSet<PointId>>,
        grabbed: Option<PointId>,
        /// Several points go either in time or up and down.
        along: Option<Axis>,
    },
    /// A point that is not there yet.
    New { tick: Ticks, value: f64 },
    /// The line between two points, held after this share of its time.
    Bend { line: [CurvePoint; 2], time: f64 },
    /// Selects the points in a range.
    Range { extend: bool },
    /// Draws a new course.
    Draw(moss_project_model::AutomationPass),
}

impl CurveDrag {
    pub fn bends_line(&self) -> bool {
        matches!(self.kind, Kind::Bend { .. })
    }

    /// The track whose sound in front of the fader it changes.
    pub fn changed_track(&self, project: &Project) -> Option<TrackId> {
        let (Automated::Knob(slot, _) | Automated::Parameter(slot, _)) = self.lane.of else {
            return None;
        };
        let is_edit = self.has_moved && !matches!(self.kind, Kind::Range { .. });
        let slot = project.slot(slot).filter(|slot| is_edit && !slot.bypassed);
        slot.map(|slot| slot.track)
    }

    /// Whether somebody has taken away what is dragged, or has changed the line that is bent.
    pub fn is_gone(&self, project: &Project) -> bool {
        let points = project.points(self.lane.of);
        let is_other = |[from, mut to]: [CurvePoint; 2]| {
            !points.windows(2).any(|it| {
                // That of the next line.
                to.bend = it[1].bend;
                *it == [from, to]
            })
        };
        project.track_of(self.lane.of) != Some(self.lane.track)
            || matches!(self.kind, Kind::Bend { line, .. } if is_other(line))
    }

    pub fn cursor(&self) -> CursorStyle {
        match self.kind {
            Kind::Points { .. } | Kind::New { .. } => CursorStyle::ClosedHand,
            Kind::Bend { .. } => CursorStyle::ResizeUpDown,
            Kind::Range { .. } => CursorStyle::IBeam,
            Kind::Draw(_) => CursorStyle::Crosshair,
        }
    }
}

enum Under {
    Point(PointId),
    /// Where one takes hold of the line between these points.
    Dot([CurvePoint; 2]),
    /// With the time and value there.
    Line(Ticks, f64),
    /// Between points that are selected.
    Selection,
    Nothing,
}

/// What is drawn of a curve while it is being changed.
pub struct Shown {
    pub points: Vec<CurvePoint>,
    /// The one that is dragged, whose value is written next to it.
    pub grabbed: Option<CurvePoint>,
}

impl Shown {
    /// Adds a course. A bent line that it cuts keeps its own on both sides, as in the project.
    fn put(&mut self, mut course: Vec<CurvePoint>, old: Option<&Curve>) {
        let (Some(first), Some(last)) = (course.first().copied(), course.last_mut()) else {
            return;
        };
        let cut = |from, to| old.map_or(Bend::STRAIGHT, |curve| curve.cut(from, to)[0].2);
        let next = self.points.iter().find(|point| point.tick > last.tick);
        last.bend = next.map_or(Bend::STRAIGHT, |next| cut(last.tick, next.tick));
        let before = self
            .points
            .iter_mut()
            .rfind(|point| point.tick <= first.tick);
        if let Some(before) = before {
            before.bend = cut(before.tick, first.tick);
        }
        self.points.extend(course);
    }

    /// Shows the pencil stroke and the old curve on both sides of the write range.
    fn put_stroke(
        &mut self,
        drawn: &BTreeMap<Ticks, f64>,
        old: Option<&Curve>,
        fixed: f64,
        motion: Motion,
    ) {
        let points = &mut self.points;
        let ends = (drawn.first_key_value(), drawn.last_key_value());
        let (Some((&first, _)), Some((&last, &value))) = ends else {
            return;
        };
        let point = |tick, value| CurvePoint {
            id: PointId::from_raw(0),
            tick,
            value,
            bend: Bend::STRAIGHT,
        };
        let was = |tick| old.map_or(fixed, |curve| curve.at(tick as f64));
        let cut = |from, to| old.map_or(Bend::STRAIGHT, |curve| curve.cut(from, to)[0].2);
        let from = points.partition_point(|p| p.tick < first);
        let after = last + 1;
        let to = points.partition_point(|p| p.tick <= after);

        let mut course = Vec::with_capacity(drawn.len() + 4);
        let before = first - 1;
        if before >= 0 {
            if let Some(previous) = from.checked_sub(1).and_then(|index| points.get_mut(index)) {
                previous.bend = cut(previous.tick, before);
            }
            if from == 0 || points[from - 1].tick != before {
                course.push(point(before, was(before)));
            }
        }
        if let Some(pair) = points[from..to].get(..2)
            && pair.iter().all(|p| p.tick == first)
        {
            course.push(CurvePoint {
                bend: Bend::STRAIGHT,
                ..pair[0]
            });
        }
        course.extend(drawn.iter().map(|(&tick, &value)| point(tick, value)));
        if after <= MAX_TIME {
            let right = was(after);
            let jump = motion == Motion::Fader && value != right;
            if jump {
                course.push(point(after, value));
            }
            if let Some(boundary) = points[from..to]
                .last()
                .filter(|p| p.tick == after && !jump)
            {
                course.push(*boundary);
            } else {
                let bend = points
                    .get(to)
                    .map_or(Bend::STRAIGHT, |p| cut(after, p.tick));
                course.push(CurvePoint {
                    bend,
                    ..point(after, right)
                });
            }
        }
        points.splice(from..to, course);
    }
}

impl Timeline {
    // ---- which lanes there are -------------------------------------------

    /// All lanes of a track that are visible, with the one over its regions first.
    pub fn automation_lanes(&self, row: usize, track: TrackId, editor: &Editor) -> Vec<Lane> {
        let project = editor.project();
        let automation = &self.automation;
        let height = self.viewport.track_height();
        if !automation.is_shown {
            return Vec::new();
        }
        let mut lanes = Vec::new();
        let whole = self.lane_bounds(row);
        if height >= MIN_TRACK_HEIGHT {
            let mut bounds = whole;
            let top = px(clip_title_bottom(height));
            bounds.origin.y += top;
            bounds.size.height -= top + px(clip_inset(height));
            let of = automation.over(track, project);
            lanes.push(Lane {
                track,
                of,
                index: 0,
                bounds,
                end: editor.end_of(of),
            });
        }
        let mut origin = whole.bottom_left();
        origin.y += px(self.takes_height(row));
        for (index, of) in automation.below(track, project).enumerate() {
            lanes.push(Lane {
                track,
                of,
                index: index + 1,
                bounds: Bounds::new(origin, size(whole.size.width, px(LANE_HEIGHT))),
                end: editor.end_of(of),
            });
            origin.y += px(LANE_HEIGHT);
        }
        lanes
    }

    pub fn curve_lane_under(&self, p: Pt, cx: &Context<Self>) -> Option<Lane> {
        if !self.automation.is_shown || !self.areas.lanes.contains(&p) {
            return None;
        }
        let track = self.track_under(p, cx)?;
        let row = self.row_of(track, cx)?;
        let lanes = self.automation_lanes(row, track, self.document.read(cx).session().editor());
        lanes.into_iter().find(|lane| {
            // The inset below the curve must not expose a region drag handle.
            let mut bounds = lane.bounds;
            if lane.index == 0 {
                bounds.size.height += px(clip_inset(self.viewport.track_height()));
            }
            bounds.contains(&p)
        })
    }

    /// Looks up what the lanes are called. After every change of the project or of
    /// the lanes.
    pub fn name_lanes(&mut self, cx: &Context<Self>) {
        self.automation.names.clear();
        if !self.automation.is_shown {
            return;
        }
        let w = self.document.read(cx);
        let project = w.project();
        for track in self.document.read(cx).session().visible_tracks(false) {
            let over = self.automation.over(track.id, project);
            let below: Vec<_> = self.automation.below(track.id, project).collect();
            for of in std::iter::once(over).chain(below) {
                if let Some((effect, name)) = w.session().names_of(of) {
                    let name = control_name(project, of, name);
                    self.automation.names.insert(of, (effect, name));
                }
            }
        }
        // Delete must never act on points left selected in a closed lane.
        if let Some((of, ids)) = &mut self.automation.selected {
            let points = project.points(*of);
            ids.retain(|id| points.iter().any(|point| point.id == *id));
            if !self.automation.names.contains_key(of) {
                self.automation.selected = None;
            }
        }
    }

    pub fn toggle_automation(&mut self, cx: &mut Context<Self>) {
        if matches!(self.gesture, Some(Gesture::Curve(_))) {
            self.gesture = None;
        }
        self.automation.is_shown = !self.automation.is_shown;
        self.automation.selected = None;
        self.layout_lanes(cx);
        cx.notify();
    }

    /// Shows or hides the lanes below a track. If it has none, it gets one for each
    /// curve that cannot be seen, or else one for a new curve.
    pub fn toggle_automation_lanes(&mut self, track: TrackId, cx: &mut Context<Self>) {
        if !self.automation.is_shown {
            self.automation.is_shown = true;
            self.automation.open.remove(&track);
        }
        if !self.automation.open.remove(&track) {
            self.automation.open.insert(track);
            let project = self.document.read(cx).project();
            if self.automation.below(track, project).next().is_none() {
                let over = self.automation.over(track, project);
                let all = project.automated(track);
                let hidden: Vec<_> = all.into_iter().filter(|of| *of != over).collect();
                self.automation.below.insert(track, hidden);
                if self.document.read(cx).project().automated(track).is_empty()
                    || self.automation.below[&track].is_empty()
                {
                    self.add_automation_lane(track, cx);
                }
            }
        }
        self.layout_lanes(cx);
        cx.notify();
    }

    /// One more lane below a track, for the first thing that has none.
    pub fn add_automation_lane(&mut self, track: TrackId, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let project = w.project();
        let shown: Vec<_> = std::iter::once(self.automation.over(track, project))
            .chain(self.automation.below(track, project))
            .collect();
        let movables = w.session().movables(track);
        let all = movables.iter().flat_map(|group| &group.items);
        let all = all.map(|(of, _)| *of);
        let curves = project.automated(track).into_iter();
        let free = curves.chain(all).find(|of| !shown.contains(of));
        if let Some(of) = free {
            self.automation.below.entry(track).or_default().push(of);
            self.automation.open.insert(track);
        }
        self.layout_lanes(cx);
        cx.notify();
    }

    /// Its curve stays.
    pub fn remove_automation_lane(&mut self, lane: Lane, cx: &mut Context<Self>) {
        let lanes = self.automation.below.entry(lane.track).or_default();
        lanes.retain(|of| *of != lane.of);
        if lanes.is_empty() {
            self.automation.open.remove(&lane.track);
        }
        self.layout_lanes(cx);
        cx.notify();
    }

    /// Shows this in a lane. If another lane of the track shows it already, the two
    /// change places.
    pub fn show_in_lane(
        &mut self,
        track: TrackId,
        index: usize,
        of: Automated,
        cx: &mut Context<Self>,
    ) {
        let project = self.document.read(cx).project();
        let over = self.automation.over(track, project);
        let Some(old) = self.shown_in_lane(track, index, cx) else {
            return;
        };
        let below = self.automation.below.entry(track).or_default();
        for lane in below.iter_mut() {
            if *lane == of {
                *lane = old;
            } else if *lane == old {
                *lane = of;
            }
        }
        if index == 0 {
            self.automation.over.insert(track, of);
        } else if over == of {
            self.automation.over.insert(track, old);
        }
        self.automation.selected = None;
        self.layout_lanes(cx);
        cx.notify();
    }

    /// What a lane shows. 0 is over the regions.
    pub fn shown_in_lane(&self, track: TrackId, index: usize, cx: &App) -> Option<Automated> {
        let project = self.document.read(cx).project();
        match index.checked_sub(1) {
            None => Some(self.automation.over(track, project)),
            // A removed send or effect leaves no row in the menu's numbering.
            Some(index) => self.automation.below(track, project).nth(index),
        }
    }

    /// What the lane over the regions of a track shows.
    pub fn main_curve(&self, track: TrackId, cx: &Context<Self>) -> Automated {
        (self.automation).over(track, self.document.read(cx).project())
    }

    fn active_curve(&self, track: TrackId, cx: &Context<Self>) -> Automated {
        let project = self.document.read(cx).project();
        match &self.automation.selected {
            Some((of, _)) if project.track_of(*of) == Some(track) => *of,
            _ => self.main_curve(track, cx),
        }
    }

    // ---- points ----------------------------------------------------------

    fn x_of(&self, tick: f64) -> Pixels {
        self.areas.lanes.left() + px(self.viewport.x_of(tick))
    }

    fn what_is_under(&self, lane: &Lane, p: Pt, cx: &Context<Self>) -> Under {
        let w = self.document.read(cx);
        let points = w.project().points(lane.of);
        let reach = f64::from(REACH) * self.viewport.ticks_per_px();
        let tick = self.tick_under(p);
        let near = points.partition_point(|point| (point.tick as f64) < tick - reach);
        let near = points[near..].iter();
        let near = near.take_while(|point| point.tick as f64 <= tick + reach);
        let distance = |point: &CurvePoint| {
            let at = gpui::point(self.x_of(point.tick as f64), lane.y_of(point.value));
            (at - p).magnitude()
        };
        let nearest = near.min_by(|a, b| distance(a).total_cmp(&distance(b)));
        if let Some(point) = nearest.filter(|point| distance(point) <= f64::from(REACH + 1.0)) {
            return Under::Point(point.id);
        }
        if let Some(line) = self.line_around(lane, tick, cx)
            && let Some(dot) = self.dot(lane, line)
            && (dot - p).magnitude() <= f64::from(REACH + 1.0)
        {
            return Under::Dot(line);
        }
        if let Some((of, ids)) = &self.automation.selected
            && *of == lane.of
            && ids.len() > 1
        {
            let selected = points.iter().filter(|point| ids.contains(&point.id));
            let ticks = selected.map(|point| point.tick as f64);
            let (first, last) = ticks.fold((f64::MAX, f64::MIN), |(a, b), tick| {
                (a.min(tick), b.max(tick))
            });
            if (first..=last).contains(&tick) {
                return Under::Selection;
            }
        }
        match w.project().curve(lane.of) {
            Some(curve) if self.is_on(curve, lane, p) => {
                // Between two grid lines it is still on the line.
                let at = self.snapped(tick, Modifiers::default(), cx);
                Under::Line(at, curve.at(at as f64))
            }
            _ => Under::Nothing,
        }
    }

    fn is_on(&self, curve: &Curve, lane: &Lane, p: Pt) -> bool {
        let value = curve.at(self.tick_under(p));
        (lane.y_of(value) - p.y).abs() <= px(REACH)
    }

    // ---- bent lines ------------------------------------------------------

    /// The two ends of the line at this time, if it can be bent.
    fn line_around(&self, lane: &Lane, tick: f64, cx: &App) -> Option<[CurvePoint; 2]> {
        let project = self.document.read(cx).project();
        let points = project.points(lane.of);
        let next = points.partition_point(|point| point.tick as f64 <= tick);
        let line = [*points.get(next.checked_sub(1)?)?, *points.get(next)?];
        is_bendable(lane, project.curve(lane.of)?, line).then_some(line)
    }

    /// Where the pointer takes hold of a line: in its middle.
    fn dot(&self, lane: &Lane, [from, to]: [CurvePoint; 2]) -> Option<Pt> {
        let [left, right] = [from, to].map(|point| self.x_of(point.tick as f64));
        let x = left + (right - left) / 2.0;
        let is_shown = lane.bounds.left() <= x && x <= lane.bounds.right();
        (is_shown && right - left >= px(ROOM_FOR_DOT)).then(|| {
            let [start, end] = [from, to].map(|point| lane.height(point.value));
            let half = start + (end - start) * from.bend.way(0.5);
            gpui::point(x, lane.y_at(half))
        })
    }

    /// The dots of these lines, as far as they can be bent.
    pub fn dots(&self, lane: &Lane, points: &[CurvePoint], cx: &App) -> Vec<Pt> {
        let Some(curve) = self.document.read(cx).project().curve(lane.of) else {
            return Vec::new();
        };
        let lines = points.windows(2).map(|line| [line[0], line[1]]);
        let dots = lines.filter_map(|line| {
            let dot = self.dot(lane, line)?;
            is_bendable(lane, curve, line).then_some(dot)
        });
        dots.collect()
    }

    /// The line that this press bends. As in Logic, ⌃⇧ does it on the whole line, but right
    /// at a point the press means the point.
    fn line_to_bend(
        &self,
        lane: &Lane,
        event: &MouseDownEvent,
        cx: &Context<Self>,
    ) -> Option<[CurvePoint; 2]> {
        let (p, m) = (event.position, event.modifiers);
        // On the Mac GPUI makes a press with ⌃ one of the right button, without the ⌃.
        let has_keys = m.shift && (m.control || event.button == MouseButton::Right);
        match self.what_is_under(lane, p, cx) {
            _ if self.tool != Tool::Pointer => None,
            Under::Point(_) => None,
            Under::Dot(line) if has_keys || event.button == MouseButton::Left => Some(line),
            _ => {
                let curve = self.document.read(cx).project().curve(lane.of)?;
                let is_meant = has_keys && self.is_on(curve, lane, p);
                self.line_around(lane, self.tick_under(p), cx)
                    .filter(|_| is_meant)
            }
        }
    }

    /// Whether this press bends a line, although it is one of the right button.
    pub fn bends_with_keys(&self, event: &MouseDownEvent, cx: &Context<Self>) -> bool {
        event.button == MouseButton::Right
            && self.gesture.is_none()
            && self
                .curve_lane_under(event.position, cx)
                .is_some_and(|lane| self.line_to_bend(&lane, event, cx).is_some())
    }

    /// Ends the Zoom tool, or a line that was bent with this button. Without a drag the press
    /// on a line asked for the menu.
    pub fn released_right(&mut self, at: Pt, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Gesture::Zoom { .. }) = self.gesture {
            return self.released(cx);
        }
        let Some(Gesture::Curve(drag)) = &self.gesture else {
            return;
        };
        let is_own = drag.button == MouseButton::Right;
        // On the Mac GPUI makes the release of the left button one of this button if ⌃ is held.
        let is_control_release = cfg!(target_os = "macos") && drag.modifiers.control;
        if !is_own && !is_control_release {
            return;
        }
        let opens_menu = is_own && !drag.has_moved;
        self.released(cx);
        if opens_menu {
            let press = MouseDownEvent {
                button: MouseButton::Right,
                position: at,
                ..Default::default()
            };
            self.press_for_menu(&press, window, cx);
        }
    }

    /// The bend that a drag gives to its line.
    fn dragged_bend(&self, drag: &CurveDrag) -> Option<(PointId, Bend)> {
        let Kind::Bend { line, time } = drag.kind else {
            return None;
        };
        let [start, end] = line.map(|point| drag.lane.height(point.value));
        let rise = end - start;
        let is_fine = drag.modifiers.control && !drag.modifiers.shift;
        let fine = if is_fine { 0.1 } else { 1.0 };
        let travel = f64::from(drag.lane.travel());
        let up = f64::from(f32::from(drag.pressed.y - drag.now.y)) / travel * fine;
        let to = (line[0].bend.way(time) + up / rise).clamp(0.0, 1.0);
        if !is_fine && ((to - time) * rise).abs() * travel < 2.0 {
            return Some((line[0].id, Bend::STRAIGHT));
        }
        // What its label says.
        let percent = (Bend::through(time, to).get() * 100.0).round();
        Some((line[0].id, Bend::new(percent / 100.0)?))
    }

    /// Next to the pointer, while a line is bent.
    pub fn bend_label(&self, lane: &Lane) -> Option<(Pt, String)> {
        let Some(Gesture::Curve(drag)) = &self.gesture else {
            return None;
        };
        let (_, bend) = self.dragged_bend(drag).filter(|_| drag.has_moved)?;
        let text = match bend.is_straight() {
            true => t!("Straight").into(),
            false => t!(
                "Bend  {percent} %",
                percent = format_args!("{:+.0}", bend.get() * 100.0)
            ),
        };
        (drag.lane == *lane).then_some((drag.now, text))
    }

    fn bend_line(&mut self, of: Automated, from: PointId, bend: Bend, cx: &mut Context<Self>) {
        let points = self.document.read(cx).project().points(of);
        let Some(point) = points.iter().find(|point| point.id == from) else {
            return;
        };
        let bent = [CurvePoint { bend, ..*point }];
        self.document.update(cx, |w, cx| {
            w.edit(cx, |e| e.change_points(of, &bent, n!("Bend Automation").0))
        });
    }

    pub fn curve_cursor(&self, p: Pt, cx: &Context<Self>) -> Option<CursorStyle> {
        if self.tool == Tool::Gain {
            return None;
        }
        let lane = self.curve_lane_under(p, cx)?;
        if self.tool == Tool::Pencil {
            return Some(CursorStyle::Crosshair);
        }
        Some(match self.what_is_under(&lane, p, cx) {
            Under::Point(_) | Under::Selection => CursorStyle::OpenHand,
            Under::Dot(_) => CursorStyle::ResizeUpDown,
            Under::Line(..) => CursorStyle::PointingHand,
            Under::Nothing => CursorStyle::Arrow,
        })
    }

    fn select_points(&mut self, of: Automated, ids: impl IntoIterator<Item = PointId>) {
        let ids: BTreeSet<_> = ids.into_iter().collect();
        if !ids.is_empty() {
            self.globals.selected = Selected::Nothing;
        }
        self.automation.selected = Some((of, ids));
    }

    fn hold_points(&self, of: Automated, grabbed: Option<PointId>) -> Kind {
        Kind::Points {
            ids: Rc::new(self.automation.selected_on(of).cloned().unwrap_or_default()),
            grabbed,
            along: None,
        }
    }

    fn marked_points(&self, of: Automated) -> Option<&BTreeSet<PointId>> {
        if let Some(Gesture::Curve(drag)) = &self.gesture
            && drag.lane.of == of
            && let Kind::Points { ids, .. } = &drag.kind
        {
            return Some(ids.as_ref());
        }
        self.automation.selected_on(of)
    }

    /// Keeps the selection only if it is on this curve.
    fn turn_to(&mut self, of: Automated) {
        if self
            .automation
            .selected
            .as_ref()
            .is_none_or(|(old, _)| *old != of)
        {
            self.select_points(of, []);
        }
    }

    /// Returns false if there is no curve at this place.
    pub fn press_curve(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        let (p, m) = (event.position, event.modifiers);
        let Some(lane) = self.curve_lane_under(p, cx) else {
            return false;
        };
        if matches!(self.tool, Tool::Scissors | Tool::Gain) {
            return false;
        }
        // One thing is selected, the regions or the points.
        self.select(Some(lane.track), vec![], cx);
        let of = lane.of;
        let made = self.automation.made.take();
        if let Some(line) = self.line_to_bend(&lane, event, cx) {
            let [from, to] = line;
            self.turn_to(of);
            // A double-click that has made a point beside the dot does no more.
            if event.click_count == 2 && made.is_none() {
                self.bend_line(of, from.id, Bend::STRAIGHT, cx);
                return true;
            }
            let time = (self.tick_under(p) - from.tick as f64) / (to.tick - from.tick) as f64;
            let drag = self.curve_drag(lane, event, Kind::Bend { line, time });
            self.gesture = Some(Gesture::Curve(drag));
            return true;
        }
        let under = self.what_is_under(&lane, p, cx);
        let kind = match under {
            _ if self.tool == Tool::Pencil => {
                self.select_points(of, []);
                self.automation.drawn.clear();
                Kind::Draw(self.document.read(cx).session().editor().begin_automation())
            }
            // A double-click on the line only makes a point.
            Under::Point(id) if widgets::deletes_with_double_click(event) && made != Some(id) => {
                self.delete_points(of, &[id], cx);
                return true;
            }
            Under::Point(id) => {
                let is_selected = self.automation.is_selected(of, id);
                if widgets::adds_to_selection(m) && !m.alt {
                    let old = self.automation.selected.take();
                    let mut ids = old.filter(|old| old.0 == of).unwrap_or((of, [].into())).1;
                    if !ids.remove(&id) {
                        ids.insert(id);
                    }
                    self.select_points(of, ids);
                } else if !is_selected {
                    self.select_points(of, [id]);
                }
                self.hold_points(of, Some(id))
            }
            _ if event.click_count == 2 => {
                let tick = self.snapped_tick_under(p, widgets::without_ctrl_of_press(m), cx);
                let value = lane.value_at(p.y);
                Kind::New { tick, value }
            }
            Under::Selection => self.hold_points(of, None),
            Under::Line(tick, value) => Kind::New { tick, value },
            Under::Nothing | Under::Dot(_) => {
                let extend = widgets::adds_to_selection(m);
                if !extend {
                    self.select_points(of, []);
                }
                Kind::Range { extend }
            }
        };
        let mut drag = self.curve_drag(lane, event, kind);
        if matches!(drag.kind, Kind::Draw(_)) {
            drag.has_moved = true;
            self.draw(&drag, p, cx);
        }
        self.gesture = Some(Gesture::Curve(drag));
        true
    }

    fn curve_drag(&self, lane: Lane, event: &MouseDownEvent, kind: Kind) -> CurveDrag {
        CurveDrag {
            lane,
            button: event.button,
            pressed: event.position,
            pressed_tick: self.tick_under(event.position),
            now: event.position,
            modifiers: event.modifiers,
            has_moved: false,
            was_aside: false,
            kind,
        }
    }

    pub fn move_curve(
        &mut self,
        mut drag: CurveDrag,
        event: &MouseMoveEvent,
        cx: &Context<Self>,
    ) -> CurveDrag {
        drag.has_moved |= passed_threshold(drag.pressed, event.position);
        drag.modifiers = event.modifiers;
        let before = std::mem::replace(&mut drag.now, event.position);
        if !drag.has_moved {
            return drag;
        }
        let delta = drag.now - drag.pressed;
        drag.was_aside |= delta.x.abs() >= px(SIDEWAYS);
        match &mut drag.kind {
            Kind::Points { along, .. } if along.is_none() => {
                *along = Some(match delta.x.abs() > delta.y.abs() {
                    true => Axis::Horizontal,
                    false => Axis::Vertical,
                });
            }
            Kind::Draw(_) => self.draw(&drag, before, cx),
            _ => {}
        }
        drag
    }

    /// Notes what the pencil goes over on its way from `before`.
    fn draw(&mut self, drag: &CurveDrag, before: Pt, cx: &Context<Self>) {
        let value = |p: Pt| drag.lane.value_at(p.y);
        let exact = |p: Pt| (self.tick_under(p) as Ticks).clamp(0, MAX_TIME - 1);
        let (from, to) = (exact(before), exact(drag.now));
        if !drag.modifiers.alt {
            let passed = (from.min(to) + 1)..from.max(to);
            self.automation
                .drawn
                .retain(|tick, _| !passed.contains(tick));
            self.automation.drawn.entry(from).or_insert(value(before));
            self.automation.drawn.insert(to, value(drag.now));
            return;
        }
        // One value for each part of the grid.
        let bars = self.document.read(cx).project().bars();
        let division = |tick| {
            let bar = bars.at(tick);
            let step = self.grid.division_in(bar.signature);
            let start = bar.start + (tick - bar.start) / step * step;
            (start, (start + step).min(bar.end) - 1)
        };
        // A fast stroke can skip whole divisions between mouse events.
        let (start, end) = division(to);
        let mut next = division(from.min(to)).1 + 1;
        let until = division(from.max(to)).0;
        self.automation
            .drawn
            .retain(|tick, _| !(start..=end).contains(tick) && !(next..until).contains(tick));
        while next < until {
            let (a, b) = division(next);
            let fraction = ((a + b) / 2 - from) as f32 / (to - from) as f32;
            let height = value(before + (drag.now - before) * fraction);
            self.automation.drawn.insert(a, height);
            self.automation.drawn.insert(b, height);
            next = b + 1;
        }
        self.automation.drawn.insert(start, value(drag.now));
        self.automation.drawn.insert(end, value(drag.now));
    }

    fn curve_goes_aside(&self, drag: &CurveDrag) -> bool {
        let mut was_aside = drag.was_aside;
        self.grid.goes_aside(
            (drag.now.x - drag.pressed.x).into(),
            drag.modifiers,
            &mut was_aside,
        )
    }

    /// Where the points of a drag would be if the button were released now.
    fn dragged(&self, drag: &CurveDrag, cx: &Context<Self>) -> Vec<CurvePoint> {
        let of = drag.lane.of;
        let all = self.document.read(cx).project().points(of);
        let Kind::Points {
            ids,
            grabbed,
            along,
        } = &drag.kind
        else {
            return Vec::new();
        };
        let mut moved: Vec<_> = all
            .iter()
            .filter(|point| ids.contains(&point.id))
            .copied()
            .collect();
        let (Some(first), Some(last)) = (moved.first().copied(), moved.last().copied()) else {
            return moved;
        };
        let anchor = moved.iter().find(|point| Some(point.id) == *grabbed);
        let anchor = anchor.copied().unwrap_or(first);
        let delta = drag.now - drag.pressed;
        let is_single = moved.len() == 1;
        let goes = |axis| is_single || *along == Some(axis);

        let mut later = 0;
        if goes(Axis::Horizontal) && self.curve_goes_aside(drag) {
            let tick = anchor.tick as f64 + self.tick_under(drag.now) - drag.pressed_tick;
            let mut to = self.snapped(tick, drag.modifiers, cx);
            if is_single && delta.x.abs() >= px(SIDEWAYS) {
                to = self.beside_another(&all, anchor, to);
            }
            later = (to - anchor.tick).clamp(-first.tick, MAX_TIME - last.tick);
        }
        let mut up = 0.0;
        if goes(Axis::Vertical) {
            let fine = if drag.modifiers.control { 0.1 } else { 1.0 };
            up = f64::from(-delta.y / px(drag.lane.travel())) * fine;
            let heights = moved.iter().map(|point| drag.lane.height(point.value));
            let (low, high) = heights.fold((1.0f64, 0.0f64), |(low, high), height| {
                (low.min(height), high.max(height))
            });
            up = up.clamp(-low, 1.0 - high);
        }
        for point in &mut moved {
            point.tick += later;
            if up != 0.0 {
                let height = drag.lane.height(point.value) + up;
                // A detent would swallow fine adjustments or distort a group.
                point.value = if drag.modifiers.control || !is_single {
                    drag.lane.value(height)
                } else {
                    drag.lane.resting(height)
                };
            }
        }
        moved
    }

    /// A point that comes close to another one ends right beside it, so that the
    /// curve jumps there.
    fn beside_another(&self, all: &[CurvePoint], moving: CurvePoint, to: Ticks) -> Ticks {
        let reach = (f64::from(REACH) * self.viewport.ticks_per_px()) as Ticks;
        let others = all.iter().filter(|point| point.id != moving.id);
        let near = others.filter(|point| (point.tick - to).abs() < reach);
        let Some(near) = near.min_by_key(|point| (point.tick - to).abs()) else {
            return to;
        };
        match near.tick < moving.tick {
            true => near.tick + 1,
            false => (near.tick - 1).max(0),
        }
    }

    /// The course of a curve, with what a drag would make of it.
    pub fn shown_curve(&self, lane: &Lane, cx: &Context<Self>) -> Shown {
        let w = self.document.read(cx);
        let points = w.project().points(lane.of);
        let curve = w.project().curve(lane.of);
        let mut shown = Shown {
            points: points.as_ref().clone(),
            grabbed: None,
        };
        let drag = match &self.gesture {
            Some(Gesture::Curve(drag)) if drag.lane.of == lane.of => drag,
            _ => return shown,
        };
        match drag.kind {
            Kind::Points {
                ref ids, grabbed, ..
            } if drag.has_moved => {
                let mut moved = self.dragged(drag, cx);
                let Some((first, last)) = moved.first().zip(moved.last()) else {
                    return shown;
                };
                let anchor = moved.iter().find(|point| Some(point.id) == grabbed);
                shown.grabbed = Some(*anchor.unwrap_or(first));
                if drag.modifiers.alt {
                    let range = first.tick..=last.tick;
                    shown.points.retain(|point| !range.contains(&point.tick));
                    for (point, bend) in moved.iter_mut().zip(self.copy_bends(lane.of, ids, cx)) {
                        point.bend = bend;
                    }
                    shown.put(moved, curve);
                } else {
                    let passed = w.session().editor().passed_points(lane.of, &moved);
                    shown
                        .points
                        .retain(|point| !passed.contains(&point.id) && !ids.contains(&point.id));
                    shown.points.extend(moved);
                }
            }
            Kind::New { .. } => {
                let (tick, value) = self.new_point(drag, cx);
                let new = CurvePoint {
                    id: PointId::from_raw(0),
                    tick,
                    value,
                    bend: Default::default(),
                };
                shown.grabbed = Some(new);
                shown.put(vec![new], curve);
            }
            Kind::Bend { .. } if drag.has_moved => {
                if let Some((from, bend)) = self.dragged_bend(drag) {
                    let bent = shown.points.iter_mut().filter(|point| point.id == from);
                    bent.for_each(|point| point.bend = bend);
                }
            }
            Kind::Draw(_) => {
                if let Some(fixed) = w.session().value_of(lane.of) {
                    shown.put_stroke(&self.automation.drawn, curve, fixed, lane.of.motion());
                }
            }
            _ => {}
        }
        shown.points.sort_by_key(|point| point.tick);
        shown
    }

    /// Where a new point is while it is dragged.
    fn new_point(&self, drag: &CurveDrag, cx: &Context<Self>) -> (Ticks, f64) {
        let Kind::New { tick, value } = drag.kind else {
            return (0, 0.0);
        };
        if !drag.has_moved {
            return (tick, value);
        }
        let delta = drag.now - drag.pressed;
        let to = match self.curve_goes_aside(drag) {
            true => self.snapped_tick_under(drag.now, drag.modifiers, cx),
            false => tick,
        };
        let fine = if drag.modifiers.control { 0.1 } else { 1.0 };
        let up = f64::from(-delta.y / px(drag.lane.travel())) * fine;
        let height = (drag.lane.height(value) + up).clamp(0.0, 1.0);
        let value = if drag.modifiers.control {
            drag.lane.value(height)
        } else {
            drag.lane.resting(height)
        };
        (to, value)
    }

    /// The range of a drag over the background, for drawing.
    pub fn curve_range(&self, lane: &Lane) -> Option<(Pixels, Pixels)> {
        match &self.gesture {
            Some(Gesture::Curve(drag)) if drag.lane == *lane && drag.has_moved => {
                matches!(drag.kind, Kind::Range { .. }).then(|| {
                    let from = self.x_of(drag.pressed_tick);
                    (from.min(drag.now.x), from.max(drag.now.x))
                })
            }
            _ => None,
        }
    }

    pub fn release_curve(&mut self, drag: CurveDrag, cx: &mut Context<Self>) {
        let lane = drag.lane;
        let of = lane.of;
        let document = self.document.clone();
        match drag.kind {
            Kind::Points { grabbed, .. } if !drag.has_moved => {
                self.click_on_points(&drag, grabbed, cx);
            }
            Kind::Points { ref ids, .. } => {
                let moved = self.dragged(&drag, cx);
                if moved.is_empty() {
                    return;
                }
                if !drag.modifiers.alt {
                    document.update(cx, |w, cx| w.edit(cx, |e| e.move_points(of, &moved)));
                    return;
                }
                let course = moved.iter().zip(self.copy_bends(of, ids, cx));
                let course: Vec<_> = course.map(|(it, bend)| (it.tick, it.value, bend)).collect();
                self.put_course(of, &course, n!("Copy Automation").0, cx);
            }
            Kind::New { .. } => {
                let point = self.new_point(&drag, cx);
                let new = document.update(cx, |w, cx| w.edit(cx, |e| e.add_points(of, &[point])));
                let new = new.unwrap_or_default();
                self.automation.made = new.first().copied();
                self.select_points(of, new);
            }
            Kind::Bend { .. } => {
                let bent = self.dragged_bend(&drag).filter(|_| drag.has_moved);
                if let Some((from, bend)) = bent {
                    self.bend_line(of, from, bend, cx);
                }
            }
            Kind::Range { extend } => {
                let points = document.read(cx).project().points(of);
                if drag.has_moved {
                    let to = self.tick_under(drag.now);
                    let range = drag.pressed_tick.min(to)..=drag.pressed_tick.max(to);
                    let inside = points.iter().filter(|p| range.contains(&(p.tick as f64)));
                    let mut ids: BTreeSet<_> = inside.map(|point| point.id).collect();
                    if extend
                        && let Some((_, old)) = self.automation.selected.take_if(|s| s.0 == of)
                    {
                        ids.extend(old);
                    }
                    self.select_points(of, ids);
                } else if points.is_empty() {
                    // As in Logic, a click makes a curve that changes nothing yet.
                    let w = document.read(cx);
                    let start = w.project().curve_start(of, drag.pressed_tick as Ticks);
                    if let Some(value) = w.session().value_of(of) {
                        let first = [(start, value)];
                        document.update(cx, |w, cx| w.edit(cx, |e| e.add_points(of, &first)));
                    }
                }
            }
            Kind::Draw(pass) => {
                let drawn = std::mem::take(&mut self.automation.drawn);
                let course: Vec<_> = drawn.into_iter().collect();
                let ends = course.first().zip(course.last()).map(|(a, b)| a.0..b.0 + 1);
                document.update(cx, |w, cx| {
                    let fixed = w.session().value_of(of);
                    if let (Some(range), Some(fixed)) = (ends, fixed) {
                        let course = thinned(w.project(), of, &course);
                        w.edit(cx, |e| {
                            e.write_automation_since(pass, of, range, &course, fixed)
                        });
                    }
                });
            }
        }
    }

    /// A press on selected points without a drag.
    fn click_on_points(
        &mut self,
        drag: &CurveDrag,
        grabbed: Option<PointId>,
        cx: &mut Context<Self>,
    ) {
        let of = drag.lane.of;
        let points = self.document.read(cx).project().points(of);
        match grabbed {
            Some(id) if drag.modifiers.alt => {
                let from = points.iter().position(|point| point.id == id);
                let after = points[from.unwrap_or(points.len())..].iter();
                self.select_points(of, after.map(|point| point.id));
            }
            Some(_) if self.ctrl.adds_to_selection(drag.modifiers) => {}
            Some(id) => self.select_points(of, [id]),
            None => {
                self.select_points(of, []);
                if let Under::Line(tick, value) = self.what_is_under(&drag.lane, drag.now, cx) {
                    let point = [(tick, value)];
                    let new = self
                        .document
                        .update(cx, |w, cx| w.edit(cx, |e| e.add_points(of, &point)))
                        .unwrap_or_default();
                    self.automation.made = new.first().copied();
                    self.select_points(of, new);
                }
            }
        }
    }

    /// The bends that a copy of these points takes along, in their order: those of
    /// lines that have both ends in it.
    fn copy_bends(&self, of: Automated, ids: &BTreeSet<PointId>, cx: &App) -> Vec<Bend> {
        let project = self.document.read(cx).project();
        let (points, curve) = (project.points(of), project.curve(of));
        let includes = |point: &CurvePoint| ids.contains(&point.id);
        let bend = |(i, from): (usize, &CurvePoint)| {
            let to = points.get(i + 1).filter(|to| includes(to));
            let line = curve.zip(to).map(|(curve, to)| (curve, [*from, *to]));
            let is_whole = line.is_some_and(|(curve, line)| is_one_line(curve, line));
            if is_whole { from.bend } else { Bend::STRAIGHT }
        };
        let selected = points
            .iter()
            .enumerate()
            .filter(|(_, point)| includes(point));
        selected.map(bend).collect()
    }

    /// Puts points in the place of those that are between the first and the last of
    /// them, and selects them.
    fn put_course(
        &mut self,
        of: Automated,
        course: &[(Ticks, f64, Bend)],
        label: &str,
        cx: &mut Context<Self>,
    ) {
        let (Some(first), Some(last)) = (course.first(), course.last()) else {
            return;
        };
        let range = first.0..=last.0;
        let new = self.document.update(cx, |w, cx| {
            w.edit(cx, |e| {
                e.group(label, |e| {
                    let points = e.project().points(of);
                    let old = points.iter().filter(|point| range.contains(&point.tick));
                    let old: Vec<_> = old.map(|point| point.id).collect();
                    // The old points still say how the lines at both ends go on.
                    let new = e.add_course(of, course)?;
                    if !old.is_empty() {
                        e.delete_points(of, &old)?;
                    }
                    Ok(new)
                })
            })
        });
        if let Some(new) = new {
            self.select_points(of, new);
        }
    }

    // ---- commands --------------------------------------------------------

    /// Returns false if there are none.
    pub fn delete_selected_points(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((of, ids)) = self.automation.selected_points() else {
            return false;
        };
        let ids: Vec<_> = ids.iter().copied().collect();
        self.delete_points(of, &ids, cx);
        true
    }

    /// They stay selected if they cannot go.
    fn delete_points(&mut self, of: Automated, ids: &[PointId], cx: &mut Context<Self>) {
        let document = self.document.clone();
        let done = document.update(cx, |w, cx| w.edit(cx, |e| e.delete_points(of, ids)));
        if done.is_some() {
            self.select_points(of, []);
        }
    }

    /// Returns false if no points are selected.
    pub fn copy_points(&mut self, cx: &Context<Self>) -> bool {
        let Some(points) = self.points_to_copy(cx) else {
            return false;
        };
        (self.automation.copied, self.automation.copied_kind) = points;
        self.globals.clear_clipboard();
        true
    }

    /// Returns false if no points are selected. The clipboard gets them only if they can go.
    pub fn cut_points(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(points) = self.points_to_copy(cx) else {
            return false;
        };
        self.delete_selected_points(cx);
        if self.automation.selected_points().is_none() {
            (self.automation.copied, self.automation.copied_kind) = points;
            self.globals.clear_clipboard();
            cx.emit(super::Copied);
        }
        true
    }

    /// The selected points from the first one on, and the kind of knob that they move.
    fn points_to_copy(&self, cx: &Context<Self>) -> Option<(Copied, Option<KnobKind>)> {
        let (of, ids) = self.automation.selected_points()?;
        let project = self.document.read(cx).project();
        let points = project.points(of);
        let points = points.iter().filter(|point| ids.contains(&point.id));
        let points: Vec<_> = points.map(|it| (it.tick, of.height(it.value))).collect();
        let first = points.first().map_or(0, |(tick, _)| *tick);
        let points = points.into_iter().zip(self.copy_bends(of, ids, cx));
        let points = points.map(|((tick, height), bend)| (tick - first, height, bend));
        Some((points.collect(), knob(project, of).map(|it| it.kind)))
    }

    /// Into what the selected track shows, at the playhead.
    pub fn paste_points(&mut self, at: Ticks, cx: &mut Context<Self>) {
        let Some(track) = self.document.read(cx).selection().track else {
            return;
        };
        let of = self.active_curve(track, cx);
        let editor = self.document.read(cx).session().editor();
        // A copy keeps the items of a newer Moss. The height of another knob or menu means none
        // of them.
        let kind = knob(editor.project(), of).map(|it| it.kind);
        let is_alike = kind == self.automation.copied_kind;
        let value = |height| match of.value_at(height) {
            value if is_alike => value,
            value => editor.limit(of, value),
        };
        let copied = self.automation.copied.iter();
        let course: Vec<_> = copied
            .map(|&(tick, height, bend)| match of.motion() {
                Motion::Step => (at + tick, value(height), Bend::STRAIGHT),
                _ => (at + tick, value(height), bend),
            })
            .filter(|(tick, ..)| *tick < MAX_TIME)
            .collect();
        self.put_course(of, &course, n!("Paste Automation").0, cx);
    }

    pub fn delete_automation(&mut self, extent: Extent, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let project = w.project();
        let curves = match (extent, w.selection().track) {
            (Extent::Everything, _) => {
                let strips = project.strips_in_order().into_iter();
                strips.flat_map(|it| project.automated(it.id)).collect()
            }
            (Extent::Track, Some(track)) => project.automated(track),
            (Extent::Visible, Some(track)) => {
                let over = self.automation.over(track, project);
                project.curve(over).map(|_| over).into_iter().collect()
            }
            (_, None) => Vec::new(),
        };
        self.delete_curves(&curves, cx);
    }

    pub fn delete_curves(&mut self, curves: &[Automated], cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| match curves.is_empty() {
            true => w.complain(t!("There is no automation to delete."), cx),
            false => drop(w.edit(cx, |e| e.delete_automation(curves))),
        });
    }

    /// Everywhere in the project, without a difference that one could hear.
    pub fn thin_automation(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            let project = w.project();
            let strips = project.strips_in_order().into_iter();
            let curves: Vec<_> = strips.flat_map(|it| project.automated(it.id)).collect();
            let dropped = w.edit(cx, |e| thin_automation(e, &curves, REDUNDANT));
            let text = match dropped {
                None => return,
                Some(0) => t!("There are no redundant automation points.").into(),
                Some(count) => t!(
                    count,
                    "{n} automation point was redundant." | "{n} automation points were redundant."
                ),
            };
            w.notices.tell(text);
            cx.notify();
        });
    }

    /// In the active lane, or over the regions if no lane is active.
    pub fn points_at_borders(&mut self, twice: bool, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let Some(track) = w.selection().track else {
            return;
        };
        let of = self.active_curve(track, cx);
        let selected = w.selected_regions().filter(|clip| clip.track == track);
        let mut clips: Vec<_> = selected.map(|clip| clip.id).collect();
        if clips.is_empty() {
            clips = w.project().clips_on(track).map(|clip| clip.id).collect();
        }
        self.automation.is_shown = true;
        self.document.update(cx, |w, cx| {
            w.change(cx, |session| session.points_at_borders(of, &clips, twice))
        });
        self.layout_lanes(cx);
    }

    /// The menu of a lane.
    pub fn curve_popup(&mut self, p: Pt, cx: &mut Context<Self>) -> Option<Popup> {
        let lane = self.curve_lane_under(p, cx)?;
        self.turn_to(lane.of);
        if let Under::Point(id) = self.what_is_under(&lane, p, cx)
            && !self.automation.is_selected(lane.of, id)
        {
            self.select_points(lane.of, [id]);
        }
        Some(Popup::Curve {
            track: lane.track,
            of: lane.of,
            at: self.snapped_tick_under(p, Modifiers::default(), cx),
        })
    }
}

/// A mute switches, and a level line or a jump has nothing to bend.
fn is_bendable(lane: &Lane, curve: &Curve, line: [CurvePoint; 2]) -> bool {
    let is_jump = line[1].tick - line[0].tick <= 1;
    let [from, to] = line.map(|point| lane.y_of(point.value));
    let is_level = (from - to).abs() < px(LEVEL);
    lane.of.motion() != Motion::Step && !is_jump && !is_level && is_one_line(curve, line)
}

/// Whether two neighbours are also neighbours in the curve that is heard. In regions that
/// one has ends at their edges, and no points that another region covers.
fn is_one_line(curve: &Curve, [from, to]: [CurvePoint; 2]) -> bool {
    let points = curve.points();
    let next = points.partition_point(|point| point.0 <= from.tick);
    let is_at = |index: Option<usize>, it: CurvePoint| {
        let point = index.and_then(|index| points.get(index));
        point.is_some_and(|point| (point.0, point.1) == (it.tick, it.value))
    };
    is_at(next.checked_sub(1), from) && is_at(Some(next), to)
}

/// Where a curve is drawn, from left to right. It begins and ends where the view
/// does, because the next points can be very far away. A bent line has a corner after
/// each `step`.
pub fn course(
    points: &[CurvePoint],
    of: Automated,
    from: f64,
    to: f64,
    step: f64,
) -> Vec<(f64, f64)> {
    let lines = points.iter().map(|it| (it.tick, it.value, it.bend));
    let Some(curve) = Curve::bent(of.motion(), lines) else {
        return Vec::new();
    };
    let height = |value| of.height(value);
    let mut course = vec![(from, height(curve.at(from)))];
    for (i, point) in points.iter().enumerate() {
        let tick = point.tick as f64;
        if (from..to).contains(&tick) {
            if of.motion() == Motion::Step
                && let Some((_, before)) = course.last().copied()
            {
                course.push((tick, before));
            }
            course.push((tick, height(point.value)));
        }
        if let Some(next) = points.get(i + 1).filter(|_| !point.bend.is_straight()) {
            // Counted from the point, so that they stay in place when the view moves.
            let first = ((from - tick) / step).floor().max(0.0) + 1.0;
            let end = to.min(next.tick as f64);
            let corners = (0..).map(|n| tick + (first + f64::from(n)) * step);
            let corners = corners.take_while(|at| *at < end);
            course.extend(corners.map(|at| (at, height(curve.at(at)))));
        }
    }
    course.push((to, height(curve.at(to))));
    course
}
