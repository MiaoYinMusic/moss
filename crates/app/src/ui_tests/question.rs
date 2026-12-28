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
