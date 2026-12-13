//! The window's root view. It arranges the window as Logic Pro does and carries
//! out the commands.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Action, App, Context, Entity, FocusHandle, Focusable, KeyDownEvent, Render, Task, Window, div,
    prelude::*,
};
use moss_engine::{Meters, OutputInfo};

use crate::commands;
use crate::commands::{
    DeleteSelection, Forward, GoToBeginning, GoToEndOfLastRegion, GoToPosition, PlayFromSelection,
    PlayOrStop, Redo, Rewind, SetLocators, SetRoundedLocators, ToggleBrowser, ToggleCatch,
    ToggleCycle, ToggleGlobalTracks, ToggleMetronome, ToggleSnap, Undo, ZoomIn, ZoomOut, ZoomToFit,
    ZoomVerticalIn, ZoomVerticalOut, plain_command,
};
use crate::control_bar::{Display, NumberDrag};
use crate::entry::{Entry, Subject};
use crate::menus::Popup;
use crate::plugin_panel::PluginPanel;
use crate::rack::Rack;
use crate::text_field::TextFieldEvent;
use crate::timeline::{EditSignature, Timeline};
use crate::workspace::{Command, ProjectChanged, Workspace};
use crate::{plan, theme, ui};
use moss_model::TrackKind;

/// How often the engine and the plugin processes are looked after.
const HOUSEKEEPING_INTERVAL: Duration = Duration::from_millis(10);
/// One press of a zoom key.
const ZOOM_STEP: f64 = 1.25;

pub struct Shell {
    pub focus: FocusHandle,
    pub document: Entity<Workspace>,
    pub rack: Rc<Rack>,
    pub timeline: Entity<Timeline>,
    pub roll: Option<crate::region_editor::RegionEditor>,
    /// The browser. So far it only holds plugins.
    plugins: Entity<PluginPanel>,
    pub shows_browser: bool,
    pub playing: bool,
    pub metronome: bool,
    pub muted: bool,
    /// Levels and load with a slow fall, so short peaks stay readable.
    pub meters: Meters,
    /// What else this view shows about the engine, as of the last refresh.
    pub status: Status,
    pub display: Display,
    /// A number in the LCD is being dragged.
    pub number_drag: Option<NumberDrag>,
    /// Something is being typed in the LCD or a dialog.
    pub entry: Option<Entry>,
    pub open_popup: Option<Popup>,
    _housekeeping: Task<()>,
}

#[derive(Default, PartialEq)]
pub struct Status {
    /// The audible position.
    pub playhead: f64,
    failed: bool,
    output: Option<OutputInfo>,
    pub cpu_percent: u32,
}

impl Shell {
    pub fn new(
        document: Entity<Workspace>,
        rack: Rc<Rack>,
        timeline: Entity<Timeline>,
        plugins: Entity<PluginPanel>,
        muted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&document, |this, document, _: &ProjectChanged, cx| {
            let project = document.read(cx).project();
            let plan = plan::of_project(project);
            this.rack.engine(|engine| engine.set_plan(plan));
            this.refresh_roll(cx);
            cx.notify();
        })
        .detach();

        // Everything that the timeline changes by itself also shows in the bars.
        cx.observe(&timeline, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&timeline, window, |this, _, event, window, cx| {
            let EditSignature(start) = *event;
            this.open_entry(Subject::Signature { start }, true, window, cx);
        })
        .detach();
        let search = plugins.read(cx).search.clone();
        cx.subscribe_in(&search, window, |this, _, event, window, cx| {
            if !matches!(event, TextFieldEvent::Changed) {
                this.focus.focus(window, cx);
            }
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

        let this = Self {
            focus,
            roll: None,
            document,
            rack,
            timeline,
            plugins,
            shows_browser: true,
            playing: false,
            metronome: false,
            muted,
            meters: Meters::default(),
            status: Status::default(),
            display: Display::BeatsAndProject,
            number_drag: None,
            entry: None,
            open_popup: None,
            _housekeeping: housekeeping,
        };
        this.bind_roll(window, cx);
        this
    }

    #[cfg(test)]
    pub fn search_query(&self, cx: &App) -> String {
        self.plugins.read(cx).search.read(cx).text().to_owned()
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

    pub fn perform(&self, command: Command, cx: &mut Context<Self>) {
        self.document
            .update(cx, |document, cx| document.perform(command, cx));
    }

    // ---- transport -------------------------------------------------------

    /// With the cycle on, playback starts at its beginning.
    pub fn play_or_stop(&mut self, cx: &mut Context<Self>) {
        if !self.playing
            && let Some((start, _)) = self.timeline.read(cx).cycle.active_range()
        {
            self.timeline
                .update(cx, |timeline, cx| timeline.go_to(start, cx));
        }
        self.set_playing(!self.playing, cx);
    }

    fn set_playing(&mut self, playing: bool, cx: &mut Context<Self>) {
        self.playing = playing;
        self.rack.engine(|engine| {
            if playing {
                engine.play();
            } else {
                engine.stop();
            }
        });
        self.timeline
            .update(cx, |timeline, _| timeline.set_playing(playing));
        cx.notify();
    }

    pub fn press_play(&mut self, cx: &mut Context<Self>) {
        if !self.playing {
            self.play_or_stop(cx);
        }
    }

    /// The first press stops. The next one goes back to the beginning.
    pub fn press_stop(&mut self, cx: &mut Context<Self>) {
        if self.playing {
            return self.set_playing(false, cx);
        }
        self.timeline.update(cx, |timeline, cx| {
            let start = timeline.cycle.active_range().map_or(0, |(start, _)| start);
            timeline.go_to(start, cx);
        });
    }

    fn play_from_selection(&mut self, cx: &mut Context<Self>) {
        let start = self.timeline.update(cx, |timeline, cx| {
            let start = timeline.selection_range(cx)?.0;
            timeline.go_to(start, cx);
            Some(start)
        });
        match start {
            Some(_) => self.set_playing(true, cx),
            None => self.play_or_stop(cx),
        }
    }

    fn go_to_end_of_last_region(&mut self, cx: &mut Context<Self>) {
        let end = self.document.read(cx).project().end();
        self.timeline
            .update(cx, |timeline, cx| timeline.go_to(end, cx));
    }

    pub fn toggle_metronome(&mut self, cx: &mut Context<Self>) {
        self.metronome = !self.metronome;
        self.rack
            .engine(|engine| engine.set_metronome(self.metronome));
        cx.notify();
    }

    pub fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.muted = !self.muted;
        self.rack.engine(|engine| engine.set_muted(self.muted));
        cx.notify();
    }

    // ---- window ----------------------------------------------------------

    pub fn toggle_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shows_browser = !self.shows_browser;
        // A hidden search field would keep the focus, and no key would work.
        let search = self.plugins.read(cx).search.focus_handle(cx);
        if !self.shows_browser && search.is_focused(window) {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    /// Key commands that are plain characters. Not key bindings, because those
    /// also fire when a held key repeats and while typing in a text field.
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_popup.is_some() && event.keystroke.key == "escape" {
            self.close_popup(cx);
            return cx.stop_propagation();
        }
        if event.keystroke.key == "escape" {
            self.timeline.update(cx, Timeline::cancel);
            return cx.stop_propagation();
        }
        if self.timeline.read(cx).dialog.is_some() {
            return cx.stop_propagation();
        }
        let Some(command) = plain_command(&event.keystroke) else {
            return;
        };
        if self
            .roll
            .as_ref()
            .is_some_and(|r| r.view.focus_handle(cx).is_focused(window))
            && command.regions_only()
        {
            return;
        }
        if !event.is_held {
            window.dispatch_action((command.action)(), cx);
        }
        cx.stop_propagation();
    }
}

/// A listener that carries out an action with a method of [`Shell`].
fn in_shell<A: Action>(
    cx: &Context<Shell>,
    run: fn(&mut Shell, &mut Context<Shell>),
) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    cx.listener(move |shell, _: &A, _, cx| run(shell, cx))
}

/// A listener that carries out an action with a method of [`Timeline`].
fn in_timeline<A: Action>(
    cx: &Context<Shell>,
    run: fn(&mut Timeline, &mut Context<Timeline>),
) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    cx.listener(move |shell, _: &A, _, cx| shell.timeline.update(cx, run))
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.playing || self.timeline.read(cx).bench.is_some() {
            window.request_animation_frame();
        }
        self.status.playhead = self.rack.engine(|engine| engine.playhead());
        // The inspector will be on the left of the tracks, and the editors and
        // the mixer below them.
        let tracks = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(self.render_tracks_bar(window, cx))
            .child(div().flex_1().min_h_0().child(self.timeline.clone()))
            .when_some(self.roll.as_ref(), |tracks, editor| {
                editor.view.update(cx, |roll, _| {
                    roll.set_playhead(self.status.playhead, self.playing)
                });
                tracks.child(
                    div()
                        .debug_selector(|| "region-editor".into())
                        .h(gpui::relative(0.45))
                        .child(editor.view.clone()),
                )
            });
        let shell = cx.weak_entity();
        div()
            .key_context(if self.timeline.read(cx).dialog.is_some() {
                "Daw TextField"
            } else {
                "Daw"
            })
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event, window, cx| this.key_down(event, window, cx)))
            .on_action(|_: &crate::commands::Settings, _, cx| crate::settings_window::open(cx))
            .on_action(in_shell::<PlayOrStop>(cx, Self::play_or_stop))
            .on_action(in_shell::<PlayFromSelection>(cx, Self::play_from_selection))
            .on_action(in_timeline::<GoToBeginning>(cx, |timeline, cx| {
                timeline.go_to(0, cx);
            }))
            .on_action(in_shell::<GoToEndOfLastRegion>(
                cx,
                Self::go_to_end_of_last_region,
            ))
            .on_action(cx.listener(|this, _: &GoToPosition, window, cx| {
                this.open_entry(Subject::Position, true, window, cx);
            }))
            .on_action(in_timeline::<Rewind>(cx, Timeline::go_to_previous_bar))
            .on_action(in_timeline::<Forward>(cx, Timeline::go_to_next_bar))
            .on_action(in_timeline::<ToggleCycle>(cx, Timeline::toggle_cycle))
            .on_action(in_timeline::<SetRoundedLocators>(cx, |timeline, cx| {
                timeline.set_locators(true, cx);
            }))
            .on_action(in_timeline::<SetLocators>(cx, |timeline, cx| {
                timeline.set_locators(false, cx);
            }))
            .on_action(in_shell::<ToggleMetronome>(cx, Self::toggle_metronome))
            .on_action(in_timeline::<ToggleSnap>(cx, Timeline::toggle_snap))
            .on_action(in_timeline::<ToggleCatch>(cx, Timeline::toggle_catch))
            .on_action(in_timeline::<ZoomToFit>(cx, Timeline::zoom_to_fit))
            .on_action(in_timeline::<ZoomIn>(cx, |timeline, cx| {
                timeline.zoom_by(ZOOM_STEP, cx);
            }))
            .on_action(in_timeline::<ZoomOut>(cx, |timeline, cx| {
                timeline.zoom_by(1.0 / ZOOM_STEP, cx);
            }))
            .on_action(in_timeline::<ZoomVerticalIn>(cx, |timeline, cx| {
                timeline.zoom_tracks_by(ZOOM_STEP as f32, cx);
            }))
            .on_action(in_timeline::<ZoomVerticalOut>(cx, |timeline, cx| {
                timeline.zoom_tracks_by(1.0 / ZOOM_STEP as f32, cx);
            }))
            .on_action(in_timeline::<ToggleGlobalTracks>(
                cx,
                Timeline::toggle_globals,
            ))
            .on_action(cx.listener(|this, _: &ToggleBrowser, window, cx| {
                this.toggle_browser(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &commands::TogglePianoRoll, window, cx| {
                    this.toggle_roll(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &commands::ToggleEditor, window, cx| {
                this.toggle_roll(window, cx)
            }))
            .on_action(in_timeline::<commands::Cut>(cx, |t, cx| t.copy(true, cx)))
            .on_action(in_timeline::<commands::Copy>(cx, |t, cx| t.copy(false, cx)))
            .on_action(in_timeline::<commands::Paste>(cx, |t, cx| t.paste(cx)))
            .on_action(in_timeline::<commands::SelectAll>(cx, |t, cx| {
                t.select_all(cx)
            }))
            .on_action(in_timeline::<commands::Split>(cx, |t, cx| {
                t.split(t.playhead(), cx)
            }))
            .on_action(in_timeline::<commands::Join>(cx, |t, cx| t.join(cx)))
            .on_action(in_timeline::<commands::Repeat>(cx, |t, cx| t.repeat(cx)))
            .on_action(in_timeline::<commands::MuteRegions>(cx, |t, cx| {
                t.mute_regions(cx)
            }))
            .on_action(in_timeline::<commands::LoopRegions>(cx, |t, cx| {
                t.loop_regions(cx)
            }))
            .on_action(in_timeline::<commands::Independent>(cx, |t, cx| {
                t.edit_selection(cx, |e, ids| e.make_independent(ids))
            }))
            .on_action(in_timeline::<commands::MoveToPlayhead>(cx, |t, cx| {
                t.move_to_playhead(cx)
            }))
            .on_action(in_timeline::<commands::NudgeLeft>(cx, |t, cx| {
                t.nudge(-1, cx)
            }))
            .on_action(in_timeline::<commands::NudgeRight>(cx, |t, cx| {
                t.nudge(1, cx)
            }))
            .on_action(in_timeline::<commands::PreviousRegion>(cx, |t, cx| {
                t.neighbor(false, cx)
            }))
            .on_action(in_timeline::<commands::NextRegion>(cx, |t, cx| {
                t.neighbor(true, cx)
            }))
            .on_action(in_timeline::<commands::NewTracks>(cx, |t, cx| {
                t.new_tracks(cx)
            }))
            .on_action(in_timeline::<commands::NewInstrument>(cx, |t, cx| {
                t.add_track(TrackKind::Instrument, cx)
            }))
            .on_action(in_timeline::<commands::NewAudio>(cx, |t, cx| {
                t.add_track(TrackKind::Audio, cx)
            }))
            .on_action(in_timeline::<commands::DuplicateTrack>(cx, |t, cx| {
                t.duplicate_track(cx)
            }))
            .on_action(in_timeline::<commands::DeleteTrack>(cx, |t, cx| {
                t.ask_delete(cx)
            }))
            .on_action(in_timeline::<commands::PreviousTrack>(cx, |t, cx| {
                t.step_track(-1, cx)
            }))
            .on_action(in_timeline::<commands::NextTrack>(cx, |t, cx| {
                t.step_track(1, cx)
            }))
            .on_action(in_timeline::<commands::MuteTrack>(cx, |t, cx| {
                t.mute_track(cx)
            }))
            .on_action(in_timeline::<commands::SoloTrack>(cx, |t, cx| {
                t.solo_track(cx)
            }))
            .on_action(in_timeline::<commands::ArmTrack>(cx, |t, cx| {
                t.arm_track(cx)
            }))
            .on_action(
                cx.listener(|this, _: &commands::RenameRegions, window, cx| {
                    this.timeline
                        .update(cx, |t, cx| t.rename_regions(window, cx));
                }),
            )
            .on_action(in_timeline::<DeleteSelection>(
                cx,
                Timeline::delete_selected,
            ))
            .on_action(in_shell::<Undo>(cx, |this, cx| {
                this.document.update(cx, |document, cx| document.undo(cx));
            }))
            .on_action(in_shell::<Redo>(cx, |this, cx| {
                this.document.update(cx, |document, cx| document.redo(cx));
            }))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::window())
            .text_color(theme::text())
            .text_sm()
            .child(self.render_control_bar(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(tracks)
                    .when(self.shows_browser, |row| row.child(self.plugins.clone())),
            )
            .when(self.number_drag.is_some(), |root| {
                root.child(ui::pointer_tracker(move |position, _, cx| {
                    let y = position.map(|position| position.y);
                    // The window may be closing.
                    let _ = shell.update(cx, |shell, cx| shell.drag_number(y, cx));
                }))
            })
            .children(self.render_dialog(cx))
    }
}
