//! A key that stays down on Linux. X11 sends each repeat as a new press, so only the release
//! tells it from the next one.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::question::release;
use super::*;
use crate::file_dialogs::{self, Wanted};
use crate::timeline::Tool;
use crate::widgets;

pub(super) fn as_on_x11(rig: &mut Rig) {
    rig.cx.update(|_, cx| crate::app_menu::pretend_x11(cx));
}

/// About as long as X11 waits before the first repeat, and then more of them. With the first press
/// that is an even number, so what switches with each of them ends as it was.
pub(super) fn hold(rig: &mut Rig, key: &'static str) {
    rig.press(key, false);
    for wait in [660, 40, 40, 40, 40] {
        rig.cx.executor().advance_clock(Duration::from_millis(wait));
        rig.press(key, false);
    }
}

#[gpui::test]
fn a_held_key_runs_its_command_once_on_x11(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    as_on_x11(&mut rig);
    for is_on in [true, false, true] {
        hold(&mut rig, "space");
        assert_eq!(rig.is_playing(), is_on);
        release(&mut rig, "space");
        hold(&mut rig, "c");
        assert_eq!(rig.is_cycling(), is_on);
        release(&mut rig, "c");
    }
    // A tap of Shift reaches the window as a key of its own, but C is still down.
    rig.press("c", false);
    rig.cx.simulate_modifiers_change(Modifiers::shift());
    rig.cx.simulate_modifiers_change(Modifiers::default());
    hold(&mut rig, "c");
    assert!(!rig.is_cycling());
    // Another key ends the repeats of the last one.
    rig.press("space", false);
    rig.press("c", false);
    assert!(rig.is_cycling() && !rig.is_playing());
    // The older one comes up, and C is still down.
    release(&mut rig, "space");
    rig.press("c", false);
    assert!(rig.is_cycling());
}

/// Ctrl+A selects everything. Ctrl comes up first, and A still repeats.
#[gpui::test]
fn a_letter_that_stays_down_after_its_command_plays_no_note_on_x11(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    as_on_x11(&mut rig);
    rig.press("cmd-k", false);
    rig.tick();
    release(&mut rig, "k");
    let sounding = |rig: &mut Rig| {
        let session = |cx: &gpui::App| rig.document.read(cx).session().held_keys().count();
        rig.cx.read(session)
    };
    rig.press("cmd-a", false);
    for _ in 0..3 {
        rig.cx.executor().advance_clock(Duration::from_millis(40));
        rig.press("a", false);
        assert_eq!(sounding(&mut rig), 0);
    }
    release(&mut rig, "a");
    rig.press("a", false);
    assert_eq!(sounding(&mut rig), 1, "a new press plays");
    release(&mut rig, "a");
    assert_eq!(sounding(&mut rig), 0);
}

/// The first press closes the dialog. The others are not for what lies behind it.
#[gpui::test]
fn a_held_escape_closes_only_the_dialog(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    (rig.timeline).update(rig.cx, |t, _| t.tool = Tool::Scissors);
    let bounce = Box::new(crate::commands::Bounce);
    (rig.cx).update(|window, cx| window.dispatch_action(bounce, cx));
    rig.frames();
    assert!(rig.shell(|shell| shell.bounce_dialog.is_some()));
    rig.press("escape", false);
    rig.frames();
    assert!(rig.shell(|shell| shell.bounce_dialog.is_none()));
    rig.press("escape", true);
    assert_eq!(rig.timeline(|t| t.tool), Tool::Scissors);
    rig.press("escape", false);
    assert_eq!(rig.timeline(|t| t.tool), Tool::Pointer);
}

/// On a French keyboard the dot is the key of the semicolon with Shift, and Shift comes up first.
/// Then that key has another name when it comes up.
#[gpui::test]
fn a_sign_with_shift_counts_each_time_on_x11(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    as_on_x11(&mut rig);
    let mut places = vec![rig.playhead()];
    for _ in 0..3 {
        rig.press(".", false);
        places.push(rig.playhead());
        release(&mut rig, ";");
        rig.cx.executor().advance_clock(Duration::from_millis(300));
    }
    places.dedup();
    assert_eq!(places.len(), 4, "{places:?}");
}

/// There, an input method can send a letter without telling that it comes up.
#[gpui::test]
fn the_same_letter_twice_counts_twice_on_wayland(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    for is_on in [true, false] {
        rig.press("c", false);
        assert_eq!(rig.is_cycling(), is_on);
    }
}

/// A panel is another program, so Moss sees only the repeats of the key that has answered it.
#[gpui::test]
fn the_key_that_answers_a_panel_is_held_on_x11(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    as_on_x11(&mut rig);
    // Enter chooses, and Escape cancels.
    for (key, file) in [("enter", Some("Song.wav")), ("escape", None)] {
        for is_new in [false, true] {
            rig.cx.update(|_, cx| match is_new {
                true => file_dialogs::save(Path::new("Music"), "Song.wav", cx).detach(),
                false => file_dialogs::open(Wanted::Audio, cx).detach(),
            });
            let file = file.map(PathBuf::from);
            match is_new {
                true => rig.cx.simulate_new_path_selection(|_| file),
                false => (rig.cx).simulate_path_prompt_response(|_| file.map(|it| vec![it])),
            }
            rig.cx.run_until_parked();
            for (wait, is_held) in [(660, true), (40, true), (40, false)] {
                if !is_held {
                    release(&mut rig, key);
                }
                (rig.cx.executor()).advance_clock(Duration::from_millis(wait));
                rig.press(key, false);
                let repeats = rig.cx.read(|cx| cx.global::<widgets::Repeats>().0);
                assert_eq!(repeats, is_held, "{key}, {is_new}, {wait}");
            }
            release(&mut rig, key);
        }
    }
}
