//! Exercise the family frame and its Reverb in hidden GPUI windows.

use super::*;
use crate::effect_panel::tests::{center, double, name_in_focus, tab_until};
use crate::presenters::support::Rig;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use moss_project_model::{Automated, SlotId, TrackKind};
use std::rc::Rc;

fn setup<'a>(
    cx: &'a mut TestAppContext,
    slots: &[u128],
) -> (Entity<Panels>, &'a mut VisualTestContext) {
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut panels = Panels::default();
        for &slot in slots {
            let device = Face::Fx(Effect::Reverb);
            let sound = Sound {
                device: Some(device),
                ..Sound::default()
            };
            let data = stand::data(device, slot, sound);
            panels.open_as(data, Some(&reverb::REVERB), cx);
        }
        panels
    });
    cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + 480.)));
    (view, cx)
}

pub(super) fn drag(cx: &mut VisualTestContext, id: &'static str, offset: Pos) {
    let at = center(cx, id);
    let to = at + offset;
    let none = Modifiers::none();
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    cx.simulate_mouse_up(to, MouseButton::Left, none);
}

pub(in crate::effect_panel) fn key(name: &'static str) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: gpui::Keystroke::parse(name).unwrap(),
        is_held: false,
        prefer_character_input: false,
    }
}

pub(in crate::effect_panel) fn page_key(
    cx: &mut VisualTestContext,
    view: &Entity<Panels>,
    event: &KeyDownEvent,
) -> bool {
    cx.update(|w, cx| view.update(cx, |panels, cx| panels.page_key(event, false, w, cx)))
}

#[test]
fn a_window_takes_the_largest_size_that_has_room() {
    assert_eq!(Layout::LARGE.extent(), size(px(900.), px(672.)));
    assert_eq!(Layout::LOW.extent(), size(px(900.), px(480.)));
    let open = Open::default();
    let height = |room| drums::DRUMS.layout(open, px(room)).height;
    assert_eq!(
        [900., 672., 671., 480., 300.].map(height),
        [672., 672., 480., 480., 480.]
    );
}

#[test]
fn every_size_gives_the_browser_its_card_shelves_search_list_and_buttons() {
    for (layout, width, search, revert) in [
        (Layout::EFFECT, 796., 448., 588.),
        (Layout::PLAIN, 796., 448., 588.),
        (Layout::NARROW, 536., 188., 328.),
        (Layout::NARROW_PLAIN, 536., 188., 328.),
    ] {
        let places = layout.preset_places();
        assert_eq!(places.whole, (12., 264., width, 204.));
        let Shelves::Column(shelves) = places.shelves else {
            panic!("the shelves belong in a column");
        };
        assert_eq!(shelves, (8., 8., 116., 188.));
        assert_eq!(places.search, (132., 8., search, 26.));
        assert_eq!(places.list, (132., 39., width - 140., 157.));
        assert_eq!(places.background, Some(0x292c2d));
        assert_eq!(
            places.buttons.unwrap(),
            [
                (revert, 9., 60., 24.),
                (revert + 68., 9., 48., 24.),
                (revert + 124., 9., 76., 24.),
            ],
        );
    }
    for (layout, height) in [(Layout::LARGE, 388.), (Layout::LOW, 248.)] {
        let places = layout.preset_places();
        assert_eq!(places.whole, (454., 44., 434., height));
        let Shelves::Column(shelves) = places.shelves else {
            panic!("the shelves belong in a column");
        };
        assert_eq!(shelves, (8., 8., 116., height - 16.));
        assert_eq!(places.search, (132., 8., 294., 26.));
        assert_eq!(places.list, (132., 39., 294., height - 79.));
        assert_eq!(places.background, Some(0x282b2c));
        let y = height - 32.;
        assert_eq!(
            places.buttons.unwrap(),
            [
                (132., y, 60., 24.),
                (200., y, 48., 24.),
                (256., y, 76., 24.)
            ],
        );
    }
}

#[test]
fn removing_the_third_row_also_removes_its_gap() {
    for (layout, width) in [(Layout::NARROW_PLAIN, 560.), (Layout::PLAIN, 820.)] {
        assert_eq!(layout.height, 480.);
        assert_eq!(layout.stage(), (12., 44., width - 24., 292.));
        assert_eq!(layout.knobs(), (12., 344., width - 24., 124.));
        assert_eq!(layout.cards(), (12., 468., width - 24., 0.));
    }
}

#[test]
fn the_preset_and_stage_controls_share_the_width_set_by_the_layout() {
    for (layout, width) in [
        (Layout::EFFECT, 278.),
        (Layout::PLAIN, 278.),
        (Layout::NARROW, 278.),
        (Layout::NARROW_PLAIN, 278.),
        (Layout::LARGE, 306.),
        (Layout::LOW, 306.),
        ((dynamics::gain::GAIN.sizes)(Open::default())[0], 228.),
    ] {
        let (x, y, w, h) = layout.preset_row();
        assert_eq!((x, w, h), (24., width, 30.));
        let start = x + width + 8.;
        assert_eq!(
            layout.stage_end(),
            (start, y, layout.width - 24. - start, h)
        );
    }
}

/// The words beside it are 24 high and lie at 57 in the large size and at 53 in the small one.
#[test]
fn the_preset_row_lies_the_same_in_both_sizes() {
    for (layout, words) in [(Layout::LARGE, 57.), (Layout::LOW, 53.)] {
        let middle = words + 12.;
        for (_, y, _, h) in [layout.preset_row(), layout.stage_end()] {
            assert_eq!((y + h / 2., h), (middle, 30.));
        }
    }
}

#[test]
fn only_the_820_point_browser_uses_two_columns_and_all_rows_are_28_points() {
    for (layout, columns) in [
        (Layout::EFFECT, 2),
        (Layout::PLAIN, 2),
        (Layout::NARROW, 1),
        (Layout::NARROW_PLAIN, 1),
        (Layout::LARGE, 1),
        (Layout::LOW, 1),
    ] {
        let places = layout.preset_places();
        assert_eq!((places.columns, places.row), (columns, 28.));
        assert_eq!(places.column_gap, 10.);
    }
}

#[test]
fn cards_share_a_row_evenly_or_as_wide_as_they_say() {
    let row = (12., 44., 200., 72.);
    assert_eq!(
        Layout::split(row, Some([80., 112.])),
        [(12., 44., 80., 72.), (100., 44., 112., 72.)]
    );
    assert_eq!(
        Layout::split::<2>(row, None),
        [(12., 44., 96., 72.), (116., 44., 96., 72.)]
    );
}

#[gpui::test]
fn a_knob_turns_by_drag_and_opens_a_value_editor_on_double_click(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, &[7]);
    let value = |cx: &mut VisualTestContext| {
        cx.read(|cx| view.read(cx).get(7).unwrap().panel.read(cx).value(2, cx))
    };
    let before = value(cx);
    drag(cx, "knob-2", point(px(0.), px(-20.)));
    assert!(value(cx) > before);
    double(cx, "knob-2");
    assert!(cx.debug_bounds("text-field").is_some());
    cx.simulate_input("1.5 s");
    cx.simulate_keystrokes("enter");
    assert_eq!(value(cx), 1.5);
}

#[gpui::test]
fn the_low_decay_grip_turns_time_and_frequency_together(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, &[7]);
    let mut events = cx.events(&view);
    let from = cx.read(|cx| {
        let panel = view.read(cx).get(7).unwrap().panel.read(cx);
        [13, 14].map(|id| panel.value(id, cx))
    });
    drag(cx, "low-decay", point(px(25.), px(-12.)));
    let PanelEvent::Turn {
        knobs,
        finished: false,
        ..
    } = events.try_recv().unwrap()
    else {
        panic!("the drag must send a preview");
    };
    assert_eq!(knobs.len(), 2);
    assert_eq!(knobs[0].0, 13);
    assert_ne!(knobs[0].1, from[0]);
    assert_eq!(knobs[1].0, 14);
    assert!(knobs[1].1 > from[1]);
    assert_eq!(
        events.try_recv().unwrap(),
        PanelEvent::Turn {
            slot: 7,
            knobs,
            finished: true
        }
    );
}

fn news(level: f32) -> News<'static> {
    static HEARD: BTreeMap<u16, f64> = BTreeMap::new();
    News {
        meters: Meters {
            output: [level; 2],
            ..Meters::default()
        },
        ..News::quiet(&HEARD)
    }
}

#[gpui::test]
fn the_front_window_gets_every_meter_reading_and_two_behind_take_turns(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, &[7, 8, 9]);
    for (behind, level) in [(8, 0.3), (7, 0.5), (8, 0.7), (7, 0.9)] {
        view.update(cx, |p, cx| {
            let read = p.listening(cx);
            assert_eq!(read, [9, behind]);
            for slot in read {
                p.hear(slot, &news(level), cx);
            }
        });
        cx.read(|cx| {
            let heard = |slot| {
                view.read(cx)
                    .get(slot)
                    .unwrap()
                    .panel
                    .read(cx)
                    .family
                    .as_ref()
                    .map(|(_, live)| live)
                    .unwrap()
                    .read(cx)
                    .shown()
                    .meters
                    .output[0]
            };
            assert_eq!(heard(9), level);
            assert_eq!(heard(behind), level);
            assert!(heard(if behind == 7 { 8 } else { 7 }) < level);
        });
    }
}

#[gpui::test]
fn the_title_drags_the_window_and_the_power_button_only_switches_it(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, &[7]);
    cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + 672.)));
    let start = cx.debug_bounds("effect-7").unwrap();
    assert!(cx.debug_bounds("title-rule").is_none());
    let offset = point(px(-30.), px(25.));
    drag(cx, "title-7", offset);
    let moved = cx.debug_bounds("effect-7").unwrap();
    assert_eq!(moved.origin, start.origin + offset);
    drag(cx, "effect-power", offset);
    assert_eq!(cx.debug_bounds("effect-7"), Some(moved));
    cx.read(|cx| {
        let panel = view.read(cx).get(7).unwrap().panel.read(cx);
        assert!(panel.data.bypassed);
        let (_, live) = panel.family.as_ref().unwrap();
        assert!(!live.read(cx).shown().is_on);
    });
}

#[gpui::test]
fn a_title_control_has_a_rule_and_keeps_the_panel_still_when_pressed(cx: &mut TestAppContext) {
    let device = Face::Fx(Effect::Compressor);
    let (_, cx) = stand::open_window(cx, device, &dynamics::compressor::COMPRESSOR);
    cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + 672.)));
    let start = cx.debug_bounds("effect-7").unwrap();
    let rule = cx.debug_bounds("title-rule").unwrap();
    assert_eq!(
        rule.origin,
        point(start.right() - px(47.), start.top() + px(9.)),
    );
    assert_eq!(rule.size, size(px(1.), px(16.)));
    let offset = point(px(-30.), px(25.));
    drag(cx, "side-chain", offset);
    assert_eq!(cx.debug_bounds("effect-7"), Some(start));
    drag(cx, "title-7", offset);
    assert_eq!(
        cx.debug_bounds("effect-7").unwrap().origin,
        start.origin + offset
    );
}

#[gpui::test]
fn a_long_name_of_a_track_ends_before_the_first_control_in_the_title(cx: &mut TestAppContext) {
    let device = Face::Fx(Effect::Compressor);
    let (view, cx) = stand::open_window(cx, device, &dynamics::compressor::COMPRESSOR);
    let sound = Sound {
        device: Some(device),
        ..Sound::default()
    };
    let mut data = stand::data(device, 7, sound);
    data.track = "Ben’s double, second verse, take three, wider than in the chorus, but only \
                  in the last four bars before the band comes back in"
        .into();
    view.update(cx, |panels, cx| panels.set_data(vec![data], cx));
    cx.run_until_parked();
    let panel = cx.debug_bounds("effect-7").unwrap();
    let track = cx.debug_bounds("title-track").unwrap();
    // The side-chain title control begins 259 points before the right edge.
    assert_eq!(track.right(), panel.right() - px(259. + 8.));
}

/// The whole window of a song with the family window of one slot in front.
pub(super) struct Whole {
    rig: Rig,
    pub document: Entity<crate::project_window::workspace::Workspace>,
    pub shell: Entity<crate::project_window::ProjectWindow>,
    pub slot: SlotId,
}

impl Whole {
    pub fn open<'a>(
        cx: &'a mut TestAppContext,
        device: Face,
        family: &'static Family,
        side_chain: Option<&str>,
    ) -> (Self, &'a mut VisualTestContext) {
        use crate::presenters::{devices::SessionDevices, library::Library};
        use crate::project_window::{ProjectWindow, workspace::Workspace};
        use moss_project_model::demo;
        use moss_project_session::Session;

        let rig = Rig::without_project("Anna");
        let mut session = Session::with_editor(demo::editor(40, 7), rig.setup()).unwrap();
        let kind = match device {
            Face::Fx(_) => TrackKind::Audio,
            _ => TrackKind::Instrument,
        };
        let track = session
            .edit(|editor| editor.add_track(kind, "Vocals", None))
            .unwrap();
        let slot = match device {
            Face::Fx(effect) => session.insert_effect(track, effect, None),
            Face::Midi(effect) => session.insert_midi_effect(track, effect, None),
            Face::Instrument(instrument) => session.insert_instrument(track, instrument),
        };
        let slot = slot.unwrap();
        let document = cx.new(|_| Workspace::demo(session));
        let library = cx.update(|cx| {
            crate::commands::bind_keys(cx);
            crate::commands::listen(cx);
            let devices = Rc::new(SessionDevices::new(
                rig.profile.clone(),
                rig.keyboards.clone(),
            ));
            devices.attach(&document);
            crate::settings_window::install(rig.folder().into(), devices, cx);
            crate::favorites::install(rig.profile.clone(), cx);
            Library::new(Rc::default(), cx)
        });
        let (shell, cx) = cx.add_window_view(|w, cx| {
            ProjectWindow::new(document.clone(), &library, None, None, w, cx)
        });
        let sound = Sound {
            device: Some(device),
            ..Sound::default()
        };
        let mut data = stand::data(device, slot.raw(), sound);
        data.side_chain = side_chain.map(Into::into);
        let panels = cx.read(|cx| shell.read(cx).effects.panels.clone());
        panels.update(cx, |panels, cx| panels.open_as(data, Some(family), cx));
        cx.simulate_resize(crate::application::WINDOW);
        let whole = Self {
            rig,
            document,
            shell,
            slot,
        };
        (whole, cx)
    }

    pub fn close(self, cx: &mut VisualTestContext) {
        self.document
            .update(cx, |document, _| document.close())
            .unwrap();
        drop(self.rig);
    }
}

#[gpui::test]
fn a_lost_mouse_release_does_not_turn_transpose_in_the_other_alternative(cx: &mut TestAppContext) {
    use crate::commands::OpenAlternative;
    use gpui::{MouseButton, MouseExitEvent};
    use moss_project_model::ChangeId;
    use transposer::{BY, TRANSPOSER};

    let device = Face::Midi(MidiEffect::Transposer);
    let (whole, cx) = Whole::open(cx, device, &TRANSPOSER, None);
    let other = whole.document.update(cx, |document, _| {
        let session = document.session_mut();
        session.save_as(&whole.rig.song()).unwrap();
        session.new_alternative("Slow").unwrap()
    });
    let frame = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|w, cx| whole.shell.update(cx, |shell, cx| shell.tick(w, cx)));
        cx.run_until_parked();
    };
    let alternative = |cx: &VisualTestContext| {
        cx.read(|cx| whole.document.read(cx).session().editor().alternative())
    };
    let setting = |cx: &VisualTestContext| {
        cx.read(|cx| whole.document.read(cx).session().setting(whole.slot, BY))
    };
    frame(cx);
    let from = center(cx, "knob-3020");
    let to = from - point(px(0.), px(20.));
    let none = Modifiers::none();
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    assert_ne!(setting(cx), Some(0.));

    cx.dispatch_action(OpenAlternative { id: ChangeId::MAIN });
    assert_eq!(alternative(cx), other);
    cx.simulate_event(MouseExitEvent {
        position: point(px(-1.), to.y),
        pressed_button: None,
        modifiers: none,
    });
    cx.dispatch_action(OpenAlternative { id: ChangeId::MAIN });
    assert_eq!(alternative(cx), ChangeId::MAIN);
    frame(cx);
    cx.simulate_mouse_move(to, None, none);
    frame(cx);
    assert_eq!(setting(cx), Some(0.));
    whole.close(cx);
}

#[gpui::test]
fn the_family_side_chain_opens_its_menu_without_moving_the_panel(cx: &mut TestAppContext) {
    use crate::menus::Popup;

    let source = "Ben’s vocal bus with a name that does not fit in the title";
    let (whole, cx) = Whole::open(
        cx,
        Face::Fx(Effect::Compressor),
        &dynamics::compressor::COMPRESSOR,
        Some(source),
    );
    let id: &'static str = format!("effect-{}", whole.slot.raw()).leak();
    let start = cx.debug_bounds(id).unwrap();
    let button = cx.debug_bounds("side-chain").unwrap();
    assert_eq!(button.right(), start.right() - px(59.));
    assert_eq!(button.top(), start.top() + px(5.));
    assert_eq!(button.size.height, px(24.));
    assert!(button.left() > start.right() - px(259.));
    drag(cx, "side-chain", point(px(-18.), px(3.)));
    for _ in 0..2 {
        cx.update(|w, cx| w.simulate_next_frame(cx));
        cx.run_until_parked();
    }
    assert_eq!(cx.debug_bounds(id), Some(start));
    assert!(cx.debug_bounds("menu-side-chain-list").is_some());
    assert_eq!(
        cx.read(|cx| whole.shell.read(cx).open_popup),
        Some(Popup::SideChain(whole.slot)),
    );
    whole.close(cx);
}

/// Its clock takes what is held to the session, from where the others hear of it.
#[gpui::test]
fn the_window_of_a_song_tells_what_is_held_in_it(cx: &mut TestAppContext) {
    let (whole, cx) = Whole::open(cx, Face::Fx(Effect::Reverb), &reverb::REVERB, None);
    let knob = cx.debug_bounds("knob-2").unwrap().center();
    cx.simulate_mouse_down(knob, MouseButton::Left, Modifiers::none());
    for _ in 0..3 {
        cx.update(|w, cx| whole.shell.update(cx, |shell, cx| shell.tick(w, cx)));
    }
    let me = cx.read(|cx| whole.document.read(cx).session().people()[0].clone());
    let hand = moss_project_session::Hand {
        device: whole.slot,
        numbers: [Some(2), None],
    };
    assert_eq!((me.is_me, me.hand), (true, Some(hand)));
    cx.simulate_mouse_up(knob, MouseButton::Left, Modifiers::none());
    whole.close(cx);
}

#[gpui::test]
fn tab_is_the_pedal_while_musical_typing_is_open(cx: &mut TestAppContext) {
    let (whole, cx) = Whole::open(cx, Face::Fx(Effect::Reverb), &reverb::REVERB, None);
    let params = cx.read(|cx| {
        let panels = whole.shell.read(cx).effects.panels.read(cx);
        let panel = panels.get(whole.slot.raw()).unwrap().panel.read(cx);
        panel.parameters.clone()
    });
    let mut has_keys = |is_typing: bool| {
        cx.update(|w, cx| {
            let toggle = |shell: &mut _, cx: &mut Context<_>| {
                crate::project_window::ProjectWindow::toggle_typing(shell, w, cx);
            };
            whole.shell.update(cx, toggle);
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("tab");
        assert_eq!(cx.update(|w, cx| params.read(cx).has_focus(w)), !is_typing);
    };
    has_keys(true);
    has_keys(false);
    whole.close(cx);
}

#[gpui::test]
fn the_decay_knob_stays_at_its_setting_while_the_picture_hears_the_curve(cx: &mut TestAppContext) {
    let mut rig = Rig::untitled("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Vocals", None))
        .unwrap();
    let slot = rig.insert_effect(track, Effect::Reverb, None).unwrap();
    let raw = slot.raw();
    let knob = Automated::Knob(slot, 2);
    rig.turn_knobs(slot, &[(2, Some(1.5))]).unwrap();
    rig.edit(|e| e.add_points(knob, &[(0, 0.75)])).unwrap();
    let setting = rig.setting(slot, 2).unwrap();
    let heard = rig.knob(slot, 2).unwrap();
    assert_ne!(setting, heard);

    let (view, cx) = setup(cx, &[raw]);
    view.update(cx, |p, cx| {
        p.set_values(raw, &BTreeMap::from([(2, setting)]), cx);
        let readings = BTreeMap::from([(2, heard)]);
        p.hear(
            raw,
            &News {
                heard: &readings,
                ..news(0.)
            },
            cx,
        );
    });
    cx.read(|cx| {
        let panel = view.read(cx).get(raw).unwrap().panel.read(cx);
        let (_, live) = panel.family.as_ref().unwrap();
        let shown = live.read(cx).shown();
        assert_eq!(panel.value(2, cx), 1.5);
        assert_eq!(shown.values[&2], 1.5);
        assert_eq!(shown.heard[&2], heard);
    });
    rig.close();
}

#[gpui::test]
fn a_picture_knows_the_settings_of_the_press_until_the_hand_lets_go(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, &[7]);
    let live = cx.read(|cx| {
        let panel = view.read(cx).get(7).unwrap().panel.read(cx);
        panel.family.as_ref().unwrap().1.clone()
    });
    let shown = |cx: &VisualTestContext| {
        cx.read(|cx| {
            let shown = live.read(cx).shown();
            (shown.values.clone(), shown.before.cloned())
        })
    };
    let (set, before) = shown(cx);
    assert_eq!(before, None);
    let at = center(cx, "decay");
    let none = Modifiers::none();
    cx.simulate_mouse_down(at, MouseButton::Left, none);
    for x in [20., 40.] {
        cx.simulate_mouse_move(at + point(px(x), px(0.)), MouseButton::Left, none);
        cx.run_until_parked();
        let (now, before) = shown(cx);
        assert_ne!(now, set);
        assert_eq!(before.as_ref(), Some(&set));
    }
    view.update(cx, |panels, cx| assert!(panels.escape(cx)));
    cx.run_until_parked();
    assert_eq!(shown(cx), (set, None));
}

#[gpui::test]
fn a_time_said_as_a_note_follows_the_tempo(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, &[7]);
    let notes = Effect::Reverb.parameter(17).unwrap().items().unwrap();
    let eighth = notes.iter().position(|note| *note == "1/8").unwrap() as f64;
    view.update(cx, |panels, cx| {
        panels.set_values(7, &BTreeMap::from([(16, 1.), (17, eighth)]), cx);
    });
    let params = cx.read(|cx| {
        view.read(cx)
            .get(7)
            .unwrap()
            .panel
            .read(cx)
            .parameters
            .clone()
    });
    for (bpm, says) in [(120., "250 ms"), (100., "300 ms")] {
        let song = Song {
            bpm,
            ..Song::default()
        };
        let news = News { song, ..news(0.) };
        view.update(cx, |panels, cx| panels.hear(7, &news, cx));
        let said = cx.read(|cx| params.read(cx).note(17).unwrap().also.clone());
        assert_eq!(said.as_deref(), Some(says));
    }
}

#[gpui::test]
fn a_family_reopens_where_it_was_and_escape_steps_back_one_place(cx: &mut TestAppContext) {
    let face = Face::Instrument(Instrument::Drums);
    let (view, cx) = stand::open_window(cx, face, &drums::DRUMS);
    view.update(cx, |panels, cx| {
        let panel = panels.get(7).unwrap().panel.clone();
        let data = panel.read(cx).data.clone();
        let open = Open {
            page: 1,
            part: Some(2),
            chosen: Some(3),
        };
        panel.update(cx, |p, cx| p.show(open, cx));
        panels.close(7, cx);
        panels.open_as(data, Some(&drums::DRUMS), cx);

        let panel = panels.get(7).unwrap().panel.clone();
        assert_eq!(panel.read(cx).open, open);
        assert!(panels.escape(cx));
        assert_eq!(panel.read(cx).open.part, None);
        assert_eq!(panel.read(cx).open.page, 1);
        assert!(panels.escape(cx));
        assert_eq!(panel.read(cx).open.page, 0);
        assert_eq!(panel.read(cx).open.chosen, Some(3));
        assert!(panels.escape(cx));
        assert!(!panels.is_open(7));
    });
}

#[gpui::test]
fn return_presses_the_button_that_tab_has_reached(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, &[7]);
    let mut events = cx.events(&view);
    let panel = cx.read(|cx| view.read(cx).get(7).unwrap().panel.clone());
    let params = cx.read(|cx| panel.read(cx).parameters.clone());
    let mut press = |cx: &mut VisualTestContext| {
        tab_until(
            cx,
            |cx| {
                cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
                cx.run_until_parked();
            },
            |cx| name_in_focus(cx) == "Bypass",
        );
        let enter = key("enter");
        assert!(!page_key(cx, &view, &enter));
        cx.simulate_keystrokes("enter");
        events.try_recv().unwrap()
    };
    let bypass = |bypassed| PanelEvent::Bypass { slot: 7, bypassed };
    assert_eq!(press(cx), bypass(true));
    // In the list the same key chooses, but not while a button has the keys.
    cx.update(|w, cx| panel.update(cx, |p, cx| p.search(w, cx)));
    cx.run_until_parked();
    assert_eq!(press(cx), bypass(false));
    cx.read(|cx| assert!(panel.read(cx).is_browsing()));
}

#[gpui::test]
fn a_press_in_another_window_takes_the_keys_from_the_first(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, &[7, 8]);
    let mut events = cx.events(&view);
    let [behind, front] = [7, 8].map(|slot| {
        cx.read(|cx| {
            let panel = view.read(cx).get(slot).unwrap().panel.read(cx);
            panel.parameters.clone()
        })
    });
    cx.update(|w, cx| assert!(Parameters::tab(&[&front], false, w, cx)));
    let corner = |cx: &mut VisualTestContext| cx.debug_bounds("effect-7").unwrap().origin;
    let title = corner(cx) + point(px(400.), px(12.));
    let (left, none) = (MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_down(title, left, none);
    cx.simulate_mouse_move(title - point(px(100.), px(0.)), left, none);
    cx.simulate_mouse_up(title - point(px(100.), px(0.)), left, none);
    let edge = corner(cx) + point(px(815.), px(300.));
    cx.simulate_click(edge, none);
    cx.simulate_keystrokes("enter");
    assert!(events.try_recv().is_err());
    assert!(page_key(cx, &view, &key("tab")));
    cx.update(|w, cx| assert!(behind.read(cx).has_focus(w) && !front.read(cx).has_focus(w)));
}

#[gpui::test]
fn a_press_in_another_window_ends_the_typing_in_the_first(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, &[7, 8]);
    let panel = |cx: &mut VisualTestContext, slot| {
        cx.read(|cx| view.read(cx).get(slot).unwrap().panel.clone())
    };
    let tab = |cx: &mut VisualTestContext, of: &Entity<Panel>| {
        let params = cx.read(|cx| of.read(cx).parameters.clone());
        cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
        cx.run_until_parked();
        cx.update(|w, cx| params.read(cx).focused(w))
    };
    let press = |cx: &mut VisualTestContext, id, at: Pos| {
        let corner = cx.debug_bounds(id).unwrap().origin;
        cx.simulate_click(corner + at, Modifiers::none());
        assert!(cx.update(|w, cx| w.focused(cx).is_none()));
    };
    let [behind, front] = [7, 8].map(|slot| panel(cx, slot));
    let (left, none) = (MouseButton::Left, Modifiers::none());
    let title = cx.debug_bounds("effect-8").unwrap().origin + point(px(400.), px(12.));
    cx.simulate_mouse_down(title, left, none);
    cx.simulate_mouse_move(title - point(px(100.), px(0.)), left, none);
    cx.simulate_mouse_up(title - point(px(100.), px(0.)), left, none);

    tab_until(
        cx,
        |cx| {
            tab(cx, &front);
        },
        |cx| cx.update(|w, cx| front.read(cx).parameters.read(cx).focused(w)) == Some(2),
    );
    assert!(page_key(cx, &view, &key("enter")));
    cx.run_until_parked();
    let params = cx.read(|cx| front.read(cx).parameters.clone());
    cx.read(|cx| assert!(params.read(cx).editor(2).is_some()));
    press(cx, "effect-7", point(px(815.), px(300.)));

    cx.update(|w, cx| behind.update(cx, |p, cx| p.search(w, cx)));
    cx.run_until_parked();
    tab(cx, &behind);
    press(cx, "effect-8", point(px(5.), px(300.)));
}

#[gpui::test]
fn dry_says_why_it_is_quiet_on_a_bus_that_only_gets_sends(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, &[7]);
    let panel = cx.read(|cx| view.read(cx).get(7).unwrap().panel.clone());
    let mut quiet = |fitted: Vec<(u16, Option<f64>)>| {
        let mut data = cx.read(|cx| panel.read(cx).data.clone());
        data.values.insert(10, 0.);
        data.fitted = fitted;
        view.update(cx, |panels, cx| panels.set_data(vec![data], cx));
        cx.read(|cx| {
            let params = panel.read(cx).parameters.read(cx);
            params.note(10).and_then(|note| note.quiet)
        })
    };
    assert_eq!(quiet(Vec::new()), None);
    let on_a_bus = vec![(10, Some(0.)), (11, Some(100.))];
    assert_eq!(
        quiet(on_a_bus.clone()),
        Some(t!("Dry comes from the track"))
    );
    assert_eq!(quiet(Vec::new()), None);
    assert!(quiet(on_a_bus).is_some());
    // The knob stands at 0, but a curve brings the sound in.
    let heard = BTreeMap::from([(10, 50.)]);
    let news = News {
        heard: &heard,
        ..news(0.)
    };
    view.update(cx, |panels, cx| panels.hear(7, &news, cx));
    cx.read(|cx| {
        let params = panel.read(cx).parameters.read(cx);
        assert!(params.note(10).is_none());
    });
}

#[gpui::test]
fn midi_effects_turn_in_whole_numbers(cx: &mut TestAppContext) {
    let device = Face::Midi(MidiEffect::Velocity);
    let (view, cx) = stand::open_window(cx, device, &velocity::VELOCITY);
    view.update(cx, |panels, cx| {
        panels.set_values(7, &BTreeMap::from([(4323, 40.)]), cx)
    });
    let params = cx.read(|cx| {
        view.read(cx)
            .get(7)
            .unwrap()
            .panel
            .read(cx)
            .parameters
            .clone()
    });
    tab_until(
        cx,
        |cx| {
            cx.update(|w, cx| assert!(Parameters::tab(&[&params], false, w, cx)));
            cx.run_until_parked();
        },
        |cx| cx.update(|w, cx| params.read(cx).focused(w)) == Some(4323),
    );
    assert!(page_key(cx, &view, &key("up")));
    cx.read(|cx| assert_eq!(params.read(cx).value(4323), 41.));
}

/// The older windows of these devices have another size.
#[gpui::test]
fn a_file_is_over_a_window_only_where_one_sees_it(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| Panels::default());
    cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + 480.)));
    for (device, family) in [
        (Face::Fx(Effect::Reverb), &reverb::REVERB),
        (Face::Fx(Effect::Gain), &dynamics::gain::GAIN),
    ] {
        view.update(cx, |panels, cx| {
            panels.close(7, cx);
            let data = stand::data(device, 7, Sound::default());
            panels.open_as(data, Some(family), cx);
        });
        cx.update(|w, cx| w.draw(cx).clear(cx));
        let frame = cx.debug_bounds("effect-7").unwrap();
        cx.read(|cx| {
            let covers = |x, y| view.read(cx).covers(point(x, y));
            let (middle, inside) = (frame.center(), px(2.));
            assert!(covers(frame.right() - inside, middle.y));
            assert!(covers(middle.x, frame.bottom() - inside));
            assert!(!covers(frame.right() + inside, middle.y));
            assert!(!covers(middle.x, frame.bottom() + inside));
        });
    }
}

#[gpui::test]
fn a_window_without_room_keeps_its_title_and_scrolls(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx, &[7]);
    cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + 300.)));
    let frame = cx.debug_bounds("effect-7").unwrap();
    assert_eq!(frame.top(), px(BELOW_TITLE_ROW));
    assert_eq!(frame.size, size(px(820.), px(300.)));
    cx.read(|cx| {
        let panel = view.read(cx).get(7).unwrap().panel.read(cx);
        assert_eq!(panel.reveal.scroll.max_offset().y, px(180.));
    });
}

#[gpui::test]
fn tab_goes_through_the_title_and_the_preset_as_one_reads_them(cx: &mut TestAppContext) {
    let device = Face::Fx(Effect::Compressor);
    let (view, cx) = stand::open_window(cx, device, &dynamics::compressor::COMPRESSOR);
    let params = cx.read(|cx| {
        let panel = view.read(cx).get(7).unwrap().panel.read(cx);
        panel.parameters.clone()
    });
    let mut tab = |back| {
        cx.update(|w, cx| assert!(Parameters::tab(&[&params], back, w, cx)));
        cx.run_until_parked();
        let name = name_in_focus(cx);
        (name, cx.update(|w, cx| params.read(cx).focused(w)))
    };
    let names = ["Bypass", "Side Chain", "Close"];
    for wanted in names {
        assert_eq!(tab(false).0, wanted);
    }
    let preset = tab(false);
    for wanted in ["Previous Preset", "Next Preset"] {
        assert_eq!(tab(false).0, wanted);
    }
    assert_eq!(tab(false).0, "Max", "then the first control of the stage");
    for wanted in ["Next Preset", "Previous Preset"] {
        assert_eq!(tab(true).0, wanted);
    }
    assert_eq!(tab(true), preset);
    for wanted in names.into_iter().rev() {
        assert_eq!(tab(true).0, wanted);
    }
}

#[gpui::test]
fn the_keys_turn_a_level_that_is_only_in_the_title(cx: &mut TestAppContext) {
    static WITH_A_NOTE: Family = Family {
        notes: |_| {
            let note = Note {
                says: Some("as loud as before".into()),
                ..Note::default()
            };
            BTreeMap::from([(2187, note)])
        },
        ..drums::DRUMS
    };
    let (view, cx) = cx.add_window_view(|_, cx| {
        let device = Face::Instrument(Instrument::Drums);
        let sound = Sound {
            device: Some(device),
            ..Sound::default()
        };
        let mut panels = Panels::default();
        let data = stand::data(device, 7, sound);
        panels.open_as(data, Some(&WITH_A_NOTE), cx);
        panels
    });
    cx.simulate_resize(size(px(1100.), px(900.)));
    let params = cx.read(|cx| {
        let panel = view.read(cx).get(7).unwrap().panel.read(cx);
        panel.parameters.clone()
    });
    let mut events = cx.events(&view);
    cx.update(|w, cx| {
        assert!(Parameters::tab(&[&params], false, w, cx));
        assert!(Parameters::tab(&[&params], false, w, cx));
    });
    cx.run_until_parked();
    assert_eq!(name_in_focus(cx), "Kit Level");
    let before = cx.read(|cx| params.read(cx).value(2187));
    assert!(page_key(cx, &view, &key("down")));
    let PanelEvent::Turn {
        knobs, finished, ..
    } = events.try_recv().unwrap()
    else {
        panic!("another event")
    };
    assert!(finished && knobs[0].0 == 2187 && knobs[0].1 < before);
    assert_eq!(knobs.len(), 1);

    // What the window says for the number, also here.
    cx.simulate_accessibility_activation();
    let said = cx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
        w.debug_a11y_tree_json().unwrap()
    });
    assert!(said.contains("as loud as before"));

    double(cx, "knob-2187");
    cx.run_until_parked();
    assert!(cx.debug_bounds("field-2187").is_some());
}

struct Host {
    panels: Entity<Panels>,
    focus: gpui::FocusHandle,
    tabs: usize,
    spaces: usize,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .track_focus(&self.focus)
            .child(self.panels.clone())
            .capture_key_down(cx.listener(|host, event: &KeyDownEvent, w, cx| {
                let typing = w
                    .context_stack()
                    .into_iter()
                    .any(|it| it.contains("TextField"));
                let handled = host
                    .panels
                    .update(cx, |panels, cx| panels.page_key(event, typing, w, cx));
                if handled {
                    if event.keystroke.key == "tab" {
                        host.tabs += 1;
                    }
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|host, event: &KeyDownEvent, _, _| {
                if event.keystroke.key == "space" {
                    host.spaces += 1;
                }
            }))
    }
}

#[gpui::test]
fn a_family_tabs_from_the_search_and_space_still_reaches_the_window(cx: &mut TestAppContext) {
    let (host, cx) = cx.add_window_view(|w, cx| {
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        let panels = cx.new(|cx| {
            let mut panels = Panels::default();
            let device = Face::Fx(Effect::Reverb);
            let sound = Sound {
                device: Some(device),
                ..Sound::default()
            };
            panels.open_as(stand::data(device, 7, sound), Some(&reverb::REVERB), cx);
            panels
        });
        Host {
            panels,
            focus,
            tabs: 0,
            spaces: 0,
        }
    });
    cx.simulate_resize(size(px(1120.), px(BELOW_TITLE_ROW + 480.)));
    let panels = cx.read(|cx| host.read(cx).panels.clone());
    let panel = cx.read(|cx| panels.read(cx).get(7).unwrap().panel.clone());
    let params = cx.read(|cx| panel.read(cx).parameters.clone());
    let in_panel = |w: &mut Window, cx: &mut App| {
        assert!(params.read(cx).has_focus(w));
        w.focused(cx).unwrap()
    };

    cx.simulate_keystrokes("tab");
    let first = cx.update(in_panel);
    cx.simulate_keystrokes("tab shift-tab space");
    assert_eq!(cx.update(in_panel), first);
    cx.read(|cx| assert_eq!((host.read(cx).tabs, host.read(cx).spaces), (3, 1)));

    cx.update(|w, cx| params.update(cx, |p, cx| p.type_value(2, w, cx)));
    cx.simulate_keystrokes("tab");
    cx.read(|cx| assert_eq!(host.read(cx).tabs, 3));
    cx.update(|_, cx| assert!(params.update(cx, Parameters::escape)));

    cx.update(|w, cx| panel.update(cx, |p, cx| p.search(w, cx)));
    cx.run_until_parked();
    cx.update(|w, cx| {
        let p = panel.read(cx);
        assert!(p.is_browsing());
        assert!(p.browser.has_focus(w, cx));
    });
    cx.simulate_keystrokes("tab space");
    cx.update(in_panel);
    cx.read(|cx| assert_eq!((host.read(cx).tabs, host.read(cx).spaces), (4, 2)));

    // The keys of the list are not for a control that has the focus ring.
    tab_until(
        cx,
        |cx| cx.simulate_keystrokes("tab"),
        |cx| cx.update(|w, cx| params.read(cx).focused(w)) == Some(20),
    );
    let usual = cx.read(|cx| params.read(cx).value(20));
    for (key, value) in [("enter", 1. - usual), ("left", 0.), ("right", 1.)] {
        cx.simulate_keystrokes(key);
        cx.read(|cx| {
            assert_eq!(params.read(cx).value(20), value, "{key}");
            assert!(panel.read(cx).is_browsing());
        });
    }
    // Nor are they for a list.
    tab_until(
        cx,
        |cx| cx.simulate_keystrokes("tab"),
        |cx| cx.update(|w, cx| params.read(cx).focused(w)) == Some(0),
    );
    let space = cx.read(|cx| params.read(cx).value(0));
    cx.simulate_keystrokes("right enter");
    cx.read(|cx| {
        assert_eq!(params.read(cx).value(0), space + 1.);
        assert!(params.read(cx).has_menu() && panel.read(cx).is_browsing());
    });
}
