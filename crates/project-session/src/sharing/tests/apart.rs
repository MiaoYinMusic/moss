//! People of one shared song who work in different alternatives of it, or in one that somebody else
//! renames, deletes or makes at the same moment. Everything goes through what the window calls.

use moss_project_model::{ChangeId, TrackId};

use super::alternatives::{agree, invite, names, note, send_as_newer, songs, together};
use super::settling::{SOON, looks_after, note_against_join, with_three_regions};
use super::*;

fn list(rig: &Rig) -> Vec<(String, bool)> {
    let all = rig.alternatives().into_iter();
    all.map(|it| (it.name, it.is_gone)).collect()
}

fn listed(names: &[(&str, bool)]) -> Vec<(String, bool)> {
    let names = names.iter();
    names
        .map(|(name, gone)| (name.to_string(), *gone))
        .collect()
}

fn add_track(rig: &mut Rig, name: &str) -> TrackId {
    rig.edit(|e| e.add_track(TrackKind::Audio, name, None))
        .unwrap()
}

/// Anna has made this alternative with a track of the same name, and is back in Main.
fn make(rig: &mut Rig, name: &str) -> ChangeId {
    let id = rig.new_alternative(name).unwrap();
    add_track(rig, name);
    rig.open_alternative(ChangeId::MAIN).unwrap();
    id
}

/// What this one plays, wherever this person is now.
fn tracks_in(rig: &Rig, id: ChangeId) -> Vec<String> {
    let all = songs(rig);
    let (_, song) = all.iter().find(|(it, _)| it.id == id).unwrap();
    let tracks = song.as_ref().unwrap().tracks_in_order().into_iter();
    tracks.map(|track| track.name.clone()).collect()
}

#[test]
fn the_list_changes_whichever_alternative_is_open() {
    let (mut a, mut b, _) = together();
    let slow = make(&mut a, "Slow");
    let short = make(&mut a, "Short");
    agree([&mut a, &mut b]);
    for (open, name) in [(ChangeId::MAIN, "Slower"), (short, "Slowest")] {
        b.open_alternative(open).unwrap();
        agree([&mut a, &mut b]);
        for (step, gone) in [("rename", false), ("delete", true), ("restore", false)] {
            b.changes.clear();
            match step {
                "rename" => a.rename_alternative(slow, name).unwrap(),
                "delete" => a.delete_alternative(slow).unwrap(),
                _ => a.restore_alternative(slow).unwrap(),
            }
            agree([&mut a, &mut b]);
            let row = &b.alternatives()[1];
            assert_eq!((row.name.as_str(), row.is_gone), (name, gone));
            assert_eq!(b.editor().alternative(), open);
            assert!(
                b.changes.iter().any(|it| it.project.other),
                "{open:?}, {step}"
            );
        }
    }
}

#[test]
fn an_edit_in_a_closed_alternative_leaves_the_open_project_clean() {
    let (mut a, mut b, _) = together();
    let slow = make(&mut a, "Slow");
    agree([&mut a, &mut b]);
    a.open_alternative(slow).unwrap();
    agree([&mut a, &mut b]);
    b.changes.clear();
    add_track(&mut a, "Bass");
    agree([&mut a, &mut b]);
    assert_eq!(tracks_in(&b, slow), ["Voice", "Slow", "Bass"]);
    assert!(b.changes.iter().any(|it| it.alternatives));
    assert!(b.changes.iter().all(|it| it.project.is_empty()));
}

#[test]
fn a_song_with_alternatives_is_shared_from_whichever_is_open() {
    for from_slow in [false, true] {
        let mut a = Rig::new("Anna");
        add_track(&mut a, "Voice");
        let slow = make(&mut a, "Slow");
        let gone = make(&mut a, "Gone");
        let dub = make(&mut a, "Dub");
        a.delete_alternative(gone).unwrap();
        if from_slow {
            a.open_alternative(slow).unwrap();
        }
        a.share().unwrap();
        agree([&mut a]);
        assert_eq!(a.editor().alternative() == slow, from_slow);

        let mut b = Rig::without_project("Ben");
        b.join(&invite(&a));
        agree([&mut a, &mut b]);
        // It begins in Main, wherever Anna is.
        assert_eq!(b.editor().alternative(), ChangeId::MAIN);
        let all = [
            ("Main", false),
            ("Slow", false),
            ("Gone", true),
            ("Dub", false),
        ];
        assert_eq!(list(&b), listed(&all));
        assert!(songs(&b) == songs(&a));
        for (id, tracks) in [
            (slow, ["Voice", "Slow"]),
            (dub, ["Voice", "Dub"]),
            (gone, ["Voice", "Gone"]),
        ] {
            if id == gone {
                b.restore_alternative(id).unwrap();
            }
            b.open_alternative(id).unwrap();
            assert_eq!(names(&b), tracks);
        }
        add_track(&mut b, "Bass");
        agree([&mut a, &mut b]);
        assert_eq!(tracks_in(&a, gone), ["Voice", "Gone", "Bass"]);
        assert!(songs(&b) == songs(&a));
        assert_eq!([a.notices(), b.notices()], [vec![], Vec::<String>::new()]);
    }
}

/// The first history goes out while she already works elsewhere.
#[test]
fn an_alternative_can_be_made_while_the_sharing_begins() {
    let mut a = Rig::new("Anna");
    a.begin_share().unwrap();
    assert!(a.sharing().invite.is_none(), "it still begins");
    let slow = a.new_alternative("Slow").unwrap();
    add_track(&mut a, "Only There");
    a.until("it is shared", |s| s.sharing().invite.is_some());
    agree([&mut a]);
    let mut b = Rig::without_project("Ben");
    b.join(&invite(&a));
    agree([&mut a, &mut b]);
    assert_eq!(names(&b), [""; 0]);
    b.open_alternative(slow).unwrap();
    assert_eq!(names(&b), ["Only There"]);
}

#[test]
fn work_without_a_connection_in_slow_is_there_after_a_new_start() {
    let (mut a, mut b, voice) = together();
    let slow = make(&mut a, "Slow");
    agree([&mut a, &mut b]);
    a.close();
    b.until("Ben is alone", |s| {
        matches!(s.sharing().status, SharingStatus::Offline(_))
    });
    b.open_alternative(slow).unwrap();
    add_track(&mut b, "Bass");
    let mine = b.new_alternative("Mine").unwrap();
    add_track(&mut b, "Drums");
    b.rename_alternative(slow, "Slower").unwrap();
    b.open_alternative(slow).unwrap();
    b.open();
    assert_eq!(b.editor().alternative(), slow);
    assert_eq!(names(&b), ["Voice", "Slow", "Bass"]);
    b.edit(|e| e.rename_track(voice, "Choir")).unwrap();

    a.open();
    add_track(&mut a, "Lead");
    agree([&mut a, &mut b]);
    assert_eq!(b.editor().alternative(), slow);
    assert_eq!(names(&a), ["Voice", "Lead"]);
    let all = [("Main", false), ("Slower", false), ("Mine", false)];
    assert_eq!(list(&a), listed(&all));
    assert_eq!(tracks_in(&a, slow), ["Choir", "Slow", "Bass"]);
    assert_eq!(tracks_in(&a, mine), ["Voice", "Slow", "Bass", "Drums"]);
    assert!(songs(&b) == songs(&a));
}

/// Ben stays where he is. His work goes on to everybody, and whoever wants it restores it.
#[test]
fn an_alternative_that_somebody_deletes_under_me_stays_open() {
    let (mut a, mut b, _) = together();
    let slow = make(&mut a, "Slow");
    agree([&mut a, &mut b]);
    b.open_alternative(slow).unwrap();
    let before = b.project().clone();
    a.delete_alternative(slow).unwrap();
    agree([&mut a, &mut b]);
    assert_eq!(b.editor().alternative(), slow);
    assert!(*b.project() == before);
    assert_eq!(list(&b), listed(&[("Main", false), ("Slow", true)]));

    add_track(&mut b, "Bass");
    agree([&mut a, &mut b]);
    // Also after a new start.
    b.open();
    assert_eq!(b.editor().alternative(), slow);
    add_track(&mut b, "Drums");
    agree([&mut a, &mut b]);
    assert_eq!(tracks_in(&a, slow), ["Voice", "Slow", "Bass", "Drums"]);

    // He can go on from it, although it is deleted.
    let new = b.new_alternative("Slow Again").unwrap();
    b.open_alternative(ChangeId::MAIN).unwrap();
    b.open_alternative(slow).unwrap();
    b.restore_alternative(slow).unwrap();
    agree([&mut a, &mut b]);
    let all = [("Main", false), ("Slow", false), ("Slow Again", false)];
    assert_eq!(list(&a), listed(&all));
    assert_eq!(tracks_in(&a, new), tracks_in(&a, slow));
    assert!(songs(&b) == songs(&a));
}

/// His take is written after somebody has deleted the alternative, and is in it.
#[test]
fn a_recording_goes_on_in_an_alternative_that_somebody_deletes() {
    let (mut a, mut b, voice) = together();
    let slow = make(&mut a, "Slow");
    agree([&mut a, &mut b]);
    b.open_alternative(slow).unwrap();
    b.core.preferences.count_in_bars = 0;
    let mut mic = b.use_offline_input(1);
    b.arm_track(voice, true);
    b.record().unwrap();
    let mut sing = |a: &mut Rig, b: &mut Rig, blocks: usize| {
        for _ in 0..blocks {
            a.tick();
            b.tick();
            let at = b.host_time();
            let heard = b.let_pass(crate::support::TICK);
            mic.feed(&vec![0.2; heard.len() / 2], at);
        }
    };
    sing(&mut a, &mut b, 40);
    a.delete_alternative(slow).unwrap();
    until([&mut a, &mut b], "he knows it", |[_, b]| {
        b.alternatives().iter().any(|it| it.is_gone)
    });
    let why = b.open_alternative(ChangeId::MAIN).unwrap_err();
    assert!(why.to_string().contains("recording"), "{why}");
    sing(&mut a, &mut b, 40);
    b.stop();
    // The microphone goes on until the end of the take has come.
    for () in crate::support::attempts() {
        if !b.has_pending_recording() {
            break;
        }
        sing(&mut a, &mut b, 1);
    }
    assert_eq!(b.project().clips().len(), 1);
    agree([&mut a, &mut b]);
    assert_eq!(a.project().clips().len(), 0);
    a.restore_alternative(slow).unwrap();
    a.open_alternative(slow).unwrap();
    assert_eq!(a.project().clips().len(), 1);
}

/// Both stay. Which one is called what is up to the people.
#[test]
fn two_who_make_slow_at_once_get_both() {
    let (mut a, mut b, _) = together();
    let of_anna = a.new_alternative("Slow").unwrap();
    add_track(&mut a, "Hers");
    let of_ben = b.new_alternative("Slow").unwrap();
    add_track(&mut b, "His");
    agree([&mut a, &mut b]);
    assert_ne!(of_anna, of_ben);
    let both = [("Main", false), ("Slow", false), ("Slow", false)];
    for (rig, open, track) in [(&a, of_anna, "Hers"), (&b, of_ben, "His")] {
        assert_eq!(list(rig), listed(&both));
        assert_eq!(rig.editor().alternative(), open);
        assert_eq!(names(rig), ["Voice", track]);
    }
    assert!(songs(&b) == songs(&a));

    b.rename_alternative(of_ben, "Slow").unwrap();
    assert_eq!(b.editor().unsent().count(), 0);
    b.open_alternative(of_anna).unwrap();
    assert_eq!(names(&b), ["Voice", "Hers"]);
    b.open_alternative(ChangeId::MAIN).unwrap();
    b.rename_alternative(of_ben, "Slower").unwrap();
    let why = b.rename_alternative(of_ben, "Slow").unwrap_err();
    assert!(why.to_string().contains("this name already"), "{why}");
    agree([&mut a, &mut b]);
    let name = |rig: &Rig, id| {
        let all = rig.alternatives();
        all.into_iter().find(|it| it.id == id).unwrap().name
    };
    assert_eq!(name(&a, of_ben), "Slower");
    assert_eq!(name(&a, of_anna), "Slow");
}

/// One renames it while the other one deletes it: both count, whichever comes first.
#[test]
fn an_alternative_can_be_renamed_and_deleted_at_once() {
    let (mut a, mut b, _) = together();
    let slow = make(&mut a, "Slow");
    agree([&mut a, &mut b]);
    a.delete_alternative(slow).unwrap();
    b.rename_alternative(slow, "Slower").unwrap();
    agree([&mut a, &mut b]);
    a.rename_alternative(slow, "Anna’s").unwrap();
    b.rename_alternative(slow, "Ben’s").unwrap();
    agree([&mut a, &mut b]);
    assert_eq!(list(&a), list(&b));
    assert!(list(&a)[1].1, "it is deleted");
    assert!(songs(&b) == songs(&a));
}

/// Whoever stops sharing goes on in every alternative, and brings all of it back.
#[test]
fn work_in_the_alternatives_of_others_comes_along_when_a_song_is_shared_again() {
    let (mut a, mut b, _) = together();
    let slow = make(&mut b, "Slow");
    agree([&mut a, &mut b]);
    a.stop_sharing().unwrap();
    a.open_alternative(slow).unwrap();
    add_track(&mut a, "Bass");
    a.rename_alternative(slow, "Slower").unwrap();
    let mine = make(&mut a, "Mine");
    a.open_alternative(slow).unwrap();
    a.open();
    assert_eq!(a.sharing().status, SharingStatus::NotShared);
    assert_eq!(a.editor().alternative(), slow);
    a.begin_share().unwrap();
    agree([&mut a, &mut b]);
    assert_eq!(a.editor().alternative(), slow);
    let all = [("Main", false), ("Slower", false), ("Mine", false)];
    assert_eq!(list(&b), listed(&all));
    assert_eq!(tracks_in(&b, slow), ["Voice", "Slow", "Bass"]);
    assert_eq!(tracks_in(&b, mine), ["Voice", "Slow", "Bass", "Mine"]);
    assert!(songs(&b) == songs(&a));
}

/// Somebody has left the song, works in an own alternative, and comes back with that copy.
#[test]
fn whoever_joins_again_with_a_copy_brings_its_alternatives() {
    let (mut a, mut b, _) = together();
    b.stop_sharing().unwrap();
    let mine = b.new_alternative("Mine").unwrap();
    add_track(&mut b, "Bass");
    b.close();
    add_track(&mut a, "Lead");
    b.join(&invite(&a));
    agree([&mut a, &mut b]);
    assert_eq!(b.editor().alternative(), mine);
    assert_eq!(names(&b), ["Voice", "Bass"]);
    assert_eq!(list(&a), listed(&[("Main", false), ("Mine", false)]));
    assert!(songs(&b) == songs(&a));
}

/// Everybody is somewhere else, and Anna’s Mac gives the song to a server.
#[test]
fn a_song_moves_while_everybody_is_in_another_alternative() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut a, mut b, _) = together();
    let slow = make(&mut a, "Slow");
    agree([&mut a, &mut b]);
    a.open_alternative(slow).unwrap();
    let mine = b.new_alternative("Mine").unwrap();
    add_track(&mut b, "Bass");
    let server = moss_sharing::Server::start(a.folder().join("relay"), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    a.profile.set_tls_options(relay.options());
    (a.profile.set_server(&relay.address().to_string(), "")).unwrap();
    a.move_to_server(true, 0).unwrap();
    // This computer can be slow.
    a.sharing.moving.as_mut().unwrap().until += crate::support::LIMIT;
    until([&mut a, &mut b], "it moves", |[a, _]| !a.sharing().moving);
    assert_eq!(a.sharing().not_moved, None);
    agree([&mut a]);
    assert_eq!(a.editor().alternative(), slow);
    assert_eq!(names(&a), ["Voice", "Slow"]);
    assert_eq!(tracks_in(&a, mine), ["Voice", "Bass"]);
}

/// Ben is back for a second, and has not told what his Moss has taken back in “Slow”. Until every
/// Moss could share alternatives, his song could never be shared again after that.
#[test]
fn a_line_that_breaks_before_the_settling_is_sent() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let mut a = Rig::new("Anna");
    let server = moss_sharing::Server::start(a.folder().join("relay"), 0).unwrap();
    let relays = [0, 1].map(|_| moss_sharing::test_relay::Relay::start(server.address(), false));
    a.profile.set_tls_options(relays[0].options());
    (a.profile.set_server(&relays[0].address().to_string(), "")).unwrap();
    let (keys, clips) = a
        .edit(|e| {
            let keys = e.add_track(TrackKind::Instrument, "Keys", None)?;
            let bar = 4 * TICKS_PER_QUARTER;
            let mut add = |at| e.add_midi_clip(keys, at * bar, bar, "Line");
            Ok((keys, [add(0)?, add(1)?, add(2)?]))
        })
        .unwrap();
    a.share().unwrap();
    agree([&mut a]);
    let mut b = Rig::without_project("Ben");
    b.profile.set_tls_options(relays[1].options());
    b.join(&invite(&a));
    agree([&mut a, &mut b]);
    looks_after([&mut b], 2 * crate::support::LIMIT);

    let is_connected = |rig: &Session| rig.sharing().status == SharingStatus::Connected;
    let source = b.project().clip(clips[1]).unwrap().source;
    relays[0].cut(true);
    a.until("Anna is alone", |a| !is_connected(a));
    a.edit(|e| e.join_clips(&clips[..2])).unwrap();
    b.edit(|e| e.add_notes(source, &[note(77)])).unwrap();
    b.until("it is sent", |b| b.editor().unsent().count() == 0);
    relays[1].cut(true);
    b.until("Ben is alone", |b| !is_connected(b));
    relays[0].cut(false);
    a.until("Anna has both", |a| {
        is_connected(a) && a.editor().unsent().count() == 0 && a.project().clips().len() == 2
    });
    let slow = a.new_alternative("Slow").unwrap();
    agree([&mut a]);

    relays[1].cut(false);
    b.until("Ben has it", |b| {
        is_connected(b) && b.alternatives().len() == 2 && b.editor().unsent().count() == 0
    });
    relays[1].cut(true);
    b.until("he is alone again", |b| !is_connected(b));
    looks_after([&mut b], SOON);
    b.until("his Moss has settled it", |b| {
        b.editor().unsent().count() > 0
    });
    b.close();
    relays[1].cut(false);
    b.open();
    agree([&mut a, &mut b]);
    assert!(songs(&b) == songs(&a));
    // Anna's join has come after his note, so his Moss has put it into the joined region.
    for id in [ChangeId::MAIN, slow] {
        b.open_alternative(id).unwrap();
        let first = b.project().clips_on(keys).find(|clip| clip.start == 0);
        let notes = b.project().notes(first.unwrap().source);
        let heard: Vec<_> = notes.iter().map(|note| note.key).collect();
        assert_eq!(heard, [77]);
    }
}

/// Nothing holds up what was settled where nobody was.
#[test]
fn a_crossing_in_a_closed_alternative_reaches_whoever_is_in_it() {
    let (mut a, mut b, slow, clips) = with_three_regions();
    note_against_join(&mut a, &mut b, slow, clips);
    a.open_alternative(slow).unwrap();
    looks_after([&mut a, &mut b], SOON);
    until([&mut a, &mut b], "both have the same", |[a, b]| {
        a.editor().unsent().count() + b.editor().unsent().count() == 0
            && a.editor().awaited().is_empty()
            && songs(a) == songs(b)
    });
    agree([&mut a, &mut b]);
    assert!(songs(&b) == songs(&a));
}

/// She has pasted too much before the song was shared, and both alternatives have it. The others get
/// neither, so it has to go in both.
#[test]
fn a_step_that_is_too_large_is_named_with_the_alternatives_that_have_it() {
    let mut a = Rig::new("Anna");
    let name = "x".repeat(moss_sharing::MAX_CHANGE + 1);
    add_track(&mut a, "Voice");
    add_track(&mut a, &name);
    let label = a.history().last().unwrap().label.clone();
    let slow = make(&mut a, "Slow");
    let gone = make(&mut a, "Gone");
    a.open_alternative(ChangeId::MAIN).unwrap();
    a.delete_alternative(gone).unwrap();
    a.share().unwrap();
    let mut b = Rig::without_project("Ben");
    b.join(&invite(&a));
    // The large one stays unsent for ever.
    let all_else_is_there = |[a, b]: &mut [&mut Rig; 2]| {
        a.sharing().unsent == 0 && b.editor().seen() == a.editor().seen()
    };
    until([&mut a, &mut b], "she hears of it", all_else_is_there);
    let expected = format!(
        "“{label}” is too large to be shared, so the others do not get it. Undo it in each \
         alternative that has it (“Slow”, Main), and do it again in several smaller steps."
    );
    assert_eq!(a.notices(), [expected]);
    assert!(songs(&a) != songs(&b));

    for id in [ChangeId::MAIN, slow] {
        a.open_alternative(id).unwrap();
        while names(&a).contains(&name) {
            a.undo(UndoScope::Edits).unwrap();
        }
    }
    a.tick();
    until([&mut a, &mut b], "it is gone", all_else_is_there);
    assert_eq!(tracks_in(&b, slow), ["Voice"]);
    // Nobody can undo anything in a deleted one.
    let shown = |rig: &Rig| {
        let mut all = songs(rig);
        all.retain(|(it, _)| !it.is_gone);
        all
    };
    assert_eq!(shown(&a).len(), 2);
    assert!(shown(&a) == shown(&b));
}

/// A part of the song would be missing in it for ever, also if nothing has come for a while, and
/// also after a new start.
#[test]
fn nobody_makes_an_alternative_before_the_whole_song_is_here() {
    let mut a = Rig::new("Anna");
    add_track(&mut a, "Voice");
    let part = a.editor().unsent().count();
    add_track(&mut a, "Lead");
    let song: Vec<_> = a.editor().unsent().cloned().collect();
    a.share().unwrap();
    // What has come, and then the line stands still.
    let hear = |b: &mut Rig, number: usize, changes: &[Change]| {
        let bytes: Vec<_> = changes.iter().map(Change::to_bytes).collect();
        let changes = changes.iter().zip(bytes.iter().map(Vec::as_slice));
        b.sharing.client = None;
        let session: &mut Session = b;
        (session.sharing).handle(&mut session.core, Event::Connected);
        receive(session, number as u64, &changes.collect::<Vec<_>>());
        session.sharing.heard_at = Instant::now().checked_sub(super::super::QUIET);
        session.tick();
    };
    let assert_refused = |b: &mut Rig| {
        let why = b.new_alternative("Slow").unwrap_err().to_string();
        assert!(why.starts_with("Not everything has arrived"), "{why}");
    };
    for everything_comes in [true, false] {
        let mut b = Rig::without_project("Ben");
        b.join(&invite(&a));
        let mine: Vec<_> = b.editor().unsent().cloned().collect();
        assert_refused(&mut b);
        hear(&mut b, 1, &song[..part]);
        assert_eq!(names(&b), ["Voice"]);
        assert_refused(&mut b);
        b.open();
        assert_refused(&mut b);
        match everything_comes {
            true => {
                hear(&mut b, part + 1, &song[part..]);
                assert_eq!(names(&b), ["Voice", "Lead"]);
                assert_refused(&mut b);
                hear(&mut b, song.len() + 1, &mine);
            }
            false => b.stop_sharing().unwrap(),
        }
        b.new_alternative("Slow").unwrap();
    }
}

/// Without a number, a song can also be one that has just gone to another server.
#[test]
fn a_song_that_no_server_has_answered_for_is_not_on_its_way() {
    let mut a = Rig::new("Anna");
    add_track(&mut a, "Voice");
    a.share().unwrap();
    a.core.editor.leave_server().unwrap();
    a.open();
    assert_eq!(a.editor().seen(), 0);
    make(&mut a, "Slow");
}

/// Anna is in “Slow”, and Ben edits it with a Moss that does not exist yet.
#[test]
fn an_alternative_that_becomes_too_new_says_so_at_once_and_records_nothing() {
    let (mut a, mut b, voice) = together();
    let slow = make(&mut a, "Slow");
    a.open_alternative(slow).unwrap();
    agree([&mut a, &mut b]);
    b.core.editor.open_alternative(slow).unwrap();
    b.core.editor.rename_track(voice, "Slow Voice").unwrap();
    send_as_newer(&mut b);
    a.until("Anna has it", |a| {
        let all = a.alternatives().into_iter();
        all.filter(|it| it.needs_update).count() == 1
    });
    for _ in 0..3 {
        a.tick();
    }
    let why =
        "This alternative was edited with a newer version of Moss; update Moss to work on it.";
    assert_eq!(a.notices(), [why]);
    let refused = a.record().unwrap_err().to_string();
    assert!(refused.contains("newer version of Moss"), "{refused}");
    assert!(!a.transport().recording);
    a.open_alternative(ChangeId::MAIN).unwrap();
    add_track(&mut a, "Lead");
}
