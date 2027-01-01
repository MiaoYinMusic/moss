//! Effects that only one person has, on tracks that everybody hears.

use crate::tests::playback::clip_with;
use crate::tests::*;
use crate::{
    Automated, Bpm, BuiltIn, ClipTarget, Fit, FlexMode, Loop, NewPrint, NewTake, NewTakes,
    NewVersion, Passage, PassageSound, PrintId, PrintJob, PrintRecipe, Printed, SAMPLE_RATE,
    SlotId, Tap,
};

const ANYTHING: fn(&Device) -> bool = |_| true;

fn equalizer() -> Device {
    Device::BuiltIn(BuiltIn {
        effect: 1,
        name: "Channel EQ".to_owned(),
    })
}

fn jobs(editor: &Editor) -> Vec<PrintJob> {
    let project = editor.project();
    project.print_jobs(editor.me(), ANYTHING, |_| true, |_, _| false)
}

/// Prints everything that this person should, into files with the number `file`,
/// each with a tail of one second.
fn print(editor: &mut Editor, file: u8) -> usize {
    let jobs = jobs(editor);
    for job in &jobs {
        publish(editor, job, file);
    }
    check(editor);
    jobs.len()
}

fn publish(editor: &mut Editor, job: &PrintJob, file: u8) {
    let bpm = editor.project().bpm();
    let length = (job.passage.end - job.passage.start) as f64;
    let new = NewPrint {
        job: job.clone(),
        file: hash(file),
        gain: 1.0,
        bpm,
        frames: (length * bpm.samples_per_tick(SAMPLE_RATE) + SAMPLE_RATE) as u64,
    };
    editor.publish_print(&new).unwrap();
}

/// The numbers of the files that the passages of a track play behind its last
/// segment. 0 is none.
fn exact(editor: &Editor, track: TrackId) -> Vec<u8> {
    let project = editor.project();
    let segments = project.segments(track);
    let last = segments.last().expect("somebody's effects");
    let file = |passage: &Passage| {
        let print = project.exact_print(passage, last);
        print.map_or(0, |print| print.file.0[0])
    };
    project.passages(track).iter().map(file).collect()
}

/// What stands in for the only passage of a track, if my own plug-ins must fit.
fn older(editor: &Editor, track: TrackId) -> Option<Vec<Printed>> {
    let project = editor.project();
    let segments = project.segments(track);
    let passages = project.passages(track);
    let [passage] = &passages[..] else {
        panic!("{passages:?}")
    };
    let is_mine = |slot: SlotId| {
        let slot = project.slot(slot).unwrap();
        slot.owner.is_none_or(|owner| owner == editor.me())
    };
    project.older_print(passage, segments.last()?, is_mine, |_| true)
}

/// Anna has recorded two bars, and Ben has put his compressor behind them.
fn duet() -> (Band, TrackId, ClipId, SlotId) {
    let mut band = Band::new(2);
    let track = band.editors[0].audio_track();
    let clip = band.editors[0].add_recording(track, two_bars(1), BAR, 0, "Voice");
    let clip = clip.unwrap();
    band.sync_all();
    let slot = band.editors[1].add_slot(track, plugin("Comp", false), None, Some(hash(50)));
    let slot = slot.unwrap();
    band.sync_all();
    (band, track, clip, slot)
}

#[test]
fn the_owner_of_an_effect_prints_the_recordings_of_others() {
    let (mut band, track, clip, slot) = duet();
    assert_eq!(jobs(&band.editors[0]), [], "it belongs to Ben");
    let todo = jobs(&band.editors[1]);
    assert_eq!(todo.len(), 1);
    assert_eq!((todo[0].passage.start, todo[0].passage.end), (BAR, 3 * BAR));
    assert_eq!(todo[0].passage.clips, [clip]);
    assert_eq!(
        (&*todo[0].segment.through, todo[0].input),
        (&[slot][..], None)
    );
    assert_eq!(print(&mut band.editors[1], 100), 1);
    assert_eq!(print(&mut band.editors[1], 101), 0, "nothing left to do");
    band.sync_all();
    for editor in &band.editors {
        assert_eq!(exact(editor, track), [100]);
    }
    // He is away, and Anna has the same plug-in.
    band.editors[0].set_clip_gain(&[clip], -6.0).unwrap();
    let ben = band.editors[1].me();
    let project = band.editors[0].project();
    let me = band.editors[0].me();
    assert_eq!(
        project
            .print_jobs(me, ANYTHING, |it| it != ben, |_, _| false)
            .len(),
        1
    );
    assert!(
        project
            .print_jobs(me, |_| false, |it| it != ben, |_, _| false)
            .is_empty()
    );
}

#[test]
fn what_sounds_the_same_is_printed_once() {
    let (mut band, track, clip, slot) = duet();
    let ben = &mut band.editors[1];
    print(ben, 100);
    let at = |start| ClipTarget { clip, track, start };
    ben.move_clips(&[at(5 * BAR)]).unwrap();
    assert_eq!(exact(ben, track), [100], "by whole bars");
    ben.copy_clips(&[at(8 * BAR)], false).unwrap();
    assert_eq!(exact(ben, track), [100, 100]);
    ben.loop_clips(&[clip], Loop::Until(10 * BAR)).unwrap();
    assert_eq!(
        exact(ben, track),
        [100, 0, 100],
        "the second pass is cut off"
    );
    ben.undo(crate::UndoScope::Edits).unwrap();
    ben.undo(crate::UndoScope::Edits).unwrap();
    ben.split_clips(&[clip], 6 * BAR).unwrap();
    assert_eq!(exact(ben, track), [100], "nobody hears the cut");
    ben.set_volume(track, -6.0).unwrap();
    ben.set_pan(track, 0.5).unwrap();
    assert_eq!(exact(ben, track), [100], "the fader comes later");

    ben.move_clips(&[at(5 * BAR + BEAT)]).unwrap();
    assert_eq!(exact(ben, track)[0], 0, "an echo may follow the beats");
    ben.undo(crate::UndoScope::Edits).unwrap();
    assert_eq!(exact(ben, track), [100]);
    ben.set_slot_state(slot, hash(51)).unwrap();
    assert_eq!(exact(ben, track), [0]);
    ben.set_slot_state(slot, hash(50)).unwrap();
    assert_eq!(exact(ben, track), [100]);
    ben.set_bpm(Bpm::new(90.0).unwrap()).unwrap();
    assert!(exact(ben, track).iter().all(|file| *file == 0));
}

#[test]
fn a_print_reaches_the_copy_and_what_it_feeds_when_the_original_effect_is_gone() {
    let (mut band, track, clip, slot) = duet();
    let ben = &mut band.editors[1];
    let job = jobs(ben).remove(0);
    let copy = ben.duplicate_track(track, ANYTHING).unwrap();
    let empty = ben.duplicate_track(track, ANYTHING).unwrap();
    let target = ClipTarget {
        clip,
        track: copy,
        start: BAR,
    };
    ben.copy_clips(&[target], false).unwrap();
    let bus = ben.add_track(TrackKind::Bus, "", None).unwrap();
    ben.set_output(&[copy], bus).unwrap();
    let listener = ben.audio_track();
    let compressor = ben
        .add_slot(listener, built_in(2, "Compressor"), None, None)
        .unwrap();
    ben.set_side_chain(&[compressor], Some(bus)).unwrap();
    band.sync_all();

    let anna = &mut band.editors[0];
    anna.remove_slot(slot).unwrap();
    anna.take_dirty();
    publish(&mut band.editors[1], &job, 100);
    band.sync_all();
    let anna = &mut band.editors[0];
    assert_eq!(exact(anna, copy), [100]);
    let dirty = anna.take_dirty();
    assert!(
        [copy, bus, listener]
            .iter()
            .all(|id| dirty.tracks.contains(id))
    );
    assert!(!dirty.tracks.contains(&track));
    assert!(!dirty.tracks.contains(&empty));
}

#[test]
fn a_bypassed_effect_needs_no_print_and_muted_regions_neither() {
    let (mut band, track, clip, slot) = duet();
    let ben = &mut band.editors[1];
    ben.mute_clips(&[clip], true).unwrap();
    assert!(jobs(ben).is_empty());
    ben.mute_clips(&[clip], false).unwrap();
    ben.bypass_slot(slot, true).unwrap();
    assert!(jobs(ben).is_empty());
    assert!(ben.project().segments(track).is_empty());
    // One's own effects of Moss run everywhere.
    ben.add_slot(track, equalizer(), None, None).unwrap();
    assert!(ben.project().segments(track).is_empty());
}

#[test]
fn each_owner_works_on_the_print_before() {
    let (mut band, track, _, comp) = duet();
    let anna = &mut band.editors[0];
    let eq = anna.add_slot(track, equalizer(), None, None).unwrap();
    let tape = plugin("Tape", false);
    let tape = anna.add_slot(track, tape, None, None).unwrap();
    anna.add_slot(track, equalizer(), None, None).unwrap();
    band.sync_all();
    let segments = band.editors[0].project().segments(track);
    let through: Vec<_> = segments.iter().map(|s| (&*s.through, s.before)).collect();
    assert_eq!(through, [(&[comp][..], 0), (&[comp, eq, tape][..], 1)]);
    assert!(jobs(&band.editors[0]).is_empty(), "Ben comes first");
    assert_eq!(print(&mut band.editors[1], 100), 1);
    band.sync_all();
    let job = &jobs(&band.editors[0])[0];
    let input = band.editors[0].project().print(job.input.unwrap()).unwrap();
    assert_eq!(input.file, hash(100));
    assert_eq!(print(&mut band.editors[0], 101), 1);
    band.sync_all();
    assert_eq!(exact(&band.editors[1], track), [101]);
    // A knob in the second segment does not concern the first.
    band.editors[1].turn_knobs(eq, &[(3, Some(1.5))]).unwrap();
    assert!(jobs(&band.editors[1]).is_empty());
    band.sync_all();
    assert_eq!(jobs(&band.editors[0]).len(), 1);
}

#[test]
fn four_owners_hash_the_synth_only_once_each_way_per_passage() {
    use crate::playback::track_renders::EFFECT_HASH_RUNS;

    for owners in [4, 1] {
        let mut band = Band::new(owners);
        let anna = &mut band.editors[0];
        let track = anna.add_track(TrackKind::Instrument, "", None).unwrap();
        let synth = Device::Instrument {
            number: 0,
            name: "Synth".into(),
        };
        let synth = anna.add_slot(track, synth, None, None).unwrap();
        anna.chords(track, BAR, BAR);
        for knob in 2000..2020 {
            anna.add_points(Automated::Knob(synth, knob), &[(0, 0.2), (3 * BAR, 0.8)])
                .unwrap();
        }
        band.sync_all();
        for index in 0..4 {
            band.editors[index % owners]
                .add_slot(track, plugin("Echo", false), None, None)
                .unwrap();
            band.sync_all();
        }
        let look = |editor: &Editor, file: u8| {
            EFFECT_HASH_RUNS.set(Some((synth, 0)));
            let found = exact(editor, track);
            let (_, count) = EFFECT_HASH_RUNS.replace(None).unwrap();
            assert_eq!(found, [file]);
            count
        };
        let look_while_files_are_missing = |editor: &Editor, file: u8| {
            let project = editor.project();
            let segments = project.segments(track);
            assert_eq!(segments.len(), owners);
            let passages = project.passages(track);
            let mut prints = project.prints_for(&passages[0]);
            EFFECT_HASH_RUNS.set(Some((synth, 0)));
            for (index, segment) in segments.iter().rev().enumerate() {
                let exact = prints.exact(segment);
                if index == 0 {
                    assert_eq!(exact.map_or(0, |print| print.file.0[0]), file);
                }
                assert!(prints.older(segment, |_| true, |_| false).is_none());
                assert!(prints.older(segment, |_| true, |_| false).is_none());
                let older = prints.older(segment, |_| true, |_| exact.is_none());
                assert!(older.is_none());
                let available = |file| exact.is_some_and(|print| print.file == file);
                let older = prints.older(segment, |_| true, available);
                assert_eq!(
                    older
                        .as_ref()
                        .and_then(|parts| parts.first())
                        .map(|part| part.file),
                    exact.map(|print| print.file)
                );
            }
            let (_, count) = EFFECT_HASH_RUNS.replace(None).unwrap();
            count
        };
        let missing = look(&band.editors[0], 0);
        let looking_while_missing = look_while_files_are_missing(&band.editors[0], 0);
        for index in 0..owners - 1 {
            assert_eq!(print(&mut band.editors[index], 100 + index as u8), 1);
            band.sync_all();
        }
        let last = &mut band.editors[owners - 1];
        EFFECT_HASH_RUNS.set(Some((synth, 0)));
        let todo = jobs(last);
        let (_, planning) = EFFECT_HASH_RUNS.replace(None).unwrap();
        assert_eq!(todo.len(), 1);
        publish(last, &todo[0], 110);
        assert_eq!(
            [
                missing,
                looking_while_missing,
                planning,
                look(last, 110),
                look_while_files_are_missing(last, 110),
            ],
            [2; 5],
            "{owners} owners"
        );
    }
}

#[test]
fn the_next_owner_keeps_using_an_older_print_until_it_is_replaced() {
    let (mut band, track, _, comp) = duet();
    let ben = &mut band.editors[1];
    let end = ben.project().passages(track)[0].end;
    ben.add_points(
        Automated::Parameter(comp, 1),
        &[(end, 0.), (end + BEAT, 1.)],
    )
    .unwrap();
    let current = jobs(ben).remove(0);
    let old = ben.project().print_of_0_2_13(&current);
    assert_eq!(old.key.recipe, current.key.recipe);
    assert_ne!(old.key.effects, current.key.effects);
    publish(ben, &old, 100);
    band.sync_all();
    band.editors[0]
        .add_slot(track, plugin("Tape", false), None, None)
        .unwrap();
    band.sync_all();

    let input =
        |editor: &Editor, job: &PrintJob| editor.project().print(job.input.unwrap()).unwrap().file;
    let anna = &mut band.editors[0];
    let follows_old = jobs(anna).remove(0);
    assert_eq!(input(anna, &follows_old), hash(100));
    publish(anna, &follows_old, 101);
    assert_eq!(exact(anna, track), [0]);
    assert!(jobs(anna).is_empty());

    publish(&mut band.editors[1], &current, 102);
    band.sync_all();
    let anna = &mut band.editors[0];
    let follows_current = jobs(anna).remove(0);
    assert_eq!(input(anna, &follows_current), hash(102));
    assert_eq!(follows_current.key.recipe, follows_old.key.recipe);
    assert_ne!(follows_current.recipe, follows_old.recipe);
    publish(anna, &follows_current, 103);
    assert_eq!(exact(anna, track), [103]);
}

#[test]
fn a_trimmed_region_plays_a_part_of_the_older_print() {
    let (mut band, track, clip, slot) = duet();
    print(&mut band.editors[1], 100);
    band.sync_all();
    let anna = &mut band.editors[0];
    let whole = older(anna, track).unwrap();
    let frames = 192_000 + 48_000;
    assert_eq!(
        (whole[0].first_frame, whole[0].last_frame),
        (0, Some(frames))
    );

    anna.set_clip_gain(&[clip], -20.0).unwrap();
    anna.trim_left(&[(clip, 2 * BAR)]).unwrap();
    assert_eq!(exact(anna, track), [0]);
    let part = older(anna, track).unwrap();
    assert_eq!(part.len(), 1);
    assert_eq!((part[0].start, part[0].end), (2 * BAR, 3 * BAR));
    assert_eq!(
        (part[0].first_frame, part[0].last_frame),
        (96_000, Some(frames))
    );
    assert!((part[0].gain - 0.1).abs() < 1e-9);

    anna.trim_right(&[(clip, 2 * BAR + BEAT)]).unwrap();
    assert_eq!(older(anna, track).unwrap()[0].last_frame, None, "no tail");
    anna.set_clip_fades(&[clip], 10.0, 20.0).unwrap();
    let part = &older(anna, track).unwrap()[0];
    assert_eq!((part.fade_in_ms, part.fade_out_ms), (10.0, 20.0));
    band.sync_all();
    print(&mut band.editors[1], 101);
    band.sync_all();

    // What is faded out in the file cannot come back.
    let anna = &mut band.editors[0];
    let part = &older(anna, track).unwrap()[0];
    assert_eq!(part.file, hash(101));
    assert_eq!(
        (part.fade_in_ms, part.fade_out_ms),
        (0.0, 0.0),
        "it has them"
    );
    anna.set_clip_fades(&[clip], 0.0, 0.0).unwrap();
    assert_eq!(older(anna, track).unwrap()[0].file, hash(100));

    // Other settings of Ben may be late, but he himself hears his own.
    band.editors[1].set_slot_state(slot, hash(60)).unwrap();
    band.sync_all();
    assert!(older(&band.editors[0], track).is_some());
    assert!(older(&band.editors[1], track).is_none());
}

#[test]
fn my_own_effects_in_front_are_never_heard_with_old_settings() {
    let (mut band, track, ..) = duet();
    let anna = &mut band.editors[0];
    let eq = anna.add_slot(track, equalizer(), Some(0), None).unwrap();
    band.sync_all();
    print(&mut band.editors[1], 100);
    band.sync_all();
    let anna = &mut band.editors[0];
    assert_eq!(exact(anna, track), [100]);
    anna.turn_knobs(eq, &[(0, Some(1.0))]).unwrap();
    assert_eq!(exact(anna, track), [0]);
    assert_eq!(older(anna, track), None);
}

#[test]
fn a_moving_knob_belongs_to_its_place_in_the_song() {
    let (mut band, track, clip, slot) = duet();
    let ben = &mut band.editors[1];
    let drive = Automated::Parameter(slot, 7);
    ben.add_points(drive, &[(0, 0.5)]).unwrap();
    print(ben, 100);
    let target = ClipTarget {
        clip,
        track,
        start: 5 * BAR,
    };
    ben.move_clips(&[target]).unwrap();
    assert_eq!(exact(ben, track), [100], "it does not move");
    ben.add_points(drive, &[(6 * BAR, 1.0)]).unwrap();
    assert_eq!(exact(ben, track), [0]);
    print(ben, 101);
    ben.ignore_automation(&[track], true).unwrap();
    assert_eq!(exact(ben, track), [0], "as if there were no curve");
    ben.ignore_automation(&[track], false).unwrap();
    assert_eq!(exact(ben, track), [101]);
    let far = [(20 * BAR, 0.0)];
    ben.add_points(drive, &far).unwrap();
    assert_eq!(exact(ben, track), [0], "it begins to fall after the region");
}

/// Automation that goes along with a region jumps where the region ends.
#[test]
fn a_print_knows_the_value_before_a_jump_at_its_end() {
    let (mut band, track, clip, slot) = duet();
    let ben = &mut band.editors[1];
    let end = ben.span(clip).1;
    let drive = Automated::Parameter(slot, 7);
    ben.add_points(drive, &[(BAR, 0.2), (end, 0.8), (end, 0.1)])
        .unwrap();
    print(ben, 100);
    assert_eq!(exact(ben, track), [100]);
    let mut rise = ben.project().points(drive)[1];
    rise.value = 0.5;
    ben.change_points(drive, &[rise], "Change Point").unwrap();
    assert_eq!(exact(ben, track), [0]);
}

#[test]
fn a_comp_is_printed_in_one_go() {
    let (mut band, track, ..) = duet();
    let take = |start, end, frame| NewTake { start, end, frame };
    let new = NewTakes {
        file: hash(2),
        bpm: Bpm::default(),
        takes: vec![
            take(5 * BAR, 7 * BAR, 0.0),
            take(6 * BAR, 7 * BAR, 192_000.0),
        ],
        frames: 400_000,
    };
    let ben = &mut band.editors[1];
    ben.record_takes(track, &new, "Voice").unwrap();
    let passages = ben.project().passages(track);
    let pieces: Vec<_> = (passages.iter())
        .map(|passage| match &passage.sound {
            PassageSound::Audio(spans) => (passage.start / BAR, passage.end / BAR, spans.len()),
            PassageSound::Notes { .. } | PassageSound::Live { .. } => panic!(),
        })
        .collect();
    assert!(pieces.iter().all(|(start, end, _)| end > start));
    assert_eq!(pieces.iter().map(|it| it.2).sum::<usize>(), {
        ben.project().audio_spans(track).len()
    });
    let todo = jobs(ben).len();
    assert_eq!(print(ben, 100), todo);
    assert!(exact(ben, track).iter().all(|file| *file == 100));
}

#[test]
fn an_effect_of_somebody_else_behind_an_instrument_works_on_its_file() {
    let mut band = Band::new(2);
    let track = band.editors[0].synth_track("Serum");
    let clip = band.editors[0].chords(track, BAR, 2 * BAR);
    band.sync_all();
    let comp = plugin("Comp", false);
    band.editors[1].add_slot(track, comp, None, None).unwrap();
    assert!(jobs(&band.editors[1]).is_empty(), "there is no file yet");
    band.sync_all();
    assert!(band.editors[0].project().segments(track).len() == 1);
    band.editors[0].render(clip).unwrap();
    band.sync_all();
    let todo = jobs(&band.editors[1]);
    assert_eq!(todo.len(), 1);
    assert!(matches!(
        todo[0].passage.sound,
        PassageSound::Notes {
            fit: Fit::Exact,
            ..
        }
    ));
    print(&mut band.editors[1], 100);
    band.sync_all();
    assert_eq!(exact(&band.editors[0], track), [100]);

    // While Anna's computer renders new notes, Ben's does not work on the old ones.
    let source = band.editors[0].project().clip(clip).unwrap().source;
    band.editors[0]
        .add_notes(source, &[note(0, BEAT, 90)])
        .unwrap();
    band.sync_all();
    assert_eq!(exact(&band.editors[0], track), [100], "of the old notes");
    let passage = &band.editors[0].project().passages(track)[0];
    assert!(matches!(
        passage.sound,
        PassageSound::Notes {
            fit: Fit::Outdated,
            ..
        }
    ));
    assert!(jobs(&band.editors[1]).is_empty());
}

fn effects_behind_notes() -> (Band, TrackId, ClipId, NewVersion) {
    let mut band = Band::new(3);
    let anna = &mut band.editors[0];
    let track = anna.synth_track("Serum");
    let clip = anna.chords(track, BAR, BAR);
    let project = anna.project();
    let note_job = project.render_job(project.clip(clip).unwrap()).unwrap();
    let version = NewVersion {
        source: note_job.source,
        is_cut: false,
        slots: note_job.slots,
        recipe: note_job.recipe,
        file: hash(1),
        gain: 1.0,
        bpm: project.bpm(),
        beat_zero: 0,
        frames: 96_000,
        length: note_job.length,
    };
    band.sync_all();
    band.editors[1]
        .add_slot(track, plugin("Comp", false), None, None)
        .unwrap();
    band.sync_all();
    band.editors[2]
        .add_slot(track, plugin("Tape", false), None, None)
        .unwrap();
    band.sync_all();
    (band, track, clip, version)
}

#[test]
fn a_new_file_of_the_same_notes_goes_through_each_effect_owner_once() {
    let (mut band, track, clip, mut version) = effects_behind_notes();
    let first = band.editors[0].publish_version(version.clone()).unwrap();
    band.sync_all();
    let first_job = jobs(&band.editors[1]).remove(0);
    publish(&mut band.editors[1], &first_job, 100);
    band.sync_all();
    assert_eq!(print(&mut band.editors[2], 101), 1);
    band.sync_all();
    assert!(band.editors.iter().all(|e| jobs(e).is_empty()));

    let anna = &mut band.editors[0];
    let target = |start| ClipTarget { clip, track, start };
    let pinned = anna.copy_clips(&[target(0)], true).unwrap()[0];
    anna.pin_version(pinned, Some(first)).unwrap();
    anna.copy_clips(&[target(2 * BAR)], true).unwrap();
    let same_file = anna.publish_version(version.clone()).unwrap();
    assert_ne!(same_file, first);
    band.sync_all();
    assert!(band.editors.iter().all(|e| jobs(e).is_empty()));

    version.file = hash(2);
    let replacement = band.editors[0].publish_version(version).unwrap();
    band.sync_all();
    assert!(jobs(&band.editors[0]).is_empty());
    let todo = jobs(&band.editors[1]);
    let [job] = &todo[..] else {
        panic!("{todo:?}");
    };
    assert_eq!(job.recipe, first_job.recipe);
    assert_eq!(job.passage.clips, [clip]);
    assert!(matches!(
        job.passage.sound,
        PassageSound::Notes { version, .. } if version == replacement
    ));
    assert!(jobs(&band.editors[2]).is_empty(), "Carla waits for Ben");
    assert_eq!(exact(&band.editors[0], track), [101; 3]);

    publish(&mut band.editors[1], job, 102);
    band.sync_all();
    let carla = &mut band.editors[2];
    let todo = jobs(carla);
    let [job] = &todo[..] else {
        panic!("{todo:?}");
    };
    let input = carla.project().print(job.input.unwrap()).unwrap();
    assert_eq!(input.file, hash(102));
    publish(carla, job, 103);
    band.sync_all();
    for editor in &band.editors {
        assert_eq!(exact(editor, track), [101, 103, 103]);
        assert!(jobs(editor).is_empty());
    }

    let anna = &mut band.editors[0];
    anna.pin_version(pinned, None).unwrap();
    assert_eq!(exact(anna, track), [103; 3]);
    anna.undo(crate::UndoScope::Edits).unwrap();
    assert_eq!(exact(anna, track), [101, 103, 103]);
    anna.redo(crate::UndoScope::Edits).unwrap();
    band.sync_all();
    for editor in &band.editors {
        assert_eq!(exact(editor, track), [103; 3]);
        assert!(jobs(editor).is_empty());
    }
}

#[test]
fn a_pinned_region_does_not_hide_an_overlapping_alias_that_follows_the_latest_version() {
    let (mut band, track, clip, mut version) = effects_behind_notes();
    band.editors[0].publish_version(version.clone()).unwrap();
    band.sync_all();
    assert_eq!(print(&mut band.editors[1], 100), 1);
    band.sync_all();

    let anna = &mut band.editors[0];
    version.file = hash(2);
    let replacement = anna.publish_version(version).unwrap();
    let alias = anna
        .copy_clips(
            &[ClipTarget {
                clip,
                track,
                start: BAR,
            }],
            true,
        )
        .unwrap()[0];
    anna.pin_version(clip, Some(replacement)).unwrap();
    band.sync_all();

    let ben = &band.editors[1];
    assert_eq!(ben.project().passages(track).len(), 1);
    let todo = jobs(ben);
    let [job] = todo.as_slice() else {
        panic!("{todo:?}");
    };
    assert_eq!(job.passage.clips, [clip, alias]);
}

#[test]
fn a_print_from_an_older_input_still_needs_the_replaced_notes() {
    let (mut band, track, clip, mut version) = effects_behind_notes();
    band.editors[0].publish_version(version.clone()).unwrap();
    band.sync_all();
    assert_eq!(print(&mut band.editors[1], 100), 1);
    band.sync_all();

    let anna = &mut band.editors[0];
    version.file = hash(2);
    let replacement = anna.publish_version(version).unwrap();
    let alias = anna
        .copy_clips(
            &[ClipTarget {
                clip,
                track,
                start: 0,
            }],
            true,
        )
        .unwrap()[0];
    anna.pin_version(alias, Some(replacement)).unwrap();
    band.sync_all();

    let carla = &mut band.editors[2];
    let job = jobs(carla).remove(0);
    assert_eq!(job.passage.clips, [alias]);
    let input = carla.project().print(job.input.unwrap()).unwrap();
    assert_eq!(input.file, hash(100));
    publish(carla, &job, 101);
    band.sync_all();

    assert_eq!(print(&mut band.editors[1], 102), 1);
    band.sync_all();
    let carla = &mut band.editors[2];
    let job = jobs(carla).remove(0);
    assert_eq!(job.passage.clips, [clip]);
    let input = carla.project().print(job.input.unwrap()).unwrap();
    assert_eq!(input.file, hash(102));
    publish(carla, &job, 103);
    band.sync_all();
    for editor in &band.editors {
        assert_eq!(exact(editor, track), [103; 2]);
        assert!(jobs(editor).is_empty());
    }
}

#[test]
fn a_later_effect_waits_if_a_compatible_print_used_the_replaced_notes_file() {
    let (mut band, track, _, mut version) = effects_behind_notes();
    band.editors[0].publish_version(version.clone()).unwrap();
    band.sync_all();
    let ben = &mut band.editors[1];
    let reverb = Device::BuiltIn(BuiltIn {
        effect: 3,
        name: "Reverb".into(),
    });
    let slot = ben.add_slot(track, reverb, Some(0), None).unwrap();
    let end = ben.project().passages(track)[0].end;
    ben.add_points(Automated::Knob(slot, 11), &[(end, 0.), (end + BEAT, 1.)])
        .unwrap();
    let first_job = jobs(ben).remove(0);
    let old = ben.project().print_of_0_2_13(&first_job);
    assert_eq!(old.key.recipe, first_job.key.recipe);
    assert_ne!(old.key.effects, first_job.key.effects);
    publish(ben, &old, 100);
    band.sync_all();
    assert_eq!(
        print(&mut band.editors[2], 101),
        1,
        "the old print can still go in"
    );
    band.sync_all();

    version.file = hash(2);
    band.editors[0].publish_version(version).unwrap();
    band.sync_all();
    assert!(jobs(&band.editors[2]).is_empty(), "Carla waits for Ben");
    assert_eq!(print(&mut band.editors[1], 102), 1);
    band.sync_all();
    let carla = &band.editors[2];
    let job = jobs(carla).remove(0);
    let input = carla.project().print(job.input.unwrap()).unwrap();
    assert_eq!(input.file, hash(102));
}

/// Ben may be away for days, or have an older Moss that does not make his print again.
#[test]
fn a_new_setting_is_heard_although_an_earlier_effect_has_not_had_the_new_notes() {
    let (mut band, track, _, mut version) = effects_behind_notes();
    band.editors[0].publish_version(version.clone()).unwrap();
    band.sync_all();
    assert_eq!(print(&mut band.editors[1], 100), 1);
    band.sync_all();
    assert_eq!(print(&mut band.editors[2], 101), 1);
    band.sync_all();
    version.file = hash(2);
    band.editors[0].publish_version(version).unwrap();
    band.sync_all();

    let carla = &mut band.editors[2];
    let tape = carla.project().slots(track).last().unwrap().id;
    carla.set_slot_state(tape, hash(50)).unwrap();
    let job = jobs(carla).remove(0);
    let input = carla.project().print(job.input.unwrap()).unwrap();
    assert_eq!(input.file, hash(100));
    publish(carla, &job, 102);
    assert_eq!(exact(carla, track), [102]);
    assert!(jobs(carla).is_empty(), "the rest waits for Ben");
    band.sync_all();

    assert_eq!(print(&mut band.editors[1], 103), 1);
    band.sync_all();
    let carla = &mut band.editors[2];
    assert_eq!(print(carla, 104), 1);
    assert_eq!(exact(carla, track), [104]);
    assert!(jobs(carla).is_empty());
}

#[test]
fn an_older_moss_keeps_prints_that_it_does_not_know() {
    let (mut band, ..) = duet();
    let seen = band.editors[1].history().len();
    print(&mut band.editors[1], 100);
    let ids: Vec<PrintId> = band.editors[1].project().prints.ids().collect();
    assert_eq!(ids.len(), 1);
    let history = band.editors[1].history();
    assert_eq!(history.len(), seen);
    // Nobody has done this, so there is nothing to take back.
    band.editors[1].undo(crate::UndoScope::Edits).ok();
    assert_eq!(band.editors[1].project().prints.ids().count(), 1);
    band.sync_all();
}

#[test]
fn a_print_keeps_the_clock_relative_to_its_start() {
    let (mut band, track, _, _) = duet();
    let before = jobs(&band.editors[1])[0].recipe;
    band.editors[0]
        .add_points(Automated::Tempo, &[(BAR, 100.), (2 * BAR, 140.)])
        .unwrap();
    band.sync_all();
    let job = jobs(&band.editors[1]).remove(0);
    assert_ne!(job.recipe, before);
    assert_eq!(job.tempo.bpm_at(0.).get(), 100.);
    assert_eq!(job.tempo.bpm_at(BAR as f64).get(), 140.);
    let new = NewPrint {
        bpm: job.tempo.bpm_at(0.),
        frames: job
            .tempo
            .frames_at((job.passage.end - job.passage.start) as f64)
            .round() as u64,
        job,
        file: hash(101),
        gain: 1.,
    };
    band.editors[1].publish_print(&new).unwrap();
    band.sync_all();
    for editor in &band.editors {
        assert_eq!(exact(editor, track), [101]);
        let project = editor.project();
        let print = project
            .exact_print(&new.job.passage, &new.job.segment)
            .unwrap();
        assert_eq!(print.tempo, new.job.tempo);
    }
}

#[test]
fn constant_tempo_keeps_existing_render_and_print_keys() {
    let (band, ..) = duet();
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let id = e.chords(track, BAR, BAR);
    let project = e.project();
    let recipe = project.recipe_for(project.clip(id).unwrap()).unwrap();
    let keys = [
        recipe.full,
        recipe.without_tempo,
        jobs(&band.editors[1])[0].recipe,
    ];
    assert_eq!(
        keys.map(|key| FileHash(key).to_string()),
        [
            "957d52fb3da45838982ce70892e83ed99116663c9f881fba100f248027c9b90f",
            "2f0fb12a8f753b7c5c3c905152e95c2ae423e27c686f99a05d913549266d2e1e",
            "f244199a2baa6748014c929faaaf5fc3a0e6bcde29ff4c6c54beee456bf11d65"
        ]
    );
}

/// The detector hears a bus, with one track that plays into it and two that send to it.
#[test]
fn a_side_chain_keeps_existing_print_keys() {
    let mut e = editor(0);
    let [ducked, kick, snare, hat] = [1, 2, 3, 4].map(|file| {
        let track = e.audio_track();
        e.add_recording(track, two_bars(file), 0, 0, "").unwrap();
        track
    });
    let gate = e
        .add_slot(ducked, plugin("Gate", false), None, None)
        .unwrap();
    let drums = e.add_track(TrackKind::Bus, "Drums", None).unwrap();
    e.set_side_chain(&[gate], Some(drums)).unwrap();
    e.set_output(&[kick], drums).unwrap();
    for (track, tap, level) in [(snare, Tap::PostPan, -6.0), (hat, Tap::PreFader, -9.0)] {
        let send = e.add_send(track, drums).unwrap();
        e.set_send_tap(send, tap).unwrap();
        e.set_send_level(send, level).unwrap();
    }
    let eq = Device::BuiltIn(crate::BuiltIn {
        effect: 1,
        name: "Channel EQ".to_owned(),
    });
    e.add_slot(drums, eq, None, None).unwrap();
    let band = e
        .create_track_stack(&[kick, snare], crate::StackKind::Folder, "Band")
        .unwrap();
    e.set_volume(band, -2.0).unwrap();
    e.set_volume(kick, -3.0).unwrap();
    e.set_pan(snare, 0.5).unwrap();
    let mute = [(0, 1.0), (BEAT, 0.0)];
    e.add_points(Automated::Mute(hat), &mute).unwrap();
    let p = e.project();
    let recipe = p.print_recipe(&p.passages(ducked)[0], &p.segments(ducked)[0]);
    let kept = "8e6edb5d159d559c65eeb7f09fcbaafe0ff6c2a956436c4bea8505096f9cc039";
    assert_eq!(FileHash(recipe.unwrap()).to_string(), kept);
}

/// The LFOs of a Wave Synth and the phases of its waves go with the song, so it sounds different
/// in each place. For the other instruments one print is enough for all copies: Drums vary their
/// hits only within a bar.
#[test]
fn a_wave_synth_is_printed_in_each_place() {
    for steers in [false, true] {
        for number in [0, 1, 3] {
            let mut e = editor(0);
            let name = "Synth".to_owned();
            let [lead, pad] = [number, 0].map(|number| {
                let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
                let name = name.clone();
                let device = Device::Instrument { number, name };
                e.add_slot(track, device, None, None).unwrap();
                let clip = e.chords(track, 0, BAR);
                let start = 2 * BAR;
                let copy = ClipTarget { clip, track, start };
                e.copy_clips(&[copy], false).unwrap();
                track
            });
            let heard = if steers { pad } else { lead };
            let gate = e
                .add_slot(heard, plugin("Gate", false), None, None)
                .unwrap();
            if steers {
                e.set_side_chain(&[gate], Some(lead)).unwrap();
            }
            let recipes = |e: &Editor| {
                let p = e.project();
                let segment = &p.segments(heard)[0];
                let recipe = |passage| p.print_recipe(passage, segment).unwrap();
                let all: Vec<_> = p.passages(heard).iter().map(recipe).collect();
                <[_; 2]>::try_from(all).unwrap()
            };
            let what = format!("{number}, {steers}");
            let is_moving = number == 3;
            let [first, copy] = recipes(&e);
            assert_eq!(first != copy, is_moving, "{what}");
            // The first side-chain tail hears the new tempo, and the Wave Synth's copy starts
            // on a different frame of the song.
            e.add_points(Automated::Tempo, &[(BAR, 90.), (2 * BAR, 120.)])
                .unwrap();
            let [first_after, later] = recipes(&e);
            assert_eq!(first_after != first, steers, "{what}");
            assert_eq!(later != copy, is_moving, "{what}");
        }
    }
}

#[test]
fn a_cross_on_a_continuous_cut_changes_the_print_but_never_doubles_the_sound() {
    let (mut band, track, id, _) = duet();
    let e = &mut band.editors[1];
    let before = jobs(e)[0].recipe;
    let right = e.split_clips(&[id], 2 * BAR).unwrap()[0];
    assert_eq!(before, jobs(e)[0].recipe);
    e.set_fade_length(&[id], false, 230.).unwrap();
    e.set_fade_type(&[id], crate::FadeType::EqP).unwrap();
    let after = jobs(e)[0].recipe;
    assert_ne!(before, after);
    e.set_fade_curve(&[id], false, 35).unwrap();
    assert_ne!(after, jobs(e)[0].recipe);
    assert_eq!(e.project().audio_spans(track).len(), 1);
    for selected in [id, right] {
        let part = e.project().render_spans(track, |c| c.id == selected, false);
        assert_eq!((part[0].fade_in_ms, part[0].fade_out_ms), (0., 0.));
    }
}

#[test]
fn simultaneous_gain_stretch_and_fades_survive_and_invalidate_prints() {
    let (mut band, _, id, _) = duet();
    let old = jobs(&band.editors[1])[0].recipe;
    band.editors[0].set_clip_gain(&[id], -4.).unwrap();
    band.editors[0].stretch_regions(&[id], 1.5).unwrap();
    band.editors[1].set_clip_fades(&[id], 40., 80.).unwrap();
    band.editors[1].set_fade_curve(&[id], true, 55).unwrap();
    band.sync_all();
    let e = &mut band.editors[1];
    let c = e.project().clip(id).unwrap();
    assert_eq!((c.gain_db, c.stretch, c.fade_in_curve), (-4., 1.5, 55));
    let mut keys = std::collections::BTreeSet::from([old, jobs(e)[0].recipe]);
    e.set_fade_curve(&[id], true, 56).unwrap();
    assert!(keys.insert(jobs(e)[0].recipe));
    e.set_fade_curve(&[id], false, 56).unwrap();
    assert!(keys.insert(jobs(e)[0].recipe));
    e.set_fade_type(&[id], crate::FadeType::X).unwrap();
    assert!(keys.insert(jobs(e)[0].recipe));
    e.set_region_reverse(&[id], true).unwrap();
    assert!(keys.insert(jobs(e)[0].recipe));
    assert_eq!(
        FileHash(jobs(e)[0].recipe).to_string(),
        "199e677592de8ce5f95f8196278d07d6d112c4d6a070d7caf71f1e78df5b2c0b"
    );
    band.editors[0].undo(crate::UndoScope::Edits).unwrap();
    band.sync_all();
    let c = band.editors[1].project().clip(id).unwrap();
    assert_eq!((c.stretch, c.reverse, c.fade_out_curve), (1., true, 56));
}

#[test]
fn shared_instrument_knobs_stay_on_the_track_and_change_the_effect_print() {
    let mut band = Band::new(2);
    let a = &mut band.editors[0];
    let track = a.synth_track("Owned");
    let clip = a.chords(track, BAR, BAR);
    let old = a.project().instrument(track).unwrap().id;
    let source = a.project().clip(clip).unwrap().source;
    band.sync_all();
    assert!(band.editors[1].notes_locked_by(source).is_some());
    let a = &mut band.editors[0];
    let slot = a
        .replace_slot(
            old,
            Device::Instrument {
                number: 2,
                name: "Sampler".into(),
            },
            None,
        )
        .unwrap();
    let z = crate::Zone::new(hash(77), 48000);
    let first = a.add_zone(slot, z).unwrap();
    let second = a.add_zone(slot, z).unwrap();
    assert!(a.render(clip).is_none());
    assert!(jobs(a).is_empty());
    band.sync_all();
    let b = &mut band.editors[1];
    assert_eq!(b.notes_locked_by(source), None);
    let lane = Automated::Knob(slot, 2014);
    b.add_points(lane, &[(BAR, 0.6), (BAR + BEAT, 0.8)])
        .unwrap();
    let points = b.project().points(lane);
    b.move_clips(&[ClipTarget {
        clip,
        track,
        start: 2 * BAR,
    }])
    .unwrap();
    assert_eq!(b.project().points(lane), points);
    b.change_zone(first, crate::Zone { reverse: true, ..z })
        .unwrap();
    let a = &mut band.editors[0];
    a.change_zone(second, crate::Zone { pan: 0.3, ..z })
        .unwrap();
    let fx = a
        .add_slot(track, plugin("Comp", false), None, Some(hash(88)))
        .unwrap();
    band.sync_all();
    assert!(jobs(&band.editors[1]).is_empty());
    let a = &mut band.editors[0];
    assert!(a.project().zone(first).unwrap().1.reverse);
    assert_eq!(a.project().zone(second).unwrap().1.pan, 0.3);
    let job = jobs(a).pop().unwrap();
    assert_eq!(&*job.segment.through, &[slot, fx]);
    assert!(job.plays_instrument());
    let mut recipes = std::collections::BTreeSet::from([job.recipe]);
    a.change_zone(first, z).unwrap();
    assert!(recipes.insert(jobs(a)[0].recipe));
    a.set_loop_bounce(first, true).unwrap();
    assert!(recipes.insert(jobs(a)[0].recipe));
    a.set_loop_release(second, false).unwrap();
    assert!(recipes.insert(jobs(a)[0].recipe));
    let turns = [first, second].map(|zone| {
        let turn = a.add_round_robin(zone, z, "").unwrap();
        assert!(recipes.insert(jobs(a)[0].recipe));
        a.set_loop_bounce(turn, true).unwrap();
        assert!(recipes.insert(jobs(a)[0].recipe));
        a.remove_zone(turn).unwrap();
        turn
    });
    assert_ne!(turns[0], turns[1]);
    a.turn_knobs(slot, &[(2000, Some(1.))]).unwrap();
    assert!(recipes.insert(jobs(a)[0].recipe));
    a.add_points(lane, &[(2 * BAR + BEAT, 0.1)]).unwrap();
    assert!(recipes.insert(jobs(a)[0].recipe));
    band.sync_all();
}

#[test]
fn older_print_keeps_whole_reversed_and_crossed_passages_only() {
    for reverse in [true, false] {
        let (mut band, track, id, slot) = duet();
        let e = &mut band.editors[1];
        if reverse {
            e.set_region_reverse(&[id], true).unwrap();
        } else {
            e.add_recording(track, two_bars(2), 3 * BAR, 0, "").unwrap();
            e.set_fade_length(&[id], false, 1000.).unwrap();
            e.set_fade_type(&[id], crate::FadeType::EqP).unwrap();
        }
        assert_eq!(print(e, 100), 1);
        e.set_slot_state(slot, hash(51)).unwrap();
        band.sync_all();
        let anna = &mut band.editors[0];
        assert_eq!(exact(anna, track), [0]);
        let parts = older(anna, track).unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!((parts[0].file, parts[0].first_frame), (hash(100), 0));
        let ids: Vec<_> = anna.project().clips_on(track).map(|c| c.id).collect();
        if !reverse {
            anna.set_clip_gain(&[id], -3.).unwrap();
            assert!(
                older(anna, track).is_none(),
                "only one of the two inputs changed"
            );
        }
        anna.set_clip_gain(&ids, -6.).unwrap();
        assert!((older(anna, track).unwrap()[0].gain - 10f64.powf(-0.3)).abs() < 1e-9);
        anna.trim_left(&[(id, BAR + BEAT)]).unwrap();
        assert!(older(anna, track).is_none());
    }
}

#[test]
fn unreadable_births_keep_their_position_owner_and_print() {
    use crate::{Field, UndoScope, Value};
    let mut author = editor(0);
    let track = author.audio_track();
    author.add_recording(track, two_bars(1), 0, 0, "").unwrap();
    let slot = author
        .add_slot(track, plugin("Future", false), None, None)
        .unwrap();
    assert_eq!(print(&mut author, 9), 1);
    let mut changes = author.take_outgoing();
    let raw = Value::Raw(vec![11, 1, 99, 42].into());
    for change in &mut changes {
        for w in &mut change.writes {
            if w.object == slot.0 && w.field == Field::BIRTH {
                w.value = raw.clone();
            }
        }
    }
    for who in [0, 1] {
        let mut e = Editor::with_session(person(who), 55, Clock::fixed(1000));
        e.receive((1..).zip(changes.iter().cloned())).unwrap();
        let s = e.project().slot(slot).unwrap().clone();
        assert_eq!(s.device, Device::Unknown);
        assert_eq!(
            (s.track, s.owner, s.bypassed),
            (track, Some(person(0).id), false)
        );
        let p = e.project();
        let older = p
            .older_print(
                &p.passages(track)[0],
                &p.segments(track)[0],
                |_| false,
                |_| true,
            )
            .unwrap();
        assert_eq!(older[0].file, hash(9));
        assert!(jobs(&e).is_empty());
        assert!(e.bypass_slot(slot, true).is_err());
        assert!(e.duplicate_slot(slot, track, 0).is_err());
        assert!(e.replace_slot(slot, equalizer(), None).is_err());
        assert!(e.move_slot(slot, track, 1).is_err());
        assert!(e.set_slot_state(slot, hash(7)).is_err());
        assert!(e.take_over_slots(&[slot]).is_err());
        let copy = e.duplicate_track(track, |_| true).unwrap();
        assert!(e.project().slots(copy).is_empty());
        let other = e.add_slot(track, equalizer(), None, None).unwrap();
        e.move_slot(other, track, 0).unwrap();
        assert_eq!(e.project().slots(track)[1], s);
        if who == 0 {
            e.remove_slot(slot).unwrap();
            assert!(e.project().slot(slot).is_none());
            e.undo(UndoScope::Everything).unwrap();
            assert_eq!(e.project().slot(slot), Some(&s));
        } else {
            assert!(e.remove_slot(slot).is_err());
        }
        assert_eq!(e.document().value(slot.0, Field::BIRTH), &raw);
    }
    for change in &mut changes {
        for w in &mut change.writes {
            if w.object == slot.0 && w.field == Field::OWNER {
                w.field = Field::BYPASSED;
                w.value = Value::Flag(true);
            }
        }
    }
    let mut guest = editor(1);
    guest.receive((1..).zip(changes)).unwrap();
    let s = guest.project().slot(slot).unwrap();
    assert!(s.bypassed && s.owner.is_none());
    assert!(guest.project().segments(track).is_empty());
    guest.remove_slot(slot).unwrap();
    guest.undo(UndoScope::Everything).unwrap();
    assert!(guest.project().slot(slot).unwrap().bypassed);
}

#[test]
fn a_build_changes_render_and_print_keys_without_an_undo_step() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = e.chords(track, BAR, BAR);
    let slot = e.project().instrument(track).unwrap().id;
    let recipe = |e: &Editor| {
        e.project()
            .recipe_for(e.project().clip(clip).unwrap())
            .unwrap()
    };
    let old = recipe(&e);
    e.take_outgoing();
    let history = e.history();
    let last = history.last().unwrap().id;
    e.set_plugin_build(slot, Some([7; 16])).unwrap();
    assert_eq!(e.history().len(), history.len(), "nobody did it by hand");
    assert_eq!(e.take_outgoing()[0].to_bytes()[0], 3);
    assert_ne!(old, recipe(&e));
    let first = recipe(&e);
    e.set_plugin_build(slot, Some([8; 16])).unwrap();
    assert_ne!(first, recipe(&e));
    e.undo(crate::UndoScope::Everything).unwrap();
    let build = |e: &Editor| e.project().slot(slot).unwrap().plugin_build;
    assert_eq!(build(&e), Some([8; 16]));
    e.redo(crate::UndoScope::Everything).unwrap();
    e.go_back_to(last).unwrap();
    assert_eq!(build(&e), Some([8; 16]), "it still plays from this one");
    e.set_plugin_build(slot, None).unwrap();
    assert_eq!(build(&e), None);
    assert_eq!(recipe(&e), old);

    let (mut band, track, _, slot) = duet();
    assert_eq!(print(&mut band.editors[1], 100), 1);
    band.sync_all();
    assert_eq!(exact(&band.editors[0], track), [100]);
    band.editors[1]
        .set_plugin_build(slot, Some([3; 16]))
        .unwrap();
    band.sync_all();
    assert_eq!(exact(&band.editors[0], track), [0]);
    assert_eq!(jobs(&band.editors[1]).len(), 1);
}

#[test]
fn sampler_slice_plays_only_on_its_assigned_key() {
    let mut band = Band::new(2);
    let a = &mut band.editors[0];
    let track = a.synth_track("Slices");
    let old = a.project().instrument(track).unwrap().id;
    let slot = a
        .replace_slot(
            old,
            Device::Instrument {
                number: 2,
                name: "Sampler".into(),
            },
            None,
        )
        .unwrap();
    use crate::{SliceEdit::*, SliceMapping::*, UndoScope::Edits};
    let original = crate::Zone {
        reverse: true,
        sustain: Some((100, 200)),
        crossfade: 20,
        pan: 0.4,
        cents: 8.,
        gain_db: -2.,
        choke: 4,
        velocities: (20, 90),
        ..crate::Zone::new(hash(77), 48000)
    };
    let id = a.add_named_zone(slot, original, "drum.wav").unwrap();
    let cut = |map| Cut(vec![10, 12000, 12001, 24000, 47999], 36, map);
    let slices = a.edit_slices(id, cut(Chromatic)).unwrap();
    let z = slices[0].1;
    assert_eq!((z.root, z.keys), (36, (36, 36)));
    assert_eq!(
        z,
        crate::Zone {
            root: 36,
            keys: (36, 36),
            end: 12000,
            sustain: None,
            crossfade: 0,
            ..original
        }
    );
    assert_eq!(slices.len(), 3);
    assert_eq!(a.project().slot(slot).unwrap().knobs.get(&2040), Some(&2.));
    assert_eq!(a.undo(Edits).unwrap(), "Slice Sample");
    assert_eq!(*a.project().zone(id).unwrap().1, original);
    assert!(!a.project().slot(slot).unwrap().knobs.contains_key(&2040));
    a.redo(Edits).unwrap();
    let first = slices[0].0;
    let second = slices[1].0;
    let keys =
        |set: &[(crate::ZoneId, crate::Zone)]| set.iter().map(|x| x.1.root).collect::<Vec<_>>();
    assert_eq!(
        keys(&a.edit_slices(first, cut(White)).unwrap()),
        [36, 38, 40]
    );
    assert_eq!(
        keys(&a.edit_slices(first, cut(Black)).unwrap()),
        [37, 39, 42]
    );
    assert_eq!(a.zone_name(first), Some("drum.wav"));
    let split = a.edit_slices(first, Insert(500, Chromatic)).unwrap();
    assert_eq!(keys(&split), [37, 39, 42, 44]);
    assert_eq!(
        keys(&a.edit_slices(split[1].0, Join).unwrap()),
        [37, 39, 42]
    );
    let moved = a.edit_slices(second, Move(30000)).unwrap();
    assert_eq!((moved[0].1.end, moved[1].1.start), (23952, 23952));
    a.undo(Edits).unwrap();
    assert_eq!(keys(&a.edit_slices(second, Key(37)).unwrap()), [39, 37, 42]);
    let added = a.edit_slices(first, Insert(500, Chromatic)).unwrap();
    assert_eq!(keys(&added), [39, 43, 37, 42]);
    let joined = a.edit_slices(added[1].0, Join).unwrap();
    assert_eq!(keys(&joined), [39, 37, 42]);
    assert_eq!(joined[0].1.end, 12000);
    for (mapping, limit) in [(Chromatic, 92), (White, 54), (Black, 38)] {
        assert_eq!(mapping.keys(36).len(), limit);
        let frames = (1..=limit).map(|n| n as u64 * 100).collect();
        assert!(
            matches!(a.edit_slices(first,Cut(frames,36,mapping)),Err(crate::EditError::SliceLimit(n)) if n==limit)
        );
    }
    assert!(matches!(
        a.edit_slices(first, Cut(vec![100], 127, Chromatic)),
        Err(crate::EditError::SliceLimit(1))
    ));
    assert_eq!(a.slice_set(first).unwrap(), joined);
    band.sync_all();
    band.editors[0].edit_slices(second, Move(13000)).unwrap();
    band.editors[1].edit_slices(second, Join).unwrap();
    band.editors[1]
        .edit_slices(first, Insert(11000, Chromatic))
        .unwrap();
    band.sync_all();
    let zones = |e: &crate::Editor| {
        e.project()
            .zones(slot)
            .map(|(id, z)| (id, *z))
            .collect::<Vec<_>>()
    };
    assert_eq!(zones(&band.editors[0]), zones(&band.editors[1]));
    assert!(zones(&band.editors[0]).iter().all(|s| s.1.valid()));
}

#[test]
fn samples_that_cover_every_key_make_room_for_the_next_one() {
    use crate::UndoScope::Edits;
    let mut band = Band::new(2);
    let a = &mut band.editors[0];
    let track = a.synth_track("Drops");
    let old = a.project().instrument(track).unwrap().id;
    let sampler = Device::Instrument {
        number: 2,
        name: "Sampler".into(),
    };
    let slot = a.replace_slot(old, sampler, None).unwrap();
    band.sync_all();
    let drop = |band: &mut Band, who: usize, file| {
        let zone = crate::Zone::new(hash(file), 48000);
        band.editors[who].add_chromatic_zone(slot, zone, "drum.wav")
    };
    let keys = |band: &Band| {
        let zones = band.editors[1].project().zones(slot);
        let mut keys: Vec<_> = zones.map(|(_, z)| (z.root, z.keys)).collect();
        keys.sort_unstable();
        keys
    };
    // Both load a first sample before they hear of each other.
    drop(&mut band, 0, 1).unwrap();
    drop(&mut band, 1, 2).unwrap();
    band.sync_all();
    assert_eq!(keys(&band), [(60, (0, 127)); 2]);
    drop(&mut band, 1, 3).unwrap();
    assert_eq!(keys(&band), [48, 49, 50].map(|k| (k, (k, k))));
    // Taking the third back leaves the whole ranges, and another still fits.
    band.editors[1].undo(Edits).unwrap();
    assert_eq!(keys(&band), [(60, (0, 127)); 2]);
    drop(&mut band, 1, 4).unwrap();
    assert_eq!(keys(&band), [48, 49, 50].map(|k| (k, (k, k))));
}

#[test]
fn slices_look_for_keys_that_no_other_sample_uses() {
    use crate::{SliceMapping::*, Zone, free_slice_keys};
    let on = |low, high| Zone {
        keys: (low, high),
        root: low,
        ..Zone::new(hash(1), 48000)
    };
    let others = [on(48, 48), on(60, 72)];
    assert_eq!(free_slice_keys(&[], 92, 36, Chromatic), Some(36));
    assert_eq!(free_slice_keys(&others, 4, 50, Chromatic), Some(50));
    assert_eq!(free_slice_keys(&others, 4, 47, Chromatic), Some(36));
    assert_eq!(free_slice_keys(&others, 13, 36, Chromatic), Some(73));
    // White keys leave out C2 and C3, not the black ones.
    assert_eq!(free_slice_keys(&others, 8, 36, White), Some(73));
    assert_eq!(free_slice_keys(&[on(37, 37)], 8, 36, White), Some(36));
    assert_eq!(free_slice_keys(&[on(0, 127)], 1, 36, Chromatic), None);
}

#[test]
fn a_layer_over_slices_does_not_take_their_place() {
    use crate::{Zone, ZoneId, slice_set};
    let zone = |id, start, end, velocities| {
        let whole = Zone::new(hash(1), end);
        let zone = Zone {
            start,
            velocities,
            ..whole
        };
        (ZoneId::from_raw(id), zone)
    };
    let set = |id, zones: &[(ZoneId, Zone)]| {
        let set = slice_set(ZoneId::from_raw(id), zones.iter().copied());
        set.iter().map(|s| s.0.raw()).collect::<Vec<_>>()
    };
    let all = (1, 127);
    let slices = [
        zone(1, 0, 100, all),
        zone(2, 100, 200, all),
        zone(3, 200, 300, all),
    ];
    // Across a border, and up to one with the same and with other velocities.
    for layer in [
        zone(4, 50, 150, all),
        zone(4, 50, 100, all),
        zone(4, 0, 100, (1, 64)),
        zone(4, 100, 300, (1, 64)),
    ] {
        let zones = [&slices[..], &[layer]].concat();
        for id in 1..=3 {
            assert_eq!(set(id, &zones), [1, 2, 3], "{layer:?}");
        }
    }
    assert_eq!(set(4, &[slices[0], zone(4, 50, 150, all)]), [4]);
    // What a slice shows as its set is the set of each of its slices.
    let zones = [
        zone(1, 0, 1000, all),
        zone(2, 500, 1000, all),
        zone(3, 1000, 2000, all),
    ];
    assert_eq!(set(1, &zones), [1, 3]);
    assert_eq!(set(2, &zones), [2]);
    assert_eq!(set(3, &zones), [1, 3]);
}

#[test]
fn a_new_slice_leaves_the_keys_of_its_neighbours_alone() {
    use crate::{SliceEdit::*, SliceMapping::*, Zone};
    // First key, how the slices are laid out, and the key of another sample.
    for (first, map, other, keys) in [
        (36, Chromatic, 60, [36, 37, 38]),
        // The next key belongs to another sample.
        (36, Chromatic, 38, [36, 39, 37]),
        // Layered on purpose.
        (36, Chromatic, 36, [36, 37, 38]),
        // E and F fit both mappings.
        (40, White, 60, [40, 41, 43]),
        (40, Chromatic, 60, [40, 41, 42]),
        (126, Chromatic, 60, [126, 36, 127]),
    ] {
        let mut band = Band::new(1);
        let a = &mut band.editors[0];
        let track = a.synth_track("Slices");
        let old = a.project().instrument(track).unwrap().id;
        let sampler = Device::Instrument {
            number: 2,
            name: "Sampler".into(),
        };
        let slot = a.replace_slot(old, sampler, None).unwrap();
        let sample = |key, file| Zone {
            root: key,
            keys: (key, key),
            ..Zone::new(hash(file), 48000)
        };
        let id = a.add_named_zone(slot, sample(36, 1), "a.wav").unwrap();
        let cut = a.edit_slices(id, Cut(vec![24000], first, map)).unwrap();
        a.add_named_zone(slot, sample(other, 2), "b.wav").unwrap();
        let set = a.edit_slices(cut[0].0, Insert(12000, map));
        if first == 126 {
            assert!(matches!(set, Err(crate::EditError::SliceLimit(2))));
            continue;
        }
        let set = set.unwrap();
        assert_eq!(set.iter().map(|s| s.1.root).collect::<Vec<_>>(), keys);
    }
}

#[test]
fn the_first_split_keeps_the_old_key_and_uses_the_next_free_key() {
    use crate::{SliceEdit::Insert, SliceMapping::*, Zone};
    for (original, others, map, keys) in [
        (
            (48, 48),
            vec![(36, 47), (49, 60), (62, 127)],
            Chromatic,
            [48, 61],
        ),
        ((48, 48), vec![(49, 60)], Chromatic, [48, 61]),
        ((48, 48), vec![(36, 47), (49, 127), (0, 6)], White, [48, 7]),
        ((127, 127), vec![], Chromatic, [127, 0]),
        ((48, 48), vec![(48, 49)], Chromatic, [48, 49]),
        ((0, 127), vec![], Chromatic, [36, 37]),
    ] {
        let mut band = Band::new(1);
        let a = &mut band.editors[0];
        let track = a.synth_track("Slices");
        let old = a.project().instrument(track).unwrap().id;
        let slot = a
            .replace_slot(
                old,
                Device::Instrument {
                    number: 2,
                    name: "Sampler".into(),
                },
                None,
            )
            .unwrap();
        let sample = |low, high| Zone {
            root: low,
            keys: (low, high),
            ..Zone::new(hash(low), 48000)
        };
        let id = a
            .add_named_zone(slot, sample(original.0, original.1), "slice")
            .unwrap();
        for (low, high) in others {
            a.add_named_zone(slot, sample(low, high), "other").unwrap();
        }
        let set = a.edit_slices(id, Insert(24000, map)).unwrap();
        assert_eq!(set[0].0, id);
        assert_eq!([set[0].1.keys, set[1].1.keys], keys.map(|k| (k, k)));
        // The next cut finds a free key below C1 too.
        if keys == [48, 7] {
            let set = a.edit_slices(id, Insert(12000, map)).unwrap();
            let keys: Vec<_> = set.iter().map(|s| s.1.root).collect();
            assert_eq!(keys, [48, 8, 7]);
        }
    }
}

#[test]
fn two_people_who_cut_one_sample_at_once_can_take_one_cut_back() {
    use crate::{SliceEdit::*, SliceMapping::*, UndoScope::Edits};
    let mut band = Band::new(2);
    let a = &mut band.editors[0];
    let track = a.synth_track("Slices");
    let old = a.project().instrument(track).unwrap().id;
    let sampler = Device::Instrument {
        number: 2,
        name: "Sampler".into(),
    };
    let slot = a.replace_slot(old, sampler, None).unwrap();
    let whole = crate::Zone::new(hash(1), 48000);
    let id = a.add_named_zone(slot, whole, "a.wav").unwrap();
    band.sync_all();
    for e in &mut band.editors {
        e.edit_slices(id, Cut(vec![24000], 36, Chromatic)).unwrap();
    }
    band.sync_all();
    let zones = |band: &Band, who: usize| {
        let zones = band.editors[who].project().zones(slot);
        let mut zones: Vec<_> = zones.map(|(_, z)| (z.start, z.end, z.keys)).collect();
        zones.sort_unstable();
        zones
    };
    assert_eq!(zones(&band, 0).len(), 4);
    assert_eq!(zones(&band, 0), zones(&band, 1));
    band.editors[1].undo(Edits).unwrap();
    band.sync_all();
    assert_eq!(zones(&band, 0), zones(&band, 1));
    assert_eq!(
        zones(&band, 0),
        [(0, 24000, (36, 36)), (24000, 48000, (37, 37))]
    );
}

/// A recording through an effect that hears a bus. The fader of a track that goes there moves
/// where logarithms count, and the ones of a Mac round both ends of the passage to another
/// digit.
fn ducked() -> (Editor, TrackId, ClipId) {
    let mut e = editor(0);
    let [(voice, clip), (kick, _)] = [1, 2].map(|file| {
        let track = e.audio_track();
        let clip = e.add_recording(track, two_bars(file), BAR, 0, "").unwrap();
        (track, clip)
    });
    let gate = e
        .add_slot(voice, plugin("Gate", false), None, None)
        .unwrap();
    let drums = e.add_track(TrackKind::Bus, "", None).unwrap();
    e.set_output(&[kick], drums).unwrap();
    e.set_side_chain(&[gate], Some(drums)).unwrap();
    let line = [(0, -43.9), (4 * BAR, -57.4)];
    e.add_points(Automated::Volume(kick), &line).unwrap();
    (e, voice, clip)
}

#[test]
fn a_moving_fader_gives_the_same_recipe_on_every_computer() {
    let (mut e, voice, clip) = ducked();
    let [job] = &mut jobs(&e)[..] else {
        panic!("one passage")
    };
    let hash = |text: &str| text.parse::<FileHash>().unwrap().0;
    let recipe = "0a6b9b8d52a7230f2851f81feb22d0bff2537aa3d04cd8b7c2ef32bea90b368d";
    assert_eq!(job.key.recipe, hash(recipe));

    // By the real 0.2.11 on a Mac. What it has printed is still found there. But the fader moves on
    // behind the end, and that version does not say what it did there.
    [job.key.recipe, job.key.effects[0].1] = [
        "eef23bb8fc6c4e5ac7886ed216817d814c0fd16d0f9d0b075cd5da86ce3b4813",
        "55be5cdc16d67475b1399f2ea51cdb603cdd053068b686b8f919f475531be343",
    ]
    .map(hash);
    publish(&mut e, job, 7);
    let is_mac = cfg!(target_os = "macos");
    assert_eq!(exact(&e, voice), [0]);
    assert_eq!(older(&e, voice).is_some(), is_mac);
    assert_eq!(jobs(&e).len(), 1);
    e.set_clip_gain(&[clip], -6.0).unwrap();
    assert_eq!(exact(&e, voice), [0]);
    assert_eq!(older(&e, voice).is_some(), is_mac);
}

#[test]
fn a_side_chain_print_knows_how_far_an_earlier_file_has_played() {
    let mut e = editor(0);
    let key = e.audio_track();
    let clip = e.add_recording(key, two_bars(1), BAR, 0, "").unwrap();
    e.trim_right(&[(clip, 2 * BAR)]).unwrap();
    e.add_slot(key, plugin("Reverb", false), None, None)
        .unwrap();
    // The recording ends at bar 3, but the print still sounds at the receiving region.
    assert_eq!(print(&mut e, 3), 1);
    let track = e.audio_track();
    let start = 2 * BAR + BEAT;
    e.add_recording(track, two_bars(2), start, 0, "").unwrap();
    let gate = e
        .add_slot(track, plugin("Gate", false), None, None)
        .unwrap();
    e.set_side_chain(&[gate], Some(key)).unwrap();
    let job = |e: &Editor| {
        jobs(e)
            .into_iter()
            .find(|job| job.passage.track == track)
            .unwrap()
    };
    let before = job(&e);
    e.add_tempo_point(BAR / 2, Bpm::new(90.)).unwrap();
    e.add_tempo_point(BAR, Bpm::new(120.)).unwrap();
    assert_eq!(job(&e).recipe, before.recipe);
    publish(&mut e, &before, 4);
    assert!(jobs(&e).is_empty());

    // The same detector file has played longer when the receiving region starts.
    e.add_points(Automated::Tempo, &[(2 * BAR, 90.), (start, 120.)])
        .unwrap();
    assert_eq!(exact(&e, key), [3]);
    assert_eq!(exact(&e, track), [0]);
    let after = job(&e);
    assert_eq!(after.key.recipe, before.key.recipe);
    assert_ne!(after.recipe, before.recipe);
    publish(&mut e, &after, 5);
    assert_eq!(exact(&e, track), [5]);

    e.undo(crate::UndoScope::Edits).unwrap();
    assert_eq!(exact(&e, track), [4]);
    e.redo(crate::UndoScope::Edits).unwrap();
    assert_eq!(exact(&e, track), [5]);
}

fn built_in(effect: u16, name: &str) -> Device {
    let name = name.to_owned();
    Device::BuiltIn(BuiltIn { effect, name })
}

/// Ben's plug-in behind an effect of Moss. With `heard`, that effect is a Compressor, and what
/// it listens to is a bus with the other one.
fn behind(effect: (u16, &str), heard: bool) -> (Band, TrackId, SlotId) {
    let (mut band, track, ..) = duet();
    let anna = &mut band.editors[0];
    let device = built_in(effect.0, effect.1);
    let slot = if heard {
        let (name, kind) = ("", TrackKind::Bus);
        let bus = anna.add_track(kind, name, None).unwrap();
        let kick = anna.audio_track();
        anna.add_recording(kick, two_bars(2), BAR, 0, "").unwrap();
        anna.set_output(&[kick], bus).unwrap();
        let slot = anna.add_slot(bus, device, None, None).unwrap();
        let compressor = built_in(2, "Compressor");
        let compressor = anna.add_slot(track, compressor, Some(0), None).unwrap();
        anna.set_side_chain(&[compressor], Some(bus)).unwrap();
        slot
    } else {
        anna.add_slot(track, device, Some(0), None).unwrap()
    };
    anna.turn_knobs(slot, &[(1, Some(50.0))]).unwrap();
    let line = [(0, 0.25), (4 * BAR, 0.75)];
    anna.add_points(Automated::Knob(slot, 2), &line).unwrap();
    band.sync_all();
    (band, track, slot)
}

/// What the same songs gave in 0.2.13: the recipe of Ben's print and the hash of the effect in
/// front of his, then the recipe of an instrument's file and the key of a frozen track.
fn hashes_of_0_2_13(effect: u16, heard: bool) -> [[u8; 32]; 4] {
    let texts = match (effect, heard) {
        (1, false) => [
            "a45e49766d86b0a1662483a625e9bed454fb37e14aab6383971259cb7eab56ee",
            "b69e116015a97b3949b88a28ebd17e1cd6380f2bf597bbf004c3fa45ff57d8d0",
            "670c696d2c7bcdf3a84f4991acb429cacf847e07c209ad7185ac5f8cd12715e7",
            "8e4d7f24aaffa2fc538ce7d3d6afd8cb7015cf4e7ace4e04cf8590e214a32a3c",
        ],
        (3, false) => [
            "9a1f45b35888df8f0fe27c404a06014b1a7916b145bbdae79e7775ad2c2d0e4d",
            "ad797ce7f6c3354500dd0486c31af2b5e646028011e06565f2a214711e4dc99d",
            "f5c5750989dd2222225c9b0a21b923af3e0c62a48f04678af9f8f78af3cec645",
            "de2a600fce2cacc0d51057862cd713c8a1c9fe31d4ebafc6b7b35f839f6c2ffe",
        ],
        (3, true) => [
            "198383c74bbafb4d1cbeb038cc1e9bd38ebc55d8f6654a5d76f518b4f6078d6d",
            "16f41ab80142636305e657e3da97411b24c584dac64d70994bf2cd4851654ac1",
            "f5c5750989dd2222225c9b0a21b923af3e0c62a48f04678af9f8f78af3cec645",
            "de2a600fce2cacc0d51057862cd713c8a1c9fe31d4ebafc6b7b35f839f6c2ffe",
        ],
        (4, false) => [
            "97579f988c11434aada3ad65b9d3b3525f786b036f151073506c65f9f38a8b39",
            "958329f31baae58aa2f6c7d8a2a4fe74a5524bf6a998a759bdf5b4fa06678f10",
            "5141ce8f184e50e17958e93f1ed5a3358dec2f59b9b168160e91a4d87d49e8ab",
            "297d7026c1a609830f8359f74217e73a6fd7b162561c14d8b1672813f4b841d8",
        ],
        (4, true) => [
            "bb127e75975ad92e3b709abd14213f806b5bf3987ae78444a7b9b77ae9d22aae",
            "191d36aa754880d64e792a7ba51fcac06bc0a43cd8d9cdbcb554d4d0e73738dc",
            "5141ce8f184e50e17958e93f1ed5a3358dec2f59b9b168160e91a4d87d49e8ab",
            "297d7026c1a609830f8359f74217e73a6fd7b162561c14d8b1672813f4b841d8",
        ],
        _ => unreachable!(),
    };
    texts.map(|text| text.parse::<FileHash>().unwrap().0)
}

const EQ: (u16, &str) = (1, "EQ");
const REVERB: (u16, &str) = (3, "Reverb");
const DELAY: (u16, &str) = (4, "Delay");

/// Two people with different versions would take each other's files for their own sound.
#[test]
fn an_effect_with_a_new_algorithm_makes_new_files_that_0_2_13_still_finds() {
    for (effect, heard, is_new) in [
        // Knob 1 of the one in front of the print is its Auto Gain, which 0.2.13 did not have. In
        // the instrument's file and on the frozen track, nobody has touched the EQ.
        (EQ, false, false),
        (DELAY, false, true),
        (DELAY, true, true),
        (REVERB, false, true),
        (REVERB, true, true),
    ] {
        let (band, ..) = behind(effect, heard);
        let job = jobs(&band.editors[1]).remove(0);
        let mut e = editor(0);
        let track = e.synth_track("Keys");
        let clip = clip_with(&mut e, track, 0, &[]);
        let source = e.project().clip(clip).unwrap().source;
        let device = built_in(effect.0, effect.1);
        e.add_slot(track, device, None, None).unwrap();
        let echo = plugin("Echo", false);
        e.add_slot(track, echo, None, None).unwrap();
        let old = hashes_of_0_2_13(effect.0, heard);
        // That version finds the file, but does not take the place of the new one.
        let stored = [job.key.recipe, job.key.effects[0].1];
        assert_eq!(stored, [old[0], old[1]], "{effect:?}");
        let old_print = band.editors[1].project().print_of_0_2_13(&job).key;
        assert_eq!(stored, [old_print.recipe, old_print.effects[0].1]);
        assert_ne!(job.key.effects[1], old_print.effects[1], "{effect:?}");
        let now = [
            e.project().recipe(source, track).unwrap().full,
            e.project().freeze_key(track).unwrap().own,
        ];
        for (now, old) in now.into_iter().zip(&old[2..]) {
            assert_eq!(now != *old, is_new, "{effect:?} {}", FileHash(now));
        }
    }
}

/// Freeze of Anna's Reverb or Delay goes on and off at these times, counted from the end of her
/// region. Its Wet goes down a beat behind the end, where nothing moves without a hold. The recipe
/// of Ben's plug-in behind that.
fn recipe_of_a_hold(
    effect: (u16, &str),
    [on, off]: [Ticks; 2],
    wet: f64,
    heard: bool,
) -> PrintRecipe {
    let (mut band, track, slot) = behind(effect, heard);
    let freeze_knob = if effect == REVERB { 20 } else { 22 };
    let anna = &mut band.editors[0];
    let end = anna.project().passages(track)[0].end;
    let [on, off] = [end + on, end + off];
    let freeze = [(0, 0.), (on - 1, 0.), (on, 1.), (off - 1, 1.), (off, 0.)];
    let down = [(end + BEAT, 1.), (end + BAR, wet)];
    anna.add_points(Automated::Knob(slot, freeze_knob), &freeze)
        .unwrap();
    anna.add_points(Automated::Knob(slot, 11), &down).unwrap();
    band.sync_all();
    jobs(&band.editors[1]).remove(0).recipe
}

#[test]
fn a_print_knows_the_song_behind_its_end_only_while_something_is_held_there() {
    for effect in [REVERB, DELAY] {
        let recipe = |on, off, wet| recipe_of_a_hold(effect, [on, off], wet, false);
        // It has ended before the end of the region, or begins when nothing can ring any more.
        for (on, off) in [(-BAR, -BEAT), (20 * BAR, 21 * BAR)] {
            assert_eq!(recipe(on, off, 0.5), recipe(on, off, 0.25));
        }
        for on in [-BEAT, 0, BEAT] {
            let short = recipe(on, BAR, 0.5);
            assert_ne!(short, recipe(on, 2 * BAR, 0.5));
            assert_ne!(short, recipe(on, BAR, 0.25));
        }
    }
}

#[test]
fn a_print_knows_when_its_side_chain_holds_a_sound_behind_the_end() {
    for effect in [REVERB, DELAY] {
        let recipe = |on, off, wet| recipe_of_a_hold(effect, [on, off], wet, true);
        let short = recipe(-BEAT, BAR, 0.5);
        assert_ne!(short, recipe(-BEAT, 2 * BAR, 0.5));
        assert_eq!(recipe(-BAR, -BEAT, 0.5), recipe(-BAR, -BEAT, 0.25));
    }
}

/// Anna does not have Ben's plug-in. Its last print has gone through the old effect, but
/// without it she would not hear his plug-in at all.
#[test]
fn an_old_print_stands_in_until_there_is_a_new_one() {
    let more = [REVERB, DELAY].map(|effect| [(effect, false), (effect, true)]);
    for (effect, heard) in [(EQ, false)].into_iter().chain(more.concat()) {
        let (mut band, track, slot) = behind(effect, heard);
        let job = jobs(&band.editors[1]).remove(0);
        let job = band.editors[1].project().print_of_0_2_13(&job);
        let old = hashes_of_0_2_13(effect.0, heard);
        assert_eq!([job.key.recipe, job.key.effects[0].1], [old[0], old[1]]);
        publish(&mut band.editors[1], &job, 100);
        band.sync_all();
        let anna = &band.editors[0];
        assert_eq!(exact(anna, track), [0], "it is another sound");
        let file = |parts: Option<Vec<Printed>>| parts.map(|parts| parts[0].file);
        assert_eq!(file(older(anna, track)), Some(hash(100)));

        // Ben's Moss makes a new one.
        assert_eq!(print(&mut band.editors[1], 101), 1);
        band.sync_all();
        assert_eq!(exact(&band.editors[0], track), [101]);

        // With other settings, neither is right.
        let anna = &mut band.editors[0];
        anna.turn_knobs(slot, &[(1, Some(51.0))]).unwrap();
        assert_eq!(exact(anna, track), [0]);
        assert_eq!(file(older(anna, track)), None);
    }
}

#[test]
fn an_old_print_of_slicing_stands_in_until_the_owner_prints_it_again() {
    let (mut band, track, clip, _) = duet();
    let anna = &mut band.editors[0];
    anna.set_follow_tempo(&[clip], true).unwrap();
    anna.set_track_flex(track, Some(FlexMode::Slicing)).unwrap();
    anna.set_bpm(Bpm::new(114.).unwrap()).unwrap();
    band.sync_all();

    let ben = &mut band.editors[1];
    let job = jobs(ben).remove(0);
    let old = ben.project().print_of_0_2_13(&job);
    publish(ben, &old, 100);
    band.sync_all();

    let anna = &band.editors[0];
    assert_eq!(exact(anna, track), [0]);
    assert_eq!(older(anna, track).unwrap()[0].file, hash(100));
    assert!(jobs(anna).is_empty());
    let ben = &mut band.editors[1];
    let redo = jobs(ben);
    assert_eq!(redo.len(), 1);
    assert_eq!(redo[0].key.recipe, old.key.recipe);
    assert_ne!(redo[0].key.effects, old.key.effects);
    publish(ben, &redo[0], 101);
    assert!(jobs(ben).is_empty());
    band.sync_all();

    let anna = &band.editors[0];
    assert_eq!(exact(anna, track), [101]);
}

#[test]
fn a_side_chain_hears_the_new_sound_only_when_slicing_stretches_it() {
    for (mode, bpm, is_new) in [
        (None, 114., false),
        (Some(FlexMode::Pitch), 114., false),
        (Some(FlexMode::Polyphonic), 114., false),
        (Some(FlexMode::Slicing), 120., false),
        (Some(FlexMode::Slicing), 114., true),
    ] {
        let mut e = editor(0);
        let track = e.audio_track();
        e.add_recording(track, two_bars(1), 0, 0, "Voice").unwrap();
        let slot = e
            .add_slot(track, plugin("Gate", false), None, None)
            .unwrap();
        let source = e.audio_track();
        let clip = e.add_recording(source, two_bars(2), 0, 0, "Beat").unwrap();
        e.set_follow_tempo(&[clip], true).unwrap();
        e.set_track_flex(source, mode).unwrap();
        e.set_bpm(Bpm::new(bpm).unwrap()).unwrap();
        e.set_side_chain(&[slot], Some(source)).unwrap();

        let now = jobs(&e).remove(0);
        let old = e.project().print_of_0_2_13(&now);
        assert_eq!(now.key.recipe, old.key.recipe, "{mode:?} at {bpm}");
        assert_eq!(
            now.key.effects != old.key.effects,
            is_new,
            "{mode:?} at {bpm}"
        );
    }
}

#[test]
fn an_old_print_stands_in_when_a_freeze_curve_goes_on_behind_it() {
    let (mut band, track, delay) = behind(DELAY, false);
    let anna = &mut band.editors[0];
    let passage = &anna.project().passages(track)[0];
    let freeze = [
        (passage.start, 0.),
        (passage.end, 1.),
        (passage.end + BAR, 0.),
    ];
    anna.add_points(Automated::Knob(delay, 22), &freeze)
        .unwrap();
    band.sync_all();

    let job = jobs(&band.editors[1]).remove(0);
    let job = band.editors[1].project().print_of_0_2_13(&job);
    // 0.2.13 hashed both curves only up to the end of the passage.
    let [recipe, effect] = [
        "157a5c5d4e2cd2bc9ba8c7bc260b5c91905e3b159cf443e6dd3035e5e630d6b3",
        "4e04a0a73486b48ae0c0e125efb3156e82639abebc3b5fafe9dc9e9f7e431e62",
    ]
    .map(|text| text.parse::<FileHash>().unwrap().0);
    assert_eq!((job.key.recipe, job.key.effects[0].1), (recipe, effect));
    publish(&mut band.editors[1], &job, 100);
    band.sync_all();

    let anna = &band.editors[0];
    assert_eq!(exact(anna, track), [0]);
    assert_eq!(
        older(anna, track).map(|parts| parts[0].file),
        Some(hash(100))
    );
}

/// Hashes of Keys with a device of Moss and one of somebody else behind it: the recipe of its
/// notes, the key of the frozen track, and, with the device behind a recording in place of
/// the notes, the recipe of the other plug-in's print. The recipe that is stored with this one is
/// always `stored`, or 0.2.13 would not find the print.
fn hashes_behind(effect: u16, set_up: impl Fn(&mut Editor, SlotId), stored: &str) -> [String; 3] {
    let device = || {
        Device::BuiltIn(BuiltIn {
            effect,
            name: String::new(),
        })
    };
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = clip_with(&mut e, track, 0, &[]);
    let source = e.project().clip(clip).unwrap().source;
    let slot = e.add_slot(track, device(), None, None).unwrap();
    set_up(&mut e, slot);
    let echo = plugin("Echo", false);
    e.add_slot(track, echo, None, None).unwrap();
    let recipe = e.project().recipe(source, track).unwrap().full;
    let key = e.project().freeze_key(track).unwrap().own;

    let (mut band, track, ..) = duet();
    let anna = &mut band.editors[0];
    let slot = anna.add_slot(track, device(), Some(0), None).unwrap();
    set_up(anna, slot);
    band.sync_all();
    let job = jobs(&band.editors[1]).remove(0);
    assert_eq!(FileHash(job.key.recipe).to_string(), stored, "{effect}");
    [recipe, key, job.recipe].map(|hash| FileHash(hash).to_string())
}

/// Two people with different versions would take each other's files for their own sound.
#[test]
fn a_changed_effect_has_another_recipe() {
    let of_0_2_13 = [
        (
            2,
            [
                "a6ef3dc52b81c52e344864127d3cb345bfc64759e8247ea0a2b966b252490cc4",
                "fc87365715ef4c425c772885bb43b567645d216e3fad6ff0123b2331c14a17f6",
                "2fd9c57d13f579f1630c09556da98d18cc7184471d8f077290fea8ec778238e3",
            ],
        ),
        (
            5,
            [
                "ea8ee1725ff29fa2c69900625bf626dfa2af7231f310b277a9ffda93013fa870",
                "dc6b7f14e649774e89b8a35921e63c7135e1667b7a5b5d5c7c606842a99d5106",
                "a13c51c9d3d72169eac8196f341118e72a513caac9cab684ca23bba61792e526",
            ],
        ),
        (
            6,
            [
                "962d28706304525bcc7248f42593cc98ec7cc9d0e00aebc64be3f08084afb992",
                "924e7e252c100d2419f0f61a45df1ffe60dfa1b121bac056df7bf7d578a4640a",
                "07f147a837333b95622b88e8ae0e48970e86b819f31924097c9cf228c794675a",
            ],
        ),
    ];
    for (effect, of_0_2_13) in of_0_2_13 {
        let now = hashes_behind(effect, |_, _| (), of_0_2_13[2]);
        for (now, old) in now.iter().zip(of_0_2_13) {
            assert_ne!(now, old, "{effect}: {now}");
        }
    }
}

/// A Gain is on many tracks. Only its new numbers make another sound.
#[test]
fn a_plain_gain_keeps_its_recipe() {
    let turn = |e: &mut Editor, slot, knob, value| {
        e.turn_knobs(slot, &[(knob, Some(value))]).unwrap();
    };
    let old = [
        "ab56e9b62c9dc149dc00ae7a5a20221ff01f1341fbe3b5eae2ab186f5491ba94",
        "5cb8b179a6f9314ff5e2141e43f4a9fa21f4e4de8dbfb015b636c0d76e0d47bb",
        "4f12136d0e88d4901759fcca768612f161bf42d0e1692e1f7322a15035663800",
    ];
    let now = hashes_behind(0, |e, slot| turn(e, slot, 0, -6.), old[2]);
    assert_eq!(now, old);
    // 0.2.13 hears nothing of number 8, so its own hash would promise the same sound.
    let old = [
        "c8ff2690d94975446d69191ebadbc2f54a00d091982dc1089689f085aed8a250",
        "bde4a7cd3b0b651b3ee583e63c646061996fba414bd07cdceffe32e7d0ab7231",
        "33297cecf1e5ab38b429d7e5548b38f92a18ce6d70f275b636f597499ee99024",
    ];
    let now = hashes_behind(0, |e, slot| turn(e, slot, 8, -6.), old[2]);
    for (now, old) in now.iter().zip(old) {
        assert_ne!(now, old, "{now}");
    }
    let old = [
        "182caa260d1c0adc77b176d9ffe79d039325c018a74c3690394a4665222cea0a",
        "eaf2634806a1111bf0417ede3c1b089f60e72d60282832d4927c00fbd5f8e6be",
        "7ad1da1425a2c72d94900c3d588746c3dca5630a2becacc317c2d7715ee129d4",
    ];
    let draw = |e: &mut Editor, slot| {
        let line = [(0, 0.25), (4 * BAR, 0.75)];
        e.add_points(Automated::Knob(slot, 8), &line).unwrap();
    };
    let now = hashes_behind(0, draw, old[2]);
    // The file of the notes ends in front of a device that a curve moves.
    assert_eq!(now[0], old[0]);
    for (now, old) in now.iter().zip(old).skip(1) {
        assert_ne!(now, old, "{now}");
    }
}
