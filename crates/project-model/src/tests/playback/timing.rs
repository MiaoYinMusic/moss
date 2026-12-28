//! Swing, grooves and alignment, for notes and recordings alike. At 120 BPM, a beat
//! has 24,000 frames.

use crate::tests::*;
use crate::{
    Anchors, ClipTarget, ControlKind, EditError, Field, FlexMode, Groove, Moves, NewControl, Onset,
    Retimed, Retiming, SwingGrid, UndoScope,
};

const FRAMES: i64 = 24_000;

fn region(clip: ClipId) -> Retiming {
    Retiming {
        clip,
        transients: Vec::new(),
        mode: None,
    }
}

fn swing(step: Ticks, swing: f64) -> SwingGrid {
    SwingGrid::new(step, swing).unwrap()
}

impl Editor {
    fn straight_eighths(&mut self, track: TrackId, start: Ticks) -> ClipId {
        let clip = self.add_midi_clip(track, start, BAR, "Hats").unwrap();
        let notes: Vec<_> = (0..8).map(|i| note(i * BEAT / 2, BEAT / 4, 42)).collect();
        let source = self.project().clip(clip).unwrap().source;
        self.add_notes(source, &notes).unwrap();
        clip
    }

    fn begins(&self, clip: ClipId, hits: &[i64]) -> Vec<Ticks> {
        let clip = self.project().clip(clip).unwrap();
        let hits: Vec<_> = hits.iter().map(|hit| (*hit, 0.5)).collect();
        let onsets = self.project().onsets(clip, &hits);
        onsets
            .iter()
            .map(|onset| onset.at.round() as Ticks)
            .collect()
    }

    fn bend(&mut self, regions: &[Retiming], grid: SwingGrid) -> Result<Retimed, EditError> {
        let bars = self.project().bars().clone();
        self.retime(regions, Moves::Time, "Swing", &|onset| Onset {
            at: grid.bend(&bars, onset.at),
            ..onset
        })
    }
}

#[test]
fn notes_and_recordings_swing_together() {
    let mut e = editor(0);
    let synth = e.synth_track("Drums");
    let notes = e.straight_eighths(synth, 0);
    let audio = e.audio_track();
    let recording = e.add_recording(audio, two_bars(1), 0, 0, "Shaker").unwrap();
    let hits: Vec<i64> = (0..8).map(|i| i * FRAMES / 2).collect();
    let before = e.project().clone();

    let regions = [
        region(notes),
        Retiming {
            clip: recording,
            transients: hits.clone(),
            mode: Some(crate::FlexMode::Polyphonic),
        },
    ];
    let done = e.bend(&regions, swing(BEAT / 2, 0.6)).unwrap();
    let expected = Retimed {
        notes: 8,
        hits: 4,
        stayed: 0,
    };
    // The notes on the beat stay, but end sooner or later.
    assert_eq!(done, expected);
    let wanted: Vec<_> = (0..4)
        .flat_map(|beat| [beat * BEAT, beat * BEAT + BEAT * 6 / 10])
        .collect();
    assert_eq!(e.begins(notes, &[]), wanted);
    for (hit, wanted) in e.begins(recording, &hits).iter().zip(&wanted) {
        assert!((hit - wanted).abs() <= 1, "{hit} {wanted}");
    }
    assert_eq!(e.undo(UndoScope::Edits).unwrap(), "Swing");
    assert_eq!(*e.project(), before);
    check(&e);
}

#[test]
fn bent_time_takes_the_pedal_and_the_ends_along() {
    let mut e = editor(0);
    let track = e.synth_track("Piano");
    let clip = e.add_midi_clip(track, BAR, BAR, "Piano").unwrap();
    let source = e.project().clip(clip).unwrap().source;
    e.add_notes(
        source,
        &[note(0, BEAT / 2, 60), note(BEAT / 2, BEAT / 2, 62)],
    )
    .unwrap();
    let pedal = |tick, amount| NewControl::new(tick, ControlKind::Controller(64), amount);
    e.add_controls(source, &[pedal(0, 1.0), pedal(BEAT / 2, 0.0)])
        .unwrap();
    e.bend(&[region(clip)], swing(BEAT / 2, 0.75)).unwrap();
    let notes = e.project().notes(source);
    let spans: Vec<_> = notes.iter().map(|note| (note.start, note.end())).collect();
    assert_eq!(spans, [(0, BEAT * 3 / 4), (BEAT * 3 / 4, BEAT)]);
    let ticks: Vec<_> = e
        .project()
        .controls(source)
        .iter()
        .map(|c| c.tick)
        .collect();
    assert_eq!(ticks, [0, BEAT * 3 / 4]);
}

#[test]
fn quantizing_can_swing_and_leaves_lengths_alone() {
    let mut e = editor(0);
    let track = e.synth_track("Bass");
    let clip = e.add_midi_clip(track, 0, BAR, "Bass").unwrap();
    let source = e.project().clip(clip).unwrap().source;
    e.add_notes(
        source,
        &[note(300, 5_000, 40), note(BEAT / 2 + 700, 4_000, 41)],
    )
    .unwrap();
    let bars = e.project().bars().clone();
    let grid = swing(BEAT / 2, 2.0 / 3.0);
    let to = |onset: Onset| Onset {
        at: grid.nearest(&bars, onset.at),
        ..onset
    };
    let done = e.retime(&[region(clip)], Moves::Beginnings, "Quantize", &to);
    assert_eq!(done.unwrap().notes, 2);
    let notes = e.project().notes(source);
    let spans: Vec<_> = notes.iter().map(|note| (note.start, note.length)).collect();
    assert_eq!(spans, [(0, 5_000), (BEAT * 2 / 3, 4_000)]);
    let again = e.retime(&[region(clip)], Moves::Beginnings, "Quantize", &to);
    assert_eq!(again.unwrap(), Retimed::default());
}

#[test]
fn what_regions_share_moves_once() {
    let mut e = editor(0);
    let track = e.synth_track("Hats");
    let clip = e.straight_eighths(track, 0);
    let to = |start| ClipTarget { clip, track, start };
    let alias = e.copy_clips(&[to(BAR)], true).unwrap()[0];
    let right = e.split_clips(&[clip], 2 * BEAT).unwrap()[0];
    // The right half keeps its own notes, the alias and the left half theirs.
    let regions = [region(clip), region(alias), region(right)];
    let done = e.bend(&regions, swing(BEAT / 2, 0.6)).unwrap();
    assert_eq!(done.notes, 8);
    let wanted = BEAT * 6 / 10;
    assert_eq!(e.begins(clip, &[])[..2], [0, wanted]);
    assert_eq!(e.begins(right, &[])[..2], [2 * BEAT, 2 * BEAT + wanted]);
    assert_eq!(e.begins(alias, &[])[1], BAR + wanted);
}

#[test]
fn a_note_crosses_a_cut_but_does_not_vanish_behind_the_region() {
    let mut e = editor(0);
    let track = e.synth_track("Bass");
    let clip = e.add_midi_clip(track, 0, 2 * BAR, "Bass").unwrap();
    let source = e.project().clip(clip).unwrap().source;
    let early = 900;
    e.add_notes(
        source,
        &[note(BAR - early, 500, 40), note(2 * BAR - early, 500, 41)],
    )
    .unwrap();
    e.split_clips(&[clip], BAR).unwrap();
    let clips: Vec<_> = e.project().clips_on(track).map(|clip| clip.id).collect();
    let regions: Vec<_> = clips.into_iter().map(region).collect();
    let bars = e.project().bars().clone();
    let grid = swing(BEAT, 0.5);
    let done = e.retime(&regions, Moves::Beginnings, "Quantize", &|onset| Onset {
        at: grid.nearest(&bars, onset.at),
        ..onset
    });
    let done = done.unwrap();
    assert_eq!((done.notes, done.stayed), (1, 1));
    let starts: Vec<_> = e.project().notes(source).iter().map(|n| n.start).collect();
    assert_eq!(starts, [BAR, 2 * BAR - early]);
}

#[test]
fn the_bass_gets_the_groove_of_the_drums() {
    let mut e = editor(0);
    let drums = e.audio_track();
    let drums = e.add_recording(drums, two_bars(1), 0, 0, "Drums").unwrap();
    // 10 ms behind the second and fourth beat.
    let hits: Vec<(i64, f64)> = (0..8)
        .map(|beat| {
            (
                beat * FRAMES + beat % 2 * 480,
                if beat % 2 == 0 { 0.9 } else { 0.5 },
            )
        })
        .collect();
    let track = e.synth_track("Bass");
    let bass = e.add_midi_clip(track, 0, BAR, "Bass").unwrap();
    let source = e.project().clip(bass).unwrap().source;
    let notes: Vec<_> = (0..4)
        .map(|i| note(i * BEAT + 500 * (i % 3), BEAT / 2, 40))
        .collect();
    e.add_notes(source, &notes).unwrap();

    let project = e.project();
    let bars = project.bars().clone();
    let played = project.onsets(project.clip(drums).unwrap(), &hits);
    let groove = Groove::of(&played, &bars, BEAT / 4, 1).unwrap();
    e.retime(
        &[region(bass)],
        Moves::Beginnings,
        "Apply Groove",
        &|onset| {
            let (at, strength) = groove.place(&bars, onset.at);
            Onset {
                at,
                strength: strength.unwrap_or(onset.strength),
            }
        },
    )
    .unwrap();
    let late = (480.0 / FRAMES as f64 * BEAT as f64).round() as Ticks;
    let notes = e.project().notes(source);
    let starts: Vec<_> = notes.iter().map(|note| note.start).collect();
    assert_eq!(starts, [0, BEAT + late, 2 * BEAT, 3 * BEAT + late]);
    let velocities: Vec<_> = notes.iter().map(|note| note.velocity).collect();
    assert_eq!(velocities, [114, 64, 114, 64]);
}

#[test]
fn a_recording_goes_to_the_hits_of_another_one() {
    let mut e = editor(0);
    let (one, two) = (e.audio_track(), e.audio_track());
    let kick = e.add_recording(one, two_bars(1), 0, 0, "Kick").unwrap();
    let bass = e.add_recording(two, two_bars(2), 0, 0, "Bass").unwrap();
    let kicks: Vec<(i64, f64)> = [1, 3, 5].map(|beat| (beat * FRAMES, 1.0)).into();
    let late: Vec<i64> = vec![
        FRAMES + 900,
        3 * FRAMES - 600,
        4 * FRAMES,
        5 * FRAMES + 1_200,
    ];
    let project = e.project();
    let at = |clip: ClipId, hits: &[(i64, f64)]| -> Vec<f64> {
        let onsets = project.onsets(project.clip(clip).unwrap(), hits);
        onsets.iter().map(|onset| onset.at).collect()
    };
    let hits: Vec<_> = late.iter().map(|hit| (*hit, 1.0)).collect();
    let anchors = Anchors::toward(&at(bass, &hits), &at(kick, &kicks), |_| BEAT as f64 / 8.0);
    assert_eq!(anchors.pairs().len(), 3);
    let regions = [Retiming {
        clip: bass,
        transients: late.clone(),
        mode: Some(crate::FlexMode::Polyphonic),
    }];
    e.retime(&regions, Moves::Beginnings, "Align", &|onset| Onset {
        at: anchors.place(onset.at),
        ..onset
    })
    .unwrap();
    // The first one is the marker that holds the left edge.
    let begins = &e.begins(bass, &late)[1..];
    for (begin, beat) in [(begins[0], 1), (begins[1], 3), (begins[3], 5)] {
        assert!(
            (begin - beat * BEAT).abs() <= 1,
            "{begin} is not beat {beat}"
        );
    }
    assert!((begins[2] - 4 * BEAT).abs() < BEAT / 20, "it goes along");
}

#[test]
fn notes_of_somebody_else_stay_and_nothing_else_moves() {
    let mut band = Band::new(2);
    let track = band.editors[0].synth_track("Piano");
    let theirs = band.editors[0].straight_eighths(track, 0);
    band.sync_all();
    let e = &mut band.editors[1];
    let track = e.synth_track("Bass");
    let mine = e.straight_eighths(track, 0);
    let before = e.begins(mine, &[]);
    let grid = swing(BEAT / 2, 0.6);
    let result = e.bend(&[region(mine), region(theirs)], grid);
    assert!(matches!(result, Err(EditError::Locked { .. })));
    assert_eq!(e.begins(mine, &[]), before, "all or nothing");
    e.bend(&[region(mine)], grid).unwrap();
    band.sync_all();
    let heard = band.editors[0].begins(mine, &[]);
    assert_eq!(heard, band.editors[1].begins(mine, &[]));
    assert_ne!(heard, before);
}

/// Two microphones of one pass, in a group with Quantize Locked. The second one
/// hears every hit 90 frames later.
fn kit() -> (Editor, ClipId, ClipId) {
    let mut e = editor(0);
    let tracks = [e.audio_track(), e.audio_track()];
    let [x, y] = e
        .group("Record", |e| {
            let mut mic = |i: usize| e.add_recording(tracks[i], two_bars(1 + i as u8), 0, 0, "");
            Ok([mic(0)?, mic(1)?])
        })
        .unwrap();
    let group = e.add_group("Kit", 1, &tracks).unwrap();
    e.set_group_setting(group, Field::GROUP_QUANTIZE_LOCKED, true)
        .unwrap();
    (e, x, y)
}

const HITS: [i64; 4] = [17_800, 41_500, 66_000, 90_400];

fn mic(clip: ClipId, delay: i64) -> Retiming {
    Retiming {
        clip,
        transients: HITS.map(|hit| hit + delay).to_vec(),
        mode: Some(FlexMode::Polyphonic),
    }
}

fn map(e: &Editor, clip: ClipId) -> crate::FlexMap {
    let p = e.project();
    p.flex(p.clip(clip).unwrap().source)
}

fn to_the_beat(onset: Onset) -> Onset {
    Onset {
        at: (onset.at / BEAT as f64).round() * BEAT as f64,
        ..onset
    }
}

#[test]
fn microphones_of_a_locked_group_move_together() {
    for named in [&[0, 1][..], &[1, 0], &[0], &[1]] {
        let (mut e, x, y) = kit();
        let mics = [mic(x, 0), mic(y, 90)];
        let regions: Vec<_> = named.iter().map(|&i| mics[i].clone()).collect();
        let done = e
            .retime(&regions, Moves::Beginnings, "Quantize", &to_the_beat)
            .unwrap();
        assert_eq!(done.hits, 4);
        assert_eq!(map(&e, x), map(&e, y));
        let delay = [0, 90][named[0]];
        assert_eq!(map(&e, x).heard_at((17_800 + delay) as f64), 24_000.);
        for clip in [x, y] {
            let track = e.project().clip(clip).unwrap().track;
            let flex = e.project().track(track).unwrap().flex;
            assert_eq!(flex, Some(FlexMode::Slicing));
        }
        // Whichever is asked for next: all hits are there already.
        let markers = map(&e, x);
        for region in &mics {
            let again = e.retime(
                std::slice::from_ref(region),
                Moves::Beginnings,
                "Quantize",
                &to_the_beat,
            );
            assert_eq!(again.unwrap(), Retimed::default());
        }
        assert_eq!((map(&e, x), map(&e, y)), (markers.clone(), markers));
    }
}

#[test]
fn a_second_quantize_moves_the_same_hits_again() {
    let (mut e, x, y) = kit();
    e.quantize_audio(x, &HITS, BEAT, 1.).unwrap();
    let first = map(&e, x);
    // One marker for each hit, and the edges of the region.
    assert_eq!(first.points().len(), HITS.len() + 2);
    let clip = e.project().clip(y).unwrap().clone();
    let heard: Vec<_> = HITS.iter().map(|hit| (hit + 90, 1.)).collect();
    assert_eq!(e.project().onsets(&clip, &heard).len(), HITS.len() + 1);
    // Its markers hold what the second microphone has heard.
    e.quantize_audio(y, &HITS.map(|hit| hit + 90), BEAT, 1.)
        .unwrap();
    assert_eq!((map(&e, x), map(&e, y)), (first.clone(), first));
}

#[test]
fn partners_stay_partners_after_one_was_copied() {
    for undone in [false, true] {
        let (mut e, x, y) = kit();
        let track = e.project().clip(x).unwrap().track;
        let copy = ClipTarget {
            clip: x,
            track,
            start: 8 * BAR,
        };
        e.copy_clips(&[copy], false).unwrap();
        if undone {
            e.undo(crate::UndoScope::Edits).unwrap();
        }
        for _ in 0..2 {
            assert_eq!(e.quantize_partners(x).unwrap(), [y]);
            assert_eq!(e.quantize_partners(y).unwrap(), [x]);
            e.quantize_audio(x, &HITS, BEAT, 1.).unwrap();
            assert_eq!(map(&e, x), map(&e, y));
        }
    }
}

#[test]
fn a_locked_quantize_turns_no_reversed_region_round() {
    let (mut e, x, y) = kit();
    let track = e.project().clip(y).unwrap().track;
    let reversed = e.add_recording(track, two_bars(9), 8 * BAR, 0, "").unwrap();
    e.set_region_reverse(&[reversed], true).unwrap();
    let before = e.document().clone();
    let error = e.quantize_audio(x, &HITS, BEAT, 1.).unwrap_err();
    assert!(error.to_string().contains("Turn off Reverse"), "{error}");
    let regions = [mic(x, 0)];
    let error = e.retime(&regions, Moves::Beginnings, "Quantize", &to_the_beat);
    assert!(error.is_err());
    assert_eq!(*e.document(), before);
    e.set_region_reverse(&[reversed], false).unwrap();
    e.quantize_audio(x, &HITS, BEAT, 1.).unwrap();
}

fn old_loop(e: &mut Editor, id: ClipId) {
    // Earlier versions wrote only LOOP, leaving the end to follow the source.
    e.group("Loop", |e| {
        e.put(
            id,
            Field::LOOP,
            crate::Value::Loop(crate::Loop::Until(4 * BAR)),
        );
        Ok(())
    })
    .unwrap();
    assert!(e.project().clip(id).unwrap().is_open_ended);
}

#[test]
fn loop_pass_survives_change_and_still_sounds_four_times() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let id = e.add_midi_clip(track, 0, BAR, "").unwrap();
    let source = e.project().clip(id).unwrap().source;
    e.add_notes(source, &[note(3 * BEAT, BEAT, 60)]).unwrap();
    e.loop_clips(&[id], crate::Loop::Until(4 * BAR)).unwrap();
    let before = e.project().performance(track);
    assert_eq!(before.notes.len(), 4);
    let mut last = e.project().notes(source)[0];
    last.start += 6;
    e.change_notes(source, &[last], "Move").unwrap();
    assert_eq!(e.project().notes(source)[0], last);
    let after = e.project().performance(track);
    assert_eq!(after.notes.len(), 4);
    for (a, b) in before.notes.iter().zip(after.notes) {
        assert_eq!((b.start, b.end), (a.start + 6, a.end));
    }
    assert_eq!(e.span(id), (0, BAR));
    e.undo(UndoScope::Edits).unwrap();
    assert!(!e.project().clip(id).unwrap().is_open_ended);
    e.undo(UndoScope::Edits).unwrap();
    let clip = e.project().clip(id).unwrap();
    assert!(clip.is_open_ended && clip.looped == crate::Loop::Off);
    e.loop_clips(&[id], crate::Loop::UntilNext).unwrap();
    e.loop_clips(&[id], crate::Loop::Off).unwrap();
    e.add_notes(source, &[note(BAR, BEAT, 61)]).unwrap();
    assert_eq!(e.span(id), (0, BAR));
}

#[test]
fn loop_pass_of_an_old_alias_uses_its_own_pinned_end() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let other = e.synth_track("Piano");
    let id = e.chords(track, 0, BAR);
    let version = e.render(id).unwrap();
    let source = e.project().clip(id).unwrap().source;
    let alias = e
        .copy_clips(
            &[ClipTarget {
                clip: id,
                track: other,
                start: BEAT,
            }],
            true,
        )
        .unwrap()[0];
    e.pin_version(alias, Some(version)).unwrap();
    e.add_notes(source, &[note(BAR, BEAT, 62)]).unwrap();
    old_loop(&mut e, alias);
    e.save_loop_edges().unwrap();
    assert!(!e.project().clip(alias).unwrap().is_open_ended);
    assert_eq!(e.span(id), (0, 2 * BAR));
    e.pin_version(alias, None).unwrap();
    assert_eq!(e.span(alias), (BEAT, BEAT + BAR));
    e.undo(UndoScope::Edits).unwrap();
    assert!(!e.project().clip(alias).unwrap().is_open_ended);
}

#[test]
fn loop_pass_before_quantize_swing_humanize_and_record() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let id = e.add_midi_clip(track, 0, BAR, "").unwrap();
    let source = e.project().clip(id).unwrap().source;
    let ids = e
        .add_notes(source, &[note(3 * BEAT - 6, BEAT + 6, 60)])
        .unwrap();
    old_loop(&mut e, id);
    e.save_loop_edges().unwrap();
    for gesture in [
        "Quantize",
        "Swing",
        "Humanize",
        "Record",
        "Add",
        "Controller",
        "Delete",
    ] {
        match gesture {
            "Quantize" => e.quantize_notes(source, &ids, BEAT, 1.).unwrap(),
            "Swing" => {
                e.bend(&[region(id)], swing(BEAT, 0.6)).unwrap();
            }
            "Humanize" => {
                e.retime(&[region(id)], Moves::Beginnings, gesture, &|n| Onset {
                    at: n.at + 6.,
                    ..n
                })
                .unwrap();
            }
            "Record" => {
                e.record_midi(track, Some(id), 0, 2 * BAR, &[note(BAR - 1, BEAT, 61)], &[])
                    .unwrap();
            }
            "Add" => {
                e.add_notes(source, &[note(BAR - 1, BEAT, 61)]).unwrap();
            }
            "Controller" => {
                e.add_controls(
                    source,
                    &[NewControl::new(BAR + 1, ControlKind::Pressure, 0.5)],
                )
                .unwrap();
            }
            _ => e.delete_notes(source, &ids).unwrap(),
        }
        assert_eq!(e.span(id), (0, BAR), "{gesture}");
        assert!(!e.project().clip(id).unwrap().is_open_ended, "{gesture}");
        e.undo(UndoScope::Edits).unwrap();
        assert!(!e.project().clip(id).unwrap().is_open_ended);
    }
}

#[test]
fn loop_pass_is_kept_when_copying_and_splitting_old_regions() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let id = e.chords(track, 0, BAR);
    old_loop(&mut e, id);
    let copy = e
        .copy_clips(
            &[ClipTarget {
                clip: id,
                track,
                start: 4 * BAR,
            }],
            false,
        )
        .unwrap()[0];
    let right = e.split_clips(&[id], BEAT).unwrap()[0];
    for id in [copy, right] {
        let clip = e.project().clip(id).unwrap();
        assert!(!clip.is_open_ended);
        assert_eq!(clip.source_end, BAR);
    }
}

#[test]
fn loop_pass_stays_put_for_recording_but_can_be_trimmed() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let id = e.chords(track, 0, BAR);
    e.loop_clips(&[id], crate::Loop::UntilNext).unwrap();
    e.record_midi(track, Some(id), 0, 2 * BAR, &[note(BAR - 1, BEAT, 61)], &[])
        .unwrap();
    assert_eq!(e.span(id), (0, BAR));
    e.trim_right(&[(id, BAR + BEAT)]).unwrap();
    assert_eq!(e.span(id), (0, BAR + BEAT));
    let audio = e.audio_track();
    let take = e.add_recording(audio, two_bars(1), 0, 0, "").unwrap();
    e.loop_clips(&[take], crate::Loop::UntilNext).unwrap();
    assert!(e.project().clip(take).unwrap().is_open_ended);
}

#[test]
fn loop_pass_in_a_copied_section_keeps_the_old_edge() {
    let mut e = editor(0);
    let section = e.add_song_section("Verse", 4 * BAR).unwrap();
    let track = e.synth_track("Keys");
    let id = e.chords(track, 0, BAR);
    old_loop(&mut e, id);
    e.copy_song_sections(&[section], None).unwrap();
    let copy = e
        .project()
        .clips_on(track)
        .find(|c| c.start == 4 * BAR)
        .unwrap();
    assert_eq!(copy.repeats_until, 8 * BAR);
    assert!(!copy.is_open_ended);
}

#[test]
fn old_loop_pass_survives_agent_undo_after_a_longer_note_or_trim() {
    for trim in [false, true] {
        let mut e = editor(0);
        let track = e.synth_track("Keys");
        let id = e.chords(track, 0, BAR);
        let source = e.project().clip(id).unwrap().source;
        old_loop(&mut e, id);
        e.save_loop_edges().unwrap();
        let agent = crate::Agent {
            name: "Helper".into(),
            task: 1,
        };
        e.set_agent(Some(agent.clone()));
        let mut first = e.project().notes(source)[0];
        first.velocity = 70;
        e.change_notes(source, &[first], "Soften").unwrap();
        e.set_agent(None);
        let step = e.history().last().unwrap().id;
        if trim {
            e.trim_right(&[(id, 3 * BEAT)]).unwrap();
        } else {
            e.add_notes(source, &[note(BAR, BEAT, 64)]).unwrap();
        }
        e.undo_agent_changes(&[step], agent, 1).unwrap();
        assert_eq!(e.project().notes(source)[0].velocity, 100);
        assert_eq!(e.span(id), (0, if trim { 3 * BEAT } else { BAR }));
    }
}

#[test]
fn old_loop_pass_is_not_part_of_a_concurrent_velocity_edit() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let track = anna.synth_track("Keys");
    let id = anna.chords(track, 0, BAR);
    let source = anna.project().clip(id).unwrap().source;
    old_loop(anna, id);
    band.sync_all();
    band.editors[1].trim_right(&[(id, 3 * BEAT)]).unwrap();
    let anna = &mut band.editors[0];
    anna.rename_track(track, "Organ").unwrap();
    let mut first = anna.project().notes(source)[0];
    first.velocity = 70;
    anna.change_notes(source, &[first], "Soften").unwrap();
    band.sync_all();
    assert_eq!(band.editors[0].span(id), (0, 3 * BEAT));
    band.editors[0].undo(UndoScope::Edits).unwrap();
    assert_eq!(band.editors[0].project().notes(source)[0].velocity, 100);
}

#[test]
fn old_loop_pass_survives_a_hidden_track_and_two_simultaneous_repairs() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let track = anna.synth_track("Keys");
    let id = anna.chords(track, 0, BAR);
    let other = anna.synth_track("Organ");
    let source = anna.project().clip(id).unwrap().source;
    anna.copy_clips(
        &[ClipTarget {
            clip: id,
            track: other,
            start: 0,
        }],
        true,
    )
    .unwrap();
    old_loop(anna, id);
    band.sync_all();
    for e in &mut band.editors {
        e.save_loop_edges().unwrap();
        assert_eq!(
            e.history().last().unwrap().kind,
            crate::ChangeKind::Automatic
        );
    }
    band.sync_all();
    for e in &mut band.editors {
        e.save_loop_edges().unwrap();
        assert!(e.take_outgoing().is_empty());
    }
    band.editors[1].delete_tracks(&[track]).unwrap();
    band.sync_all();
    band.editors[0]
        .add_notes(source, &[note(BAR, BEAT, 64)])
        .unwrap();
    band.sync_all();
    band.editors[1].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    assert_eq!(band.editors[0].span(id), (0, BAR));
}

#[test]
fn old_loop_pass_is_kept_when_looping_is_turned_off() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let id = e.chords(track, 0, BAR);
    let source = e.project().clip(id).unwrap().source;
    old_loop(&mut e, id);
    e.save_loop_edges().unwrap();
    e.loop_clips(&[id], crate::Loop::Off).unwrap();
    e.add_notes(source, &[note(BAR, BEAT, 64)]).unwrap();
    assert_eq!(e.span(id), (0, BAR));
}

#[test]
fn a_late_release_pasted_inside_a_region_has_no_attack_to_quantize_or_retime() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = e.add_midi_clip(track, 0, BAR, "").unwrap();
    let source = e.project().clip(clip).unwrap().source;
    let at = BEAT + BEAT / 8;
    let mut tail = note(at, BEAT / 8, 60);
    tail.velocity = 0;
    tail.hold.from = Some(e.new_id());
    let ids = e.add_notes(source, &[tail, note(at, BEAT, 64)]).unwrap();
    assert_eq!(e.begins(clip, &[]), [at]);
    let starts = |e: &Editor| {
        let notes = e.project().notes(source);
        [60, 64].map(|key| notes.iter().find(|n| n.key == key).unwrap().start)
    };
    e.quantize_notes(source, &ids, BEAT, 1.).unwrap();
    let quantized = starts(&e);
    e.undo(UndoScope::Edits).unwrap();
    e.retime(&[region(clip)], Moves::Beginnings, "Humanize", &|o| Onset {
        at: o.at + 100.,
        ..o
    })
    .unwrap();
    assert_eq!((quantized, starts(&e)), ([at, BEAT], [at, at + 100]));
}
