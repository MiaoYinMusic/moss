//! The Piano Roll owns the selection and previews. The presenter applies
//! edits to the shared source and supplies a fresh snapshot with `set_content`.

mod controller_lane;
mod controller_lane_paint;
pub mod controllers;
mod paint;
mod pedal;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, Axis, Bounds, Context, CursorStyle, EventEmitter, FocusHandle, Focusable, Hsla,
    KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point,
    ScrollEvent, Size, TouchPhase, Window, point, prelude::*, px, size,
};
use moss_project_model::{
    Bars, Control, ControlId, ControlKind, MAX_TIME, NewNote, TICKS_PER_SHOWN_TICK, Ticks,
};

pub use controller_lane::ControlEdit;
pub use paint::key_name;

use crate::commands::as_mac;
use crate::menus::{OpenMenu, Popup};
use crate::timeline::SIDEWAYS;
use crate::timeline::grid::Grid;
use crate::timeline::viewport::{Extent, FormerViews, Viewport};
use crate::widgets::{self, CtrlOfPress, Menus, without_ctrl_of_press};
use controller_lane::{Strip, StripDrag, Way};

type Pt = Point<Pixels>;
type Rect = Bounds<Pixels>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RollNote {
    pub hold: moss_project_model::Hold,
    pub id: u128,
    /// Relative to the source, even when the region has been trimmed.
    pub start: Ticks,
    pub length: Ticks,
    pub key: u8,
    pub velocity: u8,
}

impl RollNote {
    fn end(self) -> Ticks {
        self.start + self.length
    }

    fn attack(self) -> Option<u8> {
        (self.velocity > 0).then_some(self.velocity)
    }
}

#[derive(Clone)]
pub struct RollContent {
    pub id: u128,
    pub name: String,
    pub color: Hsla,
    /// Half-open project interval.
    pub region: (Ticks, Ticks),
    /// Project position of source tick zero.
    pub offset: Ticks,
    pub notes: Arc<[RollNote]>,
    /// All controller events of the source, in order.
    pub controls: Arc<Vec<Control>>,
    /// Where controllers stand when the region begins; see
    /// [`Project::controllers_before`](moss_project_model::Project::controllers_before).
    pub before: BTreeMap<ControlKind, f32>,
    pub bars: Bars,
    pub locked_by: Option<String>,
}

pub fn repeat_distance(length: Ticks, grid: Ticks) -> Ticks {
    let grid = grid.max(1);
    (length + grid - 1) / grid * grid
}

/// For each possible first note beyond a loop, the furthest end from
/// there on. Cache it so moving the playhead need not scan every note.
#[derive(Default)]
pub struct NoteSpan(Vec<(Ticks, Ticks)>);

impl NoteSpan {
    pub fn new(notes: impl Iterator<Item = (Ticks, Ticks)>) -> Self {
        let mut ends: Vec<_> = notes.map(|(at, length)| (at, at + length)).collect();
        ends.sort_unstable();
        let mut last = 0;
        for (_, end) in ends.iter_mut().rev() {
            last = last.max(*end);
            *end = last;
        }
        Self(ends)
    }

    pub fn length(&self) -> Ticks {
        self.0.first().map_or(0, |&(_, end)| end)
    }

    fn beyond(&self, edge: Ticks) -> Ticks {
        let i = self.0.partition_point(|&(at, _)| at < edge);
        self.0.get(i).map_or(0, |&(_, end)| end)
    }
}

/// Menus and edits use the same rules. Only the new part of the region
/// needs free space, and a note ending on a bar line fits exactly.
pub fn placement_end(
    region: (Ticks, Ticks),
    offset: Ticks,
    bars: &Bars,
    limit: Ticks,
    start: Ticks,
    notes: &NoteSpan,
    looped: bool,
) -> Result<Ticks, &'static str> {
    if start < region.0 || start < offset {
        return Err(n!("Move the playhead to the start of the MIDI region or later.").0);
    }
    let last = start + notes.length();
    if last > MAX_TIME || last - offset > MAX_TIME {
        return Err(n!("Move the notes earlier so they fit in the project.").0);
    }
    // Only a start outside the pass asks to move its edge.
    let last = if looped {
        start + notes.beyond(region.1 - start)
    } else {
        last
    };
    if last <= region.1 {
        return Ok(region.1);
    }
    let end = bars.at(last - 1).end;
    if end > MAX_TIME || end - offset > MAX_TIME {
        return Err(n!("Move the notes earlier so the last bar fits in the project.").0);
    }
    if end > limit {
        return Err(n!("Move the notes earlier or make room before the next region.").0);
    }
    Ok(end)
}

/// Time and pitch changes are signed deltas. Only GoTo is an absolute
/// project position. Preview events are paired, including on cancellation.
#[derive(Clone, Debug, PartialEq)]
pub enum RollEvent {
    Add {
        start: Ticks,
        length: Ticks,
        key: u8,
        velocity: u8,
    },
    Move {
        ids: Vec<u128>,
        ticks: Ticks,
        keys: i8,
    },
    Copy {
        ids: Vec<u128>,
        ticks: Ticks,
        keys: i8,
    },
    Cut {
        ids: Vec<u128>,
    },
    Paste {
        notes: Arc<[NewNote]>,
    },
    Repeat {
        ids: Vec<u128>,
        grid: Ticks,
    },
    MoveToPlayhead {
        ids: Vec<u128>,
    },
    Split {
        ids: Vec<u128>,
    },
    Join {
        ids: Vec<u128>,
    },
    ForceLegato {
        ids: Vec<u128>,
    },
    RemoveOverlaps {
        ids: Vec<u128>,
    },
    Resize {
        ids: Vec<u128>,
        left: bool,
        ticks: Ticks,
    },
    Delete {
        ids: Vec<u128>,
    },
    SetVelocity {
        values: Vec<(u128, u8)>,
    },
    Quantize {
        options: moss_project_model::QuantizeOptions,
        ids: Vec<u128>,
        grid: Ticks,
    },
    Transpose {
        ids: Vec<u128>,
        semitones: i8,
    },
    /// For the events of one controller. The verb names the gesture in the history.
    Controls {
        verb: &'static str,
        kind: ControlKind,
        edit: ControlEdit,
        cut: Option<Arc<[moss_project_model::NewControl]>>,
    },
    GoTo(Ticks),
    PreviewOn {
        keyboard: bool,
        key: u8,
        velocity: u8,
    },
    PreviewOff {
        key: u8,
    },
    Close,
}

impl EventEmitter<RollEvent> for PianoRoll {}
impl EventEmitter<OpenMenu> for PianoRoll {}

impl Focusable for PianoRoll {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

const KEY_WIDTH: f32 = 76.0;
const RULER: f32 = 32.0;
const KEY_HEIGHTS: Range<f32> = 1.0..36.0;
const STEM: f32 = 6.0;

/// All 128 keys are at least as high as the lanes, so nothing is empty below the lowest one.
fn lowest_rows(lanes: Pixels) -> f32 {
    (f32::from(lanes) / 128.0).clamp(KEY_HEIGHTS.start, KEY_HEIGHTS.end)
}

#[derive(Default, Clone, Copy)]
struct Areas {
    ruler: Rect,
    keys: Rect,
    lanes: Rect,
    /// Velocities and controllers. Without height if it is hidden.
    strip: Rect,
}

impl Areas {
    fn split(bounds: Rect, strip: f32) -> Self {
        let left = bounds.left() + px(KEY_WIDTH);
        let width = (bounds.right() - left).max(px(1.0));
        let ruler = Rect::new(point(left, bounds.top()), size(width, px(RULER)));
        // However low the window is, some of the notes can be seen.
        let height = px(strip).min((bounds.bottom() - ruler.bottom()).max(px(0.0)) * 0.75);
        let lanes = Rect::new(
            point(left, ruler.bottom()),
            size(
                width,
                (bounds.bottom() - ruler.bottom() - height).max(px(1.0)),
            ),
        );
        Self {
            ruler,
            lanes,
            keys: Rect::new(
                point(bounds.left(), lanes.top()),
                size(px(KEY_WIDTH), lanes.size.height),
            ),
            strip: Rect::new(point(left, lanes.bottom()), size(width, height)),
        }
    }
}

/// Sorted by onset. The running end includes long notes which started
/// before the visible range and are still sounding.
struct Indexed {
    note: RollNote,
    through: Ticks,
    chord_slot: usize,
}

#[derive(Default)]
struct Notes {
    sorted: Vec<Indexed>,
    by_id: BTreeMap<u128, usize>,
    max_slot: usize,
}

impl Notes {
    fn new(notes: &[RollNote]) -> Self {
        let mut sorted: Vec<_> = notes
            .iter()
            .copied()
            .filter(|n| {
                n.key < 128
                    && n.length > 0
                    && (0..=MAX_TIME).contains(&n.start)
                    && n.length <= MAX_TIME - n.start
            })
            .map(|note| Indexed {
                note,
                through: 0,
                chord_slot: 0,
            })
            .collect();
        sorted.sort_unstable_by_key(|n| (n.note.start, n.note.key, n.note.id));
        let mut by_id = BTreeMap::new();
        let (mut start, mut first, mut through, mut max_slot) = (0, 0, 0, 0);
        for (i, item) in sorted.iter_mut().enumerate() {
            let n = item.note;
            if n.start != start {
                start = n.start;
                first = i;
            }
            item.chord_slot = i - first;
            max_slot = max_slot.max(item.chord_slot);
            through = through.max(n.start + n.length);
            item.through = through;
            by_id.insert(n.id, i);
        }
        Self {
            sorted,
            by_id,
            max_slot,
        }
    }

    fn between(&self, from: f64, to: f64) -> impl DoubleEndedIterator<Item = &Indexed> {
        let first = self.sorted.partition_point(|n| n.through as f64 <= from);
        let last = self.sorted.partition_point(|n| (n.note.start as f64) < to);
        self.sorted[first.min(last)..last]
            .iter()
            .filter(move |n| (n.note.start + n.note.length) as f64 > from)
    }
}

fn row(key: u8) -> usize {
    127 - usize::from(key)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Body,
    Left,
    Right,
}

#[derive(Clone, Copy)]
struct Edit {
    anchor: RollNote,
    part: Part,
    ticks: Ticks,
    keys: i8,
    copy: bool,
    vertical: Option<bool>,
    /// See [`Grid::goes_aside`].
    was_aside: bool,
    limits: Limits,
}

impl Edit {
    fn apply(self, mut note: RollNote) -> RollNote {
        match self.part {
            Part::Body => {
                note.start += self.ticks;
                note.key = note.key.saturating_add_signed(self.keys);
            }
            Part::Left => {
                note.start += self.ticks;
                note.length -= self.ticks;
            }
            Part::Right => note.length += self.ticks,
        }
        note
    }
}

/// Keep intervals intact at MIDI and source boundaries.
#[derive(Clone, Copy)]
struct Limits {
    earliest: Ticks,
    latest: Ticks,
    shortest: Ticks,
    low: u8,
    high: u8,
}

/// A playhead redraw should not have to search a whole score for chords.
#[derive(Default)]
struct SelectionInfo {
    ids: Vec<u128>,
    first: Ticks,
    span: NoteSpan,
    join: bool,
    legato: bool,
    overlap: bool,
}

impl SelectionInfo {
    fn new(ids: &[u128], notes: &Notes) -> Self {
        let mut chosen: Vec<_> = ids
            .iter()
            .map(|id| notes.sorted[notes.by_id[id]].note)
            .collect();
        chosen.sort_unstable_by_key(|n| n.start);
        let mut keys = BTreeSet::new();
        let mut info = Self {
            ids: ids.to_vec(),
            first: chosen.first().map_or(0, |n| n.start),
            join: chosen.iter().any(|n| !keys.insert(n.key)),
            span: NoteSpan::new(chosen.iter().map(|n| (n.start - chosen[0].start, n.length))),
            ..Self::default()
        };
        chosen.retain(|n| n.attack().is_some());
        let mut next = None;
        let mut pitches = [None; 128];
        for chord in chosen.chunk_by(|a, b| a.start == b.start).rev() {
            for n in chord {
                let end = n.start + n.length;
                info.legato |= next.is_some_and(|t| t != end);
                info.overlap |= pitches[usize::from(n.key)].is_some_and(|t| t < end);
            }
            for n in chord {
                next = Some(n.start);
                pitches[usize::from(n.key)] = next;
            }
        }
        info
    }
}

enum Drag {
    Keyboard,
    Seek(Ticks),
    /// In the ruler. The release goes to `at`, and `view` is the one from before.
    RulerZoom {
        at: Ticks,
        view: Viewport,
    },
    Draw(RollNote),
    Notes(Edit),
    Band {
        extend: bool,
    },
    Velocity(BTreeMap<u128, u8>),
    /// In the events of a controller.
    Strip(StripDrag),
    /// Makes the strip higher or lower.
    Height(Pull),
    Zoom,
}

/// What a pull at the edge of the strip began with. Each step begins with it again, and so the way
/// back leads to the same view, also if higher lanes had no place for it.
struct Pull {
    height: f32,
    /// Lower than that if the pane had no room for it.
    shown: Pixels,
    viewport: Viewport,
    fitted: Viewport,
    fitted_to: Size<Pixels>,
    former: FormerViews,
}

struct Gesture {
    pressed: Pt,
    now: Pt,
    moved: bool,
    adds: bool,
    ctrl: CtrlOfPress,
    before: Vec<u128>,
    controls_before: BTreeSet<ControlId>,
    drag: Drag,
}

impl Gesture {
    fn band(&self) -> Rect {
        widgets::area_between(self.pressed, self.now)
    }
}

pub struct PianoRoll {
    focus: FocusHandle,
    content: Option<RollContent>,
    notes: Notes,
    recording: Vec<RollNote>,
    is_recording: bool,
    clipboard: Arc<[NewNote]>,
    clipboard_span: NoteSpan,
    looped: bool,
    selection_info: SelectionInfo,
    right_limit: Ticks,
    selected: Vec<u128>,
    viewport: Viewport,
    /// What fits the pane. As long as nobody has changed the time or the rows of `viewport`, they
    /// are the same as here. A new width of the pane changes the time of both, a new height the rows.
    fitted: Viewport,
    /// The lanes that `fitted` is for.
    fitted_to: Size<Pixels>,
    former: FormerViews,
    areas: Areas,
    fit_pending: bool,
    grid: Grid,
    snap_menu: bool,
    menu_keys: widgets::MenuKeys,
    q: moss_project_model::QuantizeOptions,
    q_menu: bool,
    q_grid: Option<Ticks>,
    q_edit: Option<(crate::project_window::inspector::QField, widgets::Editor)>,
    strip: Strip,
    /// Whether a press draws instead of selecting. Command gives the other tool.
    pencil: bool,
    playhead: f64,
    playing: bool,
    preview: Option<u8>,
    held_keys: u128,
    last_length: Ticks,
    last_velocity: u8,
    gesture: Option<Gesture>,
    scroll_zoom: bool,
    scrolled_at: Option<Instant>,
    watching_focus: bool,
    pointer_inside: bool,
}

impl PianoRoll {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            content: None,
            notes: Notes::default(),
            recording: Vec::new(),
            is_recording: false,
            clipboard: Arc::default(),
            clipboard_span: NoteSpan::default(),
            looped: false,
            selection_info: SelectionInfo::default(),
            right_limit: MAX_TIME,
            selected: Vec::new(),
            viewport: Viewport::default(),
            fitted: Viewport::default(),
            fitted_to: Size::default(),
            former: FormerViews::default(),
            areas: Areas::default(),
            fit_pending: true,
            grid: Grid::default(),
            snap_menu: false,
            menu_keys: widgets::MenuKeys::default(),
            q: Default::default(),
            q_menu: false,
            q_grid: None,
            q_edit: None,
            strip: Strip::default(),
            pencil: false,
            playhead: 0.0,
            playing: false,
            preview: None,
            held_keys: 0,
            last_length: Grid::default().division_length(),
            last_velocity: 96,
            gesture: None,
            scroll_zoom: false,
            scrolled_at: None,
            watching_focus: false,
            pointer_inside: false,
        }
    }

    pub fn set_content(&mut self, content: Option<RollContent>, cx: &mut Context<Self>) {
        if !self.gesture_goes_on(content.as_ref()) {
            self.cancel(cx);
        }
        let pair = self.content.as_ref().zip(content.as_ref());
        if !pair.is_some_and(|(a, b)| a.id == b.id) {
            self.recording.clear();
            self.selected.clear();
            self.strip.selected.clear();
            self.strip.field = None;
            self.fit_pending = true;
        } else if !pair.is_some_and(|(a, b)| a.region.0 == b.region.0 && a.offset == b.offset) {
            self.fit_pending = true;
        }
        if !pair.is_some_and(|(a, b)| Arc::ptr_eq(&a.notes, &b.notes)) {
            self.selection_info = SelectionInfo::default();
            self.notes = content
                .as_ref()
                .map(|c| Notes::new(&c.notes))
                .unwrap_or_default();
        }
        self.selected.retain(|id| self.notes.by_id.contains_key(id));
        self.content = content;
        self.refresh_strip();
        cx.notify();
    }

    /// Whether what somebody holds is still there in the new content. A partner who
    /// works on the same region must not take it out of one's hand.
    fn gesture_goes_on(&self, new: Option<&RollContent>) -> bool {
        let Some(g) = &self.gesture else { return true };
        let Some((old, new)) = self.content.as_ref().zip(new) else {
            return false;
        };
        let place = |c: &RollContent| (c.id, c.region, c.offset, c.locked_by.is_some());
        place(old) == place(new)
            && match &g.drag {
                Drag::Strip(drag) => self.strip_goes_on(drag, &new.controls),
                Drag::Keyboard | Drag::Seek(_) | Drag::Height(_) => true,
                Drag::Zoom | Drag::RulerZoom { .. } => true,
                _ => Arc::ptr_eq(&old.notes, &new.notes),
            }
    }

    pub fn content(&self) -> Option<&RollContent> {
        self.content.as_ref()
    }

    pub fn set_held_keys(&mut self, keys: impl Iterator<Item = u8>, cx: &mut Context<Self>) {
        let held = keys.fold(0, |bits, key| bits | (1 << key));
        if self.held_keys != held {
            self.held_keys = held;
            cx.notify();
        }
    }

    // A growing take has no editable IDs. Keep it out of the hit test
    // index so a held key changing length doesn't cancel a drag.
    pub fn set_recording(&mut self, notes: Vec<RollNote>, cx: &mut Context<Self>) {
        if notes != self.recording {
            self.recording = notes;
            cx.notify();
        }
    }

    /// The owner drives the redraw together with the transport.
    pub fn set_playhead(&mut self, tick: f64, playing: bool) -> bool {
        let changed = self.playhead != tick || self.playing != playing;
        self.playhead = tick;
        self.playing = playing;
        changed
    }

    pub fn select(&mut self, ids: impl AsRef<[u128]>, cx: &mut Context<Self>) {
        self.cancel(cx);
        self.selected = ids
            .as_ref()
            .iter()
            .copied()
            .filter(|id| self.notes.by_id.contains_key(id))
            .collect();
        self.selected.sort_unstable();
        self.selected.dedup();
        self.strip.selected.clear();
        self.strip.is_active = false;
        cx.notify();
    }

    /// Stable ID order, independent of the source's note order.
    pub fn selection(&self) -> &[u128] {
        &self.selected
    }

    fn selected(&self, id: u128) -> bool {
        self.selected.binary_search(&id).is_ok()
    }

    pub fn set_recording_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.is_recording != active {
            self.is_recording = active;
            if active {
                self.cancel(cx);
            }
            cx.notify();
        }
    }

    pub fn set_right_limit(&mut self, end: Ticks, looped: bool, cx: &mut Context<Self>) {
        if self.right_limit != end || self.looped != looped {
            self.looped = looped;
            self.right_limit = end;
            cx.notify();
        }
    }

    pub fn has_clipboard(&self) -> bool {
        !self.clipboard.is_empty() || !self.strip.clipboard.is_empty()
    }

    pub fn clear_clipboard(&mut self, cx: &mut Context<Self>) {
        self.clipboard = Arc::default();
        self.clipboard_span = NoteSpan::default();
        self.strip.clipboard = Arc::default();
        cx.notify();
    }

    // Called after a successful cut, before refreshing the displayed notes.
    pub fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            return;
        }
        let limits = self.limits();
        self.strip.clipboard = Arc::default();
        self.clipboard = self
            .selected
            .iter()
            .map(|id| {
                let n = self.notes.sorted[self.notes.by_id[id]].note;
                NewNote {
                    start: n.start - limits.earliest,
                    length: n.length,
                    key: n.key,
                    velocity: n.velocity,
                    hold: n.hold,
                }
            })
            .collect();
        self.clipboard_span = NoteSpan::new(self.clipboard.iter().map(|n| (n.start, n.length)));
        cx.notify();
    }

    /// From now on, keys mean the notes.
    fn leave_strip(&mut self) {
        self.strip.is_active = false;
        self.strip.selected.clear();
    }

    fn editable(&self) -> bool {
        !self.is_recording && self.content.as_ref().is_some_and(|c| c.locked_by.is_none())
    }

    fn offset(&self) -> Ticks {
        self.content.as_ref().map_or(0, |c| c.offset)
    }

    fn extent(&self) -> Extent {
        let end = self.notes.sorted.last().map_or(0, |n| n.through) + self.offset();
        Extent {
            width: self.areas.lanes.size.width.into(),
            height: self.areas.lanes.size.height.into(),
            end: self.content.as_ref().map_or(0, |c| c.region.1).max(end),
            tracks: 128,
            between: 0.0,
        }
    }

    fn key_heights(&self) -> Range<f32> {
        lowest_rows(self.areas.lanes.size.height)..KEY_HEIGHTS.end
    }

    /// Returns whether the size or the view is another one, which the toolbar does not show yet.
    fn prepare(&mut self, bounds: Rect) -> bool {
        let (before, old) = (self.viewport, self.areas);
        let strip = if self.strip.is_open {
            self.strip.height
        } else {
            0.0
        };
        self.areas = Areas::split(bounds, strip);
        let (extent, heights) = (self.extent(), self.key_heights());
        let (fitted_to, lanes) = (self.fitted_to, self.areas.lanes.size);
        let other_width = fitted_to.width != lanes.width;
        let other_height = fitted_to.height != lanes.height;
        // What somebody holds stays under the pointer. After the release, the view goes along.
        let is_held = (self.gesture.as_ref()).is_some_and(|g| !matches!(g.drag, Drag::Height(_)));
        if (self.fit_pending || !is_held && (other_width || other_height))
            && extent.width > 1.0
            && extent.height > 1.0
            && let Some(c) = &self.content
        {
            let (was, now) = (self.fitted, self.fit(c, extent));
            self.fitted_to = lanes;
            if self.fit_pending {
                self.fit_pending = false;
                self.fitted = now;
                self.viewport = now;
                self.former = FormerViews::default();
            } else {
                let all_keys = lowest_rows(fitted_to.height);
                let follow = |view: &mut Viewport| {
                    if other_width {
                        view.time_goes_along(was, now);
                    }
                    // Rows that a person has chosen stay. But who sees all the keys goes on seeing
                    // them all, and the lowest one never ends above the bottom.
                    if other_height
                        && !view.rows_go_along(was, now)
                        && (view.track_height() == all_keys || view.track_height() < heights.start)
                    {
                        view.zoom_rows_at(0.0, 0.0, extent, heights.clone());
                    }
                };
                follow(&mut self.fitted);
                follow(&mut self.viewport);
                self.former.for_each(follow);
                let has_strip = |areas: Areas| areas.strip.size.height > px(0.0);
                if has_strip(old) != has_strip(self.areas) && !before.has_rows_of(was) {
                    // What is in the middle stays there.
                    let by = self.areas.lanes.size.height - old.lanes.size.height;
                    self.viewport.pan(0.0, f32::from(by) / 2.0, extent);
                }
            }
        }
        if !is_held {
            // A region that became shorter moves both, which is not the choice of a person.
            self.viewport.clamp(extent);
            self.fitted.clamp(extent);
        }
        old.lanes.size != lanes || before != self.viewport
    }

    /// The view with the whole region and all of its notes.
    fn fit(&self, c: &RollContent, extent: Extent) -> Viewport {
        let (start, end) = c.region;
        let mut rows = self
            .notes
            .between((start - c.offset) as f64, (end - c.offset) as f64)
            .map(|n| row(n.note.key));
        let first = rows.next().unwrap_or(row(60));
        let (top, bottom) = rows.fold((first, first), |(lo, hi), n| (lo.min(n), hi.max(n)));
        // With room for one more key above and below.
        let min = self.key_heights().start;
        let height = (extent.height / (bottom - top + 3) as f32)
            .min(16.0)
            .max(min);
        let mut view = Viewport::default();
        view.fit_time(start..end, extent);
        Self::fit_keys(&mut view, top..bottom + 1, extent, min..height);
        view
    }

    /// Fills the view with these rows, or puts them in the middle if the keys would be too high.
    fn fit_keys(view: &mut Viewport, rows: Range<usize>, extent: Extent, heights: Range<f32>) {
        let (first, count) = (rows.start, rows.len() as f32);
        view.fit_rows(rows, 0.0..0.0, extent, heights);
        let middle = view.y_of_track(first) + count * view.track_height() / 2.0;
        view.pan(0.0, extent.height / 2.0 - middle, extent);
    }

    /// As in the tracks area.
    fn zoom_to(&mut self, area: Rect) {
        let lanes = self.areas.lanes;
        let area = area.intersect(&lanes);
        let is_long = |side: Pixels| side >= widgets::MIN_ZOOM_AREA;
        let (is_wide, is_high) = (is_long(area.size.width), is_long(area.size.height));
        let (before, extent) = (self.viewport, self.extent());
        if !is_wide && !is_high {
            self.former.go_back(&mut self.viewport, extent);
            return;
        }
        if is_wide {
            let time = self.tick(area.left()) as Ticks..self.tick(area.right()).ceil() as Ticks;
            self.viewport.fit_time(time, extent);
        }
        let row_at = |y: Pixels| self.viewport.track_at((y - lanes.top()).into());
        // Its lowest pixel is still inside.
        let rows = row_at(area.top()).zip(row_at(area.bottom() - px(1.0)));
        if is_high && let Some((first, last)) = rows {
            let heights = self.key_heights();
            Self::fit_keys(&mut self.viewport, first..last + 1, extent, heights);
        }
        self.former.keep(before, self.viewport);
    }

    fn tick(&self, x: Pixels) -> f64 {
        self.viewport.tick_at((x - self.areas.lanes.left()).into())
    }

    fn x(&self, tick: f64) -> Pixels {
        self.areas.lanes.left() + px(self.viewport.x_of(tick))
    }

    fn y(&self, key: u8) -> Pixels {
        self.areas.lanes.top() + px(self.viewport.y_of_track(row(key)))
    }

    fn key_at(&self, p: Pt) -> Option<u8> {
        if !(self.areas.keys.contains(&p) || self.areas.lanes.contains(&p)) {
            return None;
        }
        let i = self
            .viewport
            .track_at((p.y - self.areas.lanes.top()).into())?;
        let mut key = 127usize.checked_sub(i)? as u8;
        // The white keys continue behind the black keys.
        if p.x < self.areas.keys.left() + px(28.0) && black(key) {
            key = if p.y < self.y(key) + px(self.viewport.track_height() / 2.0) {
                key + 1
            } else {
                key - 1
            };
        }
        Some(key)
    }

    fn snap(&self, tick: f64, modifiers: Modifiers) -> Ticks {
        self.content.as_ref().map_or(0, |c| {
            self.grid
                .snap(tick, &c.bars, self.viewport.ticks_per_px(), modifiers)
        })
    }

    fn bounds(&self, note: RollNote) -> Rect {
        let x = self.x((note.start + self.offset()) as f64);
        let width = (note.length as f64 / self.viewport.ticks_per_px()) as f32;
        Rect::new(
            point(x, self.y(note.key)),
            size(px(width.max(1.0)), px(self.viewport.track_height())),
        )
    }

    /// The notes between two times, the highest one last. Later ones lie above earlier ones, and
    /// selected ones above the others. What lies inside a selected note stays above it, or it
    /// would seem to be gone.
    fn stacked(&self, from: f64, to: f64) -> impl DoubleEndedIterator<Item = &Indexed> {
        let notes: Vec<_> = self.notes.between(from, to).collect();
        let mut stacked = Vec::with_capacity(notes.len());
        // The selected note of each key that goes on longest.
        let mut longest = [(0, 0); 128];
        for chord in notes.chunk_by(|a, b| a.note.start == b.note.start) {
            for n in chord.iter().filter(|n| self.selected(n.note.id)) {
                let (end, longest) = (n.note.end(), &mut longest[usize::from(n.note.key)]);
                if end > longest.1 {
                    *longest = (n.note.start, end);
                }
            }
            for n in chord {
                let (start, end) = longest[usize::from(n.note.key)];
                let is_inside = n.note.end() < end || (n.note.end() == end && n.note.start > start);
                let height = match (self.selected(n.note.id), is_inside) {
                    (true, _) => 1,
                    (false, true) => 2,
                    (false, false) => 0,
                };
                stacked.push((height, *n));
            }
        }
        stacked.sort_by_key(|(height, _)| *height);
        stacked.into_iter().map(|(_, n)| n)
    }

    fn hit(&self, p: Pt) -> Option<(RollNote, Part)> {
        let key = self.key_at(p)?;
        let tick = self.tick(p.x) - self.offset() as f64;
        let notes = self.stacked(tick - 3.0 * self.viewport.ticks_per_px(), tick + 1.0);
        let notes = notes.rev().filter_map(|n| {
            let bounds = self.bounds(n.note);
            if n.note.key != key || !bounds.contains(&p) {
                return None;
            }
            let edge = (bounds.size.width / 4.0).min(px(5.0));
            let part = if p.x < bounds.left() + edge {
                Part::Left
            } else if p.x >= bounds.right() - edge {
                Part::Right
            } else {
                Part::Body
            };
            Some((n.note, part))
        });
        let notes: Vec<_> = notes.collect();
        // Another note can lie over the end of a selected one.
        let mut ends =
            (notes.iter()).filter(|(n, part)| *part != Part::Body && self.selected(n.id));
        ends.next().or(notes.first()).copied()
    }

    fn limits(&self) -> Limits {
        let mut l = Limits {
            earliest: MAX_TIME,
            latest: 0,
            shortest: MAX_TIME,
            low: 127,
            high: 0,
        };
        for id in &self.selected {
            let n = self.notes.sorted[self.notes.by_id[id]].note;
            l.earliest = l.earliest.min(n.start);
            l.latest = l.latest.max(n.start + n.length);
            l.shortest = l.shortest.min(n.length);
            l.low = l.low.min(n.key);
            l.high = l.high.max(n.key);
        }
        l
    }

    fn audition(&mut self, key: Option<u8>, velocity: u8, keyboard: bool, cx: &mut Context<Self>) {
        if key == self.preview {
            return;
        }
        if let Some(key) = self.preview.take() {
            cx.emit(RollEvent::PreviewOff { key });
        }
        if let Some(key) = key {
            self.preview = Some(key);
            cx.emit(RollEvent::PreviewOn {
                keyboard,
                key,
                velocity,
            });
        }
    }

    #[cfg(test)]
    pub fn key_is_held(&self, key: u8) -> bool {
        self.held_keys & (1 << key) != 0
    }

    /// In window coordinates.
    #[cfg(test)]
    pub fn middle_of(&self, id: u128) -> Option<Pt> {
        let index = *self.notes.by_id.get(&id)?;
        Some(self.bounds(self.notes.sorted[index].note).center())
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn selection_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.gesture.is_some() || self.content.is_none() {
            return;
        }
        let (at, visible) = match self.strip.active() {
            Some(kind) => {
                let area = self.areas.strip;
                let selected = self.strip.selected_events();
                let at = selected.first().map_or(area.center(), |event| {
                    point(self.strip_x(event.tick), self.strip_y(kind, event.amount))
                });
                (at, area)
            }
            None => {
                let area = self.areas.lanes;
                let at = self
                    .first_selected()
                    .map_or(area.center(), |note| self.bounds(note).center());
                (at, area)
            }
        };
        let at = crate::app_menu::menu_position(at, visible);
        // A menu at the edge must not pick a different note or controller.
        self.show_context_menu(at, false, window, cx);
    }

    /// As in the tracks area.
    pub fn press_for_menu(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let at = event.position;
        let asks = widgets::wants_menu(event) && !self.wants_zoom(event);
        if !asks || self.gesture.is_some() || self.content.is_none() {
            return false;
        }
        self.show_context_menu(at, true, window, cx)
    }

    fn show_context_menu(
        &mut self,
        at: Pt,
        pick: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(kind) = self.strip.kind.filter(|_| self.areas.strip.contains(&at)) {
            self.focus.focus(window, cx);
            self.open_strip_commands(kind, at, pick, cx);
            return true;
        }
        if !self.areas.lanes.contains(&at) {
            return false;
        }
        self.focus.focus(window, cx);
        self.leave_strip();
        // Beside the notes, the selection stays: they are easy to miss.
        if pick
            && let Some((note, _)) = self.hit(at)
            && !self.selected(note.id)
        {
            self.selected = vec![note.id];
        }
        let popup = Popup::Notes;
        cx.emit(OpenMenu { popup, at });
        cx.notify();
        true
    }

    fn is_on_bar_numbers(&self, p: Pt) -> bool {
        self.areas.ruler.contains(&p) && p.y >= self.areas.ruler.center().y
    }

    fn wants_zoom(&self, event: &MouseDownEvent) -> bool {
        widgets::wants_zoom(event) && self.areas.lanes.contains(&event.position)
    }

    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let p = event.position;
        let zooms = self.wants_zoom(event) && self.gesture.is_none();
        if !zooms && (self.press_for_menu(event, window, cx) || event.button != MouseButton::Left) {
            return;
        }
        self.focus.focus(window, cx);
        self.cancel(cx);
        if self.content.is_none() {
            return;
        }
        let m = event.modifiers;
        let before = self.selected.clone();
        let controls_before = self.strip.selected.clone();
        if !zooms && !self.areas.strip.contains(&p) {
            self.leave_strip();
        }
        let drag = if zooms {
            Drag::Zoom
        } else if self.on_strip_edge(p) {
            Drag::Height(Pull {
                height: self.strip.height,
                shown: self.areas.strip.size.height,
                viewport: self.viewport,
                fitted: self.fitted,
                fitted_to: self.fitted_to,
                former: std::mem::take(&mut self.former),
            })
        } else if self.areas.keys.contains(&p) {
            self.audition(self.key_at(p), self.last_velocity, true, cx);
            Drag::Keyboard
        } else if self.is_on_bar_numbers(p) {
            let at = self.snap(self.tick(p.x), m);
            if m == Modifiers::alt() {
                let view = self.viewport;
                Drag::RulerZoom { at, view }
            } else {
                Drag::Seek(at)
            }
        } else if self.areas.strip.contains(&p) {
            if let Some(kind) = self.strip.kind {
                cx.notify();
                match self.press_strip(kind, event, window, cx) {
                    Some(drag) => Drag::Strip(drag),
                    None => return,
                }
            } else if self.editable() {
                let mut values = BTreeMap::new();
                self.stroke(p, p, &mut values);
                Drag::Velocity(values)
            } else {
                return;
            }
        } else if self.areas.lanes.contains(&p) {
            if let Some((note, part)) = self.hit(p) {
                self.draw_like(note.length);
                if !self.selected(note.id) {
                    if !widgets::adds_to_selection(m) {
                        self.selected.clear();
                    }
                    self.selected.push(note.id);
                    self.selected.sort_unstable();
                }
                if let Some(velocity) = note.attack() {
                    self.last_velocity = velocity;
                    self.audition(Some(note.key), velocity, false, cx);
                }
                Drag::Notes(Edit {
                    anchor: note,
                    part,
                    ticks: 0,
                    keys: 0,
                    copy: false,
                    vertical: None,
                    was_aside: false,
                    limits: self.limits(),
                })
            } else if (self.draws(m, cx) || event.click_count == 2) && self.editable() {
                let Some(key) = self.key_at(p) else { return };
                let start = self.snap(self.tick(p.x), without_ctrl_of_press(m)) - self.offset();
                if !(0..MAX_TIME).contains(&start) {
                    return;
                }
                let length = self.last_length.min(MAX_TIME - start);
                let velocity = self.last_velocity;
                self.audition(Some(key), velocity, false, cx);
                Drag::Draw(RollNote {
                    hold: Default::default(),
                    id: 0,
                    start,
                    length,
                    key,
                    velocity,
                })
            } else {
                let extend = widgets::adds_to_selection(m);
                if !extend {
                    self.selected.clear();
                }
                Drag::Band { extend }
            }
        } else {
            return;
        };
        self.gesture = Some(Gesture {
            pressed: p,
            now: p,
            moved: false,
            adds: widgets::adds_to_selection(m),
            ctrl: match drag {
                // In the ruler it means nothing else.
                Drag::Seek(_) => CtrlOfPress::default(),
                _ => CtrlOfPress::new(m),
            },
            before,
            controls_before,
            drag,
        });
        cx.notify();
    }

    fn move_edit(&self, edit: &mut Edit, from: Pt, to: Pt, m: Modifiers) {
        let delta = to - from;
        let vertical = *edit.vertical.get_or_insert(delta.y.abs() > delta.x.abs());
        let l = edit.limits;
        let n = edit.anchor;
        let right = edit.part == Part::Right;
        let at = n.start + self.offset() + if right { n.length } else { 0 };
        let snap = self.snap(at as f64 + self.tick(to.x) - self.tick(from.x), m);
        let is_aside = (self.grid).goes_aside(delta.x.into(), m, &mut edit.was_aside);
        let ticks = if is_aside { snap - at } else { 0 };
        match edit.part {
            Part::Body => {
                let keys = (-f32::from(delta.y) / self.viewport.track_height()).round() as i16;
                edit.keys = keys.clamp(-i16::from(l.low), 127 - i16::from(l.high)) as i8;
                edit.ticks = ticks.clamp(-l.earliest, MAX_TIME - l.latest);
                if m.shift {
                    if vertical {
                        edit.ticks = 0;
                    } else {
                        edit.keys = 0;
                    }
                }
                edit.copy = m.alt;
            }
            Part::Left => {
                edit.ticks = ticks.clamp(-l.earliest, (l.shortest - TICKS_PER_SHOWN_TICK).max(0))
            }
            Part::Right => {
                edit.ticks = ticks.clamp(
                    (TICKS_PER_SHOWN_TICK - l.shortest).min(0),
                    MAX_TIME - l.latest,
                )
            }
        }
    }

    fn stem_spacing(&self) -> Pixels {
        px((self.grid.division_length() as f64 / self.viewport.ticks_per_px()) as f32)
            .clamp(px(1.0), px(STEM))
    }

    fn stem_x(&self, start: Ticks, slot: usize) -> Pixels {
        self.x((start + self.offset()) as f64) + self.stem_spacing() * slot as f32
    }

    fn stroke(&self, from: Pt, to: Pt, values: &mut BTreeMap<u128, u8>) {
        let area = self.areas.strip;
        let radius = self.stem_spacing() / 2.0;
        let (left, right) = (from.x.min(to.x) - radius, from.x.max(to.x) + radius);
        let start = self.tick(left - px(STEM * self.notes.max_slot as f32)) - self.offset() as f64;
        let end = self.tick(right) - self.offset() as f64;
        let notes = &self.notes.sorted;
        let first = notes.partition_point(|n| (n.note.start as f64) < start);
        let last = notes.partition_point(|n| n.note.start as f64 <= end);
        for item in &notes[first..last] {
            let x = self.stem_x(item.note.start, item.chord_slot);
            if x < left || x > right {
                continue;
            }
            // Interpolate even if several stems fell between two mouse events.
            let t = if from.x == to.x {
                1.0
            } else {
                ((x - from.x) / (to.x - from.x)).clamp(0.0, 1.0)
            };
            let y = from.y + (to.y - from.y) * t;
            let value = ((area.bottom() - y) / area.size.height * 127.0)
                .round()
                .clamp(1.0, 127.0);
            values.insert(item.note.id, value as u8);
        }
    }

    /// Whether the drag goes on while this button is down. The Zoom tool has either one,
    /// see [`widgets::wants_zoom`].
    fn is_held_with(&self, button: MouseButton) -> bool {
        let zooms = matches!(&self.gesture, Some(g) if matches!(g.drag, Drag::Zoom));
        button == MouseButton::Left || button == MouseButton::Right && zooms
    }

    fn moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !(event.pressed_button).is_some_and(|button| self.is_held_with(button)) {
            self.release(cx);
        }
        let Some(mut g) = self.gesture.take() else {
            let inside = self.areas.keys.contains(&event.position)
                || self.areas.ruler.contains(&event.position)
                || self.areas.lanes.contains(&event.position)
                || self.areas.strip.contains(&event.position);
            if self.content.is_some() && (inside || self.pointer_inside) {
                cx.notify();
            }
            self.pointer_inside = inside;
            return;
        };
        let p = event.position;
        let m = g.ctrl.leave_out(event.modifiers);
        let prev = g.now;
        g.now = p;
        // Same three-pixel drag threshold as the tracks area.
        g.moved |= (p - g.pressed).magnitude() > 3.0;
        match &mut g.drag {
            Drag::Keyboard => self.audition(self.key_at(p), self.last_velocity, true, cx),
            Drag::Seek(tick) => *tick = self.snap(self.tick(p.x), m),
            Drag::RulerZoom { view, .. } => {
                let x = (g.pressed.x - self.areas.lanes.left()).into();
                let way = (p.y - g.pressed.y).into();
                self.viewport = view.zoomed_by_drag(x, way, self.extent());
            }
            Drag::Notes(edit) if g.moved && self.editable() => {
                self.move_edit(edit, g.pressed, p, m);
                let n = edit.apply(edit.anchor);
                if let Some(velocity) = n.attack() {
                    self.audition(Some(n.key), velocity, false, cx);
                }
            }
            Drag::Draw(n) if g.moved => {
                let length = self.snap(self.tick(p.x), m) - self.offset() - n.start;
                let is_aside = p.x - g.pressed.x >= px(SIDEWAYS);
                // Otherwise it was a click, and the note has the length of one.
                n.length = match is_aside && length >= TICKS_PER_SHOWN_TICK {
                    true => length,
                    false => self.last_length,
                }
                .min(MAX_TIME - n.start);
            }
            Drag::Band { extend } if g.moved => {
                self.selected.clear();
                if *extend {
                    self.selected.extend_from_slice(&g.before);
                }
                let band = g.band().intersect(&self.areas.lanes);
                let first = self.tick(band.left() - px(3.0)) - self.offset() as f64;
                let last = self.tick(band.right()) - self.offset() as f64;
                for item in self.notes.between(first, last) {
                    if self.bounds(item.note).intersects(&band) {
                        self.selected.push(item.note.id);
                    }
                }
                self.selected.sort_unstable();
                self.selected.dedup();
            }
            Drag::Velocity(values) => self.stroke(prev, p, values),
            // What the pencil makes does not wait for the pointer to go far.
            Drag::Strip(drag) if g.moved || matches!(drag, StripDrag::Course(_)) => {
                if let Some(kind) = self.strip.kind {
                    let way = Way {
                        pressed: g.pressed,
                        from: prev,
                        to: p,
                        modifiers: m,
                    };
                    self.move_strip(kind, drag, way);
                }
            }
            Drag::Height(pull) => {
                self.set_strip_height((pull.shown + g.pressed.y - p.y).into());
                self.views_from(pull);
            }
            _ => {}
        }
        self.gesture = Some(g);
        cx.notify();
    }

    /// The next picture fits them to the lanes.
    fn views_from(&mut self, pull: &Pull) {
        self.viewport = pull.viewport;
        self.fitted = pull.fitted;
        self.fitted_to = pull.fitted_to;
    }

    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(g) = self.gesture.take() {
            self.selected = g.before;
            self.strip.selected = g.controls_before;
            // A partner can have deleted some of them since the press.
            self.selected.retain(|id| self.notes.by_id.contains_key(id));
            self.refresh_strip();
            match g.drag {
                Drag::Height(pull) => {
                    self.strip.height = pull.height;
                    self.views_from(&pull);
                    self.former = pull.former;
                }
                Drag::RulerZoom { view, .. } => self.viewport = view,
                _ => {}
            }
            self.audition(None, 0, false, cx);
        }
        self.snap_menu = false;
        self.q_menu = false;
        self.strip.menu = None;
        self.menu_keys.reset();
        cx.notify();
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        let Some(g) = self.gesture.take() else { return };
        self.audition(None, 0, false, cx);
        cx.notify();
        if let (Some(kind), Drag::Strip(drag)) = (self.strip.kind, &g.drag) {
            return self.release_strip(kind, drag, &g, cx);
        }
        match g.drag {
            Drag::Zoom => self.zoom_to(g.band()),
            // The former views go along with the new height now, too.
            Drag::Height(pull) => {
                self.views_from(&pull);
                self.former = pull.former;
            }
            Drag::Seek(at) | Drag::RulerZoom { at, .. } => cx.emit(RollEvent::GoTo(at)),
            Drag::Draw(RollNote {
                start,
                length,
                key,
                velocity,
                ..
            }) => {
                self.last_length = length;
                cx.emit(RollEvent::Add {
                    start,
                    length,
                    key,
                    velocity,
                });
            }
            Drag::Notes(edit) if !g.moved => {
                let id = edit.anchor.id;
                if !g.adds {
                    self.selected = vec![id];
                } else if g.before.binary_search(&id).is_ok() {
                    self.selected.retain(|&n| n != id);
                }
            }
            Drag::Notes(edit) if edit.ticks != 0 || edit.keys != 0 => {
                let ids = self.selected.clone();
                let Edit {
                    part,
                    ticks,
                    keys,
                    copy,
                    ..
                } = edit;
                self.draw_like(edit.apply(edit.anchor).length);
                cx.emit(match part {
                    Part::Body if copy => RollEvent::Copy { ids, ticks, keys },
                    Part::Body => RollEvent::Move { ids, ticks, keys },
                    _ => RollEvent::Resize {
                        ids,
                        left: part == Part::Left,
                        ticks,
                    },
                });
            }
            Drag::Velocity(values) if !values.is_empty() => {
                // Use the last stem touched as the next pencil template.
                if let Some((&id, &velocity)) = values.iter().min_by_key(|(id, _)| {
                    let item = &self.notes.sorted[self.notes.by_id[id]];
                    (self.stem_x(item.note.start, item.chord_slot) - g.now.x).abs()
                }) {
                    self.draw_like(self.notes.sorted[self.notes.by_id[&id]].note.length);
                    self.last_velocity = velocity.max(1);
                }
                cx.emit(RollEvent::SetVelocity {
                    values: values.into_iter().collect(),
                });
            }
            _ => {}
        }
    }

    /// The next note of the pencil gets this length, unless it is too short to see.
    fn draw_like(&mut self, length: Ticks) {
        if length >= TICKS_PER_SHOWN_TICK {
            self.last_length = length;
        }
    }

    fn step(&self) -> Ticks {
        let Some(c) = &self.content else { return 1 };
        let start = self
            .first_selected()
            .map_or(c.region.0, |n| c.offset + n.start);
        self.grid.step(
            c.bars.at(start.max(0)).signature,
            self.viewport.ticks_per_px(),
        )
    }

    fn first_selected(&self) -> Option<RollNote> {
        self.selected
            .iter()
            .map(|id| self.notes.by_id[id])
            .min()
            .map(|i| self.notes.sorted[i].note)
    }

    fn neighbor(&mut self, next: bool) {
        let indices = self.selected.iter().map(|id| self.notes.by_id[id]);
        let i = if next {
            indices.max().map_or(0, |i| i + 1)
        } else {
            indices
                .min()
                .unwrap_or(self.notes.sorted.len())
                .saturating_sub(1)
        };
        let Some(item) = self.notes.sorted.get(i) else {
            return;
        };
        let note = item.note;
        self.selected = vec![note.id];
        self.reveal(note);
    }

    pub fn reveal_selection(&mut self) {
        if let Some(note) = self.first_selected() {
            let extent = self.extent();
            let limits = self.limits();
            let first = self.viewport.x_of((limits.earliest + self.offset()) as f64);
            let end = self.viewport.x_of((limits.latest + self.offset()) as f64);
            if end > extent.width {
                self.viewport
                    .pan((extent.width - end).max(-first), 0., extent);
            }
            self.reveal(note);
        }
    }

    fn reveal(&mut self, note: RollNote) {
        let extent = self.extent();
        let x = self.viewport.x_of((note.start + self.offset()) as f64);
        let y = self.viewport.y_of_track(row(note.key));
        let dx = x.clamp(0.0, (extent.width - 8.0).max(0.0)) - x;
        let dy = y.clamp(0.0, (extent.height - self.viewport.track_height()).max(0.0)) - y;
        self.viewport.pan(dx, dy, extent);
    }

    fn command(&mut self, key: &str, m: Modifiers, cx: &mut Context<Self>) -> bool {
        if key == "escape" && self.gesture.is_some() {
            self.cancel(cx);
            return true;
        }
        if m.control {
            return false;
        }
        if let Some(kind) = self.strip.active()
            && self.strip_command(kind, key, m, cx).is_some()
        {
            cx.notify();
            return true;
        }
        let idle = self.gesture.is_none();
        let edit = idle && self.editable() && !self.selected.is_empty();
        let ids = || self.selected.clone();
        match (m.platform, m.alt, m.shift, key) {
            (true, false, false, "a") => {
                if idle {
                    self.selected = self.notes.by_id.keys().copied().collect();
                }
            }
            (true, false, false, "c") if idle => self.copy_selection(cx),
            (true, false, false, "x") if edit => cx.emit(RollEvent::Cut { ids: ids() }),
            (true, false, false, "v")
                if idle && self.editable() && !self.strip.clipboard.is_empty() =>
            {
                self.paste_controls(cx);
            }
            (true, false, false, "v") if idle && self.editable() && self.has_clipboard() => {
                cx.emit(RollEvent::Paste {
                    notes: self.clipboard.clone(),
                });
            }
            (true, false, false, "r") if edit => {
                cx.emit(RollEvent::Repeat {
                    ids: ids(),
                    grid: self.step(),
                });
            }
            (false, false, false, ";" | "；") if edit => {
                cx.emit(RollEvent::MoveToPlayhead { ids: ids() });
            }
            (true, false, false, "t") if edit => cx.emit(RollEvent::Split { ids: ids() }),
            (true, false, false, "j") if edit => cx.emit(RollEvent::Join { ids: ids() }),
            (true, false, false, "g") => self.grid.is_on = !self.grid.is_on,
            (true, false, false, "left" | "right" | "up" | "down") => {
                if idle {
                    self.zoom_key(key);
                }
            }
            (false, false, false, "left" | "right") => {
                if idle {
                    self.neighbor(key == "right");
                }
            }
            (false, false, false, "backspace" | "delete") => {
                if edit {
                    cx.emit(RollEvent::Delete { ids: ids() });
                }
            }
            (false, true, false, "left" | "right") => {
                if edit {
                    let ticks = if key == "left" {
                        -self.step()
                    } else {
                        self.step()
                    };
                    let l = self.limits();
                    if l.earliest + ticks >= 0 && l.latest + ticks <= MAX_TIME {
                        cx.emit(RollEvent::Move {
                            ids: ids(),
                            ticks,
                            keys: 0,
                        });
                    }
                }
            }
            (false, true, _, "up" | "down") => {
                if edit {
                    // The editor says why if a note has no room.
                    let semitones = if m.shift { 12 } else { 1 } * if key == "up" { 1 } else { -1 };
                    cx.emit(RollEvent::Transpose {
                        ids: ids(),
                        semitones,
                    });
                }
            }
            (false, false, false, "q") => {
                if edit {
                    cx.emit(RollEvent::Quantize {
                        ids: ids(),
                        grid: self.q_grid.unwrap_or_else(|| self.step()),
                        options: self.q,
                    });
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if widgets::is_window_system_key(&event.keystroke) {
            return;
        }
        if self.menu_key(event, window, cx) {
            return cx.stop_propagation();
        }
        let key = event.keystroke.key.as_str();
        let modifiers = as_mac(event.keystroke.modifiers);
        if (widgets::is_held(event, cx)
            && matches!(key, "q" | ";" | "；")
            && modifiers == Modifiers::default())
            || self.command(key, modifiers, cx)
        {
            cx.stop_propagation();
        }
    }

    fn zoom_key(&mut self, key: &str) {
        let factor = if matches!(key, "right" | "down") {
            1.25
        } else {
            0.8
        };
        if matches!(key, "left" | "right") {
            self.zoom_time_by(factor);
        } else {
            self.zoom_keys_by(factor as f32);
        }
    }

    fn zoom_time_by(&mut self, factor: f64) {
        let extent = self.extent();
        let tick = self
            .first_selected()
            .map_or(self.playhead, |n| (n.start + self.offset()) as f64);
        let x = [tick, self.playhead]
            .map(|t| self.viewport.x_of(t))
            .into_iter()
            .find(|x| (0.0..=extent.width).contains(x))
            .unwrap_or(extent.width / 2.0);
        self.viewport.zoom_at(x, factor, extent);
    }

    fn zoom_keys_by(&mut self, factor: f32) {
        let extent = self.extent();
        let heights = self.key_heights();
        let y = self
            .first_selected()
            .map(|n| self.viewport.y_of_track(row(n.key)))
            .filter(|y| (0.0..=extent.height).contains(y))
            .unwrap_or(extent.height / 2.0);
        self.viewport.zoom_rows_at(y, factor, extent, heights);
    }

    fn set_zoom_level(&mut self, axis: Axis, level: f32, cx: &mut Context<Self>) {
        let heights = self.key_heights();
        let mut levels = self.viewport.zoom_levels(heights.clone());
        match axis {
            Axis::Horizontal => levels.horizontal = level,
            Axis::Vertical => levels.vertical = level,
        }
        let (time, keys) = self.viewport.factors_to(levels, heights);
        match axis {
            Axis::Horizontal => self.zoom_time_by(time),
            Axis::Vertical => self.zoom_keys_by(keys),
        }
        cx.notify();
    }

    fn zoom_at(&mut self, p: Pt, factor: f64, cx: &mut Context<Self>) {
        let x = (p.x - self.areas.lanes.left()).into();
        self.viewport.zoom_at(x, factor, self.extent());
        cx.notify();
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.gesture.is_some() {
            return;
        }
        let paused = self
            .scrolled_at
            .is_none_or(|at| at.elapsed() > Duration::from_millis(150));
        if paused || event.touch_phase == TouchPhase::Started {
            self.scroll_zoom = widgets::wheel_zooms(event.modifiers);
        }
        self.scrolled_at = Some(Instant::now());
        let delta = event.delta.pixel_delta(px(20.0));
        let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
        let extent = self.extent();
        if self.scroll_zoom {
            let x = (event.position.x - self.areas.lanes.left()).into();
            self.viewport
                .zoom_by_way(x, widgets::wheel_zoom(event), extent);
        } else {
            self.viewport.pan(dx, dy, extent);
        }
        cx.notify();
    }
}

fn black(key: u8) -> bool {
    matches!(key % 12, 1 | 3 | 6 | 8 | 10)
}
