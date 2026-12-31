//! The row at the top of the window: the name of the song, and the alternatives as tabs.

use moss_media_files::{Format, write_wav};
use moss_project_model::{Alternative, Bpm, ChangeId, Editor, FileHash, NewRecording, UndoScope};
use moss_project_session::Offer;

use super::*;
use crate::commands::{EditAlternatives, NewAlternative};
use crate::project_window::alternative_card::{REST, date};
use crate::project_window::layout::{MENUS_HEIGHT, TITLE_ROW_HEIGHT};
use crate::project_window::people_panel::{PeopleData, PersonData, Place};

impl Rig<'_> {
    /// A place in the row where nothing is.
    fn beside_the_name(&mut self) -> Point<Pixels> {
        let row = self.cx.debug_bounds("title-row").unwrap();
        point(row.left() + px(120.0), row.center().y)
    }
}

#[gpui::test]
fn the_name_is_in_the_middle_and_everything_else_below(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let row = r.cx.debug_bounds("title-row").unwrap();
    assert_eq!(row.origin, point(px(0.0), px(MENUS_HEIGHT)));
    assert_eq!(row.size, size(WINDOW.width, px(TITLE_ROW_HEIGHT)));
    let name = r.cx.debug_bounds("song-name").unwrap();
    assert_eq!(name.center(), row.center());
    assert!(r.cx.debug_bounds("inspector").unwrap().top() > row.bottom());

    r.document.update(r.cx, |w, cx| w.complain("No.", cx));
    r.frames();
    let ruler = r.timeline(|t| t.areas.seek.bottom());
    assert!(r.cx.debug_bounds("notice-text").unwrap().top() >= ruler);
}

/// Before the row was there, the smallest window had 480 points without its title bar.
#[gpui::test]
fn the_row_takes_nothing_away_from_the_smallest_window(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.simulate_resize(MIN_WINDOW);
    r.click_and_draw("mixer-toggle");
    let bar = r.cx.debug_bounds("title-row").unwrap().bottom() + px(56.0);
    let tracks = r.timeline(|t| t.areas.lanes.bottom()) - bar;
    let lower = MIN_WINDOW.height - bar - tracks;
    assert_eq!((tracks + lower, tracks), (px(480.0 - 56.0), px(160.0)));
}

/// GPUI has no windows to move in a test, and says so with a panic. The first move of a quick drag
/// comes when the pointer has left the row already.
#[cfg(target_os = "macos")]
#[gpui::test]
#[should_panic(expected = "not implemented")]
fn the_row_moves_the_window(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let from = r.beside_the_name();
    r.drag(from, from + point(px(0.0), px(80.0)));
}

#[cfg(target_os = "macos")]
#[gpui::test]
#[should_panic(expected = "not implemented")]
fn the_row_moves_the_window_behind_a_dialog_as_well(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow"], cx);
    r.cx.dispatch_action(EditAlternatives);
    r.frames();
    assert!(r.is_shown("edit-alternatives"));
    r.click_and_draw(TABS[0]);
}

/// This dialog belongs to the control bar.
#[cfg(target_os = "macos")]
#[gpui::test]
#[should_panic(expected = "not implemented")]
fn the_row_moves_the_window_behind_go_to_position_as_well(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("/", false);
    assert!(r.is_shown("dialog"));
    let from = r.beside_the_name();
    r.drag(from, from + point(px(20.0), px(0.0)));
}

#[gpui::test]
fn a_drag_that_ends_in_the_row_does_not_move_the_window(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let to = r.beside_the_name();
    let start = r.clip(DRUMS).1;
    let from = r.at(start + 100 * T, 1);
    r.drag(from, to);
    r.cx.simulate_mouse_move(to, None, Modifiers::default());
}

// ---- the tabs -----------------------------------------------------------------

const TABS: [&str; 13] = [
    "alternative-tab-0",
    "alternative-tab-1",
    "alternative-tab-2",
    "alternative-tab-3",
    "alternative-tab-4",
    "alternative-tab-5",
    "alternative-tab-6",
    "alternative-tab-7",
    "alternative-tab-8",
    "alternative-tab-9",
    "alternative-tab-10",
    "alternative-tab-11",
    "alternative-tab-12",
];

impl Rig<'_> {
    fn tab(&mut self, index: usize) -> gpui::Bounds<Pixels> {
        let bounds = self.cx.debug_bounds(TABS[index]);
        bounds.unwrap_or_else(|| panic!("no tab {index}"))
    }

    pub(super) fn tabs(&mut self) -> Vec<usize> {
        (0..TABS.len())
            .filter(|it| self.is_shown(TABS[*it]))
            .collect()
    }

    /// The arrow is in the tab of the one that is open.
    fn has_arrow(&mut self, index: usize) -> bool {
        let arrow = self.center("alternative-menu");
        self.tab(index).contains(&arrow)
    }

    fn right_click_tab(&mut self, index: usize) {
        let at = self.tab(index).center();
        self.right_click(at);
    }
}

#[gpui::test]
fn the_tabs_come_with_the_second_alternative(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&[], cx);
    let alone = r.cx.debug_bounds("song-name").unwrap();
    assert_eq!(r.tabs(), [0_usize; 0]);
    assert!(!r.is_shown("add-alternative"));
    r.cx.dispatch_action(NewAlternative);
    r.type_keys("enter");
    assert_eq!(r.tabs(), [0, 1]);
    assert!(r.has_arrow(1));
    let row = [
        "song-name",
        TABS[0],
        TABS[1],
        "alternative-menu",
        "add-alternative",
    ];
    let lefts = row.map(|id| r.cx.debug_bounds(id).unwrap().left());
    assert!(lefts.is_sorted(), "{lefts:?}");
    assert!(lefts[0] < alone.left());
    r.right_click_tab(0);
    r.type_keys("escape");
    // Deleting it leaves only the name again.
    r.click_and_draw(TABS[0]);
    r.right_click_tab(1);
    r.click_and_draw("Delete");
    assert_eq!(r.tabs(), [0_usize; 0]);
    assert_eq!(r.cx.debug_bounds("song-name").unwrap(), alone);
}

#[gpui::test]
fn a_long_name_of_the_song_leaves_room_for_the_tabs(cx: &mut TestAppContext) {
    let parts = support::Rig::without_project("window");
    let name = format!("{}.moss", "Songs for a Very Long Winter ".repeat(6));
    let mut session = Session::create(&parts.folder().join(name), parts.setup()).unwrap();
    for name in ["Slow", "Short", "Live"] {
        session.new_alternative(name).unwrap();
    }
    let mut r = Rig::with(session, parts, cx);
    r.cx.simulate_resize(MIN_WINDOW);
    r.frames();
    let all = [&["song-name"], &TABS[..4], &["add-alternative"]].concat();
    lie_apart(&mut r, 1120.0 - 150.0, &all);
    assert!(r.cx.debug_bounds("song-name").unwrap().left() >= px(150.0));
}

#[gpui::test]
fn the_open_tab_and_its_card_show_when_the_alternative_is_deleted(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow"], cx);
    let slow = r.alternatives()[1].id;
    let mut ben = r.join_ben();
    let tab = r.tab(1);
    assert!(r.rests_at(tab.center(), REST));
    assert!(!r.is_shown("alternative-tab-strike"));
    assert!(!r.is_shown("alternative-card-deleted"));

    ben.delete_alternative(slow).unwrap();
    r.follow_ben(&mut ben, "Slow is deleted", |anna, _| {
        anna.alternatives()[1].is_gone
    });
    assert_eq!((r.tabs(), r.open_name()), (vec![0, 1], "Slow".into()));
    assert!(r.has_arrow(1));
    let strike = r.cx.debug_bounds("alternative-tab-strike").unwrap();
    assert!(tab.contains(&strike.center()));
    assert!(strike.right() <= r.cx.debug_bounds("alternative-menu").unwrap().left());
    assert!(r.is_shown("alternative-card-deleted"));

    ben.restore_alternative(slow).unwrap();
    r.follow_ben(&mut ben, "Slow is restored", |anna, _| {
        !anna.alternatives()[1].is_gone
    });
    assert!(r.is_shown("alternative-card"));
    assert!(!r.is_shown("alternative-tab-strike"));
    assert!(!r.is_shown("alternative-card-deleted"));
}

#[gpui::test]
fn deleting_the_open_tab_ends_its_rename_and_gives_back_the_keys(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow"], cx);
    r.cx.update(|window, _| window.activate_window());
    let slow = r.alternatives()[1].id;
    let mut ben = r.join_ben();
    r.click_and_draw("alternative-menu");
    r.click_and_draw("Rename");
    assert!(r.is_shown("alternative-tab-name"));
    r.type_keys("cmd-a");
    r.cx.simulate_input("Slower");

    ben.delete_alternative(slow).unwrap();
    r.follow_ben(&mut ben, "Slow is deleted", |anna, _| {
        anna.alternatives()[1].is_gone
    });
    assert!(!r.is_shown("alternative-tab-name"));
    assert!(r.is_shown("alternative-tab-strike"));
    assert_eq!(r.open_name(), "Slow");
    r.press("space", false);
    assert!(r.is_playing());

    r.click_and_draw("alternative-menu");
    r.click_and_draw("Rename");
    assert!(r.is_shown("Edit Alternatives…"));
    assert!(!r.is_shown("alternative-tab-name"));
}

/// Once alternatives are shared, somebody else can delete it meanwhile.
#[gpui::test]
fn a_name_that_is_typed_goes_with_its_tab(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow", "Short"], cx);
    let slow = r.alternatives()[1].id;
    r.right_click_tab(1);
    r.click_and_draw("Rename");
    let delete = |session: &mut Session| session.delete_alternative(slow);
    r.document.update(r.cx, |w, cx| w.change(cx, delete));
    r.frames();
    assert_eq!(r.tabs(), [0, 1]);
    let restore = |session: &mut Session| session.restore_alternative(slow);
    r.document.update(r.cx, |w, cx| w.change(cx, restore));
    r.frames();
    assert_eq!(r.tabs(), [0, 1, 2]);
    assert!(!r.is_shown("alternative-tab-name"));
}

/// A plug-in can keep the song waiting for its settings. One sees at once that the press was
/// enough.
#[gpui::test]
fn a_click_shows_the_tab_as_open_before_the_song_changes(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow", "Short"], cx);
    assert!(r.has_arrow(2));
    let at = r.tab(0).center();
    r.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    r.frames();
    assert_eq!(r.open_name(), "Short", "only a press");
    r.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    assert!(r.has_arrow(0));
    assert_eq!(r.open_name(), "Short");
    r.frames();
    assert_eq!(r.open_name(), "Main");
    assert!(r.has_arrow(0));
    assert_eq!(r.shown_names(), ["Main", "Slow", "Short"]);

    // A press that ends beside it opens nothing.
    let from = r.tab(1).center();
    r.drag(from, at);
    r.frames();
    assert_eq!(r.open_name(), "Main");
    r.click_and_draw(TABS[1]);
    r.click_and_draw(TABS[1]);
    assert_eq!(r.open_name(), "Slow");
}

/// The tab shows already that another song is open.
#[gpui::test]
fn a_key_right_after_a_click_is_for_the_song_of_that_tab(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow"], cx);
    let add = |w: &mut Workspace, cx: &mut gpui::Context<Workspace>| {
        w.edit(cx, |e| e.add_track(TrackKind::Audio, "Guitar", None))
    };
    r.document.update(r.cx, add).unwrap();
    let tracks = |r: &mut Rig| r.project(|project| project.tracks_in_order().len());
    let slow = tracks(&mut r);
    r.click_widget(TABS[0]);
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-z"));
    assert_eq!((r.open_name(), tracks(&mut r)), ("Main".into(), slow - 2));
    r.frames();
    assert_eq!(r.open_name(), "Main");
    r.click_and_draw(TABS[1]);
    assert_eq!((r.open_name(), tracks(&mut r)), ("Slow".into(), slow));
}

#[gpui::test]
fn a_press_on_a_tab_does_not_move_the_window(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow"], cx);
    r.cx.update(|window, _| window.activate_window());
    // Nor does it take the keys from what has them.
    r.press("p", false);
    let focused = r.cx.update(|window, cx| window.focused(cx));
    assert_ne!(focused, r.shell(|shell| Some(shell.focus.clone())));
    r.click_and_draw(TABS[1]);
    assert_eq!(r.cx.update(|window, cx| window.focused(cx)), focused);
    let to = r.beside_the_name();
    let rename = |r: &mut Rig| {
        r.click_and_draw("alternative-menu");
        r.click_and_draw("Rename");
    };
    rename(&mut r);
    for id in [
        "alternative-tab-name",
        TABS[0],
        TABS[1],
        "alternative-menu",
        "add-alternative",
    ] {
        let from = r.center(id);
        r.drag(from, to);
        r.frames();
    }
    assert_eq!(r.open_name(), "Slow");
}

#[gpui::test]
fn plus_makes_a_new_one(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow"], cx);
    r.click_and_draw("add-alternative");
    assert!(r.is_shown("new-alternative"));
    // The dialog lies over the row.
    r.right_click_tab(0);
    assert!(!r.is_shown("Rename"));
    assert_eq!(r.open_name(), "Slow");
    r.type_keys("enter");
    assert_eq!(r.shown_names(), ["Main", "Slow", "Alternative 1"]);
    assert!(r.has_arrow(2));
}

#[gpui::test]
fn whoever_records_sees_and_hears_that_no_tab_can_be_opened(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow"], cx);
    r.document
        .update(r.cx, |w, _| w.session_mut().use_offline_input(1));
    r.press("r", false);
    r.tick();
    r.click_and_draw(TABS[0]);
    assert!(r.told().unwrap().starts_with("Stop recording first"));
    assert!(r.has_arrow(1));
    assert!(r.transport().recording);
    r.click_and_draw("add-alternative");
    assert!(!r.is_shown("new-alternative"));
    r.told().unwrap();
    r.press("cmd-.", false);
    r.tick();
    r.click_and_draw(TABS[0]);
    assert_eq!((r.told(), r.open_name()), (None, "Main".into()));
}

// ---- Go There, in the People panel --------------------------------------------

/// What the panel says of the others, and whether there is a way to them.
fn places(r: &mut Rig) -> Vec<(Option<String>, bool)> {
    let people = r.shell(|shell| shell.people_panel.clone());
    let people = r.cx.read(|cx| people.read(cx).data().people.clone());
    let others = people
        .into_iter()
        .enumerate()
        .filter(|(_, person)| !person.you);
    let words = |person: PersonData| person.place.map(|place| place.words());
    let others: Vec<_> = others.map(|(row, person)| (row, words(person))).collect();
    let is_shown = |(row, words)| (words, r.is_shown(["go-there-0", "go-there-1"][row]));
    others.into_iter().map(is_shown).collect()
}

/// Anna is in “Slow”, and it has arrived in the window of Ben, who looks at People.
fn with_anna_in_slow(cx: &mut TestAppContext) -> (support::Rig, Rig<'_>) {
    let (mut anna, mut r) = together::with_anna(cx);
    r.click_and_draw("side-people");
    let slow = anna.new_alternative("Slow").unwrap();
    anna.open_alternative(ChangeId::MAIN).unwrap();
    // Nobody has a place, as before there were alternatives, because everybody is in Main.
    together::until(&mut anna, &mut r, "the second tab", |_, r| {
        r.frames();
        r.tabs() == [0, 1] && places(r) == [(None, false)]
    });
    anna.open_alternative(slow).unwrap();
    let place = Some("In “Slow”".into());
    together::until(&mut anna, &mut r, "her place", |_, r| {
        r.frames();
        places(r) == [(place.clone(), true)]
    });
    (anna, r)
}

#[gpui::test]
fn go_there_opens_what_the_tab_opens(cx: &mut TestAppContext) {
    let (mut anna, mut r) = with_anna_in_slow(cx);
    let button = r.cx.debug_bounds("go-there-1").unwrap();
    r.click_widget("go-there-1");
    // The tab is open at once, and the song comes after it.
    assert!(r.has_arrow(1));
    assert_eq!(r.open_name(), "Main");
    r.frames();
    r.tick();
    r.frames();
    assert_eq!((r.told(), r.open_name()), (None, "Slow".into()));
    assert!(r.has_arrow(1));
    assert_eq!(places(&mut r), [(Some("In “Slow”".into()), false)]);

    // She goes back to Main, and he can follow her there as well.
    anna.open_alternative(ChangeId::MAIN).unwrap();
    together::until(&mut anna, &mut r, "Anna is in Main", |_, r| {
        r.frames();
        places(r) == [(Some("In Main".into()), true)]
    });
    assert_eq!(r.cx.debug_bounds("go-there-1").unwrap(), button);
    r.click_and_draw("go-there-1");
    r.tick();
    r.frames();
    assert_eq!(r.open_name(), "Main");
    assert_eq!(places(&mut r), [(None, false)]);
}

#[gpui::test]
fn whoever_records_sees_and_hears_why_there_is_no_way_to_others(cx: &mut TestAppContext) {
    let (_anna, mut r) = with_anna_in_slow(cx);
    let is_stuck = |r: &mut Rig| {
        r.frames();
        let people = r.shell(|shell| shell.people_panel.clone());
        r.cx.read(|cx| people.read(cx).data().is_stuck)
    };
    assert!(!is_stuck(&mut r));
    (r.document).update(r.cx, |w, _| w.session_mut().use_offline_input(1));
    r.press("r", false);
    r.tick();
    assert!(is_stuck(&mut r) && r.transport().recording);
    r.click_and_draw("go-there-1");
    assert!(r.told().unwrap().starts_with("Stop recording first"));
    assert_eq!(r.open_name(), "Main");
    r.press("cmd-.", false);
    r.tick();
    assert!(!is_stuck(&mut r));
}

/// It is on its way, or deleted, or too new. A long name leaves room for the button.
#[gpui::test]
fn a_button_is_only_where_somebody_can_go_and_always_inside(cx: &mut TestAppContext) {
    let (mut anna, mut r) = with_anna_in_slow(cx);
    let button = r.cx.debug_bounds("go-there-1").unwrap();
    let people = r.shell(|shell| shell.people_panel.clone());
    let right = r.cx.debug_bounds("title-row").unwrap().right();
    assert!(button.right() <= right - px(12.) && button.left() >= right - px(280. - 12.));
    let slow = r.alternatives()[1].clone();
    let long = Alternative {
        name: "Ä very long name ".repeat(7),
        ..slow.clone()
    };
    let gone = Alternative {
        is_gone: true,
        ..slow.clone()
    };
    let newer = Alternative {
        needs_update: true,
        ..slow
    };
    for (place, is_shown) in [
        (Place::There(long), true),
        (Place::OnlyMain { is_here: false }, true),
        (Place::OnlyMain { is_here: true }, false),
        (Place::Arriving, false),
        (Place::There(gone), false),
        (Place::There(newer), false),
    ] {
        people.update(r.cx, |panel, cx| {
            let mut data = PeopleData {
                people: panel.data().people.clone(),
                ..Default::default()
            };
            data.people[1].name = "Anna with a Very Long Name for This Row".into();
            data.people[1].place = Some(place.clone());
            panel.set_data(data, cx);
        });
        r.frames();
        let shown = r.cx.debug_bounds("go-there-1");
        assert_eq!(shown.is_some(), is_shown, "{place:?}");
        if let Some(shown) = shown {
            assert_eq!((shown.right(), shown.size), (button.right(), button.size));
        }
    }
    anna.tick();
}

/// He can restore it from the line at the top, and later from the list of all of them, also
/// after he has gone to Main.
#[gpui::test]
fn a_notice_restores_the_alternative_that_somebody_else_deleted(cx: &mut TestAppContext) {
    let (mut anna, mut r) = with_anna_in_slow(cx);
    let slow = r.alternatives()[1].id;
    r.click_and_draw("go-there-1");
    r.tick();
    r.frames();
    anna.open_alternative(ChangeId::MAIN).unwrap();
    let deleted = |r: &mut Rig, anna: &mut support::Rig| {
        anna.delete_alternative(slow).unwrap();
        together::until(anna, r, "it is deleted", |_, r| r.alternatives()[1].is_gone);
    };
    deleted(&mut r, &mut anna);
    let text = "Anna deleted “Slow”. You are still in it and can keep working.";
    let banner = |r: &Rig| {
        let banner = |w: &Workspace| w.notices.banner().map(|notice| notice.text.to_string());
        r.document.read_with(r.cx, |w, _| banner(w))
    };
    assert_eq!(banner(&r).as_deref(), Some(text));
    r.click_and_draw("restore-alternative");
    assert_eq!((banner(&r), r.open_name()), (None, "Slow".into()));
    together::until(&mut anna, &mut r, "she has it again", |anna, _| {
        !anna.alternatives()[1].is_gone
    });

    std::thread::sleep(Duration::from_millis(2));
    deleted(&mut r, &mut anna);
    r.open_alternative(ChangeId::MAIN);
    let offers = |r: &Rig| -> Vec<bool> {
        let offers = |w: &Workspace| {
            let all = w.notices.newest_first();
            let offers = all.filter_map(|notice| notice.offer.as_ref());
            offers.map(|offer| w.is_open(offer)).collect()
        };
        r.document.read_with(r.cx, |w, _| offers(w))
    };
    assert_eq!(offers(&r), [true]);
    (r.document).update(r.cx, |w, cx| w.accept(&Offer::RestoreAlternative(slow), cx));
    assert!(!r.alternatives()[1].is_gone);
    assert_eq!(offers(&r), [false], "there is nothing left to do");
}

// ---- what is in the way -------------------------------------------------------

/// It would go on with the range of the song that was left.
#[gpui::test]
fn no_tab_opens_behind_a_dialog_that_was_faster(cx: &mut TestAppContext) {
    let mut r = alternatives::demo_song(cx);
    r.click_widget(TABS[0]);
    r.cx.update(|window, cx| window.simulate_next_frame(cx));
    // Both in one frame.
    r.cx.update(|window, cx| {
        window.dispatch_action(Box::new(crate::commands::Bounce), cx);
        window.simulate_next_frame(cx);
    });
    assert!(r.shell(|shell| shell.bounce_dialog.is_some()));
    assert_eq!(r.open_name(), "Slow");
}

/// What is typed in the LCD is about the song that one leaves.
#[gpui::test]
fn a_click_on_a_tab_ends_what_is_typed(cx: &mut TestAppContext) {
    let mut r = alternatives::demo_song(cx);
    r.edit_tempo();
    r.cx.simulate_input("77");
    r.click_and_draw(TABS[0]);
    r.tick();
    assert_eq!(r.open_name(), "Main");
    assert!(r.shell(|shell| shell.entry.is_none()));
    let song = r.project(Project::clone);
    r.type_keys("enter");
    assert!(r.project(|p| *p == song));
    r.click_and_draw(TABS[1]);
    assert!(r.project(|p| *p == song), "neither in the other one");
}

/// Until it ends, nobody can go to another one or make one.
#[gpui::test]
fn the_other_buttons_of_the_row_end_what_is_typed_as_well(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow", "Short"], cx);
    r.cx.update(|window, _| window.activate_window());
    let song = r.project(Project::clone);
    let ways: [(&[&str], _); 2] = [
        (&["add-alternative"], "new-alternative"),
        (
            &["alternative-menu", "Edit Alternatives…"],
            "edit-alternatives",
        ),
    ];
    for (clicks, dialog) in ways {
        r.edit_tempo();
        r.cx.simulate_input("77");
        for click in clicks {
            r.click_and_draw(click);
        }
        assert!(r.is_shown(dialog), "{dialog}");
        r.type_keys("escape");
        assert!(r.shell(|shell| shell.entry.is_none()));
    }
    assert!(r.project(|p| *p == song));

    // The name of another tab, too. Afterwards, the song has the keys.
    r.right_click_tab(1);
    r.click_and_draw("Rename");
    r.cx.simulate_input("Slower");
    r.click_and_draw("alternative-menu");
    r.click_and_draw("Rename");
    r.type_keys("escape");
    assert!(!r.is_shown("alternative-tab-name"));
    r.press("space", false);
    assert!(r.is_playing());
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_click_opens_an_alternative_without_its_menu(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow", "Short"], cx);
    let at = r.tab(1).center();
    r.cx.simulate_click(at, Modifiers::control());
    r.frames();
    assert_eq!(r.open_name(), "Slow");
    assert!(!r.is_shown("Rename"));
    r.right_click_tab(0);
    assert!(r.is_shown("Rename"));
}

#[gpui::test]
fn the_menu_of_a_tab_is_about_that_one(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow", "Short", "Live"], cx);
    // The same menu for the open one, whose arrow opens it as well.
    r.click_and_draw("alternative-menu");
    for item in ["Rename", "Delete", "Edit Alternatives…"] {
        assert!(r.is_shown(item), "{item}");
    }
    let tab = r.tab(3);
    let menu = r.cx.debug_bounds("menu-open-alternative-list").unwrap();
    assert!(menu.top() >= tab.bottom(), "it does not cover the tab");
    // It is gray, and says nothing.
    r.click_and_draw("Delete");
    assert_eq!(r.told(), None);
    r.type_keys("escape");
    r.right_click_tab(3);
    r.click_and_draw("Delete");
    assert_eq!(r.told(), None);
    r.type_keys("escape");
    // Main keeps its name and its place.
    r.right_click_tab(0);
    r.click_and_draw("Rename");
    r.click_and_draw("Delete");
    assert!(!r.is_shown("alternative-tab-name"));
    assert_eq!(r.told(), None);
    r.type_keys("escape");
    assert_eq!(r.shown_names(), ["Main", "Slow", "Short", "Live"]);

    let at = r.tab(1).center();
    context_click(r.cx, at);
    r.frames();
    r.click_and_draw("Delete");
    assert_eq!(r.shown_names(), ["Main", "Short", "Live"]);
    assert_eq!(r.open_name(), "Live", "nothing but the menu was opened");
    r.right_click_tab(1);
    r.click_and_draw("Edit Alternatives…");
    assert!(r.is_shown("edit-alternatives"));
}

#[gpui::test]
fn a_name_is_typed_in_its_tab_until_return_or_escape(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow", "Short"], cx);
    r.cx.update(|window, _| window.activate_window());
    r.right_click_tab(1);
    r.click_and_draw("Rename");
    let field = r.cx.debug_bounds("alternative-tab-name").unwrap();
    let tab = r.tab(1);
    assert!(field.left() >= tab.left() && field.right() <= tab.right());
    r.click_and_draw("alternative-tab-name");
    r.type_keys("cmd-a");
    r.cx.simulate_input("Main");
    r.type_keys("enter");
    assert!(r.told().unwrap().contains("this name already"));
    assert!(r.is_shown("alternative-tab-name"));
    r.type_keys("escape");
    assert!(!r.is_shown("alternative-tab-name"));
    assert_eq!(r.shown_names(), ["Main", "Slow", "Short"]);

    r.click_and_draw("alternative-menu");
    r.click_and_draw("Rename");
    r.type_keys("cmd-a");
    r.cx.simulate_input("Shorter");
    r.type_keys("enter");
    assert!(!r.is_shown("alternative-tab-name"));
    assert_eq!(r.shown_names(), ["Main", "Slow", "Shorter"]);
    // The song has the keys again.
    r.press("space", false);
    assert!(r.is_playing());

    // A press on the open one ends it as well.
    r.right_click_tab(1);
    r.click_and_draw("Rename");
    assert!(r.is_shown("alternative-tab-name"));
    r.click_and_draw(TABS[2]);
    assert!(!r.is_shown("alternative-tab-name"));

    // A click on another tab leaves the name as it was.
    r.click_and_draw("alternative-menu");
    r.click_and_draw("Rename");
    r.type_keys("cmd-a");
    r.cx.simulate_input("Slower");
    r.click_and_draw(TABS[0]);
    assert_eq!(r.open_name(), "Main");
    assert!(!r.is_shown("alternative-tab-name"));
    assert_eq!(r.shown_names(), ["Main", "Slow", "Shorter"]);
}

#[gpui::test]
fn leaving_an_untouched_tab_name_keeps_the_name_somebody_else_gave_it(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow"], cx);
    r.cx.update(|window, _| window.activate_window());
    let slow = r.alternatives()[1].id;
    let mut ben = r.join_ben();
    for (enter, name) in [(true, "Slower"), (false, "Slowest")] {
        r.right_click_tab(1);
        r.click_and_draw("Rename");
        assert!(r.is_shown("alternative-tab-name"));
        ben.rename_alternative(slow, name).unwrap();
        r.follow_ben(&mut ben, "the new name is there", |anna, _| {
            anna.alternatives()[1].name == name
        });
        assert!(r.is_shown("alternative-tab-name"));
        if enter {
            r.type_keys("enter");
        } else {
            r.click_and_draw(TABS[0]);
        }
        assert!(!r.is_shown("alternative-tab-name"));
        assert_eq!(r.shown_names(), ["Main", name]);
    }
}

#[gpui::test]
fn the_longest_names_give_way_first(cx: &mut TestAppContext) {
    let names = [
        "Slow",
        "With a Children's Choir",
        "Radio Edit for the Club",
        "Drop D and Eight Slower",
        "Before the Second Verse",
        "Everything Played Live",
        "Demo",
    ];
    let mut r = alternatives::song(&names, cx);
    let widths =
        |r: &mut Rig| -> Vec<Pixels> { (0..=names.len()).map(|it| r.tab(it).size.width).collect() };
    let wide = widths(&mut r);
    let song = r.cx.debug_bounds("song-name").unwrap().size;
    assert_eq!(wide[2], px(118.0), "none is wider than this");
    r.cx.simulate_resize(MIN_WINDOW);
    r.frames();
    let narrow = widths(&mut r);
    // The open one has its arrow as well.
    for short in [0, 1, 7] {
        assert_eq!(narrow[short], wide[short], "{short}");
    }
    assert!(narrow[2] < wide[2]);
    assert!(narrow[2..7].iter().all(|it| *it == narrow[2]), "{narrow:?}");
    let all = [&["song-name"], &TABS[..8], &["add-alternative"]].concat();
    lie_apart(&mut r, 1120.0 - 150.0, &all);
    let name = r.cx.debug_bounds("song-name").unwrap();
    assert!(name.left() >= px(150.0) && name.size == song);
    assert!(!r.is_shown("menu-more-alternatives"));
}

#[gpui::test]
fn one_that_needs_a_newer_moss_is_gray_in_the_menu_of_the_others(cx: &mut TestAppContext) {
    let names: Vec<_> = (1..=12).map(|n| format!("Longer Take {n}")).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let mut r = alternatives::song(&names, cx);
    let [before, last] = [11, 12].map(|place| r.alternatives()[place].id);
    r.open_alternative(before);
    r.press("cmd-d", false);
    let newer = r.document.read_with(r.cx, |w, _| {
        alternatives::from_a_newer_moss(w.session().editor().unsent().last().unwrap())
    });
    r.open_alternative(last);
    (r.document).update(r.cx, |w, cx| w.edit(cx, |e| e.receive([(100_000, newer)])));
    r.tick();
    assert!(r.alternatives()[11].needs_update);
    r.cx.simulate_resize(MIN_WINDOW);
    r.frames();
    r.click_and_draw("menu-more-alternatives");
    r.click_and_draw("Longer Take 11");
    assert_eq!((r.told(), r.open_name()), (None, "Longer Take 12".into()));
}

#[gpui::test]
fn a_menu_holds_the_tabs_without_a_place(cx: &mut TestAppContext) {
    let names: Vec<_> = (1..=12).map(|n| format!("Longer Take {n}")).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let mut r = alternatives::song(&names, cx);
    r.cx.simulate_resize(MIN_WINDOW);
    r.frames();
    let shown = r.tabs();
    assert_eq!(shown.last(), Some(&12), "the open one is always there");
    let count = shown.len();
    assert!((4..12).contains(&count), "{shown:?}");
    assert_eq!(shown[..count - 1], (0..count - 1).collect::<Vec<_>>());
    let ids: Vec<_> = shown.iter().map(|it| TABS[*it]).collect();
    let end = ["menu-more-alternatives", "add-alternative"];
    let all = [&["song-name"], &ids[..], &end].concat();
    lie_apart(&mut r, 1120.0 - 150.0, &all);
    let lefts: Vec<_> = all.iter().map(|id| r.center(id).x).collect();
    assert!(lefts.is_sorted(), "{lefts:?}");

    r.click_and_draw("menu-more-alternatives");
    assert!(!r.is_shown("Longer Take 1") && !r.is_shown("Longer Take 12"));
    for rest in ["Longer Take 10", "Longer Take 11"] {
        assert!(r.is_shown(rest), "{rest}");
    }
    r.click_and_draw("Longer Take 10");
    assert_eq!(r.open_name(), "Longer Take 10");
    assert!(r.has_arrow(10));
    assert_eq!(r.tabs().last(), Some(&10));

    // It goes with its button, and leaves the keys to the song.
    r.click_and_draw("menu-more-alternatives");
    r.cx.simulate_resize(size(px(3000.0), MIN_WINDOW.height));
    r.frames();
    assert_eq!(r.tabs().len(), 13);
    assert!(r.shell(|shell| shell.open_popup.is_none()));
    r.cx.simulate_resize(MIN_WINDOW);
    r.frames();
    assert!(!r.is_shown("Longer Take 11"));

    // The field is wider than the tab. The others give way.
    r.right_click_tab(count - 2);
    r.click_and_draw("Rename");
    assert!(r.is_shown("alternative-tab-name"));
    assert!(r.tabs().len() < count);
    r.type_keys("escape");

    // With an open one in the middle, the row begins with Main as before.
    r.click_and_draw(TABS[1]);
    assert_eq!(r.tabs(), (0..count).collect::<Vec<_>>());
}

#[gpui::test]
fn a_file_that_is_dropped_on_a_tab_does_nothing(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow"], cx);
    let file = r.parts.folder().join("Beat.wav");
    write_wav(&file, &vec![0.25; 4800], 48_000.0, 1, Format::Float32).unwrap();
    let position = r.tab(0).center();
    let song = r.project(Project::clone);
    let paths = gpui::ExternalPaths(vec![file].into());
    for event in [
        gpui::FileDropEvent::Entered { position, paths },
        gpui::FileDropEvent::Pending { position },
        gpui::FileDropEvent::Submit { position },
    ] {
        let is_held = !matches!(event, gpui::FileDropEvent::Submit { .. });
        r.cx.simulate_event(event);
        r.frames();
        if is_held {
            r.open_alternative(ChangeId::MAIN);
            assert!(r.told().unwrap().contains("Let go"));
        }
    }
    r.tick();
    assert_eq!((r.told(), r.open_name()), (None, "Slow".into()));
    assert!(r.project(|p| *p == song));
    // Nothing is left of it that keeps the others closed.
    r.click_and_draw(TABS[0]);
    assert_eq!(r.open_name(), "Main");
}

/// The pointer does not have to come back for the menu bar.
#[gpui::test]
fn a_file_that_is_dragged_over_the_window_does_not_keep_the_song_open(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow"], cx);
    let paths = gpui::ExternalPaths(vec![r.parts.folder().join("Beat.wav")].into());
    let position = r.tab(0).center();
    (r.cx).simulate_event(gpui::FileDropEvent::Entered { position, paths });
    r.cx.simulate_event(gpui::FileDropEvent::Exited);
    r.open_alternative(ChangeId::MAIN);
    assert_eq!((r.told(), r.open_name()), (None, "Main".into()));
}

/// The release would write into the other song. The menu bar works with the keys as well.
#[gpui::test]
fn what_is_held_keeps_the_song_open(cx: &mut TestAppContext) {
    let mut r = alternatives::demo_song(cx);
    let (track, start) = r.clip(DRUMS);
    let from = r.at(start + TICKS_PER_QUARTER, 1);
    let to = r.at(start + 5 * TICKS_PER_QUARTER, 1);
    let fader = r.center("volume");
    for (from, to) in [(from, to), (fader, fader + point(px(0.0), px(30.0)))] {
        r.drag_moves(from, to, Modifiers::default());
        // Out of the window and back. macOS does not say then that something is held.
        r.leaves_the_window();
        (r.cx).simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        r.open_alternative(ChangeId::MAIN);
        assert_eq!(r.open_name(), "Slow");
        assert!(r.told().unwrap().contains("Let go"));
        r.cx.dispatch_action(NewAlternative);
        r.frames();
        assert!(!r.is_shown("new-alternative"));
        r.told();
        r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        r.tick();
    }
    let moved = (track, start + 4 * TICKS_PER_QUARTER);
    assert_eq!(r.clip(DRUMS), moved);

    // Letting go outside of the window counts as well.
    r.drag(to, point(px(-200.0), px(-200.0)));
    r.tick();
    r.open_alternative(ChangeId::MAIN);
    assert_eq!((r.told(), r.open_name()), (None, "Main".into()));
    assert_eq!(r.clip(DRUMS), (track, start));
}

/// While macOS moves the window, it does not have to say when that ends.
#[gpui::test]
fn a_release_that_macos_keeps_does_not_keep_the_song_open(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow"], cx);
    let slow = r.alternatives()[1].id;
    // Beside the buttons, where nothing takes the press.
    let empty = point(px(4.0), px(BELOW_TITLE_ROW + 4.0));
    let none = Modifiers::default();
    for (goes_out, id, name) in [(false, ChangeId::MAIN, "Main"), (true, slow, "Slow")] {
        r.cx.simulate_mouse_down(empty, MouseButton::Left, none);
        match goes_out {
            true => r.leaves_the_window(),
            false => r.cx.simulate_mouse_move(empty, None, none),
        }
        r.open_alternative(id);
        assert_eq!((r.told(), r.open_name()), (None, name.into()));
    }
}

/// Nor does it keep the dialogs away, before the pointer moves again. In a test on a Mac, GPUI has
/// no window to move.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn a_dialog_opens_after_the_window_was_moved(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    for _ in 0..2 {
        r.press("alt-cmd-n", false);
        r.frames();
        assert!(r.timeline(|t| t.dialog.is_some()));
        // Behind the dialog as well as without one.
        let row = r.beside_the_name();
        (r.cx).simulate_mouse_down(row, MouseButton::Left, Modifiers::default());
        r.press("escape", false);
        r.frames();
        assert!(r.timeline(|t| t.dialog.is_none()));
        (r.cx).simulate_mouse_down(row, MouseButton::Left, Modifiers::default());
    }
}

// ---- the card at a tab --------------------------------------------------------

impl Rig<'_> {
    fn rests_at(&mut self, position: Point<Pixels>, time: Duration) -> bool {
        let none = Modifiers::default();
        self.cx.simulate_mouse_move(position, None, none);
        self.lets_pass(time)
    }

    pub(super) fn leaves_the_window(&mut self) {
        self.cx.simulate_event(gpui::MouseExitEvent {
            position: point(px(-1.0), px(10.0)),
            pressed_button: None,
            modifiers: Modifiers::default(),
        });
    }

    fn lets_pass(&mut self, time: Duration) -> bool {
        self.cx.executor().advance_clock(time);
        self.frames();
        self.is_shown("alternative-card")
    }
}

#[gpui::test]
fn the_card_comes_when_the_pointer_rests_and_goes_when_it_leaves(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow", "Short"], cx);
    let tab = r.tab(1);
    let step = point(px(3.0), px(0.0));
    let nearly = REST - Duration::from_millis(1);
    assert!(!r.rests_at(tab.center(), nearly));
    // It has gone on.
    assert!(!r.rests_at(tab.center() + step, nearly));
    assert!(r.lets_pass(Duration::from_millis(1)));
    let card = r.cx.debug_bounds("alternative-card").unwrap();
    assert!(card.top() > tab.bottom());
    assert_eq!(card.center().x, tab.center().x);
    assert!(r.rests_at(tab.center(), Duration::ZERO), "it stays");

    // Each tab has its own, and it has to rest there as well.
    let next = r.tab(2).center();
    assert!(!r.rests_at(next, nearly));
    assert!(r.lets_pass(Duration::from_millis(1)));
    let below = card.center();
    assert!(!r.rests_at(below, Duration::ZERO));
    assert!(!r.lets_pass(REST));

    // The upper edge of the window is next to the tabs.
    assert!(r.rests_at(tab.center(), REST));
    r.leaves_the_window();
    assert!(!r.lets_pass(REST));
}

#[gpui::test]
fn the_card_shows_the_time_of_a_newer_picture(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow"], cx);
    let slow = r.alternatives()[1].id;
    let tab = r.tab(1).center();
    let last = |r: &Rig| {
        r.document
            .read_with(r.cx, |w, _| w.session().editor().last_change(slow))
    };
    let before = date(last(&r));
    assert!(r.rests_at(tab, REST));
    assert!(r.is_shown(format!("alternative-card-date-{before}").leak()));
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            e.set_clock_correction(120_000);
            e.add_track(TrackKind::Audio, "Bass", None)
        })
        .unwrap();
    });
    let after = date(last(&r));
    assert_ne!(before, after);
    r.tick();
    r.frames();
    assert_eq!(r.known(slow).unwrap().picture.tracks, 2);
    assert!(r.is_shown(format!("alternative-card-date-{after}").leak()));
}

#[gpui::test]
fn the_card_keeps_up_with_work_elsewhere_until_the_pointer_leaves(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow"], cx);
    let slow = r.alternatives()[1].id;
    r.open_alternative(ChangeId::MAIN);
    let mut ben = r.join_ben();
    ben.open_alternative(slow).unwrap();
    let tab = r.tab(1).center();
    assert!(r.rests_at(tab, REST));

    let tempo = Bpm::new(84.0).unwrap();
    ben.edit(|e| e.set_bpm(tempo)).unwrap();
    let first = ben.editor().last_change(slow);
    r.follow_ben(&mut ben, "the tempo is there", |anna, _| {
        anna.editor().last_change(slow) == first
    });
    assert_eq!(r.known(slow).unwrap().picture.tempo, (tempo, tempo));
    assert!(r.is_shown("alternative-difference"));

    let track = ben.project().tracks_in_order()[0].id;
    ben.edit(|e| {
        e.set_clock_correction(120_000);
        let take = NewRecording {
            file: FileHash([9; 32]),
            frames: 48_000,
            beat_zero: 0,
            bpm: None,
            follow_tempo: false,
        };
        e.add_recording(track, take, 0, 0, "Voice")
    })
    .unwrap();
    let second = ben.editor().last_change(slow);
    r.follow_ben(&mut ben, "the recording is there", |anna, _| {
        anna.editor().last_change(slow) == second
    });
    assert!(r.is_shown("alternative-card"));
    let known = r.known(slow).unwrap();
    assert_eq!(known.picture.lanes[0].regions.len(), 1);
    assert_ne!(date(first), date(second));
    assert!(r.is_shown(format!("alternative-card-date-{}", date(second)).leak()));

    for regions in [0, 1] {
        if regions == 0 {
            ben.undo(UndoScope::Edits).unwrap();
        } else {
            ben.redo(UndoScope::Edits).unwrap();
        }
        let last = ben.editor().last_change(slow);
        r.follow_ben(&mut ben, "the recording edit is there", |anna, _| {
            anna.editor().last_change(slow) == last
        });
        assert_eq!(
            r.known(slow).unwrap().picture.lanes[0].regions.len(),
            regions
        );
    }
    let known = r.known(slow).unwrap();
    r.leaves_the_window();
    assert!(!r.lets_pass(Duration::ZERO));
    assert!(!r.rests_at(tab, Duration::ZERO));
    let next_tempo = Bpm::new(96.0).unwrap();
    ben.edit(|e| e.set_bpm(next_tempo)).unwrap();
    let third = ben.editor().last_change(slow);
    r.follow_ben(&mut ben, "the next tempo is there", |anna, _| {
        anna.editor().last_change(slow) == third
    });
    assert!(!r.is_shown("alternative-card"));
    assert!(Rc::ptr_eq(&known, &r.known(slow).unwrap()));

    assert!(r.lets_pass(REST));
    r.tick();
    assert_eq!(
        r.known(slow).unwrap().picture.tempo,
        (next_tempo, next_tempo)
    );
}

#[gpui::test]
fn the_card_retries_after_the_log_could_not_be_read(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow"], cx);
    let slow = r.alternatives()[1].id;
    let tab = r.tab(1).center();
    assert!(r.rests_at(tab, REST));
    let before = r.known(slow).unwrap();
    let tempo = Bpm::new(84.0).unwrap();
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.set_bpm(tempo)).unwrap();
    });
    let log = r.parts.song().join("changes.log");
    let aside = log.with_extension("aside");
    std::fs::rename(&log, &aside).unwrap();
    r.tick();
    std::fs::rename(&aside, &log).unwrap();
    assert!(Rc::ptr_eq(&before, &r.known(slow).unwrap()));

    assert!(r.lets_pass(Duration::from_secs(1)));
    r.tick();
    assert_eq!(r.known(slow).unwrap().picture.tempo, (tempo, tempo));
}

#[gpui::test]
fn the_card_shows_the_new_time_when_the_picture_can_no_longer_be_read(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow"], cx);
    let slow = r.alternatives()[1].id;
    let mut newer = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.set_bpm(Bpm::new(84.0).unwrap())).unwrap();
        alternatives::from_a_newer_moss(w.session().editor().unsent().last().unwrap())
    });
    let mut later = Editor::in_memory(r.parts.profile.me().clone());
    later.set_clock_correction(120_000);
    later.set_bpm(Bpm::new(96.0).unwrap()).unwrap();
    newer.id = later.take_outgoing().last().unwrap().id;
    let after = date(newer.id);
    r.open_alternative(ChangeId::MAIN);
    r.tick();
    let tab = r.tab(1).center();
    assert!(r.rests_at(tab, REST));
    assert!(r.is_shown("alternative-difference"));
    assert!(!r.is_shown(format!("alternative-card-date-{after}").leak()));

    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.receive([(100_000, newer)])).unwrap();
        w.edit(cx, |e| e.set_bpm(Bpm::new(108.0).unwrap())).unwrap();
    });
    r.tick();
    r.frames();
    assert!(r.is_shown("alternative-card"));
    assert!(r.known(slow).is_none());
    assert!(!r.is_shown("alternative-difference"));
    assert!(r.is_shown(format!("alternative-card-date-{after}").leak()));
}

#[gpui::test]
fn a_tab_that_no_longer_fits_stops_asking_for_pictures(cx: &mut TestAppContext) {
    let names: Vec<_> = (1..=12).map(|n| format!("Longer Take {n}")).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let mut r = alternatives::song(&names, cx);
    let open = r.alternatives()[12].id;
    r.cx.simulate_resize(size(px(2000.0), WINDOW.height));
    r.frames();
    let tab = r.tab(11).center();
    assert!(r.rests_at(tab, REST));
    r.cx.simulate_resize(MIN_WINDOW);
    r.frames();
    assert!(!r.tabs().contains(&11));
    assert!(!r.is_shown("alternative-card"));

    let known = r.known(open).unwrap();
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.set_bpm(Bpm::new(84.0).unwrap())).unwrap();
    });
    r.tick();
    assert!(Rc::ptr_eq(&known, &r.known(open).unwrap()));
}

#[gpui::test]
fn a_press_takes_the_card_away_until_the_pointer_has_left_the_tab(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow"], cx);
    let tab = r.tab(0).center();
    let aside = r.beside_the_name();
    let step = point(px(3.0), px(0.0));
    assert!(r.rests_at(tab, REST));
    r.click(tab);
    r.frames();
    assert_eq!(r.open_name(), "Main");
    assert!(!r.is_shown("alternative-card"));
    assert!(!r.rests_at(tab + step, REST));
    r.rests_at(aside, REST);
    assert!(r.rests_at(tab, REST));

    // The right button opens the menu.
    r.right_click(tab);
    assert!(!r.lets_pass(REST));
    r.type_keys("escape");
    assert!(!r.rests_at(tab + step, REST));

    // One goes past the tabs with a menu that is open.
    r.click_widget("menu-edit");
    r.frames();
    assert!(!r.rests_at(tab, REST));
    r.type_keys("escape");

    // A dialog that a key has opened.
    r.rests_at(aside, REST);
    assert!(r.rests_at(tab, REST));
    r.cx.dispatch_action(EditAlternatives);
    r.frames();
    assert!(!r.is_shown("alternative-card"));
    assert!(!r.rests_at(tab + step, REST));
}

#[gpui::test]
fn an_open_menu_hides_the_card_of_an_alternative(cx: &mut TestAppContext) {
    let mut r = alternatives::song(&["Slow"], cx);
    let tab = r.tab(0).center();
    assert!(r.rests_at(tab, REST));

    let shell = r.shell.clone();
    shell.update_in(r.cx, |shell, window, cx| {
        let menu = crate::menus::OpenMenu {
            popup: Popup::Alternative(ChangeId::MAIN),
            at: tab,
        };
        shell.open_menu(&menu, window, cx);
    });
    r.frames();
    assert!(r.is_shown("menu-alternative-list"));
    assert!(!r.is_shown("alternative-card"));

    r.type_keys("escape");
    let aside = r.beside_the_name();
    r.rests_at(aside, Duration::ZERO);
    assert!(r.rests_at(tab, REST));
}

#[gpui::test]
fn no_card_comes_in_the_middle_of_a_drag(cx: &mut TestAppContext) {
    let mut r = alternatives::demo_song(cx);
    let start = r.clip(DRUMS).1;
    let from = r.at(start + 100 * T, 1);
    let tab = r.tab(0).center();
    r.drag_moves(from, tab, Modifiers::default());
    assert!(!r.lets_pass(REST));
    r.cx.simulate_mouse_up(tab, MouseButton::Left, Modifiers::default());
    assert!(!r.lets_pass(REST));

    let paths = gpui::ExternalPaths(vec![r.parts.folder().join("Beat.wav")].into());
    r.rests_at(from, REST);
    r.cx.simulate_event(gpui::FileDropEvent::Entered {
        position: tab,
        paths,
    });
    assert!(!r.lets_pass(REST));
    r.cx.simulate_event(gpui::FileDropEvent::Exited);
}

/// Whatever is there, it is inside of the window, and nothing in it is a button.
#[gpui::test]
fn the_card_of_the_last_tab_stays_in_the_smallest_window(cx: &mut TestAppContext) {
    let names: Vec<_> = (1..9).map(|n| format!("A longer name {n}")).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let mut r = alternatives::song(&names, cx);
    r.cx.simulate_resize(MIN_WINDOW);
    r.frames();
    for index in [0, *r.tabs().last().unwrap()] {
        let tab = r.tab(index);
        assert!(r.rests_at(tab.center(), REST));
        let card = r.cx.debug_bounds("alternative-card").unwrap();
        assert!(card.left() >= px(8.0) && card.right() <= MIN_WINDOW.width - px(8.0));
        assert!(card.top() > tab.bottom());
    }
}
