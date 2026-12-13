//! The control bar: views on the left, transport, the LCD in the middle, and
//! metronome and levels on the right.

use std::time::Duration;

use gpui::{
    Context, Div, MouseButton, MouseDownEvent, Pixels, SharedString, Stateful, Window, div,
    prelude::*, px, relative,
};
use moss_model::{Bars, Bpm, MAX_TIME, Ticks, TimeSignature};

use crate::document::Command;
use crate::entry::Subject;
use crate::menus::Popup;
use crate::musical_time::{Position, seconds_per_tick, time_text};
use crate::shell::Shell;
use crate::{theme, ui};

/// Dragging a number by this much changes it by one.
const PIXELS_PER_STEP: f32 = 5.0;

/// In a narrower window there is no room for the state of the sound card.
const STATUS_FROM_WIDTH: f32 = 1260.0;

/// What the LCD shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    /// With tempo and time signature.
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
        let cycling = self.timeline.read(cx).cycle.is_on;
        // Without audio, the reason takes the place of the levels.
        let has_audio = self.rack.engine(|engine| !engine.has_failed());
        let has_room = window.viewport_size().width >= px(STATUS_FROM_WIDTH);
        let status = (has_room || !has_audio).then(|| self.render_status(cx));
        div()
            .flex_none()
            .h(px(56.0))
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .bg(theme::panel())
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex_1()
                    .flex()
                    .justify_between()
                    .gap_3()
                    .child(
                        group()
                            .child(
                                ui::toggle("browser", "Browser", self.shows_browser).on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.toggle_browser(window, cx)
                                    }),
                                ),
                            )
                            .child(ui::placeholder("inspector", "Inspector"))
                            .child(ui::placeholder("mixer", "Mixer")),
                    )
                    .child(
                        group()
                            .child(transport("rewind", "◀◀", false).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.timeline
                                        .update(cx, |timeline, cx| timeline.go_to_previous_bar(cx));
                                },
                            )))
                            .child(transport("forward", "▶▶", false).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.timeline
                                        .update(cx, |timeline, cx| timeline.go_to_next_bar(cx));
                                },
                            )))
                            .child(
                                transport("stop", "■", false)
                                    .on_click(cx.listener(|this, _, _, cx| this.press_stop(cx))),
                            )
                            .child(
                                transport("play", "▶", self.playing)
                                    .on_click(cx.listener(|this, _, _, cx| this.press_play(cx))),
                            )
                            .child(ui::placeholder("record", "●").w(px(34.0)))
                            .child(
                                ui::toggle_in(theme::cycle(), "cycle", "↻", cycling)
                                    .w(px(34.0))
                                    .when(cycling, |button| button.text_color(theme::lcd()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.timeline
                                            .update(cx, |timeline, cx| timeline.toggle_cycle(cx));
                                    })),
                            ),
                    ),
            )
            .child(self.render_lcd(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        group()
                            .flex_none()
                            .child(ui::placeholder("count-in", "Count-in"))
                            .child(
                                ui::toggle("metronome", "Click", self.metronome).on_click(
                                    cx.listener(|this, _, _, cx| this.toggle_metronome(cx)),
                                ),
                            ),
                    )
                    .child(div().flex_1().min_w_0().children(status))
                    .child(
                        group()
                            .flex_none()
                            .when(has_audio, |group| {
                                group.child(level_meter(self.meters.levels))
                            })
                            .child(
                                ui::toggle("mute", "Mute", self.muted)
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx))),
                            ),
                    ),
            )
    }

    /// The sound card, and how hard everything is working.
    fn render_status(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let summary = self.timeline.read(cx).summary;
        let lines = self.rack.engine(|engine| {
            if engine.has_failed() {
                return vec![
                    "Audio output lost.".to_owned(),
                    "Restart the app.".to_owned(),
                ];
            }
            let output = engine.output();
            let mut load = format!(
                "CPU {}% · {} dropouts",
                self.status.cpu_percent, self.meters.underruns
            );
            if let Some(summary) = summary {
                load += &format!(" · {:.0} fps", summary.fps());
            }
            vec![
                output.device.clone(),
                format!(
                    "{:.1} kHz · {} frames · {:.0} ms",
                    output.sample_rate / 1e3,
                    output.buffer_frames,
                    output.latency.as_secs_f64() * 1e3
                ),
                load,
            ]
        });
        let lines = match lines.is_empty() {
            true => vec!["No audio output".to_owned()],
            false => lines,
        };
        div()
            .debug_selector(|| "status".to_owned())
            .text_size(px(11.0))
            .line_height(px(14.0))
            .text_color(theme::text_dim())
            .children(lines.into_iter().map(|line| div().truncate().child(line)))
    }

    // ---- LCD -------------------------------------------------------------

    fn render_lcd(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let display = self.display;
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
                    .child(self.render_signature(cx))
            })
            .child(self.popup_button(Popup::Display, "", cx))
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

    fn render_signature(&self, cx: &mut Context<Self>) -> Div {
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
            .child(self.popup_button(Popup::Division, format!("/{division}"), cx))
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
        let playhead = self.rack.engine(|engine| engine.playhead()) as Ticks;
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

fn transport(id: &'static str, symbol: impl Into<SharedString>, on: bool) -> Stateful<Div> {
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
