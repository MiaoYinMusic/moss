#[path = "../../session/tests/support.rs"]
mod support;

use moss_actions::{Desk, Outcome, Pointing, Problem, Request};
use moss_model::TICKS_PER_WHOLE;
use serde_json::{Value, json};
use support::Rig;

fn send(d: &mut Desk, s: &mut Rig, actions: Value) -> Result<Value, Problem> {
    let req: Request =
        serde_json::from_value(json!({"label":"Arrange","actions":actions})).unwrap();
    match d.perform(s, &Pointing::default(), &req)? {
        Outcome::Done(v) => Ok(v),
        Outcome::NotYet(why) => panic!("{why}"),
    }
}

fn step(d: &mut Desk, s: &mut Rig, actions: Value) -> u64 {
    send(d, s, actions).unwrap()["step"].as_u64().unwrap()
}

fn song() -> (Desk, Rig) {
    let (mut d, mut s) = (Desk::new("Band"), Rig::new("Anna"));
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
        let (mut d, mut s) = (Desk::new("Band"), Rig::new("Anna"));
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
    let mut next = Desk::with_shared("Band", first.shared());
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
            &s,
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
    let mut next = Desk::new("Band");
    let new = step(
        &mut next,
        &mut s,
        json!([{"do":"add_marker","at":"2","name":"New"}]),
    );
    assert!(new > old);
    assert!(Desk::new("Someone").undo(&mut s, old).is_err());
    next.undo(&mut s, old).unwrap();
    assert_eq!(s.project().markers()[0].name, "New");
}

#[test]
fn reconnect_checks_unsaved_knob_changes() {
    let mut s = Rig::new("Anna");
    let (_, slot) = s.add_instrument("Organ");
    s.until("running", |s| s.plugin_parameters(slot).is_some());
    let mut d = Desk::new("Band");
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
    let mut next = Desk::new("Band");
    s.plugin().turn_other(100);
    assert!(next.undo(&mut s, id).is_err());
    s.until("manual change", |s| {
        s.history().last().unwrap().author.agent.is_none()
    });
    s.undo(moss_model::UndoScope::Everything).unwrap();
    let plugin = s.plugin();
    s.until("the manual change is gone", |_| plugin.other() == 0);
    next.undo(&mut s, id).unwrap();
}

fn blocked(d: &mut Desk, s: &mut Rig, early: u64, later: u64) {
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
        let err = d.read(&s, &Pointing::default(), query).unwrap_err();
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
        d.read(&s, &p, json!({"kind":"project"})).unwrap(),
    ] {
        assert_eq!(v["bpm"], 120.);
        assert_eq!(v["bpm_at_playhead"], 60.);
        assert_eq!(v["time_signatures"][1], expected);
    }
    assert_eq!(
        d.read(&s, &p, json!({"kind":"signatures"})).unwrap()["items"][1],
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
                    &s,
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
            &s,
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
        assert_eq!(v["name"].as_str().unwrap().chars().count(), 200);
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
    s.until("running", |s| s.plugin_parameters(slot).is_some());
    let mut d = Desk::new("Band");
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
    let mut next = Desk::new("Band");
    let history = next
        .read(&s, &Pointing::default(), json!({"kind":"history"}))
        .unwrap();
    assert_eq!(history["parameter_steps"][0]["step"], id);
    s.until("running again", |s| s.plugin_parameters(slot).is_some());
    next.undo(&mut s, id).unwrap();
}
