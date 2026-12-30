//! The bands of an EQ.

use std::collections::BTreeMap;

use moss_project_model::Device;
use moss_project_session::eq_bands::take_band;
use moss_project_session::{Effect, EqBand, EqChannels, EqType};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::effects::{Knobs, knob, plain, title};
use super::{Act, Action, action};
use crate::action_context::ActionContext;
use crate::jobs::Work;
use crate::{Problem, short_ids::Thing};

pub(super) const ACTIONS: &[Action] = &[
    action::<AddBand>(
        "add_eq_band",
        "Effects",
        r#"{"slot":"s6","knobs":{"Type":"Notch","Frequency":"50 Hz","Q":30}}"#,
    ),
    action::<FromSound>(
        "set_threshold_from_sound",
        "Effects",
        r#"{"slot":"s6","band":3}"#,
    ),
];

/// Add a bell, shelf, cut, notch or tilt to an EQ. It takes a band that changes nothing and
/// that no curve moves, if it can one that nobody has set. Returns its number and its knobs.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct AddBand {
    slot: String,
    /// As in read knobs, but without the band: Type (Bell if you leave it out), Frequency, Gain, Q, Slope for a cut, Channels, and Range, Threshold, Attack and Release for a band that follows the sound.
    knobs: Knobs,
}
impl Act for AddBand {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let slot = s.slot(&self.slot)?;
        let (id, device) = (slot.id, slot.device.clone());
        check_eq(&device)?;
        // Every band has the same knobs, so one of them can read the numbers.
        let read = EqBand::of(3);
        let short = |why: Problem| Problem {
            text: why.text.replace("Band 3 ", ""),
            ..why
        };
        if self.knobs.is_empty() {
            return Err(Problem::new(
                "Give the knobs of the new band, at least its Frequency and what it does there.",
            ));
        }
        let mut wanted = Vec::new();
        let mut seen = BTreeMap::new();
        for (name, value) in &self.knobs {
            let p = knob(&device, &format!("Band 3 {name}")).map_err(short)?;
            if let Some(other) = seen.insert(p.id, name) {
                return Err(Problem::new(format!(
                    "“{other}” and “{name}” are the same knob. Give it once."
                )));
            }
            let place = read.ids().iter().position(|id| *id == p.id);
            wanted.push((place, plain(&device, p, value).map_err(short)?));
        }
        let given = |id| {
            let place = read.ids().iter().position(|it| *it == id);
            let it = wanted.iter().find(|(it, _)| *it == place);
            it.map_or(0., |(_, value)| *value)
        };
        let kind = EqType::of(given(read.kind));
        let channels = EqChannels::of(given(read.channels));
        let band = take_band(s.editor, id, kind, channels, |band| {
            let numbers = wanted.iter();
            numbers
                .filter_map(|(place, value)| Some((band.ids()[(*place)?], *value)))
                .collect()
        })?;
        let slot = s.slot(&self.slot)?;
        let knobs: Map<_, _> = (EqBand::of(band).ids().iter())
            .filter_map(|id| Some((Effect::Eq.parameter(*id)?, slot.knobs.get(id)?)))
            .map(|(p, value)| (title(p), json!(p.text(*value))))
            .collect();
        Ok(json!({"slot":s.name_of(Thing::Slot(id)),"band":band,"knobs":knobs}))
    }
}

fn check_eq(device: &Device) -> Result<(), Problem> {
    let is_eq = |it: &moss_project_model::BuiltIn| it.effect == Effect::Eq.number();
    match device.built_in().is_some_and(is_eq) {
        true => Ok(()),
        false => Err(Problem::new("Choose the slot of an EQ.")),
    }
}

/// Listen to a band of an EQ for 3 seconds of the song, then set its Threshold so that the
/// loudest moment moves the band by its whole Range. Set the Range first. The song must play
/// a part where the band has something to do. Send alone and poll job.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct FromSound {
    slot: String,
    #[schemars(range(min = 1, max = 8))]
    band: u16,
}
impl Act for FromSound {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let slot = s.slot(&self.slot)?;
        check_eq(&slot.device)?;
        let id = slot.id;
        if !(1..=8).contains(&self.band) {
            return Err(Problem::new("Choose a band from 1 to 8."));
        }
        let range = EqBand::of(self.band).range;
        if slot.knobs.get(&range).is_none_or(|range| *range == 0.) {
            return Err(Problem::new(format!(
                "Give Band {} a Range first. Without one it does not follow the sound.",
                self.band
            )));
        }
        *s.work = Some(Work::Threshold(id, self.band));
        Ok(json!({"queued":true}))
    }
}
