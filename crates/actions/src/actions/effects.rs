//! Names and units are shared by knob edits, automation and the inspector.
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use super::{Act, Action, action};
use crate::{
    Problem,
    action_context::{ActionContext, TrackRef},
    musical_input::check,
    short_ids::Thing,
};
use moss_effects::{Effect, Kind, Parameter, Unit};
use moss_project_model::{
    Automated, BuiltIn, Device, DrawnSteps, MIDI_STEPS, MidiEffect, NoteName, Slot, SlotId,
    StepLane, TrackId,
};
use moss_project_session::wave_synth::{is_wave_synth, stored};
use moss_project_session::{Instrument, ParameterInfo, Session, eq_bands, preset_knobs, presets};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

const GROUP: &str = "Effects";
/// Every parameter is saved on its own, which takes a moment.
const TOGETHER: usize = 32;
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
    action::<Chord>(
        "set_midi_chord",
        GROUP,
        r#"{"slot":"s4","key":"C3","notes":["C3","Eb3","G3"]}"#,
    ),
    action::<Pattern>(
        "set_midi_pattern",
        GROUP,
        r#"{"slot":"s6","steps":"x.xxC-LH","velocity":[100,60,80,60]}"#,
    ),
    action::<Bake>("apply_midi_effects", GROUP, r#"{"regions":"r1"}"#),
    action::<SetParameter>(
        "set_parameter",
        GROUP,
        r#"{"slot":"s3","parameter":7,"value":0.7}"#,
    ),
    action::<TakeOver>("take_over", GROUP, r#"{"slots":["s3"]}"#),
    action::<Match>("match_loudness", GROUP, r#"{"slot":"s8"}"#),
];

/// Metadata captured before the editor is borrowed for a request.
#[derive(Default)]
pub(crate) struct Catalog {
    playhead: f64,
    held: BTreeMap<Automated, f64>,
    pub plugins: Vec<Device>,
    pub live_instruments: BTreeSet<SlotId>,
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
            playhead: session.playhead().max(0.),
            held: session.held_knobs().collect(),
            plugins: session.installed_plugins(),
            live_instruments: BTreeSet::new(),
            parameters,
            values,
        }
    }
    fn device(&self, name: &str) -> Result<Device, Problem> {
        Self::named(&self.plugins, name)
    }
    /// One that comes with Moss, or one of the `installed` ones.
    pub(crate) fn named(installed: &[Device], name: &str) -> Result<Device, Problem> {
        if let Some(device) = built_in(name) {
            return Ok(device);
        }
        let found: Vec<_> = installed
            .iter()
            .filter(|device| {
                let Some(p) = device.plugin() else {
                    return false;
                };
                let format = p.format.name();
                let full = format!("{} {}", p.vendor, p.name);
                [&p.name, &full].into_iter().any(|known| {
                    known.eq_ignore_ascii_case(name)
                        || format!("{known} ({format})").eq_ignore_ascii_case(name)
                        || p.format == moss_project_model::PluginFormat::AudioUnit
                            && format!("{known} (Audio Units)").eq_ignore_ascii_case(name)
                })
            })
            .collect();
        match found.as_slice() {
            [device] => Ok((*device).clone()),
            [] => {
                let built_in = Effect::ALL
                    .iter()
                    .map(|e| e.name())
                    .chain(Instrument::known().iter().map(|i| i.name()))
                    .chain(MidiEffect::ALL.into_iter().map(|fx| fx.name()))
                    .collect::<Vec<_>>()
                    .join(", ");
                Err(Problem::new(format!(
                    "Unknown effect “{name}”. Choose a built-in ({built_in}) or an installed plug-in from read plugins."
                )))
            }
            _ => {
                let choices = found
                    .iter()
                    .filter_map(|d| {
                        let p = d.plugin()?;
                        let format = p.format.name();
                        Some(format!("{} {} ({format})", p.vendor, p.name))
                    })
                    .collect::<Vec<_>>();
                Err(Problem::new(format!(
                    "Several plug-ins have this name. Choose {}",
                    choices.join(" or ")
                )))
            }
        }
    }
}

pub(crate) fn built_in(name: &str) -> Option<Device> {
    if let Some(e) = Effect::ALL
        .iter()
        .find(|e| e.name().eq_ignore_ascii_case(name))
    {
        return Some(Device::BuiltIn(BuiltIn {
            effect: e.number(),
            name: e.name().into(),
        }));
    }
    if let Some(i) = (Instrument::known().iter()).find(|i| i.name().eq_ignore_ascii_case(name)) {
        return Some(Device::Instrument {
            number: i.number(),
            name: i.name().into(),
        });
    }
    if let Some(fx) = MidiEffect::ALL
        .into_iter()
        .find(|fx| fx.name().eq_ignore_ascii_case(name))
    {
        return Some(Device::MidiFx(fx));
    }
    None
}

pub(crate) fn title(p: &Parameter) -> String {
    format!("{} {}", p.group, p.name).trim().into()
}
/// A knob as an agent reads it and can write it again. The stored numbers of some choices tell
/// nothing, so those have their text.
pub(crate) fn shown(p: &Parameter, value: f64) -> Value {
    if p.values.is_empty() {
        json!(value)
    } else {
        json!(p.text(value))
    }
}

pub(crate) fn list_automation_value(p: &Parameter, position: f64) -> Option<Value> {
    if !matches!(p.kind, Kind::List { .. }) {
        return None;
    }
    let plain = p.from_unit(position);
    if !p.knows(plain) {
        return Some(json!({"exact":{"raw":position},"unknown":"This item needs a newer Moss."}));
    }
    let value = if p.needs_text() {
        json!(p.text(plain))
    } else {
        json!(plain)
    };
    let mut report = json!({"value":value});
    if p.to_unit(plain) != position {
        report["exact"] = json!({"raw":position});
    }
    Some(report)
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
                Unit::Factor | Unit::Count => "x",
                Unit::Degrees => "°",
                Unit::Semitones | Unit::WholeSemitones => "st",
                Unit::Cents => "ct",
                Unit::Beats => "beats",
                Unit::Ticks => "ticks, 960 in a quarter note",
                Unit::Key => "key, 60 is C3",
            };
            json!({"range":[min,max],"unit":unit})
        }
        Kind::Choice(items) if !p.values.is_empty() => json!({"choices":items,"unit":"choice"}),
        Kind::Choice(items) | Kind::List { items, .. } => {
            json!({"choices":items,"range":[0,items.len()-1],"unit":"choice"})
        }
        Kind::Switch => json!({"choices":["Off","On"],"range":[0,1],"unit":"switch"}),
    }
}
// Keep the working row as short as the knob name, even for long input.
fn distance(name: &str, candidate: &str) -> usize {
    let mut row: Vec<_> = (0..=candidate.len()).collect();
    for a in name.bytes() {
        let mut diagonal = row[0];
        row[0] += 1;
        for (i, b) in candidate.bytes().enumerate() {
            let above = row[i + 1];
            row[i + 1] =
                (diagonal + usize::from(!a.eq_ignore_ascii_case(&b))).min(1 + above.min(row[i]));
            diagonal = above;
        }
    }
    row[candidate.len()]
}
/// The three names that are most like this one, for who has misspelled it.
pub(super) fn nearest(name: &str, names: impl Iterator<Item = String>) -> String {
    let mut names: Vec<_> = names.map(|other| (distance(name, &other), other)).collect();
    names.sort();
    names.dedup();
    let names: Vec<_> = (names.iter().take(3))
        .map(|(_, other)| format!("“{other}”"))
        .collect();
    match names.split_last() {
        Some((last, others)) if !others.is_empty() => format!("{} or {last}", others.join(", ")),
        _ => names.concat(),
    }
}

/// Nobody but the owner can turn its knobs. `None` if it is not somebody else's.
pub(crate) fn somebody_elses(editor: &moss_project_model::Editor, id: SlotId) -> Option<Problem> {
    let owner = editor.name_of(editor.slot_locked_by(id)?);
    let text = format!(
        "This plug-in belongs to {owner}. Ask {owner} to change it, or use the fader, its automation or an effect of your own. If this {computer} has the plug-in, use take_over first.",
        computer = moss_project_session::computer!()
    );
    Some(Problem {
        owner: Some(owner),
        ..Problem::new(text)
    })
}

/// Whether two names are the same but for the spelling of a note at the end: “Own C♯” is also
/// “Own C#” and “Own Db”.
fn same_note(name: &str, other: &str) -> bool {
    let parts = |name: &str| {
        let (words, note) = name.trim().rsplit_once(' ')?;
        Some((
            words.to_ascii_lowercase(),
            NoteName::parse(note)?.pitch_class(),
        ))
    };
    parts(name).is_some_and(|name| Some(name) == parts(other))
}

/// What some knobs were called up to 0.2.13, and what they are called now. Agents may still know
/// the old names.
const OLD_NAMES: [(&str, &str); 4] = [
    ("Filter", "Filter 2"),
    ("Velocity", "Velocity Step"),
    ("Velocity", "Random Velocity"),
    ("Delay Ticks", "Delay"),
];

/// The same for presets. Those of the Sampler had the names of its modes.
const OLD_PRESETS: [(&str, &str); 3] = [
    ("Classic", "Plain Notes"),
    ("One Shot", "Whole Hits"),
    ("Slice", "Loop Pieces"),
];

pub(super) fn knob(device: &Device, name: &str) -> Result<&'static Parameter, Problem> {
    let list = moss_project_session::built_in_parameters(device).ok_or_else(|| {
        Problem::new("Choose a built-in instrument or effect, or use parameter for a plug-in.")
    })?;
    let modulations = moss_project_session::modulations(device);
    let is_modulation = !modulations.is_empty() && name.to_ascii_lowercase().contains(" to ");
    let was_called = |p: &&Parameter| {
        let mut names = OLD_NAMES.iter();
        names.any(|(old, new)| old.eq_ignore_ascii_case(name) && *new == p.name)
    };
    (list.iter().chain(modulations))
        .find(|p| title(p).eq_ignore_ascii_case(name))
        .or_else(|| list.iter().find(|p| same_note(&title(p), name)))
        .or_else(|| list.iter().find(was_called))
        .ok_or_else(|| {
            if is_modulation {
                return Problem::new(format!(
                    "{} has no modulation “{name}”. Try {}.",
                    device.name(),
                    nearest(name, modulations.iter().map(title))
                ));
            }
            let short = |name: &str| name.to_ascii_lowercase().replace([' ', '-', '_'], "");
            // A high pass is a low cut. Its name alone is nearer to the high cut.
            let mut hint = short(name);
            for (other, usual) in [
                ("highpass", "lowcut"),
                ("hpf", "lowcut"),
                ("lowpass", "highcut"),
                ("lpf", "highcut"),
            ] {
                hint = hint.replace(other, usual);
            }
            if device
                .built_in()
                .is_some_and(|it| it.effect == Effect::Eq.number())
            {
                // What its bands do at first, and what they were called up to 0.2.13.
                for (role, band) in [
                    ("lowcut", "band1"),
                    ("lowshelf", "band2"),
                    ("highshelf", "band7"),
                    ("highcut", "band8"),
                ] {
                    hint = hint.replace(role, band);
                }
            }
            let has_it = |p: &&Parameter| short(&title(p)).contains(&hint);
            let nearest = list
                .iter()
                .find(has_it)
                .or_else(|| {
                    list.iter()
                        .min_by_key(|p| distance(&hint, &short(&title(p))))
                })
                .map(title)
                .unwrap_or_default();
            Problem::new(format!(
                "{} has no knob “{name}”. Try “{nearest}” or read knobs.",
                device.name()
            ))
        })
}
pub(super) fn plain(device: &Device, p: &Parameter, value: &Value) -> Result<f64, Problem> {
    if value.is_number() && p.needs_text() {
        let example = p.parse("1").unwrap_or(p.default);
        return Err(Problem::new(format!(
            "{}: give the choice as text, such as \"{}\".",
            title(p),
            p.text(example)
        )));
    }
    let midi = device.midi_effect().is_some();
    let parsed = value
        .as_f64()
        .or_else(|| p.parse_unclamped(value.as_str()?))
        // Up to 0.2.13 a dotted note of a MIDI effect was called "1/8.".
        .or_else(|| p.parse_unclamped(&format!("{} D", value.as_str()?.trim().strip_suffix('.')?)))
        .or_else(|| {
            value
                .as_bool()
                .filter(|_| p.kind == Kind::Switch)
                .map(f64::from)
        });
    parsed
        .filter(|v| p.clamp(*v) == *v && p.knows(*v) && (!midi || v.fract() == 0.))
        .ok_or_else(|| {
            let range = match p.kind {
                Kind::Range { min, max, unit, .. } => {
                    let whole = if midi && unit == Unit::Semitones {
                        "whole semitones from "
                    } else if midi {
                        "whole numbers from "
                    } else {
                        ""
                    };
                    format!("{whole}{} to {}", p.text(min), p.text(max))
                }
                Kind::Choice(items) | Kind::List { items, .. } => items.join("/"),
                Kind::Switch => "Off or On".into(),
            };
            let why = if parsed.is_none() {
                "unrecognized value or unit"
            } else {
                "invalid setting"
            };
            Problem::new(format!("{} {why} {value}. Choose {range}.", title(p)))
        })
}

pub(super) fn heard(s: &ActionContext, id: SlotId, knob: u16) -> Option<f64> {
    let of = Automated::Knob(id, knob);
    let position = s.catalog.held.get(&of).copied().or_else(|| {
        s.project()
            .heard_curve(of)
            .map(|c| c.at(s.catalog.playhead))
    });
    Session::knob_in(s.project(), id, knob, position)
}

pub(super) type Knobs = BTreeMap<String, Value>;
pub(super) fn apply(
    s: &mut ActionContext,
    id: SlotId,
    preset: Option<&str>,
    knobs: Option<&Knobs>,
    new: bool,
) -> Result<Vec<&'static Parameter>, Problem> {
    let slot = s.project().slot(id);
    let is_wave_synth = slot.is_some_and(|slot| is_wave_synth(&slot.device));
    // Its presets are files, and one of them writes a whole sound by itself.
    let preset = match preset {
        Some(name) if is_wave_synth => {
            super::presets::load(s, id, name)?;
            None
        }
        _ => preset,
    };
    let slot = s
        .project()
        .slot(id)
        .ok_or_else(|| Problem::new("choose a slot from look"))?;
    let device = &slot.device;
    let index = preset.map(|name| {
        let list: Vec<_> = presets(device).iter().map(|preset| preset.name).collect();
        let find = |name: &str| (list.iter()).position(|it| it.eq_ignore_ascii_case(name));
        let mut old = OLD_PRESETS.iter();
        let index = find(name.trim()).or_else(|| {
            let (_, new) = old.find(|(old, _)| old.eq_ignore_ascii_case(name.trim()))?;
            find(new)
        });
        index.ok_or_else(|| {
            if list.is_empty() {
                Problem::new(format!("{} has no presets.", device.name()))
            } else {
                Problem::new(format!("Choose a preset from {}", list.join(", ")))
            }
        })
    });
    let index = index.transpose()?;
    let Some(parameters) = moss_project_session::built_in_parameters(device) else {
        if knobs.is_some() {
            return Err(Problem::new(
                "leave knobs out, they are for Moss's own. Add it, then use set_parameter for each value, or write_automation",
            ));
        }
        return Ok(vec![]);
    };
    let modulations = moss_project_session::modulations(device);
    let mut values = if new && let Some(e) = own_effect(device) {
        Session::effect_defaults(s.project(), slot.track, e)
    } else {
        vec![]
    };
    let mut seen = BTreeMap::new();
    for (name, v) in knobs.into_iter().flatten() {
        let p = knob(device, name)?;
        if let Some(other) = seen.insert(p.id, name) {
            return Err(Problem::new(format!(
                "“{other}” and “{name}” are the same knob. Give {} once.",
                title(p)
            )));
        }
        let value = if v.is_null() {
            None
        } else {
            stored(device, p.id, plain(device, p, v)?)
        };
        values.retain(|(id, _)| *id != p.id);
        values.push((p.id, value));
    }
    let asked = values.len();
    // The Q that goes with a Type depends on what the preset has there.
    let mut there = slot.clone();
    let preset_knobs = index.and_then(|index| preset_knobs(device, index));
    there.knobs.extend(preset_knobs.into_iter().flatten());
    let values = eq_bands::with_usual_q(&there, &values);
    match index {
        // Of two people who load a preset at the same time, one has all of it with these knobs.
        Some(index) => Session::load_preset_with(s.editor, id, index, &values)?,
        None if values.is_empty() => {}
        None => eq_bands::write_knobs(s.editor, id, &values)?,
    }
    let is_named = |p: &&Parameter| {
        let has_come_along = values[asked..].iter().any(|(id, _)| *id == p.id);
        seen.contains_key(&p.id) || has_come_along
    };
    // A preset sets all knobs, but most of the 328 of the Drums only to their default.
    let tells = |p: &Parameter| is_turned(s, id, p) || is_moved(s, id, p);
    Ok((parameters.iter())
        .filter(|p| is_named(p) || preset.is_some() && tells(p))
        .chain(modulations.iter().filter(is_named))
        .collect())
}

/// How a knob stands, for the answer.
pub(super) fn one(s: &ActionContext, id: SlotId, p: &Parameter) -> Value {
    let fixed = Session::knob_in(s.project(), id, p.id, None).unwrap_or(p.default);
    let mut item = json!({"fixed":shown(p, fixed),"text":p.text(fixed)});
    if is_moved(s, id, p) {
        item["heard"] = heard(s, id, p.id).map_or(Value::Null, |v| shown(p, v));
    }
    item
}

/// Whether a knob stands somewhere else than in a new device.
pub(super) fn is_turned(s: &ActionContext, id: SlotId, p: &Parameter) -> bool {
    Session::knob_in(s.project(), id, p.id, None).is_some_and(|it| it != p.default)
}

/// By a curve or by somebody's hand.
fn is_moved(s: &ActionContext, id: SlotId, p: &Parameter) -> bool {
    let of = Automated::Knob(id, p.id);
    s.project().heard_curve(of).is_some() || s.catalog.held.contains_key(&of)
}

fn settings(
    s: &mut ActionContext,
    slots: &[SlotId],
    preset: Option<String>,
    knobs: Option<Knobs>,
) -> Result<Value, Problem> {
    let mut names = Vec::new();
    let mut report = serde_json::Map::new();
    for &id in slots {
        let name = s.name_of(Thing::Slot(id));
        let changed =
            apply(s, id, preset.as_deref(), knobs.as_ref(), false).map_err(|e| Problem {
                text: format!("{name}: {}", e.text),
                ..e
            })?;
        for p in changed {
            report.entry(name.clone()).or_insert_with(|| json!({}))[title(p)] = one(s, id, p);
        }
        names.push(name);
    }
    let mut result = json!({"slot":names[0],"slots":names});
    if !report.is_empty() {
        result["knobs"] = Value::Object(report);
    }
    Ok(result)
}

fn index(
    s: &ActionContext,
    track: TrackId,
    place: usize,
    exclude: Option<SlotId>,
    midi: bool,
) -> Result<usize, Problem> {
    let rack = if midi {
        s.project().midi_slots(track)
    } else {
        s.project().slots(track)
    };
    let last = 1 + rack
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

/// Insert Gain, EQ, Compressor, Gate, Reverb, Delay, Limiter, Synth, Drums, Sampler or an installed plug-in by name (append the format from read plugins in parentheses to distinguish formats).
/// MIDI effects go before the instrument. Choose Arpeggiator, Chord, Transposer, Velocity, Note Repeater or Randomizer.
/// An instrument takes the place of the current instrument.
/// Returns supplied knobs by slot, and with a preset also those that differ from the default or that a curve moves. Read knobs with slot set to a built-in name for defaults before inserting.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Add {
    /// Give one track or a list of tracks.
    track: Option<TrackRef>,
    #[schemars(length(min = 1))]
    tracks: Option<Vec<TrackRef>>,
    effect: String,
    /// Count from 1 separately for MIDI and audio effects. Omit to append.
    #[schemars(range(min = 1))]
    position: Option<usize>,
    /// Name from read presets. Load before turning knobs.
    preset: Option<String>,
    /// Names from read knobs to numbers or strings with units, e.g. {"Length":"60%","Rate":"1/8 D"}.
    knobs: Option<Knobs>,
    /// Alias for the first slot.
    r#as: Option<String>,
}
impl Act for Add {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let tracks = s.targets(self.track, self.tracks)?;
        let device = s.catalog.device(&self.effect)?;
        if let Some(n) = self.position {
            for &track in &tracks {
                index(s, track, n, None, device.midi_effect().is_some())?;
            }
        }
        let at = self.position.map(|n| n - 1);
        let slots = if device.is_instrument() {
            tracks
                .iter()
                .map(|&track| s.editor.add_slot(track, device.clone(), at, None))
                .collect::<Result<Vec<_>, _>>()?
        } else {
            Session::insert_effects_in(s.editor, &tracks, device, at)?
        };
        if slots.len() != tracks.len() {
            return Err(Problem::new(
                "Choose compatible, unlocked tracks with room for the effect.",
            ));
        }
        let result = settings(s, &slots, self.preset, self.knobs)?;
        s.made(Thing::Slot(slots[0]), self.r#as.as_deref())?;
        Ok(result)
    }
}

/// Bypass a plug-in or turn built-in knobs by name. Include the group, e.g. Band 3 Gain.
/// Numbers use plain units. MIDI effects use whole numbers. Null resets one knob.
/// Returns supplied knobs by slot, and with a preset also those that differ from the default or that a curve moves. Automated knobs also report heard.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Set {
    /// Give one slot or a list of distinct slots. All must accept the settings.
    slot: Option<String>,
    #[schemars(length(min = 1))]
    slots: Option<Vec<String>>,
    bypass: Option<bool>,
    /// Track or bus feeding the detector of a Compressor, Gate, EQ or plug-in. Null disconnects it.
    #[serde(default, deserialize_with = "super::nullable")]
    side_chain: Option<Option<TrackRef>>,
    /// Name from read presets. Load before turning knobs.
    preset: Option<String>,
    /// Names from read knobs to numbers or strings with units, e.g. {"Length":"60%","Rate":"1/8 D"}.
    knobs: Option<Knobs>,
    /// What the macros of a Wave Synth are called, e.g. {"Macro 1":"Wobble"}. An empty text takes a name off.
    macro_names: Option<BTreeMap<String, String>>,
}
impl Act for Set {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let names = match (self.slot, self.slots) {
            (Some(name), None) => vec![name],
            (None, Some(names)) if !names.is_empty() => names,
            _ => return Err(Problem::new("Give slot or a nonempty list of slots.")),
        };
        let mut ids = vec![];
        for name in names {
            let id = s
                .slot(&name)
                .map_err(|e| Problem::new(format!("{name}: {e}")))?
                .id;
            if ids.contains(&id) {
                return Err(Problem::new(format!(
                    "Give {} only once.",
                    s.name_of(Thing::Slot(id))
                )));
            }
            ids.push(id);
        }
        if self.bypass.is_none()
            && self.side_chain.is_none()
            && self.preset.is_none()
            && self.knobs.as_ref().is_none_or(BTreeMap::is_empty)
            && self.macro_names.is_none()
        {
            return Err(Problem::new(
                "give side_chain, preset, bypass or at least one knob from read knobs",
            ));
        }
        if let Some(input) = self.side_chain {
            for &id in &ids {
                let device = &s
                    .project()
                    .slot(id)
                    .ok_or_else(|| Problem::new("Read strip and choose a current slot."))?
                    .device;
                if input.is_some() && !device.accepts_side_chain() {
                    return Err(Problem::new(format!(
                        "{} has no side chain. Choose a Compressor, Gate, EQ or plug-in.",
                        s.name_of(Thing::Slot(id))
                    )));
                }
            }
            let source = input.map(|t| s.track(&t).map(|t| t.id)).transpose()?;
            s.editor.set_side_chain(&ids, source)?;
        }
        if let Some(b) = self.bypass {
            for &id in &ids {
                s.editor.bypass_slot(id, b)?;
            }
        }
        let result = settings(s, &ids, self.preset, self.knobs)?;
        // The preset has brought names of its own.
        if let Some(names) = self.macro_names {
            for &id in &ids {
                super::wave_synth::name_macros(s, id, &names)?;
            }
        }
        Ok(result)
    }
}

/// Move an insert effect within a strip or onto another strip.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Move {
    slot: String,
    track: Option<TrackRef>,
    /// Count from 1 in the MIDI or audio rack, excluding the moving effect.
    #[schemars(range(min = 1))]
    position: usize,
}
impl Act for Move {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let old = s.slot(&self.slot)?.clone();
        let to = self
            .track
            .map(|t| s.track(&t))
            .transpose()?
            .map_or(old.track, |t| t.id);
        let at = index(
            s,
            to,
            self.position,
            Some(old.id),
            old.device.midi_effect().is_some(),
        )?;
        s.editor.move_slot(old.id, to, at).map_err(|e| {
            let slot = s.name_of(Thing::Slot(old.id));
            let track = s.name_of(Thing::Track(to));
            let why = Problem::from(e);
            Problem {
                text: format!("{slot} to {track}: {why}"),
                ..why
            }
        })?;
        Ok(json!({"slot":s.name_of(Thing::Slot(old.id)),"position":at+1}))
    }
}

/// Replace a plug-in in its current position and return its new slot.
/// Keep its side chain where supported, otherwise report lost_side_chains.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Replace {
    slot: String,
    effect: String,
    /// Name from read presets. Load before turning knobs.
    preset: Option<String>,
    /// Names from read knobs to numbers or strings with units, e.g. {"Length":"60%","Rate":"1/8 D"}.
    knobs: Option<Knobs>,
    r#as: Option<String>,
}
impl Act for Replace {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let slot = s.slot(&self.slot)?;
        let (old, track, chain) = (slot.id, slot.track, slot.side_chain);
        let id = s
            .editor
            .replace_slot(old, s.catalog.device(&self.effect)?, None)?;
        apply(s, id, self.preset.as_deref(), self.knobs.as_ref(), true)?;
        let mut result = json!({"slot":s.made(Thing::Slot(id),self.r#as.as_deref())?});
        if let Some(from) = chain
            && s.project().slot(id).and_then(|s| s.side_chain).is_none()
        {
            result["lost_side_chains"] = json!([{"track":s.name_of(Thing::Track(track)),
                "slot":s.name_of(Thing::Slot(old)), "from":s.name_of(Thing::Track(from))}]);
        }
        Ok(result)
    }
}

/// Remove a plug-in from its mixer strip.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Remove {
    slot: String,
}
impl Act for Remove {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let id = s.slot(&self.slot)?.id;
        let name = s.name_of(Thing::Slot(id));
        s.editor.remove_slot(id).map_err(|e| {
            let why = Problem::from(e);
            Problem {
                text: format!("{name}: {why}"),
                ..why
            }
        })?;
        Ok(json!({"removed":s.name_of(Thing::Slot(id))}))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
pub(super) enum Param {
    Name(String),
    Id(u32),
}
pub(crate) use moss_project_session::parameter_title as param_name;
impl Param {
    pub fn resolve<'a>(
        &self,
        s: &'a ActionContext,
        id: SlotId,
    ) -> Result<&'a ParameterInfo, Problem> {
        if let Some(problem) = somebody_elses(s.editor, id) {
            return Err(problem);
        }
        let list = s
            .catalog
            .parameters
            .get(&id)
            .ok_or_else(|| Problem::new("read parameters of a running plug-in first"))?;
        let named = |n: &str| {
            let is_it = |p: &&ParameterInfo| param_name(p).eq_ignore_ascii_case(n);
            list.iter().filter(is_it).collect::<Vec<_>>()
        };
        let numbered = |id: u32| list.iter().filter(|p| p.id == id).collect();
        let found = match self {
            Self::Id(id) => numbered(*id),
            // The key of an object is always a text.
            Self::Name(n) => match (named(n), n.parse()) {
                (found, Ok(id)) if found.is_empty() => numbered(id),
                (found, _) => found,
            },
        };
        let mut found = found.into_iter();
        let p = found.next().ok_or_else(|| match self {
            Self::Name(n) if !list.is_empty() => Problem::new(format!(
                "there is no parameter “{n}”. Try {}, or read parameters",
                nearest(n, list.iter().map(param_name))
            )),
            _ => Problem::new("read the slot and choose an available parameter id"),
        })?;
        if found.next().is_some() || p.is_read_only {
            return Err(Problem::new("choose a single writable parameter by id"));
        }
        Ok(p)
    }
}

/// Ask a running plug-in to set writable parameters (0 to 1): one with parameter and
/// value, or up to 32 with parameters, by name or id. Send alone. The plug-in confirms
/// asynchronously. Undo pending_step only after read history says that it is finished.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SetParameter {
    slot: String,
    parameter: Option<Param>,
    #[schemars(range(min = 0, max = 1))]
    value: Option<f64>,
    /// Such as {"Cutoff":0.7,"Resonance":0.2}.
    parameters: Option<BTreeMap<String, f64>>,
}
impl Act for SetParameter {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let slot = s.slot(&self.slot)?;
        if slot.device.plugin().is_none() {
            return Err(Problem::new(
                "For a built-in, use set_effect with knobs. Read knobs for names and ranges.",
            ));
        }
        let id = slot.id;
        // Then the plug-in does not run, and nobody knows its parameters.
        s.editor.check_not_frozen([slot.track])?;
        let slot = s.name_of(Thing::Slot(id));
        let wanted: Vec<_> = match (self.parameter, self.value, self.parameters) {
            (Some(parameter), Some(value), None) => {
                let p = parameter.resolve(s, id)?.id;
                let value = check(value, 0., 1., "value")?;
                *s.work = Some(crate::jobs::Work::Parameters(id, vec![(p, value)]));
                return Ok(json!({"slot":slot,"parameter":p,"requested":value}));
            }
            (None, None, Some(all)) if (1..=TOGETHER).contains(&all.len()) => {
                all.into_iter().collect()
            }
            _ => {
                return Err(Problem::new(
                    "Give parameter and value, or 1 to 32 parameters with their values.",
                ));
            }
        };
        let mut values = Vec::new();
        for (name, value) in wanted {
            let value = check(value, 0., 1., &name)?;
            let p = Param::Name(name.clone()).resolve(s, id)?.id;
            if values.iter().any(|(other, _)| *other == p) {
                return Err(Problem::new(format!("“{name}” is given twice.")));
            }
            values.push((p, value));
        }
        let requested: Vec<_> = (values.iter())
            .map(|(p, value)| json!({"parameter":p,"value":value}))
            .collect();
        *s.work = Some(crate::jobs::Work::Parameters(id, values));
        Ok(json!({"slot":slot,"requested":requested}))
    }
}

/// Make plug-ins of other people this person's, to set them and to edit the notes that
/// they play. They must be installed here. What has to stay together changes hands
/// together. The owner cannot change them any more, so agree on it first. Send alone.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct TakeOver {
    #[schemars(length(min = 1))]
    slots: Vec<String>,
}
impl Act for TakeOver {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let mut slots = Vec::new();
        for name in &self.slots {
            let id = s.slot(name)?.id;
            if s.editor.slot_locked_by(id).is_none() {
                return Err(Problem::new(format!(
                    "{name} belongs to nobody else. Choose a slot with belongs_to in read strip."
                )));
            }
            slots.push(id);
        }
        if slots.is_empty() {
            return Err(Problem::new("Give at least one slot."));
        }
        let names: Vec<_> = slots.iter().map(|id| s.name_of(Thing::Slot(*id))).collect();
        *s.work = Some(crate::jobs::Work::TakeOver(slots));
        Ok(json!({"slots":names}))
    }
}

/// Listen to a Compressor for 5 seconds of the song, then set its Makeup Gain so that the track
/// is as loud as without it. So you can hear what it does and not that it is louder. Turns Auto
/// Gain off. Set the other knobs first, and start playback at a typical part. Send alone and poll
/// job.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Match {
    slot: String,
}
impl Act for Match {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let slot = s.slot(&self.slot)?;
        if own_effect(&slot.device) != Some(Effect::Compressor) {
            return Err(Problem::new("Choose the slot of a Compressor."));
        }
        let id = slot.id;
        *s.work = Some(crate::jobs::Work::Match(id));
        Ok(json!({"slot":s.name_of(Thing::Slot(id))}))
    }
}

/// One of Moss's own audio effects.
pub(crate) fn own_effect(device: &Device) -> Option<Effect> {
    Effect::from_number(device.built_in()?.effect)
}

/// Assign up to six pitches to a key in Chord and switch to Per Key. An empty list clears the key.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Chord {
    slot: String,
    key: crate::musical_input::Pitch,
    #[schemars(length(max = 6))]
    notes: Vec<crate::musical_input::Pitch>,
}
impl Act for Chord {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        use crate::musical_input::pitch;
        let slot = s.slot(&self.slot)?.id;
        let key = self.key.read()?;
        let notes = self
            .notes
            .iter()
            .map(|n| n.read())
            .collect::<Result<Vec<_>, _>>()?;
        s.editor.set_midi_chord(slot, key, &notes)?;
        Ok(
            json!({"slot":s.name_of(Thing::Slot(slot)),"key":pitch(key),"notes":notes.into_iter().map(pitch).collect::<Vec<_>>()}),
        )
    }
}

/// Draw the pattern of an Arpeggiator, up to 32 steps in each lane. A lane is replaced as a whole and repeats:
/// steps sets how long the pattern is, velocity and pitch can be shorter or longer. Lanes that you leave out stay.
/// With from, only the given steps change.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Pattern {
    slot: String,
    /// One letter for each step: x next note, . rest, - tie, C all keys at once, L lowest key, H highest key.
    #[schemars(length(min = 1, max = 32))]
    steps: Option<String>,
    /// Percent of the velocity of the key, 0 to 200. A step at 0 is silent and still uses up its note.
    #[schemars(length(min = 1, max = 32))]
    velocity: Option<Vec<i32>>,
    /// Step Length, from 1 to 200 percent of the knob Length.
    #[schemars(length(min = 1, max = 32))]
    length: Option<Vec<i32>>,
    /// Semitones, -24 to 24.
    #[schemars(length(min = 1, max = 32))]
    pitch: Option<Vec<i32>>,
    /// How often a step strikes, 1 to 8.
    #[schemars(length(min = 1, max = 32))]
    hits: Option<Vec<i32>>,
    /// Step Chance, from 0 to 100 percent. The knob Chance multiplies it.
    #[schemars(length(min = 1, max = 32))]
    chance: Option<Vec<i32>>,
    /// First step to change, from 1. Leave it out to replace whole lanes.
    #[schemars(range(min = 1, max = 32))]
    from: Option<usize>,
}
impl Pattern {
    /// The lanes that are given, with the kinds first, because they set how long the others are.
    fn lanes(&mut self) -> Result<Vec<(StepLane, Vec<i32>)>, Problem> {
        let mut lanes = Vec::new();
        if let Some(steps) = self.steps.take() {
            let kinds = steps.chars().map(StepLane::kind).collect::<Option<_>>();
            let kinds = kinds.ok_or_else(|| {
                Problem::new(format!(
                    "steps “{steps}” has a letter that is no step. Use x next note, . rest, - tie, C chord, L lowest or H highest."
                ))
            })?;
            lanes.push((StepLane::Kind, kinds));
        }
        for (lane, values) in [
            (StepLane::Velocity, &mut self.velocity),
            (StepLane::Length, &mut self.length),
            (StepLane::Pitch, &mut self.pitch),
            (StepLane::Hits, &mut self.hits),
            (StepLane::Chance, &mut self.chance),
        ] {
            lanes.extend(values.take().map(|values| (lane, values)));
        }
        for (lane, values) in &lanes {
            let (name, range) = (lane_name(*lane), lane.range());
            if !(1..=MIDI_STEPS).contains(&values.len()) {
                return Err(Problem::new(format!(
                    "Give {name} 1 to {MIDI_STEPS} values, one for each step."
                )));
            }
            if let Some(value) = values.iter().find(|value| !range.contains(value)) {
                let (least, most) = range.into_inner();
                return Err(Problem::new(format!(
                    "{name} has {value}. Choose whole numbers from {least} to {most}."
                )));
            }
        }
        Ok(lanes)
    }
}
impl Act for Pattern {
    fn act(mut self, s: &mut ActionContext) -> Result<Value, Problem> {
        let slot = s.slot(&self.slot)?;
        if slot.device.midi_effect() != Some(MidiEffect::Arpeggiator) {
            return Err(Problem::new(
                "Choose an Arpeggiator slot. Only this effect has a pattern.",
            ));
        }
        let id = slot.id;
        let lanes = self.lanes()?;
        if lanes.is_empty() {
            return Err(Problem::new(
                "Give at least one of steps, velocity, length, pitch, hits or chance.",
            ));
        }
        for (lane, mut values) in lanes {
            let name = lane_name(lane);
            let (all, own) = lane.lengths();
            let slot = s.project().slot(id);
            let count = slot.map_or(0, |slot| lane_length(slot, lane));
            let first = if let Some(from) = self.from {
                let end = (from.checked_sub(1)).and_then(|from| from.checked_add(values.len()));
                if end.is_none_or(|end| end > count) {
                    return Err(Problem::new(format!(
                        "{name} has {count} steps now. Stay inside them, or leave from out to replace the whole lane."
                    )));
                }
                from - 1
            } else {
                let length = values.len();
                let knob = if lane == StepLane::Kind {
                    Some(all)
                } else {
                    own
                };
                if let Some(knob) = knob {
                    // Like the steps, also if it is that long already.
                    s.editor.set_knobs(id, &[(knob, Some(length as f64))])?;
                } else if length > count {
                    return Err(Problem::new(format!(
                        "{name} has {length} values, but the pattern has {count} steps. Give steps with as many letters, or turn the knob Steps."
                    )));
                }
                // What was drawn behind it would come back with a longer pattern.
                values.resize(MIDI_STEPS, lane.neutral());
                0
            };
            let values = (first..).zip(values).collect();
            let drawn = DrawnSteps {
                slot: id,
                lane,
                values,
            };
            s.editor.set_midi_steps(&drawn)?;
        }
        let mut result = json!({"slot":s.name_of(Thing::Slot(id))});
        if let Some(slot) = s.project().slot(id) {
            result["pattern"] = pattern(slot, &[]).unwrap_or_else(|| json!({}));
        }
        Ok(result)
    }
}

/// As the lanes are called in `set_midi_pattern` and in what somebody reads.
fn lane_name(lane: StepLane) -> &'static str {
    match lane {
        StepLane::Kind => "steps",
        StepLane::Velocity => "velocity",
        StepLane::Length => "length",
        StepLane::Pitch => "pitch",
        StepLane::Hits => "hits",
        StepLane::Chance => "chance",
    }
}

/// After how many steps the lane begins anew.
fn lane_length(slot: &Slot, lane: StepLane) -> usize {
    let value = |id| {
        let (min, max) = MidiEffect::Arpeggiator.range(id).unwrap().into_inner();
        let saved = Session::standing_knob(slot, id).unwrap_or(0.);
        (saved.round() as i32).clamp(min, max) as usize
    };
    let (all, own) = lane.lengths();
    match own.map_or(0, value) {
        0 => value(all),
        own => own,
    }
}

/// The lanes of an Arpeggiator in which something else is drawn than in `from`, the fields of a
/// preset or nothing. They are written as `set_midi_pattern` takes them.
pub(crate) fn pattern(slot: &Slot, from: &[(u16, f64)]) -> Option<Value> {
    if slot.device.midi_effect() != Some(MidiEffect::Arpeggiator) {
        return None;
    }
    let mut lanes = serde_json::Map::new();
    for lane in StepLane::ALL {
        let (least, most) = lane.range().into_inner();
        let ids = (0..lane_length(slot, lane)).map(|step| lane.id(step));
        let before = |id| from.iter().find(|field| field.0 == id).map(|field| field.1);
        let number = |value: Option<f64>| {
            value.map_or(lane.neutral(), |v| (v.round() as i32).clamp(least, most))
        };
        let values = ids.clone().map(|id| number(slot.knobs.get(&id).copied()));
        let values: Vec<_> = values.collect();
        if values.iter().copied().eq(ids.map(|id| number(before(id)))) {
            continue;
        }
        let values = if lane == StepLane::Kind {
            let letter = |kind: i32| StepLane::LETTERS.chars().nth(kind as usize);
            json!(values.into_iter().filter_map(letter).collect::<String>())
        } else {
            json!(values)
        };
        lanes.insert(lane_name(lane).into(), values);
    }
    (!lanes.is_empty()).then_some(Value::Object(lanes))
}

/// Apply MIDI effects to regions as editable notes. Bypasses the chain on each affected track, including for unselected regions.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Bake {
    regions: crate::action_context::Regions,
}
impl Act for Bake {
    fn act(self, s: &mut ActionContext) -> Result<Value, Problem> {
        let chosen = s.regions(&self.regions)?;
        let mut tracks = BTreeMap::<_, Vec<_>>::new();
        for c in &chosen.clips {
            if let Some(owner) = s.editor.notes_locked_by(c.source) {
                s.locked_notes(&chosen, c, owner)?;
            } else if !s.project().has_midi_fx(c.track)
                || c.track != c.sound_from
                || c.pinned.is_some()
                || c.repeats_until > c.end()
            {
                s.leave_out(
                    &chosen, c,
                    "Choose unpinned, unlooped MIDI regions on their own track with active MIDI effects.".into(),
                )?;
            } else {
                tracks.entry(c.track).or_default().push(c.id);
            }
        }
        let mut changed = vec![];
        let mut count = 0;
        for ids in tracks.values() {
            if let Err(e) = s.editor.apply_midi_effects(ids) {
                for c in chosen.clips.iter().filter(|c| ids.contains(&c.id)) {
                    s.leave_out(&chosen, c, e.to_string())?;
                }
                continue;
            }
            for id in ids {
                if let Some(c) = s.project().clip(*id) {
                    count += s
                        .project()
                        .notes(c.source)
                        .iter()
                        .filter(|n| (c.source_start..c.source_end).contains(&n.start))
                        .count();
                    changed.push(*id);
                }
            }
        }
        Ok(json!({"regions":s.region_names(&changed),"notes":count}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_read_rounds_and_caps_saved_lane_lengths() {
        let mut e = moss_project_model::demo::editor(0, 7);
        let id = e
            .insert_midi_effect(TrackId::from_raw(1), MidiEffect::Arpeggiator, None)
            .unwrap();
        let mut slot = e.project().slot(id).unwrap().clone();
        // The editor would refuse these lengths or round them before writing.
        slot.knobs.extend([
            (4005, 33.),
            (4006, 2.6),
            (4008, 35.),
            (StepLane::Kind.id(31), 1.),
            (StepLane::Velocity.id(2), 60.),
            (StepLane::Pitch.id(31), 12.),
        ]);
        let read = pattern(&slot, &[]).unwrap();
        assert_eq!(read["steps"], json!(format!("{}.", "x".repeat(31))));
        assert_eq!(read["velocity"], json!([100, 100, 60]));
        let mut pitch = [0; MIDI_STEPS];
        pitch[31] = 12;
        assert_eq!(read["pitch"], json!(pitch));
    }

    #[test]
    fn all_formats_are_listed_and_selectable_even_with_identical_class_bytes() {
        let p = moss_project_model::Plugin {
            format: moss_project_model::PluginFormat::Vst3,
            id: String::new(),
            class_id: [0; 16],
            vendor: "Maker".into(),
            name: "Echo".into(),
            version: "1".into(),
            is_instrument: false,
        };
        let catalog = Catalog {
            plugins: vec![
                Device::Plugin(moss_project_model::Plugin {
                    format: moss_project_model::PluginFormat::AudioUnit,
                    ..p.clone()
                }),
                Device::Plugin(p.clone()),
                Device::Plugin(moss_project_model::Plugin {
                    format: moss_project_model::PluginFormat::Clap,
                    id: "test.echo".into(),
                    ..p
                }),
            ],
            ..Default::default()
        };
        for query in ["Echo", "Maker Echo"] {
            let why = catalog.device(query).unwrap_err();
            for (i, format) in ["AU", "VST3", "CLAP"].iter().enumerate() {
                let name = format!("Maker Echo ({format})");
                assert!(why.text.contains(&name));
                assert_eq!(
                    catalog.device(&format!("{query} ({format})")).unwrap(),
                    catalog.plugins[i]
                );
                assert_eq!(catalog.device(&name).unwrap(), catalog.plugins[i]);
            }
        }
    }
}
