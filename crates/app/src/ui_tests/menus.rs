//! An open menu takes the keys. No command reaches the song behind it.

use std::cell::RefCell;
use std::sync::Arc;

use moss_effects::EqBand;
use moss_project_model::{
    FileHash, FlexMode, MidiEffect, OverlappingAudio, OverlappingMidi, SlotId, TimeSignature,
    UndoScope, Zone,
};
use moss_project_session::instrument_presets::load;
use moss_project_session::{Effect, FactoryDevice, FileState, Instrument, built_in_parameters};

use super::*;
use crate::commands::{
    Command, CreateTrackStack, DeleteTrack, EditAlternatives, ExportAllTracks, Forward,
    GoToPosition, ImportMidi, NewAlternative, NewTracks, RenameRegions, RenameTrack, Save, SaveAs,
    SaveAsTemplate, SetOverlappingAudio, SetOverlappingMidi, Share, ToggleCallMicrophone,
    ToggleCatch, ToggleCycle, ToggleMixer, ZoomVerticalOut,
};
use crate::effect_panel::{Face, shows_settings};
use crate::mixer::examples;
use crate::project_window::inspector::RegionEvent;
#[cfg(not(target_os = "macos"))]
use crate::timeline::global_tracks::Selected;

/// Each does something in at least one of the views behind a menu.
const COMMANDS: [&str; 12] = [
    "space",
    "backspace",
    "delete",
    "cmd-delete",
    "cmd-x",
    "cmd-r",
    "cmd-z",
    "alt-up",
    "q",
    "m",
    "left",
    "p",
];

impl Rig<'_> {
    /// Everything that a key could change behind a menu.
    fn song(&mut self) -> (Project, Vec<ClipId>, bool, f64) {
        let project = self.project(Project::clone);
        (project, self.selected(), self.is_playing(), self.playhead())
    }

    fn open_delay(&mut self) -> moss_project_model::SlotId {
        let slot = self.document.update(self.cx, |w, cx| {
            w.with_session(cx, |s| {
                let track = TrackId::from_raw(2);
                s.insert_effect(track, Effect::Delay, None).unwrap()
            })
        });
        self.shell.update(self.cx, |s, cx| {
            let document = s.document.clone();
            document.update(cx, |w, cx| s.effects.open(w.session(), slot, cx));
        });
        self.frames();
        slot
    }

    fn open_midi_effect(&mut self, track: TrackId, effect: MidiEffect) -> SlotId {
        let slot = self.document.update(self.cx, |w, cx| {
            w.with_session(cx, |s| s.insert_midi_effect(track, effect, None).unwrap())
        });
        self.shell
            .update(self.cx, |shell, cx| shell.open_plugin(slot, cx));
        self.frames();
        slot
    }

    pub(super) fn press_all(&mut self, keys: &[&'static str]) {
        for key in keys {
            self.press(key, false);
            self.cx.run_until_parked();
        }
    }

    /// `line` is in the menu that `open` opens.
    fn keeps_keys(&mut self, line: &'static str, open: impl Fn(&mut Self)) {
        open(self);
        self.frames();
        assert!(self.is_shown(line), "{line} is not open");
        let song = self.song();
        for key in COMMANDS {
            self.press(key, false);
            self.cx.run_until_parked();
            assert!(self.song() == song, "{key} went through the menu of {line}");
            assert!(self.is_shown(line), "{key} has closed the menu of {line}");
        }
        self.press("escape", true);
        self.cx.run_until_parked();
        assert!(self.is_shown(line), "held escape has closed {line}");
        self.press("escape", false);
        self.cx.run_until_parked();
        assert!(!self.is_shown(line), "{line} is still open");
        assert!(self.song() == song, "escape went through {line}");
        // The commands work again.
        self.press("space", false);
        assert!(self.is_playing(), "no command after {line}");
        self.press("space", false);
        assert!(!self.is_playing());
        self.document
            .update(self.cx, |w, _| w.session_mut().seek(song.3 as Ticks));
    }
}

#[gpui::test]
fn undo_and_redo_give_up_a_device_pull_before_changing_the_song(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let (track, _) = r.clip(MIDI);
    let slot = r.open_midi_effect(track, MidiEffect::Chord);
    let track_name = |r: &mut Rig| r.project(|p| p.track(track).unwrap().name.clone());
    let original = track_name(&mut r);
    let tilt = |r: &Rig| {
        r.cx.read(|cx| r.document.read(cx).session().setting(slot, 4258))
    };
    let press = |r: &mut Rig, key| {
        r.press(key, false);
        r.tick();
        r.frames();
    };
    r.edit(|e| e.rename_track(track, "Lead").unwrap());
    r.edit(|e| e.rename_track(track, "Solo").unwrap());
    press(&mut r, "cmd-z");
    assert_eq!(track_name(&mut r), "Lead");

    for (control, key, name) in [
        ("knob-4258", "cmd-z", "Lead"),
        ("tilt", "cmd-z", "Lead"),
        ("tilt", "cmd-shift-z", "Solo"),
    ] {
        let before = tilt(&r);
        let from = r.center(control);
        let to = from - point(px(0.), px(20.));
        r.drag_moves(from, to, Modifiers::none());
        r.tick();
        r.frames();
        assert_ne!(tilt(&r), before, "{control}");
        press(&mut r, key);
        assert_eq!(tilt(&r), before, "{control}");
        r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        r.tick();
        r.frames();
        assert_eq!(tilt(&r), before, "{control}");
        assert_eq!(track_name(&mut r), name);
    }

    press(&mut r, "cmd-z");
    assert_eq!(track_name(&mut r), "Lead");
    press(&mut r, "cmd-z");
    assert_eq!(track_name(&mut r), original);
}

/// Pulls each grip and presses Undo before the hand lets go. The song is then as before the pull,
/// with the edit that came before it.
fn undo_gives_up_each_grip(
    device: Face,
    knobs: &[(u16, f64)],
    grips: &[(&'static str, (f32, f32))],
    cx: &mut TestAppContext,
) {
    let mut r = Rig::new(cx);
    let (track, _) = r.clip(MIDI);
    let slot = r.document.update(r.cx, |w, cx| {
        w.with_session(cx, |s| match device {
            Face::Fx(effect) => s.insert_effect(track, effect, None).unwrap(),
            Face::Midi(effect) => s.insert_midi_effect(track, effect, None).unwrap(),
            Face::Instrument(_) => unreachable!("no test pulls one here"),
        })
    });
    r.edit(|e| {
        let knobs: Vec<_> = knobs.iter().map(|&(id, v)| (id, Some(v))).collect();
        e.turn_knobs(slot, &knobs).unwrap();
        e.rename_track(track, "Lead").unwrap();
    });
    r.shell
        .update(r.cx, |shell, cx| shell.open_plugin(slot, cx));
    r.frames();
    let settings = |r: &Rig| {
        let knobs = device.parameters().iter();
        r.cx.read(|cx| {
            let session = r.document.read(cx).session();
            let values = knobs.map(|knob| (knob.id, session.setting(slot, knob.id)));
            values.collect::<Vec<_>>()
        })
    };
    let before = settings(&r);
    let before_pulls =
        r.cx.read(|cx| r.document.read(cx).session().history().len());
    for &(grip, (across, down)) in grips {
        let from = r.center(grip);
        let to = from + point(px(across), px(down));
        r.drag_moves(from, to, Modifiers::none());
        r.tick();
        r.frames();
        assert_ne!(settings(&r), before, "{grip} turns nothing");
        r.press("cmd-z", false);
        r.tick();
        r.frames();
        assert_eq!(settings(&r), before, "{grip} after Undo");
        r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        r.tick();
        r.frames();
        assert_eq!(settings(&r), before, "{grip} after the hand let go");
        let name = r.project(|p| p.track(track).unwrap().name.clone());
        assert_eq!(name, "Lead", "{grip}");
        // Redo has nothing, either.
        let steps =
            r.cx.read(|cx| r.document.read(cx).session().history().len());
        assert_eq!(steps, before_pulls, "{grip}");
    }
}

#[gpui::test]
fn undo_gives_up_a_pull_in_the_picture_of_the_eq(cx: &mut TestAppContext) {
    // The window shows band 5 first. Band 7 is off, and its pull turns it on.
    let (fifth, seventh) = (EqBand::of(5), EqBand::of(7));
    let knobs = [
        (fifth.on, 1.),
        (fifth.gain, 3.),
        (fifth.range, -6.),
        (seventh.on, 0.),
    ];
    let grips = [
        ("point-5", (30., -20.)),
        ("q-right", (-10., 0.)),
        ("range", (0., 12.)),
        ("threshold-mark", (20., 0.)),
        ("point-7", (-20., -20.)),
    ];
    undo_gives_up_each_grip(Face::Fx(Effect::Eq), &knobs, &grips, cx);
}

#[gpui::test]
fn undo_gives_up_a_pull_in_the_picture_of_the_limiter(cx: &mut TestAppContext) {
    let grips = [("limiter-0", (0., -20.)), ("limiter-1", (0., 20.))];
    undo_gives_up_each_grip(Face::Fx(Effect::Limiter), &[(0, 4.), (1, -6.)], &grips, cx);
}

#[gpui::test]
fn undo_gives_up_a_pull_in_the_picture_of_the_gate(cx: &mut TestAppContext) {
    // The line that closes lies below the one that opens.
    let knobs = [(1, 12.), (5, 30.), (2, 5.), (3, 100.), (4, 100.)];
    let grips = [
        ("gate-0", (0., -10.)),
        ("gate-1", (0., 10.)),
        ("gate-5", (0., 10.)),
        ("gate-2", (10., 0.)),
        ("gate-3", (10., 0.)),
        ("gate-4", (10., 0.)),
    ];
    undo_gives_up_each_grip(Face::Fx(Effect::Gate), &knobs, &grips, cx);
}

#[gpui::test]
fn undo_gives_up_a_pull_in_the_picture_of_the_gain(cx: &mut TestAppContext) {
    let grips = [
        ("gain-balance", (15., 0.)),
        ("gain-width-left", (10., 0.)),
        ("gain-width-right", (-10., 0.)),
    ];
    undo_gives_up_each_grip(Face::Fx(Effect::Gain), &[], &grips, cx);
}

#[gpui::test]
fn undo_gives_up_a_pull_in_the_picture_of_the_transposer(cx: &mut TestAppContext) {
    let transposer = Face::Midi(MidiEffect::Transposer);
    undo_gives_up_each_grip(transposer, &[(3020, 7.)], &[("transpose", (-40., 0.))], cx);
}

#[gpui::test]
fn undo_gives_up_a_pull_in_the_picture_of_velocity(cx: &mut TestAppContext) {
    let grips = [
        ("maximum", (0., 30.)),
        ("minimum", (0., -30.)),
        ("curve", (0., -15.)),
        ("center", (20., 0.)),
        ("range-grip-4323", (20., 0.)),
        ("range-grip-4324", (-20., 0.)),
    ];
    let knobs = [(3032, 20.), (3033, 110.), (4321, 50.)];
    undo_gives_up_each_grip(Face::Midi(MidiEffect::Velocity), &knobs, &grips, cx);
}

#[gpui::test]
fn undo_gives_up_a_pull_in_the_picture_of_the_note_repeater(cx: &mut TestAppContext) {
    let knobs = [(3040, 6.), (3041, 4.), (3042, 0.), (3043, 2.), (4352, 70.)];
    let grips = [
        ("repeats", (-50., 0.)),
        ("interval", (30., 0.)),
        ("velocity-ratio", (0., -12.)),
        ("pitch", (0., -6.)),
        ("range-grip-4356", (20., 0.)),
        ("range-grip-4357", (-20., 0.)),
    ];
    undo_gives_up_each_grip(Face::Midi(MidiEffect::NoteRepeater), &knobs, &grips, cx);
}

#[gpui::test]
fn undo_gives_up_a_pull_in_the_picture_of_the_randomizer(cx: &mut TestAppContext) {
    let knobs = [(3051, 14.), (3052, 100.), (4385, 16.), (4386, 8.)];
    let grips = [
        ("human-timing", (10., 0.)),
        ("human-velocity", (0., -10.)),
        ("delay", (10., 0.)),
        ("random-velocity", (0., -10.)),
        ("range-grip-4388", (20., 0.)),
        ("range-grip-4389", (-20., 0.)),
    ];
    undo_gives_up_each_grip(Face::Midi(MidiEffect::Randomizer), &knobs, &grips, cx);
}

/// Gives the real song zones and supplies the panel with their waveform in memory.
fn undo_gives_up_a_sampler_pull(
    cx: &mut TestAppContext,
    grip: &'static str,
    page: Option<&'static str>,
    slicing: bool,
    option: bool,
) {
    let mut r = file_drag::project(cx);
    let slot = file_drag::open_panel(&mut r, Instrument::Sampler);
    let track = r.project(|p| p.slot(slot).unwrap().track);
    let original = r.project(|p| p.track(track).unwrap().name.clone());
    let file = FileHash([7; 32]);
    let mut zone = Zone::new(file, 56_000);
    zone.start = 8_000;
    zone.keys = (55, 65);
    zone.velocities = (24, 107);
    if !slicing {
        zone.sustain = Some((20_000, 44_000));
    }
    r.edit(|e| {
        e.add_zone(slot, zone).unwrap();
        if slicing {
            let second = Zone {
                start: zone.end,
                end: 104_000,
                root: 61,
                keys: (61, 61),
                ..zone
            };
            e.add_zone(slot, second).unwrap();
            e.turn_knobs(slot, &[(2040, Some(2.))]).unwrap();
        }
        e.rename_track(track, "Lead").unwrap();
    });
    let mut data = r.cx.read(|cx| {
        let session = r.document.read(cx).session();
        crate::presenters::effects::panel(session, slot).unwrap()
    });
    let samples: Arc<[f32]> = vec![0.125; 2 * 128_000].into();
    for view in &mut data.zones {
        view.samples = Some(samples.clone());
        view.state = FileState::Ready;
    }
    let panels = r.shell(|shell| shell.effects.panels.clone());
    panels.update(r.cx, |panels, cx| panels.open(data, cx));
    r.frames();
    if let Some(page) = page {
        r.click_and_draw(page);
    }
    if grip == "grip-60117" {
        let wave = r.cx.debug_bounds("wave").unwrap();
        r.click(point(
            wave.left() + wave.size.width * 0.65,
            wave.bottom() - px(40.),
        ));
        r.frames();
    }

    let mapping = page == Some("Page-1");
    let matrix = page == Some("Page-2");
    let zone_selector: &'static str = format!(
        "mapping-zone-{}",
        r.project(|p| p.zones(slot).next().unwrap().0.raw())
    )
    .leak();
    let grip = if grip == "zone" { zone_selector } else { grip };
    let from = r.center(grip);
    let picture = |r: &mut Rig| {
        let geometry = if mapping { zone_selector } else { grip };
        let bounds = r.cx.debug_bounds(geometry).unwrap();
        let other_end = option.then(|| r.cx.debug_bounds("grip-60106").unwrap());
        let route = matrix.then(|| {
            let tree = super::wave_synth::said(r);
            let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
            let label = t!(
                "{source} to {target}",
                source = t!("LFO 1"),
                target = t!("Pitch")
            );
            let nodes = tree["nodes"].as_object().unwrap();
            let node = nodes
                .values()
                .find(|node| node["aria"]["label"].as_str() == Some(label.as_str()));
            node.expect("the route in the matrix")["aria"]["value"].clone()
        });
        (bounds, other_end, route)
    };
    let before = picture(&mut r);
    let song = r.project(Project::clone);
    let history = |r: &Rig| {
        r.cx.read(|cx| r.document.read(cx).session().history().len())
    };
    let steps = history(&r);

    let to = from + point(px(28.), px(0.));
    let modifiers = if option {
        Modifiers::alt()
    } else {
        Modifiers::none()
    };
    r.cx.simulate_mouse_down(from, MouseButton::Left, modifiers);
    r.cx.simulate_mouse_move(to, MouseButton::Left, modifiers);
    r.frames();
    let pulled = picture(&mut r);
    assert_ne!(pulled, before, "{grip} moved nothing");
    if option {
        assert_ne!(pulled.0, before.0, "Start");
        assert_ne!(pulled.1, before.1, "End");
    }
    assert!(r.project(|p| *p == song));
    r.press("cmd-z", false);
    r.frames();
    assert_eq!(picture(&mut r), before);
    assert!(r.project(|p| *p == song));

    r.cx.simulate_mouse_up(to, MouseButton::Left, modifiers);
    r.frames();
    assert_eq!(picture(&mut r), before);
    assert!(r.project(|p| *p == song));
    assert_eq!(history(&r), steps);
    r.press("cmd-z", false);
    assert_eq!(
        r.project(|p| p.track(track).unwrap().name.clone()),
        original
    );
}

#[gpui::test]
fn undo_gives_up_a_sampler_start_grip(cx: &mut TestAppContext) {
    undo_gives_up_a_sampler_pull(cx, "grip-60105", None, false, false);
}

#[gpui::test]
fn undo_gives_up_a_sampler_loop_end(cx: &mut TestAppContext) {
    undo_gives_up_a_sampler_pull(cx, "grip-60108", None, false, false);
}

#[gpui::test]
fn undo_gives_up_a_sampler_slice_border(cx: &mut TestAppContext) {
    undo_gives_up_a_sampler_pull(cx, "grip-60117", None, true, false);
}

#[gpui::test]
fn undo_gives_up_a_shift_of_the_whole_slice_set(cx: &mut TestAppContext) {
    undo_gives_up_a_sampler_pull(cx, "grip-60105", None, true, true);
}

#[gpui::test]
fn undo_gives_up_the_body_of_a_sampler_zone(cx: &mut TestAppContext) {
    undo_gives_up_a_sampler_pull(cx, "zone", Some("Page-1"), false, false);
}

#[gpui::test]
fn undo_gives_up_the_side_of_a_sampler_zone(cx: &mut TestAppContext) {
    undo_gives_up_a_sampler_pull(cx, "mapping-grip-60120", Some("Page-1"), false, false);
}

#[gpui::test]
fn undo_gives_up_a_sampler_matrix_amount(cx: &mut TestAppContext) {
    undo_gives_up_a_sampler_pull(cx, "route-7000", Some("Page-2"), false, false);
}

#[gpui::test]
fn undo_gives_up_an_arpeggiator_stroke_and_keeps_the_older_edit(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let (track, _) = r.clip(MIDI);
    let slot = r.open_midi_effect(track, MidiEffect::Arpeggiator);
    let before = r.project(|p| p.slot(slot).unwrap().knobs.clone());
    let fields = |r: &Rig| {
        r.cx.read(|cx| r.document.read(cx).session().midi_fields(slot))
    };
    let old_fields = fields(&r);
    r.edit(|e| e.rename_track(track, "Lead").unwrap());
    r.frames();

    let lane = r.cx.debug_bounds("lane").unwrap();
    let from = lane.origin + point(px(24.), px(15.));
    let to = from + point(px(140.), px(10.));
    for has_older_edit in [true, false] {
        r.drag_moves(from, to, Modifiers::none());
        r.tick();
        r.frames();
        assert!(r.is_shown("step-in-hand"));
        assert_ne!(fields(&r), old_fields);
        r.press("cmd-z", false);
        r.tick();
        r.frames();
        assert!(!r.is_shown("step-in-hand"));
        assert_eq!(fields(&r), old_fields);

        r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        r.tick();
        assert_eq!(r.project(|p| p.slot(slot).unwrap().knobs.clone()), before);
        assert_eq!(r.project(|p| p.track(track).unwrap().name.clone()), "Lead");
        r.cx.read(|cx| {
            let editor = r.document.read(cx).session().editor();
            let expected = has_older_edit.then_some("Rename Track");
            assert_eq!(editor.undo_label(UndoScope::Edits), expected);
        });
        if has_older_edit {
            r.edit(|e| {
                while e.undo_label(UndoScope::Edits).is_some() {
                    e.skip_undo(UndoScope::Edits).unwrap();
                }
            });
            r.frames();
        }
    }
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn the_menu_key_opens_the_selected_region_or_the_selected_track(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    // Regions come first, and a click on a track selects its own.
    r.pick(0, Modifiers::default());
    r.press("backspace", false);
    let focus = r.cx.update(|window, cx| window.focused(cx));
    r.press("menu", false);
    r.frames();
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Track));
    r.press("escape", false);
    assert_eq!(r.cx.update(|window, cx| window.focused(cx)), focus);

    r.press("cmd-z", false);
    let at = r.at(BAR / 4, 0);
    r.click(at);
    assert_eq!(r.selected(), [MIDI]);
    r.press("shift-f10", false);
    r.frames();
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Region));
    assert_eq!(r.selected(), [MIDI]);
    r.press("down", false);
    assert_eq!(r.selected(), [MIDI]);
    r.press("escape", false);
    assert_eq!(r.shell(|s| s.open_popup), None);

    r.timeline.update(r.cx, |t, cx| {
        let marker = t.new_marker(None, cx).unwrap();
        t.select_global(Selected::Markers([marker].into()), cx);
    });
    r.press("menu", false);
    r.frames();
    assert_eq!(r.shell(|s| s.open_popup), None, "not that of the track");
}

/// Windows closes the window with one and opens its menu with the other.
#[cfg(windows)]
#[gpui::test]
fn windows_receives_its_system_keys_even_with_a_dialog_open(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.pick(0, Modifiers::default());
    for dialog in ["alt-cmd-n", "shift-cmd-d", "cmd-e", "cmd-b"] {
        r.press(dialog, false);
        r.frames();
        for key in ["alt-f4", "alt-space"] {
            let event = gpui::PlatformInput::KeyDown(KeyDownEvent {
                keystroke: Keystroke::parse(key).unwrap(),
                is_held: false,
                prefer_character_input: false,
            });
            let result = r.cx.update(|w, cx| w.dispatch_event(event, cx));
            assert!(result.propagate, "{key} in the dialog of {dialog}");
        }
        assert!(
            r.shell.update(r.cx, |s, cx| s.has_dialog(cx)),
            "no dialog of {dialog}"
        );
        r.press("escape", false);
        r.frames();
    }
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn an_offscreen_region_gets_its_menu_at_the_visible_edge(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let at = r.at(BAR / 4, 0);
    r.click(at);
    assert_eq!(r.selected(), [MIDI]);
    let end = r.project(|p| p.clip(MIDI).unwrap().end());
    r.timeline.update(r.cx, |t, cx| {
        let extent = t.extent(cx);
        t.viewport.fit_time((end + BAR)..(end + 2 * BAR), extent);
        cx.notify();
    });
    r.frames();
    assert!(r.timeline(|t| t.viewport.x_of(end as f64)) < 0.0);
    let edge = r.timeline(|t| t.areas.lanes.left());
    r.press("menu", false);
    r.frames();
    assert_eq!(r.selected(), [MIDI]);
    let (popup, at) = r.shell(|s| (s.open_popup, s.popup_at));
    assert_eq!(popup, Some(Popup::Region));
    assert_eq!(at.x, edge);
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn the_menu_key_in_the_piano_roll_opens_the_notes_menu(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let at = r.at(BAR / 4, 0);
    r.double_click(at);
    r.tick();
    r.press("menu", false);
    r.frames();
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Notes));
    let middle = r.shell(|s| s.popup_at);
    r.press("escape", false);
    r.press("cmd-a", false);
    r.press("shift-f10", false);
    r.frames();
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Notes));
    assert_ne!(r.shell(|s| s.popup_at), middle);
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn the_menu_key_in_the_active_controller_lane_opens_its_menu(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let at = r.at(BAR / 4, 0);
    r.double_click(at);
    r.tick();
    r.click_widget("roll-strip");
    r.frames();
    r.click_widget("roll-show-sustain");
    r.frames();
    let at = r.center("roll-strip") + point(px(300.0), px(10.0));
    r.click(at);
    r.press("menu", false);
    r.frames();
    assert!(r.is_shown("roll-delete-all"));
    assert_eq!(r.shell(|s| s.open_popup), None);
    r.press("escape", false);
    r.frames();
    assert!(!r.is_shown("roll-delete-all"));
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn the_menu_key_in_the_audio_editor_opens_its_region_menu(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let (track, start) = r.clip(DRUMS);
    let row =
        r.cx.read(|cx| {
            r.document
                .read(cx)
                .session()
                .visible_tracks(false)
                .iter()
                .position(|t| t.id == track)
        })
        .unwrap();
    let at = r.at(start + BAR / 4, row);
    r.double_click(at);
    r.tick();
    r.press("menu", false);
    r.frames();
    assert_eq!(
        r.shell(|s| s.open_popup),
        Some(Popup::Audio {
            marker: None,
            hit: None
        }),
    );
    assert_eq!(r.selected(), [DRUMS]);
}

#[gpui::test]
fn the_division_tooltip_waits_until_its_menu_is_closed(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let button = r.center("menu-division");
    let tip = "The length of a division";
    r.cx.simulate_mouse_move(button, None, Modifiers::default());
    r.frames();
    assert!(!r.is_shown(tip));

    r.shell.update(r.cx, |shell, cx| {
        shell.open_popup = Some(Popup::Division(TimeSignature::default()));
        cx.notify();
    });
    r.frames();
    assert!(r.is_shown("menu-division-list"));
    r.cx.executor().advance_clock(Duration::from_secs(1));
    r.frames();
    assert!(!r.is_shown(tip));

    r.press("escape", false);
    r.frames();
    let away = r.at(BAR / 4, 0);
    r.cx.simulate_mouse_move(away, None, Modifiers::default());
    r.cx.simulate_mouse_move(button, None, Modifiers::default());
    r.cx.executor().advance_clock(Duration::from_secs(1));
    r.frames();
    assert!(!r.is_shown("menu-division-list"));
    assert!(r.is_shown(tip));
}

#[gpui::test]
fn a_preset_menu_shows_no_tooltip_over_its_rows(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let (track, _) = r.clip(MIDI);
    r.open_midi_effect(track, MidiEffect::NoteRepeater);
    let good_for = Face::Midi(MidiEffect::NoteRepeater).presets()[0].good_for();
    assert!(!good_for.is_empty());
    r.click_and_draw("instrument-presets");
    let row = r.center("preset-0");
    r.cx.simulate_mouse_move(row, None, Modifiers::default());
    r.cx.executor().advance_clock(Duration::from_secs(1));
    r.frames();
    assert!(r.is_shown("preset-list"));
    assert!(!r.is_shown(good_for));
}

#[gpui::test]
fn the_controller_menu_hides_the_tooltip_of_its_button(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let region = r.at(BAR / 4, 0);
    r.double_click(region);
    r.tick();
    let button = r.center("roll-strip");
    let tip = "Choose velocity or a controller";
    // It is on its way when the menu opens.
    r.cx.simulate_mouse_move(button, None, Modifiers::default());
    r.click_and_draw("roll-strip");
    r.cx.executor().advance_clock(Duration::from_secs(1));
    r.frames();
    assert!(r.is_shown("roll-show-velocity"));
    assert!(!r.is_shown(tip));

    r.press("escape", false);
    r.frames();
    r.cx.simulate_mouse_move(region, None, Modifiers::default());
    r.cx.simulate_mouse_move(button, None, Modifiers::default());
    r.cx.executor().advance_clock(Duration::from_secs(1));
    r.frames();
    assert!(!r.is_shown("roll-show-velocity"));
    assert!(r.is_shown(tip));
}

#[gpui::test]
fn the_closed_project_has_no_menu(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let region = r.at(BAR / 4, 0);
    r.double_click(region);
    r.tick();
    assert!(r.is_shown("roll-strip"));
    assert_eq!(r.selected(), [MIDI]);

    r.document.update(r.cx, |w, _| w.close().unwrap());
    assert!(!r.cx.read(|cx| r.shell.read(cx).shows_menu(cx)));
}

#[gpui::test]
fn opening_a_menu_hides_the_list_of_background_jobs(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.look_for_sounds();
    pretend(&mut r, &[], Some(JobKind::Rendering), false);
    let ring = r.center("busy");
    r.cx.simulate_mouse_move(ring, None, Modifiers::default());
    r.cx.executor().advance_clock(Duration::from_secs(1));
    r.frames();
    assert!(r.is_shown("busy-list"));

    let shell = r.shell.clone();
    shell.update_in(r.cx, |shell, window, cx| {
        let menu = crate::menus::OpenMenu {
            popup: Popup::Display,
            at: ring,
        };
        shell.open_menu(&menu, window, cx);
    });
    r.frames();
    assert!(r.is_shown("menu-display-list"));
    assert!(!r.is_shown("busy-list"));
}

#[gpui::test]
fn the_menus_of_the_window_keep_the_keys_from_the_song(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let region = r.at(BAR / 4, 0);
    r.click(region);
    r.tick();
    assert_eq!(r.selected(), [MIDI]);
    for (button, list) in [
        ("menu-edit", "menu-edit-list"),
        ("menu-functions", "menu-functions-list"),
        ("menu-view", "menu-view-list"),
        ("menu-drag", "menu-drag-list"),
        ("menu-snap", "menu-snap-list"),
        ("menu-display", "menu-display-list"),
        ("output-slot", "menu-outputs-list"),
    ] {
        r.keeps_keys(list, |r| r.click_widget(button));
    }
    let record = r.center("record");
    r.keeps_keys("menu-record-list", |r| r.right_click(record));
    r.keeps_keys("menu-region-list", |r| r.right_click(region));
    r.press("backspace", false);
    assert!(r.project(|p| p.clip(MIDI).is_none()));
}

#[gpui::test]
fn escape_closes_the_menu_before_putting_back_the_pointer(cx: &mut TestAppContext) {
    use crate::timeline::Tool;

    let mut r = Rig::new(cx);
    r.timeline.update(r.cx, |timeline, cx| {
        timeline.tool = Tool::Pencil;
        cx.notify();
    });
    r.click_and_draw("menu-snap");
    assert!(r.is_shown("menu-snap-list"));
    r.press("escape", true);
    r.frames();
    assert!(r.is_shown("menu-snap-list"));
    super::question::release(&mut r, "escape");
    r.press("escape", false);
    r.frames();
    assert!(!r.is_shown("menu-snap-list"));
    r.press("escape", true);
    assert_eq!(r.timeline(|timeline| timeline.tool), Tool::Pencil);

    super::question::release(&mut r, "escape");
    r.press("escape", false);
    assert_eq!(r.timeline(|timeline| timeline.tool), Tool::default());
}

#[gpui::test]
fn a_held_escape_leaves_export_open_with_the_typed_name(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.dispatch_action(ExportAllTracks);
    r.frames();
    let dialog_focus = r.cx.update(|window, cx| window.focused(cx)).unwrap();
    r.click_and_draw("text-field");
    r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a"));
    r.cx.simulate_input("Night Drive");
    #[cfg(target_os = "linux")]
    super::held_keys::as_on_x11(&mut r);

    for name_has_focus in [true, false] {
        if !name_has_focus {
            r.cx.update(|window, cx| dialog_focus.focus(window, cx));
            r.frames();
        }
        r.click_and_draw("audio-ok");
        assert!(r.cx.did_prompt_for_paths());

        #[cfg(target_os = "linux")]
        {
            // X11 can deliver a repeat before the chooser returns its answer.
            r.press("escape", false);
            r.frames();
            assert!(r.is_shown("audio-ok"));
        }

        r.cx.simulate_path_prompt_response(|_| None);
        r.frames();
        for _ in 0..3 {
            r.press("escape", !cfg!(target_os = "linux"));
        }
        r.frames();
        assert!(r.is_shown("audio-ok"));
        super::question::release(&mut r, "escape");

        if name_has_focus {
            r.click_and_draw("text-field");
            r.cx.simulate_keystrokes(&crate::commands::pressed("cmd-a cmd-c"));
            let name = r.cx.read_from_clipboard().and_then(|item| item.text());
            assert_eq!(name.as_deref(), Some("Night Drive"));
        }
    }

    let jobs = r
        .document
        .read_with(r.cx, |w, _| w.session().bounce_jobs().count());
    assert_eq!(jobs, 0);

    r.press("escape", false);
    r.frames();
    assert!(!r.is_shown("audio-ok"));
}

#[gpui::test]
fn the_arrow_keys_mark_a_line_of_a_menu_and_return_chooses_it(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    // The first line and the last one. Return does nothing without a mark.
    r.click_widget("menu-snap");
    r.press("enter", false);
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Snap));
    for (keys, snap) in [
        (&["down", "enter"][..], Snap::ALL[0]),
        (&["up", "enter"], Snap::ALL[3]),
        (&["down", "down", "enter"], Snap::ALL[1]),
        // It stops at both ends.
        (&["down", "up", "up", "enter"], Snap::ALL[0]),
        (&["up", "down", "enter"], Snap::ALL[3]),
    ] {
        if r.shell(|s| s.open_popup.is_none()) {
            r.click_widget("menu-snap");
        }
        r.press_all(keys);
        assert_eq!(r.timeline(|t| t.grid.snap), snap, "{keys:?}");
        assert_eq!(r.shell(|s| s.open_popup), None);
    }
    assert_eq!(r.playhead(), 0.);

    // Below Capture as Recording, the heading above the two choices is skipped.
    let record = r.center("record");
    r.right_click(record);
    r.press_all(&["down", "down", "down", "enter"]);
    assert_eq!(r.shell(|s| s.open_popup), None);
    let mode = r
        .document
        .read_with(r.cx, |w, _| w.session().preferences().overlapping_audio);
    assert_eq!(mode, OverlappingAudio::NewRegion);

    // Undo, Redo and Paste cannot be chosen now, so that Cut, Copy and Delete
    // follow each other.
    let region = r.at(BAR / 4, 0);
    r.click(region);
    r.tick();
    r.click_widget("menu-edit");
    r.press_all(&["down", "down", "down", "enter"]);
    assert_eq!(r.shell(|s| s.open_popup), None);
    assert!(r.project(|p| p.clip(MIDI).is_none()));
    r.press("cmd-z", false);
    assert!(r.project(|p| p.clip(MIDI).is_some()));
}

#[gpui::test]
fn the_pointer_moves_the_mark_of_a_menu(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.click_widget("menu-snap");
    let bar = r.center("Bar");
    r.cx.simulate_mouse_move(bar, None, Modifiers::default());
    r.press_all(&["down", "enter"]);
    assert_eq!(r.timeline(|t| t.grid.snap), Snap::Beat);
    // The mark can come back to where the pointer still is.
    r.click_widget("menu-snap");
    r.cx.simulate_mouse_move(bar, None, Modifiers::default());
    r.press_all(&["down", "up", "enter"]);
    assert_eq!(r.timeline(|t| t.grid.snap), Snap::Bar);
    // Beside the menu nothing is marked.
    r.click_widget("menu-snap");
    r.cx.simulate_mouse_move(bar, None, Modifiers::default());
    let beside = point(px(700.), px(700.));
    r.cx.simulate_mouse_move(beside, None, Modifiers::default());
    r.press("enter", false);
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Snap));
    assert_eq!(r.timeline(|t| t.grid.snap), Snap::Bar);
}

#[gpui::test]
fn a_long_menu_scrolls_to_the_marked_line(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.cx.simulate_resize(size(px(1440.), px(280.)));
    r.click_widget("menu-view");
    let is_seen = |r: &mut Rig, line| {
        let list = r.cx.debug_bounds("menu-view-list").unwrap();
        list.contains(&r.center(line))
    };
    let first = Command::of::<ToggleCatch>().label();
    let last = Command::of::<ZoomVerticalOut>().label();
    assert!(is_seen(&mut r, first) && !is_seen(&mut r, last));
    r.press("up", false);
    r.frames();
    assert!(!is_seen(&mut r, first) && is_seen(&mut r, last));
    // The next time it begins at the top.
    r.press("escape", false);
    r.click_widget("menu-view");
    assert!(is_seen(&mut r, first) && !is_seen(&mut r, last));
}

#[gpui::test]
fn the_menus_of_the_piano_roll_keep_the_keys_from_the_notes(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let region = r.at(BAR / 4, 0);
    r.double_click(region);
    r.tick();
    r.press("right", false);
    let source = r.project(|p| p.clip(MIDI).unwrap().source);
    let count = r.project(|p| p.notes(source).len());
    for (button, line) in [
        ("roll-quantize", "roll-q-1/4"),
        ("roll-menu", "roll-Bar"),
        ("roll-strip", "roll-show-velocity"),
    ] {
        r.keeps_keys(line, |r| r.click_widget(button));
    }
    // The menus of the window leave the focus in the Piano Roll, too.
    r.keeps_keys("menu-edit-list", |r| r.click_widget("menu-edit"));
    r.press("backspace", false);
    assert_eq!(r.project(|p| p.notes(source).len()), count - 1);
    assert_eq!(r.selected(), [MIDI]);
}

#[gpui::test]
fn the_menus_of_the_audio_editor_keep_the_keys_from_the_region(cx: &mut TestAppContext) {
    let (mut r, clip) = audio::drums(cx);
    r.press("e", false);
    for (button, line) in [("audio-mode", "flex-Slicing"), ("audio-menu", "audio-Bar")] {
        r.keeps_keys(line, |r| r.click_widget(button));
    }
    // Slicing, Polyphonic, Flex Pitch.
    r.click_widget("audio-mode");
    r.press_all(&["up", "enter"]);
    r.tick();
    let mode = r.project(|p| p.track(p.clip(clip).unwrap().track).unwrap().flex);
    assert_eq!(mode, Some(FlexMode::Pitch));
    for (button, line) in [
        ("pitch-root", "pitch-root-11"),
        ("pitch-scale", "pitch-Minor"),
    ] {
        r.keeps_keys(line, |r| r.click_widget(button));
    }
}

#[gpui::test]
fn the_presets_of_an_instrument_keep_the_keys_from_the_song(cx: &mut TestAppContext) {
    let mut r = file_drag::project(cx);
    let slot = file_drag::open_panel(&mut r, Instrument::Synth);
    r.keeps_keys("preset-1", |r| r.click_widget("instrument-presets"));
    let values = |r: &mut Rig| r.project(|p| format!("{:?}", p.slot(slot)));
    let before = values(&mut r);
    r.click_widget("instrument-presets");
    r.press_all(&["down", "down", "enter"]);
    r.frames();
    assert!(!r.is_shown("preset-1"));
    assert_ne!(values(&mut r), before);
}

#[gpui::test]
fn the_preset_button_follows_the_stored_knobs_of_drums_and_compressor(cx: &mut TestAppContext) {
    let mut r = file_drag::project(cx);
    let track = r.project(|p| p.tracks_in_order()[1].id);
    for (drums, before, loaded, other_index, other, turn) in [
        (
            true,
            "Studio",
            "Dry Pocket",
            2,
            "Deep Room",
            (2180, Some(38.)),
        ),
        (
            false,
            "Default",
            "Vocal Level",
            1,
            "Vocal Peaks",
            (0, Some(-21.5)),
        ),
    ] {
        let slot = r.document.update(r.cx, |w, cx| {
            w.with_session(cx, |s| {
                if drums {
                    s.insert_instrument(track, Instrument::Drums).unwrap()
                } else {
                    s.insert_effect(track, Effect::Compressor, None).unwrap()
                }
            })
        });
        r.shell.update(r.cx, |s, cx| s.open_plugin(slot, cx));
        r.frames();
        let shows = |r: &mut Rig, label: &str| {
            r.tick();
            let said = super::wave_synth::said(r);
            let tree: serde_json::Value = serde_json::from_str(&said).unwrap();
            let nodes = tree["nodes"].as_object().unwrap().values();
            let labels = nodes.filter_map(|node| node["aria"]["label"].as_str());
            let is_name = |label: &&str| {
                [before, loaded, other]
                    .iter()
                    .any(|it| label.starts_with(it))
            };
            assert_eq!(labels.filter(is_name).collect::<Vec<_>>(), [label]);
        };

        r.click_and_draw("preset-next");
        shows(&mut r, loaded);
        r.press("cmd-z", false);
        shows(&mut r, before);
        r.press("cmd-shift-z", false);
        shows(&mut r, loaded);

        super::stacks::ben_edits(&mut r, |e| {
            let device = FactoryDevice::of(&e.project().slot(slot).unwrap().device).unwrap();
            load(e, slot, &device.presets()[other_index]).unwrap();
        });
        shows(&mut r, other);
        r.document.update(r.cx, |w, cx| {
            w.with_session(cx, |s| s.turn_knobs(slot, &[turn]).unwrap());
        });
        shows(&mut r, &format!("{other} (Edited)"));
        r.shell.update(r.cx, |s, cx| s.effects.close(slot, cx));
    }
}

/// An agent can save one for any device, also under the name of one of ours, which it hides then.
#[gpui::test]
fn the_window_of_every_device_knows_when_an_own_preset_has_been_changed(cx: &mut TestAppContext) {
    let mut r = file_drag::project(cx);
    let track = r.project(|p| p.tracks_in_order()[1].id);
    let instruments = [Instrument::Synth, Instrument::Drums, Instrument::Sampler];
    let instruments = instruments.map(Face::Instrument);
    let midi = MidiEffect::ALL.map(Face::Midi);
    let effects = Effect::ALL.iter().copied().map(Face::Fx);
    let turn = |r: &mut Rig, slot, knobs: &[_]| {
        r.document.update(r.cx, |w, cx| {
            w.with_session(cx, |s| s.turn_knobs(slot, knobs).unwrap());
        });
        r.tick();
        r.frames();
    };
    for face in instruments.into_iter().chain(midi).chain(effects) {
        let Some(ours) = face.presets().first() else {
            continue;
        };
        // With two of them at an end, no preset of ours is the same.
        let ends = |end| {
            let knobs = ours.knobs().into_iter().take(2);
            let at = |(id, _)| (id, Some(face.parameter(id).unwrap().from_unit(end)));
            knobs.map(at).collect::<Vec<_>>()
        };
        for name in ["My Own", ours.name.as_str()] {
            let slot = r.document.update(r.cx, |w, cx| {
                w.with_session(cx, |s| match face {
                    Face::Instrument(kind) => s.insert_instrument(track, kind).unwrap(),
                    Face::Midi(effect) => s.insert_midi_effect(track, effect, None).unwrap(),
                    Face::Fx(effect) => s.insert_effect(track, effect, None).unwrap(),
                })
            });
            turn(&mut r, slot, &ends(1.));
            r.document.update(r.cx, |w, cx| {
                w.with_session(cx, |s| {
                    let saved = s.save_instrument_preset(slot, name, "", None, true);
                    saved.unwrap()
                });
            });
            r.shell.update(r.cx, |s, cx| s.open_plugin(slot, cx));
            r.tick();
            r.frames();
            let edited = format!("{name} (Edited)");
            let shows = |r: &mut Rig, label: &str| {
                let said = super::wave_synth::said(r);
                let tree: serde_json::Value = serde_json::from_str(&said).unwrap();
                let nodes = tree["nodes"].as_object().unwrap().values();
                let labels = nodes.filter_map(|node| node["aria"]["label"].as_str());
                let is_name = |label: &&str| *label == name || *label == edited;
                let labels: Vec<_> = labels.filter(is_name).collect();
                assert_eq!(labels, [label], "{}", face.name());
            };
            shows(&mut r, name);
            turn(&mut r, slot, &ends(0.)[..1]);
            shows(&mut r, &edited);
            r.document.update(r.cx, |w, cx| {
                w.with_session(cx, |s| s.remove_plugin(slot).unwrap());
            });
            r.tick();
            r.frames();
        }
    }
}

#[gpui::test]
fn the_presets_of_instruments_without_a_browser_fit_into_their_panels(cx: &mut TestAppContext) {
    let mut r = file_drag::project(cx);
    let track = r.project(|p| p.tracks_in_order()[1].id);
    // The Wave Synth has a list of its own.
    let instruments = [Instrument::Synth, Instrument::Drums, Instrument::Sampler];
    // In a new window they are in its browser, and that has tests of its own.
    for kind in instruments
        .into_iter()
        .filter(|&kind| !shows_settings(Face::Instrument(kind)))
    {
        let face = Face::Instrument(kind);
        let slot = r.document.update(r.cx, |w, cx| {
            w.with_session(cx, |s| s.insert_instrument(track, kind).unwrap())
        });
        let device = r.project(|p| p.slot(slot).unwrap().device.clone());
        let name = device.name();
        let Some(last) = face.presets().len().checked_sub(1) else {
            continue;
        };
        r.shell.update(r.cx, |s, cx| {
            let document = s.document.clone();
            document.update(cx, |w, cx| s.effects.open(w.session(), slot, cx));
        });
        r.frames();
        r.click_widget("instrument-presets");
        r.frames();
        let mut bounds = |of: String| {
            let bounds = r.cx.debug_bounds(of.clone().leak());
            bounds.unwrap_or_else(|| panic!("{name} has no {of}"))
        };
        let panel = bounds(format!("effect-{}", slot.raw()));
        let list = bounds("preset-list".into());
        assert_eq!(panel.intersect(&list), list, "{name}");
        // The keys reach what does not fit.
        r.press_all(&["up"]);
        r.frames();
        let row = r.cx.debug_bounds(format!("preset-{last}").leak()).unwrap();
        assert_eq!(list.intersect(&row), row, "{name}");
        r.press_all(&["enter"]);
        r.frames();
        // What is where a new device has it is not in the song.
        let usual = |id| {
            built_in_parameters(&device)
                .unwrap()
                .iter()
                .find(|knob| knob.id == id)
                .map(|knob| knob.default)
        };
        let mut wanted = r.project(|p| face.presets()[last].knobs_in(p, p.slot(slot).unwrap()));
        wanted.retain(|(id, value)| usual(*id) != Some(*value));
        let knobs = r.project(|p| p.slot(slot).unwrap().knobs.clone());
        assert_eq!(knobs, wanted.into_iter().collect(), "{name}");
        r.document.update(r.cx, |w, cx| {
            w.with_session(cx, |s| s.remove_plugin(slot).unwrap());
        });
        r.frames();
    }
}

#[gpui::test]
fn the_choices_of_a_knob_keep_the_keys_from_the_song(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let region = r.at(BAR / 4, 0);
    r.click(region);
    r.tick();
    let slot = r.open_delay();
    r.keeps_keys("option-1", |r| r.click_widget("knob-1"));
    // The note that is in effect is marked at first. They stand in three rows.
    let note = |r: &mut Rig| {
        let values = |p: &Project| p.slot(slot).unwrap().knobs.get(&1).copied();
        r.project(values)
    };
    assert_eq!(note(&mut r), None);
    r.click_widget("knob-1");
    r.press_all(&["down", "left", "enter"]);
    r.frames();
    assert!(!r.is_shown("option-1"));
    assert_eq!(note(&mut r), Some(8.));
    r.press("backspace", false);
    assert!(r.project(|p| p.clip(MIDI).is_none()));
}

/// The menu bar of the Mac leaves the menus in the window alone.
#[gpui::test]
fn a_command_from_the_menu_bar_closes_an_open_menu(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let region = r.at(BAR / 4, 0);
    r.click(region);
    r.tick();
    r.click_widget("menu-edit");
    r.cx.dispatch_action(RenameRegions);
    r.frames();
    assert_eq!(r.shell(|s| s.open_popup), None);
    r.cx.simulate_input("Hello");
    r.press("enter", false);
    r.tick();
    assert_eq!(r.project(|p| p.clip(MIDI).unwrap().name.clone()), "Hello");

    // A knob has the keys, and then the dialog.
    r.open_delay();
    r.click_widget("knob-1");
    r.frames();
    assert!(r.is_shown("option-1"));
    r.cx.dispatch_action(NewTracks);
    r.frames();
    assert!(!r.is_shown("option-1") && r.timeline(|t| t.dialog.is_some()));
    r.press("escape", false);
    assert!(r.timeline(|t| t.dialog.is_none()));

    r.click_widget("menu-edit");
    r.cx.dispatch_action(SetOverlappingAudio {
        overlapping: OverlappingAudio::NewRegion,
    });
    r.frames();
    assert_eq!(r.shell(|s| s.open_popup), None);

    r.click_widget("menu-edit");
    r.cx.dispatch_action(SetOverlappingMidi {
        overlapping: OverlappingMidi::TakeFolder,
    });
    r.frames();
    assert_eq!(r.shell(|s| s.open_popup), None);

    r.click_widget("menu-edit");
    r.cx.dispatch_action(ExportAllTracks);
    r.frames();
    assert_eq!(r.shell(|s| s.open_popup), None);
    assert!(r.shell(|s| s.bounce_dialog.is_some()));
}

/// The menus are in reach above a dialog, and on Linux so are their keys.
#[gpui::test]
fn no_command_reaches_the_song_behind_a_dialog(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let commands: [Box<dyn gpui::Action>; 13] = [
        Box::new(Forward),
        Box::new(ToggleCycle),
        Box::new(ImportMidi),
        Box::new(ExportAllTracks),
        Box::new(NewAlternative),
        Box::new(Save),
        Box::new(SaveAs),
        Box::new(SaveAsTemplate),
        Box::new(ToggleMixer),
        Box::new(NewTracks),
        Box::new(CreateTrackStack),
        Box::new(DeleteTrack),
        Box::new(RenameTrack),
    ];
    let available = |r: &mut Rig| -> Vec<&'static str> {
        r.cx.update(|window, cx| {
            // Nothing may keep somebody from going off the air.
            assert!(window.is_action_available(&ToggleCallMicrophone, cx));
            let commands = commands.iter().map(|command| command.as_ref());
            commands
                .filter(|&command| window.is_action_available(command, cx))
                .map(|command| command.name())
                .collect()
        })
    };
    assert_eq!(available(&mut r).len(), commands.len());
    let dialogs: [Box<dyn gpui::Action>; 7] = [
        Box::new(Share),
        Box::new(ExportAllTracks),
        Box::new(SaveAsTemplate),
        Box::new(EditAlternatives),
        Box::new(NewTracks),
        Box::new(CreateTrackStack),
        Box::new(GoToPosition),
    ];
    for dialog in dialogs {
        r.cx.update(|window, cx| window.dispatch_action(dialog.boxed_clone(), cx));
        r.frames();
        // The Share dialog tells people to choose Save As.
        let left = dialog.partial_eq(&Share).then_some("daw::SaveAs");
        assert_eq!(available(&mut r), Vec::from_iter(left), "{}", dialog.name());
        r.press("escape", false);
        r.frames();
        assert_eq!(available(&mut r).len(), commands.len(), "{}", dialog.name());
    }
}

#[gpui::test]
fn a_menu_goes_with_its_button(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    // In the smallest window, both the dropouts and the others need the place of the division.
    let smallest = size(MIN_WINDOW.width, WINDOW.height);
    r.cx.simulate_resize(smallest);
    for has_dropouts in [true, false] {
        if !has_dropouts {
            r.cx.simulate_resize(WINDOW);
            super::together::share(&mut r);
        }
        r.click_widget("menu-division");
        r.frames();
        assert!(r.is_shown("menu-division-list"));
        if has_dropouts {
            r.shell.update(r.cx, |shell, cx| {
                shell.has_dropouts = true;
                cx.notify();
            });
        } else {
            r.cx.simulate_resize(smallest);
        }
        r.cx.run_until_parked();
        assert!(!r.is_shown("menu-division-list"));
        assert_eq!(r.shell(|s| s.open_popup), None);
        r.press("space", false);
        assert!(r.is_playing());
        r.press("space", false);
    }
}

#[gpui::test]
fn a_menu_that_closes_by_itself_leaves_no_mark(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let mut interface = r.document.update(r.cx, |w, cx| {
        w.select_track(TrackId::from_raw(2), cx);
        w.session_mut().use_offline_input(4)
    });
    r.tick();
    r.click_widget("input-slot");
    r.frames();
    assert!(r.is_shown("Input 1"));
    r.press_all(&["down", "down"]);
    interface.disconnect();
    r.tick();
    assert_eq!(r.shell(|s| s.open_popup), None);
    r.click_widget("menu-snap");
    r.press("enter", false);
    assert_eq!(r.shell(|s| s.open_popup), Some(Popup::Snap));
    assert_eq!(r.timeline(|t| t.grid.snap), Snap::Smart);
}

#[gpui::test]
fn the_versions_of_a_region_keep_the_keys_from_the_song(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let region = r.at(BAR / 4, 0);
    r.click(region);
    r.tick();
    let inspector = r.shell(|s| s.mixing.inspector.clone());
    let pinned = Rc::new(RefCell::new(Vec::new()));
    let events = pinned.clone();
    r.cx.update(|_, cx| {
        cx.subscribe(&inspector, move |_, event: &RegionEvent, _| {
            if let RegionEvent::PinVersion { version, .. } = event {
                events.borrow_mut().push(*version);
            }
        })
        .detach();
        // This region has two frozen versions, 2 and 1.
        inspector.update(cx, |inspector, cx| {
            let regions = vec![examples::region()];
            inspector.set_data(regions, None, examples::strip(7), None, cx);
        });
    });
    r.frames();
    r.keeps_keys("version-2", |r| r.click_widget("version"));
    assert!(pinned.borrow().is_empty());
    // Automatic comes first, and lies under the pointer.
    r.click_widget("version");
    r.press_all(&["down", "down", "enter"]);
    assert_eq!(*pinned.borrow(), [Some(2)]);
    assert!(!r.is_shown("version-2"));
    r.click_widget("version");
    assert!(r.is_shown("version-2"));
    r.cx.dispatch_action(NewTracks);
    r.frames();
    assert!(!r.is_shown("version-2") && r.timeline(|t| t.dialog.is_some()));
}

#[gpui::test]
fn the_group_menu_is_used_with_the_keys(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.pick(1, Default::default());
    r.tick();
    r.keeps_keys("groups-active", |r| r.click_widget("group-slot"));
    r.click_widget("group-slot");
    r.frames();
    // Without a group there are no settings to open.
    r.press_all(&["down", "down", "enter"]);
    r.tick();
    let is_on = (r.document).read_with(r.cx, |w, _| w.session().groups_active());
    assert!(!is_on);
    r.click_widget("group-slot");
    r.frames();
    r.press_all(&["down", "enter"]);
    r.frames();
    assert_eq!(r.project(|p| p.groups().count()), 1);
    assert!(r.is_shown("close-groups"));
}
