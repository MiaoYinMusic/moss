//! The tracks area menu bar, and the menus that open inside the window.

use std::rc::Rc;

use gpui::{
    Action, Context, Div, Focusable, MouseButton, SharedString, Window, anchored, deferred, div,
    point, prelude::*, px,
};

use crate::commands::*;
use crate::control_bar::Display;
use crate::grid::{DIVISIONS, Snap};
use crate::shell::Shell;
use crate::viewport::ZoomLevels;
use crate::{theme, ui};

gpui::actions!(daw, [ForceLegato, RemoveOverlaps]);

/// A menu that is opened by a button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Popup {
    Edit,
    Functions,
    View,
    Snap,
    /// The length of a division.
    Division,
    /// What the LCD shows.
    Display,
}

impl Popup {
    fn id(self) -> &'static str {
        match self {
            Self::Edit => "menu-edit",
            Self::Functions => "menu-functions",
            Self::View => "menu-view",
            Self::Snap => "menu-snap",
            Self::Division => "menu-division",
            Self::Display => "menu-display",
        }
    }
}

type Run = dyn Fn(&mut Shell, &mut Window, &mut Context<Shell>);

struct Item {
    label: SharedString,
    key: String,
    checked: bool,
    action: Option<fn() -> Box<dyn Action>>,
    run: Rc<Run>,
}

/// A command from the list, with its key.
fn command<A: Action + Default>(checked: bool) -> Item {
    let command = Command::of::<A>();
    Item {
        label: command.label.into(),
        key: command.key_hint(),
        action: Some(command.action),
        checked,
        run: Rc::new(|_, window, cx| window.dispatch_action(Box::new(A::default()), cx)),
    }
}

fn note_command<A: Action + Default>(label: &'static str) -> Item {
    Item {
        label: label.into(),
        ..command::<A>(false)
    }
}

fn function<A: Action + Default>(label: &'static str) -> Item {
    Item {
        label: label.into(),
        key: String::new(),
        action: Some(|| Box::new(A::default())),
        checked: false,
        run: Rc::new(|_, window, cx| window.dispatch_action(Box::new(A::default()), cx)),
    }
}

/// One of several values to choose from.
fn choice(
    label: impl Into<SharedString>,
    checked: bool,
    run: impl Fn(&mut Shell, &mut Context<Shell>) + 'static,
) -> Item {
    Item {
        label: label.into(),
        key: String::new(),
        action: None,
        checked,
        run: Rc::new(move |shell, _, cx| run(shell, cx)),
    }
}

impl Shell {
    pub fn render_tracks_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let timeline = self.timeline.read(cx);
        let (grid, catch) = (timeline.grid, timeline.catch);
        let levels = timeline.viewport.zoom_levels();
        let mut slider = |id, value, change: fn(ZoomLevels, f32) -> ZoomLevels| {
            let timeline = self.timeline.clone();
            ui::slider(id, value, window, cx, move |value, _, cx| {
                timeline.update(cx, |timeline, cx| {
                    let levels = timeline.viewport.zoom_levels();
                    timeline.set_zoom_levels(change(levels, value), cx);
                });
            })
        };
        let vertical = slider("zoom-vertical", levels.vertical, |levels, vertical| {
            ZoomLevels { vertical, ..levels }
        });
        let horizontal = slider(
            "zoom-horizontal",
            levels.horizontal,
            |levels, horizontal| ZoomLevels {
                horizontal,
                ..levels
            },
        );
        let label = |text| div().text_xs().text_color(theme::text_dim()).child(text);
        div()
            .flex_none()
            .h(px(32.0))
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .bg(theme::panel())
            .border_b_1()
            .border_color(theme::border())
            .child(self.popup_button(Popup::Edit, "Edit", window, cx))
            .child(self.popup_button(Popup::Functions, "Functions", window, cx))
            .child(self.popup_button(Popup::View, "View", window, cx))
            .child(
                ui::toggle("catch", "Catch", catch).on_click(cx.listener(|this, _, _, cx| {
                    this.timeline
                        .update(cx, |timeline, cx| timeline.toggle_catch(cx));
                })),
            )
            .child(div().flex_1())
            .child(ui::toggle("snap", "Snap", grid.is_on).on_click(cx.listener(
                |this, _, _, cx| {
                    this.timeline
                        .update(cx, |timeline, cx| timeline.toggle_snap(cx));
                },
            )))
            .child(self.popup_button(Popup::Snap, grid.snap.label(), window, cx))
            .child(div().w_2())
            .child(label("↕"))
            .child(vertical)
            .child(label("↔"))
            .child(horizontal)
    }

    /// A button with its menu, if that is open.
    pub fn popup_button(
        &self,
        popup: Popup,
        label: impl Into<SharedString>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let label: SharedString = label.into();
        let text = if label.is_empty() {
            "▾".to_owned()
        } else {
            format!("{label} ▾")
        };
        // This one is below a number in the LCD.
        let (height, text_size) = match popup {
            Popup::Division => (15.0, 10.0),
            _ => (20.0, 12.0),
        };
        let button = ui::toggle(popup.id(), text, self.open_popup == Some(popup))
            .h(px(height))
            .text_size(px(text_size))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_popup = Some(popup);
                cx.notify();
            }));
        div()
            .flex_none()
            .flex()
            .flex_col()
            .child(button)
            .when(self.open_popup == Some(popup), |button| {
                button.child(self.render_popup(popup, window, cx))
            })
    }

    fn render_popup(
        &self,
        popup: Popup,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let sections = self.popup_items(popup, window, cx).into_iter().enumerate();
        let list = div()
            .occlude()
            .py_1()
            .flex()
            .flex_col()
            .rounded_md()
            .bg(theme::panel())
            .border_1()
            .border_color(theme::border())
            .shadow_lg()
            .text_sm()
            .children(sections.map(|(index, items)| {
                div()
                    .flex()
                    .flex_col()
                    .when(index > 0, |section| {
                        section
                            .mt_1()
                            .pt_1()
                            .border_t_1()
                            .border_color(theme::border())
                    })
                    .children(items.into_iter().map(|item| popup_row(item, window, cx)))
            }));
        // Covers the window, so that a click next to the menu only closes it.
        let backdrop = anchored().position(point(px(0.0), px(0.0))).child(
            div()
                .occlude()
                .w(px(10_000.0))
                .h(px(10_000.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close_popup(cx)),
                ),
        );
        div()
            .child(deferred(backdrop).priority(1))
            .child(deferred(anchored().child(list)).priority(2))
    }

    pub fn close_popup(&mut self, cx: &mut Context<Self>) {
        self.open_popup = None;
        cx.notify();
    }

    /// The items of a menu, in sections.
    fn popup_items(&self, popup: Popup, window: &Window, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let timeline = self.timeline.read(cx);
        let grid = timeline.grid;
        let roll = self.roll.focus_handle(cx).is_focused(window);
        match popup {
            Popup::Edit => vec![
                vec![command::<Undo>(false), command::<Redo>(false)],
                vec![
                    command::<Cut>(false),
                    command::<Copy>(false),
                    command::<Paste>(false),
                    command::<DeleteSelection>(false),
                    command::<SelectAll>(false),
                ],
                if roll {
                    vec![
                        note_command::<Split>("Split Notes at Playhead Position"),
                        note_command::<Join>("Join Notes"),
                        note_command::<Repeat>("Repeat Notes"),
                        note_command::<MoveToPlayhead>("Move Notes to Playhead Position"),
                    ]
                } else {
                    vec![
                        command::<Split>(false),
                        command::<Join>(false),
                        command::<Repeat>(false),
                        command::<Independent>(false),
                        command::<RenameRegions>(false),
                        command::<MoveToPlayhead>(false),
                    ]
                },
            ],
            Popup::Functions => vec![
                vec![
                    if roll {
                        note_command::<Quantize>("Quantize Selected Notes")
                    } else {
                        command::<Quantize>(false)
                    },
                    command::<TransposeUp>(false),
                    command::<TransposeDown>(false),
                ],
                if roll {
                    vec![
                        function::<ForceLegato>("Force Legato"),
                        function::<RemoveOverlaps>("Remove Overlaps"),
                    ]
                } else {
                    vec![command::<MuteRegions>(false), command::<LoopRegions>(false)]
                },
                vec![
                    command::<SetRoundedLocators>(false),
                    command::<SetLocators>(false),
                ],
            ],
            Popup::View => vec![
                vec![
                    command::<ToggleCatch>(timeline.catch),
                    command::<ToggleGlobalTracks>(timeline.shows_globals),
                ],
                vec![
                    command::<ZoomToFit>(false),
                    command::<ZoomIn>(false),
                    command::<ZoomOut>(false),
                    command::<ZoomVerticalIn>(false),
                    command::<ZoomVerticalOut>(false),
                ],
            ],
            Popup::Snap => vec![
                Snap::ALL
                    .map(|snap| {
                        choice(snap.label(), grid.snap == snap, move |shell, cx| {
                            shell.timeline.update(cx, |timeline, cx| {
                                timeline.grid.snap = snap;
                                timeline.grid.is_on = true;
                                cx.notify();
                            });
                        })
                    })
                    .into(),
            ],
            Popup::Division => vec![
                DIVISIONS
                    .map(|division| {
                        let label = match division % 3 {
                            0 => format!("/{division} triplet"),
                            _ => format!("/{division}"),
                        };
                        choice(label, grid.division == division, move |shell, cx| {
                            shell.timeline.update(cx, |timeline, cx| {
                                timeline.grid.division = division;
                                cx.notify();
                            });
                        })
                    })
                    .into(),
            ],
            Popup::Display => vec![
                Display::ALL
                    .map(|display| {
                        choice(
                            display.label(),
                            self.layout.display == display,
                            move |shell, _| shell.layout.display = display,
                        )
                    })
                    .into(),
            ],
        }
    }
}

fn popup_row(item: Item, window: &Window, cx: &Context<Shell>) -> impl IntoElement + use<> {
    let Item {
        label,
        key,
        checked,
        action,
        run,
    } = item;
    let enabled = action.is_none_or(|make| window.is_action_available(&*make(), cx));
    let row = div()
        .id(label.clone())
        .debug_selector(|| label.to_string())
        .relative()
        .h(px(24.0))
        .px_3()
        .flex()
        .items_center()
        .gap_2()
        .whitespace_nowrap()
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .when(!enabled, |row| row.opacity(0.45))
        .when(enabled, |row| {
            row.cursor_pointer()
                .hover(|style| style.bg(theme::accent()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.close_popup(cx);
                    run(this, window, cx);
                }))
        });
    ui::findable(row, "menu-item", label.clone())
        .child(div().w(px(12.0)).child(if checked { "✓" } else { "" }))
        .child(div().flex_1().child(label))
        .child(div().pl_4().text_color(theme::text_dim()).child(key))
}
