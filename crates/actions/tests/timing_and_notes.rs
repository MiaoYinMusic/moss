//! Edits as sent by agents, including what the next read or edit sees.
#[path = "../../project-session/tests/support.rs"]
mod support;

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request};
use moss_project_model::{FileHash, TICKS_PER_QUARTER as BEAT, TrackKind};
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
fn audio() -> (ActionRunner, Rig) {
    let mut r = Rig::new("Anna");
    let mut samples = vec![0.0f32; 192000];
    for at in [360, 30500, 61500, 98600] {
        for i in 0..1200 {
            samples[at + i] = (i as f32 * 0.3).sin() * (-(i as f32) / 200.).exp() * 0.8;
        }
    }
    let path = r.folder().join("Hits.wav");
    moss_media_files::write_wav(
        &path,
        &samples,
        48000.,
        1,
        moss_project_session::Format::Float32,
    )
    .unwrap();
    r.import_audio(&path, None, 0).unwrap();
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
#[test]
fn quantize_again_keeps_the_first_attack() {
    for first in [
        json!({"do":"quantize","regions":"r1","grid":"1/8","strength":50}),
        json!({"do":"swing","regions":"r1","grid":"1/8","amount":60}),
    ] {
        let (mut d, mut r) = audio();
        let original = d.read_region(&r, "r1", 0).unwrap()["events"].clone();
        assert_eq!(original.as_array().unwrap().len(), 4, "{original}");
        perform(&mut d, &mut r, json!([first])).unwrap();
        let half = d.read_region(&r, "r1", 0).unwrap()["events"].clone();
        assert_eq!(half.as_array().unwrap().len(), 4, "{half}");
        assert_ne!(half[0][0], "1");
        perform(
            &mut d,
            &mut r,
            json!([{"do":"quantize","regions":"r1","grid":"1/8"}]),
        )
        .unwrap();
        let full = d.read_region(&r, "r1", 0).unwrap()["events"].clone();
        assert_eq!(full[0], json!(["1", original[0][1]]));
        let c = r.project().clips().next().unwrap();
        let file = r.project().recording(c.source).unwrap().file;
        let frame = r.analysis(file).unwrap().transients[0].frame;
        assert_eq!(r.project().flex(c.source).heard_at(frame as f64), 0.);
    }
}

/// As Moss up to 0.2.14 has sliced it.
#[test]
fn a_hit_belongs_to_the_side_of_a_cut_where_it_is_loudest() {
    let mut r = Rig::new("Anna");
    let (whole, found) = r.import_growing_hits(&[27_024, 71_024]);
    let loudest = found.transients[1].loudest as i64;
    let slice = r.edit(|e| e.slice_clip(whole, &[loudest])).unwrap()[1];
    let p = r.project();
    let (first, _) = p.flex_edges(p.clip(slice).unwrap()).unwrap();
    assert!((found.transients[1].frame as i64) < first.frame && first.frame <= loudest);

    let mut d = ActionRunner::new("Agent");
    d.look(&r, &Pointing::default());
    for (region, frame) in [("r1", found.transients[0].frame as i64), ("r2", loudest)] {
        let question = json!({"kind":"flex","region":region});
        let flex = d.read(&mut r, &Pointing::default(), question).unwrap();
        assert_eq!(flex["hits"].as_array().unwrap().len(), 1, "{flex}");
        assert_eq!(flex["hits"][0]["frame"], frame, "{flex}");
    }
    let quantize = json!([{"do":"quantize","regions":"r2","grid":"1/4"}]);
    let done = perform(&mut d, &mut r, quantize).unwrap();
    assert_eq!(done[0]["hits_moved"], 1, "{done}");
}

#[test]
fn reversed_hits_are_inside_the_trim_in_play_order() {
    let (mut d, mut r) = audio();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"trim_region","region":"r1","to":"2"},
            {"do":"set_region","regions":"r1","reverse":true}
        ]),
    )
    .unwrap();
    let read = d.read_region(&r, "r1", 0).unwrap();
    let events = read["events"].as_array().unwrap();
    assert_eq!(events.len(), 3);
    assert!(
        events
            .iter()
            .all(|v| v[0].as_str().unwrap().starts_with('1')),
        "{read}"
    );
    assert!(events[0][0].as_str() < events[1][0].as_str());
}
#[test]
fn disabling_flex_restores_original_hits() {
    let (mut d, mut r) = audio();
    let old = d.read_region(&r, "r1", 0).unwrap();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"quantize","regions":"r1","grid":"1/8"},
            {"do":"set_strip","track":"t1","flex":"off"}
        ]),
    )
    .unwrap();
    assert_eq!(old["events"], d.read_region(&r, "r1", 0).unwrap()["events"]);
}
#[test]
fn relative_positions_count_the_actual_bars() {
    let (mut d, mut r) = keys();
    perform(&mut d,&mut r,json!([
        {"do":"set_signature","at":"2","signature":"7/8"},
        {"do":"add_region","track":"Keys","at":"1","length":"3 bars","relative":true,"notes":[["2.7","1/8",60,80]]},
        {"do":"add_notes","region":"r2","relative":true,"notes":[["2.2","1/8",62,80],["3","1/8",64,80]]},
        {"do":"add_region","track":"Keys","at":"1.2","length":"2 bars","relative":true,"notes":[["2.2","1/8",60,80]]}
    ])).unwrap();
    let events = d.read_region(&r, "r2", 0).unwrap()["events"].clone();
    assert_eq!(events[0][0], "2.2");
    assert_eq!(events[1][0], "2.7");
    assert_eq!(events[2][0], "3");
    assert_eq!(d.read_region(&r, "r3", 0).unwrap()["events"][0][0], "2.4");
}
#[test]
fn align_protects_its_reference() {
    let (mut d, mut r) = keys();
    perform(
        &mut d,
        &mut r,
        json!([{"do":"copy_regions","regions":"r1","to":"1.1.2","alias":true}]),
    )
    .unwrap();
    refused(
        &mut d,
        &mut r,
        json!({"do":"align","regions":"r2","to":"r1","within":"1/16"}),
        &["r1", "r2", "make_independent"],
    );
}
#[test]
fn align_interpolates_to_fixed_edges() {
    let (mut d, mut r) = keys();
    perform(&mut d,&mut r,json!([
        {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1","1/8",60,80],["1.1.3","1/8",60,80],["1.3","1/8",60,80]]},
        {"do":"align","regions":"r2","to":"r1","within":"1/8"}
    ])).unwrap();
    let events = d.read_region(&r, "r2", 0).unwrap()["events"].clone();
    assert_eq!(events[0][0], "1");
    assert_eq!(events[1][0], "1.2");
    // 3/7 of the way from the match to the right edge.
    assert_eq!(events[2][0], "1.3.2.35.3125");
}
#[test]
fn milliseconds_are_a_tolerance_and_a_spacing_at_the_tempo_of_their_place() {
    let (mut d, mut r) = keys();
    // 60 ticks are 31 ms in the first bar and 63 ms after it.
    let a = perform(&mut d, &mut r, json!([
        {"do":"set_tempo","at":"2","bpm":60},
        {"do":"add_region","track":"Keys","at":"1","length":"2 bars","notes":[["1.2","1/8",60,80],["2.2","1/8",60,80]]},
        {"do":"add_region","track":"Keys","at":"1","length":"2 bars","notes":[["1.2.1.61","1/8",60,80],["2.2.1.61","1/8",60,80]]},
        {"do":"align","regions":"r3","to":"r2","within":"40 ms","strength":0},
        {"do":"align","regions":"r3","to":"r2","within":"70 ms","strength":0},
        {"do":"add_region","track":"Keys","at":"3","length":"1/16","drums":{"kick":"xxx"},"step":"62.5 ms"},
        {"do":"copy_regions","regions":"r4","every":"500 ms","times":2}
    ]))
    .unwrap();
    assert_eq!(
        [&a[3], &a[4]].map(|a| a["with_counterpart"].clone()),
        [1, 2]
    );
    let events = d.read_region(&r, "r4", 0).unwrap()["events"].clone();
    let at: Vec<_> = events.as_array().unwrap().iter().map(|e| &e[0]).collect();
    assert_eq!(at, ["3", "3.1.1.61", "3.1.1.121"]);
    assert_eq!(a[6]["at"], json!(["3.1.3", "3.2"]));
}
#[test]
fn conflicting_alias_edges_require_independent_notes() {
    for (trim, action) in [
        (
            json!({"from":"3.2"}),
            json!({"do":"change_speed","regions":"all","speed":"double"}),
        ),
        (json!({"to":"3.3"}), json!({"do":"legato","regions":"r1"})),
    ] {
        let (mut d, mut r) = keys();
        let mut cut = json!({"do":"trim_region","region":"r2"});
        cut.as_object_mut()
            .unwrap()
            .extend(trim.as_object().unwrap().clone());
        perform(
            &mut d,
            &mut r,
            json!([{"do":"copy_regions","regions":"r1","to":"3","alias":true},cut]),
        )
        .unwrap();
        refused(&mut d, &mut r, action, &["r1", "r2", "make_independent"]);
    }
}
#[test]
fn quantize_cannot_hide_a_note_in_the_muted_half() {
    let (mut d, mut r) = keys();
    let a = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"split_regions","regions":"r1","at":["1.3"]},
            {"do":"set_region","regions":"r2","mute":true},
            {"do":"quantize","regions":"r1","grid":"1/2"}
        ]),
    )
    .unwrap();
    assert_eq!(a[2]["could_not_move"], 1);
    assert_eq!(d.read_region(&r, "r1", 0).unwrap()["events"][0][0], "1.2");
}
#[test]
fn controller_moves_and_fixed_edges_are_counted() {
    let (mut d, mut r) = keys();
    let a=perform(&mut d,&mut r,json!([
        {"do":"trim_region","region":"r1","to":"1.1.3"},
        {"do":"write_controller","region":"r1","controller":1,"from":"1","to":"1.1.3","points":[["1.1.2",0.5],["1.1.2.121",1]]},
        {"do":"swing","regions":"r1","grid":"1/8","amount":75}
    ])).unwrap();
    assert_eq!(a[2]["could_not_move"], 1);
    assert_eq!(a[2]["controllers_moved"], 1);
    assert_eq!(
        d.read_region(&r, "r1", 0).unwrap()["controller_events"][1][0],
        "1.1.2.121"
    );
}

#[test]
fn joining_cannot_silence_the_other_region() {
    let (mut d, mut r) = keys();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"copy_regions","regions":"r1"},{"do":"set_region","regions":"r2","mute":true}
        ]),
    )
    .unwrap();
    refused(
        &mut d,
        &mut r,
        json!({"do":"join_regions","regions":["r1","r2"]}),
        &["unmute", "r2"],
    );
}
fn join_and_undo(d: &mut ActionRunner, r: &mut Rig) {
    let done = join_in_a_job(d, r, &json!([{"do":"join_regions","regions":["r1","r2"]}]));
    d.undo(r, done["result"]["step"].as_u64().unwrap()).unwrap();
    assert_eq!(r.project().clips().len(), 2);
}

/// One region is left.
fn join_in_a_job(d: &mut ActionRunner, r: &mut Rig, actions: &Value) -> Value {
    let request = json!({"label":"Join","actions":actions});
    let request = serde_json::from_value(request).unwrap();
    let Outcome::Done(answer) = d.perform(r, &Pointing::default(), &request).unwrap() else {
        panic!("the join should start at once")
    };
    let job = answer["job"].as_u64().unwrap();
    support::wait_for_message([&mut *r], "join", |[r]| {
        d.job(r, job).unwrap()["finished"] == true
    });
    let done = d.job(r, job).unwrap();
    assert!(done["error"].is_null(), "{done}");
    assert_eq!(r.project().clips().len(), 1);
    done
}

const NEEDS_LOOP: &str = "or one that repeats with Loop";

#[test]
fn one_looped_midi_region_joins_at_once() {
    let (mut d, mut r) = keys();
    let join = json!({"do":"join_regions","regions":"r1","as":"joined"});
    refused(&mut d, &mut r, join.clone(), &["r1:", NEEDS_LOOP]);
    let done = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"set_region","regions":"r1","loop_until":"3.3"},
            join,
            {"do":"transpose","regions":"joined","semitones":12}
        ]),
    )
    .unwrap();
    let region = done[1]["region"].as_str().unwrap();
    let read = d.read_region(&r, region, 0).unwrap();
    let starts = read["events"].as_array().unwrap().iter().map(|e| &e[0]);
    assert!(starts.eq(["1.2", "2.2", "3.2"]), "{read}");
    let mut clips = r.project().clips();
    assert_eq!(clips.next().unwrap().end(), 10 * BEAT);
    assert!(clips.next().is_none());
}

/// Otherwise the request would need a new recording, which cannot have MIDI in it.
#[test]
fn joining_all_regions_leaves_out_a_loop_that_is_alone_on_its_track() {
    let (mut d, mut r) = audio();
    let line = |at| {
        json!({"do":"add_region","track":"Keys","at":at,"length":"1 bar",
            "notes":[[format!("{at}.2"),"1/8",60,80]]})
    };
    let done = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"set_region","regions":"r1","loop_until":"4"},
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Keys"},
            line("1"),
            line("2"),
            {"do":"join_regions","regions":"all"}
        ]),
    )
    .unwrap();
    assert_eq!(done[4]["regions"].as_array().unwrap().len(), 1, "{done}");
    assert_eq!(done[4]["left_out"].as_array().unwrap().len(), 1, "{done}");
    assert_eq!(done[4]["left_out"][0]["region"], "r1");
    // It is meant if nothing else is there.
    let done = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"set_region","regions":{"track":"Keys"},"loop_until":"5"},
            {"do":"join_regions","regions":{"track":"Keys"}}
        ]),
    )
    .unwrap();
    assert!(done[1]["left_out"].is_null(), "{done}");
    let mut clips = r.project().clips();
    let keys = clips.find(|c| c.kind == TrackKind::Instrument).unwrap();
    assert_eq!(keys.end(), 16 * BEAT);
}

#[test]
fn one_looped_recording_joins_in_a_job() {
    let (mut d, mut r) = audio();
    let join = json!([{"do":"join_regions","regions":"r1"}]);
    refused(&mut d, &mut r, join[0].clone(), &["r1:", NEEDS_LOOP]);
    let looped = json!([{"do":"set_region","regions":"r1","loop_until":"4"}]);
    perform(&mut d, &mut r, looped).unwrap();
    let old = r.project().clips().next().unwrap().id;
    let done = join_in_a_job(&mut d, &mut r, &join);
    let new = r.project().clips().next().unwrap();
    assert_ne!(new.id, old);
    assert_eq!((new.start, new.end()), (0, 12 * BEAT));
    d.undo(&mut r, done["result"]["step"].as_u64().unwrap())
        .unwrap();
    assert_eq!(r.project().clips().next().unwrap().id, old);
}

#[test]
fn audio_join_needs_a_job_for_different_gains_loops_or_gaps() {
    let (mut d, mut r) = audio();
    perform(
        &mut d,
        &mut r,
        json!([{"do":"split_regions","regions":"r1","at":["2"]}]),
    )
    .unwrap();
    for changes in [
        json!([{"do":"set_region","regions":"r2","gain_db":-1}]),
        json!([{"do":"set_region","regions":"r2","gain_db":0,"loop_until":"4"}]),
        json!([
            {"do":"set_region","regions":"r2","loop_until":"off"},
            {"do":"move_regions","regions":"r2","by":"1 beat"}
        ]),
    ] {
        perform(&mut d, &mut r, changes).unwrap();
        join_and_undo(&mut d, &mut r);
    }
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"move_regions","regions":"r2","by":"-1 beat"},
            {"do":"join_regions","regions":["r1","r2"],"as":"joined"},
            {"do":"set_region","regions":"joined","gain_db":-3}
        ]),
    )
    .unwrap();
    assert_eq!(r.project().clips().len(), 1);
    assert_eq!(r.project().clips().next().unwrap().gain_db, -3.);
}
fn takes() -> (ActionRunner, Rig) {
    let mut r = Rig::new("Anna");
    r.edit(|e| {
        let t = e.add_track(TrackKind::Audio, "Vocal", None)?;
        e.record_takes(
            t,
            &moss_project_model::NewTakes {
                file: FileHash([18; 32]),
                frames: 192000,
                bpm: Default::default(),
                takes: vec![
                    moss_project_model::NewTake {
                        start: 0,
                        end: 4 * BEAT,
                        frame: 0.,
                    },
                    moss_project_model::NewTake {
                        start: BEAT,
                        end: 2 * BEAT,
                        frame: 96000.,
                    },
                ],
            },
            "Phrase",
        )
    })
    .unwrap();
    let mut d = ActionRunner::new("Agent");
    d.look(&r, &Pointing::default());
    perform(
        &mut d,
        &mut r,
        json!([{"do":"choose_take","region":"r1","take":1}]),
    )
    .unwrap();
    (d, r)
}
#[test]
fn flatten_keeps_the_silent_part_of_a_loop() {
    let (mut d, mut r) = takes();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"comp","region":"r1","parts":[["1.3","2",null]]},
            {"do":"set_region","regions":"r1","loop_until":"3"}
        ]),
    )
    .unwrap();
    refused(
        &mut d,
        &mut r,
        json!({"do":"flatten_takes","regions":"r1"}),
        &["r1", "loop"],
    );
}
#[test]
fn comp_requires_full_coverage() {
    let (mut d, mut r) = takes();
    refused(
        &mut d,
        &mut r,
        json!({"do":"comp","region":"r1","parts":[["1","2",2]]}),
        &["r1", "1.2", "1.3"],
    );
}
#[test]
fn missing_partner_keeps_both_microphones_untouched() {
    let (_, original) = audio();
    let file = original
        .project()
        .recording(original.project().clips().next().unwrap().source)
        .unwrap()
        .file;
    let missing = FileHash([77; 32]);
    // Both sources must be born in one change. Only one file has arrived.
    let (mut d, mut r) = keys();
    let path = format!("files/{file}.wav");
    std::fs::create_dir_all(r.song().join("files")).unwrap();
    std::fs::copy(original.song().join(&path), r.song().join(&path)).unwrap();
    r.edit(|e| {
        e.group("Record", |e| {
            for (name, file) in [("Left", file), ("Right", missing)] {
                let t = e.add_track(TrackKind::Audio, name, None)?;
                e.add_recording(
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
                )?;
            }
            Ok(())
        })
    })
    .unwrap();
    r.open();
    r.until("only Left arrived", |s| {
        s.analysis(file).is_some()
            && s.file_state(missing) == moss_project_session::FileState::Missing
    });
    d.look(&r, &Pointing::default());
    perform(&mut d,&mut r,json!([{"do":"add_group","name":"Pair","tracks":["Left","Right"],"settings":{"quantize_locked":true}}])).unwrap();
    let left = r.project().clips().find(|c| c.name == "Left").unwrap();
    assert_eq!(r.editor().quantize_partners(left.id).unwrap().len(), 1);
    refused(
        &mut d,
        &mut r,
        json!({"do":"quantize","regions":"r2","grid":"1/8"}),
        &["r2", "r3"],
    );
    let a = perform(
        &mut d,
        &mut r,
        json!([{"do":"quantize","regions":"all","grid":"1/8"}]),
    )
    .unwrap();
    assert_eq!(a[0]["left_out"].as_array().unwrap().len(), 2);
    assert_eq!(a[0]["moved_with"], json!([]));
}
#[test]
fn deleting_release_for_a_hidden_press_lifts_the_pedal() {
    let (mut d, mut r) = keys();
    perform(&mut d,&mut r,json!([
        {"do":"write_controller","region":"r1","controller":"pedal","from":"1","to":"1.3","points":[["1",1]]},
        {"do":"trim_region","region":"r1","from":"1.2"},
        {"do":"delete_controller","region":"r1","controller":"pedal","from":"1.2","to":"2"}
    ])).unwrap();
    assert_eq!(
        d.read_region(&r, "r1", 0).unwrap()["controller_events"][0][0],
        "1.2"
    );
}
#[test]
fn pedal_release_in_the_extension() {
    let (mut d, mut r) = keys();
    perform(&mut d,&mut r,json!([
        {"do":"trim_region","region":"r1","to":"3"},
        {"do":"write_controller","region":"r1","controller":"pedal","from":"2","to":"2.2","points":[["2",1]]}
    ])).unwrap();
    assert_eq!(
        d.read_region(&r, "r1", 0).unwrap()["controller_events"][1][0],
        "2.2"
    );
}
#[test]
fn duplicate_does_not_retrigger_a_split_note() {
    let (mut d, mut r) = keys();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"split_regions","regions":"r1","at":["1.2.2"]},
            {"do":"duplicate_part","tracks":["t1"],"from":"1","to":"2","at":"2"}
        ]),
    )
    .unwrap();
    let t = r.project().clips().next().unwrap().track;
    assert_eq!(r.project().performance(t).notes.len(), 2);
}
#[test]
fn middle_copy_has_no_new_fades() {
    let (mut d, mut r) = audio();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"set_region","regions":"r1","fade_in_ms":200,"fade_out_ms":200},
            {"do":"duplicate_part","tracks":["t1"],"from":"1.2","to":"1.4","at":"3"}
        ]),
    )
    .unwrap();
    let copy = r.project().clips().find(|c| c.start == 8 * BEAT).unwrap();
    assert_eq!((copy.fade_in_ms, copy.fade_out_ms), (0., 0.));
}
#[test]
fn changing_fade_out_leaves_fade_in_offset() {
    let (mut d, mut r) = audio();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"add_section","name":"A","length":"1 bar"},
            {"do":"add_section","name":"B","length":"1 bar"},
            {"do":"set_region","regions":"r1","fade_in_ms":3000},
            {"do":"clear_sections","sections":["a1"]}
        ]),
    )
    .unwrap();
    let track = r.project().clips().next().unwrap().track;
    assert_eq!(r.project().audio_spans(track)[0].fade_in_before_ms, 2000.);
    perform(
        &mut d,
        &mut r,
        json!([{"do":"set_region","regions":"r1","fade_out_ms":100}]),
    )
    .unwrap();
    assert_eq!(r.project().audio_spans(track)[0].fade_in_before_ms, 2000.);
}
#[test]
fn reverse_advice() {
    let (mut d, mut r) = audio();
    perform(
        &mut d,
        &mut r,
        json!([{"do":"set_strip","track":"t1","flex":"slicing"}]),
    )
    .unwrap();
    refused(
        &mut d,
        &mut r,
        json!({"do":"set_region","regions":"r1","reverse":true}),
        &["r1", "Flex", "bounce_in_place"],
    );
}

#[test]
fn repeat_rejects_an_onset_beyond_the_short_bar() {
    let (mut d, mut r) = keys();
    perform(
        &mut d,
        &mut r,
        json!([{"do":"set_signature","at":"2","signature":"3/4"}]),
    )
    .unwrap();
    refused(
        &mut d,
        &mut r,
        json!({"do":"add_region","track":"t1","at":"1.2","length":"2 bars","repeat_bars":2,"notes":[["1.4","1/8",65,90]]}),
        &["shorter"],
    );
}
#[test]
fn different_bars_keep_their_groove_steps() {
    let (mut d, mut r) = keys();
    let result=perform(&mut d,&mut r,json!([
        {"do":"set_signature","at":"2","signature":"3/4"},
        {"do":"add_region","track":"t1","at":"1","length":"2 bars","notes":[["1.4","1/8",60,40],["2","1/8",62,100]]},
        {"do":"apply_groove","from":"r2","regions":"r2","grid":"1/4","bars":2,"velocity":100}
    ])).unwrap();
    assert_eq!(d.read_region(&r, "r2", 0).unwrap()["events"][0][3], 40);
    let steps = &result[2]["groove_late_ms_and_velocity"];
    assert_eq!(steps[3][1], 40.);
    assert_eq!(steps[4][1], 100.);
}
#[test]
fn beat_grid_follows_meter_inside_the_region() {
    let (mut d, mut r) = keys();
    perform(&mut d,&mut r,json!([
        {"do":"set_signature","at":"2","signature":"6/8"},
        {"do":"add_region","track":"t1","at":"1","length":"2 bars","notes":[["1.1.3","1/8",60,90],["2.2","1/8",60,90]]},
        {"do":"quantize","regions":"r2","grid":"1 beat"}
    ])).unwrap();
    let events = d.read_region(&r, "r2", 0).unwrap()["events"].clone();
    assert_eq!(events[0][0], "1.2");
    assert_eq!(events[1][0], "2.2");
}
#[test]
fn invalid_source_time_is_local_to_one_region() {
    let (mut d, mut r) = keys();
    let a=perform(&mut d,&mut r,json!([
        {"do":"add_region","track":"t1","at":"2","length":"1 bar","notes":[["2.2","1/8",62,90]]},
        {"do":"trim_region","region":"r2","from":"1"},
        {"do":"change_notes","regions":"all","start":"1"}
    ])).unwrap();
    assert_eq!(a[2]["left_out"][0]["region"], "r2");
    assert_eq!(d.read_region(&r, "r1", 0).unwrap()["events"][0][0], "1");
    assert_eq!(d.read_region(&r, "r2", 0).unwrap()["events"][0][0], "2.2");
}
#[test]
fn impossible_start_explains_which_region() {
    let (mut d, mut r) = keys();
    refused(
        &mut d,
        &mut r,
        json!({"do":"change_notes","regions":"all","start":"2"}),
        &["r1", "region"],
    );
}
#[test]
fn timing_uses_the_same_note_choice_as_transpose() {
    for mut action in [
        json!({"do":"quantize","grid":"1/4"}),
        json!({"do":"swing","grid":"1/8","amount":60}),
        json!({"do":"humanize","timing_ms":20,"seed":2}),
    ] {
        let (mut d, mut r) = keys();
        perform(&mut d,&mut r,json!([{"do":"add_notes","region":"r1","notes":[["1.2.3","1/8",62,80],["1.2.3","1/8",64,80]]}])).unwrap();
        action["regions"] = json!("r1");
        action["choose"] = json!({"numbers":[2,3],"pitch":[62,62]});
        let a = perform(&mut d, &mut r, json!([action])).unwrap();
        assert_eq!(a[0]["notes_moved"], 1);
        let events = d.read_region(&r, "r1", 0).unwrap()["events"].clone();
        assert!(
            events
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e[2] == "E3" && e[0] == "1.2.3")
        );
    }
    let (mut d, mut r) = audio();
    refused(
        &mut d,
        &mut r,
        json!({"do":"quantize","regions":"all","grid":"1/8","choose":{"pitch":60}}),
        &["MIDI", "choose"],
    );
}
#[test]
fn an_octave_is_twelve_semitones_inside_keys_0_to_127() {
    let (mut d, mut r) = keys();
    let notes = json!([["3", "1/8", "C2", 80], ["3.2", "1/8", "G2", 80]]);
    let add = json!({"do":"add_region","track":"Keys","at":"3","length":"1 bar","notes":notes});
    perform(&mut d, &mut r, json!([add])).unwrap();
    let pitches = |d: &mut ActionRunner, r: &Rig| {
        let events = d.read_region(r, "r2", 0).unwrap()["events"].clone();
        let events = events.as_array().unwrap().iter();
        events
            .map(|e| e[2].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(pitches(&mut d, &r), ["C2", "G2"]);
    let octave = |semitones: i32| -> Request {
        let action = json!({"do":"transpose","regions":"r2","semitones":semitones});
        serde_json::from_value(json!({"label":"Octave","actions":[action]})).unwrap()
    };
    let steps = r.editor().history().len();
    let Outcome::Done(answer) = d
        .perform(&mut r, &Pointing::default(), &octave(12))
        .unwrap()
    else {
        panic!("a transposition waits for nothing")
    };
    assert_eq!(pitches(&mut d, &r), ["C3", "G3"]);
    assert_eq!(r.editor().history().len(), steps + 1);
    d.undo(&mut r, answer["step"].as_u64().unwrap()).unwrap();
    assert_eq!(pitches(&mut d, &r), ["C2", "G2"]);
    d.perform(&mut r, &Pointing::default(), &octave(-12))
        .unwrap();
    assert_eq!(pitches(&mut d, &r), ["C1", "G1"]);

    // A region given by name fails the request if one note would leave the keys.
    let wide = json!([["5", "1/8", "C8", 80], ["5.2", "1/8", "C-1", 80]]);
    let add = json!({"do":"add_region","track":"Keys","at":"5","length":"1 bar","notes":wide});
    perform(&mut d, &mut r, json!([add])).unwrap();
    let octave = |semitones: i32| json!({"do":"transpose","regions":"r3","semitones":semitones});
    refused(&mut d, &mut r, octave(12), &["0 to 127"]);
    perform(&mut d, &mut r, json!([octave(-12)])).unwrap();
    refused(&mut d, &mut r, octave(-12), &["0 to 127"]);
    let events = d.read_region(&r, "r3", 0).unwrap()["events"].clone();
    assert_eq!(
        (&events[0][2], &events[1][2]),
        (&json!("C7"), &json!("C-2"))
    );
    // Of all regions, only that one stays, and the answer lists it.
    let all = json!({"do":"transpose","regions":"all","semitones":-12});
    let answer = perform(&mut d, &mut r, json!([all])).unwrap();
    let left_out = answer[0]["left_out"].as_array().unwrap();
    assert_eq!(left_out.len(), 1, "{answer}");
    assert_eq!(left_out[0]["region"], "r3");
    assert_eq!(pitches(&mut d, &r), ["C0", "G0"]);
    let events = d.read_region(&r, "r3", 0).unwrap()["events"].clone();
    assert_eq!(events[0][2], "C7");
}

#[test]
fn controller_labels_round_trip() {
    let (mut d, mut r) = keys();
    for lane in [json!("pressure"), json!(74), json!("pitch bend")] {
        perform(&mut d,&mut r,json!([{"do":"write_controller","region":"r1","controller":lane,"from":"1","to":"2","points":[["1",0.5]]}])).unwrap();
        let label = d.read_region(&r, "r1", 0).unwrap()["controller_events"][0][1].clone();
        let a=perform(&mut d,&mut r,json!([{"do":"delete_controller","region":"r1","controller":label,"from":"1","to":"2"}])).unwrap();
        assert_eq!(a[0]["deleted"], 1);
    }
}
#[test]
fn answers_name_linked_and_extended_regions() {
    let (mut d, mut r) = keys();
    let a = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"copy_regions","regions":"r1","alias":true,"to":"3"},
            {"do":"add_notes","region":"r1","notes":[["1.4.3","1 beat",61,80]]},
            {"do":"quantize","regions":"r2","grid":"1/4"},
            {"do":"change_notes","regions":"r1","length":"3 bars"}
        ]),
    )
    .unwrap();
    assert_eq!(a[1]["linked_regions"], json!(["r2"]));
    assert_eq!(a[1]["grew"], json!({"r1":"3","r2":"5"}));
    assert_eq!(a[2]["linked_regions"], json!(["r1"]));
    assert_eq!(a[3]["grew"]["r1"], "5");
}
#[test]
fn note_errors_show_the_row_and_bad_field() {
    let (mut d, mut r) = keys();
    refused(
        &mut d,
        &mut r,
        json!({"do":"add_region","track":"Keys","at":"3","length":"1 bar","notes":[["1","1/8",60,80]]}),
        &["inside the region", "relative:true"],
    );
    refused(
        &mut d,
        &mut r,
        json!({"do":"add_notes","region":"r1","notes":[["1","1/8",60,80],["1.3","1/8",64,"loud"]]}),
        &["note 2", "1.3", "loud", "velocity"],
    );
}
#[test]
fn reversed_ranges_say_which_values() {
    let (mut d, mut r) = keys();
    for (choose, words) in [
        (json!({"pitch":[70,60]}), ["pitch", "70", "60"]),
        (json!({"from":"1.4","to":"1.2"}), ["from", "1.4", "1.2"]),
        (json!({"velocity":[90,80]}), ["velocity", "90", "80"]),
    ] {
        refused(
            &mut d,
            &mut r,
            json!({"do":"delete_notes","regions":"r1","choose":choose}),
            &words,
        );
    }
}

#[test]
fn empty_bulk_edit_names_the_owner_without_a_network_session() {
    let mut ben = Rig::new("Ben");
    ben.add_instrument("Keys");
    perform(
        &mut ActionRunner::new("Agent"),
        &mut ben,
        json!([
            {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1","1/8",60,80]]}
        ]),
    )
    .unwrap();
    let changes = ben.edit(|e| Ok(e.take_outgoing())).unwrap();
    let mut anna = Rig::new("Anna");
    anna.edit(|e| e.receive((1..).zip(changes))).unwrap();
    let mut d = ActionRunner::new("Agent");
    d.look(&anna, &Pointing::default());
    refused(
        &mut d,
        &mut anna,
        json!({"do":"transpose","regions":"all","semitones":1}),
        &["r1", "Ben plays these notes", "take_over"],
    );
}

#[test]
fn choosing_notes_for_swing_leaves_pedal_and_other_regions_alone() {
    let (mut d, mut r) = keys();
    let a=perform(&mut d,&mut r,json!([
        {"do":"add_region","track":"Keys","at":"2","length":"1 bar","notes":[["2.1.3","1/8",61,90]]},
        {"do":"write_controller","region":"r2","from":"2","to":"3","controller":"pedal","points":[["2.1.3",1]]},
        {"do":"swing","regions":"all","choose":{"velocity":[90,90]},"grid":"1/8","amount":60}
    ])).unwrap();
    assert_eq!(a[2]["without_match"], json!(["r1"]));
    assert_eq!(a[2]["controllers_moved"], 0);
    let read = d.read_region(&r, "r2", 0).unwrap();
    assert_eq!(read["controller_events"][0][0], "2.1.3");
    assert_eq!(read["events"][0][0], "2.1.3.97");
}

#[test]
fn a_held_edge_is_not_an_alignment_reference() {
    let (mut d, mut r) = audio();
    // Remove the first attack by trimming, then create an edge marker.
    let a=perform(&mut d,&mut r,json!([
        {"do":"trim_region","region":"r1","from":"1.2"},
        {"do":"swing","regions":"r1","grid":"1/8","amount":60},
        {"do":"add_track","kind":"instrument","name":"Keys"},
        {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1.2.1.11","1/8",60,80]]},
        {"do":"align","to":"r1","regions":"r2","within":"15 ticks"}
    ])).unwrap();
    assert_eq!(a[4]["with_counterpart"], 0);
    assert_eq!(a[4]["notes_moved"], 0);
}

#[test]
fn legato_accepts_different_edges_when_the_next_note_is_the_same_end() {
    let (mut d, mut r) = keys();
    let result = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"add_notes","region":"r1","notes":[["1.3","1/8",64,90]]},
            {"do":"copy_regions","regions":"r1","alias":true,"to":"3"},
            {"do":"trim_region","region":"r2","to":"3.3"},
            {"do":"legato","regions":"all"}
        ]),
    )
    .unwrap();
    assert!(result[3]["left_out"].is_null());
    assert_eq!(
        d.read_region(&r, "r2", 0).unwrap()["events"][0][1],
        "1 beat"
    );
}

#[test]
fn humanize_respects_every_edge_of_aliases_loops_and_splits() {
    let (mut d, mut r) = keys();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"add_region","track":"Keys","at":"3","length":"2 bars","notes":[
                ["3","1/16","C3",90],["3.2","1/4","D3",90],["3.4.4","1/8","D4",90],
                ["4","1/4","E3",90],["4.3","2 beats","F3",90],["4.4.4","1 beat","G3",90]]},
            {"do":"copy_regions","regions":"r2","to":"9","alias":true},
            {"do":"split_regions","regions":"r2","at":["4"]},
            {"do":"trim_region","region":"r4","to":"5"}
        ]),
    )
    .unwrap();
    let (alias, at) = (r.project().clips())
        .find(|c| c.start == 32 * BEAT)
        .map(|c| (c.id, c.start))
        .unwrap();
    r.edit(|e| e.trim_left(&[(alias, at + BEAT)])).unwrap();
    r.edit(|e| e.trim_right(&[(alias, at + 5 * BEAT)])).unwrap();
    r.edit(|e| e.loop_clips(&[alias], moss_project_model::Loop::Until(60 * BEAT)))
        .unwrap();
    let source = r.project().clip(alias).unwrap().source;
    let clips: Vec<_> = r.project().clips().cloned().collect();
    let windows: Vec<_> = (clips.iter().filter(|c| c.source == source))
        .map(|c| c.source_start..c.source_end)
        .collect();
    assert_eq!(windows.len(), 3);
    let before = r.project().notes(source);
    let mut over_the_edge = 0;
    for seed in 0..100 {
        perform(
            &mut d,
            &mut r,
            json!([{"do":"humanize","regions":["r2","r3","r4"],"timing_ms":50,"seed":seed}]),
        )
        .unwrap();
        assert!(r.project().clips().eq(&clips), "{seed}");
        let after = r.project().notes(source);
        for old in before.iter() {
            let new = after.iter().find(|n| n.id == old.id).unwrap();
            let holds =
                |w: &std::ops::Range<_>, n: &moss_project_model::Note| w.contains(&(n.end() - 1));
            for w in windows.iter().filter(|w| w.contains(&old.start)) {
                assert!(w.contains(&new.start), "{seed}: {old:?} {new:?}");
                assert!(!holds(w, old) || holds(w, new), "{seed}: {old:?} {new:?}");
            }
            // It sounded over the edge already, and is as long as before.
            if !windows.iter().any(|w| holds(w, old)) {
                assert_eq!(old.length, new.length);
                over_the_edge += 1;
            }
        }
        r.edit(|e| e.change_notes(source, &before, "Back")).unwrap();
    }
    assert!(over_the_edge > 0);
}

#[test]
fn humanize_keeps_even_subtick_moves_inside_the_region() {
    let (mut d, mut r) = keys();
    let a=perform(&mut d,&mut r,json!([
        {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1.4.4.240","1 tick",60,80]]},
        {"do":"humanize","regions":"r2","timing_ms":2,"seed":4,"velocity":0}
    ])).unwrap();
    assert!(a[1].get("grew").is_none(), "{a}");
    assert_eq!(
        d.read_region(&r, "r2", 0).unwrap()["events"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn the_reference_in_a_target_list_stays_put() {
    let (mut d, mut r) = keys();
    let before = r.project().clone();
    let result = perform(
        &mut d,
        &mut r,
        json!([{"do":"align","regions":"r1","to":"r1"}]),
    )
    .unwrap();
    assert_eq!(result[0]["notes_moved"], 0);
    assert_eq!(r.project(), &before);
    perform(&mut d,&mut r,json!([
        {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1.2.1.21","1/8",62,90]]},
        {"do":"align","regions":"all","to":"r1"}
    ])).unwrap();
    for id in ["r1", "r2"] {
        assert_eq!(d.read_region(&r, id, 0).unwrap()["events"][0][0], "1.2");
    }
}

#[test]
fn swing_keeps_notes_and_pedal_in_order_at_a_fixed_edge() {
    let (mut d, mut r) = keys();
    perform(&mut d,&mut r,json!([
        {"do":"add_region","track":"Keys","at":"1","length":"2 beats","notes":[["1.2.1.61","1/16",60,90],["1.2.3","1/16",64,90]]},
        {"do":"write_controller","region":"r2","controller":64,"from":"1","to":"1.3","points":[["1.2.1.61",1],["1.2.3",0]]},
        {"do":"swing","regions":"r2","grid":"1/2","amount":75}
    ])).unwrap();
    let a = d.read_region(&r, "r2", 0).unwrap();
    assert_eq!(a["events"][0][2], "C3");
    assert_eq!(a["controller_events"][0][2], 1.0);
    assert_ne!(a["controller_events"][0][0], a["controller_events"][1][0]);
}

#[test]
fn shared_chords_still_end_the_previous_legato_note() {
    let (mut d, mut r) = keys();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"add_notes","region":"r1","notes":[["1.3","1/8",64,90]]},
            {"do":"copy_regions","regions":"r1","to":"3","alias":true},
            {"do":"trim_region","region":"r1","from":"1.3"},
            {"do":"legato","regions":"all"}
        ]),
    )
    .unwrap();
    assert_eq!(
        d.read_region(&r, "r2", 0).unwrap()["events"][0][1],
        "1 beat"
    );
}

#[test]
fn general_midi_drum_names_write_their_percussion_keys() {
    let (mut d, mut r) = keys();
    let names = [
        "Acoustic Bass Drum",
        "Bass Drum 1",
        "Side Stick",
        "Acoustic Snare",
        "Hand Clap",
        "Electric Snare",
        "Low Floor Tom",
        "Closed Hi-Hat",
        "High Floor Tom",
        "Pedal Hi-Hat",
        "Low Tom",
        "Open Hi-Hat",
        "Low-Mid Tom",
        "Hi-Mid Tom",
        "Crash Cymbal 1",
        "High Tom",
        "Ride Cymbal 1",
        "Chinese Cymbal",
        "Ride Bell",
        "Tambourine",
        "Splash Cymbal",
        "Cowbell",
        "Crash Cymbal 2",
        "Vibraslap",
        "Ride Cymbal 2",
        "Hi Bongo",
        "Low Bongo",
        "Mute Hi Conga",
        "Open Hi Conga",
        "Low Conga",
        "High Timbale",
        "Low Timbale",
        "High Agogo",
        "Low Agogo",
        "Cabasa",
        "Maracas",
        "Short Whistle",
        "Long Whistle",
        "Short Guiro",
        "Long Guiro",
        "Claves",
        "Hi Wood Block",
        "Low Wood Block",
        "Mute Cuica",
        "Open Cuica",
        "Mute Triangle",
        "Open Triangle",
    ];
    let drums = names
        .into_iter()
        .enumerate()
        .map(|(i, name)| (name, json!(format!("{}x", ".".repeat(i)))))
        .collect::<Value>();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"add_region","track":"Keys","at":"2","length":"3 bars","drums":drums}
        ]),
    )
    .unwrap();
    let p = r.project();
    let c = p.clips().find(|c| c.start == 4 * BEAT).unwrap();
    let keys: Vec<_> = p.notes(c.source).iter().map(|n| n.key).collect();
    assert_eq!(keys, (35..=81).collect::<Vec<_>>());
}

#[test]
fn drum_steps_count_beats_including_rests_in_the_new_meter() {
    let (mut d, mut r) = keys();
    perform(&mut d,&mut r,json!([
        {"do":"set_signature","at":"2","signature":"6/8"},
        {"do":"add_region","track":"Keys","at":"1","length":"2 bars","step":"1 beat","drums":{"kick":"xxxx.xx"}}
    ])).unwrap();
    let e = d.read_region(&r, "r2", 0).unwrap()["events"].clone();
    assert_eq!(e[4][0], "2.2");
    assert_eq!(e[5][0], "2.3");
}

#[test]
fn deleting_the_release_of_a_half_pressed_pedal_still_lifts_it() {
    let (mut d, mut r) = keys();
    perform(&mut d,&mut r,json!([
        {"do":"write_controller","region":"r1","controller":64,"from":"1","to":"1.3","points":[["1",0.5]]},
        {"do":"delete_controller","region":"r1","controller":64,"from":"1.3","to":"1.4"}
    ])).unwrap();
    assert_eq!(
        d.read_region(&r, "r1", 0).unwrap()["controller_events"][1][0],
        "1.3"
    );
}

#[test]
fn deleting_a_lift_preserves_sustain_before_the_range() {
    let (mut d, mut r) = keys();
    perform(&mut d,&mut r,json!([
        {"do":"write_controller","region":"r1","controller":64,"from":"1","to":"1.4","points":[["1",1]]},
        {"do":"trim_region","region":"r1","from":"1.2"},
        {"do":"delete_controller","region":"r1","controller":64,"from":"1.3","to":"2"}
    ])).unwrap();
    assert_eq!(
        d.read_region(&r, "r1", 0).unwrap()["controller_events"][0][0],
        "1.3"
    );
}

#[test]
fn an_impossible_groove_move_still_takes_the_accent() {
    let (mut d, mut r) = keys();
    let a=perform(&mut d,&mut r,json!([
        {"do":"change_notes","regions":"r1","start":"1.4.4.121","length":"1/32","velocity":110},
        {"do":"add_region","track":"Keys","at":"2","length":"1 bar","notes":[["2","1/8",64,40]]},
        {"do":"apply_groove","from":"r1","regions":"r2","grid":"1/4","velocity":100}
    ])).unwrap();
    assert_eq!(a[2]["could_not_move"], 1);
    assert_eq!(d.read_region(&r, "r2", 0).unwrap()["events"][0][3], 110);
}

#[test]
fn groove_uses_the_adjacent_bar_line_in_seven_eight() {
    let (mut d, mut r) = keys();
    perform(&mut d,&mut r,json!([
        {"do":"set_signature","at":"1","signature":"7/8"},
        {"do":"change_notes","regions":"r1","start":"1.7.2.121","length":"1/32","velocity":110},
        {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1.7.1.201","1/32",64,40]]},
        {"do":"apply_groove","from":"r1","regions":"r2","grid":"1/4","velocity":100}
    ])).unwrap();
    let e = d.read_region(&r, "r2", 0).unwrap()["events"].clone();
    assert_eq!(e[0][0], "1.7.2.121");
    assert_eq!(e[0][3], 110);
}

#[test]
fn changing_speed_ignores_notes_only_the_other_alias_shows() {
    let (mut d, mut r) = keys();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"change_notes","regions":"r1","start":"1.1.3"},
            {"do":"add_notes","region":"r1","notes":[["1.4","1/8",64,90]]},
            {"do":"copy_regions","regions":"r1","to":"3","alias":true},
            {"do":"trim_region","region":"r1","to":"1.3"},
            {"do":"change_speed","regions":"r1","speed":"half"}
        ]),
    )
    .unwrap();
    let e = d.read_region(&r, "r2", 0).unwrap()["events"].clone();
    assert_eq!(e[0][0], "3.2");
    assert_eq!(e[1][0], "3.4");
}

#[test]
fn region_gain_is_stored_but_ignored_by_live_instruments() {
    let (mut d, mut r) = keys();
    let answer = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"add_track","kind":"instrument","name":"Empty"},
            {"do":"add_region","track":"Empty","at":"1","length":"1 bar"},
            {"do":"set_region","regions":"all","gain_db":-6},
            {"do":"set_region","regions":"r1","name":"Soft"}
        ]),
    )
    .unwrap();
    let warning = &answer[2]["gain_not_heard"];
    assert_eq!(warning["regions"], json!(["r1"]));
    let why = warning["why"].as_str().unwrap();
    assert!(why.contains("set_strip volume_db") && why.contains("change_notes velocity"));
    assert!(r.project().clips().all(|c| c.gain_db == -6.));
    assert!(answer[3].get("gain_not_heard").is_none());
}

#[test]
fn midi_regions_have_no_fades() {
    let (mut d, mut r) = keys();
    refused(
        &mut d,
        &mut r,
        json!({"do":"set_region","regions":"r1","fade_in_ms":10}),
        &["r1", "recording"],
    );
    let a = perform(
        &mut d,
        &mut r,
        json!([{"do":"set_region","regions":"all","fade_out_ms":10}]),
    )
    .unwrap();
    assert_eq!(a[0]["left_out"][0]["region"], "r1");
}

#[test]
fn the_earliest_selected_attack_chooses_the_grid() {
    let (mut d, mut r) = keys();
    let a = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"change_notes","regions":"r1","start":"1.3"},
            {"do":"copy_regions","regions":"r1","alias":true,"to":"1.1.3"},
            {"do":"trim_region","region":"r1","from":"1.2"},
            {"do":"quantize","regions":"all","grid":"1/4"}
        ]),
    )
    .unwrap();
    assert_eq!(a[3]["notes_moved"], 0);
}

#[test]
fn a_note_heard_from_a_trim_is_a_reference_attack() {
    for action in [
        json!({"do":"align","regions":"r2","to":"r1"}),
        json!({"do":"apply_groove","regions":"r2","from":"r1","grid":"1/4","velocity":100}),
    ] {
        let (mut d, mut r) = keys();
        perform(&mut d,&mut r,json!([
            {"do":"change_notes","regions":"r1","start":"1","length":"2 beats"},
            {"do":"trim_region","region":"r1","from":"1.2"},
            {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1.2.1.97","1/8",48,80]]},
            action
        ])).unwrap();
        assert_eq!(d.read_region(&r, "r2", 0).unwrap()["events"][0][0], "1.2");
    }
}

#[test]
fn a_held_reference_is_struck_in_each_pass_but_rings_over_a_split() {
    for (cut, guide, attacks) in [
        (
            json!({"do":"trim_region","region":"r2","from":"2"}),
            "r2",
            2,
        ),
        (
            json!({"do":"split_regions","regions":"r2","at":["2"]}),
            "r4",
            1,
        ),
    ] {
        let (mut d, mut r) = keys();
        let a = perform(&mut d,&mut r,json!([
            {"do":"add_region","track":"Keys","at":"1","length":"2 bars","notes":[["1.4","2 beats",60,80]]},
            {"do":"add_region","track":"Keys","at":"2","length":"2 bars","notes":[["2.1.1.41","1/8",36,80],["3.1.1.41","1/8",36,80]]},
            cut,
            {"do":"set_region","regions":guide,"loop_until":"4"},
            {"do":"align","regions":"r3","to":guide}
        ])).unwrap();
        assert_eq!(a[4]["with_counterpart"], attacks, "{a}");
        assert_eq!(d.read_region(&r, "r3", 0).unwrap()["events"][1][0], "3");
    }
}

#[test]
fn linked_includes_the_selected_alias_that_did_not_match() {
    for edit in [
        json!({"do":"delete_notes"}),
        json!({"do":"change_notes","velocity":50}),
        json!({"do":"humanize","velocity":50,"seed":4}),
    ] {
        let (mut d, mut r) = keys();
        let mut action = edit;
        action["regions"] = json!("all");
        action["choose"] = json!({"from":"2"});
        let a = perform(
            &mut d,
            &mut r,
            json!([
                {"do":"copy_regions","regions":"r1","alias":true}, action
            ]),
        )
        .unwrap();
        assert_eq!(a[1]["without_match"], json!(["r1"]));
        assert_eq!(a[1]["linked_regions"], json!(["r1"]));
    }
}

#[test]
fn linked_includes_an_alias_that_was_left_out_itself() {
    let (mut d, mut r) = keys();
    let a = perform(&mut d,&mut r,json!([
        {"do":"add_region","track":"Keys","at":"3","length":"2 bars","notes":[["3","1/8",60,80],["4","1/8",120,80]]},
        {"do":"copy_regions","regions":"r2","to":"5","alias":true},
        {"do":"trim_region","region":"r3","to":"6"},
        {"do":"transpose","regions":"all","semitones":12}
    ])).unwrap();
    assert_eq!(a[3]["left_out"][0]["region"], "r2", "{a}");
    assert_eq!(a[3]["linked_regions"], json!(["r2"]), "{a}");
}

#[test]
fn copy_and_past_end_explain_the_order_used() {
    let (mut d, mut r) = keys();
    let a=perform(&mut d,&mut r,json!([
        {"do":"add_region","track":"Keys","at":"2","length":"1 bar","notes":[["2.4","2 beats",60,90],["2.2","1 beat",62,80]]},
        {"do":"copy_regions","regions":["r2","r1"],"to":"3","as":"first"},
        {"do":"set_region","regions":"first","mute":true}
    ])).unwrap();
    assert_eq!(a[0]["past_end"], json!([2]));
    assert_eq!(a[1]["at"], json!(["3", "4"]));
    assert_eq!(a[2]["regions"][0], a[1]["regions"][0]);
    assert!(
        moss_actions::find("copy_regions")[0]
            .about()
            .contains("source position")
    );
    assert!(
        moss_actions::find("add_region")[0]
            .about()
            .contains("from 1")
    );
}

#[test]
fn humanize_needs_an_amount() {
    let (mut d, mut r) = keys();
    refused(
        &mut d,
        &mut r,
        json!({"do":"humanize","regions":"r1","seed":1}),
        &["timing_ms", "velocity"],
    );
}

#[test]
fn fractional_display_ticks_round_to_internal_ticks() {
    let (mut d, mut r) = keys();
    perform(&mut d,&mut r,json!([
        {"do":"add_region","track":"Keys","at":"37","length":"1 bar","notes":[["37.2.1.55.4","55.4 ticks",60,90]]}
    ])).unwrap();
    let c = r.project().clips().find(|c| c.start > 0).unwrap();
    let n = r.project().notes(c.source)[0];
    assert_eq!(n.start, BEAT + 54 * 16 + 6);
    assert_eq!(n.length, 55 * 16 + 6);
}

#[test]
fn numeric_limits_are_visible_to_callers() {
    for (name, path, min, max) in [
        ("copy_regions", "times", 1., 500.),
        ("add_region", "repeat_bars", 1., u32::MAX as f64),
        ("add_notes", "notes/items/prefixItems/3", 1., 127.),
        (
            "add_region",
            "notes/items/prefixItems/2/anyOf/0/anyOf/1",
            0.,
            127.,
        ),
        (
            "add_notes",
            "notes/items/prefixItems/2/anyOf/1/items/anyOf/1",
            0.,
            127.,
        ),
        ("change_notes", "velocity", 1., 127.),
        ("change_notes", "add_velocity", -126., 126.),
        ("change_notes", "scale_velocity", 0., 12700.),
        ("split_notes", "parts", 2., 500.),
        ("quantize", "range", -960., 960.),
        ("swing", "now", 25., 75.),
        ("set_region", "fade_out_curve", -99., 99.),
    ] {
        let spec = moss_actions::find(name)[0].schema();
        let field = spec
            .pointer(&format!("/properties/{path}"))
            .unwrap_or_else(|| panic!("{path}: {spec}"));
        assert_eq!(
            field["minimum"].as_f64(),
            Some(min),
            "{name} {path} {field}"
        );
        assert_eq!(
            field["maximum"].as_f64(),
            Some(max),
            "{name} {path} {field}"
        );
    }
}

#[test]
fn extending_after_swing_does_not_turn_cuts_into_attacks() {
    let (mut d, mut r) = audio();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"trim_region","region":"r1","from":"1.2","to":"1.4"},
            {"do":"swing","regions":"r1","grid":"1/8","amount":75},
            {"do":"trim_region","region":"r1","from":"1","to":"3"}
        ]),
    )
    .unwrap();
    let events = d.read_region(&r, "r1", 0).unwrap()["events"].clone();
    assert_eq!(events.as_array().unwrap().len(), 4, "{events}");
}

#[test]
fn align_starts_from_the_audible_map() {
    let (mut d, mut r) = audio();
    let a=perform(&mut d,&mut r,json!([
        {"do":"swing","regions":"r1","grid":"1/8","amount":75},
        {"do":"set_strip","track":"t1","flex":"off"},
        {"do":"add_track","kind":"instrument","name":"Keys"},
        {"do":"add_region","track":"Keys","at":"1","length":"2 bars","notes":[["1.2.2.81","1/8",60,80]]},
        {"do":"align","regions":"r1","to":"r2"}
    ])).unwrap();
    assert_eq!(a[4]["with_counterpart"], 1);
    let e = d.read_region(&r, "r1", 0).unwrap()["events"].clone();
    assert_eq!(e[1][0], "1.2.2.81", "{e}");
}

#[test]
fn align_cannot_reactivate_the_guides_dormant_map() {
    let (mut d, mut r) = audio();
    perform(&mut d,&mut r,json!([
        {"do":"copy_regions","regions":"r1","to":"3"},
        {"do":"swing","regions":"r1","grid":"1/8","amount":75},
        {"do":"set_strip","track":"t1","flex":"off"},
        {"do":"add_track","kind":"instrument","name":"Keys"},
        {"do":"add_region","track":"Keys","at":"3","length":"2 bars","notes":[["3.2.2.81","1/8",60,80]]}
    ])).unwrap();
    refused(
        &mut d,
        &mut r,
        json!({"do":"align","regions":"r2","to":["r1","r3"]}),
        &["r1", "r2", "reference"],
    );
}

#[test]
fn a_non_following_guide_uses_each_pass_clock() {
    let (mut d, mut r) = audio();
    let a=perform(&mut d,&mut r,json!([
        {"do":"set_region","regions":"r1","follow_tempo":false},
        {"do":"set_tempo","at":"3","bpm":60},
        {"do":"set_region","regions":"r1","loop_until":"5"},
        {"do":"add_track","kind":"instrument","name":"Keys"},
        {"do":"add_region","track":"Keys","at":"3","length":"2 bars","notes":[["3.1.3.151","1/8",60,80]]},
        {"do":"align","regions":"r2","to":"r1","within":"60 ticks"}
    ])).unwrap();
    assert_eq!(a[5]["with_counterpart"], 1);
}

#[test]
fn a_copy_of_a_short_final_pass_does_not_fade() {
    let (mut d, mut r) = audio();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"set_region","regions":"r1","fade_out_ms":1500,"loop_until":"4.3"},
            {"do":"duplicate_part","tracks":["t1"],"from":"3","to":"4.3","at":"5"}
        ]),
    )
    .unwrap();
    let copy = r.project().clips().find(|c| c.start == 16 * BEAT).unwrap();
    assert_eq!(copy.fade_out_ms, 0.);
}

fn locked_pair() -> (ActionRunner, Rig) {
    let (mut d, mut r) = audio();
    perform(&mut d,&mut r,json!([
        {"do":"duplicate_track","track":"t1","name":"Room","content":true},
        {"do":"add_group","name":"Pair","tracks":["t1","Room"],"settings":{"quantize_locked":true}}
    ])).unwrap();
    d.look(&r, &Pointing::default());
    (d, r)
}

#[test]
fn resetting_one_microphone_resets_the_locked_pass() {
    let (mut d, mut r) = locked_pair();
    let a = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"quantize","regions":"r1","grid":"1/8"},
            {"do":"reset_flex","regions":"r2"}
        ]),
    )
    .unwrap();
    assert_eq!(a[0]["moved_with"], json!(["r2"]));
    assert_eq!(a[1]["moved_with"], json!(["r1"]));
    assert!(
        r.project()
            .clips()
            .all(|c| r.project().flex(c.source).is_empty())
    );
}

#[test]
fn a_take_copied_to_another_track_is_quantized_there_too() {
    let (mut d, mut r) = audio();
    let clip = r.project().clips().next().unwrap();
    let file = r.project().recording(clip.source).unwrap().file;
    r.edit(|e| {
        let track = e.add_track(TrackKind::Audio, "Takes", None)?;
        let take = |frame| moss_project_model::NewTake {
            start: 0,
            end: 4 * BEAT,
            frame,
        };
        let takes = moss_project_model::NewTakes {
            file,
            frames: 192000,
            bpm: Default::default(),
            takes: vec![take(0.), take(96000.)],
        };
        e.record_takes(track, &takes, "Voice")
    })
    .unwrap();
    d.look(&r, &Pointing::default());
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"choose_take","region":"r2","take":1},
            {"do":"add_track","kind":"audio","name":"Double"},
            {"do":"copy_regions","regions":"r2","to":"3","track":"Double"},
            {"do":"quantize","regions":["r2","r3"],"grid":"1/8"}
        ]),
    )
    .unwrap();
    for (id, at) in [("r2", "1.2.3"), ("r3", "3.2.3")] {
        assert_eq!(d.read_region(&r, id, 0).unwrap()["events"][1][0], at);
    }
}

#[test]
fn a_hit_that_would_leave_its_region_is_counted() {
    let (mut d, mut r) = audio();
    let a = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"trim_region","region":"r1","from":"1.2.1.100","to":"1.3"},
            {"do":"quantize","regions":"r1","grid":"1 beat"},
            {"do":"reset_flex","regions":"r1"}
        ]),
    )
    .unwrap();
    assert_eq!(
        (&a[1]["hits_moved"], &a[1]["could_not_move"]),
        (&json!(0), &json!(1))
    );
    assert!(a[2].get("shared_or_looped").is_none(), "{a}");
}

#[test]
fn a_locked_pass_with_loops_of_different_length_stays_as_it_is() {
    for edit in [
        json!({"do":"quantize","grid":"1/8"}),
        json!({"do":"swing","grid":"1/8","amount":60}),
        json!({"do":"humanize","timing_ms":10}),
        json!({"do":"apply_groove","from":"r3","grid":"1/8"}),
        json!({"do":"align","to":"r3"}),
        json!({"do":"reset_flex"}),
    ] {
        let (mut d, mut r) = locked_pair();
        perform(&mut d,&mut r,json!([
            {"do":"quantize","regions":"r1","grid":"1/8","strength":50},
            {"do":"add_track","kind":"instrument","name":"Keys"},
            {"do":"add_region","track":"Keys","at":"1","length":"2 bars","notes":[["1.2.3","1/8",60,80]]},
            {"do":"trim_region","region":"r1","to":"2.4"},
            {"do":"set_region","regions":["r1","r2"],"loop_until":"5"}
        ])).unwrap();
        for named in [json!("r1"), json!(["r2"])] {
            let mut one = edit.clone();
            one["regions"] = named;
            let words = ["r1", "r2", "loops"];
            refused(&mut d, &mut r, one, &words);
        }
        let maps = |r: &Rig| -> Vec<_> {
            let clips = r.project().clips();
            clips.map(|c| r.project().flex(c.source)).collect()
        };
        let before = maps(&r);
        let mut all = edit;
        all["regions"] = json!("all");
        let a = match perform(&mut d, &mut r, json!([all])) {
            Ok(a) => a[0]["left_out"].clone(),
            Err(e) => panic!("{e}"),
        };
        for (i, id) in ["r1", "r2"].into_iter().enumerate() {
            assert_eq!(a[i]["region"], id, "{a}");
            let why = a[i]["reason"].as_str().unwrap();
            assert!(why.contains("r1") && why.contains("r2"), "{why}");
        }
        assert_eq!(maps(&r), before);
    }
}

#[test]
fn a_locked_pass_moves_together_although_only_one_is_split() {
    let (mut d, mut r) = locked_pair();
    let a = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"split_regions","regions":"r1","at":["1.3"]},
            {"do":"quantize","regions":["r1","r3"],"grid":"1/8"},
            {"do":"swing","regions":"all","grid":"1/8","amount":60}
        ]),
    )
    .unwrap();
    assert_eq!(a[1]["moved_with"], json!(["r2"]));
    assert_eq!(a[2]["moved_with"], json!([]));
    let clips = r.project().clips();
    let maps: Vec<_> = clips.map(|c| r.project().flex(c.source)).collect();
    assert!(maps.len() == 3 && maps[0] == maps[1] && maps[1] == maps[2]);
    assert!(!maps[0].is_empty());
}

#[test]
fn a_flex_marker_moves_the_whole_locked_pass_or_nothing() {
    let (mut d, mut r) = locked_pair();
    let a = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"split_regions","regions":"r1","at":["1.4"]},
            {"do":"flex_marker","region":"r1","hit":2,"by":"-10 ticks"}
        ]),
    )
    .unwrap();
    assert_eq!(a[1]["moved_with"], json!(["r2", "r3"]));
    assert_eq!(a[1]["flex_enabled"], json!(["t1", "t3"]));
    let clips = r.project().clips();
    let maps: Vec<_> = clips.map(|c| r.project().flex(c.source)).collect();
    assert!(maps.len() == 3 && maps[0] == maps[1] && maps[1] == maps[2]);
    assert!(!maps[0].is_empty());

    // Where it repeats after the others have ended, nothing can drift.
    let moves = |by: &str| json!({"do":"flex_marker","region":"r3","hit":1,"by":by});
    let looped = json!({"do":"set_region","regions":"r2","loop_until":"5"});
    let a = perform(&mut d, &mut r, json!([looped, moves("10 ticks")])).unwrap();
    assert_eq!(a[1]["moved_with"], json!(["r1", "r2"]));

    // Two loops of different length run apart.
    let edit = json!([{"do":"set_region","regions":"r3","loop_until":"5"}]);
    perform(&mut d, &mut r, edit).unwrap();
    let deletes = json!({"do":"flex_marker","region":"r3","hit":1,"delete":true});
    for edit in [moves("10 ticks"), deletes] {
        refused(&mut d, &mut r, edit, &["r3", "r2", "loops"]);
    }
}

#[test]
fn imported_stems_of_different_length_stay_in_phase() {
    let mut r = Rig::new("Anna");
    let lengths = [192_000, 150_000, 115_000];
    for (stem, length) in lengths.into_iter().enumerate() {
        let mut samples = vec![0.0f32; length];
        for at in [360, 30_500, 61_500, 98_600, 141_000, 170_500] {
            // Every microphone hears the hit a little later.
            let at = at + stem * 40;
            for (i, sample) in samples.iter_mut().skip(at).take(1200).enumerate() {
                *sample = (i as f32 * 0.3).sin() * (-(i as f32) / 200.).exp() * 0.8;
            }
        }
        let path = r.folder().join(format!("Stem {stem}.wav"));
        moss_media_files::write_wav(
            &path,
            &samples,
            48000.,
            1,
            moss_project_session::Format::Float32,
        )
        .unwrap();
        r.import_audio(&path, None, 0).unwrap();
        r.until("import", |s| {
            s.project().clips().len() == stem + 1 && s.jobs().is_empty()
        });
    }
    let mut d = ActionRunner::new("Agent");
    d.look(&r, &Pointing::default());
    perform(&mut d,&mut r,json!([
        {"do":"add_group","name":"Drums","tracks":["Stem 0","Stem 1","Stem 2"],"settings":{"quantize_locked":true}},
        {"do":"add_track","kind":"instrument","name":"Keys"},
        {"do":"add_region","track":"Keys","at":"1","length":"2 bars","notes":[["1.2.2.81","1/8",60,80],["1.3.2","1/8",60,80]]}
    ])).unwrap();
    let in_phase = |r: &Rig, edit: &Value| {
        let maps: Vec<_> = lengths
            .iter()
            .map(|&length| {
                let p = r.project();
                let frames = |c: &moss_project_model::Clip| Some(p.recording(c.source)?.frames);
                let clip = p.clips().find(|c| frames(c) == Some(length as u64));
                p.flex(clip.unwrap().source)
            })
            .collect();
        for (shorter, &length) in lengths.iter().enumerate().skip(1) {
            let length = length as f64;
            for heard in (0..lengths[shorter]).step_by(1000) {
                let [a, b] = [0, shorter].map(|i| maps[i].frame_at(heard as f64));
                assert!((a - b).abs() <= 1. || a.min(b) >= length, "{edit} {heard}");
            }
        }
    };
    for edit in [
        json!({"do":"quantize","grid":"1/8"}),
        json!({"do":"swing","grid":"1/8","amount":60}),
        json!({"do":"align","to":"r4","within":"1/8"}),
    ] {
        for regions in [json!("r1"), json!("r3"), json!(["r3", "r2", "r1"])] {
            let mut edit = edit.clone();
            edit["regions"] = regions.clone();
            let a = perform(&mut d, &mut r, json!([edit])).unwrap();
            assert!(a[0]["hits_moved"].as_u64().unwrap() > 0, "{a}");
            let named = regions.as_array().map_or(1, Vec::len);
            assert_eq!(
                a[0]["moved_with"].as_array().unwrap().len(),
                3 - named,
                "{edit} {a}"
            );
            in_phase(&r, &edit);
            let a = perform(&mut d, &mut r, json!([{"do":"reset_flex","regions":"r2"}])).unwrap();
            assert_eq!(a[0]["moved_with"], json!(["r1", "r3"]));
            let mut clips = r.project().clips();
            assert!(clips.all(|c| r.project().flex(c.source).is_empty()));
        }
    }
    for (region, others) in [("r1", ["r2", "r3"]), ("r3", ["r1", "r2"])] {
        let edit = json!({"do":"flex_marker","region":region,"hit":2,"by":"-20 ticks"});
        let a = perform(&mut d, &mut r, json!([edit])).unwrap();
        assert_eq!(a[0]["moved_with"], json!(others));
        in_phase(&r, &edit);
    }
}

#[test]
fn excluded_hits_make_no_edit() {
    let (mut d, mut r) = audio();
    let before = r.project().clone();
    let a = perform(
        &mut d,
        &mut r,
        json!([{"do":"quantize","regions":"r1","grid":"1/8","range":1}]),
    )
    .unwrap();
    assert_eq!(a[0]["hits_moved"], 0);
    assert!(r.project() == &before);
}

#[test]
fn quantize_reports_interpolation_and_switches() {
    let (mut d, mut r) = audio();
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"trim_region","region":"r1","to":"1.3"},
            {"do":"set_region","regions":"r1","follow_tempo":false}
        ]),
    )
    .unwrap();
    let before = d.read_region(&r, "r1", 0).unwrap()["events"].clone();
    let a = perform(
        &mut d,
        &mut r,
        json!([{"do":"quantize","regions":"r1","grid":"1 bar"}]),
    )
    .unwrap();
    let after = d.read_region(&r, "r1", 0).unwrap()["events"].clone();
    assert_ne!(before[1][0], after[1][0]);
    assert_eq!(a[0]["hits_moved"], 2);
    assert_eq!(a[0]["flex_enabled"], json!(["t1"]));
    assert_eq!(a[0]["follow_tempo_enabled"], json!(["r1"]));
}

#[test]
fn loops_are_reported_for_recordings_and_cuts() {
    for cut in [
        json!({"do":"slice_at_hits","regions":"r1"}),
        json!({"do":"split_regions","regions":"r1","at":["1.2","2"]}),
    ] {
        let (mut d, mut r) = audio();
        let a = perform(
            &mut d,
            &mut r,
            json!([
                {"do":"set_region","regions":"r1","loop_until":"5"},
                {"do":"quantize","regions":"r1","grid":"1/8"},cut
            ]),
        )
        .unwrap();
        assert_eq!(a[1]["shared_or_looped"], json!(["r1"]));
        let last = a[2]["regions"].as_array().unwrap().last().unwrap();
        assert_eq!(&a[2]["repeats"]["r1"], last);
    }
}

#[test]
fn moving_pitch_notes_also_reports_locked_markers() {
    let mut r = Rig::new("Anna");
    let path = r.folder().join("Voice.wav");
    let samples: Vec<_> = (0..96000)
        .map(|i| {
            let t = i as f64 / 48000.;
            let envelope = ((t - 0.1).min(1.5 - t) * 80.).clamp(0., 1.);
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
    r.until("voice", |r| {
        r.project().clips().len() == 1 && r.jobs().is_empty()
    });
    let mut d = ActionRunner::new("Agent");
    d.look(&r, &Pointing::default());
    let a=perform(&mut d,&mut r,json!([
        {"do":"duplicate_track","track":"t1","name":"Room","content":true},
        {"do":"add_group","name":"Pair","tracks":["t1","Room"],"settings":{"quantize_locked":true}},
        {"do":"set_strip","track":"t1","flex":"pitch"},
        {"do":"move_pitch_notes","region":"r1","numbers":[1],"by":"12 ticks"}
    ])).unwrap();
    assert_eq!(a[3]["moved_with"], json!(["r2"]));
    let maps: Vec<_> = r
        .project()
        .clips()
        .map(|c| r.project().flex(c.source))
        .collect();
    assert_eq!(maps[0], maps[1]);
    let quantize = json!({"do":"quantize","regions":"r1","grid":"1/4"});
    let a = perform(&mut d, &mut r, json!([quantize, quantize])).unwrap();
    assert!(a[0]["switched_to_slicing"].is_null());
    assert!(
        r.project()
            .clips()
            .all(|c| r.project().track(c.track).unwrap().flex
                == Some(moss_project_model::FlexMode::Pitch))
    );
    assert!(a[1]["switched_to_slicing"].is_null());
}

#[test]
fn shared_filters_publish_their_midi_limits() {
    for name in [
        "swing",
        "humanize",
        "delete_notes",
        "split_notes",
        "join_notes",
        "remove_overlaps",
        "change_notes",
        "change_speed",
        "legato",
        "transpose",
        "quantize",
    ] {
        let choose = &moss_actions::find(name)[0].schema()["properties"]["choose"];
        let fields = &choose["properties"];
        assert_eq!(fields["numbers"]["items"]["minimum"], 1, "{choose}");
        assert_eq!(fields["velocity"]["items"]["minimum"], 1, "{choose}");
        assert_eq!(fields["velocity"]["items"]["maximum"], 127, "{choose}");
    }
}

#[test]
fn setting_flex_names_only_regions_that_change_direction() {
    let (mut d, mut r) = audio();
    let result = perform(
        &mut d,
        &mut r,
        json!([
            {"do":"copy_regions","regions":"r1","to":"3"},
            {"do":"set_region","regions":"r1","reverse":true},
            {"do":"set_strip","track":"t1","flex":"slicing"},
            {"do":"set_strip","track":"t1","flex":"polyphonic"},
            {"do":"set_strip","track":"t1","flex":"pitch"},
            {"do":"set_strip","track":"t1","flex":"polyphonic"}
        ]),
    )
    .unwrap();
    for i in [2, 5] {
        assert_eq!(result[i]["plays_forward"], json!(["r1"]));
    }
    for i in [3, 4] {
        assert!(result[i]["plays_forward"].is_null());
    }
}

#[test]
fn separate_flex_edits_need_a_new_recording_even_after_reset() {
    let (mut d, mut r) = audio();
    refused(
        &mut d,
        &mut r,
        json!({"do":"flatten_takes","regions":"r1"}),
        &["pack_takes"],
    );
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"split_regions","regions":"r1","at":["2"]},
            {"do":"quantize","regions":"all","grid":"1/8"}
        ]),
    )
    .unwrap();
    for reset in [false, true] {
        if reset {
            perform(&mut d, &mut r, json!([{"do":"reset_flex","regions":"all"}])).unwrap();
        }
        join_and_undo(&mut d, &mut r);
    }
}

#[test]
fn read_flex_and_numbered_moves_skip_the_ends_of_pitch_notes() {
    let mut r = Rig::new("Anna");
    let path = r.folder().join("Verse.wav");
    let samples: Vec<_> = (0..240000)
        .map(|i| {
            let t = (i % 48000) as f64 / 48000.;
            let amplitude = ((t - 0.02).min(0.93 - t) * 100.).clamp(0., 1.);
            (0.4 * amplitude
                * (std::f64::consts::TAU * t * (220. + 20. * (i / 48000) as f64)).sin())
                as f32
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
    r.until("voice", |r| {
        r.project().clips().len() == 1 && r.jobs().is_empty()
    });
    let mut d = ActionRunner::new("Agent");
    d.look(&r, &Pointing::default());
    perform(
        &mut d,
        &mut r,
        json!([
            {"do":"set_strip","track":"t1","flex":"pitch"},
            {"do":"duplicate_track","track":"t1","name":"Plain","content":true},
            {"do":"move_pitch_notes","region":"r1","numbers":[3],"by":"1/32"},
            {"do":"duplicate_track","track":"t1","name":"Moved","content":true}
        ]),
    )
    .unwrap();
    let c = r.project().clips().next().unwrap();
    let notes = r.pitches_for(c.source).unwrap().notes;
    assert_eq!(notes.len(), 5);
    let read = d
        .read(
            &mut r,
            &Pointing::default(),
            json!({"kind":"flex","region":"r1"}),
        )
        .unwrap();
    assert_eq!(read["hits"][2]["frame"], notes[2].from, "{read}");
    perform(
        &mut d,
        &mut r,
        json!([{"do":"quantize","regions":["r2","r3"],"grid":"1/4"}]),
    )
    .unwrap();
    let at = |name: &str, frame| {
        let p = r.project();
        let clip = p
            .clips()
            .find(|c| p.track(c.track).unwrap().name == name)
            .unwrap();
        p.flex(clip.source).heard_at(frame)
    };
    for note in &notes {
        let start = note.from as f64;
        let plain = at("Plain", start);
        let moved = at("Moved", start);
        // The detector and the pitch analysis can disagree on the attack.
        assert!(
            moved <= plain.max(start) + 48.,
            "{start}: {plain} vs {moved}"
        );
    }
    let move_hit = perform(
        &mut d,
        &mut r,
        json!([{"do":"flex_marker","region":"r1","hit":3,"by":"-20 ms"}]),
    )
    .unwrap();
    assert_eq!(move_hit[0]["frame"], notes[2].from);
    refused(
        &mut d,
        &mut r,
        json!({"do":"move_pitch_notes","region":"r1","numbers":[3],"by":"1/16"}),
        &["to", "ms", "markers"],
    );
}
