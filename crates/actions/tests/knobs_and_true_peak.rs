//! The knobs of several effects at once, and the level between the samples.
#[path = "../../project-session/tests/support.rs"]
mod support;

use std::collections::{BTreeMap, BTreeSet};

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request};
use moss_project_model::{
    Agent, Automated, Clock, Editor, Person, PersonId, SlotId, TICKS_PER_WHOLE, TrackKind,
};
use moss_project_session::instrument_presets::load;
use moss_project_session::{Effect, FactoryDevice, Format, Instrument, Parameter, Session};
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

/// The dry and the wet sound of an effect that has just been read, as the song has them.
fn levels(d: &mut ActionRunner, s: &mut Rig, item: &Value) -> [f64; 2] {
    let what = json!({"kind":"knobs","slot":item["slot"]});
    let all = d.read(s, &Pointing::default(), what).unwrap();
    let all = all["items"].as_array().unwrap();
    ["Dry", "Wet"].map(|name| {
        let knob = all.iter().find(|knob| knob["name"] == name).unwrap();
        knob["fixed"].as_f64().unwrap()
    })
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

/// `set_effect` loads the person's preset with that name, so its name is no description of ours.
#[test]
fn a_knob_summary_names_no_preset_that_a_person_has_replaced() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    act(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Pad"},
            {"do":"add_effect","track":"Pad","effect":"Arpeggiator","as":"arp"},
            {"do":"add_effect","track":"Pad","effect":"Arpeggiator","as":"other","knobs":{"Swing":"70%"}}
        ]),
    );
    let track = s.project().tracks_in_order()[0].id;
    let [slot, other] = [0, 1].map(|n| s.project().midi_slots(track)[n].id);
    let name = "Falling Eighths";
    let presets = s.instrument_presets();
    let arpeggiator =
        moss_project_session::FactoryDevice::Midi(moss_project_session::MidiEffect::Arpeggiator);
    let ours = presets.named(arpeggiator, name).unwrap();
    let values: Vec<_> = (ours.sound().unwrap().values.iter())
        .map(|(id, value)| (*id, Some(*value)))
        .collect();
    s.turn_knobs(slot, &values).unwrap();
    let read =
        |d: &mut ActionRunner, s: &mut Rig| knobs(d, s, json!({"track":"Pad"}))["items"][0].clone();
    let before = read(&mut d, &mut s);
    assert_eq!(before["preset"], name);
    assert_eq!(before["knobs"], json!({}));

    s.save_instrument_preset(other, name, "", None, true)
        .unwrap();
    let after = read(&mut d, &mut s);
    assert_ne!(after["preset"], name);
    assert_ne!(after["knobs"], json!({}));
}

#[test]
fn names_of_older_versions_are_understood_and_the_answer_has_the_new_ones() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let answer = act(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Pad"},
            {"do":"add_effect","track":"Pad","effect":"Arpeggiator","knobs":{"Rate":"1/4."}},
            {"do":"add_effect","track":"Pad","effect":"Note Repeater","knobs":{"Velocity":-9,"Interval":"1/8T"}},
            {"do":"add_effect","track":"Pad","effect":"Randomizer","knobs":{"Velocity":24,"Delay Ticks":120}},
            {"do":"add_effect","track":"Pad","effect":"Gate","knobs":{"Filter":"Low Cut"}},
            {"do":"add_effect","track":"Pad","effect":"Compressor","knobs":{"Filter":"High Cut"}}
        ]),
    );
    let turned = [
        json!({"Rate":{"fixed":0.0,"text":"1/4 D"}}),
        json!({"Velocity Step":{"fixed":-9.0,"text":"−9"},"Interval":{"fixed":5.0,"text":"1/8 T"}}),
        json!({"Random Velocity":{"fixed":24.0,"text":"24"},"Delay":{"fixed":120.0,"text":"120 ticks"}}),
        json!({"Filter 2":{"fixed":1.0,"text":"Low Cut"}}),
        json!({"Filter 2":{"fixed":2.0,"text":"High Cut"}}),
    ];
    for (index, turned) in turned.iter().enumerate() {
        let slots = answer["done"][index + 1]["knobs"].as_object().unwrap();
        assert!(slots.values().eq([turned]), "{slots:?}");
    }
    for (old, preset) in [
        ("Classic", "Plain Notes"),
        ("One Shot", "Whole Hits"),
        ("Slice", "Loop Pieces"),
    ] {
        let sampler = json!([{"do":"add_track","kind":"instrument","instrument":"Sampler","name":old,"preset":old}]);
        act(&mut d, &mut s, sampler);
        let sampler = &knobs(&mut d, &mut s, json!({"track":old}))["items"][0];
        assert_eq!(sampler["preset"], preset);
        assert_eq!(sampler["knobs"], json!({}));
    }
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
    let name = presets["items"][2]["name"].clone();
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
fn a_delay_is_loaded_by_its_purpose() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    // Before one is inserted.
    let read = json!({"kind":"presets","slot":"Delay"});
    let presets = d.read(&mut s, &Pointing::default(), read).unwrap();
    let presets = presets["items"].as_array().unwrap();
    assert_eq!(presets.len(), Effect::Delay.presets().len());
    for preset in presets {
        assert!(!preset["good_for"].as_str().unwrap().is_empty(), "{preset}");
    }
    let answer = act(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"audio","name":"Voice","as":"voice"},
            {"do":"add_track","kind":"bus","name":"Echo","as":"echo"},
            {"do":"add_send","track":"voice","to":"echo"},
            {"do":"add_effect","track":"voice","effect":"Delay","preset":"vocal quarter","knobs":{"Feedback":50}},
            {"do":"add_effect","track":"echo","effect":"Delay","preset":"Dub Echo"}
        ]),
    );
    // The answer tells what the preset has moved, and the knob that was asked for.
    let told = answer["done"][3]["knobs"].as_object().unwrap();
    let told = told.values().next().unwrap().as_object().unwrap();
    assert_eq!(told["Note"]["text"], "1/4");
    assert_eq!(told["Feedback"]["fixed"], 50.);
    assert!(!told.contains_key("Drive"), "{told:?}");

    let mut one = |track: &str| {
        let q = json!({"track":track});
        knobs(&mut d, &mut s, q)["items"][0].clone()
    };
    let voice = one("Voice");
    assert_eq!(voice["preset"], "Vocal Quarter");
    assert_eq!(voice["knobs"], json!({"Feedback":"50 %"}));
    let echo = one("Echo");
    assert_eq!(echo["preset"], "Dub Echo");
    assert_eq!(echo["knobs"], json!({}));
    let levels = levels(&mut d, &mut s, &echo);
    assert_eq!(levels, [0., 100.], "a bus gives only the echoes");

    let undone = answer["step"].as_u64().unwrap();
    d.undo(&mut s, undone).unwrap();
    assert!(s.project().tracks_in_order().is_empty());
}

/// The notes of the Delay promise that this works.
#[test]
fn an_agent_throws_one_word_and_holds_the_echo() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    act(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"audio","name":"Voice"},
            {"do":"add_effect","track":"Voice","effect":"Delay","preset":"Vocal Throw","knobs":{"Input":0},"as":"echo"},
            {"do":"write_automation","target":{"slot":"echo","knob":"Input"},"from":"2.3","to":"3.1","hold":100},
            {"do":"write_automation","target":{"slot":"echo","knob":"Freeze"},"from":"4.1","to":"6.1","hold":"On"}
        ]),
    );
    let answer = knobs(&mut d, &mut s, json!({"track":"Voice"}));
    let item = &answer["items"][0];
    assert_eq!(item["preset"], "Vocal Throw");
    assert_eq!(item["automated"], json!(["Input", "Freeze"]));

    let slot = item["slot"].clone();
    let one = try_knobs(&mut d, &mut s, json!({"slot":slot})).unwrap();
    let before = try_knobs(&mut d, &mut s, json!({"slot":"Delay"})).unwrap();
    for note in ["feedback", "input", "freeze"] {
        assert!(one[note].is_string(), "{note}");
        assert_eq!(one[note], before[note]);
    }
    let track = s.project().tracks_in_order()[0].id;
    let slot = s.project().slots(track)[0].id;
    let at = |s: &Rig, id: u16, bars: f64| {
        let curve = s.project().curve(Automated::Knob(slot, id)).unwrap();
        let unit = curve.at(bars * TICKS_PER_WHOLE as f64);
        Effect::Delay.parameter(id).unwrap().from_unit(unit)
    };
    let (input, freeze) = (21, 22);
    assert_eq!(
        [1., 1.75, 2.25].map(|bars| at(&s, input, bars)),
        [0., 100., 0.]
    );
    assert_eq!(
        [2.5, 4., 5.5].map(|bars| at(&s, freeze, bars)),
        [0., 1., 0.]
    );
}

#[test]
fn a_reverb_is_loaded_by_its_purpose() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    // Before one is inserted.
    let read = json!({"kind":"presets","slot":"Reverb"});
    let presets = d.read(&mut s, &Pointing::default(), read).unwrap();
    let presets = presets["items"].as_array().unwrap();
    assert!(presets.iter().any(|preset| preset["name"] == "Vocal Hall"));
    for preset in presets {
        assert!(!preset["good_for"].as_str().unwrap().is_empty(), "{preset}");
    }
    act(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"audio","name":"Voice","as":"voice"},
            {"do":"add_track","kind":"bus","name":"Space","as":"space"},
            {"do":"add_send","track":"voice","to":"space"},
            {"do":"add_effect","track":"voice","effect":"Reverb","preset":"vocal hall","knobs":{"Decay":"3 s"}},
            {"do":"add_effect","track":"space","effect":"Reverb","preset":"Cathedral"}
        ]),
    );
    let mut one = |track: &str| {
        let q = json!({"track":track});
        knobs(&mut d, &mut s, q)["items"][0].clone()
    };
    let voice = one("Voice");
    assert_eq!(voice["preset"], "Vocal Hall");
    assert_eq!(voice["knobs"].as_object().unwrap().len(), 1, "{voice}");
    let space = one("Space");
    assert_eq!(space["preset"], "Cathedral");
    assert_eq!(space["knobs"], json!({}));
    let levels = levels(&mut d, &mut s, &space);
    assert_eq!(levels, [0., 100.], "a bus gives only the wet sound");
}

#[test]
fn a_preset_request_keeps_its_knob_override_after_a_merge() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let voice = s
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    let slot = s.insert_effect(voice, Effect::Reverb, None).unwrap();
    s.turn_knobs(slot, &[(2, Some(3.))]).unwrap();
    let person = Person {
        id: PersonId::from_raw(2),
        name: "Ben".into(),
        colour: None,
    };
    let mut ben = Editor::with_session(person, 2, Clock::fixed(1));
    let start = s.editor().history_len();
    ben.receive((1..).zip(s.editor().changes_since(0).cloned()))
        .unwrap();
    let preset = &FactoryDevice::Fx(Effect::Reverb).presets()[0];
    load(&mut ben, slot, preset).unwrap();
    assert_eq!(ben.project().slot(slot).unwrap().knobs.get(&2), Some(&1.8));

    // Anna's preset wins even though her override returns to the old value.
    s.edit(|e| {
        e.set_clock_correction(1000);
        Ok(())
    })
    .unwrap();
    let id = knobs(&mut d, &mut s, json!({"track":"Voice"}))["items"][0]["slot"].clone();
    act(
        &mut d,
        &mut s,
        json!([{"do":"set_effect","slot":id,"preset":"Vocal Hall","knobs":{"Decay":"3 s"}}]),
    );
    let next = ben.seen() + 1;
    ben.receive((next..).zip(s.editor().changes_since(start).cloned()))
        .unwrap();
    let stands = |id| Session::knob_in(ben.project(), slot, id, None);
    assert_eq!(stands(0), Some(1.));
    assert_eq!(stands(2), Some(3.));
}

#[test]
fn a_compressor_is_loaded_by_its_purpose() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    // Before one is inserted, and for each of the four.
    for effect in [
        Effect::Compressor,
        Effect::Limiter,
        Effect::Gate,
        Effect::Gain,
    ] {
        let read = json!({"kind":"presets","slot":effect.name()});
        let presets = d.read(&mut s, &Pointing::default(), read).unwrap();
        let presets = presets["items"].as_array().unwrap();
        assert_eq!(presets.len(), effect.presets().len());
        assert!(presets.len() >= 12);
        for preset in presets {
            assert!(!preset["good_for"].as_str().unwrap().is_empty(), "{preset}");
        }
    }
    let answer = act(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"audio","name":"Voice","as":"voice"},
            {"do":"add_effect","track":"voice","effect":"Compressor","preset":"vocal level","knobs":{"Mix":80}},
            {"do":"add_effect","track":"voice","effect":"Gain","knobs":{"Gain":-6}}
        ]),
    );
    // The answer tells what the preset has moved, and the knob that was asked for.
    let told = answer["done"][1]["knobs"].as_object().unwrap();
    let told = told.values().next().unwrap().as_object().unwrap();
    assert_eq!(told["Character"]["text"], "Opto");
    assert_eq!(told["Mix"]["fixed"], 80.);
    assert!(!told.contains_key("Hold"), "{told:?}");

    let voice = knobs(&mut d, &mut s, json!({"track":"Voice"}));
    assert_eq!(voice["items"][0]["preset"], "Vocal Level");
    assert_eq!(voice["items"][0]["knobs"], json!({"Mix":"80 %"}));
    // The name of a preset that moves a single knob would say less than the knob.
    let gain = &voice["items"][1];
    assert_eq!(gain["preset"], Value::Null);
    assert_eq!(gain["knobs"], json!({"Gain":"−6 dB"}));

    let undone = answer["step"].as_u64().unwrap();
    d.undo(&mut s, undone).unwrap();
    assert!(s.project().tracks_in_order().is_empty());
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
            {"do":"set_effect","slot":"scale","knobs":{"Scale":"Major","More Scales":"Song Key","Outside Notes":"Leave Out"}},
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Copy"},
            {"do":"add_effect","track":"Copy","effect":"Transposer"}
        ]),
    );
    let pad = knobs(&mut d, &mut s, json!({"track":"Pad"}))["items"][0].clone();
    let copy = knobs(&mut d, &mut s, json!({"track":"Copy"}))["items"][0].clone();
    assert_eq!(pad["preset"], "Only Song Notes");
    act(
        &mut d,
        &mut s,
        json!([{"do":"set_effect","slot":copy["slot"],"preset":pad["preset"],"knobs":pad["knobs"]}]),
    );
    let original = knobs(&mut d, &mut s, json!({"slot":pad["slot"]}));
    let replayed = knobs(&mut d, &mut s, json!({"slot":copy["slot"]}));
    assert_eq!(replayed["items"], original["items"]);
}

fn name(knob: &Parameter) -> String {
    format!("{} {}", knob.group, knob.name).trim().to_owned()
}

/// As an agent calls a slot.
fn id_of(d: &mut ActionRunner, s: &mut Rig, slot: SlotId) -> String {
    let there = s.project().slot(slot).unwrap().clone();
    let track = s.project().track(there.track).unwrap().name.clone();
    let items = knobs(d, s, json!({"track":track}))["items"].clone();
    let mut items = items.as_array().unwrap().iter();
    let item = items.find(|item| item["name"] == there.device.name());
    item.unwrap()["slot"].as_str().unwrap().to_owned()
}

#[test]
fn history_uses_parameter_titles_for_every_built_in_device() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    for (i, slot) in s.every_device().into_iter().enumerate() {
        let there = s.project().slot(slot).unwrap();
        let device = there.device.clone();
        let Some(parameters) = moss_project_session::built_in_parameters(&device) else {
            assert_eq!(device.name(), Instrument::WaveSynth.name());
            continue;
        };
        let knob = &parameters[0];
        let value = if knob.default == knob.from_unit(0.) {
            knob.from_unit(1.)
        } else {
            knob.from_unit(0.)
        };
        let task = 100 + i as u64;
        s.edit(|e| {
            e.set_agent(Some(Agent {
                name: "Band".into(),
                task,
            }));
            e.turn_knobs(slot, &[(knob.id, Some(value))])?;
            e.set_agent(None);
            Ok(())
        })
        .unwrap();
        let what = json!({"kind":"history","step":task});
        let answer = d.read(&mut s, &Pointing::default(), what).unwrap();
        assert_eq!(
            answer["effects"][0]["fields"],
            json!([name(knob)]),
            "{}",
            device.name()
        );
    }
}

#[test]
fn history_compares_a_knob_at_the_end_of_the_whole_step() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let voice = s
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    let slot = s.insert_effect(voice, Effect::Reverb, None).unwrap();
    let agent = Agent {
        name: "Band".into(),
        task: 100,
    };
    s.edit(|e| {
        e.set_agent(Some(agent.clone()));
        e.turn_knobs(slot, &[(2, Some(3.))])?;
        e.set_agent(None);
        e.turn_knobs(slot, &[(2, Some(4.))])?;
        e.set_agent(Some(agent));
        e.set_knobs(slot, &[(2, Some(4.)), (0, Some(2.))])?;
        e.set_agent(None);
        Ok(())
    })
    .unwrap();

    let what = json!({"kind":"history","step":100});
    let answer = d.read(&mut s, &Pointing::default(), what).unwrap();
    let row = &answer["effects"][0];
    assert_eq!(row["fields"], json!(["Type"]));
    assert!(row["preset"].is_null());
}

/// Loads a preset as a Moss up to 0.2.14 does, which does not save its name, and turns these knobs
/// of it. Gives the step.
fn load_without_a_name(s: &mut Rig, slot: SlotId, name: &str, turned: &[(u16, f64)]) -> u64 {
    let there = s.project().slot(slot).unwrap();
    let device = FactoryDevice::of(&there.device).unwrap();
    let preset = device.presets().iter().find(|it| it.name == name).unwrap();
    let mut knobs: BTreeMap<_, _> = preset.knobs_in(s.project(), there).into_iter().collect();
    knobs.extend(turned.iter().copied());
    let usual = |id| device.parameter(id).unwrap().default;
    let stored = knobs.into_iter();
    let stored = stored.map(|(id, value)| (id, Some(value).filter(|it| *it != usual(id))));
    let stored: Vec<_> = stored.collect();
    let task = 100;
    s.edit(|e| {
        e.set_agent(Some(Agent {
            name: "Band".into(),
            task,
        }));
        e.set_knobs(slot, &stored)?;
        e.set_agent(None);
        Ok(())
    })
    .unwrap();
    task
}

fn effect_in_step(d: &mut ActionRunner, s: &mut Rig, step: impl Into<Value>) -> Value {
    let what = json!({"kind":"history","step":step.into()});
    d.read(s, &Pointing::default(), what).unwrap()["effects"][0].clone()
}

#[test]
fn history_recognizes_the_preset_on_a_bus_fed_by_sends() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let voice = (s.edit(|e| e.add_track(TrackKind::Audio, "Voice", None))).unwrap();
    let (_, space) = (s.edit(|e| e.add_send_to_new_bus(voice, "Space"))).unwrap();
    let slot = s.insert_effect(space, Effect::Reverb, None).unwrap();
    let step = load_without_a_name(&mut s, slot, "Cathedral", &[]);
    s.edit(|e| e.move_slot(slot, voice, 0)).unwrap();
    let row = effect_in_step(&mut d, &mut s, step);
    assert_eq!(row["preset"], "Cathedral");
    assert_eq!(row["preset_inferred"], true);
}

#[test]
fn wet_only_levels_on_an_audio_track_do_not_match_a_factory_preset() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let voice = (s.edit(|e| e.add_track(TrackKind::Audio, "Voice", None))).unwrap();
    let slot = s.insert_effect(voice, Effect::Reverb, None).unwrap();
    let levels = ["Dry", "Wet"].map(|name| {
        let mut knobs = Effect::Reverb.parameters().iter();
        knobs.find(|knob| knob.name == name).unwrap().id
    });
    let turned = [(levels[0], 0.), (levels[1], 100.)];
    let step = load_without_a_name(&mut s, slot, "Cathedral", &turned);
    let row = effect_in_step(&mut d, &mut s, step);
    assert!(row["preset"].is_null());
    assert!(row["fields"].as_array().unwrap().contains(&json!("Wet")));
}

/// Whoever has written nothing but the values of another preset has chosen that one.
#[test]
fn history_marks_a_factory_match_as_inferred() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let voice = (s.edit(|e| e.add_track(TrackKind::Audio, "Voice", None))).unwrap();
    let slot = s.insert_effect(voice, Effect::Gain, None).unwrap();
    let mut knobs = Effect::Gain.parameters().iter();
    let side = knobs.find(|knob| knob.name == "Side Level").unwrap().id;
    let step = load_without_a_name(&mut s, slot, "Wider", &[(side, -6.)]);
    let row = effect_in_step(&mut d, &mut s, step);
    assert_eq!(row["preset"], "Narrower");
    assert_eq!(row["preset_inferred"], true);
}

/// Also with knobs that somebody wanted elsewhere than the preset has them.
#[test]
fn history_gives_the_name_that_a_step_has_saved() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let done = act(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"audio","name":"Voice"},
            {"do":"add_effect","track":"Voice","effect":"Gain","preset":"Wider",
             "knobs":{"Side Level":-6}}
        ]),
    );
    let row = effect_in_step(&mut d, &mut s, done["step"].clone());
    assert_eq!(row["preset"], "Wider");
    assert!(row["preset_inferred"].is_null());
    assert!((row["fields"].as_array().unwrap()).contains(&json!("Side Level")));
}

#[test]
fn history_names_changed_steps_and_chord_notes() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let made = act(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","name":"Keys"},
            {"do":"add_effect","track":"Keys","effect":"Arpeggiator"},
            {"do":"add_effect","track":"Keys","effect":"Chord"}
        ]),
    );
    let arp = &made["done"][1]["slot"];
    let chord = &made["done"][2]["slot"];
    let done = act(
        &mut d,
        &mut s,
        json!([
            {"do":"set_midi_pattern","slot":arp,"steps":"x.","velocity":[100,60]},
            {"do":"set_midi_chord","slot":chord,"key":"C3","notes":["G3"]}
        ]),
    );
    let what = json!({"kind":"history","step":done["step"]});
    let answer = d.read(&mut s, &Pointing::default(), what).unwrap();
    let effects = answer["effects"].as_array().unwrap();
    let fields = |slot: &Value| {
        effects.iter().find(|row| &row["id"] == slot).unwrap()["fields"]
            .as_array()
            .unwrap()
    };
    assert!(fields(arp).contains(&json!("Step 2")));
    assert!(fields(arp).contains(&json!("Velocity 2")));
    assert!(!fields(arp).contains(&json!("Velocity 1")));
    assert!(fields(chord).contains(&json!("C3 Chord Note 1")));
}

/// The preset stands already where the agent of Anna loads it with a knob of its own, and nobody
/// there has heard yet that Ben has loaded another one. Hers is the later one.
#[test]
fn a_preset_that_stands_already_is_whole_for_everybody_with_a_knob() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let mut slots = Vec::new();
    for slot in s.every_device() {
        let device = s.project().slot(slot).unwrap().device.clone();
        let device = FactoryDevice::of(&device).unwrap();
        let last = device.presets().len();
        if last > 1 {
            s.load_preset(slot, last - 1).unwrap();
            slots.push((slot, device, last - 1));
        }
    }
    let person = Person {
        id: PersonId::from_raw(2),
        name: "Ben".into(),
        colour: None,
    };
    let mut ben = Editor::with_session(person, 2, Clock::fixed(1));
    let start = s.editor().history_len();
    ben.receive((1..).zip(s.editor().changes_since(0).cloned()))
        .unwrap();
    for (slot, device, _) in &slots {
        load(&mut ben, *slot, &device.presets()[0]).unwrap();
    }
    s.edit(|e| {
        e.set_clock_correction(1000);
        Ok(())
    })
    .unwrap();
    let mut requests = Vec::new();
    for (slot, device, last) in &slots {
        let preset = &device.presets()[*last];
        let there = preset.knobs();
        // One that the preset moves goes back. The Q comes along with a Type.
        let parameters = device.parameters();
        let moves = |knob: &&Parameter| {
            let mut there = there.iter().filter(|it| it.0 == knob.id);
            knob.name != "Type" && there.any(|it| it.1 != knob.default)
        };
        let knob = parameters.iter().find(moves).unwrap();
        let id = id_of(&mut d, &mut s, *slot);
        let set = json!([
            {"do":"set_effect","slot":id,"preset":preset.name,"knobs":{name(knob):null}}
        ]);
        act(&mut d, &mut s, set.clone());
        requests.push(set);
    }
    let next = ben.seen() + 1;
    ben.receive((next..).zip(s.editor().changes_since(start).cloned()))
        .unwrap();
    for (slot, device, _) in &slots {
        let [anna, ben] = [s.project(), ben.project()].map(|p| &p.slot(*slot).unwrap().knobs);
        assert_eq!(anna, ben, "{}", device.name());
    }
    // What already is as it shall be is no step for Cmd-Z.
    let steps = s.editor().history_len();
    for set in requests {
        act(&mut d, &mut s, set.clone());
        assert_eq!(s.editor().history_len(), steps, "{set}");
    }
}

/// 328 knobs of the Drums would fill the answer.
#[test]
fn a_preset_of_any_device_is_told_by_what_differs_from_the_default() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    for slot in s.every_device() {
        let device = FactoryDevice::of(&s.project().slot(slot).unwrap().device).unwrap();
        // A sound of a Wave Synth sets so many that an agent reads them when it needs them.
        if device == FactoryDevice::Instrument(Instrument::WaveSynth) {
            continue;
        }
        let preset = device.presets().last().unwrap();
        let parameters = device.parameters();
        // One that the preset leaves alone is told because of its curve, and one with its name.
        let there = preset.knobs();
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

        let id = &id_of(&mut d, &mut s, slot);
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
        let presets = presets["items"].as_array().unwrap();
        assert!(presets.len() >= 12);
        for preset in presets {
            let purpose = preset["good_for"].as_str();
            assert!(purpose.is_some_and(|p| p.len() > 3), "{preset}");
        }
    }
    let synth = read("Synth");
    let mut synth = synth["items"].as_array().unwrap().iter();
    assert!(synth.all(|preset| preset["good_for"].is_null()));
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
