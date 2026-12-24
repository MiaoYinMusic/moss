//! The New Track dialog, and the same cards in an empty song.

use super::*;
use crate::ui_tests::stacks::ben_edits;
use moss_project_model::StackKind;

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

    fn delete_all_tracks(&mut self) {
        let all = self.all_tracks();
        self.document
            .update(self.cx, |w, cx| w.edit(cx, |e| e.delete_tracks(&all)))
            .unwrap();
        self.frames();
    }

    fn all_tracks(&mut self) -> Vec<TrackId> {
        self.project(|p| p.tracks_in_order().iter().map(|t| t.id).collect())
    }

    fn has_dialog(&mut self) -> bool {
        self.timeline(|t| t.dialog.is_some())
    }

    /// The one with the green edge.
    fn chosen_card(&mut self) -> Option<usize> {
        let edge = self.cx.debug_bounds("chosen-card")?.center();
        CARDS.iter().position(|(_, id, _)| {
            let card = self.cx.debug_bounds(id).unwrap();
            card.contains(&edge)
        })
    }

    fn kind(&mut self, track: TrackId) -> TrackKind {
        self.project(|p| p.track(track).unwrap().kind)
    }

    /// Runs `act`, which must make just one track, and gives that track.
    fn makes_one(&mut self, act: impl FnOnce(&mut Self)) -> TrackId {
        let before = self.all_tracks();
        act(self);
        self.frames();
        let mut new = self.all_tracks();
        new.retain(|id| !before.contains(id));
        assert_eq!(new.len(), 1);
        assert_eq!(self.selected_track(), new[0]);
        assert_eq!(self.chosen_card(), None, "the cards are gone");
        assert!(!self.has_dialog());
        new[0]
    }

    fn makes_none(&mut self, act: impl FnOnce(&mut Self)) {
        let before = self.all_tracks();
        act(self);
        self.frames();
        assert_eq!(self.all_tracks(), before);
    }

    fn is_shown(&mut self, selector: &'static str) -> bool {
        self.cx.debug_bounds(selector).is_some()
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
        for key in ["cmd-s", "ctrl-s", "alt-s", "cmd-a", "cmd-b"] {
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
            r.click_widget(menu);
            r.frames();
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
        r.click_widget("new-input");
        r.frames();
        r.press("down", false);
        r.makes_none(|r| r.press("enter", false));
        assert!(!r.is_shown("new-input-0"));
        let new = r.makes_one(|r| r.press("enter", false));
        let input = (r.document).read_with(r.cx, |w, _| w.session().track_input(new));
        assert_eq!(input.to_string(), "Input 2", "{place:?}");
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
    r.click_widget("new-input");
    r.frames();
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

#[gpui::test]
fn an_input_that_is_gone_is_said_and_makes_no_track(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    // Without any device there is nothing to choose, but a track is possible.
    r.open_cards(Place::Dialog);
    r.click_widget("new-input");
    r.frames();
    assert!(!r.is_shown("new-input-0"));
    let new = r.makes_one(|r| r.press("enter", false));
    assert_eq!(r.kind(new), TrackKind::Audio);

    let use_input = |r: &mut Rig, channels| {
        (r.document).update(r.cx, |w, _| w.session_mut().use_offline_input(channels))
    };
    let large = use_input(&mut r, 4);
    r.open_cards(Place::Dialog);
    // It is asked for when the menu opens, also if it came later.
    r.click_widget("new-input");
    r.frames();
    r.click_widget("new-input-2");
    r.frames();
    // The answer comes later than a second Return.
    r.makes_one(|r| {
        for _ in 0..2 {
            let enter = Keystroke::parse("enter").unwrap();
            r.cx.update(|window, cx| window.dispatch_keystroke(enter, cx));
        }
    });
    r.open_cards(Place::Dialog);
    r.click_widget("new-input");
    r.frames();
    r.click_widget("new-input-2");
    r.frames();
    drop(large);
    let _small = use_input(&mut r, 1);
    r.makes_none(|r| r.press("enter", false));
    assert!(r.has_dialog() && r.is_shown("new-track-problem"));
    r.click_widget("new-input");
    r.frames();
    assert!(r.is_shown("new-input-0") && !r.is_shown("new-input-1"));
    r.click_widget("new-input-0");
    r.frames();
    assert!(!r.is_shown("new-track-problem"));
    r.makes_one(|r| r.press("enter", false));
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
        r.click_widget("new-output");
        r.frames();
        r.click_widget(format!("new-output-{line}").leak());
        r.frames();
    };
    choose(&mut r, Some(reverb));
    let bus = r.makes_one(|r| r.press("enter", false));
    assert_eq!(output(&mut r, bus), Some(reverb));

    // By itself it goes where its stack goes.
    let stack = r.document.update(r.cx, |w, cx| {
        let stack = w.change(cx, |s| {
            s.create_track_stack(&[first], StackKind::Summing, "Sum")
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
