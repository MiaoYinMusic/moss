//! What an agent can do after a person has opened another alternative of the song.

#[path = "../../project-session/tests/support.rs"]
mod support;

use moss_actions::{ActionRunner, Outcome, Pointing, Problem, Request};
use moss_project_model::{ChangeId, FileHash, NewRecording, TrackKind};
use moss_project_session::FileState;
use serde_json::{Value, json};
use support::{Rig, alternatives_of_ben, until};

fn send(d: &mut ActionRunner, r: &mut Rig, request: Value) -> Result<Value, Problem> {
    let request = Request::parse(request)?;
    match d.perform(r, &Pointing::default(), &request)? {
        Outcome::Done(answer) => Ok(answer),
        Outcome::NotYet(why) => panic!("{why}"),
    }
}

fn read(d: &mut ActionRunner, r: &mut Rig, what: Value) -> Value {
    d.read(r, &Pointing::default(), what).unwrap()
}

fn bpm(bpm: u32) -> Value {
    json!({"label":"Tempo","actions":[{"do":"set_tempo","at":"1","bpm":bpm}]})
}

const NOW_SLOW: &str = "The window shows the alternative “Slow” now, and nothing was changed.";
const NOW_MAIN: &str = "The window shows the alternative “Main” now, and nothing was changed.";

/// Neither an edit nor an undo changes anything.
fn refused(d: &mut ActionRunner, r: &mut Rig, why: &str) {
    let before = r.editor().document().clone();
    let edit = send(d, r, bpm(77)).unwrap_err().text;
    let undo = d.undo(r, 1).unwrap_err().text;
    assert_eq!(r.editor().document(), &before);
    assert!(edit.starts_with(why), "{edit}");
    assert!(undo.starts_with(why), "{undo}");
}

/// A region r1 with three notes.
fn song() -> (Rig, ActionRunner) {
    let mut r = Rig::new("Anna");
    let mut a = ActionRunner::new("Band");
    let notes = json!([
        ["1.1", "1/8", "C3", 80],
        ["1.2", "1/8", "D3", 80],
        ["1.3", "1/8", "E3", 80]
    ]);
    let actions = json!([
        {"do":"add_track","kind":"instrument","name":"Keys"},
        {"do":"add_region","track":"Keys","at":"1","length":"2 bars","notes":notes}
    ]);
    send(&mut a, &mut r, json!({"label":"Notes","actions":actions})).unwrap();
    assert_eq!(a.look(&r, &Pointing::default())["alternative"], Value::Null);
    (r, a)
}

#[test]
fn an_agent_reads_again_before_it_edits_another_alternative() {
    let (mut r, mut a) = song();
    let mut b = ActionRunner::with_shared("Band", a.shared());
    let slow = r.new_alternative("Slow").unwrap();
    refused(&mut a, &mut r, NOW_SLOW);
    // One that has just connected has not read anything either.
    refused(&mut b, &mut r, NOW_SLOW);
    // What was refused tells nothing about the song.
    let wrong = json!({"kind":"region","region":"r9"});
    assert!(a.read(&mut r, &Pointing::default(), wrong).is_err());
    refused(&mut a, &mut r, NOW_SLOW);

    assert_eq!(a.look(&r, &Pointing::default())["alternative"], "Slow");
    send(&mut a, &mut r, bpm(90)).unwrap();
    // The first answer names it, and the survey of the song always does.
    let region = json!({"kind":"region","region":"r1"});
    assert_eq!(read(&mut b, &mut r, region.clone())["alternative"], "Slow");
    assert_eq!(read(&mut b, &mut r, region)["alternative"], Value::Null);
    let project = json!({"kind":"project"});
    assert_eq!(read(&mut b, &mut r, project)["alternative"], "Slow");

    r.open_alternative(ChangeId::MAIN).unwrap();
    refused(&mut a, &mut r, NOW_MAIN);
    // Nothing is different for who comes back before the agent does anything.
    r.open_alternative(slow).unwrap();
    send(&mut a, &mut r, bpm(100)).unwrap();
}

#[test]
fn what_an_agent_remembers_belongs_to_one_alternative() {
    let (mut r, mut a) = song();
    let region = json!({"kind":"region","region":"r1"});
    let mut same = bpm(90);
    same["id"] = json!("tempo-1");
    let delete = |n: usize| {
        let first = json!({"do":"delete_notes","regions":"r1","choose":{"numbers":[n]}});
        json!({"label":"Delete","actions":[first]})
    };
    a.others(&mut r);
    r.new_alternative("Slow").unwrap();
    read(&mut a, &mut r, region.clone());
    send(&mut a, &mut r, delete(1)).unwrap();
    send(&mut a, &mut r, same.clone()).unwrap();
    assert_eq!(a.others(&mut r), None);

    r.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(a.others(&mut r), None, "nobody has done anything");
    let kind = json!({"kind":"tempo"});
    assert_eq!(read(&mut a, &mut r, kind)["alternative"], "Main");
    // Note 2 was the second one of Slow.
    let why = send(&mut a, &mut r, delete(2)).unwrap_err().text;
    assert!(why.contains("another alternative"), "{why}");
    let notes = read(&mut a, &mut r, region);
    assert_eq!(notes["events"].as_array().unwrap().len(), 3, "{notes}");
    send(&mut a, &mut r, delete(2)).unwrap();
    // The same request was carried out, but not here.
    let answer = send(&mut a, &mut r, same.clone()).unwrap();
    assert_eq!(answer["repeated"], Value::Null);
    assert_eq!(r.project().bpm().get(), 90.0);
    let answer = send(&mut a, &mut r, same).unwrap();
    assert!(answer["repeated"].is_string());

    r.edit(|e| e.add_marker(0, "Chorus")).unwrap();
    let rows = a.others(&mut r).unwrap()["rows"].clone();
    assert_eq!(rows.as_array().unwrap().len(), 1, "{rows}");
}

/// What the person has done there while the agent was silent is still news when both come back.
#[test]
fn an_agent_hears_what_was_done_in_slow_when_it_is_there_again() {
    let (mut r, mut a) = song();
    let slow = r.new_alternative("Slow").unwrap();
    assert_eq!(a.others(&mut r), None, "it begins to count");
    r.edit(|e| e.add_marker(0, "Chorus")).unwrap();
    r.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(a.others(&mut r), None, "it begins to count here, too");
    r.open_alternative(slow).unwrap();
    let rows = a.others(&mut r).expect("there is news")["rows"].clone();
    assert_eq!(rows.as_array().unwrap().len(), 1, "{rows}");
    assert_eq!(a.others(&mut r), None, "it is told only once");
}

#[test]
fn numbers_of_another_alternative_stay_forgotten_after_a_reconnect() {
    let (mut r, mut a) = song();
    read(&mut a, &mut r, json!({"kind":"region","region":"r1"}));
    r.new_alternative("Slow").unwrap();
    let source = r.project().clips().next().unwrap().source;
    let first = r.project().notes(source).iter().next().unwrap().id;
    r.edit(|e| e.delete_notes(source, &[first])).unwrap();
    // It has seen Slow, but not what is in the region there.
    let tempo = json!({"kind":"tempo"});
    read(&mut a, &mut r, tempo.clone());
    let shared = a.shared();
    drop(a);
    let mut a = ActionRunner::with_shared("Band", shared);
    read(&mut a, &mut r, tempo);
    let second = json!({"do":"delete_notes","regions":"r1","choose":{"numbers":[2]}});
    let request = json!({"label":"Delete","actions":[second]});
    let why = send(&mut a, &mut r, request).unwrap_err().text;
    assert!(why.contains("another alternative"), "{why}");
}

/// The window shows only Main, and the agent works there as before.
#[test]
fn an_agent_goes_on_in_main_when_somebody_else_makes_alternatives() {
    let (mut r, mut a) = song();
    r.share().unwrap();
    r.until("shared", |s| s.sharing().unsent == 0);
    a.others(&mut r);
    let new = alternatives_of_ben(r.editor(), r.folder());
    let slow = new
        .iter()
        .find(|(_, it)| it.label == "New Alternative “Slow”");
    let slow = slow.unwrap().1.id;
    r.edit(|e| e.receive(new)).unwrap();
    r.tick();
    assert_eq!(r.editor().alternatives().len(), 3);

    // Nothing that it knows has changed. The history says it.
    assert_eq!(a.others(&mut r), None);
    let history = read(&mut a, &mut r, json!({"kind":"history"})).to_string();
    assert!(history.contains("New Alternative “Slow”"), "{history}");
    assert!(!history.contains("New Audio Track"), "{history}");
    let look = a.look(&r, &Pointing::default());
    assert_eq!(look["alternative"], Value::Null);
    let project = read(&mut a, &mut r, json!({"kind":"project"}));
    assert_eq!(project["alternative"], Value::Null);
    let mut b = ActionRunner::new("Another");
    for agent in [&mut a, &mut b] {
        send(agent, &mut r, bpm(90)).unwrap();
    }
    let why = r.edit(|e| e.undo_changes(&[slow])).unwrap_err();
    assert!(why.to_string().contains("own changes"), "{why}");
}

/// Nothing in Main plays it any more, but Ben’s alternatives do.
#[test]
fn an_agent_sees_that_a_file_of_other_alternatives_is_on_its_way() {
    let mut r = Rig::new("Anna");
    r.share().unwrap();
    // Nobody has it here, but as long as she is there, it can still come.
    let mut cleo = Rig::without_project("Cleo");
    cleo.join(&r.sharing().invite.clone().unwrap());
    let file = FileHash([73; 32]);
    let recording = NewRecording {
        file,
        frames: 48_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    let (track, clip) = r
        .edit(|e| {
            let track = e.add_track(TrackKind::Audio, "Voice", None)?;
            Ok((track, e.add_recording(track, recording, 0, 0, "Solo")?))
        })
        .unwrap();
    until([&mut r, &mut cleo], "sent", |[r, _]| {
        r.sharing().unsent == 0
    });
    let new = alternatives_of_ben(r.editor(), r.folder());
    r.edit(|e| e.delete_clips(&[clip])).unwrap();
    until([&mut r, &mut cleo], "nobody needs it", |[r, _]| {
        r.sharing().unsent == 0 && r.file_state(file) == FileState::Missing
    });
    let next = r.editor().seen() + 1..;
    let new = next.zip(new.into_iter().map(|(_, change)| change));
    r.edit(|e| e.receive(new)).unwrap();
    r.edit(|e| e.rename_track(track, "Lead")).unwrap();
    until([&mut r, &mut cleo], "she waits for it", |[r, _]| {
        matches!(r.file_state(file), FileState::Downloading(_))
    });
    let mut a = ActionRunner::new("Band");
    let row = read(&mut a, &mut r, json!({"kind":"audio"}))["items"][0].take();
    assert_eq!(
        (&row["state"], &row["percent"]),
        (&json!("downloading"), &json!(0))
    );
    assert_eq!(
        (&row["uses"], &row["used_in"]),
        (&json!(0), &json!(["Slow", "Gone"]))
    );
}

/// A released Moss opens Main and shows nothing else. There is nothing to tell apart.
#[test]
fn an_agent_need_not_read_main_first_if_alternatives_are_hidden() {
    let (mut r, _) = song();
    r.new_alternative("Slow").unwrap();
    r.only_main = true;
    r.open();
    let mut a = ActionRunner::new("Band");
    send(&mut a, &mut r, bpm(90)).unwrap();
    assert_eq!(a.look(&r, &Pointing::default())["alternative"], Value::Null);
    let project = read(&mut a, &mut r, json!({"kind":"project"}));
    assert_eq!(project["alternative"], Value::Null);
}

/// As soon as the song is shared, the window shows only Main. The agent still means “Slow”.
#[test]
fn an_agent_reads_again_when_the_other_alternatives_are_hidden() {
    let (mut r, mut a) = song();
    r.share().unwrap();
    r.until("shared", |s| s.sharing().unsent == 0);
    let new = alternatives_of_ben(r.editor(), r.folder());
    r.edit(|e| e.receive(new)).unwrap();
    let copy = r.folder().join("Copy.moss");
    r.save_as(&copy).unwrap();
    let slow = r.editor().alternatives()[1].id;
    r.open_alternative(slow).unwrap();
    assert_eq!(a.look(&r, &Pointing::default())["alternative"], "Slow");

    r.open_alternative(ChangeId::MAIN).unwrap();
    r.share().unwrap();
    assert_eq!(r.alternatives().len(), 1);
    refused(&mut a, &mut r, NOW_MAIN);
    let tempo = json!({"kind":"tempo"});
    assert_eq!(read(&mut a, &mut r, tempo)["alternative"], "Main");
    send(&mut a, &mut r, bpm(90)).unwrap();
}
