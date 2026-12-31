//! Check query results and pagination.

#[path = "../../project-session/tests/support.rs"]
mod support;
use moss_actions::{ActionRunner, Outcome, Pointing, Request};
use moss_project_model::Automated;
use moss_project_session::{Effect, Hand, PersonState, computer};
use serde_json::{Value, json};
use support::{Rig, until};

fn run(d: &mut ActionRunner, s: &mut Rig, actions: Value) {
    // Exercise number parsing as well as the in-memory JSON representation.
    let request: Request =
        serde_json::from_str(&json!({"label":"Copy","actions":actions}).to_string()).unwrap();
    let Outcome::Done(_) = d.perform(s, &Pointing::default(), &request).unwrap() else {
        panic!("unexpected background work")
    };
}
fn read(d: &mut ActionRunner, s: &mut Rig, q: Value) -> Value {
    d.read(s, &Pointing::default(), q).unwrap()
}
fn start() -> (ActionRunner, Rig) {
    let (mut d, mut s) = (ActionRunner::new("Reader"), Rig::new("Anna"));
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","name":"Keys"},
            {"do":"add_track","kind":"bus","name":"Room"},
            {"do":"add_effect","track":"Keys","effect":"EQ"}
        ]),
    );
    (d, s)
}

// Compare actual stored values and ticks, independently of display formatting and new IDs.
fn contents(s: &Rig) -> Value {
    let p = s.project();
    let clip = p.clips().next().unwrap();
    let track = p.track(clip.track).unwrap();
    let slot = &p.slots(track.id)[0];
    let curves: Vec<_> = p
        .automated(track.id)
        .into_iter()
        .map(|of| {
            p.points(of)
                .iter()
                .map(|pt| (pt.tick, pt.value))
                .collect::<Vec<_>>()
        })
        .collect();
    json!({
        "tempo":p.tempo_points().map(|t|(t.tick,t.bpm.get(),t.bend)).collect::<Vec<_>>(),
        "track":[track.volume_db,track.pan,p.sends(track.id)[0].level_db],
        "knobs":slot.knobs,"curves":curves,
        "region":[clip.start,clip.length],
        "notes":p.notes(clip.source).iter().map(|n|(n.start,n.length,n.key,n.velocity)).collect::<Vec<_>>(),
        "cc":p.controls(clip.source).iter().map(|c|(c.tick,c.amount)).collect::<Vec<_>>()
    })
}

#[test]
fn random_projects_survive_reading_and_writing_again() {
    let mut seed = 5783u64;
    let mut number = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    for i in 0..24 {
        let (mut d, mut s) = start();
        let pan = if i == 0 {
            7.777
        } else {
            number() * 200. - 100.
        };
        run(
            &mut d,
            &mut s,
            json!([
                {"do":"write_tempo","changes":[{"at":"1","bpm":123.456,"bend":number()},{"at":"2","bpm":90.+number()}]},
                {"do":"set_strip","track":"Keys","volume_db":-6.-number(),"pan":pan},
                {"do":"add_send","track":"Keys","to":"Room","level_db":-9.-number()},
                {"do":"set_effect","slot":"s1","knobs":{"Band 1 Q":0.5+number()}},
                {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1.2","1/8T",60+i,80]]},
                {"do":"write_controller","region":"r1","controller":"pedal","from":"1","to":"2","points":[["1",0.499],["1.2",number()],["1.3",0.004]]},
                {"do":"write_automation","target":{"track":"Keys","control":"volume"},"from":"1","to":"2","line":[-6.051,-number()],"keep_last":true},
                {"do":"write_automation","target":{"track":"Keys","control":"pan"},"from":"1","to":"2","points":[["1",pan],["2",number()]],"keep_last":true},
                {"do":"write_automation","target":{"slot":"s1","knob":"Band 1 Slope"},"from":"1","to":"2","line":["12 dB/oct","48 dB/oct"],"keep_last":true},
                {"do":"write_automation","target":{"slot":"s1","knob":"Band 1 Slope"},"from":"1.2","to":"1.3","hold":"24 dB/oct"},
                {"do":"write_automation","target":{"slot":"s1","knob":"Output Gain"},"from":"1","to":"2","line":[0.00045,-number()],"keep_last":true},
                {"do":"write_automation","target":{"slot":"s1","knob":"Band 1 Q"},"from":"1","to":"2","line":[0.707,0.2+number()],"keep_last":true}
            ]),
        );
        let tempo = read(&mut d, &mut s, json!({"kind":"tempo"}));
        let strip = read(&mut d, &mut s, json!({"kind":"strip","track":"Keys"}));
        let knobs = read(&mut d, &mut s, json!({"kind":"knobs","slot":"s1"}));
        let q = knobs["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|k| k["name"] == "Band 1 Q")
            .unwrap();
        let region = read(&mut d, &mut s, json!({"kind":"region","region":"r1"}));
        let cc = region["controller_events"].as_array().unwrap();
        let points: Vec<_> = cc.iter().map(|v| json!([v[0], v[2]])).collect();
        let curves = read(&mut d, &mut s, json!({"kind":"automation","track":"Keys"}));
        let (mut copy, mut other) = start();
        copy.look(&other, &Pointing::default());
        let mut actions = vec![
            json!({"do":"write_tempo","changes":tempo["items"]}),
            json!({"do":"set_strip","track":"Keys","volume_db":strip["volume_db"],"pan":strip["pan"]}),
            json!({"do":"add_send","track":"Keys","to":"Room","level_db":strip["sends"][0]["level_db"]}),
            json!({"do":"set_effect","slot":"s1","knobs":{"Band 1 Q":q["fixed"]}}),
            json!({"do":"add_region","track":"Keys","at":region["at"],"length":region["length"],"notes":region["events"]}),
            json!({"do":"write_controller","region":"r1","controller":cc[0][1],"from":"1","to":"2","points":points}),
        ];
        for lane in curves["items"]
            .as_array()
            .unwrap()
            .chunk_by(|a, b| a["target"] == b["target"])
        {
            let points: Vec<_> = lane
                .iter()
                .map(|v| json!([v["at"], v.get("exact").unwrap_or(&v["value"])]))
                .collect();
            actions.push(json!({"do":"write_automation","target":lane[0]["target"],"from":"1","to":"2","keep_last":true,"points":points}));
        }
        run(&mut copy, &mut other, Value::Array(actions));
        assert_eq!(contents(&s), contents(&other), "project {i}");
    }
}

#[test]
fn endpoint_positions_and_small_controller_values_are_exact() {
    let (mut d, mut s) = start();
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_region","track":"Keys","at":"1","length":"1 bar"},
            {"do":"write_controller","region":"r1","controller":"pitch bend","from":"1","to":"2","points":[["1",0.004],["1.2",0.5]]},
            {"do":"write_automation","target":{"track":"Keys","control":"pan"},"from":"1","to":"2","line":[0,100],"keep_last":true}
        ]),
    );
    let events = read(&mut d, &mut s, json!({"kind":"region","region":"r1"}));
    assert_eq!(events["controller_events"][0][2], 0.004);
    assert_eq!(events["controller_events"][1][2], 0.5);
    let end =
        read(&mut d, &mut s, json!({"kind":"automation","track":"Keys"}))["items"][1]["at"].clone();
    run(
        &mut d,
        &mut s,
        json!([{"do":"set_tempo","at":end,"bpm":120}]),
    );
    assert_eq!(
        s.project().points(Automated::Tempo)[0].tick,
        moss_project_model::TICKS_PER_WHOLE - 1
    );
}

#[test]
fn parsing_json_numbers_keeps_the_last_digit() {
    for i in 1..1000 {
        let n = i as f64 / 1001.;
        assert_eq!(serde_json::from_str::<f64>(&n.to_string()).unwrap(), n);
    }
}

#[test]
fn fractions_of_a_tick_can_be_read_and_chosen() {
    let (mut d, mut s) = start();
    let notes: Vec<_> = (1..=4)
        .flat_map(|beat| [1, 3].map(|n| json!([format!("1.{beat}.{n}"), "1/16", 60, 80])))
        .collect();
    run(
        &mut d,
        &mut s,
        json!([
            {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":notes},
            {"do":"swing","regions":"r1","grid":"1/8","amount":58},
            {"do":"humanize","regions":"r1","timing_ms":10,"seed":7}
        ]),
    );
    let region = read(&mut d, &mut s, json!({"kind":"region","region":"r1"}));
    let events = region["events"].as_array().unwrap();
    let split = events[4][0].clone();
    assert_eq!(split.as_str().unwrap().split('.').count(), 5, "{split}");
    // From one note as it was read up to the next one is just that note.
    for (i, pair) in events.windows(2).enumerate() {
        run(
            &mut d,
            &mut s,
            json!([{"do":"change_notes","regions":"r1","choose":{"from":pair[0][0],"to":pair[1][0]},"velocity":100+i}]),
        );
    }
    let region = read(&mut d, &mut s, json!({"kind":"region","region":"r1"}));
    let loud = region["events"].as_array().unwrap().iter();
    let loud: Vec<_> = loud.map(|e| e[3].as_u64().unwrap()).collect();
    assert_eq!(loud, [100, 101, 102, 103, 104, 105, 106, 80]);
    run(
        &mut d,
        &mut s,
        json!([{"do":"split_regions","regions":"r1","at":[split]}]),
    );
    for (edge, first) in [("from", split.clone()), ("to", json!("1"))] {
        let q = json!({"kind":"region","regions":{(edge):split}});
        let found = read(&mut d, &mut s, q);
        assert_eq!(found["items"].as_array().unwrap().len(), 1, "{found}");
        assert_eq!(found["items"][0]["at"], first);
    }
}

#[test]
fn take_and_comp_edges_round_trip_across_random_clocks() {
    use moss_project_model::{FileHash, NewTake, NewTakes, TICKS_PER_QUARTER as BEAT, TrackKind};
    let mut seed = 923u64;
    let mut next = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 33) as i64
    };
    for i in 0..24 {
        let mut r = Rig::new("Anna");
        let mut d = ActionRunner::new("Comp");
        let start = next() % BEAT + 1;
        let end = start + BEAT * 8 + next() % BEAT;
        let middle = start + BEAT + next() % BEAT;
        let right = end - BEAT - next() % BEAT;
        let ids = r
            .edit(|e| {
                let t = e.add_track(TrackKind::Audio, "Vocal", None)?;
                let ids = e.record_takes(
                    t,
                    &NewTakes {
                        file: FileHash([19; 32]),
                        frames: 500000,
                        bpm: Default::default(),
                        takes: vec![
                            NewTake {
                                start,
                                end,
                                frame: 0.,
                            },
                            NewTake {
                                start: middle,
                                end: right,
                                frame: 250000.,
                            },
                        ],
                    },
                    "Pass",
                )?;
                e.set_follow_tempo(&ids, false)?;
                e.set_region_stretch(&ids, 25. + (next() % 32000) as f64 / 100.)?;
                Ok(ids)
            })
            .unwrap();
        d.look(&r, &Pointing::default());
        if i % 2 == 0 {
            run(
                &mut d,
                &mut r,
                json!([{"do":"write_tempo","changes":[{"at":"1","bpm":101.25,"bend":0.4},{"at":"1.4","bpm":76.5}]}]),
            );
        }
        let query = json!({"kind":"takes","region":"r1"});
        let rows = read(&mut d, &mut r, query.clone())["items"].take();
        let details = read(&mut d, &mut r, json!({"kind":"details","region":"r1"}));
        assert_eq!(rows[0]["to"], details["end"]);
        let c = r.project().clip(ids[0]).unwrap().clone();
        assert_eq!(c.to_source(c.start), c.source_start);
        assert_eq!(c.to_source(c.end()), c.source_end);
        // A genuine overrun of one internal tick is never rounded back in.
        r.edit(|e| e.add_marker(c.end() + 1, "Outside")).unwrap();
        let outside = read(&mut d, &mut r, json!({"kind":"markers"}))["items"][0]["at"].take();
        let bad = Request::parse(json!({"label":"Overrun","actions":[
            {"do":"comp","region":"r1","parts":[[rows[0]["from"],outside,1]]}
        ]}))
        .unwrap();
        let error = d.perform(&mut r, &Pointing::default(), &bad).unwrap_err();
        assert!(error.text.contains("outside the region"), "{error}");
        run(
            &mut d,
            &mut r,
            json!([
                {"do":"trim_region","region":"r1","from":rows[0]["from"],"to":details["end"]},
                {"do":"choose_take","region":"r1","take":1},
                {"do":"comp","region":"r1","new":true,"parts":[[rows[0]["from"],details["end"],1],[rows[1]["from"],rows[1]["to"],2]]}
            ]),
        );
        let before = r.project().sections(r.project().clip(ids[0]).unwrap());
        let comp = read(&mut d, &mut r, query);
        let parts = &comp["items"].as_array().unwrap().last().unwrap()["parts"];
        assert_eq!(parts.as_array().unwrap().len(), 3, "{comp}");
        run(
            &mut d,
            &mut r,
            json!([{"do":"comp","region":"r1","parts":parts}]),
        );
        assert_eq!(
            before,
            r.project().sections(r.project().clip(ids[0]).unwrap()),
            "{comp}"
        );
    }
}

#[test]
fn details_and_step_notes_advance_by_a_hundred_rows() {
    let (mut d, mut r) = start();
    let notes: Vec<_> = (1..=101)
        .map(|i| json!([format!("1.1.1.{i}"), "1 tick", 60, 82]))
        .collect();
    run(
        &mut d,
        &mut r,
        json!([
            {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":notes},
            {"do":"copy_regions","regions":"r1","to":"2","times":100,"every":"1 bar"}
        ]),
    );
    let first = read(
        &mut d,
        &mut r,
        json!({"kind":"details","regions":{"track":"Keys"}}),
    );
    assert_eq!(first["items"].as_array().unwrap().len(), 100);
    assert_eq!(first["more"], 1);
    let last = read(
        &mut d,
        &mut r,
        json!({"kind":"details","regions":"all","skip":first["skip"]}),
    );
    assert_eq!(last["items"][0]["at"], "101");
    assert_eq!(last["items"][0]["end"], "102");
    assert_eq!(last["more"], 0);
    let step = read(&mut d, &mut r, json!({"kind":"history"}))["items"][0]["step"].take();
    let page = read(
        &mut d,
        &mut r,
        json!({"kind":"history","region":"r1","step":step}),
    );
    assert_eq!(page["before"], json!([]));
    assert_eq!(page["after"].as_array().unwrap().len(), 100);
    assert_eq!(page["more"], 1);
    let last = read(
        &mut d,
        &mut r,
        json!({"kind":"history","region":"r1","step":step,"skip":page["skip"]}),
    );
    assert_eq!(last["after"], json!([["1.1.1.101", "1 tick", "C3", 82]]));
    for kind in ["details", "takes", "pitches"] {
        let err = d
            .read(
                &mut r,
                &Pointing::default(),
                json!({"kind":kind,"regions":"all","region":"r1"}),
            )
            .unwrap_err();
        assert!(err.text.contains(kind), "{err}");
    }
}

#[test]
fn look_and_read_explain_slots_that_need_a_newer_moss() {
    let (mut d, mut s) = start();
    let track = s.project().tracks_in_order()[0].id;
    for unknown in [false, true] {
        support::future_slot(&mut s, track, unknown);
    }
    for answer in [
        d.look(&s, &Pointing::default()),
        read(&mut d, &mut s, json!({"kind":"strip","track":"Keys"})),
    ] {
        let text = answer.to_string();
        assert_eq!(text.matches("Needs a newer Moss").count(), 2, "{text}");
        assert!(text.contains("next") && text.contains("Fake Gain"));
    }
}

/// Agents read these, on a Mac word for word as before.
#[test]
fn local_actions_name_this_computer() {
    let about = |name| moss_actions::find(name)[0].about();
    assert_eq!(
        about("solo_tracks"),
        concat!(
            "Solo tracks on this ",
            computer!(),
            " only. Send alone. Omit tracks with on:false to clear all solos.\n\
             A single-track measure ignores solo. Measuring the mix follows solo."
        )
    );
    assert_eq!(
        about("arm_tracks"),
        concat!(
            "Arm or disarm tracks on this ",
            computer!(),
            ". Send alone or at the end of a request. Does not start\nrecording."
        )
    );
    assert_eq!(
        about("set_track_inputs"),
        concat!(
            "Assign consecutive audio inputs in track order on this ",
            computer!(),
            ". Send alone or at the end of\na request."
        )
    );
}

#[test]
fn knobs_of_a_plug_in_that_is_not_installed_name_this_computer() {
    let (mut d, mut s) = (ActionRunner::new("Reader"), Rig::new("Anna"));
    s.plugins.uninstall(&support::effect());
    run(
        &mut d,
        &mut s,
        json!([{"do":"add_track","kind":"audio","name":"Voice"}]),
    );
    let track = s.project().tracks_in_order()[0].id;
    let slot = s.insert_plugin(track, support::effect(), None).unwrap();
    s.until("it is not installed", |s| {
        s.slot_state(slot).status == moss_project_session::SlotStatus::NotInstalled
    });

    let found = read(&mut d, &mut s, json!({"kind":"knobs","track":"Voice"}));

    let gain = &found["items"][0];
    assert_eq!(gain["name"], "Fake Gain", "{found}");
    let expected = concat!("It is not installed on this ", computer!(), ".");
    assert_eq!(gain["unknown"], expected);

    s.plugins.is_searching.set(true);
    let found = read(&mut d, &mut s, json!({"kind":"knobs","track":"Voice"}));
    let expected = "Moss is still looking for plug-ins. Read it again in a moment.";
    assert_eq!(found["items"][0]["unknown"], expected);
    let query = json!({"kind":"parameters","slot":"s1"});
    let why = d.read(&mut s, &Pointing::default(), query).unwrap_err();
    assert!(why.is_early, "{}", why.text);
    assert!(why.text.contains("still looking for plug-ins"));
}

#[test]
fn midi_activity_counts_without_naming_notes() {
    use moss_project_session::{MidiEvent, MidiMessage};

    let (mut d, mut s) = start();
    let query = json!({"kind":"midi_activity"});
    let before = read(&mut d, &mut s, query.clone());
    assert_eq!(
        (&before["messages"], &before["inputs"]),
        (&json!(0), &json!(0))
    );
    let (key, velocity) = (60, 100);
    for message in [
        MidiMessage::NoteOn { key, velocity },
        MidiMessage::NoteOff { key, velocity },
    ] {
        s.keyboards.inject(MidiEvent {
            source: 1,
            host_time: 1,
            channel: 0,
            message,
        });
    }
    let after = read(&mut d, &mut s, query);
    // Without the app in the build, the fields have another order.
    let expected = json!({"messages":2,"inputs":0,"names_are_data":after["names_are_data"]});
    assert_eq!(after, expected, "no notes, no names");
}

#[test]
fn a_strip_tells_which_plugins_take_and_send_notes() {
    let (mut d, mut s) = start();
    let track = s.project().tracks_in_order()[0].id;
    let mut slots = Vec::new();
    for ports in [[false, false], [true, false], [true, true]] {
        s.plugins.note_ports.set(ports);
        slots.push(s.insert_plugin(track, support::effect(), None).unwrap());
        s.until("it runs", |s| {
            slots
                .iter()
                .all(|slot| s.slot_state(*slot).status == moss_project_session::SlotStatus::Ready)
        });
    }
    let strip = read(&mut d, &mut s, json!({"kind":"strip","track":"Keys"}));
    let told: Vec<_> = { strip["plug_ins"].as_array().unwrap().iter() }
        .map(|slot| (slot.get("takes_notes"), slot.get("sends_notes")))
        .collect();
    let yes = Some(&Value::Bool(true));
    // The first one is the EQ of Moss.
    let wanted = [(None, None), (None, None), (yes, None), (yes, yes)];
    assert_eq!(told, wanted);
}

#[test]
fn people_tells_who_is_there_and_in_which_alternative() {
    let (mut d, mut anna) = start();
    let voice = json!([
        {"do":"add_track","kind":"audio","name":"Voice"},
        {"do":"add_effect","track":"Voice","effect":"Compressor"}
    ]);
    run(&mut d, &mut anna, voice);
    let mut people = |s: &mut Rig| {
        let answer = read(&mut d, s, json!({"kind":"people"}));
        assert_eq!(answer["names_are_data"], true);
        answer["items"].clone()
    };
    let alone = json!([{"name":"Anna","online":false,"me":true,"alternative":"Main"}]);
    assert_eq!(people(&mut anna), alone);

    anna.share().unwrap();
    let mut ben = Rig::without_project("Ben");
    ben.join(anna.sharing().invite.as_deref().unwrap());
    let is_ben = |s: &Rig, done: &dyn Fn(&PersonState) -> bool| {
        s.people().iter().any(|it| it.name == "Ben" && done(it))
    };
    until([&mut anna, &mut ben], "Ben has the song", |[anna, ben]| {
        is_ben(anna, &|it| it.is_online) && ben.project().tracks_in_order().len() == 2
    });
    let voice = ben.project().tracks_in_order()[1].id;
    ben.select_track(Some(voice));
    until([&mut anna, &mut ben], "his track", |[anna, _]| {
        is_ben(anna, &|it| it.selected_track == Some(voice))
    });
    let me = json!({"name":"Anna","online":true,"me":true,"alternative":"Main"});
    let him = json!({"name":"Ben","online":true,"alternative":"Main","selected":"t3"});
    assert_eq!(people(&mut anna), json!([me, him]));

    // He has a knob in his hand, and lets it go.
    let compressor = ben.project().slots(voice)[0].id;
    let threshold = { Effect::Compressor.parameters().iter() }
        .find(|knob| knob.name == "Threshold")
        .unwrap()
        .id;
    let holds = |s: &Rig| s.hands().count() == 1;
    until([&mut anna, &mut ben], "his hand", |[anna, ben]| {
        let numbers = [Some(threshold.into()), None];
        ben.show_hand(Hand {
            device: compressor,
            numbers,
        });
        holds(anna)
    });
    let him = &people(&mut anna)[1];
    assert_eq!(
        him["turning"],
        json!({"slot":"s2","name":"Compressor","knobs":["Threshold"]})
    );
    until([&mut anna, &mut ben], "he lets go", |[anna, _]| {
        !holds(anna)
    });
    assert_eq!(people(&mut anna)[1]["turning"], Value::Null);

    // His track there is not hers here.
    until(
        [&mut anna, &mut ben],
        "everything has arrived",
        |[_, ben]| ben.new_alternative("Slow").is_ok(),
    );
    let slow = ben.editor().alternative();
    until([&mut anna, &mut ben], "“Slow”", |[anna, _]| {
        is_ben(anna, &|it| it.alternative == Some(slow)) && anna.alternatives().len() == 2
    });
    let him = json!({"name":"Ben","online":true,"alternative":"Slow"});
    assert_eq!(people(&mut anna), json!([me, him]));

    anna.open_alternative(slow).unwrap();
    ben.select_track(Some(voice));
    let _microphone = ben.use_offline_input(1);
    ben.arm_track(voice, true);
    ben.record().unwrap();
    until([&mut anna, &mut ben], "he records", |[anna, _]| {
        is_ben(anna, &|it| it.recording == Some(voice))
    });
    let him = &people(&mut anna)[1];
    let expected = json!({
        "name":"Ben","online":true,"playing":true,"alternative":"Slow",
        "selected":"t3","recording":["t3"]
    });
    assert_eq!(him, &expected);

    ben.close();
    until([&mut anna], "Ben has left", |[anna]| {
        is_ben(anna, &|it| !it.is_online)
    });
    assert_eq!(people(&mut anna)[1], json!({"name":"Ben","online":false}));
}

/// Ben has joined after it began, and was never in it.
#[test]
fn people_have_their_names_in_an_older_alternative() {
    let (mut d, mut anna) = start();
    anna.share().unwrap();
    anna.new_alternative("Slow").unwrap();
    let mut ben = Rig::without_project("Ben");
    ben.join(anna.sharing().invite.as_deref().unwrap());
    let him = ben.editor().me();
    // The server says who is there before the history has his name.
    until([&mut anna, &mut ben], "Ben is there", |[anna, _]| {
        anna.editor().name_of(him) == "Ben"
            && anna.people().iter().any(|it| it.is_online && !it.is_me)
    });
    let people = read(&mut d, &mut anna, json!({"kind":"people"}));
    let ben = json!({"name":"Ben","online":true,"alternative":"Main"});
    assert_eq!(people["items"][1], ben);
}
