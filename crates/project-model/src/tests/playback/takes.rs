//! Take folders: recording over something, and choosing from what was recorded.

use crate::demo::SplitMix64;
use crate::tests::*;
use crate::{
    Bpm, Choice, ClipTarget, CompPart, EditError, FlexMode, FlexPoint, Loop, NewTake, NewTakes,
    OverlappingAudio, Stroke, TICKS_PER_SHOWN_TICK, TakeFolder, TakeId, UndoScope,
};

/// Frames of a bar at the tempo of a new project.
const BAR_FRAMES: i64 = 96_000;

/// These passes of one recording, from bar to bar.
fn passes(file: u8, passes: &[(f64, f64)]) -> NewTakes {
    let mut frame = 0.0;
    let takes = passes.iter().map(|(start, end)| {
        let take = NewTake {
            start: (start * BAR as f64) as Ticks,
            end: (end * BAR as f64) as Ticks,
            frame,
        };
        frame += (end - start) * BAR_FRAMES as f64;
        take
    });
    NewTakes {
        file: hash(file),
        bpm: Bpm::default(),
        takes: takes.collect(),
        frames: 40 * BAR_FRAMES as u64,
    }
}

impl Editor {
    fn record(&mut self, track: TrackId, new: &NewTakes) -> Vec<ClipId> {
        self.record_takes(track, new, "Voice").unwrap()
    }

    /// As regions of their own.
    fn record_apart(&mut self, track: TrackId, new: &NewTakes) -> Vec<ClipId> {
        let tempo = new.bpm.into();
        self.record_takes_over(track, new, "Voice", &tempo, OverlappingAudio::NewRegion)
            .unwrap()
    }

    /// Up to the right end of the punch range.
    fn punch(&mut self, track: TrackId, new: &NewTakes) -> Vec<ClipId> {
        let (tempo, mode) = (new.bpm.into(), OverlappingAudio::TakeFolder);
        let end = new.takes.iter().map(|take| take.end).max();
        self.place_recording(track, new, "Voice", &tempo, mode, crate::MAX_TIME, end)
            .unwrap()
    }

    fn takes(&self, clip: ClipId) -> TakeFolder {
        let clip = self.project().clip(clip).unwrap();
        self.project().takes_of(clip).unwrap().clone()
    }

    fn plays(&self, clip: ClipId) -> String {
        let chosen = self.project().clip(clip).unwrap().chosen.unwrap();
        self.takes(clip).name_of(chosen.choice).to_owned()
    }

    /// What is heard: from bar to bar, the file, and the bar of the file.
    fn heard(&self, track: TrackId) -> Vec<(f64, f64, u8, f64)> {
        let bars = |ticks: Ticks| ticks as f64 / BAR as f64;
        let spans = self.project().audio_spans(track).into_iter();
        let spans = spans.map(|span| {
            assert_eq!(span.frames as f64, bars(span.end - span.start) * 96_000.0);
            let first = span.first_frame as f64 / BAR_FRAMES as f64;
            (bars(span.start), bars(span.end), span.file.0[0], first)
        });
        spans.collect()
    }

    /// The same of one file. The others can be stretched.
    fn heard_of(&self, track: TrackId, file: u8) -> Vec<(f64, f64, u8, f64)> {
        let bars = |ticks: Ticks| ticks as f64 / BAR as f64;
        let spans = self.project().audio_spans(track).into_iter();
        let spans = spans.filter(|span| span.file == hash(file)).map(|span| {
            let first = span.first_frame as f64 / BAR_FRAMES as f64;
            (bars(span.start), bars(span.end), file, first)
        });
        spans.collect()
    }

    fn take(&self, clip: ClipId, index: usize) -> TakeId {
        self.takes(clip).takes[index].id
    }
}

fn stroke(start: f64, end: f64, take: Option<TakeId>) -> Stroke {
    Stroke {
        start: (start * BAR as f64) as Ticks,
        end: (end * BAR as f64) as Ticks,
        take,
    }
}

#[test]
fn every_pass_of_a_cycle_is_a_take_and_the_last_one_plays() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clips = e.record(track, &passes(1, &[(2.0, 4.0), (2.0, 4.0), (2.0, 4.0)]));
    let [clip] = clips[..] else { panic!() };
    assert_eq!(e.project().clips().count(), 1);
    assert_eq!(e.span(clip), (2 * BAR, 4 * BAR));
    let folder = e.takes(clip);
    let names: Vec<_> = folder.takes.iter().map(|take| &take.name).collect();
    assert_eq!(names, ["Take 1", "Take 2", "Take 3"]);
    assert!(folder.takes.iter().all(|take| take.author == e.me()));
    assert_eq!(e.plays(clip), "Take 3");
    assert_eq!(e.heard(track), [(2.0, 4.0, 1, 4.0)]);

    e.choose_take(clip, Choice::Take(folder.takes[0].id))
        .unwrap();
    assert_eq!(e.heard(track), [(2.0, 4.0, 1, 0.0)]);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.heard(track), [(2.0, 4.0, 1, 4.0)]);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.project().clips().count(), 0);
    e.redo(UndoScope::Edits).unwrap();
    assert_eq!(e.heard(track), [(2.0, 4.0, 1, 4.0)]);
    assert_eq!(e.takes(clip), folder);
}

#[test]
fn a_last_pass_that_stops_early_is_completed_by_the_one_before() {
    let mut e = editor(0);
    let track = e.audio_track();
    // It begins in the middle of the cycle and ends after a quarter of it.
    let clips = e.record(track, &passes(1, &[(2.0, 4.0), (0.0, 4.0), (0.0, 1.0)]));
    assert_eq!(e.plays(clips[0]), "Comp A");
    assert_eq!(
        e.heard(track),
        [(0.0, 1.0, 1, 6.0), (1.0, 4.0, 1, 3.0)],
        "the third pass, then the second"
    );
    let first = Choice::Take(e.take(clips[0], 0));
    e.choose_take(clips[0], first).unwrap();
    assert_eq!(e.heard(track), [(2.0, 4.0, 1, 0.0)], "it has no beginning");
}

#[test]
fn what_is_played_only_once_needs_no_takes() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clips = e.record(track, &passes(1, &[(3.0, 4.0), (0.0, 2.0)]));
    assert_eq!(clips.len(), 2);
    assert!(e.project().clips().all(|clip| clip.chosen.is_none()));
    assert_eq!(e.heard(track), [(0.0, 2.0, 1, 1.0), (3.0, 4.0, 1, 0.0)]);
}

#[test]
fn recording_over_a_region_replaces_only_what_was_recorded() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 8.0)]))[0];
    let copy = e.copy_clips(
        &[ClipTarget {
            clip,
            track,
            start: 10 * BAR,
        }],
        false,
    );
    let copy = copy.unwrap()[0];
    assert_eq!(e.record(track, &passes(2, &[(4.0, 6.0)])), [clip]);
    assert_eq!(e.plays(clip), "Comp A");
    assert_eq!(
        e.heard(track),
        [
            (0.0, 4.0, 1, 0.0),
            (4.0, 6.0, 2, 0.0),
            (6.0, 8.0, 1, 6.0),
            (10.0, 18.0, 1, 0.0)
        ]
    );
    assert!(e.project().clip(copy).unwrap().chosen.is_none());

    // Over the end, and then over all of it.
    e.record(track, &passes(3, &[(5.0, 9.0)]));
    assert_eq!(e.plays(clip), "Comp B");
    assert_eq!(
        e.heard(track)[..3],
        [(0.0, 4.0, 1, 0.0), (4.0, 5.0, 2, 0.0), (5.0, 9.0, 3, 0.0)]
    );
    let comp = e.takes(clip).comps[0].clone();
    e.record(track, &passes(4, &[(0.0, 9.0)]));
    assert_eq!(e.plays(clip), "Take 4");
    assert_eq!(e.heard(track)[0], (0.0, 9.0, 4, 0.0));
    assert_eq!(e.takes(clip).comps[0], comp, "the old comp is still there");
    assert_eq!(e.span(clip), (0, 9 * BAR));
}

#[test]
fn a_recording_over_several_regions_goes_into_all_of_them() {
    let mut e = editor(0);
    let track = e.audio_track();
    let first = e.record(track, &passes(1, &[(1.0, 3.0)]))[0];
    let second = e.record(track, &passes(2, &[(5.0, 7.0)]))[0];
    let third = e.record(track, &passes(3, &[(8.5, 12.0)]))[0];
    // It stops half a bar into the third one, whose beginning stays.
    let clips = e.record(track, &passes(4, &[(0.0, 9.0), (0.0, 9.0)]));
    assert_eq!(clips, [first, second]);
    assert_eq!(
        e.heard(track),
        [(0.0, 8.5, 4, 9.0), (8.5, 12.0, 3, 0.0)],
        "without a seam between the two"
    );
    for clip in clips {
        assert_eq!(e.takes(clip).takes.len(), 3);
        let old = Choice::Take(e.take(clip, 0));
        e.choose_take(clip, old).unwrap();
    }
    assert!(e.project().clip(third).unwrap().chosen.is_none());
    assert_eq!(
        e.heard(track),
        [(1.0, 3.0, 1, 0.0), (5.0, 7.0, 2, 0.0), (8.5, 12.0, 3, 0.0)]
    );
}

/// Where a recording can lie over a region from bar 4 to bar 8, and what is heard then.
/// The third is the file, and the fourth is the bar of the file.
type Overlap = (&'static str, (f64, f64), &'static [(f64, f64, u8, f64)]);
const OVERLAPS: [Overlap; 5] = [
    (
        "the last half bar",
        (7.5, 10.0),
        &[(4.0, 7.5, 1, 0.0), (7.5, 10.0, 2, 0.0)],
    ),
    (
        "the last half bar and no more",
        (7.5, 8.0),
        &[(4.0, 7.5, 1, 0.0), (7.5, 8.0, 2, 0.0)],
    ),
    (
        "the middle",
        (5.0, 6.5),
        &[(4.0, 5.0, 1, 0.0), (5.0, 6.5, 2, 0.0), (6.5, 8.0, 1, 2.5)],
    ),
    (
        "the first two bars",
        (2.0, 6.0),
        &[(2.0, 6.0, 2, 0.0), (6.0, 8.0, 1, 2.0)],
    ),
    ("all of it", (3.0, 9.0), &[(3.0, 9.0, 2, 0.0)]),
];

#[test]
fn every_overlap_makes_a_take_however_short_it_is() {
    for (what, pass, expected) in OVERLAPS {
        let mut e = editor(0);
        let track = e.audio_track();
        let old = e.record(track, &passes(1, &[(4.0, 8.0)]))[0];
        let before = e.project().clip(old).cloned();
        assert_eq!(e.record(track, &passes(2, &[pass])), [old], "{what}");
        assert_eq!(e.project().clips().count(), 1, "{what}");
        assert_eq!(e.heard(track), expected, "{what}");
        // The folder has all of the recording, and has grown to hold it.
        let folder = e.takes(old);
        assert_eq!(folder.takes.len(), 2, "{what}");
        let bars = |ticks: Ticks| ticks as f64 / BAR as f64;
        let take = &folder.takes[1];
        assert_eq!(bars(take.end - take.start), pass.1 - pass.0, "{what}");
        let (start, end) = e.span(old);
        let grown = (pass.0.min(4.0), pass.1.max(8.0));
        assert_eq!((bars(start), bars(end)), grown, "{what}");
        check(&e);
        e.undo(UndoScope::Edits).unwrap();
        assert_eq!(e.project().clip(old).cloned(), before, "{what}");
        assert_eq!(e.heard(track), [(4.0, 8.0, 1, 0.0)], "{what}");
    }
}

#[test]
fn stopping_late_leaves_the_next_region_as_it_is() {
    for before in [false, true] {
        let mut e = editor(0);
        let track = e.audio_track();
        let next = e.record(track, &passes(1, &[(4.0, 8.0)]))[0];
        e.set_clip_fades(&[next], 1_000., 0.).unwrap();
        e.set_clip_gain(&[next], -12.).unwrap();
        e.set_region_transpose(&[next], 5).unwrap();
        let old = e.project().clip(next).cloned();
        let sound = e.project().audio_spans(track);
        let first = before.then(|| e.record(track, &passes(2, &[(0.0, 3.0)]))[0]);
        // Half a bar before the end of one, and a little into the other.
        let new = e.record(track, &passes(3, &[(2.5, 4.25)]));
        assert_eq!(new.len(), 1);
        assert_eq!(first.is_some_and(|first| new == [first]), before);
        assert_eq!(e.project().clip(next).cloned(), old);
        let spans = e.project().audio_spans(track);
        assert_eq!(spans[spans.len() - 1..], sound);
        // What was recorded has none of its settings.
        let recorded = &spans[spans.len() - 2];
        assert_eq!((recorded.start, recorded.end), (5 * BAR / 2, 4 * BAR));
        assert_eq!((recorded.file, recorded.gain_db), (hash(3), 0.));
        assert_eq!(recorded.pitch.transpose, 0);
        check(&e);
    }
}

#[test]
fn a_short_punch_at_the_start_of_a_region_is_a_take_whatever_rounding_did() {
    let mut late = 0;
    for (old, now) in [(90., 104.), (100., 133.), (110., 97.), (128., 151.)] {
        for bar in 3..10 {
            let mut e = editor(0);
            let track = e.audio_track();
            let bpm = |bpm| Bpm::new(bpm).unwrap();
            e.set_bpm(bpm(old)).unwrap();
            let mut long = passes(1, &[(1.0, 14.0)]);
            long.bpm = bpm(old);
            let long = e.record(track, &long)[0];
            e.set_bpm(bpm(now)).unwrap();
            // The right half can begin a tick later than this.
            let cut = f64::from(bar) + 0.25;
            let right = e.split_clips(&[long], (cut * BAR as f64) as Ticks);
            let right = right.unwrap()[0];
            let mut new = passes(2, &[(cut, cut + 0.5)]);
            new.bpm = bpm(now);
            late += i32::from(e.span(right).0 > new.takes[0].start);
            assert_eq!(e.record(track, &new), [right], "{old}, {now}, bar {bar}");
        }
    }
    assert!(late > 0);
}

#[test]
fn both_halves_of_a_take_folder_have_the_recording_as_one_take() {
    for bpm in [120., 97.3, 133.7] {
        let mut e = editor(0);
        let track = e.audio_track();
        let left = e.record(track, &passes(1, &[(4.0, 8.0), (4.0, 8.0)]))[0];
        e.set_bpm(Bpm::new(bpm).unwrap()).unwrap();
        let right = e.split_clips(&[left], 6 * BAR).unwrap()[0];
        let end = e.span(right).1 as f64 / BAR as f64;
        // Half a bar of one, and all of the other.
        assert_eq!(e.record(track, &passes(2, &[(5.5, end)])), [left, right]);
        let folder = e.takes(left);
        assert_eq!(folder.takes.len(), 3, "{bpm} bpm");
        assert_eq!(e.takes(right), folder);
        assert_eq!(e.plays(right), "Take 3");
        let [.., last] = &e.project().audio_spans(track)[..] else {
            panic!()
        };
        assert_eq!(last.file, hash(2));
        check(&e);
        // Somewhere else, the same recording is another part of the folder.
        let target = ClipTarget {
            clip: right,
            track,
            start: 10 * BAR,
        };
        e.move_clips(&[target]).unwrap();
        e.record(track, &passes(3, &[(5.0, 10.5 + end - 6.0)]));
        assert_eq!(e.takes(left).takes.len(), 5, "{bpm} bpm");
    }
}

#[test]
fn recording_over_a_moved_half_plays_from_the_right_frame() {
    for (bpm, follow, change) in [
        (120., false, false),
        (150., false, false),
        (120., true, false),
        (150., true, false),
        (120., true, true),
    ] {
        for by in [12, 2, 15, -12] {
            let mut e = editor(0);
            let track = e.audio_track();
            let left = e.record(track, &passes(1, &[(0., 4.); 2]))[0];
            e.set_follow_tempo(&[left], follow).unwrap();
            let bpm = Bpm::new(bpm).unwrap();
            e.set_bpm(bpm).unwrap();
            if change {
                e.add_tempo_point(BAR, Bpm::new(90.)).unwrap();
            }
            let right = e.split_clips(&[left], 2 * BAR).unwrap()[0];
            e.move_clips(&[ClipTarget {
                clip: right,
                track,
                start: 2 * BAR + by,
            }])
            .unwrap();
            let song = e.project().tempo().clone();
            let new = NewTakes {
                bpm,
                ..passes(2, &[(0., 4.)])
            };
            e.record_takes_over(track, &new, "", &song, OverlappingAudio::TakeFolder)
                .unwrap();
            // Listen separately so playback does not join continuous spans.
            for id in [left, right] {
                let spans = e.project().heard_spans(track, |clip| clip.id == id);
                assert!(spans.iter().any(|s| s.file == hash(2)));
                for span in spans.iter().filter(|s| s.file == hash(2)) {
                    let expected = song.frames_at(span.start as f64);
                    assert!(
                        (span.first_frame as f64 - expected).abs() <= 1.,
                        "{bpm:?}, follow {follow}, change {change}, moved {by}, at {} heard {} instead of {expected}",
                        span.start,
                        span.first_frame
                    );
                }
            }
        }
    }
}

/// Somebody begins late in the cycle, and stops early in the next pass.
#[test]
fn a_region_between_two_passes_is_left_alone() {
    let mut e = editor(0);
    let track = e.audio_track();
    let [first, between, last] = [(0., 2.), (2., 4.), (4., 6.)].map(|place| {
        let clips = e.record(track, &passes(1, &[place]));
        clips[0]
    });
    let clips = e.record(track, &passes(2, &[(4.5, 6.), (0., 1.5)]));
    assert_eq!(clips, [first, last]);
    assert_eq!(e.project().clip(between).unwrap().chosen, None);
    for clip in clips {
        assert_eq!(e.takes(clip).takes.len(), 2);
    }
    let files: Vec<_> = e.heard(track).iter().map(|it| (it.0, it.1, it.2)).collect();
    assert_eq!(
        files,
        [
            (0., 1.5, 2),
            (1.5, 2., 1),
            (2., 4., 1),
            (4., 4.5, 1),
            (4.5, 6., 2)
        ]
    );
}

#[test]
fn what_cannot_hold_a_take_is_not_muted_between_two_passes() {
    type Change = fn(&mut Editor, ClipId);
    let ways: [Change; 2] = [
        |e, id| e.loop_clips(&[id], Loop::Until(6 * BAR)).unwrap(),
        |e, id| e.set_region_reverse(&[id], true).unwrap(),
    ];
    for record in [Editor::record, Editor::punch] {
        for change in ways {
            let mut e = editor(0);
            let track = e.audio_track();
            let old = e.add_recording(track, two_bars(1), 4 * BAR, 4 * BAR, "");
            let old = old.unwrap();
            e.trim_right(&[(old, 5 * BAR)]).unwrap();
            change(&mut e, old);
            let before = e.project().clip(old).cloned();
            record(&mut e, track, &passes(2, &[(6.0, 7.0), (2.0, 3.5)]));
            assert_eq!(e.project().clip(old).cloned(), before);
            let recorded = [(2.0, 3.5, 2, 1.0), (6.0, 7.0, 2, 0.0)];
            assert_eq!(e.heard_of(track, 2), recorded);
        }
    }
}

#[test]
fn a_half_with_another_clock_gets_a_take_of_its_own() {
    let mut e = editor(0);
    let track = e.audio_track();
    let left = e.record(track, &passes(1, &[(0., 4.); 2]))[0];
    let right = e.split_clips(&[left], 2 * BAR).unwrap()[0];
    e.set_follow_tempo(&[left], false).unwrap();
    e.set_follow_tempo(&[right], true).unwrap();
    // The third and the fourth bar last as long as two bars at 120 bpm, so that both
    // edges of the take are the same in both halves.
    for (bar, bpm) in [(2, 100.), (3, 150.), (4, 120.)] {
        e.add_tempo_point(bar * BAR, Bpm::new(bpm)).unwrap();
    }
    let song = e.project().tempo().clone();
    let new = passes(2, &[(0., 4.)]);
    e.record_takes_over(track, &new, "", &song, OverlappingAudio::TakeFolder)
        .unwrap();
    let spans = e.project().audio_spans(track);
    assert_eq!(spans.last().unwrap().end, 4 * BAR);
    for span in spans {
        // It is played as it was recorded.
        assert_eq!((span.file, span.speed, &span.flex), (hash(2), 1., &None));
        let expected = song.frames_at(span.start as f64);
        assert!((span.first_frame as f64 - expected).abs() <= 1., "{span:?}");
    }
}

#[test]
fn all_parts_of_a_split_folder_share_the_new_take() {
    for bpm in [40., 61.7, 97.3, 133.7, 200., 260.] {
        for trim in [0, BEAT / 3 + 1] {
            for cut in [BEAT, BEAT + 7, BAR / 2 - 1, BAR / 2 + 13] {
                let mut e = editor(0);
                let track = e.audio_track();
                let left = e.record(track, &passes(1, &[(0., 4.); 2]))[0];
                e.set_bpm(Bpm::new(bpm).unwrap()).unwrap();
                if trim > 0 {
                    e.trim_left(&[(left, trim)]).unwrap();
                }
                let middle = e.split_clips(&[left], cut).unwrap()[0];
                let right = e.split_clips(&[middle], BAR + 3).unwrap()[0];
                let end = e.span(right).1 as f64 / BAR as f64;
                let clips = e.record(track, &passes(2, &[(0., end)]));
                assert_eq!(clips, [left, middle, right]);
                let count = e.takes(left).takes.len();
                assert_eq!(count, 3, "{bpm}, trim {trim}, cut {cut}");
            }
        }
    }
}

#[test]
fn two_people_who_record_at_both_ends_of_a_region_are_both_heard() {
    let mut band = Band::new(2);
    let track = band.editors[0].audio_track();
    band.editors[0].record(track, &passes(1, &[(4.0, 8.0)]));
    band.sync_all();
    band.editors[0].record(track, &passes(2, &[(2.0, 4.5)]));
    band.editors[1].record(track, &passes(3, &[(7.5, 10.0)]));
    band.sync_all();
    let ben = [(4.0, 7.5, 1, 0.0), (7.5, 10.0, 3, 0.0)];
    for e in &band.editors {
        assert_eq!(e.heard(track)[0], (2.0, 4.0, 2, 0.0));
        assert_eq!(e.heard(track)[1..], ben);
    }
    band.editors[0].undo(UndoScope::Edits).unwrap();
    assert_eq!(band.editors[0].heard(track), ben);
}

#[test]
fn regions_that_only_touch_the_recording_get_no_take() {
    // Rounding can leave less than anybody sees.
    for rounded in [0, TICKS_PER_SHOWN_TICK - 1] {
        let mut e = editor(0);
        let track = e.audio_track();
        let old = e.record(track, &passes(1, &[(4.0, 8.0)]))[0];
        let mut before = passes(2, &[(2.0, 4.0)]);
        before.takes[0].end += rounded;
        let mut after = passes(3, &[(8.0, 10.0)]);
        after.takes[0].start -= rounded;
        for new in [before, after] {
            assert_ne!(e.record(track, &new), [old]);
        }
        assert_eq!(e.project().clips().count(), 3);
        assert!(e.project().clips().all(|clip| clip.chosen.is_none()));
        assert_eq!(e.span(old), (4 * BAR, 8 * BAR));
    }
    // The shortest overlap that there can be.
    let mut e = editor(0);
    let track = e.audio_track();
    let old = e.record(track, &passes(1, &[(4.0, 8.0)]))[0];
    let mut new = passes(2, &[(8.0, 10.0)]);
    new.takes[0].start -= TICKS_PER_SHOWN_TICK;
    assert_eq!(e.record(track, &new), [old]);
}

#[test]
fn a_new_region_lies_on_top_and_leaves_the_others_alone() {
    let late = (
        "the first half bar",
        (2.0, 4.5),
        &[(2.0, 4.5, 2, 0.0), (4.5, 8.0, 1, 0.5)][..],
    );
    for (what, pass, expected) in OVERLAPS.into_iter().chain([late]) {
        let mut e = editor(0);
        let track = e.audio_track();
        let old = e.record(track, &passes(1, &[(4.0, 8.0)]))[0];
        let before = e.project().clip(old).cloned();
        let new = e.record_apart(track, &passes(2, &[pass]));
        assert!(!new.contains(&old), "{what}");
        assert_eq!(e.project().clip(old).cloned(), before, "{what}");
        assert_eq!(e.heard(track), expected, "{what}");
        assert!(e.project().clips().all(|clip| clip.chosen.is_none()));
        // The region that starts later is the one that is heard. So the new one begins
        // again where the old one does.
        let parts = if pass.0 < 4.0 { 2 } else { 1 };
        assert_eq!(new.len(), parts, "{what}");
        assert_eq!(e.project().clips().count(), 1 + parts, "{what}");
        check(&e);
        e.undo(UndoScope::Edits).unwrap();
        assert_eq!(e.project().clips().count(), 1, "{what}");
    }
}

#[test]
fn a_new_region_lies_on_top_at_any_tempo() {
    for bpm in [31.7, 97.3, 133.7, 401.9] {
        for start in 0..60 {
            let mut e = editor(0);
            let track = e.audio_track();
            e.set_bpm(Bpm::new(bpm).unwrap()).unwrap();
            let start = 2 * BAR + 1_237 * start;
            let old = e.add_recording(track, two_bars(1), start, start, "");
            let old = e.project().clip(old.unwrap()).unwrap().start;
            // Somebody has changed the tempo since it was recorded, at 120.
            e.record_apart(track, &passes(2, &[(1.0, 6.0)]));
            let spans = e.project().audio_spans(track);
            let heard = spans.iter().find(|s| (s.start..s.end).contains(&(old + 9)));
            assert_eq!(heard.unwrap().file, hash(2), "{bpm} bpm, from {old}");
        }
    }
}

#[test]
fn rounding_leaves_no_splinter_of_a_new_region() {
    for (old, now) in [(90., 104.), (100., 133.), (110., 97.), (128., 151.)] {
        for bar in 3..10 {
            for (from, to) in [(0, 2), (-2, 0)] {
                let mut e = editor(0);
                let track = e.audio_track();
                let bpm = |bpm| Bpm::new(bpm).unwrap();
                e.set_bpm(bpm(old)).unwrap();
                let mut long = passes(1, &[(1.0, 14.0)]);
                long.bpm = bpm(old);
                let long = e.record(track, &long)[0];
                e.set_bpm(bpm(now)).unwrap();
                // The right half can begin a tick later than this.
                let cut = f64::from(bar) + 0.25;
                let at = (cut * BAR as f64) as Ticks;
                let right = e.split_clips(&[long], at).unwrap()[0];
                let right = e.project().clip(right).unwrap().clone();
                let mut new = passes(2, &[(cut + f64::from(from), cut + f64::from(to)); 2]);
                new.bpm = bpm(now);
                let late = right.start - at;
                if to == 0 {
                    // It ends a tick after that.
                    new.takes
                        .iter_mut()
                        .for_each(|take| take.end = right.start + 1);
                }
                let parts = e.record_apart(track, &new);
                assert_eq!(parts.len(), 1, "{old}, {now}, bar {bar}: {late} late");
                assert_eq!(e.project().clip(right.id), Some(&right));
                let spans = e.project().audio_spans(track);
                let is_new = |tick| {
                    let span = spans.iter().find(|s| (s.start..s.end).contains(&tick));
                    span.unwrap().file == hash(2)
                };
                let (start, end) = (new.takes[0].start, new.takes[0].end);
                for tick in [
                    start + late.max(0),
                    (start + end) / 2,
                    end - TICKS_PER_SHOWN_TICK,
                ] {
                    assert!(is_new(tick), "{old}, {now}, bar {bar}, {tick}");
                }
            }
        }
    }
}

#[test]
fn the_passes_of_a_new_region_are_takes_of_each_other_only() {
    for (from, parts) in [(4.0, 1), (3.0, 2)] {
        let mut e = editor(0);
        let track = e.audio_track();
        let old = e.record(track, &passes(1, &[(4.0, 8.0), (4.0, 8.0)]))[0];
        let before = (e.project().clip(old).cloned(), e.takes(old));
        let new = e.record_apart(track, &passes(2, &[(from, 6.0), (from, 6.0), (from, 6.0)]));
        assert_eq!((e.project().clip(old).cloned(), e.takes(old)), before);
        assert_eq!(new.len(), parts);
        let folder = e.takes(new[0]);
        assert_eq!(folder.takes.len(), 3);
        assert_ne!(folder.id, before.1.id);
        for part in new {
            assert_eq!(e.plays(part), "Take 3");
            assert_eq!(e.takes(part), folder);
        }
        let last = 2.0 * (6.0 - from);
        assert_eq!(e.heard(track)[0], (from, 6.0, 2, last));
        assert_eq!(e.heard(track)[1], (6.0, 8.0, 1, 6.0));
    }
}

#[test]
fn a_new_region_mutes_no_loop_and_touches_nothing_reversed_or_stretched() {
    type Change = fn(&mut Editor, ClipId);
    let ways: [Change; 3] = [
        |e, id| e.loop_clips(&[id], Loop::Until(9 * BAR)).unwrap(),
        |e, id| e.set_region_reverse(&[id], true).unwrap(),
        |e, id| e.set_region_stretch(&[id], 110.).unwrap(),
    ];
    for way in ways {
        for start in [1, 3, 5] {
            let mut e = editor(0);
            let track = e.audio_track();
            let old = e.add_recording(track, two_bars(1), 3 * BAR, 3 * BAR, "");
            let old = old.unwrap();
            way(&mut e, old);
            let before = e.project().clip(old).cloned();
            e.record_apart(track, &passes(2, &[(start.into(), 11.0)]));
            assert_eq!(e.project().clip(old).cloned(), before);
            let recorded: Vec<_> = e.heard_of(track, 2);
            assert_eq!(recorded, [(start.into(), 11.0, 2, 0.0)]);
        }
    }
}

#[test]
fn a_punch_changes_nothing_that_goes_on_behind_it_and_cannot_hold_a_take() {
    type Change = fn(&mut Editor, ClipId);
    let ways: [Change; 4] = [
        |e, id| e.loop_clips(&[id], Loop::Until(9 * BAR)).unwrap(),
        |e, id| e.loop_clips(&[id], Loop::UntilNext).unwrap(),
        |e, id| e.set_region_reverse(&[id], true).unwrap(),
        |e, id| e.set_region_stretch(&[id], 110.).unwrap(),
    ];
    for (way, change) in ways.into_iter().enumerate() {
        // Less than a bar into it, and more.
        for end in [3.5, 4.5] {
            let mut e = editor(0);
            let track = e.audio_track();
            e.add_recording(track, two_bars(9), 10 * BAR, 10 * BAR, "")
                .unwrap();
            let old = e.add_recording(track, two_bars(1), 3 * BAR, 3 * BAR, "");
            let old = old.unwrap();
            change(&mut e, old);
            let before = e.project().clip(old).cloned();
            e.punch(track, &passes(2, &[(1.0, end)]));
            assert_eq!(e.project().clip(old).cloned(), before, "{way}, {end}");
            assert_eq!(e.heard_of(track, 2), [(1.0, end, 2, 0.0)], "{way}, {end}");
        }
    }
}

#[test]
fn what_was_cut_off_does_not_come_back_where_a_region_grows() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 8.0)]))[0];
    e.trim_right(&[(clip, 2 * BAR)]).unwrap();
    // Two passes with a hole between them.
    e.record(track, &passes(2, &[(5.0, 6.0), (1.0, 4.0)]));
    assert_eq!(
        e.heard(track),
        [(0.0, 1.0, 1, 0.0), (1.0, 4.0, 2, 1.0), (5.0, 6.0, 2, 0.0)]
    );
    assert_eq!(e.span(clip), (0, 6 * BAR));
}

#[test]
fn loops_are_left_alone_or_muted() {
    let mut e = editor(0);
    let track = e.audio_track();
    let below = e.record(track, &passes(1, &[(0.0, 2.0)]))[0];
    e.loop_clips(&[below], Loop::Until(8 * BAR)).unwrap();
    let inside = e.add_recording(track, two_bars(2), 10 * BAR, 10 * BAR, "");
    let inside = inside.unwrap();
    e.loop_clips(&[inside], Loop::Until(14 * BAR)).unwrap();
    e.record(track, &passes(3, &[(3.0, 6.0)]));
    assert_eq!(
        e.heard(track)[..4],
        [
            (0.0, 2.0, 1, 0.0),
            (2.0, 3.0, 1, 0.0),
            (3.0, 6.0, 3, 0.0),
            (6.0, 8.0, 1, 0.0)
        ]
    );
    e.record(track, &passes(4, &[(9.0, 15.0)]));
    assert!(e.project().clip(inside).unwrap().muted);
    assert_eq!(*e.heard(track).last().unwrap(), (9.0, 15.0, 4, 0.0));
}

#[test]
fn a_comp_is_made_of_strokes() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 4.0), (0.0, 4.0), (0.0, 4.0)]))[0];
    let [a, b] = [e.take(clip, 0), e.take(clip, 1)];
    let comp = e.comp(clip, &[stroke(1.0, 2.0, Some(a))]).unwrap();
    assert_eq!(e.plays(clip), "Comp A");
    assert_eq!(
        e.heard(track),
        [(0.0, 1.0, 1, 8.0), (1.0, 2.0, 1, 1.0), (2.0, 4.0, 1, 10.0)]
    );
    // The same comp goes on, beyond the end of the take, and with silence.
    let strokes = [stroke(1.5, 9.0, Some(b)), stroke(3.0, 3.5, None)];
    let region = e.project().clip(clip).unwrap();
    let expected = e.project().sections_with(region, &strokes);
    assert_eq!(e.comp(clip, &strokes).unwrap(), comp);
    let region = e.project().clip(clip).unwrap();
    assert_eq!(e.project().sections(region), expected);
    let heard = [
        (0.0, 1.0, 1, 8.0),
        (1.0, 1.5, 1, 1.0),
        (1.5, 3.0, 1, 5.5),
        (3.5, 4.0, 1, 7.5),
    ];
    assert_eq!(e.heard(track), heard);
    let spans = e.project().audio_spans(track);
    let seams: Vec<_> = spans
        .iter()
        .map(|s| (s.seam_before, s.seam_after))
        .collect();
    assert_eq!(
        seams,
        [(false, true), (true, true), (true, true), (true, false)]
    );
    let is_silent = e.history().len();
    e.comp(clip, &[stroke(3.1, 3.4, None)]).unwrap();
    assert_eq!(e.history().len(), is_silent, "nothing has changed");

    // Another comp begins as this one is, and they go their own ways.
    let second = e.new_comp(clip).unwrap();
    assert_eq!(e.heard(track), heard);
    e.comp(clip, &[stroke(0.0, 4.0, Some(a))]).unwrap();
    assert_eq!(e.heard(track), [(0.0, 4.0, 1, 0.0)]);
    e.choose_take(clip, comp).unwrap();
    assert_eq!(e.heard(track), heard);
    e.rename_take(second, " Loud one ").unwrap();
    let choices = e.takes(clip);
    let names: Vec<_> = choices.choices().map(|c| choices.name_of(c)).collect();
    assert_eq!(names, ["Loud one", "Comp A", "Take 3", "Take 2", "Take 1"]);
}

#[test]
fn a_region_with_takes_is_cut_moved_and_copied_like_others() {
    let mut e = editor(0);
    let track = e.audio_track();
    let other = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 4.0), (0.0, 4.0)]))[0];
    let a = e.take(clip, 0);
    e.comp(clip, &[stroke(1.0, 3.0, Some(a))]).unwrap();
    let heard = e.heard(track);
    let right = e.split_clips(&[clip], 2 * BAR).unwrap()[0];
    assert_eq!(e.heard(track).len(), 3, "the cut is no seam");
    assert_eq!(e.heard(track), heard);
    assert_eq!(e.join_clips(&[clip, right]).unwrap(), clip);
    assert_eq!(e.heard(track), heard);

    let target = ClipTarget {
        clip,
        track: other,
        start: 8 * BAR,
    };
    let copy = e.copy_clips(&[target], false).unwrap()[0];
    let moved = |heard: &[(f64, f64, u8, f64)]| -> Vec<_> {
        let moved = heard.iter().map(|h| (h.0 + 8.0, h.1 + 8.0, h.2, h.3));
        moved.collect()
    };
    assert_eq!(e.heard(other), moved(&heard));
    // It has a comp of its own, unlike an alias.
    e.comp(copy, &[stroke(0.0, 4.0, Some(a))]).unwrap();
    assert_eq!(e.heard(track), heard);
    e.undo(UndoScope::Edits).unwrap();
    e.delete_clips(&[copy]).unwrap();
    let alias = e.copy_clips(&[target], true).unwrap()[0];
    e.comp(alias, &[stroke(0.0, 4.0, Some(a))]).unwrap();
    assert_eq!(e.heard(track), [(0.0, 4.0, 1, 0.0)]);

    // The edges can be pulled to where the first take begins and the last ends.
    e.trim_left(&[(alias, 10 * BAR)]).unwrap();
    e.trim_right(&[(alias, 11 * BAR)]).unwrap();
    assert_eq!(e.heard(other), [(10.0, 11.0, 1, 2.0)]);
    e.trim_left(&[(alias, 0)]).unwrap();
    e.trim_right(&[(alias, 99 * BAR)]).unwrap();
    assert_eq!(e.span(alias), (8 * BAR, 12 * BAR));
}

#[test]
fn whoever_deletes_a_take_leaves_something_to_hear() {
    let mut band = Band::new(2);
    let track = band.editors[0].audio_track();
    let new = passes(1, &[(0.0, 4.0), (0.0, 4.0), (0.0, 2.0)]);
    let clip = band.editors[0].record(track, &new)[0];
    band.sync_all();
    let e = &mut band.editors[1];
    let [a, b, c] = [0, 1, 2].map(|i| e.take(clip, i));
    let error = e.delete_take(Choice::Take(b)).unwrap_err();
    assert!(error.to_string().contains("Anna"), "{error}");
    e.comp(clip, &[stroke(1.0, 3.0, Some(a))]).unwrap();
    band.sync_all();

    let e = &mut band.editors[0];
    let heard = [(0.0, 1.0, 1, 8.0), (1.0, 3.0, 1, 1.0), (3.0, 4.0, 1, 7.0)];
    assert_eq!(e.heard(track), heard);
    e.delete_take(Choice::Take(a)).unwrap();
    // The newest take that is there, and the one before where that has ended.
    assert_eq!(
        e.heard(track),
        [(0.0, 2.0, 1, 8.0), (2.0, 4.0, 1, 6.0)],
        "{:?}",
        e.takes(clip)
    );
    let names: Vec<_> = e.takes(clip).takes.into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["Take 2", "Take 3"], "they keep their numbers");
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.heard(track), heard);

    let comp = e.project().clip(clip).unwrap().chosen.unwrap().choice;
    e.delete_take(comp).unwrap();
    assert_eq!(e.plays(clip), "Take 3");
    e.delete_take(Choice::Take(c)).unwrap();
    e.delete_take(Choice::Take(b)).unwrap();
    assert!(e.delete_take(Choice::Take(a)).is_err(), "the last one");
    assert_eq!(e.plays(clip), "Take 1");
}

#[test]
fn two_people_comp_different_parts_at_the_same_time() {
    let mut band = Band::new(2);
    let track = band.editors[0].audio_track();
    let new = passes(1, &[(0.0, 4.0), (0.0, 4.0), (0.0, 4.0)]);
    let clip = band.editors[0].record(track, &new)[0];
    band.editors[0].new_comp(clip).unwrap();
    band.sync_all();
    let [a, b] = [0, 1].map(|i| band.editors[0].take(clip, i));
    let first = stroke(0.0, 1.0, Some(a));
    band.editors[0].comp(clip, &[first]).unwrap();
    let second = stroke(3.0, 4.0, Some(b));
    band.editors[1].comp(clip, &[second]).unwrap();
    band.sync_all();
    let heard = [(0.0, 1.0, 1, 0.0), (1.0, 3.0, 1, 9.0), (3.0, 4.0, 1, 7.0)];
    assert_eq!(band.editors[0].heard(track), heard);
    // Each can take back their own.
    band.editors[0].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    assert_eq!(
        band.editors[1].heard(track),
        [(0.0, 3.0, 1, 8.0), (3.0, 4.0, 1, 7.0)]
    );
}

#[test]
fn undo_does_not_take_away_a_take_that_somebody_uses() {
    let mut band = Band::new(2);
    let track = band.editors[0].audio_track();
    let clip = band.editors[0].record(track, &passes(1, &[(0.0, 4.0)]))[0];
    band.editors[0].record(track, &passes(2, &[(0.0, 4.0)]));
    band.sync_all();
    let blocked = |band: &mut Band, what: &str| {
        band.sync_all();
        let before = band.editors[0].project().clone();
        let error = band.editors[0].undo(UndoScope::Edits).unwrap_err();
        assert!(matches!(error, EditError::UndoBlocked { .. }), "{error}");
        let error = error.to_string();
        assert!(error.contains("Ben") && error.contains(what), "{error}");
        assert_eq!(*band.editors[0].project(), before);
        band.editors[1].undo(UndoScope::Edits).unwrap();
        band.sync_all();
    };
    // In a comp of somebody else.
    let [a, b] = [0, 1].map(|i| band.editors[0].take(clip, i));
    band.editors[1].choose_take(clip, Choice::Take(a)).unwrap();
    band.editors[1]
        .comp(clip, &[stroke(1.0, 2.0, Some(b))])
        .unwrap();
    blocked(&mut band, "has changed the region");
    band.editors[1].undo(UndoScope::Edits).unwrap();
    // In a copy.
    let target = ClipTarget {
        clip,
        track,
        start: 8 * BAR,
    };
    band.editors[1].copy_clips(&[target], false).unwrap();
    blocked(&mut band, "uses its take");
    band.editors[0].undo(UndoScope::Edits).unwrap();
    assert_eq!(band.editors[0].heard(track), [(0.0, 4.0, 1, 0.0)]);
    assert!(
        band.editors[0]
            .project()
            .clip(clip)
            .unwrap()
            .chosen
            .is_none()
    );
}

/// The take that the comp was made of is gone, and the newest one plays instead.
#[test]
fn undo_does_not_take_away_a_take_that_stands_in_for_another_one() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let track = anna.audio_track();
    let clip = anna.record(track, &passes(1, &[(0.0, 4.0), (0.0, 4.0)]))[0];
    let [a, b] = [0, 1].map(|i| anna.take(clip, i));
    let start = 8 * BAR;
    let target = ClipTarget { clip, track, start };
    let copy = anna.copy_clips(&[target], false).unwrap()[0];
    let comp = anna.new_comp(clip).unwrap();
    anna.choose_take(clip, Choice::Take(a)).unwrap();
    anna.delete_take(Choice::Take(b)).unwrap();
    anna.record(track, &passes(2, &[(0.0, 4.0)]));
    band.sync_all();
    band.editors[1].choose_take(copy, comp).unwrap();
    band.sync_all();
    let heard = band.editors[0].heard(track);
    assert_eq!(heard, [(0.0, 4.0, 2, 0.0), (8.0, 12.0, 2, 0.0)]);
    let error = band.editors[0].undo(UndoScope::Edits).unwrap_err();
    let error = error.to_string();
    assert!(
        error.contains("Ben") && error.contains("uses its recording"),
        "{error}"
    );
    assert_eq!(band.editors[0].heard(track), heard);
    band.editors[1].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    band.editors[0].undo(UndoScope::Edits).unwrap();
    assert_eq!(
        band.editors[0].heard(track),
        [(0.0, 4.0, 1, 0.0), (8.0, 12.0, 1, 0.0)]
    );
}

#[test]
fn a_comp_that_a_copy_brought_goes_with_the_copy() {
    let start = || {
        let mut e = editor(0);
        let track = e.audio_track();
        let other = e.audio_track();
        let clip = e.record(track, &passes(1, &[(0.0, 4.0), (0.0, 4.0)]))[0];
        let a = e.take(clip, 0);
        e.comp(clip, &[stroke(1.0, 3.0, Some(a))]).unwrap();
        let original = e.takes(clip);
        let target = ClipTarget {
            clip,
            track: other,
            start: 8 * BAR,
        };
        let copy = e.copy_clips(&[target], false).unwrap()[0];
        assert_eq!(e.takes(copy).comps.len(), 2);
        (e, clip, copy, original)
    };
    type Edit = fn(&mut Editor, ClipId);
    let ways: [Edit; 5] = [
        |e, copy| drop(e.flatten_takes(&[copy]).unwrap()),
        |e, copy| drop(e.unpack_takes(copy, false).unwrap()),
        |e, copy| e.delete_clips(&[copy]).unwrap(),
        |e, copy| {
            // Both halves play it.
            let right = e.split_clips(&[copy], 10 * BAR).unwrap()[0];
            e.flatten_takes(&[copy]).unwrap();
            assert!(e.plays(right).starts_with("Comp"));
            e.flatten_takes(&[right]).unwrap();
        },
        |e, copy| {
            // Nobody plays it any more.
            e.comp(copy, &[stroke(0.0, 1.0, Some(e.take(copy, 0)))])
                .unwrap();
            e.choose_take(copy, Choice::Take(e.take(copy, 1))).unwrap();
            assert_eq!(e.takes(copy).comps.len(), 2, "it can still be chosen");
            e.flatten_takes(&[copy]).unwrap();
        },
    ];
    for (i, way) in ways.into_iter().enumerate() {
        let (mut e, clip, copy, original) = start();
        way(&mut e, copy);
        assert_eq!(e.takes(clip), original, "way {i}");
    }
    // Undo brings it back, and a name is a reason to keep it.
    let (mut e, clip, copy, _) = start();
    e.flatten_takes(&[copy]).unwrap();
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.plays(copy), "Comp B");
    let own = e.takes(copy).comps[1].id;
    e.rename_take(Choice::Comp(own), "Best").unwrap();
    e.flatten_takes(&[copy]).unwrap();
    assert_eq!(e.takes(clip).comps[1].name, "Best");
    // What lies on a deleted track can come back, if somebody else has moved it away.
    let (mut e, clip, copy, _) = start();
    let other = e.project().clip(copy).unwrap().track;
    e.delete_tracks(&[other]).unwrap();
    assert_eq!(e.takes(clip).comps.len(), 2);
    // Its own comp can be chosen again, whoever else goes.
    let (mut e, clip, copy, _) = start();
    e.choose_take(copy, Choice::Take(e.take(copy, 0))).unwrap();
    e.flatten_takes(&[clip]).unwrap();
    assert_eq!(e.takes(copy).comps.len(), 2);
    // The copy keeps what it plays when the original goes.
    let (mut e, clip, copy, _) = start();
    e.delete_clips(&[clip]).unwrap();
    assert_eq!(e.plays(copy), "Comp B");
}

#[test]
fn the_parts_of_a_comp_are_named_after_their_takes_and_keep_the_crossfades() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 4.0), (0.0, 4.0), (0.0, 4.0)]))[0];
    let [a, b] = [0, 1].map(|i| e.take(clip, i));
    e.rename_take(Choice::Take(b), "Soft").unwrap();
    e.comp(
        clip,
        &[
            stroke(1.0, 2.0, Some(a)),
            stroke(2.0, 2.5, Some(b)),
            stroke(3.5, 3.75, None),
        ],
    )
    .unwrap();
    e.set_clip_fades(&[clip], 100.0, 200.0).unwrap();
    let names = |e: &Editor, ids: &[ClipId]| -> Vec<_> {
        let clip = |id: &ClipId| e.project().clip(*id).unwrap().clone();
        ids.iter().map(|id| clip(id).name).collect()
    };
    let parts = e.flatten_takes(&[clip]).unwrap();
    assert_eq!(
        names(&e, &parts),
        ["Take 3", "Take 1", "Soft", "Take 3", "Take 3"]
    );
    let fades: Vec<_> = (parts.iter())
        .map(|id| e.project().clip(*id).unwrap())
        .map(|c| (c.fade_in_ms, c.fade_out_ms, c.fade_type))
        .collect();
    let cross = (0.0, 10.0, crate::FadeType::X);
    let end = (0.0, 200.0, crate::FadeType::Out);
    let begin = (100.0, cross.1, cross.2);
    assert_eq!(
        fades,
        [begin, cross, cross, (0.0, 0.0, crate::FadeType::Out), end]
    );
    e.undo(UndoScope::Edits).unwrap();
    let parts = e.unpack_takes(clip, false).unwrap();
    let all = [
        "Take 3", "Take 1", "Soft", "Take 3", "Take 3", "Take 3", "Soft", "Take 1",
    ];
    assert_eq!(names(&e, &parts), all);
}

#[test]
fn flattening_and_unpacking_change_nothing_that_is_heard() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 4.0), (0.0, 4.0), (0.0, 2.0)]))[0];
    let a = e.take(clip, 0);
    e.comp(clip, &[stroke(1.0, 1.5, Some(a))]).unwrap();
    e.set_clip_fades(&[clip], 100.0, 200.0).unwrap();
    let heard = e.heard(track);
    assert_eq!(heard.len(), 4);
    let sound = |e: &Editor| {
        let spans = e.project().audio_spans(track).into_iter();
        let spans: Vec<_> = spans.collect();
        let fades = (spans[0].fade_in_ms, spans.last().unwrap().fade_out_ms);
        let places = spans.iter().map(|s| (s.start, s.end, s.first_frame));
        (places.collect::<Vec<_>>(), fades)
    };
    let before = sound(&e);
    assert_eq!(e.flatten_takes(&[clip]).unwrap().len(), 4);
    assert!(e.project().clips().all(|clip| clip.chosen.is_none()));
    assert_eq!(sound(&e), before);
    e.undo(UndoScope::Edits).unwrap();

    let regions = e.unpack_takes(clip, false).unwrap();
    assert_eq!(regions.len(), 4 + 3);
    assert_eq!(sound(&e), before);
    assert_eq!(e.project().clips().filter(|clip| clip.muted).count(), 3);
    // And back again, with all of them.
    let packed = e.pack_takes(&regions).unwrap();
    assert_eq!(e.heard(track), heard);
    assert_eq!(e.project().clips().count(), 1);
    assert_eq!(e.takes(packed).takes.len(), 7);
    e.undo(UndoScope::Edits).unwrap();
    e.undo(UndoScope::Edits).unwrap();

    e.choose_take(clip, Choice::Take(a)).unwrap();
    let regions = e.unpack_takes(clip, true).unwrap();
    assert_eq!(regions.len(), 3);
    assert_eq!(e.heard(track), [(0.0, 4.0, 1, 0.0)]);
    let names: Vec<_> = e.project().tracks_in_order();
    let names: Vec<_> = names.iter().map(|track| track.name.as_str()).collect();
    assert_eq!(names, ["Audio 1", "Audio 1 Take 3", "Audio 1 Take 2"]);
}

#[test]
fn passes_of_an_older_moss_can_be_packed() {
    let mut e = editor(0);
    let track = e.audio_track();
    let mut regions = Vec::new();
    for pass in 0..3 {
        let recording = NewRecording {
            frames: 6 * BAR_FRAMES as u64,
            // On another bar line, as after moving one of them.
            beat_zero: (pass * 2 - 1) * BAR_FRAMES,
            ..two_bars(1)
        };
        let at = 3 * BAR;
        let clip = e.add_recording(track, recording, at, 4 * BAR, &format!("Voice #{pass}"));
        let clip = clip.unwrap();
        e.trim_right(&[(clip, 6 * BAR)]).unwrap();
        e.mute_clips(&[clip], pass < 2).unwrap();
        regions.push(clip);
    }
    let heard = e.heard(track);
    assert_eq!(heard, [(4.0, 6.0, 1, 4.0)]);
    let packed = e.pack_takes(&regions).unwrap();
    assert_eq!(e.heard(track), heard);
    assert_eq!(e.plays(packed), "Voice #2");
    let first = Choice::Take(e.take(packed, 0));
    e.choose_take(packed, first).unwrap();
    assert_eq!(e.heard(track), [(4.0, 6.0, 1, 0.0)]);
    assert!(e.pack_takes(&[packed, packed]).is_err());
}

#[test]
fn another_tempo_moves_takes_together() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 4.0)]))[0];
    let faster = Bpm::new(150.0).unwrap();
    e.set_bpm(faster).unwrap();
    // It lasts as long as before, which is five bars now. Sung over bars 2 and 3:
    // the new take keeps to the seconds of the region.
    let over = NewTakes {
        bpm: faster,
        ..passes(2, &[(2.0, 4.0)])
    };
    e.record(track, &over);
    let spans = e.project().audio_spans(track);
    let places: Vec<_> = spans
        .iter()
        .map(|s| (s.start, s.end, s.file.0[0]))
        .collect();
    assert_eq!(
        places,
        [
            (0, 2 * BAR, 1),
            (2 * BAR, 4 * BAR, 2),
            (4 * BAR, 5 * BAR, 1)
        ]
    );
    assert!(spans.iter().all(|span| span.speed == 1.0));
    // Two bars at 150 bpm are 3.2 seconds.
    assert_eq!((spans[1].first_frame, spans[1].frames), (0, 153_600));
    assert_eq!(spans[2].first_frame, 4 * 76_800);

    // Over a region that follows the tempo, both fit the bars.
    e.undo(UndoScope::Edits).unwrap();
    e.set_follow_tempo(&[clip], true).unwrap();
    e.record(track, &over);
    let speeds = |e: &Editor| -> Vec<_> {
        let spans = e.project().audio_spans(track);
        spans.iter().map(|s| (s.start, s.speed)).collect()
    };
    assert_eq!(
        speeds(&e),
        [(0, 1.25), (2 * BAR, 1.0)],
        "the region has four bars"
    );
    e.set_bpm(Bpm::new(75.0).unwrap()).unwrap();
    assert_eq!(speeds(&e), [(0, 0.625), (2 * BAR, 0.5)]);
    let error = e.set_follow_tempo(&[clip], false).unwrap_err();
    assert!(error.to_string().contains("tempo"));
}

#[test]
fn a_take_can_be_flexed_and_a_comp_cannot() {
    let mut e = editor(0);
    let track = e.audio_track();
    e.set_track_flex(track, Some(FlexMode::Slicing)).unwrap();
    let clip = e.record(track, &passes(1, &[(0.0, 4.0), (0.0, 4.0)]))[0];
    let half = e.split_clips(&[clip], 2 * BAR).unwrap()[0];
    let point = FlexPoint::new(5 * BAR_FRAMES, 5 * BAR_FRAMES + 4_000);
    e.flex(clip, &[point], "Move Hit").unwrap();
    // The other half shows the same take.
    for clip in [clip, half] {
        let source = e.project().clip(clip).unwrap().source;
        assert!(e.project().flex(source).points().contains(&point));
    }
    assert!(
        (e.project().audio_spans(track).iter()).all(|span| span.flex.is_some()),
        "both are bent"
    );
    let a = e.take(clip, 0);
    e.comp(clip, &[stroke(1.0, 1.5, Some(a))]).unwrap();
    let bent: Vec<_> = (e.project().audio_spans(track).iter())
        .map(|span| span.flex.is_some())
        .collect();
    assert_eq!(bent, [true, false, true]);
    let error = e.flex(clip, &[point], "Move Hit").unwrap_err();
    assert!(error.to_string().contains("several takes"));
}

#[test]
fn fades_go_on_through_the_seams_of_a_comp() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 4.0), (0.0, 4.0)]))[0];
    let a = e.take(clip, 0);
    e.comp(clip, &[stroke(1.0, 3.0, Some(a))]).unwrap();
    // A bar has two seconds.
    e.set_clip_fades(&[clip], 3_000.0, 5_000.0).unwrap();
    let played = |e: &Editor| {
        (e.project().audio_spans(track).iter())
            .map(|s| {
                let before = (s.fade_in_ms, s.fade_in_before_ms);
                (before, (s.fade_out_ms, s.fade_out_after_ms))
            })
            .collect::<Vec<_>>()
    };
    let fades = played(&e);
    e.flatten_takes(&[clip]).unwrap();
    assert_eq!(played(&e), fades);
    let none = (0.0, 0.0);
    assert_eq!(
        fades,
        [
            ((3_000.0, 0.0), none),
            ((3_000.0, 2_000.0), (5_000.0, 2_000.0)),
            (none, (5_000.0, 0.0))
        ]
    );
}

#[test]
fn an_older_moss_plays_what_is_heard_for_the_longest_time() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 4.0), (0.0, 4.0)]))[0];
    let [a, b] = [0, 1].map(|i| e.takes(clip).takes[i].clone());
    let plays = |e: &Editor| {
        let record = e.document().record(clip.into()).unwrap();
        record.object(crate::Field::SOURCE)
    };
    assert_eq!(plays(&e), Some(b.source.into()));
    e.comp(clip, &[stroke(0.0, 1.0, Some(a.id))]).unwrap();
    assert_eq!(plays(&e), Some(b.source.into()));
    e.comp(clip, &[stroke(0.0, 3.0, Some(a.id))]).unwrap();
    assert_eq!(plays(&e), Some(a.source.into()));
}

/// A few regions over each other, some of them looped, muted or trimmed.
fn add_some_regions(e: &mut Editor, track: TrackId, rng: &mut SplitMix64) {
    for file in 0..2 + rng.below(5) {
        let at = rng.below(48) as Ticks * BEAT;
        let recording = NewRecording {
            frames: 24_000 * (1 + rng.below(24)),
            follow_tempo: rng.below(4) == 0,
            ..two_bars(file as u8)
        };
        let clip = e.add_recording(track, recording, at, at, "").unwrap();
        match rng.below(6) {
            0 => {
                let until = Loop::Until(at + rng.below(60) as Ticks * BEAT);
                e.loop_clips(&[clip], until).unwrap();
            }
            1 => e.mute_clips(&[clip], true).unwrap(),
            2 => drop(e.trim_left(&[(clip, at + 2 * BEAT)])),
            _ => {}
        }
    }
}

/// Up to three passes from the same beat, some of them shorter.
fn some_passes(file: u8, bpm: Bpm, rng: &mut SplitMix64) -> NewTakes {
    let cycle = rng.below(40) as Ticks * BEAT;
    let length = (1 + rng.below(16)) as Ticks * BEAT;
    let takes: Vec<_> = (0..1 + rng.below(3) as i64)
        .map(|pass| NewTake {
            start: cycle,
            end: cycle + length - rng.below(2) as Ticks * length / 2,
            frame: (pass * 1_000_000) as f64,
        })
        .collect();
    NewTakes {
        file: hash(file),
        frames: 4_000_000,
        bpm,
        takes,
    }
}

/// The file that is heard at this time, and its frame at 120 bpm.
fn sound_at(spans: &[crate::AudioSpan], tick: Ticks) -> Option<(FileHash, f64)> {
    let span = spans.iter().find(|s| (s.start..s.end).contains(&tick))?;
    let frame = span.first_frame as f64 + (tick - span.start) as f64 * 1.5625;
    Some((span.file, frame))
}

#[test]
fn new_regions_and_punches_are_heard_and_change_nothing_around_them() {
    for (seed, punch) in (0..500).flat_map(|seed| [(seed, false), (seed, true)]) {
        let mut rng = SplitMix64(seed);
        let mut e = editor(0);
        let track = e.audio_track();
        add_some_regions(&mut e, track, &mut rng);
        for file in 100..103 {
            let new = some_passes(file, e.project().bpm(), &mut rng);
            let spans = e.project().audio_spans(track);
            let old: Vec<_> = e.project().clips().cloned().collect();
            if punch {
                e.punch(track, &new);
            } else {
                e.record_apart(track, &new);
                for clip in &old {
                    assert_eq!(e.project().clip(clip.id), Some(clip), "seed {seed}");
                }
            }
            check(&e);
            let after = e.project().audio_spans(track);
            for tick in (BEAT / 2..80 * BEAT).step_by(BEAT as usize) {
                let last = new.takes.iter().rev();
                let take = last.clone().find(|t| (t.start..t.end).contains(&tick));
                let recorded = take.map(|t| (tick - t.start) as f64 * 1.5625 + t.frame);
                let recorded = recorded.map(|frame| (new.file, frame));
                let expected = recorded.or_else(|| sound_at(&spans, tick));
                let now = sound_at(&after, tick);
                let is_right = match (now, expected) {
                    (Some(a), Some(b)) => a.0 == b.0 && (a.1 - b.1).abs() <= 2.0,
                    (a, b) => a.is_none() && b.is_none(),
                };
                let beat = tick as f64 / BEAT as f64;
                assert!(
                    is_right,
                    "seed {seed}, punch {punch}, beat {beat}: {now:?}, not {expected:?}"
                );
            }
        }
    }
}

/// What was recorded is heard, from the last pass that has it, and everything else
/// stays as it was.
#[test]
fn recording_never_changes_what_was_not_recorded() {
    let seeds = std::env::var("MOSS_SEEDS").ok();
    let seeds = seeds.and_then(|text| text.parse().ok()).unwrap_or(1_000);
    let first = std::env::var("MOSS_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    for seed in first..seeds {
        let mut rng = SplitMix64(seed);
        let mut e = editor(0);
        let track = e.audio_track();
        add_some_regions(&mut e, track, &mut rng);
        for file in 100..103 {
            let new = some_passes(file, e.project().bpm(), &mut rng);
            let cycle = new.takes[0].start;
            let before = e.project().audio_spans(track);
            // They are muted as a whole if they begin inside of it.
            let loops = e.project().clips_on(track);
            let loops = loops.filter(|clip| clip.looped != Loop::Off && !clip.muted);
            let loops: Vec<_> = loops.cloned().collect();
            let end = new.takes.iter().map(|take| take.end).max().unwrap();
            e.record(track, &new);
            check(&e);
            let after = e.project().audio_spans(track);
            // The beginning of the next region stays if the recording stops there.
            let next = e.project().clips_on(track).map(|clip| clip.start);
            let next = next.filter(|start| end - BAR < *start && *start < end);
            let next: Vec<_> = next.collect();
            for tick in (BEAT / 2..80 * BEAT).step_by(BEAT as usize) {
                let last = new.takes.iter().rev();
                let recorded = last
                    .filter(|take| (take.start..take.end).contains(&tick))
                    .map(|take| (new.file, take.frame + (tick - take.start) as f64 * 1.5625))
                    .next();
                let now = sound_at(&after, tick);
                let is = |other: Option<(FileHash, f64)>| match (now, other) {
                    (Some(a), Some(b)) => a.0 == b.0 && (a.1 - b.1).abs() <= 2.0,
                    (a, b) => a.is_none() && b.is_none(),
                };
                let was = sound_at(&before, tick);
                let stays = tick < end && next.iter().any(|start| *start <= tick);
                if loops
                    .iter()
                    .any(|clip| e.project().clip(clip.id).unwrap().muted && clip.start <= tick)
                {
                    continue;
                }
                let expected = recorded.or(match (cycle..end).contains(&tick) {
                    true => None,
                    false => was,
                });
                assert!(
                    is(expected) || stays || (recorded.is_none() && is(was)),
                    "seed {seed}, beat {}: {now:?} instead of {expected:?}, was {was:?}",
                    tick as f64 / BEAT as f64
                );
            }
        }
    }
}

/// The window shows it while the recording goes on.
#[test]
fn the_number_of_a_take_is_known_before_it_lands() {
    let mut takes = 0;
    for seed in 0..1_000 {
        let mut rng = SplitMix64(seed);
        let mut e = editor(0);
        let track = e.audio_track();
        add_some_regions(&mut e, track, &mut rng);
        for file in 100..104 {
            // Halves of a folder share a take, copies do not, and a deleted one keeps its number.
            let clips: Vec<_> = e.project().clips_on(track).cloned().collect();
            for clip in clips {
                match rng.below(8) {
                    0 => drop(e.split_clips(&[clip.id], rng.below(60) as Ticks * BEAT)),
                    1 => {
                        let (clip, start) = (clip.id, clip.end());
                        let target = ClipTarget { clip, track, start };
                        drop(e.copy_clips(&[target], false));
                    }
                    2 if clip.chosen.is_some() => {
                        let first = Choice::Take(e.take(clip.id, 0));
                        drop(e.delete_take(first));
                    }
                    _ => {}
                }
            }
            let mut new = some_passes(file, e.project().bpm(), &mut rng);
            // The first one can begin before the cycle or in it.
            if let [first, _, ..] = &mut new.takes[..] {
                let start = first.start + (rng.below(40) as Ticks - 20) * BEAT;
                first.start = start.clamp(0, first.end - BEAT / 4);
            }
            let passes: Vec<_> = (new.takes.iter())
                .map(|take| (take.start, take.end))
                .collect();
            let mode = match rng.below(4) {
                0 => OverlappingAudio::NewRegion,
                _ => OverlappingAudio::TakeFolder,
            };
            // Up to the right end, or stopped before it in every pass.
            let punched = match rng.below(6) {
                0 | 1 => passes.iter().map(|pass| pass.1).max(),
                2 => passes.iter().map(|pass| pass.0).min(),
                _ => None,
            };
            let numbers = e.take_numbers(track, &passes, mode, punched);
            let sung_until = passes.iter().map(|pass| pass.1).max().unwrap();
            // Somebody makes the song faster before it lands.
            if let ([take], None, 0) = (&mut new.takes[..], punched, rng.below(3)) {
                take.end += (take.end - take.start) / 2;
            }
            let tempo = new.bpm.into();
            let made = e.place_recording(track, &new, "Voice", &tempo, mode, sung_until, punched);
            let mut landed = vec![None; passes.len()];
            for clip in made.unwrap() {
                let clip = e.project().clip(clip).unwrap();
                for take in e.project().takes_of(clip).iter().flat_map(|it| &it.takes) {
                    let recording = e.project().recording(take.source).unwrap();
                    if recording.file == new.file {
                        // This is how they were made.
                        let pass = (recording.frame_of(take.start) / 1e6).round() as usize;
                        let number = take.name["Take ".len()..].parse::<usize>().unwrap();
                        landed[pass] = landed[pass].max(Some(number));
                        takes += 1;
                    }
                }
            }
            assert_eq!(
                numbers, landed,
                "seed {seed}, file {file}: {passes:?}, {mode:?}"
            );
        }
    }
    assert!(takes > 1_000, "{takes}");
}

#[test]
fn a_copied_region_can_be_pasted_after_it_is_gone() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 4.0), (0.0, 4.0)]))[0];
    let a = e.take(clip, 0);
    let choice = e.comp(clip, &[stroke(1.0, 2.0, Some(a))]).unwrap();
    e.trim_right(&[(clip, 3 * BAR)]).unwrap();
    e.set_region_transpose(&[clip], -3).unwrap();
    e.set_region_fine_tune(&[clip], 18).unwrap();
    let heard = e.heard(track);
    let copied = e.project().clip(clip).unwrap().clone();
    let parts = e.takes(clip).parts(choice);
    // Changed since then, and cut.
    e.comp(clip, &[stroke(0.0, 4.0, Some(a))]).unwrap();
    e.delete_clips(&[clip]).unwrap();
    let pasted = e.paste_takes(&copied, &parts, track, 0).unwrap();
    assert_eq!(e.heard(track), heard);
    let c = e.project().clip(pasted).unwrap();
    assert_eq!((c.transpose, c.fine_tune), (-3, 18));
    assert_eq!(e.takes(pasted).takes.len(), 2);
    e.trim_right(&[(pasted, 9 * BAR)]).unwrap();
    assert_eq!(e.span(pasted), (0, 4 * BAR));
    // Without the recording there is nothing to paste.
    while e.undo(UndoScope::Edits).is_ok() {}
    assert!(e.paste_takes(&copied, &parts, track, 0).is_err());
}

#[test]
fn strokes_are_kept_as_they_were_made() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 4.0), (0.0, 4.0)]))[0];
    let [a, b] = [e.take(clip, 0), e.take(clip, 1)];
    e.comp(clip, &[stroke(0.0, 2.0, Some(a))]).unwrap();
    e.comp(clip, &[stroke(1.0, 3.0, Some(b))]).unwrap();
    let part = |start: f64, end: f64, take| {
        let Stroke { start, end, .. } = stroke(start, end, None);
        CompPart { start, end, take }
    };
    let parts = [part(0.0, 1.0, a), part(1.0, 4.0, b)];
    assert_eq!(e.takes(clip).comps[0].parts, parts);
    e.undo(UndoScope::Edits).unwrap();
    let parts = [part(0.0, 2.0, a), part(2.0, 4.0, b)];
    assert_eq!(e.takes(clip).comps[0].parts, parts);
}

#[test]
fn deleting_different_takes_offline_still_leaves_one() {
    let mut band = Band::new(3);
    let track = band.editors[0].audio_track();
    let clip = band.editors[0].record(track, &passes(1, &[(0.0, 2.0)]))[0];
    band.sync_all();
    band.editors[1].record(track, &passes(2, &[(0.0, 2.0)]));
    band.sync_all();
    for (who, e) in band.editors.iter_mut().take(2).enumerate() {
        e.delete_take(Choice::Take(e.take(clip, who))).unwrap();
    }
    band.sync_all();
    let e = &band.editors[2];
    assert_eq!(e.takes(clip).takes.len(), 1);
    assert_eq!(e.heard(track).len(), 1);
}

#[test]
fn a_comp_id_cannot_be_used_to_delete_somebody_elses_take() {
    let mut band = Band::new(2);
    let track = band.editors[0].audio_track();
    let clip = band.editors[0].record(track, &passes(1, &[(0.0, 2.0); 2]))[0];
    band.sync_all();
    let e = &mut band.editors[1];
    let id = crate::CompId::from_raw(e.take(clip, 0).raw());
    assert!(e.delete_take(Choice::Comp(id)).is_err());
    assert_eq!(e.takes(clip).takes.len(), 2);
}

#[test]
fn undoing_a_stroke_frees_the_comp_for_undo() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 2.0); 2]))[0];
    let first = e.take(clip, 0);
    e.new_comp(clip).unwrap();
    band.sync_all();
    band.editors[1]
        .comp(clip, &[stroke(0.0, 0.5, Some(first))])
        .unwrap();
    band.sync_all();
    assert!(matches!(
        band.editors[0].undo(UndoScope::Edits),
        Err(EditError::UndoBlocked { .. })
    ));
    band.editors[1].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    band.editors[0].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    assert!(band.editors[0].takes(clip).comps.is_empty());
}

#[test]
fn recording_in_three_four_uses_the_length_of_that_bar() {
    let mut e = editor(0);
    let track = e.audio_track();
    e.set_signature(0, crate::TimeSignature::new(3, 4)).unwrap();
    let clip = e.record(track, &passes(1, &[(1.0, 3.0)]))[0];
    e.record(track, &passes(2, &[(0.0, 1.75)]));
    assert_eq!(e.heard(track), [(0.0, 1.75, 2, 0.0), (1.75, 3.0, 1, 0.75)]);
    assert_eq!(e.takes(clip).takes.len(), 2);
}

#[test]
fn a_punch_rounded_up_to_a_tick_leaves_no_gap_before_the_old_take() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 2.0), (0.0, 2.0)]))[0];
    let mut punch = passes(2, &[(0.0, 0.5)]);
    // At 120 BPM these frames last 30,718.72 ticks.
    punch.frames = 47_998;
    punch.takes[0].end = 30_719;
    e.record(track, &punch);
    let parts = e.project().sections(e.project().clip(clip).unwrap());
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].end, 30_718);
    assert_eq!(parts[1].start, parts[0].end);
}

#[test]
fn a_short_punch_still_plays_the_new_take() {
    let mut e = editor(0);
    let track = e.audio_track();
    e.record(track, &passes(1, &[(0.0, 1.0)]));
    let mut new = passes(2, &[(0.0, 1.0)]);
    new.takes[0].end = crate::TICKS_PER_SHOWN_TICK;
    e.record(track, &new);
    assert_eq!(e.project().audio_spans(track)[0].file, hash(2));
}

#[test]
fn recording_over_a_following_region_when_the_tempo_changed() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 4.0)]))[0];
    e.set_follow_tempo(&[clip], true).unwrap();
    e.set_bpm(Bpm::new(60.0).unwrap()).unwrap();
    // Two bars sung at 120 now occupy one bar of the timeline.
    e.record(track, &passes(2, &[(1.0, 2.0)]));
    let spans = e.project().audio_spans(track);
    assert_eq!((spans[1].start, spans[1].end), (BAR, 2 * BAR));
    assert_eq!(spans[1].frames, 192_000);
    assert_eq!(spans[1].speed, 1.0);
}

#[test]
fn a_punch_at_the_project_end_does_not_move_the_region_left() {
    let mut e = editor(0);
    let track = e.audio_track();
    let start = crate::MAX_TIME - BAR;
    let clip = e
        .add_recording(
            track,
            NewRecording {
                frames: BAR_FRAMES as u64,
                ..two_bars(1)
            },
            start,
            start,
            "",
        )
        .unwrap();
    let mut new = passes(2, &[(0.0, 2.0)]);
    new.takes[0].start = start;
    new.takes[0].end = start + 2 * BAR;
    e.record(track, &new);
    assert_eq!(e.span(clip), (start, crate::MAX_TIME));
}

#[test]
fn deleting_the_longest_take_updates_the_old_player() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 4.0)]))[0];
    e.record(track, &passes(2, &[(0.0, 3.0)]));
    let first = e.takes(clip).takes[0].source;
    e.delete_take(Choice::Take(e.take(clip, 1))).unwrap();
    assert_eq!(
        e.document()
            .record(clip.into())
            .unwrap()
            .object(crate::Field::SOURCE),
        Some(first.into())
    );
}

#[test]
fn simultaneous_overdubs_of_a_plain_region_keep_both_files() {
    let mut band = Band::new(3);
    let track = band.editors[0].audio_track();
    let clip = band.editors[0].record(track, &passes(1, &[(0.0, 4.0)]))[0];
    band.sync_all();
    band.editors[1].record(track, &passes(2, &[(0.0, 4.0)]));
    band.editors[2].record(track, &passes(3, &[(0.0, 4.0)]));
    band.sync_all();
    let project = band.editors[0].project();
    let mut files = project.files_of(project.clip(clip).unwrap());
    files.sort();
    assert_eq!(files, [hash(1), hash(2), hash(3)]);
    // What the region had before is there once, and comes first.
    let takes = project.takes_of(project.clip(clip).unwrap()).unwrap();
    assert_eq!(takes.takes.len(), 3);
    assert_eq!(takes.takes[0].author, band.editors[0].me());

    // Undo would take the other recording away. Deleting a take does not.
    for editor in &mut band.editors[1..] {
        let undone = editor.undo(UndoScope::Edits);
        assert!(
            matches!(undone, Err(EditError::UndoBlocked { .. })),
            "{undone:?}"
        );
        assert_eq!(editor.takes(clip).takes.len(), 3);
    }
    let own = band.editors[1].take(clip, 1);
    band.editors[1].delete_take(Choice::Take(own)).unwrap();
    band.sync_all();
    band.editors[2].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    for editor in &band.editors {
        assert_eq!(editor.heard(track), [(0.0, 4.0, 1, 0.0)]);
    }
}

#[test]
fn undoing_a_recording_does_not_take_one_away_that_nobody_knew_of() {
    for first in [1, 2] {
        let mut band = Band::new(3);
        let track = band.editors[0].audio_track();
        let clip = band.editors[0].record(track, &passes(1, &[(0.0, 4.0)]))[0];
        band.sync_all();
        band.editors[first].record(track, &passes(2, &[(0.0, 4.0)]));
        band.editors[first].undo(UndoScope::Edits).unwrap();
        // Once more, after the region was an ordinary one again.
        band.editors[first].record(track, &passes(4, &[(0.0, 4.0)]));
        band.editors[first].undo(UndoScope::Edits).unwrap();
        // A moment later.
        band.editors[3 - first].set_clock_correction(1_000);
        band.editors[3 - first].record(track, &passes(3, &[(0.0, 4.0)]));
        band.sync_all();
        assert_eq!(band.editors[0].heard(track), [(0.0, 4.0, 3, 0.0)]);
        assert_eq!(band.editors[0].takes(clip).takes.len(), 1);
        let redone = band.editors[first].redo(UndoScope::Edits);
        assert!(matches!(redone, Err(EditError::UndoBlocked { .. })));
    }
}

#[test]
fn simultaneous_first_strokes_make_two_comps_to_choose_from() {
    let mut band = Band::new(2);
    let track = band.editors[0].audio_track();
    let clip = band.editors[0].record(track, &passes(1, &[(0.0, 4.0); 2]))[0];
    let first = band.editors[0].take(clip, 0);
    band.sync_all();
    band.editors[0]
        .comp(clip, &[stroke(0.0, 1.0, Some(first))])
        .unwrap();
    band.editors[1]
        .comp(clip, &[stroke(3.0, 4.0, Some(first))])
        .unwrap();
    band.sync_all();
    // The later one is heard.
    let takes = band.editors[0].takes(clip).clone();
    let [a, b] = &takes.comps[..] else { panic!() };
    assert_eq!([a.name.as_str(), b.name.as_str()], ["Comp A", "Comp B"]);
    assert_eq!([a.parts.len(), b.parts.len()], [2, 2]);
    assert_eq!(band.editors[0].heard(track).len(), 2);
}

#[test]
fn packing_does_not_cover_a_region_in_the_gap() {
    let mut e = editor(0);
    let track = e.audio_track();
    let below = e
        .add_recording(
            track,
            NewRecording {
                frames: 6 * BAR_FRAMES as u64,
                ..two_bars(1)
            },
            0,
            0,
            "",
        )
        .unwrap();
    let a = e.add_recording(track, two_bars(2), BAR, BAR, "").unwrap();
    let b = e
        .add_recording(track, two_bars(3), 4 * BAR, 4 * BAR, "")
        .unwrap();
    let before = e.heard(track);
    let refused = e.pack_takes(&[a, b]);
    assert!(
        matches!(refused, Err(EditError::Impossible(_))),
        "{refused:?}"
    );
    assert_eq!(e.heard(track), before);
    // Not heard, or in the folder as well.
    e.mute_clips(&[below], true).unwrap();
    let before = e.heard(track);
    e.pack_takes(&[a, b]).unwrap();
    assert_eq!(e.heard(track), before);
    e.undo(UndoScope::Edits).unwrap();
    e.undo(UndoScope::Edits).unwrap();
    let before = e.heard(track);
    e.pack_takes(&[a, b, below]).unwrap();
    assert_eq!(e.heard(track), before);
}

#[test]
fn a_split_keeps_the_old_player_on_the_take_heard_in_each_half() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 4.0)]))[0];
    e.record(track, &passes(2, &[(0.0, 3.0)]));
    let right = e.split_clips(&[clip], 3 * BAR).unwrap()[0];
    let first = e.takes(clip).takes[0].source;
    assert_eq!(
        e.document()
            .record(right.into())
            .unwrap()
            .object(crate::Field::SOURCE),
        Some(first.into())
    );
}

#[test]
fn a_new_recording_near_the_project_end_plays_from_its_first_frame() {
    let mut e = editor(0);
    let track = e.audio_track();
    let start = crate::MAX_TIME - BAR;
    let mut new = passes(1, &[(0.0, 2.0)]);
    new.frames = 2 * BAR_FRAMES as u64;
    new.takes[0].start = start;
    new.takes[0].end = start + 2 * BAR;
    e.record(track, &new);
    let spans = e.project().audio_spans(track);
    assert_eq!(
        (spans[0].start, spans[0].end, spans[0].first_frame),
        (start, crate::MAX_TIME, 0)
    );
}

#[test]
fn comping_an_alias_updates_both_old_players() {
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 4.0); 2]))[0];
    e.new_comp(clip).unwrap();
    let alias = e
        .copy_clips(
            &[ClipTarget {
                clip,
                track,
                start: 5 * BAR,
            }],
            true,
        )
        .unwrap()[0];
    let first = e.takes(clip).takes[0].clone();
    e.comp(alias, &[stroke(0.0, 3.0, Some(first.id))]).unwrap();
    assert_eq!(
        e.document()
            .record(clip.into())
            .unwrap()
            .object(crate::Field::SOURCE),
        Some(first.source.into())
    );
}

#[test]
fn deleting_a_take_while_somebody_flexes_it_keeps_their_edit_for_undo() {
    let mut band = Band::new(3);
    let e = &mut band.editors[0];
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 4.0); 2]))[0];
    let take = e.takes(clip).takes[1].clone();
    band.sync_all();
    let point = FlexPoint::new(5 * BAR_FRAMES, 5 * BAR_FRAMES + 4_000);
    band.editors[1].flex(clip, &[point], "Move").unwrap();
    band.editors[0].delete_take(Choice::Take(take.id)).unwrap();
    band.editors[2].delete_clips(&[clip]).unwrap();
    band.sync_all();
    assert!(band.editors[1].project().clip(clip).is_none());
    band.editors[2].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    assert_eq!(band.editors[0].plays(clip), "Take 1");
    band.editors[0].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    let e = &band.editors[1];
    assert_eq!(e.plays(clip), "Take 2");
    assert!(e.project().flex(take.source).points().contains(&point));
}

#[test]
fn split_and_comp_at_the_same_time_keep_the_shared_comp() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 4.0); 2]))[0];
    let first = e.take(clip, 0);
    e.new_comp(clip).unwrap();
    band.sync_all();
    band.editors[0].split_clips(&[clip], 2 * BAR).unwrap();
    band.editors[1]
        .comp(clip, &[stroke(2.5, 3.5, Some(first))])
        .unwrap();
    band.sync_all();
    let before = band.editors[0].heard(track);
    assert_eq!(before[1], (2.5, 3.5, 1, 2.5));
    band.editors[0].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    assert_eq!(band.editors[0].heard(track), before);
    band.editors[0].redo(UndoScope::Edits).unwrap();
    band.sync_all();
    assert_eq!(band.editors[1].heard(track), before);
}

#[test]
fn broken_strokes_and_missing_folder_members_are_safe_to_read() {
    use crate::project::value::Birth;
    use crate::{CompId, Field, TakeFolderId, Value};

    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 2.0); 2]))[0];
    let Choice::Comp(comp) = e.new_comp(clip).unwrap() else {
        panic!()
    };
    let folder = e.takes(clip).id;
    let before = e.heard(track);
    let missing = TakeFolderId::from_raw(900);
    let other = CompId::from_raw(901);
    let no_source = TakeId::from_raw(902);
    e.group("Broken folder", |e| {
        e.put(other, Field::BIRTH, Birth::Comp { folder: missing });
        e.put(no_source, Field::BIRTH, Birth::Take { folder });
        for (comp, start, end) in [(comp, BAR, 0), (other, 0, BAR)] {
            let id = e.new_id();
            e.put(
                id,
                Field::BIRTH,
                Birth::CompPart {
                    comp,
                    start,
                    end,
                    take: Some(no_source),
                },
            );
        }
        Ok(())
    })
    .unwrap();
    check(&e);
    assert_eq!(e.heard(track), before);
    assert_eq!(e.takes(clip).takes.len(), 2);
    e.group("Missing folder", |e| {
        e.put(clip, Field::TAKE, Value::Object(other.into()));
        Ok(())
    })
    .unwrap();
    check(&e);
    assert!(e.project().clip(clip).unwrap().chosen.is_none());
    assert_eq!(e.heard(track), before);
    e.undo(UndoScope::Edits).unwrap();
    check(&e);
    assert_eq!(e.heard(track), before);
}

#[test]
fn undo_describes_a_broken_stroke_without_following_its_target() {
    use crate::project::value::Birth;
    use crate::{CompId, Field};
    for cyclic in [false, true] {
        let mut band = Band::new(2);
        let e = &mut band.editors[0];
        let track = e.audio_track();
        let id = e.new_id();
        e.group("Broken stroke", |e| {
            e.put(
                id,
                Field::BIRTH,
                Birth::CompPart {
                    comp: CompId(if cyclic { id } else { track.0 }),
                    start: 0,
                    end: BAR,
                    take: None,
                },
            );
            Ok(())
        })
        .unwrap();
        band.sync_all();
        band.editors[1]
            .group("Name", |e| {
                e.put(id, Field::NAME, "A");
                Ok(())
            })
            .unwrap();
        band.sync_all();
        let error = band.editors[0].undo(UndoScope::Edits).unwrap_err();
        assert!(error.to_string().contains("comp"), "{error}");
    }
}

#[test]
fn invalid_passes_do_not_replace_a_region() {
    let mut e = editor(0);
    let track = e.audio_track();
    e.record(track, &passes(1, &[(0.0, 4.0)]));
    let before = e.project().clone();
    for (start, end, frame) in [(0, BAR, f64::NAN), (0, BAR, 4_000_000.0), (BAR, 0, 0.0)] {
        let mut new = passes(2, &[(0.0, 2.0)]);
        new.takes[0] = NewTake { start, end, frame };
        assert!(e.record_takes(track, &new, "Voice").is_err());
        assert_eq!(e.project(), &before);
    }
}

#[test]
fn a_late_take_birth_resolves_the_clip_even_alongside_a_rename() {
    use crate::{Field, Value, project::value::Birth};
    let mut e = editor(0);
    let track = e.audio_track();
    let clip = e.record(track, &passes(1, &[(0.0, 2.0); 2]))[0];
    let folder = e.takes(clip);
    let late = e.new_id();
    e.group("Choice arrived first", |e| {
        e.put(clip, Field::TAKE, Value::Object(late));
        Ok(())
    })
    .unwrap();
    assert!(e.project().clip(clip).unwrap().chosen.is_none());
    e.group("Still waiting for the recording", |e| {
        e.put(late, Field::BIRTH, Birth::Take { folder: folder.id });
        e.put(folder.takes[0].id, Field::NAME, "Warm up");
        Ok(())
    })
    .unwrap();
    assert!(e.project().clip(clip).unwrap().chosen.is_some());
    check(&e);
}

#[test]
fn extending_a_stack_to_the_left_keeps_the_order_after_the_punch() {
    let mut e = editor(0);
    let track = e.audio_track();
    let long = NewRecording {
        frames: 6 * BAR_FRAMES as u64,
        ..two_bars(1)
    };
    e.add_recording(track, long, BAR, BAR, "").unwrap();
    e.add_recording(track, two_bars(2), BAR, BAR, "").unwrap();
    e.add_recording(track, two_bars(3), 2 * BAR, 2 * BAR, "")
        .unwrap();
    e.record(track, &passes(4, &[(0.0, 2.0)]));
    assert_eq!(
        e.heard(track),
        [(0.0, 2.0, 4, 0.0), (2.0, 4.0, 3, 0.0), (4.0, 7.0, 1, 3.0)]
    );
}

#[test]
fn a_stack_keeps_its_order_where_it_grows_to_the_left_at_any_tempo() {
    for (old, now) in [(90., 97.), (100., 133.), (110., 97.), (128., 151.)] {
        for from in 0..12 {
            let mut e = editor(0);
            let track = e.audio_track();
            let mut record = |bpm, file, pass| {
                let bpm = Bpm::new(bpm).unwrap();
                e.set_bpm(bpm).unwrap();
                let new = NewTakes {
                    bpm,
                    ..passes(file, &[pass])
                };
                match file {
                    3 => e.record(track, &new),
                    _ => e.record_apart(track, &new),
                }
            };
            record(old, 1, (4.0, 8.0));
            record(now, 2, (4.0, 7.0));
            record(now, 3, (f64::from(from) / 4.0, 5.5));
            let spans = e.project().audio_spans(track);
            let files = [3 * BAR + BEAT, 6 * BAR].map(|tick| {
                let span = spans.iter().find(|s| (s.start..s.end).contains(&tick));
                span.unwrap().file
            });
            assert_eq!(files, [hash(3), hash(2)], "{old}, {now}, from beat {from}");
        }
    }
}

#[test]
fn recording_over_later_reversed_or_stretched_audio_stays_on_top() {
    for reverse in [false, true] {
        let mut e = editor(0);
        let track = e.audio_track();
        let id = e.add_recording(track, two_bars(1), BAR, 0, "").unwrap();
        if reverse {
            e.set_region_reverse(&[id], true).unwrap();
        } else {
            e.set_region_stretch(&[id], 110.).unwrap();
        }
        e.record(track, &passes(2, &[(0., 4.)]));
        assert_eq!(e.heard(track), [(0., 4., 2, 0.)]);
        e.undo(UndoScope::Edits).unwrap();
        assert!(!e.project().clip(id).unwrap().muted);
    }
}

#[test]
fn crossing_runs_through_comp_seams_and_replaces_both_fades() {
    let mut e = editor(0);
    let track = e.audio_track();
    let a = e.record(track, &passes(1, &[(0., 2.), (0., 2.)]))[0];
    let b = e.record(track, &passes(2, &[(2., 4.), (2., 4.)]))[0];
    e.comp(a, &[stroke(0., 1.625, Some(e.take(a, 0)))]).unwrap();
    e.comp(b, &[stroke(0., 0.125, Some(e.take(b, 0)))]).unwrap();
    e.set_fade_length(&[a], false, 1000.).unwrap();
    e.set_fade_type(&[a], crate::FadeType::EqP).unwrap();
    e.set_fade_length(&[b], true, 2000.).unwrap();
    let s = e.project().audio_spans(track);
    assert_eq!(s.len(), 4);
    assert_eq!(s[0].fade_out_ms, 0.);
    assert_eq!(s[1].cross_out, crate::FadeType::EqP);
    assert_eq!(s[3].cross_in, crate::FadeType::EqP);
    assert_eq!((s[3].fade_in_ms, s[3].fade_in_before_ms), (1000., 250.));
}

#[test]
fn trying_a_take_names_only_its_track_and_locked_partners() {
    let mut e = editor(0);
    let tracks = [e.audio_track(), e.audio_track(), e.audio_track()];
    let group = e.add_group("Kit", 1, &tracks[..2]).unwrap();
    e.set_group_setting(group, crate::Field::GROUP_QUANTIZE_LOCKED, true)
        .unwrap();
    let [a, b, c] = e
        .group("Record", |e| {
            Ok([0, 1, 2].map(|i| e.record(tracks[i], &passes(i as u8, &[(0., 2.); 2]))[0]))
        })
        .unwrap();
    e.take_dirty();
    e.take_outgoing();
    let start = e.history_len();
    e.set_volume(tracks[2], -3.).unwrap();
    let outgoing: Vec<_> = e.changes_since(start).cloned().collect();
    let history = e.history();
    let document = e.document().clone();
    let before = e.project().clone();

    for (clip, expected) in [(a, &tracks[..2]), (c, &tracks[2..])] {
        let first = Choice::Take(e.take(clip, 0));
        let (project, dirty) = e.preview(|e| e.choose_take(clip, first)).unwrap();
        assert_eq!(dirty.tracks, expected.iter().copied().collect());
        assert_eq!(project.clip(clip).unwrap().chosen.unwrap().choice, first);
        assert_eq!(project.clip(b) != before.clip(b), clip == a);
        assert_eq!(e.project(), &before);
        assert_eq!(e.document(), &document);
        assert_eq!(e.history(), history);
    }
    assert_eq!(e.take_outgoing(), outgoing);
    assert_eq!(
        e.take_dirty(),
        crate::Dirty {
            tracks: [tracks[2]].into(),
            ..Default::default()
        }
    );
}

#[test]
fn deleting_a_take_used_by_a_comp_keeps_locked_microphones_together() {
    let mut e = editor(0);
    let tracks = [e.audio_track(), e.audio_track()];
    let group = e.add_group("Kit", 1, &tracks).unwrap();
    e.set_group_setting(group, crate::Field::GROUP_QUANTIZE_LOCKED, true)
        .unwrap();
    let [a, b] = e
        .group("Record", |e| {
            Ok([0, 1].map(|i| e.record(tracks[i], &passes(i as u8, &[(0., 2.); 3]))[0]))
        })
        .unwrap();
    let gone = e.take(a, 0);
    e.comp(a, &[stroke(0., 1., Some(gone))]).unwrap();
    assert_eq!(e.out_of_step(), []);
    let before = e.takes(b);
    e.delete_take(Choice::Take(gone)).unwrap();
    assert_eq!(e.out_of_step(), []);
    assert_eq!(e.takes(b).takes, before.takes);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.takes(b), before);
    assert_eq!(e.out_of_step(), []);
    e.redo(UndoScope::Edits).unwrap();
    assert_eq!(e.out_of_step(), []);
}

#[test]
fn the_seam_of_a_flattened_comp_is_a_crossfade_once_somebody_changes_it() {
    use crate::FadeType::{EqP, Out, X};
    let mut e = editor(0);
    let track = e.audio_track();
    let a = e.record(track, &passes(1, &[(0., 2.); 2]))[0];
    e.comp(a, &[stroke(0., 1., Some(e.take(a, 0)))]).unwrap();
    e.flatten_takes(&[a]).unwrap();
    let plays = |e: &Editor| {
        let spans = e.project().audio_spans(track);
        let clips: Vec<_> = spans.iter().map(|s| e.project().clip(s.clip)).collect();
        let shown = e
            .project()
            .crossfade_ms(clips[0].unwrap(), clips[1].unwrap());
        (spans[0].cross_out, spans[0].seam_after, shown)
    };
    assert_eq!(plays(&e), (Out, true, None));
    e.set_fade_type(&[a], EqP).unwrap();
    assert_eq!(plays(&e), (EqP, false, Some(10.)));
    e.set_fade_type(&[a], X).unwrap();
    assert_eq!(plays(&e), (X, false, Some(10.)));
    e.undo(UndoScope::Edits).unwrap();
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(plays(&e), (Out, true, None));
    // An older Moss leaves the mark there when it changes the length.
    e.edit(crate::ChangeKind::Edit, "As 0.2.3", |e| {
        e.put(a, crate::Field::FADE_OUT, 500.);
        Ok(())
    })
    .unwrap();
    assert_eq!(plays(&e), (X, false, Some(500.)));
}

/// Everything about the spans of a track that is heard.
fn sound(e: &Editor, track: TrackId) -> Vec<String> {
    let fade = |cross, ms: f64, beyond: f64, curve| {
        let [ms, beyond] = [ms, beyond].map(|ms| (ms * 1000.).round());
        (ms > 0.).then_some((cross, ms, beyond, curve))
    };
    let spans = e.project().audio_spans(track).into_iter();
    let spans = spans.map(|s| {
        let place = (s.file.0[0], s.start, s.end, s.first_frame, s.frames);
        let (before, after) = (s.fade_in_before_ms, s.fade_out_after_ms);
        let fades = [
            fade(s.cross_in, s.fade_in_ms, before, s.fade_in_curve),
            fade(s.cross_out, s.fade_out_ms, after, s.fade_out_curve),
        ];
        format!(
            "{:?}",
            (place, fades, s.seam_before, s.seam_after, s.gain_db)
        )
    });
    spans.collect()
}

#[test]
fn halves_of_a_folder_join_at_once_only_where_the_sound_goes_on() {
    let cross = |e: &mut Editor, clip| {
        e.set_fade_length(&[clip], false, 100.).unwrap();
        e.set_fade_type(&[clip], crate::FadeType::X).unwrap();
    };
    // The same take before and after a gap, or on both sides of the cut.
    for (silent_until, at_once) in [(1.5, false), (1., true)] {
        let mut e = editor(0);
        let track = e.audio_track();
        let folder = e.record(track, &passes(1, &[(0., 2.); 2]))[0];
        if silent_until > 1. {
            e.comp(folder, &[stroke(1., silent_until, None)]).unwrap();
        }
        let right = e.split_clips(&[folder], BAR).unwrap()[0];
        cross(&mut e, folder);
        assert_eq!(e.joins_at_once(&[folder, right]).unwrap(), at_once);
    }
    // Two takes that are one recording.
    let mut e = editor(0);
    let track = e.audio_track();
    let a = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let b = e.split_clips(&[a], BAR).unwrap()[0];
    let folder = e.pack_takes(&[a, b]).unwrap();
    let right = e.split_clips(&[folder], BAR).unwrap()[0];
    cross(&mut e, folder);
    assert_eq!(e.project().audio_spans(track).len(), 1);
    assert!(e.joins_at_once(&[folder, right]).unwrap());
}

/// Nothing is heard of the folder, but it lies over what is behind the first half.
#[test]
fn a_join_does_not_hide_a_region_under_a_silent_folder() {
    let mut e = editor(0);
    let track = e.audio_track();
    let a = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let b = e.split_clips(&[a], BAR).unwrap()[0];
    let half = BAR / 2;
    let takes = [2, 3].map(|file| {
        e.add_recording(track, two_bars(file), half, half, "")
            .unwrap()
    });
    let folder = e.pack_takes(&takes).unwrap();
    let c = e.project().clip(folder).unwrap();
    let silence = Stroke {
        start: c.source_start,
        end: c.source_end,
        take: None,
    };
    e.comp(folder, &[silence]).unwrap();
    assert_eq!(e.heard(track), [(0., 0.5, 1, 0.), (1., 2., 1, 1.)]);
    let before = e.project().clone();
    let at_once = e.join_clips(&[a, b]);
    assert!(matches!(at_once, Err(crate::EditError::NeedsRecording)));
    let recorded = e.replace_with_recording(&[a, b], two_bars(3), 2 * BAR, "Pair");
    assert!(
        matches!(recorded, Err(crate::EditError::Impossible(why)) if why.starts_with("Another region"))
    );
    assert_eq!(*e.project(), before);
}

/// Playback remembers where something underneath was cut. Nobody hears that.
#[test]
fn two_halves_under_another_region_join_again() {
    let mut e = editor(0);
    let track = e.audio_track();
    let under = e.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let over = e.add_recording(track, two_bars(2), 0, 0, "").unwrap();
    e.trim_right(&[(over, BAR + BEAT)]).unwrap();
    e.set_fade_length(&[over], false, 100.).unwrap();
    e.set_fade_curve(&[over], false, 42).unwrap();
    let right = e.split_clips(&[under], BAR).unwrap()[0];
    assert_eq!(e.join_clips(&[under, right]).unwrap(), under);
}

#[test]
fn joining_two_of_three_flattened_takes_keeps_the_next_seam() {
    let mut e = editor(0);
    let track = e.audio_track();
    let folder = e.record(track, &passes(1, &[(0., 3.); 2]))[0];
    let take = Some(e.take(folder, 0));
    e.comp(folder, &[stroke(0., 1., take), stroke(2., 3., take)])
        .unwrap();
    let parts = e.flatten_takes(&[folder]).unwrap();
    assert_eq!(parts.len(), 3);
    let before = e.project().audio_spans(track);
    // The seam needs some sound behind the end.
    let mut new = two_bars(2);
    new.frames += 480;
    e.replace_with_recording(&parts[..2], new, 2 * BAR, "Voice")
        .unwrap();
    let after = e.project().audio_spans(track);
    assert!(after[0].seam_after && after[1].seam_before);
    assert_eq!(after[1], before[2]);
}

#[test]
fn cuts_joins_and_flattening_are_not_heard() {
    use crate::FadeType::{EqP, Out, X, XS};
    let seeds = std::env::var("MOSS_SEEDS").ok();
    for seed in 0..seeds.and_then(|n| n.parse().ok()).unwrap_or(60) {
        let mut rng = SplitMix64(seed);
        let mut pick = |n: usize| rng.below(n as u64) as usize;
        let mut e = editor(0);
        let track = e.audio_track();
        for i in 0..3 {
            let start = 2. * i as f64 - 0.5 * pick(2) as f64;
            let start = start.max(0.);
            let end = 2. * i as f64 + 2.;
            let is_comp = pick(2) == 0;
            let new = passes(i as u8, &[(start, end); 2][..1 + usize::from(is_comp)]);
            let clip = e.record(track, &new)[0];
            if is_comp {
                let seam = 0.31 + 0.4 * pick(4) as f64;
                let first = stroke(0., seam, Some(e.take(clip, 0)));
                e.comp(clip, &[first]).unwrap();
            }
            let ms = [0., 10., 300., 1000., 5000.];
            e.set_fade_length(&[clip], false, ms[pick(5)]).unwrap();
            e.set_fade_type(&[clip], [Out, X, EqP, XS][pick(4)])
                .unwrap();
            e.set_fade_curve(&[clip], false, [0, 42][pick(2)]).unwrap();
            e.set_clip_gain(&[clip], [0., -6.][pick(2)]).unwrap();
        }
        let before = sound(&e, track);
        for _ in 0..4 {
            let clips: Vec<_> = e.project().clips_on(track).cloned().collect();
            let clip = &clips[pick(clips.len())];
            let near = [BEAT / 16, BEAT, clip.length][pick(3)].min(clip.length);
            let into = pick(near as usize) as Ticks;
            let at = match pick(2) {
                0 => clip.start + into,
                _ => clip.end() - into,
            };
            let what = pick(4);
            if what == 0 && clip.chosen.is_some() {
                e.flatten_takes(&[clip.id]).unwrap();
            } else if clip.can_split_at(at) {
                let right = e.split_clips(&[clip.id], at).unwrap()[0];
                if what == 1 {
                    e.join_clips(&[clip.id, right]).unwrap();
                }
            }
            assert_eq!(sound(&e, track), before, "seed {seed}");
        }
    }
}

#[test]
fn flatten_keeps_the_seam_at_the_cut_even_inside_a_crossing() {
    let mut e = editor(0);
    let track = e.audio_track();
    let a = e.record(track, &passes(1, &[(0., 2.), (0., 2.)]))[0];
    let b = e.record(track, &passes(2, &[(2., 4.), (2., 4.)]))[0];
    e.comp(a, &[stroke(0., 1.875, Some(e.take(a, 0)))]).unwrap();
    e.comp(b, &[stroke(0., 0.125, Some(e.take(b, 0)))]).unwrap();
    e.set_fade_length(&[a], false, 1000.).unwrap();
    e.set_fade_type(&[a], crate::FadeType::EqP).unwrap();
    let played = |e: &Editor| {
        e.project()
            .audio_spans(track)
            .into_iter()
            .map(|s| {
                (
                    (s.file, s.first_frame, s.frames, s.start, s.end),
                    (s.seam_before, s.seam_after),
                    (s.cross_in, s.fade_in_ms, s.fade_in_before_ms),
                    (s.cross_out, s.fade_out_ms, s.fade_out_after_ms),
                )
            })
            .collect::<Vec<_>>()
    };
    let before = played(&e);
    assert_eq!(before.len(), 4);
    assert!(before[0].1.1 && before[1].1.0);
    e.flatten_takes(&[a, b]).unwrap();
    assert_eq!(played(&e), before);
    e.undo(UndoScope::Edits).unwrap();
    e.split_clips(&[a], 2 * BAR - BEAT / 4).unwrap();
    e.split_clips(&[b], 2 * BAR + BEAT / 4).unwrap();
    assert_eq!(played(&e), before);
}
