//! Drums for agents: 16 pads with 20 knobs each, and 8 knobs for all of them.

#[path = "../../project-session/tests/support.rs"]
mod support;

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request};
use moss_project_session::{Instrument, PADS};
use serde_json::{Value, json};
use support::Rig;

fn act(d: &mut ActionRunner, s: &mut Rig, action: Value) -> Result<Value, Problem> {
    let request: Request =
        serde_json::from_value(json!({"label":"Test","actions":[action]})).unwrap();
    match d.perform(s, &Pointing::default(), &request)? {
        Outcome::Done(mut answer) => Ok(answer["done"][0].take()),
        Outcome::NotYet(_) => panic!("Drums need no time to start"),
    }
}

fn read(d: &mut ActionRunner, s: &mut Rig, what: Value) -> Result<Value, Problem> {
    d.read(s, &Pointing::default(), what)
}

fn start() -> (ActionRunner, Rig, String) {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let add = json!({"do":"add_track","kind":"instrument","instrument":"Drums","name":"Beat"});
    let made = act(&mut d, &mut s, add).unwrap();
    let slot = made["slot"].as_str().unwrap().to_owned();
    (d, s, slot)
}

fn texts(all: &Value) -> Vec<&str> {
    let all = all.as_array().unwrap().iter();
    all.map(|it| it.as_str().unwrap()).collect()
}

/// Asked for a softer snare, an agent finds a kit by its purpose and leaves all else as it is.
#[test]
fn an_agent_swaps_the_snare_only() {
    let (mut d, mut s, slot) = start();
    let kits = read(&mut d, &mut s, json!({"kind":"presets","slot":slot})).unwrap();
    let kits = kits["items"].as_array().unwrap();
    let names: Vec<_> = kits.iter().map(|kit| kit["name"].clone()).collect();
    assert_eq!(texts(&json!(names)), Instrument::Drums.presets());
    let room = { kits.iter() }
        .find(|kit| kit["name"] == "Brush Room")
        .unwrap();
    assert_eq!(room["good_for"], "Ballads and jazz");
    let found = moss_actions::find("swap the snare");
    assert_eq!(found[0].name, "set_pad");
    let before = read(&mut d, &mut s, json!({"kind":"strip","track":"Beat"})).unwrap();
    assert_eq!(before["pad_sounds"]["snare"], "Studio Snare");

    let swap = json!({"do":"set_pad","slot":slot,"pad":"snare","kit":"brush room"});
    let done = act(&mut d, &mut s, swap).unwrap();
    assert_eq!(done["pad"], "Snare");
    assert_eq!(done["knobs"]["Snare Sound"]["text"], "Brush");
    let named = done["knobs"].as_object().unwrap();
    assert!(named.len() < 10 && named.keys().all(|name| name.starts_with("Snare ")));
    assert!(done["automated"].is_null());
    let after = read(&mut d, &mut s, json!({"kind":"strip","track":"Beat"})).unwrap();
    assert_eq!(after["pads"], before["pads"]);
    let mut wanted = before["pad_sounds"].clone();
    wanted["snare"] = json!("Brush");
    assert_eq!(after["pad_sounds"], wanted);

    // The same under the rim, and a curve that goes on is told.
    let line = json!({"do":"write_automation","target":{"slot":slot,"knob":"Rim Tune"},
        "from":"1","to":"2","line":["0 st","5 st"]});
    act(&mut d, &mut s, line).unwrap();
    let copy = json!({"do":"set_pad","slot":slot,"pad":"Rim","from":"Snare"});
    let done = act(&mut d, &mut s, copy).unwrap();
    assert_eq!(done["knobs"]["Rim Sound"]["text"], "Brush");
    assert_eq!(done["automated"], json!(["Rim Tune"]));

    for (wrong, why) in [
        (
            json!({"pad":"Snare","kit":"Brush Rum"}),
            "There is no kit “Brush Rum”. There are: Studio, Dry Pocket, Deep Room, Brush Room, ",
        ),
        (
            json!({"pad":"Hi-Hat","kit":"Studio"}),
            "Clap, Closed Hat, Pedal Hat, Open Hat, ",
        ),
        (json!({"pad":"Snare"}), "Give kit, or another pad in from."),
        (
            json!({"pad":"Snare","from":"snare"}),
            "Give kit, or another pad in from.",
        ),
    ] {
        let mut action = wrong;
        action["do"] = json!("set_pad");
        action["slot"] = json!(slot);
        let text = act(&mut d, &mut s, action).unwrap_err().to_string();
        assert!(text.contains(why), "{text}");
    }
    let add = json!({"do":"add_track","kind":"instrument","instrument":"Synth","name":"Bass"});
    let synth = act(&mut d, &mut s, add).unwrap()["slot"].take();
    let action = json!({"do":"set_pad","slot":synth,"pad":"Snare","kit":"Studio"});
    let text = act(&mut d, &mut s, action).unwrap_err().to_string();
    assert!(text.contains("choose Drums"), "{text}");
}

#[test]
fn read_strip_reports_the_automated_pad_sound() {
    let (mut d, mut s, slot) = start();
    let drum = s
        .project()
        .tracks_in_order()
        .iter()
        .find_map(|t| s.project().instrument(t.id))
        .unwrap()
        .id;
    let kick = moss_project_model::Automated::Knob(drum, 2200);
    s.edit(|e| e.add_points(kick, &[(0, 1. / 127.)])).unwrap();

    let what = json!({"kind":"knobs","slot":slot,"group":"Kick"});
    let knobs = read(&mut d, &mut s, what).unwrap();
    let sound = knobs["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["name"] == "Kick Sound")
        .unwrap();
    assert_eq!(sound["fixed"].as_f64(), Some(0.));
    assert_eq!(sound["text"], "Deep Kick");
    let strip = read(&mut d, &mut s, json!({"kind":"strip","track":"Beat"})).unwrap();
    assert_eq!(strip["pad_sounds"]["kick"], sound["text"]);
}

/// All 328 knobs are four pages, and an agent usually asks for one pad.
#[test]
fn the_knobs_of_one_pad_are_read_alone() {
    let (mut d, mut s, slot) = start();
    let mut knobs = |more: Value| {
        let mut what = json!({"kind":"knobs"});
        let fields = what.as_object_mut().unwrap();
        fields.extend(more.as_object().unwrap().clone());
        read(&mut d, &mut s, what)
    };
    for place in [slot.as_str(), "Drums"] {
        let all = knobs(json!({"slot":place})).unwrap();
        assert_eq!(all["more"], 228);
        let groups = texts(&all["groups"]);
        assert_eq!(groups.len(), 17);
        assert!(groups.contains(&"") && PADS.iter().all(|pad| groups.contains(&pad.1)));

        let snare = knobs(json!({"slot":place,"group":"snare"})).unwrap();
        assert_eq!(snare["items"].as_array().unwrap().len(), 20);
        assert_eq!(snare["more"], 0);
        assert!(snare["groups"].is_null());
        let kit = knobs(json!({"slot":place,"group":""})).unwrap();
        assert_eq!(kit["items"].as_array().unwrap().len(), 8);
        let text = knobs(json!({"slot":place,"group":"Conga"})).unwrap_err();
        assert!(text.to_string().contains("no group “Conga”"), "{text}");
    }
    // A device that fits on a page needs no such list.
    let synth = knobs(json!({"slot":"Synth"})).unwrap();
    assert!(synth["groups"].is_null());
    for wrong in [
        json!({"kind":"presets","slot":slot,"group":"Snare"}),
        json!({"kind":"knobs","slots":[slot],"group":"Snare"}),
        json!({"kind":"strip","track":"Beat","group":"Snare"}),
    ] {
        let text = read(&mut d, &mut s, wrong).unwrap_err().to_string();
        assert!(text.contains("group only for"), "{text}");
    }
}

#[test]
fn a_loaded_kit_is_told_by_what_differs_from_new_drums() {
    let (mut d, mut s, slot) = start();
    let load =
        |kit: &str| json!({"do":"set_effect","slot":slot,"preset":kit,"knobs":{"Vary":"35%"}});
    let done = act(&mut d, &mut s, load("Studio")).unwrap();
    let named: Vec<_> = done["knobs"][&slot].as_object().unwrap().keys().collect();
    assert_eq!(named, ["Vary"]);
    let done = act(&mut d, &mut s, load("Sub Trap")).unwrap();
    let named = done["knobs"][&slot].as_object().unwrap();
    assert!((30..200).contains(&named.len()), "{}", named.len());
    assert_eq!(named["Kick Sound"]["text"], "Deep Kick");
    for knob in Instrument::Drums.parameters() {
        let name = format!("{} {}", knob.group, knob.name);
        if let Some(told) = named.get(name.trim()).filter(|_| knob.name != "Vary") {
            assert_ne!(told["fixed"], knob.default, "{name}");
        }
    }
    // A kit that nobody has turned since is one word.
    let turned = json!({"kind":"knobs","slots":[slot]});
    let turned = read(&mut d, &mut s, turned).unwrap()["items"][0].take();
    assert_eq!(turned["preset"], "Sub Trap");
    assert_eq!(turned["knobs"], json!({"Vary":"35 %"}));
}
