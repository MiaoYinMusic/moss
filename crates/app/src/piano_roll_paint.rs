//! One canvas for all rows, notes and velocity stems.
use super::*;
use crate::commands::{
    self, DeleteSelection, ToggleSnap, ZoomIn, ZoomOut, ZoomVerticalIn, ZoomVerticalOut,
};
use crate::grid::{Line, Snap, bars_between};
use crate::menus::{ForceLegato, RemoveOverlaps};
use crate::musical_time::Position;
use crate::{theme, ui};
use gpui::{
    ContentMask, HitboxBehavior, MouseUpEvent, PinchEvent, Render, TextAlign, TextRun, canvas, div,
    fill, font, hsla, rgb,
};

/// As Logic Pro shows it: the middle C is C3.
pub fn key_name(key: u8) -> String {
    let pitch = [
        "C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B",
    ][usize::from(key % 12)];
    format!("{pitch}{}", i16::from(key) / 12 - 2)
}

fn color(velocity: u8) -> Hsla {
    let level = f32::from(velocity.min(127)) / 127.0;
    hsla((274.0 * (1.0 - level)) / 360.0, 0.77, 0.64, 1.0)
}

/// A menu action should edit the same notes as its keyboard shortcut.
fn note_action<A: gpui::Action + Default>(
    cx: &Context<PianoRoll>,
) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    cx.listener(|roll, _: &A, _, cx| {
        if let Some(key) = commands::Command::of::<A>().keystroke() {
            roll.command(&key.key, key.modifiers, cx);
        }
    })
}

impl Render for PianoRoll {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.watching_focus {
            self.watching_focus = true;
            cx.on_blur(&self.focus, window, |roll, _, cx| roll.cancel(cx))
                .detach();
            cx.observe_window_activation(window, |roll, window, cx| {
                if !window.is_window_active() {
                    roll.cancel(cx);
                }
            })
            .detach();
        }
        let view = cx.entity();
        let drawing = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hit, window, cx| {
                view.update(cx, |roll, cx| {
                    roll.prepare(bounds);
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        roll.paint(bounds, window, cx);
                    });
                    if let Some(cursor) = roll.cursor(window) {
                        window.set_cursor_style(cursor, &hit);
                    }
                });
                // GPUI's hover flag can be false immediately after a keystroke.
                let (target, area) = (view.clone(), hit.clone());
                window.on_mouse_event(move |e: &PinchEvent, phase, w, cx| {
                    if phase.bubble() && area.should_handle_scroll(w) {
                        target.update(cx, |r, cx| {
                            if r.gesture.is_none() {
                                r.zoom_at(e.position, 1.0 + f64::from(e.delta), cx);
                            }
                        });
                    }
                });
                let (target, area) = (view.clone(), hit.clone());
                window.on_mouse_event(move |e: &ScrollEvent, phase, w, cx| {
                    if phase.bubble() && area.should_handle_scroll(w) {
                        target.update(cx, |r, cx| r.scroll(e, w, cx));
                    }
                });
                // Drags and note-offs must survive leaving the editor.
                let target = view.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() {
                        target.update(cx, |r, cx| r.moved(e, cx));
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
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::panel())
            .text_color(theme::text())
            .text_size(px(12.0))
            .key_context("PianoRoll")
            .track_focus(&self.focus)
            .border_1()
            .border_color(theme::border())
            .focus(|s| s.border_color(theme::accent()))
            .on_key_down(cx.listener(Self::key_down))
            .map(|view| self.with_note_actions(view, cx))
            .on_modifiers_changed(cx.listener(|_, _, _, cx| cx.notify()))
            .on_action(note_action::<ToggleSnap>(cx))
            .on_action(note_action::<ZoomIn>(cx))
            .on_action(note_action::<ZoomOut>(cx))
            .on_action(note_action::<ZoomVerticalIn>(cx))
            .on_action(note_action::<ZoomVerticalOut>(cx))
            .child(self.toolbar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::press))
                    .relative()
                    .child(drawing)
                    .when(self.content.is_none(), |area| {
                        area.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(theme::text_dim())
                                .child("Select a MIDI region to edit its notes."),
                        )
                    }),
            )
    }
}

impl PianoRoll {
    fn with_note_actions(&mut self, view: gpui::Div, cx: &Context<Self>) -> gpui::Div {
        let Some(c) = &self.content else { return view };
        if self.gesture.is_some() {
            return view;
        }
        let view = view
            .when(!self.notes.sorted.is_empty(), |v| {
                v.on_action(note_action::<commands::SelectAll>(cx))
                    .on_action(note_action::<commands::PreviousRegion>(cx))
                    .on_action(note_action::<commands::NextRegion>(cx))
            })
            .when(!self.selected.is_empty(), |v| {
                v.on_action(note_action::<commands::Copy>(cx))
            });
        if !self.editable() {
            return view;
        }
        let head = self.playhead.round() as Ticks;
        let fits = |start, length| {
            placement_end(c.region, c.offset, &c.bars, self.right_limit, start, length).is_ok()
        };
        let paste = self.has_clipboard() && fits(head, self.clipboard_length);
        let view = view.when(paste, |v| v.on_action(note_action::<commands::Paste>(cx)));
        if self.selected.is_empty() {
            return view;
        }
        if self.selection_info.ids != self.selected {
            self.selection_info = SelectionInfo::new(&self.selected, &self.notes);
        }
        let info = &self.selection_info;
        let first = c.offset + info.first;
        let length = info.last - info.first;
        let grid = self
            .grid
            .step(c.bars.at(first).signature, self.viewport.ticks_per_px());
        let repeat = first + repeat_distance(length, grid);
        let at = (head - c.offset) as f64;
        let split = self
            .notes
            .between(at, at)
            .any(|item| self.selected(item.note.id));
        view.on_action(note_action::<commands::Cut>(cx))
            .when(fits(repeat, length), |v| {
                v.on_action(note_action::<commands::Repeat>(cx))
            })
            .when(first != head && fits(head, length), |v| {
                v.on_action(note_action::<commands::MoveToPlayhead>(cx))
            })
            .when(split, |v| v.on_action(note_action::<commands::Split>(cx)))
            .when(info.join, |v| {
                v.on_action(note_action::<commands::Join>(cx))
            })
            .when(info.legato, |v| {
                v.on_action(cx.listener(|r, _: &ForceLegato, _, cx| {
                    cx.emit(RollEvent::ForceLegato {
                        ids: r.selected.clone(),
                    });
                }))
            })
            .when(info.overlap, |v| {
                v.on_action(cx.listener(|r, _: &RemoveOverlaps, _, cx| {
                    cx.emit(RollEvent::RemoveOverlaps {
                        ids: r.selected.clone(),
                    });
                }))
            })
            .on_action(note_action::<commands::NudgeLeft>(cx))
            .on_action(note_action::<commands::NudgeRight>(cx))
            .on_action(note_action::<commands::Quantize>(cx))
            .on_action(note_action::<commands::TransposeUp>(cx))
            .on_action(note_action::<commands::TransposeDown>(cx))
            .on_action(note_action::<DeleteSelection>(cx))
    }

    fn toolbar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let c = self.content.as_ref();
        let title = c.map_or_else(|| "No Region Selected".to_owned(), |c| c.name.clone());
        let locked = c.and_then(|c| c.locked_by.as_ref());
        let caption = locked.map_or_else(
            || title.clone(),
            |owner| format!("Locked by {owner} · {title}"),
        );
        let snap = format!("{} ▾", self.grid.snap.label());
        div()
            .h(px(32.0))
            .flex_none()
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .border_b_1()
            .border_color(theme::border())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|r, _, w, cx| r.focus.focus(w, cx)),
            )
            .child(
                ui::button("roll-close", "×").on_click(cx.listener(|r, _, _, cx| {
                    r.cancel(cx);
                    cx.emit(RollEvent::Close);
                })),
            )
            .child(div().px_2().child("Piano Roll"))
            .child(
                div()
                    .w(px(4.0))
                    .flex_none()
                    .h(px(16.0))
                    .rounded_sm()
                    .bg(c.map_or(theme::border(), |c| c.color)),
            )
            .child(
                div()
                    .id("roll-caption")
                    .flex_1()
                    .min_w_0()
                    .px_1()
                    .truncate()
                    .when(locked.is_some(), |label| label.text_color(theme::cycle()))
                    .child(caption.clone())
                    .tooltip(move |_, cx| cx.new(|_| ui::Tip(caption.clone())).into()),
            )
            .when(locked.is_some(), |bar| {
                bar.child(
                    ui::button("roll-take-over", "Take Over")
                        .bg(theme::accent())
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(commands::TakeOver), cx);
                        }),
                )
            })
            .when(!self.selected.is_empty() && locked.is_none(), |bar| {
                bar.child(
                    div()
                        .px_2()
                        .text_color(theme::text_dim())
                        .child(format!("{} selected", self.selected.len())),
                )
            })
            .child(
                ui::toggle("roll-velocity", "Velocity", self.velocity_lane).on_click(cx.listener(
                    |r, _, _, cx| {
                        let old = r.areas.lanes.size.height;
                        r.velocity_lane = !r.velocity_lane;
                        let dy = if r.velocity_lane { -VELOCITY } else { VELOCITY };
                        let mut extent = r.extent();
                        extent.height = f32::from(old) + dy;
                        r.viewport.pan(0.0, dy / 2.0, extent);
                        cx.notify();
                    },
                )),
            )
            .child(
                ui::toggle("roll-snap", "Snap", self.grid.is_on).on_click(cx.listener(
                    |r, _, _, cx| {
                        r.grid.is_on = !r.grid.is_on;
                        cx.notify();
                    },
                )),
            )
            .child(
                div()
                    .relative()
                    .child(
                        ui::toggle("roll-menu", snap, self.snap_menu).on_click(cx.listener(
                            |r, _, _, cx| {
                                r.snap_menu = !r.snap_menu;
                                cx.notify();
                            },
                        )),
                    )
                    .when(self.snap_menu, |button| {
                        let backdrop = gpui::anchored().position(point(px(0.0), px(0.0))).child(
                            div().occlude().w(px(10000.0)).h(px(10000.0)).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|r, _, _, cx| {
                                    r.snap_menu = false;
                                    cx.notify();
                                }),
                            ),
                        );
                        let list = div()
                            .w(px(108.0))
                            .p_1()
                            .bg(theme::panel())
                            .border_1()
                            .border_color(theme::border())
                            .rounded_md()
                            .shadow_lg()
                            .occlude()
                            .children(Snap::ALL.map(|s| {
                                let checked = self.grid.snap == s;
                                div()
                                    .id(s.label())
                                    .debug_selector(move || format!("roll-{}", s.label()))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .h(px(24.0))
                                    .px_2()
                                    .rounded_sm()
                                    .hover(|s| s.bg(theme::accent()))
                                    .cursor_pointer()
                                    .child(div().w(px(12.0)).child(if checked {
                                        "✓"
                                    } else {
                                        ""
                                    }))
                                    .child(s.label())
                                    .on_click(cx.listener(move |r, _, _, cx| {
                                        r.grid.snap = s;
                                        r.grid.is_on = true;
                                        r.snap_menu = false;
                                        cx.notify();
                                    }))
                            }));
                        button.child(gpui::deferred(backdrop).priority(1)).child(
                            div().absolute().top(px(26.0)).right_0().child(
                                gpui::deferred(
                                    gpui::anchored().anchor(gpui::Anchor::TopRight).child(list),
                                )
                                .priority(2),
                            ),
                        )
                    }),
            )
    }

    fn cursor(&self, window: &Window) -> Option<CursorStyle> {
        let p = window.mouse_position();
        if self.areas.keys.contains(&p) {
            return Some(CursorStyle::PointingHand);
        }
        if !self.editable() {
            return None;
        }
        if self.areas.velocity.contains(&p) {
            return Some(CursorStyle::ResizeUpDown);
        }
        if !self.areas.lanes.contains(&p) {
            return None;
        }
        match self.gesture.as_ref().map(|g| &g.drag) {
            Some(Drag::Notes(edit)) if edit.part == Part::Body => Some(CursorStyle::ClosedHand),
            Some(Drag::Notes(_)) => Some(CursorStyle::ResizeLeftRight),
            _ => match self.hit(p) {
                Some((_, Part::Body)) => Some(CursorStyle::OpenHand),
                Some(_) => Some(CursorStyle::ResizeLeftRight),
                None if window.modifiers().platform => Some(CursorStyle::Crosshair),
                None => None,
            },
        }
    }

    fn paint(&self, bounds: Rect, window: &mut Window, cx: &mut App) {
        rect(window, bounds, theme::window());
        let Some(c) = &self.content else { return };
        let a = self.areas;
        let drag = self.gesture.as_ref().map(|g| &g.drag);
        let playhead = match drag {
            Some(Drag::Seek(t)) => *t as f64,
            _ => self.playhead,
        };
        self.paint_rows(playhead, c, window, cx);
        let field = Rect::from_corners(a.ruler.origin, a.velocity.bottom_right());
        window.with_content_mask(Some(ContentMask { bounds: field }), |window| {
            self.paint_grid(c, window, cx);
            self.paint_notes(window, cx);
            if let Some(g) = &self.gesture
                && matches!(g.drag, Drag::Band { .. })
                && g.moved
            {
                let band = g.band().intersect(&a.lanes);
                window.paint_quad(
                    fill(band, theme::accent().opacity(0.24))
                        .border_widths(px(1.0))
                        .border_color(theme::accent()),
                );
            }
            let [left, right] = [c.region.0, c.region.1].map(|t| self.x(t as f64));
            for (l, r) in [(field.left(), left), (right, field.right())] {
                if r > l {
                    rect(
                        window,
                        Rect::from_corners(point(l, field.top()), point(r, field.bottom())),
                        theme::lcd().opacity(0.63),
                    );
                }
            }
            for x in [left, right] {
                vertical(window, x, field.top(), field.bottom(), c.color);
            }
            let x = window.pixel_snap(self.x(playhead));
            if x >= field.left() && x < field.right() {
                vertical(
                    window,
                    x,
                    a.ruler.center().y,
                    field.bottom(),
                    theme::playhead(),
                );
                rect(
                    window,
                    Rect::new(
                        point(x - px(3.0), a.ruler.bottom() - px(7.0)),
                        size(px(7.0), px(7.0)),
                    ),
                    theme::playhead(),
                );
            }
        });
        self.paint_tag(c, bounds, window, cx);
    }

    fn paint_rows(&self, playhead: f64, c: &RollContent, window: &mut Window, cx: &mut App) {
        let a = self.areas;
        let mut lit = [false; 128];
        if self.playing && (c.region.0 as f64..c.region.1 as f64).contains(&playhead) {
            let at = playhead - c.offset as f64;
            for n in self.notes.between(at, at.floor() + 1.0) {
                lit[usize::from(n.note.key)] = true;
            }
        }
        if let Some(key) = self.preview {
            lit[usize::from(key)] = true;
        }
        let hover = self.key_at(window.mouse_position());
        let h = px(self.viewport.track_height());
        let rows = Rect::from_corners(a.keys.origin, a.lanes.bottom_right());
        window.with_content_mask(Some(ContentMask { bounds: rows }), |window| {
            rect(window, a.keys, theme::text());
            for key in 0..=127 {
                let y = self.y(key);
                if y + h * 1.5 < rows.top() || y - h * 0.5 > rows.bottom() {
                    continue;
                }
                let lane = Rect::new(point(a.lanes.left(), y), size(a.lanes.size.width, h));
                rect(
                    window,
                    lane,
                    if black(key) {
                        theme::lane()
                    } else {
                        rgb(0x262a30).into()
                    },
                );
                if key % 12 == 0 {
                    rect(
                        window,
                        Rect::new(
                            point(lane.left(), lane.bottom() - px(1.0)),
                            size(lane.size.width, px(1.0)),
                        ),
                        theme::control_hover(),
                    );
                }
            }
            for dark in [false, true] {
                for key in 0..=127 {
                    let y = self.y(key);
                    if black(key) != dark || y + h * 1.5 < rows.top() || y - h * 0.5 > rows.bottom()
                    {
                        continue;
                    }
                    let mut b = Rect::new(point(a.keys.left(), y), size(a.keys.size.width, h));
                    let mut bg = theme::text();
                    if dark {
                        b.origin.x += px(28.0);
                        b.size.width -= px(28.0);
                        bg = theme::lcd();
                    } else {
                        if key < 127 && black(key + 1) {
                            b.origin.y -= h / 2.0;
                            b.size.height += h / 2.0;
                        }
                        if key > 0 && black(key - 1) {
                            b.size.height += h / 2.0;
                        }
                    }
                    if lit[usize::from(key)] {
                        bg = theme::accent();
                    } else if hover == Some(key) {
                        bg = rgb(0x83b5ff).into();
                    }
                    rect(window, b, bg);
                    if !dark {
                        rect(
                            window,
                            Rect::new(
                                point(b.left(), b.bottom() - px(0.75)),
                                size(b.size.width, px(0.75)),
                            ),
                            theme::text_dim(),
                        );
                    }
                }
            }
            // At a very small zoom the adjacent keys would cover the label.
            for key in (0..=127).step_by(12) {
                let y = self.y(key) + h / 2.0;
                if y >= rows.top() && y < rows.bottom() {
                    label(
                        window,
                        cx,
                        key_name(key),
                        a.keys.left() + px(5.0),
                        y,
                        theme::window(),
                    );
                }
            }
        });
        if self.velocity_lane {
            label(
                window,
                cx,
                "Velocity".into(),
                a.keys.left() + px(10.0),
                a.velocity.center().y,
                theme::text_dim(),
            );
        }
    }

    fn paint_grid(&self, c: &RollContent, window: &mut Window, cx: &mut App) {
        let a = self.areas;
        let ruler = a.ruler;
        rect(window, ruler, theme::panel());
        let [left, right] = [c.region.0, c.region.1].map(|t| self.x(t as f64));
        let strip = Rect::from_corners(
            point(left, ruler.top() + px(1.0)),
            point(right, ruler.center().y),
        );
        rect(window, strip, c.color.opacity(0.6));
        if self.velocity_lane {
            rect(window, a.velocity, theme::lane());
            rect(
                window,
                Rect::new(a.velocity.origin, size(a.velocity.size.width, px(1.0))),
                theme::control_hover(),
            );
        }
        let scale = self.viewport.ticks_per_px();
        let first = self.tick(ruler.left()) as Ticks;
        let last = self.tick(ruler.right()).ceil() as Ticks;
        self.grid.lines(&c.bars, scale, first, last, |tick, line| {
            let x = self.x(tick as f64);
            let (height, bg) = match line {
                Line::Bar(i) => {
                    let signature = c.bars.get(i).signature;
                    if i % bars_between(signature, 56.0, scale) == 0 {
                        label(
                            window,
                            cx,
                            (i + 1).to_string(),
                            x + px(4.0),
                            ruler.center().y + px(7.0),
                            theme::text_dim(),
                        );
                    }
                    (16.0, theme::control_hover())
                }
                Line::Beat => (6.0, theme::grid_bar()),
                Line::Division => (3.0, theme::grid_bar().opacity(0.42)),
            };
            vertical(
                window,
                x,
                ruler.bottom() - px(height),
                ruler.bottom(),
                theme::text_dim().opacity(0.6),
            );
            vertical(window, x, ruler.bottom(), a.velocity.bottom(), bg);
        });
    }

    fn paint_notes(&self, window: &mut Window, cx: &mut App) {
        let a = self.areas;
        let drag = self.gesture.as_ref().map(|g| &g.drag);
        let edit = match drag {
            Some(Drag::Notes(e)) if e.ticks != 0 || e.keys != 0 => Some(*e),
            _ => None,
        };
        let pad = px(STEM * (self.notes.max_slot + 1) as f32);
        let first = self.tick(a.lanes.left() - pad) - self.offset() as f64;
        let last = self.tick(a.lanes.right() + px(STEM)) - self.offset() as f64;
        let mut draw = |n: RollNote, slot: usize, selected: bool| {
            if self.velocity_lane {
                self.paint_stem(n, slot, selected, window);
            }
            let y = self.y(n.key);
            if y >= a.lanes.bottom() || y + px(self.viewport.track_height()) <= a.lanes.top() {
                return;
            }
            let mut b = self.bounds(n);
            b.size.width -= (b.size.width / 4.0).min(px(1.0));
            b.size.height -= (b.size.height / 4.0).min(px(1.0));
            let visible = b.intersect(&a.lanes);
            if visible.size.width <= px(0.0) || visible.size.height <= px(0.0) {
                return;
            }
            let mut quad = fill(visible, color(n.velocity));
            if b.size.width > px(3.0) {
                quad = quad.corner_radii(px(2.0));
            }
            if selected {
                quad = quad.border_color(theme::text()).border_widths(px(1.5));
            }
            window.paint_quad(quad);
            if b.size.width > px(9.0) && b.size.height >= px(6.0) {
                let line = Rect::new(
                    point(b.left() + px(2.0), b.bottom() - px(2.5)),
                    size(
                        (b.size.width - px(4.0)) * f32::from(n.velocity) / 127.0,
                        px(1.0),
                    ),
                );
                rect(window, line.intersect(&a.lanes), theme::lcd().opacity(0.68));
            }
            if visible.size.width > px(34.0) && visible.size.height >= px(13.0) {
                label(
                    window,
                    cx,
                    key_name(n.key),
                    visible.left() + px(4.0),
                    visible.center().y - px(1.0),
                    theme::lcd(),
                );
            }
        };
        for item in self.notes.between(first, last) {
            let mut n = item.note;
            let selected = self.selected(n.id);
            if selected && edit.is_some_and(|e| !e.copy) {
                continue;
            }
            if let Some(Drag::Velocity(values)) = drag
                && let Some(&v) = values.get(&n.id)
            {
                n.velocity = v;
            }
            draw(n, item.chord_slot, selected && edit.is_none());
        }
        for &n in &self.recording {
            if (n.start as f64) < last && ((n.start + n.length) as f64) > first {
                draw(n, 0, false);
            }
        }
        // Query the original time range of whatever could land on screen.
        if let Some(e) = edit {
            let start = if e.part == Part::Left {
                first
            } else {
                first - e.ticks as f64
            };
            let end = if e.part == Part::Right {
                last
            } else {
                last - e.ticks as f64
            };
            for item in self.notes.between(start, end) {
                if self.selected(item.note.id) {
                    draw(e.apply(item.note), item.chord_slot, true);
                }
            }
        }
        if let Some(Drag::Draw(n)) = drag {
            draw(*n, 0, true);
        }
    }

    fn paint_stem(&self, n: RollNote, slot: usize, selected: bool, window: &mut Window) {
        let area = self.areas.velocity;
        let x = self.stem_x(n.start, slot);
        if x < area.left() || x >= area.right() {
            return;
        }
        let spacing = self.stem_spacing();
        let width = (spacing * (2.0 / 3.0)).max(px(1.0 / window.scale_factor()));
        let height = (area.size.height * f32::from(n.velocity) / 127.0).max(px(2.0));
        let y = area.bottom() - height;
        let bg = color(n.velocity);
        rect(
            window,
            Rect::new(point(x - width / 2.0, y), size(width, height)),
            bg,
        );
        if selected || spacing >= px(4.0) {
            rect(
                window,
                Rect::new(point(x - spacing / 2.0, y), size(spacing, px(2.0))),
                if selected { theme::text() } else { bg },
            );
        }
    }

    fn paint_tag(&self, c: &RollContent, bounds: Rect, window: &mut Window, cx: &mut App) {
        let Some(g) = &self.gesture else { return };
        let position = |tick| Position::of(tick, &c.bars, self.grid.division_length());
        let note = |n: RollNote| {
            format!(
                "{}    {}    Length {} ticks    Vel {}",
                key_name(n.key),
                position(n.start + c.offset),
                n.length / TICKS_PER_SHOWN_TICK,
                n.velocity
            )
        };
        let text = match &g.drag {
            Drag::Seek(t) => position(*t).to_string(),
            Drag::Draw(n) => note(*n),
            Drag::Notes(e) => note(e.apply(e.anchor)),
            Drag::Velocity(values) if !values.is_empty() => {
                let v = ((self.areas.velocity.bottom() - g.now.y) / px(VELOCITY) * 127.0)
                    .round()
                    .clamp(1.0, 127.0);
                format!("Velocity  {v}")
            }
            _ => return,
        };
        let w = px(text.chars().count() as f32 * 6.0 + 18.0);
        let x = (g.now.x + px(12.0))
            .min(bounds.right() - w)
            .max(bounds.left());
        let y = if g.now.y - bounds.top() > px(40.0) {
            g.now.y - px(36.0)
        } else {
            g.now.y + px(15.0)
        };
        let b = Rect::new(point(x, y), size(w, px(24.0)));
        window.paint_quad(
            fill(b, theme::lcd())
                .corner_radii(px(4.0))
                .border_widths(px(1.0))
                .border_color(theme::text_dim()),
        );
        label(window, cx, text, x + px(8.0), b.center().y, theme::text());
    }
}

fn rect(window: &mut Window, b: Rect, color: Hsla) {
    if b.size.width > px(0.0) && b.size.height > px(0.0) {
        window.paint_quad(fill(b, color));
    }
}

fn vertical(window: &mut Window, x: Pixels, top: Pixels, bottom: Pixels, color: Hsla) {
    rect(
        window,
        Rect::new(
            point(window.pixel_snap(x), top),
            size(px(1.0), bottom - top),
        ),
        color,
    );
}

fn label(window: &mut Window, cx: &mut App, text: String, x: Pixels, center: Pixels, color: Hsla) {
    let run = TextRun {
        len: text.len(),
        font: font(".SystemUIFont"),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text.into(), px(11.0), &[run], None);
    line.paint(
        point(x, center - px(7.0)),
        px(14.0),
        TextAlign::Left,
        None,
        window,
        cx,
    )
    .ok();
}
