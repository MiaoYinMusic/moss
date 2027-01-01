//! Slice controls and pending edits belong to this window.
use super::*;
use moss_project_model::{
    FileHash, MIN_SLICE, SliceEdit, SliceMapping, free_slice_keys, slice_mapping, slice_set,
};
use moss_project_session::SliceBy;

pub(in crate::effect_panel) type Piece = (ZoneId, Zone);

#[derive(Default)]
pub(in crate::effect_panel::instrument) struct Slices {
    open: Option<ZoneId>,
    settings: Settings,
    drag: Option<DragSlice>,
    /// Cut this one when its hits are known.
    waiting: Option<(ZoneId, FileHash)>,
    notice: String,
}

/// What cuts a sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::effect_panel) enum Way {
    Manual,
    Hits,
    Beats,
    Equal,
}

/// How a window cuts a sample. The song has only the slices.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::effect_panel) struct Settings {
    pub(in crate::effect_panel) way: Way,
    pub(in crate::effect_panel) sensitivity: u8,
    pub(in crate::effect_panel) count: usize,
    pub(in crate::effect_panel) division: usize,
    /// None for that of the file or of the song.
    pub(in crate::effect_panel) bpm: Option<f64>,
    pub(in crate::effect_panel) first: u8,
    pub(in crate::effect_panel) mapping: SliceMapping,
    pub(in crate::effect_panel) key: u8,
}

/// What comes of settings: what the song has to do, and what a person reads about it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::effect_panel) struct Cut {
    pub(in crate::effect_panel) edit: Option<SliceEdit>,
    pub(in crate::effect_panel) notice: String,
    /// The hits of the file are still to come.
    pub(in crate::effect_panel) waits: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            way: Way::Manual,
            sensitivity: 70,
            count: 8,
            division: 2,
            bpm: None,
            first: 36,
            mapping: SliceMapping::Chromatic,
            key: 36,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Control {
    Sensitivity,
    Count,
    Tempo,
    First,
    Key,
    Border,
}
use Control::*;

struct DragSlice {
    id: ZoneId,
    field: Control,
    left: Option<ZoneId>,
    origin: Pos,
    initial: Settings,
    current: Settings,
    at: u64,
    moved: bool,
}

impl Settings {
    /// With what the slices say of them by themselves.
    pub(in crate::effect_panel) fn of(mut self, set: &[Piece], view: &ZoneView) -> Self {
        self.key = view.zone.root;
        if set.len() > 1 || set[0].1.keys == (set[0].1.root, set[0].1.root) {
            self.first = set[0].1.root;
            if set.len() > 1
                && let Some(map) = slice_mapping(set, self.mapping)
            {
                self.mapping = map;
            }
        }
        if set.len() > 1 {
            self.count = set.len();
        }
        self
    }

    /// Cuts the sample again, or with `remap` gives other keys to the slices that are there. Next
    /// to other samples the first key can move.
    pub(in crate::effect_panel) fn cut(
        &mut self,
        set: &[Piece],
        view: &ZoneView,
        zones: &[ZoneView],
        remap: bool,
    ) -> Cut {
        let mut cut = Cut::default();
        let is_damaged = view.state == FileState::Damaged;
        if !remap && self.way == Way::Hits && (view.analysis.is_none() || is_damaged) {
            cut.notice = match view.state {
                FileState::Damaged => String::new(),
                FileState::Unsupported(_) => t!("Can't be read yet").into(),
                _ => {
                    cut.waits = true;
                    t!("Waiting for hits…").into()
                }
            };
            return cut;
        }
        match self.cuts(set, view, remap) {
            Ok((frames, limited)) => {
                if limited {
                    cut.notice = t!("Kept strongest hits").into()
                }
                let others = others(zones, set);
                match free_slice_keys(&others, frames.len() + 1, self.first, self.mapping) {
                    // A person who turns First Key may want to layer samples.
                    Some(key) if !remap => self.first = key,
                    Some(key) if key == self.first => {}
                    _ => cut.notice = t!("Shares keys with others").into(),
                }
                cut.edit = Some(SliceEdit::Cut(frames, self.first, self.mapping));
            }
            Err(why) => cut.notice = why,
        }
        cut
    }

    /// The slices that `cut` would make. None if it makes none.
    fn preview(
        mut self,
        set: &[Piece],
        view: &ZoneView,
        zones: &[ZoneView],
        remap: bool,
    ) -> Option<Vec<Piece>> {
        match self.cut(set, view, zones, remap).edit? {
            SliceEdit::Cut(frames, first, map) => Some(cut_at(set, view.id, frames, first, map)),
            _ => None,
        }
    }

    fn cuts(self, set: &[Piece], view: &ZoneView, remap: bool) -> Result<(Vec<u64>, bool), String> {
        let capacity = self.mapping.keys(self.first).len();
        let start = set[0].1.start;
        let end = set.last().unwrap().1.end;
        let existing: Vec<_> = set.iter().skip(1).map(|s| s.1.start).collect();
        let by = if remap {
            SliceBy::Frames(&existing)
        } else {
            match self.way {
                Way::Manual => SliceBy::Frames(&existing),
                Way::Equal => SliceBy::Equal(self.count),
                Way::Beats => SliceBy::Beats(
                    SliceBy::DIVISIONS[self.division],
                    self.bpm.unwrap_or(view.tempo.0),
                ),
                Way::Hits => SliceBy::Transients(
                    view.analysis.as_deref().ok_or(t!("No hits yet"))?,
                    self.sensitivity,
                ),
            }
        };
        by.borders(start, end, capacity).map_err(|e| match e {
            moss_project_model::EditError::SliceLimit(n) => {
                t!("Only {count} fit through G8", count = n)
            }
            _ => widgets::words::say(&e.to_string()),
        })
    }

    fn set(&mut self, field: Control, input: &str) -> bool {
        let input = input.trim();
        let number = input.parse::<usize>().ok();
        match field {
            Key | First => {
                let Some(key) = (0..=127).find(|&k| {
                    key_name(k).eq_ignore_ascii_case(&input.replace('#', "♯"))
                        || number == Some(k as usize)
                }) else {
                    return false;
                };
                if field == Key {
                    self.key = key
                } else {
                    self.first = key
                }
            }
            Count => {
                if let Some(n @ 2..=128) = number {
                    self.count = n
                } else {
                    return false;
                }
            }
            Sensitivity => {
                if let Some(n @ 0..=100) = number {
                    self.sensitivity = n as u8
                } else {
                    return false;
                }
            }
            Tempo => {
                if let Ok(n) = input.parse::<f64>()
                    && (1.0..=1000.).contains(&n)
                {
                    self.bpm = Some(n)
                } else {
                    return false;
                }
            }
            Border => return false,
        }
        true
    }
}

/// The slices that [`SliceEdit::Cut`] makes. All of them have the name of this one, because the
/// song gives them names of their own.
pub(in crate::effect_panel) fn cut_at(
    set: &[Piece],
    id: ZoneId,
    mut frames: Vec<u64>,
    first: u8,
    map: SliceMapping,
) -> Vec<Piece> {
    let mut z = set[0].1;
    frames.push(set[set.len() - 1].1.end);
    let pieces = frames.into_iter().zip(map.keys(first)).map(|(end, key)| {
        z.end = end;
        z.root = key;
        let piece = (id, z);
        z.start = end;
        piece
    });
    pieces.collect()
}

fn others(zones: &[ZoneView], set: &[Piece]) -> Vec<Zone> {
    let others = zones.iter().filter(|s| set.iter().all(|p| p.0 != s.id));
    others.map(|s| s.zone).collect()
}

impl Panel {
    pub(super) fn pieces(&self, id: ZoneId) -> Vec<Piece> {
        slice_set(id, self.data.zones.iter().map(|s| (s.id, s.zone)))
    }
    pub(in crate::effect_panel::instrument) fn slicing(&self, id: ZoneId, cx: &App) -> bool {
        self.value(2040, cx) == 2.
            || self.selection.wave.slices.open == Some(id)
            || self.pieces(id).len() > 1
    }
    pub(in crate::effect_panel) fn cancel_hidden_cut(&mut self, cx: &App) {
        let selected = self
            .selection
            .zone
            .or_else(|| self.data.zones.first().map(|z| z.id));
        if let Some((id, file)) = self.selection.wave.slices.waiting
            && (selected != Some(id)
                || !self.slicing(id, cx)
                || !self
                    .data
                    .zones
                    .iter()
                    .any(|s| s.id == id && s.zone.file == file))
        {
            self.selection.wave.slices.waiting = None;
            self.selection.wave.slices.notice.clear();
        }
        let drag = self.selection.wave.slices.drag.as_ref();
        if drag.is_some_and(|d| !self.slicing(d.id, cx)) {
            self.selection.wave.slices.drag = None;
        }
    }

    /// Neither the next key nor the hits that come are for a sample any more.
    pub(in crate::effect_panel) fn stop_waiting(&mut self, cx: &mut Context<Self>) {
        self.selection.learn = None;
        let slices = &mut self.selection.wave.slices;
        if slices.waiting.take().is_some() {
            slices.notice.clear();
        }
        self.forget_cut(cx);
        cx.notify();
    }

    pub(in crate::effect_panel::instrument) fn toggle_slices(&mut self, id: ZoneId) {
        let state = &mut self.selection.wave.slices;
        self.selection.learn = None;
        state.waiting = None;
        state.open = (state.open != Some(id)).then_some(id);
        state.notice.clear();
    }
    pub(in crate::effect_panel::instrument) fn slice_dragging(&self) -> bool {
        self.selection.wave.slices.drag.is_some()
    }
    pub(super) fn cancel_slice(&mut self, cx: &mut Context<Self>) {
        self.selection.wave.slices.drag = None;
        self.finish_waiting_for_hits(cx);
    }
    /// A failed read ends the wait. Cutting waits for the drag to end.
    fn finish_waiting_for_hits(&mut self, cx: &mut Context<Self>) {
        let slices = &self.selection.wave.slices;
        if let Some((id, _)) = slices.waiting
            && let Some(view) = self.data.zones.iter().find(|s| s.id == id)
        {
            if view.state == FileState::Damaged {
                let slices = &mut self.selection.wave.slices;
                slices.waiting = None;
                slices.notice.clear();
            } else if slices.drag.is_none()
                && (view.analysis.is_some() || matches!(view.state, FileState::Unsupported(_)))
            {
                let settings = self.settings(&self.pieces(id), view);
                self.apply_settings(id, settings, None, cx);
            }
        }
    }
    fn settings(&self, set: &[Piece], view: &ZoneView) -> Settings {
        let state = &self.selection.wave.slices;
        if let Some(d) = &state.drag {
            return d.current;
        }
        state.settings.of(set, view)
    }
    fn apply_settings(
        &mut self,
        id: ZoneId,
        mut settings: Settings,
        field: Option<Control>,
        cx: &mut Context<Self>,
    ) {
        let set = self.pieces(id);
        let Some(view) = self.data.zones.iter().find(|z| z.id == id) else {
            return;
        };
        let state = &mut self.selection.wave.slices;
        state.notice.clear();
        state.waiting = None;
        if field == Some(Key) {
            cx.emit(PanelEvent::Slice(id, SliceEdit::Key(settings.key)));
        } else if field.is_some() || settings.way != Way::Manual {
            let cut = settings.cut(&set, view, &self.data.zones, field == Some(First));
            state.waiting = cut.waits.then_some((id, view.zone.file));
            state.notice = cut.notice;
            if let Some(edit) = cut.edit {
                cx.emit(PanelEvent::Slice(id, edit));
            }
        }
        state.settings = settings;
        cx.notify();
    }

    pub(in crate::effect_panel::instrument) fn drag_slice(&mut self, pos: Pos) {
        let wave = &mut self.selection.wave;
        let Some(d) = &mut wave.slices.drag else {
            return;
        };
        let dx = f32::from(pos.x - d.origin.x);
        let dy = f32::from(d.origin.y - pos.y);
        d.moved |= dx.abs() + dy.abs() >= 1.;
        let delta = dy.round() as i16;
        let shift = |k: u8| (i16::from(k) + delta).clamp(0, 127) as u8;
        let s = d.initial;
        match d.field {
            Key => d.current.key = shift(s.key),
            First => d.current.first = shift(s.first),
            Sensitivity => {
                d.current.sensitivity = (s.sensitivity as f32 + dx + dy).clamp(0., 100.) as u8
            }
            Count => {
                d.current.count = (s.count as i16 + delta)
                    .clamp(2, s.mapping.keys(s.first).len().max(2) as i16)
                    as usize
            }
            Tempo => d.current.bpm = Some((s.bpm.unwrap_or(120.) + f64::from(dy)).clamp(1., 1000.)),
            Border => {
                let v = wave.view.get();
                let set = slice_set(d.id, self.data.zones.iter().map(|s| (s.id, s.zone)));
                if let Some(i) = set.iter().position(|s| s.0 == d.id)
                    && i > 0
                {
                    let low = set[i - 1].1.start + MIN_SLICE;
                    let high = set[i].1.end.saturating_sub(MIN_SLICE);
                    if low <= high {
                        d.at = (set[i].1.start as f64 + f64::from(dx) * v.span / WIDTH)
                            .round()
                            .clamp(low as f64, high as f64) as u64;
                    }
                }
            }
        }
    }
    pub(in crate::effect_panel::instrument) fn release_slice(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.selection.wave.slices.drag.take()
            && d.moved
        {
            if d.field == Border {
                cx.emit(PanelEvent::Slice(d.id, SliceEdit::Move(d.at)))
            } else {
                self.apply_settings(d.id, d.current, Some(d.field), cx)
            }
        }
        self.finish_waiting_for_hits(cx);
    }
    pub(super) fn visible_slices(&self, id: ZoneId, cx: &App) -> Vec<Piece> {
        let mut set = self.pieces(id);
        if set.len() < 2
            && self.value(2040, cx) != 2.
            && self.selection.wave.slices.open != Some(id)
        {
            return vec![];
        }
        if let Some(t) = self.selection.trim {
            for (zone, z) in &mut set {
                if t.together && matches!(t.handle, Marker(0 | 1)) {
                    let delta = t.preview.start as i64 - t.initial.start as i64;
                    z.start = z.start.saturating_add_signed(delta);
                    z.end = z.end.saturating_add_signed(delta);
                } else if *zone == t.id {
                    *z = t.preview;
                }
            }
        }
        if let Some(d) = &self.selection.wave.slices.drag {
            match d.field {
                Border => {
                    if let Some(i) = set.iter().position(|s| s.0 == d.id)
                        && i > 0
                    {
                        set[i - 1].1.end = d.at;
                        set[i].1.start = d.at;
                    }
                }
                Key => {
                    for (zone, z) in &mut set {
                        if *zone == id {
                            z.root = d.current.key
                        } else if z.root == d.current.key {
                            z.root = d.initial.key
                        }
                    }
                }
                _ => {
                    let zones = &self.data.zones;
                    if let Some(view) = zones.iter().find(|s| s.id == id)
                        && let Some(new) = d.current.preview(&set, view, zones, d.field == First)
                    {
                        set = new;
                    }
                }
            }
        }
        set
    }
    pub(super) fn marker_target(set: &[Piece], id: ZoneId, z: Zone, handle: usize) -> Piece {
        if set.is_empty() {
            return (id, z);
        }
        if handle == 0 {
            set[0]
        } else {
            *set.last().unwrap()
        }
    }
    pub(in crate::effect_panel::instrument) fn finish_trim(&self, t: Trim, cx: &mut Context<Self>) {
        let Some(now) = self.data.zones.iter().find(|s| s.id == t.id) else {
            return;
        };
        if t.together && matches!(t.handle, Marker(0 | 1)) {
            let set = self.pieces(t.id);
            if set.len() > 1 {
                let delta = t.preview.start as i64 - t.initial.start as i64;
                let room = now.frames().saturating_sub(set.last().unwrap().1.end);
                let shift = delta.clamp(-(set[0].1.start as i64), room as i64);
                if shift != 0 {
                    cx.emit(PanelEvent::Slice(t.id, SliceEdit::Shift(shift)));
                }
                return;
            }
        }
        let zone = t.onto(now.zone);
        if zone != now.zone {
            cx.emit(PanelEvent::Zone(t.id, zone))
        }
    }
    /// After the zones have changed, also by somebody else.
    pub(in crate::effect_panel) fn zones_changed(&mut self, cx: &mut Context<Self>) {
        let is_gone = |id| self.data.zones.iter().all(|s| s.id != id);
        let slices = &self.selection.wave.slices;
        let no_drag = slices.drag.as_ref().is_some_and(|d| {
            is_gone(d.id)
                || d.left.is_some_and(|left| {
                    !self
                        .pieces(d.id)
                        .windows(2)
                        .any(|pair| pair[0].0 == left && pair[1].0 == d.id)
                })
        });
        let no_trim = self
            .selection
            .trim
            .is_some_and(|t| is_gone(t.id) || (t.shifting_set && self.pieces(t.id).len() < 2));
        if no_drag {
            self.selection.wave.slices.drag = None;
        }
        if no_trim {
            self.selection.trim = None;
        }
        self.cancel_hidden_cut(cx);
        self.finish_waiting_for_hits(cx);
    }
    pub(super) fn slice_row(
        &self,
        mut display: Div,
        view: &ZoneView,
        set: &[Piece],
        v: View,
        cx: &Context<Self>,
    ) -> Div {
        let id = view.id;
        let state = &self.selection.wave.slices;
        let settings = self.settings(set, view);
        let right = PAD + WIDTH as f32;
        let previewing = state
            .drag
            .as_ref()
            .is_some_and(|d| !matches!(d.field, Border | Key));
        let mut last_button = -14.;
        for (index, &(zone, z)) in set.iter().enumerate() {
            let x = v.x(z.start).max(PAD);
            let end = v.x(z.end).min(right);
            if end <= x {
                continue;
            }
            let mut target = area(x, 18., end - x, HEIGHT)
                .debug_selector(move || format!("slice-area-{index}"))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |p, e: &MouseDownEvent, _, cx| {
                        if e.click_count == 1 {
                            let dx =
                                f64::from(f32::from(e.position.x - p.selection.wave.left.get()));
                            let at = (v.first + dx * v.span / WIDTH).round() as u64;
                            if at >= z.start + MIN_SLICE && at <= z.end.saturating_sub(MIN_SLICE) {
                                p.selection.wave.slices.settings.way = Way::Manual;
                                p.selection.wave.slices.notice.clear();
                                cx.emit(PanelEvent::Slice(
                                    zone,
                                    SliceEdit::Insert(at, settings.mapping),
                                ));
                            }
                        }
                    }),
                );
            let selected =
                zone == id && (!previewing || (z.start..z.end).contains(&view.zone.start));
            if selected {
                target = target.bg(theme::accent().opacity(0.18))
            }
            if end - x >= 34. {
                target = target.child(
                    area(5., 0., end - x - 5., 16.)
                        .text_size(px(11.))
                        .child(key_name(z.root)),
                )
            }
            display = display.child(target);
            let mid = (x + end) * 0.5;
            if mid - last_button >= 14. && mid >= PAD + 7. && mid <= right - 7. {
                last_button = mid;
                display = display.child(
                    area(mid - 7., 139., 14., 16.).child(
                        named(button("▶", selected), format!("slice-play-{index}"), "▶")
                            .text_size(px(11.))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |p, _, _, cx| {
                                    p.select_zone(zone, cx);
                                    p.selection.held = Some(zone);
                                    cx.emit(PanelEvent::Preview(zone, true));
                                    cx.notify();
                                }),
                            ),
                    ),
                );
            }
        }
        for (index, &(zone, z)) in set.iter().enumerate().skip(1) {
            let left = set[index - 1].0;
            let x = v.x(z.start);
            if !(PAD..=right).contains(&x) {
                continue;
            }
            display = display.child(
                area(x - 3., 18., 7., HEIGHT).child(
                    named(div(), format!("slice-line-{index}"), t!("Border"))
                        .cursor(CursorStyle::ResizeLeftRight)
                        .child(area(3., 0., 1., HEIGHT).bg(theme::text()))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |p, e: &MouseDownEvent, w, cx| {
                                let wave = &mut p.selection.wave;
                                wave.focus.get().unwrap().focus(w, cx);
                                if e.click_count == 2 {
                                    wave.slices.drag = None;
                                    wave.slices.settings.way = Way::Manual;
                                    cx.emit(PanelEvent::Slice(zone, SliceEdit::Join));
                                } else {
                                    wave.slices.drag = Some(DragSlice {
                                        id: zone,
                                        field: Border,
                                        left: Some(left),
                                        origin: e.position,
                                        initial: settings,
                                        current: settings,
                                        at: z.start,
                                        moved: false,
                                    });
                                }
                                cx.notify();
                            }),
                        ),
                ),
            );
        }

        let row = |x, width| area(x, 160., width, 29.).text_size(px(11.));
        let ways = [
            (75., Way::Hits, n!("Transients")),
            (49., Way::Beats, n!("Beats")),
            (48., Way::Equal, n!("Equal")),
            (59., Way::Manual, n!("By hand")),
        ];
        // A long word takes the room that the others leave.
        let ways = ways.map(|(width, way, name)| {
            let label = name.look_up();
            let button = named(
                button(label, settings.way == way),
                format!("slice-{}", name.0),
                label,
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |p, _, _, cx| {
                    p.apply_settings(id, Settings { way, ..settings }, None, cx);
                }),
            );
            div().flex_basis(px(width)).h_full().child(button)
        });
        display = display.child(row(5., 240.).flex().gap(px(3.)).children(ways));
        let mut fields = vec![
            (444., 101., First, n!("First Key"), key_name(settings.first)),
            (648., 80., Key, n!("Key"), key_name(settings.key)),
        ];
        match settings.way {
            Way::Manual => {
                display = display.child(
                    row(253., 185.)
                        .flex()
                        .items_center()
                        .child(t!("Click waveform to split")),
                )
            }
            Way::Equal => fields.push((249., 190., Count, n!("Parts"), settings.count.to_string())),
            Way::Hits => fields.push((
                249.,
                190.,
                Sensitivity,
                n!("Sensitivity"),
                settings.sensitivity.to_string(),
            )),
            Way::Beats => {
                let division = SliceBy::DIVISIONS[settings.division];
                display = display.child(
                    row(249., 55.).child(
                        named(button(division, false), "slice-division".into(), division)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |p, _, _, cx| {
                                    let division =
                                        (settings.division + 1) % SliceBy::DIVISIONS.len();
                                    p.apply_settings(
                                        id,
                                        Settings {
                                            division,
                                            ..settings
                                        },
                                        None,
                                        cx,
                                    );
                                }),
                            ),
                    ),
                );
                let source = if settings.bpm.is_some() {
                    n!("BPM")
                } else if view.tempo.1 {
                    n!("File BPM")
                } else {
                    n!("Project BPM")
                };
                fields.push((
                    307.,
                    132.,
                    Tempo,
                    source,
                    format!("{:.2}", settings.bpm.unwrap_or(view.tempo.0)),
                ));
            }
        }
        let custom =
            set.len() > 1 && slice_mapping(set, settings.mapping).is_none() && state.drag.is_none();
        let mapping = match settings.mapping {
            _ if custom => t!("Custom"),
            SliceMapping::Chromatic => t!("Chromatic"),
            SliceMapping::White => t!("White" as piano),
            SliceMapping::Black => t!("Black" as piano),
        };
        display = display.child(
            row(549., 95.).child(
                named(
                    button(format!("{mapping} ▾"), false),
                    "slice-map".into(),
                    mapping,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |p, _, _, cx| {
                        use SliceMapping::*;
                        let mapping = if custom {
                            Chromatic
                        } else {
                            match settings.mapping {
                                Chromatic => White,
                                White => Black,
                                Black => Chromatic,
                            }
                        };
                        p.apply_settings(
                            id,
                            Settings {
                                mapping,
                                ..settings
                            },
                            Some(First),
                            cx,
                        );
                    }),
                ),
            ),
        );
        for (x, width, field, title, text) in fields {
            let field_id = 61000 + field as u16;
            if let Some(editor) = self.parameters.read(cx).editor(field_id) {
                display = display.child(row(x, width).child(editor));
                continue;
            }
            let mut control = button(format!("{}  {text}", title.look_up()), false)
                .relative()
                .size_full()
                .cursor(CursorStyle::ResizeUpDown);
            if field == Sensitivity {
                control = control
                    .child(
                        area(0., 26., width * f32::from(settings.sensitivity) / 100., 3.)
                            .bg(theme::accent()),
                    )
                    .cursor(CursorStyle::ResizeLeftRight)
            }
            let bpm = view.tempo.0;
            display = display.child(row(x, width).child(
                named(control, format!("slice-{}", title.0), text.clone()).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |p, e: &MouseDownEvent, w, cx| {
                        if e.click_count == 2 {
                            p.open_field(field_id, text.clone(), w, cx, move |p, input, cx| {
                                // Somebody else may have changed the slices meanwhile.
                                let Some(view) = p.data.zones.iter().find(|s| s.id == id) else {
                                    return true;
                                };
                                let mut next = p.settings(&p.pieces(id), view);
                                if !next.set(field, input) {
                                    return false;
                                }
                                p.apply_settings(id, next, Some(field), cx);
                                true
                            });
                        } else {
                            let wave = &mut p.selection.wave;
                            wave.focus.get().unwrap().focus(w, cx);
                            let mut initial = settings;
                            if field == Tempo {
                                initial.bpm.get_or_insert(bpm);
                            }
                            wave.slices.drag = Some(DragSlice {
                                id,
                                field,
                                left: None,
                                origin: e.position,
                                initial,
                                current: initial,
                                at: 0,
                                moved: false,
                            });
                        }
                        cx.notify();
                    }),
                ),
            ));
        }
        let count = t!(set.len(), "{n} slice" | "{n} slices");
        let (text, tip) = if settings.way == Way::Hits && view.state == FileState::Damaged {
            (
                t!("Damaged"),
                t!("The audio file is damaged. Restore a complete copy."),
            )
        } else {
            let text = state.notice.split(". ").next().unwrap_or_default();
            let text = text.split_inclusive('。').next().unwrap_or_default();
            (text, state.notice.as_str())
        };
        display.child(
            row(733., 142.)
                .line_height(px(14.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .child(count)
                .when(!text.is_empty(), |d| {
                    d.child(
                        div()
                            .id("slice-notice")
                            .debug_selector(|| "slice-notice".into())
                            .max_w_full()
                            .truncate()
                            .child(text.to_owned())
                            .tooltip(widgets::tip(tip.to_owned())),
                    )
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effect_panel::tests::{change_zones, click, sliced_panel};

    #[gpui::test]
    fn sampler_panel_does_not_wait_for_a_sample_that_cannot_be_read(cx: &mut gpui::TestAppContext) {
        let (view, cx) = sliced_panel(cx);
        change_zones(&view, cx, |zones| {
            for zone in zones {
                zone.samples = None;
                zone.state = FileState::Unsupported("Audio files can't be read on Linux yet.");
            }
        });
        click(cx, "slice-Transients");
        cx.read(|cx| {
            let panel = view.read(cx).get(7).unwrap().panel.read(cx);
            let slices = &panel.selection.wave.slices;
            assert_eq!(slices.notice, "Can't be read yet");
            assert_eq!(slices.waiting, None);
            assert_eq!(panel.data.zones[0].label(), "Test.wav");
        });
    }

    #[gpui::test]
    fn sampler_panel_says_when_the_sample_is_damaged(cx: &mut gpui::TestAppContext) {
        let (view, cx) = sliced_panel(cx);
        change_zones(&view, cx, |zones| {
            for zone in zones {
                zone.samples = None;
                zone.state = FileState::Damaged;
            }
        });
        click(cx, "slice-Transients");
        assert!(cx.debug_bounds("slice-notice").is_some());
        cx.read(|cx| {
            let panel = view.read(cx).get(7).unwrap().panel.read(cx);
            let slices = &panel.selection.wave.slices;
            assert_eq!(panel.data.zones[1].label(), "Damaged");
            assert_eq!(slices.waiting, None);
        });
    }

    #[gpui::test]
    fn sampler_panel_stops_waiting_for_hits_when_the_read_fails(cx: &mut gpui::TestAppContext) {
        use moss_project_session::{Analysis, Transient};

        let (view, cx) = sliced_panel(cx);
        change_zones(&view, cx, |zones| {
            for zone in zones {
                zone.samples = None;
                zone.state = FileState::Loading(0.);
            }
        });
        click(cx, "slice-Transients");
        cx.read(|cx| {
            let panel = view.read(cx).get(7).unwrap().panel.read(cx);
            let zone = &panel.data.zones[1];
            let slices = &panel.selection.wave.slices;
            assert_eq!(zone.label(), "Waiting");
            assert_eq!(slices.waiting, Some((zone.id, zone.zone.file)));
        });
        let mut events = cx.events(&view);
        change_zones(&view, cx, |zones| {
            for zone in zones {
                zone.state = FileState::Damaged;
            }
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("slice-notice").is_some());
        cx.read(|cx| {
            let panel = view.read(cx).get(7).unwrap().panel.read(cx);
            let slices = &panel.selection.wave.slices;
            assert_eq!(panel.data.zones[1].label(), "Damaged");
            assert_eq!(slices.waiting, None);
        });
        assert!(events.try_recv().is_err());

        change_zones(&view, cx, |zones| {
            let samples: Arc<[f32]> = vec![0.; 96_000].into();
            let analysis = Arc::new(Analysis {
                mode: moss_project_model::FlexMode::Slicing,
                transients: vec![Transient {
                    frame: 30_000,
                    loudest: 30_000,
                    strength: 1.,
                }],
            });
            for zone in zones {
                zone.samples = Some(samples.clone());
                zone.analysis = Some(analysis.clone());
                zone.state = FileState::Ready;
            }
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("slice-notice").is_none());
        assert!(events.try_recv().is_err());
    }

    #[gpui::test]
    fn sampler_panel_does_not_cut_a_replacement_sample(cx: &mut gpui::TestAppContext) {
        use moss_project_session::{Analysis, Transient};

        let (view, cx) = sliced_panel(cx);
        let mut events = cx.events(&view);
        click(cx, "slice-Transients");
        assert!(cx.debug_bounds("slice-notice").is_some());
        let analysis = std::sync::Arc::new(Analysis {
            mode: moss_project_model::FlexMode::Slicing,
            transients: vec![Transient {
                frame: 30_000,
                loudest: 30_000,
                strength: 1.,
            }],
        });
        change_zones(&view, cx, |zones| {
            // Every slice, so that they are still one sample.
            for zone in zones {
                zone.zone.file = moss_project_model::FileHash([2; 32]);
                zone.analysis = Some(analysis.clone());
            }
        });
        cx.run_until_parked();
        assert!(events.try_recv().is_err());
        assert!(cx.debug_bounds("slice-notice").is_none());
    }
}
