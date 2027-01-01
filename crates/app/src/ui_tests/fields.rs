//! How a text field gets the keys and gives them back.

use gpui::FocusHandle;

use super::*;
use crate::commands;
use crate::project_window::track_dialogs::Dialog;

type Act = fn(&mut Rig);
type Way = (&'static str, Act);

fn ways() -> [Way; 11] {
    [
        ("another region", |r| {
            let at = r.at(TICKS_PER_QUARTER, 1);
            r.click(at);
        }),
        ("the ruler", |r| {
            let at = r.in_seek_strip(TICKS_PER_WHOLE);
            r.click(at);
        }),
        ("another window", |r| r.cx.deactivate_window()),
        ("Tab", |r| r.cx.simulate_keystrokes("tab")),
        ("Escape", |r| r.cx.simulate_keystrokes("escape")),
        ("Return", |r| r.cx.simulate_keystrokes("enter")),
        ("the inspector", |r| {
            r.cx.dispatch_action(commands::ToggleInspector)
        }),
        ("the mixer", |r| r.cx.dispatch_action(commands::ToggleMixer)),
        ("the editor", |r| r.cx.dispatch_action(TogglePianoRoll)),
        ("the next track", |r| {
            r.cx.dispatch_action(commands::NextTrack)
        }),
        ("another selection", |r| {
            r.document
                .update(r.cx, |w, cx| w.select(None, vec![MIDI, DRUMS], cx));
        }),
    ]
}

/// A project with a selected region, in a window that is in front. Only such a window
/// tells that a field has lost the focus.
fn rig(cx: &mut TestAppContext) -> Rig<'_> {
    let mut rig = Rig::new(cx);
    rig.cx.update(|window, _| window.activate_window());
    let at = rig.at(TICKS_PER_QUARTER, 0);
    rig.click(at);
    rig.tick();
    rig
}

fn open(rig: &mut Rig, field: &'static str) {
    let at = rig.center(field);
    rig.double_click(at);
    rig.frames();
}

#[gpui::test]
fn a_held_shortcut_keeps_the_text_it_opens(cx: &mut TestAppContext) {
    hold_the_keys_for_fields(true, cx);
}

#[cfg(target_os = "linux")]
#[gpui::test]
fn a_held_shortcut_keeps_the_text_it_opens_on_x11(cx: &mut TestAppContext) {
    hold_the_keys_for_fields(false, cx);
}

fn hold_the_keys_for_fields(says_it_repeats: bool, cx: &mut TestAppContext) {
    let region_sign = cfg!(target_os = "macos").then_some("‰");
    for (key, typed, row) in [
        ("shift-'", Some("\""), 0),
        ("/", Some("/"), 0),
        ("alt-shift-r", region_sign, 0),
        ("alt-shift-r", region_sign, 1),
    ] {
        let mut cx = cx.new_app();
        let mut rig = rig(&mut cx);
        #[cfg(target_os = "linux")]
        if !says_it_repeats {
            super::held_keys::as_on_x11(&mut rig);
        }
        rig.cx.dispatch_action(commands::GoToBeginning);
        rig.tick();
        let mut marker = None;
        rig.edit(|e| {
            marker = Some(e.add_marker(0, "Intro").unwrap());
            e.rename_clips(&[MIDI, DRUMS], "Beat").unwrap();
        });
        if row != 0 {
            let (_, start) = rig.clip(DRUMS);
            let at = rig.at(start + TICKS_PER_QUARTER, row);
            rig.click(at);
            rig.tick();
            assert_eq!(rig.selected(), [DRUMS]);
        }
        let region = rig.selected()[0];
        let region_name = rig.project(|p| p.clip(region).unwrap().name.clone());
        rig.frames();

        let press = |rig: &mut Rig, key: &str, typed: Option<&str>, is_held| {
            rig.cx.simulate_event(KeyDownEvent {
                keystroke: Keystroke {
                    key_char: typed.map(Into::into),
                    ..commands::pressed_keystroke(key)
                },
                is_held,
                prefer_character_input: false,
            });
        };
        press(&mut rig, key, typed, false);
        rig.frames();
        let field = if key == "/" {
            rig.shell(|shell| shell.entry.as_ref().unwrap().field.clone())
        } else {
            rig.timeline(|timeline| match timeline.dialog.as_ref() {
                Some(Dialog::Rename(_, editor)) => editor.field.clone(),
                _ => panic!("{key} did not open a rename field"),
            })
        };
        let before = field.read_with(rig.cx, |f, _| f.text().to_owned());
        match key {
            "/" => assert!(!before.is_empty()),
            "shift-'" => assert_eq!(before, "Intro"),
            _ => assert_eq!(before, region_name),
        }
        #[cfg(target_os = "linux")]
        if !says_it_repeats {
            // The window can get the first repeat late after a stall.
            rig.cx.executor().advance_clock(Duration::from_millis(1200));
        }
        for _ in 0..4 {
            press(&mut rig, key, typed, says_it_repeats);
        }
        #[cfg(target_os = "linux")]
        let key = match (says_it_repeats, key) {
            (false, "shift-'") => {
                rig.cx.simulate_event(gpui::KeyUpEvent {
                    keystroke: Keystroke {
                        key: "shift".into(),
                        ..Default::default()
                    },
                });
                press(&mut rig, "'", Some("'"), false);
                "'"
            }
            (false, "/") => {
                rig.cx.simulate_modifiers_change(Modifiers::shift());
                press(&mut rig, "?", Some("?"), false);
                "?"
            }
            _ => key,
        };
        assert_eq!(
            field.read_with(rig.cx, |f, _| f.text().to_owned()),
            before,
            "{key}"
        );
        super::question::release(&mut rig, key);
        #[cfg(target_os = "linux")]
        if !says_it_repeats && matches!(key, "'" | "?") {
            press(&mut rig, key, Some(key), false);
            assert_eq!(field.read_with(rig.cx, |f, _| f.text().to_owned()), key);
            super::question::release(&mut rig, key);
            rig.cx.simulate_keystrokes(&commands::pressed("cmd-z"));
            assert_eq!(field.read_with(rig.cx, |f, _| f.text().to_owned()), before);
        }
        rig.press("enter", false);
        rig.frames();
        assert!(rig.shell(|s| s.entry.is_none()));
        assert!(rig.timeline(|t| t.dialog.is_none()));
        assert_eq!(rig.playhead(), 0.);
        assert_eq!(
            rig.project(|p| p.clip(region).unwrap().name.clone()),
            region_name
        );
        let marker = marker.unwrap();
        let name = rig.project(|p| {
            p.markers()
                .iter()
                .find(|m| m.id == marker)
                .unwrap()
                .name
                .clone()
        });
        assert_eq!(name, "Intro");
    }
}

#[cfg(target_os = "linux")]
#[gpui::test]
fn the_shortcut_works_again_after_the_field_loses_focus_on_x11(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    super::held_keys::as_on_x11(&mut rig);
    rig.press("/", false);
    rig.frames();
    assert!(rig.shell(|s| s.entry.is_some()));

    rig.cx.deactivate_window();
    rig.frames();
    assert!(rig.shell(|s| s.entry.is_none()));
    rig.cx.executor().advance_clock(Duration::from_millis(1200));
    rig.cx.update(|window, _| window.activate_window());
    rig.frames();
    rig.press("/", false);
    rig.frames();
    assert!(rig.shell(|s| s.entry.is_some()));
    super::question::release(&mut rig, "/");
}

#[gpui::test]
fn leaving_a_field_opens_no_dialog(cx: &mut TestAppContext) {
    for field in ["Transpose", "track-name", "lcd-tempo"] {
        for (way, leave) in ways() {
            let mut cx = cx.new_app();
            let mut rig = rig(&mut cx);
            open(&mut rig, field);
            rig.cx.simulate_input("5");
            leave(&mut rig);
            rig.tick();
            rig.frames();
            assert!(
                rig.cx.debug_bounds("dialog").is_none(),
                "{field}, then {way}"
            );
        }
    }
}

pub(super) fn focused(rig: &mut Rig) -> Option<FocusHandle> {
    rig.cx.update(|window, cx| window.focused(cx))
}

#[gpui::test]
fn leaving_a_field_gives_the_keys_back(cx: &mut TestAppContext) {
    let fields = [
        ("Transpose", "5"),
        ("track-name", "Bass"),
        ("volume", "-3"),
        ("pan", "5"),
        ("lcd-tempo", "90"),
    ];
    let mut left = 0;
    for (field, text) in fields {
        for (way, leave) in ways() {
            let mut cx = cx.new_app();
            let mut rig = rig(&mut cx);
            open(&mut rig, field);
            let typing = focused(&mut rig).unwrap();
            rig.press("space", false);
            assert!(!rig.is_playing(), "typing in {field}");
            rig.cx
                .simulate_keystrokes(&crate::commands::pressed("cmd-a"));
            rig.cx.simulate_input(text);
            leave(&mut rig);
            rig.tick();
            rig.cx.update(|window, _| window.activate_window());
            rig.frames();
            // Some ways leave only some of the fields.
            let is_open = (rig.cx)
                .update(|window, _| typing.is_focused(window) && typing.is_rendered(window));
            rig.press("space", false);
            assert_eq!(rig.is_playing(), !is_open, "{field}, then {way}");
            left += usize::from(!is_open);
        }
    }
    // Tab leaves none. A strip and the control bar keep theirs if only something else
    // is selected, and the control bar also if a part of the window opens or closes.
    assert_eq!(left, 41);
}

#[gpui::test]
fn a_field_over_the_piano_roll_gives_the_keys_back_to_it(cx: &mut TestAppContext) {
    let ways: [Way; 2] = [
        ("Escape", |r| r.cx.simulate_keystrokes("escape")),
        ("another window", |r| r.cx.deactivate_window()),
    ];
    for (way, leave) in ways {
        let mut cx = cx.new_app();
        let mut rig = rig(&mut cx);
        rig.cx.dispatch_action(TogglePianoRoll);
        rig.frames();
        let roll = focused(&mut rig);
        rig.timeline.update_in(rig.cx, |timeline, window, cx| {
            timeline.rename_selected_track(window, cx)
        });
        rig.frames();
        assert_ne!(focused(&mut rig), roll);
        leave(&mut rig);
        rig.frames();
        assert_eq!(focused(&mut rig), roll, "{way}");
    }
}

#[gpui::test]
fn the_focus_goes_where_escape_takes_it(cx: &mut TestAppContext) {
    let lower: [Act; 3] = [
        |_| {},
        |r| r.cx.dispatch_action(TogglePianoRoll),
        |r| r.cx.dispatch_action(commands::ToggleMixer),
    ];
    let gone = [
        "Escape",
        "another window",
        "the inspector",
        "the next track",
    ];
    for prepare in lower {
        for field in ["Transpose", "track-name"] {
            let ways = ways().into_iter().filter(|(way, _)| gone.contains(way));
            let after = ways.map(|(way, leave)| {
                let mut cx = cx.new_app();
                let mut rig = rig(&mut cx);
                prepare(&mut rig);
                rig.frames();
                open(&mut rig, field);
                leave(&mut rig);
                rig.tick();
                rig.frames();
                let project = rig.shell(|shell| shell.focus.clone());
                (way, rig.cx.update(|window, _| project.is_focused(window)))
            });
            let after: Vec<_> = after.collect();
            assert_eq!(after.len(), gone.len());
            assert!(after.iter().all(|(_, it)| *it), "{field}: {after:?}");
        }
    }
}

#[gpui::test]
fn a_field_in_an_open_panel_gives_the_keys_to_the_panel(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    rig.click_widget("group-slot");
    rig.frames();
    let panel = focused(&mut rig);
    rig.click_widget("new-group");
    rig.frames();
    assert_ne!(focused(&mut rig), panel);
    rig.cx.deactivate_window();
    rig.frames();
    assert_eq!(focused(&mut rig), panel);
    rig.press("space", false);
    assert!(!rig.is_playing());
}

#[gpui::test]
fn a_field_that_followed_another_one_gives_the_keys_back(cx: &mut TestAppContext) {
    let mut rig = rig(cx);
    for _ in 0..2 {
        rig.timeline.update_in(rig.cx, |timeline, window, cx| {
            timeline.rename_selected_track(window, cx)
        });
        rig.frames();
    }
    rig.cx.simulate_keystrokes("escape");
    rig.frames();
    rig.press("space", false);
    assert!(rig.is_playing());
}

#[gpui::test]
fn a_panel_that_closes_takes_its_menus_along(cx: &mut TestAppContext) {
    let inspector = |r: &mut Rig| r.cx.dispatch_action(commands::ToggleInspector);
    let mixer = |r: &mut Rig| r.cx.dispatch_action(commands::ToggleMixer);
    let editor = |r: &mut Rig| r.cx.dispatch_action(TogglePianoRoll);
    // The panel, what closes it, and what opens it again.
    let ways: [(&str, Act, Act); 3] = [
        ("the inspector", inspector, inspector),
        ("the mixer", mixer, mixer),
        ("the mixer", editor, mixer),
    ];
    for (slot, item) in [("Audio FX", "menu-Gain"), ("group-slot", "new-group")] {
        for (panel, close, reopen) in ways {
            let mut cx = cx.new_app();
            let mut rig = rig(&mut cx);
            if panel == "the mixer" {
                inspector(&mut rig);
                mixer(&mut rig);
                rig.frames();
            }
            rig.click_widget(slot);
            rig.frames();
            assert!(rig.cx.debug_bounds(item).is_some(), "{item} in {panel}");
            close(&mut rig);
            rig.frames();
            reopen(&mut rig);
            rig.frames();
            assert!(rig.cx.debug_bounds(slot).is_some(), "{panel}");
            assert!(rig.cx.debug_bounds(item).is_none(), "{item} in {panel}");
            rig.press("space", false);
            assert!(rig.is_playing(), "{item} in {panel}");
        }
    }
}
