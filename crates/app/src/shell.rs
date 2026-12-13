//! The window's root view: transport bar, plugin panel and timeline.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Context, Entity, FocusHandle, KeyDownEvent, Render, SharedString, Task, Window, div,
    prelude::*, px, relative,
};
use moss_engine::{Meters, OutputInfo};
use moss_model::{BEATS_PER_BAR, Bpm, Command, TICKS_PER_BEAT, Ticks};

use crate::document::Document;
use crate::plugin_panel::PluginPanel;
use crate::rack::Rack;
use crate::timeline::Timeline;
use crate::{DeleteClip, GoToBeginning, Redo, Undo, ZoomIn, ZoomOut, theme, ui};

/// How often the engine and the plugin processes are looked after.
const HOUSEKEEPING_INTERVAL: Duration = Duration::from_millis(10);
/// One press of a zoom key.
const ZOOM_STEP: f64 = 1.25;

pub struct Shell {
    focus: FocusHandle,
    document: Entity<Document>,
    rack: Rc<Rack>,
    timeline: Entity<Timeline>,
    plugins: Entity<PluginPanel>,
    playing: bool,
    muted: bool,
    /// Levels and load with a slow fall, so short peaks stay readable.
    meters: Meters,
    /// What else this view shows about the engine, as of the last refresh.
    status: Status,
    _housekeeping: Task<()>,
}

#[derive(Default, PartialEq)]
struct Status {
    /// The audible position.
    playhead: f64,
    failed: bool,
    output: Option<OutputInfo>,
    cpu_percent: u32,
}

impl Shell {
    pub fn new(
        document: Entity<Document>,
        rack: Rc<Rack>,
        timeline: Entity<Timeline>,
        plugins: Entity<PluginPanel>,
        muted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&document, |this, document, cx| {
            let project = document.read(cx).project();
            this.rack.engine(|engine| engine.set_project(project));
            cx.notify();
        })
        .detach();

        let focus = cx.focus_handle();
        focus.focus(window, cx);

        let housekeeping = cx.spawn({
            let rack = rack.clone();
            async move |this, cx| {
                loop {
                    cx.background_executor().timer(HOUSEKEEPING_INTERVAL).await;
                    rack.tick();
                    if this.update(cx, Self::refresh).is_err() {
                        break;
                    }
                }
            }
        });

        Self {
            focus,
            document,
            rack,
            timeline,
            plugins,
            playing: false,
            muted,
            meters: Meters::default(),
            status: Status::default(),
            _housekeeping: housekeeping,
        }
    }

    #[cfg(test)]
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    #[cfg(test)]
    pub fn search_query(&self, cx: &gpui::App) -> String {
        self.plugins.read(cx).query.clone()
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.rack.take_quit_request() {
            cx.quit();
        }
        self.plugins.update(cx, PluginPanel::refresh);
        let new = self.rack.engine(|engine| engine.take_meters());
        let old = self.meters;
        let fall = |old: f32, new: f32| {
            let value = new.max(old * 0.94);
            if value < 0.001 { 0.0 } else { value }
        };
        self.meters = Meters {
            levels: [
                fall(old.levels[0], new.levels[0]),
                fall(old.levels[1], new.levels[1]),
            ],
            load: fall(old.load, new.load),
            underruns: new.underruns,
        };
        // All of this can change by itself. Even a seek is only heard, and
        // shown, some time after it was requested.
        let cpu_percent = (self.meters.load * 100.0).round() as u32;
        let status = self.rack.engine(|engine| Status {
            cpu_percent,
            playhead: engine.playhead(),
            failed: engine.has_failed(),
            output: Some(engine.output().clone()),
        });
        let changed = self.status != status
            || (self.meters.levels, self.meters.underruns) != (old.levels, old.underruns);
        self.status = status;
        // While playing, every frame is redrawn anyway.
        if changed && !self.playing {
            cx.notify();
        }
        if let Some(bench) = self.timeline.read(cx).bench.as_ref()
            && bench.is_finished()
        {
            print!("{}", bench.report());
            cx.quit();
        }
    }

    pub fn toggle_play(&mut self, cx: &mut Context<Self>) {
        self.playing = !self.playing;
        self.rack.engine(|engine| {
            if self.playing {
                engine.play();
            } else {
                engine.stop();
            }
        });
        let playing = self.playing;
        self.timeline
            .update(cx, |timeline, _| timeline.set_playing(playing));
        cx.notify();
    }

    /// Key commands that are plain characters. Not key bindings, because those
    /// also fire when a held key repeats and while typing in a text field.
    fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let command = match event.keystroke.key.as_str() {
            "space" => Self::toggle_play,
            "c" => Self::toggle_cycle,
            _ => return,
        };
        if !event.is_held {
            command(self, cx);
        }
        cx.stop_propagation();
    }

    fn toggle_cycle(&mut self, cx: &mut Context<Self>) {
        self.timeline
            .update(cx, |timeline, cx| timeline.toggle_cycle(cx));
    }

    fn go_to_beginning(&mut self, cx: &mut Context<Self>) {
        self.rack.engine(|engine| engine.seek(0));
        cx.notify();
    }

    fn change_tempo(&mut self, by: f64, cx: &mut Context<Self>) {
        self.document.update(cx, |document, cx| {
            let old = document.project().bpm();
            if let Some(bpm) = Bpm::new(old.get() + by)
                && bpm != old
            {
                document.perform(Command::SetTempo(bpm), cx);
            }
        });
    }

    fn transport_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let playhead = self.rack.engine(|engine| engine.playhead());
        let bpm = self.document.read(cx).project().bpm().get();
        let timeline = self.timeline.read(cx);
        let cycling = timeline.cycle.is_some();
        let frames = timeline.summary.map(|s| {
            format!(
                "{:.0} fps · frame p50 {:.1} p99 {:.1} ms · paint {:.1} ms · {:.1}k quads",
                s.fps(),
                s.interval.p50,
                s.interval.p99,
                s.paint.p50,
                s.mean_quads as f64 / 1e3,
            )
        });
        let status = self.rack.engine(|engine| {
            Some(if engine.has_failed() {
                "Audio output lost. Restart the app.".to_owned()
            } else {
                format!(
                    "{} · CPU {}% · {} dropouts",
                    engine.output(),
                    self.status.cpu_percent,
                    self.meters.underruns
                )
            })
        });

        div()
            .flex_none()
            .h(px(44.0))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .bg(theme::panel())
            .border_b_1()
            .border_color(theme::border())
            .child(
                ui::button("go-to-beginning", "⏮")
                    .on_click(cx.listener(|this, _, _, cx| this.go_to_beginning(cx))),
            )
            .child(
                ui::toggle(
                    "play",
                    if self.playing { "■ Stop" } else { "▶ Play" },
                    self.playing,
                )
                .w(px(70.0))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
            )
            .child(
                ui::toggle("cycle", "Cycle", cycling)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_cycle(cx))),
            )
            .child(div().w(px(84.0)).px_2().child(position_text(playhead)))
            .child(
                ui::button("slower", "−")
                    .on_click(cx.listener(|this, _, _, cx| this.change_tempo(-1.0, cx))),
            )
            .child(format!("{bpm:.0} BPM"))
            .child(
                ui::button("faster", "+")
                    .on_click(cx.listener(|this, _, _, cx| this.change_tempo(1.0, cx))),
            )
            .child(ui::toggle("mute", "Mute", self.muted).on_click(cx.listener(
                |this, _, _, cx| {
                    this.muted = !this.muted;
                    let muted = this.muted;
                    this.rack.engine(|engine| engine.set_muted(muted));
                    cx.notify();
                },
            )))
            .child(level_meter(self.meters.levels))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .justify_end()
                    .gap_4()
                    .text_xs()
                    .text_color(theme::text_dim())
                    .child(SharedString::from(frames.unwrap_or_default()))
                    .child(status.unwrap_or_else(|| "No audio output".to_owned())),
            )
    }
}

/// "bar.beat.sixteenth", counted from one.
fn position_text(tick: f64) -> String {
    let sixteenths = tick.max(0.0) as Ticks / (TICKS_PER_BEAT / 4);
    let beats = sixteenths / 4;
    format!(
        "{}.{}.{}",
        beats / BEATS_PER_BAR + 1,
        beats % BEATS_PER_BAR + 1,
        sixteenths % 4 + 1
    )
}

/// Two bars covering -60 to 0 dBFS.
fn level_meter(levels: [f32; 2]) -> impl IntoElement {
    div()
        .w(px(90.0))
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

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.playing || self.timeline.read(cx).bench.is_some() {
            window.request_animation_frame();
        }
        div()
            .key_context("Daw")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event, _, cx| this.key_down(event, cx)))
            .on_action(cx.listener(|this, _: &GoToBeginning, _, cx| this.go_to_beginning(cx)))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| {
                this.timeline
                    .update(cx, |timeline, cx| timeline.zoom_by(ZOOM_STEP, cx));
            }))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| {
                this.timeline
                    .update(cx, |timeline, cx| timeline.zoom_by(1.0 / ZOOM_STEP, cx));
            }))
            .on_action(cx.listener(|this, _: &DeleteClip, _, cx| {
                this.timeline
                    .update(cx, |timeline, cx| timeline.delete_selected(cx));
            }))
            .on_action(cx.listener(|this, _: &Undo, _, cx| {
                this.document.update(cx, |document, cx| document.undo(cx));
            }))
            .on_action(cx.listener(|this, _: &Redo, _, cx| {
                this.document.update(cx, |document, cx| document.redo(cx));
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::window())
            .text_color(theme::text())
            .text_sm()
            .child(self.transport_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.plugins.clone())
                    .child(div().flex_1().min_w_0().child(self.timeline.clone())),
            )
    }
}

#[cfg(test)]
mod tests {
    use moss_model::TICKS_PER_BAR;

    use super::*;

    #[test]
    fn positions_count_from_one() {
        assert_eq!(position_text(0.0), "1.1.1");
        assert_eq!(position_text(-5.0), "1.1.1");
        let tick = 2 * TICKS_PER_BAR + 3 * TICKS_PER_BEAT + TICKS_PER_BEAT / 2;
        assert_eq!(position_text(tick as f64), "3.4.3");
    }
}
