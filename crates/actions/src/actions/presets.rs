//! The sounds of the Wave Synth by name. The older instruments have a few that are in the code,
//! see `effects.rs`.

use std::path::Path;

use moss_project_model::{Slot, SlotId};
use moss_project_session::instrument_presets::{CATEGORIES, InstrumentPreset, load as load_into};
use moss_project_session::{AgentEdit, Session};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use super::effects::nearest;
use super::{Act, wave_synth};
use crate::{Problem, action_context::ActionContext, jobs::Work};

/// What needs the session. The files are no part of the song, so undo leaves them alone.
pub(crate) enum PresetWork {
    Save {
        slot: SlotId,
        name: String,
        category: &'static str,
        replace: bool,
    },
    Edit(EditPreset),
}

/// Save the sound of a Wave Synth as a preset, for all songs of the person. Send alone.
/// Undo does not take it back.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SavePreset {
    slot: String,
    name: String,
    /// Bass, Lead, Pad, Keys, Pluck, Strings, Brass, Bell, FX or Other.
    category: String,
    /// Take the place of the preset with this name. Ask the person first.
    #[serde(default)]
    replace: bool,
}
impl Act for SavePreset {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        *s.work = Some(Work::Preset(PresetWork::Save {
            slot: wave_synth::synth(s, &self.slot)?,
            name: self.name,
            category: category(&self.category)?,
            replace: self.replace,
        }));
        Ok(json!({}))
    }
}

/// Rename, star or delete a preset of the Wave Synth, as the person asks. Send alone.
/// Those that come with Moss can only have a star. Undo does not take it back.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct EditPreset {
    /// Name from read presets.
    preset: String,
    /// The new name. Songs keep the old one.
    name: Option<String>,
    starred: Option<bool>,
    /// Move its file to the Trash.
    #[serde(default)]
    delete: bool,
}
impl Act for EditPreset {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        if self.delete == (self.name.is_some() || self.starred.is_some()) {
            return Err(Problem::new(
                "Give name, starred or delete. Delete comes without the others.",
            ));
        }
        *s.work = Some(Work::Preset(PresetWork::Edit(self)));
        Ok(json!({}))
    }
}

impl PresetWork {
    /// `trash` gets the file of a deleted one.
    pub fn run(
        self,
        s: &mut Session,
        by: AgentEdit,
        trash: impl FnOnce(&Path) -> Result<(), String>,
        report: &mut Value,
    ) -> Result<(), Problem> {
        let presets = s.instrument_presets();
        match self {
            Self::Save {
                slot,
                name,
                category,
                replace,
            } => {
                if !replace && let Ok(old) = presets.named(name.trim()) {
                    return Err(Problem::new(format!(
                        r#"There is already a preset named “{}”. Choose another name, or ask the person and set "replace":true."#,
                        old.name
                    )));
                }
                let name = s.save_instrument_preset_for(slot, &name, category, replace, by)?;
                report["preset"] = json!(name);
            }
            Self::Edit(edit) => {
                let mut name = presets.named(edit.preset.trim())?.name;
                if edit.delete {
                    presets.delete(&name, trash)?;
                    report["deleted"] = json!(name);
                    return Ok(());
                }
                if let Some(new) = edit.name {
                    name = presets.rename(&name, &new)?;
                }
                if let Some(on) = edit.starred {
                    presets.star(&name, on)?;
                }
                report["preset"] = json!(name);
            }
        }
        Ok(())
    }
}

fn category(name: &str) -> Result<&'static str, Problem> {
    let known = CATEGORIES.iter();
    let mut known = known.filter(|it| it.eq_ignore_ascii_case(name.trim()));
    known.next().copied().ok_or_else(|| {
        let all = CATEGORIES.join(", ");
        Problem::new(format!("There is no category “{name}”. Choose {all}."))
    })
}

pub(super) fn load(s: &mut ActionContext, slot: SlotId, name: &str) -> Result<(), Problem> {
    let name = name.trim();
    let preset = s.presets.named(name).map_err(|error| {
        let names = s.presets.all().into_iter().map(|it| it.name);
        Problem::new(format!("{error} Try {}.", nearest(name, names)))
    })?;
    Ok(load_into(s.editor, slot, &preset)?)
}

/// For `read presets`.
pub(crate) fn rows(s: &Session, of: Option<&str>, words: &str) -> Result<Vec<Value>, Problem> {
    let of = of.map(category).transpose()?;
    let mut all = s.instrument_presets().all();
    all.retain(|it| of.is_none_or(|of| of == it.category()) && it.is_found(words, ""));
    let row = |it: &InstrumentPreset| {
        let mut row = json!({"name":it.name,"category":it.category()});
        if it.is_own() {
            row["own"] = json!(true);
        }
        if it.is_starred {
            row["starred"] = json!(true);
        }
        if let Err(why) = it.sound() {
            row["unusable"] = json!(why.to_string());
        }
        row
    };
    Ok(all.iter().map(row).collect())
}

/// The one that this slot got last, unless only somebody else has it.
pub(crate) fn preset_of(s: &Session, slot: &Slot) -> Option<InstrumentPreset> {
    let preset = s.instrument_presets().named(&slot.preset).ok()?;
    preset.sound().is_ok().then_some(preset)
}
