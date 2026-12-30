//! Agents that work in one song at the same time: what their numbers mean, what they
//! hear of each other, and what they can take back.

#[path = "../../project-session/tests/support.rs"]
mod support;

use std::collections::{BTreeMap, BTreeSet};

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request, Undo};
use moss_project_model::{Choice, Clip, UndoScope};
use moss_project_session::{Session, SharingStatus};
use serde_json::{Value, json};
use support::Rig;

fn send(d: &mut ActionRunner, r: &mut Rig, actions: Value) -> Result<Value, Problem> {
    let request = Request::parse(json!({"label":"Arrange","actions":actions}))?;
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

/// A region r1 with these notes, and two connections of one person.
fn notes(keys: &[&str]) -> (Rig, ActionRunner, ActionRunner) {
    let mut r = Rig::new("Anna");
    let mut a = ActionRunner::new("Band");
    let b = ActionRunner::with_shared("Band", a.shared());
    let notes: Vec<_> = (keys.iter().enumerate())
        .map(|(i, key)| json!([format!("1.{}", i + 1), "1/8", key, 80]))
        .collect();
    let actions = json!([
        {"do":"add_track","kind":"instrument","name":"Keys"},
        {"do":"add_region","track":"Keys","at":"1","length":"2 bars","notes":notes}
    ]);
    send(&mut a, &mut r, actions).unwrap();
    (r, a, b)
}

/// Until both have everything of each other.
fn agree(anna: &mut Rig, ben: &mut Rig) {
    for () in support::attempts() {
        anna.tick();
        ben.tick();
        if anna.sharing().unsent + ben.sharing().unsent == 0
            && anna.editor().document() == ben.editor().document()
        {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("they do not agree");
}

fn delete(number: usize) -> Value {
    json!({"do":"delete_notes","regions":"r1","choose":{"numbers":[number]}})
}

fn change(number: usize, pitch: &str) -> Value {
    json!({"do":"change_notes","regions":"r1","choose":{"numbers":[number]},"pitch":pitch})
}

fn keys(d: &mut ActionRunner, r: &mut Rig, region: &str) -> Vec<String> {
    let mut other = ActionRunner::with_shared("Reader", d.shared());
    let events = other.read_region(r, region, 0).unwrap()["events"].take();
    let events = events.as_array().unwrap().iter();
    events.map(|e| e[2].as_str().unwrap().to_owned()).collect()
}

#[test]
fn a_number_means_what_this_connection_was_told() {
    let (mut r, mut a, mut b) = notes(&["C3", "D3", "E3", "F3"]);
    b.read_region(&r, "r1", 0).unwrap();
    let step = send(&mut a, &mut r, json!([delete(1)])).unwrap()["step"].as_u64();
    a.read_region(&r, "r1", 0).unwrap();
    one(&mut b, &mut r, change(3, "G4"));
    assert_eq!(keys(&mut a, &mut r, "r1"), ["D3", "G4", "F3"]);
    // The same number is another note for the one who has read later.
    one(&mut a, &mut r, change(3, "A4"));
    assert_eq!(keys(&mut a, &mut r, "r1"), ["D3", "G4", "A4"]);
    let gone = ["Note 1 of r1 was deleted by Band, for Anna. Read r1 again."];
    refused(&mut b, &mut r, change(1, "C4"), &gone);
    // Back again, and it is still the same note.
    a.undo(&mut r, step.unwrap()).unwrap();
    one(&mut b, &mut r, change(1, "C4"));
    assert_eq!(keys(&mut a, &mut r, "r1"), ["C4", "D3", "G4", "A4"]);

    // Somebody who comes back has read nothing.
    one(&mut a, &mut r, delete(1));
    drop(a);
    let mut c = ActionRunner::with_shared("Band", b.shared());
    refused(&mut c, &mut r, change(1, "B3"), &["read the region again"]);
    c.read_region(&r, "r1", 0).unwrap();
    one(&mut c, &mut r, change(1, "B3"));
    assert_eq!(keys(&mut c, &mut r, "r1"), ["B3", "G4", "A4"]);
}

#[test]
fn numbers_stay_while_a_request_deletes_what_it_has_numbered() {
    for has_read in [false, true] {
        let (mut r, _, mut b) = notes(&["C3", "D3", "E3", "F3"]);
        if has_read {
            b.read_region(&r, "r1", 0).unwrap();
        }
        send(&mut b, &mut r, json!([delete(1), change(2, "G4")])).unwrap();
        assert_eq!(keys(&mut b, &mut r, "r1"), ["G4", "E3", "F3"]);
        // The next request still says the same with them.
        one(&mut b, &mut r, change(2, "A4"));
        refused(&mut b, &mut r, delete(1), &["Note 1 of r1 was deleted"]);
        assert_eq!(keys(&mut b, &mut r, "r1"), ["A4", "E3", "F3"]);
        // What it was never told is uncertain now, so it is not guessed.
        if !has_read {
            refused(&mut b, &mut r, delete(3), &["has changed", "Read r1 again"]);
        }
        b.read_region(&r, "r1", 0).unwrap();
        one(&mut b, &mut r, change(3, "C5"));
        assert_eq!(keys(&mut b, &mut r, "r1"), ["A4", "E3", "C5"]);
        let twice = json!([delete(2), change(2, "C2")]);
        let before = r.editor().document().clone();
        let error = send(&mut b, &mut r, twice).unwrap_err().text;
        assert!(
            error.contains("An earlier action of this request"),
            "{error}"
        );
        assert_eq!(r.editor().document(), &before);
        refused(&mut b, &mut r, change(9, "C2"), &["Choose from 1 to 3"]);
    }
}

#[test]
fn regions_that_share_notes_have_numbers_of_their_own() {
    let (mut r, mut a, mut b) = notes(&["C3", "D3", "E3", "F3"]);
    let copy = json!({"do":"copy_regions","regions":"r1","to":"5","alias":true});
    one(&mut a, &mut r, copy);
    one(
        &mut a,
        &mut r,
        json!({"do":"trim_region","region":"r2","from":"5.2"}),
    );
    assert_eq!(keys(&mut a, &mut r, "r2"), ["D3", "E3", "F3"]);
    for region in ["r1", "r2"] {
        b.read_region(&r, region, 0).unwrap();
    }
    one(&mut a, &mut r, delete(2));
    let change = |region: &str, number: usize, pitch: &str| json!({"do":"change_notes","regions":region,"choose":{"numbers":[number]},"pitch":pitch});
    one(&mut b, &mut r, change("r2", 2, "G4"));
    one(&mut b, &mut r, change("r1", 4, "A4"));
    assert_eq!(keys(&mut a, &mut r, "r1"), ["C3", "G4", "A4"]);
    refused(
        &mut b,
        &mut r,
        change("r2", 1, "C2"),
        &["Note 1 of r2 was deleted"],
    );

    // A region that gets its own copy of the notes keeps their numbers, at once and later.
    send(
        &mut b,
        &mut r,
        json!([{"do":"make_independent","regions":"r2"}, change("r2", 3, "B4")]),
    )
    .unwrap();
    one(&mut b, &mut r, change("r2", 2, "C5"));
    assert_eq!(keys(&mut a, &mut r, "r2"), ["C5", "B4"]);
    assert_eq!(keys(&mut a, &mut r, "r1"), ["C3", "G4", "A4"]);
    one(
        &mut a,
        &mut r,
        json!({"do":"copy_regions","regions":"r1","to":"9","alias":true}),
    );
    send(
        &mut b,
        &mut r,
        json!([{"do":"stretch_midi","regions":"r1","ratio":0.5}, change("r1", 4, "D5")]),
    )
    .unwrap();
    assert_eq!(keys(&mut a, &mut r, "r1"), ["C3", "G4", "D5"]);
    assert_eq!(keys(&mut a, &mut r, "r3"), ["C3", "G4", "A4"]);
}

#[test]
fn pages_add_up_until_the_list_has_moved_between_them() {
    let (mut r, mut a, mut b) = notes(&[]);
    let many: Vec<_> = (0..700)
        .map(|i| {
            json!([
                format!("{}.1.1.{}", i / 100 + 1, i % 100 * 2 + 1),
                "1/64",
                60,
                1 + i % 100
            ])
        })
        .collect();
    let long = json!({"do":"add_region","track":"Keys","at":"5","length":"8 bars","relative":true,"notes":many});
    let r2 = one(&mut a, &mut r, long)["region"].clone();
    let r2 = r2.as_str().unwrap();
    let louder = |number: usize| json!({"do":"change_notes","regions":r2,"choose":{"numbers":[number]},"velocity":127});
    let loud = |r: &Rig| -> Vec<usize> {
        let clip = r.project().clips().max_by_key(|c| c.start).unwrap();
        let notes = r.project().notes(clip.source);
        let loud = notes.iter().enumerate().filter(|(_, n)| n.velocity == 127);
        loud.map(|(i, _)| i + 1).collect()
    };
    let page = b.read_region(&r, r2, 0).unwrap();
    assert_eq!((&page["more"], &page["skip"]), (&json!(200), &json!(500)));
    b.read_region(&r, r2, 500).unwrap();
    let first = |n: usize| json!({"do":"delete_notes","regions":r2,"choose":{"numbers":[n]}});
    one(&mut a, &mut r, first(1));
    send(&mut b, &mut r, json!([louder(2), louder(650)])).unwrap();
    assert_eq!(loud(&r), [1, 649]);

    // Now 600 is told a second time, for the next note. The first page is worth nothing.
    b.read_region(&r, r2, 500).unwrap();
    one(&mut b, &mut r, louder(600));
    assert_eq!(loud(&r), [1, 600, 649]);
    refused(
        &mut b,
        &mut r,
        louder(3),
        &["r2 has changed", "Read r2 again"],
    );
    b.read_region(&r, r2, 0).unwrap();
    one(&mut b, &mut r, louder(3));
    assert_eq!(loud(&r), [1, 3, 600, 649]);
}

#[test]
fn numbers_in_the_answer_of_an_action_count() {
    let (mut r, mut a, mut b) = notes(&[]);
    let region = json!({"do":"add_region","track":"Keys","at":"5","length":"1 bar","notes":[
        ["5","1/8",60,80],["5.2","2 bars",64,80],["5.3","1/8",67,80]]});
    let made = one(&mut b, &mut r, region);
    assert_eq!(
        (&made["region"], &made["past_end"]),
        (&json!("r2"), &json!([2]))
    );
    let first = json!({"do":"delete_notes","regions":"r2","choose":{"numbers":[1]}});
    one(&mut a, &mut r, first);
    let short = |n: usize| json!({"do":"change_notes","regions":"r2","choose":{"numbers":[n]},"length":"1/4"});
    one(&mut b, &mut r, short(2));
    let clip = r.project().clips().max_by_key(|c| c.start).unwrap();
    let notes = r.project().notes(clip.source);
    assert_eq!(notes[0].length, moss_project_model::TICKS_PER_QUARTER);
    refused(&mut b, &mut r, short(3), &["Read r2 again"]);
}

/// Four hits, in as many recordings of the same pass.
fn recordings(count: usize) -> (Rig, ActionRunner, ActionRunner) {
    microphones(&vec![&[360, 30_500, 61_500, 98_600][..]; count])
}

/// Recordings of the same pass on tracks of their own, each with its hits.
fn microphones(hits: &[&[usize]]) -> (Rig, ActionRunner, ActionRunner) {
    let mut r = Rig::new("Anna");
    for (i, hits) in hits.iter().enumerate() {
        let mut samples = vec![0.0f32; 192_000];
        for at in *hits {
            for i in 0..1200 {
                samples[at + i] = (i as f32 * 0.3).sin() * (-(i as f32) / 200.).exp() * 0.8;
            }
        }
        let path = r.folder().join(format!("Hits {i}.wav"));
        moss_media_files::write_wav(
            &path,
            &samples,
            48000.,
            1,
            moss_project_session::Format::Float32,
        )
        .unwrap();
        r.import_audio(&path, None, 0).unwrap();
        // The regions get their ids in this order.
        r.until("the import", |s| s.project().clips().count() == i + 1);
    }
    r.until("the hits", |s| {
        let file = |c: &Clip| s.project().recording(c.source).unwrap().file;
        let p = s.project();
        p.clips().all(|c| s.analysis(file(c)).is_some())
    });
    let mut a = ActionRunner::new("Kit");
    a.look(&r, &Pointing::default());
    let b = ActionRunner::with_shared("Kit", a.shared());
    (r, a, b)
}

fn flex(d: &mut ActionRunner, r: &mut Rig, region: &str) -> Value {
    read(d, r, json!({"kind":"flex","region":region}))["hits"].take()
}

#[test]
fn a_new_marker_does_not_renumber_the_next_hit() {
    for count in [1, 2] {
        let (mut r, mut a, mut b) = recordings(count);
        if count == 2 {
            let kit = json!({"do":"add_group","name":"Kit","tracks":["t1","t2"],
                "settings":{"quantize_locked":true}});
            one(&mut a, &mut r, kit);
        }
        let last = format!("r{count}");
        let hits = flex(&mut a, &mut r, &last);
        // Nobody has told it any numbers, so they count from the beginning.
        let answer = send(
            &mut b,
            &mut r,
            json!([
                {"do":"flex_marker","region":"r1","frame":18000},
                {"do":"flex_marker","region":last,"hit":2}
            ]),
        )
        .unwrap();
        assert_eq!(answer["done"][1]["frame"], hits[1]["frame"], "{count}");
        // Neither does it for somebody who has read them, on each microphone.
        let answer = one(
            &mut a,
            &mut r,
            json!({"do":"flex_marker","region":last,"hit":3}),
        );
        assert_eq!(answer["frame"], hits[2]["frame"], "{count}");
        assert_eq!(answer["hit"], 3);
        assert_eq!(answer["held"], json!([2, 4]));
        let answer = one(
            &mut a,
            &mut r,
            json!({"do":"flex_marker","region":last,"hit":4}),
        );
        assert_eq!(answer["frame"], hits[3]["frame"], "{count}");
        let shared = a.shared();
        drop(a);
        let mut next = ActionRunner::with_shared("Kit", shared);
        let hit = json!({"do":"flex_marker","region":last,"hit":2});
        refused(&mut next, &mut r, hit, &["read the region again"]);
        flex(&mut next, &mut r, &last);
    }
}

#[test]
fn a_second_slice_says_that_the_first_one_was_there() {
    let (mut r, mut a, mut b) = recordings(1);
    let slice = json!({"do":"slice_at_hits","regions":"r1"});
    one(&mut a, &mut r, slice.clone());
    refused(&mut b, &mut r, slice, &["no further hits", "Read r1 again"]);
}

#[test]
fn takes_and_comps_keep_their_numbers() {
    let (mut r, mut a, mut b) = recordings(1);
    let pack = json!([
        {"do":"copy_regions","regions":"r1","to":"1","times":2,"every":"1 beat"},
        {"do":"pack_takes","regions":"all","as":"voice"},
        {"do":"comp","region":"voice","new":true},
        {"do":"comp","region":"voice","new":true}
    ]);
    let region = send(&mut a, &mut r, pack).unwrap()["done"][1]["region"].clone();
    read(&mut b, &mut r, json!({"kind":"takes","region":region}));
    let clip = r.project().clips().next().unwrap().clone();
    let folder = r.project().takes_of(&clip).unwrap().clone();
    let plays = |s: &Session| s.project().clip(clip.id).unwrap().chosen.unwrap().choice;
    let choose = |kind: &str, n: usize| json!({"do":"choose_take","region":region,kind:n});
    let remove = |kind: &str| json!({"do":"edit_take","region":region,kind:1,"delete":true});
    send(&mut a, &mut r, json!([remove("take"), remove("comp")])).unwrap();

    one(&mut b, &mut r, choose("take", 2));
    assert_eq!(plays(&r), Choice::Take(folder.takes[1].id));
    one(&mut b, &mut r, choose("comp", 2));
    assert_eq!(plays(&r), Choice::Comp(folder.comps[1].id));
    for kind in ["take", "comp"] {
        refused(
            &mut b,
            &mut r,
            choose(kind, 1),
            &["was deleted by Kit, for Anna"],
        );
    }
    let part = json!({"do":"comp","region":region,"parts":[["1.2","1.3",2]]});
    assert_eq!(one(&mut b, &mut r, part)["comp"], 2);
    let parts = r
        .project()
        .takes_of(&clip)
        .unwrap()
        .parts(plays(&r))
        .to_vec();
    assert!(parts.iter().any(|part| part.take == folder.takes[1].id));

    // Another take is recorded, which nobody has told it.
    let new = moss_project_model::NewTakes {
        file: moss_project_model::FileHash([9; 32]),
        frames: 96_000,
        bpm: r.project().bpm(),
        takes: vec![moss_project_model::NewTake {
            start: clip.start,
            end: clip.start + 4 * moss_project_model::TICKS_PER_QUARTER,
            frame: 0.0,
        }],
    };
    r.edit(|e| e.record_takes(clip.track, &new, "Voice"))
        .unwrap();
    assert_eq!(r.project().takes_of(&clip).unwrap().takes.len(), 3);
    one(&mut b, &mut r, choose("take", 3));
    assert_eq!(plays(&r), Choice::Take(folder.takes[2].id));
    refused(
        &mut b,
        &mut r,
        choose("take", 4),
        &["Read the takes of", "again"],
    );
    read(&mut b, &mut r, json!({"kind":"takes","region":region}));
    one(&mut b, &mut r, choose("take", 1));
    assert_eq!(plays(&r), Choice::Take(folder.takes[1].id));
    let shared = b.shared();
    drop(b);
    let mut next = ActionRunner::with_shared("Kit", shared);
    refused(
        &mut next,
        &mut r,
        choose("take", 2),
        &["read the region again"],
    );
    read(&mut next, &mut r, json!({"kind":"takes","region":region}));
    one(&mut next, &mut r, choose("take", 2));
}

fn melody() -> (Rig, ActionRunner, ActionRunner) {
    let mut r = Rig::new("Anna");
    let path = r.folder().join("Melody.wav");
    let samples: Vec<f32> = (0..144_000)
        .map(|i| {
            let t = f64::from(i) / 48_000.;
            let frequency = [220., 330., 262.][t as usize];
            let edge = t.fract();
            let level = ((edge - 0.08).min(0.92 - edge) * 80.).clamp(0., 1.);
            (0.4 * level * (t * frequency * std::f64::consts::TAU).sin()) as f32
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
    r.until("the import", |s| s.project().clips().len() == 1);
    let mut a = ActionRunner::new("Tune");
    a.look(&r, &Pointing::default());
    one(
        &mut a,
        &mut r,
        json!({"do":"set_strip","track":"t1","flex":"pitch"}),
    );
    let source = r.project().clips().next().unwrap().source;
    let file = r.project().recording(source).unwrap().file;
    r.pitches(file);
    r.until("the pitches", |s| s.pitches_for(source).is_some());
    let b = ActionRunner::with_shared("Tune", a.shared());
    (r, a, b)
}

#[test]
fn a_split_does_not_renumber_the_pitches_of_another_reader() {
    let (mut r, mut a, mut b) = melody();
    let all = json!({"kind":"pitches","region":"r1"});
    assert_eq!(
        read(&mut b, &mut r, all.clone())["items"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    let split =
        |n: usize, at: &str| json!({"do":"split_pitch_note","region":"r1","number":n,"at":at});
    // Both by the list as it was before the request.
    let halves = send(&mut a, &mut r, json!([split(1, "1.2"), split(2, "1.4")])).unwrap();
    assert_eq!(halves["done"][0]["notes"], json!([1, 2]));
    let quiet = |n: usize| json!({"do":"set_pitch","region":"r1","numbers":[n],"gain_db":-3});
    one(&mut b, &mut r, quiet(3));
    let mut gains = || -> Vec<f64> {
        let mut c = ActionRunner::with_shared("Reader", b.shared());
        let rows = read(&mut c, &mut r, all.clone())["items"].take();
        let gain = |row: &Value| row["gain_db"].as_f64().unwrap();
        rows.as_array().unwrap().iter().map(gain).collect()
    };
    assert_eq!(gains(), [0., 0., 0., 0., -3.]);
    let join = json!({"do":"join_pitch_notes","region":"r1","numbers":[1,2]});
    // In between there is a half now, of which it does not know.
    refused(&mut b, &mut r, join.clone(), &["consecutive"]);
    read(&mut b, &mut r, all.clone());
    assert_eq!(one(&mut b, &mut r, join)["number"], 1);
}

/// What a connection hears with its next answer, as who and what, and how much more.
fn news(d: &mut ActionRunner, r: &mut Rig) -> (Vec<(String, String)>, u64) {
    let Some(others) = d.others(r) else {
        return Default::default();
    };
    let text = |v: &Value| v.as_str().unwrap().to_owned();
    let rows = others["rows"].as_array().unwrap().iter();
    let rows = rows.map(|row| (text(&row[0]), text(&row[1]))).collect();
    (rows, others["more"].as_u64().unwrap())
}

fn labelled(d: &mut ActionRunner, r: &mut Rig, label: &str, action: Value) -> Value {
    let request = Request::parse(json!({"label":label,"actions":[action]})).unwrap();
    match d.perform(r, &Pointing::default(), &request).unwrap() {
        Outcome::Done(answer) => answer,
        Outcome::NotYet(why) => panic!("{why}"),
    }
}

#[test]
fn nothing_is_lost_or_told_twice() {
    let (mut r, a, b) = notes(&["C3", "D3"]);
    let mut desks = [a, b];
    let mut waiting = [None, None];
    let mut state = 7u32;
    for i in 0..400 {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let [who, what] = [(state >> 16) % 2, (state >> 18) % 5].map(|n| n as usize);
        let label = format!("Edit {i}");
        let action = json!({"do":"set_strip","track":"Keys","pan":i % 60 + 1});
        let mut add = |desk: Option<usize>, by: &str, label: &str| {
            for (i, list) in waiting.iter_mut().enumerate() {
                if let Some(list) = list
                    && desk != Some(i)
                {
                    let list: &mut Vec<_> = list;
                    list.push((by.to_owned(), label.to_owned()));
                }
            }
        };
        match what {
            0 | 1 => {
                labelled(&mut desks[who], &mut r, &label, action);
                add(Some(who), "Band, for Anna", &label);
            }
            2 => {
                let step = labelled(&mut desks[who], &mut r, &label, action)["step"].as_u64();
                desks[who].undo(&mut r, step.unwrap()).unwrap();
                add(Some(who), "Band, for Anna", &label);
                add(Some(who), "Band, for Anna", &format!("Undo {label}"));
            }
            3 => {
                let track = r.project().strips_in_order()[0].id;
                r.edit(|e| e.group(&label, |e| e.rename_track(track, &label)))
                    .unwrap();
                r.edit(|e| e.rename_track(track, "Keys")).unwrap();
                add(None, "Anna", &label);
                add(None, "Anna", &r.history().last().unwrap().label);
            }
            _ => {
                let heard = news(&mut desks[who], &mut r);
                let expected = waiting[who].replace(Vec::new()).unwrap_or_default();
                let more = expected.len().saturating_sub(5);
                assert_eq!(heard, (expected[more..].to_vec(), more as u64), "{i}");
                assert!(desks[who].others(&mut r).is_none());
            }
        }
    }
}

#[test]
fn news_names_things_as_look_does() {
    let (mut r, mut a, mut b) = notes(&["C3", "D3"]);
    assert!(a.others(&mut r).is_none() && b.others(&mut r).is_none());
    let clip = r.project().clips().next().unwrap().id;
    let source = r.project().clip(clip).unwrap().source;
    let ids: Vec<_> = r.project().notes(source).iter().map(|n| n.id).collect();
    r.edit(|e| e.move_notes(source, &ids, 0, 1)).unwrap();
    let look = b.look(&r, &Pointing::default());
    let (track, region) = (
        &look["tracks"][0]["id"],
        &look["tracks"][0]["regions"][0]["id"],
    );
    let others = b.others(&mut r).unwrap();
    let touched = others["rows"][0][2].as_array().unwrap();
    assert!(touched.contains(region), "{others} {region}");
    assert!(touched.iter().all(|id| [track, region].contains(&id)));

    // Its undo in the window is news as well, and what is gone has still its name.
    r.edit(|e| e.delete_clips(&[clip])).unwrap();
    r.undo(UndoScope::Everything).unwrap();
    r.undo(UndoScope::Everything).unwrap();
    let others = b.others(&mut r).unwrap();
    let labels: Vec<_> = (others["rows"].as_array().unwrap().iter())
        .map(|row| row[1].as_str().unwrap().starts_with("Undo"))
        .collect();
    assert_eq!(labels, [false, true, true]);
    assert_eq!(others["rows"][0][2], json!([region]));
    // A long list of things is cut.
    let names: Vec<_> = (0..10).map(|i| format!("T{i}")).collect();
    for name in &names {
        one(
            &mut a,
            &mut r,
            json!({"do":"add_track","kind":"audio","name":name}),
        );
    }
    b.others(&mut r);
    let pan = |name| json!({"do":"set_strip","track":name,"pan":5});
    send(&mut a, &mut r, names.iter().map(pan).collect()).unwrap();
    let others = b.others(&mut r).unwrap();
    let row = others["rows"][0].as_array().unwrap();
    assert_eq!(
        (row[2].as_array().unwrap().len(), &row[3]),
        (8, &json!("and 2 more"))
    );
    assert!(a.others(&mut r).is_some(), "what was done in the window");
    assert!(a.others(&mut r).is_none());
}

#[test]
fn a_finished_job_is_news_only_for_the_others() {
    let (mut r, mut a, mut b) = notes(&["C3"]);
    let path = r.folder().join("Tone.wav");
    let samples: Vec<f32> = (0..48_000).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
    moss_media_files::write_wav(
        &path,
        &samples,
        48000.,
        1,
        moss_project_session::Format::Float32,
    )
    .unwrap();
    assert!(a.others(&mut r).is_none() && b.others(&mut r).is_none());
    let import = json!({"do":"import_audio","path":path,"at":"1"});
    let job = labelled(&mut a, &mut r, "Import", import)["job"]
        .as_u64()
        .unwrap();
    let mut heard = news(&mut a, &mut r).0;
    for () in support::attempts() {
        r.tick();
        let state = a.job(&mut r, job).unwrap();
        heard.extend(news(&mut a, &mut r).0);
        if state["finished"] == true {
            assert!(state["result"]["step"].is_u64(), "{state}");
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(r.project().clips().count(), 2);
    assert_eq!(heard, []);
    let (rows, more) = news(&mut b, &mut r);
    assert!(!rows.is_empty() && more == 0);
    assert!(
        rows.iter().all(|(who, _)| who == "Band, for Anna"),
        "{rows:?}"
    );
}

#[test]
fn a_step_of_somebody_else_has_their_name() {
    for name in ["Ben", "Anna"] {
        let (mut anna, mut a, _) = notes(&["C3", "D3"]);
        let mut ben = Rig::without_project(name);
        anna.share().unwrap();
        anna.until("the invitation", |anna| {
            anna.sharing().status == SharingStatus::Connected && anna.sharing().unsent == 0
        });
        ben.join(&anna.sharing().invite.clone().unwrap());
        agree(&mut anna, &mut ben);
        assert!(a.others(&mut anna).is_none());
        let mut b = ActionRunner::new("Horns");
        let pan = json!({"do":"set_strip","track":"Keys","pan":20});
        let step = labelled(&mut b, &mut ben, "Aside", pan)["step"]
            .as_u64()
            .unwrap();
        agree(&mut anna, &mut ben);

        let (rows, _) = news(&mut a, &mut anna);
        let page = read(&mut a, &mut anna, json!({"kind":"history","limit":1}));
        let row = &page["items"][0];
        let theirs = row["step"].as_str().unwrap();
        let who = theirs.strip_suffix(&format!(" {step}")).unwrap();
        match name {
            "Ben" => assert_eq!(who, "Ben"),
            _ => assert!(["Anna (1)", "Anna (2)"].contains(&who), "{who}"),
        }
        assert_eq!(rows, [(format!("Horns, for {who}"), "Aside".to_owned())]);
        assert_eq!(
            (&row["undoable"], &row["person"]),
            (&json!(false), &json!(who))
        );
        let details = read(&mut a, &mut anna, json!({"kind":"history","step":theirs}));
        assert_eq!(details["tracks"][0]["fields"], json!(["pan"]));

        let before = anna.editor().document().clone();
        for partly in [false, true] {
            let undo = Undo::parse(json!({"step":theirs,"partly":partly})).unwrap();
            let error = a.undo(&mut anna, undo).unwrap_err().text;
            assert!(error.contains(&format!("belongs to {who}")), "{error}");
        }
        let unknown = Undo::parse(json!({"step":"Carl 7"})).unwrap();
        assert!(
            a.undo(&mut anna, unknown)
                .unwrap_err()
                .text
                .contains("one of your own")
        );
        assert_eq!(anna.editor().document(), &before);
        // A number of one's own is also right as a text.
        let own = json!({"do":"set_strip","track":"Keys","volume_db":-3});
        let own = labelled(&mut a, &mut anna, "Softer", own)["step"]
            .as_u64()
            .unwrap();
        let undo = Undo::parse(json!({"step":own.to_string()})).unwrap();
        assert_eq!(a.undo(&mut anna, undo).unwrap()["undone"], own);
    }
}

#[test]
fn a_blocked_undo_can_keep_what_somebody_goes_on_with() {
    let (mut r, mut a, mut b) = notes(&["C3", "D3"]);
    let copy = json!({"do":"copy_regions","regions":"r1","to":"5","times":3});
    one(&mut a, &mut r, copy);
    let up = json!({"do":"transpose","regions":"all","semitones":12});
    let step = labelled(&mut a, &mut r, "Up", up)["step"].as_u64().unwrap();
    let third = json!({"do":"change_notes","regions":"r3","choose":{"numbers":[1]},"pitch":"G4"});
    labelled(&mut b, &mut r, "Third", third);

    let history = |a: &mut ActionRunner, r: &mut Rig| {
        let page = read(a, r, json!({"kind":"history"}))["items"].take();
        let rows = page.as_array().unwrap().iter();
        rows.map(|row| {
            (
                row["label"].as_str().unwrap().to_owned(),
                row["undoable"].clone(),
            )
        })
        .collect::<BTreeMap<_, _>>()
    };
    let rows = history(&mut a, &mut r);
    // That of the other connection is blocked too, as long as that one is open.
    assert_eq!(
        (&rows["Up"], &rows["Third"]),
        (&json!(false), &json!(false))
    );
    let before = r.editor().document().clone();
    let error = a.undo(&mut r, step).unwrap_err().text;
    assert!(error.contains("Use partly:true for the rest"), "{error}");
    assert_eq!(r.editor().document(), &before);

    let undo = Undo::parse(json!({"step":step,"partly":true})).unwrap();
    let answer = a.undo(&mut r, undo).unwrap();
    assert_eq!(
        (&answer["undone"], &answer["label"]),
        (&json!(step), &json!("Up"))
    );
    let [left] = &answer["left_out"].as_array().unwrap()[..] else {
        panic!("{answer}")
    };
    assert_eq!(left["ids"], json!(["r3"]));
    assert!(
        left["reason"].as_str().unwrap().contains("Band, for Anna"),
        "{left}"
    );
    for (region, expected) in [
        ("r1", ["C3", "D3"]),
        ("r2", ["C3", "D3"]),
        ("r3", ["D4", "G4"]),
    ] {
        let mut keys = keys(&mut a, &mut r, region);
        keys.sort();
        assert_eq!(keys, expected, "{region}");
    }
    // If there is nothing that could be undone, it does not say so.
    let one_note =
        json!({"do":"change_notes","regions":"r2","choose":{"numbers":[1]},"velocity":9});
    let step = labelled(&mut a, &mut r, "Soft", one_note)["step"]
        .as_u64()
        .unwrap();
    let loud = json!({"do":"change_notes","regions":"r2","velocity":99});
    labelled(&mut b, &mut r, "Loud", loud);
    let error = a.undo(&mut r, step).unwrap_err().text;
    assert!(!error.contains("partly"), "{error}");
    let undo = Undo::parse(json!({"step":step,"partly":true})).unwrap();
    assert!(a.undo(&mut r, undo).is_err());
}

#[test]
fn history_comes_in_short_pages() {
    let (mut r, mut a, _) = notes(&["C3"]);
    for i in 0..30 {
        let pan = json!({"do":"set_strip","track":"Keys","pan":i + 1});
        labelled(&mut a, &mut r, &format!("Pan {i}"), pan);
    }
    let labels = |page: &Value| -> Vec<String> {
        let rows = page["items"].as_array().unwrap().iter();
        rows.map(|row| row["label"].as_str().unwrap().to_owned())
            .collect()
    };
    let before = r.editor().document().clone();
    let count = r.history().len();
    let first = read(&mut a, &mut r, json!({"kind":"history"}));
    assert_eq!(
        (labels(&first).len(), &first["skip"], &first["more"]),
        (20, &json!(20), &json!(count - 20))
    );
    assert_eq!(first["items"][0]["undoable"], true);
    let next = read(
        &mut a,
        &mut r,
        json!({"kind":"history","skip":20,"limit":3}),
    );
    assert_eq!(labels(&next), ["Pan 9", "Pan 8", "Pan 7"]);
    assert_eq!(
        (&next["skip"], &next["more"]),
        (&json!(23), &json!(count - 23))
    );
    for wrong in [
        json!({"kind":"history","limit":0}),
        json!({"kind":"history","limit":101}),
        json!({"kind":"markers","limit":3}),
    ] {
        assert!(a.read(&mut r, &Pointing::default(), wrong).is_err());
    }
    assert_eq!(r.editor().document(), &before);
}

/// The notes are known by their place, which never changes. Whatever two connections do,
/// a number reaches the note that the connection was told last under it, or nothing.
#[test]
fn random_numbers_are_never_guessed() {
    let mut next = 1u64;
    let mut below = |n: usize| {
        // SplitMix64.
        next = next.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = next;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    };
    let (mut hit, mut refused) = (0, 0);
    for _ in 0..12 {
        let (mut r, a, b) = notes(&["C3", "D3", "E3", "F3"]);
        let mut desks = [a, b];
        let mut told = [BTreeMap::new(), BTreeMap::new()];
        // One of its pages did not go with the others.
        let mut is_torn = [false; 2];
        // The first one has made the region, and was not told any numbers by that.
        for round in 0..60 {
            let who = below(2);
            let desk = &mut desks[who];
            let places = |r: &Rig| -> Vec<(i64, u8)> {
                let clip = r.project().clips().next().unwrap();
                let notes = r.project().notes(clip.source);
                notes.iter().map(|n| (n.start, n.velocity)).collect()
            };
            let before = places(&r);
            let has_moved = told[who].iter().any(|(n, start): (&usize, &i64)| {
                before.get(n - 1).is_none_or(|note| note.0 != *start)
            });
            match below(6) {
                0 => {
                    let skip = below(3);
                    desk.read_region(&r, "r1", skip).unwrap();
                    let rows = before
                        .iter()
                        .enumerate()
                        .skip(skip)
                        .map(|(i, n)| (i + 1, n.0));
                    is_torn[who] |= has_moved;
                    if skip == 0 {
                        told[who].clear();
                        is_torn[who] = false;
                    }
                    told[who].extend(rows);
                }
                1 => {
                    // Anywhere, so that all that follow move.
                    let at = format!("1.{}.{}.{}", below(4) + 1, below(4) + 1, round + 2);
                    let add = json!({"do":"add_notes","region":"r1","notes":[[at,"1/64",60,80]]});
                    one(desk, &mut r, add);
                }
                what => {
                    let n = below(before.len() + 2) + 1;
                    let action = match what {
                        2 if before.len() > 2 => delete(n),
                        _ => json!({"do":"change_notes","regions":"r1",
                            "choose":{"numbers":[n]},"velocity":before[0].1 % 100 + 10}),
                    };
                    let answer = send(desk, &mut r, json!([action]));
                    let after = places(&r);
                    let touched: Vec<_> = (before.iter())
                        .filter(|note| !after.contains(note))
                        .map(|note| note.0)
                        .collect();
                    let meant = told[who].get(&n).copied();
                    if answer.is_err() {
                        assert!(touched.is_empty());
                        // Only if it is gone, or if something has moved since.
                        let there = |start| before.iter().any(|note| note.0 == start);
                        assert!(
                            meant.is_some_and(|start| !there(start))
                                || n > before.len()
                                || has_moved
                                || is_torn[who],
                            "note {n} was there: {answer:?}"
                        );
                        refused += 1;
                        continue;
                    }
                    let meant = meant.unwrap_or_else(|| before[n - 1].0);
                    assert!(touched.iter().all(|start| *start == meant), "round {round}");
                    told[who].insert(n, meant);
                    hit += 1;
                }
            }
        }
    }
    assert!(hit > 100 && refused > 50, "{hit} {refused}");
}

#[test]
fn harmony_and_undo_can_be_checked_after_another_edit() {
    let (mut r, mut a, mut b) = notes(&["E3", "F3", "F#3", "B3"]);
    let before = read(&mut a, &mut r, json!({"kind":"region","region":"r1"}))["events"].take();
    let answer=send(&mut a,&mut r,json!([{"do":"transpose","regions":"r1","steps":2,"scale":"C major","choose":{"except":[4]}}])).unwrap();
    assert_eq!(answer["done"][0]["notes_moved"], 3);
    assert_eq!(
        answer["done"][0]["outside_scale"],
        json!([{"region":"r1","number":3,"pitch":"F#3"}])
    );
    assert_eq!(keys(&mut b, &mut r, "r1"), ["G3", "A3", "A#3", "B3"]);
    let after = read(&mut a, &mut r, json!({"kind":"region","region":"r1"}))["events"].take();
    let undo = a.undo(&mut r, answer["step"].as_u64().unwrap()).unwrap();
    one(&mut b, &mut r, delete(2));
    for (step, old, new) in [
        (&answer["step"], &before, &after),
        (&undo["step"], &after, &before),
    ] {
        let page = read(
            &mut b,
            &mut r,
            json!({"kind":"history","step":step,"region":"r1"}),
        );
        assert_eq!(&page["before"], old);
        assert_eq!(&page["after"], new);
    }
    refused(
        &mut a,
        &mut r,
        json!({"do":"transpose","regions":"r1","steps":1,"semitones":2,"scale":"C major"}),
        &["semitones", "steps"],
    );
    one(
        &mut a,
        &mut r,
        json!({"do":"transpose","regions":"r1","steps":-2,"scale":"A minor"}),
    );
    assert_eq!(keys(&mut a, &mut r, "r1"), ["C3", "D#3", "G3"]);
}

#[test]
fn a_take_keeps_its_own_numbers_and_pitch_while_a_comp_plays() {
    let (mut r, mut a, mut b) = melody();
    let packed = send(
        &mut a,
        &mut r,
        json!([
            {"do":"copy_regions","regions":"r1","to":"1"},
            {"do":"pack_takes","regions":"all","as":"vocal"},
            {"do":"choose_take","region":"vocal","take":1},
            {"do":"comp","region":"vocal","parts":[["1.3","2",2]]}
        ]),
    )
    .unwrap();
    let region = &packed["done"][1]["region"];
    let comp = json!({"kind":"pitches","region":region});
    let take = |k| json!({"kind":"pitches","region":region,"take":k});
    let original = read(&mut b, &mut r, comp.clone());
    assert_eq!(
        original["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["take"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [1, 2, 1]
    );
    let first = read(&mut a, &mut r, take(1));
    let second = read(&mut a, &mut r, take(2));
    let change=send(&mut b,&mut r,json!([
        {"do":"set_pitch","region":region,"take":2,"numbers":[2],"vibrato":72,"shift_cents":13},
        {"do":"transpose","regions":region,"take":2,"steps":2,"scale":"C major","choose":{"numbers":[2]}}
    ])).unwrap();
    let heard = read(&mut a, &mut r, comp.clone());
    assert_eq!(heard["items"][1]["vibrato"], 72);
    assert_eq!(heard["items"][1]["shift_cents"], 313);
    assert_eq!(read(&mut a, &mut r, take(1)), first);
    b.undo(&mut r, change["step"].as_u64().unwrap()).unwrap();
    assert_eq!(read(&mut a, &mut r, take(2)), second);
    assert_eq!(read(&mut a, &mut r, comp.clone()), original);
    let edit = send(
        &mut b,
        &mut r,
        json!([
            {"do":"correct_pitch","region":region,"take":1,"scale":"A minor"},
            {"do":"split_pitch_note","region":region,"take":1,"number":1,"at":"1.2"},
            {"do":"move_pitch_notes","region":region,"take":2,"numbers":[2],"by":"10 ticks"},
            {"do":"notes_from_audio","region":region,"take":2,"numbers":[1]}
        ]),
    )
    .unwrap();
    assert_eq!(
        read(&mut a, &mut r, take(1))["items"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert_ne!(
        read(&mut a, &mut r, comp)["items"][2]["at"],
        original["items"][1]["at"]
    );
    b.undo(&mut r, edit["step"].as_u64().unwrap()).unwrap();
    refused(
        &mut a,
        &mut r,
        json!({"do":"set_pitch","region":region,"take":9,"numbers":[1],"gain_db":-4}),
        &["Take 9"],
    );
    send(
        &mut a,
        &mut r,
        json!([
            {"do":"choose_take","region":region,"take":2},
            {"do":"set_pitch","region":region,"numbers":[3],"gain_db":-4}
        ]),
    )
    .unwrap();
    assert_eq!(read(&mut b, &mut r, take(2))["items"][2]["gain_db"], -4.);
}

#[test]
fn timing_filters_hold_unselected_attacks() {
    for mut edit in [
        json!({"do":"quantize","grid":"1/8","strength":80}),
        json!({"do":"swing","grid":"1/8","amount":60}),
        json!({"do":"humanize","timing_ms":20,"seed":7}),
        json!({"do":"align","to":"r2","within":"1 beat"}),
        json!({"do":"apply_groove","from":"r2","grid":"1/8"}),
    ] {
        let (mut r, mut a, mut b) = recordings(1);
        send(&mut a,&mut r,json!([
            {"do":"add_track","kind":"instrument","name":"Keys"},
            {"do":"add_region","track":"Keys","at":"1","length":"2 bars","notes":[["1.2.3.40","1/8",60,80]]}
        ])).unwrap();
        let before = flex(&mut b, &mut r, "r1");
        edit["regions"] = json!("r1");
        edit["choose"] =
            json!({"numbers":[1,2,3],"from":before[1]["at"],"to":before[3]["at"],"except":[3]});
        let answer = send(&mut b, &mut r, json!([edit])).unwrap();
        if edit["do"] == "align" {
            assert_eq!(answer["done"][0]["of"], 1);
        }
        let after = flex(&mut a, &mut r, "r1");
        assert_ne!(before[1]["at"], after[1]["at"], "{edit} {answer}");
        for i in [0, 2, 3] {
            assert_eq!(before[i], after[i], "{edit}");
        }
        b.undo(&mut r, answer["step"].as_u64().unwrap()).unwrap();
        assert_eq!(flex(&mut b, &mut r, "r1"), before);
    }
}

#[test]
fn the_millisecond_threshold_precedes_strength_for_audio_and_midi() {
    let (mut r, mut a, mut b) = recordings(1);
    let hits = flex(&mut b, &mut r, "r1");
    send(&mut a,&mut r,json!([
        {"do":"add_track","kind":"instrument","name":"Keys"},
        {"do":"add_region","track":"Keys","at":"1","length":"2 bars","notes":[["1.1.1.11","1/8",60,80],["1.2.1.33","1/8",62,80],["1.3.1.33","1/8",64,80]]}
    ])).unwrap();
    let q = json!({"do":"quantize","grid":"1/4","regions":"all","min_ms":15,"strength":50});
    let report = one(&mut b, &mut r, q);
    let after = flex(&mut a, &mut r, "r1");
    assert_eq!(after[0], hits[0]);
    assert_ne!(after[1]["at"], hits[1]["at"]);
    assert_eq!(report["notes_moved"], 2);
    let notes = read(&mut a, &mut r, json!({"kind":"region","region":"r2"}));
    assert_eq!(notes["events"][0][0], "1.1.1.11");
    assert_eq!(notes["events"][1][0], "1.2.1.17");
    refused(
        &mut b,
        &mut r,
        json!({"do":"quantize","grid":"1/4","regions":"all","min_ms":-1}),
        &["min_ms"],
    );
}

#[test]
fn a_partners_take_can_be_tuned_but_only_they_can_delete_it() {
    use moss_project_model::{FlexMode, NewTake, NewTakes, TICKS_PER_QUARTER as BEAT, TrackKind};
    let (mut anna, mut a, _) = melody();
    // Both computers have this recording. Ben's two passes occupy different
    // frames of the file, so reusing the first pass's numbers would fail.
    let source = anna.project().clips().next().unwrap().source;
    let file = anna.project().recording(source).unwrap().file;
    let mut ben = Rig::new("Ben");
    ben.edit(|e| {
        let track = e.add_track(TrackKind::Audio, "Ben's voice", None)?;
        e.record_takes(
            track,
            &NewTakes {
                file,
                frames: 144000,
                bpm: Default::default(),
                takes: vec![
                    NewTake {
                        start: 0,
                        end: 2 * BEAT,
                        frame: 0.,
                    },
                    NewTake {
                        start: 0,
                        end: 2 * BEAT,
                        frame: 48000.,
                    },
                ],
            },
            "Verse",
        )?;
        e.set_track_flex(track, Some(FlexMode::Pitch))
    })
    .unwrap();
    let mut b = ActionRunner::new("Tune");
    b.look(&ben, &Pointing::default());
    let step=send(&mut b,&mut ben,json!([
        {"do":"choose_take","region":"r1","take":1},
        {"do":"add_track","kind":"instrument","name":"Ben's keys"},
        {"do":"add_region","track":"Ben's keys","at":"1","length":"1 bar","notes":[["1","1 beat",60,83]]}
    ])).unwrap()["step"].as_u64().unwrap();
    let changes = ben.edit(|e| Ok(e.take_outgoing())).unwrap();
    anna.edit(|e| e.receive((1..).zip(changes))).unwrap();
    a.look(&anna, &Pointing::default());
    let mut id = |track: &str| {
        read(
            &mut a,
            &mut anna,
            json!({"kind":"details","regions":{"track":track}}),
        )["items"][0]["id"]
            .take()
    };
    let voice = id("Ben's voice");
    let keys = id("Ben's keys");
    let history = read(
        &mut a,
        &mut anna,
        json!({"kind":"history","step":format!("Ben {step}"),"region":keys}),
    );
    assert_eq!(history["after"], json!([["1", "1 beat", "C3", 83]]));
    let query = json!({"kind":"pitches","region":voice});
    let before = read(&mut a, &mut anna, query.clone());
    let edit = send(
        &mut a,
        &mut anna,
        json!([
            {"do":"choose_take","region":voice,"take":2},
            {"do":"set_pitch","region":voice,"numbers":[1],"gain_db":-2}
        ]),
    )
    .unwrap();
    let after = read(&mut a, &mut anna, query.clone());
    assert_eq!(after["items"][0]["gain_db"], -2.);
    assert_ne!(after["items"][0]["pitch"], before["items"][0]["pitch"]);
    a.undo(&mut anna, edit["step"].as_u64().unwrap()).unwrap();
    assert_eq!(read(&mut a, &mut anna, query), before);
    refused(
        &mut a,
        &mut anna,
        json!({"do":"edit_take","region":voice,"take":2,"delete":true}),
        &["Ben"],
    );
}

#[test]
fn hits_that_nobody_has_chosen_stay_for_all_microphones() {
    let kick = [360, 49_000, 97_100, 145_200];
    let snare = [360, 25_000, 49_200, 73_300, 97_000, 121_100, 145_100];
    let (mut r, mut a, mut b) = microphones(&[&kick, &snare]);
    let view = a.look(&r, &Pointing::default());
    let tracks = view["tracks"].as_array().unwrap().iter();
    let tracks = tracks.filter(|t| t["kind"] == "audio").map(|t| &t["id"]);
    let tracks: Vec<_> = tracks.collect();
    one(
        &mut a,
        &mut r,
        json!({"do":"add_group","name":"Kit","tracks":tracks,"settings":{"quantize_locked":true}}),
    );
    // Where the hits of the snare go. Those of the kick at 49000, 97100 and 145200 go to
    // the beats before them.
    for (q, moved) in [
        (json!({"regions":"r1","choose":{"numbers":[2]}}), vec![2]),
        (json!({"regions":"r1","min_ms":21}), vec![4, 6]),
        (
            json!({"regions":"r2","choose":{"except":[1,2,4]}}),
            vec![2, 4, 5, 6],
        ),
        // A hit that only the second one has is chosen there.
        (
            json!({"regions":["r1","r2"],"choose":{"from":"1.2","to":"1.3"}}),
            vec![1],
        ),
    ] {
        let mut action = json!({"do":"quantize","grid":"1/4"});
        action
            .as_object_mut()
            .unwrap()
            .extend(q.as_object().unwrap().clone());
        let answer = send(&mut b, &mut r, json!([action])).unwrap();
        let p = r.project();
        let maps: Vec<_> = p.clips().map(|c| p.flex(c.source)).collect();
        assert_eq!(maps[0], maps[1]);
        for (i, &frame) in snare.iter().enumerate() {
            let way = maps[1].heard_at(frame as f64) - frame as f64;
            let goes = moved.contains(&i);
            // What is nearer than 20 ms to a hit of the first one is the same hit.
            assert!(
                if goes { way < -900. } else { way.abs() < 5. },
                "{q}: {frame} by {way}"
            );
        }
        b.undo(&mut r, answer["step"].as_u64().unwrap()).unwrap();
    }
}

#[test]
fn a_hit_at_the_very_end_of_a_region_does_not_stop_the_others() {
    let hits = [360, 25_000, 49_000, 73_100, 97_100];
    let (mut r, mut a, _) = microphones(&[&hits]);
    for behind in [10, 30, 47, 60] {
        let c = r.project().clips().next().unwrap().clone();
        let rec = r.project().recording(c.source).unwrap().clone();
        let end = c.tick_of_frame(&rec, 73_101. + f64::from(behind));
        r.edit(|e| e.trim_right(&[(c.id, end.round() as i64)]))
            .unwrap();
        let q = json!({"do":"quantize","regions":"r1","grid":"1/4","choose":{"numbers":[3]}});
        let answer = send(&mut a, &mut r, json!([q])).unwrap();
        let p = r.project();
        let map = p.flex(p.clips().next().unwrap().source);
        assert!((map.heard_at(49_001.) - 48_000.).abs() < 1.);
        for held in [361., 25_001., 73_101.] {
            assert!((map.heard_at(held) - held).abs() < 0.5, "{behind}: {held}");
        }
        a.undo(&mut r, answer["step"].as_u64().unwrap()).unwrap();
    }
}

#[test]
fn a_hit_number_means_the_attack_while_flex_is_off() {
    let (mut r, mut a, mut b) = recordings(1);
    send(
        &mut a,
        &mut r,
        json!([
            {"do":"flex_marker","region":"r1","hit":2,"by":"30 ms"},
            // Not quite on the attack at 61501.
            {"do":"flex_marker","region":"r1","frame":61800,"by":"30 ms"},
            {"do":"set_strip","track":"t1","flex":"off"}
        ]),
    )
    .unwrap();
    assert_eq!(flex(&mut b, &mut r, "r1")[2]["frame"], 61_800);
    let q = json!({"do":"quantize","regions":"r1","grid":"1/4","choose":{"numbers":[3]}});
    assert_eq!(one(&mut b, &mut r, q)["hits_moved"], 1);
    let p = r.project();
    let map = p.flex(p.clips().next().unwrap().source);
    assert!((map.heard_at(61_501.) - 72_000.).abs() < 1.);
    assert!((map.heard_at(30_501.) - 30_501.).abs() < 0.5);
}

#[test]
fn scale_steps_tell_which_voices_meet() {
    let (mut r, mut a, mut b) = notes(&["C3"]);
    let made = send(
        &mut a,
        &mut r,
        json!([
            {"do":"add_region","track":"Keys","at":"3","length":"1 bar","as":"chords","notes":[
                ["3","1 beat",["D#3","E3","B3"],80],["3.2","1 beat",["E3","G3"],80]]}
        ]),
    )
    .unwrap();
    let id = made["done"][0]["region"].as_str().unwrap().to_owned();
    let up = json!({"do":"transpose","regions":id,"steps":1,"scale":"C major"});
    let answer = one(&mut b, &mut r, up);
    assert_eq!(
        answer["unisons"],
        json!([{"region":id,"numbers":[1,2],"pitch":"F3"}])
    );
    assert_eq!(answer["outside_scale"][0]["pitch"], "D#3");
    assert_eq!(keys(&mut b, &mut r, &id), ["F3", "F3", "C4", "F3", "A3"]);
    // They were together before, and nothing else meets.
    let up = json!({"do":"transpose","regions":id,"steps":2,"scale":"C major"});
    assert!(one(&mut b, &mut r, up)["unisons"].is_null());
    refused(
        &mut b,
        &mut r,
        json!({"do":"transpose","regions":id,"steps":2,"scale":"C major","take":1}),
        &["take", "MIDI"],
    );
    refused(
        &mut b,
        &mut r,
        json!({"do":"transpose","regions":id,"steps":60,"scale":"C major"}),
        &["by less"],
    );
}

#[test]
fn many_notes_outside_of_a_scale_do_not_fill_the_answer() {
    let (mut r, mut a, _) = notes(&["C3"]);
    let many: Vec<_> = (0..130)
        .map(|i| json!([format!("{}.{}", i / 4 + 1, i % 4 + 1), "1/8", "F#3", 80]))
        .collect();
    send(
        &mut a,
        &mut r,
        json!([{"do":"add_region","track":"Keys","at":"1","length":"33 bars","notes":many}]),
    )
    .unwrap();
    let up = json!({"do":"transpose","regions":"r2","steps":2,"scale":"C major"});
    let answer = one(&mut a, &mut r, up);
    assert_eq!(answer["notes_moved"], 130);
    assert_eq!(answer["outside_scale"].as_array().unwrap().len(), 50);
    assert_eq!(answer["more_outside_scale"], 80);
}

#[test]
fn drums_are_only_transposed_by_name() {
    for by in [json!({"semitones":2}), json!({"steps":2,"scale":"C major"})] {
        let (mut r, mut a, _) = notes(&["C3"]);
        let made = send(
            &mut a,
            &mut r,
            json!([
                {"do":"add_track","kind":"instrument","instrument":"Drums","name":"Beat"},
                {"do":"add_region","track":"Beat","at":"1","length":"1 bar","drums":{"kick":"X...X..."}}
            ]),
        )
        .unwrap();
        let drums = made["done"][1]["region"].as_str().unwrap().to_owned();
        let mut up = |regions: Value| {
            let mut action = by.clone();
            action["do"] = json!("transpose");
            action["regions"] = regions;
            let answer = one(&mut a, &mut r, action);
            (answer, keys(&mut a, &mut r, &drums))
        };
        let (answer, now) = up(json!("all"));
        assert_eq!(answer["left_out"][0]["region"], json!(drums));
        assert_eq!(answer["notes"], 1);
        assert!(answer["changed_drums"].is_null());
        assert_eq!(now, ["C1", "C1"]);
        for wanted in [json!(drums), json!({"track":"Beat"})] {
            let (answer, now) = up(wanted);
            assert_eq!(answer["changed_drums"], json!([drums]));
            assert_ne!(now, ["C1", "C1"]);
        }
    }
}

#[test]
fn copies_that_play_a_tuned_take_are_named() {
    let (mut r, mut a, mut b) = melody();
    let made = send(
        &mut a,
        &mut r,
        json!([
            {"do":"copy_regions","regions":"r1","to":"1"},
            {"do":"pack_takes","regions":"all","as":"vocal"},
            {"do":"copy_regions","regions":"vocal","to":"4"},
            {"do":"choose_take","region":"vocal","take":1},
        ]),
    )
    .unwrap();
    let region = &made["done"][1]["region"];
    let copy = &made["done"][2]["regions"][0];
    one(
        &mut a,
        &mut r,
        json!({"do":"choose_take","region":copy,"take":2}),
    );
    let notes = read(&mut a, &mut r, json!({"kind":"pitches","region":region}));
    for at in [&notes["items"][1]["at"], &json!("1.2")] {
        let cut = json!({"do":"split_pitch_note","region":region,"take":1,"number":2,"at":at});
        refused(&mut a, &mut r, cut, &["inside the note"]);
    }
    for action in [
        json!({"do":"correct_pitch","region":region,"scale":"C major"}),
        json!({"do":"set_pitch","region":region,"numbers":[1],"gain_db":-4}),
        json!({"do":"split_pitch_note","region":region,"number":1,"at":"1.2"}),
        json!({"do":"join_pitch_notes","region":region,"numbers":[1,2]}),
        json!({"do":"reset_pitch","region":region}),
        json!({"do":"transpose","regions":region,"steps":2,"scale":"C major"}),
    ] {
        let mut other = action.clone();
        // The copy plays the second one.
        for (take, linked) in [(1, Value::Null), (2, json!([copy]))] {
            other["take"] = json!(take);
            let heard = |d: &mut ActionRunner, r: &mut Rig| {
                read(d, r, json!({"kind":"pitches","region":copy}))["items"].take()
            };
            let before = heard(&mut b, &mut r);
            let answer = one(&mut b, &mut r, other.clone());
            assert_eq!(answer["linked_regions"], linked, "{other}");
            if heard(&mut b, &mut r) != before {
                assert_eq!(take, 2);
            }
        }
    }
}

/// Whatever is chosen on one or several microphones, locked or not, trimmed, with markers
/// of earlier edits or with Flex off: every other hit is heard where it was.
#[test]
fn random_choices_of_hits_move_no_others() {
    let mut next = 7u64;
    let mut below = |n: usize| {
        // SplitMix64.
        next = next.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = next;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    };
    let (mut held, mut moved, mut refused) = (0, 0, 0);
    for song in 0..16 {
        let all: Vec<Vec<usize>> = (0..1 + song % 3)
            .map(|_| {
                let hits = (0..7).map(|i| (400 + i * 26_000 + below(9000), below(4) > 0));
                hits.filter(|hit| hit.1).map(|hit| hit.0).collect()
            })
            .collect();
        let all: Vec<_> = all.iter().map(Vec::as_slice).collect();
        let (mut r, mut a, _) = microphones(&all);
        let view = a.look(&r, &Pointing::default());
        let tracks: Vec<_> = (view["tracks"].as_array().unwrap().iter())
            .filter(|t| t["kind"] == "audio")
            .map(|t| t["id"].clone())
            .collect();
        let is_locked = tracks.len() > 1 && below(3) > 0;
        if is_locked {
            let kit = json!({"do":"add_group","name":"Kit","tracks":tracks,
                "settings":{"quantize_locked":true}});
            one(&mut a, &mut r, kit);
        }
        if below(2) == 0 {
            // Just behind a hit of the first one.
            let hits = flex(&mut a, &mut r, "r1");
            let at = hits[hits.as_array().unwrap().len() - 1]["frame"].as_i64();
            let at = at.unwrap() + below(100) as i64;
            let p = r.project();
            let c = p.clips().next().unwrap();
            let end = c.tick_of_frame(p.recording(c.source).unwrap(), at as f64);
            let trims: Vec<_> = p.clips().map(|c| (c.id, end.round() as i64)).collect();
            r.edit(|e| e.trim_right(&trims)).unwrap();
        }
        for _ in 0..12 {
            if below(6) == 0 {
                let mode = ["off", "slicing"][below(2)];
                for track in &tracks {
                    let strip = json!({"do":"set_strip","track":track,"flex":mode});
                    one(&mut a, &mut r, strip);
                }
            }
            let names: Vec<_> = (1..=all.len()).map(|i| format!("r{i}")).collect();
            let hits: Vec<Vec<Value>> = names
                .iter()
                .map(|id| flex(&mut a, &mut r, id).as_array().unwrap().clone())
                .collect();
            let first = below(names.len());
            let last = first + below(names.len() - first);
            let named = first..last + 1;
            let mut choose = json!({});
            if first == last && below(2) == 0 {
                let field = ["numbers", "except"][below(2)];
                let count = hits[first].len();
                choose[field] = json!((0..2).map(|_| below(count) + 1).collect::<Vec<_>>());
            } else {
                choose["from"] = json!(format!("1.{}", below(4) + 1));
                choose["to"] = json!(format!("2.{}", below(4) + 1));
            }
            let p = r.project();
            let tick = |at: &Value, other| {
                let at = at.as_str().map(|at| moss_actions::Position(at.into()));
                at.map_or(other, |at| at.read(p.bars()).unwrap())
            };
            let range = tick(&choose["from"], 0)..tick(&choose["to"], i64::MAX);
            let is_chosen = |mic: usize, i: usize| {
                let has = |field: &str| choose[field].as_array().map(|v| v.contains(&json!(i + 1)));
                named.contains(&mic)
                    && has("numbers").unwrap_or(true)
                    && !has("except").unwrap_or(false)
                    && range.contains(&tick(&hits[mic][i]["at"], 0))
            };
            let is_same = |a: i64, b: i64| (a - b).abs() <= moss_project_model::SAME_HIT;
            // With Flex off a marker is only another name for the attack next to it.
            let places: Vec<Vec<_>> = (p.clips().zip(&hits))
                .map(|(c, hits)| {
                    let is_off = p.track(c.track).unwrap().flex.is_none();
                    let found = r.analysis(p.recording(c.source).unwrap().file).unwrap();
                    let place = |hit: &Value| {
                        let at = hit["frame"].as_i64().unwrap();
                        let attacks = found.transients.iter().map(|t| t.frame as i64);
                        let near = attacks.filter(|t| is_same(*t, at));
                        let nearest = near.min_by_key(|t| (t - at).abs());
                        if is_off { nearest } else { Some(at) }
                    };
                    hits.iter().map(place).collect()
                })
                .collect();
            let chosen: BTreeSet<_> = (0..hits.len())
                .flat_map(|mic| (0..hits[mic].len()).map(move |i| (mic, i)))
                .filter(|&(mic, i)| is_chosen(mic, i))
                .filter_map(|(mic, i)| Some((mic, places[mic][i]?)))
                .collect();
            // What another one hears within 20 ms is the same hit, with its choice.
            let follows = |mic: usize, at: i64| {
                let others = places.iter().enumerate().filter(|(other, _)| *other != mic);
                let mut others = others.flat_map(|(_, all)| all.iter().flatten());
                is_locked && mic != first && others.any(|&other| is_same(other, at))
            };
            let staying: Vec<_> = (places.iter().enumerate())
                .flat_map(|(mic, all)| all.iter().flatten().map(move |&at| (mic, at)))
                .filter(|&(mic, at)| !chosen.contains(&(mic, at)) && !follows(mic, at))
                .collect();
            let heard = |r: &Rig| -> Vec<f64> {
                let p = r.project();
                let at = |&(mic, frame): &(usize, i64)| {
                    let c = p.clips().nth(mic).unwrap();
                    match p.track(c.track).unwrap().flex {
                        Some(_) => p.flex(c.source).heard_at(frame as f64),
                        None => frame as f64,
                    }
                };
                staying.iter().map(at).collect()
            };
            let before = heard(&r);
            let mut action = [
                json!({"do":"quantize","grid":"1/4"}),
                json!({"do":"quantize","grid":"1/8","strength":60,"swing":60,"min_ms":5}),
                json!({"do":"humanize","timing_ms":30,"seed":below(99)}),
                json!({"do":"swing","grid":"1/8","amount":65}),
            ][below(4)]
            .clone();
            action["regions"] = json!(names[named.clone()]);
            action["choose"] = choose.clone();
            let answer = match send(&mut a, &mut r, json!([action])) {
                Ok(answer) => answer["done"][0].clone(),
                Err(e) => {
                    assert!(e.text.contains("match"), "{action}: {e}");
                    refused += 1;
                    continue;
                }
            };
            moved += answer["hits_moved"].as_u64().unwrap();
            for ((hit, old), new) in staying.iter().zip(before).zip(heard(&r)) {
                held += 1;
                assert!(
                    (old - new).abs() <= 0.5,
                    "{song} {action}: {hit:?} {old} {new}"
                );
            }
        }
    }
    assert!(
        held > 300 && moved > 100 && refused < 30,
        "{held} {moved} {refused}"
    );
}

#[test]
fn one_undone_action_reaches_the_others_and_keeps_their_work() {
    let (mut anna, mut a, _) = notes(&["C3", "D3"]);
    let mut ben = Rig::without_project("Ben");
    anna.share().unwrap();
    anna.until("the invitation", |anna| {
        anna.sharing().status == SharingStatus::Connected && anna.sharing().unsent == 0
    });
    ben.join(&anna.sharing().invite.clone().unwrap());
    agree(&mut anna, &mut ben);
    let actions = json!([
        {"do":"set_strip","track":"Keys","pan":20},
        {"do":"copy_regions","regions":"r1","to":"5"},
        {"do":"change_notes","regions":"r1","choose":{"numbers":[1]},"pitch":"E3"}
    ]);
    let step = send(&mut a, &mut anna, actions).unwrap()["step"].take();
    agree(&mut anna, &mut ben);
    let mut b = ActionRunner::new("Horns");
    let up = json!({"do":"change_notes","regions":{"from":"5"},"pitch":"G3"});
    one(&mut b, &mut ben, up);
    agree(&mut anna, &mut ben);

    let first_notes = |rig: &Rig| -> Vec<u8> {
        let first = rig.project().clips().find(|clip| clip.start == 0).unwrap();
        let notes = rig.project().notes(first.source);
        notes.iter().map(|note| note.key).collect()
    };
    assert_eq!(first_notes(&ben), [64, 62]);

    let undo = |actions| Undo::parse(json!({"step":step,"actions":actions})).unwrap();
    let error = a.undo(&mut anna, undo(json!([2]))).unwrap_err().text;
    assert!(
        error.contains("Ben") && error.contains("Only they can"),
        "{error}"
    );
    let undone = a.undo(&mut anna, undo(json!([3]))).unwrap();
    agree(&mut anna, &mut ben);
    let mut there = ActionRunner::new("Reader");
    assert_eq!(first_notes(&ben), [60, 62]);
    assert_eq!(ben.project().clips().len(), 2);
    let page = read(&mut there, &mut ben, json!({"kind":"history","limit":1}));
    assert_eq!(page["items"][0]["label"], "Undo Part of Arrange");
    // Everybody can see which one it was.
    let theirs = format!("Anna {step}");
    let rows = read(
        &mut there,
        &mut ben,
        json!({"kind":"history","step":theirs}),
    )["actions"]
        .take();
    assert_eq!(
        (&rows[2]["do"], &rows[2]["undone"]),
        (&json!("change_notes"), &json!(true))
    );
    assert!(
        rows[0]["undone"].is_null() && rows[1]["undone"].is_null(),
        "{rows}"
    );
    a.undo(&mut anna, undone["step"].as_u64().unwrap()).unwrap();
    agree(&mut anna, &mut ben);
    assert_eq!(first_notes(&ben), [64, 62]);
}

/// One of them draws as many steps as there are already. The length has to come from the same
/// person as the steps.
#[test]
fn of_two_patterns_drawn_at_once_one_is_there_whole() {
    let (mut anna, _, _) = notes(&["C3"]);
    let mut ben = Rig::without_project("Ben");
    anna.share().unwrap();
    anna.until("the invitation", |anna| {
        anna.sharing().status == SharingStatus::Connected && anna.sharing().unsent == 0
    });
    ben.join(&anna.sharing().invite.clone().unwrap());
    let (mut a, mut b) = (ActionRunner::new("Band"), ActionRunner::new("Choir"));
    let added = json!([
        {"do":"add_track","kind":"instrument","instrument":"Synth","name":"Pad"},
        {"do":"add_effect","track":"Pad","effect":"Arpeggiator"},
    ]);
    send(&mut a, &mut anna, added).unwrap();
    let whole = |steps: &str| json!({"steps":steps,"velocity":vec![90; steps.len()]});
    let draw = |d: &mut ActionRunner, r: &mut Rig, steps: &str| {
        let mut drawn = whole(steps);
        drawn["do"] = json!("set_midi_pattern");
        drawn["slot"] =
            read(d, r, json!({"kind":"knobs","track":"Pad"}))["items"][0]["slot"].take();
        one(d, r, drawn);
    };
    draw(&mut a, &mut anna, "xxxxxxxx");
    let (short, long) = ("x.x.x.x.", "xCxCxCxCxCxCxCxC");
    for is_first in [true, false, true, false] {
        agree(&mut anna, &mut ben);
        if is_first {
            draw(&mut a, &mut anna, short);
            draw(&mut b, &mut ben, long);
        } else {
            draw(&mut b, &mut ben, long);
            draw(&mut a, &mut anna, short);
        }
        agree(&mut anna, &mut ben);
        for (d, r) in [(&mut a, &mut anna), (&mut b, &mut ben)] {
            let heard = read(d, r, json!({"kind":"knobs","track":"Pad"}))["items"][0].take();
            let heard = &heard["pattern"];
            assert!([whole(short), whole(long)].contains(heard), "{heard}");
        }
        draw(&mut a, &mut anna, "xxxxxxxx");
    }
}
