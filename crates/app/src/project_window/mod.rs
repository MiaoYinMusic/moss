//! The window of a project. It arranges the window as Logic Pro does, carries out
//! the commands, and brings the views and the session together: every view gets
//! its news here, and what a view wants goes from here to the session.

pub mod alternative_card;
mod alternative_list;
pub mod alternative_pictures;
mod alternatives;
pub(crate) mod audio_panel;
pub(super) mod bounce_dialog;
mod bounce_picture;
mod bounce_range;
pub(super) mod control_bar;
pub(super) mod control_bar_input;
pub mod history_panel;
pub mod inspector;
pub(super) mod job_progress;
pub(super) mod layout;
pub(super) mod notifications;
pub mod people_panel;
pub mod share_dialog;
pub(super) mod side_panel;
pub(super) mod track_dialogs;
pub mod workspace;

mod cards;
mod export_dialog;
pub(crate) mod missing_files;
pub mod new_stack;
pub mod new_track;
mod template_dialog;
mod title_row;
pub mod together_popup;
pub(crate) use alternatives::shown_name;

use crate::timeline::files::{self, Placement};

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, DismissEvent, Div, Entity, ExternalPaths, FocusHandle, Focusable,
    KeyDownEvent, KeyUpEvent, ModifiersChangedEvent, MouseButton, MouseDownEvent, Pixels, Point,
    Render, SharedString, StyleRefinement, Task, Window, div, prelude::*, px,
};
use moss_media_files::{MediaError, midi_file};
use moss_project_model::{
    Automated, OverlappingAudio, OverlappingMidi, SendId, SlotId, Ticks, TrackId, TrackKind,
};
use moss_project_session::{
    Audition, Changed, KEYBOARD_TRANSPOSE, Meters, MidiImport, Notice, Offer, Session,
    SessionError, ShareTarget, SharingStatus,
};
use moss_ui_kit::words;

use crate::audio_editor::{AudioEditor, AudioEvent};
use crate::benchmark::Bench;
use crate::commands::{self, plain_command};
use crate::effect_panel::PanelEvent;
use crate::macos::Awake;
use crate::menus::{OpenMenu, Popup, Search};
use crate::mixer::channel_strip::StripEvent;
use crate::musical_typing::{MusicalTyping, TypingEvent};
use crate::piano_roll::{PianoRoll, RollEvent};
use crate::presenters::audio::Audio;
use crate::presenters::effects::{self, Effects};
use crate::presenters::library::Library;
use crate::presenters::mixing::Mixing;
use crate::presenters::notes::Notes;
use crate::presenters::people::People;
use crate::presenters::projects;
use crate::project_window::alternative_pictures::AlternativePictures;
use crate::project_window::bounce_dialog::{BounceDialog, with_extension};
use crate::project_window::control_bar::NumberDrag;
use crate::project_window::control_bar_input::{ControlBarInput, Subject};
use crate::project_window::history_panel::{HistoryEvent, HistoryPanel};
use crate::project_window::inspector::{Quantize, RegionEvent};
use crate::project_window::job_progress::JobProgress;
use crate::project_window::layout::{
    BARS_HEIGHT, BELOW_TITLE_ROW, INSPECTOR_WIDTH, Layout, Lower, SavedWindow, Side,
};
use crate::project_window::people_panel::{PeopleEvent, PeoplePanel};
use crate::project_window::share_dialog::{ShareDialog, ShareEvent};
use crate::project_window::template_dialog::TemplateDialog;
use crate::project_window::together_popup::TogetherPopup;
use crate::project_window::track_dialogs::Dialog;
use crate::project_window::workspace::{Command, RegionsChosen, Workspace};
use crate::timeline::global_tracks::{EditTempo, RenameGlobal};
use crate::timeline::{Copied, Gesture, OpenEditor, Timeline};
use crate::widgets::{Floating, Menus};
use crate::{application, file_dialogs, interface_size, widgets, widgets::theme};

/// How often the session is looked after.
const HOUSEKEEPING_INTERVAL: Duration = Duration::from_millis(10);
/// Meters are read every so many of these intervals, about 30 times a second.
const METERS_EVERY: u64 = 3;
/// How long the display tells that the sound was interrupted.
const DROPOUTS_SHOWN: Duration = Duration::from_secs(10);
/// How long the dot in the display stays lit after a MIDI message.
const MIDI_SHOWN: Duration = Duration::from_millis(150);
/// Below the bars and the ruler.
const BANNER_TOP: f32 = BARS_HEIGHT + 84.0;
/// The state of the window is kept at most this often.
const SAVE_INTERVAL: Duration = Duration::from_secs(1);

enum ImportFrom {
    Panel(file_dialogs::Wanted),
    Drop(Placement),
}

enum ImportFile {
    Audio(PathBuf),
    Midi(PathBuf, Result<MidiImport, SessionError>),
}

pub struct ProjectWindow {
    pub focus: FocusHandle,
    pub(crate) mixer_focus: FocusHandle,
    pub document: Entity<Workspace>,
    pub timeline: Entity<Timeline>,
    pub layout: Layout,

    pub mixing: Mixing,
    pub effects: Effects,
    notes: Notes,
    pub people: People,
    pub roll: Entity<PianoRoll>,
    pub audio: Entity<AudioEditor>,
    pub sounds: Audio,
    /// Made when it is first wanted.
    typing: Option<Entity<MusicalTyping>>,
    pub people_panel: Entity<PeoplePanel>,
    pub history: Entity<HistoryPanel>,
    pub audio_panel: Entity<audio_panel::AudioPanel>,
    pub share_dialog: Option<Entity<ShareDialog>>,
    pub bounce_dialog: Option<gpui::AnyView>,

    /// Levels and load with a slow fall, so short peaks stay readable.
    pub meters: Meters,
    late_blocks: u64,
    late_track: Option<String>,
    last_dropout: Option<Instant>,
    /// The sound was interrupted a short while ago.
    pub has_dropouts: bool,
    /// Why there is no sound, in the language of the window.
    pub output_problem: Option<SharedString>,
    /// What else the control bar shows about the engine.
    pub status: Status,
    midi: MidiLight,
    /// What takes time now.
    pub jobs: JobProgress,
    /// A number in the LCD is being dragged.
    pub number_drag: Option<NumberDrag>,
    /// Below the choice between Alone and Together.
    pub together_popup: Option<TogetherPopup>,
    /// Something is being typed in the LCD or a dialog.
    pub entry: Option<ControlBarInput>,
    pub open_popup: Option<Popup>,
    pub popup_keys: widgets::MenuKeys,
    /// Where the pointer was, for a menu that the right button has opened.
    pub popup_at: Point<Pixels>,
    pub parameter_search: Option<Search>,
    /// While the edge above the lower part is dragged: where the lower part ends,
    /// as far as the pointer is concerned.
    splitter: Option<Pixels>,
    /// The length of the count-in, for when it is switched on again.
    count_in_bars: u8,
    /// The plugin windows that the key V has closed.
    hidden_windows: Vec<SlotId>,

    saved: SavedWindow,
    display: Option<[u8; 16]>,
    /// What the disk refused, and the person was told.
    not_saved: Option<SavedWindow>,
    saved_at: Instant,
    title: String,
    pub title_row: title_row::TitleRow,
    pub alternatives: Entity<AlternativePictures>,
    /// How many buttons of the mouse are held, also outside of the window.
    buttons_down: Rc<Cell<usize>>,
    intervals: u64,
    awake: Option<Awake>,
    /// When settings have changed in the session that are not on disk yet.
    live_settings_at: Option<Instant>,
    /// The panel and the question of Save As, and then the wait for files.
    saving_as: Option<Task<()>>,
    import_errors: Vec<String>,
    _housekeeping: Task<()>,
}

#[derive(Default, PartialEq)]
pub struct Status {
    /// The audible position.
    pub playhead: f64,
    pub cpu_percent: u32,
    /// A MIDI keyboard has sent something a moment ago.
    pub midi_is_lit: bool,
}

/// Kept apart from [`Status`], or each message of a knob that is turned would draw the window.
struct MidiLight {
    /// How many messages had come when the window last looked.
    seen: u64,
    until: Option<Instant>,
}

impl MidiLight {
    fn is_lit(&mut self, messages: u64, now: Instant) -> bool {
        if messages != self.seen {
            self.seen = messages;
            self.until = Some(now + MIDI_SHOWN);
        }
        self.until.is_some_and(|until| now < until)
    }
}

impl ProjectWindow {
    pub fn new(
        document: Entity<Workspace>,
        library: &Library,
        saved: Option<SavedWindow>,
        bench: Option<Bench>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let first = saved.is_none();
        let saved = saved.unwrap_or_default();
        document.update(cx, |w, cx| restore(w, &saved, cx));
        let timeline = cx.new(|cx| {
            let mut timeline = Timeline::new(document.clone(), library.catalog.clone(), bench, cx);
            timeline.set_view(saved.view, cx);
            if first {
                timeline.show_initial_globals(true, cx);
            }
            timeline
        });
        let mixing = Mixing::new(library, cx);
        let effects = Effects::new(cx);
        timeline.update(cx, |t, _| t.panels = Some(effects.panels.clone()));
        let roll = cx.new(PianoRoll::new);
        let audio = cx.new(AudioEditor::new);
        let alternatives = cx.new(|_| AlternativePictures::new(document.clone()));
        cx.observe(&alternatives, |_, _, cx| cx.notify()).detach();
        let people_panel = cx.new(|_| PeoplePanel::default());
        let history = cx.new(|_| HistoryPanel::default());
        let audio_panel = cx.new(|cx| audio_panel::AudioPanel::new(document.clone(), window, cx));
        cx.subscribe_in(&audio_panel, window, |this, _, request, window, cx| {
            this.audio_request(request, cx);
            if matches!(request, audio_panel::Request::Reveal(..)) {
                this.focus.focus(window, cx);
            }
        })
        .detach();
        if saved.layout.side == Some(Side::Audio) {
            audio_panel.update(cx, |panel, cx| panel.sync(None, cx));
        }

        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                crate::application::look_for_templates(cx);
            } else if matches!(this.timeline.read(cx).gesture, Some(Gesture::Listen(_))) {
                this.timeline.update(cx, Timeline::released);
            }
        })
        .detach();
        cx.observe(&document, |this, document, cx| {
            this.check_entry(cx);
            let w = document.read(cx);
            if let Some(Popup::Takes { clip, take }) = this.open_popup
                && !w.is_closed()
            {
                let project = w.project();
                let folder = project.clip(clip).and_then(|c| project.takes_of(c));
                if folder.is_none_or(|f| take.is_some_and(|id| f.take(id).is_none())) {
                    this.open_popup = None;
                    this.popup_keys.reset();
                }
            }
            cx.notify();
        })
        .detach();
        cx.subscribe(&document, |this, _, _: &RegionsChosen, cx| {
            (this.effects.panels).update(cx, |panels, cx| panels.end_copy_keys(cx));
        })
        .detach();
        // Everything that the timeline changes by itself also shows in the bars.
        cx.observe(&timeline, |this, timeline, cx| {
            let division = timeline.read(cx).grid.division;
            (this.audio).update(cx, |audio, cx| audio.set_division(division, cx));
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&timeline, window, |this, _, event, window, cx| {
            this.open_entry(*event, true, window, cx);
        })
        .detach();
        cx.subscribe_in(&timeline, window, |this, _, event, window, cx| {
            let EditTempo(point) = *event;
            this.open_entry(Subject::Tempo { point }, true, window, cx);
        })
        .detach();
        cx.subscribe_in(
            &timeline,
            window,
            |_, timeline, _: &RenameGlobal, window, cx| {
                timeline.update(cx, |t, cx| t.rename_boxes(window, cx));
            },
        )
        .detach();
        cx.subscribe_in(&timeline, window, |this, _, _: &OpenEditor, window, cx| {
            this.open_lower(Lower::Editor, window, cx);
        })
        .detach();
        cx.subscribe(&timeline, |this, _, event: &StripEvent, cx| {
            this.strip_event(event, cx);
        })
        .detach();
        cx.subscribe(&timeline, |this, _, _: &Copied, cx| {
            this.roll
                .update(cx, crate::piano_roll::PianoRoll::clear_clipboard);
        })
        .detach();
        cx.subscribe_in(&audio, window, |this, _, menu: &OpenMenu, window, cx| {
            this.open_menu(menu, window, cx);
        })
        .detach();
        cx.subscribe_in(&audio, window, |this, _, event: &AudioEvent, window, cx| {
            this.audio_event(event, window, cx);
        })
        .detach();
        cx.subscribe_in(&timeline, window, |this, _, menu: &OpenMenu, window, cx| {
            this.open_menu(menu, window, cx);
        })
        .detach();
        cx.subscribe_in(&roll, window, |this, _, menu: &OpenMenu, window, cx| {
            this.open_menu(menu, window, cx);
        })
        .detach();
        cx.subscribe_in(
            &mixing.mixer,
            window,
            |this, _, event: &StripEvent, window, cx| this.strip_asks(event, window, cx),
        )
        .detach();
        cx.subscribe_in(
            &mixing.inspector,
            window,
            |this, _, event: &StripEvent, window, cx| this.strip_asks(event, window, cx),
        )
        .detach();
        cx.subscribe(&mixing.inspector, |this, _, event: &RegionEvent, cx| {
            this.region_event(event, cx);
        })
        .detach();
        cx.subscribe_in(
            &effects.panels,
            window,
            |this, _, event: &PanelEvent, window, cx| this.panel_event(event, window, cx),
        )
        .detach();
        cx.subscribe_in(&roll, window, |this, _, event: &RollEvent, window, cx| {
            this.roll_event(event, window, cx);
        })
        .detach();
        cx.subscribe_in(
            &people_panel,
            window,
            |this, _, event: &PeopleEvent, window, cx| {
                if let PeopleEvent::GoThere(id) = *event {
                    return this.open_tab(id, window, cx);
                }
                this.document.update(cx, |w, cx| {
                    w.with_session(cx, |session| this.people.people_event(session, event));
                });
            },
        )
        .detach();
        cx.subscribe(&history, |this, _, event: &HistoryEvent, cx| {
            this.document.update(cx, |w, cx| {
                w.bridge(cx, |session, _| this.people.history_event(session, event));
            });
        })
        .detach();

        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.on_focus_lost(window, Self::return_focus).detach();
        let display = |window: &Window, cx: &App| {
            // X11 gives every screen a nil UUID.
            window
                .display(cx)
                .and_then(|display| display.uuid().ok())
                .filter(|uuid| !uuid.is_nil())
                .map(|uuid| uuid.into_bytes())
        };
        cx.observe_window_display(window, move |this, window, cx| {
            this.display = display(window, cx);
        })
        .detach();
        ask_to_connect(&document, window, cx);
        offer_recordings(&document, window, cx);
        let housekeeping = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(HOUSEKEEPING_INTERVAL).await;
                if this.update_in(cx, Self::tick).is_err() {
                    break;
                }
            }
        });
        let w = document.read(cx);
        Self {
            focus,
            mixer_focus: cx.focus_handle(),
            timeline,
            layout: saved.layout.clone(),
            mixing,
            effects,
            notes: Notes::default(),
            people: People::default(),
            live_settings_at: None,
            roll,
            audio,
            sounds: Audio::default(),
            typing: None,
            people_panel,
            history,
            audio_panel,
            share_dialog: None,
            bounce_dialog: None,
            meters: Meters::default(),
            late_blocks: 0,
            late_track: None,
            last_dropout: None,
            has_dropouts: false,
            output_problem: output_problem(w.session()),
            status: Status::default(),
            // The keyboards have been there before this window. It does not begin with a flash.
            midi: MidiLight {
                seen: w.session().keyboards().messages(),
                until: None,
            },
            jobs: JobProgress::new(w.session().jobs()),
            number_drag: None,
            together_popup: None,
            entry: None,
            open_popup: None,
            popup_keys: widgets::MenuKeys::default(),
            popup_at: Point::default(),
            parameter_search: None,
            splitter: None,
            count_in_bars: w.session().preferences().count_in_bars.clamp(1, 2) as u8,
            hidden_windows: Vec::new(),
            saved,
            display: display(window, cx),
            not_saved: None,
            saved_at: cx.background_executor().now(),
            title: application::title(w, cx),
            title_row: Default::default(),
            alternatives,
            buttons_down: Rc::default(),
            intervals: 0,
            awake: None,
            saving_as: None,
            import_errors: Vec::new(),
            document,
            _housekeeping: housekeeping,
        }
    }

    pub fn is_playing(&self, cx: &App) -> bool {
        self.document.read(cx).session().transport().playing
    }

    // ---- every 10 ms -----------------------------------------------------

    pub fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.document.read(cx).is_closed() {
            return;
        }
        let listening = matches!(self.timeline.read(cx).gesture, Some(Gesture::Listen(_)));
        let changed = self.document.update(cx, |w, cx| {
            if !listening && w.session().auditioned_take().is_some_and(|a| a.is_held) {
                w.session_mut().end_audition();
            }
            w.tick(cx)
        });
        crate::favorites::refresh(cx);
        crate::effect_panel::refresh_presets(cx);
        // The session has now posted the omissions from successful imports.
        if !self.import_errors.is_empty() {
            self.complain(self.import_errors.join(" "), cx);
            self.import_errors.clear();
        }
        self.tell_views(&changed, cx);
        let effects = &mut self.effects;
        let problem = self.document.update(cx, |w, cx| {
            effects.poll_listening(w.session_mut(), cx);
            effects.poll_order(w.session_mut(), cx)
        });
        if let Some(problem) = problem {
            self.complain(problem, cx);
        }
        let shows_card = self.shows_card(cx);
        self.alternatives
            .update(cx, |pictures, cx| pictures.tick(&changed, shows_card, cx));
        if self.check_together_popup(cx) {
            cx.notify();
        }
        self.keep_focus(window, cx);
        for key in &changed.keys {
            if let Some(command) = commands::from_plugin_window(key) {
                let (focus, action) = (self.focus.clone(), (command.action)());
                // It is carried out by this view, which is being updated now.
                window.defer(cx, move |window, cx| {
                    focus.dispatch_action(&*action, window, cx);
                });
            }
        }
        if changed.wants_to_quit {
            cx.defer(application::quit);
        }
        if changed.jobs {
            self.jobs.set(self.document.read(cx).session().jobs());
            cx.notify();
        }
        self.intervals += 1;
        let playing = self.is_playing(cx);
        if self.intervals.is_multiple_of(METERS_EVERY) {
            self.read_meters(cx);
            let sharing = self.document.read(cx).session().sharing();
            let is_busy =
                playing || !self.jobs.is_idle() || sharing.status != SharingStatus::NotShared;
            if is_busy != self.awake.is_some() {
                self.awake = is_busy.then(Awake::new);
            }
        }
        let messages = self.document.read(cx).session().keyboards().messages();
        let now = cx.background_executor().now();
        let status = Status {
            playhead: self.document.read(cx).playhead(),
            cpu_percent: (self.meters.load * 100.0).round() as u32,
            midi_is_lit: self.midi.is_lit(messages, now),
        };
        // While playing, every frame is drawn anyway.
        if self.status != status && !playing {
            cx.notify();
        }
        self.status = status;
        if !changed.project.is_empty() {
            self.refresh_title(window, cx);
        }
        // A slider that is dragged changes them many times.
        if (self.live_settings_at).is_some_and(|at| at.elapsed() >= SAVE_INTERVAL) {
            self.save_live_settings(cx);
        }
        // The view moves with the playhead. Where it stops is what counts.
        if !playing && now.duration_since(self.saved_at) >= SAVE_INTERVAL {
            self.save_window(window, cx);
        }
        if let Some(bench) = self.timeline.read(cx).bench.as_ref()
            && bench.is_finished()
        {
            print!("{}", bench.report());
            cx.quit();
        }
    }

    /// For somebody who has closed the Share dialog before the server has answered.
    fn tell_not_moved(&mut self, cx: &mut Context<Self>) {
        let reason = self.document.update(cx, |w, _| {
            let reason = w.session().sharing().not_moved.clone();
            w.session_mut().forget_not_moved();
            reason
        });
        if let Some(reason) = reason {
            self.complain(share_dialog::not_moved(&reason), cx);
        }
    }

    fn tell_views(&mut self, changed: &Changed, cx: &mut Context<Self>) {
        let side = self.layout.side;
        if side == Some(Side::Audio) {
            self.audio_panel
                .update(cx, |panel, cx| panel.sync(Some(changed), cx));
        }
        let editor_is_open = self.layout.lower == Some(Lower::Editor);
        let selected = self.document.read(cx).selection().regions.clone();
        let (problem, redraw) = self.document.update(cx, |w, cx| {
            let session = w.session_mut();
            let problem = self.mixing.changed(session, changed, &selected, cx).err();
            self.effects.changed(session, changed, cx);
            (self.notes).changed(session, changed, &selected, &self.roll, cx);
            let redraw = self.people.changed(
                session,
                changed,
                (side == Some(Side::People)).then_some(&self.people_panel),
                (side == Some(Side::History)).then_some(&self.history),
                self.share_dialog.as_ref(),
                cx,
            );
            if editor_is_open {
                self.sounds.changed(w, changed, &self.audio, cx);
            }
            (problem, redraw)
        });
        if let Some(problem) = problem {
            self.complain(problem, cx);
        }
        if changed.sharing && self.share_dialog.is_none() {
            self.tell_not_moved(cx);
        }
        if changed.sharing || changed.transport || changed.devices {
            self.keep_live_settings(cx);
        }
        if changed.devices {
            self.output_problem = output_problem(self.document.read(cx).session());
            self.show_transpose(cx);
        }
        if changed.devices
            && let Some(Popup::Inputs { track, .. }) = self.open_popup
        {
            let channels = self.document.read(cx).session().input_channels();
            self.open_popup = (channels > 0).then_some(Popup::Inputs { track, channels });
            self.popup_keys.reset();
        }
        if !changed.parameters.is_empty() {
            let shows_lanes = self.timeline.read(cx).automation.is_shown;
            if shows_lanes {
                self.timeline.update(cx, |_, cx| cx.notify());
            }
            if self.open_popup.is_some() {
                cx.notify();
            }
        }
        if redraw || changed.devices {
            cx.notify();
        }
        if let Some(by) = changed.brought_in {
            self.show_brought_in(by, cx);
        }
    }

    fn read_meters(&mut self, cx: &mut Context<Self>) {
        let new = (self.document).update(cx, |w, cx| {
            self.effects.hands(w.session_mut(), cx);
            self.effects.frame(w.session(), cx);
            self.mixing.frame(w.session(), cx)
        });
        self.timeline
            .update(cx, |t, cx| t.set_levels(self.mixing.levels(), cx));
        let old = self.meters;
        let fall = |old: f32, new: f32| {
            let value = new.max(old * 0.83);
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
        let session = self.document.read(cx).session();
        let (late, track) = session.plugin_dropouts();
        let name = match track {
            Some(TrackId::OUTPUT) => Some(t!("Stereo Out")),
            Some(id) => session.project().track(id).map(|track| track.name.as_str()),
            None => None,
        };
        let track_changed = self.late_track.as_deref() != name;
        if track_changed {
            self.late_track = name.map(str::to_owned);
        }
        let old_late = std::mem::replace(&mut self.late_blocks, late);
        let now = cx.background_executor().now();
        if new.underruns > old.underruns || late > old_late {
            self.last_dropout = Some(now);
        }
        let has_dropouts = self
            .last_dropout
            .is_some_and(|at| now - at < DROPOUTS_SHOWN);
        let had_dropouts = std::mem::replace(&mut self.has_dropouts, has_dropouts);
        if (self.meters.levels, self.meters.underruns, has_dropouts)
            != (old.levels, old.underruns, had_dropouts)
            || late != old_late
            || track_changed
        {
            cx.notify();
        }
    }

    /// Before each frame in which the playhead moves.
    fn next_frame(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.document.read(cx).is_closed() {
            return;
        }
        if self.layout.lower == Some(Lower::Editor) {
            let is_audio = self.edits_audio(cx);
            self.document.update(cx, |w, cx| match is_audio {
                true => self.sounds.frame(w.session(), &self.audio, cx),
                false => self.notes.frame(w.session(), &self.roll, cx),
            });
        }
        if self.layout.side == Some(Side::Audio) {
            self.audio_panel
                .update(cx, audio_panel::AudioPanel::update_hint);
        }
        self.status.playhead = self.document.read(cx).playhead();
        cx.notify();
    }

    fn refresh_title(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = application::title(self.document.read(cx), cx);
        if self.title != title {
            window.set_window_title(&title);
            self.title = title;
        }
        application::show_alternatives(&self.document, cx);
    }

    // ---- what comes back with the project ----------------------------------

    fn save_window(&mut self, window: &Window, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let transport = w.session().transport();
        let (cycle, cycle_is_on) = w.session().personal_cycle();
        let factor = interface_size::of(cx);
        let bounds = window.window_bounds().get_bounds();
        let Bounds { origin, size } = bounds.map(|v| factor.to_system(v));
        // Only changes that can be saved should write window state.
        let mut layout = self.layout.clone();
        layout.show_lower(layout.lower);
        let state = SavedWindow {
            stacks: w.session().stack_view.clone(),
            playhead: w.session().resting_playhead() as Ticks,
            layout,
            view: self.timeline.read(cx).view(),
            cycle,
            cycle_is_on,
            punch: transport.punch,
            punch_is_on: transport.punch_is_on,
            metronome: transport.metronome,
            master_db: w.session().master_volume(),
            track: w.selection().track.map(TrackId::raw),
            bounds: Some([origin.x, origin.y, size.width, size.height].map(f32::from)),
            display: self.display,
        };
        if state != self.saved {
            let bytes = state.write();
            let extra = state.write_extra();
            self.document.update(cx, |w, cx| {
                match w.session_mut().set_window_state_with_extra(bytes, extra) {
                    Ok(()) => {
                        self.saved = state;
                        self.not_saved = None;
                    }
                    // It tries again every second.
                    Err(error) => {
                        if self.not_saved.replace(state.clone()) != Some(state) {
                            w.complain(error, cx);
                        }
                    }
                }
            });
        }
        // A refused replacement on Windows can take the whole interval.
        self.saved_at = cx.background_executor().now();
    }

    fn keep_live_settings(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            if crate::settings_window::keep_live_settings(cx, w.session().preferences()) {
                self.live_settings_at = Some(Instant::now());
            }
        });
    }

    fn save_live_settings(&mut self, cx: &mut Context<Self>) {
        if self.live_settings_at.take().is_some()
            && let Err(problem) = crate::settings_window::save_settings(cx)
        {
            self.complain(problem, cx);
        }
    }

    /// Just before the project is closed.
    pub fn put_away(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_file_drag(window, cx);
        if self.document.read(cx).is_closed() {
            return;
        }
        self.save_window(window, cx);
        self.keep_live_settings(cx);
        self.save_live_settings(cx);
        self.release_notes(cx);
    }

    /// Lets go of the notes being played, also when the keys go to the menu bar or a question.
    pub fn release_notes(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            if w.is_closed() {
                return;
            }
            let typing = self.typing.as_ref();
            (self.notes).release_all(w.session_mut(), &self.roll, typing, cx);
        });
    }

    // ---- what the views want -----------------------------------------------

    pub fn complain(&self, problem: impl Into<Notice>, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| w.complain(problem, cx));
    }

    pub fn perform(&self, command: Command, cx: &mut Context<Self>) {
        self.document
            .update(cx, |document, cx| document.perform(command, cx));
    }

    fn strip_asks(&mut self, event: &StripEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.strip_event(event, cx);
        let (popup, at) = match *event {
            StripEvent::OpenMenu { at, .. } => (Popup::Track, at),
            StripEvent::OpenInputs { track, at } => {
                let track = TrackId::from_raw(track);
                let channels = self.document.read(cx).session().input_channels();
                if channels == 0 {
                    let problem = n!("No input device is connected. Choose one in the settings.").0;
                    return self.document.update(cx, |w, cx| w.complain(problem, cx));
                }
                (Popup::Inputs { track, channels }, at)
            }
            StripEvent::OpenSends { track, send, at } => {
                let track = TrackId::from_raw(track);
                let send = send.map(SendId::from_raw);
                (Popup::Sends { track, send }, at)
            }
            StripEvent::SideChain { slot, at } => (Popup::SideChain(SlotId::from_raw(slot)), at),
            StripEvent::OpenOutputs { track, at } => (Popup::Outputs(TrackId::from_raw(track)), at),
            StripEvent::OpenAutomation { track, at } => {
                (Popup::AutomationMode(TrackId::from_raw(track)), at)
            }
            _ => return,
        };
        self.open_menu(&OpenMenu { popup, at }, window, cx);
    }

    pub fn strip_event(&mut self, event: &StripEvent, cx: &mut Context<Self>) {
        let event = match event {
            // It is about the selected track.
            StripEvent::OpenMenu { track, .. } => &StripEvent::Select(*track),
            event => event,
        };
        let mixing = &mut self.mixing;
        match *event {
            // As in Logic, this is also the selected track of the tracks area.
            StripEvent::Select(track) => {
                let track = Some(TrackId::from_raw(track));
                self.document.update(cx, |w, cx| {
                    w.session_mut().select_track(track);
                    let regions = w.selection().regions.clone();
                    w.select(track, regions, cx);
                });
            }
            StripEvent::OpenPlugin { slot } => self.open_plugin(SlotId::from_raw(slot), cx),
            StripEvent::SetMonitoring { track, on } => self.document.update(cx, |w, cx| {
                let track = TrackId::from_raw(track);
                if w.session().track_state(track).monitoring != on {
                    w.toggle_monitor(track, cx);
                }
            }),
            StripEvent::SetArmed {
                track,
                armed,
                exclusive,
            } => self.document.update(cx, |w, cx| {
                let track = TrackId::from_raw(track);
                if w.session().track_state(track).armed != armed {
                    w.toggle_arm(track, exclusive, cx);
                }
            }),
            // Nothing in the project changes before the button is released.
            StripEvent::SetVolume {
                finished: false, ..
            }
            | StripEvent::SetPan {
                finished: false, ..
            }
            | StripEvent::SetSendLevel {
                finished: false, ..
            }
            | StripEvent::ResetPeak { .. } => self.document.update(cx, |w, cx| {
                if let Err(problem) = mixing.strip_event(w.session_mut(), event, cx) {
                    w.complain(problem, cx);
                }
            }),
            _ => self.document.update(cx, |w, cx| {
                w.bridge(cx, |session, cx| mixing.strip_event(session, event, cx));
            }),
        }
        if let Some(slot) = self.mixing.new_effect.take() {
            self.open_plugin(slot, cx);
        }
    }

    fn panel_event(&mut self, event: &PanelEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Who tries a preset knows that a number for the knobs of before is of no use.
        if let PanelEvent::StopListening { slot }
        | PanelEvent::TryPreset { slot, .. }
        | PanelEvent::LoadPreset { slot, .. }
        | PanelEvent::Preset(slot, _) = *event
        {
            self.effects.stop_listening(SlotId::from_raw(slot), cx);
        }
        match *event {
            PanelEvent::MatchLoudness { slot } => {
                let (effects, slot) = (&mut self.effects, SlotId::from_raw(slot));
                self.document
                    .update(cx, |w, cx| effects.match_loudness(w.session(), slot, cx));
            }
            PanelEvent::SetThreshold { slot, band } => {
                let (effects, slot) = (&mut self.effects, SlotId::from_raw(slot));
                self.document.update(cx, |w, cx| {
                    effects.set_threshold(w.session(), slot, band, cx)
                });
            }
            PanelEvent::StopListening { .. } => {}
            PanelEvent::DropSamples(ref files) => {
                if files::samples(files.paths()) {
                    self.dropped(files, window, cx);
                }
            }
            PanelEvent::DropFile(ref file) => self.drop_audio(file, window, cx),
            PanelEvent::SideChain { slot, at } => {
                self.open_menu(
                    &OpenMenu {
                        popup: Popup::SideChain(SlotId::from_raw(slot)),
                        at,
                    },
                    window,
                    cx,
                );
            }
            PanelEvent::OpenMenu { slot, knob, at } => {
                let of = Automated::Knob(SlotId::from_raw(slot), knob);
                let popup = Popup::Knob(of);
                self.open_menu(&OpenMenu { popup, at }, window, cx);
            }
            PanelEvent::SavePreset { slot, .. } => {
                let result = self.document.update(cx, |w, cx| {
                    w.attempt(cx, |session| Effects::event(session, event))
                });
                let result = result.map_err(|error| error.to_string());
                (self.effects.panels).update(cx, |panels, cx| {
                    panels.saved(slot, result, window, cx);
                });
                crate::effect_panel::refresh_presets(cx);
            }
            PanelEvent::AddSamples(..)
            | PanelEvent::AddTurns(..)
            | PanelEvent::ReplaceSample(..)
            | PanelEvent::FindLoop(..)
            | PanelEvent::MapByPitch(..) => self.order_samples(event.clone(), cx),
            PanelEvent::Complain(ref why) => {
                self.document.update(cx, |w, cx| w.complain(why, cx));
            }
            // A held value is local. If it keeps a trial, the next tick reports that edit.
            PanelEvent::Turn {
                finished: false, ..
            }
            | PanelEvent::HoldZone(..)
            | PanelEvent::HoldSlices(..)
            | PanelEvent::DropZones => self.document.update(cx, |w, cx| {
                if let Err(problem) = Effects::event(w.session_mut(), event) {
                    w.complain(problem, cx);
                }
            }),
            _ => self.document.update(cx, |w, cx| {
                w.change(cx, |session| Effects::event(session, event));
            }),
        }
        let session = self.document.read(cx).session();
        let changed = match *event {
            PanelEvent::LoadPreset { slot, .. }
            | PanelEvent::TryPreset { slot, .. }
            | PanelEvent::SavePreset { slot, .. }
            | PanelEvent::NamePreset { slot, .. } => Some(SlotId::from_raw(slot)),
            _ => (event.zone()).and_then(|id| Some(session.project().zone(id)?.0)),
        };
        if let Some(slot) = changed {
            let data = effects::panel(session, slot);
            self.effects.answered(data, cx);
        }
    }

    /// What a Sampler's window orders and what takes its time. The files come from a dialog.
    fn order_samples(&mut self, event: PanelEvent, cx: &mut Context<Self>) {
        if self.effects.is_ordered(&event) {
            return self.effects.end_order(cx);
        }
        if matches!(event, PanelEvent::FindLoop(..) | PanelEvent::MapByPitch(..)) {
            return self.begin_order(&event, Vec::new(), cx);
        }
        let wanted = match event {
            PanelEvent::ReplaceSample(..) => file_dialogs::Wanted::Sample,
            _ => file_dialogs::Wanted::Audio,
        };
        let files = file_dialogs::open(wanted, cx);
        cx.spawn(async move |this, cx| {
            let result = files.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(paths) if paths.is_empty() => {}
                Ok(paths) => this.begin_order(&event, paths, cx),
                Err(problem) => this.complain(problem, cx),
            });
        })
        .detach();
    }

    fn begin_order(&mut self, event: &PanelEvent, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        let effects = &mut self.effects;
        self.document.update(cx, |w, cx| {
            if !w.is_closed() {
                w.bridge(cx, |session, cx| effects.order(session, event, files, cx));
            }
        });
    }

    pub fn region_event(&mut self, event: &RegionEvent, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            let stayed = w.bridge(cx, |session, _| self.mixing.region_event(session, event));
            if let Some(stayed) = stayed.flatten() {
                w.complain(stayed, cx);
            }
        });
    }

    /// Moves the notes and the hits of the selected regions to the grid of the LCD.
    pub fn quantize(&mut self, cx: &mut Context<Self>) {
        let quantize = Quantize::of_division(self.timeline.read(cx).grid.division);
        let regions = self.document.read(cx).selected_regions();
        let regions = regions.map(|clip| clip.id.raw()).collect();
        let options = self.mixing.inspector.read(cx).q;
        self.region_event(
            &RegionEvent::SetQuantize {
                regions,
                quantize,
                options,
            },
            cx,
        );
    }

    pub fn transpose(&mut self, semitones: i8, cx: &mut Context<Self>) {
        let regions = self.selected_midi(cx);
        self.region_event(&RegionEvent::SetTranspose { regions, semitones }, cx);
    }

    fn selected_midi(&self, cx: &App) -> Vec<u128> {
        let selected = self.document.read(cx).selected_regions();
        selected
            .filter(|clip| clip.kind == TrackKind::Instrument)
            .map(|clip| clip.id.raw())
            .collect()
    }

    fn roll_event(&mut self, event: &RollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (notes, roll) = (&mut self.notes, &self.roll);
        self.document.update(cx, |w, cx| match event {
            // These are no edits.
            RollEvent::GoTo(_)
            | RollEvent::PreviewOn { .. }
            | RollEvent::PreviewOff { .. }
            | RollEvent::Close => {
                if let Err(problem) = notes.roll_event(w.session_mut(), event, roll, cx) {
                    w.complain(problem, cx);
                }
            }
            _ => {
                w.bridge(cx, |session, cx| notes.roll_event(session, event, roll, cx));
            }
        });
        if matches!(event, RollEvent::Close) && self.layout.lower == Some(Lower::Editor) {
            self.close_lower(window, cx);
        }
    }

    fn share_event(&mut self, event: &ShareEvent, window: &mut Window, cx: &mut Context<Self>) {
        if *event == ShareEvent::ChooseServer {
            // The dialog stays, and shows what is chosen there.
            return cx.defer(crate::settings_window::open_sharing);
        }
        if matches!(event, ShareEvent::Close | ShareEvent::Join) {
            self.share_dialog = None;
            self.document
                .update(cx, |w, _| w.session_mut().forget_not_moved());
            if *event == ShareEvent::Join {
                cx.defer(application::join_with_invite);
            }
            return self.focus_tracks(window, cx);
        }
        self.document.update(cx, |w, cx| {
            w.bridge(cx, |session, _| self.people.share_event(session, event));
        });
        if *event == ShareEvent::Share {
            ask_to_connect(&self.document, window, cx);
        }
    }

    // ---- transport -------------------------------------------------------

    /// With the cycle on, playback starts at its beginning.
    pub fn play_or_stop(&mut self, cx: &mut Context<Self>) {
        self.close_bubble(cx);
        let session = self.document.read(cx).session();
        let ends = session.transport().playing || session.auditioned_take().is_some();
        self.document.update(cx, |w, cx| {
            w.with_session(cx, |session| session.play_or_stop());
        });
        if !ends {
            self.timeline.update(cx, Timeline::show_playhead);
        }
    }

    pub fn press_play(&mut self, cx: &mut Context<Self>) {
        self.close_bubble(cx);
        if !self.is_playing(cx) {
            self.document.update(cx, |w, cx| {
                w.with_session(cx, |session| session.play());
            });
            self.timeline.update(cx, Timeline::show_playhead);
        }
    }

    /// The first press stops. The next one goes back to the beginning.
    pub fn press_stop(&mut self, cx: &mut Context<Self>) {
        self.close_bubble(cx);
        let session = self.document.read(cx).session();
        let is_alone = !session.transport().playing
            && (session.listening().is_some() || session.auditioned_take().is_some());
        self.document.update(cx, |w, cx| {
            w.with_session(cx, |session| session.stop());
        });
        // That has nothing to do with the playhead. Somebody may look at another place.
        if !is_alone {
            self.timeline.update(cx, Timeline::show_playhead);
        }
    }

    pub fn play_from_selection(&mut self, cx: &mut Context<Self>) {
        self.close_bubble(cx);
        let range = self.timeline.update(cx, |t, cx| {
            t.selected_boxes_range(cx).or_else(|| t.selection_range(cx))
        });
        let Some((start, _)) = range else {
            return self.play_or_stop(cx);
        };
        self.document.update(cx, |w, cx| {
            w.with_session(cx, |session| session.play_from(start));
        });
        self.timeline.update(cx, Timeline::show_playhead);
    }

    pub fn go_to_end_of_last_region(&mut self, cx: &mut Context<Self>) {
        let end = self.document.read(cx).project().end();
        self.timeline
            .update(cx, |timeline, cx| timeline.go_to(end, cx));
    }

    pub fn record(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, Workspace::record);
    }

    pub fn capture_recording(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            w.change(cx, Session::capture_midi);
        });
    }

    pub fn discard_recording(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, Workspace::discard_recording);
    }

    pub fn toggle_metronome(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            w.with_session(cx, |session| {
                session.set_metronome(!session.transport().metronome);
            });
        });
    }

    pub fn toggle_auto_input(&mut self, cx: &mut Context<Self>) {
        let on = !self
            .document
            .read(cx)
            .session()
            .preferences()
            .auto_input_monitoring;
        if let Err(problem) =
            crate::settings_window::change_settings(cx, |s| s.auto_input_monitoring = on)
        {
            self.complain(problem, cx);
        } else {
            self.document.update(cx, |w, cx| {
                w.notices.tell(match on {
                    true => n!("Auto Input Monitoring on").0,
                    false => n!("Auto Input Monitoring off").0,
                });
                cx.notify();
            });
        }
    }

    /// For the next recording. One that runs keeps to what was chosen when it began.
    pub fn set_overlapping_audio(&mut self, overlapping: OverlappingAudio, cx: &mut Context<Self>) {
        let result = crate::settings_window::change_settings(cx, |s| {
            s.overlapping_audio = overlapping;
        });
        if let Err(problem) = result {
            self.complain(problem, cx);
        }
        cx.notify();
    }

    /// The same for notes.
    pub fn set_overlapping_midi(&mut self, overlapping: OverlappingMidi, cx: &mut Context<Self>) {
        let result = crate::settings_window::change_settings(cx, |s| {
            s.overlapping_midi = overlapping;
        });
        if let Err(problem) = result {
            self.complain(problem, cx);
        }
        cx.notify();
    }

    /// In semitones, for everything that is played live on this Mac.
    pub fn keyboard_transpose(&self, cx: &App) -> i8 {
        let session = self.document.read(cx).session();
        session.preferences().keyboard_transpose
    }

    pub fn transpose_keyboard(&mut self, by: i8, cx: &mut Context<Self>) {
        let (least, most) = KEYBOARD_TRANSPOSE.into_inner();
        let semitones = (self.keyboard_transpose(cx) + by).clamp(least, most);
        self.set_keyboard_transpose(semitones, cx);
    }

    pub fn set_keyboard_transpose(&mut self, semitones: i8, cx: &mut Context<Self>) {
        let result =
            crate::settings_window::change_settings(cx, |s| s.keyboard_transpose = semitones);
        if let Err(problem) = result {
            self.complain(problem, cx);
        }
        self.show_transpose(cx);
    }

    /// An agent or the settings may have changed it.
    fn show_transpose(&mut self, cx: &mut Context<Self>) {
        let semitones = self.keyboard_transpose(cx);
        if let Some(typing) = &self.typing {
            typing.update(cx, |typing, cx| typing.set_transpose(semitones, cx));
        }
        if semitones == 0 && self.open_popup == Some(Popup::Transpose) {
            self.open_popup = None;
        }
        cx.notify();
    }

    pub fn toggle_count_in(&mut self, cx: &mut Context<Self>) {
        let bars = self
            .document
            .read(cx)
            .session()
            .preferences()
            .count_in_bars
            .min(2) as u8;
        let bars = if bars == 0 {
            self.count_in_bars
        } else {
            self.count_in_bars = bars;
            0
        };
        let result = crate::settings_window::change_settings(cx, |s| s.count_in_bars = bars);
        if let Err(problem) = result {
            self.complain(problem, cx);
        }
        cx.notify();
    }

    // ---- files -----------------------------------------------------------

    /// Everything is on disk already. This makes a version to go back to.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            w.change(cx, Session::save);
        });
    }

    pub fn save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.document.read(cx).saving_as {
            return;
        }
        let panel = projects::save_as_panel(self.document.read(cx).session(), cx);
        // Choosing it again ends the wait of the last time.
        self.saving_as = Some(cx.spawn_in(window, async move |this, cx| {
            let path = match panel.await {
                Ok(Some(path)) => path,
                Ok(None) => return,
                Err(problem) => {
                    let _ = this.update(cx, |this, cx| this.complain(problem, cx));
                    return;
                }
            };
            let Some(without) = missing_files::wait(&this, cx).await else {
                return;
            };
            // Edits and uploads can start while we wait for incoming files.
            let Ok(document) = this.read_with(cx, |this, _| this.document.clone()) else {
                return;
            };
            gpui::AsyncApp::update(cx, |cx| {
                if application::project(cx) != Some(&document) {
                    return;
                }
                application::ask_to_leave(application::Leaving::SaveAs, cx, move |cx| {
                    if document.read(cx).is_closed() {
                        return;
                    }
                    application::save_project_as(document, &path, &without, cx);
                });
            });
        }));
    }

    /// Asks for a name. The project stays what it is.
    pub fn save_as_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // What begins from it looks like this window.
        self.save_window(window, cx);
        let previous = window.focused(cx).unwrap_or_else(|| self.focus.clone());
        let document = self.document.clone();
        let dialog = cx.new(|cx| TemplateDialog::new(document, window, cx));
        self.show_bounce(dialog, previous, window, cx);
    }

    /// Onto the selected audio track, or else a new one.
    pub fn choose_audio(&mut self, cx: &mut Context<Self>) {
        self.choose_media(file_dialogs::Wanted::Audio, cx);
    }

    fn choose_media(&mut self, wanted: file_dialogs::Wanted, cx: &mut Context<Self>) {
        let files = file_dialogs::open(wanted, cx);
        cx.spawn(async move |this, cx| {
            let result = files.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(paths) => this.import(&paths, ImportFrom::Panel(wanted), cx),
                Err(problem) => this.complain(problem, cx),
            });
        })
        .detach();
    }

    fn import(&mut self, paths: &[PathBuf], from: ImportFrom, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        if paths.is_empty() || w.is_closed() {
            return;
        }
        let (placement, midi_only) = match from {
            ImportFrom::Panel(wanted) => {
                let track = w.selection().track.filter(|id| {
                    w.project()
                        .track(*id)
                        .is_some_and(|t| t.kind == TrackKind::Audio)
                });
                let tick = w.playhead().max(0.0);
                (
                    Placement {
                        track,
                        audio: tick as Ticks,
                        midi: files::midi_start(tick, w.project().bars()),
                    },
                    wanted == file_dialogs::Wanted::Midi,
                )
            }
            ImportFrom::Drop(placement) => (placement, false),
        };
        if !midi_only && !paths.iter().any(|path| is_midi(path)) {
            self.place_import(paths.iter().cloned().map(ImportFile::Audio), placement, cx);
            return;
        }

        let project = w.session().path();
        let alternative = w.session().editor().alternative();
        let paths = paths.to_vec();
        let at = placement.midi;
        #[cfg(test)]
        let gate = cx.try_global::<MidiFileGate>().cloned();
        cx.spawn(async move |this, cx| {
            let files = cx
                .background_spawn(async move {
                    #[cfg(test)]
                    if let Some(gate) = gate {
                        gate.wait().await;
                    }
                    paths
                        .into_iter()
                        .map(|path| {
                            if midi_only || is_midi(&path) {
                                let midi = MidiImport::read(&path, at);
                                ImportFile::Midi(path, midi)
                            } else {
                                ImportFile::Audio(path)
                            }
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let w = this.document.read(cx);
                if !w.is_closed()
                    && w.session().path() == project
                    && w.session().editor().alternative() == alternative
                {
                    // Let MIDI set the conductor before a session tick can land queued audio.
                    this.place_import(files, placement, cx);
                }
            });
        })
        .detach();
    }

    fn place_import(
        &mut self,
        files: impl IntoIterator<Item = ImportFile>,
        placement: Placement,
        cx: &mut Context<Self>,
    ) {
        let mut audio_track = placement.track;
        self.document.update(cx, |w, cx| {
            let mut imported = Vec::new();
            w.change(cx, |session| {
                for file in files {
                    let (path, result) = match file {
                        ImportFile::Midi(path, midi) => {
                            let result = midi.and_then(|midi| session.import_midi(&path, midi));
                            (path, result.map(|ids| imported.extend(ids)))
                        }
                        ImportFile::Audio(path) => {
                            // Only the first audio file takes the row under the pointer.
                            let result =
                                session.import_audio(&path, audio_track.take(), placement.audio);
                            (path, result)
                        }
                    };
                    if let Err(error) = result {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        self.import_errors.push(n!(
                            "“{name}” was not imported. {error}",
                            name = name,
                            error = error
                        ));
                    }
                }
                Ok::<_, SessionError>(())
            });
            if let Some(first) = imported.first().and_then(|id| w.project().clip(*id)) {
                w.select(Some(first.track), imported, cx);
            }
        });
    }

    pub(crate) fn midi_actions(&self, root: Div, cx: &Context<Self>) -> Div {
        let selected = self.document.read(cx).midi_selection().next().is_some();
        root.on_action(cx.listener(|this, _: &commands::ImportMidi, window, cx| {
            this.close_menus(window, cx);
            this.choose_media(file_dialogs::Wanted::Midi, cx);
        }))
        .when(selected, |root| {
            root.on_action(cx.listener(|this, _: &commands::ExportMidi, window, cx| {
                this.close_menus(window, cx);
                this.export_midi(cx);
            }))
        })
    }

    fn export_midi(&self, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        // Keep the exact selection even if it changes while the panel is open.
        let clips: Vec<_> = w.midi_selection().collect();
        let editor = w.session().editor();
        let (song, song_name) = (editor.alternative(), editor.alternative_name());
        let project = w.session().path();
        let folder = project
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_owned)
            .or_else(std::env::home_dir)
            .unwrap_or_default();
        let name = format!("{}.mid", w.project().name());
        let panel = file_dialogs::save(&folder, &name, cx);
        #[cfg(test)]
        let gate = cx.try_global::<MidiFileGate>().cloned();
        cx.spawn(async move |this, cx| {
            let chosen = match panel.await {
                Ok(Some(chosen)) => chosen,
                Ok(None) => return,
                Err(problem) => {
                    let _ = this.update(cx, |this, cx| this.complain(problem, cx));
                    return;
                }
            };
            let prepared = this.update(cx, |this, cx| {
                this.document.update(cx, |w, cx| {
                    if w.is_closed() {
                        return None;
                    }
                    if w.session().path() != project {
                        w.complain(
                            n!("The project changed. Export the MIDI file again.").0,
                            cx,
                        );
                        return None;
                    }
                    // The same regions can have other notes there.
                    if w.session().editor().alternative() != song {
                        let text = n!(
                            "Nothing was exported, because another alternative is open now. Open “{alternative}” and export again.",
                            alternative = song_name
                        );
                        w.complain(text, cx);
                        return None;
                    }
                    w.dismiss_notice(cx);
                    match w.session().prepare_midi_export(&clips) {
                        Ok(prepared) => Some(prepared),
                        Err(problem) => {
                            w.complain(problem, cx);
                            None
                        }
                    }
                })
            });
            let Ok(Some((midi, notice))) = prepared else {
                return;
            };
            let result = cx
                .background_spawn(async move {
                    #[cfg(test)]
                    if let Some(gate) = gate {
                        gate.wait().await;
                    }
                    let path = midi_path(&chosen);
                    if path == chosen {
                        return midi_file::write(&path, &midi).map_err(SessionError::from);
                    }
                    match midi_file::write_new(&path, &midi) {
                        Err(MediaError::Io(error))
                            if error.kind() == std::io::ErrorKind::AlreadyExists =>
                        {
                            Err(n!("That MIDI file already exists. Choose its full name to replace it.")
                                .0
                                .into())
                        }
                        result => result.map_err(SessionError::from),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.document.update(cx, |w, cx| {
                    if w.is_closed() {
                        return;
                    }
                    match (result, notice) {
                        (Err(problem), _) => w.complain(problem, cx),
                        (Ok(()), Some(notice)) => {
                            w.notices.tell(notice);
                            cx.notify();
                        }
                        (Ok(()), None) => {}
                    }
                });
            });
        })
        .detach();
    }

    fn cancel_file_drag(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.timeline.read(cx).files.is_none() {
            return false;
        }
        self.timeline.update(cx, Timeline::clear_files);
        cx.stop_active_drag(window);
        true
    }

    /// Files from the Finder land where they are dropped.
    fn dropped(&mut self, files: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let position = window.mouse_position();
        if let Some(target) = self.timeline.read(cx).sample_target(position, cx)
            && files::samples(files.paths())
        {
            self.document.update(cx, |w, cx| {
                w.change(cx, |s| {
                    s.keep_tried()?;
                    s.add_zones_from_files(target, files.paths())
                });
            });
            return;
        }
        let placement = self
            .timeline
            .update(cx, |t, cx| t.placement(position, window.modifiers(), cx));
        self.import(files.paths(), ImportFrom::Drop(placement), cx);
    }

    pub fn open_bounce(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bounce_dialog.is_some() {
            return;
        }
        let document = self.document.clone();
        let previous = window.focused(cx).unwrap_or_else(|| self.focus.clone());
        let dialog = cx.new(|cx| BounceDialog::new(document, window, cx));
        self.show_bounce(dialog, previous, window, cx);
    }

    fn show_bounce<T: Render + gpui::EventEmitter<DismissEvent>>(
        &mut self,
        dialog: Entity<T>,
        previous: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // What somebody hears goes into the file. A command of the menu bar is no click outside.
        if self.document.read(cx).session().slot_tried().is_some() {
            (self.document).update(cx, |w, cx| w.change(cx, Session::keep_tried));
        }
        cx.subscribe_in(
            &dialog,
            window,
            move |this, _, _: &DismissEvent, window, cx| {
                this.bounce_dialog = None;
                previous.focus(window, cx);
                cx.notify();
            },
        )
        .detach();
        self.bounce_dialog = Some(dialog.into());
        cx.notify();
    }

    pub fn open_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.share_dialog.is_some() {
            return;
        }
        let dialog = cx.new(|cx| ShareDialog::new(window, cx));
        cx.subscribe_in(&dialog, window, |this, _, event, window, cx| {
            this.share_event(event, window, cx);
        })
        .detach();
        self.share_dialog = Some(dialog);
        let session = self.document.read(cx).session();
        let is_first = match session.share_target() {
            ShareTarget::NoServer => !session.is_shared_from_here(),
            ShareTarget::Unsaved => true,
            _ => false,
        };
        if is_first && session.sharing().status == SharingStatus::NotShared {
            // That comes first. The dialog waits behind the settings.
            cx.defer(crate::settings_window::open_sharing);
        }
        cx.notify();
    }

    // ---- window ----------------------------------------------------------

    pub fn focus_tracks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.timeline.read(cx).focus.clone();
        focus.focus(window, cx);
        cx.notify();
    }

    /// What had the focus is gone, such as a text field in an inspector that closes.
    /// Without a focus no key command works. What was around it gets the focus.
    fn return_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let around = window.focus_lost_restore_target(cx);
        around.as_ref().unwrap_or(&self.focus).focus(window, cx);
        // This happens while a frame is drawn. Only the next one knows the new focus.
        cx.defer_in(window, |_, _, cx| cx.notify());
    }

    pub fn toggle_inspector(&mut self, cx: &mut Context<Self>) {
        self.layout.inspector = !self.layout.inspector;
        if !self.layout.inspector {
            let inspector = &self.mixing.inspector;
            inspector.update(cx, |inspector, cx| {
                inspector.close_popups(cx);
                inspector.let_go(cx);
            });
        }
        cx.notify();
    }

    pub fn toggle_lower(&mut self, lower: Lower, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.layout.lower;
        self.layout.toggle_lower(lower);
        self.lower_changed(before, window, cx);
    }

    pub fn open_lower(&mut self, lower: Lower, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.layout.lower;
        self.layout.show_lower(Some(lower));
        self.lower_changed(before, window, cx);
    }

    /// The close button of an editor puts the whole area away.
    pub fn close_lower(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.layout.lower;
        self.layout.show_lower(None);
        self.lower_changed(before, window, cx);
    }

    /// Ends what goes on in the view that is gone, and gives the keys to the one that is there.
    fn lower_changed(
        &mut self,
        before: Option<Lower>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if before != self.layout.lower {
            self.splitter = None;
            match before {
                Some(Lower::Mixer) => self.mixing.mixer.update(cx, |mixer, cx| {
                    mixer.close_popups(cx);
                    mixer.let_go(cx);
                }),
                // Also ends what is heard of a note that is being held.
                Some(Lower::Editor) => {
                    self.roll.update(cx, |roll, cx| roll.cancel(cx));
                    self.audio.update(cx, |audio, cx| audio.cancel(cx));
                }
                None => {}
            }
        }
        let focus = match self.layout.lower {
            Some(Lower::Editor) if self.edits_audio(cx) => {
                self.show_audio(cx);
                self.audio.focus_handle(cx)
            }
            Some(Lower::Editor) => self.roll.focus_handle(cx),
            Some(Lower::Mixer) => self.mixer_focus.clone(),
            None => return self.focus_tracks(window, cx),
        };
        focus.focus(window, cx);
        cx.notify();
    }

    /// Opens this panel on the right, or closes it if it is open.
    pub fn toggle_side(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let was_audio = self.layout.side == Some(Side::Audio);
        if was_audio {
            self.document.update(cx, |w, cx| {
                self.audio_panel
                    .update(cx, |panel, _| panel.close(w.session_mut()));
            });
        } else if side == Side::Audio {
            self.audio_panel.update(cx, |panel, cx| {
                panel.remember_focus(window, cx);
                panel.sync(None, cx);
            });
        }
        match self.layout.side == Some(side) {
            true => self.layout.toggle_side(),
            false => self.layout.show_side(side),
        }
        if was_audio || side == Side::Audio {
            self.focus_audio(window, cx);
        }
        cx.notify();
    }

    pub fn toggle_typing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(typing) = &self.typing {
            return typing.update(cx, |typing, cx| {
                typing.set_visible(!typing.is_visible(), window, cx);
            });
        }
        let typing = cx.new(|cx| MusicalTyping::new(window, cx));
        cx.subscribe(&typing, |this, _, event: &TypingEvent, cx| {
            if let TypingEvent::Transpose(semitones) = *event {
                return this.set_keyboard_transpose(semitones, cx);
            }
            this.document.update(cx, |w, _| {
                // The last releases may come while the project is closing.
                if !w.is_closed() {
                    this.notes.typing_event(w.session_mut(), event);
                }
            });
        })
        .detach();
        cx.observe(&typing, |_, _, cx| cx.notify()).detach();
        self.typing = Some(typing);
        self.show_transpose(cx);
    }

    /// The window of a plug-in, or the panel of one of Moss's own effects.
    pub(crate) fn open_plugin(&mut self, slot: SlotId, cx: &mut Context<Self>) {
        self.document.update(cx, |w, cx| {
            let is_own = w.session().midi_effect(slot).is_some()
                || w.session().effect(slot).is_some()
                || w.session().instrument(slot).is_some();
            if is_own {
                let track = w.project().slot(slot).map(|slot| slot.track);
                return match w.session().editor().check_not_frozen(track) {
                    Ok(()) => self.effects.open(w.session(), slot, cx),
                    Err(error) => w.complain(error, cx),
                };
            }
            // Not `change`: what a new track is missing is still to be read.
            if let Err(error) = w.with_session(cx, |s| s.open_plugin_window(slot)) {
                w.complain(error, cx);
            }
        });
    }

    /// Closes all windows of plugins, or brings back those that were open. If there
    /// are none, it opens those of the selected track.
    pub fn toggle_plugin_windows(&mut self, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let project = w.project();
        let slots_of = |track: TrackId| {
            project
                .midi_slots(track)
                .iter()
                .chain(project.slots(track))
                .map(|slot| slot.id)
        };
        let strips = project.strips_in_order().into_iter();
        let all: Vec<_> = strips.flat_map(|strip| slots_of(strip.id)).collect();
        let is_open = |id: &SlotId| w.session().slot_state(*id).window_is_open;
        let mut open: Vec<_> = all.iter().copied().filter(is_open).collect();
        open.extend(self.effects.slots(cx));
        if !open.is_empty() {
            for slot in &open {
                self.effects.close(*slot, cx);
                (self.document).update(cx, |w, _| w.session_mut().close_plugin_window(*slot));
            }
            self.hidden_windows = open;
            return;
        }
        let mut wanted = std::mem::take(&mut self.hidden_windows);
        wanted.retain(|slot| all.contains(slot));
        if wanted.is_empty() {
            wanted.extend(w.selection().track.into_iter().flat_map(slots_of));
        }
        for slot in wanted {
            self.open_plugin(slot, cx);
        }
    }

    /// Key commands that are plain characters or must not repeat. Not key bindings, because
    /// those also fire when a held key repeats and while typing in a text field.
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if widgets::is_window_system_key(&event.keystroke) {
            return;
        }
        if event.keystroke.key == "escape" && self.cancel_file_drag(window, cx) {
            return cx.stop_propagation();
        }
        if self.typing_key(event, window, cx) {
            return;
        }
        if event.keystroke.key == "escape" {
            let is_free = self.timeline.read(cx).dialog.is_none();
            if is_free && (self.effects.panels).update(cx, |p, cx| p.escape(cx)) {
                return cx.stop_propagation();
            }
            (self.timeline).update(cx, |t, cx| match t.dialog {
                Some(Dialog::New(_)) => t.close_new_track(window, cx),
                Some(Dialog::Stack(_)) => {
                    t.close_stack_dialog(window, cx);
                }
                _ => t.cancel(cx),
            });
            return cx.stop_propagation();
        }
        if self.timeline.read(cx).dialog.is_some() {
            return cx.stop_propagation();
        }
        let plays_notes = (self.typing.as_ref()).is_some_and(|t| t.read(cx).is_visible());
        let files_have_focus = self.audio_panel.focus_handle(cx).is_focused(window);
        let first_track = self.timeline.read(cx).new_track_form().cloned();
        if !files_have_focus
            && first_track.is_some_and(|form| {
                form.update(cx, |form, cx| form.key(event, !plays_notes, window, cx))
            })
        {
            return cx.stop_propagation();
        }
        let Some(command) = plain_command(&event.keystroke) else {
            return;
        };
        let regions_have_focus =
            !self.roll.focus_handle(cx).is_focused(window) && !files_have_focus;
        if command.regions_only() && !regions_have_focus {
            return;
        }
        if !widgets::is_held(event, cx) {
            window.dispatch_action((command.action)(), cx);
        }
        cx.stop_propagation();
    }

    /// A menu that is open and does not have the focus itself.
    fn has_menu(&self, cx: &App) -> bool {
        self.open_popup.is_some()
            || self.effects.panels.read(cx).has_menu(cx)
            || self.layout.inspector && self.mixing.inspector.read(cx).has_menu(cx)
            || (self.timeline.read(cx).new_track_form())
                .is_some_and(|form| form.read(cx).has_menu())
    }

    pub(crate) fn shows_menu(&self, cx: &App) -> bool {
        if self.document.read(cx).is_closed() {
            return false;
        }
        self.has_menu(cx)
            || self.layout.inspector && self.mixing.inspector.read(cx).shows_popup(cx)
            || self.layout.side == Some(Side::Audio) && self.audio_panel.read(cx).shows_menu()
            || self
                .timeline
                .read(cx)
                .new_track_form()
                .is_some_and(|form| form.read(cx).shows_browser())
            || match self.layout.lower {
                Some(Lower::Mixer) => self.mixing.mixer.read(cx).shows_menu(cx),
                Some(Lower::Editor) if self.edits_audio(cx) => self.audio.read(cx).has_menu(cx),
                Some(Lower::Editor) => self.roll.read(cx).has_menu(cx),
                None => false,
            }
    }

    /// Somebody else has added the first track while the cards were in use in the lanes.
    /// They go on in the dialog, but never take the keys from something else.
    fn show_waiting_cards(&mut self, window: &Window, cx: &mut Context<Self>) {
        let timeline = self.timeline.read(cx);
        let Some(form) = timeline
            .waiting
            .as_ref()
            .filter(|_| timeline.dialog.is_none())
        else {
            return;
        };
        let has_keys = form.read(cx).has_keys(window, cx);
        if !has_keys && !form.read(cx).is_in_use(cx) {
            return self.timeline.update(cx, |t, _| t.waiting = None);
        }
        let tracks = [&self.focus, &self.mixer_focus, &timeline.focus];
        let is_free = has_keys || (window.focused(cx)).is_none_or(|focus| tracks.contains(&&focus));
        if is_free && !self.has_menu(cx) {
            (self.timeline).update(cx, |t, _| t.dialog = t.waiting.take().map(Dialog::New));
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn selection_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_dialog(cx) || self.has_menu(cx) || cx.has_active_drag() {
            return;
        }
        if self
            .effects
            .panels
            .update(cx, |p, cx| p.selection_menu(window, cx))
        {
            return;
        }
        if self.roll.focus_handle(cx).is_focused(window) {
            self.roll.update(cx, |r, cx| r.selection_menu(window, cx));
        } else if self.audio.focus_handle(cx).is_focused(window) {
            self.audio.update(cx, |a, cx| a.selection_menu(window, cx));
        } else if self.timeline.read(cx).focus.is_focused(window) || self.focus.is_focused(window) {
            self.timeline
                .update(cx, |t, cx| t.selection_menu(window, cx));
        }
    }

    /// A question or menu gets the keys before whatever has the focus. The
    /// focus decides what the commands in a menu are about.
    /// Musical Typing gets its playing keys before the Piano Roll's shortcuts.
    fn capture_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if widgets::is_window_system_key(&event.keystroke) {
            return;
        }
        if file_dialogs::is_asking(window, cx) {
            return cx.stop_propagation();
        }
        #[cfg(not(target_os = "macos"))]
        if crate::app_menu::has_taken_key(cx) {
            return cx.stop_propagation();
        }
        // Escape goes back by one step, even when the press has changed what has the keys.
        if event.keystroke.key == "escape" && widgets::is_held(event, cx) {
            return cx.stop_propagation();
        }
        if event.keystroke.key == "enter"
            && matches!(self.timeline.read(cx).dialog, Some(Dialog::Delete(_)))
        {
            if !widgets::is_held(event, cx) && !event.keystroke.modifiers.modified() {
                self.timeline.update(cx, Timeline::answer_delete);
            }
            return cx.stop_propagation();
        }
        if matches!(
            self.timeline.read(cx).dialog,
            Some(track_dialogs::Dialog::Automation(..))
        ) {
            match event.keystroke.key.as_str() {
                "enter"
                    if !widgets::is_held(event, cx) && !event.keystroke.modifiers.modified() =>
                {
                    self.timeline.update(cx, |t, cx| {
                        t.answer_automation(crate::settings::MoveAutomation::Always, cx);
                    })
                }
                "escape" => self.timeline.update(cx, Timeline::cancel),
                _ => {}
            }
            return cx.stop_propagation();
        }
        let is_taken = self.popup_key(event, window, cx)
            || (self.effects.panels).update(cx, |p, cx| p.menu_key(event, window, cx))
            || self.layout.inspector
                && (self.mixing.inspector).update(cx, |i, cx| i.menu_key(event, window, cx))
            || (self.timeline.read(cx).new_track_form().cloned())
                .is_some_and(|form| form.update(cx, |form, cx| form.menu_key(event, cx)))
            || event.keystroke.key == "escape" && self.close_together_help(cx)
            || self.panel_key(event, window, cx)
            || self.roll.focus_handle(cx).is_focused(window)
                && ((self.roll).update(cx, |roll, cx| roll.menu_key(event, window, cx))
                    || self.typing_key(event, window, cx));
        if is_taken {
            cx.stop_propagation();
        }
    }

    /// The keys of an open preset browser or Wave Synth page.
    fn panel_key(&self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut around = window.context_stack().into_iter();
        let is_typing = around.any(|it| it.contains("TextField"));
        let key = &event.keystroke;
        // Tab is the pedal of Musical Typing.
        let is_pedal = key.key == "tab"
            && !key.modifiers.modified()
            && !is_typing
            && (self.typing.as_ref()).is_some_and(|typing| typing.read(cx).is_visible());
        !is_pedal
            && (self.effects.panels).update(cx, |p, cx| p.page_key(event, is_typing, window, cx))
    }

    /// A command that comes while a menu is open is from the menu bar. As everywhere
    /// on the Mac, the menu closes. It would keep the keys from a dialog, too.
    pub fn close_menus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.audio_panel.update(cx, |p, cx| p.close_menu(cx));
        if !self.has_menu(cx) {
            return;
        }
        self.close_popup(window, cx);
        (self.effects.panels).update(cx, |p, cx| p.close_menus(window, cx));
        (self.mixing.inspector).update(cx, |i, cx| i.close_menu(window, cx));
        if let Some(form) = self.timeline.read(cx).new_track_form().cloned() {
            form.update(cx, |form, cx| form.close_menu(cx));
        }
    }

    /// Musical typing comes before the key commands, as in Logic.
    fn typing_key(
        &mut self,
        event: &impl gpui::KeyEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(typing) = &self.typing else {
            return false;
        };
        typing.update(cx, |typing, cx| typing.key(event, window, cx))
    }

    // ---- drawing -----------------------------------------------------------

    pub fn after_the_next_frame(
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        // This comes before the next frame is drawn, and what it asks for after that.
        cx.on_next_frame(window, move |_, window, cx| {
            cx.on_next_frame(window, then);
            cx.notify();
        });
    }

    fn render_lower(&mut self, lower: Lower, room: Pixels, cx: &mut Context<Self>) -> Div {
        let mut height = self.layout.lower_height(lower, room);
        // Only grow the default mixer. A musician who moved the splitter
        // keeps that size and can scroll the rack above the faders.
        if lower == Lower::Mixer && height == Layout::default().lower_height(lower, room) {
            let wanted = px(self.mixing.mixer.read(cx).preferred_height());
            if wanted > height {
                let mut layout = self.layout.clone();
                layout.set_lower_height(lower, wanted, room);
                height = layout.lower_height(lower, room);
            }
        }
        let edge = div()
            .id("splitter")
            .debug_selector(|| "splitter".into())
            .absolute()
            .top(px(-3.0))
            .left_0()
            .right_0()
            .h(px(7.0))
            .cursor_row_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.splitter = Some(event.position.y + height);
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        let full = StyleRefinement::default().size_full();
        let is_audio = self.edits_audio(cx);
        div()
            .relative()
            .flex_none()
            .h(height)
            .border_t_1()
            .border_color(theme::border())
            .map(|part| match lower {
                Lower::Editor => {
                    let part = part.debug_selector(|| "region-editor".into());
                    match is_audio {
                        true => part.child(self.audio.clone().cached(full)),
                        false => part.child(self.roll.clone().cached(full)),
                    }
                }
                Lower::Mixer => part
                    .track_focus(&self.mixer_focus)
                    .focus(|s| s.border_color(theme::focus()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            // A double click may already have focused a text field.
                            if this.timeline.read(cx).focus.is_focused(window)
                                || this.focus.is_focused(window)
                                || this.audio_panel.focus_handle(cx).is_focused(window)
                            {
                                this.mixer_focus.focus(window, cx);
                                cx.notify();
                            }
                        }),
                    )
                    .child(self.mixing.mixer.clone().cached(full)),
            })
            .child(widgets::findable(edge, "splitter", ""))
    }

    fn drag_splitter(&mut self, y: Option<Pixels>, room: Pixels, cx: &mut Context<Self>) {
        let (Some(from), Some(lower)) = (self.splitter, self.layout.lower) else {
            return;
        };
        match y {
            Some(y) => self.layout.set_lower_height(lower, from - y, room),
            None => self.splitter = None,
        }
        cx.notify();
    }

    /// `prefix` tells the one in the banner from those in the list.
    pub(crate) fn offer_button(
        &self,
        prefix: &str,
        offer: Offer,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = match offer {
            Offer::MonitorAnyway => "monitor-anyway",
            Offer::Unfreeze(_) => "unfreeze",
            Offer::FreezeAgain => "freeze-again",
            Offer::RestoreAlternative(_) => "restore-alternative",
        };
        let label = self.document.read(cx).offer_label(&offer);
        widgets::button(format!("{prefix}{id}"), label)
            .flex_none()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.document.update(cx, |w, cx| w.accept(&offer, cx));
            }))
    }

    /// Lies over the first track, below the global tracks and between the panels. Nothing moves for
    /// it.
    fn render_banner(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let w = self.document.read(cx);
        let progress = if w.saving_as {
            Some(t!("Copying project…"))
        } else if w.templates_writing != 0 {
            Some(t!("Saving template…"))
        } else {
            None
        };
        let globals = self.timeline.read(cx).globals.height();
        let top = BANNER_TOP + globals;
        let top = match self.shows_bubble() {
            true => top.max(BELOW_TITLE_ROW + together_popup::BELOW_BUBBLE),
            false => top,
        };
        let left = match self.layout.inspector {
            true => INSPECTOR_WIDTH + 1.0,
            false => 0.0,
        };
        let right = self.layout.side.map_or(0.0, Side::width);
        let banner = div()
            .max_w(px(620.0))
            .min_w_0()
            .flex()
            .items_start()
            .gap_2()
            .pl_3()
            .pr_1()
            .py_1()
            .floating();
        let banner = if let Some(progress) = progress {
            banner
                .pr_3()
                .child(widgets::text("save-progress", progress).py(px(2.0)))
        } else {
            let notice = w.notices.banner()?;
            let offer = notice.offer.clone().filter(|offer| w.is_open(offer));
            banner
                .debug_selector(|| "notice".into())
                .occlude()
                .when(notice.is_problem, |d| d.border_color(theme::alarm()))
                .child(widgets::text("notice-text", notice.with_breaks()).py(px(2.0)))
                .children(offer.map(|offer| self.offer_button("", offer, cx)))
                .child(
                    widgets::close("dismiss-notice").on_click(cx.listener(|this, _, _, cx| {
                        this.document.update(cx, Workspace::dismiss_notice);
                    })),
                )
        };
        Some(
            div()
                .absolute()
                .top(px(top))
                .left(px(left))
                .right(px(right))
                .px_4()
                .flex()
                .justify_center()
                .child(banner),
        )
    }
}

/// Looked up here and not where it is drawn, which is in every frame.
fn output_problem(session: &Session) -> Option<SharedString> {
    (session.output_problem()).map(|problem| words::say(problem).into())
}

/// Puts back what the window had when the project was closed.
fn restore(w: &mut Workspace, saved: &SavedWindow, cx: &mut Context<Workspace>) {
    let session = w.session_mut();
    session.stack_view = saved.stacks.clone();
    if saved.cycle.is_some() {
        session.set_cycle(saved.cycle, saved.cycle_is_on);
    }
    let _ = session.set_punch(saved.punch, saved.punch_is_on);
    session.set_metronome(saved.metronome);
    session.set_master_volume(saved.master_db);
    // Unlike `Session::seek`, it does not move the others.
    let playhead = saved.playhead_in(session.project());
    let _ = session.local_transport(Audition::Seek(playhead));
    if let Some(track) = saved.track {
        w.select(Some(TrackId::from_raw(track)), Vec::new(), cx);
    }
}

/// `detail` says what becomes of a copy without the files of the others.
fn ask_to_wait(
    files: usize,
    detail: &str,
    window: &mut Window,
    cx: &mut App,
) -> Task<Option<usize>> {
    let question = t!(
        files,
        "A file of the others is still on its way."
            | "{n} files of the others are still on their way."
    );
    let buttons = &[n!("Wait"), n!("Save Anyway"), n!("Cancel")];
    file_dialogs::ask(&question, Some(detail), buttons, window, cx)
}

fn ask_to_connect(
    document: &Entity<Workspace>,
    window: &mut Window,
    cx: &mut Context<ProjectWindow>,
) {
    let Some(server) = document.read(cx).session().pending_connection() else {
        return;
    };
    let answer = file_dialogs::ask(
        &t!("This project connects to {server}. Connect?", server),
        Some(t!(
            "Connecting shares this project's edits and media files. Moss remembers your choice for this project and server."
        )),
        &[n!("Stay Offline"), n!("Connect")],
        window,
        cx,
    );
    let document = document.downgrade();
    cx.spawn(async move |_, cx| {
        let Some(choice) = answer.await else { return };
        let _ = document.update(cx, |w, cx| {
            if !w.is_closed() && w.session().pending_connection().as_ref() == Some(&server) {
                w.bridge(cx, |session, _| {
                    session
                        .answer_connection(choice == 1)
                        .map_err(|e| e.to_string())
                });
            }
        });
    })
    .detach();
}

/// Asks about recordings that a crash has interrupted.
fn offer_recordings(
    document: &Entity<Workspace>,
    window: &Window,
    cx: &mut Context<ProjectWindow>,
) {
    let session = document.read(cx).session();
    if session.interrupted_recordings().is_empty() {
        return;
    }
    let answers = projects::offer_recordings(session, window, cx);
    let document = document.downgrade();
    cx.spawn(async move |_, cx| {
        for answer in answers.await {
            let _ = document.update(cx, |w, cx| {
                if !w.is_closed() {
                    w.bridge(cx, |session, _| answer.apply(session));
                }
            });
        }
    })
    .detach();
}

fn midi_path(path: &Path) -> PathBuf {
    with_extension(path, "mid", &["midi"])
}

pub(crate) fn is_midi(path: &Path) -> bool {
    path.extension().is_some_and(|ext| {
        ["mid", "midi", "kar", "smf"]
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e))
    })
}

#[cfg(test)]
#[derive(Clone)]
pub(crate) struct MidiFileGate(std::sync::Arc<std::sync::Mutex<FileStage>>);

#[cfg(test)]
enum FileStage {
    Waiting,
    Blocked(std::task::Waker),
    Released,
}

#[cfg(test)]
impl gpui::Global for MidiFileGate {}

#[cfg(test)]
impl MidiFileGate {
    pub(crate) fn install(cx: &mut gpui::VisualTestContext) -> Self {
        let gate = Self(std::sync::Arc::new(std::sync::Mutex::new(
            FileStage::Waiting,
        )));
        cx.update(|_, cx| cx.set_global(gate.clone()));
        gate
    }

    async fn wait(self) {
        // GPUI's test executor must be able to park while the file stage waits.
        std::future::poll_fn(|cx| {
            let mut stage = self.0.lock().unwrap();
            if matches!(*stage, FileStage::Released) {
                return std::task::Poll::Ready(());
            }
            *stage = FileStage::Blocked(cx.waker().clone());
            std::task::Poll::Pending
        })
        .await;
    }

    pub(crate) fn assert_blocked(&self) {
        assert!(matches!(*self.0.lock().unwrap(), FileStage::Blocked(_)));
    }

    pub(crate) fn release(self) {
        let stage = std::mem::replace(&mut *self.0.lock().unwrap(), FileStage::Released);
        let FileStage::Blocked(waker) = stage else {
            panic!("the MIDI file stage must be waiting");
        };
        waker.wake();
    }
}

impl Render for ProjectWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.document.read(cx).is_closed() {
            return div().size_full().bg(theme::window());
        }
        let has_popup = self.open_popup.is_some();
        (self.effects.panels).update(cx, |panels, _| panels.has_popup = has_popup);
        if self.is_playing(cx) || self.timeline.read(cx).bench.is_some() {
            cx.on_next_frame(window, Self::next_frame);
        }
        if self.timeline.read(cx).dialog.is_none() {
            self.audio_panel
                .update(cx, |panel, cx| panel.remember_focus(window, cx));
        }
        let room = window.viewport_size().height - px(BARS_HEIGHT);
        let full = StyleRefinement::default().size_full();
        let tracks = div()
            .id("tracks")
            .flex_1()
            .min_h_0()
            .on_drag_move(cx.listener(
                |this, event: &gpui::DragMoveEvent<ExternalPaths>, window, cx| {
                    // After a key press GPUI treats nothing as hovered until the
                    // mouse moves, and a file drag does not count as that. The
                    // drop would be ignored.
                    if window.last_input_was_keyboard() {
                        let mut moved = event.event.clone();
                        window.defer(cx, |window, cx| {
                            // A file drag has none of its own.
                            moved.modifiers = window.modifiers();
                            window.dispatch_event(gpui::PlatformInput::MouseMove(moved), cx);
                        });
                    }
                    let paths = event.drag(cx).clone();
                    this.timeline
                        .update(cx, |t, cx| t.drag_files(&paths, event.event.position, cx));
                },
            ))
            .on_drag_move(cx.listener(
                |this, event: &gpui::DragMoveEvent<files::MovingFile>, _, cx| {
                    let file = event.drag(cx).clone();
                    let position = event.event.position;
                    this.timeline.update(cx, |t, cx| {
                        let is_target = t.sample_target(position, cx).is_some();
                        match is_target || t.accepts_file(position, cx) {
                            true => t.drag_audio(&file, position, cx),
                            false => t.clear_files(cx),
                        }
                    });
                },
            ))
            .on_drop(cx.listener(Self::drop_audio))
            .on_drop(cx.listener(|this, files: &ExternalPaths, window, cx| {
                this.dropped(files, window, cx);
            }))
            .child(self.timeline.clone());
        let middle = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(self.render_tracks_bar(window, cx))
            .child(tracks)
            .when_some(self.layout.lower, |middle, lower| {
                middle.child(self.render_lower(lower, room, cx))
            });
        let inspector = self.layout.inspector.then(|| {
            div()
                .flex_none()
                .w(px(INSPECTOR_WIDTH + 1.0))
                .h_full()
                .border_r_1()
                .border_color(theme::border())
                .child(self.mixing.inspector.clone().cached(full))
        });
        let side = (self.layout.side).map(|side| self.render_side(side, cx));
        let typing = (self.typing.clone()).filter(|typing| typing.read(cx).is_visible());
        // These may close what has no place any more.
        self.check_together_popup(cx);
        let control_bar = self.render_control_bar(window, cx);
        let title_row = self.render_title_row(window, cx);
        self.show_waiting_cards(window, cx);
        let keeps_keys = self.timeline.read(cx).dialog.is_some() || self.has_menu(cx);
        let is_empty_song = self.timeline.read(cx).first.is_some();
        let shell = cx.weak_entity();
        let root = div()
            .key_context(match keeps_keys {
                true => "Daw TextField",
                false if is_empty_song => "Daw FirstTrack",
                false if self.effects.panels.read(cx).takes_keys(cx) => {
                    "Daw PresetBrowser PanelKeys"
                }
                false if self.effects.panels.read(cx).has_preset_browser(cx) => "Daw PresetBrowser",
                false => "Daw",
            })
            .track_focus(&self.focus)
            // They change where files land, and the tool under the pointer.
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                (this.timeline).update(cx, |t, cx| t.keys_changed(event.modifiers, cx));
                this.roll.update(cx, |_, cx| cx.notify());
                this.audio.update(cx, |_, cx| cx.notify());
            }))
            .on_key_down(cx.listener(Self::key_down));
        #[cfg(not(target_os = "macos"))]
        let root = {
            let shell = cx.weak_entity();
            let opened = move |cx: &mut App| {
                let _ = shell.update(cx, Self::release_notes);
            };
            let root = root.on_action(cx.listener(|this, _: &commands::OpenContextMenu, w, cx| {
                this.selection_menu(w, cx);
            }));
            crate::app_menu::with_strip(root, opened, window, cx)
        };
        // The menu row sees each key before Musical Typing or a text field can keep it.
        let root = root
            .capture_key_down(cx.listener(Self::capture_key))
            .capture_key_up(cx.listener(|this, event: &KeyUpEvent, window, cx| {
                this.typing_key(event, window, cx);
            }));
        let root = self
            .with_actions(root, window, cx)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::window())
            .font(widgets::font())
            .text_color(theme::text())
            .text_size(px(13.0))
            .child(self.watch_buttons())
            .child(title_row)
            .child(control_bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .children(inspector)
                    .child(middle)
                    .children(side),
            )
            .children(typing)
            .when(
                self.number_drag.is_some() || self.splitter.is_some(),
                |root| {
                    root.child(widgets::pointer_tracker(move |position, _, cx| {
                        let y = position.map(|position| position.y);
                        // The window may be closing.
                        let _ = shell.update(cx, |shell, cx| {
                            shell.drag_number(y, cx);
                            shell.drag_splitter(y, room, cx);
                        });
                    }))
                },
            )
            .child(self.effects.panels.clone())
            .children(self.render_banner(cx))
            .children(self.render_menu(window, cx))
            .children(
                self.timeline
                    .update(cx, |t, cx| t.render_dialog(window, cx)),
            )
            .children(self.render_dialog(cx))
            .children(self.bounce_dialog.clone())
            .children(self.share_dialog.clone())
            .children(self.render_handle(cx));
        widgets::below_questions(root)
    }
}

#[cfg(test)]
mod midi_tests {
    use super::*;
    use crate::presenters::{devices::SessionDevices, support};
    use gpui::{Modifiers, TestAppContext, VisualTestContext, point, size};
    use moss_project_model::{ChangeId, ControlKind, NewControl, PluginKey, TICKS_PER_WHOLE};
    use std::rc::Rc;

    const MIDI: &[u8] =
        b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk\0\0\0\x0c\0\x90\x3c\x60\x60\x80\x3c\0\0\xff\x2f\0";

    fn midi_window<'a>(
        rig: &support::Rig,
        session: Session,
        cx: &'a mut TestAppContext,
    ) -> (
        Entity<Workspace>,
        Entity<ProjectWindow>,
        &'a mut VisualTestContext,
    ) {
        let document = cx.new(|_| Workspace::new(session));
        let library = cx.update(|cx| {
            commands::bind_keys(cx);
            commands::listen(cx);
            let devices = SessionDevices::new(rig.profile.clone(), rig.keyboards.clone());
            devices.attach(&document);
            crate::settings_window::install(rig.folder().into(), Rc::new(devices), cx);
            Library::new(Rc::default(), cx)
        });
        let (shell, cx) = cx.add_window_view(|window, cx| {
            ProjectWindow::new(document.clone(), &library, None, None, window, cx)
        });
        cx.simulate_resize(size(px(1440.0), px(860.0)));
        cx.run_until_parked();
        (document, shell, cx)
    }

    fn picker_import(path: PathBuf, cx: &mut VisualTestContext) -> MidiFileGate {
        let gate = MidiFileGate::install(cx);
        cx.dispatch_action(commands::ImportMidi);
        cx.simulate_path_prompt_response(|_| Some(vec![path]));
        cx.run_until_parked();
        gate.assert_blocked();
        gate
    }

    fn play_and_stop(document: &Entity<Workspace>, cx: &mut VisualTestContext) {
        for playing in [true, false] {
            cx.simulate_keystrokes("space");
            assert_eq!(
                cx.read(|cx| document.read(cx).session().transport().playing),
                playing
            );
        }
    }

    #[gpui::test]
    fn the_transport_works_while_the_midi_picker_reads_a_file(cx: &mut TestAppContext) {
        let rig = support::Rig::without_project("midi-picker");
        let path = rig.folder().join("Keys");
        std::fs::write(&path, MIDI).unwrap();
        let mut session = Session::create(&rig.song(), rig.setup()).unwrap();
        session
            .edit(|e| e.add_track(TrackKind::Audio, "Audio", None))
            .unwrap();
        let (document, _, cx) = midi_window(&rig, session, cx);
        document.update(cx, |w, _| w.session_mut().seek(TICKS_PER_WHOLE + 1234));

        let gate = picker_import(path.clone(), cx);
        play_and_stop(&document, cx);
        assert_eq!(cx.read(|cx| document.read(cx).project().clips().len()), 0);
        document.update(cx, |w, _| w.session_mut().seek(0));
        let mut song = midi_file::parse(MIDI).unwrap();
        song.tracks[0].notes[0].key = 61;
        midi_file::write(&path, &song).unwrap();
        gate.release();
        cx.run_until_parked();
        cx.read(|cx| {
            let w = document.read(cx);
            let clip = w.selected_regions().next().unwrap();
            assert_eq!(w.project().clips().len(), 1);
            assert_eq!(clip.start, TICKS_PER_WHOLE);
            assert_eq!(w.project().notes(clip.source)[0].key, 61);
        });
        document.update(cx, |w, _| w.close().unwrap());
    }

    #[gpui::test]
    fn changing_alternatives_leaves_a_pending_midi_import_in_neither(cx: &mut TestAppContext) {
        let rig = support::Rig::without_project("midi-alternative");
        let path = rig.folder().join("Keys.mid");
        std::fs::write(&path, MIDI).unwrap();
        let mut session = Session::create(&rig.song(), rig.setup()).unwrap();
        session
            .edit(|e| e.add_track(TrackKind::Audio, "Audio", None))
            .unwrap();
        let other = session.new_alternative("Other").unwrap();
        let (document, _, cx) = midi_window(&rig, session, cx);

        let gate = picker_import(path, cx);
        assert_eq!(cx.read(|cx| document.read(cx).project().clips().len()), 0);
        cx.dispatch_action(commands::OpenAlternative { id: ChangeId::MAIN });
        cx.run_until_parked();
        let alternative = |cx: &App| document.read(cx).session().editor().alternative();
        assert_eq!(cx.read(alternative), ChangeId::MAIN);
        gate.release();
        cx.run_until_parked();
        assert_eq!(cx.read(|cx| document.read(cx).project().clips().len()), 0);
        cx.dispatch_action(commands::OpenAlternative { id: other });
        cx.run_until_parked();
        assert_eq!(cx.read(alternative), other);
        assert_eq!(cx.read(|cx| document.read(cx).project().clips().len()), 0);
        document.update(cx, |w, _| w.close().unwrap());
    }

    #[gpui::test]
    fn saving_a_copy_does_not_bring_along_a_pending_midi_import(cx: &mut TestAppContext) {
        let rig = support::Rig::without_project("midi-copy");
        let path = rig.folder().join("Keys.mid");
        std::fs::write(&path, MIDI).unwrap();
        let mut session = Session::create(&rig.song(), rig.setup()).unwrap();
        session
            .edit(|e| e.add_track(TrackKind::Audio, "Audio", None))
            .unwrap();
        let (document, _, cx) = midi_window(&rig, session, cx);

        let gate = picker_import(path, cx);
        assert_eq!(cx.read(|cx| document.read(cx).project().clips().len()), 0);
        let copy = rig.folder().join("Copy.moss");
        document.update(cx, |w, cx| {
            w.change(cx, |s| s.save_as_confirmed(&copy, false)).unwrap();
        });
        gate.release();
        cx.run_until_parked();
        assert_eq!(cx.read(|cx| document.read(cx).project().clips().len()), 0);
        document.update(cx, |w, _| w.close().unwrap());
    }

    #[gpui::test]
    fn the_transport_works_until_a_complete_midi_export_replaces_the_file(cx: &mut TestAppContext) {
        let rig = support::Rig::without_project("midi-export");
        let path = rig.folder().join("Keys.mid");
        std::fs::write(&path, MIDI).unwrap();
        let mut session = Session::create(&rig.song(), rig.setup()).unwrap();
        let clip = session.import_midi_file(&path, 0).unwrap()[0];
        let region = session.project().clip(clip).unwrap();
        let (track, source) = (region.track, region.source);
        let note = session.project().notes(source)[0].id;
        session
            .edit(|e| {
                e.add_controls(
                    source,
                    &[NewControl::new(
                        0,
                        ControlKind::Parameter {
                            plugin: PluginKey::Vst3([1; 16]),
                            nth: 0,
                            parameter: 1,
                        },
                        1.0,
                    )],
                )
            })
            .unwrap();
        let expected = rig.folder().join("Expected.mid");
        session.export_midi_file(&[clip], &expected).unwrap();
        let (document, shell, cx) = midi_window(&rig, session, cx);
        document.update(cx, |w, cx| w.select(Some(track), vec![clip], cx));
        cx.run_until_parked();

        let gate = MidiFileGate::install(cx);
        cx.dispatch_action(commands::ExportMidi);
        document.update(cx, |w, cx| w.select(Some(track), Vec::new(), cx));
        cx.simulate_new_path_selection(|_| Some(path.clone()));
        cx.run_until_parked();
        gate.assert_blocked();
        play_and_stop(&document, cx);
        assert_eq!(std::fs::read(&path).unwrap(), MIDI);
        document.update(cx, |w, cx| {
            assert!(
                w.notices
                    .newest_first()
                    .all(|n| !n.text.contains("parameter automation"))
            );
            w.edit(cx, |e| e.move_notes(source, &[note], 0, 1)).unwrap();
        });
        gate.release();
        cx.run_until_parked();
        assert_eq!(
            std::fs::read(path).unwrap(),
            std::fs::read(expected).unwrap()
        );
        cx.update(|window, cx| shell.update(cx, |s, cx| s.tick(window, cx)));
        cx.read(|cx| {
            let w = document.read(cx);
            let notice = w.notices.banner().unwrap();
            assert!(!notice.is_problem);
            assert!(notice.text.contains("parameter automation"));
        });
        document.update(cx, |w, _| w.close().unwrap());
    }

    #[gpui::test]
    fn adding_the_midi_suffix_does_not_replace_a_file_that_appears_while_waiting(
        cx: &mut TestAppContext,
    ) {
        let rig = support::Rig::without_project("midi-suffix");
        let input = rig.folder().join("Input.mid");
        std::fs::write(&input, MIDI).unwrap();
        let mut session = Session::create(&rig.song(), rig.setup()).unwrap();
        let clip = session.import_midi_file(&input, 0).unwrap()[0];
        let track = session.project().clip(clip).unwrap().track;
        let (document, _, cx) = midi_window(&rig, session, cx);
        document.update(cx, |w, cx| w.select(Some(track), vec![clip], cx));
        cx.run_until_parked();

        let gate = MidiFileGate::install(cx);
        cx.dispatch_action(commands::ExportMidi);
        let chosen = rig.folder().join("Keys");
        let path = midi_path(&chosen);
        cx.simulate_new_path_selection(|_| Some(chosen));
        cx.run_until_parked();
        gate.assert_blocked();
        assert!(!path.exists());
        std::fs::write(&path, MIDI).unwrap();
        gate.release();
        cx.run_until_parked();
        assert_eq!(std::fs::read(path).unwrap(), MIDI);
        cx.read(|cx| {
            let w = document.read(cx);
            let notice = w.notices.banner().unwrap();
            assert!(notice.is_problem);
            assert!(notice.text.contains("Choose its full name to replace it"));
        });
        document.update(cx, |w, _| w.close().unwrap());
    }

    #[cfg(unix)]
    #[gpui::test]
    fn a_midi_export_warns_before_replacing_a_link_with_a_missing_target(cx: &mut TestAppContext) {
        let rig = support::Rig::without_project("midi-dangling-link");
        let input = rig.folder().join("Input.mid");
        std::fs::write(&input, MIDI).unwrap();
        let mut session = Session::create(&rig.song(), rig.setup()).unwrap();
        let clip = session.import_midi_file(&input, 0).unwrap()[0];
        let track = session.project().clip(clip).unwrap().track;
        let (document, _, cx) = midi_window(&rig, session, cx);
        document.update(cx, |w, cx| w.select(Some(track), vec![clip], cx));
        cx.run_until_parked();

        let chosen = rig.folder().join("Away");
        let link = rig.folder().join("Away.mid");
        let target = rig.folder().join("Missing.mid");
        assert!(crate::links::symlink(&target, &link));

        cx.dispatch_action(commands::ExportMidi);
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(|_| Some(chosen));
        cx.run_until_parked();
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();

        assert!(cx.debug_bounds("notice-text").is_some());
        cx.read(|cx| {
            let notice = document.read(cx).notices.banner().unwrap();
            assert!(notice.is_problem);
            assert_eq!(
                &*notice.text,
                "That MIDI file already exists. Choose its full name to replace it."
            );
        });
        assert_eq!(std::fs::read_link(link).unwrap(), target);
        assert!(!target.exists());
        document.update(cx, |w, _| w.close().unwrap());
    }

    #[gpui::test]
    fn a_midi_save_panel_does_not_export_from_a_copy_of_the_song(cx: &mut TestAppContext) {
        let rig = support::Rig::without_project("midi-export-copy");
        let input = rig.folder().join("Input.mid");
        std::fs::write(&input, MIDI).unwrap();
        let mut session = Session::create(&rig.song(), rig.setup()).unwrap();
        let clip = session.import_midi_file(&input, 0).unwrap()[0];
        let track = session.project().clip(clip).unwrap().track;
        let (document, _, cx) = midi_window(&rig, session, cx);
        document.update(cx, |w, cx| w.select(Some(track), vec![clip], cx));
        cx.run_until_parked();

        cx.dispatch_action(commands::ExportMidi);
        let copy = rig.folder().join("Copy.moss");
        document.update(cx, |w, cx| {
            w.change(cx, |s| s.save_as_confirmed(&copy, false)).unwrap();
            assert_eq!(w.session().editor().alternative(), ChangeId::MAIN);
        });
        let path = rig.folder().join("Keys.mid");
        cx.simulate_new_path_selection(|_| Some(path.clone()));
        cx.run_until_parked();
        assert!(!path.exists());
        cx.read(|cx| {
            let w = document.read(cx);
            let notice = w.notices.banner().unwrap();
            assert!(notice.is_problem);
            assert!(notice.text.contains("Export the MIDI file again"));
        });
        document.update(cx, |w, _| w.close().unwrap());
    }

    #[test]
    fn midi_export_keeps_the_full_name_and_accepts_both_suffixes() {
        for (name, expected) in [
            ("Song 1.2", "Song 1.2.mid"),
            ("Song.MiD", "Song.MiD"),
            ("Song.MIDI", "Song.MIDI"),
            ("Song", "Song.mid"),
        ] {
            assert_eq!(midi_path(Path::new(name)), Path::new(expected));
        }
    }

    #[gpui::test]
    fn share_opens_the_settings_if_there_is_no_server(cx: &mut TestAppContext) {
        use crate::settings_window::SettingsWindow;
        let rig = support::Rig::without_project("share");
        let session = Session::create(&rig.song(), rig.setup()).unwrap();
        let document = cx.new(|_| Workspace::new(session));
        let library = cx.update(|cx| {
            commands::bind_keys(cx);
            let devices = SessionDevices::new(rig.profile.clone(), rig.keyboards.clone());
            devices.attach(&document);
            crate::settings_window::install(rig.folder().into(), Rc::new(devices), cx);
            Library::new(Rc::default(), cx)
        });
        let (shell, cx) = cx.add_window_view(|window, cx| {
            ProjectWindow::new(document.clone(), &library, None, None, window, cx)
        });
        let settings = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|_, cx| (cx.windows().iter()).find_map(|w| w.downcast::<SettingsWindow>()))
        };
        let open = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| shell.update(cx, |s, cx| s.open_share(window, cx)));
        };
        let close = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                shell.update(cx, |s, cx| s.share_event(&ShareEvent::Close, window, cx))
            });
        };
        assert!(settings(cx).is_none());
        open(cx);
        let window = settings(cx).unwrap();
        // The dialog is still there for what comes after.
        assert!(cx.read(|cx| shell.read(cx).share_dialog.is_some()));
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.update(|window, cx| {
            shell.update(cx, |s, cx| {
                s.share_event(&ShareEvent::ChooseServer, window, cx)
            })
        });
        let window = settings(cx).unwrap();
        assert!(cx.read(|cx| shell.read(cx).share_dialog.is_some()));
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        close(cx);

        rig.profile.set_server("relay.moss.test:8443", "").unwrap();
        open(cx);
        assert!(settings(cx).is_none());
    }

    #[gpui::test]
    fn who_has_closed_the_share_dialog_learns_that_the_project_has_not_moved(
        cx: &mut TestAppContext,
    ) {
        let rig = support::Rig::without_project("not-moved");
        let mut session = Session::create(&rig.song(), rig.setup()).unwrap();
        session.share().unwrap();
        // Nobody listens there.
        rig.profile.set_server("localhost:1", "").unwrap();
        session.move_to_server(false, 0).unwrap();
        let document = cx.new(|_| Workspace::new(session));
        let library = cx.update(|cx| Library::new(Rc::default(), cx));
        let (shell, cx) = cx.add_window_view(|window, cx| {
            ProjectWindow::new(document.clone(), &library, None, None, window, cx)
        });
        for is_open in [true, false] {
            cx.update(|window, cx| shell.update(cx, |s, cx| s.open_share(window, cx)));
            if !is_open {
                document.update(cx, |w, _| w.session_mut().move_to_server(false, 0).unwrap());
                cx.update(|window, cx| {
                    shell.update(cx, |s, cx| s.share_event(&ShareEvent::Close, window, cx))
                });
            }
            let start = Instant::now();
            loop {
                assert!(start.elapsed() < Duration::from_secs(60));
                let changed = document.update(cx, |w, cx| w.tick(cx));
                shell.update(cx, |shell, cx| shell.tell_views(&changed, cx));
                let (reason, banner) = cx.read(|cx| {
                    let w = document.read(cx);
                    let reason = w.session().sharing().not_moved.clone();
                    (reason, w.notices.banner().map(|notice| notice.text.clone()))
                });
                if is_open && let Some(reason) = reason {
                    assert!(reason.contains("localhost:1"), "{reason}");
                    assert_eq!(banner, None, "the dialog says it");
                    break;
                }
                if let Some(text) = banner {
                    let still = concat!("still shared on this ", moss_project_session::computer!());
                    assert!(text.contains(still), "{text}");
                    assert!(text.contains("localhost:1"), "{text}");
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    #[gpui::test]
    fn midi_drop_and_export_availability(cx: &mut TestAppContext) {
        let rig = support::Rig::without_project("drop");
        let mut session = Session::create(&rig.song(), rig.setup()).unwrap();
        let audio = session
            .edit(|e| e.add_track(TrackKind::Audio, "Audio", None))
            .unwrap();
        let (document, shell, cx) = midi_window(&rig, session, cx);
        let available = |window: &mut Window, cx: &mut App| {
            window.is_action_available(&commands::ExportMidi, cx)
        };
        assert!(!cx.update(available));
        let audio_commands = |window: &mut Window, cx: &mut App| {
            [
                window.is_action_available(&commands::ExportTrack, cx),
                window.is_action_available(&commands::ExportAllTracks, cx),
                window.is_action_available(&commands::ExportRegions, cx),
                window.is_action_available(&commands::BounceTrack, cx),
                window.is_action_available(&commands::BounceRegions, cx),
            ]
        };
        assert_eq!(cx.update(audio_commands), [false; 5]);
        let paths = ["one.MID", "audio.wav", "two.kar"].map(|name| rig.folder().join(name));
        std::fs::write(&paths[0], MIDI).unwrap();
        moss_media_files::write_wav(
            &paths[1],
            &[0.0; 4800],
            48_000.0,
            1,
            moss_media_files::Format::Float32,
        )
        .unwrap();
        std::fs::write(&paths[2], MIDI).unwrap();
        let files = ExternalPaths(paths.into_iter().collect());
        let drop_tick = TICKS_PER_WHOLE * 3 / 4;
        let at = cx.read(|cx| {
            let timeline = shell.read(cx).timeline.read(cx);
            timeline.areas.lanes.origin
                + point(px(timeline.viewport.x_of(drop_tick as f64)), px(40.0))
        });
        cx.simulate_mouse_move(at, None, Modifiers::default());
        cx.update(|window, cx| shell.update(cx, |s, cx| s.dropped(&files, window, cx)));
        cx.run_until_parked();
        assert!(cx.update(available));
        assert_eq!(cx.update(audio_commands), [true; 5]);
        for key in ["cmd-e", "cmd-shift-e", "ctrl-b", "ctrl-cmd-b"] {
            cx.simulate_keystrokes(&commands::pressed(key));
            cx.run_until_parked();
            assert!(cx.debug_bounds("audio-ok").is_some(), "{key}");
            assert_eq!(cx.update(audio_commands), [false; 5]);
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
            assert!(cx.debug_bounds("audio-ok").is_none());
        }
        cx.dispatch_action(commands::ExportRegions);
        cx.run_until_parked();
        assert!(cx.debug_bounds("audio-tail").is_some());
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|_, cx| {
            document.update(cx, |w, cx| {
                assert_eq!(w.selected_regions().count(), 2);
                for clip in w.selected_regions() {
                    assert_eq!(clip.kind, TrackKind::Instrument);
                    assert_eq!(clip.start, TICKS_PER_WHOLE);
                }
                let start = Instant::now();
                while w.project().clips_on(audio).next().is_none() {
                    assert!(start.elapsed() < Duration::from_secs(60));
                    std::thread::yield_now();
                    w.session_mut().tick();
                }
                assert_eq!(w.project().clips_on(audio).next().unwrap().start, drop_tick);
                w.select_track(audio, cx);
            })
        });
        cx.run_until_parked();
        assert!(!cx.update(available));

        // The MIDI panel must try even an extensionless file. Successful
        // imports post their omissions on the next tick, before the failure list.
        let paths = ["bad.mid", "melody", "missing.mid"].map(|name| rig.folder().join(name));
        std::fs::write(&paths[0], b"bad").unwrap();
        let mut song = midi_file::parse(MIDI).unwrap();
        song.tempos.push((0, 500_000));
        midi_file::write(&paths[1], &song).unwrap();
        cx.update(|_, cx| {
            document.update(cx, |w, _| w.session_mut().seek(TICKS_PER_WHOLE + 1234));
            shell.update(cx, |s, cx| {
                s.import(&paths, ImportFrom::Panel(file_dialogs::Wanted::Midi), cx)
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            shell.update(cx, |s, cx| s.tick(window, cx));
            let w = document.read(cx);
            assert_eq!(w.selected_regions().count(), 1);
            let clip = w.selected_regions().next().unwrap();
            assert_eq!(
                w.project().performance(clip.track).notes[0].start,
                TICKS_PER_WHOLE
            );
            let notice = w.notices.banner().unwrap();
            assert!(notice.is_problem);
            assert!(notice.text.contains("bad.mid") && notice.text.contains("damaged"));
            assert!(
                notice.text.contains("missing.mid") && notice.text.contains("Media file error")
            );
            let mut recent = w.notices.newest_first();
            recent.next();
            let omissions = &recent.next().unwrap().text;
            assert!(omissions.contains("melody") && omissions.contains("tempo events"));
        });
    }
}
