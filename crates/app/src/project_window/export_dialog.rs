//! File > Export and Bounce in Place share their rendering controls.

use gpui::{
    Context, DismissEvent, Div, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, Subscription, Window, div, prelude::*, px,
};
use moss_project_model::{ClipId, TrackId};
use moss_project_session::{
    BounceRange, BounceSource, Destination, ExportOptions, FilesPerBounce, Format, InPlaceOptions,
    Normalize, RenderOptions, SourceAction,
};
use moss_ui_kit::words::{self, Text};
use serde::{Deserialize, Serialize};
use std::path::Path;

use super::ProjectWindow;
use crate::project_window::workspace::Workspace;
use crate::widgets::Floating;
use crate::widgets::text_field::{TextField, TextFieldEvent};
use crate::{commands, file_dialogs, widgets, widgets::theme};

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
    name: Entity<TextField>,
    proposed: String,
    choices: Choices,
    process: usize,
    method: usize,
    cycle: bool,
    float: bool,
    /// Not among the choices, as only those are remembered for Bounce in Place.
    tempo: bool,
    problem: Option<String>,
    _subscription: Subscription,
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
        let value = if action == Action::Normalize {
            "-1".to_owned()
        } else {
            proposed.clone()
        };
        let name = cx.new(|cx| TextField::with_value(value, cx));
        let focus = cx.focus_handle();
        if action.in_place() || action == Action::Normalize {
            name.focus_handle(cx).focus(window, cx);
        } else {
            focus.focus(window, cx);
        }
        let subscription = cx.subscribe(&name, |this, _, event, cx| match event {
            TextFieldEvent::Cancelled => cx.emit(DismissEvent),
            TextFieldEvent::Confirmed => this.submit(cx),
            TextFieldEvent::Changed => {}
        });
        Self {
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
            problem: None,
            _subscription: subscription,
        }
    }

    fn complain(&mut self, problem: &str, cx: &mut Context<Self>) {
        self.problem = Some(words::say(problem));
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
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
        let folder = file_dialogs::open(file_dialogs::Wanted::Folder, cx);
        cx.spawn(async move |this, cx| {
            let result = folder.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(paths) => {
                    if let Some(path) = paths.first() {
                        this.start(Some(path), cx);
                    }
                }
                Err(error) => this.complain(&error, cx),
            });
        })
        .detach();
    }

    // Sharing continues while the folder panel is open.
    fn source(
        &self,
        project: &moss_project_model::Project,
    ) -> Result<BounceSource, moss_project_session::SessionError> {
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
        Err(moss_project_session::SessionError::Say(
            n!("The selected tracks or regions are gone. Choose others.")
                .0
                .into(),
        ))
    }

    fn start(&mut self, folder: Option<&Path>, cx: &mut Context<Self>) {
        let c = self.choices;
        let name = self.name.read(cx).text().trim().to_owned();
        let result = self.document.update(cx, |w, cx| {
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
                if let Some(folder) = folder {
                    let export = ExportOptions {
                        range: match self.cycle {
                            true => BounceRange::Cycle,
                            false => BounceRange::Song,
                        },
                        format: match self.float {
                            true => Format::Float32.into(),
                            false => Format::Pcm24.into(),
                        },
                        include_tempo: self.tempo,
                        render,
                    };
                    match source {
                        BounceSource::Regions(ids) => session.export_regions(&ids, folder, export),
                        BounceSource::Tracks(ids) => session.export_tracks(&ids, folder, export),
                    }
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
                    session.bounce_in_place(source, place)
                }
            })
        });
        match result {
            Ok(_) => {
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
            Err(error) => self.complain(&error.to_string(), cx),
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
                this.problem = None;
                cx.notify();
            }))
        });
        row(
            label.look_up(),
            div().flex().flex_wrap().gap_1().children(buttons),
        )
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
                        "escape" => cx.emit(DismissEvent),
                        "enter" => this.submit(cx),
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
                .child(self.choices(
                    n!("Range"),
                    if cycle {
                        &[n!("Song"), n!("Cycle")]
                    } else {
                        &[n!("Song")]
                    },
                    self.cycle as usize,
                    |d, i, _| d.cycle = i == 1,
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
                            .ml(px(120.))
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
                    .when(!place, |p| {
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
        d.start(Some(parts.folder()), cx);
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
        dialog.update(cx, |d, cx| d.start(Some(&folder), cx));
        for () in support::attempts() {
            document.update(cx, |w, cx| {
                w.with_session(cx, |session| drop(session.tick()))
            });
            if cx.read(|cx| document.read(cx).session().bounce_jobs().count()) == 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let file = std::fs::read_dir(&folder).unwrap().next().unwrap().unwrap();
        let bytes = std::fs::read(file.path()).unwrap();
        // Behind the 12 bytes of the file and the 24 of its format.
        assert_eq!(&bytes[36..40] == b"acid", is_asked);
    }
}
