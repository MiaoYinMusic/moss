//! Window-local Sampler viewport and frame editing.
use super::*;
use crate::commands::{ZoomIn, ZoomOut, ZoomToFit, ZoomVerticalIn, ZoomVerticalOut};
use crate::widgets::editor_paint::{label, rect, vertical};
use crate::widgets::icons::{Icon, icon};
use gpui::{FocusHandle, HitboxBehavior, PinchEvent, ScrollEvent};
use moss_project_model::FileHash;
use moss_project_session::sampler::room_for_fade;
use std::cell::{Cell, OnceCell};

#[path = "slices.rs"]
pub(in crate::effect_panel) mod slices;

pub(in crate::effect_panel) const WIDTH: f64 = 838.;
const PAD: f32 = 20.;
/// With room below it for the row that cuts, or for the handles of a loop.
const HEIGHT: f32 = 120.;
const TALL: f32 = 156.;
const CUT_WIDTH: f32 = 106.;

/// The part of a file that a window shows, `WIDTH` points wide.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::effect_panel) struct View {
    pub(in crate::effect_panel) first: f64,
    pub(in crate::effect_panel) span: f64,
    pub(in crate::effect_panel) frames: u64,
    gain: f32,
    /// Of the wave on screen. It shrinks for the rows below it.
    height: f32,
}

impl View {
    pub(in crate::effect_panel) fn whole(frames: u64) -> Self {
        Self {
            first: 0.,
            span: frames as f64,
            frames,
            gain: 1.,
            height: HEIGHT,
        }
    }
    pub(in crate::effect_panel) fn is_whole(self) -> bool {
        self.span >= self.frames as f64
    }
    /// How many points a frame is from the left end.
    pub(in crate::effect_panel) fn along(self, frame: f64) -> f32 {
        ((frame - self.first) * WIDTH / self.span) as f32
    }
    /// The frame that is so many points from there.
    pub(in crate::effect_panel) fn frame_at(self, x: f32) -> f64 {
        self.first + f64::from(x) * self.span / WIDTH
    }
    fn x(self, frame: u64) -> f32 {
        PAD + self.along(frame as f64)
    }
    fn thumb(self) -> f64 {
        (WIDTH * self.span / self.frames as f64).max(14.)
    }
    pub(in crate::effect_panel) fn pan(&mut self, first: f64) {
        self.first = first.clamp(0., self.frames as f64 - self.span);
    }
    pub(in crate::effect_panel) fn zoom(&mut self, fraction: f64, factor: f64) {
        let old = self.span;
        self.span = (old / factor.max(0.01)).max(100.).min(self.frames as f64);
        self.pan(self.first + (old - self.span) * fraction.clamp(0., 1.));
    }
    fn fit(&mut self, z: Zone) {
        if !self.is_whole() {
            self.span = self.frames as f64;
            self.first = 0.;
        } else {
            self.span = ((z.end - z.start).max(100).min(self.frames)) as f64;
            self.pan((z.start as f64 + z.end as f64 - self.span) * 0.5);
        }
    }
}

#[derive(Default)]
pub(super) struct Wave {
    slices: slices::Slices,
    file: Cell<Option<FileHash>>,
    view: Cell<View>,
    left: Cell<Pixels>,
    focus: OnceCell<FocusHandle>,
    following: bool,
    wheel: Wheel,
}

/// Whether the wheel zooms. What a hand has begun goes on like that until it ends, also if the key
/// for it is up meanwhile.
#[derive(Clone, Copy, Default)]
pub(in crate::effect_panel) struct Wheel(Option<(std::time::Instant, bool)>);

impl Wheel {
    pub(in crate::effect_panel) fn zooms(&mut self, e: &ScrollEvent) -> bool {
        let zooms = match self.0 {
            Some((at, zooms))
                if at.elapsed().as_millis() < 150 && e.touch_phase != gpui::TouchPhase::Started =>
            {
                zooms
            }
            _ => widgets::wheel_zooms(e.modifiers),
        };
        self.0 = Some((std::time::Instant::now(), zooms));
        zooms
    }
}

impl Wave {
    fn change(&self, update: impl FnOnce(&mut View)) {
        let mut view = self.view.get();
        update(&mut view);
        self.view.set(view);
    }
    fn zoom(&self, x: Pixels, factor: f64) {
        let at = f64::from(f32::from(x - self.left.get())) / WIDTH;
        self.change(|v| v.zoom(at, factor));
    }
}

#[derive(Clone, Copy)]
pub(super) enum Handle {
    Marker(usize),
    Time(usize),
    Field(usize),
    Bar,
}
use Handle::*;

#[derive(Clone, Copy)]
pub(in crate::effect_panel) struct Trim {
    pub id: ZoneId,
    pub initial: Zone,
    pub preview: Zone,
    handle: Handle,
    origin: Pos,
    together: bool,
    shifting_set: bool,
    first: f64,
    /// Of its own file.
    frames: u64,
    has_old_loop: bool,
}

impl Trim {
    pub(super) fn new(id: ZoneId, z: Zone, handle: Handle, e: &MouseDownEvent) -> Self {
        Self {
            id,
            initial: z,
            preview: z,
            handle,
            origin: e.position,
            together: e.modifiers.alt,
            shifting_set: false,
            first: 0.,
            frames: 0,
            has_old_loop: false,
        }
    }
    /// What becomes of a sample if a hand moves one of its ends, or one of its loop, by so many
    /// frames. `together` takes the other end along.
    pub(in crate::effect_panel) fn moved(
        view: &ZoneView,
        end: usize,
        together: bool,
        delta: i64,
    ) -> Zone {
        let mut trim = Self {
            id: view.id,
            initial: view.zone,
            preview: view.zone,
            handle: Marker(end),
            origin: Pos::default(),
            together,
            shifting_set: false,
            first: 0.,
            frames: view.frames(),
            has_old_loop: view.has_old_loop(),
        };
        trim.shift(delta);
        trim.preview
    }

    fn shift(&mut self, delta: i64) {
        let frames = self.frames.max(self.initial.end);
        let mut z = self.initial;
        let shift = |n: u64| n.saturating_add_signed(delta);
        let pair = |a: u64, b: u64, low: u64, high: u64| {
            let length = b - a;
            let start = shift(a).clamp(low, high.saturating_sub(length).max(low));
            (start, start + length)
        };
        if self.together && matches!(self.handle, Marker(0 | 1)) {
            let (start, end) = pair(z.start, z.end, 0, frames);
            z.sustain = z
                .sustain
                .map(|(a, b)| (start + (a - z.start), start + (b - z.start)));
            z.start = start;
            z.end = end;
        } else {
            let (mut a, mut b) = z.sustain.unwrap_or((z.start, z.end));
            match self.handle {
                Marker(0) | Time(0) => z.start = shift(z.start).min(z.end - 1),
                Marker(1) | Time(_) => z.end = shift(z.end).min(frames).max(z.start + 1),
                Marker(2 | 3) if self.together => (a, b) = pair(a, b, z.start, z.end),
                Marker(2) => a = shift(a).clamp(z.start, b - 1),
                Marker(3) => b = shift(b).clamp(a + 1, z.end),
                _ => z.crossfade = z.crossfade.saturating_add_signed(delta.saturating_neg()),
            }
            if z.sustain.is_some() {
                a = a.clamp(z.start, z.end - 1);
                b = b.clamp(a + 1, z.end);
                z.crossfade = z.crossfade.min((b - a) / 2);
                if !self.has_old_loop {
                    z.crossfade = z.crossfade.min(room_for_fade(frames, (a, b)));
                }
                z.sustain = Some((a, b));
            }
        }
        self.preview = z;
    }

    /// What was dragged, on a zone that somebody else may have changed meanwhile.
    /// The zone stays as it is now if both do not go together.
    fn onto(self, now: Zone) -> Zone {
        fn pick<T: PartialEq>(before: T, after: T, now: T) -> T {
            if before == after { now } else { after }
        }
        let (a, b) = (self.initial, self.preview);
        let zone = Zone {
            file: now.file,
            root: pick(a.root, b.root, now.root),
            keys: pick(a.keys, b.keys, now.keys),
            velocities: pick(a.velocities, b.velocities, now.velocities),
            start: pick(a.start, b.start, now.start),
            end: pick(a.end, b.end, now.end),
            sustain: pick(a.sustain, b.sustain, now.sustain),
            crossfade: pick(a.crossfade, b.crossfade, now.crossfade),
            reverse: now.reverse,
            gain_db: pick(a.gain_db, b.gain_db, now.gain_db),
            pan: pick(a.pan, b.pan, now.pan),
            cents: pick(a.cents, b.cents, now.cents),
            choke: pick(a.choke, b.choke, now.choke),
        };
        if zone.valid() { zone } else { now }
    }

    fn field(&mut self, i: usize, d: f64) {
        let shift = |n: u8| n.saturating_add_signed(d.round() as i8).min(127);
        let mut z = self.initial;
        match i {
            0 => z.root = shift(z.root),
            1 => z.keys.0 = shift(z.keys.0).min(z.keys.1),
            2 => z.keys.1 = shift(z.keys.1).max(z.keys.0),
            3 => z.velocities.0 = shift(z.velocities.0).clamp(1, z.velocities.1),
            4 => z.velocities.1 = shift(z.velocities.1).max(z.velocities.0),
            5 => z.gain_db = (z.gain_db + d * 0.25).clamp(-96., 24.),
            6 => z.pan = (z.pan + d * 0.01).clamp(-1., 1.),
            7 => z.cents = (z.cents + d).clamp(-1200., 1200.),
            _ => z.choke = shift(z.choke),
        }
        self.preview = z;
    }
}

/// The lowest and the highest sample of these frames.
pub(in crate::effect_panel) fn column(view: &ZoneView, from: f64, to: f64) -> (f32, f32) {
    if let Some(samples) = &view.samples
        && to - from < 256.
    {
        let start = (from as usize).min(samples.len() / 2);
        let end = (to.ceil() as usize).clamp(start, samples.len() / 2);
        return samples[start * 2..end * 2]
            .iter()
            .fold((0f32, 0f32), |(lo, hi), &s| (lo.min(s), hi.max(s)));
    }
    let Some(peaks) = &view.peaks else {
        return (0., 0.);
    };
    let ratio = peaks.frames() as f64 / view.frames() as f64;
    peaks.range(
        peaks.level_for(((to - from) * ratio) as usize),
        (from * ratio) as usize..(to * ratio).ceil() as usize,
    )
}

impl ZoneView {
    /// On its button. What cannot be read here does not come later either.
    pub(in crate::effect_panel) fn label(&self) -> String {
        match self.state {
            FileState::Ready | FileState::Unsupported(_) => self.name.clone(),
            FileState::Damaged => t!("Damaged").into(),
            _ => t!("Waiting").into(),
        }
    }

    /// Of its whole file, or as many as one knows of it.
    pub(in crate::effect_panel) fn frames(&self) -> u64 {
        self.samples
            .as_ref()
            .map_or_else(
                || {
                    self.peaks
                        .as_ref()
                        .map_or(self.zone.end, |p| p.frames() as u64)
                },
                |data| data.len() as u64 / 2,
            )
            .max(self.zone.end)
    }
}

fn columns(view: &ZoneView, v: View) -> impl Iterator<Item = (f32, f32)> {
    let frame = move |i: usize| v.first + i as f64 * v.span / WIDTH;
    (0..WIDTH as usize).map(move |i| column(view, frame(i), frame(i + 1)))
}

impl Panel {
    pub(super) fn move_trim(&mut self, pos: Pos, w: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &mut self.selection.trim else {
            return;
        };
        let wave = &mut self.selection.wave;
        let mut v = wave.view.get();
        let dx = f64::from(f32::from(pos.x - t.origin.x));
        let dy = f64::from(f32::from(t.origin.y - pos.y));
        match t.handle {
            Marker(_) => {
                let x = f64::from(f32::from(pos.x - wave.left.get()));
                let over = x - x.clamp(8., WIDTH - 8.);
                let before = v.first;
                v.pan(v.first + over.clamp(-40., 40.) * v.span / WIDTH);
                wave.view.set(v);
                if v.first != before && !wave.following {
                    wave.following = true;
                    cx.on_next_frame(w, |p, w, cx| {
                        p.selection.wave.following = false;
                        if p.selection
                            .trim
                            .is_some_and(|t| matches!(t.handle, Marker(_)))
                        {
                            p.move_trim(w.mouse_position(), w, cx);
                            cx.notify();
                        }
                    });
                }
                t.shift((dx * v.span / WIDTH + v.first - t.first).round() as i64);
            }
            Field(i) => t.field(i, dy),
            Time(_) => t.shift((dy * (v.span / WIDTH).max(1.)).round() as i64),
            Bar => wave.change(|v| {
                let travel = WIDTH - v.thumb();
                if travel > 0. {
                    v.pan(t.first + dx * (v.frames as f64 - v.span) / travel);
                }
            }),
        }
    }

    pub(super) fn begin_trim(&mut self, mut trim: Trim, w: &mut Window, cx: &mut Context<Self>) {
        let wave = &self.selection.wave;
        if trim.together && matches!(trim.handle, Marker(0 | 1)) {
            let set = self.visible_slices(trim.id, cx);
            if set.len() > 1 {
                trim.shifting_set = true;
                trim.initial.start = set[0].1.start;
                trim.initial.end = set.last().unwrap().1.end;
                trim.initial.sustain = None;
                trim.preview = trim.initial;
            }
        }
        trim.first = wave.view.get().first;
        trim.frames = wave.view.get().frames;
        let view = self.data.zones.iter().find(|view| view.id == trim.id);
        trim.has_old_loop = view.is_some_and(ZoneView::has_old_loop);
        self.selection.trim = Some(trim);
        wave.focus.get().unwrap().focus(w, cx);
        cx.notify();
    }

    pub(in crate::effect_panel) fn has_sample_drag(&self) -> bool {
        self.selection.trim.is_some() || self.slice_dragging()
    }

    pub(in crate::effect_panel) fn give_up_sample_drag(&mut self, cx: &mut Context<Self>) -> bool {
        if self.slice_dragging() {
            self.cancel_slice(cx);
        } else if let Some(trim) = self.selection.trim.take() {
            self.selection.wave.change(|v| v.pan(trim.first));
        } else {
            return false;
        }
        cx.notify();
        true
    }

    fn time_field(&self, view: &ZoneView, z: Zone, i: usize, cx: &Context<Self>) -> Div {
        let (title, n) = [
            (t!("Start"), z.start),
            (t!("End"), z.end),
            (t!("Length"), z.end - z.start),
        ][i];
        let id = view.id;
        let field = 60000 + i as u16;
        let precision = if self.selection.wave.view.get().span < 0.1 * SAMPLE_RATE {
            6
        } else {
            3
        };
        let text = format!("{:.*}", precision, n as f64 / SAMPLE_RATE);
        let width = 878. / if z.sustain.is_some() { 4. } else { 3. };
        let area = area(10. + i as f32 * width, 251., width, 26.)
            .debug_selector(move || format!("precision-{i}-{precision}"));
        if let Some(editor) = self.parameters.read(cx).editor(field) {
            return area.child(editor);
        }
        area.child(
            centered()
                .relative()
                .rounded(px(4.))
                .gap(px(7.))
                .child(div().text_color(theme::text_dim()).child(title))
                .child(format!("{text} s"))
                .size_full()
                .cursor(CursorStyle::ResizeUpDown)
                .debug_selector(move || format!("sample-time-{i}"))
                .id(("sample-time", i))
                .hover(|s| s.bg(theme::control_hover()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |p, e: &MouseDownEvent, w, cx| {
                        let trim = Trim::new(id, z, Time(i), e);
                        if e.click_count != 2 {
                            p.begin_trim(trim, w, cx);
                            return;
                        }
                        p.open_field(
                            field,
                            (n as f64 / SAMPLE_RATE).to_string(),
                            w,
                            cx,
                            move |p, input, cx| {
                                let Ok(seconds) =
                                    input.trim().trim_end_matches('s').trim().parse::<f64>()
                                else {
                                    return false;
                                };
                                if !seconds.is_finite() || seconds < 0. {
                                    return false;
                                }
                                // As it is now. Somebody else may have changed it.
                                let Some(view) = p.data.zones.iter().find(|s| s.id == id) else {
                                    return true;
                                };
                                let now = view.zone;
                                let n = [now.start, now.end, now.end - now.start][i];
                                let mut change = Trim {
                                    initial: now,
                                    preview: now,
                                    frames: view.frames(),
                                    ..trim
                                };
                                change.shift((seconds * SAMPLE_RATE).round() as i64 - n as i64);
                                if change.preview != now {
                                    cx.emit(PanelEvent::Zone(id, change.preview));
                                }
                                true
                            },
                        );
                        cx.notify();
                    }),
                ),
        )
    }

    pub(super) fn waveform(&self, view: &ZoneView, z: Zone, cx: &Context<Self>) -> Div {
        let id = view.id;
        let wave = &self.selection.wave;
        let set = self.visible_slices(id, cx);
        let frames = view.frames().max(set.last().map_or(0, |s| s.1.end));
        let mut range = z;
        if !set.is_empty() {
            range.start = set[0].1.start;
            range.end = set.last().unwrap().1.end;
            range.sustain = None;
        }
        // Slices often fill the file. Then the chosen one is worth a closer look.
        let near = if range.start == 0 && range.end == frames {
            z
        } else {
            range
        };
        if wave.file.replace(Some(z.file)) != Some(z.file) || wave.view.get().frames != frames {
            wave.view.set(View::whole(frames));
        }
        let mut v = wave.view.get();
        v.height = if z.sustain.is_some() || self.slicing(id, cx) {
            HEIGHT
        } else {
            TALL
        };
        let focus = wave.focus.get_or_init(|| cx.focus_handle());
        let mut root = area(0., 42., 898., 277.)
            .track_focus(focus)
            .on_key_down(cx.listener(|p, e: &gpui::KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && p.give_up_sample_drag(cx) {
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|p, _: &ZoomIn, w, cx| {
                p.selection.wave.zoom(w.mouse_position().x, 1.25);
                cx.notify();
            }))
            .on_action(cx.listener(|p, _: &ZoomOut, w, cx| {
                p.selection.wave.zoom(w.mouse_position().x, 0.8);
                cx.notify();
            }))
            .on_action(cx.listener(move |p, _: &ZoomToFit, _, cx| {
                p.selection.wave.change(|v| v.fit(near));
                cx.notify();
            }))
            .on_action(cx.listener(|p, _: &ZoomVerticalIn, _, cx| {
                p.selection
                    .wave
                    .change(|v| v.gain = (v.gain * 1.25).min(1000.));
                cx.notify();
            }))
            .on_action(cx.listener(|p, _: &ZoomVerticalOut, _, cx| {
                p.selection
                    .wave
                    .change(|v| v.gain = (v.gain * 0.8).max(0.01));
                cx.notify();
            }));
        let mut display = self.sample_display(view, range, v, cx);
        if !set.is_empty() {
            display = self.slice_row(display, view, &set, v, cx);
        }
        display = Self::markers(display, id, range, v, &set, cx);
        let thumb = v.thumb();
        let x = (WIDTH - thumb) * v.first / (frames as f64 - v.span).max(1.);
        display = display.child(
            area(PAD, 197., WIDTH as f32, 10.)
                .rounded(px(5.))
                .bg(theme::control())
                .child(
                    area(x as f32, 0., thumb as f32, 10.)
                        .rounded(px(5.))
                        .bg(theme::text_dim())
                        .debug_selector(|| "sample-bar".into())
                        .cursor(CursorStyle::ResizeLeftRight)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |p, e: &MouseDownEvent, w, cx| {
                                p.begin_trim(Trim::new(id, z, Bar, e), w, cx);
                            }),
                        ),
                ),
        );
        root = root.child(area(10., 251., 878., 26.).rounded(px(5.)).bg(theme::card()));
        if z.sustain.is_some() {
            root = root.child(
                area(668.5, 251., 219.5, 26.)
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(7.))
                    .child(div().text_color(theme::text_dim()).child(t!("Fade")))
                    .child(t!(
                        "{length} ms",
                        length = format_args!("{:.0}", z.crossfade as f64 / SAMPLE_RATE * 1000.)
                    )),
            );
        }
        let cut = t!("Cut into slices");
        // Slices that are there, and the Slice mode, show the tools anyway.
        let optional = self.value(2040, cx) != 2. && self.pieces(id).len() < 2;
        display = display.children(optional.then(|| {
            (div().absolute().top_0().right(px(2.)))
                .min_w(px(CUT_WIDTH))
                .h(px(18.))
                .text_size(px(11.))
                .child(
                    named(button(cut, !set.is_empty()), "sampler-Slice".into(), cut).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |p, _, _, cx| {
                            p.toggle_slices(id);
                            cx.notify();
                        }),
                    ),
                )
        }));
        for i in 0..3 {
            root = root.child(self.time_field(view, z, i, cx));
        }
        for (i, (key, text, shape)) in [
            ("sample-height", t!("Fit height"), Icon::ZoomVertical),
            ("sample-zoom", t!("Range / All"), Icon::ZoomHorizontal),
        ]
        .into_iter()
        .enumerate()
        {
            let data = view.clone();
            root = root.child(
                area(824. + 34. * i as f32, 0., 30., 26.).child(
                    widgets::findable(
                        centered()
                            .relative()
                            .rounded(px(5.))
                            .cursor_pointer()
                            .child(icon(
                                shape,
                                18.,
                                if i == 1 && v.span < frames as f64 {
                                    theme::accent()
                                } else {
                                    theme::text()
                                },
                            )),
                        key,
                        text,
                    )
                    .size_full()
                    .id(key)
                    .tooltip(widgets::tip(text))
                    .aria_label(text)
                    .hover(|s| s.bg(theme::control_hover()))
                    .debug_selector(move || key.into())
                    .accessibility_id(key)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |p, _, w, cx| {
                            let wave = &p.selection.wave;
                            wave.focus.get().unwrap().focus(w, cx);
                            wave.change(|v| {
                                if i == 1 {
                                    v.fit(near)
                                } else {
                                    let peak = columns(&data, *v)
                                        .fold(0f32, |m, (a, b)| m.max(a.abs()).max(b.abs()));
                                    v.gain = if peak > 0. { 1. / peak } else { 1. };
                                }
                            });
                            cx.notify();
                        }),
                    ),
                ),
            );
        }
        root.child(display)
    }

    fn sample_display(&self, view: &ZoneView, z: Zone, v: View, cx: &Context<Self>) -> Div {
        let data = view.clone();
        let slices: Vec<_> = if self.slicing(view.id, cx) {
            vec![]
        } else {
            self.data
                .zones
                .iter()
                .filter(|s| s.id != view.id && s.zone.file == z.file)
                .map(|s| s.zone.start)
                .collect()
        };
        let panel = cx.entity();
        let drawing = canvas(
            |b, w, _| w.insert_hitbox(b, HitboxBehavior::Normal),
            move |b, hit, w, cx| {
                panel.read(cx).selection.wave.left.set(b.left() + px(PAD));
                let target = panel.clone();
                w.on_mouse_event(move |e: &PinchEvent, phase, w, cx| {
                    if phase.bubble() && hit.should_handle_scroll(w) {
                        target.update(cx, |p, cx| {
                            if p.selection.trim.is_none() && !p.slice_dragging() {
                                p.selection.wave.zoom(e.position.x, 1. + f64::from(e.delta));
                                cx.notify();
                            }
                        });
                    }
                });
                paint_wave(w, cx, b, &data, v, z, &slices);
            },
        )
        .size_full();
        let mut display = area(10., 34., 878., 209.)
            .rounded(px(6.))
            .bg(theme::lcd())
            .child(drawing)
            .on_scroll(cx.listener(|p, e: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                if p.selection.trim.is_some() || p.slice_dragging() {
                    return;
                }
                let wave = &mut p.selection.wave;
                if wave.wheel.zooms(e) {
                    let way = f64::from(widgets::wheel_zoom(e));
                    wave.zoom(e.position.x, (way * 0.01).exp());
                } else {
                    let delta = e.delta.pixel_delta(px(20.));
                    wave.change(|v| {
                        v.pan(v.first - f64::from(f32::from(delta.x)) * v.span / WIDTH)
                    });
                }
                cx.notify();
            }));
        if view.samples.is_none() && view.peaks.is_none() {
            let percent = |v| format!("{:.0}", 100. * v);
            let status = match view.state {
                FileState::Downloading(v) => {
                    t!("Receiving sample   {percent}%", percent = percent(v))
                }
                FileState::OnDisk => t!("Loading sample   {percent}%", percent = 0),
                FileState::Loading(v) => t!("Loading sample   {percent}%", percent = percent(v)),
                FileState::Damaged => t!("Unreadable sample · Load another file").into(),
                FileState::Unsupported(reason) => widgets::words::text("", reason).into(),
                _ => t!("Waiting for sample · This zone is silent").into(),
            };
            display = display.child(area(100., 70., 678., 22.).text_center().child(status));
        }
        display
    }

    fn markers(
        mut display: Div,
        id: ZoneId,
        z: Zone,
        v: View,
        set: &[(ZoneId, Zone)],
        cx: &Context<Self>,
    ) -> Div {
        let below = 18. + v.height;
        let mut markers = vec![
            (z.start, t!("Start"), "▶", below),
            (z.end, t!("End"), "◀", below),
        ];
        if let Some((a, b)) = z.sustain {
            markers.extend([
                (a, t!("Loop In"), "▶", below + 19.),
                (b, t!("Loop Out"), "◀", below + 19.),
                (b - z.crossfade, t!("Fade"), "F", below + 38.),
            ]);
        }
        for (handle, &(at, title, glyph, y)) in markers.iter().enumerate() {
            let x = v.x(at);
            if !(PAD..=PAD + WIDTH as f32).contains(&x) {
                continue;
            }
            let color = if handle < 2 {
                theme::accent()
            } else {
                theme::cycle()
            };
            let left = match handle {
                0 | 2 => x - 18.,
                1 | 3 => x,
                _ => x - 9.,
            };
            // When lines coincide, give each one a section of the line.
            let near = |m: &&(u64, &str, &str, f32)| (v.x(m.0) - x).abs() < 7.;
            let rows = markers.iter().filter(near).count();
            let row = markers[..handle].iter().filter(near).count();
            let h = v.height / rows as f32;
            let top = 18. + row as f32 * h;
            let (id, z) = Self::marker_target(set, id, z, handle);
            let press = cx.listener(move |p, e: &MouseDownEvent, w, cx| {
                p.begin_trim(Trim::new(id, z, Marker(handle), e), w, cx)
            });
            display = display
                .child(area(x, top, 1., h).bg(color))
                .child(
                    area(x - 3., top, 7., h)
                        .debug_selector(move || format!("sample-line-{handle}"))
                        .cursor(CursorStyle::ResizeLeftRight)
                        .on_mouse_down(MouseButton::Left, press),
                )
                .child(
                    widgets::findable(area(left, y, 18., 18.), format!("sample-{handle}"), title)
                        .rounded(px(3.))
                        .bg(color)
                        .text_color(theme::on(color))
                        .flex()
                        .justify_center()
                        .items_center()
                        .text_size(px(11.))
                        .child(glyph)
                        .cursor(CursorStyle::ResizeLeftRight)
                        .debug_selector(move || format!("sample-{handle}"))
                        .id(("sample", handle))
                        .tooltip(widgets::tip(title))
                        .accessibility_id(format!("sample-{handle}"))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |p, e: &MouseDownEvent, w, cx| {
                                p.begin_trim(Trim::new(id, z, Marker(handle), e), w, cx);
                            }),
                        ),
                );
        }
        display
    }
}

fn paint_wave(
    w: &mut Window,
    cx: &mut App,
    b: Rect,
    data: &ZoneView,
    v: View,
    z: Zone,
    slices: &[u64],
) {
    let half = v.height / 2.;
    let top = b.top() + px(18.);
    let y = top + px(half);
    let bottom = y + px(half);
    let x = |n| b.left() + px(v.x(n).clamp(PAD, PAD + WIDTH as f32));
    let shade = |w: &mut Window, a, b, color| {
        if x(a) < x(b) {
            rect(
                w,
                Rect::from_corners(point(x(a), top), point(x(b), bottom)),
                color,
            );
        }
    };
    shade(w, z.start, z.end, theme::accent_soft());
    if let Some((a, b)) = z.sustain {
        shade(w, a, b, theme::cycle().opacity(0.13));
    }
    for (i, (lo, hi)) in columns(data, v).enumerate() {
        let height = |s: f32| px((s * v.gain).clamp(-1., 1.) * (half - 1.));
        vertical(
            w,
            b.left() + px(PAD + i as f32),
            y - height(hi),
            y - height(lo) + px(1.),
            theme::accent(),
        );
    }
    for &n in slices {
        if (PAD..=PAD + WIDTH as f32).contains(&v.x(n)) {
            vertical(w, x(n), top, bottom, theme::text_dim());
        }
    }
    let seconds = v.span / SAMPLE_RATE;
    let step = 10f64.powf((seconds / 9.).log10().floor());
    let step = [1., 2., 5., 10.]
        .into_iter()
        .map(|k| k * step)
        .find(|&step| step >= seconds / 9.)
        .unwrap_or(seconds);
    let decimals = (-step.log10().floor()).max(0.) as usize;
    for i in 0..10 {
        let t = ((v.first / SAMPLE_RATE / step).ceil() + i as f64) * step;
        let offset = (t * SAMPLE_RATE - v.first) * WIDTH / v.span;
        if offset > WIDTH - 70. - f64::from(CUT_WIDTH) {
            break;
        }
        let at = b.left() + px(PAD + offset as f32);
        vertical(w, at, top - px(5.), top, theme::text_dim());
        label(
            w,
            cx,
            format!("{t:.decimals$} s"),
            at + px(3.),
            top - px(9.),
            theme::text_dim(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampler_panel_resolves_neighbouring_frames_inside_one_peak_block() {
        let mut samples = vec![0.; 96000];
        samples[24000 * 2] = 0.25;
        samples[24001 * 2 + 1] = -0.75;
        let mut peaks = moss_project_session::Peaks::new();
        peaks.append(&samples).unwrap();
        let data = ZoneView {
            analysis: None,
            tempo: (120., false),
            id: ZoneId::from_raw(1),
            zone: Zone::new(FileHash([1; 32]), 48000),
            bounce: false,
            release: Some(true),
            turn_of: None,
            name: String::new(),
            samples: Some(samples.into()),
            peaks: Some(peaks.into()),
            state: FileState::Ready,
        };
        assert_eq!(column(&data, 24000., 24001.), (0., 0.25));
        assert_eq!(column(&data, 24001., 24002.), (-0.75, 0.));
        let mut v = View::whole(48000);
        v.zoom(0.5, 1000.);
        assert_eq!((v.first, v.span), (23950., 100.));
        assert_eq!(columns(&data, v).nth(419), Some((0., 0.25)));
    }
}
