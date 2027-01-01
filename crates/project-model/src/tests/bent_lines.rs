//! Lines of automation that are bent: what is written down, and what it becomes when
//! several people and older versions of Moss work on it.

use std::ops::Range;
use std::path::Path;

use sha2::{Digest, Sha256};

use super::project_folder::Scratch;
use super::*;
use crate::demo::SplitMix64;
use crate::{
    Automated, Bend, ChangeKind, ClipTarget, ControlKind, Curve, EditError, Field, Loop,
    NewControl, Point, UndoScope, Value, change::Write,
};

/// A fader on a track, and a plug-in parameter in a region that everybody may change.
/// Both have three points.
fn lanes(e: &mut Editor) -> [Automated; 2] {
    let audio = e.audio_track();
    let keys = e.add_track(TrackKind::Instrument, "", None).unwrap();
    let synth = Device::Instrument {
        number: 0,
        name: "Synth".into(),
    };
    e.add_slot(keys, synth, None, None).unwrap();
    let slot = e.add_slot(keys, plugin("Echo", false), None, None).unwrap();
    e.add_midi_clip(keys, 0, 8 * BAR, "Part").unwrap();
    let lanes = [Automated::Volume(audio), Automated::Parameter(slot, 42)];
    e.add_points(lanes[0], &[(0, -60.0), (4 * BAR, 0.0), (7 * BAR, -20.0)])
        .unwrap();
    e.add_points(lanes[1], &[(0, 0.0), (4 * BAR, 1.0), (7 * BAR, 0.5)])
        .unwrap();
    lanes
}

fn bend(e: &mut Editor, of: Automated, index: usize, bend: f64) {
    let point = Point {
        bend: Bend::new(bend).unwrap(),
        ..e.project().points(of)[index]
    };
    e.change_points(of, &[point], "Bend Automation").unwrap();
}

/// The bends of the points, and how far the first line has got after half of its time.
fn bends(e: &Editor, of: Automated) -> (Vec<f64>, f64) {
    let points = e.project().points(of);
    let height = |tick: Ticks| of.height(e.project().curve(of).unwrap().at(tick as f64));
    let (from, to) = (points[0].tick, points[1].tick);
    let half = (height((from + to) / 2) - height(from)) / (height(to) - height(from));
    let bends = points.iter().map(|p| p.bend.get()).collect();
    (bends, (half * 1e6).round() / 1e6)
}

fn last_writes(e: &Editor) -> &[Write] {
    &e.history.steps.last().unwrap().change.writes
}

/// These bytes are permanent. Versions 0.2.10 and 0.2.11 know this format and this kind of
/// value, and keep a field that they have never heard of.
#[test]
fn a_bend_is_one_number_beside_its_point() {
    let mut e = editor(0);
    for of in lanes(&mut e) {
        let straight = e.project().clone();
        let id = e.project().points(of)[0].id;
        bend(&mut e, of, 0, 0.5);
        assert_eq!(bends(&e, of), (vec![0.5, 0.0, 0.0], 0.725));
        assert_eq!(last_writes(&e).len(), 1);
        let bytes = e.history.steps.last().unwrap().change.to_bytes();
        assert_eq!(bytes[0], 2, "the format");
        assert_eq!(Change::from_bytes(&bytes).unwrap().writes[0].object, id.0);
        let end = [67, 9, 3, 0, 0, 0, 0, 0, 0, 0xe0, 0x3f, 0];
        assert!(bytes.ends_with(&end), "{bytes:02x?}");

        // The same again is no edit.
        let steps = e.history.steps.len();
        bend(&mut e, of, 0, 0.5);
        assert_eq!(e.history.steps.len(), steps);

        // Straight again is as if nobody had ever bent it.
        bend(&mut e, of, 0, 0.0);
        assert_eq!(last_writes(&e)[0].value, Value::Unset);
        assert_eq!(*e.project(), straight);
        check(&e);
    }
}

/// All the bytes of a song that nobody has bent a line in.
fn straight_song() -> Vec<Vec<u8>> {
    let mut e = editor(0);
    for of in lanes(&mut e) {
        let points = e.project().points(of);
        let later: Vec<_> = (points.iter().map(|p| Point {
            tick: p.tick + BEAT,
            ..*p
        }))
        .collect();
        e.change_points(of, &later, "Change").unwrap();
        e.move_points(of, &points).unwrap();
        e.write_automation(of, BAR..2 * BAR, &[(BAR, of.value_at(0.5))], 0.0)
            .unwrap();
        e.undo(UndoScope::Edits).unwrap();
    }
    let tracks: Vec<_> = (e.project().tracks_in_order().iter().map(|t| t.id)).collect();
    for track in tracks.into_iter().filter(|id| *id != TrackId::OUTPUT) {
        e.duplicate_track(track, |_| true).unwrap();
    }
    let clip = e.project().clips().next().unwrap().id;
    let right = e.split_clips(&[clip], 2 * BAR).unwrap()[0];
    e.make_independent(&[right]).unwrap();
    e.join_clips(&[clip, right]).unwrap();
    e.take_outgoing().iter().map(|c| c.to_bytes()).collect()
}

#[test]
fn songs_without_a_bend_are_written_as_before() {
    let bytes = straight_song().concat();
    // Made by 0.2.11.
    let before = "3c756acefc53c1b45ff4af875e86db4e0fbcd81cb20fbede9c52985a068adad3";
    assert_eq!(FileHash(Sha256::digest(bytes).into()).to_string(), before);
}

/// The real 0.2.10 and 0.2.11 have opened a song with bent lines, moved the left ends of
/// both, split the region and saved it under another name. So do not make these files again.
#[test]
fn an_older_moss_passes_on_the_bends_that_it_does_not_know() {
    for version in ["0.2.10", "0.2.11"] {
        let scratch = Scratch::new(&format!("bent-lines-{version}"));
        std::fs::create_dir(scratch.project()).unwrap();
        let old = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tests/fixtures");
        let old = Path::new(old).join(version).join("bent-lines.log");
        std::fs::copy(old, scratch.project().join("changes.log")).unwrap();
        let (e, repaired) = Editor::open(&scratch.project(), person(0)).unwrap();
        assert_eq!(repaired, None);
        check(&e);
        let [audio, keys] = [0, 1].map(|i| e.project().tracks_in_order()[i].id);
        let organ = e.project().instrument(keys).unwrap().id;
        assert_eq!(e.project().clips_on(keys).count(), 2);
        for of in [Automated::Volume(audio), Automated::Parameter(organ, 42)] {
            assert_eq!(e.project().points(of)[0].tick, BAR, "{version}");
            assert_eq!(bends(&e, of), (vec![0.5, -0.75, 0.0], 0.725), "{version}");
        }
    }
}

#[test]
fn a_number_that_is_no_bend_counts_as_straight_and_stays() {
    let mut e = editor(0);
    let mute = Automated::Mute(e.audio_track());
    e.add_points(mute, &[(0, 0.0), (BAR, 1.0)]).unwrap();
    let [fader, knob] = lanes(&mut e);
    let odd = [
        Value::Number(1.5),
        Value::Number(f64::NAN),
        Value::Integer(1),
        Value::Flag(true),
    ];
    let odd = [fader, knob].map(|of| odd.clone().map(|value| (of, value)));
    let odd = (odd.into_iter().flatten()).chain([(mute, Value::Number(0.5))]);
    for (i, (of, value)) in odd.enumerate() {
        let id = e.project().points(of)[0].id;
        e.edit(ChangeKind::Edit, "From a newer Moss", |e| {
            e.put(id, Field::LINE_BEND, value.clone());
            Ok(())
        })
        .unwrap();
        let point = e.project().points(of)[0];
        assert!(point.bend.is_straight(), "{of:?} {value:?}");
        let moved = Point {
            value: of.value_at([0.9, 0.1][i % 2]),
            ..point
        };
        e.change_points(of, &[moved], "Change").unwrap();
        assert_ne!(e.project().points(of)[0].value, point.value);
        // Compared as text, because nothing equals what is not a number.
        let kept = e.document().value(id.0, Field::LINE_BEND);
        assert_eq!(format!("{kept:?}"), format!("{value:?}"));
        check(&e);
    }
}

#[test]
fn what_switches_has_no_line_to_bend() {
    let mut e = editor(0);
    let mute = Automated::Mute(e.audio_track());
    let keys = e.synth_track("Organ");
    let clip = e.chords(keys, 0, BAR);
    let source = e.project().clip(clip).unwrap().source;
    let bend = Bend::new(0.5).unwrap();
    for of in [mute, Automated::Tempo] {
        e.add_points(of, &[(BAR, 90.0), (2 * BAR, 100.0)]).unwrap();
        let steps = e.history.steps.len();
        let point = Point {
            bend,
            ..e.project().points(of)[0]
        };
        let refused = e.change_points(of, &[point], "Bend Automation");
        assert!(matches!(refused, Err(EditError::WrongKind(_))));
        assert_eq!(e.history.steps.len(), steps);
    }
    let pedal = NewControl::new(0, ControlKind::Controller(64), 1.0);
    let id = e.add_controls(source, &[pedal]).unwrap()[0];
    assert!(
        e.add_controls(source, &[NewControl { bend, ..pedal }])
            .is_err()
    );
    let old = e.project().controls(source)[0];
    assert_eq!(old.id, id);
    let bent = crate::Control { bend, ..old };
    assert!(e.change_controls(source, &[bent], "Bend").is_err());
    assert_eq!(*e.project().controls(source), [old]);
}

/// Its ramps have a field and a shape of their own.
#[test]
fn the_ramps_of_the_tempo_stay_when_its_points_are_changed() {
    let mut e = editor(0);
    let bpm = |value| crate::Bpm::new(value).unwrap();
    e.write_tempo(&[(BAR, bpm(90.0), Some(0.5)), (5 * BAR, bpm(140.0), None)])
        .unwrap();
    let points = e.project().points(Automated::Tempo);
    let half = |e: &Editor| e.project().tempo().bpm_at(3.0 * BAR as f64).get();
    let before = half(&e);
    // A straight one would be at 115.
    assert!((before - 121.25).abs() < 1.0, "{before}");
    let later = Point {
        tick: 6 * BAR,
        ..points[1]
    };
    e.change_points(Automated::Tempo, &[points[0], later], "Change")
        .unwrap();
    assert!(half(&e) < before);
    e.change_points(Automated::Tempo, &points, "Change")
        .unwrap();
    assert_eq!(half(&e), before);
}

#[test]
fn a_bend_and_what_somebody_else_does_with_the_line_are_both_kept() {
    for first in [0, 1] {
        for lane in [0, 1] {
            let mut band = Band::new(2);
            let of = lanes(&mut band.editors[0])[lane];
            band.sync_all();
            let old = band.editors[1].project().points(of);
            let low = of.value_at(0.25);
            let meet = |band: &mut Band| {
                band.sync(first);
                band.sync(1 - first);
                band.sync_all();
            };

            // Anna bends the line while Ben moves its left end.
            bend(&mut band.editors[0], of, 0, -0.5);
            let moved = Point {
                tick: BAR,
                value: low,
                ..old[0]
            };
            band.editors[1].move_points(of, &[moved]).unwrap();
            meet(&mut band);
            let both = band.editors[0].project().points(of);
            assert_eq!((both[0].tick, both[0].bend.get()), (BAR, -0.5));
            assert_eq!(bends(&band.editors[0], of).1, 0.275);

            // Undo takes back the bend and not the move, and Redo brings it back.
            assert_eq!(
                band.editors[0].undo(UndoScope::Edits).unwrap(),
                "Bend Automation"
            );
            band.sync_all();
            let now = band.editors[1].project().points(of)[0];
            assert_eq!((now.tick, now.bend), (BAR, Bend::STRAIGHT));
            band.editors[0].redo(UndoScope::Edits).unwrap();
            band.sync_all();
            assert_eq!(band.editors[1].project().points(of), both);

            // A new point cuts the line as Ben knows it, and both he and Anna have bent its
            // left part then. The later one counts.
            bend(&mut band.editors[0], of, 0, 0.5);
            let between = [(2 * BAR, of.value_at(0.3))];
            band.editors[1].add_points(of, &between).unwrap();
            let cut = band.editors[1].project().points(of);
            assert!(cut[0].bend.get() < 0.0 && cut[1].bend.get() < 0.0);
            meet(&mut band);
            let both = band.editors[0].project().points(of);
            assert!([0.5, cut[0].bend.get()].contains(&both[0].bend.get()));
            assert_eq!(both[1], cut[1]);
            band.editors[1].undo(UndoScope::Edits).unwrap();
            band.sync_all();
            assert_eq!(band.editors[0].project().points(of).len(), 3);

            // With its left end the line is gone, and comes back with it.
            bend(&mut band.editors[0], of, 0, 1.0);
            band.editors[1].delete_points(of, &[old[0].id]).unwrap();
            meet(&mut band);
            assert_eq!(bends(&band.editors[0], of).0, [0.0, 0.0]);
            band.editors[1].undo(UndoScope::Edits).unwrap();
            band.sync_all();
            assert_eq!(bends(&band.editors[0], of), (vec![1.0, 0.0, 0.0], 0.95));
        }
    }
}

#[test]
fn copies_are_bent_and_a_cut_region_keeps_its_course() {
    let mut e = editor(0);
    let [fader, knob] = lanes(&mut e);
    for (of, index) in [(fader, 0), (fader, 1), (knob, 0), (knob, 1)] {
        bend(&mut e, of, index, [0.8, -0.6][index]);
    }
    let track = e.project().track_of(fader).unwrap();
    let copy = e.duplicate_track(track, |_| true).unwrap();
    let curves = [track, copy].map(|track| e.project().curve(Automated::Volume(track)).cloned());
    assert!(curves[0].is_some());
    assert_eq!(curves[0], curves[1]);

    let track = e.project().track_of(knob).unwrap();
    let clip = e.project().clips_on(track).next().unwrap().id;
    let at = |clip, start| ClipTarget { clip, track, start };
    let copy = e.copy_clips(&[at(clip, 20 * BAR)], false).unwrap()[0];
    let heights = |e: &Editor, start: Ticks| -> Vec<f64> {
        let curve: &Curve = e.project().curve(knob).unwrap();
        let ticks = (0..8 * BAR).step_by(BEAT as usize / 3);
        ticks.map(|tick| curve.at((start + tick) as f64)).collect()
    };
    let before = heights(&e, 0);
    assert_eq!(heights(&e, 20 * BAR), before);
    e.delete_clips(&[copy]).unwrap();

    // Three parts that are no neighbours any more, cut where the lines are bent.
    let cuts = [0, 2 * BAR + 96, 5 * BAR + 96, 8 * BAR];
    let middle = e.split_clips(&[clip], cuts[1]).unwrap()[0];
    let right = e.split_clips(&[middle], cuts[2]).unwrap()[0];
    e.move_clips(&[at(middle, cuts[1] + BAR), at(right, cuts[2] + 2 * BAR)])
        .unwrap();
    for part in 0..3 {
        let after = heights(&e, part as Ticks * BAR);
        let ticks = (0..8 * BAR).step_by(BEAT as usize / 3);
        for (tick, (before, after)) in ticks.zip(before.iter().zip(&after)) {
            if (cuts[part]..cuts[part + 1] - 1).contains(&tick) {
                assert!(
                    (before - after).abs() < 1e-12,
                    "{tick}: {before} and {after}"
                );
            }
        }
    }
}

#[test]
fn a_ride_during_a_ride_of_somebody_else_is_still_on_the_line() {
    let first = 2 * BAR;
    let end = 3 * BAR + BEAT;
    for lane in [0, 1] {
        for start in [first - BAR, first, first + BEAT] {
            let mut band = Band::new(2);
            let of = lanes(&mut band.editors[0])[lane];
            bend(&mut band.editors[0], of, 0, 0.5);
            band.sync_all();
            let original = band.editors[0].project().points(of);
            let old = band.editors[0].project().curve(of).unwrap().clone();
            let pass = band.editors[0].begin_automation();
            let value = of.value_at(0.6);
            band.editors[1]
                .write_automation(of, start..3 * BAR, &[(start, value)], 0.0)
                .unwrap();
            band.sync_all();
            let bens = band.editors[1].project().points(of);

            let anna = &mut band.editors[0];
            anna.write_ride_since(pass, of, &[(first, value), (end - 1, value)], 0.0, 1)
                .unwrap();
            let new = anna.project().curve(of).unwrap();
            let before = start.min(first) - 1;
            assert_eq!(new.points()[0].2, old.bend_at(0, before));
            for tick in [before / 2, before, first - 1, end, end + BEAT / 2] {
                let height = |curve: &Curve| of.height(curve.at(tick as f64));
                assert!(
                    (height(new) - height(&old)).abs() < 1e-6,
                    "{of:?} at {tick}"
                );
            }
            band.sync_all();
            band.editors[0].undo(UndoScope::Edits).unwrap();
            band.sync_all();
            assert_eq!(band.editors[0].project().points(of), bens);
            band.editors[1].undo(UndoScope::Edits).unwrap();
            band.sync_all();
            assert_eq!(band.editors[0].project().points(of), original);
        }
    }
}

#[test]
fn a_ride_uses_the_end_of_a_bent_line_even_if_the_other_ride_deleted_it() {
    for (lane, end) in [(0, 3 * BAR), (1, 4 * BAR)] {
        let mut band = Band::new(2);
        let of = lanes(&mut band.editors[0])[lane];
        bend(&mut band.editors[0], of, 0, 0.5);
        band.sync_all();
        let original = band.editors[0].project().points(of);
        let old = band.editors[0].project().curve(of).unwrap().clone();
        let pass = band.editors[0].begin_automation();
        let ben = &mut band.editors[1];
        ben.write_automation(
            of,
            2 * BAR..5 * BAR,
            &[(2 * BAR, of.value_at(0.4)), (5 * BAR - 1, of.value_at(0.7))],
            0.0,
        )
        .unwrap();
        ben.undo(UndoScope::Edits).unwrap();
        ben.redo(UndoScope::Edits).unwrap();
        band.sync_all();
        let bens = band.editors[1].project().points(of);
        assert!(!bens.iter().any(|point| point.id == original[1].id));

        let value = of.value_at(0.6);
        let anna = &mut band.editors[0];
        anna.write_automation_since(pass, of, BAR..end, &[(BAR, value), (end - 1, value)], 0.0)
            .unwrap();
        let new = anna.project().curve(of).unwrap();
        assert_eq!(new.points()[0].2, old.bend_at(0, BAR - 1));
        let height = |curve: &Curve, tick: Ticks| of.height(curve.at(tick as f64));
        for tick in [BAR / 2, BAR - 1, end] {
            assert!(
                (height(new, tick) - height(&old, tick)).abs() < 1e-6,
                "{of:?} at {tick}"
            );
        }
        assert!(
            !anna
                .project()
                .points(of)
                .iter()
                .any(|point| point.id == original[1].id)
        );
        band.sync_all();
        band.editors[0].undo(UndoScope::Edits).unwrap();
        band.sync_all();
        assert_eq!(band.editors[0].project().points(of), bens);
        band.editors[1].undo(UndoScope::Edits).unwrap();
        band.sync_all();
        assert_eq!(band.editors[0].project().points(of), original);
    }
}

#[test]
fn a_ride_inside_another_ride_returns_to_the_old_bent_line() {
    let mut band = Band::new(2);
    let [of, _] = lanes(&mut band.editors[0]);
    bend(&mut band.editors[0], of, 0, 0.5);
    band.sync_all();
    let old = band.editors[0].project().curve(of).unwrap().clone();
    let pass = band.editors[0].begin_automation();
    band.editors[1]
        .write_ride(of, &[(BAR, -12.0), (3 * BAR, -12.0)], 0.0, 1)
        .unwrap();
    band.sync_all();

    let anna = &mut band.editors[0];
    let end = 2 * BAR + BEAT;
    anna.write_ride_since(pass, of, &[(2 * BAR, -6.0), (end - 1, -6.0)], 0.0, 1)
        .unwrap();
    let new = anna.project().curve(of).unwrap();
    assert_eq!(new.points()[0].2, old.bend_at(0, BAR - 1));
    assert!((new.at(end as f64) - old.at(end as f64)).abs() < 1e-9);
    band.sync_all();
}

#[test]
fn a_ride_keeps_a_bend_that_undo_restored_with_a_point() {
    let mut band = Band::new(2);
    let [of, _] = lanes(&mut band.editors[0]);
    bend(&mut band.editors[0], of, 0, 0.5);
    band.sync_all();
    let ben = &mut band.editors[1];
    let middle = ben.project().points(of)[1].id;
    ben.group("Edit Automation", |ben| {
        bend(ben, of, 0, -0.5);
        ben.delete_points(of, &[middle])
    })
    .unwrap();
    band.sync_all();
    let pass = band.editors[0].begin_automation();
    band.editors[1].undo(UndoScope::Edits).unwrap();
    band.sync_all();

    let anna = &mut band.editors[0];
    let kept: Vec<_> = anna
        .project()
        .points(of)
        .iter()
        .copied()
        .filter(|point| point.id != middle)
        .collect();
    let old = Curve::of(of.motion(), &kept).unwrap();
    assert_eq!(old.points()[0].2.get(), 0.5);
    let end = 5 * BAR;
    anna.write_ride_since(pass, of, &[(BAR, -6.0), (end - 1, -6.0)], 0.0, 1)
        .unwrap();
    let new = anna.project().curve(of).unwrap();
    assert_eq!(new.points()[0].2, old.bend_at(0, BAR - 1));
    assert!((new.at(end as f64) - old.at(end as f64)).abs() < 1e-9);
    assert!(
        anna.project()
            .points(of)
            .iter()
            .any(|point| point.id == middle)
    );
    band.sync_all();
}

#[test]
fn undo_keeps_a_bend_with_the_ride_that_wrote_it() {
    for undone in [false, true] {
        let mut band = Band::new(2);
        let [of, _] = lanes(&mut band.editors[0]);
        bend(&mut band.editors[0], of, 0, 0.5);
        band.sync_all();
        let pass = band.editors[0].begin_automation();
        let ben = &mut band.editors[1];
        ben.write_automation(of, 2 * BAR..3 * BAR, &[(2 * BAR, -12.0)], 0.0)
            .unwrap();
        bend(ben, of, 0, -0.5);
        if undone {
            ben.undo(UndoScope::Edits).unwrap();
        }
        band.sync_all();

        let anna = &mut band.editors[0];
        let end = 3 * BAR + BEAT;
        anna.write_ride_since(pass, of, &[(BAR, -6.0), (end - 1, -6.0)], 0.0, 1)
            .unwrap();
        let new = anna.project().curve(of).unwrap();
        let bend = Bend::new(if undone { 0.5 } else { -0.5 }).unwrap();
        let old = Curve::bent(
            of.motion(),
            [(0, -60.0, bend), (4 * BAR, 0.0, Bend::STRAIGHT)],
        )
        .unwrap();
        assert_eq!(new.points()[0].2, old.bend_at(0, BAR - 1));
        assert!((new.at(end as f64) - old.at(end as f64)).abs() < 1e-9);
    }
}

#[test]
fn a_ride_ignores_a_point_whose_creation_was_undone() {
    let mut band = Band::new(3);
    let [of, _] = lanes(&mut band.editors[0]);
    let old = band.editors[0].project().curve(of).unwrap().clone();
    band.sync_all();
    let point = band.editors[1]
        .add_points(of, &[(2 * BAR + BEAT, -3.0)])
        .unwrap()[0];
    band.sync_all();
    let pass = band.editors[0].begin_automation();

    band.editors[1].undo(UndoScope::Edits).unwrap();
    let carla = &mut band.editors[2];
    carla.set_clock_correction(10);
    carla
        .write_automation(of, 2 * BAR..3 * BAR, &[(2 * BAR, -12.0)], 0.0)
        .unwrap();
    let cut = carla.history.steps.last().unwrap().change.id;
    band.sync_all();

    let anna = &mut band.editors[0];
    let deletion = anna.document().entry(point.0, Field::DELETED).unwrap();
    assert_eq!(deletion.stamp, cut);
    let end = 3 * BAR + BEAT;
    anna.write_ride_since(pass, of, &[(BAR, -6.0), (end - 1, -6.0)], 0.0, 1)
        .unwrap();
    let new = anna.project().curve(of).unwrap();
    assert!((new.at(end as f64) - old.at(end as f64)).abs() < 1e-9);
}

#[test]
fn a_ride_uses_a_point_when_the_other_deletion_was_undone() {
    let mut band = Band::new(3);
    let [of, _] = lanes(&mut band.editors[0]);
    let old = band.editors[0].project().curve(of).unwrap().clone();
    let point = band.editors[0].project().points(of)[1].id;
    band.sync_all();
    let pass = band.editors[0].begin_automation();

    let ben = &mut band.editors[1];
    ben.set_clock_correction(10);
    ben.delete_points(of, &[point]).unwrap();
    let carla = &mut band.editors[2];
    carla
        .write_automation(of, 3 * BAR..5 * BAR, &[(3 * BAR, -12.0)], 0.0)
        .unwrap();
    let cut = carla.history.steps.last().unwrap().change.id;
    band.sync(2);
    band.sync(1);
    band.editors[1].undo(UndoScope::Edits).unwrap();
    band.sync_all();

    let anna = &mut band.editors[0];
    let deletion = anna.document().entry(point.0, Field::DELETED).unwrap();
    assert_eq!(deletion.origin, cut);
    assert_eq!(deletion.value, Value::Flag(true));
    let end = 3 * BAR + BEAT;
    anna.write_ride_since(pass, of, &[(BAR, -6.0), (end - 1, -6.0)], 0.0, 1)
        .unwrap();
    let new = anna.project().curve(of).unwrap();
    assert!((new.at(end as f64) - old.at(end as f64)).abs() < 1e-9);
}

/// Automation that Moss has written goes with what it was written for. A line that
/// somebody has bent since is his.
/// Its last guard can have a bend from the start, because the line that the ride cuts goes on
/// from there.
#[test]
fn a_guard_is_only_deleted_with_its_ride_if_nobody_has_bent_it_since() {
    for was in [0.0, 0.5] {
        let mut e = editor(0);
        let [of, _] = lanes(&mut e);
        bend(&mut e, of, 0, was);
        let ride = BAR..2 * BAR;
        e.write_automation(of, ride.clone(), &[(BAR, 0.0), (2 * BAR - 1, 0.0)], 0.0)
            .unwrap();
        let guards = |e: &Editor| {
            let points = e.project().points(of);
            assert_eq!((points[1].tick, points[5].tick), (BAR - 1, 2 * BAR));
            [1, 5].map(|i| e.is_automation_guard(&points[i], &ride))
        };
        assert_eq!(guards(&e), [true, true]);
        let last = e.project().points(of)[5];
        assert_eq!(last.bend.is_straight(), was == 0.0);
        for i in [1, 5] {
            bend(&mut e, of, i, 0.75);
        }
        assert_eq!(guards(&e), [false, false]);
    }
}

/// Nobody sees or hears the bend of the last point. The hand that adds a point behind it sees
/// a straight line, too.
#[test]
fn a_new_line_behind_the_last_point_is_straight() {
    let mut e = editor(0);
    for of in lanes(&mut e) {
        bend(&mut e, of, 1, 0.5);
        let last = e.project().points(of)[2];
        e.delete_points(of, &[last.id]).unwrap();
        assert_eq!(bends(&e, of).0, [0.0, 0.5]);
        e.add_points(of, &[(last.tick + BEAT, last.value)]).unwrap();
        assert_eq!(bends(&e, of).0, [0.0; 3]);
        // What was there before is bent again.
        for _ in 0..2 {
            e.undo(UndoScope::Edits).unwrap();
        }
        assert_eq!(bends(&e, of).0, [0.0, 0.5, 0.0]);
        check(&e);
    }
}

/// The first of two points at one time has no line. A new course from there leaves it, and
/// then its old bend must not come out.
#[test]
fn a_new_course_from_a_jump_is_as_straight_as_it_was_drawn() {
    for first in [4 * BAR, 5 * BAR] {
        let mut e = editor(0);
        let [of, _] = lanes(&mut e);
        bend(&mut e, of, 1, 0.9);
        // As a click beside a point whose place snaps to it.
        e.add_points(of, &[(4 * BAR, 0.0)]).unwrap();
        assert_eq!(bends(&e, of).0, [0.0, 0.9, 0.9, 0.0]);
        let course = [first, 6 * BAR].map(|tick| (tick, -12.0));
        let incoming = e.project().points(of)[1].id;
        e.write_automation(of, 4 * BAR..7 * BAR, &course, 0.0)
            .unwrap();
        let points = e.project().points(of);
        assert!(points.iter().any(|p| p.id == incoming));
        assert!(points.iter().all(|p| p.bend.is_straight()), "{points:?}");
        check(&e);
        e.undo(UndoScope::Edits).unwrap();
        assert_eq!(bends(&e, of).0, [0.0, 0.9, 0.9, 0.0]);
    }
}

/// Ben joins two regions while Anna bends a line in one of them, or moves a point beside a
/// bent line. An older Moss joins them without any bends.
#[test]
fn an_edit_of_a_bent_line_gets_into_the_region_that_somebody_else_has_joined() {
    let ways = [(false, false), (true, false), (false, true)];
    for (is_older, is_half) in ways {
        for edit in 0..3 {
            let mut band = Band::new(2);
            let anna = &mut band.editors[0];
            let [_, of] = lanes(anna);
            let left = anna.project().clips().next().unwrap().id;
            let right = anna.split_clips(&[left], 5 * BAR).unwrap()[0];
            if !is_half {
                anna.make_independent(&[right]).unwrap();
            }
            bend(anna, of, 0, 0.5);
            band.sync_all();

            let anna = &mut band.editors[0];
            match edit {
                0 => bend(anna, of, 0, -0.5),
                1 => bend(anna, of, 0, 0.0),
                _ => {
                    let point = anna.project().points(of)[0];
                    let point = Point {
                        value: 0.25,
                        ..point
                    };
                    anna.change_points(of, &[point], "Change").unwrap();
                }
            }
            let course = |e: &Editor| heights(e, of, &[]);
            let expected = course(anna);
            band.editors[1].join_clips(&[left, right]).unwrap();
            band.sync(1);
            if is_older {
                let join = band.server.last_mut().unwrap();
                join.writes.retain(|w| w.field != Field::LINE_BEND);
                band.editors[1] = editor(1);
            }
            for who in [0, 1, 0, 1] {
                band.sync(who);
                assert_eq!(band.editors[who].settle_crossings().unwrap(), []);
            }
            band.sync_all();
            for e in &band.editors {
                assert_eq!(e.project().clips().count(), 1);
                for ((tick, now), (_, wanted)) in course(e).iter().zip(&expected) {
                    // A region stores its values in single precision.
                    let near = (0..2).all(|side| (now[side] - wanted[side]).abs() < 1e-6);
                    assert!(near, "older: {is_older}, edit {edit}, at {tick}: {now:?}");
                }
            }
        }
    }
}

/// Regions on a track that has nothing else, with bent lines of two knobs in them and around
/// them: halves of one region, some with gaps or over each other, some looped.
fn regions_with_bent_lines(e: &mut Editor, rng: &mut SplitMix64) -> ([Automated; 2], Vec<ClipId>) {
    let [_, knob] = lanes(e);
    let track = e.project().track_of(knob).unwrap();
    let gate = e
        .add_slot(track, plugin("Gate", false), None, None)
        .unwrap();
    let knobs = [knob, Automated::Parameter(gate, 7)];
    let first = e.project().clips_on(track).next().unwrap().id;
    e.delete_clips(&[first]).unwrap();
    let mut ids = Vec::new();
    let mut at = rng.below(6) as Ticks * BEAT;
    for _ in 0..2 + rng.below(3) {
        let length = (2 + rng.below(14) as Ticks) * BEAT / 2;
        let id = e.add_midi_clip(track, at, length, "").unwrap();
        let source = e.project().clip(id).unwrap().source;
        for of in knobs {
            let Automated::Parameter(slot, parameter) = of else {
                unreachable!()
            };
            let kind = e.project().parameter_kind(slot, parameter).unwrap();
            let new: Vec<_> = (0..rng.below(5))
                .map(|_| NewControl {
                    bend: Bend::new(rng.below(21) as f64 / 10.0 - 1.0).unwrap(),
                    // Also behind the end, where a line goes that the edge cuts.
                    ..NewControl::new(
                        rng.below(length as u64 + BAR as u64) as Ticks,
                        kind,
                        rng.below(101) as f32 / 100.0,
                    )
                })
                .collect();
            e.add_controls(source, &new).unwrap();
        }
        ids.push(id);
        match rng.below(5) {
            0 => ids.extend(e.split_clips(&[id], at + length / 2 + 77).unwrap()),
            1 => e.trim_left(&[(id, at + 77)]).unwrap(),
            2 => {
                let until = Loop::Until(at + 2 * length + 77);
                e.loop_clips(&[id], until).unwrap();
            }
            _ => {}
        }
        // To the next bar and further, or into this one.
        at += length + (rng.below(4) as Ticks - 1) * BEAT;
    }
    (knobs, ids)
}

#[test]
fn a_join_plays_the_bent_lines_of_its_regions() {
    for seed in 0..300 {
        let mut e = editor(0);
        let (knobs, ids) = regions_with_bent_lines(&mut e, &mut SplitMix64(seed));
        let project = e.project();
        let clips = ids.iter().map(|&id| project.clip(id).unwrap());
        let edges = clips.flat_map(|c| [c.start - 1, c.start, c.end() - 1, c.repeats_until]);
        let edges: Vec<_> = edges.filter(|tick| *tick >= 0).collect();
        let course = |e: &Editor| {
            let heard = knobs.iter().filter(|of| e.project().curve(**of).is_some());
            heard.map(|of| heights(e, *of, &edges)).collect::<Vec<_>>()
        };
        let (before, old) = (project.clone(), course(&e));
        assert!(e.joins_at_once(&ids).unwrap());
        assert!(*e.project() == before, "seed {seed}");
        let joined = e.join_clips(&ids).unwrap();
        check(&e);
        let after = e.project().clone();
        assert_eq!(after.clips().map(|c| c.id).collect::<Vec<_>>(), [joined]);
        let new = course(&e);
        assert_eq!(old.len(), new.len(), "seed {seed}");
        for (old, new) in old.iter().flatten().zip(new.iter().flatten()) {
            // Regions store 32 bits.
            let near = (0..2).all(|side| (old.1[side] - new.1[side]).abs() < 1e-6);
            assert!(near, "seed {seed}: {old:?} became {new:?}");
        }
        e.undo(UndoScope::Edits).unwrap();
        assert!(e.project().clips().eq(before.clips()) && course(&e) == old);
        e.redo(UndoScope::Edits).unwrap();
        assert!(e.project().clips().eq(after.clips()) && course(&e) == new);
    }
}

/// The takes have the automation of the region that they were played into.
#[test]
fn a_merged_folder_of_notes_keeps_its_bent_lines() {
    for choice in 0..3 {
        let mut e = editor(0);
        let [_, of] = lanes(&mut e);
        bend(&mut e, of, 0, 0.8);
        bend(&mut e, of, 1, -0.6);
        let clip = e.project().clips().next().unwrap().id;
        let track = e.project().clip(clip).unwrap().track;
        e.rename_clips(&[clip], "Verse").unwrap();
        let old = heights(&e, of, &[]);
        let takes = [60, 62].map(|key| crate::NewMidiTake {
            start: BAR,
            end: 2 * BAR,
            notes: vec![note(BAR, BEAT, key)],
            ..Default::default()
        });
        e.record_midi_takes(track, Some(clip), &takes, Some(1))
            .unwrap();
        let folder = e.project().takes_of(e.project().clip(clip).unwrap());
        let take = folder.unwrap().takes[choice].id;
        e.choose_take(clip, crate::Choice::Take(take)).unwrap();
        assert_eq!(heights(&e, of, &[]), old);
        let before = e.project().clone();
        e.preview(|e| e.merge_takes(clip).map(drop)).unwrap();
        assert!(*e.project() == before);
        assert_eq!(e.merge_takes(clip).unwrap(), clip);
        let merged = e.project().clip(clip).unwrap();
        assert!(merged.chosen.is_none() && merged.name == "Verse");
        assert_eq!(heights(&e, of, &[]), old);
        check(&e);
        assert_eq!(e.undo(UndoScope::Edits).unwrap(), "Flatten and Merge");
        assert!(*e.project() == before);
    }
}

/// An agent can bend a line and join in one request. Trying the join first takes back only
/// what it has written itself.
#[test]
fn a_trial_inside_an_edit_leaves_the_line_that_the_edit_has_bent() {
    let mut e = editor(0);
    let [of, _] = lanes(&mut e);
    let audio = e.project().track_of(of).unwrap();
    let left = e.add_recording(audio, two_bars(1), 0, 0, "").unwrap();
    let right = e.split_clips(&[left], BAR).unwrap()[0];
    let ids = [left, right];
    bend(&mut e, of, 0, 0.25);
    e.group("Edit", |e| {
        bend(e, of, 0, 0.5);
        assert!(e.joins_at_once(&ids)?);
        assert_eq!(bends(e, of).0, [0.5, 0.0, 0.0]);
        e.preview(|e| {
            bend(e, of, 0, -1.0);
            e.join_clips(&ids).map(drop)
        })?;
        assert_eq!(bends(e, of).0, [0.5, 0.0, 0.0]);
        e.join_clips(&ids).map(drop)
    })
    .unwrap();
    check(&e);
    assert_eq!(bends(&e, of).0, [0.5, 0.0, 0.0]);
    let bent = last_writes(&e)
        .iter()
        .filter(|w| w.field == Field::LINE_BEND);
    assert_eq!(bent.count(), 1);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(bends(&e, of).0, [0.25, 0.0, 0.0]);
    assert_eq!(e.project().clips_on(audio).count(), 2);
}

/// Anna has undone her join before she hears that Ben has bent a line in one of the regions.
/// Redo must not hide what he did.
#[test]
fn a_join_is_not_redone_without_a_line_that_was_bent_since() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let [_, of] = lanes(anna);
    let left = anna.project().clips().next().unwrap().id;
    let right = anna.split_clips(&[left], 5 * BAR).unwrap()[0];
    anna.make_independent(&[right]).unwrap();
    band.sync_all();
    band.editors[0].set_clock_correction(60_000);
    bend(&mut band.editors[1], of, 0, 0.5);
    band.editors[0].join_clips(&[left, right]).unwrap();
    band.editors[0].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    let expected = heights(&band.editors[1], of, &[]);
    assert_eq!(heights(&band.editors[0], of, &[]), expected);
    let redone = band.editors[0].redo(UndoScope::Edits);
    assert!(
        matches!(redone, Err(EditError::UndoBlocked { .. })),
        "{redone:?}"
    );
    assert_eq!(heights(&band.editors[0], of, &[]), expected);
}

/// An instrument with a parameter in its region, a plug-in with one on its track, and a
/// plug-in that hears another track through a bus, whose fader moves. All lines are straight.
fn rendered_song(e: &mut Editor) -> [Automated; 3] {
    let keys = e.synth_track("Organ");
    e.chords(keys, 0, 2 * BAR);
    let [voice, ducked, key] = [1, 2, 3].map(|file| {
        let track = e.audio_track();
        e.add_recording(track, two_bars(file), 0, 0, "").unwrap();
        track
    });
    let [echo, gate] = [(voice, "Echo"), (ducked, "Gate")]
        .map(|(track, name)| e.add_slot(track, plugin(name, false), None, None).unwrap());
    let bus = e.add_track(TrackKind::Bus, "", None).unwrap();
    e.set_output(&[key], bus).unwrap();
    e.set_side_chain(&[gate], Some(bus)).unwrap();
    let organ = e.project().instrument(keys).unwrap().id;
    let lanes = [
        Automated::Parameter(organ, 42),
        Automated::Parameter(echo, 7),
        Automated::Volume(key),
    ];
    for of in lanes {
        let height = |tick, height| (tick, of.value_at(height));
        // With a jump, and on the tracks a line that goes on after the end of the music.
        let last = [2 * BAR - 1, 3 * BAR][usize::from(of != lanes[0])];
        let mut points = vec![height(0, 0.25), height(BAR, 0.75), height(BAR, 0.5)];
        if of == lanes[2] {
            // As on a Mac. The logarithm of other systems can end in another digit.
            points[0].1 = -23.16724984190499;
        }
        points.push(height(last, 1.0));
        e.add_points(of, &points).unwrap();
    }
    lanes
}

/// Two people can have put it there.
#[test]
fn of_two_equal_points_the_one_that_bends_the_line_stays() {
    let mut e = editor(0);
    for of in lanes(&mut e) {
        e.delete_automation(&[of]).unwrap();
        let places = [(0, 0.2), (BAR, 0.2), (BAR, 0.2), (2 * BAR, 0.8)];
        let places = places.map(|(tick, height)| (tick, of.value_at(height)));
        e.add_points(of, &places).unwrap();
        bend(&mut e, of, 2, 0.8);
        let at = |e: &Editor| e.project().curve(of).unwrap().at(1.5 * BAR as f64);
        let before = at(&e);
        assert!(e.thin_automation(&[of], 0.0).unwrap() > 0);
        assert_eq!(at(&e), before);
    }
}

/// Another edit can have changed it at the same time, and a synth has to get the choice
/// of a parameter before its value.
#[test]
fn of_equal_points_without_a_bend_the_first_stays() {
    let mut e = editor(0);
    for of in lanes(&mut e) {
        e.delete_automation(&[of]).unwrap();
        let places = [(0, 0.2), (BAR, 0.8), (BAR, 0.8), (2 * BAR, 0.2)];
        let places = places.map(|(tick, height)| (tick, of.value_at(height)));
        e.add_points(of, &places).unwrap();
        let mut points = e.project().points(of).to_vec();
        assert_eq!(e.thin_automation(&[of], 0.0).unwrap(), 1);
        points.remove(2);
        assert_eq!(*e.project().points(of), points);
    }

    let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
    let clip = e.add_midi_clip(track, 0, BAR, "Pitch range").unwrap();
    let source = e.project().clip(clip).unwrap().source;
    let events = [(101, 0.0), (100, 0.0), (6, 0.1), (101, 0.0)];
    let events = events.map(|(it, amount)| NewControl::new(0, ControlKind::Controller(it), amount));
    e.add_controls(source, &events).unwrap();
    let choice = ControlKind::Controller(101);
    assert_eq!(e.thin_controls(source, choice, 0.0).unwrap(), 1);
    let left = e.project().controls(source);
    let kinds: Vec<_> = left.iter().map(|c| c.kind).collect();
    assert_eq!(kinds, [101, 100, 6].map(ControlKind::Controller));
}

/// What the files of the three plug-ins are kept under. The curves move on behind the regions, and
/// that is not in it.
fn recipes(e: &Editor) -> [String; 3] {
    let p = e.project();
    let tracks: Vec<_> = p.tracks_in_order().iter().map(|t| t.id).collect();
    let source = p.clips_on(tracks[0]).next().unwrap().source;
    let organ = p.recipe(source, tracks[0]).unwrap().full;
    let jobs = p.print_jobs(e.me(), |_| true, |_| true, |_, _| false);
    let [echo, gate] = [tracks[1], tracks[2]].map(|track| {
        let mut jobs = jobs.iter().filter(|job| job.passage.track == track);
        jobs.next().unwrap().key.recipe
    });
    [organ, echo, gate].map(|recipe| FileHash(recipe).to_string())
}

#[test]
fn a_bend_changes_what_a_file_is_made_from_and_straight_lines_keep_it() {
    let mut e = editor(0);
    let lanes = rendered_song(&mut e);
    // Made by 0.2.11.
    let straight = [
        "a20935458901dfd62f4e3669d7b6ee9743aca14e25653251f0ec58c1be9f4c2a",
        "bc9c8da2b5a64691f03852601196c375c95b2d0ee402aa184508b3a0dfbd6d76",
        "6a94e6004cc1e0a2f01e1f201b18668caed22eed6e3813e357f5c3e78285cd5e",
    ];
    assert_eq!(recipes(&e), straight);
    for (i, of) in lanes.into_iter().enumerate() {
        let mut seen = std::collections::BTreeSet::from([straight[i].to_owned()]);
        for (index, by) in [(0, 0.5), (0, -0.5), (0, 0.0), (2, 0.5)] {
            bend(&mut e, of, index, by);
            let now = recipes(&e);
            assert_eq!(seen.insert(now[i].clone()), by != 0.0, "{of:?} {by}");
            let others = (0..3).filter(|other| *other != i);
            others.for_each(|other| assert_eq!(now[other], straight[other]));
        }
        bend(&mut e, of, 2, 0.0);
        assert_eq!(recipes(&e), straight);
    }
}

/// How far up a curve is at each 240th tick of eight bars, and before and after each of
/// these times.
fn heights(e: &Editor, of: Automated, edges: &[Ticks]) -> Vec<(Ticks, [f64; 2])> {
    let curve = e.project().curve(of).unwrap();
    let ticks = (0..8 * BAR).step_by(240).chain(edges.iter().copied());
    let height = |value| of.height(value);
    let at = |tick| [curve.before(tick), curve.at(tick as f64)].map(height);
    ticks.map(|tick| (tick, at(tick))).collect()
}

/// An edit between two times, and the part in which it may change what is heard.
type Edit = fn(&mut Editor, Automated, Range<Ticks>) -> Result<Range<Ticks>, EditError>;

const EDITS: [(&str, Edit); 9] = [
    ("points on the lines", |e, of, r| {
        let curve = e.project().curve(of).unwrap().clone();
        let ticks = [r.start, r.start + 1, (r.start + r.end) / 2, r.end];
        e.add_points(of, &ticks.map(|tick| (tick, curve.at(tick as f64))))?;
        Ok(0..0)
    }),
    ("a point at the playhead", |e, of, r| {
        let here = e.project().curve(of).unwrap().at(r.start as f64);
        e.write_automation_point(of, r.start, here)?;
        Ok(0..0)
    }),
    ("a course", |e, of, r| {
        let drawn =
            [(r.start, 0.9), ((r.start + r.end) / 2, 0.2)].map(|(t, h)| (t, of.value_at(h)));
        e.write_automation(of, r.clone(), &drawn, 0.0)?;
        Ok(r)
    }),
    ("a course that starts later", |e, of, r| {
        let drawn = [((r.start + r.end) / 2, of.value_at(0.9))];
        e.write_automation(of, r.clone(), &drawn, 0.0)?;
        Ok(r)
    }),
    ("a course that holds", |e, of, r| {
        let points = e.project().points(of);
        let next = points.iter().find(|p| p.tick > r.end).map(|p| p.tick);
        let point = (r.start, of.value_at(0.3), Bend::STRAIGHT);
        e.write_lines(of, r.clone(), &[point], 0.0, true)?;
        Ok(r.start..next.unwrap_or(8 * BAR))
    }),
    ("a ride", |e, of, r| {
        let ride = [(r.start, of.value_at(0.9)), (r.end, of.value_at(0.7))];
        e.write_ride(of, &ride, 0.0, 480)?;
        Ok(r.start..r.end + 480)
    }),
    ("a range that goes", |e, of, r| {
        match e.delete_automation_range(of, r.clone(), 0.0)? {
            0 => Ok(0..0),
            _ => Ok(r),
        }
    }),
    ("fewer points", |e, of, _| {
        e.thin_automation(&[of], 0.0)?;
        Ok(0..0)
    }),
    ("fewer points after a course", |e, of, r| {
        // Those in the middle lie on straight lines.
        let height = |i| of.value_at(0.2 + 0.1 * i as f64);
        let drawn: Vec<_> = (0..5).map(|i| (r.start + 48 * i, height(i))).collect();
        e.write_automation(of, r.clone(), &drawn, 0.0)?;
        assert!(e.thin_automation(&[of], 1e-6)? >= 3);
        Ok(r)
    }),
];

#[test]
fn edits_keep_the_course_of_the_lines_around_them() {
    for seed in 0..40 {
        let mut rng = SplitMix64(seed);
        let mut height = || (1 + rng.below(9)) as f64 / 10.0;
        let ticks = [0, 1, 2, 3, 3, 5, 7].map(|i| i * BAR + 77);
        let points = ticks.map(|tick| (tick, height(), height() * 2.0 - 1.0));
        let mut time = || 4 * BEAT + rng.below(24 * BEAT as u64) as Ticks;
        let (a, b) = (time(), time());
        let range = a.min(b)..a.max(b) + 480;
        for lane in [0, 1] {
            for (name, edit) in EDITS {
                let mut e = editor(0);
                let of = lanes(&mut e)[lane];
                e.delete_automation(&[of]).unwrap();
                let places = points.map(|(tick, height, _)| (tick, of.value_at(height)));
                e.add_points(of, &places).unwrap();
                let mut bent = e.project().points(of).to_vec();
                for (i, (point, (.., by))) in bent.iter_mut().zip(points).enumerate() {
                    // Every second song has straight lines among them.
                    let is_bent = seed % 2 == 0 || i % 2 == 0;
                    point.bend = Bend::new(by).filter(|_| is_bent).unwrap_or_default();
                }
                e.change_points(of, &bent, "Bend").unwrap();

                let case = format!("{name}, lane {lane}, seed {seed}, {range:?}");
                let before = e.project().clone();
                let edges = [range.start - 1, range.start, range.end, 3 * BAR + 77];
                let old = heights(&e, of, &edges);
                // Only tried, it leaves nothing behind and shows what the edit will do.
                let (document, steps) = (e.document().clone(), e.history.steps.len());
                e.take_dirty();
                e.take_outgoing();
                let tried = e.preview(|e| edit(e, of, range.clone()).map(drop));
                assert!(*e.project() == before, "{case}");
                assert!(*e.document() == document, "{case}");
                assert_eq!(e.history.steps.len(), steps);
                assert!(e.take_dirty().is_empty() && e.take_outgoing().is_empty());
                let changed = e.group("Edit", |e| edit(e, of, range.clone()));
                let changed = changed.expect(&case);
                assert!(tried.expect(&case).0 == *e.project(), "{case}");
                check(&e);
                // Regions store 32 bits.
                let most = [1e-9, 1e-6][lane];
                for ((tick, old), (_, new)) in old.iter().zip(heights(&e, of, &edges)) {
                    let sides = [
                        *tick < changed.start || *tick > changed.end,
                        !changed.contains(tick),
                    ];
                    for (side, stays) in sides.into_iter().enumerate() {
                        let (old, new) = (old[side], new[side]);
                        assert!(
                            !stays || (old - new).abs() < most,
                            "{case}: {old} became {new} at {tick}, side {side}"
                        );
                    }
                }
                if *e.project() != before {
                    e.undo(UndoScope::Edits).unwrap();
                    assert!(*e.project() == before, "{case}");
                } else {
                    assert!(
                        ["a range that goes", "fewer points"].contains(&name),
                        "{case}"
                    );
                }
            }
        }
    }
}
