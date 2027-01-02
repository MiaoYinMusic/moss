//! Check object names, aliases and undo.

#[path = "../../project-session/tests/support.rs"]
mod support;

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request, Undo};
use moss_project_model::{
    Automated, Bpm, Clip, FileHash, FlexPoint, NewNote, NewRecording, NewTake, NewTakes, Note,
    Project, TICKS_PER_WHOLE, TrackId, TrackKind, UndoScope,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use support::Rig;

fn send(d: &mut ActionRunner, s: &mut Rig, actions: Value) -> Result<Value, Problem> {
    let req: Request =
        serde_json::from_value(json!({"label":"Arrange","actions":actions})).unwrap();
    match d.perform(s, &Pointing::default(), &req)? {
        Outcome::Done(v) => Ok(v),
        Outcome::NotYet(why) => panic!("{why}"),
    }
}

/// The plug-in runs, and the project knows how it has started.
fn runs(s: &moss_project_session::Session, slot: moss_project_model::SlotId) -> bool {
    s.plugin_parameters(slot).is_some() && s.project().slot(slot).unwrap().state.is_some()
}

fn step(d: &mut ActionRunner, s: &mut Rig, actions: Value) -> u64 {
    send(d, s, actions).unwrap()["step"].as_u64().unwrap()
}

fn song() -> (ActionRunner, Rig) {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    step(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","name":"Keys"},
            {"do":"add_region","track":"Keys","at":"1","length":"1 bar","notes":[["1.2","1/8",60,80]]}
        ]),
    );
    (d, s)
}

#[test]
fn reserved_aliases_fail_before_edits() {
    let (mut d, mut s) = song();
    for name in [
        " ",
        " All ",
        "sElected",
        "next",
        "OFF",
        "No Output",
        "STEREO OUT",
        "r1",
        "t1",
    ] {
        let before = s.editor().document().clone();
        let err = send(
            &mut d,
            &mut s,
            json!([{"do":"copy_regions","regions":"r1","as":name}]),
        )
        .unwrap_err();
        assert!(err.text.contains("as"), "{err}");
        assert_eq!(&before, s.editor().document());
    }
}

#[test]
fn trim_alias_on_both_ends() {
    let (mut d, mut s) = song();
    step(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"audio","name":"Guide","as":" Keys "},
            {"do":"delete_track","track":" Keys "}
        ]),
    );
    assert_eq!(s.project().tracks_in_order()[0].name, "Keys");
}

#[test]
fn stale_ids_never_choose_a_namesake_and_revive_after_undo() {
    for (add, delete, id) in [
        (
            json!([{"do":"add_track","kind":"audio","name":"Vox"},{"do":"add_track","kind":"audio","name":"T1"}]),
            json!({"do":"delete_track","track":"t1"}),
            "t1",
        ),
        (
            json!([{"do":"add_section","name":"Intro","length":"1 bar"},{"do":"add_section","name":"A1","length":"1 bar"}]),
            json!({"do":"remove_sections","sections":["a1"]}),
            "a1",
        ),
        (
            json!([{"do":"add_marker","name":"Intro","at":"1"},{"do":"add_marker","name":"M1","at":"2"}]),
            json!({"do":"delete_marker","marker":"m1"}),
            "m1",
        ),
    ] {
        let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
        step(&mut d, &mut s, add);
        let removed = step(&mut d, &mut s, json!([delete]));
        let before = s.editor().document().clone();
        let err = send(&mut d, &mut s, json!([delete])).unwrap_err();
        assert!(
            err.text.contains(id) && err.text.contains("deleted"),
            "{err}"
        );
        assert_eq!(&before, s.editor().document());
        d.undo(&mut s, removed).unwrap();
        step(&mut d, &mut s, json!([delete]));
    }
}

#[test]
fn rollback_does_not_suggest_unusable_ids() {
    let (mut d, mut s) = song();
    let err = send(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"audio","name":"Bass"},
            {"do":"add_track","kind":"audio","name":"Bass"},
            {"do":"delete_track","track":"Bass"}
        ]),
    )
    .unwrap_err();
    assert!(err.text.contains("as") && !err.text.contains("t2"), "{err}");
    assert_eq!(
        send(
            &mut d,
            &mut s,
            json!([{"do":"add_track","kind":"audio","name":"Next"}])
        )
        .unwrap()["done"][0]["track"],
        "t2"
    );
}

#[test]
fn reconnect_keeps_short_ids_and_only_live_connections_own_steps() {
    let (mut first, mut s) = song();
    let add = step(
        &mut first,
        &mut s,
        json!([{"do":"add_track","kind":"audio","name":"First"}]),
    );
    let mut next = ActionRunner::with_shared("Band", first.shared());
    let other = send(
        &mut next,
        &mut s,
        json!([{"do":"add_track","kind":"audio","name":"Other"}]),
    )
    .unwrap();
    assert_eq!(other["done"][0]["track"], "t3");
    assert!(next.undo(&mut s, add).unwrap_err().text.contains("open"));
    drop(first);
    next.undo(&mut s, add).unwrap();
    assert!(
        next.read(
            &mut s,
            &Pointing::default(),
            json!({"kind":"strip","track":"t2"})
        )
        .unwrap_err()
        .text
        .contains("deleted")
    );
}

#[test]
fn restart_keeps_undo_and_step_numbers() {
    let (mut d, mut s) = song();
    let old = step(
        &mut d,
        &mut s,
        json!([{"do":"add_marker","at":"1","name":"Old"}]),
    );
    drop(d);
    s.open();
    let mut next = ActionRunner::new("Band");
    let new = step(
        &mut next,
        &mut s,
        json!([{"do":"add_marker","at":"2","name":"New"}]),
    );
    assert!(new > old);
    assert!(ActionRunner::new("Someone").undo(&mut s, old).is_err());
    next.undo(&mut s, old).unwrap();
    assert_eq!(s.project().markers()[0].name, "New");
}

#[test]
fn reconnect_checks_unsaved_knob_changes() {
    let mut s = Rig::new("Anna");
    let (_, slot) = s.add_instrument("Organ");
    s.until("running", |s| runs(s, slot));
    let mut d = ActionRunner::new("Band");
    d.look(&s, &Pointing::default());
    let id = send(
        &mut d,
        &mut s,
        json!([{"do":"set_parameter","slot":"s1","parameter":7,"value":0.8}]),
    )
    .unwrap()["pending_step"]
        .as_u64()
        .unwrap();
    drop(d);
    s.until("saved", |s| {
        s.history()
            .iter()
            .any(|h| h.author.agent.as_ref().is_some_and(|a| a.task == id))
    });
    let mut next = ActionRunner::new("Band");
    s.plugin().turn_other(100);
    assert!(next.undo(&mut s, id).is_err());
    s.until("manual change", |s| {
        s.history().last().unwrap().author.agent.is_none()
    });
    s.undo(moss_project_model::UndoScope::Everything).unwrap();
    let plugin = s.plugin();
    s.until("the manual change is gone", |_| plugin.other() == 0);
    next.undo(&mut s, id).unwrap();
}

fn blocked(d: &mut ActionRunner, s: &mut Rig, early: u64, later: u64) {
    let before = s.editor().document().clone();
    let err = d.undo(s, early).unwrap_err();
    assert!(err.text.contains(&format!("step {later}")), "{err}");
    assert_eq!(&before, s.editor().document());
    d.undo(s, later).unwrap();
    d.undo(s, early).unwrap();
}

#[test]
fn undo_keeps_later_notes_in_view() {
    let (mut d, mut s) = song();
    step(
        &mut d,
        &mut s,
        json!([{"do":"trim_region","region":"r1","to":"1.3"}]),
    );
    let longer = step(
        &mut d,
        &mut s,
        json!([{"do":"trim_region","region":"r1","to":"2"}]),
    );
    let added = step(
        &mut d,
        &mut s,
        json!([{"do":"add_notes","region":"r1","notes":[["1.4","1/8",64,90]]}]),
    );
    blocked(&mut d, &mut s, longer, added);
}

#[test]
fn nested_automation_depends_on_the_previous_curve() {
    let (mut d, mut s) = song();
    let hold = |from, to, on| json!([{"do":"write_automation","target":{"track":"Keys","control":"mute"},"from":from,"to":to,"hold":on}]);
    let bed = step(&mut d, &mut s, hold("1", "4", true));
    let inside = step(&mut d, &mut s, hold("2", "3", false));
    blocked(&mut d, &mut s, bed, inside);
}

#[test]
fn undone_request_is_not_repeated() {
    let (mut d, mut s) = song();
    let req = serde_json::from_value(
        json!({"id":"once","label":"Cue","actions":[{"do":"add_marker","at":"1","name":"A"}]}),
    )
    .unwrap();
    let p = Pointing::default();
    let Outcome::Done(v) = d.perform(&mut s, &p, &req).unwrap() else {
        panic!()
    };
    d.undo(&mut s, v["step"].as_u64().unwrap()).unwrap();
    let err = d.perform(&mut s, &p, &req).unwrap_err();
    assert!(
        err.text.contains("undone") && err.text.contains("new id"),
        "{err}"
    );
    assert!(s.project().markers().is_empty());
}

#[test]
fn fields_and_examples() {
    let (mut d, mut s) = song();
    for (action, bad, hint) in [
        (
            json!({"do":"add_region","track":"Keys","at":"3","length":"1 bar","drum":{}}),
            "drum",
            "drums",
        ),
        (
            json!({"do":"add_notes","region":"r1","notes":[["1","1/8",60,90]],"repeat_bar":2}),
            "repeat_bar",
            "repeat_bars",
        ),
        (
            json!({"do":"delete_regions","regions":{"trak":"Keys"}}),
            "trak",
            "track",
        ),
        (
            json!({"do":"set_strip","track":"Keys","pan":"left"}),
            "pan",
            "number",
        ),
        (
            json!({"do":"add_region","track":"Keys","at":2}),
            "length",
            "bar",
        ),
    ] {
        let before = s.editor().document().clone();
        let err = send(&mut d, &mut s, json!([action])).unwrap_err();
        assert!(err.text.contains(bad) && err.text.contains(hint), "{err}");
        assert_eq!(&before, s.editor().document());
    }
    for (query, field) in [
        (json!({}), "kind"),
        (json!({"kind":"history","skip":-1}), "skip"),
    ] {
        let err = d.read(&mut s, &Pointing::default(), query).unwrap_err();
        assert!(
            err.text.contains(field) && err.text.contains("example") && !err.text.contains("usize"),
            "{err}"
        );
    }
}

#[test]
fn short_bar_and_playhead_tempo() {
    let (mut d, mut s) = song();
    step(
        &mut d,
        &mut s,
        json!([{"do":"set_signature","at":"2.3","signature":"3/4"},{"do":"set_tempo","at":"2","bpm":60}]),
    );
    let p = Pointing {
        playhead: TICKS_PER_WHOLE,
        ..Default::default()
    };
    let expected = json!(["3","3/4",{"previous_bar_length":"2 beats"}]);
    for v in [
        d.look(&s, &p),
        d.read(&mut s, &p, json!({"kind":"project"})).unwrap(),
    ] {
        assert_eq!(v["bpm"], 120.);
        assert_eq!(v["bpm_at_playhead"], 60.);
        assert_eq!(v["time_signatures"][1], expected);
    }
    assert_eq!(
        d.read(&mut s, &p, json!({"kind":"signatures"})).unwrap()["items"][1],
        expected
    );
}

#[test]
fn aliases_are_visible() {
    let (mut d, mut s) = song();
    step(
        &mut d,
        &mut s,
        json!([{"do":"copy_regions","regions":"r1","alias":true,"to":"2"}]),
    );
    assert_eq!(
        d.look(&s, &Pointing::default())["tracks"][0]["regions"][0]["shares_notes_with"],
        json!(["r2"])
    );
    assert_eq!(
        d.read_region(&s, "r2", 0).unwrap()["shares_notes_with"],
        json!(["r1"])
    );
}

#[test]
fn many_regions_page_without_skipping_notes() {
    let (mut d, mut s) = song();
    let notes: Vec<_> = (0..800).map(|i| json!(["2", "1/8", i % 120, 80])).collect();
    step(
        &mut d,
        &mut s,
        json!([{"do":"add_region","track":"Keys","at":"2","length":"1 bar","notes":notes},{"do":"copy_regions","regions":"r2","to":"3"}]),
    );
    let p = Pointing {
        regions: s.project().clips().map(|c| c.id).collect(),
        ..Default::default()
    };
    for regions in [
        json!("all"),
        json!("selected"),
        json!(["r1", "r2", "r3"]),
        json!({"track":"Keys"}),
        json!({"from":"1","to":"4"}),
    ] {
        let mut skip = json!(0);
        let mut total = 0;
        loop {
            let page = d
                .read(
                    &mut s,
                    &p,
                    json!({"kind":"region","regions":regions,"skip":skip}),
                )
                .unwrap();
            let count: usize = page["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["events"].as_array().unwrap().len())
                .sum();
            assert!((1..=1500).contains(&count));
            total += count;
            assert!(total <= 1601);
            if page["more"] == 0 {
                break;
            }
            assert!(page["skip"].as_u64() > skip.as_u64());
            skip = page["skip"].clone();
        }
        assert_eq!(total, 1601);
    }
    assert!(
        d.read(
            &mut s,
            &p,
            json!({"kind":"region","regions":"all","region":"r1"})
        )
        .is_err()
    );
}

#[test]
fn long_names_are_short_only_in_answers() {
    let (mut d, mut s) = song();
    let long = "音".repeat(40000);
    let answer = send(
        &mut d,
        &mut s,
        json!([{"do":"set_strip","track":"Keys","name":long}]),
    )
    .unwrap();
    assert_eq!(s.project().tracks_in_order()[0].name, long);
    for v in [
        &answer["done"][0],
        &d.look(&s, &Pointing::default())["tracks"][0],
    ] {
        let name = v["name"].as_str().unwrap();
        assert_eq!(name.chars().count(), 200);
        assert!(name.ends_with('…'));
        let err = d
            .read(
                &mut s,
                &Pointing::default(),
                json!({"kind":"strip","track":name}),
            )
            .unwrap_err();
        assert!(err.text.contains("id"));
    }
}

#[test]
fn named_marker_can_be_edited_but_never_in_place_of_a_deleted_id() {
    let (mut d, mut s) = song();
    step(
        &mut d,
        &mut s,
        json!([{"do":"add_marker","name":"Cue","at":"1"}]),
    );
    step(
        &mut d,
        &mut s,
        json!([{"do":"set_marker","marker":"cue","name":"Start"}]),
    );
    assert_eq!(s.project().markers()[0].name, "Start");
}

#[test]
fn disjoint_passes_and_unchanged_notes_can_stay() {
    let (mut d, mut s) = song();
    let first = step(
        &mut d,
        &mut s,
        json!([{"do":"write_automation","target":{"track":"Keys","control":"pan"},"from":"1","to":"2","hold":25}]),
    );
    step(
        &mut d,
        &mut s,
        json!([{"do":"write_automation","target":{"track":"Keys","control":"pan"},"from":"4","to":"5","hold":75}]),
    );
    d.undo(&mut s, first).unwrap();
    let trim = step(
        &mut d,
        &mut s,
        json!([{"do":"trim_region","region":"r1","to":"1.3"}]),
    );
    step(
        &mut d,
        &mut s,
        json!([{"do":"add_notes","region":"r1","notes":[["1.2","1/8",64,90]]}]),
    );
    d.undo(&mut s, trim).unwrap();
    assert_eq!(d.read_region(&s, "r1", 0).unwrap()["notes"], 2);
}

#[test]
fn parameter_history_survives_reopening() {
    let mut s = Rig::new("Anna");
    let (_, slot) = s.add_instrument("Organ");
    s.until("running", |s| runs(s, slot));
    let mut d = ActionRunner::new("Band");
    d.look(&s, &Pointing::default());
    let id = send(
        &mut d,
        &mut s,
        json!([{"do":"set_parameter","slot":"s1","parameter":7,"value":0.8}]),
    )
    .unwrap()["pending_step"]
        .as_u64()
        .unwrap();
    s.until("saved", |s| {
        s.history()
            .iter()
            .any(|h| h.author.agent.as_ref().is_some_and(|a| a.task == id))
    });
    drop(d);
    s.open();
    let mut next = ActionRunner::new("Band");
    let history = next
        .read(&mut s, &Pointing::default(), json!({"kind":"history"}))
        .unwrap();
    assert_eq!(history["parameter_steps"][0]["step"], id);
    s.until("running again", |s| s.plugin_parameters(slot).is_some());
    next.undo(&mut s, id).unwrap();
}

#[test]
fn later_writes_keep_their_holds_ramps_and_loop_passes() {
    let mut missed = Vec::new();
    for (a, b) in [
        (
            json!({"do":"write_automation","target":{"track":"Keys","control":"mute"},"from":"1","to":"1.2","hold":true,"keep_last":true}),
            json!({"do":"write_automation","target":{"track":"Keys","control":"mute"},"from":"1.3","to":"1.4","hold":false}),
        ),
        (
            json!({"do":"write_controller","region":"r1","controller":"pitch bend","from":"1","to":"2","points":[["1",1]]}),
            json!({"do":"write_controller","region":"r1","controller":"pitch bend","from":"1.1.2","to":"1.2","points":[["1.1.2",0]]}),
        ),
        (
            json!({"do":"change_notes","regions":"r1","length":"6 beats"}),
            json!({"do":"write_controller","region":"r1","controller":"pitch bend","from":"2","to":"2.2","points":[["2",1]]}),
        ),
        (
            json!({"do":"write_tempo","changes":[{"at":"1","bpm":90,"bend":0},{"at":"5","bpm":150}]}),
            json!({"do":"set_tempo","at":"3","bpm":110,"bend":0}),
        ),
        (
            json!({"do":"set_region","regions":"r1","loop_until":"5"}),
            json!({"do":"add_notes","region":"r1","notes":[["1.4","1/8",67,90]]}),
        ),
    ] {
        let (mut d, mut s) = song();
        let early = step(&mut d, &mut s, json!([a]));
        let later = step(&mut d, &mut s, json!([b]));
        let before = s.editor().document().clone();
        match d.undo(&mut s, early) {
            Ok(_) => missed.push(a),
            Err(e) => {
                assert!(e.text.contains(&format!("step {later}")), "{e}");
                assert_eq!(s.editor().document(), &before);
                d.undo(&mut s, later).unwrap();
                d.undo(&mut s, early).unwrap();
            }
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn old_connections_need_live_destinations() {
    for (connect, switch) in [
        (
            json!({"do":"add_send","track":"Keys","to":"Room","level_db":0}),
            json!({"do":"set_send","send":"b1","to":"Hall"}),
        ),
        (
            json!({"do":"set_output","track":"Keys","to":"Room"}),
            json!({"do":"set_output","track":"Keys","to":"Hall"}),
        ),
        (
            json!({"do":"set_effect","slot":"s1","side_chain":"Room"}),
            json!({"do":"set_effect","slot":"s1","side_chain":"Hall"}),
        ),
    ] {
        let (mut d, mut s) = song();
        step(
            &mut d,
            &mut s,
            json!([{"do":"add_track","kind":"bus","name":"Room"},{"do":"add_track","kind":"bus","name":"Hall"},{"do":"add_effect","track":"Keys","effect":"Compressor"},connect]),
        );
        let a = step(&mut d, &mut s, json!([switch]));
        let b = step(
            &mut d,
            &mut s,
            json!([{"do":"delete_track","track":"Room"}]),
        );
        blocked(&mut d, &mut s, a, b);
    }
}

#[test]
fn recording_also_protects_notes_from_undo() {
    let (mut d, mut s) = song();
    let id = step(
        &mut d,
        &mut s,
        json!([{"do":"transpose","regions":"r1","semitones":12}]),
    );
    let (other, _) = s.add_instrument("Other");
    s.arm_track(other, true);
    s.record().unwrap();
    let before = s.editor().document().clone();
    let result = d.undo(&mut s, id);
    s.cancel_recording();
    let e = result.unwrap_err();
    assert!(
        e.text.contains("Stop recording") && e.text.contains("r1"),
        "{e}"
    );
    assert_eq!(s.editor().document(), &before);
    d.undo(&mut s, id).unwrap();
}

#[test]
fn slots_go_away_with_their_track() {
    let (mut d, mut s) = song();
    step(
        &mut d,
        &mut s,
        json!([{"do":"add_effect","track":"Keys","effect":"Synth"}]),
    );
    let id = step(
        &mut d,
        &mut s,
        json!([{"do":"delete_track","track":"Keys"}]),
    );
    let remove = json!([{"do":"remove_effect","slot":"s1"}]);
    let e = send(&mut d, &mut s, remove.clone()).unwrap_err();
    assert!(e.text.contains("s1") && e.text.contains("deleted"));
    d.undo(&mut s, id).unwrap();
    step(&mut d, &mut s, remove);
}

#[test]
fn deletion_reports_every_lost_route() {
    let (mut d, mut s) = song();
    let a=send(&mut d,&mut s,json!([{"do":"add_track","kind":"bus","name":"Room"},{"do":"add_track","kind":"audio","name":"Bass"},{"do":"add_effect","track":"Bass","effect":"Compressor"},{"do":"set_effect","slot":"s1","side_chain":"Room"},{"do":"add_send","track":"Keys","to":"Room","level_db":0}])).unwrap();
    let id = &a["done"][0]["track"];
    let v = send(
        &mut d,
        &mut s,
        json!([{"do":"delete_track","track":"Room"}]),
    )
    .unwrap();
    let report = &v["done"][0];
    assert_eq!(
        report["lost_sends"],
        json!([{"track":"t1","send":"b1","to":id}])
    );
    assert_eq!(
        report["lost_side_chains"],
        json!([{"track":a["done"][1]["track"],"slot":"s1","from":id}])
    );
    assert!(
        report["affected"]
            .as_array()
            .unwrap()
            .contains(&json!("t1"))
    );
}

#[test]
fn undo_is_final_even_for_a_net_zero_edit() {
    for ops in [
        json!([{"do":"add_marker","at":"1","name":"Cue","as":"cue"},{"do":"delete_marker","marker":"cue"}]),
        json!([{"do":"set_strip","track":"Keys","pan":50}]),
    ] {
        let (mut d, mut s) = song();
        let id = step(&mut d, &mut s, ops);
        d.undo(&mut s, id).unwrap();
        let h = d
            .read(&mut s, &Pointing::default(), json!({"kind":"history"}))
            .unwrap();
        assert_eq!(h["items"][1]["step"], id, "{h}");
        assert_eq!(h["items"][1]["undone"], true);
        assert!(d.undo(&mut s, id).unwrap_err().text.contains("already"));
    }
}

#[test]
fn repeat_job_gives_the_terminal_answer() {
    for cancel in [true, false] {
        let (mut d, mut s) = song();
        let req = Request::parse(
            json!({"id":"once","label":"Level","actions":[{"do":"measure","from":"1","to":"2"}]}),
        )
        .unwrap();
        let p = Pointing::default();
        let Outcome::Done(first) = d.perform(&mut s, &p, &req).unwrap() else {
            panic!()
        };
        let job = first["job"].as_u64().unwrap();
        if cancel {
            assert!(d.cancel(&mut s, job));
        }
        support::until([&mut s], "finished", |[s]| {
            d.job(s, job).unwrap()["finished"] == true
        });
        let done = d.job(&mut s, job).unwrap();
        let Outcome::Done(replay) = d.perform(&mut s, &p, &req).unwrap() else {
            panic!()
        };
        assert_eq!(replay["finished"], true, "{replay}");
        assert_eq!(replay["job"], job);
        assert_eq!(replay["result"], done["result"]);
        assert_eq!(replay["error"], done["error"]);
        assert_ne!(replay["done"][0]["queued"], true);
        if cancel {
            assert!(replay.to_string().contains("new id"));
        }
    }
}

#[test]
fn read_empty_ranges_but_require_a_target_for_edits() {
    let (mut d, mut s) = song();
    step(
        &mut d,
        &mut s,
        json!([{"do":"add_track","kind":"audio","name":"Empty"}]),
    );
    for regions in [json!({"track":"Empty"}), json!({"from":"2","to":"3"})] {
        let page = d
            .read(
                &mut s,
                &Pointing::default(),
                json!({"kind":"region","regions":regions}),
            )
            .unwrap();
        assert_eq!(page["items"], json!([]));
        assert_eq!(page["more"], 0);
        assert!(
            send(
                &mut d,
                &mut s,
                json!([{"do":"delete_regions","regions":regions}])
            )
            .is_err()
        );
    }
}

#[test]
fn swing_names_the_bad_field() {
    let (mut d, mut s) = song();
    for field in ["now", "amount"] {
        let mut a = json!({"do":"swing","regions":"r1","grid":"1/8","amount":55});
        a[field] = json!(76);
        let err = send(&mut d, &mut s, json!([a])).unwrap_err();
        assert!(err.text.contains(field), "{err}");
    }
}

#[test]
fn step_details_follow_the_original_writes() {
    let (mut d, mut s) = song();
    let id = step(
        &mut d,
        &mut s,
        json!([
            {"do":"set_strip","track":"Keys","pan":25},
            {"do":"change_notes","regions":"r1","velocity":70},
            {"do":"add_notes","region":"r1","notes":[["1.3","1/8",64,90]]},
            {"do":"write_automation","target":{"track":"Keys","control":"pan"},"from":"1","to":"2","points":[["1",0,0.5],["2",50]]},
            {"do":"add_effect","track":"Keys","effect":"EQ"},
            {"do":"set_tempo","at":"1","bpm":92},
            {"do":"set_signature","at":"3","signature":"3/4"},
            {"do":"add_marker","at":"1","name":"Cue"},
            {"do":"add_section","name":"Intro","length":"1 bar"}
        ]),
    );
    let query = json!({"kind":"history","step":id});
    let v = d.read(&mut s, &Pointing::default(), query.clone()).unwrap();
    assert_eq!(v["tracks"][0]["id"], "t1");
    assert_eq!(v["tracks"][0]["fields"], json!(["pan"]));
    assert_eq!(v["regions"][0]["id"], "r1");
    assert_eq!(
        v["regions"][0]["notes"],
        json!({"added":1,"changed":1,"removed":0})
    );
    assert_eq!(v["curves"][0]["from"], "1");
    assert_eq!(v["curves"][0]["to"], "2");
    assert_eq!(v["curves"][0]["target"]["track"], "t1");
    assert_eq!(v["curves"][0]["fields"], json!(["added", "bend"]));
    for k in ["effects", "markers", "sections"] {
        assert!(v[k][0]["id"].is_string(), "{v}");
    }
    assert_eq!(v["tempo"], json!([{"at":"1","fields":["bpm"]}]));
    assert_eq!(v["signatures"][0]["at"], "3");
    // Without ids of their own they cannot take the name of a track.
    for name in ["C1", "P1", "I1"] {
        let add = json!({"do":"add_track","kind":"instrument","name":name});
        step(&mut d, &mut s, json!([add]));
        let strip = json!({"do":"set_strip","track":name,"pan":10});
        step(&mut d, &mut s, json!([strip]));
    }
    d.undo(&mut s, id).unwrap();
    assert_eq!(
        d.read(&mut s, &Pointing::default(), query).unwrap()["regions"],
        v["regions"]
    );
}

#[test]
fn range_errors_name_the_supplied_setting() {
    let (mut d, mut s) = song();
    for field in [
        "fade_in_ms",
        "fade_out_ms",
        "fade_in_curve",
        "fade_out_curve",
    ] {
        let mut a = json!({"do":"set_region","regions":"r1"});
        a[field] = json!(-101);
        let err = send(&mut d, &mut s, json!([a])).unwrap_err();
        assert!(err.text.contains(field), "{err}");
    }
    for field in ["hold", "line", "points"] {
        let mut a = json!({"do":"write_automation","target":{"track":"Keys","control":"pan"},"from":"1","to":"2"});
        a[field] = match field {
            "hold" => json!(110),
            "line" => json!([0, 110]),
            _ => json!([["1", 110]]),
        };
        let e = send(&mut d, &mut s, json!([a])).unwrap_err();
        assert!(e.text.contains(field), "{e}");
    }
}
#[test]
fn selector_help_explains_edges() {
    let schema = moss_actions::find("delete_regions")[0].schema().to_string();
    assert!(
        schema.contains("loops") && schema.contains("muted"),
        "{schema}"
    );
}

/// Two recordings of two bars on Vox, r2 at bar 1 and r3 at bar 5. r3 follows the tempo.
fn add_voices(d: &mut ActionRunner, s: &mut Rig) -> TrackId {
    step(
        d,
        s,
        json!([{"do":"add_track","kind":"audio","name":"Vox"}]),
    );
    let vox = s.project().tracks_in_order().last().unwrap().id;
    for i in 0..2 {
        let recording = NewRecording {
            file: FileHash([i; 32]),
            frames: 192_000,
            beat_zero: 0,
            bpm: None,
            follow_tempo: i == 1,
        };
        let at = i64::from(i) * 4 * TICKS_PER_WHOLE;
        s.edit(|e| e.add_recording(vox, recording, at, 0, "Take"))
            .unwrap();
    }
    d.look(s, &Pointing::default());
    vox
}

#[test]
fn a_later_recording_stays_on_top() {
    for away in [
        json!({"do":"move_regions","regions":"r3","to":"20"}),
        json!({"do":"delete_regions","regions":"r3"}),
        json!({"do":"trim_region","region":"r3","from":"6"}),
        json!({"do":"set_region","regions":"r3","mute":true}),
    ] {
        let (mut d, mut s) = song();
        add_voices(&mut d, &mut s);
        let away = step(&mut d, &mut s, json!([away]));
        let here = json!([{"do":"move_regions","regions":"r2","to":"4"}]);
        let here = step(&mut d, &mut s, here);
        blocked(&mut d, &mut s, away, here);
    }
}

#[test]
fn later_hits_are_heard_in_every_repeat_and_on_their_beats() {
    for early in [
        json!({"do":"set_region","regions":"r2","loop_until":"5"}),
        json!({"do":"set_strip","track":"Vox","flex":"slicing"}),
        json!({"do":"set_tempo","at":"1","bpm":100}),
    ] {
        let (mut d, mut s) = song();
        let vox = add_voices(&mut d, &mut s);
        let flex = json!([{"do":"set_strip","track":"Vox","flex":"polyphonic"}]);
        step(&mut d, &mut s, flex);
        let early = step(&mut d, &mut s, json!([early]));
        let clip = s.project().clips_on(vox).next().unwrap().id;
        let hit = FlexPoint {
            frame: 20_000,
            heard_at: 22_000,
        };
        s.edit(|e| e.flex(clip, &[hit], "Move Hit")).unwrap();
        let before = s.editor().document().clone();
        let e = d.undo(&mut s, early).unwrap_err();
        assert!(e.text.contains("Undo that change first"), "{e}");
        assert_eq!(s.editor().document(), &before);
        s.undo(UndoScope::Edits).unwrap();
        d.undo(&mut s, early).unwrap();
    }
}

#[test]
fn a_later_comp_is_heard_in_every_repeat_and_told_by_its_step() {
    let (mut d, mut s) = song();
    let pass = |frame| NewTake {
        start: 0,
        end: TICKS_PER_WHOLE,
        frame,
    };
    let takes = NewTakes {
        file: FileHash([1; 32]),
        frames: 192_000,
        bpm: Bpm::default(),
        takes: vec![pass(0.), pass(96_000.)],
    };
    s.edit(|e| {
        let vox = e.add_track(TrackKind::Audio, "Vox", None)?;
        e.record_takes(vox, &takes, "Vocal")
    })
    .unwrap();
    d.look(&s, &Pointing::default());
    let comp = json!([{"do":"comp","region":"r2","parts":[["1","1.2",1],["1.2","2",2]]}]);
    let comp = step(&mut d, &mut s, comp);
    let looped = json!([{"do":"set_region","regions":"r2","loop_until":"5"}]);
    let looped = step(&mut d, &mut s, looped);
    let edit = json!([{"do":"comp","region":"r2","parts":[["1","1.3",2]]}]);
    let edit = step(&mut d, &mut s, edit);
    for step in [comp, edit] {
        let what = json!({"kind":"history","step":step});
        let v = d.read(&mut s, &Pointing::default(), what).unwrap();
        assert_eq!(v["regions"][0]["id"], "r2", "{v}");
        assert_eq!(v["regions"][0]["fields"], json!(["take"]));
    }
    // The edit only writes the comp, not the region that repeats it.
    blocked(&mut d, &mut s, looped, edit);
}

#[test]
fn a_tempo_can_go_back_under_recordings_that_were_moved_since() {
    let (mut d, mut s) = song();
    add_voices(&mut d, &mut s);
    let tempo = step(
        &mut d,
        &mut s,
        json!([{"do":"set_tempo","at":"1","bpm":100}]),
    );
    step(
        &mut d,
        &mut s,
        json!([
            {"do":"set_region","regions":["r2","r3"],"gain_db":-3},
            {"do":"move_regions","regions":["r2","r3"],"by":"2 bars"}
        ]),
    );
    d.undo(&mut s, tempo).unwrap();
    let starts: Vec<_> = s.project().clips().map(|c| c.start).collect();
    assert!(starts.contains(&(2 * TICKS_PER_WHOLE)) && starts.contains(&(6 * TICKS_PER_WHOLE)));
}

#[test]
fn a_dead_send_comes_back_with_its_track() {
    let (mut d, mut s) = song();
    step(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"bus","name":"Hall"},
            {"do":"add_send","track":"Keys","to":"Hall","level_db":-6},
            {"do":"delete_track","track":"Hall"}
        ]),
    );
    let keys = step(
        &mut d,
        &mut s,
        json!([{"do":"delete_track","track":"Keys"}]),
    );
    step(
        &mut d,
        &mut s,
        json!([{"do":"add_track","kind":"audio","name":"Guitar"}]),
    );
    d.undo(&mut s, keys).unwrap();
}

#[test]
fn a_later_parameter_curve_stays_with_its_plug_in() {
    let mut s = Rig::new("Anna");
    let (keys, _) = s.add_instrument("Keys");
    for _ in 0..2 {
        s.insert_plugin(keys, support::effect(), None).unwrap();
    }
    s.until("running", |s| {
        let slots = s.project().slots(keys);
        slots
            .iter()
            .all(|slot| s.plugin_parameters(slot.id).is_some())
    });
    let mut d = ActionRunner::new("Band");
    d.look(&s, &Pointing::default());
    step(
        &mut d,
        &mut s,
        json!([{"do":"add_region","track":"Keys","at":"1","length":"2 bars","notes":[["1","1/4",60,90]]}]),
    );
    let remove = json!([{"do":"remove_effect","slot":"s2"}]);
    let remove = step(&mut d, &mut s, remove);
    let curve = step(
        &mut d,
        &mut s,
        json!([{"do":"write_automation","target":{"slot":"s3","parameter":7},"from":"1","to":"2","hold":0.6}]),
    );
    blocked(&mut d, &mut s, remove, curve);
}

/// What one step wrote, seen only as the difference between two projects: whatever sounds
/// different after it, and where. `before` and `after` a later undo must agree on that.
fn later_music_is_kept(steps: &[(Project, Project)], before: &Project, after: &Project, at: &str) {
    let pan = Automated::Pan(before.tracks_in_order()[0].id);
    let pan_at = |p: &Project, t: f64| match p.curve(pan) {
        Some(curve) => curve.at(t),
        None => p.fixed_value(pan).unwrap(),
    };
    // Expand the repeats by hand, including notes cut by either edge.
    let heard = |p: &Project, is_asked: &dyn Fn(&Clip, &Note) -> bool| {
        let mut events = Vec::new();
        for c in p.clips().filter(|c| c.kind == TrackKind::Instrument) {
            let mut start = c.start;
            while start < c.repeats_until {
                let end = (start + c.length).min(c.repeats_until);
                let zero = start - c.source_start;
                for n in p.notes(c.source).iter().filter(|n| is_asked(c, n)) {
                    let (a, b) = (start.max(zero + n.start), end.min(zero + n.end()));
                    if a < b {
                        events.push((c.id, a, b, n.key, n.velocity, c.muted));
                    }
                }
                start += c.length;
            }
        }
        events.sort();
        events
    };
    let controls = |p: &Project, c: &Clip| p.clip(c.id).map(|c| p.performance_of([c]).controls);
    let sound = |p: &Project, c: &Clip| p.heard_spans(c.track, |other| other.id == c.id);
    // The settings of a recording, without what follows from the tempo or from neighbours.
    let settings = |c: &Clip| {
        let edges = (c.source_start, c.source_end);
        (c.start, c.track, edges, c.gain_db, c.muted, c.looped)
    };
    for (old, new) in steps {
        let mut notes = BTreeSet::new();
        for c in new.clips() {
            let is_new = old.clip(c.id).is_none();
            let now = before.clip(c.id);
            if c.kind == TrackKind::Audio {
                let is_bent = old.flex(c.source) != new.flex(c.source);
                let is_set = old.clip(c.id).map(settings) != Some(settings(c));
                if is_set && now.is_some() {
                    let place = |p: &Project| p.clip(c.id).map(settings);
                    assert_eq!(place(before), place(after), "recording, {at}");
                }
                // In another tempo it covers other beats, and its hits have moved.
                let same_tempo = before.tempo() == after.tempo();
                if let Some(now) = now
                    && (is_set && same_tempo || is_bent && (same_tempo || !c.follow_tempo))
                {
                    assert_eq!(sound(before, now), sound(after, now), "recording, {at}");
                }
                continue;
            }
            let previous = old.notes(c.source);
            let written = new.notes(c.source);
            notes.extend(
                written
                    .iter()
                    .filter(|n| !previous.contains(n))
                    .map(|n| n.id),
            );
            if is_new && now.is_some() {
                // A copy writes all that it shows.
                assert_eq!(now, after.clip(c.id), "{at}");
                let all = |p| heard(p, &|other, _| other.id == c.id);
                assert_eq!(all(before), all(after), "copy, {at}");
            }
            let is_bent = old.controls(c.source) != new.controls(c.source);
            let shown =
                |other: &&Clip| other.id == c.id && is_new || other.source == c.source && is_bent;
            for c in before.clips().filter(shown) {
                assert_eq!(controls(before, c), controls(after, c), "controls, {at}");
            }
        }
        let same = |p| heard(p, &|_, n| notes.contains(&n.id));
        assert_eq!(same(before), same(after), "notes, {at}");
        // Sample each ramp and the holds beyond the last point.
        for j in 0..=96 {
            let t = (TICKS_PER_WHOLE * j / 16) as f64;
            if old.curve(pan) != new.curve(pan) && pan_at(old, t) != pan_at(new, t) {
                assert_eq!(pan_at(before, t), pan_at(after, t), "pan at {t}, {at}");
            }
            let bpm = |p: &Project| p.tempo().bpm_at(t);
            if bpm(old) != bpm(new) {
                assert_eq!(bpm(before), bpm(after), "tempo at {t}, {at}");
            }
        }
        for t in new.strips_in_order() {
            let output = |p: &Project| p.track(t.id).map(|t| t.output);
            if output(old) != output(new) {
                assert_eq!(output(before), output(after), "output, {at}");
            }
            for send in new.sends(t.id) {
                if old.send(send.id) != Some(send) {
                    assert_eq!(before.send(send.id), after.send(send.id), "send, {at}");
                }
            }
            for slot in new.slots(t.id) {
                let chain = |p: &Project| p.slot(slot.id).and_then(|s| s.side_chain);
                if chain(old) != chain(new) {
                    assert_eq!(chain(before), chain(after), "side chain, {at}");
                }
            }
        }
    }
}

fn steps(list: &[u64]) -> Undo {
    Undo::parse(json!({"steps":list})).unwrap()
}

/// Of any agent, also if it was an undo.
fn last_step(s: &Rig) -> u64 {
    let mut newest = s.history().into_iter().rev();
    newest.find_map(|h| Some(h.author.agent?.task)).unwrap()
}

#[test]
fn selective_undo_preserves_later_music() {
    let bar = TICKS_PER_WHOLE;
    let seeds = std::env::var("MOSS_SEEDS").map_or(12, |n| n.parse().unwrap());
    let mut undone = 0;
    let mut refused = 0;
    let mut partly = 0;
    let mut batches = 0;
    let start = std::env::var("MOSS_SEEDS_FROM").map_or(1, |s| s.parse().unwrap());
    for seed in start..start + seeds {
        let mut state = seed as u64;
        let mut pick = |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as usize % n
        };
        let (mut first, mut s) = song();
        step(
            &mut first,
            &mut s,
            json!([
                {"do":"add_track","kind":"bus","name":"Room"},
                {"do":"add_track","kind":"bus","name":"Hall"},
                {"do":"add_send","track":"Keys","to":"Room","level_db":-6},
                {"do":"add_effect","track":"Keys","effect":"Compressor"}
            ]),
        );
        let clip = s.project().clips().next().unwrap().clone();
        let vox = add_voices(&mut first, &mut s);
        let second = ActionRunner::with_shared("Partner", first.shared());
        let mut desks = [first, second];
        let pan = Automated::Pan(clip.track);
        let original = s.project().clone();
        let mut log = Vec::new();
        for i in 0..24 {
            let actor = if i < 3 { i } else { pick(3) };
            let old = s.project().clone();
            let count = s.history().len();
            let at = 1 + pick(4);
            let key = 65 + i as u8;
            let mut task = None;
            if actor == 2 {
                let op = pick(7);
                let note = NewNote {
                    hold: Default::default(),
                    start: bar / 4,
                    length: bar / 8,
                    key,
                    velocity: 93,
                };
                let recording = s.project().clips_on(vox).next().map(|c| c.id);
                let _ = s.edit(|e| match (op, recording) {
                    (0, _) => e.add_notes(clip.source, &[note]).map(drop),
                    (1, _) => e.add_points(pan, &[(at as i64 * bar, 0.41)]).map(drop),
                    (2, _) => e.set_tempo_at(at as i64 * bar, Bpm::new(113.).unwrap()),
                    (3, _) => e.trim_right(&[(clip.id, bar / 2)]),
                    (4 | 5, Some(id)) => {
                        let hit = FlexPoint {
                            frame: 20_000,
                            heard_at: 20_000 + 100 * i as i64,
                        };
                        e.flex(id, &[hit], "Move Hit")
                    }
                    _ => e.set_pan(clip.track, 0.2),
                });
            } else {
                let mut actions = Vec::new();
                for _ in 0..1 + pick(3) {
                    let keep = pick(2) == 0;
                    let bus = ["Room", "Hall"][pick(2)];
                    let voice = ["r2", "r3", "r5"][pick(3)];
                    let at = 1 + pick(4);
                    let to = (1 + pick(6)).to_string();
                    actions.push(match pick(27) {
                    0 => json!({"do":"trim_region","region":"r1","to":"1.4"}),
                    1 => json!({"do":"add_notes","region":"r1","notes":[["1.3","1/8",key,90]]}),
                    2 => json!({"do":"change_notes","regions":"r1","length":"6 beats"}),
                    3 => json!({"do":"set_region","regions":"r1","loop_until":"5"}),
                    4 => {
                        json!({"do":"copy_regions","regions":"r1","alias":keep,"to":(at+4).to_string()})
                    }
                    5 => json!({"do":"delete_regions","regions":"r4"}),
                    6 => {
                        json!({"do":"write_controller","controller":"pitch bend","region":"r1","from":"1.2","to":"1.4","points":[["1.2",0.5]]})
                    }
                    7 => {
                        json!({"do":"write_automation","target":{"track":"Keys","control":"pan"},"from":at.to_string(),"to":(at+1).to_string(),"line":[5,key],"keep_last":keep})
                    }
                    8 => json!({"do":"set_tempo","at":at.to_string(),"bpm":100+i,"bend":0}),
                    9 => json!({"do":"set_send","send":"b1","to":bus}),
                    10 => json!({"do":"set_output","track":"Keys","to":bus}),
                    11 => json!({"do":"delete_track","track":bus}),
                    12 => json!({"do":"set_effect","slot":"s1","side_chain":bus}),
                    13 => json!({"do":"add_send","track":"Keys","to":bus,"level_db":-12}),
                    14 => json!({"do":"delete_controller","region":"r1","controller":"pitch bend"}),
                    15 => json!({"do":"move_regions","regions":"r4","by":"1 bar"}),
                    16 => json!({"do":"change_notes","regions":"r1","velocity":key}),
                    17 | 18 => json!({"do":"move_regions","regions":voice,"to":to}),
                    19 => json!({"do":"set_region","regions":voice,"loop_until":"9"}),
                    20 => json!({"do":"set_region","regions":voice,"gain_db":-(i as i32)}),
                    21 => json!({"do":"set_region","regions":voice,"mute":keep}),
                    22 => json!({"do":"copy_regions","regions":voice,"to":to}),
                    23 => json!({"do":"trim_region","region":voice,"to":to}),
                    24 => json!({"do":"delete_regions","regions":voice}),
                    25 => json!({"do":"split_regions","regions":voice,"at":[to]}),
                    _ => {
                        json!({"do":"set_strip","track":"Vox","flex":if keep {"slicing"} else {"off"}})
                    }
                });
                }
                if let Ok(v) = send(&mut desks[actor], &mut s, json!(actions)) {
                    task = v["step"].as_u64();
                }
            }
            if s.history().len() > count {
                log.push((actor, task, (old, s.project().clone())));
            }
        }

        // Several in one history, because each undo is the past of the next one.
        for round in 0..6 {
            let choices: Vec<_> = (0..log.len()).filter(|i| log[*i].1.is_some()).collect();
            let Some(&index) = choices.get(pick(choices.len().max(1))) else {
                break;
            };
            let (actor, task, _) = log[index];
            let before = s.project().clone();
            let at = format!("seed {seed}, undo {round}");
            let task = task.unwrap();
            // Two at once are the same as one after the other, the newer one first.
            let mut both: Vec<_> = log.iter().filter(|it| it.0 == actor).collect();
            both.retain(|it| it.1.is_some_and(|other| other != task));
            if let Some(other) = both.get(pick(both.len().max(1))).and_then(|it| it.1)
                && desks[actor].undo(&mut s, steps(&[task, other])).is_ok()
            {
                let after = s.project().clone();
                let receipt = last_step(&s);
                desks[actor].undo(&mut s, receipt).expect(&at);
                assert!(s.project() == &before, "{at}");
                let mut receipts = Vec::new();
                for step in [task.max(other), task.min(other)] {
                    desks[actor].undo(&mut s, step).expect(&at);
                    receipts.push(last_step(&s));
                }
                assert!(s.project() == &after, "{at}");
                for receipt in receipts.into_iter().rev() {
                    desks[actor].undo(&mut s, receipt).expect(&at);
                }
                assert!(s.project() == &before, "{at}");
                batches += 1;
            }
            let document = s.editor().document().clone();
            let history = json!({"kind":"history","limit":100});
            let history = desks[actor]
                .read(&mut s, &Pointing::default(), history)
                .unwrap();
            assert_eq!(s.editor().document(), &document, "{at}");
            let row = history["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["step"] == task);
            let undoable = row.unwrap()["undoable"].clone();
            if let Err(why) = desks[actor].undo(&mut s, task) {
                assert!(undoable.is_null() || undoable == false, "{at}: {why}");
                assert_eq!(s.editor().document(), &document, "{at}");
                refused += usize::from(index + 1 < log.len());
                let part = Undo::parse(json!({"step":task,"partly":true})).unwrap();
                let answer = desks[actor].undo(&mut s, part);
                assert_eq!(
                    why.text.contains("partly:true"),
                    answer.is_ok(),
                    "{at}: {why}"
                );
                let Ok(answer) = answer else {
                    assert_eq!(s.editor().document(), &document, "{at}");
                    continue;
                };
                partly += 1;
                assert!(!answer["left_out"].as_array().unwrap().is_empty(), "{at}");
                assert!(s.project() == &Project::of(s.editor().document()), "{at}");
                let later: Vec<_> = log[index + 1..]
                    .iter()
                    .map(|(.., step)| step.clone())
                    .collect();
                later_music_is_kept(&later, &before, s.project(), &at);
                let after = s.project().clone();
                let receipt = last_step(&s);
                desks[actor].undo(&mut s, receipt).expect(&at);
                assert_eq!(s.project(), &before, "{at}");
                desks[actor]
                    .undo(
                        &mut s,
                        Undo::parse(json!({"step":task,"partly":true})).unwrap(),
                    )
                    .expect(&at);
                assert_eq!(s.project(), &after, "{at}");
                // The log describes whole requests. Its before/after pair would
                // protect even the parts we just removed. Check the rest by
                // unwinding to the original song, including the part left out.
                break;
            }
            assert!(undoable.is_null() || undoable == true, "{at}");
            // To redo it and undo it once more ends in the same place.
            let after = s.project().clone();
            let receipt = last_step(&s);
            desks[actor].undo(&mut s, receipt).expect(&at);
            assert!(s.project() == &before, "{at}");
            desks[actor].undo(&mut s, task).expect(&at);
            assert!(s.project() == &after, "{at}");
            undone += usize::from(index + 1 < log.len());
            log.remove(index);
            let later: Vec<_> = log[index..].iter().map(|(.., step)| step.clone()).collect();
            later_music_is_kept(&later, &before, s.project(), &at);
        }
        // The rest, including parts left behind, can now go newest first.
        for (actor, task, _) in log.into_iter().rev() {
            let result = match task {
                Some(id) => desks[actor].undo(&mut s, id).map(drop),
                None => s
                    .undo(UndoScope::Everything)
                    .map(drop)
                    .map_err(Problem::from),
            };
            result.unwrap_or_else(|why| panic!("seed {seed}: {why}"));
        }
        // Unplayed sources are retained for redo. Compare the song that plays.
        let now = s.project();
        assert_eq!(
            now.strips_in_order(),
            original.strips_in_order(),
            "seed {seed}"
        );
        assert_eq!(now.tempo(), original.tempo(), "seed {seed}");
        for t in original.strips_in_order() {
            let id = t.id;
            assert!(now.clips_on(id).eq(original.clips_on(id)), "seed {seed}");
            assert_eq!(now.performance(id), original.performance(id), "seed {seed}");
            assert_eq!(now.audio_spans(id), original.audio_spans(id), "seed {seed}");
            assert_eq!(now.slots(id), original.slots(id), "seed {seed}");
            assert_eq!(now.sends(id), original.sends(id), "seed {seed}");
            for c in original.clips_on(id) {
                assert_eq!(now.notes(c.source), original.notes(c.source), "seed {seed}");
                assert_eq!(
                    now.controls(c.source),
                    original.controls(c.source),
                    "seed {seed}"
                );
            }
        }
    }
    // Neither everything nor nothing.
    println!(
        "{undone} undone, {refused} refused, {partly} of them undone in part, {batches} pairs"
    );
    assert!(seeds < 12 || undone > seeds && refused > seeds);
}

#[test]
fn undo_records_can_redo_an_edit() {
    let (mut d, mut s) = song();
    let id = step(
        &mut d,
        &mut s,
        json!([{"do":"set_strip","track":"Keys","pan":50}]),
    );
    let before = s.project().clone();
    let receipt = d.undo(&mut s, id).unwrap()["step"].as_u64().unwrap();
    let h = d
        .read(&mut s, &Pointing::default(), json!({"kind":"history"}))
        .unwrap();
    assert_eq!(h["items"][0]["step"], receipt);
    assert_eq!(h["items"][0]["undoable"], true);
    assert_eq!(h["items"][1]["undoable"], false);
    assert_eq!(h["items"][1]["step"], id);
    assert!(d.undo(&mut s, id).unwrap_err().text.contains("already"));
    d.undo(&mut s, receipt).unwrap();
    assert_eq!(s.project(), &before);
    assert!(d.undo(&mut s, receipt).is_err());
    d.undo(&mut s, id).unwrap();
}

#[test]
fn parameter_range_names_value() {
    let mut s = Rig::new("Anna");
    let (_, slot) = s.add_instrument("Keys");
    s.until("running", |s| runs(s, slot));
    let mut d = ActionRunner::new("Band");
    d.look(&s, &Pointing::default());
    let e = send(
        &mut d,
        &mut s,
        json!([{"do":"set_parameter","slot":"s1","parameter":7,"value":2}]),
    )
    .unwrap_err();
    assert!(e.text.contains("value"), "{e}");
}

#[test]
fn step_pages_count_each_note_once_per_original_alias() {
    let (mut d, mut s) = song();
    step(
        &mut d,
        &mut s,
        json!([{"do":"copy_regions","regions":"r1","to":"3","alias":true}]),
    );
    let id = step(
        &mut d,
        &mut s,
        json!([
            {"do":"delete_notes","regions":"r1"},
            {"do":"write_controller","region":"r1","controller":"pitch bend","from":"1","to":"1.3","points":[["1",0.7]]}
        ]),
    );
    step(
        &mut d,
        &mut s,
        json!([{"do":"copy_regions","regions":"r1","to":"5","alias":true}]),
    );
    let p = Pointing::default();
    let v = d
        .read(&mut s, &p, json!({"kind":"history","step":id}))
        .unwrap();
    assert_eq!(v["regions"].as_array().unwrap().len(), 2);
    for i in 0..2 {
        assert_eq!(v["regions"][i]["notes"]["removed"], 1);
    }
    assert_eq!(v["curves"][1]["from"], "3");
    let markers: Vec<_> = (1..=101)
        .map(|i| json!({"do":"add_marker","name":"Cue","at":i.to_string()}))
        .collect();
    let id = step(&mut d, &mut s, json!(markers));
    let first = d
        .read(&mut s, &p, json!({"kind":"history","step":id}))
        .unwrap();
    assert_eq!(first["markers"].as_array().unwrap().len(), 100);
    assert_eq!(first["more"], 1);
    let next = d
        .read(
            &mut s,
            &p,
            json!({"kind":"history","step":id,"skip":first["skip"]}),
        )
        .unwrap();
    assert_eq!(next["markers"].as_array().unwrap().len(), 1);
    assert_eq!(next["more"], 0);
    assert!(
        d.read(&mut s, &p, json!({"kind":"history","step":8000}))
            .is_err()
    );
}

#[test]
fn later_bus_deletion_keeps_the_fallback_it_wrote() {
    let (mut d, mut s) = song();
    step(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"bus","name":"A"},
            {"do":"add_track","kind":"bus","name":"B"},
            {"do":"set_output","track":"Keys","to":"A"}
        ]),
    );
    let routed = step(
        &mut d,
        &mut s,
        json!([{"do":"set_output","track":"Keys","to":"B"}]),
    );
    let deleted = step(&mut d, &mut s, json!([{"do":"delete_track","track":"B"}]));
    let before = s.editor().document().clone();
    let e = d.undo(&mut s, routed).unwrap_err();
    assert!(
        e.text.contains("t1") && e.text.contains(&format!("step {deleted}")),
        "{e}"
    );
    assert_eq!(s.editor().document(), &before);
}

#[test]
fn restoring_an_alias_cannot_add_repeats_of_a_later_note() {
    let (mut d, mut s) = song();
    step(
        &mut d,
        &mut s,
        json!([{"do":"copy_regions","regions":"r1","to":"3","alias":true}]),
    );
    let deleted = step(
        &mut d,
        &mut s,
        json!([{"do":"delete_regions","regions":"r2"}]),
    );
    let note = step(
        &mut d,
        &mut s,
        json!([{"do":"add_notes","region":"r1","notes":[["1.3","1/8",67,80]]}]),
    );
    blocked(&mut d, &mut s, deleted, note);
}

#[test]
fn a_complete_name_can_itself_end_in_an_ellipsis() {
    let (mut d, mut s) = song();
    let name = format!("{}…", "音".repeat(199));
    step(
        &mut d,
        &mut s,
        json!([{"do":"set_strip","track":"Keys","name":name}]),
    );
    d.read(
        &mut s,
        &Pointing::default(),
        json!({"kind":"strip","track":name}),
    )
    .unwrap();
}

#[test]
fn a_later_send_level_still_goes_to_the_same_bus() {
    for edit in [
        json!({"do":"set_send","send":"b1","level_db":-9}),
        json!({"do":"write_automation","target":{"send":"b1"},"from":"1","to":"2","hold":"-6 dB"}),
    ] {
        let (mut d, mut s) = song();
        step(
            &mut d,
            &mut s,
            json!([
                {"do":"add_track","kind":"bus","name":"Room"},
                {"do":"add_track","kind":"bus","name":"Hall"},
                {"do":"add_send","track":"Keys","to":"Room","level_db":0}
            ]),
        );
        let route = step(
            &mut d,
            &mut s,
            json!([{"do":"set_send","send":"b1","to":"Hall"}]),
        );
        let level = step(&mut d, &mut s, json!([edit]));
        blocked(&mut d, &mut s, route, level);
    }
}

#[test]
fn reconnect_replays_content_but_can_reuse_an_id_for_a_new_request() {
    let (mut d, mut s) = song();
    let req = |n| {
        Request::parse(json!({"id":"once","label":"Transpose","actions":[{"do":"transpose","regions":"r1","semitones":n}]})).unwrap()
    };
    let p = Pointing::default();
    let first = d.perform(&mut s, &p, &req(1)).unwrap();
    let shared = d.shared();
    drop(d);
    let before = s.editor().document().clone();
    let again = |d: &mut ActionRunner, s: &mut Rig| {
        let Outcome::Done(mut answer) = d.perform(s, &p, &req(1)).unwrap() else {
            panic!("it was done before")
        };
        // Nobody may take it for something that was done now.
        let note = answer.as_object_mut().unwrap().remove("repeated").unwrap();
        assert!(note.as_str().unwrap().contains("new id"));
        assert_eq!(Outcome::Done(answer), first);
    };
    let mut next = ActionRunner::with_shared("Band", shared.clone());
    again(&mut next, &mut s);
    assert!(next.perform(&mut s, &p, &req(2)).is_err());
    assert_eq!(s.editor().document(), &before);
    let mut other = ActionRunner::with_shared("Band", shared.clone());
    assert_ne!(other.perform(&mut s, &p, &req(2)).unwrap(), first);
    assert!(other.perform(&mut s, &p, &req(1)).is_err());
    again(
        &mut ActionRunner::with_shared("Band", shared.clone()),
        &mut s,
    );
    // The same words of another agent are its own request.
    let steps = s.history().len();
    let mut partner = ActionRunner::with_shared("Partner", shared);
    assert_ne!(partner.perform(&mut s, &p, &req(1)).unwrap(), first);
    assert_eq!(s.history().len(), steps + 1);
}

#[test]
fn reconnect_can_collect_only_its_own_job_and_numbers_keep_increasing() {
    let (mut d, mut s) = song();
    let measure = json!([{"do":"measure","from":"1","to":"2"}]);
    let n = send(&mut d, &mut s, measure.clone()).unwrap()["job"]
        .as_u64()
        .unwrap();
    let shared = d.shared();
    drop(d);
    let mut other = ActionRunner::with_shared("Other", shared.clone());
    assert!(other.job(&mut s, n).is_err());
    assert!(!other.cancel(&mut s, n));
    let mut next = ActionRunner::with_shared("Band", shared);
    support::until([&mut s], "reconnected job", |[s]| {
        next.job(s, n).unwrap()["finished"] == true
    });
    assert!(
        send(&mut other, &mut s, measure).unwrap()["job"]
            .as_u64()
            .unwrap()
            > n
    );
}

#[test]
fn undo_track_names_the_move_and_leaves_the_region() {
    let (mut d, mut s) = song();
    let track = step(
        &mut d,
        &mut s,
        json!([{"do":"add_track","kind":"instrument","name":"Other"}]),
    );
    let moved = step(
        &mut d,
        &mut s,
        json!([{"do":"move_regions","regions":"r1","track":"Other"}]),
    );
    blocked(&mut d, &mut s, track, moved);
    assert_eq!(s.project().clips().len(), 1);
}

#[test]
fn undo_instrument_protects_new_notes() {
    let (mut d, mut s) = song();
    let synth = step(
        &mut d,
        &mut s,
        json!([{"do":"add_effect","track":"Keys","effect":"Synth"}]),
    );
    let notes = step(
        &mut d,
        &mut s,
        json!([{"do":"add_notes","region":"r1","notes":[["1","1/8",60,90]]}]),
    );
    blocked(&mut d, &mut s, synth, notes);
}

#[test]
fn undo_zone_protects_its_new_notes() {
    let (mut d, mut s) = song();
    add_voices(&mut d, &mut s);
    let a = send(
        &mut d,
        &mut s,
        json!([{"do":"add_track","kind":"instrument","name":"Samples","instrument":"Sampler"}]),
    )
    .unwrap();
    let zone = step(
        &mut d,
        &mut s,
        json!([{"do":"add_zone","slot":a["done"][0]["slot"],"region":"r2"}]),
    );
    let notes = step(
        &mut d,
        &mut s,
        json!([{"do":"add_region","track":"Samples","at":"1","length":"1 bar","notes":[["1","1/8",60,90]]}]),
    );
    blocked(&mut d, &mut s, zone, notes);
}

#[test]
fn a_restored_track_follows_its_section_with_loops_and_automation() {
    let (mut d, mut s) = song();
    step(
        &mut d,
        &mut s,
        json!([
            {"do":"add_section","name":"Verse","length":"2 bars"},
            {"do":"add_section","name":"Bridge","length":"3 bars"},
            {"do":"set_region","regions":"r1","loop_until":"3"},
            {"do":"add_track","kind":"bus","name":"Room"},
            {"do":"add_send","track":"Keys","to":"Room","level_db":-6},
            {"do":"write_automation","target":{"send":"b1"},"from":"1.2","to":"2","hold":-12},
            {"do":"write_automation","target":{"track":"Keys","control":"pan"},"from":"1.2","to":"2","hold":25}
        ]),
    );
    let deleted = step(
        &mut d,
        &mut s,
        json!([{"do":"delete_track","track":"Keys"}]),
    );
    let moved = step(
        &mut d,
        &mut s,
        json!([{"do":"move_sections","sections":["a2"],"before":"a1"}]),
    );
    let check = |d: &mut ActionRunner, s: &mut Rig, start: &str, end: &str, note: &str| {
        let region = d
            .read(
                s,
                &Pointing::default(),
                json!({"kind":"region","region":"r1"}),
            )
            .unwrap();
        assert_eq!(region["at"], start);
        assert_eq!(region["loops_until"], end);
        assert_eq!(region["events"][0][0], note);
        let automation = d
            .read(
                s,
                &Pointing::default(),
                json!({"kind":"automation","track":"Keys"}),
            )
            .unwrap();
        let points = automation["items"].as_array().unwrap();
        for value in [25.0, -12.0] {
            assert!(
                points
                    .iter()
                    .any(|p| p["at"] == note && p["value"] == value),
                "{automation}"
            );
        }
    };
    d.undo(&mut s, deleted).unwrap();
    check(&mut d, &mut s, "4", "6", "4.2");
    let back = d.undo(&mut s, moved).unwrap();
    check(&mut d, &mut s, "1", "3", "1.2");
    d.undo(&mut s, back["step"].as_u64().unwrap()).unwrap();
    check(&mut d, &mut s, "4", "6", "4.2");
}

#[test]
fn undo_arrangement_protects_later_additions() {
    for action in [
        json!({"do":"add_region","track":"Keys","at":"2","length":"1 bar"}),
        json!({"do":"add_marker","name":"Cue","at":"2"}),
        json!({"do":"set_tempo","at":"2","bpm":100}),
        json!({"do":"write_automation","target":{"track":"Keys","control":"pan"},"from":"2","to":"3","hold":25}),
    ] {
        let (mut d, mut s) = song();
        step(
            &mut d,
            &mut s,
            json!([{"do":"add_section","name":"Intro","length":"2 bars"},{"do":"add_section","name":"Verse","length":"4 bars"}]),
        );
        let removed = step(
            &mut d,
            &mut s,
            json!([{"do":"remove_sections","sections":["a1"]}]),
        );
        let added = step(&mut d, &mut s, json!([action]));
        blocked(&mut d, &mut s, removed, added);
    }
}

#[test]
fn a_new_frame_around_the_same_music_can_go() {
    let region = |at: &str| json!({"do":"add_region","track":"Keys","at":at,"length":"1 bar"});
    let section =
        |name: &str, length: &str| json!({"do":"add_section","name":name,"length":length});
    for (frame, can_go) in [
        (json!([section("Outro", "2 bars"), region("9")]), true),
        (
            json!([{"do":"set_section","section":"a1","length":"3 bars"}]),
            true,
        ),
        (
            json!([{"do":"split_section","section":"a2","at":"4"}]),
            true,
        ),
        (json!([{"do":"clear_sections","sections":["a1"]}]), true),
        (json!([{"do":"copy_sections","sections":["a2"]}]), true),
        (
            json!([{"do":"copy_sections","sections":["a1"],"before":"a2"}]),
            false,
        ),
        (
            json!([{"do":"move_sections","sections":["a2"],"before":"a1"}]),
            false,
        ),
        (json!([{"do":"remove_sections","sections":["a2"]}]), false),
    ] {
        let (mut d, mut s) = song();
        step(
            &mut d,
            &mut s,
            json!([section("Intro", "2 bars"), section("Verse", "4 bars")]),
        );
        let framed = step(&mut d, &mut s, frame.clone());
        let later = step(&mut d, &mut s, json!([region("3"), region("5")]));
        if can_go {
            let undone = d.undo(&mut s, framed);
            assert!(undone.is_ok(), "{frame}: {undone:?}");
            let starts = s.project().clips().map(|c| c.start / TICKS_PER_WHOLE);
            assert_eq!(starts.collect::<Vec<_>>(), [0, 2, 4], "{frame}");
        } else {
            blocked(&mut d, &mut s, framed, later);
        }
    }
    // But a later section would lie over other music.
    let (mut d, mut s) = song();
    let first = step(&mut d, &mut s, json!([section("Intro", "2 bars")]));
    let second = step(&mut d, &mut s, json!([section("Verse", "4 bars")]));
    blocked(&mut d, &mut s, first, second);
}

#[test]
fn undo_reports_retained_edge() {
    // It was as long before, with no later note.
    let (mut d, mut s) = song();
    let long = json!([{"do":"add_notes","region":"r1","notes":[["1.4","3 beats",60,90]]}]);
    step(&mut d, &mut s, long);
    let before = s.project().clone();
    let trim = json!([{"do":"trim_region","region":"r1","to":"4"}]);
    let trim = step(&mut d, &mut s, trim);
    assert!(d.undo(&mut s, trim).unwrap().get("kept").is_none());
    assert_eq!(s.project(), &before);

    let (mut d, mut s) = song();
    let trim = step(
        &mut d,
        &mut s,
        json!([{"do":"trim_region","region":"r1","to":"4"}]),
    );
    step(
        &mut d,
        &mut s,
        json!([{"do":"add_notes","region":"r1","notes":[["3","1/8",60,90]]}]),
    );
    let answer = d.undo(&mut s, trim).unwrap();
    assert_eq!(answer["kept"][0]["region"], "r1", "{answer}");
    assert!(
        answer["kept"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("note")
    );
}

#[test]
fn undo_lists_dependencies_then_takes_them_back_together() {
    let (mut d, mut s) = song();
    let mut list = vec![];
    for pan in 1..=4 {
        list.push(step(
            &mut d,
            &mut s,
            json!([{"do":"set_strip","track":"Keys","pan":pan}]),
        ));
    }
    let before = s.project().clone();
    let h = s.history().len();
    let err = d.undo(&mut s, list[0]).unwrap_err();
    assert!(
        err.text
            .contains(&format!("{}, {}, {}", list[3], list[2], list[1])),
        "{err}"
    );
    for wrong in [&[list[3], list[0]][..], &[list[3], list[3]], &[]] {
        assert!(d.undo(&mut s, steps(wrong)).is_err());
        assert_eq!(&before, s.project());
    }
    // In any order.
    list.swap(1, 2);
    let answer = d.undo(&mut s, steps(&list)).unwrap();
    assert_eq!(s.history().len(), h + 1);
    assert_ne!(&before, s.project());
    d.undo(&mut s, answer["step"].as_u64().unwrap()).unwrap();
    assert_eq!(&before, s.project());
}

#[test]
fn several_steps_come_back_without_what_ben_has_taken_back_since() {
    let (mut d, mut s) = song();
    let keys = s.project().tracks_in_order()[0].id;
    let mut ben = moss_project_model::Editor::in_memory(moss_project_model::Person {
        id: moss_project_model::PersonId::generate(),
        name: "Ben".into(),
        colour: None,
    });
    let mut number = 0;
    let mut sync = |s: &mut Rig, ben: &mut moss_project_model::Editor| {
        let mut changes: Vec<_> = s.editor().unsent().cloned().collect();
        changes.extend(ben.take_outgoing());
        let numbered = changes.into_iter().map(|change| {
            number += 1;
            (number, change)
        });
        let changes: Vec<_> = numbered.collect();
        ben.receive(changes.clone()).unwrap();
        s.edit(|e| e.receive(changes)).unwrap();
        s.project().track(keys).unwrap().pan
    };
    sync(&mut s, &mut ben);
    ben.set_pan(keys, 0.2).unwrap();
    sync(&mut s, &mut ben);
    let pan = |v| json!([{"do":"set_strip","track":"Keys","pan":v}]);
    let first = step(&mut d, &mut s, pan(40));
    let second = step(&mut d, &mut s, pan(50));
    let undo = d.undo(&mut s, steps(&[first, second])).unwrap()["step"].as_u64();
    assert_eq!(sync(&mut s, &mut ben), 0.2);
    ben.undo(UndoScope::Everything).unwrap();
    assert_eq!(sync(&mut s, &mut ben), 0.);
    for both in [true, false] {
        let again = if both { undo.unwrap() } else { last_step(&s) };
        d.undo(&mut s, again).unwrap();
        assert_eq!(sync(&mut s, &mut ben), 0.5);
        if both {
            d.undo(&mut s, steps(&[second, first])).unwrap();
        } else {
            d.undo(&mut s, second).unwrap();
            assert_eq!(sync(&mut s, &mut ben), 0.4);
            d.undo(&mut s, first).unwrap();
        }
        assert_eq!(sync(&mut s, &mut ben), 0.);
    }
}

#[test]
fn an_as_name_can_be_the_name_of_something_that_is_there() {
    let (mut d, mut s) = song();
    let copy = json!([{"do":"duplicate_track","track":"Keys","as":"Keys"}]);
    send(&mut d, &mut s, copy).unwrap();
    let (mut d, mut s) = song();
    step(
        &mut d,
        &mut s,
        json!([
            {"do":"set_strip","track":"keys","name":"Piano","pan":20},
            {"do":"add_track","kind":"audio","name":"Guide","as":"keys"},
            {"do":"set_strip","track":"keys","pan":10}
        ]),
    );
    let pans = s.project().tracks_in_order().into_iter().map(|t| t.pan);
    assert_eq!(pans.collect::<Vec<_>>(), [0.2, 0.1]);
}

#[test]
fn id_case_and_exact_name_collisions() {
    for name in ["A1", "a1"] {
        let (mut d, mut s) = song();
        step(
            &mut d,
            &mut s,
            json!([{"do":"add_section","name":"Intro","length":"1 bar"},{"do":"add_section","name":name,"length":"1 bar"}]),
        );
        let answer = send(
            &mut d,
            &mut s,
            json!([{"do":"remove_sections","sections":[name]}]),
        );
        if name == "A1" {
            answer.unwrap();
            assert_eq!(s.project().song_sections()[0].name, "Intro");
        } else {
            let why = answer.unwrap_err().text;
            assert!(why.contains("a1") && why.contains("a2"), "{why}");
        }
    }
}

#[test]
fn positions_cannot_spill_into_the_next_unit() {
    let (mut d, mut s) = song();
    for (at, actual) in [
        ("1.5", "2"),
        ("1.25", "7"),
        ("2.75", "20.3"),
        ("1.1.5", "1.2"),
        ("1.1.1.241", "1.1.2"),
        ("99999", "too large"),
    ] {
        let why = send(
            &mut d,
            &mut s,
            json!([{"do":"add_marker","name":"Cue","at":at}]),
        )
        .unwrap_err()
        .text;
        assert!(why.contains(actual), "{why}");
    }
    let why = send(
        &mut d,
        &mut s,
        json!([{"do":"add_region","track":"Keys","at":"1","length":"100000 bars"}]),
    )
    .unwrap_err();
    assert!(why.text.contains("too large"), "{why}");
}

#[test]
fn signature_reports_short_bar_and_new_numbers() {
    let (mut d, mut s) = song();
    let reply = send(
        &mut d,
        &mut s,
        json!([{"do":"set_signature","at":"1.3","signature":"6/8"}]),
    )
    .unwrap();
    assert_eq!(reply["done"][0]["shortened_bar"]["length"], "2 beats");
    assert_eq!(reply["done"][0]["later_bars_renumbered"], true);
    for at in ["1.3", "2.7", "2.1.3"] {
        assert!(
            send(
                &mut d,
                &mut s,
                json!([{"do":"add_marker","name":"Cue","at":at}])
            )
            .is_err()
        );
    }
}

#[test]
fn corrective_errors_name_the_argument_or_alternative() {
    let (mut d, mut s) = song();
    let hidden = s.folder().join(".hidden").join("Take.wav");
    let cases = [
        (
            json!([{"do":"delete_controller","region":"r1","controller":64,"from":"1","to":"9"}]),
            "1 to 2",
        ),
        (
            json!([{"do":"split_regions","regions":"r1","at":["9"]}]),
            "1 to 2",
        ),
        (
            json!([{"do":"transpose","regions":"r1","semitones":1,"choose":{"velocity":[1,5]}}]),
            "velocity",
        ),
        (
            json!([{"do":"set_strip","track":"x","mute":true},{"do":"add_track","kind":"audio","name":"n","as":"x"}]),
            "action 2",
        ),
        (
            json!([{"do":"add_effect","track":"Keys","effect":"Unknown"}]),
            "Synth",
        ),
        (json!([{"do":"set_strip","track":"Keys","name":""}]), "name"),
        (
            json!([{"do":"import_audio","path":hidden,"at":"1"}]),
            "outside hidden folders",
        ),
    ];
    let mut failures = vec![];
    for (action, hint) in cases {
        let answer = send(&mut d, &mut s, action);
        if !matches!(&answer,Err(e) if e.text.contains(hint)) {
            failures.push((hint, answer));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(moss_actions::find("mute_track")[0].name, "set_strip");
}

#[test]
fn undo_lists_thirty_and_finds_an_intervening_human_edit() {
    let (mut d, mut s) = song();
    let track = s.project().tracks_in_order()[0].id;
    let pan = |v| json!([{"do":"set_strip","track":"Keys","pan":v}]);
    let first = step(&mut d, &mut s, pan(1));
    let mut later = vec![];
    for i in 2..=33 {
        later.push(step(&mut d, &mut s, pan(i)));
    }
    let why = d.undo(&mut s, first).unwrap_err().text;
    assert!(
        why.contains("34, 33, 32") && why.contains("2 more"),
        "{why}"
    );
    s.edit(|e| e.set_pan(track, -0.5)).unwrap();
    let last = step(&mut d, &mut s, pan(35));
    let before = s.editor().document().clone();
    let why = d.undo(&mut s, first).unwrap_err().text;
    assert!(why.contains("Anna") && !why.contains("Undo step"), "{why}");
    later.extend([first, last]);
    assert!(d.undo(&mut s, steps(&later)).is_err());
    assert_eq!(s.editor().document(), &before);
}

#[test]
fn redo_checks_later_notes_and_survives_reopening() {
    let (mut d, mut s) = song();
    let remove = step(
        &mut d,
        &mut s,
        json!([{"do":"delete_regions","regions":"r1"}]),
    );
    let receipt = d.undo(&mut s, remove).unwrap()["step"].as_u64().unwrap();
    let added = step(
        &mut d,
        &mut s,
        json!([{"do":"add_notes","region":"r1","notes":[["1","1/8",60,90]]}]),
    );
    assert!(d.undo(&mut s, receipt).is_err());
    d.undo(&mut s, added).unwrap();
    drop(d);
    s.open();
    let mut d = ActionRunner::new("Band");
    d.undo(&mut s, receipt).unwrap();
    assert_eq!(s.project().clips().len(), 0);
    d.undo(&mut s, remove).unwrap();
    assert_eq!(s.project().clips().len(), 1);
}

#[test]
fn names_that_equal_an_id_are_refused_for_every_named_kind() {
    for (actions, target, first, second) in [
        (
            json!([{"do":"add_track","kind":"audio","name":"t1"}]),
            json!({"do":"delete_track","track":"t1"}),
            "t1",
            "t2",
        ),
        (
            json!([{"do":"add_marker","name":"Intro","at":"1"},{"do":"add_marker","name":"m1","at":"2"}]),
            json!({"do":"delete_marker","marker":"m1"}),
            "m1",
            "m2",
        ),
        (
            json!([{"do":"add_region","track":"Keys","at":"2","length":"1 bar","name":"r1"}]),
            json!({"do":"delete_regions","regions":"r1"}),
            "r1",
            "r2",
        ),
        (
            json!([{"do":"add_group","name":"Band","tracks":["t1"]},{"do":"add_group","name":"g1","tracks":["t1"]}]),
            json!({"do":"remove_group","group":"g1"}),
            "g1",
            "g2",
        ),
    ] {
        let (mut d, mut s) = song();
        step(&mut d, &mut s, actions);
        let text = send(&mut d, &mut s, json!([target])).unwrap_err().text;
        assert!(text.contains(first) && text.contains(second), "{text}");
    }
}

#[test]
fn guidance_for_built_ins_empty_regions_folders_and_joins() {
    let (mut d, mut s) = song();
    step(
        &mut d,
        &mut s,
        json!([{"do":"add_effect","track":"Keys","effect":"Synth"},{"do":"add_region","track":"Keys","at":"3","length":"1 bar"}]),
    );
    for (action, hint) in [
        (
            json!({"do":"set_parameter","slot":"s1","parameter":7,"value":0.5}),
            "set_effect with knobs",
        ),
        (
            json!({"do":"transpose","regions":"r2","semitones":1}),
            "visible notes",
        ),
        (json!({"do":"join_regions","regions":"r2"}), "r2:"),
    ] {
        let why = send(&mut d, &mut s, json!([action])).unwrap_err().text;
        assert!(why.contains(hint) && !why.contains("r2: r2:"), "{why}");
    }
    let (mut d, mut s) = song();
    add_voices(&mut d, &mut s);
    let answer=send(&mut d,&mut s,json!([{"do":"set_region","regions":"r3","follow_tempo":false},{"do":"pack_takes","regions":["r2","r3"]}])).unwrap();
    let why = send(
        &mut d,
        &mut s,
        json!([{"do":"comp","region":answer["done"][1]["region"],"parts":[["8","9",1]]}]),
    )
    .unwrap_err()
    .text;
    assert!(why.contains("1 to 7"), "{why}");
}

#[test]
fn a_namesake_added_between_requests_also_gets_a_usable_id() {
    let (mut d, mut s) = song();
    s.edit(|e| e.add_track(TrackKind::Audio, "t1", None))
        .unwrap();
    let read = |d: &mut ActionRunner, s: &mut Rig| {
        d.read(
            s,
            &Pointing::default(),
            json!({"kind":"strip","track":"t1"}),
        )
    };
    let why = read(&mut d, &mut s).unwrap_err().text;
    assert!(why.contains("t1") && why.contains("t2"), "{why}");
    step(
        &mut d,
        &mut s,
        json!([{"do":"set_strip","track":"t2","name":"Second"},{"do":"set_strip","track":"t1","mute":true}]),
    );
    read(&mut d, &mut s).unwrap();
}

#[test]
fn redo_reapplies_the_value_even_when_the_previous_edit_was_undone_too() {
    let (mut d, mut s) = song();
    let pan = |v| json!([{"do":"set_strip","track":"Keys","pan":v}]);
    let a = step(&mut d, &mut s, pan(20));
    let b = step(&mut d, &mut s, pan(50));
    let before = s.project().clone();
    let receipt = d.undo(&mut s, b).unwrap()["step"].as_u64().unwrap();
    d.undo(&mut s, a).unwrap();
    let at_zero = s.project().clone();
    d.undo(&mut s, receipt).unwrap();
    assert_eq!(s.project(), &before);
    d.undo(&mut s, b).unwrap();
    assert_eq!(s.project(), &at_zero);
}

#[test]
fn a_note_outside_the_zone_does_not_need_it() {
    let (mut d, mut s) = song();
    add_voices(&mut d, &mut s);
    let a = send(
        &mut d,
        &mut s,
        json!([{"do":"add_track","kind":"instrument","name":"Samples","instrument":"Sampler"}]),
    )
    .unwrap();
    let zone = step(
        &mut d,
        &mut s,
        json!([
            {"do":"add_zone","slot":a["done"][0]["slot"],"region":"r2","as":"sample"},
            {"do":"set_zone","zone":"sample","keys":[50,70],"velocities":[70,90]}
        ]),
    );
    step(
        &mut d,
        &mut s,
        json!([{"do":"add_region","track":"Samples","at":"1","length":"1 bar","notes":[["1","1/8",60,100],["1.3","1/8",48,80]]}]),
    );
    d.undo(&mut s, zone).unwrap();
}

#[test]
fn a_region_and_its_deleted_track_redo_together() {
    let (mut d, mut s) = song();
    let add = step(
        &mut d,
        &mut s,
        json!([{"do":"add_region","track":"Keys","at":"2","length":"1 bar"}]),
    );
    let del = step(
        &mut d,
        &mut s,
        json!([{"do":"delete_track","track":"Keys"}]),
    );
    let hidden = s.project().clone();
    let id = d.undo(&mut s, steps(&[del, add])).unwrap()["step"]
        .as_u64()
        .unwrap();
    let redo = d.undo(&mut s, id).unwrap()["step"].as_u64().unwrap();
    assert_eq!(s.project(), &hidden);
    d.undo(&mut s, redo).unwrap();
    assert_eq!(s.project().clips().len(), 1);
}

#[test]
fn a_partly_restored_delete_survives_reopening() {
    for redo in [false, true] {
        let (mut d, mut s) = song();
        let actions = json!([{"do":"add_marker","at":"2","name":"Gone"}]);
        step(&mut d, &mut s, actions);
        let both = s.project().clone();
        let del = step(
            &mut d,
            &mut s,
            json!([{"do":"delete_regions","regions":"r1"},{"do":"delete_marker","marker":"m1"}]),
        );
        let track = step(
            &mut d,
            &mut s,
            json!([{"do":"delete_track","track":"Keys"}]),
        );
        let answer = d
            .undo(
                &mut s,
                Undo::parse(json!({"step":del,"partly":true})).unwrap(),
            )
            .unwrap();
        assert_eq!(answer["left_out"][0]["ids"], json!(["r1"]));
        assert_eq!(s.project().markers().len(), 1);
        drop(d);
        s.open();
        let mut d = ActionRunner::new("Band");
        if redo {
            d.undo(&mut s, answer["step"].as_u64().unwrap()).unwrap();
        }
        d.undo(&mut s, track).unwrap();
        d.undo(&mut s, del).unwrap();
        assert_eq!(s.project(), &both);
    }
}

#[test]
fn undo_names_the_step_that_now_has_the_notes() {
    for how in ["make_independent", "join_regions", "stretch_midi"] {
        let (mut d, mut s) = song();
        step(
            &mut d,
            &mut s,
            json!([{"do":"add_notes","region":"r1","notes":[["1.3","1/8",62,91]]}]),
        );
        if how == "join_regions" {
            step(
                &mut d,
                &mut s,
                json!([{"do":"copy_regions","regions":"r1","to":"2"}]),
            );
        }
        let del = step(
            &mut d,
            &mut s,
            json!([{"do":"delete_notes","regions":"r1","choose":{"pitch":62}}]),
        );
        let action = match how {
            "join_regions" => json!({"do":how,"regions":["r1","r2"]}),
            "make_independent" => json!({"do":how,"regions":"r1"}),
            _ => json!({"do":how,"regions":"r1","ratio":2}),
        };
        let later = step(&mut d, &mut s, json!([action]));
        let error = d.undo(&mut s, del).unwrap_err().text;
        assert!(
            error.contains(&format!("Undo step {later} first")),
            "{how}: {error}"
        );
        d.undo(&mut s, later).unwrap();
        d.undo(&mut s, del).unwrap();
        let source = s.project().clips().next().unwrap().source;
        assert_eq!(s.project().notes(source).len(), 2);
    }
}

#[test]
fn undo_of_notes_names_the_alias_that_has_its_own_by_now() {
    let (mut d, mut s) = song();
    let mut step = |actions| step(&mut d, &mut s, actions);
    step(json!([{"do":"copy_regions","regions":"r1","to":"2","alias":true}]));
    let del = step(json!([{"do":"delete_notes","regions":"r1","choose":{"pitch":60}}]));
    step(json!([{"do":"make_independent","regions":"r2"}]));
    let before = s.project().clips().next().unwrap().source;
    assert!(s.project().notes(before).is_empty());
    let answer = d.undo(&mut s, del).unwrap();
    assert_eq!(answer["left_out"][0]["ids"], json!(["r2"]), "{answer}");
    let why = answer["left_out"][0]["reason"].as_str().unwrap();
    assert!(why.contains("its own notes"), "{why}");
    assert!(!s.project().notes(before).is_empty());
}

/// A connection that has not read the region only knows what it was told itself.
#[test]
fn after_a_reconnect_the_numbers_of_selected_notes_count() {
    let (mut d, mut s) = song();
    let region = json!({"kind":"region","region":"r1"});
    d.read(&mut s, &Pointing::default(), region).unwrap();
    let shared = d.shared();
    drop(d);
    let mut next = ActionRunner::with_shared("Band", shared);
    let up = json!([{"do":"transpose","regions":"r1","semitones":1,"choose":{"numbers":[1]}}]);
    let error = send(&mut next, &mut s, up.clone()).unwrap_err().text;
    assert!(error.contains("earlier connection"), "{error}");
    let clip = s.project().clips().next().unwrap().clone();
    let pointing = Pointing {
        notes: Some((clip.id, vec![s.project().notes(clip.source)[0].id])),
        ..Default::default()
    };
    next.look(&s, &pointing);
    send(&mut next, &mut s, up).unwrap();
    assert_eq!(s.project().notes(clip.source)[0].key, 61);
}

fn chosen(step: u64, actions: &[usize]) -> Undo {
    Undo::parse(json!({"step":step,"actions":actions})).unwrap()
}

/// The actions of a step as the history lists them.
fn listed(d: &mut ActionRunner, s: &mut Rig, step: u64) -> Vec<Value> {
    let query = json!({"kind":"history","step":step});
    let mut answer = d.read(s, &Pointing::default(), query).unwrap();
    match answer["actions"].take() {
        Value::Array(rows) => rows,
        _ => panic!("no actions in {answer}"),
    }
}

/// The song of [`song`] and a step with several things that have to do with each other or not.
fn mixed_step() -> (ActionRunner, Rig, u64) {
    let (mut d, mut s) = song();
    let actions = json!([
        {"do":"set_tempo","at":"1","bpm":93},
        {"do":"add_track","kind":"instrument","name":"Pad","as":"pad"},
        {"do":"add_region","track":"pad","at":"1","length":"1 bar","notes":[["1","1/4",48,70]],"as":"chords"},
        {"do":"set_strip","track":"Keys","volume_db":-6},
        {"do":"change_notes","regions":"r1","velocity":40},
        {"do":"add_notes","region":"r1","notes":[["1.3","1/8",64,90]]}
    ]);
    let mixed = step(&mut d, &mut s, actions);
    (d, s, mixed)
}

#[test]
fn one_action_of_a_step_is_undone_and_redone() {
    let (mut d, mut s, mixed) = mixed_step();
    let rows = listed(&mut d, &mut s, mixed);
    let row = |action, name: &str, id: &str| json!({"action":action,"do":name,"ids":[id]});
    assert_eq!(
        rows,
        [
            json!({"action":1,"do":"set_tempo","ids":[],"what":["project"]}),
            row(2, "add_track", "t2"),
            row(3, "add_region", "r2"),
            row(4, "set_strip", "t1"),
            row(5, "change_notes", "r1"),
            row(6, "add_notes", "r1"),
        ]
    );
    let all = s.project().clone();
    let keys = all.tracks_in_order()[0].id;
    let volume = |s: &Rig| s.project().track(keys).unwrap().volume_db;
    let velocities = |s: &Rig| -> Vec<u8> {
        let notes = s
            .project()
            .notes(s.project().clips().next().unwrap().source);
        notes.iter().map(|note| note.velocity).collect()
    };

    let answer = d.undo(&mut s, chosen(mixed, &[4])).unwrap();
    assert_eq!(answer["undone"], mixed);
    assert_eq!(answer["actions"], json!([4]));
    assert!(answer.get("left_out").is_none(), "{answer}");
    assert_eq!(volume(&s), 0.0);
    assert_eq!(s.project().bpm().get(), 93.0);
    assert_eq!(s.project().clips().len(), 2);
    assert_eq!(velocities(&s), [40, 90]);
    let last = s.history().last().unwrap().clone();
    assert_eq!(last.label, "Undo Part of Arrange");
    assert!(last.author.agent.is_some_and(|a| a.name == "Band"));
    let undone: Vec<_> = (listed(&mut d, &mut s, mixed).iter())
        .map(|row| row["undone"] == true)
        .collect();
    assert_eq!(undone, [false, false, false, true, false, false]);
    let again = d.undo(&mut s, chosen(mixed, &[4])).unwrap_err().text;
    assert!(again.contains("action 4 was already undone"), "{again}");

    // Two actions can have to do with the same region and still go one by one.
    let notes = d.undo(&mut s, chosen(mixed, &[5])).unwrap();
    assert_eq!(velocities(&s), [80, 90]);
    let receipt = |answer: &Value| answer["step"].as_u64().unwrap();
    d.undo(&mut s, receipt(&notes)).unwrap();
    assert_eq!(velocities(&s), [40, 90]);

    // The undo is a step like any other. It outlives the connection and the program.
    drop(d);
    s.open();
    let mut d = ActionRunner::new("Band");
    d.undo(&mut s, receipt(&answer)).unwrap();
    assert_eq!(s.project(), &all);
    assert!(
        listed(&mut d, &mut s, mixed)
            .iter()
            .all(|row| row["undone"].is_null())
    );
    let answer = d.undo(&mut s, chosen(mixed, &[6, 1])).unwrap();
    assert_eq!(velocities(&s), [40]);
    assert_eq!(s.project().bpm().get(), 120.0);
    d.undo(&mut s, receipt(&answer)).unwrap();
    assert_eq!(s.project(), &all);
}

#[test]
fn an_action_stays_if_others_were_built_on_it() {
    let (mut d, mut s, mixed) = mixed_step();
    let refused = |d: &mut ActionRunner, s: &mut Rig, step, actions: &[usize], words: &[&str]| {
        let before = s.project().clone();
        let steps = s.history().len();
        let why = d.undo(s, chosen(step, actions)).unwrap_err().text;
        for word in words {
            assert!(why.contains(word), "{why} lacks {word}");
        }
        assert_eq!((s.project(), s.history().len()), (&before, steps));
    };
    // The region is on the track of that step.
    let words = ["action 3 has", "Use actions:[2, 3] to undo them together."];
    refused(&mut d, &mut s, mixed, &[2], &words);
    // One that was built on another goes without it.
    let region = d.undo(&mut s, chosen(mixed, &[3])).unwrap()["step"].as_u64();
    assert_eq!(s.project().tracks_in_order().len(), 2);
    assert_eq!(s.project().clips().len(), 1);
    d.undo(&mut s, region.unwrap()).unwrap();

    // Also if a later step was built on it. That one can go first.
    let actions = json!([{"do":"change_notes","regions":"r1","velocity":99}]);
    let louder = step(&mut d, &mut s, actions);
    let first = format!("Undo step {louder} first.");
    refused(&mut d, &mut s, mixed, &[5], &["the notes", &first]);
    d.undo(&mut s, chosen(mixed, &[2, 3])).unwrap();
    assert_eq!(s.project().tracks_in_order().len(), 1);
    d.undo(&mut s, louder).unwrap();
    d.undo(&mut s, chosen(mixed, &[5])).unwrap();
    // What is left of the step goes as a whole.
    d.undo(&mut s, mixed).unwrap();
    let (_, fresh) = song();
    assert_eq!(s.project().bpm(), fresh.project().bpm());
    assert!(
        s.history()
            .iter()
            .any(|h| h.is_undone && h.label == "Arrange")
    );
    let gone = d.undo(&mut s, chosen(mixed, &[1])).unwrap_err().text;
    assert!(gone.contains("already undone"), "{gone}");
}

#[test]
fn undo_advice_keeps_the_later_step_that_must_go_first() {
    let (mut d, mut s) = song();
    let mixed = step(
        &mut d,
        &mut s,
        json!([
            {"do":"set_strip","track":"Keys","volume_db":-3},
            {"do":"set_strip","track":"Keys","volume_db":-6}
        ]),
    );
    let later = step(
        &mut d,
        &mut s,
        json!([{"do":"set_strip","track":"Keys","volume_db":-9}]),
    );
    let before = s.project().clone();
    let len = s.history().len();
    let why = d.undo(&mut s, chosen(mixed, &[1])).unwrap_err().text;
    assert!(why.contains(&format!("Undo step {later} first.")), "{why}");
    assert_eq!((s.project(), s.history().len()), (&before, len));

    d.undo(&mut s, later).unwrap();
    let why = d.undo(&mut s, chosen(mixed, &[1])).unwrap_err().text;
    assert!(why.contains("Use actions:[1, 2]"), "{why}");
    d.undo(&mut s, chosen(mixed, &[1, 2])).unwrap();
    assert_eq!(s.project().tracks_in_order()[0].volume_db, 0.0);
}

/// Two sections of two bars, and behind them a region and a marker at bar 5.
fn song_with_sections() -> (ActionRunner, Rig) {
    let (mut d, mut s) = song();
    let actions = json!([
        {"do":"add_track","kind":"instrument","name":"Other"},
        {"do":"add_region","track":"Other","at":"5","length":"1 bar","notes":[["5.1","1/8",50,80]]},
        {"do":"add_marker","name":"Coda","at":"5"},
        {"do":"add_section","name":"Intro","length":"2 bars"},
        {"do":"add_section","name":"Verse","length":"2 bars"}
    ]);
    step(&mut d, &mut s, actions);
    (d, s)
}

/// The names of the sections, and at which beat the regions and the markers are.
fn places(s: &Rig) -> (Vec<String>, Vec<i64>, Vec<i64>) {
    let p = s.project();
    let beat = |tick: i64| tick / (TICKS_PER_WHOLE / 4);
    let mut regions: Vec<_> = p.clips().map(|clip| beat(clip.start)).collect();
    regions.sort_unstable();
    let sections = p.song_sections().iter().map(|section| section.name.clone());
    let markers = p.markers().iter().map(|marker| beat(marker.tick));
    (sections.collect(), regions, markers.collect())
}

/// Something is deleted and the sections move, in one request. What has come back goes along
/// when the sections go back, no matter who does that and how.
#[test]
fn what_an_action_brought_back_follows_the_sections_of_its_step() {
    #[derive(Debug)]
    enum Rest {
        Action,
        Step,
        Partly,
        ByHand,
    }
    for gone in [
        json!({"do":"delete_regions","regions":"r2"}),
        json!({"do":"delete_marker","marker":"m1"}),
        json!({"do":"delete_track","track":"Other"}),
    ] {
        for rest in [Rest::Action, Rest::Step, Rest::Partly, Rest::ByHand] {
            let at = format!("{gone} {rest:?}");
            let (mut d, mut s) = song_with_sections();
            let before = places(&s);
            let actions = json!([
                gone,
                {"do":"copy_sections","sections":["a1"]},
                {"do":"set_strip","track":"Keys","pan":20}
            ]);
            let mixed = step(&mut d, &mut s, actions);
            d.undo(&mut s, chosen(mixed, &[1])).unwrap();
            let (sections, regions, markers) = places(&s);
            assert_eq!(sections, ["Intro", "Verse", "Intro"], "{at}");
            assert_eq!(
                (regions.last(), &markers[..]),
                (Some(&24), &[24][..]),
                "{at}"
            );
            let answer = match rest {
                Rest::Action => d.undo(&mut s, chosen(mixed, &[2])).unwrap(),
                Rest::Step => d.undo(&mut s, mixed).unwrap(),
                Rest::Partly => {
                    let part = json!({"step":mixed,"partly":true});
                    d.undo(&mut s, Undo::parse(part).unwrap()).unwrap()
                }
                Rest::ByHand => {
                    let history = s.history();
                    let agent = |h: &moss_project_model::HistoryEntry| h.author.agent.clone();
                    let mut steps = history.iter();
                    let made = steps.find(|h| agent(h).is_some_and(|a| a.task == mixed));
                    let id = made.unwrap().id;
                    s.edit(|e| e.undo_changes(&[id])).unwrap();
                    json!({})
                }
            };
            assert!(answer.get("left_out").is_none(), "{at}: {answer}");
            assert_eq!(places(&s), before, "{at}");
        }
    }
}

/// The section moves of another action have nothing to do with an action, neither with its
/// redo nor with what counts as undone.
#[test]
fn an_action_is_judged_by_itself_beside_moved_sections() {
    let (mut d, mut s) = song_with_sections();
    let actions = json!([
        {"do":"add_section","name":"Outro","length":"2 bars"},
        {"do":"move_sections","sections":["a2"],"before":"a1"}
    ]);
    let mixed = step(&mut d, &mut s, actions);
    let receipt = d.undo(&mut s, chosen(mixed, &[1])).unwrap()["step"].take();
    let add = json!([{"do":"add_region","track":"Other","at":"6","length":"1 bar"}]);
    step(&mut d, &mut s, add);
    let (_, regions, _) = places(&s);
    d.undo(&mut s, receipt.as_u64().unwrap()).unwrap();
    assert_eq!(places(&s).0, ["Verse", "Intro", "Outro"]);
    assert_eq!(places(&s).1, regions);

    // It comes back at another place than where the first action had put it, but that is not
    // the undo of the first one.
    let (mut d, mut s) = song_with_sections();
    let before = places(&s);
    let actions = json!([
        {"do":"move_regions","regions":"r2","by":"1 beat"},
        {"do":"delete_track","track":"Other"},
        {"do":"copy_sections","sections":["a1"]}
    ]);
    let mixed = step(&mut d, &mut s, actions);
    d.undo(&mut s, chosen(mixed, &[2])).unwrap();
    let undone = |d: &mut ActionRunner, s: &mut Rig| -> Vec<bool> {
        let rows = listed(d, s, mixed);
        rows.iter().map(|row| row["undone"] == true).collect()
    };
    assert_eq!(undone(&mut d, &mut s), [false, true, false]);
    d.undo(&mut s, mixed).unwrap();
    assert_eq!(undone(&mut d, &mut s), [true; 3]);
    assert_eq!(places(&s), before);
}

/// The step remembers each value between two actions.
#[test]
fn actions_that_wrote_the_same_value_go_one_by_one_or_together() {
    let (mut d, mut s) = song();
    let twice = json!([
        {"do":"set_strip","track":"Keys","volume_db":-3},
        {"do":"set_strip","track":"Keys","pan":10},
        {"do":"set_strip","track":"Keys","volume_db":-9}
    ]);
    let twice = step(&mut d, &mut s, twice);
    let strip = |s: &Rig| {
        let keys = s.project().tracks_in_order()[0];
        (keys.volume_db, keys.pan != 0.0)
    };
    let why = d.undo(&mut s, chosen(twice, &[1])).unwrap_err().text;
    assert!(
        why.contains("action 3 has changed the track “Keys” since"),
        "{why}"
    );
    assert!(
        why.contains("Use actions:[1, 3] to undo them together."),
        "{why}"
    );
    // Also after the program was closed.
    s.open();
    let mut d = ActionRunner::new("Band");
    let last = d.undo(&mut s, chosen(twice, &[3])).unwrap();
    assert_eq!(strip(&s), (-3.0, true));
    d.undo(&mut s, last["step"].as_u64().unwrap()).unwrap();
    assert_eq!(strip(&s), (-9.0, true));
    let both = d.undo(&mut s, chosen(twice, &[1, 3])).unwrap();
    assert!(both.get("left_out").is_none(), "{both}");
    assert_eq!(strip(&s), (0.0, true));
    // The last one takes the step along.
    d.undo(&mut s, chosen(twice, &[2])).unwrap();
    assert_eq!(s.history().last().unwrap().label, "Undo Arrange");
    let gone = d.undo(&mut s, twice).unwrap_err().text;
    assert!(gone.contains("already undone"), "{gone}");

    // Moss names all that has to go together, and then it can.
    for actions in [
        json!([
            {"do":"add_region","track":"Keys","at":"5","length":"1 bar","notes":[["5.1","1/8",50,80]],"as":"n"},
            {"do":"add_track","kind":"instrument","name":"New"},
            {"do":"move_regions","regions":"n","track":"New"}
        ]),
        json!([
            {"do":"copy_regions","regions":"r1","to":"6","alias":true,"as":"c"},
            {"do":"make_independent","regions":"c"},
            {"do":"transpose","regions":"c","semitones":3}
        ]),
        json!([
            {"do":"split_regions","regions":"r1","at":["1.3"]},
            {"do":"join_regions","regions":{"track":"Keys","from":"1","to":"2"}},
            {"do":"set_strip","track":"Keys","mute":true}
        ]),
    ] {
        let (mut d, mut s) = song();
        let before = s.project().clone();
        let count = actions.as_array().unwrap().len();
        let mixed = step(&mut d, &mut s, actions.clone());
        let after = s.project().clone();
        for one in 1..=count {
            let mut wanted = vec![one];
            let answer = loop {
                match d.undo(&mut s, chosen(mixed, &wanted)) {
                    Ok(answer) => break answer,
                    Err(why) => {
                        let list = why.text.split_once("Use actions:[");
                        let list = list.unwrap_or_else(|| panic!("{actions} {why}")).1;
                        let list = list.split_once(']').unwrap().0.split(", ");
                        let more: Vec<_> = list.map(|n| n.parse().unwrap()).collect();
                        assert!(more.len() > wanted.len(), "{actions} {why}");
                        wanted = more;
                    }
                }
            };
            assert!(answer.get("left_out").is_none(), "{actions} {answer}");
            if wanted.len() == count {
                assert!(
                    s.project().clips().eq(before.clips()),
                    "{actions} {wanted:?}"
                );
            }
            d.undo(&mut s, answer["step"].as_u64().unwrap()).unwrap();
            assert_eq!(s.project(), &after, "{actions} {wanted:?}");
        }
    }
}

/// The list says what was undone, also if nothing in the song shows it, and after a redo of
/// something else.
#[test]
fn the_list_shows_which_actions_are_undone() {
    let (mut d, mut s) = song();
    let ride = |db: i32| {
        json!({"do":"write_automation","target":{"track":"Keys","control":"volume"},
            "points":[["1",db],["2",db - 3]],"from":"1","to":"2"})
    };
    let pan = json!({"do":"set_strip","track":"Keys","pan":20});
    let mixed = step(&mut d, &mut s, json!([ride(-3), ride(-9), pan]));
    let undone = |d: &mut ActionRunner, s: &mut Rig, step| -> Vec<bool> {
        let rows = listed(d, s, step);
        rows.iter().map(|row| row["undone"] == true).collect()
    };
    d.undo(&mut s, chosen(mixed, &[1, 2])).unwrap();
    assert_eq!(undone(&mut d, &mut s, mixed), [true, true, false]);
    let again = d.undo(&mut s, chosen(mixed, &[1, 2])).unwrap_err().text;
    assert!(again.contains("action 1 was already undone"), "{again}");
    d.undo(&mut s, chosen(mixed, &[3])).unwrap();
    assert_eq!(undone(&mut d, &mut s, mixed), [true; 3]);
    let page = json!({"kind":"history"});
    let page = d.read(&mut s, &Pointing::default(), page).unwrap();
    let rows = page["items"].as_array().unwrap();
    let row = rows.iter().find(|row| row["step"] == mixed).unwrap();
    assert!(row["undone"] == true && row["undoable"] != true, "{row}");

    // The track comes back without the volume, which was undone before.
    let actions = json!([
        {"do":"add_track","kind":"instrument","name":"Pad","as":"pad"},
        {"do":"set_strip","track":"pad","volume_db":-6},
        {"do":"set_strip","track":"Keys","pan":30}
    ]);
    let mixed = step(&mut d, &mut s, actions);
    d.undo(&mut s, chosen(mixed, &[2])).unwrap();
    let track = d.undo(&mut s, chosen(mixed, &[1])).unwrap()["step"].as_u64();
    assert_eq!(undone(&mut d, &mut s, mixed), [true, true, false]);
    d.undo(&mut s, track.unwrap()).unwrap();
    assert_eq!(undone(&mut d, &mut s, mixed), [false, true, false]);
    let pad = s.project().tracks_in_order()[1];
    assert_eq!((pad.name.as_str(), pad.volume_db), ("Pad", 0.0));
}

#[test]
fn actions_are_chosen_from_one_active_step() {
    let (mut d, mut s, mixed) = mixed_step();
    let receipt = d.undo(&mut s, chosen(mixed, &[4])).unwrap()["step"].take();
    let before = s.editor().document().clone();
    for (wanted, words) in [
        (json!({"step":mixed,"actions":[7]}), "only actions 1 to 6"),
        (json!({"step":mixed,"actions":[0]}), "only actions 1 to 6"),
        (json!({"step":mixed,"actions":[]}), "one or more actions"),
        (
            json!({"step":mixed,"actions":[1],"partly":true}),
            "leave out partly",
        ),
        (json!({"steps":[mixed],"actions":[1]}), "only with one step"),
        (json!({"actions":[1]}), "Give one step"),
        (json!({"step":receipt,"actions":[1]}), "redo it in full"),
    ] {
        let error = d.undo(&mut s, Undo::parse(wanted).unwrap()).unwrap_err();
        assert!(error.text.contains(words), "{error} lacks {words}");
    }
    assert_eq!(s.editor().document(), &before);
}

#[test]
fn a_note_of_a_step_undone_in_part_keeps_the_edge() {
    let (mut d, mut s) = (ActionRunner::new("Band"), Rig::new("Anna"));
    step(
        &mut d,
        &mut s,
        json!([
            {"do":"add_track","kind":"instrument","name":"Keys"},
            {"do":"add_region","track":"Keys","at":"1","length":"8 bars","notes":[["1.2","1/8",60,80]]}
        ]),
    );
    step(
        &mut d,
        &mut s,
        json!([{"do":"trim_region","region":"r1","to":"3"}]),
    );
    let edge = step(
        &mut d,
        &mut s,
        json!([
            {"do":"trim_region","region":"r1","to":"9"},
            {"do":"add_marker","at":"1","name":"Here"}
        ]),
    );
    let music = step(
        &mut d,
        &mut s,
        json!([
            {"do":"add_notes","region":"r1","notes":[["6","1/8",99,80]]},
            {"do":"add_marker","at":"5","name":"There"}
        ]),
    );
    d.undo(&mut s, chosen(music, &[2])).unwrap();
    let why = d.undo(&mut s, chosen(edge, &[1])).unwrap_err().text;
    assert!(why.contains(&format!("Undo step {music} first.")), "{why}");
    let track = s.project().tracks_in_order()[0].id;
    assert!(
        s.project()
            .performance(track)
            .notes
            .iter()
            .any(|n| n.key == 99)
    );
}
