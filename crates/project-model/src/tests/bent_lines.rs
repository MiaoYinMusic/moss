//! Lines of automation that are bent: what is written down, and what it becomes when
//! several people and older versions of Moss work on it.

use std::path::Path;

use sha2::{Digest, Sha256};

use super::project_folder::Scratch;
use super::*;
use crate::{
    Automated, Bend, ChangeKind, ClipTarget, ControlKind, Curve, EditError, Field, NewControl,
    Point, UndoScope, Value, change::Write,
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

            // It leads to the next point, whichever that is.
            bend(&mut band.editors[0], of, 0, 0.5);
            let between = [(2 * BAR, of.value_at(0.3))];
            band.editors[1].add_points(of, &between).unwrap();
            meet(&mut band);
            assert_eq!(
                bends(&band.editors[1], of),
                (vec![0.5, 0.0, 0.0, 0.0], 0.725)
            );
            band.editors[1].undo(UndoScope::Edits).unwrap();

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

/// Automation that Moss has written goes with what it was written for. A line that
/// somebody has bent since is his.
#[test]
fn a_bent_guard_is_not_deleted_with_its_ride() {
    let mut e = editor(0);
    let of = Automated::Pan(e.audio_track());
    let ride = BAR..2 * BAR;
    e.write_automation(of, ride.clone(), &[(BAR, 20.0), (2 * BAR - 1, 20.0)], 0.0)
        .unwrap();
    let guard = |e: &Editor| {
        let points = e.project().points(of);
        assert_eq!(points[0].tick, BAR - 1);
        e.is_automation_guard(&points[0], &ride)
    };
    assert!(guard(&e));
    bend(&mut e, of, 0, 0.5);
    assert!(!guard(&e));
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
        points.push(height(last, 1.0));
        e.add_points(of, &points).unwrap();
    }
    lanes
}

/// What the files of the three plug-ins were made from.
fn recipes(e: &Editor) -> [String; 3] {
    let p = e.project();
    let tracks: Vec<_> = p.tracks_in_order().iter().map(|t| t.id).collect();
    let source = p.clips_on(tracks[0]).next().unwrap().source;
    let organ = p.recipe(source, tracks[0]).unwrap().full;
    let [echo, gate] = [tracks[1], tracks[2]].map(|track| {
        p.print_recipe(&p.passages(track)[0], &p.segments(track)[0])
            .unwrap()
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
