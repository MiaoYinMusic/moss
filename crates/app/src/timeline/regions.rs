//! Region selection and gestures. Only the preview moves until mouse-up.

use std::collections::HashMap;
use std::ops::Deref;
use std::sync::Arc;

use crate::macos::LOOP_POINTER;
use crate::project_window::workspace::{Overview, Selection, Workspace};
use crate::timeline::global_tracks::Selected;
use crate::timeline::paint::clip_title_bottom;
use crate::timeline::region_automation::Placement;
use crate::timeline::region_clipboard::Clipboard;
use crate::timeline::viewport::Viewport;
use crate::timeline::{Copied, Gesture, OpenEditor, Timeline, Tool, passed_threshold};
use crate::widgets;
use gpui::{
    App, Bounds, Context, CursorStyle, Modifiers, MouseDownEvent, Pixels, Point, Window, point, px,
};
use moss_media_files::Peaks;
use moss_project_model::{
    ChangeId, ChangeKind, Clip, ClipId, ClipTarget, DragMode, EditError, Editor, FileHash, Loop,
    MAX_TIME, Placed, Project, TICKS_PER_SHOWN_TICK, Ticks, Track, TrackId, TrackKind, gain_of,
};
use moss_project_session::Joined;
use moss_ui_kit::words::Text;

type Pt = Point<Pixels>;

const NO_REGIONS: Text =
    n!("This channel cannot hold regions. Choose an audio or software instrument track.");

pub(crate) struct RegionFade {
    owner: ClipId,
    pub edge: Ticks,
    pub frames: f64,
    crosses_into: Option<ClipId>,
    kind: moss_project_model::FadeType,
    curve: i8,
}

impl RegionFade {
    pub fn is_crossfade(&self) -> bool {
        self.crosses_into.is_some()
    }

    pub fn extent(&self) -> f64 {
        if self.is_crossfade() { 0.5 } else { 1. }
    }

    pub fn gain(&self, elapsed: f64, rising: bool) -> f32 {
        if self.is_crossfade() {
            self.kind.gain(0.5 + elapsed as f32, self.curve, rising)
        } else {
            moss_project_model::FadeType::Out.gain(elapsed.abs() as f32, self.curve, true)
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many dragged regions have been looked at. Whoever takes the list goes through it.
    pub(crate) static PREVIEW_LOOKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many regions have been painted, without those in closed stacks.
    pub(crate) static PAINTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many regions of closed stacks have been looked at to paint them.
    pub(crate) static OVERVIEW_LOOKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How often a stack has been asked for the color of its bar.
    pub(crate) static BARS_ASKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The regions as a drag shows them, in the order in which they are painted.
#[derive(Default)]
pub struct Preview {
    clips: Vec<Clip>,
    by_id: HashMap<ClipId, usize>,
    by_track: HashMap<TrackId, Vec<Placed>>,
}

impl Preview {
    fn new(clips: Vec<Clip>) -> Self {
        let by_id = clips.iter().enumerate().map(|(i, c)| (c.id, i)).collect();
        let mut on: HashMap<_, Vec<_>> = HashMap::new();
        for clip in &clips {
            on.entry(clip.track).or_default().push(clip);
        }
        let by_track = on.into_iter();
        let by_track = by_track
            .map(|(track, clips)| (track, Placed::in_time(clips)))
            .collect();
        Self {
            clips,
            by_id,
            by_track,
        }
    }

    fn resize_open_loops(&mut self, project: &Project, other_end: &mut Option<Ticks>) {
        if !self.clips.iter().any(|c| c.looped == Loop::UntilNext) {
            return;
        }
        let resized_end = self
            .clips
            .iter()
            .map(|c| c.repeats_until)
            .max()
            .unwrap_or(0);
        let mut song_end = || {
            if resized_end >= project.end() {
                return resized_end;
            }
            let unchanged_end = other_end.get_or_insert_with(|| {
                project
                    .clips()
                    .filter(|c| !self.by_id.contains_key(&c.id))
                    .map(Clip::end_with_fixed_loop)
                    .max()
                    .unwrap_or(0)
            });
            resized_end.max(*unchanged_end)
        };

        // The left edges can have moved. Take resized starts from the preview.
        for (&track, lane) in &mut self.by_track {
            let mut unchanged = project.placed_on(track);
            let mut through = 0;
            for i in 0..lane.len() {
                let clip = &mut self.clips[self.by_id[&lane[i].id]];
                if clip.looped == Loop::UntilNext {
                    let start = clip.start;
                    unchanged = &unchanged[unchanged.partition_point(|c| c.start <= start)..];
                    while let Some((first, rest)) = unchanged.split_first() {
                        if !self.by_id.contains_key(&first.id) {
                            break;
                        }
                        unchanged = rest;
                    }
                    let later = &lane[i + 1..];
                    let next_resized = later.get(later.partition_point(|c| c.start <= start));
                    let stop = unchanged
                        .first()
                        .map(|c| c.start)
                        .into_iter()
                        .chain(next_resized.map(|c| c.start))
                        .min()
                        .unwrap_or_else(&mut song_end);
                    clip.repeats_until = clip.end().max(stop);
                    lane[i].end = clip.repeats_until;
                }
                through = through.max(lane[i].end);
                lane[i].through = through;
            }
        }
    }

    pub fn get(&self, id: ClipId) -> Option<&Clip> {
        #[cfg(test)]
        PREVIEW_LOOKS.set(PREVIEW_LOOKS.get() + 1);
        self.by_id.get(&id).map(|&i| &self.clips[i])
    }

    /// Those on this track at this tick.
    fn at(&self, track: TrackId, tick: Ticks) -> impl Iterator<Item = &Clip> {
        let lane = self.by_track.get(&track).map_or(&[][..], Vec::as_slice);
        Placed::between(lane, tick, tick + 1).filter_map(|placed| self.get(placed.id))
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

impl Deref for Preview {
    type Target = [Clip];

    fn deref(&self) -> &[Clip] {
        #[cfg(test)]
        PREVIEW_LOOKS.set(PREVIEW_LOOKS.get() + self.clips.len());
        &self.clips
    }
}

impl Workspace {
    fn crossfade_at<'a>(
        &'a self,
        c: &'a Clip,
        edge: Ticks,
        incoming: bool,
        preview: &'a Preview,
    ) -> Option<(&'a Clip, &'a Clip)> {
        let project = self.project();
        let neighbour = |tick| {
            Placed::between(project.placed_on(c.track), tick, tick + 1)
                .filter_map(|placed| project.clip(placed.id))
                .filter(|other| preview.get(other.id).is_none())
                .chain(preview.at(c.track, tick))
                .filter(|other| !other.muted)
                .max_by_key(|other| other.height())
        };
        let (a, b, region_side) = if incoming && edge == c.start {
            (neighbour(edge - 1)?, c, edge)
        } else if !incoming && edge == c.repeats_until && c.fade_out_ms > 0. {
            (c, neighbour(edge)?, edge - 1)
        } else {
            return None;
        };
        (a.can_crossfade_into(b) && neighbour(region_side).is_some_and(|top| top.id == c.id))
            .then_some((a, b))
    }

    pub(crate) fn region_fade(
        &self,
        c: &Clip,
        start: Ticks,
        incoming: bool,
        preview: &Preview,
    ) -> Option<RegionFade> {
        let edge = if incoming { start } else { start + c.length };
        let crossing = self
            .crossfade_at(c, edge, incoming, preview)
            .and_then(|(a, b)| self.project().crossfade_ms(a, b).map(|ms| (a, b.id, ms)));
        let (owner, ms, curve, crosses_into) = match crossing {
            Some((a, b, ms)) => (a, ms, a.fade_out_curve, Some(b)),
            None if incoming => (c, c.fade_in_ms, c.fade_in_curve, None),
            None => (c, c.fade_out_ms, c.fade_out_curve, None),
        };
        (ms > 0.).then_some(RegionFade {
            owner: owner.id,
            edge,
            frames: ms * moss_project_model::SAMPLE_RATE / 1000.,
            crosses_into,
            kind: owner.fade_type,
            curve,
        })
    }
}

/// The fraction down either part of the row. The lanes below keep their height on zoom.
#[derive(Clone, Copy, Debug)]
enum BandOffset {
    Track(f32),
    Lanes(f32),
}

#[derive(Clone, Copy, Debug)]
pub struct Band {
    pressed: Pt,
    tick: f64,
    track: Option<TrackId>,
    /// The fallback when the starting row has no visible track by that ID.
    row: usize,
    offset: BandOffset,
    now: Pt,
    extend: bool,
    seeks_on_click: bool,
    /// The view and corner at the last selection, if it has moved.
    view: Viewport,
    last_corner: Option<(Pt, Option<TrackId>)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Pitch(moss_project_model::PitchNote),
    Move,
    Left,
    Right,
    Loop,
    Fade {
        owner: ClipId,
        incoming: bool,
        crosses_into: Option<ClipId>,
    },
    Curve {
        owner: ClipId,
        incoming: bool,
        falling: bool,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct RegionDrag {
    pub id: ClipId,
    pressed: Pt,
    /// The view can scroll and zoom while the button is down.
    pressed_tick: f64,
    pub now: Pt,
    part: Part,
    toggle: bool,
    overview: Option<TrackId>,
    pub copy: bool,
    pub alias: bool,
    stretch: Option<f64>,
    /// The last end outside the selection, for a loop that reaches the end of the song.
    pub(super) other_regions_end: Option<Ticks>,
    /// See [`Grid::goes_aside`](crate::timeline::grid::Grid::goes_aside).
    was_aside: bool,
    /// At the last movement.
    pub(super) modifiers: Modifiers,
    /// The one that the preview was made for.
    pub(super) view: Viewport,
}

/// Those that are still there.
fn clips<'a>(ids: &'a [ClipId], project: &'a Project) -> impl Iterator<Item = &'a Clip> {
    ids.iter().filter_map(|id| project.clip(*id))
}

impl RegionDrag {
    pub(super) fn sets_fade(self) -> bool {
        matches!(self.part, Part::Fade { .. })
    }

    pub fn moves_pitch(self) -> bool {
        matches!(self.part, Part::Pitch(_)) && self.now != self.pressed
    }

    /// Selection follows the press. A crossing on either side edits
    /// the outgoing region, which need not be selected.
    pub fn target(self) -> ClipId {
        match self.part {
            Part::Curve { owner, .. } | Part::Fade { owner, .. } => owner,
            _ => self.id,
        }
    }

    pub(super) fn crossfade_is_current(self, w: &Workspace) -> bool {
        let Part::Fade {
            owner,
            crosses_into: Some(incoming),
            ..
        } = self.part
        else {
            return true;
        };
        let Some(pressed) = w.project().clip(self.id) else {
            return false;
        };
        let left = self.id == incoming;
        let edge = if left { pressed.start } else { pressed.end() };
        w.crossfade_at(pressed, edge, left, &Preview::default())
            .is_some_and(|(a, b)| a.id == owner && b.id == incoming)
    }

    fn horizontal_only(self, held: &[ClipId], w: &Workspace) -> bool {
        self.overview.is_some()
            || clips(held, w.project())
                .any(|c| w.session().visible_parent(c.track, false) != c.track)
    }

    pub fn pitch_offset(self, clip: ClipId, n: moss_project_model::PitchNote) -> i32 {
        if self.id != clip || !matches!(self.part, Part::Pitch(p) if p.from == n.from) {
            return 0;
        }
        let delta = (f32::from(self.pressed.y - self.now.y) / 12.).round() as i32 * 100;
        (n.shift + delta).clamp(-2400, 2400) - n.shift
    }

    pub fn cursor(self) -> CursorStyle {
        match self.part {
            Part::Curve { .. } | Part::Pitch(_) => CursorStyle::ResizeUpDown,
            Part::Move => CursorStyle::ClosedHand,
            Part::Loop => LOOP_POINTER,
            _ => CursorStyle::ResizeLeftRight,
        }
    }

    pub fn is_loop(self) -> bool {
        self.part == Part::Loop
    }

    pub fn label(self) -> &'static str {
        match self.part {
            Part::Pitch(_) => t!("Pitch"),
            Part::Move if self.alias => t!("Alias"),
            Part::Move if self.copy => t!("Copy"),
            Part::Move => t!("Move"),
            Part::Curve { .. } => t!("Fade Curve"),
            Part::Left | Part::Right if self.stretch.is_some() => t!("Stretch"),
            Part::Left | Part::Right => t!("Trim"),
            Part::Loop => t!("Loop"),
            Part::Fade {
                crosses_into: Some(_),
                ..
            } => t!("Crossfade"),
            Part::Fade { incoming: true, .. } => t!("Fade In"),
            Part::Fade { .. } => t!("Fade Out"),
        }
    }
}

impl Timeline {
    pub fn select(&mut self, track: Option<TrackId>, ids: Vec<ClipId>, cx: &mut Context<Self>) {
        self.globals.selected = Selected::Nothing;
        self.document.update(cx, |w, cx| w.select(track, ids, cx));
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        if matches!(self.gesture, Some(Gesture::Band(_))) {
            self.gesture = None;
            cx.notify();
        }
        let w = self.document.read(cx);
        if self.globals.has_chords_selected() {
            let ids = w.project().chords().iter().map(|c| c.id).collect();
            return self.select_global(Selected::Chords(ids), cx);
        }
        self.select(
            w.selection().track,
            // Every hidden region belongs to a visible overview block.
            w.project()
                .tracks_in_order()
                .into_iter()
                .flat_map(|t| w.project().clips_on(t.id))
                .map(|c| c.id)
                .collect(),
            cx,
        );
    }

    pub fn neighbor(&mut self, next: bool, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let Some(track) = w.selection().track else {
            return;
        };
        let track = w.session().visible_parent(track, false);
        if w.session().closed(track, false) {
            let blocks = &w.overview(track).blocks;
            let selected = |b: &Overview| b.is_selected;
            let block = if next {
                let index = blocks.iter().rposition(selected).map_or(0, |i| i + 1);
                blocks.get(index)
            } else {
                let end = blocks.iter().position(selected).unwrap_or(blocks.len());
                blocks[..end].last()
            };
            if let Some(block) = block {
                self.viewport.follow(block.start as f64, self.extent(cx));
                self.select(
                    Some(track),
                    w.with_partners(block.clips.iter().copied()),
                    cx,
                );
            }
            return;
        }
        let chosen = {
            let mut lane = w.between(track, 0, MAX_TIME);
            if next {
                let edge = w
                    .selected_regions()
                    .filter(|c| c.track == track)
                    .map(|c| (c.start, c.id))
                    .max();
                lane.find(|c| edge.is_none_or(|at| (c.start, c.id) > at))
            } else {
                let edge = w
                    .selected_regions()
                    .filter(|c| c.track == track)
                    .map(|c| (c.start, c.id))
                    .min();
                lane.rfind(|c| edge.is_none_or(|at| (c.start, c.id) < at))
            }
        };
        if let Some(c) = chosen {
            let extent = self.extent(cx);
            let ids = w.with_partners([c.id]);
            self.viewport.follow(c.start as f64, extent);
            self.select(Some(track), ids, cx);
        }
    }

    pub fn selection_range(&self, cx: &Context<Self>) -> Option<(Ticks, Ticks)> {
        let w = self.document.read(cx);
        moss_project_session::range_of_regions(w.project(), &w.selection().regions)
    }

    pub fn edit_selection(
        &self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Editor, &[ClipId]) -> Result<(), EditError>,
    ) {
        self.document.update(cx, |w, cx| {
            let ids = w.selection().regions.clone();
            if !ids.is_empty() {
                w.edit(cx, |e| edit(e, &ids));
            }
        });
    }

    pub fn mute_regions(&mut self, cx: &mut Context<Self>) {
        let muted = !self.document.read(cx).selected_regions().all(|c| c.muted);
        self.edit_selection(cx, |e, ids| e.mute_clips(ids, muted));
    }

    pub fn loop_regions(&mut self, cx: &mut Context<Self>) {
        let looping = self
            .document
            .read(cx)
            .selected_regions()
            .all(|c| c.looped != Loop::Off);
        self.edit_selection(cx, |e, ids| {
            e.loop_clips(ids, if looping { Loop::Off } else { Loop::UntilNext })
        });
    }

    pub fn split(&mut self, at: Ticks, cx: &mut Context<Self>) {
        let halves = self.document.update(cx, |w, cx| {
            let mut ids = w.selection().regions.clone();
            if ids.is_empty() {
                ids.extend(
                    w.project()
                        .clips()
                        .filter(|c| c.start < at && at < c.end())
                        .map(|c| c.id),
                );
            }
            // split_clips skips selected regions outside the cut.
            let cut: Vec<_> = ids
                .iter()
                .copied()
                .filter(|id| {
                    w.project()
                        .clip(*id)
                        .is_some_and(|clip| clip.can_split_at(at))
                })
                .collect();
            let right = w.edit(cx, |e| e.split_clips(&ids, at))?;
            let halves = cut.into_iter().zip(right.iter().copied()).collect();
            ids.extend(right);
            w.select(w.selection().track, ids, cx);
            Some(halves)
        });
        // Both halves show their takes, or none does.
        let halves: Vec<(ClipId, ClipId)> = halves.unwrap_or_default();
        let shown = halves.iter().filter(|(left, _)| self.shows_takes(*left));
        let shown: Vec<_> = shown.map(|(_, right)| *right).collect();
        self.show_takes(&shown, true, cx);
    }

    pub fn join(&mut self, flatten: bool, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            let ids = w.selection().regions.clone();
            let joined = if flatten {
                w.change(cx, |s| s.flatten_and_merge(&ids, None))
            } else {
                w.change(cx, |s| s.join_regions(&ids, None))
            };
            if let Some(Joined::Now(ids)) = joined {
                let first = ids.first().and_then(|&id| w.project().clip(id));
                w.select(first.map(|c| c.track), ids, cx);
            }
        });
    }

    pub fn repeat(&mut self, cx: &mut Context<Self>) {
        if let Some((start, end)) = self.selection_range(cx) {
            self.shift(end - start, true, cx);
        }
    }

    pub fn nudge(&mut self, direction: Ticks, cx: &mut Context<Self>) {
        if let Some((start, _)) = self.selection_range(cx) {
            let bar = self.document.read(cx).project().bars().at(start);
            let step = self.grid.step(bar.signature, self.viewport.ticks_per_px());
            self.shift(step * direction, false, cx);
        }
    }

    pub fn move_to_playhead(&mut self, cx: &mut Context<Self>) {
        if let Some((start, _)) = self.selection_range(cx) {
            self.shift(self.playhead(cx) - start, false, cx);
        }
    }

    pub fn playhead(&self, cx: &App) -> Ticks {
        self.document.read(cx).playhead().round() as Ticks
    }

    fn shift(&mut self, delta: Ticks, copy: bool, cx: &mut Context<Self>) {
        let targets: Vec<_> = self
            .document
            .read(cx)
            .selected_regions()
            .map(|c| ClipTarget {
                clip: c.id,
                track: c.track,
                start: c.start + delta,
            })
            .collect();
        if let Some(first) = targets.first() {
            self.place(
                Placement::Regions {
                    track: first.track,
                    targets,
                    copy,
                    alias: false,
                    // Only the mouse obeys the Drag mode.
                    mode: DragMode::Overlap,
                },
                cx,
            );
        }
    }

    pub fn copy(&mut self, cut: bool, cx: &mut Context<Self>) {
        if cut && self.cut_points(cx) {
            return cx.notify();
        }
        if self.copy_chords(cx) || self.copy_tempo(cx) || self.copy_points(cx) {
            if cut {
                self.delete_selected(cx);
            }
            cx.emit(Copied);
            return cx.notify();
        }
        let w = self.document.read(cx);
        let selection = w.selection().clone();
        if selection.regions.is_empty() {
            return;
        }
        if cut {
            self.place(Placement::Cut(selection), cx);
        } else {
            let clipboard = Clipboard::regions(w.project(), w.selected_regions());
            self.copied(clipboard, selection, cx);
        }
    }

    pub(super) fn copied(
        &mut self,
        clipboard: Clipboard,
        selection: Selection,
        cx: &mut Context<Self>,
    ) {
        self.clipboard = clipboard;
        // Also after a cut, for when it is undone.
        self.pasted = vec![selection.regions];
        self.automation.copied.clear();
        self.globals.clear_clipboard();
        cx.emit(Copied);
        cx.notify();
    }

    pub(super) fn paste_start(
        &self,
        project: &Project,
        targets: &[ClipTarget],
        at: Ticks,
        copy_existing: bool,
    ) -> Result<Ticks, EditError> {
        // An open loop can stop at the new region, after its first pass.
        let region_end = Clip::end_with_fixed_loop;
        let mut taken = HashMap::new();
        for ids in &self.pasted {
            let Some(group_end) = clips(ids, project).map(region_end).max() else {
                continue;
            };
            taken.extend(clips(ids, project).map(|clip| (clip.id, (region_end(clip), group_end))));
        }
        let mut start = at;
        loop {
            let mut behind = None;
            for (track, span) in self
                .clipboard
                .spans(project, targets, start - at, copy_existing)
            {
                if span.end > MAX_TIME {
                    return Err(EditError::OutOfRange(
                        n!("this is beyond the longest time that a project can have").0,
                    ));
                }
                for other in Placed::between(project.placed_on(track), span.start, span.end) {
                    if let Some(&(end, group_end)) = taken.get(&other.id)
                        && end > span.start
                    {
                        behind = behind.max(Some(group_end));
                    }
                }
            }
            let Some(behind) = behind else {
                return Ok(start);
            };
            start = behind;
        }
    }

    pub fn paste(&mut self, cx: &mut Context<Self>) {
        let at = self.playhead(cx);
        if !self.globals.copied_chords.is_empty() {
            return self.paste_chords(at, cx);
        }
        if !self.globals.copied.is_empty() {
            return self.paste_tempo(at, cx);
        }
        if !self.automation.copied.is_empty() {
            return self.paste_points(at, cx);
        }
        let w = self.document.read(cx);
        let Some(track) = w.selection().track else {
            return;
        };
        let project = w.project();
        if !w.session().closed(track, false)
            && project.track(track).is_some_and(|t| !t.kind.has_clips())
        {
            return self
                .document
                .update(cx, |w, cx| w.complain(NO_REGIONS.look_up(), cx));
        }
        let targets = match self.clipboard.targets(project, track, at) {
            Ok(targets) => targets,
            Err(error) => return self.complain(error, cx),
        };
        self.place(Placement::Paste { targets, track, at }, cx);
    }

    pub(super) fn complain(&self, error: EditError, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| w.complain(error, cx));
    }

    pub(super) fn pasted(
        &mut self,
        ids: Vec<ClipId>,
        at: Ticks,
        step: (ChangeId, ChangeId),
        cx: &mut Context<Self>,
    ) {
        let w = self.document.read(cx);
        if let Some(end) = clips(&ids, w.project())
            .map(Clip::end_with_fixed_loop)
            .max()
        {
            self.pasted.push(ids);
            if !w.session().transport().playing {
                self.paste_playheads.insert(step, (at, end));
                self.go_to(end, cx);
            }
        }
    }

    /// The cards for the first track were about the previous alternative.
    pub(crate) fn song_changed(&mut self, _: &mut Context<Self>) {
        self.first = None;
        self.waiting = None;
    }

    /// After undo, the playhead is again where the region was pasted. After redo, it is
    /// behind it.
    pub(crate) fn follow_history(&mut self, since: usize, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        if self.paste_playheads.is_empty() || w.session().transport().playing {
            return;
        }
        let before = self.playhead(cx);
        let mut at = before;
        let editor = w.session().editor();
        let alternative = editor.alternative();
        for change in editor
            .changes_since(since)
            .filter(|c| editor.is_from_here(c))
        {
            let redo = matches!(change.kind, ChangeKind::Redo(_));
            let moves = editor
                .edits_of(change)
                .iter()
                .filter_map(|&id| self.paste_playheads.get(&(alternative, id)));
            let follow = |at, &(start, end)| {
                let (from, to) = if redo { (start, end) } else { (end, start) };
                if at == from { to } else { at }
            };
            at = if redo {
                moves.rev().fold(at, follow)
            } else {
                moves.fold(at, follow)
            };
        }
        if at != before {
            self.go_to(at, cx);
        }
    }

    pub fn track_under(&self, p: Pt, cx: &App) -> Option<TrackId> {
        let row = self.row_at((p.y - self.areas.lanes.top()).into())?;
        Some(
            self.document
                .read(cx)
                .session()
                .visible_tracks(false)
                .get(row)?
                .id,
        )
    }

    pub(crate) fn block_under(&self, p: Pt, cx: &Context<Self>) -> Option<(TrackId, Overview)> {
        if !self.areas.lanes.contains(&p) {
            return None;
        }
        let main = self.track_under(p, cx)?;
        let w = self.document.read(cx);
        if !w.session().closed(main, false) || self.y_in_row(p) >= self.viewport.track_height() {
            return None;
        }
        let at = self.tick_under(p).floor() as Ticks;
        let blocks = &w.overview(main).blocks;
        let block = blocks.iter().find(|b| b.start <= at && at < b.end)?;
        Some((main, block.clone()))
    }

    pub fn clip_under<'a>(&self, p: Pt, cx: &'a Context<Self>) -> Option<&'a Clip> {
        if !self.areas.lanes.contains(&p) {
            return None;
        }
        if self.y_in_row(p) >= self.viewport.track_height() {
            // In the lanes of takes.
            return None;
        }
        let track = self.track_under(p, cx)?;
        let tick = self.tick_under(p).floor() as Ticks;
        self.document
            .read(cx)
            .between(track, tick, tick + 1)
            .next_back()
    }

    /// How far it is below the top of its track.
    fn y_in_row(&self, p: Pt) -> f32 {
        let y = f32::from(p.y - self.areas.lanes.top());
        self.row_at(y).map_or(y, |row| y - self.y_of_row(row))
    }

    /// A crossfade belongs to the outgoing region even on the right of the cut.
    pub fn fade_under(&self, c: &Clip, p: Pt, cx: &Context<Self>) -> Option<(ClipId, bool, bool)> {
        let height = self.viewport.track_height();
        let title = clip_title_bottom(height);
        let y = self.y_in_row(p);
        if c.kind != TrackKind::Audio || y < title {
            return None;
        }
        let w = self.document.read(cx);
        let tempo = w.project().tempo();
        let frame = tempo.frames_at(self.tick_under(p));
        let distance = |gain: f32| (height - y - gain * (height - title)).abs();
        for incoming in [false, true] {
            let Some(fade) = w.region_fade(c, c.start, incoming, &self.preview) else {
                continue;
            };
            let elapsed = (frame - tempo.frames_at(fade.edge as f64)) / fade.frames;
            if elapsed.abs() > fade.extent() {
                continue;
            }
            let up = distance(fade.gain(elapsed, true));
            let down = if fade.is_crossfade() {
                distance(fade.gain(elapsed, false))
            } else {
                f32::INFINITY
            };
            if up.min(down) < 8. {
                return Some((fade.owner, incoming && !fade.is_crossfade(), down < up));
            }
        }
        None
    }

    fn part(&self, c: &Clip, p: Pt, m: Modifiers, cx: &Context<Self>) -> Part {
        let tick = self.tick_under(p);
        let edge = (self.viewport.ticks_per_px() * 8.).min(c.length as f64 / 3.);
        let left = tick - (c.start as f64) < edge;
        let right = (c.end() as f64 - tick).abs() < edge;
        let y = self.y_in_row(p);
        if c.kind == TrackKind::Audio && ((m.control && m.shift) || y < 9.) && (left || right) {
            let fade = self
                .document
                .read(cx)
                .region_fade(c, c.start, left, &self.preview);
            let crossing = fade.filter(RegionFade::is_crossfade);
            return Part::Fade {
                owner: crossing.as_ref().map_or(c.id, |f| f.owner),
                incoming: left && crossing.is_none(),
                crosses_into: crossing.and_then(|f| f.crosses_into),
            };
        }
        let height = self.viewport.track_height();
        let is_title = y < clip_title_bottom(height).min(height / 2.);
        let at_loop = c.repeats_until as f64 - tick < edge;
        if is_title && at_loop {
            return Part::Loop;
        }
        if y > height - 16. {
            if left {
                return Part::Left;
            }
            if right {
                return Part::Right;
            }
        }
        if !m.alt
            && let Some((owner, incoming, falling)) = self.fade_under(c, p, cx)
        {
            return Part::Curve {
                owner,
                incoming,
                falling,
            };
        }
        if let Some(row) = self.row_of(c.track, cx)
            && let Some((note, _)) = self
                .pitch_bars(self.document.read(cx), c, row, c.start)
                .into_iter()
                .find(|(_, b)| b.contains(&p))
        {
            return Part::Pitch(note);
        }
        // As in Logic Pro, the rest of the right edge loops in its upper half. The
        // lower half of both edges trims.
        let upper = y < height / 2.;
        if at_loop && (upper || c.looped != Loop::Off) {
            return Part::Loop;
        }
        match (upper, left, right) {
            (false, true, _) => Part::Left,
            (false, _, true) => Part::Right,
            _ => Part::Move,
        }
    }

    /// Whole passes attract the end of a loop, also where they are not on the grid.
    fn loop_end(&self, c: &Clip, tick: f64, m: Modifiers, cx: &Context<Self>) -> Ticks {
        let passes = ((tick - c.start as f64) / c.length as f64).round().max(1.);
        let whole = c.start + passes as Ticks * c.length;
        let is_near = (whole as f64 - tick).abs() < 8. * self.viewport.ticks_per_px();
        if is_near && self.grid.is_on && !m.control {
            whole.min(MAX_TIME)
        } else {
            self.snapped(tick, m, cx)
        }
    }

    pub fn region_cursor(&self, p: Pt, cx: &Context<Self>) -> Option<CursorStyle> {
        if self.block_under(p, cx).is_some() {
            return Some(match self.tool {
                Tool::Scissors => CursorStyle::Crosshair,
                Tool::Gain => CursorStyle::OperationNotAllowed,
                _ => CursorStyle::OpenHand,
            });
        }
        let c = self.clip_under(p, cx)?;
        match self.tool {
            Tool::Scissors => return Some(CursorStyle::Crosshair),
            Tool::Gain if c.kind == TrackKind::Audio => return Some(CursorStyle::ResizeUpDown),
            Tool::Gain => return Some(CursorStyle::OperationNotAllowed),
            _ => {}
        }
        Some(match self.part(c, p, Modifiers::default(), cx) {
            Part::Loop => LOOP_POINTER,
            Part::Curve { .. } | Part::Pitch(_) => CursorStyle::ResizeUpDown,
            Part::Move => CursorStyle::OpenHand,
            _ => CursorStyle::ResizeLeftRight,
        })
    }

    pub fn press_lane(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (p, m) = (event.position, event.modifiers);
        let under = self.take_under(p, cx);
        if let Some(button) = under.filter(|it| it.speaker) {
            self.gesture = self.document.update(cx, |w, cx| {
                let session = w.session_mut();
                match session.audition_take(button.clip, button.take, None, true) {
                    Ok(()) => Some(Gesture::Listen(button.clip)),
                    Err(error) => {
                        w.complain(error, cx);
                        None
                    }
                }
            });
            return;
        }
        let w = self.document.read(cx);
        self.before_drag = w.selection().clone();
        let under_track = self.track_under(p, cx);
        let track = under_track.or(w.selection().track);
        self.globals.selected = Selected::Nothing;
        if self.press_curve(event, cx) || self.press_takes(event, under, cx) {
            return;
        }
        let w = self.document.read(cx);
        if event.click_count == 2
            && let Some(main) = self.track_under(p, cx)
            && w.session().closed(main, false)
        {
            self.document
                .update(cx, |w, cx| w.toggle_stack(main, false, false, cx));
            return;
        }
        if let Some((main, block)) = self.block_under(p, cx) {
            if self.tool == Tool::Gain {
                return self.press_gain(event, main, &block.clips, false, cx);
            }
            if self.tool == Tool::Scissors {
                self.select(Some(main), w.with_partners(block.clips), cx);
                self.split(self.snapped_tick_under(p, m, cx), cx);
                return;
            }
            self.start_region_drag(event, main, &block.clips, Part::Move, cx);
            return;
        }
        if let Some(c) = self.clip_under(p, cx) {
            let id = c.id;
            if self.tool == Tool::Gain {
                return self.press_gain(event, c.track, &[id], c.kind == TrackKind::Audio, cx);
            }
            if self.tool == Tool::Scissors {
                let at = self.snapped_tick_under(p, m, cx);
                self.select(track, w.with_partners([id]), cx);
                self.split(at, cx);
                return;
            }
            if event.click_count == 2 {
                let has_takes = c.chosen.is_some();
                self.select(track, w.with_partners([id]), cx);
                let height = self.viewport.track_height();
                if self.y_in_row(p) < clip_title_bottom(height) {
                    self.rename_regions(window, cx);
                } else if has_takes {
                    self.show_takes(&[id], !self.shows_takes(id), cx);
                } else {
                    cx.emit(OpenEditor(id));
                }
                return;
            }
            let part = self.part(c, p, m, cx);
            self.start_region_drag(event, c.track, &[id], part, cx);
        } else if (event.click_count == 2 || self.tool == Tool::Pencil)
            && let Some(id) = self.track_under(p, cx)
            && let Some(kind) = w.project().track(id).map(|t| t.kind)
            && kind != TrackKind::Audio
        {
            if !kind.has_clips() {
                return self
                    .document
                    .update(cx, |w, cx| w.complain(NO_REGIONS.look_up(), cx));
            }
            let start = self.snapped_tick_under(p, m, cx);
            self.add_region(id, start, cx);
        } else {
            let extend = widgets::adds_to_selection(m);
            if !extend {
                self.select(track, vec![], cx);
            }
            let y = f32::from(self.lane_position(p).y);
            let row = self.row_at(y).unwrap_or(0);
            let y = y - self.y_of_row(row);
            let height = self.viewport.track_height();
            let below = self.lanes_below(row);
            let offset = if y >= height && below > 0. {
                BandOffset::Lanes((y - height) / below)
            } else {
                BandOffset::Track(y / height)
            };
            self.gesture = Some(Gesture::Band(Band {
                pressed: p,
                tick: self.tick_under(p),
                track: under_track,
                row,
                offset,
                now: p,
                extend,
                seeks_on_click: m.shift,
                view: self.viewport,
                last_corner: None,
            }));
        }
    }

    pub(super) fn select_for_drag(
        &mut self,
        track: TrackId,
        clicked: &[ClipId],
        m: Modifiers,
        cx: &mut Context<Self>,
    ) -> bool {
        let w = self.document.read(cx);
        let selected = clicked.iter().all(|&id| w.is_selected(id));
        let extend = widgets::adds_to_selection(m);
        let ids = if selected {
            w.selection().regions.clone()
        } else {
            let mut ids = w.with_partners(clicked.iter().copied());
            if extend && !m.alt {
                ids.splice(0..0, w.selection().regions.iter().copied());
            }
            ids
        };
        self.select(Some(track), ids, cx);
        selected && extend
    }

    fn start_region_drag(
        &mut self,
        event: &MouseDownEvent,
        track: TrackId,
        clicked: &[ClipId],
        part: Part,
        cx: &mut Context<Self>,
    ) {
        let w = self.document.read(cx);
        let overview = w.session().closed(track, false).then_some(track);
        let toggle = self.select_for_drag(track, clicked, event.modifiers, cx);
        self.held = self.document.read(cx).selection().regions.clone();
        self.gesture = Some(Gesture::Region(RegionDrag {
            id: clicked[0],
            pressed: event.position,
            pressed_tick: self.tick_under(event.position),
            now: event.position,
            part,
            toggle,
            overview,
            copy: false,
            alias: false,
            stretch: None,
            other_regions_end: None,
            was_aside: false,
            modifiers: event.modifiers,
            view: self.viewport,
        }));
    }

    /// An empty one for notes, one bar long.
    pub fn add_region(&mut self, track: TrackId, start: Ticks, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            let length = w.project().bars().at(start).signature.bar_length();
            if let Some(clip) = w.edit(cx, |e| e.add_midi_clip(track, start, length, "")) {
                w.select(Some(track), vec![clip], cx);
            }
        });
    }

    /// Where it is on the screen now, also outside of the lanes.
    fn corner_of(&self, band: Band, tracks: &[&Track]) -> (Pt, Option<TrackId>) {
        let row = band
            .track
            .and_then(|id| tracks.iter().position(|t| t.id == id))
            .unwrap_or(band.row);
        let height = self.viewport.track_height();
        let offset = match band.offset {
            BandOffset::Track(fraction) => fraction * height,
            BandOffset::Lanes(fraction) => height + fraction * self.lanes_below(row),
        };
        let y = self.y_of_row(row) + offset;
        let at = self.areas.lanes.origin + point(px(self.viewport.x_of(band.tick)), px(y));
        (at, tracks.get(row).map(|t| t.id))
    }

    /// Nothing for a click.
    pub(super) fn band_bounds(&self, band: Band, tracks: &[&Track]) -> Option<Bounds<Pixels>> {
        band.last_corner
            .map(|_| widgets::area_between(self.corner_of(band, tracks).0, band.now))
    }

    pub fn move_band(&mut self, mut band: Band, now: Pt, cx: &mut Context<Self>) -> Band {
        if band.last_corner.is_none() && !passed_threshold(band.pressed, now) {
            return band;
        }
        band.now = now;
        band.view = self.viewport;
        // Only the pointer stays in the lanes. The corner can have left them, and what it has
        // caught with it.
        let lanes = self.areas.lanes;
        let now = now.clamp(&lanes.origin, &lanes.bottom_right());
        let w = self.document.read(cx);
        let tracks = w.session().visible_tracks(false);
        let (corner, track) = self.corner_of(band, &tracks);
        band.last_corner = Some((corner, track));
        let (tick, under) = (band.tick, self.tick_under(now));
        let from = tick.min(under).floor() as Ticks;
        let to = tick.max(under).ceil() as Ticks;
        let (top, bottom) = (corner.y.min(now.y), corner.y.max(now.y));
        let mut ids = vec![];
        for (row, t) in tracks.iter().enumerate() {
            let lane = self.lane_bounds(row);
            if lane.top() < bottom && lane.bottom() > top {
                if w.session().closed(t.id, false) {
                    ids.extend(
                        w.overview(t.id)
                            .blocks
                            .iter()
                            .filter(|b| b.start < to && b.end > from)
                            .flat_map(|b| b.clips.iter().copied()),
                    );
                } else {
                    ids.extend(w.between(t.id, from, to).map(|c| c.id));
                }
            }
        }
        let track = track.or_else(|| {
            ids.first()
                .and_then(|id| w.project().clip(*id))
                .map(|c| w.session().visible_parent(c.track, false))
        });
        let mut ids = w.with_partners(ids);
        if band.extend {
            ids.splice(0..0, self.before_drag.regions.iter().copied());
        }
        self.select(track, ids, cx);
        band
    }

    pub fn release_band(&mut self, band: Band, cx: &mut Context<Self>) {
        if let Some(last_corner) = band.last_corner {
            let changed = band.view != self.viewport || {
                let tracks = self.document.read(cx).session().visible_tracks(false);
                self.corner_of(band, &tracks) != last_corner
            };
            if changed {
                self.move_band(band, band.now, cx);
            }
        } else if band.seeks_on_click {
            self.seek(
                self.snapped_tick_under(band.pressed, Modifiers::default(), cx),
                cx,
            );
        }
    }

    pub(super) fn region_sample(
        &self,
        drag: RegionDrag,
        cx: &Context<Self>,
    ) -> Option<crate::effect_panel::SamplePreview> {
        if drag.part != Part::Move || !passed_threshold(drag.pressed, drag.now) {
            return None;
        }
        let moss_project_session::SampleTarget::Slot(slot) = self.sample_target(drag.now, cx)?
        else {
            return None;
        };
        let w = self.document.read(cx);
        let project = w.project();
        let c = project.clip(drag.id)?;
        if c.muted || drag.horizontal_only(&self.held, w) {
            return None;
        }
        let mut view = crate::effect_panel::SamplePreview::new(slot, c.name.clone());
        view.seconds = Some(
            project.tempo().frames_between(c.start, c.end()) / moss_project_model::SAMPLE_RATE,
        );
        view.columns = sample_columns(project, c, 878, |file| w.peaks(file))?.into();
        Some(view)
    }

    pub fn move_region(
        &mut self,
        mut drag: RegionDrag,
        position: Pt,
        modifiers: Modifiers,
        cx: &Context<Self>,
    ) -> RegionDrag {
        if self.preview.is_empty() && !passed_threshold(drag.pressed, position) {
            return drag;
        }
        drag.view = self.viewport;
        let w = self.document.read(cx);
        let project = w.project();
        let Some(anchor) = project.clip(drag.target()) else {
            return drag;
        };
        drag.now = position;
        drag.modifiers = modifiers;
        if matches!(drag.part, Part::Pitch(_)) {
            return drag;
        }
        drag.copy = drag.part == Part::Move && modifiers.alt;
        drag.alias = drag.copy && modifiers.shift;
        let at = match drag.part {
            Part::Left | Part::Move => anchor.start,
            Part::Loop => anchor.repeats_until,
            _ => anchor.end(),
        };
        let under = self.tick_under(drag.now);
        let way = under - drag.pressed_tick;
        let pixels = (way / self.viewport.ticks_per_px()) as f32;
        let is_aside = (self.grid).goes_aside(pixels, modifiers, &mut drag.was_aside);
        let snapped = match drag.part {
            Part::Loop => self.loop_end(anchor, under, modifiers, cx),
            Part::Fade { .. } => self.snapped(under, modifiers, cx),
            _ if !is_aside => at,
            _ => self.snapped(at as f64 + way, modifiers, cx),
        };
        let mut delta = snapped - at;
        drag.stretch = None;
        if modifiers.alt && matches!(drag.part, Part::Left | Part::Right) {
            let left = drag.part == Part::Left;
            let mut ratio = if left {
                (anchor.end() - snapped) as f64 / anchor.length as f64
            } else {
                anchor.stretch_ratio_to(snapped)
            };
            if left && clips(&self.held, project).any(|c| c.kind == TrackKind::Audio) {
                self.preview.clear();
                return drag;
            }
            for c in clips(&self.held, project) {
                ratio = c.limit_stretch_ratio(ratio);
                if left {
                    ratio = ratio.min(c.end() as f64 / c.length as f64);
                }
            }
            drag.stretch = Some(ratio.max(1. / anchor.length as f64));
        }
        let tracks = self.document.read(cx).session().visible_tracks(false);
        let index = |id| tracks.iter().position(|t| t.id == id);
        let mut rows = 0;
        if drag.part == Part::Move {
            if !drag.horizontal_only(&self.held, w)
                && let Some(row) = self.row_at((drag.now.y - self.areas.lanes.top()).into())
                && let Some(home) = index(anchor.track)
            {
                rows = row as isize - home as isize;
            }
            for c in clips(&self.held, project) {
                delta = delta.clamp(-c.start, MAX_TIME - c.repeats_until);
                let new = index(c.track)
                    .and_then(|i| i.checked_add_signed(rows))
                    .and_then(|i| tracks.get(i));
                if new.is_none_or(|t| t.kind != c.kind) {
                    rows = 0;
                }
            }
        }
        let mut preview = Vec::with_capacity(self.held.len());
        let extra = (!self.held.contains(&anchor.id)).then_some(anchor);
        for c in clips(&self.held, project).chain(extra) {
            let takes_part = match drag.part {
                Part::Curve { .. } | Part::Fade { .. } => false,
                // One that loops to another time keeps doing so.
                Part::Loop => c.looped == Loop::Off || c.repeats_until == anchor.repeats_until,
                _ => true,
            };
            if !takes_part && c.id != anchor.id {
                continue;
            }
            let mut shown = c.clone();
            match drag.part {
                Part::Pitch(_) => return drag,
                Part::Loop | Part::Fade { .. } if !is_aside => (),
                Part::Move => {
                    if let Some(i) = index(c.track).and_then(|i| i.checked_add_signed(rows)) {
                        shown.track = tracks[i].id;
                    }
                    shown.start += delta;
                    shown.repeats_until += delta;
                    // In another tempo, audio that does not follow it has another length.
                    let length = shown.length_at(shown.start, 1.);
                    if !shown.follow_tempo && length != shown.length {
                        shown.length = length.max(1);
                        shown.repeats_until = match shown.looped {
                            Loop::Off => shown.end(),
                            _ => shown.repeats_until.max(shown.end()),
                        };
                    }
                }
                Part::Left | Part::Right => {
                    if let Some(ratio) = drag.stretch {
                        shown.length = c.length_at(c.start, ratio);
                        if drag.part == Part::Left {
                            shown.start = c.end() - shown.length;
                        }
                        if c.kind == TrackKind::Audio {
                            shown.stretch *= ratio;
                        }
                    } else {
                        trim(&mut shown, project, delta, drag.part == Part::Left);
                    }
                    shown.repeats_until = shown.end_with_fixed_loop();
                }
                Part::Loop => {
                    // It stops at the next region, and does not play over it.
                    let next = project.next_start(c);
                    let until = next.map_or(snapped, |next| snapped.min(next));
                    shown.repeats_until = until.max(c.end());
                    shown.looped = if until > c.end() {
                        Loop::Until(until)
                    } else {
                        Loop::Off
                    };
                }
                Part::Curve {
                    incoming, falling, ..
                } => {
                    let value = if incoming {
                        &mut shown.fade_in_curve
                    } else {
                        &mut shown.fade_out_curve
                    };
                    let dy = f32::from(drag.pressed.y - drag.now.y);
                    let dy = if falling { -dy } else { dy };
                    *value = (f32::from(*value) + dy * 2.).round().clamp(-99., 99.) as i8;
                }
                Part::Fade {
                    incoming,
                    crosses_into,
                    ..
                } => {
                    let ms = |a, b| {
                        project.tempo().frames_between(a, b) * 1000.
                            / moss_project_model::SAMPLE_RATE
                    };
                    let tick = snapped.clamp(c.start, c.end());
                    if let Some(incoming) = crosses_into {
                        let edge = c.repeats_until;
                        let half = if drag.id == incoming {
                            ms(edge, snapped.max(edge))
                        } else {
                            ms(snapped.min(edge), edge)
                        };
                        shown.fade_out_ms = (2. * half).min(moss_project_model::MAX_FADE_MS);
                    } else if incoming {
                        shown.fade_in_ms = ms(c.start, tick);
                    } else {
                        shown.fade_out_ms = ms(tick, c.end());
                    }
                }
            }
            preview.push(shown);
        }
        self.preview = Preview::new(preview);
        if matches!(drag.part, Part::Left | Part::Right) {
            self.preview
                .resize_open_loops(project, &mut drag.other_regions_end);
        }
        drag
    }

    /// Works the drag of a region out again, when something else than the mouse has moved.
    pub(super) fn follow_pointer(&mut self, cx: &Context<Self>) {
        if let Some(Gesture::Region(drag)) = self.gesture {
            let drag = self.move_region(drag, drag.now, drag.modifiers, cx);
            self.gesture = Some(Gesture::Region(drag));
        }
    }

    pub fn sample_target(&self, p: Pt, cx: &App) -> Option<moss_project_session::SampleTarget> {
        use moss_project_session::SampleTarget;
        if let Some(slot) = self.panels.as_ref().and_then(|v| v.read(cx).sampler_at(p)) {
            return Some(SampleTarget::Slot(slot));
        }
        // Keep the empty lanes available for regular audio imports.
        if !self.areas.headers.contains(&p) {
            return None;
        }
        match self.track_under(p, cx) {
            None => Some(SampleTarget::New),
            Some(t) if self.document.read(cx).project().track(t)?.kind == TrackKind::Instrument => {
                Some(SampleTarget::Track(t))
            }
            _ => None,
        }
    }

    pub fn release_region(&mut self, drag: RegionDrag, cx: &mut Context<Self>) {
        let preview = std::mem::take(&mut self.preview);
        if let Part::Pitch(n) = drag.part {
            let delta = drag.pitch_offset(drag.id, n);
            if delta != 0 {
                self.document.update(cx, |w, cx| {
                    w.edit(cx, |e| e.shift_pitch(drag.id, &[n], delta));
                });
            }
            return;
        }
        let w = self.document.read(cx);
        let horizontal = drag.horizontal_only(&self.held, w);
        if !horizontal
            && drag.part == Part::Move
            && passed_threshold(drag.pressed, drag.now)
            && w.project()
                .clip(drag.id)
                .is_some_and(|c| c.kind == TrackKind::Audio)
            && let Some(target) = self.sample_target(drag.now, cx)
        {
            self.document.update(cx, |w, cx| {
                w.change(cx, |s| s.add_zone_from_region(target, drag.id));
            });
            return;
        }
        // Dropping on a bus must not move the region along its original track.
        if !horizontal
            && drag.part == Part::Move
            && !preview.is_empty()
            && let Some(id) = self.track_under(drag.now, cx)
            && w.project().track(id).is_some_and(|t| !t.kind.has_clips())
        {
            return self
                .document
                .update(cx, |w, cx| w.complain(NO_REGIONS.look_up(), cx));
        }
        if drag.part == Part::Move && !preview.is_empty() {
            let has_moved = |c: &Clip| {
                let old = w.project().clip(c.id);
                old.is_some_and(|old| (old.track, old.start) != (c.track, c.start))
            };
            // To drop a region cuts what lies there. A copy is new, also in the same place.
            if !drag.copy && !preview.iter().any(has_moved) {
                return;
            }
            let Some(anchor) = preview.get(drag.target()) else {
                return;
            };
            let targets = preview
                .iter()
                .map(|c| ClipTarget {
                    clip: c.id,
                    start: c.start,
                    track: c.track,
                })
                .collect();
            return self.place(
                Placement::Regions {
                    track: anchor.track,
                    targets,
                    copy: drag.copy,
                    alias: drag.alias,
                    mode: self.drag_mode,
                },
                cx,
            );
        }
        self.document.update(cx, |w, cx| {
            let Some(c) = w.project().clip(drag.id) else {
                return;
            };
            let track = c.track;
            if preview.is_empty() {
                let clicked = if let Some(main) = drag.overview {
                    let blocks = &w.overview(main).blocks;
                    let Some(block) = blocks.iter().find(|b| b.clips.contains(&drag.id)) else {
                        return;
                    };
                    block.clips.clone()
                } else {
                    vec![drag.id]
                };
                if !clicked
                    .iter()
                    .all(|id| self.before_drag.regions.contains(id))
                {
                    // Pressing an unselected region already added or selected it.
                    return;
                }
                let mut ids = w.with_partners(clicked);
                if drag.toggle {
                    let mut rest = w.selection().regions.clone();
                    rest.retain(|id| !ids.contains(id));
                    ids = rest;
                }
                w.select(Some(w.session().visible_parent(track, false)), ids, cx);
                return;
            }
            let Some(anchor) = preview.get(drag.target()) else {
                return;
            };
            match drag.part {
                Part::Pitch(_) | Part::Move => (),
                Part::Left | Part::Right => {
                    let left = drag.part == Part::Left;
                    if let Some(ratio) = drag.stretch {
                        let ids = preview.iter().map(|c| c.id).collect::<Vec<_>>();
                        w.edit(cx, |e| e.stretch_from_edge(&ids, ratio, left));
                        return;
                    }
                    let edges: Vec<_> = preview
                        .iter()
                        .map(|c| (c.id, if left { c.start } else { c.end() }))
                        .collect();
                    w.edit(cx, |e| {
                        if left {
                            e.trim_left(&edges)
                        } else {
                            e.trim_right(&edges)
                        }
                    });
                }
                Part::Loop => {
                    let label = match anchor.looped {
                        Loop::Off => n!("Turn Off Loop"),
                        _ => n!("Loop Region"),
                    };
                    let changed = preview.iter().filter(|c| {
                        (w.project().clip(c.id)).is_some_and(|old| old.looped != c.looped)
                    });
                    let changed: Vec<_> = changed.map(|c| (c.id, c.looped)).collect();
                    if !changed.is_empty() {
                        w.edit(cx, |e| e.loop_each(label.0, &changed));
                    }
                }
                Part::Curve { incoming, .. } => {
                    let curve = if incoming {
                        anchor.fade_in_curve
                    } else {
                        anchor.fade_out_curve
                    };
                    w.edit(cx, |e| e.set_fade_curve(&[anchor.id], incoming, curve));
                }
                Part::Fade { incoming, .. } => {
                    let length = if incoming {
                        anchor.fade_in_ms
                    } else {
                        anchor.fade_out_ms
                    };
                    let before = w.project().clip(anchor.id).map(|c| match incoming {
                        true => c.fade_in_ms,
                        false => c.fade_out_ms,
                    });
                    if before != Some(length) && drag.crossfade_is_current(w) {
                        w.edit(cx, |e| e.set_fade_length(&[anchor.id], incoming, length));
                    }
                }
            }
        });
    }
}

fn trim(c: &mut Clip, project: &Project, delta: Ticks, left: bool) {
    // Its picture could jump: a copied pass of a loop keeps the length that it had in another
    // tempo, and the way to the source and back gives the one of here.
    if delta == 0 {
        return;
    }
    let Some((first, last)) = project.limits(c) else {
        return;
    };
    let min = TICKS_PER_SHOWN_TICK;
    let end = c.end();
    if c.reversed {
        if left {
            let cut = c
                .to_source((c.start + delta).max(0))
                .max(c.source_start + min)
                .min(last);
            c.start = c.edge_at(cut).max(0);
            c.source_end = cut;
            c.length = (end - c.start).max(1);
        } else {
            let cut = c.to_source(end + delta).min(c.source_end - min).max(first);
            c.length = (c.edge_at(cut) - c.start).max(1);
            c.source_start = cut;
        }
    } else if left {
        let first = if c.kind == TrackKind::Audio {
            first
        } else {
            -MAX_TIME
        };
        let start = c
            .to_source((c.start + delta).max(0))
            .min(c.source_end - min)
            .max(first);
        c.start = c.to_timeline(start).max(0);
        c.source_start = start;
        c.length = (end - c.start).max(1);
    } else {
        let last = if c.kind == TrackKind::Audio {
            last
        } else {
            MAX_TIME
        };
        let end = c
            .to_source((end + delta).min(MAX_TIME))
            .max(c.source_start + min)
            .min(last);
        c.length = (c.to_timeline(end) - c.start).max(1);
        c.source_end = end;
    }
}

/// The lowest and the highest sample in each of `count` parts of a region. `None` if one of
/// its files has no peaks.
pub fn sample_columns(
    project: &Project,
    clip: &Clip,
    count: usize,
    mut peaks: impl FnMut(FileHash) -> Option<Arc<Peaks>>,
) -> Option<Vec<(f32, f32)>> {
    let mut columns = vec![None::<(f32, f32)>; count];
    let width = clip.length as f64 / columns.len() as f64;
    let flex = project.track(clip.track)?.flex;
    for section in project.sections(clip) {
        let piece = super::takes::piece(clip, &section);
        let recording = project.recording(piece.source)?;
        let peaks = peaks(recording.file)?;
        let map = flex.map(|_| project.flex(piece.source));
        let wave =
            super::waveform::Waveform::recording(&peaks, recording, &piece, map.as_ref(), width);
        let offset = (piece.start - clip.start) as f64;
        let first = (offset / width).floor() as usize;
        let end = ((offset + piece.length as f64) / width).ceil() as usize;
        for (i, column) in columns.iter_mut().enumerate().take(end).skip(first) {
            let from = i as f64 * width - offset;
            let to = (from + width).min(piece.length as f64);
            let (low, high) = wave.column(from.max(0.)..to);
            *column = Some(match *column {
                Some((a, b)) => (a.min(low), b.max(high)),
                None => (low, high),
            });
        }
    }
    let gain = gain_of(clip.gain_db);
    let scale = |sample: f32| (sample * gain).clamp(-1., 1.);
    let columns = columns.into_iter().map(|column| {
        let (low, high) = column.unwrap_or_default();
        (scale(low), scale(high))
    });
    Some(columns.collect())
}

#[test]
fn a_dragged_region_is_looked_up_and_not_searched() {
    let project = moss_project_model::demo::project(200, 7);
    let clips: Vec<_> = project.clips().cloned().collect();
    let mut preview = Preview::new(clips.clone());
    for clip in &clips {
        assert_eq!(preview.get(clip.id).unwrap().id, clip.id);
        let is_there = |c: &&Clip| {
            c.track == clip.track && c.start <= clip.start && clip.start < c.repeats_until
        };
        let mut expected: Vec<_> = clips.iter().filter(is_there).map(|c| c.id).collect();
        let mut found: Vec<_> = preview.at(clip.track, clip.start).map(|c| c.id).collect();
        expected.sort_unstable();
        found.sort_unstable();
        assert_eq!(found, expected);
    }
    // Without what they look it up in, they find nothing.
    preview.by_track.clear();
    assert!(
        clips
            .iter()
            .all(|c| preview.at(c.track, c.start).next().is_none())
    );
    preview.by_id.clear();
    assert!(clips.iter().all(|c| preview.get(c.id).is_none()));
}

#[test]
fn sampler_preview_follows_the_comp_and_leaves_gaps_silent() {
    use moss_project_model::{Bpm, NewTake, NewTakes, Stroke, demo};
    let mut editor = demo::editor(0, 7);
    let length = moss_project_model::TICKS_PER_QUARTER;
    let takes = NewTakes {
        file: FileHash([1; 32]),
        bpm: Bpm::default(),
        frames: 48000,
        takes: [0., 24000.]
            .map(|frame| NewTake {
                start: 0,
                end: length,
                frame,
            })
            .to_vec(),
    };
    let id = editor
        .record_takes(TrackId::from_raw(2), &takes, "Voice")
        .unwrap()[0];
    let project = editor.project();
    let first = project.takes_of(project.clip(id).unwrap()).unwrap().takes[0].id;
    editor
        .comp(
            id,
            &[
                Stroke {
                    start: length / 5,
                    end: 2 * length / 5,
                    take: Some(first),
                },
                Stroke {
                    start: 2 * length / 5,
                    end: 3 * length / 5,
                    take: None,
                },
            ],
        )
        .unwrap();
    let mut peaks = moss_media_files::Peaks::new();
    for level in [0.25, 0.75] {
        peaks.append(&vec![level; 48000]).unwrap();
    }
    let peaks = std::sync::Arc::new(peaks);
    let project = editor.project();
    let columns = sample_columns(project, project.clip(id).unwrap(), 878, |_| {
        Some(peaks.clone())
    })
    .unwrap();
    assert_eq!(columns[175], (columns[200].0, columns[100].1));
    assert_eq!(columns[200], peaks.range(0, 1000..2000));
    assert_eq!(columns[351], columns[200]);
    assert_eq!(columns[440], (0., 0.));
    assert_eq!(columns[526], columns[800]);
    assert_eq!(columns[800], peaks.range(0, 40000..41000));

    editor.set_clip_gain(&[id], 6.0206).unwrap();
    let project = editor.project();
    let louder = sample_columns(project, project.clip(id).unwrap(), 878, |_| {
        Some(peaks.clone())
    })
    .unwrap();
    assert_eq!(louder[200].1, columns[200].1 * 2.);
    assert_eq!(louder[440], (0., 0.));
    assert_eq!(louder[800], (1., 1.));
}

#[test]
fn reversed_sampler_preview_draws_the_last_frames_first() {
    let mut editor = moss_project_model::demo::editor(2, 7);
    let clip = editor
        .project()
        .clips()
        .find(|c| c.kind == TrackKind::Audio)
        .unwrap();
    let id = clip.id;
    let frames = editor.project().recording(clip.source).unwrap().frames as usize;
    let mut peaks = moss_media_files::Peaks::new();
    for level in [0.25, 0.75] {
        peaks.append(&vec![level; frames]).unwrap();
    }
    let peaks = std::sync::Arc::new(peaks);
    editor.set_region_reverse(&[id], true).unwrap();
    let project = editor.project();
    let columns = sample_columns(project, project.clip(id).unwrap(), 878, |_| {
        Some(peaks.clone())
    })
    .unwrap();
    assert_eq!(columns[100], peaks.range(0, frames - 2000..frames - 1000));
    assert_eq!(columns[800], peaks.range(0, 1000..2000));
}
