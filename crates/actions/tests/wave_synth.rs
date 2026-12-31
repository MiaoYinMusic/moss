//! The Wave Synth for agents.

#[path = "../../project-session/tests/support.rs"]
mod support;

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request};
use moss_project_model::Automated;
use moss_project_session::{Instrument, SlotStatus};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Once;
use support::Rig;

/// All actions of a request, which are one step.
fn perform(d: &mut ActionRunner, s: &mut Rig, actions: Value) -> Result<Value, Problem> {
    let request: Request =
        serde_json::from_value(json!({"label":"Test","actions":actions})).unwrap();
    for () in support::attempts() {
        match d.perform(s, &Pointing::default(), &request)? {
            Outcome::Done(answer) => return Ok(answer),
            Outcome::NotYet(_) => s.tick(),
        };
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("the request stalled")
}

fn act(d: &mut ActionRunner, s: &mut Rig, action: Value) -> Result<Value, Problem> {
    Ok(perform(d, s, json!([action]))?["done"][0].take())
}

fn read(d: &mut ActionRunner, s: &mut Rig, what: Value) -> Value {
    d.read(s, &Pointing::default(), what).unwrap()
}

/// Each test begins with this. The first one looks at what agents see without the switch.
fn start() -> (ActionRunner, Rig) {
    static OFFERED: Once = Once::new();
    OFFERED.call_once(|| {
        nothing_tells_of_it();
        moss_project_session::offer_wave_synth();
    });
    (ActionRunner::new("Band"), Rig::new("Anna"))
}

fn add() -> Value {
    json!({"do":"add_track","kind":"instrument","instrument":"Wave Synth","name":"Lead"})
}

fn schemas() -> String {
    let all = moss_actions::all().iter();
    let texts = all.map(|action| format!("{} {}\n", action.name, action.schema()));
    texts.collect()
}

const NEW: [&str; 3] = ["modulate ", "draw_lfo ", "move_effect_inside "];

fn nothing_tells_of_it() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let texts = schemas();
    for word in ["Wave Synth", "acro_", "LFO"].iter().chain(&NEW) {
        assert!(!texts.contains(word), "{word}");
    }
    // The presets are for all devices.
    assert!(
        ["save_preset ", "edit_preset "]
            .iter()
            .all(|it| texts.contains(it))
    );
    let refused = act(&mut d, &mut s, add()).unwrap_err().text;
    assert!(
        refused.contains("Choose Synth, Drums or Sampler."),
        "{refused}"
    );
    let built_in = read(&mut d, &mut s, json!({"kind":"plugins"}))["built_in"].take();
    let old = json!(["Synth", "Drums", "Sampler"]);
    assert_eq!(built_in["instruments"], old);
    let keys = json!({"do":"add_track","kind":"instrument","name":"Keys"});
    act(&mut d, &mut s, keys).unwrap();
    let insert = json!({"do":"add_effect","track":"Keys","effect":"Wave Synth"});
    let refused = act(&mut d, &mut s, insert).unwrap_err().text;
    assert!(
        refused.contains("Randomizer, Synth, Drums, Sampler)"),
        "{refused}"
    );
    let star = json!({"do":"edit_preset","device":"Wave Synth","preset":"Growl","starred":true});
    let refused = act(&mut d, &mut s, star).unwrap_err().text;
    let other = refused.strip_prefix("There is no device “Wave Synth”.");
    assert!(other.is_some_and(|it| !it.contains("Wave")), "{refused}");
    let presets = json!({"kind":"presets","slot":"Wave Synth"});
    let refused = d.read(&mut s, &Pointing::default(), presets);
    let refused = refused.unwrap_err().text;
    assert!(refused.contains("give a current slot"), "{refused}");
    let draw = json!({"do":"draw_lfo","slot":"s1","lfo":1,"shape":"Sine"});
    let refused = act(&mut d, &mut s, draw).unwrap_err().text;
    assert!(refused.contains("there is no action"), "{refused}");
    let macros = json!({"do":"set_effect","slot":"s1","macro_names":{"Macro 1":"Wobble"}});
    let refused = act(&mut d, &mut s, macros).unwrap_err().text;
    assert!(refused.contains("macro_names"), "{refused}");
}

#[test]
fn agents_are_told_of_it_once_it_is_offered() {
    let (mut d, mut s) = start();
    let texts = schemas();
    for word in ["Synth, Drums, Sampler or Wave Synth", "macro_names"]
        .iter()
        .chain(&NEW)
    {
        assert!(texts.contains(word), "{word}");
    }
    let actions = moss_actions::all();
    let schema = |name| {
        actions
            .iter()
            .find(|action| action.name == name)
            .unwrap()
            .schema()
    };
    let save = schema("save_preset");
    assert_eq!(
        save["properties"]["good_for"]["description"],
        "What it is good for, in a few words."
    );
    assert!(
        !save["required"]
            .as_array()
            .unwrap()
            .contains(&json!("category"))
    );
    let edit = schema("edit_preset");
    assert_eq!(edit["required"], json!(["preset", "device"]));
    let built_in = read(&mut d, &mut s, json!({"kind":"plugins"}))["built_in"].take();
    assert_eq!(built_in["instruments"][3], "Wave Synth");
    // The old one keeps its exact name.
    let old = json!({"do":"add_track","kind":"instrument","instrument":"synth","name":"Bass"});
    act(&mut d, &mut s, old).unwrap();
    let track = s.project().tracks_in_order().last().unwrap().id;
    let slot = s.project().instrument(track).unwrap();
    assert_eq!(slot.device.name(), "Synth");
}

#[test]
fn an_agent_builds_a_wobble() {
    let (mut d, mut s) = start();
    let answer = perform(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","instrument":"Wave Synth","name":"Lead","slot_as":"synth"},
            {"do":"set_effect","slot":"synth","knobs":{"Osc A Table":"Glass","LFO 2 Sync":"On"},
             "macro_names":{"Macro 2":"Wobble"}},
            {"do":"draw_lfo","slot":"synth","lfo":1,"points":[
                {"time":0,"level":100},{"time":25,"level":0,"curve":-50},{"time":80,"level":60}]},
            {"do":"draw_lfo","slot":"synth","lfo":2,"shape":"saw down"},
            {"do":"modulate","slot":"synth","source":"lfo 1","target":"filter cutoff","amount":40},
            {"do":"modulate","slot":"synth","source":"Macro 2","target":"Osc A Position",
             "amount":-20,"both":true,"via":"Mod Wheel"},
            {"do":"move_effect_inside","slot":"synth","effect":"reverb","position":2},
        ]),
    )
    .unwrap();
    let (done, step) = (&answer["done"], answer["step"].as_u64().unwrap());
    let slot = done[0]["slot"].as_str().unwrap();
    assert_eq!(done[2]["points"].as_array().unwrap().len(), 3);
    assert_eq!(
        done[6]["effects"],
        json!([
            "Drive",
            "Reverb",
            "Chorus",
            "Phaser",
            "EQ",
            "Compressor",
            "Delay"
        ])
    );
    let modulations = json!([
        "LFO 1 to Filter Cutoff: 40 %, both ways",
        "Macro 2 to Osc A Position: −20 %, both ways, via Mod Wheel",
    ]);
    assert_eq!(done[4]["modulation"], modulations[0]);
    assert_eq!(done[5]["modulation"], modulations[1]);

    // One slot, in pages, and several slots with only what has been turned.
    let whole = read(&mut d, &mut s, json!({"kind":"knobs","slot":slot}));
    assert_eq!(whole["modulations"], modulations);
    assert_eq!(whole["macro_names"], json!({"Macro 2":"Wobble"}));
    assert_eq!(whole["items"].as_array().unwrap().len(), 100);
    let next = read(
        &mut d,
        &mut s,
        json!({"kind":"knobs","slot":slot,"skip":100}),
    );
    let names = [&whole, &next].map(|page| {
        let items = page["items"].as_array().unwrap().iter();
        let names = items.map(|it| it["name"].as_str().unwrap().to_owned());
        names.collect::<Vec<_>>()
    });
    let names = names.concat();
    let points = names.iter().filter(|name| name.contains("Point"));
    assert_eq!(points.count(), 3 * 4);
    let first = read(
        &mut d,
        &mut s,
        json!({"kind":"knobs","slot":"Wave Synth","skip":100}),
    );
    let without_points = Instrument::WaveSynth.parameters().len() - 4 * 64;
    let second = first["items"].as_array().unwrap().len();
    assert_eq!(second, without_points - 100);
    let short = read(&mut d, &mut s, json!({"kind":"knobs","slots":[slot]}));
    let item = &short["items"][0];
    assert_eq!(item["modulations"], modulations);
    assert_eq!(item["macro_names"], json!({"Macro 2":"Wobble"}));
    assert_eq!(item["knobs"]["LFO 2 Shape"], "Saw Down");
    assert_eq!(item["knobs"]["LFO 1 Shape"], "Drawn");

    // What is left out stays, and null takes the other source off.
    let louder = json!({"do":"modulate","slot":slot,"source":"Macro 2","target":"Osc A Position",
        "amount":35,"via":null});
    let answer = act(&mut d, &mut s, louder).unwrap();
    assert_eq!(
        answer["modulation"],
        "Macro 2 to Osc A Position: 35 %, both ways"
    );
    let remove = json!({"do":"modulate","slot":slot,"source":"LFO 1","target":"Filter Cutoff","remove":true});
    let answer = act(&mut d, &mut s, remove.clone()).unwrap();
    assert_eq!(answer["removed"], "LFO 1 to Filter Cutoff");
    assert!(act(&mut d, &mut s, remove).is_err());
    let left = read(&mut d, &mut s, json!({"kind":"knobs","slot":slot}));
    assert_eq!(left["modulations"].as_array().unwrap().len(), 1);

    // All of the first request is one step.
    assert_eq!(s.project().tracks_in_order().len(), 1);
    for step in (step..step + 3).rev() {
        d.undo(&mut s, step).unwrap();
    }
    assert!(s.project().tracks_in_order().is_empty());
}

#[test]
fn wrong_names_get_the_nearest() {
    let (mut d, mut s) = start();
    let slot = act(&mut d, &mut s, add()).unwrap()["slot"].clone();
    let modulate = |with: Value| {
        let mut action =
            json!({"do":"modulate","source":"LFO 1","target":"Filter Cutoff","amount":40});
        let fields = action.as_object_mut().unwrap();
        fields.extend(with.as_object().unwrap().clone());
        action
    };
    let point = |time: f64| json!({"time":time,"level":0});
    let name = json!({"do":"set_effect","slot":slot,"macro_names":{"Macro 2":"Wobble"}});
    act(&mut d, &mut s, name).unwrap();
    for (mut action, says) in [
        (modulate(json!({"source":"LFO1"})), "“LFO 1”"),
        (modulate(json!({"target":"Cutoff"})), "“Filter Cutoff”"),
        (modulate(json!({"target":"Osc A Table"})), "“Osc A Blend”"),
        (modulate(json!({"via":"Modwheel"})), "“Mod Wheel”"),
        // What somebody has called a macro. It keeps its number here.
        (modulate(json!({"source":"wobble"})), "“Macro 2”"),
        (modulate(json!({"via":"Wobble"})), "“Macro 2”"),
        (modulate(json!({"amount":140})), "from -100 to 100"),
        (modulate(json!({"amount":null})), "amount"),
        (json!({"do":"draw_lfo","lfo":5,"shape":"Sine"}), "1 to 4"),
        (json!({"do":"draw_lfo","lfo":1,"shape":"Saw"}), "“Saw Up”"),
        (json!({"do":"draw_lfo","lfo":1}), "shape or points"),
        // Nobody has drawn it yet, so it would stand still.
        (
            json!({"do":"draw_lfo","lfo":1,"shape":"Drawn"}),
            "Give points",
        ),
        (
            json!({"do":"draw_lfo","lfo":1,"points":[point(101.)]}),
            "0 to 100",
        ),
        (
            json!({"do":"draw_lfo","lfo":1,"points":vec![point(1.); 17]}),
            "16",
        ),
        (
            json!({"do":"move_effect_inside","effect":"Reverbs","position":1}),
            "“Reverb”",
        ),
        (
            json!({"do":"move_effect_inside","effect":"Reverb","position":8}),
            "1 to 7",
        ),
        (
            json!({"do":"set_effect","knobs":{"LFO 1 to Filter Cutof":40}}),
            "“LFO 1 to Filter Cutoff”",
        ),
        (
            json!({"do":"set_effect","macro_names":{"Macro 5":"Up"}}),
            "Macro 1 to Macro 4",
        ),
    ] {
        action["slot"] = slot.clone();
        let refused = act(&mut d, &mut s, action.clone()).unwrap_err().text;
        assert!(refused.contains(says), "{action}: {refused}");
    }
    let bass = json!({"do":"add_track","kind":"instrument","instrument":"Synth","name":"Bass"});
    let other = act(&mut d, &mut s, bass).unwrap()["slot"].clone();
    let refused = act(&mut d, &mut s, modulate(json!({"slot":other}))).unwrap_err();
    assert!(refused.text.contains("Wave Synth"), "{}", refused.text);
    // The older instruments have no macros.
    let name = json!({"do":"set_effect","slot":other,"macro_names":{"Macro 2":"Wobble"}});
    let refused = act(&mut d, &mut s, name).unwrap_err();
    assert!(refused.text.contains("macro"), "{}", refused.text);
}

/// An agent that asks for the knobs must not take them for a sound.
#[test]
fn agents_read_why_a_wave_synth_is_silent() {
    let (mut d, mut s) = start();
    act(&mut d, &mut s, add()).unwrap();
    let track = s.project().tracks_in_order()[0].id;
    let slot = s.project().instrument(track).unwrap().id;
    let mut read = |s: &mut Rig| {
        let short = read(&mut d, s, json!({"kind":"knobs","slots":["s1"]}));
        let long = read(&mut d, s, json!({"kind":"knobs","slot":"s1"}));
        let mut short = short["items"][0].clone();
        [short["unknown"].take(), long["remarks"][0].clone()]
    };
    assert_eq!(read(&mut s), [Value::Null, Value::Null]);
    // A table, and a knob, that only a newer Moss has.
    for unknown in [(4101, 100.0), (4999, 1.0)] {
        s.edit(|e| e.turn_knobs(slot, &[(unknown.0, Some(unknown.1))]))
            .unwrap();
        s.until("it is silent", |s| {
            matches!(s.slot_state(slot).status, SlotStatus::Crashed(_))
        });
        let why = "Update Moss to use “Wave Synth”.";
        assert_eq!(read(&mut s), [why, why]);
        s.edit(|e| e.turn_knobs(slot, &[(unknown.0, None)]))
            .unwrap();
        s.until("it plays", |s| {
            s.slot_state(slot).status == SlotStatus::Ready
        });
    }
    assert_eq!(read(&mut s), [Value::Null, Value::Null]);
}

/// A list has room for items that only a newer Moss knows.
#[test]
fn a_curve_on_a_list_stays_inside_the_known_items() {
    let (mut d, mut s) = start();
    let slot = act(&mut d, &mut s, add()).unwrap()["slot"].clone();
    let write = |value: Value| {
        json!({"do":"write_automation","target":{"slot":slot,"knob":"Osc A Table"},
            "from":"1","to":"2","points":[["1","Glass"],["2",value]]})
    };
    act(&mut d, &mut s, write(json!("Grain"))).unwrap();
    for unknown in [json!("Gravel"), json!(100)] {
        assert!(act(&mut d, &mut s, write(unknown)).is_err());
    }
    let slot = s.project().instrument(s.project().tracks_in_order()[0].id);
    let table = Automated::Knob(slot.unwrap().id, 4101);
    // Both are where this Moss has a table.
    let points = s.project().points(table);
    let ends: Vec<_> = points.iter().map(|it| (it.value * 127.).round()).collect();
    assert_eq!(ends[..2], [26., 39.]);
}

#[test]
fn an_agent_sets_tables_and_modulations_by_their_names() {
    let (mut d, mut s) = start();
    let slot = act(&mut d, &mut s, add()).unwrap()["slot"].clone();
    let slot = slot.as_str().unwrap();
    let mut set = |knobs: Value| {
        let action = json!({"do":"set_effect","slot":slot,"knobs":knobs});
        act(&mut d, &mut s, action)
    };
    let answer = set(json!({
        "Osc A Table": "Glass",
        "Osc A Fine": "-3.5 ct",
        "LFO 1 to Filter Cutoff": 40,
        "lfo 1 to filter cutoff via": "Mod Wheel",
    }))
    .unwrap();
    // Only these four, and not the thousands of others.
    let knobs = answer["knobs"][slot].as_object().unwrap();
    let texts: BTreeMap<_, _> = (knobs.iter())
        .map(|(name, knob)| (name.as_str(), knob["text"].as_str().unwrap()))
        .collect();
    let wanted = [
        ("Osc A Table", "Glass"),
        ("Osc A Fine", "−3.5 ct"),
        ("LFO 1 to Filter Cutoff", "40 %"),
        ("LFO 1 to Filter Cutoff Via", "Mod Wheel"),
    ];
    assert_eq!(texts, BTreeMap::from(wanted));
    // A list has more positions than items, but only a newer Moss knows what is there.
    for value in [json!("Gravel"), json!(100)] {
        let refused = set(json!({ "Osc A Table": value })).unwrap_err().text;
        assert!(refused.contains("Glass"), "{refused}");
    }

    let curve = json!({"do":"write_automation","target":{"slot":slot,"knob":"LFO 1 to Filter Cutoff"},
        "from":"1","to":"2","line":[0, 50]});
    act(&mut d, &mut s, curve).unwrap();
    let read = read(&mut d, &mut s, json!({"kind":"knobs","slots":[slot]}));
    assert_eq!(
        read["items"][0]["modulations"],
        json!(["LFO 1 to Filter Cutoff: follows a curve, both ways, via Mod Wheel"])
    );
}

/// Somebody with a newer Moss has chosen the next item of each menu.
#[test]
fn an_agent_reads_and_keeps_the_items_of_a_newer_moss() {
    let (mut d, mut s) = start();
    let slot = act(&mut d, &mut s, add()).unwrap()["slot"].clone();
    let modulate = |more: Value| {
        let mut action =
            json!({"do":"modulate","slot":slot,"source":"LFO 1","target":"Filter Cutoff"});
        let fields = action.as_object_mut().unwrap();
        fields.extend(more.as_object().unwrap().clone());
        action
    };
    act(&mut d, &mut s, modulate(json!({"amount":40}))).unwrap();
    let track = s.project().tracks_in_order()[0].id;
    let own = s.project().instrument(track).unwrap();
    let (id, device) = (own.id, own.device.clone());
    let all = moss_project_session::built_in_parameters(&device)
        .unwrap()
        .iter();
    let all = all.chain(moss_project_session::modulations(&device));
    let next = |knob: &moss_effects::Parameter| Some((knob.id, Some(knob.items()?.len() as f64)));
    let knobs: Vec<_> = all.filter_map(next).collect();
    s.edit(|e| e.turn_knobs(id, &knobs)).unwrap();
    s.tick();

    let item = read(&mut d, &mut s, json!({"kind":"knobs","slots":[slot]}))["items"][0].take();
    assert_eq!(item["unknown"], "Update Moss to use “Wave Synth”.");
    let said = "LFO 1 to Filter Cutoff: 40 %, both ways, via a source of a newer Moss";
    assert_eq!(item["modulations"], json!([said]));
    let one = read(&mut d, &mut s, json!({"kind":"knobs","slot":slot}));
    assert!(!one["items"].as_array().unwrap().is_empty(), "{one}");

    let answer = act(&mut d, &mut s, modulate(json!({"amount":-5,"both":false}))).unwrap();
    let said = "LFO 1 to Filter Cutoff: −5 %, via a source of a newer Moss";
    assert_eq!(answer["modulation"], said);
    let via = knobs.iter().find(|(id, _)| {
        Instrument::WaveSynth.parameter(*id).unwrap().name == "LFO 1 to Filter Cutoff Via"
    });
    let (via, unknown) = via.unwrap();
    let stands = |s: &Rig| s.project().slot(id).unwrap().knobs.get(via).copied();
    assert_eq!(stands(&s), *unknown);
    act(&mut d, &mut s, modulate(json!({"via":null}))).unwrap();
    assert_eq!(stands(&s), Some(0.0));
}

/// Rows of `read presets`.
fn presets(d: &mut ActionRunner, s: &mut Rig, filter: Value) -> Vec<Value> {
    let mut what = json!({"kind":"presets","slot":"Wave Synth"});
    let fields = what.as_object_mut().unwrap();
    fields.extend(filter.as_object().unwrap().clone());
    read(d, s, what)["items"].as_array().unwrap().clone()
}

#[test]
fn history_names_the_loaded_sound_and_the_macro_as_it_was_then() {
    let (mut d, mut s) = start();
    let preset = presets(&mut d, &mut s, json!({}))[0]["name"].clone();
    let load = json!([{"do":"add_track","kind":"instrument","instrument":"Wave Synth",
        "name":"Lead","preset":preset}]);
    let loaded = perform(&mut d, &mut s, load).unwrap();
    let slot = loaded["done"][0]["slot"].clone();
    let change = json!([{"do":"set_effect","slot":slot,"macro_names":{"Macro 1":"Sway"},
        "knobs":{"Macro 1":"75%"}}]);
    let changed = perform(&mut d, &mut s, change).unwrap();
    let rename = json!({"do":"set_effect","slot":slot,"macro_names":{"Macro 1":"Motion"}});
    act(&mut d, &mut s, rename).unwrap();

    let history = |d: &mut ActionRunner, s: &mut Rig, step: &Value| {
        read(d, s, json!({"kind":"history","step":step}))["effects"][0].clone()
    };
    assert_eq!(history(&mut d, &mut s, &loaded["step"])["preset"], preset);
    let row = history(&mut d, &mut s, &changed["step"]);
    assert_eq!(row["fields"], json!(["macro_name", "Sway"]));
    assert!(row["preset"].is_null());
}

#[test]
fn an_agent_finds_loads_changes_and_saves() {
    let (mut d, mut s) = start();
    let all = presets(&mut d, &mut s, json!({}));
    assert!(all.iter().all(|row| row.get("own").is_none()), "{all:?}");
    let bass = presets(&mut d, &mut s, json!({"category":"bass"}));
    assert!(!bass.is_empty() && bass.iter().all(|row| row["category"] == "Bass"));
    let name = bass[0]["name"].as_str().unwrap().to_owned();
    let words = format!("BASS {}", name.split(' ').next().unwrap());
    let found = presets(&mut d, &mut s, json!({"search":words}));
    assert!(found.contains(&bass[0]) && found.len() <= bass.len());
    assert!(presets(&mut d, &mut s, json!({"category":"Bass","search":"qqq"})).is_empty());

    // On a new track, with a knob of its own, and then on a track that is there.
    let action = json!({"do":"add_track","kind":"instrument","instrument":"Wave Synth",
        "name":"Lead","preset":name.to_uppercase(),"knobs":{"Filter Key Track":35}});
    let slot = act(&mut d, &mut s, action).unwrap()["slot"].clone();
    let one = |d: &mut ActionRunner, s: &mut Rig| {
        read(d, s, json!({"kind":"knobs","slots":[slot]}))["items"][0].clone()
    };
    let item = one(&mut d, &mut s);
    assert_eq!(
        (&item["preset"], &item["edited"]),
        (&json!(name), &json!(true))
    );
    assert_eq!(item["knobs"], json!({"Filter Key Track":"35 %"}));
    let load = json!({"do":"set_effect","slot":slot,"preset":name});
    let answer = act(&mut d, &mut s, load).unwrap();
    // Not the hundreds of knobs that it has.
    assert!(answer["knobs"].is_null(), "{answer}");
    let item = one(&mut d, &mut s);
    assert_eq!(
        (&item["preset"], &item["edited"]),
        (&json!(name), &Value::Null)
    );
    assert_eq!(item["knobs"], json!({}));
    assert!(!item["macro_names"].as_object().unwrap().is_empty());

    let turn = json!({"do":"set_effect","slot":slot,"knobs":{"Env 1 Attack":"250 ms"}});
    act(&mut d, &mut s, turn).unwrap();
    let save = |name: &str, replace: bool| {
        let action = json!({"do":"save_preset","slot":slot,"name":name,"category":"Pad"});
        let mut action = action.as_object().unwrap().clone();
        if replace {
            action.insert("replace".into(), json!(true));
        }
        Value::Object(action)
    };
    let refused = act(&mut d, &mut s, save(&name, false)).unwrap_err().text;
    assert!(refused.contains("already a preset") && refused.contains("\"replace\":true"));
    let answer = act(&mut d, &mut s, save("Slow Start", false)).unwrap();
    assert_eq!(answer["preset"], "Slow Start");
    let whole = read(&mut d, &mut s, json!({"kind":"knobs","slot":slot}));
    assert_eq!(whole["preset"], "Slow Start");
    assert_eq!(whole["edited"], Value::Null);
    let row = json!({"name":"Slow Start","category":"Pad","own":true});
    assert_eq!(
        presets(&mut d, &mut s, json!({"search":"slow start"})),
        [row]
    );
    act(&mut d, &mut s, save("slow start", true)).unwrap();
    let knobs = one(&mut d, &mut s)["knobs"].clone();
    assert_eq!(knobs, json!({}));

    // Somebody else has a sound that is not here.
    let id = s.project().instrument(s.project().tracks_in_order()[0].id);
    let id = id.unwrap().id;
    s.edit(|e| e.name_preset(id, "Of Ben")).unwrap();
    let item = one(&mut d, &mut s);
    assert_eq!(item["preset"], "Of Ben");
    assert!(item["preset_note"].as_str().unwrap().contains("not here"));
    assert_eq!(item["knobs"]["Env 1 Attack"], "250 ms");
}

/// A preset replaces the whole sound, and what else the action says comes on top of it.
#[test]
fn an_agent_loads_a_sound_and_names_its_macros_in_one_action() {
    let (mut d, mut s) = start();
    let slot = act(&mut d, &mut s, add()).unwrap()["slot"].clone();
    let one = |d: &mut ActionRunner, s: &mut Rig| {
        read(d, s, json!({"kind":"knobs","slots":[slot]}))["items"][0].clone()
    };
    let bass = presets(&mut d, &mut s, json!({"category":"Bass"})).remove(0);
    let load = json!({"do":"set_effect","slot":slot,"preset":bass["name"]});
    act(&mut d, &mut s, load.clone()).unwrap();
    let mut names = one(&mut d, &mut s)["macro_names"].clone();
    assert_ne!(names["Macro 1"], "Haze");

    let mut action = load;
    action["macro_names"] = json!({"Macro 1":"Haze","Macro 4":""});
    action["knobs"] = json!({"Macro 2":"35 %"});
    act(&mut d, &mut s, action).unwrap();
    names["Macro 1"] = json!("Haze");
    names.as_object_mut().unwrap().remove("Macro 4").unwrap();
    let item = one(&mut d, &mut s);
    assert_eq!(item["macro_names"], names);
    assert_eq!(item["knobs"], json!({"Macro 2":"35 %"}));
}

#[test]
fn an_agent_renames_stars_and_deletes() {
    let (mut d, mut s) = start();
    let slot = act(&mut d, &mut s, add()).unwrap()["slot"].clone();
    let save = json!({"do":"save_preset","slot":slot,"name":"Qualm","category":"Keys"});
    act(&mut d, &mut s, save).unwrap();
    let edit = |with: Value| {
        let mut action = json!({"do":"edit_preset","device":"Wave Synth","preset":"Qualm"});
        let fields = action.as_object_mut().unwrap();
        fields.extend(with.as_object().unwrap().clone());
        action
    };
    act(&mut d, &mut s, edit(json!({"starred":true}))).unwrap();
    let answer = act(&mut d, &mut s, edit(json!({"name":"Qualms"}))).unwrap();
    assert_eq!(answer["preset"], "Qualms");
    let row = json!({"name":"Qualms","category":"Keys","own":true,"starred":true});
    assert_eq!(presets(&mut d, &mut s, json!({"search":"qualm"})), [row]);

    let delete = edit(json!({"preset":"qualms","delete":true}));
    let refused = act(&mut d, &mut s, delete.clone()).unwrap_err().text;
    assert!(
        refused.contains("“Qualms” is still where it was."),
        "{refused}"
    );
    d.set_trash(|path| std::fs::remove_file(path).map_err(|error| error.to_string()));
    let answer = act(&mut d, &mut s, delete).unwrap();
    assert_eq!(answer["deleted"], "Qualms");
    assert!(presets(&mut d, &mut s, json!({"search":"qualm"})).is_empty());

    let ours = presets(&mut d, &mut s, json!({})).remove(0)["name"].clone();
    for (action, says) in [
        (edit(json!({"starred":true})), "no preset named “Qualm”"),
        (
            edit(json!({"preset":ours,"delete":true})),
            "comes with Moss",
        ),
        (
            edit(json!({"preset":ours,"name":"Mine"})),
            "comes with Moss",
        ),
        (edit(json!({"preset":ours})), "Give name, starred or delete"),
        (
            edit(json!({"preset":ours,"delete":true,"name":"A"})),
            "Give name, starred or delete",
        ),
        (
            json!({"do":"save_preset","slot":slot,"name":"A","category":"Sad"}),
            "Bass, Lead, Pad",
        ),
        (
            json!({"do":"set_effect","slot":slot,"preset":"Rond Bas"}),
            "Try “",
        ),
    ] {
        let refused = act(&mut d, &mut s, action.clone()).unwrap_err().text;
        assert!(refused.contains(says), "{action}: {refused}");
    }
    let wrong = |d: &mut ActionRunner, s: &mut Rig, what: Value| {
        d.read(s, &Pointing::default(), what).unwrap_err().text
    };
    let refused = wrong(
        &mut d,
        &mut s,
        json!({"kind":"presets","slot":"Wave Synth","category":"Sad"}),
    );
    assert!(refused.contains("Bass, Lead, Pad"), "{refused}");
    let refused = wrong(
        &mut d,
        &mut s,
        json!({"kind":"presets","slot":"Synth","category":"Bass"}),
    );
    assert!(refused.contains("no categories"), "{refused}");
    let refused = wrong(&mut d, &mut s, json!({"kind":"project","search":"Bass"}));
    assert!(refused.contains("only for kind presets"), "{refused}");
    // Effects have groups. What a row says finds it again.
    let what = json!({"kind":"presets","slot":"EQ"});
    let all = read(&mut d, &mut s, what)["items"].clone();
    let group = &all[0]["category"];
    let what = json!({"kind":"presets","slot":"EQ","category":group});
    let some = read(&mut d, &mut s, what)["items"].clone();
    let [all, some] = [&all, &some].map(|it| it.as_array().unwrap());
    assert!(!some.is_empty() && some.len() < all.len());
    assert!(some.iter().all(|it| it["category"] == *group));
    // The older instruments have few, and these can be searched, too.
    let what = json!({"kind":"presets","slot":"Synth","search":"bell"});
    assert_eq!(
        read(&mut d, &mut s, what)["items"],
        json!([{"name":"Chiming Bell"}])
    );
}

#[test]
fn an_agent_saves_finds_loads_and_deletes_a_reverb_preset() {
    let (mut d, mut s) = start();
    act(
        &mut d,
        &mut s,
        json!({"do":"add_track","kind":"audio","name":"Voice"}),
    )
    .unwrap();
    let add = json!({"do":"add_effect","track":"Voice","effect":"Reverb","knobs":{"Decay":"4 s"}});
    act(&mut d, &mut s, add).unwrap();
    let strip = read(&mut d, &mut s, json!({"kind":"strip","track":"Voice"}));
    let slot = &strip["plug_ins"][0]["id"];
    let name = "Quiet Space";
    let save = json!({"do":"save_preset","slot":slot,"name":name,"good_for":"Close voices"});
    // Ours have one, as their rows say.
    let mut with = save.clone();
    with["category"] = json!("Vocals");
    let refused = act(&mut d, &mut s, with).unwrap_err().text;
    let says = "Presets that you save for Reverb have no category. Leave it out.";
    assert!(refused.ends_with(says), "{refused}");
    assert_eq!(act(&mut d, &mut s, save).unwrap()["preset"], name);
    let search = json!({"kind":"presets","slot":"Reverb","search":"close voices"});
    let rows = read(&mut d, &mut s, search.clone());
    assert_eq!(
        rows["items"],
        json!([{"name":name,"good_for":"Close voices","own":true}])
    );
    let all = read(&mut d, &mut s, json!({"kind":"presets","slot":slot}));
    let all = all["items"].as_array().unwrap();
    assert!(all.len() > 12 && all.contains(&rows["items"][0]));

    let change = json!({"do":"set_effect","slot":slot,"knobs":{"Decay":"8 s"}});
    act(&mut d, &mut s, change).unwrap();
    let query = json!({"kind":"knobs","slots":[slot]});
    let edited = read(&mut d, &mut s, query.clone());
    assert_eq!(edited["items"][0]["edited"], true);
    assert!(edited["items"][0]["knobs"]["Decay"].is_string());

    let load = json!({"do":"set_effect","slot":slot,"preset":name});
    act(&mut d, &mut s, load).unwrap();
    let loaded = read(&mut d, &mut s, query);
    assert_eq!(loaded["items"][0]["preset"], name);
    assert_eq!(loaded["items"][0]["knobs"], json!({}));
    assert!(loaded["items"][0].get("edited").is_none());

    d.set_trash(|path| std::fs::remove_file(path).map_err(|error| error.to_string()));
    let delete = json!({"do":"edit_preset","device":"Reverb","preset":name,"delete":true});
    assert_eq!(act(&mut d, &mut s, delete).unwrap()["deleted"], name);
    assert_eq!(read(&mut d, &mut s, search)["items"], json!([]));
}

/// The list of stars can be damaged, and the disk full.
#[test]
fn a_new_name_and_a_star_come_together_or_not_at_all() {
    let (mut d, mut s) = start();
    let slot = act(&mut d, &mut s, add()).unwrap()["slot"].clone();
    let save = json!({"do":"save_preset","slot":slot,"name":"Qualm","category":"Keys"});
    act(&mut d, &mut s, save).unwrap();
    let edit = |preset: &str, name: &str, starred: bool| json!({"do":"edit_preset","device":"Wave Synth","preset":preset,"name":name,"starred":starred});
    let row = |d: &mut ActionRunner, s: &mut Rig| {
        let [row] = <[Value; 1]>::try_from(presets(d, s, json!({"search":"qualm"}))).unwrap();
        (row["name"].clone(), row["starred"] == true)
    };
    let folder = s.profile.folder().join("Presets");
    let list = folder.join("favorites.txt");
    // The list is written into the second file first.
    let new = folder.join("favorites.new");

    std::fs::write(&list, "star").unwrap();
    let refused = act(&mut d, &mut s, edit("Qualm", "Qualms", true)).unwrap_err();
    assert!(
        refused.text.contains("favorites is damaged"),
        "{}",
        refused.text
    );
    assert_eq!(row(&mut d, &mut s), ("Qualm".into(), false));
    std::fs::remove_file(&list).unwrap();

    std::fs::create_dir(&new).unwrap();
    let refused = act(&mut d, &mut s, edit("Qualm", "Qualms", true)).unwrap_err();
    assert!(
        refused.text.contains("save the favorites"),
        "{}",
        refused.text
    );
    assert_eq!(row(&mut d, &mut s), ("Qualm".into(), false));
    std::fs::remove_dir(&new).unwrap();

    act(&mut d, &mut s, edit("Qualm", "Qualms", true)).unwrap();
    assert_eq!(row(&mut d, &mut s), ("Qualms".into(), true));
    // No file can have this name.
    act(&mut d, &mut s, edit("Qualms", "a/b", false)).unwrap_err();
    assert_eq!(row(&mut d, &mut s), ("Qualms".into(), true));
    act(&mut d, &mut s, edit("Qualms", "Qualm", false)).unwrap();
    assert_eq!(row(&mut d, &mut s), ("Qualm".into(), false));
    assert!(!std::fs::read_to_string(&list).unwrap().contains("Qualm"));
}

/// The amount of a modulation is no knob of its own, and still a number that a hand can hold.
#[test]
fn people_tells_which_modulation_somebody_turns() {
    use moss_project_session::Hand;
    use moss_project_session::wave_synth::{Part, pair};
    let (mut d, mut s) = start();
    act(&mut d, &mut s, add()).unwrap();
    let device = s.project().slots_in_use().next().unwrap().id;
    let numbers = [Some(pair(3, 0, Part::Amount).into()), None];
    s.show_hand(Hand { device, numbers });
    let me = read(&mut d, &mut s, json!({"kind":"people"}))["items"][0].take();
    assert_eq!(me["turning"]["name"], "Wave Synth");
    assert_eq!(me["turning"]["knobs"], json!(["LFO 1 to Level"]));
}
