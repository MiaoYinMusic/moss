//! Drum names for notes, pad sounds and knob groups.

use moss_project_model::{Automated, Device};
use moss_project_session::drums::{PadSource, knobs_of_pad, set_pad};
use moss_project_session::{FactoryDevice, Instrument, PADS};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::effects::{is_turned, one, title};
use super::{Act, Action, action};
use crate::{Problem, action_context::ActionContext, short_ids::Thing};

pub(super) const ACTIONS: &[Action] = &[action::<SetPad>(
    "set_pad",
    "Drums",
    r#"{"slot":"s9","pad":"Snare","kit":"Long Low"}"#,
)];

/// Give one pad of Drums another sound with all its knobs, from Tune to Choke. The other pads and the knobs of the whole kit stay.
/// Take it from a factory kit in read presets, or without kit from another pad of this slot.
/// Curves stay and win over the knobs, so automated lists those of this pad. For single knobs, also Sound, use set_effect.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SetPad {
    slot: String,
    /// The pad to change, e.g. Closed Hat or hat. Use the same names as in add_notes on Drums.
    pad: String,
    /// A factory kit from read presets. Studio has each pad as in new Drums.
    kit: Option<String>,
    /// The pad to take it from, using the same names as pad. The same pad of the kit if left out.
    from: Option<String>,
}

impl Act for SetPad {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let id = s.slot(&self.slot)?.id;
        let to = pad(&self.pad)?;
        let other = self.from.as_deref().map(pad).transpose()?;
        let from = match (&self.kit, other) {
            (Some(name), other) => PadSource::Kit {
                kit: kit(name)?,
                pad: other.unwrap_or(to),
            },
            (None, Some(other)) if other != to => PadSource::Pad(other),
            _ => return Err(Problem::new("Give kit, or another pad in from.")),
        };
        set_pad(s.editor, id, to, from)?;

        let knobs = knobs_of_pad(to).map(|knob| Instrument::Drums.parameter(knob));
        let (mut changed, mut automated) = (Map::new(), vec![]);
        for knob in knobs.into_iter().flatten() {
            if s.project()
                .heard_curve(Automated::Knob(id, knob.id))
                .is_some()
            {
                automated.push(title(knob));
            }
            if knob.name == "Sound" || is_turned(s, id, knob) {
                changed.insert(title(knob), one(s, id, knob));
            }
        }
        let mut result = json!({
            "slot": s.name_of(Thing::Slot(id)),
            "pad": PADS[to].1,
            "knobs": changed,
            "knobs_are": "Sound, and what differs from the default.",
        });
        if !automated.is_empty() {
            result["automated"] = json!(automated);
        }
        Ok(result)
    }
}

fn pad(name: &str) -> Result<usize, Problem> {
    named_pad(name).ok_or_else(|| not_found("Drums have no pad", name, &PADS.map(|pad| pad.1)))
}

fn kit(name: &str) -> Result<usize, Problem> {
    let kits = Instrument::Drums.presets();
    kits.iter()
        .position(|kit| kit.eq_ignore_ascii_case(name.trim()))
        .ok_or_else(|| not_found("There is no kit", name, &kits))
}

/// There are so few that the answer names them all: the nearest of “Hi-Hat” is “High Tom”.
fn not_found(what: &str, name: &str, all: &[&str]) -> Problem {
    let names = all.join(", ");
    Problem::new(format!("{what} “{name}”. There are: {names}."))
}

pub(crate) fn is_built_in(device: &Device) -> bool {
    FactoryDevice::of(device) == Some(FactoryDevice::Instrument(Instrument::Drums))
}

pub(crate) fn named_pad(name: &str) -> Option<usize> {
    Instrument::drum_pad(drum_key(&normalize(name), true)?)
}

pub(super) fn note_key(name: &str, built_in: bool) -> Result<u8, Problem> {
    let normalized = normalize(name);
    let key = drum_key(&normalized, built_in).ok_or_else(|| {
        Problem::new(format!(
            "unknown drum {normalized}. Try kick, snare, clap, closed hat, open hat, crash or ride"
        ))
    })?;
    if built_in && Instrument::drum_pad(key).is_none() {
        return Err(Problem::new(format!(
            "Drums has no {name} pad. Read strip and use one of its pads."
        )));
    }
    Ok(key)
}

fn normalize(name: &str) -> String {
    name.trim().to_lowercase().replace('-', " ")
}

fn drum_key(name: &str, built_in: bool) -> Option<u8> {
    // The built-in Low Tom pad is 41. General MIDI calls 45 Low Tom.
    let pad = PADS
        .iter()
        .find(|(_, pad)| pad.eq_ignore_ascii_case(name))
        .map(|&(key, _)| key);
    if built_in && pad.is_some() {
        return pad;
    }
    // General MIDI percussion, keys 35 through 81, with the shorter spellings.
    const NAMES: &[&[&str]] = &[
        &["acoustic bass drum"],
        &["bass drum 1", "bass drum"],
        &["side stick", "sidestick"],
        &["acoustic snare"],
        &["hand clap", "handclap"],
        &["electric snare"],
        &["low floor tom"],
        &["closed hi hat", "closed hihat", "hat"],
        &["high floor tom"],
        &["pedal hi hat", "pedal hihat"],
        &["low tom"],
        &["open hi hat", "open hihat"],
        &["low mid tom"],
        &["hi mid tom", "high mid tom"],
        &["crash cymbal 1"],
        &["high tom"],
        &["ride cymbal 1"],
        &["chinese cymbal"],
        &["ride bell"],
        &["tambourine"],
        &["splash cymbal", "splash"],
        &["cowbell"],
        &["crash cymbal 2", "crash 2"],
        &["vibraslap", "vibra slap"],
        &["ride cymbal 2", "ride 2"],
        &["hi bongo", "high bongo"],
        &["low bongo"],
        &["mute hi conga", "mute high conga"],
        &["open hi conga", "open high conga"],
        &["low conga"],
        &["high timbale", "hi timbale"],
        &["low timbale"],
        &["high agogo", "hi agogo"],
        &["low agogo"],
        &["cabasa"],
        &["maracas"],
        &["short whistle"],
        &["long whistle"],
        &["short guiro"],
        &["long guiro"],
        &["claves"],
        &["hi wood block", "high wood block"],
        &["low wood block"],
        &["mute cuica"],
        &["open cuica"],
        &["mute triangle"],
        &["open triangle"],
    ];
    NAMES
        .iter()
        .position(|names| names.contains(&name))
        .map(|i| 35 + i as u8)
        .or(pad)
}
