//! A shared song gets alternatives from somebody else. This Moss stays in Main, keeps them and
//! passes them on.
//!
//! No Moss can share alternatives yet. So the model of Ben's does here what his window will do
//! one day.

use moss_project_model::{
    AllSongs, Alternative, ChangeId, ClipTarget, Device, FileHash, NewNote, NewRecording, PersonId,
    Project, TICKS_PER_QUARTER, TrackId,
};
use moss_sharing::{Client, ClientConfig};
use serde::Serialize;

use super::*;
use crate::PersonState;
use crate::support::instrument;

/// Ben makes “Slower” and records in it, makes another one and deletes it, and is back in Main.
fn make_alternatives(ben: &mut Rig) -> (ChangeId, FileHash) {
    let take = ben.core.store.put_bytes(b"only in there", "wav").unwrap();
    ben.sharing.files.look_again();
    let file = FileHash(take.0);
    let recording = NewRecording {
        file,
        frames: 1_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    let editor = &mut ben.core.editor;
    let slow = editor.new_alternative("Slow").unwrap();
    let track = editor.project().tracks_in_order()[0].id;
    editor.rename_track(track, "Slow Voice").unwrap();
    editor
        .add_recording(track, recording, 0, 0, "Take")
        .unwrap();
    editor.rename_alternative(slow, "Slower").unwrap();
    let gone = editor.new_alternative("Gone").unwrap();
    editor.open_alternative(ChangeId::MAIN).unwrap();
    editor.delete_alternative(gone).unwrap();
    (slow, file)
}

/// Every alternative that is on the disk here, with its song.
fn songs(rig: &Rig) -> Vec<(Alternative, Option<Project>)> {
    let songs = AllSongs::read(rig.editor().folder().unwrap().path()).unwrap();
    let all = rig.editor().alternatives().into_iter();
    all.map(|it| (it.clone(), songs.song(it.id))).collect()
}

/// Whether everything has reached everybody.
fn is_everywhere(rigs: &[&mut Rig]) -> bool {
    let has_all = |rig: &Rig| {
        rig.sharing().status == SharingStatus::Connected
            && rig.editor().unsent().count() == 0
            && rig.editor().seen() == rigs[0].editor().seen()
    };
    rigs.iter().all(|rig| has_all(rig))
}

fn agree<const N: usize>(rigs: [&mut Rig; N]) {
    until(rigs, "everybody has everything", |rigs| {
        is_everywhere(&rigs[..])
    });
}

/// Anna shares a song with one track from her Mac, and Ben is there.
fn together() -> (Rig, Rig, TrackId) {
    let mut a = shared();
    let voice = (a.edit(|e| e.add_track(TrackKind::Audio, "Voice", None))).unwrap();
    let mut b = Rig::without_project("Ben");
    b.join(&invite(&a));
    agree([&mut a, &mut b]);
    (a, b, voice)
}

fn invite(rig: &Rig) -> String {
    rig.sharing().invite.clone().unwrap()
}

/// The alternatives to which somebody can go here.
fn shown(rig: &Rig) -> Vec<String> {
    rig.alternatives().into_iter().map(|it| it.name).collect()
}

fn names(rig: &Rig) -> Vec<String> {
    let tracks = rig.project().tracks_in_order().into_iter();
    tracks.map(|track| track.name.clone()).collect()
}

#[test]
fn a_shared_song_stays_in_main_when_somebody_else_makes_alternatives() {
    let (mut a, mut b, voice) = together();
    let main = a.project().clone();
    let steps = a.history().len();
    make_alternatives(&mut b);
    agree([&mut a, &mut b]);
    assert_eq!(a.editor().alternative(), ChangeId::MAIN);
    assert!(*a.project() == main);
    let new = a.history().split_off(steps).into_iter();
    let new: Vec<_> = new.map(|step| (step.author.person, step.label)).collect();
    let labels = [
        "New Alternative “Slow”",
        "Rename Alternative “Slow” to “Slower”",
        "New Alternative “Gone”",
        "Delete Alternative “Gone”",
    ];
    let ben = b.editor().me();
    assert_eq!(new, labels.map(|label| (ben, label.to_owned())));
    let all = songs(&b);
    let list: Vec<_> = (all.iter().map(|(it, _)| (it.name.as_str(), it.is_gone))).collect();
    assert_eq!(list, [("Main", false), ("Slower", false), ("Gone", true)]);
    assert!(songs(&a) == all);
    assert_eq!(a.notices(), Vec::<String>::new());

    // They are still there after a restart, and both go on in Main.
    a.open();
    a.edit(|e| e.rename_track(voice, "Lead")).unwrap();
    (b.edit(|e| e.add_track(TrackKind::Audio, "Bass", None))).unwrap();
    agree([&mut a, &mut b]);
    assert!(songs(&a) == songs(&b));
    assert!(songs(&a)[1..] == all[1..], "as he has left them");
    // What Ben did there is nothing that Anna can take back.
    a.undo(UndoScope::Everything).unwrap();
    assert_eq!(names(&a), ["Voice", "Bass"]);

    // Somebody new gets everything, and begins in Main.
    let mut c = Rig::without_project("Cleo");
    c.join(&invite(&a));
    agree([&mut a, &mut b, &mut c]);
    assert_eq!(c.editor().alternative(), ChangeId::MAIN);
    assert!(songs(&c) == songs(&b));
    c.open();
    (c.edit(|e| e.rename_track(voice, "Choir"))).unwrap();
    agree([&mut a, &mut b, &mut c]);
    assert_eq!(names(&a), ["Choir", "Bass"]);
    assert!(songs(&c) == songs(&b) && songs(&a) == songs(&b));
}

/// Anna passes on what she cannot open, also the recording in it.
#[test]
fn a_song_with_alternatives_of_others_moves_to_a_server() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut a, mut b, _) = together();
    let (_, take) = make_alternatives(&mut b);
    agree([&mut a, &mut b]);
    until([&mut a, &mut b], "her server has the take", |[_, b]| {
        b.sharing().uploads == Some(0)
    });
    let all = songs(&b);

    let server = moss_sharing::Server::start(a.folder().join("relay"), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    let old = invite(&a);
    a.profile.set_tls_options(relay.options());
    (a.profile.set_server(&relay.address().to_string(), "")).unwrap();
    assert_eq!(a.check_sharing().map_err(|why| why.to_string()), Ok(()));
    a.move_to_server(true, 0).unwrap();
    a.until("the server has everything", |a| {
        !a.sharing().moving && !a.sharing().is_host && a.sharing().uploads == Some(0)
    });
    assert_eq!(a.sharing().not_moved, None);
    agree([&mut a]);
    assert_ne!(invite(&a), old);
    assert!(a.core.store.contains(&moss_media_files::Hash(take.0)));
    a.open();
    agree([&mut a]);

    // Ben follows with a new copy, and Cleo has never been there before.
    b.close();
    fs::rename(b.song(), b.folder().join("Old.moss")).unwrap();
    for mut other in [b, Rig::without_project("Cleo")] {
        other.profile.set_tls_options(relay.options());
        other.join(&invite(&a));
        agree([&mut a, &mut other]);
        assert!(songs(&other) == songs(&a));
        assert!(songs(&other)[1..] == all[1..], "Cleo is only in Main");
    }
}

/// Ben is still sending it, and nobody else has it. When the server here is closed, it cannot
/// arrive any more.
#[test]
fn a_move_waits_for_a_recording_that_only_an_alternative_plays() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut a, mut b, _) = together();
    let (_, take) = make_alternatives(&mut b);
    let take = moss_media_files::Hash(take.0);
    let path = b.core.store.path(&take).unwrap();
    let bytes = fs::read(&path).unwrap();
    fs::remove_file(path).unwrap();
    agree([&mut a, &mut b]);

    let server = moss_sharing::Server::start(a.folder().join("relay"), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    a.profile.set_tls_options(relay.options());
    (a.profile.set_server(&relay.address().to_string(), "")).unwrap();
    assert_eq!(a.files_missing_to_move(), 1);
    a.move_to_server(true, 0).unwrap();
    let start = Instant::now();
    until([&mut a, &mut b], "some time", |_| {
        start.elapsed() > Duration::from_millis(500)
    });
    assert!(a.sharing().moving && a.sharing().is_host);
    b.core.store.put_bytes(&bytes, "wav").unwrap();
    b.sharing.files.look_again();
    until([&mut a, &mut b], "it moves", |[a, _]| !a.sharing().moving);
    assert_eq!(a.sharing().not_moved, None);
    assert!(!a.sharing().is_host && a.core.store.contains(&take));
}

/// A region that somebody has moved to an empty track goes on with its instrument, also when the
/// track of that is gone. Without the settings, nobody can render it again.
#[test]
fn a_move_waits_for_the_settings_of_a_borrowed_instrument() {
    for is_open in [true, false] {
        let (mut a, mut b, _) = together();
        a.plugins.uninstall(&instrument());
        let add = |e: &mut Editor| {
            let [keys, empty] = ["Keys", "Empty"].map(|name| {
                let track = e.add_track(TrackKind::Instrument, name, None);
                track.unwrap()
            });
            // They have not arrived.
            let settings = Some(FileHash([7; 32]));
            e.add_slot(keys, Device::Plugin(instrument()), None, settings)?;
            let clip = e.add_midi_clip(keys, 0, 4 * TICKS_PER_QUARTER, "Verse")?;
            Ok((keys, empty, clip))
        };
        let (keys, track, clip) = a.edit(add).unwrap();
        agree([&mut a, &mut b]);
        let missing = |rig: &Rig| (rig.files_on_their_way(), rig.files_missing_to_move());
        assert_eq!(missing(&a), (1, 1));

        let editor = &mut b.core.editor;
        if !is_open {
            editor.new_alternative("Slow").unwrap();
        }
        let start = 0;
        (editor.move_clips(&[ClipTarget { clip, track, start }])).unwrap();
        editor.delete_tracks(&[keys]).unwrap();
        assert_eq!(editor.project().clip(clip).unwrap().sound_from, keys);
        if !is_open {
            editor.open_alternative(ChangeId::MAIN).unwrap();
            editor.delete_tracks(&[keys]).unwrap();
        }
        agree([&mut a, &mut b]);
        assert_eq!(missing(&a), (usize::from(is_open), 1), "open: {is_open}");
    }
}

/// Until the old server says the numbers again, they have only the former ones.
#[test]
fn alternatives_of_others_do_not_hold_up_the_way_back_after_a_move_that_failed() {
    let (mut a, mut b, _) = together();
    make_alternatives(&mut b);
    agree([&mut a, &mut b]);
    let all = songs(&b);
    a.core.editor.leave_server().unwrap();
    a.open();
    agree([&mut a, &mut b]);
    assert!(songs(&a) == all);
}

/// What she did in one of them could not be sent, and then the song could not be shared again. It
/// is shared from her Mac, so that would end it for everybody.
#[test]
fn whoever_has_stopped_sharing_does_not_get_into_the_alternatives_of_others() {
    let (mut a, mut b, _) = together();
    let (slow, _) = make_alternatives(&mut b);
    agree([&mut a, &mut b]);
    let gone = a.editor().alternatives()[2].id;
    a.stop_sharing().unwrap();
    for _ in 0..2 {
        assert_eq!(shown(&a), ["Main"]);
        let refused = [
            a.open_alternative(slow),
            a.rename_alternative(slow, "Mine"),
            a.delete_alternative(slow),
            a.restore_alternative(gone),
        ];
        for result in refused {
            let why = result.unwrap_err().to_string();
            assert!(why.contains("choose Save As"), "{why}");
        }
        a.open();
    }
    a.begin_share().unwrap();
    agree([&mut a, &mut b]);

    // The dialog says before that one of her own ends it. Then nothing is in the way any more.
    a.stop_sharing().unwrap();
    a.new_alternative("Mine").unwrap();
    assert_eq!(shown(&a), ["Main", "Slower", "Gone", "Mine"]);
    a.open_alternative(slow).unwrap();
    assert_eq!(names(&a), ["Slow Voice"]);
}

/// Cleo joins, and with another version of Moss she has “Slower” open when she closes the song.
fn left_in_slower(a: &mut Rig, b: &mut Rig) -> (Rig, ChangeId) {
    let (slow, _) = make_alternatives(b);
    let mut c = Rig::without_project("Cleo");
    c.join(&invite(a));
    agree([a, b, &mut c]);
    c.core.editor.open_alternative(slow).unwrap();
    (c, slow)
}

fn is_told_to_open_main(rig: &Rig) -> bool {
    matches!(&rig.sharing().status, SharingStatus::Refused(why) if why.contains("Open Main"))
}

#[test]
fn from_another_alternative_of_a_shared_song_there_is_a_way_to_main() {
    let (mut a, mut b, _) = together();
    let (mut c, slow) = left_in_slower(&mut a, &mut b);
    c.open();
    assert!(is_told_to_open_main(&c));
    assert_eq!(shown(&c), ["Main", "Slower"]);
    let gone = c.editor().alternatives()[2].id;
    let refused = [
        c.new_alternative("Mine").map(|_| ()),
        c.open_alternative(gone),
        c.rename_alternative(slow, "Mine"),
    ];
    for result in refused {
        let why = result.unwrap_err().to_string();
        assert!(why.starts_with("A shared song cannot have"), "{why}");
    }
    c.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(shown(&c), ["Main"]);
    c.begin_share().unwrap();
    agree([&mut a, &mut b, &mut c]);
    assert!(songs(&c) == songs(&b));
}

/// A released Moss has no way to open Main by hand.
#[test]
fn a_song_that_opens_in_main_connects_by_itself() {
    let (mut a, mut b, _) = together();
    let (mut c, _) = left_in_slower(&mut a, &mut b);
    c.only_main = true;
    c.open();
    agree([&mut a, &mut b, &mut c]);
    assert_eq!(c.editor().alternative(), ChangeId::MAIN);
    assert_eq!(shown(&c), ["Main"]);
    b.core.editor.new_alternative("One More").unwrap();
    b.core.editor.open_alternative(ChangeId::MAIN).unwrap();
    agree([&mut a, &mut b, &mut c]);
    assert_eq!(c.editor().alternative(), ChangeId::MAIN);
    assert_eq!(shown(&c), ["Main"]);
    assert!(songs(&c) == songs(&b));

    // It does not share what is not shared.
    c.core.editor.open_alternative(songs(&b)[1].0.id).unwrap();
    c.stop_sharing().unwrap();
    c.open();
    assert_eq!(c.editor().alternative(), ChangeId::MAIN);
    assert_eq!(c.sharing().status, SharingStatus::NotShared);
    assert_eq!(c.sharing().invite, None);
}

/// Somebody whose Moss stopped in the middle of a recording in “Slower”.
fn interrupted_in_slower(a: &mut Rig, b: &mut Rig, voice: TrackId) -> (Rig, ChangeId) {
    let (mut c, slow) = left_in_slower(a, b);
    c.stop_sharing().unwrap();
    c.open();
    let mut mic = c.use_offline_input(1);
    c.arm_track(voice, true);
    c.record().unwrap();
    let unfinished = c.song().join("unfinished");
    let files = || {
        let files = fs::read_dir(&unfinished).into_iter().flatten();
        files.map(|it| it.unwrap().path())
    };
    // A thread of its own writes it. After the count-in, it replaces the note beside it, so a
    // file can be gone again. Half a second later, that is long over.
    let is_long = |path: std::path::PathBuf| path.metadata().is_ok_and(|it| it.len() > 500_000);
    for () in crate::support::attempts() {
        if files().any(is_long) {
            break;
        }
        c.tick();
        let at = c.host_time();
        let heard = c.let_pass(crate::support::TICK);
        mic.feed(&vec![0.2; heard.len() / 2], at);
    }
    // What a crash leaves at this moment.
    let kept: Vec<_> = files()
        .map(|it| (it.clone(), fs::read(it).unwrap()))
        .collect();
    c.cancel_recording();
    c.close();
    for (path, bytes) in kept {
        fs::write(path, bytes).unwrap();
    }
    (c, slow)
}

/// A released Moss shows only Main, so it asks there, and everybody gets the recording.
#[test]
fn a_recording_from_a_hidden_alternative_does_not_end_the_sharing() {
    let (mut a, mut b, voice) = together();
    let (mut c, _) = interrupted_in_slower(&mut a, &mut b, voice);
    c.only_main = true;
    c.join(&invite(&a));
    let path = c.interrupted_recordings()[0].path.clone();
    c.recover_recording(&path).unwrap();
    c.until("recovered", |s| s.project().clips().len() == 1);
    agree([&mut a, &mut b, &mut c]);
    assert_eq!(a.project().clips().len(), 1);
}

/// Everybody would get it in Main.
#[test]
fn an_interrupted_recording_stays_in_its_alternative_when_somebody_joins_again() {
    let (mut a, mut b, voice) = together();
    let (mut c, slow) = interrupted_in_slower(&mut a, &mut b, voice);
    c.join(&invite(&a));
    assert_eq!(c.interrupted_recordings().len(), 1);
    assert_eq!(c.editor().alternative(), slow);
    assert!(is_told_to_open_main(&c));
    let why = c.open_alternative(ChangeId::MAIN).unwrap_err().to_string();
    assert!(why.contains("the right alternative"), "{why}");
    let path = c.interrupted_recordings()[0].path.clone();
    c.discard_recording(&path).unwrap();
    c.open_alternative(ChangeId::MAIN).unwrap();
    c.begin_share().unwrap();
    agree([&mut a, &mut b, &mut c]);
    assert_eq!(a.project().clips().len(), 0);
}

/// Otherwise the song would have something of one's own that nobody takes, and could not
/// connect any more.
#[test]
fn the_alternatives_of_others_cannot_be_changed_in_a_shared_song() {
    let (mut a, mut b, _) = together();
    let (slow, _) = make_alternatives(&mut b);
    agree([&mut a, &mut b]);
    let gone = a.editor().alternatives()[2].id;
    let refused = [
        a.new_alternative("Mine").map(|_| ()),
        a.open_alternative(slow),
        a.rename_alternative(slow, "Mine"),
        a.delete_alternative(slow),
        a.restore_alternative(gone),
    ];
    for result in refused {
        let why = result.unwrap_err().to_string();
        assert!(why.starts_with("A shared song cannot have"), "{why}");
    }
    a.open();
    agree([&mut a, &mut b]);
}

/// Moss advises this when the server has lost the song, or its invitation is lost.
#[test]
fn a_copy_of_a_song_with_the_alternatives_of_others_can_be_shared() {
    let (mut a, mut b, _) = together();
    let (slow, _) = make_alternatives(&mut b);
    agree([&mut a, &mut b]);
    let copy = a.folder().join("Copy.moss");
    a.save_as(&copy).unwrap();
    assert_eq!(shown(&a), ["Main", "Slower", "Gone"]);
    a.open_alternative(slow).unwrap();
    assert_eq!(names(&a), ["Slow Voice"]);
    let why = a.begin_share().unwrap_err().to_string();
    assert!(why.contains("Open Main"), "{why}");
    assert_eq!(a.check_sharing().unwrap_err().to_string(), why);
    assert_eq!(a.sharing().status, SharingStatus::NotShared);
    a.open_alternative(ChangeId::MAIN).unwrap();
    a.share().unwrap();
    agree([&mut a]);
    assert_eq!(shown(&a), ["Main"]);
    let mut c = Rig::without_project("Cleo");
    c.join(&invite(&a));
    agree([&mut a, &mut c]);
    assert!(songs(&c) == songs(&a));

    // What Anna does in there herself is only in her copy.
    let copy = a.folder().join("Another.moss");
    a.save_as(&copy).unwrap();
    a.open_alternative(slow).unwrap();
    (a.edit(|e| e.add_track(TrackKind::Audio, "Mine", None))).unwrap();
    a.open_alternative(ChangeId::MAIN).unwrap();
    let why = a.begin_share().unwrap_err().to_string();
    assert!(why.starts_with("This song has alternatives"), "{why}");
}

/// It is only about that one.
#[test]
fn an_alternative_that_is_too_new_does_not_end_the_sharing_of_main() {
    let (mut a, mut b, voice) = together();
    let slow = b.core.editor.new_alternative("Slow").unwrap();
    b.core.editor.rename_track(voice, "Slow Voice").unwrap();
    let newer = b.core.editor.take_outgoing();
    b.core.editor.open_alternative(ChangeId::MAIN).unwrap();
    let client = b.sharing.client.as_ref().unwrap();
    for change in newer {
        let mut bytes = change.to_bytes();
        // The real change is packed into it, and begins with the same format and date.
        let inside = bytes.windows(8).rposition(|it| *it == bytes[..8]).unwrap();
        if inside > 0 {
            bytes[inside] = 99;
        }
        let author = change.author.person.to_bytes();
        let id = change.id.to_bytes();
        (client.send(moss_sharing::Change { id, author, bytes })).unwrap();
    }
    a.until("Anna has it", |a| {
        let all = a.editor().alternatives();
        all.iter().any(|it| it.id == slow && it.needs_update)
    });
    a.open();
    (a.edit(|e| e.rename_track(voice, "Lead"))).unwrap();
    a.until("Main goes on", |a| {
        a.sharing().status == SharingStatus::Connected && a.sharing().unsent == 0
    });
    assert_eq!(names(&a), ["Lead"]);
}

/// The question before the Trash: whoever deletes this copy takes nothing away from the others.
#[test]
fn the_others_have_the_alternatives_of_a_closed_copy_when_everything_has_arrived() {
    let (mut a, mut b, _) = together();
    make_alternatives(&mut b);
    agree([&mut a, &mut b]);
    let sent = |rig: &Rig| {
        Session::others(&rig.song(), rig.profile.folder())
            .unwrap()
            .sent
    };
    let mut c = Rig::without_project("Cleo");
    c.join(&invite(&a));
    agree([&mut a, &mut b, &mut c]);
    c.close();
    assert_eq!(sent(&c), Sent::All);

    // As long as one of them is only here, somebody would lose it.
    let (mut editor, _) = Editor::open(&c.song(), c.profile.me().clone()).unwrap();
    editor.new_alternative("Mine").unwrap();
    let last = editor.unsent().last().unwrap().id;
    let seen = editor.seen();
    drop(editor);
    assert_eq!(sent(&c), Sent::NotAll);
    let (mut editor, _) = Editor::open(&c.song(), c.profile.me().clone()).unwrap();
    assert_eq!(editor.unsent().count(), 1);
    editor.acknowledged(last, seen + 1).unwrap();
    drop(editor);
    assert_eq!(sent(&c), Sent::All);
}

fn person(rig: &Rig, name: &str) -> PersonState {
    let mut people = rig.people().into_iter();
    people.find(|person| person.name == name).unwrap()
}

fn nobody_is_told_to_update(rigs: &[&Rig]) {
    let mut notices = rigs.iter().flat_map(|rig| rig.notices());
    assert!(!notices.any(|it| it.contains("older version")));
}

/// Tracks have the same ids in every alternative, so the others have to know where somebody is.
#[test]
fn the_others_know_in_which_alternative_i_am() {
    let (mut a, mut b, voice) = together();
    let (slow, _) = make_alternatives(&mut b);
    agree([&mut a, &mut b]);
    assert_eq!(person(&a, "Ben").alternative, Some(ChangeId::MAIN));

    b.core.editor.open_alternative(slow).unwrap();
    b.select_track(Some(voice));
    b.seek(960);
    let is_there = |rig: &Rig| {
        let ben = person(rig, "Ben");
        ben.alternative == Some(slow)
            && ben.selected_track == Some(voice)
            && ben.playhead == Some(960.0)
    };
    until([&mut a, &mut b], "Anna sees him in Slower", |[a, _]| {
        is_there(a)
    });
    assert_eq!(person(&b, "Anna").alternative, Some(ChangeId::MAIN));
    assert!(is_there(&b), "and he sees himself there");

    // Her Moss is the server. He comes back with the same connection, and she with another one.
    a.close();
    b.until("she is gone", |b| {
        matches!(b.sharing().status, SharingStatus::Offline(_))
    });
    assert_eq!(person(&b, "Anna").alternative, None);
    a.open();
    until([&mut a, &mut b], "both know it again", |[a, b]| {
        person(a, "Ben").is_online && is_there(a) && person(b, "Anna").is_online
    });
    assert_eq!(person(&b, "Anna").alternative, Some(ChangeId::MAIN));
    assert!(!person(&a, "Ben").knows_only_main && !person(&b, "Anna").knows_only_main);

    b.core.editor.open_alternative(ChangeId::MAIN).unwrap();
    until([&mut a, &mut b], "he is back in Main", |[a, _]| {
        person(a, "Ben").alternative == Some(ChangeId::MAIN)
    });
    assert_eq!(person(&a, "Ben").selected_track, Some(voice));
    nobody_is_told_to_update(&[&a, &b]);
}

/// He works on the tracks of the other alternative, so nobody waits here until he is back.
#[test]
fn the_sound_of_somebody_elsewhere_is_made_here() {
    let (mut a, mut b, _) = together();
    let (slow, _) = make_alternatives(&mut b);
    b.core.editor.open_alternative(slow).unwrap();
    until([&mut a, &mut b], "Anna sees him in Slower", |[a, _]| {
        person(a, "Ben").alternative == Some(slow)
    });
    let ben = person(&a, "Ben").id;
    let (track, slot) = a.add_instrument("Keys");
    let note = NewNote {
        hold: Default::default(),
        start: 0,
        length: TICKS_PER_QUARTER,
        key: 60,
        velocity: 100,
    };
    let of_ben = a.edit(|e| {
        let clip = e.add_midi_clip(track, 0, 4 * TICKS_PER_QUARTER, "Keys")?;
        let source = e.project().clip(clip).unwrap().source;
        e.add_notes(source, &[note])?;
        e.hand_over_slot(slot, ben)?;
        Ok(source)
    });
    let of_ben = of_ben.unwrap();
    until([&mut a, &mut b], "her Moss renders it", |[a, _]| {
        a.project().versions_of(of_ben).count() == 1
    });
}

/// The track is there in both of them, with the same id and another recording.
#[test]
fn a_recording_in_another_alternative_does_not_block_take_over() {
    let (mut a, mut b, _) = together();
    let (keys, slot) = b.add_instrument("Keys");
    b.until("the instrument is there", |b| {
        b.slot_state(slot).status == crate::SlotStatus::Ready
    });
    let (slow, _) = make_alternatives(&mut b);
    agree([&mut a, &mut b]);
    b.select_track(Some(keys));
    b.record().unwrap();
    let records_in = |rig: &Rig, alternative| {
        let ben = person(rig, "Ben");
        ben.recording == Some(keys) && ben.alternative == Some(alternative)
    };
    until(
        [&mut a, &mut b],
        "Anna sees him record in Main",
        |[a, _]| records_in(a, ChangeId::MAIN),
    );
    let why = a.take_over_plugins(&[slot]).unwrap_err().to_string();
    assert!(why.contains("Ben is recording on “Keys”"), "{why}");
    b.stop();
    b.core.editor.open_alternative(slow).unwrap();
    b.record().unwrap();
    until(
        [&mut a, &mut b],
        "Anna sees him record in Slower",
        |[a, _]| records_in(a, slow),
    );
    a.take_over_plugins(&[slot]).unwrap();
    let me = a.editor().me();
    assert_eq!(a.project().slot(slot).unwrap().owner, Some(me));
}

/// Nobody may wait in another alternative for a Moss that cannot go there.
#[test]
fn a_hidden_alternative_tells_nothing() {
    #[derive(Serialize)]
    struct StatusOf0_2_13 {
        selected: Option<TrackId>,
        recording: Option<TrackId>,
        is_playing: bool,
        is_following: bool,
        playhead: f64,
        called_at: i64,
        also_recording: Option<TrackId>,
        formats: u8,
    }
    let (mut a, mut b, voice) = together();
    a.only_main = true;
    a.open();
    a.select_track(Some(voice));
    a.seek(960);
    let expected = StatusOf0_2_13 {
        selected: Some(voice),
        recording: None,
        is_playing: false,
        is_following: false,
        playhead: 960.0,
        called_at: 0,
        also_recording: None,
        formats: 4,
    };
    let expected = postcard::to_stdvec(&expected).unwrap();
    // Somebody who sees the bytes.
    let invite = a.sharing.invite.clone().unwrap();
    let client = Client::join(ClientConfig {
        person: PersonId::from_raw(9).to_bytes(),
        ..super::super::Sharing::config(&a.core, &invite)
    });
    let anna = a.editor().me().to_bytes();
    let mut last = Vec::new();
    until([&mut a, &mut b], "Anna says where she is", |_| {
        for event in client.poll() {
            if let Event::People(people) = event {
                let people = people.into_iter().filter(|person| person.id == anna);
                last.extend(people.map(|person| person.status));
            }
        }
        last.last() == Some(&expected)
    });
    until([&mut a, &mut b], "Ben sees her", |[_, b]| {
        person(b, "Anna").selected_track == Some(voice)
    });
    assert!(person(&b, "Anna").knows_only_main && person(&a, "Anna").knows_only_main);
    assert!(!person(&a, "Ben").knows_only_main);
    nobody_is_told_to_update(&[&a, &b]);
}
