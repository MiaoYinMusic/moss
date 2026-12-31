//! Check songs from 0.2.3 and 0.2.13, and recordings and bounces that a crash has interrupted.

mod support;

use std::fs;
use std::time::Duration;

use moss_effects::Effect;
use moss_project_model::{
    Automated, Bend, Change, ChangeKind, ClipId, Clock, Editor, FileHash, Loop, SlotId,
    TICKS_PER_WHOLE, TrackId, TrackKind, Zone,
};
use moss_project_session::{Session, SlotStatus};
use support::{Rig, peak};

fn old_loop() -> (Rig, ClipId, Change) {
    let rig = Rig::without_project("Anna");
    let mut e = Editor::with_session(rig.profile.me().clone(), 123, Clock::fixed(1234));
    let track = e.add_track(TrackKind::Instrument, "Piano", None).unwrap();
    let id = e.add_midi_clip(track, 0, TICKS_PER_WHOLE, "Verse").unwrap();
    // The Loop Region change from 0.2.3, session 123, object 3. Only field 43.
    let bytes = [
        1, 131, 128, 200, 38, 123, 0, 7, 0, 0, 0, 11, 76, 111, 111, 112, 32, 82, 101, 103, 105,
        111, 110, 0, 1, 123, 3, 43, 2, 10, 1, 0,
    ];
    let change = Change::from_bytes(&bytes).unwrap();
    assert_eq!(change.to_bytes(), bytes);
    e.receive([(1, change.clone())]).unwrap();
    e.add_midi_clip(track, 4 * TICKS_PER_WHOLE, TICKS_PER_WHOLE, "End")
        .unwrap();
    e.save_as(&rig.song()).unwrap();
    (rig, id, change)
}

#[test]
fn the_first_quiet_tick_fixes_an_old_loop_once_without_changing_its_passes() {
    let (mut rig, id, _) = old_loop();
    let log = rig.song().join("changes.log");
    let original = fs::read(&log).unwrap();
    rig.open();
    assert_eq!(fs::read(&log).unwrap(), original);
    assert_eq!(rig.project().keys().chosen_at(0), None);
    let clip = rig.project().clip(id).unwrap();
    assert_eq!(clip.looped, Loop::UntilNext);
    assert!(clip.is_open_ended);
    let passes = clip.passes().collect::<Vec<_>>();
    assert_eq!(passes.len(), 4);
    rig.tick();
    let clip = rig.project().clip(id).unwrap();
    assert!(!clip.is_open_ended);
    assert!(clip.passes().eq(passes));
    let saved = rig.editor().unsent().last().unwrap();
    assert_eq!(saved.kind, ChangeKind::Automatic);
    assert_eq!(saved.len(), 1);
    let after = fs::read(&log).unwrap();
    assert!(after.starts_with(&original) && after.len() > original.len());
    rig.open();
    rig.tick();
    assert_eq!(fs::read(&log).unwrap(), after);
}

#[test]
fn a_failed_loop_conversion_warns_once_before_any_notes_are_edited() {
    let (mut rig, id, mut change) = old_loop();
    rig.open();
    // The last legal timestamp forces the next write to fail.
    let mut stamp = change.id.to_bytes();
    stamp[..8].copy_from_slice(&(1_u64 << 62).to_be_bytes());
    change.id = moss_project_model::ChangeId::from_bytes(stamp);
    rig.edit(|e| e.receive([(2, change)])).unwrap();
    let before = rig.editor().unsent().count();
    rig.tick();
    // It says how far it has looked, but the second one has nothing to write.
    let log = rig.song().join("changes.log");
    let looked = fs::read(&log).unwrap();
    rig.tick();
    assert!(rig.project().clip(id).unwrap().is_open_ended);
    assert_eq!(rig.editor().unsent().count(), before);
    assert_eq!(fs::read(log).unwrap(), looked);
    let notices = rig.notices().join("\n");
    assert_eq!(notices.matches("MIDI loop").count(), 1, "{notices}");
    assert!(notices.contains("clock"));
}

#[test]
fn torn_reminders_and_recordings_do_not_hide_recoverable_music() {
    let mut rig = Rig::new("Anna");
    rig.close();
    let folder = rig.song().join("unfinished");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(".moss-1-0.bounce"), "MOSSBOU").unwrap();
    let complete = folder.join(".moss-1-1.bounce");
    fs::write(&complete, "MOSSBOUNCE1\nVerse.wav").unwrap();
    fs::write(folder.join("short.caf"), "caff").unwrap();
    fs::write(folder.join("invalid.caf"), [0_u8; 68]).unwrap();
    let header = "track = 11\nname = Pad\nfrom = 0\nstarts = 0\npass = 0\n";
    fs::write(folder.join("empty.notes"), header).unwrap();
    fs::write(folder.join("torn.notes"), "track = 11\nname = ").unwrap();
    let diary = folder.join("pad.notes");
    fs::write(
        &diary,
        format!("{header}on = 0 0 60 95\noff = 0 960 60\nnow = 0 1920\non = 0 19"),
    )
    .unwrap();
    rig.open();
    rig.tick();
    assert!(!complete.exists());
    let notices = rig.notices().concat();
    assert!(notices.contains("Verse.wav"));
    assert!(!notices.contains(UNREADABLE_RECORDINGS));
    for name in ["short.caf", "invalid.caf", "empty.notes", "torn.notes"] {
        assert!(!folder.join(name).exists());
        assert!(folder.join("discarded").join(name).exists());
    }
    assert_eq!(rig.interrupted_recordings().len(), 1);
    rig.recover_recording(&diary).unwrap();
    rig.open();
    let clip = rig.project().clips().next().unwrap();
    let notes = rig.project().notes(clip.source);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].key, 60);
    assert!(rig.interrupted_recordings().is_empty());
}

const UNREADABLE_RECORDINGS: &str = "Moss could not read all interrupted recordings";
const MIDI_TAKE: &str = "track = 11\nname = Pad\nfrom = 0\nstarts = 0\npass = 0\n\
                        on = 0 0 60 95\noff = 0 960 60\nnow = 0 1920\n";

#[test]
fn a_recording_that_cannot_be_read_now_stays_where_it_is() {
    let mut rig = Rig::new("Anna");
    rig.close();
    let folder = rig.song().join("unfinished");
    fs::create_dir_all(&folder).unwrap();
    let ready = folder.join("ready.notes");
    fs::write(&ready, MIDI_TAKE).unwrap();
    let unreadable = ["one.notes", "two.notes"];
    for name in unreadable {
        let path = folder.join(name);
        fs::write(&path, MIDI_TAKE).unwrap();
        // Moss refuses to read a project file that has another name on disk.
        fs::hard_link(path, rig.folder().join(name)).unwrap();
    }
    rig.open();
    for name in unreadable {
        assert!(
            folder.join(name).exists(),
            "the unreadable MIDI log was put away"
        );
        fs::remove_file(rig.folder().join(name)).unwrap();
    }
    let [found] = rig.interrupted_recordings() else {
        panic!("expected the readable recording");
    };
    assert_eq!(found.path, ready);
    rig.tick();
    assert_eq!(
        rig.notices()
            .iter()
            .filter(|it| it.starts_with(UNREADABLE_RECORDINGS))
            .count(),
        1
    );

    rig.open();
    rig.tick();
    let found = rig.interrupted_recordings();
    assert_eq!(found.len(), 3);
    for name in unreadable {
        let path = folder.join(name);
        assert!(found.iter().any(|it| it.path == path));
    }
    assert_eq!(
        rig.notices()
            .iter()
            .filter(|it| it.starts_with(UNREADABLE_RECORDINGS))
            .count(),
        1
    );
}

#[test]
fn an_unreadable_unfinished_folder_is_reported_and_checked_again() {
    let mut rig = Rig::new("Anna");
    let notices = rig.tick().notices;
    assert!(
        !notices
            .iter()
            .any(|it| it.text.starts_with(UNREADABLE_RECORDINGS))
    );
    rig.close();
    let folder = rig.song().join("unfinished");
    let held = rig.song().join("held");
    fs::create_dir(&held).unwrap();
    fs::write(held.join("pad.notes"), MIDI_TAKE).unwrap();
    fs::write(&folder, b"The project cannot read this as a folder.").unwrap();

    rig.open();
    assert!(rig.interrupted_recordings().is_empty());
    let notices = rig.tick().notices;
    assert!(
        notices
            .iter()
            .any(|it| it.text.starts_with(UNREADABLE_RECORDINGS))
    );
    rig.close();
    fs::remove_file(&folder).unwrap();
    fs::rename(held, &folder).unwrap();

    rig.open();
    let [found] = rig.interrupted_recordings() else {
        panic!("expected the recording in the restored folder");
    };
    assert_eq!(found.path, folder.join("pad.notes"));
    let notices = rig.tick().notices;
    assert!(
        !notices
            .iter()
            .any(|it| it.text.starts_with(UNREADABLE_RECORDINGS))
    );
}

#[test]
fn an_audio_recording_waits_until_its_audio_and_its_note_can_be_read() {
    let mut rig = Rig::new("Anna");
    let track = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    rig.close();
    let folder = rig.song().join("unfinished");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("voice.caf");
    let mut file = moss_media_files::Recorder::create(&path, 48_000.0, 1).unwrap();
    file.append(&[0.1; 4800]).unwrap();
    drop(file);
    rig.open();
    assert_eq!(rig.interrupted_recordings()[0].track, "Recovered");
    rig.close();

    let note = path.with_extension("txt");
    let bar = TICKS_PER_WHOLE;
    fs::write(
        &note,
        format!(
            "track = {:032x}\nfrom = {bar}\nbpm = 120\npass = 0\nrate = 48000\nname = Voice\n\
             segment = 0 {bar} 0.64 0\n",
            track.raw()
        ),
    )
    .unwrap();
    let other_name = rig.folder().join("held");
    for (refused, what) in [(&path, "audio"), (&note, "placement note")] {
        fs::hard_link(refused, &other_name).unwrap();
        rig.open();
        assert!(path.exists() && note.exists(), "the {what} was put away");
        fs::remove_file(&other_name).unwrap();
        assert!(
            rig.interrupted_recordings().is_empty(),
            "the recording was offered with unreadable {what}"
        );
        let notices = rig.tick().notices;
        assert!(
            notices
                .iter()
                .any(|it| it.text.starts_with(UNREADABLE_RECORDINGS))
        );
        rig.close();
    }

    rig.open();
    let [found] = rig.interrupted_recordings() else {
        panic!("expected the recording after both files became readable");
    };
    assert_eq!(found.path, path);
    assert_eq!(found.track, "Voice");
    fs::hard_link(&note, &other_name).unwrap();
    let recovery = rig.recover_recording(&path);
    fs::remove_file(other_name).unwrap();
    assert!(recovery.is_err());
    rig.recover_recording(&path).unwrap();
    rig.until("the recording is recovered", |s| !s.has_pending_recording());
    assert_eq!(rig.project().clips_on(track).next().unwrap().start, bar);
}

#[test]
fn undoing_a_move_from_0_2_3_reunites_the_section_and_its_chords() {
    use moss_project_model::{Chord, KeySignature, Person, PersonId, UndoScope};
    let mut rig = Rig::without_project("Anna");
    let anna = Person {
        id: PersonId::from_raw(7),
        name: "Anna".into(),
        colour: None,
    };
    let mut e = Editor::with_session(anna, 123, Clock::fixed(1234));
    let bar = TICKS_PER_WHOLE;
    e.add_song_section("Verse", bar).unwrap();
    let chorus = e.add_song_section("Chorus", bar).unwrap();
    let piano = e.add_track(TrackKind::Instrument, "Piano", None).unwrap();
    let clip = e.add_midi_clip(piano, bar, bar, "Piano").unwrap();
    let key = KeySignature::parse("D");
    e.set_key(bar, key, false).unwrap();
    e.add_chord(bar, Some(bar), Chord::parse("D").unwrap())
        .unwrap();
    // 0.2.3 opened this song and moved Chorus before Verse. It wrote only
    // the new order and the region placement. Both invisible fields stayed put.
    let bytes = [
        1, 128, 128, 152, 158, 231, 240, 159, 209, 1, 128, 237, 193, 193, 128, 217, 180, 170, 36,
        0, 7, 0, 0, 0, 12, 77, 111, 118, 101, 32, 83, 101, 99, 116, 105, 111, 110, 0, 2, 123, 2,
        20, 6, 2, 255, 255, 255, 255, 31, 0, 123, 5, 40, 8, 9, 123, 3, 123, 3, 0, 0, 0, 0,
    ];
    e.receive([(1, Change::from_bytes(&bytes).unwrap())])
        .unwrap();
    e.save_as(&rig.song()).unwrap();
    drop(e);
    rig.open();
    assert_eq!(rig.project().song_sections()[0].id, chorus);
    assert_eq!(rig.project().clip(clip).unwrap().start, 0);
    assert_eq!(rig.project().chords()[0].start, bar);
    assert_eq!(rig.project().keys().chosen_at(0), None);
    assert_eq!(rig.project().keys().chosen_at(bar), key);
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(rig.project().song_sections()[1].id, chorus);
    assert_eq!(rig.project().clip(clip).unwrap().start, bar);
    assert_eq!(rig.project().chords()[0].start, bar);
    assert_eq!(rig.project().keys().chosen_at(bar), key);
}

/// 0.2.13 has written this song, so do not make it again. Its bars have four quarters.
#[test]
fn a_delay_of_0_2_13_keeps_its_numbers() {
    let mut rig = Rig::without_project("Anna");
    let old = "../project-model/src/tests/fixtures/0.2.13/delay.log";
    fs::create_dir(rig.song()).unwrap();
    fs::copy(old, rig.song().join("changes.log")).unwrap();
    rig.open();
    let project = rig.project();
    let [turned, untouched] = ["Turned", "Untouched"].map(|name| {
        let mut buses = project.buses().into_iter();
        let bus = buses.find(|bus| bus.name == name).unwrap();
        project.slots(bus.id)[0].id
    });
    let knob = |slot, id, tick: Option<f64>| {
        let curve = project.curve(Automated::Knob(slot, id));
        let position = tick.and_then(|tick| Some(curve?.at(tick)));
        Session::knob_in(project, slot, id, position)
    };
    let all = |slot, tick| -> Vec<_> { (0..12).map(|id| knob(slot, id, tick).unwrap()).collect() };
    let values = [0., 13., 333., 62., 1., -20., 200., 5000., 25., 0., 0., 80.];
    assert_eq!(all(turned, None), values);
    let defaults = [1., 10., 250., 35., 0., 0., 80., 12000., 0., 1., 100., 25.];
    assert_eq!(all(untouched, None), defaults);
    // A curve holds places between 0 and 1. In the middle of its way, Time is in the middle of
    // its range, and Feedback goes from 55 to 110.
    let mut moved = all(turned, Some((2 * TICKS_PER_WHOLE) as f64));
    assert!((moved[2] - 250.).abs() < 1e-6 && (moved[3] - 110.).abs() < 1e-6);
    assert_eq!(moved[9], 1., "Crossfade");
    moved.splice(2..4, [333., 62.]);
    moved[9] = 0.;
    assert_eq!(moved, values);
    // What is new is off.
    let new = [
        (12, 0.),
        (13, 0.),
        (14, 0.37),
        (15, 0.),
        (16, 0.),
        (20, 100.),
        (21, 100.),
        (22, 0.),
        (23, 0.),
    ];
    for (id, value) in new {
        for slot in [turned, untouched] {
            assert_eq!(knob(slot, id, None), Some(value), "{id}");
        }
    }
}

/// The log was written with the libraries at v0.2.13: a Reverb as it comes on Plain, every knob
/// turned on Every Knob, another Type on Room, a curve through each knob on Curves, and one on a
/// bus that only gets sends.
#[test]
fn reverbs_of_0_2_13_keep_every_knob_and_curve() {
    let mut rig = Rig::without_project("Ben");
    let old = fs::read("tests/fixtures/0.2.13/reverb.log").unwrap();
    let log = rig.song().join("changes.log");
    fs::create_dir_all(rig.song()).unwrap();
    fs::write(&log, &old).unwrap();
    rig.open();
    rig.tick();
    assert!(rig.notices().is_empty(), "{:?}", rig.notices());
    let reverb = |rig: &Rig, name: &str| -> SlotId {
        let tracks = rig.project().strips_in_order();
        let track = tracks.iter().find(|t| t.name == name).unwrap().id;
        let mut slots = rig.project().slots(track).iter();
        let slot = slots.find(|slot| rig.effect(slot.id) == Some(Effect::Reverb));
        slot.unwrap().id
    };
    let turned = [
        2., 140., 5.5, 61., 72., 310., 6200., 55., 40., 130., 80., 45.,
    ];
    for (name, set) in [
        ("Plain", vec![]),
        ("Every Knob", (0..).zip(turned).collect()),
        ("Room", vec![(0, 0.)]),
        ("Curves", vec![]),
        ("Space", vec![(10, 0.), (11, 100.)]),
    ] {
        let slot = reverb(&rig, name);
        assert_eq!(rig.slot_state(slot).status, SlotStatus::Ready);
        let stored = &rig.project().slot(slot).unwrap().knobs;
        let stored: Vec<_> = stored.iter().map(|(id, value)| (*id, *value)).collect();
        assert_eq!(stored, set, "{name}");
        // What 0.2.13 does not know stands where it changes least.
        for knob in Effect::Reverb.parameters() {
            let value = set.iter().find(|(id, _)| *id == knob.id);
            let value = value.map_or(knob.default, |(_, value)| *value);
            if name != "Curves" {
                assert_eq!(rig.knob(slot, knob.id), Some(value), "{name} {}", knob.name);
            }
        }
    }
    let curves = reverb(&rig, "Curves");
    for id in 0..12 {
        let points = rig.project().points(Automated::Knob(curves, id));
        let points: Vec<_> = points.iter().map(|p| (p.tick, p.value)).collect();
        let first = i64::from(id) * 960;
        let bar = TICKS_PER_WHOLE;
        let wanted = [(first, 0.), (bar + first, 1.), (2 * bar + first, 0.5)];
        assert_eq!(points, wanted, "{id}");
    }
    // The ends and the middle of a curve mean the same spaces.
    let kind = Effect::Reverb.parameter(0).unwrap();
    let spaces = [0., 0.5, 1.].map(|at| kind.text(kind.from_unit(at)));
    assert_eq!(spaces, ["Room", "Hall", "Plate"]);

    rig.play_from(0);
    let heard = rig.play_for(Duration::from_secs(3));
    assert!(heard.iter().all(|x| x.is_finite()));
    // The notes have ended half a second before.
    let last = &heard[heard.len() * 5 / 6..];
    assert!(peak(last) > 1e-3, "no tail: {}", peak(last));
}

/// The numbers that dynamics.log has on its track Bass, for all four devices.
const TURNED: [(Effect, &[(u16, f64)]); 4] = [
    (
        Effect::Compressor,
        &[
            (0, -31.5),
            (1, 6.5),
            (2, 9.),
            (3, 2.5),
            (4, 80.),
            (5, 1.),
            (6, 4.5),
            (7, 1.),
            (8, 70.),
            (10, 1.),
            (11, 40.),
            (12, 90.),
            (20, 1.),
            (21, 1.),
            (22, 140.),
            (23, 1.),
        ],
    ),
    (Effect::Limiter, &[(0, 5.5), (1, -2.), (2, 45.), (3, 0.)]),
    (
        Effect::Gate,
        &[
            (0, -52.),
            (1, 5.),
            (2, 0.4),
            (3, 25.),
            (4, 210.),
            (5, 36.),
            (21, 2.),
            (22, 7000.),
            (23, 1.),
        ],
    ),
    (
        Effect::Gain,
        &[
            (0, -4.5),
            (1, -30.),
            (2, 140.),
            (3, 1.),
            (4, 1.),
            (5, 1.),
            (6, 1.),
        ],
    ),
];

/// The log was written with the libraries at v0.2.13: three tracks with a Synth. On Bass every
/// number is turned, on Keys a curve goes through each one, on Kick and the master they are as
/// they come.
#[test]
fn dynamics_of_0_2_13_keep_every_knob_and_curve() {
    let mut rig = Rig::without_project("Ben");
    let old = fs::read("tests/fixtures/0.2.13/dynamics.log").unwrap();
    let log = rig.song().join("changes.log");
    fs::create_dir_all(rig.song()).unwrap();
    fs::write(&log, &old).unwrap();
    rig.open();
    rig.tick();
    assert!(rig.notices().is_empty(), "{:?}", rig.notices());
    let project = rig.project();
    let track = |name: &str| {
        let tracks = project.tracks_in_order();
        tracks.iter().find(|t| t.name == name).unwrap().id
    };
    let devices = |track: TrackId| -> Vec<(SlotId, Effect)> {
        let slots = project.slots(track).iter();
        slots
            .filter_map(|slot| Some((slot.id, rig.effect(slot.id)?)))
            .collect()
    };
    let [kick, bass, keys] = ["Kick", "Bass", "Keys"].map(track);

    let turned = devices(bass);
    assert_eq!(turned.len(), 4);
    for ((slot, effect), (wanted, knobs)) in turned.into_iter().zip(TURNED) {
        assert_eq!(effect, wanted);
        let slot = project.slot(slot).unwrap();
        assert!(
            slot.knobs
                .iter()
                .map(|(id, v)| (*id, *v))
                .eq(knobs.iter().copied())
        );
        for (id, value) in knobs {
            assert_eq!(rig.knob(slot.id, *id), Some(*value), "{effect:?} {id}");
        }
        let is_keyed = matches!(effect, Effect::Compressor | Effect::Gate);
        assert_eq!(slot.side_chain, is_keyed.then_some(kick));
    }

    let moved = devices(keys);
    assert_eq!(moved.len(), 4);
    for ((slot, effect), (wanted, knobs)) in moved.into_iter().zip(TURNED) {
        assert_eq!(effect, wanted);
        for (i, (id, _)) in knobs.iter().enumerate() {
            let knob = effect.parameter(*id).unwrap();
            let points = project.points(Automated::Knob(slot, *id));
            let first = i as i64 * 960;
            let ticks = [0, TICKS_PER_WHOLE, 2 * TICKS_PER_WHOLE];
            let found: Vec<_> = points.iter().map(|p| (p.tick, p.value)).collect();
            assert_eq!(
                found,
                [
                    (first, 0.),
                    (ticks[1] + first, 1.),
                    (ticks[2], 1.),
                    (ticks[2] + 1, knob.to_unit(knob.default)),
                    (3 * TICKS_PER_WHOLE, 0.35)
                ],
                "{effect:?} {id}"
            );
            assert_eq!(points[0].bend == Bend::default(), i != 0);
        }
    }
    // What an end of the curve meant, also for a choice that has more items now.
    let character = Effect::Compressor.parameter(20).unwrap();
    assert_eq!(
        [0., 1.].map(|at| character.text(character.from_unit(at))),
        ["Digital", "Opto"]
    );

    let plain = [devices(kick), devices(TrackId::OUTPUT)].concat();
    let effects: Vec<_> = plain.iter().map(|(_, effect)| *effect).collect();
    assert_eq!(effects, [Effect::Compressor, Effect::Gate, Effect::Limiter]);
    for (slot, effect) in plain {
        assert!(project.slot(slot).unwrap().knobs.is_empty());
        for knob in effect.parameters() {
            assert_eq!(rig.knob(slot, knob.id), Some(knob.default));
        }
        assert_eq!(rig.slot_state(slot).status, SlotStatus::Ready);
    }
    assert!(fs::read(&log).unwrap().starts_with(&old));
}

/// Loops with and without a fade, a choke group, layers and slices.
fn sampler_zones() -> Vec<(&'static str, Zone)> {
    let zone = |n: u8, frames, keys, change: fn(&mut Zone)| {
        let mut zone = Zone::new(FileHash([n; 32]), frames);
        zone.keys = keys;
        zone.root = keys.0;
        change(&mut zone);
        zone
    };
    vec![
        (
            "Strings.wav",
            zone(1, 96000, (48, 59), |z| {
                z.sustain = Some((24000, 72000));
                z.crossfade = 9600;
                z.cents = 12.5;
            }),
        ),
        (
            "Strings.wav",
            zone(1, 96000, (60, 71), |z| {
                z.sustain = Some((24000, 72000));
                z.reverse = true;
                z.pan = -0.4;
            }),
        ),
        ("Closed Hat.wav", zone(2, 9600, (42, 42), |z| z.choke = 1)),
        (
            "Open Hat.wav",
            zone(3, 48000, (46, 46), |z| {
                z.choke = 1;
                z.gain_db = -4.5;
            }),
        ),
        (
            "Soft.wav",
            zone(4, 30000, (72, 72), |z| z.velocities = (1, 80)),
        ),
        (
            "Loud.wav",
            zone(5, 30000, (72, 72), |z| z.velocities = (81, 127)),
        ),
        ("Break.wav", zone(6, 24000, (36, 36), |_| {})),
        ("Break.wav", zone(6, 48000, (37, 37), |z| z.start = 24000)),
    ]
}

/// Opens a song that lies in the fixtures.
fn open_song(name: &str) -> (Rig, SlotId) {
    let mut rig = Rig::without_project("Anna");
    let log = rig.song().join("changes.log");
    fs::create_dir_all(rig.song()).unwrap();
    fs::copy(format!("tests/fixtures/0.2.13/{name}.log"), &log).unwrap();
    let original = fs::read(&log).unwrap();
    rig.open();
    rig.tick();
    // It has repaired nothing and only written who opens it here.
    let own = rig.editor().unsent();
    let repairs = own.filter(|it| it.kind == ChangeKind::Automatic && it.label != "Introduce");
    assert_eq!(repairs.count(), 0);
    assert!(fs::read(&log).unwrap().starts_with(&original));
    let track = rig.project().tracks_in_order()[0].id;
    let slot = rig.project().instrument(track).unwrap().id;
    (rig, slot)
}

/// The code of 0.2.13 has written this song: the zones above, the preset Slice with some knobs
/// that a hand has turned, a curve and four notes.
#[test]
fn an_old_sampler_song_opens_unchanged() {
    let (rig, slot) = open_song("sampler");
    let zones: Vec<_> = (rig.project().zones(slot))
        .map(|(id, zone)| (rig.editor().zone_name(id).unwrap(), *zone))
        .collect();
    assert_eq!(zones, sampler_zones());
    // They loop as they did there.
    let sounds: Vec<_> = rig.project().sounds(slot).collect();
    assert_eq!(sounds.len(), 8);
    for sound in sounds {
        assert!(sound.release.is_none() && !sound.bounce && sound.turn_of.is_none());
    }
    let device = rig.project().slot(slot).unwrap();
    for (id, value) in [
        (2000, 0.),
        (2001, 4200.),
        (2009, 650.),
        (2014, -3.),
        (2015, 12.),
        (2040, 2.),
    ] {
        assert_eq!(device.knobs[&id], value, "{id}");
    }
    assert_eq!(device.knobs.len(), 17);
    let curve = rig.project().points(Automated::Knob(slot, 2001));
    assert_eq!(curve.len(), 2);
    let clip = rig.project().clips().next().unwrap();
    assert_eq!(rig.project().notes(clip.source).len(), 4);
}

/// This Moss has written the song: a snare with three recordings that take turns, and a loop that
/// runs back and forth. Then the code of 0.2.13 has made the snare quieter and has duplicated the
/// track. It knows only the first recordings.
#[test]
fn what_0_2_13_does_not_know_is_there_after_it_has_changed_the_song() {
    let (rig, slot) = open_song("newer_sampler_edited");
    let project = rig.project();
    let facts = |slot| -> Vec<_> {
        let sounds = project.sounds(slot);
        sounds
            .map(|it| {
                (
                    it.zone.file.0[0],
                    it.turn_of.is_some(),
                    it.bounce,
                    it.release,
                )
            })
            .collect()
    };
    let mut before = facts(slot);
    before.sort_unstable();
    let on = Some(true);
    assert_eq!(
        before,
        [
            (1, false, false, on),
            (2, false, true, on),
            (3, true, false, on),
            (4, true, false, on)
        ]
    );
    let (_, snare) = project.zones(slot).next().unwrap();
    assert_eq!((snare.file.0[0], snare.gain_db), (1, -2.));
    assert_eq!(project.slot(slot).unwrap().knobs.len(), 79);
    // Its copy has what 0.2.13 has seen.
    let copy = project.tracks_in_order()[1].id;
    let copy = project.instrument(copy).unwrap().id;
    let mut copied = facts(copy);
    copied.sort_unstable();
    assert_eq!(copied, [(1, false, false, None), (2, false, false, None)]);
}
