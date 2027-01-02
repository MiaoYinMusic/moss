//! Two people with a computer each work on one project. The server runs inside the
//! session that shares, and everything goes over 127.0.0.1.

mod support;

#[path = "../../test-support/links.rs"]
mod links;
#[path = "../../test-support/timing.rs"]
mod timing;

use std::fs;
use std::net::TcpListener;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use moss_media_files::{Store, write_wav};
use moss_midi_input::Message;
use moss_project_model::demo::SplitMix64;
use moss_project_model::{
    Automated, Bpm, ChangeId, Choice, Chord, Clip, ClipId, Control, ControlKind, Device, FileHash,
    KeySignature, NewControl, NewNote, NewRecording, NewTake, NewTakes, PersonId, Section,
    SongSectionId, StackKind, Stroke, TICKS_PER_QUARTER, TrackId, TrackKind, UndoScope,
};
use moss_project_session::eq_bands::take_band;
use moss_project_session::{
    AutomationMode, Effect, EqBand, EqChannels, EqType, FactoryDevice, FileState, Format,
    Instrument, JobKind, MidiEffect, MidiEvent, Offer, PersonState, Preferences, RegionSound,
    Session, SharingStatus, SlotStatus, TrackSetup, TracksToAdd, built_in_parameters,
    midi_parameters,
};
use moss_sharing::Invite;
use moss_sharing::test_relay::{Held, Relay};
use support::{Rig, TICK, TempFolder, difference, instrument, peak, until};

const BAR: i64 = 4 * TICKS_PER_QUARTER;

// ---- helpers ------------------------------------------------------------------

/// Anna shares her project, and Ben has joined it.
fn together() -> (Rig, Rig) {
    let mut a = Rig::new("Anna");
    let mut b = Rig::without_project("Ben");
    a.share().unwrap();
    // The Share dialog only lets Anna copy the invitation once the server
    // has opened the project and received its initial changes.
    a.until("Anna can copy the invitation", |a| {
        is_connected(a) && a.sharing().unsent == 0
    });
    b.join(&invite(&a));
    agree(&mut a, &mut b);
    // Nobody knows the clock of the server better than its answers are fast, and on a busy
    // computer the first one can take 90 ms. The next ones put that right.
    until(
        [&mut a, &mut b],
        "both know the time of the server",
        |rigs| {
            rigs.iter_mut().all(|rig| {
                rig.tick();
                let error = moss_sharing::test_relay::clock_error();
                error.is_some_and(|it| it < Duration::from_millis(5))
            })
        },
    );
    (a, b)
}

fn invite(rig: &Rig) -> String {
    rig.sharing().invite.clone().expect("it is shared")
}

fn is_connected(session: &Session) -> bool {
    session.sharing().status == SharingStatus::Connected
}

fn is_offline(session: &Session) -> bool {
    matches!(session.sharing().status, SharingStatus::Offline(_))
}

/// Waits until both are connected, and have everything of each other.
fn agree(a: &mut Rig, b: &mut Rig) {
    support::GOES_ON.set(moss_sharing::test_relay::pass);
    until([a, b], "both have the same project", |rigs| {
        let [a, b] = rigs;
        let is_done = |rig: &Rig| is_connected(rig) && rig.sharing().unsent == 0;
        is_done(a) && is_done(b) && a.editor().document() == b.editor().document()
    });
    assert_eq!(a.project(), b.project());
}

fn add_track(rig: &mut Rig, name: &str) -> TrackId {
    rig.edit(|editor| editor.add_track(TrackKind::Audio, name, None))
        .unwrap()
}

/// Sorted, because two people can add tracks at the same place.
fn track_names(rig: &Rig) -> Vec<String> {
    let tracks = rig.project().tracks_in_order();
    let mut names: Vec<_> = tracks.iter().map(|track| track.name.clone()).collect();
    names.sort();
    names
}

/// Puts noise into the files of the project, as a recording or a render does.
fn add_file(rig: &mut Rig, seed: u64, frames: u64) -> FileHash {
    let mut random = SplitMix64(seed);
    let samples: Vec<f32> = (0..frames * 2)
        .map(|_| (random.next() >> 40) as f32 / (1 << 24) as f32 - 0.5)
        .collect();
    let path = rig.folder().join("take.wav");
    write_wav(&path, &samples, 48_000.0, 2, Format::Float32).unwrap();
    FileHash(store(rig).put_file(&path).unwrap().0)
}

/// A recording on a new track.
fn record(rig: &mut Rig, seed: u64, frames: u64) -> FileHash {
    let file = add_file(rig, seed, frames);
    add_region(rig, file, frames);
    file
}

fn recording(file: FileHash, frames: u64) -> NewRecording {
    NewRecording {
        file,
        frames,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    }
}

fn add_region(rig: &mut Rig, file: FileHash, frames: u64) {
    rig.edit(|editor| {
        editor.group("Record", |editor| {
            let track = editor.add_track(TrackKind::Audio, "Voice", None)?;
            editor.add_recording(track, recording(file, frames), 0, 0, "Take")
        })
    })
    .unwrap();
}

fn store(rig: &Rig) -> Store {
    Store::open(rig.song().join("files")).unwrap()
}

fn path_of(rig: &Rig, file: FileHash) -> Option<PathBuf> {
    store(rig).path(&moss_media_files::Hash(file.0))
}

/// What is in there, with the extension without which nobody can read it.
fn assert_same_file(a: &Rig, b: &Rig, file: FileHash) {
    let (a, b) = (path_of(a, file).unwrap(), path_of(b, file).unwrap());
    assert_eq!(a.extension(), b.extension());
    assert!(fs::read(a).unwrap() == fs::read(b).unwrap());
}

fn person(session: &Session, name: &str) -> PersonState {
    let people = session.people();
    let found = people.iter().find(|person| person.name == name);
    found
        .unwrap_or_else(|| panic!("no {name} in {people:?}"))
        .clone()
}

/// How far apart two positions are, in milliseconds. At the jump of the cycle, one
/// of them may still be in front of it.
fn distance(rigs: &[&mut Rig; 2]) -> f64 {
    let [a, b] = rigs;
    let mut ticks = (a.playhead() - b.playhead()).abs();
    if let Some((start, end)) = a.transport().active_cycle() {
        ticks = ticks.min(((end - start) as f64 - ticks).abs());
    }
    ticks / TICKS_PER_QUARTER as f64 * 60_000.0 / a.project().bpm().get()
}

/// Waits until both play at the same place, and checks that it stays so.
fn play_together(a: &mut Rig, b: &mut Rig, from: i64, to: i64) {
    // They play already while they wait at `from` for the moment to begin.
    let has_begun = |at: f64| at > from as f64 && at < to as f64;
    until([a, b], "both play", |rigs| {
        rigs.iter()
            .all(|rig| rig.transport().playing && has_begun(rig.playhead()))
            // After a new tempo they are apart until they begin in it together, the more the longer
            // it was on its way. The engines play blocks of 5.3 ms, so the same distance can be
            // 10.7 ms more in another moment.
            && distance(rigs) < 50.0 - 11.0
    });
    let start = Instant::now();
    until([a, b], "they play on", |rigs| {
        let apart = distance(rigs);
        assert!(apart < 50.0, "{apart} ms apart");
        start.elapsed() > Duration::from_millis(400)
    });
}

/// Goes on until `done`, and returns who has jumped meanwhile, from which beat to which one.
fn jumps_until(
    rigs: [&mut Rig; 2],
    what: &str,
    mut done: impl FnMut(&mut [&mut Rig; 2]) -> bool,
) -> Vec<(usize, f64, f64)> {
    let beat = |rig: &Rig| rig.playhead() / TICKS_PER_QUARTER as f64;
    let mut last = [beat(rigs[0]), beat(rigs[1])];
    // What a round has lost after the engines went on only sounds in the next one.
    let mut rounds = [Instant::now(); 2];
    let mut jumps = Vec::new();
    until(rigs, what, |rigs| {
        // Nothing here is faster than 200 BPM.
        let most = rounds[0].elapsed().as_secs_f64() * 200. / 60.;
        rounds = [rounds[1], Instant::now()];
        for (nth, rig) in rigs.iter().enumerate() {
            let now = beat(rig);
            // Less than that can be the time in which a start is a little late.
            if now < last[nth] - 0.25 || now > last[nth] + most + 0.25 {
                jumps.push((nth, last[nth], now));
            }
            last[nth] = now;
        }
        done(rigs)
    });
    jumps
}

/// Enough for whatever is on its way to arrive.
fn pass_time<const N: usize>(rigs: [&mut Rig; N]) {
    let start = Instant::now();
    until(rigs, "some time passes", |_| {
        start.elapsed() > Duration::from_millis(400)
    });
}

/// Whose press on Play Together has brought this person in, each time the window was told.
fn callers(rig: &Rig) -> Vec<PersonId> {
    let changes = rig.changes.iter();
    changes.filter_map(|changed| changed.brought_in).collect()
}

fn is_in(rig: &Rig) -> bool {
    rig.follow_state().is_following
}

// ---- one project ----------------------------------------------------------------

#[test]
fn a_project_is_the_same_for_those_who_join() {
    let mut a = Rig::new("Anna");
    let track = add_track(&mut a, "Chords");
    a.share().unwrap();
    assert!(a.sharing().is_host);
    assert!(invite(&a).starts_with("moss://127.0.0.1:"));

    let mut b = Rig::without_project("Ben");
    b.join(&invite(&a));
    agree(&mut a, &mut b);
    assert!(!b.sharing().is_host);
    assert_eq!(b.project().name(), "Song");
    assert_eq!(track_names(&b), ["Chords"]);
    assert_ne!(a.editor().me(), b.editor().me());

    // From now on, every edit is seen by the other one.
    b.edit(|editor| editor.rename_track(track, "Piano"))
        .unwrap();
    add_track(&mut b, "Voice");
    agree(&mut a, &mut b);
    assert_eq!(track_names(&a), ["Piano", "Voice"]);
    b.undo(UndoScope::Edits).unwrap();
    agree(&mut a, &mut b);
    assert_eq!(track_names(&a), ["Piano"]);
}

#[test]
fn linked_faders_keep_their_last_levels_when_the_lead_is_deleted() {
    let (mut a, mut b) = together();
    let [lead, room, overhead] = ["Snare", "Room", "Overhead"].map(|name| add_track(&mut a, name));
    let keys = a
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    a.edit(|e| {
        e.set_volume(room, -4.)?;
        e.add_group("Band", 1, &[lead, room, overhead, keys])
    })
    .unwrap();
    agree(&mut a, &mut b);

    let lead_fader = Automated::Volume(lead);
    let room_fader = Automated::Volume(room);
    let keys_fader = Automated::Volume(keys);
    a.hold(lead_fader, -6.);
    assert_eq!(a.value_of(room_fader), Some(-10.));
    b.edit(|e| e.delete_tracks(&[overhead])).unwrap();
    agree(&mut a, &mut b);
    assert!(a.is_held(lead_fader));
    assert_eq!(a.value_of(Automated::Volume(overhead)), None);
    a.hold(lead_fader, -12.);
    assert_eq!(a.value_of(room_fader), Some(-16.));
    assert_eq!(a.value_of(keys_fader), Some(-12.));
    assert_eq!(b.value_of(room_fader), Some(-4.));

    let before = a.history().len();
    b.edit(|e| e.delete_tracks(&[lead])).unwrap();
    agree(&mut a, &mut b);
    for rig in [&a, &b] {
        assert_eq!(rig.value_of(lead_fader), None);
        assert_eq!(rig.value_of(room_fader), Some(-16.));
        assert_eq!(rig.value_of(keys_fader), Some(-12.));
        assert!(!rig.is_held(room_fader) && !rig.is_held(keys_fader));
    }
    assert_eq!(a.history().len(), before + 2);
    a.release(lead_fader).unwrap();
    assert_eq!(a.history().len(), before + 2);

    b.undo(UndoScope::Edits).unwrap();
    agree(&mut a, &mut b);
    assert_eq!(a.value_of(lead_fader), Some(0.));
    assert_eq!(a.value_of(room_fader), Some(-16.));
    b.redo(UndoScope::Edits).unwrap();
    agree(&mut a, &mut b);
    assert_eq!(a.value_of(lead_fader), None);
    assert_eq!(a.value_of(room_fader), Some(-16.));
}

#[test]
fn a_removed_lead_is_reported_when_a_linked_fader_returns_to_its_curve() {
    let (mut a, mut b) = together();
    let lead = add_track(&mut a, "Snare");
    let room = add_track(&mut a, "Room");
    let room_fader = Automated::Volume(room);
    a.edit(|e| e.add_points(room_fader, &[(0, -4.), (BAR, -4.)]))
        .unwrap();
    agree(&mut a, &mut b);
    let points = a.project().points(room_fader).to_vec();
    a.select_strips(&[lead, room]);
    a.hold(Automated::Volume(lead), -12.);
    assert_eq!(a.value_of(room_fader), Some(-16.));

    b.edit(|e| e.delete_tracks(&[lead])).unwrap();
    agree(&mut a, &mut b);
    assert_eq!(a.value_of(room_fader), Some(-4.));
    assert_eq!(&*a.project().points(room_fader), points.as_slice());
    let notice = "The dragged control was removed, so some linked controls returned to automation.";
    assert_eq!(
        a.notices()
            .iter()
            .filter(|text| text.as_str() == notice)
            .count(),
        1
    );
    assert!(!b.notices().iter().any(|text| text.as_str() == notice));
}

#[test]
fn linked_faders_follow_their_modes_when_the_lead_is_deleted() {
    let (mut a, mut b) = together();
    let [lead, touch, latch] = ["Snare", "Room", "Overhead"].map(|name| add_track(&mut a, name));
    agree(&mut a, &mut b);
    a.set_automation_mode(&[touch], AutomationMode::Touch);
    a.set_automation_mode(&[latch], AutomationMode::Latch);
    a.select_strips(&[lead, touch, latch]);
    let [lead_fader, touch_fader, latch_fader] = [lead, touch, latch].map(Automated::Volume);
    a.play_from(0);
    a.until("Anna is playing", |a| a.playhead() > 0.);
    a.hold(lead_fader, -12.);
    assert!(a.is_writing(touch_fader) && a.is_writing(latch_fader));

    b.edit(|e| e.delete_tracks(&[lead])).unwrap();
    agree(&mut a, &mut b);
    assert!(!a.is_held(touch_fader) && !a.is_held(latch_fader));
    assert!(!a.is_writing(touch_fader));
    assert!(a.is_writing(latch_fader));
    assert_eq!(a.value_of(latch_fader), Some(-12.));
    a.cancel_hold(lead_fader);
    assert!(a.is_writing(latch_fader));
    a.stop();
    agree(&mut a, &mut b);
    for of in [touch_fader, latch_fader] {
        assert!(b.project().points(of).iter().any(|p| p.value == -12.));
    }
}

#[test]
fn a_touch_ends_before_a_seek_when_its_lead_is_deleted() {
    let mut a = Rig::new("Anna");
    let [lead, room] = ["Snare", "Room"].map(|name| add_track(&mut a, name));
    let room_fader = Automated::Volume(room);
    a.set_automation_mode(&[room], AutomationMode::Touch);
    a.select_strips(&[lead, room]);
    a.play_from(0);
    a.advance(TICK);
    a.tick();
    let start = a.playhead().trunc();
    a.hold(Automated::Volume(lead), -12.);
    assert!(a.is_writing(room_fader));

    a.edit(|e| e.delete_tracks(&[lead])).unwrap();
    a.seek(BAR);
    assert_eq!(a.playhead(), BAR as f64);
    a.tick();
    let curve = a.project().curve(room_fader).unwrap();
    assert!((curve.at(start) + 12.).abs() < 1e-6);
    assert_eq!(curve.at(BAR as f64), 0.);
}

#[test]
fn a_deleted_lead_does_not_write_a_point_at_the_new_playhead() {
    let mut a = Rig::new("Anna");
    let [lead, room] = ["Snare", "Room"].map(|name| add_track(&mut a, name));
    let [lead_fader, room_fader] = [lead, room].map(Automated::Volume);
    a.edit(|e| e.add_points(room_fader, &[(0, -4.), (BAR, -4.)]))
        .unwrap();
    a.set_automation_mode(&[room], AutomationMode::Touch);
    a.select_strips(&[lead, room]);
    let points = a.project().points(room_fader);
    a.hold(lead_fader, -12.);
    assert_eq!(a.value_of(room_fader), Some(-16.));
    assert!(!a.is_writing(room_fader));

    a.seek(BAR);
    assert_eq!(a.playhead(), BAR as f64);
    a.edit(|e| e.delete_tracks(&[lead])).unwrap();
    a.tick();
    assert_eq!(a.project().points(room_fader), points);
    assert_eq!(a.value_of(room_fader), Some(-4.));
    assert!(!a.is_held(room_fader));
    assert!(
        a.notices()
            .iter()
            .any(|text| text.contains("linked controls returned to automation"))
    );
}

#[test]
fn cancelling_before_a_tick_keeps_the_linked_fader_when_undo_removes_the_lead() {
    let mut a = Rig::new("Anna");
    let [room, lead] = ["Room", "Snare"].map(|name| add_track(&mut a, name));
    let [room_fader, lead_fader] = [room, lead].map(Automated::Volume);
    a.select_strips(&[lead, room]);
    a.hold(lead_fader, -12.);
    assert_eq!(a.value_of(room_fader), Some(-12.));

    a.undo(UndoScope::Edits).unwrap();
    a.cancel_hold(lead_fader);
    assert_eq!(a.value_of(lead_fader), None);
    assert_eq!(a.value_of(room_fader), Some(-12.));
    assert!(!a.is_held(room_fader));

    a.redo(UndoScope::Edits).unwrap();
    a.tick();
    assert_eq!(a.value_of(lead_fader), Some(0.));
    assert_eq!(a.value_of(room_fader), Some(-12.));
}

#[test]
fn a_final_move_on_a_deleted_lead_keeps_the_last_held_level() {
    let mut a = Rig::new("Anna");
    let [lead, room] = ["Snare", "Room"].map(|name| add_track(&mut a, name));
    let [lead_fader, room_fader] = [lead, room].map(Automated::Volume);
    a.select_strips(&[lead, room]);
    a.move_faders(lead_fader, -12., true, false).unwrap();
    assert_eq!(a.value_of(room_fader), Some(-12.));

    a.edit(|e| e.delete_tracks(&[lead])).unwrap();
    let result = a.move_faders(lead_fader, -20., true, true);
    assert_eq!(a.value_of(room_fader), Some(-12.));
    assert!(!a.is_held(room_fader));
    assert!(result.is_err());
}

#[test]
fn two_people_shape_one_controller_at_the_same_time() {
    const BEAT: i64 = TICKS_PER_QUARTER;
    let bend = ControlKind::PitchBend;
    let (mut a, mut b) = together();
    let source = a
        .edit(|editor| {
            let track = editor.add_track(TrackKind::Instrument, "Keys", None)?;
            let clip = editor.add_midi_clip(track, 0, 2 * BAR, "")?;
            let source = editor.project().clip(clip).unwrap().source;
            let events = [(0, 0.5), (BEAT, -0.5), (2 * BEAT, 0.25), (BAR, 0.0)];
            let events = events.map(|(tick, amount)| NewControl::new(tick, bend, amount));
            editor.add_controls(source, &events)?;
            Ok(source)
        })
        .unwrap();
    agree(&mut a, &mut b);
    let lane = |rig: &Rig| -> Vec<(i64, f32)> {
        let controls = rig.project().controls(source);
        controls.iter().map(|c| (c.tick, c.amount)).collect()
    };
    let before = lane(&a);
    // Neither has heard of the other one yet. Anna drags the second event, and Ben
    // draws behind it and moves the last one.
    let list = a.project().controls(source);
    let dragged = Control {
        tick: BEAT + 100,
        amount: -1.0,
        ..list[1]
    };
    a.edit(|editor| editor.place_controls(source, &[dragged], "Change Pitch Bend"))
        .unwrap();
    let last = Control {
        tick: BAR + BEAT,
        ..list[3]
    };
    b.edit(|editor| {
        editor.group("Draw Pitch Bend", |editor| {
            let steps = [
                (3 * BEAT, 0.75, Default::default()),
                (3 * BEAT + 50, 1.0, Default::default()),
            ];
            editor.draw_controls(source, bend, 3 * BEAT..BAR, &steps)?;
            editor.place_controls(source, &[last], "Move Pitch Bend")
        })
    })
    .unwrap();
    agree(&mut a, &mut b);
    let both = [
        (0, 0.5),
        (BEAT + 100, -1.0),
        (2 * BEAT, 0.25),
        (3 * BEAT, 0.75),
        (3 * BEAT + 50, 1.0),
        (BAR + BEAT, 0.0),
    ];
    assert_eq!(lane(&a), both);
    // Each takes back only what is one's own.
    a.undo(UndoScope::Edits).unwrap();
    agree(&mut a, &mut b);
    let mut bens = both;
    bens[1] = before[1];
    assert_eq!(lane(&b), bens);
    b.undo(UndoScope::Edits).unwrap();
    agree(&mut a, &mut b);
    assert_eq!(lane(&a), before);
    // Both take hold of one event. Nobody can win everywhere, but they agree.
    let list = a.project().controls(source);
    for (rig, amount) in [(&mut a, 0.1), (&mut b, 0.2)] {
        let mine = Control { amount, ..list[2] };
        rig.edit(|editor| editor.place_controls(source, &[mine], "Change Pitch Bend"))
            .unwrap();
    }
    agree(&mut a, &mut b);
    assert!([0.1, 0.2].contains(&lane(&a)[2].1));
    assert_eq!(lane(&a).len(), 4);
}

#[test]
fn chords_and_keys_follow_the_song_across_two_sessions() {
    let (mut a, mut b) = together();
    let (verse, chorus) = a
        .edit(|e| {
            let verse = e.add_song_section("Verse", BAR)?;
            let chorus = e.add_song_section("Chorus", BAR)?;
            e.colour_song_sections(&[chorus], Some(0x5288d8))?;
            Ok((verse, chorus))
        })
        .unwrap();
    agree(&mut a, &mut b);

    // Neither session ticks until both have written to the same places.
    let chord = |text| Chord::parse(text).unwrap();
    let key = |text| KeySignature::parse(text).unwrap();
    for (rig, symbol, tonic) in [(&mut a, "Am", "G"), (&mut b, "Dm", "F")] {
        rig.edit(|e| {
            e.add_chord(BAR, None, chord(symbol))?;
            e.set_key(BAR, Some(key(tonic)), false)
        })
        .unwrap();
    }
    agree(&mut a, &mut b);
    let [first] = a.project().chords() else {
        panic!("expected one chord")
    };
    let id = first.id;
    assert!([chord("Am"), chord("Dm")].contains(&first.chord));
    let tonic = a.project().keys().at(BAR);
    assert!([key("G"), key("F")].contains(&tonic));

    b.edit(|e| e.move_song_sections(&[chorus], Some(verse)))
        .unwrap();
    a.edit(|e| e.set_chord(id, chord("D7/F#"))).unwrap();
    agree(&mut a, &mut b);
    assert_eq!(a.project().song_sections()[0].id, chorus);
    assert_eq!(a.project().keys().at(0), tonic);
    let moved = a.project().chord_at(0).unwrap();
    assert_eq!((moved.id, moved.chord), (id, chord("D7/F#")));

    b.undo(UndoScope::Edits).unwrap();
    agree(&mut a, &mut b);
    assert_eq!(b.project().song_sections()[1].id, chorus);
    assert_eq!(b.project().keys().at(BAR), tonic);
    assert_eq!(b.project().chord_at(BAR).unwrap().chord, chord("D7/F#"));

    a.close();
    b.until("Ben notices", is_offline);
    b.edit(|e| {
        e.add_chord(0, None, chord("Bbmaj7"))?;
        e.set_key(0, Some(key("Bb")), false)
    })
    .unwrap();
    b.tick();
    assert!(b.sharing().unsent > 0);
    a.open();
    a.edit(|e| e.rename_song_section(verse, "Intro")).unwrap();
    agree(&mut a, &mut b);
    let song = a.project();
    assert_eq!(song.keys().at(0), key("Bb"));
    assert_eq!(song.chords()[0].chord, chord("Bbmaj7"));
    assert_eq!(song.chords()[1].chord, chord("D7/F#"));
    assert_eq!(song.song_sections()[0].name, "Intro");
    assert_eq!(song.song_sections()[1].colour, Some(0x5288d8));
    b.open();
    // Check the disk copy before a tick can bring in any missing edits.
    assert_eq!(b.project().keys(), song.keys());
    assert_eq!(b.project().chords(), song.chords());
    assert_eq!(b.project().song_sections(), song.song_sections());
    agree(&mut a, &mut b);
}

/// Two presets at the same moment, for every device that has some. A mixture of both is a sound
/// that nobody has chosen, so each writes also the numbers that it leaves at their default or
/// finds as it wants them.
#[test]
fn two_people_who_load_a_preset_hear_one_of_the_two() {
    let (mut a, mut b) = together();
    let mut slots = a.every_device();
    let device = |rig: &Rig, slot| rig.project().slot(slot).unwrap().device.clone();
    let presets = |device: &Device| FactoryDevice::of(device).unwrap().presets();
    slots.retain(|slot| presets(&device(&a, *slot)).len() > 1);
    let numbers = |rig: &Rig, slot| {
        let knobs = built_in_parameters(&device(rig, slot)).unwrap().iter();
        let numbers = knobs.map(|knob| (knob.id, rig.knob(slot, knob.id).unwrap()));
        numbers.collect::<Vec<_>>()
    };
    // One of the two has only usual numbers, where a device has such a preset.
    let plain = |rig: &Rig, slot| {
        let device = device(rig, slot);
        let usual = built_in_parameters(&device).unwrap().iter();
        let usual: Vec<_> = usual.map(|knob| (knob.id, knob.default)).collect();
        let is_plain = |index: &usize| {
            let knobs = presets(&device)[*index].knobs();
            knobs.iter().all(|knob| usual.contains(knob))
        };
        (0..presets(&device).len()).find(is_plain).unwrap_or(0)
    };
    for ben_has_it_plain in [true, false] {
        for &slot in &slots {
            let last = presets(&device(&a, slot)).len() - 1;
            a.load_preset(slot, last).unwrap();
        }
        agree(&mut a, &mut b);
        a.close();
        b.until("Ben notices", is_offline);
        let mut both = Vec::new();
        let mut load = |rig: &mut Rig, has_it_plain: bool| {
            for &slot in &slots {
                let plain = plain(rig, slot);
                let other = usize::from(plain == 0);
                let index = if has_it_plain { plain } else { other };
                rig.load_preset(slot, index).unwrap();
                both.push((slot, numbers(rig, slot)));
            }
            rig.tick();
        };
        load(&mut b, ben_has_it_plain);
        a.open();
        load(&mut a, !ben_has_it_plain);
        agree(&mut a, &mut b);
        for &slot in &slots {
            let name = device(&a, slot).name().to_owned();
            let now = numbers(&a, slot);
            assert_eq!(now, numbers(&b, slot), "{name}");
            assert!(both.contains(&(slot, now)), "{name}: a mixture");
        }
    }
}

/// Each takes a band while they do not hear of each other. A mixture of two filters is a sound
/// that nobody wanted, such as a cut with the Q of a narrow bell.
#[test]
fn two_people_who_take_a_band_hear_one_of_the_two() {
    let (mut a, mut b) = together();
    let track = add_track(&mut a, "Voice");
    let eq = a.insert_effect(track, Effect::Eq, None).unwrap();
    agree(&mut a, &mut b);

    a.close();
    b.until("Ben notices", is_offline);
    // The first free bell is number 3 for both.
    let left = |rig: &mut Rig| {
        rig.edit(|e| {
            take_band(e, eq, EqType::Notch, EqChannels::Left, |band| {
                vec![(band.frequency, 50.), (band.q, 30.)]
            })
        })
    };
    let stereo = |rig: &mut Rig| {
        rig.edit(|e| {
            take_band(e, eq, EqType::Bell, EqChannels::Stereo, |band| {
                vec![(band.frequency, 3000.), (band.gain, 6.), (band.range, -4.)]
            })
        })
    };
    let numbers = |rig: &Rig| {
        let band = EqBand::of(3);
        band.ids().map(|id| rig.knob(eq, id).unwrap())
    };
    assert_eq!(left(&mut b).unwrap(), 3);
    b.tick();
    a.open();
    assert_eq!(stereo(&mut a).unwrap(), 3);
    let both = [numbers(&a), numbers(&b)];
    agree(&mut a, &mut b);
    assert_eq!(numbers(&a), numbers(&b));
    assert!(both.contains(&numbers(&a)), "{:?} of {both:?}", numbers(&a));
    // The next one is another band.
    assert_eq!(left(&mut a).unwrap(), 4);
}

/// The same with two types of a band that is there. One of them with the Q of the other could be
/// a cut with a peak of 20 dB.
#[test]
fn two_people_who_choose_a_type_hear_one_of_the_two() {
    for by_hand in [false, true] {
        for [of_a, of_b] in [
            [EqType::HighCut, EqType::Notch],
            [EqType::Notch, EqType::HighCut],
        ] {
            let (mut a, mut b) = together();
            let track = add_track(&mut a, "Voice");
            let eq = a.insert_effect(track, Effect::Eq, None).unwrap();
            agree(&mut a, &mut b);

            a.close();
            b.until("Ben notices", is_offline);
            // This shelf already has the Q of a cut.
            let band = EqBand::of(7);
            let choose = |rig: &mut Rig, kind: EqType| {
                let value = f64::from(kind as u8);
                if by_hand {
                    rig.turn_by_hand(eq, &[(band.kind, value)], true).unwrap();
                } else {
                    rig.turn_knobs(eq, &[(band.kind, Some(value))]).unwrap();
                }
            };
            choose(&mut b, of_b);
            b.tick();
            a.open();
            choose(&mut a, of_a);
            let numbers = |rig: &Rig| [band.kind, band.q].map(|id| rig.knob(eq, id).unwrap());
            let both = [numbers(&a), numbers(&b)];
            agree(&mut a, &mut b);
            assert_eq!(numbers(&a), numbers(&b));
            let now = numbers(&a);
            assert!(
                both.contains(&now),
                "by hand {by_hand}: {now:?} of {both:?}"
            );
        }
    }
}

#[test]
fn both_work_on_without_a_connection() {
    let (mut a, mut b) = together();
    let track = add_track(&mut a, "Drums");
    agree(&mut a, &mut b);

    a.close();
    b.until("Ben notices", is_offline);
    b.edit(|editor| editor.rename_track(track, "Beat")).unwrap();
    add_track(&mut b, "Bass");
    b.tick();
    assert!(b.sharing().unsent > 0);

    // Ben closes it, too, and Anna is the first who comes back.
    b.close();
    a.open();
    add_track(&mut a, "Strings");
    a.edit(|editor| editor.set_volume(track, -6.0)).unwrap();
    a.until("the server is there", is_connected);
    a.close();

    b.open();
    add_track(&mut b, "Flute");
    a.open();
    agree(&mut a, &mut b);
    assert_eq!(track_names(&a), ["Bass", "Beat", "Flute", "Strings"]);
    assert_eq!(a.project().track(track).unwrap().volume_db, -6.0);
}

/// The server got Anna's first. Ben's computer takes his back, once, and tells him or
/// his agent.
#[test]
fn of_two_arrangements_at_the_same_moment_one_is_taken_back() {
    let (mut a, mut b) = together();
    let sections: Vec<_> = (a.edit(|editor| {
        let track = editor.add_track(TrackKind::Instrument, "Keys", None)?;
        ["Intro", "Verse", "Chorus"]
            .iter()
            .enumerate()
            .map(|(i, name)| {
                editor.add_midi_clip(track, i as i64 * 4 * BAR, 4 * BAR, name)?;
                editor.add_song_section(name, 4 * BAR)
            })
            .collect()
    }))
    .unwrap();
    agree(&mut a, &mut b);
    let taken_back = |rig: &Rig| {
        let history = rig.history();
        let is_it = |label: &&str| label.starts_with("Take Back");
        history
            .iter()
            .map(|entry| entry.label.as_str())
            .filter(is_it)
            .count()
    };

    let song = [None, Some(sections[0])].map(|before| {
        a.edit(|editor| editor.move_song_sections(&[sections[2]], before))
            .unwrap();
        a.until("the server has Anna's", |a| a.sharing().unsent == 0);
        a.project().clone()
    });
    agree(&mut a, &mut b);

    // Ben does not know yet that the chorus is the last again.
    a.edit(|editor| editor.move_song_sections(&[sections[2]], None))
        .unwrap();
    a.until("the server has Anna's", |a| a.sharing().unsent == 0);
    let by = b.agent_edit("Codex", "Cut the verse");
    b.edit(|editor| {
        editor.set_agent(Some(by.agent.clone()));
        let done = editor.remove_song_sections(&[sections[1]]);
        editor.set_agent(None);
        done
    })
    .unwrap();
    agree(&mut a, &mut b);
    let clips = |project: &moss_project_model::Project| -> Vec<_> {
        project.clips().map(|clip| (clip.id, clip.start)).collect()
    };
    assert_eq!(clips(a.project()), clips(&song[0]));
    assert_eq!((taken_back(&a), taken_back(&b)), (1, 1));
    let is_told = |text: &String| text.contains("Anna did “Move Section” at the same moment");
    assert!(
        b.notices()
            .iter()
            .any(|n| is_told(n) && n.starts_with("For Codex: "))
    );
    assert!(!a.notices().iter().any(is_told));
    assert!(
        b.take_crossings(9, |agent| agent.name == "Other")
            .0
            .is_empty()
    );
    let (told, left) = b.take_crossings(9, |agent| agent.name == "Codex");
    assert_eq!((told.len(), left), (1, 0));
    assert_eq!(told[0].author.agent, Some(by.agent));
    assert_eq!(told[0].outcome, moss_project_model::Outcome::TakenBack);
    assert!(b.take_crossings(9, |_| true).0.is_empty());

    // Also if Ben was offline, and Moss was closed before the server had his.
    a.close();
    b.until("Ben notices", is_offline);
    b.edit(|editor| editor.remove_song_sections(&[sections[0]]))
        .unwrap();
    b.close();
    a.open();
    a.edit(|editor| editor.move_song_sections(&[sections[1]], Some(sections[0])))
        .unwrap();
    a.until("the server has Anna's", |a| {
        is_connected(a) && a.sharing().unsent == 0
    });
    let arranged = clips(a.project());
    b.open();
    agree(&mut a, &mut b);
    assert_eq!(clips(a.project()), arranged);
    assert_eq!(b.notices().iter().filter(|n| is_told(n)).count(), 2);
    for _ in 0..2 {
        assert_eq!((taken_back(&a), taken_back(&b)), (2, 2));
        b.open();
        agree(&mut a, &mut b);
    }
}

#[test]
fn several_new_tracks_are_one_step_for_both() {
    let (mut a, mut b) = together();
    let band = a
        .edit(|e| {
            e.group("Before", |e| {
                e.add_track(TrackKind::Audio, "Vocal 2", None)?;
                e.add_track(TrackKind::Bus, "Band", None)
            })
        })
        .unwrap();
    agree(&mut a, &mut b);
    let steps = [&a, &b].map(|rig| rig.history().len());

    let new = TracksToAdd {
        setup: TrackSetup::Instrument(Some(Device::Plugin(instrument()))),
        name: "Vocal".into(),
        count: 3,
        colour: Some(0xf0_80_a0),
        output: Some(band),
        after: None,
    };
    let added = a.add_tracks(&new).unwrap();
    assert_eq!(added.len(), 3);
    agree(&mut a, &mut b);
    assert_eq!(
        [&a, &b].map(|rig| rig.history().len()),
        steps.map(|n| n + 1)
    );
    let check = |rig: &Rig| {
        for (&id, name) in added.iter().zip(["Vocal 1", "Vocal 3", "Vocal 4"]) {
            let track = rig.project().track(id).unwrap();
            assert_eq!((track.name.as_str(), track.colour), (name, new.colour));
            assert_eq!(track.output, Some(band));
            assert_eq!(
                rig.project().instrument(id).unwrap().device,
                Device::Plugin(instrument())
            );
        }
        let rows = rig.project().tracks_in_order();
        let ids: Vec<_> = rows.iter().map(|track| track.id).collect();
        assert!(ids.ends_with(&added), "{ids:?}");
    };
    check(&a);
    check(&b);

    // Unlike a plug-in that is added to a track, these go with one Cmd-Z.
    a.undo(UndoScope::Edits).unwrap();
    agree(&mut a, &mut b);
    assert_eq!(track_names(&b), ["Vocal 2"]);
    a.redo(UndoScope::Edits).unwrap();
    agree(&mut a, &mut b);
    check(&a);
    check(&b);

    // All or nothing, if the bus is gone meanwhile.
    b.edit(|e| e.delete_tracks(&[band])).unwrap();
    agree(&mut a, &mut b);
    let before = (a.project().clone(), a.history().len());
    a.add_tracks(&new).unwrap_err();
    assert_eq!((a.project(), a.history().len()), (&before.0, before.1));
}

#[test]
fn new_tracks_go_where_the_chosen_track_is() {
    let mut rig = Rig::new("Anna");
    let kick = add_track(&mut rig, "Kick");
    let last = add_track(&mut rig, "Last");
    let drums = rig
        .create_track_stack(&[kick], StackKind::Summing, "Drums", None)
        .unwrap();
    let mut new = TracksToAdd {
        setup: TrackSetup::Audio,
        name: String::new(),
        count: 2,
        colour: None,
        output: None,
        after: Some(kick),
    };
    let inside = rig.add_tracks(&new).unwrap();
    assert_eq!(rig.project().subtracks(drums), [&[kick], &*inside].concat());
    for &id in &inside {
        assert_eq!(rig.project().track(id).unwrap().output, Some(drums));
    }

    // A bus of its own would be hidden, and the empty song would stay empty.
    new.setup = TrackSetup::Bus;
    new.after = Some(last);
    let buses = rig.add_tracks(&new).unwrap();
    new.after = Some(kick);
    let subgroup = rig.add_tracks(&new).unwrap();
    let rows = rig.project().tracks_in_order();
    let shown: Vec<_> = rows.iter().map(|track| track.id).collect();
    assert!(shown.ends_with(&[&[last], &*buses].concat()), "{shown:?}");
    assert!(subgroup.iter().all(|id| shown.contains(id)));
    let names = buses.iter().map(|&id| rig.project().track(id).unwrap());
    assert!(names.map(|t| t.name.as_str()).eq(["Bus 1", "Bus 2"]));
}

/// Both have worked for a long time without a connection. The changes come in many parts.
#[test]
fn long_work_without_a_connection_comes_together() {
    let (mut a, mut b) = together();
    let (sections, clips) = arranged(&mut a);
    let tracks = [add_track(&mut a, "Drums"), add_track(&mut a, "Bass")];
    agree(&mut a, &mut b);
    a.close();
    b.until("Ben notices", is_offline);
    let turn = |rig: &mut Rig, track| {
        for i in 1..=200 {
            rig.edit(|editor| editor.set_volume(track, -f64::from(i) / 10.0))
                .unwrap();
        }
    };
    b.edit(|editor| editor.remove_song_sections(&[sections[1]]))
        .unwrap();
    turn(&mut b, tracks[1]);
    a.open();
    a.edit(|editor| editor.move_song_sections(&[sections[3]], Some(sections[0])))
        .unwrap();
    turn(&mut a, tracks[0]);
    a.until("the server has Anna's", |a| {
        is_connected(a) && a.sharing().unsent == 0
    });

    until([&mut a, &mut b], "Ben is told", |[_, b]| {
        !crossed(b).is_empty()
    });
    agree(&mut a, &mut b);
    assert_eq!((crossed(&a).len(), crossed(&b).len()), (0, 1));
    assert_eq!(a.project().song_sections().len(), 4);
    assert!(a.project().clip(clips[1]).is_some());
    for track in tracks {
        assert_eq!(a.project().track(track).unwrap().volume_db, -20.0);
    }
}

/// A song of four sections with a region in each.
fn arranged(rig: &mut Rig) -> (Vec<SongSectionId>, Vec<ClipId>) {
    rig.edit(|editor| {
        let track = editor.add_track(TrackKind::Instrument, "Keys", None)?;
        let parts = ["Intro", "Verse", "Chorus", "Outro"].iter().enumerate();
        let parts = parts.map(|(i, name)| {
            let clip = editor.add_midi_clip(track, i as i64 * 4 * BAR, 4 * BAR, name)?;
            Ok((editor.add_song_section(name, 4 * BAR)?, clip))
        });
        parts.collect()
    })
    .unwrap()
}

/// The one who was offline can be the one who loses the value or the one who replaces it. The
/// server gets Anna's first both times.
#[test]
fn whoever_loses_a_volume_while_offline_is_told_and_the_other_one_is_not() {
    let (mut a, mut b) = together();
    let track = add_track(&mut a, "Bass");
    agree(&mut a, &mut b);
    let volume = |rig: &mut Rig, db: f64| rig.edit(|e| e.set_volume(track, db)).unwrap();
    let there = |rig: &Rig| rig.project().track(track).unwrap().volume_db;

    // Ben is offline, and Anna's is the later one.
    a.close();
    b.until("Ben notices", is_offline);
    volume(&mut b, -9.0);
    b.close();
    a.open();
    volume(&mut a, -3.0);
    b.open();
    agree(&mut a, &mut b);
    assert_eq!((there(&a), there(&b)), (-3.0, -3.0));
    assert_eq!(crossed(&a), [""; 0]);
    let told = crossed(&b);
    assert_eq!(told.len(), 1, "{told:?}");
    let text = "is at −3.0 dB now, and yours was −9.0 dB.";
    assert!(told[0].contains(text), "{told:?}");
    let [Offer::UseMine(lost)] = &b.offers()[..] else {
        panic!("{:?}", b.offers());
    };
    b.edit(|editor| editor.use_mine(lost)).unwrap();
    agree(&mut a, &mut b);
    assert_eq!((there(&a), there(&b)), (-9.0, -9.0));
    assert_eq!(crossed(&a), [""; 0], "Ben had seen hers");

    // Now Anna's agent is first, and Ben changes it later without knowing that.
    b.close();
    let by = a.agent_edit("Codex", "Quieter bass");
    a.edit(|editor| {
        editor.set_agent(Some(by.agent.clone()));
        let done = editor.set_volume(track, -12.0);
        editor.set_agent(None);
        done
    })
    .unwrap();
    a.close();
    b.open();
    b.until("Ben notices", is_offline);
    volume(&mut b, 2.0);
    a.open();
    agree(&mut a, &mut b);
    assert_eq!((there(&a), there(&b)), (2.0, 2.0));
    assert_eq!(crossed(&b).len(), 1, "only the one from before");
    let told = crossed(&a);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].starts_with("For Codex: "), "{told:?}");
    assert_eq!(a.offers(), [], "nobody has asked Anna for this value");
    let (told, _) = a.take_crossings(9, |agent| agent.name == "Codex");
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].outcome, moss_project_model::Outcome::Overwritten);
}

/// What somebody is told about edits of the others at the same moment.
fn crossed(rig: &Rig) -> Vec<String> {
    let notices = rig.notices().into_iter();
    notices
        .filter(|text| text.contains("at the same moment as your"))
        .collect()
}

/// Anna's server goes away before anybody hears that Ben's edit was taken back, and Ben
/// quits before it comes back.
#[test]
fn a_take_back_that_nobody_has_got_is_sent_after_quitting() {
    let (mut a, mut b) = together();
    let (sections, _) = arranged(&mut a);
    agree(&mut a, &mut b);
    a.close();
    b.until("Ben notices", is_offline);
    b.edit(|editor| editor.remove_song_sections(&[sections[1]]))
        .unwrap();
    b.close();
    a.open();
    a.edit(|editor| editor.move_song_sections(&[sections[3]], Some(sections[0])))
        .unwrap();
    a.until("the server has Anna's", |a| {
        is_connected(a) && a.sharing().unsent == 0
    });
    b.open();
    b.until("his is taken back", |b| {
        b.history().iter().any(|entry| entry.is_take_back())
    });
    let count = |rig: &Rig| {
        let history = rig.history();
        let take_backs = history.iter().filter(|entry| entry.is_take_back());
        (take_backs.count(), crossed(rig).len())
    };
    assert_eq!((count(&a), count(&b)), ((0, 0), (1, 1)));
    a.close();
    b.open();
    for _ in 0..20 {
        b.tick();
    }
    assert_eq!(count(&b), (1, 1));
    a.open();
    agree(&mut a, &mut b);
    assert_eq!((count(&a), count(&b)), ((1, 0), (1, 1)));
    assert_eq!(a.project().song_sections().len(), 4);
    b.open();
    agree(&mut a, &mut b);
    assert_eq!((count(&a), count(&b)), ((1, 0), (1, 1)));
}

/// Ben sings from bar 9, or plays on a track of his own, or into the region that is
/// there. Anna moves that part of the song to the front meanwhile, and deletes a region in
/// which he has just written. He hears of it when he has stopped, or after quitting.
#[test]
fn what_others_do_during_a_recording_is_told_after_it() {
    for (what, quits) in [
        ("the region “Voice", false),
        ("the region “Voice", true),
        ("the region “Drums”", false),
        ("the region “Drums”", true),
        ("what was played into the region “Verse”", false),
        ("what was played into the region “Verse”", true),
    ] {
        let (mut a, mut b) = together();
        let (sections, clips) = arranged(&mut a);
        agree(&mut a, &mut b);
        let Clip { track, source, .. } = *b.project().clip(clips[0]).unwrap();
        let mut microphone = None;
        if what.contains("Voice") {
            let track = add_track(&mut b, "Voice");
            b.set_software_monitoring(false);
            microphone = Some(b.use_offline_input(1));
            b.arm_track(track, true);
        } else if what.contains("Drums") {
            let (track, _) = b.add_instrument("Drums");
            b.select_track(Some(track));
        } else {
            b.insert_plugin(track, instrument(), None).unwrap();
            b.select_track(Some(track));
        }
        let note = NewNote {
            hold: Default::default(),
            start: 0,
            length: 480,
            key: 60,
            velocity: 90,
        };
        b.edit(|editor| editor.add_notes(source, &[note])).unwrap();
        let preferences = Preferences {
            count_in_bars: 0,
            ..Preferences::default()
        };
        b.set_preferences(preferences).unwrap();
        b.seek(8 * BAR);
        b.record().unwrap();
        a.edit(|editor| {
            editor.delete_clips(&clips[..1])?;
            editor.move_song_sections(&[sections[2]], Some(sections[0]))
        })
        .unwrap();
        until([&mut b, &mut a], "Ben has it", |[b, _]| {
            b.project().song_sections()[0].id == sections[2]
        });
        for i in 0..160 {
            let (key, velocity) = (72, 100);
            let message = match i {
                40 => Some(Message::NoteOn { key, velocity }),
                120 => Some(Message::NoteOff { key, velocity }),
                _ => None,
            };
            let host_time = b.host_time();
            if let (Some(message), None) = (message, &microphone) {
                b.keyboards.inject(MidiEvent {
                    source: 1,
                    host_time,
                    channel: 0,
                    message,
                });
            }
            b.tick();
            let heard = b.let_pass(TICK);
            if let Some(microphone) = &mut microphone {
                microphone.feed(&vec![0.25; heard.len() / 2], host_time);
            }
        }
        assert!(b.transport().recording);
        assert_eq!(crossed(&b), [""; 0]);
        if quits {
            b.open();
        } else {
            b.stop();
            let start = Instant::now();
            while b.has_pending_recording() {
                assert!(start.elapsed() < support::LIMIT, "it is written");
                let host_time = b.host_time();
                let heard = b.let_pass(TICK);
                if let Some(microphone) = &mut microphone {
                    microphone.feed(&vec![0.25; heard.len() / 2], host_time);
                }
                b.tick();
            }
        }
        agree(&mut a, &mut b);
        for _ in 0..2 {
            let told = crossed(&b);
            assert_eq!(told.len(), 2, "{what} {quits} {told:?}");
            let (moved, lost) = match told[0].contains("was deleted") {
                true => (&told[1], &told[0]),
                false => (&told[0], &told[1]),
            };
            assert!(lost.contains("the region “Intro” was deleted"), "{lost}");
            assert!(moved.contains(what), "{moved}");
            let place = "is at bar 9, which was in “Chorus” and is in “Verse” now";
            assert!(moved.contains(place), "{moved}");
            assert_eq!(crossed(&a), [""; 0]);
            b.open();
            agree(&mut a, &mut b);
        }
    }
}

/// Edits, and opening and closing in any order, with fixed seeds.
#[test]
fn any_order_ends_with_the_same_project() {
    std::thread::scope(|scope| {
        for seed in 1..=6 {
            scope.spawn(move || random_session(seed));
        }
    });
}

fn random_session(seed: u64) {
    let mut random = SplitMix64(seed);
    let (mut a, mut b) = together();
    let mut is_open = [true, true];
    for step in 0..25 {
        let who = random.below(2) as usize;
        let rig = [&mut a, &mut b].into_iter().nth(who).unwrap();
        match (random.below(10), is_open[who]) {
            (0, true) => {
                rig.close();
                is_open[who] = false;
            }
            (_, false) => {
                rig.open();
                is_open[who] = true;
            }
            (_, true) => random_edit(rig, &mut random, step),
        }
        for _ in 0..random.below(20) {
            for (rig, is_open) in [&mut a, &mut b].into_iter().zip(is_open) {
                if is_open {
                    rig.tick();
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    for (rig, is_open) in [&mut a, &mut b].into_iter().zip(is_open) {
        if !is_open {
            rig.open();
        }
    }
    agree(&mut a, &mut b);
    // What is on disk is the same as well.
    a.open();
    b.open();
    agree(&mut a, &mut b);
}

fn random_edit(rig: &mut Rig, random: &mut SplitMix64, step: usize) {
    let tracks: Vec<_> = (rig.project().tracks_in_order().iter())
        .map(|track| track.id)
        .collect();
    let number = random.next();
    let track = tracks.get(number as usize % tracks.len().max(1)).copied();
    let name = format!("{} {step}", rig.profile.me().name);
    // Some cannot be done, such as an undo that the other one is in the way of.
    let _ = match (random.below(6), track) {
        (0, Some(track)) => rig.edit(|editor| editor.rename_track(track, &name)),
        (1, Some(track)) => rig.edit(|editor| editor.set_volume(track, -(step as f64))),
        (2, Some(track)) => rig.edit(|editor| editor.delete_tracks(&[track])),
        (3, _) => {
            let bpm = Bpm::new(60.0 + (number % 100) as f64).unwrap();
            rig.edit(|editor| editor.set_bpm(bpm))
        }
        (4, _) => rig.undo(UndoScope::Everything).map(drop),
        _ => rig
            .edit(|editor| editor.add_track(TrackKind::Audio, &name, None))
            .map(drop),
    };
}

#[test]
fn a_joined_project_is_opened_again_and_connects_by_itself() {
    let (mut a, mut b) = together();
    b.close();
    add_track(&mut a, "Later");
    b.open();
    assert_eq!(invite(&b), invite(&a));
    agree(&mut a, &mut b);
    assert_eq!(track_names(&b), ["Later"]);
    let changes = b.history().len();
    b.open();
    agree(&mut a, &mut b);
    assert_eq!(b.history().len(), changes, "nothing is written twice");
}

#[test]
fn the_server_comes_back_on_the_same_port() {
    let (mut a, mut b) = together();
    let invite = invite(&a);
    for name in ["One", "Two"] {
        a.close();
        b.until("Ben notices", is_offline);
        let SharingStatus::Offline(why) = &b.sharing().status else {
            unreachable!()
        };
        assert!(why.contains("go on working"), "{why}");
        add_track(&mut b, name);
        // At once, as when somebody quits Moss and starts it again.
        a.open();
        assert_eq!(a.sharing().invite.as_ref(), Some(&invite));
        assert!(a.sharing().is_host);
        agree(&mut a, &mut b);
    }
    assert_eq!(track_names(&a), ["One", "Two"]);
    assert_eq!(a.notices(), [""; 0]);
}

/// The server of a closed song stops on a thread of its own. Until then one can still join.
fn take_port(invitation: &str) -> TcpListener {
    let moss_sharing::Address::Local(port) = invitation.parse::<Invite>().unwrap().address else {
        panic!("expected local")
    };
    // Longer, and it would not find a server that goes on.
    let soon = Instant::now() + Duration::from_secs(5);
    loop {
        match TcpListener::bind(port) {
            Ok(listener) => return listener,
            Err(error) => assert!(Instant::now() < soon, "{error}"),
        }
        thread::sleep(Duration::from_millis(2));
    }
}

/// A program that is just being started has a copy of the port of the closed song, until it runs.
#[test]
fn an_invitation_stays_while_a_program_starts() {
    let (mut a, mut b) = together();
    let old = invite(&a);
    a.close();
    let copy = take_port(&old);
    let program = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        drop(copy);
    });
    a.open();
    assert_eq!(invite(&a), old);
    agree(&mut a, &mut b);
    program.join().unwrap();
}

#[test]
fn a_port_that_is_taken_gives_a_new_invitation() {
    let (mut a, mut b) = together();
    let old = invite(&a);
    a.close();
    let other_program = take_port(&old);
    a.open();
    a.until("the server is there", is_connected);
    let new = invite(&a);
    assert_ne!(new, old);
    let notices = a.notices().concat();
    assert!(notices.contains("new invitation"), "{notices}");
    drop(other_program);

    // It is remembered.
    a.open();
    assert_eq!(invite(&a), new);

    // Ben goes on with his copy, and what he has done meanwhile is not lost.
    add_track(&mut b, "Meanwhile");
    b.close();
    b.join(&new);
    agree(&mut a, &mut b);
    assert_eq!(track_names(&a), ["Meanwhile"]);
}

#[test]
fn two_shared_projects_use_the_same_server() {
    let mut a = Rig::new("Anna");
    a.share().unwrap();
    // The window opens the next project before it closes the one that is open.
    let folder = TempFolder::new("second");
    let path = folder.path().join("Second.moss");
    let mut second = Session::create(&path, a.setup()).unwrap();
    second.share().unwrap();
    let address = |invite: &Option<String>| {
        let invite: Invite = invite.as_ref().unwrap().parse().unwrap();
        invite.address
    };
    assert_eq!(
        address(&second.sharing().invite),
        address(&a.sharing().invite)
    );
    a.close();

    let mut b = Rig::without_project("Ben");
    b.join(second.sharing().invite.as_ref().unwrap());
    b.until("Ben has the second project", |b| {
        second.tick();
        b.project().name() == "Second"
    });
}

#[test]
fn sharing_ends_and_begins_again() {
    let (mut a, mut b) = together();
    let invite = invite(&a);
    a.stop_sharing().unwrap();
    assert_eq!(a.sharing(), &Default::default());
    assert!(a.people().iter().all(|person| !person.is_online));
    b.until("Ben notices", is_offline);
    add_track(&mut a, "Alone");
    add_track(&mut b, "Alone, too");
    a.open();
    a.tick();
    assert_eq!(a.sharing().status, SharingStatus::NotShared);

    a.share().unwrap();
    assert_eq!(a.sharing().invite.as_ref(), Some(&invite));
    agree(&mut a, &mut b);
    assert_eq!(track_names(&a), ["Alone", "Alone, too"]);
}

/// Somebody who has never seen the song comes with an invitation that was copied before. It holds
/// a key, so nothing here may print it.
fn come(name: &str, old: &str) -> Result<Rig, String> {
    let mut rig = Rig::without_project(name);
    come_with(&mut rig, old).map(|()| rig)
}

fn come_with(rig: &mut Rig, old: &str) -> Result<(), String> {
    let joined = Session::join(old, &rig.song(), rig.setup()).map(drop);
    joined.map_err(|error| error.to_string())?;
    rig.open();
    Ok(())
}

/// Anna shares a song with one track. Returns its invitation.
fn share_a_lead(a: &mut Rig) -> String {
    add_track(a, "Lead");
    a.begin_share().unwrap();
    a.until("everything is on the server", |a| {
        is_connected(a) && a.sharing().unsent == 0
    });
    invite(a)
}

/// She stops, or closes the song and moves it to the Trash, which moves its folder.
fn stop_or_trash(a: &mut Rig, is_trashed: bool) {
    if is_trashed {
        a.close();
        fs::rename(a.song(), a.folder().join("In the Trash.moss")).unwrap();
    } else {
        a.stop_sharing().unwrap();
    }
}

#[test]
fn an_old_invitation_opens_nothing_when_nothing_is_shared_any_more() {
    for is_trashed in [false, true] {
        let mut a = Rig::new("Anna");
        let old = share_a_lead(&mut a);
        stop_or_trash(&mut a, is_trashed);
        drop(take_port(&old));
        // Not with which words: a server of another test can have the port now.
        assert!(come("Ben", &old).is_err(), "in the Trash: {is_trashed}");
    }
}

/// The server inside Moss goes on for the other song, and knows this one, too. Only programs on the
/// same computer reach it.
#[test]
fn an_old_invitation_still_opens_a_stopped_song_while_another_is_shared() {
    for is_trashed in [false, true] {
        let mut a = Rig::new("Anna");
        let old = share_a_lead(&mut a);
        let mut other = Session::create(&a.folder().join("Other.moss"), a.setup()).unwrap();
        other.share().unwrap();
        stop_or_trash(&mut a, is_trashed);
        let mut c = come("Cleo", &old).unwrap();
        c.until("she sees the song", |c| {
            is_connected(c) && c.project().tracks_in_order().len() == 1
        });
        assert_eq!(track_names(&c), ["Lead"]);
        if !is_trashed {
            add_track(&mut c, "Hers");
            c.until("the server has it", |c| c.sharing().unsent == 0);
            assert_eq!(track_names(&a), ["Lead"], "Anna is not connected");
            a.share().unwrap();
            assert!(invite(&a) == old, "another invitation");
            agree(&mut a, &mut c);
            assert_eq!(track_names(&a), ["Hers", "Lead"]);
        }
    }
}

/// The others go on there without her.
#[test]
fn a_server_lets_in_an_old_invitation_after_the_owner_has_left() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    for (is_trashed, is_listed) in [(false, false), (false, true), (true, false), (true, true)] {
        let folder = TempFolder::new("relay");
        let server = moss_sharing::Server::start_with_key(folder.path(), 0, Some([0x12; 32]));
        let server = server.unwrap();
        let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
        let link = moss_sharing::ServerLink {
            address: relay.address().to_string().parse().unwrap(),
            key: [0x12; 32],
        };
        let listed = || moss_sharing::list_sessions(&link, &relay.options()).unwrap();
        let mut a = Rig::new("Anna");
        a.profile.set_tls_options(relay.options());
        choose(&a, &relay);
        a.tick();
        a.set_listed(is_listed).unwrap();
        let old = share_a_lead(&mut a);
        a.until("it is listed as she wants", |a| {
            a.sharing().listed == Some(is_listed) && listed().len() == usize::from(is_listed)
        });
        stop_or_trash(&mut a, is_trashed);
        let mut c = Rig::without_project("Cleo");
        c.profile.set_tls_options(relay.options());
        come_with(&mut c, &old).unwrap();
        c.until("she sees the song", |c| {
            is_connected(c) && c.project().tracks_in_order().len() == 1
        });
        assert_eq!(track_names(&c), ["Lead"]);
        assert_eq!(listed().len(), usize::from(is_listed));
    }
}

#[test]
fn a_copy_is_not_shared() {
    let (mut a, mut b) = together();
    add_track(&mut b, "Voice");
    agree(&mut a, &mut b);
    let folder = TempFolder::new("copy");
    b.save_as(&folder.path().join("Copy.moss")).unwrap();
    assert!(b.tick().sharing);
    assert_eq!(b.sharing(), &Default::default());
    add_track(&mut b, "Mine");
    b.tick();
    a.play_for(Duration::from_millis(50));
    assert_eq!(track_names(&a), ["Voice"]);

    // But it can be, with an invitation of its own.
    b.share().unwrap();
    assert_ne!(invite(&b), invite(&a));
    let mut c = Rig::without_project("Cleo");
    c.join(&invite(&b));
    agree(&mut b, &mut c);
    assert_eq!(track_names(&c), ["Mine", "Voice"]);
}

#[test]
fn a_change_that_is_too_large_is_told() {
    let (mut a, mut b) = together();
    let notes: Vec<_> = (0..200_000)
        .map(|i| NewNote {
            hold: Default::default(),
            start: i * 960,
            length: 900,
            key: (i % 128) as u8,
            velocity: 100,
        })
        .collect();
    a.edit(|editor| {
        let track = editor.add_track(TrackKind::Instrument, "Huge", None)?;
        let clip = editor.add_midi_clip(track, 0, 200_000 * 960, "")?;
        let source = editor.project().clip(clip).unwrap().source;
        editor.add_notes(source, &notes)
    })
    .unwrap();
    a.tick();
    let notices = a.notices().concat();
    assert!(notices.contains("too large"), "{notices}");
    // Everything else goes on.
    add_track(&mut a, "Small");
    until([&mut a, &mut b], "the next change arrives", |[_, b]| {
        track_names(b).contains(&"Small".into())
    });
}

// ---- invitations ------------------------------------------------------------------

#[test]
fn a_wrong_invitation_says_what_is_wrong() {
    let mut a = Rig::new("Anna");
    a.share().unwrap();
    let good = invite(&a);
    let b = Rig::without_project("Ben");
    let refusal = |invite: &str| {
        let Err(error) = Session::join(invite, &b.song(), b.setup()) else {
            panic!("joined with {invite}");
        };
        assert!(!b.song().exists(), "it has left a folder");
        error.to_string()
    };
    for incomplete in ["", "hello", "moss://", &good[..good.len() - 1]] {
        let why = refusal(incomplete);
        assert!(why.contains("not complete"), "{why}");
    }
    // Any digit of the secret and of the project.
    let flip = |place: usize| {
        let digit = if &good[place..=place] == "0" {
            "1"
        } else {
            "0"
        };
        format!("{}{digit}{}", &good[..place], &good[place + 1..])
    };
    for wrong in [flip(good.len() - 1), flip(good.len() - 70)] {
        let why = refusal(&wrong);
        assert!(why.contains("Ask for a new one"), "{why}");
    }
    let far = good.replace("127.0.0.1", "192.168.1.5");
    let why = refusal(&far);
    assert_eq!(why, moss_sharing::UNENCRYPTED);

    a.close();
    drop(take_port(&good));
    let why = refusal(&good);
    assert!(why.contains("Open the project there"), "{why}");

    // With spaces around it, as it comes from a message.
    a.open();
    let mut b = b;
    b.join(&format!("  {good}\n"));
    agree(&mut a, &mut b);
}

/// Only Anna can write this knob. Ben would wait in vain until it works.
#[test]
fn a_ride_that_belongs_to_somebody_else_does_not_hold_a_switch_up() {
    let (mut a, mut b) = together();
    let (track, _) = a.add_instrument("Keys");
    let effect = MidiEffect::Arpeggiator;
    let slot = a.insert_midi_effect(track, effect, None).unwrap();
    let knob = Automated::Knob(slot, midi_parameters(effect)[0].id);
    a.edit(|e| e.add_points(knob, &[(0, 0.0)])).unwrap();
    agree(&mut a, &mut b);
    until([&mut a, &mut b], "Ben knows that he has all", |[_, b]| {
        b.new_alternative("Slow").is_ok()
    });
    // This mode also writes what nobody touches.
    b.set_automation_mode(&[track], AutomationMode::Write);
    b.play_from(0);
    b.play_for(Duration::from_millis(500));
    assert!(b.being_written(knob).is_some());
    b.open_alternative(ChangeId::MAIN).unwrap();
    b.tick();
    let why = b.notices().pop().unwrap();
    assert!(why.contains("Anna"), "{why}");
}

#[test]
fn joining_does_not_touch_what_is_there() {
    let (mut a, mut b) = together();
    let mut c = Rig::new("Cleo");
    add_track(&mut c, "Mine");
    c.close();
    let Err(error) = Session::join(&invite(&a), &c.song(), c.setup()) else {
        panic!("joined into another project");
    };
    assert!(error.to_string().contains("exists already"), "{error}");
    c.open();
    assert_eq!(track_names(&c), ["Mine"]);
    assert_eq!(c.sharing().status, SharingStatus::NotShared);
    agree(&mut a, &mut b);
}

#[test]
fn only_a_project_on_disk_can_be_shared() {
    let rig = Rig::without_project("Anna");
    let editor = moss_project_model::Editor::in_memory(rig.profile.me().clone());
    let mut session = Session::with_editor(editor, rig.setup()).unwrap();
    let error = session.share().unwrap_err().to_string();
    assert!(error.contains("Save"), "{error}");
}

// ---- files ------------------------------------------------------------------------

#[test]
fn only_the_requested_unused_recording_comes_after_a_reconnect() {
    let mut a = Rig::new("Host");
    let [file, other] = [1, 2].map(|seed| add_file(&mut a, seed, 1_000));
    // In one change, or somebody who joins needs them until the deletion arrives, too.
    a.edit(|editor| {
        editor.group("Record", |editor| {
            let track = editor.add_track(TrackKind::Audio, "Voice", None)?;
            for file in [file, other] {
                let clip = editor.add_recording(track, recording(file, 1_000), 0, 0, "Take")?;
                editor.delete_clips(&[clip])?;
            }
            Ok(())
        })
    })
    .unwrap();
    a.share().unwrap();
    a.until("both files on the server", |s| {
        s.sharing().uploads == Some(0) && s.sharing().unsent == 0
    });
    let mut b = Rig::without_project("Guest");
    b.join(&invite(&a));
    agree(&mut a, &mut b);
    assert!(b.is_with_others(file) && b.is_with_others(other));
    assert_eq!(path_of(&b, file), None);

    b.fetch_file(Some(other));
    b.fetch_file(None);
    assert!(b.is_with_others(other));
    b.fetch_file(Some(other));
    b.fetch_file(Some(file));
    assert!(b.is_with_others(other) && !b.is_with_others(file));
    assert_eq!(b.file_state(file), FileState::Downloading(0.0));
    assert_eq!(b.files_missing_to_move(), Some(0));
    a.close();
    b.until("offline", is_offline);
    assert!(b.is_with_others(file));
    a.open();
    b.begin_share().unwrap();
    b.until("receiving the deleted take", |s| {
        s.jobs()
            .iter()
            .any(|job| job.kind == JobKind::Receiving && job.name == "Take")
    });
    b.until("on disk", |s| s.file_state(file) == FileState::OnDisk);
    assert!(b.changes.last().unwrap().files.contains(&file));
    assert!(b.frames(file).is_none());
    assert!(!b.is_with_others(file));
    assert_same_file(&a, &b, file);
    assert_eq!(path_of(&b, other), None);
    // Neither another selection in the list nor closing it ends what an edit waits for.
    b.request_file_overview(other);
    b.fetch_file(Some(file));
    b.fetch_file(None);
    b.until("for the edit", |s| s.file_overview(other).is_some());
}

#[test]
fn a_file_that_nobody_has_is_missing_until_somebody_brings_it() {
    let (mut a, mut b) = together();
    let file = add_file(&mut Rig::new("Source"), 7, 1_000);
    assert!(b.is_with_others(file));
    b.fetch_file(Some(file));
    b.until("the server has no copy", |s| {
        s.file_state(file) == FileState::Missing
    });
    assert!(!b.is_with_others(file));
    assert_eq!(add_file(&mut a, 7, 1_000), file);
    add_track(&mut a, "Voice");
    a.until("uploaded", |s| s.sharing().uploads == Some(0));
    // Linux and Windows have it then, too, but cannot read it yet.
    let is_here = |state| matches!(state, FileState::OnDisk | FileState::Unsupported(_));
    b.until("received", |s| is_here(s.file_state(file)));

    // Put into the folder by hand. The panel asks in every frame.
    let file = add_file(&mut b, 8, 1_000);
    until([&mut b], "seen in the folder", |[b]| {
        b.fetch_file(Some(file));
        is_here(b.file_state(file))
    });
}

#[test]
fn files_go_both_ways() {
    let mut a = Rig::new("Anna");
    let before = record(&mut a, 1, 1_000);
    // Deleted, but an undo of Anna brings it back, and Ben has to hear it then.
    let deleted = record(&mut a, 2, 1_000);
    a.edit(|editor| {
        let clips: Vec<_> = editor.project().clips().map(|clip| clip.id).collect();
        editor.delete_clips(&clips[1..])
    })
    .unwrap();
    a.share().unwrap();
    let mut b = Rig::without_project("Ben");
    b.join(&invite(&a));
    let during = record(&mut a, 3, 100_000);
    until([&mut a, &mut b], "Ben has the files", |[_, b]| {
        path_of(b, before).is_some() && path_of(b, during).is_some()
    });
    assert_same_file(&a, &b, before);
    assert_same_file(&a, &b, during);
    assert!(b.changes.iter().any(|it| it.files.contains(&before)));

    a.undo(UndoScope::Edits).unwrap();
    a.undo(UndoScope::Edits).unwrap();
    until([&mut a, &mut b], "and the old one", |[_, b]| {
        path_of(b, deleted).is_some()
    });

    let back = record(&mut b, 4, 1_000);
    until([&mut a, &mut b], "Anna has Ben's", |[a, _]| {
        path_of(a, back).is_some()
    });
    assert_same_file(&a, &b, back);
    let left: Vec<_> = fs::read_dir(b.song().join("incoming")).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
}

/// Anna sings a bar three times, Ben sings the end of it once more, and both put
/// together what they like.
#[test]
fn two_people_make_one_comp_of_their_takes() {
    let (mut a, mut b) = together();
    let track = add_track(&mut a, "Voice");
    agree(&mut a, &mut b);
    let frames_of_bar = 96_000;
    let new = |file, passes: &[(i64, i64)]| NewTakes {
        file,
        frames: frames_of_bar * passes.len() as u64,
        bpm: Bpm::default(),
        takes: (passes.iter().enumerate())
            .map(|(pass, (start, end))| NewTake {
                start: *start,
                end: *end,
                frame: (pass as u64 * frames_of_bar) as f64,
            })
            .collect(),
    };
    let anna = add_file(&mut a, 1, 3 * frames_of_bar);
    let sung = new(anna, &[(0, BAR); 3]);
    let clip = a.edit(|e| e.record_takes(track, &sung, "Voice")).unwrap()[0];
    agree(&mut a, &mut b);
    let ben = add_file(&mut b, 2, frames_of_bar);
    let sung = new(ben, &[(3 * BAR / 4, BAR)]);
    b.edit(|e| e.record_takes(track, &sung, "Voice")).unwrap();
    agree(&mut a, &mut b);
    let is_there = |rig: &Rig, file| rig.file_state(file) == FileState::Ready;
    // Also the takes that nobody has chosen.
    until([&mut a, &mut b], "everybody has all takes", |[a, b]| {
        is_there(a, ben) && is_there(b, anna)
    });

    let takes = {
        let project = a.project();
        let folder = project.takes_of(project.clip(clip).unwrap()).unwrap();
        folder.takes.clone()
    };
    assert_eq!(takes.len(), 4);
    assert!(
        b.edit(|e| e.delete_take(Choice::Take(takes[0].id)))
            .is_err()
    );
    // At the same time, without knowing of each other.
    let stroke = |from, to, take: usize| Stroke {
        start: from,
        end: to,
        take: Some(takes[take].id),
    };
    a.edit(|e| e.comp(clip, &[stroke(0, BAR / 4, 0)])).unwrap();
    b.edit(|e| e.comp(clip, &[stroke(BAR / 4, BAR / 2, 1)]))
        .unwrap();
    agree(&mut a, &mut b);

    let mut heard = Vec::new();
    for rig in [&mut a, &mut b] {
        let section = |it: &Section| (it.start, it.end, it.take.unwrap());
        let project = rig.project();
        let sections = project.sections(project.clip(clip).unwrap());
        let sections: Vec<_> = sections.iter().map(section).collect();
        let quarter = |i: i64, take: usize| (i * BAR / 4, (i + 1) * BAR / 4, takes[take].id);
        assert_eq!(
            sections,
            [quarter(0, 0), quarter(1, 1), quarter(2, 2), quarter(3, 3)]
        );
        rig.until("it can be played", |rig| {
            rig.region_sound(clip) == Some(RegionSound::UpToDate)
        });
        rig.play_from(0);
        heard.push(rig.advance(Duration::from_millis(1_900)));
    }
    assert!(peak(&heard[0]) > 0.1);
    assert!(difference(&heard[0], &heard[1]) < 1e-6);
}

#[test]
fn settings_of_plugins_are_files_too() {
    let (mut a, mut b) = together();
    let state = FileHash(store(&a).put_bytes(b"\x01\x50\x01", "state").unwrap().0);
    let (_, slot) = a.add_instrument("Organ");
    a.edit(|editor| editor.set_slot_state(slot, state)).unwrap();
    until([&mut a, &mut b], "Ben has the settings", |[_, b]| {
        path_of(b, state).is_some()
    });
    assert_same_file(&a, &b, state);
}

#[test]
fn an_instrument_that_only_one_has_is_heard_by_both() {
    let mut a = Rig::new("Anna");
    let (track, _) = a.add_instrument("Organ");
    let note = |start, key| NewNote {
        hold: Default::default(),
        start,
        length: TICKS_PER_QUARTER,
        key,
        velocity: 100,
    };
    let clip = a
        .edit(|editor| {
            let clip = editor.add_midi_clip(track, 0, BAR, "Chords")?;
            let source = editor.project().clip(clip).unwrap().source;
            editor.add_notes(source, &[note(0, 60), note(2 * TICKS_PER_QUARTER, 64)])?;
            Ok(clip)
        })
        .unwrap();
    a.share().unwrap();
    let mut b = Rig::without_project("Ben");
    b.plugins.uninstall(&instrument());
    b.join(&invite(&a));
    until([&mut a, &mut b], "Ben has the sound", |[_, b]| {
        b.region_sound(clip) == Some(RegionSound::UpToDate)
    });
    b.play();
    let heard = b.play_for(Duration::from_secs(2));
    a.play();
    let expected = a.play_for(Duration::from_secs(2));
    assert!(peak(&heard) > 0.02);
    let difference = difference(&heard, &expected);
    assert!(difference < 1e-4, "{difference}");
}

#[test]
fn a_file_without_its_sender_comes_later() {
    let (mut a, mut b) = together();
    // Nobody has this one yet.
    let mut c = Rig::new("Cleo");
    let file = add_file(&mut c, 7, 50_000);
    let recording = NewRecording {
        file,
        frames: 50_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    b.edit(|editor| {
        let track = editor.add_track(TrackKind::Audio, "Voice", None)?;
        editor.add_recording(track, recording, 0, 0, "")
    })
    .unwrap();
    agree(&mut a, &mut b);
    // Another one is not held up by it.
    let other = record(&mut b, 8, 1_000);
    until([&mut a, &mut b], "the other one is there", |[a, _]| {
        path_of(a, other).is_some()
    });
    assert_eq!(path_of(&a, file), None);

    fs::copy(
        path_of(&c, file).unwrap(),
        b.song().join("files").join(format!("{file}.wav")),
    )
    .unwrap();
    add_track(&mut b, "Something new");
    until([&mut a, &mut b], "now it comes", |[a, _]| {
        path_of(a, file).is_some()
    });
}

#[test]
fn a_copy_waits_for_files_that_are_on_their_way() {
    let (mut a, mut b) = together();
    assert_eq!(b.files_on_their_way(), 0);
    let file = record(&mut a, 6, 1_000_000);
    until([&mut a, &mut b], "Ben has the region", |[_, b]| {
        b.project().clips().len() == 1
    });
    assert_eq!(path_of(&b, file), None);
    assert_eq!(b.files_on_their_way(), 1);
    let folder = TempFolder::new("copy");
    let copy = folder.path().join("Copy.moss");
    let error = b.save_as(&copy).unwrap_err().to_string();
    assert!(error.contains("not arrived"), "{error}");
    assert!(is_connected(&b) && !copy.exists(), "nothing has happened");

    until([&mut a, &mut b], "Ben has the file", |[_, b]| {
        b.files_on_their_way() == 0
    });
    b.save_as(&copy).unwrap();
    let store = Store::open(copy.join("files")).unwrap();
    assert!(store.contains(&moss_media_files::Hash(file.0)));
}

#[test]
fn a_copy_does_not_wait_forever() {
    let (mut a, mut b) = together();
    // Who has this one is gone.
    let recording = NewRecording {
        file: FileHash([7; 32]),
        frames: 1_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    a.edit(|editor| {
        let track = editor.add_track(TrackKind::Audio, "Voice", None)?;
        editor.add_recording(track, recording, 0, 0, "Take")
    })
    .unwrap();
    agree(&mut a, &mut b);
    let folder = TempFolder::new("copy");
    let copy = folder.path().join("Copy.moss");
    assert!(b.save_as(&copy).is_err());
    b.save_as_it_is(&copy).unwrap();
    assert_eq!(b.path(), Some(copy));
    assert_eq!(b.sharing().status, SharingStatus::NotShared);
    // Nobody can be asked for it any more.
    assert_eq!(b.files_on_their_way(), 0);
}

#[test]
fn a_download_survives_the_end_of_the_server() {
    let (mut a, mut b) = together();
    // 24 MB.
    let file = record(&mut a, 5, 3_000_000);
    let receives = |rig: &Rig| {
        let jobs = rig.jobs();
        let job = jobs.iter().find(|job| job.kind == JobKind::Receiving);
        job.is_some_and(|job| job.fraction.is_some_and(|done| done > 0.0) && job.name == "Take")
    };
    until([&mut a, &mut b], "it is on its way", |[_, b]| receives(b));
    assert!(matches!(b.file_state(file), FileState::Downloading(_)));
    a.close();
    b.until("Ben notices", is_offline);
    assert_eq!(path_of(&b, file), None);
    a.open();
    until([&mut a, &mut b], "it has arrived", |[_, b]| {
        path_of(b, file).is_some()
    });
    assert_same_file(&a, &b, file);
    until([&mut a, &mut b], "nothing is left to do", |rigs| {
        let is_transfer = |kind| matches!(kind, JobKind::Sending | JobKind::Receiving);
        (rigs.iter()).all(|rig| !rig.jobs().iter().any(|job| is_transfer(job.kind)))
    });
}

// ---- people ------------------------------------------------------------------------

#[test]
fn people_see_what_the_others_do() {
    let (mut a, mut b) = together();
    let track = add_track(&mut b, "Voice");
    agree(&mut a, &mut b);
    b.select_track(Some(track));
    until([&mut a, &mut b], "Anna sees the selection", |[a, _]| {
        person(a, "Ben").selected_track == Some(track)
    });
    let people = a.people();
    assert_eq!(people.len(), 2);
    assert!(people[0].is_me && people[0].name == "Anna" && people[0].is_online);
    let ben = &people[1];
    assert!(!ben.is_me && ben.is_online && !ben.is_playing);
    assert_eq!(ben.colour, Some(0x33_66_99));

    b.seek(5 * BAR);
    b.play();
    until([&mut a, &mut b], "Anna sees the playhead", |[a, _]| {
        let ben = person(a, "Ben");
        ben.is_playing && ben.playhead.is_some_and(|at| at > 5.1 * BAR as f64)
    });
    assert!(!a.transport().playing, "they do not listen together");

    a.changes.clear();
    b.close();
    a.until("Ben is gone", |a| !person(a, "Ben").is_online);
    assert!(a.changes.iter().any(|changed| changed.sharing));
    assert_eq!(person(&a, "Ben").playhead, None);
}

// ---- listening together -------------------------------------------------------------

#[test]
fn whoever_presses_play_leads() {
    let (mut a, mut b) = together();
    a.follow(true);
    b.follow(true);
    a.play_from(BAR);
    play_together(&mut a, &mut b, BAR, 2 * BAR);
    let (anna, ben) = (a.editor().me(), b.editor().me());
    for rig in [&a, &b] {
        assert!(rig.follow_state().is_following);
        assert_eq!(rig.follow_state().leader, Some(anna));
    }

    // Ben takes over, and plays something else.
    b.play_from(8 * BAR);
    play_together(&mut a, &mut b, 8 * BAR, 9 * BAR);
    assert_eq!(a.follow_state().leader, Some(ben));

    b.seek(20 * BAR);
    play_together(&mut a, &mut b, 20 * BAR, 21 * BAR);

    a.stop();
    assert!(!a.transport().playing, "one's own computer stops at once");
    until([&mut a, &mut b], "both have stopped", |rigs| {
        rigs.iter().all(|rig| !rig.transport().playing) && distance(rigs) < 1.0
    });
    a.stop();
    until([&mut a, &mut b], "both are at the beginning", |rigs| {
        rigs.iter().all(|rig| rig.playhead() == 0.0)
    });
}

/// Nobody looks for a switch on the other computer when they press play here.
#[test]
fn one_switch_is_enough_for_both() {
    let (mut a, mut b) = together();
    a.follow(true);
    until([&mut a, &mut b], "Ben is there too", |[a, b]| {
        b.follow_state().is_following && person(a, "Ben").is_following
    });
    a.play_from(BAR);
    play_together(&mut a, &mut b, BAR, 2 * BAR);
    b.play_from(8 * BAR);
    play_together(&mut a, &mut b, 8 * BAR, 9 * BAR);

    // Ben leaves. Anna goes on, and nothing brings him back.
    b.follow(false);
    b.stop();
    a.stop();
    a.play_from(0);
    pass_time([&mut a, &mut b]);
    assert!(!b.follow_state().is_following && !b.transport().playing);
    assert!(!person(&b, "Ben").is_following && person(&b, "Anna").is_following);

    // She asks again, and he comes into the middle of it.
    a.follow(false);
    a.follow(true);
    until([&mut a, &mut b], "Ben is back", |[_, b]| {
        b.follow_state().is_following
    });
    play_together(&mut a, &mut b, 0, 4 * BAR);

    // Who was brought in does not bring the others in again.
    a.follow(false);
    a.stop();
    pass_time([&mut a, &mut b]);
    assert!(!a.follow_state().is_following && b.follow_state().is_following);
}

/// Whoever clicks when, a click on what is on already changes nothing.
#[test]
fn both_choose_together_in_any_order() {
    fn one_after_the_other(first: &mut Rig, second: &mut Rig) {
        first.follow(true);
        until(
            [&mut *first, &mut *second],
            "the other one is in",
            |[_, second]| is_in(second),
        );
        second.follow(true);
        first.follow(true);
        pass_time([&mut *first, &mut *second]);
        assert!(is_in(first) && is_in(second));
        assert_eq!(callers(first), []);
        assert_eq!(callers(second), [first.editor().me()]);
    }
    let (mut a, mut b) = together();
    one_after_the_other(&mut a, &mut b);
    let (mut a, mut b) = together();
    one_after_the_other(&mut b, &mut a);

    // Neither has heard of the other one yet.
    let (mut a, mut b) = together();
    a.follow(true);
    b.follow(true);
    pass_time([&mut a, &mut b]);
    for rig in [&a, &b] {
        assert!(is_in(rig));
        assert_eq!(callers(rig), [], "it was their own click");
    }
}

#[test]
fn each_press_tells_once_who_has_brought_me_in() {
    let (mut a, mut b) = together();
    let anna = a.editor().me();
    let press = |a: &mut Rig| {
        a.follow(false);
        a.follow(true);
    };
    for times in 1..=2 {
        press(&mut a);
        until([&mut a, &mut b], "Ben is in", |[_, b]| is_in(b));
        assert_eq!(b.changes.last().unwrap().brought_in, Some(anna));
        pass_time([&mut a, &mut b]);
        assert_eq!(callers(&b), vec![anna; times]);
        b.follow(false);
    }

    // Ben plays alone, so she does not reach him, also not when he has stopped.
    b.play_from(4 * BAR);
    press(&mut a);
    pass_time([&mut a, &mut b]);
    b.stop();
    pass_time([&mut a, &mut b]);
    assert!(!is_in(&b) && person(&b, "Anna").is_following);
    assert_eq!(callers(&b), [anna; 2]);
    assert_eq!(callers(&a), []);
}

/// Everybody tells who comes back all that they have told before.
#[test]
fn a_new_connection_is_no_new_press() {
    let (mut a, mut b) = together();
    let mut c = Rig::without_project("Cleo");
    c.join(&invite(&a));
    c.until("Cleo is there", is_connected);
    c.follow(true);
    let cleo = c.editor().me();
    until([&mut a, &mut b, &mut c], "Ben is in", |[_, b, _]| is_in(b));
    b.follow(false);
    a.close();
    until([&mut b, &mut c], "the server is gone", |rigs| {
        rigs.iter().all(|rig| is_offline(rig))
    });
    a.open();
    until([&mut a, &mut b, &mut c], "all are back", |[_, b, _]| {
        is_connected(b) && person(b, "Cleo").is_following
    });
    pass_time([&mut a, &mut b, &mut c]);
    assert!(!is_in(&b) && is_in(&c));
    assert_eq!(callers(&b), [cleo]);
}

#[test]
fn who_opens_the_project_later_is_brought_in() {
    let (mut a, mut b) = together();
    b.close();
    a.follow(true);
    a.play_from(0);
    b.open();
    until([&mut a, &mut b], "Ben is there", |[_, b]| {
        b.follow_state().is_following
    });
    play_together(&mut a, &mut b, 0, 16 * BAR);
    assert_eq!(callers(&b), [a.editor().me()]);
}

#[test]
fn the_room_plays_on_after_its_server_restarts() {
    for ben_called in [true, false] {
        let (mut a, mut b) = together();
        let ben = b.editor().me();
        if ben_called {
            b.follow(true);
        } else {
            a.follow(true);
        }
        until([&mut a, &mut b], "both are in", |[a, b]| {
            is_in(a) && is_in(b)
        });
        b.seek(8 * BAR);
        until([&mut a, &mut b], "both have received the seek", |[a, b]| {
            a.follow_state().leader == Some(ben)
                && b.follow_state().leader == Some(ben)
                && a.playhead() == (8 * BAR) as f64
                && b.playhead() == a.playhead()
        });
        b.play_from(8 * BAR);
        play_together(&mut a, &mut b, 8 * BAR, 100 * BAR);

        a.close();
        until([&mut b], "Ben loses the server", |[b]| is_offline(b));
        assert!(b.transport().playing);
        let before = b.playhead();
        a.restart();
        a.open();
        until([&mut a, &mut b], "Anna sees that Ben leads", |[a, _]| {
            a.follow_state().leader == Some(ben)
                && a.people()
                    .iter()
                    .any(|p| p.id == ben && p.is_online && p.is_following && p.is_playing)
        });
        if !ben_called {
            assert!(!a.transport().playing);
            a.follow(true);
        }
        play_together(&mut a, &mut b, 8 * BAR, 100 * BAR);
        assert!(a.playhead() > before);
    }
}

/// The server keeps the last command also when the one who gave it is gone.
#[test]
fn an_old_command_does_not_start_anything() {
    let (mut a, mut b) = together();
    b.follow(true);
    until([&mut a, &mut b], "Anna is there too", |[a, _]| {
        a.follow_state().is_following
    });
    a.follow(false);
    b.play_from(BAR);
    until([&mut a, &mut b], "Ben plays", |[a, b]| {
        b.playhead() > 1.1 * BAR as f64 && a.follow_state().leader.is_some()
    });
    b.close();
    a.until("Ben is gone", |a| !person(a, "Ben").is_online);
    let start = Instant::now();
    a.until("his command is old", |_| {
        start.elapsed() > Duration::from_millis(1_100)
    });
    a.follow(true);
    b.open();
    until([&mut a, &mut b], "Ben is there", |[_, b]| {
        b.follow_state().is_following
    });
    let start = Instant::now();
    until([&mut a, &mut b], "some time passes", |rigs| {
        assert!(rigs.iter().all(|rig| !rig.transport().playing));
        start.elapsed() > Duration::from_millis(500)
    });
}

#[test]
fn nobody_is_torn_out_of_what_they_play_alone() {
    let (mut a, mut b) = together();
    b.play_from(4 * BAR);
    a.follow(true);
    a.play_from(0);
    until([&mut a, &mut b], "Ben sees it", |[_, b]| {
        person(b, "Anna").is_following && b.playhead() > 4.5 * BAR as f64
    });
    assert!(b.transport().playing && !b.follow_state().is_following);
    b.follow(true);
    play_together(&mut a, &mut b, 0, 4 * BAR);
}

/// An instrument does not play notes that have begun before the playhead, so a start
/// that is a little late has to be at the beat all the same.
#[test]
fn nobody_misses_the_first_note() {
    let (mut a, mut b) = together();
    let slot = add_downbeat(&mut b);
    b.until("the instrument is there", |b| {
        b.slot_state(slot).status == SlotStatus::Ready
    });
    agree(&mut a, &mut b);
    a.follow(true);
    b.follow(true);
    let mut clock = moss_sharing::test_relay::Clock::start();
    // Vary the phase of the tick around the scheduled start.
    for millis in [10, 11, 12, 13, 14] {
        a.play_from(BAR);
        support::wait_for_message([&mut a, &mut b], "both have the play command", |rigs| {
            rigs.iter().all(|rig| rig.transport().playing)
        });
        b.take_meters();
        let step = Duration::from_millis(millis);
        let mut played = Duration::ZERO;
        while b.playhead() < BAR as f64 + 5_000.0 {
            assert!(played < support::LIMIT, "Ben never reached the note");
            played += step;
            clock.advance(step);
            for rig in [&mut a, &mut b] {
                rig.let_pass(step);
                rig.tick();
            }
        }
        assert!(b.take_meters().levels[0] > 0.01, "{millis} ms ticks");
        a.stop();
        a.stop();
        support::wait_for_message([&mut a, &mut b], "both are back", |rigs| {
            rigs.iter().all(|rig| rig.playhead() == 0.0)
        });
    }
}

fn add_downbeat(b: &mut Rig) -> moss_project_model::SlotId {
    let (track, slot) = b.add_instrument("Keys");
    b.edit(|editor| {
        let clip = editor.add_midi_clip(track, 0, 2 * BAR, "")?;
        let source = editor.project().clip(clip).unwrap().source;
        let note = NewNote {
            hold: Default::default(),
            start: BAR,
            length: TICKS_PER_QUARTER,
            key: 60,
            velocity: 100,
        };
        editor.add_notes(source, &[note])
    })
    .unwrap();
    slot
}

#[test]
fn who_comes_later_starts_in_the_middle() {
    let (mut a, mut b) = together();
    a.play_from(0);
    until([&mut a, &mut b], "Anna plays alone", |[a, _]| {
        a.playhead() > TICKS_PER_QUARTER as f64 / 2.0
    });
    // Her playing becomes that of the room, without a gap.
    let before = a.playhead();
    a.follow(true);
    a.tick();
    assert!(a.transport().playing && a.playhead() >= before);
    until([&mut a, &mut b], "the room knows it", |[_, b]| {
        b.follow_state().leader.is_some()
    });
    play_together(&mut a, &mut b, 0, 4 * BAR);

    // Ben goes on alone, and hears no one any more.
    b.follow(false);
    assert!(b.transport().playing);
    a.stop();
    a.tick();
    until([&mut a, &mut b], "some time passes", |[_, b]| {
        b.playhead() > 1.5 * BAR as f64
    });
    assert!(b.transport().playing && !b.follow_state().is_following);
}

#[test]
fn the_room_has_one_cycle() {
    let (mut a, mut b) = together();
    b.set_cycle(Some((10 * BAR, 11 * BAR)), true);
    a.set_cycle(Some((BAR, BAR + TICKS_PER_QUARTER)), true);
    a.follow(true);
    b.follow(true);
    a.play();
    // It repeats each half second, so both have jumped when this returns.
    play_together(&mut a, &mut b, BAR, BAR + TICKS_PER_QUARTER);
    assert_eq!(b.transport().cycle, a.transport().cycle);

    // Another one, while it plays.
    b.set_cycle(Some((BAR, 2 * BAR)), true);
    until([&mut a, &mut b], "both have Ben's", |rigs| {
        rigs.iter()
            .all(|rig| rig.transport().active_cycle() == Some((BAR, 2 * BAR)))
            && rigs[0].playhead() > (BAR + TICKS_PER_QUARTER) as f64 + 1.0
    });
    // Autopunch is local even while the cycle is shared.
    let punch = Some((BAR, BAR + TICKS_PER_QUARTER));
    a.set_punch(punch, true).unwrap();
    play_together(&mut a, &mut b, BAR, 2 * BAR);
    assert_eq!(a.transport().active_punch(), punch);
    assert_eq!(b.transport().punch, None);
    assert_eq!(b.follow_state().leader, Some(b.editor().me()));

    a.follow(false);
    assert_eq!(
        a.transport().active_cycle(),
        Some((BAR, BAR + TICKS_PER_QUARTER)),
        "Anna has her own one again"
    );
    b.follow(false);
    assert_eq!(b.transport().active_cycle(), Some((BAR, 2 * BAR)));
}

fn record_in_the_rooms_cycle(own_cycle: Option<(i64, i64)>, on: bool) -> (Rig, Rig, TrackId) {
    let (mut a, mut b) = together();
    let (track, slot) = b.add_instrument("Keys");
    b.until("Ben's instrument is ready", |b| {
        b.slot_state(slot).status == SlotStatus::Ready
    });
    b.arm_track(track, true);
    agree(&mut a, &mut b);

    b.set_cycle(own_cycle, on);
    a.set_cycle(Some((BAR, 2 * BAR)), true);
    a.follow(true);
    b.follow(true);
    a.play();
    until([&mut a, &mut b], "Ben plays in Anna's cycle", |[a, b]| {
        is_in(b)
            && b.follow_state().leader == Some(a.editor().me())
            && person(b, "Anna").is_playing
            && b.transport().playing
            && b.transport().active_cycle() == Some((BAR, 2 * BAR))
            && b.playhead() > BAR as f64
            && b.playhead() < (2 * BAR) as f64
    });
    b.record().unwrap();
    assert!(b.transport().recording && b.follow_state().comes_back && !is_in(&b));
    assert_eq!(b.transport().active_cycle(), a.transport().active_cycle());
    (a, b, track)
}

fn play_a_recorded_note(b: &mut Rig) {
    let send = |b: &Rig, message| {
        b.keyboards.inject(MidiEvent {
            source: 1,
            host_time: b.host_time(),
            channel: 0,
            message,
        });
    };
    send(
        b,
        Message::NoteOn {
            key: 60,
            velocity: 100,
        },
    );
    b.play_for(Duration::from_millis(100));
    send(
        b,
        Message::NoteOff {
            key: 60,
            velocity: 0,
        },
    );
    b.play_for(TICK);
}

#[test]
fn a_recording_uses_the_rooms_cycle_and_alone_brings_back_the_recorders_cycle() {
    let locators = Some((10 * BAR, 11 * BAR));
    for (cycle, on) in [(locators, true), (locators, false), (None, false)] {
        let (mut a, mut b, track) = record_in_the_rooms_cycle(cycle, on);
        let pass = b.recording()[0].pass;
        for _ in 0..12 {
            b.play_for(Duration::from_millis(250));
            if b.recording()[0].pass > pass {
                break;
            }
        }
        assert!(
            b.recording()[0].pass > pass,
            "Ben records another cycle pass"
        );
        play_a_recorded_note(&mut b);
        b.record().unwrap();
        assert!(!b.transport().recording && b.transport().playing);

        let notes = b.project().performance(track).notes;
        assert_eq!(notes.len(), 1);
        let note = &notes[0];
        assert_eq!(note.key, 60);
        assert!((BAR..2 * BAR).contains(&note.start));
        assert!(note.end <= 2 * BAR);

        until([&mut a, &mut b], "Ben follows Anna again", |[a, b]| {
            is_in(b)
                && !b.follow_state().waits
                && b.follow_state().leader == Some(a.editor().me())
                && a.transport().playing
        });
        assert_eq!(b.transport().active_cycle(), Some((BAR, 2 * BAR)));
        b.follow(false);
        assert_eq!(
            (b.transport().cycle, b.transport().cycle_is_on),
            (cycle, on)
        );
    }
}

#[test]
fn alone_during_a_recording_brings_back_the_personal_cycle_when_it_ends() {
    let own = Some((10 * BAR, 11 * BAR));
    for cancel in [false, true] {
        let (mut a, mut b, track) = record_in_the_rooms_cycle(own, false);
        until([&mut a, &mut b], "Anna sees Ben recording", |[a, _]| {
            person(a, "Ben").recording == Some(track)
        });
        b.follow(false);
        b.tick();
        assert!(!b.follow_state().comes_back);
        assert_eq!(b.transport().active_cycle(), Some((BAR, 2 * BAR)));
        play_a_recorded_note(&mut b);
        if cancel {
            b.cancel_recording();
        } else {
            b.record().unwrap();
        }
        assert_eq!(
            (b.transport().cycle, b.transport().cycle_is_on),
            (own, false)
        );
        until([&mut a, &mut b], "Anna sees the recording end", |[a, _]| {
            person(a, "Ben").recording.is_none()
        });
        assert!(!is_in(&b) && !b.follow_state().comes_back);
        assert_eq!(b.transport().playing, !cancel);
        assert_eq!(b.project().performance(track).notes.is_empty(), cancel);
        assert_eq!(
            (b.transport().cycle, b.transport().cycle_is_on),
            (own, false)
        );
        assert_eq!(a.transport().active_cycle(), Some((BAR, 2 * BAR)));
        assert!(a.transport().playing);
    }
}

#[test]
fn a_cycle_changed_during_recording_is_kept_for_alone() {
    let (_a, mut b, _) = record_in_the_rooms_cycle(Some((10 * BAR, 11 * BAR)), true);
    let cycle = Some((3 * BAR, 4 * BAR));
    b.follow(false);
    b.set_cycle(cycle, false);
    b.record().unwrap();
    b.tick();
    assert!(!is_in(&b) && !b.follow_state().comes_back);
    assert_eq!(
        (b.transport().cycle, b.transport().cycle_is_on),
        (cycle, false)
    );
}

#[test]
fn stopping_sharing_leaves_the_rooms_cycle_on_until_the_take_ends() {
    let own = Some((10 * BAR, 11 * BAR));
    let (_a, mut b, _) = record_in_the_rooms_cycle(own, false);
    b.stop_sharing().unwrap();
    assert!(b.transport().recording);
    assert_eq!(b.transport().active_cycle(), Some((BAR, 2 * BAR)));

    b.cancel_recording();
    assert_eq!(
        (b.transport().cycle, b.transport().cycle_is_on),
        (own, false)
    );
}

#[test]
fn alone_brings_back_the_personal_cycle_while_returning_to_a_quiet_room() {
    let own = Some((10 * BAR, 11 * BAR));
    let (mut a, mut b, _) = record_in_the_rooms_cycle(own, true);
    a.stop();
    until([&mut a, &mut b], "Ben sees that Anna stopped", |[_, b]| {
        let anna = person(b, "Anna");
        anna.is_following && !anna.is_playing
    });
    b.record().unwrap();
    b.tick();
    assert!(!is_in(&b) && b.follow_state().comes_back && b.transport().playing);
    assert_eq!(b.transport().active_cycle(), Some((BAR, 2 * BAR)));

    b.follow(false);
    assert!(!is_in(&b) && !b.follow_state().comes_back);
    assert_eq!(b.transport().active_cycle(), own);
}

#[test]
fn another_tempo_does_not_separate_them() {
    let (mut a, mut b) = together();
    a.follow(true);
    b.follow(true);
    a.play_from(0);
    play_together(&mut a, &mut b, 0, 4 * BAR);
    b.edit(|editor| editor.set_bpm(Bpm::new(200.0).unwrap()))
        .unwrap();
    until([&mut a, &mut b], "both have the tempo", |rigs| {
        rigs.iter().all(|rig| rig.project().bpm().get() == 200.0)
    });
    play_together(&mut a, &mut b, 0, 8 * BAR);
    assert_eq!(a.follow_state().leader, Some(b.editor().me()));
}

#[test]
fn a_tempo_from_outside_the_room_counts_too() {
    let (mut a, mut b) = together();
    b.follow(true);
    until([&mut a, &mut b], "Anna is there too", |[a, _]| {
        a.follow_state().is_following
    });
    a.follow(false);
    b.play_from(0);
    b.until("Ben plays", |b| b.playhead() > 100.0);
    // Anna does not listen to what Ben plays, but works on the same project.
    a.edit(|editor| editor.set_bpm(Bpm::new(240.0).unwrap()))
        .unwrap();
    until([&mut a, &mut b], "Ben has the tempo", |[_, b]| {
        b.project().bpm().get() == 240.0
    });
    let start = Instant::now();
    until([&mut a, &mut b], "Ben tells the room", |_| {
        start.elapsed() > Duration::from_millis(800)
    });
    a.follow(true);
    play_together(&mut a, &mut b, 0, 16 * BAR);
}

#[test]
fn who_joins_while_history_is_held_back_does_not_move_the_room() {
    join_during_playback(JoinHistory::Held);
}

#[test]
fn who_joins_over_a_slow_line_does_not_move_the_room() {
    join_during_playback(JoinHistory::Slow);
}

#[test]
fn a_tempo_point_from_the_initial_history_does_not_move_the_room() {
    join_during_playback(JoinHistory::TempoPoint);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JoinHistory {
    Held,
    Slow,
    TempoPoint,
}

fn join_during_playback(history: JoinHistory) {
    if !moss_sharing::test_relay::available() {
        return;
    }
    support::GOES_ON.set(moss_sharing::test_relay::pass);
    let folder = TempFolder::new("join-during-playback");
    let server = moss_sharing::Server::start(folder.path(), 0).unwrap();
    let fast = Relay::start(server.address(), false);
    let line = Relay::start(server.address(), history == JoinHistory::Slow);
    let mut a = Rig::new("Anna");
    a.profile.set_tls_options(fast.options());
    a.profile
        .set_server(&fast.address().to_string(), "")
        .unwrap();
    let mut c = Rig::without_project("Cleo");
    c.profile.set_tls_options(line.options());

    if history != JoinHistory::Slow {
        line.hold(Some(Held::History));
    } else {
        let notes: Vec<_> = (0..40_000)
            .map(|i| NewNote {
                hold: Default::default(),
                start: i * 960,
                length: 900,
                key: (i % 128) as u8,
                velocity: 100,
            })
            .collect();
        a.edit(|editor| {
            let track = editor.add_track(TrackKind::Instrument, "Keys", None)?;
            let clip = editor.add_midi_clip(track, 64 * BAR, 40_000 * 960, "")?;
            let source = editor.project().clip(clip).unwrap().source;
            editor.add_notes(source, &notes)
        })
        .unwrap();
        let bytes: usize = a.editor().unsent().map(|it| it.to_bytes().len()).sum();
        assert!(bytes >= 1_000_000, "only {bytes} bytes of history");
    }
    let from = 39 * BAR;
    let later = from + TICKS_PER_QUARTER;
    let tempo = Bpm::new(144.0).unwrap();
    if history == JoinHistory::TempoPoint {
        a.edit(|editor| editor.add_tempo_point(later, Some(tempo)))
            .unwrap();
    } else {
        a.edit(|editor| editor.set_bpm(tempo)).unwrap();
    }
    a.share().unwrap();
    a.until("the history is on the server", |a| {
        is_connected(a)
            && a.sharing().unsent == 0
            && moss_sharing::test_relay::clock_error()
                .is_some_and(|error| error < Duration::from_millis(5))
    });
    let anna = Some(a.editor().me());
    a.follow(true);
    a.play_from(from);
    a.until("Anna is playing", |a| {
        a.playhead() > (from + TICKS_PER_QUARTER) as f64
    });

    c.join(&invite(&a));
    c.follow(true);
    until([&mut a, &mut c], "Cleo follows Anna's Play", |[_, c]| {
        is_connected(c) && c.transport().playing && c.follow_state().leader == anna
    });
    let has_tempo = |c: &Rig| c.project().tempo().bpm_at(later as f64) == tempo;
    assert!(!has_tempo(&c));
    assert!(!c.editor().has_joined());

    let mut furthest = a.playhead();
    let mut anna_plays_on = |a: &Rig| {
        assert_eq!(a.follow_state().leader, anna);
        assert!(a.transport().playing);
        let here = a.playhead();
        assert!(
            here >= furthest - TICKS_PER_QUARTER as f64 / 4.0,
            "Anna jumped back from {furthest} to {here}"
        );
        furthest = furthest.max(here);
    };
    let mut wait_in_the_old_tempo = |a: &mut Rig, c: &mut Rig| {
        let start = Instant::now();
        until(
            [a, c],
            "Anna plays on while Cleo has the old tempo",
            |[a, c]| {
                anna_plays_on(a);
                assert!(is_connected(c));
                assert!(!has_tempo(c));
                assert!(!c.editor().has_joined());
                start.elapsed() >= Duration::from_secs(2)
            },
        );
    };
    wait_in_the_old_tempo(&mut a, &mut c);
    if history != JoinHistory::Slow {
        if history == JoinHistory::Held {
            // Even a copy with a local track can still be waiting for its first history.
            assert_eq!(c.editor().seen(), 0);
            add_track(&mut c, "Voice");
            c.close();
            c.open();
            c.follow(true);
            until([&mut a, &mut c], "Cleo follows again", |[a, c]| {
                assert_eq!(a.follow_state().leader, anna);
                is_connected(c) && c.transport().playing && c.follow_state().leader == anna
            });
            wait_in_the_old_tempo(&mut a, &mut c);
        }
        line.hold(None);
    }
    until(
        [&mut a, &mut c],
        "Cleo has the initial history",
        |[a, c]| {
            anna_plays_on(a);
            c.editor().has_joined()
        },
    );
    assert!(has_tempo(&c));
    play_together(&mut a, &mut c, from, 400 * BAR);
    assert_eq!(c.follow_state().leader, anna);

    if history != JoinHistory::Slow {
        a.follow(false);
        let changed = Bpm::new(180.0).unwrap();
        a.edit(|editor| editor.set_tempo_at(later, changed))
            .unwrap();
        let cleo = Some(c.editor().me());
        until(
            [&mut a, &mut c],
            "Cleo tells the room about the new tempo",
            |[a, c]| {
                c.project().tempo().bpm_at(later as f64) == changed
                    && a.follow_state().leader == cleo
            },
        );
        a.follow(true);
        play_together(&mut a, &mut c, from, 400 * BAR);
    }
}

#[test]
fn who_drifts_away_comes_back() {
    timing::check(drift_away);
}

fn drift_away() -> bool {
    let (mut a, mut b) = together();
    a.set_cycle(Some((0, TICKS_PER_QUARTER)), true);
    a.follow(true);
    b.follow(true);
    a.play();
    play_together(&mut a, &mut b, 0, TICKS_PER_QUARTER);
    // The clock of Ben's sound card is faster. A little is corrected at the jump of
    // the cycle, and a lot at once.
    for ahead in [80, 200] {
        b.advance(Duration::from_millis(ahead));
        assert!(distance(&[&mut a, &mut b]) > 60.0);
        until([&mut a, &mut b], "Ben is back", |rigs| {
            distance(rigs) < 20.0
        });
        play_together(&mut a, &mut b, 0, TICKS_PER_QUARTER);
    }
    a.set_cycle(None, false);
    until([&mut a, &mut b], "it goes on", |rigs| {
        rigs.iter()
            .all(|rig| rig.playhead() > TICKS_PER_QUARTER as f64 * 1.2)
    });
    b.advance(Duration::from_millis(600));
    until([&mut a, &mut b], "Ben is back", |rigs| {
        distance(rigs) < 20.0
    });
    // At once, and not only at the next bar line.
    a.playhead() < 3.0 * TICKS_PER_QUARTER as f64
}

#[test]
fn a_recording_leaves_the_room() {
    let (mut a, mut b) = together();
    let (track, _) = a.add_instrument("Keys");
    agree(&mut a, &mut b);
    a.follow(true);
    b.follow(true);
    a.record().unwrap_err();
    assert!(a.follow_state().is_following, "there is no recording");

    a.select_track(Some(track));
    a.record().unwrap();
    until([&mut a, &mut b], "Ben sees the recording", |[_, b]| {
        person(b, "Anna").recording == Some(track)
    });
    assert!(!a.follow_state().is_following);
    assert!(b.follow_state().is_following);
    // Ben seeks and plays. Anna is in the count-in of the first bar.
    b.play_from(20 * BAR);
    until([&mut a, &mut b], "Ben plays alone", |[_, b]| {
        b.playhead() > 20.1 * BAR as f64
    });
    assert!(a.transport().recording && a.playhead() < BAR as f64);
    a.cancel_recording();
    until([&mut a, &mut b], "Ben sees the end", |[_, b]| {
        let anna = person(b, "Anna");
        anna.recording.is_none() && anna.is_following
    });
    // She has pressed stop, so what Ben plays does not begin here now. Going to the
    // beginning does not stop him either.
    assert!(!a.transport().playing && a.follow_state().is_following);
    assert!(a.follow_state().waits && !b.follow_state().waits);
    a.stop();
    pass_time([&mut a, &mut b]);
    assert!(!a.transport().playing && b.transport().playing);
    b.play_from(30 * BAR);
    play_together(&mut a, &mut b, 30 * BAR, 31 * BAR);
    assert!(!a.follow_state().waits);

    // Anna records, and plays it to both.
    a.seek(0);
    a.record().unwrap();
    until([&mut a, &mut b], "Anna records", |[a, _]| {
        a.playhead() > 0.1 * BAR as f64
    });
    a.stop();
    a.tick();
    a.play_from(BAR);
    play_together(&mut a, &mut b, BAR, 2 * BAR);
}

#[test]
fn the_end_of_a_recording_starts_nobody() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Ben {
        HasStopped,
        HasNeverPlayed,
        /// He has recorded, too, and pressed Stop.
        Waits,
        Plays,
    }
    for ben in [Ben::HasStopped, Ben::HasNeverPlayed, Ben::Waits, Ben::Plays] {
        let (mut a, mut b) = together();
        let (track, _) = a.add_instrument("Keys");
        agree(&mut a, &mut b);
        a.select_track(Some(track));
        a.follow(true);
        b.follow(true);
        pass_time([&mut a, &mut b]);
        if ben != Ben::HasNeverPlayed {
            a.play_from(BAR);
            play_together(&mut a, &mut b, BAR, 3 * BAR);
        }
        if ben == Ben::Waits {
            let (track, _) = b.add_instrument("Bass");
            b.select_track(Some(track));
            b.record().unwrap();
            pass_time([&mut a, &mut b]);
            b.stop();
            until([&mut a, &mut b], "Ben is back", |[a, b]| {
                b.follow_state().waits && person(a, "Ben").is_following
            });
        }
        a.record().unwrap();
        pass_time([&mut a, &mut b]);
        if ben == Ben::HasStopped {
            b.stop();
            pass_time([&mut a, &mut b]);
        }
        assert!(a.transport().recording, "{ben:?}");
        assert_eq!(b.transport().playing, ben == Ben::Plays, "{ben:?}");

        // R ends only her recording. She goes on playing.
        a.record().unwrap();
        pass_time([&mut a, &mut b]);
        pass_time([&mut a, &mut b]);
        assert!(!a.transport().recording && a.transport().playing);
        assert_eq!(is_in(&a), ben == Ben::Plays, "{ben:?}");
        assert_eq!(a.follow_state().comes_back, ben != Ben::Plays, "{ben:?}");
        assert_eq!(b.transport().playing, ben == Ben::Plays, "{ben:?}");
        if ben == Ben::Plays {
            play_together(&mut a, &mut b, BAR, 10 * BAR);
        }
        b.play_from(30 * BAR);
        play_together(&mut a, &mut b, 30 * BAR, 32 * BAR);
    }
}

/// Whoever comes later hears what she plays.
#[test]
fn after_a_recording_alone_in_the_room_the_next_one_joins() {
    let (mut a, mut b) = together();
    let (track, _) = a.add_instrument("Keys");
    agree(&mut a, &mut b);
    a.select_track(Some(track));
    a.follow(true);
    until([&mut a, &mut b], "Ben is in", |[_, b]| is_in(b));
    b.follow(false);
    pass_time([&mut a, &mut b]);
    a.seek(4 * BAR);
    a.record().unwrap();
    until([&mut a, &mut b], "Anna records", |[a, _]| {
        a.playhead() > 4.1 * BAR as f64
    });
    a.record().unwrap();
    pass_time([&mut a, &mut b]);
    assert!(a.transport().playing && !b.transport().playing);
    b.follow(true);
    play_together(&mut a, &mut b, 4 * BAR, 8 * BAR);
}

#[test]
fn a_jump_reaches_both_listeners_after_both_stop_recording() {
    let (mut a, mut b) = together();
    for rig in [&mut a, &mut b] {
        let (track, _) = rig.add_instrument("Keys");
        rig.select_track(Some(track));
    }
    agree(&mut a, &mut b);
    a.follow(true);
    b.follow(true);
    a.play_from(BAR);
    until(
        [&mut a, &mut b],
        "both have played past the next bar",
        |rigs| {
            rigs.iter()
                .all(|rig| rig.transport().playing && rig.playhead() > (2 * BAR) as f64)
        },
    );

    // Both stop outside the room, so its last command is still Play.
    a.record().unwrap();
    a.stop();
    until([&mut a, &mut b], "Anna waits while Ben plays", |[a, b]| {
        a.follow_state().waits && !a.transport().playing && b.transport().playing
    });
    b.record().unwrap();
    b.stop();
    until([&mut a, &mut b], "both see the other at rest", |[a, b]| {
        let anna = person(b, "Anna");
        let ben = person(a, "Ben");
        is_in(a)
            && is_in(b)
            && anna.is_following
            && ben.is_following
            && !anna.is_playing
            && !ben.is_playing
    });
    let anna = a.editor().me();
    for rig in [&a, &b] {
        assert_eq!(rig.follow_state().leader, Some(anna));
        assert!(!rig.transport().playing);
    }
    assert!(b.playhead() > 0.);
    a.seek(0);
    assert_eq!(a.playhead(), 0.);
    until([&mut a, &mut b], "Ben follows Anna's jump", |[a, b]| {
        assert!(!a.transport().playing && !b.transport().playing);
        b.playhead() == 0.
    });
}

/// Both are in the room and can record. Anna presses R twice at the beginning and plays on, while
/// Ben stands still. If they `have_played`, the last command of the room still says play from bar
/// 41, though nobody does.
fn anna_plays_on_alone(have_played: bool) -> (Rig, Rig) {
    let (mut a, mut b) = together();
    for rig in [&mut a, &mut b] {
        let (track, _) = rig.add_instrument("Keys");
        rig.select_track(Some(track));
        let preferences = Preferences {
            count_in_bars: 0,
            ..rig.preferences().clone()
        };
        rig.set_preferences(preferences).unwrap();
    }
    agree(&mut a, &mut b);
    a.follow(true);
    until([&mut a, &mut b], "Ben is in", |[_, b]| is_in(b));
    if have_played {
        a.play_from(40 * BAR);
        play_together(&mut a, &mut b, 40 * BAR, 42 * BAR);
        b.record().unwrap();
        pass_time([&mut a, &mut b]);
        b.stop();
        a.record().unwrap();
        pass_time([&mut a, &mut b]);
        a.stop();
        a.seek(0);
        pass_time([&mut a, &mut b]);
    }
    a.record().unwrap();
    pass_time([&mut a, &mut b]);
    a.record().unwrap();
    pass_time([&mut a, &mut b]);
    assert!(a.transport().playing && !b.transport().playing);
    (a, b)
}

/// What the room played long ago is no place to go to, and who hears nothing does not take her
/// away from where she is.
#[test]
fn who_comes_while_a_recorder_plays_on_alone_joins_her_or_stands_still() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Then {
        CleoComes,
        BenChoosesTogetherAgain,
        BenRecords,
        BenJumps,
        AnnaJumps,
    }
    for (have_played, then) in [
        (true, Then::CleoComes),
        (true, Then::BenChoosesTogetherAgain),
        (true, Then::BenRecords),
        (false, Then::BenRecords),
        (false, Then::BenJumps),
        (false, Then::AnnaJumps),
    ] {
        let (mut a, mut b) = anna_plays_on_alone(have_played);
        let mut here = 0;
        match then {
            Then::CleoComes => {
                let mut c = Rig::without_project("Cleo");
                c.join(&invite(&a));
                until(
                    [&mut a, &mut b, &mut c],
                    "Cleo is connected",
                    |[_, _, c]| is_connected(c),
                );
                c.follow(true);
                pass_time([&mut a, &mut b, &mut c]);
                assert!(!c.transport().playing, "she plays at {}", c.playhead());
            }
            Then::BenChoosesTogetherAgain => {
                b.follow(false);
                pass_time([&mut a, &mut b]);
                b.follow(true);
            }
            Then::BenRecords => {
                b.record().unwrap();
                pass_time([&mut a, &mut b]);
                b.record().unwrap();
            }
            Then::BenJumps => b.seek(8 * BAR),
            Then::AnnaJumps => {
                here = 8 * BAR;
                a.seek(here);
            }
        }
        match then {
            Then::BenChoosesTogetherAgain | Then::BenRecords => {
                play_together(&mut a, &mut b, 0, 8 * BAR);
            }
            _ => {
                pass_time([&mut a, &mut b]);
                assert!(!b.transport().playing, "{then:?}");
            }
        }
        let place = here as f64..(here + 8 * BAR) as f64;
        assert!(a.transport().playing, "{then:?}");
        assert!(place.contains(&a.playhead()), "{then:?}: {}", a.playhead());
    }
}

/// Anna's song is on a server in the internet.
struct FarAway {
    a: Rig,
    /// Of everybody else.
    line: Relay,
    her_line: Relay,
    _server: moss_sharing::Server,
    // Last, when nobody writes into it any more.
    _folder: TempFolder,
}

const HOUR: Duration = Duration::from_secs(3600);

impl FarAway {
    /// The clock of the server is `ahead`. Whoever has just connected does not know that yet.
    fn new(ahead: Duration) -> Self {
        Self::over(|address| {
            let line = || Relay::with_fast_clock(address, ahead);
            (line(), line())
        })
    }

    fn delayed(guest: Duration, anna: Duration) -> Self {
        Self::over(|address| {
            (
                Relay::delayed(address, guest),
                Relay::delayed(address, anna),
            )
        })
    }

    fn over(lines: impl FnOnce(std::net::SocketAddr) -> (Relay, Relay)) -> Self {
        support::GOES_ON.set(moss_sharing::test_relay::pass);
        let folder = TempFolder::new("far-away");
        let server = moss_sharing::Server::start(folder.path(), 0).unwrap();
        let (line, her_line) = lines(server.address());
        let mut a = Rig::new("Anna");
        a.profile.set_tls_options(her_line.options());
        let address = her_line.address().to_string();
        a.profile.set_server(&address, "").unwrap();
        a.share().unwrap();
        a.until("shared", |a| is_connected(a) && a.sharing().unsent == 0);
        Self {
            a,
            line,
            her_line,
            _server: server,
            _folder: folder,
        }
    }

    fn person(&self, name: &str) -> Rig {
        let rig = Rig::without_project(name);
        rig.profile.set_tls_options(self.line.options());
        rig
    }

    /// Ben has Together on, and loses the line.
    fn ben_is_cut_off(&mut self) -> Rig {
        let mut b = self.person("Ben");
        b.join(&invite(&self.a));
        agree(&mut self.a, &mut b);
        b.follow(true);
        until([&mut self.a, &mut b], "both are in", |[a, _]| is_in(a));
        self.line.cut(true);
        until([&mut self.a, &mut b], "Ben notices", |[_, b]| is_offline(b));
        b
    }

    /// Ben, or Cleo, who has never been here.
    fn ben_or_cleo(&mut self, is_ben: bool) -> Rig {
        match is_ben {
            true => self.ben_is_cut_off(),
            false => self.person("Cleo"),
        }
    }

    /// Anna plays in the room from bar 41 on, until that is no new command any more.
    fn anna_plays(&mut self) {
        self.a.follow(true);
        self.a.play_from(40 * BAR);
        let is_old = |a: &Session| a.playhead() > 40.8 * BAR as f64;
        self.a.until("Anna plays", is_old);
    }

    /// Anna plays on alone. The server knows that when somebody else has seen it there.
    fn anna_leaves(&mut self) {
        self.a.follow(false);
        let mut dora = Rig::without_project("Dora");
        dora.profile.set_tls_options(self.her_line.options());
        dora.join(&invite(&self.a));
        let is_alone = |seen_by: &Rig, name| {
            let people = seen_by.people();
            (people.iter()).any(|it| it.name == name && it.is_online && !it.is_following)
        };
        until([&mut self.a, &mut dora], "Anna is alone", |[_, dora]| {
            is_alone(dora, "Anna")
        });
        // Anna may have brought her in before that.
        dora.follow(false);
        until([&mut self.a, &mut dora], "Dora, too", |[a, _]| {
            is_alone(a, "Dora")
        });
    }

    /// Whoever is on the way arrives, and what the server says waits from here on.
    fn arrives(&mut self, rig: &mut Rig, held: Held) {
        self.line.hold(Some(held));
        self.line.cut(false);
        if !rig.is_open() {
            rig.join(&invite(&self.a));
        }
        until([&mut self.a, rig], "connected", |[_, rig]| {
            is_connected(rig)
        });
    }

    /// Then what is `held` waits, and what was before that arrives.
    fn holds(&mut self, rig: &mut Rig, held: Option<Held>) {
        self.line.hold(held);
        pass_time([&mut self.a, rig]);
    }
}

#[test]
fn a_listener_starts_in_step_even_when_the_first_clock_answer_is_late() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    timing::check(|| {
        let mut in_step = true;
        for one_way in [0, 20, 50, 100, 200] {
            for hold in [false, true] {
                in_step &= hear_at_start(Duration::from_millis(one_way), hold);
            }
        }
        in_step
    });
}

fn hear_at_start(latency: Duration, hold: bool) -> bool {
    let mut far = FarAway::delayed(latency, Duration::ZERO);
    let track = far
        .a
        .edit(|editor| editor.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let synth = far.a.insert_instrument(track, Instrument::Synth).unwrap();
    // The note should sound as soon as Ben starts in the middle of it.
    far.a.turn_knobs(synth, &[(2006, Some(0.0))]).unwrap();
    far.a
        .edit(|editor| {
            let clip = editor.add_midi_clip(track, 0, 64 * BAR, "Note")?;
            let source = editor.project().clip(clip).unwrap().source;
            let note = NewNote {
                hold: Default::default(),
                start: 0,
                length: 64 * BAR,
                key: 69,
                velocity: 100,
            };
            editor.add_notes(source, &[note])
        })
        .unwrap();
    let mut b = far.person("Ben");
    b.join(&invite(&far.a));
    agree(&mut far.a, &mut b);
    until([&mut far.a, &mut b], "both have the Synth", |rigs| {
        rigs.iter()
            .all(|rig| rig.slot_state(synth).status == SlotStatus::Ready)
    });
    far.line.cut(true);
    until([&mut far.a, &mut b], "Ben is offline", |[_, b]| {
        is_offline(b)
    });
    far.a.until("Anna knows the time of the server", |_| {
        moss_sharing::test_relay::clock_error().is_some_and(|it| it < Duration::from_millis(5))
    });
    far.anna_plays();
    far.a.until("Anna hears the song", |a| {
        a.take_meters().levels.iter().any(|&level| level > 0.01)
    });
    b.follow(true);
    if hold {
        far.line.hold(Some(Held::Pong));
    }

    let start = Instant::now();
    far.line.cut(false);
    if hold {
        until([&mut far.a, &mut b], "the first Pong is held", |_| {
            far.line.has_reached_hold()
        });
        let held_since = Instant::now();
        until([&mut far.a, &mut b], "the first Pong is late", |[_, b]| {
            assert!(!b.transport().playing);
            held_since.elapsed() >= Duration::from_millis(160)
        });
        far.line.hold(None);
    }
    until([&mut far.a, &mut b], "Ben hears the song", |[_, b]| {
        b.take_meters().levels.iter().any(|&level| level > 0.01)
    });
    assert_eq!(b.follow_state().leader, Some(far.a.editor().me()));
    let elapsed = start.elapsed();
    // The meters detect onset regardless of phase. The playheads give the musical positions.
    let apart = distance(&[&mut far.a, &mut b]);
    eprintln!(
        "one way {latency:?}, held first answer {hold}: audio detected at {elapsed:?}, {apart:.1} ms apart"
    );
    apart < 50.0
}

/// The server repeats its last command to whoever connects, and then says who is there and what
/// time it is.
#[test]
fn an_old_play_that_comes_late_starts_nobody() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let mut wrong = Vec::new();
    for is_back in [false, true] {
        let mut far = FarAway::new(HOUR);
        let mut rig = far.ben_or_cleo(is_back);
        far.anna_plays();
        far.anna_leaves();
        far.arrives(&mut rig, Held::Room);
        rig.follow(true);
        for held in [Some(Held::People), Some(Held::Pong), None] {
            far.holds(&mut rig, held);
            if rig.transport().playing || rig.playhead() != 0.0 || rig.follow_state().waits {
                wrong.push((is_back, held, rig.playhead()));
            }
        }
        assert!(far.a.transport().playing && is_in(&rig));
    }
    assert_eq!(wrong, [], "they play, though nobody does in Together");
}

#[test]
fn who_comes_back_joins_who_plays_also_if_the_presence_is_late() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    for is_back in [false, true] {
        let mut far = FarAway::new(HOUR);
        let mut rig = far.ben_or_cleo(is_back);
        far.anna_plays();
        far.arrives(&mut rig, Held::Room);
        rig.follow(true);
        for held in [Some(Held::People), Some(Held::Pong), None] {
            far.holds(&mut rig, held);
            let state = rig.follow_state();
            assert!(state.is_following && !state.waits, "for no other start");
        }
        play_together(&mut far.a, &mut rig, 40 * BAR, 60 * BAR);
    }
}

#[test]
fn a_returning_listener_waits_for_the_clock_before_jumping_to_a_new_play() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let mut far = FarAway::new(Duration::ZERO);
    let mut b = far.person("Ben");
    b.join(&invite(&far.a));
    agree(&mut far.a, &mut b);
    far.a.follow(true);
    b.follow(true);
    b.play_from(40 * BAR);
    play_together(&mut far.a, &mut b, 40 * BAR, 60 * BAR);
    assert_eq!(b.follow_state().leader, Some(b.editor().me()));

    far.line.cut(true);
    until([&mut far.a, &mut b], "Ben is offline", |[_, b]| {
        is_offline(b)
    });
    let anna = far.a.editor().me();
    far.a.play_from(400 * BAR);
    far.a.until("Anna plays at the new place", |a| {
        a.follow_state().leader == Some(anna) && a.playhead() > 400.1 * BAR as f64
    });
    far.arrives(&mut b, Held::Pong);
    until([&mut far.a, &mut b], "Ben has the new command", |[_, b]| {
        b.follow_state().leader == Some(anna) && far.line.has_reached_hold()
    });
    let before = b.playhead();
    until([&mut far.a, &mut b], "Ben's playhead advances", |[_, b]| {
        b.playhead() != before
    });
    assert!(b.transport().playing && b.playhead() < (400 * BAR) as f64);

    far.line.hold(None);
    play_together(&mut far.a, &mut b, 400 * BAR, 420 * BAR);
}

/// Anna has lost the line, too, and is back later than the others.
#[test]
fn who_is_back_before_who_plays_joins_her_then() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    for delay in [Duration::ZERO, Duration::from_millis(100)] {
        for is_back in [false, true] {
            let mut far = FarAway::delayed(delay, delay);
            let mut rig = far.ben_or_cleo(is_back);
            far.anna_plays();
            far.her_line.cut(true);
            far.a.until("Anna notices", is_offline);
            far.arrives(&mut rig, Held::Room);
            rig.follow(true);
            far.line.hold(None);
            let anna = far.a.editor().me();
            until(
                [&mut far.a, &mut rig],
                "the last Play arrives without Anna",
                |[_, rig]| {
                    rig.follow_state().leader == Some(anna)
                        && rig
                            .people()
                            .iter()
                            .any(|person| person.id == anna && !person.is_online)
                },
            );
            assert!(!rig.transport().playing);
            far.her_line.cut(false);
            play_together(&mut far.a, &mut rig, 40 * BAR, 60 * BAR);
        }
    }
}

/// Ben plays on without a line and changes something there. That is his alone: when the line is back,
/// he goes where Anna is, and not she where he is.
#[test]
fn what_somebody_changes_without_a_line_takes_nobody_away() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Change {
        Cycle,
        CycleAndBack,
        Tempo,
    }
    const BEAT: f64 = TICKS_PER_QUARTER as f64;
    let mut wrong = Vec::new();
    for (change, ben_leads) in [
        (Change::Cycle, false),
        (Change::Cycle, true),
        (Change::CycleAndBack, false),
        (Change::Tempo, false),
        (Change::Tempo, true),
    ] {
        let case = format!("{change:?}, Ben leads: {ben_leads}");
        let mut far = FarAway::new(Duration::ZERO);
        let mut b = far.person("Ben");
        b.join(&invite(&far.a));
        agree(&mut far.a, &mut b);
        b.follow(true);
        until([&mut far.a, &mut b], "both are in", |[a, _]| is_in(a));
        match ben_leads {
            true => b.play_from(0),
            false => far.a.play_from(0),
        }
        play_together(&mut far.a, &mut b, 0, 40 * BAR);
        far.line.cut(true);
        until([&mut far.a, &mut b], "Ben notices", |[_, b]| is_offline(b));

        let here = b.playhead();
        if change == Change::Tempo {
            let next = (here / BAR as f64) as i64 + 1;
            b.edit(|e| e.add_tempo_point(next * BAR, Bpm::new(200.)))
                .unwrap();
            let far_behind = ((next + 2) * BAR) as f64;
            let moved = jumps_until([&mut far.a, &mut b], "Ben plays on", |[_, b]| {
                b.playhead() > far_behind
            })
            .into_iter();
            wrong.extend(moved.map(|it| format!("{case}, alone: {it:?}")));
        } else {
            // It ends in a beat, and then he is at its beginning.
            let end = (here / BEAT) as i64 + 2;
            let range = Some((0, end * TICKS_PER_QUARTER));
            b.set_cycle(range, true);
            until([&mut far.a, &mut b], "Ben is back at 0", |[_, b]| {
                b.playhead() < here - BEAT / 2.
            });
            b.set_cycle(range, change == Change::Cycle);
        }

        far.line.cut(false);
        let mut together_since = None;
        let moved = jumps_until([&mut far.a, &mut b], "he is back", |rigs| {
            let is_near = is_connected(rigs[1]) && distance(rigs) < 50.;
            let since = is_near.then(|| *together_since.get_or_insert_with(Instant::now));
            together_since = since;
            // Whoever does not lead takes the lead after 1.5 s.
            since.is_some_and(|it| it.elapsed() > Duration::from_millis(2500))
        });
        let hers = moved.into_iter().filter(|(nth, ..)| *nth == 0);
        wrong.extend(hers.map(|it| format!("{case}, back: {it:?}")));
        let cycles = [&far.a, &b].map(|rig| rig.transport().active_cycle());
        if cycles != [None, None] {
            wrong.push(format!("{case}: {cycles:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Ben changes the tempo without a line, looks into “Slow” and comes back. Leaving Main takes him out
/// of the room, but the others still have to get his tempo, and Together goes on in it.
#[test]
fn a_tempo_without_a_line_holds_after_a_visit_in_another_alternative() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let mut wrong = Vec::new();
    for comes_back_in_slow in [false, true] {
        let mut far = FarAway::new(Duration::ZERO);
        let slow = far.a.new_alternative("Slow").unwrap();
        far.a.open_alternative(ChangeId::MAIN).unwrap();
        let mut b = far.person("Ben");
        b.join(&invite(&far.a));
        agree(&mut far.a, &mut b);
        b.follow(true);
        until([&mut far.a, &mut b], "both are in", |[a, _]| is_in(a));
        far.a.play_from(0);
        play_together(&mut far.a, &mut b, 0, 40 * BAR);
        far.line.cut(true);
        until([&mut far.a, &mut b], "Ben notices", |[_, b]| is_offline(b));
        let next = (b.playhead() / BAR as f64) as i64 + 1;
        b.edit(|e| e.add_tempo_point(next * BAR, Bpm::new(200.)))
            .unwrap();
        b.tick();

        b.open_alternative(slow).unwrap();
        assert!(!is_in(&b) && b.transport().playing);
        if comes_back_in_slow {
            far.line.cut(false);
            until([&mut far.a, &mut b], "Anna has his tempo", |[a, b]| {
                is_connected(b) && b.sharing().unsent == 0 && a.editor().seen() == b.editor().seen()
            });
        }
        b.open_alternative(ChangeId::MAIN).unwrap();
        far.line.cut(false);
        agree(&mut far.a, &mut b);
        assert!(!is_in(&b) && b.transport().playing);
        assert!(far.a.project().tempo() == b.project().tempo());

        b.follow(true);
        let mut together_since = None;
        let moved = jumps_until([&mut far.a, &mut b], "they play together", |rigs| {
            let is_near = is_in(rigs[1]) && distance(rigs) < 50.;
            let since = is_near.then(|| *together_since.get_or_insert_with(Instant::now));
            together_since = since;
            since.is_some_and(|it| it.elapsed() > Duration::from_millis(2500))
        });
        let hers = moved.into_iter().filter(|(nth, ..)| *nth == 0);
        wrong.extend(hers.map(|it| format!("in “Slow”: {comes_back_in_slow}: {it:?}")));
    }
    assert!(wrong.is_empty(), "Anna jumps: {wrong:#?}");
}

/// Anna has pressed Play again without a line, and nobody can know where. She says that she plays
/// in Together, but the last command of the room is not what she plays.
#[test]
fn nobody_starts_where_nobody_is() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let mut wrong = Vec::new();
    for is_back in [false, true] {
        for is_first in [false, true] {
            let mut far = FarAway::new(Duration::ZERO);
            let mut rig = far.ben_or_cleo(is_back);
            far.anna_plays();
            far.her_line.cut(true);
            far.a.until("Anna notices", is_offline);
            far.a.play_from(4 * BAR);
            if is_first {
                far.arrives(&mut rig, Held::Room);
                rig.follow(true);
                far.holds(&mut rig, None);
            }
            far.her_line.cut(false);
            far.a.until("Anna is back", is_connected);
            if !is_first {
                far.arrives(&mut rig, Held::Room);
                rig.follow(true);
                far.holds(&mut rig, None);
            }
            until([&mut far.a, &mut rig], "she is seen", |[_, rig]| {
                person(rig, "Anna").is_playing
            });
            pass_time([&mut far.a, &mut rig]);
            assert!((4..8).contains(&(far.a.playhead() as i64 / BAR)));
            if rig.transport().playing || !rig.follow_state().waits {
                wrong.push((is_back, is_first, rig.playhead()));
            }
        }
    }
    assert_eq!(wrong, [], "they play alone");
}

/// Anna has pressed Stop without a line. When she is back, her window is busy and says nothing.
#[test]
fn nobody_follows_who_has_stopped_without_a_line() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let mut far = FarAway::new(Duration::ZERO);
    let mut b = far.ben_is_cut_off();
    far.anna_plays();
    far.her_line.cut(true);
    far.a.until("Anna notices", is_offline);
    far.a.stop();
    pass_time([&mut far.a]);
    far.her_line.cut(false);
    far.line.cut(false);
    b.until("both are back", |b| {
        is_connected(b) && person(b, "Anna").is_online
    });
    pass_time([&mut b]);
    assert!(!person(&b, "Anna").is_playing && !b.transport().playing);
}

/// The computer of Ben has slept, and its clock with it. What the server said about the time
/// before that is wrong now, and an old command would look new.
#[test]
fn who_comes_back_from_a_sleep_asks_what_time_it_is() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let mut far = FarAway::new(HOUR);
    far.line.set_clock(Duration::ZERO);
    let mut b = far.ben_is_cut_off();
    far.anna_plays();
    far.anna_leaves();
    far.line.set_clock(HOUR);
    far.arrives(&mut b, Held::Pong);
    for held in [Some(Held::Pong), None] {
        far.holds(&mut b, held);
        assert!(
            !b.transport().playing,
            "{held:?}: he is at {}",
            b.playhead()
        );
    }
}

/// Ben has recorded without a line and plays on, and is back. An old command would look new to
/// him until he knows what time it is.
#[test]
fn who_plays_on_after_a_recording_does_not_jump_to_an_old_play() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let mut far = FarAway::new(HOUR);
    let mut b = far.person("Ben");
    b.join(&invite(&far.a));
    let (track, _) = b.add_instrument("Keys");
    agree(&mut far.a, &mut b);
    b.close();
    far.anna_plays();
    far.anna_leaves();
    far.line.cut(true);
    b.open();
    let preferences = Preferences {
        count_in_bars: 0,
        ..b.preferences().clone()
    };
    b.set_preferences(preferences).unwrap();
    b.select_track(Some(track));
    b.follow(true);
    for _ in 0..2 {
        let start = b.playhead();
        b.record().unwrap();
        b.until("he plays", |b| b.playhead() > start + 0.1 * BAR as f64);
    }
    assert!(!b.transport().recording && b.follow_state().comes_back);
    far.arrives(&mut b, Held::Pong);
    for held in [Some(Held::Pong), None] {
        far.holds(&mut b, held);
        assert!(
            b.playhead() < (20 * BAR) as f64,
            "{held:?}: {}",
            b.playhead()
        );
    }
    assert!(b.transport().playing);
}

/// The line stands still for a while, but does not break. This is no old command that is repeated.
#[test]
fn a_play_that_takes_two_seconds_to_arrive_is_followed() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    for delay in [Duration::ZERO, Duration::from_millis(100)] {
        let mut far = FarAway::delayed(delay, delay);
        let mut b = far.person("Ben");
        far.arrives(&mut b, Held::Room);
        far.a.follow(true);
        until([&mut far.a, &mut b], "Ben is in", |[_, b]| is_in(b));
        far.a.play_from(40 * BAR);
        until([&mut far.a, &mut b], "Anna's Play is held", |_| {
            far.line.has_reached_hold()
        });
        let start = Instant::now();
        until(
            [&mut far.a, &mut b],
            "Play is two seconds late",
            |[_, b]| {
                assert!(!b.transport().playing);
                start.elapsed() > Duration::from_secs(2)
            },
        );
        assert!(far.a.transport().playing);
        far.line.hold(None);
        play_together(&mut far.a, &mut b, 40 * BAR, 60 * BAR);
    }
}

/// She presses the button when the command is there, but not yet who plays it.
#[test]
fn who_chooses_together_a_moment_too_early_joins_who_plays() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let mut wrong = Vec::new();
    for (has_played, is_playing) in [(false, false), (false, true), (true, false)] {
        let mut far = FarAway::new(Duration::ZERO);
        let mut c = far.person("Cleo");
        if has_played {
            // She knows the command from before, too.
            c.join(&invite(&far.a));
            agree(&mut far.a, &mut c);
        }
        far.a.follow(true);
        far.a.play_from(40 * BAR);
        if has_played {
            play_together(&mut far.a, &mut c, 40 * BAR, 60 * BAR);
            c.follow(false);
            c.stop();
            far.line.cut(true);
            until([&mut far.a, &mut c], "Cleo notices", |[_, c]| is_offline(c));
        }
        far.a
            .until("no new command", |a| a.playhead() > 40.8 * BAR as f64);
        far.arrives(&mut c, Held::People);
        far.holds(&mut c, Some(Held::People));
        if is_playing {
            c.play_from(0);
        }
        c.follow(true);
        for held in [Some(Held::Pong), None] {
            far.holds(&mut c, held);
        }
        pass_time([&mut far.a, &mut c]);
        let places = [&far.a, &c].map(|rig| (rig.playhead() / BAR as f64) as i64);
        if !c.transport().playing || places.iter().any(|bar| !(40..60).contains(bar)) {
            wrong.push((has_played, is_playing, places));
        }
    }
    assert_eq!(wrong, []);
}

/// Until then, the choice between the two halves is still hers.
#[test]
fn who_plays_on_after_a_recording_is_in_the_room_when_she_stops() {
    let plays_on = |a: &Rig| a.transport().playing && !is_in(a) && a.follow_state().comes_back;
    let (mut a, mut b) = anna_plays_on_alone(false);
    assert!(plays_on(&a));
    // Another recording changes nothing.
    a.record().unwrap();
    pass_time([&mut a, &mut b]);
    a.record().unwrap();
    pass_time([&mut a, &mut b]);
    assert!(plays_on(&a) && !b.transport().playing);
    a.stop();
    pass_time([&mut a, &mut b]);
    assert!(is_in(&a) && !a.follow_state().comes_back);
    assert_eq!(b.playhead(), 0., "her Stop was for herself");
    b.play_from(30 * BAR);
    play_together(&mut a, &mut b, 30 * BAR, 32 * BAR);

    // With Together, Ben hears her.
    let (mut a, mut b) = anna_plays_on_alone(false);
    a.follow(true);
    play_together(&mut a, &mut b, 0, 8 * BAR);
    assert!(!a.follow_state().comes_back);

    // With Alone, she stays out.
    let (mut a, mut b) = anna_plays_on_alone(false);
    a.follow(false);
    assert!(!a.follow_state().comes_back);
    b.play_from(30 * BAR);
    pass_time([&mut a, &mut b]);
    a.stop();
    pass_time([&mut a, &mut b]);
    assert!(!is_in(&a) && !a.transport().playing && b.transport().playing);
}

/// Play Together was switched on by somebody else while she recorded.
#[test]
fn after_a_recording_it_is_not_too_late() {
    let (mut a, mut b) = together();
    let (track, _) = a.add_instrument("Keys");
    agree(&mut a, &mut b);
    a.select_track(Some(track));
    a.record().unwrap();
    b.follow(true);
    until([&mut a, &mut b], "Anna sees it", |[a, _]| {
        person(a, "Ben").is_following
    });
    assert!(a.transport().recording && !a.follow_state().is_following);
    assert_eq!(callers(&a), [], "she is not in yet");
    a.cancel_recording();
    a.until("Anna is there too", |a| a.follow_state().is_following);
    assert_eq!(callers(&a), [b.editor().me()]);
    b.play_from(BAR);
    play_together(&mut a, &mut b, BAR, 2 * BAR);
    assert_eq!(callers(&a), [b.editor().me()]);
}

#[test]
fn a_choice_during_a_recording_counts_afterwards() {
    let (mut a, mut b) = together();
    let ben = b.editor().me();
    let (track, _) = a.add_instrument("Keys");
    agree(&mut a, &mut b);
    a.select_track(Some(track));
    let press = |a: &mut Rig, b: &mut Rig| {
        // Otherwise a press of hers that he hears only now could bring him in instead.
        until([&mut *a, &mut *b], "Ben sees her recording", |[_, b]| {
            person(b, "Anna").recording.is_some()
        });
        b.follow(false);
        until([&mut *a, &mut *b], "Anna sees him leave", |[a, _]| {
            !person(a, "Ben").is_following
        });
        b.follow(true);
        until([a, b], "Anna has heard of his press", |[a, _]| {
            person(a, "Ben").is_following
        });
    };
    let choose = |a: &mut Rig, on| {
        a.follow(on);
        assert!(a.tick().sharing, "the window has to show it");
        assert_eq!(a.follow_state().comes_back, on);
    };
    a.follow(true);
    until([&mut a, &mut b], "Ben is in", |[_, b]| is_in(b));

    // She was in before, so nobody brings her in.
    a.record().unwrap();
    assert!(!is_in(&a) && a.follow_state().comes_back);
    press(&mut a, &mut b);
    a.cancel_recording();
    a.tick();
    assert!(is_in(&a) && !a.follow_state().comes_back);
    assert_eq!(callers(&a), []);

    // She chooses Alone and is out afterwards, unless Ben presses once more.
    for is_called in [false, true] {
        a.follow(true);
        a.record().unwrap();
        choose(&mut a, false);
        if is_called {
            press(&mut a, &mut b);
        }
        assert_eq!(a.follow_state().comes_back, is_called);
        a.cancel_recording();
        pass_time([&mut a, &mut b]);
        assert_eq!(is_in(&a), is_called);
        assert_eq!(callers(&a), vec![ben; usize::from(is_called)]);
    }

    // Her own choice is the last word.
    for on in [true, false] {
        a.follow(false);
        a.record().unwrap();
        press(&mut a, &mut b);
        assert!(a.follow_state().comes_back);
        choose(&mut a, !on);
        choose(&mut a, on);
        a.cancel_recording();
        pass_time([&mut a, &mut b]);
        assert_eq!(is_in(&a), on);
    }
    assert_eq!(callers(&a), [ben]);
}

/// Otherwise Cleo hears that it was Anna, who has only been brought in herself.
#[test]
fn who_chooses_alone_during_a_recording_calls_nobody_any_more() {
    let (mut a, mut b) = together();
    let (track, _) = a.add_instrument("Keys");
    agree(&mut a, &mut b);
    a.select_track(Some(track));
    a.follow(true);
    until([&mut a, &mut b], "Ben is in", |[_, b]| is_in(b));
    a.record().unwrap();
    a.follow(false);
    a.cancel_recording();
    b.follow(false);
    pass_time([&mut a, &mut b]);
    b.follow(true);
    until([&mut a, &mut b], "Anna is in", |[a, b]| {
        is_in(a) && person(b, "Anna").is_following
    });

    let mut c = Rig::without_project("Cleo");
    c.join(&invite(&a));
    until([&mut a, &mut b, &mut c], "Cleo is in", |[_, _, c]| is_in(c));
    assert_eq!(callers(&c), [b.editor().me()]);
}

#[test]
fn without_a_connection_everybody_plays_alone() {
    let (mut a, mut b) = together();
    a.follow(true);
    b.follow(true);
    a.play_from(0);
    play_together(&mut a, &mut b, 0, 4 * BAR);
    a.close();
    b.until("Ben notices", is_offline);
    assert!(b.transport().playing, "nobody has stopped it");
    b.stop();
    b.play_from(4 * BAR);
    assert!(b.transport().playing, "nothing to wait for");
    b.stop();

    // Nothing of this comes late.
    a.open();
    a.follow(true);
    agree(&mut a, &mut b);
    a.play_for(Duration::from_millis(100));
    assert!(!a.transport().playing && !b.transport().playing);
    assert!(b.follow_state().is_following);
    b.play_from(BAR);
    play_together(&mut a, &mut b, BAR, 4 * BAR);
}

#[test]
fn a_foreign_relay_needs_permission_before_connecting() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let folder = TempFolder::new("permission");
    let server = moss_sharing::Server::start(folder.path(), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    let mut a = Rig::new("Anna");
    let b = Rig::without_project("Ben");
    a.profile.set_tls_options(relay.options());
    b.profile.set_tls_options(relay.options());
    a.profile
        .set_server(&relay.address().to_string(), "")
        .unwrap();
    a.share().unwrap();
    a.close();
    let (mut foreign, _) = Session::open(&a.song(), b.setup()).unwrap();
    assert_eq!(foreign.sharing().status, SharingStatus::NotShared);
    assert!(foreign.sharing().invite.is_none());
    assert_eq!(
        foreign.pending_connection(),
        Some(relay.address().to_string())
    );
    foreign.answer_connection(false).unwrap();
    foreign.close().unwrap();
    let (mut offline, _) = Session::open(&a.song(), b.setup()).unwrap();
    assert!(offline.pending_connection().is_none());
    assert_eq!(offline.sharing().status, SharingStatus::NotShared);
    offline.begin_share().unwrap();
    assert!(offline.sharing().invite.is_none());
    assert!(offline.pending_connection().is_some());
    offline.answer_connection(true).unwrap();
    assert_eq!(offline.sharing().status, SharingStatus::Connecting);
    offline.close().unwrap();
    let (allowed, _) = Session::open(&a.song(), b.setup()).unwrap();
    assert!(allowed.pending_connection().is_none());
    assert_eq!(allowed.sharing().status, SharingStatus::Connecting);
    allowed.close().unwrap();
    a.open();
    a.stop_sharing().unwrap();
    a.close();
    // The former invitation came from the project folder too.
    let c = Rig::without_project("Cleo");
    c.profile.set_tls_options(relay.options());
    let (mut retired, _) = Session::open(&a.song(), c.setup()).unwrap();
    assert!(retired.pending_connection().is_none());
    assert!(retired.share().is_err());
    assert!(retired.sharing().invite.is_none());
    assert_eq!(
        retired.pending_connection(),
        Some(relay.address().to_string())
    );
}

#[test]
fn a_link_among_the_recordings_is_skipped_and_reported() {
    let mut rig = Rig::new("Anna");
    let file = add_file(&mut rig, 32, 16);
    let path = path_of(&rig, file).unwrap();
    let private = rig.folder().join("private");
    fs::rename(&path, &private).unwrap();
    if !links::symlink(&private, &path) {
        return;
    }
    rig.share().unwrap();
    until([&mut rig], "notice about the skipped link", |[rig]| {
        rig.notices().concat().contains("symbolic link")
    });
    let copy = rig.folder().join("Copy.moss");
    assert!(
        rig.save_as(&copy)
            .unwrap_err()
            .to_string()
            .contains("symbolic link")
    );
    assert!(!copy.exists());
}

#[test]
fn a_linked_media_folder_is_refused_before_opening_the_store() {
    let mut rig = Rig::new("Anna");
    rig.close();
    let folder = rig.song().join("files");
    fs::remove_dir(&folder).unwrap();
    if !links::symlink(rig.folder(), &folder) {
        return;
    }
    let error = Session::open(&rig.song(), rig.setup())
        .err()
        .expect("opened a link");
    assert!(error.to_string().contains("symbolic link"));
    // Windows has two kinds of links.
    match cfg!(windows) {
        true => fs::remove_dir(&folder).unwrap(),
        false => fs::remove_file(&folder).unwrap(),
    }
    links::symlink(&rig.folder().join("absent"), &folder);
    let error = Session::open(&rig.song(), rig.setup())
        .err()
        .expect("opened a broken link");
    assert!(error.to_string().contains("symbolic link"), "{error}");
}

#[test]
fn a_fresh_join_of_a_full_history_gets_every_change_and_recording() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let folder = TempFolder::new("full-history");
    let server = moss_sharing::Server::start(folder.path(), 0).unwrap();
    let address = server.address();
    let relay = moss_sharing::test_relay::Relay::start(address, false);
    let mut a = Rig::new("Anna");
    a.profile.set_tls_options(relay.options());
    a.profile
        .set_server(&relay.address().to_string(), "")
        .unwrap();
    let first = record(&mut a, 1, 1024);
    for i in 0..150 {
        add_track(&mut a, &format!("Track {i}"));
    }
    let last = record(&mut a, 2, 4096);
    a.share().unwrap();
    let link = invite(&a);
    let project = fs::read_dir(folder.path())
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.is_dir())
        .unwrap();
    a.until("all edits and both recordings uploaded", |s| {
        s.sharing().unsent == 0
            && fs::read_dir(&project)
                .unwrap()
                .flatten()
                .filter(|f| f.file_name().len() == 64)
                .count()
                == 2
    });
    let seen = a.editor().seen();
    let tracks = track_names(&a);
    a.close();
    drop(server);

    let limit = |changes| {
        moss_sharing::Server::start_with_change_limit(folder.path(), address, changes).unwrap()
    };
    let limited = limit(1);
    let mut b = Rig::without_project("Ben");
    b.profile.set_tls_options(relay.options());
    b.join(&link);
    until(
        [&mut b],
        "history and both recordings despite refused introduction",
        |[b]| {
            assert!(
                !matches!(b.sharing().status, SharingStatus::Refused(_)),
                "refusing Introduce stopped replay at {} of {seen}",
                b.editor().seen()
            );
            b.editor().seen() == seen
                && path_of(b, first).is_some()
                && path_of(b, last).is_some()
                && b.notices().concat().contains("reached its change limit")
        },
    );
    assert_eq!(track_names(&b), tracks);
    assert_same_file(&a, &b, first);
    assert_same_file(&a, &b, last);
    assert_eq!(b.sharing().unsent, 1);
    add_track(&mut b, "Mine");
    b.tick();
    assert_eq!(b.sharing().unsent, 2);
    assert_eq!(b.editor().unsent().count(), 2);
    assert!(is_connected(&b));
    assert_eq!(
        b.notices()
            .concat()
            .matches("reached its change limit")
            .count(),
        1
    );

    drop(limited);
    let _raised = limit(seen + 2);
    b.until("both kept changes sent after reconnect", |s| {
        is_connected(s) && s.sharing().unsent == 0 && s.editor().seen() == seen + 2
    });
    a.open();
    agree(&mut a, &mut b);
}

#[test]
fn downloaded_media_needs_confirmation_after_reopening_offline() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let folder = TempFolder::new("offline");
    let server = moss_sharing::Server::start(folder.path(), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    let mut owner = Rig::new("Anna");
    owner.profile.set_tls_options(relay.options());
    owner
        .profile
        .set_server(&relay.address().to_string(), "")
        .unwrap();
    let take = record(&mut owner, 1, 1024);
    owner.share().unwrap();
    owner.until("sent", |s| {
        s.sharing().unsent == 0 && s.sharing().uploads == Some(0)
    });

    let mut guest = Rig::without_project("Ben");
    guest.profile.set_tls_options(relay.options());
    guest.join(&invite(&owner));
    until([&mut guest], "downloaded", |[s]| path_of(s, take).is_some());
    guest.close();
    let mut untrusted = relay.options();
    untrusted.extra_root_pem = None;
    guest.profile.set_tls_options(untrusted);
    guest.open();
    guest.until("refused", |s| {
        matches!(s.sharing().status, SharingStatus::Refused(_))
    });
    guest.until("checked locally", |s| s.sharing().uploads.is_some());
    assert_eq!(guest.sharing().uploads, Some(1));
    add_file(&mut guest, 2, 1024);
    guest.save().unwrap();
    guest.tick();
    guest.until("new recording counted", |s| s.sharing().uploads == Some(2));
    guest.profile.set_tls_options(relay.options());
    guest.begin_share().unwrap();
    guest.until("retry", |s| {
        is_connected(s) && s.sharing().uploads == Some(0)
    });
}

#[test]
fn a_full_project_reports_the_upload_refusal_and_stays_connected() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let folder = TempFolder::new("project-limit");
    let server = moss_sharing::Server::start_with_project_limit(
        folder.path(),
        0,
        None,
        1_000_000,
        0,
        16_384,
    )
    .unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    let mut rig = Rig::new("Anna");
    rig.profile.set_tls_options(relay.options());
    rig.profile
        .set_server(&relay.address().to_string(), "")
        .unwrap();
    // The history fits, but the 32 KiB recording exceeds only the project limit.
    let file = add_file(&mut rig, 32, 4096);
    rig.share().unwrap();
    until([&mut rig], "upload refusal", |[rig]| {
        !rig.notices().is_empty()
    });
    let notice = rig.notices().concat();
    assert!(notice.contains("A file could not be sent"), "{notice}");
    assert!(
        notice.contains("This project has reached its space on the sharing server"),
        "{notice}"
    );
    assert!(is_connected(&rig));
    assert_eq!(rig.sharing().uploads, Some(0));
    assert!(notice.contains(&file.to_string()));
    rig.open();
    rig.until("first count after reopening", |s| {
        s.sharing().uploads.is_some()
    });
    assert_eq!(rig.sharing().uploads, Some(1));
    rig.until("refused again", |s| s.sharing().uploads == Some(0));
    assert!(!rig.sharing().upload_errors.is_empty());
}

/// The disk of the server refuses one file. All else goes on, and the file comes later.
#[test]
fn a_file_that_the_server_cannot_keep_costs_neither_edits_nor_other_files() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let folder = TempFolder::new("relay");
    let server = moss_sharing::Server::start(folder.path(), 0).unwrap();
    let relay = Relay::start(server.address(), false);
    let mut a = Rig::new("Anna");
    let mut b = Rig::without_project("Ben");
    a.profile.set_tls_options(relay.options());
    b.profile.set_tls_options(relay.options());
    let address = relay.address().to_string();
    a.profile.set_server(&address, "").unwrap();
    a.share().unwrap();
    b.join(&invite(&a));
    agree(&mut a, &mut b);
    let project = fs::read_dir(folder.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.is_dir())
        .unwrap();
    let [good, bad] = [1, 2].map(|seed| add_file(&mut a, seed, 5_000));
    // Nothing can be written there, also not by root.
    let in_its_way = project.join(format!("{bad}.part"));
    fs::create_dir(&in_its_way).unwrap();
    add_region(&mut a, bad, 5_000);
    until([&mut a, &mut b], "the refusal", |[a, _]| {
        !a.sharing().upload_errors.is_empty()
    });
    add_region(&mut a, good, 5_000);
    agree(&mut a, &mut b);
    until([&mut a, &mut b], "the other file", |[_, b]| {
        path_of(b, good).is_some()
    });
    assert_same_file(&a, &b, good);
    assert_eq!(path_of(&b, bad), None);
    assert_eq!(b.files_on_their_way(), 1);
    assert!(is_connected(&a) && is_connected(&b));

    fs::remove_dir(in_its_way).unwrap();
    a.begin_share().unwrap();
    until([&mut a, &mut b], "the file after all", |[_, b]| {
        path_of(b, bad).is_some()
    });
    assert_same_file(&a, &b, bad);
    assert!(a.sharing().upload_errors.is_empty());
}

#[test]
fn shorter_server_history_while_a_recording_is_on_its_way() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let folder = TempFolder::new("relay");
    let server = moss_sharing::Server::start(folder.path(), 0).unwrap();
    let address = server.address();
    let relay = moss_sharing::test_relay::Relay::start(address, false);
    let mut a = Rig::new("Anna");
    let mut b = Rig::without_project("Ben");
    // Keep the file outside Anna's project until the server stops.
    let file = add_file(&mut a, 7, 50_000);
    let take = path_of(&a, file).unwrap();
    let pending = a.folder().join("pending.wav");
    fs::rename(&take, &pending).unwrap();

    a.profile.set_tls_options(relay.options());
    b.profile.set_tls_options(relay.options());
    a.profile
        .set_server(&relay.address().to_string(), "")
        .unwrap();
    a.share().unwrap();
    b.join(&invite(&a));
    agree(&mut a, &mut b);

    let project = fs::read_dir(folder.path())
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.is_dir())
        .unwrap();
    let changes = project.join("changes");
    let before = fs::metadata(&changes).unwrap().len();
    add_track(&mut b, "Bass");
    add_region(&mut a, file, 50_000);
    agree(&mut a, &mut b);
    assert_eq!(b.project().clips().len(), 1);
    assert_eq!(b.files_on_their_way(), 1);
    let edited = b.project().clone();

    drop(server);
    assert!(fs::metadata(&changes).unwrap().len() > before);
    fs::File::options()
        .write(true)
        .open(changes)
        .unwrap()
        .set_len(before)
        .unwrap();
    fs::rename(pending, take).unwrap();
    let _server = moss_sharing::Server::start(folder.path(), address).unwrap();
    until([&mut a, &mut b], "both are refused", |rigs| {
        rigs.iter()
            .all(|rig| matches!(rig.sharing().status, SharingStatus::Refused(_)))
    });
    assert!(!project.join(file.to_string()).exists());
    assert_eq!(path_of(&b, file), None);
    assert!(store(&a).verify(&moss_media_files::Hash(file.0)).unwrap());
    for rig in [&a, &b] {
        assert_eq!(rig.project(), &edited);
        let SharingStatus::Refused(reason) = &rig.sharing().status else {
            unreachable!()
        };
        let text = reason.to_lowercase();
        for word in ["is complete", "backup", "restore"] {
            assert!(!text.contains(word), "{reason}");
        }
        for word in ["missing", "compare", "recordings", "save as", "new project"] {
            assert!(text.contains(word), "{reason}");
        }
    }
}

#[test]
fn a_remote_server_keeps_the_project_when_anna_closes() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let folder = TempFolder::new("relay");
    let server = moss_sharing::Server::start_with_key(folder.path(), 0, Some([0x12; 32])).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    let mut a = Rig::new("Anna");
    let mut b = Rig::without_project("Ben");
    let address = relay.address().to_string();
    a.profile.set_tls_options(relay.options());
    b.profile.set_tls_options(relay.options());
    a.profile.set_server(&address, &"ab".repeat(32)).unwrap();
    let refusal = a.share().unwrap_err().to_string();
    assert_eq!(
        refusal,
        "This server needs its server key to share a new project. Enter it in Settings → Sharing."
    );
    assert!(a.sharing().invite.is_none());
    a.open();
    assert_eq!(a.sharing().status, SharingStatus::NotShared);
    a.profile.set_server(&address, &"12".repeat(32)).unwrap();
    add_track(&mut a, "Piano");
    a.begin_share().unwrap();
    assert!(a.sharing().invite.is_none());
    a.until("relay confirms creation", is_connected);
    let link = invite(&a);
    assert!(link.starts_with(&format!("moss+tls://{address}/")));
    a.save().unwrap();
    for key in ["12".repeat(32), "ab".repeat(32)] {
        assert!(!link.contains(&key));
        assert!(!a.notices().concat().contains(&key));
        assert!(!format!("{:?}", a.history()).contains(&key));
        for entry in fs::read_dir(a.song()).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                let bytes = fs::read(path).unwrap();
                assert!(!bytes.windows(key.len()).any(|part| part == key.as_bytes()));
                let raw = moss_sharing::parse_key(&key).unwrap();
                assert!(!bytes.windows(raw.len()).any(|part| part == raw));
            }
        }
    }
    assert!(!a.sharing().is_host);
    assert!(!a.profile.folder().join("server").exists());
    b.join(&link);
    agree(&mut a, &mut b);
    assert_eq!(track_names(&b), ["Piano"]);
    add_track(&mut b, "Bass");
    let take = record(&mut a, 1, 200_000);
    agree(&mut a, &mut b);
    until([&mut a, &mut b], "recording arrives", |[_, b]| {
        path_of(b, take).is_some()
    });
    assert_same_file(&a, &b, take);
    a.follow(true);
    b.follow(true);
    a.play_from(BAR);
    play_together(&mut a, &mut b, BAR, 2 * BAR);
    a.stop();
    a.profile.set_server("", "").unwrap();
    a.close();
    b.close();
    fs::remove_file(path_of(&b, take).unwrap()).unwrap();
    b.join(&link);
    b.until("Ben can fetch the recording without Anna", |s| {
        s.sharing().status == SharingStatus::Connected && s.jobs().is_empty()
    });
    until([&mut b], "download after rejoining", |[b]| {
        path_of(b, take).is_some()
    });
    assert_same_file(&a, &b, take);
    add_track(&mut b, "Guitar");
    b.until("the relay has Ben’s edit", |s| s.sharing().unsent == 0);
    a.open();
    agree(&mut a, &mut b);
    assert_eq!(track_names(&a), ["Bass", "Guitar", "Piano", "Voice"]);
    assert_eq!(invite(&a), link);
    a.stop_sharing().unwrap();
    a.share().unwrap();
    assert_eq!(invite(&a), link);
    assert!(!a.sharing().is_host);
}

/// By how much the last edit is later than the server's clock says now, in milliseconds. That
/// clock is `late`.
fn ahead_of_server(rig: &Rig, late: Duration) -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap() - late;
    let edit = rig.history().last().unwrap().unix_ms;
    edit as i64 - now.as_millis() as i64
}

/// Both Macs are three seconds fast. Ben stays connected. Anna quits Moss, starts it again
/// without a network, and is the first who gives the track a name.
#[test]
fn a_fast_mac_has_the_time_of_the_server_after_an_offline_restart() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    const FAST: Duration = Duration::from_secs(3);
    let in_time = |rig: &Rig, edit: &str| {
        let ahead = ahead_of_server(rig, FAST);
        assert!(ahead.abs() < 1_500, "{edit}: {ahead} ms ahead");
    };
    let folder = TempFolder::new("fast");
    let server = moss_sharing::Server::start(folder.path(), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::with_late_clock(server.address(), FAST);
    let mut a = Rig::new("Anna");
    let mut b = Rig::without_project("Ben");
    a.profile.set_tls_options(relay.options());
    b.profile.set_tls_options(relay.options());
    a.profile
        .set_server(&relay.address().to_string(), "")
        .unwrap();
    let track = add_track(&mut a, "Voice");
    a.share().unwrap();
    a.until("shared", |a| is_connected(a) && a.sharing().unsent == 0);
    b.join(&invite(&a));
    agree(&mut a, &mut b);
    // No edit is dated before one that its author knew. Those from before the first
    // connection are three seconds ahead.
    let start = Instant::now();
    until([&mut a, &mut b], "the server is as late as that", |_| {
        start.elapsed() > FAST
    });
    a.edit(|editor| editor.rename_track(track, "Online"))
        .unwrap();
    in_time(&a, "Anna online");
    agree(&mut a, &mut b);

    a.close();
    let nobody = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut away = relay.options();
    away.resolve.as_mut().unwrap().1 = nobody.local_addr().unwrap();
    drop(nobody);
    // Opening the project tells the others the new name. That is an edit, too.
    a.profile.set_me("Anna Lee", None).unwrap();
    a.restart();
    a.profile.set_tls_options(away);
    a.open();
    a.until("Anna is offline", is_offline);
    a.edit(|editor| editor.rename_track(track, "Anna’s"))
        .unwrap();
    in_time(&a, "Anna offline");
    thread::sleep(Duration::from_secs(1));
    b.edit(|editor| editor.rename_track(track, "Ben’s"))
        .unwrap();
    in_time(&b, "Ben online");

    a.close();
    a.profile.set_tls_options(relay.options());
    a.open();
    agree(&mut a, &mut b);
    assert_eq!(track_names(&a), ["Ben’s"], "the later name wins");
}

/// Anna shares on her Mac with Ben, and there is a server that she can choose.
fn together_beside_a_server() -> (
    TempFolder,
    moss_sharing::Server,
    moss_sharing::test_relay::Relay,
    Rig,
    Rig,
) {
    let folder = TempFolder::new("relay");
    let server = moss_sharing::Server::start_with_key(folder.path(), 0, Some([0x12; 32])).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    let (a, b) = together();
    a.profile.set_tls_options(relay.options());
    b.profile.set_tls_options(relay.options());
    // The folder goes last, when the server no longer writes into it.
    (folder, server, relay, a, b)
}

fn choose(rig: &Rig, relay: &moss_sharing::test_relay::Relay) {
    let address = relay.address().to_string();
    rig.profile.set_server(&address, &"12".repeat(32)).unwrap();
}

#[test]
fn a_project_moves_from_this_mac_to_a_server() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (_folder, _server, relay, mut a, mut b) = together_beside_a_server();
    let take = record(&mut a, 1, 200_000);
    add_track(&mut b, "Bass");
    let gone = add_track(&mut a, "Gone");
    a.edit(|editor| editor.delete_tracks(&[gone])).unwrap();
    agree(&mut a, &mut b);
    until([&mut a, &mut b], "Ben has the recording", |[_, b]| {
        path_of(b, take).is_some()
    });
    let (song, local) = (a.song(), invite(&a));
    assert!(a.is_shared_from_here() && !b.is_shared_from_here());
    let steps: Vec<_> = a.history().iter().map(|change| change.id).collect();

    // Nothing is chosen yet.
    let refusal = a.move_to_server(true, 0).unwrap_err().to_string();
    assert!(refusal.contains("Settings → Sharing"), "{refusal}");
    choose(&a, &relay);
    choose(&b, &relay);
    assert!(b.move_to_server(true, 0).is_err(), "it is not his");
    assert_eq!(invite(&a), local);
    a.move_to_server(true, 0).unwrap();
    a.until("the server has everything", |a| {
        let sharing = a.sharing();
        !sharing.moving && is_connected(a) && sharing.unsent == 0 && sharing.uploads == Some(0)
    });
    let link = invite(&a);
    assert!(link.starts_with(&format!("moss+tls://{}/", relay.address())));
    assert!(!a.sharing().is_host && !a.is_shared_from_here());
    assert_eq!(a.sharing().not_moved, None);
    assert_eq!(a.song(), song, "the same folder");
    let moved: Vec<_> = a.history().iter().map(|change| change.id).collect();
    assert_eq!(moved, steps, "the same history");
    a.until("listed", |a| a.sharing().listed == Some(true));

    // Ben still has his copy, and work that Anna has not got.
    // Nothing else is shared on that Mac, so nobody answers him.
    b.until("Ben notices", is_offline);
    add_track(&mut b, "Alone");
    assert_eq!(track_names(&b), ["Alone", "Bass", "Voice"]);
    b.close();

    // Somebody new gets everything, also what can be undone.
    let mut c = Rig::without_project("Cleo");
    c.profile.set_tls_options(relay.options());
    c.join(&link);
    agree(&mut a, &mut c);
    assert_eq!(track_names(&c), ["Bass", "Voice"]);
    until([&mut a, &mut c], "Cleo has the recording", |[_, c]| {
        path_of(c, take).is_some()
    });
    assert_same_file(&a, &c, take);
    a.undo(UndoScope::Everything).unwrap();
    agree(&mut a, &mut c);
    assert_eq!(track_names(&c), ["Bass", "Gone", "Voice"]);

    // It stays there, also when Anna is away, and after Stop Sharing.
    a.close();
    add_track(&mut c, "Guitar");
    c.until("the server has it", |c| c.sharing().unsent == 0);
    a.open();
    agree(&mut a, &mut c);
    assert_eq!(track_names(&a), ["Bass", "Gone", "Guitar", "Voice"]);
    assert_eq!(invite(&a), link);
    a.stop_sharing().unwrap();
    a.share().unwrap();
    assert_eq!(invite(&a), link);
}

#[test]
fn ben_joins_again_after_the_project_has_moved() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (_folder, _server, relay, mut a, mut b) = together_beside_a_server();
    add_track(&mut b, "Bass");
    agree(&mut a, &mut b);
    b.close();
    choose(&a, &relay);
    a.move_to_server(false, 0).unwrap();
    a.until("moved", |a| {
        !a.sharing().moving && is_connected(a) && a.sharing().unsent == 0
    });
    assert_eq!(a.sharing().listed, Some(false), "by invitation only");
    // His folder belongs to the old place. The window suggests another name.
    let new = b.folder().join("Song 2.moss");
    let copy = b.song();
    let setup = || b.setup();
    assert!(Session::join(&invite(&a), &copy, setup()).is_err());
    let mut session = Session::join(&invite(&a), &new, setup()).unwrap();
    let start = Instant::now();
    while session.editor().document() != a.editor().document() {
        assert!(start.elapsed() < support::LIMIT);
        session.tick();
        a.tick();
        thread::sleep(TICK);
    }
    // It is the same person, with the same right to undo.
    b.open();
    assert_eq!(session.editor().me(), b.editor().me());
    assert_eq!(track_names(&b), ["Bass"], "his copy is still there");
}

#[test]
fn a_project_stays_here_if_the_server_does_not_take_it() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (folder, server, relay, mut a, mut b) = together_beside_a_server();
    let local = invite(&a);
    let address = relay.address().to_string();
    for is_gone in [false, true] {
        // Another key, and then no server at all.
        let key = if is_gone { "12" } else { "ab" };
        a.profile.set_server(&address, &key.repeat(32)).unwrap();
        if is_gone {
            break;
        }
        a.move_to_server(true, 0).unwrap();
        a.until("it is back", |a| a.sharing().not_moved.is_some());
        let reason = a.sharing().not_moved.clone().unwrap();
        assert!(reason.contains("server key"), "{reason}");
        add_track(&mut b, "Bass");
        agree(&mut a, &mut b);
        assert_eq!(invite(&a), local);
        assert!(a.sharing().is_host && a.is_shared_from_here());
        assert!(a.sharing().not_moved.is_some(), "until somebody reads it");
        a.forget_not_moved();
        assert_eq!(a.sharing().not_moved, None);
    }
    drop(server);
    a.move_to_server(true, 0).unwrap();
    a.until("it is back again", |a| a.sharing().not_moved.is_some());
    add_track(&mut a, "Piano");
    agree(&mut a, &mut b);
    assert_eq!(track_names(&b), ["Bass", "Piano"]);
    assert_eq!(invite(&a), local);
    a.open();
    agree(&mut a, &mut b);
    assert_eq!(invite(&a), local);
    assert!(
        fs::read_dir(folder.path())
            .unwrap()
            .all(|entry| !entry.unwrap().path().is_dir())
    );
}

#[test]
fn share_goes_to_the_server_that_has_been_chosen_since() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (_folder, _server, relay, mut a, mut b) = together_beside_a_server();
    let local = invite(&a);
    add_track(&mut b, "Bass");
    agree(&mut a, &mut b);
    b.close();
    a.stop_sharing().unwrap();
    choose(&a, &relay);
    a.profile.set_server("", "").unwrap();
    a.share().unwrap();
    assert_eq!(invite(&a), local, "with This Mac, the same people go on");
    a.stop_sharing().unwrap();
    a.open();
    choose(&a, &relay);
    add_track(&mut a, "Piano");
    a.tick();
    assert!(a.is_shared_from_here());
    a.share().unwrap();
    let link = invite(&a);
    assert!(link.starts_with("moss+tls://"));
    assert!(!a.is_shared_from_here());
    let mut c = Rig::without_project("Cleo");
    c.profile.set_tls_options(relay.options());
    c.join(&link);
    agree(&mut a, &mut c);
    assert_eq!(track_names(&c), ["Bass", "Piano"]);
    // From now on, it belongs there.
    a.stop_sharing().unwrap();
    a.profile.set_server("", "").unwrap();
    a.share().unwrap();
    assert_eq!(invite(&a), link);
}

#[test]
fn a_project_does_not_move_before_the_files_of_the_others_are_here() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (_folder, _server, relay, mut a, mut b) = together_beside_a_server();
    choose(&a, &relay);
    let file = record(&mut b, 6, 1_000_000);
    until([&mut a, &mut b], "Anna has the region", |[a, _]| {
        a.project().clips().len() == 1
    });
    assert_eq!(path_of(&a, file), None);
    a.move_to_server(true, 0).unwrap();
    assert!(a.sharing().moving && a.sharing().is_host, "it waits");
    until([&mut a, &mut b], "moved", |[a, _]| is_moved(a));
    assert!(path_of(&a, file).is_some());
    a.until("the server has everything", |a| {
        a.sharing().uploads == Some(0) && a.sharing().unsent == 0
    });
}

fn is_moved(session: &Session) -> bool {
    let sharing = session.sharing();
    assert_eq!(sharing.not_moved, None);
    !sharing.moving && is_connected(session) && !sharing.is_host
}

#[test]
fn a_project_moves_without_a_file_that_nobody_has() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (_folder, _server, relay, mut a, mut b) = together_beside_a_server();
    choose(&a, &relay);
    let file = record(&mut b, 6, 1000);
    until([&mut a, &mut b], "Anna has the file", |[a, _]| {
        path_of(a, file).is_some()
    });
    agree(&mut a, &mut b);
    b.close();
    a.close();
    fs::remove_file(path_of(&a, file).unwrap()).unwrap();
    // The server on this Mac has lost it, too.
    let name: String = file.0.iter().map(|byte| format!("{byte:02x}")).collect();
    let projects = fs::read_dir(a.profile.folder().join("server")).unwrap();
    let places = projects.map(|project| project.unwrap().path().join(&name));
    let there: Vec<_> = places.filter(|path| path.exists()).collect();
    assert_eq!(there.len(), 1);
    fs::remove_file(&there[0]).unwrap();
    a.open();
    a.until("connected", is_connected);
    assert_eq!(a.files_on_their_way(), 1);
    a.move_to_server(true, 0).unwrap();
    a.until("it stays", |a| a.sharing().not_moved.is_some());
    let reason = a.sharing().not_moved.clone().unwrap();
    assert!(reason.contains("One file has not arrived"), "{reason}");
    assert!(is_connected(&a) && a.sharing().is_host && !a.sharing().moving);
    // She has been told, and does not want to wait.
    a.move_to_server(true, 1).unwrap();
    a.until("moved", is_moved);
    assert_eq!(a.project().clips().len(), 1);
}

/// Ben has undone it before Anna has heard of it. Somebody can want it back.
#[test]
fn a_file_goes_along_that_only_the_history_needs() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    for is_stopped in [false, true] {
        let (_folder, _server, relay, mut a, mut b) = together_beside_a_server();
        choose(&a, &relay);
        // With this, the server on Anna's Mac goes on.
        let mut other = Session::create(&a.folder().join("Other.moss"), a.setup()).unwrap();
        a.profile.set_server("", "").unwrap();
        other.share().unwrap();
        choose(&a, &relay);
        if is_stopped {
            a.stop_sharing().unwrap();
        }
        a.close();
        let file = record(&mut b, 6, 1000);
        b.undo(UndoScope::Edits).unwrap();
        b.until("the server has it", |b| {
            b.sharing().unsent == 0 && b.sharing().uploads == Some(0)
        });
        let seen = b.editor().seen();
        b.close();
        a.open();
        if is_stopped {
            a.begin_share().unwrap();
        } else {
            a.until("Anna has the steps", |a| {
                is_connected(a) && a.editor().seen() == seen
            });
            assert_eq!(
                a.files_missing_to_move(),
                Some(0),
                "it comes when the project moves"
            );
            assert_eq!(path_of(&a, file), None);
            a.move_to_server(true, 0).unwrap();
        }
        a.until("moved", is_moved);
        assert!(path_of(&a, file).is_some());
        let mut c = Rig::without_project("Cleo");
        c.profile.set_tls_options(relay.options());
        c.join(&invite(&a));
        agree(&mut a, &mut c);
        let steps = c.history();
        let recorded = steps.iter().find(|step| step.label == "Record");
        let recorded = recorded.unwrap().id;
        c.edit(|e| e.go_back_to(recorded)).unwrap();
        until([&mut a, &mut c], "Cleo hears it", |[_, c]| {
            path_of(c, file).is_some()
        });
        drop(other);
    }
}

/// While it waits, she can still change her mind in the settings.
#[test]
fn a_project_goes_only_to_the_server_that_anna_has_agreed_to() {
    let (mut a, mut b) = together();
    let local = invite(&a);
    record(&mut b, 6, 1000);
    until([&mut a, &mut b], "Anna has the region", |[a, _]| {
        a.project().clips().len() == 1
    });
    for other in ["", "other.moss.test:443"] {
        a.profile.set_server("studio.moss.test:443", "").unwrap();
        a.move_to_server(true, 0).unwrap();
        assert!(a.sharing().moving);
        a.profile.set_server(other, "").unwrap();
        a.until("it stays", |a| !a.sharing().moving);
        let reason = a.sharing().not_moved.clone().unwrap();
        assert!(reason.contains("Settings → Sharing"), "{reason}");
        assert_eq!(invite(&a), local);
        assert!(is_connected(&a) && a.sharing().is_host);
    }
    add_track(&mut b, "Bass");
    agree(&mut a, &mut b);
}

/// No server will ever take it, so nobody waits for that.
#[test]
fn a_project_moves_with_an_edit_that_is_too_large_to_be_shared() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (_folder, _server, relay, mut a, _b) = together_beside_a_server();
    choose(&a, &relay);
    add_track(&mut a, &"x".repeat(moss_sharing::MAX_CHANGE + 1));
    a.tick();
    assert!(a.notices().iter().any(|text| text.contains("too large")));
    a.undo(UndoScope::Edits).unwrap();
    a.move_to_server(true, 0).unwrap();
    a.until("moved", is_moved);
    a.until("the invitation appears", |a| {
        a.sharing().unsent == 0 && a.sharing().uploads == Some(0)
    });
    a.until("listed", |a| a.sharing().listed == Some(true));
}

/// Whoever opens it from the list could otherwise work on a half of it.
#[test]
fn a_project_is_in_the_list_when_the_server_has_its_history() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    for does_she_ask_again in [false, true] {
        let (_folder, _server, relay, mut a, mut b) = together_beside_a_server();
        for number in 0..400 {
            add_track(&mut b, &format!("Ben {number}"));
            b.tick();
        }
        agree(&mut a, &mut b);
        let seen = a.editor().seen();
        b.close();
        choose(&a, &relay);
        let link = moss_sharing::ServerLink {
            address: relay.address(),
            key: [0x12; 32],
        };
        a.move_to_server(true, 0).unwrap();
        if does_she_ask_again {
            // As soon as the new server has said that it has a list. Most of the history is
            // still on its way then.
            until([&mut a], "not in the list", |[a]| {
                !a.sharing().moving && a.set_listed(false).is_ok()
            });
            a.set_listed(true).unwrap();
            assert_eq!(a.sharing().listed, Some(true));
        }
        let start = Instant::now();
        loop {
            assert!(start.elapsed() < support::LIMIT);
            a.tick();
            let sessions = moss_sharing::list_sessions(&link, &relay.options()).unwrap();
            if let Some(session) = sessions.first() {
                assert_eq!(session.name, "Song");
                assert!(a.editor().seen() >= seen);
                break;
            }
        }
        a.until("listed", |a| a.sharing().listed == Some(true));
    }
}

/// Whatever the server on this Mac has accepted goes along.
#[test]
fn a_project_moves_while_others_work_on_it() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (_folder, _server, relay, mut a, mut b) = together_beside_a_server();
    choose(&a, &relay);
    a.move_to_server(false, 0).unwrap();
    let mut count = 0;
    let start = Instant::now();
    while !is_moved(&a) {
        assert!(start.elapsed() < support::LIMIT);
        // Anna's window is busy, so that things wait for her.
        if count < 60 {
            for _ in 0..3 {
                count += 1;
                add_track(&mut b, &format!("Ben {count}"));
                b.tick();
                thread::sleep(TICK);
            }
        }
        b.tick();
        a.tick();
    }
    // Those that were refused are still marked, and those that were not are with Anna.
    let unsent = b.editor().unsent().count();
    let arrived = a.project().tracks_in_order().len();
    assert_eq!(arrived, count - unsent, "{unsent} not sent");
    let mut c = Rig::without_project("Cleo");
    c.profile.set_tls_options(relay.options());
    c.join(&invite(&a));
    agree(&mut a, &mut c);
    assert_eq!(c.project().tracks_in_order().len(), arrived);
}

#[test]
fn a_stopped_project_gets_what_others_have_done_since_before_it_moves() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    let (_folder, _server, relay, mut a, mut b) = together_beside_a_server();
    // With this, the server on Anna's Mac goes on.
    let mut other = Session::create(&a.folder().join("Other.moss"), a.setup()).unwrap();
    other.share().unwrap();
    let old = invite(&a);
    a.stop_sharing().unwrap();
    add_track(&mut b, "Bass");
    let file = record(&mut b, 6, 1000);
    b.until("the server has it", |b| {
        b.sharing().unsent == 0 && b.sharing().uploads == Some(0)
    });
    b.close();
    assert_eq!(track_names(&a), Vec::<String>::new());
    choose(&a, &relay);
    a.tick();
    assert_eq!(a.sharing().listed, Some(true));
    a.set_listed(false).unwrap();
    a.begin_share().unwrap();
    a.until("moved", is_moved);
    assert_eq!(track_names(&a), ["Bass", "Voice"]);
    assert!(path_of(&a, file).is_some());
    assert_ne!(invite(&a), old);
    a.until("listed or not", |a| a.sharing().listed.is_some());
    assert_eq!(a.sharing().listed, Some(false), "as she has chosen");
    // The old one is refused, also where it has not been used before.
    b.open();
    b.until("refused", |b| {
        matches!(b.sharing().status, SharingStatus::Refused(_))
    });
    let mut c = Rig::without_project("Cleo");
    let place = c.song();
    let error = match Session::join(&old, &place, c.setup()) {
        Ok(_) => panic!("the old invitation still works"),
        Err(error) => error.to_string(),
    };
    assert!(error.contains("not valid"), "{error}");
    c.profile.set_tls_options(relay.options());
    c.join(&invite(&a));
    agree(&mut a, &mut c);
    assert_eq!(other.sharing().status, SharingStatus::Connected);
}

#[test]
fn the_checkbox_for_the_list_goes_with_the_server() {
    let rig = &mut Rig::new("Anna");
    rig.tick();
    assert_eq!(rig.sharing().listed, None);
    let link = moss_sharing::ServerLink {
        address: "studio.moss.test:443".parse().unwrap(),
        key: [7; 32],
    };
    rig.profile.add_server(link.into()).unwrap();
    rig.tick();
    assert_eq!(rig.sharing().listed, Some(true));
    rig.profile.set_server("", "").unwrap();
    rig.tick();
    assert_eq!(rig.sharing().listed, None, "only this Mac");
}

#[test]
fn joining_playing_and_fetching_four_mib_over_a_slow_relay() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    timing::check(play_and_fetch);
}

fn play_and_fetch() -> bool {
    let folder = TempFolder::new("slow-relay");
    let server = moss_sharing::Server::start(folder.path(), 0).unwrap();
    let fast = moss_sharing::test_relay::Relay::start(server.address(), false);
    let slow = moss_sharing::test_relay::Relay::start(server.address(), true);
    let mut a = Rig::new("Anna");
    let mut b = Rig::without_project("Ben");
    a.profile.set_tls_options(fast.options());
    a.profile
        .set_server(&fast.address().to_string(), "")
        .unwrap();
    b.profile.set_tls_options(slow.options());
    a.share().unwrap();
    b.join(&invite(&a));
    agree(&mut a, &mut b);
    a.follow(true);
    b.follow(true);
    let start = Instant::now();
    b.play_from(BAR);
    until([&mut a, &mut b], "both start on time", |rigs| {
        rigs.iter().all(|rig| rig.playhead() > BAR as f64)
    });
    // A late command can seek past BAR. Observe a second position on both engines.
    let (first, second) = (a.playhead(), b.playhead());
    until([&mut a, &mut b], "both playheads advance", |[a, b]| {
        a.playhead() > first && b.playhead() > second
    });
    let elapsed = start.elapsed();
    // The proxy takes 150 ms each way, so the start is now 700 ms ahead.
    if !(650..900).contains(&elapsed.as_millis()) {
        return false;
    }
    if distance(&[&mut a, &mut b]) >= 50.0 {
        return false;
    }
    play_together(&mut a, &mut b, BAR, 2 * BAR);
    b.stop();
    // Outside the room several chunks can travel at once again.
    a.follow(false);
    b.follow(false);
    // Stereo float32 at 8 bytes/frame. The line needs 16.78 s for the
    // payload alone. Stop-and-wait would add at least 16 * 300 ms.
    let file = record(&mut a, 42, 512 * 1024);
    let start = Instant::now();
    until([&mut a, &mut b], "four MiB", |[_, b]| {
        path_of(b, file).is_some()
    });
    let elapsed = start.elapsed();

    assert_same_file(&a, &b, file);
    (Duration::from_secs(16)..Duration::from_millis(19500)).contains(&elapsed)
}

#[test]
fn both_hear_the_downbeat_after_a_400_ms_round_trip() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    timing::check(hear_downbeat);
}

fn hear_downbeat() -> bool {
    let folder = TempFolder::new("downbeat");
    let server = moss_sharing::Server::start(folder.path(), 0).unwrap();
    let relay =
        moss_sharing::test_relay::Relay::delayed(server.address(), Duration::from_millis(200));
    let mut a = Rig::new("Anna");
    let mut b = Rig::without_project("Ben");
    a.profile.set_tls_options(relay.options());
    b.profile.set_tls_options(relay.options());
    a.profile
        .set_server(&relay.address().to_string(), "")
        .unwrap();
    a.share().unwrap();
    b.join(&invite(&a));
    agree(&mut a, &mut b);
    let anna = add_downbeat(&mut a);
    let ben = add_downbeat(&mut b);
    agree(&mut a, &mut b);
    until([&mut a, &mut b], "both instruments", |[a, b]| {
        a.slot_state(anna).status == SlotStatus::Ready
            && b.slot_state(ben).status == SlotStatus::Ready
    });
    a.follow(true);
    b.follow(true);
    a.play_from(BAR);
    until([&mut a, &mut b], "the downbeat", |rigs| {
        rigs.iter().all(|rig| rig.playhead() > BAR as f64 + 5000.)
    });
    for rig in [&mut a, &mut b] {
        if !rig.take_meters().levels.iter().any(|&level| level > 0.01) {
            return false;
        }
    }

    distance(&[&mut a, &mut b]) < 50.
}

#[test]
fn play_together_during_a_relay_download() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    for (one_way, deadline) in [(75, 500), (150, 900)] {
        play_during_download(
            Duration::from_millis(one_way),
            Duration::from_millis(deadline),
        );
    }
}

fn play_during_download(latency: Duration, deadline: Duration) {
    timing::check(|| start_during_download(latency, deadline));
}

fn start_during_download(latency: Duration, deadline: Duration) -> bool {
    let folder = TempFolder::new("play-download");
    let server = moss_sharing::Server::start(folder.path(), 0).unwrap();
    let fast = moss_sharing::test_relay::Relay::start(server.address(), false);
    let slow = moss_sharing::test_relay::Relay::delayed(server.address(), latency);
    let mut a = Rig::new("Anna");
    let mut b = Rig::without_project("Ben");
    a.profile.set_tls_options(fast.options());
    a.profile
        .set_server(&fast.address().to_string(), "")
        .unwrap();
    b.profile.set_tls_options(slow.options());
    a.share().unwrap();
    b.join(&invite(&a));
    agree(&mut a, &mut b);
    let file = record(&mut a, 88, 160_000);
    until(
        [&mut a, &mut b],
        "first chunk",
        |[_, b]| matches!(b.file_state(file), FileState::Downloading(done) if done > 0.),
    );
    // The transfer was already running when they entered the room.
    a.follow(true);
    b.follow(true);
    let start = Instant::now();
    b.play_from(BAR);
    until([&mut a, &mut b], "both start together", |rigs| {
        if start.elapsed() >= deadline {
            return true;
        }
        rigs.iter().all(|rig| rig.playhead() > BAR as f64)
    });
    if start.elapsed() >= deadline || distance(&[&mut a, &mut b]) >= 50. {
        return false;
    }
    play_together(&mut a, &mut b, BAR, 2 * BAR);
    assert!(path_of(&b, file).is_none());
    true
}

#[test]
fn two_stopped_listeners_upload_a_ninety_mb_take_at_link_speed() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    timing::check(upload_while_listening);
}

fn upload_while_listening() -> bool {
    let folder = TempFolder::new("idle-room");
    let server = moss_sharing::Server::start(folder.path(), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::broadband(server.address());
    let mut a = Rig::new("Anna");
    let mut b = Rig::without_project("Ben");
    a.profile.set_tls_options(relay.options());
    b.profile.set_tls_options(relay.options());
    a.profile
        .set_server(&relay.address().to_string(), "")
        .unwrap();
    a.share().unwrap();
    b.join(&invite(&a));
    agree(&mut a, &mut b);
    a.follow(true);
    until([&mut a, &mut b], "both listening", |[a, b]| {
        person(a, "Ben").is_following && b.follow_state().is_following
    });
    let take = a.folder().join("take.wav");
    let file = fs::File::create(&take).unwrap();
    file.set_len(90_000_000).unwrap();
    store(&a).put_file(take).unwrap();
    add_track(&mut a, "Voice");
    let start = Instant::now();
    until([&mut a, &mut b], "the take is uploading", |[a, _]| {
        a.sharing().uploads == Some(1)
    });
    until([&mut a, &mut b], "the upload is confirmed", |[a, b]| {
        assert!(a.follow_state().is_following && b.follow_state().is_following);
        assert!(!a.transport().playing && !b.transport().playing);
        a.sharing().uploads == Some(0)
    });
    // 11.25 seconds of payload at 64 Mbit/s. Full chunks sent one per round trip
    // would need over 19 seconds.
    start.elapsed() < Duration::from_secs(16)
}

/// Anna shares over a line on which an answer takes 1.1 s.
fn far_from_the_server() -> (
    TempFolder,
    moss_sharing::Server,
    moss_sharing::test_relay::Relay,
    Rig,
) {
    let folder = TempFolder::new("long-trip");
    let server = moss_sharing::Server::start(folder.path(), 0).unwrap();
    let relay =
        moss_sharing::test_relay::Relay::delayed(server.address(), Duration::from_millis(550));
    let mut a = Rig::new("Anna");
    a.profile.set_tls_options(relay.options());
    a.profile
        .set_server(&relay.address().to_string(), "")
        .unwrap();
    a.share().unwrap();
    (folder, server, relay, a)
}

/// The start is 2 s ahead, because the others may be as far away. Returns whether it was on time.
fn starts_once(a: &mut Rig) -> bool {
    a.follow(true);
    let start = Instant::now();
    a.play_from(BAR);
    let mut last = a.playhead();
    let mut on_time = true;
    until([a], "one scheduled start", |[a]| {
        let elapsed = start.elapsed().as_millis();
        let head = a.playhead();
        assert!(head >= last, "jumped back at {elapsed} ms");
        assert!(
            elapsed >= 1900 || head < BAR as f64,
            "started alone at {elapsed} ms"
        );
        on_time &= elapsed < 2200 || head > BAR as f64;
        last = head;
        elapsed >= 2400 && head > BAR as f64
    });
    on_time
}

/// Nothing but the greeting has said yet how far away the server is.
#[test]
fn the_first_play_waits_for_an_answer_that_takes_eleven_hundred_ms() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    timing::check(|| {
        let (_folder, _server, _relay, mut a) = far_from_the_server();
        a.until("Anna is connected", is_connected);
        starts_once(&mut a)
    });
}

#[test]
fn play_and_stop_take_effect_only_once_on_an_eleven_hundred_ms_round_trip() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    timing::check(play_and_stop);
}

fn play_and_stop() -> bool {
    let (_folder, _server, _relay, mut a) = far_from_the_server();
    a.until("the initial changes have made a round trip", |s| {
        is_connected(s) && s.sharing().unsent == 0
    });
    let on_time = starts_once(&mut a);

    // Stop one beat before the bar line where drift correction would jump.
    a.until("one beat before the bar", |a| {
        a.playhead() >= (2 * BAR - TICKS_PER_QUARTER) as f64
    });
    let stopped = Instant::now();
    a.stop();
    assert!(!a.transport().playing);
    a.until("Stop makes the round trip", |a| {
        assert!(
            !a.transport().playing,
            "playback restarted {:?} after Stop",
            stopped.elapsed()
        );
        stopped.elapsed() >= Duration::from_millis(1300)
    });
    on_time
}

/// Anna and Ben, both as far away, are in the room.
fn both_far_from_the_server() -> (
    TempFolder,
    moss_sharing::Server,
    moss_sharing::test_relay::Relay,
    Rig,
    Rig,
) {
    let (folder, server, relay, mut a) = far_from_the_server();
    let mut b = Rig::without_project("Ben");
    b.profile.set_tls_options(relay.options());
    a.until("shared", |a| is_connected(a) && a.sharing().unsent == 0);
    b.join(&invite(&a));
    agree(&mut a, &mut b);
    a.follow(true);
    b.follow(true);
    (folder, server, relay, a, b)
}

/// Until the answer comes, the last command is still the old one, and Anna tells the room more than
/// once where she is. Each time, that is another place.
#[test]
fn nobody_goes_back_when_the_time_changes_far_from_the_server() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    type Change = fn(&mut Rig);
    fn set_bpm(rig: &mut Rig, bpm: f64) {
        rig.edit(|e| e.set_bpm(Bpm::new(bpm).unwrap())).unwrap();
    }
    let cases: [(&str, &[Change]); 3] = [
        ("one tempo", &[|a| set_bpm(a, 130.)]),
        ("two tempos", &[|a| set_bpm(a, 140.), |a| set_bpm(a, 150.)]),
        (
            "two cycles",
            &[
                |a| a.set_cycle(Some((0, 400 * BAR)), true),
                |a| a.set_cycle(Some((0, 500 * BAR)), true),
            ],
        ),
    ];
    let (_folder, _server, _relay, mut a, mut b) = both_far_from_the_server();
    a.play_from(0);
    let mut wrong = Vec::new();
    for (case, changes) in cases {
        play_together(&mut a, &mut b, 0, 400 * BAR);
        let mut moved = Vec::new();
        for change in changes {
            change(&mut a);
            // The next one comes long before the answer.
            let start = Instant::now();
            moved.extend(jumps_until([&mut a, &mut b], case, |_| {
                start.elapsed() > Duration::from_millis(250)
            }));
        }
        // What was told last begins 2 s later.
        let start = Instant::now();
        moved.extend(jumps_until([&mut a, &mut b], case, |_| {
            start.elapsed() > Duration::from_millis(4500)
        }));
        let back = moved.into_iter().filter(|(_, from, to)| to < from);
        wrong.extend(back.map(|it| format!("{case}: {it:?}")));
        assert_eq!(b.follow_state().leader, Some(a.editor().me()), "{case}");
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Ben plays and tells the new tempo 1.5 s after he has it. Here Anna hears that about 3.5 s after
/// her return, and must not have told her own place before.
#[test]
fn who_returns_from_a_rest_far_from_the_server_moves_nobody() {
    if !moss_sharing::test_relay::available() {
        return;
    }
    // On a busy computer it can take longer than she waits.
    timing::check(|| {
        let (_folder, _server, _relay, mut a, mut b) = both_far_from_the_server();
        a.play_from(0);
        play_together(&mut a, &mut b, 0, 400 * BAR);
        a.follow(false);
        a.stop();
        a.edit(|e| e.set_bpm(Bpm::new(160.).unwrap())).unwrap();
        a.follow(true);
        let start = Instant::now();
        let moved = jumps_until([&mut a, &mut b], "she plays again", |_| {
            start.elapsed() > Duration::from_secs(9)
        });
        play_together(&mut a, &mut b, 0, 400 * BAR);
        let leads = b.follow_state().leader == Some(b.editor().me());
        leads && moved.iter().all(|(nth, from, to)| *nth == 0 && to > from)
    });
}
