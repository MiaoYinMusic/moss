//! Edits as sent by agents, including what the next read or edit sees.
#[path = "../../project-session/tests/support.rs"]
mod support;

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request};
use moss_project_model::{Automated, FlexPoint, TICKS_PER_QUARTER as BEAT};
use serde_json::{Value, json};
use support::Rig;

fn perform(d: &mut ActionRunner, r: &mut Rig, actions: Value) -> Result<Value, Problem> {
    let req: Request = serde_json::from_value(json!({"label":"Edit","actions":actions})).unwrap();
    for () in support::attempts() {
        match d.perform(r, &Pointing::default(), &req)? {
            Outcome::Done(answer) => return Ok(answer["done"].clone()),
            Outcome::NotYet(_) => r.tick(),
        };
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("analysis did not finish")
}
fn refused(d: &mut ActionRunner, r: &mut Rig, action: Value, words: &[&str]) {
    let before = r.project().clone();
    let error = perform(d, r, json!([action])).unwrap_err().text;
    assert_eq!(r.project(), &before);
    for w in words {
        assert!(error.contains(w), "{error} lacks {w}");
    }
}
fn keys() -> (ActionRunner, Rig) {
    let mut d = ActionRunner::new("Agent");
    let mut r = Rig::new("Anna");
    perform(&mut d,&mut r,json!([
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Keys"},
        {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1.2","1/8",60,80]]}
    ])).unwrap();
    (d, r)
}
fn click_file(r: &Rig, name: &str, hits: &[usize]) -> std::path::PathBuf {
    let mut samples = vec![0.0f32; 192000];
    for at in hits {
        for i in 0..1200 {
            samples[at + i] = (i as f32 * 0.3).sin() * (-(i as f32) / 200.).exp() * 0.8;
        }
    }
    let path = r.folder().join(name);
    moss_media_files::write_wav(
        &path,
        &samples,
        48000.,
        1,
        moss_project_session::Format::Float32,
    )
    .unwrap();
    path
}
fn audio() -> (ActionRunner, Rig) {
    let r = Rig::new("Anna");
    let path = click_file(&r, "Hits.wav", &[360, 30500, 61500, 98600]);
    analyzed_audio(r, &path)
}
fn analyzed_audio(mut r: Rig, path: &std::path::Path) -> (ActionRunner, Rig) {
    r.import_audio(path, None, 0).unwrap();
    r.until("analysis", |s| {
        s.project().clips().any(|c| {
            s.analysis(s.project().recording(c.source).unwrap().file)
                .is_some()
        })
    });
    let mut d = ActionRunner::new("Agent");
    d.look(&r, &Pointing::default());
    (d, r)
}
fn many_hits() -> (ActionRunner, Rig, Vec<i64>) {
    let r = Rig::new("Anna");
    let spacing = 4_800i64;
    let frames: Vec<_> = (1..=101).map(|hit| hit * spacing).collect();
    let mut samples = vec![0.0f32; 102 * spacing as usize];
    for &frame in &frames {
        samples[frame as usize] = 0.8;
    }
    let path = r.folder().join("Many Hits.wav");
    moss_media_files::write_wav(
        &path,
        &samples,
        48_000.,
        1,
        moss_project_session::Format::Float32,
    )
    .unwrap();
    let (d, r) = analyzed_audio(r, &path);
    (d, r, frames)
}
/// Parallel recordings of one pass, as one import of several files.
fn microphones(hits: &[&[usize]]) -> (ActionRunner, Rig) {
    let (mut d, mut r) = (ActionRunner::new("Agent"), Rig::new("Anna"));
    let paths: Vec<_> = (hits.iter().enumerate())
        .map(|(i, hits)| click_file(&r, &format!("Mic {i}.wav"), hits))
        .collect();
    let request = serde_json::from_value(json!({
        "label":"Import","actions":[{"do":"import_audio","paths":paths,"at":"1"}]
    }))
    .unwrap();
    let Outcome::Done(started) = d.perform(&mut r, &Pointing::default(), &request).unwrap() else {
        panic!("an import starts at once")
    };
    let job = started["job"].as_u64().unwrap();
    support::until([&mut r], "import", |[r]| {
        d.job(r, job).unwrap()["finished"] == true
    });
    r.until("analysis", |s| {
        s.project().clips().all(|c| {
            let file = s.project().recording(c.source).unwrap().file;
            s.analysis(file).is_some()
        })
    });
    d.look(&r, &Pointing::default());
    (d, r)
}
/// A MIDI region with a take of one note for each of these keys. The last one plays.
fn midi_takes(r: &mut Rig, keys: &[u8]) -> moss_project_model::ClipId {
    let bar = moss_project_model::TICKS_PER_WHOLE;
    let takes: Vec<_> = (keys.iter())
        .map(|&key| moss_project_model::NewMidiTake {
            start: 0,
            end: bar,
            notes: vec![moss_project_model::NewNote {
                hold: Default::default(),
                start: 0,
                length: bar / 4,
                key,
                velocity: 100,
            }],
            controls: Vec::new(),
            ..Default::default()
        })
        .collect();
    r.edit(|e| {
        let track = e.add_track(moss_project_model::TrackKind::Instrument, "Keys", None)?;
        e.record_midi_takes(track, None, &takes, Some(takes.len() - 1))
    })
    .unwrap()
}

#[test]
fn an_agent_reads_chooses_renames_and_deletes_takes_of_notes() {
    let (mut d, mut r) = (ActionRunner::new("Agent"), Rig::new("Anna"));
    let clip = midi_takes(&mut r, &[60, 62, 64]);
    let look = d.look(&r, &Pointing::default()).to_string();
    assert!(look.contains(r#""plays":"Take 3""#), "{look}");
    let read =
        |d: &mut ActionRunner, r: &mut Rig, what: Value| d.read(r, &Pointing::default(), what);
    let takes = json!({"kind":"takes","region":"r1"});
    let items = read(&mut d, &mut r, takes.clone()).unwrap()["items"].clone();
    let expected = json!({"take":2,"name":"Take 2","author":"Anna","chosen":false,"from":"1","to":"2","notes":1});
    assert_eq!(items[1], expected);
    assert_eq!(items[2]["chosen"], true);
    // It compares takes without a change of the song.
    let region = |take: Option<usize>| json!({"kind":"region","region":"r1","take":take});
    let one = read(&mut d, &mut r, region(Some(1))).unwrap();
    assert_eq!(
        (&one["take"], &one["events"][0][2]),
        (&json!(1), &json!("C3"))
    );
    assert!(one["remark"].is_string());
    let now = read(&mut d, &mut r, region(None)).unwrap();
    assert_eq!(now["events"][0][2], "E3");
    assert!(read(&mut d, &mut r, region(Some(4))).is_err());
    // A number still means the note that plays.
    let raise = json!({"do":"change_notes","regions":"r1","choose":{"numbers":[1]},"pitch":"F3"});
    perform(&mut d, &mut r, json!([raise])).unwrap();
    let played = |r: &Rig| {
        let project = r.project();
        project.notes(project.clip(clip).unwrap().source)[0].key
    };
    assert_eq!(played(&r), 65);

    let answers = json!([
        {"do":"edit_take","region":"r1","take":1,"name":"Soft"},
        {"do":"choose_take","region":"r1","take":1},
        {"do":"edit_take","region":"r1","take":2,"delete":true}
    ]);
    perform(&mut d, &mut r, answers).unwrap();
    assert_eq!(played(&r), 60);
    let items = read(&mut d, &mut r, takes).unwrap()["items"].clone();
    let names: Vec<_> = items
        .as_array()
        .unwrap()
        .iter()
        .map(|it| &it["name"])
        .collect();
    assert_eq!(names, ["Soft", "Take 3"]);
    for (wrong, why) in [
        (json!({"do":"comp","region":"r1","new":true}), "choose_take"),
        (
            json!({"do":"unpack_takes","regions":"r1","new_tracks":true}),
            "their own track",
        ),
    ] {
        refused(&mut d, &mut r, wrong, &[why]);
    }
    let flat = json!([{"do":"flatten_takes","regions":"r1"}]);
    perform(&mut d, &mut r, flat).unwrap();
    assert!(r.project().clip(clip).unwrap().chosen.is_none());
    assert_eq!(played(&r), 60);
}

#[test]
fn pack_clone_comp_and_unpack() {
    for new_tracks in [false, true] {
        let (mut d, mut r) = audio();
        let a = perform(
            &mut d,
            &mut r,
            json!([
                {"do":"copy_regions","regions":"r1","to":"1","times":2,"every":"1 beat"},
                {"do":"pack_takes","regions":"all","as":"voice"},
                {"do":"comp","region":"voice","new":true,"parts":[["1.2","1.3",1]]},
                {"do":"edit_take","region":"voice","comp":2,"name":"First"},
                {"do":"comp","region":"voice","new":true},
                {"do":"edit_take","region":"voice","take":2,"name":"Soft"}
            ]),
        )
        .unwrap();
        let id = &a[1]["region"];
        let q = json!({"kind":"takes","region":id});
        let read = d.read(&mut r, &Pointing::default(), q).unwrap();
        let items = &read["items"];
        assert_eq!(items[1]["name"], "Soft");
        assert_eq!(items[4]["name"], "First");
        assert_eq!(items[4]["parts"], items[5]["parts"]);
        assert_eq!(items[5]["chosen"], true);
        refused(
            &mut d,
            &mut r,
            json!({"do":"edit_take","region":id,"take":7,"delete":true}),
            &[id.as_str().unwrap(), "take"],
        );
        let a = perform(
            &mut d,
            &mut r,
            json!([
                {"do":"edit_take","region":id,"comp":1,"delete":true},
                {"do":"edit_take","region":id,"take":1,"delete":true},
                {"do":"edit_take","region":id,"comp":3,"delete":true},
                {"do":"unpack_takes","regions":id,"new_tracks":new_tracks}
            ]),
        )
        .unwrap();
        assert!(a[0].get("changed_comps").is_none());
        // The two copies keep the numbers the agent read before deleting comp 1.
        assert_eq!(a[1]["changed_comps"], json!([2, 3]));
        assert_eq!(a[3]["regions"].as_array().unwrap().len(), 2);
        assert_eq!(
            r.project().tracks_in_order().len(),
            if new_tracks { 2 } else { 1 }
        );
    }
}
#[test]
fn flex_hit_keeps_neighbours_and_can_be_moved_or_deleted_by_frame() {
    let (mut d, mut r) = audio();
    let q = json!({"kind":"flex","region":"r1"});
    let hits = d.read(&mut r, &Pointing::default(), q.clone()).unwrap()["hits"].clone();
    let frame = &hits[1]["frame"];
    assert!(frame.is_number(), "{hits}");
    let a = perform(
        &mut d,
        &mut r,
        json!([{"do":"flex_marker","region":"r1","hit":2,"to":"1.3"}]),
    )
    .unwrap();
    assert_eq!(a[0]["frame"], *frame);
    let moved = d.read(&mut r, &Pointing::default(), q).unwrap()["hits"].clone();
    assert_eq!(moved[1]["at"], "1.3");
    for i in [0, 2, 3] {
        assert_eq!(hits[i]["at"], moved[i]["at"]);
    }
    refused(
        &mut d,
        &mut r,
        json!({"do":"flex_marker","region":"r1","frame":frame,"to":"2"}),
        &["r1"],
    );
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"flex_marker","region":"r1","frame":frame,"to":"1.2"},
            {"do":"flex_marker","region":"r1","frame":frame,"delete":true}
        ]),
    )
    .unwrap();
    refused(
        &mut d,
        &mut r,
        json!({"do":"flex_marker","region":"r1","frame":frame,"delete":true}),
        &["r1"],
    );
}

#[test]
fn flex_hit_pages_continue_without_markers() {
    let (mut d, mut r, frames) = many_hits();
    let first = d
        .read(
            &mut r,
            &Pointing::default(),
            json!({"kind":"flex","region":"r1"}),
        )
        .unwrap();
    assert_eq!(first["items"], json!([]));
    assert_eq!(first["hits"].as_array().unwrap().len(), 100);
    assert_eq!(first["more"], 0);
    assert_eq!(first["more_hits"], 1);
    assert_eq!(first["skip"], 100);

    let last = d
        .read(
            &mut r,
            &Pointing::default(),
            json!({"kind":"flex","region":"r1","skip":first["skip"]}),
        )
        .unwrap();
    assert_eq!(last["items"], json!([]));
    assert_eq!(last["hits"].as_array().unwrap().len(), 1);
    assert_eq!(last["hits"][0]["hit"], 101);
    assert_eq!(last["hits"][0]["frame"], frames[100]);
    assert_eq!(last["more"], 0);
    assert_eq!(last["more_hits"], 0);
    assert!(last.get("skip").is_none());
}

#[test]
fn flex_shares_the_offset_when_either_list_ends() {
    let (mut d, mut r, frames) = many_hits();
    let clip = r.project().clips().next().unwrap().id;
    let points: Vec<_> = std::iter::once(0)
        .chain(frames.iter().copied())
        .map(|frame| FlexPoint::new(frame, frame))
        .collect();
    r.edit(|e| e.flex(clip, &points, "Add Flex Markers"))
        .unwrap();

    let q = json!({"kind":"flex","region":"r1"});
    let first = d.read(&mut r, &Pointing::default(), q.clone()).unwrap();
    assert_eq!(first["more"], 2);
    assert_eq!(first["more_hits"], 1);
    assert_eq!(first["skip"], 100);

    let markers = d
        .read(
            &mut r,
            &Pointing::default(),
            json!({"kind":"flex","region":"r1","skip":1}),
        )
        .unwrap();
    assert_eq!(markers["hits"].as_array().unwrap().len(), 100);
    assert_eq!(markers["more"], 1);
    assert_eq!(markers["more_hits"], 0);
    assert_eq!(markers["skip"], 101);

    r.edit(|e| e.delete_flex_markers(clip, &[0, frames[0]]))
        .unwrap();
    let hits = d.read(&mut r, &Pointing::default(), q).unwrap();
    assert_eq!(hits["items"].as_array().unwrap().len(), 100);
    assert_eq!(hits["more"], 0);
    assert_eq!(hits["more_hits"], 1);
    assert_eq!(hits["skip"], 100);
}

#[test]
fn cut_join_and_shorten_only_selected_pitches() {
    let (mut d, mut r) = keys();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"add_notes","region":"r1","notes":[["1","2 beats",60,90],["1","2 beats",65,90]]},
            {"do":"remove_overlaps","regions":"r1"},
            {"do":"split_notes","regions":"r1","choose":{"pitch":[60,60]},"parts":2},
            {"do":"split_notes","regions":"r1","at":["1.2","1.2.3"],"choose":{"pitch":[65,65]}}
        ]),
    )
    .unwrap();
    let read = d.read_region(&r, "r1", 0).unwrap();
    assert_eq!(read["events"].as_array().unwrap().len(), 7);
    perform(&mut d, &mut r, json!([{"do":"join_notes","regions":"r1"}])).unwrap();
    let notes = r
        .project()
        .notes(r.project().clips().next().unwrap().source);
    assert_eq!(notes.len(), 2);
    assert_eq!(
        notes.iter().find(|n| n.key == 60).unwrap().length,
        BEAT * 3 / 2
    );
    refused(
        &mut d,
        &mut r,
        json!({"do":"split_notes","regions":"r1","at":["1.4"]}),
        &["r1"],
    );
}
#[test]
fn nudge_keeps_chords_and_aliases_together() {
    let (mut d, mut r) = keys();
    let a = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"add_notes","region":"r1","notes":[["1.3","1/8",[60,64,67],80]]},
            {"do":"copy_regions","regions":"r1","alias":true,"to":"2"},
            {"do":"change_notes","regions":"all","by":"-1/8"}
        ]),
    )
    .unwrap();
    assert_eq!(a[2]["notes"], 4);
    let events = d.read_region(&r, "r2", 0).unwrap()["events"].clone();
    assert_eq!(events[0][0], "2.1.3");
    assert_eq!(events[3][0], "2.2.3");
    refused(
        &mut d,
        &mut r,
        json!({"do":"change_notes","regions":"r1","by":"-1 beat"}),
        &["r1"],
    );
}
#[test]
fn milliseconds_move_notes_regions_and_hits_across_a_tempo_change() {
    let (mut d, mut r) = audio();
    // A beat takes 500 ms in the first bar and 1000 ms after it.
    perform(&mut d, &mut r, json!([
        {"do":"set_tempo","at":"2","bpm":60},
        {"do":"add_track","kind":"instrument","name":"Keys"},
        {"do":"add_region","track":"Keys","at":"1.4","length":"4 bars","notes":[["1.4","250 ms",60,80],["2.2","250 ms",64,80]]}
    ]))
    .unwrap();
    let notes = |r: &Rig| {
        let p = r.project();
        let c = p.clips().find(|c| !p.notes(c.source).is_empty()).unwrap();
        let notes = p.notes(c.source);
        let notes = notes.iter().map(|n| (c.to_timeline(n.start), n.length));
        (c.start, notes.collect::<Vec<_>>())
    };
    let first = [(3 * BEAT, BEAT / 2), (5 * BEAT, BEAT / 4)];
    assert_eq!(notes(&r), (3 * BEAT, first.to_vec()));
    // Half a second on each side of the change. The notes keep their distance.
    for (by, moved) in [("1000 ms", BEAT * 3 / 2), ("-1000 ms", 0)] {
        let edit = json!({"do":"change_notes","regions":{"track":"Keys"},"by":by});
        perform(&mut d, &mut r, json!([edit])).unwrap();
        let moved = first.map(|(at, length)| (at + moved, length));
        assert_eq!(notes(&r), (3 * BEAT, moved.to_vec()), "{by}");
    }
    for (by, start) in [
        ("1000 ms", BEAT * 9 / 2),
        ("-750 ms", BEAT * 7 / 2),
        ("-250 ms", 3 * BEAT),
    ] {
        let edit = json!({"do":"move_regions","regions":{"track":"Keys"},"by":by});
        perform(&mut d, &mut r, json!([edit])).unwrap();
        assert_eq!(notes(&r).0, start, "{by}");
    }
    // The last hit is heard shortly after the change, and then before it.
    let q = json!({"kind":"flex","region":"r1"});
    let frame = d.read(&mut r, &Pointing::default(), q).unwrap()["hits"][3]["frame"].clone();
    let heard = |r: &Rig| {
        let p = r.project();
        let c = p.clips().find(|c| p.recording(c.source).is_some()).unwrap();
        let frame = p.flex(c.source).heard_at(frame.as_f64().unwrap());
        let tick = c.tick_of_frame(p.recording(c.source).unwrap(), frame);
        p.tempo().frames_at(tick) / 48.
    };
    let before = heard(&r);
    let edit = json!({"do":"flex_marker","region":"r1","hit":4,"by":"-100 ms"});
    perform(&mut d, &mut r, json!([edit])).unwrap();
    assert!(before > 2000. && heard(&r) < 2000., "{before}");
    assert!((before - heard(&r) - 100.).abs() < 0.1, "{}", heard(&r));
    for edit in [
        json!({"do":"quantize","regions":"r1","grid":"30 ms"}),
        json!({"do":"swing","regions":"r1","grid":"30 ms","amount":60}),
        json!({"do":"apply_groove","regions":"r1","from":"r2","grid":"30 ms"}),
    ] {
        refused(&mut d, &mut r, edit, &["30 ms", "no grid", "1/16"]);
    }
}

#[test]
fn stretch_midi_detaches_and_scales_controllers() {
    let (mut d, mut r) = keys();
    perform(&mut d,&mut r,json!([
        {"do":"write_controller","region":"r1","controller":"pedal","from":"1","to":"2","points":[["1.2",1]]},
        {"do":"copy_regions","regions":"r1","alias":true,"to":"3"},
        {"do":"stretch_midi","regions":"r2","length":"2 bars","left":true}
    ])).unwrap();
    let read = d.read_region(&r, "r2", 0).unwrap();
    assert_eq!(read["controller_events"][0][0], "2.3");
    assert_eq!(read["events"][0][1], "1 beat");
    assert_eq!(d.read_region(&r, "r1", 0).unwrap()["events"][0][0], "1.2");
    perform(
        &mut d,
        &mut r,
        json!([{"do":"stretch_midi","regions":"r2","ratio":0.5}]),
    )
    .unwrap();
    assert_eq!(d.read_region(&r, "r2", 0).unwrap()["events"][0][0], "2.2");
}
#[test]
fn insert_in_a_ramp_then_move_and_delete_one_change() {
    let (mut d, mut r) = keys();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"write_tempo","changes":[{"at":"1","bpm":100,"bend":0},{"at":"5","bpm":140}]},
            {"do":"set_tempo","at":"3","bpm":120}
        ]),
    )
    .unwrap();
    assert_eq!(r.project().tempo_points().nth(1).unwrap().bend, Some(0.));
    for kind in ["tempo", "signature"] {
        if kind == "signature" {
            perform(
                &mut d,
                &mut r,
                json!([{"do":"set_signature","at":"3","signature":"3/4"}]),
            )
            .unwrap();
        }
        perform(
            &mut d,
            &mut r,
            json!([{"do":"edit_change","kind":kind,"at":"3","to":"2"}]),
        )
        .unwrap();
        refused(
            &mut d,
            &mut r,
            json!({"do":"edit_change","kind":kind,"at":"3","delete":true}),
            &["3"],
        );
        perform(
            &mut d,
            &mut r,
            json!([{"do":"edit_change","kind":kind,"at":"2","delete":true}]),
        )
        .unwrap();
        refused(
            &mut d,
            &mut r,
            json!({"do":"edit_change","kind":kind,"at":"1","delete":true}),
            &["1"],
        );
    }
    assert_eq!(r.project().tempo_points().count(), 2);
    assert_eq!(r.project().bars().signatures().count(), 1);
}
#[test]
fn move_and_copy_keep_row_gaps_and_trim_only_when_requested() {
    let (mut d, mut r) = keys();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"add_track","kind":"instrument","name":"B"},
            {"do":"add_track","kind":"instrument","name":"C"},
            {"do":"add_track","kind":"instrument","name":"D"},
            {"do":"add_region","track":"C","at":"1","length":"1 bar"},
            {"do":"copy_regions","regions":"all","track":"B","to":"3"}
        ]),
    )
    .unwrap();
    let counts = |r: &Rig| {
        r.project()
            .tracks_in_order()
            .iter()
            .map(|t| r.project().clips_on(t.id).count())
            .collect::<Vec<_>>()
    };
    assert_eq!(counts(&r), [1, 1, 1, 1]);
    refused(
        &mut d,
        &mut r,
        json!({"do":"move_regions","regions":["r1","r2"],"track":"C"}),
        &["r2"],
    );
    perform(
        &mut d,
        &mut r,
        json!([{"do":"move_regions","regions":["r1","r2"],"track":"B","to":"3","overlap":"trim"}]),
    )
    .unwrap();
    assert_eq!(counts(&r), [0, 1, 0, 1]);
}

#[test]
fn moving_with_automation() {
    let (mut d, mut r) = keys();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"move_regions","regions":"r1","to":"2"},
            {"do":"add_region","track":"Keys","at":"4","length":"1 beat"},
            {"do":"add_track","kind":"bus","name":"Room"},
            {"do":"add_send","track":"Keys","to":"Room","level_db":-18},
            {"do":"write_automation","target":{"track":"Keys","control":"volume"},
                "from":"1","to":"4","points":[["1",-6],["2",-6],["2.3",-24],["3",-12],["4",-12]]},
            {"do":"write_automation","target":{"send":"b1"},"from":"2.2","to":"2.4","hold":-9}
        ]),
    )
    .unwrap();
    let before = r.project().clone();
    let track = before.tracks_in_order()[0].id;
    let volume = Automated::Volume(track);
    let send = Automated::Level(before.sends(track)[0].id);
    for along in [false, true] {
        let mut action = json!({"do":"move_regions","regions":"r1","to":"4","overlap":"trim"});
        if along {
            action["automation"] = json!(true);
        }
        let request = serde_json::from_value(json!({"label":"Move","actions":[action]})).unwrap();
        let Outcome::Done(done) = d.perform(&mut r, &Pointing::default(), &request).unwrap() else {
            panic!("no analysis needed")
        };
        assert_eq!(done["done"][0]["deleted"], json!(["r2"]));
        assert!(done["done"][0].get("left_out").is_none());
        let joined = volume.motion().between(-6., -12., 0.5);
        for (lane, old, new) in [(volume, joined, -24.), (send, -18., -9.)] {
            if along {
                let curve = r.project().curve(lane).unwrap();
                assert!((curve.at((6 * BEAT) as f64) - old).abs() < 1e-8);
                assert!((curve.at((14 * BEAT) as f64) - new).abs() < 1e-8);
            } else {
                assert_eq!(r.project().points(lane), before.points(lane));
            }
        }
        d.undo(&mut r, done["step"].as_u64().unwrap()).unwrap();
        assert_eq!(r.project(), &before);
    }
}

#[test]
fn copy_regions_leaves_a_matching_curve_alone_by_default() {
    let (mut d, mut r) = keys();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"add_track","kind":"instrument","name":"Pad"},
            {"do":"write_automation","target":{"track":"Keys","control":"volume"},
                "from":"1","to":"2","points":[["1",-6],["1.3",-24]]},
            {"do":"write_automation","target":{"track":"Pad","control":"volume"},
                "from":"3","to":"4","points":[["3",-9],["3.3",-12]]}
        ]),
    )
    .unwrap();
    let tracks = r.project().tracks_in_order();
    let keys = Automated::Volume(tracks[0].id);
    let pad = Automated::Volume(tracks[1].id);
    let source = r.project().points(keys);
    let destination = r.project().points(pad);
    let level = |r: &Rig| r.project().curve(pad).unwrap().at((10 * BEAT) as f64);
    let mut copy = json!({"do":"copy_regions","regions":"r1","track":"Pad","to":"3"});
    perform(&mut d, &mut r, json!([copy])).unwrap();
    assert_eq!(r.project().clips().len(), 2);
    assert_eq!(r.project().points(keys), source);
    assert_eq!(r.project().points(pad), destination);
    assert!((level(&r) + 12.).abs() < 1e-8);

    copy["automation"] = json!(true);
    perform(&mut d, &mut r, json!([copy])).unwrap();
    assert_eq!(r.project().points(keys), source);
    assert_ne!(r.project().points(pad), destination);
    assert!((level(&r) + 24.).abs() < 1e-8);
}

#[test]
fn copies_take_the_automation_along() {
    let (mut d, mut r) = keys();
    let source = r.project().clips().next().unwrap().source;
    let a = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"add_effect","track":"Keys","effect":"Compressor","as":"first"},
            {"do":"write_automation","target":{"slot":"first","knob":"Threshold"},
                "from":"1","to":"2","points":[["1",-30],["1.3",-24]],"keep_last":true},
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Pad"},
            {"do":"add_effect","track":"Pad","effect":"Compressor","knobs":{"Threshold":-20}}
        ]),
    )
    .unwrap();
    let keys = json!({"kind":"automation","track":"Keys"});
    let old = d.read(&mut r, &Pointing::default(), keys.clone()).unwrap();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"set_effect","slot":a[3]["slot"],"knobs":{"Threshold":-12}},
            {"do":"copy_regions","regions":"r1","track":"Pad","to":"3","times":3,
                "every":"2 bars","alias":true,"automation":true}
        ]),
    )
    .unwrap();
    assert_eq!(r.project().clips().len(), 4);
    assert!(r.project().clips().all(|c| c.source == source));
    assert_eq!(d.read(&mut r, &Pointing::default(), keys).unwrap(), old);
    let query = json!({"kind":"automation","track":"Pad"});
    let read = d.read(&mut r, &Pointing::default(), query).unwrap();
    let points = read["items"].as_array().unwrap();
    let at = |bar: &str| {
        let p = points.iter().rfind(|p| p["at"] == bar).unwrap();
        assert_eq!(p["target"]["knob"], "Threshold");
        p["value"].as_f64().unwrap()
    };
    assert_eq!(points[0]["value"], -12.);
    for (start, middle, end) in [("3", "3.3", "4"), ("5", "5.3", "6"), ("7", "7.3", "8")] {
        assert_eq!(at(start), -30.);
        assert_eq!(at(middle), -24.);
        assert_eq!(at(end), -12.);
    }
}

#[test]
fn automation_that_cannot_go_along_is_named() {
    let (mut d, mut r) = keys();
    let a = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"add_effect","track":"Keys","effect":"Compressor","as":"press"},
            {"do":"write_automation","target":{"slot":"press","knob":"Threshold"},
                "from":"1","to":"2","line":[-30,-10]},
            {"do":"add_track","kind":"instrument","name":"Pad"}
        ]),
    )
    .unwrap();
    let query = json!({"kind":"automation","track":"Keys"});
    let old = d.read(&mut r, &Pointing::default(), query.clone()).unwrap();
    let edit = json!([
        {"do":"copy_regions","regions":"r1","track":"Pad","to":"5","automation":false},
        {"do":"move_regions","regions":"r1","track":"Pad","to":"3","automation":true}
    ]);
    let done = perform(&mut d, &mut r, edit).unwrap();
    assert!(done[0].get("left_out").is_none());
    assert_eq!(done[1]["tracks"], json!([a[2]["track"]]));
    let pad = r.project().tracks_in_order()[1].id;
    assert!(r.project().clips_on(pad).any(|c| c.start == 8 * BEAT));
    assert_eq!(d.read(&mut r, &Pointing::default(), query).unwrap(), old);
    let left = done[1]["left_out"].as_array().unwrap();
    assert_eq!(left.len(), 1);
    let slot = a[0]["slot"].as_str().unwrap();
    assert_eq!(left[0]["automation"], format!("Threshold of {slot}"));
    assert_eq!(
        left[0]["reason"],
        "The new track has no such control, its value there is not known, or it belongs to somebody else."
    );
}

#[test]
fn parallel_imports_can_be_gathered_without_collapsing_a_normal_move() {
    let (mut d, mut r) = audio();
    let a = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"add_track","name":"Other","kind":"audio"},
            {"do":"copy_regions","regions":"r1","track":"Other","to":"1"},
            {"do":"pack_takes","track":"Other","regions":["r1","r2"],"as":"folder"},
            {"do":"comp","region":"folder","new":true}
        ]),
    )
    .unwrap();
    let id = &a[2]["region"];
    assert_eq!(a[2]["takes"], 2);
    let items = d
        .read(
            &mut r,
            &Pointing::default(),
            json!({"kind":"takes","region":id}),
        )
        .unwrap();
    assert_eq!(items["items"][2]["chosen"], true);
    assert_eq!(r.project().clips().len(), 1);
}

#[test]
fn bulk_notes_leave_audio_untouched_and_do_not_double_cut_aliases() {
    let (mut d, mut r) = audio();
    let a=perform(&mut d,&mut r,json!([
        {"do":"add_track","kind":"instrument","name":"Keys"},
        {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1","1 beat",60,100]]},
        {"do":"copy_regions","regions":"r2","to":"3","alias":true},
        {"do":"split_notes","regions":"all","parts":3},
        {"do":"stretch_midi","regions":"all","ratio":1.25}
    ])).unwrap();
    assert_eq!(a[3]["added"], 2);
    assert_eq!(a[3]["shared_notes_counted_once"], 1);
    for i in [3, 4] {
        assert_eq!(a[i]["left_out"][0]["region"], "r1");
    }
}

#[test]
fn trimming_under_a_copy_reports_both_remaining_pieces() {
    let (mut d, mut r) = keys();
    let a = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"add_region","track":"Keys","at":"3","length":"1 beat"},
            {"do":"copy_regions","regions":"r2","to":"1.2","overlap":"trim"}
        ]),
    )
    .unwrap();
    assert_eq!(a[1]["trimmed"], json!(["r1"]));
    assert_eq!(a[1]["split_off"].as_array().unwrap().len(), 1);
    assert_eq!(r.project().clips().len(), 4);
}

#[test]
fn repeated_paste_counts_one_pass_and_loop_ends_stop_at_the_next_region() {
    let (mut d, mut r) = keys();
    let a = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"add_region","track":"Keys","at":"5","length":"1 bar"},
            {"do":"set_region","regions":"r1","loop_until":"9"},
            {"do":"set_region","regions":"r1","loop_until":"next"},
            {"do":"copy_regions","regions":"r1","to":"2","times":2}
        ]),
    )
    .unwrap();
    assert_eq!(a[1]["loop_until"]["r1"], "5");
    assert_eq!(a[3]["at"], json!(["2", "3"]));
}

#[test]
fn setting_many_regions_refreshes_once_and_one_undo_restores_them() {
    use moss_project_model::{FileHash, LOOP_REFRESHES, Loop, NewRecording, TrackKind};

    let (mut d, mut r) = keys();
    perform(
        &mut d,
        &mut r,
        json!([{"do":"copy_regions","regions":"r1","to":"4","times":62,"every":"3 bars","alias":true}]),
    )
    .unwrap();
    r.edit(|e| {
        let track = e.add_track(TrackKind::Audio, "Voice", None)?;
        let recording = NewRecording {
            file: FileHash([1; 32]),
            frames: 48_000,
            beat_zero: 0,
            bpm: None,
            follow_tempo: false,
        };
        e.add_recording(track, recording, 0, 0, "Voice")
    })
    .unwrap();
    let before = r.project().clone();
    assert_eq!(before.clips().len(), 64);

    for settings in [
        json!({"name":"Verse"}),
        json!({"mute":true}),
        json!({"loop_until":"next"}),
        json!({"gain_db":-3}),
        json!({"name":"Verse","mute":true,"loop_until":"next","gain_db":-3}),
    ] {
        let mut action = settings.clone();
        action["do"] = json!("set_region");
        action["regions"] = json!("all");
        let req =
            serde_json::from_value(json!({"label":"Set regions","actions":[action]})).unwrap();
        LOOP_REFRESHES.set(0);
        let Outcome::Done(answer) = d.perform(&mut r, &Pointing::default(), &req).unwrap() else {
            panic!("simple settings do not require analysis");
        };
        assert_eq!(LOOP_REFRESHES.get(), 1, "{settings}");
        let done = &answer["done"][0];
        assert_eq!(done["regions"].as_array().unwrap().len(), 64);
        assert!(done.get("left_out").is_none());
        if settings.get("gain_db").is_some() {
            assert_eq!(
                done["gain_not_heard"]["regions"].as_array().unwrap().len(),
                63
            );
        }
        for c in r.project().clips() {
            let old = before.clip(c.id).unwrap();
            assert_eq!(
                c.name.as_str(),
                settings["name"].as_str().unwrap_or(&old.name)
            );
            assert_eq!(c.muted, settings["mute"].as_bool().unwrap_or(old.muted));
            assert_eq!(
                c.gain_db,
                settings["gain_db"].as_f64().unwrap_or(old.gain_db)
            );
            let looped = settings
                .get("loop_until")
                .map_or(old.looped, |_| Loop::UntilNext);
            assert_eq!(c.looped, looped);
            if looped == Loop::UntilNext && c.kind == TrackKind::Instrument {
                assert!(!c.is_open_ended);
            }
        }
        d.undo(&mut r, answer["step"].as_u64().unwrap()).unwrap();
        assert_eq!(r.project(), &before);
    }
}

#[test]
fn bulk_loop_settings_leave_out_whole_regions_in_order() {
    use moss_project_model::LOOP_REFRESHES;

    let (mut d, mut r) = keys();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"add_region","track":"Keys","at":"2","length":"1 bar","name":"Second"},
            {"do":"add_region","track":"Keys","at":"5","length":"2 bars","name":"Third"},
            {"do":"add_region","track":"Keys","at":"6","length":"1 bar","name":"Fourth"},
            {"do":"add_region","track":"Keys","at":"8","length":"2 bars","name":"Fifth"}
        ]),
    )
    .unwrap();
    let before = r.project().clone();
    let no_room = "no room to loop. Move the next region or shorten this one";
    let too_early = "choose a loop end after the region";
    refused(
        &mut d,
        &mut r,
        json!({"do":"set_region","regions":["r2","r3"],"loop_until":"9","name":"Loop"}),
        &["r3", no_room],
    );
    refused(
        &mut d,
        &mut r,
        json!({"do":"set_region","regions":"r5","loop_until":"9"}),
        &["r5", too_early],
    );

    LOOP_REFRESHES.set(0);
    let done = perform(
        &mut d,
        &mut r,
        json!([{"do":"set_region","regions":"all","loop_until":"9","name":"Loop","mute":true}]),
    )
    .unwrap();
    assert_eq!(LOOP_REFRESHES.get(), 1);
    assert_eq!(done[0]["regions"], json!(["r2", "r4"]));
    assert_eq!(done[0]["loop_until"], json!({"r2":"5","r4":"8"}));
    assert_eq!(
        done[0]["left_out"],
        json!([
            {"region":"r1","name":"Keys","reason":no_room,"owner":null},
            {"region":"r3","name":"Third","reason":no_room,"owner":null},
            {"region":"r5","name":"Fifth","reason":too_early,"owner":null}
        ])
    );
    for c in r.project().clips() {
        let old = before.clip(c.id).unwrap();
        if ["Second", "Fourth"].contains(&old.name.as_str()) {
            assert_eq!(c.name, "Loop");
            assert!(c.muted);
        } else {
            assert_eq!(c, old);
        }
    }

    let before = r.project().clone();
    LOOP_REFRESHES.set(0);
    let done = perform(
        &mut d,
        &mut r,
        json!([{"do":"set_region","regions":{"from":"8","to":"9"},"loop_until":"9","name":"Loop"}]),
    )
    .unwrap();
    assert_eq!(LOOP_REFRESHES.get(), 0);
    assert_eq!(done[0]["regions"], json!([]));
    assert_eq!(done[0]["left_out"][0]["region"], "r5");
    assert_eq!(done[0]["left_out"][0]["reason"], too_early);
    assert_eq!(r.project(), &before);
}

#[test]
fn a_loop_finds_the_next_region_without_going_through_the_song() {
    use moss_project_model::CLIP_VISITS;

    let (mut d, mut r) = keys();
    let looks = |d: &mut ActionRunner, r: &mut Rig, action| {
        CLIP_VISITS.set(0);
        perform(d, r, json!([action])).unwrap();
        CLIP_VISITS.get()
    };
    let copies = json!({"do":"copy_regions","regions":"r1","to":"4","times":199,"every":"3 bars","alias":true});
    perform(&mut d, &mut r, json!([copies])).unwrap();
    assert_eq!(r.project().clips().len(), 200);
    let renamed = looks(
        &mut d,
        &mut r,
        json!({"do":"set_region","regions":"all","name":"Verse"}),
    );
    let looped = looks(
        &mut d,
        &mut r,
        json!({"do":"set_region","regions":"all","loop_until":"2000"}),
    );
    assert!(
        looped < renamed + 4 * 200,
        "{looped} looks for the loops, {renamed} for the names"
    );
    let project = r.project();
    assert!(project.clips().all(|c| {
        let next = project
            .clips()
            .map(|o| o.start)
            .filter(|start| *start > c.start)
            .min();
        c.repeats_until == next.unwrap_or(1999 * 4 * BEAT)
    }));
}

#[test]
fn manual_flex_reports_and_updates_the_other_locked_microphone() {
    let (mut d, mut r) = audio();
    let done=perform(&mut d,&mut r,json!([
        {"do":"add_track","name":"Room","kind":"audio"},
        {"do":"copy_regions","regions":"r1","track":"Room","to":"1"},
        {"do":"add_group","name":"Pair","tracks":["t1","Room"],"settings":{"quantize_locked":true}},
        {"do":"flex_marker","region":"r1","hit":2,"to":"1.3"}
    ])).unwrap();
    assert_eq!(done[3]["moved_with"], json!(["r2"]));
    let read = d
        .read(
            &mut r,
            &Pointing::default(),
            json!({"kind":"flex","region":"r2"}),
        )
        .unwrap();
    assert_eq!(read["hits"][1]["at"], "1.3");
    assert!(
        read["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["frame"] == done[3]["frame"])
    );
}

#[test]
fn incompatible_gain_is_left_out_of_bulk_packing() {
    let (mut d, mut r) = audio();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"copy_regions","regions":"r1","to":"1.2","times":2,"every":"1 beat"},
            {"do":"set_region","regions":"r3","gain_db":-3}
        ]),
    )
    .unwrap();
    refused(
        &mut d,
        &mut r,
        json!({"do":"pack_takes","regions":["r1","r2","r3"]}),
        &["r3", "gain_db", "r1"],
    );
    let done = perform(&mut d, &mut r, json!([{"do":"pack_takes","regions":"all"}])).unwrap();
    assert_eq!(done[0]["left_out"][0]["region"], "r3");
    assert_eq!(done[0]["takes"], 2);
}

#[test]
fn midi_import_keeps_the_requested_offset_from_the_bar_line() {
    let (mut d, mut r) = keys();
    let path = r.folder().join("Pickup.mid");
    let clip = r.project().clips().next().unwrap().id;
    r.export_midi_file(&[clip], &path).unwrap();
    let request = serde_json::from_value(json!({
        "label":"Import a pickup",
        "actions":[{"do":"import_midi","path":path,"at":"2.2"}]
    }))
    .unwrap();
    let Outcome::Done(answer) = d.perform(&mut r, &Pointing::default(), &request).unwrap() else {
        panic!("import should queue a job")
    };
    let job = answer["job"].as_u64().unwrap();
    let result = support::attempts()
        .find_map(|_| {
            r.tick();
            let result = d.job(&mut r, job).unwrap();
            if result["finished"] == true {
                return Some(result);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            None
        })
        .expect("MIDI job finished");
    assert!(result["error"].is_null(), "{result}");
    let id = result["result"]["regions"][0].as_str().unwrap();
    // The first note in the file is one beat after its origin.
    assert_eq!(d.read_region(&r, id, 0).unwrap()["events"][0][0], "2.3");
}

#[test]
fn action_legato_carries_the_last_chord_to_the_region_end() {
    let (mut d, mut r) = keys();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"add_notes","region":"r1","notes":[["1.3","1/8",[61,65],90]]},
            {"do":"legato","regions":"r1"}
        ]),
    )
    .unwrap();
    let events = d.read_region(&r, "r1", 0).unwrap()["events"].clone();
    assert_eq!(events[0][1], "1 beat");
    assert_eq!(events[1][1], "2 beats");
    assert_eq!(events[2][1], "2 beats");
}

#[test]
fn split_positions_in_different_aliases_reach_the_shared_note_once() {
    let (mut d, mut r) = keys();
    let a = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"copy_regions","regions":"r1","alias":true,"to":"2"},
            {"do":"split_notes","regions":["r1","r2"],"at":["1.2.1.121","2.2.1.121","2.2.2"]}
        ]),
    )
    .unwrap();
    assert_eq!(a[1]["added"], 2);
    assert_eq!(a[1]["notes"], 1);
    assert_eq!(
        d.read_region(&r, "r2", 0).unwrap()["events"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn the_halves_of_a_split_are_edited_as_one() {
    let halves = |second: &str| {
        let (mut d, mut r) = keys();
        let a = json!([
            {"do":"add_region","track":"Keys","at":"3","length":"2 bars","notes":[
                ["3","7 beats",60,80],[second,"1/8",60,70],["4.3","1/8",60,90]
            ]},
            {"do":"split_regions","regions":"r2","at":["4"]}
        ]);
        perform(&mut d, &mut r, a).unwrap();
        (d, r)
    };
    let eighths = |r: &Rig| -> Vec<_> {
        let notes = r
            .project()
            .notes(r.project().clips().last().unwrap().source);
        notes.iter().map(|n| n.length * 2 / BEAT).collect()
    };
    // The long note of the first half runs into those of the second one.
    for (second, regions, expected) in [
        ("3.4", json!(["r3", "r2"]), [6, 1, 1]),
        ("4.2", json!(["r3", "r2"]), [10, 1, 1]),
        ("4.2", json!(["r2"]), [14, 1, 1]),
        ("4.2", json!(["r3"]), [14, 1, 1]),
    ] {
        let (mut d, mut r) = halves(second);
        let action = json!([{"do":"remove_overlaps","regions":regions}]);
        let a = perform(&mut d, &mut r, action).unwrap();
        assert_eq!(eighths(&r), expected, "{second} {a}");
    }
    // Each half keeps a note of its own. One with nothing to join is no mistake.
    let (mut d, mut r) = halves("3.4");
    let join = json!({"do":"join_notes","regions":["r2","r3"]});
    let a = perform(&mut d, &mut r, json!([join])).unwrap();
    assert_eq!(a[0]["regions"], json!(["r2", "r3"]));
    assert_eq!((&a[0]["notes"], &a[0]["removed"]), (&json!(3), &json!(1)));
    assert_eq!(eighths(&r), [14, 1]);
    refused(&mut d, &mut r, join, &["r2", "same pitch"]);
}

#[test]
fn packed_regions_are_listed_by_take_number() {
    let (mut d, mut r) = audio();
    // The copy was made later and lies earlier.
    let a = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"move_regions","regions":"r1","to":"3"},
            {"do":"set_region","regions":"r1","name":"First"},
            {"do":"copy_regions","regions":"r1","to":"2"},
            {"do":"pack_takes","regions":["r2","r1"],"as":"folder"},
            {"do":"comp","region":"folder","new":true,"parts":[["3","4",1]]}
        ]),
    )
    .unwrap();
    assert_eq!(a[3]["packed"], json!(["r1", "r2"]));
    let q = json!({"kind":"takes","region":a[3]["region"]});
    let takes = d.read(&mut r, &Pointing::default(), q).unwrap()["items"].clone();
    assert_eq!(takes[0]["name"], "First");
    assert_eq!(takes[0]["from"], "3");
}

#[test]
fn a_late_microphone_moves_the_hit_of_its_whole_group() {
    let late = [360, 30600, 61600, 98700];
    let (mut d, mut r) = microphones(&[&[360, 30500, 61500, 98600], &late]);
    perform(&mut d,&mut r,json!([
        {"do":"add_group","name":"Kit","tracks":["t1","t2"],"settings":{"quantize_locked":true}},
        {"do":"quantize","regions":"r1","grid":"1/8"},
        {"do":"set_strip","tracks":["t1","t2"],"flex":"polyphonic"}
    ]))
    .unwrap();
    let flex = |d: &mut ActionRunner, r: &mut Rig, id: &str| {
        let q = json!({"kind":"flex","region":id});
        d.read(r, &Pointing::default(), q).unwrap()
    };
    let before = r.project().clone();
    let first = flex(&mut d, &mut r, "r1")["hits"].clone();
    assert_eq!(first, flex(&mut d, &mut r, "r2")["hits"]);
    let request = serde_json::from_value(json!({
        "label":"Earlier","actions":[{"do":"flex_marker","region":"r2","hit":2,"by":"-58 ticks"}]
    }))
    .unwrap();
    let Outcome::Done(done) = d.perform(&mut r, &Pointing::default(), &request).unwrap() else {
        panic!("the analysis is there")
    };
    assert_eq!(done["done"][0]["from"], "1.2.3");
    assert_eq!(done["done"][0]["at"], "1.2.2.183");
    assert_eq!(done["done"][0]["moved_with"], json!(["r1"]));
    let moved = flex(&mut d, &mut r, "r1");
    assert_eq!(moved["items"], flex(&mut d, &mut r, "r2")["items"]);
    assert_eq!(moved["hits"][1]["at"], "1.2.2.183");
    assert_eq!(moved["hits"][2], first[2]);
    // Who moves one hit by hand has chosen how the tracks sound.
    let modes = r.project().tracks_in_order().into_iter().map(|t| t.flex);
    assert!(modes.eq([Some(moss_project_model::FlexMode::Polyphonic); 2]));
    d.undo(&mut r, done["step"].as_u64().unwrap()).unwrap();
    assert_eq!(r.project(), &before);
}

#[test]
fn a_signature_moves_to_the_bar_that_it_then_starts() {
    for to in ["3", "8", "9"] {
        let (mut d, mut r) = keys();
        let a = perform(
            &mut d,
            &mut r,
            json!([
                {"do":"set_signature","at":"5","signature":"3/4"},
                {"do":"edit_change","kind":"signature","at":"5","to":to}
            ]),
        )
        .unwrap();
        assert_eq!(a[1]["to"], to);
        let read = d
            .read(&mut r, &Pointing::default(), json!({"kind":"signatures"}))
            .unwrap();
        assert_eq!(read["items"], json!([["1", "4/4"], [to, "3/4"]]));
    }
}

#[test]
fn a_stack_is_no_destination_for_a_move() {
    let (mut d, mut r) = keys();
    perform(
        &mut d,
        &mut r,
        json!([{"do":"create_track_stack","tracks":["Keys"],"kind":"folder","name":"Stack"}]),
    )
    .unwrap();
    refused(
        &mut d,
        &mut r,
        json!({"do":"move_regions","regions":"r1","track":"Stack","to":"3"}),
        &["inside"],
    );
    let a = perform(
        &mut d,
        &mut r,
        json!([{"do":"copy_regions","regions":"r1","track":"Stack","to":"3"}]),
    )
    .unwrap();
    assert_eq!(a[0]["tracks"], json!(["t1"]));
}

#[test]
fn trimming_spares_the_notes_of_others_and_ignores_their_loops() {
    let mut ben = Rig::new("Ben");
    ben.add_instrument("Organ");
    perform(
        &mut ActionRunner::new("Agent"),
        &mut ben,
        json!([
            {"do":"add_region","track":"Organ","at":"1","length":"1 bar","notes":[["1","1 beat",60,80]]},
            {"do":"set_region","regions":"r1","loop_until":"next"}
        ]),
    )
    .unwrap();
    let changes = ben.edit(|e| Ok(e.take_outgoing())).unwrap();
    let mut anna = Rig::new("Anna");
    anna.edit(|e| e.receive((1..).zip(changes))).unwrap();
    let mut d = ActionRunner::new("Agent");
    d.look(&anna, &Pointing::default());
    let a = perform(
        &mut d,
        &mut anna,
        json!([
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Mine"},
            {"do":"add_region","track":"Mine","at":"5","length":"1 bar"},
            {"do":"move_regions","regions":"r2","track":"Organ","overlap":"trim"},
            {"do":"move_regions","regions":"r2","to":"9","overlap":"trim"}
        ]),
    )
    .unwrap();
    // Only its loop follows the next region.
    for i in [2, 3] {
        assert_eq!(a[i]["trimmed"], json!([]));
    }
    refused(
        &mut d,
        &mut anna,
        json!({"do":"move_regions","regions":"r2","to":"1.3","overlap":"trim"}),
        &["r1", "owner", "layer"],
    );
}

/// Copies that overlap each other, in one request and one after the other.
#[test]
fn every_copy_meets_the_one_before_it() {
    for overlap in ["trim", "crossfade"] {
        for audio_region in [true, false] {
            let heard = |at_once: bool| {
                let (mut d, mut r) = if audio_region { audio() } else { keys() };
                let ask = |to: &str, times| {
                    json!({"do":"copy_regions","regions":"r1","to":to,"every":"3 beats",
                        "times":times,"overlap":overlap})
                };
                if !audio_region {
                    let longer = json!([{"do":"trim_region","region":"r1","to":"3"}]);
                    perform(&mut d, &mut r, longer).unwrap();
                }
                let request = match at_once {
                    true => json!([ask("3", 3)]),
                    false => json!([ask("3", 1), ask("3.4", 1), ask("4.3", 1)]),
                };
                let answer = perform(&mut d, &mut r, request).unwrap();
                let mut clips: Vec<_> = r.project().clips().cloned().collect();
                clips.sort_by_key(|c| (c.start, c.id));
                let clips: Vec<_> = (clips.iter())
                    .map(|c| (c.start, c.end(), c.source_start, c.fade_out_ms, c.fade_type))
                    .collect();
                (answer, clips)
            };
            let (answer, together) = heard(true);
            assert_eq!(together, heard(false).1, "{overlap} {answer}");
            assert!(
                together.windows(2).all(|c| c[0].1 <= c[1].0),
                "{together:?}"
            );
        }
    }
}

#[test]
fn a_crossfade_answers_the_place_that_was_asked_for() {
    let (mut d, mut r) = audio();
    let request = json!([
        {"do":"copy_regions","regions":"r1","to":"2.3","overlap":"crossfade"},
        {"do":"move_regions","regions":"r2","to":"2","overlap":"crossfade"}
    ]);
    let a = perform(&mut d, &mut r, request).unwrap();
    // They meet in the middle of the overlap, so both are shorter now.
    assert_eq!(
        (&a[0]["at"], &a[0]["trimmed"]),
        (&json!(["2.3"]), &json!(["r1", "r2"]))
    );
    // Moved further to the left, only the first one loses more.
    assert_eq!(
        (&a[1]["at"], &a[1]["trimmed"]),
        (&json!(["2"]), &json!(["r1", "r2"]))
    );
    assert_eq!(a[1]["regions"], json!(["r2"]));
}

#[test]
fn check_names_the_recording_that_is_heard_in_an_overlap() {
    let (mut d, mut r) = audio();
    let track = r.project().clips().next().unwrap().track;
    let mut overlaps = |r: &mut Rig| {
        let check = d.read(r, &Pointing::default(), json!({"kind":"check"}));
        check.unwrap()["overlaps"]["rows"].clone()
    };
    let mut other = ActionRunner::new("Other");
    other.look(&r, &Pointing::default());
    let request = json!([
        {"do":"copy_regions","regions":"r1","to":"1.2"},
        {"do":"move_regions","regions":"r1","to":"5"},
        {"do":"move_regions","regions":"r1","to":"1","overlap":"trim"},
        {"do":"trim_region","region":"r2","from":"1.2"}
    ]);
    perform(&mut other, &mut r, request).unwrap();
    let heard = |r: &Rig| -> Vec<_> {
        let spans = r.project().audio_spans(track);
        spans.iter().map(|s| (s.start, s.end)).collect()
    };
    assert_eq!(heard(&r), [(0, BEAT), (BEAT, 9 * BEAT)]);
    assert_eq!(overlaps(&mut r), json!([["r2", "r1", "1.2", "3"]]));
    // From the same start, the one that was put there last is heard, not the newer one.
    let request = json!([
        {"do":"move_regions","regions":"r2","to":"1"},
        {"do":"move_regions","regions":"r1","to":"5"},
        {"do":"move_regions","regions":"r1","to":"1"}
    ]);
    perform(&mut other, &mut r, request).unwrap();
    assert_eq!(overlaps(&mut r), json!([["r1", "r2", "1", "3"]]));
}

#[test]
fn a_note_that_is_held_into_a_region_is_listed_there() {
    let (mut d, mut r) = keys();
    let a = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Pad"},
            {"do":"add_region","track":"Pad","at":"1","length":"4 bars",
                "notes":[["1.1.3","3 bars","C3",96],["1.3","1/4","E3",80],["4","1/4","G3",70]]},
            {"do":"split_regions","regions":"r2","at":["2","3"]}
        ]),
    )
    .unwrap();
    let [middle, last] = [0, 1].map(|i| a[2]["regions"][i + 1].clone());
    let mut read = |r: &mut Rig, id: &Value| {
        let query = json!({"kind":"region","region":id});
        d.read(r, &Pointing::default(), query).unwrap()
    };
    let held = json!([["1.1.3", "12 beats", "C3", 96]]);
    let shown = read(&mut r, &middle);
    assert_eq!((&shown["notes"], &shown["events"]), (&json!(0), &json!([])));
    assert_eq!(shown["rings_in"], held);
    assert_eq!(read(&mut r, &last)["rings_in"], held);
    assert!(read(&mut r, &json!("r2")).get("rings_in").is_none());

    // The error says where the note can be changed, and by its numbers it can.
    let louder = |regions: &Value, choose: Value| json!({"do":"change_notes","regions":regions,"choose":choose,"velocity":100});
    let name = middle.as_str().unwrap();
    for edit in [
        louder(&middle, json!({})),
        json!({"do":"quantize","regions":middle,"choose":{"pitch":"C3"},"grid":"1/8"}),
    ] {
        refused(
            &mut d,
            &mut r,
            edit,
            &["no notes match", name, "r2", "1.1.3"],
        );
    }
    perform(
        &mut d,
        &mut r,
        json!([louder(&json!("r2"), json!({"pitch":"C3"}))]),
    )
    .unwrap();

    // Without the region that shows the beginning, the left edge has to go there.
    perform(
        &mut d,
        &mut r,
        json!([{"do":"delete_regions","regions":"r2"}]),
    )
    .unwrap();
    let words = [name, "trim_region", "1.1.3"];
    refused(&mut d, &mut r, louder(&middle, json!({})), &words);
    let trim = json!({"do":"trim_region","region":middle,"from":"1.1.3"});
    perform(
        &mut d,
        &mut r,
        json!([trim, louder(&middle, json!({"pitch":"C3"}))]),
    )
    .unwrap();
}

#[test]
fn what_read_takes_lists_can_be_written_back() {
    let (mut d, mut r) = audio();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"copy_regions","regions":"r1","to":"1"},
            {"do":"pack_takes","regions":["r1","r2"],"as":"folder"},
            {"do":"comp","region":"folder","parts":[["1","1.3",1],["1.3","2.2",2],["2.2","3",1]]},
            {"do":"trim_region","region":"folder","from":"1.2","to":"2"}
        ]),
    )
    .unwrap();
    let id = {
        let clip = r.project().clips().next().unwrap();
        assert_eq!(clip.start, BEAT);
        d.look(&r, &Pointing::default())["tracks"][0]["regions"][0]["id"].clone()
    };
    let takes = |d: &mut ActionRunner, r: &mut Rig| {
        let query = json!({"kind":"takes","region":id});
        d.read(r, &Pointing::default(), query).unwrap()["items"].clone()
    };
    let rows = takes(&mut d, &mut r);
    assert_eq!(
        (&rows[0]["from"], &rows[0]["to"]),
        (&json!("1.2"), &json!("2"))
    );
    let parts = rows[2]["parts"].clone();
    assert_eq!(parts, json!([["1.2", "1.3", 1], ["1.3", "2", 2]]));
    let mut edit = json!({"do":"comp","region":id,"parts":parts,"new":true});
    perform(&mut d, &mut r, json!([edit])).unwrap();
    assert_eq!(takes(&mut d, &mut r)[3]["parts"], parts);

    edit["parts"] = json!([["1.2", "1.3", 1], ["1.3", "2.2", 2]]);
    refused(&mut d, &mut r, edit, &["part 2", "1.3", "2.2", "1.2 to 2"]);

    // A take that is not seen at all keeps its number.
    let edit = json!([
        {"do":"trim_region","region":id,"to":"3"},
        {"do":"copy_regions","regions":id,"to":"9","as":"other"},
        {"do":"flatten_takes","regions":"other"}
    ]);
    perform(&mut d, &mut r, edit).unwrap();
    assert_eq!(takes(&mut d, &mut r).as_array().unwrap().len(), 4);
}

#[test]
fn an_agent_reads_a_late_release_at_zero_and_can_give_it_an_attack() {
    let (mut d, mut r) = (ActionRunner::new("Agent"), Rig::new("Anna"));
    let clip = midi_takes(&mut r, &[50, 36]);
    let region = r.project().clip(clip).unwrap();
    let (track, source) = (region.track, region.source);
    r.edit(|e| {
        let mut tail = moss_project_model::NewNote::from(&e.project().notes(source)[0]);
        tail.key = 60;
        tail.velocity = 0;
        tail.length = BEAT / 8;
        tail.hold.from = Some(e.new_id());
        e.add_notes(source, &[tail])
    })
    .unwrap();
    d.look(&r, &Pointing::default());
    for (field, value) in [
        ("add_velocity", 10),
        ("scale_velocity", 50),
        ("velocity", 90),
    ] {
        let read = d
            .read(
                &mut r,
                &Pointing::default(),
                json!({"kind":"region","region":"r1"}),
            )
            .unwrap();
        assert_eq!(read["events"][1][3], 0);
        let heard = r.project().performance(track);
        assert_eq!(heard.notes.len(), 1);
        assert_eq!(heard.notes[0].key, 36);
        let action = json!({"do":"change_notes","regions":"r1",(field):value});
        perform(&mut d, &mut r, json!([action])).unwrap();
    }
    assert_eq!(r.project().performance(track).notes.len(), 2);
}

#[test]
fn too_many_copies_are_refused_before_the_first() {
    let (mut d, mut r) = keys();
    perform(
        &mut d,
        &mut r,
        json!([{"do":"copy_regions","regions":"r1","to":"2","times":131,"every":"1/16","alias":true}]),
    )
    .unwrap();
    let before = r.project().clone();
    assert_eq!(before.clips().len(), 132);
    r.edit(|e| Ok(e.take_outgoing())).unwrap();
    let copies = |times| json!([{"do":"copy_regions","regions":"all","to":"20","times":times,"every":"12 bars","alias":true}]);
    let error = perform(&mut d, &mut r, copies(500)).unwrap_err();
    assert_eq!(
        error.text,
        "action 1: copy_regions: Choose fewer regions or copies."
    );
    assert_eq!(r.project(), &before);
    assert!(r.editor().outgoing().is_empty());

    perform(&mut d, &mut r, copies(100)).unwrap();
    assert_eq!(r.project().clips().len(), 13_332);
}
