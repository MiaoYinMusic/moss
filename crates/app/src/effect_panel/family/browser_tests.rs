//! Exercise the shared preset browser with hidden panels and an offline session.

use super::*;
use crate::effect_panel::tests::{center, double, name_in_focus, tab_until};
use crate::presenters::{effects::Effects, support::Rig};
use gpui::{FocusHandle, Modifiers, TestAppContext, VisualTestContext};
use moss_project_model::{SlotId, TrackKind, UndoScope};
use moss_project_session::instrument_presets::InstrumentPresets;
use sketch::Sketch;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const REVERB: Face = Face::Fx(Effect::Reverb);
const DRUMS: Face = Face::Instrument(Instrument::Drums);

struct Host {
    panels: Entity<Panels>,
    focus: FocusHandle,
}

impl Render for Host {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if w.focused(cx).is_none() {
            self.focus.focus(w, cx);
        }
        div()
            .size_full()
            .track_focus(&self.focus)
            .child(self.panels.clone())
            .capture_key_down(cx.listener(|host, event: &KeyDownEvent, w, cx| {
                let typing = w
                    .context_stack()
                    .into_iter()
                    .any(|it| it.contains("TextField"));
                let handled = host.panels.update(cx, |panels, cx| {
                    panels.menu_key(event, w, cx) || panels.page_key(event, typing, w, cx)
                });
                if handled {
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|host, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape"
                    && host.panels.update(cx, |panels, cx| panels.escape(cx))
                {
                    cx.stop_propagation();
                }
            }))
    }
}

fn reverb() -> (Rc<RefCell<Rig>>, SlotId) {
    let mut rig = Rig::untitled("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Vocals", None))
        .unwrap();
    let slot = rig.insert_effect(track, Effect::Reverb, None).unwrap();
    for (name, decay, use_for) in [
        ("Halo Verse", 3.5, "Floating strings"),
        ("Close Booth", 0.6, "Spoken lines"),
    ] {
        rig.turn_knobs(slot, &[(2, Some(decay))]).unwrap();
        rig.save_instrument_preset(slot, name, "", Some(use_for), false)
            .unwrap();
    }
    (Rc::new(RefCell::new(rig)), slot)
}

/// The line of a preset in the list. Those of a person stand behind ours.
fn line(rig: &RefCell<Rig>, name: &str) -> &'static str {
    let all = rig.borrow().instrument_presets().all(REVERB);
    let place = all.iter().position(|it| it.name == name).unwrap();
    format!("preset-{place}").leak()
}

/// The sound of the slot here, with the preset that somebody tries.
fn heard(rig: &RefCell<Rig>, slot: SlotId) -> Sound {
    let rig = rig.borrow();
    Sound::of(rig.project(), rig.slot_heard(slot).unwrap())
}

/// The same as the song has it.
fn written(rig: &RefCell<Rig>, slot: SlotId) -> Sound {
    let rig = rig.borrow();
    Sound::of(rig.project(), rig.project().slot(slot).unwrap())
}

fn data(rig: &Rig, slot: SlotId) -> PanelData {
    let heard = rig.slot_heard(slot).unwrap();
    let device = Face::of(&heard.device).unwrap();
    let mut data = stand::data(device, slot.raw(), Sound::of(rig.project(), heard));
    data.is_tried = rig.slot_tried() == Some(slot);
    data.fitted = InstrumentPreset::fitted(rig.project(), heard);
    data
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    data: PanelData,
    family: &'static Family,
    layout: Layout,
    rig: Option<Rc<RefCell<Rig>>>,
) -> (Entity<Panels>, &'a mut VisualTestContext) {
    let slot = data.slot;
    let layout = family.layout(Open::default(), px(layout.height));
    let (host, cx) = cx.add_window_view(|w, cx| {
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        let panels = cx.new(|cx| {
            let mut panels = Panels::default();
            panels.open_as(data, Some(family), cx);
            panels
        });
        if let Some(rig) = rig.as_ref().map(Rc::downgrade) {
            cx.subscribe_in(&panels, w, move |_, panels, event: &PanelEvent, w, cx| {
                let Some(rig) = rig.upgrade() else { return };
                let mut rig = rig.borrow_mut();
                let result = Effects::event(&mut rig, event);
                panels.update(cx, |panels, cx| {
                    if let PanelEvent::SavePreset { slot, .. } = event {
                        panels.saved(*slot, result.map_err(|error| error.to_string()), w, cx);
                    } else {
                        result.unwrap();
                    }
                    panels.set_data(vec![self::data(&rig, SlotId::from_raw(slot))], cx);
                });
                library::refresh(cx);
            })
            .detach();
        }
        Host { panels, focus }
    });
    cx.simulate_resize(size(
        px(layout.width + 64.),
        px(BELOW_TITLE_ROW + layout.height),
    ));
    paint(cx);
    let panels = cx.read(|cx| host.read(cx).panels.clone());
    (panels, cx)
}

fn paint(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|w, cx| w.draw(cx).clear(cx));
}

fn click(cx: &mut VisualTestContext, id: &'static str) {
    let at = center(cx, id);
    cx.simulate_click(at, Modifiers::none());
    paint(cx);
}

fn say(cx: &mut VisualTestContext) -> String {
    cx.simulate_accessibility_activation();
    cx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
        w.debug_a11y_tree_json().unwrap()
    })
}

#[gpui::test]
fn escape_restores_the_family_sound_without_a_history_step(cx: &mut TestAppContext) {
    let (rig, slot) = reverb();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let data = data(&rig.borrow(), slot);
    let before = data.sound.clone();
    let steps = rig.borrow().editor().history_len();
    let (_, cx) = open(cx, data, &reverb::REVERB, Layout::EFFECT, Some(rig.clone()));
    assert!(cx.debug_bounds("knob-2").is_some());
    click(cx, "preset-name");
    assert!(cx.debug_bounds("search-presets").is_some());
    assert!(cx.debug_bounds("knob-2").is_none());
    cx.simulate_input("floating");
    paint(cx);
    assert!(cx.debug_bounds(line(&rig, "Close Booth")).is_none());
    click(cx, line(&rig, "Halo Verse"));
    assert!(say(cx).contains("Halo Verse"));
    let tried = heard(&rig, slot);
    assert_eq!(tried.name, "Halo Verse");
    assert_eq!(tried.knobs[&2], 3.5);
    assert_eq!(rig.borrow().editor().history_len(), steps);

    cx.simulate_keystrokes("escape");
    paint(cx);
    assert!(cx.debug_bounds("search-presets").is_none());
    assert!(cx.debug_bounds("knob-2").is_some());
    assert!(say(cx).contains("Close Booth"));
    assert_eq!(heard(&rig, slot), before);
    assert_eq!(written(&rig, slot), before);

    assert_eq!(rig.borrow().editor().history_len(), steps);
    super::tests::drag(cx, "knob-2", point(px(0.), px(-20.)));
    paint(cx);
    assert!(cx.debug_bounds("preset-edited").is_some());
    assert!(say(cx).contains("Close Booth (Edited)"));
    click(cx, "preset-name");
    cx.simulate_input("halo");
    paint(cx);
    click(cx, line(&rig, "Halo Verse"));
    // A change can reach the song before the browser gets the next snapshot.
    rig.borrow_mut()
        .turn_knobs(slot, &[(2, Some(1.7))])
        .unwrap();
    cx.simulate_keystrokes("escape");
    paint(cx);
    let after = written(&rig, slot);
    assert_eq!(after.name, "Close Booth");
    assert_eq!(after.knobs[&2], 1.7);
    rig.borrow_mut().close();
}

/// A song keeps whole numbers for MIDI effects, and a hand is seldom on one.
#[gpui::test]
fn turning_a_midi_knob_keeps_the_trial_before_the_turn_is_finished(cx: &mut TestAppContext) {
    let mut rig = Rig::untitled("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let effect = moss_project_session::MidiEffect::Arpeggiator;
    let slot = rig.insert_midi_effect(track, effect, None).unwrap();
    let rig = Rc::new(RefCell::new(rig));
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let before = initial.sound.clone();
    let (view, cx) = open(
        cx,
        initial,
        &arpeggiator::ARPEGGIATOR,
        Layout::PLAIN,
        Some(rig.clone()),
    );
    let sound = || written(&rig, slot);
    click(cx, "preset-name");
    click(cx, "preset-1");
    let loaded = heard(&rig, slot);
    let steps = rig.borrow().editor().history_len();
    assert_eq!(sound(), before);
    let turn = |finished| PanelEvent::Turn {
        slot: slot.raw(),
        knobs: vec![(3003, 62.4)],
        finished,
    };
    let panel = cx.read(|cx| view.read(cx).get(slot.raw()).unwrap().panel.clone());
    panel.update(cx, |_, cx| cx.emit(turn(false)));
    paint(cx);
    assert_eq!(sound(), loaded);
    assert_eq!(rig.borrow().editor().history_len(), steps + 1);
    panel.update(cx, |_, cx| cx.emit(turn(true)));
    paint(cx);
    assert_eq!(rig.borrow().editor().history_len(), steps + 2);
    assert_eq!(sound().knobs[&3003], 62.);
    assert_ne!(sound(), loaded);
    cx.simulate_keystrokes("escape");
    paint(cx);
    assert_eq!(sound().knobs[&3003], 62.);
    rig.borrow_mut().undo(UndoScope::Everything).unwrap();
    assert_eq!(sound(), loaded);
    rig.borrow_mut().undo(UndoScope::Everything).unwrap();
    assert_eq!(sound(), before);
    rig.borrow_mut().close();
}

#[gpui::test]
fn return_skips_an_unreadable_file_and_escape_closes_the_browser_and_then_the_window(
    cx: &mut TestAppContext,
) {
    let (rig, slot) = reverb();
    let files = rig.borrow().instrument_presets();
    std::fs::write(
        files.files(REVERB).join("Halo Broken.mosspreset"),
        b"damaged",
    )
    .unwrap();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let (view, cx) = open(
        cx,
        initial,
        &reverb::REVERB,
        Layout::EFFECT,
        Some(rig.clone()),
    );
    click(cx, "preset-name");
    cx.simulate_input("halo");
    cx.simulate_keystrokes("enter");
    paint(cx);
    let name = || rig.borrow().slot_heard(slot).unwrap().preset.clone();
    assert_eq!(name(), "Halo Verse");
    cx.simulate_keystrokes("escape");
    paint(cx);
    assert!(cx.debug_bounds("search-presets").is_none());
    assert!(cx.read(|cx| view.read(cx).get(slot.raw()).is_some()));
    cx.simulate_keystrokes("escape");
    paint(cx);
    assert!(cx.read(|cx| view.read(cx).get(slot.raw()).is_none()));
    rig.borrow_mut().close();
}

/// The song names the preset whose file is damaged, so nothing says that it is the right one.
#[gpui::test]
fn return_does_not_stop_at_an_unreadable_preset_of_the_slot(cx: &mut TestAppContext) {
    let (rig, slot) = reverb();
    let folder = rig.borrow().instrument_presets().files(REVERB);
    std::fs::write(folder.join("Halo Broken.mosspreset"), b"damaged").unwrap();
    rig.borrow_mut()
        .edit(|e| e.name_preset(slot, "Halo Broken"))
        .unwrap();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let (_, cx) = open(
        cx,
        initial,
        &reverb::REVERB,
        Layout::EFFECT,
        Some(rig.clone()),
    );
    click(cx, "preset-name");
    cx.simulate_input("halo");
    cx.simulate_keystrokes("enter");
    paint(cx);
    let name = rig.borrow().slot_heard(slot).unwrap().preset.clone();
    assert_eq!(name, "Halo Verse");
    rig.borrow_mut().close();
}

#[gpui::test]
fn revert_is_always_present_and_restores_a_changed_preset_in_one_undo_step(
    cx: &mut TestAppContext,
) {
    let (rig, slot) = reverb();
    let preset = rig
        .borrow()
        .instrument_presets()
        .named(REVERB, "Close Booth")
        .unwrap();
    rig.borrow_mut()
        .load_instrument_preset(slot, &preset)
        .unwrap();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let clean = initial.sound.clone();
    let (_, cx) = open(
        cx,
        initial,
        &reverb::REVERB,
        Layout::EFFECT,
        Some(rig.clone()),
    );
    click(cx, "preset-name");
    let button = cx.debug_bounds("preset-revert").unwrap();
    click(cx, "preset-revert");
    assert_eq!(data(&rig.borrow(), slot).sound, clean);
    click(cx, "preset-name");
    super::tests::drag(cx, "knob-2", point(px(0.), px(-20.)));
    super::tests::drag(cx, "knob-3", point(px(0.), px(20.)));
    paint(cx);
    let edited = data(&rig.borrow(), slot).sound;
    assert_ne!(edited.knobs.get(&2), clean.knobs.get(&2));
    assert_ne!(edited.knobs.get(&3), clean.knobs.get(&3));
    click(cx, "preset-name");
    assert_eq!(cx.debug_bounds("preset-revert"), Some(button));
    click(cx, "preset-revert");
    let reverted = data(&rig.borrow(), slot);
    assert!(!preset.differs_from(&reverted.sound));
    assert_eq!(cx.debug_bounds("preset-revert"), Some(button));
    cx.simulate_keystrokes("escape");
    paint(cx);
    assert!(cx.debug_bounds("search-presets").is_none());
    assert_eq!(data(&rig.borrow(), slot).sound, reverted.sound);
    assert_eq!(
        rig.borrow_mut().undo(UndoScope::Everything).unwrap(),
        "Load Preset"
    );
    assert_eq!(data(&rig.borrow(), slot).sound, edited);
    rig.borrow_mut().close();
}

#[gpui::test]
fn save_is_always_present_and_only_writes_a_changed_preset_of_your_own(cx: &mut TestAppContext) {
    let (rig, slot) = reverb();
    let files = rig.borrow().instrument_presets();
    let preset = files.named(REVERB, "Close Booth").unwrap();
    rig.borrow_mut()
        .load_instrument_preset(slot, &preset)
        .unwrap();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let (view, cx) = open(
        cx,
        initial,
        &reverb::REVERB,
        Layout::EFFECT,
        Some(rig.clone()),
    );
    click(cx, "preset-name");
    let button = cx.debug_bounds("preset-save").unwrap();
    let mut events = cx.events(&view);
    click(cx, "preset-save");
    assert!(events.try_recv().is_err());
    assert!(cx.debug_bounds("preset-ok").is_none());

    click(cx, "preset-name");
    super::tests::drag(cx, "knob-2", point(px(0.), px(-20.)));
    paint(cx);
    let changed = data(&rig.borrow(), slot);
    assert!(preset.differs_from(&changed.sound));
    click(cx, "preset-name");
    assert_eq!(cx.debug_bounds("preset-save"), Some(button));
    click(cx, "preset-save");
    let saved = files.named(REVERB, "Close Booth").unwrap();
    assert!(!saved.differs_from(&changed.sound));
    assert!(cx.debug_bounds("preset-ok").is_none());
    rig.borrow_mut().close();
}

#[gpui::test]
fn saving_and_starring_in_one_window_refreshes_the_other_and_steps_wrap(cx: &mut TestAppContext) {
    let (rig, slot) = reverb();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let (other, other_cx) = open(cx, initial.clone(), &reverb::REVERB, Layout::EFFECT, None);
    click(other_cx, "preset-name");
    let (front, cx) = open(
        cx,
        initial,
        &reverb::REVERB,
        Layout::EFFECT,
        Some(rig.clone()),
    );
    let steps = rig.borrow().editor().history_len();
    let first = REVERB.presets()[0].name.as_str();
    for (n, (arrow, name)) in [
        ("preset-next", "Halo Verse"),
        ("preset-next", first),
        ("preset-previous", "Halo Verse"),
        ("preset-previous", "Close Booth"),
    ]
    .into_iter()
    .enumerate()
    {
        click(cx, arrow);
        let rig = rig.borrow();
        assert_eq!(rig.editor().history_len(), steps + 1 + n);
        assert_eq!(rig.project().slot(slot).unwrap().preset, name);
    }

    click(cx, "preset-name");
    cx.simulate_keystrokes("up down");
    paint(cx);
    assert_eq!(
        rig.borrow().project().slot(slot).unwrap().preset,
        "Close Booth"
    );
    click(cx, "preset-save-as");
    assert!(cx.debug_bounds("preset-category").is_none());
    cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    cx.simulate_input("Copper Steps");
    click(cx, "preset-ok");
    let files = rig.borrow().instrument_presets();
    assert!(
        files
            .files(REVERB)
            .join("Copper Steps.mosspreset")
            .is_file()
    );
    let starred = |cx: &mut VisualTestContext, panels: &Entity<Panels>| {
        cx.read(|cx| {
            let p = panels.read(cx).get(slot.raw()).unwrap().panel.read(cx);
            p.preset_list(cx)
                .iter()
                .find(|it| it.preset.name == "Copper Steps")
                .map(|it| it.preset.is_starred)
        })
    };
    assert_eq!(starred(cx, &front), Some(false));
    assert_eq!(starred(cx, &other), Some(false));
    // The row and the stage both carry a star, so click the row by its frame.
    cx.simulate_input("copper");
    paint(cx);
    let row = cx.debug_bounds(line(&rig, "Copper Steps")).unwrap();
    let star = point(row.left() + px(14.), row.center().y);
    cx.simulate_click(star, Modifiers::none());
    paint(cx);
    assert_eq!(starred(cx, &front), Some(true));
    assert_eq!(starred(cx, &other), Some(true));
    rig.borrow_mut().close();
}

/// The star beside the name is there without the browser, which has a place for the reason.
#[gpui::test]
fn the_window_of_the_song_hears_why_a_star_could_not_be_written(cx: &mut TestAppContext) {
    let (rig, slot) = reverb();
    // No file can be made where a folder is.
    let folder = rig.borrow().profile.folder().join("Presets");
    std::fs::create_dir(folder.join("favorites.new")).unwrap();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let (view, cx) = open(cx, initial, &reverb::REVERB, Layout::EFFECT, None);
    let mut events = cx.events(&view);
    click(cx, "star-Close Booth");
    let told = events.try_recv();
    let Ok(PanelEvent::Complain(why)) = &told else {
        panic!("{told:?}");
    };
    assert!(why.starts_with("Moss couldn’t save the favorites"), "{why}");
    rig.borrow_mut().close();
}

/// The arrows work at once, before the files are read again.
#[gpui::test]
fn a_window_that_is_opened_again_has_its_presets(cx: &mut TestAppContext) {
    let (rig, slot) = reverb();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let (view, cx) = open(cx, initial.clone(), &reverb::REVERB, Layout::EFFECT, None);
    view.update(cx, |panels, cx| panels.close(slot.raw(), cx));
    paint(cx);
    let names: Vec<_> = view.update(cx, |panels, cx| {
        panels.open_as(initial, Some(&reverb::REVERB), cx);
        let panel = panels.get(slot.raw()).unwrap().panel.read(cx);
        let all = panel.preset_list(cx);
        let own = all.iter().filter(|it| it.preset.is_own());
        own.map(|it| it.preset.name.clone()).collect()
    });
    assert_eq!(names, ["Close Booth", "Halo Verse"]);

    // What has changed meanwhile comes, too.
    let files = rig.borrow().instrument_presets();
    files.rename(REVERB, "Halo Verse", "Afterglow").unwrap();
    view.update(cx, |panels, cx| panels.close(slot.raw(), cx));
    paint(cx);
    let initial = data(&rig.borrow(), slot);
    view.update(cx, |panels, cx| {
        panels.open_as(initial, Some(&reverb::REVERB), cx);
    });
    paint(cx);
    cx.read(|cx| {
        let panel = view.read(cx).get(slot.raw()).unwrap().panel.read(cx);
        let all = panel.preset_list(cx);
        let own = all.iter().find(|it| it.preset.is_own()).unwrap();
        assert_eq!(own.preset.name, "Afterglow");
    });
    rig.borrow_mut().close();
}

#[gpui::test]
fn a_small_picture_fits_its_list(cx: &mut TestAppContext) {
    let rig = Rig::without_project("Mei");
    cx.update(|cx| library::install(&rig.profile, cx));
    let compressor = Face::Fx(Effect::Compressor);
    let window = |device| {
        let family = Family::of(device).unwrap();
        (device, family, (family.sizes)(Open::default())[0], 82.)
    };
    let windows = [
        (
            compressor,
            &dynamics::compressor::COMPRESSOR,
            Layout::EFFECT,
            82.,
        ),
        (REVERB, &reverb::REVERB, Layout::EFFECT, 82.),
        (
            Face::Fx(Effect::Gain),
            &dynamics::gain::GAIN,
            Layout::NARROW,
            82.,
        ),
        (DRUMS, &drums::DRUMS, Layout::LARGE, 40.),
        (DRUMS, &drums::DRUMS, Layout::LOW, 40.),
        window(Face::Midi(MidiEffect::Transposer)),
        window(Face::Midi(MidiEffect::Velocity)),
        window(Face::Midi(MidiEffect::NoteRepeater)),
        window(Face::Midi(MidiEffect::Randomizer)),
    ];
    for (device, family, layout, width) in windows {
        let sound = Sound {
            device: Some(device),
            ..Sound::default()
        };
        let data = stand::data(device, 7, sound);
        let (view, cx) = open(cx, data, family, layout, None);
        click(cx, "preset-name");
        let row = cx.debug_bounds("preset-0").unwrap();
        let picture = cx.debug_bounds("preset-sketch-0").unwrap();
        assert_eq!(picture.size, size(px(width), px(21.)), "{device:?}");
        assert_eq!(row.right() - picture.right(), px(4.), "{device:?}");
        assert!(picture.top() >= row.top() && picture.bottom() <= row.bottom());
        cx.read(|cx| {
            let panel = view.read(cx).get(7).unwrap().panel.read(cx);
            for listed in panel.preset_list(cx).iter() {
                let places: Vec<_> = listed.sketch.places().collect();
                let name = &listed.preset.name;
                assert!(!places.is_empty(), "{name}");
                for (x, y) in places {
                    let is_inside = (0. ..=width).contains(&x) && (0. ..=21.).contains(&y);
                    assert!(is_inside, "{x}, {y} of {name}");
                }
            }
        });
    }
}

#[gpui::test]
fn the_pictures_of_a_list_are_made_once(cx: &mut TestAppContext) {
    static MADE: AtomicUsize = AtomicUsize::new(0);
    const COUNTED: Family = Family {
        sketch: |_, _| {
            MADE.fetch_add(1, Relaxed);
            Sketch::default()
        },
        ..reverb::REVERB
    };
    let (rig, slot) = reverb();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let (view, cx) = open(cx, initial, &COUNTED, Layout::EFFECT, None);
    let count = cx.read(|cx| {
        let panel = view.read(cx).get(slot.raw()).unwrap().panel.read(cx);
        panel.preset_list(cx).len()
    });
    assert_eq!(MADE.load(Relaxed), count);

    click(cx, "preset-name");
    let list = center(cx, line(&rig, "Close Booth"));
    for (down, is_at_first) in [(4000., true), (-4000., false)] {
        cx.simulate_event(gpui::ScrollEvent {
            position: list,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(down))),
            ..Default::default()
        });
        paint(cx);
        assert_eq!(cx.debug_bounds("preset-0").is_some(), is_at_first);
        assert_eq!(MADE.load(Relaxed), count);
    }

    // The files are read again, and one of them has another sound now.
    let mut changed = rig.borrow_mut();
    changed.turn_knobs(slot, &[(2, Some(1.7))]).unwrap();
    changed
        .save_instrument_preset(slot, "Halo Verse", "", None, true)
        .unwrap();
    drop(changed);
    click(cx, "preset-name");
    click(cx, "preset-name");
    assert_eq!(MADE.load(Relaxed), count + 1);
    rig.borrow_mut().close();
}

#[gpui::test]
fn the_right_browser_changes_shelves_and_leaves_the_knobs_below_it(cx: &mut TestAppContext) {
    let rig = Rig::without_project("Mei");
    cx.update(|cx| library::install(&rig.profile, cx));
    let sound = Sound {
        device: Some(DRUMS),
        ..Sound::default()
    };
    let (view, cx) = open(
        cx,
        stand::data(DRUMS, 7, sound),
        &drums::DRUMS,
        Layout::LOW,
        None,
    );
    click(cx, "preset-name");
    let search = cx.debug_bounds("search-presets").unwrap();
    let panel = cx.debug_bounds("effect-7").unwrap();
    assert_eq!(search.origin, panel.origin + point(px(586.), px(52.)));
    let all = cx.debug_bounds("shelf-all").unwrap();
    let favorites = cx.debug_bounds("shelf-favorites").unwrap();
    let first = cx.debug_bounds("preset-0").unwrap();
    assert_eq!(all.left(), favorites.left());
    assert_eq!(all.bottom(), favorites.top());
    assert_eq!(first.left(), search.left());
    assert!(first.top() > search.bottom());
    assert!(cx.debug_bounds("preset-revert").unwrap().top() > first.bottom());
    assert!(cx.debug_bounds("knob-2101").is_some());
    click(cx, "shelf-favorites");
    assert!(cx.debug_bounds("preset-0").is_none());
    cx.read(|cx| {
        let panel = view.read(cx).get(7).unwrap().panel.read(cx);
        assert_eq!(panel.shelf, presets::Shelf::Favorites);
    });
    click(cx, "shelf-all");
    assert!(cx.debug_bounds("preset-0").is_some());
    click(cx, "preset-name");
    assert!(cx.debug_bounds("search-presets").is_none());
}

#[test]
fn family_shelves_only_list_groups_in_use_and_follow_the_group_order() {
    use presets::Shelf::{All, Category, Favorites, Own};

    let rig = Rig::without_project("Mei");
    let files = InstrumentPresets::of(rig.profile.folder());
    let wave = Face::Instrument(Instrument::WaveSynth);
    let all = files.all(wave);
    // The Wave catalog already has presets in both of these groups.
    let listed = ["Keys", "Bass", "Lead"].map(|category| library::Listed {
        preset: all
            .iter()
            .find(|it| it.category() == category)
            .unwrap()
            .clone(),
        sketch: Sketch::default(),
    });
    assert_eq!(
        presets::shelves(DRUMS, &listed),
        [All, Favorites, Own, Category("Bass"), Category("Keys")],
    );
    let ungrouped: Vec<_> = files
        .all(DRUMS)
        .into_iter()
        .map(|preset| library::Listed {
            preset,
            sketch: Sketch::default(),
        })
        .collect();
    assert_eq!(presets::shelves(DRUMS, &ungrouped), [All, Favorites, Own]);
    assert_eq!(
        presets::shelves(wave, &[]).len(),
        3 + wave.categories().len()
    );
}

#[gpui::test]
fn the_browser_returns_to_all_when_its_open_group_disappears(cx: &mut TestAppContext) {
    let rig = Rig::without_project("Mei");
    cx.update(|cx| library::install(&rig.profile, cx));
    let sound = Sound {
        device: Some(DRUMS),
        ..Sound::default()
    };
    let (view, cx) = open(
        cx,
        stand::data(DRUMS, 7, sound),
        &drums::DRUMS,
        Layout::LOW,
        None,
    );
    click(cx, "preset-name");
    let panel = cx.read(|cx| view.read(cx).get(7).unwrap().panel.clone());
    let (list, original) = cx.read(|cx| {
        let list = panel.read(cx).catalog.clone().unwrap();
        let original = list.read(cx).clone();
        (list, original)
    });
    let files = InstrumentPresets::of(rig.profile.folder());
    let bass = files
        .all(Face::Instrument(Instrument::WaveSynth))
        .into_iter()
        .find(|it| it.category() == "Bass")
        .unwrap();
    list.update(cx, |list, cx| {
        *list = Arc::new(vec![library::Listed {
            preset: bass,
            sketch: Sketch::default(),
        }]);
        cx.notify();
    });
    paint(cx);
    click(cx, "shelf-Bass");
    assert_eq!(
        cx.read(|cx| panel.read(cx).shelf),
        presets::Shelf::Category("Bass"),
    );
    list.update(cx, |list, cx| {
        *list = original;
        cx.notify();
    });
    paint(cx);
    assert_eq!(cx.read(|cx| panel.read(cx).shelf), presets::Shelf::All);
    assert!(cx.debug_bounds("shelf-Bass").is_none());
    assert!(cx.debug_bounds("preset-0").is_some());
}

#[gpui::test]
fn the_save_as_form_fits_the_smallest_card_in_each_position(cx: &mut TestAppContext) {
    let gain = Face::Fx(Effect::Gain);
    for (face, family, layout) in [
        (gain, &dynamics::gain::GAIN, Layout::NARROW),
        (DRUMS, &drums::DRUMS, Layout::LOW),
    ] {
        let sound = Sound {
            device: Some(face),
            ..Sound::default()
        };
        let (_, cx) = open(cx, stand::data(face, 7, sound), family, layout, None);
        click(cx, "preset-name");
        click(cx, "preset-save-as");
        let panel = cx.debug_bounds("effect-7").unwrap();
        let actual = family.layout(Open::default(), px(layout.height));
        let (x, y, width, height) = actual.preset_places().whole;
        for id in ["text-field", "preset-ok", "preset-cancel"] {
            let bounds = cx.debug_bounds(id).unwrap();
            assert!(bounds.left() >= panel.left() + px(x));
            assert!(bounds.right() <= panel.left() + px(x + width));
            assert!(bounds.top() >= panel.top() + px(y));
            assert!(bounds.bottom() <= panel.top() + px(y + height));
        }
    }
}

#[gpui::test]
fn the_sampler_note_sits_below_its_shelves_with_an_eight_point_bottom_inset(
    cx: &mut TestAppContext,
) {
    let face = Face::Instrument(Instrument::Sampler);
    let sound = Sound {
        device: Some(face),
        ..Sound::default()
    };
    let (_, cx) = open(
        cx,
        stand::data(face, 7, sound),
        &sampler::SAMPLER,
        Layout::LOW,
        None,
    );
    click(cx, "preset-name");
    let shelves = cx.debug_bounds("shelf-own").unwrap();
    let note = cx.debug_bounds("sampler-preset-note").unwrap();
    let panel = cx.debug_bounds("effect-7").unwrap();
    assert!(note.top() > shelves.bottom());
    assert_eq!((note.left(), note.size.width), (shelves.left(), px(116.)));
    assert_eq!(note.bottom(), panel.top() + px(44. + 248. - 8.));
}

#[gpui::test]
fn search_draws_its_ring_after_a_key_and_keeps_the_same_bounds(cx: &mut TestAppContext) {
    let sound = Sound {
        device: Some(REVERB),
        ..Sound::default()
    };
    let (_, cx) = open(
        cx,
        stand::data(REVERB, 7, sound),
        &reverb::REVERB,
        Layout::EFFECT,
        None,
    );
    click(cx, "preset-name");
    let search = cx.debug_bounds("search-presets").unwrap();
    assert!(cx.debug_bounds("preset-search-ring").is_none());
    cx.simulate_keystrokes("a");
    paint(cx);
    assert_eq!(cx.debug_bounds("preset-search-ring"), Some(search));
    click(cx, "search-presets");
    assert!(cx.debug_bounds("preset-search-ring").is_none());
    assert_eq!(cx.debug_bounds("search-presets"), Some(search));
}

/// It saves the sound, which the bypass does not touch.
#[gpui::test]
fn save_is_green_also_while_the_device_is_off(cx: &mut TestAppContext) {
    let sound = Sound {
        device: Some(REVERB),
        ..Sound::default()
    };
    let mut data = stand::data(REVERB, 7, sound);
    data.bypassed = true;
    let (_, cx) = open(cx, data, &reverb::REVERB, Layout::EFFECT, None);
    click(cx, "preset-name");
    click(cx, "preset-save-as");
    let scale = cx.update(|w, _| w.scale_factor());
    let save = center(cx, "preset-ok");
    let lit = gpui::Background::from(gpui::Hsla::from(gpui::rgb(look::lit_field(true))));
    let quads = cx.update(|w, _| w.painted_quads());
    let is_save = |quad: &&gpui::Quad| {
        let bounds = quad.bounds.map(|edge| px(edge.0 / scale));
        quad.background == lit && bounds.contains(&save)
    };
    assert!(quads.iter().any(|quad| is_save(&quad)));
}

#[test]
fn search_finds_a_preset_by_its_category_in_chinese() {
    const TEST: &str = concat!(
        "effect_panel::family::browser_tests::",
        "search_finds_a_preset_by_its_category_in_chinese",
    );
    if !crate::ui_tests::automation::in_each_language(TEST, &["zh-Hans"]) {
        return;
    }
    let rig = Rig::without_project("Mei");
    let files = InstrumentPresets::of(rig.profile.folder());
    let all = files.all(Face::Instrument(Instrument::WaveSynth));
    let bass = all.iter().find(|it| it.category() == "Bass").unwrap();
    assert!(presets::is_found(bass, "贝斯"));
    assert!(presets::is_found(bass, "bass"));
    assert!(!presets::is_found(bass, "钟铃"));
}

#[gpui::test]
fn the_changed_dot_is_at_x_18_and_centered_on_the_name_at_every_size(cx: &mut TestAppContext) {
    let windows = [
        (REVERB, &reverb::REVERB, Layout::EFFECT, 2, 3.5),
        (
            Face::Fx(Effect::Limiter),
            &dynamics::limiter::LIMITER,
            Layout::PLAIN,
            0,
            4.,
        ),
        (
            Face::Midi(MidiEffect::Transposer),
            &transposer::TRANSPOSER,
            Layout::NARROW_PLAIN,
            3020,
            7.,
        ),
        (
            Face::Fx(Effect::Gain),
            &dynamics::gain::GAIN,
            Layout::NARROW,
            0,
            4.,
        ),
        (DRUMS, &drums::DRUMS, Layout::LARGE, 2187, -6.),
        (DRUMS, &drums::DRUMS, Layout::LOW, 2187, -6.),
    ];
    for (device, family, layout, id, value) in windows {
        let sound = Sound {
            device: Some(device),
            knobs: BTreeMap::from([(id, value)]),
            ..Sound::default()
        };
        let (_, cx) = open(cx, stand::data(device, 7, sound), family, layout, None);
        let panel = cx.debug_bounds("effect-7").unwrap();
        let dot = cx.debug_bounds("preset-edited").unwrap();
        let name = cx.debug_bounds("preset-name").unwrap();
        assert_eq!(dot.left(), panel.left() + px(18.));
        assert_eq!(dot.center().y, name.center().y);
    }
}

/// The song keeps the English name of ours, and a name that a person gave is never translated.
#[gpui::test]
fn the_names_of_our_presets_are_in_the_language_of_the_window(cx: &mut TestAppContext) {
    use crate::ui_tests::automation::in_each_language;
    const HERE: &str = "effect_panel::family::browser_tests::";
    let test = format!("{HERE}the_names_of_our_presets_are_in_the_language_of_the_window");
    if !in_each_language(&test, &["zh-Hans"]) {
        return;
    }
    let mut rig = Rig::untitled("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Beat", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::Drums).unwrap();
    let presets = rig.instrument_presets();
    let ours = presets.named(DRUMS, "Bright Club").unwrap();
    rig.load_instrument_preset(slot, &ours).unwrap();
    // Also the name of a preset of the Synth.
    rig.save_instrument_preset(slot, "Glass Pluck", "", Some("Classic"), false)
        .unwrap();
    rig.load_instrument_preset(slot, &ours).unwrap();
    cx.update(|cx| library::install(&rig.profile, cx));

    // The button of a window without a browser.
    let initial = data(&rig, slot);
    let (view, cx) = open(cx, initial, &drums::DRUMS, Layout::LOW, None);
    cx.read(|cx| {
        let panel = view.read(cx).get(slot.raw()).unwrap().panel.read(cx);
        assert_eq!(panel.preset_chosen(cx), ("明亮俱乐部".into(), false));
    });
    let said = say(cx);
    assert!(said.contains("明亮俱乐部") && !said.contains("Bright Club"));
    click(cx, "preset-name");
    let said = say(cx);
    assert!(said.contains("深邃房间") && !said.contains("Deep Room"));
    let count = presets.all(DRUMS).len();
    let shown = |cx: &mut VisualTestContext| -> Vec<usize> {
        (0..count)
            .filter(|n| cx.debug_bounds(format!("preset-{n}").leak()).is_some())
            .collect()
    };
    cx.simulate_input("俱乐部");
    paint(cx);
    let all = presets.all(DRUMS);
    let place = |name: &str| all.iter().position(|it| it.name == name).unwrap();
    assert_eq!(shown(cx), [place("Bright Club")]);
    cx.simulate_keystrokes("backspace backspace backspace");
    cx.simulate_input("glass");
    paint(cx);
    assert_eq!(shown(cx), [place("Glass Pluck")]);
    assert!(say(cx).contains("Glass Pluck"));
    rig.close();
}

#[gpui::test]
fn a_tall_stage_keeps_its_controls_usable_above_the_browser_and_blocks_them_below(
    cx: &mut TestAppContext,
) {
    const LAYOUT: Layout = Layout::PLAIN;
    const TALL: Family = Family {
        sizes: |_| &[LAYOUT],
        stage: |panel, _, cx| {
            let params = panel.parameters.read(cx);
            let handle = |id: &'static str| {
                let pull = pull::Pull::new(id.into(), Some((2, 100.)), None);
                params.handle(div().size_full(), pull)
            };
            div()
                .child(area(220., 210., 24., 24.).child(handle("above-browser")))
                .child(area(220., 278., 24., 24.).child(handle("under-browser")))
        },
        ..stand::EMPTY
    };
    let sound = Sound {
        device: Some(REVERB),
        ..Sound::default()
    };
    let (view, cx) = open(cx, stand::data(REVERB, 7, sound), &TALL, LAYOUT, None);
    let covered = center(cx, "under-browser");
    let mut events = cx.events(&view);
    click(cx, "preset-name");
    super::tests::drag(cx, "above-browser", point(px(20.), px(0.)));
    assert!(matches!(
        events.try_recv(),
        Ok(PanelEvent::Turn {
            finished: false,
            ..
        })
    ));
    assert!(matches!(
        events.try_recv(),
        Ok(PanelEvent::Turn { finished: true, .. })
    ));

    let none = Modifiers::none();
    let end = covered + point(px(20.), px(0.));
    cx.simulate_mouse_down(covered, MouseButton::Left, none);
    cx.simulate_mouse_move(end, MouseButton::Left, none);
    cx.simulate_mouse_up(end, MouseButton::Left, none);
    assert!(events.try_recv().is_err());
}

#[gpui::test]
fn the_browser_reports_an_unloadable_file(cx: &mut TestAppContext) {
    let (rig, slot) = reverb();
    let files = rig.borrow().instrument_presets();
    std::fs::write(files.files(REVERB).join("Broken.mosspreset"), b"damaged").unwrap();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let before = initial.sound.clone();
    let (_, cx) = open(
        cx,
        initial,
        &reverb::REVERB,
        Layout::EFFECT,
        Some(rig.clone()),
    );
    click(cx, "preset-name");
    cx.simulate_input("broken");
    paint(cx);
    click(cx, line(&rig, "Broken"));
    assert!(cx.debug_bounds("preset-problem").is_some());
    assert_eq!(written(&rig, slot), before);
    rig.borrow_mut().close();
}

#[gpui::test]
fn three_family_trials_and_return_make_one_step(cx: &mut TestAppContext) {
    let (rig, slot) = reverb();
    let before = written(&rig, slot);
    let steps = rig.borrow().editor().history_len();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let (_, cx) = open(
        cx,
        initial,
        &reverb::REVERB,
        Layout::EFFECT,
        Some(rig.clone()),
    );
    click(cx, "preset-name");
    click(cx, line(&rig, "Mix Room"));
    cx.simulate_keystrokes("down");
    paint(cx);
    click(cx, "preset-next");
    assert_eq!(rig.borrow().editor().history_len(), steps);
    let sound = heard(&rig, slot);
    assert_ne!(sound, before);
    cx.simulate_keystrokes("enter");
    paint(cx);
    assert_eq!(rig.borrow().editor().history_len(), steps + 1);
    assert_eq!(written(&rig, slot), sound);
    rig.borrow_mut().undo(UndoScope::Edits).unwrap();
    assert_eq!(written(&rig, slot), before);

    click(cx, "preset-name");
    click(cx, line(&rig, "Mix Room"));
    let steps = rig.borrow().editor().history_len();
    let sound = heard(&rig, slot);
    click(cx, "preset-name");
    assert_eq!(rig.borrow().editor().history_len(), steps + 1);
    assert_eq!(written(&rig, slot), sound);
    rig.borrow_mut().close();
}

#[gpui::test]
fn a_menu_and_the_bars_leave_a_trial_and_any_other_outside_click_keeps_it(cx: &mut TestAppContext) {
    let (rig, slot) = reverb();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let (_, cx) = open(
        cx,
        initial,
        &reverb::REVERB,
        Layout::EFFECT,
        Some(rig.clone()),
    );
    let steps = rig.borrow().editor().history_len();
    click(cx, "preset-name");
    cx.simulate_input("halo");
    paint(cx);
    let halo = line(&rig, "Halo Verse");
    click(cx, halo);
    let row = center(cx, halo);
    let none = Modifiers::none();
    cx.simulate_mouse_down(row, MouseButton::Right, none);
    cx.simulate_mouse_up(row, MouseButton::Right, none);
    paint(cx);
    click(cx, "item-0");
    assert_eq!(rig.borrow().editor().history_len(), steps);
    assert_eq!(rig.borrow().slot_heard(slot).unwrap().preset, "Halo Verse");

    // The bars above start and stop the song.
    cx.simulate_click(point(px(2.), px(2.)), none);
    paint(cx);
    assert_eq!(rig.borrow().editor().history_len(), steps);
    cx.simulate_click(point(px(2.), px(BARS_HEIGHT + 2.)), none);
    paint(cx);
    assert_eq!(rig.borrow().editor().history_len(), steps + 1);
    assert_eq!(
        rig.borrow().project().slot(slot).unwrap().preset,
        "Halo Verse"
    );
    rig.borrow_mut().close();
}

#[gpui::test]
fn save_as_shows_the_write_error_in_the_narrow_form_and_retries_the_same_name(
    cx: &mut TestAppContext,
) {
    let mut rig = Rig::untitled("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Guitar", None))
        .unwrap();
    let slot = rig.insert_effect(track, Effect::Gain, None).unwrap();
    rig.save_instrument_preset(slot, "Solo Trim", "", None, false)
        .unwrap();
    let rig = Rc::new(RefCell::new(rig));
    let gain = Face::Fx(Effect::Gain);
    let folder = rig.borrow().instrument_presets().files(gain);
    let obstruction = folder.join("Copper.new");
    std::fs::create_dir(&obstruction).unwrap();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let (_, cx) = open(
        cx,
        initial,
        &dynamics::gain::GAIN,
        Layout::NARROW,
        Some(rig.clone()),
    );
    click(cx, "preset-name");
    click(cx, "preset-save-as");
    cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    cx.simulate_input("Copper");
    cx.simulate_keystrokes("enter");
    paint(cx);
    let problem = cx.debug_bounds("preset-problem").unwrap();
    let panel = cx
        .debug_bounds(format!("effect-{}", slot.raw()).leak())
        .unwrap();
    assert!(problem.left() >= panel.left() && problem.right() <= panel.right());
    assert!(problem.top() >= panel.top() && problem.bottom() <= panel.bottom());
    let reason = std::fs::File::create(&obstruction).unwrap_err();
    let problem = moss_ui_kit::words::say(&format!("The preset could not be saved: {reason}"));
    assert!(say(cx).contains(problem.as_str()));
    assert!(cx.debug_bounds("preset-ok").is_some());
    assert!(!folder.join("Copper.mosspreset").exists());

    std::fs::remove_dir(obstruction).unwrap();
    cx.simulate_keystrokes("enter");
    paint(cx);
    assert!(cx.debug_bounds("preset-ok").is_none());
    assert!(cx.debug_bounds("preset-problem").is_none());
    assert!(folder.join("Copper.mosspreset").is_file());
    rig.borrow_mut().close();
}

#[gpui::test]
fn a_hand_on_a_grip_keeps_the_keys_from_the_presets_until_escape_gives_it_up(
    cx: &mut TestAppContext,
) {
    let (rig, slot) = reverb();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let song = Some(rig.clone());
    let (view, cx) = open(cx, initial, &reverb::REVERB, Layout::EFFECT, song);
    click(cx, "preset-name");
    let panel = cx.read(|cx| view.read(cx).get(slot.raw()).unwrap().panel.clone());
    let told = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let p = panel.read(cx);
            let hand = p.parameters.read(cx).in_hand();
            (p.is_browsing(), hand, p.value(2, cx))
        })
    };
    let before = told(cx);
    let steps = rig.borrow().editor().history_len();
    let at = center(cx, "decay");
    let none = Modifiers::none();
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    cx.simulate_mouse_move(at + point(px(30.), px(0.)), MouseButton::Left, none);
    paint(cx);
    let pulled = told(cx);
    assert_eq!((pulled.0, pulled.1), (true, Some(2)));
    assert_ne!(pulled.2, before.2);

    cx.simulate_keystrokes("down enter");
    paint(cx);
    assert_eq!(told(cx), pulled);
    assert_eq!(rig.borrow().slot_tried(), None);

    cx.simulate_keystrokes("escape");
    paint(cx);
    assert_eq!(told(cx), before);
    cx.simulate_mouse_up(at, MouseButton::Left, none);
    assert_eq!(rig.borrow().editor().history_len(), steps);
    cx.simulate_keystrokes("escape");
    paint(cx);
    assert!(!told(cx).0, "the next one closes the browser");
}

#[gpui::test]
fn a_number_is_typed_at_its_knob_or_at_the_grip_while_the_browser_covers_the_knob(
    cx: &mut TestAppContext,
) {
    let (rig, slot) = reverb();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let song = Some(rig.clone());
    let (view, cx) = open(cx, initial, &reverb::REVERB, Layout::EFFECT, song);
    let panel = cx.read(|cx| view.read(cx).get(slot.raw()).unwrap().panel.clone());
    for (is_covered, typed) in [(false, 3.), (true, 7.)] {
        if is_covered {
            click(cx, "preset-name");
        }
        // The field takes the place of the knob.
        let knob = cx.debug_bounds("knob-2");
        assert_eq!(knob.is_none(), is_covered);
        let grip = center(cx, "decay");
        double(cx, "decay");
        paint(cx);
        let field = cx.debug_bounds("field-2").expect("one sees what one types");
        let over = |b: Rect| b.contains(&field.center());
        // The grip stays in sight above it.
        let below = field.top() - grip.y;
        let is_near = field.center().x == grip.x && px(12.) < below && below < px(20.);
        assert_eq!(is_near, is_covered);
        assert_eq!(knob.is_some_and(over), !is_covered);
        cx.simulate_input(&typed.to_string());
        cx.simulate_keystrokes("enter");
        paint(cx);
        assert_eq!(cx.read(|cx| panel.read(cx).value(2, cx)), typed);
        assert!(cx.read(|cx| panel.read(cx).is_browsing()) == is_covered);
    }
}

#[gpui::test]
fn save_waits_until_the_window_knows_what_has_become_of_a_choice(cx: &mut TestAppContext) {
    let (rig, slot) = reverb();
    rig.borrow_mut()
        .turn_knobs(slot, &[(2, Some(1.1))])
        .unwrap();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    // Nobody answers here.
    let (view, cx) = open(cx, initial.clone(), &reverb::REVERB, Layout::EFFECT, None);
    click(cx, "preset-name");
    cx.simulate_input("floating");
    paint(cx);
    let mut events = cx.events(&view);
    click(cx, line(&rig, "Halo Verse"));
    let tried = events.try_recv().unwrap();
    assert!(matches!(tried, PanelEvent::TryPreset { .. }), "{tried:?}");
    click(cx, "preset-save");
    click(cx, "preset-revert");
    assert!(events.try_recv().is_err());
    assert!(cx.debug_bounds("preset-ok").is_none());

    // The song has refused it, so the sound is the one from before.
    view.update(cx, |panels, cx| panels.answered(initial.clone(), cx));
    paint(cx);
    click(cx, "preset-save");
    let saved = events.try_recv().unwrap();
    let PanelEvent::SavePreset { name, replace, .. } = saved else {
        panic!("{saved:?}")
    };
    assert_eq!((name, replace), (initial.sound.name, true));
}

#[gpui::test]
fn only_a_name_makes_save_as_keep_what_somebody_tries(cx: &mut TestAppContext) {
    let (rig, slot) = reverb();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let steps = rig.borrow().editor().history_len();
    let before = written(&rig, slot);
    let song = Some(rig.clone());
    let (_, cx) = open(cx, initial.clone(), &reverb::REVERB, Layout::EFFECT, song);
    for is_saved in [false, true] {
        click(cx, "preset-name");
        cx.simulate_input("floating");
        paint(cx);
        click(cx, line(&rig, "Halo Verse"));
        assert_eq!(rig.borrow().slot_tried(), Some(slot));
        let tried = heard(&rig, slot);
        assert_ne!(tried.knobs, before.knobs);
        click(cx, "preset-save-as");
        assert_eq!(written(&rig, slot), before);
        if is_saved {
            cx.simulate_input("Copper");
            cx.simulate_keystrokes("enter");
            paint(cx);
            assert_eq!(rig.borrow().slot_tried(), None);
            // The song and the file have what sounded.
            let now = written(&rig, slot);
            assert_eq!(now.knobs, tried.knobs);
            let files = rig.borrow().instrument_presets();
            assert!(!files.named(REVERB, "Copper").unwrap().differs_from(&now));
        } else {
            cx.simulate_keystrokes("escape");
            paint(cx);
            assert_eq!(
                rig.borrow().slot_tried(),
                Some(slot),
                "it goes on below the form"
            );
        }
        cx.simulate_keystrokes("escape");
        paint(cx);
        let rig = rig.borrow();
        let name = &rig.project().slot(slot).unwrap().preset;
        let is_there = name == "Copper";
        assert_eq!(is_there, is_saved, "{name:?}");
        assert_eq!(rig.editor().history_len() > steps, is_saved);
    }
}

#[gpui::test]
fn a_file_that_cannot_be_written_leaves_the_trial_and_the_history(cx: &mut TestAppContext) {
    let (rig, slot) = reverb();
    let folder = rig.borrow().instrument_presets().files(REVERB);
    let obstruction = folder.join("Copper.new");
    std::fs::create_dir(&obstruction).unwrap();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let steps = rig.borrow().editor().history_len();
    let before = written(&rig, slot);
    let song = Some(rig.clone());
    let (_, cx) = open(cx, initial, &reverb::REVERB, Layout::EFFECT, song);
    click(cx, "preset-name");
    cx.simulate_input("halo");
    paint(cx);
    click(cx, line(&rig, "Halo Verse"));
    let tried = heard(&rig, slot);
    click(cx, "preset-save-as");
    cx.simulate_input("Copper");
    cx.simulate_keystrokes("enter");
    paint(cx);
    assert!(cx.debug_bounds("preset-problem").is_some());
    assert_eq!(rig.borrow().slot_tried(), Some(slot));
    assert_eq!(rig.borrow().editor().history_len(), steps);
    assert_eq!(
        (written(&rig, slot), heard(&rig, slot)),
        (before, tried.clone())
    );

    // The same name again, and now the song gets it.
    std::fs::remove_dir(obstruction).unwrap();
    cx.simulate_keystrokes("enter");
    paint(cx);
    assert_eq!(rig.borrow().slot_tried(), None);
    let now = written(&rig, slot);
    assert_eq!((now.name.as_str(), &now.knobs), ("Copper", &tried.knobs));
    let files = rig.borrow().instrument_presets();
    assert!(!files.named(REVERB, "Copper").unwrap().differs_from(&now));
    rig.borrow_mut().close();
}

/// It is about the file, so the song has nothing of it until somebody takes the sound.
#[gpui::test]
fn renaming_what_somebody_tries_does_not_keep_it(cx: &mut TestAppContext) {
    let (rig, slot) = reverb();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let steps = rig.borrow().editor().history_len();
    let before = written(&rig, slot);
    let song = Some(rig.clone());
    let (view, cx) = open(cx, initial, &reverb::REVERB, Layout::EFFECT, song);
    click(cx, "preset-name");
    cx.simulate_input("halo");
    paint(cx);
    click(cx, line(&rig, "Halo Verse"));
    let tried = heard(&rig, slot);
    // The same preset gets another sound in the window of another song.
    let file = |name: &str| {
        let files = rig.borrow().instrument_presets();
        files
            .named(REVERB, name)
            .unwrap()
            .file()
            .unwrap()
            .to_owned()
    };
    std::fs::copy(file("Close Booth"), file("Halo Verse")).unwrap();
    let panel = cx.read(|cx| view.read(cx).get(slot.raw()).unwrap().panel.clone());
    cx.update(|w, cx| {
        panel.update(cx, |p, cx| p.open_form(Some("Halo Verse".into()), w, cx));
    });
    paint(cx);
    cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    cx.simulate_input("Copper");
    cx.simulate_keystrokes("enter");
    paint(cx);
    let files = rig.borrow().instrument_presets();
    assert!(files.named(REVERB, "Halo Verse").is_err());
    assert_eq!(rig.borrow().slot_tried(), Some(slot));
    assert_eq!(rig.borrow().editor().history_len(), steps);
    assert_eq!(written(&rig, slot), before);
    let now = heard(&rig, slot);
    assert_eq!((now.name.as_str(), &now.knobs), ("Copper", &tried.knobs));
    // Taking it is one step, with the new name.
    rig.borrow_mut().keep_tried().unwrap();
    assert_eq!(written(&rig, slot), now);
    assert_eq!(rig.borrow().editor().history_len(), steps + 1);
    rig.borrow_mut().close();
}

#[gpui::test]
fn tab_stays_in_the_form_and_the_search_gets_the_keys_back(cx: &mut TestAppContext) {
    let (rig, slot) = reverb();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let song = Some(rig.clone());
    let (_, cx) = open(cx, initial, &reverb::REVERB, Layout::EFFECT, song);
    let press = |cx: &mut VisualTestContext, key: &str| {
        cx.simulate_keystrokes(key);
        paint(cx);
        name_in_focus(cx)
    };
    let shown = |cx: &mut VisualTestContext| {
        let mut all = rig.borrow().instrument_presets().all(REVERB);
        all.retain(|it| cx.debug_bounds(line(&rig, &it.name)).is_some());
        all.into_iter().map(|it| it.name).collect::<Vec<_>>()
    };
    click(cx, "preset-name");
    // The buttons of the browser are stops, too.
    tab_until(
        cx,
        |cx| {
            press(cx, "tab");
        },
        |cx| name_in_focus(cx) == "Save As…",
    );
    for (way, typed) in [("enter", "halo"), ("escape", " verse")] {
        if way == "escape" {
            click(cx, "preset-save-as");
        } else {
            press(cx, "enter");
        }
        assert!(cx.debug_bounds("preset-ok").is_some());
        let name = name_in_focus(cx);
        for keys in [["tab", "tab", "tab"], ["shift-tab"; 3]] {
            let wanted = match keys[0] {
                "tab" => ["Save", "Cancel", &name],
                _ => ["Cancel", "Save", &name],
            };
            assert_eq!(keys.map(|key| press(cx, key)), wanted);
        }
        press(cx, "shift-tab");
        press(cx, way);
        assert!(cx.debug_bounds("preset-ok").is_none(), "{way}");
        // The search has the keys.
        cx.simulate_input(typed);
        paint(cx);
        assert_eq!(shown(cx), ["Halo Verse"], "{way}");
    }
    click(cx, "preset-save-as");
    cx.simulate_input("Birch");
    press(cx, "tab");
    press(cx, "enter");
    assert!(cx.debug_bounds("preset-ok").is_none());
    // "halo verse" is still there.
    cx.simulate_keystrokes(&["backspace"; 10].join(" "));
    cx.simulate_input("bir");
    paint(cx);
    assert_eq!(shown(cx), ["Birch"]);
    assert_eq!(rig.borrow().slot_tried(), None);
}

#[gpui::test]
fn tab_comes_back_to_the_search(cx: &mut TestAppContext) {
    let (rig, slot) = reverb();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let (_, cx) = open(cx, initial, &reverb::REVERB, Layout::EFFECT, Some(rig));
    click(cx, "preset-name");
    // A field for text has no name for a screen reader.
    let search = name_in_focus(cx);
    let mut around = |key: &str| {
        let mut names = Vec::new();
        loop {
            cx.simulate_keystrokes(key);
            paint(cx);
            let name = name_in_focus(cx);
            if name == search {
                return names;
            }
            names.push(name);
            assert!(names.len() < 40, "{names:?}");
        }
    };
    let names = around("tab");
    assert_eq!(names[0], "Save As…");
    assert_eq!(names.last().unwrap(), "Next Preset");
    let mut back = around("shift-tab");
    back.reverse();
    assert_eq!(back, names);
}

#[test]
fn a_long_name_of_a_preset_is_smaller_before_it_ends_in_dots() {
    // How wide a name is in the usual size. A small one is a little wider than its share.
    let size = |whole: f32| {
        super::presets::name_size(px(173.), |size| {
            let share = size / px(23.);
            px(whole * share + 10. * (1. - share))
        })
    };
    assert_eq!(size(90.), px(23.));
    assert_eq!(size(173.), px(23.));
    // "Duck to Side Chain" of the Compressor.
    assert_eq!(size(197.), px(20.));
    // Its share of 20 points would be just 173 wide.
    assert_eq!(size(198.9), px(19.));
    assert_eq!(size(400.), px(16.));
}
