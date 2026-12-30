//! Edits that have crossed in an alternative that is closed on both computers.
//!
//! No Moss lets anybody into an alternative of a shared song yet. So the models do here what the
//! windows will do one day.

use std::sync::mpsc;

use moss_project_model::{AllSongs, ChangeId, ClipId, Ticks};

use super::alternatives::{BAR, agree, names, together};
use super::*;
use crate::support::LIMIT;

const SOON: Duration = Duration::from_millis(50);

/// Anna shares a song with three regions in a row, and Ben is there. Both are in Main, and “Slow”
/// begins with the same. Nobody looks at it before a test says so.
fn with_three_regions() -> (Rig, Rig, ChangeId, [ClipId; 3]) {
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

fn looks_after<const N: usize>(rigs: [&mut Rig; N], quiet: Duration) {
    for rig in rigs {
        rig.sharing.settling.pace.quiet = quiet;
        rig.sharing.settling.pace.latest = quiet;
    }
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
    !settling.is_running() && settling.pace.is_done() && settling.left(&rig.core).is_empty()
}

const IN_SLOW: &str = "In the alternative “Slow”: ";

fn told_of_slow(rig: &Rig) -> usize {
    let notices = rig.notices();
    notices.iter().filter(|it| it.starts_with(IN_SLOW)).count()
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

/// Anna has got both joins in Main and makes “Slow” before Ben has taken his back. He has never
/// been there.
#[test]
fn what_crossed_before_the_split_is_settled_in_both_and_told_once() {
    let (mut a, mut b, _, clips) = with_three_regions();
    // As if he recorded: his Moss waits with that.
    b.core.transport.recording = true;
    cross(&mut a, &mut b, ChangeId::MAIN, clips);
    let split = a.core.editor.new_alternative("Split").unwrap();
    a.core.editor.open_alternative(ChangeId::MAIN).unwrap();
    looks_after([&mut a, &mut b], SOON);
    agree([&mut a, &mut b]);
    b.core.transport.recording = false;
    until([&mut a, &mut b], "one region is left in both", |rigs| {
        let all = [ChangeId::MAIN, split];
        rigs.iter()
            .all(|rig| all.iter().all(|id| is_settled(rig, *id)))
    });
    let notices = b.notices();
    let told = notices.iter().filter(|it| it.contains("Join"));
    assert_eq!(told.count(), 1, "{notices:?}");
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
    b.sharing.settling.gate = Some(gate);
    looks_after([&mut b], SOON);
    b.until("the thread has begun", |b| b.sharing.settling.is_running());
    let start = Instant::now();
    for _ in 0..20 {
        b.tick();
        assert!(b.sharing.settling.is_running());
    }
    assert!(start.elapsed() < LIMIT, "a tick has waited for it");
    assert_eq!(told_of_slow(&b), 0);
    open.send(()).unwrap();
    b.until("one region is left", |b| {
        !b.sharing.settling.is_running() && b.sharing.settling.looks.contains_key(&slow)
    });
    assert!(is_settled(&b, slow));
    assert_eq!(told_of_slow(&b), 1);
}

/// It has begun while the thread was reading. What comes of it must not land in the middle.
#[test]
fn nothing_is_settled_elsewhere_during_a_recording() {
    let (mut a, mut b, slow, clips) = with_three_regions();
    cross(&mut a, &mut b, slow, clips);
    let (open, gate) = mpsc::channel();
    b.sharing.settling.gate = Some(gate);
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

/// It is written from memory. That is the way out if the disk does not give the song any more.
#[test]
fn save_as_works_also_if_the_other_alternatives_cannot_be_read() {
    let (mut a, mut b, slow, clips) = with_three_regions();
    cross(&mut a, &mut b, slow, clips);
    let log = b.song().join("changes.log");
    let log = fs::File::options().write(true).open(log).unwrap();
    log.set_len(100).unwrap();
    drop(log);
    let copy = b.folder().join("Copy.moss");
    b.save_as(&copy).unwrap();
    assert_eq!(names(&b), ["Voice", "Keys"]);
    assert_eq!(spans(&b, slow).len(), 2);
}
