//! The control bar: panels and transport on the left, the LCD in the middle, and
//! count-in, metronome, the state of the sound, the master volume and the people
//! on the right.

use std::time::Duration;

use gpui::{
    Context, Div, MouseButton, MouseDownEvent, Pixels, SharedString, Stateful, Window, div,
    prelude::*, px, relative,
};
use moss_model::{Bars, Bpm, MAX_TIME, Ticks, TimeSignature};
use moss_session::JobKind;
use serde::{Deserialize, Serialize};

use crate::bridge::people::TOGETHER;
use crate::channel_strip::{StripEvent, db_text, decibels, fraction};
use crate::entry::Subject;
use crate::layout::{CONTROL_BAR_HEIGHT, Lower};
use crate::menus::Popup;
use crate::musical_time::{Position, seconds_per_tick, time_text};
use crate::shell::Shell;
use crate::workspace::Command;
use crate::{theme, ui};

/// Dragging a number by this much changes it by one.
const PIXELS_PER_STEP: f32 = 5.0;

/// A window this wide has room for everything while nobody else is here.
const FULL_WIDTH: f32 = 1364.0;
/// What each face in the share button needs. It shows three at most.
const FACE: f32 = 24.0;
/// The state of the sound card.
const STATUS: f32 = 170.0;

/// Whether the state of the sound card fits into the window, and whether rewind and
/// forward do. The state goes first, as the buttons are used more.
fn what_fits(width: f32, faces: usize, is_shared: bool) -> (bool, bool) {
    let together = if is_shared { TOGETHER } else { 0.0 };
    let room = width - FULL_WIDTH - FACE * faces.min(3) as f32 - together;
    (room >= 0.0, room + STATUS >= 0.0)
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
            Self::BeatsAndProject => "Beats & Project",
            Self::BeatsAndTime => "Beats & Time",
            Self::Beats => "Beats",
            Self::Time => "Time",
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

impl Shell {
    pub fn render_control_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let group = || div().flex().items_center().gap_1();
        let session = self.document.read(cx).session();
        let transport = session.transport().clone();
        let counts_in = session.preferences().count_in_bars > 0;
        let has_audio = session.output_problem().is_none();
        // Without audio, the reason takes the place of the levels.
        let width = window.viewport_size().width.as_f32();
        let is_together = session.follow_state().is_following;
        let together = self.people.together_button(session);
        let (fits_status, fits_rewind) = what_fits(width, self.people.online(), together.is_some());
        // These must be seen in every window: why there is no sound, and the only
        // job that was asked for and can be cancelled. They take the place of the
        // two buttons beside them, which have keys.
        let is_urgent = !has_audio || self.jobs.iter().any(|job| job.kind == JobKind::Bouncing);
        let status = (fits_status || is_urgent).then(|| self.render_status(cx));
        let volume = self.render_volume(window, cx);
        let lower = self.layout.lower;
        let panels = group()
            .child(
                ui::toggle("inspector", "Inspector", self.layout.inspector)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_inspector(cx))),
            )
            .child(
                ui::toggle("mixer-toggle", "Mixer", lower == Some(Lower::Mixer)).on_click(
                    cx.listener(|this, _, window, cx| this.toggle_lower(Lower::Mixer, window, cx)),
                ),
            )
            .child(
                ui::toggle("editor-toggle", "Editor", lower == Some(Lower::PianoRoll)).on_click(
                    cx.listener(|this, _, window, cx| {
                        this.toggle_lower(Lower::PianoRoll, window, cx);
                    }),
                ),
            );
        let cycling = transport.cycle_is_on;
        let buttons = group()
            .when(fits_rewind, |buttons| {
                buttons
                    .child(
                        button("rewind", "◀◀", false).on_click(cx.listener(|this, _, _, cx| {
                            this.timeline
                                .update(cx, |timeline, cx| timeline.go_to_previous_bar(cx));
                        })),
                    )
                    .child(button("forward", "▶▶", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.timeline
                                .update(cx, |timeline, cx| timeline.go_to_next_bar(cx));
                        },
                    )))
            })
            .child(
                button("stop", "■", false)
                    .on_click(cx.listener(|this, _, _, cx| this.press_stop(cx))),
            )
            .child(
                button("play", "▶", transport.playing)
                    .on_click(cx.listener(|this, _, _, cx| this.press_play(cx))),
            )
            .child(
                ui::toggle_in(theme::playhead(), "record", "●", transport.recording)
                    .w(px(34.0))
                    .when(!transport.recording, |button| {
                        button.text_color(theme::playhead())
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.record(cx))),
            )
            .child(
                ui::toggle_in(theme::cycle(), "cycle", "↻", cycling)
                    .w(px(34.0))
                    .when(cycling, |button| button.text_color(theme::lcd()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.timeline
                            .update(cx, |timeline, cx| timeline.toggle_cycle(cx));
                    })),
            );
        let click = group()
            .flex_none()
            .child(
                ui::toggle("count-in", "Count-in", counts_in)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_count_in(cx))),
            )
            .child(
                ui::toggle("metronome", "Click", transport.metronome)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_metronome(cx))),
            );
        let share = self
            .people
            .share_button()
            .on_click(cx.listener(|this, _, window, cx| this.open_share(window, cx)));
        let together = together.map(|button| {
            button.on_click(cx.listener(move |this, _, _, cx| {
                this.document.update(cx, |w, cx| {
                    w.with_session(cx, |session| session.follow(!is_together));
                });
            }))
        });
        let side = ui::toggle("side-toggle", "Panels", self.layout.side.is_some()).on_click(
            cx.listener(|this, _, _, cx| {
                this.layout.toggle_side();
                cx.notify();
            }),
        );
        div()
            .flex_none()
            .h(px(CONTROL_BAR_HEIGHT))
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .bg(theme::panel())
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex_auto()
                    .flex()
                    .justify_between()
                    .gap_3()
                    .child(panels)
                    .child(buttons),
            )
            .child(self.render_lcd(window, cx))
            .child(
                div()
                    .flex_auto()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_3()
                    .when(fits_status || !is_urgent, |right| right.child(click))
                    .child(
                        div()
                            .flex_auto()
                            .min_w_0()
                            .max_w(px(STATUS))
                            .children(status),
                    )
                    .when(has_audio, |right| right.child(volume))
                    .child(
                        group()
                            .flex_none()
                            .ml_auto()
                            .children(together)
                            .child(share)
                            .child(side),
                    ),
            )
    }

    /// The master volume, with the levels that leave Moss above it.
    fn render_volume(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let db = self.document.read(cx).session().master_volume() as f32;
        let silent = moss_model::MIN_VOLUME_DB as f32;
        let value = if db <= silent { 0.0 } else { fraction(db) };
        let shell = cx.weak_entity();
        let slider = ui::slider("master-volume", value, window, cx, move |value, _, cx| {
            let event = StripEvent::SetVolume {
                track: None,
                db: decibels(value).max(silent),
                finished: true,
            };
            // The window may be closing.
            let _ = shell.update(cx, |shell, cx| shell.strip_event(&event, cx));
        });
        div()
            .flex_none()
            .w(px(72.0))
            .child(level_meter(self.meters.levels))
            .child(slider)
            .child(
                div()
                    .text_size(px(9.0))
                    .line_height(px(9.0))
                    .text_center()
                    .text_color(theme::text_dim())
                    .child(match db <= silent {
                        true => "−∞ dB".to_owned(),
                        false => format!("{} dB", db_text(db)),
                    }),
            )
    }

    /// What takes time now, or else the sound card and how hard everything is
    /// working.
    fn render_status(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let small = div()
            .debug_selector(|| "status".to_owned())
            .text_size(px(11.0))
            .line_height(px(14.0))
            .text_color(theme::text_dim());
        let line = |text: String| div().truncate().child(text);
        let session = self.document.read(cx).session();
        if let Some(problem) = session.output_problem() {
            return small
                .text_color(theme::playhead())
                .child(div().line_clamp(3).child(problem.to_owned()));
        }
        // A bounce was asked for, and the rest happens by itself.
        let jobs = &self.jobs;
        let is_bounce = |kind| kind == JobKind::Bouncing;
        if let Some(job) = jobs.iter().find(|job| is_bounce(job.kind)).or(jobs.first()) {
            let verb = match job.kind {
                JobKind::Loading => "Loading",
                JobKind::Importing => "Importing",
                JobKind::Rendering => "Rendering",
                JobKind::Bouncing => "Bouncing",
                JobKind::Sending => "Sending",
                JobKind::Receiving => "Receiving",
            };
            let more = match jobs.len() - 1 {
                0 => String::new(),
                more => format!(" and {more} more"),
            };
            let done = job.fraction.unwrap_or(0.0).clamp(0.0, 1.0);
            return small
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            ui::text("job", format!("{verb} {}{more}", job.name))
                                .flex_1()
                                .truncate(),
                        )
                        .when(is_bounce(job.kind), |row| {
                            row.child(ui::button("cancel-bounce", "Cancel").flex_none().on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.document.update(cx, |w, cx| {
                                        w.with_session(cx, |session| session.cancel_bounce());
                                    });
                                }),
                            ))
                        }),
                )
                .child(
                    div()
                        .mt_1()
                        .h(px(3.0))
                        .bg(theme::control())
                        .child(div().h_full().w(relative(done)).bg(theme::accent())),
                );
        }
        let output = session.output();
        let load = format!(
            "CPU {}% · {} dropouts",
            self.status.cpu_percent, self.meters.underruns
        );
        // Whoever presses play now starts all of them.
        let session = self.document.read(cx).session();
        let follow = session.follow_state();
        let leader = follow.leader.and_then(|id| session.project().person(id));
        let first = match (follow.is_following, leader) {
            (false, _) => output.device.clone(),
            (true, None) => "Playing together".to_owned(),
            (true, Some(person)) if person.id == session.editor().me() => {
                "Playing together, led by you".to_owned()
            }
            (true, Some(person)) => format!("Playing together, led by {}", person.name),
        };
        small
            .child(line(first))
            .child(line(format!(
                "{:.1} kHz · {} frames · {:.0} ms",
                output.sample_rate / 1e3,
                output.buffer_frames,
                output.latency.as_secs_f64() * 1e3
            )))
            .child(line(load))
    }

    // ---- LCD -------------------------------------------------------------

    fn render_lcd(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let display = self.layout.display;
        let shows_beats = display != Display::Time;
        let shows_time = matches!(display, Display::Time | Display::BeatsAndTime);
        div()
            .debug_selector(|| "lcd".to_owned())
            .flex_none()
            .h(px(44.0))
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .rounded_lg()
            .bg(theme::lcd())
            .border_1()
            .border_color(theme::border())
            .when(shows_beats, |lcd| lcd.child(self.render_beats(cx)))
            .when(shows_time, |lcd| lcd.child(self.render_time(cx)))
            .when(display == Display::BeatsAndProject, |lcd| {
                lcd.child(self.render_tempo(cx))
                    .child(self.render_signature(window, cx))
            })
            .child(self.popup_button(Popup::Display, "", window, cx))
    }

    /// The text field, if this is being typed in the LCD.
    fn lcd_field(&self, matches: impl Fn(Subject) -> bool, width: f32) -> Option<Div> {
        let entry = self.entry.as_ref()?;
        (!entry.in_dialog && matches(entry.subject))
            .then(|| div().w(px(width)).child(entry.field.clone()))
    }

    fn render_beats(&self, cx: &mut Context<Self>) -> Div {
        if let Some(field) = self.lcd_field(|s| s == Subject::Position, 184.0) {
            return field;
        }
        let position = {
            let timeline = self.timeline.read(cx);
            let bars = self.document.read(cx).project().bars();
            let division = timeline.grid.division_length();
            Position::of(self.status.playhead as Ticks, bars, division)
        };
        let numbers = [
            ("lcd-bar", "BAR", position.bar, 56.0, Number::Bar),
            ("lcd-beat", "BEAT", position.beat, 34.0, Number::Beat),
            (
                "lcd-division",
                "DIV",
                position.division,
                34.0,
                Number::Division,
            ),
            ("lcd-tick", "TICK", position.tick, 42.0, Number::Tick),
        ];
        div()
            .flex()
            .gap_1()
            .children(numbers.map(|(id, label, value, width, number)| {
                self.lcd_number(id, value.to_string(), number, cx)
                    .w(px(width))
                    .child(caption(label))
            }))
    }

    fn render_time(&self, cx: &mut Context<Self>) -> Div {
        if let Some(field) = self.lcd_field(|s| s == Subject::Time, 136.0) {
            return field;
        }
        let bpm = self.document.read(cx).project().bpm();
        let text = time_text(self.status.playhead, bpm);
        let parts: Vec<_> = text.split([':', '.']).map(str::to_owned).collect();
        let numbers = [
            ("lcd-hours", "HR", Number::Hours),
            ("lcd-minutes", "MIN", Number::Minutes),
            ("lcd-seconds", "SEC", Number::Seconds),
            ("lcd-millis", "MS", Number::Millis),
        ];
        div()
            .flex()
            .gap_1()
            .children(
                parts
                    .into_iter()
                    .zip(numbers)
                    .map(|(part, (id, label, number))| {
                        self.lcd_number(id, part, number, cx)
                            .min_w(px(32.0))
                            .child(caption(label))
                    }),
            )
    }

    fn render_tempo(&self, cx: &mut Context<Self>) -> Div {
        if let Some(field) = self.lcd_field(|s| s == Subject::Tempo, 72.0) {
            return field;
        }
        let tempo = format!("{:.2}", self.shown_tempo(cx).get());
        div().child(
            self.lcd_number("lcd-tempo", tempo, Number::Tempo, cx)
                .w(px(72.0))
                .child(caption("TEMPO")),
        )
    }

    fn render_signature(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let is_signature = |subject| matches!(subject, Subject::Signature { .. });
        if let Some(field) = self.lcd_field(is_signature, 60.0) {
            return field;
        }
        let signature = self.shown_signature(cx);
        let division = self.timeline.read(cx).grid.division;
        let part = |id, value: u8, number| self.lcd_number(id, value.to_string(), number, cx);
        div()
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
                    .child("/")
                    .child(part("lcd-unit", signature.unit(), Number::SignatureUnit)),
            )
            .child(self.popup_button(Popup::Division, format!("/{division}"), window, cx))
    }

    fn lcd_number(
        &self,
        id: &'static str,
        text: String,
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
            .child(div().line_height(px(20.0)).child(text))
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
            Number::Tempo => Subject::Tempo,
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
        let to = playhead_after(drag, project.bars(), division, project.bpm());
        if let Some(tick) = to {
            self.timeline
                .update(cx, |timeline, cx| timeline.go_to(tick, cx));
        }
        cx.notify();
    }

    /// The change to the project that a finished drag asks for.
    fn command_of(&self, drag: NumberDrag, cx: &Context<Self>) -> Option<Command> {
        match drag.number {
            Number::Tempo => {
                let bpm = self.shown_tempo(cx);
                let changed = bpm != self.document.read(cx).project().bpm();
                changed.then_some(Command::SetTempo(bpm))
            }
            Number::SignatureBeats | Number::SignatureUnit => {
                let (start, old) = self.signature_at(drag.from, cx);
                let signature = self.shown_signature(cx);
                (signature != old).then_some(Command::SetSignature {
                    start,
                    signature: Some(signature),
                })
            }
            _ => None,
        }
    }

    /// Including a change that is still being dragged.
    fn shown_tempo(&self, cx: &Context<Self>) -> Bpm {
        let bpm = self.document.read(cx).project().bpm();
        self.number_drag
            .filter(|drag| drag.number == Number::Tempo && drag.steps != 0)
            .and_then(|drag| Bpm::new(bpm.get() + drag.steps as f64))
            .unwrap_or(bpm)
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
fn playhead_after(drag: NumberDrag, bars: &Bars, division: Ticks, bpm: Bpm) -> Option<Ticks> {
    let NumberDrag { from, steps, .. } = drag;
    let bar = bars.at(from);
    let time = |unit: Duration| {
        from + (steps as f64 * unit.as_secs_f64() / seconds_per_tick(bpm)).round() as Ticks
    };
    let to = match drag.number {
        Number::Bar => {
            let new = bars.get(bar.index + steps);
            (new.start + from - bar.start).min(new.end - 1)
        }
        Number::Beat => beats_away(from, steps, bars),
        Number::Division => from + steps * division,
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

fn button(id: &'static str, symbol: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    ui::toggle(id, symbol, on).w(px(34.0))
}

/// The name under a number in the LCD.
fn caption(text: &'static str) -> Div {
    div()
        .text_size(px(9.0))
        .line_height(px(11.0))
        .text_color(theme::text_dim())
        .child(text)
}

/// Two bars covering -60 to 0 dBFS.
fn level_meter(levels: [f32; 2]) -> impl IntoElement {
    div()
        .w(px(72.0))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .children(levels.map(|level| {
            let filled = (1.0 + 20.0 * level.max(1e-6).log10() / 60.0).clamp(0.0, 1.0);
            div()
                .h(px(5.0))
                .bg(theme::control())
                .child(div().h_full().w(relative(filled)).bg(if level >= 1.0 {
                    theme::playhead()
                } else {
                    theme::accent()
                }))
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_window_hides_the_sound_card_before_rewind() {
        assert_eq!(what_fits(1440.0, 0, false), (true, true));
        assert_eq!(what_fits(1440.0, 9, false), (true, true));
        assert_eq!(what_fits(1440.0, 2, true), (false, true));
        assert_eq!(what_fits(1300.0, 0, false), (false, true));
        assert_eq!(what_fits(1120.0, 0, false), (false, false));
    }
}
