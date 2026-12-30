//! Whose plug-ins these are, and how they change hands.

use std::collections::{BTreeMap, BTreeSet};

use moss_project_model::{PersonId, Project, Slot, SlotId, TrackId};

use crate::session::job_edit;
use crate::sounds::still_looking_for;
use crate::state::Core;
use crate::{AgentEdit, PersonState, Session, SessionError};

impl Session {
    /// Makes plug-ins of other people mine, in one step, with what has to change
    /// hands together with them. All of it must be installed here.
    pub fn take_over_plugins(&mut self, wanted: &[SlotId]) -> Result<(), SessionError> {
        self.take_over_plugins_for(wanted, None)
    }

    pub fn take_over_plugins_for(
        &mut self,
        wanted: &[SlotId],
        by: Option<AgentEdit>,
    ) -> Result<(), SessionError> {
        let (project, editor) = (self.project(), self.editor());
        let is_installed = |slot: &Slot| {
            let plugin = slot.device.plugin();
            plugin.is_none() || self.core.plugins.is_installed(&slot.device)
        };
        let mut slots = Vec::new();
        for id in wanted {
            for slot in project.taken_with(*id) {
                if slot.device.needs_update() {
                    if slot.id != *id && slot.bypassed {
                        continue;
                    }
                    return Err(SessionError::Say(format!(
                        "“{}” needs a newer Moss.",
                        slot.device.name()
                    )));
                }
                let Some(owner) = editor.slot_locked_by(slot.id) else {
                    continue;
                };
                let name = slot.device.name();
                if !is_installed(slot) {
                    if slot.id != *id && slot.bypassed {
                        // Nobody hears it. It can stay where it is.
                        continue;
                    }
                    if self.core.plugins.is_searching(&slot.device) {
                        return Err(SessionError::Say(still_looking_for(name)));
                    }
                    return Err(SessionError::Say(match slot.id == *id {
                        true => format!(
                            "{name} is not installed on this {computer}. Install it, and start Moss again.",
                            computer = crate::computer!()
                        ),
                        false => format!(
                            "{name} on the same track is not installed on this {computer}. It would not \
                             be heard any more. Install it, or bypass it, and try again.",
                            computer = crate::computer!()
                        ),
                    }));
                }
                // In another alternative it is another recording.
                let records_it = |person: &PersonState| {
                    let recorded = [person.recording, person.also_recording];
                    person.id == owner
                        && person.alternative == Some(editor.alternative())
                        && recorded.contains(&Some(slot.track))
                };
                if let Some(person) = self.people().into_iter().find(records_it) {
                    let track = project.track(slot.track).map_or("", |track| &track.name);
                    return Err(SessionError::Say(format!(
                        "{} is recording on “{track}”. Wait until the recording is finished.",
                        person.name
                    )));
                }
                if !slots.contains(&slot.id) {
                    slots.push(slot.id);
                }
            }
        }
        let editor = &mut self.core.editor;
        let Some(by) = by else {
            return Ok(editor.take_over_slots(&slots)?);
        };
        Ok(job_edit(editor, Some(&by), &by.label, |editor| {
            editor.take_over_slots(&slots)
        })?)
    }
}

/// The plug-ins of one person, to find out later which somebody has taken over.
pub(crate) struct Belongings(BTreeSet<SlotId>);

impl Belongings {
    pub fn of_me(core: &Core) -> Self {
        let (project, me) = (core.editor.project(), core.editor.me());
        let mine = all_slots(project).filter(|slot| slot.owner == Some(me));
        Self(mine.map(|slot| slot.id).collect())
    }

    /// Says once for each track who has the plug-ins now.
    pub fn tell_what_is_gone(self, core: &mut Core) {
        let (project, me) = (core.editor.project(), core.editor.me());
        let mut gone: BTreeMap<(TrackId, PersonId), Vec<&Slot>> = BTreeMap::new();
        for slot in all_slots(project).filter(|slot| self.0.contains(&slot.id)) {
            if let Some(owner) = slot.owner.filter(|owner| *owner != me) {
                gone.entry((slot.track, owner)).or_default().push(slot);
            }
        }
        let notices: Vec<_> = (gone.into_iter())
            .map(|((track, owner), slots)| {
                let who = core.editor.name_of(owner);
                let track = project.track(track).map_or("", |track| &track.name);
                let names: Vec<_> = (slots.iter())
                    .map(|slot| format!("“{}”", slot.device.name()))
                    .collect();
                let what = match slots.iter().any(|slot| slot.device.is_instrument()) {
                    true => "The notes and settings are theirs to change now.",
                    false => "The settings are theirs to change now.",
                };
                let gone = format!("{who} has taken over {} on “{track}”.", names.join(", "));
                let back = "To take it back, click the plug-in in the channel strip, and choose \
                    Take Over.";
                format!("{gone} {what} {back}")
            })
            .collect();
        for notice in notices {
            core.notice(notice);
        }
    }
}

fn all_slots(project: &Project) -> impl Iterator<Item = &Slot> {
    let tracks = project.strips_in_order().into_iter();
    tracks.flat_map(|track| project.slots(track.id))
}
