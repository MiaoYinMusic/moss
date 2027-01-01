//! The tracks area menu bar, and the menus that open inside the window.

use std::rc::Rc;

use gpui::{
    Action, App, Axis, Context, Div, Entity, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    MouseButton, Pixels, Point, SharedString, Stateful, Window, anchored, deferred, div, point,
    prelude::*, px,
};
use moss_project_model::{
    Automated, ChangeId, Choice, ClipId, InputChannels, Loop, OverlappingAudio, OverlappingMidi,
    PointId, SendId, SlotId, TakeId, Ticks, TimeSignature, TrackId, TrackKind,
};
use moss_project_session::FreezeState;
use moss_ui_kit::words::{self, Text};

use crate::audio_editor::AudioEvent;
use crate::commands::*;
use crate::mixer::channel_strip::StripEvent;
use crate::musical_typing::transpose_text;
use crate::project_window::ProjectWindow;
use crate::project_window::control_bar::Display;
use crate::project_window::layout::Lower;
use crate::project_window::workspace::freeze_again;
use crate::settings::{input_name, inputs_from};
use crate::timeline::Tool;
use crate::timeline::global_tracks::GlobalTrack;
use crate::timeline::grid::{DIVISIONS, Snap, fits, length, note_value};
use crate::timeline::track_header::mode_name;
use crate::timeline::viewport::{TRACK_HEIGHT, ZoomLevels};
use crate::widgets::icons::{Icon, icon};
use crate::widgets::text_field::TextField;
use crate::widgets::{Floating, MenuKey, MenuKeys};
use crate::{widgets, widgets::theme};

mod alternatives;
mod global_tracks;
mod mixing;
mod modulation;

const COLOURS: [(Text, Option<u32>); 8] = [
    (n!("Default"), None),
    (n!("Red"), Some(0xe66767)),
    (n!("Orange"), Some(0xe38a43)),
    (n!("Yellow"), Some(0xd7b44e)),
    (n!("Green"), Some(0x5ba675)),
    (n!("Blue"), Some(0x5288d8)),
    (n!("Purple"), Some(0x9874d9)),
    (n!("Pink"), Some(0xd467a3)),
];

/// What is typed to find one of many parameters, while their menu is open.
pub struct Search {
    field: Entity<TextField>,
    /// What gets the keys afterwards.
    back: Option<FocusHandle>,
}

gpui::actions!(daw, [ForceLegato, RemoveOverlaps]);
// Nobody carries it out, see `dimmed`.
gpui::actions!(daw, [NotNow]);

/// A menu that is opened by a button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Popup {
    Edit,
    Functions,
    View,
    Snap,
    Drag,
    /// The keyboard transpose, while there is one.
    Transpose,
    Fade(ClipId, bool),
    /// The length of a division.
    /// In this signature, also if the song plays on into another one: the lines of an open
    /// menu stay where they are.
    Division(TimeSignature),
    /// What the LCD shows.
    Display,
    /// Below the tab of the open alternative.
    OpenAlternative,
    /// The alternatives without a tab.
    MoreAlternatives,
    // What the right button opens, at the pointer. Most are about what is selected.
    /// How the Record button records.
    Record,
    /// The tab of an alternative.
    Alternative(ChangeId),
    /// The selected track.
    Track,
    TrackColour(TrackId),
    GlobalColour,
    Signatures(Option<Ticks>),
    Chords {
        at: Ticks,
        id: Option<moss_project_model::ChordId>,
    },
    FlexMode(TrackId),
    Pitch,
    /// What an audio track records from, and how many inputs there are.
    Inputs {
        track: TrackId,
        channels: u16,
    },
    /// Where a track sends its sound to as well: an existing send, or a new one.
    Sends {
        track: TrackId,
        send: Option<SendId>,
    },
    /// Where its sound goes.
    Outputs(TrackId),
    SideChain(SlotId),
    /// Read, Touch, Latch and Write.
    AutomationMode(TrackId),
    /// What a lane of automation shows. 0 is over the regions.
    Parameters {
        track: TrackId,
        lane: usize,
    },
    /// The same, for the knobs of one effect.
    Knobs {
        track: TrackId,
        lane: usize,
        slot: SlotId,
    },
    /// A place in a lane of automation.
    Curve {
        track: TrackId,
        of: Automated,
        at: Ticks,
    },
    /// A knob, for its automation.
    Knob(Automated),
    /// The sources of a Wave Synth for one of its targets.
    Modulate {
        slot: SlotId,
        target: usize,
    },
    /// What turns up how far a source moves a target.
    Via {
        slot: SlotId,
        source: usize,
        target: usize,
    },
    /// Which global tracks one sees.
    GlobalTracks,
    /// The selected sections of the song.
    Sections,
    /// A place in the marker track, and the selected markers.
    Markers {
        at: Ticks,
    },
    /// A place in the tempo track.
    Tempo {
        at: Ticks,
        /// What one has clicked on, or the tempo that is in effect there.
        point: Option<PointId>,
    },
    /// The selected regions.
    Region,
    /// The takes of a region, and the one under the pointer.
    Takes {
        clip: ClipId,
        take: Option<TakeId>,
    },
    /// An empty place in the tracks area, with its track and the time there.
    Lane(Option<(TrackId, Ticks)>),
    /// The selected notes.
    Notes,
    /// What lies under the pointer in the audio editor, each as a region and a
    /// frame of its file.
    Audio {
        marker: Option<(ClipId, i64)>,
        hit: Option<(ClipId, i64)>,
    },
}

/// A view asks for the menu of what is under the pointer.
pub struct OpenMenu {
    pub popup: Popup,
    pub at: Point<Pixels>,
}

impl Popup {
    /// The others are below their buttons.
    fn is_at_pointer(self) -> bool {
        matches!(
            self,
            Self::Record
                | Self::Alternative(_)
                | Self::Track
                | Self::TrackColour(_)
                | Self::GlobalColour
                | Self::Signatures(_)
                | Self::Chords { .. }
                | Self::Pitch
                | Self::FlexMode(_)
                | Self::Inputs { .. }
                | Self::Sends { .. }
                | Self::SideChain(_)
                | Self::Outputs(_)
                | Self::AutomationMode(_)
                | Self::Parameters { .. }
                | Self::Knobs { .. }
                | Self::Curve { .. }
                | Self::Knob(_)
                | Self::Modulate { .. }
                | Self::Via { .. }
                | Self::GlobalTracks
                | Self::Sections
                | Self::Markers { .. }
                | Self::Tempo { .. }
                | Self::Fade(..)
                | Self::Region
                | Self::Takes { .. }
                | Self::Lane(_)
                | Self::Notes
                | Self::Audio { .. }
        )
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Edit => "menu-edit",
            Self::Functions => "menu-functions",
            Self::View => "menu-view",
            Self::Drag => "menu-drag",
            Self::Transpose => "menu-transpose",
            Self::Fade(..) => "menu-fade",
            Self::Snap => "menu-snap",
            Self::Division(_) => "menu-division",
            Self::Display => "menu-display",
            Self::Record => "menu-record",
            Self::Alternative(_) => "menu-alternative",
            Self::OpenAlternative => "menu-open-alternative",
            Self::MoreAlternatives => "menu-more-alternatives",
            Self::Track => "menu-track",
            Self::GlobalColour => "menu-global-colour",
            Self::Signatures(_) => "menu-signatures",
            Self::Chords { .. } => "menu-chords",
            Self::TrackColour(_) => "menu-track-colour",
            Self::Pitch => "menu-pitch",
            Self::FlexMode(_) => "menu-flex",
            Self::Inputs { .. } => "menu-inputs",
            Self::Sends { .. } => "menu-sends",
            Self::SideChain(_) => "menu-side-chain",
            Self::Outputs(_) => "menu-outputs",
            Self::AutomationMode(_) => "menu-automation-mode",
            Self::Parameters { .. } | Self::Knobs { .. } => "menu-parameters",
            Self::Curve { .. } => "menu-curve",
            Self::Knob(_) => "menu-knob",
            Self::Modulate { .. } => "menu-modulate",
            Self::Via { .. } => "menu-via",
            Self::GlobalTracks => "menu-global-tracks",
            Self::Sections => "menu-sections",
            Self::Markers { .. } => "menu-markers",
            Self::Tempo { .. } => "menu-tempo",
            Self::Region => "menu-region",
            Self::Takes { .. } => "menu-takes",
            Self::Lane(_) => "menu-lane",
            Self::Notes => "menu-notes",
            Self::Audio { .. } => "menu-audio",
        }
    }
}

type Run = dyn Fn(&mut ProjectWindow, &mut Window, &mut Context<ProjectWindow>);

struct Item {
    label: SharedString,
    key: String,
    checked: bool,
    /// Says what the items below it are about, and does nothing.
    is_heading: bool,
    action: Option<fn() -> Box<dyn Action>>,
    run: Rc<Run>,
}

impl Item {
    fn is_enabled(&self, window: &Window, cx: &Context<ProjectWindow>) -> bool {
        !self.is_heading
            && (self.action).is_none_or(|make| window.is_action_available(&*make(), cx))
    }
}

/// A command from the list, with its key.
fn command<A: Action + Default>(checked: bool) -> Item {
    let command = Command::of::<A>();
    Item {
        label: command.label().into(),
        key: command.key_hint(),
        action: Some(command.action),
        checked,
        is_heading: false,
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
        is_heading: false,
        run: Rc::new(|_, window, cx| window.dispatch_action(Box::new(A::default()), cx)),
    }
}

/// One of several values to choose from.
fn choice(
    label: impl Into<SharedString>,
    checked: bool,
    run: impl Fn(&mut ProjectWindow, &mut Context<ProjectWindow>) + 'static,
) -> Item {
    Item {
        label: label.into(),
        key: String::new(),
        action: None,
        checked,
        is_heading: false,
        run: Rc::new(move |shell, _, cx| run(shell, cx)),
    }
}

/// One that is there, but cannot be chosen.
fn dimmed(label: impl Into<SharedString>) -> Item {
    Item {
        action: Some(|| Box::new(NotNow)),
        ..choice(label, false, |_, _| {})
    }
}

fn heading(label: impl Into<SharedString>) -> Item {
    Item {
        is_heading: true,
        ..choice(label, false, |_, _| {})
    }
}

/// One of the two sliders for zoom in a bar, with its keys in the tip. `level` is from 0 to 1.
pub fn zoom_slider(
    id: &'static str,
    axis: Axis,
    level: f32,
    narrow: bool,
    window: &mut Window,
    cx: &mut App,
    on_change: impl Fn(f32, &mut Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    let (side, shape, tip) = match axis {
        Axis::Vertical => {
            let [lower, higher] = [
                Command::of::<ZoomVerticalOut>(),
                Command::of::<ZoomVerticalIn>(),
            ]
            .map(Command::key_hint);
            (
                "vertical",
                Icon::ZoomVertical,
                t!("Zoom Vertical   {lower} {higher}", lower, higher),
            )
        }
        Axis::Horizontal => {
            let [out, closer] =
                [Command::of::<ZoomOut>(), Command::of::<ZoomIn>()].map(Command::key_hint);
            let [minus, plus] = ["cmd--", "cmd-+"].map(written);
            let keys = held(gpui::Modifiers {
                control: true,
                alt: true,
                ..Default::default()
            });
            let tip = t!(
                "Zoom Horizontal   {out} {closer} or {minus} {plus}. Hold {keys} and drag around an area, or click to go back",
                out,
                closer,
                minus,
                plus,
                keys
            );
            ("horizontal", Icon::ZoomHorizontal, tip)
        }
    };
    let slider = widgets::slider(id, level, window, cx, on_change);
    let sign = icon(shape, 14.0, theme::text_dim());
    div()
        .id(side)
        .tooltip(widgets::tip(tip))
        .min_w(px(if narrow { 24. } else { 41. }))
        .flex()
        .items_center()
        .gap(px(3.0))
        .when(!narrow, |d| d.child(sign))
        .child(slider.flex_shrink(1.0).min_w(px(24.0)))
}

impl ProjectWindow {
    pub fn render_tracks_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let timeline = self.timeline.read(cx);
        let (grid, catch, used) = (timeline.grid, timeline.catch, timeline.tool);
        let drag_mode = timeline.drag_mode;
        let mut available = f32::from(window.viewport_size().width);
        if self.layout.inspector {
            available -= crate::project_window::layout::INSPECTOR_WIDTH;
        }
        if let Some(side) = self.layout.side {
            available -= side.width();
        }
        let transpose = self.keyboard_transpose(cx);
        // One more button, with a text as long as "−11  C→C♯".
        let compact = available < if transpose == 0 { 840. } else { 950. };
        let narrow = available < if transpose == 0 { 616. } else { 632. };
        // The smallest window has 616 beside each panel but Project Audio.
        let has_vertical = available >= 616. || transpose == 0;
        let drag_label = match drag_mode {
            _ if compact => t!("Drag"),
            moss_project_model::DragMode::Overlap => t!("Drag: Overlap"),
            moss_project_model::DragMode::NoOverlap => t!("Drag: No Overlap"),
            moss_project_model::DragMode::XFade => t!("Drag: X-Fade"),
        };
        let levels = timeline.viewport.zoom_levels(TRACK_HEIGHT);
        let mut slider = |id, axis, value, change: fn(ZoomLevels, f32) -> ZoomLevels| {
            let timeline = self.timeline.clone();
            zoom_slider(id, axis, value, narrow, window, cx, move |value, _, cx| {
                timeline.update(cx, |timeline, cx| {
                    let levels = timeline.viewport.zoom_levels(TRACK_HEIGHT);
                    timeline.set_zoom_levels(change(levels, value), cx);
                });
            })
        };
        let vertical = slider(
            "zoom-vertical",
            Axis::Vertical,
            levels.vertical,
            |levels, vertical| ZoomLevels { vertical, ..levels },
        );
        let horizontal = slider(
            "zoom-horizontal",
            Axis::Horizontal,
            levels.horizontal,
            |levels, horizontal| ZoomLevels {
                horizontal,
                ..levels
            },
        );
        let tool = |id, label, shape, tip, tool| {
            widgets::icon_button(id, label, shape, used == tool)
                .when(compact, |button| button.w(px(21.)))
                .tooltip(widgets::tip(tip))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.timeline.update(cx, |timeline, cx| {
                        timeline.tool = tool;
                        cx.notify();
                    });
                }))
        };
        let pointer = tool(
            "tool-pointer",
            t!("Pointer"),
            Icon::Pointer,
            t!("Pointer tool"),
            Tool::Pointer,
        );
        let draw = t!("Pencil tool. Draws automation and adds regions");
        let pencil = tool(
            "tool-pencil",
            t!("Pencil"),
            Icon::Pencil,
            draw,
            Tool::Pencil,
        );
        let cut = t!("Scissors tool. Click a region to split it there");
        let scissors = tool(
            "tool-scissors",
            t!("Scissors"),
            Icon::Scissors,
            cut,
            Tool::Scissors,
        );
        let gain = tool(
            "tool-gain",
            t!("Gain"),
            Icon::Gain,
            t!("Gain tool. Drag an audio region up or down to change its volume"),
            Tool::Gain,
        );
        // Nobody should have to guess why the keyboard plays other notes.
        let transpose = (transpose != 0).then(|| {
            let mut text = transpose_text(transpose);
            if compact {
                text.truncate(text.find(' ').unwrap_or(text.len()));
            }
            let button = widgets::toggle_in(theme::cycle(), Popup::Transpose.id(), text, true)
                .gap_1()
                .when(!narrow, |button| button.child(widgets::chevron()))
                .tooltip(widgets::tip(t!(
                    "Keyboard Transpose, for MIDI keyboards and Musical Typing"
                )));
            self.popup_on(Popup::Transpose, button, window, cx)
        });
        widgets::toolbar()
            .when(compact, |bar| bar.gap(px(3.)).px(px(3.)))
            .when(narrow, |bar| bar.gap(px(1.)))
            .child(self.popup_bar(
                [
                    (Popup::Edit, t!("Edit")),
                    (
                        Popup::Functions,
                        if compact { t!("Fn") } else { t!("Functions") },
                    ),
                    (Popup::View, t!("View")),
                ],
                window,
                cx,
            ))
            .child(
                widgets::group().child(
                    widgets::icon_button("catch", t!("Catch"), Icon::Catch, catch)
                        .when(narrow, |d| d.w(px(22.)))
                        .tooltip(widgets::tip(hint::<ToggleCatch>()))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.timeline
                                .update(cx, |timeline, cx| timeline.toggle_catch(cx));
                        })),
                ),
            )
            .child(
                widgets::group()
                    .child(pointer)
                    .child(pencil)
                    .child(scissors)
                    .child(gain),
            )
            .children(transpose)
            .child(div().flex_1())
            .child(widgets::group().child(self.popup_button(Popup::Drag, drag_label, window, cx)))
            .child(
                widgets::group()
                    .child(
                        widgets::icon_button("snap", t!("Snap"), Icon::Snap, grid.is_on)
                            .when(narrow, |d| d.w(px(22.)))
                            .tooltip(widgets::tip(hint::<ToggleSnap>()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.timeline
                                    .update(cx, |timeline, cx| timeline.toggle_snap(cx));
                            })),
                    )
                    .child(self.popup_button(
                        Popup::Snap,
                        if compact && grid.snap == Snap::Division {
                            t!("Div")
                        } else {
                            grid.snap.label().look_up()
                        },
                        window,
                        cx,
                    )),
            )
            // With everything open in the smallest window, its keys must do.
            .when(has_vertical, |bar| bar.child(vertical))
            .child(horizontal)
    }

    /// The menus of a part of the window, side by side.
    pub fn popup_bar<const N: usize>(
        &self,
        menus: [(Popup, &'static str); N],
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        widgets::group().children(
            menus
                .into_iter()
                .enumerate()
                .map(|(index, (popup, label))| {
                    let button = self.popup_button(popup, label, window, cx);
                    div()
                        .flex()
                        .items_center()
                        .when(index > 0, |row| {
                            let line = div().w(px(1.0)).h(px(12.0)).mr(px(1.0));
                            row.child(line.bg(theme::divider()))
                        })
                        .child(button)
                }),
        )
    }

    /// A button with its menu, if that is open.
    pub fn popup_button(
        &self,
        popup: Popup,
        label: impl Into<SharedString>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let id = popup.id();
        let button = widgets::menu_button(id, label, self.open_popup == Some(popup));
        self.popup_on(popup, button, window, cx)
    }

    /// Any button with its menu, if that is open.
    pub fn popup_on(
        &self,
        popup: Popup,
        button: Stateful<Div>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let button = button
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
        Self::after_the_next_frame(window, cx, move |this, _, cx| {
            if let Popup::Knob(of) = popup
                && this.knob_menu(of, cx).iter().all(Vec::is_empty)
            {
                return;
            }
            this.open_popup = Some(popup);
            this.popup_at = at;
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
        (popup.is_at_pointer()).then(|| self.render_popup(popup, window, cx))
    }

    pub fn render_popup(
        &self,
        popup: Popup,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut sections = self.popup_items(popup, window, cx);
        sections.retain(|items| !items.is_empty());
        // One list, in which a line can be scrolled to. The first line of a
        // section has the border above it.
        let rows = sections
            .into_iter()
            .enumerate()
            .flat_map(|(section, items)| {
                let items = items.into_iter().enumerate();
                items.map(move |(index, item)| (section > 0 && index == 0, item))
            });
        let rows = rows.enumerate().map(|(index, (has_border, item))| {
            div()
                .when(has_border, |row| {
                    row.mt_1()
                        .pt_1()
                        .border_t_1()
                        .border_color(theme::divider())
                })
                .child(popup_row(index, item, &self.popup_keys, window, cx))
        });
        // An interface may have more inputs than fit into a window.
        let most = window.viewport_size().height - px(16.0);
        let list = div()
            .id(format!("{}-list", popup.id()))
            .debug_selector(|| format!("{}-list", popup.id()))
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.popup_keys.scroll)
            .py_1()
            .flex()
            .flex_col()
            .text_size(px(13.0))
            .children(rows);
        // Covers the window, so that a click next to the menu only closes it.
        let backdrop =
            anchored().position(point(px(0.0), px(0.0))).child(
                div()
                    .occlude()
                    .w(px(10_000.0))
                    .h(px(10_000.0))
                    .on_any_mouse_down(cx.listener(|this, event, window, cx| {
                        this.close_popup(window, cx);
                        // As everywhere on the Mac, the next menu opens at once.
                        let is_done = this
                            .timeline
                            .update(cx, |t, cx| t.press_for_menu(event, window, cx));
                        if !is_done && this.layout.lower == Some(Lower::Editor) {
                            match this.edits_audio(cx) {
                                true => (this.audio)
                                    .update(cx, |a, cx| a.press_for_menu(event, window, cx)),
                                false => (this.roll)
                                    .update(cx, |r, cx| r.press_for_menu(event, window, cx)),
                            };
                        }
                    })),
            );
        let search = self.parameter_search.as_ref();
        let search = search.filter(|_| matches!(popup, Popup::Knobs { .. }));
        let list = div()
            .occlude()
            .max_h(most)
            .flex()
            .flex_col()
            .floating()
            .when_some(search, |list, search| {
                list.min_w(px(260.0))
                    .child(div().p_1().pb_0().child(search.field.clone()))
            })
            .child(list);
        let list = match popup.is_at_pointer() {
            true => anchored()
                .position(self.popup_at)
                .snap_to_window()
                .child(list),
            false => anchored().child(list),
        };
        div()
            .child(deferred(backdrop).priority(1))
            .child(deferred(list).priority(2))
    }

    /// Gives a key to the open menu. Returns false if it is for somebody else.
    pub fn popup_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(popup) = self.open_popup else {
            return false;
        };
        // What is typed goes to the search field, and Return there takes the first
        // that is found.
        let search = self.parameter_search.as_ref();
        if search.is_some_and(|search| search.field.focus_handle(cx).is_focused(window)) {
            match event.keystroke.key.as_str() {
                "up" | "down" => {}
                "enter" if widgets::is_held(event, cx) || self.popup_keys.has_mark() => {}
                _ => return false,
            }
        }
        let items = self.popup_items(popup, window, cx).into_iter().flatten();
        let mut items: Vec<_> = items.collect();
        let enabled: Vec<_> = items.iter().map(|i| i.is_enabled(window, cx)).collect();
        match self.popup_keys.press(event, &enabled, cx) {
            Some(MenuKey::Choose(index)) => {
                let item = items.swap_remove(index);
                self.close_popup(window, cx);
                (item.run)(self, window, cx);
            }
            Some(MenuKey::Close) => self.close_popup(window, cx),
            None => cx.notify(),
        }
        true
    }

    pub fn close_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_popup = None;
        self.popup_keys.reset();
        if let Some(Search {
            back: Some(back), ..
        }) = self.parameter_search.take()
        {
            back.focus(window, cx);
        }
        cx.notify();
    }

    #[cfg(test)]
    pub fn labels(&self, popup: Popup, window: &Window, cx: &Context<Self>) -> Vec<String> {
        let items = self.popup_items(popup, window, cx).into_iter().flatten();
        items.map(|item| item.label.to_string()).collect()
    }

    /// What stands at the right end of the lines.
    #[cfg(test)]
    pub fn keys(&self, popup: Popup, window: &Window, cx: &Context<Self>) -> Vec<String> {
        let items = self.popup_items(popup, window, cx).into_iter().flatten();
        items.map(|item| item.key).collect()
    }

    /// The items of a menu, in sections.
    fn popup_items(&self, popup: Popup, window: &Window, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let timeline = self.timeline.read(cx);
        let grid = timeline.grid;
        let roll = self.roll.focus_handle(cx).is_focused(window);
        match popup {
            Popup::Alternative(id) => self.alternative_items(id, cx),
            Popup::OpenAlternative => {
                let editor = self.document.read(cx).session().editor();
                self.alternative_items(editor.alternative(), cx)
            }
            Popup::MoreAlternatives => vec![self.more_alternatives()],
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
                        renamed::<Split>(t!("Split Notes at Playhead Position")),
                        renamed::<Join>(t!("Join Notes")),
                        renamed::<Repeat>(t!("Repeat Notes")),
                        renamed::<MoveToPlayhead>(t!("Move Notes to Playhead Position")),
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
                        renamed::<Quantize>(t!("Quantize Selected Notes"))
                    } else {
                        command::<Quantize>(false)
                    },
                    command::<TransposeUp>(false),
                    command::<TransposeDown>(false),
                    command::<TransposeOctaveUp>(false),
                    command::<TransposeOctaveDown>(false),
                ],
                if roll {
                    vec![
                        function::<ForceLegato>(t!("Force Legato")),
                        function::<RemoveOverlaps>(t!("Remove Overlaps")),
                    ]
                } else {
                    vec![command::<MuteRegions>(false), command::<LoopRegions>(false)]
                },
                vec![
                    command::<ToggleFlex>(false),
                    command::<SliceAtTransients>(false),
                    command::<SliceAtFlexMarkers>(false),
                    command::<NormalizeGain>(false),
                    command::<ResetFlex>(false),
                ],
                vec![
                    command::<SetRoundedLocators>(false),
                    command::<SetLocators>(false),
                ],
            ],
            Popup::View => vec![
                vec![
                    command::<ToggleCatch>(timeline.catch),
                    command::<FollowTrackStacks>(self.document.read(cx).session().follows_stacks()),
                    command::<ToggleAutomation>(timeline.automation.is_shown),
                ],
                vec![
                    command::<ToggleGlobalTracks>(timeline.globals.is_shown),
                    command::<ToggleArrangementTrack>(
                        timeline.globals.shows(GlobalTrack::Arrangement),
                    ),
                    command::<ToggleMarkerTrack>(timeline.globals.shows(GlobalTrack::Marker)),
                    command::<ToggleTempoTrack>(timeline.globals.shows(GlobalTrack::Tempo)),
                    command::<ToggleSignatureTrack>(timeline.globals.shows(GlobalTrack::Signature)),
                    command::<ToggleChordTrack>(timeline.globals.shows(GlobalTrack::Chord)),
                    command::<ConfigureGlobalTracks>(false),
                ],
                vec![
                    command::<ZoomToFit>(false),
                    command::<ZoomIn>(false),
                    command::<ZoomOut>(false),
                    command::<ZoomVerticalIn>(false),
                    command::<ZoomVerticalOut>(false),
                ],
            ],
            Popup::FlexMode(id) => {
                use moss_project_model::FlexMode::*;
                let active = self
                    .document
                    .read(cx)
                    .project()
                    .track(id)
                    .and_then(|t| t.flex);
                vec![
                    [None, Some(Slicing), Some(Polyphonic), Some(Pitch)]
                        .into_iter()
                        .map(|mode| {
                            choice(
                                mode.map_or(n!("Flex Off"), crate::audio_editor::mode_name)
                                    .look_up(),
                                active == mode,
                                move |s, cx| {
                                    s.document.update(cx, |w, cx| {
                                        let modes: Vec<_> = w
                                            .session()
                                            .selected_strips(id)
                                            .into_iter()
                                            .map(|t| (t, mode))
                                            .collect();
                                        w.change(cx, |s| s.set_flex_modes(&modes));
                                    });
                                    s.show_audio(cx);
                                },
                            )
                        })
                        .collect(),
                ]
            }
            Popup::Pitch => {
                use crate::audio_editor::PitchAction::*;
                vec![
                    [
                        (t!("Set to Perfect Pitch"), Perfect),
                        (t!("Set to Original Pitch"), Original),
                        (t!("Set Vibrato to 0"), Straight),
                        (t!("Reset All"), Reset),
                        (t!("Create MIDI Track from Flex Pitch Data"), Midi),
                    ]
                    .into_iter()
                    .map(|(name, action)| {
                        choice(name, false, move |s, cx| {
                            s.audio
                                .update(cx, |editor, cx| editor.pitch_command(action.clone(), cx));
                        })
                    })
                    .collect(),
                ]
            }
            Popup::Record => vec![
                vec![command::<CaptureRecording>(false)],
                self.overlapping_audio_items(cx),
                self.overlapping_midi_items(cx),
            ],
            Popup::Track => self.track_items(cx),
            Popup::TrackColour(id) => {
                let now = self
                    .document
                    .read(cx)
                    .project()
                    .track(id)
                    .and_then(|t| t.colour);
                vec![
                    COLOURS
                        .into_iter()
                        .map(|(name, colour)| {
                            choice(name.look_up(), now == colour, move |shell, cx| {
                                shell.document.update(cx, |w, cx| {
                                    w.change(cx, |s| s.set_track_colour(id, colour));
                                });
                            })
                        })
                        .collect(),
                ]
            }
            Popup::Inputs { track, channels } => self.input_items(track, channels, cx),
            Popup::Sends { track, send: None }
                if self
                    .document
                    .read(cx)
                    .session()
                    .selected_strips(track)
                    .len()
                    > 1 =>
            {
                self.route_tracks(track, true, cx)
            }
            Popup::Outputs(track)
                if self
                    .document
                    .read(cx)
                    .session()
                    .selected_strips(track)
                    .len()
                    > 1 =>
            {
                self.route_tracks(track, false, cx)
            }
            Popup::AutomationMode(track)
                if self
                    .document
                    .read(cx)
                    .session()
                    .selected_strips(track)
                    .len()
                    > 1 =>
            {
                self.track_modes(track, cx)
            }
            Popup::Sends { track, send } => self.send_items(track, send, cx),
            Popup::SideChain(slot) => self.side_chain_items(slot, cx),
            Popup::Outputs(track) => self.output_items(track, cx),
            Popup::AutomationMode(track) => self.mode_items(track, cx),
            Popup::Parameters { track, lane } => self.parameter_items(track, lane, cx),
            Popup::Knobs { track, lane, slot } => self.knob_items(track, lane, slot, cx),
            Popup::Curve { track, of, at } => self.curve_items(track, of, at, cx),
            Popup::Knob(of) => self.knob_menu(of, cx),
            Popup::Modulate { slot, target } => self.source_items(slot, target, cx),
            Popup::Via {
                slot,
                source,
                target,
            } => self.via_items(slot, (source, target), cx),
            Popup::GlobalTracks => self.global_items(cx),
            Popup::GlobalColour => self.global_colours(cx),
            Popup::Signatures(at) => self.signature_items(at, cx),
            Popup::Chords { at, id } => self.chord_items(at, id),
            Popup::Sections => self.section_items(cx),
            Popup::Markers { at } => self.marker_items(at, cx),
            Popup::Tempo { at, point } => self.tempo_items(at, point, cx),
            Popup::Region => self.region_items(cx),
            Popup::Takes { clip, take } => self.take_items(clip, take, cx),
            Popup::Lane(place) => self.lane_items(place, cx),
            Popup::Audio { marker, hit } => self.audio_items(marker, hit),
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
                    renamed::<Split>(t!("Split Notes at Playhead Position")),
                    renamed::<Join>(t!("Join Notes")),
                    renamed::<Repeat>(t!("Repeat Notes")),
                    renamed::<MoveToPlayhead>(t!("Move Notes to Playhead Position")),
                ],
                vec![
                    renamed::<Quantize>(t!("Quantize Selected Notes")),
                    command::<TransposeUp>(false),
                    command::<TransposeDown>(false),
                    command::<TransposeOctaveUp>(false),
                    command::<TransposeOctaveDown>(false),
                    function::<ForceLegato>(t!("Force Legato")),
                    function::<RemoveOverlaps>(t!("Remove Overlaps")),
                ],
            ],
            Popup::Drag => {
                use moss_project_model::DragMode::*;
                vec![
                    [
                        (t!("Overlap"), Overlap),
                        (t!("No Overlap"), NoOverlap),
                        (t!("X-Fade"), XFade),
                    ]
                    .map(|(label, mode)| {
                        choice(label, timeline.drag_mode == mode, move |shell, cx| {
                            shell.timeline.update(cx, |t, cx| {
                                t.drag_mode = mode;
                                cx.notify();
                            });
                            shell.document.update(cx, |w, cx| {
                                if let Err(error) = w.session().set_drag_mode(mode) {
                                    w.complain(error, cx);
                                }
                            });
                            cx.notify();
                        })
                    })
                    .into(),
                ]
            }
            Popup::Fade(id, incoming) => {
                use moss_project_model::FadeType::*;
                let selected = self
                    .document
                    .read(cx)
                    .project()
                    .clip(id)
                    .map(|c| c.fade_type);
                let mut items = vec![vec![choice(t!("Remove Fade"), false, move |shell, cx| {
                    shell.document.update(cx, |w, cx| {
                        w.edit(cx, |e| e.set_fade_length(&[id], incoming, 0.));
                    });
                })]];
                if !incoming {
                    items.push(
                        [
                            (t!("Out" as fade), Out),
                            ("X", X),
                            ("EqP", EqP),
                            ("X S", XS),
                        ]
                        .map(|(label, kind)| {
                            choice(label, selected == Some(kind), move |shell, cx| {
                                shell.document.update(cx, |w, cx| {
                                    w.edit(cx, |e| e.set_fade_type(&[id], kind));
                                });
                            })
                        })
                        .into(),
                    );
                }
                items
            }
            Popup::Snap => vec![
                Snap::ALL
                    .map(|snap| {
                        choice(
                            snap.label().look_up(),
                            grid.snap == snap,
                            move |shell, cx| {
                                shell.timeline.update(cx, |timeline, cx| {
                                    timeline.grid.snap = snap;
                                    timeline.grid.is_on = true;
                                    cx.notify();
                                });
                            },
                        )
                    })
                    .into(),
            ],
            Popup::Transpose => vec![
                vec![
                    command::<KeyboardTransposeUp>(false),
                    command::<KeyboardTransposeDown>(false),
                ],
                vec![command::<ResetKeyboardTranspose>(false)],
            ],
            Popup::Division(signature) => {
                let (fitting, others): (Vec<_>, Vec<_>) = DIVISIONS
                    .into_iter()
                    .partition(|it| fits(length(*it), signature));
                let line = |division| Item {
                    key: note_value(division),
                    ..choice(
                        format!("/{division}"),
                        grid.division == division,
                        move |shell, cx| {
                            shell.timeline.update(cx, |timeline, cx| {
                                timeline.grid.division = division;
                                cx.notify();
                            });
                        },
                    )
                };
                let mut items = vec![fitting.into_iter().map(line).collect()];
                if !others.is_empty() {
                    // The song can have other signatures, where they do fit.
                    let title = heading(t!("Do not fit {signature}", signature));
                    let others = others.into_iter().map(line);
                    items.push(std::iter::once(title).chain(others).collect());
                }
                items
            }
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

impl ProjectWindow {
    fn overlapping_audio_items(&self, cx: &Context<Self>) -> Vec<Item> {
        let preferences = self.document.read(cx).session().preferences();
        let now = preferences.overlapping_audio;
        let choices = OverlappingAudio::ALL.map(|overlapping| {
            choice(
                words::text("", overlapping.label()),
                overlapping == now,
                move |shell, cx| {
                    shell.set_overlapping_audio(overlapping, cx);
                },
            )
        });
        [heading(OVERLAPPING_AUDIO.look_up())]
            .into_iter()
            .chain(choices)
            .collect()
    }

    fn overlapping_midi_items(&self, cx: &Context<Self>) -> Vec<Item> {
        let preferences = self.document.read(cx).session().preferences();
        let now = preferences.overlapping_midi;
        let choices = OverlappingMidi::ALL.map(|overlapping| {
            choice(
                words::text("", overlapping.label()),
                overlapping == now,
                move |shell, cx| {
                    shell.set_overlapping_midi(overlapping, cx);
                },
            )
        });
        [heading(OVERLAPPING_MIDI.look_up())]
            .into_iter()
            .chain(choices)
            .collect()
    }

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
                t!(
                    "Take Over “{name}” from {who}",
                    name = slot.device.name(),
                    who = editor.name_of(owner)
                )
            }
            several => t!(
                several.len(),
                "Take Over {n} Instrument" | "Take Over {n} Instruments"
            ),
        };
        vec![renamed::<TakeOver>(label)]
    }

    /// Named after what the selected tracks and those in their stacks do now.
    fn freeze_item(&self, tracks: &[TrackId], cx: &Context<Self>) -> Option<Item> {
        let session = self.document.read(cx).session();
        let live = session.can_freeze(tracks);
        let has_changed = |id: &TrackId| session.freeze_state(*id) == FreezeState::Changed;
        Some(match (live.len(), session.can_unfreeze(tracks).len()) {
            // None can be frozen, or all are on their way.
            (0, 0) => return None,
            (0, 1) => command::<UnfreezeTrack>(false),
            (0, n) => renamed::<UnfreezeTrack>(t!(n, "Unfreeze {n} Track" | "Unfreeze {n} Tracks")),
            _ if live.iter().all(has_changed) => renamed::<FreezeTrack>(freeze_again(live.len())),
            (1, _) => command::<FreezeTrack>(false),
            (n, _) => renamed::<FreezeTrack>(t!(n, "Freeze {n} Track" | "Freeze {n} Tracks")),
        })
    }

    fn track_items(&self, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let w = self.document.read(cx);
        let track = w.selection().track.and_then(|id| w.project().track(id));
        let Some(track) = track else {
            return Vec::new();
        };
        let state = w.track_state(track.id);
        let id = track.id;
        let tracks = w.session().selected_tracks();
        let n = tracks.iter().filter(|&&t| t != TrackId::OUTPUT).count();
        let names = || {
            let mut items = match n {
                0 => vec![],
                1 => vec![
                    command::<RenameTrack>(false),
                    command::<DuplicateTrack>(false),
                    command::<DeleteTrack>(false),
                ],
                _ => vec![
                    renamed::<RenameTrack>(t!(n, "Rename {n} Track…" | "Rename {n} Tracks…")),
                    renamed::<DuplicateTrack>(t!(
                        n,
                        "Duplicate {n} Track" | "Duplicate {n} Tracks"
                    )),
                    renamed::<DeleteTrack>(t!(n, "Delete {n} Track" | "Delete {n} Tracks")),
                ],
            };
            if n > 0 {
                items.push(command::<CreateTrackStack>(false));
                if let Some(main) = w.stack_target() {
                    if w.project().stack_kind(main) == Some(moss_project_model::StackKind::Folder) {
                        items.push(command::<ConvertFolderStack>(false));
                    }
                    items.push(command::<FlattenTrackStack>(false));
                }
            }
            items.push(choice(t!("Track Color…"), false, move |shell, cx| {
                shell.open_popup = Some(Popup::TrackColour(id));
                cx.notify();
            }));
            items
        };
        let take_over = self.take_over_item(cx);
        let record = || switch::<ArmTrack>(t!("Record Enable"), state.armed);
        let freeze = self.freeze_item(&tracks, cx);
        let for_others = || renamed::<RenderTrack>(t!("Render for Others"));
        let can_render = tracks.iter().any(|&id| {
            w.project().slots(id).iter().any(|slot| {
                w.session().editor().slot_locked_by(slot.id).is_none()
                    && (slot.device.is_instrument() || !w.project().segments(id).is_empty())
            })
        });
        let can_arm = w.project().with_subtracks(&tracks).iter().any(|&id| {
            w.project().track(id).is_some_and(|t| t.kind.has_clips())
                && w.project()
                    .instrument(id)
                    .is_none_or(|s| w.session().editor().slot_locked_by(s.id).is_none())
        });
        if !track.kind.has_clips() {
            let (id, is_shown) = (track.id, track.is_shown);
            let show = choice(t!("Show in Tracks Area"), is_shown, move |shell, cx| {
                shell.document.update(cx, |w, cx| {
                    w.edit(cx, |e| e.show_in_tracks(&[id], !is_shown));
                });
            });
            let solo = switch::<SoloTrack>(t!("Solo"), state.soloed);
            return vec![
                names(),
                [switch::<MuteTrack>(t!("Mute"), track.muted)]
                    .into_iter()
                    .chain((n > 0).then_some(solo))
                    .chain(can_arm.then(record))
                    .chain(freeze)
                    .chain(can_render.then(for_others))
                    .collect(),
                (track.stack.is_none() && w.project().stack_kind(id).is_none())
                    .then_some(show)
                    .into_iter()
                    .collect(),
            ];
        }
        vec![
            take_over,
            names(),
            [
                Some(switch::<MuteTrack>(t!("Mute"), track.muted)),
                Some(switch::<SoloTrack>(t!("Solo"), state.soloed)),
                can_arm.then(record),
                freeze,
            ]
            .into_iter()
            .flatten()
            .collect(),
            (track.kind == TrackKind::Audio)
                .then(|| command::<ImportAudio>(false))
                .into_iter()
                .chain(can_render.then(for_others))
                .collect(),
            vec![
                command::<NewAudio>(false),
                command::<NewInstrument>(false),
                command::<NewTracks>(false),
            ],
        ]
    }

    fn route_tracks(&self, track: TrackId, send: bool, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let project = self.document.read(cx).project();
        let current = project.track(track).and_then(|t| t.output);
        let item = |name: String, to: Option<TrackId>, new: bool| {
            choice(name, !send && !new && current == to, move |shell, cx| {
                shell.document.update(cx, |w, cx| {
                    let mut tracks = w.session().selected_strips(track);
                    tracks.retain(|&t| t != TrackId::OUTPUT);
                    if send {
                        tracks.sort_by_key(|&t| t != track);
                        w.change(cx, |s| s.add_sends(&tracks, to));
                    } else if new {
                        w.edit(cx, |e| e.group_into_bus(&tracks, ""));
                    } else {
                        w.change(cx, |s| s.set_track_outputs(&tracks, to));
                    }
                });
            })
        };
        let mut menu = Vec::new();
        if !send && let Some(main) = project.track(TrackId::OUTPUT) {
            menu.push(vec![
                item(main.name.clone(), Some(main.id), false),
                item(t!("No Output").into(), None, false),
            ]);
        }
        let buses = project
            .buses()
            .into_iter()
            .filter(|t| t.id != track && !project.would_cycle(track, t.id));
        menu.push(
            buses
                .map(|t| item(t.name.clone(), Some(t.id), false))
                .collect(),
        );
        menu.push(vec![item(t!("New Bus").into(), None, true)]);
        menu
    }

    fn track_modes(&self, track: TrackId, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let session = self.document.read(cx).session();
        let project = session.project();
        let off = project.track(track).is_some_and(|t| t.ignores_automation);
        let label = if project.people().len() > 1 {
            t!("Off for Everybody")
        } else {
            t!("Off")
        };
        let item = |label: &'static str, mode: Option<moss_project_session::AutomationMode>| {
            let now = (!off).then(|| session.automation_mode(track));
            choice(label, mode == now, move |shell, cx| {
                shell.document.update(cx, |w, cx| {
                    let ids = w.session().selected_strips(track);
                    let ignore = mode.is_none() && !off;
                    if ids.iter().any(|&id| {
                        w.project()
                            .track(id)
                            .is_some_and(|t| t.ignores_automation != ignore)
                    }) && w.edit(cx, |e| e.ignore_automation(&ids, ignore)).is_none()
                    {
                        return;
                    }
                    if let Some(mode) = mode {
                        w.with_session(cx, |s| s.set_automation_mode(&ids, mode));
                    }
                });
            })
        };
        vec![
            vec![item(label, None)],
            (mixing::MODES)
                .map(|mode| item(mode_name(mode), Some(mode)))
                .into(),
        ]
    }

    fn input_items(&self, track: TrackId, channels: u16, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let session = self.document.read(cx).session();
        let chosen = session.track_input(track);
        let many = session.audio_tracks(&session.selected_strips(track)).len() > 1;
        let item = |input: InputChannels| {
            let track = track.raw();
            let label = if many {
                inputs_from(input)
            } else {
                input_name(input)
            };
            choice(label, input == chosen, move |shell, cx| {
                if many {
                    shell.document.update(cx, |w, cx| {
                        let ids = w.session().selected_strips(TrackId::from_raw(track));
                        w.change(cx, |s| s.set_track_inputs(&ids, input));
                    });
                } else {
                    shell.strip_event(&StripEvent::SetInput { track, input }, cx);
                }
            })
        };
        let (single, pairs) = InputChannels::choices(channels);
        let items = |inputs: Vec<InputChannels>| inputs.into_iter().map(item).collect();
        vec![items(single), items(pairs)]
    }

    fn region_items(&self, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let w = self.document.read(cx);
        let is_midi = !self.edits_audio(cx);
        let is_alias = w.selection().regions.iter().any(|id| w.is_alias(*id));
        let is_muted = w.selected_regions().all(|clip| clip.muted);
        let is_looped = (w.selected_regions()).all(|clip| clip.looped != Loop::Off);
        let mut selected = w.selected_regions();
        let one = selected.next().filter(|_| selected.next().is_none());
        let join = match one.is_some_and(|clip| clip.repeats()) {
            true => renamed::<Join>(t!("Join Loops into One Region")),
            false => command::<Join>(false),
        };
        let mut more = vec![
            switch::<MuteRegions>(t!("Mute"), is_muted),
            switch::<LoopRegions>(t!("Loop"), is_looped),
        ];
        if is_alias {
            more.push(command::<Independent>(false));
        }
        let open = |label: &'static str| Item {
            run: Rc::new(|shell, window, cx| shell.open_lower(Lower::Editor, window, cx)),
            ..choice(label, false, |_, _| {})
        };
        let convert = |name: &'static str, at| {
            choice(name, false, move |shell, cx| {
                shell.document.update(cx, |w, cx| {
                    if let [clip] = w.selection().regions.as_slice() {
                        let id = *clip;
                        w.change(cx, |s| s.slice_region(id, at));
                    } else {
                        w.complain(t!("Select one audio region to convert."), cx);
                    }
                });
            })
        };
        let inside = match is_midi {
            true => vec![
                open(t!("Open in Piano Roll")),
                command::<Quantize>(false),
                command::<TransposeUp>(false),
                command::<TransposeDown>(false),
                command::<TransposeOctaveUp>(false),
                command::<TransposeOctaveDown>(false),
            ],
            false => vec![
                open(t!("Open in Audio Editor")),
                convert(
                    t!("Convert to New Sampler Track · Hits"),
                    moss_project_session::SliceAt::Hits,
                ),
                convert(
                    t!("Convert to New Sampler Track · Flex Markers"),
                    moss_project_session::SliceAt::Flex,
                ),
                command::<Quantize>(false),
                command::<SliceAtTransients>(false),
                command::<SliceAtFlexMarkers>(false),
                command::<NormalizeGain>(false),
                command::<ResetFlex>(false),
            ],
        };
        let has_audio_takes = w.has_audio_takes();
        let for_audio = |item: Item| has_audio_takes.then_some(item);
        let takes = match w.selected_regions().any(|clip| clip.chosen.is_some()) {
            true => [
                Some(command::<ToggleTakes>(false)),
                Some(command::<PreviousTake>(false)),
                Some(command::<NextTake>(false)),
                for_audio(command::<NewComp>(false)),
                Some(command::<FlattenTakes>(false)),
                Some(command::<FlattenAndMerge>(false)),
                Some(command::<UnpackTakes>(false)),
                for_audio(command::<UnpackTakesToTracks>(false)),
            ]
            .into_iter()
            .flatten()
            .collect(),
            false if !is_midi && w.selection().regions.len() > 1 => {
                vec![command::<PackTakes>(false)]
            }
            false => Vec::new(),
        };
        vec![
            self.take_over_item(cx),
            takes,
            vec![
                command::<Cut>(false),
                command::<Copy>(false),
                command::<Paste>(false),
                command::<DeleteSelection>(false),
            ],
            vec![
                command::<RenameRegions>(false),
                command::<Split>(false),
                join,
                command::<Repeat>(false),
                command::<MoveToPlayhead>(false),
            ],
            more,
            inside,
        ]
    }

    /// What can be chosen, and what can be done with the one that is meant: the take
    /// under the pointer, or else what the region plays.
    fn take_items(&self, clip: ClipId, take: Option<TakeId>, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let w = self.document.read(cx);
        let region = w.project().clip(clip);
        let found = region.and_then(|region| {
            let folder = w.project().takes_of(region)?;
            Some((folder, region.chosen?.choice))
        });
        let Some((folder, chosen)) = found else {
            return Vec::new();
        };
        let item = |id: Choice| {
            let label = folder.name_of(id).to_owned();
            choice(label, id == chosen, move |shell, cx| {
                (shell.timeline).update(cx, |t, cx| t.choose_take(clip, id, cx));
            })
        };
        let comps = folder.comps.iter().rev().map(|comp| Choice::Comp(comp.id));
        let takes = folder.takes.iter().rev().map(|take| Choice::Take(take.id));
        let meant = take.map_or(chosen, Choice::Take);
        let name = folder.name_of(meant).to_owned();
        let rename = {
            let folder = folder.clone();
            Item {
                run: Rc::new(move |shell, window, cx| {
                    (shell.timeline).update(cx, |t, cx| t.rename_take(&folder, meant, window, cx));
                }),
                ..choice(t!("Rename “{name}”…", name), false, |_, _| {})
            }
        };
        let delete = choice(t!("Delete “{name}”", name), false, move |shell, cx| {
            (shell.timeline).update(cx, |t, cx| t.delete_take(meant, cx));
        });
        let quick_swipe = self.timeline.read(cx).takes.quick_swipe;
        // Takes of notes play as a whole, and stay on their track.
        let is_audio = folder.kind == TrackKind::Audio;
        let for_audio = |item: Item| is_audio.then_some(item);
        let new_comp = for_audio(command::<NewComp>(false));
        let mut back = vec![
            command::<FlattenTakes>(false),
            command::<FlattenAndMerge>(false),
            command::<UnpackTakes>(false),
        ];
        back.extend(for_audio(command::<UnpackTakesToTracks>(false)));
        let mut view = vec![command::<ToggleTakes>(false)];
        view.extend(for_audio(command::<ToggleQuickSwipe>(quick_swipe)));
        vec![
            comps.map(item).collect(),
            takes.map(item).collect(),
            new_comp.into_iter().chain([rename, delete]).collect(),
            back,
            view,
        ]
    }

    fn audio_items(
        &self,
        marker: Option<(ClipId, i64)>,
        hit: Option<(ClipId, i64)>,
    ) -> Vec<Vec<Item>> {
        let delete = marker.map(|(clip, frame)| Item {
            run: Rc::new(move |shell, window, cx| {
                shell.audio_event(&AudioEvent::DeleteMarker { clip, frame }, window, cx);
            }),
            ..choice(t!("Delete Flex Marker"), false, |_, _| {})
        });
        let split = hit.map(|(clip, frame)| {
            choice(
                t!("Split Region at This Transient"),
                false,
                move |shell, cx| {
                    shell.split_audio_at(clip, frame, cx);
                },
            )
        });
        vec![
            delete.into_iter().chain(split).collect(),
            vec![
                command::<Quantize>(false),
                command::<SliceAtTransients>(false),
                command::<SliceAtFlexMarkers>(false),
                command::<NormalizeGain>(false),
                command::<ResetFlex>(false),
            ],
            vec![
                command::<Cut>(false),
                command::<Copy>(false),
                command::<Paste>(false),
                command::<Split>(false),
                command::<Join>(false),
            ],
            vec![command::<ZoomToFit>(false)],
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
            choice(t!("Create Empty MIDI Region"), false, move |shell, cx| {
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

fn popup_row(
    index: usize,
    item: Item,
    keys: &MenuKeys,
    window: &Window,
    cx: &Context<ProjectWindow>,
) -> impl IntoElement + use<> {
    let enabled = item.is_enabled(window, cx);
    let Item {
        label,
        key,
        checked,
        is_heading,
        run,
        ..
    } = item;
    let row = div()
        // Two lines can have the same name, such as takes or choices in two groups.
        .id(index)
        .debug_selector(|| label.to_string())
        .relative()
        .h(px(24.0))
        .px_3()
        .flex()
        .items_center()
        .gap_2()
        .whitespace_nowrap()
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .when(is_heading, |row| {
            row.text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_dim())
        })
        .when(!enabled && !is_heading, |row| row.opacity(0.45))
        .when(enabled, |row| {
            let row = row
                .cursor_pointer()
                .hover(|style| style.bg(theme::accent_soft()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.close_popup(window, cx);
                    run(this, window, cx);
                }));
            keys.line(index, row)
        });
    widgets::findable(row, "menu-item", label.clone())
        .when(!is_heading, |row| row.child(widgets::check(checked)))
        .child(div().flex_1().child(label))
        .child(div().pl_4().text_color(theme::text_dim()).child(key))
}
