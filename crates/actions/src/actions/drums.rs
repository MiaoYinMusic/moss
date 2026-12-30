//! What only Drums have: a pad gets another sound with all its knobs.

use moss_effects::Parameter;
use moss_project_model::{Automated, SlotId};
use moss_project_session::drums::{PadSource, knobs_of_pad, set_pad};
use moss_project_session::{Instrument, PADS, Session};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::effects::{one, title};
use super::{Act, Action, action};
use crate::{Problem, action_context::ActionContext, short_ids::Thing};

pub(super) const ACTIONS: &[Action] = &[action::<SetPad>(
    "set_pad",
    "Drums",
    r#"{"slot":"s6","pad":"Snare","kit":"Long Low"}"#,
)];

/// Give one pad of Drums another sound with all its knobs, from Tune to Choke. The other pads and the knobs of the whole kit stay.
/// Take it from a kit in read presets, or without kit from another pad of this slot.
/// Curves stay and win over the knobs, so automated lists those of this pad. For single knobs, also Sound, use set_effect.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SetPad {
    slot: String,
    /// The pad to change, e.g. Snare or Closed Hat, as in read strip.
    pad: String,
    /// A kit from read presets. Studio has each pad as in new Drums.
    kit: Option<String>,
    /// The pad to take it from. The same pad of the kit if left out.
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

/// Whether a knob stands somewhere else than in a new device.
pub(super) fn is_turned(s: &ActionContext, id: SlotId, knob: &Parameter) -> bool {
    Session::knob_in(s.project(), id, knob.id, None).is_some_and(|it| it != knob.default)
}

fn pad(name: &str) -> Result<usize, Problem> {
    find("Drums have no pad", name, &PADS.map(|pad| pad.1))
}

fn kit(name: &str) -> Result<usize, Problem> {
    find("There is no kit", name, &Instrument::Drums.presets())
}

/// There are so few that the answer names them all: the nearest of “Hi-Hat” is “High Tom”.
fn find(what: &str, name: &str, all: &[&str]) -> Result<usize, Problem> {
    let mut names = all.iter();
    let found = names.position(|it| it.eq_ignore_ascii_case(name.trim()));
    found.ok_or_else(|| {
        let names = all.join(", ");
        Problem::new(format!("{what} “{name}”. There are: {names}."))
    })
}
