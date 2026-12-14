//! Names and units are shared by knob edits, automation and the inspector.
use std::collections::BTreeMap;
use std::rc::Rc;

use super::{Act, Action, action};
use crate::{
    Problem,
    names::Thing,
    stage::{Stage, TrackRef},
    words::check,
};
use moss_effects::{Effect, Kind, Parameter, Unit};
use moss_model::{BuiltIn, Device, SlotId, TrackId};
use moss_session::{Instrument, ParameterInfo, Session};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

const GROUP: &str = "Effects";
pub(super) const ACTIONS: &[Action] = &[
    action::<Add>(
        "add_effect",
        GROUP,
        r#"{"track":"t1","effect":"Reverb","knobs":{"Wet":"12%"}}"#,
    ),
    action::<Set>(
        "set_effect",
        GROUP,
        r#"{"slot":"s1","knobs":{"Ratio":"4:1","Threshold":"-22 dB"}}"#,
    ),
    action::<Move>("move_effect", GROUP, r#"{"slot":"s1","position":2}"#),
    action::<Replace>("replace_effect", GROUP, r#"{"slot":"s1","effect":"EQ"}"#),
    action::<Remove>("remove_effect", GROUP, r#"{"slot":"s1"}"#),
    action::<SetParameter>(
        "set_parameter",
        GROUP,
        r#"{"slot":"s3","parameter":7,"value":0.7}"#,
    ),
];

/// Metadata captured before the editor is borrowed for a request.
#[derive(Default)]
pub(crate) struct Catalog {
    pub plugins: Vec<Device>,
    pub values: BTreeMap<(SlotId, u32), f64>,
    pub parameters: BTreeMap<SlotId, Rc<[ParameterInfo]>>,
}
impl Catalog {
    pub fn read(session: &Session) -> Self {
        let project = session.project();
        let parameters: BTreeMap<_, _> = project
            .strips_in_order()
            .into_iter()
            .flat_map(|t| project.slots(t.id))
            .filter_map(|slot| Some((slot.id, session.plugin_parameters(slot.id)?)))
            .collect();
        let mut values = BTreeMap::new();
        for (&id, list) in &parameters {
            for p in list.iter() {
                if let Some(value) = session.cached_parameter(id, p.id) {
                    values.insert((id, p.id), value);
                }
            }
        }
        Self {
            plugins: session.installed_plugins(),
            parameters,
            values,
        }
    }
    fn device(&self, name: &str) -> Result<Device, Problem> {
        if let Some(e) = Effect::ALL
            .iter()
            .find(|e| e.name().eq_ignore_ascii_case(name))
        {
            return Ok(Device::BuiltIn(BuiltIn {
                effect: e.number(),
                name: e.name().into(),
            }));
        }
        if let Some(i) = (Instrument::ALL.iter()).find(|i| i.name().eq_ignore_ascii_case(name)) {
            return Ok(Device::Instrument {
                number: i.number(),
                name: i.name().into(),
            });
        }
        let found: Vec<_> = self
            .plugins
            .iter()
            .filter(|device| {
                let Some(p) = device.plugin() else {
                    return false;
                };
                let format = if device.is_audio_unit() { "AU" } else { "VST3" };
                let full = format!("{} {}", p.vendor, p.name);
                [&p.name, &full].into_iter().any(|known| {
                    known.eq_ignore_ascii_case(name)
                        || format!("{known} ({format})").eq_ignore_ascii_case(name)
                })
            })
            .collect();
        match found.as_slice() {
            [device] => Ok((*device).clone()),
            [] => Err(Problem::new(
                "choose Gain, EQ, Compressor, Reverb, Delay, Limiter, Synth, Drums, Sampler or the name of an installed plug-in from read plugins",
            )),
            _ => Err(Problem::new(
                "several plug-ins have this name. Put the vendor before it or the format behind it, as in Maker Name (AU)",
            )),
        }
    }
}

pub(crate) fn title(p: &Parameter) -> String {
    format!("{} {}", p.group, p.name).trim().into()
}
pub(crate) fn info(p: &Parameter) -> Value {
    match p.kind {
        Kind::Range { min, max, unit, .. } => {
            let unit = match unit {
                Unit::Decibels => "dB",
                Unit::Hertz => "Hz",
                Unit::Milliseconds => "ms",
                Unit::Seconds => "s",
                Unit::Percent => "%",
                Unit::Ratio => ":1",
                Unit::Factor => "x",
                Unit::Degrees => "°",
                Unit::Semitones => "st",
                Unit::Beats => "beats",
            };
            json!({"range":[min,max],"unit":unit})
        }
        Kind::Choice(items) => json!({"choices":items,"range":[0,items.len()-1],"unit":"choice"}),
        Kind::Switch => json!({"choices":["Off","On"],"range":[0,1],"unit":"switch"}),
    }
}
fn options(device: &Device) -> Problem {
    let choices = moss_session::built_in_parameters(device)
        .unwrap_or_default()
        .iter()
        .map(|p| {
            let range = match p.kind {
                Kind::Range { min, max, .. } => format!("{} to {}", p.text(min), p.text(max)),
                Kind::Choice(items) => items.join("/"),
                Kind::Switch => "Off/On".into(),
            };
            format!("{} ({range})", title(p))
        })
        .collect::<Vec<_>>();
    Problem::new(format!(
        "choose a knob and value for {} from {}",
        device.name(),
        choices.join(", ")
    ))
}
pub(super) fn knob(device: &Device, name: &str) -> Result<&'static Parameter, Problem> {
    moss_session::built_in_parameters(device)
        .ok_or_else(|| {
            Problem::new("Choose a built-in instrument or effect, or use parameter for a plug-in.")
        })?
        .iter()
        .find(|p| title(p).eq_ignore_ascii_case(name))
        .ok_or_else(|| options(device))
}
pub(super) fn plain(device: &Device, p: &Parameter, value: &Value) -> Result<f64, Problem> {
    value
        .as_f64()
        .or_else(|| p.parse_unclamped(value.as_str()?))
        .or_else(|| {
            if p.kind == Kind::Switch {
                value.as_bool().map(f64::from)
            } else {
                None
            }
        })
        .filter(|v| p.clamp(*v) == *v)
        .ok_or_else(|| options(device))
}
type Knobs = BTreeMap<String, Value>;
fn apply(s: &mut Stage, id: SlotId, knobs: Option<Knobs>, new: bool) -> Result<(), Problem> {
    let slot = s
        .project()
        .slot(id)
        .ok_or_else(|| Problem::new("choose a slot from look"))?;
    let device = &slot.device;
    if moss_session::built_in_parameters(device).is_none() {
        if knobs.is_some() {
            return Err(Problem::new(
                "use set_parameter for one running VST3 parameter or write_automation",
            ));
        }
        return Ok(());
    };
    let mut values = if new
        && let Some(e) = device
            .built_in()
            .and_then(|b| Effect::from_number(b.effect))
    {
        Session::effect_defaults(s.project(), slot.track, e)
    } else {
        vec![]
    };
    for (name, v) in knobs.unwrap_or_default() {
        let p = knob(device, &name)?;
        let value = if v.is_null() {
            None
        } else {
            Some(plain(device, p, &v)?)
        };
        values.retain(|(id, _)| *id != p.id);
        values.push((p.id, value));
    }
    if !values.is_empty() {
        s.editor.turn_knobs(id, &values)?;
    }
    Ok(())
}
fn index(
    s: &Stage,
    track: TrackId,
    place: usize,
    exclude: Option<SlotId>,
) -> Result<usize, Problem> {
    let last = 1 + s
        .project()
        .slots(track)
        .iter()
        .filter(|slot| !slot.device.is_instrument() && Some(slot.id) != exclude)
        .count();
    if (1..=last).contains(&place) {
        Ok(place - 1)
    } else {
        Err(Problem::new(format!(
            "choose an effect position from 1 to {last}"
        )))
    }
}

/// Insert Gain, EQ, Compressor, Reverb, Delay, Limiter, Synth, Drums, Sampler or an installed plug-in by name.
/// An instrument takes the place of the current instrument.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Add {
    track: TrackRef,
    effect: String,
    /// Count effects from 1. Omit to append.
    position: Option<usize>,
    /// Built-in knobs in their units.
    knobs: Option<Knobs>,
    r#as: Option<String>,
}
impl Act for Add {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let t = s.track(&self.track)?.id;
        let d = s.catalog.device(&self.effect)?;
        let at = self.position.map(|n| index(s, t, n, None)).transpose()?;
        let id = s.editor.add_slot(t, d, at, None)?;
        apply(s, id, self.knobs, true)?;
        Ok(json!({"slot":s.made(Thing::Slot(id),self.r#as.as_deref())?}))
    }
}

/// Bypass a plug-in or turn built-in knobs by name. Include the group, e.g. Band 3 Gain.
/// Numbers use plain units. Null resets one knob.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Set {
    slot: String,
    bypass: Option<bool>,
    knobs: Option<Knobs>,
}
impl Act for Set {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let id = s.slot(&self.slot)?.id;
        if self.bypass.is_none() && self.knobs.as_ref().is_none_or(BTreeMap::is_empty) {
            return Err(Problem::new(
                "give bypass or at least one knob from read knobs",
            ));
        }
        if let Some(b) = self.bypass {
            s.editor.bypass_slot(id, b)?;
        }
        apply(s, id, self.knobs, false)?;
        Ok(json!({"slot":s.name_of(Thing::Slot(id))}))
    }
}

/// Move an insert effect within a strip or onto another strip.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Move {
    slot: String,
    track: Option<TrackRef>,
    /// Count effects from 1, excluding the moving effect.
    position: usize,
}
impl Act for Move {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let old = s.slot(&self.slot)?.clone();
        let to = self
            .track
            .map(|t| s.track(&t))
            .transpose()?
            .map_or(old.track, |t| t.id);
        let at = index(s, to, self.position, Some(old.id))?;
        s.editor.move_slot(old.id, to, at)?;
        Ok(json!({"slot":s.name_of(Thing::Slot(old.id)),"position":at+1}))
    }
}

/// Replace a plug-in in its current position and return its new slot.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Replace {
    slot: String,
    effect: String,
    knobs: Option<Knobs>,
    r#as: Option<String>,
}
impl Act for Replace {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let old = s.slot(&self.slot)?.id;
        let id = s
            .editor
            .replace_slot(old, s.catalog.device(&self.effect)?, None)?;
        apply(s, id, self.knobs, true)?;
        Ok(json!({"slot":s.made(Thing::Slot(id),self.r#as.as_deref())?}))
    }
}

/// Remove a plug-in from its mixer strip.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Remove {
    slot: String,
}
impl Act for Remove {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let id = s.slot(&self.slot)?.id;
        s.editor.remove_slot(id)?;
        Ok(json!({"removed":s.name_of(Thing::Slot(id))}))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
pub(super) enum Param {
    Name(String),
    Id(u32),
}
pub(crate) fn param_name(p: &ParameterInfo) -> String {
    format!("{} {}", p.group, p.title).trim().into()
}
impl Param {
    pub fn resolve<'a>(&self, s: &'a Stage, id: SlotId) -> Result<&'a ParameterInfo, Problem> {
        let list = s
            .catalog
            .parameters
            .get(&id)
            .ok_or_else(|| Problem::new("read parameters of a running VST3 first"))?;
        let mut found = list.iter().filter(|p| match self {
            Self::Name(n) => param_name(p).eq_ignore_ascii_case(n),
            Self::Id(id) => *id == p.id,
        });
        let p = found
            .next()
            .ok_or_else(|| Problem::new("read the slot and choose an available parameter id"))?;
        if found.next().is_some() || p.is_read_only {
            return Err(Problem::new("choose a single writable parameter by id"));
        }
        Ok(p)
    }
}

/// Ask a running VST3 to set one writable parameter (0 to 1). Send alone.
/// The plug-in confirms asynchronously and owns the saved state.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SetParameter {
    slot: String,
    parameter: Param,
    value: f64,
}
impl Act for SetParameter {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let id = s.slot(&self.slot)?.id;
        let p = self.parameter.resolve(s, id)?.id;
        *s.work = Some(crate::jobs::Work::Parameter(
            id,
            p,
            check(self.value, 0., 1., "parameter")?,
        ));
        Ok(json!({"slot":s.name_of(Thing::Slot(id)),"parameter":p,"requested":self.value}))
    }
}
