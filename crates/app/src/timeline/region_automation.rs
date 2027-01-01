//! A drop or command can wait for an answer. Keep the places, but read the
//! song again when the answer comes. Only the clipboard keeps the old curves.

use std::collections::BTreeMap;

use gpui::Context;
use moss_project_model::{
    Automated, ClipId, ClipTarget, DragMode, EditError, Editor, Project, Standing, Ticks, TrackId,
};
use moss_ui_kit::words;

use super::Timeline;
use super::automation::control_name;
use super::region_clipboard::Clipboard;
use crate::project_window::track_dialogs::Dialog;
use crate::project_window::workspace::{Selection, Workspace};
use crate::settings::MoveAutomation;
use crate::settings_window;

pub enum Placement {
    Regions {
        targets: Vec<ClipTarget>,
        track: TrackId,
        copy: bool,
        alias: bool,
        mode: DragMode,
    },
    Paste {
        targets: Vec<ClipTarget>,
        track: TrackId,
        at: Ticks,
    },
    Cut(Selection),
}

impl Placement {
    pub(super) fn missing(&self, project: &Project) -> Option<EditError> {
        let missing_clip = |id| {
            project
                .clip(id)
                .is_none()
                .then_some(EditError::NoSuchClip(id))
        };
        let missing_track = |id| {
            project
                .track(id)
                .is_none()
                .then_some(EditError::NoSuchTrack(id))
        };
        match self {
            Self::Regions { targets, .. } => targets
                .iter()
                .find_map(|t| missing_clip(t.clip).or_else(|| missing_track(t.track))),
            Self::Paste { track, targets, .. } => missing_track(*track)
                .or_else(|| targets.iter().find_map(|t| missing_track(t.track))),
            Self::Cut(selection) => selection.regions.iter().copied().find_map(missing_clip),
        }
    }

    /// An empty map can still mean a whole ride. Most controls are known
    /// to the model, so there is no need to look them up in the session.
    fn automation(
        &self,
        w: &Workspace,
        clipboard: &Clipboard,
    ) -> Option<(bool, BTreeMap<Automated, f64>)> {
        let saved;
        let (automation, targets, leaves) = match self {
            Self::Regions { targets, copy, .. } => {
                let ids: Vec<_> = targets.iter().map(|t| t.clip).collect();
                saved = w.project().region_automation(&ids);
                (&saved, targets, !*copy)
            }
            Self::Paste { targets, .. } => (&clipboard.automation, targets, false),
            Self::Cut(selection) => {
                // Even a constant lane might change another track on Paste.
                let saved = w.project().region_automation(&selection.regions);
                return (!saved.is_empty()).then(|| (true, BTreeMap::new()));
            }
        };
        (!automation.is_empty()).then(|| w.session().automation_along(automation, targets, leaves))
    }
}

impl Timeline {
    pub(super) fn place(&mut self, placement: Placement, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
        let choice = match &placement {
            Placement::Paste { .. } if self.clipboard.cut => MoveAutomation::Always,
            _ => settings_window::move_automation(cx),
        };
        self.place_with(placement, choice, cx);
    }

    pub fn set_move_automation(&self, choice: MoveAutomation, cx: &mut Context<Self>) {
        if let Err(error) = settings_window::change_settings(cx, |s| s.move_automation = choice) {
            self.document.update(cx, |w, cx| w.complain(error, cx));
        }
    }

    pub fn place_with(
        &mut self,
        mut placement: Placement,
        choice: MoveAutomation,
        cx: &mut Context<Self>,
    ) -> Option<()> {
        let w = self.document.read(cx);
        if w.is_closed() {
            return None;
        }
        if let Some(error) = placement.missing(w.project()) {
            self.complain(error, cx);
            return None;
        }
        let copy_existing = if let Placement::Paste { at, targets, .. } = &mut placement {
            let copy_existing = self.clipboard.can_copy_existing(w.project());
            let start = match self.paste_start(w.project(), targets, *at, copy_existing) {
                Ok(start) => start,
                Err(error) => {
                    self.complain(error, cx);
                    return None;
                }
            };
            let by = start - *at;
            if by != 0 {
                *at += by;
                targets.iter_mut().for_each(|t| t.start += by);
                // A new destination needs its own automation decision.
                self.place(placement, cx);
                return None;
            }
            copy_existing
        } else {
            false
        };
        let automation = match choice {
            MoveAutomation::Never => None,
            _ => placement.automation(w, &self.clipboard),
        };
        if choice == MoveAutomation::Ask && matches!(automation, Some((true, _))) {
            self.dialog = Some(Dialog::Automation(placement, false));
            cx.notify();
            return None;
        }
        let with = automation.is_some();
        let (_, values) = automation.unwrap_or_default();
        let standing = |_: &Project, of| values.get(&of).copied();
        match placement {
            Placement::Regions {
                targets,
                track,
                copy,
                alias,
                mode,
            } => self.document.update(cx, |w, cx| {
                let (ids, skipped) = w.edit(cx, |e| {
                    if with {
                        e.drag_regions_with_automation(&targets, copy, alias, mode, &standing)
                    } else {
                        let ids = e.drag_regions(&targets, copy, alias, mode)?;
                        Ok((ids, vec![]))
                    }
                })?;
                w.select(Some(w.session().visible_parent(track, false)), ids, cx);
                left_behind(w, &targets, &skipped);
                Some(())
            }),
            Placement::Paste { targets, track, at } => {
                let (ids, step) = self.document.update(cx, |w, cx| {
                    let before = w.session().editor().history_len();
                    let (ids, skipped) = w.edit(cx, |e| {
                        paste(e, &self.clipboard, &targets, copy_existing, with, &standing)
                    })?;
                    w.select(Some(track), ids.clone(), cx);
                    left_behind(w, &targets, &skipped);
                    let editor = w.session().editor();
                    let change = editor.changes_since(before).next_back()?.id;
                    Some((ids, (editor.alternative(), change)))
                })?;
                self.pasted(ids, at, step, cx);
                Some(())
            }
            Placement::Cut(selection) => self.cut(selection, with, cx),
        }
    }

    fn cut(&mut self, selection: Selection, with: bool, cx: &mut Context<Self>) -> Option<()> {
        let ids = &selection.regions;
        let project = self.document.read(cx).project();
        let clips = ids.iter().filter_map(|&id| project.clip(id));
        let mut clipboard = Clipboard::regions(project, clips);
        clipboard.cut = true;
        if !with {
            clipboard.automation = Default::default();
        }
        self.document.update(cx, |w, cx| {
            let skipped = w.edit(cx, |e| {
                if !with {
                    return e.delete_clips(ids).map(|()| Vec::new());
                }
                e.group(n!("Cut Regions").0, |e| {
                    let skipped =
                        e.carry_automation(&clipboard.automation, &[], true, &|_, _| None)?;
                    e.delete_clips(ids)?;
                    Ok(skipped)
                })
            })?;
            left_behind(w, &[], &skipped);
            Some(())
        })?;
        self.copied(clipboard, selection, cx);
        Some(())
    }
}

fn paste(
    editor: &mut Editor,
    clipboard: &Clipboard,
    targets: &[ClipTarget],
    copy_existing: bool,
    with: bool,
    standing: &Standing,
) -> Result<(Vec<ClipId>, Vec<Automated>), EditError> {
    if !with {
        return clipboard
            .paste_at(editor, targets, copy_existing)
            .map(|ids| (ids, vec![]));
    }
    editor.group(n!("Paste Regions").0, |e| {
        let ids = clipboard.paste_at(e, targets, copy_existing)?;
        let pairs: Vec<_> = targets
            .iter()
            .zip(&ids)
            .map(|(t, &id)| (t.clip, id))
            .collect();
        let skipped = e.carry_automation(&clipboard.automation, &pairs, false, standing)?;
        Ok((ids, skipped))
    })
}

fn left_behind(w: &mut Workspace, targets: &[ClipTarget], skipped: &[Automated]) {
    if skipped.is_empty() {
        return;
    }
    let name = |&of: &Automated| match w.session().names_of(of) {
        Some((_, name)) => control_name(w.project(), of, name),
        None => t!("A control").into(),
    };
    let mut names: Vec<_> = skipped.iter().take(3).map(name).collect();
    if skipped.len() > 3 {
        names.push(t!("{more} more", more = skipped.len() - 3));
    }
    let names = words::listed(&names);
    let first = targets.first().map(|it| it.track);
    let is_one = targets.iter().all(|it| Some(it.track) == first);
    let track = first.filter(|_| is_one);
    let text = match track.and_then(|id| w.project().track(id)) {
        Some(track) => t!(
            skipped.len(),
            "{names} did not go along. {track} has no matching control that can take it."
                | "{names} did not go along. {track} has no matching control that can take them.",
            names,
            track = track.name
        ),
        None => t!("{names} did not go along.", names),
    };
    w.notices.tell(text);
}
