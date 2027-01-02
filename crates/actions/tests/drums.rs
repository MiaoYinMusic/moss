//! Drums for agents: 16 pads with 20 knobs each, and 8 knobs for all of them.

#[path = "../../project-session/tests/support.rs"]
mod support;

use std::collections::BTreeMap;

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request};
use moss_project_model::{Agent, BuiltIn, Device};
use moss_project_session::{Instrument, PADS};
use serde_json::{Value, json};
use support::Rig;

fn act(d: &mut ActionRunner, s: &mut Rig, action: Value) -> Result<Value, Problem> {
    Ok(send(d, s, action)?["done"][0].take())
}

fn send(d: &mut ActionRunner, s: &mut Rig, action: Value) -> Result<Value, Problem> {
    let request: Request =
        serde_json::from_value(json!({"label":"Test","actions":[action]})).unwrap();
    match d.perform(s, &Pointing::default(), &request)? {
        Outcome::Done(answer) => Ok(answer),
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

    let swap = json!({"do":"set_pad","slot":slot,"pad":"Acoustic Snare","kit":"brush room"});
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

    let pads = PADS.map(|(_, name)| name).join(", ");
    let unknown_pad = format!("Drums have no pad “Hi-Hat”. There are: {pads}.");
    let unsupported = format!("Drums have no pad “Splash Cymbal”. There are: {pads}.");
    for (wrong, why) in [
        (
            json!({"pad":"Snare","kit":"Brush Rum"}),
            "There is no kit “Brush Rum”. There are: Studio, Dry Pocket, Deep Room, Brush Room, ",
        ),
        (json!({"pad":"Hi-Hat","kit":"Studio"}), unknown_pad.as_str()),
        (
            json!({"pad":"Splash Cymbal","kit":"Studio"}),
            unsupported.as_str(),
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
fn the_same_drum_names_write_notes_change_pads_and_read_knobs() {
    let (mut d, mut s, slot) = start();
    let add = json!({"do":"add_region","track":"Beat","at":"1","length":"4 bars"});
    let region = act(&mut d, &mut s, add).unwrap()["region"].take();
    let wrong = json!({"do":"add_notes","region":region,"drums":{"Splash Cymbal":"x"}});
    let text = act(&mut d, &mut s, wrong).unwrap_err().to_string();
    assert!(text.contains("Drums has no Splash Cymbal pad"), "{text}");

    let aliases: &[(u8, &[&str])] = &[
        (35, &["Acoustic Bass Drum"]),
        (36, &["Bass Drum 1", "Bass Drum"]),
        (37, &["Side Stick", "Sidestick"]),
        (38, &["Acoustic Snare"]),
        (39, &["Hand Clap", "Handclap"]),
        (40, &["Electric Snare"]),
        (41, &["Low Floor Tom"]),
        (42, &["Closed Hi-Hat", "Closed Hihat", "hat"]),
        (43, &["High Floor Tom"]),
        (44, &["Pedal Hi-Hat", "Pedal Hihat"]),
        (46, &["Open Hi-Hat", "Open Hihat"]),
        (47, &["Low-Mid Tom"]),
        (48, &["Hi-Mid Tom", "High Mid Tom"]),
        (49, &["Crash Cymbal 1"]),
        (51, &["Ride Cymbal 1"]),
        (53, &["Ride Bell"]),
        (57, &["Crash Cymbal 2", "Crash 2"]),
        (59, &["Ride Cymbal 2", "Ride 2"]),
        (70, &["Maracas"]),
    ];
    let names: Vec<_> = aliases
        .iter()
        .flat_map(|&(key, names)| names.iter().map(move |&name| (name, key)))
        .chain([("  cLoSeD-hI-hAt  ", 42)])
        .chain(PADS.map(|(key, name)| (name, key)))
        .collect();
    let drums = names
        .iter()
        .enumerate()
        .map(|(i, &(name, _))| (name, json!(format!("{}x", ".".repeat(i)))))
        .collect::<Value>();
    let add = json!({"do":"add_notes","region":region,"drums":drums});
    let done = act(&mut d, &mut s, add).unwrap();
    assert_eq!(done["notes"], json!(names.len()));
    let source = s.project().clips().next().unwrap().source;
    let keys: Vec<_> = s
        .project()
        .notes(source)
        .iter()
        .map(|note| note.key)
        .collect();
    assert_eq!(keys, names.iter().map(|&(_, key)| key).collect::<Vec<_>>());

    for (name, key) in names {
        let pad = PADS[Instrument::drum_pad(key).unwrap()].1;
        let swap = json!({"do":"set_pad","slot":slot,"pad":name,"kit":"Studio"});
        let done = act(&mut d, &mut s, swap).unwrap();
        assert_eq!(done["pad"], pad, "{name}");
        let prefix = format!("{pad} ");
        for place in [slot.as_str(), "Drums"] {
            let what = json!({"kind":"knobs","slot":place,"group":name});
            let answer = read(&mut d, &mut s, what).unwrap();
            let items = answer["items"].as_array().unwrap();
            assert_eq!(items.len(), 20, "{name} on {place}");
            for item in items {
                let title = item
                    .get("name")
                    .or_else(|| item.get(0))
                    .and_then(Value::as_str)
                    .unwrap();
                assert!(title.starts_with(&prefix), "{name} on {place}: {title}");
            }
        }
    }
}

#[test]
fn a_pad_source_uses_the_same_names_with_or_without_a_kit() {
    let (mut d, mut s, slot) = start();
    let brush = json!({"do":"set_pad","slot":slot,"pad":"Snare","kit":"Brush Room"});
    act(&mut d, &mut s, brush).unwrap();
    let mut copy = json!({"do":"set_pad","slot":slot,"pad":"Rim","from":"Acoustic Snare"});
    let done = act(&mut d, &mut s, copy.clone()).unwrap();
    assert_eq!(done["knobs"]["Rim Sound"]["text"], "Brush");
    copy["kit"] = json!("Studio");
    let done = act(&mut d, &mut s, copy).unwrap();
    assert_eq!(done["knobs"]["Rim Sound"]["text"], "Studio Snare");

    let same = json!({"do":"set_pad","slot":slot,"pad":"Closed Hat","from":"hat"});
    let text = act(&mut d, &mut s, same).unwrap_err().to_string();
    assert!(text.contains("Give kit, or another pad in from."), "{text}");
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
        for group in ["Conga", "Splash Cymbal"] {
            let text = knobs(json!({"slot":place,"group":group}))
                .unwrap_err()
                .to_string();
            assert!(
                text.contains(&format!("There is no group “{group}”.")),
                "{text}"
            );
            for (_, pad) in PADS {
                assert!(text.contains(&format!("“{pad}”")), "{text}");
            }
        }
    }
    // A device that fits on a page needs no such list.
    let synth = knobs(json!({"slot":"Synth"})).unwrap();
    assert!(synth["groups"].is_null());
    let text = knobs(json!({"slot":"Synth","group":"hat"}))
        .unwrap_err()
        .to_string();
    assert!(text.contains("There is no group “hat”."), "{text}");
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

#[test]
fn kit_history_names_only_knobs_that_changed_from_the_previous_kit() {
    let (mut d, mut s, slot) = start();
    let drums = Instrument::Drums;
    let kits = drums.presets();
    let sub = kits.iter().position(|name| *name == "Sub Trap").unwrap();
    let studio = kits.iter().position(|name| *name == "Studio").unwrap();
    let kit = |index| {
        drums
            .preset(index)
            .unwrap()
            .into_iter()
            .collect::<BTreeMap<_, _>>()
    };
    let (studio, sub) = (kit(studio), kit(sub));
    let set_sound = json!({"do":"set_effect","slot":slot,
        "knobs":{"Kick Sound":"Deep Kick","Kick Tune":"0 st"}});
    act(&mut d, &mut s, set_sound).unwrap();

    let load = |kit| json!({"do":"set_effect","slot":slot,"preset":kit});
    let loaded = send(&mut d, &mut s, load("Sub Trap")).unwrap()["step"].clone();
    let reset = send(&mut d, &mut s, load("Studio")).unwrap()["step"].clone();
    for (step, preset) in [(&loaded, "Sub Trap"), (&reset, "Studio")] {
        let answer = read(&mut d, &mut s, json!({"kind":"history","step":step})).unwrap();
        let row = &answer["effects"][0];
        assert_eq!(row["id"], slot);
        assert_eq!(row["preset"], preset);
        // The step has saved the name, so nothing has to be guessed from the knobs.
        assert!(row["preset_inferred"].is_null());
        let mut expected = vec!["preset".to_owned()];
        for knob in drums.parameters() {
            if studio[&knob.id] != sub[&knob.id] {
                let name = format!("{} {}", knob.group, knob.name).trim().to_owned();
                if name != "Kick Sound" || preset == "Studio" {
                    expected.push(name);
                }
            }
        }
        let mut actual = texts(&row["fields"]);
        actual.sort_unstable();
        expected.sort_unstable();
        assert_eq!(actual, expected);
    }

    let reset = reset.as_u64().unwrap();
    let history = json!({"kind":"history","step":reset});
    let before = read(&mut d, &mut s, history.clone()).unwrap();
    let undo = d.undo(&mut s, reset).unwrap()["step"].as_u64().unwrap();
    assert_eq!(
        read(&mut d, &mut s, history.clone()).unwrap()["effects"],
        before["effects"]
    );
    d.undo(&mut s, undo).unwrap();
    assert_eq!(
        read(&mut d, &mut s, history).unwrap()["effects"],
        before["effects"]
    );
}

#[test]
fn pad_history_names_only_the_knobs_the_pad_changed() {
    let (mut d, mut s, slot) = start();
    let swap = json!({"do":"set_pad","slot":slot,"pad":"Snare","kit":"Brush Room"});
    let step = send(&mut d, &mut s, swap).unwrap()["step"].clone();
    let answer = read(&mut d, &mut s, json!({"kind":"history","step":step})).unwrap();
    let row = &answer["effects"][0];
    let fields = texts(&row["fields"]);
    assert!(fields.contains(&"Snare Sound"));
    assert!(fields.len() < 20 && fields.iter().all(|name| name.starts_with("Snare ")));
    assert!(row["preset"].is_null());
}

#[test]
fn history_names_a_knob_even_after_removing_its_drums() {
    let (mut d, mut s, slot) = start();
    let turn = json!({"do":"set_effect","slot":slot,"knobs":{"Kick Sweep":"12 st"}});
    let step = send(&mut d, &mut s, turn).unwrap()["step"].clone();
    act(&mut d, &mut s, json!({"do":"remove_effect","slot":slot})).unwrap();

    let answer = read(&mut d, &mut s, json!({"kind":"history","step":step})).unwrap();
    assert_eq!(answer["effects"][0]["fields"], json!(["Kick Sweep"]));
    assert_eq!(answer["effects"][0]["device"], "Drums");
}

#[test]
fn history_identifies_an_unfamiliar_knob_by_device_and_number() {
    let (mut d, mut s, _) = start();
    let drums = s
        .project()
        .tracks_in_order()
        .iter()
        .find_map(|track| s.project().instrument(track.id))
        .unwrap();
    let (track, drums) = (drums.track, drums.id);
    let future = s
        .edit(|e| {
            let device = Device::BuiltIn(BuiltIn {
                effect: u16::MAX,
                name: "Future Echo".into(),
            });
            e.add_slot(track, device, None, None)
        })
        .unwrap();
    for (task, slot, device) in [(200, drums, "Drums"), (201, future, "Future Echo")] {
        s.edit(|e| {
            e.set_agent(Some(Agent {
                name: "Band".into(),
                task,
            }));
            e.turn_knobs(slot, &[(2999, Some(1.))])?;
            e.set_agent(None);
            Ok(())
        })
        .unwrap();

        let answer = read(&mut d, &mut s, json!({"kind":"history","step":task})).unwrap();
        let row = &answer["effects"][0];
        assert_eq!(row["device"], device);
        assert_eq!(row["fields"], json!(["Unknown knob 2999"]));
    }
}
