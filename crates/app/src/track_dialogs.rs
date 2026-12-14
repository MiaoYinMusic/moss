//! What is asked about tracks and regions. A rename keeps its original IDs
//! even if the selection changes before Return.

use crate::icons::{Icon, icon};
use crate::text_field::TextField;
use crate::timeline::Timeline;
use crate::ui::Floating;
use crate::{theme, ui};
use gpui::{Context, Div, FontWeight, MouseButton, Window, div, prelude::*, px};
use moss_model::{TrackId, TrackKind};
use moss_session::{
    BounceRange, BounceSource, Destination, ExportOptions, FilesPerBounce, Format, InPlaceOptions,
    Normalize, SourceAction,
};

pub struct AudioSettings {
    name: gpui::Entity<TextField>,
    options: InPlaceOptions,
    cycle: bool,
    float: bool,
}

pub enum Dialog {
    New,
    Delete(Vec<TrackId>),
    Audio {
        tracks: Vec<TrackId>,
        place: bool,
        settings: AudioSettings,
    },
    Rename(&'static str, ui::Editor),
}

fn title(text: &'static str) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(text)
}

fn panel() -> Div {
    div().occlude().flex().flex_col().gap_3().p_3().floating()
}

/// All over what it is in, with its content in the middle.
fn center() -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(13.0))
        .text_color(theme::text())
}

impl Timeline {
    pub fn new_tracks(&mut self, cx: &mut Context<Self>) {
        self.dialog = Some(Dialog::New);
        cx.notify();
    }

    pub fn audio_tracks(&mut self, place: bool, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let mut tracks = w.session().selected_tracks();
        tracks.retain(|&t| w.project().clips_on(t).next().is_some());
        if tracks.is_empty() {
            self.document.update(cx, |w, cx| {
                w.complain("Select tracks with regions to render.", cx)
            });
            return;
        }
        let mut options = InPlaceOptions::default();
        options.render.include_tail = place;
        self.dialog = Some(Dialog::Audio {
            tracks,
            place,
            settings: AudioSettings {
                name: cx.new(|cx| TextField::with_value(String::new(), cx)),
                options,
                cycle: false,
                float: false,
            },
        });
        cx.notify();
    }

    fn submit_tracks(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Audio {
            mut tracks,
            place,
            settings:
                AudioSettings {
                    name,
                    mut options,
                    cycle,
                    float,
                },
        }) = self.dialog.take()
        else {
            return;
        };
        cx.notify();
        if place {
            options.name = name.read(cx).text().trim().to_owned();
            self.document.update(cx, |w, cx| {
                tracks.retain(|&id| w.project().clips_on(id).next().is_some());
                w.change(cx, |s| {
                    s.bounce_in_place(BounceSource::Tracks(tracks), options)
                });
            });
            return;
        }
        let export = ExportOptions {
            range: if cycle {
                BounceRange::Cycle
            } else {
                BounceRange::Song
            },
            format: if float {
                Format::Float32
            } else {
                Format::Pcm24
            },
            render: options.render,
        };
        let paths = crate::panels::open(crate::panels::Wanted::Folder, cx);
        cx.spawn(async move |this, cx| {
            let paths = paths.await;
            let _ = this.update(cx, |this, cx| {
                this.document.update(cx, |w, cx| {
                    if w.is_closed() {
                        return;
                    }
                    match paths {
                        Ok(paths) => {
                            if let Some(folder) = paths.first() {
                                tracks.retain(|&id| w.project().clips_on(id).next().is_some());
                                w.change(cx, |s| s.export_tracks(&tracks, folder, export));
                            }
                        }
                        Err(message) => w.complain(message, cx),
                    }
                })
            });
        })
        .detach();
    }

    pub fn ask_delete(&mut self, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let mut ids = w.session().selected_tracks();
        ids.retain(|&id| id != TrackId::OUTPUT);
        if ids.is_empty() {
            return;
        }
        if ids.len() > 1 || w.project().clips_on(ids[0]).next().is_some() {
            self.dialog = Some(Dialog::Delete(ids));
            cx.notify();
        } else {
            self.delete_tracks(&ids, cx);
        }
    }

    fn delete_tracks(&mut self, ids: &[TrackId], cx: &mut Context<Self>) {
        self.dialog = None;
        self.document.update(cx, |w, cx| {
            let tracks = w.project().tracks_in_order();
            let i = tracks.iter().position(|t| ids.contains(&t.id)).unwrap_or(0);
            let next = tracks[i..]
                .iter()
                .chain(tracks[..i].iter().rev())
                .find(|t| !ids.contains(&t.id))
                .map(|t| t.id);
            if w.edit(cx, |e| e.delete_tracks(ids)).is_some() {
                w.select(next, vec![], cx);
            }
        });
        cx.notify();
    }

    pub fn rename_selected_track(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.document.read(cx).selection().track {
            self.reveal(id, cx);
            self.rename_track(id, window, cx);
        }
    }

    pub fn rename_track(&mut self, id: TrackId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.document.read(cx).project().track(id) else {
            return;
        };
        let ids = self.document.read(cx).session().selected_strips(id);
        let title = if ids.len() > 1 {
            "Rename Tracks"
        } else {
            "Rename Track"
        };
        let field = ui::Editor::open(
            t.name.clone(),
            window,
            cx,
            move |this: &mut Self, name, cx| {
                if name.is_empty() {
                    return false;
                }
                this.document
                    .update(cx, |w, cx| w.change(cx, |s| s.rename_tracks(&ids, name)));
                true
            },
            |this| this.dialog = None,
        );
        self.dialog = Some(Dialog::Rename(title, field));
    }

    pub fn rename_regions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let w = self.document.read(cx);
        let Some(c) = w.selected_regions().next() else {
            return;
        };
        let ids = w.selection().regions.clone();
        let title = if ids.len() == 1 {
            "Rename Region"
        } else {
            "Rename Regions"
        };
        let field = ui::Editor::open(
            c.name.clone(),
            window,
            cx,
            move |this: &mut Self, name, cx| {
                if name.is_empty() {
                    return false;
                }
                this.document
                    .update(cx, |w, cx| w.edit(cx, |e| e.rename_clips(&ids, name)));
                true
            },
            |this| this.dialog = None,
        );
        self.dialog = Some(Dialog::Rename(title, field));
    }

    /// One large button for each kind of track.
    fn choices(&self, cx: &Context<Self>) -> Div {
        let kinds = [
            (
                "new-instrument",
                "Software Instrument",
                Icon::Keys,
                TrackKind::Instrument,
            ),
            ("new-audio", "Audio", Icon::Wave, TrackKind::Audio),
        ];
        div()
            .flex()
            .gap_2()
            .children(kinds.map(|(id, label, shape, kind)| {
                ui::button(id, label)
                    .w(px(148.))
                    .h(px(84.))
                    .flex_col_reverse()
                    .gap_2()
                    .child(icon(shape, 26.0, theme::accent()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.add_track(kind, cx);
                    }))
            }))
    }

    /// What a project without tracks shows in their place.
    pub fn first_track(&self, cx: &Context<Self>) -> Option<Div> {
        if self.dialog.is_some() || self.document.read(cx).project().track_count() > 0 {
            return None;
        }
        let choices = panel()
            .items_center()
            .child(title("New Track"))
            .child(self.choices(cx));
        Some(center().child(choices))
    }

    /// Goes over the whole window, as the tracks may not have enough room for it.
    pub fn render_dialog(&self, cx: &Context<Self>) -> Option<Div> {
        let cancel = ui::button("cancel-track", "Cancel")
            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)));
        let content = match self.dialog.as_ref()? {
            Dialog::Rename(name, editor) => panel()
                .w(px(268.))
                .child(title(name))
                .child(editor.field.clone()),
            Dialog::Audio {
                tracks,
                place,
                settings,
            } => {
                let row = |label: &'static str, body: Div| {
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(div().w(px(100.)).child(label))
                        .child(body)
                };
                let choice = |label: &'static str,
                              names: &[&'static str],
                              selected: usize,
                              set: fn(&mut AudioSettings, usize)| {
                    row(
                        label,
                        div().flex().gap_1().children(names.iter().enumerate().map(
                            |(i, &name)| {
                                ui::toggle(format!("audio-{label}-{i}"), name, selected == i)
                                    .px_2()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(Dialog::Audio { settings, .. }) =
                                            &mut this.dialog
                                        {
                                            set(settings, i);
                                            cx.notify();
                                        }
                                    }))
                            },
                        )),
                    )
                };
                let options = &settings.options;
                let check =
                    |id, label: &'static str, on, value: fn(&mut InPlaceOptions) -> &mut bool| {
                        ui::checkbox(id, on).child(label).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if let Some(Dialog::Audio { settings, .. }) = &mut this.dialog {
                                    *value(&mut settings.options) ^= true;
                                    cx.notify();
                                }
                            },
                        ))
                    };
                let count = tracks.len();
                let title = if *place {
                    format!("Bounce {count} Tracks in Place")
                } else {
                    format!("Export {count} Tracks as Audio Files")
                };
                let mut body = panel()
                    .w(px(480.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(title));
                if *place {
                    body = body
                        .child(row("Name", div().w(px(310.)).child(settings.name.clone())))
                        .child(choice(
                            "Destination",
                            &["New Track", "Replace"],
                            options.destination as usize,
                            |s, i| {
                                s.options.destination =
                                    [Destination::NewTrack, Destination::Replace][i]
                            },
                        ))
                        .child(choice(
                            "Files",
                            &["One File", "Per Track", "Per Region"],
                            options.files as usize,
                            |s, i| {
                                s.options.files = [
                                    FilesPerBounce::One,
                                    FilesPerBounce::Track,
                                    FilesPerBounce::Region,
                                ][i]
                            },
                        ))
                        .when(options.destination == Destination::NewTrack, |d| {
                            d.child(choice(
                                "Source",
                                &["Leave", "Mute", "Delete"],
                                options.source as usize,
                                |s, i| {
                                    s.options.source = [
                                        SourceAction::Leave,
                                        SourceAction::Mute,
                                        SourceAction::Delete,
                                    ][i]
                                },
                            ))
                        });
                } else {
                    let range: &[&str] =
                        if self.document.read(cx).session().transport().cycle.is_some() {
                            &["Song", "Cycle"]
                        } else {
                            &["Song"]
                        };
                    body = body
                        .child(choice("Range", range, settings.cycle as usize, |s, i| {
                            s.cycle = i == 1
                        }))
                        .child(choice(
                            "WAV file",
                            &["24-bit", "32-bit float"],
                            settings.float as usize,
                            |s, i| s.float = i == 1,
                        ));
                }
                body.child(check(
                    "audio-tail",
                    "Include Audio Tail",
                    options.render.include_tail,
                    |o| &mut o.render.include_tail,
                ))
                .when(*place && options.render.include_tail, |d| {
                    d.child(check(
                        "audio-extend",
                        "Add Effects Tail to Region",
                        options.tail_in_region,
                        |o| &mut o.tail_in_region,
                    ))
                })
                .child(check(
                    "audio-bypass",
                    "Bypass Effect Plug-ins",
                    options.render.bypass_effects,
                    |o| &mut o.render.bypass_effects,
                ))
                .child(check(
                    "audio-faders",
                    "Include Volume/Pan Automation",
                    options.render.include_volume_pan,
                    |o| &mut o.render.include_volume_pan,
                ))
                .child(choice(
                    "Normalize",
                    &["Off", "Overload Protection Only", "On"],
                    options.render.normalize as usize,
                    |s, i| {
                        s.options.render.normalize =
                            [Normalize::Off, Normalize::OverloadProtection, Normalize::On][i]
                    },
                ))
                .child(
                    div().flex().justify_end().gap_2().child(cancel).child(
                        ui::button("audio-ok", if *place { "Bounce" } else { "Export…" })
                            .on_click(cx.listener(|this, _, _, cx| this.submit_tracks(cx))),
                    ),
                )
            }
            Dialog::New => panel()
                .child(title("New Track"))
                .child(self.choices(cx))
                .child(div().flex().justify_end().child(cancel)),
            Dialog::Delete(ids) => {
                let ids = ids.clone();
                let project = self.document.read(cx).project();
                let count: usize = ids.iter().map(|&id| project.clips_on(id).count()).sum();
                let tracks = if ids.len() == 1 { "track" } else { "tracks" };
                let regions = if count == 1 { "region" } else { "regions" };
                let question = format!("Delete {} {tracks} and {count} {regions}?", ids.len());
                let names = ids
                    .iter()
                    .filter_map(|&id| project.track(id))
                    .map(|t| t.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                panel()
                    .w(px(320.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(question))
                    .child(div().truncate().text_color(theme::text_dim()).child(names))
                    .child(div().flex().justify_end().gap_2().child(cancel).child(
                        ui::toggle_in(theme::alarm(), "confirm-delete", "Delete", true).on_click(
                            cx.listener(move |this, _, _, cx| this.delete_tracks(&ids, cx)),
                        ),
                    ))
            }
        };
        Some(
            center()
                .occlude()
                .bg(theme::shade())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.cancel(cx);
                        this.focus.focus(window, cx);
                    }),
                )
                .child(content.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())),
        )
    }
}
