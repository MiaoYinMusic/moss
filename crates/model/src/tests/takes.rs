//! Take folders: recording over something, and choosing from what was recorded.

use super::*;
use crate::demo::SplitMix64;
use crate::{
    Bpm, Choice, ClipTarget, CompPart, EditError, FlexMode, FlexPoint, Loop, NewTake, NewTakes,
    Stroke, TakeFolder, TakeId, UndoScope,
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
    assert_eq!(e.comp(clip, &strokes).unwrap(), comp);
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
        let spans = spans.map(|s| (s.start, s.end, s.first_frame, s.fade_in_ms, s.fade_out_ms));
        spans.collect::<Vec<_>>()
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
    let fades: Vec<_> = (e.project().audio_spans(track).iter())
        .map(|s| {
            let before = (s.fade_in_ms, s.fade_in_before_ms);
            (before, (s.fade_out_ms, s.fade_out_after_ms))
        })
        .collect();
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

/// What was recorded is heard, from the last pass that has it, and everything else
/// stays as it was.
#[test]
fn recording_never_changes_what_was_not_recorded() {
    for seed in 0..1_000 {
        let mut rng = SplitMix64(seed);
        let mut e = editor(0);
        let track = e.audio_track();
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
        for file in 100..103 {
            let cycle = rng.below(40) as Ticks * BEAT;
            let length = (1 + rng.below(16)) as Ticks * BEAT;
            let takes: Vec<_> = (0..1 + rng.below(3) as i64)
                .map(|pass| NewTake {
                    start: cycle,
                    end: cycle + length - rng.below(2) as Ticks * length / 2,
                    frame: (pass * 1_000_000) as f64,
                })
                .collect();
            let new = NewTakes {
                file: hash(file),
                frames: 4_000_000,
                bpm: e.project().bpm(),
                takes,
            };
            let before = e.project().audio_spans(track);
            // They are muted as a whole if they begin inside of it.
            let loops = e.project().clips_on(track);
            let loops = loops.filter(|clip| clip.looped != Loop::Off && !clip.muted);
            let loops: Vec<_> = loops.cloned().collect();
            e.record(track, &new);
            check(&e);
            let after = e.project().audio_spans(track);
            let at = |spans: &[crate::AudioSpan], tick: Ticks| {
                let span = spans.iter().find(|s| (s.start..s.end).contains(&tick))?;
                let frame = span.first_frame as f64 + (tick - span.start) as f64 * 1.5625;
                Some((span.file, frame))
            };
            let end = new.takes.iter().map(|take| take.end).max().unwrap();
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
                let now = at(&after, tick);
                let is = |other: Option<(FileHash, f64)>| match (now, other) {
                    (Some(a), Some(b)) => a.0 == b.0 && (a.1 - b.1).abs() <= 2.0,
                    (a, b) => a.is_none() && b.is_none(),
                };
                let was = at(&before, tick);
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
