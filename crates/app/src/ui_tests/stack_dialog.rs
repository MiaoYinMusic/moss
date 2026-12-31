//! The Create Track Stack dialog. What a stack does is tested in `stacks`.

use super::*;
use crate::commands::ConvertFolderStack;
use crate::project_window::track_dialogs::Dialog;
use crate::timeline::Tool;
use crate::ui_tests::new_track::click_at_once;
use crate::ui_tests::question::release;
use crate::ui_tests::stacks::{ben_edits, shift, stack};
use crate::widgets::theme;
use gpui::EntityInputHandler;
use moss_project_model::StackKind;

/// The letter, the card, and what they make.
const KINDS: [(&str, &str, StackKind, &str); 2] = [
    ("f", "folder-stack", StackKind::Folder, "Folder 1"),
    ("s", "summing-stack", StackKind::Summing, "Sum 1"),
];
const DRUMS_TRACK: TrackId = TrackId::from_raw(2);
const BASS: TrackId = TrackId::from_raw(3);
const GUITAR: TrackId = TrackId::from_raw(4);

impl Rig<'_> {
    /// For Drums and Bass.
    fn ask_for_stack(&mut self) {
        self.pick(1, Modifiers::default());
        self.pick(2, shift());
        self.open_stack_dialog();
    }

    fn open_stack_dialog(&mut self) {
        self.press("shift-cmd-d", false);
        self.frames();
        assert_eq!(self.chosen_kind(), Some(StackKind::Summing));
    }

    /// The one with the green edge, as long as the dialog is open.
    fn chosen_kind(&mut self) -> Option<StackKind> {
        let edge = self.cx.debug_bounds("chosen-card")?.center();
        let mut kinds = KINDS.into_iter();
        let (_, _, kind, _) = kinds.find(|(_, card, ..)| {
            let card = self.cx.debug_bounds(card).unwrap();
            card.contains(&edge)
        })?;
        Some(kind)
    }

    /// How wide the names of the tracks are that go in. Without any, it says why.
    fn names_width(&mut self) -> Option<Pixels> {
        self.frames();
        let names = self.cx.debug_bounds("stack-tracks");
        assert_eq!(self.is_shown("stack-problem"), names.is_none());
        names.map(|names| names.size.width)
    }

    fn about_stack(&mut self, id: TrackId) -> (StackKind, String, Vec<TrackId>) {
        self.project(|p| {
            let name = p.track(id).unwrap().name.clone();
            (p.stack_kind(id).unwrap(), name, p.subtracks(id).to_vec())
        })
    }

    /// The rows in History.
    fn steps(&mut self) -> Vec<String> {
        let history = (self.document).read_with(self.cx, |w, _| w.session().history());
        history.into_iter().map(|step| step.label).collect()
    }

    fn focused(&mut self) -> Option<gpui::FocusHandle> {
        self.cx.update(|window, cx| window.focused(cx))
    }

    /// Does it while the region in this row is dragged one bar to the right. Moss says why it waits,
    /// and the region lands.
    fn waits_for_a_drag(&mut self, row: usize, act: impl FnOnce(&mut Self)) {
        let none = Modifiers::default();
        let (track, start) = self.clip(DRUMS);
        let from = self.at(start + BAR / 8, row);
        let to = self.at(start + BAR + BAR / 8, row);
        self.drag_moves(from, from + (to - from) * 0.5, none);
        act(self);
        self.frames();
        let told = self.told();
        self.cx.simulate_mouse_move(to, MouseButton::Left, none);
        self.cx.simulate_mouse_up(to, MouseButton::Left, none);
        assert_eq!(self.clip(DRUMS), (track, start + BAR));
        let wanted = "Let go of what you are dragging first.";
        assert_eq!(told.as_deref(), Some(wanted));
    }

    fn press_during_a_drag(&mut self, key: &'static str, row: usize) {
        self.waits_for_a_drag(row, |r| {
            r.press(key, false);
            release(r, key);
        });
    }
}

#[gpui::test]
fn stack_dialog_keys(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let inside = vec![DRUMS_TRACK, BASS];
    // On a PC, Alt+F opens a menu, and Shift+F in place of ⌥F types the letter.
    let modifiers: &[_] = if cfg!(target_os = "macos") {
        &["cmd", "ctrl", "alt"]
    } else {
        &["cmd", "ctrl"]
    };
    for (key, _, kind, name) in KINDS {
        r.ask_for_stack();
        r.makes_none(|r| r.press(key, true));
        for modifier in modifiers {
            r.makes_none(|r| r.press(format!("{modifier}-{key}").leak(), false));
        }
        assert_eq!(r.chosen_kind(), Some(StackKind::Summing));
        let new = r.makes_one(|r| r.press(key, false));
        assert_eq!(r.about_stack(new), (kind, name.into(), inside.clone()));
        r.press("cmd-z", false);
    }

    // Return makes the chosen one, and the arrows choose the other.
    for (keys, kind) in [
        (&["left"][..], StackKind::Folder),
        (&["right"], StackKind::Folder),
        (&["left", "right"], StackKind::Summing),
    ] {
        r.ask_for_stack();
        for key in keys {
            r.makes_none(|r| r.press(key, false));
        }
        assert_eq!(r.chosen_kind(), Some(kind), "{keys:?}");
        r.makes_none(|r| r.press("enter", true));
        let new = r.makes_one(|r| r.press("enter", false));
        assert_eq!(r.about_stack(new).0, kind, "{keys:?}");
        r.press("cmd-z", false);
    }

    r.ask_for_stack();
    r.makes_none(|r| r.press("escape", false));
    assert_eq!(r.chosen_kind(), None);
}

#[gpui::test]
fn a_click_chooses_a_kind_and_a_double_click_creates_the_stack(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    for (_, card, kind, _) in KINDS {
        r.ask_for_stack();
        r.makes_none(|r| r.click_widget(card));
        assert_eq!(r.chosen_kind(), Some(kind));
        let new = r.makes_one(|r| r.click_widget("create-stack"));
        assert_eq!(r.about_stack(new).0, kind);
        r.press("cmd-z", false);
        r.ask_for_stack();
        let place = r.center(card);
        let new = r.makes_one(|r| r.double_click(place));
        assert_eq!(r.about_stack(new).0, kind);
        r.press("cmd-z", false);
    }
    // More clicks before the next frame.
    r.ask_for_stack();
    let create = r.center("create-stack");
    r.makes_one(|r| {
        r.cx.update(|window, cx| {
            for click_count in [1, 1, 2] {
                click_at_once(create, click_count, window, cx);
            }
        });
    });
}

#[gpui::test]
fn letters_are_text_in_the_name_of_a_stack(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.ask_for_stack();
    r.makes_none(|r| r.cx.simulate_keystrokes("tab f->f s->s left right"));
    assert_eq!(r.chosen_kind(), Some(StackKind::Summing));
    let new = r.makes_one(|r| r.press("enter", false));
    let inside = vec![DRUMS_TRACK, BASS];
    assert_eq!(
        r.about_stack(new),
        (StackKind::Summing, "fs".into(), inside)
    );
    r.press("cmd-z", false);

    // Tab goes back to the cards.
    r.ask_for_stack();
    r.makes_none(|r| r.cx.simulate_keystrokes("tab s->s tab"));
    let new = r.makes_one(|r| r.press("f", false));
    let (kind, name, _) = r.about_stack(new);
    assert_eq!((kind, name.as_str()), (StackKind::Folder, "s"));
    r.press("cmd-z", false);

    r.ask_for_stack();
    r.makes_none(|r| r.cx.simulate_keystrokes("tab s->s escape"));
    assert_eq!(r.chosen_kind(), None);
}

/// An input method for Chinese gets its own Return.
#[gpui::test]
fn a_name_that_is_being_composed_keeps_its_keys(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.ask_for_stack();
    r.press("tab", false);
    let name = r.timeline(|t| match &t.dialog {
        Some(Dialog::Stack(form)) => form.name.clone(),
        _ => panic!("no dialog"),
    });
    name.update_in(r.cx, |name, window, cx| {
        name.replace_and_mark_text_in_range(None, "gu", None, window, cx);
    });
    for key in ["enter", "tab", "escape"] {
        r.makes_none(|r| r.press(key, false));
        assert_eq!(r.chosen_kind(), Some(StackKind::Summing), "{key}");
        assert!(name.update(r.cx, |name, _| name.is_composing()), "{key}");
    }
    name.update_in(r.cx, |name, window, cx| {
        name.replace_text_in_range(None, "鼓", window, cx);
    });
    let new = r.makes_one(|r| r.press("enter", false));
    assert_eq!(r.about_stack(new).1, "鼓");
}

#[gpui::test]
fn the_name_and_the_color_of_a_stack_are_part_of_one_step(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let (tracks, mut steps) = (r.all_tracks(), r.steps());
    r.ask_for_stack();
    r.click_and_draw("new-stack-name");
    r.cx.simulate_input("Rhythm");
    r.click_and_draw("new-color-6");
    // A press beside the name gives the letters back.
    let new = r.makes_one(|r| r.press("f", false));
    let (kind, name, _) = r.about_stack(new);
    assert_eq!((kind, name.as_str()), (StackKind::Folder, "Rhythm"));
    let colour = |r: &mut Rig, id| r.project(|p| p.track(id).unwrap().colour);
    assert_eq!(colour(&mut r, new), Some(theme::person(5)));
    steps.push("Create Track Stack".into());
    assert_eq!(r.steps(), steps);
    r.press("cmd-z", false);
    assert_eq!(r.all_tracks(), tracks);

    // The first dot takes the choice back. Spaces are no name.
    r.ask_for_stack();
    r.click_and_draw("new-color-6");
    r.click_and_draw("new-color-0");
    r.click_and_draw("new-stack-name");
    r.cx.simulate_input("  ");
    let new = r.makes_one(|r| r.press("enter", false));
    assert_eq!(colour(&mut r, new), None);
    assert_eq!(r.about_stack(new).1, "Sum 1");
}

#[gpui::test]
fn the_stack_dialog_gives_the_keys_back(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("x", false);
    r.frames();
    let splitter = r.center("splitter");
    r.click(splitter + point(px(0.), px(60.)));
    let before = r.focused();
    r.timeline.update(r.cx, |t, _| t.tool = Tool::Scissors);
    let (tracks, steps) = (r.tracks(), r.steps());
    for leave in [
        (|r: &mut Rig| r.press("escape", false)) as fn(&mut Rig),
        |r| r.click_widget("cancel-track"),
        // Below the title row, which moves the window.
        |r| r.click(point(px(5.), px(BELOW_TITLE_ROW + 5.))),
        |r| r.cx.simulate_keystrokes("tab escape"),
    ] {
        r.open_stack_dialog();
        assert_ne!(r.focused(), before);
        r.click_widget("folder-stack");
        r.makes_none(leave);
        assert_eq!(r.chosen_kind(), None);
        assert_eq!(r.focused(), before);
        assert_eq!((r.tracks(), r.steps()), (tracks.clone(), steps.clone()));
        assert_eq!(r.timeline(|t| t.tool), Tool::Scissors);
    }
    r.open_stack_dialog();
    r.makes_one(|r| r.press("s", false));
    assert_eq!(r.focused(), before);

    // Its menu has the keys before the dialog.
    let track = r.header(1, 40., 40.);
    r.right_click(track);
    r.press("escape", false);
    let before = r.focused();
    r.right_click(track);
    r.press_all(&["down", "down", "down", "down", "enter"]);
    r.frames();
    assert_eq!(r.chosen_kind(), Some(StackKind::Summing));
    r.press("escape", false);
    assert_eq!(r.focused(), before);
}

#[gpui::test]
fn musical_typing_leaves_its_letters_to_the_stack_dialog(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let region = r.at(BAR / 4, 0);
    r.cx.update(|window, _| window.activate_window());
    r.double_click(region);
    r.press("cmd-k", false);
    r.tick();
    let plays = |r: &mut Rig| {
        r.press("a", false);
        r.tick();
        let is_held =
            r.cx.read(|cx| r.shell.read(cx).roll.read(cx).key_is_held(60));
        r.cx.simulate_event(gpui::KeyUpEvent {
            keystroke: Keystroke::parse("a").unwrap(),
        });
        is_held
    };
    assert!(plays(&mut r));
    r.open_stack_dialog();
    assert!(!plays(&mut r));
    r.press("escape", false);
    for (key, _, kind, _) in KINDS {
        r.ask_for_stack();
        let new = r.makes_one(|r| r.press(key, false));
        assert_eq!(r.about_stack(new).0, kind);
        r.press("cmd-z", false);
    }
}

#[gpui::test]
fn the_stack_dialog_counts_a_main_track_once(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let main = stack(&mut r, 1, 2);
    // With its two subtracks.
    r.pick(4, shift());
    assert_eq!(r.tracks().len(), 4);
    r.open_stack_dialog();
    let shown = r.timeline.read_with(r.cx, |t, cx| match &t.dialog {
        Some(Dialog::Stack(form)) => t.tracks_for_stack(form, cx),
        _ => Err("no dialog"),
    });
    assert_eq!(shown, Ok(vec![main, GUITAR]));
    let new = r.makes_one(|r| r.press("s", false));
    let (_, name, inside) = r.about_stack(new);
    assert_eq!((name.as_str(), inside), ("Sum 2", vec![main, GUITAR]));
}

#[gpui::test]
fn the_stack_dialog_shows_what_is_left_of_the_selection(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.ask_for_stack();
    let both = r.names_width();
    ben_edits(&mut r, |e| e.delete_tracks(&[DRUMS_TRACK]).unwrap());
    let one = r.names_width();
    assert!(one.is_some() && one < both, "{one:?} of {both:?}");
    let new = r.makes_one(|r| r.press("enter", false));
    assert_eq!(r.about_stack(new).2, [BASS]);

    r.open_stack_dialog();
    let all = r.all_tracks();
    ben_edits(&mut r, |e| e.delete_tracks(&all).unwrap());
    assert_eq!(r.names_width(), None);
    let banner = |r: &mut Rig| {
        let text = |w: &Workspace| w.notices.banner().map(|notice| notice.text.clone());
        r.document.read_with(r.cx, |w, _| text(w))
    };
    let before = banner(&mut r);
    let card = r.center("folder-stack");
    for act in [
        (|r, _| r.press("enter", false)) as fn(&mut Rig, Point<Pixels>),
        |r, _| r.press("s", false),
        |r, _| r.click_widget("create-stack"),
        |r, card| r.double_click(card),
    ] {
        r.makes_none(|r| act(r, card));
        assert_eq!(r.names_width(), None, "it stays and says why");
    }
    assert_eq!(banner(&mut r), before);
}

/// A finished recording selects its track, and another one takes the place of what is gone.
#[gpui::test]
fn the_stack_dialog_keeps_the_tracks_it_was_opened_for(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.ask_for_stack();
    let both = r.names_width();
    (r.document).update(r.cx, |w, cx| w.select_track(GUITAR, cx));
    assert_eq!(r.names_width(), both);
    let new = r.makes_one(|r| r.press("s", false));
    assert_eq!(r.about_stack(new).2, [DRUMS_TRACK, BASS]);
    r.press("cmd-z", false);

    r.ask_for_stack();
    ben_edits(&mut r, |e| e.delete_tracks(&[DRUMS_TRACK, BASS]).unwrap());
    assert_ne!(r.selected_track(), BASS);
    assert_eq!(r.names_width(), None);
    for key in ["f", "s", "enter"] {
        r.makes_none(|r| r.press(key, false));
    }
}

#[gpui::test]
fn stereo_out_stays_outside_stacks(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let select = |r: &mut Rig, tracks: &[TrackId]| {
        (r.document).update(r.cx, |w, cx| {
            w.select_tracks(tracks[0], tracks, false, cx);
        });
        r.frames();
    };
    // As in the menu.
    select(&mut r, &[TrackId::OUTPUT]);
    r.press("shift-cmd-d", false);
    r.frames();
    assert_eq!(r.chosen_kind(), None);

    select(&mut r, &[BASS, TrackId::OUTPUT]);
    r.open_stack_dialog();
    assert_eq!(r.names_width(), None);
    r.makes_none(|r| r.press("enter", false));
    r.makes_none(|r| r.click_widget("create-stack"));
    r.press("escape", false);
    r.pick(2, Modifiers::default());
    r.open_stack_dialog();
    assert!(r.names_width().is_some());
}

#[gpui::test]
fn many_long_names_do_not_change_the_stack_dialog(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.ask_for_stack();
    let few = r.cx.debug_bounds("new-stack").unwrap().size;
    r.press("escape", false);
    (r.document).update(r.cx, |w, cx| {
        for track in ["Left", "Right", "Middle"] {
            let name = format!("Background Vocals {track}, Doubled in the Chorus");
            w.edit(cx, |e| e.add_track(TrackKind::Audio, &name, None));
        }
    });
    r.frames();
    r.pick(0, Modifiers::default());
    let all = r.all_tracks();
    assert_eq!(all.len(), 11);
    (r.document).update(r.cx, |w, cx| w.select_tracks(all[0], &all, false, cx));
    r.cx.simulate_resize(MIN_WINDOW);
    r.open_stack_dialog();
    let [dialog, names, cancel] =
        ["new-stack", "stack-tracks", "cancel-track"].map(|id| r.cx.debug_bounds(id).unwrap());
    assert_eq!(dialog.size, few);
    assert!(dialog.top() >= px(0.0) && dialog.bottom() <= MIN_WINDOW.height);
    assert!(names.left() > dialog.left() && names.right() < cancel.left());
    let new = r.makes_one(|r| r.press("f", false));
    assert_eq!(r.about_stack(new).2, all);
}

/// ⇧⌘H and ⇧⌘G stay as fast as they were.
#[gpui::test]
fn the_two_commands_ask_nothing(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    for (key, (_, _, kind, name)) in ["shift-cmd-h", "shift-cmd-g"].into_iter().zip(KINDS) {
        r.pick(1, Modifiers::default());
        r.pick(3, MOUSE_COMMAND);
        let new = r.makes_one(|r| r.press(key, false));
        assert_eq!(
            r.about_stack(new),
            (kind, name.into(), vec![DRUMS_TRACK, GUITAR])
        );
        r.press("cmd-z", false);
    }
}

/// GPUI runs a key binding again as long as its key is held. The next stack would take in the one
/// before.
#[gpui::test]
fn a_held_key_makes_one_stack(cx: &mut TestAppContext) {
    hold_the_keys_for_stacks(true, cx);
}

/// It sends each repeat as a new press. Only the release tells them from the next one.
#[cfg(target_os = "linux")]
#[gpui::test]
fn a_held_key_makes_one_stack_on_x11(cx: &mut TestAppContext) {
    hold_the_keys_for_stacks(false, cx);
}

fn hold_the_keys_for_stacks(says_it_repeats: bool, cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    #[cfg(target_os = "linux")]
    if !says_it_repeats {
        super::held_keys::as_on_x11(&mut r);
    }
    for (key, (_, _, kind, name)) in ["shift-cmd-h", "shift-cmd-g"].into_iter().zip(KINDS) {
        let hold = |r: &mut Rig| {
            r.press(key, false);
            for _ in 0..3 {
                r.press(key, says_it_repeats);
            }
            release(r, key);
        };
        let steps = r.steps().len();
        r.pick(1, Modifiers::default());
        r.pick(2, shift());
        let first = r.makes_one(hold);
        let inside = vec![DRUMS_TRACK, BASS];
        assert_eq!(r.about_stack(first), (kind, name.into(), inside));
        assert_eq!(r.steps().len(), steps + 1);

        // The next press counts. The guitar is behind the main track and its two subtracks.
        r.pick(4, Modifiers::default());
        let second = r.makes_one(hold);
        assert_eq!(r.about_stack(second).2, [GUITAR]);
        assert_eq!(r.steps().len(), steps + 2);

        // Not from a text field, a dialog or an open menu.
        for open in [
            (|r| r.edit_tempo()) as fn(&mut Rig),
            |r| r.press("alt-cmd-n", false),
            |r| r.click_widget("menu-snap"),
        ] {
            open(&mut r);
            r.frames();
            r.makes_none(hold);
            r.press("escape", false);
            r.frames();
        }
        r.press("cmd-z", false);
        r.press("cmd-z", false);
    }
}

/// A text field keeps the release of a key to itself. The panel of Musical Typing notices only if
/// it had the keys before the field. The dialog opens with ⌘, which can still be down.
#[gpui::test]
fn a_note_ends_although_a_field_has_the_keys(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let region = r.at(BAR / 4, 0);
    r.cx.update(|window, _| window.activate_window());
    r.double_click(region);
    r.press("cmd-k", false);
    r.click(region);
    let release = |r: &mut Rig, key| {
        r.cx.simulate_event(gpui::KeyUpEvent {
            keystroke: Keystroke::parse(key).unwrap(),
        });
        r.tick();
    };
    let sounds = |r: &mut Rig| {
        let held = |key| {
            r.cx.read(|cx| r.shell.read(cx).roll.read(cx).key_is_held(key))
        };
        [60, 64].map(held)
    };
    r.press("a", false);
    r.press("d", false);
    r.tick();
    assert_eq!(sounds(&mut r), [true, true]);
    r.open_stack_dialog();
    r.press("tab", false);
    release(&mut r, "cmd-a");
    assert_eq!(sounds(&mut r), [false, true], "the other key is still down");
    let name = r.timeline.read_with(r.cx, |t, cx| match &t.dialog {
        Some(Dialog::Stack(form)) => form.name.read(cx).text().to_owned(),
        _ => panic!("no dialog"),
    });
    assert_eq!(name, "");
    r.press("escape", false);
    release(&mut r, "d");
    assert_eq!(sounds(&mut r), [false, false]);
}

/// The dialog would take the region from the pointer, and it would stay where it was.
#[gpui::test]
fn a_dialog_waits_for_the_end_of_a_drag(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("alt-'", false);
    for key in [
        "shift-cmd-d",
        "alt-cmd-n",
        "cmd-backspace",
        "shift-enter",
        "alt-shift-r",
        "shift-'",
    ] {
        r.press_during_a_drag(key, 1);
        assert!(r.timeline(|t| t.dialog.is_none()), "{key}");
        r.press(key, false);
        r.frames();
        assert!(r.timeline(|t| t.dialog.is_some()), "{key}");
        r.press("escape", false);
        r.frames();
    }
}

/// It would come between the others, and all regions but the one under the pointer would stay behind.
#[gpui::test]
fn a_new_track_waits_for_the_end_of_a_drag(cx: &mut TestAppContext) {
    for key in ["alt-cmd-a", "alt-cmd-s", "cmd-d"] {
        let mut r = Rig::new(cx);
        r.makes_none(|r| r.press_during_a_drag(key, 1));
        r.makes_one(|r| r.press(key, false));
    }
}

/// The rows would move under the region, and it would come down on another track, or on the new
/// stack, which cannot hold it.
#[gpui::test]
fn a_stack_waits_for_the_end_of_a_drag(cx: &mut TestAppContext) {
    for key in ["shift-cmd-h", "shift-cmd-g"] {
        let mut r = Rig::new(cx);
        r.makes_none(|r| r.press_during_a_drag(key, 1));
        let stack = r.makes_one(|r| r.press(key, false));
        release(&mut r, key);

        // The new bus is another track. A summing stack has nothing to convert.
        if key == "shift-cmd-h" {
            r.makes_none(|r| r.waits_for_a_drag(2, |r| r.cx.dispatch_action(ConvertFolderStack)));
        }
        let flatten = "shift-cmd-u";
        r.press_during_a_drag(flatten, 2);
        assert!(r.project(|p| p.stack_kind(stack).is_some()));
        r.press(flatten, false);
        assert!(r.project(|p| p.stack_kind(stack).is_none()));
    }
}

/// macOS says then that nothing is held, until the pointer moves again.
#[gpui::test]
fn a_drag_goes_on_outside_of_the_window(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let none = Modifiers::default();
    let (track, start) = r.clip(DRUMS);
    let [from, to] = [0, BAR].map(|way| r.at(start + BAR / 8 + way, 1));
    r.drag_moves(from, to, none);
    r.leaves_the_window();
    r.makes_none(|r| r.press("shift-cmd-h", false));
    r.cx.simulate_mouse_up(to, MouseButton::Left, none);
    assert_eq!(r.clip(DRUMS), (track, start + BAR));
}
