//! Follow Tempo through the offline engine and through a bounce.

use moss_media::Sound;
use moss_model::{Bpm, ClipId, UndoScope};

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
