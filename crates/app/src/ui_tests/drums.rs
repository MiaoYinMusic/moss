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
