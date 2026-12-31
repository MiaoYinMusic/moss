//! Playback and rendering of regions on the main track of a Summing Stack.

use super::*;
use crate::tests::stack_regions::{placed_on, source, summing_stack, target};
use crate::{
    Automated, Dirty, Fit, MidiEffect, NewMidiTake, NewPrint, PassageSound, RenderJob, SAMPLE_RATE,
    StackKind, UndoScope::Edits, offer_stack_regions,
};

/// The pedal, and the volume, which stays where it was in the regions after this one.
fn pedal(e: &mut Editor, clip: ClipId) {
    let [pedal, volume] = [64, 7].map(ControlKind::Controller);
    e.add_controls(
        source(e, clip),
        &[
            NewControl::new(0, pedal, 1.),
            NewControl::new(BEAT, volume, 0.5),
            NewControl::new(2 * BEAT, pedal, 0.),
        ],
    )
    .unwrap();
}

fn rack(e: &mut Editor) -> ([TrackId; 4], TrackId, TrackId) {
    let [keys, pad, strings, bass] = ["Keys", "Pad", "Strings", "Bass"].map(|n| e.synth_track(n));
    let folder = e
        .create_track_stack(&[pad], StackKind::Folder, "Pads")
        .unwrap();
    let inner = summing_stack(e, &[strings]);
    let main = summing_stack(e, &[keys, folder, inner]);
    e.insert_midi_effect(keys, MidiEffect::Arpeggiator, None)
        .unwrap();
    e.chords(pad, BAR, 2 * BAR);
    let own = e.chords(strings, 0, BAR);
    pedal(e, own);
    ([keys, pad, strings, bass], folder, main)
}

fn compare(e: &Editor, twin: &Editor, tracks: [TrackId; 4]) {
    check(e);
    check(twin);
    for track in tracks {
        let (p, q) = (e.project(), twin.project());
        assert_eq!(p.performance(track), q.performance(track), "{track:?}");
        assert_eq!(p.freeze_end(track), q.freeze_end(track), "{track:?}");
        assert_eq!(p.freeze_key(track), q.freeze_key(track), "{track:?}");
        let recipes = |p: &Project| {
            let mut all = Vec::new();
            for clip in p.played_on(track) {
                for (start, end) in clip.passes() {
                    let jobs: Vec<_> = p.render_jobs_at(clip, start).collect();
                    assert!(!jobs.is_empty());
                    all.extend(
                        jobs.into_iter()
                            .map(|j| (start, end, j.cut, j.recipe, j.length)),
                    );
                }
            }
            all.sort_unstable();
            all
        };
        assert_eq!(recipes(p), recipes(q), "{track:?}");
        let alone = |p: &Project| {
            let mut clips: Vec<_> = p.played_on(track).collect();
            clips.sort_by_key(|c| (c.start, c.repeats_until, p.notes(c.source).len()));
            let alone = clips.into_iter().map(|clip| {
                let before = p.controllers_before(clip);
                (clip.start, before, p.performance_alone(&[clip]))
            });
            alone.collect::<Vec<_>>()
        };
        assert_eq!(alone(p), alone(q), "{track:?}");
    }
}

#[test]
fn a_region_on_the_main_track_sounds_like_a_copy_on_each_instrument() {
    offer_stack_regions();
    let (mut e, mut twin) = (editor(0), editor(0));
    let (tracks, folder, main) = rack(&mut e);
    assert_eq!(rack(&mut twin), (tracks, folder, main));
    let [keys, pad, strings, bass] = tracks;
    let clip = e.chords(main, BAR, BAR);
    let seed = twin.chords(bass, BAR, BAR);
    let copies = [keys, pad, strings].map(|track| {
        let copy = twin.copy_clips(&[target(seed, track, BAR)], false).unwrap()[0];
        assert_ne!(source(&twin, copy), source(&twin, seed));
        copy
    });
    assert_ne!(source(&twin, copies[0]), source(&twin, copies[1]));
    twin.delete_clips(&[seed]).unwrap();
    assert_eq!(
        e.project().players(main).collect::<Vec<_>>(),
        [keys, pad, strings]
    );
    assert_eq!(
        e.project().recipe(source(&e, clip), keys),
        twin.project().recipe(source(&twin, copies[0]), keys)
    );
    compare(&e, &twin, tracks);

    let add = |e: &mut Editor, clip| {
        e.add_notes(source(e, clip), &[note(BEAT / 2, BEAT, 90)])
            .unwrap();
    };
    add(&mut e, clip);
    for copy in copies {
        add(&mut twin, copy);
    }
    compare(&e, &twin, tracks);

    let move_note = |e: &mut Editor, clip| {
        let source = source(e, clip);
        let id = e
            .project()
            .notes(source)
            .iter()
            .find(|n| n.key == 90)
            .unwrap()
            .id;
        e.move_notes(source, &[id], BEAT / 4, 1).unwrap();
    };
    move_note(&mut e, clip);
    for copy in copies {
        move_note(&mut twin, copy);
    }
    compare(&e, &twin, tracks);

    pedal(&mut e, clip);
    for copy in copies {
        pedal(&mut twin, copy);
    }
    compare(&e, &twin, tracks);

    e.move_tracks_to(&[bass], Some(main), None).unwrap();
    twin.move_tracks_to(&[bass], Some(main), None).unwrap();
    let bass_copy = twin
        .copy_clips(&[target(copies[0], bass, BAR)], false)
        .unwrap()[0];
    compare(&e, &twin, tracks);

    e.move_tracks_to(&[folder], None, None).unwrap();
    twin.group("Move Folder Out", |twin| {
        twin.move_tracks_to(&[folder], None, None)?;
        twin.delete_clips(&[copies[1]])
    })
    .unwrap();
    compare(&e, &twin, tracks);
    e.undo(Edits).unwrap();
    twin.undo(Edits).unwrap();
    compare(&e, &twin, tracks);
    e.redo(Edits).unwrap();
    twin.redo(Edits).unwrap();
    compare(&e, &twin, tracks);

    let below = [(keys, copies[0]), (strings, copies[2]), (bass, bass_copy)];
    let ids = below.map(|(_, id)| id);
    e.move_clips(&[target(clip, main, 2 * BAR)]).unwrap();
    twin.move_clips(&below.map(|(track, id)| target(id, track, 2 * BAR)))
        .unwrap();
    compare(&e, &twin, tracks);
    e.mute_clips(&[clip], true).unwrap();
    twin.mute_clips(&ids, true).unwrap();
    compare(&e, &twin, tracks);

    let next = e.chords(main, 6 * BAR, BAR);
    let next_below = below.map(|(track, _)| (track, twin.chords(track, 6 * BAR, BAR)));
    e.loop_clips(&[clip], Loop::UntilNext).unwrap();
    twin.loop_clips(&ids, Loop::UntilNext).unwrap();
    compare(&e, &twin, tracks);
    e.mute_clips(&[clip], false).unwrap();
    twin.mute_clips(&ids, false).unwrap();
    compare(&e, &twin, tracks);
    e.move_clips(&[target(next, main, 7 * BAR)]).unwrap();
    twin.move_clips(&next_below.map(|(track, id)| target(id, track, 7 * BAR)))
        .unwrap();
    assert_eq!(
        e.project().played(clip, keys).unwrap().repeats_until,
        7 * BAR
    );
    compare(&e, &twin, tracks);
    let bpm = Bpm::new(105.).unwrap();
    e.set_bpm(bpm).unwrap();
    twin.set_bpm(bpm).unwrap();
    compare(&e, &twin, tracks);
}

#[test]
fn an_effect_of_a_friend_gets_the_notes_after_the_midi_effects() {
    offer_stack_regions();
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let track = anna.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    anna.add_slot(
        track,
        Device::Instrument {
            number: 0,
            name: "Synth".into(),
        },
        None,
        None,
    )
    .unwrap();
    let main = summing_stack(anna, &[track]);
    let transpose = anna
        .insert_midi_effect(track, MidiEffect::Transposer, None)
        .unwrap();
    anna.turn_knobs(transpose, &[(3020, Some(12.))]).unwrap();
    let clip = anna.chords(track, 0, BAR);
    band.sync_all();
    band.editors[1]
        .add_slot(track, plugin("Compressor", false), None, None)
        .unwrap();
    band.sync_all();

    let job = |ben: &Editor| {
        let p = ben.project();
        let [job]: [_; 1] = p
            .print_jobs(ben.me(), |_| true, |_| true, |_, _| false)
            .try_into()
            .unwrap();
        assert_eq!(job.passage.track, track);
        let music = p.live_performance(&job.passage).unwrap();
        assert_eq!(
            music.notes.iter().map(|n| n.key).collect::<Vec<_>>(),
            [72, 73, 74, 75]
        );
        job
    };
    let below = job(&band.editors[1]);
    band.editors[0]
        .move_clips(&[target(clip, main, 0)])
        .unwrap();
    band.sync_all();
    let ben = &mut band.editors[1];
    let above = job(ben);
    assert_eq!(above.recipe, below.recipe);
    let print = ben
        .publish_print(&NewPrint {
            job: above,
            file: hash(24),
            gain: 1.,
            bpm: ben.project().bpm(),
            frames: 96_000,
        })
        .unwrap();
    assert_eq!(ben.project().print(print).unwrap().file, hash(24));
    check(ben);
}

fn publish(e: &mut Editor, job: &RenderJob, file: u8) -> VersionId {
    let bpm = e.project().bpm();
    e.publish_version_with_tempo(
        NewVersion {
            is_cut: job.cut.is_some(),
            source: job.source,
            slots: job.slots.clone(),
            recipe: job.recipe,
            file: hash(file),
            gain: 1.,
            bpm,
            beat_zero: 0,
            frames: (job.length as f64 * bpm.samples_per_tick(SAMPLE_RATE)).ceil() as u64,
            length: job.length,
        },
        &job.tempo,
    )
    .unwrap()
}

#[test]
fn the_gain_of_a_main_region_is_heard_while_it_is_dragged() {
    offer_stack_regions();
    let mut e = editor(0);
    let tracks = ["Keys", "Pad"].map(|name| e.synth_track(name));
    let main = summing_stack(&mut e, &tracks);
    let clip = e.chords(main, 0, BAR);
    let jobs = e.project().render_jobs(e.me(), |_| true, |_| true);
    assert_eq!(jobs.len(), 2);
    for (file, job) in (1..).zip(jobs.iter()) {
        publish(&mut e, job, file);
    }
    let gain_of = |p: &Project, track| {
        let [passage] = &p.passages(track)[..] else {
            panic!("one passage expected on {track:?}");
        };
        let PassageSound::Notes {
            gain_db,
            fit: Fit::Exact,
            ..
        } = passage.sound
        else {
            panic!("an exact file is expected on {track:?}");
        };
        gain_db
    };
    let gains = [(clip, -6.)].into();
    let preview = e.project().with_clip_gains(&gains);
    assert_eq!(tracks.map(|t| gain_of(e.project(), t)), [0.; 2]);
    assert_eq!(tracks.map(|t| gain_of(&preview, t)), [-6.; 2]);
    e.set_clip_gains(&gains).unwrap();
    assert_eq!(&preview, e.project());
    check(&e);
}

#[test]
fn plug_in_curves_rest_on_the_main_track_and_come_back_below() {
    offer_stack_regions();
    let mut e = editor(0);
    let [keys, pad] = ["Keys", "Pad"].map(|name| e.synth_track(name));
    let main = summing_stack(&mut e, &[keys, pad]);
    let clip = e.chords(keys, 2 * BAR, BAR);
    let filters = [keys, pad].map(|track| {
        e.add_slot(track, plugin("Filter", false), None, None)
            .unwrap()
    });
    let of = Automated::Parameter(filters[0], 7);
    let kind = e.project().parameter_kind(filters[0], 7).unwrap();
    let part = |e: &Editor, track| {
        let c = e.project().played(clip, track).unwrap();
        e.project().render_jobs_at(c, c.start).collect::<Vec<_>>()
    };
    let keys_of = |e: &Editor| [keys, pad].map(|t| e.project().freeze_key(t).unwrap());
    let placed_up = target(clip, main, 2 * BAR);
    // A long window would need a part if the curve behind the source were heard.
    e.trim_right(&[(clip, 4 * BAR)]).unwrap();
    e.move_clips(&[placed_up]).unwrap();
    let plain = [keys, pad].map(|t| part(&e, t));
    assert!(
        plain
            .iter()
            .all(|jobs| jobs.len() == 1 && jobs[0].cut.is_none())
    );
    let freeze = keys_of(&e);
    e.undo(Edits).unwrap();
    e.add_controls(
        source(&e, clip),
        &[
            NewControl::new(0, kind, 0.25),
            NewControl::new(BEAT, kind, 0.75),
            NewControl::new(BAR + BEAT, kind, 0.5),
        ],
    )
    .unwrap();
    let below = e.project().curve(of).unwrap().clone();
    let with_curves = part(&e, keys);
    assert_eq!(with_curves.len(), 2);
    assert_ne!(with_curves[1].recipe, plain[0][0].recipe);

    e.move_clips(&[placed_up]).unwrap();
    assert_eq!([keys, pad].map(|t| part(&e, t)), plain);
    assert_eq!(keys_of(&e), freeze);
    for (track, filter) in [keys, pad].into_iter().zip(filters) {
        let p = e.project();
        let of = Automated::Parameter(filter, 7);
        assert_eq!(p.curve(of), None);
        assert!(p.points(of).is_empty());
        assert!(p.performance(track).parameters.is_empty());
        assert_eq!(p.performance(track).notes.len(), 4);
    }
    // What an earlier region of Keys has done to the knob is heard on, live and in the file.
    let earlier = e.chords(keys, 0, BAR);
    e.add_points(of, &[(0, 0.5)]).unwrap();
    let moved = part(&e, keys);
    assert_eq!(moved[0].initial.get(&kind), Some(&0.5));
    assert_ne!(moved[0].recipe, plain[0][0].recipe);
    assert_eq!(part(&e, pad), plain[1]);
    e.delete_clips(&[earlier]).unwrap();
    assert_eq!(part(&e, keys), plain[0]);

    let effect = e
        .add_slot(keys, plugin("Filter", false), Some(0), None)
        .unwrap();
    e.move_slot(effect, pad, 0).unwrap();
    assert_eq!(e.project().slot(effect).unwrap().track, pad);
    e.remove_slot(effect).unwrap();
    assert_eq!([keys, pad].map(|t| part(&e, t)), plain);

    e.move_clips(&[target(clip, keys, 2 * BAR)]).unwrap();
    assert_eq!(e.project().curve(of), Some(&below));
    assert_eq!(part(&e, keys), with_curves);
    check(&e);
}

#[test]
fn a_resting_curve_behind_the_end_of_a_region_does_not_call_for_a_part() {
    offer_stack_regions();
    let mut e = editor(0);
    let keys = e.synth_track("Keys");
    let main = summing_stack(&mut e, &[keys]);
    let filter = plugin("Filter", false);
    let filter = e.add_slot(keys, filter, None, None).unwrap();
    let clip = e.add_midi_clip(main, 0, 2 * BAR, "Riff").unwrap();
    let notes = source(&e, clip);
    e.add_notes(notes, &[note(0, BEAT, 60)]).unwrap();
    e.trim_right(&[(clip, BAR)]).unwrap();
    let whole = |e: &Editor| {
        let p = e.project();
        let clip = p.played(clip, keys).unwrap();
        (p.cut(clip, 0).is_none(), p.recipe_for(clip))
    };
    let plain = whole(&e);
    assert!(plain.0);

    let kind = e.project().parameter_kind(filter, 7).unwrap();
    let curve = [NewControl::new(BAR + BEAT, kind, 0.5)];
    e.add_controls(notes, &curve).unwrap();
    assert_eq!(whole(&e), plain);
    e.move_clips(&[target(clip, keys, 0)]).unwrap();
    assert!(!whole(&e).0);
}

#[test]
fn the_halves_of_a_main_region_share_a_whole_render_on_each_player() {
    offer_stack_regions();
    let mut e = editor(0);
    let tracks = ["Keys", "Pad"].map(|name| e.synth_track(name));
    let main = summing_stack(&mut e, &tracks);
    let left = clip_with(&mut e, main, 0, &[note(0, 2 * BAR, 60)]);
    let original = tracks.map(|t| e.project().recipe(source(&e, left), t).unwrap());
    let right = e.split_clips(&[left], BAR).unwrap()[0];
    for (track, recipe) in tracks.into_iter().zip(original) {
        let p = e.project();
        for id in [left, right] {
            let played = p.played(id, track).unwrap();
            let cuts: Vec<_> = p
                .render_jobs_at(played, played.start)
                .map(|job| job.cut)
                .collect();
            assert_eq!(cuts, [None]);
        }
        assert_eq!(p.recipe(source(&e, left), track), Some(recipe));
        assert_eq!(super::played(&e, track), [(0, 2 * BAR, 60)]);
    }
    check(&e);
}

/// A template needs the files of all takes, also of those that nobody hears now.
#[test]
fn the_halves_of_a_main_region_stay_one_with_another_take() {
    offer_stack_regions();
    let mut e = editor(0);
    let keys = e.synth_track("Keys");
    let main = summing_stack(&mut e, &[keys]);
    let takes = [60, 64].map(|key| NewMidiTake {
        start: 0,
        end: 2 * BAR,
        notes: vec![note(0, 2 * BAR, key)],
        ..Default::default()
    });
    let left = e.record_midi_takes(main, None, &takes, Some(1)).unwrap();
    let right = e.split_clips(&[left], BAR).unwrap()[0];
    e.choose(right, 0).unwrap();
    let p = e.project();
    let of = |id| p.played(id, keys).unwrap().source;
    assert_ne!(of(left), of(right));
    let as_right = crate::Clip {
        source: of(right),
        ..p.played(left, keys).unwrap().clone()
    };
    assert_eq!(p.cut(&as_right, 0), None);
    assert_eq!(p.recipe_for(&as_right), p.recipe(of(right), keys));
    check(&e);
}

#[test]
fn a_side_chain_waits_for_the_file_of_a_main_region() {
    offer_stack_regions();
    let mut e = editor(0);
    let keys = e.synth_track("Keys");
    let main = summing_stack(&mut e, &[keys]);
    e.chords(main, 0, BAR);
    assert_eq!(e.project().detector_passages(keys, 0, BAR), None);
    let jobs = e.project().render_jobs(e.me(), |_| true, |_| true);
    publish(&mut e, &jobs[0], 1);
    let heard = e.project().detector_passages(keys, 0, BAR).unwrap();
    assert_eq!(heard.len(), 1);
}

#[test]
fn an_effect_takes_the_older_file_of_a_main_region_once_its_owner_is_away() {
    offer_stack_regions();
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let keys = anna.synth_track("Keys");
    let main = summing_stack(anna, &[keys]);
    let clip = anna.chords(main, 0, BAR);
    let job = anna.project().render_jobs(anna.me(), |_| true, |_| true);
    publish(anna, &job[0], 1);
    band.sync_all();
    let ben = &mut band.editors[1];
    let compressor = plugin("Compressor", false);
    ben.add_slot(keys, compressor, None, None).unwrap();
    ben.add_notes(source(ben, clip), &[note(BEAT, BEAT, 90)])
        .unwrap();

    let jobs = |is_online: bool| {
        let p = ben.project();
        let jobs = p.print_jobs(ben.me(), |_| true, |_| is_online, |_, _| false);
        jobs.len()
    };
    assert_eq!([true, false].map(jobs), [0, 1]);
}

#[test]
fn an_alias_on_the_main_track_does_not_hold_the_plug_ins_of_a_player() {
    offer_stack_regions();
    let mut e = editor(0);
    let [keys, pad] = ["Keys", "Pad"].map(|name| e.synth_track(name));
    let main = summing_stack(&mut e, &[keys, pad]);
    let filters: Vec<_> = (0..2)
        .map(|_| {
            let filter = plugin("Filter", false);
            e.add_slot(keys, filter, None, None).unwrap()
        })
        .collect();
    let clip = e.chords(keys, 0, BAR);
    let second = Automated::Parameter(filters[1], 7);
    e.add_points(second, &[(0, 0.2), (BEAT, 0.8)]).unwrap();
    let curve = e.project().curve(second).cloned();
    e.copy_clips(&[target(clip, main, 4 * BAR)], true).unwrap();
    e.move_slot(filters[1], keys, 0).unwrap();
    assert_eq!(e.project().curve(second).cloned(), curve);
    check(&e);
    // Another instrument that plays them does.
    e.copy_clips(&[target(clip, pad, 4 * BAR)], true).unwrap();
    assert!(e.move_slot(filters[1], keys, 1).is_err());
}

#[test]
fn a_plug_in_that_was_taken_back_leaves_the_same_project() {
    let mut e = editor(0);
    let keys = e.synth_track("Keys");
    let before = e.project().clone();
    let filter = plugin("Filter", false);
    e.add_slot(keys, filter, None, None).unwrap();
    e.undo(crate::UndoScope::Everything).unwrap();
    assert_eq!(e.project(), &before);
    check(&e);
}

#[test]
fn a_replaced_instrument_keeps_its_older_sound_but_nobody_gets_that_of_another_player() {
    offer_stack_regions();
    let mut band = Band::new(2);
    let ben = &mut band.editors[1];
    let tracks = ["A", "B"].map(|name| ben.synth_track(name));
    band.sync_all();
    let anna = &mut band.editors[0];
    let main = summing_stack(anna, &tracks);
    let clip = anna.chords(main, 0, BAR);
    band.sync_all();

    let ben = &mut band.editors[1];
    let jobs = ben.project().render_jobs(ben.me(), |_| true, |_| true);
    assert_eq!(jobs.len(), 2);
    for (i, track) in tracks.into_iter().enumerate() {
        let job = jobs.iter().find(|j| j.sound_from == track).unwrap();
        assert_eq!(job.above, Some(main));
        ben.take_dirty();
        publish(ben, job, 10 + i as u8);
        assert_eq!(ben.take_dirty().tracks, [main, tracks[0], tracks[1]].into());
    }
    band.sync_all();
    let sound = |e: &Editor, track| {
        let p = e.project();
        let played = p.played(clip, track).unwrap();
        assert_eq!((played.track, played.above), (track, Some(main)));
        p.version_for(played).map(|(v, fit)| (v.file, fit))
    };
    let anna = &mut band.editors[0];
    assert_eq!(
        tracks.map(|t| sound(anna, t)),
        [Some((hash(10), Fit::Exact)), Some((hash(11), Fit::Exact))]
    );
    anna.add_notes(source(anna, clip), &[note(BEAT, BEAT, 70)])
        .unwrap();
    let older = [
        Some((hash(10), Fit::Outdated)),
        Some((hash(11), Fit::Outdated)),
    ];
    assert_eq!(tracks.map(|t| sound(anna, t)), older);
    band.sync_all();

    let ben = &mut band.editors[1];
    let old = ben.project().instrument(tracks[0]).unwrap().id;
    ben.replace_slot(old, plugin("C", true), None).unwrap();
    let third = ben.synth_track("D");
    ben.move_tracks_to(&[third], Some(main), None).unwrap();
    assert_eq!(tracks.map(|t| sound(ben, t)), older);
    assert_eq!(sound(ben, third), None);
    check(ben);
    band.sync_all();
    assert_eq!(tracks.map(|t| sound(&band.editors[0], t)), older);
    assert_eq!(sound(&band.editors[0], third), None);
    assert_eq!(band.editors[0].project(), band.editors[1].project());
}

#[test]
fn two_players_with_the_same_sound_share_a_file_also_while_a_better_one_is_missing() {
    offer_stack_regions();
    let mut e = editor(0);
    let tracks = ["Keys", "Double"].map(|_| {
        let track = e.synth_track("Keys");
        let old = e.project().instrument(track).unwrap().id;
        e.replace_slot(old, plugin("Same", true), None).unwrap();
        track
    });
    let main = summing_stack(&mut e, &tracks);
    let clip = e.chords(main, 0, BAR);
    let pedal = NewControl::new(BEAT, ControlKind::Controller(64), 1.);
    e.add_controls(source(&e, clip), &[pedal]).unwrap();
    let jobs = e.project().render_jobs(e.me(), |_| true, |_| true);
    assert_eq!(jobs.len(), 1);
    publish(&mut e, &jobs[0], 10);
    let sounds = |e: &Editor, clip| {
        tracks.map(|track| {
            let p = e.project();
            let version = p.version_for(p.played(clip, track).unwrap());
            version.map(|(v, fit)| (v.file, fit))
        })
    };
    assert_eq!(sounds(&e, clip), [Some((hash(10), Fit::Exact)); 2]);

    // A copy with another note plays the old notes until its own file is there.
    let copy = e.copy_clips(&[target(clip, main, 4 * BAR)], false).unwrap()[0];
    let more = [note(2 * BEAT, BEAT, 90)];
    e.add_notes(source(&e, copy), &more).unwrap();
    assert_eq!(sounds(&e, copy), [Some((hash(10), Fit::Outdated)); 2]);

    // The pedal rings on behind the end, which the file of the whole source has not.
    e.trim_right(&[(clip, 2 * BAR)]).unwrap();
    assert_eq!(sounds(&e, clip), [Some((hash(10), Fit::Outdated)); 2]);
}

#[test]
fn an_alias_below_with_its_curves_gets_a_file_of_its_own() {
    offer_stack_regions();
    let mut e = editor(0);
    let keys = e.synth_track("Keys");
    let main = summing_stack(&mut e, &[keys]);
    let filter = plugin("Filter", false);
    let filter = e.add_slot(keys, filter, None, None).unwrap();
    let kind = e.project().parameter_kind(filter, 7).unwrap();
    let clip = e.chords(main, 0, BAR);
    let curve = [(0, 0.25), (BEAT, 0.75)].map(|(at, value)| NewControl::new(at, kind, value));
    e.add_controls(source(&e, clip), &curve).unwrap();
    let alias = e.copy_clips(&[target(clip, keys, 4 * BAR)], true).unwrap()[0];
    let p = e.project();
    let recipes = [clip, alias].map(|id| p.recipe_for(p.played(id, keys).unwrap()).unwrap());
    assert_ne!(recipes[0], recipes[1]);
    let jobs = p.render_jobs(e.me(), |_| true, |_| true);
    let jobs: Vec<_> = jobs.iter().map(|job| (job.above, job.recipe)).collect();
    assert_eq!(jobs, [(Some(main), recipes[0]), (None, recipes[1])]);
}

#[test]
fn no_player_of_a_main_region_misses_a_file() {
    offer_stack_regions();
    let mut e = editor(0);
    let [keys, pad] = ["Keys", "Pad"].map(|name| e.synth_track(name));
    let main = summing_stack(&mut e, &[keys, pad]);
    e.insert_midi_effect(keys, MidiEffect::Arpeggiator, None)
        .unwrap();
    let filter = plugin("Filter", false);
    let filter = e.add_slot(pad, filter, None, None).unwrap();
    let kind = e.project().parameter_kind(filter, 7).unwrap();
    // Pad turns the knob on its own, so the two regions above begin with different values.
    e.chords(pad, 0, 8 * BAR);
    let turns = [(0, 0.25), (7 * BAR, 0.75)];
    e.add_points(Automated::Parameter(filter, 7), &turns)
        .unwrap();
    let clip = e.chords(main, BAR, BAR);
    e.add_controls(source(&e, clip), &[NewControl::new(0, kind, 0.5)])
        .unwrap();
    e.copy_clips(&[target(clip, main, 4 * BAR)], true).unwrap();

    let p = e.project();
    let recipes = |jobs: Vec<RenderJob>| {
        let mut all: Vec<_> = jobs.into_iter().map(|j| (j.sound_from, j.recipe)).collect();
        all.sort_unstable();
        all.dedup();
        all
    };
    let each = (p.all_played()).flat_map(|clip| p.render_jobs_at(clip, clip.start));
    let each = recipes(each.collect());
    let of_pad = each.iter().filter(|(track, _)| *track == pad).count();
    assert_eq!(of_pad, 3);
    assert_eq!(recipes(p.render_jobs(e.me(), |_| true, |_| true)), each);
}

#[test]
fn a_resting_curve_behind_the_source_asks_for_no_other_file() {
    offer_stack_regions();
    let mut e = editor(0);
    let keys = e.synth_track("Keys");
    let main = summing_stack(&mut e, &[keys]);
    let filter = plugin("Filter", false);
    let filter = e.add_slot(keys, filter, None, None).unwrap();
    let kind = e.project().parameter_kind(filter, 7).unwrap();
    let left = e.chords(main, 0, BAR);
    let curve = [(0, 0.25), (BAR + BEAT, 0.5)].map(|(at, value)| NewControl::new(at, kind, value));
    e.add_controls(source(&e, left), &curve).unwrap();
    e.trim_right(&[(left, 4 * BAR)]).unwrap();
    let right = e.split_clips(&[left], BEAT).unwrap()[0];
    let played = |e: &Editor, id| e.project().played(id, keys).unwrap().clone();
    for id in [left, right] {
        let clip = played(&e, id);
        assert_eq!(e.project().cut(&clip, clip.start), None);
    }
    // Without its first half it needs a part, and the whole file is as good until that is there.
    e.delete_clips(&[left]).unwrap();
    let clip = played(&e, right);
    let jobs: Vec<_> = e.project().render_jobs_at(&clip, clip.start).collect();
    let [_, whole] = &jobs[..] else {
        panic!("a part and the whole are expected");
    };
    let version = publish(&mut e, whole, 1);
    let (found, fit) = e.project().version_at(&clip, clip.start).unwrap();
    assert_eq!((found.id, fit), (version, Fit::Uncut));
}

#[test]
fn only_a_main_track_has_players() {
    let mut e = editor(0);
    let ([keys, pad, strings, bass], folder, main) = rack(&mut e);
    let players = |id| e.project().players(id).collect::<Vec<_>>();
    assert_eq!(players(main), [keys, pad, strings]);
    for id in [folder, keys, bass, TrackId::OUTPUT] {
        assert_eq!(players(id), []);
    }
}

#[test]
fn a_note_edit_marks_the_main_track_its_players_and_their_listeners() {
    offer_stack_regions();
    let mut e = editor(0);
    let [keys, pad, outside] = ["Keys", "Pad", "Bass"].map(|name| e.synth_track(name));
    let main = summing_stack(&mut e, &[keys, pad]);
    let listener = e.audio_track();
    let detector = e
        .add_slot(listener, plugin("Compressor", false), None, None)
        .unwrap();
    e.set_side_chain(&[detector], Some(keys)).unwrap();
    e.set_output(&[outside], None).unwrap();
    let clip = e.chords(main, 0, BAR);
    let other = e.chords(outside, 0, BAR);

    e.take_dirty();
    e.add_notes(source(&e, clip), &[note(BEAT, BEAT, 90)])
        .unwrap();
    assert_eq!(
        e.take_dirty(),
        Dirty {
            tracks: [main, keys, pad, listener, TrackId::OUTPUT].into(),
            ..Dirty::default()
        }
    );
    e.add_notes(source(&e, other), &[note(BEAT, BEAT, 90)])
        .unwrap();
    assert_eq!(
        e.take_dirty(),
        Dirty {
            tracks: [outside].into(),
            ..Dirty::default()
        }
    );
    check(&e);
}

#[test]
fn a_main_region_keeps_its_row_when_the_last_player_leaves() {
    offer_stack_regions();
    let scratch = crate::tests::project_folder::Scratch::new("stack-regions");
    let mut band = crate::tests::alternatives::band(&scratch, 1);
    let e = &mut band.editors[0];
    let keys = e.synth_track("Keys");
    let main = summing_stack(e, &[keys]);
    let clip = e.chords(main, 0, BAR);
    let original = e.alternative();
    let alternate = e.new_alternative("Without Keys").unwrap();
    e.delete_tracks(&[keys]).unwrap();
    assert!(e.project().track(main).unwrap().is_shown);
    assert_eq!(e.project().all_played().count(), 0);
    assert_eq!(e.project().played(clip, keys), e.project().clip(clip));
    e.move_clips(&[target(clip, main, BAR)]).unwrap();
    check(e);
    e.open_alternative(original).unwrap();
    assert_eq!(e.project().played(clip, keys).unwrap().above, Some(main));
    check(e);
    e.open_alternative(alternate).unwrap();
    e.delete_clips(&[clip]).unwrap();
    assert!(!e.project().track(main).unwrap().is_shown);
    check(e);
}

#[test]
fn moving_and_copying_a_friends_region_write_the_main_track_as_its_sound() {
    offer_stack_regions();
    let mut band = Band::new(2);
    let ben = &mut band.editors[1];
    let ben_keys = ben.synth_track("Keys");
    let clip = ben.chords(ben_keys, 0, BAR);
    let version = ben.render(clip).unwrap();
    ben.pin_version(clip, Some(version)).unwrap();
    assert_eq!(ben.project().clip(clip).unwrap().pinned, Some(version));
    band.sync_all();
    let anna = &mut band.editors[0];
    let pad = anna.synth_track("Pad");
    let main = summing_stack(anna, &[pad]);
    for (alias, at) in [(false, BAR), (true, 2 * BAR)] {
        let copy = anna.copy_clips(&[target(clip, main, at)], alias).unwrap()[0];
        placed_on(anna, copy, main, at);
        assert_eq!(anna.project().played(copy, pad).unwrap().pinned, None);
    }
    anna.move_clips(&[target(clip, main, 0)]).unwrap();
    placed_on(anna, clip, main, 0);
    assert_eq!(anna.project().played(clip, pad).unwrap().pinned, None);
    check(anna);
}

#[test]
fn an_alias_from_the_main_track_never_borrows_an_instrument() {
    offer_stack_regions();
    let mut band = Band::new(2);
    let strings = band.editors[1].synth_track("Strings");
    band.sync_all();
    let anna = &mut band.editors[0];
    let keys = anna.synth_track("Keys");
    let own = anna.add_track(TrackKind::Instrument, "Own", None).unwrap();
    let synth = Device::Instrument {
        number: 0,
        name: "Synth".into(),
    };
    anna.add_slot(own, synth, None, None).unwrap();
    let main = summing_stack(anna, &[keys, strings]);
    let clip = anna.chords(main, 0, BAR);
    // Ben's instrument plays an alias of the same notes.
    let friends = anna
        .copy_clips(&[target(clip, strings, BAR)], true)
        .unwrap()[0];
    assert_eq!(anna.project().clip(friends).unwrap().sound_from, strings);
    for track in [keys, own] {
        let alias = anna
            .copy_clips(&[target(clip, track, 2 * BAR)], true)
            .unwrap()[0];
        assert_eq!(anna.project().clip(alias).unwrap().sound_from, track);
        anna.delete_clips(&[alias]).unwrap();
    }
    check(anna);
}

#[test]
fn the_return_of_an_instrument_has_what_the_instrument_plays() {
    offer_stack_regions();
    let mut e = editor(0);
    let [keys, pad] = ["Keys", "Pad"].map(|name| e.synth_track(name));
    let slot = e.project().instrument(keys).unwrap().id;
    e.set_output_names(slot, &["Main".into(), "Room".into()])
        .unwrap();
    let room = e.add_output_bus(keys).unwrap();
    let main = summing_stack(&mut e, &[keys, pad]);
    let [above, below] = [main, keys].map(|track| e.chords(track, 0, BAR));
    let p = e.project();
    assert_eq!(p.track(room).unwrap().input, Some((keys, 1)));
    assert_eq!(p.played(above, room), p.played(above, keys));
    assert_eq!(p.played(above, room).unwrap().above, Some(main));
    assert_eq!(p.played(below, room), p.clip(below));
    check(&e);
}
