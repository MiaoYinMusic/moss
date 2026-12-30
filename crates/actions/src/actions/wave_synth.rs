//! What only a Wave Synth has: modulations, drawn LFOs and effects inside of it. Agents get to
//! know these as soon as Moss offers it.

use std::collections::BTreeMap;

use moss_effects::Parameter;
use moss_project_model::{Automated, Project, Slot, SlotId};
use moss_project_session::instrument_presets::{PresetsOfSlots, Sound};
use moss_project_session::wave_synth::{
    self, LFO_POINTS, LFOS, LfoPoint, Modulation, Part, SOURCES, TARGETS, pair,
};
use moss_project_session::{Instrument, Session};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use super::effects::{nearest, title};
use super::presets::{EditPreset, SavePreset};
use super::{Act, Action, action, nullable};
use crate::{Problem, action_context::ActionContext, short_ids::Thing};

const GROUP: &str = "Wave Synth";
pub(super) const ACTIONS: &[Action] = &[
    action::<Modulate>(
        "modulate",
        GROUP,
        r#"{"slot":"s1","source":"LFO 1","target":"Filter Cutoff","amount":40}"#,
    ),
    action::<Draw>(
        "draw_lfo",
        GROUP,
        r#"{"slot":"s1","lfo":1,"points":[{"time":0,"level":100},{"time":50,"level":0}]}"#,
    ),
    action::<Move>(
        "move_effect_inside",
        GROUP,
        r#"{"slot":"s1","effect":"Reverb","position":1}"#,
    ),
    action::<SavePreset>(
        "save_preset",
        GROUP,
        r#"{"slot":"s1","name":"Slow Wobble","category":"Bass"}"#,
    ),
    action::<EditPreset>(
        "edit_preset",
        GROUP,
        r#"{"preset":"Slow Wobble","starred":true}"#,
    ),
];

pub(super) fn is_offered() -> bool {
    Instrument::known().contains(&Instrument::WaveSynth)
}

/// The texts for agents name the instruments that everybody has.
pub(super) fn with_instruments(text: &str) -> String {
    if !is_offered() {
        return text.to_owned();
    }
    text.replace(
        "Synth, Drums or Sampler",
        "Synth, Drums, Sampler or Wave Synth",
    )
    .replace("Drums, Sampler or an", "Drums, Sampler, Wave Synth or an")
}

/// Leaves out of a schema what is only for a Wave Synth as long as nobody has one, and otherwise
/// names it.
pub(super) fn fit(mut schema: Value) -> Value {
    if !is_offered() {
        if let Some(fields) = schema["properties"].as_object_mut() {
            fields.remove(MACRO_NAMES);
        }
        return schema;
    }
    let text = with_instruments(&schema.to_string());
    serde_json::from_str(&text).expect("the names have no signs that JSON escapes")
}

/// The field of `set_effect`.
const MACRO_NAMES: &str = "macro_names";

/// Let a source move a knob of a Wave Synth, change by how much, or take it off again.
/// On an assigned pair, what is left out stays. Read knobs lists the modulations.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Modulate {
    slot: String,
    /// Env 1 to 3, LFO 1 to 4, Macro 1 to 4, Velocity, Key, Mod Wheel, Pitch Bend, Pressure or Random.
    source: String,
    /// The knob with its group as in read knobs, e.g. Filter Cutoff or Osc A Position.
    target: String,
    /// Percent of the travel of the knob, from -100 to 100.
    #[schemars(range(min = -100, max = 100))]
    amount: Option<f64>,
    /// Both Ways: move the knob to both sides of where it stands. LFOs, Key, Pitch Bend and Random do unless you say false.
    both: Option<bool>,
    /// Another source that turns the amount up, e.g. Mod Wheel. Null for none.
    #[serde(default, deserialize_with = "nullable")]
    via: Option<Option<String>>,
    /// Take the source off the target.
    #[serde(default)]
    remove: bool,
}

impl Act for Modulate {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let slot = synth(s, &self.slot)?;
        let targets = TARGETS.iter().map(|id| {
            let knob = Instrument::WaveSynth.parameter(*id);
            knob.map(title).unwrap_or_default()
        });
        let given = s.slot(&self.slot)?.macro_names.clone();
        let source = |name: &str| {
            one_of("source", name, SOURCES.iter().copied()).map_err(|problem| {
                let is_it = |it: &String| !it.is_empty() && it.eq_ignore_ascii_case(name.trim());
                match given.iter().position(is_it) {
                    Some(n) => Problem::new(format!(
                        "“{name}” is the name of Macro {number}. Use “Macro {number}”.",
                        number = n + 1
                    )),
                    None => problem,
                }
            })
        };
        let to = (
            source(&self.source)?,
            one_of("target", &self.target, targets)?,
        );
        let old = assigned(s, slot, to);
        if self.remove {
            let old = old.ok_or_else(|| Problem::new("This source does not move this target."))?;
            wave_synth::unassign(s.editor, slot, to)?;
            return Ok(json!({"slot":s.name_of(Thing::Slot(slot)),"removed":amount(&old).name}));
        }
        let amount = self.amount.or(old.map(|it| it.amount));
        let amount = amount.filter(|it| (-100.0..=100.0).contains(it));
        let amount = amount.ok_or_else(|| Problem::new("Give amount from -100 to 100."))?;
        let both = self.both.or(old.map(|it| it.both));
        let via = match self.via {
            Some(via) => via.as_deref().map(source).transpose()?,
            None => old.and_then(|it| it.via),
        };
        wave_synth::assign(s.editor, slot, to, amount, both, via)?;
        let now = assigned(s, slot, to).map(|it| sentence(s.project(), slot, &it));
        Ok(json!({"slot":s.name_of(Thing::Slot(slot)),"modulation":now}))
    }
}

fn assigned(s: &ActionContext, slot: SlotId, to: (usize, usize)) -> Option<Modulation> {
    let all = wave_synth::modulations(s.project(), slot);
    all.into_iter().find(|it| (it.source, it.target) == to)
}

pub(super) fn synth(s: &ActionContext, name: &str) -> Result<SlotId, Problem> {
    let slot = s.slot(name)?;
    match wave_synth::is_wave_synth(&slot.device) {
        true => Ok(slot.id),
        false => Err(Problem::new(format!(
            "{name} is {}. Choose the slot of a Wave Synth.",
            slot.device.name()
        ))),
    }
}

/// The place of a name in a list.
fn one_of<N: AsRef<str>>(
    what: &str,
    name: &str,
    names: impl Iterator<Item = N> + Clone,
) -> Result<usize, Problem> {
    let is_it = |other: N| other.as_ref().eq_ignore_ascii_case(name.trim());
    names.clone().position(is_it).ok_or_else(|| {
        let all: Vec<_> = names.map(|it| it.as_ref().to_owned()).collect();
        // "Cutoff" is most of all the end of "Filter Cutoff".
        let short = name.trim().to_ascii_lowercase();
        let mut longer = all.clone();
        longer.retain(|it| !short.is_empty() && it.to_ascii_lowercase().contains(&short));
        let from = if longer.is_empty() { all } else { longer };
        let nearest = nearest(name, from.into_iter());
        Problem::new(format!("There is no {what} “{name}”. Try {nearest}."))
    })
}

/// It has the name of the modulation, such as "LFO 1 to Filter Cutoff".
fn amount(it: &Modulation) -> &'static Parameter {
    let id = pair(it.source, it.target, Part::Amount);
    let knob = Instrument::WaveSynth.parameter(id);
    knob.expect("there is an amount for each pair")
}

fn sentence(project: &Project, slot: SlotId, it: &Modulation) -> String {
    let knob = amount(it);
    let is_curve = !project.points(Automated::Knob(slot, knob.id)).is_empty();
    let amount = match is_curve {
        true => "follows a curve".to_owned(),
        false => knob.text(it.amount),
    };
    let mut text = format!("{}: {amount}", knob.name);
    if it.both {
        text += ", both ways";
    }
    if let Some(via) = it.via {
        let via = SOURCES.get(via).unwrap_or(&"a source of a newer Moss");
        text += &format!(", via {via}");
    }
    text
}

/// What `read knobs` says of a Wave Synth beside its knobs.
pub(crate) fn describe(s: &Session, presets: &PresetsOfSlots, slot: &Slot, item: &mut Value) {
    if !slot.preset.is_empty() {
        item["preset"] = json!(slot.preset);
        match presets.of(slot) {
            Some(preset) if preset.differs_from(&Sound::of(slot)) => item["edited"] = json!(true),
            Some(_) => {}
            None => {
                item["preset_note"] = json!(
                    "This preset is not here or cannot be read, so compare with the defaults and not with it."
                );
            }
        }
    }
    let modulations = wave_synth::modulations(s.project(), slot.id);
    if !modulations.is_empty() {
        item["modulations"] = (modulations.iter())
            .map(|it| sentence(s.project(), slot.id, it))
            .collect();
    }
    let names = slot.macro_names.iter().enumerate();
    let names = names.filter(|(_, name)| !name.is_empty());
    let names = names.map(|(n, name)| (format!("Macro {}", n + 1), json!(name)));
    let names: serde_json::Map<_, _> = names.collect();
    if !names.is_empty() {
        item[MACRO_NAMES] = Value::Object(names);
    }
}

/// `set_effect` with names by macro.
pub(super) fn name_macros(
    s: &mut ActionContext,
    slot: SlotId,
    names: &BTreeMap<String, String>,
) -> Result<(), Problem> {
    for (which, name) in names {
        let number = (1..=4).position(|n| which.eq_ignore_ascii_case(&format!("Macro {n}")));
        let number = number.ok_or_else(|| {
            Problem::new(format!(
                "There is no “{which}”. Name Macro 1 to Macro 4 of a Wave Synth."
            ))
        })?;
        s.editor.name_macro(slot, number, name)?;
    }
    Ok(())
}

/// Draw the cycle of an LFO of a Wave Synth with points, or give it a ready shape. Its other knobs are in set_effect.
/// The points replace the ones that it had. Read knobs lists them as LFO 1 Point 1 Time and so on.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Draw {
    slot: String,
    #[schemars(range(min = 1, max = 4))]
    lfo: usize,
    /// Sine, Triangle, Saw Up, Saw Down, Square, Random or Drawn. Drawn brings back the points that it had.
    shape: Option<String>,
    /// Give 1 to 16 instead of shape. The line goes on from the last one to the first one of the next cycle.
    points: Option<Vec<Point>>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Point {
    /// Percent of the cycle, from 0 to 100.
    #[schemars(range(min = 0, max = 100))]
    time: f64,
    /// Percent, from 0 at the bottom to 100 at the top.
    #[schemars(range(min = 0, max = 100))]
    level: f64,
    /// Bends the line to the next point, from -100 to 100. 0 is straight.
    #[serde(default)]
    #[schemars(range(min = -100, max = 100))]
    curve: f64,
}

impl Act for Draw {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let slot = synth(s, &self.slot)?;
        let lfo = self.lfo.checked_sub(1).filter(|lfo| *lfo < LFOS);
        let lfo = lfo.ok_or_else(|| Problem::new("Choose lfo from 1 to 4."))?;
        let mut answer = json!({"slot":s.name_of(Thing::Slot(slot)),"lfo":self.lfo});
        match (self.shape, self.points) {
            (Some(shape), None) => {
                let knob = wave_synth::lfo_shape(lfo);
                let shapes = knob.items().unwrap_or_default();
                let chosen = one_of("shape", &shape, shapes.iter().copied())?;
                let is_empty = wave_synth::lfo_points(s.project(), slot, lfo).is_empty();
                if shapes[chosen] == "Drawn" && is_empty {
                    return Err(Problem::new("Nobody has drawn this LFO yet. Give points."));
                }
                let value = wave_synth::stored(&s.slot(&self.slot)?.device, knob.id, chosen as f64);
                s.editor.turn_knobs(slot, &[(knob.id, value)])?;
                answer["shape"] = json!(shapes[chosen]);
            }
            (None, Some(points)) => {
                let points = points.iter().map(checked).collect::<Result<Vec<_>, _>>()?;
                if !(1..=LFO_POINTS).contains(&points.len()) {
                    return Err(Problem::new("Give 1 to 16 points."));
                }
                wave_synth::draw_lfo(s.editor, slot, lfo, &points)?;
                let points = wave_synth::lfo_points(s.project(), slot, lfo);
                let point = |it: &LfoPoint| json!({"point":it.number.map(|n| n + 1),"time":it.time,"level":it.level,"curve":it.curve});
                answer["points"] = points.iter().map(point).collect();
            }
            _ => return Err(Problem::new("Give either shape or points.")),
        }
        Ok(answer)
    }
}

fn checked(point: &Point) -> Result<LfoPoint, Problem> {
    let percent = 0.0..=100.0;
    if !percent.contains(&point.time) || !percent.contains(&point.level) {
        return Err(Problem::new(
            "The time and level of a point go from 0 to 100.",
        ));
    }
    if !(-100.0..=100.0).contains(&point.curve) {
        return Err(Problem::new("The curve of a point goes from -100 to 100."));
    }
    Ok(LfoPoint {
        number: None,
        time: point.time,
        level: point.level,
        curve: point.curve,
    })
}

/// Move one of the seven effects inside of a Wave Synth. Its sound goes through them in this order.
/// Returns the new order, also of those that are off. Turn them on with set_effect, e.g. Reverb On.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Move {
    slot: String,
    /// Drive, Chorus, Phaser, EQ, Compressor, Delay or Reverb.
    effect: String,
    /// Count from 1 at the oscillators.
    #[schemars(range(min = 1, max = 7))]
    position: usize,
}

impl Act for Move {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let slot = synth(s, &self.slot)?;
        let effects = wave_synth::effects_inside(s.project(), slot);
        let effect = effects[one_of("effect", &self.effect, effects.iter().copied())?];
        let place = self.position.checked_sub(1);
        let place = place.filter(|it| *it < effects.len()).ok_or_else(|| {
            Problem::new(format!("Choose a position from 1 to {}.", effects.len()))
        })?;
        wave_synth::move_inside(s.editor, slot, effect, place)?;
        let effects = wave_synth::effects_inside(s.project(), slot);
        Ok(json!({"slot":s.name_of(Thing::Slot(slot)),"effects":effects}))
    }
}
