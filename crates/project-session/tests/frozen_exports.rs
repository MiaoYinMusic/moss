//! Every kind of export and bounce of a song with a frozen track sounds as without the
//! freeze, also while its plug-ins come back or if they are not there any more.

#[path = "support/freezing.rs"]
mod freezing;
mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use freezing::*;
use moss_media_files::write_wav;
use moss_project_model::{
    ClipId, Loop, NewTake, NewTakes, Plugin, StackKind, TrackId, TrackKind, UndoScope,
};
use moss_project_session::{
    BounceRange, BounceSource, Destination, Effect, ExportOptions, Format, FreezeState, GainMethod,
    GainProcess, GainTarget, InPlaceOptions, JobId, Normalize, RegionSound, RenderOptions,
    SAMPLE_RATE, SampleTarget, Session, SliceAt, SlotStatus, SourceAction,
};
use support::{Rig, difference, effect, instrument, peak};

// ---- every kind ---------------------------------------------------------------------

struct Song {
    /// To be frozen. Plays in the first and the third bar.
    bass: TrackId,
    regions: Vec<ClipId>,
    /// Plays longer, and through an effect that listens to the bass.
    keys: TrackId,
    /// Gets both.
    hall: TrackId,
}

fn song(rig: &mut Rig) -> Song {
    let (bass, organ) = bass(rig);
    play_notes(rig, bass, 2 * BAR, BAR);
    turn(rig, organ, 77);
    let gain = rig.insert_plugin(bass, effect(), None).unwrap();
    wait_for(rig, gain);
    turn(rig, gain, 100);

    let (keys, organ) = rig.add_instrument("Keys");
    play_notes(rig, keys, BAR / 2, BAR);
    play_notes(rig, keys, 5 * BAR / 2, 2 * BAR);
    wait_for(rig, organ);
    let duck = rig.insert_plugin(keys, effect(), None).unwrap();
    wait_for(rig, duck);
    rig.edit(|e| e.set_side_chain(&[duck], Some(bass))).unwrap();
    until_all_play(rig, keys);

    let (send, hall) = rig.edit(|e| e.add_send_to_new_bus(bass, "Hall")).unwrap();
    rig.edit(|e| {
        e.set_send_level(send, -6.)?;
        let send = e.add_send(keys, hall)?;
        e.set_send_level(send, -9.)?;
        e.set_volume(bass, -3.)?;
        e.set_pan(bass, 0.4)
    })
    .unwrap();
    rig.insert_effect(hall, Effect::Delay, None).unwrap();
    let clips = rig.project().clips_on(bass).map(|clip| clip.id);
    Song {
        bass,
        regions: clips.collect(),
        keys,
        hall,
    }
}

/// The same, but a kick holds the bass open, so there is a chain of three.
fn steered_song(rig: &mut Rig) -> Song {
    let song = song(rig);
    let (kick, organ) = rig.add_instrument("Kick");
    for bar in 0..5 {
        play_notes(rig, kick, bar * BAR, BAR);
    }
    wait_for(rig, organ);
    // Its sound is soft for a gain.
    let boost = rig.insert_effect(kick, Effect::Gain, None).unwrap();
    let duck = rig.insert_plugin(song.bass, effect(), None).unwrap();
    wait_for(rig, duck);
    rig.edit(|e| {
        e.turn_knobs(boost, &[(0, Some(24.))])?;
        e.set_side_chain(&[duck], Some(kick))?;
        e.set_output(&[kick], None)
    })
    .unwrap();
    until_all_play(rig, song.bass);
    song
}

/// As the tracks play in the mix, with what rings on.
fn whole(range: BounceRange) -> ExportOptions {
    ExportOptions {
        range,
        format: Format::Float32.into(),
        render: RenderOptions {
            include_tail: true,
            include_volume_pan: true,
            ..RenderOptions::default()
        },
        ..ExportOptions::default()
    }
}

/// What each of them makes, and how many plug-ins it has loaded for that.
fn order_all(rig: &mut Rig, song: &Song) -> Vec<(&'static str, bool, Vec<Vec<f32>>, usize)> {
    type Order = fn(&mut Rig, &Song) -> JobId;
    const PART: BounceRange = BounceRange::Ticks(BAR / 4, 3 * BAR / 4);
    fn mix(rig: &mut Rig, range: BounceRange) -> JobId {
        let path = rig.folder().join("mix.wav");
        rig.bounce(&path, range, Format::Float32).unwrap()
    }
    fn tracks(rig: &mut Rig, song: &Song, options: ExportOptions) -> JobId {
        let folder = rig.folder().to_owned();
        let tracks = [song.bass, song.keys, song.hall];
        rig.export_tracks(&tracks, &folder, options).unwrap()
    }
    // With whether the bass can come from its file. One that is cut would lack the end of
    // the last sounds, and it has the effects in it.
    let kinds: [(&str, bool, Order); 11] = [
        ("the song", true, |rig, _| mix(rig, BounceRange::Song)),
        ("the end of the song", true, |rig, song| {
            let end = rig.project().clips_on(song.keys).map(|clip| clip.end());
            let range = BounceRange::Ticks(BAR, end.max().unwrap());
            mix(rig, range)
        }),
        ("a part of the song", false, |rig, _| mix(rig, PART)),
        ("tracks", true, |rig, song| {
            tracks(rig, song, whole(BounceRange::Song))
        }),
        ("tracks in front of their faders", true, |rig, song| {
            let mut options = whole(BounceRange::Song);
            options.render = RenderOptions::default();
            tracks(rig, song, options)
        }),
        ("a part of the tracks", false, |rig, song| {
            tracks(rig, song, whole(PART))
        }),
        ("tracks without effects", false, |rig, song| {
            let mut options = whole(BounceRange::Song);
            options.render.bypass_effects = true;
            tracks(rig, song, options)
        }),
        ("normalized tracks", true, |rig, song| {
            let mut options = whole(BounceRange::Song);
            options.render.normalize = Normalize::On;
            tracks(rig, song, options)
        }),
        ("a track alone", true, |rig, song| {
            let folder = rig.folder().to_owned();
            let options = whole(BounceRange::Song);
            rig.export_tracks(&[song.bass], &folder, options).unwrap()
        }),
        ("a region", false, |rig, song| {
            let folder = rig.folder().to_owned();
            let options = whole(BounceRange::Song);
            rig.export_regions(&song.regions[..1], &folder, options)
                .unwrap()
        }),
        ("regions", false, |rig, song| {
            let folder = rig.folder().to_owned();
            let options = whole(BounceRange::Song);
            rig.export_regions(&song.regions, &folder, options).unwrap()
        }),
    ];
    let mut all = Vec::new();
    for (what, from_file, order) in kinds {
        let loads = rig.plugins.loads.get();
        let job = order(rig, song);
        let files = finish(rig, job).unwrap().files;
        let mut sounds: Vec<_> = files.iter().map(|file| read(file)).collect();
        if what == "normalized tracks" {
            // Back to about the level of the others, without rounding.
            let samples = sounds.iter_mut().flatten();
            samples.for_each(|sample| *sample /= 16.);
        }
        all.push((what, from_file, sounds, rig.plugins.loads.get() - loads));
    }
    all
}

#[test]
fn every_export_with_a_frozen_track_sounds_as_without() {
    let mut rig = Rig::new("Anna");
    let song = song(&mut rig);
    compare_all(rig, &song);
}

#[test]
fn every_export_with_a_steered_frozen_track_sounds_as_without() {
    let mut rig = Rig::new("Anna");
    let song = steered_song(&mut rig);
    compare_all(rig, &song);
}

fn compare_all(mut rig: Rig, song: &Song) {
    let live = order_all(&mut rig, song);
    freeze(&mut rig, song.bass).unwrap();
    let notices = rig.notices().len();
    let frozen = order_all(&mut rig, song);
    for ((what, from_file, live, loads), (.., files, fewer)) in live.iter().zip(&frozen) {
        assert_eq!(live.len(), files.len(), "{what}");
        for (number, (live, file)) in live.iter().zip(files).enumerate() {
            let what = format!("{what}, file {}", number + 1);
            assert_same(&what, live, file);
            assert_eq!(live.len(), file.len(), "{what}");
        }
        assert_eq!(*from_file, fewer < loads, "{what}: {fewer} of {loads}");
    }
    let remarks = rig.notices()[notices..].join(" ");
    assert!(!remarks.contains("ithout"), "{remarks}");
    assert_eq!(rig.freeze_state(song.bass), FreezeState::Frozen);
}

/// The bass only steers another track, which rings on longer than the bass is rendered.
#[test]
fn a_frozen_track_steers_the_tail_of_another() {
    let mut rig = Rig::new("Anna");
    let (track, _) = bass(&mut rig);
    rig.insert_effect(track, Effect::Delay, None).unwrap();
    let (keys, organ) = rig.add_instrument("Keys");
    play_notes(&mut rig, keys, 0, BAR);
    wait_for(&mut rig, organ);
    rig.insert_effect(keys, Effect::Delay, None).unwrap();
    let duck = rig.insert_plugin(keys, effect(), None).unwrap();
    wait_for(&mut rig, duck);
    rig.edit(|e| e.set_side_chain(&[duck], Some(track)))
        .unwrap();
    let mut export = || {
        let folder = rig.folder().to_owned();
        let job = rig.export_tracks(&[keys], &folder, whole(BounceRange::Song));
        let sound = read(&finish(&mut rig, job.unwrap()).unwrap().files[0]);
        if rig.freeze_state(track) == FreezeState::Live {
            freeze(&mut rig, track).unwrap();
        }
        sound
    };
    let (live, frozen) = (export(), export());
    assert!(peak(&live[BAR_SAMPLES + 9_600..]) > 5e-4);
    assert_same("the keys", &live, &frozen);
}

/// The strips of a song as a meter gets them.
fn measure(rig: &mut Rig, tracks: &[TrackId]) -> Vec<Vec<f32>> {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let all = heard.clone();
    let job = rig.render_measurements(tracks, BounceRange::Song, move |_, _| {
        let all = all.clone();
        Ok(Some(
            move |samples: &[f32], _: usize, _: &dyn Fn(f32) -> bool| {
                all.lock().unwrap().push(samples.to_vec());
                Ok(())
            },
        ))
    });
    let result = finish(rig, job.unwrap()).unwrap();
    assert!(result.track_remarks.is_empty(), "{result:?}");
    std::mem::take(&mut *heard.lock().unwrap())
}

#[test]
fn a_meter_measures_a_frozen_track_as_without_the_freeze() {
    for song in [song, steered_song] {
        compare_meters(song);
    }
}

fn compare_meters(song: fn(&mut Rig) -> Song) {
    let mut rig = Rig::new("Anna");
    let song = song(&mut rig);
    let band = rig.create_track_stack(&[song.bass, song.keys], StackKind::Folder, "Band", None);
    let tracks = [song.bass, song.keys, band.unwrap(), TrackId::OUTPUT];
    let live = measure(&mut rig, &tracks);
    freeze(&mut rig, song.bass).unwrap();
    let frozen = measure(&mut rig, &tracks);
    assert_eq!(live.len(), tracks.len());
    for (number, (live, frozen)) in live.iter().zip(&frozen).enumerate() {
        assert_same(&format!("strip {number}"), live, frozen);
    }
}

/// A file contains all of a tail. In the mix it can be over sooner.
#[test]
fn a_tail_that_nobody_hears_does_not_make_a_bounce_longer() {
    type Move = fn(&mut Rig, TrackId);
    let moves: [(&str, Move); 3] = [
        ("mute", |rig, bass| {
            rig.edit(|e| e.mute_tracks(&[bass], true)).unwrap()
        }),
        ("a low fader", |rig, bass| {
            rig.edit(|e| e.set_volume(bass, -40.)).unwrap()
        }),
        ("a fade-out", |rig, _| {
            use moss_project_model::{Automated::Volume, Bend, MIN_VOLUME_DB};
            let line = |tick, value| (tick, value, Bend::STRAIGHT);
            let points = [line(BAR / 2, 0.), line(BAR - 1, MIN_VOLUME_DB)];
            let edit = |e: &mut moss_project_model::Editor| {
                e.write_lines(Volume(TrackId::OUTPUT), BAR / 2..BAR, &points, 0., true)
            };
            rig.edit(edit).unwrap()
        }),
    ];
    for (what, act) in moves {
        let mut rig = Rig::new("Anna");
        let (track, _) = bass(&mut rig);
        rig.insert_effect(track, Effect::Delay, None).unwrap();
        let (keys, organ) = rig.add_instrument("Keys");
        play_notes(&mut rig, keys, 0, BAR);
        wait_for(&mut rig, organ);
        let open = bounce(&mut rig);
        act(&mut rig, track);
        let live = bounce(&mut rig);
        assert!(live.len() < open.len(), "{what}");
        freeze(&mut rig, track).unwrap();
        let frozen = bounce(&mut rig);
        assert_same(what, &live, &frozen);
        assert_eq!(live.len(), frozen.len(), "{what}");
    }
}

// ---- while its plug-ins come back, and without them ---------------------------------

/// A bounce takes the sound with it.
#[test]
fn a_bounce_sounds_as_when_it_was_ordered() {
    let mut rig = Rig::new("Anna");
    let (track, _) = frozen_bass(&mut rig);
    let before = bounce(&mut rig);
    rig.plugins.is_slow.set(true);
    let path = rig.folder().join("later.wav");
    let job = rig.bounce(&path, BounceRange::Song, Format::Float32);
    let job = job.unwrap();
    rig.unfreeze_track(track).unwrap();
    rig.tick();
    let clips: Vec<_> = rig.project().clips_on(track).map(|clip| clip.id).collect();
    rig.edit(|e| e.mute_clips(&clips, true)).unwrap();
    rig.tick();
    rig.plugins.is_slow.set(false);
    finish(&mut rig, job).unwrap();
    assert_eq!(difference(&before, &read(&path)), 0.0);
}

/// Another render of the same track can be another performance.
#[test]
fn a_bounce_has_the_file_from_when_it_was_ordered() {
    let mut rig = Rig::new("Anna");
    let (track, _) = frozen_bass(&mut rig);
    let file = file_of(&rig, track);
    let quiet: Vec<_> = read(&file).iter().map(|sample| 0.5 * sample).collect();
    std::fs::remove_file(&file).unwrap();
    write_wav(&file, &quiet, SAMPLE_RATE, 2, Format::Float32).unwrap();
    rig.open();
    rig.until("the file is there", |rig| rig.jobs().is_empty());
    let before = bounce(&mut rig);

    rig.unfreeze_track(track).unwrap();
    let new = rig.freeze_track(track).unwrap();
    let after = bounce(&mut rig);
    rig.take_finished_job(new).unwrap().unwrap();
    assert_same("the bounce", &before, &after);
}

#[test]
fn a_bounce_while_the_plug_ins_come_back_has_the_track() {
    let mut rig = Rig::new("Anna");
    let (track, _) = frozen_bass(&mut rig);
    let before = bounce(&mut rig);
    rig.plugins.is_slow.set(true);
    rig.unfreeze_track(track).unwrap();
    for _ in 0..5 {
        rig.tick();
    }
    let path = rig.folder().join("later.wav");
    let job = rig.bounce(&path, BounceRange::Song, Format::Float32);
    // It does not matter whether they start.
    rig.plugins.is_broken.set(true);
    rig.plugins.is_slow.set(false);
    finish(&mut rig, job.unwrap()).unwrap();
    assert_eq!(difference(&before, &read(&path)), 0.0);
}

/// Then the file is no use any more.
#[test]
fn a_bounce_after_a_change_waits_for_the_plug_ins() {
    let mut rig = Rig::new("Anna");
    let (track, _) = frozen_bass(&mut rig);
    rig.plugins.is_slow.set(true);
    tempo(&mut rig, 90.);
    rig.tick();
    let path = rig.folder().join("later.wav");
    let job = rig.bounce(&path, BounceRange::Song, Format::Float32);
    for _ in 0..5 {
        rig.tick();
    }
    rig.plugins.is_slow.set(false);
    finish(&mut rig, job.unwrap()).unwrap();
    until_all_play(&mut rig, track);
    let after = bounce(&mut rig);
    assert!(peak(&after) > 0.02);
    assert_eq!(difference(&after, &read(&path)), 0.0);
}

#[test]
fn a_frozen_track_without_its_plug_ins_is_in_every_bounce() {
    without_plug_ins(&[instrument(), effect()]);
}

#[test]
fn a_frozen_track_without_its_effect_is_in_every_bounce() {
    without_plug_ins(&[effect()]);
}

fn without_plug_ins(plugins: &[Plugin]) {
    let mut rig = Rig::new("Anna");
    let (track, _) = frozen_bass(&mut rig);
    let whole_song = bounce(&mut rig);
    for plugin in plugins {
        rig.plugins.uninstall(plugin);
    }
    rig.close();
    rig.open();
    // Its file is still being read.
    assert_eq!(difference(&whole_song, &bounce(&mut rig)), 0.0);
    is_up_to_date(&rig, track);
    let missing = rig.unavailable_for_render(None, BounceRange::Song, None);
    assert!(missing.unwrap().is_empty());

    let path = rig.folder().join("part.wav");
    let part = BounceRange::Ticks(BAR / 4, 3 * BAR / 4);
    let job = rig.bounce(&path, part, Format::Float32).unwrap();
    finish(&mut rig, job).unwrap();
    let there = &whole_song[BAR_SAMPLES / 4..3 * BAR_SAMPLES / 4];
    let sound = read(&path);
    // Behind the short fade at the start.
    let from = 2_000;
    assert_eq!(difference(&sound[from..there.len()], &there[from..]), 0.0);
    let notices = rig.notices().join(" ");
    assert!(!notices.contains("ithout"), "{notices}");
    assert!(!notices.contains("missing"), "{notices}");
    assert_eq!(rig.freeze_state(track), FreezeState::Frozen);
}

#[test]
fn a_frozen_track_without_its_recording_is_in_every_bounce() {
    let mut rig = Rig::new("Anna");
    let (track, file) = sing(&mut rig);
    freeze(&mut rig, track).unwrap();
    let whole_song = bounce(&mut rig);
    rig.close();
    std::fs::remove_file(rig.song().join(format!("files/{file}.wav"))).unwrap();
    rig.open();
    assert_eq!(difference(&whole_song, &bounce(&mut rig)), 0.0);
    let missing = rig.unavailable_for_render(None, BounceRange::Song, None);
    assert!(missing.unwrap().is_empty());
    let notices = rig.notices().join(" ");
    assert!(!notices.contains("missing"), "{notices}");
    is_up_to_date(&rig, track);
}

/// It is in the file already, so nobody needs it for that track, nor for a bus behind it.
#[test]
fn a_recording_that_steered_a_frozen_track_may_be_gone() {
    let mut rig = Rig::new("Anna");
    let (voice, file) = sing(&mut rig);
    let (track, _) = bass(&mut rig);
    let duck = rig.insert_plugin(track, effect(), None).unwrap();
    wait_for(&mut rig, duck);
    let band = rig.edit(|e| {
        e.set_side_chain(&[duck], Some(voice))?;
        e.set_output(&[voice], None)?;
        let band = e.add_track(TrackKind::Bus, "Band", None)?;
        e.set_output(&[track], band)?;
        Ok(band)
    });
    let tracks = [track, band.unwrap()];
    until_all_play(&mut rig, track);
    freeze(&mut rig, track).unwrap();
    let export = |rig: &mut Rig| {
        let folder = rig.folder().to_owned();
        let job = rig.export_tracks(&tracks, &folder, whole(BounceRange::Song));
        let files = finish(rig, job.unwrap()).unwrap().files;
        [read(&files[0]), read(&files[1])]
    };
    let before = export(&mut rig);
    assert!(peak(&before[0]) > 1e-3 && peak(&before[1]) > 1e-3);
    rig.close();
    std::fs::remove_file(rig.song().join(format!("files/{file}.wav"))).unwrap();
    rig.open();
    assert_eq!(before, export(&mut rig));
    let notices = rig.notices().join(" ");
    assert!(!notices.contains("missing"), "{notices}");
}

/// As the regions show it.
#[track_caller]
fn is_up_to_date(rig: &Rig, track: TrackId) {
    let clip = rig.project().clips_on(track).next().unwrap().id;
    assert_eq!(rig.region_sound(clip), Some(RegionSound::UpToDate));
}

/// The file fits again, but nobody has frozen over the armed track yet, and its instrument
/// has just been turned.
#[test]
fn a_bounce_has_the_last_turn_of_a_knob() {
    let mut rig = Rig::new("Anna");
    let (track, organ) = bass(&mut rig);
    turn(&mut rig, organ, 77);
    freeze(&mut rig, track).unwrap();
    until_unloaded(&mut rig);
    tempo(&mut rig, 90.);
    until_all_play(&mut rig, track);
    rig.arm_track(track, true);
    rig.undo(UndoScope::Edits).unwrap();
    // The file fits again, and is in memory.
    rig.play_for(Duration::from_millis(300));
    assert!(rig.jobs().is_empty());
    assert_eq!(rig.slot_state(organ).status, SlotStatus::Ready);
    let state = |rig: &Session| rig.project().slot(organ).unwrap().state;
    let before = state(&rig);
    rig.plugin().turn_knob(200);
    rig.tick();
    assert_eq!(state(&rig), before);
    let now = bounce(&mut rig);
    rig.until("the knob is saved", |rig| state(rig) != before);
    assert_eq!(difference(&bounce(&mut rig), &now), 0.0);
}

// ---- what would change its regions --------------------------------------------------

#[test]
fn a_frozen_track_is_bounced_in_place_if_its_regions_stay() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    let clips: Vec<_> = rig.project().clips_on(track).map(|clip| clip.id).collect();
    let (keys, organ) = rig.add_instrument("Keys");
    play_notes(&mut rig, keys, 0, BAR);
    wait_for(&mut rig, organ);
    let sum = rig.create_track_stack(&[track, keys], StackKind::Summing, "Band", None);
    let sum = sum.unwrap();
    let options = |destination, source| InPlaceOptions {
        destination,
        source,
        ..InPlaceOptions::default()
    };
    let sources = [
        BounceSource::Tracks(vec![track]),
        BounceSource::Regions(clips),
        BounceSource::Tracks(vec![sum]),
    ];
    let steps = rig.history().len();
    for source in &sources {
        for (destination, action) in [
            (Destination::NewTrack, SourceAction::Mute),
            (Destination::NewTrack, SourceAction::Delete),
            (Destination::Replace, SourceAction::Leave),
        ] {
            let job = rig.bounce_in_place(source.clone(), options(destination, action));
            assert_frozen(job.map(drop), "Bass");
        }
    }
    assert!(rig.bounce_jobs().next().is_none());
    assert_eq!(rig.history().len(), steps);

    for source in &sources[..2] {
        let options = options(Destination::NewTrack, SourceAction::Leave);
        let job = rig.bounce_in_place(source.clone(), options).unwrap();
        let new = finish(&mut rig, job).unwrap().tracks[0];
        let clip = rig.project().clips_on(new).next().unwrap().id;
        rig.until("the new file is in memory", |rig| {
            rig.region_sound(clip) == Some(RegionSound::UpToDate)
        });
        assert_eq!(rig.freeze_state(track), FreezeState::Frozen);
        rig.solo_tracks(&[new], true);
        assert_same("the new track", &heard, &listen(&mut rig, 2));
        rig.solo_tracks(&[new], false);
    }
}

#[test]
fn regions_of_a_frozen_track_are_neither_joined_nor_changed() {
    let mut rig = Rig::new("Anna");
    let (line, _) = bass(&mut rig);
    play_notes(&mut rig, line, BAR, BAR);
    let last = rig.project().clips_on(line).find(|clip| clip.start == BAR);
    let last = last.unwrap().id;
    rig.edit(|e| e.loop_clips(&[last], Loop::Until(3 * BAR)))
        .unwrap();
    let (voice, file) = sing(&mut rig);
    let clip = rig.project().clips_on(voice).next().unwrap().id;
    rig.edit(|e| e.split_clips(&[clip], BAR / 2)).unwrap();
    let takes = NewTakes {
        file,
        frames: BAR_SAMPLES as u64 / 2,
        bpm: rig.project().bpm(),
        takes: [0., BAR_SAMPLES as f64 / 4.]
            .map(|frame| NewTake {
                start: 2 * BAR,
                end: 5 * BAR / 2,
                frame,
            })
            .into(),
    };
    let folder = rig.edit(|e| e.record_takes(voice, &takes, "Take")).unwrap()[0];
    freeze(&mut rig, line).unwrap();
    freeze(&mut rig, voice).unwrap();
    let steps = rig.history().len();
    let on = |rig: &Rig, track| {
        let clips = rig.project().clips_on(track).map(|clip| clip.id);
        let clips = clips.filter(|clip| *clip != folder);
        clips.collect::<Vec<_>>()
    };
    let (notes, parts) = (on(&rig, line), on(&rig, voice));
    assert_eq!((notes.len(), parts.len()), (2, 2));
    assert_frozen(rig.join_regions(&notes, None).map(drop), "Bass");
    assert_frozen(rig.join_regions(&[last], None).map(drop), "Bass");
    assert_frozen(rig.join_regions(&parts, None).map(drop), "Voice");
    assert_frozen(rig.flatten_and_merge(&[folder], None).map(drop), "Voice");
    let target = GainTarget {
        process: GainProcess::Individually,
        method: GainMethod::Peak,
        level: -1.,
    };
    assert_frozen(rig.normalize_regions(&parts, target).map(drop), "Voice");
    // Its region would be muted for the new one. A copy into another Sampler changes nothing.
    assert_frozen(rig.slice_region(parts[0], SliceAt::Hits).map(drop), "Voice");
    let into_bass = rig.add_zone_from_region(SampleTarget::Track(line), parts[0]);
    assert_frozen(into_bass.map(drop), "Bass");
    assert!(rig.jobs().is_empty());
    assert_eq!(rig.history().len(), steps);

    let copy = rig
        .add_zone_from_region(SampleTarget::New, parts[0])
        .unwrap();
    finish(&mut rig, copy).unwrap();
    assert_eq!(rig.freeze_state(voice), FreezeState::Frozen);

    rig.unfreeze_track(line).unwrap();
    rig.join_regions(&notes, None).unwrap();
    assert_eq!(on(&rig, line).len(), 1);
}
