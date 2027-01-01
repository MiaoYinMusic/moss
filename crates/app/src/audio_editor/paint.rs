//! One canvas for the ruler, the waveforms, the hits and the flex markers.
use super::pitch::handles;
use super::*;
use crate::commands;
use crate::commands::{
    DeleteSelection, Quantize, SelectAll, ToggleFlex, ToggleSnap, ZoomIn, ZoomOut, ZoomToFit,
    ZoomVerticalIn, ZoomVerticalOut, hint,
};
use crate::musical_time::Position;
use crate::piano_roll::key_name;
use crate::timeline::paint::{mark_peak, wave_span};
use crate::widgets::editor_paint::{
    at_least_a_pixel, label, paint_lines, paint_tag, rect, vertical,
};
use crate::widgets::icons::Icon;
use crate::widgets::{MenuLine, theme};
use gpui::{
    Action, ContentMask, CursorStyle, Div, FontWeight, HitboxBehavior, Hsla, MouseUpEvent,
    PinchEvent, Render, canvas, div, fill,
};
use moss_project_model::{PitchNote, PitchScale, SAMPLE_RATE, gain_of};
use moss_ui_kit::words::Text;

/// One press of a zoom key, as in the tracks area.
const ZOOM_STEP: f64 = 1.25;
/// Two hits that are closer together on the screen get one line.
const MIN_GAP: f32 = 4.0;
/// The part of a marker that looks like something to hold.
const HANDLE: f32 = 7.0;
/// A lower waveform shows both channels together.
const LOWEST_STEREO: f32 = 96.0;

const ROOTS: [&str; 12] = [
    "C", "C♯", "D", "E♭", "E", "F", "F♯", "G", "A♭", "A", "B♭", "B",
];
const CHROMATIC: Text = n!("Chromatic");
const SCALES: [(Text, u16); 3] = [
    (CHROMATIC, 0xfff),
    (n!("Major"), PitchScale::MAJOR),
    (n!("Minor"), PitchScale::MINOR),
];

pub fn mode_name(mode: FlexMode) -> Text {
    match mode {
        FlexMode::Slicing => n!("Slicing"),
        FlexMode::Polyphonic => n!("Polyphonic"),
        FlexMode::Pitch => n!("Flex Pitch"),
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

impl Menus for AudioEditor {
    fn menu_lines(&self, _: &App) -> Vec<MenuLine<Self>> {
        match self.menu {
            Some(Menu::Mode) => self.mode_lines(),
            Some(Menu::Snap) => self.snap_lines(),
            Some(Menu::Root) if self.pitch_mode() => self.root_lines(),
            Some(Menu::Scale) if self.pitch_mode() => self.scale_lines(),
            _ => Vec::new(),
        }
    }

    fn menu_keys(&self) -> &widgets::MenuKeys {
        &self.menu_keys
    }

    fn close_menu(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.cancel(cx);
    }
}

impl Render for AudioEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.watching_focus {
            self.watching_focus = true;
            cx.on_blur(&self.focus, window, |editor, _, cx| {
                editor.cancel(cx);
                editor.end_delete(cx);
            })
            .detach();
            cx.observe_window_activation(window, |editor, window, cx| {
                if !window.is_window_active() {
                    editor.cancel(cx);
                    editor.end_delete(cx);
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
                    match editor.cursor(window) {
                        // A drag goes on outside of the editor.
                        Some(cursor) if editor.gesture.is_some() => {
                            window.set_window_cursor_style(cursor);
                        }
                        Some(cursor) => window.set_cursor_style(cursor, &hit),
                        None => {}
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
                    if phase.capture() && view.read(cx).is_held_with(e.button) {
                        view.update(cx, Self::release);
                    }
                });
            },
        )
        .size_full();
        let nothing = match &self.content {
            None => Some(t!("Select an audio region to edit it.")),
            Some(c) if c.regions.is_empty() => Some(t!("There is no audio on this track yet.")),
            Some(_) => None,
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::panel())
            .text_color(theme::text())
            .text_size(px(12.0))
            .key_context(match self.has_menu(cx) {
                true => "AudioEditor TextField",
                false => "AudioEditor",
            })
            .track_focus(&self.focus)
            .border_1()
            .border_color(theme::border())
            .focus(|s| s.border_color(theme::focus()))
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up))
            .when(!crate::file_dialogs::is_asking(window, cx), |view| {
                self.with_actions(view, cx)
            })
            .child(self.toolbar(window, cx))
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
    fn with_actions(&self, view: Div, cx: &Context<Self>) -> Div {
        view
            // Over a region, these are about the marker and the view in here.
            .when(self.pitch_mode(), |view| {
                view.on_action(Self::on::<DeleteSelection>(cx, |e, cx| {
                    e.pitch_command(PitchAction::Reset, cx)
                }))
                .on_action(Self::on::<commands::Join>(cx, |e, cx| {
                    e.pitch_command(PitchAction::Join, cx)
                }))
                .on_action(Self::on::<commands::TransposeUp>(cx, |e, cx| {
                    e.pitch_command(PitchAction::Shift(100), cx)
                }))
                .on_action(Self::on::<commands::TransposeDown>(cx, |e, cx| {
                    e.pitch_command(PitchAction::Shift(-100), cx)
                }))
                .on_action(Self::on::<commands::TransposeOctaveUp>(cx, |e, cx| {
                    e.pitch_command(PitchAction::Shift(1200), cx)
                }))
                .on_action(Self::on::<commands::TransposeOctaveDown>(cx, |e, cx| {
                    e.pitch_command(PitchAction::Shift(-1200), cx)
                }))
                .on_action(Self::on::<commands::NudgeLeft>(cx, |e, cx| {
                    e.pitch_key(
                        "left",
                        Modifiers {
                            alt: true,
                            ..Default::default()
                        },
                        cx,
                    );
                }))
                .on_action(Self::on::<commands::NudgeRight>(cx, |e, cx| {
                    e.pitch_key(
                        "right",
                        Modifiers {
                            alt: true,
                            ..Default::default()
                        },
                        cx,
                    );
                }))
            })
            // Without a chosen note, these are about the regions.
            .when(
                self.pitch_mode() && !self.pitch.selected.is_empty(),
                |view| {
                    view.on_action(Self::on::<commands::PreviousRegion>(cx, |e, cx| {
                        e.pitch_key("left", Modifiers::default(), cx);
                    }))
                    .on_action(Self::on::<commands::NextRegion>(cx, |e, cx| {
                        e.pitch_key("right", Modifiers::default(), cx);
                    }))
                },
            )
            .when(
                !self.pitch_mode() && (self.marker.is_some() || self.delete_is_down),
                |view| {
                    view.on_action(cx.listener(|editor, _: &DeleteSelection, window, cx| {
                        let by_key = window.last_input_was_keyboard() && editor.last_key_deletes;
                        editor.delete_marker(by_key, cx);
                    }))
                },
            )
            .when(self.content.is_some(), |view| {
                view.on_action(Self::on::<SelectAll>(cx, |e, cx| {
                    if e.pitch_mode() {
                        e.pitch_key(
                            "a",
                            Modifiers {
                                platform: true,
                                ..Default::default()
                            },
                            cx,
                        );
                    } else {
                        cx.emit(AudioEvent::SelectAll);
                    }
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
                let before = editor.viewport;
                editor.fit();
                editor.former.keep(before, editor.viewport);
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
    }

    fn toolbar(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let c = self.content.as_ref();
        let region = self.selected_regions().next();
        let mut selected: Vec<_> = self.selected_regions().map(|r| r.clip.id).collect();
        let is_comp = selected.len() > 1;
        selected.sort_unstable();
        selected.dedup();
        let caption = match (c, selected.len()) {
            (None, _) => t!("No Region Selected").to_owned(),
            (Some(c), 0) => c.name.clone(),
            (Some(c), 1) if is_comp => c.name.clone(),
            (Some(_), 1) => region.map(|r| r.name.clone()).unwrap_or_default(),
            (Some(c), count) => t!(
                count,
                "{name} · {n} region selected" | "{name} · {n} regions selected",
                name = c.name
            ),
        };
        let mode = c.and_then(|c| c.mode);
        let flex = widgets::icon_button("audio-flex", t!("Flex"), Icon::Flex, mode.is_some())
            .tooltip(widgets::tip(hint::<ToggleFlex>()))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(AudioEvent::ToggleFlex)));
        let snap = widgets::icon_button("audio-snap", t!("Snap"), Icon::Snap, self.grid.is_on)
            .tooltip(widgets::tip(hint::<ToggleSnap>()))
            .on_click(cx.listener(|editor, _, _, cx| {
                editor.grid.is_on = !editor.grid.is_on;
                cx.notify();
            }));
        let mode_name = mode.map_or(t!("Off"), |mode| mode_name(mode).look_up());
        widgets::toolbar()
            // Keep related controls together when the inspector or a side
            // panel leaves too little room for one row.
            .when(self.pitch_mode(), |bar| bar.h_auto().py(px(5.)).flex_wrap())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|editor, _, window, cx| editor.focus.focus(window, cx)),
            )
            .child(
                widgets::close("audio-close").on_click(cx.listener(|editor, _, _, cx| {
                    editor.cancel(cx);
                    cx.emit(AudioEvent::Close);
                })),
            )
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .child(t!("Audio")),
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
                    .debug_selector(|| "audio-caption".into())
                    .flex_1()
                    .min_w(px(64.))
                    .truncate()
                    .text_color(theme::text_dim())
                    .child(caption.clone())
                    .tooltip(widgets::tip(caption)),
            )
            .when(self.pitch_mode(), |bar| {
                bar.children(self.pitch_tools(window, cx))
            })
            .when(c.is_some(), |bar| {
                let mode = self.menu_button(Menu::Mode, "audio-mode", mode_name, cx);
                bar.child(widgets::group().child(flex).child(mode))
            })
            .child(widgets::group().child(snap).child(self.menu_button(
                Menu::Snap,
                "audio-menu",
                self.grid.snap.label().look_up(),
                cx,
            )))
    }

    fn mode_lines(&self) -> Vec<MenuLine<Self>> {
        let Some(c) = &self.content else {
            return Vec::new();
        };
        let modes = [FlexMode::Slicing, FlexMode::Polyphonic, FlexMode::Pitch].map(|mode| {
            let (name, is_used) = (mode_name(mode), c.mode == Some(mode));
            let id = format!("flex-{}", name.0);
            MenuLine::new(
                id,
                name.look_up(),
                is_used,
                move |editor: &mut Self, _, cx| {
                    editor.menu = None;
                    cx.emit(AudioEvent::SetMode(mode));
                },
            )
        });
        modes.into()
    }

    fn snap_lines(&self) -> Vec<MenuLine<Self>> {
        let snaps = Snap::ALL.map(|snap| {
            let (name, is_used) = (snap.label(), self.grid.snap == snap);
            let id = format!("audio-{}", name.0);
            MenuLine::new(
                id,
                name.look_up(),
                is_used,
                move |editor: &mut Self, _, _| {
                    editor.grid.snap = snap;
                    editor.grid.is_on = true;
                    editor.menu = None;
                },
            )
        });
        snaps.into()
    }

    fn root_lines(&self) -> Vec<MenuLine<Self>> {
        let roots = (0..).zip(ROOTS).map(|(root, name)| {
            let is_used = self.pitch.scale.root == root;
            let id = format!("pitch-root-{root}");
            MenuLine::new(id, name, is_used, move |editor: &mut Self, _, _| {
                editor.menu = None;
                editor.pitch.scale.root = root;
            })
        });
        roots.collect()
    }

    fn scale_lines(&self) -> Vec<MenuLine<Self>> {
        let scales = SCALES.map(|(name, mask)| {
            let is_used = self.pitch.scale.intervals == mask;
            let id = format!("pitch-{}", name.0);
            MenuLine::new(
                id,
                name.look_up(),
                is_used,
                move |editor: &mut Self, _, _| {
                    editor.menu = None;
                    editor.pitch.scale.intervals = mask;
                },
            )
        });
        scales.into()
    }

    fn menu_button(
        &self,
        menu: Menu,
        id: &'static str,
        label: &'static str,
        cx: &Context<Self>,
    ) -> Div {
        let is_open = self.menu == Some(menu);
        let button = widgets::menu_button(id, label, is_open);
        let button = button.on_click(cx.listener(move |editor, _, _, cx| {
            editor.menu = (!is_open).then_some(menu);
            cx.notify();
        }));
        let close = cx.listener(|editor, _: &MouseDownEvent, _, cx| editor.cancel(cx));
        div().relative().child(button).when(is_open, |button| {
            button.child(widgets::menu_below(self.menu_rows(cx), close))
        })
    }

    fn cursor(&self, window: &Window) -> Option<CursorStyle> {
        let p = window.mouse_position();
        let drag = self.gesture.as_ref().map(|g| &g.drag);
        let m = window.modifiers();
        match drag {
            Some(Drag::Zoom) => return Some(CursorStyle::Crosshair),
            Some(Drag::RulerZoom { .. }) => return Some(CursorStyle::ResizeUpDown),
            Some(_) => {}
            None if self.pitch.drag.is_some() => {}
            None if widgets::has_zoom_tool(m) && self.areas.lane.contains(&p) => {
                return Some(CursorStyle::Crosshair);
            }
            None if m == Modifiers::alt() && self.areas.ruler.contains(&p) => {
                return Some(CursorStyle::ResizeUpDown);
            }
            None => {}
        }
        if self.pitch_mode() {
            return None;
        }
        if drag.is_some() {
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
        if self.pitch_mode() {
            self.keyboard(bounds, window, cx);
        }
        let grid = (&self.viewport, &self.grid);
        paint_lines(ruler, lane.bottom(), grid.0, grid.1, &c.bars, window, cx);
        let pixel = px(1.0 / window.scale_factor());
        let mut painted = px(f32::NEG_INFINITY);
        for region in &c.regions {
            let left = self.x(region.clip.start as f64);
            let right = self.x(region.until() as f64);
            if right <= lane.left() || left >= lane.right() {
                continue;
            }
            let whole = Rect::from_corners(point(left, lane.top()), point(right, lane.bottom()));
            let shown = at_least_a_pixel(window, whole);
            let end = window.pixel_snap(shown.right());
            // Of many pieces on one pixel, one is enough. A long region below is none of them.
            if right - left < pixel && end == painted {
                continue;
            }
            if shown == whole {
                self.paint_region(region, window, cx);
            } else {
                self.paint_speck(region, shown, window);
            }
            painted = end;
        }
        if self.pitch_mode() {
            if let Some(d) = &self.pitch.drag {
                if d.handle.is_none() {
                    let area = widgets::area_between(d.start, d.now);
                    rect(window, area, theme::accent().opacity(0.25));
                } else if d.action.is_some() {
                    paint_tag(d.label.clone(), d.now, bounds, window, cx);
                }
            }
        } else if is_hovered
            && self.gesture.is_none()
            && self.menu.is_none()
            && !widgets::has_zoom_tool(window.modifiers())
        {
            self.paint_hint(window);
        }
        let playhead = match self.gesture.as_ref().map(|g| &g.drag) {
            Some(Drag::Seek(tick) | Drag::RulerZoom { at: tick, .. }) => *tick as f64,
            _ => self.playhead,
        };
        let x = window.pixel_snap(self.x(playhead));
        if x >= lane.left() && x < lane.right() {
            let top = ruler.center().y;
            vertical(window, x, top, lane.bottom(), theme::playhead());
            crate::timeline::paint::paint_playhead_handle(point(x, ruler.bottom()), window);
        }
        self.paint_drag(c, bounds, window, cx);
    }

    /// Of a region that is thinner than a pixel, one can only see that it is there.
    fn paint_speck(&self, region: &AudioRegion, place: Rect, window: &mut Window) {
        let top = self.waves().top();
        let title = Rect::from_corners(place.origin, point(place.right(), top));
        rect(window, title, self.title_colors(region).0);
        if !self.pitch_mode() {
            let body = Rect::from_corners(point(place.left(), top), place.bottom_right());
            rect(window, body, self.body_color(region));
        }
    }

    fn body_color(&self, region: &AudioRegion) -> Hsla {
        let mut color = region.colors.body;
        if self.is_selected(region.clip.id) {
            color.l += 0.04;
        }
        color
    }

    /// Of the title and of the name in it.
    fn title_colors(&self, region: &AudioRegion) -> (Hsla, Hsla) {
        let colors = region.colors;
        match self.is_selected(region.clip.id) {
            true => (theme::selected(colors.wave), theme::on(theme::text())),
            false => (theme::under_text(colors.title), theme::text()),
        }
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
                if self.pitch_mode() {
                    window.with_content_mask(Some(ContentMask { bounds: body }), |window| {
                        // Behind the notes, which are what this is about, one is enough.
                        let (waves, ink) = ([(None, body)], colors.wave.opacity(0.23 * strength));
                        self.paint_wave(region, &map, pass, &waves, ink, window);
                        self.paint_pitches(region, body, pass, window, cx);
                    });
                } else {
                    rect(window, body, self.body_color(region).opacity(strength));
                    self.paint_tints(region, &map, pass, body, window);
                    let ink = colors.wave.opacity(strength);
                    let waves = channels_of(body, region.is_stereo());
                    self.paint_wave(region, &map, pass, &waves, ink, window);
                    if let [_, (_, right)] = waves.as_slice() {
                        let height = px(1.0 / window.scale_factor());
                        let start = point(body.left(), window.pixel_snap(right.top()));
                        let line = Rect::new(start, size(body.size.width, height));
                        rect(window, line, theme::border().opacity(strength));
                    }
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
        let (color, name) = self.title_colors(region);
        // A gap keeps it apart from the next one, if there is room.
        let pixel = px(1.0 / window.scale_factor());
        let end = (right - px(1.0)).max(left + pixel).min(right);
        let bounds = Rect::from_corners(point(left, lane.top()), point(end, self.waves().top()));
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

    /// One waveform for each of these channels, and all begin and end at the same place.
    fn paint_wave(
        &self,
        region: &AudioRegion,
        map: &FlexMap,
        pass: Ticks,
        waves: &[(Option<Channel>, Rect)],
        ink: Hsla,
        window: &mut Window,
    ) {
        let Some(&(_, body)) = waves.first() else {
            return;
        };
        let pixel = px(1.0 / window.scale_factor());
        let gain = gain_of(region.clip.gain_db);
        let mut waves: Vec<_> = (waves.iter())
            .map(|&(channel, body)| {
                // The middle line shows where there is silence.
                let start = point(body.left(), window.pixel_snap(body.center().y));
                rect(window, Rect::new(start, size(body.size.width, pixel)), ink);
                let span = wave_span(body, body, gain, self.wave_zoom, pixel);
                (channel, body, span, Vec::new())
            })
            .collect();
        let frame = |x: Pixels| map.frame_at(region.heard_at(self.tick(x) - pass as f64));
        let mut x = window.pixel_snap(body.left());
        let mut from = frame(x);
        while x < body.right() {
            let to = frame(x + pixel);
            for (channel, body, span, marks) in &mut waves {
                let (top, bottom, over) = span(region.range(*channel, from, to));
                if over {
                    let left = x.max(body.left());
                    let right = (x + pixel).min(body.right());
                    mark_peak(marks, *body, left, right);
                }
                if over || bottom - top > pixel {
                    let column = Rect::new(point(x, top), size(pixel, bottom - top));
                    window.paint_quad(fill(column, ink));
                }
            }
            x += pixel;
            from = to;
        }
        for mark in waves.into_iter().flat_map(|(.., marks)| marks) {
            rect(window, mark, theme::alarm());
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
            Drag::Seek(tick) | Drag::RulerZoom { at: tick, .. } => position(*tick).to_string(),
            Drag::Marker(held, _) if gesture.moved => {
                let Some(region) = self.region(held.clip) else {
                    return;
                };
                let tick = region.tick_of(&held.map, held.frame);
                let samples = c.tempo.frames_at(tick) - c.tempo.frames_at(held.tick);
                let ms = samples * 1000.0 / SAMPLE_RATE;
                format!("{}    {ms:+.1} ms", position(tick.round() as Ticks))
            }
            Drag::Marker(..) => return,
            Drag::Zoom => {
                let area = widgets::area_between(gesture.pressed, gesture.now);
                let area = area.intersect(&self.areas.lane);
                return window.paint_quad(widgets::drawn_area(area));
            }
        };
        paint_tag(text, gesture.now, bounds, window, cx);
    }
}

/// Left above right, if there is something to see in halves of this height.
fn channels_of(body: Rect, is_stereo: bool) -> Vec<(Option<Channel>, Rect)> {
    if !is_stereo || body.size.height < px(LOWEST_STEREO) {
        return vec![(None, body)];
    }
    let mut half = body;
    half.size.height /= 2.0;
    let lower = Rect::new(point(half.left(), half.bottom()), half.size);
    vec![(Some(Channel::Left), half), (Some(Channel::Right), lower)]
}

impl AudioEditor {
    fn pitch_tools(&self, window: &mut Window, cx: &mut Context<Self>) -> [Div; 2] {
        let scale = self.pitch.scale;
        let strength = self.pitch.strength;
        let view = cx.entity();
        let slider = widgets::slider(
            "pitch-strength",
            f32::from(strength) / 100.,
            window,
            cx,
            move |v, _, cx| {
                view.update(cx, |e, cx| {
                    e.pitch.strength = (v * 100.).round() as u8;
                    cx.notify();
                });
            },
        );
        let name = SCALES
            .iter()
            .find(|(_, mask)| *mask == scale.intervals)
            .map_or(CHROMATIC, |s| s.0);
        let group = || div().flex().flex_none().items_center().gap(px(8.));
        let quantize = group()
            .child(
                widgets::group().child(
                    widgets::icon_button(
                        "pitch-scissors",
                        t!("Scissors"),
                        Icon::Scissors,
                        self.pitch.scissors,
                    )
                    .tooltip(widgets::tip(t!("Split pitch notes (I)")))
                    .on_click(cx.listener(|e, _, _, cx| {
                        e.pitch.scissors = !e.pitch.scissors;
                        cx.notify();
                    })),
                ),
            )
            .child(
                widgets::button("pitch-time", t!("Quantize Time"))
                    .on_click(cx.listener(|e, _, _, cx| e.quantize(cx))),
            )
            .child(t!("Scale Quantize"))
            .child(
                widgets::group()
                    .child(self.menu_button(
                        Menu::Root,
                        "pitch-root",
                        ROOTS[scale.root as usize],
                        cx,
                    ))
                    .child(self.menu_button(Menu::Scale, "pitch-scale", name.look_up(), cx)),
            );
        let correction = group()
            .child(t!("Pitch Correction"))
            .child(slider)
            .child(div().w(px(36.)).text_right().child(format!("{strength}%")))
            .child(
                widgets::button("pitch-apply", t!("Apply")).on_click(cx.listener(
                    move |e, _, _, cx| e.pitch_command(PitchAction::Correct(scale, strength), cx),
                )),
            );
        [quantize, correction]
    }

    fn keyboard(&self, bounds: Rect, window: &mut Window, cx: &mut App) {
        let lane = self.waves();
        let h = px(self.pitch_height());
        let left = bounds.left();
        let width = lane.left() - left;
        let keys = Rect::new(point(left, lane.top()), size(width, lane.size.height));
        rect(window, keys, theme::text());
        let black = |k: i32| matches!(k.rem_euclid(12), 1 | 3 | 6 | 8 | 10);
        window.with_content_mask(
            Some(ContentMask {
                bounds: Rect::from_corners(keys.origin, lane.bottom_right()),
            }),
            |window| {
                for k in 0..=127 {
                    let y = self.pitch_y(k as f32);
                    if y + h < lane.top() || y - h > lane.bottom() {
                        continue;
                    }
                    let top = y - h / 2.;
                    let row = Rect::new(point(lane.left(), top), size(lane.size.width, h));
                    rect(
                        window,
                        row,
                        if black(k) {
                            theme::lcd()
                        } else {
                            theme::lane()
                        },
                    );
                    if black(k) {
                        rect(
                            window,
                            Rect::new(point(left, top + px(0.5)), size(width * 0.62, h - px(1.))),
                            theme::window(),
                        );
                    } else {
                        let edge = if black(k - 1) { y + h } else { y + h / 2. };
                        rect(
                            window,
                            Rect::new(point(left, edge), size(width, px(1.))),
                            theme::text_dim(),
                        );
                    }
                    if k % 12 == 0 {
                        label(
                            window,
                            cx,
                            key_name(k as u8),
                            left + px(4.),
                            y,
                            theme::window(),
                        );
                        rect(
                            window,
                            Rect::new(
                                point(row.left(), row.bottom() - px(1.)),
                                size(row.size.width, px(1.)),
                            ),
                            theme::grid_bar(),
                        );
                    }
                }
            },
        );
    }

    fn paint_pitches(
        &self,
        r: &AudioRegion,
        body: Rect,
        pass: Ticks,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(found) = r.pitches.as_ref() else {
            label(
                window,
                cx,
                t!("Analysing pitch…").into(),
                body.left() + px(12.),
                body.center().y,
                theme::text(),
            );
            return;
        };
        if r.notes().next().is_none() {
            label(
                window,
                cx,
                t!("No notes found. Try a solo voice or bass, or transpose the whole region.")
                    .into(),
                body.left() + px(12.),
                body.center().y,
                theme::text(),
            );
            return;
        }
        for (index, mut n) in r.notes().enumerate() {
            let selected =
                self.pitch.clip == Some(r.clip.id) && self.pitch.selected.contains(&n.from);
            let mut offset = (0, 0);
            if selected
                && let Some(d) = &self.pitch.drag
                && let Some(original) = d.notes.iter().find(|old| old.from == n.from)
            {
                n = *original;
                match &d.action {
                    Some(PitchAction::Shift(delta)) => n.shift += delta,
                    Some(PitchAction::Tune(edit)) => {
                        n.shift = edit.shift.unwrap_or(n.shift);
                        n.drift_in = edit.drift_in.unwrap_or(n.drift_in);
                        n.drift_out = edit.drift_out.unwrap_or(n.drift_out);
                        n.vibrato = edit.vibrato.unwrap_or(n.vibrato);
                    }
                    Some(PitchAction::Move(a, b, _)) => offset = (*a, *b),
                    _ => {}
                }
            }
            let mut b = self.bar(r, n, pass);
            if offset != (0, 0) {
                let x = |f: u64, d: i64| {
                    let visible = (f as i64).clamp(r.edges.0.frame, r.edges.1.frame);
                    if visible != f as i64 {
                        return self.x(r.tick_of(&r.flex, visible) + pass as f64);
                    }
                    self.x(r
                        .clip
                        .tick_of_frame(&r.recording, r.flex.heard_at(f as f64) + d as f64)
                        + pass as f64)
                };
                let (a, z) = (x(n.from, offset.0), x(n.to, offset.1));
                b.origin.x = a.min(z);
                b.size.width = ((a - z).abs() - px(1.)).max(px(2.));
            }
            if !b.intersects(&body) {
                continue;
            }
            let hover = b.dilate(px(6.)).contains(&window.mouse_position());
            let color = if selected {
                theme::selected(r.colors.wave)
            } else {
                r.colors.wave
            };
            let alpha = if pass == 0 { 0.87 } else { 0.46 };
            window.paint_quad(fill(b, color.opacity(alpha)).corner_radii(px(3.)));
            #[cfg(feature = "drive")]
            if pass == 0 {
                widgets::note(
                    format!("pitch-note-{index}").into(),
                    "".into(),
                    b,
                    window,
                    cx,
                );
            }
            #[cfg(not(feature = "drive"))]
            let _ = index;
            self.pitch_curve(r, n, pass, &found.curve, window);
            if pass == 0 && (selected || hover) {
                for (handle, at) in handles(b) {
                    let dot = Rect::new(at - point(px(3.), px(3.)), size(px(6.), px(6.)));
                    window
                        .paint_quad(fill(dot.dilate(px(1.)), theme::window()).corner_radii(px(4.)));
                    window.paint_quad(fill(dot, theme::text()).corner_radii(px(3.)));
                    #[cfg(feature = "drive")]
                    widgets::note(
                        format!("pitch-{index}-{handle:?}").into(),
                        "".into(),
                        dot,
                        window,
                        cx,
                    );
                    #[cfg(not(feature = "drive"))]
                    let _ = handle;
                }
            }
        }
    }

    fn pitch_curve(
        &self,
        r: &AudioRegion,
        n: PitchNote,
        pass: Ticks,
        curve: &[f32],
        window: &mut Window,
    ) {
        let mut path = gpui::PathBuilder::stroke(px(1.6));
        let mut pen = false;
        let hop = moss_project_session::PITCH_HOP as u64;
        for i in n.from.div_ceil(hop)..n.to.div_ceil(hop) {
            let Some(&heard) = curve.get(i as usize).filter(|x| x.is_finite()) else {
                pen = false;
                continue;
            };
            let frame = i * hop;
            let part = (frame - n.from) as f32 / (n.to - n.from) as f32;
            let drift = n.drift_in as f32 * (1. - 2. * part).max(0.).powi(2)
                + n.drift_out as f32 * (2. * part - 1.).max(0.).powi(2);
            let cents =
                n.cents() as f32 + drift + (heard - n.heard as f32) * n.vibrato as f32 / 100.;
            let x = self.x(r.tick_of(&r.flex, frame as i64) + pass as f64);
            let p = point(x, self.pitch_y(cents / 100.));
            if pen {
                path.line_to(p);
            } else {
                path.move_to(p);
            }
            pen = true;
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, theme::window());
        }
    }
}
