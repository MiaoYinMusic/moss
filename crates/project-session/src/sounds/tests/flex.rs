//! Flex markers through the offline engine and through a bounce.

use moss_media_files::Sound;
use moss_project_model::{Bpm, ClipId, FlexMode, FlexPoint, Loop, NewRecording, Onset, UndoScope};
use moss_time_stretch::Transient;

use super::*;

/// The frames of the clicks in the file, half a beat apart.
const CLICKS: [usize; 7] = [12_000, 24_000, 36_000, 48_000, 60_000, 72_000, 84_000];

/// Two seconds with short noisy hits.
fn import(rig: &mut Rig) -> (TrackId, ClipId, FileHash) {
    let path = rig.folder().join("Beat.wav");
    let mut noise = 1u32;
    let frames = (0..96_000).flat_map(|i| {
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let since = CLICKS.iter().filter(|click| **click <= i).max();
        let level = since.map_or(0.0, |click| 0.6 * (-((i - click) as f32) / 600.0).exp());
        let x = level * (noise as f32 / u32::MAX as f32 * 2.0 - 1.0);
        [x, x]
    });
    let frames: Vec<_> = frames.collect();
    write_wav(&path, &frames, SAMPLE_RATE, 2, Format::Float32).unwrap();
    rig.import_audio(&path, None, 0).unwrap();
    rig.until("the import", |s| s.project().clips().next().is_some());
    let clip = rig.project().clips().next().unwrap().clone();
    let file = rig.project().recording(clip.source).unwrap().file;
    (clip.track, clip.id, file)
}

fn play(rig: &mut Rig) -> Vec<f32> {
    rig.let_pass(Duration::from_millis(100));
    rig.play_from(0);
    let mut heard = rig.play_for(Duration::from_millis(2200));
    rig.stop();
    heard.truncate(2 * 96_000);
    heard
}

/// Where the sound becomes loud after `from`, in frames.
fn attack(samples: &[f32], from: usize) -> usize {
    let loud = samples[2 * from..].iter().position(|x| x.abs() > 0.2);
    from + loud.expect("there is a hit") / 2
}

fn is_there(rig: &Session, track: TrackId) -> bool {
    let span = rig.project().audio_spans(track).remove(0);
    let shape = Shape {
        pitch: Default::default(),
        speed: span.speed,
        flex: span.flex,
        part: crate::playback_plan::Part::WHOLE,
    };
    let files = [Need {
        file: span.file,
        shape,
        start: 0,
        end: 1,
    }];
    rig.sounds.files.is_settled(&files).unwrap()
}

fn move_third_hit(rig: &mut Rig, clip: ClipId, by: i64) {
    let points = [
        FlexPoint::new(24_000, 24_000),
        FlexPoint::new(36_000, 36_000 + by),
        FlexPoint::new(48_000, 48_000),
    ];
    rig.edit(|e| e.flex(clip, &points, "Move Flex Marker"))
        .unwrap();
    rig.tick();
}

#[test]
fn a_file_is_analysed_when_it_comes() {
    let mut rig = Rig::new("Anna");
    let (_, _, file) = import(&mut rig);
    rig.until("the analysis", |s| s.analysis(file).is_some());
    let analysis = rig.analysis(file).unwrap();
    assert_eq!(analysis.mode, FlexMode::Slicing);
    let frames: Vec<_> = analysis
        .transients
        .iter()
        .map(|t| t.frame as usize)
        .collect();
    assert_eq!(frames.len(), CLICKS.len(), "{frames:?}");
    for (frame, click) in frames.iter().zip(CLICKS) {
        assert!(frame.abs_diff(click) < 100, "{frames:?}");
    }
}

#[test]
fn one_hit_moves_and_the_others_stay() {
    for mode in [FlexMode::Slicing, FlexMode::Polyphonic] {
        let mut rig = Rig::new("Anna");
        let (track, clip, _) = import(&mut rig);
        let original = play(&mut rig);

        move_third_hit(&mut rig, clip, 3_000);
        assert_eq!(difference(&play(&mut rig), &original), 0.0, "Flex is off");
        rig.edit(|e| e.set_track_flex(track, Some(mode))).unwrap();
        rig.tick();
        rig.until("the flexed file", |s| is_there(s, track));
        let heard = play(&mut rig);
        let late = attack(&heard, 30_000);
        assert!(late.abs_diff(39_000) < 200, "{mode:?}: {late}");
        let first = 2 * 24_000;
        assert_eq!(difference(&heard[..first], &original[..first]), 0.0);
        let after = 2 * 50_000;
        assert_eq!(difference(&heard[after..], &original[after..]), 0.0);

        rig.undo(UndoScope::Edits).unwrap();
        rig.undo(UndoScope::Edits).unwrap();
        rig.tick();
        assert_eq!(difference(&play(&mut rig), &original), 0.0);
    }
}

#[test]
fn the_last_sound_plays_until_the_next_one_is_made() {
    let mut rig = Rig::new("Anna");
    let (track, clip, file) = import(&mut rig);
    rig.edit(|e| e.set_track_flex(track, Some(FlexMode::Slicing)))
        .unwrap();
    move_third_hit(&mut rig, clip, 3_000);
    rig.until("the flexed file", |s| is_there(s, track));
    let shape = |rig: &Rig| {
        let span = rig.project().audio_spans(track).remove(0);
        Shape {
            pitch: Default::default(),
            speed: span.speed,
            flex: span.flex,
            part: crate::playback_plan::Part::WHOLE,
        }
    };
    let before = rig.sounds.samples(file, &shape(&rig)).unwrap().data;
    let points = [FlexPoint::new(36_000, 40_000)];
    rig.edit(|e| e.flex(clip, &points, "Move Flex Marker"))
        .unwrap();
    let now = rig.sounds.samples(file, &shape(&rig)).unwrap().data;
    assert!(Arc::ptr_eq(&before, &now));
    rig.until("the new one", |s| is_there(s, track));
    let now = rig.sounds.samples(file, &shape(&rig)).unwrap().data;
    assert!(!Arc::ptr_eq(&before, &now));
}

#[test]
fn a_bounce_at_another_tempo_has_the_hit_where_the_markers_say() {
    let mut rig = Rig::new("Anna");
    let (track, clip, _) = import(&mut rig);
    rig.edit(|e| e.set_track_flex(track, Some(FlexMode::Slicing)))
        .unwrap();
    move_third_hit(&mut rig, clip, 3_000);
    rig.edit(|e| e.set_bpm(Bpm::new(90.0).unwrap())).unwrap();
    rig.tick();
    let path = rig.folder().join("Test.wav");
    rig.bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    rig.until("the bounce", |s| s.jobs().is_empty());
    let heard = Sound::load(path, SAMPLE_RATE, |_| true).unwrap().samples;
    let late = attack(&heard, 45_000);
    assert!(late.abs_diff(52_000) < 250, "{late}");
    assert!(attack(&heard, 60_000).abs_diff(64_000) < 250);
}

#[test]
fn a_slower_song_keeps_the_attacks_of_a_sliced_loop_whole() {
    const MS: usize = 48;
    const SPEED: f64 = 0.95;
    let mut rig = Rig::new("Anna");
    let starts = [12_000, 24_000, 36_000];
    let (clip, _) = rig.import_growing_hits(&starts);
    let track = rig.project().clip(clip).unwrap().track;
    let path = rig.folder().join("Growing Hits.wav");
    let source = Sound::load(path, SAMPLE_RATE, |_| true).unwrap().samples;
    rig.edit(|e| {
        e.set_track_flex(track, Some(FlexMode::Slicing))?;
        e.set_follow_tempo(&[clip], true)?;
        e.loop_clips(&[clip], Loop::Until(5 * TICKS_PER_QUARTER))?;
        e.set_bpm(Bpm::new(120. * SPEED).unwrap())
    })
    .unwrap();
    let heard = bounce_to_wav(&mut rig, "Slower.wav");
    let onset = |samples: &[f32]| {
        samples
            .as_chunks::<2>()
            .0
            .iter()
            .position(|pair| peak(pair) > 1e-6)
            .expect("there is an attack")
    };
    for pass in [0, source.len() / 2] {
        for start in starts {
            let expected = ((pass + start) as f64 / SPEED).round() as usize;
            let before = expected - 30 * MS;
            let input = &source[2 * start..2 * (start + 30 * MS)];
            let first = onset(&heard[2 * before..2 * (expected + 2 * MS)]);
            let at = before + first - onset(input);
            assert!(at.abs_diff(expected) <= MS, "{at} vs {expected}");
            assert_eq!(
                difference(input, &heard[2 * at..2 * at + input.len()]),
                0.,
                "attack at {at}"
            );
        }
    }
}

#[test]
fn a_marker_of_an_older_moss_holds_its_hit_and_its_attack() {
    const MS: usize = 48;
    let mut rig = Rig::new("Anna");
    let starts = [12_000, 24_000 - 20 * MS, 36_000];
    let (clip, analysis) = rig.import_growing_hits(&starts);
    let source = rig.project().clip(clip).unwrap().source;
    let file = rig.project().recording(source).unwrap().file;
    let path = rig.folder().join("Growing Hits.wav");
    let input = Sound::load(path, SAMPLE_RATE, |_| true).unwrap().samples;
    let grid = TICKS_PER_QUARTER / 2;
    let old_hits: Vec<_> = analysis
        .transients
        .iter()
        .map(|hit| hit.loudest as i64)
        .collect();
    rig.edit(|e| e.quantize_recording(clip, &old_hits, grid, FlexMode::Slicing))
        .unwrap();
    let saved = rig.project().flex(source);
    let frame = old_hits[1];
    let moved = FlexPoint::new(frame, 24_000);
    assert!(moved.heard_at > moved.frame);
    assert!(saved.points().contains(&moved));

    rig.open();
    assert_eq!(rig.project().flex(source), saved);
    rig.until("the reopened recording is analysed", |s| {
        s.analysis(file).is_some()
    });
    let found = rig.analysis(file).unwrap();
    let region = rig.project().clip(clip).unwrap();
    let hits: Vec<_> = found
        .hits_for(rig.project(), region)
        .map(|(frame, _)| frame)
        .collect();
    assert!(hits[1] < frame, "the new hit is in front of the old marker");
    rig.edit(|e| e.quantize_recording(clip, &hits, grid, FlexMode::Slicing))
        .unwrap();
    assert_eq!(rig.project().flex(source), saved);

    let heard = bounce_to_wav(&mut rig, "Moved.wav");
    let start = starts[1];
    let lead = frame as usize - start;
    let at = moved.heard_at as usize - lead;
    let attack = &input[2 * start..2 * (start + 30 * MS)];
    assert_eq!(
        difference(attack, &heard[2 * at..2 * at + attack.len()]),
        0.
    );
}

/// Then the markers stay, and the regions play other parts of the file.
#[test]
fn with_flex_off_a_hit_counts_on_the_side_of_a_cut_where_it_is_heard() {
    let mut rig = Rig::new("Anna");
    let found = |hits: &[(u64, u64)]| Analysis {
        transients: (hits.iter())
            .map(|&(frame, loudest)| Transient {
                frame,
                loudest,
                strength: 1.,
            })
            .collect(),
        mode: FlexMode::Slicing,
    };
    let pieces = rig
        .edit(|e| {
            let track = e.add_track(TrackKind::Audio, "Beat", None)?;
            let recording = NewRecording {
                file: FileHash([7; 32]),
                frames: 96_000,
                beat_zero: 0,
                bpm: None,
                follow_tempo: false,
            };
            let clip = e.add_recording(track, recording, 0, 0, "Beat")?;
            e.set_track_flex(track, Some(FlexMode::Slicing))?;
            e.flex(clip, &[FlexPoint::new(9_600, 10_000)], "Move")?;
            let pieces = e.slice_clip(clip, &[9_600])?;
            e.set_track_flex(track, None)?;
            Ok(pieces)
        })
        .unwrap();
    let project = rig.project();
    let heard = |piece: usize, analysis: &Analysis| {
        let clip = project.clip(pieces[piece]).unwrap();
        let hits: Vec<_> = analysis.hits_for(project, clip).collect();
        let heard = project.audible_onsets(clip, &hits);
        let frame = |onset: &Onset| onset.at * 24_000. / TICKS_PER_QUARTER as f64;
        let frames = heard.iter().map(|onset| frame(onset).round() as i64);
        frames.collect::<Vec<_>>()
    };
    let (first, _) = project
        .flex_edges(project.clip(pieces[1]).unwrap())
        .unwrap();
    assert_eq!((first.frame, first.heard_at), (9_600, 10_000));
    let cut_through = found(&[(9_800, 10_100)]);
    assert!(heard(0, &cut_through).is_empty());
    assert_eq!(heard(1, &cut_through), [10_100]);
    // Behind the marker and in front of the cut.
    let whole = found(&[(9_700, 9_900)]);
    assert_eq!(heard(0, &whole), [9_700]);
    assert!(heard(1, &whole).is_empty());
}

// Eight hits per second. Every nth hit comes a little early, so quantizing
// gives that piece its own map. Use the actual detector and editor here.
fn sliced_drums(seconds: usize, every: usize) {
    use crate::playback_plan::Planner;

    let mut rig = Rig::new("Anna");
    let path = rig.folder().join("Drums.wav");
    let frames = seconds * 48_000;
    let mut drums = vec![0.; 2 * frames];
    for i in 1..seconds * 8 {
        let at = i * 6000 - if i % every == 0 { 301 } else { 0 };
        for j in 0..1200 {
            let x = (-(j as f32) / 200.).exp() * (j as f32 * 0.1).cos();
            drums[2 * (at + j)..2 * (at + j + 1)].fill(x);
        }
    }
    write_wav(&path, &drums, SAMPLE_RATE, 2, Format::Float32).unwrap();
    drop(drums);
    rig.import_audio(&path, None, 0).unwrap();
    rig.until("the import", |s| s.project().clips().next().is_some());
    let clip = rig.project().clips().next().unwrap().clone();
    let file = rig.project().recording(clip.source).unwrap().file;
    rig.until("the analysis", |s| s.analysis(file).is_some());
    let hits: Vec<_> = rig
        .analysis(file)
        .unwrap()
        .transients
        .iter()
        .map(|h| h.frame as i64)
        .collect();
    let start = Instant::now();
    let pieces = rig.edit(|e| e.slice_clip(clip.id, &hits)).unwrap();
    rig.edit(|e| {
        e.group("Quantize", |e| {
            e.set_track_flex(clip.track, Some(FlexMode::Slicing))?;
            // The first piece is the silence before the first hit.
            for &id in &pieces[1..] {
                e.quantize_audio(id, &hits, TICKS_PER_QUARTER / 4, 1.)?;
            }
            Ok(())
        })
    })
    .unwrap();
    let planning = Instant::now();
    let mut planner = Planner::default();
    planner.plan(rig.project(), &rig.sounds, &rig.core.mix, None, false);
    let needs = planner.needs(0);
    let maps = needs.iter().filter(|n| n.shape.flex.is_some()).count();
    eprintln!(
        "{} pieces, {maps} maps, edit {:?}, plan {:?}",
        pieces.len(),
        planning - start,
        planning.elapsed()
    );
    assert_eq!(maps, (seconds * 8 - 1) / every);
    let rendering = Instant::now();
    while !rig.sounds.files.is_settled(&needs).unwrap() {
        assert!(rendering.elapsed() < LIMIT);
        rig.tick();
        assert!(rig.jobs().len() <= 1);
        rig.let_pass(TICK);
        thread::sleep(if seconds >= 120 {
            Duration::from_millis(10)
        } else {
            Duration::from_millis(1)
        });
    }
    let kept: usize = needs
        .iter()
        .filter(|n| n.shape.flex.is_some())
        .map(|n| rig.sounds.samples(n.file, &n.shape).unwrap().data.len() * 4)
        .sum();
    eprintln!(
        "settled in {:?}, total {:?}, {kept} bytes",
        rendering.elapsed(),
        start.elapsed()
    );
    if seconds >= 120 {
        let now = Instant::now();
        let mut planner = Planner::default();
        planner.plan(rig.project(), &rig.sounds, &rig.core.mix, None, false);
        assert_eq!(planner.needs(0).len(), needs.len());
        eprintln!("plan with ready parts {:?}", now.elapsed());
    }
    assert!(
        kept <= maps * 48_000 * 8,
        "{kept} bytes for {maps} short regions"
    );
}

#[test]
fn sliced_drums_keep_only_what_is_played() {
    sliced_drums(8, 2);
}

#[test]
#[ignore = "release memory and time measurement"]
fn two_minutes_of_sliced_drums() {
    sliced_drums(120, 10);
}

#[test]
#[ignore = "release memory and time measurement with every hit moved"]
fn two_minutes_of_dense_drums() {
    sliced_drums(120, 1);
}

#[test]
#[ignore = "release planning time with 2,000 regions"]
fn two_thousand_regions() {
    sliced_drums(250, 1);
}

#[test]
#[ignore = "release planning time with 500 held region gains"]
fn five_hundred_held_region_gains() {
    let mut rig = Rig::new("A");
    let (_, clip, file) = import(&mut rig);
    rig.until("the recording", |s| s.file_state(file) == FileState::Ready);
    let cuts: Vec<_> = (1..500).map(|i| i * 192).collect();
    let pieces = rig.edit(|e| e.slice_clip(clip, &cuts)).unwrap();
    assert_eq!(pieces.len(), 500);
    rig.tick();
    // Different gains keep adjacent pieces from joining.
    let gains = pieces
        .iter()
        .enumerate()
        .map(|(i, &id)| (id, (i % 2) as f64 + 1.))
        .collect::<std::collections::BTreeMap<_, _>>();
    rig.hold_region_gains(gains.clone());
    let start = Instant::now();
    rig.update_plan();
    eprintln!("update_plan with 500 held gains: {:?}", start.elapsed());
    let start = Instant::now();
    rig.edit(|e| e.set_clip_gains(&gains)).unwrap();
    eprintln!("the edit of 500 gains: {:?}", start.elapsed());
}

use moss_project_model::{PitchEdit, PitchScale};

fn voice(rig: &mut Rig, seconds: usize) -> (TrackId, ClipId, FileHash, SourceId) {
    let path = rig.folder().join("Solo.wav");
    let mut phase = 0f64;
    let frames: Vec<_> = (0..seconds * 48000)
        .flat_map(|i| {
            let t = (i % 48000) as f64 / SAMPLE_RATE;
            let pitch = if i < 48000 { 6135. } else { 5700. };
            let vibrato = 30. * (std::f64::consts::TAU * t * 5.).sin();
            phase += std::f64::consts::TAU * 440. * ((pitch + vibrato - 6900.) / 1200.).exp2()
                / SAMPLE_RATE;
            let envelope = ((t - 0.1).min(0.9 - t) * 100.).clamp(0., 1.);
            let sample = (envelope
                * (0.3 * phase.sin() + 0.15 * (phase * 2.).sin() + 0.1 * (phase * 3.).sin()))
                as f32;
            [sample, sample]
        })
        .collect();
    write_wav(&path, &frames, SAMPLE_RATE, 2, Format::Float32).unwrap();
    rig.import_audio(&path, None, 0).unwrap();
    rig.until("solo import", |s| s.project().clips().next().is_some());
    let c = rig.project().clips().next().unwrap().clone();
    let file = rig.project().recording(c.source).unwrap().file;
    rig.until("hits", |s| s.analysis(file).is_some());
    assert!(rig.pitches_for(c.source).is_none());
    rig.edit(|e| e.set_track_flex(c.track, Some(FlexMode::Pitch)))
        .unwrap();
    rig.until("pitch analysis", |s| s.pitches_for(c.source).is_some());
    (c.track, c.id, file, c.source)
}

fn bounce_to_wav(rig: &mut Rig, name: &str) -> Arc<[f32]> {
    let path = rig.folder().join(name);
    rig.bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    rig.until("the bounce", |s| s.jobs().is_empty());
    Sound::load(path, SAMPLE_RATE, |_| true).unwrap().samples
}

#[test]
fn pitch_correction_moves_one_note_and_survives_the_song_clock() {
    let mut rig = Rig::new("Anna");
    let (track, clip, file, source) = voice(&mut rig, 2);
    let before = rig.pitches(file).unwrap();
    assert_eq!(before.notes.len(), 2);
    assert!(before.notes[0].level < 0);
    let dry = bounce_to_wav(&mut rig, "Dry.wav");
    let scale = PitchScale {
        root: 0,
        intervals: PitchScale::MAJOR,
    };
    let key = |s: &Session| {
        let p = s.project();
        crate::playback_plan::shape_of(p, &p.audio_spans(track)[0]).key(file)
    };
    let raw = key(&rig);
    rig.edit(|e| e.correct_pitch(clip, &before.notes[..1], scale, 1.))
        .unwrap();
    let tuned = key(&rig);
    assert_ne!(raw, tuned);
    assert_eq!(tuned.pitch.version, before.version);
    assert_eq!(rig.pitches_for(source).unwrap().notes[0].cents(), 6200);
    let wet = bounce_to_wav(&mut rig, "Wet.wav");
    let heard = moss_time_stretch::pitch(&wet, |_| true).unwrap();
    assert!(
        (heard.notes[0].cents - 6200.).abs() < 5.,
        "{:?}",
        heard.notes
    );
    assert_eq!(dry[96000..], wet[96000..]);
    rig.edit(|e| e.set_region_reverse(&[clip], true)).unwrap();
    let reversed = bounce_to_wav(&mut rig, "Back.wav");
    assert_eq!(reversed[20000], wet[192000 - 20002]);
    rig.edit(|e| {
        e.set_region_reverse(&[clip], false)?;
        e.set_follow_tempo(&[clip], true)?;
        e.loop_clips(&[clip], Loop::Until(2 * BAR))?;
        e.set_bpm(Bpm::new(100.).unwrap())
    })
    .unwrap();
    let slower = bounce_to_wav(&mut rig, "Again.wav");
    assert!(slower.len() >= 2 * 230400);
    assert_eq!(slower[24000..72000], slower[230400 + 24000..230400 + 72000]);
    rig.edit(|e| {
        e.set_track_flex(track, None)?;
        e.set_region_transpose(&[clip], 3)?;
        e.set_region_fine_tune(&[clip], 25)
    })
    .unwrap();
    let whole = key(&rig);
    assert!(whole.pitch.notes.is_empty());
    assert_eq!((whole.pitch.transpose, whole.pitch.fine_tune), (3, 25));
    let up = bounce_to_wav(&mut rig, "Transpose.wav");
    let found = moss_time_stretch::pitch(&up[..115200], |_| true).unwrap();
    assert!(
        (found.notes[0].cents - 6460.).abs() < 12.,
        "{:?}",
        found.notes
    );
}

#[test]
fn an_explicit_pitch_request_does_not_switch_on_flex() {
    let mut rig = Rig::new("Anna");
    let (track, clip, file) = import(&mut rig);
    let source = rig.project().clip(clip).unwrap().source;
    rig.until("transients", |s| s.analysis(file).is_some());
    assert!(rig.pitches_for(source).is_none());
    assert!(rig.pitches(file).is_none());
    rig.until("requested pitch curve", |s| s.pitches_for(source).is_some());
    let p = rig.pitches(file).unwrap();
    assert!(p.notes.is_empty());
    assert_eq!(p.curve.len(), 96000 / moss_time_stretch::HOP);
    assert_eq!(rig.project().track(track).unwrap().flex, None);
}

#[test]
fn two_people_edit_one_pitch_note_and_bounce_identically() {
    let mut anna = Rig::new("Anna");
    let (_, clip, _, source) = voice(&mut anna, 2);
    anna.share().unwrap();
    let mut ben = Rig::without_project("Ben");
    ben.join(&anna.sharing().invite.clone().unwrap());
    crate::support::until([&mut anna, &mut ben], "pitch at Ben's", |[_, b]| {
        b.pitches_for(source).is_some()
    });
    let n = anna.pitches_for(source).unwrap().notes[0];
    anna.edit(|e| {
        e.tune_notes(
            clip,
            &[n],
            PitchEdit {
                shift: Some(100),
                ..Default::default()
            },
        )
    })
    .unwrap();
    ben.edit(|e| {
        e.tune_notes(
            clip,
            &[n],
            PitchEdit {
                gain: Some(-60),
                ..Default::default()
            },
        )
    })
    .unwrap();
    crate::support::until([&mut anna, &mut ben], "both controls", |rigs| {
        rigs.iter().all(|s| {
            let n = s.pitches_for(source).unwrap().notes[0];
            (n.shift, n.gain) == (100, -60)
        })
    });
    let a = bounce_to_wav(&mut anna, "Anna.wav");
    let b = bounce_to_wav(&mut ben, "Ben.wav");
    assert!(peak(&a) > 0.1);
    assert_eq!(difference(&a, &b), 0.);
    assert_eq!(a.len(), b.len());
}

#[test]
#[ignore = "measure a single note edit in thirty seconds of audio"]
fn pitch_latency() {
    let mut rig = Rig::new("Anna");
    let (track, clip, file, source) = voice(&mut rig, 30);
    let n = rig.pitches_for(source).unwrap().notes[14];
    for shift in [100, 150, 200] {
        let start = Instant::now();
        rig.edit(|e| {
            e.tune_notes(
                clip,
                &[n],
                PitchEdit {
                    shift: Some(shift),
                    ..Default::default()
                },
            )
        })
        .unwrap();
        let shape =
            crate::playback_plan::shape_of(rig.project(), &rig.project().audio_spans(track)[0]);
        let need = Need {
            file,
            shape,
            start: 0,
            end: 1,
        };
        rig.until("tuned note", |s| {
            s.sounds
                .files
                .is_settled(std::slice::from_ref(&need))
                .unwrap()
        });
        eprintln!("30 s, edit to plan update: {:?}", start.elapsed());
    }
}

#[test]
fn export_and_bounce_in_place_bake_pitch_and_fades_once() {
    let mut rig = Rig::new("Anna");
    let (_, clip, _, source) = voice(&mut rig, 2);
    let note = rig.pitches_for(source).unwrap().notes[1];
    rig.edit(|e| {
        e.shift_pitch(clip, &[note], 200)?;
        e.set_region_transpose(&[clip], 3)?;
        e.set_region_fine_tune(&[clip], -25)?;
        e.set_region_reverse(&[clip], true)?;
        e.set_fade_length(&[clip], false, 450.)
    })
    .unwrap();
    rig.normalize_regions(
        &[clip],
        GainTarget {
            method: GainMethod::Peak,
            process: GainProcess::Individually,
            level: -4.,
        },
    )
    .unwrap();
    rig.until("normalize tuned voice", |s| s.jobs().is_empty());
    rig.take_levels().remove(0).1.unwrap();
    let mix = bounce_to_wav(&mut rig, "Mix.wav");
    rig.take_finished();
    let folder = rig.folder().join("Export");
    std::fs::create_dir(&folder).unwrap();
    rig.export_regions(
        &[clip],
        &folder,
        ExportOptions {
            format: Format::Float32.into(),
            ..Default::default()
        },
    )
    .unwrap();
    rig.until("export tuned voice", |s| s.jobs().is_empty());
    let file = rig.take_finished().remove(0).1.unwrap().files.remove(0);
    let exported = Sound::load(file, SAMPLE_RATE, |_| true).unwrap().samples;
    assert_eq!(mix.len(), exported.len());
    assert!(difference(&mix, &exported) < 1e-6);
    rig.add_zone_from_region(crate::SampleTarget::New, clip)
        .unwrap();
    rig.until("sample tuned region", |s| s.jobs().is_empty());
    let sample = rig.take_finished().remove(0).1.unwrap().recordings[0];
    assert!(!rig.project().clip(clip).unwrap().muted);
    rig.bounce_in_place(BounceSource::Regions(vec![clip]), InPlaceOptions::default())
        .unwrap();
    rig.until("bake pitch", |s| s.jobs().is_empty());
    let result = rig.take_finished().remove(0).1.unwrap();
    assert_eq!(result.recordings, [sample]);
    let baked = result.regions[0];
    assert_eq!(rig.project().clip(baked).unwrap().transpose, 0);
    assert_eq!(rig.project().clip(baked).unwrap().fine_tune, 0);
    let after = bounce_to_wav(&mut rig, "Baked.wav");
    assert!(difference(&after, &mix) < 1e-5);
}

#[test]
fn edits_while_bouncing_keep_the_tuned_source() {
    for replace in [false, true] {
        let mut rig = Rig::new("Anna");
        let (track, clip, _, source) = voice(&mut rig, 1);
        let n = rig.pitches_for(source).unwrap().notes[0];
        let mut options = InPlaceOptions::default();
        let target = if replace {
            options.destination = crate::Destination::Replace;
            BounceSource::Tracks(vec![track])
        } else {
            BounceSource::Regions(vec![clip])
        };
        rig.bounce_in_place(target, options).unwrap();
        rig.edit(|e| e.shift_pitch(clip, &[n], 150)).unwrap();
        rig.until("bounce completed", |s| s.jobs().is_empty());
        let result = rig.take_finished().remove(0).1.unwrap();
        assert!(
            result
                .remarks
                .iter()
                .any(|s| s.contains("edited during the bounce")),
            "{:?}",
            result.remarks
        );
        assert!(!rig.project().clip(clip).unwrap().muted);
        assert_eq!(rig.project().pitch_notes(source, &[])[0].shift, 150);
    }
}
