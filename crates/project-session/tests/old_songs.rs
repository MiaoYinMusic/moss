//! Check songs from 0.2.3, and recordings and bounces that a crash has interrupted.

mod support;

use std::fs;
use std::time::Duration;

use moss_effects::Effect;
use moss_project_model::{
    Automated, Change, ChangeKind, ClipId, Clock, Editor, Loop, SlotId, TICKS_PER_WHOLE, TrackKind,
};
use moss_project_session::SlotStatus;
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
    let diary = folder.join("pad.notes");
    fs::write(
        &diary,
        "track = 11\nname = Pad\nfrom = 0\nstarts = 0\npass = 0\n\
         on = 0 0 60 95\noff = 0 960 60\nnow = 0 1920\non = 0 19",
    )
    .unwrap();
    rig.open();
    rig.tick();
    assert!(!complete.exists());
    assert!(rig.notices().concat().contains("Verse.wav"));
    assert!(folder.join("discarded/short.caf").exists());
    assert_eq!(rig.interrupted_recordings().len(), 1);
    rig.recover_recording(&diary).unwrap();
    rig.open();
    let clip = rig.project().clips().next().unwrap();
    let notes = rig.project().notes(clip.source);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].key, 60);
    assert!(rig.interrupted_recordings().is_empty());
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
    assert!(fs::read(&log).unwrap().starts_with(&old));
}
