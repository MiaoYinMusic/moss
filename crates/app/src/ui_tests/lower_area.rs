//! The mixer and region editors return to the view they replaced.

use gpui::Focusable;
use moss_project_session::SlotStatus;

use super::fields::focused;
use super::*;
use crate::commands::{ToggleEditor, ToggleMixer};
use crate::project_window::layout::SavedWindow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Tracks,
    Mixer,
    Roll,
    Audio,
}

use View::{Audio, Mixer, Roll, Tracks};

fn drawn(r: &mut Rig, view: View) {
    r.frames();
    // The inspector has a small mixer, too. This edge is only there above an open area.
    assert_eq!(r.is_shown("splitter"), view != Tracks, "{view:?}");
    assert_eq!(
        r.is_shown("region-editor"),
        matches!(view, Roll | Audio),
        "{view:?}"
    );
    assert_eq!(r.is_shown("roll-velocity"), view == Roll, "{view:?}");
    assert_eq!(r.is_shown("audio-flex"), view == Audio, "{view:?}");
}

fn shows(r: &mut Rig, view: View) {
    drawn(r, view);
    let expected = r.cx.read(|cx| {
        let shell = r.shell.read(cx);
        match view {
            Tracks => r.timeline.read(cx).focus.clone(),
            Mixer => shell.mixer_focus.clone(),
            Roll => shell.roll.focus_handle(cx),
            Audio => shell.audio.focus_handle(cx),
        }
    });
    assert_eq!(focused(r), Some(expected), "{view:?}");
}

#[gpui::test]
fn the_keys_buttons_and_menu_actions_bring_back_the_view_they_replaced(cx: &mut TestAppContext) {
    type Toggle = fn(&mut Rig);
    let ways: [(Toggle, Toggle); 3] = [
        (|r| r.press("x", false), |r| r.press("p", false)),
        (
            |r| r.click_widget("mixer-toggle"),
            |r| r.click_widget("editor-toggle"),
        ),
        (
            |r| r.cx.dispatch_action(ToggleMixer),
            |r| r.cx.dispatch_action(TogglePianoRoll),
        ),
    ];
    let mut r = Rig::new(cx);
    let region = r.at(BAR / 4, 0);
    r.click(region);
    for (mixer, editor) in ways {
        for (toggle, view, other, other_view) in
            [(mixer, Mixer, editor, Roll), (editor, Roll, mixer, Mixer)]
        {
            shows(&mut r, Tracks);
            toggle(&mut r);
            shows(&mut r, view);
            toggle(&mut r);
            shows(&mut r, Tracks);
            toggle(&mut r);
            shows(&mut r, view);
            other(&mut r);
            shows(&mut r, other_view);
            other(&mut r);
            shows(&mut r, view);
            toggle(&mut r);
            shows(&mut r, Tracks);
        }
    }
}

#[gpui::test]
fn p_and_e_toggle_the_same_editor(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("x", false);
    for (open, close) in [("p", "e"), ("e", "p")] {
        r.press(open, false);
        shows(&mut r, Roll);
        r.press(close, false);
        shows(&mut r, Mixer);
    }
    r.cx.dispatch_action(ToggleEditor);
    shows(&mut r, Roll);
    r.cx.dispatch_action(TogglePianoRoll);
    shows(&mut r, Mixer);
}

#[gpui::test]
fn reopening_the_roll_over_the_mixer_brings_the_mixer_back_once(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    for (key, view) in [
        ("p", Roll),
        ("x", Mixer),
        ("p", Roll),
        ("p", Mixer),
        ("x", Tracks),
    ] {
        r.press(key, false);
        shows(&mut r, view);
    }
}

#[gpui::test]
fn the_roll_close_button_empties_the_whole_area(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    closes_whole_area(&mut r, Roll, "roll-close");
}

#[gpui::test]
fn the_audio_close_button_empties_the_whole_area(cx: &mut TestAppContext) {
    let (mut r, _) = audio::drums(cx);
    closes_whole_area(&mut r, Audio, "audio-close");
}

fn closes_whole_area(r: &mut Rig, editor: View, close: &'static str) {
    r.press("x", false);
    shows(r, Mixer);
    r.press("p", false);
    shows(r, editor);
    r.click_widget(close);
    shows(r, Tracks);
    r.press("x", false);
    shows(r, Mixer);
    r.press("x", false);
    shows(r, Tracks);
}

#[gpui::test]
fn opening_a_region_directly_starts_a_new_toggle(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    for (from_menu, remembered) in [(false, false), (true, false), (false, true), (true, true)] {
        if remembered {
            r.press("p", false);
            shows(&mut r, Roll);
        }
        r.press("x", false);
        shows(&mut r, Mixer);
        let region = r.at(BAR / 4, 0);
        if from_menu {
            r.right_click(region);
            r.click_widget(t!("Open in Piano Roll"));
        } else {
            r.double_click(region);
        }
        shows(&mut r, Roll);
        assert_eq!(r.selected(), [MIDI]);
        r.press("p", false);
        shows(&mut r, Tracks);
    }
}

#[gpui::test]
fn the_editor_that_returns_matches_the_current_selection(cx: &mut TestAppContext) {
    let (mut r, audio) = audio::drums(cx);
    let audio_track = r.clip(audio).0;
    let midi = r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            let keys = e.add_track(TrackKind::Instrument, "Keys", Some(audio_track))?;
            e.add_midi_clip(keys, 0, BAR, "Verse")
        })
        .unwrap()
    });
    r.tick();
    r.press("p", false);
    shows(&mut r, Audio);
    for (row, clip, view) in [(1, midi, Roll), (0, audio, Audio)] {
        r.press("x", false);
        shows(&mut r, Mixer);
        let region = r.at(BAR / 4, row);
        r.click(region);
        r.tick();
        assert_eq!(r.selected(), [clip]);
        r.press("x", false);
        shows(&mut r, view);
    }
}

#[gpui::test]
fn the_roll_returns_empty_after_its_region_or_track_is_deleted(cx: &mut TestAppContext) {
    for whole_track in [false, true] {
        let mut cx = cx.new_app();
        let parts = support::Rig::without_project("window");
        let mut session = Session::create(&parts.song(), parts.setup()).unwrap();
        let (track, clip) = session
            .edit(|e| {
                let keys = e.add_track(TrackKind::Instrument, "Keys", None)?;
                e.add_track(TrackKind::Instrument, "Pad", Some(keys))?;
                Ok((keys, e.add_midi_clip(keys, 0, BAR, "Verse")?))
            })
            .unwrap();
        let mut r = Rig::with(session, parts, &mut cx);
        let region = r.at(BAR / 4, 0);
        r.double_click(region);
        shows(&mut r, Roll);
        assert_eq!(r.selected(), [clip]);
        r.press("x", false);
        shows(&mut r, Mixer);
        r.document.update(r.cx, |w, cx| {
            w.edit(cx, |e| {
                if whole_track {
                    e.delete_tracks(&[track])
                } else {
                    e.delete_clips(&[clip])
                }
            })
            .unwrap();
        });
        r.tick();
        assert!(r.project(|p| p.clip(clip).is_none()));
        assert_eq!(r.project(|p| p.track(track).is_none()), whole_track);
        r.press("x", false);
        shows(&mut r, Roll);
        assert!(r.cx.read(|cx| r.shell.read(cx).roll.read(cx).content().is_none()));
    }
}

#[gpui::test]
fn a_note_held_on_the_roll_goes_quiet_when_the_mixer_takes_its_place(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.update(|window, _| window.activate_window());
    let track = r.clip(MIDI).0;
    let slot = r.document.update(r.cx, |w, cx| {
        w.change(cx, |s| s.insert_plugin(track, support::instrument(), None))
            .unwrap()
    });
    let started = std::time::Instant::now();
    while r
        .document
        .read_with(r.cx, |w, _| w.session().slot_state(slot).status)
        != SlotStatus::Ready
    {
        r.tick();
        assert!(
            started.elapsed() < support::LIMIT,
            "the test instrument never became ready"
        );
    }
    let region = r.at(BAR / 4, 0);
    r.click(region);
    r.tick();
    r.press("x", false);
    for leave in ["p", "x"] {
        r.press("p", false);
        shows(&mut r, Roll);
        let editor = r.cx.debug_bounds("region-editor").unwrap();
        let key = point(editor.left() + px(40.), editor.center().y);
        let none = Modifiers::default();
        r.cx.simulate_mouse_down(key, MouseButton::Left, none);
        assert!(r.advance(50).iter().any(|sample| sample.abs() > 0.001));
        r.press(leave, false);
        shows(&mut r, Mixer);
        // Move the offline engine through the test instrument's release tail.
        r.advance(100);
        assert!(r.advance(20).iter().all(|sample| *sample == 0.));
        r.press(leave, false);
        shows(&mut r, Roll);
        assert!(r.advance(20).iter().all(|sample| *sample == 0.));
        r.cx.simulate_mouse_up(key, MouseButton::Left, none);
        assert!(r.advance(20).iter().all(|sample| *sample == 0.));
        r.press("x", false);
        shows(&mut r, Mixer);
    }
}

#[gpui::test]
fn the_edge_in_the_hand_is_let_go_when_its_view_goes(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("p", false);
    let height = |r: &mut Rig| r.cx.debug_bounds("region-editor").unwrap().size.height;
    let before = height(&mut r);
    r.press("x", false);
    shows(&mut r, Mixer);
    let edge = r.center("splitter");
    let none = Modifiers::default();
    r.cx.simulate_mouse_down(edge, MouseButton::Left, none);
    r.press("x", false);
    shows(&mut r, Roll);
    let up = edge - point(px(0.), px(60.));
    r.cx.simulate_mouse_move(up, MouseButton::Left, none);
    r.cx.simulate_mouse_up(up, MouseButton::Left, none);
    shows(&mut r, Roll);
    assert_eq!(height(&mut r), before);
}

#[gpui::test]
fn a_mixer_strip_menu_stays_closed_when_the_mixer_returns(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.press("i", false);
    r.press("x", false);
    r.tick();
    shows(&mut r, Mixer);
    r.click_and_draw("group-slot");
    assert!(r.is_shown("new-group"));
    // The strip menu keeps plain keys, so choose P's command in the menu bar.
    r.cx.dispatch_action(TogglePianoRoll);
    shows(&mut r, Roll);
    r.press("p", false);
    shows(&mut r, Mixer);
    assert!(!r.is_shown("new-group"));
}

#[gpui::test]
fn e_is_a_key_of_musical_typing_and_leaves_the_focused_roll_open(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.update(|window, _| window.activate_window());
    let region = r.at(BAR / 4, 0);
    r.press("cmd-k", false);
    r.double_click(region);
    shows(&mut r, Roll);
    r.press("e", false);
    r.tick();
    shows(&mut r, Roll);
    assert!(r.cx.read(|cx| r.shell.read(cx).roll.read(cx).key_is_held(63)));
    r.cx.simulate_event(gpui::KeyUpEvent {
        keystroke: crate::commands::pressed_keystroke("e"),
    });
}

#[gpui::test]
fn held_keys_do_not_toggle_the_lower_area(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let region = r.at(BAR / 4, 0);
    r.click(region);
    for (key, view) in [(None, Tracks), (Some("x"), Mixer), (Some("p"), Roll)] {
        if let Some(key) = key {
            r.press(key, false);
        }
        shows(&mut r, view);
        for key in ["x", "p", "e"] {
            r.press(key, true);
            shows(&mut r, view);
        }
    }
}

#[gpui::test]
fn the_mixer_reopens_without_the_editor_it_replaced(cx: &mut TestAppContext) {
    let parts = support::Rig::without_project("window");
    let mut session = Session::create(&parts.song(), parts.setup()).unwrap();
    session
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let mut r = Rig::with(session, parts, cx);
    r.press("p", false);
    shows(&mut r, Roll);
    r.press("x", false);
    shows(&mut r, Mixer);
    let (shell, document) = (r.shell.clone(), r.document.clone());
    r.cx.update(|window, cx| shell.update(cx, |shell, cx| shell.put_away(window, cx)));
    document.update(r.cx, |w, _| w.close()).unwrap();
    let Rig { parts, .. } = r;

    let (session, _) = Session::open(&parts.song(), parts.setup()).unwrap();
    let saved = SavedWindow::read(session.window_state())
        .unwrap()
        .with_extra(session.window_extra());
    let mut r = Rig::with_window(session, parts, Some(saved), cx);
    drawn(&mut r, Mixer);
    r.press("x", false);
    shows(&mut r, Tracks);
}

#[gpui::test]
fn the_mixer_returns_scrolled_to_the_same_strips(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.document.update(r.cx, |w, cx| {
        w.edit(cx, |e| {
            for _ in 0..24 {
                e.add_track(TrackKind::Audio, "", None)?;
            }
            Ok(())
        })
        .unwrap()
    });
    r.tick();
    r.press("i", false);
    r.press("x", false);
    shows(&mut r, Mixer);
    let mixer = r.center("mixer");
    let first = r.center("strip-name").x;
    r.scroll(mixer, point(px(-700.), px(0.)), Modifiers::default());
    r.frames();
    let scrolled = r.center("strip-name").x;
    assert_eq!(scrolled, first - px(700.));
    for key in ["p", "x"] {
        for view in match key {
            "p" => [Roll, Mixer],
            _ => [Tracks, Mixer],
        } {
            r.press(key, false);
            shows(&mut r, view);
        }
        assert_eq!(r.center("strip-name").x, scrolled, "{key}");
    }
}
