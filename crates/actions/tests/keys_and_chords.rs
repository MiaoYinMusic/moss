//! The key signatures and chords of the song: how agents set and read them, and what
//! else knows of them.

#[path = "../../project-session/tests/support.rs"]
mod support;

use std::sync::Arc;

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request, Undo};
use moss_project_model::{FlexMode, SourceId, TICKS_PER_QUARTER as BEAT, TrackKind};
use serde_json::{Value, json};
use support::Rig;

fn send(d: &mut ActionRunner, r: &mut Rig, actions: Value) -> Result<Value, Problem> {
    let request = Request::parse(json!({"label":"Write Harmony","actions":actions}))?;
    for () in support::attempts() {
        match d.perform(r, &Pointing::default(), &request)? {
            Outcome::Done(answer) => return Ok(answer),
            Outcome::NotYet(_) => r.tick(),
        };
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("analysis did not finish")
}

fn one(d: &mut ActionRunner, r: &mut Rig, action: Value) -> Value {
    let answer = send(d, r, json!([action])).unwrap();
    answer["done"][0].clone()
}

/// What an agent does not get, and that nothing has changed.
fn refused(d: &mut ActionRunner, r: &mut Rig, action: Value, words: &[&str]) {
    let before = r.editor().document().clone();
    let error = send(d, r, json!([action])).unwrap_err().text;
    assert_eq!(r.editor().document(), &before);
    for word in words {
        assert!(error.contains(word), "{error} lacks {word}");
    }
}

fn read(d: &mut ActionRunner, r: &mut Rig, what: Value) -> Value {
    d.read(r, &Pointing::default(), what).unwrap()
}

fn song() -> (ActionRunner, Rig) {
    (ActionRunner::new("Band"), Rig::new("Mo"))
}

#[test]
fn a_song_has_no_key_until_somebody_sets_one() {
    let (mut d, mut r) = song();
    let look = d.look(&r, &Pointing::default());
    assert!(look.get("keys").is_none() && look.get("chords").is_none());
    assert_eq!(
        read(&mut d, &mut r, json!({"kind":"keys"}))["items"],
        json!([])
    );

    // Also C major is a key that one can choose.
    let answer = one(&mut d, &mut r, json!({"do":"set_key","at":"1","key":"C"}));
    assert_eq!(answer, json!({"do":"set_key","at":"1","key":"C"}));
    assert_eq!(
        d.look(&r, &Pointing::default())["keys"],
        json!([["1", "C"]])
    );
    one(
        &mut d,
        &mut r,
        json!({"do":"set_key","at":"9","key":"Eb major"}),
    );
    let answer = one(
        &mut d,
        &mut r,
        json!({"do":"set_key","at":"1","key":"A minor"}),
    );
    assert_eq!(answer, json!({"do":"set_key","at":"1","key":"Am","to":"9"}));
    let keys = json!([["1", "Am"], ["9", "Eb"]]);
    assert_eq!(d.look(&r, &Pointing::default())["keys"], keys);
    assert_eq!(read(&mut d, &mut r, json!({"kind":"keys"}))["items"], keys);

    one(
        &mut d,
        &mut r,
        json!({"do":"edit_change","kind":"key","at":"9","to":"5"}),
    );
    let removed = one(
        &mut d,
        &mut r,
        json!({"do":"set_key","at":"5","key":"remove"}),
    );
    assert_eq!(removed, json!({"do":"set_key","at":"5","key":"Am"}));
}

#[test]
fn refused_keys_say_what_to_do() {
    let (mut d, mut r) = song();
    for (action, words) in [
        (
            json!({"at":"1","key":"G# major"}),
            &["G# major", "Bb major", "remove"][..],
        ),
        (json!({"at":"1","key":"remove"}), &["another key at 1"]),
        (
            json!({"at":"5","key":"remove"}),
            &["No key change at 5", "Read keys"],
        ),
        (
            json!({"at":"5","key":"D","transpose_chords":true}),
            &["Nobody has set a key at 5", "First set_key"],
        ),
    ] {
        let mut action = action;
        action["do"] = json!("set_key");
        refused(&mut d, &mut r, action, words);
    }
    let nowhere = json!({"do":"edit_change","kind":"key","at":"3","delete":true});
    refused(&mut d, &mut r, nowhere, &["key at 3", "No change here"]);
    let names = |words| {
        let found = moss_actions::find(words).into_iter().take(1);
        found.map(|action| action.name).collect::<Vec<_>>()
    };
    for words in ["key signature", "调号", "请设置调号", "set the key"] {
        assert_eq!(names(words), ["set_key"], "{words}");
    }
    assert_eq!(names("写和弦"), ["write_chords"]);
}

#[test]
fn harmony_and_colours_follow_a_section_and_undo_together() {
    let (mut d, mut r) = song();
    let before = r.project().clone();
    let actions = json!([
        {"do":"add_section","name":"Intro","length":"1 bar"},
        {"do":"add_section","name":"Verse","length":"2 bars"},
        {"do":"set_section","section":"Verse","colour":"Purple"},
        {"do":"add_marker","name":"Entry","at":"2.3","as":"entry"},
        {"do":"set_marker","marker":"entry","colour":"#12ab34"},
        {"do":"write_chords","from":"2","to":"4","chords":[["2","Am7"],["2.3","D7/F#"],["3","Gmaj7"]]},
        {"do":"set_key","at":"2","key":"G major"},
        {"do":"move_sections","sections":["a2"],"before":"a1"}
    ]);
    let answer = send(&mut d, &mut r, actions).unwrap();
    assert_eq!(
        answer["done"][5],
        json!({"do":"write_chords","chords":3,"from":"2","to":"4"})
    );
    let p = r.project();
    assert_eq!(p.chord_at(2 * BEAT).unwrap().chord.to_string(), "D7/F#");
    assert_eq!(p.song_sections()[0].colour, Some(0x9874d9));
    let pointing = Pointing {
        sections: p.song_sections().iter().map(|s| s.id).collect(),
        chords: p.chords().iter().map(|c| c.id).collect(),
        markers: vec![p.markers()[0].id],
        ..Default::default()
    };
    let look = d.look(&r, &pointing);
    // Nobody has set a key for the intro, which stands behind the verse now.
    let keys = json!([["1", "G"], ["3", "not set"], ["4", "G"]]);
    assert_eq!(look["keys"], keys);
    assert_eq!(look["chords"], 3);
    let picked = &look["pointing"];
    assert_eq!(picked["sections"], json!(["a2", "a1"]));
    assert_eq!(picked["markers"], json!(["m1"]));
    assert_eq!(picked["chords"], json!(["h1", "h2", "h3"]));
    assert_eq!((&picked["from"], &picked["to"]), (&json!("1"), &json!("4")));
    assert_eq!(
        picked["summary"],
        "selected: 2 sections, 1 marker, 3 chords"
    );
    let sections = read(&mut d, &mut r, json!({"kind":"sections"}));
    assert_eq!(sections["items"][0]["chords"], "Am7 D7/F# | Gmaj7");
    assert_eq!(sections["items"][0]["colour"], "#9874D9");
    assert!(sections["items"][1].get("chords").is_none());
    let markers = read(&mut d, &mut r, json!({"kind":"markers"}));
    assert_eq!(markers["items"][0]["at"], "1.3");
    assert_eq!(markers["items"][0]["colour"], "#12AB34");
    let chords = read(&mut d, &mut r, json!({"kind":"chords","skip":1}));
    assert_eq!(
        chords["items"][0],
        json!({
            "id":"h2","at":"1.3","length":"2 beats","symbol":"D7/F#","notes":["F#","D","A","C"]
        })
    );
    assert_eq!(read(&mut d, &mut r, json!({"kind":"keys"}))["items"], keys);
    d.undo(&mut r, answer["step"].as_u64().unwrap()).unwrap();
    let after = r.project();
    assert_eq!(after.keys(), before.keys());
    assert_eq!(after.chords(), before.chords());
    assert_eq!(after.song_sections(), before.song_sections());
}

#[test]
fn section_chords_show_each_bar_including_holds_and_gaps() {
    let (mut d, mut r) = song();
    send(
        &mut d,
        &mut r,
        json!([
            {"do":"add_section","name":"Intro","length":"2 beats"},
            {"do":"add_section","name":"Verse","length":"18 beats"},
            {"do":"add_section","name":"Outro","length":"65 bars"},
            {"do":"write_chords","from":"1","to":"7","chords":[["1","C"],["3","N.C."],["4","G","1 beat"],["4.3","F"]]}
        ]),
    ).unwrap();
    let sections = read(&mut d, &mut r, json!({"kind":"sections"}));
    assert_eq!(sections["items"][0]["chords"], "C");
    assert_eq!(sections["items"][1]["chords"], "C | % | N.C. | G F | %");
    assert_eq!(
        sections["items"][2]["chords"],
        format!("F | {}…", "N.C. | ".repeat(63))
    );
}

#[test]
fn a_chord_keeps_its_name_and_covers_only_its_final_span() {
    let (mut d, mut r) = song();
    let actions = json!([
        {"do":"add_chord","at":"1","chord":"C","length":"2 bars","as":"first"},
        {"do":"add_chord","at":"4","chord":"Bbmaj7"},
        {"do":"set_chord","chord":"first","symbol":"Cm7","at":"3","length":"2 beats"},
        {"do":"set_key","at":"1","key":"C"},
        {"do":"set_key","at":"4","key":"Bb major"},
        {"do":"set_key","at":"3","key":"D","transpose_chords":true}
    ]);
    let answer = send(&mut d, &mut r, actions).unwrap();
    assert_eq!(answer["done"][0]["chord"], "h1");
    assert_eq!(answer["done"][2]["chord"], "h1");
    assert_eq!(
        answer["done"][5],
        json!({"do":"set_key","at":"3","key":"D","to":"4","chords_transposed":1})
    );
    assert!(r.project().chord_at(0).is_none());
    let chords = read(&mut d, &mut r, json!({"kind":"chords"}));
    assert_eq!(
        chords["items"][0],
        json!({
            "id":"h1","at":"3","symbol":"Dm7","length":"2 beats","notes":["D","F","A","C"]
        })
    );
    assert_eq!(chords["items"][1]["notes"], json!(["Bb", "D", "F", "A"]));
    let answer = send(
        &mut d,
        &mut r,
        json!([
            {"do":"set_key","at":"3","key":"remove","transpose_chords":true},
            {"do":"delete_chords","chords":["h2"]}
        ]),
    )
    .unwrap();
    assert_eq!(answer["done"][0]["key"], "C");
    assert_eq!(answer["done"][0]["chords_transposed"], 1);
    assert_eq!(r.project().chords().len(), 1);
    assert_eq!(r.project().chords()[0].chord.to_string(), "Cm7");
}

#[test]
fn copying_chords_replaces_gaps_and_cuts_both_edges_from_one_snapshot() {
    let (mut d, mut r) = song();
    let answer = send(&mut d, &mut r, json!([
        {"do":"add_chord","at":"1","chord":"C","length":"7 bars"},
        {"do":"write_chords","from":"1","chords":[["1","Dm","1 beat"],["1.3","G"],["2","N.C."],["2.3","F"]]},
        {"do":"copy_chords","from":"1.4","to":"2.4","at":"2","times":2},
        {"do":"delete_chords","from":"5","to":"7"}
    ])).unwrap();
    assert_eq!(answer["done"][1]["to"], "3");
    assert_eq!(
        answer["done"][2],
        json!({"do":"copy_chords","chords":4,"from":"2","to":"4"})
    );
    assert_eq!(answer["done"][3]["deleted"], 1);
    let found: Vec<_> = r
        .project()
        .chords()
        .iter()
        .map(|c| (c.start / BEAT, c.length / BEAT, c.chord.to_string()))
        .collect();
    assert_eq!(
        json!(found),
        json!([
            [0, 1, "Dm"],
            [2, 2, "G"],
            [4, 1, "G"],
            [7, 1, "F"],
            [8, 1, "G"],
            [11, 1, "F"],
            [12, 4, "C"],
            [24, 4, "C"]
        ])
    );
}

#[test]
fn bad_chords_and_colours_roll_back_the_request() {
    let (mut d, mut r) = song();
    for bad in [
        json!({"do":"write_chords","from":"1","chords":[["1","C"],["2","H13"]]}),
        json!({"do":"write_chords","from":"1","chords":[["1","G","2 bars"],["2","N.C."]]}),
        json!({"do":"set_marker","marker":"m1","colour":"grey"}),
        json!({"do":"delete_chords","from":"1","to":"2","chords":["h1"]}),
    ] {
        let before = r.editor().document().clone();
        let why = send(
            &mut d,
            &mut r,
            json!([
                {"do":"add_marker","at":"1","name":"Start"},
                {"do":"set_key","at":"1","key":"Am"},bad
            ]),
        )
        .unwrap_err();
        if bad["chords"][1][1] == "H13" {
            for word in ["H13", "Am7", "D7/F#", "Bbmaj7"] {
                assert!(why.text.contains(word), "{why}");
            }
        }
        assert_eq!(&before, r.editor().document());
    }
}

#[test]
fn chord_pages_keep_the_overview_short() {
    let (mut d, mut r) = song();
    send(
        &mut d,
        &mut r,
        json!([
            {"do":"add_chord","at":"1","chord":"C"},
            {"do":"copy_chords","from":"1","to":"2","at":"2","times":100},
            {"do":"add_section","name":"Verse","length":"1 bar"},
            {"do":"add_marker","at":"1","name":"Start"},
            {"do":"set_section","section":"a1","colour":"Blue"},
            {"do":"set_marker","marker":"m1","colour":"red"},
            {"do":"set_section","section":"a1","colour":"default"},
            {"do":"set_marker","marker":"m1","colour":"default"}
        ]),
    )
    .unwrap();
    let look = d.look(&r, &Pointing::default());
    assert_eq!(look["chords"], 101);
    let before = r.project().chords().to_vec();
    let again = send(
        &mut d,
        &mut r,
        json!([
            {"do":"copy_chords","from":"1","to":"2","at":"2","times":100}
        ]),
    )
    .unwrap();
    assert!(again.get("step").is_none());
    assert_eq!(r.project().chords(), before);
    for kind in ["markers", "sections"] {
        assert!(
            read(&mut d, &mut r, json!({"kind":kind}))["items"][0]
                .get("colour")
                .is_none()
        );
    }
    assert_eq!(read(&mut d, &mut r, json!({"kind":"chords"}))["more"], 1);
    let last = read(&mut d, &mut r, json!({"kind":"chords","skip":100}));
    assert_eq!(last["items"][0]["at"], "101");
    assert_eq!(last["more"], 0);
}

#[test]
fn history_and_undo_know_keys_and_chords_by_themselves() {
    let (mut d, mut r) = song();
    let step = |answer: Value| answer["step"].as_u64().unwrap();
    let first = step(
        send(
            &mut d,
            &mut r,
            json!([
                {"do":"set_key","at":"1","key":"Am"},
                {"do":"set_key","at":"9","key":"C"},
                {"do":"set_signature","at":"9","signature":"3/4"},
                {"do":"write_chords","from":"1","chords":[["1","Am"],["2","F"],["3","C"],["4","G"]]}
            ]),
        )
        .unwrap(),
    );
    let details = read(&mut d, &mut r, json!({"kind":"history","step":first}));
    assert_eq!(
        details["keys"],
        json!([{"at":"1","fields":["key_signature"]},{"at":"9","fields":["key_signature"]}])
    );
    assert_eq!(
        details["signatures"],
        json!([{"at":"9","fields":["signature"]}])
    );
    let ids: Vec<_> = (details["chords"].as_array().unwrap().iter())
        .map(|row| row["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ids, ["h1", "h2", "h3", "h4"]);

    // Somebody else goes on with two of them, so only the others can go.
    let mut other = ActionRunner::with_shared("Partner", d.shared());
    other.others(&mut r);
    send(
        &mut other,
        &mut r,
        json!([
            {"do":"set_chord","chord":"h2","symbol":"Fmaj7"},
            {"do":"set_key","at":"9","key":"G"}
        ]),
    )
    .unwrap();
    let error = d.undo(&mut r, first).unwrap_err().text;
    assert!(
        error.contains("key signature") || error.contains("the chord “Fmaj7”"),
        "{error}"
    );
    let part = Undo::parse(json!({"step":first,"partly":true})).unwrap();
    let answer = d.undo(&mut r, part).unwrap();
    let left = answer["left_out"].to_string();
    // The time signature of the same bar line stays with the key.
    for word in [
        "h2",
        "Fmaj7",
        "\"keys\"",
        "\"signatures\"",
        "the key signature",
    ] {
        assert!(left.contains(word), "{left} lacks {word}");
    }
    let look = d.look(&r, &Pointing::default());
    assert_eq!(look["keys"], json!([["9", "G"]]));
    let chords = read(&mut d, &mut r, json!({"kind":"chords"}));
    assert_eq!(chords["items"].as_array().unwrap().len(), 1, "{chords}");
    assert_eq!(chords["items"][0]["symbol"], "Fmaj7");
    // The one that undid it hears nothing of its own step, the other one does.
    let others = other.others(&mut r).unwrap();
    assert!(others.to_string().contains("Undo Part of"), "{others}");
}

#[test]
fn an_undone_key_is_not_set_again() {
    let (mut d, mut r) = song();
    let answer = send(&mut d, &mut r, json!([{"do":"set_key","at":"1","key":"C"}])).unwrap();
    d.undo(&mut r, answer["step"].as_u64().unwrap()).unwrap();
    let look = d.look(&r, &Pointing::default());
    assert!(look.get("keys").is_none(), "{look}");
}

fn add_keys(d: &mut ActionRunner, r: &mut Rig) -> SourceId {
    send(
        d,
        r,
        json!([
            {"do":"add_track","kind":"instrument","name":"Keys"},
            {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1.2","1/8",60,80]]}
        ]),
    )
    .unwrap();
    r.project()
        .clips()
        .find(|c| c.kind == TrackKind::Instrument)
        .unwrap()
        .source
}

#[test]
fn a_refused_request_restores_the_original_note_list() {
    let (mut d, mut r) = song();
    let keys = add_keys(&mut d, &mut r);
    let notes = r.project().notes(keys);
    assert_eq!(notes.len(), 1);
    let before = r.editor().document().clone();
    let error = send(
        &mut d,
        &mut r,
        json!([
            {"do":"change_notes","regions":"r1","choose":{"numbers":[1]},"pitch":"G4"},
            {"do":"set_key","at":"5","key":"remove"}
        ]),
    )
    .unwrap_err();
    assert_eq!(
        error.text,
        "action 2: set_key: No key change at 5. Read keys and choose an existing change."
    );
    assert_eq!(r.editor().document(), &before);
    assert!(Arc::ptr_eq(&r.project().notes(keys), &notes));
}

/// A recording r1 of one A, with Flex off.
fn recording() -> (ActionRunner, Rig) {
    let (mut d, mut r) = song();
    let path = r.folder().join("Melody.wav");
    let samples: Vec<_> = (0..144_000)
        .map(|i| {
            let t = i as f64 / 48000.;
            let envelope = ((t - 0.6).min(2. - t) * 80.).clamp(0., 1.);
            (0.4 * envelope * (std::f64::consts::TAU * t * 220.).sin()) as f32
        })
        .collect();
    moss_media_files::write_wav(
        &path,
        &samples,
        48000.,
        1,
        moss_project_session::Format::Float32,
    )
    .unwrap();
    r.import_audio(&path, None, 0).unwrap();
    r.until("the recording", |s| {
        s.project().clips().len() == 1 && s.jobs().is_empty()
    });
    d.look(&r, &Pointing::default());
    (d, r)
}

/// A recording r1 of one A, on a track with Flex Pitch.
fn melody() -> (ActionRunner, Rig) {
    let (mut d, mut r) = recording();
    one(
        &mut d,
        &mut r,
        json!({"do":"set_strip","track":"Melody","flex":"pitch"}),
    );
    (d, r)
}

#[test]
fn a_request_waiting_for_pitch_keeps_the_original_note_list() {
    let (mut d, mut r) = recording();
    let audio = r.project().clips().next().unwrap();
    let (track, source) = (audio.track, audio.source);
    let keys = add_keys(&mut d, &mut r);
    let notes = r.project().notes(keys);
    assert_eq!(notes.len(), 1);
    assert_eq!(r.project().track(track).unwrap().flex, None);
    assert!(r.pitches_for(source).is_none());
    let before = r.editor().document().clone();
    let request = Request::parse(json!({"label":"Tune Melody","actions":[
        {"do":"set_strip","track":"Melody","flex":"pitch"},
        {"do":"correct_pitch","region":"r1","scale":"Eb major"}
    ]}))
    .unwrap();
    for _ in 0..2 {
        assert_eq!(
            d.perform(&mut r, &Pointing::default(), &request).unwrap(),
            Outcome::NotYet(
                "action 2: correct_pitch: Moss is still looking for pitch notes in the recording."
                    .into()
            )
        );
        assert_eq!(r.editor().document(), &before);
        assert_eq!(r.project().track(track).unwrap().flex, None);
        assert!(Arc::ptr_eq(&r.project().notes(keys), &notes));
    }

    r.until("pitch notes", |s| s.pitches_for(source).is_some());
    let Outcome::Done(answer) = d.perform(&mut r, &Pointing::default(), &request).unwrap() else {
        panic!("pitch notes are ready");
    };
    assert!(answer["step"].is_u64());
    assert_eq!(
        answer["done"][1],
        json!({"do":"correct_pitch","notes":1,"strength":100.,"scale":"Eb major"})
    );
    assert_eq!(
        r.project().track(track).unwrap().flex,
        Some(FlexMode::Pitch)
    );
}

#[test]
fn pitch_correction_takes_the_key_of_the_song() {
    let (mut d, mut r) = melody();
    let correct = json!({"do":"correct_pitch","region":"r1"});
    let heard = |d: &mut ActionRunner, r: &mut Rig| {
        let pitches = read(d, r, json!({"kind":"pitches","region":"r1"}));
        pitches["items"][0]["pitch"].as_str().unwrap().to_owned()
    };
    let words = ["scale such as A minor", "Nobody has set the key"];
    refused(&mut d, &mut r, correct.clone(), &words);
    // The note lies behind the first beat, so a key at the start counts, and one behind
    // the note does not.
    one(&mut d, &mut r, json!({"do":"set_key","at":"3","key":"E"}));
    refused(&mut d, &mut r, correct.clone(), &["at 1.", words[0]]);
    one(&mut d, &mut r, json!({"do":"set_key","at":"1","key":"Am"}));
    let answer = one(&mut d, &mut r, correct.clone());
    assert_eq!(
        answer,
        json!({"do":"correct_pitch","notes":1,"strength":100.,"scale":"A minor","scale_from":"key of the song"})
    );
    assert_eq!(heard(&mut d, &mut r), "A2");
    // As the region transposes it, the A is already in the key.
    let actions = json!([
        {"do":"set_key","at":"1","key":"Eb"},
        {"do":"set_region","regions":"r1","transpose":1},
        correct
    ]);
    let answer = send(&mut d, &mut r, actions).unwrap();
    assert_eq!(answer["done"][2]["scale"], "Eb major");
    assert_eq!(heard(&mut d, &mut r), "A2");
    let actions = json!([{"do":"set_region","regions":"r1","transpose":0}, correct]);
    send(&mut d, &mut r, actions).unwrap();
    assert_eq!(heard(&mut d, &mut r), "A#2");
    // A scale that is given counts more.
    let given = json!({"do":"correct_pitch","region":"r1","scale":"Am"});
    let answer = one(&mut d, &mut r, given);
    assert_eq!(answer["scale"], "Am");
    assert!(answer.get("scale_from").is_none());
    assert_eq!(heard(&mut d, &mut r), "B2");
}

#[test]
fn scale_steps_take_the_key_of_the_song() {
    let (mut d, mut r) = melody();
    refused(
        &mut d,
        &mut r,
        json!({"do":"transpose","regions":"r1","semitones":2}),
        &["set_region", "transpose"],
    );
    let heard = |d: &mut ActionRunner, r: &mut Rig| {
        let pitches = read(d, r, json!({"kind":"pitches","region":"r1"}));
        pitches["items"][0]["pitch"].as_str().unwrap().to_owned()
    };
    let third = json!({"do":"transpose","regions":"r1","steps":2});
    refused(
        &mut d,
        &mut r,
        third.clone(),
        &["Nobody has set the key", "scale such as C major"],
    );
    one(&mut d, &mut r, json!({"do":"set_key","at":"1","key":"Am"}));
    let given = json!({"do":"correct_pitch","region":"r1","scale":"A minor"});
    one(&mut d, &mut r, given);
    assert_eq!(heard(&mut d, &mut r), "A2");
    let answer = one(&mut d, &mut r, third.clone());
    assert_eq!(answer["scale"], "A minor");
    assert_eq!(answer["scale_from"], "key of the song");
    assert_eq!(heard(&mut d, &mut r), "C3");
    // Two semitones higher the C is heard as D, and the third above it is F.
    let actions = json!([{"do":"set_region","regions":"r1","transpose":2}, third]);
    send(&mut d, &mut r, actions).unwrap();
    assert_eq!(heard(&mut d, &mut r), "D#3");
    // One answer cannot speak for two keys.
    one(&mut d, &mut r, json!({"do":"set_key","at":"1.3","key":"E"}));
    refused(&mut d, &mut r, third, &["The key changes at 1.3"]);
    for scale in ["Bb", "F#m"] {
        let answer = one(
            &mut d,
            &mut r,
            json!({"do":"transpose","regions":"r1","steps":1,"scale":scale}),
        );
        assert_eq!(answer["notes_moved"], 1);
    }
}
