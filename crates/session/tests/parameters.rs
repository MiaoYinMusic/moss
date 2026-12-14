//! Plug-in edits use the same clock as the notes we hear. All times in these
//! tests are on the offline engine's clock, which starts at zero.

mod support;

use moss_model::{
    ControlKind, Loop, NewControl, SlotId, SourceId, TICKS_PER_QUARTER as BEAT, Ticks, TrackId,
    UndoScope,
};
use moss_session::{
    AutomationMode,
    ParameterEdit::{Moved, Released, Touched},
};
use std::time::Duration;
use support::Rig;

const KNOB: ControlKind = ControlKind::Parameter {
    device: [1; 16],
    nth: 0,
    parameter: 7,
};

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
    let point = |tick, amount| NewControl {
        kind: KNOB,
        tick,
        amount,
    };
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
fn a_pinned_file_contributes_no_live_parameter_curve() {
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
    assert_eq!(rig.plugin().knob(), 0);
    rig.edit(|e| e.pin_version(id, None)).unwrap();
    rig.play_for(Duration::from_millis(100));
    assert!((120..=135).contains(&rig.plugin().knob()));
}
