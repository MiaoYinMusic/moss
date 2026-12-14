//! Buses, sends, built-in effects and automation, alone and together.

use super::*;
use crate::{
    Automated, BuiltIn, EditError, MAX_SENDS, MIN_VOLUME_DB, Point, PointId, SlotId, Tap,
    UndoScope, fader_decibels, fader_position,
};

fn effect(name: &str) -> Device {
    Device::BuiltIn(BuiltIn {
        effect: 1,
        name: name.to_owned(),
    })
}

/// Two people with an audio track of Anna's.
fn duo() -> (Band, TrackId) {
    let mut band = Band::new(2);
    let track = band.editors[0].audio_track();
    band.sync_all();
    (band, track)
}

fn bus(editor: &mut Editor) -> TrackId {
    editor.add_track(TrackKind::Bus, "", None).unwrap()
}

fn output(editor: &Editor, track: TrackId) -> TrackId {
    editor.project().track(track).unwrap().output.unwrap()
}

fn curve(editor: &Editor, of: Automated) -> Vec<(Ticks, f64)> {
    let points = editor.project().points(of);
    points
        .iter()
        .map(|point| (point.tick, point.value))
        .collect()
}

fn moved(points: &[Point], by: Ticks) -> Vec<Point> {
    let move_one = |point: &Point| Point {
        tick: point.tick + by,
        ..*point
    };
    points.iter().map(move_one).collect()
}

// ---- the main output and buses -------------------------------------------

#[test]
fn every_project_has_one_main_output_that_everybody_can_change() {
    let (mut band, track) = duo();
    let project = band.editors[1].project();
    assert_eq!(project.track(TrackId::OUTPUT).unwrap().name, "Stereo Out");
    assert_eq!(project.track(TrackId::OUTPUT).unwrap().output, None);
    assert_eq!(project.track_count(), 1, "it has no row");
    let kinds: Vec<_> = project.strips_in_order().iter().map(|t| t.kind).collect();
    assert_eq!(kinds, [TrackKind::Audio, TrackKind::Output]);
    assert_eq!(output(&band.editors[0], track), TrackId::OUTPUT);

    band.editors[0].set_volume(TrackId::OUTPUT, -3.0).unwrap();
    band.editors[1]
        .add_slot(TrackId::OUTPUT, effect("Limiter"), None, None)
        .unwrap();
    band.editors[1]
        .show_in_tracks(&[TrackId::OUTPUT], true)
        .unwrap();
    band.sync_all();
    let project = band.editors[0].project();
    assert_eq!(project.track(TrackId::OUTPUT).unwrap().volume_db, -3.0);
    assert_eq!(project.slots(TrackId::OUTPUT).len(), 1);
    assert_eq!(
        project.tracks_in_order().last().unwrap().id,
        TrackId::OUTPUT
    );

    let e = &mut band.editors[0];
    assert!(e.delete_tracks(&[TrackId::OUTPUT]).is_err());
    assert!(e.duplicate_track(TrackId::OUTPUT, |_| true).is_err());
    assert!(e.set_output(&[TrackId::OUTPUT], TrackId::OUTPUT).is_err());
    assert!(e.add_track(TrackKind::Output, "", None).is_err());
    assert!(e.add_midi_clip(TrackId::OUTPUT, 0, BAR, "").is_err());
}

#[test]
fn tracks_go_into_a_bus_and_back_when_it_is_deleted() {
    let mut e = editor(0);
    let (drums, voice) = (e.audio_track(), e.audio_track());
    let drum_bus = e.group_into_bus(&[drums], "Drums").unwrap();
    assert_eq!(output(&e, drums), drum_bus);
    assert_eq!(output(&e, voice), TrackId::OUTPUT);
    assert!(e.project().reaches(drums, TrackId::OUTPUT));
    assert_eq!(e.project().buses().len(), 1);
    assert!(e.set_output(&[voice], drums).is_err(), "a track is no bus");
    assert!(e.add_midi_clip(drum_bus, 0, BAR, "").is_err());

    e.delete_tracks(&[drum_bus]).unwrap();
    assert_eq!(output(&e, drums), TrackId::OUTPUT);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(output(&e, drums), drum_bus, "and it is connected again");
    e.set_output(&[drums], TrackId::OUTPUT).unwrap();
    assert_eq!(output(&e, drums), TrackId::OUTPUT);
    check(&e);
}

#[test]
fn sends_start_silent_and_have_a_limit() {
    let mut e = editor(0);
    let track = e.audio_track();
    let (send, reverb) = e.add_send_to_new_bus(track, "Reverb").unwrap();
    let found = e.project().send(send).unwrap();
    assert_eq!((found.to, found.level_db), (reverb, MIN_VOLUME_DB));
    assert_eq!((found.tap, found.bypassed), (Tap::PostPan, false));

    e.set_send_level(send, -12.0).unwrap();
    e.set_send_tap(send, Tap::PreFader).unwrap();
    e.bypass_send(send, true).unwrap();
    let found = e.project().send(send).unwrap();
    assert_eq!(
        (found.level_db, found.tap, found.bypassed),
        (-12.0, Tap::PreFader, true)
    );
    e.set_send_tap(send, Tap::PostPan).unwrap();
    assert_eq!(e.project().send(send).unwrap().tap, Tap::PostPan);
    let delay = bus(&mut e);
    e.set_send_target(send, delay).unwrap();
    assert_eq!(e.project().send(send).unwrap().to, delay);
    assert!(e.set_send_target(send, track).is_err());
    assert!(e.set_send_target(send, TrackId::OUTPUT).is_err());
    assert!(e.add_send(TrackId::OUTPUT, reverb).is_err());

    for _ in 1..MAX_SENDS {
        e.add_send(track, reverb).unwrap();
    }
    assert!(e.add_send(track, reverb).is_err());
    e.remove_send(send).unwrap();
    assert!(matches!(
        e.set_send_level(send, 0.0),
        Err(EditError::NoSuchSend(_))
    ));
    e.delete_tracks(&[reverb]).unwrap();
    assert!(e.project().sends(track).is_empty(), "they lead nowhere");
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.project().sends(track).len(), MAX_SENDS - 1);
    check(&e);
}

#[test]
fn sound_never_goes_round_in_a_circle() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let (a, b, c) = (bus(e), bus(e), bus(e));
    e.set_output(&[a], b).unwrap();
    e.add_send(b, c).unwrap();
    assert!(e.set_output(&[b], b).is_err());
    assert!(e.set_output(&[c], a).is_err());
    assert!(e.add_send(c, a).is_err());
    band.sync_all();

    // Each of them makes a half, while neither knows of the other.
    band.editors[0].set_output(&[c], a).unwrap_err();
    band.editors[0].set_output(&[a], TrackId::OUTPUT).unwrap();
    band.sync_all();
    let first = band.editors[0].add_send(a, c).unwrap();
    let second = band.editors[1].add_send(c, a).unwrap();
    band.sync_all();
    let project = band.editors[0].project();
    let heard = [first, second].map(|send| project.send(send).is_some());
    assert_eq!(heard, [true, false], "the one that was made first stays");
    assert!(!project.reaches(c, a));

    // When the first is gone, there is no circle any more.
    band.editors[0].remove_send(first).unwrap();
    band.sync_all();
    assert!(band.editors[1].project().send(second).is_some());
}

#[test]
fn nobody_takes_a_bus_away_that_somebody_else_uses() {
    let (mut band, track) = duo();
    let drums = bus(&mut band.editors[0]);
    band.sync_all();
    band.editors[1].set_output(&[track], drums).unwrap();
    band.sync_all();
    let error = band.editors[0].undo(UndoScope::Edits).unwrap_err();
    assert!(
        error.to_string().contains("Ben has sent the track"),
        "{error}"
    );
    band.editors[1]
        .set_output(&[track], TrackId::OUTPUT)
        .unwrap();
    band.sync_all();
    band.editors[0].undo(UndoScope::Edits).unwrap();
    assert!(band.editors[0].project().buses().is_empty());
}

// ---- built-in effects ----------------------------------------------------

#[test]
fn two_people_turn_two_knobs_of_one_effect() {
    let (mut band, track) = duo();
    let eq = band.editors[0]
        .add_slot(track, effect("EQ"), None, None)
        .unwrap();
    band.sync_all();
    assert_eq!(band.editors[0].project().slot(eq).unwrap().owner, None);
    assert_eq!(band.editors[1].slot_locked_by(eq), None);
    band.editors[0]
        .turn_knobs(eq, &[(101, Some(80.0)), (102, Some(-3.0))])
        .unwrap();
    band.editors[1]
        .turn_knobs(eq, &[(201, Some(4_000.0)), (102, Some(2.0))])
        .unwrap();
    band.sync_all();
    let knobs = &band.editors[0].project().slot(eq).unwrap().knobs;
    let expected = [(101, 80.0), (102, 2.0), (201, 4_000.0)];
    assert_eq!(*knobs, expected.into_iter().collect());

    band.editors[1].turn_knobs(eq, &[(102, None)]).unwrap();
    band.sync_all();
    assert!(
        !band.editors[0]
            .project()
            .slot(eq)
            .unwrap()
            .knobs
            .contains_key(&102)
    );
    let foreign = band.editors[0].add_slot(track, plugin("Comp", false), None, None);
    assert!(
        band.editors[0]
            .turn_knobs(foreign.unwrap(), &[(1, Some(1.0))])
            .is_err()
    );
    assert!(
        band.editors[0]
            .turn_knobs(eq, &[(1, Some(f64::NAN))])
            .is_err()
    );
}

#[test]
fn effects_of_moss_are_rendered_only_between_plug_ins_of_one_person() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    let source = e.project().clip(clip).unwrap().source;
    let names = |e: &Editor| {
        let segment = e.project().first_segment(track);
        let names = segment.iter().map(|slot| slot.device.name().to_owned());
        names.collect::<Vec<_>>()
    };
    let alone = e.project().recipe(source, track);
    let eq = e.add_slot(track, effect("EQ"), None, None).unwrap();
    assert_eq!(names(&e), ["Serum"], "every computer can run the EQ");
    assert_eq!(e.project().recipe(source, track), alone);

    let comp = e
        .add_slot(track, plugin("Comp", false), None, None)
        .unwrap();
    assert_eq!(names(&e), ["Serum", "EQ", "Comp"]);
    let before = e.project().recipe(source, track);
    e.turn_knobs(eq, &[(101, Some(80.0))]).unwrap();
    assert_ne!(e.project().recipe(source, track), before);
    let together = e.project().taken_with(comp);
    let together: Vec<_> = together.iter().map(|slot| slot.device.name()).collect();
    assert_eq!(together, ["Serum", "Comp"], "nobody owns the EQ");

    // A file can be anywhere on the timeline, and so cannot follow a curve.
    let knob = Automated::Knob(eq, 101);
    e.add_points(knob, &[(0, 0.2)]).unwrap();
    assert_eq!(names(&e), ["Serum"]);
    e.ignore_automation(&[track], true).unwrap();
    assert_eq!(names(&e), ["Serum", "EQ", "Comp"]);
    check(&e);
}

// ---- curves --------------------------------------------------------------

#[test]
fn points_are_added_changed_and_deleted() {
    let mut e = editor(0);
    let track = e.audio_track();
    let of = Automated::Volume(track);
    e.add_points(of, &[(BAR, -6.0), (0, 0.0), (2 * BAR, 99.0)])
        .unwrap();
    assert_eq!(curve(&e, of), [(0, 0.0), (BAR, -6.0), (2 * BAR, 6.0)]);
    let half = e.project().curve(of).unwrap().at(BAR as f64 / 2.0);
    let expected = fader_decibels((fader_position(0.0) + fader_position(-6.0)) / 2.0);
    assert!((half - expected).abs() < 1e-9);
    assert_eq!(e.project().automated(track), [of]);

    let points = e.project().points(of);
    let louder = Point {
        value: 3.0,
        ..points[1]
    };
    e.change_points(of, &[louder], "Change").unwrap();
    assert_eq!(curve(&e, of)[1], (BAR, 3.0));
    e.delete_points(of, &[points[0].id, PointId::from_raw(5)])
        .unwrap();
    assert_eq!(curve(&e, of), [(BAR, 3.0), (2 * BAR, 6.0)]);
    e.delete_automation(&[of]).unwrap();
    assert_eq!(e.project().curve(of), None);
    assert!(e.project().automated(track).is_empty());
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(curve(&e, of), [(BAR, 3.0), (2 * BAR, 6.0)]);

    assert!(e.add_points(of, &[(-1, 0.0)]).is_err());
    assert!(e.add_points(of, &[(0, f64::NAN)]).is_err());
    let nobody = Automated::Volume(TrackId::from_raw(77));
    assert!(e.add_points(nobody, &[(0, 0.0)]).is_err());
    let mute = Automated::Mute(track);
    e.add_points(mute, &[(0, 0.2), (BAR, 0.7)]).unwrap();
    assert_eq!(curve(&e, mute), [(0, 0.0), (BAR, 1.0)]);
    check(&e);
}

#[test]
fn a_moved_group_deletes_what_it_passes_but_not_what_is_between_it() {
    let mut e = editor(0);
    let of = Automated::Pan(e.audio_track());
    let points: Vec<_> = (0..8).map(|i| (i * BEAT, 0.1 * i as f64)).collect();
    e.add_points(of, &points).unwrap();
    let list = e.project().points(of);
    // The second and the fourth go two beats to the right.
    e.move_points(of, &moved(&[list[1], list[3]], 2 * BEAT))
        .unwrap();
    let ticks: Vec<_> = curve(&e, of).iter().map(|(tick, _)| tick / BEAT).collect();
    assert_eq!(ticks, [0, 2, 3, 5, 6, 7], "the fifth and sixth were passed");
    e.undo(UndoScope::Edits).unwrap();

    // To the left, with another value.
    let down = Point {
        tick: 3 * BEAT,
        value: -1.0,
        ..list[6]
    };
    e.move_points(of, &[down]).unwrap();
    let expected = [(0, 0.0), (BEAT, 0.1), (2 * BEAT, 0.2), (3 * BEAT, -1.0)];
    assert_eq!(curve(&e, of)[..4], expected);
    assert_eq!(curve(&e, of).len(), 5);
    check(&e);
}

#[test]
fn what_is_written_changes_nothing_outside_of_its_range() {
    let mut e = editor(0);
    let track = e.audio_track();
    let of = Automated::Pan(track);
    // On an empty curve, the fader comes from its place and goes back there.
    e.write_automation(of, BAR..2 * BAR, &[(BAR, 0.5), (BAR + BEAT, 1.0)], -0.2)
        .unwrap();
    let expected = [
        (BAR - 1, -0.2),
        (BAR, 0.5),
        (BAR + BEAT, 1.0),
        (2 * BAR, -0.2),
    ];
    assert_eq!(curve(&e, of), expected);
    e.delete_automation(&[of]).unwrap();

    e.add_points(of, &[(0, -1.0), (4 * BAR, 1.0), (8 * BAR, 0.0)])
        .unwrap();
    let before = e.project().curve(of).unwrap().clone();
    let drawn = [(3 * BAR, 0.9), (5 * BAR - 1, -0.9)];
    e.write_automation(of, 3 * BAR..5 * BAR, &drawn, 0.0)
        .unwrap();
    let after = e.project().curve(of).unwrap();
    for tick in (0..9 * BAR).step_by(BEAT as usize / 3) {
        let is_inside = (3 * BAR..5 * BAR).contains(&tick);
        let (old, new) = (before.at(tick as f64), after.at(tick as f64));
        assert!(is_inside || (old - new).abs() < 1e-9, "{tick}: {old} {new}");
    }
    assert_eq!(after.at(3.0 * BAR as f64), 0.9);
    assert!(after.at(4.0 * BAR as f64) < 0.1, "the old point is gone");

    // Nothing in it: the part is as straight as it can be.
    e.write_automation(of, 0..9 * BAR, &[], 0.3).unwrap();
    assert!(curve(&e, of).is_empty() || curve(&e, of) == [(9 * BAR, 0.0)]);
    assert!(e.write_automation(of, BAR..BAR, &[], 0.0).is_err());
    assert!(e.write_automation(of, 0..BAR, &[(BAR, 0.0)], 0.0).is_err());
    check(&e);
}

#[test]
fn redundant_points_go() {
    let mut e = editor(0);
    let of = Automated::Pan(e.audio_track());
    let points: Vec<_> = (0..=100)
        .map(|i| (i * 100, (i % 51) as f64 / 50.0))
        .collect();
    e.add_points(of, &points).unwrap();
    assert_eq!(e.thin_automation(&[of], 0.001).unwrap(), 97);
    let expected = [points[0], points[50], points[51], points[100]];
    assert_eq!(curve(&e, of), expected);
    assert_eq!(e.thin_automation(&[of], 0.001).unwrap(), 0);
    check(&e);
}

#[test]
fn both_automate_one_track_at_the_same_time() {
    let (mut band, track) = duo();
    let of = Automated::Volume(track);
    band.editors[0]
        .add_points(of, &[(0, 0.0), (BAR, -6.0)])
        .unwrap();
    band.sync_all();
    let points = band.editors[0].project().points(of);
    let first = Point {
        value: -3.0,
        ..points[0]
    };
    band.editors[0]
        .change_points(of, &[first], "Change")
        .unwrap();
    let second = Point {
        tick: 2 * BAR,
        ..points[1]
    };
    band.editors[1].move_points(of, &[second]).unwrap();
    band.editors[1].add_points(of, &[(3 * BAR, 2.0)]).unwrap();
    band.editors[1]
        .add_points(Automated::Pan(track), &[(0, 1.0)])
        .unwrap();
    band.sync_all();
    let expected = [(0, -3.0), (2 * BAR, -6.0), (3 * BAR, 2.0)];
    assert_eq!(curve(&band.editors[0], of), expected);

    // Anna deletes the point that Ben drags.
    let last = band.editors[0].project().points(of)[2];
    band.editors[0].delete_points(of, &[last.id]).unwrap();
    band.editors[1]
        .move_points(of, &moved(&[last], BAR))
        .unwrap();
    band.sync_all();
    assert_eq!(curve(&band.editors[1], of), expected[..2]);
}

#[test]
fn nobody_undoes_a_track_on_which_somebody_else_has_worked() {
    let (mut band, track) = duo();
    let of = Automated::Volume(track);
    band.editors[0].add_points(of, &[(0, 0.0)]).unwrap();
    band.sync_all();
    let point = band.editors[0].project().points(of)[0];
    band.editors[1]
        .change_points(
            of,
            &[Point {
                value: -9.0,
                ..point
            }],
            "Change",
        )
        .unwrap();
    band.sync_all();
    let error = band.editors[0].undo(UndoScope::Edits).unwrap_err();
    assert!(
        error.to_string().contains("Ben has changed the automation"),
        "{error}"
    );

    let mut band = duo().0;
    let track = band.editors[1].project().tracks_in_order()[0].id;
    band.editors[1]
        .add_points(Automated::Pan(track), &[(0, 0.5)])
        .unwrap();
    band.sync_all();
    assert!(band.editors[0].undo(UndoScope::Edits).is_err());
}

#[test]
fn a_track_can_ignore_its_curves_for_everybody() {
    let (mut band, track) = duo();
    let of = Automated::Volume(track);
    band.editors[0].add_points(of, &[(0, -6.0)]).unwrap();
    band.editors[0].ignore_automation(&[track], true).unwrap();
    band.sync_all();
    let project = band.editors[1].project();
    assert!(project.curve(of).is_some() && project.heard_curve(of).is_none());
    band.editors[1].ignore_automation(&[track], false).unwrap();
    band.sync_all();
    assert!(band.editors[0].project().heard_curve(of).is_some());
}

#[test]
fn a_duplicate_has_the_sends_and_curves_of_its_original() {
    let mut e = editor(0);
    let track = e.audio_track();
    let drums = e.group_into_bus(&[track], "Drums").unwrap();
    let (send, reverb) = e.add_send_to_new_bus(track, "Reverb").unwrap();
    e.set_send_level(send, -9.0).unwrap();
    let eq = e.add_slot(track, effect("EQ"), None, None).unwrap();
    e.turn_knobs(eq, &[(101, Some(80.0))]).unwrap();
    for of in [
        Automated::Volume(track),
        Automated::Level(send),
        Automated::Knob(eq, 101),
    ] {
        e.add_points(of, &[(0, 0.0), (BAR, 1.0)]).unwrap();
    }
    let copy = e.duplicate_track(track, |_| true).unwrap();
    let project = e.project();
    assert_eq!(output(&e, copy), drums);
    let sends = project.sends(copy);
    assert_eq!(
        (sends.len(), sends[0].to, sends[0].level_db),
        (1, reverb, -9.0)
    );
    let slot = &project.slots(copy)[0];
    assert_eq!(slot.knobs, project.slot(eq).unwrap().knobs);
    let copies = project.automated(copy);
    let expected = [
        Automated::Volume(copy),
        Automated::Level(sends[0].id),
        Automated::Knob(slot.id, 101),
    ];
    assert_eq!(copies, expected);
    for of in copies {
        assert_eq!(curve(&e, of), [(0, 0.0), (BAR, 1.0)]);
    }
    let e = &mut e;
    e.delete_automation(&[Automated::Volume(copy)]).unwrap();
    assert_eq!(
        curve(e, Automated::Volume(track)).len(),
        2,
        "each has its own"
    );
    check(e);
}

#[test]
fn built_in_knobs_and_plugin_parameters_have_distinct_addresses() {
    let mut e = editor(0);
    let track = e.audio_track();
    let slot: SlotId = e
        .add_slot(track, plugin("Comp", false), None, None)
        .unwrap();
    let error = e
        .add_points(Automated::Knob(slot, 1), &[(0, 0.0)])
        .unwrap_err();
    assert!(error.to_string().contains("VST3 parameter"), "{error}");
    let built_in = e.add_slot(track, effect("EQ"), None, None).unwrap();
    let error = e
        .add_points(Automated::Parameter(built_in, 1), &[(0, 0.0)])
        .unwrap_err();
    assert!(error.to_string().contains("built-in effect"), "{error}");
}

#[test]
fn going_back_also_restores_the_mixer() {
    let mut e = editor(0);
    let track = e.audio_track();
    let of = Automated::Volume(track);
    e.add_points(of, &[(0, -6.0)]).unwrap();
    let then = e.history().last().unwrap().id;
    let before = e.project().clone();
    e.set_volume(TrackId::OUTPUT, -20.0).unwrap();
    e.add_send_to_new_bus(track, "Reverb").unwrap();
    e.delete_automation(&[of]).unwrap();
    e.go_back_to(then).unwrap();
    assert_eq!(curve(&e, of), [(0, -6.0)]);
    assert_eq!(
        e.project().track(TrackId::OUTPUT),
        before.track(TrackId::OUTPUT)
    );
    assert!(e.project().buses().is_empty());
    check(&e);
}

#[test]
fn the_same_point_edits_work_on_an_effect_and_an_instrument() {
    for kind in [TrackKind::Audio, TrackKind::Instrument] {
        let mut e = editor(0);
        let track = e.add_track(kind, "", None).unwrap();
        let slot = e
            .add_slot(track, plugin("Echo", false), None, None)
            .unwrap();
        if kind == TrackKind::Instrument {
            e.add_midi_clip(track, 100, 100, "").unwrap();
            e.add_midi_clip(track, 300, 100, "").unwrap();
        }
        let of = Automated::Parameter(slot, u32::MAX);
        assert_eq!(of.motion(), crate::Motion::Straight);
        assert_eq!(of.value_at(of.height(0.625)), 0.625);
        assert_eq!(e.project().fixed_value(of), None);
        let original = [(110, 0.0), (120, 0.5), (130, 1.0), (320, 0.25)];
        let ids = e
            .add_points(of, &[(110, -1.0), (120, 0.5), (130, 2.0), (320, 0.25)])
            .unwrap();
        assert_eq!(e.project().automated(track), [of]);
        assert_eq!(curve(&e, of), original);
        e.undo(UndoScope::Edits).unwrap();
        assert!(e.project().curve(of).is_none());
        e.redo(UndoScope::Edits).unwrap();

        let undo = |e: &mut Editor| {
            check(e);
            e.undo(UndoScope::Edits).unwrap();
            assert_eq!(curve(e, of), original);
            check(e);
        };
        let changed = [Point {
            id: ids[0],
            tick: 125,
            value: 0.75,
        }];
        e.change_points(of, &changed, "Change").unwrap();
        assert_eq!(curve(&e, of)[1], (125, 0.75));
        undo(&mut e);
        assert_eq!(e.passed_points(of, &changed), [ids[1]].into());
        e.move_points(of, &changed).unwrap();
        assert_eq!(curve(&e, of), [(125, 0.75), (130, 1.0), (320, 0.25)]);
        undo(&mut e);
        e.delete_points(of, &[ids[0], ids[3]]).unwrap();
        assert_eq!(curve(&e, of), original[1..3]);
        undo(&mut e);
        assert_eq!(e.thin_automation(&[of], 0.001).unwrap(), 1);
        assert_eq!(curve(&e, of), [original[0], original[2], original[3]]);
        undo(&mut e);
        e.write_automation(of, 125..326, &[(125, 0.25), (325, 0.75)], 0.0)
            .unwrap();
        let written = e.project().curve(of).unwrap();
        assert_eq!(written.at(125.0), 0.25);
        assert_eq!(written.at(325.0), 0.75);
        if kind == TrackKind::Instrument {
            assert!((written.at(300.0) - 0.6875).abs() < 1e-6);
            assert!(curve(&e, of).iter().all(|(t, _)| !(200..300).contains(t)));
        }
        undo(&mut e);
        e.delete_automation(&[of]).unwrap();
        assert!(e.project().automated(track).is_empty());
        undo(&mut e);
        e.ignore_automation(&[track], true).unwrap();
        assert!(e.project().heard_curve(of).is_none());
        assert!(e.project().curve(of).is_some());
        undo(&mut e);
    }
}

#[test]
fn a_trimmed_loop_and_its_alias_show_the_same_events_but_play_every_pass() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let slot = e.project().instrument(track).unwrap().id;
    let of = Automated::Parameter(slot, 7);
    let clip = e.add_midi_clip(track, 100, 200, "").unwrap();
    let source = e.project().clip(clip).unwrap().source;
    e.add_points(of, &[(100, 0.0), (260, 1.0)]).unwrap();
    e.trim_left(&[(clip, 140)]).unwrap();
    e.trim_right(&[(clip, 220)]).unwrap();
    e.loop_clips(&[clip], crate::Loop::Until(380)).unwrap();
    assert!(e.project().points(of).is_empty());
    assert_eq!(e.project().curve(of).unwrap().at(220.0), 0.25);
    // A first point goes to the beginning of the region, also in a repeat.
    assert_eq!(e.project().curve_start(of, 310), 140);
    assert_eq!(e.project().curve_start(of, 90), 90);
    assert_eq!(e.project().curve_start(Automated::Volume(track), 310), 0);
    let id = e.add_points(of, &[(240, 0.75)]).unwrap()[0];
    let event = e.project().controls(source)[1];
    assert_eq!((event.tick, event.id.raw()), (160, id.raw()));
    let alias = e
        .copy_clips(
            &[crate::ClipTarget {
                clip,
                track,
                start: 500,
            }],
            true,
        )
        .unwrap()[0];
    assert_eq!(curve(&e, of), [(160, 0.75), (520, 0.75)]);
    assert!(e.project().points(of).iter().all(|p| p.id == id));
    let points = e.project().points(of);
    assert!(std::sync::Arc::ptr_eq(&points, &e.project().points(of)));
    assert_eq!(
        e.project().curve(of),
        e.project().performance(track).parameters.get(&event.kind)
    );
    let place = |tick| Point {
        tick,
        id,
        value: 0.5,
    };
    e.change_points(of, &[place(530)], "Edit Alias").unwrap();
    assert_eq!(curve(&e, of), [(170, 0.5), (530, 0.5)]);
    e.mute_clips(&[alias], true).unwrap();
    e.move_points(of, &[place(310)]).unwrap();
    assert_eq!(curve(&e, of), [(150, 0.5)]);
    e.move_points(of, &[place(450)]).unwrap();
    assert_eq!(curve(&e, of), [(219, 0.5)]);
    assert!(
        e.add_points(of, &[(180, 1.0), (450, 0.0)])
            .unwrap_err()
            .to_string()
            .contains("no region")
    );
    assert!(e.change_points(of, &[place(450)], "Gap").is_err());
    assert!(
        e.write_automation(of, 400..460, &[(450, 0.5)], 0.0)
            .is_err()
    );
    assert_eq!(curve(&e, of), [(219, 0.5)]);
    e.write_automation(of, 220..380, &[(220, 0.0), (300, 1.0)], 0.0)
        .unwrap();
    assert_eq!(e.project().curve(of).unwrap().at(140.0), 1.0);
    e.delete_automation(&[of]).unwrap();
    assert!(e.project().controls(source).is_empty());
    check(&e);
}

#[test]
fn locks_follow_the_notes_even_when_only_one_region_is_locked() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
    let slot = e
        .add_slot(track, plugin("Echo", false), None, None)
        .unwrap();
    let of = Automated::Parameter(slot, 17);
    let first = e.add_midi_clip(track, 0, 100, "").unwrap();
    e.add_midi_clip(track, 200, 100, "").unwrap();
    let id = e.add_points(of, &[(10, 1.0), (210, 0.0)]).unwrap()[0];
    let locked = e.synth_track("Keys");
    e.copy_clips(
        &[crate::ClipTarget {
            clip: first,
            track: locked,
            start: 0,
        }],
        true,
    )
    .unwrap();
    band.sync_all();
    let e = &mut band.editors[1];
    let point = Point {
        id,
        tick: 20,
        value: 0.5,
    };
    for result in [
        e.add_points(of, &[(15, 0.5)]).map(drop),
        e.delete_points(of, &[id]),
        e.move_points(of, &[point]),
        e.change_points(of, &[point], "Change"),
        e.thin_automation(&[of], 0.001).map(drop),
        e.write_automation(of, 0..100, &[(15, 0.5)], 0.0),
    ] {
        assert!(
            matches!(result, Err(EditError::Locked { .. })),
            "{result:?}"
        );
    }
    e.write_automation(of, 0..300, &[(10, 0.5), (210, 0.75)], 0.0)
        .unwrap();
    assert_eq!(e.project().curve(of).unwrap().at(10.0), 1.0);
    assert_eq!(e.project().curve(of).unwrap().at(210.0), 0.75);
    e.delete_automation(&[of]).unwrap();
    assert_eq!(curve(e, of), [(10, 1.0)]);
    band.sync_all();
}

#[test]
fn effect_points_follow_slot_copies_and_are_shared_independently_of_settings() {
    let (mut band, track) = duo();
    let e = &mut band.editors[0];
    let slot = e
        .add_slot(track, plugin("Echo", false), None, None)
        .unwrap();
    let of = Automated::Parameter(slot, 17);
    band.sync_all();
    for (i, e) in band.editors.iter_mut().enumerate() {
        e.add_points(of, &[(i as Ticks, i as f64)]).unwrap();
    }
    band.sync_all();
    let e = &mut band.editors[0];
    assert_eq!(curve(e, of), [(0, 0.0), (1, 1.0)]);
    let track_copy = e.duplicate_track(track, |_| true).unwrap();
    let copy = e.project().slots(track_copy)[0].id;
    let other = e.duplicate_slot(slot, TrackId::OUTPUT, 0).unwrap();
    for copied in [copy, other] {
        let lane = Automated::Parameter(copied, 17);
        assert_eq!(curve(e, lane), curve(e, of));
        assert_ne!(e.project().points(lane)[0].id, e.project().points(of)[0].id);
    }
    e.remove_slot(slot).unwrap();
    assert!(e.project().curve(of).is_none());
    e.undo(UndoScope::Everything).unwrap();
    assert_eq!(curve(e, of).len(), 2);
    band.sync_all();
}
