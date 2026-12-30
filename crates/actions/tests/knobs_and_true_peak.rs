//! The knobs of several effects at once, and the level between the samples.
#[path = "../../project-session/tests/support.rs"]
mod support;

use std::collections::BTreeSet;

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request};
use moss_project_model::Automated;
use moss_project_session::{Format, Parameter};
use serde_json::{Value, json};
use support::Rig;

fn act(d: &mut ActionRunner, s: &mut Rig, actions: Value) -> Value {
    let request: Request =
        serde_json::from_value(json!({"label":"Test","actions":actions})).unwrap();
    for () in support::attempts() {
        let done = d.perform(s, &Pointing::default(), &request);
        match done.unwrap_or_else(|e| panic!("{}", e.text)) {
            Outcome::Done(answer) => return answer,
            Outcome::NotYet(_) => s.tick(),
        };
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("the request stalled")
}

fn job(d: &mut ActionRunner, s: &mut Rig, action: Value) -> Value {
    let number = act(d, s, json!([action]))["job"].as_u64().unwrap();
    for () in support::attempts() {
        s.tick();
        let job = d.job(s, number).unwrap();
        if job["finished"] == true {
            assert!(job["error"].is_null(), "{job}");
            return job["result"].clone();
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("the job stalled")
}

fn try_knobs(d: &mut ActionRunner, s: &mut Rig, mut what: Value) -> Result<Value, Problem> {
    what["kind"] = json!("knobs");
    d.read(s, &Pointing::default(), what)
}

/// As the window does it: an early question is asked again.
fn knobs(d: &mut ActionRunner, s: &mut Rig, what: Value) -> Value {
    for () in support::attempts() {
        match try_knobs(d, s, what.clone()) {
            Ok(answer) => return answer,
            Err(e) if e.is_early => s.tick(),
            Err(e) => panic!("{}", e.text),
        };
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("the knobs never arrive")
}

#[test]
fn only_turned_knobs_of_a_whole_track() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    act(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Pad"},
            {"do":"add_effect","track":"Pad","effect":"Arpeggiator","knobs":{"Rate":"1/16"}},
            {"do":"add_effect","track":"Pad","effect":"Compressor","knobs":{"Threshold":-30}},
            {"do":"add_effect","track":"Pad","effect":"Reverb"},
            {"do":"add_track","kind":"audio","name":"Voice"},
            {"do":"add_effect","track":"Voice","effect":"Gain","knobs":{"Gain":-3}}
        ]),
    );
    let answer = knobs(&mut d, &mut s, json!({"track":"Pad"}));
    let items = answer["items"].as_array().unwrap();
    let names: Vec<_> = items.iter().map(|i| i["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Arpeggiator", "Synth", "Compressor", "Reverb"]);
    assert_eq!(items[2]["knobs"], json!({"Threshold":"−30 dB"}));
    assert_eq!(items[3]["knobs"], json!({}));
    assert!(answer["knobs_are"].as_str().unwrap().contains("default"));

    // The same texts as in the list of one effect, and in the order of the request.
    let slot = items[2]["slot"].clone();
    let one = try_knobs(&mut d, &mut s, json!({"slot":slot})).unwrap();
    let threshold = (one["items"].as_array().unwrap().iter())
        .find(|k| k["name"] == "Threshold")
        .unwrap();
    assert_eq!(threshold["text"], items[2]["knobs"]["Threshold"]);
    let voice = knobs(&mut d, &mut s, json!({"track":"Voice"}));
    let gain = voice["items"][0]["slot"].clone();
    let both = knobs(&mut d, &mut s, json!({"slots":[gain, slot]}));
    let names: Vec<_> = (both["items"].as_array().unwrap().iter())
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Gain", "Compressor"]);

    act(
        &mut d,
        &mut s,
        json!([
            {"do":"add_effect","track":"Pad","effect":"Chord","as":"chord"},
            {"do":"set_midi_chord","slot":"chord","key":"C3","notes":["C3","G3"]}
        ]),
    );
    let answer = knobs(&mut d, &mut s, json!({"track":"Pad"}));
    assert_eq!(answer["items"][1]["chords"], json!({"C3":["C3","G3"]}));

    for wrong in [
        json!({"slots":[gain],"track":"Pad"}),
        json!({"slots":[gain],"slot":gain}),
        json!({"slots":["s99"]}),
        json!({"slots":["t1"]}),
        json!({"track":"Nobody"}),
    ] {
        try_knobs(&mut d, &mut s, wrong).unwrap_err();
    }
    let strip = json!({"kind":"strip","track":"Pad","slots":[gain]});
    d.read(&mut s, &Pointing::default(), strip).unwrap_err();
}

#[test]
fn a_preset_says_more_than_its_knobs() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    act(
        &mut d,
        &mut s,
        json!([{"do":"add_track","kind":"instrument","instrument":"Synth","name":"Pad","as":"pad"}]),
    );
    let read =
        |d: &mut ActionRunner, s: &mut Rig| knobs(d, s, json!({"track":"Pad"}))["items"][0].clone();
    let fresh = read(&mut d, &mut s);
    let slot = fresh["slot"].clone();
    assert_eq!(
        (&fresh["preset"], &fresh["knobs"]),
        (&Value::Null, &json!({}))
    );
    let presets = json!({"kind":"presets","slot":slot});
    let presets = d.read(&mut s, &Pointing::default(), presets).unwrap();
    let name = presets["items"][2].clone();
    act(
        &mut d,
        &mut s,
        json!([{"do":"set_effect","slot":slot,"preset":name}]),
    );
    let loaded = read(&mut d, &mut s);
    assert_eq!(loaded["preset"], name);
    assert_eq!(loaded["knobs"], json!({}));
    // A knob that is turned back to its default differs from the preset.
    let all = try_knobs(&mut d, &mut s, json!({"slot":slot})).unwrap();
    let turned = (all["items"].as_array().unwrap().iter())
        .find(|k| k["unit"] != "choice" && k["unit"] != "switch")
        .unwrap();
    let title = turned["name"].as_str().unwrap();
    let least = turned["range"][0].clone();
    act(
        &mut d,
        &mut s,
        json!([{"do":"set_effect","slot":slot,"knobs":{title:least}}]),
    );
    let turned = read(&mut d, &mut s);
    assert_eq!(turned["preset"], name);
    let keys: Vec<_> = turned["knobs"].as_object().unwrap().keys().collect();
    assert_eq!(keys, [title]);
    // What was read makes the same sound on another track.
    act(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Copy","as":"copy"},
            {"do":"add_effect","track":"copy","effect":"Synth","as":"synth","preset":turned["preset"],"knobs":turned["knobs"]}
        ]),
    );
    let copy = knobs(&mut d, &mut s, json!({"track":"Copy"}))["items"][0].clone();
    assert_eq!(copy["preset"], turned["preset"]);
    assert_eq!(copy["knobs"], turned["knobs"]);
}

#[test]
fn a_transposer_summary_keeps_more_scales_when_it_sets_scale() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    act(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Pad"},
            {"do":"add_effect","track":"Pad","effect":"Transposer","as":"scale"},
            {"do":"set_effect","slot":"scale","knobs":{"Scale":"Major","More Scales":"Song Key"}},
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Copy"},
            {"do":"add_effect","track":"Copy","effect":"Transposer"}
        ]),
    );
    let pad = knobs(&mut d, &mut s, json!({"track":"Pad"}))["items"][0].clone();
    let copy = knobs(&mut d, &mut s, json!({"track":"Copy"}))["items"][0].clone();
    assert_eq!(pad["preset"], "Song Key");
    act(
        &mut d,
        &mut s,
        json!([{"do":"set_effect","slot":copy["slot"],"preset":pad["preset"],"knobs":pad["knobs"]}]),
    );
    let original = knobs(&mut d, &mut s, json!({"slot":pad["slot"]}));
    let replayed = knobs(&mut d, &mut s, json!({"slot":copy["slot"]}));
    assert_eq!(replayed["items"], original["items"]);
}

/// 328 knobs of the Drums would fill the answer.
#[test]
fn a_preset_of_any_device_is_told_by_what_differs_from_the_default() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    for slot in s.every_device() {
        let device = s.project().slot(slot).unwrap().device.clone();
        let Some(preset) = moss_project_session::presets(&device).pop() else {
            continue;
        };
        let parameters = moss_project_session::built_in_parameters(&device).unwrap();
        let name = |knob: &Parameter| format!("{} {}", knob.group, knob.name).trim().to_owned();
        // One that the preset leaves alone is told because of its curve, and one with its name.
        let index = moss_project_session::presets(&device).len() - 1;
        let there = moss_project_session::preset_knobs(&device, index).unwrap();
        // The Root of a Transposer is the only knob that a preset leaves as it is.
        let turned = |knob: &&Parameter| {
            there
                .iter()
                .any(|it| it.0 == knob.id && it.1 != knob.default)
        };
        let mut told: BTreeSet<_> = parameters.iter().filter(turned).map(name).collect();
        let mut others = (parameters.iter()).filter(|knob| !told.contains(&name(knob)));
        let (named, moved) = (others.next().unwrap(), others.next_back().unwrap());
        let curve = Automated::Knob(slot, moved.id);
        s.edit(|e| e.add_points(curve, &[(0, 0.)])).unwrap();
        told.extend([name(named), name(moved)]);

        let track = s.project().slot(slot).unwrap().track;
        let track = s.project().track(track).unwrap().name.clone();
        let items = knobs(&mut d, &mut s, json!({"track":track}))["items"].clone();
        let id = (items.as_array().unwrap().iter())
            .find(|item| item["name"] == device.name())
            .unwrap()["slot"]
            .clone();
        let id = id.as_str().unwrap();
        let set =
            json!([{"do":"set_effect","slot":id,"preset":preset.name,"knobs":{name(named):null}}]);
        let done = act(&mut d, &mut s, set);
        let answer = done["done"][0]["knobs"][id].as_object().unwrap();
        let answer: BTreeSet<_> = answer.keys().cloned().collect();
        assert_eq!(answer, told, "{}: {}", device.name(), preset.name);
    }
}

#[test]
fn a_knob_with_a_curve_is_named_without_a_value() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    act(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"audio","name":"Voice"},
            {"do":"add_effect","track":"Voice","effect":"Compressor","knobs":{"Threshold":-30},"as":"press"},
            {"do":"write_automation","target":{"slot":"press","knob":"Threshold"},"from":"1","to":"3","line":[-30,-10]}
        ]),
    );
    let answer = knobs(&mut d, &mut s, json!({"track":"Voice"}));
    let item = &answer["items"][0];
    assert_eq!(item["automated"], json!(["Threshold"]));
    assert_eq!(item["knobs"], json!({}));
}

#[test]
fn a_plug_in_is_asked_until_it_has_answered() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let (_, organ) = s.add_instrument("Organ");
    s.until("catalog", |s| s.plugin_parameters(organ).is_some());
    let what = json!({"track":"Organ"});
    let early = try_knobs(&mut d, &mut s, what.clone()).unwrap_err();
    assert!(early.is_early, "{}", early.text);
    let answer = knobs(&mut d, &mut s, what.clone());
    assert_eq!(answer["items"][0]["knobs"], json!({}));
    s.plugin().turn_knob(51);
    s.until("the turned knob", |s| {
        s.plugin_parameter(organ, 7).is_some_and(|v| v > 0.1)
    });
    let answer = knobs(&mut d, &mut s, what.clone());
    assert_eq!(answer["items"][0]["knobs"], json!({"Knob 0":"20%"}));

    s.plugin().crash();
    s.until("crash", |s| {
        matches!(
            s.slot_state(organ).status,
            moss_project_session::SlotStatus::Crashed(_)
        )
    });
    let answer = try_knobs(&mut d, &mut s, what).unwrap();
    assert!(answer["items"][0]["unknown"].is_string(), "{answer}");
    assert!(answer["items"][0]["knobs"].is_null(), "{answer}");
}

#[test]
fn tops_between_the_samples_are_measured() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    // A quarter of the rate, 45 degrees late: every sample is 3 dB under the top.
    let path = s.folder().join("Tone.wav");
    let tone: Vec<f32> = (0..48000 * 4)
        .map(|i| (std::f64::consts::FRAC_PI_4 * (2 * i + 1) as f64).sin() as f32)
        .collect();
    moss_media_files::write_wav(&path, &tone, 48000., 1, Format::Float32).unwrap();
    job(
        &mut d,
        &mut s,
        json!({"do":"import_audio","path":path,"at":"1"}),
    );
    let close = |v: &Value, to: f64| (v.as_f64().unwrap() - to).abs() <= 0.4;
    // The region begins and ends in the middle of the tone, which adds a top there.
    let region = job(&mut d, &mut s, json!({"do":"measure","region":"r1"}));
    assert_eq!(region["peak_dbfs"], -3.0, "{region}");
    assert!(
        region["true_peak_dbtp"].as_f64().unwrap() > -0.4,
        "{region}"
    );
    // Normalizing goes by the same peak.
    let normalize = json!({"do":"normalize_regions","regions":"r1","true_peak_dbtp":-1});
    let gain = job(&mut d, &mut s, normalize)["gain_db"]["r1"].clone();
    let top = gain.as_f64().unwrap() + region["true_peak_dbtp"].as_f64().unwrap();
    assert!((top + 1.).abs() < 0.06, "{gain}");
    for what in [json!({}), json!({"track":"Tone"})] {
        let mut measure = json!({"do":"measure","from":"1.2","to":"2.2"});
        (measure.as_object_mut().unwrap()).extend(what.as_object().unwrap().clone());
        let mix = job(&mut d, &mut s, measure);
        let peak = mix["peak_dbfs"].as_f64().unwrap();
        assert!(close(&mix["true_peak_dbtp"], peak + 3.), "{mix}");
    }
    // The tables stay as short as they are.
    let table = job(&mut d, &mut s, json!({"do":"measure","each":"1 beat"}));
    assert!(!table["columns"].to_string().contains("true"), "{table}");
    let silence = json!({"do":"measure","from":"20","to":"21"});
    let silence = job(&mut d, &mut s, silence);
    assert_eq!(silence["true_peak_dbtp"], Value::Null);
}

#[test]
fn an_agent_draws_and_reads_a_pattern() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    act(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Pad","as":"pad"},
            {"do":"add_effect","track":"pad","effect":"Arpeggiator","as":"arp"},
            {"do":"add_effect","track":"pad","effect":"Chord"}
        ]),
    );
    let summary = |d: &mut ActionRunner, s: &mut Rig, i: usize| {
        knobs(d, s, json!({"track":"Pad"}))["items"][i].clone()
    };
    let fresh = summary(&mut d, &mut s, 0);
    let (slot, chord) = (
        fresh["slot"].clone(),
        summary(&mut d, &mut s, 1)["slot"].clone(),
    );
    assert_eq!(fresh["pattern"], Value::Null);

    let draw = |mut drawn: Value| {
        drawn["do"] = json!("set_midi_pattern");
        if drawn["slot"].is_null() {
            drawn["slot"] = slot.clone();
        }
        json!([drawn])
    };
    let steps = s.history().len();
    let drawn = json!({"steps":"x.-CLHxx","velocity":[100,60,80],"hits":[1,1,1,4]});
    let done = act(&mut d, &mut s, draw(drawn));
    assert_eq!(s.history().len(), steps + 1);
    // What is left of a lane is neutral, and it is written out.
    let whole = json!({"steps":"x.-CLHxx","velocity":[100,60,80],"hits":[1,1,1,4,1,1,1,1]});
    assert_eq!(done["done"][0]["pattern"], whole);
    let one = try_knobs(&mut d, &mut s, json!({"slot":slot})).unwrap();
    assert_eq!(one["pattern"], whole);
    let item = summary(&mut d, &mut s, 0);
    assert_eq!(item["pattern"], whole);
    assert_eq!(item["knobs"]["Steps"], json!("8"));
    assert_eq!(item["knobs"]["Velocity Steps"], json!("3"));

    // One step in the middle leaves the others alone.
    act(
        &mut d,
        &mut s,
        draw(json!({"from":2,"steps":"H","chance":[50]})),
    );
    let item = summary(&mut d, &mut s, 0);
    assert_eq!(item["pattern"]["steps"], "xH-CLHxx");
    assert_eq!(
        item["pattern"]["chance"],
        json!([100, 50, 100, 100, 100, 100, 100, 100])
    );
    assert_eq!(item["pattern"]["velocity"], json!([100, 60, 80]));

    // What was read makes the same pattern on another track.
    let mut again = item["pattern"].clone();
    again["do"] = json!("set_midi_pattern");
    again["slot"] = json!("copy");
    act(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Copy"},
            {"do":"add_effect","track":"Copy","effect":"Arpeggiator","as":"copy","preset":"Found Riff"},
            again,
            {"do":"set_effect","slot":"copy","knobs":item["knobs"]}
        ]),
    );
    let copy = knobs(&mut d, &mut s, json!({"track":"Copy"}))["items"][0].clone();
    assert_eq!(copy["pattern"]["steps"], item["pattern"]["steps"]);
    assert_eq!(copy["pattern"]["velocity"], item["pattern"]["velocity"]);

    let before = s.editor().document().clone();
    for (wrong, says) in [
        (json!({}), "at least one"),
        (json!({"steps":"x.y"}), "no step"),
        (json!({"steps":""}), "1 to 32"),
        (json!({"velocity":[100,201]}), "0 to 200"),
        (json!({"length":vec![50; 9]}), "8 steps"),
        (json!({"from":8,"steps":"xx"}), "8 steps"),
        (json!({"from":0,"steps":"x"}), "8 steps"),
        (json!({"from":u64::MAX,"steps":"xx"}), "8 steps"),
        (json!({"slot":chord,"steps":"x"}), "Arpeggiator"),
    ] {
        let request: Request =
            serde_json::from_value(json!({"label":"Test","actions":draw(wrong.clone())})).unwrap();
        let refused = d.perform(&mut s, &Pointing::default(), &request);
        let Err(why) = refused else {
            panic!("{wrong} was done")
        };
        assert!(why.text.contains(says), "{wrong}: {}", why.text);
    }
    assert_eq!(*s.editor().document(), before);
}

#[test]
fn a_preset_of_a_midi_effect_says_what_it_is_good_for() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let mut read = |slot: &str| {
        let what = json!({"kind":"presets","slot":slot});
        d.read(&mut s, &Pointing::default(), what).unwrap()
    };
    for effect in ["Arpeggiator", "Note Repeater", "Randomizer"] {
        let presets = read(effect);
        let names = presets["items"].as_array().unwrap();
        assert!(names.len() >= 12);
        for name in names {
            let purpose = &presets["good_for"][name.as_str().unwrap()];
            assert!(purpose.as_str().is_some_and(|p| p.len() > 3), "{name}");
        }
    }
    assert_eq!(read("Synth")["good_for"], Value::Null);
    act(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Pad"},
            {"do":"add_effect","track":"Pad","effect":"Arpeggiator","preset":"Rubber Line"}
        ]),
    );
    // Its name says all of its pattern.
    let item = knobs(&mut d, &mut s, json!({"track":"Pad"}))["items"][0].clone();
    assert_eq!(item["preset"], "Rubber Line");
    assert_eq!(
        (&item["knobs"], &item["pattern"]),
        (&json!({}), &Value::Null)
    );
}

/// Whoever cannot type ♯ writes C# or Db. The nearest name would be another note.
#[test]
fn a_note_in_the_name_of_a_knob_has_several_spellings() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let added = json!([
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Pad"},
        {"do":"add_effect","track":"Pad","effect":"Transposer"}
    ]);
    act(&mut d, &mut s, added);
    let read =
        |d: &mut ActionRunner, s: &mut Rig| knobs(d, s, json!({"track":"Pad"}))["items"][0].clone();
    let slot = read(&mut d, &mut s)["slot"].clone();
    for name in ["Own C♯", "Own C#", "own db", "Own D♭"] {
        for value in [json!("On"), Value::Null] {
            let text = value.as_str().unwrap_or("Off");
            let set = json!([{"do":"set_effect","slot":slot,"knobs":{name:text}}]);
            act(&mut d, &mut s, set);
            // Only what differs from the default is here.
            let turned = read(&mut d, &mut s)["knobs"].take();
            assert_eq!(turned["Own C♯"], value, "{name}: {turned}");
            assert_eq!(turned["Own C"], Value::Null, "{name}: {turned}");
        }
    }
    let wrong = json!([{"do":"set_effect","slot":slot,"knobs":{"Own H":"On"}}]);
    let wrong = serde_json::from_value(json!({"label":"Test","actions":wrong})).unwrap();
    assert!(d.perform(&mut s, &Pointing::default(), &wrong).is_err());
}
