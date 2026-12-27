//! Menus of the global tracks.

use gpui::Context;
use moss_project_model::{PointId, Ticks};

use super::{COLOURS, Item, Popup, choice, command, renamed};
use crate::commands::{
    ConfigureGlobalTracks, Copy, Cut, DeleteSelection, Paste, SetLocators, Split,
    ToggleGlobalTracks,
};
use crate::project_window::ProjectWindow;
use crate::project_window::control_bar_input::Subject;
use crate::timeline::global_tracks::{EditTempo, GlobalTrack, RenameGlobal, Selected, USUAL_NAMES};

impl ProjectWindow {
    pub(super) fn global_items(&self, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let globals = &self.timeline.read(cx).globals;
        let tracks = GlobalTrack::ALL.map(|track| {
            let is_seen = globals.shows(track);
            choice(track.name().look_up(), is_seen, move |shell, cx| {
                (shell.timeline).update(cx, |t, cx| t.toggle_global_track(track, cx));
            })
        });
        vec![
            tracks.into(),
            vec![command::<ToggleGlobalTracks>(globals.is_shown)],
        ]
    }

    pub(super) fn section_items(&self, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let new = choice(t!("New Section at the End"), false, |shell, cx| {
            let track = GlobalTrack::Arrangement;
            (shell.timeline).update(cx, |t, cx| t.add_to_global(track, cx));
        });
        let mut items = vec![vec![new, command::<ConfigureGlobalTracks>(false)]];
        let Selected::Sections(selected) = &self.timeline.read(cx).globals.selected else {
            return items;
        };
        let sections = self.document.read(cx).project().song_sections().iter();
        let selected: Vec<_> = sections.filter(|it| selected.contains(&it.id)).collect();
        if selected.is_empty() {
            return items;
        }
        let name = |name: &'static str| {
            let is_named = selected.iter().all(|it| it.name == name);
            choice(name, is_named, move |shell, cx| {
                (shell.timeline).update(cx, |t, cx| t.name_boxes(name, cx));
            })
        };
        let mut names: Vec<_> = USUAL_NAMES.map(name).into();
        names.push(rename());
        names.push(colour());
        items.splice(
            0..0,
            [
                names,
                vec![
                    command::<SetLocators>(false),
                    renamed::<Split>(t!("Split Section at Playhead Position")),
                    command::<DeleteSelection>(false),
                ],
            ],
        );
        items
    }

    pub(super) fn marker_items(&self, at: Ticks, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let create = choice(t!("Create Marker Here"), false, move |shell, cx| {
            shell.timeline.update(cx, |t, cx| t.add_marker(at, "", cx));
        });
        let mut items = vec![vec![create, command::<ConfigureGlobalTracks>(false)]];
        if self.timeline.read(cx).globals.has_boxes_selected() {
            items.insert(
                0,
                vec![
                    rename(),
                    colour(),
                    command::<SetLocators>(false),
                    command::<DeleteSelection>(false),
                ],
            );
        }
        items
    }

    pub(super) fn global_colours(&self, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let selected = &self.timeline.read(cx).globals.selected;
        let project = self.document.read(cx).project();
        let colours = COLOURS.map(|(name, colour)| {
            let active = match selected {
                Selected::Sections(ids) => project
                    .song_sections()
                    .iter()
                    .filter(|s| ids.contains(&s.id))
                    .all(|s| s.colour == colour),
                Selected::Markers(ids) => project
                    .markers()
                    .iter()
                    .filter(|m| ids.contains(&m.id))
                    .all(|m| m.colour == colour),
                _ => false,
            };
            choice(name.look_up(), active, move |shell, cx| {
                let selected = &shell.timeline.read(cx).globals.selected;
                match selected {
                    Selected::Sections(ids) => {
                        let ids: Vec<_> = ids.iter().copied().collect();
                        shell.document.update(cx, |w, cx| {
                            w.edit(cx, |e| e.colour_song_sections(&ids, colour))
                        });
                    }
                    Selected::Markers(ids) => {
                        let ids: Vec<_> = ids.iter().copied().collect();
                        shell
                            .document
                            .update(cx, |w, cx| w.edit(cx, |e| e.colour_markers(&ids, colour)));
                    }
                    _ => {}
                }
            })
        });
        vec![colours.into()]
    }

    pub(super) fn signature_items(&self, at: Option<Ticks>, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let t = self.timeline.read(cx);
        let start = at.unwrap_or_else(|| {
            self.document
                .read(cx)
                .project()
                .bars()
                .at(t.playhead(cx))
                .start
        });
        let time = if at.is_none() {
            t!("Time Signature Change at Playhead…")
        } else {
            t!("Time Signature Change Here…")
        };
        let key = if at.is_none() {
            t!("Key Signature Change at Playhead…")
        } else {
            t!("Key Signature Change Here…")
        };
        let mut items = vec![vec![
            choice(time, false, move |shell, cx| {
                shell
                    .timeline
                    .update(cx, |_, cx| cx.emit(Subject::Signature { start }));
            }),
            choice(key, false, move |shell, cx| {
                shell
                    .timeline
                    .update(cx, |_, cx| cx.emit(Subject::Key { start }));
            }),
        ]];
        if at.is_some() && t.globals.has_selection() {
            items.push(vec![command::<DeleteSelection>(false)]);
        }
        items
    }

    pub(super) fn chord_items(
        &self,
        at: Ticks,
        id: Option<moss_project_model::ChordId>,
    ) -> Vec<Vec<Item>> {
        let Some(id) = id else {
            return vec![vec![choice(t!("Create Chord"), false, move |shell, cx| {
                shell.timeline.update(cx, |t, cx| t.add_chord(at, cx));
            })]];
        };
        vec![
            vec![choice(t!("Edit Chord…"), false, move |shell, cx| {
                shell.timeline.update(cx, |t, cx| t.edit_chord(id, cx));
            })],
            vec![
                command::<Cut>(false),
                command::<Copy>(false),
                command::<Paste>(false),
                command::<DeleteSelection>(false),
            ],
            vec![command::<SetLocators>(false)],
        ]
    }

    /// `point` is what one has clicked on, or the tempo that is in effect there.
    pub(super) fn tempo_items(
        &self,
        at: Ticks,
        point: Option<PointId>,
        cx: &Context<Self>,
    ) -> Vec<Vec<Item>> {
        let t = self.timeline.read(cx);
        let project = self.document.read(cx).project();
        let selected: Vec<_> = match &t.globals.selected {
            Selected::Tempo(ids) => ids.iter().copied().collect(),
            _ => Vec::new(),
        };
        let points: Vec<_> = project.tempo_points().collect();
        // The last one leads nowhere.
        let leads = points.iter().rev().skip(1);
        let mut leads = leads.filter(|it| selected.contains(&it.id)).peekable();
        let has_next = leads.peek().is_some();
        let is_ramp = has_next && leads.all(|it| it.bend.is_some());

        let create = choice(t!("Create Tempo Point"), false, move |shell, cx| {
            shell.timeline.update(cx, |t, cx| t.add_tempo(at, cx));
        });
        let enter = choice(t!("Enter Tempo…"), false, move |shell, cx| {
            shell.timeline.update(cx, |_, cx| cx.emit(EditTempo(point)));
        });
        let ramp = choice(t!("Ramp to Next Tempo"), is_ramp, move |shell, cx| {
            let bend = (!is_ramp).then_some(0.0);
            (shell.timeline).update(cx, |t, cx| t.bend_tempo(&selected, bend, cx));
        });
        let shape = has_next.then_some(ramp);
        vec![
            vec![
                command::<Cut>(false),
                command::<Copy>(false),
                command::<Paste>(false),
                command::<DeleteSelection>(false),
            ],
            [create, enter].into_iter().chain(shape).collect(),
            vec![command::<ConfigureGlobalTracks>(false)],
        ]
    }
}

fn colour() -> Item {
    choice(t!("Color"), false, |shell, cx| {
        shell.open_popup = Some(Popup::GlobalColour);
        cx.notify();
    })
}

fn rename() -> Item {
    choice(t!("Rename…"), false, |shell, cx| {
        shell.timeline.update(cx, |_, cx| cx.emit(RenameGlobal));
    })
}
