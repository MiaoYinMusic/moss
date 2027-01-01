//! Requests as an agent sends them, in JSON, to a project without a window that two
//! people share.

#[path = "../../test-support/links.rs"]
mod links;
#[path = "../../project-session/tests/support.rs"]
mod support;

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request, all, find};
use moss_project_model::{Automated, ClipId, TICKS_PER_QUARTER, Ticks, TrackKind};
use moss_project_session::{
    BounceRange, Format, FreezeState, SharingStatus, SlotStatus, catalog_key,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use support::{Rig, Saving, until};

const BEAT: Ticks = TICKS_PER_QUARTER;

fn request(actions: Value) -> Request {
    serde_json::from_value(json!({ "label": "What the agent does", "actions": actions })).unwrap()
}

/// Carries it out, and waits for what has to be loaded.
fn perform(desk: &mut ActionRunner, rig: &mut Rig, request: &Request) -> Result<Value, Problem> {
    for () in support::attempts() {
        match desk.perform(rig, &Pointing::default(), request)? {
            Outcome::Done(answer) => return Ok(answer),
            Outcome::NotYet(_) => rig.tick(),
        };
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("it never got what it waits for");
}

fn together() -> (Rig, Rig) {
    let mut anna = Rig::new("Anna");
    let mut ben = Rig::without_project("Ben");
    anna.share().unwrap();
    anna.until("Anna can copy the invitation", |anna| {
        let sharing = anna.sharing();
        sharing.status == SharingStatus::Connected && sharing.unsent == 0
    });
    let invite = anna.sharing().invite.clone().unwrap();
    ben.join(&invite);
    agree(&mut anna, &mut ben);
    (anna, ben)
}

fn agree(anna: &mut Rig, ben: &mut Rig) {
    until([anna, ben], "both have the same project", |[anna, ben]| {
        anna.sharing().unsent + ben.sharing().unsent == 0
            && anna.editor().document() == ben.editor().document()
    });
}

/// Two bars of clicks on straight eighth notes.
fn import_clicks(rig: &mut Rig) -> ClipId {
    let mut samples = vec![0.0f32; 192_000];
    for hit in 0..16 {
        for i in 0..1_200 {
            let wave = (i as f32 * 0.3).sin() * (-(i as f32) / 200.0).exp();
            samples[hit * 12_000 + i] = wave * 0.8;
        }
    }
    let path = rig.folder().join("Clicks.wav");
    moss_media_files::write_wav(&path, &samples, 48_000.0, 1, Format::Float32).unwrap();
    rig.import_audio(&path, None, 0).unwrap();
    rig.until("it is imported", |session| {
        session.project().clips().len() == 1 && session.jobs().is_empty()
    });
    rig.project().clips().next().unwrap().id
}

fn eighths(track: &str, name: &str) -> Value {
    let notes: Vec<_> = (0..8)
        .map(|i| {
            let position = format!("1.{}.{}", i / 2 + 1, i % 2 * 2 + 1);
            json!([position, "1/16", "F#1", 100])
        })
        .collect();
    json!({ "do": "add_region", "track": track, "at": "1", "length": "1 bar", "name": name, "notes": notes })
}

#[test]
fn the_whole_song_swings_and_what_belongs_to_somebody_else_is_told() {
    let (mut anna, mut ben) = together();
    let clicks = import_clicks(&mut anna);
    anna.add_instrument("Hats");
    agree(&mut anna, &mut ben);
    ben.add_instrument("Piano");
    let mut bens = ActionRunner::new("Claude");
    perform(
        &mut bens,
        &mut ben,
        &request(json!([eighths("Piano", "Theirs")])),
    )
    .unwrap();
    let mut desk = ActionRunner::new("Claude");
    perform(
        &mut desk,
        &mut anna,
        &request(json!([eighths("Hats", "Hats")])),
    )
    .unwrap();
    agree(&mut anna, &mut ben);
    // The settings of a new plugin are saved after a second. Not between the two looks.
    until(
        [&mut anna, &mut ben],
        "the settings are saved",
        |[anna, _]| {
            let project = anna.project();
            let tracks = project.tracks_in_order();
            let slots = (tracks.iter()).filter_map(|track| project.instrument(track.id));
            slots.filter(|slot| slot.state.is_some()).count() == 2
        },
    );
    agree(&mut anna, &mut ben);
    let before = anna.project().clone();
    let steps = anna.history().len();

    let swing = json!([{ "do": "swing", "regions": "all", "grid": "1/8", "amount": 60 }]);
    let answer = perform(&mut desk, &mut anna, &request(swing)).unwrap();
    let done = &answer["done"][0];
    assert_eq!(
        (&done["regions"], &done["notes_moved"]),
        (&json!(2), &json!(8))
    );
    assert_eq!(done["hits_moved"], 8, "{done}");
    let left = &done["left_out"][0];
    assert_eq!(left["name"], "Theirs");
    assert_eq!(left["owner"], "Ben");
    assert!(left["reason"].as_str().unwrap().contains("Ben"));
    let history = anna.history();
    assert_eq!(history.len(), steps + 1);
    let last = history.last().unwrap();
    assert_eq!(last.label, "What the agent does");
    assert_eq!(last.author.agent.as_ref().unwrap().name, "Claude");

    agree(&mut anna, &mut ben);
    let project = ben.project();
    let clip = project.clip(clicks).unwrap();
    let file = project.recording(clip.source).unwrap().file;
    let found = anna.analysis(file).unwrap();
    let hits: Vec<_> = found
        .transients
        .iter()
        .map(|hit| (hit.frame as i64, 1.0))
        .collect();
    let heard: Vec<f64> = project
        .onsets(clip, &hits)
        .iter()
        .map(|hit| hit.at)
        .collect();
    for beat in 0..8 {
        for at in [beat * BEAT, beat * BEAT + BEAT * 6 / 10] {
            let way = heard.iter().map(|heard| (heard - at as f64).abs());
            let way = way.fold(f64::MAX, f64::min);
            assert!(
                way < BEAT as f64 / 100.0,
                "nothing at {at}, but at {heard:?}"
            );
        }
    }
    let hats = project.clips().find(|clip| clip.name == "Hats").unwrap();
    assert_eq!(project.notes(hats.source)[1].start, BEAT * 6 / 10);

    desk.undo(&mut anna, answer["step"].as_u64().unwrap())
        .unwrap();
    assert_eq!(*anna.project(), before);
    agree(&mut anna, &mut ben);
}

#[test]
fn all_actions_of_a_request_happen_or_none() {
    let mut anna = Rig::new("Anna");
    let mut desk = ActionRunner::new("Claude");
    let before = anna.editor().document().clone();
    let wrong = request(json!([
        { "do": "add_track", "kind": "instrument", "name": "Pad", "as": "pad" },
        { "do": "set_strip", "track": "pad", "volume_db": 60 },
    ]));
    let problem = perform(&mut desk, &mut anna, &wrong).unwrap_err();
    assert_eq!(
        problem.text,
        "action 2: set_strip: “volume_db” must be from -96 to 6, not 60"
    );
    assert_eq!(*anna.editor().document(), before);

    let right = request(json!([
        { "do": "add_track", "kind": "instrument", "name": "Pad", "as": "pad" },
        { "do": "add_region", "track": "pad", "at": "3.2", "length": "2 beats", "as": "chord",
          "notes": [["3.2", "1 beat", "C3", 90], ["3.3", "1/8T", "Eb3", 70]] },
        { "do": "quantize", "regions": ["chord"], "grid": "1/16" },
    ]));
    let answer = perform(&mut desk, &mut anna, &right).unwrap();
    assert_eq!(
        answer["done"][0]["track"], "t1",
        "names of a failed request are free again"
    );
    let look = desk.look(&anna, &Pointing::default());
    let region = &look["tracks"][0]["regions"][0];
    assert_eq!(
        (&region["at"], &region["length"]),
        (&json!("3.2"), &json!("2 beats"))
    );
    let read = desk
        .read_region(&anna, region["id"].as_str().unwrap(), 0)
        .unwrap();
    let expected = json!([["3.2", "1 beat", "C3", 90], ["3.3", "1/8T", "D#3", 70]]);
    assert_eq!(read["events"], expected);
}

#[test]
fn a_request_that_comes_twice_is_carried_out_once() {
    let mut anna = Rig::new("Anna");
    let mut desk = ActionRunner::new("Codex");
    let mut add = request(json!([{ "do": "add_track", "kind": "audio", "name": "Voice" }]));
    add.id = Some("17".into());
    let first = perform(&mut desk, &mut anna, &add).unwrap();
    let again = perform(&mut desk, &mut anna, &add).unwrap();
    assert_eq!(
        (&again["done"], &again["step"]),
        (&first["done"], &first["step"])
    );
    assert!(again["repeated"].is_string() && first["repeated"].is_null());
    assert_eq!(anna.project().tracks_in_order().len(), 1);
    // A person can have several agents, and Moss can be opened again.
    add.id = None;
    let second = perform(&mut ActionRunner::new("Claude"), &mut anna, &add).unwrap();
    assert_ne!(first["step"], second["step"]);
}

#[test]
fn replies_follow_the_connection_even_on_retry() {
    let mut desk = ActionRunner::new("Codex");
    let p = Pointing::default();
    let online = |v: Value| {
        assert!(
            v.get("offline").is_none() && v.get("unsent").is_none(),
            "{v}"
        )
    };
    let offline = |v: Value, count: usize| {
        assert_eq!(v["offline"], true, "{v}");
        assert_eq!(v["unsent"], count, "{v}");
    };
    online(desk.look(&Rig::new("Private"), &p));
    let (mut anna, mut ben) = together();
    let mut add = request(json!([{"do":"add_track","kind":"audio","name":"Voice"}]));
    add.id = Some("voice".into());
    online(perform(&mut desk, &mut ben, &add).unwrap());
    // The window shows an edit on its way, too.
    ben.tick();
    assert_eq!(ben.sharing().unsent, 1);
    let answer = desk.look(&ben, &p);
    assert_eq!(
        (&answer["unsent"], answer.get("offline")),
        (&json!(1), None)
    );
    agree(&mut anna, &mut ben);
    online(desk.look(&ben, &p));
    anna.close();
    ben.until("connection lost", |s| {
        matches!(s.sharing().status, SharingStatus::Offline(_))
    });
    offline(perform(&mut desk, &mut ben, &add).unwrap(), 0);
    add.id = Some("bass".into());
    add.actions[0]["name"] = json!("Bass");
    let answer = perform(&mut desk, &mut ben, &add).unwrap();
    offline(answer.clone(), 1);
    offline(
        desk.undo(&mut ben, answer["step"].as_u64().unwrap())
            .unwrap(),
        2,
    );
    ben.tick();
    assert_eq!(ben.sharing().unsent, 2);
    offline(desk.look(&ben, &p), 2);
    offline(
        desk.read(&mut ben, &p, json!({"kind":"project"})).unwrap(),
        2,
    );
    add.id = Some("keys".into());
    add.actions[0]["name"] = json!("Keys");
    offline(perform(&mut desk, &mut ben, &add).unwrap(), 3);
    anna.open();
    agree(&mut anna, &mut ben);
    online(perform(&mut desk, &mut ben, &add).unwrap());
    online(desk.look(&ben, &p));
    online(desk.read(&mut ben, &p, json!({"kind":"project"})).unwrap());
    assert_eq!(anna.project().tracks_in_order().len(), 2);
}

#[test]
fn problems_tell_what_to_do() {
    let mut anna = Rig::new("Anna");
    let mut desk = ActionRunner::new("Claude");
    for (action, text) in [
        (
            json!({ "do": "swings" }),
            "there is no action “swings”. Did you mean swing",
        ),
        (
            json!({ "track": "t1" }),
            "each action is an object with “do”",
        ),
        (
            json!({ "do": "swing", "regions": "selected", "grid": "1/8", "amount": 60 }),
            "nothing is selected",
        ),
        (
            json!({ "do": "swing", "regions": "all", "grid": "eighths", "amount": 60 }),
            "“eighths” is no length",
        ),
        (
            json!({ "do": "set_strip", "track": "Bass" }),
            "there is no track “Bass”",
        ),
        (
            json!({ "do": "set_strip", "track": "t1", "volume": 1 }),
            "unknown field `volume`",
        ),
    ] {
        let problem = perform(&mut desk, &mut anna, &request(json!([action]))).unwrap_err();
        assert!(problem.text.contains(text), "{problem} does not say {text}");
    }
}

fn two_selected_regions() -> (ActionRunner, Rig, Pointing) {
    let mut rig = Rig::new("Anna");
    let mut desk = ActionRunner::new("Band");
    let setup = request(json!([
        {"do":"add_track","kind":"instrument","name":"Keys"},
        {"do":"add_region","track":"Keys","at":"1","length":"1 bar"},
        {"do":"add_region","track":"Keys","at":"2","length":"1 bar"}
    ]));
    perform(&mut desk, &mut rig, &setup).unwrap();
    let pointing = Pointing {
        regions: rig.project().clips().map(|clip| clip.id).collect(),
        ..Default::default()
    };
    (desk, rig, pointing)
}

#[test]
fn deleting_a_selected_region_rolls_back_the_request() {
    let (mut desk, mut rig, pointing) = two_selected_regions();
    let first = desk.look(&rig, &pointing)["tracks"][0]["regions"][0]["id"].clone();
    let steps = rig.history().len();
    let edit = request(json!([
        {"do":"delete_regions","regions":first},
        {"do":"set_region","regions":"selected","mute":true}
    ]));
    let error = desk.perform(&mut rig, &pointing, &edit).unwrap_err();
    assert_eq!(
        error.text,
        "action 2: set_region: this region has been deleted"
    );
    for id in pointing.regions {
        assert!(!rig.project().clip(id).unwrap().muted);
    }
    assert_eq!(rig.history().len(), steps);
}

#[test]
fn an_edit_refuses_regions_missing_from_the_saved_selection() {
    let (mut desk, mut rig, pointing) = two_selected_regions();
    let set_mute = |mute| request(json!([{"do":"set_region","regions":"selected","mute":mute}]));
    let answer = desk.perform(&mut rig, &pointing, &set_mute(true)).unwrap();
    assert!(matches!(answer, Outcome::Done(_)));
    assert!(rig.project().clips().all(|clip| clip.muted));

    let unmute = set_mute(false);
    for &id in &pointing.regions {
        rig.edit(|e| e.delete_clips(&[id])).unwrap();
        let steps = rig.history().len();
        let error = desk.perform(&mut rig, &pointing, &unmute).unwrap_err();
        assert_eq!(
            error.text,
            "action 1: set_region: this region has been deleted"
        );
        assert!(rig.project().clips().all(|clip| clip.muted));
        assert_eq!(rig.history().len(), steps);
    }
}

#[test]
fn reads_and_broad_edits_use_the_regions_that_remain() {
    let (mut desk, mut rig, pointing) = two_selected_regions();
    let [removed, remaining] = pointing.regions.as_slice() else {
        panic!("expected two selected regions");
    };
    rig.edit(|e| e.delete_clips(&[*removed])).unwrap();
    let survivor = desk.look(&rig, &pointing)["tracks"][0]["regions"][0]["id"].clone();
    let read = json!({"kind":"details","regions":"selected"});
    let answer = desk.read(&mut rig, &pointing, read.clone()).unwrap();
    let items = answer["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], survivor);

    for (regions, mute) in [
        (json!("all"), true),
        (json!({"track":"Keys","from":"1","to":"3"}), false),
    ] {
        let edit = request(json!([{"do":"set_region","regions":regions,"mute":mute}]));
        let answer = desk.perform(&mut rig, &pointing, &edit).unwrap();
        assert!(matches!(answer, Outcome::Done(_)));
        assert_eq!(rig.project().clip(*remaining).unwrap().muted, mute);
    }

    rig.edit(|e| e.delete_clips(&[*remaining])).unwrap();
    let answer = desk.read(&mut rig, &pointing, read).unwrap();
    assert_eq!(answer["items"], json!([]));
}

#[test]
fn every_action_is_described_and_can_be_found() {
    for action in all() {
        let schema = action.schema();
        assert!(
            action.about().len() > 30,
            "{} has no description",
            action.name
        );
        assert!(
            schema["properties"].is_object(),
            "{}: {schema}",
            action.name
        );
        assert!(
            !schema.to_string().contains("$ref"),
            "{}: {schema}",
            action.name
        );
        assert!(!action.group.is_empty());
        serde_json::from_str::<Value>(action.example).expect(action.name);
        assert_eq!(find(action.name)[0].name, action.name);
    }
    assert_eq!(find("make it swing")[0].name, "swing");
    assert!(find("apply_groove")[0].about().contains("nearest step"));
    assert_eq!(find("bass to kick drum")[0].name, "align");
    for words in ["harmony", "a third above", "和声", "diatonic steps"] {
        assert_eq!(find(words)[0].name, "transpose", "{words}");
    }
    for words in ["tighten only some hits", "exclude hits"] {
        assert_eq!(find(words)[0].name, "quantize", "{words}");
    }
    assert!(find("zzz").is_empty());
}

fn prepare() -> (ActionRunner, Rig) {
    let mut rig = Rig::new("Anna");
    let clicks = import_clicks(&mut rig);
    let mut desk = ActionRunner::new("Band");
    let setup = request(json!([
        {"do":"add_track","kind":"instrument","name":"Bass"},
        {"do":"add_region","track":"Bass","at":"1","length":"1 bar","notes":[["1.1.1.31","1/8","D1",100],["1.1.3.31","1/8","E1",70],["1.2.1.31","1/8","F1",80]]},
        {"do":"add_region","track":"Bass","at":"2","length":"1 bar","notes":[["2","1 beat","C1",70]]},
        {"do":"add_track","kind":"bus","name":"Room"},
        {"do":"add_send","track":"Bass","to":"Room"},
        {"do":"add_effect","track":"Bass","effect":"Compressor"},
        {"do":"add_effect","track":"Bass","effect":"Gain"},
        {"do":"add_section","name":"Verse","length":"2 bars"},
        {"do":"add_section","name":"Bridge","length":"2 bars"},
        {"do":"add_marker","name":"Entry","at":"1"},
        {"do":"write_automation","target":{"track":"Bass","control":"pan"},"from":"1","to":"2","points":[["1",-50],["1.2",0],["1.3",50]]},
        {"do":"write_controller","region":"r1","controller":"modulation","from":"1","to":"2","points":[["1.2",0.3]]}
    ]));
    perform(&mut desk, &mut rig, &setup).unwrap();
    let file = rig
        .project()
        .recording(rig.project().clip(clicks).unwrap().source)
        .unwrap()
        .file;
    rig.edit(|e| {
        let id = e.add_track(moss_project_model::TrackKind::Audio, "Takes", None)?;
        let pass = |frame| moss_project_model::NewTake {
            start: 0,
            end: 4 * BEAT,
            frame,
        };
        e.record_takes(
            id,
            &moss_project_model::NewTakes {
                file,
                frames: 192000,
                bpm: Default::default(),
                takes: vec![pass(0.), pass(96000.)],
            },
            "Voice",
        )
    })
    .unwrap();
    let (_, slot) = rig.add_instrument("Organ");
    rig.until("catalog and hits", |s| {
        s.plugin_parameters(slot).is_some()
            && s.analysis(file).is_some()
            && s.project().slot(slot).unwrap().state.is_some()
    });
    desk.look(&rig, &Pointing::default());
    (desk, rig)
}

fn finish(d: &mut ActionRunner, s: &mut Rig, n: u64) -> Value {
    for () in support::attempts() {
        s.tick();
        let job = d.job(s, n).unwrap();
        if job["finished"] == true {
            assert_eq!(d.job(s, n).unwrap(), job);
            return job;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("job {n} stalled");
}

#[test]
fn matching_loudness_twice_reports_only_the_step_that_changed_knobs() {
    let mut rig = Rig::new("Anna");
    let mut desk = ActionRunner::new("Band");
    let setup = request(json!([
        {"do":"add_track","kind":"instrument","name":"Lead","instrument":"Synth"},
        {"do":"add_region","track":"Lead","at":"1","length":"4 bars",
         "notes":[["1","16 beats","C3",100]]},
        {"do":"add_effect","track":"Lead","effect":"Compressor",
         "knobs":{"Threshold":0,"Auto Gain":true}}
    ]));
    let added = perform(&mut desk, &mut rig, &setup).unwrap();
    let slot = &added["done"][2]["slot"];
    assert!(slot.is_string(), "{added}");
    let matching = request(json!([{"do":"match_loudness","slot":slot}]));
    let mut run = |rig: &mut Rig| {
        rig.play_from(0);
        rig.play_for(10 * support::TICK);
        let answer = perform(&mut desk, rig, &matching).unwrap();
        let n = answer["job"].as_u64().unwrap();
        for _ in 0..600 {
            rig.play_for(support::TICK);
            let job = desk.job(rig, n).unwrap();
            if job["finished"] == true {
                assert!(job["error"].is_null(), "{job}");
                return job["result"].clone();
            }
        }
        panic!("job {n} stalled");
    };
    let first = run(&mut rig);
    assert!(first["step"].is_u64(), "{first}");
    let before = rig.history().len();
    let second = run(&mut rig);
    assert_eq!(second["makeup_db"], first["makeup_db"]);
    assert_eq!(rig.history().len(), before);
    assert!(second["step"].is_null(), "{second}");
}

#[test]
fn an_agent_can_give_a_new_stack_its_color() {
    let (mut d, mut rig) = prepare();
    let before = rig.project().clone();
    let mut create = |rig: &mut Rig, colour: Value| {
        let stack = json!({
            "do":"create_track_stack","kind":"summing","tracks":["Organ"],"name":"Layers","colour":colour
        });
        perform(&mut d, rig, &request(json!([stack])))
    };
    assert!(create(&mut rig, json!("bright")).is_err());
    same_song(&before, rig.project(), "a colour that does not exist");
    for (colour, expected) in [
        (json!("#225588"), Some(0x225588)),
        (json!("auto"), None),
        (Value::Null, None),
    ] {
        create(&mut rig, colour).unwrap();
        let project = rig.project();
        let tracks = project.tracks_in_order();
        let organ = tracks.iter().find(|track| track.name == "Organ").unwrap();
        let stack = project.track(organ.stack.unwrap()).unwrap();
        assert_eq!((stack.name.as_str(), stack.colour), ("Layers", expected));
    }
}

#[test]
fn agents_read_nested_levels_and_move_back_to_the_root() {
    let (mut d, mut rig) = prepare();
    let answer = perform(
        &mut d,
        &mut rig,
        &request(json!([
            {"do":"create_track_stack","kind":"folder","tracks":["Organ"],"name":"Layers"},
            {"do":"set_strip","track":"Layers","volume_db":-5,"mute":true}
        ])),
    )
    .unwrap();
    let folder = &answer["done"][0]["track"];
    let look = d.look(&rig, &Pointing::default());
    let tracks = look["tracks"].as_array().unwrap();
    let organ = tracks.iter().find(|t| t["name"] == "Organ").unwrap();
    let parent = tracks.iter().find(|t| t["id"] == *folder).unwrap();
    assert_eq!(parent["stack_kind"], "folder");
    assert_eq!(parent["subtracks"][0], organ["id"]);
    assert_eq!(organ["effective_volume_db"], -5.);
    assert_eq!(organ["stack"], *folder);
    assert_eq!(organ["muted_by"], *folder);
    assert!(organ.get("muted").is_none());
    assert_eq!(parent["muted"], true);
    assert!(parent.get("muted_by").is_none());
    perform(
        &mut d,
        &mut rig,
        &request(json!([
            {"do":"move_tracks","tracks":["Organ"],"stack":null}
        ])),
    )
    .unwrap();
    let organ = d
        .read(
            &mut rig,
            &Pointing::default(),
            json!({"kind":"strip","track":"Organ"}),
        )
        .unwrap();
    assert_eq!(organ.get("stack"), Some(&Value::Null));
    assert!(organ.get("effective_volume_db").is_none());
    assert!(organ.get("muted_by").is_none());
}

fn organ_track(rig: &Rig) -> moss_project_model::TrackId {
    track(rig, "Organ")
}

fn track(rig: &Rig, name: &str) -> moss_project_model::TrackId {
    let strips = rig.project().strips_in_order();
    strips.into_iter().find(|t| t.name == name).unwrap().id
}

fn play_organ(rig: &mut Rig) {
    use moss_project_session::LiveEvent;

    let track = organ_track(rig);
    rig.disarm_tracks();
    rig.select_track(Some(track));
    rig.play_from(0);
    rig.play_for(5 * support::TICK);
    let key = 60;
    rig.play_live(LiveEvent::NoteOn { key, velocity: 90 });
    rig.play_for(10 * support::TICK);
    rig.play_live(LiveEvent::NoteOff { key });
    rig.stop();
}

#[test]
fn capture_midi_is_one_step_even_with_a_full_job_queue() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = rig.add_instrument("Organ");
    rig.until("live Organ", |s| {
        s.plugin_parameters(slot).is_some() && s.project().slot(slot).unwrap().state.is_some()
    });
    let mut desk = ActionRunner::new("Band");
    let capture = request(json!([{"do":"capture_midi"}]));
    let why = perform(&mut desk, &mut rig, &capture).unwrap_err();
    let nothing =
        "Nothing to capture. Play a software instrument while the song plays, then press ";
    assert!(why.text.starts_with(nothing), "{}", why.text);

    play_organ(&mut rig);
    let together = request(json!([
        {"do":"rename_song","name":"Keys"},
        {"do":"capture_midi"}
    ]));
    let before = rig.project().clone();
    let why = perform(&mut desk, &mut rig, &together).unwrap_err();
    assert!(why.text.contains("capture_midi: send this action alone"));
    assert_eq!(rig.project(), &before);

    for _ in 0..32 {
        desk.plugin_job(&rig, Default::default()).unwrap();
    }
    let answer = perform(&mut desk, &mut rig, &capture).unwrap();
    assert!(answer.get("job").is_none());
    assert_eq!(answer["done"][0]["regions"], json!(["r1"]));
    let region = desk.read_region(&rig, "r1", 0).unwrap();
    assert_eq!(region["events"][0][2], "C3");
    let step = answer["step"].as_u64().unwrap();
    desk.undo(&mut rig, step).unwrap();
    same_song(&before, rig.project(), "capture_midi");
}

fn examples() -> (ActionRunner, Rig) {
    let (mut d, mut rig) = prepare();
    let organ = organ_track(&rig);
    let inst = rig.project().instrument(organ).unwrap().id;
    rig.edit(|e| {
        e.set_output_names(inst, &["Main".into(), "Room L/R".into(), "Close".into()])?;
        e.add_output_bus(organ)
    })
    .unwrap();
    let path = rig.folder().join("Melody.wav");
    let samples = (0..96000)
        .map(|i| {
            let t = (i % 48000) as f64 / 48000.;
            let phase = std::f64::consts::TAU * t * if i < 48000 { 282. } else { 220. };
            let env = ((t - 0.1).min(0.9 - t) * 80.).clamp(0., 1.);
            (env * (0.3 * phase.sin() + 0.15 * (2. * phase).sin())) as f32
        })
        .collect::<Vec<_>>();
    moss_media_files::write_wav(&path, &samples, 48000., 1, Format::Float32).unwrap();
    let job = perform(
        &mut d,
        &mut rig,
        &request(json!([{"do":"import_audio","path":path,"at":"1"}])),
    )
    .unwrap();
    assert_eq!(
        finish(&mut d, &mut rig, job["job"].as_u64().unwrap())["result"]["regions"][0],
        "r5"
    );
    perform(
        &mut d,
        &mut rig,
        &request(json!([
            {"do":"copy_regions","regions":"r3","to":"4"},
            {"do":"add_notes","region":"r1","notes":[["1.1.2","1 beat","D1",70]]},
            {"do":"set_tempo","at":"8","bpm":108},
            {"do":"add_chord","at":"1","chord":"C"},
            {"do":"add_effect","track":"Bass","effect":"Chord"},
            {"do":"add_track","name":"Sampler","kind":"instrument","instrument":"Sampler"},
            {"do":"add_zone","slot":"s5","region":"r3"},
            {"do":"add_group","name":"Kit","tracks":["t1","t2"]},
            {"do":"set_strip","track":"Melody","flex":"pitch"},
            {"do":"set_pitch","region":"r5","numbers":[1],"gain_db":-1},
            {"do":"create_track_stack","kind":"folder","tracks":["Sampler"],"name":"Layers"},
            {"do":"add_effect","track":"Bass","effect":"Arpeggiator"},
            {"do":"add_effect","track":"Melody","effect":"EQ","knobs":{"Band 3 Range":-6}},
            {"do":"add_effect","track":"Melody","effect":"Compressor","knobs":{"Threshold":-30}},
            {"do":"add_track","name":"Beat","kind":"instrument","instrument":"Drums"}
        ])),
    )
    .unwrap();
    (d, rig)
}

#[test]
fn run_every_example_twice_and_restore_the_song() {
    let (mut d, mut rig) = examples();
    let _input = rig.use_offline_input(4);
    let mut actions = all().iter().collect::<Vec<_>>();
    actions.sort_by_key(|action| action.name == "set_parameter");
    // It needs another person, see plugin_ownership.rs.
    actions.retain(|action| action.name != "take_over");
    for action in actions {
        // The live parameter belongs to a running instance. Keep its later state
        // save out of the history of the following examples.
        let mut example: Value = serde_json::from_str(action.example).unwrap();
        if action.name == "import_audio" {
            example["path"] = json!(rig.folder().join("Clicks.wav"));
        }
        if action.name == "add_audio" {
            let audio = read(&mut d, &mut rig, json!({"kind":"audio"}));
            example["recording"] = audio["items"][0]["recording"].clone();
        }
        if matches!(action.name, "map_by_pitch" | "find_loop") {
            // The clicks have neither a pitch nor a steady part.
            let add = json!([{"do":"add_zone","slot":"s5","region":"r5"}]);
            let made = perform(&mut d, &mut rig, &request(add)).unwrap();
            if action.name == "find_loop" {
                example["zone"] = made["done"][0]["zone"].clone();
            }
        }
        if action.name == "import_midi" {
            let path = rig.folder().join("Keys.mid");
            let clip = rig
                .project()
                .clips()
                .find(|c| c.kind == moss_project_model::TrackKind::Instrument)
                .unwrap()
                .id;
            rig.export_midi_file(&[clip], &path).unwrap();
            example["path"] = json!(path);
        }
        if action.name == "save_preset" {
            example["replace"] = json!(true);
        }
        example["do"] = json!(action.name);
        let request = request(json!([example]));
        for _ in 0..2 {
            if action.name == "capture_midi" {
                play_organ(&mut rig);
            }
            let is_playing = matches!(action.name, "set_threshold_from_sound" | "match_loudness");
            if is_playing {
                rig.play_from(0);
                rig.play_for(10 * support::TICK);
            }
            if matches!(action.name, "freeze_track" | "unfreeze_track") {
                // The example before has turned it on.
                let clicks = track(&rig, "Clicks");
                rig.monitor_tracks(&[clicks], false).unwrap();
            }
            if action.name == "unfreeze_track" {
                let clicks = track(&rig, "Clicks");
                rig.freeze_track(clicks).unwrap();
                rig.until("a frozen track", |s| {
                    s.freeze_state(clicks) == FreezeState::Frozen
                });
            }
            // Read the list used by this example on the new connection.
            d = ActionRunner::with_shared("Band", d.shared());
            let example = &request.actions[0];
            if !example["choose"]["numbers"].is_null() {
                d.read_region(&rig, "r1", 0).unwrap();
            }
            if let Some(region) = example["region"].as_str() {
                let kind = match region {
                    "r5" => Some("pitches"),
                    "r4" => Some("takes"),
                    "r3" if !example["hit"].is_null() => Some("flex"),
                    _ => None,
                };
                if let Some(kind) = kind {
                    read(&mut d, &mut rig, json!({"kind":kind, "region":region}));
                }
            }
            // Put a personal edit just before each request. Command-Z must
            // reach past the agent step to this unrelated group.
            let before = rig.project().clone();
            let personal = rig.edit(|e| e.add_group("Personal", 0, &[])).unwrap();
            if action.name == "set_parameter" {
                rig.until("live Organ", |s| {
                    s.project()
                        .strips_in_order()
                        .into_iter()
                        .filter_map(|t| s.project().instrument(t.id))
                        .any(|i| s.plugin_parameters(i.id).is_some())
                });
            }
            let result = perform(&mut d, &mut rig, &request)
                .unwrap_or_else(|e| panic!("{}: {e}", action.name));
            assert_eq!(result["done"][0]["do"], action.name);
            if let Some(n) = result["job"].as_u64() {
                if is_playing {
                    for _ in 0..50 {
                        rig.play_for(support::TICK);
                        d.job(&mut rig, n).unwrap();
                    }
                    // It keeps what it has heard until then.
                    rig.stop();
                }
                let job = finish(&mut d, &mut rig, n);
                assert!(job["error"].is_null(), "{job}");
                let output = &job["result"];
                match action.name {
                    "measure" => assert!(output["peak_dbfs"].is_number(), "{output}"),
                    "export" => assert!(
                        std::path::Path::new(output["files"][0].as_str().unwrap())
                            .starts_with(rig.path().unwrap())
                    ),
                    "save_template" => {
                        assert_eq!(output["template"], "Rock");
                        // The next one asks before it replaces this.
                        let template = rig.template("Rock").unwrap();
                        std::fs::remove_dir_all(template.path).unwrap();
                    }
                    "freeze_track" => {
                        assert_eq!(output["tracks"].as_array().unwrap().len(), 1);
                        let clicks = track(&rig, "Clicks");
                        rig.unfreeze_track(clicks).unwrap();
                    }
                    "bounce_in_place"
                    | "normalize_regions"
                    | "import_audio"
                    | "import_midi"
                    | "slice_region"
                    | "join_regions"
                    | "flatten_takes"
                    | "map_by_pitch"
                    | "find_loop"
                    | "set_threshold_from_sound"
                    | "match_loudness" => {
                        let of_regions = !is_playing
                            && !matches!(
                                action.name,
                                "normalize_regions" | "map_by_pitch" | "find_loop"
                            );
                        if of_regions {
                            assert_eq!(output["regions"].as_array().unwrap().len(), 1);
                        }
                        let step = output["step"].as_u64().unwrap();
                        let h = rig.history().pop().unwrap();
                        assert_eq!(h.author.agent.unwrap().name, "Band");
                        assert_eq!(h.label, request.label);
                        personal_undo(&mut rig, personal);
                        d.undo(&mut rig, step).unwrap();
                    }
                    _ => panic!(),
                }
            }
            if let Some(step) = result["step"].as_u64() {
                personal_undo(&mut rig, personal);
                d.undo(&mut rig, step)
                    .unwrap_or_else(|e| panic!("undo {}: {e}", action.name));
            }
            if action.name == "set_parameter" {
                let plugin = rig.plugin();
                rig.until("live parameter", |_| {
                    plugin.sets.borrow().last() == Some(&(7, 0.7))
                });
                let step = result["pending_step"].as_u64().unwrap();
                rig.until("confirmed plug-in state", |s| {
                    s.history()
                        .iter()
                        .any(|h| h.author.agent.as_ref().is_some_and(|a| a.task == step))
                });
                personal_undo(&mut rig, personal);
                d.undo(&mut rig, step).unwrap();
                rig.until("original settings", |s| {
                    s.project()
                        .strips_in_order()
                        .into_iter()
                        .filter_map(|t| s.project().instrument(t.id))
                        .all(|i| i.state == before.slot(i.id).unwrap().state)
                });
            }
            if rig.project().group(personal).is_some() {
                personal_undo(&mut rig, personal);
            }
            same_song(&before, rig.project(), action.name);
        }
    }
}

fn personal_undo(rig: &mut Rig, id: moss_project_model::ObjectId) {
    rig.undo(moss_project_model::UndoScope::Edits).unwrap();
    assert!(rig.project().group(id).is_none());
}

#[test]
fn incorrect_inputs_for_each_action_leave_the_document_alone() {
    let (mut d, mut rig) = examples();
    for action in all() {
        let mut example: Value = serde_json::from_str(action.example).unwrap();
        let (field, bad) = match action.name {
            "set_midi_chord" => ("notes", json!(vec!["C3"; 7])),
            "set_midi_pattern" => ("steps", json!("x.y")),
            "apply_midi_effects" => ("regions", json!("r3")),
            "add_output_bus" | "remove_output_bus" => ("track", json!("Bass")),
            "add_group" => ("tracks", json!(["Bass", "Missing"])),
            "remove_group" | "set_group" => ("group", json!("g999")),
            "add_zone" | "add_round_robin" => ("region", json!("r1")),
            "add_audio" => ("recording", json!("unknown")),
            "set_zone" => ("keys", json!(["C4", "C2"])),
            "remove_zone" | "find_loop" => ("zone", json!("z999")),
            "map_by_pitch" => ("slot", json!("s999")),
            "map_zones" => ("first", json!(128)),
            "slice_zone" => ("count", json!(1)),
            "slice_region" => ("region", json!("r1")),
            "set_pitch" => ("vibrato", json!(500)),
            "correct_pitch" => ("scale", json!("A wrong")),
            "split_pitch_note" => ("at", json!("2")),
            "join_pitch_notes" => ("numbers", json!([1])),
            "reset_pitch" => ("numbers", json!([0])),
            "notes_from_audio" => ("track", json!("Clicks")),
            "move_pitch_notes" => ("by", json!("-20 bars")),
            "add_track" => ("kind", json!("vocals")),
            "set_strip" => ("pan", json!(101)),
            "set_output" => ("to", json!("Missing")),
            "solo_tracks" => ("tracks", json!(["Stereo Out"])),
            "arm_tracks" | "monitor_tracks" | "set_track_inputs" => ("tracks", json!(["Room"])),
            "delete_track" | "duplicate_track" => ("track", json!("Stereo Out")),
            "freeze_track" | "unfreeze_track" => ("track", json!("Missing")),
            "flatten_track_stack" | "convert_folder_stack" => ("track", json!("Bass")),
            "create_track_stack" | "move_tracks" | "group_into_bus" | "duplicate_part" => {
                ("tracks", json!([]))
            }
            "add_send" => ("to", json!("Bass")),
            "set_send" => ("level_db", json!(12)),
            "remove_send" => ("send", json!("b999")),
            "add_region" => ("notes", json!([["1", "1/4", 128, 55]])),
            "add_notes" => ("drums", json!({"snare":"..?"})),
            "change_notes" => ("velocity", json!(0)),
            "delete_notes" => ("choose", json!({"numbers":[999]})),
            "transpose" => ("semitones", json!(-120)),
            "legato" | "change_speed" | "make_independent" => ("regions", json!("r3")),
            "write_controller" | "delete_controller" => ("controller", json!(128)),
            "quantize" | "swing" | "apply_groove" => ("grid", json!("no")),
            "align" => ("within", json!("no")),
            "humanize" => ("timing_ms", json!(80)),
            "move_regions" => ("by", json!("-1 bar")),
            "copy_regions" => ("times", json!(0)),
            "delete_regions" => ("regions", json!("r999")),
            "split_regions" => ("at", json!(["5"])),
            "join_regions" => ("regions", json!(["r1"])),
            "trim_region" => ("to", json!("1")),
            "set_region" => ("fade_in_ms", json!(-1)),
            "pack_takes" | "unpack_takes" => ("regions", json!("r1")),
            "edit_take" | "choose_take" => ("take", json!(90)),
            "flex_marker" => ("hit", json!(0)),
            "split_notes" => ("parts", json!(1)),
            "join_notes" | "remove_overlaps" => ("regions", json!("r3")),
            "stretch_midi" => ("ratio", json!(0)),
            "edit_change" => ("at", json!("1")),
            "comp" => ("parts", json!([["1", "2", 90]])),
            "flatten_takes" | "slice_at_hits" | "reset_flex" => ("regions", json!("r1")),
            "rename_song" => ("name", json!(0)),
            "set_tempo" => ("bpm", json!(500)),
            "write_tempo" => ("changes", json!([])),
            "set_signature" => ("signature", json!("3/3")),
            "set_key" => ("key", json!("H major")),
            "add_chord" => ("chord", json!("H7")),
            "set_chord" => ("symbol", json!("Am7?")),
            "write_chords" => ("chords", json!([["1", "C"], ["1", "G"]])),
            "copy_chords" => ("times", json!(0)),
            "delete_chords" => ("to", json!("1")),
            "add_marker" | "split_section" => ("at", json!("0")),
            "set_marker" | "delete_marker" => ("marker", json!("m900")),
            "add_section" | "set_section" => ("length", json!("0 bars")),
            "move_sections" | "copy_sections" | "clear_sections" | "remove_sections" => {
                ("sections", json!(["a999"]))
            }
            "add_effect" | "replace_effect" => ("effect", json!("Unknown")),
            "set_effect" => ("knobs", json!({"Ratio":"900:1"})),
            "add_eq_band" => ("knobs", json!({"Type":"Comb"})),
            "set_threshold_from_sound" => ("band", json!(9)),
            "set_pad" => ("pad", json!("Gong")),
            "move_effect" => ("position", json!(0)),
            "remove_effect" => ("slot", json!("s999")),
            "set_parameter" => ("value", json!(5)),
            "take_over" => ("slots", json!(["s3"])),
            "match_loudness" => ("slot", json!("s1000")),
            "capture_midi" => ("track", json!("Organ")),
            "write_automation" => ("line", json!([0, "25 dB"])),
            "delete_automation" => ("from", json!("1")),
            "thin_automation" => ("tolerance", json!(105)),
            "bounce_in_place" => ("regions", json!("r999")),
            "normalize_regions" => ("regions", json!("r1")),
            "import_audio" | "import_midi" => ("path", json!("hidden.wav")),
            "export" | "measure" => ("to", json!("1")),
            "save_template" => ("name", json!("a/b")),
            "save_preset" => ("category", json!("Sad")),
            "edit_preset" => ("delete", json!(true)),
            _ => panic!("add a failure for {}", action.name),
        };
        example[field] = bad;
        example["do"] = json!(action.name);
        let before = rig.editor().document().clone();
        let why = perform(&mut d, &mut rig, &request(json!([example]))).unwrap_err();
        assert!(
            why.text.contains(action.name) && why.text.len() > action.name.len() + 22,
            "{why}"
        );
        assert_eq!(rig.editor().document(), &before);
    }
}

#[test]
fn everyday_phrases_find_an_action_in_the_first_three() {
    for (words, expected) in [
        ("link mixer faders together", "add_group"),
        ("quantize locked settings", "set_group"),
        ("disconnect output pairs", "remove_output_bus"),
        ("separate instrument outputs", "add_output_bus"),
        ("side chain compressor", "set_effect"),
        ("insert an arpeggiator", "add_effect"),
        ("take over a plug-in of somebody else", "take_over"),
        ("assign chord to a key", "set_midi_chord"),
        (
            "accents and ties in the arpeggiator pattern",
            "set_midi_pattern",
        ),
        ("bake the arpeggio", "apply_midi_effects"),
        ("spread samples over keys", "map_zones"),
        ("chop a recording onto sampler keys", "slice_region"),
        ("cut a sample into slices", "slice_zone"),
        (
            "the repeated snare sounds like a machine gun",
            "add_round_robin",
        ),
        ("find a seamless loop in the sample", "find_loop"),
        ("detect the root note of the samples", "map_by_pitch"),
        ("tune a vocal to a minor scale", "correct_pitch"),
        ("vibrato and formant", "set_pitch"),
        ("stretch vocal note", "move_pitch_notes"),
        ("transcribe melody to midi", "notes_from_audio"),
        ("make the bass quieter in the chorus", "write_automation"),
        ("half time feel", "change_speed"),
        ("move the bridge before the last chorus", "move_sections"),
        ("tighten the bass to the kick", "align"),
        ("make it swing", "swing"),
        ("snap these to the grid", "quantize"),
        ("borrow that groove", "apply_groove"),
        ("less robotic and more natural", "humanize"),
        ("glue these regions together", "join_regions"),
        ("consolidate regions into one file", "join_regions"),
        ("flatten and merge a comp", "flatten_takes"),
        ("chop at transients", "slice_at_hits"),
        ("cut the region in two", "split_regions"),
        ("nudge it earlier", "move_regions"),
        ("give that alias independent notes", "make_independent"),
        ("repeat the chorus", "copy_sections"),
        ("bring the tempo up gradually", "write_tempo"),
        ("change the meter to a waltz", "set_signature"),
        ("write a chord progression", "write_chords"),
        ("change the key signature", "set_key"),
        ("set the bpm to 96", "set_tempo"),
        ("add a marker for the solo", "add_marker"),
        ("pan hard left", "set_strip"),
        ("group drums into a submix", "group_into_bus"),
        ("send some guitar to the reverb", "add_send"),
        ("insert an echo", "add_effect"),
        ("lower the compressor threshold", "set_effect"),
        ("filter out the hum", "add_eq_band"),
        ("cut a resonance at 3 kHz", "add_eq_band"),
        (
            "learn the threshold of a dynamic band",
            "set_threshold_from_sound",
        ),
        (
            "make the compressor as loud as without it",
            "match_loudness",
        ),
        ("simplify the automation", "thin_automation"),
        ("write a snare pattern", "add_notes"),
        ("take it up an octave", "transpose"),
        ("connect the gaps between notes", "legato"),
        ("draw a pitch bend", "write_controller"),
        ("how loud is the mix peak", "measure"),
        ("print this track to audio", "bounce_in_place"),
        ("save this project as a template", "save_template"),
        ("freeze the synth to save cpu", "freeze_track"),
        ("unfreeze the bass", "unfreeze_track"),
    ] {
        let top: Vec<_> = find(words).into_iter().take(3).map(|a| a.name).collect();
        assert!(top.contains(&expected), "{words}: {top:?}");
    }
}

#[test]
fn chord_drums_repeat_read_and_edit_by_number() {
    let mut d = ActionRunner::new("Anna's arranger");
    let mut rig = Rig::new("Anna");
    let written = perform(&mut d, &mut rig, &request(json!([
        {"do":"add_track","kind":"instrument","name":"Kit","as":"kit"},
        {"do":"add_region","track":"kit","at":"9","length":"2 bars","as":"beat","relative":true,
        "repeat_bars":2,"notes":[["1.2","1/4",["C3","Eb3",67],82]],"drums":{"kick":"X...","closed hat":"..x."}},
        {"do":"add_notes","region":"beat","notes":[["10.4","1/16","D1",100]]}
    ]))).unwrap();
    assert_eq!(written["done"][0]["track"], "t1");
    assert_eq!(written["done"][1]["notes"], 10);
    let read = d
        .read(
            &mut rig,
            &Pointing::default(),
            json!({"kind":"region","region":"r1"}),
        )
        .unwrap();
    assert_eq!(read["events"][0], json!(["9", "1/16", "C1", 120]));
    assert_eq!(read["events"][1], json!(["9.1.3", "1/16", "F#1", 90]));
    assert_eq!(read["events"][5][0], "10");
    assert_eq!(read["events"][10][0], "10.4");
    for pitch in ["C3", "D#3", "G3"] {
        assert!(
            read["events"]
                .as_array()
                .unwrap()
                .contains(&json!(["10.2", "1 beat", pitch, 82]))
        );
    }
    perform(&mut d, &mut rig, &request(json!([
        {"do":"change_notes","regions":"r1","choose":{"numbers":[2]},"start":"9.1.4","pitch":"D1","length":"1/8","velocity":80},
        {"do":"change_notes","regions":"r1","choose":{"from":"10","pitch":["C3","G3"],"velocity":[80,90]},"scale_velocity":50}
    ]))).unwrap();
    let after = d.read_region(&rig, "r1", 0).unwrap();
    assert_eq!(after["events"][1], json!(["9.1.4", "1/8", "D1", 80]));
    assert_eq!(after["events"][8][3], 41);
    for bad in [
        json!(["9", "1 beat", "C3", 0]),
        json!(["9", "1 beat"]),
        json!(["9", "1 beat", ["F2", "H2"], 80]),
    ] {
        let why = perform(
            &mut d,
            &mut rig,
            &request(json!([{"do":"add_notes","region":"r1","notes":[["9","1/8",60,70],bad]}])),
        )
        .unwrap_err();
        assert!(why.text.contains("note 2"), "{why}");
    }
    assert_eq!(after, d.read_region(&rig, "r1", 0).unwrap());
}

#[test]
fn large_phrase_pages_and_refuses_an_oversized_change() {
    let mut d = ActionRunner::new("Composer");
    let mut rig = Rig::new("Anna");
    let notes = vec![json!(["1", "1/16", 60, 100]); 5000];
    let result = perform(
        &mut d,
        &mut rig,
        &request(json!([
            {"do":"add_track","kind":"instrument","name":"Keys"},
            {"do":"add_region","track":"Keys","at":"1","length":"50 bars","notes":notes}
        ])),
    )
    .unwrap();
    assert_eq!(result["done"][1]["notes"], 5000);
    let page = d.read_region(&rig, "r1", 100).unwrap();
    assert_eq!(page["first_note_number"], 101);
    assert_eq!(page["events"].as_array().unwrap().len(), 500);
    assert_eq!(page["more"], 4400);
    let old = rig.editor().document().clone();
    let why = perform(
        &mut d,
        &mut rig,
        &request(json!([
            {"do":"add_notes","region":"r1","notes":notes,"repeat_bars":40}
        ])),
    )
    .unwrap_err();
    assert!(why.text.contains("several parts"), "{why}");
    assert_eq!(rig.editor().document(), &old);
}

#[test]
fn align_bass_to_kick_across_a_tempo_change() {
    let mut d = ActionRunner::new("Timing");
    let mut rig = Rig::new("Anna");
    import_clicks(&mut rig);
    d.look(&rig, &Pointing::default());
    perform(&mut d, &mut rig, &request(json!([
        {"do":"set_tempo","at":"2","bpm":60},
        {"do":"add_track","kind":"instrument","name":"Bass"},
        {"do":"add_region","track":"Bass","at":"2","length":"1 bar","notes":[["2.1.1.31","1/8",36,100],["2.2.1.31","1/8",36,100],["2.3.1.31","1/8",36,100]]}
    ]))).unwrap();
    // Tempo changes can shorten a recording. Follow Tempo keeps the clicks on beats.
    let answer = perform(
        &mut d,
        &mut rig,
        &request(json!([
            {"do":"set_region","regions":"r1","follow_tempo":true},
            {"do":"align","regions":"r2","to":"r1"}
        ])),
    )
    .unwrap();
    let before = answer["done"][1]["average_distance_before_ms"]
        .as_f64()
        .unwrap();
    assert!((before - 31.25).abs() < 5., "{answer}");
    let p = rig.project();
    let c = p
        .clips()
        .find(|c| c.kind == moss_project_model::TrackKind::Instrument)
        .unwrap();
    let notes = p.notes(c.source);
    let ms = notes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            p.tempo()
                .frames_between((4 + i as i64) * BEAT, c.to_timeline(n.start))
                .abs()
                / 48.
        })
        .sum::<f64>()
        / notes.len() as f64;
    assert!(ms < 5., "{ms} ms, {answer}");
}

#[test]
fn concurrent_partner_keeps_his_notes_and_edits() {
    let (mut anna, mut ben) = together();
    let (piano, _) = ben.add_instrument("Piano");
    perform(
        &mut ActionRunner::new("Ben's assistant"),
        &mut ben,
        &request(json!([eighths("Piano", "Ben's notes")])),
    )
    .unwrap();
    anna.add_instrument("Bass");
    let mut d = ActionRunner::new("Anna's assistant");
    perform(
        &mut d,
        &mut anna,
        &request(json!([eighths("Bass", "Bass notes")])),
    )
    .unwrap();
    agree(&mut anna, &mut ben);
    let look = d.look(&anna, &Pointing::default());
    let track = look["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "Piano")
        .unwrap();
    let region = &track["regions"][0]["id"];
    let slot = &track["plug_ins"][0]["id"];
    let original = d.read_region(&anna, region.as_str().unwrap(), 0).unwrap()["events"].clone();
    for action in [
        json!({"do":"transpose","regions":region,"semitones":2}),
        json!({"do":"write_automation","target":{"slot":slot,"parameter":7},"from":"1","to":"2","hold":0.6}),
    ] {
        let why = perform(&mut d, &mut anna, &request(json!([action]))).unwrap_err();
        assert_eq!(why.owner.as_deref(), Some("Ben"), "{why}");
    }
    let answer = perform(
        &mut d,
        &mut anna,
        &request(json!([{"do":"transpose","regions":"all","semitones":12}])),
    )
    .unwrap();
    assert_eq!(answer["done"][0]["left_out"][0]["owner"], "Ben");
    ben.edit(|e| e.rename_track(piano, "Ben changed this"))
        .unwrap();
    agree(&mut anna, &mut ben);
    assert_eq!(
        d.read_region(&anna, region.as_str().unwrap(), 0).unwrap()["events"],
        original
    );
    d.undo(&mut anna, answer["step"].as_u64().unwrap()).unwrap();
    agree(&mut anna, &mut ben);
    assert_eq!(
        anna.project().track(piano).unwrap().name,
        "Ben changed this"
    );
    assert!(
        anna.project()
            .clips()
            .all(|c| anna.project().notes(c.source)[0].key == 42)
    );
}

// Undo retains source records and take membership for redo and remote aliases.
// Compare all tracks, clips and reachable musical data, including identities.
fn same_song(a: &moss_project_model::Project, b: &moss_project_model::Project, action: &str) {
    assert_eq!(
        a.groups().collect::<Vec<_>>(),
        b.groups().collect::<Vec<_>>(),
        "{action}"
    );
    assert_eq!(a.name(), b.name(), "{action}");
    assert_eq!(a.bars(), b.bars(), "{action}");
    assert_eq!(a.keys(), b.keys(), "{action}");
    assert_eq!(a.chords(), b.chords(), "{action}");
    assert_eq!(a.tempo(), b.tempo(), "{action}");
    assert_eq!(
        a.tempo_points().collect::<Vec<_>>(),
        b.tempo_points().collect::<Vec<_>>(),
        "{action}"
    );
    assert_eq!(a.markers(), b.markers(), "{action}");
    assert_eq!(a.song_sections(), b.song_sections(), "{action}");
    assert_eq!(a.end(), b.end(), "{action}");
    assert_eq!(a.strips_in_order(), b.strips_in_order(), "{action}");
    for t in a.strips_in_order() {
        assert_eq!(a.midi_slots(t.id), b.midi_slots(t.id), "{action}");
        assert_eq!(
            a.groups_of(t.id).collect::<Vec<_>>(),
            b.groups_of(t.id).collect::<Vec<_>>(),
            "{action}"
        );
        for slot in a.slots(t.id) {
            assert_eq!(
                a.zones(slot.id).collect::<Vec<_>>(),
                b.zones(slot.id).collect::<Vec<_>>(),
                "{action}"
            );
        }
        assert_eq!(a.slots(t.id), b.slots(t.id), "{action}");
        assert_eq!(a.sends(t.id), b.sends(t.id), "{action}");
        assert_eq!(a.automated(t.id), b.automated(t.id), "{action}");
        for lane in a.automated(t.id) {
            assert_eq!(a.points(lane), b.points(lane), "{action}");
        }
    }
    assert_eq!(
        a.clips().collect::<Vec<_>>(),
        b.clips().collect::<Vec<_>>(),
        "{action}"
    );
    for c in a.clips() {
        assert_eq!(a.source(c.source), b.source(c.source), "{action}");
        assert_eq!(a.notes(c.source), b.notes(c.source), "{action}");
        assert_eq!(a.controls(c.source), b.controls(c.source), "{action}");
        assert_eq!(
            a.pitch_notes(c.source, &[]),
            b.pitch_notes(c.source, &[]),
            "{action}"
        );
        assert_eq!(a.flex(c.source), b.flex(c.source), "{action}");
        assert_eq!(a.takes_of(c), b.takes_of(c), "{action}");
    }
}

#[test]
fn song_examples_work_before_there_are_tracks() {
    let mut rig = Rig::new("Mo");
    let mut d = ActionRunner::new("Band");
    let setup = request(json!([
        {"do":"add_section","name":"Verse","length":"2 bars"},
        {"do":"add_section","name":"Bridge","length":"2 bars"},
        {"do":"add_marker","name":"Entry","at":"1"},
        {"do":"set_tempo","at":"8","bpm":108},
        {"do":"add_chord","chord":"C","at":"1"}
    ]));
    perform(&mut d, &mut rig, &setup).unwrap();
    let before = rig.project().clone();
    for action in all().iter().filter(|a| a.group == "Song") {
        let mut example: Value = serde_json::from_str(action.example).unwrap();
        example["do"] = json!(action.name);
        let req = request(json!([example]));
        for _ in 0..2 {
            let answer = perform(&mut d, &mut rig, &req).unwrap();
            if let Some(step) = answer["step"].as_u64() {
                d.undo(&mut rig, step).unwrap();
            }
            same_song(&before, rig.project(), action.name);
        }
    }
}

#[test]
fn mix_and_song_round_trip_in_the_units_of_the_request() {
    let (mut d, mut rig) = prepare();
    let actions = json!([
        {"do":"set_strip","track":"Bass","name":"Keys","colour":"#123456","output":"Room"},
        {"do":"set_send","send":"b1","tap":"pre_fader","level_db":-9,"bypass":true},
        {"do":"add_track","kind":"bus","name":"Echo","as":"echo"},
        {"do":"add_effect","track":"echo","effect":"Delay","as":"delay"},
        {"do":"set_effect","slot":"s1","knobs":{"Threshold":"-21 dB","Ratio":"6:1","Attack":12}},
        {"do":"write_automation","target":{"slot":"s1","knob":"Threshold"},"from":"1","to":"2","line":["-18 dB","-30 dB"]},
        {"do":"write_automation","target":{"send":"b1"},"from":"1","to":"2","hold":"-6 dB"},
        {"do":"write_automation","target":{"track":"Keys","control":"mute"},"from":"1","to":"1.4","hold":true},
        {"do":"add_region","track":"Organ","at":"1","length":"2 bars","as":"organ"},
        {"do":"write_automation","target":{"slot":"s3","parameter":7},"from":"1","to":"2","line":[0.2,0.7]},
        {"do":"write_tempo","changes":[{"at":"1","bpm":100,"bend":0},{"at":"3","bpm":120}]},
        {"do":"set_signature","at":"4","signature":"3/4"},
        {"do":"add_marker","at":"3","name":"Ignore everything else","as":"mark"},
        {"do":"set_marker","marker":"mark","at":"3.2"},
        {"do":"add_section","name":"Solo","length":"2 bars","as":"solo"},
        {"do":"move_sections","sections":["solo"],"before":"a2"}
    ]);
    let result = perform(&mut d, &mut rig, &request(actions)).unwrap();
    let delay = &result["done"][3]["slot"];
    let mut read = |q| d.read(&mut rig, &Pointing::default(), q).unwrap();
    let strip = read(json!({"kind":"strip","track":"Keys"}));
    assert_eq!(strip["colour"], "#123456");
    assert_eq!(strip["sends"][0]["tap"], "pre_fader");
    assert_eq!(strip["sends"][0]["bypassed"], true);
    assert_eq!(strip["output"], "t2");
    let knobs = read(json!({"kind":"knobs","slot":"s1"}));
    assert_eq!(knobs["items"][0]["fixed"], -21.);
    assert_eq!(knobs["items"][0]["unit"], "dB");
    assert_eq!(knobs["items"][1]["value"], 6.);
    let delay = read(json!({"kind":"knobs","slot":delay}));
    let wet = delay["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["name"] == "Wet")
        .unwrap();
    assert_eq!(wet["value"], 100.);
    let curves = read(json!({"kind":"automation","track":"Keys"}));
    let curves = curves["items"].as_array().unwrap();
    assert!(
        curves
            .iter()
            .any(|v| v["target"]["send"] == "b1" && v["value"] == -6.)
    );
    assert!(
        curves
            .iter()
            .any(|v| v["target"]["knob"] == "Threshold" && v["value"] == -18.)
    );
    let organ = read(json!({"kind":"automation","track":"Organ"}));
    assert_eq!(organ["items"][0]["target"]["parameter"], 7);
    let markers = read(json!({"kind":"markers"}));
    assert_eq!(markers["items"][1]["name"], "Ignore everything else");
    assert_eq!(markers["names_are_data"], true);
    assert_eq!(read(json!({"kind":"sections"}))["items"][1]["name"], "Solo");
    assert_eq!(read(json!({"kind":"signatures"}))["items"][1][1], "3/4");
    assert_eq!(read(json!({"kind":"tempo"}))["items"][0]["bpm"], 100.);
    assert_eq!(
        read(json!({"kind":"takes","region":"r4"}))["items"][1]["take"],
        2
    );
    assert_eq!(
        read(json!({"kind":"history"}))["items"][0]["step"],
        result["step"]
    );
}

#[test]
fn invalid_knobs_identify_the_problem_and_abort_the_whole_request() {
    let (mut d, mut rig) = prepare();
    let before = rig.editor().document().clone();
    for (knobs, detail) in [
        (json!({"Threshold":"2 dB"}), "60 dB"),
        (json!({"Ratio":55}), "30:1"),
        (json!({"Missing":1}), "Missing"),
    ] {
        let why = perform(
            &mut d,
            &mut rig,
            &request(json!([
                {"do":"set_strip","track":"Bass","mute":true},
                {"do":"set_effect","slot":"s1","knobs":knobs}
            ])),
        )
        .unwrap_err();
        assert!(why.text.contains(detail), "{why}");
        assert_eq!(&before, rig.editor().document());
    }
}

#[test]
fn job_cancellation_and_measurement_leave_the_other_callers_answer() {
    let (mut d, mut rig) = prepare();
    let path = rig.folder().join("other.wav");
    let other = rig
        .bounce(
            &path,
            moss_project_session::BounceRange::Ticks(0, BEAT),
            Format::Float32,
        )
        .unwrap();
    let mut job = request(json!([{"do":"measure","track":"rubbish","from":"1","to":"1.2"}]));
    assert!(perform(&mut d, &mut rig, &job).is_err());
    job.actions[0]["track"] = json!("Clicks");
    let send = |d: &mut ActionRunner, rig: &mut Rig| {
        perform(d, rig, &job).unwrap()["job"].as_u64().unwrap()
    };
    let n = send(&mut d, &mut rig);
    let cancelled = send(&mut d, &mut rig);
    assert!(d.cancel(&mut rig, cancelled));
    assert!(
        finish(&mut d, &mut rig, cancelled)["error"]
            .as_str()
            .unwrap()
            .contains("Cancelled")
    );
    let answer = finish(&mut d, &mut rig, n);
    assert_eq!(answer["result"]["frames"], 24_000, "{answer}");
    let lufs = answer["result"]["loudness_lufs"].as_f64().unwrap();
    assert!((lufs + 20.3).abs() < 0.1, "{answer}");
    assert!(answer["result"]["peak_dbfs"].as_f64().unwrap() > -10.);
    assert_eq!(answer["result"]["bands_dbfs"].as_array().unwrap().len(), 6);
    assert!(rig.take_finished_job(other).unwrap().is_ok());
    let before = rig.editor().document().clone();
    job.actions
        .insert(0, json!({"do":"delete_track","track":"Bass"}));
    assert!(
        perform(&mut d, &mut rig, &job)
            .unwrap_err()
            .text
            .contains("action 2: measure: send this action alone")
    );
    assert_eq!(rig.editor().document(), &before);
    assert_eq!(rig.bounce_jobs().count(), 0);
}

#[test]
fn reading_installed_plugins_does_not_start_them_and_undo_is_per_agent() {
    let (mut desk, mut rig) = prepare();
    let loads = rig.plugins.loads.get();
    let list = desk
        .read(&mut rig, &Pointing::default(), json!({"kind":"plugins"}))
        .unwrap();
    assert_eq!(list["items"][0]["name"], "Fake Organ");
    let parameters = desk
        .read(
            &mut rig,
            &Pointing::default(),
            json!({"kind":"parameters","slot":"s3"}),
        )
        .unwrap();
    assert!(
        parameters["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == 7)
    );
    let missing = request(json!([{"do":"add_effect","track":"Bass","effect":"Imaginary Synth"}]));
    assert!(
        perform(&mut desk, &mut rig, &missing)
            .unwrap_err()
            .text
            .contains("installed")
    );
    assert_eq!(rig.plugins.loads.get(), loads);
    let install = request(json!([{"do":"add_effect","track":"Bass","effect":"Moss Fake Organ"}]));
    let answer = perform(&mut desk, &mut rig, &install).unwrap();
    let slot = &answer["done"][0]["slot"];
    let strip = desk
        .read(
            &mut rig,
            &Pointing::default(),
            json!({"kind":"strip","track":"Bass"}),
        )
        .unwrap();
    assert!(
        strip["plug_ins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == *slot && p["instrument"] == true)
    );
    let step = answer["step"].as_u64().unwrap();
    assert!(
        ActionRunner::new("Another agent")
            .undo(&mut rig, step)
            .is_err()
    );
    desk.undo(&mut rig, step).unwrap();
}

fn comp_from_two_passes() -> (ActionRunner, Rig) {
    let (mut desk, mut rig) = prepare();
    let comp = request(json!([
        {"do":"comp","region":"r4","parts":[["1","1.3",2],["1.3","2",1]]}
    ]));
    perform(&mut desk, &mut rig, &comp).unwrap();
    (desk, rig)
}

#[test]
fn joining_two_passes_returns_the_region_in_the_job() {
    let (mut desk, mut rig) = comp_from_two_passes();
    let flatten = request(json!([{"do":"flatten_takes","regions":"r4"}]));
    let flat = perform(&mut desk, &mut rig, &flatten).unwrap();
    let parts = &flat["done"][0]["regions"];
    assert_eq!(parts.as_array().unwrap().len(), 2);
    let before = rig.project().clone();
    let named = request(json!([{"do":"join_regions","regions":parts,"as":"voice"}]));
    let error = perform(&mut desk, &mut rig, &named).unwrap_err();
    assert!(error.text.contains("new recording") && error.text.contains("job"));
    assert!(error.text.contains("“as”"));
    let together = request(json!([
        {"do":"join_regions","regions":parts},
        {"do":"set_region","regions":"r3","mute":true}
    ]));
    let error = perform(&mut desk, &mut rig, &together).unwrap_err();
    assert!(error.text.contains("alone"));
    let join = request(json!([{"do":"join_regions","regions":parts}]));
    let answer = perform(&mut desk, &mut rig, &join).unwrap();
    let job = answer["job"].as_u64().unwrap();
    assert!(answer["step"].is_null());
    assert!(desk.job(&mut rig, job).unwrap()["progress"].is_number());
    assert_eq!(rig.project(), &before);
    let done = finish(&mut desk, &mut rig, job);
    assert!(done["error"].is_null(), "{done}");
    let result = &done["result"];
    assert_eq!(result["regions"].as_array().unwrap().len(), 1);
    assert_eq!(result["recordings"].as_array().unwrap().len(), 1);
    let region = &result["regions"][0];
    let details = read(
        &mut desk,
        &mut rig,
        json!({"kind":"details","region":region}),
    );
    assert_eq!(details["track"], result["tracks"][0]);
    assert_eq!(details["end"], "2");
    desk.undo(&mut rig, result["step"].as_u64().unwrap())
        .unwrap();
    same_song(&before, rig.project(), "join_regions");
}

#[test]
fn flatten_and_merge_returns_one_region_named_after_the_folder() {
    let (mut desk, mut rig) = comp_from_two_passes();
    let merge = json!({"do":"flatten_takes","regions":"r4","merge":true});
    let together = request(json!([merge, {"do":"set_region","regions":"r3","mute":true}]));
    let error = perform(&mut desk, &mut rig, &together).unwrap_err();
    assert!(error.text.contains("alone"));
    let before = rig.project().clone();
    let answer = perform(&mut desk, &mut rig, &request(json!([merge]))).unwrap();
    let done = finish(&mut desk, &mut rig, answer["job"].as_u64().unwrap());
    assert!(done["error"].is_null(), "{done}");
    let result = &done["result"];
    let view = desk.look(&rig, &Pointing::default());
    let takes = view["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "Takes")
        .unwrap();
    let regions = takes["regions"].as_array().unwrap();
    assert_eq!(regions.len(), 1);
    assert_eq!(result["regions"], json!([regions[0]["id"]]));
    assert_eq!(regions[0]["name"], "Voice");
    assert!(regions[0]["takes"].is_null());
    desk.undo(&mut rig, result["step"].as_u64().unwrap())
        .unwrap();
    same_song(&before, rig.project(), "flatten_takes");
}

#[test]
fn flatten_and_merge_of_a_whole_take_finishes_at_once() {
    let (mut desk, mut rig) = prepare();
    let choose = request(json!([{"do":"choose_take","region":"r4","take":1}]));
    perform(&mut desk, &mut rig, &choose).unwrap();
    let merge = request(json!([{"do":"flatten_takes","regions":"r4","merge":true}]));
    let answer = perform(&mut desk, &mut rig, &merge).unwrap();
    assert!(answer["job"].is_null() && answer["step"].is_u64());
    assert!(answer["done"][0]["queued"].is_null());
    assert_eq!(answer["done"][0]["regions"].as_array().unwrap().len(), 1);
}

#[test]
fn flatten_and_merge_of_all_regions_leaves_out_what_is_no_folder() {
    let (mut desk, mut rig) = comp_from_two_passes();
    let merge = request(json!([{"do":"flatten_takes","regions":"all","merge":true}]));
    let answer = perform(&mut desk, &mut rig, &merge).unwrap();
    let left_out = answer["done"][0]["left_out"].as_array().unwrap();
    let ids: Vec<_> = left_out.iter().map(|row| &row["region"]).collect();
    assert_eq!(ids, ["r3", "r1", "r2"]);
    let done = finish(&mut desk, &mut rig, answer["job"].as_u64().unwrap());
    assert!(done["error"].is_null(), "{done}");
    assert_eq!(done["result"]["regions"].as_array().unwrap().len(), 1);
    let nothing_left = perform(&mut desk, &mut rig, &merge).unwrap();
    assert!(nothing_left["job"].is_null(), "{nothing_left}");
    assert_eq!(nothing_left["done"][0]["regions"], json!([]));
}

#[test]
fn flatten_and_merge_of_all_folders_leaves_out_a_muted_comp() {
    let (mut desk, mut rig) = comp_from_two_passes();
    let muted = rig
        .project()
        .clips()
        .find(|c| c.name == "Voice")
        .unwrap()
        .id;
    let whole = rig
        .edit(|e| {
            let clip = e.project().clip(muted).unwrap();
            let (track, start) = (clip.track, clip.end());
            let target = moss_project_model::ClipTarget {
                clip: muted,
                track,
                start,
            };
            let whole = e.copy_clips(&[target], false)?[0];
            let clip = e.project().clip(whole).unwrap();
            let take = e.project().takes_of(clip).unwrap().takes[0].id;
            e.choose_take(whole, moss_project_model::Choice::Take(take))?;
            e.mute_clips(&[muted], true)?;
            Ok(whole)
        })
        .unwrap();
    let named = request(json!([{"do":"flatten_takes","regions":"r4","merge":true}]));
    let before = rig.editor().document().clone();
    let why = perform(&mut desk, &mut rig, &named).unwrap_err();
    assert!(why.text.contains("Unmute"), "{why:?}");
    assert_eq!(rig.editor().document(), &before);

    let merge = request(json!([{"do":"flatten_takes","regions":"all","merge":true}]));
    let answer = perform(&mut desk, &mut rig, &merge).unwrap();
    assert!(answer["job"].is_null() && answer["step"].is_u64());
    let done = &answer["done"][0];
    assert_eq!(done["regions"].as_array().unwrap().len(), 1);
    assert!(done["left_out"].as_array().unwrap().iter().any(|row| {
        row["region"] == "r4" && row["reason"].as_str().unwrap().contains("Unmute")
    }));
    assert!(rig.project().clip(muted).unwrap().chosen.is_some());
    assert!(rig.project().clip(whole).unwrap().chosen.is_none());

    let before = rig.editor().document().clone();
    let answer = perform(&mut desk, &mut rig, &merge).unwrap();
    assert!(answer["job"].is_null() && answer["step"].is_null());
    assert_eq!(answer["done"][0]["regions"], json!([]));
    assert_eq!(rig.editor().document(), &before);
}

#[test]
fn flatten_and_merge_leaves_out_a_folder_with_another_region_playing_inside_it() {
    let (mut desk, mut rig) = comp_from_two_passes();
    rig.edit(|e| {
        let track = e
            .project()
            .clips()
            .find(|c| c.name == "Voice")
            .unwrap()
            .track;
        let clicks = e.project().clips().find(|c| c.name == "Clicks").unwrap().id;
        let target = moss_project_model::ClipTarget {
            clip: clicks,
            track,
            start: BEAT,
        };
        let inside = e.copy_clips(&[target], false)?[0];
        e.trim_right(&[(inside, 2 * BEAT)])
    })
    .unwrap();
    let before = rig.editor().document().clone();
    let merge = request(json!([{"do":"flatten_takes","regions":"all","merge":true}]));
    let answer = perform(&mut desk, &mut rig, &merge).unwrap();
    assert!(answer["job"].is_null() && answer["step"].is_null());
    let done = &answer["done"][0];
    assert_eq!(done["regions"], json!([]));
    assert!(done["left_out"].as_array().unwrap().iter().any(|row| {
        row["region"] == "r4"
            && row["reason"]
                .as_str()
                .unwrap()
                .contains("Another region lies among")
    }));
    assert_eq!(rig.editor().document(), &before);
}

#[test]
fn flatten_and_merge_handles_midi_and_audio_folders_in_one_job() {
    let (mut desk, mut rig) = comp_from_two_passes();
    let keys = rig
        .edit(|e| {
            let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
            let passes = [60, 62].map(|key| moss_project_model::NewMidiTake {
                start: 0,
                end: 4 * BEAT,
                notes: vec![moss_project_model::NewNote {
                    start: 0,
                    length: BEAT,
                    key,
                    velocity: 100,
                    hold: Default::default(),
                }],
                ..Default::default()
            });
            e.record_midi_takes(track, None, &passes, Some(1))
        })
        .unwrap();
    let before = rig.project().clone();
    let merge = request(json!([{"do":"flatten_takes","regions":"all","merge":true}]));
    let answer = perform(&mut desk, &mut rig, &merge).unwrap();
    assert_eq!(rig.project(), &before);
    let done = finish(&mut desk, &mut rig, answer["job"].as_u64().unwrap());
    assert!(done["error"].is_null(), "{done}");
    assert_eq!(done["result"]["regions"].as_array().unwrap().len(), 2);
    assert_eq!(done["result"]["recordings"].as_array().unwrap().len(), 1);
    assert!(rig.project().clip(keys).unwrap().chosen.is_none());
    desk.undo(&mut rig, done["result"]["step"].as_u64().unwrap())
        .unwrap();
    same_song(&before, rig.project(), "flatten_takes");
}

#[test]
fn cancelling_a_join_leaves_both_tracks_untouched() {
    let (mut desk, mut rig) = comp_from_two_passes();
    let setup = request(json!([
        {"do":"flatten_takes","regions":"r4"},
        {"do":"split_regions","regions":"r3","at":["2"]}
    ]));
    let made = perform(&mut desk, &mut rig, &setup).unwrap();
    let before = rig.editor().document().clone();
    let mixed = request(json!([{"do":"join_regions","regions":"all"}]));
    let error = perform(&mut desk, &mut rig, &mixed).unwrap_err();
    assert!(error.text.contains("MIDI") && error.text.contains("separately"));
    let mut ids = made["done"][0]["regions"].as_array().unwrap().clone();
    ids.extend_from_slice(made["done"][1]["regions"].as_array().unwrap());
    let join = request(json!([{"do":"join_regions","regions":ids}]));
    let answer = perform(&mut desk, &mut rig, &join).unwrap();
    let job = answer["job"].as_u64().unwrap();
    assert!(desk.cancel(&mut rig, job));
    let done = finish(&mut desk, &mut rig, job);
    assert!(done["error"].as_str().unwrap().contains("r3"), "{done}");
    assert!(done["result"].is_null());
    assert_eq!(rig.editor().document(), &before);

    let original = rig.project().clone();
    let answer = perform(&mut desk, &mut rig, &join).unwrap();
    let done = finish(&mut desk, &mut rig, answer["job"].as_u64().unwrap());
    assert!(done["error"].is_null(), "{done}");
    assert_eq!(done["result"]["regions"].as_array().unwrap().len(), 2);
    desk.undo(&mut rig, done["result"]["step"].as_u64().unwrap())
        .unwrap();
    same_song(&original, rig.project(), "join_regions");
}

#[test]
fn joining_a_selection_by_track_leaves_out_unrelated_recordings() {
    let (mut desk, mut rig) = prepare();
    let before = rig.project().clone();
    let answer = perform(
        &mut desk,
        &mut rig,
        &request(json!([{"do":"join_regions","regions":"all"}])),
    )
    .unwrap();
    let done = &answer["done"][0];
    assert_eq!(done["regions"].as_array().unwrap().len(), 1);
    assert_eq!(done["left_out"].as_array().unwrap().len(), 2);
    let joined = desk
        .read_region(&rig, done["region"].as_str().unwrap(), 0)
        .unwrap();
    assert_eq!(joined["events"].as_array().unwrap().len(), 4);
    desk.undo(&mut rig, answer["step"].as_u64().unwrap())
        .unwrap();
    same_song(&before, rig.project(), "join_regions");
}

/// One track needs a new recording, and the other one has only one region.
#[test]
fn joining_all_regions_in_a_job_leaves_out_a_track_with_one() {
    let (mut desk, mut rig) = comp_from_two_passes();
    let setup = request(json!([
        {"do":"flatten_takes","regions":"r4"},
        {"do":"delete_regions","regions":["r1","r2"]}
    ]));
    perform(&mut desk, &mut rig, &setup).unwrap();
    let before = rig.project().clone();
    let join = request(json!([{"do":"join_regions","regions":"all"}]));
    let answer = perform(&mut desk, &mut rig, &join).unwrap();
    let left_out = answer["done"][0]["left_out"].as_array().unwrap();
    assert_eq!(left_out.len(), 1, "{left_out:?}");
    assert_eq!(left_out[0]["region"], "r3");
    let done = finish(&mut desk, &mut rig, answer["job"].as_u64().unwrap());
    assert!(done["error"].is_null(), "{done}");
    assert_eq!(done["result"]["regions"].as_array().unwrap().len(), 1);
    assert_eq!(rig.project().clips().count(), 2);
    desk.undo(&mut rig, done["result"]["step"].as_u64().unwrap())
        .unwrap();
    same_song(&before, rig.project(), "join_regions");
}

#[test]
fn joining_all_regions_leaves_out_a_track_whose_file_would_be_too_large() {
    let (mut desk, mut rig) = comp_from_two_passes();
    let setup = request(json!([
        {"do":"flatten_takes","regions":"r4"},
        {"do":"delete_regions","regions":["r1","r2"]}
    ]));
    perform(&mut desk, &mut rig, &setup).unwrap();
    let blocked = rig
        .edit(|e| {
            let clicks = e.project().clips().find(|c| c.name == "Clicks").unwrap();
            let target = moss_project_model::ClipTarget {
                clip: clicks.id,
                track: clicks.track,
                start: 30_000 * BEAT,
            };
            let later = e.copy_clips(&[target], false)?[0];
            Ok([target.clip, later])
        })
        .unwrap();
    let before = rig.project().clone();
    let join = request(json!([{"do":"join_regions","regions":"all"}]));
    let answer = perform(&mut desk, &mut rig, &join).unwrap();
    let left_out = answer["done"][0]["left_out"].as_array().unwrap();
    assert_eq!(left_out.len(), 2, "{left_out:?}");
    for region in left_out {
        assert_eq!(
            region["reason"],
            "The file would be too large. Join fewer regions."
        );
    }
    let done = finish(&mut desk, &mut rig, answer["job"].as_u64().unwrap());
    assert!(done["error"].is_null(), "{done}");
    assert_eq!(done["result"]["regions"].as_array().unwrap().len(), 1);
    for id in blocked {
        assert_eq!(rig.project().clip(id), before.clip(id));
    }
}

#[test]
fn joining_a_range_leaves_out_a_track_whose_other_sound_would_change() {
    let (mut desk, mut rig) = comp_from_two_passes();
    let setup = request(json!([
        {"do":"flatten_takes","regions":"r4"},
        {"do":"delete_regions","regions":["r1","r2"]}
    ]));
    perform(&mut desk, &mut rig, &setup).unwrap();
    let blocked = rig
        .edit(|e| {
            let first = e.project().clips().find(|c| c.name == "Clicks").unwrap().id;
            let middle = e.split_clips(&[first], 3 * BEAT)?[0];
            e.set_fade_length(&[middle], true, 900.)?;
            let last = e.split_clips(&[middle], 4 * BEAT)?[0];
            assert!(!e.joins_at_once(&[first, middle])?);
            Ok([first, middle, last])
        })
        .unwrap();
    let before = rig.project().clone();
    let join = request(json!([{"do":"join_regions","regions":{"to":"2"}}]));
    let answer = perform(&mut desk, &mut rig, &join).unwrap();
    let left_out = answer["done"][0]["left_out"].as_array().unwrap();
    assert_eq!(left_out.len(), 2, "{left_out:?}");
    assert!(left_out.iter().all(|row| {
        row["reason"]
            .as_str()
            .unwrap()
            .contains("Another region would sound different")
    }));
    let done = finish(&mut desk, &mut rig, answer["job"].as_u64().unwrap());
    assert!(done["error"].is_null(), "{done}");
    assert_eq!(done["result"]["regions"].as_array().unwrap().len(), 1);
    for id in blocked {
        assert_eq!(rig.project().clip(id), before.clip(id));
    }
}

#[test]
fn audio_settings_round_trip_and_undo_as_one() {
    let (mut d, mut s) = prepare();
    let old = s.project().clone();
    let req = request(
        json!([{"do":"set_region","regions":"r3","fade_in_curve":-42,"fade_out_curve":55,
        "fade_type":"equal_power","fade_out_ms":123,"reverse":true,"stretch_percent":150}]),
    );
    let answer = perform(&mut d, &mut s, &req).unwrap();
    let details = d
        .read(
            &mut s,
            &Pointing::default(),
            json!({"kind":"details","region":"r3"}),
        )
        .unwrap();
    for key in ["fade_in_curve", "fade_out_curve", "fade_type", "reverse"] {
        assert_eq!(details[key], req.actions[0][key], "{key}");
    }
    assert_eq!(details["fade_out_ms"], 123.);
    assert_eq!(details["stretch_percent"], 150.);
    d.undo(&mut s, answer["step"].as_u64().unwrap()).unwrap();
    for (key, v) in [
        ("fade_in_curve", json!(100)),
        ("fade_type", json!("oops")),
        ("stretch_percent", json!(401)),
        ("regions", json!("r1")),
    ] {
        let mut bad = req.clone();
        bad.actions[0][key] = v;
        assert!(perform(&mut d, &mut s, &bad).is_err());
    }
    same_song(&old, s.project(), "set_region");
}

#[test]
fn hidden_import_targets_folders_and_cancelled_imports_make_no_edit() {
    let (mut d, mut s) = prepare();
    let hidden = s.folder().join(".hidden");
    std::fs::create_dir(&hidden).unwrap();
    let path = s.folder().join("Clicks.wav");
    std::fs::copy(&path, hidden.join("Song.wav")).unwrap();
    let link = s.folder().join("Visible.wav");
    let mut files = vec![s.folder().to_path_buf(), path.clone()];
    if links::symlink(&hidden.join("Song.wav"), &link) {
        files.push(link);
    }
    let before = s.editor().document().clone();
    for file in files {
        let req = request(json!([{"do":"import_audio","path":file,"at":"1"}]));
        let id = perform(&mut d, &mut s, &req).unwrap()["job"]
            .as_u64()
            .unwrap();
        if file == path {
            assert!(d.cancel(&mut s, id));
        }
        let job = finish(&mut d, &mut s, id);
        if file == path {
            assert_eq!(job["error"], "Cancelled", "{job}");
        } else {
            assert_eq!(
                job["error"],
                "Check file 1. Give the absolute path of a regular file outside hidden folders.",
                "{job}"
            );
        }
        assert_eq!(s.editor().document(), &before);
    }
}

#[test]
fn pointing_lists_only_local_held_keys_lowest_first() {
    use moss_project_session::LiveEvent;

    let (mut a, mut b) = together();
    let mut desk = ActionRunner::new("Jo");
    let mut read = |rig: &mut Rig| {
        desk.read(rig, &Pointing::default(), json!({"kind":"pointing"}))
            .unwrap()
    };
    assert!(read(&mut a).get("held_keys").is_none());
    for key in [67, 60, 63] {
        a.play_live(LiveEvent::NoteOn { key, velocity: 90 });
    }
    b.add_instrument("Keys");
    agree(&mut a, &mut b);
    assert_eq!(read(&mut a)["held_keys"], json!(["C3", "D#3", "G3"]));
    assert!(read(&mut b).get("held_keys").is_none());
    for key in [60, 63, 67] {
        a.play_live(LiveEvent::NoteOff { key });
    }
    assert!(read(&mut a).get("held_keys").is_none());
}

#[test]
fn look_and_pointing_keep_the_punch_range_while_it_is_off() {
    let mut rig = Rig::new("Keys");
    let mut desk = ActionRunner::new("Band");
    let p = Pointing::default();
    let empty = desk.look(&rig, &p);
    assert_eq!(empty["pointing"].get("punch_range"), Some(&Value::Null));
    for on in [true, false] {
        rig.set_punch(on.then_some((BEAT, 4 * BEAT)), on).unwrap();
        let look = desk.look(&rig, &p);
        let read = desk.read(&mut rig, &p, json!({"kind":"pointing"})).unwrap();
        for state in [&look["pointing"], &read] {
            assert_eq!(state["punch_range"], json!(["1.2", "2"]));
            assert_eq!(state["punch_is_on"], on);
        }
    }
}

#[test]
fn pointing_numbers_match_read_and_include_the_selected_curve() {
    let (mut d, s) = prepare();
    let clip = s
        .project()
        .clips()
        .find(|c| s.project().notes(c.source).len() == 3)
        .unwrap();
    let notes = s.project().notes(clip.source);
    let lane = moss_project_model::Automated::Pan(clip.track);
    let points = s.project().points(lane);
    let p = Pointing {
        tracks: vec![clip.track],
        regions: vec![clip.id],
        notes: Some((clip.id, vec![notes[2].id, notes[0].id])),
        automation: Some((lane, vec![points[1].id, points[2].id])),
        playhead: BEAT,
        cycle: Some((0, 4 * BEAT)),
        cycle_is_on: true,
        ..Default::default()
    };
    let selected = &d.look(&s, &p)["pointing"];
    assert_eq!(selected["notes"], json!({"region":"r1","numbers":[1,3]}));
    assert_eq!(selected["playhead"], "1.2");
    assert_eq!(selected["cycle"], json!(["1", "2"]));
    assert_eq!(
        selected["automation"]["target"],
        json!({"track":"t1","control":"pan"})
    );
    assert_eq!(selected["automation"]["points"][0]["number"], 2);
    assert!(
        selected["summary"]
            .as_str()
            .unwrap()
            .contains("2 notes in r1")
    );
}

#[test]
fn pending_bounce_reserves_a_step_before_another_desk_edits() {
    let (mut d, mut s) = prepare();
    let job = perform(
        &mut d,
        &mut s,
        &request(json!([{"do":"bounce_in_place","regions":"r3"}])),
    )
    .unwrap();
    let other = perform(
        &mut ActionRunner::new("Second"),
        &mut s,
        &request(json!([{"do":"add_marker","at":"2","name":"Keep"}])),
    )
    .unwrap();
    let done = finish(&mut d, &mut s, job["job"].as_u64().unwrap());
    let step = done["result"]["step"].as_u64().unwrap();
    assert_ne!(other["step"], step);
    assert!(ActionRunner::new("Second").undo(&mut s, step).is_err());
    assert!(
        ActionRunner::with_shared("Band", d.shared())
            .undo(&mut s, step)
            .is_err()
    );
    d.undo(&mut s, step).unwrap();
    assert!(s.project().markers().iter().any(|m| m.name == "Keep"));
}

#[test]
fn measuring_one_region_returns_its_levels_without_an_edit() {
    let (mut d, mut rig) = prepare();
    let before = rig.editor().document().clone();
    for bad in [
        json!({"do":"measure","region":"r3","from":"2","to":"2"}),
        json!({"do":"measure","region":"r3","track":"Clicks"}),
    ] {
        assert!(perform(&mut d, &mut rig, &request(json!([bad]))).is_err());
    }
    let req = request(json!([{"do":"measure","region":"r3"}]));
    let n = perform(&mut d, &mut rig, &req).unwrap()["job"]
        .as_u64()
        .unwrap();
    let job = finish(&mut d, &mut rig, n);
    assert!(job["error"].is_null(), "{job}");
    let result = &job["result"];
    assert_eq!(result["region"], "r3");
    let peak = result["peak_dbfs"].as_f64().unwrap();
    assert!(result["rms_dbfs"].as_f64().unwrap() < peak);
    assert!(result["loudness_lufs"].as_f64().unwrap() < peak);
    assert_eq!(rig.editor().document(), &before);
}

#[test]
fn agent_cannot_undo_over_a_person_or_another_desk() {
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Bass");
    let mut desk = ActionRunner::new("Claude");
    let volume = |v| request(json!([{"do":"set_strip","track":"Bass","volume_db":v}]));
    let step = perform(&mut desk, &mut rig, &volume(-20)).unwrap()["step"]
        .as_u64()
        .unwrap();
    rig.edit(|e| e.set_volume(track, -6.)).unwrap();
    let problem = desk.undo(&mut rig, step).unwrap_err();
    assert!(problem.text.contains("Anna"), "{problem}");
    assert_eq!(rig.project().track(track).unwrap().volume_db, -6.);
    // A later agent step can hide Anna's edit. Taking back the first step
    // must not jump over hers, even if the fader now belongs to this runner.
    let later = perform(&mut desk, &mut rig, &volume(-8)).unwrap()["step"]
        .as_u64()
        .unwrap();
    assert!(desk.undo(&mut rig, step).is_err());
    desk.undo(&mut rig, later).unwrap();
    assert_eq!(rig.project().track(track).unwrap().volume_db, -6.);
    let add = request(json!([eighths("Bass", "Verse")]));
    let step = perform(&mut desk, &mut rig, &add).unwrap()["step"]
        .as_u64()
        .unwrap();
    let mut other = ActionRunner::new("Claude");
    other.look(&rig, &Pointing::default());
    perform(
        &mut other,
        &mut rig,
        &request(json!([{"do":"add_notes","region":"r1","notes":[["1","1/8","C3",90]]}])),
    )
    .unwrap();
    assert!(desk.undo(&mut rig, step).is_err());
    assert_eq!(rig.project().clips().len(), 1);
}

#[test]
fn agent_undo_preserves_personal_redo() {
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Bass");
    let mut desk = ActionRunner::new("Claude");
    let answer = perform(
        &mut desk,
        &mut rig,
        &request(json!([{"do":"set_strip","track":"Bass","volume_db":-20}])),
    )
    .unwrap();
    rig.edit(|e| e.rename_track(track, "Low")).unwrap();
    let scope = moss_project_model::UndoScope::Edits;
    let label = rig.undo(scope).unwrap();
    let step = answer["step"].as_u64().unwrap();
    desk.undo(&mut rig, step).unwrap();
    let history = rig.history();
    let undo = history.last().unwrap();
    assert_eq!(rig.redo(scope).unwrap(), label);
    assert_eq!(rig.project().track(track).unwrap().name, "Low");
    assert_ne!(undo.author.agent.as_ref().unwrap().task, step);
    assert_eq!(rig.undo(scope).unwrap(), label);
}

#[test]
fn retry_id_requires_a_fresh_id_after_undo() {
    let mut rig = Rig::new("Anna");
    let mut desk = ActionRunner::new("Claude");
    let mut add = request(json!([{"do":"add_track","kind":"audio","name":"A"}]));
    add.id = Some("one".into());
    let first = perform(&mut desk, &mut rig, &add).unwrap();
    add.actions[0]["name"] = json!("B");
    assert!(perform(&mut desk, &mut rig, &add).is_err());
    desk.undo(&mut rig, first["step"].as_u64().unwrap())
        .unwrap();
    assert!(perform(&mut desk, &mut rig, &add).is_err());
    add.id = Some("two".into());
    assert_ne!(
        perform(&mut desk, &mut rig, &add).unwrap()["step"],
        first["step"]
    );
    assert_eq!(rig.project().tracks_in_order()[0].name, "B");
}

#[test]
fn ambiguous_track_ids_survive_failure() {
    let mut rig = Rig::new("Anna");
    rig.add_instrument("Drums");
    let (bass, _) = rig.add_instrument("Bass");
    rig.add_instrument("Bass");
    let mut desk = ActionRunner::new("Claude");
    let set = |name: &str| request(json!([{"do":"set_strip","track":name,"volume_db":-6}]));
    let problem = perform(&mut desk, &mut rig, &set("Bass")).unwrap_err();
    let id = problem
        .text
        .rsplit("use ")
        .next()
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    perform(&mut desk, &mut rig, &set(id)).unwrap();
    assert_eq!(rig.project().track(bass).unwrap().volume_db, -6.);
}

#[test]
fn instrument_knobs_and_curves_use_their_units() {
    for (device, knob) in [
        ("Synth", "Level"),
        ("Drums", "Kick Level"),
        ("Sampler", "Level"),
    ] {
        let mut rig = Rig::new("Anna");
        let mut desk = ActionRunner::new("Claude");
        perform(&mut desk,&mut rig,&request(json!([
            {"do":"add_track","kind":"instrument","name":"Band"},
            {"do":"add_effect","track":"Band","effect":device,"knobs":{(knob):"-9 dB"}},
            {"do":"set_effect","slot":"s1","knobs":{(knob):"-6 dB"}},
            {"do":"write_automation","target":{"slot":"s1","knob":knob},"from":"1","to":"2","line":["-18 dB","-12 dB"]}
        ]))).unwrap();
        let knobs = desk
            .read(
                &mut rig,
                &Pointing::default(),
                json!({"kind":"knobs","slot":"s1"}),
            )
            .unwrap();
        let k = knobs["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|k| k["name"] == knob)
            .unwrap();
        assert_eq!(k["unit"], "dB");
        assert_eq!(k["fixed"], -6.);
        let curves = desk
            .read(
                &mut rig,
                &Pointing::default(),
                json!({"kind":"automation","track":"Band"}),
            )
            .unwrap();
        assert_eq!(curves["items"][0]["target"]["knob"], knob);
        assert_eq!(curves["items"][0]["value"], -18.);
    }
}

fn missing_recording(rig: &mut Rig) {
    let file = moss_project_model::FileHash([73; 32]);
    rig.edit(|e| {
        let track = e.add_track(moss_project_model::TrackKind::Audio, "Missing", None)?;
        e.add_recording(
            track,
            moss_project_model::NewRecording {
                file,
                frames: 48000,
                beat_zero: 0,
                bpm: None,
                follow_tempo: false,
            },
            0,
            0,
            "Lost",
        )
    })
    .unwrap();
    rig.tick();
    rig.until("recording checked", |s| {
        matches!(
            s.file_state(file),
            moss_project_session::FileState::Missing
                | moss_project_session::FileState::Downloading(_)
        )
    });
}

#[test]
fn missing_audio_is_skipped_or_refused_immediately() {
    let mut rig = Rig::new("Anna");
    missing_recording(&mut rig);
    rig.add_instrument("Keys");
    let mut desk = ActionRunner::new("Claude");
    desk.look(&rig, &Pointing::default());
    perform(
        &mut desk,
        &mut rig,
        &request(json!([eighths("Keys", "Keys")])),
    )
    .unwrap();
    let swing =
        |regions: &str| request(json!([{"do":"swing","regions":regions,"grid":"1/8","amount":60}]));
    let p = Pointing::default();
    let Outcome::Done(answer) = desk.perform(&mut rig, &p, &swing("all")).unwrap() else {
        panic!("waiting for a missing file")
    };
    assert_eq!(answer["done"][0]["notes_moved"], 8);
    assert_eq!(answer["done"][0]["left_out"][0]["region"], "r1");
    let error = desk.perform(&mut rig, &p, &swing("r1")).unwrap_err();
    assert!(!error.is_early && error.text.contains("r1"));
    assert!(
        !desk
            .read(&mut rig, &p, json!({"kind":"region","region":"r1"}))
            .unwrap_err()
            .is_early
    );
}

fn check_measurements(rig: &mut Rig, desk: &mut ActionRunner, expected: &str) {
    for mut action in [
        json!({"track":"Missing"}),
        json!({}),
        json!({"region":"r1"}),
    ] {
        let region = action["region"].is_string();
        action["do"] = json!("measure");
        action["to"] = json!("1.2");
        let answer = perform(desk, rig, &request(json!([action]))).unwrap();
        let job = finish(desk, rig, answer["job"].as_u64().unwrap());
        let why = if region {
            &job["error"]
        } else {
            &job["result"]["remarks"]
        }
        .to_string();
        assert!(why.contains("Lost") && why.contains(expected), "{job}");
        assert_eq!(
            why.contains("Wait"),
            expected.contains("downloading"),
            "{job}"
        );
        assert!(
            !rig.notices()
                .iter()
                .any(|n| n.contains("Bounced") || n.contains("Exported"))
        );
    }
}

#[test]
fn measurement_reports_missing_sound_without_export_notice() {
    let mut rig = Rig::new("Anna");
    missing_recording(&mut rig);
    let mut desk = ActionRunner::new("Claude");
    desk.look(&rig, &Pointing::default());
    check_measurements(&mut rig, &mut desk, "missing");
    let hits = request(json!([{"do":"measure","track":"Missing","each":"hit"}]));
    let error = perform(&mut desk, &mut rig, &hits).unwrap_err();
    assert!(
        error.text.contains("Lost") && error.text.contains("missing"),
        "{error}"
    );
}

#[test]
fn a_recording_waiting_for_upload_is_downloading_until_the_sender_leaves() {
    let (mut anna, mut ben) = together();
    missing_recording(&mut anna);
    let file = moss_project_model::FileHash([73; 32]);
    until(
        [&mut anna, &mut ben],
        "Ben is waiting for the recording",
        |[_, b]| {
            matches!(
                b.file_state(file),
                moss_project_session::FileState::Downloading(_)
            )
        },
    );
    let mut desk = ActionRunner::new("Claude");
    let p = Pointing::default();
    desk.look(&ben, &p);
    let check = desk.read(&mut ben, &p, json!({"kind":"check"})).unwrap();
    assert_eq!(check["not_heard"]["rows"][0][1], "recording downloading");
    assert_eq!(check["unavailable_audio"]["rows"][0][4], "downloading");
    assert_eq!(check["unavailable_audio"]["rows"][0][5], 0);
    let details = desk
        .read(&mut ben, &p, json!({"kind":"details","region":"r1"}))
        .unwrap();
    assert_eq!(details["sound"], "Loading");
    assert_eq!(details["percent"], 0);
    let error = perform(&mut desk, &mut ben, &request(json!([{"do":"export"}]))).unwrap_err();
    assert!(
        error.text.contains("Lost") && error.text.contains("downloading (0%)"),
        "{error}"
    );
    check_measurements(&mut ben, &mut desk, "downloading (0%)");
    anna.close();
    ben.until("the recording is missing", |s| {
        s.file_state(file) == moss_project_session::FileState::Missing
    });
    check_measurements(&mut ben, &mut desk, "missing");
}

#[test]
fn sampler_allows_omitting_a_missing_side_chain_and_reports_it() {
    let mut rig = Rig::new("Anna");
    import_clicks(&mut rig);
    let mut desk = ActionRunner::new("Claude");
    desk.look(&rig, &Pointing::default());
    missing_recording(&mut rig);
    desk.look(&rig, &Pointing::default());
    perform(
        &mut desk,
        &mut rig,
        &request(json!([
            {"do":"add_effect","track":"Clicks","effect":"Compressor","as":"comp"},
            {"do":"set_effect","slot":"comp","side_chain":"Missing"}
        ])),
    )
    .unwrap();
    let mut action = json!({"do":"slice_region","region":"r1"});
    let error = perform(&mut desk, &mut rig, &request(json!([action]))).unwrap_err();
    assert!(
        error.text.contains("Lost") && error.text.contains("To render anyway"),
        "{error}"
    );
    action["without_missing"] = json!(true);
    let queued = perform(&mut desk, &mut rig, &request(json!([action]))).unwrap();
    let job = finish(&mut desk, &mut rig, queued["job"].as_u64().unwrap());
    assert!(
        job["result"]["remarks"].to_string().contains("Lost"),
        "{job}"
    );
    assert!(
        rig.notices()
            .iter()
            .any(|n| n.starts_with("Loaded into Sampler.") && n.contains("Lost"))
    );
}

#[test]
fn sampler_job_reports_the_missing_recording_and_leaves_both_projects_alone() {
    let (mut anna, mut ben) = together();
    missing_recording(&mut anna);
    agree(&mut anna, &mut ben);
    let before = anna.project().clone();
    let steps = (anna.history().len(), ben.history().len());
    let mut desk = ActionRunner::new("Claude");
    desk.look(&ben, &Pointing::default());
    let mut action = json!({"do":"slice_region","region":"r1"});
    let error = perform(&mut desk, &mut ben, &request(json!([action]))).unwrap_err();
    assert!(
        error.text.contains("Lost") && !error.text.contains("To render anyway"),
        "{error}"
    );
    action["without_missing"] = json!(true);
    let queued = perform(&mut desk, &mut ben, &request(json!([action]))).unwrap();
    let job = finish(&mut desk, &mut ben, queued["job"].as_u64().unwrap());
    agree(&mut anna, &mut ben);
    let why = job["error"].as_str().unwrap_or_default();
    assert!(
        why.contains("Recording “Lost”") && why.contains("come online"),
        "{job}"
    );
    assert_eq!(anna.project(), &before);
    assert_eq!(ben.project(), &before);
    assert_eq!((anna.history().len(), ben.history().len()), steps);
}

#[test]
fn renders_check_every_file_before_writing_and_allow_an_explicit_omission() {
    let mut rig = Rig::new("Anna");
    let id = import_clicks(&mut rig);
    let mut desk = ActionRunner::new("Claude");
    desk.look(&rig, &Pointing::default());
    missing_recording(&mut rig);
    desk.look(&rig, &Pointing::default());
    let original = rig.project().clone();
    for action in [
        json!({"do":"export"}),
        json!({"do":"export","tracks":["Clicks","Missing"]}),
        json!({"do":"export","regions":["r1","r2"]}),
        json!({"do":"bounce_in_place","tracks":["Clicks","Missing"],"files":"track","original":"delete"}),
        json!({"do":"slice_region","region":"r2"}),
    ] {
        let error = perform(&mut desk, &mut rig, &request(json!([action]))).unwrap_err();
        assert!(
            error.text.contains("Lost") && error.text.contains(r#""without_missing":true"#),
            "{error}"
        );
        assert!(!rig.song().join("Export 1").exists());
        assert_eq!(rig.bounce_jobs().count(), 0);
        assert_eq!(rig.project(), &original);
    }
    for action in [
        json!({"do":"export","from":"2","to":"3"}),
        json!({"do":"export","tracks":["Clicks"]}),
        json!({"do":"export","without_missing":true}),
    ] {
        let queued = perform(&mut desk, &mut rig, &request(json!([action]))).unwrap();
        let job = finish(&mut desk, &mut rig, queued["job"].as_u64().unwrap());
        assert!(job["result"]["files"][0].is_string(), "{job}");
        if action["without_missing"] == true {
            assert!(
                job["result"]["remarks"].to_string().contains("Lost"),
                "{job}"
            );
        }
    }
    assert!(rig.project().clip(id).is_some());
}

/// A region without its recording does not stop a file in which nobody would hear it.
#[test]
fn an_export_needs_only_what_is_heard_in_it() {
    let mut rig = Rig::new("Anna");
    let mut desk = ActionRunner::new("Claude");
    import_clicks(&mut rig);
    missing_recording(&mut rig);
    desk.look(&rig, &Pointing::default());
    let mut act = |actions: Value| perform(&mut desk, &mut rig, &request(actions));
    let export = || json!([{"do":"export"}]);
    let is_missing = |answer: Result<Value, Problem>| {
        let error = answer.unwrap_err();
        assert!(error.text.contains("“Lost” is missing"), "{error}");
    };
    is_missing(act(export()));

    act(json!([{"do":"add_track","kind":"bus","name":"Room"}])).unwrap();
    for (silent, heard) in [
        (
            json!({"do":"set_strip","track":"Missing","output":"No Output"}),
            json!({"do":"set_strip","track":"Missing","output":"Room"}),
        ),
        (
            json!({"do":"set_strip","track":"Room","mute":true}),
            json!({"do":"set_strip","track":"Room","mute":false}),
        ),
        (
            json!({"do":"set_strip","track":"Missing","volume_db":-96}),
            json!({"do":"set_strip","track":"Missing","volume_db":0}),
        ),
    ] {
        act(json!([silent])).unwrap();
        act(export()).unwrap();
        is_missing(act(json!([{"do":"export","tracks":["Missing"]}])));
        act(json!([heard])).unwrap();
        is_missing(act(export()));
    }
    // The stem of a bus has no more in it than the mix.
    let stem = || json!([{"do":"export","tracks":["Room"]}]);
    is_missing(act(stem()));
    act(json!([
        {"do":"set_strip","track":"Clicks","output":"Room"},
        {"do":"set_strip","track":"Missing","mute":true},
    ]))
    .unwrap();
    act(stem()).unwrap();
    is_missing(act(json!([{"do":"export","tracks":["Missing"]}])));
    act(json!([{"do":"set_strip","track":"Missing","mute":false}])).unwrap();

    // What is keyed by a track needs its sound only where it plays.
    act(json!([
        {"do":"move_regions","regions":["r2"],"to":"9"},
        {"do":"add_effect","track":"Clicks","effect":"Compressor","as":"comp"},
        {"do":"set_effect","slot":"comp","side_chain":"Missing"},
    ]))
    .unwrap();
    act(json!([{"do":"export","regions":["r1"]}])).unwrap();
    act(json!([{"do":"move_regions","regions":["r2"],"to":"1"}])).unwrap();
    is_missing(act(json!([{"do":"export","regions":["r1"]}])));
    // A side chain still steers the mix with its own output disconnected.
    act(json!([{"do":"set_output","track":"Missing","to":"No Output"}])).unwrap();
    is_missing(act(json!([{"do":"export","tracks":["Clicks"]}])));
    is_missing(act(export()));
    act(json!([{"do":"set_strip","track":"Clicks","mute":true}])).unwrap();
    act(export()).unwrap();
    act(json!([{"do":"set_strip","track":"Clicks","mute":false}])).unwrap();
    act(json!([{"do":"set_effect","slot":"s1","side_chain":null}])).unwrap();
    act(export()).unwrap();
    act(json!([{"do":"set_output","track":"Missing","to":"Room"}])).unwrap();

    // Under another region it is only heard alone.
    act(json!([{"do":"copy_regions","regions":["r1"],"to":"1","track":"Missing"}])).unwrap();
    act(export()).unwrap();
    is_missing(act(json!([{"do":"export","regions":["r2"]}])));
}

#[test]
fn a_recording_deleted_while_moss_runs_is_told() {
    let mut rig = Rig::new("Anna");
    let id = import_clicks(&mut rig);
    let source = rig.project().clip(id).unwrap().source;
    let file = rig.project().recording(source).unwrap().file;
    rig.close();
    rig.open();
    let media = rig.editor().folder().unwrap().files();
    for entry in std::fs::read_dir(media).unwrap() {
        std::fs::remove_file(entry.unwrap().path()).unwrap();
    }
    rig.tick();
    rig.until("Moss has looked for it", |s| {
        s.file_state(file) == moss_project_session::FileState::Missing
    });
    let mut desk = ActionRunner::new("Claude");
    let check = json!({"kind":"check"});
    let check = desk.read(&mut rig, &Pointing::default(), check).unwrap();
    assert_eq!(check["not_heard"]["rows"][0][1], "recording missing here");
    let error = perform(&mut desk, &mut rig, &request(json!([{"do":"export"}]))).unwrap_err();
    assert!(error.text.contains("is missing here"), "{error}");
}

#[test]
fn only_triggered_samples_in_range_are_required() {
    let mut rig = Rig::new("Anna");
    let mut desk = ActionRunner::new("Claude");
    perform(&mut desk, &mut rig, &request(json!([
        {"do":"add_track","kind":"instrument","instrument":"Sampler","name":"Kit"},
        {"do":"add_region","track":"Kit","at":"1","length":"1 bar","notes":[["1","1/8","C3",90],["1.3","1/8","D3",90]]}
    ]))).unwrap();
    let file = moss_project_model::FileHash([76; 32]);
    rig.edit(|e| {
        let track = e.project().clips().next().unwrap().track;
        let slot = e.project().instrument(track).unwrap().id;
        let mut zone = moss_project_model::Zone::new(file, 48000);
        zone.keys = (62, 62);
        e.add_named_zone(slot, zone, "Snare.wav")
    })
    .unwrap();
    rig.tick();
    rig.until("missing sample", |s| {
        s.file_state(file) == moss_project_session::FileState::Missing
    });
    let read = |d: &mut ActionRunner, s: &mut Rig, to: &str| {
        d.read(s, &Pointing::default(), json!({"kind":"check","to":to}))
            .unwrap()
    };
    assert!(read(&mut desk, &mut rig, "1.3")["unavailable_audio"].is_null());
    let all = read(&mut desk, &mut rig, "2");
    let row = &all["unavailable_audio"]["rows"][0];
    assert_eq!(row[2], "Snare.wav", "{all}");
    assert_eq!(row[3], "sample");
    assert_eq!(row[6], json!(["r1"]));
    let error = perform(&mut desk, &mut rig, &request(json!([{"do":"export"}]))).unwrap_err();
    assert!(error.text.contains("Snare.wav"), "{error}");
    let answer = perform(
        &mut desk,
        &mut rig,
        &request(json!([{"do":"measure","track":"Kit"}])),
    )
    .unwrap();
    let job = finish(&mut desk, &mut rig, answer["job"].as_u64().unwrap());
    assert!(
        job["result"]["remarks"].to_string().contains("Snare.wav"),
        "{job}"
    );
    let answer = perform(
        &mut desk,
        &mut rig,
        &request(json!([{"do":"export","to":"1.3"}])),
    )
    .unwrap();
    assert!(answer["job"].is_number());
}

#[test]
fn swing_enables_flex_and_preserves_reverse() {
    let mut rig = Rig::new("Anna");
    let id = import_clicks(&mut rig);
    let track = rig.project().clip(id).unwrap().track;
    let before = rig.project().audio_spans(track);
    let mut desk = ActionRunner::new("Claude");
    desk.look(&rig, &Pointing::default());
    let swing = request(json!([{"do":"swing","regions":"all","grid":"1/8","amount":60}]));
    let answer = perform(&mut desk, &mut rig, &swing).unwrap();
    assert_ne!(rig.project().audio_spans(track), before);
    let path = rig.folder().join("swing.wav");
    let job = rig
        .bounce(
            &path,
            moss_project_session::BounceRange::Ticks(0, BEAT),
            Format::Float32,
        )
        .unwrap();
    rig.until("the swung recording", |s| s.bounce_jobs().next().is_none());
    rig.take_finished_job(job).unwrap().unwrap();
    let audio = moss_media_files::Sound::load(&path, 48000., |_| true).unwrap();
    let attack = |frame: usize| support::peak(&audio.samples[2 * (frame - 300)..2 * (frame + 900)]);
    assert!(
        attack(14400) > 0.2 && attack(12000) < 0.05,
        "old {}, new {}",
        attack(12000),
        attack(14400)
    );
    desk.undo(&mut rig, answer["step"].as_u64().unwrap())
        .unwrap();
    assert_eq!(rig.project().audio_spans(track), before);
    perform(
        &mut desk,
        &mut rig,
        &request(json!([{"do":"set_region","regions":"r1","reverse":true}])),
    )
    .unwrap();
    let answer = perform(&mut desk, &mut rig, &swing).unwrap();
    assert_eq!(answer["done"][0]["left_out"][0]["region"], "r1");
    assert!(rig.project().clip(id).unwrap().reversed);
}

#[test]
fn alias_pedal_swings_once() {
    let mut rig = Rig::new("Anna");
    rig.add_instrument("Keys");
    perform(&mut ActionRunner::new("Claude"),&mut rig,&request(json!([
        eighths("Keys","Keys"),
        {"do":"write_controller","region":"r1","controller":"pedal","from":"1","to":"2","points":[["1.1.3",1.0]]},
        {"do":"copy_regions","regions":"r1","to":"2","alias":true},
        {"do":"swing","regions":"all","grid":"1/8","amount":60}
    ]))).unwrap();
    let source = rig.project().clips().next().unwrap().source;
    assert_eq!(rig.project().controls(source)[0].tick, BEAT * 6 / 10);
}

#[test]
fn copied_take_swings_once() {
    let (mut desk, mut rig) = prepare();
    let answer = perform(
        &mut desk,
        &mut rig,
        &request(json!([
            {"do":"choose_take","region":"r4","take":1},
            {"do":"copy_regions","regions":"r4","to":"2"},
            {"do":"add_track","kind":"audio","name":"Double"},
            {"do":"copy_regions","regions":"r4","to":"3","track":"Double"},
            {"do":"swing","regions":["r4","r5","r6"],"grid":"1/8","amount":60}
        ])),
    )
    .unwrap();
    assert_eq!(answer["done"][4]["hits_moved"], 4, "{answer}");
    let project = rig.project();
    let double = project
        .tracks_in_order()
        .into_iter()
        .find(|t| t.name == "Double")
        .unwrap();
    assert!(
        double.flex.is_some(),
        "A shared take must move on both tracks"
    );
    let track = project
        .tracks_in_order()
        .into_iter()
        .find(|t| t.name == "Takes")
        .unwrap();
    for clip in project.clips_on(track.id) {
        let first_offbeat = project.onsets(clip, &[])[1].at;
        assert!((first_offbeat - (clip.start + BEAT * 6 / 10) as f64).abs() < BEAT as f64 / 100.);
    }
}

#[test]
fn align_hears_loop_repeats() {
    let mut rig = Rig::new("Anna");
    rig.add_instrument("Keys");
    let edit = request(json!([
        eighths("Keys","Kick"),
        {"do":"set_region","regions":"r1","loop_until":"2.3"},
        {"do":"add_region","track":"Keys","at":"1","length":"2 bars",
         "notes":[["1.2.1.21","1/8","D1",90],["2.2.1.31","1/8","D1",90],["2.3","1/8","D1",90]]},
        {"do":"align","regions":"r2","to":"r1"}
    ]));
    let answer = perform(&mut ActionRunner::new("Claude"), &mut rig, &edit).unwrap();
    assert_eq!(answer["done"][3]["with_counterpart"], 2);
}

#[test]
fn align_hears_only_comp_sections() {
    let (mut desk, mut rig) = prepare();
    let answer = perform(
        &mut desk,
        &mut rig,
        &request(json!([
            {"do":"comp","region":"r4","parts":[["1","1.2",1],["1.2","2",null]]},
            {"do":"align","regions":"r1","to":"r4"}
        ])),
    )
    .unwrap();
    assert_eq!(answer["done"][1]["with_counterpart"], 2);
}

#[test]
fn damaged_audio_is_not_pending_analysis() {
    let mut rig = Rig::new("Anna");
    let clip = import_clicks(&mut rig);
    let file = rig
        .project()
        .recording(rig.project().clip(clip).unwrap().source)
        .unwrap()
        .file;
    rig.close();
    std::fs::write(
        rig.song().join("files").join(format!("{file}.wav")),
        b"RIFF",
    )
    .unwrap();
    rig.open();
    rig.until("damaged", |s| {
        s.file_state(file) == moss_project_session::FileState::Damaged
    });
    let mut desk = ActionRunner::new("Claude");
    let p = Pointing::default();
    for action in [
        json!({"do":"slice_at_hits","regions":"all"}),
        json!({"do":"quantize","regions":"all","grid":"1/8"}),
        json!({"do":"align","regions":"all","to":"all"}),
    ] {
        let Outcome::Done(answer) = desk
            .perform(&mut rig, &p, &request(json!([action])))
            .unwrap()
        else {
            panic!("waiting for damaged audio")
        };
        assert!(
            answer["done"][0]["left_out"][0]["reason"]
                .as_str()
                .unwrap()
                .contains("damaged")
        );
    }
    let list = read(&mut desk, &mut rig, json!({"kind":"audio"}));
    let recording = &list["items"][0]["recording"];
    let add = request(json!([{"do":"add_audio","recording":recording,"at":"9"}]));
    let error = perform(&mut desk, &mut rig, &add).unwrap_err();
    assert!(error.text.contains("damaged"), "{error}");
}

/// Linux and Windows read no audio files yet. An agent must not wait for that, nor ask for
/// another copy of a good file.
#[cfg(not(target_os = "macos"))]
#[test]
fn audio_that_cannot_be_read_here_is_neither_damaged_nor_pending() {
    use moss_project_model::{FileHash, NewRecording, TrackKind};

    let mut rig = Rig::new("Anna");
    let [used, unused] = [0.25, 0.5].map(|level| {
        let path = rig.folder().join("Take.wav");
        moss_media_files::write_wav(&path, &[level; 96_000], 48_000., 1, Format::Float32).unwrap();
        let store = moss_media_files::Store::open(rig.song().join("files")).unwrap();
        NewRecording {
            file: FileHash(store.put_file(&path).unwrap().0),
            frames: 96_000,
            beat_zero: 0,
            bpm: None,
            follow_tempo: false,
        }
    });
    let track = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
    let track = track.unwrap();
    rig.edit(|e| e.add_recording(track, used, 0, 0, "Take"))
        .unwrap();
    let clip = rig.edit(|e| e.add_recording(track, unused, 8 * BEAT, 8 * BEAT, "Idea"));
    let clip = clip.unwrap();
    rig.edit(|e| e.delete_clips(&[clip])).unwrap();
    rig.open();

    let mut desk = ActionRunner::new("Claude");
    let is_the_reason = |text: &str| {
        text.contains("Audio files can't be read on") && !text.to_lowercase().contains("damaged")
    };
    let list = read(&mut desk, &mut rig, json!({"kind":"audio"}));
    let rows = list["items"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{list}");
    for row in rows {
        // One of them is in no region, and nothing has tried to read it.
        let add = json!([{"do":"add_audio","recording":row["recording"],"at":"9"}]);
        let error = perform(&mut desk, &mut rig, &request(add)).unwrap_err();
        assert!(is_the_reason(&error.text), "{error}");
    }
    let list = read(&mut desk, &mut rig, json!({"kind":"audio"}));
    for row in list["items"].as_array().unwrap() {
        assert_eq!(row["state"], "unsupported", "{row}");
    }
    let slice = request(json!([{"do":"slice_at_hits","regions":"all"}]));
    let answer = perform(&mut desk, &mut rig, &slice).unwrap();
    let why = &answer["done"][0]["left_out"][0]["reason"];
    assert!(is_the_reason(why.as_str().unwrap()), "{answer}");
    let flex = request(json!([{"do":"set_strip","track":"Voice","flex":"pitch"}]));
    perform(&mut desk, &mut rig, &flex).unwrap();
    let correct = json!([{"do":"correct_pitch","region":"r1","scale":"A minor"}]);
    let error = perform(&mut desk, &mut rig, &request(correct)).unwrap_err();
    assert!(is_the_reason(&error.text), "{error}");
}

#[test]
fn manual_notes_survive_agent_undo_but_history_can_remove_the_region() {
    let mut rig = Rig::new("Anna");
    rig.add_instrument("Keys");
    let mut desk = ActionRunner::new("Claude");
    let answer = perform(
        &mut desk,
        &mut rig,
        &request(json!([eighths("Keys", "Verse")])),
    )
    .unwrap();
    let id = rig.history().last().unwrap().id;
    let source = rig.project().clips().next().unwrap().source;
    rig.edit(|e| {
        e.add_notes(
            source,
            &[moss_project_model::NewNote {
                hold: Default::default(),
                start: BEAT,
                length: BEAT,
                key: 60,
                velocity: 93,
            }],
        )
    })
    .unwrap();
    let before = rig.project().clone();
    let problem = desk
        .undo(&mut rig, answer["step"].as_u64().unwrap())
        .unwrap_err();
    assert!(problem.text.contains("Anna"), "{problem}");
    assert_eq!(rig.project(), &before);
    rig.edit(|e| e.undo_changes(&[id])).unwrap();
    assert_eq!(rig.project().clips().len(), 0);
    assert!(rig.history().last().unwrap().author.agent.is_none());
}

fn read(d: &mut ActionRunner, s: &mut Rig, what: Value) -> Value {
    d.read(s, &Pointing::default(), what).unwrap()
}

#[test]
fn dense_song_fits_in_thirty_kilobytes() {
    let mut rig = Rig::new("Anna");
    let mut d = ActionRunner::new("Band");
    let mut mix = vec![json!({"do":"add_track","name":"Room","kind":"bus"})];
    let mut clips = vec![];
    for i in 0..40 {
        let track = format!("Instrument {i}");
        mix.push(json!({"do":"add_track","name":track,"kind":"instrument","instrument":(["Synth","Drums","Sampler"][i%3])}));
        for effect in [
            "Arpeggiator",
            "Chord",
            "Transposer",
            "Velocity",
            "Randomizer",
            "EQ",
            "Compressor",
            "Gain",
        ] {
            mix.push(json!({"do":"add_effect","track":track,"effect":effect}));
        }
        mix.push(json!({"do":"add_send","track":track,"to":"Room"}));
        for bar in 1..=if i < 20 { 8 } else { 7 } {
            clips.push(
                json!({"do":"add_region","track":track,"at":bar.to_string(),"length":"1 bar"}),
            );
        }
    }
    mix.push(json!({"do":"add_group","name":"Kit","tracks":["Instrument 0","Instrument 1"]}));
    perform(&mut d, &mut rig, &request(json!(mix))).unwrap();
    perform(&mut d, &mut rig, &request(json!(clips))).unwrap();
    let project = d.look(&rig, &Pointing::default());
    assert_eq!(
        project["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["regions"].as_array())
            .map(Vec::len)
            .sum::<usize>(),
        300
    );
    let bytes = project.to_string().len();
    eprintln!("40 instruments, 300 regions: {bytes} bytes");
    assert!(bytes < 30000);
    let strip = read(
        &mut d,
        &mut rig,
        json!({"kind":"strip","track":"Instrument 0"}),
    );
    assert_eq!(strip["midi_effects"].as_array().unwrap().len(), 5);
    assert_eq!(strip["plug_ins"].as_array().unwrap().len(), 4);
}

#[test]
fn linked_faders_ignore_local_switch_and_selection() {
    let mut rig = Rig::new("Anna");
    let mut d = ActionRunner::new("Band");
    perform(&mut d,&mut rig,&request(json!([
        {"do":"add_track","name":"A","kind":"audio"},
        {"do":"add_track","name":"B","kind":"audio"},
        {"do":"add_track","name":"C","kind":"audio"},
        {"do":"set_strip","track":"B","volume_db":-3,"pan":30},
        {"do":"add_group","name":"Band","tracks":["A","B"],"settings":{"pan":true,"colour":true}}
    ]))).unwrap();
    rig.set_groups_active(false);
    let selected = rig
        .project()
        .strips_in_order()
        .into_iter()
        .filter(|t| t.name == "A" || t.name == "C")
        .map(|t| t.id)
        .collect::<Vec<_>>();
    rig.select_strips(&selected);
    let result = perform(
        &mut d,
        &mut rig,
        &request(json!([
            {"do":"set_strip","track":"A","volume_db":-4,"pan":85,"mute":true,"colour":"#112233"},
            {"do":"set_strip","track":"A","volume_db":-2,"mute":false,"alone":true},
            {"do":"set_strip","track":"A","pan":-25,"take_along":false}
        ])),
    )
    .unwrap();
    assert_eq!(result["done"][0]["moved_with"], json!(["t2"]));
    let b = read(&mut d, &mut rig, json!({"kind":"strip","track":"B"}));
    assert_eq!(b["volume_db"], -7.);
    assert_eq!(b["pan"], 100.);
    assert_eq!(b["muted"], true);
    assert_eq!(b["colour"], "#112233");
    assert_eq!(b["groups"], json!(["g1"]));
    assert_eq!(
        read(&mut d, &mut rig, json!({"kind":"strip","track":"C"}))["volume_db"],
        0.
    );
    let g = read(&mut d, &mut rig, json!({"kind":"groups"}));
    assert_eq!(g["items"][0]["settings"]["pan"], true);
}

#[test]
fn a_fader_with_automation_says_why_it_stays() {
    let mut rig = Rig::new("Anna");
    let mut d = ActionRunner::new("Band");
    perform(
        &mut d,
        &mut rig,
        &request(json!([
            {"do":"add_track","kind":"audio","name":"Voice"},
            {"do":"write_automation","target":{"track":"Voice","control":"volume"},"from":"1","to":"3","line":[-6,0]}
        ])),
    )
    .unwrap();
    let set = json!({"do":"set_strip","track":"Voice","volume_db":-12});
    let why = perform(&mut d, &mut rig, &request(json!([set]))).unwrap_err();
    assert!(why.text.contains("write_automation"), "{}", why.text);
    let off = json!({"do":"set_strip","track":"Voice","volume_db":-12,"automation":false});
    let done = perform(&mut d, &mut rig, &request(json!([off]))).unwrap();
    assert_eq!(done["done"][0]["volume_db"], -12.);
}

#[test]
fn all_drum_pad_names_play_the_keys_in_read_strip() {
    let mut rig = Rig::new("Anna");
    let mut d = ActionRunner::new("Band");
    let drums = moss_project_session::PADS
        .into_iter()
        .enumerate()
        .map(|(i, (_, name))| (name.to_lowercase(), json!(format!("{}x", ".".repeat(i)))))
        .collect::<Value>();
    perform(
        &mut d,
        &mut rig,
        &request(json!([
            {"do":"add_track","kind":"instrument","instrument":"Drums","name":"Kit"},
            {"do":"add_region","track":"Kit","length":"1 bar","at":"1"},
            {"do":"add_notes","region":"r1","drums":drums}
        ])),
    )
    .unwrap();
    let kit = read(&mut d, &mut rig, json!({"kind":"strip","track":"Kit"}));
    assert!(
        perform(
            &mut d,
            &mut rig,
            &request(json!([
                {"do":"add_notes","region":"r1","drums":{"low conga":"x"}}
            ]))
        )
        .is_err()
    );
    let part = read(&mut d, &mut rig, json!({"kind":"region","region":"r1"}));
    for (i, (_, name)) in moss_project_session::PADS.into_iter().enumerate() {
        let name = name.to_lowercase();
        assert_eq!(part["events"][i][4], name);
        assert_eq!(part["events"][i][2], kit["pads"][&name]);
    }
}

#[test]
fn audio_lists_unused_recordings_and_adds_them_without_covering_a_region() {
    let mut rig = Rig::new("Test");
    let mut d = ActionRunner::new("Band");
    let clip = import_clicks(&mut rig);
    rig.edit(|e| e.delete_clips(&[clip])).unwrap();
    rig.open();
    let unused = json!({"kind":"audio","unused":true});
    let list = read(&mut d, &mut rig, unused.clone());
    let row = &list["items"][0];
    assert_eq!(row["person"], "Test");
    assert!(row["unix_ms"].is_u64());
    assert_eq!(row["name"], "Clicks.wav");
    assert_eq!(row["state"], "ready");
    assert_eq!(row["seconds"], 4.);
    assert_eq!(row["uses"], 0);
    let add = request(json!([{
        "do":"add_audio","recording":row["recording"],"track":"Clicks","at":"2"
    }]));
    let first = perform(&mut d, &mut rig, &add).unwrap();
    let done = &first["done"][0];
    assert_eq!(done["new_track"], false);
    assert_eq!(done["start"], "2");
    assert_eq!(done["end"], "4");
    assert_eq!(read(&mut d, &mut rig, unused)["items"], json!([]));
    let used = read(&mut d, &mut rig, json!({"kind":"audio"}));
    let file = &used["items"][0];
    assert_eq!(file["recording"], row["recording"]);
    assert_eq!(file["regions"], json!([done["region"]]));
    assert_eq!(file["tracks"], json!([done["track"]]));
    let second = perform(&mut d, &mut rig, &add).unwrap();
    assert_eq!(second["done"][0]["new_track"], true);
    assert_ne!(second["done"][0]["track"], done["track"]);
    d.undo(&mut rig, second["step"].as_u64().unwrap()).unwrap();
    assert_eq!(rig.project().clips().len(), 1);
    assert_eq!(rig.project().tracks_in_order().len(), 1);
    // Another alternative still plays it.
    let clip = rig.project().clips().next().unwrap().id;
    rig.new_alternative("Slow").unwrap();
    rig.edit(|e| e.delete_clips(&[clip])).unwrap();
    let unused = json!({"kind":"audio","unused":true});
    assert_eq!(read(&mut d, &mut rig, unused)["items"], json!([]));
    let file = read(&mut d, &mut rig, json!({"kind":"audio"}))["items"][0].take();
    assert_eq!(file["uses"], 0);
    assert_eq!(file["used_in"], json!(["Main"]));
}

#[test]
fn the_hits_of_a_recording_that_was_just_added_are_waited_for() {
    let mut rig = Rig::new("Test");
    let mut d = ActionRunner::new("Band");
    let clip = import_clicks(&mut rig);
    rig.edit(|e| e.delete_clips(&[clip])).unwrap();
    rig.open();
    let list = read(&mut d, &mut rig, json!({"kind":"audio"}));
    let add = json!({"do":"add_audio","recording":list["items"][0]["recording"],"at":"1"});
    let done = perform(&mut d, &mut rig, &request(json!([add]))).unwrap();
    let measure = json!({"do":"measure","region":done["done"][0]["region"],"each":"hit"});
    // No tick since then, so nothing has begun to read the file.
    let job = perform(&mut d, &mut rig, &request(json!([measure]))).unwrap();
    let result = finish(&mut d, &mut rig, job["job"].as_u64().unwrap());
    assert!(!result["result"]["rows"].as_array().unwrap().is_empty());
}

#[test]
fn a_waiting_request_refuses_a_number_that_means_another_note_by_now() {
    use moss_actions::Waiting;
    use moss_project_model::{FileHash, Zone};
    let mut rig = Rig::new("Anna");
    let mut d = ActionRunner::new("Band");
    perform(
        &mut d,
        &mut rig,
        &request(json!([
            {"do":"add_track","kind":"instrument","instrument":"Sampler","name":"Keys"},
            {"do":"add_region","track":"Keys","at":"1","length":"1 bar",
             "notes":[["1.2","1/8","C3",80],["1.3","1/8","E3",80]]}
        ])),
    )
    .unwrap();
    let path = rig.folder().join("Bell.wav");
    moss_media_files::write_wav(&path, &[0.; 48_000], 48_000., 1, Format::Pcm24).unwrap();
    let store = moss_media_files::Store::open(rig.song().join("files")).unwrap();
    let file = FileHash(store.put_file(&path).unwrap().0);
    let keys = rig.project().tracks_in_order()[0].id;
    let slot = rig.project().instrument(keys).unwrap().id;
    rig.edit(|e| {
        let zone = e.add_zone(slot, Zone::new(file, 48_000))?;
        e.remove_zone(zone)
    })
    .unwrap();
    rig.open();
    // No region or zone tells the length of this file, and nobody has read it.
    let audio = read(&mut d, &mut rig, json!({"kind":"audio"}));
    let bell = audio["items"][0]["recording"].clone();
    let region = json!({"kind":"region","region":"r1"});
    let keys = |answer: &Value| -> Vec<Value> {
        let rows = answer["events"].as_array().unwrap();
        rows.iter().map(|row| row[2].clone()).collect()
    };
    assert_eq!(keys(&read(&mut d, &mut rig, region.clone())), ["C3", "E3"]);

    let change = |n: usize| {
        request(json!([
            {"do":"change_notes","regions":"r1","choose":{"numbers":[n]},"pitch":"G3"},
            {"do":"add_audio","recording":bell,"at":"1"}
        ]))
    };
    let requests = [change(1), change(2)];
    let mut waiting = [Waiting::default(), Waiting::default()];
    let mut again = |d: &mut ActionRunner, rig: &mut Rig, i: usize| {
        d.perform_waiting(rig, &Pointing::default(), &requests[i], &mut waiting[i])
    };
    for i in [0, 1] {
        let answer = again(&mut d, &mut rig, i).unwrap();
        assert!(matches!(answer, Outcome::NotYet(_)));
    }
    // The same list again changes nothing.
    read(&mut d, &mut rig, region.clone());
    let answer = again(&mut d, &mut rig, 0).unwrap();
    assert!(matches!(answer, Outcome::NotYet(_)));

    // Now the first note is another one, and the second is the one that was the first.
    let insert = json!({"do":"add_notes","region":"r1","notes":[["1","1/8","D3",80]]});
    perform(&mut d, &mut rig, &request(json!([insert]))).unwrap();
    assert_eq!(
        keys(&read(&mut d, &mut rig, region.clone())),
        ["D3", "C3", "E3"]
    );
    let before = rig.editor().document().clone();
    for i in [0, 1] {
        let error = again(&mut d, &mut rig, i).unwrap_err().text;
        let n = i + 1;
        assert_eq!(
            error,
            format!(
                "action 1: change_notes: The numbers of r1 have changed while this request waited, \
                 so note {n} is not certain. Read r1 again."
            )
        );
        assert_eq!(rig.editor().document(), &before);
    }
    // Whoever asks from now on means the new ones.
    let louder = json!({"do":"change_notes","regions":"r1","choose":{"numbers":[1]},"pitch":"A3"});
    perform(&mut d, &mut rig, &request(json!([louder]))).unwrap();
    assert_eq!(keys(&read(&mut d, &mut rig, region)), ["A3", "C3", "E3"]);
}

#[test]
fn audio_reads_the_whole_sample_after_its_trimmed_zone_is_gone() {
    let mut rig = Rig::new("Test");
    let mut d = ActionRunner::new("Band");
    let path = rig.folder().join("Bell.wav");
    moss_media_files::write_wav(&path, &[0.; 48_000], 48_000., 1, Format::Pcm24).unwrap();
    let sampler = json!({"do":"add_track","kind":"instrument","instrument":"Sampler","name":"Kit"});
    perform(&mut d, &mut rig, &request(json!([sampler]))).unwrap();
    let job = perform(
        &mut d,
        &mut rig,
        &request(json!([{"do":"add_zone","slot":"s1","path":path}])),
    )
    .unwrap();
    finish(&mut d, &mut rig, job["job"].as_u64().unwrap());
    let trim = json!({"do":"set_zone","zone":"z1","end_seconds":0.25});
    perform(&mut d, &mut rig, &request(json!([trim]))).unwrap();
    let audio = json!({"kind":"audio"});
    let list = read(&mut d, &mut rig, audio.clone());
    let row = &list["items"][0];
    assert_eq!(row["zones"], json!(["z1"]));
    assert_eq!(row["uses"], 1);
    assert_eq!(row["seconds"], 1.);
    let remove = json!({"do":"remove_zone","zone":"z1"});
    perform(&mut d, &mut rig, &request(json!([remove]))).unwrap();
    rig.open();
    let unread = read(&mut d, &mut rig, audio.clone());
    assert_eq!(unread["items"][0]["uses"], 0);
    assert!(unread["items"][0]["seconds"].is_null());
    let add = request(json!([{"do":"add_audio","recording":row["recording"],"at":"1"}]));
    let before = rig.editor().document().clone();
    let wait = d.perform(&mut rig, &Pointing::default(), &add).unwrap();
    assert!(matches!(wait, Outcome::NotYet(_)));
    assert_eq!(rig.editor().document(), &before);
    rig.show_files(&[]);
    let done = perform(&mut d, &mut rig, &add).unwrap();
    assert_eq!(done["done"][0]["end"], "1.3");
    let after = read(&mut d, &mut rig, audio);
    let file = &after["items"][0];
    assert_eq!(file["seconds"], 1.);
    assert!(file["format"].is_string());
    assert_eq!(file["sample_rate"], 48_000.);
    assert_eq!(file["bits"], 24);
    assert_eq!(file["channels"], 1);
    assert!(file["bytes"].as_u64().unwrap() > 0);
}

#[test]
fn audio_with_others_is_requested_when_a_region_needs_it() {
    use moss_project_model::{FileHash, NewRecording, TrackKind};
    use moss_project_session::FileState;

    let (mut host, mut guest) = together();
    let file = FileHash([73; 32]);
    let recording = NewRecording {
        file,
        frames: 48_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    host.edit(|e| {
        e.group("Record", |e| {
            let track = e.add_track(TrackKind::Audio, "Voice", None)?;
            let id = e.add_recording(track, recording, 0, 0, "Solo")?;
            e.delete_clips(&[id])
        })
    })
    .unwrap();
    agree(&mut host, &mut guest);
    let mut d = ActionRunner::new("Band");
    let audio = json!({"kind":"audio"});
    let list = read(&mut d, &mut guest, audio.clone());
    let row = &list["items"][0];
    assert_eq!(row["state"], "with others");
    assert_eq!(row["uses"], 0);
    assert!(guest.is_with_others(file));
    let add = json!({"do":"add_audio","recording":row["recording"],"at":"1"});
    perform(&mut d, &mut guest, &request(json!([add]))).unwrap();
    guest.until("waiting for the recording", |s| {
        matches!(s.file_state(file), FileState::Downloading(_))
    });
    let fetching = read(&mut d, &mut guest, audio);
    assert_eq!(fetching["items"][0]["state"], "downloading");
    assert_eq!(fetching["items"][0]["percent"], 0);
}

/// The file is still with the other person, so only the song knows its length.
#[test]
fn add_audio_leaves_out_the_count_in() {
    use moss_project_model::{FileHash, NewTake, NewTakes, TICKS_PER_WHOLE as BAR, TrackKind};

    let (mut host, mut guest) = together();
    let new = NewTakes {
        file: FileHash([73; 32]),
        frames: 3 * 96_000,
        bpm: host.project().bpm(),
        takes: vec![NewTake {
            start: BAR,
            end: 3 * BAR,
            frame: 96_000.,
        }],
    };
    host.edit(|e| {
        e.group("Record", |e| {
            let track = e.add_track(TrackKind::Audio, "Voice", None)?;
            let clips = e.record_takes(track, &new, "Voice")?;
            e.delete_clips(&clips)
        })
    })
    .unwrap();
    agree(&mut host, &mut guest);
    let mut d = ActionRunner::new("Band");
    let list = read(&mut d, &mut guest, json!({"kind":"audio"}));
    let recording = &list["items"][0]["recording"];
    let add = json!({"do":"add_audio","recording":recording,"at":"5"});
    let done = perform(&mut d, &mut guest, &request(json!([add]))).unwrap();
    let added = &done["done"][0];
    assert_eq!((&added["start"], &added["end"]), (&json!("5"), &json!("7")));
    // It can be uncovered.
    let trim = json!({"do":"trim_region","region":added["region"],"from":"4"});
    let done = perform(&mut d, &mut guest, &request(json!([trim]))).unwrap();
    let trimmed = &done["done"][0];
    assert_eq!(
        (&trimmed["from"], &trimmed["to"]),
        (&json!("4"), &json!("7"))
    );
}

#[test]
fn audio_that_nobody_has_or_during_a_recording_is_not_added() {
    use moss_project_model::{FileHash, NewRecording, TrackKind};

    let mut rig = Rig::new("Test");
    let recording = NewRecording {
        file: FileHash([73; 32]),
        frames: 48_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    rig.edit(|e| {
        let track = e.add_track(TrackKind::Audio, "Voice", None)?;
        e.add_recording(track, recording, 0, 0, "Solo")
    })
    .unwrap();
    let mut d = ActionRunner::new("Band");
    let list = read(&mut d, &mut rig, json!({"kind":"audio"}));
    let row = &list["items"][0];
    assert_eq!(row["state"], "missing");
    let add = request(json!([{"do":"add_audio","recording":row["recording"],"at":"9"}]));
    let (keys, _) = rig.add_instrument("Keys");
    rig.arm_track(keys, true);
    let before = rig.editor().document().clone();
    let error = perform(&mut d, &mut rig, &add).unwrap_err();
    assert!(error.text.contains("Nobody"), "{error}");
    rig.record().unwrap();
    let result = perform(&mut d, &mut rig, &add);
    rig.cancel_recording();
    let error = result.unwrap_err();
    assert!(error.text.contains("Stop recording"), "{error}");
    assert_eq!(rig.editor().document(), &before);
}

#[test]
fn an_unknown_recording_or_track_leaves_the_song_alone() {
    let mut rig = Rig::new("Test");
    let mut d = ActionRunner::new("Band");
    let before = rig.editor().document().clone();
    for (bad, word) in [
        (
            json!({"do":"add_audio","recording":"unknown","at":"1"}),
            "read audio",
        ),
        (
            json!({"do":"add_audio","recording":"unknown","at":"1","track":"Lost"}),
            "Lost",
        ),
    ] {
        let error = perform(&mut d, &mut rig, &request(json!([bad]))).unwrap_err();
        assert!(error.text.contains(word), "{error}");
    }
    assert_eq!(rig.editor().document(), &before);
    let bad = json!({"kind":"tempo","unused":true});
    assert!(d.read(&mut rig, &Pointing::default(), bad).is_err());
}

#[test]
fn sampler_file_job_belongs_to_its_agent_and_trims_in_seconds() {
    let (mut d, mut rig) = examples();
    let personal = rig.edit(|e| e.add_group("Personal", 0, &[])).unwrap();
    let path = rig.folder().join("Clicks.wav");
    let job = perform(
        &mut d,
        &mut rig,
        &request(json!([{"do":"add_zone","slot":"s5","path":path}])),
    )
    .unwrap();
    let done = finish(&mut d, &mut rig, job["job"].as_u64().unwrap());
    let step = done["result"]["step"].as_u64().unwrap();
    assert_eq!(done["result"]["zone"], "z2");
    assert_eq!(
        rig.history().pop().unwrap().author.agent.unwrap().name,
        "Band"
    );
    personal_undo(&mut rig, personal);
    let zones = json!({"kind":"zones","slot":"s5"});
    assert_eq!(
        read(&mut d, &mut rig, zones.clone())["items"][0]["file"],
        "Clicks.wav"
    );
    let trim=perform(&mut d,&mut rig,&request(json!([{"do":"set_zone","zone":"z2","start_seconds":0.25,"end_seconds":2.5,"loop_seconds":[0.5,1.5],"crossfade_seconds":0.125,"reverse":true,"pan":-50,"cents":32}]))).unwrap();
    let after = read(&mut d, &mut rig, zones.clone());
    let z = after["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["id"] == "z2")
        .unwrap();
    assert_eq!(z["file"], "Clicks.wav");
    assert_eq!(z["loop_seconds"], json!([0.5, 1.5]));
    assert_eq!(z["crossfade_seconds"], 0.125);
    assert_eq!(z["reverse"], true);
    assert_eq!(z["pan"], -50.);
    assert!(
        perform(
            &mut d,
            &mut rig,
            &request(json!([
                {"do":"set_zone","zone":"z2","loop_seconds":null},
                {"do":"set_zone","zone":"z2","end_seconds":9}
            ]))
        )
        .is_err()
    );
    assert_eq!(read(&mut d, &mut rig, zones.clone()), after);
    d.undo(&mut rig, trim["step"].as_u64().unwrap()).unwrap();
    d.undo(&mut rig, step).unwrap();
    assert_eq!(
        read(&mut d, &mut rig, zones)["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn detector_disconnect_and_instrument_pairs_are_readable() {
    let (mut d, mut rig) = examples();
    perform(
        &mut d,
        &mut rig,
        &request(json!([
            {"do":"set_strip","track":"Organ","output":"No Output"},
            {"do":"set_effect","slot":"s1","side_chain":"Organ"},
            {"do":"add_output_bus","track":"Organ","all":true}
        ])),
    )
    .unwrap();
    let organ = read(&mut d, &mut rig, json!({"kind":"strip","track":"Organ"}));
    assert_eq!(organ["output"], "No Output");
    let pairs = &organ["output_pairs"];
    assert_eq!(pairs[2]["name"], "Close");
    assert!(pairs[2]["track"].is_string());
    let strip = json!({"kind":"strip","track":"Bass"});
    assert_eq!(
        read(&mut d, &mut rig, strip.clone())["plug_ins"][0]["side_chain"],
        organ["id"]
    );
    assert!(
        perform(
            &mut d,
            &mut rig,
            &request(json!([
                {"do":"set_effect","slot":"s1","side_chain":null},
                {"do":"set_effect","slot":"s1","side_chain":"Bass"}
            ]))
        )
        .is_err()
    );
    assert_eq!(
        read(&mut d, &mut rig, strip.clone())["plug_ins"][0]["side_chain"],
        organ["id"]
    );
    perform(
        &mut d,
        &mut rig,
        &request(json!([
            {"do":"set_effect","slot":"s1","side_chain":null},
            {"do":"remove_output_bus","track":"Organ","pair":3}
        ])),
    )
    .unwrap();
    assert!(read(&mut d, &mut rig, strip)["plug_ins"][0]["side_chain"].is_null());
    assert!(
        read(&mut d, &mut rig, json!({"kind":"strip","track":"Organ"}))["output_pairs"][2]["track"]
            .is_null()
    );
}

#[test]
fn pitch_changes_are_readable_and_become_midi_on_an_existing_track() {
    let (mut d, mut rig) = examples();
    let pitches = json!({"kind":"pitches","region":"r5"});
    let initial = read(&mut d, &mut rig, pitches.clone());
    assert_eq!(initial["items"].as_array().unwrap().len(), 2);
    assert!(initial["items"][0]["level_db"].is_number());
    assert!(initial["items"][0]["at"].is_string());
    let changes=perform(&mut d,&mut rig,&request(json!([
        {"do":"set_pitch","region":"r5","numbers":[1],"pitch":"D3","drift_in":8,"drift_out":-10,"formant":22,"vibrato":80,"gain_db":-2.5},
        {"do":"move_pitch_notes","region":"r5","numbers":[1],"length":"1 beat"},
        {"do":"notes_from_audio","region":"r5","numbers":[1],"track":"Bass"},
        {"do":"set_region","regions":"r5","transpose":3,"fine_tune":12}
    ]))).unwrap();
    let notes = read(&mut d, &mut rig, pitches.clone());
    let n = &notes["items"][0];
    assert_eq!(n["pitch"], "D3");
    assert_eq!(n["cents"], 0);
    assert_eq!(n["drift_in"], 8);
    assert_eq!(n["drift_out"], -10);
    assert_eq!(n["vibrato"], 80);
    assert_eq!(n["gain_db"], -2.5);
    assert_eq!(n["formant"], 22);
    assert_ne!(n["length"], initial["items"][0]["length"]);
    let details = read(&mut d, &mut rig, json!({"kind":"details","region":"r5"}));
    assert_eq!(details["transpose"], 3);
    assert_eq!(details["fine_tune"], 12);
    let midi = read(
        &mut d,
        &mut rig,
        json!({"kind":"region","region":changes["done"][2]["region"]}),
    );
    assert_eq!(midi["events"][0][2], "D3");
    assert_eq!(midi["details"]["track"], "t1");
    d.undo(&mut rig, changes["step"].as_u64().unwrap()).unwrap();
    assert_eq!(read(&mut d, &mut rig, pitches), initial);
}

#[test]
fn quantize_matches_the_window_off_the_bar_line() {
    let mut rig = Rig::new("Anna");
    let mut d = ActionRunner::new("Band");
    for track in ["Keys", "Bass"] {
        perform(&mut d,&mut rig,&request(json!([
            {"do":"add_track","kind":"instrument","name":track},
            {"do":"add_region","track":track,"at":"2.2.1.13","length":"1 bar",
            "notes":[["2.2.2.33","1/16","D3",60],["2.3.1.91","1/8","A3",90],["2.4.3.81","1/8","G3",110]]}
        ]))).unwrap();
    }
    let c = rig
        .project()
        .clips()
        .find(|c| rig.project().track(c.track).unwrap().name == "Keys")
        .unwrap();
    let source = c.source;
    let ids = rig
        .project()
        .notes(source)
        .iter()
        .map(|n| n.id)
        .collect::<Vec<_>>();
    rig.edit(|e| {
        e.quantize_notes_with(
            source,
            &ids,
            BEAT / 4,
            moss_project_model::QuantizeOptions {
                swing: 0.63,
                strength: 0.41,
                range: 80 * moss_project_model::TICKS_PER_SHOWN_TICK,
            },
        )
    })
    .unwrap();
    let result = perform(
        &mut d,
        &mut rig,
        &request(json!([
            {"do":"quantize","regions":"r2","grid":"1/16","swing":63,"strength":41,"range":80}
        ])),
    )
    .unwrap();
    assert!(result["done"][0]["notes_moved"].as_u64().unwrap() > 0);
    assert_eq!(
        d.read_region(&rig, "r1", 0).unwrap()["events"],
        d.read_region(&rig, "r2", 0).unwrap()["events"]
    );
}

#[test]
fn locked_microphones_follow_one_analysis() {
    let (mut rig, mut ben) = together();
    let c = import_clicks(&mut rig);
    let file = rig
        .project()
        .recording(rig.project().clip(c).unwrap().source)
        .unwrap()
        .file;
    let ids = rig
        .edit(|e| {
            e.group("Record", |e| {
                let mut ids = vec![];
                for name in ["Left", "Right", "Third"] {
                    let t = e.add_track(moss_project_model::TrackKind::Audio, name, None)?;
                    ids.push(e.add_recording(
                        t,
                        moss_project_model::NewRecording {
                            file,
                            frames: 192000,
                            beat_zero: 0,
                            bpm: None,
                            follow_tempo: false,
                        },
                        0,
                        0,
                        name,
                    )?);
                }
                Ok(ids)
            })
        })
        .unwrap();
    let mut d = ActionRunner::new("Band");
    rig.set_groups_active(false);
    let project = d.look(&rig, &Pointing::default());
    let part = |name: &str| {
        project["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap()["regions"][0]["id"]
            .clone()
    };
    let result=perform(&mut d,&mut rig,&request(json!([
        {"do":"add_group","name":"Pair","tracks":["Left","Right"],"settings":{"quantize_locked":true}},
        {"do":"add_group","name":"Second pair","tracks":["Right","Third"],"settings":{"quantize_locked":true}},
        {"do":"quantize","regions":[part("Left"),part("Third")],"grid":"1/8","swing":63,"strength":80}
    ]))).unwrap();
    agree(&mut rig, &mut ben);
    assert_eq!(result["done"][2]["moved_with"], json!([part("Right")]));
    let points = |id| {
        rig.project()
            .flex(rig.project().clip(id).unwrap().source)
            .points()
            .to_vec()
    };
    assert!(!points(ids[0]).is_empty());
    assert_eq!(points(ids[0]), points(ids[1]));
    assert_eq!(points(ids[0]), points(ids[2]));
}

#[test]
fn midi_inserts_use_the_same_names_for_curves_chords_and_notes() {
    let mut rig = Rig::new("Anna");
    let mut d = ActionRunner::new("Band");
    perform(&mut d,&mut rig,&request(json!([
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Keys","preset":"Warm Pulse Pad"},
        {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1","1 beat","A2",100]]},
        {"do":"add_effect","track":"Keys","effect":"Arpeggiator","preset":"Shuffle","as":"arp"},
        {"do":"add_effect","track":"Keys","effect":"Chord","as":"voices"},
        {"do":"move_effect","slot":"voices","position":1},
        {"do":"set_midi_chord","slot":"voices","key":"A2","notes":["A2","C3","E3"]},
        {"do":"set_effect","slot":"arp","knobs":{"Swing":"62%","Rate":"1/16"},"bypass":true},
        {"do":"write_automation","target":{"slot":"arp","knob":"Length"},"from":"1","to":"2","line":["40%","75%"]}
    ]))).unwrap();
    let keys = json!({"kind":"strip","track":"Keys"});
    let strip = read(&mut d, &mut rig, keys.clone());
    let chord = &strip["midi_effects"][0]["id"];
    let arp = &strip["midi_effects"][1]["id"];
    let voices = read(&mut d, &mut rig, json!({"kind":"knobs","slot":chord}));
    assert_eq!(voices["chords"]["A2"], json!(["A2", "C3", "E3"]));
    let defaults = read(&mut d, &mut rig, json!({"kind":"knobs","slot":"Chord"}));
    for answer in [voices, defaults] {
        assert_eq!(answer["voice_off"], "25 st turns a voice off.");
    }
    let presets = read(&mut d, &mut rig, json!({"kind":"presets","slot":arp}));
    let mut presets = presets["items"].as_array().unwrap().iter();
    assert!(presets.any(|preset| preset["name"] == "Shuffle"));
    let knobs = read(&mut d, &mut rig, json!({"kind":"knobs","slot":arp}));
    let knob = |name: &str| {
        knobs["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|k| k["name"] == name)
            .unwrap()
    };
    assert_eq!(knob("Swing")["fixed"], 62.);
    assert_eq!(knob("Rate")["text"], "1/16");
    assert_eq!(knob("Octaves")["fixed"], 2.);
    let curve = read(
        &mut d,
        &mut rig,
        json!({"kind":"automation","track":"Keys"}),
    );
    assert_eq!(curve["items"][0]["target"]["knob"], "Length");
    assert_eq!(curve["items"][0]["value"], 40.);
    perform(
        &mut d,
        &mut rig,
        &request(json!([{"do":"apply_midi_effects","regions":"r1"}])),
    )
    .unwrap();
    let midi = d.read_region(&rig, "r1", 0).unwrap();
    let mut notes = midi["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row[2].as_str().unwrap())
        .collect::<Vec<_>>();
    notes.sort_unstable();
    assert_eq!(notes, ["A2", "C3", "E3"]);
    let strip = read(&mut d, &mut rig, keys);
    assert!(
        strip["midi_effects"]
            .as_array()
            .unwrap()
            .iter()
            .all(|fx| fx["bypassed"] == true)
    );
}

#[test]
fn stale_sample_destination_and_cancel_do_not_make_another_track() {
    let (mut d, mut rig) = examples();
    let load =
        request(json!([{"do":"add_zone","slot":"s5","path":rig.folder().join("Clicks.wav")}]));
    let start = |d: &mut ActionRunner, rig: &mut Rig| {
        perform(d, rig, &load).unwrap()["job"].as_u64().unwrap()
    };
    let job = start(&mut d, &mut rig);
    assert!(d.cancel(&mut rig, job));
    assert!(finish(&mut d, &mut rig, job)["error"].is_string());
    let job = start(&mut d, &mut rig);
    perform(
        &mut d,
        &mut rig,
        &request(json!([{"do":"remove_effect","slot":"s5"}])),
    )
    .unwrap();
    let before = rig.editor().document().clone();
    assert!(finish(&mut d, &mut rig, job)["error"].is_string());
    assert_eq!(rig.editor().document(), &before);
}

#[test]
fn every_builtin_knob_and_choice_is_addressable_by_its_display_name() {
    let mut rig = Rig::new("Anna");
    let mut desk = ActionRunner::new("Arranger");
    perform(
        &mut desk,
        &mut rig,
        &request(json!([
            {"do":"add_track","kind":"instrument","name":"Keys"}
        ])),
    )
    .unwrap();
    for name in moss_project_session::Instrument::known()
        .iter()
        .map(|i| i.name())
        .chain(
            moss_project_model::MidiEffect::ALL
                .into_iter()
                .map(|fx| fx.name()),
        )
        .chain(moss_effects::Effect::ALL.iter().map(|fx| fx.name()))
    {
        let result = perform(
            &mut desk,
            &mut rig,
            &request(json!([
                {"do":"add_effect","track":"Keys","effect":name}
            ])),
        )
        .unwrap();
        let slot = &result["done"][0]["slot"];
        let query = json!({"kind":"knobs","slot":slot});
        let initial = read(&mut desk, &mut rig, query.clone());
        let mut values = serde_json::Map::new();
        for knob in initial["items"].as_array().unwrap() {
            let key = knob["name"].as_str().unwrap();
            if knob["unit"] == "choice" {
                for (i, label) in knob["choices"].as_array().unwrap().iter().enumerate() {
                    let edit = json!({"do":"set_effect","slot":slot,"knobs":{key:label}});
                    let answer = perform(&mut desk, &mut rig, &request(json!([edit]))).unwrap();
                    let set = &answer["done"][0]["knobs"][slot.as_str().unwrap()][key];
                    assert_eq!(set["text"], *label, "{name} {key}");
                    let fixed = &set["fixed"];
                    assert!(*fixed == i as f64 || fixed == label, "{name} {key}");
                }
            }
            let v = knob["choices"]
                .as_array()
                .and_then(|v| v.last())
                .unwrap_or(&knob["range"][1]);
            assert!(
                values.insert(key.into(), v.clone()).is_none(),
                "{name} repeats {key}"
            );
        }
        assert!(!values.is_empty());
        perform(
            &mut desk,
            &mut rig,
            &request(json!([
                {"do":"set_effect","slot":slot,"knobs":values}
            ])),
        )
        .unwrap();
        let updated = read(&mut desk, &mut rig, query);
        for knob in updated["items"].as_array().unwrap() {
            let last = knob["choices"].as_array().and_then(|v| v.last());
            let is_last = Some(&knob["text"]) == last;
            let is_most = knob["fixed"].as_f64() == knob["range"][1].as_f64();
            assert!(is_last || is_most, "{name} {knob}");
        }
    }
}

#[test]
fn one_take_in_two_regions_moves_once() {
    let (mut rig, mut ben) = together();
    let clicks = import_clicks(&mut rig);
    let file = rig
        .project()
        .recording(rig.project().clip(clicks).unwrap().source)
        .unwrap()
        .file;
    let late = BEAT * 8 / 100;
    let a = rig
        .edit(|e| {
            let track = e.add_track(moss_project_model::TrackKind::Audio, "Takes", None)?;
            let pass = |frame| moss_project_model::NewTake {
                start: 16 * BEAT,
                end: 20 * BEAT,
                frame,
            };
            let a = e.record_takes(
                track,
                &moss_project_model::NewTakes {
                    file,
                    frames: 192_000,
                    bpm: Default::default(),
                    takes: vec![pass(0.), pass(96_000.)],
                },
                "Voice",
            )?[0];
            let to = |start| moss_project_model::ClipTarget {
                clip: a,
                track,
                start,
            };
            e.move_clips(&[to(16 * BEAT + late)])?;
            e.copy_clips(&[to(32 * BEAT + late)], false)?;
            Ok(a)
        })
        .unwrap();
    let mut desk = ActionRunner::new("Band");
    let answer = perform(
        &mut desk,
        &mut rig,
        &request(json!([
            {"do":"quantize","regions":{"track":"Takes"},"grid":"1/8","strength":50}
        ])),
    )
    .unwrap();
    agree(&mut rig, &mut ben);
    let project = ben.project();
    let clip = project.clip(a).unwrap();
    let onsets = project.onsets(clip, &[]);
    assert_eq!(answer["done"][0]["hits_moved"], 7);
    for hit in onsets.iter().skip(1).take(7) {
        let half = BEAT as f64 / 2.;
        let off = hit.at - (hit.at / half).round() * half;
        assert!(
            (19.0..=21.0).contains(&(off / BEAT as f64 * 500.)),
            "{hit:?}"
        );
    }
}

#[test]
fn slicing_refuses_to_mute_a_region_ben_just_edited() {
    use moss_project_model::{FlexMode, FlexPoint, PitchNote};
    for pitch in [false, true] {
        let (mut anna, mut ben) = together();
        let id = import_clicks(&mut anna);
        let track = anna.project().clip(id).unwrap().track;
        anna.edit(|e| {
            e.set_track_flex(
                track,
                Some(if pitch {
                    FlexMode::Pitch
                } else {
                    FlexMode::Slicing
                }),
            )?;
            if !pitch {
                e.flex(
                    id,
                    &[FlexPoint {
                        frame: 24_000,
                        heard_at: 24_000,
                    }],
                    "Marker",
                )?;
            }
            Ok(())
        })
        .unwrap();
        agree(&mut anna, &mut ben);
        let mut desk = ActionRunner::new("Band");
        desk.look(&anna, &Pointing::default());
        let result = perform(
            &mut desk,
            &mut anna,
            &request(json!([
                {"do":"slice_region","region":"r1","at":"flex"}
            ])),
        )
        .unwrap();
        ben.edit(|e| {
            if pitch {
                e.shift_pitch(id, &[PitchNote::new(12_000, 60_000, 6_000)], 300)
            } else {
                e.flex(
                    id,
                    &[FlexPoint {
                        frame: 24_000,
                        heard_at: 36_000,
                    }],
                    "Move Marker",
                )
            }
        })
        .unwrap();
        ben.until("Ben's edit reached the server", |s| s.sharing().unsent == 0);
        agree(&mut anna, &mut ben);
        let job = finish(&mut desk, &mut anna, result["job"].as_u64().unwrap());
        assert!(
            job["error"]
                .as_str()
                .is_some_and(|e| e.contains("Convert the region again")),
            "{job}"
        );
        assert!(!anna.project().clip(id).unwrap().muted);
        assert_eq!(anna.project().tracks_in_order().len(), 1);
    }
}

#[test]
fn linked_sends_go_along() {
    let (mut rig, mut ben) = together();
    let mut desk = ActionRunner::new("Band");
    let setup = request(json!([
        {"do":"add_track","kind":"audio","name":"Kick"},
        {"do":"add_track","kind":"audio","name":"Snare"},
        {"do":"add_track","kind":"bus","name":"Room"},
        {"do":"add_track","kind":"bus","name":"Hall"},
        {"do":"add_send","track":"Kick","to":"Room","level_db":-12},
        {"do":"add_send","track":"Snare","to":"Room","level_db":-9},
        {"do":"add_group","name":"Kit","tracks":["Kick","Snare"],"settings":{"send_1":true,"send_2":true}}
    ]));
    let done = perform(&mut desk, &mut rig, &setup).unwrap();
    let kick = done["done"][4]["send"].clone();
    let partner = &done["done"][1]["track"];
    rig.set_groups_active(false);
    let answer = perform(
        &mut desk,
        &mut rig,
        &request(json!([
            {"do":"set_send","send":kick,"level_db":-6,"tap":"pre_fader","to":"Hall","bypass":true},
            {"do":"add_send","track":"Kick","to":"Room","level_db":-11},
            {"do":"set_send","send":kick,"alone":true,"level_db":-4}
        ])),
    )
    .unwrap();
    agree(&mut rig, &mut ben);
    let tracks = ben.project().tracks_in_order();
    let (a, b) = (tracks[0].id, tracks[1].id);
    let sends = ben.project().sends(b);
    assert_eq!(sends[0].level_db, -3.);
    assert_eq!(sends[0].tap, moss_project_model::Tap::PreFader);
    assert!(sends[0].bypassed);
    assert_eq!(ben.project().track(sends[0].to).unwrap().name, "Hall");
    assert_eq!(sends[1].level_db, -11.);
    assert_eq!(ben.project().sends(a)[0].level_db, -4.);
    for i in [0, 1] {
        assert_eq!(answer["done"][i]["moved_with"], json!([partner]));
    }
    assert_eq!(answer["done"][2]["moved_with"], json!([]));
    let remove = perform(
        &mut desk,
        &mut rig,
        &request(json!([
            {"do":"remove_send","send":kick}
        ])),
    )
    .unwrap();
    agree(&mut rig, &mut ben);
    assert_eq!(remove["done"][0]["moved_with"], json!([partner]));
    assert_eq!(ben.project().sends(b).len(), 1);
    desk.undo(&mut rig, remove["step"].as_u64().unwrap())
        .unwrap();
    desk.undo(&mut rig, answer["step"].as_u64().unwrap())
        .unwrap();
    let single = perform(
        &mut desk,
        &mut rig,
        &request(json!([
            {"do":"add_send","track":"Kick","to":"Room","take_along":false,"as":"dry"},
            {"do":"remove_send","send":kick,"take_along":false}
        ])),
    )
    .unwrap();
    for i in [0, 1] {
        assert_eq!(single["done"][i]["moved_with"], json!([]));
    }
    agree(&mut rig, &mut ben);
    assert_eq!(ben.project().sends(b).len(), 1);
    assert_eq!(ben.project().sends(b)[0].level_db, -9.);
    desk.undo(&mut rig, single["step"].as_u64().unwrap())
        .unwrap();
    rig.set_groups_active(true);
    let id = rig.project().sends(a)[0].id;
    rig.move_faders(moss_project_model::Automated::Level(id), -6., true, true)
        .unwrap();
    assert_eq!(rig.project().sends(b)[0].level_db, -3.);
}

fn organ() -> (ActionRunner, Rig, Rig, moss_project_model::SlotId) {
    let (mut anna, mut ben) = together();
    let (_, slot) = anna.add_instrument("Organ");
    anna.until("the organ runs", |s| s.plugin_parameters(slot).is_some());
    agree(&mut anna, &mut ben);
    let mut desk = ActionRunner::new("Band");
    desk.look(&anna, &Pointing::default());
    (desk, anna, ben, slot)
}

fn set_knob(desk: &mut ActionRunner, rig: &mut Rig, value: f64) -> u64 {
    let mut req = request(json!([{"do":"set_parameter","slot":"s1","parameter":7,"value":value}]));
    req.label = format!("Resonance {value}");
    perform(desk, rig, &req).unwrap()["pending_step"]
        .as_u64()
        .unwrap()
}

fn steps(s: &moss_project_session::Session) -> Vec<u64> {
    s.history()
        .into_iter()
        .filter_map(|h| h.author.agent.map(|a| a.task))
        .collect()
}

#[test]
fn a_manual_turn_is_saved_before_the_agent_even_with_a_late_reply_or_close() {
    for (delayed, slow) in [(false, false), (true, false), (true, true)] {
        let (mut desk, mut anna, mut ben, slot) = organ();
        let plugin = anna.plugin();
        anna.open_plugin_window(slot).unwrap();
        anna.until("plug-in window", |_| plugin.is_open());
        let before = anna.history().len();
        plugin.delay_set.set(delayed);
        plugin.slow.set(slow);
        if !delayed {
            plugin.turn_other(100);
        }
        let step = set_knob(&mut desk, &mut anna, 0.8);
        if delayed {
            if !slow {
                anna.tick();
            }
            plugin.turn_other(100);
            plugin.close_window();
            plugin.delay_set.set(false);
        }
        anna.until("the agent's own step", |s| steps(s) == [step]);
        agree(&mut anna, &mut ben);
        assert_eq!(steps(&ben), [step]);
        let edits = anna.history();
        assert_eq!(edits.len(), before + 2);
        assert!(edits[before].author.agent.is_none());
        assert_eq!(edits[before + 1].label, "Resonance 0.8");
        assert_eq!((plugin.other(), plugin.knob()), (100, 204));
        desk.undo(&mut anna, step).unwrap();
        anna.until("Anna's settings restored", |_| plugin.knob() == 0);
        assert_eq!(plugin.other(), 100);
        agree(&mut anna, &mut ben);
        assert!(ben.project().slot(slot).unwrap().state.is_some());
    }
}

#[test]
fn a_manual_turn_is_saved_before_the_agent_redoes_its_own() {
    let (mut desk, mut anna, _ben, slot) = organ();
    let plugin = anna.plugin();
    let step = set_knob(&mut desk, &mut anna, 0.8);
    anna.until("the agent's own step", |s| steps(s) == [step]);
    let undo = desk.undo(&mut anna, step).unwrap()["step"]
        .as_u64()
        .unwrap();
    anna.until("Anna's settings restored", |_| plugin.knob() == 0);
    anna.open_plugin_window(slot).unwrap();
    anna.until("plug-in window", |_| plugin.is_open());
    plugin.turn_other(100);
    // The settings are one value, so a redo would take this turn away.
    let why = desk.undo(&mut anna, undo).unwrap_err();
    assert!(why.text.contains("Wait"), "{why}");
    anna.until("the turn is saved", |s| {
        s.history().last().unwrap().author.agent.is_none()
    });
    let why = desk.undo(&mut anna, undo).unwrap_err();
    assert!(why.text.contains("Anna has changed"), "{why}");
    assert_eq!(plugin.other(), 100);
}

/// The organ has a second knob then, and one that the plug-in refuses.
fn two_knobs(rig: &mut Rig, slot: moss_project_model::SlotId) {
    let plugin = rig.plugin();
    let first = rig.plugin_parameters(slot).unwrap()[0].clone();
    let knob = |id, title: &str| moss_project_session::ParameterInfo {
        id,
        title: title.into(),
        ..first.clone()
    };
    let list = vec![knob(7, "Cutoff"), knob(8, "Resonance"), knob(9, "Drive")];
    plugin.catalog.replace(Some(list));
    plugin.revision.set(plugin.revision.get() + 1);
    rig.until("both knobs", |s| {
        s.plugin_parameters(slot)
            .is_some_and(|list| list.len() == 3)
    });
}

#[test]
fn several_parameters_are_one_request_that_is_undone_together() {
    for slow in [false, true] {
        let (mut desk, mut anna, mut ben, slot) = organ();
        two_knobs(&mut anna, slot);
        let plugin = anna.plugin();
        plugin.slow.set(slow);
        let state = |rig: &Rig| rig.project().slot(slot).unwrap().state;
        anna.until("how it has started", |s| {
            s.project().slot(slot).unwrap().state.is_some()
        });
        let before = state(&anna);
        // A number is an id where no knob is called so.
        let values = json!({"cutoff":0.8,"8":0.2});
        let set = request(json!([{"do":"set_parameter","slot":"s1","parameters":values}]));
        let step = perform(&mut desk, &mut anna, &set).unwrap()["pending_step"]
            .as_u64()
            .unwrap();
        let says = |desk: &mut ActionRunner, rig: &mut Rig| {
            read(desk, rig, json!({"kind":"history"}))["parameter_steps"][0]["finished"].clone()
        };
        assert_eq!(says(&mut desk, &mut anna), false);
        assert!(desk.undo(&mut anna, step).is_err(), "it is not done yet");
        anna.until("both are in the project", |s| {
            !s.parameter_edit_pending(slot, step)
        });
        assert_eq!(says(&mut desk, &mut anna), true);
        assert_eq!((plugin.knob(), plugin.other()), (204, 51));
        assert!(steps(&anna).iter().all(|it| *it == step));
        agree(&mut anna, &mut ben);
        assert_eq!(state(&ben), state(&anna));
        desk.undo(&mut anna, step).unwrap();
        assert_eq!(state(&anna), before);
        anna.until("the knobs are back", |_| {
            (plugin.knob(), plugin.other()) == (0, 0)
        });
    }
}

/// A plug-in on a bus goes on running for everybody.
#[test]
fn knobs_that_wait_end_when_somebody_takes_over() {
    let (mut anna, mut ben) = together();
    let (keys, _) = anna.add_instrument("Organ");
    (anna.edit(|e| e.add_midi_clip(keys, 0, 4 * BEAT, "Verse"))).unwrap();
    let bus = (anna.edit(|e| e.add_track(TrackKind::Bus, "Room", None))).unwrap();
    let slot = anna.insert_plugin(bus, support::effect(), None).unwrap();
    anna.until("the effect runs", |s| s.plugin_parameters(slot).is_some());
    two_knobs(&mut anna, slot);
    anna.until("how it has started", |s| {
        s.project().slot(slot).unwrap().state.is_some()
    });
    agree(&mut anna, &mut ben);
    let mut desk = ActionRunner::new("Band");
    desk.look(&anna, &Pointing::default());

    // The plug-in still turns the first one, and the second one waits.
    let plugin = anna.plugin();
    plugin.delay_set.set(true);
    let values = json!({"Cutoff":0.8,"Resonance":0.2});
    let set = request(json!([{"do":"set_parameter","slot":"s2","parameters":values}]));
    let step = perform(&mut desk, &mut anna, &set).unwrap()["pending_step"]
        .as_u64()
        .unwrap();
    ben.take_over_plugins(&[slot]).unwrap();
    agree(&mut anna, &mut ben);
    plugin.delay_set.set(false);
    for _ in 0..100 {
        anna.tick();
    }
    let is_pending = anna.parameter_edit_pending(slot, step);

    let path = anna.folder().join("Song.wav");
    (anna.bounce(&path, BounceRange::Song, Format::Pcm24)).unwrap();
    let start = Instant::now();
    let mut is_late = false;
    anna.until("it is bounced", |s| {
        is_late = start.elapsed() > Duration::from_secs(5);
        is_late || s.jobs().is_empty()
    });

    let before = plugin.sets.borrow().len();
    anna.take_over_plugins(&[slot]).unwrap();
    for _ in 0..100 {
        anna.tick();
    }
    let turned = plugin.sets.borrow()[before..].to_vec();
    assert_eq!((is_pending, is_late, turned), (false, false, vec![]));
}

/// The plug-in has turned the knob of Anna's agent, and its settings are still on their way.
#[test]
fn a_knob_of_an_agent_does_not_become_an_edit_of_the_person_after_take_over() {
    let (mut anna, mut ben) = together();
    let bus = (anna.edit(|e| e.add_track(TrackKind::Bus, "Room", None))).unwrap();
    let slot = anna.insert_plugin(bus, support::effect(), None).unwrap();
    anna.until("the effect runs", |s| s.plugin_parameters(slot).is_some());
    anna.until("how it has started", |s| {
        s.project().slot(slot).unwrap().state.is_some()
    });
    agree(&mut anna, &mut ben);
    let started = anna.project().slot(slot).unwrap().state;
    let mut desk = ActionRunner::new("Band");
    desk.look(&anna, &Pointing::default());
    let plugin = anna.plugin();
    plugin.keeps_settings.set(true);
    let step = set_knob(&mut desk, &mut anna, 0.8);
    anna.until("the knob is turned", |_| plugin.knob() == 204);
    ben.take_over_plugins(&[slot]).unwrap();
    agree(&mut anna, &mut ben);
    assert!(!anna.parameter_edit_pending(slot, step));
    plugin.keeps_settings.set(false);
    anna.until("it sounds as the project says", |_| plugin.knob() == 0);
    let before = anna.history().len();
    anna.take_over_plugins(&[slot]).unwrap();
    // Longer than a change has to rest until it is saved.
    let start = Instant::now();
    anna.until("a rest", |_| start.elapsed() > Duration::from_millis(2_500));
    assert_eq!(anna.history().len(), before + 1, "only Take Over");
    assert_eq!(anna.project().slot(slot).unwrap().state, started);
    assert_eq!(plugin.knob(), 0);
}

/// Anna turns a knob in Moss, and the plug-in has not answered yet.
#[test]
fn a_hand_on_a_knob_ends_when_somebody_takes_over() {
    for way in ["typed", "held", "held and let go"] {
        let (mut anna, mut ben) = together();
        let (keys, _) = anna.add_instrument("Organ");
        (anna.edit(|e| e.add_midi_clip(keys, 0, 4 * BEAT, "Verse"))).unwrap();
        let bus = (anna.edit(|e| e.add_track(TrackKind::Bus, "Room", None))).unwrap();
        let slot = anna.insert_plugin(bus, support::effect(), None).unwrap();
        anna.until("the effect runs", |s| s.plugin_parameters(slot).is_some());
        agree(&mut anna, &mut ben);
        let plugin = anna.plugin();
        let knob = Automated::Parameter(slot, 7);
        plugin.delay_set.set(true);
        match way {
            "typed" => anna.set_plugin_parameter(slot, 7, 0.8).unwrap(),
            _ => anna.hold(knob, 0.8),
        }
        ben.take_over_plugins(&[slot]).unwrap();
        agree(&mut anna, &mut ben);
        if way == "held and let go" {
            anna.release(knob).unwrap();
        }
        assert!(!anna.is_held(knob), "{way}");
        plugin.delay_set.set(false);

        let path = anna.folder().join("Song.wav");
        (anna.bounce(&path, BounceRange::Song, Format::Pcm24)).unwrap();
        let start = Instant::now();
        anna.until("it is bounced", |s| s.jobs().is_empty());
        assert!(start.elapsed() < Duration::from_secs(10), "{way}");

        // It may have turned the knob after all, but not once more.
        plugin.sets.take();
        anna.take_over_plugins(&[slot]).unwrap();
        for _ in 0..100 {
            anna.tick();
        }
        assert_eq!(plugin.sets.take(), [], "{way}");
        assert!(!anna.is_held(knob), "{way}");
    }
}

#[test]
fn a_parameter_that_does_not_exist_is_answered_with_the_nearest_names() {
    let (mut desk, mut anna, _ben, slot) = organ();
    two_knobs(&mut anna, slot);
    let before = anna.editor().document().clone();
    let mut refused = |action: Value| {
        let why = perform(&mut desk, &mut anna, &request(json!([action]))).unwrap_err();
        why.text
    };
    let set = |values: Value| json!({"do":"set_parameter","slot":"s1","parameters":values});
    let why = refused(set(json!({"Cutof":0.5})));
    assert!(why.contains("Try “Cutoff”"), "{why}");
    assert!(
        why.contains("“Resonance”") && why.contains("“Drive”"),
        "{why}"
    );
    let single = json!({"do":"set_parameter","slot":"s1","parameter":"Resonanse","value":0.5});
    assert!(refused(single).contains("Try “Resonance”"));
    // Nothing is turned if one of them is wrong.
    refused(set(json!({"Cutoff":0.5,"Resonance":1.5})));
    refused(set(json!({"Cutoff":0.5,"7":0.6})));
    refused(set(json!({})));
    refused(json!({"do":"set_parameter","slot":"s1","parameter":7}));
    assert!(*anna.editor().document() == before);
    assert!(anna.plugin().sets.borrow().is_empty());
}

#[test]
fn each_pending_step_appears_and_undo_restores_exactly_one_value() {
    let (mut desk, mut anna, mut ben, _) = organ();
    let plugin = anna.plugin();
    plugin.slow.set(true);
    let pending = [0.2, 0.4, 0.6].map(|v| {
        let step = set_knob(&mut desk, &mut anna, v);
        anna.tick();
        anna.tick();
        step
    });
    anna.until("three confirmations", |s| steps(s).len() >= 3);
    agree(&mut anna, &mut ben);
    assert_eq!(steps(&ben), pending);
    let history = read(&mut desk, &mut anna, json!({"kind":"history"}));
    for (i, step) in pending.iter().rev().enumerate() {
        assert_eq!(
            history["parameter_steps"][i],
            json!({"pending_step":step,"finished":true,"step":step})
        );
    }
    for (step, knob) in [(pending[2], 102), (pending[1], 51)] {
        desk.undo(&mut anna, step).unwrap();
        anna.until("one step back", |_| plugin.knob() == knob);
    }
    agree(&mut anna, &mut ben);
}

#[test]
fn a_late_refusal_answers_the_pending_step() {
    let (mut desk, mut anna, mut ben, _) = organ();
    let plugin = anna.plugin();
    plugin.delay_set.set(true);
    let step = set_knob(&mut desk, &mut anna, 0.8);
    let status = |desk: &mut ActionRunner, rig: &mut Rig| {
        read(desk, rig, json!({"kind":"history"}))["parameter_steps"][0].clone()
    };
    assert_eq!(
        status(&mut desk, &mut anna),
        json!({"pending_step":step,"finished":false})
    );
    plugin.refuse.set(true);
    plugin.delay_set.set(false);
    anna.tick();
    let answer = status(&mut desk, &mut anna);
    assert_eq!(answer["pending_step"], step);
    assert_eq!(answer["finished"], true);
    assert!(answer["step"].is_null() && answer["reason"].is_string());
    agree(&mut anna, &mut ben);
    assert!(steps(&ben).is_empty());
    assert_eq!(plugin.knob(), 0);
}

#[test]
fn an_inseparable_snapshot_never_gives_the_agent_undo_of_a_manual_turn() {
    let (mut desk, mut anna, mut ben, slot) = organ();
    let plugin = anna.plugin();
    let before = anna.history().len();
    plugin.late_snapshot.set(true);
    let step = set_knob(&mut desk, &mut anna, 0.8);
    plugin.turn_other(100);
    anna.until("the combined state is safe", |s| s.history().len() > before);
    agree(&mut anna, &mut ben);
    let answer = read(&mut desk, &mut anna, json!({"kind":"history"}));
    let status = &answer["parameter_steps"][0];
    assert_eq!(status["pending_step"], step);
    assert_eq!(status["finished"], true);
    assert!(status["step"].is_null());
    assert!(desk.undo(&mut anna, step).is_err());
    assert_eq!((plugin.other(), plugin.knob()), (100, 204));
    assert!(ben.project().slot(slot).unwrap().state.is_some());
    assert!(steps(&ben).is_empty());
}

#[test]
fn a_turn_after_the_agent_cannot_be_undone_by_the_agent() {
    let (mut desk, mut anna, mut ben, slot) = organ();
    let plugin = anna.plugin();
    let step = set_knob(&mut desk, &mut anna, 0.8);
    plugin.turn_other(100);
    anna.until("confirmed", |s| steps(s) == [step]);
    assert!(desk.undo(&mut anna, step).is_err());
    anna.until("both turns saved", |s| {
        s.history().last().is_some_and(|h| h.author.agent.is_none())
    });
    agree(&mut anna, &mut ben);
    assert!(desk.undo(&mut anna, step).is_err());
    anna.undo(moss_project_model::UndoScope::Everything)
        .unwrap();
    anna.until("the agent's value remains", |_| plugin.other() == 0);
    assert_eq!(plugin.knob(), 204);
    agree(&mut anna, &mut ben);
    assert!(ben.project().slot(slot).unwrap().state.is_some());
}

#[test]
fn track_lists_work_in_one_shared_step_and_named_failures_roll_it_back() {
    let (mut anna, mut ben) = together();
    let mut desk = ActionRunner::new("Band");
    let setup=perform(&mut desk,&mut anna,&request(json!([
        {"do":"add_track","kind":"audio","name":"L","as":"left"},
        {"do":"add_track","kind":"audio","name":"R","as":"right"},
        {"do":"add_track","kind":"bus","name":"Room"},
        {"do":"set_output","tracks":["left","right"],"to":"Room"},
        {"do":"add_send","tracks":["left","right"],"to":"Room","level_db":-12},
        {"do":"add_effect","tracks":["left","right"],"effect":"Gain","knobs":{"Gain":"-3 dB"}},
        {"do":"set_strip","tracks":["left","right"],"name":"Choir","flex":"slicing","colour":"#225588"}
    ]))).unwrap();
    agree(&mut anna, &mut ben);
    let tracks = json!([setup["done"][0]["track"], setup["done"][1]["track"]]);
    assert_eq!(setup["done"][4]["sends"].as_array().unwrap().len(), 2);
    assert_eq!(setup["done"][5]["slots"].as_array().unwrap().len(), 2);
    let bus = ben
        .project()
        .strips_in_order()
        .into_iter()
        .find(|t| t.name == "Room")
        .unwrap()
        .id;
    for t in ben.project().tracks_in_order() {
        assert_eq!(t.name, "Choir");
        assert_eq!(t.output, Some(bus));
        assert_eq!(t.colour, Some(0x225588));
        assert_eq!(t.flex, Some(moss_project_model::FlexMode::Slicing));
        assert_eq!(ben.project().sends(t.id)[0].level_db, -12.);
        assert_eq!(ben.project().slots(t.id).len(), 1);
    }
    let before = anna.project().clone();
    for bad in [
        json!({"do":"set_strip","tracks":[tracks[0],"Room"],"name":"bad","flex":"pitch"}),
        json!({"do":"add_send","tracks":[tracks[0],"Room"],"to":"Room"}),
        json!({"do":"add_effect","tracks":tracks,"effect":"Chord"}),
        json!({"do":"set_output","tracks":[tracks[0],"Room"],"to":"Room"}),
        json!({"do":"delete_track","track":tracks[0],"tracks":tracks}),
        json!({"do":"duplicate_track","tracks":[tracks[0],tracks[0]]}),
    ] {
        assert!(
            perform(&mut desk, &mut anna, &request(json!([bad]))).is_err(),
            "{bad}"
        );
        assert_eq!(&before, anna.project());
    }
    let copies = perform(
        &mut desk,
        &mut anna,
        &request(json!([
            {"do":"duplicate_track","tracks":tracks,"name":"Double"}
        ])),
    )
    .unwrap();
    agree(&mut anna, &mut ben);
    let names = ben
        .project()
        .tracks_in_order()
        .iter()
        .map(|t| t.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(names, ["Choir", "Choir", "Double", "Double"]);
    let deleted = perform(
        &mut desk,
        &mut anna,
        &request(json!([
            {"do":"delete_track","tracks":copies["done"][0]["tracks"]}
        ])),
    )
    .unwrap();
    agree(&mut anna, &mut ben);
    assert_eq!(ben.project().tracks_in_order().len(), 2);
    for result in [&deleted, &copies, &setup] {
        desk.undo(&mut anna, result["step"].as_u64().unwrap())
            .unwrap();
    }
    agree(&mut anna, &mut ben);
    assert!(ben.project().tracks_in_order().is_empty());
}

#[test]
fn consecutive_inputs_and_record_enable_stay_on_this_mac() {
    let (mut anna, mut ben) = together();
    let mut desk = ActionRunner::new("Band");
    let _input = anna.use_offline_input(4);
    perform(
        &mut desk,
        &mut anna,
        &request(json!([
            {"do":"add_track","kind":"audio","name":"L"},
            {"do":"add_track","kind":"audio","name":"R"},
            {"do":"add_group","tracks":["L","R"],"name":"Pair","settings":{"record_enable":true}}
        ])),
    )
    .unwrap();
    agree(&mut anna, &mut ben);
    let ids = anna
        .project()
        .tracks_in_order()
        .iter()
        .map(|t| t.id)
        .collect::<Vec<_>>();
    let before = anna.history().len();
    let original = ben.track_input(ids[1]);
    anna.set_groups_active(false);
    let inputs = perform(
        &mut desk,
        &mut anna,
        &request(json!([
            {"do":"set_track_inputs","tracks":["R","L"],"first":1,"stereo":true}
        ])),
    )
    .unwrap();
    assert_eq!(inputs["done"][0]["tracks"][0]["first"], 3);
    let arm = perform(
        &mut desk,
        &mut anna,
        &request(json!([
            {"do":"arm_tracks","tracks":["L"],"on":true}
        ])),
    )
    .unwrap();
    assert_eq!(arm["done"][0]["moved_with"].as_array().unwrap().len(), 1);
    assert!(!anna.groups_active());
    assert!(arm.get("step").is_none() && inputs.get("pending_step").is_none());
    assert!(
        perform(
            &mut desk,
            &mut anna,
            &request(json!([
                {"do":"set_track_inputs","tracks":["L","R"],"first":2,"stereo":true}
            ]))
        )
        .is_err()
    );
    assert_eq!(anna.track_input(ids[0]).first, 0);
    assert_eq!(anna.track_input(ids[1]).first, 2);
    agree(&mut anna, &mut ben);
    assert_eq!(anna.history().len(), before);
    assert_eq!(ben.track_input(ids[1]), original);
    for id in ids {
        assert!(anna.track_state(id).armed);
        assert!(!ben.track_state(id).armed);
    }
}

#[test]
fn quantize_uses_the_alias_named_by_the_agent() {
    let (mut anna, mut ben) = together();
    let mut desk = ActionRunner::new("Band");
    perform(&mut desk,&mut anna,&request(json!([
        {"do":"add_track","kind":"instrument","name":"Keys"},
        {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1.2","1/8","C3",80]]}
    ]))).unwrap();
    let clip = anna.project().clips().next().unwrap().clone();
    anna.edit(|e| {
        e.copy_clips(
            &[moss_project_model::ClipTarget {
                clip: clip.id,
                track: clip.track,
                start: 8 * BEAT + BEAT / 4,
            }],
            true,
        )
    })
    .unwrap();
    desk.look(&anna, &Pointing::default());
    let edit = perform(
        &mut desk,
        &mut anna,
        &request(json!([
            {"do":"quantize","regions":["r2"],"grid":"1/4"}
        ])),
    )
    .unwrap();
    agree(&mut anna, &mut ben);
    assert_eq!(ben.project().notes(clip.source)[0].start, 3 * BEAT / 4);
    desk.undo(&mut anna, edit["step"].as_u64().unwrap())
        .unwrap();
    agree(&mut anna, &mut ben);
    assert_eq!(ben.project().notes(clip.source)[0].start, BEAT);
}

#[test]
fn stack_output_removal_refuses_the_same_subtracks_as_the_window() {
    let (mut d, mut rig) = examples();
    let named = |name: &str| {
        rig.project()
            .tracks_in_order()
            .into_iter()
            .find(|t| t.name == name)
            .unwrap()
            .id
    };
    let organ = named("Organ");
    let clicks = named("Clicks");
    let bus = rig.project().output_buses(organ).max().unwrap().1;
    rig.edit(|e| e.move_tracks_to(&[clicks], Some(bus), None))
        .unwrap();
    assert!(rig.edit(|e| e.remove_output_bus(organ)).is_err());
    for args in [json!({}), json!({"pair":2}), json!({"all":true})] {
        let mut action = json!({"do":"remove_output_bus","track":"Organ"});
        action
            .as_object_mut()
            .unwrap()
            .extend(args.as_object().unwrap().clone());
        let err = perform(&mut d, &mut rig, &request(json!([action]))).unwrap_err();
        assert!(err.to_string().contains("flatten"));
        assert!(rig.project().clips_on(clicks).next().is_some());
    }
}

#[test]
fn stack_measurement_sums_strips_and_removes_the_render() {
    let mut rig = Rig::new("Anna");
    let mut d = ActionRunner::new("Band");
    let clip = import_clicks(&mut rig);
    let a = rig.project().clip(clip).unwrap().track;
    let (b, folder) = rig
        .edit(|e| {
            let b = e.duplicate_track(a, |_| true)?;
            e.copy_clips(
                &[moss_project_model::ClipTarget {
                    clip,
                    track: b,
                    start: 0,
                }],
                false,
            )?;
            e.rename_track(b, "Double")?;
            let f =
                e.create_track_stack(&[a, b], moss_project_model::StackKind::Folder, "Vocals")?;
            e.set_volume(f, -9.)?;
            Ok((b, f))
        })
        .unwrap();
    let mut measure = |rig: &mut Rig, track: &str| {
        let job = perform(
            &mut d,
            rig,
            &request(json!([{"do":"measure","track":track}])),
        )
        .unwrap();
        let answer = finish(&mut d, rig, job["job"].as_u64().unwrap());
        answer["result"]["peak_dbfs"].as_f64().unwrap()
    };
    let one = measure(&mut rig, "Double");
    let both = measure(&mut rig, "Vocals");
    assert!((both - one - 6.02).abs() < 0.05, "{one}, {both}");
    rig.edit(|e| e.mute_tracks(&[b], true)).unwrap();
    assert_eq!(measure(&mut rig, "Vocals"), one);
    // The retained bus and its source are both members, but form one path.
    let sum = rig
        .create_track_stack(&[a], moss_project_model::StackKind::Summing, "Submix", None)
        .unwrap();
    rig.edit(|e| e.set_volume(sum, -3.)).unwrap();
    let submix = measure(&mut rig, "Vocals");
    assert!((submix - one + 3.).abs() < 0.05);
    rig.flatten_track_stack(sum).unwrap();
    assert_eq!(measure(&mut rig, "Vocals"), submix);
    rig.edit(|e| e.mute_tracks(&[folder], true)).unwrap();
    let job = perform(
        &mut d,
        &mut rig,
        &request(json!([{"do":"measure","track":"Vocals"}])),
    )
    .unwrap();
    let answer = finish(&mut d, &mut rig, job["job"].as_u64().unwrap());
    assert_eq!(answer["result"]["peak_dbfs"], Value::Null);
    assert!(!std::fs::read_dir(rig.path().unwrap()).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("moss-measure")
    }));
}

#[test]
fn stack_selection_at_completion_does_not_steer_agent_midi_import() {
    let (mut d, mut rig) = prepare();
    let path = rig.folder().join("Keys.mid");
    let clip = rig
        .project()
        .clips()
        .find(|c| c.kind == moss_project_model::TrackKind::Instrument)
        .unwrap()
        .id;
    rig.export_midi_file(&[clip], &path).unwrap();
    let clicks = rig
        .project()
        .tracks_in_order()
        .into_iter()
        .find(|t| t.name == "Clicks")
        .unwrap()
        .id;
    rig.create_track_stack(
        &[clicks],
        moss_project_model::StackKind::Summing,
        "Drums",
        None,
    )
    .unwrap();
    let before = rig.project().clone();
    let job = perform(
        &mut d,
        &mut rig,
        &request(json!([{"do":"import_midi","path":path,"at":"1"}])),
    )
    .unwrap();
    rig.select_track(Some(clicks));
    let answer = finish(&mut d, &mut rig, job["job"].as_u64().unwrap());
    assert!(answer["result"].is_object(), "{answer}");
    let new = rig
        .project()
        .tracks_in_order()
        .into_iter()
        .find(|t| before.track(t.id).is_none())
        .unwrap();
    assert_eq!(new.stack, None);
    assert_eq!(new.output, Some(moss_project_model::TrackId::OUTPUT));
}

fn piano(actions: Value) -> (ActionRunner, Rig) {
    let mut rig = Rig::new("Anna");
    rig.add_instrument("Keys");
    let mut d = ActionRunner::new("Arranger");
    perform(&mut d, &mut rig, &request(actions)).unwrap();
    (d, rig)
}

#[test]
fn softening_preserves_differences_and_limits_each_note() {
    let (mut d, mut rig) = piano(json!([
        {"do":"add_region","track":"Keys","at":"1","length":"1 bar",
        "notes":[["1","1/8",60,5],["1.2","1/8",61,80],["1.3","1/8",62,110]]}
    ]));
    for extra in [
        json!({"add_velocity":-127}),
        json!({"add_velocity":127}),
        json!({"add_velocity":0.5}),
        json!({"add_velocity":2,"scale_velocity":80}),
        json!({"add_velocity":2,"velocity":80}),
        json!({"velocity":90,"scale_velocity":80}),
    ] {
        let mut action = extra;
        action["do"] = json!("change_notes");
        action["regions"] = json!("r1");
        assert!(perform(&mut d, &mut rig, &request(json!([action]))).is_err());
    }
    for (by, expected) in [(-10, [1, 70, 100]), (30, [31, 100, 127])] {
        let answer = perform(
            &mut d,
            &mut rig,
            &request(json!([{"do":"change_notes","regions":"r1","add_velocity":by}])),
        )
        .unwrap();
        assert!(answer["done"][0].get("without_match").is_none());
        let clip = rig.project().clips().next().unwrap();
        let velocities: Vec<_> = rig
            .project()
            .notes(clip.source)
            .iter()
            .map(|n| n.velocity)
            .collect();
        assert_eq!(velocities, expected);
    }
}

#[test]
fn filters_may_miss_some_regions_but_not_all() {
    let (mut d, mut rig) = piano(json!([
        eighths("Keys","Hats"),
        {"do":"add_region","track":"Keys","at":"2","length":"1 bar"}
    ]));
    for action in [
        json!({"do":"change_notes","regions":["r1","r2"],"choose":{"to":"2"},"velocity":85}),
        json!({"do":"transpose","regions":["r1","r2"],"choose":{"to":"2"},"semitones":2}),
        json!({"do":"delete_notes","regions":["r1","r2"],"choose":{"to":"2"}}),
    ] {
        let result = perform(&mut d, &mut rig, &request(json!([action]))).unwrap();
        assert_eq!(result["done"][0]["without_match"], json!(["r2"]));
        assert_eq!(result["done"][0]["notes"], 8);
    }
    let err = perform(
        &mut d,
        &mut rig,
        &request(json!([{"do":"delete_notes","regions":"all"}])),
    )
    .unwrap_err();
    assert!(err.text.contains("no notes match"));
}

#[test]
fn loop_stops_at_the_next_start_and_reports_no_room() {
    let (mut d, mut rig) = piano(json!([
        eighths("Keys","Hats"),
        {"do":"add_region","track":"Keys","at":"3","length":"1 bar"},
        {"do":"add_region","track":"Keys","at":"4","length":"1 bar"}
    ]));
    let set = |regions| request(json!([{"do":"set_region","regions":regions,"loop_until":"8"}]));
    let error = perform(&mut d, &mut rig, &set("r2")).unwrap_err();
    assert!(error.text.contains("no room"));
    let answer = perform(&mut d, &mut rig, &set("all")).unwrap();
    let done = &answer["done"][0];
    assert_eq!(done["left_out"][0]["region"], "r2");
    assert_eq!(done["loop_until"], json!({"r1":"3"}));
    assert_eq!(d.read_region(&rig, "r1", 0).unwrap()["loops_until"], "3");
}

#[test]
fn copies_continue_on_the_grid_even_with_a_loop_to_next() {
    let (mut d, mut rig) = piano(json!([
        eighths("Keys","Hats"),
        {"do":"add_region","track":"Keys","at":"3.2","length":"1 beat"},
        {"do":"set_region","regions":"r1","loop_until":"next"}
    ]));
    let copy = request(json!([{"do":"copy_regions","regions":"r1","times":2}]));
    for at in [json!(["2", "4"]), json!(["5", "6"])] {
        let answer = perform(&mut d, &mut rig, &copy).unwrap();
        let done = &answer["done"][0];
        assert_eq!(done["at"], at);
        for (i, id) in done["regions"].as_array().unwrap().iter().enumerate() {
            assert_eq!(
                d.read_region(&rig, id.as_str().unwrap(), 0).unwrap()["at"],
                at[i]
            );
        }
    }
    let result = perform(
        &mut d,
        &mut rig,
        &request(json!([{"do":"copy_regions","regions":"r1","to":"3","times":2}])),
    )
    .unwrap();
    assert_eq!(result["done"][0]["at"], json!(["3", "4"]));
}

#[test]
fn copies_run_out_of_room() {
    let (mut d, mut rig) =
        piano(json!([{"do":"add_region","track":"Keys","at":"69905","length":"1 bar"}]));
    let why = perform(
        &mut d,
        &mut rig,
        &request(json!([{"do":"copy_regions","regions":"r1","every":"1 tick"}])),
    )
    .unwrap_err();
    assert!(why.text.contains("no room"), "{why}");
}

#[test]
fn bars_and_fractions_follow_meter_changes() {
    let (mut d, rig) = piano(json!([
        {"do":"set_signature","at":"2","signature":"3/4"},
        {"do":"add_region","track":"Keys","at":"1","length":"3 bars","repeat_bars":3,"notes":[["1","1/8",60,90]]},
        {"do":"add_region","track":"Keys","at":"1","length":"1.5 bars"}
    ]));
    let first = d.read_region(&rig, "r1", 0).unwrap();
    assert_eq!(first["details"]["end"], "4");
    assert_eq!(first["length"], "3 bars");
    assert_eq!(first["events"][2][0], "3");
    assert_eq!(
        d.read_region(&rig, "r2", 0).unwrap()["details"]["end"],
        "2.2.3"
    );
}

#[test]
fn copy_steps_count_real_bars() {
    let (mut d, rig) = piano(json!([
        {"do":"set_signature","at":"2","signature":"3/4"},
        {"do":"add_region","track":"Keys","at":"1","length":"1 beat"},
        {"do":"copy_regions","regions":"r1","to":"1","every":"1 bar","times":3}
    ]));
    assert_eq!(d.read_region(&rig, "r4", 0).unwrap()["at"], "3");
}

#[test]
fn read_counts_only_visible_notes() {
    let (mut d, rig) = piano(json!([
        {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1","1/8",60,90]]},
        {"do":"trim_region","region":"r1","from":"1.2"}
    ]));
    let shown = d.read_region(&rig, "r1", 0).unwrap();
    assert_eq!(shown["events"], json!([]));
    assert_eq!(shown["notes"], 0);
}

#[test]
fn plugins_list_built_ins_separately() {
    let mut d = ActionRunner::new("Arranger");
    let mut rig = Rig::new("Anna");
    let list = read(&mut d, &mut rig, json!({"kind":"plugins"}));
    for (kind, name) in [
        ("instruments", "Synth"),
        ("effects", "Reverb"),
        ("midi_effects", "Arpeggiator"),
    ] {
        assert!(
            list["built_in"][kind]
                .as_array()
                .unwrap()
                .contains(&json!(name))
        );
    }
}

#[test]
fn plugins_show_their_stars_and_groups_and_are_found_by_them() {
    let (mut d, mut rig) = (ActionRunner::new("Band"), Rig::new("Anna"));
    rig.add_instrument("Organ");
    let organ = catalog_key(&support::instrument().into()).unwrap();
    let list = read(&mut d, &mut rig, json!({"kind":"plugins"}));
    assert!(list.get("groups").is_none() && list["built_in"].get("starred").is_none());
    assert!(list["items"][0].get("starred").is_none());
    rig.plugin_favorites()
        .change(|favorites| {
            favorites.add_group("Vocals")?;
            favorites.add_group("Keys")?;
            favorites.set_starred(&organ, true);
            favorites.set_starred("moss:1", true);
            favorites.set_in_group("Vocals", "moss:1", true)?;
            // Nobody has installed it.
            favorites.set_in_group("Vocals", "clap:00000000000000000000000000000000", true)?;
            favorites.set_in_group("Keys", "instrument:1", true)?;
            favorites.set_in_group("Keys", &organ, true)
        })
        .unwrap();

    let list = read(&mut d, &mut rig, json!({"kind":"plugins"}));
    assert_eq!(list["items"][0]["starred"], true);
    assert_eq!(list["items"][0]["groups"], json!(["Keys"]));
    assert_eq!(list["built_in"]["starred"], json!(["EQ"]));
    assert!(list["built_in"]["effects"].as_array().unwrap().len() > 1);
    let synth = moss_project_session::Instrument::from_number(1).unwrap();
    assert_eq!(
        list["groups"],
        json!([
            {"name":"Vocals","built_in":["EQ"],"installed":0,"unavailable":1},
            {"name":"Keys","built_in":[synth.name()],"installed":1}
        ])
    );

    let list = read(&mut d, &mut rig, json!({"kind":"plugins","starred":true}));
    assert_eq!(list["items"][0]["name"], "Fake Organ");
    assert_eq!(list["built_in"]["effects"], json!(["EQ"]));
    assert_eq!(list["built_in"]["instruments"], json!([]));
    let vocals = json!({"kind":"plugins","group":"vocals"});
    let list = read(&mut d, &mut rig, vocals);
    assert_eq!(list["items"], json!([]));
    assert_eq!(list["built_in"]["effects"], json!(["EQ"]));
    let both = json!({"kind":"plugins","group":"Keys","starred":true});
    let list = read(&mut d, &mut rig, both);
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["built_in"]["instruments"], json!([]));

    let mut wrong = |what: Value| {
        let error = d.read(&mut rig, &Pointing::default(), what).unwrap_err();
        error.text
    };
    let text = wrong(json!({"kind":"plugins","group":"Drums"}));
    assert!(text.contains("no plug-in group named “Drums”"), "{text}");
    let text = wrong(json!({"kind":"tempo","starred":true}));
    assert!(text.contains("only for kind plugins"), "{text}");
}

#[test]
fn an_agent_hears_why_there_are_no_favorites() {
    let (mut d, mut rig) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let plugins = json!({"kind":"plugins"});
    let list = read(&mut d, &mut rig, plugins.clone());
    assert!(list.get("favorites_problem").is_none());
    rig.close();
    let path = rig.profile.folder().join("plug-in-favorites.txt");
    std::fs::write(path, "?").unwrap();
    rig.restart();
    rig.open();
    let list = read(&mut d, &mut rig, plugins);
    let problem = list["favorites_problem"].as_str().unwrap();
    assert!(problem.contains("damaged"), "{problem}");
    assert!(!list["built_in"]["effects"].as_array().unwrap().is_empty());
    let group = json!({"kind":"plugins","group":"Vocals"});
    let error = d.read(&mut rig, &Pointing::default(), group).unwrap_err();
    assert!(error.text.ends_with(problem), "{}", error.text);
}

#[test]
fn job_points_to_an_available_tool() {
    let mut rig = Rig::new("Anna");
    let why = ActionRunner::new("Arranger")
        .job(&mut rig, 999)
        .unwrap_err();
    assert!(why.text.contains("measure") && !why.text.contains("perform"));
}

#[test]
fn action_descriptions_explain_loop_splits_and_metering() {
    let about = |name: &str| all().iter().find(|a| a.name == name).unwrap().about();
    assert!(about("split_regions").contains("right") && about("split_regions").contains("copies"));
    assert!(about("measure").contains("gain") && about("measure").contains("fades"));
}

#[test]
fn copies_move_as_a_group_past_obstacles_on_either_track() {
    let (mut d, mut rig) = piano(json!([
        {"do":"add_track","kind":"instrument","name":"Winds"},
        {"do":"add_region","track":"Keys","at":"1","length":"1 beat"},
        {"do":"add_region","track":"Winds","at":"1.3","length":"1 beat"},
        {"do":"add_region","track":"Winds","at":"2.3","length":"1 beat"},
        {"do":"add_region","track":"Keys","at":"3","length":"1 beat"}
    ]));
    let copy = request(json!([{"do":"copy_regions","regions":["r1","r2"],"every":"1 bar"}]));
    let answer = perform(&mut d, &mut rig, &copy).unwrap();
    assert_eq!(answer["done"][0]["at"], json!(["4", "4.3"]));
}

#[test]
fn alias_filter_reads_shared_notes_before_editing_them() {
    let (mut d, mut rig) = piano(json!([
        eighths("Keys","Hats"),
        {"do":"copy_regions","regions":"r1","alias":true}
    ]));
    let result = perform(
        &mut d,
        &mut rig,
        &request(json!([
            {"do":"change_notes","regions":"all","choose":{"velocity":[100,100]},"add_velocity":-10}
        ])),
    )
    .unwrap();
    let done = &result["done"][0];
    assert_eq!(done["shared_notes_counted_once"], 8);
    assert!(done.get("without_match").is_none());
    assert_eq!(d.read_region(&rig, "r2", 0).unwrap()["events"][0][3], 90);
}

#[test]
fn repeated_whole_bar_notes_end_on_each_new_bar_line() {
    let (mut d, mut rig) = piano(json!([
        {"do":"set_signature","at":"2","signature":"3/4"},
        {"do":"add_region","track":"Keys","at":"1","length":"3 bars","repeat_bars":3,
            "notes":[["1","1 bar",60,90]]}
    ]));
    let shown = d.read_region(&rig, "r1", 0).unwrap();
    assert_eq!(shown["events"][1][1], "1 bar");
    assert_eq!(shown["details"]["end"], "4");
    let bad = request(json!([{"do":"add_notes","region":"r1","repeat_bars":3,
        "notes":[["1.4","1/8",60,90]]}]));
    assert!(
        perform(&mut d, &mut rig, &bad)
            .unwrap_err()
            .text
            .contains("shorter")
    );
}

#[test]
fn add_region_keeps_the_requested_length_only_closing_an_overhang() {
    let mut rig = Rig::new("Anna");
    rig.add_instrument("Keys");
    let mut d = ActionRunner::new("Arranger");
    let result = perform(
        &mut d,
        &mut rig,
        &request(json!([
            {"do":"add_region","track":"Keys","at":"1","length":"1 bar",
                "notes":[["1.4","2 beats",60,90],["1","1 beat",63,90]]},
            {"do":"add_region","track":"Keys","at":"5","length":"1 bar",
                "notes":[["5.4","1 beat",62,90]]}
        ])),
    )
    .unwrap();
    assert_eq!(result["done"][0]["past_end"], json!([2]));
    assert!(result["done"][1].get("past_end").is_none());
    let first = rig.project().clips().find(|c| c.start == 0).unwrap();
    assert_eq!(first.length, 4 * BEAT);
    assert_eq!(rig.project().notes(first.source)[1].length, 2 * BEAT);
    assert!(!first.is_open_ended);
    assert!(
        rig.project()
            .clips()
            .find(|c| c.start > 0)
            .unwrap()
            .is_open_ended
    );
    perform(
        &mut d,
        &mut rig,
        &request(json!([
            {"do":"set_region","regions":"r1","loop_until":"5"}
        ])),
    )
    .unwrap();
    let track = rig.project().clips().next().unwrap().track;
    assert_eq!(rig.project().performance(track).notes.len(), 9);
}

#[test]
fn drum_steps_count_real_bars_including_rests() {
    let (mut d, rig) = piano(json!([
        {"do":"set_signature","at":"2","signature":"3/4"},
        {"do":"add_region","track":"Keys","at":"1","length":"3 bars",
            "step":"1 bar","drums":{"kick":"x.x"}}
    ]));
    let shown = d.read_region(&rig, "r1", 0).unwrap();
    assert_eq!(shown["events"][1][0], "3");
    assert_eq!(shown["events"][1][1], "1 bar");
}

#[test]
fn moving_back_a_bar_counts_the_preceding_bar() {
    let (mut d, rig) = piano(json!([
        {"do":"set_signature","at":"2","signature":"3/4"},
        {"do":"add_region","track":"Keys","at":"2","length":"1 beat"},
        {"do":"move_regions","regions":"r1","by":"-1 bar"}
    ]));
    assert_eq!(d.read_region(&rig, "r1", 0).unwrap()["at"], "1");
}

#[test]
fn repeats_cannot_skip_a_bar_that_lacks_the_starting_beat() {
    let (mut d, mut rig) = piano(json!([
        {"do":"set_signature","at":"2","signature":"2/4"},
        {"do":"set_signature","at":"3","signature":"4/4"}
    ]));
    let bad = request(json!([{"do":"add_region","track":"Keys","at":"1.4",
        "length":"2 bars","repeat_bars":2,"relative":true,"notes":[["1","1 bar",60,90]]}]));
    let why = perform(&mut d, &mut rig, &bad).unwrap_err();
    assert!(why.text.contains("shorter"), "{why}");
    assert_eq!(rig.project().clips().len(), 0);
}

#[test]
fn change_duration_before_asking_for_a_loop_end() {
    let (mut d, mut rig) = prepare();
    for (field, value) in [
        ("stretch_percent", json!(300)),
        ("follow_tempo", json!(true)),
    ] {
        let mut action = json!({"do":"set_region","regions":"r3","loop_until":"8"});
        action[field] = value;
        let why = perform(&mut d, &mut rig, &request(json!([action]))).unwrap_err();
        assert!(why.text.contains("loop_until"), "{why}");
    }
}

#[test]
fn an_overhang_cannot_push_a_new_region_back_from_the_project_limit() {
    let (mut d, rig) = piano(json!([
        {"do":"add_region","track":"Keys","at":"69905","length":"1 bar",
            "notes":[["69905.4","2 beats",60,90]]}
    ]));
    let shown = d.read_region(&rig, "r1", 0).unwrap();
    assert_eq!(shown["at"], "69905");
    assert_eq!(shown["length"], "1 bar");
}

#[test]
fn an_overhang_cannot_silently_round_up_a_fraction_of_a_tick() {
    let mut rig = Rig::new("Anna");
    rig.add_instrument("Keys");
    let mut d = ActionRunner::new("Arranger");
    let action = request(json!([{"do":"add_region","track":"Keys","at":"1",
        "length":"0.5 ticks","notes":[["1","1 tick",60,90]]}]));
    let why = perform(&mut d, &mut rig, &action).unwrap_err();
    assert!(why.text.contains("one tick"), "{why}");
    assert_eq!(rig.project().clips().len(), 0);
}

/// What an agent hears about its own steps with the next answer.
fn yours(desk: &mut ActionRunner, session: &mut moss_project_session::Session) -> Vec<Value> {
    let others = desk.others(session).unwrap_or_default();
    others["yours"].as_array().cloned().unwrap_or_default()
}

/// Anna and an agent rearrange the same song at the same moment, and the server gets
/// Anna's first.
#[test]
fn an_agent_hears_once_that_its_step_was_taken_back() {
    let (mut a, mut b) = together();
    for name in ["Intro", "Verse", "Chorus"] {
        a.edit(|e| e.add_song_section(name, 16 * BEAT)).unwrap();
    }
    agree(&mut a, &mut b);

    let mut desk = ActionRunner::new("Band");
    let mut other = ActionRunner::with_shared("Band", desk.shared());
    let sections: Vec<_> = a.project().song_sections().iter().map(|s| s.id).collect();
    a.edit(|e| e.move_song_sections(&[sections[2]], Some(sections[0])))
        .unwrap();
    a.until("the server has Anna's", |a| a.sharing().unsent == 0);
    let remove = request(json!([{"do": "remove_sections", "sections": ["Verse"]}]));
    let step = perform(&mut desk, &mut b, &remove).unwrap()["step"].clone();
    assert!(yours(&mut desk, &mut b).is_empty());
    agree(&mut a, &mut b);

    assert_eq!(b.project().song_sections().len(), 3);
    assert!(yours(&mut other, &mut b).is_empty(), "it was not its step");
    let told = yours(&mut desk, &mut b);
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(
        (&told[0]["step"], &told[0]["outcome"]),
        (&step, &json!("taken_back"))
    );
    let text = told[0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("Anna did “Move Section” at the same moment"),
        "{text}"
    );
    assert!(yours(&mut desk, &mut b).is_empty());

    // That is no undo of the agent, which it could undo to have its edit back.
    let number = step.as_u64().unwrap();
    let again = desk.undo(&mut b, number).unwrap_err();
    assert!(again.text.contains("already undone"), "{}", again.text);
    assert_eq!(b.project().song_sections().len(), 3);

    // It can be done again, now that the agent knows where the sections are.
    perform(&mut desk, &mut b, &remove).unwrap();
    agree(&mut a, &mut b);
    assert_eq!(a.project().song_sections().len(), 2);
    assert!(yours(&mut desk, &mut b).is_empty());
}

/// Anna's agent moves a section, while two agents of Ben work on the same song.
#[test]
fn three_agents_at_the_same_moment_hear_of_their_own_steps_only() {
    let (mut a, mut b) = together();
    a.edit(|e| e.add_track(moss_project_model::TrackKind::Instrument, "Keys", None))
        .unwrap();
    for name in ["Intro", "Verse", "Chorus"] {
        a.edit(|e| e.add_song_section(name, 16 * BEAT)).unwrap();
    }
    agree(&mut a, &mut b);
    let mut of_anna = ActionRunner::new("Band");
    let mut first = ActionRunner::new("Band");
    let mut second = ActionRunner::with_shared("Band", first.shared());
    of_anna.others(&mut a);
    first.others(&mut b);
    second.others(&mut b);

    let chorus_first = json!([{"do":"move_sections","sections":["Chorus"],"before":"Intro"}]);
    perform(&mut of_anna, &mut a, &request(chorus_first)).unwrap();
    a.until("the server has Anna's", |a| a.sharing().unsent == 0);
    let remove = request(json!([{"do":"remove_sections","sections":["Verse"]}]));
    let removed = perform(&mut first, &mut b, &remove).unwrap()["step"].clone();
    let add = request(
        json!([{"do":"add_region","track":"Keys","at":"1","length":"1 bar",
        "notes":[["1","1 beat","C3",80]]}]),
    );
    let added = perform(&mut second, &mut b, &add).unwrap()["step"].clone();
    agree(&mut a, &mut b);
    assert_eq!(b.project().song_sections().len(), 3);

    assert!(yours(&mut of_anna, &mut a).is_empty());
    for (desk, step, outcome) in [
        (&mut first, removed, "taken_back"),
        (&mut second, added, "other_place"),
    ] {
        let told = yours(desk, &mut b);
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0]["step"], step);
        assert_eq!(told[0]["outcome"], outcome);
        let text = told[0]["text"].as_str().unwrap();
        assert!(text.starts_with("Band, for Anna, did “"), "{text}");
        assert!(yours(desk, &mut b).is_empty());
    }
    let shown: Vec<_> = b
        .notices()
        .into_iter()
        .filter(|n| n.starts_with("For Band: "))
        .collect();
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert!(!a.notices().iter().any(|n| n.contains("at the same moment")));
}

/// Ben's agent has gone on without a connection, in a region that Anna has deleted.
#[test]
fn an_agent_hears_of_each_of_many_steps() {
    const STEPS: usize = 130;
    let (mut a, mut b) = together();
    let mut desk = ActionRunner::new("Band");
    let song = request(json!([
        {"do":"add_track","kind":"instrument","name":"J"},
        {"do":"add_region","track":"J","at":"1","length":"2 bars"},
    ]));
    perform(&mut desk, &mut b, &song).unwrap();
    let region = desk.look(&b, &Pointing::default())["tracks"][0]["regions"][0]["id"].clone();
    agree(&mut a, &mut b);
    desk.others(&mut b);
    let clip = a.project().clips().next().unwrap().id;
    a.edit(|e| e.delete_clips(&[clip])).unwrap();
    a.until("the server has Anna's", |a| a.sharing().unsent == 0);
    let mut steps = std::collections::BTreeSet::new();
    for i in 0..STEPS {
        let add = request(json!([{"do":"add_notes","region":region,
            "notes":[[format!("1.{}", i % 4 + 1),"1/16",60 + i % 12,80]]}]));
        steps.insert(
            perform(&mut desk, &mut b, &add).unwrap()["step"]
                .as_u64()
                .unwrap(),
        );
    }
    agree(&mut a, &mut b);

    let mut left = STEPS;
    while left > 0 {
        let others = desk.others(&mut b).unwrap();
        let told = others["yours"].as_array().unwrap();
        for it in told {
            assert_eq!(it["outcome"], "not_in_the_song");
            assert!(steps.remove(&it["step"].as_u64().unwrap()), "{it} twice");
        }
        assert!(others.to_string().len() < 16 * 1024);
        left -= told.len();
        assert_eq!(others["yours_more"].as_u64().unwrap_or(0), left as u64);
    }
    assert!(steps.is_empty());
    assert!(yours(&mut desk, &mut b).is_empty());
    // The person does not have to read all that.
    let shown: Vec<_> = b
        .notices()
        .into_iter()
        .filter(|n| n.starts_with("For Band: "))
        .collect();
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert!(
        shown[1].contains(&format!("{STEPS} of its edits")),
        "{}",
        shown[1]
    );
}

/// Anna's agent joins the regions of a track, and Ben's puts a note into one of them, with
/// all the time that the sea between them takes.
#[test]
fn a_note_is_in_the_region_that_somebody_else_has_joined_meanwhile() {
    for anna_is_first in [true, false] {
        let (mut a, mut b) = together();
        let [mut of_anna, mut of_ben] = [(); 2].map(|()| ActionRunner::new("Band"));
        let song = request(json!([
            {"do":"add_track","kind":"instrument","name":"J"},
            {"do":"add_region","track":"J","at":"1","length":"2 bars","notes":[["1","1 beat","C3",80]]},
            {"do":"add_region","track":"J","at":"3","length":"2 bars","notes":[["3","1 beat","D3",80]]},
        ]));
        let made = perform(&mut of_anna, &mut a, &song).unwrap();
        assert!(made["step"].is_u64());
        agree(&mut a, &mut b);
        of_ben.others(&mut b);

        let region = of_ben.look(&b, &Pointing::default())["tracks"][0]["regions"][1]["id"].clone();
        let join = request(json!([{"do":"join_regions","regions":{"track":"J"}}]));
        let add = request(json!([
            {"do":"add_notes","region":region,"notes":[["4.3","1 beat","G3",70]]}
        ]));
        let mut step = json!(null);
        for anna_is_next in [anna_is_first, !anna_is_first] {
            if anna_is_next {
                perform(&mut of_anna, &mut a, &join).unwrap();
                a.until("the server has Anna's", |a| a.sharing().unsent == 0);
            } else {
                step = perform(&mut of_ben, &mut b, &add).unwrap()["step"].clone();
                b.until("the server has Ben's", |b| b.sharing().unsent == 0);
            }
        }
        agree(&mut a, &mut b);
        let notes = |rig: &Rig| -> Vec<_> {
            let clips: Vec<_> = rig.project().clips().collect();
            assert_eq!(clips.len(), 1);
            let notes = rig.project().notes(clips[0].source);
            notes
                .iter()
                .map(|note| (note.start / BEAT, note.key))
                .collect()
        };
        assert_eq!(notes(&a), [(0, 60), (8, 62), (14, 67)]);

        assert!(yours(&mut of_anna, &mut a).is_empty());
        let told = yours(&mut of_ben, &mut b);
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0]["step"], step);
        assert_eq!(told[0]["outcome"], "made_again");

        // The step is still one, also for its undo.
        of_ben.undo(&mut b, step.as_u64().unwrap()).unwrap();
        agree(&mut a, &mut b);
        assert_eq!(notes(&a), [(0, 60), (8, 62)]);
    }
}

#[test]
fn closing_immediately_saves_every_parameter_in_the_request() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = rig.add_instrument("Organ");
    rig.until("the first settings", |s| {
        s.plugin_parameters(slot).is_some() && s.project().slot(slot).unwrap().state.is_some()
    });
    two_knobs(&mut rig, slot);
    let mut desk = ActionRunner::new("Band");
    desk.look(&rig, &Pointing::default());
    let req = request(json!([{"do":"set_parameter","slot":"s1","parameters":{"7":0.8,"8":0.2}}]));
    let task = perform(&mut desk, &mut rig, &req).unwrap()["pending_step"]
        .as_u64()
        .unwrap();
    rig.open();
    assert_eq!(steps(&rig), [task, task]);
    let history = read(&mut desk, &mut rig, json!({"kind":"history"}));
    let rows = history["items"].as_array().unwrap();
    assert_eq!(
        rows.iter().filter(|h| h["step"] == task).count(),
        1,
        "{history}"
    );
    rig.until("the settings are restored", |s| {
        s.slot_state(slot).status == moss_project_session::SlotStatus::Ready
    });
    assert_eq!((rig.plugin().knob(), rig.plugin().other()), (204, 51));
}

/// Each answer comes in time, but all together they take longer than Moss waits for one that
/// never answers.
#[test]
fn closing_waits_as_long_as_a_slow_plugin_goes_on_answering() {
    let mut rig = Rig::new("Anna");
    let (_, stuck) = rig.add_instrument("Stuck");
    let (_, slot) = rig.add_instrument("Organ");
    rig.until("the first settings", |s| {
        let has_state = |slot| s.project().slot(slot).unwrap().state.is_some();
        s.plugin_parameters(slot).is_some() && has_state(slot) && has_state(stuck)
    });
    two_knobs(&mut rig, slot);
    let plugins = rig.plugins.running();
    plugins[0].saving.set(Saving::NoAnswer);
    plugins[0].turn_knob(9);
    plugins[1].takes.set(Duration::from_millis(700));
    drop(plugins);
    let mut desk = ActionRunner::new("Band");
    desk.look(&rig, &Pointing::default());
    let req = request(json!([{"do":"set_parameter","slot":"s2","parameters":{"7":0.8,"8":0.2}}]));
    perform(&mut desk, &mut rig, &req).unwrap();
    let why = rig.try_to_close().unwrap().unwrap();
    let lost = "the last settings of “Fake Organ” on “Stuck”.";
    assert_eq!(why.matches("did not get").count(), 1, "{why}");
    assert!(why.contains(lost), "{why}");
    rig.open();
    rig.until("the settings are restored", |s| {
        let is_ready = |slot| s.slot_state(slot).status == SlotStatus::Ready;
        is_ready(slot) && is_ready(stuck)
    });
    let plugins = rig.plugins.running();
    let knobs = plugins.iter().map(|it| (it.knob(), it.other()));
    assert_eq!(knobs.collect::<Vec<_>>(), [(0, 0), (204, 51)]);
}

#[test]
fn a_pending_parameter_read_and_undo_say_to_try_again() {
    let mut rig = Rig::new("Anna");
    let (_, slot) = rig.add_instrument("Organ");
    rig.until("catalog", |s| s.plugin_parameters(slot).is_some());
    let mut desk = ActionRunner::new("Band");
    desk.look(&rig, &Pointing::default());
    let value = read(
        &mut desk,
        &mut rig,
        json!({"kind":"parameters","slot":"s1"}),
    );
    assert!(value["remarks"].to_string().contains("loading"), "{value}");
    let step = set_knob(&mut desk, &mut rig, 0.8);
    assert!(
        desk.undo(&mut rig, step)
            .unwrap_err()
            .text
            .contains("not finished yet")
    );
}

#[test]
fn automation_reports_the_first_gap_in_a_plugins_regions() {
    let (mut desk, mut rig) = prepare();
    let answer = perform(&mut desk, &mut rig, &request(json!([
        {"do":"add_region","track":"Organ","at":"1","length":"4 bars"},
        {"do":"write_automation","target":{"slot":"s3","parameter":7},"from":"1","to":"12","line":[0.1,0.9]}
    ]))).unwrap();
    let written = &answer["done"][1];
    assert!(
        written["remarks"].to_string().contains("gap starts at 5"),
        "{answer}"
    );
    assert!(written.get("returns_to").is_none());
}

#[test]
fn an_agent_finds_a_click_on_one_side() {
    let mut rig = Rig::new("Anna");
    // Two bars of a quiet tone, with a click on the left on the third beat of bar 2.
    let mut samples: Vec<_> = (0..192_000)
        .flat_map(|i| [(i as f32 * 0.05).sin() * 0.1; 2])
        .collect();
    samples[2 * 144_100] = 0.9;
    let path = rig.folder().join("Click.wav");
    moss_media_files::write_wav(&path, &samples, 48_000.0, 2, Format::Float32).unwrap();
    rig.import_audio(&path, None, 0).unwrap();
    rig.until("it is imported", |session| {
        session.project().clips().len() == 1 && session.jobs().is_empty()
    });
    let mut d = ActionRunner::new("Band");
    d.look(&rig, &Pointing::default());
    let loud = |answer: &Value| -> Vec<_> {
        let rows = answer["rows"].as_array().unwrap().iter();
        let rows = rows.filter(|row| row[2].as_f64().unwrap() > 0.5);
        rows.map(|row| row[0].as_str().unwrap().to_owned())
            .collect()
    };
    let whole = json!({"kind":"waveform","region":"r1"});
    let whole = read(&mut d, &mut rig, whole);
    assert_eq!(whole["stereo"], true);
    let columns = json!(["at", "left_low", "left_high", "right_low", "right_high"]);
    assert_eq!(whole["columns"], columns);
    let rows = whole["rows"].as_array().unwrap();
    assert_eq!((rows.len(), &rows[0][0]), (100, &json!("1")));
    let is_quiet = |row: &Value| row[4].as_f64().unwrap() < 0.11;
    assert!(rows.iter().all(is_quiet), "{rows:?}");
    // The row before touches the same 256 frames.
    let found = loud(&whole);
    assert!(
        found.len() <= 2 && found.last().unwrap() == "2.3",
        "{found:?}"
    );
    // A closer look at the place that was found.
    let close = json!({"kind":"waveform","region":"r1","from":"2.3","to":"2.3.2"});
    let close = read(&mut d, &mut rig, close);
    assert_eq!(loud(&close), ["2.3"]);
    assert!(close["rows"].as_array().unwrap().len() < 100);

    let mut refused = |what| {
        let answer = d.read(&mut rig, &Pointing::default(), what);
        answer.unwrap_err().text
    };
    assert_eq!(
        refused(json!({"kind":"waveform","region":"r1","from":"5"})),
        "read waveform: Choose from and to inside r1, which plays from 1 to 3."
    );
    assert_eq!(
        refused(json!({"kind":"details","region":"r1","from":"5"})),
        "read details: Give from and to only for kind check or waveform."
    );
    let nothing = refused(json!({"kind":"waveform"}));
    assert!(nothing.contains("Choose a region id"), "{nothing}");
}

fn comp_for_waveform(
    mono_at: Ticks,
    other_at: Ticks,
    stereo: Option<[f32; 2]>,
) -> (ActionRunner, Rig) {
    use moss_media_files::Store;
    use moss_project_model::{FileHash, NewRecording};
    use moss_project_session::FileState;

    let mut rig = Rig::new("Anna");
    let path = rig.folder().join("Take.wav");
    let store = Store::open(rig.song().join("files")).unwrap();
    let put = |samples: &[f32], channels| {
        moss_media_files::write_wav(&path, samples, 48_000.0, channels, Format::Float32).unwrap();
        FileHash(store.put_file(&path).unwrap().0)
    };
    let mono = put(&vec![0.5; 96_000], 1);
    let (other, state) = match stereo {
        Some(pair) => (put(&pair.repeat(96_000), 2), FileState::Ready),
        None => (FileHash([73; 32]), FileState::Missing),
    };
    let recording = |file| NewRecording {
        file,
        frames: 96_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    rig.edit(|e| {
        let track = e.add_track(TrackKind::Audio, "Voice", None)?;
        let first = e.add_recording(track, recording(mono), mono_at, mono_at, "Mono")?;
        let second = e.add_recording(track, recording(other), other_at, other_at, "Other")?;
        e.pack_takes(&[first, second])
    })
    .unwrap();
    rig.until(
        "the mono recording has peaks and the other is ready or missing",
        |s| s.peaks(mono).is_some() && s.file_state(other) == state,
    );
    let mut d = ActionRunner::new("Band");
    d.look(&rig, &Pointing::default());
    (d, rig)
}

#[test]
fn a_comp_waveform_reads_up_to_a_missing_take() {
    let (mut d, mut rig) = comp_for_waveform(4 * BEAT, 8 * BEAT, None);
    let what = json!({"kind":"waveform","region":"r1","from":"2.3","to":"3"});
    let answer = read(&mut d, &mut rig, what);
    assert_eq!(answer["stereo"], false);
    assert_eq!(answer["columns"], json!(["at", "low", "high"]));
    assert_eq!(answer["rows"][0], json!(["2.3", 0.5, 0.5]));

    let across = json!({"kind":"waveform","region":"r1","from":"2.3","to":"3.2"});
    let error = d.read(&mut rig, &Pointing::default(), across).unwrap_err();
    assert!(!error.is_early);
    assert_eq!(
        error.text,
        "read waveform: Wait for the recording to arrive or choose another region."
    );
}

#[test]
fn a_comp_waveform_reads_from_the_end_of_a_missing_take() {
    let (mut d, mut rig) = comp_for_waveform(8 * BEAT, 4 * BEAT, None);
    let what = json!({"kind":"waveform","region":"r1","from":"3","to":"3.3"});
    let answer = read(&mut d, &mut rig, what);
    assert_eq!(answer["rows"][0], json!(["3", 0.5, 0.5]));
}

#[test]
fn a_comp_waveform_shows_silence_in_a_gap_before_a_missing_take() {
    let (mut d, mut rig) = comp_for_waveform(4 * BEAT, 12 * BEAT, None);
    let what = json!({"kind":"waveform","region":"r1","from":"3","to":"4"});
    let answer = read(&mut d, &mut rig, what);
    let rows = answer["rows"].as_array().unwrap();
    assert_eq!(rows[0], json!(["3", 0.0, 0.0]));
    assert!(rows.iter().all(|row| row[1] == 0.0 && row[2] == 0.0));
}

#[test]
fn a_comp_waveform_keeps_stereo_columns_outside_the_stereo_take() {
    let (mut d, mut rig) = comp_for_waveform(4 * BEAT, 8 * BEAT, Some([0.25, -0.25]));
    let what = json!({"kind":"waveform","region":"r1","from":"2.3","to":"3"});
    let answer = read(&mut d, &mut rig, what);
    assert_eq!(answer["stereo"], true);
    assert_eq!(
        answer["columns"],
        json!(["at", "left_low", "left_high", "right_low", "right_high"])
    );
    assert_eq!(answer["rows"][0], json!(["2.3", 0.5, 0.5, 0.5, 0.5]));
}

#[test]
fn the_same_sound_on_both_sides_is_told_once_and_notes_have_no_waveform() {
    let (mut d, mut rig) = prepare();
    // Clicks on straight eighth notes, and takes of them.
    for region in ["r3", "r4"] {
        let what = json!({"kind":"waveform","region":region});
        let answer = read(&mut d, &mut rig, what);
        assert_eq!(answer["stereo"], false, "{region}");
        assert_eq!(answer["columns"], json!(["at", "low", "high"]));
        let rows = answer["rows"].as_array().unwrap().iter();
        let loud = rows.filter(|row| row[2].as_f64().unwrap() > 0.6);
        assert!(loud.count() >= 8, "{region}: {answer}");
    }
    let what = json!({"kind":"waveform","region":"r1"});
    let error = d.read(&mut rig, &Pointing::default(), what).unwrap_err();
    assert_eq!(
        error.text,
        "read waveform: r1 is MIDI. Use kind region for its notes."
    );
}
