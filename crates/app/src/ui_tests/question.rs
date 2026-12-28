//! The question that Moss draws where the system has none, which is on Linux.

use std::cell::Cell;

use super::*;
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

    fn release(r: &mut Rig, key: &'static str) {
        let keystroke = Keystroke::parse(key).unwrap();
        r.cx.simulate_event(gpui::KeyUpEvent { keystroke });
        r.frames();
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
