//! File > Project Alternatives: the two dialogs, and what is in the way of a switch.

use moss_project_model::{Alternative, Change, ChangeId};

use super::*;
use crate::commands::{EditAlternatives, NewAlternative, OpenAlternative};

/// A song with an empty audio track and these alternatives. The last one is open.
fn song<'a>(names: &[&str], cx: &'a mut TestAppContext) -> Rig<'a> {
    let parts = support::Rig::without_project("window");
    let mut session = Session::create(&parts.song(), parts.setup()).unwrap();
    let voice = |e: &mut moss_project_model::Editor| e.add_track(TrackKind::Audio, "Voice", None);
    session.edit(voice).unwrap();
    for name in names {
        session.new_alternative(name).unwrap();
    }
    let mut r = Rig::with(session, parts, cx);
    r.tick();
    r
}

impl Rig<'_> {
    fn alternatives(&self) -> Vec<Alternative> {
        let editor = |w: &Workspace| w.session().editor().alternatives();
        self.document.read_with(self.cx, |w, _| editor(w))
    }

    fn shown_names(&self) -> Vec<String> {
        let there = self.alternatives().into_iter().filter(|it| !it.is_gone);
        there.map(|it| it.name).collect()
    }

    fn open_name(&self) -> String {
        (self.document).read_with(self.cx, |w, _| w.session().editor().alternative_name())
    }

    fn open_alternative(&mut self, id: ChangeId) {
        self.cx.dispatch_action(OpenAlternative { id });
        self.frames();
    }

    /// What the window says at its top, once.
    fn told(&mut self) -> Option<String> {
        let told = (self.document).read_with(self.cx, |w, _| w.notices.banner().cloned());
        self.document.update(self.cx, Workspace::dismiss_notice);
        told.map(|notice| notice.text.to_string())
    }

    fn type_keys(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.frames();
    }
}

#[gpui::test]
fn return_is_enough_for_a_new_one_and_a_wrong_name_is_refused_with_the_reason(
    cx: &mut TestAppContext,
) {
    let mut r = song(&[], cx);
    for made in 1..=2 {
        r.cx.dispatch_action(NewAlternative);
        r.type_keys("enter");
        assert!(!r.is_shown("new-alternative"));
        assert_eq!(r.open_name(), format!("Alternative {made}"));
    }
    let names = ["Main", "Alternative 1", "Alternative 2"];
    assert_eq!(r.shown_names(), names);

    r.cx.dispatch_action(NewAlternative);
    let too_long = "a".repeat(129);
    for wrong in ["", "  ", &too_long, "Main", "Alternative 1"] {
        r.type_keys("cmd-a backspace");
        r.cx.simulate_input(wrong);
        r.frames();
        assert!(!r.is_shown("alternative-problem"), "{wrong}");
        r.type_keys("enter");
        assert!(r.is_shown("alternative-problem"), "{wrong}");
    }
    r.type_keys("escape");
    assert!(!r.is_shown("new-alternative"));
    assert_eq!(r.shown_names(), names);
}

#[gpui::test]
fn a_name_is_typed_in_its_row_until_return_or_escape(cx: &mut TestAppContext) {
    let mut r = song(&["Slow", "Short"], cx);
    r.cx.dispatch_action(EditAlternatives);
    r.click_and_draw("alternative-1");
    r.click_and_draw("alternative-rename");
    // A click into the name only moves the cursor.
    r.click_and_draw("alternative-name");
    r.type_keys("cmd-a");
    r.cx.simulate_input("Main");
    r.type_keys("enter");
    assert!(r.is_shown("alternative-problem"));
    r.type_keys("escape");
    assert!(!r.is_shown("alternative-name"));
    assert!(!r.is_shown("alternative-problem"), "it was about that name");
    assert_eq!(r.shown_names(), ["Main", "Slow", "Short"]);

    // Once more on the button changes nothing.
    r.click_and_draw("alternative-rename");
    r.type_keys("cmd-a");
    r.cx.simulate_input("Slower");
    r.click_and_draw("alternative-rename");
    r.type_keys("enter");
    assert!(!r.is_shown("alternative-name"));
    assert_eq!(r.shown_names(), ["Main", "Slower", "Short"]);
    // The list has the keys again.
    r.type_keys("up");
    r.type_keys("escape");
    assert!(!r.is_shown("edit-alternatives"));
}

#[gpui::test]
fn done_keeps_a_name_that_is_typed(cx: &mut TestAppContext) {
    let mut r = song(&["Slow"], cx);
    r.cx.dispatch_action(EditAlternatives);
    r.frames();
    r.click_and_draw("alternative-rename");
    for (name, is_shown) in [("Main", true), ("Slower", false)] {
        r.type_keys("cmd-a");
        r.cx.simulate_input(name);
        r.click_and_draw("alternatives-done");
        assert_eq!(r.is_shown("edit-alternatives"), is_shown, "{name}");
    }
    assert_eq!(r.shown_names(), ["Main", "Slower"]);
}

#[gpui::test]
fn deleting_ends_what_is_typed_and_gives_the_keys_back_to_the_list(cx: &mut TestAppContext) {
    let mut r = song(&["Slow", "Short"], cx);
    r.cx.dispatch_action(EditAlternatives);
    r.click_and_draw("alternative-1");
    r.click_and_draw("alternative-rename");
    r.click_and_draw("alternative-delete");
    assert!(!r.is_shown("alternative-name"));
    assert_eq!(r.shown_names(), ["Main", "Short"]);
    r.type_keys("escape");
    assert!(!r.is_shown("edit-alternatives"));
    assert_eq!(r.alternatives()[1].name, "Slow");
}

#[gpui::test]
fn the_selected_one_stays_in_sight(cx: &mut TestAppContext) {
    let names: Vec<_> = (1..=12).map(|n| format!("Take {n}")).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let mut r = song(&names, cx);
    r.cx.dispatch_action(EditAlternatives);
    r.frames();
    let is_in_sight = |r: &mut Rig, row| {
        let list = r.cx.debug_bounds("alternative-rows").unwrap();
        let row = r.cx.debug_bounds(row).unwrap();
        row.top() >= list.top() && row.bottom() <= list.bottom()
    };
    assert!(is_in_sight(&mut r, "alternative-12"), "the open one");
    assert!(!is_in_sight(&mut r, "alternative-0"));
    for _ in names {
        r.type_keys("up");
    }
    assert!(is_in_sight(&mut r, "alternative-0"));
}

/// The menu of the Mac stays there while a dialog is open.
#[gpui::test]
fn no_other_one_opens_behind_a_dialog(cx: &mut TestAppContext) {
    let mut r = song(&["Slow"], cx);
    r.cx.dispatch_action(EditAlternatives);
    r.frames();
    r.open_alternative(ChangeId::MAIN);
    assert_eq!(r.open_name(), "Slow");
    r.type_keys("escape");
    r.open_alternative(ChangeId::MAIN);
    assert_eq!(r.open_name(), "Main");
}

/// Otherwise somebody sets up a server first, and hears afterwards that it was in vain.
#[gpui::test]
fn the_share_dialog_only_says_that_alternatives_cannot_be_shared(cx: &mut TestAppContext) {
    for (names, can_share) in [(&["Slow"][..], false), (&[], true)] {
        let mut r = song(names, cx);
        let windows = r.cx.windows().len();
        let shell = r.shell.clone();
        (r.cx).update(|window, cx| shell.update(cx, |it, cx| it.open_share(window, cx)));
        r.tick();
        assert_eq!(r.cx.windows().len() > windows, can_share, "the settings");
        assert_eq!(r.is_shown("cannot-share"), !can_share);
        for id in ["share", "choose-server"] {
            assert_eq!(r.is_shown(id), can_share, "{id}");
        }
        assert!(r.is_shown("share-join"));
    }
}

/// A share that has failed leaves the song as it was, so it can get alternatives.
#[gpui::test]
fn the_share_dialog_says_it_also_after_a_share_that_failed(cx: &mut TestAppContext) {
    let mut r = song(&[], cx);
    let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = nobody.local_addr().unwrap();
    drop(nobody);
    r.parts.profile.set_tls_options(moss_sharing::TlsOptions {
        resolve: Some(("nobody.test".into(), address)),
        ..Default::default()
    });
    (r.parts.profile)
        .set_server("nobody.test:8443", "")
        .unwrap();
    let share = |w: &mut Workspace| w.session_mut().begin_share().unwrap();
    r.document.update(r.cx, |w, _| share(w));
    let start = std::time::Instant::now();
    let is_refused = |w: &Workspace| {
        let status = &w.session().sharing().status;
        matches!(status, moss_project_session::SharingStatus::Refused(_))
    };
    while !r.document.read_with(r.cx, |w, _| is_refused(w)) {
        assert!(start.elapsed() < support::LIMIT);
        r.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    let shell = r.shell.clone();
    (r.cx).update(|window, cx| shell.update(cx, |it, cx| it.open_share(window, cx)));
    for can_share in [true, false] {
        if !can_share {
            let make = |w: &mut Workspace| w.session_mut().new_alternative("Slow").map(|_| ());
            r.document.update(r.cx, |w, _| make(w)).unwrap();
        }
        r.tick();
        assert_eq!(r.is_shown("cannot-share"), !can_share);
        assert_eq!(r.is_shown("share"), can_share);
    }
}

/// The menu shows New Alternative in grey, and cannot say why.
#[gpui::test]
fn the_list_of_a_shared_song_says_why_there_is_only_main(cx: &mut TestAppContext) {
    let mut r = song(&[], cx);
    for is_shared in [false, true] {
        if is_shared {
            let share = |w: &mut Workspace| w.session_mut().begin_share().unwrap();
            r.document.update(r.cx, |w, _| share(w));
        }
        r.cx.dispatch_action(EditAlternatives);
        r.frames();
        assert_eq!(r.is_shown("alternatives-hint"), is_shared);
        r.type_keys("escape");
    }
}

#[gpui::test]
fn whoever_records_hears_why_no_other_one_can_be_opened(cx: &mut TestAppContext) {
    let mut r = song(&["Slow"], cx);
    let recording = "Stop recording first";
    r.document
        .update(r.cx, |w, _| w.session_mut().use_offline_input(1));
    r.press("r", false);
    r.tick();
    assert!(r.transport().recording);
    r.open_alternative(ChangeId::MAIN);
    let told = r.told().unwrap();
    assert!(told.starts_with(recording), "{told}");
    r.cx.dispatch_action(NewAlternative);
    r.frames();
    assert!(!r.is_shown("new-alternative"));
    let told = r.told().unwrap();
    assert!(told.starts_with(recording), "{told}");
    assert_eq!(r.open_name(), "Slow");
    assert!(r.transport().recording);

    r.press("cmd-.", false);
    r.tick();
    r.open_alternative(ChangeId::MAIN);
    assert_eq!((r.told(), r.open_name()), (None, "Main".into()));
}

/// Moss would put it into the alternative that is open when it is recovered.
#[gpui::test]
fn an_interrupted_recording_is_offered_before_another_one_opens(cx: &mut TestAppContext) {
    let mut parts = support::Rig::new("window");
    let (keys, _) = parts.add_instrument("Keys");
    parts.new_alternative("Slow").unwrap();
    parts.select_track(Some(keys));
    parts.record().unwrap();
    parts.play_for(Duration::from_secs(6));
    let (key, velocity) = (64, 100);
    for message in [
        moss_midi_input::Message::NoteOn { key, velocity },
        moss_midi_input::Message::NoteOff { key, velocity },
    ] {
        parts.keyboards.inject(moss_project_session::MidiEvent {
            source: 1,
            host_time: parts.host_time(),
            channel: 0,
            message,
        });
        parts.play_for(Duration::from_secs(1));
    }
    let files = std::fs::read_dir(parts.song().join("unfinished")).unwrap();
    let mut files = files.map(|it| it.unwrap().path());
    let notes = files.find(|it| it.extension().is_some_and(|it| it == "notes"));
    let notes = notes.unwrap();
    let written = std::fs::read(&notes).unwrap();
    parts.cancel_recording();
    parts.close();
    // As if Moss had stopped in the middle of it.
    std::fs::write(&notes, written).unwrap();
    let (session, _) = Session::open(&parts.song(), parts.setup()).unwrap();
    assert_eq!(session.interrupted_recordings().len(), 1);
    let mut r = Rig::with(session, parts, cx);
    r.tick();
    r.cx.simulate_prompt_answer("Later");
    r.frames();

    r.open_alternative(ChangeId::MAIN);
    let told = r.told().unwrap();
    assert!(told.starts_with("Moss has found a recording"), "{told}");
    r.cx.simulate_prompt_answer("Later");
    r.frames();
    r.cx.dispatch_action(NewAlternative);
    r.frames();
    assert!(!r.is_shown("new-alternative"));
    r.told().unwrap();
    r.cx.simulate_prompt_answer("Discard");
    r.frames();
    r.open_alternative(ChangeId::MAIN);
    assert_eq!((r.told(), r.open_name()), (None, "Main".into()));
}

/// `mine` was made in an alternative. The same from somebody else, whose Moss is newer.
fn from_a_newer_moss(mine: &Change) -> Change {
    let mut bytes = mine.to_bytes();
    // The real change is packed into it, and begins with the same format and date.
    let inside = bytes.windows(8).rposition(|it| *it == bytes[..8]).unwrap();
    assert_ne!(inside, 0);
    bytes[inside] = 99;
    let mut newer = Change::from_bytes(&bytes).unwrap();
    let ben = moss_project_model::Person {
        id: moss_project_model::PersonId::from_raw(77),
        name: "Ben".into(),
        colour: None,
    };
    let clock = moss_project_model::Clock::system();
    let mut ben = moss_project_model::Editor::with_session(ben, 77, clock);
    ben.add_track(TrackKind::Audio, "Vocals", None).unwrap();
    newer.id = ben.take_outgoing().last().unwrap().id;
    newer
}

#[gpui::test]
fn one_that_a_newer_moss_has_edited_can_be_left_but_not_edited(cx: &mut TestAppContext) {
    let mut r = song(&["Slow"], cx);
    let slow = r.alternatives()[1].id;
    let rename = |r: &mut Rig, name: &str| {
        let track = r.project(|p| p.tracks_in_order()[0].id);
        r.document.update(r.cx, |w, cx| {
            w.change(cx, |s| s.edit(|e| e.rename_track(track, name)));
        });
        r.tick();
        r.told()
    };
    assert_eq!(rename(&mut r, "Lead"), None);
    let last = r.document.read_with(r.cx, |w, _| {
        let last = w.session().editor().unsent().last();
        from_a_newer_moss(last.unwrap())
    });
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.receive([(100_000, last)])).unwrap();
    });
    r.tick();
    assert!(r.alternatives()[1].needs_update);

    let newer = "newer version of Moss";
    assert!(rename(&mut r, "Bass").unwrap().contains(newer));
    r.cx.dispatch_action(NewAlternative);
    r.type_keys("enter");
    assert!(r.is_shown("alternative-problem"));
    r.type_keys("escape");
    r.open_alternative(ChangeId::MAIN);
    assert_eq!((r.told(), r.open_name()), (None, "Main".into()));
    assert_eq!(rename(&mut r, "Bass"), None);
    // The menu shows it in grey.
    r.open_alternative(slow);
    assert!(r.told().unwrap().contains(newer));
    assert_eq!(r.open_name(), "Main");
}

/// Regions on audio tracks and one with notes, in Main and in Slow, which is open.
fn demo_song(cx: &mut TestAppContext) -> Rig<'_> {
    let mut r = Rig::new(cx);
    r.cx.update(|window, _| window.activate_window());
    let path = r.parts.song();
    r.document.update(r.cx, |w, _| {
        w.session_mut().save_as(&path).unwrap();
        w.session_mut().new_alternative("Slow").unwrap();
    });
    let at = r.at(TICKS_PER_QUARTER, 0);
    r.click(at);
    r.tick();
    r.frames();
    r
}

/// The menu works while somebody types. Return must not put it into the other song.
#[gpui::test]
fn what_is_typed_does_not_land_in_the_alternative_that_is_opened(cx: &mut TestAppContext) {
    let go_to_main = |r: &mut Rig| r.open_alternative(ChangeId::MAIN);
    let make_one = |r: &mut Rig| {
        r.cx.dispatch_action(NewAlternative);
        r.type_keys("enter");
    };
    let ways: [&dyn Fn(&mut Rig); 2] = [&go_to_main, &make_one];
    for field in ["region-name", "Transpose", "track-name", "volume", "pan"] {
        for leave in ways {
            let mut cx = cx.new_app();
            let mut r = demo_song(&mut cx);
            let at = r.center(field);
            r.double_click(at);
            r.frames();
            r.type_keys("cmd-a");
            r.cx.simulate_input("-5");

            leave(&mut r);
            r.tick();
            assert_ne!(r.open_name(), "Slow");
            let song = r.project(Project::clone);
            r.type_keys("enter");
            r.tick();
            assert!(r.project(|p| *p == song), "{field}");
            r.press("space", false);
            assert!(r.is_playing(), "the song has the keys again, {field}");
        }
    }
}

/// Undo moves the playhead back to where something was pasted, but only in that song.
#[gpui::test]
fn undo_does_not_follow_what_was_pasted_in_another_alternative(cx: &mut TestAppContext) {
    let mut r = demo_song(cx);
    r.cx.simulate_keystrokes("cmd-c cmd-v");
    r.tick();
    let after = r.document.read_with(r.cx, |w, _| w.playhead());
    assert!(after > 0.0);
    r.open_alternative(ChangeId::MAIN);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.add_marker(0, "Chorus")).unwrap();
    });
    r.cx.simulate_keystrokes("cmd-z");
    r.tick();
    assert!(r.project(|p| p.markers().is_empty()));
    let now = r.document.read_with(r.cx, |w, _| w.playhead());
    assert_eq!(now, after);
}
