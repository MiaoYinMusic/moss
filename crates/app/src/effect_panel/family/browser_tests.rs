//! Exercise the shared preset browser with hidden panels and an offline session.

use super::*;
use crate::effect_panel::tests::center;
use crate::presenters::{effects::Effects, support::Rig};
use gpui::{FocusHandle, Modifiers, TestAppContext, VisualTestContext};
use moss_project_model::{SlotId, TrackKind};
use std::cell::RefCell;
use std::rc::Rc;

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

fn data(rig: &Rig, slot: SlotId) -> PanelData {
    let slot = rig.project().slot(slot).unwrap();
    let mut data = preview::data(REVERB, slot.id.raw(), Sound::of(slot));
    data.fitted = InstrumentPreset::fitted(rig.project(), slot);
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
    let (host, cx) = cx.add_window_view(|w, cx| {
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        let panels = cx.new(|cx| {
            let mut panels = Panels::default();
            panels.open_as(data, Some(family), cx);
            if let Some(rig) = rig.as_ref().map(Rc::downgrade) {
                cx.subscribe_self(move |panels, event: &PanelEvent, cx| {
                    let Some(rig) = rig.upgrade() else { return };
                    let mut rig = rig.borrow_mut();
                    Effects::event(&mut rig, event).unwrap();
                    panels.set_data(vec![self::data(&rig, SlotId::from_raw(slot))], cx);
                    library::refresh(cx);
                })
                .detach();
            }
            panels
        });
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
fn reverb_replaces_its_cards_finds_good_for_and_restores_the_tried_sound(cx: &mut TestAppContext) {
    let (rig, slot) = reverb();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let data = data(&rig.borrow(), slot);
    let before = data.sound.clone();
    let (_, cx) = open(
        cx,
        data,
        &example::REVERB,
        Layout::EFFECT,
        Some(rig.clone()),
    );
    assert!(cx.debug_bounds("knob-2").is_some());
    click(cx, "preset-name");
    assert!(cx.debug_bounds("search-presets").is_some());
    assert!(cx.debug_bounds("knob-2").is_none());
    cx.simulate_input("floating");
    paint(cx);
    assert!(cx.debug_bounds("preset-0").is_none());
    click(cx, "preset-1");
    assert!(say(cx).contains("Halo Verse"));
    let tried = Sound::of(rig.borrow().project().slot(slot).unwrap());
    assert_eq!(tried.name, "Halo Verse");
    assert_eq!(tried.knobs[&2], 3.5);

    cx.simulate_keystrokes("escape");
    paint(cx);
    assert!(cx.debug_bounds("search-presets").is_none());
    assert!(cx.debug_bounds("knob-2").is_some());
    assert!(say(cx).contains("Close Booth"));
    assert_eq!(
        Sound::of(rig.borrow().project().slot(slot).unwrap()),
        before
    );

    super::tests::drag(cx, "knob-2", point(px(0.), px(-20.)));
    paint(cx);
    assert!(cx.debug_bounds("preset-edited").is_some());
    assert!(say(cx).contains("Close Booth (Edited)"));
    click(cx, "preset-name");
    click(cx, "preset-1");
    // A change can reach the song before the browser gets the next snapshot.
    rig.borrow_mut()
        .turn_knobs(slot, &[(2, Some(1.7))])
        .unwrap();
    cx.simulate_keystrokes("escape");
    paint(cx);
    let after = Sound::of(rig.borrow().project().slot(slot).unwrap());
    assert_eq!(after.name, "Halo Verse");
    assert_eq!(after.knobs[&2], 1.7);
    rig.borrow_mut().close();
}

#[gpui::test]
fn saving_and_starring_in_one_window_refreshes_the_other_and_steps_wrap(cx: &mut TestAppContext) {
    let (rig, slot) = reverb();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let (other, other_cx) = open(cx, initial.clone(), &example::REVERB, Layout::EFFECT, None);
    click(other_cx, "preset-name");
    let (front, cx) = open(
        cx,
        initial,
        &example::REVERB,
        Layout::EFFECT,
        Some(rig.clone()),
    );
    click(cx, "preset-previous");
    assert_eq!(
        rig.borrow().project().slot(slot).unwrap().preset,
        "Halo Verse"
    );
    click(cx, "preset-next");
    assert_eq!(
        rig.borrow().project().slot(slot).unwrap().preset,
        "Close Booth"
    );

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
    let row = cx.debug_bounds("preset-1").unwrap();
    let star = point(row.left() + px(14.), row.center().y);
    cx.simulate_click(star, Modifiers::none());
    paint(cx);
    assert_eq!(starred(cx, &front), Some(true));
    assert_eq!(starred(cx, &other), Some(true));
    rig.borrow_mut().close();
}

#[gpui::test]
fn drums_keeps_its_controls_below_the_stage_while_browsing(cx: &mut TestAppContext) {
    let rig = Rig::without_project("Mei");
    cx.update(|cx| library::install(&rig.profile, cx));
    let sound = Sound {
        device: Some(DRUMS),
        ..Sound::default()
    };
    let (_, cx) = open(
        cx,
        preview::data(DRUMS, 7, sound),
        &preview::DRUMS,
        Layout::LOW_DRUMS,
        None,
    );
    click(cx, "preset-name");
    let search = cx.debug_bounds("search-presets").unwrap();
    let panel = cx.debug_bounds("effect-7").unwrap();
    assert!(search.left() > panel.left() + px(442.));
    assert!(cx.debug_bounds("preset-0").is_some());
    assert!(cx.debug_bounds("knob-2101").is_some());
}

#[gpui::test]
fn the_small_browser_offers_shelves_and_reports_an_unloadable_file(cx: &mut TestAppContext) {
    let (rig, slot) = reverb();
    let files = rig.borrow().instrument_presets();
    std::fs::write(files.files(REVERB).join("Broken.mosspreset"), b"damaged").unwrap();
    cx.update(|cx| library::install(&rig.borrow().profile, cx));
    let initial = data(&rig.borrow(), slot);
    let before = initial.sound.clone();
    let (view, cx) = open(
        cx,
        initial,
        &preview::SMALL,
        Layout::SMALL,
        Some(rig.clone()),
    );
    click(cx, "preset-name");
    assert!(cx.debug_bounds("reverb-tail").is_none());
    assert!(cx.debug_bounds("knob-2").is_none());
    assert!(cx.debug_bounds("shelf-all").is_none());
    click(cx, "preset-shelf");
    cx.simulate_keystrokes("escape");
    paint(cx);
    assert!(cx.debug_bounds("search-presets").is_some());
    assert!(cx.debug_bounds("item-0").is_none());
    click(cx, "preset-shelf");
    cx.simulate_keystrokes("down enter");
    paint(cx);
    cx.read(|cx| {
        let panel = view.read(cx).get(slot.raw()).unwrap().panel.read(cx);
        assert_eq!(panel.shelf, presets::Shelf::Favorites);
    });
    assert!(cx.debug_bounds("preset-0").is_none());
    click(cx, "preset-shelf");
    cx.simulate_keystrokes("up enter");
    paint(cx);
    click(cx, "preset-0");
    assert!(cx.debug_bounds("preset-problem").is_some());
    assert_eq!(
        Sound::of(rig.borrow().project().slot(slot).unwrap()),
        before
    );
    rig.borrow_mut().close();
}
