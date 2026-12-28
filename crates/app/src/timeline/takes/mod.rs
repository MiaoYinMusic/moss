//! Take folders in the tracks area: the lanes below an open one, and choosing parts
//! of takes by dragging over them. They are painted in [`crate::timeline::takes::paint`].

pub(crate) mod paint;

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use gpui::{
    App, Bounds, Context, CursorStyle, MouseDownEvent, MouseMoveEvent, Pixels, Point, Window,
    point, px, size,
};
use moss_project_model::{
    Choice, Clip, ClipId, Loop, Project, Section, Stroke, TakeFolder, TakeId, Ticks, TrackKind,
};

use crate::menus::{OpenMenu, Popup};
use crate::project_window::track_dialogs::Dialog;
use crate::timeline::automation::LANE_HEIGHT;
use crate::timeline::paint::{clip_inset, clip_title_bottom};
use crate::timeline::{Gesture, OpenEditor, Timeline, Tool, passed_threshold};
use crate::widgets;

type Pt = Point<Pixels>;

/// The lane of a take. It does not grow with the tracks, so that many of them fit.
pub const TAKE_HEIGHT: f32 = 40.0;
/// For the name of a take, above its waveform.
const NAME_HEIGHT: f32 = 13.0;
/// So close to an edge, it is the edge that is dragged, and other edges attract it.
const REACH: f32 = 6.0;
/// Of the buttons in the title of a take folder.
const BUTTON: f32 = 16.0;
/// A narrower region has only the triangle.
const MIN_WIDTH_FOR_BUTTONS: f32 = 96.0;

/// How take folders are looked at and worked with in this window.
pub struct Takes {
    /// The regions whose takes are shown below them.
    open: HashSet<ClipId>,
    /// How far the lanes of takes and of automation push each track down. The last
    /// one is for what is below the tracks.
    above: Vec<f32>,
    /// Of the lanes of takes below each track.
    heights: Vec<f32>,
    /// Dragging over a take chooses this part of it. Otherwise a click chooses the
    /// whole take.
    pub quick_swipe: bool,
}

impl Default for Takes {
    fn default() -> Self {
        Self {
            open: HashSet::new(),
            above: Vec::new(),
            heights: Vec::new(),
            quick_swipe: true,
        }
    }
}

fn speaker(visible: Bounds<Pixels>, top: Pixels) -> Option<Bounds<Pixels>> {
    let width = px(18.0);
    (visible.size.width >= width + px(6.0)).then(|| {
        Bounds::new(
            point(visible.left() + px(2.0), top),
            size(width, px(NAME_HEIGHT + 3.0)),
        )
    })
}

/// The buttons in the title of a take folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    /// Shows or hides the takes.
    Triangle,
    Menu,
    QuickSwipe,
}

/// Where the buttons are in a title that is visible between two edges. Takes of notes play as
/// a whole, so they have no Quick Swipe.
pub fn buttons(title: Bounds<Pixels>, kind: TrackKind) -> Vec<(Button, Bounds<Pixels>)> {
    if title.size.width < px(BUTTON + 3.0) {
        return Vec::new();
    }
    let at = |x: Pixels| Bounds::new(point(x, title.top()), size(px(BUTTON), title.size.height));
    let mut found = vec![(Button::Triangle, at(title.left() + px(3.0)))];
    if title.size.width > px(MIN_WIDTH_FOR_BUTTONS) {
        // What is right of them changes the length of the loop.
        let right = title.right() - px(9.0);
        found.push((Button::Menu, at(right - px(BUTTON))));
        if kind == TrackKind::Audio {
            found.push((Button::QuickSwipe, at(right - px(2.0 * BUTTON + 2.0))));
        }
    }
    found
}

/// A drag in the lane of a take. Times are those of the folder.
#[derive(Clone, Copy, Debug)]
pub struct Swipe {
    pub clip: ClipId,
    take: TakeId,
    choice: Choice,
    /// Takes of notes play as a whole, wherever the pointer goes.
    is_whole: bool,
    timeline: (Ticks, Ticks),
    source: (Ticks, Ticks),
    pressed: Pt,
    /// The view and playhead can move while the mouse is down.
    pressed_tick: f64,
    anchor: Ticks,
    now: Pt,
    kind: Kind,
    has_moved: bool,
    /// Shift: what is left over becomes silent.
    silences: bool,
}

impl Swipe {
    pub fn has_moved(&self) -> bool {
        self.has_moved
    }

    pub fn whole_take(&self, quick_swipe: bool) -> Option<Choice> {
        let single = matches!(self.choice, Choice::Take(id) if id != self.take);
        let is_whole = self.is_whole || (!self.has_moved && (!quick_swipe || single));
        is_whole.then_some(Choice::Take(self.take))
    }

    /// Undo or another person's edit can remove the part while we hold it.
    pub fn is_current(&self, project: &Project) -> bool {
        let Some(clip) = project.clip(self.clip) else {
            return false;
        };
        if clip.chosen.map(|chosen| chosen.choice) != Some(self.choice)
            || (clip.start, clip.end()) != self.timeline
            || (clip.source_start, clip.source_end) != self.source
            || project
                .takes_of(clip)
                .and_then(|folder| folder.take(self.take))
                .is_none()
        {
            return false;
        }
        match self.kind {
            Kind::Choose => true,
            Kind::Part { part } | Kind::Edge { part, .. } => project
                .sections(clip)
                .iter()
                .any(|s| s.take == Some(self.take) && (s.start, s.end) == part),
        }
    }

    pub fn cursor(self) -> CursorStyle {
        match self.kind {
            _ if self.is_whole => CursorStyle::PointingHand,
            Kind::Choose => CursorStyle::IBeam,
            Kind::Edge { .. } => CursorStyle::ResizeLeftRight,
            Kind::Part { .. } => CursorStyle::ClosedHand,
        }
    }
}

/// What a drag changes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// Chooses what it goes over.
    Choose,
    /// Moves an edge of a part that is chosen.
    Edge {
        part: (Ticks, Ticks),
        is_start: bool,
    },
    /// Moves such a part, between what plays before and after it.
    Part { part: (Ticks, Ticks) },
}

/// A lane of a take under the pointer.
#[derive(Clone, Copy, Debug)]
pub struct TakeUnder {
    pub clip: ClipId,
    pub take: TakeId,
    pub speaker: bool,
}

/// `clip` as if it were an ordinary region that plays only this section of it.
pub fn piece(clip: &Clip, section: &Section) -> Clip {
    let start = clip.edge_at(section.start);
    let end = clip.edge_at(section.end);
    let (start, end) = (start.min(end), start.max(end));
    let is_whole = (section.start, section.end) == (clip.source_start, clip.source_end);
    let mut piece = clip.clone();
    piece.source = section.source;
    piece.chosen = None;
    (piece.source_start, piece.source_end) = (section.start, section.end);
    (piece.start, piece.length) = (start, (end - start).max(1));
    if !is_whole {
        // The parts of a comp do not repeat by themselves.
        piece.looped = Loop::Off;
        piece.repeats_until = end;
    }
    piece
}

/// The section that plays at this time, or else the gap there is.
fn around(clip: &Clip, sections: &[Section], tick: Ticks) -> (Ticks, Ticks) {
    let (mut start, mut end) = (clip.source_start, clip.source_end);
    for section in sections {
        if (section.start..section.end).contains(&tick) {
            return (section.start, section.end);
        }
        if section.end <= tick {
            start = section.end;
        } else {
            end = end.min(section.start);
        }
    }
    (start, end)
}

impl Timeline {
    // ---- rows ------------------------------------------------------------

    /// Makes room for the takes of open folders and for lanes of automation. Before
    /// anything asks where a track is.
    pub fn layout_lanes(&mut self, cx: &Context<Self>) {
        self.name_lanes(cx);
        self.takes.above.clear();
        self.takes.heights.clear();
        if self.takes.open.is_empty() && !self.automation.is_shown {
            return;
        }
        let project = self.document.read(cx).project();
        let mut counts = HashMap::new();
        for id in &self.takes.open {
            if let Some(clip) = project.clip(*id)
                && let Some(folder) = project.takes_of(clip)
            {
                let count = counts.entry(clip.track).or_insert(0);
                *count = folder.takes.len().max(*count);
            }
        }
        let mut above = 0.0;
        for track in self.document.read(cx).session().visible_tracks(false) {
            self.takes.above.push(above);
            let takes = counts.get(&track.id).copied().unwrap_or(0) as f32 * TAKE_HEIGHT;
            self.takes.heights.push(takes);
            above += takes + self.automation.height(track.id, project);
        }
        self.takes.above.push(above);
    }

    /// The height of the lanes of takes below a track. Those of automation follow.
    pub fn takes_height(&self, row: usize) -> f32 {
        self.takes.heights.get(row).copied().unwrap_or(0.0)
    }

    /// The height of all lanes above this track.
    pub fn lanes_above(&self, row: usize) -> f32 {
        let above = &self.takes.above;
        above.get(row).or(above.last()).copied().unwrap_or(0.0)
    }

    /// The height of the lanes between a track and the next one.
    pub fn lanes_below(&self, row: usize) -> f32 {
        self.lanes_above(row + 1) - self.lanes_above(row)
    }

    /// The lane at `y` below a track, from the top of the first one. Empty on the track itself.
    pub fn lane_below(&self, row: usize, y: f32) -> Range<f32> {
        let y = y - self.y_of_row(row) - self.viewport.track_height();
        if y < 0.0 {
            return 0.0..0.0;
        }
        let takes = self.takes_height(row);
        let (first, height) = match y < takes {
            true => (0.0, TAKE_HEIGHT),
            false => (takes, LANE_HEIGHT),
        };
        let top = first + ((y - first) / height).floor() * height;
        let all = self.lanes_below(row);
        top.min(all)..(top + height).min(all)
    }

    /// Where a track begins, from the top of the lanes.
    pub fn y_of_row(&self, row: usize) -> f32 {
        self.viewport.y_of_track(row) + self.lanes_above(row)
    }

    /// The track at `y`, with the takes below it. May be past the last one.
    pub fn row_at(&self, y: f32) -> Option<usize> {
        // There is at least one fewer than if there were no lanes of takes.
        let mut row = self.viewport.track_at(y)?;
        while row > 0 && self.y_of_row(row) > y {
            row -= 1;
        }
        Some(row)
    }

    /// The part of a track where its regions are.
    pub fn lane_bounds(&self, row: usize) -> Bounds<Pixels> {
        let lanes = self.areas.lanes;
        Bounds::new(
            point(lanes.left(), lanes.top() + px(self.y_of_row(row))),
            size(lanes.size.width, px(self.viewport.track_height())),
        )
    }

    /// The lane of a take, which is the one with this index from above.
    pub fn take_bounds(&self, clip: &Clip, row: usize, index: usize) -> Bounds<Pixels> {
        let lanes = self.areas.lanes;
        let x = |tick: Ticks| lanes.left() + px(self.viewport.x_of(tick as f64));
        let top = self.lane_bounds(row).bottom() + px(index as f32 * TAKE_HEIGHT);
        Bounds::from_corners(
            point(x(clip.start), top),
            point(x(clip.end()), top + px(TAKE_HEIGHT)),
        )
    }

    // ---- open and closed -------------------------------------------------

    pub fn shows_takes(&self, clip: ClipId) -> bool {
        self.takes.open.contains(&clip)
    }

    pub fn show_takes(&mut self, clips: &[ClipId], show: bool, cx: &mut Context<Self>) {
        if !show
            && let Some(Gesture::Swipe(Swipe { clip, .. }) | Gesture::Listen(clip)) = self.gesture
            && clips.contains(&clip)
        {
            self.gesture = None;
        }
        for clip in clips {
            match show {
                true => self.takes.open.insert(*clip),
                false => self.takes.open.remove(clip),
            };
        }
        self.layout_lanes(cx);
        cx.notify();
    }

    /// Opens the selected take folders, or closes them if all are open.
    pub fn toggle_takes(&mut self, cx: &mut Context<Self>) {
        let clips = self.selected_folders(cx);
        let show = !clips.iter().all(|clip| self.shows_takes(*clip));
        self.show_takes(&clips, show, cx);
    }

    fn selected_folders(&self, cx: &Context<Self>) -> Vec<ClipId> {
        let selected = self.document.read(cx).selected_regions();
        let folders = selected.filter(|clip| clip.chosen.is_some());
        folders.map(|clip| clip.id).collect()
    }

    pub fn toggle_quick_swipe(&mut self, cx: &mut Context<Self>) {
        self.cancel_swipe(cx);
        self.takes.quick_swipe = !self.takes.quick_swipe;
        cx.notify();
    }

    pub fn cancel_swipe(&mut self, cx: &mut Context<Self>) {
        if matches!(self.gesture, Some(Gesture::Swipe(_))) {
            self.gesture = None;
            cx.notify();
        }
    }

    // ---- commands --------------------------------------------------------

    /// Plays the one above or below in the menu.
    pub fn step_take(&mut self, step: isize, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let mut choose = Vec::new();
        for clip in w.selected_regions() {
            let Some((folder, chosen)) = w.project().takes_of(clip).zip(clip.chosen) else {
                continue;
            };
            let choices: Vec<_> = folder.choices().collect();
            let now = choices.iter().position(|choice| *choice == chosen.choice);
            let next = now.and_then(|now| now.checked_add_signed(step));
            if let Some(next) = next.and_then(|next| choices.get(next)) {
                choose.push((clip.id, *next));
            }
        }
        self.document.update(cx, |w, cx| {
            if choose.is_empty() {
                return;
            }
            w.edit(cx, |e| {
                e.group(n!("Select Take").0, |e| {
                    for (clip, choice) in choose {
                        e.choose_take(clip, choice)?;
                    }
                    Ok(())
                })
            });
        });
    }

    pub fn choose_take(&mut self, clip: ClipId, choice: Choice, cx: &mut Context<Self>) {
        (self.document).update(cx, |w, cx| w.edit(cx, |e| e.choose_take(clip, choice)));
    }

    pub fn new_comp(&mut self, cx: &mut Context<Self>) {
        let clips = self.selected_folders(cx);
        self.document.update(cx, |w, cx| {
            w.edit(cx, |e| {
                e.group(n!("New Comp").0, |e| {
                    clips
                        .iter()
                        .try_for_each(|clip| e.new_comp(*clip).map(drop))
                })
            });
        });
    }

    /// What the first selected take folder plays.
    pub fn chosen_take(&self, cx: &Context<Self>) -> Option<Choice> {
        let mut selected = self.document.read(cx).selected_regions();
        selected.find_map(|clip| Some(clip.chosen?.choice))
    }

    pub fn delete_take(&mut self, choice: Choice, cx: &mut Context<Self>) {
        (self.document).update(cx, |w, cx| w.edit(cx, |e| e.delete_take(choice)));
    }

    pub fn rename_take(
        &mut self,
        folder: &TakeFolder,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = match choice {
            Choice::Take(_) => t!("Rename Take"),
            Choice::Comp(_) => t!("Rename Comp"),
        };
        let field = widgets::Editor::open(
            folder.name_of(choice).to_owned(),
            window,
            cx,
            move |this: &mut Self, name, cx| {
                (this.document).update(cx, |w, cx| w.edit(cx, |e| e.rename_take(choice, name)));
                true
            },
            |this| this.dialog = None,
        );
        self.dialog = Some(Dialog::Rename(title, field));
    }

    pub fn rename_chosen_take(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let mut selected = w.selected_regions();
        let found = selected.find_map(|clip| {
            let folder = w.project().takes_of(clip)?;
            Some((folder.clone(), clip.chosen?.choice))
        });
        drop(selected);
        if let Some((folder, choice)) = found {
            self.rename_take(&folder, choice, window, cx);
        }
    }

    pub fn flatten_takes(&mut self, cx: &mut Context<Self>) {
        self.select_result(cx, |e, ids| e.flatten_takes(ids));
    }

    pub fn pack_takes(&mut self, cx: &mut Context<Self>) {
        self.select_result(cx, |e, ids| e.pack_takes(ids).map(|id| vec![id]));
        let folder = self.selected_folders(cx);
        self.show_takes(&folder, true, cx);
    }

    pub fn unpack_takes(&mut self, to_new_tracks: bool, cx: &mut Context<Self>) {
        let folders = self.selected_folders(cx);
        self.select_result(cx, |e, _| {
            e.group(n!("Unpack Take Folder").0, |e| {
                let mut regions = Vec::new();
                for folder in folders {
                    regions.extend(e.unpack_takes(folder, to_new_tracks)?);
                }
                Ok(regions)
            })
        });
    }

    fn select_result(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(
            &mut moss_project_model::Editor,
            &[ClipId],
        ) -> Result<Vec<ClipId>, moss_project_model::EditError>,
    ) {
        self.document.update(cx, |w, cx| {
            let ids = w.selection().regions.clone();
            if let Some(ids) = w.edit(cx, |e| edit(e, &ids)) {
                w.select(w.selection().track, ids, cx);
            }
        });
    }

    // ---- pointer ---------------------------------------------------------

    /// The button of a take folder at this place.
    pub fn take_button(&self, p: Pt, cx: &Context<Self>) -> Option<(ClipId, Button)> {
        let clip = self.clip_under(p, cx)?;
        clip.chosen?;
        let lane = self.lane_bounds(self.row_of(clip.track, cx)?);
        let lanes = self.areas.lanes;
        let x = |tick: Ticks| lanes.left() + px(self.viewport.x_of(tick as f64));
        // Each pass of a loop has a title, but only the first one has buttons.
        let top = lane.top() + px(clip_inset(lane.size.height.into()));
        if top < lanes.top() || x(clip.end()) <= p.x {
            return None;
        }
        let title = Bounds::from_corners(
            point(x(clip.start).max(lanes.left()), top),
            point(
                x(clip.end()).min(lanes.right()),
                lane.top() + px(clip_title_bottom(lane.size.height.into())),
            ),
        );
        let mut buttons = buttons(title, clip.kind).into_iter();
        let found = buttons.find(|(_, bounds)| bounds.contains(&p));
        found.map(|(button, _)| (clip.id, button))
    }

    pub fn take_under(&self, p: Pt, cx: &Context<Self>) -> Option<TakeUnder> {
        if self.takes.open.is_empty() || !self.areas.lanes.contains(&p) {
            return None;
        }
        let row = self.row_at((p.y - self.areas.lanes.top()).into())?;
        let below = f32::from(p.y - self.lane_bounds(row).bottom());
        if below < 0.0 {
            return None;
        }
        let w = self.document.read(cx);
        let track = w.session().visible_tracks(false).get(row)?.id;
        let tick = self.tick_under(p).floor() as Ticks;
        let index = (below / TAKE_HEIGHT) as usize;
        // A shorter stack covers only its own lanes, including their blank ends.
        let (clip, take) = w.between(track, tick, tick + 1).rev().find_map(|clip| {
            if !self.shows_takes(clip.id) || tick >= clip.end() {
                return None;
            }
            let folder = w.project().takes_of(clip)?;
            Some((clip, folder.takes.iter().rev().nth(index)?))
        })?;
        let lane = self.take_bounds(clip, row, index);
        let is_shown = take.start < clip.source_end && take.end > clip.source_start;
        let speaker = speaker(lane.intersect(&self.areas.lanes), lane.top())
            .is_some_and(|button| is_shown && button.contains(&p));
        if !speaker && !(clip.edge_at(take.start)..clip.edge_at(take.end)).contains(&tick) {
            return None;
        }
        Some(TakeUnder {
            clip: clip.id,
            take: take.id,
            speaker,
        })
    }

    /// What a press at this place would drag.
    fn swipe_kind(&self, p: Pt, under: TakeUnder, cx: &Context<Self>) -> Kind {
        let project = self.document.read(cx).project();
        let Some(clip) = project.clip(under.clip) else {
            return Kind::Choose;
        };
        let sections = project.sections(clip);
        let x = |tick: Ticks| self.viewport.x_of(clip.edge_at(tick) as f64);
        let at = f32::from(p.x - self.areas.lanes.left());
        for section in sections {
            if section.take != Some(under.take) {
                continue;
            }
            let part = (section.start, section.end);
            let (left, right) = (x(part.0), x(part.1));
            let reach = REACH.min((right - left) / 3.0);
            for (edge, is_start) in [(left, true), (right, false)] {
                if (at - edge).abs() <= reach {
                    return Kind::Edge { part, is_start };
                }
            }
            if (left..right).contains(&at) {
                return Kind::Part { part };
            }
        }
        Kind::Choose
    }

    pub fn take_cursor(&self, p: Pt, cx: &Context<Self>) -> Option<CursorStyle> {
        let under = self.take_under(p, cx);
        if under.is_some_and(|it| it.speaker) {
            return Some(CursorStyle::PointingHand);
        }
        if matches!(self.tool, Tool::Scissors | Tool::Gain) {
            return None;
        }
        if self.take_button(p, cx).is_some() {
            return Some(CursorStyle::PointingHand);
        }
        let under = under?;
        if !self.takes.quick_swipe || self.has_whole_takes(under.clip, cx) {
            return Some(CursorStyle::PointingHand);
        }
        Some(match self.swipe_kind(p, under, cx) {
            Kind::Choose => CursorStyle::IBeam,
            Kind::Edge { .. } => CursorStyle::ResizeLeftRight,
            Kind::Part { .. } => CursorStyle::OpenHand,
        })
    }

    fn has_whole_takes(&self, clip: ClipId, cx: &Context<Self>) -> bool {
        let clip = self.document.read(cx).project().clip(clip);
        clip.is_some_and(|clip| clip.kind == TrackKind::Instrument)
    }

    /// Whether this press was about takes.
    pub fn press_takes(
        &mut self,
        event: &MouseDownEvent,
        under: Option<TakeUnder>,
        cx: &mut Context<Self>,
    ) -> bool {
        let p = event.position;
        if matches!(self.tool, Tool::Scissors | Tool::Gain) {
            return under.is_some();
        }
        if let Some((clip, button)) = self.take_button(p, cx) {
            let w = self.document.read(cx);
            if !w.is_selected(clip) {
                let track = w.project().clip(clip).map(|clip| clip.track);
                self.select(track, w.with_partners([clip]), cx);
            }
            match button {
                Button::Triangle => self.show_takes(&[clip], !self.shows_takes(clip), cx),
                Button::QuickSwipe => self.toggle_quick_swipe(cx),
                Button::Menu => cx.emit(OpenMenu {
                    popup: Popup::Takes { clip, take: None },
                    at: p,
                }),
            }
            return true;
        }
        let Some(under) = under else {
            return false;
        };
        let w = self.document.read(cx);
        if !w.is_selected(under.clip) {
            let track = w.project().clip(under.clip).map(|clip| clip.track);
            self.select(track, w.with_partners([under.clip]), cx);
        }
        let is_whole = self.has_whole_takes(under.clip, cx);
        if is_whole && event.click_count == 2 {
            // The first click has chosen it.
            cx.emit(OpenEditor(under.clip));
            return true;
        }
        let kind = match self.takes.quick_swipe && !is_whole {
            true => self.swipe_kind(p, under, cx),
            false => Kind::Choose,
        };
        let project = self.document.read(cx).project();
        let Some(clip) = project.clip(under.clip) else {
            return true;
        };
        let Some(chosen) = clip.chosen else {
            return true;
        };
        self.gesture = Some(Gesture::Swipe(Swipe {
            clip: under.clip,
            take: under.take,
            choice: chosen.choice,
            is_whole,
            timeline: (clip.start, clip.end()),
            source: (clip.source_start, clip.source_end),
            pressed: p,
            pressed_tick: self.tick_under(p),
            anchor: self.swiped_to(p, clip, &project.sections(clip), cx),
            now: p,
            kind,
            has_moved: false,
            silences: event.modifiers.shift,
        }));
        true
    }

    pub fn move_swipe(&self, mut swipe: Swipe, event: &MouseMoveEvent) -> Swipe {
        swipe.has_moved |= passed_threshold(swipe.pressed, event.position);
        // Without quick swipe, a click is all there is.
        swipe.has_moved &= self.takes.quick_swipe;
        swipe.now = event.position;
        swipe.silences = event.modifiers.shift;
        swipe
    }

    /// The time of the folder under the pointer. Seams, the ends of takes and the
    /// playhead attract it.
    fn swiped_to(&self, p: Pt, clip: &Clip, sections: &[Section], cx: &App) -> Ticks {
        let w = self.document.read(cx);
        let tick = self.tick_under(p);
        let takes = w.project().takes_of(clip);
        let takes = takes.iter().flat_map(|folder| &folder.takes);
        let edges = (sections.iter().flat_map(|it| [it.start, it.end]))
            .chain(takes.flat_map(|take| [take.start, take.end]))
            .chain([
                clip.source_start,
                clip.source_end,
                clip.to_source(w.playhead().round() as Ticks),
            ]);
        let distance = |edge: &Ticks| (clip.edge_at(*edge) as f64 - tick).abs();
        let nearest = edges.min_by(|a, b| distance(a).total_cmp(&distance(b)));
        let reach = f64::from(REACH) * self.viewport.ticks_per_px();
        let edge = nearest.filter(|edge| distance(edge) <= reach);
        let tick = edge.unwrap_or_else(|| clip.to_source(tick.round() as Ticks));
        tick.clamp(clip.source_start, clip.source_end)
    }

    /// What a drag would change if it ended now.
    pub fn strokes(&self, swipe: &Swipe, cx: &App) -> Vec<Stroke> {
        let project = self.document.read(cx).project();
        let Some(clip) = project.clip(swipe.clip) else {
            return Vec::new();
        };
        let sections = project.sections(clip);
        let to = |p| self.swiped_to(p, clip, &sections, cx);
        let stroke = |a: Ticks, b: Ticks, take| Stroke {
            start: a.min(b),
            end: a.max(b),
            take,
        };
        let take = Some(swipe.take);
        // Somebody else may have changed the neighbouring take since mouse down.
        let neighbour = |edge, left: bool| {
            sections
                .iter()
                .find(|s| if left { s.end == edge } else { s.start == edge })
                .and_then(|s| s.take)
                .filter(|_| !swipe.silences)
        };
        // The generous target for dragging an edge must not steal a click
        // on either side of it.
        if !swipe.has_moved {
            let tick = clip.to_source(swipe.pressed_tick.floor() as Ticks);
            let (start, end) = around(clip, &sections, tick);
            let chosen = sections
                .iter()
                .any(|s| s.take == take && (s.start..s.end).contains(&tick));
            return if !chosen {
                vec![stroke(start, end, take)]
            } else if swipe.silences {
                vec![stroke(start, end, None)]
            } else {
                Vec::new()
            };
        }
        match swipe.kind {
            Kind::Choose => vec![stroke(swipe.anchor, to(swipe.now), take)],
            Kind::Part { part: (start, end) } => {
                let moved = self.tick_under(swipe.now) - swipe.pressed_tick;
                // At the place of the part, and not at the start of the region: the
                // tempo can be another one there.
                let from = clip.to_timeline(start);
                let to = clip.to_source(from + moved.round() as Ticks);
                let moved = to - clip.to_source(from);
                let moved = moved.clamp(clip.source_start - start, clip.source_end - end);
                let left_over = match moved > 0 {
                    true => stroke(start, (start + moved).min(end), neighbour(start, true)),
                    false => stroke((end + moved).max(start), end, neighbour(end, false)),
                };
                vec![left_over, stroke(start + moved, end + moved, take)]
            }
            Kind::Edge {
                part: (start, end),
                is_start,
            } => {
                let now = to(swipe.now);
                let (edge, is_longer) = match is_start {
                    true => (start, now < start),
                    false => (end, now > end),
                };
                let now = if is_longer {
                    now
                } else {
                    now.clamp(start, end)
                };
                let take = if is_longer {
                    take
                } else {
                    neighbour(edge, is_start)
                };
                vec![stroke(edge, now, take)]
            }
        }
    }

    pub fn release_swipe(&mut self, swipe: Swipe, cx: &mut Context<Self>) {
        if !swipe.is_current(self.document.read(cx).project()) {
            return;
        }
        if let Some(choice) = swipe.whole_take(self.takes.quick_swipe) {
            self.choose_take(swipe.clip, choice, cx);
            return;
        }
        let strokes = self.strokes(&swipe, cx);
        if !strokes.is_empty() {
            (self.document).update(cx, |w, cx| w.edit(cx, |e| e.comp(swipe.clip, &strokes)));
        }
    }
}

#[cfg(test)]
mod tests {
    use moss_project_model::SourceId;

    use super::*;

    fn section(start: Ticks, end: Ticks) -> Section {
        Section {
            start,
            end,
            source: SourceId::from_raw(1),
            take: Some(TakeId::from_raw(2)),
        }
    }

    #[test]
    fn a_click_means_the_part_between_two_seams_or_the_whole_gap() {
        let project = moss_project_model::demo::project(2, 7);
        let mut clip = project.clips().nth(1).unwrap().clone();
        (clip.source_start, clip.source_end) = (0, 100);
        let sections = [section(0, 20), section(20, 50), section(70, 90)];
        for (tick, part) in [
            (0, (0, 20)),
            (20, (20, 50)),
            (60, (50, 70)),
            (89, (70, 90)),
            (95, (90, 100)),
        ] {
            assert_eq!(around(&clip, &sections, tick), part, "{tick}");
        }
        assert_eq!(around(&clip, &[], 5), (0, 100));
    }
}
