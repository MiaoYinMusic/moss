//! The control bar. What belongs together shares a capsule, and all of them are as
//! high as the LCD in the middle: the views and the transport are on its left, and
//! the clicks, the master volume, the people and their panels on its right.

use std::time::Duration;

use gpui::{
    App, ClickEvent, Context, Div, FontWeight, Hsla, MouseButton, MouseDownEvent, Pixels,
    SharedString, Stateful, Window, div, prelude::*, px,
};
use moss_project_model::{Bars, Bpm, MAX_TIME, OverlappingAudio, Ticks, TimeSignature};
use serde::{Deserialize, Serialize};

use crate::commands::{
    Command, Forward, PlayOrStop, Record, Rewind, ToggleAutopunch, ToggleCountIn, ToggleCycle,
    ToggleEditor, ToggleInspector, ToggleMessages, ToggleMetronome, ToggleMixer, TogglePeople,
    ToggleProjectAudio, ToggleUndoHistory, hint,
};
use crate::menus::{OpenMenu, Popup};
use crate::mixer::channel_strip::{db_text, decibels, fraction};
use crate::musical_time::{Position, time_text};
use crate::presenters::together::{self, Capsule, Shows, Together};
use crate::project_window::control_bar_input::Subject;
use crate::project_window::job_progress;
use crate::project_window::layout::{CONTROL_BAR_HEIGHT, Lower, Side};
use crate::project_window::workspace::{self, Workspace};
use crate::project_window::{ProjectWindow, together_popup};
use crate::timeline::grid::{division_in, finer, fits, length};
use crate::widgets::icons::Icon;
use crate::{widgets, widgets::theme};

/// Dragging a number by this much changes it by one.
const PIXELS_PER_STEP: f32 = 5.0;

/// What must always be there, for people who are alone.
const NEEDED: f32 = 1009.0;
/// The same without the Share button, in a project that is shared, and with the ring.
const WITH_OTHERS: f32 = 941.0;
const SKIP: f32 = 2.0 * (widgets::BAR_BUTTON + 1.0);
const VOLUME: f32 = 136.0;
const KEY: f32 = 62.0;
const LOAD: f32 = 46.0;
const STATUS: f32 = 150.0;
const DIVISION: f32 = 59.0;
/// The tempo, the signature and the division.
const PROJECT: f32 = 126.0 + DIVISION;
const DROPOUTS: f32 = 55.0;
/// What narrower gaps give back.
const TIGHT: f32 = 8.0 * 3.0;
/// A button for a side panel, if room is short.
const NARROW: f32 = 26.0;
const PANELS: f32 = Side::ALL.len() as f32 * (widgets::BAR_BUTTON - NARROW);

/// What there is room for, beyond what must be there.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Room {
    people: Shows,
    /// It is also in the toolbar over the tracks.
    division: bool,
    /// Narrower gaps.
    tight: bool,
    /// Rewind and forward.
    skip: bool,
    volume: bool,
    key: bool,
    /// How hard the computer works.
    load: bool,
    /// What must be said in words.
    status: bool,
    /// Wide buttons for the side panels.
    panels: bool,
    /// The Autopunch button fits without narrower gaps.
    wide: bool,
}

/// How the display makes place for something more important.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Lcd {
    key: bool,
    load: bool,
    /// The tempo, the signature and the time give way.
    only_first: bool,
    /// The division gives way to the load.
    no_division: bool,
}

impl Room {
    /// What is used most gets its place first. `people` is there in a shared project.
    fn of(width: f32, people: Option<&Capsule>, is_urgent: bool, has_dropouts: bool) -> Self {
        let needed = people.map_or(NEEDED, |it| WITH_OTHERS + it.width(Shows::All));
        let mut left = width - needed;
        let mut take = |wanted: f32| {
            let fits = left >= wanted;
            left -= if fits { wanted } else { 0.0 };
            fits
        };
        let room = Self {
            people: Shows::All,
            division: true,
            tight: false,
            skip: take(SKIP),
            volume: take(VOLUME),
            // With others there is no room to spare for the longer word Dropouts.
            load: take(if people.is_some() { DROPOUTS } else { LOAD }),
            key: take(KEY),
            // It takes the place of the ring.
            status: take(STATUS - job_progress::RING),
            panels: take(PANELS),
            wide: take(widgets::BAR_BUTTON + 1.0),
        };
        let Some(people) = people else { return room };

        let mut place = left + people.width(Shows::All);
        let mut division = DIVISION;
        if is_urgent && room.needs_lcd() {
            place += PROJECT - (STATUS - job_progress::RING);
            place -= if has_dropouts { DROPOUTS } else { 0.0 };
            division = 0.0;
        }
        // Each step gives up one thing more.
        let steps = [
            (Shows::All, true, false),
            (Shows::ShareFaces, true, false),
            (Shows::ShareFaces, false, false),
            (Shows::ShareFaces, false, true),
            (Shows::ShareIcon, false, true),
            (Shows::Number, false, true),
            (Shows::Halves, false, true),
        ];
        let fits = |&(shows, has_division, tight): &(Shows, bool, bool)| {
            let division = if has_division { 0.0 } else { division };
            let gaps = if tight { TIGHT } else { 0.0 };
            people.width(shows) <= place + division + gaps
        };
        let (people, division, tight) = steps.into_iter().find(fits).unwrap_or(steps[6]);
        Self {
            people,
            division,
            tight,
            ..room
        }
    }

    /// Without the volume, what is urgent takes the place of what the LCD says about the
    /// project.
    fn needs_lcd(&self) -> bool {
        !self.status && !self.volume
    }
}

/// What the LCD shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Display {
    /// With tempo and time signature.
    #[default]
    BeatsAndProject,
    BeatsAndTime,
    Beats,
    Time,
}

impl Display {
    pub const ALL: [Self; 4] = [
        Self::BeatsAndProject,
        Self::BeatsAndTime,
        Self::Beats,
        Self::Time,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::BeatsAndProject => t!("Beats & Project"),
            Self::BeatsAndTime => t!("Beats & Time"),
            Self::Beats => t!("Beats"),
            Self::Time => t!("Time"),
        }
    }
}

/// A number in the LCD. Drag it up or down, or double-click to type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Number {
    Bar,
    Beat,
    Division,
    Tick,
    Hours,
    Minutes,
    Seconds,
    Millis,
    Tempo,
    SignatureBeats,
    SignatureUnit,
}

#[derive(Clone, Copy, Debug)]
pub struct NumberDrag {
    number: Number,
    pressed_at: Pixels,
    /// The playhead at that moment.
    from: Ticks,
    steps: i64,
}

impl ProjectWindow {
    pub fn render_control_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let session = self.document.read(cx).session();
        let transport = session.transport().clone();
        let counts_in = session.preferences().count_in_bars > 0;
        let has_audio = self.output_problem.is_none();
        let width = window.viewport_size().width.as_f32();
        let microphone = self.people.microphone_button(session);
        // These must be seen in every window: why there is no sound, and the only
        // job that was asked for and can be cancelled. They take the place of the
        // master volume, which is also in the inspector.
        // Everything else that takes time is only a ring, which says more when asked.
        let is_urgent = !has_audio || self.jobs.bounce().is_some();
        let people = self.people.capsule(microphone.is_some());
        let room = Room::of(width, people.as_ref(), is_urgent, self.has_dropouts);
        let status = is_urgent.then(|| self.render_status(cx)).flatten();
        let ring = (!is_urgent).then(|| job_progress::ring(&self.jobs, cx));
        let needs_place = is_urgent && !room.status;
        let has_volume = room.volume && has_audio && !needs_place;
        let lcd = Lcd {
            key: room.key,
            load: room.load || self.has_dropouts,
            only_first: is_urgent && room.needs_lcd() || self.has_dropouts && !room.division,
            no_division: !room.division || self.has_dropouts && !room.load,
        };
        let volume = has_volume.then(|| self.render_volume(window, cx));
        let click = widgets::capsule()
            .child(
                widgets::bar_button("count-in", t!("Count-in"), counts_in.then(theme::click))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("1234")
                    .tooltip(widgets::tip(hint::<ToggleCountIn>()))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_count_in(cx))),
            )
            .child(
                bar_icon(
                    "metronome",
                    t!("Click"),
                    Icon::Metronome,
                    transport.metronome.then(theme::click),
                )
                .tooltip(widgets::tip(hint::<ToggleMetronome>()))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_metronome(cx))),
            );
        let gap = px(match (room.tight, room.wide) {
            (true, _) => 3.0,
            (_, true) => 10.0,
            _ => 6.0,
        });
        let share = self
            .people
            .share_button(people.as_ref(), room.people)
            .on_click(cx.listener(|this, _, window, cx| this.open_share(window, cx)))
            .children(self.people.agent_popup(match self.shows_bubble() {
                true => together_popup::BELOW_BUBBLE,
                false => 130.0,
            }));
        let halves = self.people.together();
        let halves = halves.map(|it| self.render_halves(it, room.people, window, cx));
        let help = match room.people {
            Shows::Halves => {
                self.together_popup.take_if(|it| it.is_help());
                None
            }
            _ => self.render_together_help(cx),
        };
        let microphone = microphone.map(|button| {
            button.on_click(cx.listener(|this, _, _, cx| {
                (this.document).update(cx, Workspace::toggle_call_microphone);
            }))
        });
        div()
            .flex_none()
            .h(px(CONTROL_BAR_HEIGHT))
            .px(gap)
            .flex()
            .items_center()
            .gap(gap)
            .bg(theme::bar())
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .map(|left| match needs_place {
                        true => left.flex_none(),
                        false => left.flex_auto(),
                    })
                    .flex()
                    .justify_between()
                    .gap(gap)
                    .child(self.render_views(cx))
                    .child(self.render_transport(room.skip, cx)),
            )
            .child(self.render_lcd(lcd, window, cx))
            .child(
                div()
                    .flex_auto()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(gap)
                    .child(click)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .justify_center()
                            .children(
                                status.map(|it| it.flex_1().min_w_0().max_w(px(STATUS + 50.0))),
                            )
                            .children(ring),
                    )
                    .children(volume)
                    .child(
                        widgets::capsule()
                            .gap(px(together::GAP))
                            .children(microphone)
                            .children(halves)
                            .children(help)
                            .child(share),
                    )
                    .child(self.render_panels(room.panels, cx)),
            )
    }

    /// Whether I play alone or together with the others.
    fn render_halves(
        &self,
        together: &Together,
        shows: Shows,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let light = together.light(Some(shows), window, cx);
        let halves = [false, true].map(|on| {
            let tip = together::tip(cx.entity(), on, |window| window.people.together());
            let choose = cx.listener(move |this, _, _, cx| this.play_together(on, cx));
            (together.half(on, Some(shows), &light, choose))
                // The bubble hangs where the tooltip would be.
                .when(!self.shows_bubble(), |half| half.tooltip(tip))
                .children(on.then(|| self.render_bubble(cx)).flatten())
        });
        together.with_light(halves, Some(shows), &light, window)
    }

    /// What can be seen of the project, left of it and below it.
    fn render_views(&self, cx: &Context<Self>) -> Div {
        let lower = self.layout.lower;
        let lit = |on: bool| on.then(theme::lit);
        widgets::capsule()
            .child(
                bar_icon(
                    "inspector",
                    t!("Inspector"),
                    Icon::Inspector,
                    lit(self.layout.inspector),
                )
                .tooltip(widgets::tip(hint::<ToggleInspector>()))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_inspector(cx))),
            )
            .child(
                bar_icon(
                    "mixer-toggle",
                    t!("Mixer"),
                    Icon::Mixer,
                    lit(lower == Some(Lower::Mixer)),
                )
                .tooltip(widgets::tip(hint::<ToggleMixer>()))
                .on_click(
                    cx.listener(|this, _, window, cx| this.toggle_lower(Lower::Mixer, window, cx)),
                ),
            )
            .child(
                bar_icon(
                    "editor-toggle",
                    t!("Editor"),
                    Icon::PianoRoll,
                    lit(lower == Some(Lower::Editor)),
                )
                .tooltip(widgets::tip(hint::<ToggleEditor>()))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_lower(Lower::Editor, window, cx);
                })),
            )
    }

    fn render_panels(&self, wide: bool, cx: &Context<Self>) -> Div {
        let unread = self.document.read(cx).notices.unread() > 0;
        widgets::capsule().children(Side::ALL.map(|side| {
            let (id, shape, tip) = match side {
                Side::Audio => ("side-audio", Icon::Wave, hint::<ToggleProjectAudio>()),
                Side::People => ("side-people", Icon::People, hint::<TogglePeople>()),
                Side::History => ("side-history", Icon::History, hint::<ToggleUndoHistory>()),
                Side::Messages => ("side-messages", Icon::Messages, hint::<ToggleMessages>()),
            };
            let is_on = self.layout.side == Some(side);
            bar_icon(id, side.label(), shape, is_on.then(theme::lit))
                .when(!wide, |button| button.w(px(NARROW)))
                .relative()
                .when(side == Side::Messages && unread && !is_on, |button| {
                    button.child(
                        div()
                            .debug_selector(|| "unread".to_owned())
                            .absolute()
                            .top(px(5.0))
                            .right(px(7.0))
                            .size(px(8.0))
                            .rounded_full()
                            .border_1()
                            .border_color(theme::capsule())
                            .bg(theme::accent()),
                    )
                })
                .tooltip(widgets::tip(tip))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.toggle_side(side, window, cx);
                }))
        }))
    }

    fn render_transport(&self, has_skip: bool, cx: &Context<Self>) -> Div {
        let session = self.document.read(cx).session();
        let transport = session.transport().clone();
        let overlapping = session.preferences().overlapping_audio;
        widgets::capsule()
            .when(has_skip, |buttons| {
                buttons
                    .child(
                        bar_icon("rewind", t!("Rewind"), Icon::Rewind, None)
                            .tooltip(widgets::tip(hint::<Rewind>()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.timeline
                                    .update(cx, |timeline, cx| timeline.go_to_previous_bar(cx));
                            })),
                    )
                    .child(
                        bar_icon("forward", t!("Forward"), Icon::Forward, None)
                            .tooltip(widgets::tip(hint::<Forward>()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.timeline
                                    .update(cx, |timeline, cx| timeline.go_to_next_bar(cx));
                            })),
                    )
            })
            .child(
                bar_icon("stop", t!("Stop"), Icon::Stop, None)
                    .tooltip(widgets::tip(t!("Stop. Again, Go to Beginning")))
                    .on_click(cx.listener(|this, _, _, cx| this.press_stop(cx))),
            )
            .child(
                bar_icon(
                    "play",
                    t!("Play"),
                    Icon::Play,
                    transport.playing.then(theme::accent),
                )
                .tooltip(widgets::tip(hint::<PlayOrStop>()))
                .on_click(cx.listener(|this, _, _, cx| this.press_play(cx))),
            )
            .child(
                widgets::bar_icon(
                    "record",
                    t!("Record"),
                    match overlapping {
                        OverlappingAudio::TakeFolder => Icon::Record,
                        OverlappingAudio::NewRegion => Icon::RecordNewRegion,
                    },
                    theme::alarm(),
                    transport.recording.then(theme::alarm),
                )
                .tooltip(widgets::tip(record_hint(overlapping)))
                .on_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if widgets::wants_menu(event) {
                        let (popup, at) = (Popup::Record, event.position);
                        this.open_menu(&OpenMenu { popup, at }, window, cx);
                    }
                }))
                .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                    if widgets::is_primary_click(event.modifiers()) {
                        this.record(cx);
                    }
                })),
            )
            .child(
                bar_icon(
                    "cycle",
                    t!("Cycle"),
                    Icon::Cycle,
                    transport.cycle_is_on.then(theme::cycle),
                )
                .tooltip(widgets::tip(hint::<ToggleCycle>()))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.timeline
                        .update(cx, |timeline, cx| timeline.toggle_cycle(cx));
                })),
            )
            .child(
                bar_icon(
                    "autopunch",
                    t!("Autopunch"),
                    Icon::Autopunch,
                    transport.punch_is_on.then(theme::alarm),
                )
                .tooltip(widgets::tip(hint::<ToggleAutopunch>()))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.timeline
                        .update(cx, |timeline, cx| timeline.toggle_autopunch(cx));
                })),
            )
    }

    /// The master volume, with the levels that leave Moss in its groove.
    fn render_volume(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let db = self.document.read(cx).session().master_volume() as f32;
        let silent = moss_project_model::MIN_VOLUME_DB as f32;
        let value = if db <= silent { 0.0 } else { fraction(db) };
        let shell = cx.weak_entity();
        let levels = Some(self.meters.levels);
        let slider = widgets::slider_with(
            "master-volume",
            value,
            levels,
            window,
            cx,
            move |value, _, cx| {
                let db = decibels(value).max(silent);
                // The window may be closing.
                let _ = shell.update(cx, |shell, cx| {
                    shell.document.update(cx, |w, cx| {
                        w.session_mut().set_master_volume(db.into());
                        cx.notify();
                    })
                });
            },
        );
        let text = match db <= silent {
            true => "−∞".to_owned(),
            false => db_text(db),
        };
        div()
            .id("master")
            .flex_none()
            .flex()
            .items_center()
            .child(slider.w(px(92.0)))
            .child(
                div()
                    .w(px(34.0))
                    .text_size(px(11.0))
                    .text_right()
                    .font_features(widgets::even_digits())
                    .text_color(theme::text_dim())
                    .child(text),
            )
            .tooltip(widgets::tip(t!(
                "Master volume, only on this {computer}",
                computer = computer!()
            )))
            .into_any_element()
            .map(|volume| div().flex_none().child(volume))
    }

    /// Why there is no sound, or else how far the bounce is.
    fn render_status(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let small = div()
            .id("status")
            .debug_selector(|| "status".to_owned())
            .text_size(px(11.0))
            .line_height(px(14.0))
            .text_color(theme::text_dim());
        let session = self.document.read(cx).session();
        if let Some(problem) = &self.output_problem {
            let problem = div().line_clamp(3).child(problem.clone());
            return Some(small.text_color(theme::alarm()).child(problem));
        }
        let job = self.jobs.bounce()?;
        let id = session.bounce_jobs().next().map(|(id, _)| id);
        // A release on the next job must not finish the previous button's click.
        let cancel = div().id(format!("cancel-{id:?}")).child(
            widgets::button("cancel-bounce", t!("Cancel")).on_click(cx.listener(
                move |this, event: &gpui::ClickEvent, _, cx| {
                    if event.click_count() > 1 {
                        return;
                    }
                    if let Some(id) = id {
                        this.document.update(cx, |w, cx| {
                            w.with_session(cx, |session| session.cancel(id));
                        });
                    }
                },
            )),
        );
        let words = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                widgets::text("job", job_progress::title(job))
                    .flex_1()
                    .truncate(),
            )
            .child(cancel);
        Some(
            small
                .child(words)
                .child(widgets::progress(job_progress::done(job)).mt(px(5.0)))
                // The bounce may wait for something else.
                .tooltip(job_progress::list(&cx.entity())),
        )
    }

    // ---- LCD -------------------------------------------------------------

    fn render_lcd(
        &mut self,
        room: Lcd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let display = self.layout.display;
        let shows_beats = display != Display::Time;
        let shows_time =
            display == Display::Time || display == Display::BeatsAndTime && !room.only_first;
        let shows_project = display == Display::BeatsAndProject && !room.only_first;
        let shows_division = shows_project && !room.no_division;
        if !shows_division && matches!(self.open_popup, Some(Popup::Division(_))) {
            // The menu goes with its button. Unseen, it would still take the keys.
            self.close_popup(window, cx);
        }
        let mut parts = Vec::new();
        parts.extend(shows_beats.then(|| self.render_beats(cx)));
        parts.extend(shows_time.then(|| self.render_time(cx)));
        if shows_project {
            parts.push(self.render_tempo(cx));
            parts.push(self.render_signature(cx));
            parts.extend(room.key.then(|| self.render_key(cx)));
            parts.extend(shows_division.then(|| self.render_division(window, cx)));
        }
        parts.extend(room.load.then(|| self.render_load(cx)));
        // Without a MIDI server, or where Moss does not know it yet, nothing can arrive.
        let hears_midi = (self.document.read(cx).session().keyboards().problem()).is_none();
        let hint = match hears_midi {
            true => t!("What the display shows.\nThe dot lights up when MIDI arrives."),
            false => t!("What the display shows"),
        };
        let choose = div()
            .id(Popup::Display.id())
            .debug_selector(|| Popup::Display.id().to_owned())
            .w(px(20.0))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|style| style.bg(theme::divider()))
            .tooltip(widgets::tip(hint))
            .child(widgets::chevron())
            .children(hears_midi.then(|| midi_dot(self.status.midi_is_lit)));
        div()
            .debug_selector(|| "lcd".to_owned())
            .flex_none()
            .h(px(widgets::BAR_ITEM))
            .flex()
            .items_center()
            .overflow_hidden()
            .rounded(px(10.0))
            .bg(theme::lcd())
            .border_1()
            .border_color(theme::divider())
            .children(parts.into_iter().enumerate().map(|(index, part)| {
                div()
                    .h_full()
                    .px(px(7.0))
                    .flex()
                    .items_center()
                    .when(index > 0, |part| {
                        part.border_l_1().border_color(theme::divider())
                    })
                    .child(part)
            }))
            .child(
                self.popup_on(
                    Popup::Display,
                    widgets::findable(choose.relative(), Popup::Display.id(), t!("Display")),
                    window,
                    cx,
                )
                .h_full(),
            )
    }

    /// The text field, if this is being typed in the LCD.
    fn lcd_field(&self, matches: impl Fn(Subject) -> bool, width: f32) -> Option<Div> {
        let entry = self.entry.as_ref()?;
        (!entry.in_dialog && matches(entry.subject))
            .then(|| div().w(px(width)).child(entry.field.clone()))
    }

    fn render_beats(&self, cx: &mut Context<Self>) -> Div {
        if let Some(field) = self.lcd_field(|s| s == Subject::Position, 160.0) {
            return field;
        }
        let position = {
            let timeline = self.timeline.read(cx);
            let bars = self.document.read(cx).project().bars();
            let division = timeline.grid.division_length();
            Position::of(self.status.playhead as Ticks, bars, division)
        };
        let big = |text: String, places| Digits::new(text, places, true);
        let small = |text: String, places| Digits::new(text, places, false);
        let numbers = [
            (
                "lcd-bar",
                t!("Bar"),
                big(position.bar.to_string(), 3),
                48.0,
                Number::Bar,
            ),
            (
                "lcd-beat",
                t!("Beat"),
                big(position.beat.to_string(), 0),
                28.0,
                Number::Beat,
            ),
            (
                "lcd-division",
                t!("Div"),
                small(position.division.to_string(), 0),
                26.0,
                Number::Division,
            ),
            (
                "lcd-tick",
                t!("Tick"),
                small(position.tick.to_string(), 3),
                34.0,
                Number::Tick,
            ),
        ];
        div()
            .flex()
            .gap(px(4.0))
            .children(numbers.map(|(id, label, digits, width, number)| {
                self.lcd_number(id, digits, number, cx)
                    .w(px(width))
                    .child(caption(label))
            }))
    }

    fn render_time(&self, cx: &mut Context<Self>) -> Div {
        if let Some(field) = self.lcd_field(|s| s == Subject::Time, 136.0) {
            return field;
        }
        let tempo = self.document.read(cx).project().tempo();
        let text = time_text(self.status.playhead, tempo);
        let parts: Vec<_> = text.split([':', '.']).map(str::to_owned).collect();
        let numbers = [
            ("lcd-hours", t!("Hr"), Number::Hours),
            ("lcd-minutes", t!("Min"), Number::Minutes),
            ("lcd-seconds", t!("Sec"), Number::Seconds),
            ("lcd-millis", t!("Ms"), Number::Millis),
        ];
        div()
            .flex()
            .gap(px(4.0))
            .children(
                parts
                    .into_iter()
                    .zip(numbers)
                    .map(|(part, (id, label, number))| {
                        self.lcd_number(id, Digits::new(part, 0, false), number, cx)
                            .min_w(px(30.0))
                            .child(caption(label))
                    }),
            )
    }

    fn render_tempo(&self, cx: &mut Context<Self>) -> Div {
        if let Some(field) = self.lcd_field(|s| matches!(s, Subject::Tempo { .. }), 64.0) {
            return field;
        }
        let tempo = Digits::new(format!("{:.2}", self.shown_tempo(cx).get()), 0, false);
        div().child(
            self.lcd_number("lcd-tempo", tempo, Number::Tempo, cx)
                .w(px(56.0))
                .child(caption(t!("Tempo"))),
        )
    }

    fn render_signature(&self, cx: &mut Context<Self>) -> Div {
        let is_signature = |subject| matches!(subject, Subject::Signature { .. });
        if let Some(field) = self.lcd_field(is_signature, 52.0) {
            return field;
        }
        let signature = self.shown_signature(cx);
        let part = |id, value: u8, number| {
            let digits = Digits::new(value.to_string(), 0, false);
            self.lcd_number(id, digits, number, cx)
        };
        div()
            .min_w(px(40.0))
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .flex()
                    .child(part(
                        "lcd-signature",
                        signature.beats(),
                        Number::SignatureBeats,
                    ))
                    .child(small_digits("/"))
                    .child(part("lcd-unit", signature.unit(), Number::SignatureUnit)),
            )
            .child(caption(t!("Time" as music)))
    }

    fn render_key(&self, cx: &mut Context<Self>) -> Div {
        let key = self
            .document
            .read(cx)
            .project()
            .keys()
            .at(self.status.playhead as Ticks);
        let tonic = key.tonic().to_string().replace('#', "♯").replace('b', "♭");
        let text = match key.is_minor() {
            true => t!("{tonic}min", tonic),
            false => t!("{tonic}maj", tonic),
        };
        let button = div()
            .id("lcd-key")
            .debug_selector(|| "lcd-key".to_owned())
            .relative()
            .min_w(px(46.0))
            .flex()
            .flex_col()
            .items_center()
            .cursor_pointer()
            .tooltip(widgets::tip(t!("Change the key at the playhead")))
            .child(small_digits(text.clone()))
            .child(caption(t!("Key" as music)))
            .on_click(cx.listener(|this, _, window, cx| {
                let w = this.document.read(cx);
                let at = w.playhead() as Ticks;
                if let Some((start, _)) = w
                    .project()
                    .keys()
                    .iter()
                    .take_while(|(t, _)| *t <= at)
                    .last()
                {
                    this.open_entry(Subject::Key { start }, true, window, cx);
                }
            }));
        div().child(widgets::findable(button, "lcd-key", text))
    }

    /// How a bar is divided, which is also what things snap to.
    fn render_division(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let division = self.timeline.read(cx).grid.division;
        let text = format!("/{division}");
        let signature = self.shown_signature(cx);
        let popup = match self.open_popup {
            Some(open @ Popup::Division(_)) => open,
            _ => Popup::Division(signature),
        };
        let id = popup.id();
        let is_used = fits(length(division), signature);
        let tip = match finer(division, signature).filter(|_| !is_used) {
            None => t!("The length of a division").to_owned(),
            Some(finer) => t!(
                "/{division} does not fit {signature}, so only the beats have lines.\n/{finer} fits and covers every position of /{division}.",
                division,
                signature,
                finer
            ),
        };
        let button = div()
            .id(id)
            .debug_selector(|| id.to_owned())
            .relative()
            .min_w(px(40.0))
            .flex()
            .flex_col()
            .items_center()
            .cursor_pointer()
            .tooltip(widgets::tip(tip))
            .child(
                small_digits(text.clone())
                    .when(!is_used, |text| text.text_color(theme::text_dim())),
            )
            .child(caption(t!("Division")));
        self.popup_on(popup, widgets::findable(button, id, text), window, cx)
    }

    /// How hard the computer works, or for a while how often the sound has been
    /// interrupted. The rest is told when somebody asks.
    fn render_load(&self, cx: &Context<Self>) -> Div {
        let percent = self.status.cpu_percent;
        let dropouts = self.meters.underruns + self.late_blocks;
        let (number, name, is_much) = match self.has_dropouts {
            true => (dropouts.to_string(), t!("Dropouts"), true),
            false => (format!("{percent}%"), t!("CPU"), percent >= 80),
        };
        let shell = cx.entity().downgrade();
        div().child(
            div()
                .id("load")
                .debug_selector(|| "load".to_owned())
                .w(px(if self.has_dropouts { 40.0 } else { 32.0 }))
                .flex()
                .flex_col()
                .items_center()
                .tooltip(widgets::hide_tip_while_menu_is_open(move |_, cx| {
                    cx.new(|cx| {
                        let Some(shell) = shell.upgrade() else {
                            return widgets::Tip(String::new());
                        };
                        cx.observe(&shell, |tip: &mut widgets::Tip, shell, cx| {
                            let about = shell.read(cx).load_tip(cx);
                            if tip.0 != about {
                                tip.0 = about;
                                cx.notify();
                            }
                        })
                        .detach();
                        widgets::Tip(shell.read(cx).load_tip(cx))
                    })
                    .into()
                }))
                .child(small_digits(number).when(is_much, |text| text.text_color(theme::cycle())))
                .child(caption(name)),
        )
    }

    fn load_tip(&self, cx: &App) -> String {
        let document = self.document.read(cx);
        if document.is_closed() {
            return String::new();
        }
        let output = document.session().output();
        let dropouts = self.meters.underruns + self.late_blocks;
        let mut about = match &self.output_problem {
            Some(problem) => problem.to_string(),
            None => t!(
                "{device}\n{khz} kHz, {frames} frames, {ms} ms",
                device = output.device,
                khz = format_args!("{:.1}", output.sample_rate / 1e3),
                frames = output.buffer_frames,
                ms = format_args!("{:.0}", output.latency.as_secs_f64() * 1e3),
            ),
        };
        if self.output_problem.is_none() || dropouts > 0 {
            about.push('\n');
            about.push_str(&t!(dropouts, "{n} dropout" | "{n} dropouts"));
        }
        if self.late_blocks > 0 {
            about.push('\n');
            about.push_str(&t!(
                self.late_blocks,
                "{n} late plug-in block" | "{n} late plug-in blocks"
            ));
            if let Some(name) = &self.late_track {
                about.push('\n');
                about.push_str(&t!("Most late blocks on “{name}”", name));
            }
        }
        about
    }

    fn lcd_number(
        &self,
        id: &'static str,
        digits: Digits,
        number: Number,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(|| id.to_owned())
            .flex()
            .flex_col()
            .items_center()
            .cursor_row_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event, window, cx| {
                    this.press_number(number, event, window, cx);
                }),
            )
            .child(digits)
    }

    fn press_number(
        &mut self,
        number: Number,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let playhead = self.document.read(cx).playhead() as Ticks;
        if event.click_count < 2 {
            self.number_drag = Some(NumberDrag {
                number,
                pressed_at: event.position.y,
                from: playhead,
                steps: 0,
            });
            return cx.notify();
        }
        self.number_drag = None;
        let subject = match number {
            Number::Bar | Number::Beat | Number::Division | Number::Tick => Subject::Position,
            Number::Hours | Number::Minutes | Number::Seconds | Number::Millis => Subject::Time,
            Number::Tempo => Subject::Tempo {
                point: (self.document.read(cx).project().tempo_point_at(playhead)).id,
            },
            Number::SignatureBeats | Number::SignatureUnit => Subject::Signature {
                start: self.signature_at(playhead, cx).0,
            },
        };
        // Otherwise the press would move the focus to the window right after.
        window.prevent_default();
        self.open_entry(subject, false, window, cx);
    }

    /// `y` is where the pointer is, or `None` after the button was released.
    pub fn drag_number(&mut self, y: Option<Pixels>, cx: &mut Context<Self>) {
        let Some(mut drag) = self.number_drag else {
            return;
        };
        let Some(y) = y else {
            let command = self.command_of(drag, cx);
            self.number_drag = None;
            if let Some(command) = command {
                self.perform(command, cx);
            }
            return cx.notify();
        };
        let steps = ((drag.pressed_at - y) / px(PIXELS_PER_STEP)) as i64;
        if steps == drag.steps {
            return;
        }
        drag.steps = steps;
        self.number_drag = Some(drag);
        let project = self.document.read(cx).project();
        let division = self.timeline.read(cx).grid.division_length();
        let to = playhead_after(drag, project.bars(), division, project.tempo());
        if let Some(tick) = to {
            self.timeline
                .update(cx, |timeline, cx| timeline.go_to(tick, cx));
        }
        cx.notify();
    }

    /// The change to the project that a finished drag asks for.
    fn command_of(&self, drag: NumberDrag, cx: &Context<Self>) -> Option<workspace::Command> {
        match drag.number {
            Number::Tempo => {
                let project = self.document.read(cx).project();
                let point = project.tempo_point_at(drag.from).id;
                let bpm = self.shown_tempo(cx);
                (drag.steps != 0).then_some(workspace::Command::SetTempo { point, bpm })
            }
            Number::SignatureBeats | Number::SignatureUnit => {
                let (start, old) = self.signature_at(drag.from, cx);
                let signature = self.shown_signature(cx);
                (signature != old).then_some(workspace::Command::SetSignature {
                    start,
                    signature: Some(signature),
                })
            }
            _ => None,
        }
    }

    /// The tempo at the playhead, or what a drag makes of it.
    fn shown_tempo(&self, cx: &Context<Self>) -> Bpm {
        let project = self.document.read(cx).project();
        let drag = self.number_drag;
        let drag = drag.filter(|drag| drag.number == Number::Tempo && drag.steps != 0);
        // In a ramp, one changes the tempo with which it begins.
        drag.and_then(|drag| {
            let before = project.tempo_point_at(drag.from).bpm;
            Bpm::new(before.get() + drag.steps as f64)
        })
        .unwrap_or_else(|| project.tempo().bpm_at(self.status.playhead))
    }

    /// The signature at the playhead, including a change that is still being
    /// dragged.
    fn shown_signature(&self, cx: &Context<Self>) -> TimeSignature {
        let from = match self.number_drag {
            Some(drag) => drag.from,
            None => self.status.playhead as Ticks,
        };
        let (_, old) = self.signature_at(from, cx);
        let (mut beats, mut unit) = (old.beats(), old.unit());
        if let Some(drag) = self.number_drag {
            match drag.number {
                Number::SignatureBeats => {
                    let most = i64::from(TimeSignature::MAX_BEATS);
                    beats = (i64::from(beats) + drag.steps).clamp(1, most) as u8;
                }
                Number::SignatureUnit => {
                    let units = TimeSignature::UNITS;
                    let now = units.iter().position(|u| *u == unit).unwrap_or(0) as i64;
                    let last = units.len() as i64 - 1;
                    unit = units[(now + drag.steps).clamp(0, last) as usize];
                }
                _ => {}
            }
        }
        TimeSignature::new(beats, unit).unwrap_or(old)
    }

    /// The last time signature up to `tick`, and where it starts.
    fn signature_at(&self, tick: Ticks, cx: &Context<Self>) -> (Ticks, TimeSignature) {
        let bars = self.document.read(cx).project().bars();
        bars.signatures()
            .take_while(|(start, _)| *start <= tick.max(0))
            .last()
            .expect("there is a signature at zero")
    }
}

/// Where a drag has moved the playhead. `None` if it is not about that.
fn playhead_after(
    drag: NumberDrag,
    bars: &Bars,
    division: Ticks,
    tempo: &moss_project_model::TempoMap,
) -> Option<Ticks> {
    let NumberDrag { from, steps, .. } = drag;
    let bar = bars.at(from);
    let time = |unit: Duration| {
        from + tempo
            .after_frames(
                from,
                steps as f64 * unit.as_secs_f64() * moss_project_model::SAMPLE_RATE,
            )
            .round() as Ticks
    };
    let to = match drag.number {
        Number::Bar => {
            let new = bars.get(bar.index + steps);
            (new.start + from - bar.start).min(new.end - 1)
        }
        Number::Beat => beats_away(from, steps, bars),
        Number::Division => from + steps * division_in(division, bar.signature),
        Number::Tick => from + steps,
        Number::Hours => time(Duration::from_secs(3_600)),
        Number::Minutes => time(Duration::from_secs(60)),
        Number::Seconds => time(Duration::from_secs(1)),
        Number::Millis => time(Duration::from_millis(1)),
        Number::Tempo | Number::SignatureBeats | Number::SignatureUnit => return None,
    };
    Some(to.clamp(0, MAX_TIME))
}

/// The same point within the beat that is `steps` later, or earlier. Beats do
/// not all have the same length.
fn beats_away(from: Ticks, steps: i64, bars: &Bars) -> Ticks {
    let beat_at = |tick: Ticks| {
        let bar = bars.at(tick);
        let length = bar.signature.beat_length();
        let start = bar.start + (tick - bar.start) / length * length;
        (start, (start + length).min(bar.end))
    };
    let (mut start, mut end) = beat_at(from);
    let offset = from - start;
    for _ in 0..steps.abs() {
        let is_at_limit = match steps > 0 {
            true => end >= MAX_TIME,
            false => start == 0,
        };
        if is_at_limit {
            break;
        }
        (start, end) = beat_at(if steps > 0 { end } else { start - 1 });
    }
    (start + offset).min(end - 1)
}

/// What a click on the button does now.
fn record_hint(overlapping: OverlappingAudio) -> String {
    let command = Command::of::<Record>();
    let way = moss_ui_kit::words::text("", overlapping.label());
    let label = t!("{command}: {way}", command = command.label(), way);
    format!("{label}   {}", command.key_hint())
}

fn bar_icon(
    id: &'static str,
    label: &'static str,
    shape: Icon,
    lit: Option<Hsla>,
) -> Stateful<Div> {
    widgets::bar_icon(id, label, shape, theme::text(), lit)
}

/// A number in the LCD, with the zeros in front of it dark so that it stays in its
/// place.
#[derive(IntoElement)]
struct Digits {
    zeros: String,
    text: String,
    is_big: bool,
}

impl Digits {
    fn new(text: String, places: usize, is_big: bool) -> Self {
        Self {
            zeros: "0".repeat(places.saturating_sub(text.chars().count())),
            text,
            is_big,
        }
    }
}

impl RenderOnce for Digits {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let row = match self.is_big {
            true => div()
                .text_size(px(21.0))
                .line_height(px(21.0))
                .font_features(widgets::even_digits()),
            false => small_digits(""),
        };
        let has_zeros = !self.zeros.is_empty();
        row.flex()
            .when(has_zeros, |row| {
                let dark = theme::text_dim().opacity(0.35);
                row.child(div().text_color(dark).child(self.zeros))
            })
            .child(self.text)
    }
}

fn small_digits(text: impl Into<SharedString>) -> Div {
    div()
        .pt(px(4.0))
        .text_size(px(14.0))
        .line_height(px(17.0))
        .font_weight(FontWeight::MEDIUM)
        .font_features(widgets::even_digits())
        .child(text.into())
}

/// Above the arrow of the LCD. Faint at rest, so that one knows where to look when nothing
/// arrives. It follows what is played, so it goes on and off without a motion of its own.
/// A screen reader hears of each new value, and would talk into the music. So the state is a
/// description, which it reads when somebody asks.
fn midi_dot(is_lit: bool) -> Stateful<Div> {
    let (color, state) = match is_lit {
        true => (theme::accent(), t!("Receiving")),
        false => (gpui::white().opacity(0.16), t!("None")),
    };
    let dot = div()
        .id("midi-light")
        .role(gpui::Role::Image)
        .aria_label(t!("MIDI Activity"))
        .aria_description(state)
        .absolute()
        .top(px(5.0))
        .left(px(7.5))
        .size(px(5.0))
        .rounded_full()
        .bg(color);
    widgets::findable(dot, "midi-light", state)
}

/// The name under a number in the LCD.
fn caption(text: &'static str) -> Div {
    div()
        .text_size(px(9.0))
        .line_height(px(11.0))
        .whitespace_nowrap()
        .text_color(theme::text_dim())
        .child(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_button_says_what_it_does_and_its_key() {
        let hints = OverlappingAudio::ALL.map(record_hint);
        assert_eq!(hints, ["Record: Take Folder   R", "Record: New Region   R"]);
    }

    #[test]
    fn a_narrow_window_keeps_what_is_used_most() {
        let all = Room {
            people: Shows::All,
            division: true,
            tight: false,
            skip: true,
            volume: true,
            key: true,
            load: true,
            status: true,
            panels: true,
            wide: true,
        };
        let alone = |width| Room::of(width, None, false, false);
        assert_eq!(alone(1600.0), all);
        assert!(alone(1440.0).key);
        let narrow = alone(1120.0);
        assert!(narrow.skip && !narrow.volume && narrow.people == Shows::All);

        let with = |others, has_microphone| {
            let people = Capsule {
                others,
                has_microphone,
                has_agent: false,
            };
            move |width, is_urgent, has_dropouts| {
                Room::of(width, Some(&people), is_urgent, has_dropouts)
            }
        };
        let shared = Room {
            key: false,
            status: false,
            panels: false,
            wide: false,
            ..all
        };
        assert_eq!(with(1, false)(1440.0, false, false), shared);
        // The load gives way to more people, and the microphone is nowhere else.
        for (others, has_microphone) in [(4, false), (2, true)] {
            let room = with(others, has_microphone)(1440.0, false, false);
            assert_eq!(
                room,
                Room {
                    load: false,
                    ..shared
                }
            );
        }
        // In the smallest window.
        let shows = |others, has_microphone, is_urgent, has_dropouts| {
            let room = with(others, has_microphone)(1120.0, is_urgent, has_dropouts);
            assert!(!room.skip && !room.volume && !room.division);
            (room.people, room.tight)
        };
        assert_eq!(shows(1, false, false, false), (Shows::ShareFaces, false));
        assert_eq!(shows(1, true, false, false), (Shows::ShareFaces, true));
        assert_eq!(shows(3, false, false, false), (Shows::ShareIcon, true));
        assert_eq!(shows(2, true, false, false), (Shows::Number, true));
        assert_eq!(shows(1, true, true, false), (Shows::ShareFaces, true));
        assert_eq!(shows(6, true, true, false), (Shows::Number, true));
        assert_eq!(shows(6, true, true, true), (Shows::Halves, true));
    }
}
