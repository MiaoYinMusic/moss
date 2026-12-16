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
use moss_model::{Automated, BuiltIn, Device, MidiEffect, SlotId, TrackId};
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
    action::<Chord>(
        "set_midi_chord",
        GROUP,
        r#"{"slot":"s4","key":"C3","notes":["C3","Eb3","G3"]}"#,
    ),
    action::<Bake>("apply_midi_effects", GROUP, r#"{"regions":"r1"}"#),
    action::<SetParameter>(
        "set_parameter",
        GROUP,
        r#"{"slot":"s3","parameter":7,"value":0.7}"#,
    ),
];

/// Metadata captured before the editor is borrowed for a request.
#[derive(Default)]
pub(crate) struct Catalog {
    playhead: f64,
    held: BTreeMap<Automated, f64>,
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
            playhead: session.playhead().max(0.),
            held: session.held_knobs().collect(),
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
        if let Some(fx) = MidiEffect::ALL
            .into_iter()
            .find(|fx| fx.name().eq_ignore_ascii_case(name))
        {
            return Ok(Device::MidiFx(fx));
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
                        || device.is_audio_unit()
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
                    .chain(Instrument::ALL.iter().map(|i| i.name()))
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
                        let format = if d.is_audio_unit() { "AU" } else { "VST3" };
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
pub(super) fn knob(device: &Device, name: &str) -> Result<&'static Parameter, Problem> {
    let list = moss_session::built_in_parameters(device).ok_or_else(|| {
        Problem::new("Choose a built-in instrument or effect, or use parameter for a plug-in.")
    })?;
    list.iter()
        .find(|p| title(p).eq_ignore_ascii_case(name))
        .ok_or_else(|| {
            let nearest = list
                .iter()
                .map(title)
                .min_by_key(|n| distance(name, n))
                .unwrap_or_default();
            Problem::new(format!(
                "{} has no knob “{name}”. Try “{nearest}” or read knobs.",
                device.name()
            ))
        })
}
pub(super) fn plain(device: &Device, p: &Parameter, value: &Value) -> Result<f64, Problem> {
    let midi = device.midi_effect().is_some();
    let parsed = value
        .as_f64()
        .or_else(|| p.parse_unclamped(value.as_str()?))
        .or_else(|| {
            value
                .as_bool()
                .filter(|_| p.kind == Kind::Switch)
                .map(f64::from)
        });
    parsed
        .filter(|v| p.clamp(*v) == *v && (!midi || v.fract() == 0.))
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
                Kind::Choice(items) => items.join("/"),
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

pub(super) fn heard(s: &Stage, id: SlotId, knob: u16) -> Option<f64> {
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
    s: &mut Stage,
    id: SlotId,
    preset: Option<&str>,
    knobs: Option<&Knobs>,
    new: bool,
) -> Result<Vec<&'static Parameter>, Problem> {
    if let Some(name) = preset {
        let list = presets(
            &s.project()
                .slot(id)
                .ok_or_else(|| Problem::new("Choose a current slot."))?
                .device,
        );
        let index = list
            .iter()
            .position(|n| n.eq_ignore_ascii_case(name.trim()))
            .ok_or_else(|| {
                if list.is_empty() {
                    Problem::new("Choose a built-in instrument, Arpeggiator or Chord for presets.")
                } else {
                    Problem::new(format!("Choose a preset from {}", list.join(", ")))
                }
            })?;
        Session::load_preset_in(s.editor, id, index)?;
    }
    let slot = s
        .project()
        .slot(id)
        .ok_or_else(|| Problem::new("choose a slot from look"))?;
    let device = &slot.device;
    let Some(parameters) = moss_session::built_in_parameters(device) else {
        if knobs.is_some() {
            return Err(Problem::new(
                "use set_parameter for one running AU or VST3 parameter or write_automation",
            ));
        }
        return Ok(vec![]);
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
            Some(plain(device, p, v)?)
        };
        values.retain(|(id, _)| *id != p.id);
        values.push((p.id, value));
    }
    if !values.is_empty() {
        s.editor.turn_knobs(id, &values)?;
    }
    Ok(parameters
        .iter()
        .filter(|p| preset.is_some() || seen.contains_key(&p.id))
        .collect())
}

fn settings(
    s: &mut Stage,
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
            let fixed = Session::knob_in(s.project(), id, p.id, None).unwrap_or(p.default);
            let mut item = json!({"fixed":fixed,"text":p.text(fixed)});
            let of = Automated::Knob(id, p.id);
            if s.project().heard_curve(of).is_some() || s.catalog.held.contains_key(&of) {
                item["heard"] = json!(heard(s, id, p.id));
            }
            report.entry(name.clone()).or_insert_with(|| json!({}))[title(p)] = item;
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
    s: &Stage,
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

/// Insert Gain, EQ, Compressor, Gate, Reverb, Delay, Limiter, Synth, Drums, Sampler or an installed plug-in by name (append AU or VST3 in parentheses to distinguish formats).
/// MIDI effects go before the instrument. Choose Arpeggiator, Chord, Transposer, Velocity, Note Repeater or Randomizer.
/// An instrument takes the place of the current instrument.
/// Returns supplied knobs by slot, or all knobs with a preset. Read knobs for defaults.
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
    /// Names from read knobs to numbers or strings with units, e.g. {"Length":"60%","Rate":"1/8"}.
    knobs: Option<Knobs>,
    /// Alias for the first slot.
    r#as: Option<String>,
}
impl Act for Add {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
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
/// Returns supplied knobs by slot, or all knobs with a preset. Automated knobs also report heard.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Set {
    /// Give one slot or a list of distinct slots. All must accept the settings.
    slot: Option<String>,
    #[schemars(length(min = 1))]
    slots: Option<Vec<String>>,
    bypass: Option<bool>,
    /// Track or bus feeding the detector of a Compressor, Gate or plug-in. Null disconnects it.
    #[serde(default, deserialize_with = "super::nullable")]
    side_chain: Option<Option<TrackRef>>,
    /// Name from read presets. Load before turning knobs.
    preset: Option<String>,
    /// Names from read knobs to numbers or strings with units, e.g. {"Length":"60%","Rate":"1/8"}.
    knobs: Option<Knobs>,
}
impl Act for Set {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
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
                if input.is_some()
                    && device.plugin().is_none()
                    && !matches!(
                        device
                            .built_in()
                            .and_then(|b| Effect::from_number(b.effect)),
                        Some(Effect::Compressor | Effect::Gate)
                    )
                {
                    return Err(Problem::new(format!(
                        "{} has no side chain. Choose a Compressor, Gate or plug-in.",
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
        settings(s, &ids, self.preset, self.knobs)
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
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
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
            Problem::new(format!("{slot} to {track}: {e}"))
        })?;
        Ok(json!({"slot":s.name_of(Thing::Slot(old.id)),"position":at+1}))
    }
}

/// Replace a plug-in in its current position and return its new slot.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Replace {
    slot: String,
    effect: String,
    /// Name from read presets. Load before turning knobs.
    preset: Option<String>,
    /// Names from read knobs to numbers or strings with units, e.g. {"Length":"60%","Rate":"1/8"}.
    knobs: Option<Knobs>,
    r#as: Option<String>,
}
impl Act for Replace {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let old = s.slot(&self.slot)?.id;
        let id = s
            .editor
            .replace_slot(old, s.catalog.device(&self.effect)?, None)?;
        apply(s, id, self.preset.as_deref(), self.knobs.as_ref(), true)?;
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
        let name = s.name_of(Thing::Slot(id));
        s.editor
            .remove_slot(id)
            .map_err(|e| Problem::new(format!("{name}: {e}")))?;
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
            .ok_or_else(|| Problem::new("read parameters of a running AU or VST3 first"))?;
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

/// Ask a running AU or VST3 to set one writable parameter (0 to 1). Send alone.
/// The plug-in confirms asynchronously. Undo pending_step only after it appears in read history.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SetParameter {
    slot: String,
    parameter: Param,
    #[schemars(range(min = 0, max = 1))]
    value: f64,
}
impl Act for SetParameter {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        let slot = s.slot(&self.slot)?;
        if slot.device.plugin().is_none() {
            return Err(Problem::new(
                "For a built-in, use set_effect with knobs. Read knobs for names and ranges.",
            ));
        }
        let id = slot.id;
        let p = self.parameter.resolve(s, id)?.id;
        *s.work = Some(crate::jobs::Work::Parameter(
            id,
            p,
            check(self.value, 0., 1., "value")?,
        ));
        Ok(json!({"slot":s.name_of(Thing::Slot(id)),"parameter":p,"requested":self.value}))
    }
}

pub(crate) fn presets(device: &Device) -> Vec<&'static str> {
    match device {
        Device::Instrument { number, .. } => Instrument::from_number(*number)
            .map(Instrument::presets)
            .unwrap_or_default(),
        Device::MidiFx(fx) => fx.presets(),
        _ => vec![],
    }
}

/// Assign up to six pitches to a key in Chord and switch to Per Key. An empty list clears the key.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Chord {
    slot: String,
    key: crate::words::Pitch,
    #[schemars(length(max = 6))]
    notes: Vec<crate::words::Pitch>,
}
impl Act for Chord {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
        use crate::words::pitch;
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

/// Apply MIDI effects to regions as editable notes. Bypasses the chain on each affected track, including for unselected regions.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Bake {
    regions: crate::stage::Regions,
}
impl Act for Bake {
    fn act(self, s: &mut Stage) -> Result<Value, Problem> {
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
    fn both_formats_are_listed_and_selectable_even_with_identical_class_bytes() {
        let p = moss_model::Plugin {
            class_id: [0; 16],
            vendor: "Maker".into(),
            name: "Echo".into(),
            version: "1".into(),
            is_instrument: false,
        };
        let catalog = Catalog {
            plugins: vec![Device::AudioUnit(p.clone()), Device::Vst3(p)],
            ..Default::default()
        };
        for query in ["Echo", "Maker Echo"] {
            let why = catalog.device(query).unwrap_err();
            for (i, format) in ["AU", "VST3"].iter().enumerate() {
                let name = format!("Maker Echo ({format})");
                assert!(why.text.contains(&name));
                assert_eq!(catalog.device(&name).unwrap(), catalog.plugins[i]);
            }
        }
    }
}
