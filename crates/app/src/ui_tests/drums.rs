//! The window of the Drums, in the main window of a song.

use super::*;
use crate::effect_panel::tests::name_in_focus;
use moss_project_model::SlotId;
use moss_project_session::Instrument;
use moss_project_session::drums::{Of, knobs_of_pad};

/// New Drums with their window.
fn open_drums(r: &mut Rig) -> SlotId {
    let slot = r.document.update(r.cx, |w, cx| {
        w.with_session(cx, |s| {
            let track = s.edit(|e| e.add_track(TrackKind::Instrument, "Beat", None));
            s.insert_instrument(track.unwrap(), Instrument::Drums)
                .unwrap()
        })
    });
    r.cx.update(|_, cx| cx.set_reduce_motion(true));
    r.shell.update(r.cx, |s, cx| s.open_plugin(slot, cx));
    r.frames();
    slot
}

/// The number that is not where new Drums have it.
fn knob(r: &mut Rig, slot: SlotId, id: u16) -> Option<f64> {
    r.project(|p| p.slot(slot).unwrap().knobs.get(&id).copied())
}

#[gpui::test]
fn copying_a_pad_with_the_keys_leaves_the_chosen_region_alone(cx: &mut TestAppContext) {
    let tune = [0, 1].map(|pad| knobs_of_pad(pad)[Of::Tune as usize]);
    let mut r = Rig::new(cx);
    let region = r.at(BAR / 2, 0);
    r.click(region);
    assert_eq!(r.selected().len(), 1);
    let slot = open_drums(&mut r);
    r.document.update(r.cx, |w, cx| {
        w.with_session(cx, |s| s.turn_knobs(slot, &[(tune[0], Some(5.))]).unwrap());
    });
    r.tick();
    let clips = |r: &mut Rig| r.project(|p| p.clips().len());
    let before = clips(&mut r);
    // The frame around all pads is one stop.
    let mut stops = std::iter::from_fn(|| {
        r.press("tab", false);
        Some(name_in_focus(r.cx))
    });
    assert!(stops.by_ref().take(12).any(|name| name == "Kit"));
    for key in ["cmd-c", "right", "cmd-v"] {
        r.press(key, false);
    }
    r.tick();
    assert_eq!(knob(&mut r, slot, tune[1]), Some(5.));
    assert_eq!(clips(&mut r), before);
    r.press("cmd-z", false);
    r.tick();
    assert_eq!(knob(&mut r, slot, tune[1]), None);
}

#[gpui::test]
fn after_a_click_on_a_pad_copy_means_the_pad_until_something_else_is_clicked(
    cx: &mut TestAppContext,
) {
    let tune = [0, 1].map(|pad| knobs_of_pad(pad)[Of::Tune as usize]);
    let mut r = Rig::new(cx);
    let slot = open_drums(&mut r);
    let window: &str = format!("effect-{}", slot.raw()).leak();
    let window = r.cx.debug_bounds(window).unwrap();
    let mut places = (0..8).flat_map(|row| (0..32).map(move |beat| (beat * BAR / 4 + 1, row)));
    let region = places.find_map(|(tick, row)| {
        let at = r.at(tick, row);
        if window.contains(&at) || at.x > WINDOW.width {
            return None;
        }
        r.click(at);
        (r.selected().len() == 1).then_some(at)
    });
    let region = region.expect("a region is beside the window");
    r.document.update(r.cx, |w, cx| {
        w.with_session(cx, |s| s.turn_knobs(slot, &[(tune[0], Some(5.))]).unwrap());
    });
    r.tick();
    let clips = |r: &mut Rig| r.project(|p| p.clips().count());
    let before = clips(&mut r);
    // Nothing is in the clipboard yet, so a region there would be from these keys.
    r.cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new())));
    r.click_and_draw("pad-36");
    r.press("cmd-c", false);
    r.click_and_draw("pad-38");
    r.press("cmd-v", false);
    r.tick();
    assert_eq!(knob(&mut r, slot, tune[1]), Some(5.));
    assert_eq!(clips(&mut r), before, "no region is pasted");
    assert_eq!(r.selected().len(), 1);

    // Also an empty place of the window, where nothing takes keys.
    let title = window.origin + point(px(4.), px(4.));
    let knob_of_pad: &str = format!("knob-{}", tune[1]).leak();
    let knob_of_pad = r.center(knob_of_pad);
    for (n, elsewhere) in [title, knob_of_pad, region].into_iter().enumerate() {
        r.click_and_draw("pad-36");
        r.click(elsewhere);
        r.frames();
        r.press("cmd-c", false);
        r.press("cmd-v", false);
        r.tick();
        assert_eq!(clips(&mut r), before + n + 1, "{n}: the region is copied");
    }
    // Keys can choose something else, too. All regions of the song come with the last one.
    for key in ["cmd-x", "cmd-a"] {
        let before = clips(&mut r);
        r.click_and_draw("pad-36");
        r.press(key, false);
        r.press("cmd-c", false);
        r.press("cmd-v", false);
        r.tick();
        let now = clips(&mut r);
        assert!(
            if key == "cmd-x" {
                now == before
            } else {
                now > before
            },
            "{key}"
        );
    }
}

/// Something else is chosen without a key and without a press in the window, as in the menu bar of
/// the Mac.
#[gpui::test]
fn copy_means_the_regions_again_that_a_command_has_selected_after_a_click_on_a_pad(
    cx: &mut TestAppContext,
) {
    let mut r = Rig::new(cx);
    let region = r.at(BAR / 2, 0);
    r.click(region);
    assert_eq!(r.selected().len(), 1);
    open_drums(&mut r);
    let clips = |r: &mut Rig| r.project(|p| p.clips().count());
    let before = clips(&mut r);
    r.click_and_draw("pad-36");
    r.cx.dispatch_action(crate::commands::SelectAll);
    r.frames();
    assert!(r.selected().len() > 1);
    r.press("cmd-c", false);
    r.press("cmd-v", false);
    r.tick();
    assert!(clips(&mut r) > before);
}

/// For the window below, a press in the one above is not outside.
#[gpui::test]
fn a_click_in_a_window_that_lies_over_the_pads_ends_their_copy(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let region = r.at(BAR / 2, 0);
    r.click(region);
    assert_eq!(r.selected().len(), 1);
    let bounds = |r: &mut Rig, slot: SlotId| {
        let window: &str = format!("effect-{}", slot.raw()).leak();
        r.cx.debug_bounds(window).unwrap()
    };
    let drums = open_drums(&mut r);
    r.click_and_draw("pad-36");
    let above = r.document.update(r.cx, |w, cx| {
        w.with_session(cx, |s| {
            let track = s.project().tracks_in_order()[0].id;
            let gain = moss_project_session::Effect::Gain;
            s.insert_effect(track, gain, None).unwrap()
        })
    });
    r.shell.update(r.cx, |s, cx| s.open_plugin(above, cx));
    r.frames();
    let title = bounds(&mut r, above).origin + point(px(4.), px(4.));
    assert!(bounds(&mut r, drums).contains(&title));
    r.click(title);
    r.frames();
    let clips = |r: &mut Rig| r.project(|p| p.clips().count());
    let before = clips(&mut r);
    r.press("cmd-c", false);
    r.press("cmd-v", false);
    r.tick();
    assert_eq!(clips(&mut r), before + 1);
}

/// The menu is open without a press of the mouse, and its keys are for nothing else.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn an_open_menu_keeps_the_keys_from_the_pad_that_was_clicked(cx: &mut TestAppContext) {
    let tune = [0, 1].map(|pad| knobs_of_pad(pad)[Of::Tune as usize]);
    let mut r = Rig::new(cx);
    r.cx.update(|_, cx| {
        let menus = crate::commands::app_menus(&[], &[], &[], None, Default::default());
        cx.set_menus(menus);
        crate::app_menu::pretend_x11(cx);
    });
    let is_open = |r: &mut Rig| {
        r.cx.update(|window, cx| crate::app_menu::is_open(window, cx))
    };
    let slot = open_drums(&mut r);
    r.document.update(r.cx, |w, cx| {
        w.with_session(cx, |s| s.turn_knobs(slot, &[(tune[0], Some(5.))]).unwrap());
    });
    r.tick();
    r.click_and_draw("pad-36");
    r.press("cmd-c", false);
    r.click_and_draw("pad-38");
    r.press("f10", false);
    r.frames();
    assert!(is_open(&mut r));
    r.press("cmd-v", false);
    r.tick();
    assert_eq!(knob(&mut r, slot, tune[1]), None);
    r.press("escape", false);
    r.frames();
    assert!(!is_open(&mut r));
    r.press("cmd-v", false);
    r.tick();
    assert_eq!(knob(&mut r, slot, tune[1]), Some(5.));
}

/// The song keeps the keys at a click on a pad, here a note in the Piano Roll. Before, they went to
/// Musical Typing, which was closed by then.
#[gpui::test]
fn delete_after_a_click_on_a_pad_is_for_the_view_that_had_the_keys(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let body = r.at(BAR / 4, 0);
    r.double_click(body);
    r.tick();
    let source = r.project(|p| p.clip(MIDI).unwrap().source);
    let notes = |r: &mut Rig| r.project(|p| p.notes(source).len());
    let clips = |r: &mut Rig| r.project(|p| p.clips().count());
    let note = r.project(|p| p.notes(source).iter().min_by_key(|n| n.start).unwrap().id);
    let roll = r.shell(|shell| shell.roll.clone());
    let at = r.cx.read(|cx| roll.read(cx).middle_of(note.raw()).unwrap());
    r.click(at);
    let slot = open_drums(&mut r);
    let window: &str = format!("effect-{}", slot.raw()).leak();
    let title = r.cx.debug_bounds(window).unwrap().origin + point(px(4.), px(4.));
    let before = (notes(&mut r), clips(&mut r));
    r.press("cmd-k", false);
    r.frames();
    r.click_and_draw("pad-38");
    // Neither the note nor its region.
    r.press("cmd-c", false);
    r.press("cmd-v", false);
    r.tick();
    assert_eq!((notes(&mut r), clips(&mut r)), before);
    r.press("cmd-k", false);
    r.click(title);
    r.frames();
    r.press("backspace", false);
    r.tick();
    assert_eq!((notes(&mut r), clips(&mut r)), (before.0 - 1, before.1));
}

/// One hears the kits of the list, and copies a pad from there.
#[gpui::test]
fn a_click_on_a_pad_copies_it_also_while_one_searches_a_preset(cx: &mut TestAppContext) {
    let tune = [0, 1].map(|pad| knobs_of_pad(pad)[Of::Tune as usize]);
    let mut r = Rig::new(cx);
    let slot = open_drums(&mut r);
    r.document.update(r.cx, |w, cx| {
        w.with_session(cx, |s| s.turn_knobs(slot, &[(tune[0], Some(5.))]).unwrap());
    });
    r.tick();
    r.click_and_draw("preset-name");
    r.click_and_draw("pad-36");
    r.press("cmd-c", false);
    r.click_and_draw("pad-38");
    r.press("cmd-v", false);
    r.tick();
    assert_eq!(knob(&mut r, slot, tune[1]), Some(5.));
}

#[gpui::test]
fn the_keys_of_the_song_go_on_after_a_click_on_a_pad(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.update(|window, _| window.activate_window());
    open_drums(&mut r);
    r.click_and_draw("pad-38");
    r.press("space", false);
    assert!(r.is_playing());
    r.press("space", false);
    assert!(!r.is_playing());
    r.document.update(r.cx, |w, _| w.session_mut().seek(BAR));
    r.press("enter", false);
    assert_eq!(r.playhead(), 0.);
    r.press("c", false);
    assert!(r.is_cycling());
    r.press("cmd-k", false);
    r.press("a", false);
    r.tick();
    assert!((r.cx).read(|cx| r.shell.read(cx).roll.read(cx).key_is_held(60)));
    r.cx.simulate_event(gpui::KeyUpEvent {
        keystroke: crate::commands::pressed_keystroke("a"),
    });
}

/// One tries a kit, strikes a pad to hear it, and Return keeps it as it does without the strike.
#[gpui::test]
fn return_keeps_a_tried_kit_also_after_a_click_on_a_pad(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let slot = open_drums(&mut r);
    let tried = |r: &mut Rig| {
        r.cx.read(|cx| {
            let session = r.document.read(cx).session();
            session
                .slot_tried()
                .map(|it| session.slot_heard(it).unwrap().preset.clone())
        })
    };
    r.click_and_draw("preset-name");
    r.press("down", false);
    r.tick();
    let first = tried(&mut r).expect("the arrow tries a kit");
    r.click_and_draw("pad-36");
    r.press("down", false);
    r.tick();
    let second = tried(&mut r).expect("the next one");
    assert_ne!(first, second);
    r.click_and_draw("pad-38");
    r.press("enter", false);
    r.tick();
    assert_eq!(tried(&mut r), None);
    assert_eq!(r.project(|p| p.slot(slot).unwrap().preset.clone()), second);
}

/// The left hand plays a chord on the keyboard while the right one strikes a pad.
#[gpui::test]
fn a_click_on_a_pad_ends_no_note_of_musical_typing(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.update(|window, _| window.activate_window());
    open_drums(&mut r);
    let is_held = |r: &mut Rig| (r.cx).read(|cx| r.shell.read(cx).roll.read(cx).key_is_held(60));
    r.press("cmd-k", false);
    r.frames();
    r.press("a", false);
    r.tick();
    assert!(is_held(&mut r));
    for pad in ["pad-38", "pad-36"] {
        r.click_and_draw(pad);
        r.tick();
        assert!(is_held(&mut r), "{pad}");
    }
    r.cx.simulate_event(gpui::KeyUpEvent {
        keystroke: crate::commands::pressed_keystroke("a"),
    });
    r.tick();
    assert!(!is_held(&mut r));
    // A dialog that takes the keys ends the note, because nobody hears then that the key comes up.
    r.press("a", false);
    r.click_and_draw("pad-38");
    r.tick();
    assert!(is_held(&mut r));
    r.press("/", false);
    r.frames();
    r.tick();
    assert!(r.shell(|shell| shell.entry.is_some()));
    assert!(!is_held(&mut r));
}

/// The field is gone at the next press, so the keys cannot go back to it.
#[gpui::test]
fn a_field_that_a_click_on_a_pad_has_closed_takes_no_keys(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.update(|window, _| window.activate_window());
    let slot = open_drums(&mut r);
    r.press("/", false);
    r.frames();
    assert!(r.shell(|shell| shell.entry.is_some()));
    r.click_and_draw("pad-38");
    assert!(r.shell(|shell| shell.entry.is_none()));
    let window: &str = format!("effect-{}", slot.raw()).leak();
    let title = r.cx.debug_bounds(window).unwrap().origin + point(px(4.), px(4.));
    r.click(title);
    r.frames();
    r.press("space", false);
    assert!(r.is_playing());
}

/// Cmd-Z leaves single knobs alone, but the choice of a sound is a step like a loaded preset.
#[gpui::test]
fn undo_gives_a_pad_its_first_sound_back(cx: &mut TestAppContext) {
    let [tune, sound] = [Of::Tune, Of::Sound].map(|of| knobs_of_pad(1)[of as usize]);
    let mut r = Rig::new(cx);
    let slot = open_drums(&mut r);
    r.click_and_draw("pad-38");
    r.document.update(r.cx, |w, cx| {
        w.with_session(cx, |s| s.turn_knobs(slot, &[(tune, Some(5.))]).unwrap());
    });
    r.tick();
    let field: &str = format!("knob-{sound}").leak();
    let steps = |r: &mut Rig| {
        r.document
            .update(r.cx, |w, _| w.session().editor().history().len())
    };
    let before = steps(&mut r);
    r.click_and_draw(field);
    for key in ["down", "down", "enter"] {
        r.press(key, false);
        r.tick();
    }
    assert!(knob(&mut r, slot, sound).is_some());
    assert_eq!(steps(&mut r), before + 1);
    r.press("cmd-z", false);
    r.tick();
    assert_eq!(knob(&mut r, slot, sound), None);
    assert_eq!(knob(&mut r, slot, tune), Some(5.));
}

#[gpui::test]
fn reset_gives_a_pad_what_its_kit_has(cx: &mut TestAppContext) {
    let [tune, sound] = [Of::Tune, Of::Sound].map(|of| knobs_of_pad(1)[of as usize]);
    let mut r = Rig::new(cx);
    let slot = open_drums(&mut r);
    r.click_and_draw("pad-38");
    let field: &str = format!("knob-{sound}").leak();
    let turned_and_reset = |r: &mut Rig| {
        r.document.update(r.cx, |w, cx| {
            w.with_session(cx, |s| s.turn_knobs(slot, &[(tune, Some(5.))]).unwrap());
        });
        r.tick();
        r.click_and_draw(field);
        r.click_and_draw("reset-pad");
        r.press("enter", false);
        r.tick();
        knob(r, slot, tune)
    };
    // New Drums have no kit by name.
    assert_eq!(turned_and_reset(&mut r), None);
    let in_kit = |n: usize| {
        let kit = Instrument::Drums.preset(n).unwrap();
        let new = Instrument::Drums.parameter(tune).unwrap().default;
        let value = kit.iter().find(|knob| knob.0 == tune).unwrap().1;
        (value != new).then_some(value)
    };
    let kit = (1..).find(|n| in_kit(*n).is_some()).unwrap();
    r.document.update(r.cx, |w, cx| {
        w.with_session(cx, |s| s.load_preset(slot, kit).unwrap());
    });
    assert_eq!(turned_and_reset(&mut r), in_kit(kit));
    // A song of an older Moss has the knobs of a kit without its name.
    r.document.update(r.cx, |w, cx| {
        w.with_session(cx, |s| s.edit(|e| e.set_preset_name(slot, "")).unwrap());
    });
    assert_eq!(turned_and_reset(&mut r), in_kit(kit));
}

#[gpui::test]
fn both_forms_keep_page_pad_and_tile(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let slot = open_drums(&mut r);
    let window: &str = format!("effect-{}", slot.raw()).leak();
    let height = |r: &mut Rig| f32::from(r.cx.debug_bounds(window).unwrap().size.height);
    r.click_and_draw("pad-38");
    r.click_and_draw("View-1");
    r.click_and_draw("part-1");
    let hold: &str = format!("knob-{}", knobs_of_pad(1)[Of::Hold as usize]).leak();
    let is_same = |r: &mut Rig| r.is_shown(hold) && r.is_shown("mix-level-1");
    assert!(is_same(&mut r));
    let large = height(&mut r);
    r.cx.simulate_resize(size(px(1120.), px(600.)));
    r.frames();
    assert!(height(&mut r) < large && is_same(&mut r));
    r.cx.simulate_resize(WINDOW);
    r.frames();
    assert!(height(&mut r) == large && is_same(&mut r));
}
