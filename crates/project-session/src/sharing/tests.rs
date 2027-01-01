//! Check connection deadlines, interrupted uploads and changes that arrive out of order.
//!
//! What cannot be brought about from outside. `tests/sharing.rs` has the rest.

use std::fs;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use moss_project_model::{
    Agent, Change, ChangeId, Editor, Loop, TICKS_PER_QUARTER, TrackKind, UndoScope,
};
use moss_sharing::test_relay::{self, Relay};
use moss_sharing::{ClockCorrection, Event};

use super::{Others, PreparedJoin, Sent, SharingStatus, still_crossed_in};
use crate::support::{Rig, until};
use crate::{LiveEvent, Session, SessionError};

mod alternatives;
mod apart;
mod hands;
mod readable;
mod settling;
mod take_backs;

fn shared() -> Rig {
    let mut rig = Rig::new("Anna");
    rig.share().unwrap();
    rig.until("everything is there", |session| {
        session.sharing().unsent == 0
    });
    rig
}

#[test]
fn a_refused_invitation_write_leaves_only_existing_copies() {
    let invitation = moss_sharing::Invite {
        address: "relay.moss.test:8443".parse().unwrap(),
        project: [1; 16],
        secret: [2; 32],
    };
    for created in [true, false] {
        let rig = Rig::without_project("Ben");
        let path = rig.song();
        let editor = Editor::create(&path, rig.profile.me().clone()).unwrap();
        let local = path.join("local");
        fs::remove_file(&local).unwrap();
        fs::create_dir(&local).unwrap();
        let kept = local.join("Keep");
        fs::write(&kept, b"before").unwrap();

        let result = PreparedJoin { editor, created }.remember(&invitation);
        assert!(matches!(result, Err(SessionError::Io(..))));
        if created {
            assert_eq!(
                path.symlink_metadata().unwrap_err().kind(),
                std::io::ErrorKind::NotFound
            );
        } else {
            assert_eq!(fs::read(kept).unwrap(), b"before");
        }
    }
}

#[test]
fn a_refused_join_permission_leaves_only_existing_copies() {
    let invitation = moss_sharing::Invite {
        address: "relay.moss.test:8443".parse().unwrap(),
        project: [1; 16],
        secret: [2; 32],
    };
    for created in [true, false] {
        let rig = Rig::without_project("Ben");
        let path = rig.song();
        let editor = Editor::create(&path, rig.profile.me().clone()).unwrap();
        let join = PreparedJoin { editor, created }
            .remember(&invitation)
            .unwrap();
        let log = path.join("changes.log");
        let before = fs::read(&log).unwrap();
        fs::create_dir(rig.profile.folder().join("profile.new")).unwrap();

        assert!(matches!(
            Session::finish_join(join, rig.setup()),
            Err(SessionError::Io("The profile could not be saved", _))
        ));
        if created {
            assert_eq!(
                path.symlink_metadata().unwrap_err().kind(),
                std::io::ErrorKind::NotFound
            );
        } else {
            assert_eq!(fs::read(log).unwrap(), before);
        }
    }
}

fn on_server() -> (Rig, moss_sharing::Server, moss_sharing::test_relay::Relay) {
    let mut rig = Rig::new("Anna");
    let server = moss_sharing::Server::start(rig.folder().join("relay"), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    rig.profile.set_tls_options(relay.options());
    rig.profile
        .set_server(&relay.address().to_string(), "")
        .unwrap();
    rig.share().unwrap();
    rig.until("fully shared", |s| {
        s.sharing().unsent == 0 && s.sharing().uploads == Some(0)
    });
    (rig, server, relay)
}

/// It sends no file any more, until somebody chooses Try Again.
#[test]
fn a_template_does_not_wait_for_a_server_that_refuses() {
    let mut rig = shared();
    let recording = moss_project_model::NewRecording {
        file: moss_project_model::FileHash([7; 32]),
        frames: 1_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    rig.edit(|e| {
        let track = e.add_track(TrackKind::Audio, "Voice", None)?;
        e.add_recording(track, recording, 0, 0, "Take")
    })
    .unwrap();
    let rock = rig.template("Rock").unwrap();
    let copy = rig.copy_for(&rock).unwrap();
    assert!(copy.missing() == 1 && rig.can_complete(&copy));
    let reason = "Full.".to_owned();
    let session: &mut Session = &mut rig;
    let events = vec![Event::Refused { reason }];
    session.sharing.hear(&mut session.core, events);
    assert!(matches!(rig.sharing().status, SharingStatus::Refused(_)));
    assert!(!rig.can_complete(&copy));
    rig.begin_share().unwrap();
    let copy = rig.copy_for(&rock).unwrap();
    assert!(rig.can_complete(&copy));
}

/// Otherwise the folder says that nobody else has these changes.
#[test]
fn what_the_server_confirms_at_the_end_is_written_down() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut rig, _server, _relay) = on_server();
    // A slow computer may miss the last moment, but not each time.
    let is_written = (0..20).any(|_| {
        rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
            .unwrap();
        rig.close();
        let me = rig.profile.me().clone();
        let (editor, _) = moss_project_model::Editor::open(&rig.song(), me).unwrap();
        let unsent = editor.unsent().count();
        drop(editor);
        rig.open();
        rig.until("caught up", |s| {
            s.sharing().status == SharingStatus::Connected && s.sharing().unsent == 0
        });
        unsent == 0
    });
    assert!(is_written);
}

#[test]
fn a_closed_copy_says_whether_the_others_have_all_of_it() {
    let others = |rig: &Rig| Session::others(&rig.song(), rig.profile.folder());
    let sent = |rig: &Rig| others(rig).map(|it| it.sent);
    let voice = |rig: &mut Rig| {
        rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
            .unwrap();
    };
    let mut alone = Rig::new("Sam");
    voice(&mut alone);
    alone.close();
    assert_eq!(others(&alone), None);

    // Nobody writes down what the others have fetched from the server on this Mac.
    let mut here = shared();
    let invite = here.sharing().invite.clone().unwrap();
    here.close();
    let mut expected = Others {
        sent: Sent::Unknown,
        is_alone: true,
        is_host: true,
        on_server: false,
    };
    assert_eq!(others(&here), Some(expected));
    here.open();
    let mut ben = Rig::without_project("Ben");
    ben.join(&invite);
    crate::support::until([&mut here, &mut ben], "both know Ben", |[here, ben]| {
        here.project().people().len() == 2 && ben.sharing().unsent == 0
    });
    ben.close();
    here.close();
    expected.is_alone = false;
    assert_eq!(others(&here), Some(expected));
    // That server is not his.
    expected.is_host = false;
    expected.sent = Sent::All;
    assert_eq!(others(&ben), Some(expected));

    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut rig, server, _relay) = on_server();
    rig.core.store.put_bytes(b"voice", "wav").unwrap();
    voice(&mut rig);
    rig.until("sent", |s| {
        s.sharing().unsent == 0 && s.sharing().uploads == Some(0)
    });
    rig.close();
    // The receipts are written by a thread of their own.
    let is_all = |rig: &Rig| sent(rig) == Some(Sent::All);
    assert!(crate::support::attempts().any(|()| is_all(&rig)));
    let known = others(&rig).unwrap();
    assert!(known.is_alone && !known.is_host && known.on_server);

    let unfinished = rig.song().join("unfinished");
    fs::create_dir_all(&unfinished).unwrap();
    fs::write(unfinished.join("take.caf"), b"cut off").unwrap();
    assert_eq!(sent(&rig), Some(Sent::NotAll));
    fs::remove_file(unfinished.join("take.caf")).unwrap();
    assert!(is_all(&rig));
    fs::remove_dir(&unfinished).unwrap();
    fs::write(&unfinished, b"no folder").unwrap();
    assert_eq!(sent(&rig), Some(Sent::Unknown));
    fs::remove_file(&unfinished).unwrap();
    assert!(is_all(&rig));
    let file = rig
        .song()
        .join("files")
        .join(format!("{}.wav", "7".repeat(64)));
    fs::write(&file, b"by hand").unwrap();
    assert_eq!(sent(&rig), Some(Sent::NotAll));
    fs::remove_file(&file).unwrap();
    assert!(is_all(&rig));

    drop(server);
    rig.open();
    voice(&mut rig);
    rig.close();
    assert_eq!(sent(&rig), Some(Sent::NotAll));
    // It is gone from the server, but the others still have their copies.
    rig.open();
    rig.stop_sharing().unwrap();
    rig.close();
    assert_eq!(sent(&rig), Some(Sent::NotAll));
}

/// The server inside Moss confirms them like any other, and whoever joined writes that down.
#[test]
fn a_guest_without_a_server_knows_that_all_files_have_arrived() {
    let mut anna = shared();
    let mut ben = Rig::without_project("Ben");
    ben.join(&anna.sharing().invite.clone().unwrap());
    until([&mut anna, &mut ben], "both know Ben", |[anna, ben]| {
        let is_sent = ben.sharing().unsent == 0 && ben.sharing().uploads == Some(0);
        is_sent && anna.project().people().len() == 2
    });
    ben.core.store.put_bytes(b"voice", "wav").unwrap();
    ben.sharing.files.look_again();
    for left in [1, 0] {
        ben.until("it is on its way, and then there", |s| {
            s.sharing().uploads == Some(left)
        });
    }
    let list = list_of_uploads(&anna, &ben);
    ben.close();
    anna.close();
    let sent =
        |rig: &Rig| Session::others(&rig.song(), rig.profile.folder()).map(|others| others.sent);
    // The receipts are written by a thread of their own.
    assert!(crate::support::attempts().any(|()| sent(&ben) == Some(Sent::All)));
    let file = format!("{}.wav", "7".repeat(64));
    fs::write(ben.song().join("files").join(file), b"by hand").unwrap();
    assert_eq!(sent(&ben), Some(Sent::NotAll));
    assert_eq!(sent(&anna), Some(Sent::Unknown), "nobody tells her");
    // Moss 0.2.13 kept no list for such a song, however much of it had arrived.
    fs::remove_file(list).unwrap();
    assert_eq!(sent(&ben), Some(Sent::Unknown));
}

fn list_of_uploads(host: &Rig, guest: &Rig) -> std::path::PathBuf {
    let project = u128::from_be_bytes(host.sharing.invite.as_ref().unwrap().project);
    let name = format!("uploads-{project:032x}.txt");
    guest.profile.folder().join(name)
}

#[test]
fn a_guest_without_a_server_hears_of_none_if_the_list_cannot_be_kept() {
    let mut anna = shared();
    let mut ben = Rig::without_project("Ben");
    // Nobody can write into a folder.
    fs::create_dir(list_of_uploads(&anna, &ben)).unwrap();
    ben.join(&anna.sharing().invite.clone().unwrap());
    until([&mut anna, &mut ben], "Ben hears of it", |[_, ben]| {
        !ben.notices().is_empty()
    });
    let notice = &ben.notices()[0];
    let expected = "Moss could not remember which files it has sent. Check your settings folder. ";
    assert!(notice.starts_with(expected), "{notice}");
}

/// Another version of Moss has shared Main, while another alternative was the last one here. So
/// the others are only in Main.
#[test]
fn whoever_has_joined_main_counts_in_a_closed_copy_with_alternatives() {
    let mut here = shared();
    let invite = here.sharing.invite.clone().unwrap();
    here.stop_sharing().unwrap();
    here.new_alternative("Slow").unwrap();
    let folder = here.core.editor.folder_mut().unwrap();
    super::invite::remember(folder, &invite).unwrap();
    here.close();
    let is_alone = || {
        let others = Session::others(&here.song(), here.profile.folder());
        others.unwrap().is_alone
    };
    assert!(is_alone());

    let mut ben = Editor::in_memory(Rig::without_project("Ben").profile.me().clone());
    let (mut editor, _) = Editor::open(&here.song(), here.profile.me().clone()).unwrap();
    let next = editor.seen() + 1;
    editor.receive((next..).zip(ben.take_outgoing())).unwrap();
    assert_eq!(editor.alternative_name(), "Slow");
    drop(editor);
    assert!(!is_alone());
}

#[test]
fn the_dialog_learns_how_the_server_is_reached() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    assert_eq!(shared().sharing().route, None);
    let (mut rig, server, _relay) = on_server();
    rig.until("a route", |s| {
        s.sharing().route == Some(moss_sharing::Route::Entrance)
    });
    drop(server);
    rig.until("no route", |s| s.sharing().route.is_none());
}

/// The correction is for the clock as it was. After somebody has put that right, it would
/// make every edit wrong.
#[test]
fn a_clock_that_somebody_has_set_is_not_corrected_until_the_server_answers() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut rig, _server, relay) = on_server();
    let address = relay.address();
    let measured = rig.sharing.client.as_ref().unwrap().clock_correction();
    assert!(measured.unwrap().now().abs() < ClockCorrection::TOLERANCE_MS);
    assert_eq!(rig.profile.clock_correction(&address), None);
    rig.close();

    let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut away = relay.options();
    away.resolve.as_mut().unwrap().1 = nobody.local_addr().unwrap();
    drop(nobody);
    // What Moss has written down before it quit, and then by how much an edit is ahead.
    let ahead = |rig: &mut Rig, started_ms: i64| {
        let path = rig.profile.folder().join("profile.txt");
        let text = fs::read_to_string(&path).unwrap();
        let clock = format!("server.clock = {address} 300000 {started_ms}");
        fs::write(&path, format!("{text}{clock}\n")).unwrap();
        rig.restart();
        rig.profile.set_tls_options(away.clone());
        rig.open();
        rig.until("offline", |s| {
            matches!(s.sharing().status, SharingStatus::Offline(_))
        });
        rig.edit(|editor| editor.add_track(TrackKind::Audio, "Later", None))
            .unwrap();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let edit = rig.history().last().unwrap().unix_ms;
        rig.close();
        edit as i64 - now.as_millis() as i64
    };
    // The Mac was five minutes slow. Setting its clock has moved its start along.
    let start = ClockCorrection::new(0).started_ms;
    let by = ahead(&mut rig, start - 300_000);
    assert!(by.abs() < 1_000, "{by} ms");
    let by = ahead(&mut rig, start);
    assert!((by - 300_000).abs() < 1_000, "{by} ms");

    // The server answers again, and says that the clock is right.
    rig.profile.set_tls_options(relay.options());
    rig.open();
    let profile = rig.profile.clone();
    rig.until("a new measurement", |_| {
        let known = profile.clock_correction(&relay.address()).unwrap();
        known.now().abs() < ClockCorrection::TOLERANCE_MS
    });
}

#[test]
fn save_as_it_is_does_not_consent_to_interrupt_an_upload() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut rig, _server, _relay) = on_server();
    let copy = rig.folder().join("Copy.moss");
    rig.core.store.put_bytes(b"take", "wav").unwrap();
    rig.sharing.files.look_again();
    rig.until("only the upload remains", |s| {
        s.sharing().uploads == Some(1)
    });
    assert_eq!(rig.sharing().unsent, 0);
    assert!(rig.save_as_it_is(&copy).is_err());
    assert!(rig.save_as(&copy).is_err());
    assert!(!copy.exists());
    assert_eq!(rig.path(), Some(rig.song()));
    assert!(rig.sharing_through_server());
    rig.until("uploaded", |s| s.sharing().uploads == Some(0));
    rig.save_as_it_is(&copy).unwrap();
    assert_eq!(rig.path(), Some(copy));
}

#[test]
fn cancelling_close_keeps_the_settings_warning_until_sent() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut rig, _server, _relay) = on_server();
    let (_, slot) = rig.add_instrument("Keys");
    rig.open_plugin_window(slot).unwrap();
    rig.until("instrument shared", |s| {
        s.slot_state(slot).status == crate::SlotStatus::Ready
            && s.slot_state(slot).window_is_open
            && s.project().slot(slot).unwrap().state.is_some()
            && s.sharing().unsent == 0
            && s.sharing().uploads == Some(0)
    });
    rig.plugin().turn_silently(42);
    for _ in 0..2 {
        assert!(
            rig.prepare_to_disconnect()
                .unwrap()
                .contains("plug-in settings")
        );
    }
    rig.until("settings shared", |s| {
        s.sharing().unsent == 0 && s.sharing().uploads == Some(0)
    });
    rig.plugin().turn_knob(42);
    assert!(
        rig.prepare_to_disconnect().is_none(),
        "the sound did not change"
    );
}

#[test]
fn shutdown_sends_the_last_plugin_settings_with_the_edit() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut rig, _server, relay) = on_server();
    let (_, slot) = rig.add_instrument("Keys");
    rig.until("instrument shared", |s| {
        s.slot_state(slot).status == crate::SlotStatus::Ready
            && s.project().slot(slot).unwrap().state.is_some()
            && s.sharing().unsent == 0
            && s.sharing().uploads == Some(0)
    });
    let first = rig.project().slot(slot).unwrap().state;
    let invite = rig.sharing().invite.clone().unwrap();
    rig.open_plugin_window(slot).unwrap();
    rig.until("the window is open", |s| s.slot_state(slot).window_is_open);
    rig.plugin().turn_silently(42);
    rig.close();
    let mut guest = Rig::without_project("Ben");
    guest.profile.set_tls_options(relay.options());
    guest.join(&invite);
    guest.until("settings edit", |s| {
        s.project()
            .slot(slot)
            .is_some_and(|slot| slot.state.is_some() && slot.state != first)
    });
    let hash = guest.project().slot(slot).unwrap().state.unwrap();
    let project = fs::read_dir(rig.folder().join("relay"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|p| p.is_dir())
        .unwrap();
    assert_eq!(
        fs::read(project.join(hash.to_string())).expect("settings file"),
        [1, 42, 1]
    );
}

#[test]
fn this_mac_obeys_the_creation_deadline_and_explains_a_timeout() {
    let mut rig = Rig::new("Anna");
    let s: &mut Session = &mut rig;
    let result = s
        .sharing
        .begin_share_with_timeout(&mut s.core, std::time::Duration::ZERO);
    result.unwrap();
    assert_eq!(s.sharing().status, SharingStatus::Connecting);
    s.tick();
    assert_eq!(
        refusal(s),
        concat!(
            "Moss could not start sharing on this ",
            crate::computer!(),
            ". Try again."
        )
    );
    assert!(s.sharing().invite.is_none());
    s.begin_share().unwrap();
    assert!(s.sharing().is_host);
    assert!(s.sharing().invite.is_none());
    rig.until("local welcome", |s| s.sharing().invite.is_some());
    let s = &rig;
    assert!(
        s.sharing()
            .invite
            .as_ref()
            .unwrap()
            .starts_with("moss://127.0.0.1:")
    );
}

/// It cannot be out of reach. Only a busy disk can keep it waiting.
#[test]
fn the_server_on_this_mac_gets_more_time_than_another() {
    let mut rig = Rig::new("Anna");
    rig.begin_share().unwrap();
    // As if the disk had needed all the time that another server gets.
    rig.sharing.creating.as_mut().unwrap().until -= super::CREATION;
    rig.until("shared", |s| s.sharing().invite.is_some());
}

#[test]
fn registering_the_waker_does_not_count_as_a_reply() {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = silent.local_addr().unwrap();
    let mut rig = Rig::new("Anna");
    rig.profile.set_tls_options(moss_sharing::TlsOptions {
        resolve: Some(("silent.test".into(), address)),
        ..Default::default()
    });
    rig.profile
        .set_server(&format!("silent.test:{}", address.port()), "")
        .unwrap();
    rig.core.store.put_bytes(b"take", "wav").unwrap();
    rig.begin_share().unwrap();
    rig.until("checked before welcome", |s| s.sharing().uploads == Some(1));
    assert_eq!(rig.sharing().status, SharingStatus::Connecting);
    rig.sharing.creating.as_mut().unwrap().until = Instant::now();
    rig.tick();
    assert!(refusal(&rig).contains("Could not reach"));
    assert!(rig.sharing.client.is_none());
    assert!(rig.sharing().invite.is_none());
}

#[test]
fn a_busy_window_cannot_create_after_slow_connection_setup() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    use std::io::{Read, Write};
    use std::time::Duration;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let relay = moss_sharing::test_relay::Relay::with_handshake_delay(
        listener.local_addr().unwrap(),
        false,
        Duration::from_millis(200),
    );
    let mut rig = Rig::new("Anna");
    rig.profile.set_tls_options(relay.options());
    rig.profile
        .set_server(&relay.address().to_string(), "")
        .unwrap();
    let s: &mut Session = &mut rig;
    s.sharing
        .begin_share_with_timeout(&mut s.core, Duration::from_secs(3))
        .unwrap();
    let deadline = s.sharing.creating.as_ref().unwrap().until;
    listener.set_nonblocking(true).unwrap();
    let mut socket = loop {
        assert!(Instant::now() < deadline);
        let Ok((mut socket, _)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(1));
            continue;
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(crate::support::LIMIT))
            .unwrap();
        let mut preface = [0; 6];
        socket.read_exact(&mut preface).unwrap();
        if &preface == b"MOSS\0\x02" {
            break socket;
        }
        // Moss first asks for a direct way. Answer like a server without one.
        assert_eq!(&preface, b"GET /.");
        let _ = socket.write_all(b"\0\0\0\x01\x0f");
    };
    // No tick to cancel the client. Ready arrives after the original budget
    // but before a fresh timeout starting at the end of TLS would expire.
    std::thread::sleep(
        deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(30),
    );
    let _ = socket.write_all(b"\0\0\0\x01\x0f");
    // Closing with the late Ready still unread can reset TCP on macOS.
    // Either way, no byte of a creation request may arrive.
    match socket.read(&mut [0; 1]) {
        Ok(0) => {}
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
            ) => {}
        other => panic!("expected the connection to close before creation, got {other:?}"),
    }
    s.tick();
    assert!(matches!(s.sharing().status, SharingStatus::Refused(_)));
    assert!(s.sharing().invite.is_none());
}

#[test]
fn a_busy_window_keeps_a_welcome_that_arrived_in_time() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    use std::time::Duration;
    let folder = crate::support::TempFolder::new("busy");
    let server = moss_sharing::Server::start(folder.path(), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    for on_time in [true, false] {
        let mut rig = Rig::new("Anna");
        rig.profile.set_tls_options(relay.options());
        rig.profile
            .set_server(&relay.address().to_string(), "")
            .unwrap();
        rig.begin_share().unwrap();
        let creation = rig.sharing.creating.as_mut().unwrap();
        let start = Instant::now();
        while creation.arrived.get().is_none() {
            assert!(start.elapsed() < crate::support::LIMIT);
            std::thread::sleep(Duration::from_millis(1));
        }
        // Put the deadline on either side of the same queued event.
        let arrived = *creation.arrived.get().unwrap();
        creation.until = if on_time {
            arrived + Duration::from_nanos(1)
        } else {
            arrived - Duration::from_nanos(1)
        };
        rig.tick();
        if on_time {
            assert_eq!(rig.sharing().status, SharingStatus::Connected);
            assert!(rig.sharing().invite.is_some());
        } else {
            assert!(matches!(rig.sharing().status, SharingStatus::Refused(_)));
            assert!(rig.sharing().invite.is_none());
            assert!(rig.sharing.client.is_none());
        }
        assert_eq!(
            rig.editor().folder().unwrap().local().invite,
            rig.sharing().invite
        );
    }
}

fn refusal(session: &Session) -> &str {
    match &session.sharing().status {
        SharingStatus::Refused(why) => why,
        other => panic!("{other:?}"),
    }
}

fn receive(session: &mut Session, number: u64, changes: &[(&Change, &[u8])]) {
    let changes = changes.iter().zip(number..).map(|((change, bytes), n)| {
        let change = moss_sharing::Change {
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

/// The editor gets the many changes that come after a long time without a connection
/// together, and nothing before its time or out of order.
#[test]
fn many_changes_wait_for_each_other() {
    let mut other = Rig::new("Ben");
    other.core.editor.take_outgoing();
    for i in 0..60 {
        let name = format!("Track {i}");
        other
            .edit(|editor| editor.add_track(TrackKind::Audio, &name, None))
            .unwrap();
    }
    let mut changes = other.core.editor.take_outgoing().into_iter();
    let mut rig = shared();
    let start = rig.editor().seen();
    let mut number = start;
    let mut hear = |rig: &mut Rig, parts: &[usize]| {
        let parts = parts.iter().map(|count| {
            let part = changes.by_ref().take(*count).map(|change| {
                number += 1;
                let sent = moss_sharing::Change {
                    id: change.id.to_bytes(),
                    author: change.author.person.to_bytes(),
                    bytes: change.to_bytes(),
                };
                (number, sent)
            });
            Event::Changes(part.collect())
        });
        let events = parts.collect();
        let session: &mut Session = rig;
        session.sharing.hear(&mut session.core, events);
        session.editor().seen() - start
    };
    assert_eq!(hear(&mut rig, &[2]), 2);
    assert_eq!(hear(&mut rig, &[20, 20]), 2);
    assert_eq!(hear(&mut rig, &[1]), 2);
    rig.sharing.waiting_until = Some(Instant::now());
    assert_eq!(hear(&mut rig, &[1]), 44);
    assert_eq!(hear(&mut rig, &[1]), 45);
    assert_eq!(rig.project().track_count(), 45);

    // Another client would ask for them again, but perhaps there is none.
    assert_eq!(hear(&mut rig, &[14, 0]), 59);
    rig.sharing.waiting_until = Some(Instant::now() + Duration::from_secs(600));
    assert_eq!(hear(&mut rig, &[1]), 59);
    rig.stop_sharing().unwrap();
    assert_eq!(rig.project().track_count(), 60);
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

#[test]
fn everybody_goes_on_after_the_owner_has_cut_what_nobody_can_read() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut a, server, relay) = on_server();
    let mut b = Rig::without_project("Ben");
    b.profile.set_tls_options(relay.options());
    b.join(&a.sharing().invite.clone().unwrap());
    until([&mut a, &mut b], "Ben is there", |[a, b]| {
        a.sharing().unsent == 0 && b.sharing().unsent == 0 && a.editor().seen() == b.editor().seen()
    });
    let seen = a.editor().seen();
    let newer = moss_sharing::Change {
        id: [7; 16],
        author: [8; 16],
        bytes: vec![99, 1, 2, 3],
    };
    b.sharing.client.as_ref().unwrap().send(newer).unwrap();
    until([&mut a, &mut b], "nobody can go on", |rigs| {
        let mut rigs = rigs.iter();
        rigs.all(|it| matches!(it.sharing().status, SharingStatus::Refused(_)))
    });
    for rig in [&mut a, &mut b] {
        assert!(refusal(rig).contains("Update Moss"), "{}", refusal(rig));
        rig.edit(|editor| editor.add_track(TrackKind::Audio, "Mine", None))
            .unwrap();
    }

    let (port, root) = (server.address().port(), a.folder().join("relay"));
    drop(server);
    let projects = fs::read_dir(&root)
        .unwrap()
        .map(|it| it.unwrap().file_name());
    let project = (projects.filter_map(|name| name.into_string().ok()))
        .find(|name| name.len() == 32)
        .unwrap();
    let mut history = moss_sharing::History::open(&root, &project).unwrap();
    let first = history.first_unreadable().unwrap();
    assert_eq!(first, Some(seen + 1));
    history.cut_before(seen + 1).unwrap();
    let _server = moss_sharing::Server::start(&root, port).unwrap();
    for rig in [&mut a, &mut b] {
        rig.begin_share().unwrap();
    }
    until([&mut a, &mut b], "both have all", |rigs| {
        let mut rigs = rigs.iter();
        rigs.all(|it| it.project().track_count() == 2 && it.sharing().unsent == 0)
    });
    assert_eq!(a.project(), b.project());
}

/// The server reads each change before it numbers it, but in its own way.
#[test]
fn a_server_takes_songs_of_all_released_versions() {
    let model = std::path::Path::new("../project-model/src/tests/fixtures");
    let own = std::path::Path::new("tests/fixtures");
    let mut songs = 0;
    for folder in [
        model.join("0.2.8"),
        model.join("0.2.10"),
        model.join("0.2.11"),
        model.join("0.2.13"),
        own.join("0.2.1"),
        own.join("0.2.13"),
        own.join("travelled/song"),
    ] {
        for file in fs::read_dir(folder).unwrap() {
            let file = file.unwrap().path();
            if file.extension().is_none_or(|it| it != "log") {
                continue;
            }
            let mut a = Rig::without_project("Anna");
            fs::create_dir_all(a.song()).unwrap();
            fs::copy(&file, a.song().join("changes.log")).unwrap();
            a.open();
            // The numbers in it are those of another server.
            let copy = a.folder().join("Copy.moss");
            a.save_as_it_is(&copy).unwrap();
            a.share().unwrap();
            let mut b = Rig::without_project("Ben");
            b.join(&a.sharing().invite.clone().unwrap());
            until([&mut a, &mut b], "both have all", |[a, b]| {
                let unsent = a.sharing().unsent + b.sharing().unsent;
                unsent == 0 && a.editor().seen() == b.editor().seen()
            });
            assert!(a.project() == b.project(), "{}", file.display());
            assert!(a.editor().seen() > 1, "{}", file.display());
            songs += 1;
        }
    }
    assert!(songs >= 22, "{songs}");
}

/// A change with the last time that every Moss still reads.
fn from_the_end_of_time() -> Change {
    let mut change = changes().swap_remove(0);
    let mut id = change.id.to_bytes();
    id[..8].copy_from_slice(&(1_u64 << 62).to_be_bytes());
    change.id = ChangeId::from_bytes(id);
    change
}

/// Then it is like any other song.
#[test]
fn a_song_with_a_change_from_the_end_of_time_can_be_shared_again() {
    let late = from_the_end_of_time();
    let mut a = Rig::new("Anna");
    a.edit(|editor| editor.add_track(TrackKind::Audio, "Zero", None))
        .unwrap();
    let number = a.editor().seen() + 1;
    a.core.editor.receive([(number, late)]).unwrap();
    let copy = a.folder().join("Copy.moss");
    a.save_as(&copy).unwrap();
    a.share().unwrap();
    let mut b = Rig::without_project("Ben");
    b.join(&a.sharing().invite.clone().unwrap());
    for name in ["Two", "Three"] {
        for rig in [&mut a, &mut b] {
            rig.edit(|editor| editor.add_track(TrackKind::Audio, name, None))
                .unwrap();
        }
    }
    until([&mut a, &mut b], "both have all", |rigs| {
        let mut rigs = rigs.iter();
        rigs.all(|it| it.project().track_count() == 6 && it.sharing().unsent == 0)
    });
    assert_eq!(a.project(), b.project());
}

/// It reaches nobody, so nobody else has to do anything about it.
#[test]
fn a_change_from_the_end_of_time_only_ends_the_sharing_of_who_sends_it() {
    let mut a = shared();
    let mut b = Rig::without_project("Ben");
    b.join(&a.sharing().invite.clone().unwrap());
    until([&mut a, &mut b], "Ben is there", |[_, b]| {
        b.sharing().unsent == 0
    });
    let late = from_the_end_of_time();
    let sent = moss_sharing::Change {
        id: late.id.to_bytes(),
        author: late.author.person.to_bytes(),
        bytes: late.to_bytes(),
    };
    b.sharing.client.as_ref().unwrap().send(sent).unwrap();
    until([&mut a, &mut b], "Ben hears why", |[_, b]| {
        matches!(b.sharing().status, SharingStatus::Refused(_))
    });
    assert!(refusal(&b).contains("Save As"), "{}", refusal(&b));
    a.edit(|editor| editor.add_track(TrackKind::Audio, "Mine", None))
        .unwrap();
    a.until("it goes on", |session| session.sharing().unsent == 0);
    assert_eq!(a.project().track_count(), 1);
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
        assert!(start.elapsed() < crate::support::LIMIT, "{answers} answers");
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
fn share_again_restarts_a_stopped_client_with_the_same_invite() {
    let mut rig = shared();
    let session: &mut Session = &mut rig;
    let event = Event::Refused {
        reason: "Cannot join".into(),
    };
    session.sharing.handle(&mut session.core, event);
    session.tick();
    assert!(session.sharing.client.is_none());
    assert!(session.sharing.retry_at.is_none());
    let invite = session.sharing().invite.clone();
    session.share().unwrap();
    assert_eq!(session.sharing().status, SharingStatus::Connecting);
    assert!(session.sharing().invite == invite);
    rig.until("connected again", |s| {
        s.sharing().status == SharingStatus::Connected
    });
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

#[test]
fn leaving_replaces_a_link_without_disclosing_the_invite() {
    let mut rig = shared();
    let private = rig.folder().join("private");
    fs::write(&private, "unchanged").unwrap();
    let former = rig.song().join("former-invitation");
    if !crate::links::symlink(&private, &former) {
        return;
    }
    rig.stop_sharing().unwrap();
    assert_eq!(fs::read(&private).unwrap(), b"unchanged");
    let meta = former.symlink_metadata().unwrap();
    assert!(meta.is_file());
    #[cfg(unix)]
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o777,
        0o600
    );
}

#[test]
fn unsaved_settings_block_new_shares() {
    let mut rig = Rig::new("Anna");
    assert!(rig.profile.set_server("incomplete", "").is_err());
    assert!(rig.share().is_err());
    assert!(rig.sharing.client.is_none());
    assert!(rig.profile.edit_server("", "").is_err());
    assert!(rig.begin_share().is_err());
    let obstacle = rig.profile.folder().join("profile.new");
    fs::create_dir(&obstacle).unwrap();
    assert!(rig.profile.set_server("", "").is_err());
    assert!(rig.begin_share().is_err());
    fs::remove_dir(obstacle).unwrap();
    rig.profile.set_server("", "").unwrap();
    rig.share().unwrap();
    rig.stop_sharing().unwrap();
    assert!(rig.profile.edit_server("", "").is_err());
    rig.share().unwrap();
}

#[test]
fn a_failed_destination_change_blocks_sharing_until_a_choice_is_saved() {
    use crate::SavedServer;
    let mut rig = Rig::new("Anna");
    let a = "a.test:443";
    let b = "b.test:443";
    let key = "ab".repeat(32);
    let obstacle = rig.profile.folder().join("profile.new");
    fs::create_dir(&obstacle).unwrap();
    assert!(
        rig.profile
            .add_server(SavedServer::parse(a, &key).unwrap())
            .is_err()
    );
    assert!(rig.profile.server_unsaved());
    assert!(rig.begin_share().is_err());
    fs::remove_dir(&obstacle).unwrap();
    rig.profile.set_server(a, &key).unwrap();
    rig.profile
        .add_server(SavedServer::parse(b, &key).unwrap())
        .unwrap();
    fs::create_dir(&obstacle).unwrap();
    assert!(
        rig.profile
            .add_server(SavedServer::parse("c.test:443", &key).unwrap())
            .is_err()
    );
    assert!(rig.profile.remove_server(b).is_err());
    assert_eq!(rig.profile.server_address(), a);
    for action in 0..6 {
        let p = &rig.profile;
        let result = match action {
            0 => p.choose_server(b),
            1 => p.edit_server(b, &key),
            2 => p.edit_server("", ""),
            3 => p.set_server("c.test:443", &key),
            4 => p.add_server(SavedServer::parse(a, &"cd".repeat(32)).unwrap()),
            _ => p.remove_server(a),
        };
        assert!(result.is_err());
        assert!(
            p.server_unsaved() && p.chosen_server().is_none(),
            "{action}"
        );
        assert!(rig.begin_share().is_err());
        assert!(rig.sharing.client.is_none());
        rig.profile.choose_server(a).unwrap();
        assert_eq!(rig.profile.server_address(), a);
    }
    fs::remove_dir(obstacle).unwrap();
    rig.profile.remove_server(a).unwrap();
    assert!(!rig.profile.server_unsaved());
}

#[test]
fn local_creation_returns_before_the_welcome_and_keeps_the_error() {
    let mut rig = Rig::new("Lee");
    let s: &mut Session = &mut rig;
    s.begin_share().unwrap();
    assert_eq!(s.sharing().status, SharingStatus::Connecting);
    s.sharing.handle(
        &mut s.core,
        Event::Disconnected {
            reason: "Disk full".into(),
        },
    );
    assert!(refusal(s).contains("Disk full"));
    assert!(s.sharing().invite.is_none());
}

#[test]
fn a_delayed_creation_welcome_cannot_list_on_the_next_connection() {
    use std::time::Duration;
    let mut rig = Rig::new("Anna");
    let folder = rig.folder().join("relay");
    let server = moss_sharing::Server::start_with_key(&folder, 0, Some([7; 32])).unwrap();
    let address = server.address();
    let link = moss_sharing::ServerLink {
        address: address.into(),
        key: [7; 32],
    };
    rig.profile.add_server(link.clone().into()).unwrap();
    rig.begin_share().unwrap();
    // Let the worker reconnect before the window processes the first welcome.
    let client = rig.sharing.client.as_ref().unwrap();
    let wait = |ready| {
        let start = Instant::now();
        while client.can_list() != ready {
            assert!(start.elapsed() < crate::support::LIMIT);
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    wait(true);
    drop(server);
    wait(false);
    let _again = moss_sharing::Server::start_with_key(&folder, address, Some(link.key)).unwrap();
    wait(true);
    rig.until("reconnected and caught up", |s| {
        s.sharing().listed.is_some()
            && s.sharing().unsent == 0
            && s.editor().unsent().next().is_none()
    });
    assert_eq!(rig.sharing().listed, Some(false));
    assert!(rig.sharing.listing_wish.is_none());
    assert!(
        moss_sharing::list_sessions(&link, &Default::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_new_share_is_listed_once_and_the_server_keeps_the_choice() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let mut owner = Rig::new("Anna");
    let server =
        moss_sharing::Server::start_with_key(owner.folder().join("relay"), 0, Some([0xab; 32]))
            .unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    let tls = relay.options();
    let link = moss_sharing::ServerLink {
        address: relay.address(),
        key: [0xab; 32],
    };
    let list = || moss_sharing::list_sessions(&link, &tls).unwrap();
    owner.profile.set_tls_options(tls.clone());
    owner.profile.add_server(link.clone().into()).unwrap();
    owner.tick();
    assert_eq!(owner.sharing().listed, Some(true));
    owner.share().unwrap();
    owner.until("server confirmed the listing", |s| {
        s.sharing.listed_on_server
    });
    let songs = list();
    assert_eq!(songs.len(), 1);
    assert_eq!(songs[0].name, "Song");
    let invite = owner.sharing().invite.clone().unwrap();
    assert!(!format!("{:?}", owner.sharing()).contains(&invite));
    let mut guest = Rig::without_project("Ben");
    guest.profile.set_tls_options(tls.clone());
    guest.join(&invite);
    guest.until("listing received", |s| s.sharing().listed == Some(true));
    assert_eq!(list()[0].people.len(), 2);
    guest.set_listed(false).unwrap();
    assert_eq!(guest.sharing().listed, Some(false));
    guest.until("invitation only confirmed", |s| {
        s.sharing.listing_wish.is_none()
    });
    owner.until("owner sees guest's choice", |s| {
        s.sharing().listed == Some(false)
    });
    assert!(list().is_empty());
    owner.close();
    owner.open();
    owner.until("old project is invitation only", |s| {
        s.sharing().listed == Some(false)
    });
    assert!(owner.sharing.listing_wish.is_none());
    assert!(list().is_empty());
    owner
        .profile
        .remove_server(&link.address.to_string())
        .unwrap();
    owner.set_listed(true).unwrap();
    guest.until("still connected after removal", |s| {
        s.sharing().listed == Some(true)
    });
    assert_eq!(list().len(), 1);
    owner.until("all changes arrived", |s| {
        s.sharing().unsent == 0 && s.sharing().uploads == Some(0)
    });
    let copy = owner.folder().join("Copy.moss");
    owner.save_as(&copy).unwrap();
    assert_eq!(owner.sharing().status, SharingStatus::NotShared);
    assert_eq!(owner.sharing().listed, None);
    assert!(Session::shared_project(&copy).is_none());
    assert_eq!(list()[0].name, "Song");
}

#[test]
fn closing_warns_until_the_server_confirms_removal_even_after_a_refusal() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let mut rig = Rig::new("Anna");
    let root = rig.folder().join("relay");
    let server = moss_sharing::Server::start_with_key(&root, 0, Some([9; 32])).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    rig.profile.set_tls_options(relay.options());
    rig.profile
        .set_server(&relay.address().to_string(), &"09".repeat(32))
        .unwrap();
    rig.share().unwrap();
    rig.until("listed and saved", |s| {
        s.sharing.listed_on_server && s.sharing().uploads == Some(0) && s.sharing().unsent == 0
    });
    let project = rig.sharing.invite.as_ref().unwrap().project;
    let obstacle = root
        .join(format!("{:032x}", u128::from_be_bytes(project)))
        .join("listing.tmp");
    fs::create_dir(&obstacle).unwrap();
    rig.set_listed(false).unwrap();
    let warning = "This project is still in the server's session list.";
    assert_eq!(rig.prepare_to_disconnect().as_deref(), Some(warning));
    rig.until("refused", |s| s.sharing().listing_error.is_some());
    assert_eq!(rig.sharing().listed, Some(true));
    assert_eq!(rig.prepare_to_disconnect().as_deref(), Some(warning));
    fs::remove_dir(obstacle).unwrap();
    let addr = server.address();
    drop(server);
    rig.until("offline", |s| {
        matches!(s.sharing().status, SharingStatus::Offline(_))
    });
    assert_eq!(rig.prepare_to_disconnect().as_deref(), Some(warning));
    let _server = moss_sharing::Server::start_with_key(&root, addr, Some([9; 32])).unwrap();
    rig.until("removed", |s| {
        !s.sharing.listed_on_server
            && s.sharing.listing_wish.is_none()
            && s.sharing().uploads == Some(0)
    });
    assert_eq!(rig.sharing().listed, Some(false));
    assert_eq!(rig.prepare_to_disconnect(), None);
}

#[test]
fn invitation_only_survives_join_resume_and_a_failed_listing() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let mut owner = Rig::new("Anna");
    let server =
        moss_sharing::Server::start_with_key(owner.folder().join("relay"), 0, Some([9; 32]))
            .unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    let link = moss_sharing::ServerLink {
        address: relay.address(),
        key: [9; 32],
    };
    owner.profile.set_tls_options(relay.options());
    owner.profile.add_server(link.clone().into()).unwrap();
    owner.set_listed(false).unwrap();
    owner.share().unwrap();
    owner.until("initial snapshot", |s| s.sharing().listed == Some(false));
    assert!(owner.sharing.listing_wish.is_none());
    let mut guest = Rig::without_project("Ben");
    guest.profile.set_tls_options(relay.options());
    guest.profile.add_server(link.clone().into()).unwrap();
    guest.join(owner.sharing().invite.as_deref().unwrap());
    guest.until("unlisted", |s| s.sharing().listed == Some(false));
    guest.stop_sharing().unwrap();
    guest.tick();
    assert_eq!(guest.sharing().listed, None);
    guest.share().unwrap();
    guest.until("unlisted again", |s| s.sharing().listed == Some(false));
    assert!(guest.sharing.listing_wish.is_none());
    let folder = owner.folder().join("relay").join(format!(
        "{:032x}",
        u128::from_be_bytes(owner.sharing.invite.as_ref().unwrap().project)
    ));
    fs::create_dir(folder.join("listing.tmp")).unwrap();
    guest.set_listed(true).unwrap();
    assert_eq!(guest.sharing().listed, Some(true));
    guest.until("failure explained", |s| s.sharing().listing_error.is_some());
    assert_eq!(guest.sharing().listed, Some(false));
    assert!(
        moss_sharing::list_sessions(&link, &relay.options())
            .unwrap()
            .is_empty()
    );
    fs::remove_dir(folder.join("listing.tmp")).unwrap();
    // Once the switch has gone back to invitation only, reconnecting must
    // not publish the project behind the user's back.
    let address = server.address();
    drop(server);
    guest.until("offline", |s| {
        matches!(s.sharing().status, SharingStatus::Offline(_))
    });
    let _again =
        moss_sharing::Server::start_with_key(owner.folder().join("relay"), address, Some([9; 32]))
            .unwrap();
    guest.until("connected again", |s| s.sharing().listed.is_some());
    guest.save().unwrap();
    guest.tick();
    guest.until("a later edit was acknowledged", |s| s.sharing().unsent == 0);
    assert!(
        moss_sharing::list_sessions(&link, &relay.options())
            .unwrap()
            .is_empty(),
        "a failed listing was retried on reconnect"
    );
    guest.set_listed(true).unwrap();
    guest.until("retry confirmed", |s| s.sharing.listed_on_server);
    assert!(guest.sharing().listing_error.is_none());
}

#[test]
fn this_mac_has_no_session_list() {
    let mut owner = shared();
    assert!(owner.sharing().listed.is_none());
    assert!(owner.set_listed(true).is_err());
    let mut guest = Rig::without_project("Ben");
    guest.join(owner.sharing().invite.as_deref().unwrap());
    guest.until("connected", |s| {
        s.sharing().status == SharingStatus::Connected
    });
    assert!(guest.sharing().listed.is_none());
}

#[test]
fn listing_names_come_from_the_folder_and_fit_between_characters() {
    let rig = Rig::without_project("Ben");
    // Windows allows one control character in a name, and no colon.
    let (whole, control, clean) = match cfg!(windows) {
        true => ("  A\u{7f}B🎻  ", "\u{7f}", "AB🎻"),
        false => ("  A:\nB🎻  ", "\t", "A:B🎻"),
    };
    for (name, expected) in [
        (whole.to_owned(), clean.to_owned()),
        (control.to_owned(), "Untitled".to_owned()),
        ("a".repeat(200), "a".repeat(128)),
        (
            format!("a{}", "🎸".repeat(40)),
            format!("a{}", "🎸".repeat(31)),
        ),
    ] {
        let session =
            Session::create(&rig.folder().join(format!("{name}.moss")), rig.setup()).unwrap();
        assert_eq!(super::listing_name(&session.core), expected);
    }
}

#[test]
fn old_loops_are_left_alone_until_the_work_of_others_is_here() {
    let mut rig = shared();
    let later = Instant::now() + Duration::from_secs(600);
    rig.sharing.heard_at = Some(later);
    let (track, _) = rig.add_instrument("Keys");
    // Taking back a trim that is older than the loop leaves its edge open, as
    // 0.2.3 did.
    let id = rig
        .edit(|e| {
            let id = e.add_midi_clip(track, 0, 4 * TICKS_PER_QUARTER, "")?;
            e.trim_right(&[(id, TICKS_PER_QUARTER)])?;
            Ok(id)
        })
        .unwrap();
    let trimmed = rig.history().last().unwrap().id;
    let agent = Agent {
        name: "Helper".into(),
        task: 1,
    };
    rig.edit(|e| {
        e.set_agent(Some(agent));
        let result = e.loop_clips(&[id], Loop::UntilNext);
        e.set_agent(None);
        result
    })
    .unwrap();
    assert_ne!(rig.history().last().unwrap().id, trimmed);
    rig.undo(UndoScope::Edits).unwrap();
    let is_open = |rig: &Rig| rig.project().clip(id).unwrap().is_open_ended;
    rig.tick();
    assert!(is_open(&rig));
    // A copy that is offline may have missed a trim.
    rig.sharing.heard_at = Instant::now().checked_sub(super::QUIET);
    rig.sharing.state.status = SharingStatus::Offline(String::new());
    rig.tick();
    assert!(is_open(&rig));
    rig.sharing.state.status = SharingStatus::Connected;
    // An answer of the server can come now, and it is quiet only later.
    rig.until("the edge is closed", |s| {
        !s.project().clip(id).unwrap().is_open_ended
    });
}

/// Moss stops after the project has left this Mac, and before the new invitation is saved.
#[test]
fn a_crash_in_the_middle_of_a_move_changes_nothing() {
    let mut anna = shared();
    let mut ben = Rig::without_project("Ben");
    let invite = anna.sharing().invite.clone().unwrap();
    ben.join(&invite);
    let agree = |anna: &mut Rig, ben: &mut Rig| {
        crate::support::until([anna, ben], "the same project", |[anna, ben]| {
            let is_done =
                |s: &Rig| s.sharing().status == SharingStatus::Connected && s.sharing().unsent == 0;
            is_done(anna)
                && is_done(ben)
                && anna.editor().document() == ben.editor().document()
                && anna.editor().seen() == ben.editor().seen()
        });
    };
    let add = |rig: &mut Rig, name: &str| {
        rig.edit(|editor| editor.add_track(TrackKind::Audio, name, None))
            .unwrap();
    };
    add(&mut ben, "Bass");
    agree(&mut anna, &mut ben);
    let (seen, steps) = (anna.editor().seen(), anna.history().len());
    anna.core.editor.leave_server().unwrap();
    assert_eq!(anna.editor().seen(), 0);
    anna.open();
    assert_eq!(anna.sharing().invite.as_ref(), Some(&invite));
    add(&mut ben, "Drums");
    add(&mut anna, "Piano");
    agree(&mut anna, &mut ben);
    assert_eq!(anna.history().len(), steps + 2, "nothing is there twice");
    assert_eq!(anna.editor().seen(), seen + 2);
    assert_eq!(anna.notices(), Vec::<String>::new());
}

/// Moss stops after the new invitation is saved, and before the server on this Mac knows.
#[test]
fn the_place_that_the_project_has_left_is_closed_at_the_next_start() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut rig, _server, _relay) = on_server();
    let local: moss_sharing::Invite = {
        let mut other = Session::create(&rig.folder().join("Other.moss"), rig.setup()).unwrap();
        let chosen = rig.profile.chosen_server();
        rig.profile.set_server("", "").unwrap();
        other.share().unwrap();
        assert!(chosen.is_some());
        other.sharing().invite.clone().unwrap().parse().unwrap()
    };
    super::invite::keep_former(rig.core.editor.folder().unwrap(), &local).unwrap();
    let place = super::local_server::folder_of(rig.profile.folder(), &local.project);
    assert!(place.join("key").exists());
    let invite = rig.sharing().invite.clone();
    rig.open();
    assert!(!place.join("key").exists(), "nobody can join there");
    assert!(place.join("changes").exists());
    assert_eq!(rig.sharing().invite, invite);
    let folder = rig.core.editor.folder().unwrap();
    assert_eq!(super::invite::left_behind(folder), None);
    rig.until("connected", |s| {
        s.sharing().status == SharingStatus::Connected
    });
}

#[test]
fn the_old_invitation_stays_until_the_new_one_can_be_synced() {
    let mut rig = Rig::new("Anna");
    let old = moss_sharing::Invite {
        address: moss_sharing::Address::Local("127.0.0.1:8443".parse().unwrap()),
        project: [1; 16],
        secret: [2; 32],
    };
    let new = moss_sharing::Invite {
        address: "relay.moss.test:8443".parse().unwrap(),
        project: [3; 16],
        secret: [4; 32],
    };
    let former_project = super::local_server::folder_of(rig.profile.folder(), &old.project);
    fs::create_dir_all(&former_project).unwrap();
    let key = former_project.join("key");
    fs::write(&key, old.secret).unwrap();

    let local = rig.song().join("local");
    let other = rig.folder().join("other");
    let session: &mut Session = &mut rig;
    let folder = session.core.editor.folder_mut().unwrap();
    super::invite::keep_former(folder, &old).unwrap();
    super::invite::remember(folder, &new).unwrap();
    // Opening the project read `local` before the new link prevents syncing it.
    fs::hard_link(&local, &other).unwrap();
    session.sharing.open(&mut session.core);
    assert!(key.exists());
    assert_eq!(
        super::invite::left_behind(session.core.editor.folder().unwrap()),
        Some(old)
    );

    fs::remove_file(other).unwrap();
    rig.open();
    assert!(!key.exists());
    assert_eq!(
        super::invite::left_behind(rig.core.editor.folder().unwrap()),
        None
    );
}

/// Anna shares from this Mac and has chosen a server. She and Ben have moved the sections at the
/// same moment. His edit has to go, and his Moss waits with that as long as he records.
fn crossed(
    records: bool,
) -> (
    Rig,
    Rig,
    moss_sharing::Server,
    moss_sharing::test_relay::Relay,
) {
    let mut anna = shared();
    let mut ben = Rig::without_project("Ben");
    ben.join(&anna.sharing().invite.clone().unwrap());
    let (track, _) = ben.add_instrument("Keys");
    let parts = anna.edit(|e| {
        let names = ["Intro", "Verse", "Chorus"];
        (names.iter())
            .map(|name| e.add_song_section(name, 4 * TICKS_PER_QUARTER))
            .collect::<Result<Vec<_>, _>>()
    });
    let parts = parts.unwrap();
    crate::support::until([&mut anna, &mut ben], "the same", |[anna, ben]| {
        anna.sharing().unsent == 0
            && ben.sharing().unsent == 0
            && anna.editor().document() == ben.editor().document()
    });
    let server = moss_sharing::Server::start(anna.folder().join("relay"), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    anna.profile.set_tls_options(relay.options());
    (anna.profile)
        .set_server(&relay.address().to_string(), "")
        .unwrap();

    if records {
        ben.core.preferences.count_in_bars = 0;
        ben.select_track(Some(track));
        ben.record().unwrap();
    } else {
        ben.core.transport.recording = true;
    }
    anna.edit(|e| e.move_song_sections(&[parts[2]], Some(parts[0])))
        .unwrap();
    anna.until("the server has hers", |s| s.sharing().unsent == 0);
    ben.edit(|e| e.move_song_sections(&[parts[0]], None))
        .unwrap();
    crate::support::until([&mut anna, &mut ben], "both are there", |[anna, ben]| {
        ben.sharing().unsent == 0 && anna.editor().seen() == ben.editor().seen()
    });
    (anna, ben, server, relay)
}

/// Ben's Moss has taken his edit back, and Anna has everything.
fn settled() -> (
    Rig,
    Rig,
    moss_sharing::Server,
    moss_sharing::test_relay::Relay,
) {
    let (mut anna, mut ben, server, relay) = crossed(false);
    ben.core.transport.recording = false;
    crate::support::until([&mut anna, &mut ben], "settled", |[anna, ben]| {
        anna.editor().awaited().is_empty()
            && anna.editor().document() == ben.editor().document()
            && ben.sharing().unsent == 0
            && anna.files_missing_to_move() == Some(0)
    });
    (anna, ben, server, relay)
}

fn order(session: &Session) -> Vec<String> {
    let sections = session.project().song_sections().iter();
    sections.map(|section| section.name.clone()).collect()
}

#[test]
fn a_refused_move_names_the_built_in_main() {
    let mut rig = Rig::new("Ben");
    rig.core.editor.new_alternative("Slow").unwrap();
    let ben = rig.editor().me();
    assert_eq!(
        still_crossed_in(&rig.core, ChangeId::MAIN, ben),
        "Ben is recording, and has made an edit in Main that does not fit together \
         with another one. Wait until they stop, and try again."
    );
}

#[test]
fn a_refused_move_keeps_an_alternative_named_main() {
    let mut rig = Rig::new("Ben");
    let main = rig.core.editor.new_alternative("Main").unwrap();
    rig.core.editor.open_alternative(ChangeId::MAIN).unwrap();
    let ben = rig.editor().me();
    assert_eq!(
        still_crossed_in(&rig.core, main, ben),
        "Ben is recording, and has made an edit in “Main” that does not fit together \
         with another one. Wait until they stop, and try again."
    );
}

/// Only Ben's Moss can take back what he has done, and it waits until he has recorded.
#[test]
fn a_project_does_not_move_before_crossed_edits_are_sorted_out() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    #[derive(Clone, Copy, PartialEq)]
    enum Ben {
        Records,
        Leaves,
        DoesNothing,
    }
    for what in [Ben::Records, Ben::Leaves, Ben::DoesNothing] {
        let (mut anna, mut ben, _server, _relay) = crossed(what == Ben::Records);
        anna.move_to_server(false, 0).unwrap();
        for _ in 0..100 {
            anna.tick();
            ben.tick();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(anna.sharing().moving && anna.sharing().is_host, "it waits");
        match what {
            Ben::Records => {
                anna.sharing.moving.as_mut().unwrap().until = Instant::now();
                anna.until("it stays", |s| !s.sharing().moving);
                let reason = anna.sharing().not_moved.clone().unwrap();
                assert!(reason.contains("recording"), "{reason}");
                anna.move_to_server(false, 0).unwrap();
                ben.cancel_recording();
                crate::support::until([&mut anna, &mut ben], "moved", |[anna, _]| {
                    !anna.sharing().moving
                });
                assert_eq!(order(&anna), ["Chorus", "Intro", "Verse"]);
            }
            // What his Moss takes back later stays with him, so it is of no use to wait until it
            // is late.
            Ben::Leaves => {
                ben.close();
                anna.sharing.moving.as_mut().unwrap().until += 2 * crate::support::LIMIT;
                anna.until("moved without him", |s| !s.sharing().moving);
            }
            // It would have done so by now.
            Ben::DoesNothing => {
                anna.sharing.moving.as_mut().unwrap().until = Instant::now();
                anna.until("moved", |s| !s.sharing().moving);
            }
        }
        assert_eq!(anna.sharing().not_moved, None);
        assert!(!anna.sharing().is_host);
    }
}

/// After the start, nobody is online before the others have tried again.
#[test]
fn a_move_right_after_opening_waits_for_who_still_records() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut anna, mut ben, _server, relay) = crossed(true);
    let him = ben.editor().me();
    let key = 60;
    ben.play_live(LiveEvent::NoteOn { key, velocity: 90 });
    crate::support::until([&mut anna, &mut ben], "she knows it all", |[anna, _]| {
        anna.sharing.people.is_recording(him) && anna.files_missing_to_move() == Some(0)
    });
    anna.open();
    assert_eq!(anna.editor().awaited(), [him].into());
    anna.move_to_server(false, 0).unwrap();
    // However slow this computer is, Ben is back in time, and then it is not late.
    let sharing = &mut anna.sharing;
    *sharing.back_at.as_mut().unwrap() += crate::support::LIMIT;
    sharing.moving.as_mut().unwrap().until += 2 * crate::support::LIMIT;
    let waits = |anna: &Session| anna.sharing().moving && anna.sharing().is_host;
    // He says so in his greeting. His window has not done anything yet.
    anna.until("Ben is back", |anna| {
        assert!(waits(anna), "it has moved at once");
        anna.sharing.people.is_recording(him)
    });
    anna.sharing.back_at = Some(Instant::now());
    let start = Instant::now();
    crate::support::until([&mut anna, &mut ben], "he records", |[anna, _]| {
        assert!(waits(anna), "it has moved");
        start.elapsed() > Duration::from_millis(500)
    });
    ben.play_live(LiveEvent::NoteOff { key });
    ben.stop();
    crate::support::until([&mut anna, &mut ben], "moved", |[anna, _]| {
        !anna.sharing().moving
    });
    assert_eq!(anna.sharing().not_moved, None);
    assert!(!anna.sharing().is_host);
    assert_eq!(order(&ben), ["Chorus", "Intro", "Verse"]);

    // The server has all of it, also for somebody new.
    anna.until("sent", |s| s.sharing().unsent == 0);
    anna.open();
    let mut cleo = Rig::without_project("Cleo");
    cleo.profile.set_tls_options(relay.options());
    cleo.join(&anna.sharing().invite.clone().unwrap());
    crate::support::until([&mut anna, &mut cleo], "the same", |[anna, cleo]| {
        anna.editor().document() == cleo.editor().document()
    });
    assert_eq!(order(&cleo), ["Chorus", "Intro", "Verse"]);
    let takes = cleo.project().clips().map(|clip| clip.source);
    let notes: Vec<_> = takes.map(|it| cleo.project().notes(it).len()).collect();
    assert_eq!(notes, [1], "his recording");
}

/// Her copy cannot know of it before he is back.
#[test]
fn a_move_right_after_opening_takes_along_what_was_done_meanwhile() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut anna, mut ben, _server, _relay) = settled();
    anna.close();
    works_alone(&mut ben);
    // Until then he has tried a few times, and waits longer before the next time.
    let closed = Instant::now();
    ben.until("a moment", |_| {
        closed.elapsed() > Duration::from_millis(700)
    });
    anna.open();
    anna.move_to_server(false, 0).unwrap();
    crate::support::until([&mut anna, &mut ben], "moved", |[anna, _]| {
        !anna.sharing().moving
    });
    assert_moved_with_his_work(&anna);
}

/// The first one has closed the project for a moment, so Ben has to come back here, too.
#[test]
fn a_second_try_takes_along_what_was_done_during_the_first() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut anna, mut ben, server, relay) = settled();
    // With this, the server on Anna's Mac runs all the time.
    let mut other = Session::create(&anna.folder().join("Other.moss"), anna.setup()).unwrap();
    anna.profile.set_server("", "").unwrap();
    other.share().unwrap();
    (anna.profile)
        .set_server(&relay.address().to_string(), "")
        .unwrap();
    let port = server.address().port();
    drop(server);
    anna.move_to_server(false, 0).unwrap();
    anna.until("closed here", |s| !s.sharing().is_host);
    works_alone(&mut ben);
    anna.until("it stays", |s| s.sharing().not_moved.is_some());
    assert!(anna.sharing.back_at.is_some());

    let _server = moss_sharing::Server::start(anna.folder().join("relay"), port).unwrap();
    anna.move_to_server(false, 0).unwrap();
    crate::support::until([&mut anna, &mut ben], "moved", |[anna, _]| {
        !anna.sharing().moving
    });
    assert_moved_with_his_work(&anna);
}

fn works_alone(ben: &mut Rig) {
    ben.until("alone", |s| {
        matches!(s.sharing().status, SharingStatus::Offline(_))
    });
    ben.edit(|e| e.add_track(TrackKind::Audio, "Meanwhile", None))
        .unwrap();
}

fn assert_moved_with_his_work(anna: &Session) {
    assert_eq!(anna.sharing().not_moved, None);
    assert!(!anna.sharing().is_host);
    let tracks = anna.project().tracks_in_order();
    let names: Vec<_> = tracks.iter().map(|track| track.name.as_str()).collect();
    assert!(names.contains(&"Meanwhile"), "{names:?}");
}

/// Ben has quit before his Moss has taken his edit back, and does not come.
#[test]
fn a_project_that_is_not_shared_any_more_does_not_come_back_to_this_mac() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut anna, mut ben, server, _relay) = crossed(false);
    crate::support::until([&mut anna, &mut ben], "she knows it all", |[anna, _]| {
        anna.files_missing_to_move() == Some(0)
    });
    ben.close();
    anna.stop_sharing().unwrap();
    assert_eq!(anna.editor().awaited().len(), 1);
    drop(server);
    anna.begin_share().unwrap();
    anna.until("the server does not answer", |s| {
        assert!(!s.sharing().is_host, "shared on this Mac again");
        matches!(s.sharing().status, SharingStatus::Refused(_))
    });
    anna.open();
    assert_eq!(anna.sharing().status, SharingStatus::NotShared);
}

/// Behind the dialog of a plug-in, for example.
#[test]
fn a_window_that_has_stood_still_hears_who_is_back_before_the_project_moves() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (mut anna, mut ben, _server, _relay) = crossed(true);
    crate::support::until([&mut anna, &mut ben], "she knows it all", |[anna, _]| {
        anna.files_missing_to_move() == Some(0)
    });
    anna.open();
    anna.until("connected", |s| {
        s.sharing().status == SharingStatus::Connected
    });
    anna.move_to_server(false, 0).unwrap();
    anna.tick();
    ben.until("back", |s| s.sharing().status == SharingStatus::Connected);
    // Ten seconds later.
    std::thread::sleep(super::LOOKING);
    anna.sharing.back_at = Some(Instant::now());
    anna.sharing.moving.as_mut().unwrap().until = Instant::now();
    anna.until("it is late", |s| !s.sharing().moving);
    assert!(anna.sharing().is_host, "it has moved without his recording");
    let reason = anna.sharing().not_moved.clone().unwrap();
    assert!(reason.contains("who is recording"), "{reason}");
}

#[test]
fn a_move_takes_along_edits_that_arrive_at_the_deadline() {
    if !test_relay::available() {
        return;
    }
    for already_collecting in [false, true] {
        let mut anna = shared();
        let mut ben = Rig::without_project("Ben");
        ben.join(&anna.sharing().invite.clone().unwrap());
        until(
            [&mut anna, &mut ben],
            "both have the same song",
            |[anna, ben]| {
                ben.sharing().status == SharingStatus::Connected
                    && ben.sharing().unsent == 0
                    && anna.editor().seen() == ben.editor().seen()
                    && anna.editor().document() == ben.editor().document()
            },
        );
        let (_server, _relay) = move_destination(&anna, None);

        let seen = anna.editor().seen();
        ben.edit(|e| e.add_track(TrackKind::Audio, "Meanwhile", None))
            .unwrap();
        ben.until("the local server has Ben's edit", |s| {
            s.editor().seen() > seen
        });

        let mut incoming = Vec::new();
        assert!(crate::support::attempts().any(|()| {
            let events = anna.sharing.client.as_ref().unwrap().poll();
            let arrived = events.iter().any(|event| match event {
                Event::Changes(changes) => changes.iter().any(|(number, _)| *number > seen),
                _ => false,
            });
            incoming.extend(events);
            if !arrived {
                std::thread::sleep(Duration::from_millis(1));
            }
            arrived
        }));
        let session: &mut Session = &mut anna;
        if already_collecting {
            session.sharing.waiting_until = Some(Instant::now() + 2 * crate::support::LIMIT);
            session
                .sharing
                .hear(&mut session.core, std::mem::take(&mut incoming));
            assert!(!session.sharing.waiting.is_empty());
        }
        assert_eq!(session.editor().seen(), seen);

        session.move_to_server(false, 0).unwrap();
        session.sharing.moving.as_mut().unwrap().until = Instant::now();
        session.tick();
        assert_eq!(session.sharing().not_moved, None);
        if already_collecting {
            assert!(session.editor().seen() > seen);
        } else {
            assert!(session.sharing.creating.is_none());
            assert_eq!(session.editor().seen(), seen);
            // Deliver the numbered edit just as the move gets its last look.
            session.sharing.hear(&mut session.core, incoming);
            session.sharing.moving.as_mut().unwrap().look_at = Instant::now();
            session.tick();
            assert_eq!(session.sharing().not_moved, None);
        }
        anna.until("it moves", |s| !s.sharing().moving);
        assert_moved_with_his_work(&anna);
    }
}

#[test]
fn a_move_after_opening_does_not_wait_when_the_local_server_kept_running() {
    if !test_relay::available() {
        return;
    }
    let mut anna = shared();
    let mut other = Session::create(&anna.folder().join("Other.moss"), anna.setup()).unwrap();
    other.share().unwrap();
    anna.open();
    assert!(anna.sharing.back_at.is_none());

    let (_server, _relay) = move_destination(&anna, None);
    anna.move_to_server(false, 0).unwrap();
    anna.until("it moves", |s| !s.sharing().moving);
    assert_eq!(anna.sharing().not_moved, None);
    assert!(!anna.sharing().is_host);
    other.tick();
    assert_eq!(other.sharing().status, SharingStatus::Connected);
}

fn move_destination(rig: &Rig, key: Option<[u8; 32]>) -> (moss_sharing::Server, Relay) {
    let server = moss_sharing::Server::start_with_limits(
        rig.folder().join("destination"),
        0,
        key,
        u64::MAX,
        0,
    )
    .unwrap();
    let relay = Relay::start(server.address(), false);
    rig.profile.set_tls_options(relay.options());
    // A keyed destination refuses creation before Welcome.
    rig.profile
        .set_server(&relay.address().to_string(), "")
        .unwrap();
    (server, relay)
}

/// A server can close the connection and then refuse it, within one tick.
#[test]
fn what_a_server_says_after_it_has_failed_does_not_end_the_sharing_on_this_mac() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let mut rig = shared();
    let invite = rig.sharing().invite.clone();
    let server = moss_sharing::Server::start(rig.folder().join("relay"), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    rig.profile.set_tls_options(relay.options());
    rig.profile
        .set_server(&relay.address().to_string(), "")
        .unwrap();
    // It is damaged, so it never arrives. She goes without it.
    let project = rig.sharing.invite.as_ref().unwrap().project;
    let place = super::local_server::folder_of(rig.profile.folder(), &project);
    fs::write(place.join("ab".repeat(32)), "not this").unwrap();
    rig.move_to_server(false, 1).unwrap();
    rig.until("connecting to the destination", |s| {
        s.sharing.creating.is_some()
    });
    let session: &mut Session = &mut rig;
    let reason = |text: &str| text.to_owned();
    let events = vec![
        Event::Refused {
            reason: reason("Full."),
        },
        Event::Disconnected {
            reason: reason("Gone."),
        },
        Event::Refused {
            reason: reason("Not valid."),
        },
    ];
    session.sharing.hear(&mut session.core, events);
    let state = session.sharing();
    assert_eq!(state.not_moved.as_deref(), Some("Full."));
    assert_eq!(state.status, SharingStatus::Connecting);
    assert!(!state.moving);
    let missing = session.files_missing_to_move();
    assert_eq!(missing, Some(1), "the next question says so, too");
    rig.until("shared here as before", |s| {
        s.sharing().status == SharingStatus::Connected
    });
    assert_eq!(rig.sharing().invite, invite);
}

fn stopped_with_an_edit_on_the_server() -> (Rig, Session, moss_sharing::Invite) {
    let mut anna = shared();
    let old = anna.sharing().invite.clone().unwrap();
    let mut ben = Rig::without_project("Ben");
    ben.join(&old);
    until(
        [&mut anna, &mut ben],
        "both have the same song",
        |[anna, ben]| {
            ben.sharing().status == SharingStatus::Connected
                && ben.sharing().unsent == 0
                && anna.editor().seen() == ben.editor().seen()
                && anna.editor().document() == ben.editor().document()
        },
    );
    let mut other = Session::create(&anna.folder().join("Other.moss"), anna.setup()).unwrap();
    other.share().unwrap();

    let seen = anna.editor().seen();
    ben.edit(|e| e.add_track(TrackKind::Audio, "Bass", None))
        .unwrap();
    ben.until("the local server has Ben's edit", |ben| {
        ben.editor().seen() > seen && ben.sharing().unsent == 0
    });
    anna.stop_sharing().unwrap();
    assert_eq!(anna.editor().seen(), seen);
    (anna, other, old.parse().unwrap())
}

#[test]
fn a_failed_move_keeps_a_stopped_project_closed_after_it_catches_up() {
    if !test_relay::available() {
        return;
    }
    let (mut anna, mut other, old) = stopped_with_an_edit_on_the_server();
    let (_server, _relay) = move_destination(&anna, Some([7; 32]));
    anna.begin_share().unwrap();
    assert!(anna.sharing().is_host && anna.sharing().moving);
    anna.sharing.back_at = None;
    anna.until("the destination has refused creation", |anna| {
        matches!(anna.sharing().status, SharingStatus::Refused(_))
    });
    assert!(refusal(&anna).contains("server key"));
    assert!(
        anna.project()
            .tracks_in_order()
            .iter()
            .any(|track| track.name == "Bass")
    );
    assert!(old.check(&Default::default()).is_err());
    other.tick();
    assert_eq!(other.sharing().status, SharingStatus::Connected);

    anna.profile.choose_server("").unwrap();
    anna.share().unwrap();
    anna.until("Anna shares here again", |anna| {
        anna.sharing().status == SharingStatus::Connected
    });
    let resumed: moss_sharing::Invite = anna.sharing().invite.as_ref().unwrap().parse().unwrap();
    assert!(resumed == old, "another invitation");
    assert!(old.check(&Default::default()).is_ok());
}

#[test]
fn changing_the_destination_during_catch_up_keeps_the_project_stopped() {
    if !test_relay::available() {
        return;
    }
    let (mut anna, _other, old) = stopped_with_an_edit_on_the_server();
    let (_server, _relay) = move_destination(&anna, Some([7; 32]));
    anna.begin_share().unwrap();
    assert!(anna.sharing().is_host && anna.sharing().moving);
    anna.profile.choose_server("").unwrap();
    anna.tick();
    assert_eq!(refusal(&anna), super::OTHER_SERVER);
    assert!(old.check(&Default::default()).is_err());
}

#[test]
fn closing_during_catch_up_for_a_move_keeps_the_project_stopped() {
    if !test_relay::available() {
        return;
    }
    let (mut anna, _other, old) = stopped_with_an_edit_on_the_server();
    let (_server, _relay) = move_destination(&anna, Some([7; 32]));
    anna.begin_share().unwrap();
    assert!(anna.sharing().is_host && anna.sharing().moving);
    anna.close();
    anna.open();
    assert_eq!(anna.sharing().status, SharingStatus::NotShared);
    assert!(old.check(&Default::default()).is_err());
}
