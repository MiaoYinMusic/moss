//! The Sampler for agents: recordings that take turns, loops and keys that Moss finds, and presets
//! that say what they are for.

#[path = "../../project-session/tests/support.rs"]
mod support;

use std::f64::consts::TAU;
use std::path::PathBuf;

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request, find};
use moss_project_model::{FileHash, NewRecording, TrackKind, UndoScope, Zone};
use moss_project_session::{FileState, Format, Instrument, SAMPLE_RATE};
use serde_json::{Value, json};
use support::Rig;

type Band = (ActionRunner, Rig);

fn act((d, s): &mut Band, actions: Value) -> Result<Value, Problem> {
    let request = Request::parse(json!({"label":"Test","actions":actions}))?;
    for () in support::attempts() {
        match d.perform(s, &Pointing::default(), &request)? {
            Outcome::Done(answer) => return Ok(answer),
            Outcome::NotYet(_) => s.tick(),
        };
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("it never got what it waits for");
}

/// What a job of its own says at its end.
fn job(band: &mut Band, action: Value) -> Value {
    let number = act(band, json!([action])).unwrap()["job"].as_u64().unwrap();
    finish_job(band, number)
}

fn finish_job((d, s): &mut Band, number: u64) -> Value {
    for () in support::attempts() {
        s.tick();
        let answer = d.job(s, number).unwrap();
        if answer["finished"] == true {
            return answer;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the job has no end");
}

fn read((d, s): &mut Band, what: Value) -> Value {
    d.read(s, &Pointing::default(), what).unwrap()
}

fn zones(band: &mut Band) -> Vec<Value> {
    let zones = read(band, json!({"kind":"zones","slot":"s1"}));
    zones["items"].as_array().unwrap().clone()
}

/// What it does not get, and that nothing has changed.
fn refused(band: &mut Band, action: Value, words: &[&str]) {
    let before = band.1.editor().document().clone();
    let error = act(band, json!([action])).unwrap_err().text;
    assert_eq!(band.1.editor().document(), &before);
    for word in words {
        assert!(error.contains(word), "{error} lacks {word}");
    }
}

/// A steady tone that fades slowly.
fn tone(s: &Rig, name: &str, key: f64) -> PathBuf {
    let hz = 440. * ((key - 69.) / 12.).exp2();
    let samples: Vec<_> = (0..144_000)
        .map(|i| {
            let t = f64::from(i) / SAMPLE_RATE;
            (0.5 * (TAU * hz * t).sin() * (-t).exp()) as f32
        })
        .collect();
    let path = s.folder().join(name);
    moss_media_files::write_wav(&path, &samples, SAMPLE_RATE, 1, Format::Float32).unwrap();
    path
}

fn sampler() -> Band {
    let mut band = (ActionRunner::new("Band"), Rig::new("Anna"));
    let add =
        json!([{"do":"add_track","kind":"instrument","instrument":"Sampler","name":"Samples"}]);
    act(&mut band, add).unwrap();
    band
}

/// Two recordings of three seconds in the song, r1 and r2, and the first one in a Sampler.
fn start() -> Band {
    let mut band = sampler();
    let edit = band.1.edit(|e| {
        let track = e.add_track(TrackKind::Audio, "Takes", None)?;
        for (n, name) in [(1, "One"), (2, "Other")] {
            let recording = NewRecording {
                file: FileHash([n; 32]),
                frames: 144_000,
                beat_zero: 0,
                bpm: None,
                follow_tempo: false,
            };
            e.add_recording(track, recording, i64::from(n) * 100_000, 0, name)?;
        }
        Ok(())
    });
    edit.unwrap();
    // They get their names while an agent reads them.
    read(&mut band, json!({"kind":"project"}));
    act(
        &mut band,
        json!([{"do":"add_zone","slot":"s1","region":"r1"}]),
    )
    .unwrap();
    band
}

/// A Sampler with files of these tones, which Moss has listened to.
fn listened(keys: &[f64]) -> Band {
    let mut band = sampler();
    for key in keys {
        let path = tone(&band.1, &format!("{key}.wav"), *key);
        let done = job(&mut band, json!({"do":"add_zone","slot":"s1","path":path}));
        assert!(done["error"].is_null(), "{done}");
    }
    band
}

#[test]
fn an_agent_lets_recordings_take_turns() {
    let mut band = start();
    let words = "the repeated snare sounds like a machine gun";
    assert!(find(words).iter().any(|it| it.name == "add_round_robin"));
    act(
        &mut band,
        json!([{"do":"set_zone","zone":"z1","root":"C2","keys":["C2","E2"],"gain_db":-3}]),
    )
    .unwrap();
    let more = json!([{"do":"add_round_robin","zone":"z1","region":"r2"}]);
    assert_eq!(act(&mut band, more).unwrap()["done"][0]["zone"], "z2");
    let same = zones(&mut band)[0]["recording"].clone();
    let more = json!([{"do":"add_round_robin","zone":"z1","recording":same}]);
    assert_eq!(act(&mut band, more).unwrap()["done"][0]["zone"], "z3");
    // Another zone comes behind all of them.
    act(
        &mut band,
        json!([{"do":"add_zone","slot":"s1","recording":same}]),
    )
    .unwrap();

    let all = zones(&mut band);
    let ids: Vec<_> = all
        .iter()
        .map(|zone| zone["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["z1", "z2", "z3", "z4"]);
    assert_eq!(all[1]["round_robin_of"], "z1");
    assert!(all[0]["round_robin_of"].is_null() && all[3]["round_robin_of"].is_null());
    assert_eq!(all[1]["file"], "Other");
    // It is played like the first one.
    for (field, value) in [
        ("root", json!("C2")),
        ("gain_db", json!(-3.)),
        ("keys", json!(["C2", "E2"])),
    ] {
        assert_eq!(all[1][field], value, "{field}");
    }

    // Nothing that belongs to the first, and its name says where to go.
    for change in [
        json!({"root":"C3"}),
        json!({"keys":["C1","C2"]}),
        json!({"key":"D2"}),
        json!({"insert_frame":4000}),
        json!({"join_left":true}),
    ] {
        let mut action = json!({"do":"set_zone","zone":"z2"});
        (action.as_object_mut().unwrap()).extend(change.as_object().unwrap().clone());
        refused(&mut band, action, &["z2", "Change z1"]);
    }
    refused(
        &mut band,
        json!({"do":"slice_zone","zone":"z2","by":"equal","count":4}),
        &["z2", "Change z1"],
    );
    let both = json!({"do":"add_round_robin","zone":"z1","region":"r1","recording":same});
    refused(&mut band, both, &["z1", "one of region"]);
    let own = json!([{"do":"set_zone","zone":"z2","gain_db":-1,"cents":4}]);
    act(&mut band, own).unwrap();
    let all = zones(&mut band);
    assert_eq!(
        (&all[1]["gain_db"], &all[0]["gain_db"]),
        (&json!(-1.), &json!(-3.))
    );
    // They go with the first to other keys.
    act(
        &mut band,
        json!([{"do":"map_zones","slot":"s1","first":"C1"}]),
    )
    .unwrap();
    let roots: Vec<_> = zones(&mut band)
        .iter()
        .map(|zone| zone["root"].clone())
        .collect();
    assert_eq!(roots, ["C1", "C1", "C1", "C#1"]);
    let gone = act(&mut band, json!([{"do":"remove_zone","zone":"z1"}])).unwrap();
    assert_eq!(gone["done"][0]["round_robins"], json!(["z2", "z3"]));
    let gone = act(&mut band, json!([{"do":"remove_zone","zone":"z4"}])).unwrap();
    assert!(gone["done"][0]["round_robins"].is_null());
    assert!(zones(&mut band).is_empty());
}

#[test]
fn mapping_keeps_key_order_with_tied_roots() {
    let mut band = start();
    act(
        &mut band,
        json!([
            {"do":"add_zone","slot":"s1","region":"r2"},
            {"do":"add_zone","slot":"s1","region":"r1"},
            {"do":"set_zone","zone":"z2","root":"B2","keys":["A2","B2"]},
            {"do":"set_zone","zone":"z3","root":"B2","keys":["G2","B2"]}
        ]),
    )
    .unwrap();
    refused(
        &mut band,
        json!({"do":"map_zones","slot":"s1","first":126}),
        &["room for all zones"],
    );
    let mapped = act(
        &mut band,
        json!([{"do":"map_zones","slot":"s1","first":125}]),
    )
    .unwrap();
    assert_eq!(
        mapped["done"][0]["zones"],
        json!([["z1", "G8"], ["z2", "F8"], ["z3", "F#8"]])
    );
}

#[test]
fn mapping_without_samples_is_refused() {
    let mut band = sampler();
    refused(
        &mut band,
        json!({"do":"map_zones","slot":"s1","first":"C1"}),
        &["Load samples"],
    );
}

#[test]
fn a_file_that_takes_turns_comes_and_goes_in_one_step() {
    let mut band = listened(&[57.]);
    let before = zones(&mut band);
    let path = tone(&band.1, "Other.wav", 64.);
    let done = job(
        &mut band,
        json!({"do":"add_round_robin","zone":"z1","path":path}),
    );
    let step = done["result"]["step"].as_u64().unwrap();
    assert_eq!(zones(&mut band).len(), 2);
    let (d, s) = &mut band;
    d.undo(s, step).unwrap();
    assert_eq!(zones(&mut band), before);
}

#[test]
fn a_missing_sample_fails_in_the_job() {
    let mut band = start();
    let path = band.1.folder().join("Missing.wav");
    let before = band.1.editor().document().clone();
    for action in [
        json!({"do":"add_zone","slot":"s1","path":path}),
        json!({"do":"add_round_robin","zone":"z1","path":path}),
    ] {
        let done = job(&mut band, action);
        let error = done["error"].as_str().unwrap();
        assert!(
            error.contains(&format!("File not found at {}.", path.display())),
            "{done}"
        );
        assert!(done["result"].is_null(), "{done}");
        assert_eq!(&before, band.1.editor().document());
    }
}

#[test]
fn an_import_does_not_add_a_sample_to_a_deleted_track() {
    for (action, target, id) in [
        ("add_zone", "slot", "s1"),
        ("add_round_robin", "zone", "z1"),
    ] {
        let mut band = start();
        let before = zones(&mut band);
        let track = band
            .1
            .project()
            .strips_in_order()
            .into_iter()
            .find(|track| track.kind == TrackKind::Instrument)
            .unwrap()
            .id;
        let path = tone(&band.1, "New.wav", 64.);
        let mut request = json!({"do":action,"path":path});
        request[target] = json!(id);
        let number = act(&mut band, json!([request])).unwrap()["job"]
            .as_u64()
            .unwrap();
        band.1.edit(|e| e.delete_tracks(&[track])).unwrap();
        let steps = band.1.history().len();
        let done = finish_job(&mut band, number);
        assert_eq!(
            done["error"],
            "Choose another Sampler and import the sample again. Somebody has deleted the track of this one.",
            "{action}: {done}"
        );
        assert_eq!(band.1.history().len(), steps);
        band.1.undo(UndoScope::Edits).unwrap();
        assert_eq!(zones(&mut band), before);
    }
}

#[test]
fn an_agent_lets_moss_find_a_loop() {
    let mut band = listened(&[57.]);
    let words = "make the sample play as long as I hold the key";
    assert!(find(words).iter().any(|it| it.name == "find_loop"));
    let done = job(&mut band, json!({"do":"find_loop","zone":"z1"}));
    let zone = zones(&mut band)[0].clone();
    let found = &done["result"]["loop_seconds"];
    assert!(found[1].as_f64() > found[0].as_f64(), "{done}");
    assert_eq!(&zone["loop_seconds"], found);
    assert_eq!(
        zone["crossfade_seconds"],
        done["result"]["crossfade_seconds"]
    );
    let last = band.1.history().pop().unwrap();
    assert_eq!(last.author.agent.unwrap().name, "Band");

    // A click has none.
    let path = band.1.folder().join("Click.wav");
    let mut click = vec![0.; 24_000];
    click[100] = 0.9;
    moss_media_files::write_wav(&path, &click, SAMPLE_RATE, 1, Format::Float32).unwrap();
    job(&mut band, json!({"do":"add_zone","slot":"s1","path":path}));
    let before = zones(&mut band);
    let done = job(&mut band, json!({"do":"find_loop","zone":"z2"}));
    let error = done["error"].as_str().unwrap();
    assert!(error.contains("no steady part"), "{error}");
    assert_eq!(zones(&mut band), before);
}

#[test]
fn finding_the_same_loop_again_has_no_undo_step() {
    let mut band = listened(&[57.]);
    let action = json!({"do":"find_loop","zone":"z1"});
    let first = job(&mut band, action.clone());
    assert!(first["result"]["step"].is_u64(), "{first}");
    let steps = band.1.history().len();
    let second = job(&mut band, action);
    assert_eq!(second["result"].get("step"), Some(&Value::Null), "{second}");
    assert_eq!(
        second["result"]["loop_seconds"],
        first["result"]["loop_seconds"]
    );
    assert_eq!(band.1.history().len(), steps);
}

#[test]
fn an_agent_spreads_samples_by_their_pitch() {
    let mut band = listened(&[48., 55., 62.]);
    let found = find("detect the root of each sample and spread them over the keyboard");
    assert!(found.iter().any(|it| it.name == "map_by_pitch"));
    let done = job(&mut band, json!({"do":"map_by_pitch","slot":"s1"}));
    let all = zones(&mut band);
    let told = done["result"]["zones"].as_array().unwrap();
    let wanted = [
        ("C2", ["C-2", "D#2"]),
        ("G2", ["E2", "A#2"]),
        ("D3", ["B2", "G8"]),
    ];
    for ((zone, told), (root, keys)) in all.iter().zip(told).zip(wanted) {
        assert_eq!((&zone["root"], &zone["keys"]), (&json!(root), &json!(keys)));
        assert_eq!((&told["zone"], &told["keys"]), (&zone["id"], &zone["keys"]));
    }
    // Another recording of the second one, a little higher, takes turns with it in tune.
    let path = tone(&band.1, "Again.wav", 55.3);
    job(
        &mut band,
        json!({"do":"add_round_robin","zone":"z2","path":path}),
    );
    let done = job(&mut band, json!({"do":"map_by_pitch","slot":"s1"}));
    let all = zones(&mut band);
    assert_eq!(
        (&all[2]["round_robin_of"], &all[2]["root"]),
        (&json!("z2"), &json!("G2"))
    );
    let cents = all[2]["cents"].as_f64().unwrap();
    assert!((cents + 30.).abs() < 5., "{cents}");
    let told = done["result"]["zones"].as_array().unwrap();
    assert_eq!((told.len(), &told[2]["zone"]), (4, &all[2]["id"]));
    assert_eq!(
        (&told[2]["round_robin_of"], &told[2]["cents"]),
        (&json!("z2"), &all[2]["cents"])
    );
    refused(
        &mut band,
        json!({"do":"map_by_pitch","slot":"s9"}),
        &["read strip"],
    );
}

#[test]
fn an_agent_learns_which_samples_were_left_out() {
    let mut band = listened(&[48., 51., 55.]);
    // Another recording of the last one, which would get out of tune alone.
    let path = tone(&band.1, "Again.wav", 55.3);
    let more = json!({"do":"add_round_robin","zone":"z3","path":path});
    job(&mut band, more);
    // Moss loads its files again only for notes.
    let notes = json!([["1", "1/4", "C3", 100]]);
    let line =
        json!([{"do":"add_region","track":"Samples","at":"1","length":"1 bar","notes":notes}]);
    act(&mut band, line).unwrap();
    let map = json!({"do":"map_by_pitch","slot":"s1"});
    let done = job(&mut band, map.clone());
    assert_eq!(done["result"].get("left_out"), None, "{done}");

    let (_, s) = &mut band;
    let track = s.project().strips_in_order()[0].id;
    let slot = s.project().instrument(track).unwrap().id;
    let files: Vec<_> = s.project().sounds_in_order(slot).collect();
    let damaged = [1, 3].map(|n| files[n].zone.file);
    s.close();
    for file in damaged {
        let stored = s.song().join("files").join(format!("{file}.wav"));
        std::fs::write(stored, b"RIFF").unwrap();
    }
    s.open();
    s.until("the files have been checked", |s| {
        files.iter().all(|sound| {
            let wanted = match damaged.contains(&sound.zone.file) {
                true => FileState::Damaged,
                false => FileState::Ready,
            };
            s.file_state(sound.zone.file) == wanted
        })
    });
    let all = zones(&mut band);
    let done = job(&mut band, map.clone());
    let wanted = [
        (1, "Its file is damaged."),
        (
            2,
            "Its file, or one that takes turns with it, could not be read.",
        ),
        (3, "Its file is damaged."),
    ];
    let wanted = wanted.map(|(n, reason)| json!({"zone":all[n]["id"],"reason":reason}));
    assert_eq!(done["result"]["left_out"], json!(wanted), "{done}");

    // Somebody gives the sample another file before the agent asks.
    let number = act(&mut band, json!([map])).unwrap()["job"].as_u64();
    let (_, s) = &mut band;
    let (good, other) = (files[0].zone, files[1]);
    s.edit(|e| {
        let zone = Zone {
            file: good.file,
            ..other.zone
        };
        e.change_zone(other.id, zone)
    })
    .unwrap();
    let done = finish_job(&mut band, number.unwrap());
    assert_eq!(done["result"]["left_out"], json!(wanted), "{done}");
}

#[test]
fn a_search_that_is_stopped_changes_nothing() {
    let mut band = listened(&[57.]);
    let before = zones(&mut band);
    let queued = act(&mut band, json!([{"do":"find_loop","zone":"z1"}])).unwrap();
    let number = queued["job"].as_u64().unwrap();
    let (d, s) = &mut band;
    assert!(d.cancel(s, number));
    for _ in 0..20 {
        s.tick();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(zones(&mut band), before);
}

#[test]
fn an_agent_says_what_a_loop_does_after_the_key() {
    let mut band = start();
    refused(
        &mut band,
        json!({"do":"set_zone","zone":"z1","back_and_forth":true}),
        &["z1", "loop_seconds", "find_loop"],
    );
    let set = json!([{"do":"set_zone","zone":"z1","loop_seconds":[1,2],"crossfade_seconds":0.2,"loop_in_release":false}]);
    act(&mut band, set).unwrap();
    let zone = zones(&mut band)[0].clone();
    assert_eq!(zone["loop_in_release"], false);
    assert_eq!(zone["back_and_forth"], false);
    let set = json!([{"do":"set_zone","zone":"z1","loop_in_release":true,"back_and_forth":true}]);
    act(&mut band, set).unwrap();
    let zone = zones(&mut band)[0].clone();
    assert_eq!(zone["loop_in_release"], true);
    assert_eq!(zone["back_and_forth"], true);
    // It turns there and does not jump, so a fade would do nothing.
    refused(
        &mut band,
        json!({"do":"set_zone","zone":"z1","crossfade_seconds":0.1}),
        &["z1", "back_and_forth", "crossfade_seconds"],
    );
    act(
        &mut band,
        json!([{"do":"set_zone","zone":"z1","back_and_forth":false}]),
    )
    .unwrap();
    // This loop is the whole file, so there is nothing to fade with.
    refused(
        &mut band,
        json!({"do":"set_zone","zone":"z1","loop_seconds":[0,3],"crossfade_seconds":0.2}),
        &["z1", "crossfade_seconds"],
    );
    // One cut is one action.
    refused(
        &mut band,
        json!({"do":"set_zone","zone":"z1","insert_frame":60000,"loop_in_release":true}),
        &["one slice change"],
    );
}

#[test]
fn reading_and_setting_a_legacy_loop_keeps_its_length() {
    let mut rig = Rig::without_project("Anna");
    let song = rig.song();
    std::fs::create_dir_all(&song).unwrap();
    let log = include_bytes!("../../project-session/tests/fixtures/0.2.13/sampler.log");
    std::fs::write(song.join("changes.log"), log).unwrap();
    rig.open();
    let mut band = (ActionRunner::new("Band"), rig);
    read(&mut band, json!({"kind":"project"}));
    let zone = zones(&mut band)
        .into_iter()
        .find(|zone| zone["crossfade_seconds"] == 0.2)
        .unwrap();
    assert_eq!(zone.get("loop_in_release"), Some(&Value::Null));
    let mut set = json!({
        "do":"set_zone", "zone":zone["id"],
        "loop_seconds":zone["loop_seconds"], "crossfade_seconds":zone["crossfade_seconds"],
        "loop_in_release":zone["loop_in_release"],
    });
    let steps = band.1.history().len();
    act(&mut band, json!([set.clone()])).unwrap();
    assert_eq!(band.1.history().len(), steps);
    assert!(zones(&mut band).contains(&zone));

    for on in [false, true] {
        set["loop_in_release"] = json!(on);
        act(&mut band, json!([set.clone()])).unwrap();
        let read = zones(&mut band)
            .into_iter()
            .find(|row| row["id"] == zone["id"])
            .unwrap();
        assert_eq!(read["loop_in_release"], on);
        assert_eq!(read["loop_seconds"], zone["loop_seconds"]);
    }
}

#[test]
fn a_new_loop_has_room_for_the_most_that_the_answer_names() {
    let mut band = start();
    let set = json!({"do":"set_zone","zone":"z1","loop_seconds":[0.1,2.9],"crossfade_seconds":0.5,"loop_in_release":true});
    refused(&mut band, set.clone(), &["0.2 seconds"]);
    let mut set = set;
    set["crossfade_seconds"] = json!(0.2);
    act(&mut band, json!([set])).unwrap();
}

/// 79 knobs would fill the answer.
#[test]
fn a_preset_of_the_sampler_is_told_by_what_differs() {
    let mut band = sampler();
    let all = read(&mut band, json!({"kind":"presets","slot":"s1"}));
    let rows = all["items"].as_array().unwrap();
    let names: Vec<_> = rows.iter().map(|row| row["name"].clone()).collect();
    assert_eq!(json!(names), json!(Instrument::Sampler.presets()));
    assert!(rows.iter().all(|row| row["good_for"].is_string()));
    let phone = { rows.iter() }.find(|row| row["name"] == "Telephone");
    assert_eq!(phone.unwrap()["good_for"], "Voices on a small speaker");
    // Also before one is inserted, and a Synth says nothing.
    let same = read(&mut band, json!({"kind":"presets","slot":"Sampler"}));
    assert_eq!(same, all);
    let synth = read(&mut band, json!({"kind":"presets","slot":"Synth"}));
    let mut synth = synth["items"].as_array().unwrap().iter();
    assert!(synth.all(|row| row.get("good_for").is_none()));

    let load = json!([{"do":"set_effect","slot":"s1","preset":"Telephone","knobs":{"Voices":64}}]);
    let done = act(&mut band, load).unwrap()["done"][0].clone();
    let knobs = done["knobs"]["s1"].as_object().unwrap();
    assert_eq!(knobs["Filter"]["text"], "Band Pass");
    // Named, so it is told, though it is as at first.
    assert_eq!(knobs["Voices"]["fixed"], 64.);
    assert!(knobs.len() < 20, "{done}");
    let index = Instrument::Sampler
        .presets()
        .iter()
        .position(|it| *it == "Telephone");
    let preset = Instrument::Sampler.preset(index.unwrap()).unwrap();
    let (_, s) = &band;
    let slots = s.project().strips_in_order();
    let slot = slots
        .iter()
        .find_map(|track| s.project().instrument(track.id))
        .unwrap();
    for (id, value) in preset {
        assert_eq!(s.knob(slot.id, id), Some(value), "{id}");
    }
}

/// The other ways to change a zone do not ask how much room its fade has.
#[test]
fn a_loop_without_room_keeps_its_fade_while_something_else_changes() {
    let mut band = start();
    let (_, s) = &mut band;
    let (id, zone) = {
        let project = s.project();
        let slots = project.strips_in_order();
        let slot = slots
            .iter()
            .find_map(|track| project.instrument(track.id))
            .unwrap();
        let (id, zone) = project.zones(slot.id).next().unwrap();
        (id, *zone)
    };
    let looped = Zone {
        sustain: Some((0, zone.end)),
        crossfade: 4800,
        ..zone
    };
    s.edit(|e| e.change_zone(id, looped)).unwrap();
    act(
        &mut band,
        json!([{"do":"set_zone","zone":"z1","gain_db":-2}]),
    )
    .unwrap();
    assert_eq!(zones(&mut band)[0]["crossfade_seconds"], 0.1);
}
