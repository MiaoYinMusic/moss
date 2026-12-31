//! The New Track dialog, and the same cards in an empty song.

use super::*;
use crate::commands::OpenAlternative;
use crate::settings::plugins_tab;
use crate::timeline::Tool;
use crate::timeline::global_tracks::Selected;
use crate::ui_tests::stacks::ben_edits;
use gpui::{ScrollDelta, ScrollEvent};
use moss_project_model::{ChangeId, SlotId, StackKind};
use moss_project_session::{PluginFavorites, SessionError};

const CARDS: [(&str, &str, TrackKind); 3] = [
    ("s", "new-instrument", TrackKind::Instrument),
    ("a", "new-audio", TrackKind::Audio),
    ("b", "new-bus", TrackKind::Bus),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Dialog,
    EmptySong,
}

const PLACES: [Place; 2] = [Place::Dialog, Place::EmptySong];

impl Rig<'_> {
    fn open_cards(&mut self, place: Place) {
        match place {
            Place::Dialog => self.press("alt-cmd-n", false),
            Place::EmptySong => self.delete_all_tracks(),
        }
        self.frames();
        assert_eq!(self.chosen_card(), Some(0), "{place:?}");
        assert_eq!(self.has_dialog(), place == Place::Dialog);
    }

    pub(super) fn delete_all_tracks(&mut self) {
        let all = self.all_tracks();
        if !all.is_empty() {
            let delete = |e: &mut moss_project_model::Editor| e.delete_tracks(&all);
            (self.document)
                .update(self.cx, |w, cx| w.edit(cx, delete))
                .unwrap();
        }
        // The panel of an instrument goes, too.
        self.tick();
        self.frames();
    }

    pub(super) fn all_tracks(&mut self) -> Vec<TrackId> {
        self.project(|p| p.tracks_in_order().iter().map(|t| t.id).collect())
    }

    fn has_dialog(&mut self) -> bool {
        self.timeline(|t| t.dialog.is_some())
    }

    /// The one with the green edge.
    pub(super) fn chosen_card(&mut self) -> Option<usize> {
        let edge = self.cx.debug_bounds("chosen-card")?.center();
        CARDS.iter().position(|(_, id, _)| {
            let card = self.cx.debug_bounds(id).unwrap();
            card.contains(&edge)
        })
    }

    fn kind(&mut self, track: TrackId) -> TrackKind {
        self.project(|p| p.track(track).unwrap().kind)
    }

    /// Runs `act`, which must make this many tracks, and gives them.
    fn makes(&mut self, count: usize, act: impl FnOnce(&mut Self)) -> Vec<TrackId> {
        let before = self.all_tracks();
        act(self);
        self.frames();
        let mut new = self.all_tracks();
        new.retain(|id| !before.contains(id));
        assert_eq!(new.len(), count);
        assert_eq!(self.selected_track(), new[0]);
        let selected = (self.document).read_with(self.cx, |w, _| w.session().selected_tracks());
        assert_eq!(selected, new);
        assert_eq!(self.chosen_card(), None, "the cards are gone");
        assert!(!self.has_dialog());
        new
    }

    pub(super) fn makes_one(&mut self, act: impl FnOnce(&mut Self)) -> TrackId {
        self.makes(1, act)[0]
    }

    pub(super) fn makes_none(&mut self, act: impl FnOnce(&mut Self)) {
        let before = self.all_tracks();
        act(self);
        self.frames();
        assert_eq!(self.all_tracks(), before);
    }
}

/// The table in the design, line by line.
#[gpui::test]
fn new_track_keys(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let _interface = (r.document).update(r.cx, |w, _| w.session_mut().use_offline_input(4));
    for place in PLACES {
        for (key, _, kind) in CARDS {
            r.open_cards(place);
            r.makes_none(|r| r.press(key, true));
            let new = r.makes_one(|r| r.press(key, false));
            assert_eq!(r.kind(new), kind, "{place:?} {key}");
        }
        // Return makes the chosen one, and the arrows choose another.
        r.open_cards(place);
        for (key, card) in [("right", 1), ("right", 2), ("right", 0), ("left", 2)] {
            r.makes_none(|r| r.press(key, false));
            assert_eq!(r.chosen_card(), Some(card), "{place:?} {key}");
        }
        r.makes_none(|r| r.press("enter", true));
        let new = r.makes_one(|r| r.press("enter", false));
        assert_eq!(r.kind(new), TrackKind::Bus, "{place:?}");

        // Only plain keys count: ⌘S saves, and is off in a dialog.
        r.open_cards(place);
        let keys = ["cmd-s", "ctrl-s", "alt-s", "cmd-a", "cmd-b"];
        for key in keys {
            r.makes_none(|r| r.press(key, false));
        }
        assert_eq!(r.chosen_card(), Some(0));
        r.makes_none(|r| r.press("escape", false));
        assert_eq!(r.chosen_card().is_some(), place == Place::EmptySong);
        assert!(!r.has_dialog());

        for menu in ["new-input", "new-output"] {
            if place == Place::Dialog {
                r.open_cards(place);
            }
            let line = [menu, "0"].join("-").leak();
            r.click_and_draw(menu);
            assert!(r.is_shown(line), "{place:?} {menu}");
            let card = r.chosen_card();
            for key in ["s", "a", "b", "left", "right"] {
                r.makes_none(|r| r.press(key, false));
            }
            assert_eq!(r.chosen_card(), card);
            assert!(r.is_shown(line));
            r.makes_none(|r| r.press("escape", false));
            assert!(!r.is_shown(line) && r.chosen_card() == card);
            r.press("escape", false);
        }

        // The second line of the menu, without the pointer.
        if place == Place::EmptySong {
            r.makes_one(|r| r.press("enter", false));
        }
        r.open_cards(place);
        r.click_and_draw("new-input");
        r.press("down", false);
        r.makes_none(|r| r.press("enter", false));
        assert!(!r.is_shown("new-input-0"));
        let new = r.makes_one(|r| r.press("enter", false));
        let input = (r.document).read_with(r.cx, |w, _| w.session().track_input(new));
        assert_eq!(input.to_string(), "Input 2", "{place:?}");
    }
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn shift_a_makes_one_audio_track_and_does_not_choose_a_card(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_cards(Place::Dialog);
    r.makes_none(|r| r.press("alt-cmd-a", false));
    assert_eq!(r.chosen_card(), Some(0));
    r.press("escape", false);
    r.frames();

    r.open_cards(Place::EmptySong);
    let audio = r.makes_one(|r| r.press("alt-cmd-a", false));
    assert_eq!(r.kind(audio), TrackKind::Audio);
    r.makes_none(|r| r.press("alt-cmd-a", true));
}

/// Nobody needs the pointer for the setting of a card or for the details.
#[gpui::test]
fn every_field_has_a_key(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let _interface = r.use_inputs(4);
    for place in PLACES {
        r.open_cards(place);
        for row in ["menu-Empty", "new-input-0", "new-output-0"] {
            r.press("down", true);
            r.frames();
            assert!(!r.is_shown(row));
            r.press("down", false);
            r.frames();
            assert!(r.is_shown(row), "{place:?} {row}");
            r.press("escape", false);
            r.frames();
            assert!(!r.is_shown(row));
            r.press("right", false);
        }
        if place == Place::Dialog {
            r.close_cards();
        }
    }

    // Without the details Tab has nowhere to go.
    r.makes_one(|r| r.cx.simulate_keystrokes("tab s"));
    for place in PLACES {
        r.open_details(place);
        r.makes_none(|r| r.cx.simulate_keystrokes("tab s->s a->a tab 2->2"));
        let new = r.makes(2, |r| r.cx.simulate_keystrokes("tab a"));
        assert_eq!(r.names(&new), ["sa 1", "sa 2"], "{place:?}");
        assert_eq!(r.kind(new[0]), TrackKind::Audio);
        r.open_details(place);
        r.makes_none(|r| r.cx.simulate_keystrokes("tab tab shift-tab x->x"));
        let new = r.makes_one(|r| r.cx.simulate_keystrokes("shift-tab b"));
        assert_eq!(r.names(&[new]), ["x"], "{place:?}");
    }
}

#[gpui::test]
fn musical_typing_keeps_its_letters_in_an_empty_song(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.delete_all_tracks();
    r.press("cmd-k", false);
    r.frames();
    for key in ["s", "a", "b"] {
        r.makes_none(|r| r.press(key, false));
        r.cx.simulate_event(gpui::KeyUpEvent {
            keystroke: Keystroke::parse(key).unwrap(),
        });
    }
    r.press("right", false);
    let new = r.makes_one(|r| r.press("enter", false));
    assert_eq!(r.kind(new), TrackKind::Audio);

    // The dialog has the letters for itself.
    r.open_cards(Place::Dialog);
    let new = r.makes_one(|r| r.press("b", false));
    assert_eq!(r.kind(new), TrackKind::Bus);
}

#[gpui::test]
fn a_click_chooses_a_card_and_a_double_click_creates_the_track(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    for place in PLACES {
        for (index, (_, id, kind)) in CARDS.into_iter().enumerate() {
            r.open_cards(place);
            r.makes_none(|r| r.click_widget(id));
            assert_eq!(r.chosen_card(), Some(index), "{place:?}");
            let new = r.makes_one(|r| r.click_widget("create-track"));
            assert_eq!(r.kind(new), kind, "{place:?}");
            r.open_cards(place);
            let card = r.center(id);
            let new = r.makes_one(|r| r.double_click(card));
            assert_eq!(r.kind(new), kind, "{place:?}");
        }
    }
}

#[gpui::test]
fn cancel_changes_nothing_and_gives_the_keys_back(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("x", false);
    r.frames();
    let splitter = r.center("splitter");
    r.click(splitter + point(px(0.), px(60.)));
    let focus = |r: &mut Rig| r.cx.update(|window, cx| window.focused(cx));
    let (before, track) = (focus(&mut r), r.selected_track());
    let steps =
        r.cx.read(|cx| r.document.read(cx).session().history().len());
    for leave in [
        (|r: &mut Rig| r.press("escape", false)) as fn(&mut Rig),
        |r| r.click_widget("cancel-track"),
    ] {
        r.open_cards(Place::Dialog);
        assert_ne!(focus(&mut r), before);
        r.click_widget("new-audio");
        r.makes_none(leave);
        assert!(!r.has_dialog());
        assert_eq!(focus(&mut r), before);
        assert_eq!(r.selected_track(), track);
    }
    assert_eq!(
        r.cx.read(|cx| r.document.read(cx).session().history().len()),
        steps
    );
}

/// The cards lie over the lanes, which must not notice.
#[gpui::test]
fn a_press_on_the_cards_of_an_empty_song_does_not_reach_the_lanes(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_cards(Place::EmptySong);
    let title = r.center("create-track") - point(px(200.), px(0.));
    r.cx.simulate_mouse_down(title, MouseButton::Left, Modifiers::default());
    assert!(r.timeline(|t| t.gesture.is_none()));
    r.cx.simulate_mouse_up(title, MouseButton::Left, Modifiers::default());
    // Beside them the lanes are as before.
    let corner = r.timeline(|t| t.areas.lanes.origin) + point(px(4.), px(4.));
    r.cx.simulate_mouse_down(corner, MouseButton::Left, Modifiers::default());
    assert!(r.timeline(|t| t.gesture.is_some()));
}

fn add_a_track_as_ben(r: &mut Rig) {
    ben_edits(r, |e| {
        e.add_track(TrackKind::Audio, "Ben", None).unwrap();
    });
}

#[gpui::test]
fn the_cards_go_with_the_first_track(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    // One's own, made in another way.
    r.open_cards(Place::EmptySong);
    r.click_widget("new-bus");
    r.makes_one(|r| r.press("alt-cmd-s", false));
    r.open_cards(Place::EmptySong);
    r.click_widget("new-bus");
    r.press("cmd-z", false);
    r.frames();
    assert_eq!(r.all_tracks().len(), 1);
    assert!(r.chosen_card().is_none() && !r.has_dialog());
    // Of somebody else, before anybody here has touched them.
    r.open_cards(Place::EmptySong);
    add_a_track_as_ben(&mut r);
    assert_eq!(r.all_tracks().len(), 1);
    assert!(r.chosen_card().is_none() && !r.has_dialog());
}

#[gpui::test]
fn a_track_of_somebody_else_leaves_the_cards_in_use_alone(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let _interface = (r.document).update(r.cx, |w, _| w.session_mut().use_offline_input(4));
    r.open_cards(Place::EmptySong);
    r.click_and_draw("new-input");
    add_a_track_as_ben(&mut r);
    assert!(r.has_dialog() && r.is_shown("new-input-0"));
    assert_eq!(r.chosen_card(), Some(1));
    r.press("down", false);
    r.makes_none(|r| r.press("enter", false));
    assert!(r.has_dialog() && !r.is_shown("new-input-0"));
    let new = r.makes_one(|r| r.press("a", false));
    assert_eq!(r.kind(new), TrackKind::Audio);
    let input = (r.document).read_with(r.cx, |w, _| w.session().track_input(new));
    assert_eq!(input.to_string(), "Input 2");
}

/// The next letters would make tracks instead.
#[gpui::test]
fn the_cards_never_take_the_keys_from_another_field(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let focus = |r: &mut Rig| r.cx.update(|window, cx| window.focused(cx));
    r.open_cards(Place::EmptySong);
    r.click_and_draw("new-audio");
    r.press("/", false);
    r.cx.simulate_input("1");
    let field = focus(&mut r);
    add_a_track_as_ben(&mut r);
    r.frames();
    assert_eq!(focus(&mut r), field);
    r.makes_none(|r| r.cx.simulate_input("5"));
    r.makes_none(|r| r.cx.simulate_keystrokes("enter"));
    assert_eq!(r.playhead(), (14 * BAR) as f64);
    // Now it is their turn.
    assert!(r.has_dialog());
    assert_eq!(r.chosen_card(), Some(1));
    let new = r.makes_one(|r| r.press("enter", false));
    assert_eq!(r.kind(new), TrackKind::Audio);

    r.open_cards(Place::EmptySong);
    r.click_and_draw("new-bus");
    r.cx.dispatch_action(crate::commands::SaveAsTemplate);
    let field = focus(&mut r);
    add_a_track_as_ben(&mut r);
    r.frames();
    assert_eq!(focus(&mut r), field);
    r.makes_none(|r| r.cx.simulate_keystrokes("s->s a->a b->b"));
    assert!(r.is_shown("template") && !r.has_dialog());
    // The song is empty once more, and nothing of this is lost.
    r.delete_all_tracks();
    assert_eq!(focus(&mut r), field);
    r.cx.simulate_keystrokes("escape");
    r.frames();
    assert!(!r.is_shown("template") && !r.has_dialog());
    assert_eq!(r.chosen_card(), Some(2));
}

#[gpui::test]
fn the_dialog_goes_on_with_the_cards_of_an_empty_song(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_cards(Place::EmptySong);
    r.click_and_draw("new-bus");
    r.press("alt-cmd-n", false);
    r.frames();
    assert!(r.has_dialog());
    assert_eq!(r.chosen_card(), Some(2));
    r.press("escape", false);
    r.frames();
    assert!(!r.has_dialog());
    assert_eq!(r.chosen_card(), Some(2));
    r.press("alt-cmd-n", false);
    r.frames();
    add_a_track_as_ben(&mut r);
    r.makes_none(|r| r.press("escape", false));
    assert!(
        r.chosen_card().is_none() && !r.has_dialog(),
        "only one form"
    );
}

/// Without the frame that usually follows.
pub(super) fn click_at_once(
    position: Point<Pixels>,
    click_count: usize,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) {
    let down = gpui::MouseDownEvent {
        position,
        click_count,
        ..Default::default()
    };
    let up = gpui::MouseUpEvent {
        position,
        click_count,
        ..Default::default()
    };
    window.dispatch_event(gpui::PlatformInput::MouseDown(down), cx);
    window.dispatch_event(gpui::PlatformInput::MouseUp(up), cx);
}

/// Enter is also Go to Beginning.
#[cfg(target_os = "linux")]
#[gpui::test]
fn a_held_enter_adds_one_track_on_x11(cx: &mut TestAppContext) {
    use super::held_keys::{as_on_x11, hold};

    let mut r = Rig::new(cx);
    as_on_x11(&mut r);
    r.press(".", false);
    let playhead = r.playhead();
    assert_ne!(playhead, 0.0);
    for place in PLACES {
        // The one that chooses a line of a menu does not go on to the cards.
        r.open_cards(place);
        r.click_and_draw("new-output");
        assert!(r.is_shown("new-output-0"));
        r.press("down", false);
        r.makes_none(|r| hold(r, "enter"));
        assert!(!r.is_shown("new-output-0"));
        assert_eq!(
            r.chosen_card(),
            Some(2),
            "{place:?}: the bus is still there"
        );
        super::question::release(&mut r, "enter");

        r.makes_one(|r| hold(r, "enter"));
        assert_eq!(r.playhead(), playhead, "{place:?}");
        super::question::release(&mut r, "enter");
    }
    r.press("enter", false);
    assert_eq!(r.playhead(), 0.0, "a new press counts");
}

/// A key that repeats, and a second click before the next frame.
#[gpui::test]
fn what_creates_a_track_does_nothing_more(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press(".", false);
    let playhead = r.playhead();
    assert_ne!(playhead, 0.0);
    for place in PLACES {
        r.open_cards(place);
        r.makes_one(|r| r.press("enter", false));
        r.press("enter", true);
        assert_eq!(r.playhead(), playhead, "{place:?}");

        r.open_cards(place);
        let position = r.center("create-track");
        r.makes_one(|r| {
            r.cx.update(|window, cx| {
                for click_count in [1, 1, 2] {
                    click_at_once(position, click_count, window, cx);
                }
            });
        });
    }
    r.press("enter", false);
    assert_eq!(r.playhead(), 0.0);
}

/// Backspace would take it away, and not the new track.
#[gpui::test]
fn nothing_else_is_selected_after_new_tracks(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    for place in PLACES {
        r.open_cards(place);
        r.timeline.update(r.cx, |t, cx| {
            let marker = t.new_marker(None, cx).unwrap();
            t.globals.selected = Selected::Markers([marker].into());
        });
        r.makes_one(|r| r.press("b", false));
        let markers = r.project(|p| p.markers().len());
        r.press("backspace", false);
        assert_eq!(r.project(|p| p.markers().len()), markers, "{place:?}");
    }
}

#[gpui::test]
fn a_press_beside_the_dialog_only_closes_it(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("x", false);
    r.frames();
    let splitter = r.center("splitter");
    r.click(splitter + point(px(0.), px(60.)));
    let focus = |r: &mut Rig| r.cx.update(|window, cx| window.focused(cx));
    let before = focus(&mut r);
    r.timeline.update(r.cx, |t, _| t.tool = Tool::Scissors);
    (r.document).update(r.cx, |w, cx| w.complain("Something", cx));
    r.open_cards(Place::Dialog);
    r.click(point(px(5.), px(BELOW_TITLE_ROW + 5.)));
    assert!(!r.has_dialog());
    assert_eq!(focus(&mut r), before);
    assert_eq!(r.timeline(|t| t.tool), Tool::Scissors);
    assert!(r.has_notice());
}

#[gpui::test]
fn a_new_track_in_a_closed_stack_opens_it(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let first = r.all_tracks()[0];
    r.document.update(r.cx, |w, cx| {
        let stack = w.change(cx, |s| {
            s.create_track_stack(&[first], StackKind::Folder, "Band", None)
        });
        let stack = stack.unwrap();
        w.session_mut().follow_stacks(false);
        w.toggle_stack(stack, false, false, cx);
        // In the mixer, where it is still open.
        w.select_track(first, cx);
    });
    r.open_cards(Place::Dialog);
    let new = r.makes_one(|r| r.press("a", false));
    let is_shown = |w: &Workspace| {
        let tracks = w.session().visible_tracks(false);
        tracks.iter().any(|track| track.id == new)
    };
    assert!(r.document.read_with(r.cx, |w, _| is_shown(w)));
}

/// The device answers later, and then there is no project to ask any more.
#[gpui::test]
fn a_closed_project_gets_no_new_tracks(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let _interface = r.use_inputs(4);
    r.open_cards(Place::Dialog);
    r.choose_input("new-input-1");
    r.cx.update(|window, cx| {
        let enter = Keystroke::parse("enter").unwrap();
        window.dispatch_keystroke(enter, cx);
    });
    let close = |r: &mut Rig| r.document.update(r.cx, |w, _| w.close().unwrap());
    close(&mut r);
    r.cx.run_until_parked();
}

#[gpui::test]
fn an_open_list_survives_the_end_of_the_project(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_cards(Place::Dialog);
    let position = r.center("new-input");
    let _interface = r.use_inputs(4);
    r.cx.update(|window, cx| click_at_once(position, 1, window, cx));
    r.document.update(r.cx, |w, _| w.close().unwrap());
    r.cx.run_until_parked();
}

#[gpui::test]
fn an_input_that_is_gone_is_said_and_makes_no_track(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    // Without any device there is nothing to choose, but a track is possible.
    r.open_cards(Place::Dialog);
    r.click_and_draw("new-input");
    assert!(!r.is_shown("new-input-0"));
    let new = r.makes_one(|r| r.press("enter", false));
    assert_eq!(r.kind(new), TrackKind::Audio);

    let use_input = |r: &mut Rig, channels| {
        (r.document).update(r.cx, |w, _| w.session_mut().use_offline_input(channels))
    };
    let large = use_input(&mut r, 4);
    r.open_cards(Place::Dialog);
    // It is asked for when the menu opens, also if it came later.
    r.click_and_draw("new-input");
    r.click_and_draw("new-input-2");
    // The answer comes later than a second Return.
    r.makes_one(|r| {
        for _ in 0..2 {
            let enter = Keystroke::parse("enter").unwrap();
            r.cx.update(|window, cx| window.dispatch_keystroke(enter, cx));
        }
    });
    r.open_cards(Place::Dialog);
    r.click_and_draw("new-input");
    r.click_and_draw("new-input-2");
    drop(large);
    let mut small = use_input(&mut r, 1);
    r.makes_none(|r| r.press("enter", false));
    assert!(r.has_dialog() && r.is_shown("new-track-problem"));
    r.click_and_draw("new-input");
    assert!(r.is_shown("new-input-0") && !r.is_shown("new-input-1"));
    r.click_and_draw("new-input-0");
    assert!(!r.is_shown("new-track-problem"));

    // Without any device the list cannot open, so nobody could take the choice back.
    small.disconnect();
    r.tick();
    r.makes_none(|r| r.press("enter", false));
    assert!(r.has_dialog() && r.is_shown("new-track-problem"));
    let new = r.makes_one(|r| r.press("enter", false));
    let input = (r.document).read_with(r.cx, |w, _| w.session().track_input(new));
    assert_eq!(input.to_string(), "Input 1");
}

#[gpui::test]
fn a_bus_goes_to_the_chosen_output_as_long_as_that_exists(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let first = r.all_tracks()[0];
    let reverb = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.add_track(TrackKind::Bus, "Reverb", None))
            .unwrap()
    });
    let output = |r: &mut Rig, id| r.project(|p| p.track(id).unwrap().output);
    // The lines are Stereo Out and then the buses.
    let choose = |r: &mut Rig, bus: Option<TrackId>| {
        let line = r.project(|p| {
            let line = p.buses().iter().position(|b| Some(b.id) == bus);
            line.map_or(0, |line| line + 1)
        });
        r.open_cards(Place::Dialog);
        r.click_and_draw("new-output");
        r.click_and_draw(format!("new-output-{line}").leak());
    };
    choose(&mut r, Some(reverb));
    let bus = r.makes_one(|r| r.press("enter", false));
    assert_eq!(output(&mut r, bus), Some(reverb));

    // By itself it goes where its stack goes.
    let stack = r.document.update(r.cx, |w, cx| {
        let stack = w.change(cx, |s| {
            s.create_track_stack(&[first], StackKind::Summing, "Sum", None)
        });
        w.select_track(first, cx);
        stack.unwrap()
    });
    r.open_cards(Place::Dialog);
    let bus = r.makes_one(|r| r.press("b", false));
    assert_eq!(output(&mut r, bus), Some(stack));
    choose(&mut r, None);
    let bus = r.makes_one(|r| r.press("enter", false));
    assert_eq!(output(&mut r, bus), Some(TrackId::OUTPUT));

    choose(&mut r, Some(reverb));
    ben_edits(&mut r, |e| e.delete_tracks(&[reverb]).unwrap());
    r.makes_none(|r| r.press("enter", false));
    assert!(r.has_dialog() && r.is_shown("new-track-problem"));
}

// ---- the browser of the instruments ----------------------------------------

const SYNTH: &str = "instrument:0";

/// With the plug-ins of the fixture, of which every third one is an instrument.
fn rig_with_plugins<'a>(folder: &support::TempFolder, cx: &'a mut TestAppContext) -> Rig<'a> {
    let library = plugins_tab::preview::fixture(folder.path(), false).unwrap();
    cx.update(|cx| plugins_tab::share(library, cx));
    let r = Rig::new(cx);
    // They all have room in the browser, also in an empty song.
    r.cx.simulate_resize(size(px(1440.0), px(1000.0 + BELOW_TITLE_ROW)));
    r
}

impl Rig<'_> {
    fn open_browser(&mut self) {
        self.click_and_draw("new-slot");
        assert!(self.is_shown("menu-Empty"));
    }

    fn pick_instrument(&mut self, row: &'static str) {
        self.open_browser();
        self.makes_none(|r| r.click_widget(row));
        assert!(!self.is_shown("menu-Empty"));
    }

    fn instrument(&mut self, track: TrackId) -> Option<(SlotId, String)> {
        self.project(|p| {
            let slot = p.instrument(track)?;
            Some((slot.id, slot.device.name().to_owned()))
        })
    }

    fn change_favorites(
        &mut self,
        change: impl FnOnce(&mut PluginFavorites) -> Result<(), SessionError>,
    ) {
        let file = self.parts.profile.plugin_favorites();
        file.change(change).unwrap();
        self.cx.update(|_, cx| crate::favorites::refresh(cx));
        self.frames();
    }

    /// From the top to the bottom.
    fn order(&mut self, rows: &[&'static str]) -> Vec<f32> {
        rows.iter()
            .map(|row| self.cx.debug_bounds(row).unwrap().top().into())
            .collect()
    }
}

#[gpui::test]
fn an_instrument_is_chosen_without_a_slot(cx: &mut TestAppContext) {
    let folder = support::TempFolder::new("new-track-instruments");
    let mut r = rig_with_plugins(&folder, cx);
    for place in PLACES {
        // One of Moss's own opens its panel.
        r.open_cards(place);
        r.click_widget("new-audio");
        r.pick_instrument("menu-Synth");
        assert_eq!(r.chosen_card(), Some(0));
        let new = r.makes_one(|r| r.press("enter", false));
        let (slot, name) = r.instrument(new).unwrap();
        assert_eq!(name, "Synth", "{place:?}");
        let panels = r.shell(|s| s.effects.panels.clone());
        assert!(panels.read_with(r.cx, |p, _| p.is_open(slot.raw())));

        r.open_cards(place);
        r.pick_instrument("menu-Strings");
        let new = r.makes_one(|r| r.press("s", false));
        let (slot, name) = r.instrument(new).unwrap();
        assert_eq!(name, "Strings", "{place:?}");
        r.tick();
        let state = (r.document).read_with(r.cx, |w, _| w.session().slot_state(slot));
        assert!(state.window_is_open, "{place:?}");

        // Empty is there again after something else.
        r.open_cards(place);
        r.pick_instrument("menu-Strings");
        r.pick_instrument("menu-Empty");
        let new = r.makes_one(|r| r.press("enter", false));
        assert_eq!(r.instrument(new), None, "{place:?}");

        // It is only for this kind of track.
        r.open_cards(place);
        r.pick_instrument("menu-Strings");
        let new = r.makes_one(|r| r.press("b", false));
        assert_eq!(r.instrument(new), None);
        if place == Place::Dialog {
            r.press("cmd-z", false);
        }
    }
}

/// The table in the design, for the open browser.
#[gpui::test]
fn the_browser_has_the_keys_for_itself(cx: &mut TestAppContext) {
    let folder = support::TempFolder::new("new-track-keys");
    let mut r = rig_with_plugins(&folder, cx);
    for place in PLACES {
        r.open_cards(place);
        r.open_browser();
        r.makes_none(|r| r.cx.simulate_keystrokes("s->s a->a b->b"));
        r.frames();
        assert!(r.is_shown("no-plugins"), "nothing is called sab");
        r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
        r.cx.simulate_input("strin");
        r.frames();
        assert!(r.is_shown("menu-Strings") && !r.is_shown("menu-Empty"));
        r.makes_none(|r| r.press("enter", false));
        assert!(!r.is_shown("menu-Strings"));

        // The mark begins at what is chosen. Escape closes only the browser.
        r.open_browser();
        r.press("up", false);
        r.makes_none(|r| r.press("escape", false));
        assert!(!r.is_shown("menu-Empty"));
        assert_eq!(r.chosen_card(), Some(0), "{place:?}");
        r.open_browser();
        r.press("up", false);
        r.makes_none(|r| r.press("enter", false));
        let new = r.makes_one(|r| r.press("enter", false));
        assert_eq!(r.instrument(new).unwrap().1, "Limiter", "{place:?}");
    }
}

#[gpui::test]
fn the_browser_lists_each_instrument_once(cx: &mut TestAppContext) {
    let folder = support::TempFolder::new("new-track-order");
    let mut r = rig_with_plugins(&folder, cx);
    r.open_cards(Place::Dialog);
    r.open_browser();
    let own = ["menu-Empty", "menu-Synth", "menu-Drums", "menu-Sampler"];
    let others = ["menu-Concert Grand", "menu-Limiter", "menu-Strings"];
    let order = r.order(&[&own[..], &others[..]].concat());
    assert!(order.is_sorted(), "{order:?}");
    assert!(!r.is_shown("menu-Air Chorus") && !r.is_shown("menu-EQ"));

    // A star moves nothing before the next time.
    let before = r.order(&others);
    r.click_widget("star-Strings");
    r.click_and_draw("star-Synth");
    assert_eq!(r.order(&others), before);
    r.press("escape", false);
    r.open_browser();
    let order = r.order(&["menu-Empty", "menu-Synth", "menu-Drums", "menu-Sampler"]);
    assert!(order.is_sorted(), "{order:?}");
    let order = r.order(&["menu-Sampler", "menu-Strings", "menu-Concert Grand"]);
    assert!(order.is_sorted(), "{order:?}");

    // Search finds the maker, too, and has the starred ones first.
    r.cx.simulate_input("quiet");
    r.frames();
    assert!(!r.is_shown("menu-Synth") && !r.is_shown("menu-Empty"));
    let order = r.order(&["menu-Strings", "menu-Concert Grand"]);
    assert!(order.is_sorted(), "{order:?}");
    r.click_and_draw("clear-search");
    assert!(r.is_shown("menu-Empty"));
}

#[gpui::test]
fn the_browser_and_the_mixer_share_the_stars(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_cards(Place::Dialog);
    r.open_browser();
    r.click_and_draw("filter-Favorites");
    assert!(r.is_shown("no-plugins") && !r.is_shown("menu-Synth"));
    r.click_and_draw("filter-All");
    r.click_and_draw("star-Synth");
    let starred = r.parts.profile.plugin_favorites().current();
    assert!(starred.is_starred(SYNTH));
    r.click_and_draw("filter-Favorites");
    assert!(r.is_shown("menu-Synth") && !r.is_shown("menu-Drums"));
    r.press("escape", false);
    r.press("escape", false);
    r.frames();
    r.cx.update(|window, _| window.activate_window());
    let instrument = r.at(TICKS_PER_QUARTER, 0);
    r.click(instrument);
    r.tick();
    r.frames();
    r.click_and_draw("Instrument");
    assert!(r.is_shown("menu-Favorites") && r.is_shown("menu-Synth"));
}

#[gpui::test]
fn the_arrows_go_through_all_groups(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.change_favorites(|favorites| {
        for number in 1..=12 {
            let group = format!("Group {number}");
            favorites.add_group(&group)?;
            favorites.set_in_group(&group, SYNTH, true)?;
        }
        // Nothing in it fits here.
        favorites.add_group("Effects")?;
        favorites.set_in_group("Effects", "moss:1", true)
    });
    r.open_cards(Place::Dialog);
    r.open_browser();
    assert!(!r.is_shown("filter-Effects"));
    let is_in_view = |r: &mut Rig, pill: &'static str| {
        let pill = r.cx.debug_bounds(pill).unwrap();
        let row = r.cx.debug_bounds("filters").unwrap();
        row.left() <= pill.left() && pill.right() <= row.right()
    };
    assert!(is_in_view(&mut r, "filter-All"));
    assert!(!is_in_view(&mut r, "filter-Group 12"));
    for _ in 0..13 {
        r.press("right", false);
    }
    r.frames();
    assert!(is_in_view(&mut r, "filter-Group 12"));
    assert!(r.is_shown("menu-Synth") && !r.is_shown("menu-Drums"));
    // Round again.
    r.press("right", false);
    r.frames();
    assert!(is_in_view(&mut r, "filter-All") && r.is_shown("menu-Drums"));
    r.press("left", false);
    r.frames();
    assert!(!r.is_shown("menu-Drums"));

    // A search is in all of them, and a group ends it.
    r.cx.simulate_input("dru");
    r.frames();
    assert!(r.is_shown("menu-Drums"));
    assert!(is_in_view(&mut r, "filter-All"));
    r.press("left", false);
    r.frames();
    assert!(r.is_shown("menu-Synth") && !r.is_shown("menu-Drums"));

    // The right button is for the group, as in the menu of a slot.
    let last = r.center("filter-Group 12");
    r.right_click(last);
    r.click_and_draw("delete-plugin-group");
    assert!(!r.is_shown("filter-Group 12"));
    assert!(r.is_shown("menu-Drums"), "back to all");
    r.press("escape", false);
    assert!(r.has_dialog());
}

#[gpui::test]
fn a_plug_in_that_is_gone_is_said_and_makes_no_track(cx: &mut TestAppContext) {
    let folder = support::TempFolder::new("new-track-gone");
    let mut r = rig_with_plugins(&folder, cx);
    r.open_cards(Place::Dialog);
    r.pick_instrument("menu-Strings");
    let library = r.cx.read(|cx| plugins_tab::library(cx).unwrap());
    let path = folder.path().join("Strings.vst3");
    let enable = |r: &mut Rig, on| {
        library.update(r.cx, |library, cx| {
            library.set_enabled(&path, on).unwrap();
            cx.notify();
        });
        r.frames();
    };
    let field = |r: &mut Rig| {
        let form = r.timeline(|t| t.new_track_form().cloned()).unwrap();
        r.cx.read(|cx| form.read(cx).instrument_text(cx))
    };
    enable(&mut r, false);
    assert_eq!(field(&mut r), "Unavailable");
    r.makes_none(|r| r.press("enter", false));
    assert!(r.has_dialog() && r.is_shown("new-track-problem"));
    enable(&mut r, true);
    assert_eq!(field(&mut r), "Strings");
    r.makes_one(|r| r.press("enter", false));

    // This error comes after the plug-in is in its slot.
    r.open_cards(Place::Dialog);
    r.pick_instrument("menu-Strings");
    let cache = folder.path().join("cache");
    std::fs::remove_file(&cache).unwrap();
    std::fs::create_dir_all(cache.join("in-the-way")).unwrap();
    let new = r.makes_one(|r| r.press("enter", false));
    assert_eq!(r.instrument(new).unwrap().1, "Strings");
    let notice = (r.document).read_with(r.cx, |w, _| w.notices.banner().is_some());
    assert!(notice);
}

#[gpui::test]
fn the_open_browser_moves_into_the_dialog(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_cards(Place::EmptySong);
    r.open_browser();
    r.cx.simulate_input("s");
    add_a_track_as_ben(&mut r);
    r.frames();
    assert!(r.has_dialog() && r.is_shown("menu-Synth"));
    r.cx.simulate_input("ampler");
    r.frames();
    assert!(!r.is_shown("menu-Synth"));
    r.makes_none(|r| r.press("enter", false));
    assert!(r.has_dialog() && !r.is_shown("menu-Sampler"));
    // The dialog has the keys now, and gives them back.
    let new = r.makes_one(|r| r.press("s", false));
    assert_eq!(r.instrument(new).unwrap().1, "Sampler");
    r.press("space", false);
    assert!(r.is_playing());
}

// ---- Details ---------------------------------------------------------------

impl Rig<'_> {
    /// They stay unfolded for the next time.
    fn open_details(&mut self, place: Place) {
        self.open_cards(place);
        if !self.is_shown("new-track-name") {
            self.click_and_draw("new-track-details");
        }
        assert!(self.is_shown("new-track-name"), "{place:?}");
    }

    fn close_cards(&mut self) {
        self.makes_none(|r| r.press("escape", false));
    }

    fn use_inputs(&mut self, channels: u16) -> moss_project_session::OfflineInput {
        (self.document).update(self.cx, |w, _| w.session_mut().use_offline_input(channels))
    }

    fn set_default_input(&mut self, first: u16) {
        self.cx
            .update(|_, cx| settings_window::change_settings(cx, |s| s.audio.input_channel = first))
            .unwrap();
    }

    fn choose_input(&mut self, line: &'static str) {
        self.click_and_draw("new-input");
        self.click_and_draw(line);
    }

    fn inputs(&mut self, tracks: &[TrackId]) -> Vec<String> {
        self.document.read_with(self.cx, |w, _| {
            let inputs = tracks.iter().map(|&id| w.session().track_input(id));
            inputs.map(|input| input.to_string()).collect()
        })
    }

    fn armed(&self, tracks: &[TrackId]) -> Vec<bool> {
        tracks.iter().map(|&id| self.state(id).armed).collect()
    }

    fn monitored(&self, tracks: &[TrackId]) -> Vec<bool> {
        self.document.read_with(self.cx, |w, _| {
            let states = tracks.iter().map(|&id| w.session().track_state(id));
            states.map(|state| state.monitoring).collect()
        })
    }

    fn names(&mut self, tracks: &[TrackId]) -> Vec<String> {
        let name = |p: &Project, id: &TrackId| p.track(*id).unwrap().name.clone();
        self.project(|p| tracks.iter().map(|id| name(p, id)).collect())
    }

    fn has_notice(&mut self) -> bool {
        (self.document).read_with(self.cx, |w, _| w.notices.banner().is_some())
    }
}

#[gpui::test]
fn details_are_for_every_new_track(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let _interface = r.use_inputs(8);
    for place in PLACES {
        for (_, card, kind) in CARDS {
            r.open_details(place);
            r.click_widget(card);
            r.click_widget("new-color-6");
            for step in ["fewer-tracks", "more-tracks", "more-tracks", "more-tracks"] {
                r.click_widget(step);
            }
            r.click_widget("fewer-tracks");
            r.click_widget("new-track-name");
            r.cx.simulate_input("Vocal");
            let new = r.makes(3, |r| r.press("enter", false));
            assert_eq!(r.names(&new), ["Vocal 1", "Vocal 2", "Vocal 3"]);
            for &id in &new {
                assert_eq!(r.kind(id), kind);
                let colour = r.project(|p| p.track(id).unwrap().colour);
                assert_eq!(colour, Some(crate::widgets::theme::person(5)));
                assert_eq!(
                    (r.armed(&[id]), r.monitored(&[id])),
                    (vec![false], vec![false])
                );
            }
            // The keys are back, and it was one step.
            r.press("cmd-z", false);
            r.frames();
            let all = r.all_tracks();
            assert!(new.iter().all(|id| !all.contains(id)), "{place:?} {card}");
        }
    }
}

#[gpui::test]
fn the_first_of_many_new_tracks_is_in_view(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_details(Place::Dialog);
    r.click_widget("new-track-number");
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    // There are never more than 64.
    r.cx.simulate_input("99");
    let new = r.makes(64, |r| r.press("enter", false));
    let row = r.all_tracks().iter().position(|id| *id == new[0]).unwrap();
    let first = r.header(row, 4., 4.);
    let lanes = r.timeline(|t| t.areas.lanes);
    assert!((lanes.top()..lanes.bottom()).contains(&first.y));

    for typed in ["0", "x", "-"] {
        r.open_details(Place::Dialog);
        r.click_widget("new-track-number");
        r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
        r.cx.simulate_input(typed);
        r.makes_one(|r| r.press("enter", false));
    }
}

#[gpui::test]
fn the_fields_in_the_details_have_their_keys(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    for place in PLACES {
        r.open_details(place);
        r.click_widget("new-audio");
        r.click_widget("new-track-name");
        r.makes_none(|r| r.cx.simulate_input("sab"));
        for key in ["left", "left", "cmd-s", "right", "left"] {
            r.makes_none(|r| r.press(key, false));
        }
        r.cx.simulate_input("x");
        assert_eq!(r.chosen_card(), Some(1), "{place:?}");
        r.makes_none(|r| r.press("enter", true));
        let new = r.makes_one(|r| r.press("enter", false));
        assert_eq!(r.names(&[new]), ["sxab"]);
        r.press("space", false);
        assert!(r.is_playing(), "{place:?}");
        r.press("space", false);

        // A press beside the fields takes the keys from them.
        r.open_details(place);
        r.click_widget("new-track-name");
        r.cx.simulate_input("x");
        r.click_widget("new-color-2");
        let new = r.makes_one(|r| r.press("b", false));
        assert_eq!(r.names(&[new]), ["x"], "{place:?}");

        for field in ["new-track-name", "new-track-number"] {
            r.open_details(place);
            r.click_widget(field);
            r.cx.simulate_input("2");
            r.makes_none(|r| r.press("escape", false));
            assert!(!r.has_dialog());
            if place == Place::EmptySong {
                // Only the field gives the keys away.
                assert_eq!(r.chosen_card(), Some(0));
                r.makes(if field == "new-track-name" { 1 } else { 2 }, |r| {
                    r.press("b", false)
                });
            }
            r.press("space", false);
            assert!(r.is_playing(), "{place:?} {field}");
            r.press("space", false);
        }
    }
}

#[gpui::test]
fn all_cards_share_one_output(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let reverb = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.add_track(TrackKind::Bus, "Reverb", None))
            .unwrap()
    });
    for (key, _, _) in CARDS {
        for field in ["details-output", "new-output"] {
            r.open_details(Place::Dialog);
            r.click_and_draw(field);
            // The first line is Stereo Out.
            let bus = r.project(|p| p.buses().iter().position(|b| b.id == reverb).unwrap());
            let line = format!("{field}-{}", bus + 1).leak();
            assert!(r.is_shown(line));
            // The list has the keys.
            r.makes_none(|r| r.press("b", false));
            r.click_and_draw(line);
            assert_eq!(
                r.chosen_card(),
                Some(if field == "new-output" { 2 } else { 0 })
            );
            let new = r.makes_one(|r| r.press(key, false));
            assert_eq!(r.project(|p| p.track(new).unwrap().output), Some(reverb));
        }
    }
}

/// Folded in, the choice is kept but nobody sees it.
#[gpui::test]
fn a_hidden_output_is_only_for_a_bus(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let reverb = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| e.add_track(TrackKind::Bus, "Reverb", None))
            .unwrap()
    });
    let output = |r: &mut Rig, id| r.project(|p| p.track(id).unwrap().output);
    for (key, _, kind) in CARDS {
        r.open_details(Place::Dialog);
        r.click_and_draw("new-output");
        let bus = r.project(|p| p.buses().iter().position(|b| b.id == reverb).unwrap());
        r.click_and_draw(format!("new-output-{}", bus + 1).leak());
        r.click_and_draw("new-track-details");
        assert!(!r.is_shown("details-output"));
        let new = r.makes_one(|r| r.press(key, false));
        let is_routed = output(&mut r, new) == Some(reverb);
        assert_eq!(is_routed, kind == TrackKind::Bus, "{key}");
    }

    // Nor can it be in the way.
    r.open_details(Place::Dialog);
    r.click_and_draw("details-output");
    r.click_and_draw("details-output-1");
    r.click_and_draw("new-track-details");
    ben_edits(&mut r, |e| {
        let buses: Vec<_> = e.project().buses().iter().map(|bus| bus.id).collect();
        e.delete_tracks(&buses).unwrap();
    });
    r.makes_one(|r| r.press("s", false));
}

#[gpui::test]
fn several_audio_tracks_get_inputs_side_by_side(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.set_default_input(1);
    let small = r.use_inputs(2);
    // An input that nobody has chosen is not written.
    r.open_details(Place::Dialog);
    r.click_widget("new-audio");
    let alone = r.makes_one(|r| r.press("enter", false));
    assert_eq!(r.inputs(&[alone]), ["Input 2"]);

    r.open_details(Place::Dialog);
    r.choose_input("new-input-0");
    assert!(!r.is_shown("new-track-hint"));
    r.click_widget("more-tracks");
    assert!(!r.is_shown("new-track-hint"), "there are two inputs");
    r.click_widget("more-tracks");
    r.click_widget("new-monitoring");
    r.click_and_draw("new-record-enable");
    assert!(r.is_shown("new-track-hint"));
    let new = r.makes(3, |r| r.press("enter", false));
    assert_eq!(r.inputs(&new), ["Input 1", "Input 2", "Input 2"]);
    assert_eq!(r.armed(&new), [true, true, false]);
    assert_eq!(r.monitored(&new), [true, true, false]);
    assert!(!r.has_notice());

    // The last one still follows Settings.
    r.set_default_input(0);
    assert_eq!(r.inputs(&[alone]), ["Input 1"]);
    assert_eq!(r.inputs(&new), ["Input 1", "Input 2", "Input 1"]);

    // Without a choice they begin at the one in Settings.
    r.open_details(Place::Dialog);
    r.click_widget("more-tracks");
    let new = r.makes(2, |r| r.press("a", false));
    assert_eq!(r.inputs(&new), ["Input 1", "Input 2"]);

    drop(small);
    let large = r.use_inputs(4);
    r.open_details(Place::Dialog);
    r.choose_input("new-input-2");
    r.click_widget("more-tracks");
    drop(large);
    let _tiny = r.use_inputs(1);
    r.makes_none(|r| r.press("enter", false));
    assert!(r.has_dialog() && r.is_shown("new-track-problem"));
    r.click_and_draw("new-monitoring");
    assert!(!r.is_shown("new-track-hint"), "no tracks will be made");
}

#[gpui::test]
fn tracks_that_get_no_input_of_their_own_are_said(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.set_default_input(1);
    let mut small = r.use_inputs(1);
    r.open_details(Place::Dialog);
    r.click_and_draw("new-audio");
    assert!(!r.is_shown("new-track-hint"), "as always");
    r.click_and_draw("more-tracks");
    assert!(r.is_shown("new-track-hint"));
    r.click_widget("new-monitoring");
    let new = r.makes(2, |r| r.press("enter", false));
    assert_eq!(r.inputs(&new), ["Input 2", "Input 2"]);
    assert_eq!(r.monitored(&new), [false, false]);

    // Without any device there is nothing to say about it.
    small.disconnect();
    r.tick();
    r.open_details(Place::Dialog);
    r.click_widget("new-audio");
    r.click_and_draw("more-tracks");
    assert!(!r.is_shown("new-track-hint"));
}

#[gpui::test]
fn a_long_list_begins_at_what_is_chosen_and_ends_in_a_row(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.set_default_input(13);
    let _interface = r.use_inputs(16);
    r.open_cards(Place::Dialog);
    r.click_and_draw("new-input");
    let list = r.bounds("new-input-choices");
    let chosen = r.bounds("new-input-13");
    assert!(list.top() <= chosen.top() && chosen.bottom() <= list.bottom());

    // One sees that there is more.
    r.press("escape", false);
    r.set_default_input(0);
    r.click_and_draw("new-input");
    let list = r.bounds("new-input-choices");
    let is_cut = |r: &mut Rig, line: usize| {
        let row = r.bounds(format!("new-input-{line}").leak());
        row.top() + px(8.0) < list.bottom() && list.bottom() < row.bottom() - px(8.0)
    };
    assert!((0..16).any(|line| is_cut(&mut r, line)), "{list:?}");
}

/// They would record from the same input, and take it from another track.
#[gpui::test]
fn without_their_inputs_new_tracks_do_not_listen(cx: &mut TestAppContext) {
    let parts = support::Rig::without_project("new-track-inputs");
    let mut session = Session::create(&parts.song(), parts.setup()).unwrap();
    let old = session
        .edit(|e| e.add_track(TrackKind::Audio, "Old", None))
        .unwrap();
    let extra = parts.song().join("local-extra");
    let mut r = Rig::with(session, parts, cx);
    let _interface = r.use_inputs(4);
    (r.document).update(r.cx, |w, _| w.session_mut().arm_track(old, true));
    assert_eq!(r.armed(&[old]), [true]);
    let _ = std::fs::remove_file(&extra);
    std::fs::create_dir_all(extra.join("in-the-way")).unwrap();

    r.open_details(Place::Dialog);
    r.choose_input("new-input-1");
    r.click_widget("more-tracks");
    r.click_widget("new-monitoring");
    r.click_widget("new-record-enable");
    let new = r.makes(2, |r| r.press("enter", false));
    assert!(r.has_notice());
    assert_eq!(r.monitored(&new), [false, false]);
    assert_eq!(r.armed(&new), [false, false]);
    assert_eq!(r.armed(&[old]), [true]);
}

#[gpui::test]
fn without_an_input_device_nothing_is_armed(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_details(Place::Dialog);
    assert!(r.is_shown("new-record-enable") && !r.is_shown("new-monitoring"));
    r.click_widget("new-record-enable");
    let new = r.makes_one(|r| r.press("enter", false));
    assert_eq!(r.armed(&[new]), [true], "an instrument has no need of one");

    r.open_details(Place::Dialog);
    r.click_widget("new-audio");
    r.click_widget("new-monitoring");
    r.click_widget("new-record-enable");
    let new = r.makes_one(|r| r.press("enter", false));
    assert_eq!(
        (r.armed(&[new]), r.monitored(&[new])),
        (vec![false], vec![false])
    );
    assert!(!r.has_notice());

    r.open_details(Place::Dialog);
    r.click_and_draw("new-bus");
    assert!(!r.is_shown("new-record-enable") && !r.is_shown("new-monitoring"));
}

#[gpui::test]
fn a_change_calls_off_what_waits_for_the_device(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let _interface = r.use_inputs(4);
    r.open_details(Place::Dialog);
    r.choose_input("new-input-1");
    r.click_widget("new-track-name");
    r.makes_none(|r| {
        let keys = ["enter", "backspace"].map(|key| Keystroke::parse(key).unwrap());
        r.cx.update(|window, cx| {
            window.dispatch_keystroke(Keystroke::parse("x->x").unwrap(), cx);
            for key in keys {
                window.dispatch_keystroke(key, cx);
            }
        });
    });
    assert!(r.has_dialog());
    let new = r.makes_one(|r| r.press("enter", false));
    assert_eq!(r.inputs(&[new]), ["Input 2"]);
}

impl Rig<'_> {
    /// The list of the devices can take a while. What somebody does meanwhile counts.
    fn calls_off(&mut self, act: impl FnOnce(&mut gpui::Window, &mut gpui::App)) {
        self.makes_none(|r| {
            r.cx.update(|window, cx| {
                window.dispatch_keystroke(Keystroke::parse("enter").unwrap(), cx);
                act(window, cx);
            });
        });
    }
}

/// The cards of an empty song stay, and could still make the track.
#[gpui::test]
fn escape_calls_off_what_waits_for_the_device(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let _interface = r.use_inputs(4);
    r.open_details(Place::EmptySong);
    r.choose_input("new-input-1");
    let escape = |window: &mut gpui::Window, cx: &mut gpui::App| {
        window.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx);
    };
    r.press("alt-cmd-n", false);
    r.frames();
    assert!(r.has_dialog());
    r.calls_off(escape);
    assert!(!r.has_dialog());
    r.calls_off(escape);
    r.click_widget("new-track-name");
    r.calls_off(escape);
    assert_eq!(r.chosen_card(), Some(1));
    let new = r.makes_one(|r| r.press("enter", false));
    assert_eq!(r.inputs(&[new]), ["Input 2"]);
}

/// The tracks would land in the other song.
#[gpui::test]
fn another_alternative_calls_off_what_waits_for_the_device(cx: &mut TestAppContext) {
    let mut r = alternatives::demo_song(cx);
    let slow = r.alternatives()[1].id;
    r.open_alternative(ChangeId::MAIN);
    r.delete_all_tracks();
    r.open_alternative(slow);
    let _interface = r.use_inputs(4);
    r.open_details(Place::EmptySong);
    r.choose_input("new-input-1");
    let leave = OpenAlternative { id: ChangeId::MAIN };
    r.calls_off(|window, cx| window.dispatch_action(Box::new(leave), cx));
    assert_eq!(r.open_name(), "Main");
}

/// Or a microphone would open that was not to be seen when Create was pressed.
#[gpui::test]
fn unfolding_the_details_calls_off_what_waits_for_the_device(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let _interface = r.use_inputs(4);
    r.open_details(Place::Dialog);
    r.choose_input("new-input-1");
    r.click_widget("new-monitoring");
    r.click_and_draw("new-track-details");
    let position = r.center("new-track-details");
    r.calls_off(|window, cx| click_at_once(position, 1, window, cx));
    assert!(r.has_dialog() && r.is_shown("new-monitoring"));
}

#[gpui::test]
fn opening_a_list_calls_off_what_waits_for_the_device(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let _interface = r.use_inputs(4);
    r.open_details(Place::Dialog);
    r.choose_input("new-input-1");
    let output = r.center("details-output");
    r.calls_off(|window, cx| click_at_once(output, 1, window, cx));
    assert!(r.is_shown("details-output-0"));
    r.close_cards();
    r.calls_off(|window, cx| {
        window.dispatch_keystroke(Keystroke::parse("down").unwrap(), cx);
    });
    assert!(r.is_shown("new-input-0"));
}

/// The boxes are off as long as there is no device.
#[gpui::test]
fn what_was_shown_as_off_stays_off_when_a_device_comes(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    for device_comes in [false, true] {
        r.open_details(Place::Dialog);
        r.click_widget("more-tracks");
        r.click_widget("new-record-enable");
        r.click_and_draw("new-audio");
        if device_comes {
            let _interface = r.use_inputs(2);
            let new = r.makes(2, |r| r.press("enter", false));
            assert_eq!(r.inputs(&new), ["Input 1", "Input 2"]);
            assert_eq!(r.armed(&new), [false, false]);
        } else {
            // For instruments it still counts.
            r.calls_off(|window, cx| {
                window.dispatch_keystroke(Keystroke::parse("left").unwrap(), cx);
            });
            let new = r.makes(2, |r| r.press("enter", false));
            assert_eq!(r.armed(&new), [true, true]);
        }
    }
}

/// Nobody sees there that a microphone will be heard.
#[gpui::test]
fn what_is_folded_away_opens_no_input(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let _interface = r.use_inputs(4);
    r.open_details(Place::Dialog);
    r.click_widget("new-audio");
    r.click_widget("new-monitoring");
    r.click_widget("new-record-enable");
    r.click_and_draw("new-track-details");
    r.click_widget("new-bus");
    let new = r.makes_one(|r| r.press("a", false));
    assert_eq!(
        (r.armed(&[new]), r.monitored(&[new])),
        (vec![false], vec![false])
    );
}

/// Record Enable lets an input through, too.
#[gpui::test]
fn tracks_without_an_input_of_their_own_are_not_armed(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let _interface = r.use_inputs(2);
    r.open_cards(Place::Dialog);
    let old = r.makes_one(|r| r.press("a", false));
    (r.document).update(r.cx, |w, _| w.session_mut().arm_track(old, true));
    assert_eq!(
        (r.inputs(&[old]), r.armed(&[old])),
        (vec!["Input 1".into()], vec![true])
    );

    r.open_details(Place::Dialog);
    r.choose_input("new-input-1");
    r.click_widget("more-tracks");
    r.click_widget("new-record-enable");
    let new = r.makes(2, |r| r.press("enter", false));
    assert_eq!(r.inputs(&new), ["Input 2", "Input 1"]);
    assert_eq!(r.armed(&new), [true, false]);
    assert_eq!(r.armed(&[old]), [true], "it had this input before");
}

/// "Press Create again to go on without it" is no consent to the next device.
#[gpui::test]
fn without_their_device_new_tracks_do_not_listen_to_another(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut first = r.use_inputs(2);
    r.open_details(Place::Dialog);
    r.choose_input("new-input-0");
    r.click_widget("more-tracks");
    r.click_widget("new-monitoring");
    r.click_widget("new-record-enable");
    first.disconnect();
    r.tick();
    r.makes_none(|r| r.press("enter", false));
    assert!(r.has_dialog() && r.is_shown("new-track-problem"));
    let _next = r.use_inputs(2);
    let new = r.makes(2, |r| r.press("enter", false));
    assert_eq!(r.monitored(&new), [false, false]);
    assert_eq!(r.armed(&new), [false, false]);
}

#[gpui::test]
fn moss_remembers_whether_the_details_are_unfolded(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let folder = r.parts.folder().to_path_buf();
    let kept = || {
        crate::settings::Settings::load(&folder)
            .unwrap()
            .0
            .new_track_details
    };
    r.open_cards(Place::Dialog);
    assert!(!r.is_shown("new-track-name") && !kept());
    r.click_and_draw("new-track-details");
    assert!(r.is_shown("new-track-name") && kept());
    r.close_cards();
    r.open_cards(Place::EmptySong);
    assert!(r.is_shown("new-track-name"));
    r.click_and_draw("new-track-details");
    assert!(!r.is_shown("new-track-name") && !kept());

    // The dialog has its own cards. Those behind it follow.
    r.press("alt-cmd-n", false);
    r.frames();
    assert!(r.has_dialog());
    r.click_and_draw("new-track-details");
    r.close_cards();
    assert!(r.is_shown("new-track-name") && kept());
}

#[gpui::test]
fn a_name_that_is_being_typed_moves_into_the_dialog(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_details(Place::EmptySong);
    r.click_widget("new-track-name");
    r.cx.simulate_input("Vo");
    add_a_track_as_ben(&mut r);
    r.frames();
    assert!(r.has_dialog());
    r.cx.simulate_input("cal");
    let new = r.makes_one(|r| r.press("enter", false));
    assert_eq!(r.names(&[new]), ["Vocal"]);
    r.press("space", false);
    assert!(r.is_playing());
}

/// Or the first letters of the name would be key commands.
#[gpui::test]
fn a_field_that_has_the_keys_moves_into_the_dialog(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    for (field, count, name) in [
        ("new-track-name", 1, "2"),
        ("new-track-number", 2, "Inst 1"),
    ] {
        r.open_details(Place::EmptySong);
        r.click_widget(field);
        add_a_track_as_ben(&mut r);
        r.frames();
        assert!(r.has_dialog(), "{field}");
        r.cx.simulate_input("2");
        let new = r.makes(count, |r| r.press("enter", false));
        assert_eq!(r.names(&new[..1]), [name]);
    }
}

// ---- small windows ---------------------------------------------------------

const DETAILS: [&str; 8] = [
    "new-track-name",
    "new-color-0",
    "new-color-8",
    "details-output",
    "fewer-tracks",
    "more-tracks",
    "new-monitoring",
    "new-record-enable",
];

impl Rig<'_> {
    fn bounds(&mut self, selector: &'static str) -> gpui::Bounds<Pixels> {
        (self.cx.debug_bounds(selector)).unwrap_or_else(|| panic!("missing {selector}"))
    }
}

#[gpui::test]
fn the_dialog_fits_into_the_smallest_window(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_details(Place::Dialog);
    r.click_widget("new-audio");
    let high = r.bounds("new-audio").size.height;
    r.cx.simulate_resize(MIN_WINDOW);
    r.frames();
    // Without the drawing.
    assert_eq!(r.bounds("new-audio").size.height, high - px(70.0));
    let all = [&DETAILS[..], &["new-track-details", "cancel-track"]].concat();
    lie_apart(&mut r, 1120.0, &[&all[..], &["create-track"]].concat());
    for id in all.into_iter().chain(["new-bus", "create-track"]) {
        let bounds = r.bounds(id);
        assert!(
            bounds.top() >= px(0.0) && bounds.bottom() <= MIN_WINDOW.height,
            "{id} {bounds:?}"
        );
    }
    r.makes_one(|r| r.click_widget("create-track"));
}

#[gpui::test]
fn in_a_small_empty_song_one_can_scroll_to_create(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_details(Place::EmptySong);
    r.click_widget("new-audio");
    let lanes = r.timeline(|t| t.areas.lanes);
    let middle = |r: &mut Rig| r.bounds("new-audio").center().x;
    assert_eq!(middle(&mut r), lanes.center().x);

    r.cx.simulate_resize(MIN_WINDOW);
    (r.shell.clone()).update(r.cx, |shell, cx| {
        shell.layout.inspector = true;
        shell.layout.show_side(Side::People);
        cx.notify();
    });
    r.click_and_draw("mixer-toggle");
    let (headers, lanes) = r.timeline(|t| (t.areas.headers, t.areas.lanes));
    assert!(
        lanes.size.width < px(600.0) && lanes.size.height < px(200.0),
        "{lanes:?}"
    );
    // Over the headers, too.
    assert_eq!(middle(&mut r), (headers.left() + lanes.right()) / 2.0);
    for (_, card, _) in CARDS {
        assert!(r.bounds(card).size.width >= px(180.0), "{card}");
    }
    let all = [&DETAILS[..], &["new-instrument", "new-bus", "create-track"]].concat();
    for id in all {
        let bounds = r.bounds(id);
        let is_in = bounds.left() >= headers.left() && bounds.right() <= lanes.right();
        assert!(is_in, "{id} {bounds:?} {lanes:?}");
    }

    for id in ["new-record-enable", "create-track"] {
        let create = r.bounds(id);
        assert!(!lanes.contains(&create.center()), "{id}");
        r.cx.simulate_event(ScrollEvent {
            position: lanes.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), lanes.center().y - create.center().y)),
            ..Default::default()
        });
        r.frames();
        let create = r.bounds(id);
        assert!(
            create.top() >= lanes.top() && create.bottom() <= lanes.bottom(),
            "{id}"
        );
    }
    r.makes_one(|r| r.click_widget("create-track"));
}

#[gpui::test]
fn the_browser_leaves_its_field_free(cx: &mut TestAppContext) {
    let folder = support::TempFolder::new("new-track-room");
    let mut r = rig_with_plugins(&folder, cx);
    for window in [WINDOW, size(px(1440.0), px(700.0)), MIN_WINDOW] {
        r.cx.simulate_resize(window);
        let height = window.height;
        for place in PLACES {
            r.open_cards(place);
            r.open_browser();
            r.frames();
            let (field, browser) = (r.bounds("new-slot"), r.bounds("browser"));
            assert!(
                !browser.intersects(&field),
                "{place:?} {height}: {browser:?}"
            );
            assert!(browser.top() >= px(0.0) && browser.bottom() <= height);
            assert!(browser.right() <= window.width);
            assert!(r.is_shown("menu-Sampler"), "{place:?} {height}");
            // The marked row stays in view at any height.
            for _ in 0..8 {
                r.press("down", false);
            }
            r.frames();
            assert!(r.is_shown("menu-Strings"), "{place:?} {height}");
            r.press("escape", false);
            r.press("escape", false);
            r.frames();
            if place == Place::EmptySong {
                r.makes_one(|r| r.press("s", false));
            }
        }
    }
}

#[gpui::test]
fn the_cards_have_room_beside_all_global_tracks(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_cards(Place::EmptySong);
    r.cx.simulate_resize(MIN_WINDOW);
    r.timeline.update(r.cx, |t, cx| {
        t.globals.is_shown = true;
        cx.notify();
    });
    r.click_and_draw("mixer-toggle");
    let area = r.bounds("first-track");
    let lanes = r.timeline(|t| t.areas.lanes);
    assert!(lanes.size.height < px(10.0), "{lanes:?}");
    assert!(area.size.height > px(80.0), "{area:?}");
}

#[gpui::test]
fn the_cards_and_the_punch_range_share_an_empty_song(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_cards(Place::EmptySong);
    let cards = r.bounds("first-track");
    r.press("ctrl-alt-cmd-p", false);
    r.frames();
    assert!(r.transport().punch_is_on);
    assert_eq!(r.bounds("first-track"), cards);
    for (globals, is_low) in [(false, false), (true, false), (true, true)] {
        if is_low {
            r.cx.simulate_resize(MIN_WINDOW);
            r.click_and_draw("mixer-toggle");
        }
        r.timeline.update(r.cx, |t, cx| {
            t.globals.is_shown = globals;
            cx.notify();
        });
        r.frames();
        let areas = r.timeline(|t| t.areas);
        assert!(areas.punch.size.height > px(0.0));
        assert!(areas.punch.bottom() <= areas.seek.top());
        assert!(areas.seek.bottom() <= r.bounds("first-track").top());
        (r.document)
            .update(r.cx, |w, _| w.session_mut().set_punch(Some((0, BAR)), true))
            .unwrap();
        r.tick();
        r.frames();
        let (from, to) = (r.in_punch_strip(2 * BAR), r.in_punch_strip(3 * BAR));
        r.drag(from, to);
        assert_eq!(r.transport().active_punch(), Some((2 * BAR, 3 * BAR)));
        let away = r.in_punch_strip(4 * BAR);
        r.drag(to - point(px(1.0), px(0.0)), away);
        assert_eq!(r.transport().active_punch(), Some((2 * BAR, 4 * BAR)));
        assert!(r.is_shown("create-track"));
    }

    // There is nothing to record on yet, and the keys are still for the cards.
    r.makes_none(|r| r.press("r", false));
    assert!(!r.transport().recording);
    r.makes_none(|r| r.press("right", false));
    assert_eq!(r.chosen_card(), Some(1));
    let new = r.makes_one(|r| r.press("enter", false));
    assert_eq!(r.kind(new), TrackKind::Audio);
    assert_eq!(r.transport().active_punch(), Some((2 * BAR, 4 * BAR)));
    r.press("cmd-z", false);
    r.frames();
    assert!(r.all_tracks().is_empty() && r.is_shown("create-track"));
    assert_eq!(r.transport().active_punch(), Some((2 * BAR, 4 * BAR)));
}

#[gpui::test]
fn the_cards_make_room_for_a_file(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.open_cards(Place::EmptySong);
    r.click_and_draw("new-bus");
    let position = r.timeline(|t| t.areas.lanes.center());
    let paths = gpui::ExternalPaths([r.parts.folder().join("Loop.wav")].into_iter().collect());
    (r.cx).simulate_event(gpui::FileDropEvent::Entered { position, paths });
    (r.cx).simulate_event(gpui::FileDropEvent::Pending { position });
    r.frames();
    assert!(!r.is_shown("create-track"));
    r.cx.simulate_event(gpui::FileDropEvent::Exited);
    r.frames();
    assert_eq!(r.chosen_card(), Some(2));
}
