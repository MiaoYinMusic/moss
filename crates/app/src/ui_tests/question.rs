//! The question that Moss draws where the system has none, which is on Linux.

use std::cell::Cell;

use super::*;
use crate::commands::{DeleteSelection, SaveAs, Share, ToggleCallMicrophone};
use crate::file_dialogs;

fn ask(r: &mut Rig) -> Rc<Cell<Option<usize>>> {
    let given = Rc::new(Cell::new(None));
    let answer = given.clone();
    r.cx.update(|window, cx| {
        cx.set_prompt_builder(file_dialogs::question);
        let buttons = &[n!("Delete"), n!("As It Is"), n!("Cancel")];
        let asked = file_dialogs::ask("Delete it?", Some("It is gone then."), buttons, window, cx);
        cx.spawn(async move |_| given.set(asked.await)).detach();
    });
    r.frames();
    answer
}

#[gpui::test]
fn a_question_takes_the_keys_and_covers_the_song(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let clip = r.at(100 * T, 1);
    type Way = fn(&mut Rig);
    let ways: [(usize, Way); 3] = [
        (0, |r| r.press("enter", false)),
        (1, |r| r.click_widget("answer-1")),
        (2, |r| r.press("escape", false)),
    ];
    for (expected, way) in ways {
        let answer = ask(&mut r);
        r.click(clip);
        r.cx.simulate_keystrokes("backspace space");
        // The one that has opened it, for example in a dialog.
        r.press("enter", true);
        assert_eq!(r.project(|p| p.clips().len()), 40);
        assert_eq!((r.selected(), r.is_playing()), (vec![], false));
        assert!(r.is_shown("question"));

        way(&mut r);
        r.frames();
        assert!(!r.is_shown("question"));
        assert_eq!(answer.get(), Some(expected));
    }
    r.cx.simulate_keystrokes("space");
    assert!(r.is_playing(), "the song has its keys again");
}

#[gpui::test]
fn a_question_takes_the_menu_commands_from_its_own_window_until_the_answer(
    cx: &mut TestAppContext,
) {
    let mut r = Rig::new(cx);
    r.cx.dispatch_action(Share);
    r.frames();
    let can_save_as = |r: &mut Rig| {
        r.cx.update(|window, cx| {
            assert!(window.is_action_available(&ToggleCallMicrophone, cx));
            window.is_action_available(&SaveAs, cx)
        })
    };
    assert!(can_save_as(&mut r));

    let mut other = r.cx.add_empty_window().clone();
    for in_other_window in [false, true] {
        let asking = if in_other_window {
            &mut other
        } else {
            &mut *r.cx
        };
        asking.update(|window, cx| {
            file_dialogs::ask("Replace it?", None, &[n!("Cancel")], window, cx).detach();
        });
        r.frames();
        assert_eq!(can_save_as(&mut r), in_other_window);
        r.cx.simulate_prompt_answer("Cancel");
        r.frames();
        assert!(can_save_as(&mut r));
    }
}

#[gpui::test]
fn an_open_question_keeps_menu_commands_from_the_notes(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let body = r.at(BAR / 4, 0);
    r.double_click(body);
    r.tick();
    r.press("cmd-a", false);
    let source = r.project(|p| p.clip(MIDI).unwrap().source);
    let notes = r.project(|p| p.notes(source).len());
    assert!(notes > 0);

    r.cx.update(|window, cx| {
        file_dialogs::ask("Replace it?", None, &[n!("Cancel")], window, cx).detach();
    });
    r.frames();
    r.cx.dispatch_action(DeleteSelection);
    assert_eq!(r.project(|p| p.notes(source).len()), notes);
    r.press("backspace", false);
    assert_eq!(r.project(|p| p.notes(source).len()), notes);

    r.cx.simulate_prompt_answer("Cancel");
    r.frames();
    r.cx.dispatch_action(DeleteSelection);
    assert!(r.project(|p| p.clip(MIDI).is_some()));
    assert_eq!(r.project(|p| p.notes(source).len()), 0);
}

pub(super) fn release(r: &mut Rig, key: &'static str) {
    let keystroke = crate::commands::pressed_keystroke(key);
    r.cx.simulate_event(gpui::KeyUpEvent { keystroke });
    r.frames();
}

/// Plays a note with Musical Typing while the tracks have the focus.
fn hold_a_note(r: &mut Rig) {
    r.press("cmd-k", false);
    let clip = r.at(100 * T, 1);
    r.click(clip);
    r.press("a", false);
    assert_eq!(held(r), [60]);
}

fn held(r: &Rig) -> Vec<u8> {
    r.cx.read(|cx| r.document.read(cx).session().held_keys().collect())
}

/// The key comes up while the question is open, or after the mouse has answered it.
#[gpui::test]
fn a_held_note_ends_when_a_question_opens(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut sounding = Vec::new();
    for up_first in [true, false] {
        hold_a_note(&mut r);
        let answer = ask(&mut r);
        if up_first {
            release(&mut r, "a");
        }
        r.click_widget("answer-2");
        r.frames();
        assert_eq!(answer.get(), Some(2));
        if !up_first {
            release(&mut r, "a");
        }
        sounding.push(held(&r));
        // Closing the keyboard ends every note.
        r.press("cmd-k", false);
        assert!(held(&r).is_empty());
    }
    assert_eq!(sounding, [[0; 0]; 2]);
}

/// Quitting asks in the window of a project that could not be closed well. The Bounce window goes
/// with the project, and the field in it loses the keys then.
#[gpui::test]
fn a_question_can_come_after_the_project_is_closed(cx: &mut TestAppContext) {
    for bounces in [false, true] {
        let mut r = Rig::new(cx);
        r.cx.update(|window, _| window.activate_window());
        if bounces {
            r.press("cmd-b", false);
            assert!(r.cx.debug_bounds("bounce").is_some());
        }
        let closed = r.document.update(r.cx, |w, cx| {
            cx.notify();
            w.close()
        });
        closed.unwrap();
        let answer = ask(&mut r);
        r.click_widget("answer-0");
        r.frames();
        assert_eq!(answer.get(), Some(0));
    }
}

/// GPUI hangs a question below the layer that it has drawn last over the window. With a menu, Enter
/// ran an item of the menu, and Escape closed the menu and not the question.
#[gpui::test]
fn a_question_has_the_keys_while_a_menu_is_open(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.click_widget("menu-snap");
    for (key, expected) in [("enter", 0), ("escape", 2)] {
        let answer = ask(&mut r);
        r.cx.simulate_keystrokes("down");
        r.press(key, false);
        r.frames();
        assert_eq!(answer.get(), Some(expected), "{key}");
        assert!(r.is_shown("menu-snap-list"), "it is still open");
    }
}

#[cfg(target_os = "linux")]
mod with_the_strip {
    use super::*;

    fn rig(cx: &mut TestAppContext) -> Rig<'_> {
        let menus = crate::commands::app_menus(&[], &[], &[], None, Default::default());
        cx.update(|cx| cx.set_menus(menus));
        Rig::new(cx)
    }

    fn press_and_release(r: &mut Rig, key: &'static str) {
        r.cx.simulate_keystrokes(key);
        release(r, key);
    }

    #[gpui::test]
    fn an_open_menu_leaves_the_keys_to_a_question(cx: &mut TestAppContext) {
        let mut r = rig(cx);
        let clip = r.at(100 * T, 1);
        for goes_away in [false, true] {
            r.cx.update(|window, _| window.activate_window());
            r.click(clip);
            press_and_release(&mut r, "f10");
            assert!(r.is_shown("app-menu-list"));
            let answer = ask(&mut r);
            if goes_away {
                // The menu closes then.
                r.cx.deactivate_window();
                r.cx.update(|window, _| window.activate_window());
                r.frames();
            }
            for key in ["space", "backspace", "f10"] {
                press_and_release(&mut r, key);
            }
            assert!(!r.is_playing());
            assert_eq!(r.project(|p| p.clips().len()), 40);
            assert_eq!(answer.get(), None);
            press_and_release(&mut r, "escape");
            assert_eq!(answer.get(), Some(2), "goes away: {goes_away}");
            assert_eq!(r.is_shown("app-menu-list"), !goes_away);
            if !goes_away {
                press_and_release(&mut r, "escape");
            }
        }
        press_and_release(&mut r, "space");
        assert!(r.is_playing(), "the song has its keys again");
    }

    /// That one is drawn after all others.
    #[gpui::test]
    fn a_menu_of_a_menu_leaves_them_to_a_question_too(cx: &mut TestAppContext) {
        let mut r = rig(cx);
        r.open_slot("Audio FX");
        r.context("menu-EQ");
        press_and_release(&mut r, "f10");
        assert!(r.is_shown("favorite") && r.is_shown("app-menu-list"));
        let answer = ask(&mut r);
        press_and_release(&mut r, "escape");
        assert_eq!(answer.get(), Some(2));
    }

    /// The start window has the question when both are open.
    #[gpui::test]
    fn a_held_note_ends_when_another_window_asks(cx: &mut TestAppContext) {
        let mut r = rig(cx);
        let mut other = r.cx.add_empty_window().clone();
        r.cx.update(|window, _| window.activate_window());
        r.frames();
        hold_a_note(&mut r);
        other.update(|window, cx| {
            cx.set_prompt_builder(file_dialogs::question);
            file_dialogs::ask("It is gone.", None, &[n!("OK")], window, cx).detach();
        });
        release(&mut r, "a");
        assert!(held(&r).is_empty());
    }

    /// Musical Typing takes the release of its keys. The menus have to hear of it all the same, or the
    /// question that the mouse opens next takes the key for one that is still down.
    #[gpui::test]
    fn a_note_comes_again_right_after_a_question(cx: &mut TestAppContext) {
        let mut r = rig(cx);
        hold_a_note(&mut r);
        release(&mut r, "a");
        ask(&mut r);
        r.click_and_draw("answer-2");
        r.press("a", false);
        assert_eq!(held(&r), [60]);
    }

    /// X11 sends the repeats of a key as new presses.
    fn repeat(r: &mut Rig, key: &'static str) {
        for _ in 0..5 {
            r.cx.executor().advance_clock(Duration::from_millis(500));
            r.cx.simulate_keystrokes(key);
        }
        r.frames();
    }

    #[gpui::test]
    fn a_key_opens_or_answers_one_question_until_it_comes_up(cx: &mut TestAppContext) {
        let mut r = rig(cx);
        r.cx.simulate_keystrokes("enter");
        let answer = ask(&mut r);
        repeat(&mut r, "enter");
        assert_eq!(answer.get(), None);
        release(&mut r, "enter");

        (r.document).update(r.cx, |w, cx| w.with_session(cx, |s| s.seek(480)));
        r.cx.simulate_keystrokes("enter");
        repeat(&mut r, "enter");
        assert_eq!(answer.get(), Some(0), "a new press counts");
        assert_eq!(r.playhead(), 480.0, "Enter is also Go to Beginning");
        release(&mut r, "enter");
        r.cx.simulate_keystrokes("enter");
        assert_eq!(r.playhead(), 0.0);
        release(&mut r, "enter");

        // The mouse has opened this one, so nothing is held.
        let answer = ask(&mut r);
        press_and_release(&mut r, "enter");
        assert_eq!(answer.get(), Some(0));
    }
}
