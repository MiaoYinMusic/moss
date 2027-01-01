//! Read and change the presets of Moss’s own devices.

use std::path::Path;

use moss_project_model::{Project, Slot, SlotId};
use moss_project_session::instrument_presets::{InstrumentPreset, PresetsOfSlots, device_at};
use moss_project_session::{AgentEdit, FactoryDevice, Session};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use super::effects::{OLD_PRESETS, nearest};
use super::{Act, Action, action};
use crate::{Problem, action_context::ActionContext, jobs::Work};

const GROUP: &str = "Presets";
pub(super) const ACTIONS: &[Action] = &[
    action::<SavePreset>(
        "save_preset",
        GROUP,
        r#"{"slot":"s1","name":"Close Voice","good_for":"Quiet verses"}"#,
    ),
    action::<EditPreset>(
        "edit_preset",
        GROUP,
        r#"{"device":"Compressor","preset":"Close Voice","starred":true}"#,
    ),
];

/// What needs the session. The files are no part of the song, so undo leaves them alone.
pub(crate) enum PresetWork {
    Save {
        slot: SlotId,
        name: String,
        category: &'static str,
        good_for: Option<String>,
        replace: bool,
    },
    Edit(EditPreset),
}

/// Save the sound of a built-in device as a preset, for all songs of the person. Send alone.
/// Undo does not take it back.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SavePreset {
    slot: String,
    name: String,
    /// Only for an instrument whose presets have categories, which needs one from read presets.
    category: Option<String>,
    /// What it is good for, in a few words.
    good_for: Option<String>,
    /// Take the place of the preset with this name. Ask the person first.
    #[serde(default)]
    replace: bool,
}
impl Act for SavePreset {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let slot = s.slot(&self.slot)?.id;
        let device = device_at(s.project(), slot)?;
        let known = device.categories();
        let given = self.category.as_deref().unwrap_or_default().trim();
        // Those that come with Moss can have a group, which their rows call category.
        if known.is_empty() && !given.is_empty() {
            let name = device.name();
            return Err(Problem::new(format!(
                "Presets that you save for {name} have no category. Leave it out."
            )));
        }
        let category = category_of(known, Some(given))?;
        *s.work = Some(Work::Preset(PresetWork::Save {
            slot,
            name: self.name,
            category,
            good_for: self.good_for,
            replace: self.replace,
        }));
        Ok(json!({}))
    }
}

/// Rename, star or delete a preset of a built-in device, as the person asks. Send alone.
/// Those that come with Moss can only have a star. Undo does not take it back.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct EditPreset {
    /// Name from read presets.
    preset: String,
    /// Built-in device name.
    device: String,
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
                good_for,
                replace,
            } => {
                let device = device_at(s.project(), slot)?;
                if !replace && let Some(old) = presets.in_the_way(device, name.trim()) {
                    old.sound()?;
                    return Err(Problem::new(format!(
                        r#"There is already a preset named “{}”. Choose another name, or ask the person and set "replace":true."#,
                        old.name
                    )));
                }
                let name = s.save_instrument_preset_for(
                    slot,
                    &name,
                    category,
                    good_for.as_deref(),
                    replace,
                    by,
                )?;
                report["preset"] = json!(name);
            }
            Self::Edit(edit) => {
                let device = edit.device.trim();
                let device = FactoryDevice::named(device).ok_or_else(|| {
                    let names = FactoryDevice::known().map(|it| it.name().to_owned());
                    Problem::new(format!(
                        "There is no device “{device}”. Try {}.",
                        nearest(device, names)
                    ))
                })?;
                let mut name = presets.named(device, edit.preset.trim())?.name;
                if edit.delete {
                    presets.delete(device, &name, trash)?;
                    report["deleted"] = json!(name);
                    return Ok(());
                }
                if let Some(new) = edit.name {
                    name = presets.rename_and_star(device, &name, &new, edit.starred)?;
                } else if let Some(on) = edit.starred {
                    presets.star(device, &name, on)?;
                }
                report["preset"] = json!(name);
            }
        }
        Ok(())
    }
}

fn category_of<'a>(known: &[&'a str], category: Option<&str>) -> Result<&'a str, Problem> {
    let name = category.unwrap_or_default().trim();
    if known.is_empty() {
        if name.is_empty() {
            return Ok("");
        }
        return Err(Problem::new("These presets have no categories."));
    }
    known
        .iter()
        .copied()
        .find(|it| it.eq_ignore_ascii_case(name))
        .ok_or_else(|| {
            let all = known.join(", ");
            if name.is_empty() {
                Problem::new(format!("Choose a category for the preset. Choose {all}."))
            } else {
                Problem::new(format!("There is no category “{name}”. Choose {all}."))
            }
        })
}

/// The one with this name for the device in a slot, or with the name that it had up to 0.2.13.
pub(super) fn find(
    s: &ActionContext,
    slot: SlotId,
    name: &str,
) -> Result<InstrumentPreset, Problem> {
    let device = device_at(s.project(), slot)?;
    let name = name.trim();
    let mut old = OLD_PRESETS.iter();
    let new = old.find(|(old, _)| old.eq_ignore_ascii_case(name));
    s.presets.named(device, name).or_else(|error| {
        if let Some(preset) = new.and_then(|(_, new)| s.presets.named(device, new).ok()) {
            return Ok(preset);
        }
        let names = s.presets.all(device);
        if names.is_empty() {
            return Err(Problem::new(format!("{} has no presets.", device.name())));
        }
        let names = names.into_iter().map(|it| it.name);
        Err(Problem::new(format!(
            "{error} Try {}.",
            nearest(name, names)
        )))
    })
}

/// For `read presets`.
pub(crate) fn rows(
    s: &Session,
    device: FactoryDevice,
    category: Option<&str>,
    words: &str,
) -> Result<Vec<Value>, Problem> {
    let mut all = s.instrument_presets().all(device);
    // The categories of the device, or the groups of its factory presets.
    let mut known = Vec::new();
    for name in all.iter().map(InstrumentPreset::category) {
        if !name.is_empty() && !known.contains(&name) {
            known.push(name);
        }
    }
    let of = category.map(|it| category_of(&known, Some(it)));
    let of = of.transpose()?.map(str::to_owned);
    all.retain(|it| of.as_deref().is_none_or(|of| of == it.category()) && it.is_found(words, ""));
    let row = |it: &InstrumentPreset| {
        let mut row = json!({"name":it.name});
        if !it.category().is_empty() {
            row["category"] = json!(it.category());
        }
        if !it.good_for().is_empty() {
            row["good_for"] = json!(it.good_for());
        }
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

/// Which preset a slot has by its name in the song, and whether a knob has been turned since.
pub(crate) fn describe<'a>(
    project: &Project,
    presets: &'a PresetsOfSlots,
    slot: &Slot,
    item: &mut Value,
) -> Option<&'a InstrumentPreset> {
    if slot.preset.is_empty() {
        return None;
    }
    let Some((preset, is_edited)) = presets.of(project, slot) else {
        item["preset"] = json!(slot.preset);
        item["preset_note"] = json!(
            "This preset is not here or cannot be read, so compare with the defaults and not with it."
        );
        return None;
    };
    item["preset"] = json!(preset.name);
    if is_edited {
        item["edited"] = json!(true);
    }
    Some(preset)
}
