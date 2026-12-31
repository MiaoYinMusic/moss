//! File > Export and Bounce in Place share their rendering controls.

use gpui::{
    App, Context, DismissEvent, Div, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, Subscription, Window, div, prelude::*, px, uniform_list,
};
use moss_project_model::{ClipId, TrackId};
use moss_project_session::{
    BounceRange, BounceSource, Destination, ExportOptions, FilesPerBounce, Format, InPlaceOptions,
    NameTemplate, Normalize, RenderOptions, SessionError, SourceAction,
};
use moss_ui_kit::words::{self, Text};
use serde::{Deserialize, Serialize};
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::ProjectWindow;
use crate::project_window::workspace::{ProjectChanged, Workspace};
use crate::widgets::Floating;
use crate::widgets::text_field::{TextField, TextFieldEvent};
use crate::{commands, file_dialogs, widgets, widgets::theme};

/// The first template, and what its two buttons add.
const NAME: &str = "{name}";
const NUMBER: &str = "{number}";
const NAME_HEIGHT: f32 = 18.0;
/// How wide the labels are, with the space behind them.
const LABELS: f32 = 120.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Track,
    All,
    Regions,
    PlaceTrack,
    PlaceRegions,
    Normalize,
}

impl Action {
    fn title(self, tracks: usize) -> String {
        match self {
            Self::Track => t!(
                tracks,
                "Export Track as Audio File" | "Export {n} Tracks as Audio Files"
            ),
            Self::All => t!("Export All Tracks as Audio Files").into(),
            Self::Regions => t!("Export Regions as Audio Files").into(),
            Self::PlaceTrack => t!(
                tracks,
                "Bounce Track in Place" | "Bounce {n} Tracks in Place"
            ),
            Self::PlaceRegions => t!("Bounce Regions in Place").into(),
            Self::Normalize => t!("Normalize Region Gain").into(),
        }
    }

    fn in_place(self) -> bool {
        matches!(self, Self::PlaceTrack | Self::PlaceRegions)
    }
    /// Why this computer cannot do it, whatever somebody chooses.
    fn refusal(self) -> Option<String> {
        let refused = moss_project_session::NO_BOUNCE_IN_PLACE.filter(|_| self.in_place());
        refused.map(words::say)
    }
    /// Files outside the project, with names from a template.
    fn exports(self) -> bool {
        matches!(self, Self::Track | Self::All | Self::Regions)
    }
    fn regions(self) -> bool {
        matches!(self, Self::Regions | Self::PlaceRegions | Self::Normalize)
    }
}

/// Those of the selected tracks that make a file.
fn tracks_with_regions(w: &Workspace) -> Vec<TrackId> {
    let mut tracks = w.session().selected_tracks();
    tracks.retain(|&track| moss_project_session::has_regions(w.project(), track));
    tracks
}

impl ProjectWindow {
    pub(crate) fn audio_file_actions(&self, root: Div, cx: &Context<Self>) -> Div {
        let w = self.document.read(cx);
        let track = !tracks_with_regions(w).is_empty();
        let regions = w.selected_regions().next().is_some();
        let all = w.project().clips().next().is_some();
        root.when(track, |root| {
            root.on_action(cx.listener(|this, _: &commands::ExportTrack, window, cx| {
                this.audio_files(Action::Track, window, cx)
            }))
            .on_action(cx.listener(|this, _: &commands::BounceTrack, window, cx| {
                this.audio_files(Action::PlaceTrack, window, cx)
            }))
        })
        .when(
            w.selected_regions()
                .any(|c| c.kind == moss_project_model::TrackKind::Audio),
            |root| {
                root.on_action(
                    cx.listener(|this, _: &commands::NormalizeGain, window, cx| {
                        this.audio_files(Action::Normalize, window, cx)
                    }),
                )
            },
        )
        .when(regions, |root| {
            root.on_action(
                cx.listener(|this, _: &commands::ExportRegions, window, cx| {
                    this.audio_files(Action::Regions, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &commands::BounceRegions, window, cx| {
                    this.audio_files(Action::PlaceRegions, window, cx)
                }),
            )
        })
        .when(all, |root| {
            root.on_action(
                cx.listener(|this, _: &commands::ExportAllTracks, window, cx| {
                    this.audio_files(Action::All, window, cx)
                }),
            )
        })
    }

    fn audio_files(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menus(window, cx);
        let previous = window.focused(cx).unwrap_or_else(|| self.focus.clone());
        let dialog = cx.new(|cx| Dialog::new(self.document.clone(), action, window, cx));
        self.show_bounce(dialog, previous, window, cx);
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Choices {
    replace: bool,
    files: usize,
    source: usize,
    bypass: bool,
    tail: bool,
    extend: bool,
    faders: bool,
    normalize: usize,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            replace: false,
            files: 0,
            source: 1,
            bypass: false,
            tail: true,
            extend: true,
            faders: false,
            normalize: 0,
        }
    }
}

impl Choices {
    fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| postcard::from_bytes(&bytes).ok())
            .unwrap_or_default()
    }

    fn save(&self, path: &Path) -> std::io::Result<()> {
        let bytes = postcard::to_allocvec(self).map_err(std::io::Error::other)?;
        let new = path.with_extension("new");
        std::fs::write(&new, bytes)?;
        std::fs::rename(new, path)
    }
}

struct Dialog {
    document: Entity<Workspace>,
    focus: FocusHandle,
    action: Action,
    tracks: Vec<TrackId>,
    regions: Vec<ClipId>,
    /// Of the new regions, or the template for the names of files, or the level of Normalize.
    name: Entity<TextField>,
    proposed: String,
    /// What the files will be called if no name is taken, or why there can be none.
    names: Result<Vec<String>, String>,
    /// The folder that was chosen, but its names are others. The next click writes these.
    chosen: Option<(PathBuf, Vec<String>)>,
    choosing_folder: bool,
    choices: Choices,
    process: usize,
    method: usize,
    cycle: bool,
    float: bool,
    /// Not among the choices, as only those are remembered for Bounce in Place.
    tempo: bool,
    problem: Option<String>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<DismissEvent> for Dialog {}

impl Dialog {
    fn new(
        document: Entity<Workspace>,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let w = document.read(cx);
        let tracks = tracks_with_regions(w);
        let regions = if action == Action::Normalize {
            w.selected_regions()
                .filter(|c| c.kind == moss_project_model::TrackKind::Audio)
                .map(|c| c.id)
                .collect()
        } else {
            w.selection().regions.clone()
        };
        let base = if action.regions() {
            w.selected_regions().next().and_then(|c| {
                if c.name.trim().is_empty() {
                    w.project().track(c.track).map(|t| t.name.as_str())
                } else {
                    Some(c.name.as_str())
                }
            })
        } else {
            tracks
                .first()
                .and_then(|&t| w.project().track(t))
                .map(|t| t.name.as_str())
        };
        let proposed = format!(
            "{}_bip",
            base.filter(|s| !s.trim().is_empty()).unwrap_or("Audio")
        );
        let choices = if action.in_place() {
            Choices::load(&w.session().bounce_settings_path())
        } else {
            Choices {
                tail: false,
                ..Default::default()
            }
        };
        let value = match action {
            Action::Normalize => "-1".to_owned(),
            _ if action.exports() => NAME.to_owned(),
            _ => proposed.clone(),
        };
        let name = cx.new(|cx| TextField::with_value(value, cx));
        let focus = cx.focus_handle();
        if action.in_place() || action == Action::Normalize {
            name.focus_handle(cx).focus(window, cx);
        } else {
            focus.focus(window, cx);
        }
        let typed = cx.subscribe(&name, |this, _, event, cx| match event {
            TextFieldEvent::Cancelled => this.cancel_with_escape(cx),
            TextFieldEvent::Confirmed => this.submit(cx),
            TextFieldEvent::Changed => this.name_again(cx),
        });
        // Others can rename a track while this is open. The names in the folder have to wait for
        // the click: each step of a dragged fader comes here, and a disk can be slow.
        let changed = cx.subscribe(&document, |this, _, _: &ProjectChanged, cx| {
            if this.action.exports() && this.names_now(cx) != this.names {
                this.name_again(cx);
            }
        });
        let mut dialog = Self {
            document,
            focus,
            action,
            tracks,
            regions,
            name,
            proposed,
            choices,
            process: 0,
            method: 0,
            cycle: false,
            float: false,
            tempo: false,
            problem: action.refusal(),
            names: Ok(Vec::new()),
            chosen: None,
            choosing_folder: false,
            _subscriptions: [typed, changed],
        };
        dialog.name_again(cx);
        dialog
    }

    fn range(&self) -> BounceRange {
        match self.cycle {
            true => BounceRange::Cycle,
            false => BounceRange::Song,
        }
    }

    fn format(&self) -> Format {
        match self.float {
            true => Format::Float32,
            false => Format::Pcm24,
        }
    }

    fn template(&self, cx: &App) -> Result<NameTemplate, SessionError> {
        self.name.read(cx).text().parse()
    }

    fn names_now(&self, cx: &App) -> Result<Vec<String>, String> {
        let session = self.document.read(cx).session();
        let names = || {
            let (source, template) = (self.source(session.project())?, self.template(cx)?);
            let format = self.format().into();
            session.export_names(&source, self.range(), None, &template, format)
        };
        names().map_err(|error: SessionError| words::say(&error.to_string()))
    }

    /// The names in the list.
    fn shown(&self) -> Result<&[String], &String> {
        match &self.chosen {
            Some((_, names)) => Ok(names),
            None => self.names.as_deref(),
        }
    }

    /// For something else than what is shown, the folder has to be chosen again.
    fn name_again(&mut self, cx: &mut Context<Self>) {
        if self.action.exports() {
            self.chosen = None;
            self.problem = None;
            self.names = self.names_now(cx);
            cx.notify();
        }
    }

    /// Puts a part at the end of the template.
    fn add_part(&mut self, part: &str, cx: &mut Context<Self>) {
        self.name.update(cx, |field, cx| {
            let text = field.text().trim_end();
            let space = if text.is_empty() { "" } else { " " };
            field.set_value(format!("{text}{space}{part}"), false, cx);
        });
    }

    fn complain(&mut self, problem: &str, cx: &mut Context<Self>) {
        self.problem = Some(words::say(problem));
        cx.notify();
    }

    fn cancel_with_escape(&self, cx: &mut Context<Self>) {
        // On X11 a repeat can reach the window before the chooser's reply does.
        if !self.choosing_folder {
            cx.emit(DismissEvent);
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.choosing_folder {
            return;
        }
        if self.action == Action::Normalize {
            use moss_project_session::{GainMethod, GainProcess, GainTarget};
            let level = self.name.read(cx).text().trim().parse::<f64>();
            let Ok(level) = level else {
                return self.complain(n!("Enter a number for Target Level.").0, cx);
            };
            let target = GainTarget {
                process: match self.process {
                    1 => GainProcess::PerTrackEqually,
                    2 => GainProcess::Individually,
                    _ => GainProcess::AllEqually,
                },
                method: if self.method == 0 {
                    GainMethod::Peak
                } else {
                    GainMethod::Loudness
                },
                level,
            };
            match self.document.update(cx, |w, cx| {
                w.with_session(cx, |s| s.normalize_regions(&self.regions, target))
            }) {
                Ok(_) => cx.emit(DismissEvent),
                Err(error) => self.complain(&error.to_string(), cx),
            }
            return;
        }
        if self.action.in_place() {
            return self.start(None, cx);
        }
        if self.chosen.is_some() {
            return self.start(self.chosen.clone(), cx);
        }
        // The list says why there are none.
        let Ok(shown) = self.names.clone() else {
            return;
        };
        self.choosing_folder = true;
        let folder = file_dialogs::open(file_dialogs::Wanted::Folder, cx);
        cx.spawn(async move |this, cx| {
            let result = folder.await;
            let _ = this.update(cx, |this, cx| {
                this.choosing_folder = false;
                match result {
                    Ok(paths) => {
                        if let Some(path) = paths.into_iter().next() {
                            this.start(Some((path, shown)), cx);
                        }
                    }
                    Err(error) => this.complain(&error, cx),
                }
            });
        })
        .detach();
    }

    // Sharing continues while the folder panel is open.
    fn source(&self, project: &moss_project_model::Project) -> Result<BounceSource, SessionError> {
        if self.action.regions() {
            let ids: Vec<_> = self
                .regions
                .iter()
                .copied()
                .filter(|&id| project.clip(id).is_some())
                .collect();
            if !ids.is_empty() {
                return Ok(BounceSource::Regions(ids));
            }
        } else {
            let mut tracks = if self.action == Action::All {
                project.strips_in_order().iter().map(|t| t.id).collect()
            } else {
                self.tracks.clone()
            };
            tracks.retain(|&id| {
                // All tracks are the ones with regions of their own, also inside a stack.
                match self.action {
                    Action::All => project.clips_on(id).next().is_some(),
                    _ => id != TrackId::OUTPUT && moss_project_session::has_regions(project, id),
                }
            });
            if !tracks.is_empty() {
                return Ok(BounceSource::Tracks(tracks));
            }
        }
        Err(SessionError::Say(
            n!("The selected tracks or regions are gone. Choose others.")
                .0
                .into(),
        ))
    }

    /// An export has a folder and the names that somebody has seen. Others are only shown.
    fn start(&mut self, export: Option<(PathBuf, Vec<String>)>, cx: &mut Context<Self>) {
        let c = self.choices;
        let name = self.name.read(cx).text().trim().to_owned();
        let template = self.template(cx);
        let result: Result<_, SessionError> = self.document.update(cx, |w, cx| {
            w.with_session(cx, |session| {
                let source = self.source(session.project())?;
                let render = RenderOptions {
                    bypass_effects: c.bypass,
                    include_tail: c.tail,
                    include_volume_pan: c.faders,
                    normalize: match c.normalize {
                        1 => Normalize::OverloadProtection,
                        2 => Normalize::On,
                        _ => Normalize::Off,
                    },
                };
                if let Some((folder, seen)) = &export {
                    let options = ExportOptions {
                        range: self.range(),
                        format: self.format().into(),
                        include_tempo: self.tempo,
                        render,
                    };
                    let (template, place, format) = (template?, Some(&**folder), options.format);
                    let names =
                        session.export_names(&source, options.range, place, &template, format)?;
                    if names != *seen {
                        return Ok(Some((folder.clone(), names)));
                    }
                    session.export_named(source, folder, options, &template)?;
                } else {
                    let is_chosen = name != self.proposed || c.files == 0;
                    let place = InPlaceOptions {
                        name: if is_chosen { name } else { String::new() },
                        destination: match c.replace {
                            true => Destination::Replace,
                            false => Destination::NewTrack,
                        },
                        files: match c.files {
                            1 => FilesPerBounce::Track,
                            2 => FilesPerBounce::Region,
                            _ => FilesPerBounce::One,
                        },
                        source: match c.source {
                            0 => SourceAction::Leave,
                            2 => SourceAction::Delete,
                            _ => SourceAction::Mute,
                        },
                        tail_in_region: c.extend,
                        render,
                    };
                    session.bounce_in_place(source, place)?;
                }
                Ok(None)
            })
        });
        match result {
            Ok(Some((folder, names))) => {
                let problem = match self.names.as_ref() == Ok(&names) {
                    true => t!("The names have changed. Click Export to write these."),
                    false => t!("Some names were taken. Click Export to write these."),
                };
                self.problem = Some(problem.into());
                self.chosen = Some((folder, names));
                cx.notify();
            }
            Ok(None) => {
                if self.action.in_place() {
                    let path = self.document.read(cx).session().bounce_settings_path();
                    if let Err(error) = c.save(&path) {
                        self.document.update(cx, |w, cx| {
                            w.complain(
                                n!("Could not remember bounce settings. {error}", error = error),
                                cx,
                            )
                        });
                    }
                }
                cx.emit(DismissEvent);
            }
            Err(error) => {
                // The folder can be the reason, so the next click has to offer another one.
                self.name_again(cx);
                if self.names.is_ok() {
                    self.complain(&error.to_string(), cx);
                }
            }
        }
    }

    /// Peaks and loudness have different levels.
    fn set_method(&mut self, method: usize, cx: &mut Context<Self>) {
        self.method = method;
        let level = if method == 0 { "-1" } else { "-23" };
        (self.name).update(cx, |field, cx| field.set_value(level.into(), true, cx));
    }

    fn choices(
        &self,
        label: Text,
        options: &[Text],
        current: usize,
        set: fn(&mut Self, usize, &mut Context<Self>),
        cx: &Context<Self>,
    ) -> Div {
        let buttons = options.iter().enumerate().map(|(i, &option)| {
            widgets::toggle(
                format!("audio-{}-{i}", label.0),
                option.look_up(),
                current == i,
            )
            .px_2()
            .on_click(cx.listener(move |this, _, _, cx| {
                set(this, i, cx);
                this.problem = this.action.refusal();
                cx.notify();
            }))
        });
        row(
            label.look_up(),
            div().flex().flex_wrap().gap_1().children(buttons),
        )
    }

    fn name_parts(&self, cx: &Context<Self>) -> Div {
        let parts = [
            ("audio-name-number", t!("Track Number"), NUMBER),
            ("audio-name-name", t!("Name"), NAME),
        ];
        let parts = parts.map(|(id, label, part)| {
            widgets::button(id, label)
                .on_click(cx.listener(move |this, _, _, cx| this.add_part(part, cx)))
        });
        div().ml(px(LABELS)).flex().gap_1().children(parts)
    }

    /// What will be written, or why nothing can be.
    fn file_names(&self, cx: &Context<Self>) -> Div {
        let place = div().ml(px(LABELS)).text_xs();
        let count = match self.shown() {
            Ok(names) => names.len(),
            Err(problem) => return place.text_color(theme::alarm()).child(problem.clone()),
        };
        let list = uniform_list(
            "audio-names",
            count,
            cx.processor(|this, range: Range<usize>, _, _| {
                let names = this.shown().unwrap_or_default();
                let names = names.get(range).unwrap_or_default();
                let name = |name: &String| {
                    let line = div().h(px(NAME_HEIGHT)).truncate();
                    line.child(name.clone())
                };
                names.iter().map(name).collect::<Vec<_>>()
            }),
        );
        // Five lines, or down to two in a low window.
        let high = |lines: usize| px(NAME_HEIGHT * count.min(lines) as f32);
        let total = if count > 1 { NAME_HEIGHT } else { 0.0 };
        place
            .flex()
            .flex_col()
            .min_h(high(2) + px(total))
            .child(
                list.debug_selector(|| "audio-names".into())
                    .h(high(5))
                    .min_h(high(2)),
            )
            .when(count > 1, |it| {
                let count = t!(count, "{n} file" | "{n} files");
                it.child(
                    div()
                        .flex_none()
                        .h(px(total))
                        .text_color(theme::text_dim())
                        .child(count),
                )
            })
    }

    fn check(
        &self,
        id: &'static str,
        label: &'static str,
        field: fn(&mut Choices) -> &mut bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut choices = self.choices;
        widgets::checkbox(id, *field(&mut choices))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                let value = field(&mut this.choices);
                *value = !*value;
                cx.notify();
            }))
    }
}

fn row(label: &'static str, content: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .w(px(112.))
                .flex_none()
                .text_color(theme::text_dim())
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(content))
}

impl Render for Dialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let place = self.action.in_place();
        let normalize = self.action == Action::Normalize;
        let c = self.choices;
        let cycle = self.document.read(cx).session().transport().cycle.is_some();
        let title = self.action.title(self.tracks.len());
        let mut panel = div()
            .debug_selector(|| title.clone())
            .w(px(if normalize { 568. } else { 480. }))
            // In a low window the names of the files give way.
            .max_h_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .floating()
            .occlude()
            .track_focus(&self.focus)
            .key_context("TextField")
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if !this.action.in_place() {
                    match event.keystroke.key.as_str() {
                        "escape" => this.cancel_with_escape(cx),
                        // The key that has chosen the folder can still be down.
                        "enter" if !widgets::is_held(event, cx) => this.submit(cx),
                        _ => {}
                    }
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(title.clone()),
            );
        if normalize {
            panel = panel
                .child(self.choices(
                    n!("Process"),
                    &[
                        n!("All Equally"),
                        n!("Per Track Equally"),
                        n!("Regions Individually"),
                    ],
                    self.process,
                    |d, i, _| d.process = i,
                    cx,
                ))
                .child(self.choices(
                    n!("Method"),
                    &[n!("Peak"), n!("Loudness")],
                    self.method,
                    Self::set_method,
                    cx,
                ))
                .child(row(
                    t!("Target Level"),
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().w(px(92.)).child(self.name.clone()))
                        .child(if self.method == 0 { "dBTP" } else { "LUFS" }),
                ));
        } else if place {
            panel = panel
                .child(row(t!("Name"), self.name.clone()))
                .child(self.choices(
                    n!("Destination"),
                    &[n!("New Track"), n!("Replace")],
                    c.replace as usize,
                    |d, i, _| d.choices.replace = i == 1,
                    cx,
                ))
                .child(self.choices(
                    n!("Files"),
                    &[n!("One File"), n!("Per Track"), n!("Per Region")],
                    c.files,
                    |d, i, _| d.choices.files = i,
                    cx,
                ))
                .when(!c.replace, |p| {
                    p.child(self.choices(
                        n!("Source"),
                        &[n!("Leave"), n!("Mute"), n!("Delete")],
                        c.source,
                        |d, i, _| d.choices.source = i,
                        cx,
                    ))
                });
        } else {
            panel = panel
                .child(row(t!("Name"), self.name.clone()))
                .child(self.name_parts(cx))
                .child(self.file_names(cx))
                .child(self.choices(
                    n!("Range"),
                    if cycle {
                        &[n!("Song"), n!("Cycle")]
                    } else {
                        &[n!("Song")]
                    },
                    self.cycle as usize,
                    |d, i, cx| {
                        d.cycle = i == 1;
                        d.name_again(cx);
                    },
                    cx,
                ))
                .child(self.choices(
                    n!("WAV file"),
                    &[n!("24-bit"), n!("32-bit float")],
                    self.float as usize,
                    |d, i, _| d.float = i == 1,
                    cx,
                ));
        }
        panel = panel
            .when(!normalize, |panel| {
                panel
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .ml(px(LABELS))
                            .child(self.check(
                                "audio-bypass",
                                t!("Bypass Effect Plug-ins"),
                                |c| &mut c.bypass,
                                cx,
                            ))
                            .child(self.check(
                                "audio-tail",
                                if place {
                                    t!("Add Effects Tail to File")
                                } else {
                                    t!("Include Audio Tail")
                                },
                                |c| &mut c.tail,
                                cx,
                            ))
                            .when(place && c.tail, |p| {
                                p.child(self.check(
                                    "audio-extend",
                                    t!("Add Effects Tail to Region"),
                                    |c| &mut c.extend,
                                    cx,
                                ))
                            })
                            .child(self.check(
                                "audio-faders",
                                t!("Include Volume/Pan Automation"),
                                |c| &mut c.faders,
                                cx,
                            ))
                            .when(!place, |p| {
                                p.child(
                                    widgets::checkbox("audio-tempo", self.tempo)
                                        .child(t!("Include Tempo Information"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.tempo = !this.tempo;
                                            cx.notify();
                                        })),
                                )
                            }),
                    )
                    .child(self.choices(
                        n!("Normalize"),
                        &[n!("Off"), n!("Overload Protection Only"), n!("On")],
                        c.normalize,
                        |d, i, _| d.choices.normalize = i,
                        cx,
                    ))
                    // A problem takes its place, as a low window has no room for both.
                    .when(!place && self.problem.is_none(), |p| {
                        p.child(
                            div()
                                .text_xs()
                                .text_color(theme::text_dim())
                                .child(t!("48 kHz stereo WAV. Existing names get a number.")),
                        )
                    })
            })
            .when_some(self.problem.clone(), |p, text| {
                p.child(div().text_color(theme::alarm()).child(text))
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .when(place, |p| {
                        p.child(
                            widgets::button("audio-defaults", t!("Restore Defaults")).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.choices = Choices::default();
                                    this.name.update(cx, |field, cx| {
                                        field.set_value(this.proposed.clone(), true, cx)
                                    });
                                    cx.notify();
                                }),
                            ),
                        )
                    })
                    .when(self.chosen.is_some(), |p| {
                        p.child(
                            widgets::button("audio-folder", t!("Another Folder…")).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.name_again(cx);
                                    this.submit(cx);
                                }),
                            ),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        widgets::button("audio-cancel", t!("Cancel"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))),
                    )
                    .child(
                        widgets::primary(
                            "audio-ok",
                            if normalize {
                                t!("Normalize")
                            } else if place {
                                t!("Bounce")
                            } else if self.chosen.is_some() {
                                t!("Export")
                            } else {
                                t!("Export…")
                            },
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            );
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme::shade())
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.))
            .text_color(theme::text())
            .child(panel)
    }
}

#[cfg(test)]
#[gpui::test]
fn export_all_uses_the_tracks_at_submit(cx: &mut gpui::TestAppContext) {
    use crate::presenters::support;
    let parts = support::Rig::without_project("export");
    let session = moss_project_session::Session::with_editor(
        moss_project_model::demo::editor(1, 7),
        parts.setup(),
    )
    .unwrap();
    let document = cx.new(|_| Workspace::new(session));
    let (dialog, cx) =
        cx.add_window_view(|window, cx| Dialog::new(document.clone(), Action::All, window, cx));
    document.update(cx, |w, cx| {
        let old = w.project().clips().next().unwrap().track;
        w.edit(cx, |e| {
            e.delete_tracks(&[old])?;
            let new = e.add_track(moss_project_model::TrackKind::Instrument, "New", None)?;
            e.add_midi_clip(new, 0, 1000, "Notes")
        })
        .unwrap();
    });
    dialog.update(cx, |d, cx| {
        let shown = d.names.clone().unwrap();
        d.start(Some((parts.folder().to_owned(), shown)), cx);
        assert_eq!(d.problem, None);
    });
    cx.read(|cx| {
        assert_eq!(
            document
                .read(cx)
                .session()
                .bounce_jobs()
                .next()
                .unwrap()
                .1
                .name,
            "New"
        )
    });
}

/// Not only after somebody has filled in the dialog.
#[cfg(all(test, not(target_os = "macos")))]
#[gpui::test]
fn bounce_in_place_says_when_it_opens_that_it_is_not_available(cx: &mut gpui::TestAppContext) {
    use crate::presenters::support;
    let parts = support::Rig::without_project("in-place");
    let song = moss_project_model::demo::editor(1, 7);
    let session = moss_project_session::Session::with_editor(song, parts.setup()).unwrap();
    let document = cx.new(|_| Workspace::new(session));
    for (action, is_refused) in [(Action::PlaceTrack, true), (Action::Track, false)] {
        let (dialog, cx) =
            cx.add_window_view(|window, cx| Dialog::new(document.clone(), action, window, cx));
        let is_told = |cx: &mut gpui::VisualTestContext| {
            let says = dialog.read_with(cx, |d, _| d.problem.clone().unwrap_or_default());
            says.contains("not available on")
        };
        assert_eq!(is_told(cx), is_refused);
        let option = cx.debug_bounds("audio-Normalize-1").unwrap().center();
        cx.simulate_click(option, gpui::Modifiers::none());
        assert_eq!(dialog.read_with(cx, |d, _| d.choices.normalize), 1);
        assert_eq!(is_told(cx), is_refused);
    }
}

#[cfg(test)]
#[gpui::test]
fn a_region_dialog_keeps_only_the_surviving_selection(cx: &mut gpui::TestAppContext) {
    use crate::presenters::support;
    let parts = support::Rig::without_project("regions");
    let session = moss_project_session::Session::with_editor(
        moss_project_model::demo::editor(3, 7),
        parts.setup(),
    )
    .unwrap();
    let document = cx.new(|_| Workspace::new(session));
    let ids = document.update(cx, |w, cx| {
        let ids: Vec<_> = w.project().clips().map(|c| c.id).collect();
        w.select(w.selection().track, ids[..2].to_vec(), cx);
        ids
    });
    let (dialog, cx) =
        cx.add_window_view(|window, cx| Dialog::new(document.clone(), Action::Regions, window, cx));
    for (index, id) in ids[..2].iter().enumerate() {
        document.update(cx, |w, cx| w.edit(cx, |e| e.delete_clips(&[*id])).unwrap());
        cx.read(|cx| {
            let source = dialog.read(cx).source(document.read(cx).project());
            if index == 0 {
                assert!(matches!(source,Ok(BounceSource::Regions(left)) if left == [ids[1]]));
            } else {
                assert!(source.unwrap_err().to_string().contains("gone"));
            }
        });
    }
}

#[cfg(test)]
#[gpui::test]
fn an_empty_stack_does_not_stop_the_other_tracks(cx: &mut gpui::TestAppContext) {
    use crate::presenters::support;
    let parts = support::Rig::without_project("stacks");
    let mut e = moss_project_model::demo::editor(1, 7);
    let full = e.project().clips().next().unwrap().track;
    let kind = moss_project_model::TrackKind::Instrument;
    let empty = e.add_track(kind, "Empty", None).unwrap();
    let sum = moss_project_model::StackKind::Summing;
    let stack = e.create_track_stack(&[empty], sum, "Sum").unwrap();
    let session = moss_project_session::Session::with_editor(e, parts.setup()).unwrap();
    let document = cx.new(|_| Workspace::new(session));
    let (dialog, cx) =
        cx.add_window_view(|window, cx| Dialog::new(document.clone(), Action::Track, window, cx));
    dialog.update(cx, |d, _| d.tracks = vec![stack, full]);
    cx.read(|cx| {
        let source = dialog.read(cx).source(document.read(cx).project());
        assert!(matches!(source, Ok(BounceSource::Tracks(left)) if left == [full]));
    });
    // A track inside a stack gets a file of its own, and the stack none.
    let band = document.update(cx, |w, cx| {
        w.edit(cx, |e| e.create_track_stack(&[full], sum, "Band"))
    });
    band.unwrap();
    dialog.update(cx, |d, _| d.action = Action::All);
    cx.read(|cx| {
        let source = dialog.read(cx).source(document.read(cx).project());
        assert!(matches!(source, Ok(BounceSource::Tracks(left)) if left == [full]));
    });
}

#[cfg(test)]
#[gpui::test]
fn each_method_proposes_its_own_level(cx: &mut gpui::TestAppContext) {
    use crate::presenters::support;
    let parts = support::Rig::without_project("levels");
    let session = moss_project_session::Session::with_editor(
        moss_project_model::demo::editor(1, 7),
        parts.setup(),
    )
    .unwrap();
    let document = cx.new(|_| Workspace::new(session));
    let (dialog, cx) = cx
        .add_window_view(|window, cx| Dialog::new(document.clone(), Action::Normalize, window, cx));
    let level = |cx: &gpui::VisualTestContext| {
        cx.read(|cx| dialog.read(cx).name.read(cx).text().to_owned())
    };
    for (button, proposed) in [("audio-Method-1", "-23"), ("audio-Method-0", "-1")] {
        let at = cx.debug_bounds(button).unwrap().center();
        cx.simulate_click(at, gpui::Modifiers::default());
        assert_eq!(level(cx), proposed);
    }
}

#[cfg(test)]
#[gpui::test]
fn the_export_window_orders_a_tempo(cx: &mut gpui::TestAppContext) {
    use crate::presenters::support;
    let parts = support::Rig::without_project("tempo");
    let session = moss_project_session::Session::with_editor(
        moss_project_model::demo::editor(1, 7),
        parts.setup(),
    )
    .unwrap();
    let document = cx.new(|_| Workspace::new(session));
    for (folder, is_asked) in [("without", false), ("with", true)] {
        let folder = parts.folder().join(folder);
        std::fs::create_dir(&folder).unwrap();
        let (dialog, cx) =
            cx.add_window_view(|window, cx| Dialog::new(document.clone(), Action::All, window, cx));
        if is_asked {
            let at = cx.debug_bounds("audio-tempo").unwrap().center();
            cx.simulate_click(at, gpui::Modifiers::default());
        }
        dialog.update(cx, |d, cx| {
            let shown = d.names.clone().unwrap();
            d.start(Some((folder.clone(), shown)), cx);
        });
        super::bounce_dialog::tests::finish_jobs(&document, cx);
        let file = std::fs::read_dir(&folder).unwrap().next().unwrap().unwrap();
        let bytes = std::fs::read(file.path()).unwrap();
        // Behind the 12 bytes of the file and the 24 of its format.
        assert_eq!(&bytes[36..40] == b"acid", is_asked);
    }
}

#[cfg(test)]
mod names {
    use super::*;
    use crate::presenters::support;
    use crate::project_window::bounce_dialog::tests::finish_jobs;
    use gpui::{Modifiers, TestAppContext, VisualTestContext, size};

    /// The first three tracks of the example, two of them with the same name.
    struct Stage<'a> {
        folder: PathBuf,
        document: Entity<Workspace>,
        dialog: Entity<Dialog>,
        cx: &'a mut VisualTestContext,
        _parts: support::Rig,
    }

    impl<'a> Stage<'a> {
        fn new(cx: &'a mut TestAppContext) -> Self {
            let parts = support::Rig::without_project("names");
            let mut e = moss_project_model::demo::editor(3, 7);
            let project = e.project();
            let tracks: Vec<_> = project.strips_in_order().iter().map(|t| t.id).collect();
            let full = |id: &&TrackId| project.clips_on(**id).next().is_some();
            let full: Vec<_> = tracks.iter().filter(full).copied().collect();
            for &track in &full[..2] {
                e.rename_track(track, "Voice").unwrap();
            }
            let session = moss_project_session::Session::with_editor(e, parts.setup()).unwrap();
            let document = cx.new(|_| Workspace::new(session));
            let (dialog, cx) = cx.add_window_view(|window, cx| {
                Dialog::new(document.clone(), Action::All, window, cx)
            });
            let folder = parts.folder().join("Stems");
            std::fs::create_dir(&folder).unwrap();
            Self {
                folder,
                document,
                dialog,
                cx,
                _parts: parts,
            }
        }

        fn click(&mut self, id: &'static str) {
            let button = self
                .cx
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("no {id}"));
            self.cx
                .simulate_click(button.center(), Modifiers::default());
            self.cx.run_until_parked();
        }

        fn shown(&mut self) -> Vec<String> {
            let names = |cx: &App| self.dialog.read(cx).shown().unwrap().to_vec();
            self.cx.read(names)
        }

        fn problem(&mut self) -> String {
            let problem = self.cx.read(|cx| self.dialog.read(cx).problem.clone());
            problem.unwrap_or_default()
        }

        /// In the panel that the window has opened.
        fn choose(&mut self, folder: &Path) {
            let folder = folder.to_owned();
            self.cx
                .simulate_path_prompt_response(|_| Some(vec![folder]));
            self.cx.run_until_parked();
        }

        fn export_to(&mut self, folder: &Path) {
            self.click("audio-ok");
            self.choose(folder);
        }

        fn rename(&mut self, old: &str, new: &str) {
            let rename = |e: &mut moss_project_model::Editor| {
                let strips = e.project().strips_in_order();
                let track = strips.iter().find(|t| t.name == old).unwrap().id;
                e.rename_track(track, new)
            };
            let edit = |w: &mut Workspace, cx: &mut Context<Workspace>| w.edit(cx, rename);
            self.document.update(self.cx, edit).unwrap();
            self.cx.run_until_parked();
        }

        fn jobs(&mut self) -> usize {
            let document = &self.document;
            (self.cx).read(|cx| document.read(cx).session().bounce_jobs().count())
        }

        /// The files that are there in the end.
        fn written(&mut self) -> Vec<String> {
            assert_eq!(self.jobs(), 1);
            finish_jobs(&self.document, self.cx);
            let files = std::fs::read_dir(&self.folder).unwrap();
            let name = |file: std::io::Result<std::fs::DirEntry>| file.unwrap().file_name();
            let mut names: Vec<_> = files.map(|f| name(f).into_string().unwrap()).collect();
            names.sort();
            names
        }
    }

    #[gpui::test]
    fn the_window_shows_the_names_that_it_writes(cx: &mut TestAppContext) {
        let mut stage = Stage::new(cx);
        assert_eq!(stage.shown()[..2], ["Voice.wav", "Voice 2.wav"]);
        let field = stage.cx.read(|cx| stage.dialog.read(cx).name.clone());
        field.update(stage.cx, |field, cx| {
            field.set_value("Night Drive".into(), true, cx)
        });
        stage.click("audio-name-number");
        stage.click("audio-name-name");
        let mut shown = stage.shown();
        assert!(shown[0].starts_with("Night Drive 0"), "{shown:?}");
        assert!(shown[0].ends_with(" Voice.wav"), "{shown:?}");
        assert!(stage.cx.debug_bounds("audio-names").is_some());
        let folder = stage.folder.clone();
        stage.export_to(&folder);
        shown.sort();
        assert_eq!(stage.written(), shown);
    }

    #[gpui::test]
    fn a_wrong_template_opens_no_panel(cx: &mut TestAppContext) {
        let mut stage = Stage::new(cx);
        let field = stage.cx.read(|cx| stage.dialog.read(cx).name.clone());
        for wrong in ["{date}", ""] {
            field.update(stage.cx, |field, cx| {
                field.set_value(wrong.into(), true, cx)
            });
            stage.click("audio-ok");
            // The list says it, and nothing else does so again.
            let names = stage.cx.read(|cx| stage.dialog.read(cx).names.clone());
            assert!(names.unwrap_err().contains("your own text"));
            assert_eq!(stage.problem(), "");
            assert!(!stage.cx.did_prompt_for_paths());
            assert_eq!(stage.jobs(), 0);
        }
    }

    #[gpui::test]
    fn a_taken_name_is_shown_before_anything_is_written(cx: &mut TestAppContext) {
        let mut stage = Stage::new(cx);
        let folder = stage.folder.clone();
        std::fs::write(folder.join("Voice.wav"), "old").unwrap();
        stage.export_to(&folder);
        assert_eq!(stage.jobs(), 0);
        assert!(stage.problem().contains("were taken"));
        assert_eq!(stage.shown()[..2], ["Voice 2.wav", "Voice 3.wav"]);
        // Somebody renames a track, so the folder has to be chosen again.
        stage.rename("Voice", "Choir");
        assert_eq!(stage.shown()[..2], ["Choir.wav", "Voice.wav"]);
        assert_eq!(stage.problem(), "");
        assert!(stage.cx.read(|cx| stage.dialog.read(cx).chosen.is_none()));
        stage.export_to(&folder);
        assert_eq!(stage.jobs(), 0);
        let mut shown = stage.shown();
        assert_eq!(shown[..2], ["Choir.wav", "Voice 2.wav"]);
        // Now a click writes exactly these, without asking for the folder.
        stage.click("audio-ok");
        shown.push("Voice.wav".into());
        shown.sort();
        assert_eq!(stage.written(), shown);
        assert_eq!(std::fs::read(folder.join("Voice.wav")).unwrap(), b"old");
    }

    #[gpui::test]
    fn a_folder_that_is_gone_can_be_chosen_again(cx: &mut TestAppContext) {
        let mut stage = Stage::new(cx);
        let folder = stage.folder.clone();
        std::fs::write(folder.join("Voice.wav"), "old").unwrap();
        stage.export_to(&folder);
        std::fs::remove_dir_all(&folder).unwrap();
        stage.click("audio-ok");
        assert!(stage.problem().contains("existing folder"));
        assert!(stage.cx.read(|cx| stage.dialog.read(cx).chosen.is_none()));
        assert_eq!(stage.jobs(), 0);
    }

    /// A folder on a slow server would hold up the window for each step of a fader that somebody
    /// drags. The click on Export looks at it again.
    #[gpui::test]
    fn a_change_of_the_song_does_not_ask_the_disk(cx: &mut TestAppContext) {
        let mut stage = Stage::new(cx);
        let folder = stage.folder.clone();
        std::fs::write(folder.join("Voice.wav"), "old").unwrap();
        stage.export_to(&folder);
        std::fs::write(folder.join("Voice 2.wav"), "new").unwrap();
        stage.document.update(stage.cx, |w, cx| {
            let track = w.project().clips().next().unwrap().track;
            w.edit(cx, |e| e.set_volume(track, -3.0)).unwrap()
        });
        stage.cx.run_until_parked();
        assert_eq!(stage.shown()[..2], ["Voice 2.wav", "Voice 3.wav"]);
        assert!(stage.problem().contains("were taken"));
        stage.click("audio-ok");
        assert_eq!(stage.jobs(), 0);
        assert_eq!(stage.shown()[..2], ["Voice 3.wav", "Voice 4.wav"]);
    }

    /// The key that has chosen the folder in the panel can still be down.
    #[gpui::test]
    fn a_held_key_does_not_confirm_the_new_names(cx: &mut TestAppContext) {
        let mut stage = Stage::new(cx);
        let folder = stage.folder.clone();
        std::fs::write(folder.join("Voice.wav"), "old").unwrap();
        stage.export_to(&folder);
        for (is_held, jobs) in [(true, 0), (false, 1)] {
            stage.cx.simulate_event(KeyDownEvent {
                keystroke: gpui::Keystroke::parse("enter").unwrap(),
                is_held,
                prefer_character_input: false,
            });
            stage.cx.run_until_parked();
            assert_eq!(stage.jobs(), jobs);
        }
    }

    /// The same on X11, where each repeat looks like a new press. The panel is another program, so
    /// Moss has not seen the first one.
    #[cfg(target_os = "linux")]
    #[gpui::test]
    fn the_enter_of_the_folder_panel_does_not_confirm_the_new_names(cx: &mut TestAppContext) {
        use std::time::Duration;
        let mut stage = Stage::new(cx);
        let folder = stage.folder.clone();
        std::fs::write(folder.join("Voice.wav"), "old").unwrap();
        stage
            .cx
            .update(|_, cx| crate::app_menu_linux::pretend_x11(cx));
        stage.export_to(&folder);
        // The wait before the first repeat, two more of them, and a new press after a pause.
        for (wait, jobs) in [(660, 0), (40, 0), (40, 0), (2_000, 1)] {
            (stage.cx.executor()).advance_clock(Duration::from_millis(wait));
            stage.cx.simulate_keystrokes("enter");
            stage.cx.run_until_parked();
            assert_eq!(stage.jobs(), jobs, "{wait}");
        }
    }

    /// Somebody else renames a track while the folder panel is open.
    #[gpui::test]
    fn names_that_changed_behind_the_panel_are_shown_first(cx: &mut TestAppContext) {
        let mut stage = Stage::new(cx);
        let folder = stage.folder.clone();
        stage.click("audio-ok");
        stage.rename("Voice", "Choir");
        stage.choose(&folder);
        assert_eq!(stage.jobs(), 0);
        assert!(stage.problem().contains("have changed"));
        let mut shown = stage.shown();
        assert_eq!(shown[..2], ["Choir.wav", "Voice.wav"]);
        stage.click("audio-ok");
        shown.sort();
        assert_eq!(stage.written(), shown);
    }

    #[gpui::test]
    fn tracks_that_went_behind_the_panel_are_said_once(cx: &mut TestAppContext) {
        let mut stage = Stage::new(cx);
        let folder = stage.folder.clone();
        stage.click("audio-ok");
        stage.document.update(stage.cx, |w, cx| {
            let clips: Vec<_> = w.project().clips().map(|c| c.id).collect();
            w.edit(cx, |e| e.delete_clips(&clips)).unwrap()
        });
        stage.choose(&folder);
        let names = stage.cx.read(|cx| stage.dialog.read(cx).names.clone());
        assert!(names.unwrap_err().contains("are gone"));
        assert_eq!((stage.problem().as_str(), stage.jobs()), ("", 0));
    }

    /// Other names are not the only way out if some are taken.
    #[gpui::test]
    fn another_folder_can_be_chosen_if_names_are_taken(cx: &mut TestAppContext) {
        let mut stage = Stage::new(cx);
        let folder = stage.folder.clone();
        std::fs::write(folder.join("Voice.wav"), "old").unwrap();
        assert!(stage.cx.debug_bounds("audio-folder").is_none());
        stage.export_to(&folder);
        stage.click("audio-folder");
        assert_eq!(stage.shown()[..2], ["Voice.wav", "Voice 2.wav"]);
        stage.folder = folder.join("Empty");
        std::fs::create_dir(&stage.folder).unwrap();
        let empty = stage.folder.clone();
        stage.choose(&empty);
        let mut shown = stage.shown();
        shown.sort();
        assert_eq!(stage.written(), shown);
    }

    /// The list of names gives way, and the buttons stay.
    #[gpui::test]
    fn the_export_window_fits_into_the_lowest_window(cx: &mut TestAppContext) {
        let mut stage = Stage::new(cx);
        let folder = stage.folder.clone();
        std::fs::write(folder.join("Voice.wav"), "old").unwrap();
        // The lowest window that a Mac allows. On Linux the menus need some more.
        let lowest = 480.0 + crate::project_window::layout::TITLE_ROW_HEIGHT;
        for (height, lines) in [(lowest, 2.0), (900.0, 3.0)] {
            stage.cx.simulate_resize(size(px(1120.0), px(height)));
            for has_problem in [false, true] {
                if has_problem {
                    stage.export_to(&folder);
                    assert!(stage.problem().contains("were taken"));
                } else {
                    stage.dialog.update(stage.cx, |d, cx| d.name_again(cx));
                }
                stage.cx.run_until_parked();
                let ok = stage.cx.debug_bounds("audio-ok").unwrap();
                assert!(ok.bottom() <= px(height), "{ok:?} in {height}");
                let title = stage.cx.debug_bounds("Export All Tracks as Audio Files");
                assert!(title.unwrap().top() >= px(0.0));
                let names = stage.cx.debug_bounds("audio-names").unwrap();
                assert!(names.size.height >= px(NAME_HEIGHT * lines), "{names:?}");
            }
        }
    }

    #[gpui::test]
    #[ignore = "a measurement"]
    fn names_of_two_thousand_regions(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let ids: Vec<_> = stage.document.update(stage.cx, |w, cx| {
            let (first, end) = (w.project().clips().next(), w.project().end());
            let track = first.unwrap().track;
            let mut places = (0..2_000).map(|i| end + 1_000 * i);
            w.edit(cx, |e| {
                places.try_for_each(|at| e.add_midi_clip(track, at, 1_000, "夜").map(drop))
            })
            .unwrap();
            w.project().clips_on(track).map(|c| c.id).collect()
        });
        let (source, template) = (BounceSource::Regions(ids), NameTemplate::default());
        for what in ["no folder", "a folder", "the same export waits"] {
            let measure = |session: &mut moss_project_session::Session| {
                let options = ExportOptions::default();
                if what == "the same export waits" {
                    let source = source.clone();
                    (session.export_named(source, &stage.folder, options, &template)).unwrap();
                }
                let place = (what != "no folder").then_some(&*stage.folder);
                let start = std::time::Instant::now();
                let names =
                    session.export_names(&source, options.range, place, &template, options.format);
                eprintln!(
                    "{} names, {what}: {:?}",
                    names.unwrap().len(),
                    start.elapsed()
                );
            };
            (stage.document).update(stage.cx, |w, cx| w.with_session(cx, measure));
        }
    }
}
