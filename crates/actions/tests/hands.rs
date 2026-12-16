//! Edits as sent by agents, including what the next read or edit sees.
#[path = "../../session/tests/support.rs"]
mod support;

use moss_actions::{Desk, Outcome, Pointing, Problem, Request};
use moss_model::TICKS_PER_QUARTER as BEAT;
use serde_json::{Value, json};
use support::Rig;

fn perform(d: &mut Desk, r: &mut Rig, actions: Value) -> Result<Value, Problem> {
    let req: Request = serde_json::from_value(json!({"label":"Edit","actions":actions})).unwrap();
    for _ in 0..2000 {
        match d.perform(r, &Pointing::default(), &req)? {
            Outcome::Done(answer) => return Ok(answer["done"].clone()),
            Outcome::NotYet(_) => r.tick(),
        };
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("analysis did not finish")
}
fn refused(d: &mut Desk, r: &mut Rig, action: Value, words: &[&str]) {
    let before = r.project().clone();
    let error = perform(d, r, json!([action])).unwrap_err().text;
    assert_eq!(r.project(), &before);
    for w in words {
        assert!(error.contains(w), "{error} lacks {w}");
    }
}
fn keys() -> (Desk, Rig) {
    let mut d = Desk::new("Agent");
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
    moss_media::write_wav(&path, &samples, 48000., 1, moss_session::Format::Float32).unwrap();
    path
}
fn audio() -> (Desk, Rig) {
    let mut r = Rig::new("Anna");
    let path = click_file(&r, "Hits.wav", &[360, 30500, 61500, 98600]);
    r.import_audio(&path, None, 0).unwrap();
    r.until("analysis", |s| {
        s.project().clips().any(|c| {
            s.analysis(s.project().recording(c.source).unwrap().file)
                .is_some()
        })
    });
    let mut d = Desk::new("Agent");
    d.look(&r, &Pointing::default());
    (d, r)
}
/// Parallel recordings of one pass, as one import of several files.
fn microphones(hits: &[&[usize]]) -> (Desk, Rig) {
    let (mut d, mut r) = (Desk::new("Agent"), Rig::new("Anna"));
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
                {"do":"edit_take","region":id,"comp":3,"delete":true},
                {"do":"edit_take","region":id,"take":2,"delete":true},
                {"do":"unpack_takes","regions":id,"new_tracks":new_tracks}
            ]),
        )
        .unwrap();
        assert_eq!(a[2]["regions"].as_array().unwrap().len(), 2);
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
    let result = (0..2000)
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
    let flex = |d: &mut Desk, r: &mut Rig, id: &str| {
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
    assert!(modes.eq([Some(moss_model::FlexMode::Polyphonic); 2]));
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
        &mut Desk::new("Agent"),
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
    let mut d = Desk::new("Agent");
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
