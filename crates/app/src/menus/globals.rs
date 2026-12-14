//! Menus of the global tracks.

use gpui::Context;
use moss_model::Ticks;

use super::{Item, choice, command};
use crate::commands::{
    ConfigureGlobalTracks, Copy, Cut, DeleteSelection, Paste, SetLocators, Split,
    ToggleGlobalTracks,
};
use crate::globals::{EditTempo, GlobalTrack, RenameGlobal, Selected, USUAL_NAMES};
use crate::shell::Shell;

impl Shell {
    pub(super) fn global_items(&self, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let globals = &self.timeline.read(cx).globals;
        let tracks = GlobalTrack::ALL.map(|track| {
            let is_seen = globals.is_shown && globals.visible.has(track);
            choice(track.name(), is_seen, move |shell, cx| {
                (shell.timeline).update(cx, |t, cx| t.toggle_global_track(track, cx));
            })
        });
        vec![
            tracks.into(),
            vec![command::<ToggleGlobalTracks>(globals.is_shown)],
        ]
    }

    pub(super) fn section_items(&self, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let new = choice("New Section at the End", false, |shell, cx| {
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
        items.splice(
            0..0,
            [
                names,
                vec![
                    command::<SetLocators>(false),
                    command::<Split>(false),
                    command::<DeleteSelection>(false),
                ],
            ],
        );
        items
    }

    pub(super) fn marker_items(&self, at: Ticks, cx: &Context<Self>) -> Vec<Vec<Item>> {
        let create = choice("Create Marker Here", false, move |shell, cx| {
            shell.timeline.update(cx, |t, cx| t.add_marker(at, "", cx));
        });
        let mut items = vec![vec![create, command::<ConfigureGlobalTracks>(false)]];
        if self.timeline.read(cx).globals.has_boxes_selected() {
            items.insert(
                0,
                vec![
                    rename(),
                    command::<SetLocators>(false),
                    command::<DeleteSelection>(false),
                ],
            );
        }
        items
    }

    pub(super) fn tempo_items(&self, at: Ticks, cx: &Context<Self>) -> Vec<Vec<Item>> {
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

        let create = choice("Create Tempo Point", false, move |shell, cx| {
            shell.timeline.update(cx, |t, cx| t.add_tempo(at, cx));
        });
        // What one has clicked on, or the tempo that is in effect there.
        let edited = points.iter().find(|it| selected.contains(&it.id));
        let edited = edited.map_or(at, |point| point.tick);
        let enter = choice("Enter Tempo…", false, move |shell, cx| {
            shell
                .timeline
                .update(cx, |_, cx| cx.emit(EditTempo(edited)));
        });
        let ramp = choice("Ramp to Next Tempo", is_ramp, move |shell, cx| {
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

fn rename() -> Item {
    choice("Rename…", false, |shell, cx| {
        shell.timeline.update(cx, |_, cx| cx.emit(RenameGlobal));
    })
}
