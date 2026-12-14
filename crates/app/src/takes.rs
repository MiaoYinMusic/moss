//! Take folders in the tracks area: the lanes below an open one, and choosing parts
//! of takes by dragging over them. They are painted in [`crate::takes_paint`].

use std::collections::HashSet;

use gpui::{
    App, Bounds, Context, CursorStyle, MouseDownEvent, MouseMoveEvent, Pixels, Point, Window,
    point, px, size,
};
use moss_model::{Choice, Clip, ClipId, Loop, Project, Section, Stroke, TakeFolder, TakeId, Ticks};

use crate::menus::{OpenMenu, Popup};
use crate::timeline::{Gesture, Timeline, passed_threshold};
use crate::timeline_paint::clip_title_bottom;
use crate::track_dialogs::Dialog;
use crate::ui;

type Pt = Point<Pixels>;

/// The lane of a take. It does not grow with the tracks, so that many of them fit.
pub const TAKE_HEIGHT: f32 = 40.0;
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
    /// How far the lanes of takes push each track down. The last one is for what is
    /// below the tracks.
    above: Vec<f32>,
    /// Dragging over a take chooses this part of it. Otherwise a click chooses the
    /// whole take.
    pub quick_swipe: bool,
}

impl Default for Takes {
    fn default() -> Self {
        Self {
            open: HashSet::new(),
            above: Vec::new(),
            quick_swipe: true,
        }
    }
}

/// The buttons in the title of a take folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    /// Shows or hides the takes.
    Triangle,
    Menu,
    QuickSwipe,
}

/// Where the buttons are in a title that is visible between two edges.
pub fn buttons(title: Bounds<Pixels>) -> Vec<(Button, Bounds<Pixels>)> {
    let at = |x: Pixels| Bounds::new(point(x, title.top()), size(px(BUTTON), title.size.height));
    let mut found = vec![(Button::Triangle, at(title.left() + px(3.0)))];
    if title.size.width > px(MIN_WIDTH_FOR_BUTTONS) {
        // What is right of them changes the length of the loop.
        let right = title.right() - px(9.0);
        found.push((Button::Menu, at(right - px(BUTTON))));
        found.push((Button::QuickSwipe, at(right - px(2.0 * BUTTON + 2.0))));
    }
    found
}

/// A drag in the lane of a take. Times are those of the folder.
#[derive(Clone, Copy, Debug)]
pub struct Swipe {
    pub clip: ClipId,
    take: TakeId,
    pressed: Pt,
    now: Pt,
    kind: Kind,
    has_moved: bool,
    /// Shift: what is left over becomes silent.
    silences: bool,
}

impl Swipe {
    pub fn cursor(self) -> CursorStyle {
        match self.kind {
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
    /// Moves an edge of a part that is chosen. Next to it plays `other`.
    Edge {
        part: (Ticks, Ticks),
        is_start: bool,
        other: Option<TakeId>,
    },
    /// Moves such a part, between what plays before and after it.
    Part {
        part: (Ticks, Ticks),
        before: Option<TakeId>,
        after: Option<TakeId>,
    },
}

/// A lane of a take under the pointer.
#[derive(Clone, Copy, Debug)]
pub struct TakeUnder {
    pub clip: ClipId,
    pub take: TakeId,
}

/// `clip` as if it were an ordinary region that plays only this section of it.
pub fn piece(clip: &Clip, section: &Section) -> Clip {
    let start = clip.edge_at(section.start);
    let end = clip.edge_at(section.end);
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

/// What a region plays, each part as a region of its own.
pub fn pieces(project: &Project, clip: &Clip) -> Vec<Clip> {
    match clip.chosen {
        None => vec![clip.clone()],
        Some(_) => {
            let sections = project.sections(clip);
            sections.iter().map(|it| piece(clip, it)).collect()
        }
    }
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

    /// Makes room for the takes of open folders. Before anything asks where a track
    /// is.
    pub fn layout_takes(&mut self, cx: &Context<Self>) {
        self.takes.above.clear();
        if self.takes.open.is_empty() {
            return;
        }
        let project = self.document.read(cx).project();
        let mut above = 0.0;
        for track in project.tracks_in_order() {
            self.takes.above.push(above);
            let lanes = (project.clips_on(track.id))
                .filter(|clip| self.takes.open.contains(&clip.id))
                .filter_map(|clip| project.takes_of(clip))
                .map(|folder| folder.takes.len());
            above += lanes.max().unwrap_or(0) as f32 * TAKE_HEIGHT;
        }
        self.takes.above.push(above);
    }

    /// The height of all lanes above this track.
    pub fn takes_above(&self, row: usize) -> f32 {
        let above = &self.takes.above;
        above.get(row).or(above.last()).copied().unwrap_or(0.0)
    }

    /// The height of the lanes between a track and the next one.
    pub fn takes_below(&self, row: usize) -> f32 {
        self.takes_above(row + 1) - self.takes_above(row)
    }

    /// Where a track begins, from the top of the lanes.
    pub fn y_of_row(&self, row: usize) -> f32 {
        self.viewport.y_of_track(row) + self.takes_above(row)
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
        for clip in clips {
            match show {
                true => self.takes.open.insert(*clip),
                false => self.takes.open.remove(clip),
            };
        }
        self.layout_takes(cx);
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
        self.takes.quick_swipe = !self.takes.quick_swipe;
        cx.notify();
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
                e.group("Select Take", |e| {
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
                e.group("New Comp", |e| {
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
            Choice::Take(_) => "Rename Take",
            Choice::Comp(_) => "Rename Comp",
        };
        let field = ui::Editor::open(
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
            e.group("Unpack Take Folder", |e| {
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
            &mut moss_model::Editor,
            &[ClipId],
        ) -> Result<Vec<ClipId>, moss_model::EditError>,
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
        let title = Bounds::from_corners(
            point(x(clip.start).max(lanes.left()), lane.top()),
            point(
                x(clip.end()).min(lanes.right()),
                lane.top() + px(clip_title_bottom(lane.size.height.into())),
            ),
        );
        let mut buttons = buttons(title).into_iter();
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
        let track = w.project().tracks_in_order().get(row)?.id;
        let tick = self.tick_under(p).floor() as Ticks;
        let mut clips = w.between(track, tick, tick + 1);
        let clip = clips.rfind(|clip| self.shows_takes(clip.id) && tick < clip.end())?;
        let index = (below / TAKE_HEIGHT) as usize;
        let take = w.project().takes_of(clip)?.takes.iter().rev().nth(index)?;
        Some(TakeUnder {
            clip: clip.id,
            take: take.id,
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
        for (i, section) in sections.iter().enumerate() {
            if section.take != Some(under.take) {
                continue;
            }
            let part = (section.start, section.end);
            let (left, right) = (x(part.0), x(part.1));
            let reach = REACH.min((right - left) / 3.0);
            let next_to = |other: Option<&Section>, edge: Ticks| {
                let other = other.filter(|it| it.start == edge || it.end == edge);
                other.and_then(|other| other.take)
            };
            let before = next_to(i.checked_sub(1).and_then(|i| sections.get(i)), part.0);
            let after = next_to(sections.get(i + 1), part.1);
            for (edge, is_start, other) in [(left, true, before), (right, false, after)] {
                if (at - edge).abs() <= reach {
                    return Kind::Edge {
                        part,
                        is_start,
                        other,
                    };
                }
            }
            if (left..right).contains(&at) {
                return Kind::Part {
                    part,
                    before,
                    after,
                };
            }
        }
        Kind::Choose
    }

    pub fn take_cursor(&self, p: Pt, cx: &Context<Self>) -> Option<CursorStyle> {
        if self.take_button(p, cx).is_some() {
            return Some(CursorStyle::PointingHand);
        }
        let under = self.take_under(p, cx)?;
        if !self.takes.quick_swipe {
            return Some(CursorStyle::PointingHand);
        }
        Some(match self.swipe_kind(p, under, cx) {
            Kind::Choose => CursorStyle::IBeam,
            Kind::Edge { .. } => CursorStyle::ResizeLeftRight,
            Kind::Part { .. } => CursorStyle::OpenHand,
        })
    }

    /// Whether this press was about takes.
    pub fn press_takes(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        let p = event.position;
        if self.scissors {
            return self.take_under(p, cx).is_some();
        }
        if let Some((clip, button)) = self.take_button(p, cx) {
            let w = self.document.read(cx);
            if !w.is_selected(clip) {
                let track = w.project().clip(clip).map(|clip| clip.track);
                self.select(track, vec![clip], cx);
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
        let Some(under) = self.take_under(p, cx) else {
            return false;
        };
        let w = self.document.read(cx);
        self.before_drag = w.selection().clone();
        if !w.is_selected(under.clip) {
            let track = w.project().clip(under.clip).map(|clip| clip.track);
            self.select(track, vec![under.clip], cx);
        }
        let kind = match self.takes.quick_swipe {
            true => self.swipe_kind(p, under, cx),
            false => Kind::Choose,
        };
        self.gesture = Some(Gesture::Swipe(Swipe {
            clip: under.clip,
            take: under.take,
            pressed: p,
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
        let instead = |other: Option<TakeId>| other.filter(|_| !swipe.silences);
        match swipe.kind {
            Kind::Choose if swipe.has_moved => {
                vec![stroke(to(swipe.pressed), to(swipe.now), take)]
            }
            Kind::Choose => {
                let tick = clip.to_source(self.tick_under(swipe.pressed) as Ticks);
                let (start, end) = around(clip, &sections, tick);
                vec![stroke(start, end, take)]
            }
            Kind::Part { part, .. } if !swipe.has_moved => match swipe.silences {
                true => vec![stroke(part.0, part.1, None)],
                false => Vec::new(),
            },
            Kind::Part {
                part: (start, end),
                before,
                after,
            } => {
                let moved = self.tick_under(swipe.now) - self.tick_under(swipe.pressed);
                let moved = clip.to_source(clip.start + moved.round() as Ticks);
                let moved = moved - clip.source_start;
                let moved = moved.clamp(clip.source_start - start, clip.source_end - end);
                let left_over = match moved > 0 {
                    true => stroke(start, (start + moved).min(end), instead(before)),
                    false => stroke((end + moved).max(start), end, instead(after)),
                };
                vec![left_over, stroke(start + moved, end + moved, take)]
            }
            Kind::Edge { .. } if !swipe.has_moved => Vec::new(),
            Kind::Edge {
                part: (start, end),
                is_start,
                other,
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
                let take = if is_longer { take } else { instead(other) };
                vec![stroke(edge, now, take)]
            }
        }
    }

    pub fn release_swipe(&mut self, swipe: Swipe, cx: &mut Context<Self>) {
        let strokes = self.strokes(&swipe, cx);
        let w = self.document.read(cx);
        let chosen = w.project().clip(swipe.clip).and_then(|clip| clip.chosen);
        let Some(chosen) = chosen else {
            return;
        };
        let plays_take = matches!(chosen.choice, Choice::Take(_));
        let is_click = swipe.kind == Kind::Choose && !swipe.has_moved;
        if is_click && (plays_take || !self.takes.quick_swipe) {
            // All of it, so there is nothing to put together.
            self.choose_take(swipe.clip, Choice::Take(swipe.take), cx);
        } else if !strokes.is_empty() {
            (self.document).update(cx, |w, cx| w.edit(cx, |e| e.comp(swipe.clip, &strokes)));
        }
    }
}

#[cfg(test)]
mod tests {
    use moss_model::SourceId;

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
        let project = moss_model::demo::project(2, 7);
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
