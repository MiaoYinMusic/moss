//! Follow Tempo through the offline engine and through a bounce.

use moss_media_files::Sound;
use moss_project_model::{Bpm, ClipId, Loop, TimeSignature, UndoScope};
use std::f64::consts::TAU;

use super::*;
use crate::support::instrument;

const BEAT: Ticks = TICKS_PER_QUARTER;

fn import(rig: &mut Rig) -> (ClipId, FileHash) {
    let path = rig.folder().join("Click.wav");
    // A low tone through the later cut, then a click on the fourth beat.
    let frames = (0..96000).flat_map(|i| {
        let x = match i {
            0..60000 => 0.1 * (i as f32 * 0.04).sin(),
            72000 => 0.6,
            _ => 0.0,
        };
        [x, x]
    });
    write_wav(
        &path,
        &frames.collect::<Vec<_>>(),
        SAMPLE_RATE,
        2,
        Format::Float32,
    )
    .unwrap();
    rig.import_audio(&path, None, 0).unwrap();
    rig.until("the import", |s| s.project().clips().next().is_some());
    let clip = rig.project().clips().next().unwrap();
    (clip.id, rig.project().recording(clip.source).unwrap().file)
}

fn tempo(rig: &mut Rig, bpm: f64) {
    rig.edit(|e| e.set_bpm(Bpm::new(bpm).unwrap())).unwrap();
    rig.tick();
}

fn play(rig: &mut Rig) -> Vec<f32> {
    rig.let_pass(Duration::from_millis(100));
    rig.play_from(0);
    let mut heard = rig.play_for(Duration::from_millis(2400));
    rig.stop();
    heard.truncate(2 * 110000);
    heard
}

fn click_at(samples: &[f32], expected: usize) {
    let (i, level) = samples
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
        .unwrap();
    assert!(level.abs() > 0.25);
    assert!(
        (i / 2).abs_diff(expected) <= 96,
        "click at {}, expected {expected}",
        i / 2
    );
}

fn bounce_now(rig: &mut Rig) -> Arc<[f32]> {
    let path = rig.folder().join("Test.wav");
    rig.bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    rig.until("the bounce", |s| s.jobs().is_empty());
    Sound::load(path, SAMPLE_RATE, |_| true).unwrap().samples
}

#[test]
fn fourth_beat_follows_tempo_only_when_asked() {
    let mut rig = Rig::new("Anna");
    let (clip, file) = import(&mut rig);
    let peaks = rig.peaks(file).unwrap();
    for bpm in [90., 140.] {
        tempo(&mut rig, bpm);
        click_at(&play(&mut rig), 72000);
    }
    tempo(&mut rig, 120.);
    rig.edit(|e| e.set_follow_tempo(&[clip], true)).unwrap();
    let original = play(&mut rig);
    click_at(&original, 72000);
    for bpm in [90., 140.] {
        tempo(&mut rig, bpm);
        let speed = bpm / 120.;
        assert_eq!(
            rig.sounds
                .samples(file, &Shape::faster(speed))
                .unwrap()
                .speed,
            1.
        );
        let expected = (72000. / speed).round() as usize;
        if bpm == 90. {
            click_at(&bounce_now(&mut rig), expected);
        } else {
            rig.until("the stretched file", |s| {
                s.sounds.samples(file, &Shape::faster(speed)).unwrap().speed == speed
            });
        }
        click_at(&play(&mut rig), expected);
        assert!(Arc::ptr_eq(&peaks, &rig.peaks(file).unwrap()));
        rig.undo(UndoScope::Everything).unwrap();
        rig.tick();
        assert_eq!(rig.project().bpm().get(), 120.);
        assert_eq!(play(&mut rig), original);
    }
}

#[test]
fn a_cut_through_a_stretched_tone_is_inaudible() {
    let mut rig = Rig::new("Anna");
    let (clip, file) = import(&mut rig);
    rig.edit(|e| e.set_follow_tempo(&[clip], true)).unwrap();
    tempo(&mut rig, 90.);
    rig.until("the stretched take", |s| {
        s.sounds.samples(file, &Shape::faster(0.75)).unwrap().speed == 0.75
    });
    let before = play(&mut rig);
    assert!(peak(&before[127000..129000]) > 0.04);
    rig.edit(|e| e.split_clips(&[clip], 2 * BEAT)).unwrap();
    rig.tick();
    assert_eq!(difference(&play(&mut rig), &before), 0.);
}

#[test]
fn a_render_plays_at_the_new_tempo_without_the_instrument() {
    let mut rig = Rig::new("Anna");
    let (track, slot) = rig.add_instrument("Keys");
    let clip = rig
        .edit(|e| e.add_midi_clip(track, 0, BAR, "Keys"))
        .unwrap();
    let source = rig.project().clip(clip).unwrap().source;
    let note = NewNote {
        hold: Default::default(),
        start: 3 * BEAT,
        length: BEAT / 4,
        key: 69,
        velocity: 100,
    };
    rig.edit(|e| e.add_notes(source, &[note])).unwrap();
    rig.until("the instrument", |s| is_ready(s, slot));
    rig.render_track(track).unwrap();
    rig.until("the version at 120", |s| {
        s.project().versions_of(source).next().is_some()
    });
    let file = rig.project().versions_of(source).next().unwrap().file;
    rig.close();
    rig.plugins.uninstall(&instrument());
    rig.open();
    tempo(&mut rig, 90.);
    rig.until("the version at 90", |s| {
        s.sounds
            .samples(file, &Shape::faster(0.75))
            .is_some_and(|x| x.speed == 0.75)
    });
    assert_eq!(rig.slot_state(slot).status, SlotStatus::NotInstalled);
    let heard = play(&mut rig);
    let attack = heard.iter().position(|s| s.abs() > 0.01).unwrap() / 2;
    assert!(attack.abs_diff(96000) <= 96, "note starts at {attack}");
    assert_eq!(rig.project().versions_of(source).count(), 1);
}

#[test]
fn unsupported_tempo_reports_the_problem_and_stops_the_bounce() {
    let mut rig = Rig::new("Anna");
    let (clip, file) = import(&mut rig);
    rig.edit(|e| e.set_follow_tempo(&[clip], true)).unwrap();
    tempo(&mut rig, 20.);
    let path = rig.folder().join("Too slow.wav");
    rig.bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    rig.until("the bounce stops", |s| s.jobs().is_empty());
    assert!(!path.exists());
    assert!(
        rig.notices()
            .iter()
            .any(|n| n.contains("not bounced") && n.contains("tempo"))
    );
    assert_eq!(
        rig.sounds
            .samples(file, &Shape::faster(20. / 120.))
            .unwrap()
            .speed,
        1.
    );
}

#[test]
fn reversed_stretch_uses_the_same_samples_on_both_sides_of_a_crossfade() {
    let mut rig = Rig::new("Anna");
    let (id, _) = import(&mut rig);
    rig.edit(|e| e.set_region_reverse(&[id], true)).unwrap();
    click_at(&bounce_now(&mut rig), 23999);
    rig.edit(|e| e.set_region_stretch(&[id], 150.)).unwrap();
    let before = bounce_now(&mut rig);
    click_at(&before, 36000);
    rig.edit(|e| {
        e.split_clips(&[id], 3 * BEAT)?;
        e.set_fade_length(&[id], false, 300.)?;
        e.set_fade_type(&[id], moss_project_model::FadeType::EqP)
    })
    .unwrap();
    let after = bounce_now(&mut rig);
    assert_eq!(before.len(), after.len());
    assert_eq!(difference(&before, &after), 0.);
}

#[test]
fn stretch_and_reverse_follow_the_song_clock_and_measure_the_rendered_samples() {
    let mut rig = Rig::new("Anna");
    let (id, _) = import(&mut rig);
    rig.edit(|e| {
        e.set_follow_tempo(&[id], true)?;
        e.set_region_reverse(&[id], true)?;
        e.stretch_regions(&[id], 1.5)?;
        e.write_tempo(&[(BEAT, Bpm::new(90.).unwrap(), None)])?;
        Ok(())
    })
    .unwrap();
    rig.levels(id).unwrap();
    rig.until("stretched levels", |s| s.jobs().is_empty());
    let measured = rig.take_levels().remove(0).1.unwrap().regions[&id];
    let samples = bounce_now(&mut rig);
    // One beat at 120 and half a beat at 90.
    click_at(&samples, 40000);
    assert!((measured.peak_dbfs - 20. * f64::from(peak(&samples)).log10()).abs() < 0.001);
    rig.edit(|e| {
        e.split_clips(&[id], 2 * BEAT)?;
        e.set_fade_length(&[id], false, 100.)?;
        e.set_fade_type(&[id], moss_project_model::FadeType::EqP)
    })
    .unwrap();
    assert_eq!(difference(&samples, &bounce_now(&mut rig)), 0.);
}

#[test]
fn level_jobs_measure_the_window_and_only_write_gain() {
    let mut rig = Rig::new("Anna");
    let (id, _) = import(&mut rig);
    let right = rig.edit(|e| e.split_clips(&[id], 2 * BEAT)).unwrap()[0];
    rig.edit(|e| {
        e.set_clip_fades(&[id], 10000., 10000.)?;
        e.set_clip_gain(&[id], -6.)
    })
    .unwrap();
    let job = rig.levels(id).unwrap();
    rig.until("levels", |s| s.jobs().is_empty());
    let (found, result) = rig.take_levels().remove(0);
    assert_eq!(job, found);
    let l = result.unwrap().regions[&id];
    assert!((l.peak_dbfs + 20.).abs() < 0.001 && (l.rms - 0.07071).abs() < 0.001);
    let target = GainTarget {
        method: GainMethod::Peak,
        process: GainProcess::AllEqually,
        level: -3.,
    };
    rig.normalize_regions(&[id, right], target).unwrap();
    rig.edit(|e| e.set_fade_curve(&[id], true, 75)).unwrap();
    rig.until("normalize", |s| s.jobs().is_empty());
    let result = rig.take_levels().remove(0).1.unwrap();
    assert!(result.limited.is_empty());
    let gains = |s: &Session| [id, right].map(|c| s.project().clip(c).unwrap().gain_db);
    let [a, b] = gains(&rig);
    assert_eq!(a, b);
    assert!((a - 1.437).abs() < 0.01);
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(gains(&rig), [-6., 0.]);
    assert_eq!(rig.project().clip(id).unwrap().fade_in_curve, 75);
    rig.normalize_regions(
        &[id],
        GainTarget {
            level: -75.,
            ..target
        },
    )
    .unwrap();
    rig.until("limit", |s| s.jobs().is_empty());
    assert_eq!(rig.take_levels().remove(0).1.unwrap().limited, [id]);
    assert_eq!(gains(&rig), [-30., 0.]);
    let job = rig.levels(id).unwrap();
    assert!(rig.cancel(job));
    assert!(rig.take_levels().remove(0).1.is_err());
}

/// A quarter of the rate, 45 degrees late. Every sample is 3 dB under the top.
fn import_tops_between_samples(rig: &mut Rig, top: f64) -> ClipId {
    import_wave(rig, |i| {
        let x = top * (std::f64::consts::FRAC_PI_4 * f64::from(2 * i + 1)).sin();
        assert!(x.abs() < 0.71 * top);
        x
    })
}

fn import_wave(rig: &mut Rig, wave: impl Fn(i32) -> f64) -> ClipId {
    let path = rig.folder().join("Tops.wav");
    let samples: Vec<_> = (0..48000).flat_map(|i| [wave(i) as f32; 2]).collect();
    write_wav(&path, &samples, SAMPLE_RATE, 2, Format::Float32).unwrap();
    rig.import_audio(&path, None, 0).unwrap();
    rig.until("the import", |s| s.project().clips().next().is_some());
    rig.project().clips().next().unwrap().id
}

fn true_peak(samples: &[f32]) -> f64 {
    let mut meter = crate::LevelMeter::default();
    for &[l, r] in samples.as_chunks().0 {
        meter.add(l.into(), r.into());
    }
    meter.finish().true_peak_dbtp
}

#[test]
fn normalized_exports_stay_at_or_below_0_dbtp() {
    let mut rig = Rig::new("Anna");
    let id = import_tops_between_samples(&mut rig, 1.2);
    let folder = rig.folder().join("Exports");
    std::fs::create_dir(&folder).unwrap();
    for format in [Format::Pcm24, Format::Float32] {
        for normalize in [Normalize::OverloadProtection, Normalize::On] {
            let mut options = ExportOptions {
                format: format.into(),
                ..Default::default()
            };
            options.render.normalize = normalize;
            rig.export_regions(&[id], &folder, options).unwrap();
            rig.until("the export", |s| s.jobs().is_empty());
            let file = rig.take_finished().remove(0).1.unwrap().files.remove(0);
            let level = true_peak(&Sound::load(file, SAMPLE_RATE, |_| true).unwrap().samples);
            assert!(
                (-0.001..=0.).contains(&level),
                "{format:?}, {normalize:?}: {level} dBTP"
            );
        }
    }
}

#[test]
fn a_region_meets_its_peak_target_between_the_samples() {
    let mut rig = Rig::new("Anna");
    let id = import_tops_between_samples(&mut rig, 0.5);
    normalize(&mut rig, &[id], GainProcess::Individually);
    let level = true_peak(&bounce_now(&mut rig));
    assert!((level + 1.).abs() < 0.001, "{level} dBTP");
}

fn normalize(rig: &mut Rig, ids: &[ClipId], process: GainProcess) -> crate::LevelResult {
    let target = GainTarget {
        method: GainMethod::Peak,
        process,
        level: -1.,
    };
    rig.normalize_regions(ids, target).unwrap();
    rig.until("normalize", |s| s.jobs().is_empty());
    rig.take_levels().remove(0).1.unwrap()
}

#[test]
fn a_split_tone_meets_its_target_together_and_apart() {
    let mut rig = Rig::new("Anna");
    let left = import_wave(&mut rig, |i| 0.5 * (TAU * f64::from(i) / 48.).sin());
    let right = rig.edit(|e| e.split_clips(&[left], BEAT + 8)).unwrap()[0];
    let ids = [left, right];
    let result = normalize(&mut rig, &ids, GainProcess::Individually);
    let gains = ids.map(|id| result.gain_db[&id]);
    let together = true_peak(&bounce_now(&mut rig));
    let alone = ids.map(|id| {
        rig.edit(|e| e.delete_clips(&[id])).unwrap();
        let level = true_peak(&bounce_now(&mut rig));
        rig.undo(UndoScope::Edits).unwrap();
        level
    });
    assert!((gains[0] - gains[1]).abs() < 0.001, "{gains:?}");
    for level in [together, alone[0], alone[1]] {
        assert!((level + 1.).abs() < 0.02, "{level}");
    }
}

#[test]
fn a_split_bass_gets_the_same_gain_on_each_piece() {
    let mut rig = Rig::new("Anna");
    let a = import_wave(&mut rig, |i| {
        let phase = TAU * 55. * f64::from(i) / SAMPLE_RATE;
        (1..=12)
            .map(f64::from)
            .map(|n| (phase * n).sin() / n)
            .sum::<f64>()
            * 0.25
    });
    let b = rig
        .edit(|e| e.split_clips(&[a], 2 * BEAT / 5 + 22))
        .unwrap()[0];
    let c = rig.edit(|e| e.split_clips(&[b], BEAT)).unwrap()[0];
    let ids = [a, b, c];
    let result = normalize(&mut rig, &ids, GainProcess::Individually);
    let gains = ids.map(|id| result.gain_db[&id]);
    assert!(gains.iter().all(|g| (g - 6.269).abs() < 0.01), "{gains:?}");
}

#[test]
fn a_loop_meets_its_peak_target_across_cuts() {
    let mut rig = Rig::new("Anna");
    let id = import_wave(&mut rig, |i| {
        0.5 * (TAU * 82.4 * f64::from(i) / SAMPLE_RATE).sin()
    });
    rig.edit(|e| {
        e.trim_right(&[(id, 3 * BEAT / 2)])?;
        e.trim_left(&[(id, BEAT)])?;
        e.loop_clips(&[id], Loop::Until(13 * BEAT / 4))
    })
    .unwrap();
    normalize(&mut rig, &[id], GainProcess::Individually);
    let level = true_peak(&bounce_now(&mut rig));
    assert!((level + 1.).abs() < 0.02, "{level}");
}

#[test]
fn a_reversed_hit_keeps_its_full_peak_at_a_split() {
    let mut rig = Rig::new("Anna");
    let left = import_wave(&mut rig, |i| match 47999 - i {
        23999 => -0.3,
        24000 | 24001 => 0.5,
        _ => 0.,
    });
    rig.edit(|e| e.set_region_reverse(&[left], true)).unwrap();
    let full = true_peak(&bounce_now(&mut rig));
    let right = rig.edit(|e| e.split_clips(&[left], BEAT)).unwrap()[0];
    let result = normalize(&mut rig, &[left, right], GainProcess::AllEqually);
    let hit = result.regions[&right];
    let level = true_peak(&bounce_now(&mut rig));
    assert!(full > hit.peak_dbfs + 1.);
    assert!((hit.true_peak_dbtp - full).abs() < 0.001, "{hit:?}, {full}");
    assert!((level + 1.).abs() < 0.02, "{level}");
}

#[test]
fn clicks_outside_a_slice_do_not_set_its_gain() {
    let mut rig = Rig::new("Anna");
    let id = import_wave(&mut rig, |i| match i {
        11999 | 36000 => 1.,
        20000 => 0.4,
        _ => 0.,
    });
    rig.edit(|e| {
        e.trim_right(&[(id, 3 * BEAT / 2)])?;
        e.trim_left(&[(id, BEAT / 2)])
    })
    .unwrap();
    let result = normalize(&mut rig, &[id], GainProcess::Individually);
    let gain = result.gain_db[&id];
    assert!((gain - 6.959).abs() < 0.001, "{gain}");
}

#[test]
fn region_export_and_in_place_bake_the_same_reversed_stretch_and_curve() {
    let mut rig = Rig::new("Anna");
    let (id, _) = import(&mut rig);
    rig.edit(|e| {
        e.set_region_reverse(&[id], true)?;
        e.set_region_stretch(&[id], 150.)?;
        e.set_fade_curve(&[id], false, -40)?;
        e.set_fade_length(&[id], false, 1500.)
    })
    .unwrap();
    let original = bounce_now(&mut rig);
    rig.take_finished();
    let folder = rig.folder().join("Exports");
    std::fs::create_dir(&folder).unwrap();
    let options = ExportOptions {
        format: Format::Float32.into(),
        ..Default::default()
    };
    rig.export_regions(&[id], &folder, options).unwrap();
    rig.until("region export", |s| s.jobs().is_empty());
    let file = rig.take_finished().remove(0).1.unwrap().files.remove(0);
    let exported = Sound::load(file, SAMPLE_RATE, |_| true).unwrap().samples;
    click_at(&exported, 36000);
    assert_eq!(exported.len(), original.len());
    assert!(difference(&original, &exported) < 1e-6);
    rig.bounce_in_place(BounceSource::Regions(vec![id]), InPlaceOptions::default())
        .unwrap();
    rig.until("bounce in place", |s| s.jobs().is_empty());
    let baked = rig.take_finished().remove(0).1.unwrap().regions[0];
    let clip = rig.project().clip(baked).unwrap();
    assert!(!clip.reverse && clip.stretch == 1. && clip.fade_out_ms == 0.);
    let after = bounce_now(&mut rig);
    assert!(difference(&original, &after) < 1e-5);
}

#[test]
fn normalization_skips_silence_and_does_not_overwrite_concurrent_gain() {
    let mut rig = Rig::new("Anna");
    let (id, _) = import(&mut rig);
    let tail = rig.edit(|e| e.split_clips(&[id], 7 * BEAT / 2)).unwrap()[0];
    rig.edit(|e| e.set_clip_gain(&[tail], 6.)).unwrap();
    let target = GainTarget {
        method: GainMethod::Loudness,
        process: GainProcess::Individually,
        level: -23.,
    };
    rig.normalize_regions(&[id, tail], target).unwrap();
    rig.until("loudness", |s| s.jobs().is_empty());
    let result = rig.take_levels().remove(0).1.unwrap();
    assert_eq!(result.skipped, [tail]);
    assert_eq!(rig.project().clip(tail).unwrap().gain_db, 6.);
    let gain = rig.project().clip(id).unwrap().gain_db;
    assert!((gain + result.regions[&id].loudness_lufs + 23.).abs() < 0.001);
    rig.normalize_regions(&[id], target).unwrap();
    rig.edit(|e| e.set_clip_gain(&[id], -7.)).unwrap();
    rig.until("concurrent gain", |s| s.jobs().is_empty());
    assert!(rig.take_levels().remove(0).1.is_err());
    assert_eq!(rig.project().clip(id).unwrap().gain_db, -7.);
}

#[test]
fn equal_loudness_gain_includes_a_short_non_silent_region() {
    for process in [GainProcess::PerTrackEqually, GainProcess::AllEqually] {
        let mut rig = Rig::new("Anna");
        let (id, _) = import(&mut rig);
        let rest = rig.edit(|e| e.split_clips(&[id], BEAT / 2)).unwrap()[0];
        let silence = rig.edit(|e| e.split_clips(&[rest], 7 * BEAT / 2)).unwrap()[0];
        rig.normalize_regions(
            &[id, rest, silence],
            GainTarget {
                process,
                method: GainMethod::Loudness,
                level: -14.,
            },
        )
        .unwrap();
        rig.until("loudness", |s| s.jobs().is_empty());
        let result = rig.take_levels().remove(0).1.unwrap();
        assert_eq!(result.skipped, [silence]);
        let gain = |id| rig.project().clip(id).unwrap().gain_db;
        assert_ne!(gain(rest), 0.);
        assert_eq!(gain(id), gain(rest));
    }
}

#[test]
fn stretch_limits_still_bounce_after_a_tempo_change() {
    for (percent, bpm, expected) in [(400., 90., 384000), (25., 150., 14400)] {
        let mut rig = Rig::new("Anna");
        let (id, _) = import(&mut rig);
        rig.edit(|e| {
            e.set_follow_tempo(&[id], true)?;
            e.set_region_stretch(&[id], percent)
        })
        .unwrap();
        tempo(&mut rig, bpm);
        let sound = bounce_now(&mut rig);
        click_at(&sound, expected);
    }
}

#[test]
fn separate_region_files_keep_both_crossfade_handles() {
    let mut rig = Rig::new("Anna");
    let (a, _) = import(&mut rig);
    let track = rig.project().clip(a).unwrap().track;
    let b = rig
        .edit(|e| {
            let b = e.copy_clips(
                &[moss_project_model::ClipTarget {
                    clip: a,
                    track,
                    start: 0,
                }],
                false,
            )?[0];
            e.trim_right(&[(a, 2 * BEAT)])?;
            e.trim_left(&[(b, BEAT)])?;
            e.move_clips(&[moss_project_model::ClipTarget {
                clip: b,
                track,
                start: 2 * BEAT,
            }])?;
            e.set_fade_length(&[a], false, 1000.)?;
            e.set_fade_type(&[a], moss_project_model::FadeType::EqP)?;
            Ok(b)
        })
        .unwrap();
    let original = bounce_now(&mut rig);
    rig.take_finished();
    let folder = rig.folder().join("Crossings");
    std::fs::create_dir(&folder).unwrap();
    rig.export_regions(
        &[a, b],
        &folder,
        ExportOptions {
            format: Format::Float32.into(),
            ..Default::default()
        },
    )
    .unwrap();
    rig.until("crossfade export", |s| s.jobs().is_empty());
    let files = rig.take_finished().remove(0).1.unwrap().files;
    let mut mixed = vec![0.; original.len()];
    for (path, (start, len)) in files.iter().zip([(0, 72000), (24000, 96000)]) {
        let sound = Sound::load(path, SAMPLE_RATE, |_| true).unwrap().samples;
        assert_eq!(sound.len(), 2 * len);
        for (out, x) in mixed[2 * start..].iter_mut().zip(sound.iter()) {
            *out += *x;
        }
    }
    assert!(difference(&mixed, &original) < 1e-6);
    rig.bounce_in_place(
        BounceSource::Regions(vec![a, b]),
        InPlaceOptions {
            files: crate::FilesPerBounce::Region,
            ..Default::default()
        },
    )
    .unwrap();
    rig.until("crossfade bounce", |s| s.jobs().is_empty());
    let ids = rig.take_finished().remove(0).1.unwrap().regions;
    assert_eq!(rig.project().clip(ids[1]).unwrap().start, BEAT);
    assert!(difference(&original, &bounce_now(&mut rig)) < 1e-5);
}

#[test]
fn nothing_from_a_crossing_plays_past_the_shorter_region() {
    let mut rig = Rig::new("Anna");
    let (a, _) = import(&mut rig);
    let track = rig.project().clip(a).unwrap().track;
    rig.edit(|e| {
        let b = e.copy_clips(
            &[moss_project_model::ClipTarget {
                clip: a,
                track,
                start: BEAT,
            }],
            false,
        )?[0];
        e.trim_right(&[(a, BEAT), (b, BEAT + BEAT / 2)])?;
        e.set_fade_length(&[a], false, 1000.)?;
        e.set_fade_type(&[a], moss_project_model::FadeType::X)
    })
    .unwrap();
    let sound = play(&mut rig);
    assert_eq!(peak(&sound[2 * 37000..]), 0.);
}

/// The chunk in which a loop says what it is, from the bytes of a file.
fn loop_chunk(path: &std::path::Path) -> Option<[u8; 24]> {
    let bytes = std::fs::read(path).unwrap();
    let mut at = 12;
    while at < bytes.len() {
        let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
        if &bytes[at..at + 4] == b"acid" {
            return Some(bytes[at + 8..at + 8 + size].try_into().unwrap());
        }
        at += 8 + size.next_multiple_of(2);
    }
    None
}

/// Whether it is a loop, how many beats it has, its time signature and its tempo.
fn loop_info(path: &std::path::Path) -> Option<(bool, u32, (u16, u16), f32)> {
    let chunk = loop_chunk(path)?;
    let half = |at: usize| u16::from_le_bytes([chunk[at], chunk[at + 1]]);
    let whole = |at: usize| u32::from_le_bytes(chunk[at..at + 4].try_into().unwrap());
    let is_loop = whole(0) & 1 == 0;
    let tempo = f32::from_bits(whole(20));
    Some((is_loop, whole(12), (half(18), half(16)), tempo))
}

struct Loops {
    rig: Rig,
    track: TrackId,
    clips: [ClipId; 2],
}

impl Loops {
    /// Two regions of two bars.
    fn new() -> Self {
        let mut rig = Rig::new("Anna");
        let (track, _) = rig.add_instrument("Keys");
        let clips = [(0, "Verse"), (2, "Chorus")].map(|(bar, name)| {
            let clip = rig.edit(|e| e.add_midi_clip(track, bar * BAR, 2 * BAR, name));
            clip.unwrap()
        });
        rig.until("the instrument", |s| s.jobs().is_empty());
        Self { rig, track, clips }
    }

    fn change_tempo(&mut self, tick: Ticks, bpm: f64) {
        let bpm = Bpm::new(bpm);
        (self.rig.edit(|e| e.add_tempo_point(tick, bpm))).unwrap();
    }

    /// Where the file is, and what Moss says.
    fn export(&mut self, options: ExportOptions) -> (PathBuf, String) {
        let folder = self.rig.folder().join("Exports");
        std::fs::create_dir_all(&folder).unwrap();
        let track = self.track;
        self.rig.export_tracks(&[track], &folder, options).unwrap();
        self.finish()
    }

    fn finish(&mut self) -> (PathBuf, String) {
        self.rig.until("the export", |s| s.jobs().is_empty());
        let (_, result) = self.rig.take_finished().pop().unwrap();
        let result = result.unwrap();
        (result.files[0].clone(), result.remarks.join(" "))
    }
}

fn with_tempo(end: Ticks) -> ExportOptions {
    ExportOptions {
        range: BounceRange::Ticks(0, end),
        include_tempo: true,
        ..Default::default()
    }
}

#[test]
fn an_exported_loop_says_its_tempo() {
    let mut song = Loops::new();
    tempo(&mut song.rig, 123.45);
    let (file, remarks) = song.export(with_tempo(2 * BAR));
    assert_eq!(loop_info(&file), Some((true, 8, (4, 4), 123.45)));
    assert_eq!(remarks, "There is no sound in “Keys.wav”.");
    let unasked = ExportOptions {
        include_tempo: false,
        ..with_tempo(2 * BAR)
    };
    assert_eq!(loop_info(&song.export(unasked).0), None);
    // Three quarter notes in a bar of 6/8. Beats are quarter notes, as in the tempo.
    let signature = TimeSignature::new(6, 8);
    (song.rig.edit(|e| e.set_signature(0, signature))).unwrap();
    let (file, _) = song.export(with_tempo(6 * BEAT));
    assert_eq!(loop_info(&file), Some((true, 6, (6, 8), 123.45)));
    let options = with_tempo(2 * BAR);
    let file = song.rig.folder().join("Mix.wav");
    song.rig.bounce_as(&file, options).unwrap();
    assert_eq!(song.finish().0, file);
    assert!(matches!(loop_info(&file), Some((_, 8, _, 123.45))));
}

#[test]
fn a_changing_tempo_is_said_and_not_written() {
    let mut song = Loops::new();
    song.change_tempo(2 * BAR, 140.0);
    // At the end of the range it does not count.
    let (file, remarks) = song.export(with_tempo(2 * BAR));
    assert_eq!(loop_info(&file), Some((true, 8, (4, 4), 120.0)));
    assert!(!remarks.contains("tempo"), "{remarks}");
    let (file, remarks) = song.export(with_tempo(2 * BAR + 1));
    assert_eq!(loop_info(&file), None);
    let said = "The tempo changes in “Keys 2.wav”, so the file has no tempo information.";
    assert!(remarks.contains(said), "{remarks}");
}

#[test]
fn regions_have_their_own_tempo() {
    let mut song = Loops::new();
    song.change_tempo(2 * BAR, 140.0);
    let folder = song.rig.folder().to_owned();
    let clips = song.clips;
    let options = with_tempo(4 * BAR);
    (song.rig.export_regions(&clips, &folder, options)).unwrap();
    song.finish();
    for (name, bpm) in [("Verse.wav", 120.0), ("Chorus.wav", 140.0)] {
        let info = loop_info(&folder.join(name));
        assert_eq!(info, Some((true, 8, (4, 4), bpm)), "{name}");
    }
    // Now it changes in both of them.
    for bar in [1, 3] {
        song.change_tempo(bar * BAR, 90.0);
    }
    (song.rig.export_regions(&clips, &folder, options)).unwrap();
    let (_, remarks) = song.finish();
    let said = "The tempo changes in 2 files, so they have no tempo information.";
    assert!(remarks.contains(said), "{remarks}");
}

/// Who takes it for a loop finds the tempo from its beats and its length.
#[test]
fn a_file_with_a_tail_or_half_a_beat_is_no_loop() {
    let mut song = Loops::new();
    tempo(&mut song.rig, 123.45);
    let (file, _) = song.export(with_tempo(2 * BAR + BEAT / 2));
    assert!(matches!(loop_info(&file), Some((false, _, (4, 4), 123.45))));
    let mut options = with_tempo(2 * BAR);
    options.format.rate = crate::FileRate::Hz44100;
    let (file, _) = song.export(options);
    assert_eq!(loop_info(&file), Some((true, 8, (4, 4), 123.45)));
    // Here the two roundings, to a frame of 48 kHz and to the next one of 44.1 kHz, make the file
    // 1.38 frames too long.
    tempo(&mut song.rig, 185.0);
    let (file, _) = song.export(options);
    assert_eq!(loop_info(&file), Some((true, 8, (4, 4), 185.0)));
}
