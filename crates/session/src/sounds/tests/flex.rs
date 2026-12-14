//! Flex markers through the offline engine and through a bounce.

use moss_media::Sound;
use moss_model::{Bpm, ClipId, FlexMode, FlexPoint, UndoScope};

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
        speed: span.speed,
        flex: span.flex,
        part: crate::plan::Part::WHOLE,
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
            speed: span.speed,
            flex: span.flex,
            part: crate::plan::Part::WHOLE,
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

// Eight hits per second. Every nth hit comes a little early, so quantizing
// gives that piece its own map. Use the actual detector and editor here.
fn sliced_drums(seconds: usize, every: usize) {
    use crate::plan::Planner;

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
