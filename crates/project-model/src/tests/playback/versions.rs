//! Verify instrument render reuse and invalidation.

use crate::tests::*;
use crate::{Bpm, ClipTarget, Fit, NewVersion, RenderJob, SAMPLE_RATE, UndoScope, VersionId};

const ANYTHING: fn(&Device) -> bool = |_| true;

/// Renders everything that this person should, into files with the number `file`.
fn render(editor: &mut Editor, file: u8) -> Vec<VersionId> {
    let jobs = editor
        .project()
        .render_jobs(editor.me(), ANYTHING, |_| true);
    jobs.into_iter()
        .map(|job| {
            let version = finished(editor, &job, file);
            editor.publish_version(version).unwrap()
        })
        .collect()
}

fn finished(editor: &Editor, job: &RenderJob, file: u8) -> NewVersion {
    let bpm = editor.project().bpm();
    NewVersion {
        is_cut: job.cut.is_some(),
        source: job.source,
        slots: job.slots.clone(),
        recipe: job.recipe,
        file: hash(file),
        gain: 1.0,
        bpm,
        beat_zero: 0,
        frames: (job.length as f64 * bpm.samples_per_tick(SAMPLE_RATE)) as u64,
        length: job.length,
    }
}

/// The file that a clip plays.
fn heard(editor: &Editor, clip: ClipId) -> Option<(u8, Fit)> {
    let project = editor.project();
    let (version, fit) = project.version_for(project.clip(clip).unwrap())?;
    Some((version.file.0[0], fit))
}

/// The parts that have to be rendered now, in order. `None` is the whole source.
fn wanted(editor: &Editor) -> Vec<Option<(Ticks, Ticks)>> {
    let jobs = editor
        .project()
        .render_jobs(editor.me(), ANYTHING, |_| true);
    jobs.iter().map(|job| job.cut).collect()
}

#[test]
fn a_part_that_cuts_through_the_notes_has_a_file_of_its_own() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    let source = e.project().clip(clip).unwrap().source;
    render(&mut e, 1);
    // Until it is there, everything but the edges is right.
    e.trim_right(&[(clip, 2 * BEAT)]).unwrap();
    assert_eq!(heard(&e, clip), Some((1, Fit::Uncut)));
    assert_eq!(wanted(&e), [Some((0, 2 * BEAT))]);
    render(&mut e, 2);
    assert_eq!(heard(&e, clip), Some((2, Fit::Exact)));
    let project = e.project();
    assert_eq!(
        project.versions_of(source).count(),
        1,
        "nobody can choose it"
    );
    let whole = project.whole_version(project.clip(clip).unwrap(), 0);
    assert_eq!(whole.unwrap().0.file, hash(1));

    // Copies with the same edges use the same file, and so do passes of a loop.
    let to = |start| ClipTarget { clip, track, start };
    let copy = e.copy_clips(&[to(BAR)], false).unwrap()[0];
    let alias = e.copy_clips(&[to(2 * BAR)], true).unwrap()[0];
    e.loop_clips(&[alias], crate::Loop::Until(3 * BAR + 2 * BEAT))
        .unwrap();
    for clip in [copy, alias] {
        assert_eq!(heard(&e, clip), Some((2, Fit::Exact)));
    }
    assert!(wanted(&e).is_empty());
    // The last pass ends earlier.
    e.loop_clips(&[alias], crate::Loop::Until(3 * BAR + BEAT))
        .unwrap();
    assert_eq!(wanted(&e), [Some((0, BEAT))]);
    e.delete_clips(&[copy, alias]).unwrap();

    // What nobody hears can change without a new part.
    let last = e.project().notes(source).last().unwrap().id;
    e.delete_notes(source, &[last]).unwrap();
    assert_eq!(heard(&e, clip), Some((2, Fit::Exact)));
    assert_eq!(wanted(&e), [None]);
    e.undo(UndoScope::Edits).unwrap();

    // In another tempo, the whole one is stretched as well as the part.
    e.set_bpm(Bpm::new(90.0).unwrap()).unwrap();
    assert_eq!(heard(&e, clip), Some((2, Fit::OtherTempo)));
    assert_eq!(wanted(&e), [Some((0, 2 * BEAT)), None]);
    e.undo(UndoScope::Edits).unwrap();

    // The sound of a note that is cut on the left is not in the file either.
    e.trim_left(&[(clip, BEAT / 2)]).unwrap();
    assert_eq!(wanted(&e), [Some((BEAT / 2, 2 * BEAT))]);
    e.trim_right(&[(clip, BAR)]).unwrap();
    assert_eq!(wanted(&e), [Some((BEAT / 2, BAR))]);
    e.mute_clips(&[clip], true).unwrap();
    assert_eq!(wanted(&e), [Some((BEAT / 2, BAR))]);
}

#[test]
fn nothing_is_cut_where_notes_go_on_or_end() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let left = e.add_midi_clip(track, 0, BAR, "Verse").unwrap();
    let source = e.project().clip(left).unwrap().source;
    // The last one is held over the middle of the bar.
    let notes = [note(BEAT, BEAT, 60), note(BEAT, 2 * BEAT, 64)];
    e.add_notes(source, &notes).unwrap();
    render(&mut e, 1);
    let fit = |e: &Editor, clip| heard(e, clip).unwrap().1;
    let rings = |e: &Editor, clip| {
        let project = e.project();
        let clip = project.clip(clip).unwrap();
        let fit = project.version_for(clip).unwrap().1;
        project.rings(clip, clip.start, fit)
    };
    // There is no note before the one edge and behind the other.
    e.trim_left(&[(left, BEAT)]).unwrap();
    e.trim_right(&[(left, 3 * BEAT)]).unwrap();
    assert_eq!((fit(&e, left), rings(&e, left)), (Fit::Exact, true));
    e.trim_right(&[(left, 4 * BEAT)]).unwrap();

    let right = e.split_clips(&[left], 2 * BEAT).unwrap()[0];
    assert!(wanted(&e).is_empty());
    assert_eq!((fit(&e, left), rings(&e, left)), (Fit::Exact, false));
    assert_eq!((fit(&e, right), rings(&e, right)), (Fit::Exact, true));
    let source_part = Some((BEAT, 2 * BEAT));
    for change in [
        (|e, right| e.mute_clips(&[right], true)) as fn(&mut Editor, ClipId) -> _,
        |e, right| e.delete_clips(&[right]),
    ] {
        change(&mut e, right).unwrap();
        assert_eq!((fit(&e, left), rings(&e, left)), (Fit::Uncut, false));
        assert!(wanted(&e).contains(&source_part));
        e.undo(UndoScope::Edits).unwrap();
        assert!(wanted(&e).is_empty());
    }

    // A pedal goes up at the edge.
    e.delete_clips(&[right]).unwrap();
    e.delete_notes(source, &[e.project().notes(source)[1].id])
        .unwrap();
    render(&mut e, 2);
    assert_eq!((fit(&e, left), rings(&e, left)), (Fit::Exact, true));
    let pedal = crate::NewControl::new(BEAT, crate::ControlKind::Controller(64), 1.0);
    e.add_controls(source, &[pedal]).unwrap();
    assert_eq!(wanted(&e), [source_part, None]);
}

/// The end of the source is the end of its last bar with notes. A region whose right edge is dragged
/// further plays on until there, and with it all that somebody has drawn behind the notes.
#[test]
fn what_sounds_behind_the_notes_gets_a_file_of_its_own() {
    use crate::ControlKind::{Controller, PitchBend};
    const END: Ticks = 4 * BAR;
    let draw = |e: &mut Editor, clip, kind, range, steps: &[(Ticks, f64)]| {
        let source = e.project().clip(clip).unwrap().source;
        let steps = steps
            .iter()
            .map(|&(t, value)| (t, value, Default::default()));
        let steps: Vec<_> = steps.collect();
        e.draw_controls(source, kind, range, &steps).unwrap();
    };
    let pedal = |e: &mut Editor, clip| draw(e, clip, Controller(64), 0..BAR, &[(0, 1.0)]);
    let drag = |e: &mut Editor, clip| {
        e.trim_right(&[(clip, END)]).unwrap();
    };
    let nothing = |_: &mut Editor, _: ClipId| ();
    type Act<'a> = &'a dyn Fn(&mut Editor, ClipId);
    // What Anna does before the first file is made, what she does after it, and whether more than
    // the notes is heard then.
    let cases: [(&str, Act, Act, bool); 8] = [
        ("the pedal over the bar, then the edge", &pedal, &drag, true),
        (
            "the pedal over all four bars",
            &drag,
            &|e, clip| draw(e, clip, Controller(64), 0..END, &[(0, 1.0)]),
            true,
        ),
        (
            "a bend in the third bar",
            &drag,
            &|e, clip| draw(e, clip, PitchBend, 2 * BAR..3 * BAR, &[(2 * BAR, 0.5)]),
            true,
        ),
        (
            "expression in the third bar",
            &drag,
            &|e, clip| draw(e, clip, Controller(11), 2 * BAR..3 * BAR, &[(2 * BAR, 0.5)]),
            true,
        ),
        (
            "a knob of the plug-in in the third bar",
            &drag,
            &|e, clip| {
                let source = e.project().clip(clip).unwrap().source;
                let line = [super::knob(0, 0.0), super::knob(2 * BAR, 0.5)];
                e.add_controls(source, &line).unwrap();
            },
            true,
        ),
        (
            "a pedal that goes up with the last note",
            &|e, clip| {
                draw(
                    e,
                    clip,
                    Controller(64),
                    0..BAR,
                    &[(0, 1.0), (3 * BEAT, 0.0)],
                )
            },
            &drag,
            false,
        ),
        (
            "a pedal that goes up at the end of the bar",
            &|e, clip| {
                let source = e.project().clip(clip).unwrap().source;
                let press = |tick, amount| crate::NewControl::new(tick, Controller(64), amount);
                e.add_controls(source, &[press(0, 1.0), press(BAR, 0.0)])
                    .unwrap();
            },
            &drag,
            false,
        ),
        ("nothing but notes", &nothing, &drag, false),
    ];
    let mut wrong = Vec::new();
    for (name, before, after, is_more) in cases {
        let mut e = editor(0);
        let track = e.synth_track("Piano");
        let clip = e.chords(track, 0, BAR);
        before(&mut e, clip);
        render(&mut e, 1);
        after(&mut e, clip);
        let (jobs, first) = (wanted(&e), heard(&e, clip));
        // Then everybody has all the files that Anna's Moss makes.
        render(&mut e, 2);
        let (version, fit) = (e.project().version_for(e.project().clip(clip).unwrap())).unwrap();
        let found = (jobs.contains(&Some((0, END))), first, (version.length, fit));
        let expected = match is_more {
            true => (true, Some((1, Fit::Outdated)), (END, Fit::Exact)),
            false => (false, Some((1, Fit::Exact)), (BAR, Fit::Exact)),
        };
        if found != expected {
            let controls = e.project().performance(track).controls;
            let live: Vec<_> = controls.iter().map(|c| (c.tick, c.amount)).collect();
            wrong.push(format!("{name}: {found:?}, but Anna hears {live:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The files that older versions have made of such regions are right.
#[test]
fn what_changes_nothing_behind_the_notes_needs_no_other_file() {
    use crate::ControlKind::{Controller, PitchBend};
    const PEDAL: crate::ControlKind = Controller(64);
    const DOWN_AND_UP: &[(Ticks, f32)] = &[(0, 1.0), (BEAT, 0.0), (2 * BAR, 0.0)];
    let mut wrong = Vec::new();
    // The region is four bars long in the end.
    for (name, kind, points, is_off, is_more) in [
        (
            "a knob that moves",
            super::KNOB,
            &[(0, 0.0), (2 * BAR, 0.5)][..],
            false,
            true,
        ),
        (
            "the same with automation Off",
            super::KNOB,
            &[(0, 0.0), (2 * BAR, 0.5)],
            true,
            false,
        ),
        (
            "a knob that stands still",
            super::KNOB,
            &[(0, 0.5), (2 * BAR, 0.5)],
            false,
            false,
        ),
        (
            "a knob on its way to a point behind the region",
            super::KNOB,
            &[(0, 0.0), (6 * BAR, 0.5)],
            false,
            true,
        ),
        (
            "a knob that begins to move behind the region",
            super::KNOB,
            &[(0, 0.5), (5 * BAR, 0.5), (6 * BAR, 1.0)],
            false,
            false,
        ),
        ("the pedal goes up twice", PEDAL, DOWN_AND_UP, false, false),
        (
            "the pedal goes down again",
            PEDAL,
            &[(0, 1.0), (BEAT, 0.0), (2 * BAR, 1.0), (3 * BAR, 0.0)],
            false,
            true,
        ),
        (
            "the bend goes back twice",
            PitchBend,
            DOWN_AND_UP,
            false,
            false,
        ),
        (
            "the modulation goes back twice",
            Controller(1),
            DOWN_AND_UP,
            false,
            false,
        ),
        (
            "a keyboard that sends the same expression again",
            Controller(11),
            &[(0, 0.5), (2 * BAR, 0.5), (3 * BAR, 0.5)],
            false,
            false,
        ),
        (
            "the same expression again, and then another one",
            Controller(11),
            &[(0, 0.5), (2 * BAR, 0.5), (3 * BAR, 0.25)],
            false,
            true,
        ),
        (
            "one more step up for the same knob",
            Controller(96),
            &[(0, 1.0), (2 * BAR, 1.0)],
            false,
            true,
        ),
        // What it means depends on the parameter that was chosen before it.
        (
            "the same data entry again",
            Controller(6),
            &[(0, 0.5), (2 * BAR, 0.5)],
            false,
            true,
        ),
    ] {
        let mut e = editor(0);
        let track = e.synth_track("Piano");
        let clip = e.chords(track, 0, BAR);
        let source = e.project().clip(clip).unwrap().source;
        let controls: Vec<_> = (points.iter())
            .map(|&(tick, amount)| crate::NewControl::new(tick, kind, amount))
            .collect();
        e.add_controls(source, &controls).unwrap();
        e.ignore_automation(&[track], is_off).unwrap();
        render(&mut e, 1);
        e.trim_right(&[(clip, 4 * BAR)]).unwrap();
        let found = (wanted(&e), heard(&e, clip));
        let expected = match is_more {
            true => (vec![Some((0, 4 * BAR))], Some((1, Fit::Outdated))),
            false => (vec![], Some((1, Fit::Exact))),
        };
        if found != expected {
            wrong.push(format!("{name}: {found:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Two files would never sound quite the same at the cut.
#[test]
fn the_halves_of_a_region_that_sounds_on_behind_its_notes_share_a_file() {
    let mut e = editor(0);
    let track = e.synth_track("Piano");
    let left = e.chords(track, 0, BAR);
    let source = e.project().clip(left).unwrap().source;
    let pedal = crate::NewControl::new(0, crate::ControlKind::Controller(64), 1.0);
    e.add_controls(source, &[pedal]).unwrap();
    e.trim_right(&[(left, 4 * BAR)]).unwrap();
    // All notes are in the left half.
    let right = e.split_clips(&[left], BAR).unwrap()[0];
    assert_eq!(wanted(&e), [Some((0, 4 * BAR)), None]);
    render(&mut e, 1);
    let version = |clip| {
        let project = e.project();
        let (version, fit) = project.version_for(project.clip(clip).unwrap()).unwrap();
        (version.id, version.length, fit)
    };
    assert_eq!(version(left), version(right));
    assert_eq!((version(left).1, version(left).2), (4 * BAR, Fit::Exact));
    // Alone, it ends where the file of the whole source ends.
    e.delete_clips(&[right]).unwrap();
    assert_eq!(e.project().cut(e.project().clip(left).unwrap(), 0), None);
}

/// An arpeggio goes on until the region ends if it latches or the pedal is down, and repeats come
/// after the last note.
#[test]
fn what_midi_effects_play_behind_the_notes_is_in_a_file() {
    use crate::MidiEffect::{Arpeggiator, NoteRepeater};
    const LATCH: &[(u16, Option<f64>)] = &[(3005, Some(1.0))];
    let mut wrong = Vec::new();
    for (name, effect, knobs, is_down) in [
        ("an arpeggio", Arpeggiator, &[][..], false),
        ("an arpeggio that latches", Arpeggiator, LATCH, false),
        ("an arpeggio with the pedal", Arpeggiator, &[], true),
        ("repeats", NoteRepeater, &[], false),
    ] {
        let mut e = editor(0);
        let track = e.synth_track("Piano");
        let clip = e.chords(track, 0, BAR);
        let slot = e.insert_midi_effect(track, effect, None).unwrap();
        if !knobs.is_empty() {
            e.turn_knobs(slot, knobs).unwrap();
        }
        if is_down {
            let source = e.project().clip(clip).unwrap().source;
            let pedal = crate::NewControl::new(0, crate::ControlKind::Controller(64), 1.0);
            e.add_controls(source, &[pedal]).unwrap();
        }
        e.trim_right(&[(clip, 4 * BAR)]).unwrap();
        let p = e.project();
        let manual: Vec<_> = p.render_jobs_at(p.clip(clip).unwrap(), 0).collect();
        assert_eq!(p.render_jobs(e.me(), ANYTHING, |_| true), manual, "{name}");
        render(&mut e, 1);
        let live = e.project().performance(track).notes;
        let last = live.iter().map(|note| note.start).max().unwrap();
        let (version, fit) = (e.project().version_for(e.project().clip(clip).unwrap())).unwrap();
        if fit != Fit::Exact || version.length <= last {
            let length = version.length;
            wrong.push(format!(
                "{name}: Anna hears a note at {last}, and the {fit:?} file ends at {length}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The notes ring on through it, so their file has to be another one. All other files stay right,
/// also that of a region that begins within a note.
#[test]
fn a_change_of_tempo_behind_the_notes_counts_while_the_pedal_is_down() {
    for (is_down, from, expected) in [
        (false, 0, vec![]),
        (false, BEAT / 2, vec![]),
        (true, 0, vec![Some((0, 4 * BAR))]),
    ] {
        let mut e = editor(0);
        let track = e.synth_track("Piano");
        let clip = e.chords(track, 0, BAR);
        if is_down {
            let source = e.project().clip(clip).unwrap().source;
            let pedal = crate::NewControl::new(0, crate::ControlKind::Controller(64), 1.0);
            e.add_controls(source, &[pedal]).unwrap();
        }
        e.trim_right(&[(clip, 4 * BAR)]).unwrap();
        e.trim_left(&[(clip, from)]).unwrap();
        render(&mut e, 1);
        assert_eq!(heard(&e, clip), Some((1, Fit::Exact)));
        assert!(wanted(&e).is_empty());
        let bpm = e.project().bpm().get();
        e.add_points(
            crate::Automated::Tempo,
            &[(0, bpm), (2 * BAR, bpm), (2 * BAR + 1, bpm / 2.0)],
        )
        .unwrap();
        assert_eq!(wanted(&e), expected, "{is_down} {from}");
    }
}

/// Effects hear a region with the same notes, files and end as the ears do.
#[test]
fn what_goes_through_effects_is_cut_in_the_same_way() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let left = e.chords(track, 0, BAR);
    render(&mut e, 1);
    let sounds = |e: &Editor| -> Vec<_> {
        let passages = e.project().passages_of(track, |_| true);
        { passages.iter() }
            .map(|passage| match passage.sound {
                crate::PassageSound::Notes { version, rings, .. } => {
                    (e.project().version(version).unwrap().file, rings)
                }
                _ => panic!("no file"),
            })
            .collect()
    };
    e.split_clips(&[left], 2 * BEAT).unwrap();
    assert_eq!(sounds(&e), [(hash(1), true)], "both halves are one");
    e.undo(UndoScope::Edits).unwrap();

    let to = ClipTarget {
        clip: left,
        track,
        start: 2 * BAR,
    };
    let alias = e.copy_clips(&[to], true).unwrap()[0];
    e.trim_right(&[(alias, 2 * BAR + 2 * BEAT)]).unwrap();
    render(&mut e, 2);
    assert_eq!(sounds(&e), [(hash(1), true), (hash(2), true)]);
}

#[test]
fn every_change_of_the_sound_is_rendered_and_undo_finds_the_old_file() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    assert_eq!(heard(&e, clip), None);
    assert_eq!(render(&mut e, 1).len(), 1);
    assert_eq!(heard(&e, clip), Some((1, Fit::Exact)));
    assert_eq!(render(&mut e, 9).len(), 0, "nothing left to do");

    let synth = e.project().instrument(track).unwrap().id;
    e.set_slot_state(synth, hash(50)).unwrap();
    assert_eq!(heard(&e, clip), Some((1, Fit::Outdated)));
    render(&mut e, 2);
    assert_eq!(heard(&e, clip), Some((2, Fit::Exact)));
    let source = e.project().clip(clip).unwrap().source;
    e.add_notes(source, &[note(0, BEAT, 90)]).unwrap();
    assert_eq!(heard(&e, clip), Some((2, Fit::Outdated)));
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(heard(&e, clip), Some((2, Fit::Exact)));
    e.set_bpm(Bpm::new(90.0).unwrap()).unwrap();
    assert_eq!(heard(&e, clip), Some((2, Fit::OtherTempo)));

    // Arranging is not rendering.
    e.undo(UndoScope::Edits).unwrap();
    e.split_clips(&[clip], BEAT).unwrap();
    e.set_clip_gain(&[clip], -6.0).unwrap();
    e.set_volume(track, -6.0).unwrap();
    e.add_slot(track, plugin("EQ", false), None, None).unwrap();
    let eq = e.project().slots(track)[1].id;
    assert_eq!(
        render(&mut e, 3).len(),
        1,
        "the effect is mine, so it counts"
    );
    e.bypass_slot(eq, true).unwrap();
    assert_eq!(heard(&e, clip), Some((2, Fit::Exact)), "as if it were gone");
    check(&e);
}

#[test]
fn a_copy_uses_the_file_of_the_original() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    render(&mut e, 1);
    let target = ClipTarget {
        clip,
        track,
        start: BAR,
    };
    let copy = e.copy_clips(&[target], false).unwrap()[0];
    assert_eq!(heard(&e, copy), Some((1, Fit::Exact)));
    // Until its own sound is there, it plays that of the original.
    let source = e.project().clip(copy).unwrap().source;
    e.add_notes(source, &[note(0, BEAT, 90)]).unwrap();
    assert_eq!(heard(&e, copy), Some((1, Fit::Outdated)));
    render(&mut e, 2);
    assert_eq!(heard(&e, copy), Some((2, Fit::Exact)));
    assert_eq!(heard(&e, clip), Some((1, Fit::Exact)));
}

#[test]
fn a_region_can_stay_with_an_old_version() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    let old = render(&mut e, 1)[0];
    e.pin_version(clip, Some(old)).unwrap();
    let source = e.project().clip(clip).unwrap().source;
    e.add_notes(source, &[note(BAR, BAR, 90)]).unwrap();
    assert_eq!(heard(&e, clip), Some((1, Fit::Pinned)));
    assert_eq!(e.span(clip), (0, BAR), "it ends where its version ends");
    assert!(render(&mut e, 2).is_empty(), "nobody hears the new one");
    e.pin_version(clip, None).unwrap();
    assert_eq!(e.span(clip), (0, 2 * BAR));
    render(&mut e, 2);
    assert_eq!(heard(&e, clip), Some((2, Fit::Exact)));
    let versions = e.project().versions_of(source).map(|v| v.file.0[0]);
    assert_eq!(versions.collect::<Vec<_>>(), [1, 2]);
}

#[test]
fn an_alias_on_another_instrument_does_not_borrow_its_old_sound() {
    let mut e = editor(0);
    let lead = e.synth_track("Serum");
    let pad = e.synth_track("Diva");
    let clip = e.chords(lead, 0, BAR);
    let target = ClipTarget {
        clip,
        track: pad,
        start: 0,
    };
    let alias = e.copy_clips(&[target], true).unwrap()[0];
    let jobs = e.project().render_jobs(e.me(), ANYTHING, |_| true);
    for (file, job) in (1..).zip(&jobs) {
        let version = finished(&e, job, file);
        e.publish_version(version).unwrap();
    }
    assert_eq!(heard(&e, clip), Some((1, Fit::Exact)));
    assert_eq!(heard(&e, alias), Some((2, Fit::Exact)));
    let source = e.project().clip(clip).unwrap().source;
    e.add_notes(source, &[note(0, BEAT, 90)]).unwrap();
    // The newest is from the pad, but the lead keeps its own.
    assert_eq!(heard(&e, clip), Some((1, Fit::Outdated)));
    assert_eq!(heard(&e, alias), Some((2, Fit::Outdated)));
}

#[test]
fn the_owner_renders_and_others_stand_in_while_they_are_away() {
    let mut band = Band::new(2);
    let track = band.editors[0].synth_track("Serum");
    band.editors[0].chords(track, 0, BAR);
    band.editors[1]
        .add_slot(track, plugin("Delay", false), None, None)
        .unwrap_err();
    band.sync_all();
    band.editors[1]
        .add_slot(track, plugin("Delay", false), None, None)
        .unwrap();
    band.sync_all();
    let (anna, ben) = (person(0).id, person(1).id);
    let project = band.editors[1].project();
    // The effect behind it is Ben's, so it is a segment of its own.
    assert_eq!(project.first_segment(track).len(), 1);
    let has = |name: &'static str| move |device: &Device| device.name() == name;
    let jobs = |me, can_run: &dyn Fn(&Device) -> bool, online: bool| {
        project.render_jobs(me, can_run, |_| online).len()
    };
    assert_eq!(jobs(anna, &has("Serum"), true), 1);
    assert_eq!(jobs(anna, &has("Diva"), true), 0);
    assert_eq!(jobs(ben, &has("Serum"), true), 0);
    assert_eq!(jobs(ben, &has("Serum"), false), 1);
    assert_eq!(jobs(ben, &has("Korg"), false), 0);
}

#[test]
fn without_an_instrument_there_is_no_sound() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    render(&mut e, 1);
    let synth = e.project().instrument(track).unwrap().id;
    e.remove_slot(synth).unwrap();
    assert_eq!(heard(&e, clip), None);
    assert!(render(&mut e, 2).is_empty());
}

#[test]
fn a_new_version_marks_every_track_that_can_play_it() {
    let mut e = editor(0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    let twin = e.duplicate_track(track, ANYTHING).unwrap();
    let target = ClipTarget {
        clip,
        track: twin,
        start: BAR,
    };
    let copy = e.copy_clips(&[target], false).unwrap()[0];
    e.take_dirty();
    assert_eq!(render(&mut e, 1).len(), 1, "both sound the same");
    assert_eq!(heard(&e, copy), Some((1, Fit::Exact)));
    assert_eq!(e.take_dirty().tracks, [track, twin].into());
}

#[test]
fn ignored_parameters_use_the_original_file() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = e.chords(track, 0, BAR);
    let source = e.project().clip(clip).unwrap().source;
    let original = e.project().recipe(source, track).unwrap();
    // Moss recipe 2, before region automation.
    assert_eq!(
        original.full,
        [
            149, 125, 82, 251, 61, 164, 88, 56, 152, 44, 231, 8, 146, 232, 62, 217, 145, 22, 102,
            60, 159, 136, 31, 186, 16, 15, 36, 128, 39, 201, 185, 15
        ]
    );
    render(&mut e, 1);
    let of = crate::Automated::Parameter(e.project().instrument(track).unwrap().id, 7);
    e.add_points(of, &[(BEAT, 0.25)]).unwrap();
    assert_eq!(heard(&e, clip), Some((1, Fit::Outdated)));
    e.ignore_automation(&[track], true).unwrap();
    assert_eq!(heard(&e, clip), Some((1, Fit::Exact)));
    let point = e.project().points(of)[0];
    e.move_points(
        of,
        &[crate::Point {
            tick: 2 * BEAT,
            ..point
        }],
    )
    .unwrap();
    assert_eq!(e.project().recipe(source, track), Some(original));
    assert!(render(&mut e, 2).is_empty());
}

#[test]
fn aliases_inherit_the_parameter_at_each_start() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = e.chords(track, 0, BAR);
    let alias = e
        .copy_clips(
            &[ClipTarget {
                clip,
                track,
                start: 2 * BAR,
            }],
            true,
        )
        .unwrap()[0];
    let of = crate::Automated::Parameter(e.project().instrument(track).unwrap().id, 7);
    e.chords(track, BAR, BAR);
    e.add_points(of, &[(BAR, 0.25), (BAR + BEAT, 0.75)])
        .unwrap();
    let jobs = e.project().render_jobs(e.me(), ANYTHING, |_| true);
    assert_eq!(jobs.len(), 3);
    for (file, job) in (1..).zip(&jobs) {
        e.publish_version(finished(&e, job, file)).unwrap();
    }
    assert_eq!(heard(&e, clip), Some((1, Fit::Exact)));
    assert_eq!(heard(&e, alias), Some((3, Fit::Exact)));
    e.set_bpm(Bpm::new(90.0).unwrap()).unwrap();
    assert_eq!(heard(&e, alias), Some((3, Fit::OtherTempo)));
    e.add_points(of, &[(BAR + 2 * BEAT, 0.5)]).unwrap();
    assert_eq!(heard(&e, alias), Some((3, Fit::Outdated)));
    e.ignore_automation(&[track], true).unwrap();
    assert_eq!(heard(&e, alias), Some((1, Fit::OtherTempo)));
}

#[test]
fn a_borrowed_instrument_supplies_its_own_lanes_and_invalidates_the_borrower() {
    let mut band = Band::new(2);
    let a = &mut band.editors[0];
    let track = a.synth_track("Keys");
    let knob = crate::Automated::Parameter(a.project().instrument(track).unwrap().id, 7);
    a.chords(track, 0, BAR);
    let clip = a.chords(track, BAR, BAR);
    a.add_points(knob, &[(0, 0.25)]).unwrap();
    let empty = band.editors[1].add_track(TrackKind::Instrument, "", None);
    let other = empty.unwrap();
    band.sync_all();
    band.editors[1]
        .move_clips(&[ClipTarget {
            clip,
            track: other,
            start: BAR,
        }])
        .unwrap();
    band.sync_all();
    let a = &mut band.editors[0];
    let job = |e: &Editor| {
        e.project()
            .render_job(e.project().clip(clip).unwrap())
            .unwrap()
    };
    let first = job(a);
    assert_eq!(first.sound_from, track);
    assert_eq!(first.initial.values().copied().collect::<Vec<_>>(), [0.25]);
    a.take_dirty();
    a.add_points(knob, &[(BEAT, 0.5)]).unwrap();
    assert_ne!(job(a).recipe, first.recipe);
    assert!(a.take_dirty().tracks.contains(&other));
    band.sync_all();
}

#[test]
fn midi_effect_render_jobs_follow_the_instrument_that_plays_each_region() {
    use crate::MidiEffect::{Arpeggiator, Chord};
    let mut band = Band::new(2);
    let a = &mut band.editors[0];
    let keys = a.synth_track("Keys");
    let organ = a.synth_track("Organ");
    a.insert_midi_effect(keys, Arpeggiator, None).unwrap();
    let chord = a.insert_midi_effect(organ, Chord, None).unwrap();
    a.set_midi_chord(chord, 60, &[36, 72]).unwrap();
    let on_keys = a.chords(keys, 0, 2 * BAR);
    let from_keys = a.chords(keys, BAR, BAR);
    let from_organ = a.chords(organ, BAR, BAR);
    let b = &mut band.editors[1];
    let empty = b.add_track(TrackKind::Instrument, "", None).unwrap();
    band.sync_all();
    band.editors[1]
        .move_clips(&[from_keys, from_organ].map(|clip| ClipTarget {
            clip,
            track: empty,
            start: BAR,
        }))
        .unwrap();
    band.sync_all();

    let a = &band.editors[0];
    let project = a.project();
    for (id, sound_from) in [(from_keys, keys), (from_organ, organ)] {
        let clip = project.clip(id).unwrap();
        assert_eq!((clip.track, clip.sound_from), (empty, sound_from));
    }
    let expected: Vec<_> = [on_keys, from_keys, from_organ]
        .into_iter()
        .flat_map(|id| {
            let clip = project.clip(id).unwrap();
            project.render_jobs_at(clip, clip.start)
        })
        .collect();
    assert_eq!(project.render_jobs(a.me(), ANYTHING, |_| true), expected);
}

#[test]
fn muted_and_pinned_regions_do_not_feed_other_regions_midi_effects() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let live = e.chords(track, BAR, BAR);
    let muted = e.chords(track, 0, 2 * BAR);
    let pinned = e.chords(track, 0, 3 * BAR);
    let p = e.project();
    let job = p.render_job(p.clip(pinned).unwrap()).unwrap();
    let version = e.publish_version(finished(&e, &job, 1)).unwrap();
    e.pin_version(pinned, Some(version)).unwrap();
    e.mute_clips(&[muted], true).unwrap();
    e.insert_midi_effect(track, crate::MidiEffect::Arpeggiator, None)
        .unwrap();

    let p = e.project();
    let expected = [live, muted].map(|id| p.render_job(p.clip(id).unwrap()).unwrap());
    assert!(expected.iter().all(|job| {
        job.midi_notes
            .as_ref()
            .is_some_and(|notes| !notes.is_empty())
    }));
    assert_eq!(p.render_jobs(e.me(), ANYTHING, |_| true), expected);
}

#[test]
fn a_pickup_of_silence_does_not_shift_the_release_file() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = e.chords(track, BAR, BAR);
    e.trim_left(&[(clip, 0)]).unwrap();
    e.trim_right(&[(clip, BAR + BEAT / 2)]).unwrap();
    let c = e.project().clip(clip).unwrap();
    assert_eq!(c.source_start, -BAR);
    // The renderer starts at zero. A negative file start would put beat
    // zero a bar into a file that is only half a beat long.
    assert_eq!(wanted(&e), [Some((0, BEAT / 2)), None]);
    e.trim_right(&[(clip, BEAT)]).unwrap();
    assert_eq!(
        wanted(&e),
        [None],
        "the entire window precedes the first note"
    );
}

#[test]
fn harmony_and_colours_leave_the_render_alone() {
    let mut e = editor(0);
    let track = e.synth_track("Keys");
    let clip = e.chords(track, 0, BAR);
    let source = e.project().clip(clip).unwrap().source;
    let original = e.project().recipe(source, track).unwrap();
    render(&mut e, 1);
    let marker = e.add_marker(0, "").unwrap();
    let section = e.add_song_section("", BAR).unwrap();
    e.set_signature(BEAT, crate::TimeSignature::new(3, 4))
        .unwrap();
    e.take_dirty();
    e.add_chord(BEAT, None, crate::Chord::parse("F").unwrap())
        .unwrap();
    e.set_key(BEAT, crate::KeySignature::parse("G"), true)
        .unwrap();
    e.colour_markers(&[marker], Some(0x123456)).unwrap();
    e.colour_song_sections(&[section], Some(0x123456)).unwrap();
    assert_eq!(
        e.take_dirty(),
        crate::Dirty {
            other: true,
            ..Default::default()
        }
    );
    assert_eq!(e.project().recipe(source, track), Some(original));
    assert_eq!(heard(&e, clip), Some((1, Fit::Exact)));
    assert!(render(&mut e, 2).is_empty());
}

#[test]
fn either_person_can_move_and_copy_to_the_other_instrument() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let from = anna.synth_track("Organ");
    let to = anna.synth_track("Piano");
    let clip = anna.chords(from, 0, BAR);
    render(anna, 1);
    band.sync_all();
    let ben = &mut band.editors[1];
    let target = ClipTarget {
        clip,
        track: to,
        start: 0,
    };
    let copy = ben.copy_clips(&[target], false).unwrap()[0];
    ben.move_clips(&[ClipTarget {
        start: BAR,
        ..target
    }])
    .unwrap();
    band.sync_all();
    for e in &band.editors {
        for id in [clip, copy] {
            assert_eq!(e.project().clip(id).unwrap().sound_from, to);
            assert!(!heard(e, id).is_some_and(|(_, fit)| fit.is_right()));
        }
    }
    let anna = &mut band.editors[0];
    assert_eq!(render(anna, 2).len(), 1);
    anna.delete_tracks(&[from]).unwrap();
    band.sync_all();
    for id in [clip, copy] {
        assert_eq!(heard(&band.editors[1], id), Some((2, Fit::Exact)));
    }
}

/// What stays on a track of mine must not be locked by the half that has gone.
#[test]
fn half_of_my_region_goes_to_somebody_elses_instrument_with_its_own_notes() {
    let mut band = Band::new(2);
    let to = band.editors[0].synth_track("Piano");
    band.sync_all();
    let ben = &mut band.editors[1];
    let from = ben.synth_track("Organ");
    let left = ben.chords(from, 0, 2 * BAR);
    let right = ben.split_clips(&[left], BAR).unwrap()[0];
    let right = ben.split_clips(&[right], BAR + BEAT).unwrap()[0];
    let last = ben.split_clips(&[right], BAR + 2 * BEAT).unwrap()[0];
    let source = |e: &Editor, clip| e.project().clip(clip).unwrap().source;
    let there = |e: &Editor, clip| ClipTarget {
        clip,
        track: to,
        start: e.project().clip(clip).unwrap().start,
    };
    ben.move_clips(&[there(ben, right), there(ben, last)])
        .unwrap();
    assert_ne!(source(ben, right), source(ben, left));
    assert_eq!(source(ben, right), source(ben, last), "they play on");
    ben.add_notes(source(ben, left), &[note(0, BEAT, 90)])
        .unwrap();
    let piano = source(ben, right);
    assert!(ben.add_notes(piano, &[note(0, BEAT, 90)]).is_err());
    ben.undo(UndoScope::Edits).unwrap();
    ben.undo(UndoScope::Edits).unwrap();
    assert_eq!(source(ben, right), source(ben, left));
}
