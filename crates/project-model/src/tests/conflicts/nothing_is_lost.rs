//! What must not become worse while two or three people edit at once: a recording stays where
//! it was heard, a song that is settled stays as it is, and nothing is taken back without
//! need.

use std::path::Path;

use super::*;
use crate::change::MixEdit;
use crate::project_folder::{Logged, REFUSED, read_log};
use crate::{ChangeId, Clock, Field};

/// The bars in which this key is heard, in hundredths.
fn bars_of(e: &Editor, track: TrackId, key: u8) -> Vec<Ticks> {
    let notes = e.project().performance(track).notes.into_iter();
    let notes = notes.filter(|note| note.key == key);
    notes.map(|note| note.start * 100 / BAR).collect()
}

fn later(e: &Editor, clip: ClipId, bars: Ticks) -> ClipTarget {
    let clip = e.project().clip(clip).unwrap();
    ClipTarget {
        clip: clip.id,
        track: clip.track,
        start: clip.start + bars * BAR,
    }
}

/// Anna plays a note at bar 3 into a region, while Ben cuts off its end. Her Moss makes a
/// region for the note.
fn hidden_recording(band: &mut Band, way: &Way) -> (TrackId, ClipId, ClipId) {
    let anna = &mut band.editors[0];
    let keys = anna.add_track(TrackKind::Instrument, "Keys", None);
    let keys = keys.unwrap();
    let region = anna.chords(keys, 0, 4 * BAR);
    way.part(band);
    let played = [note(3 * BAR + BEAT, BEAT, 99)];
    band.editors[0]
        .record_midi(keys, Some(region), 3 * BAR, 4 * BAR, &played, &[])
        .unwrap();
    band.editors[1].trim_right(&[(region, 2 * BAR)]).unwrap();
    let told = way.settle(band);
    assert_eq!(outcomes(&told[0]), [Outcome::Recovered]);
    assert_eq!(bars_of(&band.editors[0], keys, 99), [325]);
    let clips = band.editors[0].project().clips_on(keys);
    let made = clips.map(|clip| clip.id).find(|id| *id != region).unwrap();
    (keys, region, made)
}

#[test]
fn a_region_that_was_made_for_a_recording_stays_beside_its_alias() {
    for who in 0..2 {
        every_way(2, |band, way| {
            let (keys, _, made) = hidden_recording(band, way);
            let e = &mut band.editors[who];
            let to = later(e, made, 20);
            e.copy_clips(&[to], true).unwrap();
            // Its author's Moss looks at the song again when the server has got the alias.
            for _ in 0..2 {
                let told = way.settle(band);
                assert!(told.iter().all(Vec::is_empty), "{told:?}");
                assert_eq!(bars_of(&band.editors[0], keys, 99), [325, 2325], "{who}");
                band.editors[1 - who].add_marker(BAR, "Here").unwrap();
            }
        });
    }
}

/// The old region shows the recording again for a while. Nobody has said that it should be
/// gone after that.
#[test]
fn a_recording_is_heard_after_each_undo_and_redo_of_what_had_hidden_it() {
    every_way(2, |band, way| {
        let (keys, ..) = hidden_recording(band, way);
        for is_undo in [true, false, true, false] {
            let ben = &mut band.editors[1];
            match is_undo {
                true => drop(ben.undo(UndoScope::Edits).unwrap()),
                false => drop(ben.redo(UndoScope::Edits).unwrap()),
            }
            way.settle(band);
            let bars = bars_of(&band.editors[0], keys, 99);
            assert!(bars.contains(&325), "undo {is_undo}: {bars:?}");
        }
    });
}

#[test]
fn a_recording_is_heard_after_its_region_was_drawn_out_and_that_was_undone() {
    for who in 0..2 {
        every_way(2, |band, way| {
            let (keys, region, _) = hidden_recording(band, way);
            let e = &mut band.editors[who];
            e.trim_right(&[(region, 4 * BAR)]).unwrap();
            way.settle(band);
            assert!(bars_of(&band.editors[0], keys, 99).contains(&325));
            band.editors[who].undo(UndoScope::Edits).unwrap();
            way.settle(band);
            assert_eq!(bars_of(&band.editors[0], keys, 99), [325], "{who}");
        });
    }
}

/// A recording that is hidden gets a region of its own only if nobody hears it anywhere. An
/// alias at another place is enough for that.
#[test]
#[ignore = "known to fail, see the comment"]
fn a_recording_is_heard_where_it_was_played_also_if_an_alias_shows_it_elsewhere() {
    every_way(2, |band, way| {
        let anna = &mut band.editors[0];
        let keys = anna.add_track(TrackKind::Instrument, "Keys", None);
        let keys = keys.unwrap();
        let region = anna.chords(keys, 0, 4 * BAR);
        way.part(band);
        let anna = &mut band.editors[0];
        let played = [note(3 * BAR + BEAT, BEAT, 99)];
        anna.record_midi(keys, Some(region), 3 * BAR, 4 * BAR, &played, &[])
            .unwrap();
        let to = later(anna, region, 20);
        anna.copy_clips(&[to], true).unwrap();
        band.editors[1].trim_right(&[(region, 2 * BAR)]).unwrap();
        way.settle(band);
        assert_eq!(bars_of(&band.editors[0], keys, 99), [325, 2325]);
    });
}

/// Check the song on every computer, also after closing and opening it.
fn after_trimming(people: usize, test: impl Fn(&mut Band, &Way)) {
    every_way(people, |band, way| {
        let folders: Vec<_> = (0..people)
            .map(|who| {
                let name = format!("trim-{who}-{:?}", std::thread::current().id());
                let scratch = Scratch::new(&name);
                on_disk(band, who, &scratch);
                scratch
            })
            .collect();
        test(band, way);
        let sent = band.server.len();
        let before = band.editors[0].project().clone();
        assert!(way.settle(band).iter().all(Vec::is_empty));
        assert_eq!(band.server.len(), sent);
        for (who, folder) in folders.iter().enumerate() {
            reopen(band, who, folder);
            let e = &mut band.editors[who];
            opens_in_silence(e);
            assert_eq!(e.project(), &before);
        }
        assert!(way.settle(band).iter().all(Vec::is_empty));
        assert_eq!(band.server.len(), sent);
    });
}

fn across_sections(band: &mut Band, way: &Way) -> (Song, ClipId) {
    let song = song(&mut band.editors[0]);
    let region = band.editors[0].join_clips(&song.clips[..2]).unwrap();
    way.part(band);
    (song, region)
}

fn joined(band: &mut Band, way: &Way) -> (TrackId, ClipId) {
    let (song, region) = across_sections(band, way);
    (song.track, region)
}

fn cut(e: &mut Editor, region: ClipId, bar: Ticks) -> ClipId {
    e.split_clips(&[region], bar * BAR).unwrap()[0]
}

fn trim(e: &mut Editor, region: ClipId, bar: Ticks) {
    e.trim_right(&[(region, bar * BAR)]).unwrap();
}

fn check_note(band: &mut Band, way: &Way, track: TrackId, bars: &[Ticks]) {
    let told = way.settle(band);
    assert_eq!(bars_of(&band.editors[0], track, 99), bars);
    let recovered = vec![Outcome::Recovered; usize::from(!bars.is_empty())];
    assert_eq!(outcomes(&told[0]), recovered, "{told:?}");
}

/// Ben's computer has heard the note when it repeats the trim. Ben had not.
#[test]
fn a_recording_is_heard_after_its_region_was_split_and_trimmed() {
    after_trimming(2, |band, way| {
        let (track, region) = joined(band, way);
        let anna = &mut band.editors[0];
        play(anna, track, region, 3);
        cut(anna, region, 4);
        trim(&mut band.editors[1], region, 2);
        check_note(band, way, track, &[300]);
    });
}

#[test]
fn the_left_edge_of_the_new_part_does_not_hide_a_recording() {
    after_trimming(2, |band, way| {
        let (track, region) = joined(band, way);
        let anna = &mut band.editors[0];
        play(anna, track, region, 3);
        cut(anna, region, 2);
        band.editors[1].trim_left(&[(region, 4 * BAR)]).unwrap();
        check_note(band, way, track, &[300]);
    });
}

#[test]
fn a_recording_is_heard_after_two_cuts_and_a_trim() {
    after_trimming(2, |band, way| {
        let (track, region) = joined(band, way);
        let anna = &mut band.editors[0];
        play(anna, track, region, 3);
        let part = cut(anna, region, 2);
        cut(anna, part, 3);
        band.editors[1].trim_left(&[(region, 4 * BAR)]).unwrap();
        check_note(band, way, track, &[300]);
    });
}

#[test]
fn a_trim_repeated_for_a_second_cut_still_knows_only_the_first_edit() {
    after_trimming(3, |band, way| {
        let (track, region) = joined(band, way);
        let anna = &mut band.editors[0];
        play(anna, track, region, 5);
        let part = cut(anna, region, 2);
        band.sync(0);
        band.sync(2);
        trim(&mut band.editors[1], region, 4);
        let first = band.editors[1].history.steps.last().unwrap().change.id;
        band.sync(1);
        let ben = &mut band.editors[1];
        ben.settle_crossings().unwrap();
        assert_eq!(ben.project().clip(part).unwrap().end(), 4 * BAR);
        // Carla has Anna's cut but neither of Ben's steps.
        let next = cut(&mut band.editors[2], part, 3);
        band.sync(2);
        check_note(band, way, track, &[500]);
        let repeats: Vec<_> = band
            .server
            .iter()
            .flat_map(Change::mix_edits)
            .filter_map(|edit| match edit {
                crate::change::MixEdit::Repeats(edits) => Some(edits),
                _ => None,
            })
            .collect();
        // The edges put back where the cuts were are not trims.
        let right = |clip: ClipId| vec![(first, vec![(clip.0, crate::Field::RIGHT)])];
        assert_eq!(repeats, [right(part), right(next)]);
    });
}

fn sing(e: &mut Editor, track: TrackId, file: u8) {
    let new = NewTakes {
        file: hash(file),
        frames: 96_000,
        bpm: e.project().bpm(),
        takes: vec![NewTake {
            start: 3 * BAR,
            end: 4 * BAR,
            frame: 0.0,
        }],
    };
    e.record_takes(track, &new, "Take").unwrap();
}

fn voice(band: &mut Band, way: &Way, in_folder: bool) -> (TrackId, ClipId) {
    let anna = &mut band.editors[0];
    let track = anna.audio_track();
    let mut new = two_bars(1);
    new.frames *= 4;
    let region = anna.add_recording(track, new, 0, 0, "Voice").unwrap();
    if in_folder {
        sing(anna, track, 2);
    }
    way.part(band);
    (track, region)
}

fn a_take_is_heard(in_folder: bool) {
    after_trimming(2, |band, way| {
        let (track, region) = voice(band, way, in_folder);
        let anna = &mut band.editors[0];
        sing(anna, track, 3);
        cut(anna, region, 5);
        trim(&mut band.editors[1], region, 2);
        let told = way.settle(band);
        let spans = band.editors[0].project().audio_spans(track);
        let heard = spans.iter().filter(|s| s.file == hash(3));
        let heard: Vec<_> = heard.map(|s| (s.start, s.frames)).collect();
        assert_eq!(heard, [(3 * BAR, 96_000)]);
        assert_eq!(outcomes(&told[0]), [Outcome::Recovered]);
    });
}

#[test]
fn a_take_is_heard_after_a_cut_and_a_trim() {
    a_take_is_heard(false);
}

#[test]
fn a_take_in_a_folder_is_heard_after_a_cut_and_a_trim() {
    a_take_is_heard(true);
}

#[test]
fn a_recording_is_heard_after_a_cut_and_the_removal_of_a_section() {
    after_trimming(2, |band, way| {
        let (song, region) = across_sections(band, way);
        let anna = &mut band.editors[0];
        play(anna, song.track, region, 5);
        cut(anna, region, 6);
        band.editors[1]
            .remove_song_sections(&song.sections[1..2])
            .unwrap();
        let told = way.settle(band);
        assert_eq!(bars_of(&band.editors[0], song.track, 99), [500]);
        // Only if the removal came first does the split go and the note need a region.
        let recovered = told[0].iter().filter(|it| it.outcome == Outcome::Recovered);
        assert_eq!(
            recovered.count(),
            usize::from(way.order[0] == 1),
            "{told:?}"
        );
    });
}

#[test]
fn a_recording_is_heard_when_the_section_is_cleared() {
    after_trimming(2, |band, way| {
        let (song, region) = across_sections(band, way);
        let anna = &mut band.editors[0];
        play(anna, song.track, region, 5);
        cut(anna, region, 3);
        band.editors[1]
            .clear_song_sections(&song.sections[1..2])
            .unwrap();
        check_note(band, way, song.track, &[500]);
    });
}

#[test]
fn a_recording_is_heard_when_both_parts_get_independent_notes() {
    after_trimming(2, |band, way| {
        let (track, region) = joined(band, way);
        let anna = &mut band.editors[0];
        play(anna, track, region, 5);
        cut(anna, region, 4);
        band.editors[1].make_independent(&[region]).unwrap();
        check_note(band, way, track, &[500]);
    });
}

/// Anna moves a section, which cuts the region, and splits the part in there. The trim leaves
/// nothing of its first half, so Ben's computer deletes that.
#[test]
fn a_recording_is_heard_when_a_repeated_trim_deletes_its_region() {
    after_trimming(2, |band, way| {
        let (song, region) = across_sections(band, way);
        let anna = &mut band.editors[0];
        play(anna, song.track, region, 4);
        anna.move_song_sections(&song.sections[1..2], None).unwrap();
        let clips = anna.project().clips_on(song.track);
        let part = clips.max_by_key(|clip| clip.start).unwrap().id;
        cut(anna, part, 13);
        band.editors[1].trim_left(&[(region, 5 * BAR)]).unwrap();
        check_note(band, way, song.track, &[1200]);
    });
}

/// Anna trims the region, and gets Ben's cut while she records into the part behind it. Then her
/// own computer does the trim again.
#[test]
fn an_earlier_trim_of_the_performer_does_not_hide_the_recording() {
    after_trimming(2, |band, way| {
        let (track, region) = joined(band, way);
        trim(&mut band.editors[0], region, 4);
        let part = cut(&mut band.editors[1], region, 2);
        band.sync(1);
        band.sync(0);
        play(&mut band.editors[0], track, part, 5);
        check_note(band, way, track, &[500]);
    });
}

fn agent(task: u64) -> Agent {
    Agent {
        task,
        name: "Band".into(),
    }
}

fn last(e: &Editor) -> ChangeId {
    e.history.steps.last().unwrap().change.id
}

/// The same work in one request or in two.
fn request(
    e: &mut Editor,
    together: bool,
    first: impl Fn(&mut Editor),
    second: impl Fn(&mut Editor),
) -> [ChangeId; 2] {
    request_at(e, 1, together, first, second)
}

fn request_at(
    e: &mut Editor,
    task: u64,
    together: bool,
    first: impl Fn(&mut Editor),
    second: impl Fn(&mut Editor),
) -> [ChangeId; 2] {
    e.set_agent(Some(agent(task)));
    let ids = if together {
        e.group("Edges", |e| {
            e.begin_action("first");
            first(e);
            e.begin_action("second");
            second(e);
            Ok(())
        })
        .unwrap();
        [last(e); 2]
    } else {
        first(e);
        let id = last(e);
        e.set_agent(Some(agent(task + 1)));
        second(e);
        [id, last(e)]
    };
    e.set_agent(None);
    ids
}

fn undo_action(e: &mut Editor, ids: [ChangeId; 2], n: usize) -> Result<(), EditError> {
    if ids[0] == ids[1] {
        e.undo_agent_actions(&ids[..1], agent(3), &[1], &[n], |_| Ok(()))
            .map(drop)
    } else {
        e.undo_agent_changes(&[ids[n - 1]], agent(3), n as u64)
    }
}

fn undo_edge(people: usize) {
    for together in [false, true] {
        let mut band = Band::new(people);
        let e = &mut band.editors[0];
        let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let region = e.add_midi_clip(track, 0, 8 * BAR, "R").unwrap();
        let source = e.project().clip(region).unwrap().source;
        trim(e, region, 2);
        let here = |e: &mut Editor| {
            e.add_marker(BAR, "Here").unwrap();
        };
        let edge = request(e, together, |e| trim(e, region, 8), here);
        band.sync_all();
        let e = &mut band.editors[people - 1];
        let add = |e: &mut Editor| {
            if people == 1 {
                e.add_notes(source, &[note(5 * BAR, BEAT, 99)]).unwrap();
            } else {
                play(e, track, region, 5);
            }
        };
        let music = request_at(e, 4, together, add, |e| {
            e.add_marker(2 * BAR, "There").unwrap();
        });
        if together {
            e.undo_agent_actions(&music[..1], agent(6), &[4], &[2], |_| Ok(()))
                .unwrap();
        } else {
            e.undo_agent_changes(&music[1..], agent(6), 5).unwrap();
        }
        band.sync_all();
        let e = &mut band.editors[0];
        assert_eq!(bars_of(e, track, 99), [500]);
        let blocked = |result: Result<(), EditError>| {
            let error = result.unwrap_err();
            let EditError::UndoBlocked {
                blocking, label, ..
            } = error
            else {
                panic!("{error}");
            };
            assert_eq!(blocking, Some(music[0]));
            if together {
                assert_eq!(label, "Undo Edges");
            }
        };
        // The whole step is checked without taking the history apart.
        blocked(e.undo_agent_changes(&edge[..1], agent(7), 1));
        blocked(undo_action(e, edge, 1));
        band.sync_all();
        for e in &band.editors {
            assert_eq!(bars_of(e, track, 99), [500]);
        }

        band.editors[people - 1]
            .undo_agent_changes(&music[..1], agent(8), 4)
            .unwrap();
        band.sync_all();
        undo_action(&mut band.editors[0], edge, 1).unwrap();
        band.sync_all();
        assert_eq!(band.editors[0].span(region), (0, 2 * BAR));
    }
}

#[test]
fn a_note_of_a_step_undone_in_part_keeps_the_edge() {
    undo_edge(1);
}

#[test]
fn a_recording_of_a_step_undone_in_part_keeps_the_edge() {
    undo_edge(2);
}

fn marked(c: &Change, part: ClipId, field: Field, first: ChangeId) -> bool {
    c.mix_edits()
        .any(|m| matches!(m, MixEdit::Repeats(r) if r == [(first, vec![(part.0, field)])]))
}

#[test]
fn an_agents_trim_goes_to_the_part_without_hiding_the_recording() {
    for together in [false, true] {
        after_trimming(2, |band, way| {
            let (track, region) = joined(band, way);
            let other = &mut band.editors[0];
            play(other, track, region, 5);
            let part = cut(other, region, 2);
            let ids = request(
                &mut band.editors[1],
                together,
                |e| trim(e, region, 4),
                |e| e.rename_track(track, "Piano").unwrap(),
            );
            check_note(band, way, track, &[500]);
            let e = &band.editors[1];
            assert_eq!(e.project().clip(part).unwrap().end(), 4 * BAR);
            assert_eq!(e.actions_of(ids[0]).len(), if together { 2 } else { 0 });
            let repeated = band
                .server
                .iter()
                .find(|c| marked(c, part, Field::RIGHT, ids[0]))
                .unwrap();
            assert_eq!(repeated.author.agent, Some(agent(1)));
        });
    }
}

#[test]
fn an_agents_renewed_trim_does_not_hide_the_recording() {
    for together in [false, true] {
        for undo in [0, 1, 2] {
            after_trimming(2, |band, way| {
                let (track, region) = joined(band, way);
                let other = &mut band.editors[0];
                let part = cut(other, region, 2);
                play(other, track, part, 5);
                // An older cut can also win when an undo puts its edge back.
                if way.late == 1 {
                    other.set_clock_correction(120_000);
                    other.trim_left(&[(part, 3 * BAR)]).unwrap();
                    other.undo(UndoScope::Edits).unwrap();
                }
                let e = &mut band.editors[1];
                assert_eq!(cut(e, region, 2), part);
                let ids = request(
                    e,
                    together,
                    |e| e.trim_left(&[(part, 6 * BAR)]).unwrap(),
                    |e| e.rename_track(track, "Piano").unwrap(),
                );
                check_note(band, way, track, &[500]);
                let e = &band.editors[1];
                assert_eq!(e.actions_of(ids[0]).len(), if together { 2 } else { 0 });
                assert!(band.server.iter().any(|c| c.label == "Keep Recording"));
                let keep = band.server.iter().find(|c| c.label == "Keep Edit").unwrap();
                assert!(marked(keep, part, Field::LEFT, ids[0]));
                assert_eq!(e.project().clip(part).unwrap().start, 6 * BAR);
                if undo == 0 {
                    return;
                }
                let e = &mut band.editors[1];
                let result = undo_action(e, ids, undo);
                // A later cut protects the region, also for a step of its own.
                if undo == 1 && way.late == 0 {
                    assert!(matches!(result, Err(EditError::UndoBlocked { .. })));
                    return;
                }
                result.unwrap();
                let receipt = last(e);
                let sent = band.server.len();
                for redo in [false, true] {
                    if redo {
                        band.editors[1]
                            .undo_agent_changes(&[receipt], agent(4), 3)
                            .unwrap();
                    }
                    assert!(way.settle(band).iter().all(Vec::is_empty));
                    let e = &band.editors[1];
                    let edge = if !redo && undo == 1 { 2 } else { 6 };
                    let name = if !redo && undo == 2 { "Keys" } else { "Piano" };
                    assert_eq!(e.project().clip(part).unwrap().start, edge * BAR);
                    assert_eq!(e.project().track(track).unwrap().name, name);
                    assert_eq!(bars_of(e, track, 99), [500]);
                    assert_eq!(band.server.len(), sent + 1 + usize::from(redo));
                    if undo == 2 {
                        let entry = e.document.entry(part.0, Field::LEFT).unwrap();
                        let by = &e.history.step(entry.stamp).unwrap().change;
                        assert!(marked(by, part, Field::LEFT, ids[0]));
                    }
                }
            });
        }
    }
}

#[test]
fn keep_edit_uses_the_trim_that_was_not_undone() {
    for together in [false, true] {
        every_way(2, |band, way| {
            let (track, region) = joined(band, way);
            let other = &mut band.editors[0];
            let part = cut(other, region, 2);
            play(other, track, part, 5);
            let e = &mut band.editors[1];
            assert_eq!(cut(e, region, 2), part);
            let ids = request(
                e,
                together,
                |e| e.trim_left(&[(part, 4 * BAR)]).unwrap(),
                |e| e.trim_left(&[(part, 6 * BAR)]).unwrap(),
            );
            undo_action(e, ids, 2).unwrap();
            let receipt = last(e);
            way.settle(band);
            let e = &band.editors[1];
            assert_eq!(e.project().clip(part).unwrap().start, 4 * BAR);
            let keep = band.server.iter().find(|c| c.label == "Keep Edit");
            assert_eq!(keep.is_some(), way.late == 0);
            if let Some(keep) = keep {
                assert!(marked(keep, part, Field::LEFT, receipt));
            }
            assert_eq!(bars_of(e, track, 99), [500]);
        });
    }
}

#[test]
fn keep_edit_reads_what_is_left_of_the_other_cut() {
    for together in [false, true] {
        every_way(2, |band, way| {
            let (_, region) = joined(band, way);
            let e = &mut band.editors[1];
            let part = cut(e, region, 2);
            e.trim_left(&[(part, 6 * BAR)]).unwrap();
            let first = last(e);
            let other = &mut band.editors[0];
            let ids = request(
                other,
                together,
                |e| assert_eq!(cut(e, region, 2), part),
                |e| e.trim_left(&[(part, 6 * BAR)]).unwrap(),
            );
            undo_action(other, ids, 2).unwrap();
            way.settle(band);
            let e = &band.editors[1];
            assert_eq!(e.project().clip(part).unwrap().start, 6 * BAR);
            let kept = band
                .server
                .iter()
                .any(|c| marked(c, part, Field::LEFT, first));
            assert_eq!(kept, way.late == 0);
        });
    }
}

/// Of the two trims only the first is left when it goes to the part.
#[test]
fn the_other_part_does_not_get_a_trim_that_was_undone() {
    for together in [false, true] {
        every_way(2, |band, way| {
            let (track, region) = joined(band, way);
            let part = cut(&mut band.editors[0], region, 2);
            let e = &mut band.editors[1];
            let ids = request(e, together, |e| trim(e, region, 6), |e| trim(e, region, 4));
            undo_action(e, ids, 2).unwrap();
            way.settle(band);
            let e = &band.editors[1];
            assert_eq!(e.project().clip(part).unwrap().end(), 6 * BAR);
            assert_eq!(bars_of(e, track, 61), [500]);
        });
    }
}

fn shared_cut(band: &mut Band, way: &Way) -> (TrackId, ClipId, ClipId) {
    let (track, region) = joined(band, way);
    let anna = &mut band.editors[0];
    let part = cut(anna, region, 2);
    play(anna, track, part, 5);
    let ben = &mut band.editors[1];
    let part = cut(ben, region, 2);
    ben.trim_left(&[(part, 6 * BAR)]).unwrap();
    (track, region, part)
}

#[test]
fn a_renewed_trim_does_not_hide_a_recording() {
    after_trimming(2, |band, way| {
        let (track, ..) = shared_cut(band, way);
        check_note(band, way, track, &[500]);
        let renewed = band.server.iter().any(|c| c.label == "Keep Edit");
        assert_eq!(renewed, way.late == 0);
    });
}

/// Anna and Ben make the same cut and assign the same modulation in one step, as an agent does,
/// and Ben goes on with one of its three values. Anna's step is the later one, so his Moss puts
/// back what he has done. Whatever they do next, the three values are those of one edit.
#[test]
fn a_kept_edit_leaves_no_half_modulation() {
    const PAIR: u16 = 16384 + 4096;
    let [bens, annas, new] = [[0.3, 1.0, 0.0], [0.5, 1.0, 0.0], [0.2, 0.0, 3.0]];
    for turned in 0..3 {
        let mut kept = bens;
        kept[turned] = [0.7, 0.0, 2.0][turned];
        for (next, wanted) in [
            ("nothing", kept),
            ("Anna turns", kept),
            ("Anna turns another", kept),
            ("Anna undoes", kept),
            ("Ben undoes", bens),
        ] {
            let mut band = Band::new(2);
            let anna = &mut band.editors[0];
            let keys = anna.synth_track("Serum");
            let region = anna.chords(keys, 0, 4 * BAR);
            let (number, name) = (3, "Wave Synth".into());
            let device = crate::Device::Instrument { number, name };
            let slot = anna.add_slot(keys, device, None, None).unwrap();
            let (order, late) = (vec![0, 1], 0);
            let way = Way { order, late };
            way.part(&mut band);
            let turn = |e: &mut Editor, values: [f64; 3]| {
                let values: Vec<_> = (PAIR..).zip(values.map(Some)).collect();
                e.turn_knobs(slot, &values)
            };
            let step = |e: &mut Editor, values| {
                e.group("Agent", |e| {
                    e.split_clips(&[region], BAR)?;
                    turn(e, values)
                })
                .unwrap();
            };
            step(&mut band.editors[1], bens);
            turn(&mut band.editors[1], kept).unwrap();
            step(&mut band.editors[0], annas);
            way.meet(&mut band);
            let ben = &mut band.editors[1];
            // What his Moss puts back is later than what Anna does before she gets it.
            ben.set_clock_correction(120_000);
            ben.settle_crossings().unwrap();
            assert_eq!(ben.history.steps.last().unwrap().change.label, "Keep Edit");
            if next == "Anna turns" {
                turn(&mut band.editors[0], new).unwrap();
            }
            if next == "Anna turns another" {
                // The price: that is gone, too, as if both had turned the pair at one moment.
                let part = (turned + 1) % 3;
                let value = (PAIR + part as u16, Some(new[part]));
                band.editors[0].turn_knobs(slot, &[value]).unwrap();
            }
            way.meet(&mut band);
            match next {
                "Anna undoes" => drop(band.editors[0].undo(UndoScope::Edits).unwrap()),
                "Ben undoes" => drop(band.editors[1].undo(UndoScope::Everything).unwrap()),
                _ => {}
            }
            let told = way.settle(&mut band);
            if next == "Anna turns another" {
                assert!(told.iter().all(Vec::is_empty), "{turned}: {told:?}");
            }
            let e = &band.editors[0];
            let entry = |id| {
                let field = Field::parameter(id).unwrap();
                e.document.entry(slot.0, field).unwrap()
            };
            let there = [PAIR, PAIR + 1, PAIR + 2].map(entry);
            let edits = there.map(|it| (it.stamp, it.origin));
            assert_eq!(edits, [edits[0]; 3], "{turned}, {next}");
            let values = there.map(|it| it.value.clone());
            assert_eq!(values, wanted.map(crate::Value::Number), "{turned}, {next}");
        }
    }
}

/// Anna has heard the note after Ben's first step. Only the next one hides it.
fn trim_in_two_passes(band: &mut Band, way: &Way) -> TrackId {
    let (track, region) = joined(band, way);
    let anna = &mut band.editors[0];
    play(anna, track, region, 5);
    cut(anna, region, 2);
    trim(&mut band.editors[1], region, 4);
    way.meet(band);
    assert!(band.editors[0].settle_crossings().unwrap().is_empty());
    assert_eq!(bars_of(&band.editors[0], track, 99), [500]);
    band.editors[1].settle_crossings().unwrap();
    track
}

#[test]
fn a_recording_is_heard_when_the_repeated_trim_arrives_later() {
    after_trimming(2, |band, way| {
        let track = trim_in_two_passes(band, way);
        check_note(band, way, track, &[500]);
    });
}

#[test]
fn a_trim_repeated_by_0_2_8_still_counts_as_made_on_purpose() {
    after_trimming(2, |band, way| {
        let track = trim_in_two_passes(band, way);
        let mut sent = band.editors[1].take_outgoing();
        assert_eq!(sent.len(), 1);
        let trim = &mut sent[0];
        assert_eq!(trim.rest[1], 4);
        trim.rest.truncate(usize::from(trim.is_looked_after()));
        band.server.extend(sent);
        check_note(band, way, track, &[]);
    });
}

#[test]
fn a_trim_after_hearing_the_recording_stands() {
    after_trimming(2, |band, way| {
        let (track, region) = joined(band, way);
        play(&mut band.editors[0], track, region, 5);
        way.meet(band);
        cut(&mut band.editors[0], region, 2);
        trim(&mut band.editors[1], region, 4);
        check_note(band, way, track, &[]);
    });
}

#[test]
fn a_second_trim_after_drawing_out_the_edge_stands() {
    after_trimming(2, |band, way| {
        let (track, region) = joined(band, way);
        play(&mut band.editors[0], track, region, 5);
        trim(&mut band.editors[1], region, 4);
        band.sync(0);
        band.sync(1);
        let ben = &mut band.editors[1];
        trim(ben, region, 7);
        trim(ben, region, 4);
        cut(&mut band.editors[0], region, 2);
        check_note(band, way, track, &[]);
    });
}

/// Her own computer does the trim of the left part to the right one as well.
#[test]
fn repeating_my_trim_of_the_other_half_does_not_hide_my_note() {
    after_trimming(2, |band, way| {
        let (track, region) = joined(band, way);
        let anna = &mut band.editors[0];
        let part = cut(anna, region, 2);
        play(anna, track, part, 5);
        trim(anna, region, 4);
        assert_eq!(bars_of(anna, track, 99), [500]);
        cut(&mut band.editors[1], region, 2);
        check_note(band, way, track, &[500]);
    });
}

fn settle_among(band: &mut Band, order: &[usize]) -> Vec<Vec<EditConflict>> {
    let mut told = vec![vec![]; band.editors.len()];
    for _ in 0..8 {
        for &who in order {
            band.sync(who);
            told[who].extend(band.editors[who].settle_crossings().unwrap());
            band.sync(who);
        }
    }
    told
}

/// Ben still hears the note in the copy. His own computer repeats that step.
#[test]
fn a_note_is_heard_after_making_its_region_independent_and_joining_part_of_it() {
    after_trimming(2, |band, way| {
        let (song, region) = across_sections(band, way);
        let ben = &mut band.editors[1];
        let at = 4 * BAR + 480;
        ben.record_midi(
            song.track,
            Some(region),
            at,
            at + BEAT,
            &[note(at, 100, 99)],
            &[],
        )
        .unwrap();
        ben.make_independent(&[region]).unwrap();
        let anna = &mut band.editors[0];
        let part = cut(anna, region, 4);
        anna.join_clips(&[part, song.clips[2]]).unwrap();
        let told = settle_among(band, &way.order);
        band.sync_all();
        assert_eq!(bars_of(&band.editors[0], song.track, 99), [400]);
        assert_eq!(outcomes(&told[1]), [Outcome::Recovered]);
    });
}

fn check_take(band: &mut Band, way: &Way, track: TrackId, parts: usize, count: usize) {
    let told = way.settle(band);
    let song = band.editors[0].project();
    let spans = song.audio_spans(track);
    assert_eq!(song.clips_on(track).count(), parts + count);
    assert_eq!(spans.iter().filter(|s| s.file == hash(3)).count(), count);
    assert!(told[0].is_empty(), "{told:?}");
}

fn delete_other(e: &mut Editor, track: TrackId, region: ClipId) {
    let clips = e.project().clips_on(track).map(|clip| clip.id);
    let others: Vec<_> = clips.filter(|clip| *clip != region).collect();
    e.delete_clips(&others).unwrap();
}

#[test]
fn a_repeated_trim_elsewhere_does_not_give_a_take_a_second_region() {
    trim_elsewhere(false);
}

#[test]
fn a_repeated_trim_elsewhere_does_not_bring_back_a_deleted_take() {
    trim_elsewhere(true);
}

/// The first trim hides the take, which gets a region of its own. The other one, of a region that
/// Anna has cut, is repeated after that.
fn trim_elsewhere(delete: bool) {
    after_trimming(2, |band, way| {
        let anna = &mut band.editors[0];
        let keys = anna.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let other = anna.add_midi_clip(keys, 0, 8 * BAR, "Other").unwrap();
        let (track, region) = voice(band, way, true);
        sing(&mut band.editors[0], track, 3);
        cut(&mut band.editors[0], other, 2);
        trim(&mut band.editors[1], region, 2);
        trim(&mut band.editors[1], other, 4);
        way.meet(band);
        let anna = &mut band.editors[0];
        assert_eq!(
            outcomes(&anna.settle_crossings().unwrap()),
            [Outcome::Recovered]
        );
        if delete {
            delete_other(anna, track, region);
        }
        band.editors[1].settle_crossings().unwrap();
        check_take(band, way, track, 1, usize::from(!delete));
    });
}

#[test]
fn a_later_cut_does_not_give_a_take_a_second_region() {
    cut_after_take(true);
}

#[test]
fn a_cut_that_did_not_know_the_take_does_not_give_it_a_second_region() {
    cut_after_take(false);
}

fn cut_after_take(received: bool) {
    after_trimming(3, |band, way| {
        let (track, region) = voice(band, way, true);
        sing(&mut band.editors[0], track, 3);
        band.sync(0);
        if received {
            band.sync(2);
        }
        trim(&mut band.editors[1], region, 2);
        let told = settle_among(band, &[0, 1]);
        assert_eq!(outcomes(&told[0]), [Outcome::Recovered]);
        cut(&mut band.editors[2], region, 1);
        check_take(band, way, track, 2, 1);
    });
}

fn phrase(band: &mut Band, way: &Way) -> (TrackId, ClipId) {
    let anna = &mut band.editors[0];
    let track = anna.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let region = anna.add_midi_clip(track, 0, 8 * BAR, "Phrase").unwrap();
    way.part(band);
    (track, region)
}

fn before_carlas_cut(band: &mut Band, way: &Way) -> (TrackId, ClipId) {
    let (track, region) = phrase(band, way);
    play(&mut band.editors[0], track, region, 5);
    band.sync(0);
    band.sync(2);
    trim(&mut band.editors[1], region, 4);
    (track, region)
}

#[test]
fn a_cut_does_not_bring_back_what_the_performer_trimmed_away() {
    after_trimming(3, |band, way| {
        let (track, region) = before_carlas_cut(band, way);
        trim(&mut band.editors[0], region, 4);
        cut(&mut band.editors[2], region, 3);
        settle_among(band, &[1, 2]);
        check_note(band, way, track, &[]);
    });
}

#[test]
fn a_cut_does_not_bring_back_a_recording_deleted_by_anna() {
    deleted_before_cut(0);
}

#[test]
fn a_cut_does_not_bring_back_a_recording_deleted_by_ben() {
    deleted_before_cut(1);
}

/// The note has got a region of its own, which somebody deletes after hearing it there.
fn deleted_before_cut(who: usize) {
    after_trimming(3, |band, way| {
        let (track, region) = before_carlas_cut(band, way);
        settle_among(band, &[0, 1]);
        let e = &mut band.editors[who];
        assert_eq!(bars_of(e, track, 99), [500]);
        delete_other(e, track, region);
        assert!(bars_of(e, track, 99).is_empty());
        cut(&mut band.editors[2], region, 3);
        check_note(band, way, track, &[]);
    });
}

#[test]
fn the_performer_has_undone_the_trim_before_cutting() {
    after_trimming(2, |band, way| {
        let (track, region) = joined(band, way);
        let anna = &mut band.editors[0];
        play(anna, track, region, 5);
        trim(anna, region, 4);
        anna.undo(UndoScope::Edits).unwrap();
        cut(anna, region, 2);
        trim(&mut band.editors[1], region, 4);
        check_note(band, way, track, &[500]);
    });
}

#[test]
fn a_renewed_trim_keeps_the_decision_of_an_undo() {
    renewed_after(false);
}

#[test]
fn a_renewed_trim_keeps_the_decision_of_a_redo() {
    renewed_after(true);
}

/// Ben hears the note before he chooses his old edge again. Then Carla's cut writes over it.
fn renewed_after(redo: bool) {
    after_trimming(3, |band, way| {
        let (track, region, part) = shared_cut(band, way);
        let ben = &mut band.editors[1];
        if redo {
            ben.undo(UndoScope::Edits).unwrap();
        } else {
            ben.trim_left(&[(part, 2 * BAR)]).unwrap();
        }
        band.sync(0);
        band.sync(1);
        let ben = &mut band.editors[1];
        ben.settle_crossings().unwrap();
        assert_eq!(bars_of(ben, track, 99), [500]);
        let again = match redo {
            true => ben.redo(UndoScope::Edits),
            false => ben.undo(UndoScope::Edits),
        };
        // It refuses if Anna's cut is the later one.
        if again.is_err() {
            ben.trim_left(&[(part, 6 * BAR)]).unwrap();
        }
        assert!(bars_of(ben, track, 99).is_empty());
        cut(&mut band.editors[2], region, 2);
        check_note(band, way, track, &[]);
    });
}

#[test]
fn a_trim_renewed_by_0_2_8_counts_as_made_on_purpose() {
    after_trimming(2, |band, way| {
        let (track, ..) = shared_cut(band, way);
        if way.late != 0 {
            check_note(band, way, track, &[500]);
            return;
        }
        way.meet(band);
        let ben = &mut band.editors[1];
        ben.settle_crossings().unwrap();
        let mut sent = ben.take_outgoing();
        let keep = sent.iter_mut().find(|c| c.label == "Keep Edit").unwrap();
        keep.rest.truncate(usize::from(keep.is_looked_after()));
        band.server.extend(sent);
        check_note(band, way, track, &[]);
    });
}

/// Moss never writes such a mark, but a file can have it.
#[test]
fn a_mark_that_names_a_later_step_does_not_count() {
    after_trimming(3, |band, way| {
        let (track, region) = joined(band, way);
        play(&mut band.editors[0], track, region, 5);
        band.sync(0);
        band.sync(1);
        trim(&mut band.editors[1], region, 4);
        // Carla has not received the recording.
        band.editors[2].add_marker(BAR, "Here").unwrap();
        let marker = band.editors[2].take_outgoing();
        let mut sent = band.editors[1].take_outgoing();
        let trim = sent.last_mut().unwrap();
        let by = marker.last().unwrap().id;
        assert!(way.late != 2 || trim.id < by);
        if trim.id < by {
            let key = (region.0, Field::RIGHT);
            trim.note(&MixEdit::Repeats(vec![(by, vec![key])]));
        }
        band.server.extend(sent);
        band.server.extend(marker);
        check_note(band, way, track, &[]);
    });
}

#[test]
fn the_notice_names_who_trimmed_the_recorded_region() {
    after_trimming(3, |band, way| {
        let (song, region) = across_sections(band, way);
        let other = song.clips[3];
        let anna = &mut band.editors[0];
        play(anna, song.track, region, 5);
        cut(anna, region, 2);
        cut(anna, other, 14);
        trim(&mut band.editors[1], region, 4);
        band.editors[2]
            .trim_right(&[(other, 14 * BAR + BEAT)])
            .unwrap();
        way.meet(band);
        for e in &mut band.editors {
            e.settle_crossings().unwrap();
        }
        band.sync(1);
        band.sync(2);
        let told = way.settle(band);
        assert_eq!(outcomes(&told[0]), [Outcome::Recovered]);
        assert!(told[0][0].text.contains("Ben"), "{told:?}");
    });
}

#[test]
fn only_the_edge_trimmed_after_hearing_the_recording_counts() {
    after_trimming(2, |band, way| {
        let (track, region) = joined(band, way);
        let notes = [3, 6].map(|bar| note(bar * BAR, BEAT, 99));
        band.editors[0]
            .record_midi(track, Some(region), 3 * BAR, 7 * BAR, &notes, &[])
            .unwrap();
        band.editors[1].trim_left(&[(region, 4 * BAR)]).unwrap();
        band.sync(0);
        band.sync(1);
        trim(&mut band.editors[1], region, 5);
        cut(&mut band.editors[0], region, 2);
        check_note(band, way, track, &[300]);
    });
}

/// The region that both have joined shows the notes of one of them. What the other one has
/// played goes there, also if she hears it somewhere else, too.
#[test]
fn a_recording_in_a_region_that_two_have_joined_is_heard_there() {
    for has_alias in [false, true] {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            way.part(band);
            band.editors[1].join_clips(&song.clips[..2]).unwrap();
            let anna = &mut band.editors[0];
            let joined = anna.join_clips(&song.clips[..2]).unwrap();
            if has_alias {
                let to = later(anna, joined, 30);
                anna.copy_clips(&[to], true).unwrap();
            }
            let played = [note(5 * BAR, BEAT, 99)];
            anna.record_midi(song.track, Some(joined), 5 * BAR, 6 * BAR, &played, &[])
                .unwrap();
            way.settle(band);
            let bars = bars_of(&band.editors[0], song.track, 99);
            let expected = if has_alias {
                vec![500, 3500]
            } else {
                vec![500]
            };
            assert_eq!(bars, expected);
        });
    }
}

/// Two halves of a region, which can be joined by drawing out the first one.
fn halves(e: &mut Editor, kind: usize) -> (TrackId, ClipId, ClipId) {
    let (track, first) = region(e, kind.min(2));
    match kind {
        3 => e.set_region_stretch(&[first], 150.).unwrap(),
        4 => e.set_bpm(Bpm::new(90.).unwrap()).unwrap(),
        _ => {}
    }
    let second = e.split_clips(&[first], BAR).unwrap()[0];
    (track, first, second)
}

/// Anna joins two halves while Ben moves them. Afterwards there is one region, and nobody has
/// to repeat anything. With notes, and with recordings forwards, backwards, stretched and at
/// another tempo than that of the song.
fn a_join_stays_while(bars: Ticks, moves: impl Fn(&mut Editor, [ClipId; 2])) {
    for kind in 0..5 {
        every_way(2, |band, way| {
            let (track, first, second) = halves(&mut band.editors[0], kind);
            way.part(band);
            band.editors[0].join_clips(&[first, second]).unwrap();
            moves(&mut band.editors[1], [first, second]);
            let told = way.settle(band);
            assert!(told[0].is_empty(), "{kind}: {told:?}");
            let mut clips = band.editors[0].project().clips_on(track);
            let joined = clips.next().unwrap();
            assert_eq!((joined.id, joined.start), (first, bars * BAR), "{kind}");
            assert!(clips.next().is_none(), "{kind}");
        });
    }
}

#[test]
fn a_join_stays_if_both_halves_have_gone_the_same_way() {
    a_join_stays_while(4, |e, halves| {
        let to = halves.map(|half| later(e, half, 4));
        e.move_clips(&to).unwrap();
    });
}

#[test]
fn a_join_stays_if_one_half_was_moved_after_the_other() {
    a_join_stays_while(4, |e, halves| {
        for half in halves.into_iter().rev() {
            let to = later(e, half, 4);
            e.move_clips(&[to]).unwrap();
        }
    });
}

#[test]
fn a_join_stays_if_its_halves_are_where_they_were() {
    a_join_stays_while(0, |e, halves| {
        let to = later(e, halves[0], 4);
        e.move_clips(&[to]).unwrap();
        e.undo(UndoScope::Edits).unwrap();
    });
    a_join_stays_while(0, |e, halves| {
        for bars in [4, -4] {
            let to = later(e, halves[0], bars);
            e.move_clips(&[to]).unwrap();
        }
    });
}

/// Both have joined the halves, so there is only one region that Ben can move.
#[test]
fn a_join_that_two_have_made_stays_if_one_moves_the_region() {
    for rearranges in [false, true] {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            let verse = song.clips[1];
            let half = band.editors[0].split_clips(&[verse], 6 * BAR).unwrap()[0];
            way.part(band);
            for e in &mut band.editors {
                e.join_clips(&[verse, half]).unwrap();
            }
            let ben = &mut band.editors[1];
            let to = later(ben, verse, 20);
            ben.move_clips(&[to]).unwrap();
            let s = &song.sections;
            let mut order = s.clone();
            if rearranges {
                let anna = &mut band.editors[0];
                anna.move_song_sections(&s[1..2], Some(s[0])).unwrap();
                order.swap(0, 1);
            }
            let told = way.settle(band);
            let is_taken_back = |told: &EditConflict| told.outcome == Outcome::TakenBack;
            assert!(!told.iter().flatten().any(is_taken_back), "{told:?}");
            let project = band.editors[0].project();
            let now = project.song_sections().iter().map(|section| section.id);
            assert_eq!(now.collect::<Vec<_>>(), order);
            assert!(project.clip(half).is_none());
        });
    }
}

/// Anna's join was taken back, and Ben has gone on with the song after that. Then Carla
/// comes back, who had deleted one of the regions before all this.
#[test]
fn what_was_done_after_a_taking_back_stays_if_that_is_made_again() {
    for has_got_it in [false, true] {
        let mut band = Band::new(3);
        let song = song(&mut band.editors[0]);
        let way = Way {
            order: vec![2, 0, 1],
            late: 0,
        };
        way.part(&mut band);
        band.editors[2].delete_clips(&song.clips[..1]).unwrap();
        band.editors[1].set_clock_correction(60_000);
        band.editors[1].join_clips(&song.clips[1..3]).unwrap();
        band.sync(1);
        band.editors[0].join_clips(&song.clips[..2]).unwrap();
        let mut told = Vec::new();
        for who in [0, 1, 0, 1, 0, 1] {
            band.sync(who);
            told.extend(band.editors[who].settle_crossings().unwrap());
        }
        assert_eq!(outcomes(&told), [Outcome::TakenBack]);
        let mut order = song.sections.clone();
        band.editors[1]
            .move_song_sections(&order[..1], None)
            .unwrap();
        order.rotate_left(1);
        band.sync(1);
        if has_got_it {
            band.sync(0);
            assert_eq!(band.editors[0].settle_crossings().unwrap(), []);
        }
        let told = way.settle(&mut band);
        assert!(told[1].is_empty(), "{told:?}");
        let project = band.editors[0].project();
        let now = project.song_sections().iter().map(|section| section.id);
        assert_eq!(now.collect::<Vec<_>>(), order, "{has_got_it}");
        assert!(project.clip(song.clips[0]).is_none());
    }
}

pub(super) fn on_disk(band: &mut Band, who: usize, scratch: &Scratch) {
    let clock = Clock::fixed(1_000_000);
    let session = (100 + who as u64) << 40;
    band.editors[who] =
        Editor::create_with(&scratch.project(), person(who), session, clock).unwrap();
}

fn reopen(band: &mut Band, who: usize, scratch: &Scratch) {
    band.editors[who] = editor(who);
    let clock = Clock::fixed(1_000_000);
    let (opened, repair) =
        Editor::open_with(&scratch.project(), person(who), 1000 << 40, clock).unwrap();
    assert_eq!(repair, None);
    band.editors[who] = opened;
}

/// Opens the song, and nothing may happen.
fn opens_in_silence(e: &mut Editor) {
    let (before, steps) = (e.project().clone(), e.history_len());
    let told = e.settle_crossings().unwrap();
    let new = e.history.steps[steps..].iter();
    let new: Vec<_> = new.map(|step| &step.change.label).collect();
    assert!(new.is_empty(), "opening the song has done {new:?}");
    assert_eq!((told, e.project()), (vec![], &before));
}

/// A settled song stays as it is, alone and connected. Also the same song as 0.2.8 has settled
/// and saved it, in `fixtures/0.2.8`: other rules must not change it. So do not make those
/// files again.
fn stays_when_it_is_opened(band: &mut Band, way: &Way, who: usize, scratch: &Scratch, name: &str) {
    way.settle(band);
    let before = band.editors[who].project().clone();
    let sent = band.server.len();
    reopen(band, who, scratch);
    opens_in_silence(&mut band.editors[who]);
    assert_eq!(band.editors[who].project(), &before);
    let told = way.settle(band);
    assert_eq!(band.server.len(), sent);
    assert!(told.iter().all(Vec::is_empty), "{told:?}");
    assert_eq!(band.editors[who].project(), &before);

    let scratch = Scratch::new(&format!("0.2.8-{name}"));
    write_old_log(&format!("0.2.8/{name}.log"), &scratch.project());
    opens_in_silence(&mut Editor::open(&scratch.project(), person(who)).unwrap().0);
}

/// What an older version of Moss has saved, from `fixtures`.
fn write_old_log(name: &str, song: &Path) {
    let old = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tests/fixtures");
    std::fs::create_dir_all(song).unwrap();
    std::fs::copy(Path::new(old).join(name), song.join("changes.log")).unwrap();
}

fn after_later_edits(name: &str, act: impl Fn(&mut Band, &Way)) {
    for order in [[0, 1], [1, 0]] {
        let scratch = Scratch::new(name);
        let mut band = Band::new(2);
        on_disk(&mut band, 0, &scratch);
        let way = Way {
            order: order.to_vec(),
            late: 0,
        };
        act(&mut band, &way);
        way.settle(&mut band);
        for e in &mut band.editors {
            e.add_marker(BAR, "Later").unwrap();
        }
        stays_when_it_is_opened(&mut band, &way, 0, &scratch, name);
    }
}

#[test]
fn a_join_stays_when_the_song_is_opened() {
    after_later_edits("settled-join", |band, way| {
        let (_, first, second) = halves(&mut band.editors[0], 0);
        way.part(band);
        band.editors[0].join_clips(&[first, second]).unwrap();
        let to = later(&band.editors[1], first, 20);
        band.editors[1].move_clips(&[to]).unwrap();
    });
}

#[test]
fn a_region_made_for_a_recording_stays_when_the_song_is_opened() {
    after_later_edits("settled-recording", |band, way| {
        let (_, _, made) = hidden_recording(band, way);
        let to = later(&band.editors[1], made, 20);
        band.editors[1].copy_clips(&[to], true).unwrap();
    });
}

/// Ben deletes a region and brings it back at once, while Anna works on it. Later he deletes it
/// again, and now he knows what she has done. If her Moss compared again what they did at the same
/// moment when she opens the song, it would find the region gone, and blame the first time for it.
fn stays_deleted(name: &str, work: impl Fn(&mut Editor, [ClipId; 2])) {
    for order in [[0, 1], [1, 0]] {
        let scratch = Scratch::new(name);
        let mut band = Band::new(2);
        on_disk(&mut band, 0, &scratch);
        let way = Way {
            order: order.to_vec(),
            late: 0,
        };
        let (_, first, second) = halves(&mut band.editors[0], 0);
        way.part(&mut band);
        work(&mut band.editors[0], [first, second]);
        band.editors[1].delete_clips(&[first]).unwrap();
        band.editors[1].undo(UndoScope::Edits).unwrap();
        way.settle(&mut band);
        band.editors[1].delete_clips(&[first]).unwrap();
        way.settle(&mut band);
        let sent = band.server.len();
        reopen(&mut band, 0, &scratch);
        opens_in_silence(&mut band.editors[0]);
        way.settle(&mut band);
        assert_eq!(band.server.len(), sent);
    }
}

#[test]
fn a_join_is_not_taken_back_because_the_song_is_opened() {
    stays_deleted("opened-join", |anna, halves| {
        anna.join_clips(&halves).unwrap();
    });
}

#[test]
fn nothing_is_told_because_the_song_is_opened() {
    stays_deleted("opened-gain", |anna, [region, _]| {
        anna.set_clip_gain(&[region], -3.0).unwrap();
    });
}

/// Carla's Moss takes back a move of a section. She had got Anna's recording before that, but
/// not when she moved the section. Anna knows where it is already.
#[test]
fn a_taking_back_does_not_repeat_where_a_recording_is_now() {
    let mut band = Band::new(3);
    let song = song(&mut band.editors[0]);
    let audio = band.editors[0].audio_track();
    let way = Way {
        order: vec![0, 1, 2],
        late: 0,
    };
    way.part(&mut band);
    let s = &song.sections;
    band.editors[2].move_song_sections(&s[2..3], None).unwrap();
    band.editors[1]
        .move_song_sections(&s[1..2], Some(s[0]))
        .unwrap();
    let new = two_bars(1);
    let anna = &mut band.editors[0];
    anna.add_recording(audio, new, BAR, 0, "Take").unwrap();
    band.sync(1);
    band.sync(0);
    let told = band.editors[0].settle_crossings().unwrap();
    assert_eq!(outcomes(&told), [Outcome::Moved]);
    band.sync(2);
    let told = band.editors[2].settle_crossings().unwrap();
    assert_eq!(outcomes(&told), [Outcome::TakenBack]);
    let told = way.settle(&mut band);
    assert!(told.iter().all(Vec::is_empty), "{told:?}");
}

/// Anna learns at once that her gain change on the second half is lost.
#[test]
fn who_moves_what_another_joins_is_told_at_once() {
    let mut band = Band::new(2);
    let (_, first, second) = halves(&mut band.editors[0], 0);
    let way = Way {
        order: vec![0, 1],
        late: 0,
    };
    way.part(&mut band);
    band.editors[1].join_clips(&[first, second]).unwrap();
    let anna = &mut band.editors[0];
    let to = later(anna, first, 20);
    anna.move_clips(&[to]).unwrap();
    anna.set_clip_gain(&[second], -6.).unwrap();
    let mut told = [Vec::new(), Vec::new()];
    for who in [0, 1, 0, 1] {
        band.sync(who);
        told[who].extend(band.editors[who].settle_crossings().unwrap());
    }
    assert_eq!(outcomes(&told[0]), [Outcome::Lost], "{told:?}");
    assert!(told[1].is_empty(), "{told:?}");
    assert!(band.editors[0].awaited().is_empty());
    band.sync_all();
}

/// Carla plays into Anna's join before she gets Ben's. Neither has heard her yet.
fn two_joins(band: &mut Band, way: &Way) -> (Song, TrackId, ClipId) {
    let song = song(&mut band.editors[0]);
    let other = band.editors[0]
        .add_track(TrackKind::Instrument, "Other", None)
        .unwrap();
    way.part(band);
    let joined = band.editors[0].join_clips(&song.clips[..2]).unwrap();
    band.editors[1].join_clips(&song.clips[..2]).unwrap();
    band.sync(0);
    band.sync(2);
    assert_eq!(band.editors[2].settle_crossings().unwrap(), []);
    (song, other, joined)
}

fn play(e: &mut Editor, track: TrackId, region: ClipId, bar: Ticks) {
    e.record_midi(
        track,
        Some(region),
        bar * BAR,
        (bar + 1) * BAR,
        &[note(bar * BAR, BEAT, 99)],
        &[],
    )
    .unwrap();
}

#[test]
fn a_take_stays_in_the_join_after_its_alias_is_shortened_or_deleted() {
    for who in 0..2 {
        for elsewhere in [false, true] {
            for delete in [false, true] {
                let mut band = Band::new(3);
                let way = Way {
                    order: vec![0, 1, 2],
                    late: 1,
                };
                let (song, other, joined) = two_joins(&mut band, &way);
                let carla = &mut band.editors[2];
                let mut to = later(carla, joined, 30);
                if elsewhere {
                    to.track = other;
                }
                let alias = carla.copy_clips(&[to], true).unwrap()[0];
                play(carla, song.track, joined, 5);
                band.sync(1);
                band.sync(2);
                let carla = &mut band.editors[2];
                carla.settle_crossings().unwrap();
                if delete {
                    carla.delete_clips(&[alias]).unwrap();
                } else {
                    carla.trim_right(&[(alias, 32 * BAR)]).unwrap();
                }
                assert_eq!(bars_of(carla, song.track, 99), [500]);
                band.editors[who].trim_right(&[(joined, 4 * BAR)]).unwrap();
                way.settle(&mut band);
                let bars = bars_of(&band.editors[2], song.track, 99);
                assert!(bars.contains(&500), "take on Keys at {bars:?}");
            }
        }
    }
}

/// Anna plays into Carla's join. Ben sends the same join, with another source.
/// The two sources can now be heard in different places.
#[test]
fn a_recording_follows_its_region_even_when_another_source_plays_it_too() {
    for how in 0..5 {
        let mut band = Band::new(3);
        let song = song(&mut band.editors[0]);
        let other = band.editors[0]
            .add_track(TrackKind::Instrument, "Other", None)
            .unwrap();
        let way = Way {
            order: vec![0, 1, 2],
            late: 1,
        };
        way.part(&mut band);
        let joined = band.editors[2].join_clips(&song.clips[..2]).unwrap();
        band.sync(2);
        band.sync(0);
        play(&mut band.editors[0], song.track, joined, 2);
        band.editors[1].join_clips(&song.clips[..2]).unwrap();
        band.sync(1);
        let cut = [(joined, BAR + BAR / 2)];
        let who = if how >= 3 { 1 } else { 2 };
        band.editors[who].trim_right(&cut).unwrap();
        let anna = &mut band.editors[0];
        let mut to = later(anna, joined, 4);
        match how {
            0 => anna.move_clips(&[to]).unwrap(),
            1 => {
                to.track = other;
                to.start = BAR;
                anna.move_clips(&[to]).unwrap();
            }
            2 => {
                band.editors[2].copy_clips(&[to], true).unwrap();
            }
            3 => anna
                .move_song_sections(&song.sections[1..2], Some(song.sections[0]))
                .unwrap(),
            _ => anna.move_song_sections(&song.sections[..1], None).unwrap(),
        }

        way.settle(&mut band);
        let track = if how == 1 { other } else { song.track };
        let bars = bars_of(&band.editors[0], track, 99);
        let at = [600, 200, 200, 600, 1400][how];
        assert!(
            bars.contains(&at),
            "move {how}: expected {at}, heard {bars:?}"
        );
    }
}

#[test]
fn a_late_join_leaves_the_last_move_in_place() {
    for sections in [true, false] {
        every_way(3, |band, way| {
            if way.late != 2 {
                return;
            }
            let song = song(&mut band.editors[0]);
            let s = &song.sections;
            way.part(band);
            band.editors[2].join_clips(&song.clips[..2]).unwrap();
            let ben = &mut band.editors[1];
            ben.move_song_sections(&s[1..2], None).unwrap();
            ben.undo(UndoScope::Edits).unwrap();
            let joined = ben.join_clips(&song.clips[..2]).unwrap();
            for who in [1, 0] {
                let e = &mut band.editors[who];
                if sections {
                    let (from, to) = if who == 1 { (2, 0) } else { (3, 2) };
                    e.move_song_sections(&s[from..=from], Some(s[to])).unwrap();
                } else {
                    let to = later(e, joined, 20);
                    e.move_clips(&[to]).unwrap();
                }
                for i in [who, 1 - who] {
                    band.sync(i);
                    assert_eq!(band.editors[i].settle_crossings().unwrap(), []);
                }
            }
            way.settle(band);
            let p = band.editors[0].project();
            let at = p.clip(joined).unwrap().start;
            if sections {
                let intro = p
                    .song_sections()
                    .iter()
                    .find(|part| part.id == s[0])
                    .unwrap();
                assert_eq!(at / BAR, intro.start / BAR + 1, "joined region in Intro");
            } else {
                assert_eq!(at / BAR, 41);
            }
        });
    }
}

#[test]
fn moving_a_join_back_with_its_section_leaves_the_two_parts_in_place() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        band.editors[0].delete_clips(&song.clips[1..2]).unwrap();
        way.part(band);
        let s = &song.sections;
        band.editors[1].join_clips(&song.clips[2..]).unwrap();
        let anna = &mut band.editors[0];
        anna.move_song_sections(&s[2..3], Some(s[1])).unwrap();
        anna.undo(UndoScope::Edits).unwrap();
        let joined = anna.join_clips(&song.clips[2..]).unwrap();
        let to = later(anna, joined, -4);
        anna.move_clips(&[to]).unwrap();
        anna.move_song_sections(&s[2..3], Some(s[1])).unwrap();
        let before = bars_of(anna, song.track, 62);
        way.settle(band);
        assert_eq!(bars_of(&band.editors[0], song.track, 62), before);
    });
}

#[test]
fn a_join_stays_when_the_person_who_moved_a_section_opens_the_song() {
    let scratch = Scratch::new("moved-section");
    let mut band = Band::new(3);
    on_disk(&mut band, 2, &scratch);
    let song = song(&mut band.editors[0]);
    let s = &song.sections;
    let way = Way {
        order: vec![0, 1, 2],
        late: 0,
    };
    way.part(&mut band);
    band.editors[0].set_clock_correction(20);
    band.editors[1].set_clock_correction(20);
    band.editors[2]
        .move_song_sections(&s[3..], Some(s[1]))
        .unwrap();
    band.editors[1].join_clips(&song.clips[1..3]).unwrap();
    band.sync(2);
    band.editors[2].settle_crossings().unwrap();
    band.editors[0]
        .move_song_sections(&s[3..], Some(s[0]))
        .unwrap();
    band.editors[0].join_clips(&song.clips[1..3]).unwrap();
    band.editors[1].move_song_sections(&s[..1], None).unwrap();
    stays_when_it_is_opened(&mut band, &way, 2, &scratch, "moved-section");
}

#[test]
fn removing_intro_does_not_move_a_join_again_on_opening() {
    let scratch = Scratch::new("removed-intro");
    let mut band = Band::new(3);
    on_disk(&mut band, 0, &scratch);
    let song = song(&mut band.editors[0]);
    let way = Way {
        order: vec![0, 2, 1],
        late: 1,
    };
    way.part(&mut band);
    band.editors[2].join_clips(&song.clips[1..3]).unwrap();
    band.editors[1]
        .remove_song_sections(&song.sections[..1])
        .unwrap();
    band.sync(2);
    band.editors[0]
        .remove_song_sections(&song.sections[..1])
        .unwrap();
    band.editors[1].join_clips(&song.clips[1..3]).unwrap();
    stays_when_it_is_opened(&mut band, &way, 0, &scratch, "removed-intro");
}

/// Ben has joined two regions, and Anna one of them with another one, which the server got
/// first. She expects his join to go, so what she has done to the notes is not made again in it.
/// But he has worked on the joined region, and it stays. Anna has started Moss again meanwhile.
#[test]
fn what_i_expect_to_go_can_still_stay_after_a_restart() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Restart {
        Never,
        BeforeHisDecision,
        BeforeLookingAtIt,
    }
    use Restart::*;
    let run = |restart| {
        let scratch = Scratch::new("expected-to-go");
        let mut band = Band::new(2);
        on_disk(&mut band, 0, &scratch);
        let anna = &mut band.editors[0];
        let keys = anna.add_track(TrackKind::Instrument, "Keys", None);
        let keys = keys.unwrap();
        let clips = [0, BAR, 2 * BAR].map(|start| anna.chords(keys, start, BAR));
        let source = anna.project().clip(clips[2]).unwrap().source;
        let way = Way {
            order: vec![0, 1],
            late: 0,
        };
        way.part(&mut band);
        let anna = &mut band.editors[0];
        anna.join_clips(&clips[..2]).unwrap();
        let bend = NewControl::new(BEAT, ControlKind::PitchBend, 0.5);
        anna.add_controls(source, &[bend]).unwrap();
        let first = anna.project().notes(source)[0].id;
        anna.delete_notes(source, &[first]).unwrap();
        anna.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap();
        let ben = &mut band.editors[1];
        let joined = ben.join_clips(&clips[1..]).unwrap();
        ben.rename_clips(&[joined], "Mine").unwrap();
        for who in [0, 1, 0] {
            band.sync(who);
        }
        assert_eq!(band.editors[0].settle_crossings().unwrap(), []);
        band.editors[0].rename_track(keys, "Piano").unwrap();
        band.sync(0);
        if restart == BeforeHisDecision {
            reopen(&mut band, 0, &scratch);
            assert_eq!(band.editors[0].settle_crossings().unwrap(), []);
        }
        let is_awaited = band.editors[0].awaited().contains(&person(1).id);
        band.sync(1);
        let told = band.editors[1].settle_crossings().unwrap();
        assert_eq!(outcomes(&told), [Outcome::Both]);
        band.sync(1);
        band.sync(0);
        if restart == BeforeLookingAtIt {
            reopen(&mut band, 0, &scratch);
        }
        way.settle(&mut band);
        let anna = &band.editors[0];
        assert!(anna.awaited().is_empty());
        let source = anna.project().clip(joined).unwrap().source;
        let (notes, controls) = (
            anna.project().notes(source),
            anna.project().controls(source),
        );
        let notes: Vec<_> = notes.iter().map(|n| (n.start, n.key)).collect();
        let controls = controls.iter().map(|c| (c.tick, c.kind, c.amount));
        (notes, controls.collect::<Vec<_>>(), is_awaited)
    };
    let (notes, controls, is_awaited) = run(Never);
    assert!(is_awaited);
    assert_eq!(notes.iter().filter(|(_, key)| *key == 99).count(), 1);
    assert_eq!(controls[0], (BAR + BEAT, ControlKind::PitchBend, 0.5));
    for restart in [BeforeHisDecision, BeforeLookingAtIt] {
        let (again, again_controls, is_awaited) = run(restart);
        assert_eq!((again, again_controls), (notes.clone(), controls.clone()));
        assert!(is_awaited || restart == BeforeLookingAtIt);
    }
}

/// The same story, but Anna closes the song three times, and `closed` gets its folder then:
/// before Ben's join, when she expects it to go, and when it has stayed. There is another conflict
/// meanwhile, so that 0.2.13, too, writes down how far she has heard. Returns the bends that she
/// hears in Ben's region at the end.
fn joined_and_closed(name: &str, closed: impl Fn(usize, &Path)) -> Vec<(Ticks, f32)> {
    let scratch = Scratch::new(name);
    let mut band = Band::new(2);
    on_disk(&mut band, 0, &scratch);
    let close = |band: &mut Band, time| {
        band.editors[0] = editor(0);
        closed(time, &scratch.project());
        let (session, clock) = ((1000 + time as u64) << 40, Clock::fixed(1_000_000));
        let opened = Editor::open_with(&scratch.project(), person(0), session, clock);
        band.editors[0] = opened.unwrap().0;
        band.server.extend(band.editors[0].unsent().cloned());
    };
    let anna = &mut band.editors[0];
    let keys = anna.add_track(TrackKind::Instrument, "Keys", None);
    let keys = keys.unwrap();
    let clips = [0, 1, 2, 4, 5].map(|bar| anna.chords(keys, bar * BAR, BAR));
    let source = anna.project().clip(clips[2]).unwrap().source;
    let way = Way {
        order: vec![0, 1],
        late: 0,
    };
    way.part(&mut band);
    close(&mut band, 0);

    let anna = &mut band.editors[0];
    assert_eq!(anna.settle_crossings().unwrap(), []);
    anna.join_clips(&clips[..2]).unwrap();
    let bend = NewControl::new(BEAT, ControlKind::PitchBend, 0.5);
    anna.add_controls(source, &[bend]).unwrap();
    anna.set_clip_gain(&clips[3..4], -3.0).unwrap();
    let ben = &mut band.editors[1];
    let joined = ben.join_clips(&clips[1..3]).unwrap();
    ben.rename_clips(&[joined], "Mine").unwrap();
    ben.join_clips(&clips[3..]).unwrap();
    for who in [0, 1, 0] {
        band.sync(who);
    }
    assert_eq!(band.editors[0].settle_crossings().unwrap().len(), 1);
    band.sync(0);
    close(&mut band, 1);

    assert_eq!(band.editors[0].settle_crossings().unwrap(), []);
    band.sync(1);
    let told = band.editors[1].settle_crossings().unwrap();
    assert_eq!(outcomes(&told), [Outcome::Both]);
    band.sync(1);
    band.sync(0);
    let told = band.editors[0].settle_crossings().unwrap();
    assert_eq!(outcomes(&told), [Outcome::Both]);
    band.editors[0].rename_track(keys, "Piano").unwrap();
    close(&mut band, 2);

    way.settle(&mut band);
    let project = band.editors[0].project();
    let controls = project.controls(project.clip(joined).unwrap().source);
    let bends = controls.iter().map(|c| (c.tick, c.amount));
    bends.filter(|(_, amount)| *amount != 0.0).collect()
}

/// What Anna hears in the story above, however often she closes the song.
const BENT_ONCE: [(Ticks, f32); 1] = [(BAR + BEAT, 0.5)];

/// 0.2.13 writes down how far Anna has heard, but not what she expects to go. It has saved the
/// logs in `fixtures/0.2.13`, so do not make them again. It was alone with the first song. The
/// others were made here, and closed and opened there for a while: when Ben's join came, or when
/// he decided.
#[test]
fn what_0_2_13_has_not_written_down_is_worked_out() {
    assert_eq!(joined_and_closed("closed-often", |_, _| {}), BENT_ONCE);
    let logs = [("alone", 1), ("visited-early", 1), ("visited-late", 2)];
    let heard = logs.map(|(name, when)| {
        let heard = joined_and_closed(name, |time, song| {
            if time == when {
                write_old_log(&format!("0.2.13/{name}.log"), song);
            }
        });
        (name, heard)
    });
    assert_eq!(heard, logs.map(|(name, _)| (name, BENT_ONCE.to_vec())));
}

/// That takes a moment in a long song. In the first one, nobody but Anna has done anything that
/// can go, so there is nothing to write down.
#[test]
fn what_an_older_version_has_not_written_down_is_worked_out_once() {
    for (name, count) in [("0.2.8/settled-join", 0), ("0.2.13/alone", 1)] {
        let scratch = Scratch::new("worked-out-once");
        write_old_log(&format!("{name}.log"), &scratch.project());
        let logs = [(); 3].map(|()| {
            let mut e = Editor::open(&scratch.project(), person(0)).unwrap().0;
            e.settle_crossings().unwrap();
            std::fs::read(scratch.project().join("changes.log")).unwrap()
        });
        let is_going = |logged: &Logged| matches!(logged, Logged::Going(..));
        let written = read_log(&logs[0]).unwrap().records;
        assert_eq!(
            written.into_iter().filter(is_going).count(),
            count,
            "{name}"
        );
        assert!(logs[1] == logs[0] && logs[2] == logs[0], "{name}");
    }
}

/// Carla's join came first, so Anna expects Ben's to go, and her note is not made again in it. The
/// disk is full, so it gets neither this nor how far she has looked. With only the second, her Moss
/// would not know after the next start that it still has to look at Ben's join. It stays, because he
/// has worked on it. Or something else comes before she closes the song.
#[test]
fn a_list_that_the_disk_refuses_is_worked_out_again() {
    for goes_on in [false, true] {
        let scratch = Scratch::new("refused-list");
        let mut band = Band::new(3);
        on_disk(&mut band, 0, &scratch);
        let anna = &mut band.editors[0];
        let keys = anna.add_track(TrackKind::Instrument, "Keys", None);
        let keys = keys.unwrap();
        let clips = [0, 1, 2].map(|bar| anna.chords(keys, bar * BAR, BAR));
        let source = anna.project().clip(clips[2]).unwrap().source;
        let way = Way {
            order: vec![2, 1, 0],
            late: 0,
        };
        way.part(&mut band);
        let anna = &mut band.editors[0];
        anna.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap();
        let ben = &mut band.editors[1];
        let joined = ben.join_clips(&clips[1..]).unwrap();
        ben.rename_clips(&[joined], "Mine").unwrap();
        band.editors[2].join_clips(&clips[..2]).unwrap();
        for who in [2, 1, 0, 0] {
            band.sync(who);
        }
        REFUSED.set(Some(7));
        let told = band.editors[0].settle_crossings();
        REFUSED.set(None);
        assert_eq!(told.unwrap(), []);
        assert_eq!(band.editors[0].awaited(), [person(1).id].into());
        if goes_on {
            band.editors[2].rename_track(keys, "Piano").unwrap();
            band.sync(2);
            band.sync(0);
            assert_eq!(band.editors[0].settle_crossings().unwrap(), []);
        }
        let told = band.editors[1].settle_crossings().unwrap();
        assert_eq!(outcomes(&told), [Outcome::Both]);
        band.sync(1);
        reopen(&mut band, 0, &scratch);
        way.settle(&mut band);
        assert_eq!(bars_of(&band.editors[0], keys, 99), [225], "{goes_on}");
    }
}

/// Two people who work together look at each edit when it comes. So Anna's log says only what the
/// next start has to know, or it would grow by a third.
#[test]
fn a_look_writes_little() {
    let scratch = Scratch::new("written-little");
    let mut band = Band::new(2);
    on_disk(&mut band, 0, &scratch);
    let (keys, region, _) = halves(&mut band.editors[0], 0);
    let way = Way {
        order: vec![0, 1],
        late: 0,
    };
    way.part(&mut band);
    let mut written_after = |who: usize, act: &dyn Fn(&mut Editor)| {
        let path = scratch.project().join("changes.log");
        let mut start = std::fs::read(&path).unwrap().len();
        act(&mut band.editors[who]);
        band.sync(who);
        band.sync(0);
        assert_eq!(band.editors[0].settle_crossings().unwrap(), []);
        let log = std::fs::read(&path).unwrap();
        let kinds = ends_of_records(&log, start).into_iter().map(|end| {
            let kind = log[start + 8];
            start = end;
            kind
        });
        kinds.collect::<Vec<_>>()
    };
    let split = |e: &mut Editor| drop(e.split_clips(&[region], BEAT).unwrap());
    // First the edit itself and its number, and in front of them that they belong together.
    assert_eq!(written_after(1, &split), [8, 0, 1, 7, 3]);
    // Nobody's Moss takes this back.
    let fader = |e: &mut Editor| e.set_volume(keys, -3.0).unwrap();
    assert_eq!(written_after(1, &fader), [8, 0, 1, 3]);
    // The server has got something of hers, and nothing has come from anybody else.
    let rename = |e: &mut Editor| e.rename_track(keys, "Piano").unwrap();
    assert_eq!(written_after(0, &rename), [0, 1]);
}

/// A later version may write more behind the list, or other records. They mean something that this
/// one does not know, so they say nothing here.
#[test]
fn a_newer_record_of_what_is_expected_to_go_is_skipped() {
    let main = ChangeId::MAIN.to_bytes();
    let records = [
        (7, vec![]),
        (7, main[..15].to_vec()),
        (7, [&main[..], &[1]].concat()),
        (7, [main, main].concat()),
        (7, [&[main; 3].concat()[..], &[1]].concat()),
        (9, main.to_vec()),
    ];
    for (kind, contents) in records {
        let heard = joined_and_closed("newer-record", |_, song| {
            let mut e = Editor::open(song, person(0)).unwrap().0;
            let folder = e.folder_mut().unwrap();
            folder.append_raw(kind, &contents);
        });
        assert_eq!(heard, BENT_ONCE, "{kind} {contents:?}");
    }
}

/// Anna has joined two regions again that she had cut. Ben has deleted the first half of each
/// meanwhile, so her Moss takes back both joins, or the second halves would be gone, too. It
/// crashes when only some of that is on the disk. Or the disk is full, and she works on before she
/// starts it again.
#[test]
fn a_crash_between_two_take_backs_loses_nothing() {
    let notes_after = |kept: usize, works_on: bool| {
        let scratch = Scratch::new("crash-between-take-backs");
        let mut band = Band::new(3);
        on_disk(&mut band, 0, &scratch);
        let anna = &mut band.editors[0];
        let keys = anna.add_track(TrackKind::Instrument, "Keys", None);
        let keys = keys.unwrap();
        let regions = [0, 2 * BAR].map(|start| anna.chords(keys, start, BAR));
        let halves = regions.map(|region| {
            let start = anna.project().clip(region).unwrap().start;
            anna.split_clips(&[region], start + BAR / 2).unwrap()[0]
        });
        let way = Way {
            order: vec![0, 1],
            late: 0,
        };
        way.part(&mut band);
        band.editors[1].delete_clips(&regions).unwrap();
        for (region, half) in regions.into_iter().zip(halves) {
            band.editors[0].join_clips(&[region, half]).unwrap();
        }
        band.sync(0);
        // Something comes and is looked at, so the log says that the joins are fine so far.
        band.editors[2].rename_track(keys, "Piano").unwrap();
        band.sync(2);
        band.sync(0);
        assert_eq!(band.editors[0].settle_crossings().unwrap(), []);
        band.sync(1);
        band.sync(0);

        let path = scratch.project().join("changes.log");
        let before = std::fs::read(&path).unwrap().len();
        let told = band.editors[0].settle_crossings().unwrap();
        assert_eq!(outcomes(&told), [Outcome::TakenBack]);
        band.editors[0] = editor(0);
        let log = std::fs::read(&path).unwrap();
        let ends = ends_of_records(&log, before);
        let end = [before].into_iter().chain(ends).nth(kept)?;
        std::fs::write(&path, &log[..end]).unwrap();
        reopen(&mut band, 0, &scratch);
        if works_on {
            let anna = &mut band.editors[0];
            anna.looked.has_news = false;
            anna.rename_track(keys, "Lead").unwrap();
            reopen(&mut band, 0, &scratch);
        }
        let unsent = band.editors[0].unsent().cloned();
        band.server.extend(unsent);
        way.settle(&mut band);
        let project = band.editors[1].project();
        Some(halves.map(|half| {
            let half = project.clip(half);
            half.map_or(0, |half| project.notes(half.source).len())
        }))
    };
    for works_on in [false, true] {
        let all = (0..).map_while(|kept| notes_after(kept, works_on));
        let all: Vec<_> = all.collect();
        assert!(all.len() > 3);
        assert_eq!(all, vec![[4, 4]; all.len()], "{works_on}");
    }
}

/// Moss looks at what has come again and again, also in a long song.
#[test]
fn only_what_is_taken_back_takes_a_walk_through_the_history() {
    use crate::conflicts::HISTORY_WALKS;
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    // Without a plug-in, regions with different gains join.
    let keys = anna.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let first = anna.chords(keys, 0, 4 * BAR);
    let second = anna.split_clips(&[first], BAR).unwrap()[0];
    let way = Way {
        order: vec![0, 1],
        late: 0,
    };
    way.part(&mut band);
    HISTORY_WALKS.set(0);
    for gain in [-3.0, -6.0, -9.0] {
        band.editors[1].set_clip_gain(&[first], gain).unwrap();
        way.settle(&mut band);
    }
    assert_eq!(HISTORY_WALKS.get(), 0);
    band.editors[0].join_clips(&[first, second]).unwrap();
    band.editors[1].split_clips(&[first], BEAT).unwrap();
    let told = way.settle(&mut band);
    assert!(told.iter().any(|told| !told.is_empty()));
    assert!(HISTORY_WALKS.get() > 0);
}

/// Carla has joined regions, started Moss again and joined the result with another one, all
/// without a connection. Those are not two people at the same moment, and both joins stay. Anna's
/// Moss knows that when it is started again, also if 0.2.13 has been told of the joins.
#[test]
fn joins_before_and_after_a_restart_do_not_cross() {
    joined_around_a_restart(false);
    joined_around_a_restart(true);
}

fn joined_around_a_restart(is_old: bool) {
    let of_carla = Scratch::new("joined-before-and-after");
    let of_anna = Scratch::new("told-of-both-joins");
    let mut band = Band::new(3);
    on_disk(&mut band, 0, &of_anna);
    on_disk(&mut band, 2, &of_carla);
    let anna = &mut band.editors[0];
    let keys = anna.add_track(TrackKind::Instrument, "Keys", None);
    let keys = keys.unwrap();
    let clips = [0, BAR, 2 * BAR, 3 * BAR].map(|start| anna.chords(keys, start, BAR));
    band.sync_all();
    let joined = band.editors[2].join_clips(&clips[..2]).unwrap();
    band.editors[2] = editor(2);
    let clock = Clock::fixed(1_000_000);
    let opened = Editor::open_with(&of_carla.project(), person(2), 900 << 40, clock);
    let mut carla = opened.unwrap().0;
    let joined = carla.join_clips(&[joined, clips[2]]).unwrap();
    band.server.extend(carla.unsent().cloned());
    carla.take_outgoing();
    band.editors[2] = carla;
    for who in [2, 0, 1] {
        band.sync(who);
        assert_eq!(band.editors[who].settle_crossings().unwrap(), []);
    }
    let anna = &mut band.editors[0];
    let source = anna.project().clip(joined).unwrap().source;
    anna.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap();
    if is_old {
        // As 0.2.13 would have saved it: without what is expected to go.
        let log = of_anna.project().join("changes.log");
        let old = without_records(&std::fs::read(&log).unwrap(), &[7, 8]);
        std::fs::write(log, old).unwrap();
    }
    reopen(&mut band, 0, &of_anna);
    let ben = &mut band.editors[1];
    let joined = ben.join_clips(&[joined, clips[3]]).unwrap();
    band.sync(1);
    band.sync(0);
    let told = band.editors[0].settle_crossings().unwrap();
    let anna = &band.editors[0];
    let source = anna.project().clip(joined).unwrap().source;
    let notes = anna.project().notes(source);
    assert_eq!(notes.iter().filter(|n| n.key == 99).count(), 1);
    assert_eq!(outcomes(&told), []);
}

/// As before, but Anna has written a note in the last of these regions meanwhile. As long as Carla
/// could have two computers, Anna's Moss does not know whether the second join stays. It does when
/// Carla works on, also if Anna has closed the song in between, and Carla too. Or Anna has only
/// closed it once, before the server had got a cut of hers, and could not look at the joins for good.
#[test]
fn a_note_under_joins_around_a_restart_comes_back_when_their_author_works_on() {
    for (closings, starts_again, is_cut) in [
        (0, false, false),
        (2, false, false),
        (2, true, false),
        (1, true, true),
    ] {
        let of_carla = Scratch::new("joined-over-a-note");
        let of_anna = Scratch::new("note-under-joins");
        let mut band = Band::new(3);
        on_disk(&mut band, 0, &of_anna);
        on_disk(&mut band, 2, &of_carla);
        let anna = &mut band.editors[0];
        let keys = anna.add_track(TrackKind::Instrument, "Keys", None);
        let keys = keys.unwrap();
        let clips = [0, 1, 2, 4].map(|bar| anna.chords(keys, bar * BAR, BAR));
        let way = Way {
            order: vec![2, 0, 1],
            late: 0,
        };
        way.part(&mut band);
        let anna = &mut band.editors[0];
        let source = anna.project().clip(clips[2]).unwrap().source;
        anna.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap();
        let joined = band.editors[2].join_clips(&clips[..2]).unwrap();
        band.editors[2] = editor(2);
        let open = |session| {
            let clock = Clock::fixed(1_000_000);
            let opened = Editor::open_with(&of_carla.project(), person(2), session, clock);
            opened.unwrap().0
        };
        let mut carla = open(900 << 40);
        let joined = carla.join_clips(&[joined, clips[2]]).unwrap();
        band.server.extend(carla.unsent().cloned());
        carla.take_outgoing();
        band.editors[2] = carla;
        if is_cut {
            let anna = &mut band.editors[0];
            anna.split_clips(&clips[3..], 4 * BAR + BEAT).unwrap();
            let news = (1..).zip(band.server.iter().cloned());
            anna.receive(news.skip(anna.seen() as usize)).unwrap();
            anna.settle_crossings().unwrap();
            band.server.extend(anna.take_outgoing());
        } else {
            way.settle(&mut band);
        }
        for _ in 0..closings {
            reopen(&mut band, 0, &of_anna);
            way.settle(&mut band);
        }
        let count_notes = |band: &Band| {
            let project = band.editors[0].project();
            let notes = project.notes(project.clip(joined).unwrap().source);
            notes.iter().filter(|n| n.key == 99).count()
        };
        let before = count_notes(&band);
        if starts_again {
            band.editors[2] = editor(2);
            band.editors[2] = open(901 << 40);
        }
        band.editors[2].rename_track(keys, "Piano").unwrap();
        way.settle(&mut band);
        let counts = (before, count_notes(&band));
        assert_eq!(counts, (0, 1), "{closings} {starts_again} {is_cut}");
    }
}

/// Ben has joined the middle region with the first one on his laptop, and with the last one on
/// another computer. One of them has to take its join back, but it has not got the other join yet.
/// Anna closes the song meanwhile. Her Moss must not put her note into the join that goes, or that
/// would stay because of it, and the middle region would be heard twice. Nor when he works on at the
/// computer whose join stays.
#[test]
fn two_computers_of_one_person_cross_while_the_song_is_opened_again() {
    let regions_after = |first: usize, is_closed: bool, works_on: bool| {
        let scratch = Scratch::new("two-computers-opened");
        let mut band = Band::new(3);
        band.editors[2] = Editor::with_session(person(1), 77 << 40, Clock::fixed(1_000_000));
        on_disk(&mut band, 0, &scratch);
        let anna = &mut band.editors[0];
        let keys = anna.add_track(TrackKind::Instrument, "Keys", None);
        let keys = keys.unwrap();
        let clips = [0, BAR, 2 * BAR].map(|start| anna.chords(keys, start, BAR));
        let way = Way {
            order: vec![0, 1, 2],
            late: 0,
        };
        way.part(&mut band);
        for clip in [clips[0], clips[2]] {
            let anna = &mut band.editors[0];
            let source = anna.project().clip(clip).unwrap().source;
            anna.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap();
        }
        band.editors[1].join_clips(&clips[..2]).unwrap();
        band.editors[2].join_clips(&clips[1..]).unwrap();
        for who in [first, 3 - first, 0] {
            band.sync(who);
        }
        band.editors[0].settle_crossings().unwrap();
        if is_closed {
            let unsent = band.editors[0].take_outgoing();
            band.server.extend(unsent);
            reopen(&mut band, 0, &scratch);
            band.editors[0].settle_crossings().unwrap();
        }
        if works_on {
            band.sync(first);
            band.editors[first].settle_crossings().unwrap();
            band.editors[first].rename_track(keys, "Piano").unwrap();
            for who in [first, 0] {
                band.sync(who);
            }
            band.editors[0].settle_crossings().unwrap();
            band.sync(0);
        }
        way.settle(&mut band);
        let clips = band.editors[0].project().clips_on(keys);
        let mut bars: Vec<_> = clips.map(|c| (c.start / BAR, c.end() / BAR)).collect();
        bars.sort_unstable();
        bars
    };
    for (first, expected) in [(1, [(0, 2), (2, 3)]), (2, [(0, 1), (1, 3)])] {
        for (is_closed, works_on) in [(false, false), (false, true), (true, false), (true, true)] {
            let regions = regions_after(first, is_closed, works_on);
            assert_eq!(regions, expected, "{is_closed} {works_on}");
        }
    }
}

/// Ben's join came first, so Carla's should go, but she does not open her copy of the song for a
/// while. Ben joins her region with the next one, and has to take that back, because Anna has joined
/// that one with another. So it says nothing about Carla's join, whether Anna has closed the song or
/// not. If her Moss put her note into it, it would stay, and the second region would be heard twice.
#[test]
fn a_use_that_goes_itself_does_not_keep_a_join() {
    for is_closed in [false, true] {
        let scratch = Scratch::new("use-that-goes");
        let mut band = Band::new(3);
        on_disk(&mut band, 0, &scratch);
        let anna = &mut band.editors[0];
        let keys = anna.add_track(TrackKind::Instrument, "Keys", None);
        let keys = keys.unwrap();
        let clips = [0, 1, 2, 3, 4].map(|bar| anna.chords(keys, bar * BAR, BAR));
        let source = anna.project().clip(clips[2]).unwrap().source;
        let way = Way {
            order: vec![1, 0],
            late: 0,
        };
        way.part(&mut band);
        let anna = &mut band.editors[0];
        anna.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap();
        band.editors[1].join_clips(&clips[..2]).unwrap();
        let joined = band.editors[2].join_clips(&clips[1..3]).unwrap();
        band.sync(1);
        let hers = band.editors[2].take_outgoing();
        band.server.extend(hers);
        settle_among(&mut band, &[1, 0]);
        if is_closed {
            reopen(&mut band, 0, &scratch);
            settle_among(&mut band, &[1, 0]);
        }
        band.editors[0].join_clips(&clips[3..]).unwrap();
        band.editors[1].join_clips(&[joined, clips[3]]).unwrap();
        band.sync(0);
        band.sync(1);
        let mut told = settle_among(&mut band, &[0, 1]);
        for (told, more) in told.iter_mut().zip(settle_among(&mut band, &[2, 1, 0])) {
            told.extend(more);
        }
        let project = band.editors[0].project();
        let clips = project.clips_on(keys);
        let mut bars: Vec<_> = clips.map(|c| (c.start / BAR, c.end() / BAR)).collect();
        bars.sort_unstable();
        assert_eq!(bars, [(0, 2), (2, 3), (3, 5)], "{is_closed}");
        assert_eq!(bars_of(&band.editors[0], keys, 99), [225], "{is_closed}");
        let back = vec![Outcome::TakenBack];
        let told: Vec<_> = told.iter().map(|told| outcomes(told)).collect();
        assert_eq!(told, [vec![], back.clone(), back], "{is_closed}");
    }
}

/// Carla has joined two halves again, started Moss again and trimmed the region, all without a
/// connection. That looks as if a trim of somebody else had crossed the join. Anna has turned down
/// the half that went into it, and is told when Carla works on.
#[test]
fn a_trim_after_a_restart_does_not_keep_its_join_in_doubt() {
    let of_carla = Scratch::new("joined-and-trimmed");
    let of_anna = Scratch::new("turned-down-half");
    let mut band = Band::new(3);
    on_disk(&mut band, 0, &of_anna);
    on_disk(&mut band, 2, &of_carla);
    let (keys, first, second) = halves(&mut band.editors[0], 0);
    let way = Way {
        order: vec![2, 0, 1],
        late: 0,
    };
    way.part(&mut band);
    band.editors[0].set_clip_gain(&[second], -3.0).unwrap();
    band.editors[2].join_clips(&[first, second]).unwrap();
    band.editors[2] = editor(2);
    let clock = Clock::fixed(1_000_000);
    let opened = Editor::open_with(&of_carla.project(), person(2), 900 << 40, clock);
    let mut carla = opened.unwrap().0;
    let end = carla.project().clip(first).unwrap().end();
    carla.trim_right(&[(first, end - BEAT)]).unwrap();
    band.server.extend(carla.unsent().cloned());
    carla.take_outgoing();
    band.editors[2] = carla;
    assert_eq!(way.settle(&mut band)[0], []);
    reopen(&mut band, 0, &of_anna);
    assert_eq!(way.settle(&mut band)[0], []);
    band.editors[2].rename_track(keys, "Piano").unwrap();
    assert_eq!(outcomes(&way.settle(&mut band)[0]), [Outcome::Lost]);
}

/// Ben's join comes before the server has got what Anna has done to one of these regions, so she is
/// told later. She goes on, and closes the song before that. What she has done since is no sign
/// that she knows it.
#[test]
fn what_waits_for_the_server_is_told_at_the_next_start() {
    let scratch = Scratch::new("waits-for-the-server");
    let mut band = Band::new(2);
    on_disk(&mut band, 0, &scratch);
    let anna = &mut band.editors[0];
    let keys = anna.add_track(TrackKind::Instrument, "Keys", None);
    let keys = keys.unwrap();
    let clips = [0, BAR, 4 * BAR].map(|start| anna.chords(keys, start, BAR));
    let way = Way {
        order: vec![0, 1],
        late: 0,
    };
    way.part(&mut band);
    let anna = &mut band.editors[0];
    anna.split_clips(&clips[2..], 4 * BAR + BEAT).unwrap();
    anna.set_clip_gain(&clips[1..2], -3.0).unwrap();
    band.editors[1].join_clips(&clips[..2]).unwrap();
    band.sync(1);
    let anna = &mut band.editors[0];
    let news = (1..).zip(band.server.iter().cloned());
    anna.receive(news.skip(anna.seen() as usize)).unwrap();
    assert_eq!(anna.settle_crossings().unwrap(), []);
    anna.rename_track(keys, "Piano").unwrap();
    // The server gets it during a recording, when nothing is looked at.
    band.sync(0);
    reopen(&mut band, 0, &scratch);
    let told = way.settle(&mut band);
    assert_eq!(outcomes(&told[0]), [Outcome::Lost]);
}

#[test]
fn a_join_after_reopening_keeps_the_notes_of_both_regions() {
    for remove in [true, false] {
        let scratch = Scratch::new("join-after-reopening");
        let mut band = Band::new(2);
        on_disk(&mut band, 1, &scratch);
        let song = song(&mut band.editors[0]);
        let way = Way {
            order: vec![0, 1],
            late: 1,
        };
        way.part(&mut band);
        for e in &mut band.editors {
            if remove {
                e.remove_song_sections(&song.sections[..1]).unwrap();
            } else {
                e.move_song_sections(&song.sections[..1], None).unwrap();
            }
        }
        band.editors[0].join_clips(&song.clips[1..3]).unwrap();
        reopen(&mut band, 1, &scratch);
        band.editors[1].set_clock_correction(60_000);
        band.sync(0);
        band.server.extend(band.editors[1].unsent().cloned());
        band.editors[1].join_clips(&song.clips[1..3]).unwrap();
        way.settle(&mut band);
        assert_eq!(bars_of(&band.editors[0], song.track, 61), [100, 200]);
        assert_eq!(bars_of(&band.editors[0], song.track, 62), [500, 600]);
    }
}

#[test]
fn anna_gets_no_notice_when_bens_section_edit_is_taken_back() {
    for remove in [false, true] {
        every_way(2, |band, way| {
            if way.order[0] != 0 {
                return;
            }
            let song = song(&mut band.editors[0]);
            way.part(band);
            let anna = &mut band.editors[0];
            play(anna, song.track, song.clips[0], 2);
            anna.move_song_sections(&song.sections[1..2], Some(song.sections[0]))
                .unwrap();
            let ben = &mut band.editors[1];
            if remove {
                ben.remove_song_sections(&song.sections[..1]).unwrap();
            } else {
                ben.move_song_sections(&song.sections[..1], None).unwrap();
            }
            let told = way.settle(band);
            assert_eq!(outcomes(&told[0]), []);
        });
    }
}

#[test]
fn a_move_before_closing_does_not_move_a_later_join_twice() {
    let scratch = Scratch::new("move-before-closing");
    let mut band = Band::new(3);
    on_disk(&mut band, 2, &scratch);
    let song = song(&mut band.editors[0]);
    let way = Way {
        order: vec![0, 1, 2],
        late: 2,
    };
    way.part(&mut band);
    let carla = &mut band.editors[2];
    let pair = &song.clips[1..3];
    let to = [later(carla, pair[0], 20), later(carla, pair[1], 20)];
    carla.move_clips(&to).unwrap();
    reopen(&mut band, 2, &scratch);
    let carla = &mut band.editors[2];
    carla.set_clock_correction(60_000);
    band.server.extend(carla.unsent().cloned());
    carla.join_clips(pair).unwrap();
    band.sync(2);
    band.editors[2].settle_crossings().unwrap();
    band.editors[0]
        .move_song_sections(&song.sections[2..3], None)
        .unwrap();
    band.editors[1].join_clips(pair).unwrap();
    way.settle(&mut band);
    assert_eq!(bars_of(&band.editors[0], song.track, 61), [2500, 2600]);
}

/// Ben joins two regions. Anna has moved the Intro, joins the same two and moves more sections.
/// Where Ben's Moss says that the region is, there it has to be.
#[test]
fn a_notice_names_the_bar_in_which_the_region_is() {
    let told = std::cell::Cell::new(0);
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        let s = &song.sections;
        way.part(band);
        band.editors[1].join_clips(&song.clips[1..3]).unwrap();
        let anna = &mut band.editors[0];
        anna.move_song_sections(&s[..1], None).unwrap();
        let joined = anna.join_clips(&song.clips[1..3]).unwrap();
        anna.move_song_sections(&s[1..2], Some(s[0])).unwrap();
        anna.move_song_sections(&s[2..3], None).unwrap();
        let notices = way.settle(band).concat();
        let bar = band.editors[0].project().clip(joined).unwrap().start / BAR + 1;
        for it in notices.iter().filter(|it| it.outcome == Outcome::Moved) {
            let is_right = it.text.contains(&format!("is at bar {bar},"));
            assert!(is_right, "it is at bar {bar}: {}", it.text);
            told.set(told.get() + 1);
        }
    });
    assert!(told.get() > 0);
}

/// Ben's Moss gives the join a place that is right only until the next step comes.
#[test]
fn a_join_ends_in_the_section_of_its_music() {
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let mut band = Band::new(3);
        let song = song(&mut band.editors[0]);
        let s = &song.sections;
        let way = Way {
            order: order.to_vec(),
            late: 0,
        };
        way.part(&mut band);
        let ben = &mut band.editors[1];
        ben.remove_song_sections(&s[..1]).unwrap();
        ben.join_clips(&song.clips[1..3]).unwrap();
        ben.move_song_sections(&s[1..2], Some(s[3])).unwrap();
        band.editors[0].join_clips(&song.clips[1..3]).unwrap();
        play(&mut band.editors[2], song.track, song.clips[1], 5);
        way.settle(&mut band);
        let e = &band.editors[0];
        let verse = e.project().song_sections().iter().find(|it| it.id == s[1]);
        let first = verse.unwrap().start * 100 / BAR + 100;
        for key in [61, 99] {
            let bars = bars_of(e, song.track, key);
            assert!(
                bars.contains(&first),
                "{order:?}: {key} not at {first}: {bars:?}"
            );
        }
    }
}
