//! A song in several tempos, as heard, recorded and shared. All audio is offline.

mod support;

use std::time::Duration;

use moss_media_files::{Sound, Store, write_wav};
use moss_midi_input::Message;
use moss_project_model::{
    Automated, Bpm, ClipId, FileHash, FlexMode, Loop, NewNote, NewRecording,
    TICKS_PER_QUARTER as Q, Ticks, TrackId, TrackKind,
};
use moss_project_session::{
    BounceRange, Effect, FileState, Format, JobKind, MidiEvent, Preferences, SAMPLE_RATE,
    SharingStatus,
};
use support::{Rig, TICK, difference, instrument, peak, until};

fn song(rig: &mut Rig) {
    rig.edit(|e| {
        e.set_bpm(Bpm::new(100.).unwrap())?;
        let points = e.add_points(Automated::Tempo, &[(Q, 140.), (2 * Q, 140.), (3 * Q, 80.)])?;
        e.bend_points(Automated::Tempo, &points[1..2], Some(0.))
    })
    .unwrap();
}

// Independent of TempoMap, including the four sixteenths of the ramp.
fn beats() -> [usize; 6] {
    let quarter = |bpm: f64| 60. * SAMPLE_RATE / bpm;
    let second = quarter(100.);
    let third = second + quarter(140.);
    let fourth = third + [140., 125., 110., 95.].map(quarter).iter().sum::<f64>() / 4.;
    [
        0.,
        second,
        third,
        fourth,
        fourth + quarter(80.),
        fourth + 2. * quarter(80.),
    ]
    .map(|f| f.floor() as usize)
}

fn bounce(rig: &mut Rig) -> Vec<f32> {
    let path = rig.folder().join("tempo.wav");
    rig.bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    rig.until("the bounce finishes", |s| {
        !s.jobs().iter().any(|job| job.kind == JobKind::Bouncing)
    });
    Sound::load(&path, SAMPLE_RATE, |_| true)
        .unwrap()
        .samples
        .to_vec()
}

fn onset(samples: &[f32], expected: usize) {
    let from = expected.saturating_sub(200);
    let found = samples[2 * from..]
        .as_chunks::<2>()
        .0
        .iter()
        .position(|p| p[0].abs() > 1e-5)
        .map(|i| from + i);
    assert!(
        found.is_some_and(|f| f.abs_diff(expected) <= 1),
        "expected frame {expected}, heard {found:?}"
    );
}

fn audio(rig: &mut Rig, data: &[f32], at: Ticks, follow: bool) -> (TrackId, ClipId) {
    let path = rig.folder().join("source.wav");
    write_wav(&path, data, SAMPLE_RATE, 2, Format::Float32).unwrap();
    let store = Store::open(rig.song().join("files")).unwrap();
    let file = FileHash(store.put_file(&path).unwrap().0);
    let recording = NewRecording {
        file,
        frames: (data.len() / 2) as u64,
        beat_zero: 0,
        bpm: Some(Bpm::default()),
        follow_tempo: follow,
    };
    let track = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Audio", None))
        .unwrap();
    let clip = rig
        .edit(|e| e.add_recording(track, recording, at, at, "Audio"))
        .unwrap();
    rig.until("the recording is ready", |s| {
        s.file_state(file) == FileState::Ready
    });
    (track, clip)
}

fn keys(rig: &mut Rig, count: Ticks) -> (TrackId, ClipId) {
    let (track, _) = rig.add_instrument("Organ");
    let clip = rig
        .edit(|e| e.add_midi_clip(track, 0, count * Q, "Beats"))
        .unwrap();
    let source = rig.project().clip(clip).unwrap().source;
    let notes: Vec<_> = (0..count)
        .map(|i| NewNote {
            hold: Default::default(),
            start: i * Q,
            length: Q / 4,
            key: 69,
            velocity: 100,
        })
        .collect();
    rig.edit(|e| e.add_notes(source, &notes)).unwrap();
    (track, clip)
}

#[test]
fn clicks_notes_regions_and_synced_delay_land_on_their_frames() {
    let mut rig = Rig::new("Sam");
    song(&mut rig);
    rig.set_metronome(true);
    rig.play();
    let clicks = rig.play_for(Duration::from_secs(4));
    let latency = clicks
        .as_chunks::<2>()
        .0
        .iter()
        .position(|frame| frame[0] != 0.)
        .unwrap();
    for at in beats() {
        onset(&clicks, latency + at);
    }
    rig.stop();
    rig.set_metronome(false);
    keys(&mut rig, 6);
    let notes = bounce(&mut rig);
    for at in beats() {
        onset(&notes, at);
    }

    let mut rig = Rig::new("Jo");
    song(&mut rig);
    let mut hit = vec![0.; 96000];
    hit[..2].fill(0.5);
    let (track, _) = audio(&mut rig, &hit, 4 * Q, false);
    let delay = rig.insert_effect(track, Effect::Delay, None).unwrap();
    rig.turn_knobs(delay, &[(1, Some(13.)), (3, Some(0.))])
        .unwrap();
    let sound = bounce(&mut rig);
    onset(&sound, beats()[4]);
    onset(&sound, beats()[5]);
}

#[test]
fn an_unstretched_voice_keeps_every_sample_through_a_cut() {
    let mut rig = Rig::new("Jean");
    song(&mut rig);
    let voice: Vec<_> = (0..144000)
        .flat_map(|i| [0.3 * (i as f32 * 0.057).sin(); 2])
        .collect();
    let (track, id) = audio(&mut rig, &voice, 0, false);
    rig.edit(|e| e.split_clips(&[id], 2 * Q)).unwrap();
    assert_eq!(rig.project().audio_spans(track).len(), 1);
    let heard = bounce(&mut rig);
    let middle = 1000..voice.len() - 1000;
    assert!(difference(&heard[middle.clone()], &voice[middle]) < 1e-6);
}

#[test]
fn drums_follow_the_beats_on_each_pass() {
    let mut rig = Rig::new("Lou");
    song(&mut rig);
    let mut drums = vec![0.; 96000];
    for offset in [0, 48000] {
        drums[offset..offset + 20].fill(0.6);
    }
    let (track, id) = audio(&mut rig, &drums, 0, true);
    rig.edit(|e| e.set_track_flex(track, Some(FlexMode::Slicing)))
        .unwrap();
    rig.edit(|e| e.loop_clips(&[id], Loop::Until(6 * Q)))
        .unwrap();
    let sound = bounce(&mut rig);
    for at in beats() {
        onset(&sound, at);
    }

    // Move the second hit a sixteenth earlier in the file. Each pass
    // crosses the new marker on its own clock, even inside the ramp.
    let marker = moss_project_model::FlexPoint::new(24_000, 18_000);
    rig.edit(|e| e.flex(id, &[marker], "Move Hit")).unwrap();
    let sound = bounce(&mut rig);
    let quarter = |bpm: f64| 60. * SAMPLE_RATE / bpm;
    let offsets = [
        0.75 * quarter(100.),
        (quarter(140.) + quarter(125.) + quarter(110.)) / 4.,
        0.75 * quarter(80.),
    ];
    for (pass, offset) in offsets.into_iter().enumerate() {
        onset(&sound, beats()[pass * 2] + offset.round() as usize);
    }
}

#[test]
fn recording_keeps_the_clicks_and_the_clock_across_the_ramp() {
    let mut rig = Rig::new("Pat");
    song(&mut rig);
    rig.set_preferences(Preferences {
        count_in_bars: 0,
        ..Preferences::default()
    })
    .unwrap();
    let track = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    // What is heard goes back into the input here.
    rig.set_software_monitoring(false);
    let mut input = rig.use_offline_input(1);
    rig.arm_track(track, true);
    rig.tick();
    rig.record().unwrap();
    for _ in 0..400 {
        rig.tick();
        let time = rig.host_time();
        let block = rig.let_pass(TICK);
        let mono: Vec<_> = block.iter().step_by(2).copied().collect();
        input.feed(&mono, time);
    }
    rig.stop();
    for _ in 0..3 {
        rig.tick();
        let time = rig.host_time();
        let block = rig.let_pass(TICK);
        input.feed(&vec![0.; block.len() / 2], time);
    }
    rig.until("the recording lands", |s| s.recording().is_empty());
    let project = rig.project();
    let clips: Vec<_> = project.clips_on(track).collect();
    assert_eq!(clips.len(), 1);
    let recording = project.recording(clips[0].source).unwrap();
    assert_eq!(&recording.tempo, project.tempo());
    let heard = bounce(&mut rig);
    for at in beats() {
        onset(&heard, at);
    }
}

#[test]
fn a_held_key_is_recorded_once_across_the_ramp() {
    let mut rig = Rig::new("Kit");
    song(&mut rig);
    rig.set_preferences(Preferences {
        count_in_bars: 0,
        ..Preferences::default()
    })
    .unwrap();
    let (track, _) = rig.add_instrument("Keys");
    rig.select_track(Some(track));
    rig.tick();
    rig.record().unwrap();
    let send = |rig: &Rig, message| {
        rig.keyboards.inject(MidiEvent {
            source: 1,
            host_time: rig.host_time(),
            channel: 0,
            message,
        });
        rig.playhead().round() as Ticks
    };
    rig.play_for(Duration::from_millis(300));
    let start = send(
        &rig,
        Message::NoteOn {
            key: 60,
            velocity: 100,
        },
    );
    rig.play_for(Duration::from_secs(2));
    let end = send(
        &rig,
        Message::NoteOff {
            key: 60,
            velocity: 0,
        },
    );
    rig.play_for(TICK);
    rig.stop();
    let notes = rig.project().performance(track).notes;
    assert_eq!(notes.len(), 1);
    assert!(notes[0].start.abs_diff(start) <= 2 && notes[0].end.abs_diff(end) <= 2);
}

#[test]
fn two_people_bounce_the_same_loop_with_only_one_instrument() {
    let mut a = Rig::new("Alex");
    song(&mut a);
    let (_, id) = keys(&mut a, 2);
    a.edit(|e| e.loop_clips(&[id], Loop::Until(6 * Q))).unwrap();
    a.share().unwrap();
    a.until("the project is shared", |s| {
        s.sharing().status == SharingStatus::Connected && s.sharing().unsent == 0
    });
    let mut b = Rig::without_project("Bo");
    b.plugins.uninstall(&instrument());
    b.join(&a.sharing().invite.clone().unwrap());
    until([&mut a, &mut b], "all passes arrive", |[a, b]| {
        let p = b.project();
        let Some(c) = p.clip(id) else { return false };
        a.editor().document() == b.editor().document()
            && c.passes().all(|(t, _)| {
                p.version_at(c, t).is_some_and(|(v, fit)| {
                    fit == moss_project_model::Fit::Exact
                        && b.file_state(v.file) == FileState::Ready
                })
            })
    });
    let p = b.project();
    let c = p.clip(id).unwrap();
    let versions: std::collections::HashSet<_> = c
        .passes()
        .map(|(t, _)| p.version_at(c, t).unwrap().0.id)
        .collect();
    assert_eq!(versions.len(), 3);
    let (left, right) = (bounce(&mut a), bounce(&mut b));
    let n = left.len().min(right.len());
    for at in beats() {
        onset(&right, at);
    }
    let delta = difference(&left[..n], &right[..n]);
    assert!(delta < 1e-5, "difference {delta}");
    assert!(peak(&left[n..]).max(peak(&right[n..])) < 1e-3);
}
