//! Regions by track and time, and how often a large song is gone through.

use std::collections::{BTreeMap, BTreeSet};

use super::{BAR, BEAT, Band, Editor, check, editor, note, two_bars};
use crate::demo::SplitMix64;
use crate::playback::Halves;
use crate::project::{CLIP_VISITS, LOOP_REFRESHES, PASS_VISITS};
use crate::{
    Clip, ClipTarget, ControlKind, DragMode, EditError, Field, Loop, MidiEffect, NewControl,
    Placed, Project, Ticks, TrackKind, UndoScope, Value,
};

fn check_placement(project: &Project) {
    let mut tracks_with_clips = BTreeSet::new();
    for track in project.strips_in_order() {
        let mut clips: Vec<_> = project
            .clips()
            .filter(|clip| clip.track == track.id)
            .collect();
        clips.sort_by_key(|clip| (clip.start, clip.id));
        for clip in &clips {
            let later = clips.iter().map(|other| other.start);
            let next = later.filter(|start| *start > clip.start).min();
            assert_eq!(project.next_start(clip), next);
        }
        if !clips.is_empty() {
            tracks_with_clips.insert(track.id);
        }
        let mut through = 0;
        let expected: Vec<_> = clips
            .into_iter()
            .map(|clip| {
                through = through.max(clip.repeats_until);
                Placed {
                    id: clip.id,
                    start: clip.start,
                    end: clip.repeats_until,
                    through,
                }
            })
            .collect();
        assert_eq!(
            project.placed_on(track.id),
            expected.as_slice(),
            "track {:?}",
            track.id
        );
    }
    assert!(project.tracks_with_clips().eq(tracks_with_clips));
}

/// Whether what the project keeps beside its regions says the same as the regions. The random
/// songs ask this after each step: whoever changes a region in a new way has to tell its track.
pub(super) fn check_lists(project: &Project) {
    check_placement(project);
    let mut sharing = BTreeMap::<_, Vec<_>>::new();
    for clip in project
        .all_played()
        .filter(|c| c.kind == TrackKind::Instrument)
    {
        let key = (clip.track, clip.sound_from, clip.source);
        sharing.entry(key).or_default().push(clip);
    }
    sharing.retain(|_, clips| clips.len() > 1);
    let sharing = sharing.into_iter();
    let joined = sharing.map(|(key, clips)| (key, Halves::of(clips)));
    assert_eq!(project.joined, joined.collect());
}

#[test]
fn held_pedals_do_not_look_for_halves_once_per_region() {
    const REGIONS: usize = 256;
    let region = |e: &mut Editor, track, start, length| {
        let clip = e.chords(track, start, length);
        let pedal = NewControl::new(0, ControlKind::Controller(64), 1.0);
        let source = e.project().clip(clip).unwrap().source;
        e.add_controls(source, &[pedal]).unwrap();
        clip
    };
    let check_looks = |e: &Editor, kind, most: usize| {
        let project = e.project();
        assert_eq!(project.clips().len(), REGIONS);
        for _ in 0..2 {
            CLIP_VISITS.set(0);
            let jobs = project.render_jobs(e.me(), |_| true, |_| true);
            let looks = CLIP_VISITS.get();
            assert!(!jobs.is_empty(), "{kind}");
            assert!(looks < most, "{kind}: {looks} looks");
        }
    };
    for aliases in [false, true] {
        let mut e = editor(0);
        let track = e.synth_track("Synth");
        let first = region(&mut e, track, 0, BAR);
        if aliases {
            let targets: Vec<_> = (1..REGIONS)
                .map(|n| ClipTarget {
                    clip: first,
                    track,
                    start: n as Ticks * BAR,
                })
                .collect();
            e.copy_clips(&targets, true).unwrap();
        } else {
            for n in 1..REGIONS {
                region(&mut e, track, n as Ticks * BAR, BAR);
            }
        }
        check_looks(
            &e,
            if aliases {
                "aliases"
            } else {
                "separate sources"
            },
            4 * REGIONS,
        );
    }

    let mut e = editor(0);
    let track = e.synth_track("Synth");
    let mut right = region(&mut e, track, 0, REGIONS as Ticks * BAR);
    for n in 1..REGIONS {
        right = e.split_clips(&[right], n as Ticks * BAR).unwrap()[0];
    }
    check_looks(&e, "split halves", 4 * REGIONS);

    // Each region plays four times, up to the next one.
    let mut e = editor(0);
    let track = e.synth_track("Synth");
    let first = region(&mut e, track, 0, BAR);
    e.loop_clips(&[first], Loop::Until(4 * BAR)).unwrap();
    let targets: Vec<_> = (1..REGIONS)
        .map(|n| ClipTarget {
            clip: first,
            track,
            start: n as Ticks * 4 * BAR,
        })
        .collect();
    e.copy_clips(&targets, true).unwrap();
    assert!(e.project().clips().all(|c| c.passes().count() == 4));
    check_looks(&e, "loops", 16 * REGIONS);
}

#[test]
fn midi_effects_do_not_look_at_the_track_once_per_region() {
    const REGIONS: usize = 256;
    let mut e = editor(0);
    let track = e.synth_track("Synth");
    e.insert_midi_effect(track, MidiEffect::Arpeggiator, None)
        .unwrap();
    for n in 0..REGIONS {
        let clip = e.add_midi_clip(track, n as Ticks * BAR, BAR, "").unwrap();
        let source = e.project().clip(clip).unwrap().source;
        e.add_notes(source, &[note(n as Ticks, BEAT, 60)]).unwrap();
    }

    for _ in 0..2 {
        CLIP_VISITS.set(0);
        let jobs = e.project().render_jobs(e.me(), |_| true, |_| true);
        let looks = CLIP_VISITS.get();
        assert_eq!(jobs.len(), REGIONS);
        assert!(looks < 4 * REGIONS, "{looks} looks");
    }
}

#[test]
fn dropping_into_gaps_only_looks_at_nearby_regions() {
    const EXISTING: Ticks = 1024;
    const MOVED: Ticks = 256;
    let copies = |clip, track, count, step| {
        (1..count)
            .map(|n| ClipTarget {
                clip,
                track,
                start: n * step,
            })
            .collect::<Vec<_>>()
    };
    for step in [2 * BAR, 0] {
        let mut e = editor(0);
        let from = e.audio_track();
        let to = e.audio_track();
        let bed = e.add_recording(to, two_bars(1), 0, 0, "").unwrap();
        let first = e.add_recording(from, two_bars(2), 0, 0, "").unwrap();
        e.copy_clips(&copies(bed, to, EXISTING, 4 * BAR), false)
            .unwrap();
        let rest = e
            .copy_clips(&copies(first, from, MOVED, step), false)
            .unwrap();
        let before = e.project().clone();
        let targets: Vec<_> = std::iter::once(first)
            .chain(rest)
            .zip(0..MOVED)
            .map(|(clip, n)| ClipTarget {
                clip,
                track: to,
                start: 2 * BAR + 2 * n * step,
            })
            .collect();
        let (overlap, _) = e
            .preview(|e| {
                e.drag_regions(&targets, false, false, DragMode::Overlap)
                    .map(drop)
            })
            .unwrap();
        for mode in [DragMode::NoOverlap, DragMode::XFade] {
            CLIP_VISITS.set(0);
            e.drag_regions(&targets, false, false, mode).unwrap();
            let looks = CLIP_VISITS.get();
            assert!(
                looks < 8 * (EXISTING + MOVED) as usize,
                "{mode:?}, source spacing {step}: {looks} looks"
            );
            assert_eq!(e.project(), &overlap);
            e.undo(UndoScope::Edits).unwrap();
            assert_eq!(e.project(), &before);
        }
    }
}

#[test]
fn an_edit_does_not_go_through_the_passes_of_loops() {
    let mut e = editor(0);
    let track = e.synth_track("Synth");
    let first = e.chords(track, 0, BEAT);
    let targets: Vec<_> = (1..8)
        .map(|n| ClipTarget {
            clip: first,
            track,
            start: n * 1000 * BEAT,
        })
        .collect();
    let mut loops = e.copy_clips(&targets, true).unwrap();
    loops.push(first);
    let until = |id| {
        let start = e.project().clip(id).unwrap().start;
        (id, Loop::Until(start + 1000 * BEAT))
    };
    let looped: Vec<_> = loops.into_iter().map(until).collect();
    e.loop_each("Loop Region", &looped).unwrap();
    let small = e.add_midi_clip(track, 8000 * BEAT, BEAT, "").unwrap();

    PASS_VISITS.set(0);
    e.move_clips(&[ClipTarget {
        clip: small,
        track,
        start: 8001 * BEAT,
    }])
    .unwrap();
    let passes = PASS_VISITS.get();
    assert!(passes < 100, "{passes} passes");
}

/// Goes through all regions for each pass, also of regions that are not in the song like this:
/// with each other source, and with the first half of what it shows.
fn check_halves(project: &Project) {
    let sources: BTreeSet<_> = project.clips().map(|c| c.source).collect();
    let asked = project.clips().flat_map(|c| {
        let with = |&source| Clip {
            source,
            ..c.clone()
        };
        let length = (c.length + 1) / 2;
        let shorter = Clip {
            length,
            repeats_until: c.repeats_until - (c.length - length),
            ..c.clone()
        };
        sources.iter().map(with).chain([shorter])
    });
    for c in asked {
        for (pass, end) in c.passes() {
            let zero = pass - c.source_start;
            let others = project.clips().filter(|other| {
                (other.track, other.sound_from, other.source) == (c.track, c.sound_from, c.source)
                    && other.id != c.id
                    && !other.muted
                    && other.pinned.is_none()
            });
            let mut others: Vec<_> = others
                .filter_map(|other| {
                    let from = zero + other.source_start;
                    let is_pass = (from - other.start) % other.length == 0;
                    (from >= other.start && from < other.repeats_until && is_pass)
                        .then(|| (from, (from + other.length).min(other.repeats_until)))
                })
                .collect();
            others.sort_unstable();
            let before = others.iter().rev().fold(pass, |from, other| {
                let touches = other.0 < from && from <= other.1;
                if touches { other.0 } else { from }
            });
            let behind = others.iter().fold(end, |to, other| {
                let touches = other.0 <= to;
                if touches { to.max(other.1) } else { to }
            });
            assert_eq!(
                project.unbroken(&c, pass),
                (before, behind),
                "{c:?} at {pass}"
            );
        }
    }
}

#[test]
fn halves_are_found_as_by_going_through_all_regions() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let track = e.synth_track("Keys");
    let other = e.synth_track("Organ");
    let left = e.chords(track, 0, 3 * BAR);
    let version = e.render(left).unwrap();
    let middle = e.split_clips(&[left], BAR).unwrap()[0];
    let right = e.split_clips(&[middle], 2 * BAR).unwrap()[0];
    let alias = |e: &mut Editor, clip, track, start| {
        e.copy_clips(&[ClipTarget { clip, track, start }], true)
            .unwrap()[0]
    };
    let pinned = alias(e, middle, track, BAR);
    e.pin_version(pinned, Some(version)).unwrap();
    let after_loop = alias(e, middle, track, 4 * BAR);
    e.mute_clips(&[middle], true).unwrap();
    e.loop_clips(&[left], Loop::Until(4 * BAR)).unwrap();
    let overlap = alias(e, right, track, 2 * BAR);
    e.trim_left(&[(overlap, 2 * BAR - BEAT)]).unwrap();
    let on_other = alias(e, right, other, 2 * BAR);
    let another_take = e.chords(other, 0, 2 * BAR);

    band.sync_all();
    let e = &mut band.editors[1];
    let borrowed = alias(e, middle, other, BAR);
    e.mute_clips(&[borrowed], false).unwrap();
    band.sync_all();
    let project = band.editors[0].project();
    let clip = |id| project.clip(id).unwrap();
    assert_eq!(clip(borrowed).sound_from, track);
    assert_eq!(clip(on_other).sound_from, other);
    assert_eq!(project.unbroken(clip(left), 0), (0, BAR));
    assert_eq!(project.unbroken(clip(middle), BAR), (0, 3 * BAR));
    assert_eq!(project.unbroken(clip(pinned), BAR), (0, 3 * BAR));
    assert_eq!(
        project.unbroken(clip(after_loop), 4 * BAR),
        (3 * BAR, 5 * BAR)
    );
    // A template asks what a region would play with another of its takes. Here only one
    // region on the track has that source.
    let source = clip(on_other).source;
    let with_it = Clip {
        source,
        ..clip(another_take).clone()
    };
    assert_eq!(project.unbroken(&with_it, 0), (0, 3 * BAR));

    check_halves(project);
}

#[test]
fn halves_are_found_between_loops_that_are_cut_and_moved() {
    for seed in 0..60 {
        let mut rng = SplitMix64(seed);
        let mut e = editor(0);
        let track = e.synth_track("Keys");
        let first = e.chords(track, 0, 4 * BEAT);
        for _ in 0..24 {
            let clips: Vec<_> = e.project().clips().map(|c| (c.id, c.start)).collect();
            let (clip, at) = clips[rng.below(clips.len() as u64) as usize];
            let mut beats = |most| (1 + rng.below(most) as Ticks) * BEAT;
            // Some of these are refused, such as a cut at the edge.
            let _ = match beats(6) / BEAT {
                1 => {
                    let start = beats(24);
                    e.copy_clips(&[ClipTarget { clip, track, start }], true)
                        .map(drop)
                }
                2 => e.split_clips(&[clip], at + beats(4)).map(drop),
                3 => {
                    let start = (at + beats(8) - 4 * BEAT).max(0);
                    e.move_clips(&[ClipTarget { clip, track, start }]).map(drop)
                }
                4 => e.mute_clips(&[clip], beats(3) == BEAT),
                _ => e.loop_clips(&[clip], Loop::Until(at + beats(16))),
            };
        }
        e.mute_clips(&[first], false).unwrap();
        check_halves(e.project());
        check(&e);
    }
}

#[test]
fn a_chain_of_loops_is_gone_through_once() {
    const PIECES: Ticks = 64;
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let whole = e.chords(track, 0, PIECES * BEAT);
    let mut pieces = vec![whole];
    for n in 1..PIECES {
        let right = e.split_clips(&[*pieces.last().unwrap()], n * BEAT).unwrap()[0];
        pieces.push(right);
    }
    let end = (PIECES + 1) * BEAT;
    e.loop_clips(&pieces, Loop::Until(end)).unwrap();
    let project = e.project();
    let last = project.clip(pieces[pieces.len() - 1]).unwrap();
    CLIP_VISITS.set(0);
    assert_eq!(project.unbroken(last, last.start), (0, PIECES * BEAT));
    assert_eq!(CLIP_VISITS.get(), pieces.len());
}

#[test]
fn the_last_of_very_many_passes_goes_on_behind_the_loop() {
    // Playback stops after 100,000 passes, but the files of the regions do not depend on that.
    let end = 200_003 * BEAT;
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let first = e.chords(track, 0, 2 * BEAT);
    let start = end - BEAT;
    let behind = e
        .copy_clips(
            &[ClipTarget {
                clip: first,
                track,
                start,
            }],
            true,
        )
        .unwrap()[0];
    e.trim_left(&[(behind, end)]).unwrap();
    e.loop_clips(&[first], Loop::Until(end)).unwrap();
    let project = e.project();
    let behind = project.clip(behind).unwrap();
    assert_eq!(project.unbroken(behind, end), (end - BEAT, end + BEAT));
}

#[test]
fn regions_of_a_track_are_listed_in_time() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let [from, to] =
        ["From", "To"].map(|name| e.add_track(TrackKind::Instrument, name, None).unwrap());
    let moved = e.add_midi_clip(from, 0, 2 * BAR, "").unwrap();
    let before = e.add_midi_clip(to, 0, 2 * BAR, "").unwrap();
    e.add_midi_clip(to, 0, BAR, "").unwrap();
    let audio = e.audio_track();
    e.add_recording(audio, two_bars(1), 7 * BAR, 0, "").unwrap();
    let song_end = e.project().end();

    let check_both = |band: &mut Band| {
        check_placement(band.editors[0].project());
        band.sync_all();
        check_placement(band.editors[1].project());
    };
    check_both(&mut band);

    band.editors[0]
        .move_clips(&[ClipTarget {
            clip: moved,
            track: to,
            start: 4 * BAR,
        }])
        .unwrap();
    check_both(&mut band);

    band.editors[0].trim_left(&[(moved, 5 * BAR)]).unwrap();
    check_both(&mut band);

    band.editors[0]
        .loop_clips(&[before], Loop::UntilNext)
        .unwrap();
    check_both(&mut band);
    let loop_end = |band: &Band| {
        band.editors[0]
            .project()
            .clip(before)
            .unwrap()
            .repeats_until
    };
    assert_eq!(loop_end(&band), 5 * BAR);

    band.editors[0].delete_clips(&[moved]).unwrap();
    check_both(&mut band);
    assert_eq!(loop_end(&band), song_end);

    band.editors[0].undo(UndoScope::Edits).unwrap();
    check_both(&mut band);
    assert_eq!(loop_end(&band), 5 * BAR);

    band.editors[0].redo(UndoScope::Edits).unwrap();
    check_both(&mut band);
    assert_eq!(loop_end(&band), song_end);
}

#[test]
fn partners_are_found_without_the_other_regions() {
    let mut e = editor(0);
    let mut tracks = ["One", "Two", "Three", "Four"]
        .map(|name| e.add_track(TrackKind::Instrument, name, None).unwrap());
    tracks.sort_unstable();
    let [_, doubled, short_a, short_b] = tracks;
    e.add_group("Kit", 1, &tracks).unwrap();
    // Put a muted region on top of another, and make two tracks start with shorter regions.
    for track in tracks {
        for bar in 0..64 {
            let muted = track == doubled && bar == 1;
            let start = if muted { 0 } else { bar * BAR };
            let length = if start == 0 && [short_a, short_b].contains(&track) {
                BEAT
            } else {
                BAR
            };
            let clip = e.add_midi_clip(track, start, length, "").unwrap();
            if muted {
                e.mute_clips(&[clip], true).unwrap();
            }
        }
    }

    let project = e.project();
    let mut looks = 0;
    for clip in project.clips() {
        let expected: Vec<_> = tracks
            .into_iter()
            .filter(|&track| track != clip.track)
            .flat_map(|track| project.clips().filter(move |other| other.track == track))
            .filter(|other| (other.start, other.length) == (clip.start, clip.length))
            .map(|other| other.id)
            .collect();
        CLIP_VISITS.set(0);
        let found: Vec<_> = project.partners(clip).collect();
        looks += CLIP_VISITS.get();
        assert_eq!(found, expected, "partners of {:?}", clip.id);
    }
    assert_eq!(looks, 256 * 3);
}

#[test]
fn a_drag_of_many_loops_is_one_edit() {
    let mut e = editor(0);
    let audio = e.audio_track();
    let midi = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let mut looped = Vec::new();
    for n in 0..32 {
        let start = i64::from(n) * 4 * BAR;
        let recording = e
            .add_recording(audio, two_bars(n), start, start, "")
            .unwrap();
        let notes = e.add_midi_clip(midi, start, BAR, "").unwrap();
        let until = Loop::Until(start + 3 * BAR);
        looped.extend([(recording, until), (notes, until)]);
    }
    let first = looped[0].0;
    e.loop_clips(&[first], Loop::Until(3 * BAR)).unwrap();
    looped[0].1 = Loop::Off;
    let before = e.project().clone();

    let label = "Loop Region";
    LOOP_REFRESHES.set(0);
    e.group(label, |e| {
        looped
            .iter()
            .try_for_each(|&(id, mode)| e.loop_clips(&[id], mode))
    })
    .unwrap();
    assert_eq!(LOOP_REFRESHES.get(), 64);
    let one_by_one = e.outgoing().last().unwrap().writes.clone();
    assert!(one_by_one.iter().any(|write| write.field == Field::RIGHT));
    assert!(
        one_by_one
            .iter()
            .any(|write| write.field == Field::LOOP && write.value == Value::Unset)
    );
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(*e.project(), before);

    LOOP_REFRESHES.set(0);
    e.loop_each(label, &looped).unwrap();
    assert_eq!(LOOP_REFRESHES.get(), 1);
    assert_eq!(e.outgoing().last().unwrap().writes, one_by_one);
    check(&e);
    assert_eq!(e.undo(UndoScope::Edits).unwrap(), label);
    assert_eq!(*e.project(), before);
    check(&e);
}

#[test]
fn a_loop_behind_the_end_of_the_song_is_no_edit_of_a_frozen_track() {
    let song = || {
        let mut e = editor(0);
        let frozen = e.audio_track();
        let other = e.audio_track();
        let muted = e.add_recording(frozen, two_bars(1), 0, 0, "Muted").unwrap();
        let audible = e
            .add_recording(frozen, two_bars(2), 2 * BAR, 2 * BAR, "Audible")
            .unwrap();
        let last = e
            .add_recording(other, two_bars(3), 6 * BAR, 6 * BAR, "Last")
            .unwrap();
        e.mute_clips(&[muted], true).unwrap();
        e.loop_clips(&[audible], Loop::UntilNext).unwrap();
        assert_eq!(e.project().clip(audible).unwrap().repeats_until, 8 * BAR);
        assert!(e.project().freeze_key(frozen).is_some());
        e.set_frozen([frozen].into());
        (
            e,
            [(last, Loop::Until(12 * BAR)), (muted, Loop::Until(5 * BAR))],
        )
    };

    for other_first in [true, false] {
        let (mut one_by_one, mut loops) = song();
        let (mut together, _) = song();
        if !other_first {
            loops.reverse();
        }
        let label = "Loop Region";
        let expected = one_by_one.group(label, |e| {
            loops
                .iter()
                .try_for_each(|&(id, mode)| e.loop_clips(&[id], mode))
        });
        let actual = together.loop_each(label, &loops);
        match (expected, actual) {
            (Ok(()), Ok(())) => assert!(other_first),
            (Err(EditError::Frozen(expected)), Err(EditError::Frozen(actual))) => {
                assert!(!other_first);
                assert_eq!(actual, expected);
            }
            results => panic!("different results for the same loops: {results:?}"),
        }
        assert_eq!(together.project(), one_by_one.project());
        check(&together);
    }
}

#[test]
#[ignore = "measures the cost of a note edit in a long song"]
fn cost_of_regions_on_a_main_track() {
    use super::stack_regions::summing_stack;
    use crate::{ClipId, SourceId, TrackId, offer_stack_regions};
    use std::time::Instant;

    offer_stack_regions();
    let best = |e: &mut Editor, source: SourceId| {
        let id = e.project().notes(source)[0].id;
        (0..20)
            .map(|i| {
                let semitones = if i % 2 == 0 { 1 } else { -1 };
                let start = Instant::now();
                e.move_notes(source, &[id], 0, semitones).unwrap();
                start.elapsed()
            })
            .min()
            .unwrap()
            .as_secs_f64()
            * 1000.
    };
    let source_of = |e: &Editor, clip: ClipId| e.project().clip(clip).unwrap().source;
    for n in [3, 16, 64] {
        for aliases in [false, true] {
            let mut e = editor(0);
            let mut instrument = || e.add_track(TrackKind::Instrument, "", None).unwrap();
            let tracks: Vec<TrackId> = (0..n).map(|_| instrument()).collect();
            let outside = instrument();
            let main = summing_stack(&mut e, &tracks);
            for &track in &tracks {
                for i in 0..20 {
                    e.chords(track, (i * 25 + 1) * BAR, BAR);
                }
            }
            let other = e.chords(outside, 0, BAR);
            let origin = if aliases { outside } else { main };
            let regions: Vec<_> = (0..500)
                .map(|bar| e.chords(origin, bar * BAR, BAR))
                .collect();
            let source = source_of(&e, regions[250]);
            if aliases {
                for track in tracks {
                    let copies: Vec<_> = regions
                        .iter()
                        .enumerate()
                        .map(|(bar, &clip)| ClipTarget {
                            clip,
                            track,
                            start: bar as Ticks * BAR,
                        })
                        .collect();
                    e.copy_clips(&copies, true).unwrap();
                }
                e.delete_clips(&regions).unwrap();
            }

            let other = source_of(&e, other);
            let layout = if aliases { "aliases" } else { "main track" };
            let shared_ms = best(&mut e, source);
            let other_ms = best(&mut e, other);
            println!(
                "{n:2} players, {layout:10}: shared {shared_ms:7.2} ms, other {other_ms:7.2} ms"
            );
        }
    }
}
