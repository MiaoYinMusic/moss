//! File > Project Alternatives: the two dialogs, and what is in the way of a switch.

use moss_project_model::{Alternative, Change, ChangeId};
use moss_project_session::Profile;

use super::*;
use crate::commands::{
    EditAlternatives, ExportMidi, NewAlternative, OpenAlternative, ToggleUndoHistory,
};
use crate::project_window::{Shown, layout::TITLE_ROW_HEIGHT};
use crate::widgets::theme;

/// A song with an empty audio track and these alternatives. The last one is open.
pub(super) fn song<'a>(names: &[&str], cx: &'a mut TestAppContext) -> Rig<'a> {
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
    pub(super) fn alternatives(&self) -> Vec<Alternative> {
        let editor = |w: &Workspace| w.session().editor().alternatives();
        self.document.read_with(self.cx, |w, _| editor(w))
    }

    pub(super) fn shown_names(&self) -> Vec<String> {
        let there = self.alternatives().into_iter().filter(|it| !it.is_gone);
        there.map(|it| it.name).collect()
    }

    pub(super) fn open_name(&self) -> String {
        (self.document).read_with(self.cx, |w, _| w.session().editor().alternative_name())
    }

    pub(super) fn open_alternative(&mut self, id: ChangeId) {
        self.cx.dispatch_action(OpenAlternative { id });
        self.frames();
    }

    /// What the window says at its top, once.
    pub(super) fn told(&mut self) -> Option<String> {
        let told = (self.document).read_with(self.cx, |w, _| w.notices.banner().cloned());
        self.document.update(self.cx, Workspace::dismiss_notice);
        told.map(|notice| notice.text.to_string())
    }

    pub(super) fn type_keys(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(&crate::commands::pressed(keys));
        self.frames();
    }

    fn wait_for_refusal(&mut self) {
        let is_refused = |w: &Workspace| {
            let status = &w.session().sharing().status;
            matches!(status, SharingStatus::Refused(_))
        };
        for () in support::attempts() {
            self.tick();
            if self.document.read_with(self.cx, |w, _| is_refused(w)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the share goes on");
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
    r.click_and_draw("alternative-rename-1");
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
    r.click_and_draw("alternative-rename-1");
    r.type_keys("cmd-a");
    r.cx.simulate_input("Slower");
    r.click_and_draw("alternative-rename-1");
    // The field has all keys, also after a click beside it. In the list, Backspace deletes.
    let corner = r.cx.debug_bounds("edit-alternatives").unwrap().origin;
    r.click(corner + point(px(5.0), px(5.0)));
    r.type_keys("down backspace");
    r.cx.simulate_input("r");
    r.type_keys("enter");
    assert!(!r.is_shown("alternative-name"));
    assert_eq!(r.shown_names(), ["Main", "Slower", "Short"]);
    // The list has the keys again, and still the same one selected.
    r.type_keys("backspace");
    assert_eq!(r.shown_names(), ["Main", "Short"]);
    r.type_keys("escape");
    assert!(!r.is_shown("edit-alternatives"));
}

#[gpui::test]
fn done_keeps_a_name_that_is_typed(cx: &mut TestAppContext) {
    let mut r = song(&["Slow"], cx);
    r.cx.dispatch_action(EditAlternatives);
    r.frames();
    r.click_and_draw("alternative-rename-1");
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
    r.click_and_draw("alternative-rename-1");
    r.click_and_draw("alternative-delete-1");
    assert!(!r.is_shown("alternative-name"));
    assert_eq!(r.shown_names(), ["Main", "Short"]);
    r.type_keys("escape");
    assert!(!r.is_shown("edit-alternatives"));
    assert_eq!(r.alternatives()[1].name, "Slow");
}

#[gpui::test]
fn backspace_deletes_only_what_can_be_deleted_and_goes_on_from_the_open_one(
    cx: &mut TestAppContext,
) {
    let mut r = song(&["Slow", "Short", "Live"], cx);
    r.cx.dispatch_action(EditAlternatives);
    r.frames();
    let stays = |r: &mut Rig| {
        assert!(!r.is_shown("alternative-problem"));
        assert_eq!(r.shown_names(), ["Main", "Slow", "Short", "Live"]);
    };
    r.type_keys("backspace");
    stays(&mut r);
    r.click_and_draw("alternative-delete-3");
    stays(&mut r);
    r.click_and_draw("alternative-0");
    r.type_keys("backspace");
    stays(&mut r);
    r.click_and_draw("alternative-1");
    r.type_keys("cmd-backspace");
    stays(&mut r);
    r.type_keys("backspace");
    assert_eq!(r.shown_names(), ["Main", "Short", "Live"]);
    r.type_keys("up backspace");
    assert_eq!(r.shown_names(), ["Main", "Live"]);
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

/// Its buttons are for the row in which they are, whatever is selected.
#[gpui::test]
fn a_name_that_is_typed_ends_with_the_next_one(cx: &mut TestAppContext) {
    let mut r = song(&["Slow", "Short"], cx);
    r.cx.dispatch_action(EditAlternatives);
    r.frames();
    r.click_and_draw("alternative-rename-1");
    r.cx.simulate_input("Slower");
    r.click_and_draw("alternative-rename-2");
    r.type_keys("cmd-a");
    r.cx.simulate_input("Shorter");
    r.type_keys("enter");
    assert_eq!(r.shown_names(), ["Main", "Slow", "Shorter"]);
    // The list has the keys.
    r.type_keys("up backspace");
    assert_eq!(r.shown_names(), ["Main", "Shorter"]);
    assert_eq!(r.open_name(), "Shorter");
}

#[gpui::test]
fn the_list_has_room_in_the_smallest_window(cx: &mut TestAppContext) {
    let mut r = song(&["Slow", "Short", "Acoustic", "Live", "Radio"], cx);
    let slow = r.alternatives()[1].id;
    r.document.update(r.cx, |w, cx| {
        w.change(cx, |session| session.delete_alternative(slow));
    });
    r.cx.simulate_resize(MIN_WINDOW);
    r.cx.dispatch_action(EditAlternatives);
    r.frames();
    let dialog = r.cx.debug_bounds("edit-alternatives").unwrap();
    assert!(dialog.top() > px(TITLE_ROW_HEIGHT / 2.0) && dialog.bottom() < MIN_WINDOW.height);
    // Those that were deleted come at the end, and into sight.
    assert!(!r.is_shown("alternative-restore-1"));
    r.click_and_draw("alternatives-deleted");
    r.click_and_draw("alternative-restore-1");
    assert_eq!(r.shown_names().len(), 6);
    assert!(!r.is_shown("alternatives-deleted"));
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
    r.press("/", false);
    r.open_alternative(ChangeId::MAIN);
    assert!(r.is_shown("dialog"));
    assert_eq!(r.open_name(), "Slow");
    r.type_keys("escape");
    r.cx.dispatch_action(EditAlternatives);
    r.frames();
    r.cx.dispatch_action(NewAlternative);
    r.frames();
    assert!(r.is_shown("edit-alternatives") && !r.is_shown("new-alternative"));
    r.type_keys("escape");
    r.open_alternative(ChangeId::MAIN);
    assert_eq!(r.open_name(), "Main");
}

/// Or the menu would keep the keys from the dialog, and a field would have them afterwards.
#[gpui::test]
fn a_dialog_ends_menus_and_fields(cx: &mut TestAppContext) {
    let mut r = demo_song(cx);
    let [new, edit]: [&dyn Fn(&mut Rig); 2] = [&|r| r.cx.dispatch_action(NewAlternative), &|r| {
        r.cx.dispatch_action(EditAlternatives)
    }];
    for open_dialog in [new, edit] {
        r.click_widget("menu-edit");
        r.frames();
        assert!(r.shell(|shell| shell.open_popup.is_some()));
        open_dialog(&mut r);
        assert!(r.shell(|shell| shell.open_popup.is_none()));
        r.type_keys("escape");
        let field = r.center("region-name");
        r.double_click(field);
        r.frames();
        open_dialog(&mut r);
        r.type_keys("escape");
        assert!(r.shell(|shell| shell.bounce_dialog.is_none()));
        for is_playing in [true, false] {
            r.press("space", false);
            assert_eq!(r.is_playing(), is_playing);
        }
    }
}

/// From now on, songs are shared through this server. It takes the call and says nothing, and when
/// it is dropped, the share fails.
pub(crate) fn silent_server(profile: &Profile) -> std::net::TcpListener {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    profile.set_tls_options(moss_sharing::TlsOptions {
        resolve: Some(("nobody.test".into(), server.local_addr().unwrap())),
        ..Default::default()
    });
    profile.set_server("nobody.test:8443", "").unwrap();
    server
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
    drop(silent_server(&r.parts.profile));
    let share = |w: &mut Workspace| w.session_mut().begin_share().unwrap();
    r.document.update(r.cx, |w, _| share(w));
    r.wait_for_refusal();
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

/// Anna shares a song, and Ben makes “Slow” and “Gone” in it.
fn shared_with_ben(cx: &mut TestAppContext) -> Rig<'_> {
    let mut r = song(&[], cx);
    (r.document).update(r.cx, |w, _| w.session_mut().share().unwrap());
    let is_shared = |w: &Workspace| w.session().sharing().unsent == 0;
    for () in support::attempts() {
        r.tick();
        if r.document.read_with(r.cx, |w, _| is_shared(w)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let folder = r.parts.folder().to_owned();
    r.document.update(r.cx, |w, cx| {
        assert!(is_shared(w));
        let new = support::alternatives_of_ben(w.session().editor(), &folder);
        w.edit(cx, |e| e.receive(new)).unwrap();
    });
    r.tick();
    r
}

/// This Moss shows only Main of it, so it has to look as before. Only the history says something,
/// and why there is nothing to see.
#[gpui::test]
fn a_shared_song_looks_as_before_when_somebody_else_makes_alternatives(cx: &mut TestAppContext) {
    let mut r = shared_with_ben(cx);
    let names = ["Main", "Slow", "Gone"];
    assert_eq!(
        r.alternatives()
            .iter()
            .map(|it| &it.name)
            .collect::<Vec<_>>(),
        names
    );
    assert_eq!((r.tabs(), r.told()), (vec![], None));
    r.cx.dispatch_action(EditAlternatives);
    r.frames();
    let list = [
        "alternative-0",
        "alternatives-hint",
        "alternative-1",
        "alternatives-deleted",
    ];
    assert_eq!(list.map(|it| r.is_shown(it)), [true, true, false, false]);
    r.type_keys("escape");

    r.cx.dispatch_action(ToggleUndoHistory);
    r.tick();
    r.frames();
    let lines = r.shell.read_with(r.cx, |shell, cx| {
        let lines = shell.history.read(cx).lines().iter().take(4);
        let lines = lines.map(|line| (line.label.clone(), line.is_elsewhere));
        lines.collect::<Vec<_>>()
    });
    let expected = [
        ("Delete Alternative “Gone”", false),
        ("New Alternative “Gone”", true),
        ("New Alternative “Slow”", true),
        ("Set Name and Color", false),
    ];
    assert_eq!(
        lines,
        expected.map(|(label, hint)| (label.to_owned(), hint))
    );
    let [plain, new] = ["edit-0", "edit-1"].map(|it| r.cx.debug_bounds(it).unwrap());
    assert!(new.size.height > plain.size.height, "it says why");

    // That stays so when she stops sharing. Work in one of them would end it for good.
    let stop = |w: &mut Workspace| w.session_mut().stop_sharing().unwrap();
    r.document.update(r.cx, |w, _| stop(w));
    r.tick();
    r.cx.dispatch_action(EditAlternatives);
    r.frames();
    assert_eq!(list.map(|it| r.is_shown(it)), [true, true, false, false]);
    r.type_keys("escape");
    assert_eq!(r.tabs(), [0_usize; 0]);
    // One of her own ends it, too, and the dialog has said so. Now she sees all.
    r.cx.dispatch_action(NewAlternative);
    r.type_keys("enter");
    assert_eq!(r.tabs(), [0, 1, 2]);
}

/// Their playhead is at another place of another song, on a track that has the same id.
#[gpui::test]
fn a_playhead_in_another_alternative_is_not_drawn(cx: &mut TestAppContext) {
    let mut r = shared_with_ben(cx);
    let slow = r.alternatives()[1].id;
    let voice = r.project(|project| project.tracks_in_order()[0].id);
    let invite = (r.document).read_with(r.cx, |w, _| w.session().sharing().invite.clone());
    let invite: moss_sharing::Invite = invite.unwrap().parse().unwrap();
    let ben = moss_sharing::Client::join(moss_sharing::ClientConfig {
        address: invite.address,
        tls: Default::default(),
        key: None,
        project: invite.project,
        secret: invite.secret,
        person: [7; 16],
        name: "Ben".into(),
        colour: 0,
        seen: 0,
    });
    // What his Moss sends when he has stopped on her track: see `Status` in `presence.rs`.
    let at = (5 * TICKS_PER_QUARTER) as f64;
    let nobody = None::<TrackId>;
    let elsewhere = (slow, Some(voice), nobody, nobody, false, at);
    let in_main = (Some(voice), nobody, false, false, at, 0_i64, nobody, 4_u8);
    let in_slow = (nobody, nobody, false, false, 0.0, 0_i64, nobody, 4_u8);
    let in_main = postcard::to_stdvec(&(in_main, None::<()>)).unwrap();
    let in_slow = postcard::to_stdvec(&(in_slow, Some(elsewhere))).unwrap();
    for (status, place, is_drawn) in [
        (&in_main, ChangeId::MAIN, true),
        (&in_slow, slow, false),
        (&in_main, ChangeId::MAIN, true),
    ] {
        ben.set_status(status.clone()).unwrap();
        for () in support::attempts() {
            r.tick();
            let people = r.document.read_with(r.cx, |w, _| w.session().people());
            let ben = people.iter().find(|person| person.name == "Ben");
            if ben.is_some_and(|it| it.playhead == Some(at) && it.alternative == Some(place)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        r.frames();
        let (lane, x) = r.timeline(|t| (t.lane_bounds(0), px(t.viewport.x_of(at))));
        let is_there = r.cx.update(|window, _| {
            window.painted_quads().iter().any(|quad| {
                let bounds = quad.bounds.map(|v| px(v.0 / window.scale_factor()));
                quad.background.as_solid() == Some(theme::accent())
                    && (bounds.left() - lane.left() - x).abs() <= px(1.)
                    && bounds.size.height >= lane.size.height - px(2.)
            })
        });
        assert_eq!(is_there, is_drawn, "{place:?}");
    }
}

/// A released Moss does not say what it shows only Main of.
#[gpui::test]
fn undo_history_does_not_speak_of_main_if_alternatives_are_hidden(cx: &mut TestAppContext) {
    let mut r = shared_with_ben(cx);
    r.cx.dispatch_action(ToggleUndoHistory);
    let mut heights = |are_shown| {
        r.cx.update(|_, cx| cx.set_global(Shown(are_shown)));
        r.shell.update(r.cx, |shell, cx| {
            shell.history.update(cx, |_, cx| cx.notify());
        });
        r.tick();
        r.frames();
        ["edit-0", "edit-1"].map(|it| r.cx.debug_bounds(it).unwrap().size.height)
    };
    let [shown, hidden] = [true, false].map(&mut heights);
    assert_eq!(shown[0], hidden[0]);
    assert!(shown[1] > hidden[1], "only with alternatives, it says why");
    assert_eq!(r.tabs(), [0_usize; 0]);
}

/// Her own alternatives would be in the way of sharing it again, and those of others are not.
#[gpui::test]
fn a_new_alternative_warns_as_long_as_the_song_can_be_shared(cx: &mut TestAppContext) {
    let mut r = shared_with_ben(cx);
    let stop = |w: &mut Workspace| w.session_mut().stop_sharing().unwrap();
    r.document.update(r.cx, |w, _| stop(w));
    r.tick();
    for warns in [true, false] {
        r.cx.dispatch_action(NewAlternative);
        r.frames();
        assert_eq!(r.is_shown("alternative-warning"), warns);
        r.type_keys("enter");
        assert!(!r.is_shown("new-alternative"));
    }
}

/// A copy can be shared, also if Main is not open now.
#[gpui::test]
fn a_new_alternative_warns_in_a_copy_that_has_those_of_others(cx: &mut TestAppContext) {
    let mut r = shared_with_ben(cx);
    let copy = r.parts.folder().join("Copy.moss");
    let save = |w: &mut Workspace| w.session_mut().save_as(&copy).unwrap();
    r.document.update(r.cx, |w, _| save(w));
    r.tick();
    let slow = r.alternatives()[1].id;
    for id in [ChangeId::MAIN, slow] {
        r.open_alternative(id);
        r.cx.dispatch_action(NewAlternative);
        r.frames();
        assert!(r.is_shown("alternative-warning"), "{}", r.open_name());
        r.type_keys("escape");
    }
}

/// While it is shared, everybody is in Main, and a share can fail.
#[gpui::test]
fn what_a_copy_shows_of_the_alternatives_of_others_follows_its_sharing(cx: &mut TestAppContext) {
    let mut r = shared_with_ben(cx);
    r.cx.dispatch_action(ToggleUndoHistory);
    r.tick();
    let hints = |r: &mut Rig| {
        r.shell.read_with(r.cx, |shell, cx| {
            let lines = shell.history.read(cx).lines().iter();
            lines.filter(|line| line.is_elsewhere).count()
        })
    };
    assert_eq!((r.tabs(), hints(&mut r)), (vec![], 2));
    let copy = r.parts.folder().join("Copy.moss");
    let save = |w: &mut Workspace| w.session_mut().save_as(&copy).unwrap();
    r.document.update(r.cx, |w, _| save(w));
    r.tick();
    assert_eq!((r.tabs(), hints(&mut r)), (vec![0, 1], 0));

    let server = silent_server(&r.parts.profile);
    let share = |w: &mut Workspace| w.session_mut().begin_share().unwrap();
    r.document.update(r.cx, |w, _| share(w));
    r.tick();
    assert_eq!((r.tabs(), hints(&mut r)), (vec![], 2));
    r.cx.dispatch_action(EditAlternatives);
    r.frames();
    assert!(!r.is_shown("alternative-1"));

    drop(server);
    r.wait_for_refusal();
    assert!(r.is_shown("alternative-1"), "the list is still open");
    r.type_keys("escape");
    assert_eq!((r.tabs(), hints(&mut r)), (vec![0, 1], 0));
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

/// Moss has stopped in the middle of a recording in “Slow”.
pub(crate) fn interrupted_in_slow() -> support::Rig {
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
    std::fs::write(&notes, written).unwrap();
    parts
}

/// Moss would put it into the alternative that is open when it is recovered.
#[gpui::test]
fn an_interrupted_recording_is_offered_before_another_one_opens(cx: &mut TestAppContext) {
    let parts = interrupted_in_slow();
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
pub(super) fn from_a_newer_moss(mine: &Change) -> Change {
    let mut bytes = mine.to_bytes();
    // The real change is packed into it, and begins with the same format and date.
    let inside = bytes.windows(8).rposition(|it| *it == bytes[..8]).unwrap();
    assert_ne!(inside, 0);
    bytes[inside] = 99;
    from_ben(Change::from_bytes(&bytes).unwrap())
}

/// The same change once more, by somebody else and later.
pub(super) fn from_ben(mut change: Change) -> Change {
    let ben = moss_project_model::Person {
        id: moss_project_model::PersonId::from_raw(77),
        name: "Ben".into(),
        colour: None,
    };
    let clock = moss_project_model::Clock::system();
    let mut ben = moss_project_model::Editor::with_session(ben, 77, clock);
    ben.add_track(TrackKind::Audio, "Vocals", None).unwrap();
    change.id = ben.take_outgoing().last().unwrap().id;
    change
}

#[gpui::test]
fn one_that_a_newer_moss_has_edited_can_be_left_but_not_edited(cx: &mut TestAppContext) {
    let mut r = song(&["Slow"], cx);
    let slow = r.alternatives()[1].id;
    assert!(r.known(slow).is_some());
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
    // Its picture would be an old one.
    r.tick();
    assert!(r.known(slow).is_none() && r.known(ChangeId::MAIN).is_some());
    assert_eq!(rename(&mut r, "Bass"), None);
    // The menu shows it in grey.
    r.open_alternative(slow);
    assert!(r.told().unwrap().contains(newer));
    r.click_and_draw("alternative-tab-1");
    assert!(r.told().unwrap().contains(newer));
    assert_eq!(r.open_name(), "Main");
}

/// Regions on audio tracks and one with notes, in Main and in Slow, which is open.
pub(super) fn demo_song(cx: &mut TestAppContext) -> Rig<'_> {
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
    let fields = [
        "region-name",
        "Transpose",
        "track-name",
        "volume",
        "pan",
        "lcd-tempo",
    ];
    for field in fields {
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
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-c cmd-v"));
    r.tick();
    let after = r.document.read_with(r.cx, |w, _| w.playhead());
    assert!(after > 0.0);
    r.open_alternative(ChangeId::MAIN);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.add_marker(0, "Chorus")).unwrap();
    });
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-z"));
    r.tick();
    assert!(r.project(|p| p.markers().is_empty()));
    let now = r.document.read_with(r.cx, |w, _| w.playhead());
    assert_eq!(now, after);
}

/// The menu bar of macOS lies outside of the window, so a press there closes nothing.
#[gpui::test]
fn no_popup_stays_open_over_another_alternative(cx: &mut TestAppContext) {
    let mut r = demo_song(cx);
    let slow = r.alternatives()[1].id;
    r.press("x", false);
    r.frames();
    for (button, item) in [
        ("menu-functions", "menu-functions-list"),
        ("group-slot", "groups-active"),
        ("Audio FX", "menu-Gain"),
        ("quantize", "1/16"),
    ] {
        r.click_and_draw(button);
        assert!(r.is_shown(item), "{button}");
        r.open_alternative(ChangeId::MAIN);
        assert_eq!(r.open_name(), "Main", "{button}");
        assert!(!r.is_shown(item), "{button}");
        r.open_alternative(slow);
    }
}

/// The file panel of macOS does not keep the window waiting.
#[gpui::test]
fn the_notes_of_one_alternative_are_not_exported_from_another_one(cx: &mut TestAppContext) {
    let mut r = demo_song(cx);
    let path = r.parts.folder().join("Bass.mid");
    let export = |r: &mut Rig, meanwhile: ChangeId| {
        r.cx.dispatch_action(ExportMidi);
        r.open_alternative(meanwhile);
        (r.cx).simulate_new_path_selection(|_| Some(path.clone()));
        r.tick();
        path.exists()
    };
    assert!(!export(&mut r, ChangeId::MAIN));
    assert!(r.told().unwrap().contains("“Slow”"));
    assert!(export(&mut r, ChangeId::MAIN), "it was open all the time");
}

/// They would go on in a dialog, as if somebody else had added the first track.
#[gpui::test]
fn the_cards_of_an_empty_song_stay_there(cx: &mut TestAppContext) {
    let mut parts = support::Rig::new("window");
    let (keys, _) = parts.add_instrument("Keys");
    parts.new_alternative("Slow").unwrap();
    parts.edit(|e| e.delete_tracks(&[keys])).unwrap();
    parts.close();
    // In a new session, Moss cannot tell who has made the track of Main.
    let (session, _) = Session::open(&parts.song(), parts.setup()).unwrap();
    let mut r = Rig::with(session, parts, cx);
    r.tick();
    r.frames();
    r.click_and_draw("new-audio");
    assert_eq!(r.chosen_card(), Some(1));
    // A refusal at the last moment leaves everything as it was.
    let none = r.document.read_with(r.cx, |w, _| {
        w.session()
            .editor()
            .changes_since(0)
            .next_back()
            .unwrap()
            .id
    });
    r.open_alternative(none);
    r.told().unwrap();
    r.tick();
    r.frames();
    assert_eq!(r.chosen_card(), Some(1));
    r.open_alternative(ChangeId::MAIN);
    r.tick();
    r.frames();
    assert_eq!(r.all_tracks().len(), 1);
    assert!(r.timeline(|t| t.dialog.is_none() && t.waiting.is_none()));

    // Somebody else was faster, and the window waits with them until nobody types.
    let slow = r.alternatives()[1].id;
    r.open_alternative(slow);
    r.tick();
    r.frames();
    r.click_and_draw("new-audio");
    (r.timeline).update(r.cx, |t, _| t.waiting = t.first.take());
    assert!(r.timeline(|t| t.waiting.is_some()));
    r.open_alternative(ChangeId::MAIN);
    r.tick();
    r.frames();
    assert!(r.timeline(|t| t.dialog.is_none() && t.waiting.is_none()));
}
