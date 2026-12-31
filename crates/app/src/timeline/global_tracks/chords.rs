//! Chords have two edges and can leave gaps between them.

use std::collections::BTreeSet;

use gpui::{Context, CursorStyle, Modifiers, MouseDownEvent, MouseMoveEvent};
use moss_project_model::{Chord, ChordId, ChordSpan, MAX_TIME, Project, Ticks};

use super::{GlobalTrack, Pt, Selected};
use crate::menus::Popup;
use crate::project_window::control_bar_input::Subject;
use crate::timeline::{Gesture, Timeline, Tool};
use crate::widgets;

#[derive(Clone, Copy, Debug)]
enum Part {
    Body,
    Left,
    Right,
}

#[derive(Clone, Debug)]
pub struct ChordDrag {
    grabbed: ChordSpan,
    part: Part,
    neighbour: Option<ChordSpan>,
    others: Vec<ChordSpan>,
    pressed: Pt,
    pressed_tick: f64,
    now: Pt,
    modifiers: Modifiers,
    deselects: bool,
    /// `None` until a drag begins. A drag can return to zero.
    by: Option<Ticks>,
}

impl ChordDrag {
    /// Follow new symbols, but never move a chord from a different place.
    pub fn refresh(&mut self, project: &Project) -> bool {
        let present = |c: &mut ChordSpan| {
            let Some(now) = project.chord_at(c.start) else {
                return false;
            };
            c.chord = now.chord;
            now.id == c.id && now.start == c.start && now.length == c.length
        };
        present(&mut self.grabbed)
            && self.neighbour.as_mut().is_none_or(present)
            && self.others.iter_mut().all(present)
    }

    fn includes(&self, c: ChordSpan) -> bool {
        c.id == self.grabbed.id
            || self
                .others
                .binary_search_by_key(&c.start, |it| it.start)
                .is_ok()
    }

    pub fn cursor(&self) -> CursorStyle {
        match self.part {
            Part::Body => CursorStyle::ClosedHand,
            _ => CursorStyle::ResizeLeftRight,
        }
    }

    fn anchor(&self) -> Ticks {
        match self.part {
            Part::Right => self.grabbed.end(),
            _ => self.grabbed.start,
        }
    }

    // Growing either chord trims its neighbour by exactly the same amount.
    fn resized(&self, by: Ticks) -> ChordSpan {
        let mut c = self.grabbed;
        let mut left = matches!(self.part, Part::Left);
        if let Some(next) = self.neighbour
            && left == (by > 0)
        {
            c = next;
            left = !left;
        }
        if left {
            c.start += by;
            c.length -= by;
        } else {
            c.length += by;
        }
        c
    }
}

/// Only spans which reach into the view, including a clipped first chord.
fn visible(list: &[ChordSpan], from: Ticks, to: Ticks) -> &[ChordSpan] {
    let first = list.partition_point(|c| c.end() <= from);
    let last = list.partition_point(|c| c.start < to);
    &list[first..last]
}

impl Timeline {
    pub fn new_chord(&mut self, cx: &mut Context<Self>) {
        let at = self.snapped(self.playhead(cx) as f64, Modifiers::default(), cx);
        self.add_chord(at, cx);
    }

    pub fn add_chord(&mut self, at: Ticks, cx: &mut Context<Self>) {
        let project = self.document.read(cx).project();
        if let Some(c) = project.chord_at(at).filter(|c| c.start == at) {
            return self.edit_chord(c.id, cx);
        }
        let chord = Chord::of_key(project.keys().at(at));
        let new = self
            .document
            .update(cx, |w, cx| w.edit(cx, |e| e.add_chord(at, None, chord)));
        if let Some(id) = new {
            self.edit_chord(id, cx);
        }
    }

    fn show_chord_track(&mut self) {
        self.globals.is_shown = true;
        *self.globals.visible.of(GlobalTrack::Chord) = true;
    }

    pub fn edit_chord(&mut self, id: ChordId, cx: &mut Context<Self>) {
        self.show_chord_track();
        self.select_global(Selected::Chords([id].into()), cx);
        cx.emit(Subject::Chord { id });
    }

    fn chord_under(&self, p: Pt, cx: &Context<Self>) -> Option<(ChordSpan, Part)> {
        let tick = self.tick_under(p);
        let project = self.document.read(cx).project();
        let unit = self.viewport.ticks_per_px();
        let reach = 5.0 * unit;
        let Some(&c) = project.chord_at(tick.floor() as Ticks) else {
            let list = project.chords();
            let i = list.partition_point(|c| (c.start as f64) < tick);
            let left = i
                .checked_sub(1)
                .map(|i| (list[i], Part::Right, tick - list[i].end() as f64));
            let right = list.get(i).map(|&c| (c, Part::Left, c.start as f64 - tick));
            return left
                .into_iter()
                .chain(right)
                .min_by(|a, b| a.2.total_cmp(&b.2))
                .filter(|it| it.2 <= reach)
                .map(|(c, part, _)| (c, part));
        };
        let edge = reach.min(c.length as f64 / 3.0);
        let part = if tick - c.start as f64 <= edge {
            Part::Left
        } else if c.end() as f64 - tick <= edge {
            Part::Right
        } else {
            Part::Body
        };
        Some((c, part))
    }

    pub fn chord_cursor(&self, p: Pt, cx: &Context<Self>) -> Option<CursorStyle> {
        if self.tool == Tool::Pencil {
            return Some(CursorStyle::Crosshair);
        }
        Some(match self.chord_under(p, cx)?.1 {
            Part::Body => CursorStyle::PointingHand,
            _ => CursorStyle::ResizeLeftRight,
        })
    }

    fn chord_selected(&self, id: ChordId) -> bool {
        matches!(&self.globals.selected, Selected::Chords(ids) if ids.contains(&id))
    }

    fn select_chord(&mut self, id: ChordId, extend: bool, cx: &mut Context<Self>) {
        let mut ids = match &self.globals.selected {
            Selected::Chords(ids) if extend => ids.clone(),
            _ => BTreeSet::new(),
        };
        if !ids.remove(&id) {
            ids.insert(id);
        }
        self.select_global(Selected::Chords(ids), cx);
    }

    pub fn press_chord(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let (p, modifiers) = (event.position, event.modifiers);
        if self.tool == Tool::Pencil && event.click_count == 1 {
            return self.add_chord(self.place_under(p, cx), cx);
        }
        if event.click_count == 2 {
            return match self
                .document
                .read(cx)
                .project()
                .chord_at(self.tick_under(p) as Ticks)
            {
                Some(c) => self.edit_chord(c.id, cx),
                None => self.add_chord(self.place_under(p, cx), cx),
            };
        }
        let Some((grabbed, part)) = self.chord_under(p, cx) else {
            return self.select_global(Selected::Nothing, cx);
        };
        let extend = widgets::adds_to_selection(modifiers) && !modifiers.alt;
        let deselects = extend && self.chord_selected(grabbed.id);
        if !self.chord_selected(grabbed.id) {
            self.select_chord(grabbed.id, extend, cx);
        }
        let project = self.document.read(cx).project();
        let neighbour = match part {
            Part::Left => project.chord_at(grabbed.start - 1),
            Part::Right => project.chord_at(grabbed.end()),
            Part::Body => None,
        }
        .copied();
        let others = match &self.globals.selected {
            Selected::Chords(ids) if matches!(part, Part::Body) && ids.len() > 1 => project
                .chords()
                .iter()
                .filter(|c| c.id != grabbed.id && ids.contains(&c.id))
                .copied()
                .collect(),
            _ => Vec::new(),
        };
        self.gesture = Some(Gesture::Chord(ChordDrag {
            grabbed,
            part,
            neighbour,
            others,
            pressed: p,
            pressed_tick: self.tick_under(p),
            now: p,
            modifiers,
            deselects,
            by: None,
        }));
    }

    pub fn move_chord(
        &self,
        mut drag: ChordDrag,
        event: &MouseMoveEvent,
        cx: &Context<Self>,
    ) -> ChordDrag {
        let way = f32::from(event.position.x - drag.pressed.x);
        let mut was_aside = drag.by.is_some();
        let goes_aside = self.grid.goes_aside(way, event.modifiers, &mut was_aside);
        if !was_aside {
            return drag;
        }
        drag.now = event.position;
        drag.modifiers = event.modifiers;
        if !goes_aside {
            drag.by = Some(0);
            return drag;
        }
        let at = drag.anchor();
        let tick = at as f64 + self.tick_under(drag.now) - drag.pressed_tick;
        let by = self.snapped(tick, drag.modifiers, cx) - at;
        let c = drag.grabbed;
        let (min, max) = match drag.part {
            Part::Body => {
                let first = drag
                    .others
                    .first()
                    .map_or(c.start, |a| a.start.min(c.start));
                let last = drag.others.last().map_or(c.end(), |b| b.end().max(c.end()));
                (-first, MAX_TIME - last)
            }
            Part::Left => (drag.neighbour.map_or(-at, |n| 1 - n.length), c.length - 1),
            Part::Right => (
                1 - c.length,
                drag.neighbour.map_or(MAX_TIME - at, |n| n.length - 1),
            ),
        };
        drag.by = Some(by.clamp(min, max));
        drag
    }

    pub fn chord_tag(&self, cx: &Context<Self>) -> Option<(Pt, String)> {
        let Some(Gesture::Chord(d)) = &self.gesture else {
            return None;
        };
        let name = d.grabbed.chord.symbol();
        let position = self.position_text(d.anchor() + d.by?, cx);
        let text = match d.part {
            Part::Right => t!("{name}   until  {position}", name, position),
            _ => t!("{name}   at  {position}", name, position),
        };
        Some((d.now, text))
    }

    /// Cut the visible destinations out of the old spans before drawing the drop.
    pub fn shown_chords(
        &self,
        from: Ticks,
        to: Ticks,
        cx: &Context<Self>,
        mut draw: impl FnMut(ChordSpan, bool),
    ) {
        let list = self.document.read(cx).project().chords();
        let here = visible(list, from, to);
        let (d, by) = match &self.gesture {
            Some(Gesture::Chord(d)) if let Some(by) = d.by => (d, by),
            _ => {
                for &c in here {
                    draw(c, self.chord_selected(c.id));
                }
                return;
            }
        };
        let mut draw = |span: ChordSpan, selected| {
            if span.start < to && span.end() > from {
                draw(span, selected);
            }
        };
        let moving = matches!(d.part, Part::Body);
        let mut drops = Vec::new();
        if moving {
            for &c in visible(list, from - by, to - by) {
                if d.includes(c) {
                    drops.push(ChordSpan {
                        start: c.start + by,
                        ..c
                    });
                }
            }
        } else {
            drops.push(d.resized(by));
        }
        for &c in here {
            let removed = match d.part {
                Part::Body => d.includes(c) && !d.modifiers.alt,
                _ => c.id == drops[0].id,
            };
            if removed {
                continue;
            }
            let selected = !moving && self.chord_selected(c.id);
            let mut start = c.start;
            let first = drops.partition_point(|d| d.end() <= start);
            for cut in drops[first..].iter().take_while(|it| it.start < c.end()) {
                if start < cut.start {
                    draw(
                        ChordSpan {
                            start,
                            length: cut.start - start,
                            ..c
                        },
                        selected,
                    );
                }
                start = cut.end();
            }
            if start < c.end() {
                draw(
                    ChordSpan {
                        start,
                        length: c.end() - start,
                        ..c
                    },
                    selected,
                );
            }
        }
        for c in drops {
            draw(c, moving || self.chord_selected(c.id));
        }
    }

    pub fn release_chord(&mut self, mut d: ChordDrag, cx: &mut Context<Self>) {
        if !d.refresh(self.document.read(cx).project()) {
            return;
        }
        let Some(by) = d.by else {
            if d.modifiers.alt {
                self.go_to(d.grabbed.start, cx);
            } else if d.deselects || !widgets::adds_to_selection(d.modifiers) {
                self.select_chord(d.grabbed.id, d.deselects, cx);
            }
            return;
        };
        if by == 0 {
            return;
        }
        if !matches!(d.part, Part::Body) {
            let c = d.resized(by);
            self.document.update(cx, |w, cx| {
                w.edit(cx, |e| e.resize_chord(c.id, c.start, c.end()))
            });
        } else {
            let ids: Vec<_> = d.others.iter().chain([&d.grabbed]).map(|c| c.id).collect();
            let new = self.document.update(cx, |w, cx| {
                w.edit(cx, |e| {
                    if d.modifiers.alt {
                        e.copy_chords(&ids, by)
                    } else {
                        e.move_chords(&ids, by).map(|()| ids)
                    }
                })
            });
            if let Some(ids) = new {
                self.select_global(Selected::Chords(ids.into_iter().collect()), cx);
            }
        }
    }

    pub fn delete_chords(&mut self, ids: BTreeSet<ChordId>, cx: &mut Context<Self>) {
        let ids: Vec<_> = ids.into_iter().collect();
        self.document
            .update(cx, |w, cx| w.edit(cx, |e| e.delete_chords(&ids)));
    }

    pub fn copy_chords(&mut self, cx: &Context<Self>) -> bool {
        let Selected::Chords(ids) = &self.globals.selected else {
            return false;
        };
        let list = self.document.read(cx).project().chords();
        let mut selected = list.iter().filter(|c| ids.contains(&c.id)).peekable();
        let Some(first) = selected.peek().map(|c| c.start) else {
            return false;
        };
        self.globals.copied_chords = selected
            .map(|c| (c.start - first, c.length, c.chord))
            .collect();
        self.globals.copied.clear();
        self.automation.copied.clear();
        true
    }

    pub fn paste_chords(&mut self, at: Ticks, cx: &mut Context<Self>) {
        let changes: Vec<_> = self
            .globals
            .copied_chords
            .iter()
            .map(|&(t, len, c)| (at + t, len, c))
            .collect();
        let Some(&(last, len, _)) = changes.last() else {
            return;
        };
        let ids = self.document.update(cx, |w, cx| {
            w.edit(cx, |e| {
                e.group(n!("Paste Chords").0, |e| {
                    e.write_chords(at..last + len, &changes)
                })
            })
        });
        if let Some(ids) = ids {
            self.show_chord_track();
            self.select_global(Selected::Chords(ids.into_iter().collect()), cx);
        }
    }

    pub(super) fn chord_popup(&mut self, p: Pt, cx: &mut Context<Self>) -> Popup {
        let at = self.place_under(p, cx);
        let id = self
            .document
            .read(cx)
            .project()
            .chord_at(self.tick_under(p) as Ticks)
            .map(|c| c.id);
        match id {
            Some(id) if !self.chord_selected(id) => self.select_chord(id, false, cx),
            Some(_) => {}
            None => self.select_global(Selected::Nothing, cx),
        }
        Popup::Chords { at, id }
    }
}
