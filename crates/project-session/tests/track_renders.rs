//! Two people put their own plug-ins on the same tracks. Both hear everything,
//! although each of them has only half of it.

#[path = "track_renders/random_freezes.rs"]
mod random_freezes;
#[path = "track_renders/random_joins.rs"]
mod random_joins;
mod support;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use moss_media_files::{Sound, Store, write_wav};
use moss_project_model::{
    Automated, Bend, Bpm, Clip, ClipId, ClipTarget, FileHash, NewNote, NewRecording, Plugin,
    PluginFormat, Point, Project, SlotId, TICKS_PER_QUARTER as BEAT, Ticks, TrackId, TrackKind,
};
use moss_project_session::{
    BounceRange, BounceResult, BounceSource, Destination, Effect, EqBand, ExportOptions, FileState,
    FilesPerBounce, Format, InPlaceOptions, JobId, JobKind, Joined, Late, LevelMeter, NameTemplate,
    Normalize, RegionSound, Session, SharingStatus, SlotStatus, SourceAction,
};
use support::{Rig, difference, effect, instrument, peak, until};

const BAR: Ticks = 4 * BEAT;

// ---- helpers ------------------------------------------------------------------

/// Only Ben has it.
fn bens_effect() -> Plugin {
    Plugin {
        format: moss_project_model::PluginFormat::Vst3,
        id: String::new(),
        class_id: [4; 16],
        name: "Ben's Gain".into(),
        ..effect()
    }
}

/// Higher and higher for this many bars at 120 BPM, so that no moment sounds like
/// another one, and the two sides are different.
fn sing(rig: &mut Rig, bars: u64) -> (TrackId, ClipId) {
    sing_frames(rig, bars * 96_000)
}

fn sing_frames(rig: &mut Rig, frames: u64) -> (TrackId, ClipId) {
    let samples = (0..frames).flat_map(|frame| {
        let time = frame as f64 / 48_000.0;
        let turns = 220.0 * time + 10.0 * time * time;
        let wave = (turns.fract() * std::f64::consts::TAU).sin() as f32;
        [0.4 * wave, 0.2 * wave]
    });
    let path = rig.folder().join("voice.wav");
    let samples: Vec<_> = samples.collect();
    write_wav(&path, &samples, 48_000.0, 2, Format::Float32).unwrap();
    let store = Store::open(rig.song().join("files")).unwrap();
    let file = FileHash(store.put_file(&path).unwrap().0);
    let recording = NewRecording {
        file,
        frames,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    let added = rig.edit(|editor| {
        editor.group("Record", |editor| {
            let track = editor.add_track(TrackKind::Audio, "Voice", None)?;
            let clip = editor.add_recording(track, recording, 0, 0, "Voice")?;
            Ok((track, clip))
        })
    });
    rig.until("the voice is there", |session| {
        session.file_state(file) == FileState::Ready
    });
    added.unwrap()
}

fn play_notes(rig: &mut Rig, track: TrackId, start: Ticks, keys: &[u8]) -> ClipId {
    let notes = keys.iter().zip(0..).map(|(key, beat)| NewNote {
        hold: Default::default(),
        start: beat * BEAT,
        length: BEAT / 2,
        key: *key,
        velocity: 100,
    });
    let notes: Vec<_> = notes.collect();
    let added = rig.edit(|editor| {
        editor.group("New Region", |editor| {
            let clip = editor.add_midi_clip(track, start, BAR, "Line")?;
            let source = editor.project().clip(clip).unwrap().source;
            editor.add_notes(source, &notes)?;
            Ok(clip)
        })
    });
    added.unwrap()
}

/// Puts an effect on a track, and turns its knob.
fn add_effect(rig: &mut Rig, track: TrackId, plugin: Plugin, knob: u8) -> SlotId {
    let slot = rig.insert_plugin(track, plugin, None).unwrap();
    rig.until("the effect is ready", |rig| {
        rig.slot_state(slot).status == SlotStatus::Ready
    });
    if knob > 0 {
        turn(rig, slot, knob);
    }
    slot
}

/// The newest plug-in is the one in this slot.
fn turn(rig: &mut Rig, slot: SlotId, knob: u8) {
    let before = rig.project().slot(slot).unwrap().state;
    rig.plugin().turn_knob(knob);
    rig.until("the settings are in the project", |rig| {
        rig.project().slot(slot).unwrap().state != before
    });
}

/// Anna shares, and Ben joins. She has only `effect`, and he has only
/// `bens_effect`. Both have no instrument of the other.
fn share(anna: &mut Rig) -> Rig {
    anna.plugins.uninstall(&bens_effect());
    anna.share().unwrap();
    anna.until("Anna can copy the invitation", |anna| {
        anna.sharing().status == SharingStatus::Connected && anna.sharing().unsent == 0
    });
    let mut ben = Rig::without_project("Ben");
    ben.plugins.uninstall(&instrument());
    ben.plugins.uninstall(&effect());
    ben.join(&anna.sharing().invite.clone().unwrap());
    ben
}

fn in_order(project: &Project, track: TrackId) -> Vec<ClipId> {
    let mut clips: Vec<_> = project.clips_on(track).collect();
    clips.sort_by_key(|clip| clip.start);
    clips.into_iter().map(|clip| clip.id).collect()
}

fn to(clip: ClipId, track: TrackId, start: Ticks) -> ClipTarget {
    ClipTarget { clip, track, start }
}

fn have_the_same(a: &Session, b: &Session) -> bool {
    let is_done = |session: &Session| {
        session.sharing().status == SharingStatus::Connected && session.sharing().unsent == 0
    };
    is_done(a) && is_done(b) && a.editor().document() == b.editor().document()
}

#[track_caller]
fn agree(a: &mut Rig, b: &mut Rig) {
    let same = |rigs: &mut [&mut Rig; 2]| have_the_same(rigs[0], rigs[1]);
    until([a, b], "both have the same project", same);
    for _ in 0..3 {
        a.tick();
        b.tick();
    }
    // A new plug-in can have told meanwhile how it has started.
    until([a, b], "both have the same project", same);
    assert_eq!(a.project(), b.project());
}

fn is_complete(session: &Session) -> bool {
    let mut clips = session.project().clips();
    session.jobs().is_empty()
        && clips.all(|clip| session.region_sound(clip.id) == Some(RegionSound::UpToDate))
}

fn bounce(rig: &mut Rig) -> Vec<f32> {
    bounce_with(rig, None)
}

/// While the sound of somebody else is on its way: the bounce is refused, unless the
/// user wants to have what is heard now.
#[track_caller]
fn bounce_early(rig: &mut Rig) -> Vec<f32> {
    let path = rig.folder().join("Early.wav");
    let job = rig.bounce(&path, BounceRange::Song, Format::Float32);
    rig.until("the bounce was refused", |s| {
        s.bounce_jobs().next().is_none()
    });
    let why = rig.take_finished_job(job.unwrap()).unwrap().unwrap_err();
    assert!(why.contains("on its way"), "{why}");
    assert!(!path.exists());
    bounce_with(rig, Some(Late::GoOn))
}

fn bounce_with(rig: &mut Rig, late: Option<Late>) -> Vec<f32> {
    let path = rig.folder().join("Bounce.wav");
    // A bounce that fails must not look like the last one.
    let _ = std::fs::remove_file(&path);
    let job = rig
        .bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    if let Some(late) = late {
        rig.set_late(job, late);
    }
    rig.until("the bounce is done", |session| {
        !(session.jobs().iter()).any(|job| job.kind == JobKind::Bouncing)
    });
    read(&path)
}

fn read(path: &Path) -> Vec<f32> {
    let sound = Sound::load(path, 48_000.0, |_| true).unwrap();
    sound.samples.to_vec()
}

#[track_caller]
fn assert_same_sound(a: &[f32], b: &[f32]) {
    let length = a.len().min(b.len());
    // Files have 24 bits.
    let most = difference(&a[..length], &b[..length]);
    if most > 1e-5 {
        let first = (0..length).find(|i| (a[*i] - b[*i]).abs() > 1e-5).unwrap();
        panic!(
            "they differ by {most}, first in frame {}: {} and {}",
            first / 2,
            a[first],
            b[first]
        );
    }
    let rest = peak(&a[length..]).max(peak(&b[length..]));
    assert!(rest < 1e-3, "one of them goes on: {rest}");
}

/// The same up to the end of the region. There the Sampler fades for 5 ms, so that no cut clicks.
#[track_caller]
fn assert_same_slices(region: &[f32], slices: &[f32]) {
    let (heard, fade) = slices.split_at(region.len().min(slices.len()));
    assert_same_sound(region, heard);
    let rest = peak(&fade[fade.len().min(2 * 250)..]);
    assert!(rest < 1e-3, "the slices go on: {rest}");
}

/// Waits until everything has been printed, and returns what both hear.
#[track_caller]
fn hear_the_same(a: &mut Rig, b: &mut Rig) -> Vec<f32> {
    until([a, b], "both hear everything", |[a, b]| {
        have_the_same(a, b) && is_complete(a) && is_complete(b)
    });
    let (first, second) = (bounce(a), bounce(b));
    assert_same_sound(&first, &second);
    first
}

/// The loudest sample from one beat to another, at 120 BPM.
fn loudness(sound: &[f32], from: usize, to: usize) -> f32 {
    peak(&sound[from * 48_000..to * 48_000])
}

#[track_caller]
fn assert_loud(sound: &[f32], from: usize, to: usize, expected: f32) {
    let found = loudness(sound, from, to);
    assert!((found - expected).abs() < 0.005, "{found}, not {expected}");
}

const fn left(knob: u8) -> f32 {
    1.0 - knob as f32 / 255.0
}

// ---- tests --------------------------------------------------------------------

#[test]
fn only_i_hear_my_input_and_only_through_my_own_inserts() {
    let mut anna = Rig::new("Anna");
    let (track, _) = sing(&mut anna, 1);
    add_effect(&mut anna, track, effect(), 128);
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    add_effect(&mut ben, track, bens_effect(), 64);
    agree(&mut anna, &mut ben);
    let mut mic = ben.use_offline_input(1);
    let edits = ben.history().len();
    ben.set_monitoring(track, true).unwrap();
    let mut heard = Vec::new();
    for _ in 0..12 {
        anna.tick();
        ben.tick();
        mic.feed(&[0.25; 256], ben.host_time());
        heard = ben.advance(std::time::Duration::from_millis(5));
    }
    let expected = 0.25 * left(64);
    assert!((heard[0] - expected).abs() < 0.001, "{}", heard[0]);
    let told = |ben: &Rig| {
        let is_it = |text: &&String| text.contains("monitor this input without");
        ben.notices().iter().filter(is_it).count()
    };
    assert_eq!(told(&ben), 1);
    assert!(!anna.track_state(track).monitoring);
    assert_eq!(ben.history().len(), edits);
    assert!(have_the_same(&anna, &ben));

    // Once is enough. While the regions are heard, their prints are, too.
    ben.set_monitoring(track, false).unwrap();
    ben.tick();
    ben.play();
    ben.tick();
    ben.arm_track(track, true);
    ben.tick();
    assert_eq!(told(&ben), 1);
    ben.stop();
    ben.tick();
    assert_eq!(told(&ben), 2);
    ben.play();
    ben.tick();
    ben.stop();
    ben.tick();
    assert_eq!(told(&ben), 2);
}

#[test]
fn both_hear_the_effects_of_the_other_on_audio() {
    let mut anna = Rig::new("Anna");
    let (track, clip) = sing(&mut anna, 2);
    let first = add_effect(&mut anna, track, effect(), 128);
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    assert!(matches!(
        ben.slot_state(first).status,
        SlotStatus::SomebodyElses(name) if name == "Anna"
    ));
    until(
        [&mut anna, &mut ben],
        "Ben has the recording",
        |[_, ben]| {
            ben.files_on_their_way() == 0
                && ben.region_sound(clip) == Some(RegionSound::WithoutEffects)
        },
    );
    assert_eq!(ben.missing_effects(clip), [first]);
    assert_eq!(
        anna.region_sound(clip),
        Some(RegionSound::UpToDate),
        "she has it"
    );
    assert_loud(&bounce_early(&mut ben), 0, 8, 0.4);
    let said = ben.notices().pop().unwrap();
    assert!(said.contains("Without these effects"), "{said}");

    let sound = hear_the_same(&mut anna, &mut ben);
    assert_loud(&sound, 0, 8, 0.4 * left(128));
    assert!(ben.missing_effects(clip).is_empty());

    // His own goes behind hers, and a third one of hers behind that.
    let second = add_effect(&mut ben, track, bens_effect(), 64);
    agree(&mut anna, &mut ben);
    let sound = hear_the_same(&mut anna, &mut ben);
    assert_loud(&sound, 0, 8, 0.4 * left(128) * left(64));
    let third = anna.insert_plugin(track, effect(), None).unwrap();
    agree(&mut anna, &mut ben);
    anna.until("it is ready", |anna| {
        anna.slot_state(third).status == SlotStatus::Ready
    });
    turn(&mut anna, third, 32);
    agree(&mut anna, &mut ben);
    let sound = hear_the_same(&mut anna, &mut ben);
    assert_loud(&sound, 0, 8, 0.4 * left(128) * left(64) * left(32));

    // What anybody switches off is gone for both.
    anna.edit(|editor| editor.bypass_slot(second, true))
        .unwrap();
    agree(&mut anna, &mut ben);
    let sound = hear_the_same(&mut anna, &mut ben);
    assert_loud(&sound, 0, 8, 0.4 * left(128) * left(32));
}

#[test]
fn a_region_that_is_cut_plays_the_old_print_until_the_new_one_is_there() {
    let mut anna = Rig::new("Anna");
    let (track, clip) = sing(&mut anna, 2);
    let slot = add_effect(&mut anna, track, effect(), 128);
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    let whole = hear_the_same(&mut anna, &mut ben);

    // Nobody sees any change of Ben until he is done.
    ben.edit(|editor| {
        editor.group("Cut", |editor| {
            editor.split_clips(&[clip], BAR)?;
            let clips = in_order(editor.project(), track);
            editor.trim_left(&[(clips[0], BEAT)])?;
            editor.set_clip_gain(&clips[1..], -6.0)
        })
    })
    .unwrap();
    ben.tick();
    let clips = in_order(ben.project(), track);
    assert_eq!(clips.len(), 2);
    for clip in &clips {
        assert_eq!(ben.region_sound(*clip), Some(RegionSound::Older));
    }
    // The old one has all of it. Only how loud it was before the effect is not
    // certain.
    let quieter = 10f32.powf(-6.0 / 20.0);
    let expected: Vec<_> = (whole.iter().enumerate())
        .map(|(i, sample)| match i / 2 {
            ..24_000 => 0.0,
            24_000..96_000 => *sample,
            _ => sample * quieter,
        })
        .collect();
    // Where a region begins or ends in the middle, the engine fades a little.
    let without_edges = |mut sound: Vec<f32>| {
        for edge in [24_000, 96_000] {
            sound[2 * (edge - 500)..2 * (edge + 500)].fill(0.0);
        }
        sound
    };
    let expected = without_edges(expected);
    assert_same_sound(&without_edges(bounce_early(&mut ben)), &expected);
    let said = ben.notices().pop().unwrap();
    assert!(said.contains("Not with the last edits"), "{said}");

    agree(&mut anna, &mut ben);
    let sound = hear_the_same(&mut anna, &mut ben);
    assert_same_sound(&without_edges(sound), &expected);

    // Another setting is heard as it was until it is printed.
    turn(&mut anna, slot, 200);
    agree(&mut anna, &mut ben);
    until([&mut anna, &mut ben], "he hears the old one", |[_, ben]| {
        ben.region_sound(clips[0]) == Some(RegionSound::Older)
    });
    let sound = hear_the_same(&mut anna, &mut ben);
    assert_loud(&sound, 1, 4, 0.4 * left(200));
}

#[test]
fn what_is_printed_is_heard_without_its_owner() {
    let mut anna = Rig::new("Anna");
    let (track, clip) = sing(&mut anna, 1);
    add_effect(&mut anna, track, effect(), 128);
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    let sound = hear_the_same(&mut anna, &mut ben);
    anna.close();

    // Nobody has to print a copy, if it lies in the same way in its bar.
    ben.edit(|editor| editor.copy_clips(&[to(clip, track, 4 * BAR)], false))
        .unwrap();
    ben.tick();
    let clips = in_order(ben.project(), track);
    for clip in clips {
        assert_eq!(ben.region_sound(clip), Some(RegionSound::UpToDate));
    }
    let twice = bounce(&mut ben);
    assert_same_sound(&twice[..192_000], &sound[..192_000]);
    assert_same_sound(&twice[4 * 192_000..][..192_000], &sound[..192_000]);

    // A recording that she has never heard plays as it is.
    let (_, other) = sing(&mut ben, 2);
    let its_own = ben.project().clip(other).unwrap().track;
    ben.edit(|editor| editor.move_clips(&[to(other, track, 8 * BAR)]))
        .unwrap();
    ben.tick();
    assert_eq!(ben.region_sound(other), Some(RegionSound::WithoutEffects));
    assert!(ben.project().clips_on(its_own).next().is_none());
    ben.until("he is alone", |ben| {
        ben.sharing().status != SharingStatus::Connected
    });
    assert_loud(&bounce(&mut ben), 32, 40, 0.4);
}

#[test]
fn effects_of_another_person_behind_my_instrument() {
    let mut anna = Rig::new("Anna");
    let (track, organ) = anna.add_instrument("Organ");
    anna.until("the organ is ready", |anna| {
        anna.slot_state(organ).status == SlotStatus::Ready
    });
    let clip = play_notes(&mut anna, track, 0, &[60, 64, 67]);
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    let dry = hear_the_same(&mut anna, &mut ben);
    let slot = add_effect(&mut ben, track, bens_effect(), 128);
    agree(&mut anna, &mut ben);
    let wet = hear_the_same(&mut anna, &mut ben);
    let expected: Vec<_> = dry.iter().map(|sample| sample * left(128)).collect();
    assert_same_sound(&wet, &expected);

    // Her organ is heard live while its window is open, without his effect.
    anna.open_plugin_window(organ).unwrap();
    anna.until("the window is open", |anna| {
        anna.slot_state(organ).window_is_open
    });
    anna.tick();
    assert_eq!(anna.region_sound(clip), Some(RegionSound::WithoutEffects));
    assert_eq!(anna.missing_effects(clip), [slot]);
    assert_same_sound(&bounce(&mut anna), &dry);
    anna.close_plugin_window(organ);
    anna.until("his effect is back", |anna| {
        anna.region_sound(clip) == Some(RegionSound::UpToDate)
    });

    // And so are notes that he has not heard yet.
    play_notes(&mut anna, track, 2 * BAR, &[72]);
    anna.tick();
    let clips = in_order(anna.project(), track);
    assert_eq!(anna.region_sound(clips[0]), Some(RegionSound::UpToDate));
    assert_eq!(
        anna.region_sound(clips[1]),
        Some(RegionSound::WithoutEffects)
    );
    assert!(loudness(&bounce_early(&mut anna), 8, 9) > 0.05);
    agree(&mut anna, &mut ben);
    hear_the_same(&mut anna, &mut ben);
}

#[test]
fn an_effect_on_a_bus_runs_wherever_it_is_installed() {
    let mut anna = Rig::new("Anna");
    let (track, _) = sing(&mut anna, 1);
    let bus = (anna.edit(|editor| editor.group_into_bus(&[track], "Bus"))).unwrap();
    let slot = add_effect(&mut anna, bus, effect(), 128);
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    until(
        [&mut anna, &mut ben],
        "Ben has the recording",
        |[_, ben]| ben.files_on_their_way() == 0 && is_complete(ben),
    );
    assert_eq!(ben.slot_state(slot).status, SlotStatus::NotInstalled);
    assert_loud(&bounce(&mut ben), 0, 4, 0.4);
    let said = ben.notices().pop().unwrap();
    assert!(said.contains("Without these effects"), "{said}");

    // Clara has the same one.
    let mut clara = Rig::without_project("Clara");
    clara.join(&anna.sharing().invite.clone().unwrap());
    until(
        [&mut anna, &mut clara],
        "it plays for Clara, too",
        |[a, clara]| {
            have_the_same(a, clara)
                && clara.files_on_their_way() == 0
                && clara.slot_state(slot).status == SlotStatus::Ready
                && clara.plugins.running().iter().any(|it| it.knob() == 128)
        },
    );
    assert_same_sound(&bounce(&mut anna), &bounce(&mut clara));
    let error = clara.open_plugin_window(slot).unwrap_err().to_string();
    assert!(error.contains("belongs to Anna"), "{error}");

    // She follows, and cannot change anything.
    turn(&mut anna, slot, 32);
    until([&mut anna, &mut clara], "it follows", |[a, clara]| {
        have_the_same(a, clara) && clara.plugin().knob() == 32
    });
    let before = clara.project().slot(slot).unwrap().state;
    clara.plugin().turn_knob(250);
    for _ in 0..200 {
        clara.tick();
        clara.let_pass(support::TICK);
        std::thread::sleep(support::TICK);
    }
    assert_eq!(clara.project().slot(slot).unwrap().state, before);
}

#[test]
fn render_for_others_says_what_there_is_to_do() {
    let mut anna = Rig::new("Anna");
    let (track, _) = sing(&mut anna, 1);
    let error = anna.render_track(track).unwrap_err().to_string();
    assert!(error.contains("Everybody hears “Voice” already"), "{error}");
    let slot = add_effect(&mut anna, track, effect(), 128);
    let count = |anna: &Rig| anna.editor().document().clone();
    let before = count(&anna);
    anna.render_track(track).unwrap();
    anna.until("it is printed", |anna| anna.jobs().is_empty());
    let said = anna.notices().pop().unwrap();
    assert_eq!(said, "“Voice” is rendered.");
    let printed = count(&anna);
    assert_ne!(printed, before);
    // Once more, since some plug-ins sound different each time.
    anna.render_track(track).unwrap();
    anna.until("it is printed again", |anna| anna.jobs().is_empty());
    assert_ne!(count(&anna), printed);

    anna.close();
    anna.plugins.uninstall(&effect());
    anna.open();
    let error = anna.render_track(track).unwrap_err().to_string();
    assert!(error.contains("not installed"), "{error}");
    assert_eq!(anna.slot_state(slot).status, SlotStatus::NotInstalled);
}

#[test]
fn render_for_others_names_what_a_side_chain_lacks() {
    let mut anna = Rig::new("Anna");
    let tracks = [(TrackKind::Instrument, "Pad"), (TrackKind::Bus, "Key")];
    let [pad, key] =
        tracks.map(|(kind, name)| (anna.edit(|e| e.add_track(kind, name, None))).unwrap());
    let synth = moss_project_session::Instrument::Synth;
    anna.insert_instrument(pad, synth).unwrap();
    play_notes(&mut anna, pad, 0, &[60]);
    let gain = add_effect(&mut anna, pad, effect(), 0);
    add_effect(&mut anna, key, bens_effect(), 0);
    anna.edit(|e| e.set_side_chain(&[gain], Some(key))).unwrap();
    anna.render_track(pad).unwrap();
    anna.until("it is printed", |anna| anna.jobs().is_empty());
    assert_eq!(anna.notices().pop().unwrap(), "“Pad” is rendered.");
    anna.plugins.uninstall(&bens_effect());
    let error = anna.render_track(pad).unwrap_err().to_string();
    let why = "“Ben's Gain” on “Key” does not run. “Ben's Gain” is not installed on this ";
    assert!(error.starts_with(why), "{error}");
}

fn is_alone(session: &Session) -> bool {
    let people = session.people();
    people.iter().filter(|person| person.is_online).count() < 2
}

/// Ben's effect stands on a track with regions, and both have it.
#[test]
fn render_for_others_goes_through_what_somebody_else_steers_it_with() {
    let mut anna = Rig::new("Anna");
    let tracks = ["Pad", "Drums"].map(|name| {
        let track = (anna.edit(|e| e.add_track(TrackKind::Instrument, name, None))).unwrap();
        let synth = moss_project_session::Instrument::Synth;
        anna.insert_instrument(track, synth).unwrap();
        play_notes(&mut anna, track, 0, &[60, 62]);
        track
    });
    let [pad, drums] = tracks;
    let gain = add_effect(&mut anna, pad, effect(), 64);
    anna.edit(|e| e.set_side_chain(&[gain], Some(drums)))
        .unwrap();
    let mut ben = share(&mut anna);
    anna.plugins.install(&bens_effect());
    agree(&mut anna, &mut ben);
    let bens = add_effect(&mut ben, drums, bens_effect(), 32);
    hear_the_same(&mut anna, &mut ben);
    let owner = anna.project().slot(bens).unwrap().owner;
    assert_eq!(owner, Some(ben.editor().me()));

    let count = anna.notices().len();
    anna.render_track(pad).unwrap();
    until([&mut anna, &mut ben], "it is printed", |[anna, _]| {
        anna.jobs().is_empty()
    });
    assert_eq!(anna.notices()[count..], ["“Pad” is rendered."]);

    drop(ben);
    anna.until("she is alone", is_alone);
    let count = anna.notices().len();
    anna.render_track(pad).unwrap();
    anna.until("it is printed again", |anna| anna.jobs().is_empty());
    assert_eq!(anna.notices()[count..], ["“Pad” is rendered."]);

    // His file is there, so it does not even need the plug-in.
    anna.plugins.uninstall(&bens_effect());
    let count = anna.notices().len();
    anna.render_track(pad).unwrap();
    anna.until("it is printed without it", |anna| anna.jobs().is_empty());
    assert_eq!(anna.notices()[count..], ["“Pad” is rendered."]);
}

/// An effect of Anna, steered by a Vocoder on the bus "Key", and one of Ben behind it. She has all
/// of them and is alone.
fn pad_with_two_groups() -> (Rig, TrackId, Plugin) {
    let mut anna = Rig::new("Anna");
    let tracks = [(TrackKind::Instrument, "Pad"), (TrackKind::Bus, "Key")];
    let [pad, key] =
        tracks.map(|(kind, name)| (anna.edit(|e| e.add_track(kind, name, None))).unwrap());
    let synth = moss_project_session::Instrument::Synth;
    anna.insert_instrument(pad, synth).unwrap();
    let vocoder = Plugin {
        class_id: [5; 16],
        name: "Vocoder".into(),
        ..effect()
    };
    let gain = add_effect(&mut anna, pad, effect(), 64);
    add_effect(&mut anna, key, vocoder.clone(), 0);
    anna.edit(|e| e.set_side_chain(&[gain], Some(key))).unwrap();
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    add_effect(&mut ben, pad, bens_effect(), 32);
    agree(&mut anna, &mut ben);
    drop(ben);
    anna.until("she is alone", is_alone);
    anna.plugins.install(&bens_effect());
    assert_eq!(anna.project().segments(pad).len(), 2);
    (anna, pad, vocoder)
}

/// What Moss says in the end.
fn ask_for(anna: &mut Rig, track: TrackId) -> String {
    let count = anna.notices().len();
    anna.render_track(track).unwrap();
    anna.until("there is an answer", |anna| anna.jobs().is_empty());
    anna.notices()[count..].last().cloned().unwrap()
}

fn bass_steered_by_kick() -> (Rig, (TrackId, ClipId), (TrackId, ClipId), SlotId) {
    let mut anna = Rig::new("Anna");
    let (bass, bass_clip) = sing(&mut anna, 1);
    let (kick, kick_clip) = sing_frames(&mut anna, 48_000);
    let gate = anna.insert_effect(bass, Effect::Gate, None).unwrap();
    let eq = anna.insert_effect(kick, Effect::Eq, None).unwrap();
    add_effect(&mut anna, bass, effect(), 0);
    add_effect(&mut anna, kick, bens_effect(), 0);
    anna.edit(|e| {
        e.rename_track(bass, "Bass")?;
        e.rename_track(kick, "Kick")?;
        e.set_side_chain(&[gate], Some(kick))
    })
    .unwrap();
    (anna, (bass, bass_clip), (kick, kick_clip), eq)
}

fn a_damaged_side_chain(has_older_print: bool) -> (Rig, (TrackId, ClipId), (TrackId, ClipId)) {
    let (mut anna, bass, (kick, kick_clip), eq) = bass_steered_by_kick();
    if has_older_print {
        let knob = Automated::Knob(eq, EqBand::of(2).frequency);
        let end = anna.project().passages(kick)[0].end;
        let draw = |anna: &mut Rig, value| {
            anna.edit(|e| {
                e.delete_automation(&[knob])?;
                e.add_points(
                    knob,
                    &[(0, 0.5), (end + BEAT / 40, 0.5), (end + BEAT / 20, value)],
                )
            })
            .unwrap();
        };
        draw(&mut anna, 0.7);
        assert_eq!(ask_for(&mut anna, kick), "“Kick” is rendered.");
        draw(&mut anna, 0.9);
    }

    let source = anna.project().clip(kick_clip).unwrap().source;
    let file = anna.project().recording(source).unwrap().file;
    let path = anna.song().join("files").join(format!("{file}.wav"));
    anna.close();
    std::fs::write(path, b"RIFF").unwrap();
    anna.open();
    anna.until("the damaged recording is found", |s| {
        s.file_state(file) == FileState::Damaged
    });
    (anna, bass, (kick, kick_clip))
}

fn check_render_with_a_damaged_side_chain(has_older_print: bool) {
    let (mut anna, (bass, bass_clip), (kick, kick_clip)) = a_damaged_side_chain(has_older_print);
    let p = anna.project();
    let passage = &p.passages(bass)[0];
    let segment = &p.segments(bass)[0];
    assert_eq!(p.print_recipe(passage, segment).is_some(), has_older_print);
    let jobs = p.print_jobs(anna.editor().me(), |_| true, |_| true, |_, _| false);
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].passage.track, kick);
    let said = ask_for(&mut anna, kick);
    assert!(
        said.contains("One of its audio files is damaged."),
        "{said}"
    );
    assert_eq!(
        ask_for(&mut anna, bass),
        "Choose Track > Render Track for Others on “Kick” before rendering “Bass”."
    );

    anna.edit(|e| e.mute_clips(&[bass_clip], true)).unwrap();
    assert_eq!(
        ask_for(&mut anna, bass),
        "There are no regions on “Bass” that can be rendered."
    );
    anna.edit(|e| {
        e.mute_clips(&[bass_clip], false)?;
        e.mute_clips(&[kick_clip], true)
    })
    .unwrap();
    assert_eq!(ask_for(&mut anna, bass), "“Bass” is rendered.");
}

#[test]
fn render_for_others_names_the_side_chain_whose_first_print_failed() {
    check_render_with_a_damaged_side_chain(false);
}

#[test]
fn render_for_others_names_the_side_chain_whose_newer_print_failed() {
    check_render_with_a_damaged_side_chain(true);
}

#[test]
fn render_for_others_names_the_side_chain_after_rendering_other_regions() {
    let (mut anna, (bass, clip), (kick, _)) = a_damaged_side_chain(false);
    anna.edit(|e| e.copy_clips(&[to(clip, bass, 2 * BAR)], false))
        .unwrap();
    let said = ask_for(&mut anna, kick);
    assert!(
        said.contains("One of its audio files is damaged."),
        "{said}"
    );

    let said = ask_for(&mut anna, bass);
    let p = anna.project();
    let passages = p.passages(bass);
    let segment = &p.segments(bass)[0];
    assert!(p.exact_print(&passages[0], segment).is_none());
    assert!(p.exact_print(&passages[1], segment).is_some());
    assert_eq!(
        said,
        "Choose Track > Render Track for Others on “Kick” before rendering “Bass”."
    );
}

#[test]
fn render_for_others_waits_while_its_side_chain_is_being_rendered() {
    let (mut anna, (bass, _), (kick, _), _) = bass_steered_by_kick();
    let count = anna.notices().len();
    anna.render_track(kick).unwrap();
    anna.render_track(bass).unwrap();
    anna.until("both are rendered", |anna| anna.jobs().is_empty());
    assert_eq!(
        anna.notices()[count..],
        [
            "Waiting for the render or effect print of “Kick” to print “Bass” with its side chain.",
            "“Kick” is rendered.",
            "“Bass” is rendered."
        ]
    );
}

#[test]
fn render_for_others_can_finish_with_an_older_side_chain_print() {
    let (mut anna, (bass, _), (kick, _)) = a_damaged_side_chain(true);
    // Only the pass that accepts a different version plans a replacement for Kick.
    anna.plugins.update(&bens_effect());
    let said = ask_for(&mut anna, kick);
    assert!(
        said.contains("One of its audio files is damaged."),
        "{said}"
    );
    assert_eq!(ask_for(&mut anna, bass), "“Bass” is rendered.");
}

/// Ben's could be printed, but has nothing to work on before hers is.
#[test]
fn render_for_others_names_what_steers_one_of_two_groups() {
    let (mut anna, pad, vocoder) = pad_with_two_groups();
    let nothing = "There are no regions on “Pad” that can be rendered.";
    assert_eq!(ask_for(&mut anna, pad), nothing);
    anna.plugins.uninstall(&vocoder);
    assert_eq!(ask_for(&mut anna, pad), nothing);
    play_notes(&mut anna, pad, 0, &[60]);
    let said = ask_for(&mut anna, pad);
    let why = "“Vocoder” on “Key” does not run. “Vocoder” is not installed on this ";
    assert!(said.starts_with(why), "{said}");
}

/// Nobody has made a file of her notes, so there is nothing for his effect behind it.
#[test]
fn render_for_others_names_the_instrument_that_is_missing() {
    let mut anna = Rig::new("Anna");
    let (keys, _) = anna.add_instrument("Organ");
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    add_effect(&mut ben, keys, bens_effect(), 32);
    agree(&mut anna, &mut ben);
    drop(ben);
    anna.until("she is alone", is_alone);
    anna.plugins.install(&bens_effect());
    anna.plugins.uninstall(&instrument());
    play_notes(&mut anna, keys, 0, &[60]);
    let said = ask_for(&mut anna, keys);
    let why = "“Fake Organ” is not installed on this ";
    assert!(said.starts_with(why), "{said}");
}

#[test]
fn render_for_others_makes_the_group_that_can_be_made() {
    let (mut anna, pad, vocoder) = pad_with_two_groups();
    play_notes(&mut anna, pad, 0, &[60]);
    assert_eq!(ask_for(&mut anna, pad), "“Pad” is rendered.");
    // The file of her effect is there, for Ben's.
    anna.plugins.uninstall(&vocoder);
    let before = anna.editor().document().clone();
    assert_eq!(ask_for(&mut anna, pad), "“Pad” is rendered.");
    assert_ne!(anna.editor().document(), &before);
}

#[test]
fn a_pinned_render_does_not_go_through_its_effects_again() {
    let mut anna = Rig::new("Anna");
    let (track, organ) = anna.add_instrument("Organ");
    add_effect(&mut anna, track, effect(), 128);
    let clip = play_notes(&mut anna, track, 0, &[60, 64, 67]);
    let live = bounce(&mut anna);
    anna.render_track(track).unwrap();
    anna.until("it is rendered", |anna| anna.jobs().is_empty());
    let source = anna.project().clip(clip).unwrap().source;
    let version = anna.project().versions_of(source).next().unwrap().id;
    anna.edit(|editor| editor.pin_version(clip, Some(version)))
        .unwrap();
    anna.until("the file is there", |anna| {
        anna.region_sound(clip) == Some(RegionSound::Pinned) && anna.jobs().is_empty()
    });
    assert_eq!(
        anna.slot_state(organ).status,
        SlotStatus::Ready,
        "it plays the rest"
    );
    assert_same_sound(&bounce(&mut anna), &live);
}

#[test]
fn a_curve_in_a_region_moves_an_effect_behind_a_file() {
    let mut anna = Rig::new("Anna");
    let (track, _) = anna.add_instrument("Organ");
    let clip = play_notes(&mut anna, track, 0, &[60, 60, 60, 60]);
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    hear_the_same(&mut anna, &mut ben);
    let slot = add_effect(&mut ben, track, bens_effect(), 0);
    agree(&mut anna, &mut ben);
    // The second half of the bar is silent. What moves during her notes is hers to
    // say, also for his effect.
    let knob = Automated::Parameter(slot, 7);
    let points = [(0, 0.0), (2 * BEAT - 1, 0.0), (2 * BEAT, 1.0)];
    assert!(ben.edit(|editor| editor.add_points(knob, &points)).is_err());
    anna.edit(|editor| editor.add_points(knob, &points))
        .unwrap();
    agree(&mut anna, &mut ben);
    let sound = hear_the_same(&mut anna, &mut ben);
    assert!(loudness(&sound, 0, 2) > 0.05);
    assert!(loudness(&sound, 2, 4) < 1e-4, "{}", loudness(&sound, 2, 4));
    assert_eq!(anna.region_sound(clip), Some(RegionSound::UpToDate));
}

/// All that Ben has are files. One that was made from a straight line does not fit any more.
#[test]
fn a_bent_line_is_rendered_again_for_who_lacks_the_plugin() {
    let mut anna = Rig::new("Anna");
    let (keys, organ) = anna.add_instrument("Organ");
    play_notes(&mut anna, keys, 0, &[60, 62, 64, 65]);
    let (voice, _) = sing(&mut anna, 1);
    let gain = add_effect(&mut anna, voice, effect(), 0);
    let (ducked, _) = sing(&mut anna, 1);
    let (key, _) = sing(&mut anna, 1);
    let compressor = (anna.insert_effect(ducked, Effect::Compressor, None)).unwrap();
    add_effect(&mut anna, ducked, effect(), 64);
    let lanes = [
        (Automated::Parameter(organ, 7), [0.0, 1.0]),
        (Automated::Parameter(gain, 7), [1.0, 0.0]),
        (Automated::Volume(key), [-60.0, 6.0]),
    ];
    anna.edit(|e| {
        let bus = e.add_track(TrackKind::Bus, "Key", None)?;
        e.set_output(&[key], bus)?;
        e.set_output(&[bus], None)?;
        e.set_side_chain(&[compressor], Some(bus))?;
        for (of, [from, to]) in lanes {
            e.add_points(of, &[(0, from), (BAR - 1, to)])?;
        }
        Ok(())
    })
    .unwrap();
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    let straight = hear_the_same(&mut anna, &mut ben);
    for (of, _) in lanes {
        let point = anna.project().points(of)[0];
        let bent = Point {
            bend: Bend::new(-0.9).unwrap(),
            ..point
        };
        for (point, is_bent) in [(bent, true), (point, false)] {
            anna.edit(|e| e.change_points(of, &[point], "Bend Automation"))
                .unwrap();
            agree(&mut anna, &mut ben);
            let sound = hear_the_same(&mut anna, &mut ben);
            match is_bent {
                true => assert!(difference(&sound, &straight) > 0.01, "{of:?}"),
                false => assert_same_sound(&sound, &straight),
            }
        }
    }
}

#[test]
fn who_has_the_effect_prints_for_an_owner_who_is_away() {
    let mut anna = Rig::new("Anna");
    let (track, clip) = sing(&mut anna, 1);
    add_effect(&mut anna, track, effect(), 128);
    anna.share().unwrap();
    anna.until("Anna can copy the invitation", |anna| {
        anna.sharing().status == SharingStatus::Connected && anna.sharing().unsent == 0
    });
    let mut ben = Rig::without_project("Ben");
    ben.join(&anna.sharing().invite.clone().unwrap());
    agree(&mut anna, &mut ben);
    let sound = hear_the_same(&mut anna, &mut ben);
    anna.close();
    ben.until("he is alone", |ben| {
        ben.sharing().status != SharingStatus::Connected
    });
    ben.edit(|editor| editor.set_clip_gain(&[clip], -6.0))
        .unwrap();
    ben.tick();
    assert_eq!(ben.region_sound(clip), Some(RegionSound::Older));
    ben.until("he has printed it", |ben| {
        ben.region_sound(clip) == Some(RegionSound::UpToDate)
    });
    let quieter = 10f32.powf(-6.0 / 20.0);
    let expected: Vec<_> = sound.iter().map(|sample| sample * quieter).collect();
    assert_same_sound(&bounce(&mut ben), &expected);
}

/// Anna turns a knob and quits before the print, perhaps for days.
#[test]
fn an_absent_owner_stops_neither_the_music_nor_a_bounce() {
    let mut anna = Rig::new("Anna");
    let (track, clip) = sing(&mut anna, 1);
    let slot = add_effect(&mut anna, track, effect(), 128);
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    let before = hear_the_same(&mut anna, &mut ben);
    turn(&mut anna, slot, 200);
    agree(&mut anna, &mut ben);
    anna.close();
    ben.until("he is alone", |ben| {
        ben.sharing().status != SharingStatus::Connected
    });
    assert_eq!(ben.region_sound(clip), Some(RegionSound::Older));
    assert_same_sound(&bounce(&mut ben), &before);
    let said = ben.notices().pop().unwrap();
    assert!(said.contains("Not with the last edits"), "{said}");

    // Neither does what Ben does to the region.
    ben.edit(|e| e.move_clips(&[to(clip, track, BEAT)]))
        .unwrap();
    ben.tick();
    assert_eq!(ben.region_sound(clip), Some(RegionSound::Older));
    assert_loud(&bounce(&mut ben), 2, 4, 0.4 * left(128));

    // But the region outlives a print with a sound that is not the last one, and it
    // does not play twice.
    let options = InPlaceOptions {
        source: SourceAction::Delete,
        ..Default::default()
    };
    ben.bounce_in_place(BounceSource::Tracks(vec![track]), options)
        .unwrap();
    done(&mut ben);
    let (_, result) = ben.take_finished().pop().unwrap();
    let said = result.unwrap().remarks.join(" ");
    assert!(said.contains("Not with the last edits"), "{said}");
    assert!(said.contains("Muted the sources instead"), "{said}");
    assert!(ben.project().clip(clip).unwrap().muted);
    assert_loud(&bounce(&mut ben), 2, 4, 0.4 * left(128));
}

#[test]
fn who_has_no_plug_in_freezes_only_its_newest_sound() {
    let mut anna = Rig::new("Anna");
    let (track, _) = sing(&mut anna, 1);
    let slot = add_effect(&mut anna, track, effect(), 128);
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    let heard = hear_the_same(&mut anna, &mut ben);
    let freeze = |ben: &mut Rig| {
        let job = ben.freeze_track(track).unwrap();
        done(ben);
        ben.take_finished_job(job).unwrap()
    };
    let result = freeze(&mut ben).unwrap();
    assert_same_sound(&read(&result.files[0]), &heard);

    turn(&mut anna, slot, 200);
    agree(&mut anna, &mut ben);
    anna.close();
    ben.until("he is alone", |ben| {
        ben.sharing().status != SharingStatus::Connected
    });
    let why = freeze(&mut ben).unwrap_err();
    assert!(why.contains("Anna, who is not connected"), "{why}");
}

fn share_a_print() -> (Rig, Rig, TrackId, ClipId) {
    let mut anna = Rig::new("Anna");
    let (track, clip) = sing(&mut anna, 1);
    add_effect(&mut anna, track, effect(), 128);
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    hear_the_same(&mut anna, &mut ben);
    (anna, ben, track, clip)
}

/// Anna is there, but the Mac that she works at today does not have her plug-in.
fn change_gain_without_a_new_print(anna: &mut Rig, ben: &mut Rig, clip: ClipId) {
    anna.close();
    anna.plugins.uninstall(&effect());
    anna.open();
    ben.edit(|e| e.set_clip_gain(&[clip], -6.)).unwrap();
    until(
        [anna, ben],
        "Anna is back and Ben has the older sound",
        |[anna, ben]| {
            anna.editor().document() == ben.editor().document()
                && ben.region_sound(clip) == Some(RegionSound::Older)
                && ben.people().iter().any(|person| {
                    person.id == anna.editor().me()
                        && person.alternative == Some(ben.editor().alternative())
                })
        },
    );
}

#[track_caller]
fn bounce_is_refused_while_a_print_is_late(ben: &mut Rig) {
    let path = ben.folder().join("Song.wav");
    let job = ben
        .bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    done(ben);
    let why = ben.take_finished_job(job).unwrap().unwrap_err();
    assert!(why.contains("on its way"), "{why}");
    assert!(why.contains("try again"), "{why}");
    assert!(!path.exists());
}

#[track_caller]
fn bounce_to_a_folder_that_disappears(ben: &mut Rig) {
    let folder = ben.folder().join("Export");
    std::fs::create_dir(&folder).unwrap();
    let job = ben
        .bounce(&folder.join("Song.wav"), BounceRange::Song, Format::Float32)
        .unwrap();
    std::fs::remove_dir(&folder).unwrap();
    done(ben);
    let why = ben.take_finished_job(job).unwrap().unwrap_err();
    assert!(why.contains("Choose a writable folder"), "{why}");
}

#[test]
fn a_write_error_does_not_let_the_next_bounce_use_older_sound() {
    let (mut anna, mut ben, _, clip) = share_a_print();
    bounce_to_a_folder_that_disappears(&mut ben);
    change_gain_without_a_new_print(&mut anna, &mut ben, clip);
    bounce_is_refused_while_a_print_is_late(&mut ben);
}

#[test]
fn a_failed_bounce_retry_keeps_the_retry_available() {
    let (mut anna, mut ben, _, clip) = share_a_print();
    change_gain_without_a_new_print(&mut anna, &mut ben, clip);
    bounce_is_refused_while_a_print_is_late(&mut ben);

    bounce_to_a_folder_that_disappears(&mut ben);
    assert!(!bounce(&mut ben).is_empty());
    bounce_is_refused_while_a_print_is_late(&mut ben);
}

#[test]
fn a_cancelled_bounce_retry_keeps_the_retry_available() {
    let (mut anna, mut ben, _, clip) = share_a_print();
    change_gain_without_a_new_print(&mut anna, &mut ben, clip);
    bounce_is_refused_while_a_print_is_late(&mut ben);

    let path = ben.folder().join("Cancelled.wav");
    let job = ben
        .bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    assert!(ben.cancel(job));
    assert!(ben.take_finished_job(job).unwrap().is_err());
    assert!(!path.exists());
    assert!(!bounce(&mut ben).is_empty());
}

#[test]
fn an_explicit_render_policy_leaves_the_bounce_retry_available() {
    let (mut anna, mut ben, _, clip) = share_a_print();
    change_gain_without_a_new_print(&mut anna, &mut ben, clip);
    bounce_is_refused_while_a_print_is_late(&mut ben);

    let heard = bounce_with(&mut ben, Some(Late::GoOn));
    assert_same_sound(&bounce(&mut ben), &heard);
}

#[test]
fn a_measurement_leaves_the_next_bounce_free_to_use_older_sound() {
    let (mut anna, mut ben, track, clip) = share_a_print();
    change_gain_without_a_new_print(&mut anna, &mut ben, clip);
    bounce_is_refused_while_a_print_is_late(&mut ben);

    let job = ben
        .render_measurements(&[track], BounceRange::Song, |_, _| {
            Ok(Some(|_: &[f32], _, _: &dyn Fn(f32) -> bool| Ok(())))
        })
        .unwrap();
    done(&mut ben);
    let result = ben.take_finished_job(job).unwrap().unwrap();
    let remarks = result.track_remarks;
    assert!(
        remarks
            .iter()
            .any(|(_, why)| why.contains("before the last changes")),
        "{remarks:?}"
    );

    let path = ben.folder().join("Retry.wav");
    let job = ben
        .bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    done(&mut ben);
    let result = ben.take_finished_job(job).unwrap().unwrap();
    assert!(result.remarks.concat().contains("Not with the last edits"));
    let level = 0.4 * 10f32.powf(-6. / 20.) * left(128);
    assert_loud(&read(&path), 0, 4, level);
}

#[test]
fn an_owner_who_cannot_print_does_not_stop_a_bounce_for_ever() {
    let (mut anna, mut ben, track, clip) = share_a_print();
    change_gain_without_a_new_print(&mut anna, &mut ben, clip);
    // A file that lacks something does not count, however often he asks.
    let not_frozen = |ben: &mut Rig| {
        let job = ben.freeze_track(track).unwrap();
        done(ben);
        assert!(ben.take_finished_job(job).unwrap().is_err());
    };
    for _ in 0..2 {
        not_frozen(&mut ben);
        bounce_is_refused_while_a_print_is_late(&mut ben);
        not_frozen(&mut ben);
        // The volume of a region needs no new print.
        let level = 0.4 * 10f32.powf(-6. / 20.) * left(128);
        assert_loud(&bounce(&mut ben), 0, 4, level);
        let said = ben.notices().pop().unwrap();
        assert!(said.contains("Not with the last edits"), "{said}");
    }
}

/// Its effect runs on Anna's Mac only, and Ben prints what he hears.
#[test]
fn a_stack_outlives_a_print_without_its_effect() {
    let mut anna = Rig::new("Anna");
    let (track, clip) = sing(&mut anna, 1);
    let stack = anna
        .create_track_stack(
            &[track],
            moss_project_model::StackKind::Summing,
            "Pair",
            None,
        )
        .unwrap();
    add_effect(&mut anna, stack, effect(), 128);
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    until([&mut anna, &mut ben], "the recording", |[_, ben]| {
        ben.files_on_their_way() == 0 && is_complete(ben)
    });
    let options = InPlaceOptions {
        source: SourceAction::Delete,
        ..Default::default()
    };
    ben.bounce_in_place(BounceSource::Tracks(vec![stack]), options)
        .unwrap();
    done(&mut ben);
    let said = ben.take_finished().pop().unwrap().1.unwrap().remarks;
    let said = said.concat();
    assert!(said.contains("Without these effects"), "{said}");
    assert!(said.contains("Muted the sources instead"), "{said}");
    assert!(ben.project().track(stack).is_some());
    assert!(ben.project().clip(clip).unwrap().muted);
    assert_loud(&bounce(&mut ben), 0, 4, 0.4);
    agree(&mut anna, &mut ben);
    assert_loud(&bounce(&mut anna), 0, 4, 0.4);
}

#[test]
fn an_edit_goes_through_effects_that_take_turns() {
    let mut anna = Rig::new("Anna");
    let (track, clip) = sing(&mut anna, 1);
    add_effect(&mut anna, track, effect(), 128);
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    add_effect(&mut ben, track, bens_effect(), 64);
    agree(&mut anna, &mut ben);
    add_effect(&mut anna, track, effect(), 32);
    agree(&mut anna, &mut ben);
    let sound = hear_the_same(&mut anna, &mut ben);
    let chain = left(128) * left(64) * left(32);
    assert_loud(&sound, 0, 4, 0.4 * chain);

    // Hers, his and hers again have to be printed one after the other. Both have the
    // old print of all three until then.
    anna.edit(|editor| editor.set_clip_gain(&[clip], -6.0))
        .unwrap();
    agree(&mut anna, &mut ben);
    let sound = hear_the_same(&mut anna, &mut ben);
    assert_loud(&sound, 0, 4, 0.4 * 10f32.powf(-6.0 / 20.0) * chain);
}

#[test]
fn a_print_that_arrives_after_the_next_setting_is_heard_until_there_is_a_newer_one() {
    let mut anna = Rig::new("Anna");
    let (track, clip) = sing(&mut anna, 1);
    let slot = add_effect(&mut anna, track, effect(), 128);
    let mut ben = share(&mut anna);
    // Ben has a slow connection. Anna has printed and gone on before he gets anything.
    anna.render_track(track).unwrap();
    anna.until("Anna has sent the print", |anna| {
        let project = anna.project();
        let passages = project.passages(track);
        let segments = project.segments(track);
        (passages.iter()).any(|it| project.exact_print(it, &segments[0]).is_some())
            && anna.sharing().unsent == 0
            && anna.jobs().is_empty()
    });
    turn(&mut anna, slot, 200);
    anna.until("Anna has sent the setting", |anna| {
        anna.sharing().unsent == 0
    });
    // Nothing happens at her end from here on, so there is no newer print.
    ben.until("he hears the old one", |ben| {
        ben.region_sound(clip) == Some(RegionSound::Older)
    });
    assert_loud(&bounce_early(&mut ben), 0, 2, 0.4 * left(128));
}

#[test]
fn what_rings_on_behind_a_region_rings_on_for_the_other() {
    let mut anna = Rig::new("Anna");
    let (track, clip) = sing(&mut anna, 1);
    let delay = anna.insert_effect(track, Effect::Delay, None).unwrap();
    add_effect(&mut anna, track, effect(), 128);
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    assert!(anna.project().slot(delay).is_some());
    let sound = hear_the_same(&mut anna, &mut ben);
    assert!(loudness(&sound, 4, 5) > 0.02);
    assert!(ben.region_sound(clip) == Some(RegionSound::UpToDate));
}

#[test]
fn the_last_frame_of_a_recording_is_as_loud_for_the_other() {
    let mut anna = Rig::new("Anna");
    // A recording stops at any frame, its region on a tick before that.
    let (track, clip) = sing_frames(&mut anna, 108_001);
    let end = BAR + BEAT / 2;
    anna.edit(|e| e.trim_right(&[(clip, end)])).unwrap();
    add_effect(&mut anna, track, effect(), 128);
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    let sound = hear_the_same(&mut anna, &mut ben);
    assert!(sound[2 * 108_000].abs() > 0.05, "the last frame is there");
}

#[test]
fn ben_rearranges_annas_song_without_her_instrument() {
    let mut anna = Rig::new("Anna");
    let (keys, _) = anna.add_instrument("Organ");
    let (voice, _) = sing(&mut anna, 2);
    let (verse, chorus) = anna
        .edit(|e| {
            e.add_points(Automated::Tempo, &[(BAR, 96.)])?;
            e.add_points(Automated::Pan(voice), &[(0, -0.8), (2 * BAR, 0.8)])?;
            let verse = e.add_song_section("Verse", BAR)?;
            let chorus = e.add_song_section("Chorus", BAR)?;
            Ok((verse, chorus))
        })
        .unwrap();
    play_notes(&mut anna, keys, 0, &[60, 62]);
    play_notes(&mut anna, keys, BAR, &[72, 69, 65]);
    let mut ben = share(&mut anna);
    let original = hear_the_same(&mut anna, &mut ben);
    let versions = |rig: &Rig| {
        let p = rig.project();
        let mut files: Vec<_> = p
            .clips_on(keys)
            .map(|c| {
                let (v, fit) = p.version_for(c).unwrap();
                assert_eq!(fit, moss_project_model::Fit::Exact);
                v.id
            })
            .collect();
        files.sort_unstable();
        files.dedup();
        files
    };
    let renders = versions(&ben);
    assert_eq!(renders.len(), 2);
    let history = anna.history().len();
    ben.edit(|e| e.move_song_sections(&[chorus], Some(verse)))
        .unwrap();
    agree(&mut anna, &mut ben);
    let moved = hear_the_same(&mut anna, &mut ben);
    assert_eq!(versions(&ben), renders);
    assert_eq!(ben.project().bpm().get(), 96.);
    assert_eq!(ben.project().audio_spans(voice)[0].first_frame, 96_000);
    assert_same_sound(
        &original[192_000 + 2048..192_000 + 90_000],
        &moved[2048..90_000],
    );

    anna.edit(|e| e.rename_song_section(verse, "First verse"))
        .unwrap();
    ben.edit(|e| e.copy_song_sections(&[chorus], None)).unwrap();
    anna.undo(moss_project_model::UndoScope::Edits).unwrap();
    agree(&mut anna, &mut ben);
    let copied = hear_the_same(&mut anna, &mut ben);
    let names: Vec<_> = anna
        .project()
        .song_sections()
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(names, ["Chorus", "Verse", "Chorus"]);
    assert_same_sound(
        &copied[2048..90_000],
        &copied[432_000 + 2048..432_000 + 90_000],
    );
    assert_eq!(versions(&anna), renders);
    assert!(
        !anna.history()[history..]
            .iter()
            .any(|h| h.label.starts_with("Render "))
    );
}

// ---- joining regions ---------------------------------------------------------

fn start_join(rig: &mut Rig, ids: &[ClipId]) -> JobId {
    let Joined::Later(id) = rig.join_regions(ids, None).unwrap() else {
        panic!("expected a recording")
    };
    id
}

fn finish_join(rig: &mut Rig, id: JobId) -> Result<BounceResult, String> {
    rig.until("the join finished", |s| {
        !s.jobs().iter().any(|j| j.name == "Joined Regions")
    });
    rig.take_finished_job(id).unwrap()
}

fn compare_join(rig: &mut Rig, ids: &[ClipId]) {
    let before = bounce(rig);
    assert!(peak(&before) > 0.01);
    let id = start_join(rig, ids);
    let result = finish_join(rig, id).unwrap();
    assert_plays_only(rig, &result, ids);
    assert_every_sample(&before, &bounce(rig));
}

/// One new recording plays in the place of the old regions.
#[track_caller]
fn assert_plays_only(rig: &Rig, done: &BounceResult, old: &[ClipId]) {
    let (&[id], &[file]) = (&done.regions[..], &done.recordings[..]) else {
        panic!("{done:?}")
    };
    let p = rig.project();
    let clip = p.clip(id).unwrap();
    assert!(clip.chosen.is_none());
    assert_eq!(p.recording(clip.source).unwrap().file, file);
    assert!(old.iter().all(|&id| p.clip(id).is_none()));
}

/// One of them can go on for a moment in silence.
fn assert_every_sample(before: &[f32], after: &[f32]) {
    let length = before.len().max(after.len());
    let filled = |sound: &[f32]| {
        let mut sound = sound.to_vec();
        sound.resize(length, 0.);
        sound
    };
    let (before, after) = (filled(before), filled(after));
    let delta = difference(&before, &after);
    let frames = before.iter().zip(&after).enumerate();
    let first = frames
        .into_iter()
        .find(|(_, (a, b))| (*a - *b).abs() >= 1e-6);
    let first = first.map(|(i, _)| i / 2);
    assert!(
        delta < 1e-6,
        "largest difference {delta}, first in frame {first:?}"
    );
}

/// The source of a recording stays when its region is undone.
fn regions(rig: &Rig) -> Vec<Clip> {
    rig.project().clips().cloned().collect()
}

#[test]
fn a_join_at_once_needs_two_regions_or_a_loop_on_each_track() {
    let mut rig = Rig::new("A");
    let ids = rig
        .edit(|e| {
            let keys = e.add_track(TrackKind::Instrument, "Keys", None)?;
            let bass = e.add_track(TrackKind::Instrument, "Bass", None)?;
            let voice = e.add_track(TrackKind::Audio, "Voice", None)?;
            let a = e.add_midi_clip(keys, 0, BAR, "A")?;
            let b = e.add_midi_clip(keys, BAR, BAR, "B")?;
            let looped = e.add_midi_clip(bass, 0, BAR, "Looped")?;
            let c = e.add_recording(voice, take(FileHash([71; 32])), 0, 0, "C")?;
            let d = e.split_clips(&[c], BAR / 2)?[0];
            Ok([a, b, c, d, looped])
        })
        .unwrap();
    for alone in [&ids[..3], &ids] {
        let why = rig.join_regions(alone, None).unwrap_err();
        assert_eq!(
            why.to_string(),
            "Select at least two regions on each track, or one that repeats with Loop."
        );
    }
    rig.edit(|e| e.loop_clips(&ids[4..], moss_project_model::Loop::Until(3 * BAR)))
        .unwrap();
    let before = regions(&rig);
    let Joined::Now(joined) = rig.join_regions(&ids, None).unwrap() else {
        panic!("no recording is needed")
    };
    assert_eq!(joined.len(), 3);
    assert_eq!(joined[2], ids[2]);
    assert_eq!(rig.project().clip(joined[1]).unwrap().end(), 3 * BAR);
    rig.undo(moss_project_model::UndoScope::Edits).unwrap();
    assert_eq!(regions(&rig), before);
}

#[test]
fn a_join_sounds_the_same() {
    use moss_project_model::{FadeType, FlexMode, FlexPoint, PitchNote};
    let mut rig = Rig::new("A");
    let (track, first) = sing(&mut rig, 2);
    let p = rig.project();
    let file = p.recording(p.clip(first).unwrap().source).unwrap().file;
    let voice = NewRecording {
        frames: 192_000,
        beat_zero: 12_000,
        ..take(file)
    };
    let ids = rig
        .edit(|e| {
            e.set_track_flex(track, Some(FlexMode::Pitch))?;
            e.trim_right(&[(first, BAR)])?;
            let mut ids = vec![first];
            for start in [BAR, 2 * BAR + BEAT, 3 * BAR + BEAT, 4 * BAR + BEAT] {
                let id = e.add_recording(track, voice.clone(), start, start, "Voice")?;
                e.trim_right(&[(id, start + BAR)])?;
                ids.push(id);
            }
            e.set_clip_gain(&[first], -4.)?;
            e.set_clip_gain(&[ids[1]], 3.)?;
            e.set_fade_length(&[first], true, 80.)?;
            e.set_fade_length(&[first, ids[3]], false, 100.)?;
            e.set_fade_type(&[first, ids[3]], FadeType::EqP)?;
            e.set_fade_curve(&[ids[3]], false, 25)?;
            e.flex(ids[2], &[FlexPoint::new(48_000, 55_000)], "Move Hit")?;
            e.shift_pitch(ids[3], &[PitchNote::new(36_000, 60_000, 6000)], 100)?;
            Ok(ids)
        })
        .unwrap();
    let spans = rig.project().audio_spans(track);
    assert_eq!(spans[0].cross_out, FadeType::EqP);
    assert!(spans[2].flex.is_some());
    assert!(!spans[3].pitch.notes.is_empty());
    assert_eq!(spans[3].cross_out, FadeType::EqP);
    compare_join(&mut rig, &ids[..4]);
    assert_eq!(in_order(rig.project(), track)[1], ids[4]);
}

#[test]
fn a_join_preserves_loops_and_reverse() {
    let mut rig = Rig::new("A");
    let (track, first) = sing(&mut rig, 2);
    let last = rig
        .edit(|e| {
            let last = e.split_clips(&[first], BAR)?[0];
            e.move_clips(&[to(last, track, 2 * BAR)])?;
            e.loop_clips(&[first], moss_project_model::Loop::UntilNext)?;
            e.set_region_reverse(&[last], true)?;
            Ok(last)
        })
        .unwrap();
    assert_eq!(rig.project().clip(first).unwrap().repeats_until, 2 * BAR);
    compare_join(&mut rig, &[first, last]);
}

/// Between two others that it can cross into, once with a last repetition that is cut off.
#[test]
fn a_join_of_one_looped_recording_sounds_the_same() {
    use moss_project_model::{Bpm, FadeType, FlexMode, FlexPoint, Loop, PitchNote};
    for case in [
        "plain",
        "fades",
        "tempo",
        "followed tempo",
        "edits",
        "crossfades",
    ] {
        let mut rig = Rig::new("A");
        let (track, before) = sing(&mut rig, 4);
        let end = match case {
            "plain" | "crossfades" => 3 * BAR,
            _ => 3 * BAR + BEAT / 2,
        };
        let clip = rig.edit(|e| {
            let clip = e.split_clips(&[before], BAR)?[0];
            let after = e.split_clips(&[clip], 2 * BAR)?[0];
            e.move_clips(&[to(after, track, end)])?;
            e.rename_clips(&[clip], "Take 3")?;
            e.loop_clips(&[clip], Loop::UntilNext)?;
            let slower = Bpm::new(100.).unwrap();
            match case {
                "plain" => {}
                "fades" => {
                    e.set_clip_gain(&[clip], -4.)?;
                    e.set_fade_length(&[clip], true, 80.)?;
                    e.set_fade_length(&[clip], false, 100.)?;
                    e.set_fade_curve(&[clip], false, 25)?;
                    e.set_region_reverse(&[clip], true)?;
                }
                "tempo" => drop(e.write_tempo(&[(2 * BAR + BEAT, slower, None)])?),
                "followed tempo" => {
                    e.set_follow_tempo(&[clip], true)?;
                    e.write_tempo(&[(2 * BAR + BEAT, slower, None)])?;
                }
                "edits" => {
                    e.set_track_flex(track, Some(FlexMode::Pitch))?;
                    e.flex(clip, &[FlexPoint::new(120_000, 127_000)], "Move Hit")?;
                    e.shift_pitch(clip, &[PitchNote::new(130_000, 150_000, 6000)], 100)?;
                }
                _ => {
                    e.set_clip_gain(&[clip], -3.)?;
                    e.set_fade_length(&[before, clip], false, 120.)?;
                    e.set_fade_type(&[before, clip], FadeType::EqP)?;
                }
            }
            Ok(clip)
        });
        println!("{case}");
        let clip = clip.unwrap();
        assert_eq!(rig.project().clip(clip).unwrap().repeats_until, end);
        compare_join(&mut rig, &[clip]);
        let joined = in_order(rig.project(), track)[1];
        let joined = rig.project().clip(joined).unwrap();
        assert_eq!((joined.start, joined.end()), (BAR, end));
        assert_eq!((&*joined.name, joined.looped), ("Take 3", Loop::Off));
        assert_eq!(rig.project().clips().count(), 3);
    }
}

#[test]
fn a_looped_comp_joins_with_all_its_repetitions() {
    let mut rig = Rig::new("A");
    let voice = take_folder(&mut rig);
    comp(&mut rig, voice, &[(BEAT, 2 * BEAT, Some(0))]);
    let end = moss_project_model::Loop::Until(2 * BAR + BEAT / 2);
    rig.edit(|e| e.loop_clips(&[voice], end)).unwrap();
    compare_join(&mut rig, &[voice]);
}

/// The short crossfade there would need sound behind the end of the new region.
#[test]
fn a_loop_that_ends_on_a_seam_of_its_comp_asks_for_another_end() {
    let mut rig = Rig::new("A");
    let voice = take_folder(&mut rig);
    comp(&mut rig, voice, &[(BEAT, 2 * BEAT, Some(0))]);
    let seam = moss_project_model::Loop::Until(BAR + 2 * BEAT);
    rig.edit(|e| e.loop_clips(&[voice], seam)).unwrap();
    for result in [
        rig.join_regions(&[voice], None),
        rig.flatten_and_merge(&[voice], None),
    ] {
        let why = result.unwrap_err().to_string();
        assert!(
            why.starts_with("The loop ends where the comp changes takes."),
            "{why}"
        );
    }
}

/// Another region shows the same recording. It keeps its loop.
#[test]
fn a_looped_region_joins_in_one_step_with_a_pair_on_another_track() {
    use moss_project_model::Loop;
    let mut rig = Rig::new("A");
    let pair = pair_to_join(&mut rig);
    let (track, looped) = sing(&mut rig, 1);
    let other = rig.edit(|e| {
        e.loop_clips(&[looped], Loop::Until(3 * BAR))?;
        let other = e.copy_clips(&[to(looped, track, 4 * BAR)], true)?[0];
        e.loop_clips(&[other], Loop::Until(6 * BAR))?;
        Ok(other)
    });
    let other = other.unwrap();
    let (before, sound) = (regions(&rig), bounce(&mut rig));
    let ids = [pair[0], looped, pair[1]];
    let id = start_join(&mut rig, &ids);
    let why = rig.join_regions(&[looped], None).unwrap_err();
    assert_eq!(why.to_string(), "These regions are being joined already.");
    let done = finish_join(&mut rig, id).unwrap();
    assert_eq!((done.regions.len(), done.recordings.len()), (2, 2));
    assert_every_sample(&sound, &bounce(&mut rig));
    let kept = before.iter().find(|clip| clip.id == other).unwrap();
    assert_eq!(rig.project().clip(other), Some(kept));
    rig.undo(moss_project_model::UndoScope::Edits).unwrap();
    assert_eq!(regions(&rig), before);
}

#[test]
fn a_join_stops_if_the_loop_ends_somewhere_else_meanwhile() {
    use moss_project_model::Loop;
    let mut rig = Rig::new("A");
    let (_, clip) = sing(&mut rig, 1);
    rig.edit(|e| e.loop_clips(&[clip], Loop::Until(3 * BAR)))
        .unwrap();
    let id = start_join(&mut rig, &[clip]);
    rig.tick();
    rig.edit(|e| e.loop_clips(&[clip], Loop::Until(2 * BAR)))
        .unwrap();
    let before = rig.project().clone();
    let why = finish_join(&mut rig, id).unwrap_err();
    assert!(
        why.ends_with("The regions changed. Join them again."),
        "{why}"
    );
    assert_eq!(rig.project(), &before);
}

#[test]
fn a_join_keeps_the_crossing_from_the_left() {
    let mut rig = Rig::new("A");
    let (_, outside) = sing(&mut rig, 3);
    let pair = rig
        .edit(|e| {
            let a = e.split_clips(&[outside], BAR)?[0];
            let b = e.split_clips(&[a], 2 * BAR)?[0];
            e.set_clip_gain(&[a], -3.)?;
            e.set_fade_type(&[outside], moss_project_model::FadeType::XS)?;
            e.set_fade_length(&[outside], false, 150.)?;
            e.set_fade_length(&[b], false, 80.)?;
            Ok([a, b])
        })
        .unwrap();
    compare_join(&mut rig, &pair);
}

/// The two edges lie between frames, so that the second one falls on another frame if
/// the song is counted from the first.
#[test]
fn a_join_keeps_the_frame_of_each_cut_across_a_tempo_change() {
    for changes in [false, true] {
        let mut rig = Rig::new("A");
        let (_, first) = sing(&mut rig, 2);
        let last = rig.edit(|e| {
            e.set_follow_tempo(&[first], true)?;
            e.trim_left(&[(first, BEAT + 1)])?;
            let last = e.split_clips(&[first], BAR + 2)?[0];
            e.set_clip_gain(&[last], -3.)?;
            if changes {
                let slower = moss_project_model::Bpm::new(103.).unwrap();
                e.write_tempo(&[(2 * BEAT, slower, None)])?;
            }
            Ok(last)
        });
        compare_join(&mut rig, &[first, last.unwrap()]);
    }
}

#[test]
fn a_join_of_the_left_half_keeps_the_cut_inaudible() {
    let mut rig = Rig::new("A");
    let (track, earlier) = sing(&mut rig, 3);
    let left = rig
        .edit(|e| {
            let left = e.split_clips(&[earlier], BAR)?[0];
            e.split_clips(&[left], 2 * BAR)?;
            e.set_clip_gain(&[earlier], -6.)?;
            Ok(left)
        })
        .unwrap();
    assert_eq!(rig.project().audio_spans(track).len(), 2);
    compare_join(&mut rig, &[earlier, left]);
}

fn pair_to_join(rig: &mut Rig) -> [ClipId; 2] {
    let (_, a) = sing(rig, 1);
    let b = rig.edit(|e| e.split_clips(&[a], BAR / 2)).unwrap()[0];
    rig.edit(|e| e.set_clip_gain(&[b], -6.)).unwrap();
    [a, b]
}

#[test]
fn a_join_of_mono_audio_writes_one_channel() {
    let mut rig = Rig::new("A");
    let path = rig.folder().join("Mono.wav");
    write_wav(&path, &vec![0.25; 96_000], 48_000., 1, Format::Float32).unwrap();
    let store = Store::open(rig.song().join("files")).unwrap();
    let file = FileHash(store.put_file(path).unwrap().0);
    let ids = rig
        .edit(|e| {
            let track = e.add_track(TrackKind::Audio, "Voice", None)?;
            let a = e.add_recording(track, take(file), 0, 0, "A")?;
            let b = e.add_recording(track, take(file), BAR, BAR, "B")?;
            Ok([a, b])
        })
        .unwrap();
    let before = bounce(&mut rig);
    let id = start_join(&mut rig, &ids);
    let hash = finish_join(&mut rig, id).unwrap().recordings[0];
    let wav = std::fs::read(store.path(&moss_media_files::Hash(hash.0)).unwrap()).unwrap();
    assert_eq!(&wav[22..24], &1u16.to_le_bytes());
    assert_every_sample(&before, &bounce(&mut rig));
}

#[test]
fn joining_two_tracks_is_one_edit_even_when_only_one_needs_a_file() {
    let mut rig = Rig::new("A");
    let [a, b] = pair_to_join(&mut rig);
    let voice = rig.project().clip(a).unwrap().track;
    let (other, c) = sing(&mut rig, 1);
    let d = rig.edit(|e| e.split_clips(&[c], BAR / 2)).unwrap()[0];
    let before = regions(&rig);
    let id = start_join(&mut rig, &[d, c, b, a]);
    assert_eq!(regions(&rig), before);
    let done = finish_join(&mut rig, id).unwrap();
    assert_eq!(done.tracks, [voice, other]);
    assert_eq!(done.regions.len(), 2);
    assert_eq!(done.recordings.len(), 1);
    assert_eq!(
        rig.undo(moss_project_model::UndoScope::Edits).unwrap(),
        "Join Regions"
    );
    assert_eq!(regions(&rig), before);
}

#[test]
fn a_join_cannot_be_queued_twice_and_can_be_cancelled() {
    let mut rig = Rig::new("A");
    let ids = pair_to_join(&mut rig);
    let before = rig.project().clone();
    let id = start_join(&mut rig, &ids);
    let why = rig.join_regions(&ids, None).unwrap_err();
    assert_eq!(why.to_string(), "These regions are being joined already.");
    rig.tick();
    assert!(rig.join_progress(id).is_some());
    assert!(rig.cancel(id));
    assert_eq!(
        finish_join(&mut rig, id).unwrap_err(),
        "The join was cancelled."
    );
    assert_eq!(rig.project(), &before);
}

#[test]
fn a_join_stops_if_a_region_is_edited_or_undone() {
    for undo in [false, true] {
        let mut rig = Rig::new("A");
        let ids = pair_to_join(&mut rig);
        let id = start_join(&mut rig, &ids);
        rig.tick();
        if undo {
            rig.undo(moss_project_model::UndoScope::Edits).unwrap();
        } else {
            rig.edit(|e| e.set_clip_gain(&ids[..1], 3.)).unwrap();
        }
        let before = rig.project().clone();
        let why = finish_join(&mut rig, id).unwrap_err();
        assert_eq!(
            why,
            "The regions were not joined. The regions changed. Join them again."
        );
        assert!(rig.notices().contains(&why));
        assert_eq!(rig.project(), &before);
    }
}

#[test]
fn a_join_refuses_a_missing_recording_at_once() {
    let mut rig = Rig::new("A");
    let ids = rig
        .edit(|e| {
            let t = e.add_track(TrackKind::Audio, "Voice", None)?;
            let a = e.add_recording(t, take(FileHash([71; 32])), 0, 0, "Verse")?;
            let b = e.add_recording(t, take(FileHash([72; 32])), BAR, BAR, "Chorus")?;
            Ok([a, b])
        })
        .unwrap();
    let why = rig.join_regions(&ids, None).unwrap_err().to_string();
    assert!(why.contains("Recording “Verse” is missing"), "{why}");
}

#[test]
fn a_join_does_not_interrupt_playback() {
    let mut rig = Rig::new("A");
    let ids = pair_to_join(&mut rig);
    let step = Duration::from_millis(100);
    rig.tick();
    rig.advance(step);
    rig.play_from(0);
    let before: Vec<_> = (0..3).flat_map(|_| rig.advance(step)).collect();
    rig.stop();
    rig.advance(step);
    rig.play_from(0);
    let mut heard = rig.advance(step);
    let id = start_join(&mut rig, &ids);
    rig.tick();
    heard.extend(rig.advance(step));
    support::wait_for_message([&mut rig], "the new plan", |[r]| {
        !r.jobs().iter().any(|j| j.name == "Joined Regions")
    });
    rig.take_finished_job(id).unwrap().unwrap();
    assert!(rig.transport().playing);
    heard.extend(rig.advance(step));
    assert!(heard.chunks(960).all(|block| peak(block) > 0.01));
    assert!(difference(&before, &heard) < 1e-6);
}

fn take_folder(rig: &mut Rig) -> ClipId {
    use moss_project_model::{NewTake, NewTakes};
    let (track, clip) = sing(rig, 2);
    let p = rig.project();
    let file = p.recording(p.clip(clip).unwrap().source).unwrap().file;
    let takes = NewTakes {
        file,
        frames: 192_000,
        bpm: Default::default(),
        takes: [0., 96_000.]
            .map(|frame| NewTake {
                start: 0,
                end: BAR,
                frame,
            })
            .to_vec(),
    };
    rig.edit(|e| {
        e.delete_clips(&[clip])?;
        let id = e.record_takes(track, &takes, "Voice")?[0];
        e.rename_clips(&[id], "Verse")?;
        Ok(id)
    })
    .unwrap()
}

#[test]
fn a_whole_take_merges_at_once_with_the_folder_name() {
    let mut rig = Rig::new("A");
    let folder = take_folder(&mut rig);
    let source = rig.project().clip(folder).unwrap().source;
    let Joined::Now(ids) = rig.flatten_and_merge(&[folder], None).unwrap() else {
        panic!("a whole take needs no recording")
    };
    assert_eq!(ids, [folder]);
    let clip = rig.project().clip(folder).unwrap();
    assert_eq!((clip.name.as_str(), clip.source), ("Verse", source));
    assert!(clip.chosen.is_none());
}

#[test]
fn a_comp_merges_into_one_region() {
    let mut rig = Rig::new("A");
    let folder = take_folder(&mut rig);
    let p = rig.project();
    let c = p.clip(folder).unwrap();
    let take = p.takes_of(c).unwrap().takes[0].id;
    let stroke = moss_project_model::Stroke {
        start: 0,
        end: BAR / 2,
        take: Some(take),
    };
    rig.edit(|e| e.comp(folder, &[stroke])).unwrap();
    let before = bounce(&mut rig);
    let Joined::Later(id) = rig.flatten_and_merge(&[folder], None).unwrap() else {
        panic!("a comp needs a recording")
    };
    let done = finish_join(&mut rig, id).unwrap();
    assert_eq!(done.recordings.len(), 1);
    let [new] = done.regions[..] else { panic!() };
    let clip = rig.project().clip(new).unwrap();
    assert!(clip.chosen.is_none());
    assert_eq!(clip.name, "Verse");
    assert_eq!(rig.project().clips().count(), 1);
    assert_every_sample(&before, &bounce(&mut rig));
    assert_eq!(
        rig.undo(moss_project_model::UndoScope::Edits).unwrap(),
        "Flatten and Merge"
    );
    assert!(rig.project().clip(folder).unwrap().chosen.is_some());
}

/// Three parts of a comp, two of them joined. The third keeps its seam.
#[test]
fn a_join_keeps_the_seam_to_a_part_that_stays() {
    for which in [0..2, 1..3] {
        let mut rig = Rig::new("A");
        let folder = take_folder(&mut rig);
        let p = rig.project();
        let first = p.takes_of(p.clip(folder).unwrap()).unwrap().takes[0].id;
        let stroke = moss_project_model::Stroke {
            start: BEAT,
            end: 2 * BEAT + 7,
            take: Some(first),
        };
        let parts = rig.edit(|e| {
            e.comp(folder, &[stroke])?;
            let parts = e.flatten_takes(&[folder])?;
            e.set_clip_gain(&parts[1..2], -5.)?;
            Ok(parts)
        });
        let parts = parts.unwrap();
        assert_eq!(parts.len(), 3);
        compare_join(&mut rig, &parts[which]);
    }
}

/// Both halves belong to one folder, but another take begins right at the cut.
#[test]
fn a_join_keeps_a_crossing_between_two_takes_of_a_folder() {
    let mut rig = Rig::new("A");
    let folder = take_folder(&mut rig);
    let p = rig.project();
    let first = p.takes_of(p.clip(folder).unwrap()).unwrap().takes[0].id;
    let stroke = moss_project_model::Stroke {
        start: 0,
        end: BAR / 2,
        take: Some(first),
    };
    let right = rig.edit(|e| {
        e.comp(folder, &[stroke])?;
        let right = e.split_clips(&[folder], BAR / 2)?[0];
        e.set_fade_length(&[folder], false, 100.)?;
        e.set_fade_type(&[folder], moss_project_model::FadeType::EqP)?;
        Ok(right)
    });
    compare_join(&mut rig, &[folder, right.unwrap()]);
}

/// A copied section can begin and end in the middle of a fade.
#[test]
fn a_join_keeps_the_rest_of_a_fade_that_was_cut() {
    let mut rig = Rig::new("A");
    let (track, clip) = sing(&mut rig, 2);
    let pair = rig.edit(|e| {
        e.set_fade_length(&[clip], true, 1000.)?;
        e.set_fade_length(&[clip], false, 1000.)?;
        e.add_song_section("Before", BEAT)?;
        let part = e.add_song_section("Part", 2 * BAR - 2 * BEAT)?;
        e.add_song_section("After", BEAT)?;
        e.copy_song_sections(&[part], None)?;
        let copy = in_order(e.project(), track)[1];
        let right = e.split_clips(&[copy], 3 * BAR)?[0];
        e.set_clip_gain(&[right], -3.)?;
        Ok([copy, right])
    });
    let pair = pair.unwrap();
    let spans = rig.project().audio_spans(track);
    assert!(spans[1].fade_in_before_ms > 0. && spans[2].fade_out_after_ms > 0.);
    compare_join(&mut rig, &pair);
}

/// The fade of the first part goes on in the others. Playback gives it to the new region,
/// so it must not be in the file, too.
#[test]
fn a_join_does_not_take_half_of_a_fade_twice() {
    for (parts, fades_in) in [(1..3, true), (0..2, false)] {
        let mut rig = Rig::new("A");
        let folder = take_folder(&mut rig);
        let stroke = (BEAT, 2 * BEAT, Some(0));
        rig.edit(|e| e.set_fade_length(&[folder], fades_in, 1800.))
            .unwrap();
        comp(&mut rig, folder, &[stroke]);
        let all = rig.edit(|e| e.flatten_takes(&[folder])).unwrap();
        compare_join(&mut rig, &all[parts]);
        rig.undo(moss_project_model::UndoScope::Edits).unwrap();
        compare_join(&mut rig, &all);
    }
}

#[test]
fn a_join_keeps_its_part_of_a_fade_on_the_other_half() {
    for fades_in in [true, false] {
        let mut rig = Rig::new("A");
        let (track, first) = sing(&mut rig, 3);
        let ids = rig.edit(|e| {
            let faded = e.split_clips(&[first], if fades_in { 0 } else { BAR } + BAR / 2)?[0];
            let faded = if fades_in { first } else { faded };
            e.set_clip_gain(&[faded], -3.)?;
            e.set_fade_length(&[faded], fades_in, 900.)?;
            e.split_clips(&[faded], if fades_in { BEAT } else { 3 * BAR - BEAT })?;
            Ok(in_order(e.project(), track))
        });
        let ids = ids.unwrap();
        assert_eq!(ids.len(), 3);
        let pair = if fades_in { &ids[1..] } else { &ids[..2] };
        compare_join(&mut rig, pair);
    }
}

/// The same cut from the other side: what stays would lose its part of the fade.
#[test]
fn a_join_cannot_take_a_fade_away_from_the_other_half() {
    for fades_in in [true, false] {
        let mut rig = Rig::new("A");
        let (track, first) = sing(&mut rig, 3);
        let ids = rig.edit(|e| {
            let last = e.split_clips(&[first], if fades_in { 2 * BAR } else { BAR })?[0];
            let faded = if fades_in { last } else { first };
            e.set_fade_length(&[faded], fades_in, 900.)?;
            e.split_clips(&[faded], if fades_in { 2 * BAR + BEAT } else { BAR - BEAT })?;
            Ok(in_order(e.project(), track))
        });
        let ids = ids.unwrap();
        assert_eq!(ids.len(), 3);
        let pair = if fades_in { &ids[..2] } else { &ids[1..] };
        let why = rig.join_regions(pair, None).unwrap_err();
        assert_eq!(
            why.to_string(),
            "Another region would sound different. Select it too, or move it away."
        );
        compare_join(&mut rig, &ids);
    }
}

/// A crossfade that is longer than the piece next to it goes on behind the cut.
#[test]
fn a_join_cannot_take_a_crossing_away_from_the_other_half() {
    let mut rig = Rig::new("A");
    let (track, first) = sing(&mut rig, 3);
    let ids = rig.edit(|e| {
        let second = e.split_clips(&[first], BAR)?[0];
        e.set_clip_gain(&[second], -3.)?;
        e.set_fade_length(&[first], false, 1000.)?;
        e.set_fade_type(&[first], moss_project_model::FadeType::EqP)?;
        e.split_clips(&[second], BAR + BEAT / 2)?;
        Ok(in_order(e.project(), track))
    });
    let ids = ids.unwrap();
    let why = rig.join_regions(&ids[..2], None).unwrap_err();
    assert_eq!(
        why.to_string(),
        "Another region would sound different. Select it too, or move it away."
    );
    compare_join(&mut rig, &ids);
}

/// The fade of a take folder runs through several takes and over a cut.
#[test]
fn a_join_keeps_the_fade_of_half_a_comp() {
    let mut rig = Rig::new("A");
    let folder = take_folder(&mut rig);
    let p = rig.project();
    let c = p.clip(folder).unwrap();
    let (track, take) = (c.track, p.takes_of(c).unwrap().takes[0].id);
    let stroke = moss_project_model::Stroke {
        start: 0,
        end: 2 * BEAT,
        take: Some(take),
    };
    rig.edit(|e| {
        e.move_clips(&[to(folder, track, BAR)])?;
        e.set_fade_length(&[folder], false, 1800.)?;
        e.comp(folder, &[stroke])?;
        e.split_clips(&[folder], BAR + 3 * BEAT)
    })
    .unwrap();
    let before = rig.project().audio_spans(track);
    assert!(before[0].fade_out_after_ms > 0.);
    let before = bounce(&mut rig);
    let Joined::Later(id) = rig.flatten_and_merge(&[folder], None).unwrap() else {
        panic!("a comp needs a recording")
    };
    let done = finish_join(&mut rig, id).unwrap();
    assert_plays_only(&rig, &done, &[folder]);
    assert_every_sample(&before, &bounce(&mut rig));
}

#[test]
fn notes_and_recordings_do_not_join_in_one_step_if_a_file_is_needed() {
    let mut rig = Rig::new("A");
    let [a, b] = pair_to_join(&mut rig);
    let notes = rig.edit(|e| {
        let keys = e.add_track(TrackKind::Instrument, "Keys", None)?;
        let first = e.add_midi_clip(keys, 0, BAR, "A")?;
        Ok([first, e.add_midi_clip(keys, BAR, BAR, "B")?])
    });
    let [c, d] = notes.unwrap();
    let before = regions(&rig);
    let why = rig.join_regions(&[a, b, c, d], None).unwrap_err();
    assert_eq!(
        why.to_string(),
        "This makes a new recording. Join the MIDI regions separately."
    );
    assert_eq!(regions(&rig), before);
}

/// Too large for one change, so it goes out in parts like every large edit of notes.
#[test]
fn a_large_join_of_notes_is_not_refused() {
    use moss_project_model::{ControlKind, NewControl};
    let mut rig = Rig::new("A");
    let ids = rig.edit(|e| {
        let keys = e.add_track(TrackKind::Instrument, "Keys", None)?;
        let a = e.add_midi_clip(keys, 0, 128 * BAR, "A")?;
        let wheel: Vec<_> = (0..125_000)
            .map(|i| NewControl {
                tick: i * 20,
                kind: ControlKind::PitchBend,
                amount: 0.25 + (i % 2) as f32 / 4.,
                hold: Default::default(),
                bend: Default::default(),
            })
            .collect();
        let source = e.project().clip(a).unwrap().source;
        e.add_controls(source, &wheel)?;
        Ok([a, e.add_midi_clip(keys, 128 * BAR, BAR, "B")?])
    });
    let Joined::Now(joined) = rig.join_regions(&ids.unwrap(), None).unwrap() else {
        panic!("notes need no recording")
    };
    assert_eq!(joined.len(), 1);
}

#[test]
fn everybody_hears_a_joined_region_after_one_change() {
    let mut anna = Rig::new("Anna");
    let ids = pair_to_join(&mut anna);
    let mut ben = share(&mut anna);
    let before = hear_the_same(&mut anna, &mut ben);
    let steps = ben.editor().history().len();
    let id = start_join(&mut anna, &ids);
    let result = finish_join(&mut anna, id).unwrap();
    let after = hear_the_same(&mut anna, &mut ben);
    assert_every_sample(&before, &after);
    assert_eq!(ben.editor().history().len(), steps + 1);
    let clips: Vec<_> = ben.project().clips().map(|c| c.id).collect();
    assert_eq!(clips, result.regions);
}

#[test]
fn a_join_goes_on_in_the_copy_after_save_as() {
    let mut rig = Rig::new("A");
    let ids = pair_to_join(&mut rig);
    let id = start_join(&mut rig, &ids);
    rig.tick();
    let copy = rig.folder().join("Copy.moss");
    rig.save_as(&copy).unwrap();
    let file = finish_join(&mut rig, id).unwrap().recordings[0];
    let store = Store::open(copy.join("files")).unwrap();
    assert!(store.contains(&moss_media_files::Hash(file.0)));
}

#[cfg(unix)]
#[test]
fn a_join_that_cannot_be_written_changes_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let mut rig = Rig::new("A");
    let ids = pair_to_join(&mut rig);
    let before = regions(&rig);
    let files = rig.song().join("files");
    let lock = |mode| {
        std::fs::set_permissions(&files, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    lock(0o500);
    let id = start_join(&mut rig, &ids);
    let result = finish_join(&mut rig, id);
    lock(0o700);
    let why = result.unwrap_err();
    assert!(why.starts_with("The regions were not joined."), "{why}");
    assert!(
        why.ends_with("Check the free space on the disk, then join again."),
        "{why}"
    );
    assert_eq!(regions(&rig), before);
    let id = start_join(&mut rig, &ids);
    finish_join(&mut rig, id).unwrap();
}

/// Moss keeps every sound at 48 kHz, so a file from a CD keeps its length and pitch.
#[test]
fn a_join_of_a_file_from_a_cd_and_a_recording_sounds_the_same() {
    let mut rig = Rig::new("A");
    let (track, voice) = sing(&mut rig, 1);
    let samples: Vec<_> = (0..88_200)
        .map(|i| 0.4 * (f64::from(i) * 0.03).sin() as f32)
        .collect();
    let path = rig.folder().join("Riff.wav");
    write_wav(&path, &samples, 44_100., 1, Format::Pcm24).unwrap();
    rig.import_audio(&path, Some(track), BAR).unwrap();
    rig.until("the file is there", |s| {
        s.project().clips().count() == 2 && is_complete(s)
    });
    let riff = in_order(rig.project(), track)[1];
    let clip = rig.project().clip(riff).unwrap();
    assert_eq!((clip.start, clip.end()), (BAR, 2 * BAR));
    compare_join(&mut rig, &[voice, riff]);
}

#[test]
fn a_join_of_a_file_that_is_still_on_its_way_says_so() {
    let mut anna = Rig::new("Anna");
    let ids = pair_to_join(&mut anna);
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    ben.until("the voice is there", |s| {
        s.region_sound(ids[0]) == Some(RegionSound::UpToDate)
    });
    // Nobody who is online has this one.
    let track = anna.project().clip(ids[0]).unwrap().track;
    let late = anna
        .edit(|e| e.add_recording(track, take(FileHash([7; 32])), BAR, BAR, "Solo"))
        .unwrap();
    agree(&mut anna, &mut ben);
    ben.until("he knows that it is not here", |s| {
        s.file_state(FileHash([7; 32])) == FileState::Downloading(0.)
    });
    let before = ben.project().clone();
    let why = ben.join_regions(&[ids[1], late], None).unwrap_err();
    let why = why.to_string();
    assert!(
        why.starts_with("Recording “Solo” is downloading (0%). Wait and try again."),
        "{why}"
    );
    assert_eq!(ben.project(), &before);
    // The others do not wait for it.
    let id = start_join(&mut ben, &ids);
    finish_join(&mut ben, id).unwrap();
}

/// Name, person and number of uses, the newest first.
fn list(rig: &Rig) -> Vec<(FileHash, String, String, usize)> {
    let editor = rig.editor();
    let files = editor.audio_files().into_iter();
    let row = |a: moss_project_model::AudioFile| {
        let uses = a.uses();
        (a.file, a.name, editor.name_of(a.author).to_owned(), uses)
    };
    files.map(row).collect()
}

#[test]
fn the_list_has_the_joined_file_and_the_old_ones_until_undo() {
    let mut rig = Rig::new("Anna");
    let ids = pair_to_join(&mut rig);
    rig.edit(|e| e.rename_clips(&ids, "Verse")).unwrap();
    let old = file_of(&rig, ids[0]);
    let me = || "Anna".to_owned();
    assert_eq!(list(&rig), [(old, "Verse".into(), me(), 2)]);
    let id = start_join(&mut rig, &ids);
    let done = finish_join(&mut rig, id).unwrap();
    let new = done.recordings[0];
    let joined = [
        (new, "Voice".to_owned(), me(), 1),
        (old, "Verse".to_owned(), me(), 0),
    ];
    let undone = [
        (new, "Voice".to_owned(), me(), 0),
        (old, "Verse".to_owned(), me(), 2),
    ];
    let is_here = |s: &Session| {
        let mut states = [new, old].into_iter().map(|file| s.file_state(file));
        states.all(|it| matches!(it, FileState::Ready | FileState::OnDisk))
    };
    assert_eq!(list(&rig), joined);
    assert_eq!(rig.editor().audio_files()[0].regions, done.regions);
    assert!(is_here(&rig));
    rig.undo(moss_project_model::UndoScope::Edits).unwrap();
    rig.tick();
    assert_eq!(list(&rig), undone);
    assert!(is_here(&rig));
    rig.redo(moss_project_model::UndoScope::Edits).unwrap();
    rig.close();
    rig.open();
    assert_eq!(list(&rig), joined);
    rig.until("both files are found", is_here);
}

/// The file is written before the regions are compared for the last time.
#[test]
fn a_join_refused_at_the_last_moment_leaves_no_row_in_the_list() {
    let mut rig = Rig::new("Anna");
    let ids = pair_to_join(&mut rig);
    let before = list(&rig);
    let store = Store::open(rig.song().join("files")).unwrap();
    let files = || store.list().unwrap().len();
    let stored = files();
    let id = start_join(&mut rig, &ids);
    // The render begins with this tick, and nobody looks at its end before the edit.
    support::wait_for_message([&mut rig], "the render", |[s]| {
        s.jobs().iter().any(|j| j.fraction.is_some())
    });
    let start = Instant::now();
    while files() == stored {
        assert!(start.elapsed() < support::LIMIT, "no file");
        std::thread::sleep(Duration::from_millis(2));
    }
    rig.edit(|e| e.set_clip_gain(&ids[..1], 3.)).unwrap();
    let why = finish_join(&mut rig, id).unwrap_err();
    assert_eq!(
        why,
        "The regions were not joined. The regions changed. Join them again."
    );
    assert_eq!(files(), stored + 1);
    assert_eq!(list(&rig), before);
    rig.close();
    rig.open();
    assert_eq!(list(&rig), before);
    // The same join again writes the same file, and its row comes with the region.
    rig.edit(|e| e.set_clip_gain(&ids[..1], 0.)).unwrap();
    let id = start_join(&mut rig, &ids);
    let done = finish_join(&mut rig, id).unwrap();
    assert_eq!(files(), stored + 1);
    assert_eq!(list(&rig)[0].0, done.recordings[0]);
}

/// Others get a recording that no region uses only when they select it. Ben comes after the
/// join, but the song can reach him in parts. If the first one still plays the old recording,
/// he gets that, too.
#[test]
fn the_files_of_a_join_and_of_its_undo_reach_somebody_who_comes_later() {
    let mut anna = Rig::new("Anna");
    let ids = pair_to_join(&mut anna);
    let old = file_of(&anna, ids[0]);
    let before = bounce(&mut anna);
    let id = start_join(&mut anna, &ids);
    let done = finish_join(&mut anna, id).unwrap();
    let mut ben = share(&mut anna);
    let after = hear_the_same(&mut anna, &mut ben);
    assert_every_sample(&before, &after);
    ben.until("the old recording is here, or it does not come", |s| {
        !matches!(s.file_state(old), FileState::Downloading(_))
    });
    // From now on he has the whole song, and not the old recording.
    ben.close();
    let store = Store::open(ben.song().join("files")).unwrap();
    if let Some(path) = store.path(&moss_media_files::Hash(old.0)) {
        std::fs::remove_file(path).unwrap();
    }
    ben.open();
    agree(&mut anna, &mut ben);
    ben.until("he knows which files he needs", |s| {
        s.sharing().uploads == Some(0)
    });
    assert_eq!(list(&ben), list(&anna));
    let row = |file, name: &str, uses| (file, name.to_owned(), "Anna".to_owned(), uses);
    let new = done.recordings[0];
    assert_eq!(list(&ben), [row(new, "Voice", 1), row(old, "Voice", 0)]);
    // It is not missing: it comes when he selects its row, or when the song plays it again.
    assert_eq!(ben.file_state(old), FileState::Missing);
    assert!(ben.is_with_others(old));
    anna.undo(moss_project_model::UndoScope::Edits).unwrap();
    let undone = hear_the_same(&mut anna, &mut ben);
    assert_every_sample(&before, &undone);
    assert_eq!(list(&ben), [row(new, "Voice", 0), row(old, "Voice", 2)]);
    assert_eq!(list(&ben), list(&anna));
    assert!(ben.file_state(new) != FileState::Missing);
    anna.redo(moss_project_model::UndoScope::Edits).unwrap();
    assert_every_sample(&before, &hear_the_same(&mut anna, &mut ben));
}

/// His change can reach Anna before the join ends or after it.
#[test]
fn a_partner_edits_a_region_during_the_join() {
    let mut anna = Rig::new("Anna");
    let ids = pair_to_join(&mut anna);
    let mut ben = share(&mut anna);
    hear_the_same(&mut anna, &mut ben);
    let id = start_join(&mut anna, &ids);
    ben.edit(|e| e.set_clip_gain(&ids[..1], 3.)).unwrap();
    ben.until("the server has it", |s| s.sharing().unsent == 0);
    let result = finish_join(&mut anna, id);
    let is_louder = |rig: &Rig| rig.project().clip(ids[0]).map(|c| c.gain_db) == Some(3.);
    if let Ok(done) = result {
        assert_plays_only(&anna, &done, &ids);
        agree(&mut anna, &mut ben);
        anna.undo(moss_project_model::UndoScope::Edits).unwrap();
    } else {
        assert!(is_louder(&anna), "{result:?}");
    }
    agree(&mut anna, &mut ben);
    assert!(is_louder(&anna) && is_louder(&ben));
    let id = start_join(&mut anna, &ids);
    let done = finish_join(&mut anna, id).unwrap();
    hear_the_same(&mut anna, &mut ben);
    assert_plays_only(&ben, &done, &ids);
}

/// Bent lines of everything that a track can move, over its regions and through their edges.
fn bend_the_mix(rig: &mut Rig, track: TrackId) -> [Automated; 5] {
    let gain = rig.insert_effect(track, Effect::Gain, None).unwrap();
    let plugin = add_effect(rig, track, effect(), 0);
    rig.until("the plug-in", |s| s.plugin_parameters(plugin).is_some());
    let bent = |bend| Bend::new(bend).unwrap();
    rig.edit(|e| {
        let bus = e.add_track(TrackKind::Bus, "Room", None)?;
        let send = e.add_send(track, bus)?;
        let lanes = [
            (Automated::Volume(track), [-24., 0., -9.]),
            (Automated::Pan(track), [-0.8, 0.9, 0.]),
            (Automated::Level(send), [-60., -6., -20.]),
            (Automated::Knob(gain, 0), [0.4, 0.6, 0.5]),
            (Automated::Parameter(plugin, 7), [0.9, 0.1, 0.6]),
        ];
        for (of, [a, b, c]) in lanes {
            let first = (BEAT / 2, a, bent(0.9));
            let middle = (3 * BEAT + 77, b, bent(-0.7));
            e.add_course(of, &[first, middle, (7 * BEAT, c, Bend::STRAIGHT)])?;
        }
        Ok(lanes.map(|(of, _)| of))
    })
    .unwrap()
}

/// A new recording has no automation in it. That of the track stays where it is and moves the
/// new region as it moved the old ones.
#[test]
fn joined_regions_and_merged_folders_stay_under_the_bent_lines_of_the_track() {
    for case in 0..4 {
        let mut rig = Rig::new("A");
        let ids = match case {
            0 => pair_to_join(&mut rig).to_vec(),
            1 => {
                let (_, a) = sing(&mut rig, 1);
                let b = rig.edit(|e| e.split_clips(&[a], BAR / 2)).unwrap()[0];
                vec![a, b]
            }
            _ => vec![take_folder(&mut rig)],
        };
        if case == 2 {
            comp(&mut rig, ids[0], &[(0, BAR / 2, Some(0))]);
        }
        let track = rig.project().clip(ids[0]).unwrap().track;
        let lanes = bend_the_mix(&mut rig, track);
        let points = |rig: &Rig| lanes.map(|of| rig.project().points(of));
        // The second time, because a fader glides from where it was left.
        let play = |rig: &mut Rig| {
            let [_, sound] = [(); 2].map(|()| {
                rig.play_from(0);
                rig.tick();
                let sound = rig.advance(Duration::from_secs(2));
                rig.stop();
                sound
            });
            sound
        };
        let old = points(&rig);
        let (before, played) = (bounce(&mut rig), play(&mut rig));
        assert!(peak(&before) > 0.01);
        let same = |rig: &mut Rig, what: &str| {
            assert_eq!(points(rig), old, "case {case}, {what}");
            assert_every_sample(&before, &bounce(rig));
        };

        let joined = match case {
            0 | 1 => rig.join_regions(&ids, None),
            _ => rig.flatten_and_merge(&ids, None),
        };
        match joined.unwrap() {
            Joined::Now(_) => assert!(case % 2 == 1),
            Joined::Later(id) => {
                assert!(case % 2 == 0);
                finish_join(&mut rig, id).unwrap();
            }
        }
        assert_eq!(rig.project().clips().count(), 1);
        same(&mut rig, "joined");
        assert!(difference(&played, &play(&mut rig)) < 1e-6);
        rig.undo(moss_project_model::UndoScope::Edits).unwrap();
        same(&mut rig, "undone");
        rig.redo(moss_project_model::UndoScope::Edits).unwrap();
        same(&mut rig, "done again");
        rig.close();
        rig.open();
        rig.until("the joined region is loaded", is_complete);
        same(&mut rig, "opened again");
    }
}

/// Ben has no effect of Anna's. What he does to the lines neither stops her join nor goes
/// with it.
#[test]
fn a_partner_bends_the_lines_over_the_regions_during_the_join() {
    let mut anna = Rig::new("Anna");
    let ids = pair_to_join(&mut anna);
    let track = anna.project().clip(ids[0]).unwrap().track;
    let gain = add_effect(&mut anna, track, effect(), 0);
    let lanes = [
        (Automated::Volume(track), [-60., 0.]),
        (Automated::Parameter(gain, 7), [1., 0.]),
    ];
    anna.edit(|e| {
        for (of, [from, to]) in lanes {
            e.add_points(of, &[(0, from), (BAR - 1, to)])?;
        }
        Ok(())
    })
    .unwrap();
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    let straight = hear_the_same(&mut anna, &mut ben);
    let id = start_join(&mut anna, &ids);
    for (of, _) in lanes {
        let point = Point {
            bend: Bend::new(0.9).unwrap(),
            ..ben.project().points(of)[0]
        };
        ben.edit(|e| e.change_points(of, &[point], "Bend Automation"))
            .unwrap();
    }
    ben.until("the server has it", |s| s.sharing().unsent == 0);
    let done = finish_join(&mut anna, id).unwrap();
    let joined = hear_the_same(&mut anna, &mut ben);
    assert_plays_only(&ben, &done, &ids);
    assert!(difference(&joined, &straight) > 0.01);
    anna.undo(moss_project_model::UndoScope::Edits).unwrap();
    let parts = hear_the_same(&mut anna, &mut ben);
    assert_eq!(regions(&ben).len(), 2);
    assert_same_sound(&joined, &parts);
    for (of, _) in lanes {
        assert_eq!(ben.project().points(of)[0].bend.get(), 0.9);
    }
}

/// Ben has edited a region before he hears that Anna has joined it. Both have the same
/// song then, and his edit is back when she undoes the join.
#[test]
fn an_edit_that_crosses_a_join_is_there_again_after_undo() {
    let mut anna = Rig::new("Anna");
    let ids = pair_to_join(&mut anna);
    let mut ben = share(&mut anna);
    hear_the_same(&mut anna, &mut ben);
    ben.edit(|e| e.set_clip_gain(&ids[..1], 3.)).unwrap();
    let id = start_join(&mut anna, &ids);
    let done = finish_join(&mut anna, id).unwrap();
    hear_the_same(&mut anna, &mut ben);
    let clips: Vec<_> = ben.project().clips().map(|c| c.id).collect();
    assert_eq!(clips, done.regions);
    anna.undo(moss_project_model::UndoScope::Edits).unwrap();
    hear_the_same(&mut anna, &mut ben);
    assert_eq!(regions(&ben).len(), 2);
    assert_eq!(ben.project().clip(ids[0]).unwrap().gain_db, 3.);
}

/// The microphone in the room hears the same take five ms later. Together they must sound
/// as before, so neither may move against the other.
#[test]
fn a_join_keeps_two_microphones_in_phase() {
    let mut rig = Rig::new("A");
    let (near, a) = sing(&mut rig, 2);
    let p = rig.project();
    let file = p.recording(p.clip(a).unwrap().source).unwrap().file;
    let store = Store::open(rig.song().join("files")).unwrap();
    let path = store.path(&moss_media_files::Hash(file.0)).unwrap();
    let mut late = vec![0.; 480];
    late.extend(read(&path).iter().map(|s| -0.5 * s));
    late.truncate(2 * 192_000);
    let path = rig.folder().join("Room.wav");
    write_wav(&path, &late, 48_000., 2, Format::Float32).unwrap();
    let file = FileHash(store.put_file(&path).unwrap().0);
    let room = NewRecording {
        frames: 192_000,
        ..take(file)
    };
    let ids = rig.edit(|e| {
        let far = e.add_track(TrackKind::Audio, "Room", None)?;
        let b = e.add_recording(far, room, 0, 0, "Room")?;
        e.add_group("Guitar", 1, &[near, far])?;
        let right = e.split_clips(&[a, b], BAR + 11)?;
        e.set_clip_gain(&right, -4.)?;
        Ok([vec![a, b], right].concat())
    });
    let ids = ids.unwrap();
    let before = bounce(&mut rig);
    let id = start_join(&mut rig, &ids);
    let done = finish_join(&mut rig, id).unwrap();
    assert_eq!(done.recordings.len(), 2);
    assert_ne!(done.recordings[0], done.recordings[1]);
    let [a, b] = [0, 1].map(|i| rig.project().clip(done.regions[i]).unwrap());
    assert_eq!((a.start, a.length), (b.start, b.length));
    assert_every_sample(&before, &bounce(&mut rig));
}

#[test]
fn a_joined_region_is_there_after_redo_and_in_the_reopened_song() {
    let mut rig = Rig::new("A");
    let ids = pair_to_join(&mut rig);
    let before = bounce(&mut rig);
    let id = start_join(&mut rig, &ids);
    let done = finish_join(&mut rig, id).unwrap();
    assert_plays_only(&rig, &done, &ids);
    let joined = regions(&rig);
    rig.undo(moss_project_model::UndoScope::Edits).unwrap();
    assert_every_sample(&before, &bounce(&mut rig));
    rig.redo(moss_project_model::UndoScope::Edits).unwrap();
    assert_eq!(regions(&rig), joined);
    assert_every_sample(&before, &bounce(&mut rig));
    rig.close();
    rig.open();
    assert_eq!(regions(&rig), joined);
    rig.until("the joined region is loaded", is_complete);
    assert_every_sample(&before, &bounce(&mut rig));
}

#[test]
fn a_song_that_is_closed_during_a_join_keeps_its_regions() {
    let mut rig = Rig::new("A");
    let ids = pair_to_join(&mut rig);
    let before = regions(&rig);
    start_join(&mut rig, &ids);
    // The next tick could find it finished.
    rig.tick();
    let project = rig.project().clone();
    rig.close();
    rig.open();
    assert_eq!(rig.project(), &project);
    assert_eq!(regions(&rig), before);
    let id = start_join(&mut rig, &ids);
    finish_join(&mut rig, id).unwrap();
}

#[test]
fn a_silent_comp_merges_into_a_silent_region() {
    let mut rig = Rig::new("A");
    let folder = take_folder(&mut rig);
    let stroke = moss_project_model::Stroke {
        start: 0,
        end: BAR,
        take: None,
    };
    rig.edit(|e| e.comp(folder, &[stroke])).unwrap();
    let old = rig.project().clip(folder).unwrap().clone();
    let Joined::Later(id) = rig.flatten_and_merge(&[folder], None).unwrap() else {
        panic!("silence needs a recording")
    };
    let done = finish_join(&mut rig, id).unwrap();
    assert_plays_only(&rig, &done, &[folder]);
    let new = rig.project().clip(done.regions[0]).unwrap();
    assert_eq!((new.start, new.length), (old.start, old.length));
    assert_eq!(peak(&bounce(&mut rig)), 0.);
}

// ---- export and bounce in place --------------------------------------------

fn done(rig: &mut Rig) {
    rig.until("all bounces finished", |s| s.bounce_jobs().next().is_none());
}

#[test]
fn exported_tracks_add_up_even_if_muted_or_sent_to_a_bus() {
    let mut rig = Rig::new("Anna");
    let (voice, _) = sing(&mut rig, 1);
    let (keys, _) = rig.add_instrument("Voi:ce");
    play_notes(&mut rig, keys, BEAT, &[60, 64]);
    add_effect(&mut rig, keys, effect(), 95);
    let bus = rig
        .edit(|e| {
            e.rename_track(voice, "Voi/ce")?;
            e.add_points(Automated::Pan(voice), &[(0, -0.8), (BAR, 0.7)])?;
            e.add_points(Automated::Mute(voice), &[(0, 0.), (3 * BEAT, 1.)])?;
            e.set_volume(keys, -4.)?;
            e.group_into_bus(&[voice], "Bus")
        })
        .unwrap();
    let reference = bounce(&mut rig);
    rig.take_finished();
    rig.edit(|e| {
        e.set_volume(bus, -20.)?;
        e.set_volume(TrackId::OUTPUT, -12.)?;
        e.mute_tracks(&[keys], true)?;
        let send = e.add_send(keys, bus)?;
        e.set_send_level(send, 0.)
    })
    .unwrap();
    rig.solo_tracks(&[voice], true);
    let folder = rig.folder().to_owned();
    std::fs::write(folder.join("Voi-ce.wav"), b"keep").unwrap();
    let mut options = ExportOptions {
        format: Format::Float32.into(),
        ..ExportOptions::default()
    };
    options.render.include_volume_pan = true;
    let job = rig.export_tracks(&[voice, keys], &folder, options).unwrap();
    let queued = rig.export_tracks(&[voice], &folder, options).unwrap();
    assert_ne!(job, queued);
    assert_eq!(rig.bounce_jobs().next().unwrap().0, job);
    rig.edit(|e| e.delete_tracks(&[keys, voice])).unwrap();
    done(&mut rig);
    let mut finished = rig.take_finished().into_iter();
    let (id, result) = finished.next().unwrap();
    assert_eq!(id, job);
    let result = result.unwrap();
    assert_eq!(result.absent, [(keys, keys, "muted")]);
    let paths = result.files;
    assert_eq!(
        paths,
        [folder.join("Voi-ce 2.wav"), folder.join("Voi-ce 3.wav")]
    );
    assert_eq!(std::fs::read(folder.join("Voi-ce.wav")).unwrap(), b"keep");
    let a = read(&paths[0]);
    let b = read(&paths[1]);
    assert_eq!(peak(&b[..48000]), 0.);
    assert!(peak(&b) > 0.01);
    let sum: Vec<_> = a.iter().zip(b).map(|(a, b)| a + b).collect();
    assert_same_sound(&reference, &sum);
    let (id, result) = finished.next().unwrap();
    assert_eq!(id, queued);
    assert_eq!(read(&result.unwrap().files[0]), a);
}

fn with_tails() -> ExportOptions {
    let mut options = ExportOptions::default();
    options.render.include_tail = true;
    options.render.include_volume_pan = true;
    options
}

#[test]
fn stems_need_only_the_sound_of_their_own_tracks() {
    let mut anna = Rig::new("Anna");
    let (voice, _) = sing(&mut anna, 2);
    add_effect(&mut anna, voice, effect(), 128);
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    let mine = ["Lead", "Bass"].map(|name| {
        let track = ben.edit(|e| e.add_track(TrackKind::Instrument, name, None));
        let track = track.unwrap();
        ben.insert_instrument(track, moss_project_session::Instrument::Synth)
            .unwrap();
        play_notes(&mut ben, track, 0, &[60, 62, 64, 65]);
        track
    });
    // Nobody here can render what Anna's effect does to her voice.
    let folder = ben.folder().to_owned();
    let mut export = |tracks: &[TrackId]| {
        let job = ben.export_tracks(tracks, &folder, with_tails()).unwrap();
        done(&mut ben);
        ben.take_finished_job(job).unwrap()
    };
    for tracks in [&mine[..], &mine[..1]] {
        let files = export(tracks).unwrap().files;
        assert_eq!(files.len(), tracks.len());
        for file in files {
            let sound = read(&file);
            assert!(peak(&sound) > 0.01);
            assert!(peak(&sound[sound.len() - 960..]) < 1e-3, "it rings out");
        }
    }
    let why = export(&[mine[0], voice]).unwrap_err();
    assert!(why.contains("“Voice.wav” was not exported"), "{why}");
}

#[test]
fn a_stem_rings_out_where_the_mix_is_silent_already() {
    let mut rig = Rig::new("Anna");
    let (muted, _) = sing(&mut rig, 1);
    let (faded, _) = sing(&mut rig, 1);
    for track in [muted, faded] {
        rig.insert_effect(track, Effect::Reverb, None).unwrap();
    }
    rig.edit(|e| {
        e.mute_tracks(&[muted], true)?;
        let end = [(BAR / 2, 0.), (BAR - 1, moss_project_model::MIN_VOLUME_DB)];
        let end = end.map(|(tick, value)| (tick, value, Bend::STRAIGHT));
        let main = Automated::Volume(TrackId::OUTPUT);
        e.write_lines(main, BAR / 2..BAR, &end, 0., true)
    })
    .unwrap();
    assert!(bounce(&mut rig).len() < 2 * 110_000);
    rig.take_finished();
    let folder = rig.folder().to_owned();
    let job = rig.export_tracks(&[muted, faded], &folder, with_tails());
    done(&mut rig);
    let result = rig.take_finished_job(job.unwrap()).unwrap().unwrap();
    assert_eq!(result.absent, [(muted, muted, "muted")]);
    for file in result.files {
        let sound = read(&file);
        assert!(sound.len() > 2 * 150_000);
        assert!(peak(&sound[sound.len() - 960..]) < 2e-3);
    }
}

#[test]
fn in_place_keeps_the_mix_and_undo_restores_the_sources() {
    use moss_project_model::{Loop, UndoScope};
    let bent = Bend::new(0.8).unwrap();
    for baked in [false, true] {
        let mut rig = Rig::new("Anna");
        let (voice, clip) = sing(&mut rig, 1);
        let (keys, _) = rig.add_instrument("Keys");
        let line = play_notes(&mut rig, keys, BEAT, &[60, 64, 67]);
        add_effect(&mut rig, keys, effect(), 84);
        rig.edit(|e| {
            e.trim_left(&[(clip, BEAT)])?;
            e.trim_right(&[(clip, 3 * BEAT)])?;
            e.loop_clips(&[clip], Loop::Until(5 * BEAT))?;
            e.set_clip_fades(&[clip], 10., 20.)?;
            let bus = e.group_into_bus(&[keys], "Group")?;
            e.set_volume(bus, -5.)?;
            let send = e.add_send(voice, bus)?;
            let level = [(0, -14., bent), (BAR, -5., Bend::STRAIGHT)];
            e.add_course(Automated::Level(send), &level)?;
            for track in [voice, keys] {
                e.set_pan(track, -0.3)?;
                e.set_volume(track, -4.)?;
                let volume = [(0, -7., bent), (BAR, -1., Bend::STRAIGHT)];
                e.add_course(Automated::Volume(track), &volume)?;
                let pan = [(0, 0.2, bent), (BAR, -0.6, Bend::STRAIGHT)];
                e.add_course(Automated::Pan(track), &pan)?;
            }
            Ok(())
        })
        .unwrap();
        let reference = bounce(&mut rig);
        rig.take_finished();
        let before = rig.project().clone();
        let mut options = InPlaceOptions {
            files: FilesPerBounce::Track,
            ..InPlaceOptions::default()
        };
        options.render.include_volume_pan = baked;
        rig.bounce_in_place(BounceSource::Tracks(vec![voice, keys]), options)
            .unwrap();
        done(&mut rig);
        let result = rig.take_finished().pop().unwrap().1.unwrap();
        assert_eq!(result.regions.len(), 2);
        assert!(rig.project().clip(clip).unwrap().muted);
        assert!(rig.project().clip(line).unwrap().muted);
        let first = result.tracks[0];
        assert_eq!(rig.project().tracks_in_order()[1].id, first);
        let track = rig.project().track(first).unwrap();
        assert_eq!(
            (track.volume_db, track.pan),
            if baked { (0., 0.) } else { (-4., -0.3) }
        );
        assert_eq!(
            rig.project().points(Automated::Volume(first)).is_empty(),
            baked
        );
        let new = rig.project().clip(result.regions[0]).unwrap();
        assert!(new.follow_tempo);
        assert_eq!(new.start, BEAT);
        assert_eq!(
            rig.project().recording(new.source).unwrap().bpm,
            before.bpm()
        );
        assert_same_sound(&reference, &bounce(&mut rig));
        assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Bounce in Place");
        assert_eq!(rig.project().clips().count(), before.clips().count());
        assert!(!rig.project().clip(clip).unwrap().muted);
        rig.redo(UndoScope::Edits).unwrap();
        assert_same_sound(&reference, &bounce(&mut rig));
    }
}

#[test]
fn a_bounce_across_a_ramp_keeps_its_place_in_every_tempo() {
    let mut rig = Rig::new("Anna");
    let (voice, clip) = sing(&mut rig, 2);
    let (keys, _) = rig.add_instrument("Keys");
    let line = play_notes(&mut rig, keys, BAR, &[60, 64, 67]);
    add_effect(&mut rig, keys, effect(), 84);
    let bpm = |value| moss_project_model::Bpm::new(value).unwrap();
    rig.edit(|e| {
        e.trim_left(&[(clip, BEAT)])?;
        e.write_tempo(&[(BAR, bpm(120.), Some(0.3)), (2 * BAR, bpm(75.), None)])
    })
    .unwrap();
    let reference = bounce(&mut rig);
    rig.take_finished();
    let tempo = rig.project().tempo().clone();
    let seconds = tempo.frames_at((2 * BAR) as f64) / 48_000.;
    assert!(seconds > 4.2, "{seconds} s");

    let options = InPlaceOptions {
        files: FilesPerBounce::Track,
        ..InPlaceOptions::default()
    };
    rig.bounce_in_place(BounceSource::Tracks(vec![voice, keys]), options)
        .unwrap();
    // The tempo changes under the running bounce, and back again.
    let slower = rig.edit(|e| e.set_tempo_at(2 * BAR, bpm(60.)));
    slower.unwrap();
    done(&mut rig);
    let result = rig.take_finished().pop().unwrap().1.unwrap();
    for (clip, start) in result.regions.iter().zip([BEAT, BAR]) {
        let project = rig.project();
        let clip = project.clip(*clip).unwrap();
        assert_eq!((clip.start, clip.follow_tempo), (start, true));
        let recording = project.recording(clip.source).unwrap();
        assert_eq!(
            recording.tempo,
            tempo.from(start, moss_project_model::MAX_TIME)
        );
        // What was on a beat is on that beat, only later.
        assert!(project.audio_spans(clip.track)[0].flex.is_some());
    }
    rig.edit(|e| e.set_tempo_at(2 * BAR, bpm(75.))).unwrap();
    for clip in &result.regions {
        let project = rig.project();
        let track = project.clip(*clip).unwrap().track;
        assert!(project.audio_spans(track)[0].flex.is_none());
    }
    assert!(rig.project().clip(line).unwrap().muted);
    let after = bounce(&mut rig);
    // Regions end on ticks, so the very last frame of the voice can be cut a little.
    let last = 2 * 191_999;
    assert_same_sound(&reference[..last], &after[..last]);
    assert_same_sound(&reference[last + 2..], &after[last + 2..]);
}

#[test]
fn export_cycle_bypass_normalize_and_cancel() {
    let mut rig = Rig::new("Anna");
    let (track, clip) = sing(&mut rig, 1);
    add_effect(&mut rig, track, effect(), 128);
    let folder = rig.folder().join("Exports");
    std::fs::create_dir(&folder).unwrap();
    let mut options = ExportOptions {
        range: BounceRange::Cycle,
        ..ExportOptions::default()
    };
    assert!(rig.export_tracks(&[track], &folder, options).is_err());
    rig.set_cycle(Some((BEAT, 2 * BEAT)), true);
    options.render.normalize = Normalize::OverloadProtection;
    rig.export_regions(&[clip], &folder, options).unwrap();
    options.render.bypass_effects = true;
    rig.export_regions(&[clip], &folder, options).unwrap();
    options.render.normalize = Normalize::On;
    rig.export_regions(&[clip], &folder, options).unwrap();
    let id = rig.export_tracks(&[track], &folder, options).unwrap();
    assert!(rig.cancel(id));
    assert!(!rig.cancel(id));
    done(&mut rig);
    let results = rig.take_finished();
    assert!(results.iter().any(|(job, r)| *job == id && r.is_err()));
    let peaks: Vec<_> = results
        .into_iter()
        .filter_map(|(_, r)| r.ok())
        .map(|r| {
            let samples = read(&r.files[0]);
            assert_eq!(samples.len(), 48000);
            let mut meter = LevelMeter::default();
            for &[l, r] in samples.as_chunks().0 {
                meter.add(l.into(), r.into());
            }
            (peak(&samples), meter.finish().true_peak_dbtp)
        })
        .collect();
    for ((actual, _), wanted) in peaks.iter().zip([0.4 * left(128), 0.4]) {
        assert!((actual - wanted).abs() < 1e-5);
    }
    let (sample, top) = peaks[2];
    assert!(sample > 0.9 && (-0.001..=0.).contains(&top), "{peaks:?}");
    assert_eq!(peaks.len(), 3);
    assert!(!folder.join("Voice 4.wav").exists());
}

#[test]
fn tails_can_stay_hidden_and_replacement_spares_new_edits() {
    let mut rig = Rig::new("Anna");
    let (track, clip) = sing(&mut rig, 1);
    rig.insert_effect(track, Effect::Delay, None).unwrap();
    let options = InPlaceOptions {
        destination: Destination::Replace,
        tail_in_region: false,
        ..InPlaceOptions::default()
    };
    let source = BounceSource::Tracks(vec![track]);
    rig.bounce_in_place(source, options).unwrap();
    rig.edit(|e| e.rename_clips(&[clip], "Changed")).unwrap();
    done(&mut rig);
    let result = rig.take_finished().pop().unwrap().1.unwrap();
    let new = rig.project().clip(result.regions[0]).unwrap();
    assert_eq!(new.end(), BAR);
    assert!(rig.project().recording(new.source).unwrap().frames > 96000);
    assert_eq!(rig.project().clip(clip).unwrap().name, "Changed");
    assert!(!result.remarks.is_empty());
}

#[test]
fn bounce_a_partners_print_even_if_the_track_disappears() {
    let mut anna = Rig::new("Anna");
    let (track, clip) = sing(&mut anna, 1);
    add_effect(&mut anna, track, effect(), 128);
    let mut ben = share(&mut anna);
    let reference = hear_the_same(&mut anna, &mut ben);
    ben.take_finished();
    let source = BounceSource::Regions(vec![clip]);
    ben.bounce_in_place(source, InPlaceOptions::default())
        .unwrap();
    anna.edit(|e| e.delete_tracks(&[track])).unwrap();
    anna.until("deletion sent", |s| s.sharing().unsent == 0);
    until([&mut anna, &mut ben], "audio shared", |[a, b]| {
        have_the_same(a, b)
            && a.project().track(track).is_none()
            && a.project().clips().len() == 1
            && is_complete(a)
            && is_complete(b)
    });
    let result = ben.take_finished().pop().unwrap().1.unwrap();
    assert!(result.remarks.is_empty(), "{:?}", result.remarks);
    assert_eq!(
        anna.project().tracks_in_order().last().unwrap().id,
        result.tracks[0]
    );
    assert_same_sound(&reference, &bounce(&mut anna));
    assert_same_sound(&reference, &bounce(&mut ben));
}

#[test]
fn a_split_recording_exports_both_halves_and_can_replace_just_one() {
    let mut rig = Rig::new("Anna");
    let (track, first) = sing(&mut rig, 1);
    let last = rig.edit(|e| e.split_clips(&[first], BAR / 2)).unwrap()[0];
    let folder = rig.folder().join("Halves");
    std::fs::create_dir(&folder).unwrap();
    rig.export_regions(&[first, last], &folder, ExportOptions::default())
        .unwrap();
    done(&mut rig);
    let files = rig.take_finished().pop().unwrap().1.unwrap().files;
    assert_eq!(files.len(), 2);
    for path in &files {
        let samples = read(path);
        assert_eq!(samples.len(), 96_000);
        assert_loud(&samples, 0, 2, 0.4);
    }
    let options = InPlaceOptions {
        destination: Destination::Replace,
        ..InPlaceOptions::default()
    };
    rig.bounce_in_place(BounceSource::Regions(vec![last]), options)
        .unwrap();
    done(&mut rig);
    let result = rig.take_finished().pop().unwrap().1.unwrap();
    assert!(rig.project().clip(last).is_none());
    assert_eq!(rig.project().clip(first).unwrap().track, track);
    assert_eq!(
        rig.project().clip(result.regions[0]).unwrap().start,
        BAR / 2
    );
}

#[test]
fn cancelling_a_batch_or_closing_midway_publishes_nothing() {
    let mut rig = Rig::new("Anna");
    let (track, first) = sing(&mut rig, 1);
    let last = rig.edit(|e| e.split_clips(&[first], BEAT)).unwrap()[0];
    let options = InPlaceOptions {
        files: FilesPerBounce::Region,
        source: SourceAction::Delete,
        ..InPlaceOptions::default()
    };
    let id = rig
        .bounce_in_place(BounceSource::Tracks(vec![track]), options)
        .unwrap();
    rig.until("one recording staged", |s| {
        s.bounce_jobs()
            .any(|(_, job)| job.fraction.is_some_and(|f| f >= 0.5))
    });
    assert!(rig.cancel(id));
    assert_eq!(rig.project().clips().len(), 2);
    assert!(rig.project().clip(first).is_some());
    let folder = rig.folder().join("Batch");
    std::fs::create_dir(&folder).unwrap();
    rig.export_regions(&[first, last], &folder, ExportOptions::default())
        .unwrap();
    rig.until("one WAV staged", |s| {
        s.bounce_jobs()
            .any(|(_, job)| job.fraction.is_some_and(|f| f >= 0.5))
    });
    rig.close();
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), 0);
    rig.open();
    assert_eq!(rig.project().clips().len(), 2);
}

#[test]
fn a_file_created_during_export_is_left_alone_and_the_error_has_the_job_id() {
    let mut rig = Rig::new("Anna");
    let (track, _) = sing(&mut rig, 1);
    let folder = rig.folder().join("Race");
    std::fs::create_dir(&folder).unwrap();
    let id = rig
        .export_tracks(&[track], &folder, ExportOptions::default())
        .unwrap();
    let path = folder.join("Voice.wav");
    std::fs::write(&path, b"keep me").unwrap();
    done(&mut rig);
    assert_eq!(std::fs::read(&path).unwrap(), b"keep me");
    let (completed, error) = rig.take_finished().pop().unwrap();
    assert_eq!(id, completed);
    assert!(error.is_err());
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), 1);
}

#[test]
fn bouncing_two_of_three_adjacent_regions_leaves_out_the_first() {
    let mut rig = Rig::new("Anna");
    let (_, first) = sing(&mut rig, 1);
    let middle = rig.edit(|e| e.split_clips(&[first], BEAT)).unwrap()[0];
    let last = rig.edit(|e| e.split_clips(&[middle], 2 * BEAT)).unwrap()[0];
    let source = BounceSource::Regions(vec![middle, last]);
    rig.bounce_in_place(source, InPlaceOptions::default())
        .unwrap();
    done(&mut rig);
    let result = rig.take_finished().pop().unwrap().1.unwrap();
    assert_eq!(result.regions.len(), 1);
    assert_eq!(rig.project().clip(result.regions[0]).unwrap().start, BEAT);
    assert!(!rig.project().clip(first).unwrap().muted);
    assert!(rig.project().clip(middle).unwrap().muted);
    assert!(rig.project().clip(last).unwrap().muted);
    let samples = bounce(&mut rig);
    assert_loud(&samples, 1, 2, 0.4);
    assert_loud(&samples, 3, 4, 0.4);
}

#[test]
fn last_parameter_change_belongs_to_the_bounce() {
    let mut rig = Rig::new("Anna");
    let (track, clip) = sing(&mut rig, 1);
    let slot = add_effect(&mut rig, track, effect(), 0);
    let old = rig.project().slot(slot).unwrap().state;
    rig.set_plugin_parameter(slot, 7, 0.4).unwrap();
    rig.bounce_in_place(BounceSource::Regions(vec![clip]), InPlaceOptions::default())
        .unwrap();
    done(&mut rig);
    let result = rig.take_finished().pop().unwrap().1.unwrap();
    assert_ne!(rig.project().slot(slot).unwrap().state, old);
    assert!(
        rig.project().clip(clip).unwrap().muted,
        "{:?}",
        result.remarks
    );
    assert_loud(&bounce(&mut rig), 0, 2, 0.4 * left(102));
}

#[test]
fn a_tail_and_a_deleted_region_do_not_extend_loops() {
    use moss_project_model::{Loop, UndoScope};
    let mut rig = Rig::new("Anna");
    let (_, drums) = sing(&mut rig, 1);
    let (_, intro) = sing(&mut rig, 2);
    let last = rig
        .edit(|e| {
            e.trim_right(&[(drums, BEAT), (intro, BAR)])?;
            let last = e.split_clips(&[intro], 2 * BEAT)?[0];
            e.loop_clips(&[drums, intro], Loop::UntilNext)?;
            Ok(last)
        })
        .unwrap();
    let options = InPlaceOptions {
        source: SourceAction::Delete,
        ..Default::default()
    };
    rig.bounce_in_place(BounceSource::Regions(vec![last]), options)
        .unwrap();
    done(&mut rig);
    assert!(rig.project().end() > BAR);
    assert!(rig.project().clip(last).is_none());
    for (id, end) in [(drums, BAR), (intro, 2 * BEAT)] {
        assert_eq!(rig.project().clip(id).unwrap().repeats_until, end);
    }
    rig.undo(UndoScope::Edits).unwrap();
    assert!(rig.project().clip(last).is_some());
    assert_eq!(rig.project().clip(drums).unwrap().looped, Loop::UntilNext);
}

#[test]
fn partner_mix_and_queued_loop_survive_a_bounce() {
    use moss_project_model::Loop;
    let mut anna = Rig::new("Anna");
    let (voice, clip) = sing(&mut anna, 2);
    let (_, drums) = sing(&mut anna, 1);
    let slot = add_effect(&mut anna, voice, effect(), 0);
    anna.edit(|e| {
        e.trim_right(&[(clip, BAR), (drums, BEAT)])?;
        e.loop_clips(&[drums], Loop::UntilNext)
    })
    .unwrap();
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    anna.set_plugin_parameter(slot, 7, 0.4).unwrap();
    for id in [clip, drums] {
        anna.bounce_in_place(BounceSource::Regions(vec![id]), InPlaceOptions::default())
            .unwrap();
    }
    ben.edit(|e| {
        e.rename_track(voice, "Lead")?;
        e.set_volume(voice, -6.)
    })
    .unwrap();
    ben.until("Ben sent his edits", |s| s.sharing().unsent == 0);
    done(&mut anna);
    agree(&mut anna, &mut ben);
    let finished = anna.take_finished();
    let first = finished[0].1.as_ref().unwrap();
    assert_eq!(ben.project().track(voice).unwrap().name, "Lead");
    assert_eq!(ben.project().track(first.tracks[0]).unwrap().volume_db, -6.);
    for id in [clip, drums] {
        assert!(ben.project().clip(id).unwrap().muted);
    }
    assert_eq!(ben.project().clip(drums).unwrap().repeats_until, BAR);
}

#[test]
fn only_the_heard_parts_go_in_place_and_uncovered_sound_is_named() {
    for top in [false, true] {
        let mut rig = Rig::new("Anna");
        let (track, a) = sing(&mut rig, 1);
        let b = rig
            .edit(|e| {
                let b = e.copy_clips(&[to(a, track, BEAT)], false)?[0];
                e.trim_right(&[(b, 2 * BEAT)])?;
                e.rename_clips(&[a], "Underneath")?;
                Ok(b)
            })
            .unwrap();
        let source = BounceSource::Regions(vec![if top { b } else { a }]);
        rig.bounce_in_place(source, InPlaceOptions::default())
            .unwrap();
        done(&mut rig);
        let result = rig.take_finished().pop().unwrap().1.unwrap();
        if top {
            assert!(result.remarks.iter().any(|r| r.contains("Underneath")));
            assert!(!rig.project().clip(a).unwrap().muted);
        } else {
            let path = Store::open(rig.song().join("files"))
                .unwrap()
                .path(&moss_media_files::Hash(result.recordings[0].0))
                .unwrap();
            let audio = read(&path);
            assert_eq!(peak(&audio[50_000..94_000]), 0.);
            assert_loud(&audio, 2, 3, 0.4);
        }
    }
}

#[test]
fn an_effect_that_fails_while_settling_is_skipped() {
    let mut rig = Rig::new("Anna");
    let (track, _) = sing(&mut rig, 1);
    let slot = add_effect(&mut rig, track, effect(), 0);
    let folder = rig.folder().to_owned();
    rig.export_tracks(&[track], &folder, ExportOptions::default())
        .unwrap();
    rig.plugin().crash();
    done(&mut rig);
    assert!(matches!(
        rig.slot_state(slot).status,
        SlotStatus::Crashed(_)
    ));
    let result = rig.take_finished().pop().unwrap().1.unwrap();
    assert!(result.remarks.join(" ").contains("Fake Gain"));
    assert_loud(&read(&result.files[0]), 0, 2, 0.4);
}

#[test]
fn combined_regions_keep_each_tracks_mix() {
    for muted in [0, 1, 2] {
        let mut rig = Rig::new("Anna");
        let (a, first) = sing(&mut rig, 1);
        let (b, second) = sing(&mut rig, 1);
        rig.edit(|e| {
            e.set_volume(a, -18.)?;
            e.set_pan(a, -0.5)?;
            e.add_points(Automated::Pan(b), &[(0, 0.2), (BAR, 0.9)])?;
            e.add_points(Automated::Volume(b), &[(0, -12.), (BAR, -3.)])?;
            if muted > 0 {
                e.mute_tracks(&[a, b][..muted], true)?;
            }
            Ok(())
        })
        .unwrap();
        let reference = bounce(&mut rig);
        rig.take_finished();
        rig.bounce_in_place(
            BounceSource::Regions(vec![first, second]),
            InPlaceOptions::default(),
        )
        .unwrap();
        done(&mut rig);
        let result = rig.take_finished().pop().unwrap().1.unwrap();
        let track = rig.project().track(result.tracks[0]).unwrap();
        assert_eq!(
            (track.volume_db, track.pan, track.muted),
            (0., 0., muted == 2)
        );
        assert!(rig.project().clip(first).unwrap().muted);
        assert_same_sound(&reference, &bounce(&mut rig));
    }
}

#[test]
fn cycle_ignores_a_failed_stretch_after_it() {
    use moss_project_model::Bpm;
    let mut rig = Rig::new("Anna");
    let (track, clip) = sing(&mut rig, 1);
    let rec = (rig.project())
        .recording(rig.project().clip(clip).unwrap().source)
        .unwrap()
        .clone();
    rig.edit(|e| {
        e.set_bpm(Bpm::new(250.).unwrap())?;
        e.add_recording(
            track,
            NewRecording {
                file: rec.file,
                frames: rec.frames,
                beat_zero: 0,
                bpm: Bpm::new(60.),
                follow_tempo: true,
            },
            40 * BAR,
            40 * BAR,
            "Late",
        )
    })
    .unwrap();
    rig.set_cycle(Some((0, BEAT)), true);
    let folder = rig.folder().to_owned();
    rig.export_tracks(&[track], &folder, ExportOptions::default())
        .unwrap();
    rig.bounce(
        &folder.join("Cycle.wav"),
        BounceRange::Cycle,
        Format::Float32,
    )
    .unwrap();
    rig.export_tracks(
        &[track],
        &folder,
        ExportOptions {
            range: BounceRange::Cycle,
            ..Default::default()
        },
    )
    .unwrap();
    done(&mut rig);
    let mut results = rig.take_finished().into_iter();
    assert!(results.next().unwrap().1.unwrap_err().contains("stretch"));
    for (_, result) in results {
        assert!(peak(&read(&result.unwrap().files[0])) > 0.1);
    }
}

#[test]
fn queued_names_share_case_and_unicode_reservations() {
    let mut rig = Rig::new("Anna");
    let (a, _) = sing(&mut rig, 1);
    let (b, _) = sing(&mut rig, 1);
    let folder = rig.folder().join("Stems");
    std::fs::create_dir(&folder).unwrap();
    rig.export_tracks(&[a], &folder, ExportOptions::default())
        .unwrap();
    rig.edit(|e| e.rename_track(a, "voice")).unwrap();
    rig.export_tracks(&[a], &folder, ExportOptions::default())
        .unwrap();
    rig.edit(|e| {
        e.rename_track(a, "Café")?;
        e.rename_track(b, "Cafe\u{301}")
    })
    .unwrap();
    rig.export_tracks(&[a, b], &folder, ExportOptions::default())
        .unwrap();
    done(&mut rig);
    let files: Vec<_> = rig
        .take_finished()
        .into_iter()
        .flat_map(|(_, r)| r.unwrap().files)
        .collect();
    assert_eq!(files[1], folder.join("voice 2.wav"));
    assert_eq!(files[3], folder.join("Cafe\u{301} 2.wav"));
}

/// Tracks with one region each, which needs no reading of audio.
fn stems(rig: &mut Rig, names: &[&str]) -> Vec<TrackId> {
    let stem = |name: &&str| {
        let (track, _) = rig.add_instrument(name);
        (rig.edit(|e| e.add_midi_clip(track, 0, 4 * BEAT, ""))).unwrap();
        track
    };
    names.iter().map(stem).collect()
}

fn file_names(rig: &mut Rig) -> Vec<String> {
    done(rig);
    let (_, result) = rig.take_finished().pop().unwrap();
    let files = result.unwrap().files;
    let name = |file: &PathBuf| file.file_name().unwrap().to_str().unwrap().to_owned();
    files.iter().map(name).collect()
}

#[test]
fn exported_files_have_the_names_that_were_shown() {
    let mut rig = Rig::new("Anna");
    // The mix in front of the stems has no file, so it takes no name away.
    let tracks = stems(&mut rig, &["Voice", "Mix", "Voice"]);
    let folder = rig.folder().join("Stems");
    std::fs::create_dir(&folder).unwrap();
    let old = folder.join("01 Voice Night Drive.wav");
    std::fs::write(&old, "old").unwrap();
    let source = BounceSource::Tracks(tracks.clone());
    let mut options = ExportOptions::default();
    options.render.include_tail = true;
    options.render.include_volume_pan = true;
    let names =
        |rig: &Rig, source: &BounceSource, folder: Option<&Path>, template: &NameTemplate| {
            rig.export_names(source, options.range, folder, template, options.format)
                .unwrap()
        };
    let template: NameTemplate = "{number} {name} Night Drive".parse().unwrap();
    let proposed = names(&rig, &source, None, &template);
    assert_eq!(
        proposed,
        [
            "01 Voice Night Drive.wav",
            "02 Mix Night Drive.wav",
            "03 Voice Night Drive.wav"
        ]
    );
    let shown = names(&rig, &source, Some(folder.as_path()), &template);
    assert_eq!(shown[0], "01 Voice Night Drive 2.wav");
    assert_eq!(shown[1..], proposed[1..]);
    rig.export_named(source.clone(), &folder, options, &template)
        .unwrap();
    assert_eq!(file_names(&mut rig), shown);
    assert_eq!(std::fs::read(&old).unwrap(), b"old");
    // Without a number two tracks still get two files.
    let template: NameTemplate = "{name} dry".parse().unwrap();
    let shown = names(&rig, &source, Some(folder.as_path()), &template);
    assert_eq!(shown, ["Voice dry.wav", "Mix dry.wav", "Voice dry 2.wav"]);
    rig.export_named(source, &folder, options, &template)
        .unwrap();
    assert_eq!(file_names(&mut rig), shown);
    // A region has the number of its track, and its name if it has none.
    let regions: Vec<_> = tracks
        .iter()
        .rev()
        .map(|&track| {
            let clip = rig.project().clips_on(track).next();
            clip.unwrap().id
        })
        .collect();
    let template: NameTemplate = "{number} {name}".parse().unwrap();
    let mut shown = names(&rig, &BounceSource::Regions(regions), None, &template);
    shown.sort();
    assert_eq!(shown, ["01 Voice.wav", "02 Mix.wav", "03 Voice.wav"]);
}

/// The mixer has buses behind the tracks, also those that are among them in the Tracks area.
#[test]
fn a_file_has_the_number_that_stands_beside_its_track() {
    let mut rig = Rig::new("Anna");
    rig.edit(|e| {
        let bus = e.add_track(TrackKind::Bus, "Room", None)?;
        e.show_in_tracks(&[bus], true)
    })
    .unwrap();
    let tracks = stems(&mut rig, &["Voice"]);
    let rows = rig.project().tracks_in_order();
    assert_eq!(rows.iter().position(|row| row.id == tracks[0]), Some(1));
    let (options, template) = (ExportOptions::default(), "{number} {name}".parse());
    let (source, template) = (BounceSource::Tracks(tracks), template.unwrap());
    let names = rig.export_names(&source, options.range, None, &template, options.format);
    assert_eq!(names.unwrap(), ["02 Voice.wav"]);
}

#[test]
fn without_a_template_the_names_are_as_before() {
    let mut rig = Rig::new("Anna");
    let tracks = stems(&mut rig, &["Voice", "voice", "A/B: loud.", "  "]);
    let folder = rig.folder().join("Stems");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("Voice.wav"), "old").unwrap();
    rig.export_tracks(&tracks, &folder, ExportOptions::default())
        .unwrap();
    let names = file_names(&mut rig);
    assert_eq!(names[..2], ["Voice 2.wav", "voice 3.wav"]);
    assert_eq!(names[2], "A-B- loud.wav");
}

#[test]
fn a_template_cannot_leave_the_folder() {
    let mut rig = Rig::new("Anna");
    let tracks = stems(&mut rig, &["../Voice"]);
    let folder = rig.folder().join("Stems");
    std::fs::create_dir(&folder).unwrap();
    let long = "夜".repeat(300) + " {number}";
    for (template, expected) in [
        ("../{name}", "-..-Voice.wav"),
        ("a/b", "a-b.wav"),
        (".{number}", "01.wav"),
        ("..", "Untitled.wav"),
        (&long, &format!("{}.wav", "夜".repeat(76))),
    ] {
        let source = BounceSource::Tracks(tracks.clone());
        let template = template.parse().unwrap();
        rig.export_named(source, &folder, ExportOptions::default(), &template)
            .unwrap();
        assert_eq!(file_names(&mut rig), [expected]);
        assert!(folder.join(expected).is_file());
    }
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 5);
}

#[test]
fn muted_regions_are_omitted_or_refused() {
    let mut rig = Rig::new("Anna");
    let (_, a) = sing(&mut rig, 1);
    let b = rig.edit(|e| e.split_clips(&[a], BEAT)).unwrap()[0];
    rig.edit(|e| e.mute_clips(&[a], true)).unwrap();
    let folder = rig.folder().to_owned();
    let options = InPlaceOptions {
        destination: Destination::Replace,
        ..Default::default()
    };
    let message = "The selected regions are muted. Unmute them first.";
    assert_eq!(
        rig.export_regions(&[a], &folder, ExportOptions::default())
            .unwrap_err()
            .to_string(),
        message
    );
    assert_eq!(
        rig.bounce_in_place(BounceSource::Regions(vec![a]), options.clone())
            .unwrap_err()
            .to_string(),
        message
    );
    rig.export_regions(&[a, b], &folder, ExportOptions::default())
        .unwrap();
    rig.bounce_in_place(BounceSource::Regions(vec![a, b]), options)
        .unwrap();
    done(&mut rig);
    for (_, result) in rig.take_finished() {
        let result = result.unwrap();
        assert!(result.remarks.join(" ").to_lowercase().contains("muted"));
        assert_eq!(result.files.len() + result.regions.len(), 1);
    }
    assert!(rig.project().clip(a).unwrap().muted);
    assert!(rig.project().clip(b).is_none());
}

#[test]
fn silence_never_costs_a_source() {
    let mut rig = Rig::new("Anna");
    let (a, clip) = sing(&mut rig, 1);
    let (b, loud) = sing(&mut rig, 1);
    add_effect(&mut rig, a, effect(), 255);
    let folder = rig.folder().to_owned();
    rig.export_regions(&[clip], &folder, ExportOptions::default())
        .unwrap();
    for action in [SourceAction::Mute, SourceAction::Delete] {
        let options = InPlaceOptions {
            source: action,
            ..Default::default()
        };
        rig.bounce_in_place(BounceSource::Regions(vec![clip]), options)
            .unwrap();
    }
    let options = InPlaceOptions {
        destination: Destination::Replace,
        files: FilesPerBounce::Track,
        ..Default::default()
    };
    rig.bounce_in_place(BounceSource::Tracks(vec![a, b]), options)
        .unwrap();
    done(&mut rig);
    assert!(!rig.project().clip(clip).unwrap().muted);
    assert!(rig.project().clip(loud).is_none());
    for (_, result) in rig.take_finished() {
        assert!(result.unwrap().remarks.join(" ").contains("no sound"));
    }
}

#[test]
fn later_failure_names_the_right_track_and_discards_the_batch() {
    let mut rig = Rig::new("Anna");
    let (a, _) = sing(&mut rig, 1);
    let (b, _) = sing(&mut rig, 1);
    rig.edit(|e| e.rename_track(b, "Bass")).unwrap();
    add_effect(&mut rig, b, effect(), 0);
    let folder = rig.folder().join("Stems");
    std::fs::create_dir(&folder).unwrap();
    rig.export_tracks(&[a, b], &folder, ExportOptions::default())
        .unwrap();
    rig.plugins.is_broken.set(true);
    done(&mut rig);
    let error = rig.take_finished().pop().unwrap().1.unwrap_err();
    assert!(
        error.contains("Bass") && error.contains("No files were exported"),
        "{error}"
    );
    assert!(rig.notices().contains(&error));
    assert!(!folder.join("Voice.wav").exists());
}

#[test]
fn missing_effects_identify_the_files() {
    let mut rig = Rig::new("Anna");
    let (a, _) = sing(&mut rig, 1);
    let (b, _) = sing(&mut rig, 1);
    rig.edit(|e| e.rename_track(b, "Bass")).unwrap();
    for track in [a, b] {
        let slot = add_effect(&mut rig, track, effect(), 0);
        rig.plugin().crash();
        rig.until("the effect stopped", |s| {
            matches!(s.slot_state(slot).status, SlotStatus::Crashed(_))
        });
    }
    let folder = rig.folder().to_owned();
    rig.export_tracks(&[a, b], &folder, ExportOptions::default())
        .unwrap();
    done(&mut rig);
    let result = rig.take_finished().pop().unwrap().1.unwrap();
    for name in ["Voice", "Bass"] {
        assert!(
            result
                .remarks
                .iter()
                .any(|r| r.contains(name) && r.contains("Fake Gain")),
            "{:?}",
            result.remarks
        );
    }
}

#[test]
fn a_partners_print_keeps_the_gap_under_another_region() {
    let mut anna = Rig::new("Anna");
    let (track, a) = sing(&mut anna, 1);
    anna.edit(|e| {
        let b = e.copy_clips(&[to(a, track, BEAT)], false)?[0];
        e.trim_right(&[(b, 2 * BEAT)])
    })
    .unwrap();
    add_effect(&mut anna, track, effect(), 128);
    let mut ben = share(&mut anna);
    hear_the_same(&mut anna, &mut ben);
    ben.take_finished();
    ben.bounce_in_place(BounceSource::Regions(vec![a]), InPlaceOptions::default())
        .unwrap();
    done(&mut ben);
    let result = ben.take_finished().pop().unwrap().1.unwrap();
    assert!(result.remarks.is_empty(), "{:?}", result.remarks);
    let path = Store::open(ben.song().join("files"))
        .unwrap()
        .path(&moss_media_files::Hash(result.recordings[0].0))
        .unwrap();
    let audio = read(&path);
    assert_eq!(peak(&audio[50_000..94_000]), 0.);
    assert_loud(&audio, 2, 3, 0.4 * left(128));
}

#[test]
fn a_later_slot_edit_still_protects_the_region() {
    let mut rig = Rig::new("Anna");
    let (track, clip) = sing(&mut rig, 1);
    let slot = add_effect(&mut rig, track, effect(), 0);
    rig.set_plugin_parameter(slot, 7, 0.4).unwrap();
    rig.bounce_in_place(BounceSource::Regions(vec![clip]), InPlaceOptions::default())
        .unwrap();
    rig.until("the render has started", |s| {
        s.bounce_jobs().any(|(_, j)| j.fraction.is_some())
    });
    rig.bypass_plugin(slot, true).unwrap();
    done(&mut rig);
    let result = rig.take_finished().pop().unwrap().1.unwrap();
    assert!(result.remarks.join(" ").contains("edited"));
    assert!(!rig.project().clip(clip).unwrap().muted);
}

/// The instrument gets a new file then, which the effect has not heard yet.
#[test]
fn an_effect_is_heard_while_a_region_that_was_cut_is_rendered_again() {
    let mut anna = Rig::new("Anna");
    let mut ben = share(&mut anna);
    let (track, _) = anna.add_instrument("Organ");
    let clip = play_notes(&mut anna, track, 0, &[60, 64]);
    let source = anna.project().clip(clip).unwrap().source;
    let long = NewNote {
        hold: Default::default(),
        start: 2 * BEAT,
        length: 3 * BEAT / 2,
        key: 67,
        velocity: 100,
    };
    anna.edit(|e| e.add_notes(source, &[long])).unwrap();
    agree(&mut anna, &mut ben);
    add_effect(&mut ben, track, bens_effect(), 128);
    let whole = hear_the_same(&mut anna, &mut ben);
    anna.edit(|e| e.trim_right(&[(clip, 3 * BEAT)])).unwrap();
    until([&mut anna, &mut ben], "it is rendered", |[a, b]| {
        for rig in [&*a, &*b] {
            let sound = rig.region_sound(clip);
            assert_ne!(sound, Some(RegionSound::WithoutEffects));
        }
        have_the_same(a, b) && is_complete(a) && is_complete(b)
    });
    let version = ben.project().version_for(ben.project().clip(clip).unwrap());
    assert_eq!(version.unwrap().1, moss_project_model::Fit::Exact);
    let cut = hear_the_same(&mut anna, &mut ben);
    // Half as loud as without the effect, and the release of the long note is there.
    let after = 2 * 72_000;
    let release = |sound: &[f32]| peak(&sound[after + 500..after + 2_000]);
    assert!(release(&cut) > 0.005, "{}", release(&cut));
    assert!(release(&cut) < release(&whole));
}

#[test]
fn sampler_is_shared_even_when_the_next_effect_is_owned() {
    use moss_project_model::{UndoScope, Zone};
    use moss_project_session::{Instrument, SampleTarget};
    let mut anna = Rig::new("Anna");
    let mut ben = share(&mut anna);
    let track = anna
        .edit(|e| e.add_track(TrackKind::Instrument, "Samples", None))
        .unwrap();
    let slot = anna.insert_instrument(track, Instrument::Sampler).unwrap();
    let clip = play_notes(&mut anna, track, 0, &[60]);
    let source = anna.project().clip(clip).unwrap().source;
    // The only copy of the recording is still on another machine.
    let mut c = Rig::new("Cleo");
    let (_, original) = sing(&mut c, 1);
    let recording = c
        .project()
        .recording(c.project().clip(original).unwrap().source)
        .unwrap();
    let file = recording.file;
    let mut z = Zone::new(file, recording.frames);
    let zone = anna.add_zone(slot, z).unwrap();
    agree(&mut anna, &mut ben);
    assert_eq!(ben.editor().slot_locked_by(slot), None);
    assert_eq!(peak(&bounce(&mut ben)), 0.);
    let note = NewNote {
        hold: Default::default(),
        start: BEAT,
        length: BEAT,
        key: 60,
        velocity: 127,
    };
    anna.turn_knobs(slot, &[(2014, Some(-6.))]).unwrap();
    ben.edit(|e| e.add_notes(source, &[note])).unwrap();
    z.reverse = true;
    // Leave a free key for the file Anna drops to supply the missing audio.
    z.keys = (0, 126);
    ben.change_zone(zone, z).unwrap();
    ben.turn_knobs(slot, &[(2006, Some(2.))]).unwrap();
    agree(&mut anna, &mut ben);
    assert_eq!(anna.zones(slot).next(), Some((zone, &z)));
    assert_eq!(ben.region_sound(clip), Some(RegionSound::UpToDate));
    let path = c.song().join("files").join(format!("{file}.wav"));
    anna.add_zone_from_file(SampleTarget::Slot(slot), &path)
        .unwrap();
    until([&mut anna, &mut ben], "the sample arrives", |[a, b]| {
        a.zones(slot).count() == 2
            && b.file_state(file) == FileState::Ready
            && a.file_state(file) == FileState::Ready
    });
    let other = anna.zones(slot).find(|(id, _)| *id != zone).unwrap().0;
    anna.remove_zone(other).unwrap();
    agree(&mut anna, &mut ben);
    let dry = bounce(&mut anna);
    assert!(loudness(&dry, 1, 2) > 0.05);
    assert!(dry == bounce(&mut ben));
    let fx = add_effect(&mut anna, track, effect(), 128);
    agree(&mut anna, &mut ben);
    assert_eq!(ben.missing_effects(clip), [fx]);
    assert!(dry == bounce_early(&mut ben));
    let wet = hear_the_same(&mut anna, &mut ben);
    assert!(difference(&wet, &dry) > 0.01);
    ben.edit(|e| {
        e.add_notes(
            source,
            &[NewNote {
                start: 2 * BEAT,
                ..note
            }],
        )
    })
    .unwrap();
    agree(&mut anna, &mut ben);
    assert_eq!(ben.region_sound(clip), Some(RegionSound::WithoutEffects));
    ben.undo(UndoScope::Edits).unwrap();
    agree(&mut anna, &mut ben);
    assert_same_sound(&wet, &hear_the_same(&mut anna, &mut ben));
    anna.insert_plugin(track, instrument(), None).unwrap();
    agree(&mut anna, &mut ben);
    assert!(ben.edit(|e| e.add_notes(source, &[note])).is_err());
    anna.undo(UndoScope::Edits).unwrap();
    agree(&mut anna, &mut ben);
    assert_eq!(ben.zones(slot).next(), Some((zone, &z)));
    ben.edit(|e| e.add_notes(source, &[note])).unwrap();
}

fn check_unavailable_sample(state: FileState, convert: bool) -> String {
    use moss_project_session::{Instrument, SampleTarget, SliceAt};
    let mut rig = Rig::new("Anna");
    let (_, clip) = sing(&mut rig, 1);
    let source = rig.project().clip(clip).unwrap().source;
    let file = rig.project().recording(source).unwrap().file;
    let path = rig.song().join("files").join(format!("{file}.wav"));
    rig.close();
    if state == FileState::Damaged {
        std::fs::write(path, b"RIFF").unwrap();
    } else {
        std::fs::rename(path, rig.folder().join("away.wav")).unwrap();
    }
    rig.open();
    rig.until("recording checked", |s| s.file_state(file) == state);
    let target = (!convert).then(|| {
        let track = rig
            .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
            .unwrap();
        rig.insert_instrument(track, Instrument::Sampler).unwrap()
    });
    let before = rig.project().clone();
    let steps = rig.history().len();
    let store = Store::open(rig.song().join("files")).unwrap();
    let files = store.list().unwrap();
    let job = match target {
        Some(slot) => rig.add_zone_from_region(SampleTarget::Slot(slot), clip),
        None => rig.slice_region(clip, SliceAt::Flex),
    }
    .unwrap();
    done(&mut rig);
    let error = rig.take_finished_job(job).unwrap().unwrap_err();
    let reason = if state == FileState::Damaged {
        "Recording “Voice” is damaged. Restore it from a good copy."
    } else {
        "Recording “Voice” is missing here"
    };
    assert!(error.contains(reason), "{error}");
    assert!(rig.notices().contains(&error));
    assert_eq!(rig.project(), &before);
    assert_eq!(rig.history().len(), steps);
    assert_eq!(store.list().unwrap(), files);
    error
}

#[test]
fn sampler_failure_names_the_conversion() {
    for convert in [true, false] {
        let why = check_unavailable_sample(FileState::Missing, convert);
        assert!(why.starts_with("“Voice” was not converted."), "{why}");
    }
}

#[test]
fn sampler_conversion_preserves_a_missing_recording() {
    check_unavailable_sample(FileState::Missing, true);
}

#[test]
fn sampler_conversion_preserves_a_damaged_recording() {
    check_unavailable_sample(FileState::Damaged, true);
}

#[test]
fn sampler_rejects_a_zone_from_a_missing_recording() {
    check_unavailable_sample(FileState::Missing, false);
}

#[test]
fn sampler_rejects_a_zone_from_a_damaged_recording() {
    check_unavailable_sample(FileState::Damaged, false);
}

fn take(file: FileHash) -> NewRecording {
    NewRecording {
        file,
        frames: 96_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    }
}

#[test]
fn sampler_ignores_a_missing_take_covered_by_another_region() {
    let mut rig = Rig::new("Anna");
    let (track, first) = sing(&mut rig, 1);
    let file = rig
        .project()
        .recording(rig.project().clip(first).unwrap().source)
        .unwrap()
        .file;
    let clip = rig
        .edit(|e| {
            let last = e.add_recording(track, take(FileHash([73; 32])), BAR, 0, "Chorus")?;
            let clip = e.pack_takes(&[first, last])?;
            e.add_recording(track, take(file), BAR, 0, "Cover")?;
            Ok(clip)
        })
        .unwrap();
    assert!(rig.unavailable_for_sample(clip).unwrap().is_empty());
    let job = rig
        .slice_region(clip, moss_project_session::SliceAt::Flex)
        .unwrap();
    done(&mut rig);
    let result = rig.take_finished_job(job).unwrap().unwrap();
    assert!(
        !result.remarks.iter().any(|r| r.contains("missing")),
        "{:?}",
        result.remarks
    );
    let path = rig
        .song()
        .join("files")
        .join(format!("{}.wav", result.recordings[0]));
    let audio = read(&path);
    assert_loud(&audio, 0, 1, 0.4);
    assert_eq!(peak(&audio[192_000..]), 0.);
}

#[test]
fn sampler_counts_missing_recordings_in_a_comp() {
    let mut rig = Rig::new("Anna");
    let clip = rig
        .edit(|e| {
            let track = e.add_track(TrackKind::Audio, "Voice", None)?;
            let first = e.add_recording(track, take(FileHash([72; 32])), 0, 0, "Verse")?;
            let last = e.add_recording(track, take(FileHash([73; 32])), BAR, 0, "Chorus")?;
            e.pack_takes(&[first, last])
        })
        .unwrap();
    let job = rig
        .slice_region(clip, moss_project_session::SliceAt::Flex)
        .unwrap();
    done(&mut rig);
    let why = rig.take_finished_job(job).unwrap().unwrap_err();
    assert!(
        why.contains("Recording “Verse”") && why.contains("2 files are affected, see read check."),
        "{why}"
    );
}

#[test]
fn sampler_conversion_names_the_missing_take_even_when_part_of_the_comp_plays() {
    let mut rig = Rig::new("Anna");
    let (track, first) = sing(&mut rig, 1);
    let clip = rig
        .edit(|e| {
            let last = e.add_recording(track, take(FileHash([73; 32])), BAR, 0, "Chorus")?;
            e.pack_takes(&[first, last])
        })
        .unwrap();
    let before = rig.project().clone();
    let job = rig
        .slice_region(clip, moss_project_session::SliceAt::Hits)
        .unwrap();
    done(&mut rig);
    let why = rig.take_finished_job(job).unwrap().unwrap_err();
    assert!(why.contains("Recording “Chorus” is missing"), "{why}");
    assert_eq!(rig.project(), &before);
}

#[test]
fn sampler_conversion_keeps_the_audio_and_undo_restores_the_source() {
    use moss_project_model::{FlexPoint, UndoScope};
    use moss_project_session::{Instrument, SliceAt};
    let mut rig = Rig::new("Anna");
    let (_, clip) = sing(&mut rig, 1);
    rig.edit(|e| {
        e.flex(
            clip,
            &[FlexPoint {
                frame: 24000,
                heard_at: 24000,
            }],
            "Marker",
        )
    })
    .unwrap();
    let before = bounce(&mut rig);
    rig.take_finished();
    rig.slice_region(clip, SliceAt::Flex).unwrap();
    rig.until("sliced", |s| s.bounce_jobs().next().is_none());
    let result = rig.take_finished().pop().unwrap().1.unwrap();
    let track = result.tracks[0];
    let slot = rig.project().instrument(track).unwrap().id;
    assert_eq!(rig.instrument(slot), Some(Instrument::Sampler));
    assert!(rig.project().clip(clip).unwrap().muted);
    let zones: Vec<_> = rig
        .zones(slot)
        .map(|(_, z)| (z.keys, z.start, z.end))
        .collect();
    assert_eq!(zones, [((36, 36), 0, 24000), ((37, 37), 24000, 96000)]);
    assert_same_slices(&before, &bounce(&mut rig));
    let (first, &current_zone) = rig.zones(slot).next().unwrap();
    let mut trim = current_zone;
    trim.end = 20000;
    rig.change_zone(first, trim).unwrap();
    assert_eq!(rig.zones(slot).nth(1).unwrap().1.start, trim.end);
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(rig.zones(slot).nth(1).unwrap().1.start, 24000);
    rig.undo(UndoScope::Edits).unwrap();
    assert!(rig.project().track(track).is_none());
    assert!(!rig.project().clip(clip).unwrap().muted);
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::Sampler).unwrap();
    let source = rig.project().clip(clip).unwrap().source;
    let id = rig.add_zone_from_recording(slot, source).unwrap();
    assert!(rig.map_zones(slot, 128).is_err());
    rig.map_zones(slot, 48).unwrap();
    let mut zone = *rig.project().zone(id).unwrap().1;
    assert_eq!(zone.keys, (48, 48));
    zone.sustain = Some((6, 8));
    zone.crossfade = 2;
    assert!(rig.change_zone(id, zone).is_err());
    rig.load_preset(slot, 1).unwrap();
    let presets = Instrument::Sampler.presets().len();
    assert!(rig.load_preset(slot, presets).is_err());
}

#[test]
fn side_chain_print_changes_only_with_what_the_detector_hears() {
    let mut anna = Rig::new("Anna");
    let (main, _) = sing(&mut anna, 1);
    let (key, _) = sing(&mut anna, 1);
    let compressor = anna.insert_effect(main, Effect::Compressor, None).unwrap();
    let _gain = add_effect(&mut anna, main, effect(), 64);
    anna.edit(|e| {
        e.set_output(&[key], None)?;
        e.set_side_chain(&[compressor], Some(key))
    })
    .unwrap();
    let mut ben = share(&mut anna);
    let ducked = hear_the_same(&mut anna, &mut ben);
    let printed = |s: &Session| {
        let p = s.project();
        p.exact_print(&p.passages(main)[0], &p.segments(main)[0])
            .unwrap()
            .id
    };
    let original = printed(&ben);
    ben.edit(|e| e.set_volume(key, -36.)).unwrap();
    agree(&mut anna, &mut ben);
    assert_eq!(printed(&anna), original);
    ben.edit(|e| e.mute_tracks(&[key], true)).unwrap();
    agree(&mut anna, &mut ben);
    let dry = hear_the_same(&mut anna, &mut ben);
    assert_ne!(printed(&ben), original);
    assert!(peak(&ducked[48000..]) < peak(&dry[48000..]) * 0.8);
    ben.undo(moss_project_model::UndoScope::Everything).unwrap();
    agree(&mut anna, &mut ben);
    assert_eq!(printed(&ben), original);
    assert_same_sound(&ducked, &hear_the_same(&mut anna, &mut ben));
}

#[test]
fn a_print_refuses_an_unknown_drums_sound_in_its_side_chain() {
    use moss_project_session::Instrument;

    let mut anna = Rig::new("Anna");
    let (main, _) = sing(&mut anna, 1);
    let key = anna
        .edit(|e| e.add_track(TrackKind::Instrument, "Beat", None))
        .unwrap();
    let drums = anna.insert_instrument(key, Instrument::Drums).unwrap();
    play_notes(&mut anna, key, 0, &[36; 4]);
    let compressor = add_effect(&mut anna, main, effect(), 64);
    let kick = moss_instruments::drums::sound_knobs().next().unwrap();
    anna.edit(|e| {
        e.set_output(&[key], None)?;
        e.set_side_chain(&[compressor], Some(key))?;
        e.turn_knobs(drums, &[(kick, Some(100.))])
    })
    .unwrap();
    let has_print = |s: &Session| {
        let p = s.project();
        p.exact_print(&p.passages(main)[0], &p.segments(main)[0])
            .is_some()
    };
    let refused = anna.render_track(main).unwrap_err();
    let why = "“Drums” on “Beat” does not run. Update Moss to use “Drums”.";
    assert_eq!(refused.to_string(), why);
    assert!(!has_print(&anna));

    let set_sound = |anna: &mut Rig, sound| {
        anna.edit(|e| e.turn_knobs(drums, &[(kick, Some(sound))]))
            .unwrap();
    };
    // The detector can also change after the request and before the render starts.
    set_sound(&mut anna, 1.);
    anna.render_track(main).unwrap();
    set_sound(&mut anna, 100.);
    anna.until("the request is no longer queued", |s| s.jobs().is_empty());
    assert!(!has_print(&anna));

    set_sound(&mut anna, 1.);
    anna.render_track(main).unwrap();
    anna.until("the known detector is printed", has_print);
}

/// The bass steers the pad. The kick has an effect without a print, and nobody has the recordings.
#[test]
fn nothing_waits_for_the_side_chain_of_an_eq_that_cannot_move() {
    let mut rig = Rig::new("Anna");
    let [pad, bass, kick] = [("Pad", 1), ("Bass", 2), ("Kick", 3)].map(|(name, file)| {
        let recording = NewRecording {
            file: FileHash([file; 32]),
            frames: 96_000,
            beat_zero: 0,
            bpm: None,
            follow_tempo: false,
        };
        let track = rig.edit(|e| {
            let track = e.add_track(TrackKind::Audio, name, None)?;
            e.add_recording(track, recording, 0, 0, name)?;
            Ok(track)
        });
        track.unwrap()
    });
    let eq = rig.insert_effect(bass, Effect::Eq, None).unwrap();
    let gate = rig.insert_effect(pad, Effect::Gate, None).unwrap();
    rig.edit(|e| {
        e.set_side_chain(&[eq], Some(kick))?;
        e.set_side_chain(&[gate], Some(bass))
    })
    .unwrap();
    for track in [bass, kick] {
        add_effect(&mut rig, track, effect(), 0);
    }
    let range = EqBand::of(3).range;
    for value in [0., -6.] {
        rig.turn_knobs(eq, &[(range, Some(value))]).unwrap();
        let listens = value != 0.;
        for tracks in [&[bass, kick][..], &[pad, bass, kick]] {
            let source = BounceSource::Tracks(vec![tracks[0]]);
            let found = rig.unavailable_for_render(Some(&source), BounceRange::Song, None);
            let found = found.unwrap().into_iter().map(|(track, _)| track);
            let missing = &tracks[..tracks.len() - usize::from(!listens)];
            assert_eq!(found.collect::<Vec<_>>(), missing, "Range {value}");
        }

        rig.render_track(bass).unwrap();
        for _ in 0..3 {
            rig.tick();
        }
        let told = rig.notices();
        let waits = told.iter().any(|it| it.contains("with its side chain"));
        assert_eq!(waits, listens, "Range {value}: {told:?}");
    }
}

#[test]
fn side_chain_solo_export_and_bounce_in_place_keep_the_detector_private() {
    let mut rig = Rig::new("Anna");
    let (main, clip) = sing(&mut rig, 1);
    let (key, _) = sing(&mut rig, 1);
    let gate = rig.insert_effect(main, Effect::Gate, None).unwrap();
    rig.edit(|e| {
        e.set_side_chain(&[gate], Some(key))?;
        e.set_output(&[key], None)
    })
    .unwrap();
    let reference = bounce(&mut rig);
    assert!((peak(&reference) - 0.4).abs() < 0.001);
    rig.edit(|e| e.set_output(&[key], TrackId::OUTPUT)).unwrap();
    rig.solo_tracks(&[main], true);
    assert_same_sound(&reference, &bounce(&mut rig));
    rig.solo_nothing();
    rig.take_finished();
    let folder = rig.folder().join("Stems");
    std::fs::create_dir(&folder).unwrap();
    rig.export_tracks(&[main], &folder, ExportOptions::default())
        .unwrap();
    done(&mut rig);
    let result = rig.take_finished().pop().unwrap().1.unwrap();
    assert_same_sound(&reference, &read(&result.files[0]));
    rig.bounce_in_place(BounceSource::Regions(vec![clip]), InPlaceOptions::default())
        .unwrap();
    done(&mut rig);
    let result = rig.take_finished().pop().unwrap().1.unwrap();
    assert!(!result.regions.is_empty());
    rig.undo(moss_project_model::UndoScope::Edits).unwrap();
    rig.edit(|e| e.mute_tracks(&[key], true)).unwrap();
    assert!(peak(&bounce(&mut rig)) < 0.0001);
}

#[test]
fn side_chain_effect_after_an_instrument_is_printed_separately() {
    let mut anna = Rig::new("Anna");
    let (track, organ) = anna.add_instrument("Organ");
    let (key, _) = sing(&mut anna, 1);
    play_notes(&mut anna, track, 0, &[60, 62]);
    let fx = add_effect(&mut anna, track, effect(), 64);
    anna.edit(|e| e.set_side_chain(&[fx], Some(key))).unwrap();
    assert_eq!(
        anna.project()
            .first_segment(track)
            .iter()
            .map(|s| s.id)
            .collect::<Vec<_>>(),
        [organ]
    );
    assert_eq!(anna.project().segments(track)[0].through, [fx]);
    let mut ben = share(&mut anna);
    let sound = hear_the_same(&mut anna, &mut ben);
    assert!(peak(&sound) > 0.1);
}

#[test]
fn side_chains_and_output_pairs_are_heard_while_playing() {
    let mut anna = Rig::new("Anna");
    anna.plugins
        .outputs
        .replace(vec!["Main".into(), "Room".into()]);
    let (kit, slot) = anna.add_instrument("Kit");
    anna.until("output names and starting settings", |s| {
        s.project()
            .slot(slot)
            .is_some_and(|s| s.output_names.len() == 2 && s.state.is_some())
    });
    play_notes(&mut anna, kit, 0, &[60; 4]);
    let (voice, _) = sing(&mut anna, 1);
    let second = Duration::from_secs(1);
    let listen = |rig: &mut Rig| {
        // Another routing starts a plug-in again.
        rig.tick();
        rig.until("the plug-ins are ready", |s| {
            let slots = [kit, voice].map(|track| s.project().slots(track).to_vec());
            let mut slots = slots.iter().flatten();
            slots.all(|slot| s.slot_state(slot.id).status == SlotStatus::Ready)
        });
        // The faders of the last change have come to rest.
        rig.play_for(second);
        rig.seek(0);
        rig.play();
        let heard = rig.play_for(second);
        rig.stop();
        peak(&heard)
    };
    anna.solo_tracks(&[kit], true);
    let main = listen(&mut anna);
    assert!(main > 0.05);
    anna.solo_nothing();
    let room = anna.edit(|e| e.add_output_bus(kit)).unwrap();
    anna.solo_tracks(&[room], true);
    let pair = listen(&mut anna);
    assert!((pair - 0.25 * main).abs() < 0.005, "{pair} of {main}");
    anna.solo_nothing();
    anna.solo_tracks(&[voice], true);
    assert!((listen(&mut anna) - 0.4).abs() < 0.005);
    let gain = add_effect(&mut anna, voice, effect(), 0);
    anna.edit(|e| e.set_side_chain(&[gain], Some(room)))
        .unwrap();
    let keyed = listen(&mut anna);
    assert!(keyed > 0.2 * 0.25 * main && keyed < 0.41 * 0.25 * main);
}

#[test]
fn clap_output_pairs_are_heard_when_connected_and_reconnected() {
    let mut rig = Rig::new("Anna");
    rig.plugins
        .outputs
        .replace(vec!["Main".into(), "Room".into()]);
    let kit = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Kit", None))
        .unwrap();
    let plugin = Plugin {
        format: PluginFormat::Clap,
        id: "test.organ".into(),
        ..instrument()
    };
    let slot = rig.insert_plugin(kit, plugin, None).unwrap();
    play_notes(&mut rig, kit, 0, &[60]);
    rig.until("the organ and its outputs are ready", |s| {
        let device = s.project().slot(slot).unwrap();
        s.slot_state(slot).status == SlotStatus::Ready
            && device.state.is_some()
            && device.output_names.len() == 2
    });
    assert_eq!(rig.project().output_mask(kit), 0);
    turn(&mut rig, slot, 128);

    let second = Duration::from_secs(1);
    let listen = |rig: &mut Rig, track| {
        rig.solo_tracks(&[track], true);
        rig.until("the organ is ready", |s| {
            s.slot_state(slot).status == SlotStatus::Ready
        });
        // Let the solo faders settle in the offline engine before starting at frame zero.
        rig.advance(second);
        rig.play_from(0);
        rig.tick();
        let heard = rig.advance(second);
        rig.stop();
        rig.solo_tracks(&[track], false);
        heard
    };
    let main = listen(&mut rig, kit);
    assert!(peak(&main) > 0.05);
    let (frames, _) = main.as_chunks::<2>();
    let room_sound: Vec<_> = frames
        .iter()
        .flat_map(|[left, _]| [left * 0.25, -left * 0.25])
        .collect();
    let connect = |rig: &mut Rig, other| {
        let loads = rig.plugins.loads.get();
        let room = rig.edit(|e| e.add_output_bus(kit)).unwrap();
        assert_eq!(rig.project().track(room).unwrap().input, Some((kit, 1)));
        assert_same_sound(&room_sound, &listen(rig, room));
        assert_eq!(rig.plugins.loads.get(), loads + 1);
        assert_eq!(rig.plugin().knob(), 128);
        assert_eq!(rig.plugin().other(), other);
        room
    };

    let room = connect(&mut rig, 0);
    let loads = rig.plugins.loads.get();
    rig.plugin().turn_other(42);
    rig.edit(|e| e.remove_output_bus(kit)).unwrap();
    assert!(rig.project().track(room).is_none());
    until([&mut rig], "the organ has restarted", |[rig]| {
        rig.plugins.loads.get() > loads && rig.slot_state(slot).status == SlotStatus::Ready
    });
    assert_eq!(rig.plugin().other(), 42);
    assert_same_sound(&main, &listen(&mut rig, kit));
    assert_eq!(rig.plugins.loads.get(), loads + 1);

    let room = connect(&mut rig, 42);
    let full_sound: Vec<_> = main.iter().zip(&room_sound).map(|(a, b)| a + b).collect();
    assert_same_sound(&full_sound, &listen(&mut rig, kit));
    rig.undo(moss_project_model::UndoScope::Edits).unwrap();
    assert!(rig.project().track(room).is_none());
    assert_same_sound(&main, &listen(&mut rig, kit));
    rig.redo(moss_project_model::UndoScope::Edits).unwrap();
    assert_eq!(rig.project().track(room).unwrap().input, Some((kit, 1)));
    assert_same_sound(&room_sound, &listen(&mut rig, room));
}

#[test]
fn a_built_in_instrument_steers_an_owned_effect_for_everybody() {
    use moss_project_session::Instrument;
    for (kind, level) in [(Instrument::Synth, 2014), (Instrument::Drums, 2103)] {
        let mut anna = Rig::new("Anna");
        let (voice, _) = sing(&mut anna, 1);
        let key = anna
            .edit(|e| e.add_track(TrackKind::Instrument, "Key", None))
            .unwrap();
        let slot = anna.insert_instrument(key, kind).unwrap();
        let clip = play_notes(&mut anna, key, 0, &[36, 36]);
        let gain = add_effect(&mut anna, voice, effect(), 0);
        anna.edit(|e| {
            e.set_output(&[key], None)?;
            e.set_side_chain(&[gain], Some(key))
        })
        .unwrap();
        let mut ben = share(&mut anna);
        let sound = hear_the_same(&mut anna, &mut ben);
        assert!(loudness(&sound, 0, 1) > 0.01);
        let printed = |s: &Session| {
            let p = s.project();
            let print = p.exact_print(&p.passages(voice)[0], &p.segments(voice)[0]);
            print.unwrap().id
        };
        let first = printed(&ben);
        // Ben plays the trigger, too: its notes and its knobs are his as well.
        let source = ben.project().clip(clip).unwrap().source;
        let note = NewNote {
            hold: Default::default(),
            start: 3 * BEAT,
            length: BEAT / 2,
            key: 36,
            velocity: 127,
        };
        ben.edit(|e| e.add_notes(source, &[note])).unwrap();
        agree(&mut anna, &mut ben);
        let more = hear_the_same(&mut anna, &mut ben);
        let second = printed(&ben);
        assert_ne!(first, second);
        assert!(loudness(&more, 3, 4) > 2. * loudness(&sound, 3, 4) + 0.001);
        ben.turn_knobs(slot, &[(level, Some(-30.))]).unwrap();
        agree(&mut anna, &mut ben);
        let quiet = hear_the_same(&mut anna, &mut ben);
        assert_ne!(printed(&ben), second);
        assert!(peak(&quiet) < 0.5 * peak(&more));
    }
}

#[test]
fn a_sampler_steers_an_owned_effect_only_when_its_samples_are_there() {
    use moss_project_model::Zone;
    use moss_project_session::Instrument;
    let mut anna = Rig::new("Anna");
    let (voice, clip) = sing(&mut anna, 1);
    let recording = anna.project().clip(clip).unwrap().source;
    let recording = anna.project().recording(recording).unwrap();
    let (file, frames) = (recording.file, recording.frames);
    let key = anna
        .edit(|e| e.add_track(TrackKind::Instrument, "Key", None))
        .unwrap();
    let slot = anna.insert_instrument(key, Instrument::Sampler).unwrap();
    anna.add_zone(slot, Zone::new(file, frames)).unwrap();
    play_notes(&mut anna, key, 0, &[60, 62]);
    let gain = add_effect(&mut anna, voice, effect(), 0);
    anna.edit(|e| {
        e.set_output(&[key], None)?;
        e.set_side_chain(&[gain], Some(key))
    })
    .unwrap();
    let mut ben = share(&mut anna);
    let sound = hear_the_same(&mut anna, &mut ben);
    assert!(loudness(&sound, 1, 2) > 0.01);
    // A sample that nobody has must not become silence in a print.
    let missing = Zone::new(FileHash([9; 32]), frames);
    anna.add_zone(slot, missing).unwrap();
    agree(&mut anna, &mut ben);
    anna.play_for(Duration::from_secs(8));
    let p = anna.project();
    assert!(
        p.exact_print(&p.passages(voice)[0], &p.segments(voice)[0])
            .is_none()
    );
}

#[test]
fn a_built_in_instrument_goes_through_a_steered_effect() {
    use moss_project_session::Instrument;
    let mut anna = Rig::new("Anna");
    let track = anna
        .edit(|e| e.add_track(TrackKind::Instrument, "Pad", None))
        .unwrap();
    anna.insert_instrument(track, Instrument::Synth).unwrap();
    play_notes(&mut anna, track, 0, &[60, 62, 64, 65]);
    let (key, voice) = sing(&mut anna, 1);
    // The key is there in the second half only.
    anna.edit(|e| e.move_clips(&[to(voice, key, 2 * BEAT)]))
        .unwrap();
    let gain = add_effect(&mut anna, track, effect(), 0);
    anna.edit(|e| {
        e.set_output(&[key], None)?;
        e.set_side_chain(&[gain], Some(key))
    })
    .unwrap();
    let mut ben = share(&mut anna);
    let sound = hear_the_same(&mut anna, &mut ben);
    assert!(loudness(&sound, 0, 2) < 1e-4);
    assert!(loudness(&sound, 2, 4) > 0.01);
}

#[test]
fn a_synths_release_is_printed_again_with_its_changed_curve() {
    use moss_project_session::Instrument;

    let scenario = |value, move_point| {
        let mut anna = Rig::new("Anna");
        let track = anna
            .edit(|e| e.add_track(TrackKind::Instrument, "Pad", None))
            .unwrap();
        let slot = anna.insert_instrument(track, Instrument::Synth).unwrap();
        let clip = play_notes(&mut anna, track, 0, &[60, 62, 64, 65]);
        play_notes(&mut anna, track, 4 * BAR, &[60]);
        anna.edit(|e| e.turn_knobs(slot, &[(2009, Some(1000.))]))
            .unwrap();
        add_effect(&mut anna, track, effect(), 128);
        let level = Automated::Knob(slot, 2014);
        let points = [(0, 0.7), (BAR + BEAT / 40, 0.7), (BAR + BEAT / 20, value)];
        anna.edit(|e| e.add_points(level, &points)).unwrap();
        let mut ben = share(&mut anna);
        let ready = |anna: &mut Rig, ben: &mut Rig| {
            until([anna, ben], "Ben has the prints", |[anna, ben]| {
                have_the_same(anna, ben) && is_complete(anna) && is_complete(ben)
            });
        };
        ready(&mut anna, &mut ben);
        let exact = |rig: &Rig| {
            let p = rig.project();
            p.exact_print(&p.passages(track)[0], &p.segments(track)[0])
                .unwrap()
                .file
        };
        let first = exact(&ben);
        if move_point {
            let mut point = anna.project().points(level)[2];
            point.value = 0.;
            anna.edit(|e| e.change_points(level, &[point], "Change Point"))
                .unwrap();
            anna.until("Anna has sent the point", |anna| anna.sharing().unsent == 0);
            ben.until("Ben hears the older print", |ben| {
                ben.region_sound(clip) == Some(RegionSound::Older)
            });
            ready(&mut anna, &mut ben);
            assert_ne!(exact(&ben), first);
        }
        // The first release, up to half a bar after the region.
        bounce(&mut ben)[192_000..288_000].to_vec()
    };
    let edited = scenario(0.7, true);
    let fresh = scenario(0., false);
    let old = scenario(0.7, false);
    assert_same_sound(&edited, &fresh);
    assert!(difference(&edited, &old) > 0.005);
}

#[test]
fn nobody_prints_what_is_steered_through_an_effect_that_is_missing() {
    let mut anna = Rig::new("Anna");
    let (voice, _) = sing(&mut anna, 1);
    let (key, _) = sing(&mut anna, 1);
    let bus = anna
        .edit(|e| {
            let bus = e.add_track(TrackKind::Bus, "Keys", None)?;
            e.set_output(&[key], Some(bus))?;
            Ok(bus)
        })
        .unwrap();
    let gain = add_effect(&mut anna, voice, effect(), 0);
    let other = add_effect(&mut anna, bus, bens_effect(), 0);
    anna.edit(|e| {
        e.set_output(&[bus], None)?;
        e.set_side_chain(&[gain], Some(bus))
    })
    .unwrap();
    anna.plugins.uninstall(&bens_effect());
    let mut ben = share(&mut anna);
    until([&mut anna, &mut ben], "Anna is told", |[anna, ben]| {
        have_the_same(anna, ben) && anna.jobs().is_empty()
    });
    let end = Instant::now() + Duration::from_secs(4);
    until([&mut anna, &mut ben], "time passes", |_| {
        Instant::now() > end
    });
    let p = anna.project();
    let has_print = |p: &Project| {
        p.exact_print(&p.passages(voice)[0], &p.segments(voice)[0])
            .is_some()
    };
    assert!(!has_print(p));
    let told = anna.notices();
    let told: Vec<_> = told.iter().filter(|n| n.contains("Ben's Gain")).collect();
    assert_eq!(told.len(), 1, "{told:?}");
    anna.edit(|e| e.bypass_slot(other, true)).unwrap();
    agree(&mut anna, &mut ben);
    assert!(peak(&hear_the_same(&mut anna, &mut ben)) > 0.1);
}

#[test]
fn bounced_regions_hear_all_of_the_track_that_steers_them() {
    for through_a_bus in [false, true] {
        let mut rig = Rig::new("Anna");
        let (voice, long) = sing(&mut rig, 2);
        let (key, first) = sing(&mut rig, 1);
        let gate = rig.insert_effect(voice, Effect::Gate, None).unwrap();
        rig.edit(|e| {
            e.copy_clips(&[to(first, key, BAR)], false)?;
            // It goes on long after what is bounced.
            e.copy_clips(&[to(first, key, 20 * BAR)], false)?;
            let mut source = key;
            if through_a_bus {
                source = e.add_track(TrackKind::Bus, "Keys", None)?;
                e.set_output(&[key], Some(source))?;
                e.set_output(&[source], None)?;
            }
            e.set_side_chain(&[gate], Some(source))
        })
        .unwrap();
        rig.bounce_in_place(
            BounceSource::Regions(vec![long, first]),
            InPlaceOptions::default(),
        )
        .unwrap();
        done(&mut rig);
        let result = rig.take_finished().pop().unwrap().1.unwrap();
        let clip = rig.project().clip(result.regions[0]).unwrap();
        let file = rig.project().recording(clip.source).unwrap().file;
        let path = rig.song().join("files").join(format!("{file}.wav"));
        let sound = read(&path);
        // Both begin with the same wave. Then the voice goes on alone, while the
        // region of the key that was not chosen keeps the gate open.
        assert_loud(&sound, 1, 3, 0.8);
        assert_loud(&sound, 5, 7, 0.4);
        let frames = sound.len() as f64 / 2.;
        let bars = frames / rig.project().tempo().frames_at(BAR as f64);
        assert!(bars < 4., "{through_a_bus}: {bars} bars");
    }
}

#[test]
fn arming_a_group_leaves_out_the_instrument_of_somebody_else() {
    let mut anna = Rig::new("Anna");
    let (organ, _) = anna.add_instrument("Organ");
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    let (keys, _) = ben.add_instrument("Keys");
    let voice = ben
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    let group = ben
        .edit(|e| e.add_group("All", 1, &[voice, organ]))
        .unwrap();
    ben.edit(|e| e.set_group_setting(group, moss_project_model::Field::GROUP_RECORD_ENABLE, true))
        .unwrap();
    agree(&mut anna, &mut ben);
    ben.arm_track(keys, true);
    ben.arm_track(voice, true);
    ben.tick();
    assert!(ben.track_state(voice).armed && ben.track_state(keys).armed);
    assert!(!ben.track_state(organ).armed);
}

#[test]
fn output_pairs_share_one_version_and_switch_together() {
    let mut anna = Rig::new("Anna");
    anna.plugins
        .outputs
        .replace(vec!["Main".into(), "Room".into(), "Overheads".into()]);
    let (track, slot) = anna.add_instrument("Organ");
    let clip = play_notes(&mut anna, track, 0, &[60, 64]);
    let mut ben = share(&mut anna);
    let first = hear_the_same(&mut anna, &mut ben);
    let version = |s: &Session| {
        s.project()
            .version_for(s.project().clip(clip).unwrap())
            .unwrap()
            .0
            .clone()
    };
    let old = version(&ben);
    assert!(old.outputs.is_empty());
    assert!(ben.project().slot(slot).unwrap().output_names.len() > 1);
    let room = ben.edit(|e| e.add_output_bus(track)).unwrap();
    let overheads = ben.edit(|e| e.add_output_bus(track)).unwrap();
    assert!(ben.edit(|e| e.add_output_bus(track)).is_err());
    assert_eq!(ben.project().track(room).unwrap().name, "Room");
    assert_eq!(
        ben.project().track(overheads).unwrap().input,
        Some((track, 2))
    );
    agree(&mut anna, &mut ben);
    let full = hear_the_same(&mut anna, &mut ben);
    let all = version(&ben);
    assert_ne!(old.recipe, all.recipe);
    assert_eq!(all.outputs.len(), 2);
    assert!(all.files().all(|f| ben.file_state(f) == FileState::Ready));
    assert_same_sound(
        &full,
        &first
            .iter()
            .enumerate()
            .map(|(i, x)| x * if i % 2 == 0 { 1.75 } else { 0.25 })
            .collect::<Vec<_>>(),
    );
    for (bus, scale) in [(room, 0.25), (overheads, 0.5)] {
        anna.solo_tracks(&[bus], true);
        ben.solo_tracks(&[bus], true);
        let pair = hear_the_same(&mut anna, &mut ben);
        assert!((peak(&pair) - scale * peak(&first)).abs() < 1e-5);
        anna.solo_nothing();
        ben.solo_nothing();
    }
    anna.edit(|e| e.set_output(&[track], None)).unwrap();
    agree(&mut anna, &mut ben);
    let extras = hear_the_same(&mut anna, &mut ben);
    assert!((peak(&extras) - 0.75 * peak(&first)).abs() < 1e-5);
    assert_eq!(version(&ben).id, all.id);
    ben.edit(|e| e.remove_output_bus(track)).unwrap();
    agree(&mut anna, &mut ben);
    let one = hear_the_same(&mut anna, &mut ben);
    assert!((peak(&one) - 0.25 * peak(&first)).abs() < 1e-5);
    ben.undo(moss_project_model::UndoScope::Edits).unwrap();
    agree(&mut anna, &mut ben);
    assert_same_sound(&extras, &hear_the_same(&mut anna, &mut ben));
    assert_eq!(version(&ben).id, all.id);
    anna.render_track(track).unwrap();
    until(
        [&mut anna, &mut ben],
        "new render has all pairs",
        |[a, b]| have_the_same(a, b) && version(b).id != all.id && is_complete(b),
    );
    assert_eq!(version(&ben).outputs, all.outputs);
    assert_same_sound(&extras, &hear_the_same(&mut anna, &mut ben));
}

#[test]
fn both_people_hear_the_extra_output_hits_across_a_tempo_change() {
    let mut anna = Rig::new("Anna");
    anna.plugins.plays_hits.set(true);
    anna.plugins
        .outputs
        .replace(vec!["Main".into(), "Room".into()]);
    let (track, slot) = anna.add_instrument("Kit");
    anna.until("output names", |s| {
        s.project()
            .slot(slot)
            .is_some_and(|s| s.output_names.len() == 2)
    });
    let clip = anna
        .edit(|e| {
            e.add_output_bus(track)?;
            e.set_bpm(Bpm::new(125.).unwrap())?;
            e.add_tempo_point(128, Some(Bpm::new(93.75).unwrap()))?;
            let clip = e.add_midi_clip(track, 0, BAR, "Hits")?;
            let source = e.project().clip(clip).unwrap().source;
            let notes = [67, 142].map(|start| NewNote {
                hold: Default::default(),
                start,
                length: 16,
                key: 60,
                velocity: 100,
            });
            e.add_notes(source, &notes)?;
            Ok(clip)
        })
        .unwrap();
    let mut ben = share(&mut anna);
    let ready_version = |session: &Session| {
        let project = session.project();
        let (version, _) = project.version_for(project.clip(clip)?)?;
        (version.outputs.contains_key(&1)
            && version
                .files()
                .all(|file| session.file_state(file) == FileState::Ready))
        .then_some(version.id)
    };
    until(
        [&mut anna, &mut ben],
        "Ben has the first pair render",
        |[a, b]| {
            have_the_same(a, b) && is_complete(a) && is_complete(b) && ready_version(b).is_some()
        },
    );
    let first = ready_version(&ben).unwrap();
    anna.render_track(track).unwrap();
    until(
        [&mut anna, &mut ben],
        "Ben has the replacement pair render",
        |[a, b]| {
            have_the_same(a, b)
                && a.slot_state(slot).status == SlotStatus::Ready
                && is_complete(a)
                && is_complete(b)
                && ready_version(b).is_some_and(|id| id != first)
        },
    );
    let project = ben.project();
    let old = project.version(first).unwrap();
    let (replacement, _) = project.version_for(project.clip(clip).unwrap()).unwrap();
    assert_eq!(replacement.recipe, old.recipe);

    let listen = |rig: &mut Rig| {
        // Let the faders of the new plan settle while the transport is stopped.
        rig.advance(Duration::from_millis(20));
        rig.play_from(0);
        let sound = rig.advance(Duration::from_millis(10));
        rig.stop();
        sound
    };
    let live = listen(&mut anna);
    let hits: Vec<_> = live
        .as_chunks::<2>()
        .0
        .iter()
        .enumerate()
        .filter_map(|(frame, [left, _])| (left.abs() > 1e-5).then_some(frame))
        .collect();
    assert_eq!(hits, [100, 220]);
    assert_same_sound(&live, &listen(&mut ben));
}

#[test]
fn a_side_chain_can_listen_to_an_instrument_output_with_no_main_mix() {
    let mut anna = Rig::new("Anna");
    anna.plugins
        .outputs
        .replace(vec!["Main".into(), "Room".into()]);
    let (instrument, slot) = anna.add_instrument("Kit");
    anna.until("output names", |s| {
        s.project()
            .slot(slot)
            .is_some_and(|s| s.output_names.len() == 2)
    });
    let bus = anna.edit(|e| e.add_output_bus(instrument)).unwrap();
    play_notes(&mut anna, instrument, 0, &[60, 64]);
    let (track, _) = sing(&mut anna, 1);
    let gain = add_effect(&mut anna, track, effect(), 0);
    anna.edit(|e| {
        e.set_output(&[instrument, bus], None)?;
        e.set_side_chain(&[gain], Some(bus))
    })
    .unwrap();
    let mut ben = share(&mut anna);
    let sound = hear_the_same(&mut anna, &mut ben);
    assert!(peak(&sound) > 0.001 && peak(&sound) < 0.1);
    assert!(peak(&sound[96000..]) < 0.0001);
}

/// The two hidden apps have no plug-ins. Supply an old print from the
/// in-memory test host, then go offline before it can be replaced.
#[test]
#[ignore = "scripts/ui-tests/regions.py provides a temporary loopback project"]
fn drive_region_print_owner() {
    let mut invite = String::new();
    std::io::stdin().read_line(&mut invite).unwrap();
    let invite = invite.trim();
    assert!(invite.starts_with("moss://127.0.0.1:"));
    let mut owner = Rig::without_project("Print owner");
    owner.join(invite);
    owner.until("the reversed region and its recording", |s| {
        s.project()
            .clips()
            .any(|c| c.reversed && s.region_sound(c.id) == Some(RegionSound::UpToDate))
    });
    let track = owner.project().clips().find(|c| c.reversed).unwrap().track;
    let slot = add_effect(&mut owner, track, effect(), 128);
    owner.render_track(track).unwrap();
    owner.until("the shared print", |s| {
        let p = s.project();
        let passages = p.passages(track);
        let segments = p.segments(track);
        !passages.is_empty()
            && passages
                .iter()
                .all(|passage| p.exact_print(passage, &segments[0]).is_some())
            && s.sharing().unsent == 0
            && s.jobs().is_empty()
    });
    turn(&mut owner, slot, 64);
    owner.until("the new settings", |s| {
        s.sharing().unsent == 0 && s.jobs().is_empty()
    });
    owner.close();
}

#[test]
fn midi_fx_shared_synth_apply_and_undo() {
    use moss_project_model::{ControlKind, MidiEffect, NewControl, UndoScope};
    let mut anna = Rig::new("Anna");
    let mut ben = share(&mut anna);
    let track = anna
        .edit(|e| e.add_track(TrackKind::Instrument, "Pulse", None))
        .unwrap();
    anna.insert_instrument(track, moss_project_session::Instrument::Synth)
        .unwrap();
    let clip = play_notes(&mut anna, track, 0, &[60, 62, 65]);
    let source = anna.project().clip(clip).unwrap().source;
    let arp = anna
        .insert_midi_effect(track, MidiEffect::Arpeggiator, None)
        .unwrap();
    agree(&mut anna, &mut ben);
    anna.turn_knobs(arp, &[(3003, Some(60.))]).unwrap();
    ben.edit(|e| {
        e.group("Change pulse", |e| {
            e.turn_knobs(arp, &[(3001, Some(10.))])?;
            e.add_notes(
                source,
                &[NewNote {
                    hold: Default::default(),
                    start: 0,
                    length: BEAT,
                    key: 67,
                    velocity: 97,
                }],
            )?;
            e.add_controls(
                source,
                &[
                    NewControl::new(0, ControlKind::Controller(1), 0.2),
                    NewControl::new(0, ControlKind::Controller(64), 1.),
                    NewControl::new(3 * BEAT, ControlKind::Controller(64), 0.),
                ],
            )?;
            Ok(())
        })
    })
    .unwrap();
    agree(&mut anna, &mut ben);
    let before = anna.project().performance(track);
    assert_eq!(before.notes.len(), 24);
    assert_eq!(before.notes[1].key, 67);
    let sound = bounce(&mut anna);
    assert!(peak(&sound) > 0.001);
    assert!(sound == bounce(&mut ben));
    ben.apply_midi_effects(&[clip]).unwrap();
    agree(&mut anna, &mut ben);
    assert!(anna.project().slot(arp).unwrap().bypassed);
    assert_eq!(anna.project().performance(track), before);
    assert!(sound == bounce(&mut anna));
    ben.undo(UndoScope::Edits).unwrap();
    agree(&mut anna, &mut ben);
    assert!(!anna.project().slot(arp).unwrap().bypassed);
    assert_eq!(anna.project().notes(source).len(), 4);
    assert_eq!(anna.project().controls(source).len(), 3);
    assert_eq!(anna.project().performance(track), before);

    // A shared instrument feeding Anna's effect is printed for Ben. His
    // MIDI edit must invalidate that print just like a change to the notes.
    let effect = add_effect(&mut anna, track, effect(), 128);
    let printed = hear_the_same(&mut anna, &mut ben);
    assert!(peak(&printed) > 0.001);
    ben.turn_knobs(arp, &[(3001, Some(4.))]).unwrap();
    ben.tick();
    assert_eq!(ben.missing_effects(clip), [effect]);
    let slower = hear_the_same(&mut anna, &mut ben);
    let length = printed.len().min(slower.len());
    assert!(difference(&printed[..length], &slower[..length]) > 0.001);
}

#[test]
fn midi_fx_are_in_annas_instrument_version_and_locked_like_the_notes() {
    use moss_project_model::MidiEffect;
    let mut anna = Rig::new("Anna");
    let mut ben = share(&mut anna);
    let (track, _) = anna.add_instrument("Keys");
    let clip = play_notes(&mut anna, track, 0, &[60, 64]);
    let arp = anna
        .insert_midi_effect(track, MidiEffect::Arpeggiator, None)
        .unwrap();
    let wet = hear_the_same(&mut anna, &mut ben);
    assert!(peak(&wet) > 0.001);
    let recipe = |s: &Session| {
        s.project()
            .recipe_for(s.project().clip(clip).unwrap())
            .unwrap()
    };
    let original = recipe(&ben);
    assert!(ben.apply_midi_effects(&[clip]).is_err());
    assert!(ben.turn_knobs(arp, &[(3001, Some(1.))]).is_err());
    assert!(ben.bypass_plugin(arp, true).is_err());
    assert!(ben.remove_plugin(arp).is_err());
    assert!(
        ben.edit(|e| e.add_points(Automated::Knob(arp, 3001), &[(0, 0.)]))
            .is_err()
    );
    anna.edit(|e| e.add_points(Automated::Knob(arp, 3001), &[(0, 10. / 11.)]))
        .unwrap();
    agree(&mut anna, &mut ben);
    assert_ne!(recipe(&ben), original);
    assert_eq!(ben.region_sound(clip), Some(RegionSound::Older));
    let fast = hear_the_same(&mut anna, &mut ben);
    // Changing the last gate also changes the length of the rendered tail.
    let common = wet.len().min(fast.len());
    assert!(difference(&wet[..common], &fast[..common]) > 0.005);
}

fn check_slices(start: Ticks, end: Ticks, frame: i64) {
    let mut rig = Rig::new("Anna");
    let (track, clip) = sing(&mut rig, 1);
    rig.edit(|e| {
        e.move_clips(&[to(clip, track, start)])?;
        if end > start + BAR {
            e.loop_clips(&[clip], moss_project_model::Loop::Until(end))?;
        }
        e.flex(
            clip,
            &[moss_project_model::FlexPoint {
                frame,
                heard_at: frame,
            }],
            "Marker",
        )
    })
    .unwrap();
    let before = bounce(&mut rig);
    rig.take_finished();
    rig.slice_region(clip, moss_project_session::SliceAt::Flex)
        .unwrap();
    done(&mut rig);
    let result = rig.take_finished().pop().unwrap().1.unwrap();
    let new = rig.project().clip(result.regions[0]).unwrap();
    assert_eq!((new.start, new.repeats_until), (start, end));
    assert_same_slices(&before, &bounce(&mut rig));
}

#[test]
fn slices_start_on_beat_two() {
    check_slices(BEAT, BEAT + BAR, 24000);
}

#[test]
fn slices_keep_repeats() {
    check_slices(0, 3 * BAR, 24000);
}

#[test]
fn slices_share_the_note_frame() {
    check_slices(0, BAR, 24005);
}

#[test]
fn missing_sampler_layer_is_reported_and_kept() {
    let mut rig = Rig::new("Anna");
    let (_, audio) = sing(&mut rig, 1);
    let source = rig.project().clip(audio).unwrap().source;
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Layers", None))
        .unwrap();
    let slot = rig
        .insert_instrument(track, moss_project_session::Instrument::Sampler)
        .unwrap();
    rig.add_zone_from_recording(slot, source).unwrap();
    let clip = play_notes(&mut rig, track, 0, &[60]);
    let mut layer = moss_project_model::Zone::new(FileHash([81; 32]), 48000);
    layer.keys = (61, 61);
    let id = rig.add_zone(slot, layer).unwrap();
    bounce(&mut rig);
    let remarks = rig
        .take_finished()
        .pop()
        .unwrap()
        .1
        .unwrap()
        .remarks
        .join(" ");
    assert!(!remarks.contains("missing"), "{remarks}");
    layer.keys = (60, 60);
    rig.change_zone(id, layer).unwrap();
    rig.bounce_in_place(BounceSource::Regions(vec![clip]), InPlaceOptions::default())
        .unwrap();
    done(&mut rig);
    let remarks = rig
        .take_finished()
        .pop()
        .unwrap()
        .1
        .unwrap()
        .remarks
        .join(" ");
    assert!(
        remarks.contains("missing") && remarks.contains("Line"),
        "{remarks}"
    );
    assert!(!rig.project().clip(clip).unwrap().muted);
}

#[test]
fn missing_sampler_layer_fading_in_is_reported() {
    let mut rig = Rig::new("Anna");
    let (_, audio) = sing(&mut rig, 1);
    let source = rig.project().clip(audio).unwrap().source;
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Layers", None))
        .unwrap();
    let slot = rig
        .insert_instrument(track, moss_project_session::Instrument::Sampler)
        .unwrap();
    let low = rig.add_zone_from_recording(slot, source).unwrap();
    let missing = FileHash([81; 32]);
    rig.edit(|e| {
        let mut zone = *e.project().zone(low).unwrap().1;
        zone.velocities = (1, 63);
        e.change_zone(low, zone)
    })
    .unwrap();
    let mut high = moss_project_model::Zone::new(missing, 48000);
    high.velocities = (64, 127);
    rig.add_zone(slot, high).unwrap();
    let clip = rig
        .edit(|e| {
            let clip = e.add_midi_clip(track, 0, BAR, "Line")?;
            let source = e.project().clip(clip).unwrap().source;
            e.add_notes(
                source,
                &[NewNote {
                    hold: Default::default(),
                    start: 0,
                    length: BEAT / 2,
                    key: 60,
                    velocity: 60,
                }],
            )?;
            Ok(clip)
        })
        .unwrap();
    for (width, reported) in [(16., true), (0., false)] {
        rig.edit(|e| e.turn_knobs(slot, &[(2048, Some(width))]))
            .unwrap();
        let clip = rig.project().clip(clip).unwrap();
        let unavailable = rig.unavailable_audio(clip, 0..BAR);
        assert_eq!(
            unavailable.iter().any(|audio| audio.file == missing),
            reported,
            "{width}"
        );
    }
}

#[test]
fn stack_exports_follow_remote_faders_and_capture_a_single_bus() {
    let mut rig = Rig::new("Anna");
    let (a, _) = sing(&mut rig, 1);
    let (b, _) = sing(&mut rig, 1);
    let f = rig
        .create_track_stack(&[a, b], moss_project_model::StackKind::Folder, "Pair", None)
        .unwrap();
    rig.edit(|e| e.set_volume(f, -9.)).unwrap();
    let reference = bounce(&mut rig);
    assert!(peak(&reference) > 0.01);
    rig.take_finished();
    rig.toggle_stack(f, false, false);
    let folder = rig.folder().to_owned();
    let mut options = ExportOptions {
        format: Format::Float32.into(),
        ..Default::default()
    };
    options.render.include_volume_pan = true;
    rig.export_tracks(&[f], &folder, options).unwrap();
    done(&mut rig);
    let files = rig.take_finished().pop().unwrap().1.unwrap().files;
    assert_eq!(files.len(), 2);
    let sum: Vec<_> = read(&files[0])
        .iter()
        .zip(read(&files[1]))
        .map(|(a, b)| a + b)
        .collect();
    assert_same_sound(&reference, &sum);
    let bus = rig.convert_folder_stack(f).unwrap();
    rig.export_tracks(&[bus], &folder, options).unwrap();
    done(&mut rig);
    let files = rig.take_finished().pop().unwrap().1.unwrap().files;
    assert_eq!(files.len(), 1);
    assert_same_sound(&reference, &read(&files[0]));
    let outer = rig
        .create_track_stack(&[bus], moss_project_model::StackKind::Folder, "Outer", None)
        .unwrap();
    rig.edit(|e| e.set_volume(outer, -3.)).unwrap();
    let before = bounce(&mut rig);
    rig.take_finished();
    rig.bounce_in_place(BounceSource::Tracks(vec![bus]), InPlaceOptions::default())
        .unwrap();
    done(&mut rig);
    let result = rig.take_finished().pop().unwrap().1.unwrap();
    assert_eq!(result.tracks.len(), 1);
    assert_eq!(
        rig.project().track(result.tracks[0]).unwrap().stack,
        Some(outer)
    );
    assert_same_sound(&before, &bounce(&mut rig));
}

#[test]
fn stack_flatten_keeps_one_folder_gain_on_each_output_and_send() {
    let mut rig = Rig::new("Anna");
    let (a, _) = sing(&mut rig, 1);
    let sum = rig
        .create_track_stack(&[a], moss_project_model::StackKind::Summing, "Sum", None)
        .unwrap();
    let f = rig
        .create_track_stack(&[sum], moss_project_model::StackKind::Folder, "F", None)
        .unwrap();
    rig.edit(|e| {
        e.set_volume(sum, -1.)?;
        e.add_points(Automated::Volume(f), &[(0, -6.), (BAR, -12.)])?;
        Ok(())
    })
    .unwrap();
    let before = bounce(&mut rig);
    rig.flatten_track_stack(sum).unwrap();
    assert_same_sound(&before, &bounce(&mut rig));
    rig.edit(|e| {
        let mid = e.add_track(TrackKind::Bus, "Bridge", None)?;
        e.set_output(&[a], mid)?;
        e.set_output(&[mid], sum)?;
        let hall = e.add_track(TrackKind::Bus, "Hall", None)?;
        let post = e.add_send(a, hall)?;
        e.set_send_level(post, -1.)
    })
    .unwrap();
    let twice: Vec<_> = before.iter().map(|v| v * 2.).collect();
    assert_same_sound(&twice, &bounce(&mut rig));
    rig.edit(|e| {
        let pre = e.project().sends(a)[0].id;
        e.set_send_tap(pre, moss_project_model::Tap::PreFader)?;
        e.mute_tracks(&[f], true)
    })
    .unwrap();
    assert_eq!(peak(&bounce(&mut rig)), 0.);
}

#[test]
fn stack_combined_bounce_prints_only_unshared_folder_controls() {
    for (first_inside, mute) in [(false, false), (true, false), (false, true)] {
        let mut rig = Rig::new("Anna");
        let (a, _) = sing(&mut rig, 1);
        let (b, _) = sing(&mut rig, 1);
        let g = rig
            .create_track_stack(
                &[if first_inside { a } else { b }],
                moss_project_model::StackKind::Folder,
                "G",
                None,
            )
            .unwrap();
        let f = rig
            .create_track_stack(
                &[if first_inside { b } else { a }, g],
                moss_project_model::StackKind::Folder,
                "F",
                None,
            )
            .unwrap();
        rig.edit(|e| {
            e.set_volume(f, -3.)?;
            if mute {
                e.mute_tracks(&[g], true)?;
            } else {
                e.add_points(Automated::Volume(g), &[(0, -10.), (BAR, -5.)])?;
            }
            Ok(())
        })
        .unwrap();
        let before = bounce(&mut rig);
        rig.take_finished();
        rig.bounce_in_place(BounceSource::Tracks(vec![f]), InPlaceOptions::default())
            .unwrap();
        done(&mut rig);
        let result = rig.take_finished().pop().unwrap().1.unwrap();
        assert_eq!(
            rig.project().track(result.tracks[0]).unwrap().stack,
            Some(f)
        );
        assert_same_sound(&before, &bounce(&mut rig));
    }
}

#[test]
fn converting_a_folder_keeps_dry_and_wet_levels() {
    for (tap, dry) in [
        (moss_project_model::Tap::PostPan, true),
        (moss_project_model::Tap::PreFader, true),
        (moss_project_model::Tap::PostPan, false),
    ] {
        let mut rig = Rig::new("Anna");
        let (a, _) = sing(&mut rig, 1);
        let f = rig
            .create_track_stack(&[a], moss_project_model::StackKind::Folder, "Vox", None)
            .unwrap();
        let room = rig
            .edit(|e| {
                let room = e.add_track(TrackKind::Bus, "Room", None)?;
                let send = e.add_send(a, room)?;
                e.set_send_tap(send, tap)?;
                e.set_send_level(send, 0.)?;
                e.set_volume(f, -8.)?;
                if !dry {
                    e.set_output(&[a], None)?;
                }
                Ok(room)
            })
            .unwrap();
        rig.insert_effect(room, Effect::Reverb, None).unwrap();
        let before = bounce(&mut rig);
        rig.convert_folder_stack(f).unwrap();
        assert_same_sound(&before, &bounce(&mut rig));
    }
}

#[test]
fn a_send_that_nobody_has_opened_does_not_stop_a_stack_bounce() {
    let mut rig = Rig::new("Anna");
    let (voice, clip) = sing(&mut rig, 1);
    let choir = rig
        .create_track_stack(
            &[voice],
            moss_project_model::StackKind::Summing,
            "Choir",
            None,
        )
        .unwrap();
    rig.edit(|e| {
        let hall = e.add_track(TrackKind::Bus, "Hall", None)?;
        e.add_send(voice, hall)
    })
    .unwrap();
    let before = bounce(&mut rig);
    let source = BounceSource::Tracks(vec![choir]);
    rig.bounce_in_place(source, InPlaceOptions::default())
        .unwrap();
    done(&mut rig);
    assert!(rig.project().clip(clip).unwrap().muted);
    assert_same_sound(&before, &bounce(&mut rig));
}

#[test]
fn two_bounces_of_one_sound_at_the_same_moment_leave_one() {
    #[derive(Clone, Copy, Debug)]
    enum What {
        Region,
        Track,
        Stack,
    }
    use What::*;
    for (first, later) in [
        (Track, Track),
        (Track, Region),
        (Region, Track),
        (Stack, Track),
        (Region, Stack),
    ] {
        let mut anna = Rig::new("Anna");
        let (voice, clip) = sing(&mut anna, 2);
        let choir = anna
            .create_track_stack(
                &[voice],
                moss_project_model::StackKind::Summing,
                "Choir",
                None,
            )
            .unwrap();
        let mut ben = share(&mut anna);
        agree(&mut anna, &mut ben);
        until([&mut anna, &mut ben], "Ben has the voice", |[_, ben]| {
            ben.region_sound(clip) == Some(RegionSound::UpToDate)
        });
        let before = bounce(&mut anna);
        let print = |rig: &mut Rig, what| {
            let source = match what {
                Region => BounceSource::Regions(vec![clip]),
                Track => BounceSource::Tracks(vec![voice]),
                Stack => BounceSource::Tracks(vec![choir]),
            };
            rig.bounce_in_place(source, InPlaceOptions::default())
                .unwrap();
            done(rig);
        };
        // Ben is away, and Anna's print is on the server when he comes back.
        anna.close();
        ben.until("the server is gone", |ben| {
            matches!(ben.sharing().status, SharingStatus::Offline(_))
        });
        print(&mut ben, later);
        ben.close();
        anna.open();
        print(&mut anna, first);
        anna.until("the server has it", |anna| anna.sharing().unsent == 0);
        ben.open();
        agree(&mut anna, &mut ben);
        until([&mut anna, &mut ben], "only one is left", |[a, b]| {
            have_the_same(a, b) && a.project().clips().filter(|c| !c.muted).count() == 1
        });
        assert!(
            ben.notices().iter().any(|n| n.contains("two bounces")),
            "{first:?} {later:?}"
        );
        assert_same_sound(&before, &bounce(&mut anna));
    }
}

#[test]
fn stack_bounce_never_doubles_sources_with_outside_sends() {
    for source in [
        SourceAction::Mute,
        SourceAction::Delete,
        SourceAction::Leave,
    ] {
        let mut rig = Rig::new("Anna");
        let (a, clip) = sing(&mut rig, 1);
        let choir = rig
            .create_track_stack(&[a], moss_project_model::StackKind::Summing, "Choir", None)
            .unwrap();
        rig.edit(|e| {
            let hall = e.add_track(TrackKind::Bus, "Hall", None)?;
            let send = e.add_send(a, hall)?;
            e.set_send_level(send, 0.)
        })
        .unwrap();
        let before = bounce(&mut rig);
        rig.take_finished();
        let job = rig.bounce_in_place(
            BounceSource::Tracks(vec![choir]),
            InPlaceOptions {
                source,
                ..Default::default()
            },
        );
        if source == SourceAction::Leave {
            job.unwrap();
            done(&mut rig);
            let result = rig.take_finished().pop().unwrap().1.unwrap();
            assert!(result.remarks.iter().any(|r| r.contains("Hall")));
            assert!(rig.project().clip(result.regions[0]).unwrap().muted);
        } else {
            assert!(job.unwrap_err().to_string().contains("Hall"));
            assert_eq!(rig.bounce_jobs().count(), 0);
        }
        assert!(!rig.project().clip(clip).unwrap().muted);
        assert_same_sound(&before, &bounce(&mut rig));
    }
}

#[test]
fn stack_duplicates_ignore_hidden_buses_after_the_last_row() {
    let mut rig = Rig::new("Anna");
    let (b, c) = rig
        .edit(|e| {
            let a = e.add_track(TrackKind::Audio, "A", None)?;
            let bus = e.add_track(TrackKind::Bus, "Bus 1", None)?;
            e.add_send(a, bus)?;
            Ok((
                e.add_track(TrackKind::Audio, "B", None)?,
                e.add_track(TrackKind::Audio, "C", None)?,
            ))
        })
        .unwrap();
    let copies = rig.duplicate_tracks(&[b, c]).unwrap();
    let rows: Vec<_> = rig
        .project()
        .tracks_in_order()
        .into_iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(rows[rows.len() - 4..], [b, c, copies[0], copies[1]]);
}

#[test]
fn a_future_insert_cannot_be_opened_rendered_or_skipped_in_a_bounce() {
    for (unknown, notes) in [(false, false), (true, false), (false, true)] {
        let mut rig = Rig::new("Anna");
        let (track, clip) = if notes {
            let (track, _) = rig.add_instrument("Organ");
            (track, play_notes(&mut rig, track, 0, &[60]))
        } else {
            sing(&mut rig, 1)
        };
        let slot = support::future_slot(&mut rig, track, unknown);
        rig.tick();
        assert_eq!(rig.slot_state(slot).status, SlotStatus::NeedsUpdate);
        if notes {
            assert!(
                rig.project()
                    .first_segment(track)
                    .iter()
                    .any(|s| s.id == slot)
            );
        } else {
            assert!(rig.missing_effects(clip).contains(&slot));
        }
        assert!(
            rig.open_plugin_window(slot)
                .unwrap_err()
                .to_string()
                .contains("newer Moss")
        );
        assert!(
            rig.render_track(track)
                .unwrap_err()
                .to_string()
                .contains("newer Moss")
        );
        let path = rig.folder().join("Incomplete.wav");
        let job = rig
            .bounce(&path, BounceRange::Song, Format::Float32)
            .unwrap();
        rig.set_late(job, Late::GoOn);
        rig.until("the bounce was refused", |s| {
            s.bounce_jobs().next().is_none()
        });
        let why = rig.take_finished_job(job).unwrap().unwrap_err();
        assert!(why.contains("newer Moss"), "{why}");
        assert!(!path.exists());
    }
}

/// Ben has another build of Anna's effect, or none. It is in her file.
#[test]
fn my_effect_behind_a_build_that_only_the_other_has_is_printed() {
    let mut anna = Rig::new("Anna");
    let (track, _) = sing(&mut anna, 1);
    anna.plugins.build.set(1);
    let slot = add_effect(&mut anna, track, effect(), 128);
    assert_eq!(
        anna.project().slot(slot).unwrap().plugin_build,
        Some([1; 16])
    );
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    add_effect(&mut ben, track, bens_effect(), 100);
    agree(&mut anna, &mut ben);
    hear_the_same(&mut anna, &mut ben);
}

/// The sound is the same one. Only its mark has come while the file was made.
#[test]
fn a_build_entered_during_a_bounce_in_place_is_no_edit_of_the_source() {
    let mut rig = Rig::new("Anna");
    let (track, slot) = rig.add_instrument("Keys");
    let clip = play_notes(&mut rig, track, 0, &[60, 64]);
    rig.until("it is ready", |rig| {
        rig.slot_state(slot).status == SlotStatus::Ready
    });
    let options = InPlaceOptions {
        source: SourceAction::Delete,
        ..Default::default()
    };
    rig.bounce_in_place(BounceSource::Tracks(vec![track]), options)
        .unwrap();
    rig.tick();
    rig.edit(|e| e.set_plugin_build(slot, Some([9; 16])))
        .unwrap();
    done(&mut rig);
    let (_, result) = rig.take_finished().pop().unwrap();
    let said = result.unwrap().remarks.join(" ");
    assert!(!said.contains("edited"), "{said}");
    assert!(rig.project().clip(clip).is_none(), "{said}");
}

#[test]
fn sampler_panel_additions_get_separate_keys() {
    let mut rig = Rig::new("Anna");
    let (_, audio) = sing(&mut rig, 1);
    let source = rig.project().clip(audio).unwrap().source;
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Layers", None))
        .unwrap();
    let slot = rig
        .insert_instrument(track, moss_project_session::Instrument::Sampler)
        .unwrap();
    let first = rig.add_zone_from_recording(slot, source).unwrap();
    let second = rig.add_zone_from_recording(slot, source).unwrap();
    for (id, key) in [(first, 48), (second, 49)] {
        let z = rig.project().zone(id).unwrap().1;
        assert_eq!((z.root, z.keys), (key, (key, key)));
    }
}

#[test]
fn sampler_panel_preserves_manual_ranges_and_undo_restores_the_whole_keyboard() {
    use moss_project_model::UndoScope;
    let mut rig = Rig::new("Anna");
    let (_, audio) = sing(&mut rig, 1);
    let source = rig.project().clip(audio).unwrap().source;
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Layers", None))
        .unwrap();
    let slot = rig
        .insert_instrument(track, moss_project_session::Instrument::Sampler)
        .unwrap();
    let first = rig.add_zone_from_recording(slot, source).unwrap();
    let original = *rig.project().zone(first).unwrap().1;
    assert_eq!((original.root, original.keys), (60, (0, 127)));
    let second = rig.add_zone_from_recording(slot, source).unwrap();
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(*rig.project().zone(first).unwrap().1, original);
    assert!(rig.project().zone(second).is_none());
    rig.redo(UndoScope::Edits).unwrap();
    assert_eq!(rig.project().zone(second).unwrap().1.keys, (49, 49));
    rig.remove_zone(second).unwrap();
    // A loop, a trim and a gain say nothing about keys.
    let mut shaped = original;
    (shaped.start, shaped.gain_db) = (100, -3.);
    shaped.sustain = Some((200, shaped.end));
    rig.change_zone(first, shaped).unwrap();
    let second = rig.add_zone_from_recording(slot, source).unwrap();
    (shaped.root, shaped.keys) = (48, (48, 48));
    assert_eq!(*rig.project().zone(first).unwrap().1, shaped);
    assert_eq!(rig.project().zone(second).unwrap().1.keys, (49, 49));
    rig.remove_zone(second).unwrap();
    let mut custom = original;
    custom.keys = (48, 77);
    rig.change_zone(first, custom).unwrap();
    let third = rig.add_zone_from_recording(slot, source).unwrap();
    assert_eq!(rig.project().zone(third).unwrap().1.root, 78);
    assert_eq!(*rig.project().zone(first).unwrap().1, custom);
    rig.remove_zone(third).unwrap();
    // On the whole keyboard it makes room, also with another root: a dropped file gets that of
    // its pitch.
    custom.root = 70;
    custom.keys = (0, 127);
    rig.change_zone(first, custom).unwrap();
    rig.add_zone_from_recording(slot, source).unwrap();
    assert_eq!(rig.project().zone(first).unwrap().1.keys, (48, 48));
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(rig.zones(slot).count(), 1);
    assert_eq!(*rig.project().zone(first).unwrap().1, custom);
}

#[test]
fn sampler_panel_concurrent_drops_converge() {
    let mut anna = Rig::new("Anna");
    let (_, audio) = sing(&mut anna, 1);
    let source = anna.project().clip(audio).unwrap().source;
    let track = anna
        .edit(|e| e.add_track(TrackKind::Instrument, "Layers", None))
        .unwrap();
    let slot = anna
        .insert_instrument(track, moss_project_session::Instrument::Sampler)
        .unwrap();
    anna.add_zone_from_recording(slot, source).unwrap();
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    anna.add_zone_from_recording(slot, source).unwrap();
    ben.add_zone_from_recording(slot, source).unwrap();
    agree(&mut anna, &mut ben);
    assert_eq!(anna.zones(slot).count(), 3);
}

#[test]
fn a_file_plays_from_its_own_frame_and_stays_out_of_the_bounce() {
    let mut rig = Rig::new("Test");
    let (track, clip) = sing(&mut rig, 1);
    // Nothing of the track is heard in it.
    bend_the_mix(&mut rig, track);
    let source = rig.project().clip(clip).unwrap().source;
    let file = rig.project().recording(source).unwrap().file;
    let samples = rig.frames(file).unwrap();
    let before = bounce(&mut rig);
    rig.play_from(BAR);
    rig.play_file(file, 1234).unwrap();
    assert!(!rig.transport().playing);
    let heard = rig.advance(support::TICK);
    assert_eq!(&heard[..2], &[0., 0.]);
    assert_eq!(&heard[512..], &samples[2468 + 512..2468 + heard.len()]);
    assert_eq!(
        rig.listening().unwrap().frame,
        Some(1234 + heard.len() as u64 / 2)
    );
    assert_eq!(bounce(&mut rig), before);
    rig.play_file(file, u64::MAX).unwrap();
    let end = samples.len() as u64 / 2;
    assert_eq!(rig.listening().unwrap().frame, Some(end));
    assert_eq!(peak(&rig.advance(Duration::from_millis(50))[2048..]), 0.);
    rig.play_file(file, 0).unwrap();
    rig.local_transport(moss_project_session::Audition::Play(Some(2 * BAR)))
        .unwrap();
    assert!(rig.listening().is_none());
    assert_eq!(peak(&rig.advance(Duration::from_millis(50))[2048..]), 0.);
}

#[test]
fn a_file_that_is_added_plays_under_the_bent_lines_of_its_track() {
    let mut rig = Rig::new("A");
    let (track, clip) = sing(&mut rig, 1);
    let lanes = bend_the_mix(&mut rig, track);
    let points = |rig: &Rig| lanes.map(|of| rig.project().points(of));
    let old = points(&rig);
    let first = bounce(&mut rig);
    rig.edit(|e| e.copy_clips(&[to(clip, track, BAR)], false))
        .unwrap();
    let twice = bounce(&mut rig);
    rig.undo(moss_project_model::UndoScope::Edits).unwrap();
    let file = file_of(&rig, clip);
    rig.edit(|e| {
        let place = e.free_place(file, 96_000, Some(track), BAR);
        assert_eq!(place.track, Some(track));
        e.add_audio_file(file, 96_000, place)
    })
    .unwrap();
    assert_eq!(points(&rig), old);
    assert_every_sample(&twice, &bounce(&mut rig));
    rig.undo(moss_project_model::UndoScope::Edits).unwrap();
    assert_eq!(points(&rig), old);
    assert_every_sample(&first, &bounce(&mut rig));
}

#[test]
fn files_and_sampler_zones_replace_each_other_and_record_ends_the_file() {
    let mut rig = Rig::new("Test");
    let (_, clip) = sing(&mut rig, 1);
    let source = rig.project().clip(clip).unwrap().source;
    let file = rig.project().recording(source).unwrap().file;
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let slot = rig
        .insert_instrument(track, moss_project_session::Instrument::Sampler)
        .unwrap();
    let zone = rig.add_zone_from_recording(slot, source).unwrap();
    let (_, other) = sing_frames(&mut rig, 48_000);
    let other = rig.project().clip(other).unwrap().source;
    let other = rig.project().recording(other).unwrap().file;
    rig.select_track(Some(track));
    rig.tick();
    rig.play_file(file, 0).unwrap();
    let heard = rig.advance(support::TICK);
    assert_eq!(&heard[..], &rig.frames(file).unwrap()[..heard.len()]);
    rig.play_file(other, 40_000).unwrap();
    let heard = rig.advance(Duration::from_millis(50));
    let samples = &rig.frames(other).unwrap()[80_000..];
    assert_eq!(&heard[2048..], &samples[2048..heard.len()]);
    rig.tick();
    assert_eq!(rig.listening().unwrap().file, other);
    rig.preview_zone(zone, true);
    rig.tick();
    assert!(rig.listening().is_none());
    assert!(peak(&rig.advance(Duration::from_millis(50))[2048..]) > 0.01);
    rig.play_file(file, 0).unwrap();
    rig.preview_zone(zone, false);
    rig.advance(support::TICK);
    rig.tick();
    assert_eq!(rig.listening().unwrap().file, file);
    rig.record().unwrap();
    assert!(rig.listening().is_none());
    assert!(rig.play_file(file, 0).is_err());
    assert!(rig.transport().recording);
    rig.cancel_recording();
}

#[test]
fn sampler_panel_is_local_and_stops_on_release_toggle_stop_and_removal() {
    let mut rig = Rig::new("Anna");
    let (_, audio) = sing(&mut rig, 1);
    let source = rig.project().clip(audio).unwrap().source;
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Layers", None))
        .unwrap();
    let slot = rig
        .insert_instrument(track, moss_project_session::Instrument::Sampler)
        .unwrap();
    let id = rig.add_zone_from_recording(slot, source).unwrap();
    let mut layer = *rig.project().zone(id).unwrap().1;
    layer.pan = 1.;
    layer.velocities = (1, 2);
    let right = rig.add_zone(slot, layer).unwrap();
    let hear = |rig: &mut Rig| rig.let_pass(Duration::from_millis(60));
    for mode in [0., 1., 2.] {
        rig.turn_knobs(slot, &[(2040, Some(mode))]).unwrap();
        rig.tick();
        rig.preview_zone(right, true);
        let sound = hear(&mut rig);
        assert!(peak(&sound) > 0.01);
        assert!(sound.iter().step_by(2).all(|x| x.abs() < 1e-6));
        rig.preview_zone(right, false);
        let released = hear(&mut rig);
        if mode != 0. {
            assert!(peak(&released) > 0.01);
            rig.preview_zone(right, true);
        }
        assert_eq!(peak(&hear(&mut rig)[2048..]), 0.);
        rig.preview_zone(id, true);
        assert!(peak(&hear(&mut rig)) > 0.01);
        rig.stop();
        assert_eq!(peak(&hear(&mut rig)[2048..]), 0.);
    }
    let before = bounce(&mut rig);
    rig.preview_zone(right, true);
    assert_eq!(bounce(&mut rig), before);
    rig.remove_zone(right).unwrap();
    assert_eq!(peak(&hear(&mut rig)[2048..]), 0.);
}

#[test]
fn sampler_panel_batch_and_region_take_free_keys_and_a_full_drop_is_atomic() {
    use moss_project_session::SampleTarget;
    let mut rig = Rig::new("Anna");
    let (_, clip) = sing(&mut rig, 1);
    let first = rig.folder().join("voice.wav");
    let second = rig.folder().join("second.wav");
    std::fs::copy(&first, &second).unwrap();
    let paths = [first, second];
    let wait = |rig: &mut Rig| {
        rig.until("sample files loaded", |s| {
            !s.jobs().iter().any(|j| j.kind == JobKind::Importing)
        })
    };
    rig.add_zones_from_files(SampleTarget::New, &paths).unwrap();
    wait(&mut rig);
    let slot = rig
        .project()
        .strips_in_order()
        .into_iter()
        .find_map(|t| rig.project().instrument(t.id))
        .unwrap()
        .id;
    let loaded: Vec<_> = rig
        .zones(slot)
        .map(|(id, z)| {
            (
                rig.editor().zone_name(id).unwrap().to_owned(),
                z.root,
                z.keys,
            )
        })
        .collect();
    assert_eq!(
        loaded,
        [
            ("voice.wav".into(), 48, (48, 48)),
            ("second.wav".into(), 49, (49, 49))
        ]
    );
    let target = SampleTarget::Slot(slot);
    rig.add_zone_from_region(target, clip).unwrap();
    done(&mut rig);
    assert_eq!(rig.zones(slot).last().unwrap().1.keys, (50, 50));
    let (id, zone) = rig.zones(slot).next().unwrap();
    let mut full = *zone;
    full.keys = (48, 126);
    rig.change_zone(id, full).unwrap();
    rig.add_zones_from_files(target, &paths).unwrap();
    wait(&mut rig);
    assert_eq!(rig.zones(slot).count(), 3);
    assert!(rig.notices().iter().any(|s| s.contains("No free key")));
}

#[test]
fn sampler_panel_cannot_audition_or_record_notes_during_midi_recording() {
    let mut rig = Rig::new("Anna");
    let (voice, audio) = sing(&mut rig, 1);
    let source = rig.project().clip(audio).unwrap().source;
    rig.edit(|e| e.mute_tracks(&[voice], true)).unwrap();
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let slot = rig
        .insert_instrument(track, moss_project_session::Instrument::Sampler)
        .unwrap();
    let id = rig.add_zone_from_recording(slot, source).unwrap();
    rig.select_track(Some(track));
    rig.arm_track(track, true);
    rig.set_preferences(moss_project_session::Preferences {
        metronome_while_recording: false,
        ..Default::default()
    })
    .unwrap();
    rig.tick();
    rig.record().unwrap();
    rig.play_for(Duration::from_secs(3));
    assert!(!rig.audition(Some(track)));
    rig.preview_zone(id, true);
    assert_eq!(peak(&rig.play_for(Duration::from_millis(100))), 0.);
    rig.preview_zone(id, false);
    rig.stop();
    assert!(rig.project().performance(track).notes.is_empty());
}

#[test]
fn the_beginning_of_a_hit_behind_the_end_of_a_sample_is_no_slice() {
    use moss_project_session::{Analysis, SliceBy, Transient};
    let hit = |frame, loudest| Transient {
        frame,
        loudest,
        strength: 1.,
    };
    let analysis = Analysis {
        transients: vec![hit(10_000, 10_400), hit(47_700, 48_300)],
        mode: moss_project_model::FlexMode::Slicing,
    };
    for (end, cuts) in [
        (48_000, vec![10_000]),
        // All of the attack is in it, and the slice is long enough.
        (48_320, vec![10_000, 47_700]),
        (96_000, vec![10_000, 47_700]),
    ] {
        let found = SliceBy::Transients(&analysis, 100).borders(0, end, 92);
        assert_eq!(found.unwrap().0, cuts, "up to {end}");
    }
}

#[test]
fn sampler_slice_methods_keep_drum_frames_and_replay_the_loop() {
    use moss_project_model::{SliceEdit, SliceMapping};
    use moss_project_session::{Instrument, SliceBy};
    let mut rig = Rig::new("Anna");
    let path = rig.folder().join("Drums.wav");
    let mut drums = vec![0.; 192000];
    for beat in 0..4 {
        for i in 0..4000 {
            let t = i as f32;
            let sample = (t * 0.25).sin() * (-t / 600.).exp() * (0.25 + 0.1 * beat as f32);
            let at = 2 * (beat * 24000 + 800 + i);
            drums[at..at + 2].fill(sample);
        }
    }
    write_wav(&path, &drums, 48000., 2, Format::Float32).unwrap();
    let store = Store::open(rig.song().join("files")).unwrap();
    let file = FileHash(store.put_file(&path).unwrap().0);
    let clip = rig
        .edit(|e| {
            let track = e.add_track(TrackKind::Audio, "Beat", None)?;
            e.add_recording(
                track,
                NewRecording {
                    file,
                    frames: 96000,
                    beat_zero: 0,
                    bpm: None,
                    follow_tempo: false,
                },
                0,
                0,
                "Beat",
            )
        })
        .unwrap();
    rig.until("drum hits", |s| s.analysis(file).is_some());
    let analysis = rig.analysis(file).unwrap();
    assert_eq!(analysis.transients.len(), 4);
    let hits: Vec<_> = analysis.transients.iter().map(|h| h.frame).collect();
    for (i, &frame) in hits.iter().enumerate() {
        assert!(frame.abs_diff(i as u64 * 24000 + 800) < 600);
    }
    let before = bounce(&mut rig);
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Slices", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::Sampler).unwrap();
    let source = rig.project().clip(clip).unwrap().source;
    let mut id = rig.add_zone_from_recording(slot, source).unwrap();
    let grid = vec![24000, 48000, 72000];
    let (strong, limited) = SliceBy::Transients(&analysis, 100)
        .borders(0, 96000, 2)
        .unwrap();
    assert!(limited);
    assert_eq!(
        strong,
        [analysis
            .transients
            .iter()
            .max_by(|a, b| a.strength.total_cmp(&b.strength))
            .unwrap()
            .frame]
    );
    for (method, expected) in [
        (SliceBy::Transients(&analysis, 100), &hits),
        (SliceBy::Frames(&grid), &grid),
        (SliceBy::Beats("1/4", 120.), &grid),
        (SliceBy::Equal(4), &grid),
    ] {
        let (cuts, limited) = method.borders(0, 96000, 92).unwrap();
        assert!(!limited);
        assert_eq!(&cuts, expected);
        let set = rig
            .edit(|e| e.edit_slices(id, SliceEdit::Cut(cuts, 36, SliceMapping::Chromatic)))
            .unwrap();
        assert_eq!(
            set.iter().skip(1).map(|s| s.1.start).collect::<Vec<_>>(),
            *expected
        );
        id = set[0].0;
    }
    rig.edit(|e| {
        e.mute_clips(&[clip], true)?;
        let midi = e.add_midi_clip(track, 0, BAR, "Drums")?;
        let source = e.project().clip(midi).unwrap().source;
        let notes: Vec<_> = (0..4)
            .map(|i| NewNote {
                hold: Default::default(),
                start: i * BEAT,
                length: BEAT,
                key: 36 + i as u8,
                velocity: 127,
            })
            .collect();
        e.add_notes(source, &notes)?;
        Ok(())
    })
    .unwrap();
    assert_same_sound(&before, &bounce(&mut rig));
}

#[test]
fn mapping_keeps_slices_in_their_order() {
    use moss_project_model::{SliceEdit, SliceMapping, Zone};
    use moss_project_session::Instrument;
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Slices", None))
        .unwrap();
    let slot = rig.insert_instrument(track, Instrument::Sampler).unwrap();
    let id = rig
        .add_zone(slot, Zone::new(FileHash([1; 32]), 96000))
        .unwrap();
    let cuts = vec![24000, 48000, 72000];
    let four = rig
        .edit(|e| e.edit_slices(id, SliceEdit::Cut(cuts, 36, SliceMapping::Chromatic)))
        .unwrap();
    let first = four[0].0;
    rig.edit(|e| e.edit_slices(first, SliceEdit::Insert(12000, SliceMapping::Chromatic)))
        .unwrap();
    let five = rig.editor().slice_set(first).unwrap();
    let keys: Vec<_> = five
        .iter()
        .map(|(_, z)| (z.start, z.root, z.keys))
        .collect();
    assert_eq!(
        keys,
        [
            (0, 36, (36, 36)),
            (12000, 37, (37, 37)),
            (24000, 38, (38, 38)),
            (48000, 39, (39, 39)),
            (72000, 40, (40, 40)),
        ]
    );
    rig.map_zones(slot, 36).unwrap();
    assert_eq!(rig.editor().slice_set(first).unwrap(), five);
}

const REFUSED: &str = "Another region would sound different. Select it too, or move it away.";

/// The song sounds as before, or the join is refused and nothing has changed.
#[track_caller]
fn same_or_refused(
    rig: &mut Rig,
    join: impl FnOnce(&mut Rig) -> Result<Joined, moss_project_session::SessionError>,
) -> bool {
    let (before, old) = (bounce(rig), regions(rig));
    assert!(peak(&before) > 0.01);
    match join(rig) {
        Ok(Joined::Now(_)) => {}
        Ok(Joined::Later(id)) => drop(finish_join(rig, id).unwrap()),
        Err(why) => {
            assert_eq!(why.to_string(), REFUSED);
            assert_eq!(regions(rig), old);
            return false;
        }
    }
    assert_every_sample(&before, &bounce(rig));
    true
}

fn file_of(rig: &Rig, clip: ClipId) -> FileHash {
    let p = rig.project();
    p.recording(p.clip(clip).unwrap().source).unwrap().file
}

/// A folder of takes that are parts of the first file, each beginning at another frame.
fn folder(rig: &mut Rig, track: TrackId, (start, end): (Ticks, Ticks), frames: &[f64]) -> ClipId {
    use moss_project_model::{NewTake, NewTakes};
    let p = rig.project();
    let voice = p.recording(p.clips().next().unwrap().source).unwrap();
    let takes = NewTakes {
        file: voice.file,
        frames: voice.frames,
        bpm: Default::default(),
        takes: (frames.iter())
            .map(|&frame| NewTake { start, end, frame })
            .collect(),
    };
    rig.edit(|e| Ok(e.record_takes(track, &takes, "Verse")?[0]))
        .unwrap()
}

/// Chooses the takes with these numbers from one place in the folder to the next, or
/// silence.
fn comp(rig: &mut Rig, folder: ClipId, parts: &[(Ticks, Ticks, Option<usize>)]) {
    let p = rig.project();
    let clip = p.clip(folder).unwrap();
    let takes = &p.takes_of(clip).unwrap().takes;
    let strokes = parts
        .iter()
        .map(|&(start, end, take)| moss_project_model::Stroke {
            start: clip.source_start + start,
            end: clip.source_start + end,
            take: take.map(|i| takes[i].id),
        });
    let strokes: Vec<_> = strokes.collect();
    rig.edit(|e| e.comp(folder, &strokes)).unwrap();
}

/// The crossfade from the first region runs through a seam of the comp into the last one.
#[test]
fn a_crossing_through_a_seam_is_not_heard_in_more_than_before() {
    use moss_project_model::FadeType;
    let mut rig = Rig::new("A");
    let (track, a) = sing(&mut rig, 3);
    let file = file_of(&rig, a);
    let half = BEAT / 2;
    let end = BAR + 3 * half;
    rig.edit(|e| e.trim_right(&[(a, BAR)])).unwrap();
    let voice = folder(&mut rig, track, (BAR, end), &[48_000., 120_000.]);
    comp(&mut rig, voice, &[(half, 3 * half, Some(0))]);
    let pair = rig.edit(|e| {
        let parts = e.flatten_takes(&[voice])?;
        assert_eq!(parts.len(), 2);
        let late = NewRecording {
            frames: 288_000,
            beat_zero: 48_000,
            ..take(file)
        };
        let d = e.add_recording(track, late, end, end, "D")?;
        e.set_fade_length(&[a], false, 1400.)?;
        e.set_fade_length(&parts[1..], false, 600.)?;
        e.set_fade_type(&[a, parts[1]], FadeType::X)?;
        Ok([parts[1], d])
    });
    let pair = pair.unwrap();
    let spans = rig.project().audio_spans(track);
    assert_eq!((spans[0].fade_out_ms, spans[2].fade_out_ms), (1400., 600.));
    assert!(spans[2].fade_in_ms > 0. && spans[2].seam_before);
    same_or_refused(&mut rig, |r| r.join_regions(&pair, None));
}

/// The fade of the folder goes on in the right half, which stays.
#[test]
fn half_of_a_comp_does_not_take_the_fade_from_the_other_half() {
    let mut rig = Rig::new("A");
    let left = take_folder(&mut rig);
    comp(&mut rig, left, &[(0, BAR / 2, Some(0))]);
    rig.edit(|e| {
        e.set_fade_length(&[left], true, 1500.)?;
        e.split_clips(&[left], BAR / 2)
    })
    .unwrap();
    same_or_refused(&mut rig, |r| r.flatten_and_merge(&[left], None));
}

/// Two imports of one file play as one sound up to the new tempo, where a crossfade is.
#[test]
fn a_join_at_once_keeps_the_crossing_at_a_new_tempo() {
    use moss_project_model::{Bpm, FadeType};
    let mut rig = Rig::new("A");
    let (track, first) = sing(&mut rig, 3);
    let file = file_of(&rig, first);
    let pair = rig.edit(|e| {
        e.delete_clips(&[first])?;
        e.set_bpm(Bpm::new(60.).unwrap())?;
        e.write_tempo(&[(2 * BEAT, Bpm::new(120.).unwrap(), None)])?;
        let voice = NewRecording {
            frames: 288_000,
            bpm: Some(Bpm::new(120.).unwrap()),
            follow_tempo: true,
            ..take(file)
        };
        let a = e.add_recording(track, voice.clone(), 0, 0, "A")?;
        e.trim_right(&[(a, BEAT)])?;
        let b = e.add_recording(track, voice, 0, BEAT, "B")?;
        let c = e.split_clips(&[b], 2 * BEAT)?[0];
        e.set_fade_length(&[b], false, 500.)?;
        e.set_fade_type(&[b], FadeType::EqP)?;
        Ok([b, c])
    });
    let pair = pair.unwrap();
    let spans = rig.project().audio_spans(track);
    assert_eq!(spans.len(), 2);
    assert_eq!(spans[0].cross_out, FadeType::EqP);
    same_or_refused(&mut rig, |r| r.join_regions(&pair, None));
}

/// The last region has nothing before its first frame, so the two crossfades never meet.
#[test]
fn a_crossing_without_material_does_not_stop_a_join() {
    use moss_project_model::FadeType;
    let mut rig = Rig::new("A");
    let (track, a) = sing(&mut rig, 3);
    let file = file_of(&rig, a);
    let pair = rig.edit(|e| {
        let whole = NewRecording {
            frames: 288_000,
            ..take(file)
        };
        e.trim_right(&[(a, BAR)])?;
        let b = e.add_recording(track, whole.clone(), BAR, BAR, "B")?;
        e.trim_right(&[(b, BAR + BEAT)])?;
        let c = e.add_recording(track, whole, BAR + BEAT, BAR + BEAT, "C")?;
        e.set_fade_length(&[a, b], false, 900.)?;
        e.set_fade_type(&[a, b], FadeType::X)?;
        Ok([b, c])
    });
    let pair = pair.unwrap();
    assert!(same_or_refused(&mut rig, |r| r.join_regions(&pair, None)));
}

#[test]
fn a_silent_folder_in_a_gap_does_not_stop_a_join() {
    let mut rig = Rig::new("A");
    let (track, a) = sing(&mut rig, 2);
    let b = rig.edit(|e| {
        let b = e.split_clips(&[a], BAR)?[0];
        e.trim_right(&[(a, BAR / 2), (b, BAR + BAR / 2)])?;
        Ok(b)
    });
    let b = b.unwrap();
    let gap = (BAR / 2 + BEAT / 2, BAR - BEAT / 2);
    let silent = folder(&mut rig, track, gap, &[0., 48_000.]);
    comp(&mut rig, silent, &[(0, BEAT, None)]);
    assert_eq!(rig.project().clips_on(track).count(), 3);
    assert_eq!(rig.project().audio_spans(track).len(), 2);
    assert!(same_or_refused(&mut rig, |r| r.join_regions(&[a, b], None)));
}

#[test]
fn a_curve_that_nobody_hears_does_not_stop_a_join() {
    let mut rig = Rig::new("A");
    let voice = take_folder(&mut rig);
    comp(&mut rig, voice, &[(BEAT, 2 * BEAT, Some(0))]);
    let parts = rig.edit(|e| {
        let parts = e.flatten_takes(&[voice])?;
        e.set_fade_curve(&parts[1..2], false, 42)?;
        Ok(parts)
    });
    let parts = parts.unwrap();
    assert_eq!(parts.len(), 3);
    assert!(same_or_refused(&mut rig, |r| r.join_regions(&parts[..2], None)));
}

/// The recording is stretched in one go across the new tempo, so a frame of the song is not
/// one of the file.
#[test]
fn a_join_keeps_half_of_a_recording_that_follows_a_new_tempo() {
    let mut rig = Rig::new("A");
    let (track, first) = sing(&mut rig, 3);
    let file = file_of(&rig, first);
    let pair = rig.edit(|e| {
        e.trim_right(&[(first, 2 * BAR)])?;
        e.set_follow_tempo(&[first], true)?;
        e.write_tempo(&[(BEAT, moss_project_model::Bpm::new(100.).unwrap(), None)])?;
        let right = e.split_clips(&[first], BAR)?[0];
        let whole = NewRecording {
            frames: 288_000,
            ..take(file)
        };
        let other = e.add_recording(track, whole, 2 * BAR, 2 * BAR, "Other")?;
        Ok([right, other])
    });
    let spans = rig.project().audio_spans(track);
    assert_eq!(spans.len(), 2);
    assert!(spans[0].flex.is_some());
    compare_join(&mut rig, &pair.unwrap());
}

/// Somebody stopped in the middle of the last pass, and an older take goes on there.
#[test]
fn a_join_keeps_the_seam_to_the_next_part_if_the_recording_ends_there() {
    let mut rig = Rig::new("A");
    let (track, first) = sing(&mut rig, 3);
    rig.edit(|e| e.trim_right(&[(first, BAR / 2)])).unwrap();
    let voice = folder(&mut rig, track, (BAR, 2 * BAR), &[240_000., 48_000.]);
    comp(
        &mut rig,
        voice,
        &[(0, BAR / 2, Some(0)), (BAR / 2, BAR, Some(1))],
    );
    let parts = rig.edit(|e| e.flatten_takes(&[voice])).unwrap();
    assert_eq!(parts.len(), 2);
    compare_join(&mut rig, &[first, parts[0]]);
}

/// Worked out in ticks again, the last frame of a file can end a hair before its region does.
#[test]
fn a_join_fits_its_region_at_any_tempo() {
    for (bpm, sixteenths) in [(85., 17), (90., 17), (124., 31), (170., 17)] {
        let mut rig = Rig::new("A");
        let (track, first) = sing(&mut rig, 2);
        let whole = NewRecording {
            frames: 192_000,
            ..take(file_of(&rig, first))
        };
        let end = sixteenths * BEAT / 4;
        let pair = rig.edit(|e| {
            e.delete_clips(&[first])?;
            e.set_bpm(moss_project_model::Bpm::new(bpm).unwrap())?;
            let a = e.add_recording(track, whole.clone(), 0, 0, "A")?;
            e.trim_right(&[(a, BEAT)])?;
            let b = e.add_recording(track, whole, BEAT, 0, "B")?;
            e.trim_right(&[(b, end)])?;
            e.set_fade_length(&[b], false, 50.)?;
            Ok([a, b])
        });
        compare_join(&mut rig, &pair.unwrap());
    }
}

/// Playback makes one sound of both halves, but nobody hears this fade in the regions, or a
/// curve without a length.
#[test]
fn a_fade_on_the_other_half_does_not_stop_a_join() {
    let mut rig = Rig::new("A");
    let (track, first) = sing(&mut rig, 3);
    let file = file_of(&rig, first);
    let pair = rig.edit(|e| {
        let half = e.split_clips(&[first], BAR)?[0];
        e.trim_right(&[(half, 2 * BAR)])?;
        let whole = NewRecording {
            frames: 288_000,
            ..take(file)
        };
        let other = e.add_recording(track, whole, 2 * BAR, 2 * BAR, "Other")?;
        Ok([half, other])
    });
    let before = bounce(&mut rig);
    let id = start_join(&mut rig, &pair.unwrap());
    for fades_in in [false, true] {
        rig.edit(|e| e.set_fade_curve(&[first], fades_in, 42))
            .unwrap();
    }
    rig.edit(|e| e.set_fade_length(&[first], true, 500.))
        .unwrap();
    finish_join(&mut rig, id).unwrap();
    let regions = 2 * 96_000..;
    let after = bounce(&mut rig);
    assert_every_sample(&before[regions.clone()], &after[regions]);
}

/// The recording follows the tempo, so another stretch of both halves is heard then.
#[test]
fn a_crossing_on_the_other_half_stops_a_join_of_a_stretched_one() {
    let mut rig = Rig::new("A");
    let (track, first) = sing(&mut rig, 8);
    let whole = NewRecording {
        frames: 8 * 96_000,
        ..take(file_of(&rig, first))
    };
    let regions = rig.edit(|e| {
        e.trim_left(&[(first, 3 * BAR)])?;
        e.trim_right(&[(first, 5 * BAR)])?;
        e.set_follow_tempo(&[first], true)?;
        let bpm = |bpm| moss_project_model::Bpm::new(bpm).unwrap();
        e.write_tempo(&[(BAR, bpm(90.), None), (3 * BAR + BEAT, bpm(100.), None)])?;
        let before = e.add_recording(track, whole.clone(), 2 * BAR, BAR, "Before")?;
        e.trim_right(&[(before, 3 * BAR)])?;
        let half = e.split_clips(&[first], 4 * BAR)?[0];
        let next = e.add_recording(track, whole, 5 * BAR, 5 * BAR, "Next")?;
        e.trim_right(&[(next, 6 * BAR)])?;
        Ok([before, half, next])
    });
    let [before, half, next] = regions.unwrap();
    assert_eq!(rig.project().audio_spans(track).len(), 3);
    let id = start_join(&mut rig, &[half, next]);
    rig.edit(|e| {
        e.set_fade_type(&[before], moss_project_model::FadeType::X)?;
        e.set_fade_length(&[before], false, 100.)
    })
    .unwrap();
    let done = finish_join(&mut rig, id);
    if done.is_ok() {
        let after = bounce(&mut rig);
        rig.undo(moss_project_model::UndoScope::Edits).unwrap();
        assert_every_sample(&bounce(&mut rig), &after);
    }
    let why = "The regions were not joined. The regions changed. Join them again.";
    assert_eq!(done.unwrap_err(), why);
}

/// Anna's Delay or Reverb holds the end of her region until a time behind it, and Ben has a file
/// of that because her plug-in comes after it.
#[test]
fn somebody_without_the_plug_in_hears_a_hold_end_where_its_curve_ends() {
    // One echo after a quarter of a second, and nothing else.
    let echo = [(0, 0.), (2, 250.), (3, 0.), (10, 0.), (11, 100.)];
    a_hold_ends_where_its_curve_ends(Effect::Delay, &echo, 22);
    // A Decay of one second, and nothing but the reverb.
    a_hold_ends_where_its_curve_ends(Effect::Reverb, &[(2, 1.), (10, 0.), (11, 100.)], 20);
}

fn a_hold_ends_where_its_curve_ends(effect: Effect, knobs: &[(u16, f64)], freeze: u16) {
    let mut anna = Rig::new("Anna");
    let (track, clip) = sing(&mut anna, 1);
    // Something else goes on, so that a bounce does not end with the region.
    let late = anna
        .edit(|e| {
            let late = e.add_track(TrackKind::Audio, "Late", None)?;
            e.copy_clips(&[to(clip, late, 6 * BAR)], false)?;
            Ok(late)
        })
        .unwrap();
    anna.edit(|e| e.set_volume(late, -60.)).unwrap();
    let slot = anna.insert_effect(track, effect, None).unwrap();
    let knobs = knobs.iter().map(|(id, value)| (*id, Some(*value)));
    anna.turn_knobs(slot, &knobs.collect::<Vec<_>>()).unwrap();
    let freeze = Automated::Knob(slot, freeze);
    let hold = |end| [(3 * BEAT - 1, 0.), (3 * BEAT, 1.), (end - 1, 1.), (end, 0.)];
    anna.edit(|e| e.add_points(freeze, &hold(2 * BAR))).unwrap();
    add_effect(&mut anna, track, self::effect(), 1);
    let mut ben = share(&mut anna);
    agree(&mut anna, &mut ben);
    for bars in [2, 4] {
        until([&mut anna, &mut ben], "both hear everything", |[a, b]| {
            have_the_same(a, b) && is_complete(a) && is_complete(b)
        });
        let (sound, other) = (bounce(&mut anna), bounce(&mut ben));
        // A print ends at -90 dB.
        let length = sound.len().min(other.len());
        let most = difference(&sound[..length], &other[..length]);
        assert!(
            most < 1e-4,
            "{effect:?}, {bars} bars: they differ by {most}"
        );
        let end = 4 * bars;
        let held = loudness(&sound, end - 1, end);
        assert!(held > 0.01, "{effect:?}: {held} at the end of {bars} bars");
        assert!(loudness(&sound, end + 3, end + 4) < 0.05 * held);
        if bars == 2 {
            let points = anna.project().points(freeze);
            let last: Vec<_> = points[2..].iter().map(|point| point.id).collect();
            anna.edit(|e| {
                e.delete_points(freeze, &last)?;
                e.add_points(freeze, &hold(4 * BAR)[2..])
            })
            .unwrap();
            agree(&mut anna, &mut ben);
        }
    }
}

#[test]
fn a_print_keeps_the_echo_that_a_late_hold_brings_back() {
    let mut rig = Rig::new("Anna");
    rig.edit(|e| e.set_bpm(moss_project_model::Bpm::new(60.).unwrap()))
        .unwrap();
    let (track, _) = sing(&mut rig, 1);
    let delay = rig.insert_effect(track, Effect::Delay, None).unwrap();
    let knobs = [
        (0, 1.),
        (1, 7.),
        (3, 0.),
        (6, 20.),
        (7, 20_000.),
        (10, 0.),
        (11, 100.),
    ];
    rig.turn_knobs(delay, &knobs.map(|(id, value)| (id, Some(value))))
        .unwrap();
    let end = rig.project().passages(track)[0].end;
    let (on, off) = (end + 3 * BEAT, end + 5 * BEAT);
    // After the short echo is over, a whole note can still reach the sound.
    let times = [(on - 1, 7. / 20.), (on, 19. / 20.)];
    let hold = [(on - 1, 0.), (on, 1.), (off - 1, 1.), (off, 0.)];
    rig.edit(|e| {
        e.add_points(Automated::Knob(delay, 1), &times)?;
        e.add_points(Automated::Knob(delay, 22), &hold)
    })
    .unwrap();
    add_effect(&mut rig, track, effect(), 1);
    rig.render_track(track).unwrap();
    let printed = |s: &Session| {
        let p = s.project();
        p.exact_print(&p.passages(track)[0], &p.segments(track)[0])
            .map(|print| print.file)
    };
    rig.until("the print is there", |s| printed(s).is_some());
    let file = printed(&rig).unwrap();
    let store = Store::open(rig.song().join("files")).unwrap();
    let path = store.path(&moss_media_files::Hash(file.0)).unwrap();
    let sound = read(&path);
    let echo = sound.get(11 * 48_000..).map_or(0., peak);
    assert!(echo > 0.01, "late echo peak: {echo}");
}
