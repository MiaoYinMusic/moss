//! The knobs of several effects at once. Most of them stay where they were, so only
//! those that somebody has turned are worth reading.

use std::collections::BTreeSet;

use moss_project_model::{Automated, MidiEffect, Slot, SlotId};
use moss_project_session::instrument_presets::PresetsOfSlots;
use moss_project_session::{
    FactoryDevice, Session, SlotStatus,
    wave_synth::{is_off_point, is_wave_synth},
};
use serde_json::{Map, Value, json};

use crate::Problem;
use crate::actions::effects::{param_name, pattern, somebody_elses, title};
use crate::actions::presets;
use crate::actions::wave_synth::describe;
use crate::short_ids::{ShortIds, Thing};

/// Turned knobs of one plug-in. Some hundred of them are a sound that a person has
/// chosen, and nobody reads it knob by knob.
const KNOBS: usize = 100;

pub(super) fn read(s: &Session, names: &mut ShortIds, q: &super::Query) -> Result<Value, Problem> {
    let p = s.project();
    let slots: Vec<SlotId> = match (&q.slots, &q.track) {
        (Some(slots), None) if q.slot.is_none() => {
            let slot = |name: &String| match names.resolve(p, name)? {
                Some(Thing::Slot(id)) => Ok(id),
                _ => Err(Problem::new(format!(
                    "Give current slots such as s1. There is no slot “{name}”."
                ))),
            };
            slots.iter().map(slot).collect::<Result<_, _>>()?
        }
        (None, Some(track)) => {
            let track = names.track(p, track)?.id;
            let slots = p.midi_slots(track).iter().chain(p.slots(track));
            slots.map(|slot| slot.id).collect()
        }
        _ => return Err(Problem::new("For knobs give one of slot, slots or track.")),
    };
    let skip = q.skip;
    let found = slots.iter().filter_map(|&id| p.slot(id));
    let presets = PresetsOfSlots::new(s.instrument_presets());
    let items = (found.skip(skip).take(super::MOST))
        .map(|slot| one(s, &presets, names, slot))
        .collect::<Result<Vec<_>, _>>()?;
    let more = slots.len().saturating_sub(skip.saturating_add(super::MOST));
    Ok(json!({
        "items": items,
        "more": more,
        "knobs_are": "Settings to apply over the default or the named preset. Those in automated follow a curve.",
    }))
}

fn one(
    s: &Session,
    known: &PresetsOfSlots,
    names: &mut ShortIds,
    slot: &Slot,
) -> Result<Value, Problem> {
    let mut item = json!({"slot":names.of(Thing::Slot(slot.id)), "name":slot.device.name()});
    if let Some(id) = slot.side_chain {
        item["side_chain"] = json!(names.of(Thing::Track(id)));
    }
    if slot.bypassed {
        item["bypassed"] = json!(true);
    }
    let mut knobs = Map::new();
    let mut automated = Vec::new();
    let curves: BTreeSet<_> = s.project().automated(slot.track).into_iter().collect();
    if let Some(device) = FactoryDevice::of(&slot.device) {
        let parameters = device.parameters();
        let value = |id, default| slot.knobs.get(&id).copied().unwrap_or(default);
        let turned = |from: &[(u16, f64)]| {
            (parameters.iter())
                .filter(|k| {
                    let preset = from.iter().find(|(id, _)| *id == k.id);
                    let before = preset.map_or(k.default, |(_, v)| *v);
                    (value(k.id, k.default) - before).abs() > 1e-6
                })
                .collect::<Vec<_>>()
        };
        let project = s.project();
        let (mut shown, mut drawn) = (turned(&[]), pattern(slot, &[]));
        if let Some(preset) = presets::describe(project, known, slot, &mut item) {
            let from = preset.knobs_in(project, slot);
            (shown, drawn) = (turned(&from), pattern(slot, &from));
        } else if slot.preset.is_empty() && !is_wave_synth(&slot.device) {
            // Nobody has written down which preset was loaded. The one with the fewest turned
            // knobs describes the sound in the fewest words. A drawn lane counts as one. For a
            // single knob, its value says more than a name.
            let words = |shown: &[_], drawn: &Option<Value>| {
                let lanes = drawn.as_ref().and_then(Value::as_object);
                shown.len() + lanes.map_or(0, Map::len)
            };
            let most = words(&shown, &drawn).saturating_sub(1);
            // An agent that loads the name gets a file of this person with it, if there is one.
            for preset in known.all(device).iter().filter(|it| !it.is_own()) {
                let from = preset.knobs_in(project, slot);
                let (others, lanes) = (turned(&from), pattern(slot, &from));
                if words(&others, &lanes) < words(&shown, &drawn).min(most) {
                    item["preset"] = json!(preset.name);
                    (shown, drawn) = (others, lanes);
                }
            }
        }
        if let Some(drawn) = drawn {
            item["pattern"] = drawn;
        }
        for k in parameters {
            if is_off_point(&slot.device, &slot.knobs, k.id) {
                continue;
            }
            if curves.contains(&Automated::Knob(slot.id, k.id)) {
                automated.push(title(k));
            } else if shown.iter().any(|other| other.id == k.id) {
                knobs.insert(title(k), json!(k.text(value(k.id, k.default))));
            }
        }
        // Applying Scale alone switches off More Scales, even after loading a preset.
        if slot.device.midi_effect() == Some(MidiEffect::Transposer)
            && knobs.contains_key("Scale")
            && let Some(more) = parameters.iter().find(|k| k.id == 4289)
        {
            let setting = more.text(value(more.id, more.default));
            if setting != "Off" {
                knobs.insert(title(more), json!(setting));
            }
        }
        describe(project, slot, &mut item);
        if let SlotStatus::Crashed(why) = s.slot_state(slot.id).status {
            item["unknown"] = json!(why);
        }
        if slot.device.midi_effect() == Some(MidiEffect::Chord) {
            item["chords"] = super::knobs(s, slot.id, None, 0)?["chords"].take();
        }
    } else {
        let is_here = match s.slot_state(slot.id).status {
            _ if let Some(problem) = somebody_elses(s.editor(), slot.id) => {
                item["owner"] = json!(problem.owner);
                Some(problem.text)
            }
            SlotStatus::Ready | SlotStatus::Late => None,
            SlotStatus::Loading => Some("It is starting. Read it again in a moment.".into()),
            SlotStatus::Frozen => Some("Its track is frozen. Unfreeze it first.".into()),
            SlotStatus::Crashed(why) => Some(why),
            SlotStatus::NeedsUpdate => Some("This slot needs a newer Moss.".into()),
            SlotStatus::Searching => {
                Some("Moss is still looking for plug-ins. Read it again in a moment.".into())
            }
            SlotStatus::NotInstalled => Some(
                concat!(
                    "It is not installed on this ",
                    moss_project_session::computer!(),
                    "."
                )
                .into(),
            ),
            SlotStatus::SomebodyElses(owner) => Some(format!("It runs only at {owner}.")),
        };
        let list = s.plugin_parameters(slot.id).filter(|_| is_here.is_none());
        let Some(list) = list else {
            let why = is_here.unwrap_or_else(|| "Its list of knobs is not here yet.".into());
            item["unknown"] = json!(why);
            return Ok(item);
        };
        let mut more = 0;
        let mut is_early = false;
        for k in list.iter().filter(|k| !k.is_read_only && !k.is_hidden) {
            if curves.contains(&Automated::Parameter(slot.id, k.id)) {
                automated.push(param_name(k));
                continue;
            }
            // Asking for all of them at first lets one answer bring them all.
            let Some(value) = s.plugin_parameter(slot.id, k.id) else {
                is_early = true;
                continue;
            };
            if (value - k.default_normalized).abs() < 5e-4 {
                continue;
            }
            if knobs.len() == KNOBS {
                more += 1;
                continue;
            }
            let text = match s.parameter_text(slot.id, k.id, value) {
                Some(text) if text.contains(&k.units) => text,
                Some(text) => format!("{text} {}", k.units),
                // Some plug-ins cannot say it.
                None => format!("{value:.2} of 1"),
            };
            let mut name = param_name(k);
            if knobs.contains_key(&name) {
                name = format!("{name} (id {})", k.id);
            }
            knobs.insert(name, json!(text));
        }
        if is_early || s.parameter_texts_pending(slot.id) {
            return Err(Problem::early(format!(
                "{} is still telling its knobs. Read them again in a moment.",
                names.of(Thing::Slot(slot.id))
            )));
        }
        if more > 0 {
            item["more_knobs"] = json!(more);
        }
    }
    item["knobs"] = Value::Object(knobs);
    if !automated.is_empty() {
        item["automated"] = json!(automated);
    }
    Ok(item)
}
