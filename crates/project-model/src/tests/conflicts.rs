//! Two or three people do the same, or what cannot be put together, before they have seen
//! each other's work. See docs/en/development/project-model.md, “When two people edit at once”.

mod cut_logs;
mod nothing_is_lost;

use super::project_folder::{Scratch, ends_of_records, without_records};
use super::*;
use crate::demo::SplitMix64;
use crate::{
    Agent, Automated, Bend, Bpm, Chord, ClipTarget, ControlKind, EditConflict, EditError,
    HistoryEntry, KeySignature, Loop, NewControl, NewTake, NewTakes, NoteId, Outcome,
    SongSectionId, Stroke, TimeSignature, UndoScope,
};

/// Runs a test with the changes of the first or of the last person winning, and with the
/// server getting them in every order.
fn every_way(people: usize, test: impl Fn(&mut Band, &Way)) {
    let mut orders = vec![Vec::new()];
    for person in 0..people {
        orders = (orders.iter())
            .flat_map(|order: &Vec<usize>| {
                (0..=order.len()).map(move |at| {
                    let mut order = order.clone();
                    order.insert(at, person);
                    order
                })
            })
            .collect();
    }
    for order in orders {
        for late in 0..people {
            let mut band = Band::new(people);
            test(
                &mut band,
                &Way {
                    order: order.clone(),
                    late,
                },
            );
        }
    }
}

/// How the changes of several people cross.
struct Way {
    /// Who sends and gets first.
    order: Vec<usize>,
    /// Whose clock is ahead, so that their values win.
    late: usize,
}

impl Way {
    /// Everybody has everything, and goes offline.
    fn part(&self, band: &mut Band) {
        band.sync_all();
        for editor in &mut band.editors {
            // A session does that with every tick, so also before it records.
            assert!(editor.settle_crossings().unwrap().is_empty());
        }
        band.editors[self.late].set_clock_correction(60_000);
    }

    fn meet(&self, band: &mut Band) {
        for &who in &self.order {
            band.sync(who);
        }
        band.sync_all();
    }

    /// The same, but as a session does it: what cannot stand is taken back. Returns
    /// what each of them is told.
    fn settle(&self, band: &mut Band) -> Vec<Vec<EditConflict>> {
        let mut told = vec![Vec::new(); band.editors.len()];
        let mut quiet = 0;
        for _ in 0..20 {
            let before = band.server.len();
            for &who in &self.order {
                band.sync(who);
                told[who].extend(band.editors[who].settle_crossings().unwrap());
            }
            quiet = if band.server.len() == before {
                quiet + 1
            } else {
                0
            };
            if quiet == 2 {
                band.sync_all();
                return told;
            }
        }
        panic!("they never come to an end")
    }
}

pub(super) fn regions(editor: &Editor) -> Vec<(Ticks, Ticks)> {
    let mut regions: Vec<_> = editor
        .project()
        .clips()
        .map(|c| (c.start, c.repeats_until))
        .collect();
    regions.sort_unstable();
    regions
}

/// The notes and the parts of files that are played, whatever region they are in.
pub(super) fn heard(editor: &Editor, track: TrackId) -> String {
    let project = editor.project();
    let spans = project.audio_spans(track);
    let spans: Vec<_> = (spans.iter())
        .map(|s| (s.start, s.end, s.file, s.first_frame, s.frames, s.reversed))
        .collect();
    format!("{:?} {spans:?}", project.performance(track).notes)
}

/// A MIDI region, and a recording, forwards or backwards.
fn region(editor: &mut Editor, kind: usize) -> (TrackId, ClipId) {
    if kind == 0 {
        let track = editor.synth_track("Serum");
        return (track, editor.chords(track, 0, 4 * BAR));
    }
    let track = editor.audio_track();
    let clip = editor
        .add_recording(track, two_bars(1), 0, 0, "Take")
        .unwrap();
    if kind == 2 {
        editor.set_region_reverse(&[clip], true).unwrap();
    }
    (track, clip)
}

#[test]
fn the_same_split_by_two_or_three_makes_one_right_half() {
    for (people, kind) in [(2, 0), (2, 1), (2, 2), (3, 0)] {
        every_way(people, |band, way| {
            let (track, clip) = region(&mut band.editors[0], kind);
            way.part(band);
            let before = heard(&band.editors[0], track);
            let halves: Vec<_> = (band.editors.iter_mut())
                .map(|e| e.split_clips(&[clip], BAR).unwrap()[0])
                .collect();
            way.meet(band);
            assert!(halves.iter().all(|half| *half == halves[0]));
            assert_eq!(band.editors[0].project().clips().count(), 2);
            assert_eq!(heard(&band.editors[0], track), before);
        });
    }
}

/// Without this the right halves would lie on top of each other, and the same music would
/// play twice as soon as somebody moves one of them.
#[test]
fn cuts_at_different_places_are_both_there() {
    for kind in 0..3 {
        every_way(2, |band, way| {
            let (track, clip) = region(&mut band.editors[0], kind);
            way.part(band);
            let before = heard(&band.editors[0], track);
            let bar = if kind == 0 { BAR } else { BAR / 2 };
            let [anna, ben] = band.editors.as_mut_slice() else {
                unreachable!()
            };
            anna.split_clips(&[clip], bar).unwrap();
            // Ben cuts twice.
            let half = ben.split_clips(&[clip], 2 * bar).unwrap();
            ben.split_clips(&half, 3 * bar).unwrap();
            let told = way.settle(band);
            let parts = [0, 1, 2, 3].map(|i| (i * bar, (i + 1) * bar));
            assert_eq!(regions(&band.editors[0]), parts);
            assert_eq!(heard(&band.editors[0], track), before);
            assert!(told.iter().all(Vec::is_empty), "{told:?}");

            // As always, the later one's goes first.
            let undo = if way.order[0] == 0 {
                [1, 1, 0]
            } else {
                [0, 1, 1]
            };
            for who in undo {
                band.editors[who].undo(UndoScope::Edits).unwrap();
                band.sync_all();
            }
            assert_eq!(regions(&band.editors[0]), [(0, 4 * bar)]);
            assert_eq!(heard(&band.editors[0], track), before);
        });
    }
}

#[test]
fn a_split_that_both_made_goes_when_both_have_undone_it() {
    every_way(2, |band, way| {
        let (track, clip) = region(&mut band.editors[0], 0);
        way.part(band);
        let before = heard(&band.editors[0], track);
        for e in &mut band.editors {
            e.split_clips(&[clip], BAR).unwrap();
        }
        way.meet(band);
        let split = regions(&band.editors[0]);
        // The earlier of the two has to wait for the other, as with any later work.
        let first = way.order.iter().copied().find(|&who| {
            let undone = band.editors[who].undo(UndoScope::Edits);
            band.sync_all();
            assert_eq!(
                regions(&band.editors[0]),
                split,
                "the other split is still there"
            );
            assert_eq!(heard(&band.editors[0], track), before);
            undone.is_ok()
        });
        let first = first.expect("one of them can");
        band.editors[1 - first].undo(UndoScope::Edits).unwrap();
        band.sync_all();
        assert_eq!(regions(&band.editors[0]), [(0, 4 * BAR)]);
        assert_eq!(heard(&band.editors[0], track), before);

        // It can be split again, by both, and redone.
        for e in &mut band.editors {
            e.split_clips(&[clip], BAR).unwrap();
        }
        way.meet(band);
        assert_eq!(regions(&band.editors[0]), split);
        assert_eq!(heard(&band.editors[0], track), before);
    });
}

/// Nobody else has made the notes that were put into the half later.
#[test]
fn an_edit_of_a_half_is_undone_with_all_that_it_has_made() {
    let mut e = editor(0);
    let (_, clip) = region(&mut e, 0);
    let half = e.split_clips(&[clip], BAR).unwrap()[0];
    e.make_independent(&[half]).unwrap();
    let source = e.project().clip(half).unwrap().source;
    assert!(!e.project().notes(source).is_empty());
    e.undo(UndoScope::Edits).unwrap();
    assert_ne!(e.project().clip(half).unwrap().source, source);
    assert!(e.project().notes(source).is_empty());
}

#[test]
fn an_undone_split_and_the_same_split_lose_no_music() {
    every_way(2, |band, way| {
        let (track, clip) = region(&mut band.editors[0], 0);
        way.part(band);
        let before = heard(&band.editors[0], track);
        for (who, e) in band.editors.iter_mut().enumerate() {
            e.split_clips(&[clip], BAR).unwrap();
            if who == way.order[0] {
                e.undo(UndoScope::Edits).unwrap();
            }
        }
        way.meet(band);
        assert_eq!(heard(&band.editors[0], track), before);
        // Also when the undo is taken back, or cannot be because the other split won.
        let is_split = regions(&band.editors[0]).len() == 2;
        let redone = band.editors[way.order[0]].redo(UndoScope::Edits);
        assert_eq!(redone.is_err(), is_split);
        band.sync_all();
        assert_eq!(heard(&band.editors[0], track), before);
        assert_eq!(regions(&band.editors[0]), [(0, BAR), (BAR, 4 * BAR)]);
    });
}

#[test]
fn the_same_join_by_both_makes_one_region() {
    for is_edited in [false, true] {
        every_way(2, |band, way| {
            let e = &mut band.editors[0];
            let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
            let [a, b] = [0, 4].map(|bar| e.chords(track, bar * BAR, 4 * BAR));
            way.part(band);
            let before = heard(&band.editors[0], track);
            if is_edited {
                let e = &mut band.editors[0];
                let source = e.project().clip(a).unwrap().source;
                e.add_notes(source, &[note(0, BEAT, 100)]).unwrap();
            }
            let joined: Vec<_> = (band.editors.iter_mut())
                .map(|e| e.join_clips(&[a, b]).unwrap())
                .collect();
            way.meet(band);
            assert_eq!(joined[0], joined[1]);
            assert_eq!(regions(&band.editors[0]), [(0, 8 * BAR)]);
            let notes = band.editors[0].project().performance(track).notes.len();
            // The later join wins whole, with the note or without it. Nothing is there twice.
            assert!(notes == 32 || is_edited && notes == 33, "{notes}");

            // Undone by both, the two regions are back, and can be joined again.
            for _ in 0..2 {
                for e in &mut band.editors {
                    if e.undo_label(UndoScope::Edits) == Some("Join Regions") {
                        // The earlier one has to wait for the later.
                        drop(e.undo(UndoScope::Edits));
                    }
                }
                band.sync_all();
            }
            assert_eq!(
                regions(&band.editors[0]),
                [(0, 4 * BAR), (4 * BAR, 8 * BAR)]
            );
            if !is_edited {
                assert_eq!(heard(&band.editors[0], track), before);
            }
            band.editors[1].join_clips(&[a, b]).unwrap();
            band.sync_all();
            assert_eq!(regions(&band.editors[0]), [(0, 8 * BAR)]);
        });
    }
}

#[test]
fn a_part_of_a_region_that_both_joined_keeps_its_notes_when_one_undoes_it() {
    every_way(2, |band, way| {
        let e = &mut band.editors[0];
        let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
        let clips = [0, 4].map(|bar| e.chords(track, bar * BAR, 4 * BAR));
        way.part(band);
        let before = heard(&band.editors[0], track);
        let mut joined = clips[0];
        for e in &mut band.editors {
            joined = e.join_clips(&clips).unwrap();
        }
        way.meet(band);
        // The part plays the notes of the one whose join won, who does not know of it.
        band.editors[1 - way.late]
            .split_clips(&[joined], 4 * BAR)
            .unwrap();
        band.editors[way.late].undo(UndoScope::Edits).unwrap();
        band.sync_all();
        assert_eq!(heard(&band.editors[0], track), before);
    });
}

#[test]
fn halves_do_not_come_back_after_somebody_has_joined_the_whole_with_another() {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let [a, b] = [0, 4].map(|bar| e.chords(track, bar * BAR, 4 * BAR));
    let half = e.split_clips(&[a], BAR).unwrap()[0];
    // This only draws out the edge of the first half.
    assert_eq!(e.join_clips(&[a, half]).unwrap(), a);
    band.sync_all();
    let before = heard(&band.editors[0], track);
    band.editors[1].join_clips(&[a, b]).unwrap();
    band.sync_all();
    let undone = band.editors[0].undo(UndoScope::Edits);
    assert!(
        matches!(undone, Err(EditError::UndoBlocked { .. })),
        "{undone:?}"
    );
    assert_eq!(heard(&band.editors[0], track), before);
}

#[test]
fn the_same_cut_through_notes_by_both_makes_one_note() {
    every_way(2, |band, way| {
        let e = &mut band.editors[0];
        let track = e.synth_track("Serum");
        let clip = e.add_midi_clip(track, 0, 4 * BAR, "").unwrap();
        let source = e.project().clip(clip).unwrap().source;
        let ids = e.add_notes(source, &[note(0, BAR, 60), note(BAR, BAR, 64)]);
        let ids: Vec<NoteId> = ids.unwrap();
        way.part(band);
        // Only who owns the instrument may edit its notes, so this is one person
        // with two computers.
        band.editors[1].me = band.editors[0].me;
        for e in &mut band.editors {
            e.split_notes(source, &ids, &[], Some(4)).unwrap();
        }
        way.meet(band);
        assert_eq!(band.editors[0].project().notes(source).len(), 8);
    });
}

#[test]
fn flatten_and_a_new_choice_leave_one_whole_performance() {
    for count in [1, 3] {
        for edit in 0..5 {
            every_way(2, |band, way| {
                let e = &mut band.editors[0];
                let tracks: Vec<_> = (0..count).map(|_| e.audio_track()).collect();
                if count > 1 {
                    let group = e.add_group("Vocal", 1, &tracks).unwrap();
                    e.set_group_setting(group, crate::Field::GROUP_QUANTIZE_LOCKED, true)
                        .unwrap();
                }
                let mut clips = Vec::new();
                for (i, &track) in tracks.iter().enumerate() {
                    let new = NewTakes {
                        file: hash(42 + i as u8),
                        frames: 576_000,
                        bpm: e.project().bpm(),
                        takes: [0., 192_000., 384_000.]
                            .map(|frame| NewTake {
                                start: 0,
                                end: 2 * BAR,
                                frame,
                            })
                            .into(),
                    };
                    clips.push(e.record_takes(track, &new, "Voice").unwrap()[0]);
                }
                let lead = clips[0];
                let folder = e
                    .project()
                    .takes_of(e.project().clip(lead).unwrap())
                    .unwrap();
                let [a, b] = [0, 1].map(|i| folder.takes[i].id);
                if edit == 2 {
                    e.new_comp(lead).unwrap();
                } else if edit == 3 {
                    e.comp(
                        lead,
                        &[Stroke {
                            start: BAR,
                            end: 2 * BAR,
                            take: Some(a),
                        }],
                    )
                    .unwrap();
                }
                way.part(band);
                for (i, e) in band.editors.iter_mut().enumerate() {
                    e.set_agent(Some(Agent {
                        name: "Desk".into(),
                        task: 10 + i as u64,
                    }));
                }
                band.editors[0].flatten_takes(&[clips[count / 2]]).unwrap();
                let e = &mut band.editors[1];
                if edit == 0 {
                    e.choose_take(lead, crate::Choice::Take(a)).unwrap();
                } else {
                    e.comp(
                        lead,
                        &[
                            Stroke {
                                start: 0,
                                end: BEAT,
                                take: Some(a),
                            },
                            Stroke {
                                start: BEAT,
                                end: 2 * BAR,
                                take: Some(b),
                            },
                        ],
                    )
                    .unwrap();
                }
                if edit == 4 {
                    // It stands on the first one, and goes with it.
                    let part = Stroke {
                        start: BAR,
                        end: 2 * BAR,
                        take: Some(a),
                    };
                    e.comp(lead, &[part]).unwrap();
                }
                for e in &mut band.editors {
                    e.set_agent(None);
                }
                let winner = way.order[0];
                let expected: Vec<_> = tracks
                    .iter()
                    .map(|&t| heard(&band.editors[winner], t))
                    .collect();
                let told = way.settle(band);
                assert!(
                    told[1 - winner]
                        .iter()
                        .any(|m| m.outcome == Outcome::TakenBack
                            && m.author
                                .agent
                                .as_ref()
                                .is_some_and(|a| a.task == 11 - winner as u64)),
                    "{told:?}"
                );
                for e in &band.editors {
                    for (i, &t) in tracks.iter().enumerate() {
                        assert_eq!(heard(e, t), expected[i]);
                        assert_eq!(
                            e.project().clip(clips[i]).unwrap().chosen.is_none(),
                            winner == 0 && i == count / 2
                        );
                    }
                }
            });
        }
    }
}

/// Three locked microphones with three takes each. Returns the regions.
fn microphones(e: &mut Editor) -> Vec<ClipId> {
    let tracks: Vec<_> = (0..3).map(|_| e.audio_track()).collect();
    let group = e.add_group("Vocal", 1, &tracks).unwrap();
    e.set_group_setting(group, crate::Field::GROUP_QUANTIZE_LOCKED, true)
        .unwrap();
    let mut clips = Vec::new();
    for (i, &track) in tracks.iter().enumerate() {
        let takes = [0., 192_000., 384_000.].map(|frame| NewTake {
            start: 0,
            end: 2 * BAR,
            frame,
        });
        let new = NewTakes {
            file: hash(42 + i as u8),
            frames: 576_000,
            bpm: e.project().bpm(),
            takes: takes.into(),
        };
        clips.push(e.record_takes(track, &new, "Voice").unwrap()[0]);
    }
    clips
}

/// The parts of the comp that a region plays, by the number of the take.
fn comp_of(e: &Editor, clip: ClipId) -> Vec<(Ticks, Ticks, usize)> {
    let clip = e.project().clip(clip).unwrap();
    let folder = e.project().takes_of(clip).unwrap();
    let number = |id| folder.takes.iter().position(|take| take.id == id).unwrap();
    let parts = folder.parts(clip.chosen.unwrap().choice).into_iter();
    parts.map(|p| (p.start, p.end, number(p.take))).collect()
}

#[test]
fn two_comps_at_once_are_the_same_on_all_locked_microphones() {
    every_way(2, |band, way| {
        let clips = microphones(&mut band.editors[0]);
        let stroke = |e: &Editor, clip: ClipId, start, end, take: usize| {
            let clip = e.project().clip(clip).unwrap();
            let take = e.project().takes_of(clip).unwrap().takes[take].id;
            [Stroke {
                start,
                end,
                take: Some(take),
            }]
        };
        let e = &mut band.editors[0];
        e.comp(clips[0], &stroke(e, clips[0], BAR, 2 * BAR, 0))
            .unwrap();
        way.part(band);
        // The second half of each stroke changes nothing for its author.
        let e = &mut band.editors[0];
        e.comp(clips[0], &stroke(e, clips[0], BEAT, 6 * BEAT, 0))
            .unwrap();
        let e = &mut band.editors[1];
        e.comp(clips[1], &stroke(e, clips[1], 2 * BEAT, 6 * BEAT, 1))
            .unwrap();
        way.settle(band);
        for e in &band.editors {
            let first = comp_of(e, clips[0]);
            assert!(first.iter().any(|part| part.2 == 1), "{first:?}");
            assert_eq!(comp_of(e, clips[1]), first);
            assert_eq!(comp_of(e, clips[2]), first);
        }
    });
}

#[test]
fn a_merged_comp_and_a_new_choice_do_not_mix() {
    for paint in [false, true] {
        every_way(2, |band, way| {
            let clip = microphones(&mut band.editors[0])[0];
            let e = &mut band.editors[0];
            let track = e.project().clip(clip).unwrap().track;
            let folder = e.project().takes_of(e.project().clip(clip).unwrap());
            let take = folder.unwrap().takes[0].id;
            let part = |start| Stroke {
                start,
                end: start + BEAT,
                take: Some(take),
            };
            e.comp(clip, &[part(BAR)]).unwrap();
            way.part(band);
            let new = NewRecording {
                file: hash(9),
                frames: 192_001,
                beat_zero: 0,
                bpm: None,
                follow_tempo: false,
            };
            band.editors[0]
                .replace_with_recording(&[clip], new, 2 * BAR, "Comp")
                .unwrap();
            let e = &mut band.editors[1];
            if paint {
                e.comp(clip, &[part(BEAT)]).unwrap();
            } else {
                e.choose_take(clip, crate::Choice::Take(take)).unwrap();
            }
            let winner = &band.editors[way.order[0]];
            let expected = heard(winner, track);
            way.settle(band);
            for e in &band.editors {
                assert_eq!(heard(e, track), expected);
            }
        });
    }
}

#[test]
fn of_two_joins_into_a_new_recording_the_first_one_stays() {
    every_way(2, |band, way| {
        let clip = microphones(&mut band.editors[0])[0];
        let e = &mut band.editors[0];
        let track = e.project().clip(clip).unwrap().track;
        let right = e.split_clips(&[clip], BAR).unwrap()[0];
        way.part(band);
        for (i, e) in band.editors.iter_mut().enumerate() {
            let new = NewRecording {
                file: hash(9 + i as u8),
                frames: 192_001,
                beat_zero: 0,
                bpm: None,
                follow_tempo: false,
            };
            e.replace_with_recording(&[clip, right], new, 2 * BAR, "Voice")
                .unwrap();
        }
        let expected = heard(&band.editors[way.order[0]], track);
        way.settle(band);
        for e in &band.editors {
            assert_eq!(heard(e, track), expected);
            assert_eq!(e.project().clips_on(track).count(), 1);
        }
    });
}

#[test]
fn a_join_and_flattening_one_half_do_not_mix() {
    every_way(2, |band, way| {
        let clips = microphones(&mut band.editors[0]);
        let e = &mut band.editors[0];
        let track = e.project().clip(clips[0]).unwrap().track;
        let folder = e.project().takes_of(e.project().clip(clips[0]).unwrap());
        let take = Some(folder.unwrap().takes[0].id);
        let part = Stroke {
            start: BAR,
            end: 2 * BAR,
            take,
        };
        e.comp(clips[0], &[part]).unwrap();
        let right = e.split_clips(&clips[..1], BEAT).unwrap()[0];
        let before = heard(e, track);
        way.part(band);
        band.editors[0].join_clips(&[clips[0], right]).unwrap();
        band.editors[1].flatten_takes(&clips[..1]).unwrap();
        way.settle(band);
        for e in &band.editors {
            assert_eq!(heard(e, track), before);
        }
    });
}

#[test]
fn the_same_flattening_and_unpacking_by_both_is_there_once() {
    for unpacks in [false, true] {
        every_way(2, |band, way| {
            let e = &mut band.editors[0];
            let track = e.audio_track();
            let passes = [0.0, 384_000.0].map(|frame| NewTake {
                start: 0,
                end: 4 * BAR,
                frame,
            });
            let new = NewTakes {
                file: hash(42),
                frames: 768_000,
                bpm: e.project().bpm(),
                takes: passes.into(),
            };
            let clip = e.record_takes(track, &new, "Voice").unwrap()[0];
            e.new_comp(clip).unwrap();
            let first = e.project().take_folders.values().next().unwrap().takes[0].id;
            let stroke = Stroke {
                start: BAR,
                end: 2 * BAR,
                take: Some(first),
            };
            e.comp(clip, &[stroke]).unwrap();
            way.part(band);
            let before = heard(&band.editors[0], track);
            let made: Vec<_> = (band.editors.iter_mut())
                .map(|e| match unpacks {
                    true => e.unpack_takes(clip, false).unwrap(),
                    false => e.flatten_takes(&[clip]).unwrap(),
                })
                .collect();
            way.meet(band);
            assert_eq!(made[0], made[1]);
            assert!(made[0].len() > 1);
            assert_eq!(band.editors[0].project().clips().count(), made[0].len());
            assert_eq!(heard(&band.editors[0], track), before);
        });
    }
}

/// Their numbers are not in the order in which they were made, and of regions at the same
/// place the number would decide which one is heard.
#[test]
fn unpacked_takes_lie_above_each_other_in_the_same_order_every_time() {
    let mut e = editor(1);
    let track = e.audio_track();
    for song in 0..8 {
        let start = song * 8 * BAR;
        let passes = [0.0, 384_000.0, 768_000.0].map(|frame| NewTake {
            start,
            end: start + 4 * BAR,
            frame,
        });
        let new = NewTakes {
            file: hash(42),
            frames: 1_152_000,
            bpm: e.project().bpm(),
            takes: passes.into(),
        };
        let clip = e.record_takes(track, &new, "Voice").unwrap()[0];
        // The numbers of these are mixed, too.
        let clip = e.split_clips(&[clip], start + 2 * BAR).unwrap()[0];
        let mut unpack = || {
            let made = e.unpack_takes(clip, false).unwrap();
            let project = e.project();
            let height = |id: &ClipId| project.clip(*id).unwrap().height();
            assert!(made.is_sorted_by_key(height), "{song}: {made:?}");
            let mut listed: Vec<_> = (0..made.len()).collect();
            listed.sort_by_key(|at| made[*at]);
            e.undo(UndoScope::Edits).unwrap();
            listed
        };
        assert_eq!(unpack(), unpack(), "{song}");
    }
}

#[test]
fn a_copy_that_both_make_is_meant_twice() {
    let mut band = Band::new(2);
    let (track, clip) = region(&mut band.editors[0], 1);
    band.sync_all();
    for e in &mut band.editors {
        let target = ClipTarget {
            clip,
            track,
            start: 8 * BAR,
        };
        e.copy_clips(&[target], false).unwrap();
    }
    band.sync_all();
    assert_eq!(band.editors[0].project().clips().count(), 3);
}

/// The one whose clock is ahead writes over all that was there at first, and not over what
/// the other one has done with it since.
#[test]
fn work_on_a_region_that_both_made_stays() {
    for joins in [false, true] {
        for work in 0..4 {
            every_way(3, |band, way| {
                let e = &mut band.editors[0];
                let song = song(e);
                let clip = e.join_clips(&song.clips[1..3]).unwrap();
                // Now the right edge is not that of the source.
                e.split_clips(&[clip], 10 * BAR).unwrap();
                way.part(band);
                let mut made = clip;
                for e in &mut band.editors[..2] {
                    made = match joins {
                        false => e.split_clips(&[clip], 6 * BAR).unwrap()[0],
                        true => e.join_clips(&[clip, song.clips[3]]).unwrap(),
                    };
                }
                let e = &mut band.editors[0];
                let before = heard(e, song.track);
                match work {
                    0 => e.move_song_sections(&song.sections[2..3], Some(song.sections[0])),
                    1 => e.remove_song_sections(&song.sections[2..3]),
                    2 => e.move_clips(&[ClipTarget {
                        clip: made,
                        track: song.track,
                        start: 20 * BAR,
                    }]),
                    _ => e.delete_clips(&[made]),
                }
                .unwrap();
                let expected = heard(e, song.track);
                let told = way.settle(band);
                assert_eq!(heard(&band.editors[0], song.track), expected, "{work}");
                let is_told = told.iter().any(|told| !told.is_empty());
                assert!(!is_told || work == 3, "{work}: {told:?}");
                // It is still the same edit.
                if band.editors[0].undo(UndoScope::Edits).is_ok() {
                    assert_eq!(heard(&band.editors[0], song.track), before, "{work}");
                }
            });
        }
    }
}

#[test]
fn work_on_a_half_that_both_made_stands_in_the_way_of_undo() {
    every_way(2, |band, way| {
        let (track, clip) = region(&mut band.editors[0], 0);
        way.part(band);
        let halves: Vec<_> = (band.editors.iter_mut())
            .map(|e| e.split_clips(&[clip], BAR).unwrap()[0])
            .collect();
        way.meet(band);
        let other = way.order[1];
        let half = halves[0];
        let target = ClipTarget {
            clip: half,
            track,
            start: 8 * BAR,
        };
        band.editors[other].move_clips(&[target]).unwrap();
        band.sync_all();
        let undone = band.editors[way.order[0]].undo(UndoScope::Edits);
        assert!(matches!(undone, Err(EditError::UndoBlocked { .. })));
        assert_eq!(band.editors[way.order[0]].span(half), (8 * BAR, 11 * BAR));
    });
}

// ---- arrangement ------------------------------------------------------------

/// Four sections of four bars. In each there are a region, a marker and automation, one
/// bar behind its start. Every region has a key of its own.
struct Song {
    track: TrackId,
    sections: Vec<SongSectionId>,
    clips: Vec<ClipId>,
}

const PART: Ticks = 4 * BAR;

const KEYS: [&str; 4] = ["Am", "C", "Eb", "F#m"];
const CHORDS: [&str; 4] = ["Am7", "Fmaj7", "Bb/D", "C#sus4"];

fn key(name: &str) -> KeySignature {
    KeySignature::parse(name).unwrap()
}

fn chord(symbol: &str) -> Chord {
    Chord::parse(symbol).unwrap()
}

fn song(e: &mut Editor) -> Song {
    // Everybody may edit the notes on a track without an instrument.
    let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let mut song = Song {
        track,
        sections: Vec::new(),
        clips: Vec::new(),
    };
    for (i, name) in ["Intro", "Verse", "Chorus", "Outro"].iter().enumerate() {
        let start = i as Ticks * PART;
        song.sections.push(e.add_song_section(name, PART).unwrap());
        let clip = e.add_midi_clip(track, start + BAR, 2 * BAR, name).unwrap();
        let source = e.project().clip(clip).unwrap().source;
        let notes = [note(0, BEAT, 60 + i as u8), note(BAR, BEAT, 60 + i as u8)];
        e.add_notes(source, &notes).unwrap();
        song.clips.push(clip);
        e.add_marker(start + BAR, name).unwrap();
        e.set_key(start, Some(key(KEYS[i])), false).unwrap();
        e.add_chord(start + BAR, Some(2 * BAR), chord(CHORDS[i]))
            .unwrap();
        e.add_points(Automated::Pan(track), &[(start + BAR, i as f64 / 8.0)])
            .unwrap();
    }
    song
}

impl Song {
    /// Every region, marker, point, key and chord stands in its section as before, unless
    /// the section is gone, and nothing plays twice.
    fn assert_in_place(&self, e: &Editor) {
        let p = e.project();
        for (i, id) in self.sections.iter().enumerate() {
            let section = p.song_sections().iter().find(|s| s.id == *id);
            let clip = p.clip(self.clips[i]);
            assert_eq!(
                section.is_some(),
                clip.is_some(),
                "section {i} and its region"
            );
            let Some(section) = section else { continue };
            let at = section.start + BAR;
            assert_eq!(clip.unwrap().start, at, "region {i}");
            let name = ["Intro", "Verse", "Chorus", "Outro"][i];
            let marker = p.markers().iter().find(|m| m.name == name).unwrap();
            assert_eq!(marker.tick, at, "marker {i}");
            let points = p.points(Automated::Pan(self.track));
            let point = points
                .iter()
                .find(|p| p.value == i as f64 / 8.0 && p.tick == at);
            assert!(point.is_some(), "automation {i}");
            let keys = p.keys();
            assert_eq!(keys.chosen_at(section.start), Some(key(KEYS[i])), "key {i}");
            let chord = p.chord_at(at).unwrap();
            assert_eq!((chord.start, chord.length), (at, 2 * BAR), "chord {i}");
            assert_eq!(chord.chord.to_string(), CHORDS[i], "chord {i}");
        }
        assert_eq!(p.clips_on(self.track).count(), p.song_sections().len());
        let is_own = |c: &&crate::ChordSpan| CHORDS.contains(&c.chord.to_string().as_str());
        let chords = p.chords().iter().filter(is_own).count();
        assert_eq!(chords, p.song_sections().len());
    }

    fn rearrange(&self, e: &mut Editor, how: usize) {
        let s = &self.sections;
        match how {
            0 => e.remove_song_sections(&[s[0]]),
            1 => e.remove_song_sections(&[s[1]]),
            2 => e.move_song_sections(&[s[2]], Some(s[0])),
            3 => e.move_song_sections(&[s[0]], None),
            _ => e.copy_song_sections(&[s[1]], Some(s[0])).map(drop),
        }
        .unwrap();
    }
}

fn outcomes(told: &[EditConflict]) -> Vec<Outcome> {
    told.iter().map(|c| c.outcome).collect()
}

#[test]
fn of_two_arrangements_the_one_that_the_server_got_first_stands() {
    for (a, b) in [(0, 1), (1, 1), (0, 2), (2, 3), (4, 0), (4, 4)] {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            way.part(band);
            let both = [a, b];
            for who in 0..2 {
                song.rearrange(&mut band.editors[who], both[who]);
            }
            let first = way.order[0];
            let expected = regions(&band.editors[first]);
            let told = way.settle(band);
            assert_eq!(regions(&band.editors[0]), expected, "{a} and {b}");
            assert!(told[first].is_empty(), "{:?}", told[first]);
            assert_eq!(outcomes(&told[way.order[1]]), [Outcome::TakenBack]);
            if a != 4 && b != 4 {
                song.assert_in_place(&band.editors[0]);
            }
        });
    }
}

#[test]
fn of_three_arrangements_one_stands() {
    every_way(3, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        for (who, e) in band.editors.iter_mut().enumerate() {
            song.rearrange(e, who + 1);
        }
        let expected = regions(&band.editors[way.order[0]]);
        let told = way.settle(band);
        assert_eq!(regions(&band.editors[0]), expected);
        song.assert_in_place(&band.editors[0]);
        let told = told.iter().filter(|told| !told.is_empty()).count();
        assert_eq!(told, 2);
    });
}

#[test]
fn resizes_and_new_sections_go_together_with_each_other() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        let [anna, ben] = band.editors.as_mut_slice() else {
            unreachable!()
        };
        anna.resize_song_section(song.sections[0], 5 * BAR).unwrap();
        ben.resize_song_section(song.sections[1], 3 * BAR).unwrap();
        anna.add_song_section("Solo", PART).unwrap();
        ben.add_song_section("Break", PART).unwrap();
        let told = way.settle(band);
        assert!(told.iter().all(Vec::is_empty), "{told:?}");
        assert_eq!(band.editors[0].project().song_sections().len(), 6);

        // A new section at the end goes with a removal, too. A border does not.
        way.part(band);
        band.editors[0].add_song_section("End", PART).unwrap();
        band.editors[1]
            .remove_song_sections(&song.sections[..1])
            .unwrap();
        assert!(way.settle(band).iter().all(Vec::is_empty));
        assert_eq!(band.editors[0].project().song_sections().len(), 6);
        way.part(band);
        band.editors[0]
            .resize_song_section(song.sections[1], 3 * BAR)
            .unwrap();
        band.editors[1]
            .remove_song_sections(&song.sections[1..2])
            .unwrap();
        let told = way.settle(band);
        assert_eq!(outcomes(&told[way.order[1]]), [Outcome::TakenBack]);
    });
}

/// Undo, redo and going back rearrange the song as well.
#[test]
fn an_undo_that_crossed_another_arrangement_is_taken_back() {
    for step in 0..3 {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            way.part(band);
            let before = band.editors[1].history().last().unwrap().id;
            song.rearrange(&mut band.editors[1], 2);
            if step == 1 {
                band.editors[1].undo(UndoScope::Edits).unwrap();
            }
            way.settle(band);
            way.part(band);
            match step {
                0 => drop(band.editors[1].undo(UndoScope::Edits).unwrap()),
                1 => drop(band.editors[1].redo(UndoScope::Edits).unwrap()),
                _ => band.editors[1].go_back_to(before).unwrap(),
            }
            song.rearrange(&mut band.editors[0], 1);
            let expected = regions(&band.editors[way.order[0]]);
            let told = way.settle(band);
            assert_eq!(regions(&band.editors[0]), expected);
            song.assert_in_place(&band.editors[0]);
            assert_eq!(outcomes(&told[way.order[1]]), [Outcome::TakenBack]);
            // The history agrees with what is there.
            let history = band.editors[0].history();
            let is_moved = history
                .iter()
                .any(|h| h.label == "Move Section" && !h.is_undone);
            let first = band.editors[0].project().song_sections()[0].id;
            let went_back = step == 2 && way.order[0] == 1;
            assert_eq!(is_moved && !went_back, first == song.sections[2]);
        });
    }
}

#[test]
fn the_others_can_undo_and_go_on_after_something_was_taken_back() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        let before = regions(&band.editors[0]);
        for (who, e) in band.editors.iter_mut().enumerate() {
            song.rearrange(e, who);
        }
        way.settle(band);
        let [first, second] = [way.order[0], way.order[1]];
        // What was taken back is gone from the undo of its author, and does not come back
        // with the undo of the other.
        let next = band.editors[second].undo_label(UndoScope::Edits);
        assert_ne!(next, Some("Remove Section"));
        assert_eq!(band.editors[second].redo_label(UndoScope::Edits), None);
        band.editors[first].undo(UndoScope::Edits).unwrap();
        assert!(way.settle(band).iter().all(Vec::is_empty));
        assert_eq!(regions(&band.editors[0]), before);
        song.assert_in_place(&band.editors[0]);
        band.editors[second]
            .remove_song_sections(&song.sections[2..3])
            .unwrap();
        assert!(way.settle(band).iter().all(Vec::is_empty));
        song.assert_in_place(&band.editors[0]);
        assert_eq!(band.editors[0].project().song_sections().len(), 3);
    });
}

#[test]
fn a_whole_series_of_arrangements_is_taken_back() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        let [first, second] = [way.order[0], way.order[1]];
        song.rearrange(&mut band.editors[first], 1);
        song.rearrange(&mut band.editors[second], 2);
        song.rearrange(&mut band.editors[second], 0);
        // Something that has nothing to do with it does not stand in the way.
        band.editors[second].set_volume(song.track, -3.0).unwrap();
        let expected = regions(&band.editors[first]);
        let told = way.settle(band);
        assert_eq!(regions(&band.editors[0]), expected);
        song.assert_in_place(&band.editors[0]);
        assert_eq!(outcomes(&told[second]), [Outcome::TakenBack]);
        assert_eq!(told[second][0].changes.len(), 2);
        assert_eq!(
            band.editors[0]
                .project()
                .track(song.track)
                .unwrap()
                .volume_db,
            -3.0
        );
    });
}

#[test]
fn what_somebody_has_built_on_stays_and_both_are_told() {
    for work in 0..6 {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            let audio = band.editors[0].audio_track();
            way.part(band);
            let [first, second] = [way.order[0], way.order[1]];
            song.rearrange(&mut band.editors[first], 1);
            let e = &mut band.editors[second];
            song.rearrange(e, 0);
            let target = ClipTarget {
                clip: song.clips[3],
                track: song.track,
                start: 20 * BAR,
            };
            match work {
                0 => e.move_clips(&[target]).unwrap(),
                1 => drop(e.add_recording(audio, two_bars(1), 6 * BAR, 6 * BAR, "Take")),
                2 => drop(e.add_marker(9 * BAR, "Here")),
                3 => e.undo(UndoScope::Edits).map(drop).unwrap(),
                4 => e.set_key(9 * BAR, Some(key("Bb")), false).unwrap(),
                _ => drop(e.add_chord(8 * BAR, Some(BEAT), chord("Dm7")).unwrap()),
            }
            let told = way.settle(band);
            if work == 3 {
                // They have undone it themselves.
                assert_eq!(outcomes(&told[second]), [Outcome::TakenBack]);
                assert_eq!(told[second][0].changes.len(), 2);
                song.assert_in_place(&band.editors[0]);
                return;
            }
            assert_eq!(outcomes(&told[first]), [Outcome::Both], "{told:?}");
            assert_eq!(told[second][0].outcome, Outcome::Both);
            if work == 1 {
                let project = band.editors[0].project();
                assert_eq!(project.clips_on(audio).count(), 1);
            }
            assert!(way.settle(band).iter().all(Vec::is_empty), "said once");
        });
    }
}

#[test]
fn an_edit_behind_a_rearranged_place_stays_and_its_author_is_told() {
    for recorded in [false, true] {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            let audio = band.editors[0].audio_track();
            way.part(band);
            song.rearrange(&mut band.editors[0], 1);
            let at = 8 * BAR;
            let ben = &mut band.editors[1];
            let mut clip = None;
            match recorded {
                true => {
                    let take = ben.add_recording(audio, two_bars(1), at, at, "Take");
                    clip = Some(take.unwrap());
                }
                false => drop(ben.add_marker(at, "Here").unwrap()),
            }
            let told = way.settle(band);
            assert!(told[0].is_empty());
            // It was not touched.
            let project = band.editors[0].project();
            match clip {
                Some(clip) => assert_eq!(band.editors[0].span(clip), (at, at + 2 * BAR)),
                None => assert!(
                    project
                        .markers()
                        .iter()
                        .any(|m| m.tick == at && m.name == "Here")
                ),
            }
            assert_eq!(outcomes(&told[1]), [Outcome::Moved]);
            let text = &told[1][0].text;
            assert!(text.contains("Chorus") && text.contains("Outro"), "{text}");
            song.assert_in_place(&band.editors[0]);
        });
    }
}

/// The chorus goes to the front, while Ben writes something new into it.
#[test]
fn a_new_key_or_chord_behind_a_rearranged_place_stays_and_its_author_is_told() {
    for what in ["the key signature", "the time signature", "the chord “Dm7”"] {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            way.part(band);
            song.rearrange(&mut band.editors[0], 2);
            let at = 8 * BAR + 3 * BAR;
            let ben = &mut band.editors[1];
            match what {
                "the key signature" => ben.set_key(at, Some(key("Bb")), false),
                "the time signature" => ben.set_signature(at, TimeSignature::new(2, 4)),
                _ => ben.add_chord(at, Some(BEAT), chord("Dm7")).map(drop),
            }
            .unwrap();
            let told = way.settle(band);
            assert!(told[0].is_empty());
            assert_eq!(outcomes(&told[1]), [Outcome::Moved]);
            let text = &told[1][0].text;
            for word in [what, "bar 12", "“Chorus”", "“Verse”"] {
                assert!(text.contains(word), "{text} lacks {word}");
            }
            let p = band.editors[0].project();
            match what {
                "the key signature" => assert_eq!(p.keys().starting_at(at), Some(key("Bb"))),
                "the time signature" => assert!(p.bars().signature_at(at).is_some()),
                _ => assert_eq!(p.chord_at(at).unwrap().chord, chord("Dm7")),
            }
            song.assert_in_place(&band.editors[0]);
        });
    }
}

/// What is written at the same time cannot stay apart, because it is kept by its time.
#[test]
fn a_key_that_is_changed_while_its_section_moves_is_never_lost_in_silence() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        song.rearrange(&mut band.editors[0], 2);
        let at = 8 * BAR;
        band.editors[1].set_key(at, Some(key("Bb")), false).unwrap();
        let told = way.settle(band);
        assert!(told[0].is_empty());
        let [told] = told[1].as_slice() else {
            panic!("{told:?}");
        };
        let is_there = band.editors[0].project().keys().starting_at(at) == Some(key("Bb"));
        let outcome = match is_there {
            true => Outcome::Moved,
            false => Outcome::Lost,
        };
        assert_eq!((told.outcome, way.late == 1), (outcome, is_there));
        for word in ["the key signature", "bar 9"] {
            assert!(told.text.contains(word), "{} lacks {word}", told.text);
        }
        // The section has the key that Anna knew.
        assert_eq!(
            band.editors[0].project().keys().chosen_at(0),
            Some(key("Eb"))
        );
        let undone = band.editors[0].undo(UndoScope::Edits);
        if is_there {
            // The other way round it would be lost.
            let error = undone.unwrap_err().to_string();
            return assert!(error.contains("the key signature"), "{error}");
        }
        undone.unwrap();
        way.settle(band);
        let keys = band.editors[1].project().keys();
        assert_eq!(keys.chosen_at(at), Some(key("Bb")));
        assert_eq!(keys.chosen_at(0), Some(key("Am")));
    });
}

#[test]
fn changes_of_a_chord_go_with_its_section() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        song.rearrange(&mut band.editors[0], 2);
        let ben = &mut band.editors[1];
        let chorus = ben.project().chord_at(9 * BAR).unwrap().id;
        ben.set_chord(chorus, chord("Gm7")).unwrap();
        ben.resize_chord(chorus, 9 * BAR, 10 * BAR).unwrap();
        let told = way.settle(band);
        assert!(told.iter().all(Vec::is_empty), "{told:?}");
        let found = *band.editors[0].project().chord_at(BAR).unwrap();
        assert_eq!((found.id, found.length), (chorus, BAR));
        assert_eq!(found.chord, chord("Gm7"));
    });
}

#[test]
fn a_chord_that_is_changed_while_its_section_is_removed_is_told_as_lost() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        song.rearrange(&mut band.editors[0], 1);
        let ben = &mut band.editors[1];
        let verse = ben.project().chord_at(5 * BAR).unwrap().id;
        ben.set_chord(verse, chord("Gm7")).unwrap();
        let told = way.settle(band);
        assert_eq!(outcomes(&told[1]), [Outcome::Lost]);
        assert!(told[1][0].text.contains("the chord “Gm7”"), "{told:?}");
        song.assert_in_place(&band.editors[0]);
        band.editors[0].undo(UndoScope::Edits).unwrap();
        way.settle(band);
        let p = band.editors[1].project();
        assert_eq!(p.chord_at(5 * BAR).unwrap().chord, chord("Gm7"));
    });
}

/// Another one is there now, perhaps on top of it.
#[test]
fn who_brings_a_chord_back_in_another_section_is_told() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        let verse = band.editors[0].project().chord_at(5 * BAR).unwrap().id;
        band.editors[0].delete_chords(&[verse]).unwrap();
        way.part(band);
        band.editors[0].undo(UndoScope::Edits).unwrap();
        let [_, second, third, _] = song.sections[..] else {
            unreachable!()
        };
        (band.editors[1].move_song_sections(&[third], Some(second))).unwrap();
        let told = way.settle(band);
        assert_eq!(outcomes(&told[0]), [Outcome::Moved], "{told:?}");
    });
}

#[test]
fn a_chord_that_was_put_on_one_that_is_gone_is_still_there() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        song.rearrange(&mut band.editors[0], 1);
        let ben = &mut band.editors[1];
        // It cuts the chord of the verse, which goes with that.
        ben.add_chord(5 * BAR, Some(BAR), chord("Dm7")).unwrap();
        let told = way.settle(band);
        assert_eq!(outcomes(&told[1]), [Outcome::Moved], "{told:?}");
        let text = &told[1][0].text;
        assert!(text.contains("the chord “Dm7”") && !text.contains("other thing"));
        let here = band.editors[0].project().chord_at(5 * BAR).unwrap();
        assert_eq!((here.chord, here.length), (chord("Dm7"), BAR));
    });
}

#[test]
fn of_two_keys_for_the_same_place_the_later_one_holds() {
    for at in [0, 4 * BAR, 6 * BAR] {
        every_way(2, |band, way| {
            song(&mut band.editors[0]);
            way.part(band);
            for (e, name) in band.editors.iter_mut().zip(["Bb", "Gm"]) {
                e.set_key(at, Some(key(name)), false).unwrap();
            }
            let told = way.settle(band);
            assert!(told.iter().all(Vec::is_empty), "{told:?}");
            let wanted = key(["Bb", "Gm"][way.late]);
            for e in &band.editors {
                assert_eq!(e.project().keys().chosen_at(at), Some(wanted));
                assert_eq!(e.conflicts().len(), 2);
            }
        });
    }
}

#[test]
fn a_region_that_goes_back_to_its_old_place_while_the_song_is_rearranged_is_told() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        let to = ClipTarget {
            clip: song.clips[2],
            track: song.track,
            start: 40 * BAR,
        };
        band.sync_all();
        band.editors[1].move_clips(&[to]).unwrap();
        way.part(band);
        song.rearrange(&mut band.editors[0], 2);
        band.editors[1].undo(UndoScope::Edits).unwrap();
        let told = way.settle(band);
        assert_eq!(outcomes(&told[1]), [Outcome::Moved], "{told:?}");
    });
}

/// Ben moves the section twice, the second time without the region that Anna has deleted.
#[test]
fn a_region_that_comes_back_between_two_moves_is_told() {
    let mut band = Band::new(2);
    let song = song(&mut band.editors[0]);
    band.sync_all();
    band.editors[0].delete_clips(&[song.clips[2]]).unwrap();
    band.sync(0);
    let ben = &mut band.editors[1];
    song.rearrange(ben, 2);
    band.sync(1);
    let (chorus, outro) = (song.sections[2], song.sections[3]);
    band.editors[1]
        .move_song_sections(&[chorus], Some(outro))
        .unwrap();
    band.editors[0].undo(UndoScope::Edits).unwrap();
    let told = Way {
        order: vec![1, 0],
        late: 0,
    }
    .settle(&mut band);
    assert!(told[1].is_empty(), "{told:?}");
    assert_eq!(outcomes(&told[0]), [Outcome::Moved], "{told:?}");
}

#[test]
fn a_region_drawn_out_into_another_section_while_it_moves_is_told() {
    // Over the border to the next section, or inside of one.
    let moved = || vec![Outcome::Moved];
    for (start, undoes, expected) in [
        (6, false, moved()),
        (6, true, moved()),
        (4, false, vec![]),
        (4, true, vec![]),
    ] {
        every_way(2, |band, way| {
            let e = &mut band.editors[0];
            let song = song(e);
            let track = e.synth_track("Serum");
            let clip = e.chords(track, start * BAR, 4 * BAR);
            band.sync_all();
            let half = band.editors[1]
                .split_clips(&[clip], (start + 2) * BAR)
                .unwrap()[0];
            way.part(band);
            song.rearrange(&mut band.editors[0], 2);
            match undoes {
                true => drop(band.editors[1].undo(UndoScope::Edits).unwrap()),
                false => drop(band.editors[1].join_clips(&[clip, half]).unwrap()),
            }
            let told = way.settle(band);
            assert!(told[0].is_empty(), "{told:?}");
            assert_eq!(outcomes(&told[1]), expected, "{told:?}");
            let at = (start + 4) * BAR;
            assert_eq!(band.editors[0].span(clip), (at, at + 4 * BAR));
        });
    }
}

#[test]
fn a_region_that_one_draws_out_and_the_other_cuts_with_a_section_plays_once() {
    for also_joins in [false, true] {
        every_way(2, |band, way| {
            let e = &mut band.editors[0];
            let song = song(e);
            let track = e.synth_track("Serum");
            // The border between the first two sections is in the second half.
            let clip = e.chords(track, 2 * BAR, 4 * BAR);
            let half = e.split_clips(&[clip], 3 * BAR).unwrap()[0];
            way.part(band);
            let count = |e: &Editor| e.project().performance(track).notes.len();
            let notes = count(&band.editors[0]);
            band.editors[0].join_clips(&[clip, half]).unwrap();
            if also_joins {
                band.editors[1].join_clips(&[clip, half]).unwrap();
            }
            song.rearrange(&mut band.editors[1], 3);
            way.settle(band);
            assert_eq!(count(&band.editors[0]), notes);
        });
    }
}

fn taken_back(e: &Editor) -> usize {
    let history = e.history();
    let labels = history.iter().map(|entry| &entry.label);
    labels
        .filter(|label| label.starts_with("Take Back"))
        .count()
}

/// Ben's Moss ends before it has taken anything back, while it does, or right after that.
#[test]
fn after_a_crash_everything_is_taken_back_exactly_once() {
    const CASES: usize = 9;
    for case in 0..=CASES {
        let scratch = Scratch::new(&format!("crossing-{case}"));
        let path = scratch.project();
        let mut band = Band::new(2);
        band.editors[1] = Editor::create(&path, person(1)).unwrap();
        let song = song(&mut band.editors[0]);
        band.sync_all();
        song.rearrange(&mut band.editors[0], 2);
        band.sync(0);
        let expected = regions(&band.editors[0]);
        song.rearrange(&mut band.editors[1], 1);
        song.rearrange(&mut band.editors[1], 3);
        band.sync(1);
        // The server acknowledges his, and then he has everything.
        band.sync(1);

        let log = path.join("changes.log");
        let before = std::fs::read(&log).unwrap().len();
        let ben = &mut band.editors[1];
        assert_eq!(
            outcomes(&ben.settle_crossings().unwrap()),
            [Outcome::TakenBack]
        );
        assert_eq!(taken_back(ben), 2);
        let whole = std::fs::read(&log).unwrap();
        band.editors[1] = editor(1);
        let length = before + (whole.len() - before) * case / CASES;
        std::fs::write(&log, &whole[..length]).unwrap();

        for _ in 0..2 {
            let (ben, _) = Editor::open(&path, person(1)).unwrap();
            band.server.extend(ben.unsent().cloned());
            band.editors[1] = ben;
            let way = Way {
                order: vec![0, 1],
                late: 0,
            };
            let told = way.settle(&mut band);
            assert!(told[0].is_empty(), "{told:?}");
            assert_eq!(taken_back(&band.editors[0]), 2, "{case}");
            assert_eq!(regions(&band.editors[0]), expected);
            song.assert_in_place(&band.editors[0]);
            band.editors[1] = editor(1);
        }
    }
}

#[test]
fn what_stays_is_still_decided_after_a_restart() {
    let scratch = Scratch::new("crossing-kept");
    let path = scratch.project();
    let mut band = Band::new(2);
    band.editors[1] = Editor::create(&path, person(1)).unwrap();
    let song = song(&mut band.editors[0]);
    band.sync_all();
    song.rearrange(&mut band.editors[0], 1);
    band.sync(0);
    song.rearrange(&mut band.editors[1], 0);
    band.editors[1].add_marker(9 * BAR, "Here").unwrap();
    let way = Way {
        order: vec![0, 1],
        late: 0,
    };
    let told = way.settle(&mut band);
    assert_eq!(outcomes(&told[1])[0], Outcome::Both);
    let length = band.server.len();
    for _ in 0..2 {
        band.editors[1] = editor(1);
        band.editors[1] = Editor::open(&path, person(1)).unwrap().0;
        let told = way.settle(&mut band);
        assert!(told.iter().all(Vec::is_empty), "{told:?}");
        assert_eq!(band.server.len(), length);
    }
}

/// Moss 0.2.3 takes nothing back, and does not say that it would. Nobody does it for Ben.
#[test]
fn what_an_older_moss_has_rearranged_stays_and_the_others_are_told() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        song.rearrange(&mut band.editors[0], 0);
        song.rearrange(&mut band.editors[1], 2);
        let mut told = Vec::new();
        for _ in 0..3 {
            for &who in &way.order {
                let count = band.server.len();
                band.sync(who);
                if who == 1 {
                    band.server[count..]
                        .iter_mut()
                        .for_each(Change::forget_looking_after);
                } else {
                    told.extend(band.editors[0].settle_crossings().unwrap());
                }
            }
        }
        let is_first = way.order[0] == 0;
        assert_eq!(taken_back(&band.editors[0]), usize::from(!is_first));
        let expected = if is_first {
            Outcome::Both
        } else {
            Outcome::TakenBack
        };
        assert_eq!(outcomes(&told), [expected]);
        if is_first {
            assert!(
                told[0].text.contains("older version of Moss"),
                "{}",
                told[0].text
            );
        } else {
            song.assert_in_place(&band.editors[0]);
        }
    });
}

/// The numbers in a copy are from another server.
#[test]
fn a_copy_that_is_shared_again_takes_nothing_back() {
    let scratch = Scratch::new("crossing-copy");
    let mut band = Band::new(2);
    band.editors[1] = Editor::create(&scratch.project(), person(1)).unwrap();
    let song = song(&mut band.editors[0]);
    band.sync_all();
    song.rearrange(&mut band.editors[0], 2);
    band.sync(0);
    song.rearrange(&mut band.editors[1], 1);
    band.sync(1);
    band.sync(1);
    let copy = scratch.project().with_file_name("Copy.moss");
    band.editors[1].save_as(&copy).unwrap();
    band.editors[1] = editor(1);
    let (mut ben, _) = Editor::open(&copy, person(1)).unwrap();
    let before = regions(&ben);
    let mut band = Band::new(2);
    band.server.extend(ben.unsent().cloned());
    assert!(!band.server.is_empty());
    assert!(ben.settle_crossings().unwrap().is_empty());
    band.editors[1] = ben;
    let way = Way {
        order: vec![1, 0],
        late: 0,
    };
    let told = way.settle(&mut band);
    assert!(told.iter().all(Vec::is_empty), "{told:?}");
    assert_eq!(taken_back(&band.editors[0]), 0);
    assert_eq!(regions(&band.editors[0]), before);
}

/// The same project goes on with another server, in the same folder.
#[test]
fn a_project_that_moves_to_another_server_takes_nothing_back() {
    for is_opened_again in [false, true] {
        let scratch = Scratch::new("crossing-move");
        let mut band = Band::new(2);
        band.editors[1] = Editor::create(&scratch.project(), person(1)).unwrap();
        let song = song(&mut band.editors[0]);
        band.sync_all();
        song.rearrange(&mut band.editors[0], 2);
        band.sync(0);
        song.rearrange(&mut band.editors[1], 1);
        band.sync(1);
        band.sync(1);
        let mut ben = std::mem::replace(&mut band.editors[1], editor(1));
        ben.settle_crossings().unwrap();
        ben.rename_project("Not sent yet").unwrap();
        let before = regions(&ben);
        let mut expected = band.server;
        expected.extend(ben.take_outgoing());

        let in_order = |ben: &Editor| ben.unsent().cloned().collect::<Vec<_>>();
        ben.leave_server().unwrap();
        assert_eq!(ben.seen(), 0);
        assert_eq!(in_order(&ben), expected, "the numbers stay the same");
        if is_opened_again {
            // The new server had only the first ones when Moss stopped.
            for (number, change) in (1..).zip(&expected[..3]) {
                ben.receive([(number, change.clone())]).unwrap();
            }
            drop(ben);
            (ben, _) = Editor::open(&scratch.project(), person(1)).unwrap();
            assert_eq!(ben.seen(), 3);
            assert_eq!(in_order(&ben), expected[3..], "the rest, in the same order");
        }
        let mut band = Band::new(2);
        band.server = expected;
        assert!(ben.settle_crossings().unwrap().is_empty());
        band.editors[1] = ben;
        let way = Way {
            order: vec![1, 0],
            late: 0,
        };
        let told = way.settle(&mut band);
        assert!(told.iter().all(Vec::is_empty), "{told:?}");
        assert_eq!(regions(&band.editors[0]), before);
        assert_eq!(regions(&band.editors[1]), before);
        assert_eq!(band.editors[1].seen(), band.server.len() as u64);

        // The next start counts only what the new server has said.
        band.editors.pop();
        let (ben, _) = Editor::open(&scratch.project(), person(1)).unwrap();
        assert_eq!(ben.seen(), band.server.len() as u64);
        assert_eq!(ben.unsent().count(), 0);
        assert_eq!(regions(&ben), before);
    }
}

/// The new server takes a while to number a long history, and people go on working.
#[test]
fn what_somebody_had_seen_before_the_move_they_still_know() {
    for is_opened_again in [false, true] {
        let scratch = Scratch::new("crossing-known");
        let mut band = Band::new(2);
        band.editors[1] = Editor::create(&scratch.project(), person(1)).unwrap();
        let anna = &mut band.editors[0];
        let track = anna.add_track(TrackKind::Audio, "Keys", None).unwrap();
        anna.rename_track(track, "Organ").unwrap();
        band.sync_all();
        let mut ben = band.editors.pop().unwrap();
        let seen = ben.seen();
        assert_eq!(seen, band.server.len() as u64);
        ben.leave_server().unwrap();
        ben.receive([(1, band.server[0].clone())]).unwrap();
        assert!(ben.awaits_numbers());
        if is_opened_again {
            drop(ben);
            (ben, _) = Editor::open(&scratch.project(), person(1)).unwrap();
        }
        ben.rename_track(track, "Piano").unwrap();
        assert!(ben.conflicts().is_empty(), "also before the server has it");
        assert_eq!(ben.seen(), 1, "the server is asked for the rest");
        let change = ben.take_outgoing().pop().unwrap();
        assert_eq!(change.seen, seen);
        band.server.push(change);
        let numbered = (1..).zip(band.server.iter().cloned());
        ben.receive(numbered.skip(1)).unwrap();
        assert!(!ben.awaits_numbers());
        band.editors.push(ben);
        band.sync_all();
        for e in &band.editors {
            assert!(e.conflicts().is_empty(), "he knew that name");
        }
    }
}

/// Then the numbers from before do not say any more what somebody has seen.
#[test]
fn whoever_comes_before_the_history_is_complete_moves_its_numbers() {
    let mut band = Band::new(3);
    let anna = &mut band.editors[0];
    let track = anna.add_track(TrackKind::Audio, "Keys", None).unwrap();
    anna.rename_track(track, "Organ").unwrap();
    band.sync_all();
    let [anna, _, cleo] = band.editors.as_mut_slice() else {
        unreachable!()
    };
    let old = band.server.clone();
    anna.leave_server().unwrap();
    cleo.leave_server().unwrap();
    cleo.rename_track(track, "Piano").unwrap();
    let hers = cleo.take_outgoing().pop().unwrap();
    anna.receive([(1, old[0].clone()), (2, hers.clone())])
        .unwrap();
    assert!(!anna.awaits_numbers());
    anna.add_marker(0, "Here").unwrap();
    assert_eq!(anna.take_outgoing().pop().unwrap().seen, 2);
}

/// Ben was alone, and has started Moss again in between. Everything comes at once.
#[test]
fn nobody_takes_back_what_fits_together_in_the_copy_of_its_author() {
    let scratch = Scratch::new("crossing-twice");
    let mut band = Band::new(2);
    band.editors[1] = Editor::create(&scratch.project(), person(1)).unwrap();
    let song = song(&mut band.editors[0]);
    band.sync_all();
    song.rearrange(&mut band.editors[1], 2);
    let ben = band.editors.pop().unwrap();
    let first = ben.unsent().cloned().collect::<Vec<_>>();
    drop(ben);
    let (mut ben, _) = Editor::open(&scratch.project(), person(1)).unwrap();
    song.rearrange(&mut ben, 1);
    band.server.extend(first);
    band.editors.push(ben);
    for _ in 0..3 {
        for who in [1, 0] {
            band.sync(who);
            assert!(band.editors[who].settle_crossings().unwrap().is_empty());
        }
    }
    assert_eq!(band.editors[0].document(), band.editors[1].document());
    assert_eq!(taken_back(&band.editors[0]), 0);
    assert!(band.editors[0].awaited().is_empty());
}

// ---- joins --------------------------------------------------------------------

/// The regions are joined into one with copies of their notes.
#[test]
fn edits_of_notes_are_in_the_region_that_somebody_else_has_joined() {
    for edit in 0..7 {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            let e = &mut band.editors[0];
            let source = e.project().clip(song.clips[1]).unwrap().source;
            let bend = |tick, amount| NewControl::new(tick, ControlKind::PitchBend, amount);
            e.add_controls(source, &[bend(0, 0.5), bend(BAR, 0.0)])
                .unwrap();
            way.part(band);
            let [anna, ben] = band.editors.as_mut_slice() else {
                unreachable!()
            };
            let notes: Vec<_> = anna.project().notes(source).iter().map(|n| n.id).collect();
            let controls: Vec<_> = (anna.project().controls(source).iter())
                .map(|c| c.id)
                .collect();
            match edit {
                0 => drop(anna.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap()),
                1 => anna.set_velocity(source, &notes[..1], 5).unwrap(),
                2 => anna.move_notes(source, &notes[..1], BEAT, 7).unwrap(),
                3 => anna.delete_notes(source, &notes[1..]).unwrap(),
                4 => drop(anna.add_controls(source, &[bend(BEAT, -0.5)]).unwrap()),
                5 => anna.delete_controls(source, &controls[..1]).unwrap(),
                _ => {
                    // Several, and one of them is undone.
                    anna.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap();
                    anna.resize_notes(source, &notes, BEAT).unwrap();
                    anna.add_notes(source, &[note(BEAT, BEAT, 98)]).unwrap();
                    anna.undo(UndoScope::Edits).unwrap();
                }
            }
            let expected = anna.project().performance(song.track);
            let before = ben.project().performance(song.track);
            assert_ne!(expected, before);
            ben.join_clips(&song.clips[..2]).unwrap();

            let told = way.settle(band);
            assert!(told.iter().all(Vec::is_empty), "{told:?}");
            assert_eq!(band.editors[0].project().performance(song.track), expected);
            assert_eq!(regions(&band.editors[0])[0], (BAR, 7 * BAR));

            // It is one step of Anna's. Without it Ben can take his regions apart again,
            // and then the edits are where she has made them.
            let [anna, ben] = band.editors.as_mut_slice() else {
                unreachable!()
            };
            let why = ben.undo(UndoScope::Edits).unwrap_err().to_string();
            assert!(why.contains("Anna"), "{why}");
            anna.undo(UndoScope::Edits).unwrap();
            band.sync_all();
            let ben = &mut band.editors[1];
            assert_eq!(ben.project().performance(song.track), before);
            ben.undo(UndoScope::Edits).unwrap();
            assert_eq!(ben.project().performance(song.track), expected);
        });
    }
}

#[test]
fn a_note_goes_through_everything_that_somebody_else_makes_of_its_region() {
    every_way(3, |band, way| {
        let song = song(&mut band.editors[0]);
        band.sync_all();
        let carla = &mut band.editors[2];
        let mut joined = carla.join_clips(&song.clips[..2]).unwrap();
        way.part(band);
        let [anna, ben, _] = band.editors.as_mut_slice() else {
            unreachable!()
        };
        let source = anna.project().clip(joined).unwrap().source;
        anna.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap();
        anna.add_notes(source, &[note(5 * BAR, BEAT, 98)]).unwrap();
        let before = ben.project().performance(song.track).notes.len();
        for other in &song.clips[2..] {
            joined = ben.join_clips(&[joined, *other]).unwrap();
            ben.split_clips(&[joined], 4 * BAR).unwrap();
        }
        let told = way.settle(band);
        assert!(told.iter().all(Vec::is_empty), "{told:?}");
        let notes = band.editors[0].project().performance(song.track).notes;
        assert_eq!(notes.len(), before + 2);
        let at = |key| notes.iter().find(|note| note.key == key).unwrap().start;
        assert_eq!((at(99), at(98)), (BAR + BEAT, 6 * BAR));
    });
}

/// Anna goes on with her half when she knows Ben's join, but not yet who was first.
#[test]
fn a_note_in_a_half_that_is_taken_back_is_not_gone_with_it() {
    let mut band = Band::new(2);
    let song = song(&mut band.editors[0]);
    band.sync_all();
    band.editors[1].join_clips(&song.clips[..2]).unwrap();
    band.sync(1);
    let anna = &mut band.editors[0];
    let source = anna.project().clip(song.clips[1]).unwrap().source;
    anna.split_clips(&[song.clips[1]], 6 * BAR).unwrap();
    let missed = (1..).zip(band.server.iter().cloned());
    anna.receive(missed.skip(anna.seen() as usize)).unwrap();
    assert!(anna.settle_crossings().unwrap().is_empty());
    anna.add_notes(source, &[note(BAR + BEAT, BEAT, 99)])
        .unwrap();

    let way = Way {
        order: vec![0, 1],
        late: 0,
    };
    let told = way.settle(&mut band);
    assert_eq!(outcomes(&told[0]), [Outcome::TakenBack]);
    assert_eq!(regions(&band.editors[0])[0], (BAR, 7 * BAR));
    let notes = band.editors[0].project().performance(song.track).notes;
    let there = notes.iter().filter(|note| note.key == 99);
    assert_eq!(there.map(|n| n.start).collect::<Vec<_>>(), [6 * BAR + BEAT]);
}

/// Both join the same regions. Then Anna cuts off a part with a section and joins that with
/// the next region, so nothing shows her first join any more.
#[test]
fn a_note_gets_into_the_second_join_of_somebody_who_has_joined_the_same() {
    for markers in [0, 8] {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            way.part(band);
            let ben = &mut band.editors[1];
            let source = ben.project().clip(song.clips[2]).unwrap().source;
            ben.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap();
            // So that his join is the later one.
            for bar in 0..markers {
                ben.add_marker((60 + bar) * BAR, "Far").unwrap();
            }
            ben.join_clips(&song.clips[1..3]).unwrap();

            let anna = &mut band.editors[0];
            let joined = anna.join_clips(&song.clips[1..3]).unwrap();
            let source = anna.project().clip(joined).unwrap().source;
            anna.move_song_sections(&song.sections[..1], Some(song.sections[2]))
                .unwrap();
            let part = { anna.project().clips() }.filter(|c| c.source == source && c.id != joined);
            let part: Vec<_> = part.map(|clip| clip.id).collect();
            assert_eq!(part.len(), 1);
            anna.join_clips(&[part[0], song.clips[3]]).unwrap();
            let told = way.settle(band);
            let notes = band.editors[0].project().performance(song.track).notes;
            let count = |key| notes.iter().filter(|note| note.key == key).count();
            assert_eq!((notes.len(), count(99)), (9, 1), "{markers}");
            let mut told = told.iter().flatten();
            assert!(told.all(|it| it.outcome == Outcome::Moved));
        });
    }
}

/// She has gone on before her Moss could take the half back, and the server does not have
/// all of that yet.
#[test]
fn a_note_behind_a_step_that_is_still_open_is_not_gone_either() {
    let mut band = Band::new(2);
    let song = song(&mut band.editors[0]);
    band.sync_all();
    band.editors[1].join_clips(&song.clips[..2]).unwrap();
    band.sync(1);
    let anna = &mut band.editors[0];
    let source = anna.project().clip(song.clips[1]).unwrap().source;
    anna.split_clips(&[song.clips[1]], 6 * BAR).unwrap();
    band.sync(0);
    let anna = &mut band.editors[0];
    anna.add_song_section("Bridge", PART).unwrap();
    anna.add_notes(source, &[note(BAR + BEAT, BEAT, 99)])
        .unwrap();
    let told = anna.settle_crossings().unwrap();
    assert_eq!(outcomes(&told), [Outcome::TakenBack]);

    let way = Way {
        order: vec![0, 1],
        late: 0,
    };
    let told = way.settle(&mut band);
    assert!(told.iter().all(Vec::is_empty), "{told:?}");
    let notes = band.editors[0].project().performance(song.track).notes;
    let there = notes.iter().filter(|note| note.key == 99);
    assert_eq!(there.map(|n| n.start).collect::<Vec<_>>(), [6 * BAR + BEAT]);
}

/// Anna and Carla have joined the same regions, and Carla's notes are shown. Only the part
/// that Anna has cut off shows hers, and it has to go because Ben was first.
#[test]
fn a_note_that_goes_with_a_part_is_not_gone_in_silence() {
    let mut band = Band::new(3);
    let song = song(&mut band.editors[0]);
    band.sync_all();
    let anna = &mut band.editors[0];
    let joined = anna.join_clips(&song.clips[1..3]).unwrap();
    let source = anna.project().clip(joined).unwrap().source;
    anna.move_song_sections(&song.sections[2..3], None).unwrap();
    let shows = |e: &Editor| e.project().clips().filter(|c| c.source == source).count();
    assert_eq!(shows(anna), 2);

    let carla = &mut band.editors[2];
    // So that her join is the later one.
    for bar in 60..64 {
        carla.add_marker(bar * BAR, "Far").unwrap();
    }
    carla.join_clips(&song.clips[1..3]).unwrap();
    band.sync(2);
    let anna = &mut band.editors[0];
    let missed = (1..).zip(band.server.iter().cloned());
    anna.receive(missed.skip(anna.seen() as usize)).unwrap();
    anna.settle_crossings().unwrap();
    assert_eq!(shows(anna), 1);

    let ben = &mut band.editors[1];
    ben.move_song_sections(&song.sections[..1], None).unwrap();
    band.sync(1);
    let anna = &mut band.editors[0];
    anna.add_notes(source, &[note(5 * BAR, BEAT, 99)]).unwrap();
    let way = Way {
        order: vec![0, 1, 2],
        late: 0,
    };
    let told = way.settle(&mut band);
    let notes = band.editors[0].project().performance(song.track).notes;
    assert!(notes.iter().all(|note| note.key != 99));
    assert_eq!(outcomes(&told[0]), [Outcome::TakenBack, Outcome::Lost]);
}

/// Carla has got the half before Anna's Moss could take it back, and plays something into it.
#[test]
fn a_half_stays_if_somebody_has_put_a_note_into_it() {
    let mut band = Band::new(3);
    let song = song(&mut band.editors[0]);
    band.sync_all();
    band.editors[1].join_clips(&song.clips[..2]).unwrap();
    band.sync(1);
    let anna = &mut band.editors[0];
    let source = anna.project().clip(song.clips[1]).unwrap().source;
    anna.split_clips(&[song.clips[1]], 6 * BAR).unwrap();
    band.sync(0);
    band.sync(2);
    let new = note(BAR + BEAT, BEAT, 99);
    band.editors[2].add_notes(source, &[new]).unwrap();
    band.sync(2);

    let way = Way {
        order: vec![0, 1, 2],
        late: 0,
    };
    let told = way.settle(&mut band);
    assert_eq!(outcomes(&told[0]), [Outcome::Both], "{told:#?}");
    assert_eq!(outcomes(&told[1]), [Outcome::Both], "{told:#?}");
    let notes = band.editors[0].project().performance(song.track).notes;
    let there = notes.iter().filter(|note| note.key == 99);
    assert_eq!(there.map(|n| n.start).collect::<Vec<_>>(), [6 * BAR + BEAT]);
}

/// A half shows the same notes as the other one, so they are not gone with it.
#[test]
fn a_note_in_a_half_that_somebody_else_joins_is_in_the_joined_region() {
    for is_in_it in [true, false] {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            let half = band.editors[0]
                .split_clips(&[song.clips[1]], 6 * BAR)
                .unwrap()[0];
            way.part(band);
            let [anna, ben] = band.editors.as_mut_slice() else {
                unreachable!()
            };
            let source = anna.project().clip(half).unwrap().source;
            let at = if is_in_it { BEAT } else { BAR + BEAT };
            anna.add_notes(source, &[note(at, BEAT, 99)]).unwrap();
            let expected = heard(anna, song.track);
            ben.join_clips(&song.clips[..2]).unwrap();
            let told = way.settle(band);
            assert!(told.iter().all(Vec::is_empty), "{told:?}");
            assert_eq!(heard(&band.editors[0], song.track), expected);
        });
    }
}

#[test]
fn edits_that_cannot_be_made_again_are_lost_and_their_author_is_told() {
    for case in 0..4 {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            way.part(band);
            let [anna, ben] = band.editors.as_mut_slice() else {
                unreachable!()
            };
            let source = anna.project().clip(song.clips[0]).unwrap().source;
            let joined = ben.join_clips(&song.clips[..2]).unwrap();
            match case {
                // It is of the region itself.
                0 => anna.set_clip_gain(&song.clips[..1], -3.0).unwrap(),
                // The joined region is not there any more.
                1 => {
                    anna.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap();
                    ben.delete_clips(&[joined]).unwrap();
                }
                // The note has been changed there as well.
                2 => {
                    let first = anna.project().notes(source)[0].id;
                    anna.set_velocity(source, &[first], 5).unwrap();
                    let copies = ben.project().clip(joined).unwrap().source;
                    let first = ben.project().notes(copies)[0].id;
                    ben.set_velocity(copies, &[first], 6).unwrap();
                }
                // Its music is in the joined region.
                _ => anna.delete_clips(&song.clips[..1]).unwrap(),
            }
            let expected = heard(ben, song.track);
            let told = way.settle(band);
            assert!(told[1].is_empty(), "{told:?}");
            assert_eq!(outcomes(&told[0]), [Outcome::Lost], "case {case}: {told:?}");
            let text = &told[0][0].text;
            assert!(
                text.contains("Ben") && text.contains("Join Regions"),
                "{text}"
            );
            assert_eq!(heard(&band.editors[0], song.track), expected);
        });
    }
}

/// The loop of a region of its own, which plays its two bars two and a half times.
fn looped_song(band: &mut Band) -> (TrackId, ClipId) {
    let song = song(&mut band.editors[0]);
    let clip = song.clips[3];
    let end = 3 * PART + 6 * BAR;
    band.editors[0]
        .loop_clips(&[clip], Loop::Until(end))
        .unwrap();
    (song.track, clip)
}

#[test]
fn an_edit_of_notes_in_a_loop_that_somebody_else_joins_is_in_every_repetition() {
    for case in 0..5 {
        every_way(2, |band, way| {
            let (track, clip) = looped_song(band);
            way.part(band);
            let [anna, ben] = band.editors.as_mut_slice() else {
                unreachable!()
            };
            let source = anna.project().clip(clip).unwrap().source;
            let first = anna.project().notes(source)[0].id;
            match case {
                0 => drop(anna.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap()),
                // Over the end of the pass.
                1 => drop(anna.add_notes(source, &[note(BAR, 2 * BAR, 99)]).unwrap()),
                2 => anna.delete_notes(source, &[first]).unwrap(),
                3 => anna.set_velocity(source, &[first], 5).unwrap(),
                _ => {
                    let bend = NewControl::new(BEAT, ControlKind::PitchBend, 0.5);
                    drop(anna.add_controls(source, &[bend]).unwrap());
                }
            }
            let expected = anna.project().performance(track);
            assert_ne!(expected, ben.project().performance(track));
            ben.join_clips(&[clip]).unwrap();
            let told = way.settle(band);
            assert!(told.iter().all(Vec::is_empty), "case {case}: {told:?}");
            let heard = band.editors[0].project().performance(track);
            assert_eq!(heard, expected, "case {case}");
            assert_eq!(regions(&band.editors[0]).len(), 4);
        });
    }
}

#[test]
fn who_changes_a_loop_that_somebody_else_joins_is_told() {
    for looped in [Loop::Off, Loop::UntilNext, Loop::Until(5 * PART)] {
        every_way(2, |band, way| {
            let (track, clip) = looped_song(band);
            way.part(band);
            let before = heard(&band.editors[0], track);
            band.editors[0].loop_clips(&[clip], looped).unwrap();
            band.editors[1].join_clips(&[clip]).unwrap();
            let told = way.settle(band);
            assert_eq!(heard(&band.editors[0], track), before);
            assert!(told[1].is_empty(), "{told:?}");
            assert_eq!(outcomes(&told[0]), [Outcome::Lost], "{told:?}");
            assert!(told[0][0].text.contains("Join Regions"), "{told:?}");
        });
    }
}

#[test]
fn a_loop_that_both_have_joined_is_one_region() {
    every_way(2, |band, way| {
        let (track, clip) = looped_song(band);
        way.part(band);
        let before = heard(&band.editors[0], track);
        for e in &mut band.editors {
            e.join_clips(&[clip]).unwrap();
        }
        let told = way.settle(band);
        assert!(told.iter().all(Vec::is_empty), "{told:?}");
        assert_eq!(regions(&band.editors[0]).len(), 4);
        assert_eq!(heard(&band.editors[0], track), before);
    });
}

/// Anna has also moved the end of the loop or of its passes.
#[test]
fn of_two_joins_of_a_loop_with_other_ends_the_first_one_stands() {
    for is_longer in [true, false] {
        every_way(2, |band, way| {
            let (track, clip) = looped_song(band);
            way.part(band);
            let anna = &mut band.editors[0];
            match is_longer {
                true => anna.loop_clips(&[clip], Loop::Until(3 * PART + 8 * BAR)),
                false => anna.trim_right(&[(clip, 3 * PART + 2 * BAR)]),
            }
            .unwrap();
            for e in &mut band.editors {
                e.join_clips(&[clip]).unwrap();
            }
            let (first, last) = (way.order[0], way.order[1]);
            let expected = heard(&band.editors[first], track);
            let told = way.settle(band);
            assert_eq!(heard(&band.editors[0], track), expected);
            assert!(told[first].is_empty(), "{told:?}");
            let outcomes = outcomes(&told[last]);
            assert!(outcomes.contains(&Outcome::TakenBack), "{told:?}");
        });
    }
}

/// Both know that it was Anna, but only the one where she has made the edit may make it
/// again.
#[test]
fn an_edit_is_made_again_once_if_its_author_works_on_two_computers() {
    every_way(3, |band, way| {
        let song = song(&mut band.editors[0]);
        let second = Editor::with_session(person(0), 102, Clock::fixed(1_000_000));
        band.editors[2] = second;
        way.part(band);
        let [anna, ben, _] = band.editors.as_mut_slice() else {
            unreachable!()
        };
        let source = anna.project().clip(song.clips[0]).unwrap().source;
        anna.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap();
        let joined = ben.join_clips(&song.clips[..2]).unwrap();
        way.settle(band);
        let project = band.editors[0].project();
        let notes = project.notes(project.clip(joined).unwrap().source);
        assert_eq!(notes.iter().filter(|note| note.key == 99).count(), 1);
    });
}

/// Its answers have named the notes that it has made.
#[test]
fn an_agent_is_told_that_its_notes_were_made_again() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        let [anna, ben] = band.editors.as_mut_slice() else {
            unreachable!()
        };
        let source = anna.project().clip(song.clips[0]).unwrap().source;
        let agent = Agent {
            name: "Codex".to_owned(),
            task: 12,
        };
        anna.set_agent(Some(agent.clone()));
        anna.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap();
        anna.set_agent(None);
        let expected = heard(anna, song.track);
        ben.join_clips(&song.clips[..2]).unwrap();
        let told = way.settle(band);
        assert_eq!(heard(&band.editors[0], song.track), expected);
        assert_eq!(outcomes(&told[0]), [Outcome::MadeAgain], "{told:?}");
        assert_eq!(told[0][0].author.agent, Some(agent.clone()));
        assert!(told[0][0].text.contains("other ids"), "{}", told[0][0].text);

        // It belongs to the same step of the agent.
        let history = band.editors[0].history();
        let is_it = |h: &&HistoryEntry| h.author.agent.as_ref() == Some(&agent);
        assert_eq!(history.iter().filter(is_it).count(), 2);
    });
}

/// Both make the same region, with a source of their own, and only one of them is shown.
#[test]
fn two_who_join_the_same_regions_keep_the_notes_of_both() {
    // Before the join, after it, in the same edit, or played into it.
    for case in 0..4 {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            way.part(band);
            let regions = &song.clips[..2];
            for (e, key) in band.editors.iter_mut().zip([98, 99]) {
                let source = e.project().clip(regions[0]).unwrap().source;
                let new = [note(BEAT, BEAT, key)];
                let join = |e: &mut Editor| {
                    let joined = e.join_clips(regions)?;
                    e.add_notes(e.project().clip(joined).unwrap().source, &new)
                };
                match case {
                    0 => {
                        e.add_notes(source, &new).unwrap();
                        e.join_clips(regions).unwrap();
                    }
                    1 => drop(join(e).unwrap()),
                    2 => drop(e.group("Riff", join).unwrap()),
                    _ => {
                        let into = Some(e.join_clips(regions).unwrap());
                        let at = 2 * BAR + BEAT;
                        let played = [note(at, BEAT, key)];
                        e.record_midi(song.track, into, at, at + BEAT, &played, &[])
                            .unwrap();
                    }
                }
            }
            let told = way.settle(band);
            let notes = band.editors[0].project().performance(song.track).notes;
            let count = |key| notes.iter().filter(|note| note.key == key).count();
            assert_eq!(
                (notes.len(), count(98), count(99)),
                (10, 1, 1),
                "case {case}"
            );
            assert!(told.iter().all(Vec::is_empty), "{told:?}");
        });
    }
}

/// If the one whose source is shown takes the join back, the region shows that of the other.
#[test]
fn a_note_in_a_region_that_two_have_joined_stays_when_one_undoes_it() {
    // The note is of somebody else, or of the one who has joined as well. And the one who
    // undoes it can join the region with the next one then.
    let ways = [
        (true, false, false),
        (false, false, false),
        (true, true, false),
        (true, false, true),
        (false, false, true),
    ];
    for (is_third, is_played, joins_again) in ways {
        every_way(3, |band, way| {
            let song = song(&mut band.editors[0]);
            way.part(band);
            let mut joined = song.clips[0];
            for who in [0, 2] {
                let e = &mut band.editors[who];
                joined = e.join_clips(&song.clips[..2]).unwrap();
            }
            way.settle(band);
            let source = |e: &Editor| e.project().clip(joined).unwrap().source;
            let shown = source(&band.editors[0]);
            let undoes = [0, 2].into_iter().find(|&who| {
                let e = &mut band.editors[who];
                let is_undone = e.undo(UndoScope::Edits).is_ok();
                is_undone && source(e) != shown
            });
            let undoes = undoes.expect("one of them can");
            if joins_again {
                let both = [joined, song.clips[2]];
                band.editors[undoes].join_clips(&both).unwrap();
            }
            let adds = if is_third { 1 } else { 2 - undoes };
            let e = &mut band.editors[adds];
            if is_played {
                let new = [note(2 * BAR, BEAT, 99)];
                let region = Some(joined);
                e.record_midi(song.track, region, 2 * BAR, 3 * BAR, &new, &[])
                    .unwrap();
            } else {
                e.add_notes(shown, &[note(BEAT, BEAT, 99)]).unwrap();
            }
            let told = way.settle(band);
            let notes = band.editors[0].project().performance(song.track).notes;
            let count = notes.iter().filter(|note| note.key == 99).count();
            assert_eq!((notes.len(), count), (9, 1), "{told:?}");
            assert!(told.iter().all(Vec::is_empty), "{told:?}");
        });
    }
}

/// The undo gives back the two regions, and goes with them.
#[test]
fn a_note_in_a_region_stays_when_the_undo_of_its_join_is_taken_back() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        band.editors[0].join_clips(&song.clips[..2]).unwrap();
        way.part(band);
        let anna = &mut band.editors[0];
        anna.undo(UndoScope::Edits).unwrap();
        let source = anna.project().clip(song.clips[1]).unwrap().source;
        anna.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap();
        // This cuts the joined region.
        let [first, second, ..] = song.sections[..] else {
            unreachable!()
        };
        (band.editors[1].move_song_sections(&[second], Some(first))).unwrap();
        let told = way.settle(band);
        let notes = band.editors[0].project().performance(song.track).notes;
        let count = notes.iter().filter(|note| note.key == 99).count();
        assert_eq!((notes.len(), count), (9, 1), "{told:?}");
    });
}

/// Ben joins a part of the region when the undo has emptied it, and before it is taken back.
#[test]
fn notes_that_come_back_go_into_what_has_been_joined_since() {
    for is_later in [false, true] {
        let mut band = Band::new(2);
        let song = song(&mut band.editors[0]);
        band.editors[0].join_clips(&song.clips[..2]).unwrap();
        band.sync_all();
        let [first, second, ..] = song.sections[..] else {
            unreachable!()
        };
        // This cuts the joined region.
        (band.editors[1].move_song_sections(&[second], Some(first))).unwrap();
        band.editors[0].undo(UndoScope::Edits).unwrap();
        band.sync(1);
        band.sync(0);
        band.sync(1);
        if is_later {
            band.editors[0].settle_crossings().unwrap();
        }
        let ben = &mut band.editors[1];
        let part = ben.project().clips_on(song.track).find(|c| c.start == 0);
        let part = part.unwrap().id;
        ben.join_clips(&[part, song.clips[2]]).unwrap();
        let way = Way {
            order: vec![1, 0],
            late: 0,
        };
        let told = way.settle(&mut band);
        let notes = band.editors[0].project().performance(song.track).notes;
        let count = |key| notes.iter().filter(|note| note.key == key).count();
        assert_eq!([60, 61, 62, 63].map(count), [2; 4], "{told:?}");
    }
}

/// The region was somewhere else when Ben cut it.
#[test]
fn a_cut_in_a_section_whose_move_is_taken_back_is_not_made_again() {
    let mut band = Band::new(2);
    let song = song(&mut band.editors[0]);
    band.sync_all();
    band.editors[0].set_clock_correction(60_000);
    let (outro, intro) = (&song.sections[3..], Some(song.sections[0]));
    let [anna, ben] = &mut band.editors[..] else {
        unreachable!()
    };
    anna.split_clips(&song.clips[1..2], 6 * BAR).unwrap();
    ben.join_clips(&song.clips[..2]).unwrap();
    ben.move_song_sections(outro, intro).unwrap();
    ben.split_clips(&song.clips[3..], 2 * BAR).unwrap();
    band.sync(0);
    band.sync(1);
    // She takes it back, because that of Ben was earlier. Then it is where Ben had put it.
    band.editors[0].move_song_sections(outro, intro).unwrap();
    band.sync(0);
    let mut told = band.editors[0].settle_crossings().unwrap();
    band.sync(0);
    let way = Way {
        order: vec![1, 0],
        late: 0,
    };
    told.extend(way.settle(&mut band).concat());
    let project = band.editors[0].project();
    let sections = project.song_sections().iter();
    let expected = sections.flat_map(|section| {
        let i = song.sections.iter().position(|id| *id == section.id);
        let key = 60 + i.unwrap() as u8;
        [1, 2].map(|bar| (section.start + bar * BAR, key))
    });
    let notes = project.performance(song.track).notes;
    let mut notes: Vec<_> = notes.iter().map(|note| (note.start, note.key)).collect();
    notes.sort_unstable();
    assert_eq!(notes, expected.collect::<Vec<_>>(), "{told:?}");
}

/// Ben had not seen her marker when he moved the section, and that counts again. The region
/// that she has joined goes along.
#[test]
fn who_is_around_a_move_whose_undo_is_taken_back_is_told() {
    let mut band = Band::new(3);
    let song = song(&mut band.editors[0]);
    band.sync_all();
    let [anna, ben, carla] = &mut band.editors[..] else {
        unreachable!()
    };
    let joined = anna.join_clips(&song.clips[..2]).unwrap();
    anna.add_marker(PART + 2 * BAR, "Solo").unwrap();
    carla.split_clips(&song.clips[1..2], 6 * BAR).unwrap();
    (ben.move_song_sections(&song.sections[2..3], Some(song.sections[0]))).unwrap();
    for who in [0, 2, 1] {
        band.sync(who);
    }
    // He knows the half of Carla, which she takes back at the same moment.
    band.editors[2].settle_crossings().unwrap();
    band.editors[1].undo(UndoScope::Edits).unwrap();
    band.sync(1);
    let way = Way {
        order: vec![0, 2, 1],
        late: 0,
    };
    let told = way.settle(&mut band);
    let project = band.editors[0].project();
    let now = project.song_sections();
    assert_eq!(now[0].id, song.sections[2], "the move is there again");
    assert_eq!(project.clip(joined).unwrap().start, PART + BAR);
    assert_eq!(outcomes(&told[0]), [Outcome::Moved], "{told:?}");
}

/// Anna knows that there is nothing between the two regions any more, and Ben does not.
#[test]
fn two_joins_of_regions_at_other_distances_are_not_the_same() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        let both = [song.clips[0], song.clips[2]];
        band.editors[1].join_clips(&both).unwrap();
        let anna = &mut band.editors[0];
        anna.remove_song_sections(&song.sections[1..2]).unwrap();
        band.sync(0);
        band.sync(1);
        band.editors[0].join_clips(&both).unwrap();
        // This cuts the region behind what is in the one of Anna.
        let outro = &song.sections[3..];
        (band.editors[1].move_song_sections(outro, Some(song.sections[0]))).unwrap();
        let told = way.settle(band);
        let notes = band.editors[0].project().performance(song.track).notes;
        let count = |key| notes.iter().filter(|note| note.key == key).count();
        assert_eq!([60, 62, 63].map(count), [2; 3], "{told:?}");
        assert!(told.iter().any(|told| !told.is_empty()));
    });
}

/// Their note is older than the join, and comes when that has been undone.
#[test]
fn a_join_is_not_redone_without_what_has_come_since() {
    let mut band = Band::new(2);
    let song = song(&mut band.editors[0]);
    band.sync_all();
    band.editors[0].set_clock_correction(60_000);
    let source = band.editors[1]
        .project()
        .clip(song.clips[0])
        .unwrap()
        .source;
    let new = [note(BEAT, BEAT, 99)];
    band.editors[1].add_notes(source, &new).unwrap();
    band.editors[0].join_clips(&song.clips[..2]).unwrap();
    band.editors[0].undo(UndoScope::Edits).unwrap();
    band.sync_all();
    let before = heard(&band.editors[0], song.track);
    let redone = band.editors[0].redo(UndoScope::Edits);
    assert!(
        matches!(redone, Err(EditError::UndoBlocked { .. })),
        "{redone:?}"
    );
    assert_eq!(heard(&band.editors[0], song.track), before);
}

/// The same for one half of a region. The other one shows the same source, but not the note.
#[test]
fn a_join_of_a_half_is_not_redone_without_what_has_come_since() {
    for (start, is_lost) in [(BEAT, true), (BAR + BEAT, false)] {
        let mut band = Band::new(2);
        let song = song(&mut band.editors[0]);
        let cut = PART + 2 * BAR;
        band.editors[0].split_clips(&song.clips[1..2], cut).unwrap();
        band.editors[0].join_clips(&song.clips[..2]).unwrap();
        let joined = regions(&band.editors[0]);
        band.editors[0].undo(UndoScope::Edits).unwrap();
        band.sync_all();
        let ben = &mut band.editors[1];
        let source = ben.project().clip(song.clips[1]).unwrap().source;
        ben.add_notes(source, &[note(start, BEAT, 99)]).unwrap();
        band.sync_all();
        let redone = band.editors[0].redo(UndoScope::Edits);
        assert_eq!(redone.is_err(), is_lost, "{redone:?}");
        if is_lost {
            assert!(matches!(redone, Err(EditError::UndoBlocked { .. })));
        } else {
            assert_eq!(regions(&band.editors[0]), joined);
        }
        assert!(heard(&band.editors[0], song.track).contains("key: 99"));
    }
    // Nor does a half that is joined with the other one again keep anybody from that.
    let mut band = Band::new(2);
    let song = song(&mut band.editors[0]);
    let anna = &mut band.editors[0];
    let half = anna.split_clips(&song.clips[..1], 2 * BAR).unwrap()[0];
    anna.join_clips(&[song.clips[0], half]).unwrap();
    anna.undo(UndoScope::Edits).unwrap();
    band.sync_all();
    let ben = &mut band.editors[1];
    let source = ben.project().clip(half).unwrap().source;
    let new = [note(BAR + BEAT, BEAT, 99)];
    ben.add_notes(source, &new).unwrap();
    band.sync_all();
    band.editors[0].redo(UndoScope::Edits).unwrap();
    assert!(band.editors[0].project().clip(half).is_none());
    assert!(heard(&band.editors[0], song.track).contains("key: 99"));
}

/// The other one has joined the region, so it must not come back next to the joined one.
#[test]
fn a_deletion_whose_undo_was_taken_back_is_undone_as_if_for_the_first_time() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        let before = heard(&band.editors[0], song.track);
        band.editors[0].join_clips(&song.clips[..2]).unwrap();
        let ben = &mut band.editors[1];
        ben.delete_clips(&song.clips[..1]).unwrap();
        ben.undo(UndoScope::Edits).unwrap();
        way.settle(band);
        assert_eq!(heard(&band.editors[0], song.track), before);
        let joined = regions(&band.editors[0]);
        drop(band.editors[1].undo(UndoScope::Edits));
        way.settle(band);
        assert_eq!(regions(&band.editors[0]), joined);
    });
}

/// Both of his are taken back, and neither counts.
#[test]
fn a_join_is_undone_next_to_one_that_its_author_had_undone_himself() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        let before = (
            regions(&band.editors[0]),
            heard(&band.editors[0], song.track),
        );
        band.editors[0].join_clips(&song.clips[..2]).unwrap();
        let ben = &mut band.editors[1];
        ben.join_clips(&song.clips[1..3]).unwrap();
        ben.undo(UndoScope::Edits).unwrap();
        way.settle(band);
        if regions(&band.editors[0]) != before.0 {
            band.editors[0].undo(UndoScope::Edits).unwrap();
            way.settle(band);
        }
        for e in &band.editors {
            assert_eq!((regions(e), heard(e, song.track)), before);
        }
    });
}

/// Whoever moved the section did not know yet that the region was gone, and moved it, too.
#[test]
fn a_region_comes_back_where_a_section_move_at_the_same_moment_has_put_it() {
    for how in 2..4 {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            way.part(band);
            band.editors[0].delete_clips(&song.clips[..1]).unwrap();
            song.rearrange(&mut band.editors[1], how);
            way.settle(band);
            band.editors[0].undo(UndoScope::Edits).unwrap();
            way.settle(band);
            song.assert_in_place(&band.editors[0]);
        });
    }
}

/// A deleted track takes its regions along without a word in the history. They come back in
/// their sections like a region that was deleted itself, whenever the sections have moved.
#[test]
fn what_comes_back_is_in_its_section_also_with_a_whole_track() {
    let delete = |e: &mut Editor, song: &Song, is_track: bool| match is_track {
        true => e.delete_tracks(&[song.track]).unwrap(),
        false => e.delete_clips(&song.clips).unwrap(),
    };
    for is_track in [false, true] {
        for how in 2..4 {
            // Both at the same moment, or the sections have moved when the deletion is undone,
            // or while it is, or the move is undone then.
            for when in 0..4 {
                every_way(2, |band, way| {
                    let song = song(&mut band.editors[0]);
                    match when {
                        0 => {
                            way.part(band);
                            delete(&mut band.editors[0], &song, is_track);
                            song.rearrange(&mut band.editors[1], how);
                            way.settle(band);
                            band.editors[0].undo(UndoScope::Edits).unwrap();
                        }
                        1 => {
                            delete(&mut band.editors[0], &song, is_track);
                            way.part(band);
                            song.rearrange(&mut band.editors[1], how);
                            way.settle(band);
                            band.editors[0].undo(UndoScope::Edits).unwrap();
                        }
                        2 => {
                            delete(&mut band.editors[0], &song, is_track);
                            way.part(band);
                            song.rearrange(&mut band.editors[1], how);
                            band.editors[0].undo(UndoScope::Edits).unwrap();
                        }
                        _ => {
                            delete(&mut band.editors[0], &song, is_track);
                            band.sync_all();
                            song.rearrange(&mut band.editors[1], how);
                            way.part(band);
                            band.editors[0].undo(UndoScope::Edits).unwrap();
                            band.editors[1].undo(UndoScope::Edits).unwrap();
                        }
                    }
                    let told = way.settle(band);
                    let e = &band.editors[0];
                    // Whoever brings it back while the sections move is told where it is.
                    if when >= 2 && outcomes(&told[0]) == [Outcome::Moved] {
                        return;
                    }
                    let places = song
                        .clips
                        .iter()
                        .zip(&song.sections)
                        .map(|(clip, section)| {
                            let sections = e.project().song_sections().iter();
                            let section = sections.into_iter().find(|s| s.id == *section).unwrap();
                            e.project().clip(*clip).unwrap().start - section.start
                        });
                    let places: Vec<_> = places.collect();
                    assert_eq!(places, [BAR; 4], "{is_track} {how} {when} {told:?}");
                    song.assert_in_place(e);
                });
            }
        }
    }
}

/// Ben copies a section to the end and cuts the region in it, while Anna changes the sections
/// before it and deletes the track. With the track the copy comes back in its section, and when
/// Anna undoes the change of the sections, too, it stays in it.
#[test]
fn what_came_back_in_its_section_stays_there_when_the_sections_go_back() {
    for how in 0..3 {
        every_way(2, |band, way| {
            let e = &mut band.editors[0];
            let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
            let mut section = |name| e.add_song_section(name, 4 * BAR).unwrap();
            let [intro, verse, chorus] = ["Intro", "Verse", "Chorus"].map(&mut section);
            e.chords(track, 9 * BAR, 2 * BAR);
            way.part(band);
            let anna = &mut band.editors[0];
            match how {
                0 => anna.remove_song_sections(&[verse]).unwrap(),
                1 => drop(anna.copy_song_sections(&[intro], Some(intro)).unwrap()),
                _ => drop(anna.add_song_section("Outro", 4 * BAR).unwrap()),
            }
            anna.delete_tracks(&[track]).unwrap();
            let ben = &mut band.editors[1];
            let copy = ben.copy_song_sections(&[chorus], None).unwrap()[0];
            let is_copied = |clip: &&crate::Clip| clip.start == 13 * BAR;
            let clip = ben.project().clips().find(is_copied).unwrap().id;
            let half = ben.split_clips(&[clip], 14 * BAR).unwrap()[0];
            way.settle(band);
            // The last two undo the change of the sections again, after a redo.
            for time in 0..4 {
                if time > 1 {
                    band.editors[0].redo(UndoScope::Edits).unwrap();
                    way.settle(band);
                }
                band.editors[0].undo(UndoScope::Edits).unwrap();
                way.settle(band);
                let p = band.editors[0].project();
                let section = p.song_sections().iter().find(|s| s.id == copy);
                let Some(section) = section else {
                    panic!("no copy {how} {:?} {}", way.order, way.late);
                };
                let places = [clip, half].map(|id| p.clip(id).unwrap().start - section.start);
                assert_eq!(places, [BAR, 2 * BAR], "{how} {time} {:?}", way.order);
            }
        });
    }
}

/// So is whoever undoes a move, and of two moves one is taken back.
#[test]
fn a_region_comes_back_in_its_section_after_a_move_that_did_not_stay() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        band.sync_all();
        song.rearrange(&mut band.editors[1], 2);
        way.part(band);
        band.editors[0].delete_clips(&song.clips[..1]).unwrap();
        band.editors[1].undo(UndoScope::Edits).unwrap();
        way.settle(band);
        band.editors[0].undo(UndoScope::Edits).unwrap();
        way.settle(band);
        song.assert_in_place(&band.editors[0]);
    });
    for knows in [false, true] {
        every_way(3, |band, way| {
            let song = song(&mut band.editors[0]);
            way.part(band);
            band.editors[0].delete_clips(&song.clips[..1]).unwrap();
            if knows {
                band.sync(0);
                band.sync(1);
            }
            song.rearrange(&mut band.editors[1], 2);
            song.rearrange(&mut band.editors[2], 3);
            way.settle(band);
            band.editors[0].undo(UndoScope::Edits).unwrap();
            way.settle(band);
            song.assert_in_place(&band.editors[0]);
        });
    }
}

/// The last section comes back with all that was in it, also if the song before it has
/// become longer since.
#[test]
fn the_last_section_comes_back_with_its_music_after_others_were_moved() {
    every_way(2, |band, way| {
        let e = &mut band.editors[0];
        let track = e.synth_track("Serum");
        let [intro, outro] = ["Intro", "Outro"].map(|name| e.add_song_section(name, PART).unwrap());
        let clip = e.chords(track, PART + BAR, BAR);
        e.add_chord(PART + BAR, Some(BAR), chord("Am")).unwrap();
        e.add_marker(PART + BAR, "Last").unwrap();
        way.part(band);
        band.editors[0].remove_song_sections(&[outro]).unwrap();
        way.settle(band);
        let ben = &mut band.editors[1];
        let new = ben.add_song_section("Bridge", 2 * BAR).unwrap();
        ben.move_song_sections(&[new], Some(intro)).unwrap();
        way.settle(band);
        band.editors[0].undo(UndoScope::Edits).unwrap();
        way.settle(band);
        let project = band.editors[0].project();
        let at = project.song_sections().last().unwrap().start + BAR;
        assert_eq!(at, PART + 3 * BAR);
        assert_eq!(project.clip(clip).unwrap().start, at);
        assert_eq!(project.chord_at(at).unwrap().start, at);
        assert_eq!(project.markers()[0].tick, at);
    });
}

/// Ben copies another section before it and does not know that it is gone. Neither of the two
/// changes has been taken back yet.
#[test]
fn a_removed_section_comes_back_with_its_music_as_often_as_it_is_undone() {
    for late in 0..2 {
        let mut band = Band::new(2);
        let e = &mut band.editors[0];
        let [intro, outro] = ["Intro", "Outro"].map(|name| e.add_song_section(name, PART).unwrap());
        e.add_song_section("End", PART).unwrap();
        e.add_chord(PART + BAR, Some(BAR), chord("Am")).unwrap();
        e.add_marker(PART + BAR, "Second").unwrap();
        let order = vec![0, 1];
        Way { order, late }.part(&mut band);
        band.editors[0].remove_song_sections(&[outro]).unwrap();
        let ben = &mut band.editors[1];
        ben.copy_song_sections(&[intro], Some(intro)).unwrap();
        band.sync(0);
        band.sync_all();
        for _ in 0..3 {
            band.editors[0].undo(UndoScope::Edits).unwrap();
            let project = band.editors[0].project();
            let sections = project.song_sections();
            let at = sections.iter().find(|s| s.id == outro).unwrap().start + BAR;
            assert_eq!(project.markers()[0].tick, at);
            assert!(project.chords().iter().any(|c| c.start == at));
            // If his is the later one, he has moved what she would remove again.
            let redone = band.editors[0].redo(UndoScope::Edits);
            assert_eq!(redone.is_ok(), late == 0, "{redone:?}");
            if redone.is_err() {
                break;
            }
        }
    }
}

/// Ben's undo of a section move crosses a new section of Anna's and is taken back, after he
/// has brought a chord or a region back.
#[test]
fn what_came_back_before_a_move_was_there_again_is_in_its_section() {
    for (late, is_chord) in [(0, false), (1, false), (0, true), (1, true)] {
        let mut band = Band::new(2);
        let song = song(&mut band.editors[0]);
        let order = vec![1, 0];
        let way = Way { order, late };
        way.part(&mut band);
        band.editors[0].add_song_section("Bridge", PART).unwrap();
        let ben = &mut band.editors[1];
        match is_chord {
            true => {
                let chord = ben.project().chord_at(BAR).unwrap().id;
                ben.delete_chords(&[chord]).unwrap();
            }
            false => ben.delete_clips(&song.clips[..1]).unwrap(),
        }
        song.rearrange(ben, 2);
        band.sync(1);
        band.editors[1].undo(UndoScope::Edits).unwrap();
        band.sync(0);
        band.editors[1].undo(UndoScope::Edits).unwrap();
        way.settle(&mut band);
        song.assert_in_place(&band.editors[0]);
    }
}

/// Ben joins the halves while Anna undoes the cut, and then undoes his join.
#[test]
fn a_half_does_not_come_back_after_its_cut_was_undone() {
    every_way(2, |band, way| {
        let (track, clip) = region(&mut band.editors[0], 0);
        let before = heard(&band.editors[0], track);
        let whole = regions(&band.editors[0]);
        let half = band.editors[0].split_clips(&[clip], BAR).unwrap()[0];
        way.part(band);
        band.editors[0].undo(UndoScope::Edits).unwrap();
        band.editors[1].join_clips(&[clip, half]).unwrap();
        way.settle(band);
        assert_eq!(heard(&band.editors[0], track), before);
        band.editors[1].undo(UndoScope::Edits).unwrap();
        way.settle(band);
        assert_eq!(heard(&band.editors[0], track), before);
        assert_eq!(regions(&band.editors[0]), whole);
        // And it does if the cut is there again.
        band.editors[0].redo(UndoScope::Edits).unwrap();
        way.settle(band);
        assert_eq!(heard(&band.editors[0], track), before);
        assert_eq!(band.editors[0].project().clips().count(), 2);
    });
}

/// The join was undone, and the volume was not, because Ben had gone on with it.
#[test]
fn what_was_undone_in_part_is_undone_in_part_again_if_its_redo_is_taken_back() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        band.sync_all();
        let agent = |task| Agent {
            name: "Band".to_owned(),
            task,
        };
        let volume = |e: &Editor| e.project().track(song.track).unwrap().volume_db;
        let ben = &mut band.editors[1];
        let before = volume(ben);
        ben.set_agent(Some(agent(1)));
        let both = |e: &mut Editor| {
            e.join_clips(&song.clips[..2])?;
            e.set_volume(song.track, -6.0)
        };
        ben.group("Join and Turn Down", both).unwrap();
        ben.set_agent(None);
        let step = ben.history().last().unwrap().id;
        ben.set_volume(song.track, -3.0).unwrap();
        let left = ben.undo_agent_partly(&[step], agent(2), 1, |_| Ok(()));
        assert_eq!(left.unwrap().len(), 1);
        let undo = ben.history().last().unwrap().id;

        way.part(band);
        band.editors[0].join_clips(&song.clips[1..3]).unwrap();
        let ben = &mut band.editors[1];
        ben.undo_agent_changes(&[undo], agent(3), 2).unwrap();
        let expected = regions(&band.editors[way.order[0]]);
        way.settle(band);
        assert_eq!(regions(&band.editors[0]), expected);

        let ben = &mut band.editors[1];
        ben.undo(UndoScope::Everything).unwrap();
        assert_eq!(volume(ben), -6.0);
        ben.undo_agent_partly(&[step], agent(4), 1, |_| Ok(()))
            .unwrap();
        assert_eq!(volume(ben), before);
    });
}

/// Ben has brought back a half that Anna has put together with the rest again.
#[test]
fn a_half_does_not_come_back_if_the_cut_is_undone_at_the_same_moment() {
    for joins in [false, true] {
        for is_section in [false, true] {
            every_way(2, |band, way| {
                let song = song(&mut band.editors[0]);
                let both = [song.clips[0], song.clips[1]];
                let joined = band.editors[0].join_clips(&both).unwrap();
                band.sync_all();
                let anna = &mut band.editors[0];
                match is_section {
                    true => anna.move_song_sections(&song.sections[1..2], None),
                    false => anna.split_clips(&[joined], 4 * BAR).map(drop),
                }
                .unwrap();
                way.part(band);
                band.editors[0].undo(UndoScope::Edits).unwrap();
                let ben = &mut band.editors[1];
                let clips = ben.project().clips_on(song.track);
                let clips: Vec<_> = clips.map(|clip| clip.id).collect();
                let is_new = |id: &&ClipId| **id != joined && !song.clips.contains(id);
                let half = *clips.iter().find(is_new).unwrap();
                ben.delete_clips(&[half]).unwrap();
                ben.undo(UndoScope::Edits).unwrap();
                if joins {
                    ben.join_clips(&[joined, half]).unwrap();
                }
                let told = way.settle(band);
                let notes = band.editors[0].project().performance(song.track).notes;
                let mut keys: Vec<_> = notes.iter().map(|note| note.key).collect();
                keys.sort_unstable();
                let once = [60, 60, 61, 61, 62, 62, 63, 63];
                assert_eq!(keys, once, "{joins} {is_section} {told:?}");
            });
        }
    }
}

/// Both have joined the same regions, and one of them has to take that back. Then the other
/// one undoes it.
#[test]
fn a_note_in_a_region_that_both_had_joined_is_not_lost_without_a_word() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        for (who, section) in [(0, 2), (1, 3)] {
            let e = &mut band.editors[who];
            let section = &song.sections[section..][..1];
            e.move_song_sections(section, Some(song.sections[0]))
                .unwrap();
            e.join_clips(&song.clips[..2]).unwrap();
        }
        way.settle(band);
        let undoes = |e: &Editor| e.undo_label(UndoScope::Edits) == Some("Join Regions");
        let stays = band.editors.iter().position(undoes).unwrap();
        let notes = band.editors[0].project().performance(song.track).notes;
        assert_eq!(notes.len(), 8);
        let mut clips = band.editors[0].project().clips_on(song.track);
        let joined = clips.find(|clip| !song.clips.contains(&clip.id));
        let source = joined.unwrap().source;
        drop(clips);
        band.editors[stays].undo(UndoScope::Edits).unwrap();
        let other = &mut band.editors[1 - stays];
        other.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap();
        let told = way.settle(band);
        let notes = band.editors[0].project().performance(song.track).notes;
        let is_there = notes.iter().any(|note| note.key == 99);
        assert!(is_there || !told[1 - stays].is_empty(), "{told:?}");
    });
}

/// The same two regions, but Anna has moved the section between them away first. So the new
/// region is another one. Only one of them stays, and the author of the other one is told.
#[test]
fn two_joins_with_other_distances_are_not_the_same() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        let [anna, ben] = &mut band.editors[..] else {
            unreachable!()
        };
        // Anna's is the later one, so it is hers that would be shown.
        for bar in 60..64 {
            anna.add_marker(bar * BAR, "Far").unwrap();
        }
        let s = &song.sections;
        anna.move_song_sections(&s[2..3], Some(s[0])).unwrap();
        let both = [song.clips[1], song.clips[3]];
        anna.join_clips(&both).unwrap();
        let joined = ben.join_clips(&both).unwrap();
        ben.split_clips(&[joined], 12 * BAR).unwrap();
        let told = way.settle(band);
        let notes = band.editors[0].project().performance(song.track).notes;
        let count = |key| notes.iter().filter(|note| note.key == key).count();
        assert_eq!((count(61), count(63)), (2, 2), "{:?}", way.order);
        let mut told = told.iter().flatten().map(|it| it.outcome);
        assert!(told.any(|it| it == Outcome::TakenBack));
    });
}

#[test]
fn a_region_is_joined_into_one_other_only() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        band.editors[0].join_clips(&song.clips[..2]).unwrap();
        band.editors[1].join_clips(&song.clips[1..3]).unwrap();
        let expected = regions(&band.editors[way.order[0]]);
        let told = way.settle(band);
        assert_eq!(regions(&band.editors[0]), expected);
        let notes = band.editors[0].project().performance(song.track).notes;
        assert_eq!(notes.len(), 8);
        assert_eq!(outcomes(&told[way.order[1]]), [Outcome::TakenBack]);
    });
}

#[test]
fn a_region_is_joined_or_split() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        band.editors[0].join_clips(&song.clips[..2]).unwrap();
        band.editors[1]
            .split_clips(&[song.clips[1]], 6 * BAR)
            .unwrap();
        let expected = regions(&band.editors[way.order[0]]);
        let told = way.settle(band);
        assert_eq!(regions(&band.editors[0]), expected);
        assert_eq!(
            band.editors[0]
                .project()
                .performance(song.track)
                .notes
                .len(),
            8
        );
        assert_eq!(outcomes(&told[way.order[1]]), [Outcome::TakenBack]);
    });
}

/// Halves of one recording are joined by making the first one longer. If that one is
/// deleted or trimmed, the others must not go with it.
#[test]
fn a_half_is_not_lost_with_the_one_that_it_was_joined_to() {
    for trims in [false, true] {
        every_way(2, |band, way| {
            let (track, a) = region(&mut band.editors[0], 1);
            let b = band.editors[0].split_clips(&[a], BAR).unwrap()[0];
            way.part(band);
            match trims {
                true => band.editors[0].trim_right(&[(a, BAR / 2)]).unwrap(),
                false => band.editors[0].delete_clips(&[a]).unwrap(),
            }
            band.editors[1].join_clips(&[a, b]).unwrap();
            let told = way.settle(band);
            let spans = band.editors[0].project().audio_spans(track);
            assert!(
                spans.iter().any(|s| s.end == 2 * BAR),
                "the second half plays"
            );
            let is_back = band.editors[0].project().clip(b).is_some();
            assert_eq!(outcomes(&told[1]), vec![Outcome::TakenBack; is_back.into()]);
        });
    }
}

// ---- recordings ----------------------------------------------------------------

fn some((track, clip): (TrackId, ClipId)) -> (TrackId, Option<ClipId>) {
    (track, Some(clip))
}

#[test]
fn regions_that_somebody_joins_come_apart_again_for_what_was_played_into_one() {
    for is_half in [false, true] {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            let mut into = song.clips[0];
            if is_half {
                // Then another region still shows the same notes.
                let halves = band.editors[0].split_clips(&[into], 2 * BAR);
                into = halves.unwrap()[0];
            }
            way.part(band);
            let ben = &mut band.editors[1];
            ben.join_clips(&[into, song.clips[1]]).unwrap();
            // This has nothing to do with it, and comes before the join is taken back.
            ben.split_clips(&song.clips[3..4], 14 * BAR).unwrap();
            let anna = &mut band.editors[0];
            let (start, end) = (2 * BAR, 3 * BAR);
            let played = [note(start, BEAT, 99)];
            anna.record_midi(song.track, Some(into), start, end, &played, &[])
                .unwrap();
            let before = heard(anna, song.track);
            let told = way.settle(band);
            assert_eq!(heard(&band.editors[0], song.track), before);
            assert_eq!(outcomes(&told[1]), [Outcome::TakenBack], "{told:?}");
            assert_eq!(told[0], [], "{told:?}");
        });
    }
}

/// Otherwise it would play twice, and its author would be told that somebody else has
/// nearly deleted it.
#[test]
fn a_recording_that_its_author_has_joined_does_not_come_back() {
    let others: [fn(&mut Editor, &Song); 2] = [
        // Another region.
        |e, s| drop(e.split_clips(&s.clips[3..4], 14 * BAR).unwrap()),
        // This cuts the same one if it goes over both sections, but does not fit together
        // with the join.
        |e, s| {
            e.move_song_sections(&s.sections[1..2], Some(s.sections[0]))
                .unwrap();
        },
    ];
    for (i, other) in others.into_iter().enumerate() {
        every_way(2, |band, way| {
            let first = &mut band.editors[0];
            let song = song(first);
            let half = first.split_clips(&song.clips[..1], 2 * BAR).unwrap()[0];
            let long = first.join_clips(&[half, song.clips[1]]).unwrap();
            way.part(band);
            let anna = &mut band.editors[0];
            for start in [2 * BAR, 6 * BAR] {
                let played = [note(start, BEAT, 99)];
                anna.record_midi(song.track, Some(long), start, start + BAR, &played, &[])
                    .unwrap();
            }
            anna.join_clips(&[long, song.clips[2]]).unwrap();
            let before = heard(anna, song.track);
            other(&mut band.editors[1], &song);
            let told = way.settle(band);
            let has_won = i == 1 && way.order[0] == 1;
            if !has_won {
                assert_eq!(heard(&band.editors[0], song.track), before);
                assert_eq!(told[0], [], "{told:?}");
            }
            let notes = band.editors[0].project().performance(song.track).notes;
            assert_eq!(notes.iter().filter(|note| note.key == 99).count(), 2);
        });
    }
}

/// All else that is in the joined region is in the old ones again, so only the take needs a
/// region. One or two have joined them, then it has the source of one of them.
#[test]
fn a_take_in_a_join_that_is_taken_back_plays_once_and_so_does_the_rest() {
    for joiners in [vec![1], vec![1, 3], vec![3, 1]] {
        for order in [[0, 1, 2, 3], [3, 1, 0, 2], [1, 0, 3, 2], [2, 3, 1, 0]] {
            let mut band = Band::new(4);
            let song = song(&mut band.editors[0]);
            let way = Way {
                order: order.to_vec(),
                late: 0,
            };
            way.part(&mut band);
            let before = heard(&band.editors[0], song.track);
            // This was there first, so the joins have to go.
            let carla = &mut band.editors[2];
            carla.split_clips(&song.clips[1..2], 6 * BAR).unwrap();
            band.sync(2);
            let mut joined = None;
            for &who in &joiners {
                joined = Some(band.editors[who].join_clips(&song.clips[1..3]).unwrap());
            }
            joiners.iter().for_each(|who| band.sync(*who));
            // Anna gets all that while she records, and the others take it back.
            band.sync(0);
            for &who in &joiners {
                let told = band.editors[who].settle_crossings().unwrap();
                assert_eq!(outcomes(&told), [Outcome::TakenBack]);
            }
            let anna = &mut band.editors[0];
            let played = [note(8 * BAR, BEAT, 99)];
            anna.record_midi(song.track, joined, 8 * BAR, 9 * BAR, &played, &[])
                .unwrap();
            let told = way.settle(&mut band);
            let mut notes = band.editors[0].project().performance(song.track).notes;
            let count = notes.len();
            notes.retain(|note| note.key != 99);
            assert_eq!(count - notes.len(), 1, "{joiners:?} {order:?}");
            assert_eq!(format!("{notes:?} []"), before, "{joiners:?} {order:?}");
            assert_eq!(outcomes(&told[0]), [Outcome::Recovered]);
        }
    }
}

/// What has come meanwhile is only compared with the edits of its author after it. So
/// nobody may conclude that the author keeps what does not fit together.
#[test]
fn a_recording_decides_nothing_about_the_edits_before_it() {
    for late in 0..3 {
        let mut band = Band::new(3);
        let song = song(&mut band.editors[0]);
        let (_, clips) = long_regions(&mut band.editors[0], &song);
        let way = Way {
            order: vec![0, 1, 2],
            late,
        };
        way.part(&mut band);
        let play = |e: &mut Editor, into, at, key| {
            let played = [note(at, BEAT / 2, key)];
            e.record_midi(song.track, into, at, at + BAR, &played, &[])
                .unwrap();
        };
        play(&mut band.editors[0], Some(clips[0]), 2 * BEAT, 99);
        band.editors[2].split_clips(&clips[..1], 10 * BAR).unwrap();
        band.sync(2);
        // That cuts off the beginning of the long region. It does not fit together with the
        // split, so it has to go.
        band.editors[1]
            .remove_song_sections(&song.sections[..1])
            .unwrap();
        band.sync(1);
        play(&mut band.editors[1], None, 60 * BAR, 98);
        band.sync(1);
        let told = way.settle(&mut band);
        let notes = band.editors[0].project().performance(song.track).notes;
        let count = |key| notes.iter().filter(|note| note.key == key).count();
        assert_eq!((count(98), count(99)), (1, 1), "{late}");
        assert_eq!(told[0], [], "{late}");
    }
}

#[test]
fn a_recording_outlives_the_deletion_of_its_track_or_region() {
    for case in 0..3 {
        every_way(2, |band, way| {
            let ben = &mut band.editors[1];
            let (track, clip) = match case {
                0 => (ben.audio_track(), None),
                1 => some(region(ben, 1)),
                _ => some(region(ben, 0)),
            };
            way.part(band);
            let [anna, ben] = band.editors.as_mut_slice() else {
                unreachable!()
            };
            match clip {
                None => anna.delete_tracks(&[track]).unwrap(),
                Some(clip) => anna.delete_clips(&[clip]).unwrap(),
            }
            if case == 2 {
                let played = [note(0, BEAT, 99)];
                ben.group("Record", |e| {
                    e.record_midi(track, clip, 0, BAR, &played, &[])
                })
                .unwrap();
            } else {
                let new = NewTakes {
                    file: hash(9),
                    frames: 192_000,
                    bpm: ben.project().bpm(),
                    takes: vec![NewTake {
                        start: 0,
                        end: 2 * BAR,
                        frame: 0.0,
                    }],
                };
                ben.record_takes(track, &new, "Voice").unwrap();
            }
            let before = heard(ben, track);
            let told = way.settle(band);
            assert_eq!(outcomes(&told[1]), [Outcome::Recovered], "{told:?}");
            assert_eq!(heard(&band.editors[0], track), before);
        });
    }
}

#[test]
fn two_computers_of_one_person_respect_server_order() {
    every_way(2, |band, way| {
        band.editors[1] = Editor::with_session(person(0), 101 << 40, Clock::fixed(1_000_000));
        let song = song(&mut band.editors[0]);
        way.part(band);
        song.rearrange(&mut band.editors[0], 2);
        song.rearrange(&mut band.editors[1], 3);
        let expected = regions(&band.editors[way.order[0]]);
        let told = way.settle(band);
        assert_eq!(regions(&band.editors[0]), expected);
        assert!(told[way.order[0]].is_empty());
        let told = &told[way.order[1]];
        assert_eq!(outcomes(told), [Outcome::TakenBack]);
        assert!(told[0].text.starts_with("You did “"), "{}", told[0].text);
        let words = "” on another computer at the same moment as your “";
        assert!(told[0].text.contains(words), "{}", told[0].text);
        assert_eq!(taken_back(&band.editors[0]), 1);
    });
}

#[test]
fn a_second_computer_does_not_take_back_the_first_computers_edit() {
    let mut band = Band::new(3);
    band.editors[2] = Editor::with_session(person(0), 102 << 40, Clock::fixed(1_000_000));
    let song = song(&mut band.editors[0]);
    band.sync_all();
    song.rearrange(&mut band.editors[1], 2);
    song.rearrange(&mut band.editors[0], 3);
    // The second computer gets both without the decision of the first.
    band.sync(1);
    band.sync(0);
    let second = &mut band.editors[2];
    let missing = (1..)
        .zip(band.server.iter().cloned())
        .skip(second.seen() as usize);
    let mut missing: Vec<_> = missing.collect();
    missing.reverse();
    second.receive(missing).unwrap();
    assert!(second.settle_crossings().unwrap().is_empty());
    assert!(second.take_outgoing().is_empty());
}

#[test]
fn a_take_in_an_existing_midi_region_survives_track_deletion() {
    every_way(2, |band, way| {
        let song = song(&mut band.editors[0]);
        way.part(band);
        band.editors[0].delete_tracks(&[song.track]).unwrap();
        let ben = &mut band.editors[1];
        ben.record_midi(
            song.track,
            Some(song.clips[0]),
            BAR,
            2 * BAR,
            &[note(BAR, BEAT, 99)],
            &[],
        )
        .unwrap();
        let before = heard(ben, song.track);
        let told = way.settle(band);
        assert_eq!(outcomes(&told[1]), [Outcome::Recovered]);
        assert_eq!(heard(&band.editors[0], song.track), before);
    });
}

#[test]
fn a_lost_edit_is_not_reported_again_on_reopening() {
    let scratch = Scratch::new("lost-notice");
    let path = scratch.project();
    let mut band = Band::new(2);
    band.editors[1] = Editor::create(&path, person(1)).unwrap();
    let song = song(&mut band.editors[0]);
    band.sync_all();
    band.editors[0].delete_clips(&song.clips[..1]).unwrap();
    band.editors[1]
        .set_clip_gain(&song.clips[..1], -3.0)
        .unwrap();
    band.editors[1].add_marker(20 * BAR, "End").unwrap();
    let way = Way {
        order: vec![1, 0],
        late: 0,
    };
    let told = way.settle(&mut band);
    assert_eq!(outcomes(&told[1]), [Outcome::Lost]);
    band.editors[1] = editor(1);
    let mut ben = Editor::open(&path, person(1)).unwrap().0;
    assert!(ben.settle_crossings().unwrap().is_empty());
}

#[test]
fn a_later_unrelated_section_move_does_not_depend_on_a_cut() {
    let mut band = Band::new(2);
    let song = song(&mut band.editors[0]);
    let track = song.track;
    let far = band.editors[0]
        .add_midi_clip(track, 40 * BAR, 4 * BAR, "Far")
        .unwrap();
    band.sync_all();
    band.editors[0].split_clips(&[far], 41 * BAR).unwrap();
    band.editors[1].split_clips(&[far], 42 * BAR).unwrap();
    song.rearrange(&mut band.editors[1], 2);
    let expected = band.editors[1].project().song_sections().to_vec();
    let way = Way {
        order: vec![0, 1],
        late: 0,
    };
    let told = way.settle(&mut band);
    assert_eq!(band.editors[0].project().song_sections(), expected);
    assert!(told.iter().all(Vec::is_empty), "{told:?}");
    assert_eq!(regions(&band.editors[0]).len(), 7);
}

#[test]
fn an_immediately_acknowledged_edit_is_still_local_after_a_restart() {
    let scratch = Scratch::new("local-ack");
    let path = scratch.project();
    let mut band = Band::new(2);
    band.editors[1] = Editor::create(&path, person(1)).unwrap();
    let song = song(&mut band.editors[0]);
    band.sync_all();
    band.editors[0].delete_clips(&song.clips[..1]).unwrap();
    band.editors[1]
        .set_clip_gain(&song.clips[..1], -3.0)
        .unwrap();
    band.sync(0);
    let ben = &mut band.editors[1];
    let id = ben.take_outgoing().pop().unwrap().id;
    ben.acknowledged(id, band.server.len() as u64 + 1).unwrap();
    band.editors[1] = editor(1);
    let mut ben = Editor::open(&path, person(1)).unwrap().0;
    ben.receive([(band.server.len() as u64, band.server.pop().unwrap())])
        .unwrap();
    assert_eq!(outcomes(&ben.settle_crossings().unwrap()), [Outcome::Lost]);
}

#[test]
fn an_immediately_acknowledged_take_back_is_still_local_after_a_restart() {
    let scratch = Scratch::new("local-take-back");
    let path = scratch.project();
    let mut band = Band::new(2);
    band.editors[1] = Editor::create(&path, person(1)).unwrap();
    let song = song(&mut band.editors[0]);
    band.sync_all();
    song.rearrange(&mut band.editors[0], 2);
    song.rearrange(&mut band.editors[1], 1);
    band.sync(0);
    band.sync(1);
    band.sync(1);
    let ben = &mut band.editors[1];
    assert_eq!(
        outcomes(&ben.settle_crossings().unwrap()),
        [Outcome::TakenBack]
    );
    let back = ben.take_outgoing();
    assert_eq!(back.len(), 1);
    ben.acknowledged(back[0].id, band.server.len() as u64 + 1)
        .unwrap();
    band.editors[1] = editor(1);
    let ben = Editor::open(&path, person(1)).unwrap().0;
    assert!(!ben.history.step(back[0].id).unwrap().has_arrived);
}

#[test]
fn a_cut_is_made_again_even_if_a_section_move_also_loses() {
    let mut band = Band::new(2);
    let song = song(&mut band.editors[0]);
    let far = band.editors[0]
        .add_midi_clip(song.track, 40 * BAR, 4 * BAR, "Far")
        .unwrap();
    band.sync_all();
    for (i, e) in band.editors.iter_mut().enumerate() {
        song.rearrange(e, 2 + i);
        e.split_clips(&[far], (41 + i as Ticks) * BAR).unwrap();
    }
    let way = Way {
        order: vec![0, 1],
        late: 0,
    };
    let told = way.settle(&mut band);
    assert_eq!(regions(&band.editors[0]).len(), 7);
    assert_eq!(outcomes(&told[1]), [Outcome::TakenBack]);
    assert_eq!(told[1][0].changes.len(), 1);
}

#[test]
fn receiving_a_batch_of_deletions_without_local_edits_does_not_scan_the_song_per_edit() {
    use crate::project::CLIP_VISITS;
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let track = anna.audio_track();
    let mut clips = Vec::new();
    for i in 0..100 {
        clips.push(
            anna.add_recording(track, two_bars(1), i * 2 * BAR, 0, "Take")
                .unwrap(),
        );
    }
    band.sync_all();
    band.editors[1].settle_crossings().unwrap();
    for clip in &clips[..50] {
        band.editors[0].delete_clips(&[*clip]).unwrap();
    }
    band.sync_all();
    CLIP_VISITS.set(0);
    assert!(band.editors[1].settle_crossings().unwrap().is_empty());
    assert!(CLIP_VISITS.get() <= 100, "{} visits", CLIP_VISITS.get());
}

#[test]
fn building_on_one_of_two_cuts_does_not_keep_the_other_conflict() {
    let mut band = Band::new(2);
    let song = song(&mut band.editors[0]);
    band.sync_all();
    for (i, e) in band.editors.iter_mut().enumerate() {
        let by = (i as Ticks + 1) * BEAT;
        e.split_clips(&song.clips[..1], BAR + by).unwrap();
        let later = e.split_clips(&song.clips[1..2], 5 * BAR + by).unwrap();
        if i == 1 {
            e.set_clip_gain(&later, -3.0).unwrap();
        }
    }
    let way = Way {
        order: vec![0, 1],
        late: 0,
    };
    let told = way.settle(&mut band);
    assert_eq!(told[1][0].outcome, Outcome::Both);
    assert_eq!(told[1].len(), 1, "{told:?}");
    assert_eq!(taken_back(&band.editors[1]), 1);
    assert_eq!(
        &regions(&band.editors[0])[..3],
        &[
            (BAR, BAR + BEAT),
            (BAR + BEAT, BAR + 2 * BEAT),
            (BAR + 2 * BEAT, 3 * BAR)
        ]
    );
}

#[test]
#[ignore = "measures a large shared project on demand"]
fn crossing_timings() {
    use std::time::Instant;

    let scratch = Scratch::new("crossing-timing");
    let path = scratch.project();
    let mut anna = Editor::create(&path, person(0)).unwrap();
    let track = anna.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let mut clips = Vec::new();
    for i in 0..1000 {
        clips.push(anna.add_midi_clip(track, i * BAR, BAR, "Keys").unwrap());
    }
    while anna.history_len() < 50000 {
        let pan = if anna.history_len().is_multiple_of(2) {
            0.5
        } else {
            -0.5
        };
        anna.set_pan(track, pan).unwrap();
    }
    let mut ben = editor(1);
    let changes = anna.take_outgoing();
    for (n, change) in (1..).zip(&changes) {
        anna.acknowledged(change.id, n).unwrap();
    }
    ben.receive((1..).zip(changes)).unwrap();
    drop(anna);
    let start = Instant::now();
    let mut anna = Editor::open(&path, person(0)).unwrap().0;
    let opened = start.elapsed();
    anna.settle_crossings().unwrap();
    let settled = start.elapsed() - opened;
    let mut number = anna.seen();
    let mut send = |anna: &mut Editor, ben: &mut Editor| {
        let changes = ben.take_outgoing();
        let start = Instant::now();
        anna.receive(changes.into_iter().map(|c| {
            number += 1;
            (number, c)
        }))
        .unwrap();
        let received = start.elapsed();
        assert!(anna.settle_crossings().unwrap().is_empty());
        (received, start.elapsed() - received)
    };
    ben.split_clips(&clips[..1], BEAT).unwrap();
    let cut = send(&mut anna, &mut ben);
    for i in 0..200 {
        anna.set_pan(track, if i % 2 == 0 { -0.75 } else { 0.75 })
            .unwrap();
    }
    for clip in &clips[1..501] {
        ben.set_clip_gain(&[*clip], -3.).unwrap();
    }
    let offline = send(&mut anna, &mut ben);
    // And the same while Ben rearranges, so that each of hers has to be looked for.
    let mut add = |i| {
        ben.add_song_section(&format!("Part {i}"), 20 * BAR)
            .unwrap()
    };
    let sections: Vec<_> = (0..50).map(&mut add).collect();
    send(&mut anna, &mut ben);
    for (i, clip) in clips[501..801].iter().enumerate() {
        anna.set_clip_gain(&[*clip], -6.).unwrap();
        let (track, start) = (track, (501 + i as Ticks) * BAR + BEAT);
        let clip = *clip;
        anna.move_clips(&[ClipTarget { clip, track, start }])
            .unwrap();
        if i % 10 == 0 {
            ben.move_song_sections(&[sections[i / 10]], None).unwrap();
        }
    }
    let changes = ben.take_outgoing();
    let start = Instant::now();
    let first = anna.seen() + 1;
    anna.receive((first..).zip(changes)).unwrap();
    let received = start.elapsed();
    let told = anna.settle_crossings().unwrap().len();
    let around = (received, start.elapsed() - received, told);
    assert!(around.1.as_secs() < 2, "{around:?}");
    // And 30 moves of hers, which all have to go, because the server had one of his first.
    let first = anna.seen() + 1;
    let hers = anna.take_outgoing();
    for (n, change) in (first..).zip(&hers) {
        anna.acknowledged(change.id, n).unwrap();
    }
    ben.receive((first..).zip(hers)).unwrap();
    for section in &sections[..30] {
        anna.move_song_sections(&[*section], None).unwrap();
    }
    ben.move_song_sections(&sections[40..41], Some(sections[35]))
        .unwrap();
    let first = anna.seen() + 1;
    anna.receive((first..).zip(ben.take_outgoing())).unwrap();
    for (n, change) in (first + 1..).zip(anna.take_outgoing()) {
        anna.acknowledged(change.id, n).unwrap();
    }
    let start = Instant::now();
    let told = anna.settle_crossings().unwrap().len();
    let back = (start.elapsed(), told, taken_back(&anna));
    eprintln!(
        "Open {opened:?}, settle {settled:?}, one cut (receive, settle) {cut:?}, 200 vs 500 \
         {offline:?}, 300 vs 30 moves {around:?}, 30 moves go {back:?}"
    );
    assert!(back.0.as_secs() < 2, "{back:?}");
}

#[test]
fn an_agents_take_back_is_its_own_change() {
    let mut band = Band::new(2);
    let song = song(&mut band.editors[0]);
    band.sync_all();
    song.rearrange(&mut band.editors[0], 2);
    let ben = &mut band.editors[1];
    ben.set_agent(Some(Agent {
        name: "Band".into(),
        task: 42,
    }));
    song.rearrange(ben, 1);
    ben.set_agent(None);
    let way = Way {
        order: vec![0, 1],
        late: 0,
    };
    let told = way.settle(&mut band);
    assert_eq!(outcomes(&told[1]), [Outcome::TakenBack]);
    let back = band
        .server
        .iter()
        .find(|c| c.takes_back().is_some())
        .unwrap();
    assert!(band.editors[1].is_from_here(back));
    assert!(!band.editors[0].is_from_here(back));
}

#[test]
fn a_later_split_by_an_older_moss_is_reported_to_the_joiner() {
    let mut band = Band::new(3);
    let song = song(&mut band.editors[0]);
    band.sync_all();
    band.editors[0].join_clips(&song.clips[..2]).unwrap();
    band.editors[1]
        .split_clips(&song.clips[..1], 2 * BAR)
        .unwrap();
    band.sync(0);
    band.sync(1);
    band.server.last_mut().unwrap().forget_looking_after();
    for who in [0, 2] {
        band.sync(who);
        let told = band.editors[who].settle_crossings().unwrap();
        let expected = if who == 0 {
            vec![Outcome::Both]
        } else {
            vec![]
        };
        assert_eq!(outcomes(&told), expected);
        assert!(band.editors[who].take_outgoing().is_empty());
    }
}

#[test]
fn overlapping_rides_stand_or_go_as_one_write() {
    // Anna writes bars 2 to 4. The point behind her ride is where one at 4 begins.
    for (start, is_bent) in [2, 3, 4, 6].map(|bar| [(bar, false), (bar, true)]).concat() {
        every_way(2, |band, way| {
            let e = &mut band.editors[0];
            let track = e.audio_track();
            let bus = e.add_track(TrackKind::Bus, "Room", None).unwrap();
            let send = e.add_send(track, bus).unwrap();
            let lanes = [Automated::Volume(track), Automated::Level(send)];
            // Both rides cut one line then, and both bend what is left of it.
            let line = [(0, -40., 0.75), (10 * BAR, 0., 0.)];
            let line = line.map(|(tick, db, bend)| (tick, db, Bend::new(bend).unwrap()));
            for of in lanes.into_iter().filter(|_| is_bent) {
                e.add_course(of, &line).unwrap();
            }
            let before = lanes.map(|of| e.project().points(of));
            way.part(band);
            for (i, e) in band.editors.iter_mut().enumerate() {
                let a = [2, start][i] * BAR;
                let b = if i == 0 || start == 2 {
                    4 * BAR
                } else {
                    8 * BAR
                };
                e.group("Mix", |e| {
                    for of in lanes {
                        e.write_automation(
                            of,
                            a..b,
                            &[(a, [-20., 0.][i]), (b - 1, [-10., -5.][i])],
                            -7.,
                        )?;
                    }
                    Ok(())
                })
                .unwrap();
            }
            let winner = way.order[0];
            let expected = lanes.map(|of| band.editors[winner].project().points(of).to_vec());
            let told = way.settle(band);
            assert!(told[winner].is_empty(), "{told:?}");
            if start == 6 {
                assert!(told[1 - winner].is_empty());
                for of in lanes {
                    let curve = band.editors[0].project().curve(of).unwrap();
                    assert_eq!(curve.at((2 * BAR) as f64), -20.);
                    assert!(curve.at((6 * BAR) as f64).abs() < 1e-9);
                }
                return;
            }
            assert_eq!(told[1 - winner][0].outcome, Outcome::TakenBack);
            let text = &told[1 - winner][0].text;
            let place = format!("the volume of the track “Audio 1” around bar {}", start + 1);
            assert!(text.contains("All of yours"), "{text}");
            assert!(text.contains(&place), "{text}");
            for e in &band.editors {
                for (of, written) in lanes.into_iter().zip(&expected) {
                    assert_eq!(&e.project().points(of).to_vec(), written);
                }
            }
            band.editors[winner].undo(UndoScope::Edits).unwrap();
            let project = band.editors[winner].project();
            assert_eq!(lanes.map(|of| project.points(of)), before);
        });
    }
}

/// A region from bar 1 to 5 with a ride under it, and where both go: to bar 7.
fn region_with_a_ride(e: &mut Editor) -> (ClipTarget, Automated) {
    let (track, clip) = region(e, 0);
    e.move_clips(&[ClipTarget {
        clip,
        track,
        start: BAR,
    }])
    .unwrap();
    let of = Automated::Volume(track);
    let end = e.span(clip).1;
    e.add_points(of, &[(BAR, -12.), (BAR + BEAT, -3.), (end, -12.)])
        .unwrap();
    let start = 7 * BAR;
    (ClipTarget { clip, track, start }, of)
}

fn move_with_automation(e: &mut Editor, target: ClipTarget) {
    let mode = crate::DragMode::Overlap;
    e.drag_regions_with_automation(&[target], false, false, mode, &|_, _| None)
        .unwrap();
}

#[test]
fn a_ride_at_the_same_place_crosses_a_move_with_automation_whole() {
    // Under the old place, under the new one, and at neither.
    for (bar, fits) in [(1, false), (7, false), (13, true)] {
        every_way(2, |band, way| {
            let (target, of) = region_with_a_ride(&mut band.editors[0]);
            let from = band.editors[0].span(target.clip).0;
            way.part(band);
            move_with_automation(&mut band.editors[0], target);
            band.editors[1]
                .write_automation(
                    of,
                    bar * BAR..bar * BAR + BEAT,
                    &[(bar * BAR, -30.), (bar * BAR + BEAT - 1, -30.)],
                    0.,
                )
                .unwrap();
            let winner = way.order[0];
            let expected = band.editors[winner].project().points(of);
            let told = way.settle(band);
            assert!(told[winner].is_empty(), "{told:?}");
            if fits {
                assert!(told[1 - winner].is_empty(), "{told:?}");
            } else {
                assert_eq!(told[1 - winner][0].outcome, Outcome::TakenBack);
            }
            for e in &band.editors {
                let moved = fits || winner == 0;
                let start = if moved { target.start } else { from };
                assert_eq!(e.span(target.clip).0, start);
                if fits {
                    let curve = e.project().curve(of).unwrap();
                    assert_eq!(curve.at((7 * BAR + BEAT) as f64), -3.);
                    assert_eq!(curve.at((13 * BAR) as f64), -30.);
                } else {
                    assert_eq!(e.project().points(of), expected);
                }
            }
        });
    }
}

#[test]
fn two_moves_over_a_straight_line_leave_one_ride_with_the_region() {
    every_way(2, |band, way| {
        let e = &mut band.editors[0];
        let track = e.synth_track("Keys");
        let clip = e.add_midi_clip(track, 10, 10, "").unwrap();
        let of = Automated::Pan(track);
        e.add_points(of, &[(0, -1.), (15, 0.), (30, 1.), (80, 1.)])
            .unwrap();
        way.part(band);
        let starts = [40, 60];
        for (e, start) in band.editors.iter_mut().zip(starts) {
            move_with_automation(e, ClipTarget { clip, track, start });
        }
        let winner = way.order[0];
        let told = way.settle(band);
        for e in &band.editors {
            assert_eq!(e.span(clip).0, starts[winner]);
            let curve = e.project().curve(of).unwrap();
            assert_eq!(curve.at((starts[winner] + 5) as f64), 0.);
            assert_eq!(curve.at((starts[1 - winner] + 5) as f64), 1.);
        }
        assert!(told[winner].is_empty(), "{told:?}");
        assert_eq!(outcomes(&told[1 - winner]), [Outcome::TakenBack]);
    });
}

#[test]
fn a_value_changed_under_a_region_goes_along_with_its_move() {
    every_way(2, |band, way| {
        let (target, of) = region_with_a_ride(&mut band.editors[0]);
        let point = band.editors[0].project().points(of)[1];
        way.part(band);
        move_with_automation(&mut band.editors[0], target);
        band.editors[1]
            .change_points(
                of,
                &[crate::Point {
                    value: -6.,
                    ..point
                }],
                "Change Point",
            )
            .unwrap();
        let told = way.settle(band);
        assert!(told.iter().all(Vec::is_empty), "{told:?}");
        for e in &band.editors {
            let points = e.project().points(of);
            let moved = points.iter().find(|p| p.id == point.id).unwrap();
            assert_eq!((moved.tick, moved.value), (point.tick + 6 * BAR, -6.));
        }
    });
}

#[test]
fn what_is_held_cut_cleared_or_pasted_crosses_a_ride_like_another_one() {
    type Write = fn(&mut Editor, Automated) -> Result<(), EditError>;
    let writes: [(Ticks, Write); 4] = [
        // It is heard up to the next point, which is at bar 7.
        (6, |e, of| {
            let point = (3 * BAR, -12., Bend::STRAIGHT);
            e.write_lines(of, 3 * BAR..5 * BAR, &[point], -7., true)
        }),
        (3, |e, of| {
            e.delete_automation_range(of, BAR..4 * BAR, -7.).map(drop)
        }),
        (3, |e, of| e.delete_automation(&[of])),
        (3, |e, of| {
            e.add_points(of, &[(2 * BAR, -30.), (4 * BAR, -40.)])
                .map(drop)
        }),
    ];
    for (start, write) in writes {
        every_way(2, |band, way| {
            let of = Automated::Volume(band.editors[0].audio_track());
            let ride = |e: &mut Editor, bars: std::ops::Range<Ticks>, value| {
                let range = bars.start * BAR..bars.end * BAR;
                let points = [(range.start, value), (range.end - 1, value + 3.)];
                e.write_automation(of, range, &points, -7.)
            };
            ride(&mut band.editors[0], 1..7, -10.).unwrap();
            way.part(band);
            write(&mut band.editors[0], of).unwrap();
            ride(&mut band.editors[1], start..start + 2, -20.).unwrap();
            let [first, later] = [way.order[0], way.order[1]];
            let expected = band.editors[first].project().points(of).to_vec();
            let told = way.settle(band);
            assert!(told[first].is_empty(), "{told:?}");
            assert_eq!(told[later][0].outcome, Outcome::TakenBack);
            for e in &band.editors {
                assert_eq!(e.project().points(of).to_vec(), expected);
            }
        });
    }
}

#[test]
fn two_tempo_maps_never_interleave() {
    every_way(2, |band, way| {
        way.part(band);
        let point = |bar, bpm| (bar * BAR, crate::Bpm::new(bpm).unwrap(), None);
        band.editors[0]
            .write_tempo(&[point(1, 100.), point(5, 140.)])
            .unwrap();
        band.editors[1]
            .write_tempo(&[point(1, 90.), point(3, 80.), point(5, 70.)])
            .unwrap();
        let first = way.order[0];
        let expected = band.editors[first].project().tempo().clone();
        let told = way.settle(band);
        assert_eq!(told[1 - first][0].outcome, Outcome::TakenBack);
        for e in &band.editors {
            assert_eq!(e.project().tempo(), &expected);
        }
        band.editors[first].undo(UndoScope::Edits).unwrap();
    });
}

#[test]
fn one_print_replaces_the_source_even_when_the_agent_named_the_step() {
    every_way(2, |band, way| {
        let (track, clip) = region(&mut band.editors[0], 0);
        way.part(band);
        for e in &mut band.editors {
            e.set_agent(Some(Agent {
                name: "Desk".into(),
                task: 12,
            }));
            e.group("Mix", |e| {
                e.note_bounce_source(track);
                let print = e.add_track(TrackKind::Audio, "Print", Some(track))?;
                e.add_recording(print, two_bars(1), 0, 0, "Print")?;
                e.mute_clips(&[clip], true)
            })
            .unwrap();
            e.set_agent(None);
        }
        let told = way.settle(band);
        let lost = &told[way.order[1]][0];
        assert_eq!(lost.outcome, Outcome::TakenBack);
        assert_eq!(lost.author.agent.as_ref().unwrap().task, 12);
        for e in &band.editors {
            assert!(e.project().clip(clip).unwrap().muted);
            assert_eq!(e.project().clips().filter(|c| !c.muted).count(), 1);
        }
    });
}

#[test]
fn crossed_routes_report_the_loop_to_the_later_author() {
    for sends in [false, true] {
        every_way(2, |band, way| {
            let e = &mut band.editors[0];
            let buses = ["P", "Q"].map(|name| e.add_track(TrackKind::Bus, name, None).unwrap());
            way.part(band);
            for (i, e) in band.editors.iter_mut().enumerate() {
                if sends {
                    e.add_send(buses[i], buses[1 - i]).unwrap();
                } else {
                    e.set_output(&[buses[i]], buses[1 - i]).unwrap();
                }
            }
            let told = way.settle(band);
            let [a, b] = [way.order[0], way.order[1]];
            assert!(told[a].is_empty(), "{told:?}");
            assert_eq!(told[b][0].outcome, Outcome::TakenBack);
            assert!(told[b][0].text.contains("feedback"));
            for e in &band.editors {
                assert!(e.project().reaches(buses[a], buses[b]));
                assert!(!e.project().reaches(buses[b], buses[a]));
            }
        });
    }
}

// ---- parts of regions ------------------------------------------------------

/// A MIDI region and a recording over all of the song, and two regions behind it.
fn long_regions(e: &mut Editor, song: &Song) -> (TrackId, Vec<ClipId>) {
    let long = e.add_midi_clip(song.track, 0, 4 * PART, "Long").unwrap();
    let source = e.project().clip(long).unwrap().source;
    let notes: Vec<_> = (0..16).map(|i| note(i * BAR, BEAT, 20 + i as u8)).collect();
    e.add_notes(source, &notes).unwrap();
    let audio = e.audio_track();
    let mut new = two_bars(1);
    new.frames *= 8;
    let vocal = e.add_recording(audio, new, 0, 0, "Vocal").unwrap();
    let mut clips = vec![long, vocal];
    for (i, start) in [40 * BAR, 44 * BAR].into_iter().enumerate() {
        let clip = e.add_midi_clip(song.track, start, 4 * BAR, "Far").unwrap();
        let source = e.project().clip(clip).unwrap().source;
        let key = 40 + 4 * i as u8;
        let notes: Vec<_> = (0..4).map(|i| note(i * BAR, BEAT, key + i as u8)).collect();
        e.add_notes(source, &notes).unwrap();
        clips.push(clip);
    }
    (audio, clips)
}

type Act = fn(&mut Editor, &Song, &[ClipId]) -> Result<(), EditError>;

const CUTS: [Act; 4] = [
    |e, _, clips| e.split_clips(&clips[..2], 6 * BAR).map(drop),
    |e, s, _| e.clear_song_sections(&s.sections[2..3]),
    |e, s, _| e.remove_song_sections(&s.sections[2..3]),
    |e, s, _| e.move_song_sections(&s.sections[3..], Some(s.sections[0])),
];

/// Nobody can play it again, so it must not lie behind an edge or in a part that is gone.
#[test]
fn a_take_is_heard_also_if_somebody_cuts_its_region() {
    let file = [3; 32];
    for cut in CUTS {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            let (audio, clips) = long_regions(&mut band.editors[0], &song);
            way.part(band);
            let take = NewTakes {
                file: crate::FileHash(file),
                frames: 48_000,
                bpm: band.editors[0].project().bpm(),
                takes: vec![NewTake {
                    start: 9 * BAR,
                    end: 10 * BAR,
                    frame: 0.0,
                }],
            };
            let anna = &mut band.editors[0];
            anna.record_takes(audio, &take, "Take").unwrap();
            let notes = [note(9 * BAR, BEAT, 99)];
            let source = anna.project().clip(clips[0]).unwrap().source;
            anna.group("Record", |e| e.add_notes(source, &notes).map(drop))
                .unwrap();
            cut(&mut band.editors[1], &song, &clips).unwrap();
            way.settle(band);
            let project = band.editors[0].project();
            let spans = project.audio_spans(audio);
            let heard = spans.iter().filter(|s| s.file.0 == file);
            assert_eq!(heard.map(|s| s.frames).sum::<u64>(), 48_000);
            let notes = project.performance(song.track).notes;
            assert_eq!(notes.iter().filter(|n| n.key == 99).count(), 1);
        });
    }
}

/// Every note and part of a file that is played, and what each region looks like, in beats.
fn look(e: &Editor, tracks: [TrackId; 2]) -> Vec<String> {
    let project = e.project();
    let beats = |ticks: Ticks| ticks as f64 / BEAT as f64;
    let mut seen = Vec::new();
    for track in tracks {
        let notes = project.performance(track).notes;
        let notes = notes.iter().map(|n| (n.key, beats(n.start), beats(n.end)));
        seen.extend(notes.map(|note| format!("note {note:?}")));
        let spans = project.audio_spans(track);
        let spans = spans
            .iter()
            .map(|s| (beats(s.start), beats(s.end), s.first_frame));
        seen.extend(spans.map(|span| format!("sound {span:?}")));
        seen.extend(project.clips_on(track).map(|c| {
            let edges = (beats(c.start), beats(c.repeats_until));
            let looks = (c.gain_db, c.fade_in_ms, c.fade_out_ms, c.muted);
            format!("region {edges:?} {looks:?}")
        }));
    }
    seen.sort_unstable();
    seen
}

fn assert_looks_like(e: &Editor, tracks: [TrackId; 2], expected: &[String], why: &str) {
    let seen = look(e, tracks);
    let missing: Vec<_> = expected.iter().filter(|it| !seen.contains(it)).collect();
    let new: Vec<_> = seen.iter().filter(|it| !expected.contains(it)).collect();
    assert!(
        seen == expected,
        "{why}: missing {missing:#?}, instead {new:#?}"
    );
}

/// What comes during a recording is looked at after it. But the take has gone into the parts
/// that are there now, and is not an edit of the region as it was before the cut.
#[test]
fn a_take_during_which_somebody_cuts_its_region_changes_no_other_part() {
    for (n, cut) in CUTS.into_iter().enumerate() {
        for bar in [1, 5, 9, 13] {
            let mut band = Band::new(2);
            let song = song(&mut band.editors[0]);
            let (audio, clips) = long_regions(&mut band.editors[0], &song);
            band.sync_all();
            for editor in &mut band.editors {
                editor.settle_crossings().unwrap();
            }
            cut(&mut band.editors[1], &song, &clips).unwrap();
            band.sync(1);
            band.sync(0);
            let anna = &mut band.editors[0];
            let (start, end) = (bar * BAR, (bar + 2) * BAR);
            let take = NewTakes {
                file: crate::FileHash([3; 32]),
                frames: 2 * 96_000,
                bpm: anna.project().bpm(),
                takes: vec![NewTake {
                    start,
                    end,
                    frame: 0.0,
                }],
            };
            anna.record_takes(audio, &take, "Take").unwrap();
            let under = anna.project().clips_on(song.track);
            let under = under.filter(|clip| (clip.start..clip.end()).contains(&start));
            let into = under.last().map(|clip| clip.id);
            anna.record_midi(song.track, into, start, end, &[note(start, BAR, 99)], &[])
                .unwrap();
            let tracks = [song.track, audio];
            let expected = look(anna, tracks);
            let way = Way {
                order: vec![0, 1],
                late: 0,
            };
            way.settle(&mut band);
            assert_looks_like(&band.editors[0], tracks, &expected, &format!("{n} {bar}"));
        }
    }
}

/// Without this the trim, the fade or the new place is only there for the part that has
/// kept the name of the region, and the rest plays on top of the next region.
#[test]
fn what_is_done_to_a_region_is_done_to_all_its_parts_if_somebody_cuts_it() {
    let edits: [Act; 8] = [
        |e, _, clips| {
            e.trim_right(
                &clips[..2]
                    .iter()
                    .map(|c| (*c, 15 * BAR))
                    .collect::<Vec<_>>(),
            )
        },
        |e, _, clips| e.trim_left(&clips[..2].iter().map(|c| (*c, BAR)).collect::<Vec<_>>()),
        |e, _, clips| e.set_clip_fades(&clips[1..2], 10.0, 20.0),
        |e, _, clips| e.set_clip_gain(&clips[..2], -3.0),
        |e, _, clips| e.mute_clips(&clips[..2], true),
        |e, _, clips| e.loop_clips(&clips[3..], Loop::Until(56 * BAR)),
        |e, _, clips| {
            e.trim_right(&[(clips[0], 14 * BAR)])?;
            e.loop_clips(&clips[..1], Loop::Until(15 * BAR))
        },
        |e, _, clips| {
            e.trim_right(&[(clips[0], 15 * BAR)])?;
            e.set_clip_gain(&clips[..1], -3.0)?;
            e.trim_right(&[(clips[0], 14 * BAR)])
        },
    ];
    for (i, edit) in edits.into_iter().enumerate() {
        for (n, cut) in CUTS.into_iter().enumerate() {
            if i == 6 && n > 0 {
                // With the sections all passes of a loop are cut. Here only the last part of
                // the region is repeated.
                continue;
            }
            let mut alone = editor(0);
            let song = self::song(&mut alone);
            let (audio, clips) = long_regions(&mut alone, &song);
            edit(&mut alone, &song, &clips).unwrap();
            cut(&mut alone, &song, &clips).unwrap();
            let expected = look(&alone, [song.track, audio]);
            every_way(2, |band, way| {
                let song = self::song(&mut band.editors[0]);
                let (audio, clips) = long_regions(&mut band.editors[0], &song);
                way.part(band);
                edit(&mut band.editors[0], &song, &clips).unwrap();
                cut(&mut band.editors[1], &song, &clips).unwrap();
                let told = way.settle(band);
                let tracks = [song.track, audio];
                assert_looks_like(&band.editors[0], tracks, &expected, &format!("{i} {n}"));
                assert!(told.iter().all(Vec::is_empty), "{told:?}");
            });
        }
    }
}

/// A recording is tied to the timeline where its beginning was cut off, but whoever does
/// that does not say that it should stay there.
#[test]
fn a_recording_goes_where_somebody_drags_it_also_if_its_beginning_is_cut_off() {
    let drag: Act = |e, _, clips| {
        let track = e.add_track(TrackKind::Audio, "Other", None)?;
        let target = ClipTarget {
            clip: clips[1],
            track,
            start: 40 * BAR,
        };
        e.move_clips(&[target])
    };
    for (rearrange, bpm) in [(drag, 90.0), (CUTS[3], 120.0)] {
        every_way(2, |band, way| {
            let anna = &mut band.editors[0];
            let song = song(anna);
            let (_, clips) = long_regions(anna, &song);
            anna.set_bpm(Bpm::new(bpm).unwrap()).unwrap();
            way.part(band);
            let anna = &mut band.editors[0];
            anna.trim_left(&[(clips[1], BAR)]).unwrap();
            anna.trim_left(&[(clips[1], 2 * BAR)]).unwrap();
            rearrange(&mut band.editors[1], &song, &clips).unwrap();
            let there = band.editors[1].project().clip(clips[1]).unwrap().clone();
            let told = way.settle(band);
            let clip = band.editors[0].project().clip(clips[1]).unwrap();
            assert_eq!(clip.track, there.track);
            assert_eq!(clip.start, there.start + 2 * BAR);
            assert!(told.iter().all(Vec::is_empty), "{told:?}");
        });
    }
}

/// Ben and Carla cut a recording at the same place while Anna removes its section, and Carla also
/// trims her half. Where Ben's cut is taken back, the half that both have made loses the place that
/// Ben gave it. Carla's stays where she trimmed it, also if the section and the first half are gone.
#[test]
fn a_trimmed_half_stays_when_the_same_cut_of_somebody_else_is_taken_back() {
    every_way(3, |band, way| {
        let anna = &mut band.editors[0];
        let sections = ["Intro", "Verse", "Chorus"];
        let sections = sections.map(|name| anna.add_song_section(name, 2 * BAR).unwrap());
        let (_, clip) = region(anna, 1);
        way.part(band);
        band.editors[0]
            .remove_song_sections(&sections[..1])
            .unwrap();
        band.editors[1].split_clips(&[clip], BAR).unwrap();
        let carla = &mut band.editors[2];
        let half = carla.split_clips(&[clip], BAR).unwrap()[0];
        carla.trim_left(&[(half, BAR + BEAT)]).unwrap();
        way.settle(band);
        // Only if Anna is the first does her removal stay.
        let mut expected = vec![(0, BAR), (BAR + BEAT, 2 * BAR)];
        if way.order[0] == 0 {
            expected.remove(0);
        }
        for e in &band.editors {
            assert_eq!(regions(e), expected, "{:?} {}", way.order, way.late);
            assert_eq!(e.project().clip(half).unwrap().start, BAR + BEAT);
        }
    });
}

/// Ben, Carla and Dan cut a region at the same place, and Carla loops her half until a fixed time.
/// Dan has moved the region by a bar before. Ben's cut is taken back with his move of a section,
/// which crosses Anna's, and the end of the loop still goes along with what Dan has moved.
#[test]
fn a_loop_goes_along_when_the_same_cut_of_somebody_else_is_taken_back() {
    let mut band = Band::new(4);
    let [anna, ben, carla, dan] = [0, 1, 2, 3];
    let e = &mut band.editors[anna];
    let sections = ["Intro", "Verse", "Chorus", "Outro"];
    let [_, verse, chorus, outro] = sections.map(|name| e.add_song_section(name, 4 * BAR).unwrap());
    let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let clip = e.chords(track, 0, 2 * BAR);
    band.sync_all();
    for (who, e) in band.editors.iter_mut().enumerate() {
        e.settle_crossings().unwrap();
        e.set_clock_correction(1000 * who as i64);
    }
    band.editors[anna]
        .move_song_sections(&[chorus], Some(verse))
        .unwrap();
    band.sync(anna);
    band.sync(dan);
    band.editors[ben]
        .group("Cut and move", |e| {
            e.split_clips(&[clip], BAR)?;
            e.move_song_sections(&[outro], Some(verse))
        })
        .unwrap();
    let e = &mut band.editors[carla];
    let half = e.split_clips(&[clip], BAR).unwrap()[0];
    e.loop_clips(&[half], Loop::Until(4 * BAR)).unwrap();
    let e = &mut band.editors[dan];
    let start = BAR;
    e.move_clips(&[ClipTarget { clip, track, start }]).unwrap();
    e.split_clips(&[clip], 2 * BAR).unwrap();
    for who in [ben, carla, dan, ben] {
        band.sync(who);
    }
    assert!(!band.editors[ben].settle_crossings().unwrap().is_empty());
    band.sync(ben);
    for _ in 0..3 {
        for who in [carla, anna, ben, dan] {
            band.sync(who);
            band.editors[who].settle_crossings().unwrap();
        }
    }
    band.sync_all();
    let expected = [(BAR, 2 * BAR), (2 * BAR, 5 * BAR)];
    assert_eq!(regions(&band.editors[anna]), expected);
}

/// Without this one half goes with its section, and the other one stays in what is there
/// now. The same for music behind the last section, which goes along with the end.
#[test]
fn parts_and_joined_regions_go_along_with_their_section() {
    let cuts: [Act; 4] = [
        |e, s, _| e.split_clips(&s.clips[1..3], 6 * BAR).map(drop),
        |e, _, clips| e.split_clips(&clips[2..3], 41 * BAR).map(drop),
        |e, _, clips| e.join_clips(&clips[2..]).map(drop),
        // Twice, so that a part is a whole for the next one.
        |e, _, clips| {
            let half = e.split_clips(&clips[2..3], 41 * BAR)?;
            let half = e.split_clips(&half, 42 * BAR)?;
            e.join_clips(&[half[0], clips[3]]).map(drop)
        },
    ];
    let moves: [Act; 3] = [
        |e, s, _| e.move_song_sections(&s.sections[1..2], Some(s.sections[0])),
        |e, s, _| e.remove_song_sections(&s.sections[..1]),
        |e, s, _| {
            e.move_song_sections(&s.sections[1..2], None)?;
            e.remove_song_sections(&s.sections[..1])
        },
    ];
    let start = |e: &mut Editor| {
        let song = song(e);
        let source = e.project().clip(song.clips[2]).unwrap().source;
        e.add_notes(source, &[note(0, BEAT, 70)]).unwrap();
        let mut clips = vec![song.clips[0]; 2];
        let (_, long) = long_regions(e, &song);
        e.delete_clips(&long[..2]).unwrap();
        clips.extend(&long[2..]);
        (song, clips)
    };
    for (i, cut) in cuts.into_iter().enumerate() {
        for (n, rearrange) in moves.into_iter().enumerate() {
            let mut alone = editor(0);
            let (song, clips) = start(&mut alone);
            cut(&mut alone, &song, &clips).unwrap();
            rearrange(&mut alone, &song, &clips).unwrap();
            let expected = look(&alone, [song.track; 2]);
            every_way(2, |band, way| {
                let (song, clips) = start(&mut band.editors[0]);
                way.part(band);
                cut(&mut band.editors[0], &song, &clips).unwrap();
                rearrange(&mut band.editors[1], &song, &clips).unwrap();
                let told = way.settle(band);
                let tracks = [song.track; 2];
                assert_looks_like(&band.editors[0], tracks, &expected, &format!("{i} {n}"));
                assert!(told.iter().all(Vec::is_empty), "{told:?}");
            });
        }
    }
}

/// Ben moves the half along with his section. But Carla moves the region once more, and she
/// does not know of the half either.
#[test]
fn a_half_goes_along_with_everybody_who_moves_the_region() {
    for late in 0..3 {
        for order in [[0, 1, 2], [1, 0, 2], [2, 1, 0], [1, 2, 0]] {
            let mut band = Band::new(3);
            let song = song(&mut band.editors[0]);
            let way = Way {
                order: order.to_vec(),
                late,
            };
            way.part(&mut band);
            let s = &song.sections;
            band.editors[1]
                .move_song_sections(&s[1..2], Some(s[0]))
                .unwrap();
            band.sync(1);
            band.sync(2);
            assert!(band.editors[2].settle_crossings().unwrap().is_empty());
            band.editors[2].move_song_sections(&s[1..2], None).unwrap();
            band.editors[0]
                .split_clips(&song.clips[1..2], 6 * BAR)
                .unwrap();
            // Ben has the half before he hears of the second move.
            band.sync(0);
            band.sync(1);
            band.editors[1].settle_crossings().unwrap();
            way.settle(&mut band);
            let notes = band.editors[0].project().performance(song.track).notes;
            let of_verse = notes.iter().filter(|note| note.key == 61);
            let starts: Vec<_> = of_verse.map(|note| note.start).collect();
            assert_eq!(starts, [13 * BAR, 14 * BAR], "{order:?} {late}");
        }
    }
}

/// Sections that cut a region stand in the way of a cut of the same region. But the cut
/// can be made in what they have left of it, whoever was first.
#[test]
fn a_cut_is_made_again_where_the_music_is_now() {
    for cut in &CUTS[1..] {
        let mut band = Band::new(2);
        let song = song(&mut band.editors[0]);
        let (audio, clips) = long_regions(&mut band.editors[0], &song);
        band.sync_all();
        let mut alone = editor(2);
        alone
            .receive((1..).zip(band.server.iter().cloned()))
            .unwrap();
        CUTS[0](&mut alone, &song, &clips).unwrap();
        cut(&mut alone, &song, &clips).unwrap();

        cut(&mut band.editors[0], &song, &clips).unwrap();
        CUTS[0](&mut band.editors[1], &song, &clips).unwrap();
        let way = Way {
            order: vec![0, 1],
            late: 0,
        };
        let told = way.settle(&mut band);
        let tracks = [song.track, audio];
        assert_looks_like(&band.editors[0], tracks, &look(&alone, tracks), "cut");
        assert!(told.iter().all(Vec::is_empty), "{told:?}");
    }
}

/// The region shows a copy of the notes then, which was made before the new one.
#[test]
fn a_note_in_a_region_that_gets_a_copy_of_its_notes_is_not_lost_in_silence() {
    for undone in [false, true] {
        every_way(2, |band, way| {
            let song = song(&mut band.editors[0]);
            if undone {
                band.editors[1] = editor(1);
                band.sync_all();
                band.editors[1].make_independent(&song.clips[..1]).unwrap();
            }
            way.part(band);
            let clip = band.editors[0].project().clip(song.clips[0]).unwrap();
            let source = clip.source;
            band.editors[0]
                .add_notes(source, &[note(0, BEAT, 99)])
                .unwrap();
            match undone {
                true => drop(band.editors[1].undo(UndoScope::Edits).unwrap()),
                false => band.editors[1].make_independent(&song.clips[..1]).unwrap(),
            }
            let told = way.settle(band);
            assert_eq!(outcomes(&told[0]), [Outcome::Lost]);
            assert!(told[0][0].text.contains("a copy of the notes"), "{told:?}");
            assert!(told[1].is_empty(), "{told:?}");
        });
    }
}

/// An agent cuts 300 regions, and somebody else moves ten sections, both offline.
fn many_cuts_and_moves(cuts_across: bool, as_one: bool, order: [usize; 2]) -> [u128; 2] {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let (mut tracks, mut clips) = (Vec::new(), Vec::new());
    let sections: Vec<_> = (0..30)
        .map(|_| e.add_song_section("", PART).unwrap())
        .collect();
    for _ in 0..10 {
        let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
        for i in 0..30 {
            let into = if cuts_across { 2 * BAR } else { 0 };
            let clip = e.add_midi_clip(track, i * PART + into, PART, "").unwrap();
            let source = e.project().clip(clip).unwrap().source;
            let notes = [0, 1, 3].map(|bar| note(bar * BAR, BEAT, 60 + bar as u8));
            e.add_notes(source, &notes).unwrap();
            clips.push(clip);
        }
        tracks.push(track);
    }
    band.sync_all();
    let agent = &mut band.editors[0];
    agent.settle_crossings().unwrap();
    agent.set_agent(Some(Agent {
        name: "Codex".into(),
        task: 7,
    }));
    let cut = |e: &mut Editor, clip: ClipId| {
        let at = e.project().clip(clip).unwrap().start + BAR;
        e.split_clips(&[clip], at).map(drop)
    };
    match as_one {
        true => agent.group("Split All", |e| clips.iter().try_for_each(|c| cut(e, *c))),
        false => clips.iter().try_for_each(|c| cut(agent, *c)),
    }
    .unwrap();
    agent.set_agent(None);
    let ben = &mut band.editors[1];
    ben.settle_crossings().unwrap();
    for i in 0..10 {
        let before = sections[(i * 7 + 1) % 30];
        ben.move_song_sections(&[sections[i * 3]], Some(before))
            .unwrap();
    }
    let mut longest = [0; 2];
    for _ in 0..4 {
        for who in order {
            band.sync(who);
            let start = std::time::Instant::now();
            band.editors[who].settle_crossings().unwrap();
            longest[who] = longest[who].max(start.elapsed().as_millis());
        }
    }
    band.sync_all();
    let project = band.editors[0].project();
    let notes = tracks.iter().map(|t| project.performance(*t).notes.len());
    assert_eq!(notes.sum::<usize>(), 900);
    longest
}

#[test]
fn many_cuts_and_moved_sections_lose_and_double_no_note() {
    use crate::project::CLIP_VISITS;
    for across in [false, true] {
        for as_one in [false, true] {
            for order in [[0, 1], [1, 0]] {
                CLIP_VISITS.set(0);
                many_cuts_and_moves(across, as_one, order);
                // Looking at all regions for every cut would be many times as much.
                let visits = CLIP_VISITS.get();
                let case = format!("{across} {as_one} {order:?}: {visits} visits");
                assert!(visits < 250_000, "{case}");
            }
        }
    }
}

#[test]
#[ignore = "measures how long the window would stand, on demand"]
fn many_cuts_and_moved_sections_timings() {
    for across in [false, true] {
        for as_one in [false, true] {
            for order in [[0, 1], [1, 0]] {
                let [agent, ben] = many_cuts_and_moves(across, as_one, order);
                println!("{across} {as_one} {order:?}: {agent} ms, {ben} ms");
            }
        }
    }
}

/// Whoever makes the same part later starts it as it was cut off. That does not say that
/// what the other one has done to it since should be gone.
#[test]
fn work_on_a_part_is_there_also_if_somebody_else_has_made_the_same_one() {
    type Same = fn(&mut Editor, &[ClipId]) -> Vec<ClipId>;
    const SAME: [Same; 2] = [
        |e, clips| e.split_clips(&clips[..2], 6 * BAR).unwrap(),
        |e, clips| vec![e.join_clips(&clips[2..]).unwrap()],
    ];
    let edits: [fn(&mut Editor, &[ClipId]); 7] = [
        |e, parts| {
            let to = parts.iter().map(|id| {
                let clip = e.project().clip(*id).unwrap();
                ClipTarget {
                    clip: *id,
                    track: clip.track,
                    start: clip.start + 60 * BAR,
                }
            });
            e.move_clips(&to.collect::<Vec<_>>()).unwrap();
        },
        |e, parts| e.set_clip_gain(parts, -3.0).unwrap(),
        |e, parts| {
            let start = e.project().clip(parts[0]).unwrap().start;
            let to = parts.iter().map(|c| (*c, start + 3 * BAR));
            e.trim_right(&to.collect::<Vec<_>>()).unwrap();
        },
        |e, parts| {
            let start = e.project().clip(parts[0]).unwrap().start;
            let to = parts.iter().map(|c| (*c, start + BAR));
            e.trim_left(&to.collect::<Vec<_>>()).unwrap();
        },
        |e, parts| {
            let start = e.project().clip(parts[0]).unwrap().start;
            e.split_clips(parts, start + 2 * BAR).unwrap();
        },
        |e, parts| {
            e.set_clip_gain(parts, -3.0).unwrap();
            e.undo(UndoScope::Edits).unwrap();
        },
        // Then it is the part of the other one.
        |e, parts| {
            e.set_clip_gain(parts, -3.0).unwrap();
            e.undo(UndoScope::Edits).unwrap();
            e.undo(UndoScope::Edits).unwrap();
        },
    ];
    for (n, same) in SAME.into_iter().enumerate() {
        for (i, edit) in edits.into_iter().enumerate() {
            let mut alone = editor(0);
            let song = self::song(&mut alone);
            let (audio, clips) = long_regions(&mut alone, &song);
            let parts = same(&mut alone, &clips);
            if i < 6 {
                edit(&mut alone, &parts);
            }
            let expected = look(&alone, [song.track, audio]);
            every_way(2, |band, way| {
                let song = self::song(&mut band.editors[0]);
                let (audio, clips) = long_regions(&mut band.editors[0], &song);
                way.part(band);
                let parts = same(&mut band.editors[0], &clips);
                edit(&mut band.editors[0], &parts);
                same(&mut band.editors[1], &clips);
                let told = way.settle(band);
                let tracks = [song.track, audio];
                let e = &band.editors[0];
                if i == 6 {
                    // The undo can win, and then nobody has cut anything.
                    let plays = |look: &[String]| {
                        let look = look.iter().filter(|it| !it.starts_with("region"));
                        look.cloned().collect::<Vec<_>>()
                    };
                    assert_eq!(plays(&look(e, tracks)), plays(&expected), "{n}");
                    return;
                }
                assert_looks_like(e, tracks, &expected, &format!("{n} {i}"));
                // A join does not fit together with a cut of what it makes.
                let is_cut_again = (n, i) == (1, 4);
                assert!(is_cut_again || told.iter().all(Vec::is_empty), "{told:?}");
            });
        }
    }
}

/// What this process has needed, whatever else the computer does. Other tests in it count,
/// too, so `--test-threads=1` is needed.
fn cpu_time() -> std::time::Duration {
    unsafe extern "C" {
        // In the C library everywhere. It counts in microseconds on macOS and Linux.
        fn clock() -> std::ffi::c_ulong;
    }
    std::time::Duration::from_micros(unsafe { clock() } as u64)
}

/// A song for two with 64 tracks, 2,000 regions and 50,000 steps.
fn long_song() -> (Band, Vec<ClipId>) {
    let mut band = Band::new(2);
    let e = &mut band.editors[0];
    let sections = (0..4).map(|_| e.add_song_section("", 32 * BAR).unwrap());
    drop(sections.collect::<Vec<_>>());
    let mut clips = Vec::new();
    for _ in 0..64 {
        let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
        clips.extend((0..32).map(|i| e.chords(track, 4 * i * BAR, 4 * BAR)));
    }
    let mut rng = SplitMix64(5);
    while e.history_len() < 50_000 {
        let clip = clips[rng.below(clips.len() as u64) as usize];
        let name = e.history_len().to_string();
        e.rename_clips(&[clip], &name).unwrap();
    }
    band.sync_all();
    for e in &mut band.editors {
        e.settle_crossings().unwrap();
    }
    (band, clips)
}

#[test]
#[ignore = "measures how long the window would stand, on demand"]
fn recordings_in_deleted_regions_timings() {
    let (mut band, clips) = long_song();
    // Every time another region, so that the song stays as it is.
    let mut clips = clips.into_iter();
    let mut slowest = 0;
    for (takes, notes, later) in [
        (1, 1, 0),
        (1, 400, 0),
        (1, 400, 20),
        (1, 400, 100),
        (1, 1, 200),
        (1, 1, 600),
        (10, 40, 100),
    ] {
        let regions: Vec<_> = clips.by_ref().take(takes).collect();
        let anna = &mut band.editors[0];
        for region in &regions {
            let clip = anna.project().clip(*region).unwrap().clone();
            let end = clip.start + 4 * BAR;
            let keys = (0..notes as Ticks).map(|i| note(clip.start + i * 30, 20, 99));
            let keys: Vec<_> = keys.collect();
            anna.record_midi(clip.track, Some(*region), clip.start, end, &keys, &[])
                .unwrap();
        }
        let ben = &mut band.editors[1];
        ben.delete_clips(&regions).unwrap();
        // Both go on with other regions.
        for (i, clip) in clips.by_ref().take(later).enumerate() {
            let e = &mut band.editors[i % 2];
            match i % 3 {
                0 => e.delete_clips(&[clip]).unwrap(),
                1 => {
                    let end = e.project().clip(clip).unwrap().start + 2 * BAR;
                    e.trim_right(&[(clip, end)]).unwrap();
                }
                _ => {
                    let at = e.project().clip(clip).unwrap().start + BAR;
                    drop(e.split_clips(&[clip], at).unwrap());
                }
            }
        }
        band.sync(1);
        band.sync(0);
        let mut told = Vec::new();
        for who in [0, 1] {
            let start = cpu_time();
            told.extend(band.editors[who].settle_crossings().unwrap());
            let time = (cpu_time() - start).as_millis();
            println!("{takes} takes of {notes} notes, {later} later edits, {who}: {time} ms");
            slowest = slowest.max(time);
        }
        let is_back = |told: &&EditConflict| told.outcome == Outcome::Recovered;
        assert!(told.iter().any(|told| is_back(&told)), "{told:?}");
        band.sync_all();
    }
    assert!(slowest < 100, "{slowest} ms");
}

#[test]
#[ignore = "measures how long the window would stand, on demand"]
fn long_work_without_a_connection_timings() {
    // The parts of 64 come one by one with a slow connection. Otherwise the session collects
    // them. The last one is compared with everything, so it takes the longest.
    let mut too_slow = Vec::new();
    for (edits, at_once, limit) in [
        (200, 64, 100),
        (600, 64, 100),
        (1_000, 64, 300),
        (2_000, 64, 900),
        (2_000, 4_096, 900),
    ] {
        let (mut band, clips) = long_song();
        for i in 0..edits {
            for (who, e) in band.editors.iter_mut().enumerate() {
                let id = clips[(i * 13 + who * 3) % clips.len()];
                let clip = e.project().clip(id).cloned();
                match (i % 8, clip) {
                    (0, _) => {
                        let clips = e.project().clips().filter(|clip| clip.length > 2 * BAR);
                        let clips: Vec<_> = clips.map(|clip| (clip.id, clip.start)).collect();
                        let (id, start) = clips[(i + who) * 17 % clips.len()];
                        e.split_clips(&[id], start + BAR + i as Ticks).unwrap();
                    }
                    (1 | 2, Some(clip)) => {
                        let (track, start) = (clip.track, clip.start + 60);
                        let to = ClipTarget {
                            clip: id,
                            track,
                            start,
                        };
                        e.move_clips(&[to]).unwrap();
                    }
                    (3, _) => drop(e.undo(UndoScope::Edits).unwrap()),
                    (4, Some(_)) => e.delete_clips(&[id]).unwrap(),
                    _ => {
                        let track = e.project().clips().next().unwrap().track;
                        e.set_volume(track, (i % 300) as f64 / -10.0 - 3.0).unwrap();
                    }
                }
            }
        }
        // Ben comes first.
        let mut times = [Vec::new(), Vec::new()];
        let mut waiting = [Vec::new(), Vec::new()];
        loop {
            for (who, e) in band.editors.iter_mut().enumerate() {
                waiting[who].extend(e.take_outgoing());
            }
            let who = usize::from(!waiting[1].is_empty());
            if waiting[who].is_empty() {
                break;
            }
            let few = waiting[who].len().min(at_once);
            band.server.extend(waiting[who].drain(..few));
            for (e, times) in band.editors.iter_mut().zip(&mut times) {
                let seen = e.seen() as usize;
                let missed = (1..).zip(band.server.iter().cloned()).skip(seen);
                e.receive(missed).unwrap();
                let start = cpu_time();
                e.settle_crossings().unwrap();
                times.push((cpu_time() - start).as_millis());
            }
        }
        band.sync_all();
        for (who, times) in ["Anna", "Ben"].iter().zip(&mut times) {
            times.sort_unstable();
            let (slowest, middle) = (times[times.len() - 1], times[times.len() / 2]);
            let (sum, count): (u128, _) = (times.iter().sum(), times.len());
            println!(
                "{edits} edits each, {at_once} at once, {who}: slowest {slowest} ms, middle \
                 {middle} ms, {sum} ms in {count} ticks"
            );
            too_slow.extend((slowest > limit).then_some((edits, at_once, slowest)));
        }
    }
    assert!(too_slow.is_empty(), "{too_slow:?}");
}
