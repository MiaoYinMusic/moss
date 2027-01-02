//! Plug-in edits use the same clock as the notes we hear. All times in these
//! tests are on the offline engine's clock, which starts at zero.

mod support;

use moss_project_model::{
    Bend, ControlKind, Loop, NewControl, SlotId, SourceId, TICKS_PER_QUARTER as BEAT, Ticks,
    TrackId, UndoScope,
};
use moss_project_session::{
    AutomationMode, Effect, LiveEvent,
    ParameterEdit::{Moved, Released, Touched},
    Session,
};
use std::time::Duration;
use support::Rig;

const KNOB: ControlKind = ControlKind::Parameter {
    plugin: moss_project_model::PluginKey::Vst3([1; 16]),
    nth: 0,
    parameter: 7,
};

/// At 120 bpm.
const BAR: Duration = Duration::from_secs(2);

fn song(mode: AutomationMode, length: Ticks) -> (Rig, TrackId, SlotId, SourceId) {
    let mut rig = Rig::new("Anna");
    let (track, slot) = rig.add_instrument("Organ");
    let source = region(&mut rig, track, 0, length);
    rig.set_automation_mode(&[track], mode);
    rig.tick();
    (rig, track, slot, source)
}

fn region(rig: &mut Rig, track: TrackId, start: Ticks, length: Ticks) -> SourceId {
    let c = rig
        .edit(|e| e.add_midi_clip(track, start, length, ""))
        .unwrap();
    rig.project().clip(c).unwrap().source
}

fn at(rig: &Rig, s: SourceId, t: Ticks) -> f64 {
    rig.project().parameter_curve(s, KNOB).unwrap().at(t as f64)
}

fn ramp(rig: &mut Rig, source: SourceId) {
    let point = |tick, amount| NewControl::new(tick, KNOB, amount);
    rig.edit(|e| e.add_controls(source, &[point(0, 0.0), point(2 * BEAT, 1.0)]))
        .unwrap();
}

#[test]
fn requests_are_batched_and_late_lists_and_text_are_invalidated() {
    let (mut rig, _, slot, _) = song(AutomationMode::Read, BEAT);
    let plugin = rig.plugin();
    assert_eq!(rig.plugin_parameters(slot).unwrap()[0].title, "Knob 0");
    for _ in 0..20 {
        assert_eq!(rig.plugin_parameter(slot, 7), None);
    }
    assert!(rig.tick().parameters.contains(&slot));
    assert_eq!(rig.plugin_parameter(slot, 7), Some(0.0));
    assert_eq!(rig.parameter_text(slot, 7, 0.25), None);
    assert!(rig.tick().parameters.contains(&slot));
    assert_eq!(rig.parameter_text(slot, 7, 0.25).as_deref(), Some("25%"));
    assert_eq!(plugin.reads.get(), 1);
    plugin.turn_knob(51);
    rig.play_for(Duration::from_millis(110));
    assert_eq!(rig.plugin_parameter(slot, 7), Some(0.2));
    assert!(plugin.reads.get() <= 3);
    plugin.delay_list.set(true);
    plugin.revision.set(1);
    rig.tick();
    rig.tick();
    assert!(rig.plugin_parameters(slot).is_none());
    assert_eq!(plugin.requests.get(), 2);
    plugin.revision.set(2);
    rig.tick();
    plugin.delay_list.set(false);
    assert!(rig.tick().parameters.contains(&slot));
    assert_eq!(rig.plugin_parameters(slot).unwrap()[0].title, "Knob 2");
    assert_eq!(rig.parameter_text(slot, 7, 0.25), None);
    assert_eq!(plugin.requests.get(), 3);
    assert!(rig.set_plugin_parameter(slot, 7, f64::NAN).is_err());
    assert!(rig.set_plugin_parameter(slot, 17, 0.1).is_err());
    rig.set_plugin_parameter(slot, 7, 0.4).unwrap();
    assert_eq!(rig.last_touched(), Some((slot, 7)));
    rig.open();
    rig.until("the saved value", |s| s.plugin_parameters(slot).is_some());
    assert_eq!(rig.plugin().knob(), 102);
}

#[test]
fn read_leaves_the_hand_alone_then_springs_back_even_without_a_touch_switch() {
    let (mut rig, _, slot, source) = song(AutomationMode::Read, 3 * BEAT);
    ramp(&mut rig, source);
    let p = rig.plugin();
    rig.play();
    rig.play_for(Duration::from_millis(160));
    assert!((p.knob() as i32 - 41).abs() <= 2);
    p.gesture(160_000_000, Touched(7));
    p.gesture(160_000_000, Moved(7, 1.0));
    rig.play_for(Duration::from_millis(160));
    assert_eq!(p.knob(), 255);
    assert_eq!(rig.last_touched(), Some((slot, 7)));
    p.gesture(320_000_000, Released(7));
    rig.tick();
    let back = p.sets.borrow()[0].1;
    assert!((back - 0.32).abs() < 0.01, "{back}");
    p.gesture(320_000_000, Moved(7, 0.1));
    rig.play_for(Duration::from_millis(480));
    assert_eq!(p.sets.borrow().len(), 1);
    rig.play_for(Duration::from_millis(50));
    assert_eq!(p.sets.borrow().len(), 2);
    assert_eq!(rig.project().controls(source).len(), 2);
}

#[test]
fn touch_uses_callback_time_crosses_a_gap_and_undoes_both_regions_at_once() {
    let (mut rig, track, _, source) = song(AutomationMode::Touch, BEAT);
    let second = region(&mut rig, track, 2 * BEAT, 2 * BEAT);
    rig.play();
    rig.tick();
    rig.advance(Duration::from_millis(1600));
    let p = rig.plugin();
    p.gesture(100_000_000, Touched(7));
    p.gesture(100_000_000, Moved(7, 0.25));
    p.gesture(700_000_000, Moved(7, 0.75));
    p.gesture(1_200_000_000, Moved(7, 0.75));
    p.gesture(1_300_000_000, Released(7));
    rig.tick();
    assert_eq!(at(&rig, source, 0), 0.0);
    assert_eq!(at(&rig, source, BEAT / 5), 0.25);
    assert_eq!(at(&rig, second, 2 * BEAT), 0.75);
    assert_eq!(at(&rig, second, 3 * BEAT), 0.0);
    assert_eq!(rig.project().clips().len(), 2);
    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Write Automation");
    assert!(rig.project().controls(source).is_empty());
    assert!(rig.project().controls(second).is_empty());
}

#[test]
fn latch_and_write_follow_the_last_position_to_the_end_of_the_region() {
    for mode in [AutomationMode::Latch, AutomationMode::Write] {
        let (mut rig, track, _, source) = song(mode, BEAT);
        let second = region(&mut rig, track, BEAT, BEAT);
        rig.play();
        rig.play_for(Duration::from_millis(160));
        let p = rig.plugin();
        p.gesture(80_000_000, Moved(7, 0.5));
        p.gesture(130_000_000, Released(7));
        rig.tick();
        assert!(rig.project().controls(source).is_empty());
        rig.play_for(Duration::from_millis(500));
        assert_eq!(at(&rig, source, BEAT - 1), 0.5);
        assert!(rig.project().controls(second).is_empty());
    }
}

/// A VST3 has to start again for it.
#[test]
fn a_new_output_keeps_the_automation_that_is_being_written() {
    let mut rig = Rig::new("Anna");
    let names = vec!["Main".into(), "Room".into()];
    rig.plugins.outputs.replace(names);
    let (track, slot) = rig.add_instrument("Organ");
    let source = region(&mut rig, track, 0, 1000 * BEAT);
    rig.set_automation_mode(&[track], AutomationMode::Latch);
    let state = |s: &Session| s.project().slot(slot).unwrap().state;
    // The clock of the gestures must not go on before Play.
    support::wait_for_message([&mut rig], "how it has started", |[rig]| {
        state(rig).is_some()
    });
    let started = state(&rig);
    rig.play();
    rig.play_for(Duration::from_millis(160));
    rig.plugin().gesture(80_000_000, Moved(7, 0.5));
    rig.plugin().gesture(130_000_000, Released(7));
    // The hand is away, but the ride goes on to the end of the region.
    rig.until("the knob is saved", |s| state(s) != started);
    assert!(rig.project().controls(source).is_empty());
    rig.edit(|e| e.add_output_bus(track)).unwrap();
    let loads = rig.plugins.clone();
    rig.until("another one is there", |_| loads.loads.get() == 2);
    assert_eq!(at(&rig, source, BEAT), 0.5);
}

#[test]
fn the_later_pass_replaces_the_first_in_a_cycle_or_region_loop() {
    for cycle in [true, false] {
        let (mut rig, _, _, source) = song(AutomationMode::Latch, BEAT);
        if cycle {
            rig.set_cycle(Some((0, BEAT)), true);
        } else {
            let clip = rig.project().clips().next().unwrap().id;
            rig.edit(|e| e.loop_clips(&[clip], Loop::Until(3 * BEAT)))
                .unwrap();
        }
        rig.play();
        rig.tick();
        rig.advance(Duration::from_millis(800));
        let p = rig.plugin();
        p.gesture(10_000_000, Touched(7));
        p.gesture(10_000_000, Moved(7, 0.25));
        p.gesture(400_000_000, Moved(7, 0.25));
        p.gesture(450_000_000, Moved(7, 0.75));
        p.gesture(650_000_000, Released(7));
        rig.tick();
        rig.stop();
        rig.tick();
        assert_eq!(at(&rig, source, BEAT / 4), 0.75, "cycle {cycle}");
        assert_eq!(at(&rig, source, 3 * BEAT / 4), 0.25);
        rig.undo(UndoScope::Edits).unwrap();
        assert!(rig.project().controls(source).is_empty());
    }
}

#[test]
fn a_stopped_edit_updates_one_point_only_on_an_existing_lane() {
    let (mut rig, _, _, source) = song(AutomationMode::Touch, 2 * BEAT);
    let p = rig.plugin();
    rig.seek(BEAT);
    rig.advance(Duration::from_millis(160));
    for value in [0.25, 0.75, 1.0] {
        p.gesture(150_000_000, Moved(7, value));
        p.gesture(150_000_000, Released(7));
        rig.tick();
        if value == 0.25 {
            assert!(rig.project().controls(source).is_empty());
            ramp(&mut rig, source);
        } else {
            assert_eq!(rig.project().controls(source).len(), 3);
            assert_eq!(at(&rig, source, BEAT), value);
        }
    }
}

#[test]
fn a_late_refusal_writes_nothing_and_a_late_acceptance_keeps_the_original_time() {
    let (mut rig, _, slot, source) = song(AutomationMode::Touch, 4 * BEAT);
    let p = rig.plugin();
    rig.play();
    rig.play_for(Duration::from_millis(160));
    p.delay_set.set(true);
    rig.set_plugin_parameter(slot, 7, 0.5).unwrap();
    rig.play_for(Duration::from_millis(160));
    p.refuse.set(true);
    p.delay_set.set(false);
    rig.tick();
    assert!(rig.notices().iter().any(|n| n.contains("another value")));
    assert!(rig.project().controls(source).is_empty());
    p.refuse.set(false);
    p.delay_set.set(true);
    let first = rig.playhead().round() as Ticks;
    rig.set_plugin_parameter(slot, 7, 0.75).unwrap();
    rig.play_for(Duration::from_millis(160));
    p.delay_set.set(false);
    rig.play_for(Duration::from_millis(400));
    assert_eq!(at(&rig, source, first - 1), 0.0);
    assert_eq!(at(&rig, source, first), 0.75);
    assert_eq!(at(&rig, source, first + BEAT), 0.75);
}

#[test]
fn ignored_automation_neither_plays_nor_writes() {
    let (mut rig, track, _, source) = song(AutomationMode::Touch, 2 * BEAT);
    ramp(&mut rig, source);
    let old = rig.project().controls(source);
    rig.edit(|e| e.ignore_automation(&[track], true)).unwrap();
    rig.play();
    rig.play_for(Duration::from_millis(160));
    let p = rig.plugin();
    assert_eq!(p.knob(), 0);
    p.gesture(150_000_000, Moved(7, 1.0));
    p.gesture(160_000_000, Released(7));
    rig.play_for(Duration::from_millis(160));
    assert_eq!(p.knob(), 255);
    assert_eq!(rig.project().controls(source), old);
}

#[test]
fn the_plugin_follows_its_lane_also_while_a_pinned_file_plays() {
    let (mut rig, track, _, source) = song(AutomationMode::Read, 2 * BEAT);
    ramp(&mut rig, source);
    rig.render_track(track).unwrap();
    rig.until("the render", |s| {
        s.project().versions_of(source).next().is_some()
    });
    let version = rig.project().versions_of(source).next().unwrap().id;
    let id = rig.project().clips().next().unwrap().id;
    rig.edit(|e| e.pin_version(id, Some(version))).unwrap();
    rig.play();
    rig.play_for(Duration::from_millis(400));
    // The next region goes on from there, live and in its render.
    assert!((95..=110).contains(&rig.plugin().knob()));
    rig.edit(|e| e.pin_version(id, None)).unwrap();
    rig.play_for(Duration::from_millis(100));
    assert!((120..=135).contains(&rig.plugin().knob()));
}

#[test]
fn touch_in_an_effect_window_writes_on_the_strip_even_without_regions() {
    use moss_project_model::{Automated, TrackKind};
    for kind in [TrackKind::Audio, TrackKind::Bus, TrackKind::Output] {
        let mut rig = Rig::new("Anna");
        let track = if kind == TrackKind::Output {
            TrackId::OUTPUT
        } else {
            rig.edit(|e| e.add_track(kind, "", None)).unwrap()
        };
        let slot = rig.insert_plugin(track, support::effect(), None).unwrap();
        let of = Automated::Parameter(slot, 7);
        rig.set_automation_mode(&[track], AutomationMode::Touch);
        rig.tick();
        rig.play();
        rig.tick();
        rig.advance(Duration::from_millis(300));
        let p = rig.plugin();
        p.gesture(100_000_000, Touched(7));
        p.gesture(100_000_000, Moved(7, 0.75));
        rig.tick();
        assert!(rig.is_held(of) && rig.is_writing(of));
        assert_eq!(rig.value_of(of), Some(0.75));
        assert_eq!(rig.being_written(of).unwrap()[0], (BEAT / 5, 0.75));
        p.gesture(300_000_000, Released(7));
        rig.tick();
        assert!(!rig.is_held(of) && !rig.is_writing(of));
        let curve = rig.project().curve(of).unwrap();
        assert_eq!(curve.at((BEAT / 5 - 1) as f64), 0.0);
        assert_eq!(curve.at((BEAT / 2) as f64), 0.75);
        assert_eq!(curve.at((2 * BEAT) as f64), 0.0);
        rig.undo(UndoScope::Edits).unwrap();
        assert!(rig.project().curve(of).is_none());
    }
}

#[test]
fn an_instrument_lane_turns_the_plugin_and_writes_the_region() {
    use moss_project_model::Automated;
    let (mut rig, track, slot, source) = song(AutomationMode::Touch, 4 * BEAT);
    let of = Automated::Parameter(slot, 7);
    assert_eq!(rig.name_of(of).as_deref(), Some("1 Fake Organ Knob 0"));
    assert_eq!(rig.value_of(of), None);
    assert_eq!(rig.text_of(of, 0.25), "25%");
    rig.tick();
    assert_eq!(rig.value_of(of), Some(0.0));
    assert_eq!(rig.parameter_text(slot, 7, 0.25).as_deref(), Some("25%"));
    rig.play();
    rig.play_for(Duration::from_millis(100));
    let first = rig.playhead().round() as Ticks;
    rig.set_value(of, 0.75).unwrap();
    assert_eq!(rig.plugin().knob(), 191);
    assert!(rig.is_writing(of));
    assert_eq!(rig.value_of(of), Some(0.75));
    rig.play_for(Duration::from_millis(600));
    assert!(!rig.is_writing(of));
    assert_eq!(at(&rig, source, first), 0.75);
    assert_eq!(at(&rig, source, first - 1), 0.0);
    assert_eq!(
        rig.value_of(of),
        rig.project()
            .parameter_curve(source, KNOB)
            .map(|curve| curve.at(rig.playhead()))
    );
    let clip = rig.project().clips_on(track).next().unwrap().id;
    let ids = rig.points_at_borders(of, &[clip], true).unwrap();
    assert_eq!(ids.len(), 2);
    let points = rig.project().points(of);
    assert_eq!(points[0].tick, 0);
    assert_eq!(points.last().unwrap().tick, 4 * BEAT - 1);
}

#[test]
fn track_latch_and_write_keep_their_value_until_stop() {
    use moss_project_model::Automated;
    for mode in [AutomationMode::Latch, AutomationMode::Write] {
        let mut rig = Rig::new("Anna");
        let track = TrackId::OUTPUT;
        let slot = rig.insert_plugin(track, support::effect(), None).unwrap();
        let of = Automated::Parameter(slot, 7);
        rig.edit(|e| e.add_points(of, &[(0, 0.25), (BEAT, 1.0)]))
            .unwrap();
        rig.set_automation_mode(&[track], mode);
        rig.play();
        rig.play_for(Duration::from_millis(150));
        assert_eq!(rig.is_writing(of), mode == AutomationMode::Write);
        let expected = if mode == AutomationMode::Latch {
            rig.hold(of, 0.75);
            rig.release(of).unwrap();
            0.75
        } else {
            rig.value_of(of).unwrap()
        };
        assert!(!rig.is_held(of));
        assert!(rig.is_writing(of));
        rig.play_for(Duration::from_millis(600));
        assert_eq!(rig.value_of(of), Some(expected));
        rig.stop();
        rig.tick();
        assert!(!rig.is_writing(of));
        assert_eq!(rig.project().curve(of).unwrap().at(BEAT as f64), expected);
    }
}

#[test]
fn release_waits_for_a_delayed_move_and_cancel_restores_the_knob() {
    use moss_project_model::Automated;
    let (mut rig, _, slot, source) = song(AutomationMode::Touch, 4 * BEAT);
    let of = Automated::Parameter(slot, 7);
    let p = rig.plugin();
    rig.hold(of, 0.5);
    assert!(rig.is_held(of));
    rig.cancel_hold(of);
    rig.tick();
    assert!(!rig.is_held(of));
    assert_eq!(p.knob(), 0);
    rig.play();
    rig.play_for(Duration::from_millis(160));
    p.delay_set.set(true);
    rig.hold(of, 0.75);
    rig.play_for(Duration::from_millis(160));
    rig.release(of).unwrap();
    assert!(rig.project().controls(source).is_empty());
    p.delay_set.set(false);
    rig.tick();
    assert_eq!(at(&rig, source, BEAT / 2), 0.75);
    assert!(!rig.is_held(of) && !rig.is_writing(of));
}

#[test]
fn lane_names_follow_the_catalog_and_text_arrives_on_the_next_tick() {
    use moss_project_model::Automated;
    let (mut rig, track, slot, _) = song(AutomationMode::Read, BEAT);
    let p = rig.plugin();
    let knob = rig.plugin_parameters(slot).unwrap()[0].clone();
    let mut list = Vec::new();
    for (id, group, title) in [
        (19, "Filter", "Cutoff"),
        (12, "", "Meter"),
        (8, "", "Program"),
        (7, "Gain", "Gain 1"),
    ] {
        let mut info = knob.clone();
        info.id = id;
        info.group = group.to_owned();
        info.title = title.to_owned();
        info.is_read_only = id == 12;
        info.can_automate = id != 8;
        list.push(info);
    }
    p.catalog.replace(Some(list));
    p.revision.set(1);
    rig.tick();
    let of = |id| Automated::Parameter(slot, id);
    let groups = rig.movables(track);
    let group = groups.iter().find(|g| g.slot == Some(slot)).unwrap();
    assert_eq!(
        group.items,
        [(of(19), "Filter Cutoff".into()), (of(7), "Gain 1".into())]
    );
    assert_eq!(rig.text_of(of(19), 0.75), "75%");
    rig.tick();
    assert_eq!(rig.text_of(of(19), 0.75), "75 Hz");
    assert!(rig.set_value(of(12), 0.5).is_err());
}

#[test]
fn a_crash_preserves_the_accepted_part_of_a_ride_and_ends_it() {
    let (mut rig, _, slot, source) = song(AutomationMode::Touch, 4 * BEAT);
    let of = moss_project_model::Automated::Parameter(slot, 7);
    rig.play();
    rig.play_for(Duration::from_millis(100));
    rig.hold(of, 0.75);
    rig.play_for(Duration::from_millis(200));
    assert!(rig.is_writing(of));
    let plugin = rig.plugin();
    plugin.delay_set.set(true);
    rig.hold(of, 0.25);
    plugin.crash();
    rig.tick();
    assert!(!rig.is_held(of) && !rig.is_writing(of));
    assert_eq!(at(&rig, source, BEAT / 3), 0.75);
    rig.restart_plugin(slot).unwrap();
    plugin.delay_set.set(false);
    rig.until("the instrument restarts", |s| {
        s.plugin_parameters(slot).is_some()
    });
    assert!(!rig.is_held(of));
    rig.undo(UndoScope::Edits).unwrap();
    assert!(rig.project().controls(source).is_empty());
}

#[test]
fn cancelling_a_touch_on_a_curve_while_stopped_restores_the_plugin() {
    let (mut rig, _, slot, source) = song(AutomationMode::Touch, 3 * BEAT);
    ramp(&mut rig, source);
    let of = moss_project_model::Automated::Parameter(slot, 7);
    rig.seek(BEAT);
    rig.play_for(Duration::from_millis(100));
    rig.hold(of, 1.0);
    rig.cancel_hold(of);
    rig.tick();
    assert_eq!(rig.value_of(of), Some(0.5));
    assert_eq!(rig.plugin().knob(), 128);
    assert_eq!(rig.project().controls(source).len(), 2);
}

#[test]
fn a_seek_just_before_releasing_a_plugin_does_not_write_across_the_gap() {
    let (mut rig, _, slot, source) = song(AutomationMode::Touch, 8 * BEAT);
    ramp(&mut rig, source);
    let of = moss_project_model::Automated::Parameter(slot, 7);
    rig.play();
    rig.play_for(Duration::from_millis(100));
    rig.hold(of, 0.25);
    rig.play_for(Duration::from_millis(100));
    rig.seek(4 * BEAT);
    rig.advance(Duration::from_millis(20));
    rig.release(of).unwrap();
    rig.tick();
    assert_eq!(at(&rig, source, BEAT / 3), 0.25);
    assert_eq!(at(&rig, source, 2 * BEAT), 1.0);
}

#[test]
fn the_last_playable_tick_keeps_the_parameter_ride() {
    use moss_project_model::{Automated, MAX_TIME};
    let mut rig = Rig::new("Anna");
    let track = TrackId::OUTPUT;
    let slot = rig.insert_plugin(track, support::effect(), None).unwrap();
    let of = Automated::Parameter(slot, 7);
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.play_from(MAX_TIME - BEAT);
    rig.play_for(Duration::from_millis(100));
    rig.hold(of, 0.75);
    rig.play_for(Duration::from_millis(500));
    rig.release(of).unwrap();
    let curve = rig.project().curve(of).unwrap();
    assert_eq!(curve.at((MAX_TIME - 1) as f64), 0.75);
}

#[test]
fn disabling_automation_preserves_the_ride_up_to_that_moment() {
    let (mut rig, track, slot, source) = song(AutomationMode::Latch, 4 * BEAT);
    let of = moss_project_model::Automated::Parameter(slot, 7);
    rig.play();
    rig.play_for(Duration::from_millis(100));
    rig.hold(of, 0.75);
    rig.release(of).unwrap();
    rig.play_for(Duration::from_millis(200));
    rig.edit(|e| e.ignore_automation(&[track], true)).unwrap();
    rig.play_for(Duration::from_millis(500));
    assert!(!rig.is_writing(of));
    assert_eq!(at(&rig, source, BEAT / 3), 0.75);
    assert_eq!(at(&rig, source, BEAT), 0.0);
}

#[test]
fn touch_does_not_erase_plugin_points_after_the_cycle() {
    let (mut rig, _, slot, source) = song(AutomationMode::Touch, 4 * BEAT);
    let of = moss_project_model::Automated::Parameter(slot, 7);
    rig.edit(|e| e.add_points(of, &[(0, 0.0), (BEAT + 1, 1.0)]))
        .unwrap();
    rig.set_cycle(Some((0, BEAT)), true);
    rig.play();
    rig.play_for(Duration::from_millis(400));
    rig.hold(of, 0.25);
    rig.play_for(Duration::from_millis(50));
    rig.release(of).unwrap();
    assert_eq!(at(&rig, source, BEAT + 1), 1.0);
}

#[test]
fn releasing_on_the_last_fraction_of_a_tick_leaves_the_next_region_alone() {
    let (mut rig, track, _, first) = song(AutomationMode::Touch, BEAT);
    let second = region(&mut rig, track, BEAT, BEAT);
    rig.play();
    rig.tick();
    rig.advance(Duration::from_millis(600));
    let p = rig.plugin();
    p.gesture(300_000_000, Touched(7));
    p.gesture(300_000_000, Moved(7, 0.5));
    p.gesture(499_999_000, Released(7));
    rig.tick();
    assert_eq!(at(&rig, first, BEAT - 1), 0.5);
    assert!(rig.project().controls(second).is_empty());
}

#[test]
fn a_released_ride_lands_with_the_recorded_notes() {
    for mode in [
        AutomationMode::Touch,
        AutomationMode::Latch,
        AutomationMode::Write,
    ] {
        let (mut rig, track, _) = recording(mode);
        rig.play_live(LiveEvent::NoteOn {
            key: 60,
            velocity: 90,
        });
        rig.play_for(Duration::from_millis(300));
        let p = rig.plugin();
        p.gesture(100_000_000, Touched(7));
        p.gesture(100_000_000, Moved(7, 0.75));
        p.gesture(250_000_000, Released(7));
        rig.tick();
        assert!(rig.project().clips_on(track).next().is_none());
        rig.stop();
        rig.tick();
        let source = rig.project().clips_on(track).next().unwrap().source;
        assert!(!rig.project().notes(source).is_empty());
        assert!(
            rig.project()
                .controls(source)
                .iter()
                .any(|c| c.kind == KNOB && c.amount == 0.75),
            "{mode:?}"
        );
        assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Record");
        assert!(rig.project().clips_on(track).next().is_none());
    }
}

fn recording(mode: AutomationMode) -> (Rig, TrackId, SlotId) {
    let mut rig = Rig::new("Anna");
    let (track, slot) = rig.add_instrument("Organ");
    rig.select_track(Some(track));
    rig.set_automation_mode(&[track], mode);
    rig.tick();
    rig.play();
    rig.play_for(Duration::from_millis(50));
    rig.record().unwrap();
    (rig, track, slot)
}

#[test]
fn cancelling_one_take_leaves_no_ride_for_the_next() {
    let (mut rig, track, slot) = recording(AutomationMode::Touch);
    let p = rig.plugin();
    rig.play_live(LiveEvent::NoteOn {
        key: 60,
        velocity: 90,
    });
    rig.play_for(Duration::from_millis(250));
    p.gesture(100_000_000, Moved(7, 0.75));
    p.gesture(150_000_000, Released(7));
    rig.tick();
    p.gesture(200_000_000, Touched(7));
    p.gesture(200_000_000, Moved(7, 0.25));
    rig.cancel_recording();
    rig.tick();
    assert!(!rig.is_writing(moss_project_model::Automated::Parameter(slot, 7)));
    assert_eq!(rig.project().clips_on(track).count(), 0);
    rig.play_from(0);
    rig.play_for(Duration::from_millis(50));
    rig.record().unwrap();
    rig.play_live(LiveEvent::NoteOn {
        key: 62,
        velocity: 90,
    });
    rig.play_for(Duration::from_millis(300));
    rig.stop();
    let clip = rig.project().clips_on(track).next().unwrap();
    assert!(rig.project().controls(clip.source).is_empty());
}

#[test]
fn an_empty_take_warns_and_does_not_create_a_region_for_the_ride() {
    let (mut rig, track, _) = recording(AutomationMode::Touch);
    rig.play_for(Duration::from_millis(300));
    let p = rig.plugin();
    p.gesture(100_000_000, Moved(7, 0.75));
    p.gesture(250_000_000, Released(7));
    rig.stop();
    rig.tick();
    assert_eq!(rig.project().clips_on(track).count(), 0);
    assert!(rig.notices().iter().any(|s| s.contains("no MIDI region")));
}

#[test]
fn cycle_recording_merges_both_plugins_and_keeps_the_last_pass_on_close() {
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Organ");
    rig.insert_plugin(track, support::effect(), None).unwrap();
    rig.select_track(Some(track));
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.set_cycle(Some((0, BEAT)), true);
    rig.play();
    rig.play_for(Duration::from_millis(50));
    rig.record().unwrap();
    rig.play_live(LiveEvent::NoteOn {
        key: 60,
        velocity: 90,
    });
    rig.play_for(Duration::from_millis(300));
    let plugins = rig.plugins.running();
    assert_eq!(plugins.len(), 2);
    for p in &plugins {
        p.gesture(120_000_000, Moved(7, 0.25));
        p.gesture(230_000_000, Released(7));
    }
    rig.tick();
    rig.play_for(Duration::from_millis(500));
    let organ = plugins.iter().find(|p| p.plugin.is_instrument).unwrap();
    organ.gesture(600_000_000, Moved(7, 0.75));
    organ.gesture(750_000_000, Released(7));
    rig.tick();
    organ.crash();
    rig.tick();
    rig.open();
    let played = rig.project().performance(track);
    assert!(!played.notes.is_empty());
    let gain = ControlKind::Parameter {
        plugin: moss_project_model::PluginKey::Vst3([2; 16]),
        nth: 0,
        parameter: 7,
    };
    assert_eq!(played.parameters[&KNOB].at((BEAT / 3) as f64), 0.75);
    assert_eq!(played.parameters[&gain].at((BEAT / 3) as f64), 0.25);
    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Record");
    assert!(rig.project().clips_on(track).next().is_none());
}

#[test]
fn deleting_the_recording_track_rescues_only_the_notes() {
    let (mut rig, track, _) = recording(AutomationMode::Touch);
    rig.play_live(LiveEvent::NoteOn {
        key: 60,
        velocity: 90,
    });
    rig.play_for(Duration::from_millis(300));
    let p = rig.plugin();
    p.gesture(100_000_000, Moved(7, 0.75));
    p.gesture(250_000_000, Released(7));
    rig.tick();
    rig.edit(|e| e.delete_tracks(&[track])).unwrap();
    rig.tick();
    rig.stop();
    let rescued = rig.project().clips().next().unwrap();
    assert_ne!(rescued.track, track);
    assert!(!rig.project().notes(rescued.source).is_empty());
    assert!(rig.project().controls(rescued.source).is_empty());
}

#[test]
fn a_new_build_keeps_the_ride_of_the_former_one() {
    let (mut rig, _, slot, source) = song(AutomationMode::Latch, BEAT);
    rig.play();
    rig.play_for(Duration::from_millis(160));
    let p = rig.plugin();
    p.gesture(80_000_000, Moved(7, 0.5));
    p.gesture(130_000_000, Released(7));
    rig.tick();
    assert!(rig.project().controls(source).is_empty());
    rig.plugins.build.set(2);
    rig.tick();
    assert!(!rig.project().controls(source).is_empty());
    rig.until("the new one plays", |s| {
        s.slot_state(slot).status == moss_project_session::SlotStatus::Ready
    });
}

#[test]
fn autopunch_cuts_a_held_or_latched_knob_and_the_touch_return() {
    for (mode, release) in [
        (AutomationMode::Touch, 200),
        (AutomationMode::Touch, 950),
        (AutomationMode::Touch, 1200),
        (AutomationMode::Latch, 200),
    ] {
        let (mut rig, track, _, source) = song(mode, 4 * BEAT);
        rig.select_track(Some(track));
        ramp(&mut rig, source);
        rig.set_punch(Some((BEAT, 2 * BEAT)), true).unwrap();
        let steps = rig.history().len();
        rig.play();
        rig.play_for(Duration::from_millis(50));
        rig.record().unwrap();
        let plugin = rig.plugin();
        rig.play_for(Duration::from_millis(1300));
        plugin.gesture(100_000_000, Touched(7));
        plugin.gesture(100_000_000, Moved(7, 0.25));
        plugin.gesture(release * 1_000_000, Released(7));
        rig.tick();
        rig.stop();
        let outside = mode == AutomationMode::Touch && release == 200;
        assert_eq!(rig.history().len(), steps + usize::from(!outside));
        assert!((at(&rig, source, BEAT - 1) - 0.5).abs() < 0.001);
        assert_eq!(at(&rig, source, 2 * BEAT), 1.);
        let middle = if outside { 0.75 } else { 0.25 };
        assert_eq!(at(&rig, source, BEAT + BEAT / 2), middle);
        if !outside {
            assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Record");
            assert_eq!(at(&rig, source, BEAT + BEAT / 2), 0.75);
        }
    }
}

#[test]
fn a_punched_knob_leaves_a_bent_line_outside_the_range() {
    for bend in [-0.8, 0.6] {
        for mode in [AutomationMode::Touch, AutomationMode::Latch] {
            let (mut rig, track, _, source) = song(mode, 4 * BEAT);
            rig.select_track(Some(track));
            let point = |tick, amount| NewControl::new(tick, KNOB, amount);
            let first = NewControl {
                bend: Bend::new(bend).unwrap(),
                ..point(0, 0.0)
            };
            rig.edit(|e| e.add_controls(source, &[first, point(4 * BEAT - 1, 1.0)]))
                .unwrap();
            let line = |rig: &Rig| -> Vec<f64> {
                let ticks = (0..4 * BEAT).step_by(120);
                ticks.map(|tick| at(rig, source, tick)).collect()
            };
            let before = line(&rig);
            rig.set_punch(Some((BEAT, 2 * BEAT)), true).unwrap();
            rig.play();
            rig.play_for(Duration::from_millis(50));
            rig.record().unwrap();
            let plugin = rig.plugin();
            rig.play_for(Duration::from_millis(1300));
            plugin.gesture(100_000_000, Touched(7));
            plugin.gesture(100_000_000, Moved(7, 0.25));
            plugin.gesture(1_200_000_000, Released(7));
            rig.tick();
            rig.stop();
            for (i, (now, before)) in line(&rig).into_iter().zip(&before).enumerate() {
                let tick = i as Ticks * 120;
                let expected = match (BEAT..2 * BEAT).contains(&tick) {
                    true => 0.25,
                    false => *before,
                };
                let why = format!("{bend}, {mode:?}, {tick}: {now} for {expected}");
                assert!((now - expected).abs() < 0.001, "{why}");
            }
            assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Record");
            assert_eq!(line(&rig), before);
        }
    }
}

/// The last item need not stand at the end of the travel: VCA came later than Opto and lies between
/// the others, and the later spaces of a Reverb lie right beside the first one. Nothing may stop
/// a hand before Opto or Plate, and a line may not lose what lies between.
#[test]
fn a_latch_ride_through_every_item_is_heard_as_played() {
    use moss_project_model::Automated;
    for (effect, knob, played) in [
        (Effect::Compressor, 20, [0., 2., 1., 2., 0., 1.]),
        (Effect::Reverb, 0, [0., 4., 2., 3., 1., 5.]),
        (Effect::Delay, 12, [0., 2., 1., 2., 0., 1.]),
        (Effect::Eq, 102, [0., 1.4, 0.2, 2., 0.4, 1.]),
    ] {
        let mut rig = Rig::new("Anna");
        let (track, _) = rig.add_instrument("Organ");
        let slot = rig.insert_effect(track, effect, None).unwrap();
        let of = Automated::Knob(slot, knob);
        rig.set_automation_mode(&[track], AutomationMode::Latch);
        rig.play_from(0);
        for item in played {
            rig.turn_by_hand(slot, &[(knob, item)], true).unwrap();
            rig.play_for(BAR / 2);
            assert_eq!(rig.knob(slot, knob), Some(item), "{effect:?}");
        }
        rig.stop();
        rig.tick();
        rig.set_automation_mode(&[track], AutomationMode::Read);
        rig.play_from(0);
        for item in played {
            rig.play_for(BAR / 4);
            let points = rig.project().points(of);
            assert_eq!(rig.knob(slot, knob), Some(item), "{effect:?}: {points:?}");
            rig.play_for(BAR / 4);
        }
    }
}

/// Lookahead is the latency, and a bounce cuts that off only once.
#[test]
fn a_fixed_choice_ignores_curves() {
    use moss_project_model::Automated;
    let mut rig = Rig::new("Anna");
    let (track, _) = rig.add_instrument("Organ");
    let slot = rig.insert_effect(track, Effect::Compressor, None).unwrap();
    let latency = |rig: &Rig| rig.slot_state(slot).latency;
    let of = Automated::Knob(slot, 26);
    // Another program has written this.
    rig.edit(|e| e.add_points(of, &[(0, 1.), (4 * BEAT, 0.5)]))
        .unwrap();
    for mode in [AutomationMode::Read, AutomationMode::Write] {
        rig.set_automation_mode(&[track], mode);
        rig.play_from(0);
        rig.play_for(BAR);
        assert_eq!((rig.knob(slot, 26), latency(&rig)), (Some(0.), 0));
        // A hand does, and nothing of it becomes a point.
        for finished in [false, true] {
            rig.turn_by_hand(slot, &[(26, 2.)], finished).unwrap();
            rig.play_for(BAR / 100);
            assert_eq!((rig.knob(slot, 26), latency(&rig)), (Some(2.), 240));
            assert_eq!(rig.slot_state(slot).latency_ms(), 5.);
        }
        rig.play_for(BAR);
        rig.stop();
        rig.tick();
        let points = rig.project().points(of);
        assert!(points.iter().map(|point| point.value).eq([1., 0.5]));
        assert_eq!(rig.project().slot(slot).unwrap().knobs[&26], 2.);
        rig.turn_knobs(slot, &[(26, None)]).unwrap();
        rig.tick();
        assert_eq!(latency(&rig), 0);
    }
}
