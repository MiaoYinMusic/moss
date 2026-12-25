//! A drop or command can wait for an answer. Keep the places, but read the
//! song again when the answer comes. Only the clipboard keeps the old curves.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::Context;
use moss_project_model::{
    Automated, ClipId, ClipTarget, DragMode, EditError, Editor, Project, Ticks, TrackId,
};

use super::Timeline;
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
        clipboard: Rc<Clipboard>,
        targets: Vec<ClipTarget>,
        track: TrackId,
        at: Ticks,
    },
    Cut(Selection),
}

impl Placement {
    pub fn question(&self) -> (&'static str, usize) {
        match self {
            Self::Regions { copy, targets, .. } => {
                (if *copy { "Copy" } else { "Move" }, targets.len())
            }
            Self::Paste { targets, .. } => ("Copy", targets.len()),
            Self::Cut(selection) => ("Cut", selection.regions.len()),
        }
    }

    pub(super) fn is_in(&self, project: &Project) -> bool {
        match self {
            Self::Regions { targets, .. } => targets
                .iter()
                .all(|t| project.clip(t.clip).is_some() && project.track(t.track).is_some()),
            Self::Paste { track, targets, .. } => {
                project.track(*track).is_some()
                    && targets.iter().all(|t| project.track(t.track).is_some())
            }
            Self::Cut(selection) => selection
                .regions
                .iter()
                .all(|&id| project.clip(id).is_some()),
        }
    }

    /// An empty map can still mean a whole ride. Most controls are known
    /// to the model, so there is no need to look them up in the session.
    fn automation(&self, w: &Workspace) -> Option<(bool, BTreeMap<Automated, f64>)> {
        let saved;
        let (automation, targets, leaves) = match self {
            Self::Regions { targets, copy, .. } => {
                let ids: Vec<_> = targets.iter().map(|t| t.clip).collect();
                saved = w.project().region_automation(&ids);
                (&saved, targets, !*copy)
            }
            Self::Paste {
                clipboard, targets, ..
            } => (&clipboard.automation, targets, false),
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
            Placement::Paste { clipboard, .. } if clipboard.cut => MoveAutomation::Always,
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
        placement: Placement,
        choice: MoveAutomation,
        cx: &mut Context<Self>,
    ) -> Option<()> {
        let w = self.document.read(cx);
        if w.is_closed() || !placement.is_in(w.project()) {
            return None;
        }
        if let Placement::Paste { track, at, .. } = &placement
            && self.paste_start(w.project(), *track, *at) != *at
        {
            self.paste(cx);
            return None;
        }
        let automation = match choice {
            MoveAutomation::Never => None,
            _ => placement.automation(w),
        };
        if choice == MoveAutomation::Ask && matches!(automation, Some((true, _))) {
            self.dialog = Some(Dialog::Automation(placement, false));
            cx.notify();
            return None;
        }
        let with = automation.is_some();
        let (_, values) = automation.unwrap_or_default();
        let standing = |of| values.get(&of).copied();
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
            Placement::Paste {
                clipboard,
                targets,
                track,
                at,
            } => {
                let ids = self.document.update(cx, |w, cx| {
                    let (ids, skipped) =
                        w.edit(cx, |e| paste(e, &clipboard, &targets, with, &standing))?;
                    w.select(Some(track), ids.clone(), cx);
                    left_behind(w, &targets, &skipped);
                    Some(ids)
                })?;
                self.pasted(ids, track, at, cx);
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
                e.group("Cut Regions", |e| {
                    let skipped =
                        e.carry_automation(&clipboard.automation, &[], true, &|_| None)?;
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
    with: bool,
    standing: &dyn Fn(Automated) -> Option<f64>,
) -> Result<(Vec<ClipId>, Vec<Automated>), EditError> {
    if !with {
        return clipboard.paste_at(editor, targets).map(|ids| (ids, vec![]));
    }
    editor.group("Paste Regions", |e| {
        let ids = clipboard.paste_at(e, targets)?;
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
    let mut names: Vec<_> = skipped
        .iter()
        .take(3)
        .map(|&of| {
            w.session()
                .names_of(of)
                .map_or_else(|| "A control".into(), |(_, name)| name)
        })
        .collect();
    let last = if skipped.len() > 3 {
        format!("{} more", skipped.len() - 3)
    } else {
        names.pop().unwrap()
    };
    let what = if names.is_empty() {
        last
    } else {
        format!("{} and {last}", names.join(", "))
    };
    let mut text = format!("{what} did not go along.");
    if let Some(first) = targets.first()
        && targets.iter().all(|t| t.track == first.track)
        && let Some(track) = w.project().track(first.track)
    {
        text.push_str(&format!(
            " {} has nothing to put this automation on.",
            track.name
        ));
    }
    w.notices.tell(text);
}
