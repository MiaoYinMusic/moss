mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use moss_media_files::{Sound, Store, write_wav};
use moss_project_model::{
    Automated, Bpm, ChangeId, Choice, ClipId, ClipTarget, Field, FileHash, FlexMode, FlexPoint,
    Loop, NewMidiTake, NewNote, NewTake, NewTakes, OverlappingMidi, PitchNote, SlotId, Stroke,
    TICKS_PER_QUARTER as Q, TakeId, Ticks, TrackId, TrackKind, UndoScope,
};
use moss_project_session::{
    Audition, AutomationMode, BounceRange, FileState, Format, FreezeState, InputMonitoring, JobId,
    Joined, LiveEvent, OfflineInput, ParameterEdit, Preferences, SAMPLE_RATE, Session,
    SharingStatus, SlotStatus, Template, computer,
};
use support::{Rig, TICK, peak, until};

const MOMENT: Duration = Duration::from_millis(100);
const BAR: Ticks = 4 * Q;

fn take(rig: &Rig, clip: ClipId, index: usize) -> TakeId {
    let project = rig.project();
    project.takes_of(project.clip(clip).unwrap()).unwrap().takes[index].id
}

fn slot_of(session: &Session, clip: ClipId) -> SlotId {
    let project = session.project();
    let track = project.clip(clip).unwrap().track;
    project.instrument(track).unwrap().id
}

fn recording(rig: &Rig, name: &str, pair: [f32; 2]) -> FileHash {
    store(rig, name, &pair.repeat(96_000))
}

fn store(rig: &Rig, name: &str, samples: &[f32]) -> FileHash {
    let path = rig.folder().join(name);
    write_wav(&path, samples, SAMPLE_RATE, 2, Format::Float32).unwrap();
    let store = Store::open(rig.song().join("files")).unwrap();
    FileHash(store.put_file(path).unwrap().0)
}

fn put(rig: &mut Rig, track: TrackId, file: FileHash, start: Ticks, end: Ticks) -> ClipId {
    let pass = NewTake {
        start,
        end,
        frame: 0.,
    };
    put_pass(rig, track, file, 96_000, pass)
}

fn put_pass(rig: &mut Rig, track: TrackId, file: FileHash, frames: u64, pass: NewTake) -> ClipId {
    let recording = NewTakes {
        file,
        frames,
        bpm: rig.project().bpm(),
        takes: vec![pass],
    };
    rig.edit(|e| e.record_takes(track, &recording, "")).unwrap()[0]
}

// The right channel tells if the other track ever stopped.
fn audio() -> (Rig, ClipId, TakeId) {
    let mut rig = Rig::new("Local");
    let voice = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    let backing = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Backing", None))
        .unwrap();
    let first = recording(&rig, "first.wav", [0.125, 0.]);
    let second = recording(&rig, "second.wav", [0.375, 0.]);
    let other = recording(&rig, "other.wav", [0., 0.25]);
    let clip = put(&mut rig, voice, first, Q, Q + BAR);
    put(&mut rig, voice, second, Q, Q + BAR);
    put(&mut rig, backing, other, Q, Q + BAR);
    rig.until("all takes are in memory", |s| {
        [first, second, other]
            .iter()
            .all(|&f| s.file_state(f) == FileState::Ready)
    });
    let id = take(&rig, clip, 0);
    (rig, clip, id)
}

fn changing_takes() -> (Rig, ClipId) {
    let mut rig = Rig::new("Local");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    let tone = |name, hz: f64| {
        let samples: Vec<_> = (0..24_000)
            .flat_map(|i| {
                let t = i as f64 / SAMPLE_RATE;
                let phase = std::f64::consts::TAU * hz * t;
                [(0.5 * (0.25 + t) * phase.sin()) as f32; 2]
            })
            .collect();
        store(&rig, name, &samples)
    };
    let first = tone("first.wav", 440.);
    let second = tone("second.wav", 313.);
    let whole = NewTake {
        start: 0,
        end: Q,
        frame: 0.,
    };
    let punch = NewTake {
        start: Q / 4,
        end: 3 * Q / 4,
        frame: 3_000.,
    };
    let clip = put_pass(&mut rig, track, first, 24_000, whole);
    put_pass(&mut rig, track, second, 24_000, whole);
    put_pass(&mut rig, track, first, 24_000, punch);
    rig.until("both files", |s| {
        s.file_state(first) == FileState::Ready && s.file_state(second) == FileState::Ready
    });
    (rig, clip)
}

fn comp(rig: &mut Rig, clip: ClipId, id: TakeId) {
    let end = rig.project().clip(clip).unwrap().source_end;
    let stroke = Stroke {
        start: end - Q,
        end,
        take: Some(id),
    };
    rig.edit(|e| e.comp(clip, &[stroke])).unwrap();
    rig.tick();
}

fn note(start: Ticks, length: Ticks, key: u8) -> NewNote {
    NewNote {
        start,
        length,
        key,
        velocity: 100,
        hold: Default::default(),
    }
}

fn notes() -> (Rig, ClipId, TakeId) {
    notes_until(BAR)
}

fn notes_until(end: Ticks) -> (Rig, ClipId, TakeId) {
    let mut rig = Rig::new("Local");
    let (track, slot) = rig.add_instrument("Keys");
    let pass = |key| NewMidiTake {
        start: 0,
        end,
        notes: vec![note(0, Q, key), note(2 * Q, Q, key)],
        ..Default::default()
    };
    let clip = rig
        .edit(|e| e.record_midi_takes(track, None, &[pass(69), pass(57)], Some(1)))
        .unwrap();
    rig.until("the instrument is ready", |s| {
        s.slot_state(slot).status == SlotStatus::Ready
            && s.project().slot(slot).unwrap().state.is_some()
    });
    let id = take(&rig, clip, 0);
    (rig, clip, id)
}

fn with_knob() -> (Rig, ClipId, TakeId) {
    let (mut rig, clip, id) = notes();
    let knob = Automated::Parameter(slot_of(&rig, clip), 7);
    let other = take(&rig, clip, 1);
    rig.edit(|e| {
        e.choose_take(clip, Choice::Take(id))?;
        e.add_points(knob, &[(0, 1.), (Q, 1.)])?;
        e.choose_take(clip, Choice::Take(other))
    })
    .unwrap();
    rig.tick();
    assert!(rig.project().curve(knob).is_none());
    rig.plugin().turn_knob(51);
    (rig, clip, id)
}

fn nanos(rig: &Rig) -> u64 {
    let second = moss_audio_engine::host_time_from_nanos(1_000_000_000);
    (u128::from(rig.host_time()) * 1_000_000_000 / u128::from(second)) as u64
}

fn unchanged(rig: &mut Rig, listen: impl FnOnce(&mut Rig)) {
    let before = rig.project().clone();
    let document = rig.editor().document().clone();
    let labels = |s: &Session| {
        let e = s.editor();
        (
            e.undo_label(UndoScope::Edits).map(str::to_owned),
            e.redo_label(UndoScope::Edits).map(str::to_owned),
        )
    };
    let history = labels(rig);
    let unsent = |s: &Session| {
        s.editor()
            .unsent()
            .map(|c| c.to_bytes())
            .collect::<Vec<_>>()
    };
    let outgoing = unsent(rig);
    listen(rig);
    assert_eq!(rig.project(), &before);
    assert_eq!(rig.editor().document(), &document);
    assert_eq!(labels(rig), history);
    assert_eq!(unsent(rig), outgoing);
    assert!(rig.edit(|e| Ok(e.take_outgoing())).unwrap().is_empty());
}

fn levels(samples: &[f32], left: f32) {
    assert!(samples.len() >= 2_000);
    for pair in samples.as_chunks::<2>().0.iter().rev().take(1_000) {
        assert!((pair[0] - left).abs() < 0.001, "{pair:?}");
        assert!((pair[1] - 0.25).abs() < 0.001, "{pair:?}");
    }
}

fn files(path: &Path) -> Vec<PathBuf> {
    let mut all = Vec::new();
    for entry in fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            all.extend(files(&path));
        } else {
            all.push(path);
        }
    }
    all.sort();
    all
}

fn bounce(rig: &mut Rig, name: &str) -> Vec<f32> {
    let path = rig.folder().join(name);
    rig.bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    rig.until("the bounce is done", |s| s.jobs().is_empty());
    Sound::load(&path, SAMPLE_RATE, |_| true)
        .unwrap()
        .samples
        .to_vec()
}

#[test]
fn auditioning_a_take_plays_every_sample_as_choosing_it_would() {
    #[derive(Clone, Copy, Debug)]
    enum Setting {
        Gain,
        Fades,
        Trim,
        Punch,
        Repeat,
        Transpose,
        FollowTempo,
        Flex,
        Pitch,
    }
    use Setting::*;

    fn prepare(rig: &mut Rig, region: ClipId, setting: Setting, range: (Ticks, Ticks)) -> TakeId {
        let index = if matches!(setting, Punch) { 2 } else { 0 };
        let track = rig.project().clip(region).unwrap().track;
        let tried = take(rig, region, index);
        let other = take(rig, region, 1);
        rig.edit(|e| {
            e.group("Set Up Region", |e| {
                // Only the take we will try gets markers or a pitch edit.
                e.choose_take(region, Choice::Take(tried))?;
                match setting {
                    Gain => e.set_clip_gain(&[region], -7.)?,
                    Fades => e.set_clip_fades(&[region], 90., 145.)?,
                    Trim => {
                        e.trim_left(&[(region, range.0)])?;
                        e.trim_right(&[(region, range.1)])?;
                    }
                    Punch => {}
                    Repeat => e.loop_clips(&[region], Loop::Until(range.1))?,
                    Transpose => e.set_region_transpose(&[region], 3)?,
                    FollowTempo => {
                        e.set_follow_tempo(&[region], true)?;
                        e.set_tempo_at(0, Bpm::new(150.).unwrap())?;
                    }
                    Flex => {
                        e.set_track_flex(track, Some(FlexMode::Polyphonic))?;
                        let a = FlexPoint::new(6_000, 8_000);
                        let b = FlexPoint::new(18_000, 16_000);
                        e.flex(region, &[a, b], "Move Hits")?;
                    }
                    Pitch => {
                        e.set_track_flex(track, Some(FlexMode::Pitch))?;
                        let note = PitchNote::new(3_000, 21_000, 6900);
                        e.shift_pitch(region, &[note], 200)?;
                    }
                }
                e.choose_take(region, Choice::Take(other))
            })
        })
        .unwrap();
        tried
    }

    // These takes move no plug-in parameters. An audition leaves those to the comp.
    let (mut listen, clip) = changing_takes();
    let (mut play, copy) = changing_takes();
    for setting in [
        Gain,
        Fades,
        Trim,
        Punch,
        Repeat,
        Transpose,
        FollowTempo,
        Flex,
        Pitch,
    ] {
        let range = match setting {
            Trim => (Q / 8, 3 * Q / 4),
            Punch => (Q / 4, 3 * Q / 4),
            Repeat => (0, 5 * Q / 2),
            _ => (0, Q),
        };
        let tried = prepare(&mut listen, clip, setting, range);
        let chosen = prepare(&mut play, copy, setting, range);
        play.edit(|e| e.choose_take(copy, Choice::Take(chosen)))
            .unwrap();
        let track = play.project().clip(copy).unwrap().track;
        let spans = play.project().audio_spans(track);
        let span = &spans[0];
        assert_eq!(span.take, Some(chosen));
        match setting {
            FollowTempo => assert_eq!(span.speed, 1.25),
            Flex => assert!(span.flex.is_some()),
            Pitch => assert_eq!(span.pitch.notes[0].shift, 200),
            _ => {}
        }
        play.tick();
        listen.tick();
        listen.audition_take(clip, tried, None, true).unwrap();
        // Prepare both files together without advancing either sound card.
        support::wait_for_message([&mut listen, &mut play], "both takes", |[a, b]| {
            a.auditioned_take().unwrap().is_playing && b.jobs().is_empty()
        });
        assert_eq!(
            listen.auditioned_take().unwrap().range,
            range,
            "{setting:?}"
        );
        assert_eq!(listen.playhead(), range.0 as f64);
        play.play_from(range.0);
        // advance rounds up to a block. Compare only the range before the next tick ends it.
        let frames = play.project().tempo().frames_between(range.0, range.1);
        let time = Duration::from_secs_f64(frames / SAMPLE_RATE);
        let count = 2 * frames.round() as usize;
        let expected = play.advance(time);
        let heard = listen.advance(time);
        assert!(peak(&expected[..count]) > 0.01, "{setting:?}");
        for (i, (a, b)) in heard[..count].iter().zip(&expected[..count]).enumerate() {
            assert_eq!(a.to_bits(), b.to_bits(), "{setting:?}, sample {i}");
        }
        listen.end_audition();
        play.stop();
        play.undo(UndoScope::Edits).unwrap();
        for rig in [&mut listen, &mut play] {
            rig.undo(UndoScope::Edits).unwrap();
            rig.play_for(TICK);
        }
    }
}

#[test]
fn auditioning_a_take_makes_no_larger_steps_than_play_stop_and_choosing() {
    fn step(rig: &mut Rig, from: f32, to: f32, change: impl FnOnce(&mut Rig)) -> f32 {
        let before = rig.advance(TICK);
        let mut last = before[before.len() - 2];
        assert_eq!(last, from);
        change(rig);
        rig.tick();
        let mut largest = 0.0_f32;
        // Include the step across the callback boundary.
        for &left in rig.advance(MOMENT).iter().step_by(2) {
            largest = largest.max((left - last).abs());
            last = left;
        }
        assert_eq!(last, to);
        largest
    }

    let (mut rig, clip, first) = audio();
    let second = take(&rig, clip, 1);
    let choose = |rig: &mut Rig, id| {
        rig.edit(|e| e.choose_take(clip, Choice::Take(id))).unwrap();
    };
    // At 48 kHz the 5 ms ramps give about 0.125 / 241 for Play and Stop,
    // and 0.25 / 241 for each switch. Measure all four including rounding.
    choose(&mut rig, first);
    rig.tick();
    let play = step(&mut rig, 0., 0.125, |r| r.play_from(2 * Q));
    let stop = step(&mut rig, 0.125, 0., |r| r.stop());
    // At the file's first frame ordinary Play keeps the full attack (0.125).
    let attack = step(&mut rig, 0., 0.125, |r| r.play_from(Q));
    rig.stop();
    choose(&mut rig, second);
    rig.tick();
    rig.play_from(2 * Q);
    let into = step(&mut rig, 0.375, 0.125, |r| choose(r, first));
    let back = step(&mut rig, 0.125, 0.375, |r| choose(r, second));
    rig.stop();

    let whole = step(&mut rig, 0., 0.125, |r| {
        r.audition_take(clip, first, None, true).unwrap();
    });
    rig.end_audition();
    let start = step(&mut rig, 0., 0.125, |r| {
        r.audition_take(clip, first, Some((2 * Q, 4 * Q)), true)
            .unwrap();
    });
    let release = step(&mut rig, 0.125, 0., |r| r.end_audition());
    rig.play_from(2 * Q);
    let switch = step(&mut rig, 0.375, 0.125, |r| {
        r.audition_take(clip, first, None, true).unwrap();
    });
    let restore = step(&mut rig, 0.125, 0.375, |r| r.end_audition());
    assert!(
        whole <= attack,
        "whole take {whole}, Play at start {attack}"
    );
    assert!(start <= play, "start {start}, Play {play}");
    assert!(release <= stop, "release {release}, Stop {stop}");
    assert!(switch <= into, "switch {switch}, choose first {into}");
    assert!(restore <= back, "restore {restore}, choose second {back}");
}

#[test]
fn a_take_replaces_only_its_track_until_release() {
    let (mut rig, clip, id) = audio();
    let (mut other, copy, first) = audio();
    comp(&mut rig, clip, id);
    comp(&mut other, copy, first);
    let saved = files(&rig.song());
    for r in [&mut rig, &mut other] {
        r.play_from(2 * Q);
        levels(&r.advance(MOMENT), 0.375);
    }
    unchanged(&mut rig, |rig| {
        let here = rig.playhead();
        let choice = rig.project().clip(clip).unwrap().chosen;
        rig.audition_take(clip, id, None, true).unwrap();
        assert!(rig.auditioned_take().unwrap().is_playing);
        assert_eq!(rig.playhead(), here);
        assert_eq!(rig.project().clip(clip).unwrap().chosen, choice);
        let during = rig.advance(MOMENT);
        levels(&during, 0.125);
        assert!(rig.tick().transport);
        rig.end_audition();
        let after = rig.advance(MOMENT);
        levels(&after, 0.375);
        for right in during.iter().chain(&after).skip(1).step_by(2) {
            assert!((right - 0.25).abs() < 0.001);
        }
        assert!(rig.transport().playing);
        other.advance(MOMENT);
        other.advance(MOMENT);
        assert_eq!(rig.advance(MOMENT), other.advance(MOMENT));
    });
    assert_eq!(files(&rig.song()), saved);
}

#[test]
fn a_take_that_is_tried_out_stays_in_its_alternative() {
    let (mut rig, clip, id) = notes();
    rig.new_alternative("Slow").unwrap();
    rig.play_from(0);
    rig.audition_take(clip, id, None, true).unwrap();
    assert!(rig.auditioned_take().is_some());
    rig.open_alternative(ChangeId::MAIN).unwrap();
    assert!(rig.auditioned_take().is_none() && rig.transport().playing);
}

#[test]
fn a_locked_microphone_follows_the_take_only_with_groups_on() {
    let (mut rig, clip, id) = audio();
    let voice = rig.project().clip(clip).unwrap().track;
    let other = rig
        .project()
        .clips()
        .find(|c| c.track != voice)
        .unwrap()
        .track;
    let file = recording(&rig, "partner.wav", [0., 0.5]);
    put(&mut rig, other, file, Q, Q + BAR);
    rig.edit(|e| {
        let group = e.add_group("Pair", 1, &[voice, other])?;
        e.set_group_setting(group, Field::GROUP_QUANTIZE_LOCKED, true)
    })
    .unwrap();
    rig.until("both microphones", |s| {
        s.file_state(file) == FileState::Ready
    });
    rig.play_from(Q);
    rig.set_groups_active(true);
    rig.audition_take(clip, id, None, true).unwrap();
    levels(&rig.play_for(MOMENT), 0.125);
    let why = rig.freeze_track(other).unwrap_err().to_string();
    assert!(why.contains("Stop listening to the take"), "{why}");
    rig.set_groups_active(false);
    rig.audition_take(clip, id, None, true).unwrap();
    let heard = rig.play_for(MOMENT);
    assert_eq!(&heard[heard.len() - 2..], &[0.125, 0.5]);
    let job = rig.freeze_track(other).unwrap();
    assert!(rig.cancel(job));
    rig.end_audition();
    let heard = rig.play_for(MOMENT);
    assert_eq!(&heard[heard.len() - 2..], &[0.375, 0.5]);

    // A frozen one would go on with its old take.
    rig.freeze_track(other).unwrap();
    rig.until("the other microphone is frozen", |s| {
        s.freeze_state(other) == FreezeState::Frozen
    });
    rig.audition_take(clip, id, None, true).unwrap();
    rig.set_groups_active(true);
    let why = rig.audition_take(clip, id, None, true).unwrap_err();
    assert!(
        why.to_string().ends_with("is frozen. Unfreeze it first."),
        "{why}"
    );
    // The one that is heard already goes on.
    assert!(rig.auditioned_take().is_some());
    rig.set_groups_active(false);
    rig.unfreeze_track(other).unwrap();

    // Without the file of the other microphone, one would hear half of the take.
    rig.edit(|e| {
        let new = NewTakes {
            file: FileHash([9; 32]),
            frames: 96_000,
            bpm: e.project().bpm(),
            takes: vec![NewTake {
                start: Q,
                end: Q + BAR,
                frame: 0.,
            }],
        };
        e.record_takes(other, &new, "")
    })
    .unwrap();
    let file = recording(&rig, "third.wav", [0.25, 0.]);
    put(&mut rig, voice, file, Q, Q + BAR);
    for (track, index) in [(voice, 1), (other, 1)] {
        let region = rig.project().clips_on(track).next().unwrap().id;
        let id = take(&rig, region, index);
        rig.edit(|e| e.choose_take(region, Choice::Take(id)))
            .unwrap();
    }
    rig.until("the third take", |s| s.file_state(file) == FileState::Ready);
    let third = take(&rig, clip, 2);
    rig.audition_take(clip, third, None, true).unwrap();
    rig.set_groups_active(true);
    let error = rig.audition_take(clip, third, None, true).unwrap_err();
    let not_here = concat!("not on this ", computer!());
    assert!(error.to_string().contains(not_here), "{error}");
}

#[test]
fn a_bounce_during_a_take_audition_has_the_comp() {
    let (mut rig, clip, id) = audio();
    comp(&mut rig, clip, id);
    let expected = bounce(&mut rig, "before.wav");
    rig.play_from(Q);
    rig.audition_take(clip, id, None, true).unwrap();
    levels(&rig.play_for(MOMENT), 0.125);
    assert_eq!(bounce(&mut rig, "during.wav"), expected);
    assert!(rig.auditioned_take().is_some());
}

// Count rising crossings on the left in the last 50 ms.
fn crossings(sound: &[f32]) -> usize {
    let tail = &sound[sound.len() - 4_800..];
    tail.windows(3)
        .step_by(2)
        .filter(|p| p[0] < 0. && p[2] >= 0.)
        .count()
}

#[test]
fn notes_are_picked_up_in_the_middle_in_both_directions() {
    let (mut rig, clip, id) = notes();
    let (mut other, copy, _) = notes();
    for (r, region) in [(&mut rig, clip), (&mut other, copy)] {
        let first = r.project().clip(region).unwrap().track;
        let (backing, slot) = r.add_instrument("Backing");
        r.edit(|e| {
            e.set_pan(first, -1.)?;
            e.set_pan(backing, 1.)?;
            let clip = e.add_midi_clip(backing, 0, BAR, "")?;
            let source = e.project().clip(clip).unwrap().source;
            e.add_notes(source, &[note(0, BAR, 60)])
        })
        .unwrap();
        r.until("the backing is ready", |s| {
            s.slot_state(slot).status == SlotStatus::Ready
                && s.project().slot(slot).unwrap().state.is_some()
        });
        r.play_from(0);
        assert!((10..=12).contains(&crossings(&r.advance(MOMENT))));
    }
    unchanged(&mut rig, |rig| {
        rig.audition_take(clip, id, None, true).unwrap();
        let during = rig.advance(MOMENT);
        assert!((21..=23).contains(&crossings(&during)));
        rig.end_audition();
        let after = rig.advance(MOMENT);
        assert!((10..=12).contains(&crossings(&after)));
        for heard in [during, after] {
            let expected = other.advance(MOMENT);
            assert!(heard.iter().skip(1).step_by(2).any(|v| v.abs() > 0.01));
            assert!(
                heard
                    .iter()
                    .zip(expected)
                    .skip(1)
                    .step_by(2)
                    .all(|(a, b)| *a == b)
            );
        }
        // The next attack starts at the same sample on both instruments.
        rig.advance(8 * MOMENT);
        other.advance(8 * MOMENT);
        let heard = rig.advance(MOMENT);
        assert!(peak(&heard) > 0.01);
        assert_eq!(heard, other.advance(MOMENT));
    });
}

#[test]
fn the_take_plays_its_notes_without_moving_its_knob() {
    for playing in [false, true] {
        let (mut rig, clip, id) = with_knob();
        let plugin = rig.plugin();
        if playing {
            rig.play_from(0);
            rig.play_for(MOMENT);
        }
        rig.audition_take(clip, id, None, true).unwrap();
        for _ in 0..2 {
            assert!((21..=23).contains(&crossings(&rig.play_for(MOMENT))));
            assert_eq!(plugin.knob(), 51);
            assert!(plugin.sets.borrow().is_empty());
        }
        rig.end_audition();
        rig.play_for(MOMENT);
        assert_eq!(plugin.knob(), 51);
        assert!(plugin.sets.borrow().is_empty());
        assert_eq!(rig.transport().playing, playing);
    }
}

#[test]
fn the_knob_follows_the_comp_whether_or_not_the_take_has_a_curve() {
    for playing in [false, true] {
        for has_curve in [false, true] {
            let (mut rig, clip, id) = if has_curve { with_knob() } else { notes() };
            let knob = Automated::Parameter(slot_of(&rig, clip), 7);
            rig.edit(|e| e.add_points(knob, &[(0, 0.2), (2 * Q, 0.8)]))
                .unwrap();
            rig.tick();
            if playing {
                rig.play_from(0);
                rig.play_for(MOMENT);
            }
            rig.audition_take(clip, id, None, true).unwrap();
            for _ in 0..3 {
                assert!((21..=23).contains(&crossings(&rig.play_for(MOMENT))));
                let expected = rig.project().curve(knob).unwrap().at(rig.playhead());
                let heard = f64::from(rig.plugin().knob()) / 255.;
                assert!((heard - expected).abs() < 0.01, "{heard} vs {expected}");
            }
        }
    }
}

#[test]
fn turning_automation_back_on_leaves_the_knob_to_the_comp() {
    let (mut rig, clip, id) = with_knob();
    let track = rig.project().clip(clip).unwrap().track;
    rig.edit(|e| e.ignore_automation(&[track], true)).unwrap();
    rig.tick();
    rig.audition_take(clip, id, None, true).unwrap();
    rig.play_for(MOMENT);
    assert_eq!(rig.plugin().knob(), 51);
    rig.edit(|e| e.ignore_automation(&[track], false)).unwrap();
    assert!((21..=23).contains(&crossings(&rig.play_for(MOMENT))));
    assert_eq!(rig.plugin().knob(), 51);
    assert!(rig.plugin().sets.borrow().is_empty());
}

#[test]
fn a_bounce_saves_the_hand_move_and_finishes_during_the_audition() {
    let (mut rig, clip, id) = with_knob();
    let slot = slot_of(&rig, clip);
    let state = |rig: &Rig| rig.project().slot(slot).unwrap().state;
    let plugin = rig.plugin();
    plugin.turn_other(9);
    let expected = bounce(&mut rig, "before.wav");
    let saved = state(&rig);
    plugin.turn_other(0);
    bounce(&mut rig, "other.wav");
    assert_ne!(state(&rig), saved);

    rig.play_from(0);
    rig.audition_take(clip, id, None, true).unwrap();
    rig.play_for(MOMENT);
    plugin.turn_other(9);
    assert_eq!(bounce(&mut rig, "during.wav"), expected);
    assert_eq!(state(&rig), saved);
    assert!(rig.auditioned_take().unwrap().is_playing);
}

#[test]
fn a_template_keeps_the_same_plugin_settings_and_the_audition_goes_on() {
    let saved = |listen| {
        let (mut rig, clip, id) = with_knob();
        if listen {
            rig.audition_take(clip, id, None, true).unwrap();
            rig.play_for(MOMENT);
        }
        let before = rig.project().slot(slot_of(&rig, clip)).unwrap().state;
        rig.plugin().turn_other(9);
        let template = Template::named(rig.profile.folder(), "Rock").unwrap();
        let copy = rig
            .copy_for(&template)
            .unwrap()
            .write(true)
            .unwrap()
            .unwrap();
        let path = rig.folder().join("New.moss");
        let new = copy.begin(&path, rig.profile.me().clone()).unwrap();
        let track = new.project().tracks_in_order()[0].id;
        if listen {
            assert!((21..=23).contains(&crossings(&rig.play_for(MOMENT))));
            assert!(rig.auditioned_take().unwrap().is_playing);
        }
        let state = new.project().instrument(track).unwrap().state;
        assert_ne!(state, before);
        state.unwrap()
    };
    assert_eq!(saved(true), saved(false));
}

#[test]
fn undo_changes_the_organ_while_the_take_is_still_playing() {
    let (mut rig, clip, id) = with_knob();
    let slot = slot_of(&rig, clip);
    let state = |s: &Session| s.project().slot(slot).unwrap().state;
    let first = state(&rig);
    let plugin = rig.plugin();
    rig.until("the knob is saved", |s| state(s) != first);
    rig.audition_take(clip, id, None, true).unwrap();
    rig.play_for(MOMENT);
    assert_eq!(plugin.knob(), 51);
    rig.undo(UndoScope::Everything).unwrap();
    assert_eq!(state(&rig), first);
    rig.until("the organ has the original settings", |_| {
        plugin.knob() == 0
    });
    assert!(rig.auditioned_take().unwrap().is_playing);
}

#[test]
fn closing_during_an_audition_saves_the_same_hand_move() {
    let saved = |listen| {
        let (mut rig, clip, id) = with_knob();
        let slot = slot_of(&rig, clip);
        let plugin = rig.plugin();
        if listen {
            rig.audition_take(clip, id, None, true).unwrap();
            rig.play_for(MOMENT);
        }
        plugin.turn_other(9);
        rig.close();
        assert!(plugin.sets.borrow().is_empty());
        rig.open();
        rig.until("the organ is ready", |s| {
            s.slot_state(slot).status == SlotStatus::Ready
        });
        assert_eq!(rig.plugin().other(), 9);
        rig.project().slot(slot).unwrap().state.unwrap()
    };
    assert_eq!(saved(true), saved(false));
}

#[test]
fn a_file_and_a_take_end_each_other() {
    let (mut rig, clip, id) = audio();
    let file = recording(&rig, "other.wav", [0., 0.25]);
    let hear_file = |rig: &mut Rig| {
        rig.play_file(file, 0).unwrap();
        assert!(rig.auditioned_take().is_none() && !rig.transport().playing);
        rig.until("the file is heard", |s| {
            s.listening().is_some_and(|it| it.frame.is_some())
        });
    };
    let last = |rig: &mut Rig| rig.advance(MOMENT).last_chunk::<2>().copied().unwrap();
    rig.seek(2 * Q);
    hear_file(&mut rig);
    assert_eq!(last(&mut rig), [0., 0.25]);

    // What is refused ends nothing.
    rig.edit(|e| e.mute_clips(&[clip], true)).unwrap();
    assert!(rig.audition_take(clip, id, None, true).is_err());
    assert!(rig.listening().is_some());
    rig.edit(|e| e.mute_clips(&[clip], false)).unwrap();
    rig.tick();

    // The other track plays with the take. With the file, it would be twice as loud.
    rig.audition_take(clip, id, None, true).unwrap();
    assert!(rig.listening().is_none());
    rig.until("the take is heard", |s| {
        s.auditioned_take().is_some_and(|it| it.is_playing)
    });
    assert_eq!(last(&mut rig), [0.125, 0.25]);

    hear_file(&mut rig);
    assert_eq!(rig.playhead(), (2 * Q) as f64);
    assert_eq!(last(&mut rig), [0., 0.25]);
    // Stop ends it and does not go to the beginning.
    rig.stop();
    assert!(rig.listening().is_none());
    assert_eq!(rig.playhead(), (2 * Q) as f64);

    rig.play_from(2 * Q);
    rig.audition_take(clip, id, None, true).unwrap();
    hear_file(&mut rig);
}

#[test]
fn a_private_run_plays_the_cycle_once_then_returns() {
    let (mut rig, clip, id) = audio();
    rig.seek(8 * Q);
    rig.audition_take(clip, id, None, true).unwrap();
    assert_eq!(rig.playhead(), Q as f64);
    assert!(!rig.transport().playing);
    levels(&rig.play_for(MOMENT), 0.125);
    rig.end_audition();
    rig.end_audition();
    assert_eq!(rig.playhead(), (8 * Q) as f64);
    rig.advance(MOMENT);
    assert_eq!(peak(&rig.advance(MOMENT)), 0.);

    rig.set_cycle(Some((2 * Q, 3 * Q)), true);
    rig.audition_take(clip, id, None, true).unwrap();
    assert_eq!(rig.auditioned_take().unwrap().range, (2 * Q, 3 * Q));
    assert_eq!(rig.playhead(), (2 * Q) as f64);
    levels(&rig.play_for(4 * MOMENT), 0.125);
    rig.play_for(2 * MOMENT);
    assert!(rig.auditioned_take().is_none());
    assert_eq!(rig.playhead(), (8 * Q) as f64);
    rig.play();
    levels(&rig.play_for(6 * MOMENT), 0.375);
    assert!(((2 * Q) as f64..(3 * Q) as f64).contains(&rig.playhead()));
}

#[test]
fn a_short_take_starts_and_ends_inside_the_folder() {
    let (mut rig, clip, _) = audio();
    let track = rig.project().clip(clip).unwrap().track;
    let file = recording(&rig, "punch.wav", [0.5, 0.]);
    put(&mut rig, track, file, 2 * Q, 3 * Q);
    rig.until("the punch is ready", |s| {
        s.file_state(file) == FileState::Ready
    });
    let id = take(&rig, clip, 2);
    rig.audition_take(clip, id, None, true).unwrap();
    assert_eq!(rig.auditioned_take().unwrap().range, (2 * Q, 3 * Q));
    levels(&rig.play_for(MOMENT), 0.5);
    rig.play_for(5 * MOMENT);
    assert!(rig.auditioned_take().is_none());
    assert_eq!(rig.playhead(), 0.);
    rig.audition_take(clip, id, Some((Q, 5 * Q / 2)), false)
        .unwrap();
    assert_eq!(rig.auditioned_take().unwrap().range, (2 * Q, 5 * Q / 2));
    let error = rig.audition_take(clip, id, Some((Q, 2 * Q)), false);
    assert_eq!(
        error.unwrap_err().to_string(),
        "The take is not in this range. Choose a range inside the take."
    );
}

#[test]
fn a_range_ends_at_its_edge_or_when_the_cycle_jumps() {
    let (mut rig, clip, id) = notes();
    rig.play_from(0);
    rig.audition_take(clip, id, Some((-Q, Q / 2)), false)
        .unwrap();
    assert_eq!(rig.auditioned_take().unwrap().range, (0, Q / 2));
    rig.play_for(3 * MOMENT);
    assert!(rig.auditioned_take().is_none());
    assert!(rig.transport().playing);
    rig.set_cycle(Some((0, Q)), true);
    rig.audition_take(clip, id, None, false).unwrap();
    rig.play_for(3 * MOMENT);
    assert!(rig.auditioned_take().is_none());
    rig.audition_take(clip, id, None, true).unwrap();
    rig.play_for(6 * MOMENT);
    assert!(rig.auditioned_take().unwrap().is_held);
    rig.end_audition();
    assert!(rig.transport().playing);
}

#[test]
fn an_agent_hears_a_short_cycle_only_once() {
    let (mut rig, clip, id) = notes();
    rig.edit(|e| e.set_tempo_at(0, Bpm::new(40.).unwrap()))
        .unwrap();
    rig.tick();
    rig.set_cycle(Some((0, 180)), true);
    rig.play_from(0);
    rig.audition_take(clip, id, None, false).unwrap();
    rig.advance(Duration::from_millis(15));
    rig.tick();
    assert!(rig.playhead() > 150.);
    assert!(rig.auditioned_take().is_some());
    rig.advance(Duration::from_millis(1));
    rig.tick();
    assert!(rig.playhead() < 50.);
    assert!(rig.auditioned_take().is_none());
    assert!(rig.transport().playing);
}

#[test]
fn transport_commands_end_the_private_run_before_they_move() {
    let (mut rig, clip, id) = notes();
    let track = rig.project().clip(clip).unwrap().track;
    rig.select_track(Some(track));
    rig.set_preferences(Preferences {
        count_in_bars: 0,
        ..Preferences::default()
    })
    .unwrap();
    let rest = 2 * BAR;
    let listen = |rig: &mut Rig| {
        rig.seek(rest);
        rig.audition_take(clip, id, None, true).unwrap();
        rig.play_for(MOMENT);
    };
    listen(&mut rig);
    rig.stop();
    assert_eq!(rig.playhead(), rest as f64);
    assert!(rig.auditioned_take().is_none());
    listen(&mut rig);
    rig.play_or_stop();
    assert!(!rig.transport().playing);
    assert_eq!(rig.playhead(), rest as f64);
    listen(&mut rig);
    let second = take(&rig, clip, 1);
    rig.audition_take(clip, second, None, true).unwrap();
    assert_eq!(rig.auditioned_take().unwrap().take, second);
    rig.play();
    assert!(rig.auditioned_take().is_none());
    assert!(rig.transport().playing);
    assert_eq!(rig.playhead(), rest as f64);
    rig.stop();
    listen(&mut rig);
    rig.seek(Q);
    assert_eq!(rig.playhead(), Q as f64);
    assert!(rig.auditioned_take().is_none());
    listen(&mut rig);
    rig.local_transport(Audition::Play(None)).unwrap();
    assert_eq!(rig.playhead(), rest as f64);
    assert!(rig.auditioned_take().is_none());
    rig.stop();
    listen(&mut rig);
    rig.set_cycle(Some((0, Q)), false);
    assert!(rig.auditioned_take().is_none());
    listen(&mut rig);
    rig.play_from(Q);
    assert!(rig.auditioned_take().is_none());
    assert_eq!(rig.playhead(), Q as f64);
    rig.stop();
    listen(&mut rig);
    rig.follow(false);
    assert!(rig.auditioned_take().is_none());
    listen(&mut rig);
    rig.record().unwrap();
    rig.play_for(TICK);
    assert_eq!(rig.recording()[0].start, rest);
    assert!(rig.auditioned_take().is_none());
    let error = rig.audition_take(clip, id, None, true).unwrap_err();
    assert_eq!(error.to_string(), "Stop recording to listen to a take.");
    rig.cancel_recording();
}

#[test]
fn edits_keep_the_audition_only_while_the_take_is_in_the_same_place() {
    let (mut rig, clip, id) = notes();
    let track = rig.project().clip(clip).unwrap().track;
    let other = rig
        .edit(|e| e.add_track(TrackKind::Audio, "", None))
        .unwrap();
    rig.audition_take(clip, id, None, true).unwrap();
    rig.edit(|e| e.rename_track(other, "Guide")).unwrap();
    rig.play_for(MOMENT);
    assert!(rig.auditioned_take().unwrap().is_playing);
    rig.edit(|e| {
        e.move_clips(&[ClipTarget {
            clip,
            track,
            start: BAR,
        }])
    })
    .unwrap();
    rig.tick();
    assert!(rig.auditioned_take().is_none());
    rig.audition_take(clip, id, None, true).unwrap();
    rig.edit(|e| e.loop_clips(&[clip], Loop::Until(3 * BAR)))
        .unwrap();
    rig.tick();
    assert!(rig.auditioned_take().is_none());
    rig.audition_take(clip, id, None, true).unwrap();
    assert_eq!(rig.auditioned_take().unwrap().range.1, 3 * BAR);
    rig.edit(|e| e.delete_take(Choice::Take(id))).unwrap();
    rig.tick();
    assert!(rig.auditioned_take().is_none());
    rig.undo(UndoScope::Edits).unwrap();
    rig.tick();
    rig.audition_take(clip, id, None, true).unwrap();
    rig.edit(|e| e.flatten_takes(&[clip])).unwrap();
    rig.tick();
    assert!(rig.auditioned_take().is_none());
}

#[test]
fn a_silenced_agent_audition_runs_to_the_end_of_its_range_and_returns() {
    let (mut rig, clip, id) = notes();
    let track = rig.project().clip(clip).unwrap().track;
    let other = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Other", None))
        .unwrap();
    rig.tick();
    let rest = 2 * BAR;
    rig.seek(rest);
    for silence in ["region", "track", "solo elsewhere"] {
        rig.audition_take(clip, id, Some((0, Q)), false).unwrap();
        assert!(peak(&rig.play_for(MOMENT)) > 0.01);
        match silence {
            "region" => rig.edit(|e| e.mute_clips(&[clip], true)).unwrap(),
            "track" => rig.edit(|e| e.mute_tracks(&[track], true)).unwrap(),
            _ => rig.solo_tracks(&[other], true),
        }
        rig.play_for(MOMENT);
        assert_eq!(peak(&rig.play_for(28 * TICK)), 0., "{silence}");
        let run = rig.auditioned_take().unwrap();
        assert!(run.is_playing && !run.is_held);
        assert_eq!(run.range, (0, Q));
        assert!((0.9 * Q as f64..Q as f64).contains(&rig.playhead()));
        rig.play_for(4 * TICK);
        assert!(rig.auditioned_take().is_none(), "{silence}");
        assert_eq!(rig.playhead(), rest as f64);
        assert!(!rig.transport().playing);
        rig.edit(|e| e.mute_clips(&[clip], false)).unwrap();
        rig.edit(|e| e.mute_tracks(&[track], false)).unwrap();
        rig.solo_nothing();
        rig.tick();
    }
}

#[test]
fn the_reason_for_silence_is_given() {
    let (mut rig, clip, id) = notes();
    let track = rig.project().clip(clip).unwrap().track;
    let other = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Other", None))
        .unwrap();
    let refusal = |rig: &mut Rig| {
        rig.audition_take(clip, id, None, true)
            .unwrap_err()
            .to_string()
    };
    rig.seek(2 * BAR);
    rig.audition_take(clip, id, None, true).unwrap();
    rig.edit(|e| e.mute_tracks(&[track], true)).unwrap();
    assert_eq!(
        refusal(&mut rig),
        "“Keys” is muted. Unmute it to hear the take."
    );
    rig.end_audition();
    assert_eq!(rig.playhead(), (2 * BAR) as f64);
    rig.edit(|e| e.mute_tracks(&[track], false)).unwrap();
    rig.edit(|e| e.mute_clips(&[clip], true)).unwrap();
    assert_eq!(
        refusal(&mut rig),
        "This region is muted. Unmute it to hear the take."
    );
    rig.edit(|e| e.mute_clips(&[clip], false)).unwrap();
    rig.solo_tracks(&[other], true);
    assert_eq!(
        refusal(&mut rig),
        "“Keys” is silent because another track is soloed. End solo to hear the take."
    );
    rig.solo_nothing();
    assert!(
        rig.audition_take(clip, id, Some((BAR, 2 * BAR)), false)
            .is_err()
    );
    rig.play();
    assert_eq!(
        refusal(&mut rig),
        "Playback is outside this take. Stop it, or move the playhead into the take."
    );
    rig.stop();
    let folder = rig
        .edit(|e| e.create_track_stack(&[track], moss_project_model::StackKind::Folder, "Band"))
        .unwrap();
    rig.edit(|e| e.add_points(Automated::Mute(folder), &[(0, 1.), (Q, 0.)]))
        .unwrap();
    assert_eq!(
        refusal(&mut rig),
        "“Band” is muted. Unmute it to hear the take."
    );
    rig.edit(|e| e.ignore_automation(&[folder], true)).unwrap();
    let slot = rig.project().instrument(track).unwrap().id;
    rig.remove_plugin(slot).unwrap();
    rig.tick();
    assert_eq!(
        refusal(&mut rig),
        concat!("Nothing on this ", computer!(), " can play this take.")
    );
    let missing = FileHash([5; 32]);
    let audio = put(&mut rig, other, missing, 0, BAR);
    put(&mut rig, other, FileHash([6; 32]), 0, BAR);
    let absent = take(&rig, audio, 1);
    let error = rig.audition_take(audio, absent, None, true).unwrap_err();
    assert_eq!(
        error.to_string(),
        concat!(
            "“Take 2” is not on this ",
            computer!(),
            " yet. Try again when its file has arrived."
        )
    );
}

#[test]
fn a_missing_take_leaves_the_previous_take_playing() {
    let (mut rig, clip, first) = audio();
    let track = rig.project().clip(clip).unwrap().track;
    let second = take(&rig, clip, 1);
    put(&mut rig, track, FileHash([5; 32]), Q, Q + BAR);
    let missing = take(&rig, clip, 2);
    let rest = 2 * BAR;
    rig.seek(rest);
    rig.local_transport(Audition::Take(clip, first, None))
        .unwrap();
    levels(&rig.advance(MOMENT), 0.125);
    let before = rig.playhead();
    let error = rig
        .local_transport(Audition::Take(clip, missing, None))
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Try again when its file has arrived.")
    );
    assert_eq!(rig.auditioned_take().unwrap().take, first);
    assert_eq!(rig.playhead(), before);
    levels(&rig.advance(MOMENT), 0.125);

    rig.local_transport(Audition::Take(clip, second, None))
        .unwrap();
    assert_eq!(rig.auditioned_take().unwrap().take, second);
    levels(&rig.advance(MOMENT), 0.375);
    rig.stop();
    assert_eq!(rig.playhead(), rest as f64);
}

#[test]
fn a_take_that_fails_to_prepare_leaves_the_previous_take_playing() {
    let (mut rig, clip, first) = audio();
    let track = rig.project().clip(clip).unwrap().track;
    let slow = recording(&rig, "slow.wav", [0.5, 0.]);
    let current = recording(&rig, "current.wav", [0.25, 0.]);
    rig.edit(|e| e.set_tempo_at(0, Bpm::new(40.).unwrap()))
        .unwrap();
    let slow_clip = put(&mut rig, track, slow, 8 * BAR, 9 * BAR);
    rig.edit(|e| e.set_follow_tempo(&[slow_clip], true))
        .unwrap();
    rig.edit(|e| e.set_tempo_at(0, Bpm::new(400.).unwrap()))
        .unwrap();
    put(&mut rig, track, current, 8 * BAR, 9 * BAR);
    let slow_take = take(&rig, slow_clip, 0);
    rig.until("the original is ready", |s| {
        s.file_state(slow) == FileState::Ready && s.file_state(current) == FileState::Ready
    });
    for stop in [true, false] {
        rig.local_transport(Audition::Take(clip, first, None))
            .unwrap();
        rig.local_transport(Audition::Take(slow_clip, slow_take, None))
            .unwrap();
        assert_eq!(rig.auditioned_take().unwrap().take, first);
        if stop {
            rig.local_transport(Audition::StopAudition).unwrap();
            rig.tick();
            assert!(rig.auditioned_take().is_none());
        }
    }
    support::wait_for_message([&mut rig], "the stretch failed", |[s]| {
        s.notices()
            .iter()
            .any(|text| text.contains("could not stretch the audio"))
    });
    assert_eq!(rig.auditioned_take().unwrap().take, first);
    assert!(rig.auditioned_take().unwrap().is_playing);
}

#[test]
fn a_track_that_plays_its_input_cannot_play_a_take() {
    let (mut rig, clip, id) = audio();
    let track = rig.project().clip(clip).unwrap().track;
    let _microphone = rig.use_offline_input(1);
    rig.set_monitoring(track, true).unwrap();
    rig.tick();
    let error = rig.audition_take(clip, id, None, true).unwrap_err();
    assert_eq!(
        error.to_string(),
        "“Voice” plays its input. Turn off its input monitoring to hear the take."
    );
    rig.set_monitoring(track, false).unwrap();
    // Record enable alone lets the regions play.
    rig.arm_track(track, true);
    rig.tick();
    rig.audition_take(clip, id, None, true).unwrap();
}

#[test]
fn an_armed_track_says_that_its_regions_are_heard_during_a_private_run() {
    let (mut rig, clip, id) = audio();
    let track = rig.project().clip(clip).unwrap().track;
    let _microphone = rig.use_offline_input(1);
    rig.arm_track(track, true);
    rig.tick();
    let heard = |rig: &Rig| rig.track_state(track).input_monitoring;
    assert_eq!(heard(&rig), InputMonitoring::Input);
    rig.audition_take(clip, id, None, true).unwrap();
    assert_eq!(heard(&rig), InputMonitoring::Playback);
    levels(&rig.play_for(MOMENT), 0.125);
    rig.end_audition();
    assert_eq!(heard(&rig), InputMonitoring::Input);
}

#[test]
fn a_typed_value_counts_as_soon_as_the_private_run_ends() {
    let (mut rig, clip, id) = notes();
    let track = rig.project().clip(clip).unwrap().track;
    let volume = Automated::Volume(track);
    rig.edit(|e| e.add_points(volume, &[(0, -12.), (Q, 0.)]))
        .unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.tick();
    rig.audition_take(clip, id, None, true).unwrap();
    rig.play_for(MOMENT);
    rig.end_audition();
    rig.set_value(volume, -3.).unwrap();
    assert_eq!(rig.project().points(volume)[0].value, -3.);
}

#[test]
fn a_move_in_the_last_half_of_the_output_buffer_is_private() {
    let (mut rig, clip, id) = notes();
    let track = rig.project().clip(clip).unwrap().track;
    let slot = rig.project().instrument(track).unwrap().id;
    let knob = Automated::Parameter(slot, 7);
    rig.edit(|e| e.add_points(knob, &[(0, 0.1), (Q, 0.9)]))
        .unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.tick();
    let before = rig.project().points(knob);
    rig.audition_take(clip, id, None, true).unwrap();
    rig.play_for(MOMENT);
    rig.end_audition();
    let late = nanos(&rig) + 4_000_000;
    rig.advance(TICK);
    rig.plugin().gesture(late, ParameterEdit::Moved(7, 0.5));
    rig.plugin().gesture(late, ParameterEdit::Released(7));
    rig.tick();
    assert_eq!(rig.project().points(knob), before);
}

#[test]
fn a_finger_that_is_on_the_knob_when_a_private_run_starts_writes_nothing() {
    let (mut rig, clip, id) = notes();
    let track = rig.project().clip(clip).unwrap().track;
    let knob = Automated::Parameter(slot_of(&rig, clip), 7);
    rig.edit(|e| e.add_points(knob, &[(0, 0.1), (Q, 0.9)]))
        .unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    let before = rig.project().points(knob);
    rig.plugin().gesture(nanos(&rig), ParameterEdit::Touched(7));
    rig.tick();
    rig.audition_take(clip, id, None, true).unwrap();
    rig.advance(MOMENT);
    // Both arrive in the same tick.
    let now = nanos(&rig);
    rig.plugin().gesture(now, ParameterEdit::Moved(7, 0.5));
    rig.plugin().gesture(now, ParameterEdit::Released(7));
    rig.play_for(MOMENT);
    rig.end_audition();
    rig.play_for(MOMENT);
    assert_eq!(rig.project().points(knob), before);
}

#[test]
fn a_late_move_of_the_first_of_two_private_runs_stays_private() {
    for pause in [false, true] {
        let (mut rig, clip, id) = notes();
        let track = rig.project().clip(clip).unwrap().track;
        let source = rig.project().clip(clip).unwrap().source;
        rig.set_automation_mode(&[track], AutomationMode::Touch);
        rig.audition_take(clip, id, None, true).unwrap();
        rig.play_for(MOMENT);
        let first = nanos(&rig) - 50_000_000;
        if pause {
            rig.end_audition();
            rig.advance(MOMENT);
        }
        rig.audition_take(clip, id, None, true).unwrap();
        rig.plugin().gesture(first, ParameterEdit::Moved(7, 0.5));
        rig.plugin().gesture(first, ParameterEdit::Released(7));
        rig.play_for(MOMENT);
        rig.end_audition();
        assert!(rig.project().controls(source).is_empty(), "{pause}");
    }
}

#[test]
fn a_private_run_does_not_write_faders_or_late_plugin_moves() {
    let (mut rig, clip, id) = notes();
    let region = rig.project().clip(clip).unwrap();
    let (track, source) = (region.track, region.source);
    let volume = Automated::Volume(track);
    rig.edit(|e| e.add_points(volume, &[(0, -12.), (Q, 0.)]))
        .unwrap();
    rig.set_automation_mode(&[track], AutomationMode::Write);
    rig.tick();
    let points = rig.project().points(volume);
    let plugin = rig.plugin();
    let slot = rig.project().instrument(track).unwrap().id;
    let start = nanos(&rig);
    rig.audition_take(clip, id, None, true).unwrap();
    rig.play_for(MOMENT);
    rig.hold(volume, -3.);
    rig.play_for(MOMENT / 2);
    rig.release(volume).unwrap();
    plugin.gesture(start + 50_000_000, ParameterEdit::Moved(7, 0.25));
    plugin.gesture(start + 60_000_000, ParameterEdit::Released(7));
    rig.play_for(MOMENT);
    assert_eq!(rig.last_touched(), Some((slot, 7)));
    let late = start + 150_000_000;
    rig.advance(MOMENT);
    rig.end_audition();
    plugin.gesture(late, ParameterEdit::Moved(7, 0.75));
    plugin.gesture(late, ParameterEdit::Released(7));
    rig.play_for(MOMENT);
    assert_eq!(rig.project().points(volume), points);
    assert!(rig.project().controls(source).is_empty());
}

#[test]
fn a_stretched_take_waits_while_the_comp_plays() {
    let mut rig = Rig::new("Local");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Audio, "", None))
        .unwrap();
    let first = recording(&rig, "slow.wav", [0.125, 0.]);
    let second = recording(&rig, "fast.wav", [0.375, 0.25]);
    let clip = put(&mut rig, track, first, 0, BAR);
    rig.edit(|e| e.set_follow_tempo(&[clip], true)).unwrap();
    rig.edit(|e| e.set_tempo_at(0, Bpm::new(150.).unwrap()))
        .unwrap();
    put(&mut rig, track, second, 0, BAR);
    let id = take(&rig, clip, 0);
    rig.until("the originals are ready", |s| {
        s.file_state(first) == FileState::Ready && s.file_state(second) == FileState::Ready
    });
    rig.seek(2 * BAR);
    rig.audition_take(clip, id, None, true).unwrap();
    assert!(!rig.auditioned_take().unwrap().is_playing);
    rig.play_or_stop();
    assert_eq!(rig.playhead(), (2 * BAR) as f64);
    assert!(!rig.transport().playing);
    rig.play_from(0);
    levels(&rig.advance(MOMENT), 0.375);
    rig.audition_take(clip, id, None, true).unwrap();
    assert!(!rig.auditioned_take().unwrap().is_playing);
    // A new plan must not have it too early.
    rig.edit(|e| e.rename_track(track, "Slow")).unwrap();
    rig.tick();
    levels(&rig.advance(MOMENT), 0.375);
    rig.end_audition();
    assert!(rig.auditioned_take().is_none());
    levels(&rig.advance(MOMENT), 0.375);
    rig.audition_take(clip, id, None, true).unwrap();
    support::wait_for_message([&mut rig], "the stretch is ready", |[s]| {
        s.auditioned_take().unwrap().is_playing
    });
    let heard = rig.advance(MOMENT);
    assert!(peak(&heard[heard.len() / 2..]) > 0.01);
    assert!(heard.last().unwrap().abs() < 0.001);
    rig.end_audition();
    levels(&rig.advance(MOMENT), 0.375);
}

#[test]
fn a_take_that_cannot_be_stretched_is_refused_with_the_reason() {
    let mut rig = Rig::new("Local");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Audio, "", None))
        .unwrap();
    let file = recording(&rig, "slow.wav", [0.125, 0.]);
    rig.edit(|e| e.set_tempo_at(0, Bpm::new(40.).unwrap()))
        .unwrap();
    let clip = put(&mut rig, track, file, 0, BAR);
    put(&mut rig, track, file, 0, BAR);
    rig.edit(|e| e.set_follow_tempo(&[clip], true)).unwrap();
    rig.edit(|e| e.set_tempo_at(0, Bpm::new(400.).unwrap()))
        .unwrap();
    rig.until("the original is ready", |s| {
        s.file_state(file) == FileState::Ready
    });
    let id = take(&rig, clip, 0);
    for is_chosen in [false, true] {
        if is_chosen {
            rig.edit(|e| e.choose_take(clip, Choice::Take(id))).unwrap();
        }
        support::wait_for_message([&mut rig], "the reason", |[s]| {
            let error = s.audition_take(clip, id, None, true).err();
            error.is_some_and(|e| e.to_string().contains("could not stretch"))
        });
        assert!(rig.auditioned_take().is_none());
    }
}

fn share(local: &mut Rig) -> Rig {
    let mut remote = Rig::without_project("Remote");
    local.share().unwrap();
    local.until("the invitation", |s| {
        s.sharing().status == SharingStatus::Connected && s.sharing().unsent == 0
    });
    remote.join(local.sharing().invite.as_deref().unwrap());
    until([local, &mut remote], "both connected", |[a, b]| {
        a.people().iter().any(|p| !p.is_me && p.is_online)
            && b.editor().document() == a.editor().document()
    });
    remote
}

#[test]
fn a_remote_flatten_or_deletion_ends_only_the_audition_and_a_new_choice_waits_for_release() {
    #[derive(Clone, Copy, Debug)]
    enum Edit {
        Flatten,
        Delete,
        Choose,
    }
    let (mut local, clip, first) = audio();
    let track = local.project().clip(clip).unwrap().track;
    let second = take(&local, clip, 1);
    let third = recording(&local, "third.wav", [0.5, 0.]);
    put(&mut local, track, third, Q, Q + BAR);
    local.until("the third take", |s| {
        s.file_state(third) == FileState::Ready
    });
    local.select_track(None);
    let mut remote = share(&mut local);
    local.follow(false);
    let rest = 2 * BAR;
    for playing in [false, true] {
        // A changed selection tells us Remote has fresh news of Local's transport.
        let presence = |local: &mut Rig, remote: &mut Rig, selected| {
            local.select_track(selected);
            support::wait_for_message([local, remote], "the selection", |[_, b]| {
                let Some(me) = b.people().into_iter().find(|p| !p.is_me && p.is_online) else {
                    return false;
                };
                if me.selected_track != selected {
                    return false;
                }
                assert!(!me.is_following);
                assert_eq!(me.is_playing, playing);
                if !playing {
                    assert_eq!(me.playhead, Some(rest as f64));
                }
                true
            });
        };
        for edit in [Edit::Flatten, Edit::Delete, Edit::Choose] {
            let history = local.editor().history_len();
            if playing {
                local.play_from(2 * Q);
                levels(&local.play_for(MOMENT), 0.5);
            } else {
                local.seek(rest);
            }
            local.audition_take(clip, first, None, true).unwrap();
            levels(&local.play_for(MOMENT), 0.125);
            presence(&mut local, &mut remote, Some(track));
            let listening = local.auditioned_take().unwrap();
            let here = local.playhead();
            remote
                .edit(|e| match edit {
                    Edit::Flatten => e.flatten_takes(&[clip]).map(drop),
                    Edit::Delete => e.delete_clips(&[clip]),
                    Edit::Choose => e.choose_take(clip, Choice::Take(second)),
                })
                .unwrap();
            // Hold the offline clocks still while the edit travels.
            let expected = remote.editor().document().clone();
            support::wait_for_message([&mut local, &mut remote], "the edit", |[a, _]| {
                a.editor().document() == &expected
            });
            if playing || matches!(edit, Edit::Choose) {
                assert_eq!(local.playhead(), here);
            }
            if matches!(edit, Edit::Choose) {
                assert_eq!(local.auditioned_take(), Some(listening));
                assert_eq!(local.transport().playing, playing);
                levels(&local.play_for(MOMENT), 0.125);
                let at = local.playhead();
                local.end_audition();
                if playing {
                    assert_eq!(local.playhead(), at);
                }
            }
            assert!(local.auditioned_take().is_none(), "{edit:?}");
            assert_eq!(local.transport().playing, playing);
            presence(&mut local, &mut remote, None);
            if !playing {
                assert_eq!(local.playhead(), rest as f64);
                local.advance(TICK);
                assert_eq!(peak(&local.advance(TICK)), 0.);
                assert_eq!(local.playhead(), rest as f64);
                local.play_from(2 * Q);
            }
            let at = local.playhead();
            let left = match edit {
                Edit::Flatten => 0.5,
                Edit::Delete => 0.,
                Edit::Choose => 0.375,
            };
            levels(&local.play_for(MOMENT), left);
            assert!(local.playhead() > at);
            assert!(!local.follow_state().is_following);
            assert!(!remote.transport().playing);
            assert!(remote.auditioned_take().is_none());
            assert!(remote.follow_state().leader.is_none());
            // Catch even an audition sent and undone before we looked.
            let editor = local.editor();
            assert!(
                !editor
                    .changes_since(history)
                    .any(|c| editor.is_from_here(c))
            );
            assert!(editor.unsent().next().is_none());
            assert_eq!(remote.editor().document(), &expected);
            local.stop();
            remote.undo(UndoScope::Edits).unwrap();
            until([&mut local, &mut remote], "the folder is back", |[a, b]| {
                a.editor().document() == b.editor().document()
            });
        }
    }
}

#[test]
fn a_new_cycle_of_the_room_ends_the_private_run_and_holds_for_the_next_play() {
    let (mut local, clip, id) = notes();
    let mut remote = share(&mut local);
    local.follow(true);
    remote.follow(true);
    // A stopped room shares cycle changes once both have followed a command.
    let rest = 2 * BAR;
    remote.seek(rest);
    until([&mut local, &mut remote], "both at rest", |[a, b]| {
        a.playhead() == rest as f64 && b.follow_state().leader == Some(b.editor().me())
    });
    local.audition_take(clip, id, None, true).unwrap();
    local.play_for(MOMENT);
    let cycle = Some((0, Q));
    remote.set_cycle(cycle, true);
    support::wait_for_message([&mut local, &mut remote], "the room cycle", |[a, _]| {
        a.transport().active_cycle() == cycle
    });
    assert!(local.auditioned_take().is_none());
    assert_eq!(local.playhead(), rest as f64);
    local.play_for(MOMENT);
    assert_eq!(local.playhead(), rest as f64);
    local.play();
    until([&mut local, &mut remote], "playing together", |[a, b]| {
        a.transport().playing && b.transport().playing && a.playhead() < Q as f64
    });
    local.advance(6 * MOMENT);
    assert!((0.0..Q as f64).contains(&local.playhead()));
}

#[test]
fn stop_cancels_shared_play_while_a_take_is_heard_from_rest() {
    let (mut local, clip, id) = notes();
    let mut remote = share(&mut local);
    local.follow(true);
    remote.follow(true);
    let rest = 2 * BAR;
    remote.seek(rest);
    until([&mut local, &mut remote], "both at rest", |[a, b]| {
        a.playhead() == rest as f64 && b.follow_state().leader == Some(b.editor().me())
    });

    local.play_from(Q);
    // Until the next tick, the running session cannot have heard its own command.
    assert!(!local.transport().playing);
    local.audition_take(clip, id, None, true).unwrap();
    assert!(local.auditioned_take().unwrap().is_playing);
    local.stop();
    assert!(local.auditioned_take().is_none());
    assert_eq!(local.playhead(), rest as f64);
    until(
        [&mut local, &mut remote],
        "Stop has reached both sides",
        |[a, b]| {
            let leader = Some(a.editor().me());
            a.follow_state().leader == leader
                && b.follow_state().leader == leader
                && !a.transport().playing
                && !b.transport().playing
                && b.playhead() == rest as f64
        },
    );
    assert!(!remote.transport().playing);
}

#[test]
fn stop_cancels_shared_play_while_a_file_is_heard_from_rest() {
    let (mut local, _, _) = audio();
    let file = recording(&local, "first.wav", [0.125, 0.]);
    let mut remote = share(&mut local);
    local.follow(true);
    remote.follow(true);
    let rest = 2 * BAR;
    remote.seek(rest);
    until([&mut local, &mut remote], "both at rest", |[a, b]| {
        a.playhead() == rest as f64 && b.follow_state().leader == Some(b.editor().me())
    });

    local.play_from(Q);
    local.play_file(file, 0).unwrap();
    assert!(local.listening().is_some());
    local.stop();
    assert!(local.listening().is_none());
    until(
        [&mut local, &mut remote],
        "Stop has reached both sides",
        |[a, b]| {
            let leader = Some(a.editor().me());
            a.follow_state().leader == leader
                && b.follow_state().leader == leader
                && !a.transport().playing
                && !b.transport().playing
                && b.playhead() == rest as f64
        },
    );
}

#[test]
fn a_private_run_keeps_the_old_position_in_the_room_and_yields_to_play() {
    let (mut local, clip, id) = notes();
    let mut remote = share(&mut local);
    local.select_track(None);
    local.seek(2 * BAR);
    local.audition_take(clip, id, None, true).unwrap();
    local.play_for(MOMENT);
    assert_ne!(local.playhead(), (2 * BAR) as f64);
    remote.follow(true);
    let track = local.project().clip(clip).unwrap().track;
    local.select_track(Some(track));
    until([&mut local, &mut remote], "the new selection", |[_, b]| {
        b.people()
            .iter()
            .any(|p| !p.is_me && p.is_following && p.selected_track == Some(track))
    });
    let seen = remote.people().into_iter().find(|p| !p.is_me).unwrap();
    assert!(!seen.is_playing);
    assert_eq!(seen.playhead, Some((2 * BAR) as f64));
    assert!(local.auditioned_take().is_some());
    remote.seek(BAR);
    until([&mut local, &mut remote], "the room moved", |[a, _]| {
        a.auditioned_take().is_none() && a.playhead() == BAR as f64
    });
    local.play_for(MOMENT);
    assert_eq!(local.playhead(), BAR as f64);
    local.audition_take(clip, id, None, true).unwrap();
    local.play_for(MOMENT);
    let volume = Automated::Volume(track);
    let curve = [(0, -12.), (BAR, 0.)];
    local.edit(|e| e.add_points(volume, &curve)).unwrap();
    local.set_automation_mode(&[track], AutomationMode::Write);
    let before = |s: &Session| {
        let mut points = s.project().points(volume).to_vec();
        points.retain(|point| point.tick < 2 * Q);
        points
    };
    let points = before(&local);
    remote.play_from(3 * BAR);
    until([&mut local, &mut remote], "the room begins", |[a, _]| {
        a.transport().playing
    });
    let here = local.playhead();
    assert!(here == BAR as f64 || here >= (3 * BAR) as f64, "{here}");
    until([&mut local, &mut remote], "the room plays", |[a, b]| {
        a.transport().playing && b.transport().playing && a.playhead() > (3 * BAR) as f64
    });
    assert!(local.auditioned_take().is_none());
    let here = local.playhead();
    local.play_for(MOMENT);
    assert!(local.playhead() > here);
    local.stop();
    local.tick();
    assert_eq!(before(&local), points);
}

#[test]
fn a_plugin_move_from_before_the_audition_is_kept() {
    let edited = |listens: bool| {
        let (mut rig, clip, id) = notes();
        let track = rig.project().clip(clip).unwrap().track;
        let slot = rig.project().instrument(track).unwrap().id;
        let parameter = Automated::Parameter(slot, 7);
        rig.edit(|e| e.add_points(parameter, &[(0, 0.1), (Q, 0.9)]))
            .unwrap();
        rig.set_automation_mode(&[track], AutomationMode::Touch);
        rig.tick();
        let plugin = rig.plugin();
        let now = nanos(&rig);
        rig.advance(MOMENT);
        if listens {
            rig.audition_take(clip, id, None, true).unwrap();
        }
        plugin.gesture(now, ParameterEdit::Moved(7, 0.5));
        plugin.gesture(now, ParameterEdit::Released(7));
        rig.tick();
        rig.end_audition();
        rig.tick();
        let points = rig.project().points(parameter);
        points.iter().map(|p| (p.tick, p.value)).collect::<Vec<_>>()
    };
    let alone = edited(false);
    assert_eq!(alone[0], (0, 0.5));
    assert_eq!(edited(true), alone);
}

#[test]
fn a_key_held_to_the_end_of_an_audition_is_not_recorded_afterwards() {
    let (mut rig, clip, id) = notes();
    let track = rig.project().clip(clip).unwrap().track;
    rig.select_track(Some(track));
    rig.set_preferences(Preferences {
        count_in_bars: 0,
        ..Preferences::default()
    })
    .unwrap();
    rig.tick();
    rig.audition_take(clip, id, None, true).unwrap();
    rig.play_for(MOMENT);
    rig.play_live(LiveEvent::NoteOn {
        key: 72,
        velocity: 100,
    });
    rig.play_for(MOMENT);
    rig.end_audition();
    rig.seek(8 * BAR);
    rig.record().unwrap();
    rig.play_for(3 * MOMENT);
    rig.stop();
    rig.until("the recording is over", |s| !s.has_pending_recording());
    let project = rig.project();
    let played = |clip: &moss_project_model::Clip| !project.notes(clip.source).is_empty();
    assert!(
        !project
            .clips_on(track)
            .any(|clip| clip.start >= 8 * BAR && played(clip))
    );
}

/// Exactly as long each time. [`Rig::play_for`] also makes up for what a wait before it left.
fn pass(rig: &mut Rig, time: Duration) -> Vec<f32> {
    let mut heard = Vec::new();
    for _ in 0..time.as_millis() / support::TICK.as_millis() {
        rig.tick();
        heard.extend(rig.advance(support::TICK));
    }
    rig.tick();
    heard
}

fn key(rig: &mut Rig, key: u8, is_down: bool) {
    rig.play_live(match is_down {
        true => LiveEvent::NoteOn { key, velocity: 90 },
        false => LiveEvent::NoteOff { key },
    });
}

fn tap(rig: &mut Rig, note: u8) {
    key(rig, note, true);
    pass(rig, MOMENT);
    key(rig, note, false);
}

fn nothing_to_capture(rig: &mut Rig) {
    let before = rig.editor().document().clone();
    let error = rig.capture_midi().unwrap_err().to_string();
    assert!(error.starts_with("Nothing to capture."), "{error}");
    assert_eq!(rig.editor().document(), &before);
}

fn track_of(rig: &Rig, clip: ClipId) -> TrackId {
    rig.project().clip(clip).unwrap().track
}

fn hears_the_take(rig: &mut Rig) {
    assert!(rig.auditioned_take().unwrap().is_playing);
    let heard = crossings(&pass(rig, MOMENT));
    assert!((21..=23).contains(&heard), "{heard}");
}

#[test]
fn a_performance_is_captured_unchanged_after_or_while_listening_from_rest() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Listen {
        Never,
        Before,
        During,
    }
    let captured = |listen: Listen| {
        let (mut rig, clip, id) = notes();
        let track = track_of(&rig, clip);
        rig.select_track(Some(track));
        rig.play_from(2 * BAR);
        pass(&mut rig, MOMENT);
        rig.play_live(LiveEvent::Sustain(true));
        tap(&mut rig, 72);
        // The last chord is still down at Stop.
        key(&mut rig, 74, true);
        pass(&mut rig, MOMENT);
        rig.stop();
        let rest = rig.playhead();
        pass(&mut rig, MOMENT);
        if listen != Listen::Never {
            rig.audition_take(clip, id, None, true).unwrap();
            key(&mut rig, 74, false);
            tap(&mut rig, 76);
            rig.play_live(LiveEvent::Sustain(false));
            hears_the_take(&mut rig);
        }
        if listen == Listen::Before {
            rig.end_audition();
            pass(&mut rig, MOMENT);
        }
        rig.capture_midi().unwrap();
        if listen == Listen::During {
            hears_the_take(&mut rig);
            nothing_to_capture(&mut rig);
            rig.end_audition();
        }
        pass(&mut rig, MOMENT);
        assert_eq!(rig.playhead().round(), rest.round());
        let played = rig.project().performance(track);
        rig.play_from(2 * BAR);
        (played, pass(&mut rig, 6 * MOMENT))
    };
    let alone = captured(Listen::Never);
    let keys: Vec<_> = alone.0.notes.iter().map(|n| n.key).collect();
    assert_eq!(keys, [57, 57, 72, 74]);
    for listen in [Listen::Before, Listen::During] {
        assert_eq!(captured(listen), alone, "{listen:?}");
    }
}

#[test]
fn what_is_played_to_a_take_from_rest_is_not_captured() {
    use moss_midi_input::{Message, MidiEvent};
    let (mut rig, clip, id) = notes();
    let track = track_of(&rig, clip);
    rig.select_track(Some(track));
    rig.audition_take(clip, id, None, true).unwrap();
    rig.play_live(LiveEvent::Sustain(true));
    tap(&mut rig, 72);
    let velocity = 90;
    let message = Message::NoteOn { key: 74, velocity };
    rig.keyboards.inject(MidiEvent {
        source: 1,
        host_time: rig.host_time(),
        channel: 0,
        message,
    });
    nothing_to_capture(&mut rig);
    pass(&mut rig, MOMENT);
    assert!(rig.auditioned_take().unwrap().is_playing);
    nothing_to_capture(&mut rig);
    rig.end_audition();
    nothing_to_capture(&mut rig);
    pass(&mut rig, MOMENT);
    nothing_to_capture(&mut rig);
}

#[test]
fn a_take_held_during_playback_changes_no_capture_and_nothing_that_plays_after_it() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Release {
        Never,
        AtOnce,
        Later,
    }
    let performed = |overlapping, on_the_same: bool, release: Release| {
        let (mut rig, clip, id) = notes();
        let (pad, slot) = rig.add_instrument("Pad");
        rig.until("the pad is ready", |s| {
            s.slot_state(slot).status == SlotStatus::Ready
                && s.project().slot(slot).unwrap().state.is_some()
        });
        let track = if on_the_same {
            track_of(&rig, clip)
        } else {
            pad
        };
        rig.select_track(Some(track));
        rig.set_overlapping_midi(overlapping);
        rig.set_cycle(Some((0, BAR)), true);
        rig.play();
        pass(&mut rig, MOMENT);
        if release != Release::Never {
            rig.audition_take(clip, id, None, true).unwrap();
        }
        tap(&mut rig, 72);
        pass(&mut rig, MOMENT);
        let regions = rig.capture_midi_for(None).unwrap();
        if release == Release::AtOnce {
            rig.end_audition();
        }
        if release == Release::Later {
            hears_the_take(&mut rig);
            rig.end_audition();
        } else {
            pass(&mut rig, MOMENT);
        }
        assert!(rig.auditioned_take().is_none());
        let captured = rig.project().clip(regions[0]).unwrap();
        assert_eq!((regions.len(), captured.track), (1, track));
        // The next pass strikes each note again.
        pass(&mut rig, 17 * MOMENT);
        (
            rig.project().performance(track),
            pass(&mut rig, 10 * MOMENT),
        )
    };
    let modes = [OverlappingMidi::Merge, OverlappingMidi::TakeFolder];
    for (mode, on_the_same) in modes.into_iter().flat_map(|m| [(m, false), (m, true)]) {
        let alone = performed(mode, on_the_same, Release::Never);
        let note = alone.0.notes.iter().find(|n| n.key == 72).unwrap();
        // 100 ms at 120 bpm.
        assert!((note.start - Q / 5).abs() < Q / 50, "{note:?}");
        for release in [Release::AtOnce, Release::Later] {
            let heard = performed(mode, on_the_same, release);
            assert_eq!(heard.0, alone.0, "{mode:?}, {on_the_same}, {release:?}");
            assert!(heard.1 == alone.1, "{mode:?}, {on_the_same}, {release:?}");
        }
    }
}

#[test]
fn keys_and_pedals_held_over_an_audition_count_as_over_play_and_stop() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum First {
        PlayAndStop,
        ListenAndRelease,
        ListenUntilPlay,
    }
    let captured = |first: First, before: bool| {
        let (mut rig, clip, id) = notes();
        let track = track_of(&rig, clip);
        rig.select_track(Some(track));
        let press = |rig: &mut Rig| {
            rig.play_live(LiveEvent::Sustain(true));
            key(rig, 72, true);
        };
        if before {
            press(&mut rig);
        }
        pass(&mut rig, MOMENT);
        match first {
            First::PlayAndStop => rig.play_from(0),
            _ => rig.audition_take(clip, id, None, true).unwrap(),
        }
        pass(&mut rig, MOMENT);
        if !before {
            press(&mut rig);
        }
        pass(&mut rig, MOMENT);
        match first {
            First::PlayAndStop => rig.stop(),
            First::ListenAndRelease => rig.end_audition(),
            First::ListenUntilPlay => {}
        }
        if first != First::ListenUntilPlay {
            pass(&mut rig, MOMENT);
        }
        rig.play_from(2 * BAR);
        pass(&mut rig, MOMENT);
        key(&mut rig, 72, false);
        rig.play_live(LiveEvent::Sustain(false));
        nothing_to_capture(&mut rig);
        tap(&mut rig, 76);
        pass(&mut rig, MOMENT);
        rig.capture_midi().unwrap();
        rig.project().performance(track)
    };
    for before in [false, true] {
        let played = captured(First::PlayAndStop, before);
        let keys: Vec<_> = played.notes.iter().map(|n| n.key).collect();
        assert_eq!(keys, [57, 57, 76]);
        for first in [First::ListenAndRelease, First::ListenUntilPlay] {
            assert_eq!(captured(first, before), played, "{before}, {first:?}");
        }
    }
}

#[test]
fn a_region_gain_in_the_hand_is_heard_in_the_auditioned_take() {
    let (mut rig, clip, first) = audio();
    let twice = 20. * 2_f64.log10();
    let hold = |rig: &mut Rig| rig.hold_region_gains([(clip, twice)].into());
    for playing in [false, true] {
        if playing {
            rig.play_from(2 * Q);
        }
        rig.audition_take(clip, first, None, true).unwrap();
        levels(&rig.play_for(MOMENT), 0.125);
        hold(&mut rig);
        levels(&rig.play_for(MOMENT), 0.25);
        // As with Escape.
        rig.hold_region_gains(Default::default());
        levels(&rig.play_for(MOMENT), 0.125);
        hold(&mut rig);
        rig.end_audition();
        if playing {
            levels(&rig.play_for(MOMENT), 0.75);
        }
        rig.audition_take(clip, first, None, true).unwrap();
        levels(&rig.play_for(MOMENT), 0.25);
        // As at the end of the drag.
        rig.edit(|e| e.set_clip_gain(&[clip], twice)).unwrap();
        rig.hold_region_gains(Default::default());
        levels(&rig.play_for(MOMENT), 0.25);
        rig.end_audition();
        rig.stop();
        rig.play_from(2 * Q);
        levels(&rig.play_for(MOMENT), 0.75);
        rig.undo(UndoScope::Edits).unwrap();
        levels(&rig.play_for(MOMENT), 0.375);
        rig.stop();
    }
}

#[test]
fn play_by_somebody_else_during_an_audition_leaves_the_performance_before_it_alone() {
    let (mut local, clip, id) = notes();
    let track = track_of(&local, clip);
    local.select_track(Some(track));
    local.play_from(4 * BAR);
    local.play_for(MOMENT);
    key(&mut local, 72, true);
    local.play_for(2 * MOMENT);
    // The key is still down at Stop.
    local.stop();
    let end = local.playhead().round() as Ticks;
    key(&mut local, 72, false);
    let mut remote = share(&mut local);
    local.follow(true);
    remote.follow(true);
    local.audition_take(clip, id, None, true).unwrap();
    tap(&mut local, 76);
    key(&mut local, 77, true);
    let mut clock = moss_sharing::test_relay::Clock::start();
    remote.play_from(8 * BAR);
    support::wait_for_message([&mut local, &mut remote], "the room begins", |[a, _]| {
        a.transport().playing
    });
    assert!(local.auditioned_take().is_none());
    // The room starts a little later, so that everybody hears it together.
    assert!(local.playhead() < (8 * BAR) as f64);
    local.capture_midi().unwrap();
    let notes = |rig: &Rig| {
        let notes = rig.project().performance(track).notes;
        let notes = notes.iter().filter(|n| n.start >= BAR);
        notes.map(|n| (n.key, n.start, n.end)).collect::<Vec<_>>()
    };
    let first = notes(&local);
    assert_eq!((first.len(), first[0].0), (1, 72));
    assert!((first[0].2 - end).abs() <= 1, "{first:?} ends at {end}");
    // That is 0.3 s after Play.
    for _ in 0..40 {
        clock.advance(TICK);
        for rig in [&mut local, &mut remote] {
            rig.let_pass(TICK);
            rig.tick();
        }
    }
    assert!(local.playhead() > (8 * BAR) as f64);
    key(&mut local, 77, false);
    nothing_to_capture(&mut local);
    let at = local.playhead().round() as Ticks;
    tap(&mut local, 79);
    local.capture_midi().unwrap();
    let both = notes(&local);
    assert_eq!(both.len(), 2);
    assert_eq!((both[1].0, both[1].1), (79, at));
}

// ---- with Autopunch ----------------------------------------------------------------

const PUNCH: (Ticks, Ticks) = (2 * Q, 3 * Q);

struct Microphone {
    input: OfflineInput,
    /// How many frames it has heard. Its voice rises slowly.
    sung: u32,
}

/// Like [`pass`], with a voice at the microphone.
fn sing(rig: &mut Rig, microphone: &mut Microphone, time: Duration) -> Vec<f32> {
    let mut heard = Vec::new();
    for _ in 0..time.as_millis() / TICK.as_millis() {
        rig.tick();
        let at = rig.host_time();
        let new = rig.advance(TICK);
        let frames = microphone.sung..microphone.sung + new.len() as u32 / 2;
        microphone.sung = frames.end;
        let voice: Vec<_> = frames.map(|i| i as f32 / 480_000.).collect();
        microphone.input.feed(&voice, at);
        heard.extend(new);
    }
    rig.tick();
    heard
}

/// [`audio`] with a microphone at the track that has the takes.
fn at_the_microphone() -> (Rig, Microphone, TrackId, ClipId, TakeId) {
    let (mut rig, clip, id) = audio();
    // The wait for the files took real time. Now each frame gets the same time in each run.
    let second = 1_000_000_000;
    let rest = second - nanos(&rig) % second;
    rig.advance(Duration::from_nanos(rest));
    let track = track_of(&rig, clip);
    let input = rig.use_offline_input(1);
    rig.arm_track(track, true);
    rig.set_preferences(Preferences {
        count_in_bars: 0,
        metronome_while_recording: false,
        ..Preferences::default()
    })
    .unwrap();
    rig.set_punch(Some(PUNCH), true).unwrap();
    rig.tick();
    (rig, Microphone { input, sung: 0 }, track, clip, id)
}

#[test]
fn autopunch_changes_nothing_about_listening_to_a_take() {
    let listen = |punch: bool, playing: bool| {
        let (mut rig, mut microphone, track, clip, id) = at_the_microphone();
        rig.set_punch(Some(PUNCH), punch).unwrap();
        if playing {
            rig.play_from(Q);
        }
        rig.tick();
        let mut heard = Vec::new();
        unchanged(&mut rig, |rig| {
            rig.audition_take(clip, id, None, true).unwrap();
            // From before the range until behind it.
            for _ in 0..14 {
                let state = rig.track_state(track).input_monitoring;
                assert_eq!(state, InputMonitoring::Playback);
                heard.extend(sing(rig, &mut microphone, MOMENT));
                assert!(!rig.transport().recording);
                // An agent may set the range meanwhile. The take goes on.
                rig.local_transport(Audition::Punch(PUNCH, punch)).unwrap();
                assert!(rig.auditioned_take().unwrap().is_held);
                assert!(rig.recording().is_empty() && !rig.has_pending_recording());
            }
            assert!(rig.playhead() > (PUNCH.1 + Q / 2) as f64);
            levels(&heard, 0.125);
            rig.end_audition();
            heard.extend(sing(rig, &mut microphone, 3 * MOMENT));
        });
        assert_eq!(rig.transport().punch, Some(PUNCH));
        assert_eq!(rig.transport().punch_is_on, punch);
        assert!(rig.notices().is_empty());
        heard
    };
    for playing in [false, true] {
        assert!(listen(true, playing) == listen(false, playing), "{playing}");
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Listening {
    Nothing,
    Take,
    /// One of Project Audio, from rest.
    File,
}

#[derive(Clone, Copy, Debug)]
struct Performance {
    playing: bool,
    /// What somebody listens to when R is pressed.
    listening: Listening,
    /// Whether somebody asks for a take all the time during the recording.
    asking: bool,
    until: Ticks,
}

struct Outcome {
    /// From R until Stop.
    heard: Vec<f32>,
    /// After each tick.
    previews: Vec<Vec<(Ticks, Ticks, usize)>>,
    notices: Vec<String>,
    /// Where each region is, its takes, and the one that is chosen.
    regions: Vec<(Ticks, Ticks, Vec<String>, Option<String>)>,
    /// After Capture as Recording, if there was something for it.
    captured: Option<moss_project_model::Performance>,
    /// Played from the beginning afterwards.
    result: Vec<f32>,
}

/// All that plays on this track is in memory.
fn load(rig: &mut Rig, track: TrackId) {
    rig.until("everything can be heard", |s| {
        let spans = s.project().audio_spans(track);
        (spans.iter()).all(|span| s.file_state(span.file) == FileState::Ready)
    });
    rig.advance(MOMENT);
}

fn ask_for_a_take(rig: &mut Rig, clip: ClipId, id: TakeId) {
    let before = (rig.transport().clone(), rig.playhead());
    let error = rig.audition_take(clip, id, None, true).unwrap_err();
    assert_eq!(error.to_string(), "Stop recording to listen to a take.");
    for command in [Audition::Take(clip, id, None), Audition::StopAudition] {
        let error = rig.local_transport(command).unwrap_err().to_string();
        assert!(error.starts_with("Wait for recording"), "{error}");
    }
    let file = rig.project().audio_spans(track_of(rig, clip))[0].file;
    let error = rig.play_file(file, 0).unwrap_err().to_string();
    assert_eq!(error, "Stop recording before you listen to a file.");
    assert!(rig.auditioned_take().is_none() && rig.listening().is_none());
    assert_eq!((rig.transport().clone(), rig.playhead()), before);
}

fn perform(
    rig: &mut Rig,
    mut microphone: Option<&mut Microphone>,
    (clip, id): (ClipId, TakeId),
    how: Performance,
) -> Outcome {
    let track = track_of(rig, clip);
    let mut step = |rig: &mut Rig, time| match &mut microphone {
        Some(microphone) => {
            if !rig.transport().recording {
                microphone.sung = 0;
            }
            sing(rig, microphone, time)
        }
        None => pass(rig, time),
    };
    if how.playing {
        rig.play_from(0);
    }
    step(rig, TICK);
    if how.listening == Listening::Take && !how.playing {
        rig.audition_take(clip, id, None, true).unwrap();
        // The take is heard inside the range when R comes.
        while rig.playhead() < (PUNCH.0 + Q / 2) as f64 {
            step(rig, TICK);
        }
    } else {
        if how.listening == Listening::File {
            let file = rig.project().audio_spans(track)[0].file;
            rig.play_file(file, 0).unwrap();
        }
        (0..90).for_each(|_| drop(step(rig, TICK)));
        match how.listening {
            Listening::Nothing => {}
            Listening::Take => rig.audition_take(clip, id, None, true).unwrap(),
            Listening::File => assert!(rig.listening().unwrap().frame > Some(0)),
        }
    }
    rig.record().unwrap();
    assert!(rig.auditioned_take().is_none() && rig.listening().is_none());
    assert!(rig.transport().recording);
    let (mut heard, mut previews) = (Vec::new(), Vec::new());
    let mut is_down = false;
    loop {
        if how.asking {
            ask_for_a_take(rig, clip, id);
        }
        rig.tick();
        let shown = rig.recording().iter();
        previews.push(shown.map(|p| (p.start, p.end, p.notes.len())).collect());
        let here = rig.playhead() as Ticks;
        if here >= how.until {
            break;
        }
        // At once, before the range, in it and behind it. No tick falls on these edges.
        let strokes = [1, Q / 2 + 1, PUNCH.0 + Q / 5 + 1, PUNCH.1 + Q / 2 + 1];
        let wants = strokes.iter().any(|&at| (at..at + Q / 4).contains(&here));
        if wants != is_down {
            key(rig, 72, wants);
            is_down = wants;
        }
        heard.extend(step(rig, TICK));
    }
    rig.stop();
    step(rig, 3 * TICK);
    rig.until("the recording is over", |s| !s.has_pending_recording());
    let project = rig.project();
    let regions = project.clips_on(track).map(|clip| {
        let folder = project.takes_of(clip);
        let takes = folder.iter().flat_map(|f| &f.takes).map(|t| t.name.clone());
        let chosen = clip
            .chosen
            .map(|c| folder.unwrap().name_of(c.choice).to_owned());
        (clip.start, clip.end(), takes.collect(), chosen)
    });
    let regions = regions.collect();
    let captured = (rig.capture_midi().ok()).map(|_| rig.project().performance(track));
    load(rig, track);
    rig.play_from(0);
    Outcome {
        heard,
        previews,
        notices: rig.notices(),
        regions,
        captured,
        result: pass(rig, 25 * MOMENT),
    }
}

fn assert_same(ours: &Outcome, alone: &Outcome, why: &str) {
    assert_eq!(ours.previews, alone.previews, "{why}");
    assert_eq!(ours.notices, alone.notices, "{why}");
    assert_eq!(ours.regions, alone.regions, "{why}");
    assert_eq!(ours.captured, alone.captured, "{why}");
    // What was heard before R rings on a little.
    let tail = 2 * 9_600;
    assert!(ours.heard.get(tail..) == alone.heard.get(tail..), "{why}");
    assert!(ours.result == alone.result, "{why}");
}

const NOT_REACHED: &str = "Nothing was recorded, because playback did not reach the punch range.";

#[test]
fn a_punch_that_begins_while_a_take_or_a_file_is_heard_is_as_without_it() {
    let performed = |how| {
        let (mut rig, mut microphone, _, clip, id) = at_the_microphone();
        perform(&mut rig, Some(&mut microphone), (clip, id), how)
    };
    for playing in [false, true] {
        // Not at all, and until after the range.
        for until in [PUNCH.0 - Q / 20, 4 * Q + 1] {
            let how = |listening| Performance {
                playing,
                listening,
                asking: false,
                until,
            };
            let alone = performed(how(Listening::Nothing));
            assert_eq!(
                alone.regions[0].2.len(),
                if until > PUNCH.1 { 3 } else { 2 }
            );
            let nothing: &[_] = if until > PUNCH.1 { &[] } else { &[NOT_REACHED] };
            assert_eq!(alone.notices, nothing);
            for listening in [Listening::Take, Listening::File] {
                if playing && listening == Listening::File {
                    // It would stop the song.
                    continue;
                }
                let how = how(listening);
                assert_same(&performed(how), &alone, &format!("{how:?}"));
            }
        }
    }
}

#[test]
fn a_punch_of_notes_that_begins_while_a_take_is_heard_is_as_without_it() {
    let performed = |mode, count_in, how| {
        let (mut rig, clip, id) = notes();
        let track = track_of(&rig, clip);
        rig.select_track(Some(track));
        rig.set_preferences(Preferences {
            count_in_bars: count_in,
            metronome_while_recording: false,
            overlapping_midi: mode,
            ..Preferences::default()
        })
        .unwrap();
        rig.set_punch(Some(PUNCH), true).unwrap();
        perform(&mut rig, None, (clip, id), how)
    };
    let ways = OverlappingMidi::ALL.into_iter().flat_map(|mode| {
        let ways = [(false, 0), (false, 1), (true, 0)];
        ways.map(|(playing, count_in)| (mode, playing, count_in))
    });
    for (mode, playing, count_in) in ways {
        for until in [1 - Q, PUNCH.0 - Q / 20, 4 * Q + 1] {
            let how = |listening| Performance {
                playing,
                listening,
                asking: false,
                until,
            };
            let alone = performed(mode, count_in, how(Listening::Nothing));
            let plays_outside = until > PUNCH.1 || until > 1 && !playing;
            assert_eq!(alone.captured.is_some(), plays_outside);
            let nothing: &[_] = if until > PUNCH.1 { &[] } else { &[NOT_REACHED] };
            assert_eq!(alone.notices, nothing);
            let ours = performed(mode, count_in, how(Listening::Take));
            assert_same(
                &ours,
                &alone,
                &format!("{mode:?} {count_in} {:?}", how(Listening::Take)),
            );
        }
    }
}

#[test]
fn asking_for_a_take_during_a_punch_is_refused_as_during_any_recording() {
    for punch in [false, true] {
        let performed = |asking| {
            let (mut rig, mut microphone, _, clip, id) = at_the_microphone();
            rig.set_punch(Some(PUNCH), punch).unwrap();
            let how = Performance {
                playing: false,
                listening: Listening::Nothing,
                asking,
                until: 4 * Q + 1,
            };
            perform(&mut rig, Some(&mut microphone), (clip, id), how)
        };
        assert_same(&performed(true), &performed(false), &format!("{punch}"));
    }
}

/// With keys struck before the range, in it and behind it. The last one is still down.
fn after_a_punch(mode: OverlappingMidi, playing: bool) -> (Rig, TrackId, ClipId, TakeId) {
    let (mut rig, clip, id) = notes_until(3 * BAR);
    let track = track_of(&rig, clip);
    let backing = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Backing", None))
        .unwrap();
    let file = recording(&rig, "other.wav", [0., 0.25]);
    put(&mut rig, backing, file, Q, Q + BAR);
    rig.until("the file is in memory", |s| {
        s.file_state(file) == FileState::Ready
    });
    rig.select_track(Some(track));
    rig.set_preferences(Preferences {
        count_in_bars: 0,
        overlapping_midi: mode,
        ..Preferences::default()
    })
    .unwrap();
    rig.set_punch(Some(PUNCH), true).unwrap();
    rig.record().unwrap();
    for note in [72, 73, 74] {
        pass(&mut rig, 3 * MOMENT);
        tap(&mut rig, note);
        pass(&mut rig, 2 * MOMENT);
    }
    key(&mut rig, 75, true);
    pass(&mut rig, MOMENT);
    match playing {
        true => rig.record().unwrap(),
        false => rig.stop(),
    }
    assert!(!rig.transport().recording);
    pass(&mut rig, MOMENT);
    let recorded = rig.project().performance(track);
    assert!(recorded.notes.iter().any(|n| n.key == 73));
    (rig, track, clip, id)
}

#[test]
fn a_capture_after_a_punch_is_the_same_with_or_without_an_audition() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Listen {
        Never,
        Before,
        During,
    }
    let captured = |mode, playing: bool, listen: Listen| {
        let (mut rig, track, clip, id) = after_a_punch(mode, playing);
        if listen != Listen::Never {
            rig.audition_take(clip, id, None, true).unwrap();
        }
        // From rest, only the take can be playing now. It goes through the range.
        if listen != Listen::Never || playing {
            key(&mut rig, 75, false);
            for note in [76, 77, 78] {
                tap(&mut rig, note);
                pass(&mut rig, 5 * MOMENT);
            }
            assert!(rig.playhead() > PUNCH.1 as f64);
        }
        if listen == Listen::Before {
            rig.end_audition();
            pass(&mut rig, MOMENT);
        }
        rig.capture_midi().unwrap();
        if listen == Listen::During {
            assert!(rig.auditioned_take().unwrap().is_playing);
            nothing_to_capture(&mut rig);
            rig.end_audition();
        }
        nothing_to_capture(&mut rig);
        rig.project().performance(track)
    };
    let ways = OverlappingMidi::ALL.map(|mode| [(mode, false), (mode, true)]);
    for (mode, playing) in ways.into_iter().flatten() {
        let alone = captured(mode, playing, Listen::Never);
        let mut keys: Vec<_> = alone.notes.iter().map(|n| n.key).collect();
        keys.retain(|key| *key > 70);
        let last = if playing { 78 } else { 75 };
        assert!(keys.into_iter().eq(72..=last), "{mode:?}");
        for listen in [Listen::Before, Listen::During] {
            let ours = captured(mode, playing, listen);
            assert_eq!(ours, alone, "{mode:?}, {playing}, {listen:?}");
        }
    }
}

#[test]
fn a_file_after_a_punch_leaves_the_same_capture_as_stop() {
    let captured = |mode, playing: bool, with_file: bool| {
        let (mut rig, track, ..) = after_a_punch(mode, playing);
        let spans = |t: &&moss_project_model::Track| rig.project().audio_spans(t.id);
        let file = rig
            .project()
            .tracks_in_order()
            .iter()
            .flat_map(spans)
            .next();
        let file = file.unwrap().file;
        if playing {
            tap(&mut rig, 76);
        }
        if with_file {
            rig.play_file(file, 0).unwrap();
            rig.until("the file is heard", |s| {
                s.listening().is_some_and(|it| it.frame > Some(0))
            });
        } else {
            rig.stop();
        }
        key(&mut rig, 75, false);
        tap(&mut rig, 77);
        rig.capture_midi().unwrap();
        assert_eq!(rig.listening().is_some(), with_file);
        nothing_to_capture(&mut rig);
        rig.project().performance(track)
    };
    for mode in OverlappingMidi::ALL {
        for playing in [false, true] {
            let alone = captured(mode, playing, false);
            let keys = alone.notes.iter().map(|n| n.key).filter(|key| *key > 70);
            let last = if playing { 76 } else { 75 };
            assert!(keys.eq(72..=last), "{mode:?}, {playing}");
            assert_eq!(captured(mode, playing, true), alone, "{mode:?}, {playing}");
        }
    }
}

#[test]
fn a_region_gain_waits_until_the_punch_is_over() {
    let twice = 20. * 2_f64.log10();
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Gain {
        /// In the hand from before R until after it.
        Held,
        /// An edit before, in or behind the range.
        Set(Ticks),
        After,
    }
    let performed = |gain: Gain| {
        let (mut rig, mut microphone, track, clip, _) = at_the_microphone();
        let hold = |rig: &mut Rig| rig.hold_region_gains([(clip, twice)].into());
        let set = |rig: &mut Rig| rig.edit(|e| e.set_clip_gain(&[clip], twice)).unwrap();
        rig.play_from(Q);
        sing(&mut rig, &mut microphone, MOMENT);
        if gain == Gain::Held {
            hold(&mut rig);
            levels(&sing(&mut rig, &mut microphone, MOMENT), 0.75);
        } else {
            levels(&sing(&mut rig, &mut microphone, MOMENT), 0.375);
        }
        rig.record().unwrap();
        if gain == Gain::Held {
            // The hand moves on.
            hold(&mut rig);
        }
        let mut heard = Vec::new();
        let mut is_set = false;
        while rig.playhead() < (4 * Q) as f64 {
            if let Gain::Set(at) = gain
                && !is_set
                && rig.playhead() >= at as f64
            {
                set(&mut rig);
                is_set = true;
            }
            heard.extend(sing(&mut rig, &mut microphone, TICK));
        }
        levels(&heard, 0.375);
        rig.record().unwrap();
        assert!(rig.transport().playing && !rig.transport().recording);
        let now = if gain == Gain::After { 0.375 } else { 0.75 };
        levels(&sing(&mut rig, &mut microphone, MOMENT), now);
        rig.stop();
        sing(&mut rig, &mut microphone, 3 * TICK);
        rig.until("the recording is over", |s| !s.has_pending_recording());
        if gain == Gain::Held {
            assert_eq!(rig.project().clip(clip).unwrap().gain_db, 0.);
            rig.hold_region_gains(Default::default());
        }
        if matches!(gain, Gain::Held | Gain::After) {
            set(&mut rig);
        }
        let clips: Vec<_> = rig.project().clips_on(track).cloned().collect();
        assert_eq!(
            (clips.len(), clips[0].id, clips[0].gain_db),
            (1, clip, twice)
        );
        load(&mut rig, track);
        rig.play_from(0);
        (heard, pass(&mut rig, 25 * MOMENT))
    };
    let after = performed(Gain::After);
    let sets = [3 * Q / 2, 5 * Q / 2, 7 * Q / 2].map(Gain::Set);
    for gain in sets.into_iter().chain([Gain::Held]) {
        let ours = performed(gain);
        // What the hand has done to the sound before R fades out.
        assert!(ours.0[9_600..] == after.0[9_600..], "{gain:?}");
        assert!(ours.1 == after.1, "{gain:?}");
    }
}

// ---- while regions are joined ---------------------------------------------------

/// Merges the comp of [`audio`], which plays 0.375 and in its last beat the first take.
fn merge(rig: &mut Rig, clip: ClipId) -> JobId {
    let Joined::Later(job) = rig.flatten_and_merge(&[clip], None).unwrap() else {
        panic!("a comp needs a recording")
    };
    job
}

/// The clocks stand still, so that the join arrives at one place of the song.
fn joined(rig: &mut Rig, job: JobId) -> FileHash {
    let mut done = None;
    support::wait_for_message([rig], "the join", |[s]| {
        done = s.take_finished_job(job);
        done.is_some()
    });
    done.unwrap().unwrap().recordings[0]
}

fn same_sound(a: &[f32], b: &[f32]) {
    assert_eq!(a.len(), b.len());
    let most = support::difference(a, b);
    assert!(most < 1e-6, "{most}");
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Listener {
    Nobody,
    Speaker,
    Agent,
}

#[test]
fn a_comp_is_merged_as_it_plays_while_somebody_listens_to_a_take_of_it() {
    let rest = 2 * BAR;
    let merged = |who: Listener, playing: bool, is_first: bool| {
        let (mut rig, clip, id) = audio();
        comp(&mut rig, clip, id);
        let before = bounce(&mut rig, "before.wav");
        rig.seek(rest);
        if playing {
            rig.play_from(2 * Q);
            levels(&rig.play_for(MOMENT), 0.375);
        }
        let listen = |rig: &mut Rig| {
            if who != Listener::Nobody {
                rig.audition_take(clip, id, None, who == Listener::Speaker)
                    .unwrap();
                // A job that is waiting begins in this tick, and only a later one can end it.
                rig.tick();
                levels(&rig.let_pass(MOMENT), 0.125);
            }
        };
        if is_first {
            listen(&mut rig);
        }
        let job = merge(&mut rig, clip);
        if !is_first {
            listen(&mut rig);
        }
        let file = joined(&mut rig, job);
        // Its region is gone, and what is there now is heard only if the song plays.
        assert!(rig.auditioned_take().is_none());
        assert_eq!(rig.transport().playing, playing);
        if playing {
            levels(&rig.play_for(MOMENT), 0.375);
        } else {
            assert_eq!(rig.playhead(), rest as f64);
            rig.play_for(MOMENT);
            assert_eq!(peak(&rig.play_for(MOMENT)), 0.);
            assert_eq!(rig.playhead(), rest as f64);
        }
        rig.stop();
        let said = rig.notices();
        assert!(said.iter().all(|it| it.starts_with("Bounced")), "{said:?}");
        same_sound(&bounce(&mut rig, "after.wav"), &before);

        rig.undo(UndoScope::Edits).unwrap();
        rig.tick();
        assert!(rig.auditioned_take().is_none());
        assert_eq!(
            rig.project().clip(clip).map(|c| c.chosen.is_some()),
            Some(true)
        );
        rig.play_from(2 * Q);
        levels(&rig.play_for(MOMENT), 0.375);
        file
    };
    for playing in [false, true] {
        let alone = merged(Listener::Nobody, playing, true);
        for who in [Listener::Speaker, Listener::Agent] {
            for is_first in [false, true] {
                let file = merged(who, playing, is_first);
                assert!(file == alone, "{who:?}, {playing}, {is_first}");
            }
        }
    }
}

/// The regions follow the folder directly, so that the take reaches their edge.
#[test]
fn a_take_plays_on_while_the_regions_behind_it_are_joined() {
    let rest = 3 * BAR;
    let result = |who: Listener, playing: bool| {
        let (mut rig, clip, id) = audio();
        let track = track_of(&rig, clip);
        let [third, fourth] = [("third.wav", 0.5), ("fourth.wav", 0.0625)]
            .map(|(name, x)| recording(&rig, name, [x, 0.]));
        let end = Q + BAR;
        let pair = [
            put(&mut rig, track, third, end, end + BAR),
            put(&mut rig, track, fourth, end + BAR, end + 2 * BAR),
        ];
        rig.until("all files are in memory", |s| {
            [third, fourth]
                .iter()
                .all(|&f| s.file_state(f) == FileState::Ready)
        });
        let before = bounce(&mut rig, "before.wav");
        rig.seek(rest);
        if playing {
            rig.play_from(2 * Q);
        }
        if who != Listener::Nobody {
            rig.audition_take(clip, id, None, who == Listener::Speaker)
                .unwrap();
            levels(&rig.play_for(MOMENT), 0.125);
        }
        let listening = rig.auditioned_take();
        let Joined::Later(job) = rig.join_regions(&pair, None).unwrap() else {
            panic!("two files need a new one")
        };
        let here = rig.playhead();
        let file = joined(&mut rig, job);
        assert_eq!(rig.project().clips_on(track).count(), 2);
        assert_eq!(rig.playhead(), here);
        assert_eq!(rig.auditioned_take(), listening);
        assert_eq!(rig.transport().playing, playing);
        if who != Listener::Nobody {
            levels(&rig.play_for(MOMENT), 0.125);
            rig.end_audition();
            if playing {
                levels(&rig.play_for(MOMENT), 0.375);
            } else {
                assert_eq!(rig.playhead(), rest as f64);
            }
        }
        rig.stop();
        same_sound(&bounce(&mut rig, "after.wav"), &before);
        file
    };
    for playing in [false, true] {
        let alone = result(Listener::Nobody, playing);
        for who in [Listener::Speaker, Listener::Agent] {
            assert!(result(who, playing) == alone, "{who:?}, {playing}");
        }
    }
}

/// The Gain tool holds a gain that the song does not have before the mouse lets go.
#[test]
fn a_gain_in_the_hand_is_not_in_the_joined_file() {
    let merged = |held_first: Option<bool>| {
        let (mut rig, clip, id) = audio();
        comp(&mut rig, clip, id);
        let before = bounce(&mut rig, "before.wav");
        let hold = |rig: &mut Rig| {
            rig.hold_region_gains([(clip, 6.)].into());
            rig.tick();
        };
        if held_first == Some(true) {
            hold(&mut rig);
        }
        let job = merge(&mut rig, clip);
        if held_first == Some(false) {
            hold(&mut rig);
        }
        let file = joined(&mut rig, job);
        // Neither the new region nor the old one has it afterwards.
        rig.play_from(2 * Q);
        levels(&rig.play_for(MOMENT), 0.375);
        rig.stop();
        rig.hold_region_gains(Default::default());
        same_sound(&bounce(&mut rig, "after.wav"), &before);
        rig.undo(UndoScope::Edits).unwrap();
        same_sound(&bounce(&mut rig, "undone.wav"), &before);
        file
    };
    let alone = merged(None);
    for first in [true, false] {
        assert!(merged(Some(first)) == alone, "{first}");
    }

    // As at the end of the drag.
    let (mut rig, clip, id) = audio();
    comp(&mut rig, clip, id);
    rig.hold_region_gains([(clip, 6.)].into());
    let job = merge(&mut rig, clip);
    rig.edit(|e| e.set_clip_gain(&[clip], 6.)).unwrap();
    rig.hold_region_gains(Default::default());
    let mut why = None;
    support::wait_for_message([&mut rig], "the refusal", |[s]| {
        why = s.take_finished_job(job);
        why.is_some()
    });
    assert_eq!(
        why.unwrap().unwrap_err(),
        "The regions were not joined. The regions changed. Join them again."
    );
    let region = rig.project().clip(clip).unwrap();
    assert!(region.chosen.is_some() && region.gain_db == 6.);
}

#[test]
fn a_performance_is_captured_unchanged_while_a_comp_is_merged() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Arrives {
        Never,
        BeforeTheNotes,
        BetweenThem,
        BeforeCapture,
        AfterCapture,
    }
    let captured = |arrives: Arrives, listens: bool| {
        let (mut rig, clip, id) = audio();
        comp(&mut rig, clip, id);
        let keys = rig.add_instrument("Keys").0;
        rig.tick();
        rig.select_track(Some(keys));
        let arrive = |rig: &mut Rig, now: Arrives| {
            if arrives == now {
                let job = merge(rig, clip);
                joined(rig, job);
                assert!(rig.auditioned_take().is_none());
            }
        };
        rig.play_from(2 * Q);
        if listens {
            rig.audition_take(clip, id, None, true).unwrap();
        }
        pass(&mut rig, MOMENT);
        arrive(&mut rig, Arrives::BeforeTheNotes);
        rig.play_live(LiveEvent::Sustain(true));
        tap(&mut rig, 72);
        key(&mut rig, 74, true);
        pass(&mut rig, MOMENT);
        arrive(&mut rig, Arrives::BetweenThem);
        pass(&mut rig, MOMENT);
        key(&mut rig, 74, false);
        tap(&mut rig, 76);
        rig.play_live(LiveEvent::Sustain(false));
        arrive(&mut rig, Arrives::BeforeCapture);
        let job = (arrives == Arrives::AfterCapture).then(|| merge(&mut rig, clip));
        rig.capture_midi().unwrap();
        if let Some(job) = job {
            joined(&mut rig, job);
            assert!(rig.auditioned_take().is_none());
        }
        let played = rig.project().performance(keys);
        // Each of them is a step of its own, in the order in which they came.
        let mut steps = vec!["Record"];
        match arrives {
            Arrives::Never => {}
            Arrives::AfterCapture => steps.insert(0, "Flatten and Merge"),
            _ => steps.push("Flatten and Merge"),
        }
        rig.end_audition();
        rig.stop();
        for step in steps {
            assert_eq!(rig.undo(UndoScope::Edits).unwrap(), step);
        }
        assert_eq!(rig.project().clips_on(keys).count(), 0);
        assert!(rig.project().clip(clip).unwrap().chosen.is_some());
        played
    };
    let alone = captured(Arrives::Never, false);
    let keys: Vec<_> = alone.notes.iter().map(|n| n.key).collect();
    assert_eq!(keys, [72, 74, 76]);
    for listens in [false, true] {
        for arrives in [
            Arrives::BeforeTheNotes,
            Arrives::BetweenThem,
            Arrives::BeforeCapture,
            Arrives::AfterCapture,
        ] {
            assert_eq!(captured(arrives, listens), alone, "{arrives:?}, {listens}");
        }
    }
}

/// The frozen file would have the chosen take in it.
#[test]
fn a_track_cannot_be_frozen_while_a_take_of_it_is_heard() {
    let (mut rig, clip, id) = audio();
    let track = rig.project().clip(clip).unwrap().track;
    rig.audition_take(clip, id, None, true).unwrap();
    let why = rig.freeze_track(track).unwrap_err().to_string();
    assert!(why.contains("Stop listening to the take"), "{why}");
    rig.end_audition();
    let job = rig.freeze_track(track).unwrap();
    assert!(rig.cancel(job));
}
