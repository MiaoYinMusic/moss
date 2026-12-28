//! Check arrangement changes and marker ordering.

use super::*;
use crate::{
    Automated, BuiltIn, ControlKind, EditError, FlexMode, FlexPoint, Loop, MAX_TIME, NewControl,
    NewTake, NewTakes, SongSectionId, TimeSignature, UndoScope,
};

fn sections(e: &mut Editor) -> [SongSectionId; 3] {
    ["Intro", "Verse", "Chorus"].map(|name| e.add_song_section(name, BAR).unwrap())
}

#[test]
fn markers_are_numbered_in_time_order_and_moving_a_group_is_atomic() {
    let mut e = editor(0);
    let a = e.add_marker(BAR, "").unwrap();
    let b = e.add_marker(0, "Start").unwrap();
    let c = e.add_marker(BAR, "").unwrap();
    assert_eq!(e.project().markers()[2].name, "Marker 3");
    assert_eq!(e.project().markers()[1].id, a);
    e.rename_marker(a, "Lead").unwrap();
    e.move_markers(&[a, c], -BEAT).unwrap();
    assert_eq!(e.project().markers()[1].tick, 3 * BEAT);
    assert_eq!(e.project().markers()[2].author, e.me());
    let old = e.document().clone();
    assert!(e.move_markers(&[a, b], -1).is_err());
    assert!(e.move_markers(&[a], Ticks::MAX).is_err());
    assert!(e.add_marker(-1, "").is_err());
    assert_eq!(&old, e.document());
    e.delete_markers(&[a, b]).unwrap();
    assert_eq!(e.project().markers()[0].name, "Marker 1");
    assert!(e.rename_marker(a, "Missing").is_err());
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.project().markers()[1].name, "Lead");
    check(&e);
}

#[test]
fn editing_frames_and_dropping_in_place_leave_the_music_alone() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let first = e.add_song_section("", BAR).unwrap();
    let second = e.add_song_section("", BAR).unwrap();
    assert_eq!(e.project().song_sections()[1].name, "Section 2");
    e.rename_song_section(first, "Verse").unwrap();
    e.resize_song_section(first, BAR + BEAT).unwrap();
    e.resize_song_section(second, BAR).unwrap();
    let right = e.split_song_section(first, BEAT).unwrap();
    let frames = e.project().song_sections();
    assert_eq!(frames[1].name, "Verse");
    assert_eq!((frames[1].start, frames[1].length), (BEAT, BAR));
    assert_eq!((frames[2].start, frames[2].length), (5 * BEAT, BAR));
    let count = e.history().len();
    e.move_song_sections(&[first, right], Some(second)).unwrap();
    e.move_song_sections(&[second], None).unwrap();
    e.move_song_sections(&[right], Some(right)).unwrap();
    assert!(e.resize_song_section(first, 5 * BEAT).is_err());
    assert!(e.split_song_section(right, BEAT).is_err());
    assert!(e.add_song_section("", 0).is_err());
    assert!(e.add_song_section("", Ticks::MAX).is_err());
    assert_eq!(e.history().len(), count);
    assert_eq!(e.span(clip), (0, 2 * BAR));
    assert_eq!(e.project().clips().len(), 1);
}

#[test]
fn clear_only_empties_regions_then_remove_closes_the_gap_in_every_lane() {
    let mut e = editor(0);
    let [a, b, c] = sections(&mut e);
    let track = e.synth_track("Organ");
    let id = e.chords(track, 0, 4 * BAR);
    e.mute_clips(&[id], true).unwrap();
    e.add_marker(BAR, "Gone").unwrap();
    e.add_marker(2 * BAR, "Keep").unwrap();
    e.add_marker(3 * BAR, "Tail").unwrap();
    let lane = Automated::Pan(track);
    e.add_points(lane, &[(0, -1.), (4 * BAR, 1.)]).unwrap();
    let before = e.project().clone();
    assert!(before.song_section_has_content(b));
    e.clear_song_sections(&[b]).unwrap();
    let p = e.project();
    assert!(!p.song_section_has_content(b));
    assert!(p.song_section_has_content(a) && p.song_section_has_content(c));
    assert!(p.clips().all(|c| c.muted));
    assert_eq!(p.clips().len(), 2);
    assert_eq!(p.markers(), before.markers());
    assert_eq!(p.points(lane), before.points(lane));
    assert_eq!(p.song_sections(), before.song_sections());
    e.remove_song_sections(&[b]).unwrap();
    let p = e.project();
    assert_eq!(p.end(), 3 * BAR);
    assert_eq!(
        p.markers()
            .iter()
            .map(|m| (m.tick, m.name.as_str()))
            .collect::<Vec<_>>(),
        [(BAR, "Keep"), (2 * BAR, "Tail")]
    );
    assert_eq!(p.song_sections()[1].start, BAR);
    assert_eq!(p.curve(lane).unwrap().at(BAR as f64), 0.);
    assert!(e.move_song_sections(&[a], Some(b)).is_err());
    for _ in 0..2 {
        e.undo(UndoScope::Edits).unwrap();
    }
    assert_eq!(e.project(), &before);
    check(&e);
}

#[test]
fn automation_in_a_removed_section_stays_gone_when_the_track_returns() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let [_, verse, _] = sections(e);
    let track = e.audio_track();
    let lane = Automated::Pan(track);
    let points = [(0, 0.), (5, 0.), (6, 1.), (7, 0.), (9, 0.)];
    e.add_points(lane, &points.map(|(beat, pan)| (beat * BEAT, pan)))
        .unwrap();
    e.delete_tracks(&[track]).unwrap();
    band.sync_all();
    band.editors[1].remove_song_sections(&[verse]).unwrap();
    band.sync_all();
    band.editors[0].undo(UndoScope::Edits).unwrap();
    band.sync_all();

    let p = band.editors[0].project();
    assert_eq!(p.curve(lane).unwrap().at((6 * BEAT) as f64), 0.);
    assert_eq!(p.points(lane).len(), 2);
    assert_eq!(p.points(lane)[1].tick, 5 * BEAT);
}

#[test]
fn the_first_point_of_a_removed_section_goes_with_it() {
    let mut e = editor(0);
    let [_, verse, _] = sections(&mut e);
    let lane = Automated::Pan(e.audio_track());
    e.add_points(lane, &[(0, 0.), (BAR, 0.)]).unwrap();
    e.remove_song_sections(&[verse]).unwrap();
    let points = e.project().points(lane);
    assert_eq!(points.len(), 1, "{points:?}");
    assert_eq!(points[0].tick, 0);
    check(&e);
}

#[test]
fn a_jump_at_a_join_stays_a_jump() {
    let mut e = editor(0);
    let [_, verse, _] = sections(&mut e);
    e.add_song_section("Bridge", BAR).unwrap();
    let lane = Automated::Volume(e.audio_track());
    e.add_points(
        lane,
        &[(BAR, -6.), (BAR, 0.), (2 * BAR, 0.), (2 * BAR, -6.)],
    )
    .unwrap();

    e.move_song_sections(&[verse], None).unwrap();
    let curve = e.project().curve(lane).unwrap();
    for bar in 1..=4 {
        let tick = (bar * BAR) as f64;
        assert_eq!(curve.at(tick - 0.5), if bar == 4 { 0. } else { -6. });
        assert_eq!(curve.at(tick), if bar == 3 { 0. } else { -6. });
    }
    check(&e);
}

#[test]
fn every_lane_including_the_tail_keeps_its_values_through_a_ramp() {
    let mut e = editor(0);
    let [a, b, c] = sections(&mut e);
    let audio = e.audio_track();
    let (send, bus) = e.add_send_to_new_bus(audio, "Return").unwrap();
    let device = Device::BuiltIn(BuiltIn {
        effect: 1,
        name: "EQ".into(),
    });
    let eq = e.add_slot(bus, device, None, None).unwrap();
    let fx = e
        .add_slot(audio, plugin("Echo", false), None, None)
        .unwrap();
    let lanes = [
        Automated::Volume(bus),
        Automated::Pan(TrackId::OUTPUT),
        Automated::Mute(bus),
        Automated::Level(send),
        Automated::Knob(eq, 4),
        Automated::Parameter(fx, 2),
    ];
    for of in lanes {
        let values = [(0, 0.2), (BAR / 2, 0.8), (2 * BAR, 0.1), (4 * BAR, 0.6)];
        e.add_points(of, &values.map(|(t, v)| (t, of.value_at(v))))
            .unwrap();
    }
    let flat = Automated::Pan(bus);
    e.add_points(flat, &[(BEAT, 0.1)]).unwrap();
    let tempo = Automated::Tempo;
    let ids = e
        .add_points(
            tempo,
            &[(BEAT + 7, 90.), (2 * BAR, 165.), (3 * BAR + BEAT, 100.)],
        )
        .unwrap();
    e.bend_points(tempo, &ids[..2], Some(-0.75)).unwrap();
    e.set_signature(BAR / 2, TimeSignature::new(3, 4)).unwrap();
    e.set_signature(2 * BAR, TimeSignature::new(7, 8)).unwrap();
    let before = e.project().clone();
    for (op, order) in [
        (0, vec![2, 0, 1, 3]),
        (1, vec![0, 1, 0, 1, 2, 3]),
        (2, vec![1, 3]),
    ] {
        match op {
            0 => e.move_song_sections(&[c], Some(a)).unwrap(),
            1 => {
                e.copy_song_sections(&[a, b], Some(c)).unwrap();
            }
            _ => e.remove_song_sections(&[c, a]).unwrap(),
        }
        let p = e.project();
        for (i, old) in order.into_iter().enumerate() {
            for offset in (0..BAR).step_by(127).chain([1, BEAT + 7, BAR - 1]) {
                let from = old * BAR + offset;
                let to = i as Ticks * BAR + offset;
                assert_eq!(p.bars().at(to).signature, before.bars().at(from).signature);
                assert_eq!(
                    p.tempo().bpm_at(to as f64),
                    before.tempo().bpm_at(from as f64),
                    "{op}: {from} -> {to}"
                );
                for lane in lanes {
                    let expected = before.curve(lane).unwrap().at(from as f64);
                    let got = p.curve(lane).unwrap().at(to as f64);
                    assert!(
                        (expected - got).abs() < 1e-8,
                        "{op}: {lane:?} at {to}: {got} vs {expected}"
                    );
                }
            }
        }
        assert_eq!(p.points(flat).len(), if op == 1 { 2 } else { 1 });
        assert!(p.points(Automated::Pan(audio)).is_empty());
        check(&e);
        e.undo(UndoScope::Edits).unwrap();
        assert_eq!(e.project(), &before);
    }
}

#[test]
fn a_ramp_from_the_start_of_the_song_moves_whole_or_becomes_steps() {
    let mut e = editor(0);
    let [a, b, c] = sections(&mut e);
    e.set_bpm(crate::Bpm::new(100.).unwrap()).unwrap();
    e.bend_tempo_start(Some(0.5)).unwrap();
    // The first ramp ends in its own section, the second one in the next.
    let points = [(3 * BEAT, 140.), (2 * BAR, 90.), (2 * BAR + BEAT, 120.)];
    let ids = e.add_points(Automated::Tempo, &points).unwrap();
    e.bend_points(Automated::Tempo, &ids, Some(0.)).unwrap();
    let before = e.project().clone();
    let bends = |e: &Editor| -> Vec<_> {
        let points = e.project().tempo_points();
        points
            .map(|p| (p.tick, p.bend))
            .filter(|p| p.1.is_some())
            .collect()
    };
    let old = [
        (0, 0.5),
        (3 * BEAT, 0.),
        (2 * BAR, 0.),
        (2 * BAR + BEAT, 0.),
    ];
    assert_eq!(bends(&e), old.map(|(t, b)| (t, Some(b))));
    for (op, order, ramps) in [
        // What was cut plays in steps, and what has come whole can still be bent.
        (0, vec![1, 0, 2, 3], vec![BAR, 2 * BAR, 2 * BAR + BEAT]),
        (1, vec![2, 0, 1, 3], vec![0, BAR]),
        (
            2,
            vec![0, 1, 0, 2, 3],
            vec![0, 2 * BAR, 3 * BAR, 3 * BAR + BEAT],
        ),
        (3, vec![2, 3], vec![0, BEAT]),
    ] {
        match op {
            0 => e.move_song_sections(&[b], Some(a)).unwrap(),
            1 => e.move_song_sections(&[c], Some(a)).unwrap(),
            2 => drop(e.copy_song_sections(&[a], Some(c)).unwrap()),
            _ => e.remove_song_sections(&[a, b]).unwrap(),
        }
        for (i, old) in order.into_iter().enumerate() {
            for offset in (0..BAR).step_by(127).chain([BAR - 1]) {
                let (from, to) = (old * BAR + offset, i as Ticks * BAR + offset);
                assert_eq!(
                    e.project().tempo().bpm_at(to as f64),
                    before.tempo().bpm_at(from as f64),
                    "{op}: {from} -> {to}"
                );
            }
        }
        let ticks: Vec<_> = bends(&e).iter().map(|p| p.0).collect();
        assert_eq!(ticks, ramps, "{op}");
        check(&e);
        e.undo(UndoScope::Edits).unwrap();
        assert_eq!(e.project(), &before);
    }
}

#[test]
fn loops_split_inside_a_pass_and_each_track_keeps_what_it_played() {
    let mut e = editor(0);
    let [a, b, _] = sections(&mut e);
    let track = e.synth_track("Keys");
    let keys = e.chords(track, 0, 3 * BEAT);
    let source = e.project().clip(keys).unwrap().source;
    let lane = Automated::Parameter(e.project().instrument(track).unwrap().id, 7);
    e.add_points(lane, &[(0, 0.1), (2 * BEAT, 0.9)]).unwrap();
    let kind = ControlKind::Controller(10);
    e.add_controls(source, &[NewControl::new(BEAT / 2, kind, 0.75)])
        .unwrap();
    let version = e.render(keys).unwrap();
    e.pin_version(keys, Some(version)).unwrap();
    let audio = e.audio_track();
    let drums = e
        .add_recording(
            audio,
            NewRecording {
                frames: 72_000,
                follow_tempo: true,
                ..two_bars(8)
            },
            0,
            0,
            "Beat",
        )
        .unwrap();
    e.set_track_flex(audio, Some(FlexMode::Slicing)).unwrap();
    e.flex(drums, &[FlexPoint::new(12_000, 16_000)], "Hit")
        .unwrap();
    e.set_clip_fades(&[drums], 750., 750.).unwrap();
    e.loop_clips(&[keys, drums], Loop::Until(4 * BAR)).unwrap();
    let takes = e.audio_track();
    let new = NewTakes {
        file: hash(33),
        frames: 768_000,
        bpm: e.project().bpm(),
        takes: [0., 384_000.]
            .map(|frame| NewTake {
                start: 0,
                end: 4 * BAR,
                frame,
            })
            .into(),
    };
    let folder = e.record_takes(takes, &new, "Voice").unwrap()[0];
    let first = e
        .project()
        .takes_of(e.project().clip(folder).unwrap())
        .unwrap()
        .takes[0]
        .id;
    e.comp(
        folder,
        &[crate::Stroke {
            start: BEAT,
            end: 2 * BAR + BEAT,
            take: Some(first),
        }],
    )
    .unwrap();
    let before = e.project().clone();
    for copy in [false, true] {
        let order = if copy {
            e.copy_song_sections(&[b], Some(a)).unwrap();
            vec![1, 0, 1, 2, 3]
        } else {
            e.move_song_sections(&[b], Some(a)).unwrap();
            vec![1, 0, 2, 3]
        };
        let p = e.project();
        assert!(p.clips_on(track).all(|c| c.pinned == Some(version)));
        let lead = p.clips_on(track).find(|c| c.start == 0).unwrap();
        assert_eq!(lead.source != source, copy);
        assert_eq!(p.controls(lead.source).len(), before.controls(source).len());
        let vocal = p.clips_on(takes).find(|c| c.start == 0).unwrap();
        assert_eq!(vocal.chosen != before.clip(folder).unwrap().chosen, copy);
        for (new, old) in order.iter().enumerate() {
            let start = new as Ticks * BAR;
            let origin = old * BAR;
            let notes = |p: &Project, at| {
                p.performance(track)
                    .notes
                    .into_iter()
                    .filter(|n| (at..at + BAR).contains(&n.start))
                    .map(|n| (n.start - at, n.end - at, n.key, n.velocity))
                    .collect::<Vec<_>>()
            };
            assert_eq!(notes(p, start), notes(&before, origin));
            let controls = |p: &Project, at| {
                p.performance(track)
                    .controls
                    .into_iter()
                    .filter(|c| (at..at + BAR).contains(&c.tick) && c.tick % BEAT != 0)
                    .map(|c| (c.tick - at, c.kind, c.amount))
                    .collect::<Vec<_>>()
            };
            assert_eq!(controls(p, start), controls(&before, origin));
            for dt in (0..BAR).step_by(241) {
                let value = |p: &Project, t| p.curve(lane).unwrap().at(t as f64);
                assert!((value(p, start + dt) - value(&before, origin + dt)).abs() < 1e-6);
                for t in [audio, takes] {
                    let sound = |p: &Project, at| {
                        let span = p
                            .audio_spans(t)
                            .into_iter()
                            .find(|s| (s.start..s.end).contains(&at))
                            .unwrap();
                        let frame =
                            span.first_frame + ((at - span.start) as f64 * 1.5625).round() as u64;
                        let fade = |length: f64, ms: f64| (length - ms).max(0.).round() as u64;
                        let up = fade(
                            span.fade_in_ms,
                            span.fade_in_before_ms + (at - span.start) as f64 / 30.72,
                        );
                        let down = fade(
                            span.fade_out_ms,
                            span.fade_out_after_ms + (span.end - at) as f64 / 30.72,
                        );
                        (span.file, span.take, frame, span.flex, up, down)
                    };
                    assert_eq!(
                        sound(p, start + dt),
                        sound(&before, origin + dt),
                        "{t:?} at {} from {}",
                        start + dt,
                        origin + dt
                    );
                }
            }
        }
        check(&e);
        e.undo(UndoScope::Edits).unwrap();
        let restored = e.project();
        // As with Option-drag, undo keeps the copied source and comp ids
        // in the document for redo and late arrivals.
        assert!(restored.clips().eq(before.clips()));
        assert_eq!(restored.song_sections(), before.song_sections());
        assert_eq!(restored.performance(track), before.performance(track));
        for t in [audio, takes] {
            assert_eq!(restored.audio_spans(t), before.audio_spans(t));
        }
        check(&e);
    }
}

#[test]
fn sharing_limits_and_events_pushed_past_the_end_roll_back_every_write() {
    let mut e = editor(0);
    let [a, b, _] = sections(&mut e);
    let track = e.synth_track("Keys");
    e.chords(track, 0, 2 * BAR);
    let before = (e.project().clone(), e.document().clone(), e.history());
    let result = e.group_within(100, "Copy", |e| e.copy_song_sections(&[b], Some(a)));
    assert!(matches!(result, Err(EditError::Impossible(_))));
    assert_eq!(
        (e.project(), e.document(), e.history()),
        (&before.0, &before.1, before.2)
    );
    e.add_marker(MAX_TIME, "End").unwrap();
    let before = e.document().clone();
    assert!(e.copy_song_sections(&[a], None).is_err());
    assert_eq!(e.document(), &before);
    check(&e);
}

#[test]
fn a_concurrent_region_stays_and_a_later_edit_blocks_undo() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let [a, b, _] = sections(anna);
    let track = anna.synth_track("Keys");
    let old = anna.chords(track, BAR, BAR);
    band.sync_all();
    let new = band.editors[0].chords(track, BEAT, BEAT);
    band.editors[1].move_song_sections(&[b], Some(a)).unwrap();
    band.sync_all();
    let anna = &mut band.editors[0];
    assert_eq!(anna.span(new), (BEAT, 2 * BEAT));
    assert_eq!(anna.span(old), (0, BAR));
    anna.move_clips(&[crate::ClipTarget {
        clip: old,
        track,
        start: 2 * BAR,
    }])
    .unwrap();
    band.sync_all();
    assert!(matches!(
        band.editors[1].undo(UndoScope::Edits),
        Err(EditError::UndoBlocked { .. })
    ));
    band.editors[0].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    band.editors[1].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    assert_eq!(band.editors[0].span(old), (BAR, 2 * BAR));
    assert_eq!(band.editors[0].span(new), (BEAT, 2 * BEAT));
}

#[test]
fn an_unstretched_recording_cut_in_a_ramp_keeps_its_frames() {
    let mut e = editor(0);
    let track = e.audio_track();
    let points = e
        .add_points(Automated::Tempo, &[(BEAT, 95.), (3 * BAR, 173.)])
        .unwrap();
    e.bend_points(Automated::Tempo, &points[..1], Some(0.3))
        .unwrap();
    let first = e.add_song_section("First", BAR + 37).unwrap();
    let second = e.add_song_section("Second", BAR - 51).unwrap();
    let recording = NewRecording {
        frames: 500_000,
        bpm: crate::Bpm::new(37.),
        ..two_bars(1)
    };
    e.add_recording(track, recording, 0, 0, "Voice").unwrap();
    let frame = |t| e.project().tempo().frames_at(t as f64).round() as u64;
    let (a, b) = (frame(BAR + 37), frame(2 * BAR - 14));
    e.move_song_sections(&[second], Some(first)).unwrap();
    let spans = e.project().audio_spans(track);
    assert_eq!(spans.len(), 3);
    assert_eq!(
        (
            spans[0].start,
            spans[0].end,
            spans[0].first_frame,
            spans[0].frames
        ),
        (0, BAR - 51, a, b - a)
    );
    assert_eq!(
        (
            spans[1].start,
            spans[1].end,
            spans[1].first_frame,
            spans[1].frames
        ),
        (BAR - 51, 2 * BAR - 14, 0, a)
    );
    assert_eq!((spans[2].start, spans[2].first_frame), (2 * BAR - 14, b));
    check(&e);
}

#[test]
fn only_the_needed_borders_are_cut_and_markers_move_with_their_right_side() {
    let mut e = editor(0);
    let [a, b, c] = sections(&mut e);
    let track = e.audio_track();
    let id = e.add_recording(track, two_bars(7), BAR, BAR, "").unwrap();
    let marker = e.add_marker(BAR, "Verse").unwrap();
    e.add_marker(3 * BAR, "Tail").unwrap();
    e.move_song_sections(&[c, b], Some(a)).unwrap();
    assert_eq!(e.span(id), (0, 2 * BAR));
    assert_eq!(e.project().clips().len(), 1);
    assert_eq!(e.project().markers()[0].id, marker);
    assert_eq!(e.project().markers()[0].tick, 0);
    let copies = e.copy_song_sections(&[b, c], None).unwrap();
    assert_eq!(copies.len(), 2);
    let markers = e.project().markers();
    assert_ne!(markers[1].id, marker);
    assert_eq!(markers[1].name, "Verse");
    assert_eq!((markers[1].tick, markers[2].tick), (3 * BAR, 5 * BAR));
    check(&e);
}

#[test]
fn a_partial_loop_stays_behind_the_recording_that_covered_it() {
    let mut e = editor(0);
    let [a, b, _] = sections(&mut e);
    let track = e.audio_track();
    let looped = e
        .add_recording(
            track,
            NewRecording {
                frames: 72000,
                ..two_bars(1)
            },
            0,
            0,
            "",
        )
        .unwrap();
    e.loop_clips(&[looped], Loop::Until(4 * BAR)).unwrap();
    e.add_recording(track, two_bars(2), BEAT, BEAT, "").unwrap();
    e.move_song_sections(&[b], Some(a)).unwrap();
    let spans = e.project().audio_spans(track);
    let file = |tick| {
        spans
            .iter()
            .find(|s| (s.start..s.end).contains(&tick))
            .unwrap()
            .file
    };
    assert_eq!(file(0), hash(2));
    assert_eq!(file(3 * BEAT), hash(2));
    assert_eq!(file(BAR), hash(1));
    assert_eq!(file(BAR + BEAT), hash(2));
    assert_eq!(file(9 * BEAT), hash(1));
}

#[test]
fn simultaneous_arrangements_agree_and_the_later_placement_wins() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let [a, b, c] = sections(e);
    let track = e.synth_track("Keys");
    let keys = e.chords(track, BAR, BAR);
    band.sync_all();
    band.editors[0].move_song_sections(&[b], Some(a)).unwrap();
    band.editors[1].move_song_sections(&[c], Some(b)).unwrap();
    let changes = band
        .editors
        .iter()
        .map(|e| e.history().last().unwrap().id)
        .collect::<Vec<_>>();
    let later = usize::from(changes[0] < changes[1]);
    let expected = band.editors[later].span(keys);
    band.sync_all();
    assert_eq!(band.editors[0].span(keys), expected);
    band.editors[later].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    band.editors[1 - later].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    assert_eq!(band.editors[0].span(keys), (BAR, 2 * BAR));
}

#[test]
fn until_next_stops_at_a_cut_even_when_its_neighbour_moves_away() {
    let mut e = editor(0);
    let [a, b, _] = sections(&mut e);
    let track = e.synth_track("Organ");
    let keys = e.chords(track, 0, BEAT);
    e.chords(track, BAR, BEAT);
    e.chords(track, 3 * BAR, BEAT);
    e.loop_clips(&[keys], Loop::UntilNext).unwrap();
    e.move_song_sections(&[b], Some(a)).unwrap();
    assert_eq!(e.project().clip(keys).unwrap().repeats_until, 2 * BAR);
    assert!(
        !e.project()
            .song_section_has_content(e.project().song_sections()[2].id)
    );
}

#[test]
fn a_repeat_in_another_tempo_keeps_both_its_seconds_and_its_spacing() {
    for bpm in [60., 180.] {
        let mut e = editor(0);
        let [a, b, _] = sections(&mut e);
        let track = e.audio_track();
        e.add_points(Automated::Tempo, &[(BAR, bpm), (2 * BAR, 120.)])
            .unwrap();
        let clip = e
            .add_recording(
                track,
                NewRecording {
                    frames: 24000,
                    ..two_bars(9)
                },
                0,
                0,
                "",
            )
            .unwrap();
        e.loop_clips(&[clip], Loop::Until(3 * BAR)).unwrap();
        let heard = |p: &Project, at| {
            p.audio_spans(track)
                .into_iter()
                .filter(|s| (at..at + BAR).contains(&s.start))
                .map(|s| (s.start - at, s.end - at, s.first_frame, s.frames))
                .collect::<Vec<_>>()
        };
        let old = heard(e.project(), BAR);
        e.move_song_sections(&[b], Some(a)).unwrap();
        assert_eq!(heard(e.project(), 0), old);
    }
}

#[test]
fn clearing_a_bar_of_reversed_stretched_audio_leaves_the_right_windows() {
    let mut e = editor(0);
    let track = e.audio_track();
    let id = e.add_recording(track, two_bars(2), 0, 0, "").unwrap();
    e.set_region_reverse(&[id], true).unwrap();
    e.set_region_stretch(&[id], 200.).unwrap();
    e.set_fade_curve(&[id], false, 42).unwrap();
    let [_, middle, _] = sections(&mut e);
    let before = e.project().clone();
    e.clear_song_sections(&[middle]).unwrap();
    let s = e.project().audio_spans(track);
    assert_eq!(s.len(), 2);
    assert_eq!((s[0].first_frame, s[0].frames), (144000, 48000));
    assert_eq!((s[1].first_frame, s[1].frames), (0, 96000));
    assert!(s.iter().all(|s| s.reversed && s.stretch == 2.));
    assert_eq!(s[1].fade_out_curve, 42);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.project(), &before);
}

#[test]
fn two_people_can_drag_the_two_borders_of_one_section() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let [a, b, c] = sections(e);
    let d = e.add_song_section("Outro", BAR).unwrap();
    band.sync_all();
    band.editors[0].resize_song_section(a, BAR + BEAT).unwrap();
    band.editors[1].resize_song_section(b, BAR + BEAT).unwrap();
    band.sync_all();
    for e in &band.editors {
        let frames: Vec<_> = (e.project().song_sections().iter())
            .map(|s| (s.id, s.start))
            .collect();
        let expected = [(a, 0), (b, BAR + BEAT), (c, 2 * BAR + BEAT), (d, 3 * BAR)];
        assert_eq!(frames, expected);
    }
    // The same border twice: the later one counts, on both sides of it.
    band.editors[0].resize_song_section(a, BAR).unwrap();
    band.editors[1].resize_song_section(a, 2 * BEAT).unwrap();
    band.sync_all();
    let e = &band.editors[1];
    assert_eq!(e.project().song_sections()[2].start, 2 * BAR + BEAT);
    // Both made the one between them too short.
    let [first, second] = &mut band.editors[..] else {
        unreachable!()
    };
    let length = |e: &Editor, i: usize| e.project().song_sections()[i].length;
    let rest = length(first, 0) + length(first, 1);
    first.resize_song_section(a, rest - 1).unwrap();
    second.resize_song_section(b, 1).unwrap();
    band.sync_all();
    assert_eq!(length(&band.editors[0], 1), 1);
    band.editors[0].resize_song_section(b, BAR).unwrap();
    band.sync_all();
    for e in &band.editors {
        assert_eq!(length(e, 1), BAR);
        check(e);
    }
}

#[test]
fn copies_of_what_has_no_name_have_none_either() {
    let mut e = editor(0);
    let [first, _, third] = ["", "", ""].map(|name| e.add_song_section(name, BAR).unwrap());
    e.add_marker(2 * BAR, "").unwrap();
    e.add_marker(0, "").unwrap();
    e.copy_song_sections(&[third], Some(first)).unwrap();
    e.split_song_section(first, BAR + BEAT).unwrap();
    let project = e.project();
    let names: Vec<_> = (project.song_sections().iter())
        .map(|s| s.name.as_str())
        .collect();
    let numbered: Vec<_> = (1..=5).map(|n| format!("Section {n}")).collect();
    assert_eq!(names, numbered);
    let names: Vec<_> = (project.markers().iter())
        .map(|m| m.name.as_str())
        .collect();
    assert_eq!(names, ["Marker 1", "Marker 2", "Marker 3"]);
}

#[test]
fn a_tempo_point_in_a_section_that_stays_is_left_to_the_others() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let [a, b, c] = sections(e);
    let outro = e.add_song_section("Outro", BAR).unwrap();
    let of = Automated::Tempo;
    let id = e.add_points(of, &[(2 * BEAT, 90.0)]).unwrap()[0];
    band.sync_all();
    // Anna drags the point in the first section. Ben swaps the last two.
    let point = crate::Point {
        id,
        tick: BEAT,
        value: 90.0,
        bend: Default::default(),
    };
    band.editors[0].move_points(of, &[point]).unwrap();
    band.editors[1].move_song_sections(&[c], None).unwrap();
    band.sync_all();
    for e in &band.editors {
        assert_eq!(e.project().tempo().bpm_at(BEAT as f64).get(), 90.0);
    }
    // It goes along with its section, whatever somebody else does behind it.
    band.editors[0].move_song_sections(&[b], Some(a)).unwrap();
    band.editors[1].move_song_sections(&[outro], None).unwrap();
    band.sync_all();
    for e in &band.editors {
        let tempo = e.project().tempo();
        // The section that is in front now was played at 90, behind the point.
        let heard = [BEAT, BAR, BAR + BEAT].map(|tick| tempo.bpm_at(tick as f64).get());
        assert_eq!(heard, [90.0, 120.0, 90.0]);
    }
}

#[test]
fn of_two_tempos_in_one_place_the_one_that_is_heard_goes_along() {
    for (first, second) in [(140.0, 120.0), (120.0, 140.0)] {
        let mut e = editor(0);
        let [a, _, c] = sections(&mut e);
        e.add_points(Automated::Tempo, &[(2 * BAR, first)]).unwrap();
        e.add_points(Automated::Tempo, &[(2 * BAR, second)])
            .unwrap();
        e.move_song_sections(&[c], Some(a)).unwrap();
        let tempo = e.project().tempo();
        assert_eq!(tempo.bpm_at(0.0).get(), second);
        assert_eq!(tempo.bpm_at(BAR as f64).get(), 120.0);
    }
}

#[test]
fn colours_follow_copies_and_splits() {
    let mut e = editor(0);
    let [a, b, _] = sections(&mut e);
    let marker = e.add_marker(BEAT, "").unwrap();
    let colour = Some(0x189abc);
    e.colour_markers(&[marker], colour).unwrap();
    e.colour_song_sections(&[a], colour).unwrap();
    e.split_song_section(a, 2 * BEAT).unwrap();
    let copy = e.copy_song_sections(&[a], Some(b)).unwrap();
    assert!(e.project().markers().iter().all(|m| m.colour == colour));
    assert_eq!(e.project().markers().len(), 2);
    assert!(
        e.project().song_sections()[..3]
            .iter()
            .all(|s| s.colour == colour)
    );
    e.colour_song_sections(&copy, None).unwrap();
    e.colour_markers(&[marker], None).unwrap();
    assert_eq!(e.project().markers()[0].colour, None);
    assert_eq!(e.project().song_sections()[2].colour, None);
    let before = e.document().clone();
    assert!(
        e.colour_markers(&[marker, crate::MarkerId::from_raw(0)], colour)
            .is_err()
    );
    assert_eq!(e.document(), &before);
    check(&e);
}

#[test]
fn chords_and_keys_follow_the_music_even_across_cuts() {
    let mut e = editor(0);
    let [a, b, c] = sections(&mut e);
    let id = e
        .add_chord(BEAT, Some(2 * BAR), crate::Chord::parse("F#m7").unwrap())
        .unwrap();
    e.add_chord(3 * BAR, Some(BEAT), crate::Chord::parse("D").unwrap())
        .unwrap();
    e.set_key(BEAT, crate::KeySignature::parse("A"), false)
        .unwrap();
    e.set_key(BAR, crate::KeySignature::parse("B"), false)
        .unwrap();
    e.set_key(2 * BAR + BEAT, crate::KeySignature::parse("G"), false)
        .unwrap();
    e.set_signature(BAR, TimeSignature::new(3, 4)).unwrap();
    let written = live_fields(&e);
    let before = e.project().clone();
    let count = e.history().len();
    e.move_song_sections(&[a, b], Some(c)).unwrap();
    e.clear_song_sections(&[b]).unwrap();
    assert_eq!(e.history().len(), count);
    for (op, order) in [
        (0, vec![1, 0, 2, 3]),
        (1, vec![0, 1, 1, 2, 3]),
        (2, vec![0, 2, 3]),
        (3, vec![2, 0, 1, 3]),
    ] {
        match op {
            0 => e.move_song_sections(&[b], Some(a)).unwrap(),
            1 => drop(e.copy_song_sections(&[b], Some(c)).unwrap()),
            2 => e.remove_song_sections(&[b]).unwrap(),
            _ => e.move_song_sections(&[c], Some(a)).unwrap(),
        }
        let p = e.project();
        let at = if op == 0 || op == 3 { BAR + BEAT } else { BEAT };
        assert_eq!(p.chord_at(at).unwrap().id, id);
        if op == 3 {
            assert_eq!(p.chord_at(at).unwrap().length, 2 * BAR - BEAT);
        }
        for (i, old) in order.into_iter().enumerate() {
            for dt in [0, BEAT - 1, BEAT, BAR - 1] {
                let from = old * BAR + dt;
                let to = i as Ticks * BAR + dt;
                assert_eq!(p.keys().at(to), before.keys().at(from));
                assert_eq!(p.bars().at(to).signature, before.bars().at(from).signature);
                assert_eq!(
                    p.chord_at(to).map(|c| c.chord),
                    before.chord_at(from).map(|c| c.chord)
                );
            }
        }
        check(&e);
        e.undo(UndoScope::Edits).unwrap();
        assert_eq!(live_fields(&e), written);
        assert_eq!(e.project(), &before);
        check(&e);
    }
}

#[test]
fn a_damaged_section_can_be_resized_and_bad_colours_are_ignored() {
    use crate::project::value::Birth;
    use crate::{ChangeKind, Field};

    let mut band = Band::new(2);
    let e = &mut band.editors[1];
    let marker = e.add_marker(0, "").unwrap();
    let section = e
        .edit(ChangeKind::Edit, "Import", |e| {
            let id = SongSectionId(e.new_id());
            e.put(id, Field::BIRTH, Birth::SongSection { length: Ticks::MIN });
            e.put(id, Field::COLOUR, 0x1000000_i64);
            e.put(marker, Field::COLOUR, i64::from(u32::MAX));
            Ok(id)
        })
        .unwrap();
    band.sync_all();
    let e = &mut band.editors[0];
    assert_eq!(e.project().song_sections()[0].colour, None);
    assert_eq!(e.project().markers()[0].colour, None);
    e.resize_song_section(section, BAR).unwrap();
    band.sync_all();
}
