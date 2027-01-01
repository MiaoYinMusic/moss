//! Edits that have crossed in an alternative that is closed on both computers.
//!
//! Mostly the models do here what the windows do. So nothing happens before a test says so.

use std::sync::mpsc;

use moss_project_model::{AllSongs, ChangeId, ClipId, FileHash, NewRecording, Person, Ticks};

use super::super::settling::IN_VAIN;
use super::super::{NOT_UP_TO_DATE, STILL_CROSSED};
use super::alternatives::{BAR, agree, invite, names, note, send_as_newer, together};
use super::*;
use crate::sounds::Preview;
use crate::support::LIMIT;

pub(super) const SOON: Duration = Duration::from_millis(50);

/// Anna shares a song with three regions in a row, and Ben is there. Both are in Main, and “Slow”
/// begins with the same. Nobody looks at it before a test says so.
pub(super) fn with_three_regions() -> (Rig, Rig, ChangeId, [ClipId; 3]) {
    let (mut a, mut b, _) = together();
    let clips = a.edit(|e| {
        let keys = e.add_track(TrackKind::Instrument, "Keys", None)?;
        let mut add = |bar| e.add_midi_clip(keys, bar * BAR, BAR, "Line");
        Ok([add(0)?, add(1)?, add(2)?])
    });
    let slow = a.core.editor.new_alternative("Slow").unwrap();
    a.core.editor.open_alternative(ChangeId::MAIN).unwrap();
    looks_after([&mut a, &mut b], 2 * LIMIT);
    agree([&mut a, &mut b]);
    (a, b, slow, clips.unwrap())
}

pub(super) fn looks_after<const N: usize>(rigs: [&mut Rig; N], quiet: Duration) {
    for rig in rigs {
        rig.sharing.settling.pace.quiet = quiet;
        rig.sharing.settling.pace.latest = quiet;
    }
}

/// So the thread takes as long as the test wants.
fn wait_for(gate: mpsc::Receiver<()>) -> Box<dyn FnOnce() + Send> {
    Box::new(move || {
        let _ = gate.recv_timeout(LIMIT);
    })
}

fn join_in(rig: &mut Rig, alternative: ChangeId, clips: &[ClipId]) {
    let editor = &mut rig.core.editor;
    let open = editor.alternative();
    editor.open_alternative(alternative).unwrap();
    editor.join_clips(clips).unwrap();
    editor.open_alternative(open).unwrap();
}

/// Both join regions in this alternative without knowing of the other. The second one has to take
/// that back, and nobody has done so yet.
fn cross(first: &mut Rig, second: &mut Rig, alternative: ChangeId, clips: [ClipId; 3]) {
    join_in(first, alternative, &clips[..2]);
    join_in(second, alternative, &clips[1..]);
    agree([first]);
    agree([second]);
    agree([first, second]);
    for rig in [first, second] {
        assert_eq!(spans(rig, alternative), [(0, 2 * BAR), (BAR, 3 * BAR)]);
    }
}

/// One writes a note into the second region while the other joins it with the first one.
pub(super) fn note_against_join(
    writes: &mut Rig,
    joins: &mut Rig,
    alternative: ChangeId,
    clips: [ClipId; 3],
) {
    join_in(joins, alternative, &clips[..2]);
    let editor = &mut writes.core.editor;
    editor.open_alternative(alternative).unwrap();
    let source = editor.project().clip(clips[1]).unwrap().source;
    editor.add_notes(source, &[note(77)]).unwrap();
    editor.open_alternative(ChangeId::MAIN).unwrap();
    agree([writes]);
    agree([joins]);
    agree([joins, writes]);
}

fn spans(rig: &Rig, alternative: ChangeId) -> Vec<(Ticks, Ticks)> {
    let songs = AllSongs::read(rig.editor().folder().unwrap().path()).unwrap();
    let song = songs.song(alternative).unwrap();
    let mut spans: Vec<_> = song.clips().map(|clip| (clip.start, clip.end())).collect();
    spans.sort_unstable();
    spans
}

/// Whether the join of the first one is there, and the second one has taken his back.
fn is_settled(rig: &Rig, alternative: ChangeId) -> bool {
    spans(rig, alternative) == [(0, 2 * BAR), (2 * BAR, 3 * BAR)]
}

fn is_done(rig: &Rig) -> bool {
    let settling = &rig.sharing.settling;
    !settling.is_running() && settling.pace.is_done() && settling.left(&rig.core, false).is_empty()
}

const IN_SLOW: &str = "In the alternative “Slow”: ";

fn told_of_slow(rig: &Rig) -> usize {
    let notices = rig.notices();
    notices.iter().filter(|it| it.starts_with(IN_SLOW)).count()
}

fn with_bright_locked() -> (Rig, Rig, ChangeId, ChangeId) {
    let (mut a, mut b, slow, clips) = with_three_regions();
    looks_after([&mut a, &mut b], Duration::MAX);
    let bright = a.core.editor.new_alternative("Bright").unwrap();
    a.core.editor.open_alternative(ChangeId::MAIN).unwrap();
    agree([&mut a, &mut b]);
    cross(&mut a, &mut b, slow, clips);

    b.core.editor.open_alternative(bright).unwrap();
    a.core.editor.open_alternative(bright).unwrap();
    let track = a.project().tracks_in_order()[0].id;
    a.core.editor.rename_track(track, "Bright Voice").unwrap();
    send_as_newer(&mut a);
    b.until("Bright is locked", |b| {
        b.editor().check_alternative().is_err()
    });
    assert_eq!(b.editor().alternative(), bright);
    assert!(
        b.editor()
            .alternatives()
            .iter()
            .any(|it| it.id == bright && it.needs_update)
    );
    assert!(!is_settled(&b, slow));
    (a, b, slow, bright)
}

#[test]
fn what_crossed_in_a_closed_alternative_is_settled_while_the_open_one_is_locked() {
    let (_a, mut b, slow, bright) = with_bright_locked();
    looks_after([&mut b], SOON);
    until([&mut b], "Slow is settled", |[b]| is_settled(b, slow));
    assert_eq!(b.editor().alternative(), bright);
    assert!(b.editor().check_alternative().is_err());
    assert_eq!(told_of_slow(&b), 1);
}

#[test]
fn nothing_begins_to_settle_elsewhere_while_the_project_is_read_only() {
    let (_a, mut b, slow, _) = with_bright_locked();
    let log = b.song().join("changes.log");
    let rights = log.metadata().unwrap().permissions();
    let mut read_only = rights.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&log, read_only).unwrap();
    looks_after([&mut b], Duration::ZERO);
    assert!(b.sharing.settling.pace.is_due());
    b.tick();
    let started = b.sharing.settling.is_running();
    fs::set_permissions(&log, rights).unwrap();
    assert!(!started);
    assert!(!is_settled(&b, slow));
    until([&mut b], "Slow is settled", |[b]| is_settled(b, slow));
}

#[test]
fn what_crossed_in_a_closed_alternative_is_settled_after_coming_back() {
    let (mut a, mut b, slow, clips) = with_three_regions();
    cross(&mut a, &mut b, slow, clips);
    (b.edit(|e| e.add_track(TrackKind::Audio, "Ben’s", None))).unwrap();
    agree([&mut a, &mut b]);
    let main = [a.project().clone(), b.project().clone()];

    looks_after([&mut a, &mut b], SOON);
    until([&mut a, &mut b], "one region is left", |rigs| {
        rigs.iter().all(|rig| is_settled(rig, slow))
    });
    agree([&mut a, &mut b]);
    assert!([a.project(), b.project()] == [&main[0], &main[1]]);
    assert_eq!([told_of_slow(&a), told_of_slow(&b)], [0, 1]);
    b.undo(UndoScope::Everything).unwrap();
    assert_eq!(names(&b), ["Voice", "Keys"]);

    // Nobody hears of it again after a restart, and there is nothing left to do.
    for rig in [&mut a, &mut b] {
        rig.changes.clear();
        rig.open();
    }
    looks_after([&mut a, &mut b], SOON);
    until([&mut a, &mut b], "both have looked", |rigs| {
        rigs.iter()
            .all(|rig| rig.sharing.settling.looks.contains_key(&slow) && is_done(rig))
    });
    agree([&mut a, &mut b]);
    assert!(is_settled(&a, slow) && is_settled(&b, slow));
    assert_eq!([told_of_slow(&a), told_of_slow(&b)], [0, 0]);
}

/// Anna has got both joins in Main and makes “Split” before Ben has taken his back. He has never
/// been there, or goes there before his Moss has looked at it. Then she gets another name in Main.
#[test]
fn what_crossed_before_the_split_is_settled_in_both_and_told_once() {
    for goes_there in [false, true] {
        let (mut a, mut b, _, clips) = with_three_regions();
        // As if he recorded: his Moss waits with that.
        b.core.transport.recording = true;
        cross(&mut a, &mut b, ChangeId::MAIN, clips);
        let split = a.core.editor.new_alternative("Split").unwrap();
        a.core.editor.open_alternative(ChangeId::MAIN).unwrap();
        let me = Person {
            id: a.editor().me(),
            name: "Annabel".to_owned(),
            colour: None,
        };
        a.core.editor.introduce(&me).unwrap();
        agree([&mut a, &mut b]);
        b.core.transport.recording = false;
        if goes_there {
            b.tick();
            b.open_alternative(split).unwrap();
        }
        looks_after([&mut a, &mut b], SOON);
        until([&mut a, &mut b], "one region is left in both", |rigs| {
            let all = [ChangeId::MAIN, split];
            rigs.iter()
                .all(|rig| all.iter().all(|id| is_settled(rig, *id)))
        });
        let notices = b.notices();
        let told = notices.iter().filter(|it| it.contains("Join"));
        assert_eq!(told.count(), 1, "{notices:?}");
    }
}

#[test]
fn a_song_that_nobody_shares_is_never_read_for_this() {
    let (mut a, mut b, slow, clips) = with_three_regions();
    cross(&mut a, &mut b, slow, clips);
    b.stop_sharing().unwrap();
    let mut alone = Rig::new("Cleo");
    alone.new_alternative("Slow").unwrap();
    alone.open_alternative(ChangeId::MAIN).unwrap();
    for rig in [&mut b, &mut alone] {
        looks_after([rig], Duration::ZERO);
        for name in ["One", "Two", "Three"] {
            (rig.edit(|e| e.add_track(TrackKind::Audio, name, None))).unwrap();
            for _ in 0..5 {
                rig.tick();
                assert!(!rig.sharing.settling.is_running());
            }
        }
        assert!(rig.sharing.settling.looks.is_empty());
    }
}

#[test]
fn an_edit_in_main_reads_no_closed_alternative_again() {
    let (mut a, mut b, slow, _) = with_three_regions();
    looks_after([&mut a, &mut b], SOON);
    until([&mut a, &mut b], "both have looked", |rigs| {
        rigs.iter()
            .all(|rig| rig.sharing.settling.looks.contains_key(&slow) && is_done(rig))
    });
    let looks = a.sharing.settling.looks.clone();
    for name in ["One", "Two", "Three"] {
        (b.edit(|e| e.add_track(TrackKind::Audio, name, None))).unwrap();
        (a.edit(|e| e.add_track(TrackKind::Audio, name, None))).unwrap();
        agree([&mut a, &mut b]);
        until([&mut a, &mut b], "it was time", |rigs| {
            assert!(!rigs[0].sharing.settling.is_running());
            rigs.iter().all(|rig| is_done(rig))
        });
    }
    assert_eq!(a.sharing.settling.looks, looks);
}

/// The window draws in the same thread as a tick, and a long song takes the other one a while.
#[test]
fn a_tick_never_waits_for_the_thread_that_reads_a_closed_alternative() {
    let (mut a, mut b, slow, clips) = with_three_regions();
    cross(&mut a, &mut b, slow, clips);
    let (open, gate) = mpsc::channel();
    b.sharing.settling.before_reading = Some(wait_for(gate));
    looks_after([&mut b], SOON);
    b.until("the thread has begun", |b| b.sharing.settling.is_running());
    let start = Instant::now();
    for _ in 0..20 {
        b.tick();
        assert!(b.sharing.settling.is_running());
    }
    assert!(start.elapsed() < LIMIT, "a tick has waited for it");
    assert_eq!(told_of_slow(&b), 0);
    b.changes.clear();
    open.send(()).unwrap();
    b.until("one region is left", |b| {
        !b.sharing.settling.is_running() && b.sharing.settling.looks.contains_key(&slow)
    });
    assert!(is_settled(&b, slow));
    assert_eq!(told_of_slow(&b), 1);
    assert!(b.changes.iter().any(|it| it.alternatives));
    assert!(b.changes.iter().all(|it| it.project.is_empty()));
}

/// He edits faster than the thread reads. Otherwise each of his edits would put it off by up to 30
/// seconds. But after some it pauses, because each try reads the whole song.
#[test]
fn who_edits_while_a_closed_alternative_is_read_does_not_put_it_off_by_a_pause() {
    let (mut a, mut b, slow, clips) = with_three_regions();
    cross(&mut a, &mut b, slow, clips);
    let (mut open, gate) = mpsc::channel();
    b.sharing.settling.before_reading = Some(wait_for(gate));
    looks_after([&mut b], SOON);
    b.until("the thread has begun", |b| b.sharing.settling.is_running());
    for number in 1..=IN_VAIN {
        (b.edit(|e| e.add_track(TrackKind::Audio, "New", None))).unwrap();
        let (next, gate) = mpsc::channel();
        b.sharing.settling.before_reading = Some(wait_for(gate));
        open.send(()).unwrap();
        open = next;
        b.until("it is thrown away", |b| {
            let settling = &b.sharing.settling;
            settling.before_reading.is_none() || !settling.is_running()
        });
        let is_running = b.sharing.settling.is_running();
        assert_eq!(is_running, number < IN_VAIN, "after {number} edits");
    }
    b.sharing.settling.before_reading = None;
    b.until("one region is left", |b| {
        b.sharing.settling.looks.contains_key(&slow)
    });
    assert!(is_settled(&b, slow));
    assert_eq!(told_of_slow(&b), 1);
}

/// That says nothing about the alternative, so nobody may believe that it is settled.
#[test]
fn a_thread_that_comes_to_a_bad_end_has_not_looked() {
    let (mut a, mut b, slow, clips) = with_three_regions();
    cross(&mut a, &mut b, slow, clips);
    b.sharing.settling.before_reading = Some(Box::new(|| panic!("a test")));
    looks_after([&mut b], SOON);
    b.until("the thread has begun", |b| b.sharing.settling.is_running());
    looks_after([&mut b], 2 * LIMIT);
    b.until("it has ended", |b| !b.sharing.settling.is_running());
    assert!(b.sharing.settling.looks.is_empty());
    let copy = b.folder().join("Copy.moss");
    b.save_as(&copy).unwrap();
    assert!(is_settled(&b, slow), "{:?}", spans(&b, slow));
}

/// The disk does not give the song any more. Returns what is to be written there to mend it.
fn break_the_log(rig: &Rig) -> Vec<u8> {
    let log = rig.song().join("changes.log");
    let bytes = fs::read(&log).unwrap();
    let log = fs::File::options().write(true).open(log).unwrap();
    log.set_len(100).unwrap();
    bytes
}

/// Nobody works. Each try reads the whole song, and says the same again.
#[test]
fn what_the_disk_refuses_is_told_once_and_tried_again_less_and_less_often() {
    let (mut a, mut b, slow, clips) = with_three_regions();
    cross(&mut a, &mut b, slow, clips);
    let bytes = break_the_log(&b);
    looks_after([&mut b], SOON);
    until([&mut b], "he hears of it", |[b]| told_of_slow(b) == 1);
    let notices = b.notices();
    let notice = notices.iter().find(|it| it.starts_with(IN_SLOW)).unwrap();
    assert!(
        notice.contains("It tries that again by itself."),
        "{notice}"
    );
    let start = Instant::now();
    b.until("a moment", |b| {
        assert!(!b.sharing.settling.is_running(), "it tries it all the time");
        start.elapsed() > 6 * SOON
    });
    let retry = |b: &crate::Session| b.sharing.settling.failures[&slow].retry;
    for seconds in [4, 8, 16, 32, 60, 60] {
        let before = retry(&b).at;
        assert!(before > Instant::now());
        b.sharing.settling.move_soon();
        b.until("it has failed again", |b| retry(b).at > before);
        assert_eq!(retry(&b).delay, Duration::from_secs(seconds));
    }
    assert_eq!(told_of_slow(&b), 1, "{:?}", b.notices());

    fs::write(b.song().join("changes.log"), bytes).unwrap();
    b.sharing.settling.move_soon();
    b.until("one region is left", |b| {
        b.sharing.settling.looks.contains_key(&slow)
    });
    assert!(is_settled(&b, slow));
    assert_eq!(told_of_slow(&b), 2);
    assert!(b.sharing.settling.failures.is_empty());
}

/// It has begun while the thread was reading. What comes of it must not land in the middle.
#[test]
fn nothing_is_settled_elsewhere_during_a_recording() {
    let (mut a, mut b, slow, clips) = with_three_regions();
    cross(&mut a, &mut b, slow, clips);
    let (open, gate) = mpsc::channel();
    b.sharing.settling.before_reading = Some(wait_for(gate));
    looks_after([&mut b], SOON);
    b.until("the thread has begun", |b| b.sharing.settling.is_running());
    b.core.transport.recording = true;
    open.send(()).unwrap();
    b.until("it has finished", |b| !b.sharing.settling.is_running());
    let start = Instant::now();
    b.until("a moment", |b| {
        assert!(!b.sharing.settling.is_running());
        start.elapsed() > 4 * SOON
    });
    assert!(b.sharing.settling.looks.is_empty());
    assert!(!is_settled(&b, slow));
    b.core.transport.recording = false;
    b.until("one region is left", |b| {
        b.sharing.settling.looks.contains_key(&slow)
    });
    assert!(is_settled(&b, slow));
    assert_eq!(told_of_slow(&b), 1);
}

// ---- before the song leaves its server ----------------------------------------------

/// The copy goes on with new numbers, and what has crossed before would stay twice for ever.
#[test]
fn save_as_settles_all_alternatives_first() {
    let (mut a, mut b, slow, clips) = with_three_regions();
    b.core.transport.recording = true;
    cross(&mut a, &mut b, slow, clips);
    cross(&mut a, &mut b, ChangeId::MAIN, clips);
    b.core.transport.recording = false;
    let copy = b.folder().join("Copy.moss");
    b.save_as(&copy).unwrap();
    assert_eq!(b.path(), Some(copy));
    for id in [ChangeId::MAIN, slow] {
        assert!(is_settled(&b, id), "{:?}", spans(&b, id));
    }
    b.tick();
    assert_eq!(told_of_slow(&b), 1);
    // The others get it, too, although he has left them.
    a.until("one region is left for her", |a| {
        a.editor().unsent().count() == 0 && a.editor().awaited().is_empty()
    });
    for id in [ChangeId::MAIN, slow] {
        assert!(is_settled(&a, id), "{:?}", spans(&a, id));
    }
}

#[test]
fn save_as_settles_a_closed_alternative_while_the_open_one_is_locked() {
    let (_a, mut b, slow, bright) = with_bright_locked();
    let copy = b.folder().join("Copy.moss");
    b.save_as(&copy).unwrap();
    assert_eq!(b.path(), Some(copy));
    assert!(is_settled(&b, slow), "{:?}", spans(&b, slow));
    assert_eq!(b.editor().alternative(), bright);
    assert!(b.editor().check_alternative().is_err());
}

#[test]
fn save_as_names_the_closed_alternative_the_disk_refuses_while_the_open_one_is_locked() {
    let (_a, mut b, slow, _) = with_bright_locked();
    break_the_log(&b);
    let copy = b.folder().join("Copy.moss");
    b.save_as(&copy).unwrap();
    assert_eq!(b.path(), Some(copy));
    assert_eq!(spans(&b, slow), [(0, 2 * BAR), (BAR, 3 * BAR)]);
    b.tick();
    let notices = b.notices();
    let told: Vec<_> = notices
        .iter()
        .filter(|it| it.starts_with(IN_SLOW))
        .collect();
    assert_eq!(told.len(), 1, "{notices:?}");
    assert!(told[0].contains("Moss could not put together"));
    assert!(told[0].contains("Check in the copy"));
}

/// Ben's removal hides Anna's recording until his edit is taken back.
fn a_recording_hidden_by_a_crossing() -> (Rig, Rig, ChangeId, FileHash) {
    let (mut a, mut b, voice) = together();
    looks_after([&mut a, &mut b], Duration::MAX);
    let file = FileHash([7; 32]);
    let editor = &mut a.core.editor;
    let slow = editor.new_alternative("Slow").unwrap();
    let intro = editor.add_song_section("Intro", BAR).unwrap();
    let verse = editor.add_song_section("Verse", BAR).unwrap();
    let recording = NewRecording {
        file,
        frames: 1_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    editor
        .add_recording(voice, recording, 0, 0, "Take")
        .unwrap();
    editor.open_alternative(ChangeId::MAIN).unwrap();
    agree([&mut a, &mut b]);
    assert_eq!(b.files_on_their_way(), 1);

    let editor = &mut a.core.editor;
    editor.open_alternative(slow).unwrap();
    editor.move_song_sections(&[verse], Some(intro)).unwrap();
    editor.open_alternative(ChangeId::MAIN).unwrap();
    let editor = &mut b.core.editor;
    editor.open_alternative(slow).unwrap();
    editor.remove_song_sections(&[intro]).unwrap();
    editor.open_alternative(ChangeId::MAIN).unwrap();
    agree([&mut a]);
    agree([&mut b]);
    agree([&mut a, &mut b]);
    assert!(spans(&b, slow).is_empty());
    assert_eq!(b.files_on_their_way(), 0);
    (a, b, slow, file)
}

#[test]
fn save_as_refuses_a_missing_recording_that_returns_in_a_closed_alternative() {
    let (mut a, mut b, slow, file) = a_recording_hidden_by_a_crossing();
    b.sharing.files.pace.quiet = Duration::ZERO;
    // Cache the file list while Ben's removal still hides the recording.
    b.sharing.files.project_changed();
    b.until("the file list is ready", |b| {
        b.sharing.files.knows_elsewhere(ChangeId::MAIN)
    });
    assert_eq!(b.files_on_their_way(), 0);
    let original = b.path();
    let invite = b.sharing().invite.clone();
    let main = b.project().clone();
    let copy = b.folder().join("Copy.moss");
    b.core.preview = Preview::File {
        file: FileHash([8; 32]),
        from: 0,
        position: None,
    };
    let listening = b.listening().unwrap();
    let why = b.save_as_confirmed(&copy, false).unwrap_err().to_string();
    assert!(why.starts_with("One file of this project has not arrived from the others yet"));
    assert!(!copy.exists());
    assert_eq!(b.path(), original);
    assert_eq!(b.sharing().invite, invite);
    assert_eq!(b.listening(), Some(listening));
    assert!(b.editor().alternative() == ChangeId::MAIN && *b.project() == main);
    let restored = spans(&b, slow);
    assert!(matches!(restored.as_slice(), [(BAR, _)]), "{restored:?}");
    let missing = b.missing_files();
    let missing: Vec<_> = missing.coming.union(&missing.nobody).copied().collect();
    assert_eq!(missing, [file]);
    agree([&mut a, &mut b]);
    assert_eq!(spans(&a, slow), restored);
}

#[test]
fn save_as_without_confirmation_checks_the_settled_song_too() {
    let (_a, mut b, _, _) = a_recording_hidden_by_a_crossing();
    let copy = b.folder().join("Copy.moss");
    let why = b.save_as(&copy).unwrap_err().to_string();
    assert!(why.starts_with("One file of this project has not arrived from the others yet"));
    assert!(!copy.exists());
}

#[test]
fn save_as_after_stop_sharing_still_checks_a_restored_recording() {
    let (_a, mut b, slow, file) = a_recording_hidden_by_a_crossing();
    b.stop_sharing().unwrap();
    let original = b.path();
    let copy = b.folder().join("Copy.moss");
    let Err(why) = b.prepare_save_as(&copy, &Default::default()) else {
        panic!("Save As accepted a recording without approval");
    };
    let why = why.to_string();
    assert!(
        why.starts_with("One file of this project has not arrived"),
        "{why}"
    );
    assert!(!copy.exists());
    assert_eq!(b.path(), original);
    assert!(matches!(spans(&b, slow).as_slice(), [(BAR, _)]));
    assert_eq!(b.missing_files().nobody, [file].into());

    let write = b.prepare_save_as(&copy, &[file].into()).unwrap();
    assert!(b.finish_save_as(&mut write().unwrap()).unwrap());
    assert_eq!(b.path(), Some(copy));
}

#[test]
fn save_as_only_goes_without_the_files_that_were_accepted() {
    let (_a, mut b, slow, file) = a_recording_hidden_by_a_crossing();
    let copy = b.folder().join("Copy.moss");
    let mut without = [FileHash([8; 32])].into();
    let Err(why) = b.prepare_save_as(&copy, &without) else {
        panic!("Save As accepted a file that nobody approved");
    };
    let why = why.to_string();
    assert!(
        why.starts_with("One file of this project has not arrived"),
        "{why}"
    );
    assert!(!copy.exists());

    without.insert(file);
    let write = b.prepare_save_as(&copy, &without).unwrap();
    assert!(b.finish_save_as(&mut write().unwrap()).unwrap());
    assert_eq!(b.path(), Some(copy));
    assert_eq!(spans(&b, slow)[0].0, BAR);
}

/// It is written from memory. That is the way out if the disk does not give the song any more.
#[test]
fn save_as_works_also_if_the_other_alternatives_cannot_be_read() {
    let (mut a, mut b, slow, clips) = with_three_regions();
    cross(&mut a, &mut b, slow, clips);
    break_the_log(&b);
    let copy = b.folder().join("Copy.moss");
    b.save_as(&copy).unwrap();
    assert_eq!(names(&b), ["Voice", "Keys"]);
    // Nobody does it there any more, so he has to know.
    assert_eq!(spans(&b, slow), [(0, 2 * BAR), (BAR, 3 * BAR)]);
    b.tick();
    let notices = b.notices();
    let told: Vec<_> = { notices.iter() }
        .filter(|it| it.starts_with(IN_SLOW))
        .collect();
    assert_eq!(told.len(), 1, "{notices:?}");
    assert!(told[0].contains("Check in the copy"), "{told:?}");
}

type Remote = (moss_sharing::Server, moss_sharing::test_relay::Relay);

/// Where the song is to go. None on a computer that cannot do this.
fn choose_a_server(rig: &Rig) -> Option<Remote> {
    if !moss_sharing::test_relay::available() {
        return None;
    }
    let server = moss_sharing::Server::start(rig.folder().join("relay"), 0).unwrap();
    let relay = moss_sharing::test_relay::Relay::start(server.address(), false);
    rig.profile.set_tls_options(relay.options());
    (rig.profile.set_server(&relay.address().to_string(), "")).unwrap();
    Some((server, relay))
}

/// However slow this computer is, it is not late.
fn give_time(rig: &mut Rig) {
    rig.sharing.moving.as_mut().unwrap().until += 2 * LIMIT;
}

/// The song does not leave, although everything else is there.
fn until_only_that_is_missing(rigs: [&mut Rig; 2], is_so: impl Fn(&Rig) -> bool) {
    let [a, b] = rigs;
    a.sharing.files.pace.quiet = SOON;
    let (mut looks, mut last) = (0, None);
    until([a, b], "all the rest is there", |[a, _]| {
        assert!(a.sharing().moving && a.sharing().is_host, "it has left");
        let next = a.sharing.moving.as_ref().map(|it| it.look_at);
        let is_new = std::mem::replace(&mut last, next) != next;
        looks += usize::from(is_new && is_so(a) && a.sharing.knows_elsewhere(&a.core));
        looks > 3
    });
}

fn assert_moved(rig: &Rig) {
    assert_eq!(rig.sharing().not_moved, None);
    assert!(!rig.sharing().is_host);
}

#[test]
fn a_move_takes_the_doubled_region_of_a_closed_alternative_back() {
    for is_hers in [true, false] {
        let (mut a, mut b, slow, clips) = with_three_regions();
        let Some((_server, relay)) = choose_a_server(&a) else {
            return;
        };
        match is_hers {
            true => cross(&mut b, &mut a, slow, clips),
            false => cross(&mut a, &mut b, slow, clips),
        }
        a.move_to_server(true, 0).unwrap();
        give_time(&mut a);
        if !is_hers {
            // She has nothing to do herself, but knows that he has.
            until_only_that_is_missing([&mut a, &mut b], |a| {
                a.sharing.settling.looks.contains_key(&slow)
            });
            looks_after([&mut b], SOON);
        }
        until([&mut a, &mut b], "it moves", |[a, _]| !a.sharing().moving);
        assert_moved(&a);
        agree([&mut a]);
        let mut cleo = Rig::without_project("Cleo");
        cleo.profile.set_tls_options(relay.options());
        cleo.join(&invite(&a));
        agree([&mut a, &mut cleo]);
        for rig in [&a, &cleo] {
            assert!(is_settled(rig, slow), "{:?}", spans(rig, slow));
        }
        assert_eq!(told_of_slow(&a), usize::from(is_hers));
    }
}

/// Only his Moss writes the note again into the region that she has joined. If the song left before
/// that, nobody would ever hear it. In Main, his recording keeps it waiting.
#[test]
fn a_move_waits_until_somebody_has_made_their_note_again() {
    for in_main in [false, true] {
        let (mut a, mut b, slow, clips) = with_three_regions();
        let Some(_remote) = choose_a_server(&a) else {
            return;
        };
        let place = if in_main { ChangeId::MAIN } else { slow };
        b.core.transport.recording = in_main;
        note_against_join(&mut b, &mut a, place, clips);
        let hears_it = |rig: &Rig| {
            let songs = AllSongs::read(&rig.song()).unwrap();
            let project = songs.song(place).unwrap();
            let mut notes = project.clips().map(|clip| project.notes(clip.source));
            notes.any(|notes| notes.iter().any(|note| note.key == 77))
        };
        // Then the open one is all that is left to be looked at.
        looks_after([&mut a], SOON);
        until([&mut a, &mut b], "she has looked", |[a, _]| is_done(a));
        looks_after([&mut a], 2 * LIMIT);
        let (open, gate) = mpsc::channel();
        a.sharing.settling.before_reading = Some(wait_for(gate));
        a.move_to_server(true, 0).unwrap();
        give_time(&mut a);
        until_only_that_is_missing([&mut a, &mut b], |a| a.sharing.settling.is_running());
        open.send(()).unwrap();
        until_only_that_is_missing([&mut a, &mut b], is_done);
        assert!(!hears_it(&a));
        b.core.transport.recording = false;
        looks_after([&mut b], SOON);
        until([&mut a, &mut b], "it moves", |[a, _]| !a.sharing().moving);
        assert_moved(&a);
        assert!(hears_it(&a));
    }
}

/// Then it cannot come in time, and she has to know why.
#[test]
fn a_move_is_refused_while_somebody_records_who_has_to_make_a_note_again() {
    let (mut a, mut b, _, clips) = with_three_regions();
    let Some(_remote) = choose_a_server(&a) else {
        return;
    };
    let (keys, _) = b.add_instrument("Organ");
    agree([&mut a, &mut b]);
    b.core.preferences.count_in_bars = 0;
    b.select_track(Some(keys));
    b.record().unwrap();
    note_against_join(&mut b, &mut a, ChangeId::MAIN, clips);
    let him = b.editor().me();
    until([&mut a, &mut b], "she knows that he records", |[a, _]| {
        a.sharing.people.is_recording(him)
    });
    a.move_to_server(true, 0).unwrap();
    give_time(&mut a);
    until_only_that_is_missing([&mut a, &mut b], is_done);
    a.sharing.moving.as_mut().unwrap().until = Instant::now();
    until([&mut a, &mut b], "it is late", |[a, _]| !a.sharing().moving);
    assert!(a.sharing().is_host);
    assert_eq!(a.sharing().not_moved.as_deref(), Some(STILL_CROSSED));
}

/// Whoever has to go too long without that stays. The next try goes on where this one has ended.
#[test]
fn a_move_never_leaves_while_a_closed_alternative_is_still_being_read() {
    let (mut a, mut b, slow, clips) = with_three_regions();
    let Some(_remote) = choose_a_server(&a) else {
        return;
    };
    cross(&mut b, &mut a, slow, clips);
    let (open, gate) = mpsc::channel();
    a.sharing.settling.before_reading = Some(wait_for(gate));
    a.move_to_server(true, 0).unwrap();
    give_time(&mut a);
    until_only_that_is_missing([&mut a, &mut b], |a| a.sharing.settling.is_running());
    a.sharing.moving.as_mut().unwrap().until = Instant::now();
    until([&mut a, &mut b], "it is late", |[a, _]| !a.sharing().moving);
    assert_eq!(a.sharing().not_moved.as_deref(), Some(NOT_UP_TO_DATE));
    assert!(a.sharing().is_host);

    open.send(()).unwrap();
    a.move_to_server(true, 0).unwrap();
    give_time(&mut a);
    until([&mut a, &mut b], "it moves", |[a, _]| !a.sharing().moving);
    assert_moved(&a);
    assert!(is_settled(&a, slow));
}

/// Whoever has mended the disk does not have to wait for the next try.
#[test]
fn a_move_stays_because_of_the_disk_and_goes_as_soon_as_that_works() {
    let (mut a, mut b, slow, clips) = with_three_regions();
    let Some(_remote) = choose_a_server(&a) else {
        return;
    };
    cross(&mut b, &mut a, slow, clips);
    let bytes = break_the_log(&a);
    a.move_to_server(true, 0).unwrap();
    give_time(&mut a);
    until([&mut a, &mut b], "it has failed", |[a, _]| {
        !a.sharing.settling.failures.is_empty()
    });
    a.sharing.moving.as_mut().unwrap().until = Instant::now();
    until([&mut a, &mut b], "it is late", |[a, _]| !a.sharing().moving);
    let reason = a.sharing().not_moved.clone().unwrap();
    assert!(reason.contains("the disk cannot be read"), "{reason}");

    fs::write(a.song().join("changes.log"), bytes).unwrap();
    let failure = a.sharing.settling.failures.get_mut(&slow).unwrap();
    failure.retry.at = Instant::now() + 2 * LIMIT;
    a.move_to_server(true, 0).unwrap();
    give_time(&mut a);
    until([&mut a, &mut b], "it moves", |[a, _]| !a.sharing().moving);
    assert_moved(&a);
    assert!(is_settled(&a, slow));
}

/// Stop Sharing has forgotten what was looked at.
#[test]
fn share_again_after_stop_sharing_settles_closed_alternatives() {
    let (mut a, mut b, slow, clips) = with_three_regions();
    let Some(_remote) = choose_a_server(&a) else {
        return;
    };
    cross(&mut b, &mut a, slow, clips);
    a.stop_sharing().unwrap();
    a.share().unwrap();
    give_time(&mut a);
    until([&mut a, &mut b], "it moves", |[a, _]| !a.sharing().moving);
    assert_moved(&a);
    assert!(is_settled(&a, slow), "{:?}", spans(&a, slow));
    assert_eq!(told_of_slow(&a), 1);
}

/// His edits throw away what the thread has read, but ask for no look at “Slow”. It is never quiet
/// long enough to find out which files that needs, so the song goes when it is late.
#[test]
fn somebody_edits_in_main_all_the_time_and_the_song_still_moves() {
    let (mut a, mut b, slow, clips) = with_three_regions();
    let Some(_remote) = choose_a_server(&a) else {
        return;
    };
    cross(&mut b, &mut a, slow, clips);
    a.move_to_server(true, 0).unwrap();
    give_time(&mut a);
    let (mut edits, mut last, mut is_looked_at) = (0, Instant::now(), false);
    until([&mut a, &mut b], "it moves", |[a, b]| {
        if !is_looked_at && last.elapsed() > SOON / 2 {
            (edits, last) = (edits + 1, Instant::now());
            let name = format!("Voice {edits}");
            (b.edit(|e| e.add_track(TrackKind::Audio, &name, None))).unwrap();
        }
        // The last look is the next one. An edit that comes just then would keep the song here.
        let has_come = [&*a, &*b].iter().all(|rig| rig.sharing().unsent == 0)
            && a.sharing.waiting.is_empty()
            && a.editor().document() == b.editor().document();
        let settling = &a.sharing.settling;
        if !is_looked_at
            && edits > 2
            && has_come
            && settling.looks.contains_key(&slow)
            && settling.left(&a.core, false).is_empty()
        {
            is_looked_at = true;
            let moving = a.sharing.moving.as_mut().unwrap();
            (moving.look_at, moving.until) = (Instant::now(), Instant::now());
        }
        !a.sharing().moving
    });
    assert!(is_looked_at && edits > 0, "it has left without a look");
    assert_moved(&a);
    assert!(is_settled(&a, slow));
}

/// Ben has renamed the track in “Slow”, but what others get of that is different.
fn rename_in_slow(
    b: &mut Rig,
    slow: ChangeId,
    as_it_arrives: impl Fn(&mut [u8]),
) -> moss_sharing::Change {
    let editor = &mut b.core.editor;
    editor.open_alternative(slow).unwrap();
    let track = editor.project().tracks_in_order()[0].id;
    editor.rename_track(track, "Slow Voice").unwrap();
    let made = editor.take_outgoing();
    editor.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(made.len(), 1);
    let mut bytes = made[0].to_bytes();
    // The real change is packed into it, and begins with the same format and date.
    let inside = bytes.windows(8).rposition(|it| *it == bytes[..8]).unwrap();
    as_it_arrives(&mut bytes[inside..]);
    let author = made[0].author.person.to_bytes();
    let id = made[0].id.to_bytes();
    moss_sharing::Change { id, author, bytes }
}

fn send(rig: &Rig, change: moss_sharing::Change) {
    let client = rig.sharing.client.as_ref().unwrap();
    client.send(change).unwrap();
}

/// The song moves, although nobody can look into “Slow”.
fn moves_without_a_look(mut anna: Rig, slow: ChangeId, needs_update: bool) {
    let Some(_remote) = choose_a_server(&anna) else {
        return;
    };
    let all = anna.editor().alternatives();
    let it = all.iter().find(|it| it.id == slow).unwrap();
    assert_eq!(it.needs_update, needs_update);
    assert!(anna.core.editor.read_alternative(slow).is_err());
    anna.move_to_server(true, 0).unwrap();
    give_time(&mut anna);
    anna.until("it moves", |anna| !anna.sharing().moving);
    assert_moved(&anna);
}

#[test]
fn a_move_does_not_wait_for_an_alternative_that_needs_a_newer_moss() {
    let (mut a, mut b, slow, _) = with_three_regions();
    let seen = a.editor().seen();
    let change = rename_in_slow(&mut b, slow, |made| made[0] = 99);
    send(&b, change);
    a.until("Anna has it", |a| a.editor().seen() > seen);
    moves_without_a_look(a, slow, true);
}

/// This server takes no damaged change, but an older one did, and Anna has her song from there.
#[test]
fn a_move_does_not_wait_for_a_damaged_alternative() {
    let mut a = Rig::new("Anna");
    let editor = &mut a.core.editor;
    editor.add_track(TrackKind::Audio, "Voice", None).unwrap();
    let slow = editor.new_alternative("Slow").unwrap();
    editor.open_alternative(ChangeId::MAIN).unwrap();
    let copy = a.folder().join("Copy.moss");
    fs::create_dir(&copy).unwrap();
    fs::copy(a.song().join("changes.log"), copy.join("changes.log")).unwrap();
    // She has made an edit on another computer.
    let mut other = Rig::new("Other");
    other.core.editor = Editor::open(&copy, a.profile.me().clone()).unwrap().0;
    other.core.editor.take_outgoing();
    // It is about another change than the one around it says.
    let damaged = rename_in_slow(&mut other, slow, |made| made[1] ^= 1);
    let damaged = Change::from_bytes(&damaged.bytes).unwrap();
    a.core.editor.receive([(1, damaged)]).unwrap();
    a.core.editor.leave_server().unwrap();
    a.share().unwrap();
    agree([&mut a]);
    moves_without_a_look(a, slow, false);
}

#[test]
fn a_damaged_change_closes_no_alternative_for_the_others() {
    let (mut a, mut b, slow, _) = with_three_regions();
    let change = rename_in_slow(&mut b, slow, |made| made[1] ^= 1);
    send(&b, change);
    b.until("he hears of it", |b| {
        matches!(b.sharing().status, SharingStatus::Refused(_))
    });
    (a.edit(|e| e.add_track(TrackKind::Audio, "Choir", None))).unwrap();
    agree([&mut a]);
    a.open_alternative(slow).unwrap();
    assert_eq!(names(&a), ["Voice", "Keys"]);
}

/// 0.2.13 and before take back in Main what has crossed there, and never look into “Slow”. A
/// newer one does when the recording has ended.
#[test]
fn a_move_is_not_refused_because_of_an_old_moss_that_records() {
    for is_old in [false, true] {
        let (mut a, mut b, slow, clips) = with_three_regions();
        let Some(_remote) = choose_a_server(&a) else {
            return;
        };
        b.core.is_older = is_old;
        let (keys, _) = b.add_instrument("Organ");
        agree([&mut a, &mut b]);
        cross(&mut a, &mut b, slow, clips);
        b.core.preferences.count_in_bars = 0;
        b.select_track(Some(keys));
        b.record().unwrap();
        let him = b.editor().me();
        looks_after([&mut b], SOON);
        until([&mut a, &mut b], "she knows that he records", |[a, _]| {
            let people = &a.sharing.people;
            people.is_recording(him) && people.knows_only_main(him) == is_old
        });
        a.move_to_server(false, 0).unwrap();
        give_time(&mut a);
        until([&mut a, &mut b], "she has looked", |[a, _]| {
            a.sharing
                .settling
                .awaited()
                .any(|(_, who)| who.contains(&him))
        });
        let start = Instant::now();
        until([&mut a, &mut b], "a moment", |[a, _]| {
            assert!(a.sharing().moving && a.sharing().is_host, "it has left");
            start.elapsed() > Duration::from_millis(300)
        });
        a.sharing.moving.as_mut().unwrap().until = Instant::now();
        until([&mut a, &mut b], "it is late", |[a, _]| !a.sharing().moving);
        match is_old {
            true => assert_moved(&a),
            false => assert_eq!(
                a.sharing().not_moved.as_deref(),
                Some(
                    "Ben is recording, and has made an edit in “Slow” that does not fit together \
                     with another one. Wait until they stop, and try again."
                )
            ),
        }
    }
}

/// `cargo test --release -p moss-project-session -- --ignored --nocapture how_long_a_tick`
#[test]
#[ignore = "a measurement"]
fn how_long_a_tick_takes_while_30_closed_alternatives_are_settled() {
    let count = std::env::var("CHANGES").ok().and_then(|it| it.parse().ok());
    let (count, alternatives): (usize, usize) = (count.unwrap_or(100_000), 30);
    let (mut a, mut b, _, _) = with_three_regions();
    let track = a.project().tracks_in_order()[0].id;
    for i in 0..count {
        let editor = &mut a.core.editor;
        if i % count.div_ceil(alternatives) == 0 {
            editor.open_alternative(ChangeId::MAIN).unwrap();
            editor.new_alternative(&format!("Version {i}")).unwrap();
        }
        editor.rename_track(track, &format!("Take {i}")).unwrap();
        if i % 1_000 == 0 {
            a.tick();
        }
    }
    a.core.editor.open_alternative(ChangeId::MAIN).unwrap();
    b.close();
    for () in crate::support::attempts() {
        a.tick();
        if a.sharing().unsent == 0 && a.sharing.knows_elsewhere(&a.core) {
            break;
        }
    }
    assert_eq!(a.sharing().unsent, 0, "the server needs longer");
    let measure = |a: &mut Rig, what: &str, is_over: fn(&Rig) -> bool| {
        let (mut ticks, start) = (Vec::new(), Instant::now());
        while !is_over(a) || ticks.len() < 500 {
            let tick = Instant::now();
            a.tick();
            ticks.push(tick.elapsed());
            std::thread::sleep(Duration::from_millis(2));
        }
        let total = start.elapsed();
        ticks.sort_unstable();
        let median = ticks[ticks.len() / 2];
        let longest = &ticks[ticks.len() - 4..];
        println!("{what:25} {median:>9.1?} median, longest {longest:>9.1?}, {total:.1?} in all");
    };
    measure(&mut a, "before", |_| true);
    assert!(a.sharing.settling.looks.is_empty());
    let ask = Instant::now();
    assert_eq!(
        a.sharing.settling.left(&a.core, false).len(),
        alternatives + 1
    );
    println!("to ask {:.1?}", ask.elapsed());
    looks_after([&mut a], SOON);
    measure(&mut a, "while they are settled", is_done);
    assert_eq!(a.sharing.settling.looks.len(), alternatives + 1);
    let looks = a.sharing.settling.looks.clone();
    a.core.editor.rename_track(track, "In Main").unwrap();
    measure(&mut a, "after an edit in Main", is_done);
    assert_eq!(a.sharing.settling.looks, looks);
    // As before Save As, where the window waits.
    let session: &mut crate::Session = &mut a;
    session.sharing.settling.looks.clear();
    let start = Instant::now();
    session.sharing.settle_all_elsewhere(&mut session.core);
    println!("all at once {:.1?}", start.elapsed());
}
