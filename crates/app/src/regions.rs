//! Region selection and gestures. Only the preview moves until mouse-up.

use crate::globals::Selected;
use crate::region_clipboard::Clipboard;
use crate::timeline::{Gesture, OpenEditor, Timeline, Tool, passed_threshold};
use crate::timeline_paint::clip_title_bottom;
use crate::workspace::Workspace;
use gpui::{
    App, Bounds, Context, CursorStyle, Modifiers, MouseDownEvent, MouseMoveEvent, Pixels, Point,
    Window, point,
};
use moss_model::{
    Clip, ClipId, ClipTarget, EditError, Editor, Loop, MAX_TIME, Project, TICKS_PER_SHOWN_TICK,
    Ticks, TrackId, TrackKind,
};

type Pt = Point<Pixels>;

const NO_REGIONS: &str =
    "This channel cannot hold regions. Choose an audio or software instrument track.";

#[derive(Clone, Copy, Debug)]
pub struct Band {
    pressed: Pt,
    now: Pt,
    extend: bool,
}

impl Band {
    pub fn bounds(self) -> Bounds<Pixels> {
        let (a, b) = (self.pressed, self.now);
        Bounds::from_corners(
            point(a.x.min(b.x), a.y.min(b.y)),
            point(a.x.max(b.x), a.y.max(b.y)),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Move,
    Left,
    Right,
    Loop,
    FadeIn,
    FadeOut,
}

#[derive(Clone, Copy, Debug)]
pub struct RegionDrag {
    pub id: ClipId,
    pressed: Pt,
    pub now: Pt,
    part: Part,
    toggle: bool,
    pub copy: bool,
    pub alias: bool,
}

impl RegionDrag {
    pub fn cursor(self) -> CursorStyle {
        match self.part {
            Part::Move => CursorStyle::ClosedHand,
            Part::Loop => CursorStyle::PointingHand,
            _ => CursorStyle::ResizeLeftRight,
        }
    }

    pub fn label(self) -> &'static str {
        match self.part {
            Part::Move if self.alias => "Alias",
            Part::Move if self.copy => "Copy",
            Part::Move => "Move",
            Part::Left | Part::Right => "Trim",
            Part::Loop => "Loop",
            Part::FadeIn => "Fade In",
            Part::FadeOut => "Fade Out",
        }
    }
}

impl Timeline {
    pub fn select(&mut self, track: Option<TrackId>, ids: Vec<ClipId>, cx: &mut Context<Self>) {
        self.globals.selected = Selected::Nothing;
        self.document.update(cx, |w, cx| w.select(track, ids, cx));
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        self.select(
            w.selection().track,
            w.project().clips().map(|c| c.id).collect(),
            cx,
        );
    }

    pub fn neighbor(&mut self, next: bool, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let Some(track) = w.selection().track else {
            return;
        };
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
            self.viewport.follow(c.start as f64, extent);
            self.select(Some(track), vec![c.id], cx);
        }
    }

    pub fn selection_range(&self, cx: &Context<Self>) -> Option<(Ticks, Ticks)> {
        let mut clips = self.document.read(cx).selected_regions();
        let first = clips.next()?;
        Some(clips.fold((first.start, first.repeats_until), |(a, b), c| {
            (a.min(c.start), b.max(c.repeats_until))
        }))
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

    pub fn join(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            let ids = w.selection().regions.clone();
            if let Some(id) = w.edit(cx, |e| e.join_clips(&ids)) {
                w.select(w.project().clip(id).map(|c| c.track), vec![id], cx);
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
        self.document.update(cx, |w, cx| {
            let targets: Vec<_> = w
                .selected_regions()
                .map(|c| ClipTarget {
                    clip: c.id,
                    track: c.track,
                    start: c.start + delta,
                })
                .collect();
            if let Some(first) = targets.first() {
                place(w, &targets, first.track, copy, false, cx);
            }
        });
    }

    pub fn copy(&mut self, cut: bool, cx: &mut Context<Self>) {
        if self.copy_tempo(cx) || self.copy_points(cx) {
            if cut {
                self.delete_selected(cx);
            }
            return cx.notify();
        }
        let w = self.document.read(cx);
        if w.selection().regions.is_empty() {
            return;
        }
        self.clipboard = Clipboard::copy(w);
        self.automation.copied.clear();
        self.globals.copied.clear();
        cx.notify();
        if cut {
            self.delete_selected(cx);
        }
    }

    pub fn paste(&mut self, cx: &mut Context<Self>) {
        let at = self.playhead(cx);
        if !self.globals.copied.is_empty() {
            return self.paste_tempo(at, cx);
        }
        if !self.automation.copied.is_empty() {
            return self.paste_points(at, cx);
        }
        self.document.update(cx, |w, cx| {
            let Some(track) = w.selection().track else {
                return;
            };
            if w.project()
                .track(track)
                .is_some_and(|t| !t.kind.has_clips())
            {
                return w.complain(NO_REGIONS, cx);
            }
            if let Some(ids) = w.edit(cx, |e| self.clipboard.paste(e, track, at))
                && !ids.is_empty()
            {
                w.select(Some(track), ids, cx);
            }
        });
    }

    pub fn track_under(&self, p: Pt, cx: &App) -> Option<TrackId> {
        let row = self.row_at((p.y - self.areas.lanes.top()).into())?;
        Some(
            self.document
                .read(cx)
                .project()
                .tracks_in_order()
                .get(row)?
                .id,
        )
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

    fn part(&self, c: &Clip, p: Pt, m: Modifiers) -> Part {
        let tick = self.tick_under(p);
        let edge = (self.viewport.ticks_per_px() * 8.).min(c.length as f64 / 3.);
        let left = tick - (c.start as f64) < edge;
        let right = (c.end() as f64 - tick).abs() < edge;
        let y = self.y_in_row(p);
        if c.kind == TrackKind::Audio && m.control && m.shift {
            if left {
                return Part::FadeIn;
            }
            if right {
                return Part::FadeOut;
            }
        }
        let is_title = y < clip_title_bottom(self.viewport.track_height());
        if is_title && (right || c.repeats_until as f64 - tick < edge) {
            return Part::Loop;
        }
        if y > self.viewport.track_height() - 16. {
            if left {
                return Part::Left;
            }
            if right {
                return Part::Right;
            }
        }
        Part::Move
    }

    pub fn region_cursor(&self, p: Pt, cx: &Context<Self>) -> Option<CursorStyle> {
        let c = self.clip_under(p, cx)?;
        if self.tool == Tool::Scissors {
            return Some(CursorStyle::Crosshair);
        }
        Some(match self.part(c, p, Modifiers::default()) {
            Part::Loop => CursorStyle::PointingHand,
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
        let w = self.document.read(cx);
        self.before_drag = w.selection().clone();
        let track = self.track_under(p, cx).or(w.selection().track);
        self.globals.selected = Selected::Nothing;
        if self.press_curve(event, cx) || self.press_takes(event, cx) {
            return;
        }
        let w = self.document.read(cx);
        if let Some(c) = self.clip_under(p, cx) {
            let id = c.id;
            if self.tool == Tool::Scissors {
                let at = self.snapped_tick_under(p, m, cx);
                self.select(track, vec![id], cx);
                self.split(at, cx);
                return;
            }
            if event.click_count == 2 {
                let has_takes = c.chosen.is_some();
                self.select(track, vec![id], cx);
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
            let part = self.part(c, p, m);
            let selected = w.is_selected(id);
            let mut ids = w.selection().regions.clone();
            if !selected {
                if !m.shift || m.alt {
                    ids.clear();
                }
                ids.push(id);
            }
            self.select(track, ids, cx);
            self.gesture = Some(Gesture::Region(RegionDrag {
                id,
                pressed: p,
                now: p,
                part,
                toggle: selected && m.shift,
                copy: false,
                alias: false,
            }));
        } else if (event.click_count == 2 || self.tool == Tool::Pencil)
            && let Some(id) = self.track_under(p, cx)
            && let Some(kind) = w.project().track(id).map(|t| t.kind)
            && kind != TrackKind::Audio
        {
            if !kind.has_clips() {
                return self.document.update(cx, |w, cx| w.complain(NO_REGIONS, cx));
            }
            let start = self.snapped_tick_under(p, m, cx);
            self.add_region(id, start, cx);
        } else {
            if !m.shift {
                self.select(track, vec![], cx);
            }
            self.gesture = Some(Gesture::Band(Band {
                pressed: p,
                now: p,
                extend: m.shift,
            }));
        }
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

    pub fn move_band(&mut self, mut band: Band, now: Pt, cx: &mut Context<Self>) -> Band {
        if !passed_threshold(band.pressed, now) && band.now == band.pressed {
            return band;
        }
        band.now = now;
        let area = band.bounds().intersect(&self.areas.lanes);
        let mut ids = if band.extend {
            self.before_drag.regions.clone()
        } else {
            vec![]
        };
        let w = self.document.read(cx);
        let from = self.tick_under(area.origin).floor() as Ticks;
        let to = self.tick_under(area.bottom_right()).ceil() as Ticks;
        for (row, t) in w.project().tracks_in_order().iter().enumerate() {
            let lane = self.lane_bounds(row);
            if lane.top() < area.bottom() && lane.bottom() > area.top() {
                ids.extend(w.between(t.id, from, to).map(|c| c.id));
            }
        }
        let track = self.track_under(band.pressed, cx).or_else(|| {
            ids.first()
                .and_then(|id| w.project().clip(*id))
                .map(|c| c.track)
        });
        self.select(track, ids, cx);
        band
    }

    pub fn release_band(&mut self, band: Band, cx: &mut Context<Self>) {
        if band.extend && band.pressed == band.now {
            self.seek(
                self.snapped_tick_under(band.pressed, Modifiers::default(), cx),
                cx,
            );
        }
    }

    pub fn move_region(
        &mut self,
        mut drag: RegionDrag,
        event: &MouseMoveEvent,
        cx: &Context<Self>,
    ) -> RegionDrag {
        // Option on a lower corner means stretch. Until we can do that,
        // don't silently trim, even if Option was pressed during the drag.
        if event.modifiers.alt && matches!(drag.part, Part::Left | Part::Right) {
            self.preview.clear();
            return drag;
        }
        if self.preview.is_empty() && !passed_threshold(drag.pressed, event.position) {
            return drag;
        }
        let w = self.document.read(cx);
        let project = w.project();
        let Some(anchor) = project.clip(drag.id) else {
            return drag;
        };
        drag.now = event.position;
        drag.copy = drag.part == Part::Move && event.modifiers.alt;
        drag.alias = drag.copy && event.modifiers.shift;
        let at = match drag.part {
            Part::Left | Part::Move => anchor.start,
            Part::Loop => anchor.repeats_until,
            _ => anchor.end(),
        };
        let tick = if matches!(drag.part, Part::Loop | Part::FadeIn | Part::FadeOut) {
            self.tick_under(drag.now)
        } else {
            at as f64 + self.tick_under(drag.now) - self.tick_under(drag.pressed)
        };
        let snapped = self.snapped(tick, event.modifiers, cx);
        let mut delta = snapped - at;
        let tracks = project.tracks_in_order();
        let index = |id| tracks.iter().position(|t| t.id == id);
        let mut rows = 0;
        if drag.part == Part::Move {
            if let Some(row) = self.row_at((drag.now.y - self.areas.lanes.top()).into())
                && let Some(home) = index(anchor.track)
            {
                rows = row as isize - home as isize;
            }
            for c in w.selected_regions() {
                delta = delta.clamp(-c.start, MAX_TIME - c.repeats_until);
                let new = index(c.track)
                    .and_then(|i| i.checked_add_signed(rows))
                    .and_then(|i| tracks.get(i));
                if new.is_none_or(|t| t.kind != c.kind) {
                    rows = 0;
                }
            }
        }
        self.preview.clear();
        for c in w.selected_regions() {
            let mut shown = c.clone();
            match drag.part {
                Part::Move => {
                    if let Some(i) = index(c.track).and_then(|i| i.checked_add_signed(rows)) {
                        shown.track = tracks[i].id;
                    }
                    shown.start += delta;
                    shown.repeats_until += delta;
                    // In another tempo, audio that does not follow it has another length.
                    let length = shown.to_timeline(shown.source_end) - shown.start;
                    if !shown.follow_tempo && length != shown.length {
                        shown.length = length.max(1);
                        shown.repeats_until = match shown.looped {
                            Loop::Off => shown.end(),
                            _ => shown.repeats_until.max(shown.end()),
                        };
                    }
                }
                Part::Left | Part::Right => {
                    trim(&mut shown, project, delta, drag.part == Part::Left)
                }
                Part::Loop => {
                    if c.id != drag.id {
                        continue;
                    }
                    shown.repeats_until = snapped.max(c.end());
                    shown.looped = if snapped > c.end() {
                        Loop::Until(snapped)
                    } else {
                        Loop::Off
                    };
                }
                Part::FadeIn | Part::FadeOut => {
                    if c.id != drag.id {
                        continue;
                    }
                    let ms = |a, b| {
                        project.tempo().frames_between(a, b) * 1000. / moss_model::SAMPLE_RATE
                    };
                    let offset = (snapped - c.start).clamp(0, c.length);
                    if drag.part == Part::FadeIn {
                        shown.fade_in_ms = ms(c.start, c.start + offset);
                    } else {
                        shown.fade_out_ms = ms(c.start + offset, c.end());
                    }
                }
            }
            self.preview.push(shown);
        }
        drag
    }

    pub fn release_region(&mut self, drag: RegionDrag, cx: &mut Context<Self>) {
        let preview = std::mem::take(&mut self.preview);
        // Dropping on a bus must not move the region along its original track.
        if drag.part == Part::Move
            && !preview.is_empty()
            && let Some(id) = self.track_under(drag.now, cx)
            && self
                .document
                .read(cx)
                .project()
                .track(id)
                .is_some_and(|t| !t.kind.has_clips())
        {
            return self.document.update(cx, |w, cx| w.complain(NO_REGIONS, cx));
        }
        self.document.update(cx, |w, cx| {
            let Some(c) = w.project().clip(drag.id) else {
                return;
            };
            let track = c.track;
            if preview.is_empty() {
                let ids = if drag.toggle {
                    w.selection()
                        .regions
                        .iter()
                        .copied()
                        .filter(|id| *id != drag.id)
                        .collect()
                } else if self.before_drag.regions.contains(&drag.id)
                    || w.selection().regions.len() == 1
                {
                    vec![drag.id]
                } else {
                    return;
                };
                w.select(Some(track), ids, cx);
                return;
            }
            let Some(anchor) = preview.iter().find(|c| c.id == drag.id) else {
                return;
            };
            match drag.part {
                Part::Move => {
                    let targets: Vec<_> = preview
                        .iter()
                        .map(|c| ClipTarget {
                            clip: c.id,
                            start: c.start,
                            track: c.track,
                        })
                        .collect();
                    place(w, &targets, anchor.track, drag.copy, drag.alias, cx);
                }
                Part::Left | Part::Right => {
                    let left = drag.part == Part::Left;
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
                    w.edit(cx, |e| e.loop_clips(&[drag.id], anchor.looped));
                }
                Part::FadeIn | Part::FadeOut => {
                    w.edit(cx, |e| {
                        e.set_clip_fades(&[drag.id], anchor.fade_in_ms, anchor.fade_out_ms)
                    });
                }
            }
        });
    }
}

fn place(
    w: &mut Workspace,
    targets: &[ClipTarget],
    track: TrackId,
    copy: bool,
    alias: bool,
    cx: &mut Context<Workspace>,
) {
    let ids = w.edit(cx, |e| {
        if copy {
            e.copy_clips(targets, alias)
        } else {
            e.move_clips(targets)?;
            Ok(targets.iter().map(|t| t.clip).collect())
        }
    });
    if let Some(ids) = ids {
        w.select(Some(track), ids, cx);
    }
}

fn trim(c: &mut Clip, project: &Project, delta: Ticks, left: bool) {
    let Some((first, last)) = project.limits(c) else {
        return;
    };
    let min = TICKS_PER_SHOWN_TICK;
    let end = c.end();
    if left {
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
    c.repeats_until = if c.looped == Loop::Off {
        c.end()
    } else {
        c.repeats_until.max(c.end())
    };
}
