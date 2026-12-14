//! Requests as an agent sends them, in JSON, to a project without a window that two
//! people share.

#[path = "../../session/tests/support.rs"]
mod support;

use moss_actions::{Desk, Outcome, Pointing, Problem, Request, all, find};
use moss_model::{ClipId, TICKS_PER_QUARTER, Ticks};
use moss_session::{Format, SharingStatus};
use serde_json::{Value, json};
use support::{Rig, until};

const BEAT: Ticks = TICKS_PER_QUARTER;

fn request(actions: Value) -> Request {
    serde_json::from_value(json!({ "label": "What the agent does", "actions": actions })).unwrap()
}

/// Carries it out, and waits for what has to be loaded.
fn perform(desk: &mut Desk, rig: &mut Rig, request: &Request) -> Result<Value, Problem> {
    for _ in 0..2_000 {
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
    moss_media::write_wav(&path, &samples, 48_000.0, 1, Format::Float32).unwrap();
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
    let mut bens = Desk::new("Claude");
    perform(
        &mut bens,
        &mut ben,
        &request(json!([eighths("Piano", "Theirs")])),
    )
    .unwrap();
    let mut desk = Desk::new("Claude");
    perform(
        &mut desk,
        &mut anna,
        &request(json!([eighths("Hats", "Hats")])),
    )
    .unwrap();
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
    let left = done["left_out"][0].as_str().unwrap();
    assert!(left.contains("“Theirs”: the notes belong to Ben"), "{left}");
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
    let mut desk = Desk::new("Claude");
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
    let mut desk = Desk::new("Codex");
    let mut add = request(json!([{ "do": "add_track", "kind": "audio", "name": "Voice" }]));
    add.id = Some("17".into());
    let first = perform(&mut desk, &mut anna, &add).unwrap();
    assert_eq!(perform(&mut desk, &mut anna, &add).unwrap(), first);
    assert_eq!(anna.project().tracks_in_order().len(), 1);
    // A person can have several agents, and Moss can be opened again.
    add.id = None;
    let second = perform(&mut Desk::new("Claude"), &mut anna, &add).unwrap();
    assert_ne!(first["step"], second["step"]);
}

#[test]
fn problems_tell_what_to_do() {
    let mut anna = Rig::new("Anna");
    let mut desk = Desk::new("Claude");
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
    assert_eq!(find("bass to kick drum")[0].name, "align");
    assert!(find("zzz").is_empty());
}
