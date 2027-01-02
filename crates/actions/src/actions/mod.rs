//! The actions, by group. An action is a struct with its parameters. The comments on it
//! and its fields are what agents read, so they say what it does in plain words, with
//! units and limits.

mod automation;
pub(crate) mod drums;
pub(crate) mod effects;
mod eq;
mod events;
pub(crate) mod flex_markers;
mod global_tracks;
pub(crate) mod groups;
mod harmony;
pub(crate) mod notes;
pub(crate) mod pitch;
pub(crate) mod presets;
mod regions;
pub(crate) mod sampler;
mod takes;
mod timing;
mod tracks;
pub(crate) mod wave_synth;

use std::sync::OnceLock;

use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::Problem;
use crate::action_context::ActionContext;

/// Something that can be done in a project.
pub struct Action {
    pub name: &'static str,
    /// Such as "Timing".
    pub group: &'static str,
    /// A request that works, as JSON without "do".
    pub example: &'static str,
    schema: fn() -> Value,
    run: fn(&Action, Value, &mut ActionContext) -> Result<Value, Problem>,
}

// An omitted setting is unchanged, while an explicit null clears it.
fn nullable<'de, D: serde::Deserializer<'de>, T: serde::Deserialize<'de>>(
    d: D,
) -> Result<Option<Option<T>>, D::Error> {
    serde::Deserialize::deserialize(d).map(Some)
}

pub(crate) trait Act: DeserializeOwned + JsonSchema {
    /// Returns what has been done, in the words of the request.
    fn act(self, stage: &mut ActionContext) -> Result<Value, Problem>;
}

pub(crate) const fn action<A: Act>(
    name: &'static str,
    group: &'static str,
    example: &'static str,
) -> Action {
    Action {
        name,
        group,
        example,
        schema: schema_of::<A>,
        run: |spec, input, stage| {
            let action: A = decode(input, spec.schema(), spec.example)?;
            action.act(stage)
        },
    }
}

fn schema_of<A: JsonSchema>() -> Value {
    // Without references, because not every model follows them.
    let settings =
        SchemaSettings::draft2020_12().with(|settings| settings.inline_subschemas = true);
    let mut schema = settings
        .into_generator()
        .into_root_schema_for::<A>()
        .to_value();
    if let Some(object) = schema.as_object_mut() {
        object.remove("$schema");
        object.remove("title");
        // Even an action without parameters lists the fields it accepts.
        object
            .entry("properties")
            .or_insert_with(|| serde_json::json!({}));
    }
    schema
}

impl Action {
    /// What it does, and its parameters, as a JSON schema.
    pub fn schema(&self) -> &Value {
        // Without and with the Wave Synth.
        static SCHEMAS: [OnceLock<Vec<Value>>; 2] = [const { OnceLock::new() }; 2];
        let schemas = SCHEMAS[usize::from(wave_synth::is_offered())].get_or_init(|| {
            let schema = |action: &Action| wave_synth::fit((action.schema)());
            all().iter().map(schema).collect()
        });
        let index = all().iter().position(|action| action.name == self.name);
        index.map_or(&Value::Null, |index| &schemas[index])
    }

    pub fn about(&self) -> &str {
        self.schema()["description"].as_str().unwrap_or_default()
    }
}

/// All of them, by group.
pub fn all() -> &'static [Action] {
    const ALL: &[&[Action]] = &[
        tracks::ACTIONS,
        groups::ACTIONS,
        sampler::ACTIONS,
        pitch::ACTIONS,
        notes::ACTIONS,
        events::ACTIONS,
        timing::ACTIONS,
        regions::ACTIONS,
        takes::ACTIONS,
        flex_markers::ACTIONS,
        global_tracks::ACTIONS,
        harmony::ACTIONS,
        effects::ACTIONS,
        eq::ACTIONS,
        drums::ACTIONS,
        presets::ACTIONS,
        automation::ACTIONS,
        crate::jobs::ACTIONS,
        wave_synth::ACTIONS,
    ];
    static JOINED: OnceLock<Vec<Action>> = OnceLock::new();
    let all = JOINED.get_or_init(|| {
        let copy = |action: &Action| Action { ..*action };
        ALL.iter()
            .flat_map(|group| group.iter().map(copy))
            .collect()
    });
    match wave_synth::is_offered() {
        true => all,
        false => &all[..all.len() - wave_synth::ACTIONS.len()],
    }
}

/// The actions that fit these words best, the best one first. All of them for no words.
pub fn find(words: &str) -> Vec<&'static Action> {
    let query = words.trim().to_lowercase();
    let words = terms(&query);
    let score = |action: &Action| -> usize {
        if query == action.name {
            return usize::MAX;
        }
        let name = terms(action.name);
        let text = action.about().to_lowercase();
        let about = terms(&text);
        let extra = terms(related(action.name));
        words
            .iter()
            .map(|w| {
                if name.contains(w) {
                    6
                } else if extra
                    .iter()
                    .any(|e| e == w || !e.is_ascii() && w.contains(e))
                {
                    5
                } else if about.contains(w) {
                    1
                } else {
                    0
                }
            })
            .sum()
    };
    let mut found: Vec<_> = all().iter().map(|action| (score(action), action)).collect();
    found.retain(|(score, _)| words.is_empty() || *score > 0);
    found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    found.into_iter().map(|(_, action)| action).collect()
}

fn terms(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| {
            !matches!(
                *w,
                "" | "a"
                    | "an"
                    | "it"
                    | "i"
                    | "the"
                    | "to"
                    | "for"
                    | "my"
                    | "at"
                    | "on"
                    | "in"
                    | "with"
                    | "make"
                    | "of"
                    | "and"
                    | "please"
                    | "this"
                    | "that"
                    | "from"
                    | "is"
            )
        })
        .map(stem)
        .collect()
}

/// Everyday names that need not be in parameter descriptions. Chinese ones are also found
/// inside of longer words, because there are no spaces between them.
fn related(action: &str) -> &'static str {
    match action {
        "add_track" => "instrument synth drums sampler piano kit bass preset",
        "add_group" => "link mixer strips faders together",
        "set_group" => "members link settings locked quantize colour rename mixer",
        "remove_group" => "ungroup unlink mixer strips",
        "add_output_bus" => "multi output pairs instrument separate channels plus",
        "remove_output_bus" => "disconnect pairs minus",
        "add_zone" => "sample sampler import load recording file",
        "add_round_robin" => {
            "sample sampler alternate alternating variation repeat machine gun recordings turns"
        }
        "find_loop" => "sample sampler sustain hold endless crossfade seamless",
        "map_by_pitch" => "sample sampler root detect tune multisample spread keyboard",
        "set_zone" => {
            "sample sampler loop tune reverse root trim velocity release bounce ping pong"
        }
        "slice_zone" => "sample slices split transients beats keys",
        "map_zones" => "keyboard keys pads spread samples",
        "remove_zone" => "unload sample sampler",
        "slice_region" => "sampler convert chop hits keys slices recording",
        "set_midi_chord" => "assign key harmony voices",
        "set_midi_pattern" => {
            "arpeggiator rhythm step sequencer accents rests ties ratchet gate probability sequence"
        }
        "apply_midi_effects" => "print bake commit arpeggio region",
        "correct_pitch" => "autotune flex scale minor major tune vocal intonation",
        "set_pitch" => "flex tune drift vibrato formant cents vocal gain",
        "move_pitch_notes" => "stretch duration length timing vocal flex",
        "split_pitch_note" => "cut scissors vocal flex",
        "join_pitch_notes" => "glue merge vocal flex",
        "reset_pitch" => "restore original vocal tuning flex",
        "notes_from_audio" => "convert melody vocal midi transcription transcribe recording",
        "move_effect" => "reorder midi inserts",
        "set_pad" => "drums kit kick snare hat tom clap cymbal swap replace drum",
        "modulate" => {
            "assign matrix routing envelope wobble vibrato tremolo macro wheel aftertouch depth"
        }
        "draw_lfo" => "wobble shape curve modulation steps rhythm",
        "move_effect_inside" => "reorder chain order chorus phaser drive reverb delay",
        "save_preset" => "store patch sound synth keep",
        "edit_preset" => "rename star favorite delete patch sound synth",
        "remove_effect" => "delete midi insert",
        "set_strip" => {
            "track mute flex pitch no groups alone quieter louder balance left right silence fader rename colour output"
        }
        "group_into_bus" => "submix subgroup together route",
        "add_send" => "aux parallel return",
        "add_effect" => {
            "synth drums sampler instrument midi arpeggiator arp chord transposer randomizer velocity repeater au vst3 insert compress compression echo verb equalizer"
        }
        "set_effect" => {
            "side chain sidechain duck ducking preset load midi threshold ratio bypass knob wet dry cutoff attack"
        }
        "add_eq_band" => {
            "equalizer filter hum resonance harsh muddy boomy highpass lowpass surgical dynamic"
        }
        "set_threshold_from_sound" => "learn detect automatic dynamic equalizer",
        "match_loudness" => {
            "makeup make-up level equal volume louder quieter compare bypass compressor gain automatic"
        }
        "write_automation" => {
            "automate midi knobs synth fade rise swell ride quieter louder chorus ramp curve bend"
        }
        "thin_automation" => "simplify smooth redundant",
        "align" => "tighten lock sync kick bass drum together",
        "quantize" => "snap grid straighten tighten exclude except",
        "humanize" => "loosen loose natural randomize robotic",
        "swing" => "shuffle jazz",
        "apply_groove" => "borrow pocket feel rhythm",
        "add_notes" => "chord pattern snare hat drum beat",
        "change_notes" => {
            "velocity softer longer shorter move nudge shift earlier later early late"
        }
        "edit_take" => "delete rename comp",
        "comp" => "clone new take folder",
        "edit_change" => "move delete remove tempo signature meter key",
        "split_notes" => "cut scissors divide equal",
        "join_notes" => "glue merge",
        "flex_marker" => {
            "place move delete hit recording transient warp earlier later early late nudge"
        }
        "remove_overlaps" => "overlapping note shorten",
        "stretch_midi" => "length ratio region controllers",
        "legato" => "connect gap sustain",
        "transpose" => {
            "octave higher lower key harmony harmonize harmonise interval third sixth voice diatonic 和声"
        }
        "change_speed" => "twice faster slower half double time",
        "write_controller" => "bend sustain pedal modulation wheel",
        "split_regions" => "cut scissors divide",
        "join_regions" => "glue merge combine bounce consolidate one file new recording",
        "set_region" => {
            "transpose audio fine tune cents fade gain loop colour mute rename curve curves reverse stretch crossfades"
        }
        "move_regions" => "nudge shift slide earlier later",
        "slice_at_hits" => "chop transient slice",
        "flatten_takes" => "commit comp merge bounce consolidate one file new recording",
        "set_signature" => "meter waltz",
        "set_key" => "signature tonality transpose major minor scale 调号 调性",
        "write_chords" => "harmony progression 和弦",
        "copy_chords" => "repeat progression",
        "write_tempo" => "accelerando ritardando ramp gradually",
        "set_tempo" => "bpm",
        "move_sections" => "bridge chorus verse before rearrange",
        "copy_sections" => "repeat chorus verse",
        "measure" => "level loudness spectrum peak frequency",
        "export" => "stem wav mixdown",
        "save_template" => "reuse starting point new project",
        "bounce_in_place" => "print render audio",
        "freeze_track" => "cpu processor load relieve plug-in",
        "unfreeze_track" => "thaw edit frozen",
        _ => "",
    }
}

/// "notes" also finds what is said of a note.
fn stem(word: &str) -> &str {
    match word.strip_suffix('s') {
        Some(stem) if stem.len() > 2 => stem,
        _ => word,
    }
}

pub(crate) fn run(request: &Value, stage: &mut ActionContext) -> Result<Value, Problem> {
    let mut input = request.clone();
    let name = input.as_object_mut().and_then(|object| object.remove("do"));
    let Some(Value::String(name)) = name else {
        return Err(Problem::new(
            "each action is an object with “do”, the name of the action, and its parameters",
        ));
    };
    if name.len() > 128 {
        return Err(Problem::new("Choose an action name from find_actions."));
    }
    let Some(action) = all().iter().find(|action| action.name == name) else {
        let near: Vec<_> = find(&name).into_iter().take(3).map(|a| a.name).collect();
        let hint = match near.is_empty() {
            true => "Search for an action first".to_owned(),
            false => format!("Did you mean {}?", near.join(", ")),
        };
        return Err(Problem::new(format!("there is no action “{name}”. {hint}")));
    };
    let before = matches!(
        name.as_str(),
        "set_tempo"
            | "write_tempo"
            | "edit_change"
            | "set_region"
            | "move_regions"
            | "trim_region"
            | "split_regions"
    )
    .then(|| stage.editor.out_of_step());
    let mut report = check_fields(&input, action.schema(), "", false)
        .and_then(|()| (action.run)(action, input, stage))
        .map_err(|problem| Problem {
            text: format!("{name}: {}", problem.text),
            ..problem
        })?;
    if !report.is_object() {
        report = serde_json::json!({});
    }
    if let Some(before) = before {
        let new = stage
            .editor
            .out_of_step()
            .into_iter()
            .filter(|o| !before.contains(o));
        if let Some(rows) =
            crate::queries::project_check::microphones(stage.editor.project(), stage.names, new)
        {
            report["out_of_step"] = rows;
        }
    }
    report["do"] = Value::String(name);
    Ok(report)
}

/// Check a tool call against its advertised inline schema before it can wait or edit.
pub fn check_tool_arguments(input: &Value, schema: &Value) -> Result<(), Problem> {
    check_fields(input, schema, "", true)
}

// Serde handles values and ranges. Its errors for flattened structs and
// untagged alternatives often lose the field name, so walk the inline
// schema for unknown fields and, on failure, to explain the expected value.
fn check_fields(input: &Value, schema: &Value, path: &str, explain: bool) -> Result<(), Problem> {
    let matches_type = |kind: &str| match kind {
        "string" => input.is_string(),
        "integer" => input.is_i64() || input.is_u64(),
        "number" => input.is_number(),
        "boolean" => input.is_boolean(),
        "array" => input.is_array(),
        "object" => input.is_object(),
        "null" => input.is_null(),
        _ => true,
    };
    let fits = |s: &Value| match &s["type"] {
        Value::String(t) => matches_type(t),
        Value::Array(ts) => ts.iter().any(|t| t.as_str().is_some_and(matches_type)),
        _ => true,
    };
    if let Some(choices) = schema["anyOf"]
        .as_array()
        .or_else(|| schema["oneOf"].as_array())
    {
        let best = choices.iter().filter(|s| fits(s)).max_by_key(|s| {
            input.as_object().map_or(0, |obj| {
                obj.keys()
                    .filter(|k| s["properties"].get(k).is_some())
                    .count()
            })
        });
        if let Some(best) = best {
            return check_fields(input, best, path, explain);
        }
        if explain {
            let kinds: Vec<_> = choices.iter().filter_map(|s| s["type"].as_str()).collect();
            return Err(Problem::new(format!(
                "Give {path} as {}.",
                kinds.join(" or ")
            )));
        }
    }
    let field = |key: &str| {
        if path.is_empty() {
            key.into()
        } else {
            format!("{path}.{key}")
        }
    };
    if let (Some(obj), Some(fields)) = (input.as_object(), schema["properties"].as_object()) {
        for key in obj.keys() {
            if !fields.contains_key(key) && schema["additionalProperties"] != true {
                if fields.is_empty() {
                    return Err(Problem::new(format!(
                        "unknown field `{}`. Send an empty object.",
                        field(key)
                    )));
                }
                let allowed = fields.keys().cloned().collect::<Vec<_>>().join(", ");
                return Err(Problem::new(format!(
                    "unknown field `{}`. Choose from {allowed}.",
                    field(key)
                )));
            }
        }
        if explain && let Some(required) = schema["required"].as_array() {
            for key in required.iter().filter_map(Value::as_str) {
                if !obj.contains_key(key) {
                    return Err(Problem::new(format!(
                        "Give {} ({}).",
                        field(key),
                        expected(&fields[key])
                    )));
                }
            }
        }
        for (k, v) in obj {
            // The do envelope declares only "do". Each action checks its
            // other arguments against its own schema.
            if let Some(child) = fields.get(k) {
                check_fields(v, child, &field(k), explain)?;
            }
        }
    } else if let Some(rows) = input.as_array() {
        for (i, v) in rows.iter().enumerate() {
            let item = schema["prefixItems"].get(i).unwrap_or(&schema["items"]);
            if item.is_object() {
                check_fields(v, item, &format!("{path}[{i}]"), explain)?;
            }
        }
    } else if let Some(map) = input.as_object()
        && schema["additionalProperties"].is_object()
    {
        for (k, v) in map {
            check_fields(v, &schema["additionalProperties"], &field(k), explain)?;
        }
    }
    if explain
        && let Some(min) = schema["minItems"].as_u64()
        && input
            .as_array()
            .is_some_and(|list| (list.len() as u64) < min)
    {
        return Err(Problem::new(format!("Give {path} at least {min} item(s).")));
    }
    if explain
        && (!fits(schema)
            || schema["enum"]
                .as_array()
                .is_some_and(|allowed| !allowed.contains(input))
            || input.as_f64().is_some_and(|x| {
                schema["minimum"].as_f64().is_some_and(|n| x < n)
                    || schema["maximum"].as_f64().is_some_and(|n| x > n)
                    || matches!(
                        schema["format"].as_str(),
                        Some("uint" | "uint8" | "uint16" | "uint32" | "uint64" | "uintsize")
                    ) && x < 0.
            }))
    {
        return Err(Problem::new(format!(
            "Give {path} as {}.",
            expected(schema)
        )));
    }
    Ok(())
}

fn expected(schema: &Value) -> String {
    if let Some(values) = schema["enum"].as_array() {
        return values
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join(" or ");
    }
    let kind = schema["type"]
        .as_str()
        .or_else(|| schema["type"][0].as_str())
        .unwrap_or("a value like the example");
    if let (Some(min), Some(max)) = (schema["minimum"].as_f64(), schema["maximum"].as_f64()) {
        format!("{kind} from {min} to {max}")
    } else if let Some(min) = schema["minimum"].as_f64() {
        format!("{kind} of at least {min}")
    } else {
        kind.into()
    }
}

fn decode<T: DeserializeOwned>(input: Value, schema: &Value, example: &str) -> Result<T, Problem> {
    T::deserialize(&input).map_err(|_| explain_input(&input, schema, example))
}

fn explain_input(input: &Value, schema: &Value, example: &str) -> Problem {
    let why = check_fields(input, schema, "", true).err().map_or_else(
        || {
            format!(
                "Check the fields {}.",
                input
                    .as_object()
                    .map(|o| o.keys().cloned().collect::<Vec<_>>().join(", "))
                    .unwrap_or_default()
            )
        },
        |e| e.text,
    );
    Problem::new(format!("{why} For example, {example}"))
}

pub(crate) fn parse<T: DeserializeOwned + JsonSchema>(
    input: Value,
    example: &str,
) -> Result<T, Problem> {
    // Reads are frequent and normally valid. Generate their schema only on error.
    T::deserialize(&input).map_err(|_| explain_input(&input, &schema_of::<T>(), example))
}
