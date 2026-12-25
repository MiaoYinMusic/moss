mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use moss_media_files::{Sound, Store, write_wav};
use moss_project_model::{
    Automated, Bpm, Choice, ClipId, ClipTarget, Field, FileHash, FlexMode, FlexPoint, Loop,
    NewMidiTake, NewNote, NewTake, NewTakes, PitchNote, SlotId, Stroke, TICKS_PER_QUARTER as Q,
    TakeId, Ticks, TrackId, TrackKind, UndoScope,
};
use moss_project_session::{
    Audition, AutomationMode, BounceRange, FileState, Format, InputMonitoring, LiveEvent,
    ParameterEdit, Preferences, SAMPLE_RATE, Session, SharingStatus, SlotStatus, SystemPlugins,
    Template,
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
    notes_in(Rig::new("Local"))
}

fn notes_in(mut rig: Rig) -> (Rig, ClipId, TakeId) {
    let (track, slot) = rig.add_instrument("Keys");
    let pass = |key| NewMidiTake {
        start: 0,
        end: BAR,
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
    knob_in(Rig::new("Local"))
}

fn knob_in(rig: Rig) -> (Rig, ClipId, TakeId) {
    let (mut rig, clip, id) = notes_in(rig);
    let track = rig.project().clip(clip).unwrap().track;
    let slot = rig.project().instrument(track).unwrap().id;
    let knob = Automated::Parameter(slot, 7);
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
    rig.set_groups_active(false);
    rig.audition_take(clip, id, None, true).unwrap();
    let heard = rig.play_for(MOMENT);
    assert_eq!(&heard[heard.len() - 2..], &[0.125, 0.5]);
    rig.end_audition();
    let heard = rig.play_for(MOMENT);
    assert_eq!(&heard[heard.len() - 2..], &[0.375, 0.5]);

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
    assert!(error.to_string().contains("not on this Mac"), "{error}");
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

#[test]
fn notes_are_picked_up_in_the_middle_in_both_directions() {
    fn crossings(sound: &[f32]) -> usize {
        let tail = &sound[sound.len() - 4_800..];
        tail.windows(3)
            .step_by(2)
            .filter(|p| p[0] < 0. && p[2] >= 0.)
            .count()
    }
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
fn only_the_take_moves_the_knob_then_the_organ_returns_to_its_old_sound() {
    for playing in [false, true] {
        let (mut rig, clip, id) = with_knob();
        let plugin = rig.plugin();
        if playing {
            rig.play_from(0);
        }
        plugin.delay_read.set(true);
        rig.audition_take(clip, id, None, true).unwrap();
        rig.play_for(MOMENT);
        assert!(!rig.auditioned_take().unwrap().is_playing);
        assert_eq!(plugin.knob(), 51);
        plugin.delay_read.set(false);
        rig.play_for(MOMENT);
        assert_eq!(plugin.knob(), 255);
        rig.end_audition();
        rig.tick();
        assert_eq!(plugin.knob(), 255);
        rig.play_for(MOMENT);
        assert_eq!(plugin.knob(), 51);
        assert_eq!(plugin.sets.borrow().as_slice(), &[(7, 0.2)]);
        assert_eq!(rig.transport().playing, playing);
    }
}

#[test]
fn two_quick_auditions_restore_the_first_value_once_on_stop() {
    let (mut rig, clip, id) = with_knob();
    let plugin = rig.plugin();
    let reads = plugin.reads.get();
    rig.play_from(0);
    for _ in 0..2 {
        rig.audition_take(clip, id, None, true).unwrap();
        rig.play_for(MOMENT);
        assert_eq!(plugin.knob(), 255);
        assert!(plugin.sets.borrow().is_empty());
    }
    rig.stop();
    rig.play_for(MOMENT);
    assert_eq!(plugin.reads.get(), reads + 1);
    assert_eq!(plugin.knob(), 51);
    assert_eq!(plugin.sets.borrow().len(), 1);
}

#[test]
fn the_knob_returns_while_the_next_take_is_already_heard() {
    let (mut rig, clip, id) = with_knob();
    let other = take(&rig, clip, 1);
    let plugin = rig.plugin();
    rig.play_from(0);
    for _ in 0..2 {
        rig.audition_take(clip, id, None, true).unwrap();
        rig.play_for(MOMENT);
        assert_eq!(plugin.knob(), 255);
        rig.audition_take(clip, other, None, true).unwrap();
        rig.play_for(MOMENT);
        assert!(rig.auditioned_take().unwrap().is_playing);
        assert_eq!(plugin.knob(), 51);
    }
    rig.end_audition();
    rig.play_for(MOMENT);
    assert_eq!(plugin.knob(), 51);
}

#[test]
fn the_knob_of_a_take_is_never_saved_nor_bounced() {
    let (mut rig, clip, id) = with_knob();
    let track = rig.project().clip(clip).unwrap().track;
    let slot = rig.project().instrument(track).unwrap().id;
    let state = |rig: &Rig| rig.project().slot(slot).unwrap().state;
    let plugin = rig.plugin();
    // A bounce saves what was changed before it.
    plugin.turn_other(9);
    let expected = bounce(&mut rig, "before.wav");
    let saved = state(&rig);
    plugin.turn_other(0);
    bounce(&mut rig, "other.wav");
    assert_ne!(state(&rig), saved);

    plugin.turn_other(9);
    rig.audition_take(clip, id, None, true).unwrap();
    rig.play_for(MOMENT);
    assert_eq!(plugin.knob(), 255);
    let history = rig.history().len();
    let path = rig.folder().join("during.wav");
    rig.bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    rig.play_for(MOMENT);
    rig.end_audition();
    rig.play_for(MOMENT);
    rig.until("the bounce is done", |s| s.jobs().is_empty());
    assert_eq!(state(&rig), saved);
    assert_eq!(rig.history().len(), history + 1);
    let heard = Sound::load(&path, SAMPLE_RATE, |_| true).unwrap();
    assert!(heard.samples[..] == expected[..]);
}

#[test]
fn the_organ_keeps_a_hand_move_instead_of_returning_after_the_take() {
    let (mut rig, clip, id) = with_knob();
    let plugin = rig.plugin();
    rig.audition_take(clip, id, None, true).unwrap();
    rig.play_for(MOMENT);
    assert_eq!(plugin.knob(), 255);
    let now = nanos(&rig);
    plugin.gesture(now, ParameterEdit::Moved(7, 0.6));
    plugin.gesture(now, ParameterEdit::Released(7));
    rig.end_audition();
    rig.play_for(MOMENT);
    assert_eq!(plugin.knob(), 153);
}

#[test]
fn a_hand_move_is_kept_when_the_take_moves_the_knob_again_later() {
    let (mut rig, clip, id) = with_knob();
    let knob = Automated::Parameter(slot_of(&rig, clip), 7);
    let other = take(&rig, clip, 1);
    rig.edit(|e| {
        e.choose_take(clip, Choice::Take(id))?;
        e.add_points(knob, &[(Q / 4, 1.), (Q / 2, 0.2)])?;
        e.choose_take(clip, Choice::Take(other))
    })
    .unwrap();
    let plugin = rig.plugin();
    // The second time, the organ still has to return from the first.
    for _ in 0..2 {
        rig.audition_take(clip, id, None, true).unwrap();
        rig.play_for(MOMENT);
        assert_eq!(plugin.knob(), 255);
        let now = nanos(&rig);
        plugin.gesture(now, ParameterEdit::Moved(7, 0.6));
        plugin.gesture(now, ParameterEdit::Released(7));
        rig.play_for(3 * MOMENT);
        assert!(rig.auditioned_take().unwrap().is_playing);
        assert_ne!(plugin.knob(), 153);
    }
    rig.end_audition();
    rig.play_for(MOMENT);
    assert_eq!(plugin.knob(), 153);
}

#[test]
fn a_finger_that_only_rests_on_the_knob_does_not_keep_the_value_of_the_take() {
    let (mut rig, clip, id) = with_knob();
    let plugin = rig.plugin();
    rig.audition_take(clip, id, None, true).unwrap();
    rig.play_for(MOMENT);
    plugin.gesture(nanos(&rig), ParameterEdit::Touched(7));
    rig.play_for(TICK);
    rig.end_audition();
    rig.play_for(MOMENT);
    plugin.gesture(nanos(&rig), ParameterEdit::Released(7));
    rig.play_for(MOMENT);
    assert_eq!(plugin.knob(), 51);
}

#[test]
fn an_agent_and_a_new_build_wait_until_the_knob_is_back() {
    let (mut rig, clip, id) = with_knob();
    let slot = slot_of(&rig, clip);
    let state = |rig: &Rig| rig.project().slot(slot).unwrap().state;
    bounce(&mut rig, "first.wav");
    let saved = state(&rig);
    let device = rig.project().slot(slot).unwrap().device.clone();
    let device = SystemPlugins::id(&device).unwrap();
    let plugin = rig.plugin();
    let requests = plugin.reads.get();

    // Also while the organ still has to say where its knob is.
    plugin.delay_read.set(true);
    rig.audition_take(clip, id, None, true).unwrap();
    rig.play_for(MOMENT);
    assert_eq!(plugin.reads.get(), requests + 1);
    assert!(!rig.auditioned_take().unwrap().is_playing);
    for knob in [51, 255] {
        assert_eq!(plugin.knob(), knob);
        assert!(!rig.prepare_parameter_edit(slot).unwrap());
        assert!(rig.prepare_plugin_build(&[device], false).is_err());
        plugin.delay_read.set(false);
        rig.play_for(MOMENT);
    }
    rig.end_audition();
    assert!(!rig.prepare_parameter_edit(slot).unwrap());
    until([&mut rig], "both may go on", |[r]| {
        r.prepare_plugin_build(&[device], false) == Ok(1) && r.prepare_parameter_edit(slot).unwrap()
    });
    assert_eq!(plugin.knob(), 51);
    assert_eq!(state(&rig), saved);
}

#[test]
fn a_template_during_an_audition_has_the_settings_without_the_take() {
    let (mut rig, clip, id) = with_knob();
    let slot = slot_of(&rig, clip);
    let state = |rig: &Rig| rig.project().slot(slot).unwrap().state;
    let plugin = rig.plugin();
    plugin.turn_other(9);
    bounce(&mut rig, "first.wav");
    let saved = state(&rig);
    plugin.turn_other(0);
    bounce(&mut rig, "second.wav");
    rig.audition_take(clip, id, None, false).unwrap();
    rig.play_for(MOMENT);
    assert_eq!(plugin.knob(), 255);
    plugin.turn_other(9);
    let template = Template::named(rig.profile.folder(), "Rock").unwrap();
    let copy = rig.copy_for(&template).unwrap();
    assert!(rig.auditioned_take().is_none());
    assert_eq!(plugin.knob(), 51);
    assert_eq!(state(&rig), saved);
    let path = rig.folder().join("New.moss");
    let new = copy.write(true).unwrap();
    let new = new.begin(&path, rig.profile.me().clone()).unwrap();
    let track = new.project().tracks_in_order()[0].id;
    assert_eq!(new.project().instrument(track).unwrap().state, saved);
}

#[test]
fn undo_of_a_plugin_setting_during_an_audition_is_not_undone_by_the_release() {
    let (mut rig, clip, id) = with_knob();
    let slot = slot_of(&rig, clip);
    let state = |rig: &Rig| rig.project().slot(slot).unwrap().state;
    let plugin = rig.plugin();
    bounce(&mut rig, "first.wav");
    let first = state(&rig);
    plugin.turn_knob(102);
    bounce(&mut rig, "second.wav");
    assert_ne!(state(&rig), first);
    rig.audition_take(clip, id, None, true).unwrap();
    rig.play_for(MOMENT);
    rig.undo(UndoScope::Everything).unwrap();
    assert_eq!(state(&rig), first);
    rig.play_for(MOMENT);
    assert!(rig.auditioned_take().unwrap().is_playing);
    rig.end_audition();
    rig.until("the organ has the settings", |_| plugin.knob() == 51);
    rig.play_for(MOMENT);
    assert_eq!(plugin.knob(), 51);
    assert_eq!(state(&rig), first);
}

#[test]
fn a_restart_for_another_routing_waits_for_the_knob_and_a_hand_move() {
    let rig = Rig::new("Local");
    let names = vec!["Main".into(), "Room".into()];
    rig.plugins.outputs.replace(names);
    let (mut rig, clip, id) = knob_in(rig);
    let track = rig.project().clip(clip).unwrap().track;
    bounce(&mut rig, "first.wav");
    let plugin = rig.plugin();
    rig.audition_take(clip, id, None, true).unwrap();
    rig.play_for(MOMENT);
    plugin.turn_other(9);
    rig.edit(|e| e.add_output_bus(track)).unwrap();
    rig.play_for(MOMENT);
    assert_eq!(plugin.knob(), 255);
    assert!(rig.auditioned_take().unwrap().is_playing);
    rig.end_audition();
    let running = rig.plugins.clone();
    rig.until("another organ runs", |_| {
        (running.running().last()).is_some_and(|new| !std::rc::Rc::ptr_eq(new, &plugin))
    });
    rig.until("it has its settings", |s| {
        s.slot_state(slot_of(s, clip)).status == SlotStatus::Ready
    });
    rig.play_for(MOMENT);
    let plugin = rig.plugin();
    assert_eq!((plugin.knob(), plugin.other()), (51, 9));
}

#[test]
fn a_new_curve_takes_over_before_the_saved_value_is_sent() {
    let (mut rig, clip, id) = with_knob();
    let track = rig.project().clip(clip).unwrap().track;
    let slot = rig.project().instrument(track).unwrap().id;
    let plugin = rig.plugin();
    rig.play_from(0);
    rig.audition_take(clip, id, None, true).unwrap();
    rig.play_for(MOMENT);
    assert_eq!(plugin.knob(), 255);
    rig.end_audition();
    rig.edit(|e| e.add_points(Automated::Parameter(slot, 7), &[(0, 0.4)]))
        .unwrap();
    rig.play_for(MOMENT);
    assert_eq!(plugin.knob(), 102);
    assert!(plugin.sets.borrow().is_empty());
}

#[test]
fn closing_during_a_take_restores_the_organ_before_saving() {
    let (mut rig, clip, id) = with_knob();
    let plugin = rig.plugin();
    rig.audition_take(clip, id, None, true).unwrap();
    rig.play_for(MOMENT);
    assert_eq!(plugin.knob(), 255);
    rig.close();
    assert_eq!(plugin.knob(), 51);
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
fn the_reason_for_silence_is_given_and_a_refused_take_ends_the_previous_one() {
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
    assert!(rig.auditioned_take().is_none());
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
    assert_eq!(refusal(&mut rig), "Nothing on this Mac can play this take.");
    let missing = FileHash([5; 32]);
    let audio = put(&mut rig, other, missing, 0, BAR);
    put(&mut rig, other, FileHash([6; 32]), 0, BAR);
    let absent = take(&rig, audio, 1);
    let error = rig.audition_take(audio, absent, None, true).unwrap_err();
    assert_eq!(
        error.to_string(),
        "“Take 2” is not on this Mac yet. Try again when its file has arrived."
    );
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
fn a_late_move_of_the_first_of_two_private_runs_stays_private() {
    let (mut rig, clip, id) = notes();
    let track = rig.project().clip(clip).unwrap().track;
    let source = rig.project().clip(clip).unwrap().source;
    rig.set_automation_mode(&[track], AutomationMode::Touch);
    rig.audition_take(clip, id, None, true).unwrap();
    rig.play_for(MOMENT);
    let first = nanos(&rig) - 50_000_000;
    rig.audition_take(clip, id, None, true).unwrap();
    rig.plugin().gesture(first, ParameterEdit::Moved(7, 0.5));
    rig.plugin().gesture(first, ParameterEdit::Released(7));
    rig.play_for(MOMENT);
    rig.end_audition();
    assert!(rig.project().controls(source).is_empty());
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
