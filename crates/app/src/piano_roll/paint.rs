//! One canvas for all rows, notes and velocity stems.
use super::*;
use crate::commands::{
    self, DeleteSelection, ToggleSnap, ZoomIn, ZoomOut, ZoomVerticalIn, ZoomVerticalOut,
};
use crate::menus::{ForceLegato, RemoveOverlaps, zoom_slider};
use crate::musical_time::Position;
use crate::project_window::inspector::{QField, Quantize};
use crate::timeline::grid::Snap;
use crate::widgets::editor_paint::{
    at_least_a_pixel, label, paint_lines, paint_tag, rect, vertical,
};
use crate::widgets::icons::{Icon, icon};
use crate::widgets::{MenuLine, Menus};
use crate::{widgets, widgets::theme};
use gpui::{
    ContentMask, Div, FontWeight, HitboxBehavior, ModifiersChangedEvent, MouseUpEvent, PinchEvent,
    Render, canvas, div, fill, hsla,
};
use moss_ui_kit::words;

/// What the bar needs with all that can be in it, in English, which has the longest words. If it
/// is narrower, the sliders for zoom go first, because there are keys for them. Then the fields
/// beside Quantize go into its menu. Otherwise the tools would be out of sight.
pub(super) const ZOOM_ROOM: f32 = 1024.0;
pub(super) const FIELDS_ROOM: f32 = 862.0;

/// The key that turns the Pointer into the Pencil, and back.
#[cfg(target_os = "macos")]
const PENCIL_KEY: &str = "⌘";
#[cfg(not(target_os = "macos"))]
const PENCIL_KEY: &str = "Ctrl";

pub(super) fn pointer_tip() -> String {
    t!("Pointer tool. {key} gives the Pencil", key = PENCIL_KEY)
}

/// As Logic Pro shows it: the middle C is C3.
pub fn key_name(key: u8) -> String {
    let pitch = [
        "C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B",
    ][usize::from(key % 12)];
    format!("{pitch}{}", i16::from(key) / 12 - 2)
}

/// The middle of a label, for a key from `top`. Below the lowest one there is no room for the part
/// of the letters that does not fit into a low row. They need 4.5 points below the middle, and 8 in
/// all, so they do not touch the next label either.
pub(super) fn key_label_y(key: u8, top: Pixels, height: Pixels) -> Pixels {
    let middle = top + height / 2.0;
    match key {
        0 => middle.min(top + height - px(4.5)),
        _ => middle,
    }
}

pub(super) fn color(velocity: u8) -> Hsla {
    let level = f32::from(velocity.min(127)) / 127.0;
    hsla((274.0 * (1.0 - level)) / 360.0, 0.77, 0.64, 1.0)
}

/// A menu action should edit the same notes as its keyboard shortcut.
pub(super) fn note_action<A: gpui::Action + Default>(
    cx: &Context<PianoRoll>,
) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    cx.listener(|roll, _: &A, _, cx| {
        if let Some(key) = commands::Command::of::<A>().keystroke() {
            roll.command(&key.key, key.modifiers, cx);
        }
    })
}

impl Menus for PianoRoll {
    fn menu_lines(&self, _: &App) -> Vec<MenuLine<Self>> {
        match &self.strip.menu {
            _ if self.q_menu && !self.is_locked() => self.quantize_lines(),
            _ if self.snap_menu => self.snap_lines(),
            Some(menu) => self.strip_lines(menu),
            None => Vec::new(),
        }
    }

    fn menu_keys(&self) -> &widgets::MenuKeys {
        &self.menu_keys
    }

    fn close_menu(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.cancel(cx);
    }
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
                    if roll.prepare(bounds) {
                        // The toolbar was built before the lanes had their new size.
                        let roll = cx.entity();
                        cx.defer(move |cx| roll.update(cx, |_, cx| cx.notify()));
                    }
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        roll.paint(bounds, window, cx);
                    });
                    match roll.cursor(window, cx) {
                        // A drag goes on outside of the editor.
                        Some(cursor) if roll.gesture.is_some() => {
                            window.set_window_cursor_style(cursor);
                        }
                        Some(cursor) => window.set_cursor_style(cursor, &hit),
                        None => {}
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
                    if phase.capture() && view.read(cx).is_held_with(e.button) {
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
            .key_context(match self.has_menu(cx) {
                true => "PianoRoll TextField",
                false => "PianoRoll",
            })
            .track_focus(&self.focus)
            .border_1()
            .border_color(theme::border())
            .focus(|s| s.border_color(theme::focus()))
            .when(cfg!(not(target_os = "macos")), |view| {
                view.on_modifiers_changed(cx.listener(
                    |roll, event: &ModifiersChangedEvent, _, cx| {
                        if let Some(g) = &mut roll.gesture {
                            g.ctrl.leave_out(event.modifiers);
                        }
                        cx.notify();
                    },
                ))
            })
            .on_key_down(cx.listener(Self::key_down))
            .when(!crate::file_dialogs::is_asking(window, cx), |view| {
                self.with_note_actions(view, cx)
                    .on_action(note_action::<ToggleSnap>(cx))
                    .on_action(note_action::<ZoomIn>(cx))
                    .on_action(note_action::<ZoomOut>(cx))
                    .on_action(note_action::<ZoomVerticalIn>(cx))
                    .on_action(note_action::<ZoomVerticalOut>(cx))
            })
            .child(self.toolbar(window, cx))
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
                                .child(t!("Select a MIDI region to edit its notes.")),
                        )
                    })
                    .children(self.strip_header(cx))
                    .children(self.value_field())
                    .children(self.strip_menu(cx)),
            )
    }
}

impl PianoRoll {
    fn with_note_actions(&mut self, view: gpui::Div, cx: &Context<Self>) -> gpui::Div {
        let Some(c) = &self.content else { return view };
        if self.gesture.is_some() {
            return view;
        }
        let paste_controls = self.can_paste_controls();
        let view = view.when(paste_controls, |v| {
            v.on_action(note_action::<commands::Paste>(cx))
        });
        if self.strip.active().is_some() {
            return self.with_strip_actions(view, cx);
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
        let fits = |start, span: &NoteSpan| {
            placement_end(
                c.region,
                c.offset,
                &c.bars,
                self.right_limit,
                start,
                span,
                self.looped,
            )
            .is_ok()
        };
        let paste = !self.clipboard.is_empty() && fits(head, &self.clipboard_span);
        let view = view.when(paste, |v| v.on_action(note_action::<commands::Paste>(cx)));
        if self.selected.is_empty() {
            return view;
        }
        if self.selection_info.ids != self.selected {
            self.selection_info = SelectionInfo::new(&self.selected, &self.notes);
        }
        let info = &self.selection_info;
        let first = c.offset + info.first;
        let length = info.span.length();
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
            .when(fits(repeat, &info.span), |v| {
                v.on_action(note_action::<commands::Repeat>(cx))
            })
            .when(first != head && fits(head, &info.span), |v| {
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
            .on_action(note_action::<commands::TransposeOctaveUp>(cx))
            .on_action(note_action::<commands::TransposeOctaveDown>(cx))
            .on_action(note_action::<DeleteSelection>(cx))
    }

    fn toolbar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = self.content.as_ref();
        let title = c.map_or_else(|| t!("No Region Selected").to_owned(), |c| c.name.clone());
        let locked = c.and_then(|c| c.locked_by.as_ref());
        let caption = locked.map_or_else(
            || title.clone(),
            |who| t!("Locked by {who} · {title}", who, title),
        );
        let snap = self.grid.snap.label().look_up();
        let chosen = self.selected.len() + self.selected_in_strip();
        let has_zoom = self.toolbar_has_room(ZOOM_ROOM);
        let typed = self.field_in_narrow_bar();
        let tool = |id, label, shape, tip, pencil| {
            widgets::icon_button(id, label, shape, self.pencil == pencil)
                .tooltip(widgets::tip(tip))
                .on_click(cx.listener(move |r, _, _, cx| {
                    r.pencil = pencil;
                    cx.notify();
                }))
        };
        widgets::toolbar()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|r, _, w, cx| r.focus.focus(w, cx)),
            )
            .child(
                widgets::close("roll-close").on_click(cx.listener(|r, _, _, cx| {
                    r.cancel(cx);
                    cx.emit(RollEvent::Close);
                })),
            )
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .child(t!("Piano Roll")),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(4.0))
                    .h(px(16.0))
                    .rounded_full()
                    .bg(c.map_or(theme::control(), |c| c.color)),
            )
            .child(
                div()
                    .id("roll-caption")
                    .flex_1()
                    .min_w(px(if has_zoom { 48.0 } else { 0.0 }))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_color(match locked {
                        Some(_) => theme::cycle(),
                        None => theme::text_dim(),
                    })
                    .when(locked.is_some(), |label| {
                        label.child(icon(Icon::Lock, 13.0, theme::cycle()))
                    })
                    .child(div().min_w_0().truncate().child(caption.clone()))
                    .tooltip(widgets::tip(caption)),
            )
            .when(locked.is_some(), |bar| {
                bar.child(
                    widgets::primary("roll-take-over", t!("Take Over"))
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(commands::TakeOver), cx);
                        }),
                )
            })
            .when(chosen > 0 && locked.is_none() && typed.is_none(), |bar| {
                bar.child(
                    div()
                        .debug_selector(|| "roll-chosen".into())
                        // Other languages can need more room than there is.
                        .when(!words::is_english(), |label| label.min_w_0().truncate())
                        .text_color(theme::text_dim())
                        .child(t!("{n} selected", n = chosen)),
                )
            })
            .when(locked.is_none(), |bar| bar.child(self.quantize_button(cx)))
            .child(
                widgets::group()
                    .child(tool(
                        "roll-pointer",
                        t!("Pointer"),
                        Icon::Pointer,
                        pointer_tip(),
                        false,
                    ))
                    .child(tool(
                        "roll-pencil",
                        t!("Pencil"),
                        Icon::Pencil,
                        t!("Pencil tool. Adds notes and draws controllers").to_owned(),
                        true,
                    )),
            )
            .child(
                widgets::group().child(
                    widgets::icon_button(
                        "roll-velocity",
                        t!("Velocity and Controllers"),
                        Icon::Velocity,
                        self.strip.is_open,
                    )
                    .tooltip(widgets::tip(t!("Show/Hide Velocity and Controllers")))
                    .on_click(cx.listener(|r, _, _, cx| r.toggle_strip(cx))),
                ),
            )
            .child(
                widgets::group()
                    .child(
                        widgets::icon_button("roll-snap", t!("Snap"), Icon::Snap, self.grid.is_on)
                            .tooltip(widgets::tip(t!("Snap notes to the grid")))
                            .on_click(cx.listener(|r, _, _, cx| {
                                r.grid.is_on = !r.grid.is_on;
                                cx.notify();
                            })),
                    )
                    .child(self.snap_button(snap, cx)),
            )
            .when(has_zoom, |bar| {
                let levels = self.viewport.zoom_levels(self.key_heights());
                bar.children(
                    [
                        ("roll-zoom-vertical", Axis::Vertical, levels.vertical),
                        ("roll-zoom-horizontal", Axis::Horizontal, levels.horizontal),
                    ]
                    .map(|(id, axis, level)| {
                        let roll = cx.entity();
                        zoom_slider(id, axis, level, false, window, cx, move |value, _, cx| {
                            roll.update(cx, |roll, cx| roll.set_zoom_level(axis, value, cx));
                        })
                    }),
                )
            })
    }

    /// By somebody else. Then there is no Quantize button, and so no menu.
    fn is_locked(&self) -> bool {
        (self.content.as_ref()).is_some_and(|c| c.locked_by.is_some())
    }

    fn toolbar_has_room(&self, room: f32) -> bool {
        let width = f32::from(self.areas.keys.size.width + self.areas.lanes.size.width);
        // Before the first picture, the width is not known.
        width == 0.0 || width >= room
    }

    /// If not, they are in the Quantize menu.
    fn has_quantize_fields(&self) -> bool {
        self.toolbar_has_room(FIELDS_ROOM)
    }

    /// The one from the Quantize menu that somebody types into. It takes the place of the button
    /// and of the number of selected notes.
    fn field_in_narrow_bar(&self) -> Option<QField> {
        let (field, _) = self.q_edit.as_ref()?;
        (!self.has_quantize_fields()).then_some(*field)
    }

    fn quantize_text(&self, field: QField) -> String {
        let value = field.value(self.q);
        match field {
            QField::Range => value,
            _ => format!("{value}%"),
        }
    }

    fn edit_quantize(&mut self, field: QField, window: &mut Window, cx: &mut Context<Self>) {
        let editor = widgets::Editor::open(
            field.value(self.q),
            window,
            cx,
            move |roll: &mut Self, text, _| field.set(&mut roll.q, text),
            |roll| roll.q_edit = None,
        );
        self.q_edit = Some((field, editor));
    }

    fn quantize_field(&self, field: QField, cx: &Context<Self>) -> Div {
        let row = div()
            .flex()
            .items_center()
            .gap_1()
            .child(words::text("", field.label()));
        if let Some((subject, editor)) = &self.q_edit
            && *subject == field
        {
            return row.debug_selector(|| "roll-quantize-field".into()).child(
                div()
                    .w(px(56.))
                    .child(editor.field.clone())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            );
        }
        row.child(
            widgets::button(format!("roll-{}", field.label()), self.quantize_text(field))
                .w(px(52.))
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |roll, _, window, cx| {
                        // The toolbar normally takes focus on a press.
                        cx.stop_propagation();
                        roll.edit_quantize(field, window, cx);
                    }),
                ),
        )
    }

    fn quantize_button(&self, cx: &Context<Self>) -> Div {
        if let Some(field) = self.field_in_narrow_bar() {
            return widgets::group().child(self.quantize_field(field, cx).pl_2());
        }
        let menu = widgets::menu_button("roll-quantize", t!("Quantize"), self.q_menu).on_click(
            cx.listener(|p, _, _, cx| {
                p.q_menu = !p.q_menu;
                cx.notify();
            }),
        );
        let mut button = div().relative().child(menu);
        if self.q_menu {
            button = button.child(self.menu_below(cx));
        }
        let fields = QField::ALL
            .into_iter()
            .filter(|_| self.has_quantize_fields());
        let fields = fields.map(|field| self.quantize_field(field, cx));
        widgets::group().child(button).children(fields)
    }

    fn menu_below(&self, cx: &Context<Self>) -> Div {
        let close = cx.listener(|r, _: &MouseDownEvent, _, cx| r.cancel(cx));
        widgets::menu_below(self.menu_rows(cx), close)
    }

    fn quantize_lines(&self) -> Vec<MenuLine<Self>> {
        let now = self.q_grid.unwrap_or_else(|| self.step());
        let values = Quantize::ALL.into_iter().skip(1).map(|q| {
            let grid = crate::presenters::mixing::grid(q);
            let id = format!("roll-q-{}", q.label());
            MenuLine::new(
                id,
                words::text("", q.label()),
                now == grid,
                move |p: &mut Self, _, cx| {
                    p.q_grid = Some(grid);
                    p.q_menu = false;
                    if p.editable() && !p.selected.is_empty() {
                        cx.emit(RollEvent::Quantize {
                            ids: p.selected.clone(),
                            grid,
                            options: p.q,
                        });
                    }
                },
            )
        });
        let mut lines: Vec<_> = values.collect();
        if !self.has_quantize_fields() {
            lines.extend(QField::ALL.map(|field| {
                let mut line = MenuLine::new(
                    format!("roll-menu-{}", field.label()),
                    words::text("", field.label()),
                    false,
                    move |roll: &mut Self, window, cx| {
                        roll.q_menu = false;
                        // The editor gives the keys back here on Return or Escape.
                        roll.focus.focus(window, cx);
                        roll.edit_quantize(field, window, cx);
                    },
                );
                line.is_apart = field == QField::Swing;
                line.end = Some(div().child(self.quantize_text(field)));
                line
            }));
        }
        lines
    }

    fn snap_lines(&self) -> Vec<MenuLine<Self>> {
        let lines = Snap::ALL.map(|snap| {
            let id = format!("roll-{}", snap.label().0);
            let is_used = self.grid.snap == snap;
            MenuLine::new(
                id,
                snap.label().look_up(),
                is_used,
                move |r: &mut Self, _, _| {
                    r.grid.snap = snap;
                    r.grid.is_on = true;
                    r.snap_menu = false;
                },
            )
        });
        lines.into()
    }

    fn snap_button(&self, snap: &'static str, cx: &Context<Self>) -> Div {
        let button = widgets::menu_button("roll-menu", snap, self.snap_menu).on_click(cx.listener(
            |r, _, _, cx| {
                r.snap_menu = !r.snap_menu;
                cx.notify();
            },
        ));
        let button = div().relative().child(button);
        match self.snap_menu {
            true => button.child(self.menu_below(cx)),
            false => button,
        }
    }

    fn cursor(&self, window: &Window, cx: &App) -> Option<CursorStyle> {
        let p = window.mouse_position();
        let m = window.modifiers();
        let drag = self.gesture.as_ref().map(|g| &g.drag);
        match drag {
            Some(Drag::Zoom) => return Some(CursorStyle::Crosshair),
            Some(Drag::RulerZoom { .. }) => return Some(CursorStyle::ResizeUpDown),
            None if widgets::has_zoom_tool(m) && self.areas.lanes.contains(&p) => {
                return Some(CursorStyle::Crosshair);
            }
            None if m == Modifiers::alt() && self.is_on_bar_numbers(p) => {
                return Some(CursorStyle::ResizeUpDown);
            }
            _ => {}
        }
        if matches!(drag, Some(Drag::Height(_))) || drag.is_none() && self.on_strip_edge(p) {
            return Some(CursorStyle::ResizeUpDown);
        }
        if let Some(kind) = self.strip.kind
            && (matches!(drag, Some(Drag::Strip(_))) || self.areas.strip.contains(&p))
        {
            return self.strip_cursor(kind, p, m, cx);
        }
        if self.areas.keys.contains(&p) {
            return Some(CursorStyle::PointingHand);
        }
        if !self.editable() {
            return None;
        }
        if self.areas.strip.contains(&p) {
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
                None if self.draws(m, cx) => Some(CursorStyle::Crosshair),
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
            Some(Drag::Seek(t) | Drag::RulerZoom { at: t, .. }) => *t as f64,
            _ => self.playhead,
        };
        self.paint_rows(playhead, c, window, cx);
        let field = Rect::from_corners(a.ruler.origin, a.strip.bottom_right());
        window.with_content_mask(Some(ContentMask { bounds: field }), |window| {
            self.paint_grid(c, window, cx);
            self.paint_notes(window, cx);
            self.paint_strip(window);
            let room = match drag {
                Some(Drag::Band { .. } | Drag::Zoom) => Some(a.lanes),
                Some(Drag::Strip(StripDrag::Band { .. })) => Some(a.strip),
                _ => None,
            };
            if let Some((g, room)) = self.gesture.as_ref().zip(room)
                && g.moved
            {
                window.paint_quad(widgets::drawn_area(g.band().intersect(&room)));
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
                crate::timeline::paint::paint_playhead_handle(point(x, a.ruler.bottom()), window);
            }
        });
        self.paint_tag(c, bounds, window, cx);
    }

    fn paint_rows(&self, playhead: f64, c: &RollContent, window: &mut Window, cx: &mut App) {
        let a = self.areas;
        let mut lit = self.held_keys;
        if self.playing && (c.region.0 as f64..c.region.1 as f64).contains(&playhead) {
            let at = playhead - c.offset as f64;
            for n in self.notes.between(at, at.floor() + 1.0) {
                lit |= 1 << n.note.key;
            }
        }
        if let Some(key) = self.preview {
            lit |= 1 << key;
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
                        theme::grid_beat()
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
                    if lit & (1 << key) != 0 {
                        bg = theme::accent();
                    } else if hover == Some(key) {
                        bg = theme::accent().opacity(0.5);
                    }
                    rect(window, b, bg);
                    // Edges go to whole pixels. A thinner line can lose its last one.
                    let edge = b.bottom() - px(1.0);
                    // A key of a single pixel keeps its own color, which shows that it sounds.
                    if !dark && window.pixel_snap(edge) > window.pixel_snap(b.top()) {
                        rect(
                            window,
                            Rect::new(point(b.left(), edge), size(b.size.width, px(1.0))),
                            theme::text_dim(),
                        );
                    }
                }
            }
            // At a very small zoom the adjacent keys would cover the label.
            for key in (0..=127).step_by(12) {
                let top = self.y(key);
                let center = top + h / 2.0;
                if center >= rows.top() && center < rows.bottom() {
                    label(
                        window,
                        cx,
                        key_name(key),
                        a.keys.left() + px(5.0),
                        key_label_y(key, top, h),
                        theme::window(),
                    );
                }
            }
        });
        self.paint_scale(window, cx);
    }

    fn paint_grid(&self, c: &RollContent, window: &mut Window, cx: &mut App) {
        let a = self.areas;
        let ruler = a.ruler;
        rect(window, ruler, theme::bar());
        let [left, right] = [c.region.0, c.region.1].map(|t| self.x(t as f64));
        let strip = Rect::from_corners(
            point(left, ruler.top() + px(1.0)),
            point(right, ruler.center().y),
        );
        rect(window, strip, c.color.opacity(0.6));
        if self.strip.is_open {
            rect(window, a.strip, theme::lane());
            rect(
                window,
                Rect::new(a.strip.origin, size(a.strip.size.width, px(1.0))),
                theme::control_hover(),
            );
        }
        let (bottom, viewport) = (a.strip.bottom(), &self.viewport);
        paint_lines(ruler, bottom, viewport, &self.grid, &c.bars, window, cx);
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
            if self.strip.is_open && self.strip.kind.is_none() {
                self.paint_stem(n, slot, selected, window);
            }
            let y = self.y(n.key);
            if y >= a.lanes.bottom() || y + px(self.viewport.track_height()) <= a.lanes.top() {
                return;
            }
            let mut b = self.bounds(n);
            b.size.width -= (b.size.width / 4.0).min(px(1.0));
            b.size.height -= (b.size.height / 4.0).min(px(1.0));
            let b = at_least_a_pixel(window, b);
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
        for item in self.stacked(first, last) {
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
        let area = self.areas.strip;
        let x = self.stem_x(n.start, slot);
        if x < area.left() || x >= area.right() {
            return;
        }
        let spacing = self.stem_spacing();
        let width = (spacing * (2.0 / 3.0)).max(px(1.0 / window.scale_factor()));
        let height = (area.size.height * f32::from(n.velocity) / 127.0).max(px(2.0));
        let y = area.bottom() - height;
        let bg = color(n.velocity);
        let stem = Rect::new(point(x - width / 2.0, y), size(width, height));
        // As thin as a pixel, and between two it could still be lost.
        rect(window, at_least_a_pixel(window, stem), bg);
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
            t!(
                "{key}    {position}    Length {length} ticks    Vel {velocity}",
                key = key_name(n.key),
                position = position(n.start + c.offset),
                length = n.length / TICKS_PER_SHOWN_TICK,
                velocity = n.velocity
            )
        };
        let text = match &g.drag {
            Drag::Seek(t) | Drag::RulerZoom { at: t, .. } => position(*t).to_string(),
            Drag::Draw(n) => note(*n),
            Drag::Notes(e) => note(e.apply(e.anchor)),
            Drag::Velocity(values) if !values.is_empty() => {
                let area = self.areas.strip;
                let velocity = ((area.bottom() - g.now.y) / area.size.height * 127.0)
                    .round()
                    .clamp(1.0, 127.0);
                t!("Velocity  {velocity}", velocity)
            }
            Drag::Strip(drag) => match self.strip_tag(drag, c) {
                Some(text) => text,
                None => return,
            },
            _ => return,
        };
        paint_tag(text, g.now, bounds, window, cx);
    }
}
