//! The tracks area menu bar, and the menus that open inside the window.

use std::rc::Rc;

use gpui::{
    Action, Context, Div, Focusable, MouseButton, Pixels, Point, SharedString, Window, anchored,
    deferred, div, point, prelude::*, px,
};
use moss_model::{Loop, Ticks, TrackId, TrackKind};

use crate::commands::*;
use crate::control_bar::Display;
use crate::grid::{DIVISIONS, Snap};
use crate::layout::Lower;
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
    // What the right button opens, at the pointer. Each is about what is selected.
    /// The selected track.
    Track,
    /// The selected regions.
    Region,
    /// An empty place in the tracks area, with its track and the time there.
    Lane(Option<(TrackId, Ticks)>),
    /// The selected notes.
    Notes,
}

/// A view asks for the menu of what is under the pointer.
pub struct OpenMenu {
    pub popup: Popup,
    pub at: Point<Pixels>,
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
            Self::Track => "menu-track",
            Self::Region => "menu-region",
            Self::Lane(_) => "menu-lane",
            Self::Notes => "menu-notes",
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

/// The same command by a name that fits better here.
fn renamed<A: Action + Default>(label: impl Into<SharedString>) -> Item {
    Item {
        label: label.into(),
        ..command::<A>(false)
    }
}

/// A command that switches something on or off.
fn switch<A: Action + Default>(label: &'static str, is_on: bool) -> Item {
    Item {
        checked: is_on,
        ..renamed::<A>(label)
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

    /// Opens the menu of what has just been selected. What its commands can do is
    /// only known once the selection has been drawn.
    pub fn open_menu(&mut self, menu: &OpenMenu, window: &mut Window, cx: &mut Context<Self>) {
        let (popup, at) = (menu.popup, menu.at);
        // This comes before the next frame is drawn, and what it asks for after that.
        cx.on_next_frame(window, move |_, window, cx| {
            cx.on_next_frame(window, move |this, _, cx| {
                this.open_popup = Some(popup);
                this.popup_at = at;
                cx.notify();
            });
            cx.notify();
        });
    }

    /// The menu at the pointer, if one is open.
    pub fn render_menu(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let popup = self.open_popup?;
        match popup {
            Popup::Track | Popup::Region | Popup::Lane(_) | Popup::Notes => {
                Some(self.render_popup(popup, window, cx))
            }
            _ => None,
        }
    }

    fn render_popup(
        &self,
        popup: Popup,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut sections = self.popup_items(popup, window, cx);
        sections.retain(|items| !items.is_empty());
        let sections = sections.into_iter().enumerate();
        let list = div()
            .debug_selector(|| format!("{}-list", popup.id()))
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
                .on_any_mouse_down(cx.listener(|this, event, window, cx| {
                    this.close_popup(cx);
                    // As everywhere on the Mac, the next menu opens at once.
                    let is_done = this
                        .timeline
                        .update(cx, |t, cx| t.press_for_menu(event, window, cx));
                    if !is_done && this.layout.lower == Some(Lower::PianoRoll) {
                        this.roll
                            .update(cx, |r, cx| r.press_for_menu(event, window, cx));
                    }
                })),
        );
        let list = match popup {
            Popup::Track | Popup::Region | Popup::Lane(_) | Popup::Notes => anchored()
                .position(self.popup_at)
                .snap_to_window()
                .child(list),
            _ => anchored().child(list),
        };
        div()
            .child(deferred(backdrop).priority(1))
            .child(deferred(list).priority(2))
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
                        renamed::<Split>("Split Notes at Playhead Position"),
                        renamed::<Join>("Join Notes"),
                        renamed::<Repeat>("Repeat Notes"),
                        renamed::<MoveToPlayhead>("Move Notes to Playhead Position"),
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
                        renamed::<Quantize>("Quantize Selected Notes")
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
            Popup::Track => self.track_items(cx),
            Popup::Region => self.region_items(cx),
            Popup::Lane(place) => self.lane_items(place, cx),
            Popup::Notes => vec![
                self.take_over_item(cx),
                vec![
                    command::<Cut>(false),
                    command::<Copy>(false),
                    command::<Paste>(false),
                    command::<DeleteSelection>(false),
                    command::<SelectAll>(false),
                ],
                vec![
                    renamed::<Split>("Split Notes at Playhead Position"),
                    renamed::<Join>("Join Notes"),
                    renamed::<Repeat>("Repeat Notes"),
                    renamed::<MoveToPlayhead>("Move Notes to Playhead Position"),
                ],
                vec![
                    renamed::<Quantize>("Quantize Selected Notes"),
                    command::<TransposeUp>(false),
                    command::<TransposeDown>(false),
                    function::<ForceLegato>("Force Legato"),
                    function::<RemoveOverlaps>("Remove Overlaps"),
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

// ---- the menus at the pointer ---------------------------------------------------

impl Shell {
    /// Only if something here belongs to somebody else.
    fn take_over_item(&self, cx: &Context<Self>) -> Vec<Item> {
        let w = self.document.read(cx);
        let slots = w.instruments_of_others();
        let label = match &slots[..] {
            [] => return Vec::new(),
            [slot] => {
                let (editor, slot) = (w.session().editor(), w.project().slot(*slot));
                let Some((slot, owner)) = slot.and_then(|slot| Some((slot, slot.owner?))) else {
                    return Vec::new();
                };
                let owner = editor.name_of(owner);
                format!("Take Over “{}” from {owner}", slot.device.name())
            }
            several => format!("Take Over {} Instruments", several.len()),
        };
        vec![renamed::<TakeOver>(label)]
    }

    fn track_items(&self, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let w = self.document.read(cx);
        let track = w.selection().track.and_then(|id| w.project().track(id));
        let Some(track) = track else {
            return Vec::new();
        };
        let state = w.track_state(track.id);
        let take_over = self.take_over_item(cx);
        let is_mine = take_over.is_empty();
        let record = || switch::<ArmTrack>("Record Enable", state.armed);
        let for_others = || renamed::<RenderTrack>("Render for Others");
        let has_instrument = w.project().instrument(track.id).is_some();
        vec![
            take_over,
            vec![
                command::<RenameTrack>(false),
                command::<DuplicateTrack>(false),
                command::<DeleteTrack>(false),
            ],
            [
                Some(switch::<MuteTrack>("Mute", track.muted)),
                Some(switch::<SoloTrack>("Solo", state.soloed)),
                is_mine.then(record),
            ]
            .into_iter()
            .flatten()
            .collect(),
            match track.kind {
                TrackKind::Audio => vec![command::<ImportAudio>(false)],
                TrackKind::Instrument if is_mine && has_instrument => vec![for_others()],
                TrackKind::Instrument => Vec::new(),
            },
            vec![
                command::<NewAudio>(false),
                command::<NewInstrument>(false),
                command::<NewTracks>(false),
            ],
        ]
    }

    fn region_items(&self, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let w = self.document.read(cx);
        let is_midi = (w.selected_regions()).any(|clip| clip.kind == TrackKind::Instrument);
        let is_alias = w.selection().regions.iter().any(|id| w.is_alias(*id));
        let is_muted = w.selected_regions().all(|clip| clip.muted);
        let is_looped = (w.selected_regions()).all(|clip| clip.looped != Loop::Off);
        let mut more = vec![
            switch::<MuteRegions>("Mute", is_muted),
            switch::<LoopRegions>("Loop", is_looped),
        ];
        if is_alias {
            more.push(command::<Independent>(false));
        }
        let notes = is_midi.then(|| {
            vec![
                Item {
                    run: Rc::new(|shell, window, cx| {
                        shell.open_lower(Lower::PianoRoll, window, cx);
                    }),
                    ..choice("Open in Piano Roll", false, |_, _| {})
                },
                command::<Quantize>(false),
                command::<TransposeUp>(false),
                command::<TransposeDown>(false),
            ]
        });
        vec![
            self.take_over_item(cx),
            vec![
                command::<Cut>(false),
                command::<Copy>(false),
                command::<Paste>(false),
                command::<DeleteSelection>(false),
            ],
            vec![
                command::<RenameRegions>(false),
                command::<Split>(false),
                command::<Join>(false),
                command::<Repeat>(false),
                command::<MoveToPlayhead>(false),
            ],
            more,
            notes.unwrap_or_default(),
        ]
    }

    fn lane_items(&self, place: Option<(TrackId, Ticks)>, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let w = self.document.read(cx);
        let take_over = self.take_over_item(cx);
        let here = place.filter(|(track, _)| {
            let track = w.project().track(*track);
            track.is_some_and(|track| track.kind == TrackKind::Instrument) && take_over.is_empty()
        });
        let region = here.map(|(track, start)| {
            choice("Create Empty MIDI Region", false, move |shell, cx| {
                shell
                    .timeline
                    .update(cx, |t, cx| t.add_region(track, start, cx));
            })
        });
        vec![
            take_over,
            region.into_iter().collect(),
            vec![command::<Paste>(false), command::<SelectAll>(false)],
            vec![
                command::<ImportAudio>(false),
                command::<NewAudio>(false),
                command::<NewInstrument>(false),
                command::<NewTracks>(false),
            ],
            vec![command::<ZoomToFit>(false)],
        ]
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
