use super::*;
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
