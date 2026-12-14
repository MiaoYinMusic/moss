//! One canvas for the ruler, the waveforms, the hits and the flex markers.
use super::*;
use crate::commands::{
    DeleteSelection, Quantize, SelectAll, ToggleFlex, ToggleSnap, ZoomIn, ZoomOut, ZoomToFit,
    ZoomVerticalIn, ZoomVerticalOut, hint,
};
use crate::editor_paint::{label, paint_lines, paint_tag, rect, vertical};
use crate::icons::Icon;
use crate::musical_time::Position;
use crate::theme;
use gpui::{
    Action, ContentMask, CursorStyle, Div, FontWeight, HitboxBehavior, Hsla, MouseUpEvent,
    PinchEvent, Render, Stateful, canvas, div, fill,
};
use moss_model::SAMPLE_RATE;

/// One press of a zoom key, as in the tracks area.
const ZOOM_STEP: f64 = 1.25;
/// Two hits that are closer together on the screen get one line.
const MIN_GAP: f32 = 4.0;
/// The part of a marker that looks like something to hold.
const HANDLE: f32 = 7.0;

pub fn mode_name(mode: FlexMode) -> &'static str {
    match mode {
        FlexMode::Slicing => "Slicing",
        FlexMode::Polyphonic => "Polyphonic",
    }
}

impl AudioEditor {
    fn on<A: Action>(
        cx: &Context<Self>,
        run: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> impl Fn(&A, &mut Window, &mut App) + 'static {
        cx.listener(move |editor, _: &A, _, cx| run(editor, cx))
    }
}

impl Render for AudioEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.watching_focus {
            self.watching_focus = true;
            cx.on_blur(&self.focus, window, |editor, _, cx| editor.cancel(cx))
                .detach();
            cx.observe_window_activation(window, |editor, window, cx| {
                if !window.is_window_active() {
                    editor.cancel(cx);
                }
            })
            .detach();
        }
        let view = cx.entity();
        let drawing = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hit, window, cx| {
                view.update(cx, |editor, cx| {
                    editor.prepare(bounds);
                    let is_hovered = hit.is_hovered(window);
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        editor.paint(bounds, is_hovered, window, cx);
                    });
                    if let Some(cursor) = editor.cursor(window) {
                        window.set_cursor_style(cursor, &hit);
                    }
                });
                let (target, area) = (view.clone(), hit.clone());
                window.on_mouse_event(move |e: &PinchEvent, phase, w, cx| {
                    if phase.bubble() && area.should_handle_scroll(w) {
                        target.update(cx, |editor, cx| {
                            if editor.gesture.is_none() {
                                editor.zoom_at(e.position, 1.0 + f64::from(e.delta), cx);
                            }
                        });
                    }
                });
                let (target, area) = (view.clone(), hit.clone());
                window.on_mouse_event(move |e: &ScrollEvent, phase, w, cx| {
                    if phase.bubble() && area.should_handle_scroll(w) {
                        target.update(cx, |editor, cx| editor.scroll(e, cx));
                    }
                });
                // A drag goes on outside of the editor.
                let target = view.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() {
                        target.update(cx, |editor, cx| editor.moved(e, cx));
                    }
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() && e.button == MouseButton::Left {
                        view.update(cx, Self::release);
                    }
                });
            },
        )
        .size_full();
        let nothing = match &self.content {
            None => Some("Select an audio region to edit it."),
            Some(c) if c.regions.is_empty() => Some("There is no audio on this track yet."),
            Some(_) => None,
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::panel())
            .text_color(theme::text())
            .text_size(px(12.0))
            .key_context("AudioEditor")
            .track_focus(&self.focus)
            .border_1()
            .border_color(theme::border())
            .focus(|s| s.border_color(theme::focus()))
            .on_key_down(cx.listener(Self::key_down))
            // Over a region, these are about the marker and the view in here.
            .when(self.marker.is_some() && self.gesture.is_none(), |view| {
                view.on_action(Self::on::<DeleteSelection>(cx, Self::delete_marker))
            })
            .when(self.content.is_some(), |view| {
                view.on_action(Self::on::<SelectAll>(cx, |_, cx| {
                    cx.emit(AudioEvent::SelectAll);
                }))
                .on_action(Self::on::<ToggleFlex>(cx, |_, cx| {
                    cx.emit(AudioEvent::ToggleFlex);
                }))
            })
            .when(self.selected_regions().next().is_some(), |view| {
                view.on_action(Self::on::<Quantize>(cx, Self::quantize))
            })
            .on_action(Self::on::<ToggleSnap>(cx, |editor, cx| {
                editor.grid.is_on = !editor.grid.is_on;
                cx.notify();
            }))
            .on_action(Self::on::<ZoomToFit>(cx, |editor, cx| {
                editor.fit();
                cx.notify();
            }))
            .on_action(Self::on::<ZoomIn>(cx, |e, cx| e.zoom_by(ZOOM_STEP, cx)))
            .on_action(Self::on::<ZoomOut>(cx, |e, cx| {
                e.zoom_by(1.0 / ZOOM_STEP, cx);
            }))
            .on_action(Self::on::<ZoomVerticalIn>(cx, |e, cx| {
                e.zoom_waves_by(ZOOM_STEP as f32, cx);
            }))
            .on_action(Self::on::<ZoomVerticalOut>(cx, |e, cx| {
                e.zoom_waves_by(1.0 / ZOOM_STEP as f32, cx);
            }))
            .child(self.toolbar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .debug_selector(|| "audio-editor".into())
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::press))
                    .relative()
                    .child(drawing)
                    .children(nothing.map(|text| {
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(theme::text_dim())
                            .child(text)
                    })),
            )
    }
}

impl AudioEditor {
    fn toolbar(&self, cx: &Context<Self>) -> Div {
        let c = self.content.as_ref();
        let region = self.selected_regions().next();
        let mut selected: Vec<_> = self.selected_regions().map(|r| r.clip.id).collect();
        let is_comp = selected.len() > 1;
        selected.sort_unstable();
        selected.dedup();
        let caption = match (c, selected.len()) {
            (None, _) => "No Region Selected".to_owned(),
            (Some(c), 0) => c.name.clone(),
            (Some(c), 1) if is_comp => c.name.clone(),
            (Some(_), 1) => region.map(|r| r.name.clone()).unwrap_or_default(),
            (Some(c), count) => format!("{} · {count} regions selected", c.name),
        };
        let mode = c.and_then(|c| c.mode);
        let modes = [FlexMode::Slicing, FlexMode::Polyphonic].map(|choice| {
            let name = mode_name(choice);
            let row = ui::menu_row(format!("flex-{name}"), name, mode == Some(choice));
            row.on_click(cx.listener(move |editor, _, _, cx| {
                editor.menu = None;
                cx.emit(AudioEvent::SetMode(choice));
                cx.notify();
            }))
        });
        let snaps = Snap::ALL.map(|snap| {
            let name = snap.label();
            let row = ui::menu_row(format!("audio-{name}"), name, self.grid.snap == snap);
            row.on_click(cx.listener(move |editor, _, _, cx| {
                editor.grid.snap = snap;
                editor.grid.is_on = true;
                editor.menu = None;
                cx.notify();
            }))
        });
        let flex = ui::icon_button("audio-flex", "Flex", Icon::Flex, mode.is_some())
            .tooltip(ui::tip(hint::<ToggleFlex>()))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(AudioEvent::ToggleFlex)));
        let snap = ui::icon_button("audio-snap", "Snap", Icon::Snap, self.grid.is_on)
            .tooltip(ui::tip(hint::<ToggleSnap>()))
            .on_click(cx.listener(|editor, _, _, cx| {
                editor.grid.is_on = !editor.grid.is_on;
                cx.notify();
            }));
        let mode_name = mode.map_or("Off", mode_name);
        ui::toolbar()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|editor, _, window, cx| editor.focus.focus(window, cx)),
            )
            .child(
                ui::close("audio-close").on_click(cx.listener(|editor, _, _, cx| {
                    editor.cancel(cx);
                    cx.emit(AudioEvent::Close);
                })),
            )
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .child("Audio"),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(4.0))
                    .h(px(16.0))
                    .rounded_full()
                    .bg(region.map_or(theme::control(), |r| r.colors.wave)),
            )
            .child(
                div()
                    .id("audio-caption")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme::text_dim())
                    .child(caption.clone())
                    .tooltip(ui::tip(caption)),
            )
            .when(c.is_some(), |bar| {
                let mode = self.menu_button(Menu::Mode, "audio-mode", mode_name, modes, cx);
                bar.child(ui::group().child(flex).child(mode))
            })
            .child(ui::group().child(snap).child(self.menu_button(
                Menu::Snap,
                "audio-menu",
                self.grid.snap.label(),
                snaps,
                cx,
            )))
    }

    fn menu_button<const N: usize>(
        &self,
        menu: Menu,
        id: &'static str,
        label: &'static str,
        rows: [Stateful<Div>; N],
        cx: &Context<Self>,
    ) -> Div {
        let is_open = self.menu == Some(menu);
        let button = ui::menu_button(id, label, is_open);
        let button = button.on_click(cx.listener(move |editor, _, _, cx| {
            editor.menu = (!is_open).then_some(menu);
            cx.notify();
        }));
        let close = cx.listener(|editor, _: &MouseDownEvent, _, cx| {
            editor.menu = None;
            cx.notify();
        });
        div()
            .relative()
            .child(button)
            .when(is_open, |button| button.child(ui::menu_below(rows, close)))
    }

    fn cursor(&self, window: &Window) -> Option<CursorStyle> {
        let p = window.mouse_position();
        if self.gesture.is_some() {
            return Some(CursorStyle::ResizeLeftRight);
        }
        let marker = self
            .region_at(p)
            .filter(|region| self.is_selected(region.clip.id))
            .and_then(|region| self.marker_at(region, p));
        marker.map(|_| CursorStyle::ResizeLeftRight)
    }

    // ---- drawing -----------------------------------------------------------

    fn paint(&self, bounds: Rect, is_hovered: bool, window: &mut Window, cx: &mut App) {
        rect(window, bounds, theme::window());
        let Some(c) = &self.content else { return };
        let Areas { ruler, lane } = self.areas;
        rect(window, ruler, theme::bar());
        let grid = (&self.viewport, &self.grid);
        paint_lines(ruler, lane.bottom(), grid.0, grid.1, &c.bars, window, cx);
        let pixel = px(1.0 / window.scale_factor());
        let mut painted = px(f32::NEG_INFINITY);
        for region in &c.regions {
            let left = self.x(region.clip.start as f64);
            let right = self.x(region.until() as f64);
            // Of many pieces on one pixel, one is enough.
            let is_tiny = right - left < pixel && (right - painted).abs() < pixel;
            if right <= lane.left() || left >= lane.right() || is_tiny {
                continue;
            }
            self.paint_region(region, window, cx);
            painted = right;
        }
        if is_hovered && self.gesture.is_none() && self.menu.is_none() {
            self.paint_hint(window);
        }
        let playhead = match self.gesture.as_ref().map(|g| &g.drag) {
            Some(Drag::Seek(tick)) => *tick as f64,
            _ => self.playhead,
        };
        let x = window.pixel_snap(self.x(playhead));
        if x >= lane.left() && x < lane.right() {
            let top = ruler.center().y;
            vertical(window, x, top, lane.bottom(), theme::playhead());
            crate::timeline_paint::paint_playhead_handle(point(x, ruler.bottom()), window);
        }
        self.paint_drag(c, bounds, window, cx);
    }

    fn paint_region(&self, region: &AudioRegion, window: &mut Window, cx: &mut App) {
        let (clip, colors) = (&region.clip, region.colors);
        let map = self.map(region);
        let lane = self.areas.lane;
        let until = region.until();
        let mut markers = &[][..];
        let period = region.period.max(1);
        let from = self.tick(lane.left()) as Ticks;
        let to = self.tick(lane.right()).ceil() as Ticks;
        let mut pass = (from - clip.start).max(0) / period * period;
        while clip.start + pass < until.min(to) {
            let is_first = pass == 0;
            let [start, end] = [clip.start, clip.end().min(until - pass)];
            let left = self.x((start + pass) as f64).max(lane.left());
            let right = self.x((end + pass) as f64).min(lane.right());
            if left < right {
                let body = Rect::from_corners(
                    point(left, self.waves().top()),
                    point(right, lane.bottom()),
                );
                // What a loop repeats can only be changed in its first pass.
                let strength = if is_first { 1.0 } else { 0.45 };
                let mut color = colors.body;
                if self.is_selected(clip.id) {
                    color.l += 0.04;
                }
                rect(window, body, color.opacity(strength));
                self.paint_tints(region, &map, pass, body, window);
                let ink = colors.wave.opacity(strength);
                self.paint_wave(region, &map, pass, body, ink, window);
                if period != clip.length {
                    self.paint_title(region, start + pass, end + pass, window, cx);
                }
                if is_first {
                    self.paint_hits(region, &map, body, window);
                    if self.flex_is_on() {
                        markers = region.markers(&map, self.heard(region, 0, body));
                    }
                }
            }
            pass += period;
        }
        if period == clip.length {
            self.paint_title(region, clip.start, until, window, cx);
        }
        self.paint_markers(region, markers, window);
    }

    /// The part of a region that is in sight in one pass of its loop.
    fn heard(&self, region: &AudioRegion, pass: Ticks, body: Rect) -> (f64, f64) {
        let at = |x| region.heard_at(self.tick(x) - pass as f64);
        (at(body.left()), at(body.right()))
    }

    fn paint_title(
        &self,
        region: &AudioRegion,
        start: Ticks,
        until: Ticks,
        window: &mut Window,
        cx: &mut App,
    ) {
        let lane = self.areas.lane;
        let left = self.x(start as f64).max(lane.left());
        let right = self.x(until as f64).min(lane.right());
        if left >= right {
            return;
        }
        let colors = region.colors;
        let (color, name) = match self.is_selected(region.clip.id) {
            true => (theme::selected(colors.wave), theme::on(theme::text())),
            false => (theme::under_text(colors.title), theme::text()),
        };
        let bounds = Rect::from_corners(
            point(left, lane.top()),
            // A gap keeps it apart from the next one.
            point((right - px(1.0)).max(left), self.waves().top()),
        );
        rect(window, bounds, color);
        if bounds.size.width < px(2.0 * 6.0) {
            return;
        }
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let (x, y) = (left + px(6.0), bounds.center().y);
            label(window, cx, region.name.clone(), x, y, name);
        });
    }

    /// Yellow where the sound is squeezed, blue where it is stretched.
    fn paint_tints(
        &self,
        region: &AudioRegion,
        map: &FlexMap,
        pass: Ticks,
        body: Rect,
        window: &mut Window,
    ) {
        let (from, to) = self.heard(region, pass, body);
        // Also the markers on both sides of what is in sight.
        let all = map.points();
        let start = all.partition_point(|point| point.heard_at as f64 <= from);
        let end = all.partition_point(|point| (point.heard_at as f64) < to);
        let near = &all[start.saturating_sub(1)..(end + 1).min(all.len())];
        for pair in near.windows(2) {
            let [from, to] = [pair[0], pair[1]];
            let change = (to.heard_at - from.heard_at) as f32 / (to.frame - from.frame) as f32;
            let octaves = change.log2();
            if octaves.abs() < 0.01 {
                continue;
            }
            let color = match octaves > 0.0 {
                true => theme::mute(),
                false => theme::cycle(),
            };
            let x = |point: FlexPoint| {
                self.x(region.tick_of(map, point.frame) + pass as f64)
                    .clamp(body.left(), body.right())
            };
            let part = Rect::from_corners(point(x(from), body.top()), point(x(to), body.bottom()));
            let strength = 0.10 + 0.20 * octaves.abs().min(1.0);
            rect(window, part, color.opacity(strength));
        }
    }

    fn paint_wave(
        &self,
        region: &AudioRegion,
        map: &FlexMap,
        pass: Ticks,
        body: Rect,
        ink: Hsla,
        window: &mut Window,
    ) {
        let pixel = px(1.0 / window.scale_factor());
        let middle = body.center().y;
        let scale = body.size.height * 0.5 * self.wave_zoom;
        // The middle line shows where there is silence.
        let line = Rect::new(point(body.left(), middle), size(body.size.width, pixel));
        rect(window, line, ink);
        let frame = |x: Pixels| map.frame_at(region.heard_at(self.tick(x) - pass as f64));
        let mut x = window.pixel_snap(body.left());
        let mut from = frame(x);
        while x < body.right() {
            let to = frame(x + pixel);
            let (low, high) = region.range(from, to);
            let top = (middle - scale * high).max(body.top());
            let bottom = (middle - scale * low).min(body.bottom());
            if bottom - top > pixel {
                let column = Rect::new(point(x, top), size(pixel, bottom - top));
                window.paint_quad(fill(column, ink));
            }
            x += pixel;
            from = to;
        }
    }

    /// Dashed lines, so that they differ from markers.
    fn paint_hits(&self, region: &AudioRegion, map: &FlexMap, body: Rect, window: &mut Window) {
        let mut last = px(f32::NEG_INFINITY);
        let is_marker = |frame: i64| {
            let points = map.points();
            let there = points.binary_search_by_key(&frame, |point| point.frame);
            self.flex_is_on() && there.is_ok()
        };
        for hit in region.hits(map, self.heard(region, 0, body)) {
            if is_marker(hit) {
                continue;
            }
            let x = window.pixel_snap(self.x(region.tick_of(map, hit)));
            if (x - last).abs() < px(MIN_GAP) {
                continue;
            }
            last = x;
            let mut y = body.top();
            while y < body.bottom() {
                let end = (y + px(4.0)).min(body.bottom());
                vertical(window, x, y, end, theme::text().opacity(0.4));
                y += px(8.0);
            }
        }
    }

    fn paint_markers(&self, region: &AudioRegion, markers: &[FlexPoint], window: &mut Window) {
        let mut last = px(f32::NEG_INFINITY);
        for marker in markers {
            let heard = marker.heard_at as f64;
            let tick = region.clip.tick_of_frame(&region.recording, heard);
            let is_chosen = self.marker == Some((region.clip.id, marker.frame));
            let color = match is_chosen {
                true => theme::accent(),
                false => theme::text(),
            };
            let x = self.x(tick);
            if is_chosen || x - last >= px(1.0) {
                self.paint_marker(tick, color, window);
                last = x;
            }
        }
    }

    fn paint_marker(&self, tick: f64, color: Hsla, window: &mut Window) {
        let (waves, x) = (self.waves(), self.x(tick));
        if x < waves.left() || x >= waves.right() {
            return;
        }
        vertical(window, x, waves.top(), waves.bottom(), color);
        let x = window.pixel_snap(x) + px(0.5);
        let handle = Rect::new(
            point(x - px(HANDLE / 2.0), waves.top()),
            size(px(HANDLE), px(HANDLE + 3.0)),
        );
        window.paint_quad(fill(handle, color).corner_radii(px(2.0)));
    }

    /// The markers that a press would make here.
    fn paint_hint(&self, window: &mut Window) {
        let Some(held) = self.hold(window.mouse_position()).filter(|h| h.is_new) else {
            return;
        };
        let Some(region) = self.region(held.clip) else {
            return;
        };
        for point in &held.points {
            let strength = if point.frame == held.frame { 0.7 } else { 0.4 };
            let tick = region.tick_of(&held.map, point.frame);
            self.paint_marker(tick, theme::text().opacity(strength), window);
        }
    }

    fn paint_drag(&self, c: &AudioContent, bounds: Rect, window: &mut Window, cx: &mut App) {
        let Some(gesture) = &self.gesture else { return };
        let position = |tick| Position::of(tick, &c.bars, self.grid.division_length());
        let text = match &gesture.drag {
            Drag::Seek(tick) => position(*tick).to_string(),
            Drag::Marker(held) if gesture.moved => {
                let Some(region) = self.region(held.clip) else {
                    return;
                };
                let tick = region.tick_of(&held.map, held.frame);
                let samples = c.tempo.frames_at(tick) - c.tempo.frames_at(held.tick);
                let ms = samples * 1000.0 / SAMPLE_RATE;
                format!("{}    {ms:+.1} ms", position(tick.round() as Ticks))
            }
            Drag::Marker(_) => return,
        };
        paint_tag(text, gesture.now, bounds, window, cx);
    }
}
