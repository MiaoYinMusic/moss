//! Jobs from an agent's point of view. All audio stays in the offline rig.
#[path = "../../project-session/tests/support.rs"]
mod support;

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request};
use moss_project_model::ClipId;
use moss_project_session::{Format, LiveEvent};
use serde_json::{Value, json};
use std::time::Duration;
use support::Rig;

fn perform(d: &mut ActionRunner, s: &mut Rig, actions: Value) -> Result<Value, Problem> {
    let actions = if actions.is_array() {
        actions
    } else {
        json!([actions])
    };
    let req: Request = serde_json::from_value(json!({"label":"Test","actions":actions})).unwrap();
    for () in support::attempts() {
        if let Outcome::Done(answer) = d.perform(s, &Pointing::default(), &req)? {
            return Ok(answer);
        }
        s.tick();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("still waiting for analysis")
}
fn start(d: &mut ActionRunner, s: &mut Rig, a: Value) -> u64 {
    perform(d, s, a).unwrap()["job"].as_u64().unwrap()
}
fn finish(d: &mut ActionRunner, s: &mut Rig, n: u64) -> Value {
    for () in support::attempts() {
        s.tick();
        let job = d.job(s, n).unwrap();
        if job["finished"] == true {
            return job;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("job {n} stalled")
}
fn job(d: &mut ActionRunner, s: &mut Rig, a: Value) -> Value {
    let n = start(d, s, a);
    let answer = finish(d, s, n);
    assert!(answer["error"].is_null(), "{answer}");
    answer["result"].clone()
}
fn clicks(s: &Rig, name: &str) -> std::path::PathBuf {
    let path = s.folder().join(name);
    let mut samples = vec![0.; 48000];
    for i in 0..1200 {
        let x = (i as f32 * 0.3).sin() * (-(i as f32) / 200.).exp();
        samples[2400 + i] = x;
        samples[26400 + i] = x / 2.;
    }
    moss_media_files::write_wav(&path, &samples, 48000., 1, Format::Float32).unwrap();
    path
}
fn audio() -> (ActionRunner, Rig) {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let path = clicks(&s, "Kit.wav");
    job(
        &mut d,
        &mut s,
        json!({"do":"import_audio","path":path,"at":"1"}),
    );
    (d, s)
}
fn chord() -> (ActionRunner, Rig) {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    perform(&mut d,&mut s,json!([
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Pad"},
        {"do":"add_region","track":"Pad","at":"1","length":"3 bars","notes":[["1","3 bars","C3",100]]}
    ])).unwrap();
    (d, s)
}
#[test]
fn held_chord_and_no_lead_in_in_the_numbers() {
    let (mut d, mut s) = chord();
    let r = job(
        &mut d,
        &mut s,
        json!({"do":"measure","track":"Pad","from":"3","to":"4"}),
    );
    assert_eq!(r["frames"], 96000);
    assert!(r["peak_dbfs"].is_number(), "{r}");
    let silent = job(&mut d, &mut s, json!({"do":"measure","from":"5","to":"6"}));
    assert!(silent["peak_dbfs"].is_null(), "{silent}");
}
/// The note ends long before the range, so nothing rings on behind it, where `measure` stops
/// and a file goes on.
#[test]
fn an_export_has_the_numbers_of_measure() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    perform(&mut d,&mut s,json!([
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Pad"},
        {"do":"add_region","track":"Pad","at":"1","length":"4 bars","notes":[["1","2 bars","C3",100]]}
    ])).unwrap();
    for part in [json!({}), json!({"tracks":["Pad"]})] {
        let mut asks = [json!({"do":"measure"}), json!({"do":"export"})];
        for ask in &mut asks {
            (ask["from"], ask["to"]) = (json!("1"), json!("5"));
            for (key, value) in part.as_object().unwrap() {
                ask[key] = value.clone();
            }
        }
        let [measured, exported] = asks.map(|ask| job(&mut d, &mut s, ask));
        let measured = match measured["rows"].as_array() {
            None => measured,
            Some(_) => job(
                &mut d,
                &mut s,
                json!({"do":"measure","track":"Pad","from":"1","to":"5"}),
            ),
        };
        assert!(measured["loudness_lufs"].is_number(), "{measured}");
        let levels = &exported["levels"];
        assert_eq!(levels.as_array().unwrap().len(), 1, "{exported}");
        for key in ["loudness_lufs", "true_peak_dbtp"] {
            assert_eq!(levels[0][key], measured[key], "{key}: {exported}");
        }
    }
    let silent = job(&mut d, &mut s, json!({"do":"export","from":"6","to":"7"}));
    let nothing = json!([{"loudness_lufs":null,"true_peak_dbtp":null}]);
    assert_eq!(silent["levels"], nothing);
}
/// Somebody clicks Reset in the window of the Limiter, plays the whole song and stops once.
#[test]
fn a_limiter_counts_a_song_with_a_stop_as_measure_does() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    // 12 bars of 2 seconds: soft, loud, and in between.
    let notes: Vec<Value> = (0..48)
        .flat_map(|beat| {
            let at = format!("{}.{}", 1 + beat / 4, 1 + beat % 4);
            let velocity = [30, 120, 70][beat / 16];
            let key = move |key| json!([at, "1/8", key, velocity]);
            ["C2", "G3", "E4"].map(key)
        })
        .collect();
    perform(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Pad"},
            {"do":"add_region","track":"Pad","at":"1","length":"12 bars","notes":notes},
            {"do":"add_effect","track":"Stereo Out","effect":"Limiter","knobs":{"Input Gain":12}}
        ]),
    )
    .unwrap();
    s.tick();
    let slots = s.project().slots_in_use();
    let limiter = { slots }.find(|slot| s.effect_loudness(slot.id).is_some());
    let slot = limiter.expect("the Limiter").id;
    s.play_from(0);
    s.restart_effect_loudness(slot);
    s.play_for(Duration::from_millis(13_300));
    s.stop();
    s.play_for(Duration::from_secs(5));
    s.play();
    s.play_for(Duration::from_millis(10_700));
    let counted = s.effect_loudness(slot).unwrap().integrated;
    s.stop();
    let measured = job(&mut d, &mut s, json!({"do":"measure","from":"1","to":"13"}));
    let measured = measured["loudness_lufs"].as_f64().unwrap();
    assert!((counted - measured).abs() < 0.2, "{counted} and {measured}");
}
#[test]
fn midi_region_explains_the_track_range() {
    let (mut d, mut s) = chord();
    let r = job(&mut d, &mut s, json!({"do":"measure","region":"r1"}));
    assert_eq!(r["frames"], 288000);
    assert!(r["remarks"].to_string().contains("t1"));
}
#[test]
fn output_is_the_mix() {
    let (mut d, mut s) = audio();
    let mix = job(&mut d, &mut s, json!({"do":"measure"}));
    assert_eq!(
        mix,
        job(&mut d, &mut s, json!({"do":"measure","track":"Stereo Out"}))
    );
}
#[test]
fn isolated_strips_explain_what_is_missing() {
    let (mut d, mut s) = audio();
    for a in [
        json!({"mute":true}),
        json!({"mute":false,"output":"No Output"}),
    ] {
        let mut set = a;
        set["track"] = json!("Kit");
        set["do"] = json!("set_strip");
        perform(&mut d, &mut s, set).unwrap();
        let r = job(&mut d, &mut s, json!({"do":"measure","track":"Kit"}));
        assert!(
            r["peak_dbfs"].is_number() && r["remarks"].to_string().contains("t1"),
            "{r}"
        );
    }
}
#[test]
fn measuring_together_matches_individual_rows_without_scratch_files() {
    let (mut d, mut s) = chord();
    perform(
        &mut d,
        &mut s,
        json!({"do":"add_track","kind":"audio","name":"Empty"}),
    )
    .unwrap();
    let tracks = ["Empty", "Pad", "Stereo Out"];
    let measure = |tracks: &[&str]| json!({"do":"measure","tracks":tracks,"each":"1 beat","from":"2","to":"2.3"});
    let n = start(&mut d, &mut s, measure(&tracks));
    let check = |s: &moss_project_session::Session| {
        assert!(!std::fs::read_dir(s.path().unwrap()).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("moss-measure-")
        }))
    };
    check(&s);
    s.until("all strips rendered", |s| {
        check(s);
        s.bounce_jobs().next().is_none()
    });
    let together = finish(&mut d, &mut s, n);
    let mut expected = Vec::new();
    for track in tracks {
        let one = job(&mut d, &mut s, measure(&[track]));
        expected.extend(one["rows"].as_array().unwrap().iter().cloned());
    }
    assert_eq!(together["result"]["rows"], json!(expected));
    assert!(expected[0][3].is_null() && expected[2][3].is_number());
}

#[test]
fn one_table_in_request_order_with_clipped_sections() {
    let (mut d, mut s) = chord();
    perform(
        &mut d,
        &mut s,
        json!([
            {"do":"duplicate_track","content":true,"track":"Pad","name":"Keys"},
            {"do":"add_section","name":"A","length":"1 bar"},
            {"do":"add_section","name":"B","length":"2 bars"}
        ]),
    )
    .unwrap();
    let r = job(
        &mut d,
        &mut s,
        json!({"do":"measure","tracks":["Keys","Pad"],"each":"section","from":"1.3","to":"3"}),
    );
    assert_eq!(
        r["columns"],
        json!([
            "track",
            "from",
            "to",
            "peak_dbfs",
            "rms_dbfs",
            "loudness_lufs",
            "bands_dbfs"
        ])
    );
    let rows = r["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0][1], "1.3");
    assert_eq!(rows[0][2], "2");
    assert_eq!(rows[1][2], "3");
    assert_eq!(rows[2][0], "t1");
    assert_ne!(rows[0][0], rows[2][0]);
    assert!(rows[3][5].is_number());
    let r = job(
        &mut d,
        &mut s,
        json!({"do":"measure","tracks":["Pad","Stereo Out"]}),
    );
    assert_eq!(r["rows"].as_array().unwrap().len(), 2);
    let bad = perform(
        &mut d,
        &mut s,
        json!({"do":"measure","tracks":["Keys","Pad"],"each":"1 beat","to":"64"}),
    )
    .unwrap_err();
    assert!(bad.text.contains("500"));
}
#[test]
fn beat_rows_keep_filter_history() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let path = s.folder().join("Constant.wav");
    moss_media_files::write_wav(&path, &vec![0.5; 48000], 48000., 1, Format::Float32).unwrap();
    job(
        &mut d,
        &mut s,
        json!({"do":"import_audio","path":path,"at":"1"}),
    );
    let r = job(
        &mut d,
        &mut s,
        json!({"do":"measure","each":"1 beat","to":"1.3"}),
    );
    assert!(r["rows"][0][5].is_number(), "{r}");
    assert!(r["rows"][1][5].is_null(), "{r}");
    assert_eq!(r["rows"][0][4], r["rows"][1][4]);
}
#[test]
fn attacks_have_song_seconds_strength_and_spectrum() {
    let (mut d, mut s) = audio();
    for a in [
        json!({"do":"measure","region":"r1","each":"hit"}),
        json!({"do":"measure","track":"Kit","each":"hit"}),
    ] {
        let r = job(&mut d, &mut s, a);
        let rows = r["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 2, "{r}");
        assert_eq!(rows[0][6].as_array().unwrap().len(), 6);
        assert!((rows[1][7].as_f64().unwrap() - 0.55).abs() < 0.03, "{r}");
        assert!(rows[1][8].is_number());
    }
}
#[test]
fn collected_results_are_repeatable_and_unknown_jobs_list_pending_numbers() {
    let (mut d, mut s) = audio();
    let n = start(&mut d, &mut s, json!({"do":"measure","region":"r1"}));
    assert!(
        d.job(&mut s, 999)
            .unwrap_err()
            .text
            .contains(&n.to_string())
    );
    let r = finish(&mut d, &mut s, n);
    assert_eq!(d.job(&mut s, n).unwrap(), r);
    for _ in 0..100 {
        let i = start(&mut d, &mut s, json!({"do":"measure","region":"r1"}));
        assert!(d.cancel(&mut s, i));
        let cancelled = finish(&mut d, &mut s, i);
        assert_eq!(d.job(&mut s, i).unwrap(), cancelled);
    }
    assert!(d.job(&mut s, n).is_err());
}
#[test]
fn missing_import_files_fail_in_the_job() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let before = s.editor().document().clone();
    for (action, name) in [
        ("import_audio", "Missing.wav"),
        ("import_midi", "Missing.mid"),
    ] {
        let path = s.folder().join(name);
        let n = start(&mut d, &mut s, json!({"do":action,"path":path,"at":"1"}));
        let r = finish(&mut d, &mut s, n);
        let error = r["error"].as_str().unwrap();
        assert!(
            error.contains(&format!("File not found at {}.", path.display())),
            "{r}"
        );
        assert!(r["result"].is_null(), "{r}");
        assert_eq!(&before, s.editor().document());
    }
}
#[test]
fn many_paths_are_one_edit_or_none() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let a = clicks(&s, "Z.wav");
    let b = clicks(&s, "A.wav");
    let missing = s.folder().join("missing.wav");
    let before = s.editor().document().clone();
    let n = start(
        &mut d,
        &mut s,
        json!({"do":"import_audio","paths":[a,missing],"at":"2"}),
    );
    let r = finish(&mut d, &mut s, n);
    let error = format!("Check file 2. File not found at {}.", missing.display());
    assert!(r["error"].as_str().unwrap().starts_with(&error), "{r}");
    assert!(r["result"].is_null(), "{r}");
    assert_eq!(&before, s.editor().document());
    let store = moss_media_files::Store::open(s.song().join("files")).unwrap();
    assert!(store.list().unwrap().is_empty());
    let r = job(
        &mut d,
        &mut s,
        json!({"do":"import_audio","paths":[a,b],"at":"2"}),
    );
    assert_eq!(r["regions"], json!(["r1", "r2"]));
    assert_eq!(r["tracks"], json!(["t1", "t2"]));
    let tracks = s.project().tracks_in_order();
    assert_eq!(tracks[0].name, "Z");
    assert_eq!(tracks[1].name, "A");
    assert!(
        s.project()
            .clips()
            .all(|c| c.start == 4 * moss_project_model::TICKS_PER_QUARTER)
    );
    d.undo(&mut s, r["step"].as_u64().unwrap()).unwrap();
    assert!(s.project().tracks_in_order().is_empty());
}
#[test]
fn disappearing_destination_is_named() {
    let (mut d, mut s) = audio();
    let path = clicks(&s, "Other.wav");
    let n = start(
        &mut d,
        &mut s,
        json!({"do":"import_audio","path":path,"track":"Kit","at":"1"}),
    );
    perform(&mut d, &mut s, json!({"do":"delete_track","track":"Kit"})).unwrap();
    let r = finish(&mut d, &mut s, n);
    let text = r["result"]["remarks"].to_string();
    assert!(
        text.contains("t1") && text.contains("t2") && text.contains("r2"),
        "{r}"
    );
}
#[test]
fn midi_import_reports_program_changes() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let path = s.folder().join("Phrase.mid");
    std::fs::write(&path,b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk\0\0\0\x0f\0\xc0\x03\0\x90\x3c\x40\x60\x80\x3c\0\0\xff\x2f\0").unwrap();
    let r = job(
        &mut d,
        &mut s,
        json!({"do":"import_midi","path":path,"at":"1"}),
    );
    assert!(r["remarks"].to_string().contains("program changes"), "{r}");
}
#[test]
fn sampler_describes_its_fresh_strip() {
    let (mut d, mut s) = audio();
    perform(
        &mut d,
        &mut s,
        json!({"do":"set_strip","track":"Kit","volume_db":-12,"pan":25}),
    )
    .unwrap();
    let r = job(&mut d, &mut s, json!({"do":"slice_region","region":"r1"}));
    for setting in ["volume", "pan", "output", "sends", "effects"] {
        assert!(r["remarks"].to_string().contains(setting), "{r}");
    }
}
#[test]
fn changing_an_effect_cancels_conversion() {
    let (mut d, mut s) = audio();
    perform(
        &mut d,
        &mut s,
        json!({"do":"add_effect","track":"Kit","effect":"Gain"}),
    )
    .unwrap();
    let n = start(
        &mut d,
        &mut s,
        json!({"do":"slice_region","region":"r1","at":"flex"}),
    );
    perform(
        &mut d,
        &mut s,
        json!({"do":"set_effect","slot":"s1","bypass":true}),
    )
    .unwrap();
    let before = s.editor().document().clone();
    let r = finish(&mut d, &mut s, n);
    assert!(
        r["error"]
            .as_str()
            .is_some_and(|e| e.contains("again") && e.contains("r1")),
        "{r}"
    );
    assert_eq!(&before, s.editor().document());
}
#[test]
fn normalization_returns_the_absolute_gains() {
    let (mut d, mut s) = audio();
    perform(
        &mut d,
        &mut s,
        json!({"do":"set_region","regions":"r1","gain_db":-12}),
    )
    .unwrap();
    let r = job(
        &mut d,
        &mut s,
        json!({"do":"normalize_regions","regions":"r1","true_peak_dbtp":-3,"group":"all"}),
    );
    assert_eq!(
        r["gain_db"]["r1"],
        s.project().clips().next().unwrap().gain_db
    );
}
#[test]
fn cancelled_export_releases_the_folder() {
    let (mut d, mut s) = audio();
    let n = start(&mut d, &mut s, json!({"do":"export"}));
    assert!(d.cancel(&mut s, n));
    assert!(finish(&mut d, &mut s, n)["error"].is_string());
    assert!(!s.song().join("Export 1").exists());
}
fn inputs() -> (ActionRunner, Rig) {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    s.use_offline_input(2);
    perform(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"audio","name":"A"},
            {"do":"add_track","kind":"audio","name":"B"},
            {"do":"add_track","kind":"audio","name":"C"}
        ]),
    )
    .unwrap();
    for a in [
        json!({"do":"set_track_inputs","tracks":["A","B"],"first":1}),
        json!({"do":"set_track_inputs","tracks":["C"],"first":2}),
    ] {
        perform(&mut d, &mut s, a).unwrap();
    }
    (d, s)
}
#[test]
fn each_input_goes_to_the_first_named_strip() {
    let (mut d, mut s) = inputs();
    for tracks in [json!(["A", "B", "C"]), json!(["A", "C", "B"])] {
        let r = perform(
            &mut d,
            &mut s,
            json!({"do":"arm_tracks","tracks":tracks,"on":true,"alone":true}),
        )
        .unwrap();
        let armed = &r["done"][0]["tracks"];
        assert_eq!(armed[0]["armed"], true);
        assert_eq!(armed[1]["armed"], true, "{r}");
        assert_eq!(armed[2]["armed"], false);
    }
}
#[test]
fn unwritable_inputs_leave_both_arms_untouched() {
    let (mut d, mut s) = inputs();
    perform(
        &mut d,
        &mut s,
        json!({"do":"arm_tracks","tracks":["A","B"],"on":true}),
    )
    .unwrap();
    // Nothing can take the place of a folder.
    let (local, moved) = (s.song().join("local"), s.folder().join("local"));
    std::fs::rename(&local, &moved).unwrap();
    std::fs::create_dir(&local).unwrap();
    let result = perform(
        &mut d,
        &mut s,
        json!({"do":"set_track_inputs","tracks":["A"],"first":2}),
    );
    std::fs::remove_dir(&local).unwrap();
    std::fs::rename(moved, local).unwrap();
    assert!(result.is_err());
    let ids = s.project().tracks_in_order();
    assert_eq!(s.track_input(ids[0].id).first, 0);
    assert!(s.track_state(ids[1].id).armed);
}

fn backing_alias() -> (ActionRunner, Rig, ClipId) {
    let (mut d, mut s) = chord();
    perform(
        &mut d,
        &mut s,
        json!([
            {"do":"copy_regions","regions":"r1","alias":true,"to":"4","as":"alias"},
            {"do":"set_region","regions":"alias","name":"Backing"}
        ]),
    )
    .unwrap();
    let alias = s
        .project()
        .clips()
        .find(|c| c.name == "Backing")
        .unwrap()
        .id;
    (d, s, alias)
}

#[test]
fn a_recording_protects_the_existing_notes() {
    let (mut d, mut s, alias) = backing_alias();
    let (other, _) = s.add_instrument("Keys");
    s.arm_track(other, true);
    let backing = s.project().clip(alias).unwrap().clone();
    assert!(
        s.project()
            .clips()
            .any(|c| c.id != alias && c.source == backing.source)
    );
    let notes = s.project().notes(backing.source);
    s.play_from(backing.start);
    s.record().unwrap();
    let beat = std::time::Duration::from_millis(500);
    s.play_for(beat);
    s.play_live(LiveEvent::NoteOn {
        key: 64,
        velocity: 80,
    });
    let before = s.editor().document().clone();
    let history = s.editor().history_len();
    let stretch = json!({"do":"stretch_midi","regions":"r2","ratio":0.5});
    for a in [
        json!({"do":"delete_notes","regions":"r1"}),
        json!({"do":"change_notes","regions":"r1","velocity":25}),
        json!([
            {"do":"delete_notes","regions":"r1"},
            {"do":"delete_regions","regions":["r1","r2"]}
        ]),
        stretch.clone(),
    ] {
        let err = perform(&mut d, &mut s, a).unwrap_err();
        assert!(err.text.contains("Stop recording"), "{err}");
        assert_eq!(&before, s.editor().document());
        assert_eq!(s.editor().history_len(), history);
        let clip = s.project().clip(alias).unwrap();
        assert_eq!(clip.source, backing.source);
        assert_eq!(s.project().notes(clip.source), notes);
    }
    s.play_for(beat);
    s.play_live(LiveEvent::NoteOff { key: 64 });
    s.stop();
    let take = s.project().performance(other).notes;
    assert_eq!(take.len(), 1);
    assert_eq!(take[0].key, 64);

    let done = perform(&mut d, &mut s, stretch).unwrap();
    assert!(done["step"].is_number(), "{done}");
    let clip = s.project().clip(alias).unwrap();
    assert_ne!(clip.source, backing.source);
    assert_eq!(clip.length, backing.length / 2);
    assert_eq!(
        s.project().notes(clip.source)[0].length,
        notes[0].length / 2
    );
    assert_eq!(s.project().notes(backing.source), notes);
}

#[test]
fn a_recording_allows_an_alias_to_get_identical_notes() {
    let (mut d, mut s, alias) = backing_alias();
    let (other, _) = s.add_instrument("Keys");
    s.arm_track(other, true);
    let source = s.project().clip(alias).unwrap().source;
    s.record().unwrap();
    let copy = json!({"do":"make_independent","regions":"r2"});
    let done = perform(&mut d, &mut s, copy).unwrap();
    let step = done["step"].as_u64().unwrap();
    assert_ne!(s.project().clip(alias).unwrap().source, source);
    d.undo(&mut s, step).unwrap();
    assert_eq!(s.project().clip(alias).unwrap().source, source);
    s.cancel_recording();
}

#[test]
fn a_recording_protects_the_original_notes_when_their_regions_get_copies() {
    let (mut d, mut s, alias) = backing_alias();
    let (other, _) = s.add_instrument("Keys");
    s.arm_track(other, true);
    let source = s.project().clip(alias).unwrap().source;
    let actions = json!([
        {"do":"copy_regions","regions":"r1","alias":true,"to":"7","as":"linked"},
        {"do":"make_independent","regions":["r1","r2"]},
        {"do":"delete_notes","regions":"linked"}
    ]);
    s.record().unwrap();
    let before = s.editor().document().clone();
    let history = s.editor().history_len();
    let err = perform(&mut d, &mut s, actions.clone()).unwrap_err();
    assert!(err.text.contains("Stop recording"), "{err}");
    assert_eq!(s.editor().document(), &before);
    assert_eq!(s.editor().history_len(), history);
    s.cancel_recording();

    let done = perform(&mut d, &mut s, actions).unwrap();
    assert!(done["step"].is_number(), "{done}");
    assert_ne!(s.project().clip(alias).unwrap().source, source);
    assert!(s.project().notes(source).is_empty());
    assert!(s.project().clips().any(|c| c.source == source));
}

#[test]
fn a_recording_protects_an_alias_from_undo_and_redo_of_a_stretch() {
    let (mut d, mut s, alias) = backing_alias();
    let (other, _) = s.add_instrument("Keys");
    s.arm_track(other, true);
    let original = s.project().clip(alias).unwrap().source;
    let stretch = json!({"do":"stretch_midi","regions":"r2","ratio":0.5});
    let done = perform(&mut d, &mut s, stretch).unwrap();
    let mut step = done["step"].as_u64().unwrap();
    let stretched = s.project().clip(alias).unwrap().source;
    assert_ne!(stretched, original);
    for (before, after) in [(stretched, original), (original, stretched)] {
        s.record().unwrap();
        let history = s.editor().history_len();
        let err = d.undo(&mut s, step).unwrap_err();
        assert!(err.text.contains("Stop recording"), "{err}");
        assert_eq!(s.editor().history_len(), history);
        assert_eq!(s.project().clip(alias).unwrap().source, before);
        s.cancel_recording();

        step = d.undo(&mut s, step).unwrap()["step"].as_u64().unwrap();
        assert_eq!(s.project().clip(alias).unwrap().source, after);
    }
}

#[test]
fn permission_names_only_the_winners_of_each_input() {
    let (mut d, mut s) = inputs();
    // A uses input 1. C wins input 2 over B.
    d.set_microphone_denied(Some("Allow microphone access in System Settings."));
    let err = perform(
        &mut d,
        &mut s,
        json!({"do":"arm_tracks","tracks":["C","B","A"],"on":true}),
    )
    .unwrap_err();
    assert!(
        err.text.contains("t3") && err.text.contains("t1") && !err.text.contains("t2"),
        "{}",
        err.text
    );
}

#[test]
fn denied_microphone_changes_no_arms() {
    let (mut d, mut s) = inputs();
    perform(
        &mut d,
        &mut s,
        json!({"do":"arm_tracks","tracks":["B"],"on":true}),
    )
    .unwrap();
    d.set_microphone_denied(Some("Allow microphone access in System Settings."));
    let err = perform(
        &mut d,
        &mut s,
        json!({"do":"arm_tracks","tracks":["C"],"on":true}),
    )
    .unwrap_err();
    assert!(err.text.contains("microphone") && err.text.contains("t3"));
    let ids = s.project().tracks_in_order();
    assert!(s.track_state(ids[1].id).armed);
    assert!(!s.track_state(ids[2].id).armed);
    perform(
        &mut d,
        &mut s,
        json!({"do":"arm_tracks","tracks":["B"],"on":false}),
    )
    .unwrap();
}

/// Two microphones on inputs 1 and 2, all in one request.
fn new_microphones() -> Value {
    json!([
        {"do":"add_track","kind":"audio","name":"Left","as":"left"},
        {"do":"add_track","kind":"audio","name":"Right","as":"right"},
        {"do":"set_track_inputs","tracks":["left","right"],"first":1},
        {"do":"monitor_tracks","tracks":["left","right"],"on":true},
        {"do":"arm_tracks","tracks":["left","right"],"on":true}
    ])
}

#[test]
fn one_request_makes_tracks_that_are_ready_for_a_recording() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    s.use_offline_input(2);
    let before = s.history().len();
    let r = perform(&mut d, &mut s, new_microphones()).unwrap();
    assert!(r["step"].is_number(), "{r}");
    assert_eq!(s.history().len(), before + 1);
    let state = |first| json!({"first":first,"stereo":false,"monitoring":true,"armed":true});
    for (i, id) in ["t1", "t2"].into_iter().enumerate() {
        let track = s.project().tracks_in_order()[i].id;
        let now = s.track_state(track);
        assert_eq!(usize::from(s.track_input(track).first), i);
        assert!(now.monitoring && now.armed);
        let mut told = r["done"][4]["tracks"][i].clone();
        assert_eq!(told["track"], id);
        told.as_object_mut().unwrap().remove("track");
        assert_eq!(told, state(i + 1), "{r}");
        let query = json!({"kind":"strip","track":id});
        let strip = d.read(&mut s, &Pointing::default(), query).unwrap();
        assert_eq!(strip["monitoring"], true, "{strip}");
    }
    let off = json!({"do":"monitor_tracks","tracks":["Left"],"on":false});
    let r = perform(&mut d, &mut s, off).unwrap();
    assert_eq!(r["done"][0]["tracks"][0]["monitoring"], false);
    assert!(r["step"].is_null());
    let wrong = json!({"do":"monitor_tracks","tracks":["Stereo Out"],"on":true});
    let why = perform(&mut d, &mut s, wrong).unwrap_err();
    assert!(why.text.contains("audio tracks"), "{why}");
}

#[test]
fn a_refused_microphone_leaves_new_tracks_that_can_be_taken_back() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    s.use_offline_input(2);
    d.set_microphone_denied(Some("Allow microphone access in System Settings."));
    let request: Request =
        serde_json::from_value(json!({"label":"Record","id":"one","actions":new_microphones()}))
            .unwrap();
    let mut answers = Vec::new();
    for _ in 0..2 {
        let Outcome::Done(r) = d.perform(&mut s, &Pointing::default(), &request).unwrap() else {
            panic!("there is nothing to wait for");
        };
        assert_eq!(s.project().tracks_in_order().len(), 2);
        answers.push(r);
    }
    let r = &answers[0];
    assert!(answers[1]["repeated"].is_string());
    assert_eq!(r["done"], answers[1]["done"]);
    assert!(r["done"][2]["error"].is_null(), "{r}");
    let error = |i: usize| r["done"][i]["error"].as_str().unwrap().to_owned();
    assert!(error(3).contains("t1, t2 — Allow microphone access"), "{r}");
    assert!(error(4).contains("action 4"), "{r}");
    let tracks: Vec<_> = (s.project().tracks_in_order().iter().map(|t| t.id)).collect();
    assert_eq!(s.track_input(tracks[1]).first, 1);
    assert!((tracks.iter()).all(|id| !s.track_state(*id).monitoring && !s.track_state(*id).armed));

    d.undo(&mut s, r["step"].as_u64().unwrap()).unwrap();
    assert!(s.project().tracks_in_order().is_empty());
}

#[test]
fn an_unknown_monitor_track_rolls_back_the_edits_before_it() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let mut actions = new_microphones();
    actions[3]["tracks"] = json!(["Missing"]);
    let before = s.editor().document().clone();
    let error = perform(&mut d, &mut s, actions).unwrap_err();
    assert!(
        error.text.contains("action 4") && error.text.contains("Missing"),
        "{error}"
    );
    assert_eq!(s.editor().document(), &before);
}

#[test]
fn only_what_prepares_a_recording_can_follow_edits() {
    let (mut d, mut s) = inputs();
    let before = s.editor().document().clone();
    let add = json!({"do":"add_track","kind":"audio","name":"D"});
    let arm = json!({"do":"arm_tracks","tracks":["A"],"on":true});
    for (actions, why) in [
        (
            json!([add, {"do":"solo_tracks","tracks":["A"],"on":true}]),
            "action 2: solo_tracks: send this action alone",
        ),
        (
            json!([add, {"do":"measure","from":"1","to":"2"}]),
            "action 2: measure: send this action alone",
        ),
        (
            json!([add, arm, {"do":"measure","from":"1","to":"2"}]),
            "action 3: measure: send this action alone",
        ),
        (
            json!([arm, add]),
            "action 2: add_track: put this before arm_tracks",
        ),
        (
            json!([add, arm, {"do":"add_track","kind":"vocals"}]),
            "action 3: add_track",
        ),
    ] {
        let error = perform(&mut d, &mut s, actions).unwrap_err();
        assert!(error.text.contains(why), "{error}");
        assert_eq!(&before, s.editor().document());
        let a = s.project().tracks_in_order()[0].id;
        assert!(!s.track_state(a).armed && !s.track_state(a).soloed);
    }
}

#[test]
fn failure_of_the_second_settings_write_does_not_change_inputs_on_reopen() {
    let (mut d, mut s) = inputs();
    let local = s.song().join("local");
    let saved = s.folder().join("saved-local");
    std::fs::rename(&local, &saved).unwrap();
    std::fs::create_dir(&local).unwrap();
    let result = perform(
        &mut d,
        &mut s,
        json!({"do":"set_track_inputs","tracks":["A"],"first":2}),
    );
    std::fs::remove_dir(&local).unwrap();
    std::fs::rename(saved, local).unwrap();
    assert!(result.is_err());
    s.open();
    let a = s.project().tracks_in_order()[0].id;
    assert_eq!(s.track_input(a).first, 0);
}

#[test]
fn hit_analysis_waits_inside_the_job() {
    let (mut d, mut s) = audio();
    // No tick since the import committed. Analysis has yet to be collected.
    let req: Request = serde_json::from_value(json!({"label":"Locate","actions":[
        {"do":"measure","region":"r1","each":"hit"}
    ]}))
    .unwrap();
    let Outcome::Done(answer) = d.perform(&mut s, &Pointing::default(), &req).unwrap() else {
        panic!("the caller needs a job number even while hits are loading");
    };
    let r = finish(&mut d, &mut s, answer["job"].as_u64().unwrap());
    assert_eq!(r["result"]["rows"].as_array().unwrap().len(), 2);
}

#[test]
fn a_hit_is_measured_on_the_side_of_a_cut_where_it_is_loudest() {
    for (at_the_start, reversed) in [(false, false), (true, false), (true, true)] {
        let mut s = Rig::new("Anna");
        let (whole, found) = s.import_growing_hits(&[27_024, 51_024]);
        let hit = found.transients[1];
        // Up to 0.2.14, Moss has sliced at the loudest moment.
        let cut = if at_the_start { hit.frame } else { hit.loudest };
        let cuts = [cut as i64, 60_000];
        let pieces = s.edit(|e| e.slice_clip(whole, &cuts)).unwrap();
        if reversed {
            s.edit(|e| e.set_region_reverse(&pieces[1..2], true))
                .unwrap();
        }
        let mut d = ActionRunner::new("Band");
        d.look(&s, &Pointing::default());
        for region in ["r1", "r2"] {
            let question = json!({"do":"measure","region":region,"each":"hit"});
            let answer = job(&mut d, &mut s, question);
            let rows = answer["rows"].as_array().map(Vec::len);
            assert_eq!(
                rows,
                Some(1),
                "{region}, {at_the_start}, {reversed}: {answer}"
            );
        }
    }
}

/// Played backwards, the attack is the end of the sound.
#[test]
fn a_reversed_hit_is_measured_while_it_is_heard() {
    let mut s = Rig::new("Anna");
    let (clip, _) = s.import_growing_hits(&[27_024]);
    let mut d = ActionRunner::new("Band");
    d.look(&s, &Pointing::default());
    let mut peak = |s: &mut Rig| {
        let question = json!({"do":"measure","region":"r1","each":"hit"});
        let answer = job(&mut d, s, question);
        answer["rows"][0][3].as_f64()
    };
    let forwards = peak(&mut s).unwrap();
    s.edit(|e| e.set_region_reverse(&[clip], true)).unwrap();
    let backwards = peak(&mut s).expect("not silence");
    assert!((forwards - backwards).abs() < 3., "{forwards} {backwards}");
}

#[test]
fn starting_playback_in_the_middle_chases_the_held_chord() {
    let (_, mut s) = chord();
    let duration = std::time::Duration::from_millis(200);
    s.tick();
    s.play_from(8 * moss_project_model::TICKS_PER_QUARTER);
    assert!(s.play_for(duration).iter().any(|x| x.abs() > 0.01));
    s.stop();
    s.play_from(0);
    assert!(s.play_for(duration).iter().any(|x| x.abs() > 0.01));
    s.stop();
}

#[test]
fn batch_import_requires_one_to_sixty_four_paths_and_no_track() {
    let (mut d, mut s) = audio();
    let file = clicks(&s, "Again.wav");
    let before = s.editor().document().clone();
    for a in [
        json!({"do":"import_audio","paths":[],"at":"1"}),
        json!({"do":"import_audio","paths":vec![&file;65],"at":"1"}),
        json!({"do":"import_audio","paths":[file],"path":file,"at":"1"}),
        json!({"do":"import_audio","paths":[file],"track":"Kit","at":"1"}),
    ] {
        assert!(perform(&mut d, &mut s, a).is_err());
    }
    assert_eq!(s.editor().document(), &before);
}

#[test]
fn cancelled_export_never_removes_a_file_somebody_added() {
    let (mut d, mut s) = audio();
    let n = start(&mut d, &mut s, json!({"do":"export","tracks":["Kit"]}));
    let other = s.song().join("Export 1/Keep");
    std::fs::write(&other, b"mine").unwrap();
    assert!(d.cancel(&mut s, n));
    assert!(finish(&mut d, &mut s, n)["error"].is_string());
    assert_eq!(std::fs::read(other).unwrap(), b"mine");
}

#[test]
fn measuring_a_split_preserves_the_attack() {
    compare_last_bar(json!([{"do":"split_regions","regions":"r1","at":["3"]}]));
}

#[test]
fn measuring_a_pedal_preserves_the_attack() {
    compare_last_bar(
        json!([{"do":"change_notes","regions":"r1","length":"1 beat"},
            {"do":"write_controller","region":"r1","controller":"pedal","from":"1","to":"4","points":[["1",1]]}]),
    );
}

fn compare_last_bar(edit: Value) {
    let (mut d, mut s) = chord();
    perform(&mut d, &mut s, edit).unwrap();
    let full = job(
        &mut d,
        &mut s,
        json!({"do":"measure","track":"Pad","from":"1","to":"4","each":"1 bar"}),
    );
    let last = job(
        &mut d,
        &mut s,
        json!({"do":"measure","track":"Pad","from":"3","to":"4"}),
    );
    assert!(full["rows"][2][4].is_number(), "{full}");
    assert_eq!(last["rms_dbfs"], full["rows"][2][4], "{last}");
}

#[test]
fn a_region_range_measures_only_the_requested_part() {
    let (mut d, mut s) = audio();
    perform(
        &mut d,
        &mut s,
        json!({"do":"set_region","regions":"r1","gain_db":-12}),
    )
    .unwrap();
    let first = job(
        &mut d,
        &mut s,
        json!({"do":"measure","region":"r1","to":"1.2"}),
    );
    let last = job(
        &mut d,
        &mut s,
        json!({"do":"measure","region":"r1","from":"1.2","to":"5"}),
    );
    assert!(first["peak_dbfs"].as_f64().unwrap() > -1.);
    assert!(
        (last["peak_dbfs"].as_f64().unwrap() + 6.).abs() < 0.3,
        "{last}"
    );
    let bad = perform(
        &mut d,
        &mut s,
        json!({"do":"measure","region":"r1","from":"2"}),
    )
    .unwrap_err();
    assert!(bad.text.contains("r1"));
    perform(
        &mut d,
        &mut s,
        json!({"do":"set_region","regions":"r1","loop_until":"3"}),
    )
    .unwrap();
    let again = job(
        &mut d,
        &mut s,
        json!({"do":"measure","region":"r1","from":"2","to":"2.2"}),
    );
    assert_eq!(again["peak_dbfs"], first["peak_dbfs"]);
    let (mut d, mut s) = chord();
    let r = job(
        &mut d,
        &mut s,
        json!({"do":"measure","region":"r1","from":"3","to":"5"}),
    );
    assert_eq!(r["frames"], 96000);
    assert!(r["rms_dbfs"].is_number());
}

#[test]
fn silent_rows_and_missing_instruments_are_named_once() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    perform(&mut d,&mut s,json!([
        {"do":"add_track","kind":"instrument","name":"Keys"},
        {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1","1 beat","C3",90]]},
        {"do":"add_track","kind":"audio","name":"Mic"}
    ])).unwrap();
    let r = job(
        &mut d,
        &mut s,
        json!({"do":"measure","tracks":["Keys","Mic"],"from":"1","to":"2"}),
    );
    let remarks = r["remarks"].as_array().unwrap();
    assert!(!r["remarks"].to_string().contains(".wav"), "{r}");
    assert_eq!(remarks.len(), 2, "{r}");
    assert!(
        remarks
            .iter()
            .any(|s| s.to_string().contains("instrument") && s.to_string().contains("t1")),
        "{r}"
    );
    assert!(
        remarks
            .iter()
            .any(|s| s.to_string().contains("t1") && s.to_string().contains("t2")),
        "{r}"
    );
}

#[test]
fn permission_follows_the_armed_member_of_a_stack() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    perform(&mut d,&mut s,json!([
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Keys"},
        {"do":"add_track","kind":"audio","name":"Mic"},
        {"do":"create_track_stack","tracks":["Keys"],"kind":"folder","name":"Band"},
        {"do":"add_group","name":"Link","tracks":["Keys","Mic"],"settings":{"record_enable":true}}
    ])).unwrap();
    d.set_microphone_denied(Some("Allow microphone access in System Settings."));
    let err = perform(
        &mut d,
        &mut s,
        json!({"do":"arm_tracks","tracks":["Band"],"on":true}),
    )
    .unwrap_err();
    assert!(
        err.text.contains("t2") && err.text.contains("microphone"),
        "{}",
        err.text
    );
    assert!(
        s.project()
            .tracks_in_order()
            .iter()
            .all(|t| !s.track_state(t.id).armed)
    );
    perform(
        &mut d,
        &mut s,
        json!({"do":"arm_tracks","tracks":["Band"],"on":true,"alone":true}),
    )
    .unwrap();
}

#[test]
fn a_changed_side_chain_cancels_slicing() {
    let (mut d, mut s) = audio();
    perform(&mut d,&mut s,json!([
        {"do":"add_track","kind":"instrument","name":"Pad","instrument":"Synth"},
        {"do":"add_region","track":"Pad","at":"1","length":"1 bar","notes":[["1","1 beat","C3",90]]},
        {"do":"add_effect","track":"Pad","effect":"Gain"},
        {"do":"add_effect","track":"Kit","effect":"Compressor"},
        {"do":"set_effect","slot":"s3","side_chain":"Pad"}
    ])).unwrap();
    let n = start(
        &mut d,
        &mut s,
        json!({"do":"slice_region","region":"r1","at":"flex"}),
    );
    perform(
        &mut d,
        &mut s,
        json!({"do":"set_effect","slot":"s2","knobs":{"Gain":-96}}),
    )
    .unwrap();
    let before = s.editor().document().clone();
    let r = finish(&mut d, &mut s, n);
    assert!(r["error"].to_string().contains("r1"), "{r}");
    assert_eq!(&before, s.editor().document());
}

#[test]
fn a_clipped_attack_is_named_and_the_lead_in_is_not_counted() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    perform(&mut d,&mut s,json!([
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Long"},
        {"do":"add_region","track":"Long","at":"1","length":"33 bars","notes":[["1","33 bars","C3",90]]}
    ])).unwrap();
    let r = job(
        &mut d,
        &mut s,
        json!({"do":"measure","track":"Long","from":"33","to":"33.2"}),
    );
    assert_eq!(r["frames"], 24000);
    assert!(
        r["remarks"].to_string().contains("60") && r["remarks"].to_string().contains("t1"),
        "{r}"
    );
}

#[test]
fn unattended_import_finishes_once_and_is_replayable_after_reconnect() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let shared = d.shared();
    let path = clicks(&s, "Bridge.wav");
    let request=Request::parse(json!({"id":"import","label":"Import","actions":[{"do":"import_audio","path":path,"at":"1"}]})).unwrap();
    let p = Pointing::default();
    let Outcome::Done(start) = d.perform(&mut s, &p, &request).unwrap() else {
        panic!("expected a job")
    };
    drop(d);
    support::until([&mut s], "import with no connection", |[s]| {
        shared.collect(s);
        s.project().clips().len() == 1
    });
    let mut next = ActionRunner::with_shared("Band", shared);
    let Outcome::Done(replay) = next.perform(&mut s, &p, &request).unwrap() else {
        panic!("expected the result")
    };
    assert_eq!(replay["job"], start["job"]);
    assert_eq!(replay["finished"], true);
    assert_eq!(replay["result"]["regions"], json!(["r1"]));
    next.undo(&mut s, replay["result"]["step"].as_u64().unwrap())
        .unwrap();
    assert_eq!(s.project().clips().len(), 0);
}

fn cancel_measurements(d: &mut ActionRunner, s: &mut Rig, count: usize) {
    for _ in 0..count {
        let n = start(d, s, json!({"do":"measure","region":"r1"}));
        assert!(d.cancel(s, n));
        assert!(finish(d, s, n)["error"].is_string());
    }
}

#[test]
fn an_import_id_returns_its_step_after_the_job_result_expires() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    let path = clicks(&s, "Bridge.wav");
    let request = Request::parse(json!({
        "id":"import", "label":"Import",
        "actions":[{"do":"import_audio","path":path,"at":"1"}]
    }))
    .unwrap();
    let p = Pointing::default();
    let Outcome::Done(start) = d.perform(&mut s, &p, &request).unwrap() else {
        panic!("expected a job")
    };
    let n = start["job"].as_u64().unwrap();
    let imported = finish(&mut d, &mut s, n);
    assert!(imported["error"].is_null(), "{imported}");
    let step = imported["result"]["step"].as_u64().unwrap();
    assert_eq!(s.project().clips().len(), 1);

    let shared = d.shared();
    let mut meter = ActionRunner::with_shared("Meter", shared.clone());
    cancel_measurements(&mut meter, &mut s, 99);
    let Outcome::Done(retained) = d.perform(&mut s, &p, &request).unwrap() else {
        panic!("expected the retained result")
    };
    assert_eq!(retained["job"], n);
    assert_eq!(retained["finished"], true);
    assert_eq!(retained["result"], imported["result"]);

    cancel_measurements(&mut meter, &mut s, 1);
    assert!(d.job(&mut s, n).is_err());
    drop(d);
    let mut next = ActionRunner::with_shared("Band", shared);
    let Outcome::Done(replay) = next.perform(&mut s, &p, &request).unwrap() else {
        panic!("expected a reply for the same id")
    };
    assert!(replay["repeated"].is_string(), "{replay}");
    assert!(replay.get("job").is_none(), "{replay}");
    assert!(replay["done"][0].get("queued").is_none(), "{replay}");
    assert_eq!(replay["step"], step);
    assert_eq!(s.project().clips().len(), 1);
    let undone = next.undo(&mut s, step).unwrap();
    let undo = undone["step"].as_u64().unwrap();
    let why = next.perform(&mut s, &p, &request).unwrap_err();
    assert!(why.text.contains("undone"), "{why}");
    assert_eq!(s.project().clips().len(), 0);

    next.undo(&mut s, undo).unwrap();
    let Outcome::Done(redone) = next.perform(&mut s, &p, &request).unwrap() else {
        panic!("expected a reply for the redone step")
    };
    assert_eq!(redone["repeated"], replay["repeated"]);
    assert_eq!(redone["step"], step);
    assert!(redone.get("job").is_none(), "{redone}");
    assert_eq!(s.project().clips().len(), 1);
}

#[test]
fn a_cancelled_import_id_points_to_history_after_the_job_result_expires() {
    let (mut d, mut s) = audio();
    let path = clicks(&s, "Bridge.wav");
    let request = Request::parse(json!({
        "id":"import", "label":"Import",
        "actions":[{"do":"import_audio","path":path,"at":"1"}]
    }))
    .unwrap();
    let p = Pointing::default();
    let Outcome::Done(start) = d.perform(&mut s, &p, &request).unwrap() else {
        panic!("expected a job")
    };
    let n = start["job"].as_u64().unwrap();
    assert!(d.cancel(&mut s, n));
    assert_eq!(finish(&mut d, &mut s, n)["error"], "Cancelled");

    let Outcome::Done(retained) = d.perform(&mut s, &p, &request).unwrap() else {
        panic!("expected the retained result")
    };
    assert_eq!(retained["job"], n);
    assert_eq!(retained["finished"], true);
    assert_eq!(retained["error"], "Cancelled");

    cancel_measurements(&mut d, &mut s, 100);
    assert!(d.job(&mut s, n).is_err());
    let Outcome::Done(replay) = d.perform(&mut s, &p, &request).unwrap() else {
        panic!("expected a reply for the same id")
    };
    assert!(replay.get("job").is_none(), "{replay}");
    assert!(replay.get("step").is_none(), "{replay}");
    let repeated = replay["repeated"].as_str().unwrap();
    assert!(repeated.contains("no longer kept") && repeated.contains("history"));
    assert_eq!(s.project().clips().len(), 1);
}
