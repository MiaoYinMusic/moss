//! The sections of the song and its markers: input. Both are rows of boxes with a
//! name in them.

use std::collections::BTreeSet;
use std::ops::Range;

use gpui::{
    App, Bounds, Context, CursorStyle, EventEmitter, Modifiers, MouseDownEvent, MouseMoveEvent,
};
use gpui::{Pixels, Window, px};
use moss_project_model::{MAX_TIME, MarkerId, Project, SongSectionId, TICKS_PER_QUARTER, Ticks};

use super::{GlobalTrack, Pt, Selected};
use crate::menus::Popup;
use crate::project_window::track_dialogs::Dialog;
use crate::timeline::grid::{Grid, Snap};
use crate::timeline::ruler::Locators;
use crate::timeline::{Gesture, Timeline, Tool, passed_threshold};
use crate::widgets;

/// A new section has this many bars.
const NEW_BARS: i64 = 8;
/// So close to the end of a section, the pointer means its border.
const REACH: f32 = 5.0;

/// The names that sections have most of the time.
pub const USUAL_NAMES: [&str; 5] = ["Intro", "Verse", "Chorus", "Bridge", "Outro"];

/// The user wants to type a name for what is selected in these tracks.
pub struct RenameGlobal;

impl EventEmitter<RenameGlobal> for Timeline {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum BoxId {
    Marker(MarkerId),
    Section(SongSectionId),
}

/// A marker or a section, as it is drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct NameBox {
    pub id: BoxId,
    /// A marker reaches to the next one, and the last one to the end of all times.
    pub time: Range<Ticks>,
    pub name: String,
    pub colour: Option<u32>,
}

/// A drag in the arrangement track or in the marker track.
#[derive(Clone, Copy, Debug)]
pub struct BoxDrag {
    grabbed: BoxId,
    /// The end of the grabbed section, not all of it.
    is_border: bool,
    /// Shift was down on something that is selected. If it is not dragged, it is
    /// not selected anymore.
    deselects: bool,
    pressed: Pt,
    /// The view can move while the button is down.
    pressed_tick: f64,
    now: Pt,
    modifiers: Modifiers,
    has_moved: bool,
    moves_now: bool,
}

impl BoxDrag {
    pub fn cursor(&self) -> CursorStyle {
        match self.is_border {
            true => CursorStyle::ResizeLeftRight,
            false => CursorStyle::ClosedHand,
        }
    }

    /// Whether what it holds is still there.
    pub fn is_in(&self, project: &Project) -> bool {
        match self.grabbed {
            BoxId::Marker(id) => project.markers().iter().any(|it| it.id == id),
            BoxId::Section(id) => project.song_sections().iter().any(|it| it.id == id),
        }
    }
}

impl Timeline {
    /// From left to right, as they are in the project.
    fn boxes(&self, track: GlobalTrack, cx: &App) -> Vec<NameBox> {
        let project = self.document.read(cx).project();
        if track == GlobalTrack::Arrangement {
            let sections = project.song_sections().iter();
            return sections
                .map(|section| NameBox {
                    id: BoxId::Section(section.id),
                    time: section.start..section.start + section.length,
                    name: section.name.clone(),
                    colour: section.colour,
                })
                .collect();
        }
        let markers = project.markers().iter();
        let boxes = markers.map(|marker| NameBox {
            id: BoxId::Marker(marker.id),
            time: marker.tick..MAX_TIME,
            name: marker.name.clone(),
            colour: marker.colour,
        });
        one_after_another(boxes.collect())
    }

    pub fn box_bounds(&self, it: &NameBox, row: Bounds<Pixels>) -> Bounds<Pixels> {
        let [left, right] = [it.time.start, it.time.end]
            .map(|tick| row.left() + px(self.viewport.x_of(tick as f64)));
        Bounds::from_corners(
            gpui::point(left, row.top()),
            gpui::point(right, row.bottom()),
        )
    }

    fn box_under(&self, track: GlobalTrack, p: Pt, cx: &Context<Self>) -> Option<NameBox> {
        let tick = self.tick_under(p);
        let mut boxes = self.boxes(track, cx).into_iter();
        // Of two markers at one place, the one above.
        boxes.rfind(|it| (it.time.start as f64..it.time.end as f64).contains(&tick))
    }

    /// The section whose end is under the pointer.
    fn border_under(&self, p: Pt, cx: &Context<Self>) -> Option<NameBox> {
        let x = f32::from(p.x - self.areas.lanes.left());
        let far = |it: &NameBox| (self.viewport.x_of(it.time.end as f64) - x).abs();
        let sections = self.boxes(GlobalTrack::Arrangement, cx).into_iter();
        let nearest = sections.min_by(|a, b| far(a).total_cmp(&far(b)))?;
        (far(&nearest) <= REACH).then_some(nearest)
    }

    pub fn is_box_selected(&self, id: BoxId) -> bool {
        match (&self.globals.selected, id) {
            (Selected::Markers(ids), BoxId::Marker(id)) => ids.contains(&id),
            (Selected::Sections(ids), BoxId::Section(id)) => ids.contains(&id),
            _ => false,
        }
    }

    fn selected_boxes(&self, cx: &App) -> Vec<NameBox> {
        let track = match self.globals.selected {
            Selected::Markers(_) => GlobalTrack::Marker,
            Selected::Sections(_) => GlobalTrack::Arrangement,
            _ => return Vec::new(),
        };
        let mut boxes = self.boxes(track, cx);
        boxes.retain(|it| self.is_box_selected(it.id));
        boxes
    }

    /// From the first one that is selected in these tracks to the end of the last.
    pub fn selected_boxes_range(&self, cx: &Context<Self>) -> Option<(Ticks, Ticks)> {
        if let Selected::Chords(ids) = &self.globals.selected {
            let mut selected = self
                .document
                .read(cx)
                .project()
                .chords()
                .iter()
                .filter(|c| ids.contains(&c.id));
            let first = selected.next()?;
            return Some((first.start, selected.next_back().unwrap_or(first).end()));
        }
        let boxes = self.selected_boxes(cx);
        let first = boxes.first()?.time.start;
        let last = boxes.iter().max_by_key(|it| it.time.end)?;
        Some((first, self.end_of_box(last, cx)))
    }

    /// The last marker has no end, but a cycle needs one: that of the music, or
    /// behind all music that of the bar.
    fn end_of_box(&self, it: &NameBox, cx: &Context<Self>) -> Ticks {
        let Range { start, end } = it.time;
        if end < MAX_TIME {
            return end;
        }
        let project = self.document.read(cx).project();
        match project.end() > start {
            true => project.end(),
            false => (project.bars().at(start).end).max(start + TICKS_PER_QUARTER),
        }
    }

    fn select_box(&mut self, id: BoxId, extend: bool, cx: &mut Context<Self>) {
        fn with<T: Ord + Copy>(old: Option<&BTreeSet<T>>, id: T) -> BTreeSet<T> {
            let mut ids = old.cloned().unwrap_or_default();
            if !ids.remove(&id) {
                ids.insert(id);
            }
            ids
        }
        let old = extend.then_some(&self.globals.selected);
        let selected = match (id, old) {
            (BoxId::Marker(id), Some(Selected::Markers(old))) => {
                Selected::Markers(with(Some(old), id))
            }
            (BoxId::Marker(id), _) => Selected::Markers(with(None, id)),
            (BoxId::Section(id), Some(Selected::Sections(old))) => {
                Selected::Sections(with(Some(old), id))
            }
            (BoxId::Section(id), _) => Selected::Sections(with(None, id)),
        };
        self.select_global(selected, cx);
    }

    pub fn box_cursor(&self, track: GlobalTrack, p: Pt, cx: &Context<Self>) -> Option<CursorStyle> {
        if track == GlobalTrack::Arrangement && self.border_under(p, cx).is_some() {
            return Some(CursorStyle::ResizeLeftRight);
        }
        match self.tool {
            Tool::Pencil => Some(CursorStyle::Crosshair),
            _ => (self.box_under(track, p, cx)).map(|_| CursorStyle::PointingHand),
        }
    }

    pub fn press_box(
        &mut self,
        track: GlobalTrack,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        let (p, modifiers) = (event.position, event.modifiers);
        let is_double = event.click_count == 2;
        // The second click of two means what the first one has made.
        let creates = match self.tool {
            Tool::Pencil => event.click_count == 1,
            _ => is_double,
        };
        let border = match track {
            GlobalTrack::Arrangement => self.border_under(p, cx),
            _ => None,
        };
        let is_border = border.is_some();
        let under = border.or_else(|| self.box_under(track, p, cx));
        // Markers lie one behind the other, so a pencil can also divide one.
        let is_new = match track {
            GlobalTrack::Marker if self.tool == Tool::Pencil => creates,
            _ => creates && under.is_none(),
        };
        if is_new {
            return match track {
                GlobalTrack::Marker => self.add_marker(self.place_under(p, cx), "", cx),
                _ => self.add_section(cx),
            };
        }
        let Some(under) = under else {
            return self.select_global(Selected::Nothing, cx);
        };
        if is_double && !is_border {
            self.select_box(under.id, false, cx);
            return cx.emit(RenameGlobal);
        }
        let extends = widgets::adds_to_selection(modifiers) && !modifiers.alt;
        let deselects = extends && self.is_box_selected(under.id);
        if !self.is_box_selected(under.id) {
            self.select_box(under.id, extends, cx);
        }
        self.gesture = Some(Gesture::Box(BoxDrag {
            grabbed: under.id,
            is_border,
            deselects,
            pressed: p,
            pressed_tick: self.tick_under(p),
            now: p,
            modifiers,
            has_moved: false,
            moves_now: false,
        }));
    }

    pub fn move_box(&self, mut drag: BoxDrag, event: &MouseMoveEvent) -> BoxDrag {
        drag.moves_now = if drag.is_border || matches!(drag.grabbed, BoxId::Marker(_)) {
            let way = f32::from(event.position.x - drag.pressed.x);
            self.grid
                .goes_aside(way, event.modifiers, &mut drag.has_moved)
        } else {
            drag.has_moved |= passed_threshold(drag.pressed, event.position);
            drag.has_moved
        };
        drag.modifiers = event.modifiers;
        drag.now = event.position;
        drag
    }

    /// How far the selected markers go, if the button is released now.
    fn markers_later(&self, drag: &BoxDrag, cx: &Context<Self>) -> Ticks {
        let selected = self.selected_boxes(cx);
        let grabbed = selected.iter().find(|it| it.id == drag.grabbed);
        let (Some(grabbed), Some(first)) = (grabbed, selected.first()) else {
            return 0;
        };
        let (from, last) = (grabbed.time.start, selected.last().unwrap_or(first));
        let tick = from as f64 + self.tick_under(drag.now) - drag.pressed_tick;
        let later = self.snapped(tick, drag.modifiers, cx) - from;
        later.clamp(-first.time.start, MAX_TIME - last.time.start)
    }

    /// How long the grabbed section becomes.
    fn dragged_length(&self, drag: &BoxDrag, sections: &[NameBox], cx: &Context<Self>) -> Ticks {
        let Some(i) = sections.iter().position(|it| it.id == drag.grabbed) else {
            return 0;
        };
        let time = &sections[i].time;
        let bars = self.document.read(cx).project().bars();
        let least_at = |tick| self.grid.division_in(bars.at(tick).signature);
        let tick = time.end as f64 + self.tick_under(drag.now) - drag.pressed_tick;
        let next = sections.get(i + 1);
        let latest = next.map_or(MAX_TIME, |next| next.time.end - least_at(next.time.end - 1));
        let end = self.snapped(tick, drag.modifiers, cx);
        end.min(latest).max(time.start + least_at(time.start)) - time.start
    }

    /// Before which section the selected ones would go: `None` for the end.
    fn section_gap(&self, drag: &BoxDrag, cx: &Context<Self>) -> (Option<SongSectionId>, Ticks) {
        let tick = self.tick_under(drag.now);
        let sections = self.document.read(cx).project().song_sections();
        let middle = |start: Ticks, length: Ticks| start as f64 + length as f64 / 2.0;
        let next = sections
            .iter()
            .find(|it| tick < middle(it.start, it.length));
        let end = sections.last().map_or(0, |it| it.start + it.length);
        next.map_or((None, end), |it| (Some(it.id), it.start))
    }

    fn box_drag(&self) -> Option<&BoxDrag> {
        match &self.gesture {
            Some(Gesture::Box(drag)) if drag.moves_now => Some(drag),
            _ => None,
        }
    }

    /// With what a drag would make of them.
    pub fn shown_boxes(&self, track: GlobalTrack, cx: &Context<Self>) -> Vec<NameBox> {
        let mut boxes = self.boxes(track, cx);
        let Some(drag) = self.box_drag() else {
            return boxes;
        };
        match (track, drag.grabbed) {
            (GlobalTrack::Marker, BoxId::Marker(_)) => {
                let later = self.markers_later(drag, cx);
                let mut moved = boxes.clone();
                moved.retain(|it| self.is_box_selected(it.id));
                if !drag.modifiers.alt {
                    boxes.retain(|it| !self.is_box_selected(it.id));
                }
                boxes.extend(moved.into_iter().map(|mut it| {
                    it.time.start += later;
                    it
                }));
                one_after_another(boxes)
            }
            (GlobalTrack::Arrangement, BoxId::Section(_)) if drag.is_border => {
                let length = self.dragged_length(drag, &boxes, cx);
                if let Some(i) = boxes.iter().position(|it| it.id == drag.grabbed) {
                    let end = boxes[i].time.start + length;
                    boxes[i].time.end = end;
                    if let Some(next) = boxes.get_mut(i + 1) {
                        next.time.start = end;
                    }
                }
                boxes
            }
            _ => boxes,
        }
    }

    /// Where the selected sections would be put, while they are dragged.
    pub fn section_insertion(&self, cx: &Context<Self>) -> Option<Ticks> {
        let drag = self.box_drag().filter(|drag| !drag.is_border)?;
        matches!(drag.grabbed, BoxId::Section(_)).then(|| self.section_gap(drag, cx).1)
    }

    /// What a drag is about to do, next to the pointer.
    pub fn box_tag(&self, cx: &Context<Self>) -> Option<(Pt, String)> {
        let drag = self.box_drag()?;
        let position = |tick| self.position_text(tick, cx);
        let text = match drag.grabbed {
            BoxId::Marker(_) => {
                let markers = self.boxes(GlobalTrack::Marker, cx);
                let grabbed = markers.iter().find(|it| it.id == drag.grabbed)?;
                let to = grabbed.time.start + self.markers_later(drag, cx);
                t!(
                    "{name}   at  {position}",
                    name = grabbed.name,
                    position = position(to)
                )
            }
            BoxId::Section(_) if drag.is_border => {
                let sections = self.boxes(GlobalTrack::Arrangement, cx);
                let grabbed = sections.iter().find(|it| it.id == drag.grabbed)?;
                let end = grabbed.time.start + self.dragged_length(drag, &sections, cx);
                t!(
                    "{name}   until  {position}",
                    name = grabbed.name,
                    position = position(end)
                )
            }
            BoxId::Section(_) => {
                let position = position(self.section_gap(drag, cx).1);
                match (self.selected_boxes(cx).as_slice(), drag.modifiers.alt) {
                    ([one], true) => t!("Copy {name}   to  {position}", name = one.name, position),
                    ([one], false) => t!("Move {name}   to  {position}", name = one.name, position),
                    (more, true) => t!(
                        more.len(),
                        "Copy {n} Section   to  {position}" | "Copy {n} Sections   to  {position}",
                        position
                    ),
                    (more, false) => t!(
                        more.len(),
                        "Move {n} Section   to  {position}" | "Move {n} Sections   to  {position}",
                        position
                    ),
                }
            }
        };
        Some((drag.now, text))
    }

    pub fn release_box(&mut self, drag: BoxDrag, cx: &mut Context<Self>) {
        if !drag.has_moved {
            let modifiers = drag.modifiers;
            if drag.deselects {
                self.select_box(drag.grabbed, true, cx);
            } else if modifiers.alt {
                let grabbed = self.selected_boxes(cx);
                if let Some(it) = grabbed.iter().find(|it| it.id == drag.grabbed) {
                    self.go_to(it.time.start, cx);
                }
            } else if !self.ctrl.adds_to_selection(modifiers) {
                self.select_box(drag.grabbed, false, cx);
            }
            return;
        }
        if !drag.moves_now {
            return;
        }
        let copies = drag.modifiers.alt;
        match (drag.grabbed, &self.globals.selected) {
            (BoxId::Section(id), _) if drag.is_border => {
                let sections = self.boxes(GlobalTrack::Arrangement, cx);
                let length = self.dragged_length(&drag, &sections, cx);
                self.document.update(cx, |w, cx| {
                    w.edit(cx, |e| e.resize_song_section(id, length));
                });
            }
            (BoxId::Marker(_), Selected::Markers(ids)) => {
                let ids: Vec<_> = ids.iter().copied().collect();
                let later = self.markers_later(&drag, cx);
                if copies {
                    self.copy_markers(later, cx);
                } else if later != 0 {
                    (self.document).update(cx, |w, cx| w.edit(cx, |e| e.move_markers(&ids, later)));
                }
            }
            (BoxId::Section(_), Selected::Sections(ids)) => {
                let ids: Vec<_> = ids.iter().copied().collect();
                let (before, _) = self.section_gap(&drag, cx);
                let new = self.document.update(cx, |w, cx| {
                    w.edit(cx, |e| match copies {
                        true => e.copy_song_sections(&ids, before),
                        false => e.move_song_sections(&ids, before).map(|()| ids.clone()),
                    })
                });
                if let Some(new) = new {
                    self.select_global(Selected::Sections(new.into_iter().collect()), cx);
                }
            }
            _ => {}
        }
    }

    // ---- edits -----------------------------------------------------------

    /// What the button in the header of a track does.
    pub fn add_to_global(&mut self, track: GlobalTrack, cx: &mut Context<Self>) {
        match track {
            GlobalTrack::Arrangement => self.add_section(cx),
            GlobalTrack::Marker => {
                if let Some(new) = self.new_marker(Some(Snap::Beat), cx) {
                    self.select_global(Selected::Markers([new].into()), cx);
                }
            }
            GlobalTrack::Signature => self.add_signature(cx),
            GlobalTrack::Chord => self.new_chord(cx),
            GlobalTrack::Tempo => {}
        }
    }

    fn add_section(&mut self, cx: &mut Context<Self>) {
        let project = self.document.read(cx).project();
        let end = project.song_sections().last();
        let start = end.map_or(0, |it| it.start + it.length);
        let bars = project.bars();
        let length = bars.get(bars.at(start).index + NEW_BARS).start - bars.at(start).start;
        let new =
            (self.document).update(cx, |w, cx| w.edit(cx, |e| e.add_song_section("", length)));
        if let Some(new) = new {
            self.select_global(Selected::Sections([new].into()), cx);
        }
    }

    pub fn add_marker(&mut self, at: Ticks, name: &str, cx: &mut Context<Self>) {
        if let Some(new) = self.put_marker(at, name, cx) {
            self.select_global(Selected::Markers([new].into()), cx);
        }
    }

    fn put_marker(&self, at: Ticks, name: &str, cx: &mut Context<Self>) -> Option<MarkerId> {
        (self.document).update(cx, |w, cx| w.edit(cx, |e| e.add_marker(at, name)))
    }

    /// At the playhead, or at the nearest line of this kind. One can set markers while
    /// one works on something else, so what is selected stays.
    pub fn new_marker(&mut self, round: Option<Snap>, cx: &mut Context<Self>) -> Option<MarkerId> {
        let playhead = self.playhead(cx);
        let bars = self.document.read(cx).project().bars();
        let at = round.map_or(playhead, |snap| {
            let grid = Grid {
                snap,
                is_on: true,
                ..self.grid
            };
            grid.snap(playhead as f64, bars, 1.0, Modifiers::default())
        });
        self.show_marker_track();
        self.put_marker(at, "", cx)
    }

    /// Named after the first one of the selected regions.
    pub fn new_marker_for_regions(&mut self, cx: &mut Context<Self>) {
        let Some(clip) = self.selected_clip(cx) else {
            return;
        };
        let (at, name) = (clip.start, clip.name.clone());
        self.show_marker_track();
        self.put_marker(at, &name, cx);
    }

    /// One would not see what the command did.
    fn show_marker_track(&mut self) {
        self.globals.is_shown = true;
        *self.globals.visible.of(GlobalTrack::Marker) = true;
    }

    fn copy_markers(&mut self, later: Ticks, cx: &mut Context<Self>) {
        let project = self.document.read(cx).project();
        let selected = project.markers().iter();
        let selected = selected.filter(|it| self.is_box_selected(BoxId::Marker(it.id)));
        let copies: Vec<_> = selected
            .map(|it| (it.tick + later, it.name.clone(), it.colour))
            .collect();
        let new = self.document.update(cx, |w, cx| {
            w.edit(cx, |e| {
                e.group(n!("Copy Markers").0, |e| {
                    let new = copies.iter().map(|(tick, name, colour)| {
                        let id = e.add_marker(*tick, name)?;
                        if colour.is_some() {
                            e.colour_markers(&[id], *colour)?;
                        }
                        Ok(id)
                    });
                    new.collect::<Result<BTreeSet<_>, _>>()
                })
            })
        });
        if let Some(new) = new {
            self.select_global(Selected::Markers(new), cx);
        }
    }

    pub fn delete_markers(&mut self, ids: &BTreeSet<MarkerId>, cx: &mut Context<Self>) {
        let ids: Vec<_> = ids.iter().copied().collect();
        (self.document).update(cx, |w, cx| w.edit(cx, |e| e.delete_markers(&ids)));
    }

    /// The first time, only the music in them goes.
    pub fn delete_sections(&mut self, ids: &BTreeSet<SongSectionId>, cx: &mut Context<Self>) {
        let project = self.document.read(cx).project();
        let has_content = ids.iter().any(|id| project.song_section_has_content(*id));
        let list: Vec<_> = ids.iter().copied().collect();
        self.document.update(cx, |w, cx| {
            w.edit(cx, |e| match has_content {
                true => e.clear_song_sections(&list),
                false => e.remove_song_sections(&list),
            })
        });
        if has_content {
            self.globals.selected = Selected::Sections(ids.clone());
        }
    }

    pub fn delete_marker_at_playhead(&mut self, cx: &mut Context<Self>) {
        if let Some(marker) = self.marker_at_playhead(cx)
            && let BoxId::Marker(id) = marker.id
        {
            self.delete_markers(&[id].into(), cx);
        }
    }

    /// Gives all that is selected in these tracks one name.
    pub fn name_boxes(&mut self, name: &str, cx: &mut Context<Self>) {
        let ids: Vec<_> = self.selected_boxes(cx).iter().map(|it| it.id).collect();
        self.document.update(cx, |w, cx| {
            w.edit(cx, |e| {
                let label = match ids.first() {
                    Some(BoxId::Marker(_)) => n!("Rename Marker"),
                    _ => n!("Rename Section"),
                };
                e.group(label.0, |e| {
                    ids.iter().try_for_each(|id| match id {
                        BoxId::Marker(id) => e.rename_marker(*id, name),
                        BoxId::Section(id) => e.rename_song_section(*id, name),
                    })
                })
            })
        });
    }

    /// Asks for a name for what is selected in these tracks.
    pub fn rename_boxes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.selected_boxes(cx);
        let Some(first) = selected.first() else {
            return;
        };
        let title = match first.id {
            BoxId::Marker(_) => t!("Rename Marker"),
            BoxId::Section(_) => t!("Rename Section"),
        };
        let field = widgets::Editor::open(
            first.name.clone(),
            window,
            cx,
            |this: &mut Self, name, cx| {
                this.name_boxes(name, cx);
                true
            },
            |this| this.dialog = None,
        );
        self.dialog = Some(Dialog::Rename(title, field));
        cx.notify();
    }

    /// The selected marker, or else the one at the playhead.
    pub fn rename_marker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.globals.selected, Selected::Markers(_)) {
            let Some(marker) = self.marker_at_playhead(cx) else {
                return;
            };
            self.select_box(marker.id, false, cx);
        }
        self.rename_boxes(window, cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if matches!(self.dialog, Some(Dialog::Rename(..))) {
            #[cfg(target_os = "macos")]
            crate::macos::consume_field_opener(window);
            #[cfg(target_os = "linux")]
            crate::app_menu::consume_field_opener("\"", window, cx);
        }
    }

    /// The section that is selected and that the playhead is in.
    fn section_to_split(&self, cx: &App) -> Option<SongSectionId> {
        let playhead = self.playhead(cx);
        let selected = self.selected_boxes(cx);
        let under = selected
            .iter()
            .find(|it| it.time.start < playhead && playhead < it.time.end)?;
        match under.id {
            BoxId::Section(id) => Some(id),
            BoxId::Marker(_) => None,
        }
    }

    pub fn can_split_section(&self, cx: &App) -> bool {
        self.section_to_split(cx).is_some()
    }

    pub fn split_section(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.section_to_split(cx) else {
            return;
        };
        let at = self.playhead(cx);
        let new = (self.document).update(cx, |w, cx| w.edit(cx, |e| e.split_song_section(id, at)));
        if let Some(new) = new {
            self.select_global(Selected::Sections([id, new].into()), cx);
        }
    }

    // ---- going to markers ------------------------------------------------

    fn marker_at_playhead(&self, cx: &Context<Self>) -> Option<NameBox> {
        let playhead = self.playhead(cx);
        let mut markers = self.boxes(GlobalTrack::Marker, cx).into_iter();
        markers.rfind(|it| it.time.start <= playhead)
    }

    /// The marker at the playhead, the next one, or the one before it.
    fn marker_from_playhead(&self, step: isize, cx: &Context<Self>) -> Option<NameBox> {
        let playhead = self.playhead(cx);
        let markers = self.boxes(GlobalTrack::Marker, cx);
        let here = markers.iter().rposition(|it| it.time.start <= playhead);
        let Some(here) = here else {
            return markers.into_iter().next().filter(|_| step > 0);
        };
        // Not another one at the same time.
        let start = markers[here].time.start;
        match step {
            0 => markers.into_iter().nth(here),
            1.. => markers.into_iter().find(|it| it.time.start > start),
            _ => markers.into_iter().rfind(|it| it.time.start < start),
        }
    }

    /// Cycles over a marker, up to the next one.
    pub fn cycle_marker(&mut self, step: isize, cx: &mut Context<Self>) {
        if let Some(marker) = self.marker_from_playhead(step, cx) {
            self.cycle_over(&marker, true, cx);
            if step != 0 {
                self.go_to(marker.time.start, cx);
            }
        }
    }

    pub fn go_to_marker(&mut self, step: isize, cx: &mut Context<Self>) {
        if let Some(marker) = self.marker_from_playhead(step, cx) {
            self.cycle_over(&marker, self.cycle.is_on, cx);
            self.go_to(marker.time.start, cx);
        }
    }

    fn cycle_over(&mut self, it: &NameBox, is_on: bool, cx: &mut Context<Self>) {
        let (start, end) = (it.time.start, self.end_of_box(it, cx));
        self.set_cycle(Locators { start, end, is_on }, cx);
    }

    pub(super) fn box_popup(&mut self, track: GlobalTrack, p: Pt, cx: &mut Context<Self>) -> Popup {
        match self.box_under(track, p, cx) {
            Some(it) if !self.is_box_selected(it.id) => self.select_box(it.id, false, cx),
            Some(_) => {}
            None => self.select_global(Selected::Nothing, cx),
        }
        match track {
            GlobalTrack::Arrangement => Popup::Sections,
            _ => Popup::Markers {
                at: self.place_under(p, cx),
            },
        }
    }
}

/// Markers reach to the next one.
fn one_after_another(mut markers: Vec<NameBox>) -> Vec<NameBox> {
    markers.sort_by_key(|it| (it.time.start, it.id));
    let mut end = MAX_TIME;
    for it in markers.iter_mut().rev() {
        it.time.end = end;
        end = it.time.start;
    }
    markers
}
