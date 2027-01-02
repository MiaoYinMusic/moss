//! Hearing a preset without loading it, on this computer only.
//!
//! Each edit goes into the history that all share. So a preset that somebody tries is none: only
//! what plays here takes its settings from [`Core::slot_heard`]. Agents, exports, frozen tracks
//! and the others have the slot of the song until the preset is kept.

use std::borrow::Cow;

use moss_project_model::{EditError, Editor, Project, Slot, SlotId};

use crate::instrument_presets::{InstrumentPreset, load};
use crate::state::Core;
use crate::{Session, SessionError};

pub(crate) struct Tried {
    preset: InstrumentPreset,
    /// As the slot would be with it.
    heard: Slot,
    /// The slot of the song and what its bus asked for, when `heard` was made.
    from: Slot,
    fitted: Vec<(u16, Option<f64>)>,
}

fn preview(
    editor: &mut Editor,
    slot: SlotId,
    preset: &InstrumentPreset,
) -> Result<Tried, SessionError> {
    let mut problem = None;
    let project = editor.preview(|editor| match load(editor, slot, preset) {
        Ok(()) => Ok(()),
        Err(error) => {
            problem = Some(error);
            // Only ends the preview. The reason is in `problem`.
            Err(EditError::NoSuchSlot(slot))
        }
    });
    if let Some(error) = problem {
        return Err(error);
    }
    let (project, _) = project?;
    let heard = project.slot(slot).ok_or(EditError::NoSuchSlot(slot))?;
    let song = editor.project();
    let from = song.slot(slot).ok_or(EditError::NoSuchSlot(slot))?;
    Ok(Tried {
        preset: preset.clone(),
        heard: heard.clone(),
        from: from.clone(),
        fitted: InstrumentPreset::fitted(song, from),
    })
}

impl Core {
    fn tried_slot(&self, id: SlotId) -> Option<&Slot> {
        let tried = self.tried.as_ref().filter(|tried| tried.heard.id == id)?;
        Some(&tried.heard)
    }

    /// With the settings of the preset that somebody tries, else as in the song.
    pub fn slot_heard(&self, id: SlotId) -> Option<&Slot> {
        let slot = self.editor.project().slot(id)?;
        Some(self.tried_slot(id).unwrap_or(slot))
    }
}

impl Session {
    /// The slot as it sounds locally, before any hand or automation curve moves it.
    pub fn slot_heard(&self, id: SlotId) -> Option<&Slot> {
        self.core.slot_heard(id)
    }

    /// The slot whose preset is being tried on this computer.
    pub fn slot_tried(&self) -> Option<SlotId> {
        self.core.tried.as_ref().map(|tried| tried.heard.id)
    }

    /// Lets this computer hear a preset in a slot. `None` gives it up, if it is tried there.
    /// Trying another slot keeps the one before.
    pub fn try_preset(
        &mut self,
        slot: SlotId,
        preset: Option<&InstrumentPreset>,
    ) -> Result<(), SessionError> {
        let current = self.slot_tried();
        let Some(preset) = preset else {
            if current == Some(slot) {
                self.replace_trial(None);
            }
            return Ok(());
        };
        // Check the new preset before keeping the old one, so a refusal leaves it in place.
        let tried = preview(&mut self.core.editor, slot, preset)?;
        if current.is_some_and(|id| id != slot) {
            self.keep_tried()?;
        }
        self.replace_trial(Some(tried));
        Ok(())
    }

    /// Loads the preset that is tried into the song, as one step of the history.
    pub fn keep_tried(&mut self) -> Result<(), SessionError> {
        match self.replace_trial(None) {
            Some(tried) => self.load_instrument_preset(tried.heard.id, &tried.preset),
            None => Ok(()),
        }
    }

    /// The file of the preset in this slot has another name now. If it is only tried, the trial has
    /// that name, and its sound stays, also if somebody has changed the file meanwhile.
    pub fn follow_renamed_preset(&mut self, slot: SlotId, name: &str) -> Result<(), SessionError> {
        if let Some(tried) = (self.core.tried.as_mut()).filter(|tried| tried.heard.id == slot) {
            tried.preset.name = name.to_owned();
            tried.heard.preset = name.to_owned();
            return Ok(());
        }
        self.keep_tried()?;
        self.edit(|e| e.name_preset(slot, name))?;
        Ok(())
    }

    /// The song or its slot can be different now. The trial goes on over that, or ends if the
    /// preset cannot be loaded there any more.
    pub(crate) fn refresh_tried(&mut self, project_changed: bool) {
        let Some(tried) = &self.core.tried else {
            return;
        };
        let editor = &mut self.core.editor;
        let project = editor.project();
        let id = tried.heard.id;
        let current = project
            .slot(id)
            .filter(|slot| project.track(slot.track).is_some());
        let next = match current {
            Some(slot) if !editor.is_frozen(slot.track) && editor.slot_locked_by(id).is_none() => {
                // Changing what feeds a bus can change the fit without changing the slot.
                if slot == &tried.from
                    && (!project_changed || InstrumentPreset::fitted(project, slot) == tried.fitted)
                {
                    return;
                }
                // Like recording's take preview, this rolls back before the next part of tick.
                preview(editor, id, &tried.preset).ok()
            }
            _ => None,
        };
        self.replace_trial(next);
    }

    fn replace_trial(&mut self, next: Option<Tried>) -> Option<Tried> {
        let before = std::mem::replace(&mut self.core.tried, next);
        let after = self
            .core
            .tried
            .as_ref()
            .map(|it| (it.heard.id, it.heard.track));
        if let Some(old) = &before
            && after.is_none_or(|(_, track)| track != old.heard.track)
        {
            self.tried_changed(old.heard.id, old.heard.track);
        }
        if let Some((slot, track)) = after {
            self.tried_changed(slot, track);
        }
        before
    }

    /// What this computer plays instead of the song: gains in a hand and the preset on trial.
    pub(crate) fn playback_project<'a>(
        &self,
        mut project: Cow<'a, Project>,
        include_gains: bool,
    ) -> Cow<'a, Project> {
        if include_gains && !self.held_gains.is_empty() {
            project = Cow::Owned(project.with_clip_gains(&self.held_gains));
        }
        if let Some(tried) = &self.core.tried {
            project = Cow::Owned(project.into_owned().with_slot(&tried.heard));
        }
        project
    }
}
