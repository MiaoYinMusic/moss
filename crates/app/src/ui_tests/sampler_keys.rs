//! How the Sampler and the arrangement share the keys of one window, and for what it asks there.

use super::*;
use crate::effect_panel::PanelEvent;
use moss_project_model::{FileHash, SlotId, Zone, ZoneId};
use moss_project_session::{Instrument, SampleTarget};

fn mapped(cx: &mut TestAppContext) -> (Rig<'_>, SlotId, ClipId, [ZoneId; 2]) {
    let mut rig = file_drag::project(cx);
    let track = rig.project(|p| p.tracks_in_order()[1].id);
    let clip = rig.document.update(rig.cx, |w, cx| {
        let clip = w
            .edit(cx, |e| e.add_midi_clip(track, 0, BAR, "Phrase"))
            .unwrap();
        w.select(Some(track), vec![clip], cx);
        clip
    });
    let slot = file_drag::open_panel(&mut rig, Instrument::Sampler);
    let zones = rig.document.update(rig.cx, |w, cx| {
        w.edit(cx, |e| {
            let zone = Zone::new(FileHash([1; 32]), 48_000);
            let add = |e: &mut moss_project_model::Editor, keys, name| {
                e.add_named_zone(slot, Zone { keys, ..zone }, name)
            };
            let first = add(e, (40, 52), "Low")?;
            let second = add(e, (53, 68), "High")?;
            Ok([first, second])
        })
        .unwrap()
    });
    rig.tick();
    rig.frames();
    rig.click_and_draw("Page-1");
    let timeline = rig.timeline.clone();
    rig.cx
        .update(|w, cx| timeline.read(cx).focus.clone().focus(w, cx));
    assert_eq!(rig.selected(), [clip]);
    (rig, slot, clip, zones)
}

#[gpui::test]
fn delete_after_a_map_click_removes_only_zones_and_space_still_plays(cx: &mut TestAppContext) {
    let (mut rig, slot, clip, [first, second]) = mapped(cx);
    rig.click_and_draw(format!("mapping-zone-{}", first.raw()).leak());
    rig.press("space", false);
    assert!(rig.is_playing());
    rig.press("space", false);
    assert!(!rig.is_playing());

    rig.press("backspace", false);
    rig.tick();
    rig.frames();
    assert_eq!(
        rig.project(|p| p.zones(slot).map(|(id, _)| id).collect::<Vec<_>>()),
        [second]
    );
    assert!(rig.project(|p| p.clip(clip).is_some()));
    rig.press("backspace", false);
    rig.tick();
    rig.frames();
    assert_eq!(rig.project(|p| p.zones(slot).count()), 0);
    assert!(rig.is_shown("add-first-sample"));
    rig.press("backspace", false);
    assert_eq!(rig.selected(), [clip]);
    assert!(rig.project(|p| p.clip(clip).is_some()));
    rig.press("space", false);
    assert!(rig.is_playing());
}

#[gpui::test]
fn slow_wheel_travel_and_shift_arrows_move_the_root_in_whole_keys(cx: &mut TestAppContext) {
    let (mut rig, _, _, [first, _]) = mapped(cx);
    rig.click_and_draw(format!("mapping-zone-{}", first.raw()).leak());
    let root = |rig: &mut Rig<'_>| rig.project(|p| p.zone(first).unwrap().1.root);
    let before = root(&mut rig);
    let at = rig.center("knob-60118");
    for _ in 0..30 {
        rig.scroll(at, point(px(0.), px(2.)), Modifiers::none());
        rig.frames();
    }
    let now = root(&mut rig);
    assert!(now > before);
    rig.click_and_draw("knob-60118");
    rig.press("shift-right", false);
    rig.frames();
    assert_eq!(root(&mut rig), now + 1);
}

#[gpui::test]
fn the_map_keeps_the_arrangement_safe_after_a_zone_is_removed_elsewhere(cx: &mut TestAppContext) {
    let (mut rig, slot, clip, zones) = mapped(cx);
    rig.click_and_draw(format!("mapping-zone-{}", zones[0].raw()).leak());
    rig.document.update(rig.cx, |w, cx| {
        w.edit(cx, |e| {
            zones.into_iter().try_for_each(|id| e.remove_zone(id))
        })
        .unwrap();
    });
    rig.tick();
    rig.frames();
    assert_eq!(rig.project(|p| p.zones(slot).count()), 0);
    rig.press("backspace", false);
    assert!(rig.project(|p| p.clip(clip).is_some()));
}

#[gpui::test]
fn delete_after_another_page_or_undo_leaves_the_region_alone(cx: &mut TestAppContext) {
    let (mut rig, slot, clip, [first, second]) = mapped(cx);
    let body = |id: ZoneId| -> &'static str { format!("mapping-zone-{}", id.raw()).leak() };
    for page in ["Page-0", "Page-2"] {
        // Tab remembers the tracks, and the keys went back there.
        rig.press("tab", false);
        rig.click_and_draw(body(first));
        rig.click_and_draw(page);
        rig.press("backspace", false);
        assert!(rig.project(|p| p.clip(clip).is_some()), "{page}");
        rig.click_and_draw("Page-1");
    }
    rig.document
        .update(rig.cx, |w, cx| w.edit(cx, |e| e.remove_zone(second)))
        .unwrap();
    rig.tick();
    rig.frames();
    rig.click_and_draw(body(first));
    rig.press("backspace", false);
    rig.tick();
    rig.frames();
    assert_eq!(rig.project(|p| p.zones(slot).count()), 0);
    rig.press("cmd-z", false);
    rig.tick();
    rig.frames();
    assert_eq!(rig.project(|p| p.zones(slot).count()), 1);
    rig.press("backspace", false);
    assert!(rig.project(|p| p.clip(clip).is_some()));
}

#[gpui::test]
fn delete_after_a_press_on_the_root_leaves_the_region_alone(cx: &mut TestAppContext) {
    let (mut rig, _, clip, [first, _]) = mapped(cx);
    rig.click_and_draw("mapping-root");
    rig.press("backspace", false);
    rig.tick();
    assert!(rig.project(|p| p.clip(clip).is_some()));
    assert!(rig.project(|p| p.zone(first).is_none()));
}

#[gpui::test]
fn removing_the_last_zone_from_its_card_keeps_the_region_selected(cx: &mut TestAppContext) {
    let (mut rig, slot, clip, [first, _]) = mapped(cx);
    rig.document
        .update(rig.cx, |w, cx| w.edit(cx, |e| e.remove_zone(first)))
        .unwrap();
    rig.tick();
    rig.frames();
    rig.click_and_draw("mapping-remove-zone");
    assert_eq!(rig.project(|p| p.zones(slot).count()), 0);
    rig.press("backspace", false);
    assert_eq!(rig.selected(), [clip]);
}

#[gpui::test]
fn clicking_the_wave_gives_z_to_the_sampler(cx: &mut TestAppContext) {
    let mut rig = file_drag::project(cx);
    let slot = file_drag::open_panel(&mut rig, Instrument::Sampler);
    let path = file_drag::audio(&rig);
    rig.document.update(rig.cx, |w, cx| {
        w.with_session(cx, |s| {
            s.add_zones_from_files(SampleTarget::Slot(slot), &[path])
                .unwrap()
        });
    });
    rig.wait_import(|p| p.zones(slot).count() == 1);
    rig.frames();
    let timeline = rig.timeline.clone();
    rig.cx
        .update(|w, cx| timeline.read(cx).focus.clone().focus(w, cx));
    assert!(!rig.is_shown("wave-bar"));
    rig.click_and_draw("wave");
    rig.press("z", false);
    rig.frames();
    assert!(rig.is_shown("wave-bar"));
    rig.press("z", false);
    rig.frames();
    assert!(!rig.is_shown("wave-bar"));
}

#[gpui::test]
fn one_file_replaces_a_sample_and_many_can_take_turns(cx: &mut TestAppContext) {
    let (mut rig, _, _, [first, _]) = mapped(cx);
    let panels = rig.shell(|shell| shell.effects.panels.clone());
    for (event, many) in [
        (PanelEvent::ReplaceSample(first, FileHash([1; 32])), false),
        (PanelEvent::AddTurns(first), true),
    ] {
        panels.update(rig.cx, |_, cx| cx.emit(event));
        rig.frames();
        rig.cx.simulate_path_prompt_response(|asked| {
            assert_eq!(asked.multiple, many);
            None
        });
        rig.frames();
    }
}
