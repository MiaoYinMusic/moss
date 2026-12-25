//! The course under a region, at both sides of each cut and in between.

use super::*;
use crate::demo::SplitMix64;
use crate::{Automated, BuiltIn, ClipTarget, Curve, DragMode, Loop, Motion, UndoScope};

fn to(clip: ClipId, track: TrackId, start: Ticks) -> ClipTarget {
    ClipTarget { clip, track, start }
}

fn close(actual: f64, expected: f64, tick: f64) {
    assert!(
        (actual - expected).abs() < 1e-8,
        "at {tick}: {actual} vs {expected}"
    );
}

// Check short examples at every half tick. In long recordings include the
// whole tick and half a tick on either side of every edge.
fn times(end: Ticks, edges: impl Iterator<Item = Ticks>) -> impl Iterator<Item = f64> {
    let step = if end > BAR { 997 } else { 1 };
    let around = edges.flat_map(|t| [2 * t - 1, 2 * t, 2 * t + 1]);
    (0..=2 * end)
        .step_by(step)
        .chain(around)
        .filter(|&t| t >= 0)
        .map(|t| t as f64 / 2.)
}

/// Later placements cover earlier ones.
fn course(
    old: &Curve,
    now: &Curve,
    emptied: &[(Ticks, Ticks)],
    placed: &[(Ticks, Ticks, Ticks)],
    end: Ticks,
) {
    let edges = emptied
        .iter()
        .flat_map(|&(a, b)| [a, b])
        .chain(placed.iter().flat_map(|&(a, b, at)| [a, b, at, at + b - a]));
    for t in times(end, edges) {
        let mut want = old.at(t);
        for &(from, until) in emptied {
            if (from as f64..until as f64).contains(&t) {
                let right = old.at(until as f64);
                let left = if from == 0 {
                    right
                } else if old.motion() == Motion::Step {
                    old.at(from as f64 - 0.5)
                } else {
                    old.points()
                        .iter()
                        .find(|p| p.0 == from)
                        .map_or_else(|| old.at(from as f64), |p| p.1)
                };
                let share = (t - from as f64) / (until - from) as f64;
                want = old.motion().between(left, right, share);
            }
        }
        for &(from, until, at) in placed {
            if (at as f64..(at + until - from) as f64).contains(&t) {
                want = old.at(t + (from - at) as f64);
            }
        }
        close(now.at(t), want, t);
    }
}

fn ride(e: &mut Editor, track: TrackId) -> ClipId {
    let clip = e.add_midi_clip(track, 1000, 1000, "").unwrap();
    e.add_points(
        Automated::Volume(track),
        &[
            (1000, -6.),
            (1000, 0.),
            (1300, -30.),
            (2000, 0.),
            (2000, -6.),
        ],
    )
    .unwrap();
    clip
}

fn move_with(e: &mut Editor, targets: &[ClipTarget]) {
    let (_, skipped) = e
        .drag_regions_with_automation(targets, false, false, DragMode::Overlap, &|_, _| None)
        .unwrap();
    assert!(skipped.is_empty());
    check(e);
}

fn shift(start: Ticks) {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = ride(&mut e, track);
    let lane = Automated::Volume(track);
    let before = e.project().clone();
    move_with(&mut e, &[to(clip, track, start)]);
    course(
        before.curve(lane).unwrap(),
        e.project().curve(lane).unwrap(),
        &[(1000, 2000)],
        &[(1000, 2000, start)],
        3000,
    );
    let moved = before.points(lane)[2].id;
    assert!(
        e.project()
            .points(lane)
            .iter()
            .any(|p| p.id == moved && p.tick == start + 300)
    );
}

#[test]
fn a_move_onto_itself() {
    shift(1500);
    shift(500);
}

#[test]
fn a_move_by_one_tick() {
    shift(1001);
    shift(999);
}

#[test]
fn two_regions_swap() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let a = ride(&mut e, track);
    let b = e.add_midi_clip(track, 2000, 1000, "").unwrap();
    let lane = Automated::Volume(track);
    e.add_points(lane, &[(2450, -12.)]).unwrap();
    let old = e.project().clone();
    move_with(&mut e, &[to(a, track, 2000), to(b, track, 1000)]);
    course(
        old.curve(lane).unwrap(),
        e.project().curve(lane).unwrap(),
        &[],
        &[(1000, 2000, 2000), (2000, 3000, 1000)],
        4000,
    );
}

#[test]
fn regions_that_overlap() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let a = ride(&mut e, track);
    let b = e.add_midi_clip(track, 1100, 1300, "").unwrap();
    let c = e.add_midi_clip(track, 5000, 500, "").unwrap();
    let lane = Automated::Volume(track);
    e.add_points(lane, &[(2300, -20.), (5200, -3.)]).unwrap();
    let old = e.project().clone();
    move_with(
        &mut e,
        &[to(a, track, 3000), to(c, track, 5000), to(b, track, 3100)],
    );
    course(
        old.curve(lane).unwrap(),
        e.project().curve(lane).unwrap(),
        &[(1000, 2400)],
        &[(1000, 2400, 3000)],
        6000,
    );
    assert_eq!(old.points(lane).last(), e.project().points(lane).last());
}

fn eq() -> Device {
    Device::BuiltIn(BuiltIn {
        effect: 1,
        name: "EQ".into(),
    })
}

#[test]
fn what_goes_along() {
    let mut e = editor(0);
    let track = e.audio_track();
    let other = e.audio_track();
    let a = e.add_recording(track, two_bars(1), BAR, 0, "").unwrap();
    let b = e.add_recording(track, two_bars(2), 4 * BAR, 0, "").unwrap();
    let (send, _) = e.add_send_to_new_bus(track, "").unwrap();
    let slot = e.add_slot(track, eq(), None, None).unwrap();
    let fx = e
        .add_slot(track, plugin("Echo", false), None, None)
        .unwrap();
    let lanes = [
        Automated::Volume(track),
        Automated::Pan(track),
        Automated::Mute(track),
        Automated::Level(send),
        Automated::Knob(slot, 3),
        Automated::Parameter(fx, 4),
    ];
    for lane in lanes {
        let points = [(0, 0.1), (2 * BAR, 0.9), (7 * BAR, 0.9), (8 * BAR, 0.2)];
        e.add_points(lane, &points.map(|(t, h)| (t, lane.value_at(h))))
            .unwrap();
    }
    let untouched = Automated::Pan(other);
    e.add_points(untouched, &[(BAR, -1.), (2 * BAR, 1.)])
        .unwrap();
    e.add_points(Automated::Tempo, &[(BAR, 120.)]).unwrap();
    assert!(e.project().region_automation(&[b]).is_empty());
    let old = e.project().clone();
    let targets = [to(a, track, 8 * BAR), to(b, track, 11 * BAR)];
    let saved = old.region_automation(&[a, b]);
    assert!(saved.goes_along(&e, &targets, true, &|_, _| None));
    assert!(!saved.goes_along(&e, &[to(a, track, BAR), targets[1]], true, &|_, _| None));
    move_with(&mut e, &targets);
    for lane in lanes {
        course(
            old.curve(lane).unwrap(),
            e.project().curve(lane).unwrap(),
            &[(BAR, 3 * BAR), (4 * BAR, 6 * BAR)],
            &[(BAR, 3 * BAR, 8 * BAR), (4 * BAR, 6 * BAR, 11 * BAR)],
            14 * BAR,
        );
    }
    for lane in [untouched, Automated::Tempo] {
        assert_eq!(e.project().points(lane), old.points(lane));
    }
}

#[test]
fn the_old_place_joins_its_two_sides() {
    for start in [0, 1000] {
        let mut e = editor(0);
        let track = e.synth_track("Keys");
        let a = e.add_midi_clip(track, start, 1000, "").unwrap();
        let lanes = [
            Automated::Volume(track),
            Automated::Pan(track),
            Automated::Mute(track),
        ];
        for lane in lanes {
            let points = [
                (0, 0.1),
                (start + 300, 0.9),
                (start + 650, 0.3),
                (start + 1000, 0.8),
            ];
            e.add_points(lane, &points.map(|(t, h)| (t, lane.value_at(h))))
                .unwrap();
        }
        let before = e.project().clone();
        let saved = before.region_automation(&[a]);
        assert!(saved.goes_along(&e, &[], true, &|_, _| None));
        e.carry_automation(&saved, &[], true, &|_, _| None).unwrap();
        for lane in lanes {
            course(
                before.curve(lane).unwrap(),
                e.project().curve(lane).unwrap(),
                &[(start, start + 1000)],
                &[],
                3000,
            );
        }
    }
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let a = e.add_midi_clip(track, 0, 1000, "").unwrap();
    let lane = Automated::Pan(track);
    e.add_points(lane, &[(100, 0.), (800, 0.75)]).unwrap();
    let saved = e.project().region_automation(&[a]);
    e.carry_automation(&saved, &[], true, &|_, _| None).unwrap();
    assert_eq!(e.project().points(lane).len(), 1);
    assert_eq!(e.project().curve(lane).unwrap().at(0.), 0.75);
}

#[test]
fn loops_end_where_the_region_ends() {
    for stop in [5500, 8000] {
        let mut e = editor(0);
        let track = e.synth_track("Keys");
        let a = e.add_midi_clip(track, 1000, 250, "").unwrap();
        e.add_midi_clip(track, 3000, 250, "").unwrap();
        e.add_midi_clip(track, stop, 250, "").unwrap();
        e.loop_clips(&[a], Loop::UntilNext).unwrap();
        let lane = Automated::Pan(track);
        e.add_points(lane, &[(1200, -1.), (2600, 1.), (5100, 0.)])
            .unwrap();
        let old = e.project().clone();
        let (ids, _) = e
            .drag_regions_with_automation(
                &[to(a, track, 5000)],
                true,
                true,
                DragMode::NoOverlap,
                &|_, _| None,
            )
            .unwrap();
        assert_eq!(e.project().clip(ids[0]).unwrap().repeats_until, stop);
        course(
            old.curve(lane).unwrap(),
            e.project().curve(lane).unwrap(),
            &[],
            &[(1000, 3000.min(stop - 4000), 5000)],
            8500,
        );
    }
}

#[test]
fn another_track() {
    let mut e = editor(0);
    let a = e.audio_track();
    let b = e.audio_track();
    let clip = e.add_recording(a, two_bars(1), BAR, 0, "").unwrap();
    let (_, bus) = e.add_send_to_new_bus(a, "Return").unwrap();
    let send = e.add_send(a, bus).unwrap();
    e.add_send_to_new_bus(b, "Other").unwrap();
    let first = e.add_send(b, bus).unwrap();
    let second = e.add_send(b, bus).unwrap();
    e.set_send_level(second, -12.).unwrap();
    e.add_slot(a, eq(), None, None).unwrap();
    let src = e.add_slot(a, eq(), None, None).unwrap();
    let one = e.add_slot(b, eq(), None, None).unwrap();
    e.bypass_slot(one, true).unwrap();
    let two = e.add_slot(b, eq(), None, None).unwrap();
    let missing = e.add_slot(a, plugin("Delay", false), None, None).unwrap();
    let echo = e.add_slot(a, plugin("Echo", false), None, None).unwrap();
    let unknown = e.add_slot(b, plugin("Echo", false), None, None).unwrap();
    let stays = [
        Automated::Parameter(missing, 1),
        Automated::Parameter(echo, 2),
    ];
    let pairs = [
        (Automated::Level(send), Automated::Level(second), -12.),
        (Automated::Knob(src, 3), Automated::Knob(two, 3), 0.25),
    ];
    for lane in stays.into_iter().chain(pairs.map(|p| p.0)) {
        e.add_points(lane, &[(BAR, 0.), (2 * BAR, 0.9), (3 * BAR, 0.)])
            .unwrap();
    }
    let old = e.project().clone();
    let target = to(clip, b, 4 * BAR);
    let (_, skipped) = e
        .drag_regions_with_automation(&[target], false, false, DragMode::Overlap, &|_, lane| {
            (lane == Automated::Knob(two, 3)).then_some(0.25)
        })
        .unwrap();
    assert_eq!(skipped.len(), 2);
    for lane in stays {
        assert!(skipped.contains(&lane));
        assert_eq!(old.points(lane), e.project().points(lane));
    }
    for lane in [
        Automated::Level(first),
        Automated::Knob(one, 3),
        Automated::Parameter(unknown, 2),
    ] {
        assert!(e.project().points(lane).is_empty());
    }
    for (from, dest, fixed) in pairs {
        let was = old.curve(from).unwrap();
        course(
            was,
            e.project().curve(from).unwrap(),
            &[(BAR, 3 * BAR)],
            &[],
            7 * BAR,
        );
        let now = e.project().curve(dest).unwrap();
        for tick in times(7 * BAR, [4 * BAR, 6 * BAR].into_iter()) {
            let want = if ((4 * BAR) as f64..(6 * BAR) as f64).contains(&tick) {
                was.at(tick - (3 * BAR) as f64)
            } else {
                fixed
            };
            close(now.at(tick), want, tick);
        }
    }
}

#[test]
fn paste_keeps_the_send_if_it_still_goes_to_the_same_bus() {
    for retarget in [true, false] {
        let mut e = editor(0);
        let track = e.synth_track("Keys");
        let clip = e.add_midi_clip(track, 10, 10, "").unwrap();
        let (first, room) = e.add_send_to_new_bus(track, "Room").unwrap();
        let send = if retarget {
            first
        } else {
            e.add_send(track, room).unwrap()
        };
        let lane = Automated::Level(send);
        e.add_points(lane, &[(10, -18.), (15, -3.), (20, -18.)])
            .unwrap();
        let saved = e.project().region_automation(&[clip]);
        if retarget {
            let delay = e.add_track(TrackKind::Bus, "Delay", None).unwrap();
            e.set_send_target(send, delay).unwrap();
        } else {
            e.remove_send(first).unwrap();
        }
        let new = Automated::Level(e.add_send(track, room).unwrap());
        let copy = e.copy_clips(&[to(clip, track, 30)], false).unwrap()[0];
        let skipped = e
            .carry_automation(&saved, &[(clip, copy)], false, &|_, _| None)
            .unwrap();
        assert!(skipped.is_empty());
        let (receives, stays) = if retarget { (new, lane) } else { (lane, new) };
        close(e.project().curve(receives).unwrap().at(35.), -3., 35.);
        assert!(e.project().points(stays).iter().all(|p| p.tick <= 20));
    }
}

#[test]
fn rounds_cover_each_other() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let a = ride(&mut e, track);
    let old = e.project().clone();
    let saved = old.region_automation(&[a]);
    e.group("Repeat", |e| {
        let mut rounds = Vec::new();
        for start in [3000, 3400] {
            rounds.push(e.copy_clips(&[to(a, track, start)], false)?);
        }
        let placed = rounds.iter().map(|ids| (a, ids[0])).collect::<Vec<_>>();
        e.carry_automation(&saved, &placed, false, &|_, _| None)?;
        e.drop_rounds(&rounds, DragMode::NoOverlap)
    })
    .unwrap();
    let lane = Automated::Volume(track);
    course(
        old.curve(lane).unwrap(),
        e.project().curve(lane).unwrap(),
        &[],
        &[(1000, 2000, 3000), (1000, 2000, 3400)],
        5000,
    );
    for p in old.points(lane).iter() {
        assert!(e.project().points(lane).contains(p));
    }
}

#[test]
fn one_step_back_and_forth() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = ride(&mut e, track);
    let old = e.project().clone();
    let fields = live_fields(&e);
    move_with(&mut e, &[to(clip, track, 1500)]);
    let new = e.project().clone();
    assert_ne!(old.points, new.points);
    let moved = live_fields(&e);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.project(), &old);
    assert_eq!(live_fields(&e), fields);
    e.redo(UndoScope::Edits).unwrap();
    assert_eq!(e.project(), &new);
    assert_eq!(live_fields(&e), moved);
}

#[test]
fn cut_and_paste_twice() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let dest = e.synth_track("Bass");
    let a = ride(&mut e, track);
    let slot = e.add_slot(track, eq(), None, None).unwrap();
    let other = e.add_slot(dest, eq(), None, None).unwrap();
    let knob = Automated::Knob(slot, 1);
    e.add_points(knob, &[(1200, 0.5), (1700, 1.)]).unwrap();
    let old = e.project().clone();
    let saved = old.region_automation(&[a]);
    let volume = Automated::Volume(track);
    e.group("Cut", |e| {
        e.carry_automation(&saved, &[], true, &|_, _| None)?;
        e.delete_clips(&[a])
    })
    .unwrap();
    course(
        old.curve(volume).unwrap(),
        e.project().curve(volume).unwrap(),
        &[(1000, 2000)],
        &[],
        3000,
    );
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.project(), &old);
    e.redo(UndoScope::Edits).unwrap();
    e.delete_tracks(&[track]).unwrap();
    for start in [3000, 5000] {
        let before = e.project().clone();
        e.group("Paste", |e| {
            let id = e.add_midi_clip(dest, start, 1000, "")?;
            let skipped = e.carry_automation(&saved, &[(a, id)], false, &|_, _| Some(0.))?;
            assert!(skipped.is_empty());
            Ok(())
        })
        .unwrap();
        for (from, lane) in [
            (volume, Automated::Volume(dest)),
            (knob, Automated::Knob(other, 1)),
        ] {
            let now = e.project().curve(lane).unwrap();
            for half in 0..=14000 {
                let t = half as f64 / 2.;
                let want = if (start..start + 1000).contains(&(half / 2)) {
                    old.curve(from).unwrap().at(t - (start - 1000) as f64)
                } else {
                    before.curve(lane).map_or(0., |c| c.at(t))
                };
                close(now.at(t), want, t);
            }
        }
        let after = e.project().clone();
        e.undo(UndoScope::Edits).unwrap();
        assert_eq!(e.project().points, before.points);
        assert_eq!(e.project().clips().count(), before.clips().count());
        e.redo(UndoScope::Edits).unwrap();
        assert_eq!(e.project(), &after);
    }
}

#[test]
fn a_lane_with_one_value() {
    use crate::change::MixEdit;
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let other = e.synth_track("Bass");
    let a = e.add_midi_clip(track, 1000, 1000, "").unwrap();
    let lane = Automated::Pan(track);
    e.add_points(lane, &[(1400, 0.25)]).unwrap();
    let old = e.project().points(lane);
    let saved = e.project().region_automation(&[a]);
    let here = to(a, track, 3000);
    let there = to(a, other, 3000);
    assert!(!saved.goes_along(&e, &[here], true, &|_, _| None));
    assert!(!saved.goes_along(&e, &[], true, &|_, _| None));
    assert!(saved.goes_along(&e, &[there], false, &|_, _| None));
    move_with(&mut e, &[there]);
    let change = e.take_outgoing().pop().unwrap();
    assert!(change.mix_edits().any(|edit| {
        matches!(edit, MixEdit::Ride(of, span) if of == lane && span == (1000..2000))
    }));
    assert_eq!(old, e.project().points(lane));
    e.undo(UndoScope::Edits).unwrap();
    e.take_outgoing();
    move_with(&mut e, &[here]);
    assert_eq!(old, e.project().points(lane));
    assert!(e.take_outgoing()[0].mix_edits().next().is_none());
    let id = e.copy_clips(&[there], false).unwrap()[0];
    e.carry_automation(&saved, &[(a, id)], false, &|_, _| None)
        .unwrap();
    let now = e.project().curve(Automated::Pan(other)).unwrap();
    assert_eq!(now.at(2999.5), 0.);
    assert_eq!(now.at(3000.), 0.25);
    assert_eq!(now.at(3999.5), 0.25);
    assert_eq!(now.at(4000.), 0.);
    assert!(!saved.goes_along(&e, &[there], false, &|_, _| None));
    let before = e.project().clone();
    e.carry_automation(&saved, &[(a, id)], false, &|_, _| None)
        .unwrap();
    assert_eq!(e.project(), &before);
}

#[test]
fn nothing_moves_without_being_asked() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = ride(&mut e, track);
    let lane = Automated::Volume(track);
    let old = e.project().points(lane);
    e.move_clips(&[to(clip, track, 3000)]).unwrap();
    e.copy_clips(&[to(clip, track, 1000)], false).unwrap();
    e.drag_regions(&[to(clip, track, 1500)], false, false, DragMode::NoOverlap)
        .unwrap();
    assert_eq!(old, e.project().points(lane));
}

#[test]
fn random_regions_and_points() {
    let mut rng = SplitMix64(452);
    for _ in 0..48 {
        let mut e = editor(0);
        let track = e.synth_track("Keys");
        let lane =
            [Automated::Volume, Automated::Pan, Automated::Mute][rng.below(3) as usize](track);
        let mut points = vec![
            (0, lane.value_at(0.1)),
            (7, lane.value_at(0.6)),
            (100, lane.value_at(0.9)),
        ];
        for _ in 0..20 {
            points.push((
                rng.below(120) as Ticks,
                lane.value_at(rng.below(100) as f64 / 100.),
            ));
        }
        e.add_points(lane, &points).unwrap();
        let mut targets = Vec::new();
        let mut emptied = Vec::new();
        let mut placed = Vec::new();
        let by = rng.below(30) as Ticks + 1;
        for i in 0..4 {
            let from = 24 * i + rng.below(8) as Ticks;
            let until = from + 8 + rng.below(9) as Ticks;
            let clip = e.add_midi_clip(track, from, until - from, "").unwrap();
            targets.push(to(clip, track, from + by));
            emptied.push((from, until));
            placed.push((from, until, from + by));
        }
        let before = e.project().clone();
        move_with(&mut e, &targets);
        course(
            before.curve(lane).unwrap(),
            e.project().curve(lane).unwrap(),
            &emptied,
            &placed,
            150,
        );
        e.undo(UndoScope::Edits).unwrap();
        assert_eq!(before.points(lane), e.project().points(lane));
    }
}

#[test]
fn a_point_on_an_unchanged_line_stays_there() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let a = e.add_midi_clip(track, 1000, 1000, "").unwrap();
    let lane = Automated::Pan(track);
    e.add_points(lane, &[(0, -1.), (1500, 0.), (3000, 1.)])
        .unwrap();
    let old = e.project().clone();
    e.take_outgoing();
    move_with(&mut e, &[to(a, track, 4000)]);
    course(
        old.curve(lane).unwrap(),
        e.project().curve(lane).unwrap(),
        &[],
        &[(1000, 2000, 4000)],
        6000,
    );
    assert!(e.project().points(lane).contains(&old.points(lane)[1]));
    let change = e.take_outgoing().pop().unwrap();
    let rides = change
        .mix_edits()
        .filter_map(|edit| match edit {
            crate::change::MixEdit::Ride(of, span) => Some((of, span)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(rides, [(lane, 1000..2000), (lane, 4000..5000)]);
}

#[test]
fn instrument_parameters_already_travel_with_the_region() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = e.add_midi_clip(track, 1000, 1000, "").unwrap();
    let slot = e.project().instrument(track).unwrap().id;
    let lane = Automated::Parameter(slot, 4);
    e.add_points(lane, &[(1200, 0.25), (1700, 0.75)]).unwrap();
    assert!(e.project().region_automation(&[clip]).is_empty());
    let old = e.project().points(lane);
    move_with(&mut e, &[to(clip, track, 3000)]);
    assert_eq!(e.project().points(lane).len(), old.len());
    for (p, q) in old.iter().zip(e.project().points(lane).iter()) {
        assert_eq!((p.id, p.tick + 2000, p.value), (q.id, q.tick, q.value));
    }
}

#[test]
fn a_loop_takes_only_what_it_still_plays() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let a = e.add_midi_clip(track, 0, 250, "").unwrap();
    e.add_midi_clip(track, 2000, 250, "").unwrap();
    e.loop_clips(&[a], Loop::UntilNext).unwrap();
    let lane = Automated::Pan(track);
    e.add_points(lane, &[(500, 0.), (1250, 1.), (2000, 0.)])
        .unwrap();
    let target = to(a, track, 3000);
    let old = e.project().points(lane);
    e.drag_regions_with_automation(&[target], true, false, DragMode::Overlap, &|_, _| None)
        .unwrap();
    assert_eq!(old, e.project().points(lane));
}

#[test]
fn a_flat_copy_does_not_make_a_lane_at_the_standing_value() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let other = e.synth_track("Bass");
    let a = e.add_midi_clip(track, 0, 1000, "").unwrap();
    let lane = Automated::Pan(track);
    e.add_points(lane, &[(500, 0.)]).unwrap();
    let saved = e.project().region_automation(&[a]);
    let target = to(a, other, 3000);
    assert!(!saved.goes_along(&e, &[target], false, &|_, _| None));
    e.drag_regions_with_automation(&[target], true, false, DragMode::Overlap, &|_, _| None)
        .unwrap();
    assert!(e.project().curve(Automated::Pan(other)).is_none());
}

#[test]
fn a_recording_on_the_clipboard_can_play_for_fewer_beats() {
    let mut e = editor(0);
    let track = e.audio_track();
    e.add_points(Automated::Tempo, &[(4 * BAR, 60.)]).unwrap();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let lane = Automated::Pan(track);
    e.add_points(lane, &[(BAR, 0.), (BAR + BEAT, 1.), (2 * BAR, 0.)])
        .unwrap();
    let saved = e.project().region_automation(&[clip]);
    e.delete_clips(&[clip]).unwrap();
    let copy = e.add_recording(track, two_bars(1), 4 * BAR, 0, "").unwrap();
    assert_eq!(e.span(copy), (4 * BAR, 5 * BAR));
    let old = e.project().points(lane);
    e.carry_automation(&saved, &[(clip, copy)], false, &|_, _| None)
        .unwrap();
    assert_eq!(e.project().points(lane), old);
}

#[test]
fn a_copy_comes_back_to_where_its_region_was() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = ride(&mut e, track);
    let lane = Automated::Volume(track);
    let old = e.project().clone();
    let saved = old.region_automation(&[clip]);
    move_with(&mut e, &[to(clip, track, 5000)]);
    let id = e.add_midi_clip(track, 1000, 1000, "").unwrap();
    e.carry_automation(&saved, &[(clip, id)], false, &|_, _| None)
        .unwrap();
    course(
        old.curve(lane).unwrap(),
        e.project().curve(lane).unwrap(),
        &[],
        &[(1000, 2000, 5000)],
        7000,
    );
}

#[test]
fn regions_of_two_tracks_meet_on_one() {
    let mut e = editor(0);
    let [a, b, c] = ["Keys", "Bass", "Pad"].map(|name| e.synth_track(name));
    let [first, second] = [a, b].map(|track| ride(&mut e, track));
    let old = e.project().curve(Automated::Volume(a)).unwrap().clone();
    // The second one also covers the end of the first.
    move_with(&mut e, &[to(second, c, 4000), to(first, c, 4500)]);
    let now = e.project().curve(Automated::Volume(c)).unwrap();
    for (tick, from) in [(4300., 1300.), (4400.5, 1400.5), (4800., 1300.)] {
        close(now.at(tick), old.at(from), tick);
    }
    assert_eq!([now.at(3999.5), now.at(5500.)], [0., 0.]);
}

#[test]
fn copies_too_large_to_redo_leave_the_song_unchanged() {
    // Full-size session and time so seven copies exceed 4 MiB on redo.
    let mut e = Editor::with_session(person(0), 1 << 63, Clock::fixed(1 << 40));
    let track = e.synth_track("Keys");
    let clip = e.add_midi_clip(track, 0, BAR, "").unwrap();
    let points: Vec<_> = (0..10_000).map(|i| (i, (i % 2) as f64)).collect();
    e.add_points(Automated::Pan(track), &points).unwrap();
    let targets: Vec<_> = (100..107).map(|i| to(clip, track, i * BAR)).collect();
    let before = e.project().clone();
    e.take_outgoing();
    let mode = DragMode::Overlap;
    let result = e.drag_regions_with_automation(&targets, true, false, mode, &|_, _| None);
    assert!(matches!(
        result,
        Err(crate::EditError::Impossible(
            "This is too much automation to move at once. Choose fewer regions."
        ))
    ));
    assert_eq!(e.project(), &before);
    assert!(e.take_outgoing().is_empty());
    let copies = e.drag_regions(&targets, true, false, mode).unwrap();
    assert_eq!(copies.len(), targets.len());
}

/// What one can have after an evening with a controller. Nothing of this is
/// done while a region is dragged, only when it is dropped.
#[test]
fn ten_thousand_points_go_along_in_one_small_step() {
    for regions in [1, 500] {
        let mut e = editor(0);
        let track = e.synth_track("Keys");
        let length = 100_000 / regions;
        let clips: Vec<_> = (0..regions)
            .map(|i| {
                let start = BAR + i * (length + BEAT);
                (e.add_midi_clip(track, start, length, "").unwrap(), start)
            })
            .collect();
        let lane = Automated::Volume(track);
        let points: Vec<_> = clips
            .iter()
            .flat_map(|&(_, start)| (0..length / 10).map(move |i| start + 10 * i))
            .zip(0..)
            .map(|(tick, i)| (tick, lane.value_at(f64::from(i % 100) / 100.)))
            .collect();
        assert_eq!(points.len(), 10_000);
        e.add_points(lane, &points).unwrap();
        // In the middle of a region. One at a join can get another id.
        let point = e.project().points(lane)[5010];
        e.take_outgoing();
        let targets: Vec<_> = clips
            .iter()
            .map(|&(clip, start)| to(clip, track, start + 100 * BAR))
            .collect();
        let start = std::time::Instant::now();
        let (_, skipped) = e
            .drag_regions_with_automation(&targets, false, false, DragMode::Overlap, &|_, _| None)
            .unwrap();
        let time = start.elapsed();
        assert!(skipped.is_empty());
        check(&e);
        let changes = e.take_outgoing();
        assert_eq!(changes.len(), 1);
        let size = changes[0].to_bytes().len();
        println!("{regions} regions: drop time {time:?}, {size} bytes");
        assert!(size < 1 << 20, "{size} bytes of the 4 MiB for one step");
        let points = e.project().points(lane);
        let moved = points.iter().find(|p| p.id == point.id).unwrap();
        assert_eq!(moved.tick, point.tick + 100 * BAR);
    }
}

#[test]
fn a_ride_that_comes_back_lies_there_as_before() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = e.add_midi_clip(track, 1000, 1000, "").unwrap();
    let pan = Automated::Pan(track);
    let points = [(0, -1.), (1000, 0.), (1500, 1.), (2000, 0.)];
    e.add_points(pan, &points).unwrap();
    for start in [3000, 5000, 1000] {
        move_with(&mut e, &[to(clip, track, start)]);
    }
    let now = e.project().points(pan);
    let there = now.iter().filter(|p| p.tick <= 2000);
    let there: Vec<_> = there.map(|p| (p.tick, p.value)).collect();
    assert_eq!(there, points);
}

#[test]
fn an_emptied_place_leaves_no_slope_behind() {
    let mut e = editor(0);
    let [from, other] = ["Keys", "Bass"].map(|name| e.synth_track(name));
    let clip = e.add_midi_clip(from, 1000, 1000, "").unwrap();
    e.add_points(Automated::Pan(from), &[(1500, 1.)]).unwrap();
    let copy = [to(clip, other, 1000)];
    e.drag_regions_with_automation(&copy, true, false, DragMode::Overlap, &|_, _| None)
        .unwrap();
    let pan = Automated::Pan(other);
    assert_eq!(e.project().curve(pan).unwrap().at(1500.), 1.);
    let last = e.project().points(pan).last().unwrap().id;
    e.delete_automation_range(pan, 1000..2000, 0.).unwrap();
    // The point behind it belongs to the music that follows.
    assert_eq!(e.project().points(pan).last().unwrap().id, last);
    let curve = e.project().curve(pan).unwrap();
    for tick in [0., 1000., 1500., 1999.5, 2000., 3000.] {
        close(curve.at(tick), 0., tick);
    }
}
