//! What cannot be brought about from outside. `tests/sharing.rs` has the rest.

use std::fs;
use std::time::Instant;

use moss_model::{Change, TrackKind};
use moss_sync::Event;

use super::SharingStatus;
use crate::Session;
use crate::support::Rig;

fn shared() -> Rig {
    let mut rig = Rig::new("Anna");
    rig.share().unwrap();
    rig.until("everything is there", |session| {
        session.sharing().unsent == 0
    });
    rig
}

fn refusal(session: &Session) -> &str {
    match &session.sharing().status {
        SharingStatus::Refused(why) => why,
        other => panic!("{other:?}"),
    }
}

fn receive(session: &mut Session, number: u64, changes: &[(&Change, &[u8])]) {
    let changes = changes.iter().zip(number..).map(|((change, bytes), n)| {
        let change = moss_sync::Change {
            id: change.id.to_bytes(),
            author: change.author.person.to_bytes(),
            bytes: bytes.to_vec(),
        };
        (n, change)
    });
    let event = Event::Changes(changes.collect());
    session.sharing.handle(&mut session.core, event);
}

/// Two changes of somebody else.
fn changes() -> Vec<Change> {
    let mut other = Rig::new("Ben");
    other.core.editor.take_outgoing();
    for name in ["One", "Two"] {
        other
            .edit(|editor| editor.add_track(TrackKind::Audio, name, None))
            .unwrap();
    }
    other.core.editor.take_outgoing()
}

#[test]
fn what_cannot_be_read_ends_the_sharing() {
    let changes = changes();
    let newer = [99, 1, 2, 3];
    let damaged = [1];
    for (bytes, expected) in [(&newer[..], "Update Moss"), (&damaged[..], "damaged")] {
        let mut rig = shared();
        let seen = rig.editor().seen();
        let good = changes[0].to_bytes();
        receive(
            &mut rig,
            seen + 1,
            &[(&changes[0], &good), (&changes[1], bytes)],
        );
        // What came before it counts. Nothing after it does.
        assert_eq!(rig.editor().seen(), seen + 1);
        assert_eq!(rig.project().track_count(), 1);
        assert!(refusal(&rig).contains(expected), "{}", refusal(&rig));
        assert!(rig.sharing.client.is_none());

        // The own copy still works, and remembers what nobody has.
        rig.edit(|editor| editor.add_track(TrackKind::Audio, "Mine", None))
            .unwrap();
        rig.tick();
        assert_eq!(rig.sharing().unsent, 1);
    }
}

/// Play and stop right after each other: when the server answers to play, I have
/// stopped already.
#[test]
fn an_old_answer_changes_nothing() {
    let mut rig = shared();
    rig.follow(true);
    rig.play();
    rig.stop();
    let session: &mut Session = &mut rig;
    let start = Instant::now();
    let mut answers = 0;
    while answers < 2 {
        assert!(start.elapsed().as_secs() < 20, "{answers} answers");
        for event in session.sharing.client.as_ref().unwrap().poll() {
            answers += usize::from(matches!(event, Event::Room(_)));
            session.sharing.handle(&mut session.core, event);
            assert!(!session.transport().playing, "after {answers} answers");
        }
    }
}

/// The server repeats its last command after every interruption.
#[test]
fn an_interruption_does_not_bring_back_what_i_have_stopped() {
    let mut rig = shared();
    rig.follow(true);
    rig.play();
    rig.until("the room plays", |session| session.playhead() > 0.0);
    let command = rig.sharing.room.command.unwrap();
    assert!(command.playing);

    let session: &mut Session = &mut rig;
    let reason = "cut".into();
    for event in [Event::Disconnected { reason }, Event::Connected] {
        session.sharing.handle(&mut session.core, event);
        session.stop();
    }
    // That was the stop of somebody without a connection, and then one for the room,
    // which is not on the server yet when the server repeats this.
    let event = Event::Room(command);
    session.sharing.handle(&mut session.core, event);
    assert!(!session.transport().playing);
}

#[test]
fn a_server_that_cannot_start_is_tried_again() {
    let mut rig = shared();
    rig.close();
    // No file can be made here now.
    let lock = rig.profile.server_folder().join("server.lock");
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();
    rig.open();
    let SharingStatus::Offline(why) = &rig.sharing().status else {
        panic!("{:?}", rig.sharing());
    };
    assert!(why.contains("could not start"), "{why}");
    rig.edit(|editor| editor.add_track(TrackKind::Audio, "Meanwhile", None))
        .unwrap();
    rig.tick();
    assert_eq!(rig.sharing().unsent, 1);

    fs::remove_dir(&lock).unwrap();
    let retry = rig.sharing.retry_at.unwrap();
    assert!(retry > Instant::now());
    rig.sharing.retry_at = Some(Instant::now());
    rig.until("the server is there", |session| {
        session.sharing().status == SharingStatus::Connected && session.sharing().unsent == 0
    });
}
