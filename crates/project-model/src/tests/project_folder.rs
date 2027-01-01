//! Test project persistence and link handling.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::*;
#[cfg(target_os = "macos")]
use crate::file_sync::with_full_sync_error;
#[cfg(target_os = "macos")]
use crate::project_file;
use crate::project_file::{REFUSED, links::symlink};
use crate::project_folder::REFUSED_LOCAL_READ;
use crate::{EditError, FolderError, InputChannels, ProjectFolder, Snapshot, UndoScope};

/// A folder of its own for each test, removed at the end.
pub(super) struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Self {
        // Two tests can choose the same name, and they run at the same time.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let number = NEXT.fetch_add(1, Relaxed);
        let name = format!("moss-{}-{number}-{name}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // An earlier process with the same number may have left one behind.
        fs::remove_dir_all(&path).ok();
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn project(&self) -> PathBuf {
        self.0.join("Song.moss")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

/// Where each record of `changes.log` behind this place ends.
pub(super) fn ends_of_records(log: &[u8], mut at: usize) -> Vec<usize> {
    let mut ends = Vec::new();
    while let Some((length, _)) = log[at..].split_first_chunk::<4>() {
        at += 8 + u32::from_le_bytes(*length) as usize;
        ends.push(at);
    }
    ends
}

/// As an older version would have saved it that does not know these kinds of records.
pub(super) fn without_records(log: &[u8], kinds: &[u8]) -> Vec<u8> {
    let mut start = 8;
    let mut old = log[..start].to_vec();
    for end in ends_of_records(log, start) {
        let record = &log[start..end];
        if !kinds.contains(&record[8]) {
            old.extend(record);
        }
        start = end;
    }
    old
}

fn open(path: &Path) -> Editor {
    let (editor, repaired) = Editor::open(path, person(1)).unwrap();
    assert_eq!(repaired, None);
    editor
}

#[cfg(target_os = "macos")]
#[test]
fn a_safety_copy_is_synced_when_the_disk_needs_an_ordinary_flush() {
    let scratch = Scratch::new("safety-copy");
    let path = scratch.0.join("voice.caf");
    fs::write(&path, b"voice").unwrap();
    with_full_sync_error(ErrorKind::Unsupported, || project_file::sync(&path)).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"voice");
}

#[cfg(target_os = "macos")]
#[test]
fn a_folder_is_synced_when_the_disk_needs_an_ordinary_flush() {
    let scratch = Scratch::new("sync-names");
    with_full_sync_error(ErrorKind::Unsupported, || {
        project_file::sync_folder(&scratch.0)
    })
    .unwrap();
}

#[test]
fn a_project_is_there_again_with_its_undo_history() {
    let scratch = Scratch::new("reopen");
    let path = scratch.project();
    let mut e = Editor::create(&path, person(0)).unwrap();
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    e.rename_clips(&[clip], "副歌").unwrap();
    e.mute_clips(&[clip], true).unwrap();
    e.undo(UndoScope::Edits).unwrap();
    e.save().unwrap();
    let folder = e.folder_mut().unwrap();
    folder
        .update_local(|local| local.window = vec![1, 2, 3])
        .unwrap();
    let (project, document) = (e.project().clone(), e.document().clone());
    drop(e);

    let mut e = open(&path);
    assert_eq!((e.project(), e.document()), (&project, &document));
    assert_eq!(e.me(), person(0).id, "the folder knows who works in it");
    let local = e.folder().unwrap().local();
    assert_eq!(
        (local.sessions, local.window.as_slice()),
        (2, &[1, 2, 3][..])
    );
    assert!(e.folder().unwrap().files().is_dir());
    assert_eq!(e.redo(UndoScope::Edits).unwrap(), "Mute Region");
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.undo(UndoScope::Edits).unwrap(), "Rename Region");
    assert_eq!(e.project().clip(clip).unwrap().name, "Chords");
    check(&e);
}

#[test]
fn save_as_keeps_a_skip_and_a_later_redo_in_order() {
    let scratch = Scratch::new("save-as-undo-skip");
    let scope = UndoScope::Edits;
    let mut e = editor(0);
    let track = e.audio_track();
    let added = e.next_undo(scope).unwrap();
    e.rename_track(track, "Lead").unwrap();
    let renamed = e.next_undo(scope).unwrap();
    e.skip_undo(scope).unwrap();

    let path = scratch.project();
    e.save_as(&path).unwrap();
    drop(e);
    let mut e = open(&path);
    assert_eq!(e.next_undo(scope), Some(added));
    e.undo_changes(&[renamed]).unwrap();
    assert_eq!(e.redo(scope).unwrap(), "Rename Track");
    assert_eq!(e.next_undo(scope), Some(renamed));
    e.rename_track(track, "Solo").unwrap();
    e.skip_undo(scope).unwrap();

    let copy = scratch.0.join("Copy.moss");
    e.save_as(&copy).unwrap();
    drop(e);
    assert_eq!(open(&copy).next_undo(scope), Some(renamed));
}

#[test]
fn a_skip_makes_a_pending_save_as_stale() {
    let scratch = Scratch::new("save-as-stale-undo");
    let original = scratch.project();
    let mut e = Editor::create(&original, person(0)).unwrap();
    let scope = UndoScope::Edits;
    let track = e.audio_track();
    let added = e.next_undo(scope).unwrap();
    e.rename_track(track, "Lead").unwrap();

    let path = scratch.0.join("Copy.moss");
    let pending = e.prepare_copy(&path).unwrap();
    e.skip_undo(scope).unwrap();
    let mut copy = pending.write(false, |_| Ok::<_, FolderError>(())).unwrap();

    assert!(e.keep_copy(&mut copy).is_err());
    assert_eq!(e.folder().unwrap().path(), original);
    assert_eq!(e.next_undo(scope), Some(added));
    drop(copy);
    e.save_as(&path).unwrap();
    drop(e);
    assert_eq!(open(&path).next_undo(scope), Some(added));
}

#[test]
fn the_inputs_of_tracks_stay_on_this_computer() {
    let scratch = Scratch::new("inputs");
    let path = scratch.project();
    let mut e = Editor::create(&path, person(0)).unwrap();
    let (voice, piano) = (e.audio_track(), e.audio_track());
    let count = e.unsent().count();
    let input = |first, stereo| InputChannels { first, stereo };
    let inputs = BTreeMap::from([(voice, input(7, false)), (piano, input(0, true))]);
    let folder = e.folder_mut().unwrap();
    folder
        .update_local(|local| {
            local.inputs = inputs.clone();
            local.window = vec![4];
            local.window_extra = vec![9];
        })
        .unwrap();
    assert_eq!(e.unsent().count(), count, "the others do not get them");
    drop(e);
    let mut e = open(&path);
    assert_eq!(e.folder().unwrap().local().inputs, inputs);
    let copy = scratch.0.join("Copy.moss");
    e.save_as(&copy).unwrap();
    assert_eq!(e.folder().unwrap().local().window_extra, [9]);
    assert_eq!(e.folder().unwrap().local().inputs, inputs);
    drop(e);

    // 0.2.1 opens the project and writes only the prefix it knows.
    let e = open(&path);
    let local = e.folder().unwrap().local();
    let mut old = b"MOSSLOC\x01".to_vec();
    old = postcard::to_extend(
        &(local.person, local.sessions + 1, vec![5u8], &local.invite),
        old,
    )
    .unwrap();
    drop(e);
    fs::write(path.join("local"), old).unwrap();
    let e = open(&path);
    let local = e.folder().unwrap().local();
    assert_eq!(local.window, [5]);
    assert_eq!(local.window_extra, [9]);
    assert_eq!(local.inputs, inputs);
}

#[test]
fn one_folder_is_open_only_once() {
    let scratch = Scratch::new("lock");
    let path = scratch.project();
    let first = Editor::create(&path, person(0)).unwrap();
    assert!(matches!(
        Editor::open(&path, person(1)),
        Err(FolderError::InUse(_))
    ));
    assert!(matches!(
        Editor::create(&path, person(1)),
        Err(FolderError::AlreadyExists(_))
    ));
    drop(first);
    open(&path);
    assert!(matches!(
        Editor::open(&scratch.0, person(1)),
        Err(FolderError::NotAProject(_))
    ));
}

#[cfg(unix)]
fn long_destination(scratch: &Scratch, room: usize) -> PathBuf {
    let limit = if cfg!(target_os = "macos") {
        1024
    } else {
        4096
    };
    let mut parent = scratch.0.canonicalize().unwrap();
    let length = limit - 1 - room;
    while parent.as_os_str().len() + 220 < length {
        parent.push("a".repeat(199));
        fs::create_dir(&parent).unwrap();
    }
    let name = "b".repeat(length - parent.as_os_str().len() - "/.moss".len());
    parent.join(format!("{name}.moss"))
}

#[cfg(unix)]
#[test]
fn a_failed_folder_setup_leaves_the_name_free() {
    for (room, child) in [
        (0, "lock"),
        ("/files".len(), "changes.log"),
        ("/changes.log".len(), ".moss-00000000000000000000000000.tmp"),
    ] {
        let scratch = Scratch::new("long-project");
        let path = long_destination(&scratch, room);
        fs::create_dir(&path).unwrap();
        let too_long = fs::File::create(path.join(child)).unwrap_err();
        fs::remove_dir(&path).unwrap();

        let Err(FolderError::Io(_, error)) = Editor::create(&path, person(0)) else {
            panic!("expected an I/O error creating {child}");
        };
        assert_eq!(error.raw_os_error(), too_long.raw_os_error());
        assert_eq!(
            path.symlink_metadata().unwrap_err().kind(),
            ErrorKind::NotFound
        );
    }
}

#[test]
fn a_failed_creation_keeps_the_folder_that_was_there_before() {
    let scratch = Scratch::new("occupied");
    let path = scratch.project();
    fs::create_dir(&path).unwrap();
    let kept = path.join("Keep");
    fs::write(&kept, b"before").unwrap();

    assert!(matches!(
        Editor::create(&path, person(0)),
        Err(FolderError::AlreadyExists(there)) if there == path
    ));
    assert_eq!(fs::read(kept).unwrap(), b"before");
}

#[test]
fn a_failed_introduction_leaves_the_name_free() {
    use crate::project_folder::REFUSED;

    let scratch = Scratch::new("failed-introduction");
    let path = scratch.project();
    REFUSED.set(Some(0));
    let result = Editor::create(&path, person(0));
    REFUSED.set(None);
    assert!(matches!(
        result,
        Err(FolderError::Io(_, error)) if error.kind() == ErrorKind::StorageFull
    ));
    assert_eq!(
        path.symlink_metadata().unwrap_err().kind(),
        ErrorKind::NotFound
    );
    drop(Editor::create(&path, person(0)).unwrap());
}

#[test]
fn a_failed_initial_rename_leaves_the_name_free() {
    use crate::project_folder::REFUSED;

    let scratch = Scratch::new("failed-project-name");
    let path = scratch.project();
    let editor = Editor::create(&path, person(0)).unwrap();
    REFUSED.set(Some(0));
    let result = editor.finish_creation(|mut editor| editor.rename_project("Named"));
    REFUSED.set(None);
    assert!(matches!(
        result,
        Err(EditError::Disk(error)) if error.kind() == ErrorKind::StorageFull
    ));
    assert_eq!(
        path.symlink_metadata().unwrap_err().kind(),
        ErrorKind::NotFound
    );
    drop(Editor::create(&path, person(0)).unwrap());
}

#[test]
fn a_failed_creation_keeps_its_lock_until_the_log_can_no_longer_be_opened() {
    let scratch = Scratch::new("failed-creation-lock");
    let path = scratch.project();
    let editor = Editor::create(&path, person(0)).unwrap();

    let result = editor.finish_creation(|editor| {
        drop(editor);
        assert!(matches!(
            Editor::open(&path, person(1)),
            Err(FolderError::InUse(_))
        ));
        Err::<(), _>(())
    });
    assert!(result.is_err());
    assert_eq!(
        path.symlink_metadata().unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn a_failed_creation_leaves_the_name_free_when_its_log_is_missing() {
    let scratch = Scratch::new("failed-creation-missing-log");
    let path = scratch.project();
    let editor = Editor::create(&path, person(0)).unwrap();

    let result = editor.finish_creation(|editor| {
        drop(editor);
        fs::remove_file(path.join("changes.log")).unwrap();
        Err::<(), _>(())
    });
    assert!(result.is_err());
    assert_eq!(
        path.symlink_metadata().unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[cfg(unix)]
#[test]
fn a_failed_creation_keeps_a_replacement_folder_with_the_same_log() {
    let scratch = Scratch::new("failed-creation-replaced-folder");
    let path = scratch.project();
    let moved = scratch.0.join("Moved.moss");
    let replacement = scratch.0.join("Replacement.moss");
    fs::create_dir(&replacement).unwrap();
    fs::write(replacement.join("Keep"), b"before").unwrap();
    let editor = Editor::create(&path, person(0)).unwrap();

    let result = editor.finish_creation(|editor| {
        drop(editor);
        fs::rename(&path, &moved).unwrap();
        for name in ["changes.log", "lock"] {
            fs::rename(moved.join(name), replacement.join(name)).unwrap();
        }
        fs::rename(&replacement, &path).unwrap();
        Err::<(), _>(())
    });
    assert!(result.is_err());
    assert_eq!(fs::read(path.join("Keep")).unwrap(), b"before");
}

#[cfg(unix)]
#[test]
fn a_failed_introduction_leaves_a_replaced_log_in_place() {
    use crate::project_folder::{REFUSED, REPLACE_LOG_ON_REFUSAL};

    let scratch = Scratch::new("introduction-replaced-log");
    let path = scratch.project();
    let replacement = scratch.0.join("Replacement.log");
    fs::write(&replacement, b"before").unwrap();
    let log = path.join("changes.log");
    REPLACE_LOG_ON_REFUSAL.set(Some((replacement, log.clone())));
    REFUSED.set(Some(0));

    let result = Editor::create(&path, person(0));
    REFUSED.set(None);
    assert!(matches!(
        result,
        Err(FolderError::Io(_, error)) if error.kind() == ErrorKind::StorageFull
    ));
    assert_eq!(fs::read(log).unwrap(), b"before");
}

#[test]
fn a_damaged_end_is_cut_off_and_kept() {
    let scratch = Scratch::new("damage");
    let path = scratch.project();
    let log = path.join("changes.log");
    let mut e = Editor::create(&path, person(0)).unwrap();
    let mut states = vec![(fs::metadata(&log).unwrap().len(), e.project().clone())];
    for name in ["A", "B", "C"] {
        e.rename_project(name).unwrap();
        states.push((fs::metadata(&log).unwrap().len(), e.project().clone()));
    }
    drop(e);
    let whole = fs::read(&log).unwrap();

    let last_good = |length: u64| {
        let good = states.iter().rev().find(|(end, _)| *end <= length);
        &good.unwrap().1
    };
    // Cut in the middle of a record, as by a crash while writing.
    for length in [states[3].0 - 1, states[2].0 + 1, states[1].0 + 9] {
        fs::write(&log, &whole[..length as usize]).unwrap();
        let (mut e, repaired) = Editor::open(&path, person(0)).unwrap();
        assert!(repaired.is_some());
        assert_eq!(e.project(), last_good(length));
        // Work goes on behind the cut.
        e.rename_project("After").unwrap();
        drop(e);
        assert_eq!(open(&path).project().name(), "After");
    }
    // A damaged byte in the middle, any byte of the second name: what is behind
    // it is not thrown away.
    let second = states[1].0 as usize..states[2].0 as usize;
    for place in second.clone() {
        let mut damaged = whole.clone();
        damaged[place] ^= 1;
        fs::write(&log, &damaged).unwrap();
        let (mut e, repaired) = Editor::open(&path, person(0)).unwrap();
        assert_eq!(e.project().name(), "A");
        let kept = (repaired.unwrap().split("into ").last()).map(PathBuf::from);
        let kept = kept.unwrap();
        assert_eq!(fs::read(&kept).unwrap(), &damaged[second.start..]);
        fs::remove_file(kept).unwrap();
        e.rename_project("D").unwrap();
        drop(e);
        assert_eq!(open(&path).project().name(), "D");
    }
}

/// Otherwise a power cut could take the only copy of it.
#[test]
fn the_log_keeps_its_damaged_end_until_the_disk_has_the_copy() {
    let scratch = Scratch::new("damage-and-the-disk");
    let path = scratch.project();
    let log = path.join("changes.log");
    let mut e = Editor::create(&path, person(0)).unwrap();
    e.rename_project("A").unwrap();
    let good = fs::metadata(&log).unwrap().len() as usize;
    e.rename_project("B").unwrap();
    drop(e);
    let mut damaged = fs::read(&log).unwrap();
    damaged[good + 9] ^= 1;
    fs::write(&log, &damaged).unwrap();
    let copies = || {
        let names = fs::read_dir(&path).unwrap();
        let names = names.map(|it| it.unwrap().file_name().into_string().unwrap());
        names.filter(|it| it.contains("damaged")).count()
    };

    // The copy, and on systems that can do it, its name.
    for nth in 1..=if cfg!(windows) { 1 } else { 2 } {
        REFUSED.set(Some(nth));
        let opened = Editor::open(&path, person(0));
        REFUSED.set(None);
        assert!(matches!(opened, Err(FolderError::Io(..))), "{nth}");
        assert_eq!(fs::read(&log).unwrap(), damaged, "{nth}");
        assert_eq!(copies(), 0, "{nth}");
    }
    let (e, repaired) = Editor::open(&path, person(0)).unwrap();
    assert!(repaired.is_some());
    assert_eq!((e.project().name(), copies()), ("A", 1));
}

/// Anna's log ends with a track that Ben has added. Returns the log, where that part begins, and
/// where its records end: that two belong together, the change and its number.
fn with_track_of_ben(path: &Path) -> (Vec<u8>, usize, Vec<usize>) {
    let mut e = Editor::create(path, person(0)).unwrap();
    let ids: Vec<_> = e.unsent().map(|change| change.id).collect();
    for (number, id) in (1..).zip(&ids) {
        e.acknowledged(*id, number).unwrap();
    }
    let start = e.folder().unwrap().log_length() as usize;
    let mut ben = editor(1);
    ben.audio_track();
    let track = ben.take_outgoing().pop().unwrap();
    e.receive([(ids.len() as u64 + 1, track)]).unwrap();
    let log = fs::read(path.join("changes.log")).unwrap();
    let ends = ends_of_records(&log, start);
    assert_eq!(ends.len(), 3);
    assert_eq!([start, ends[0], ends[1]].map(|at| log[at + 8]), [8, 0, 1]);
    (log, start, ends)
}

/// If only a part of a group is there, it comes again. Moss says nothing, unless a record is
/// torn as well: then there could have been more.
#[test]
fn a_group_counts_whole_or_not_at_all() {
    let scratch = Scratch::new("group");
    let path = scratch.project();
    let log = path.join("changes.log");
    let (whole, start, ends) = with_track_of_ben(&path);
    for cut in start..=whole.len() {
        fs::write(&log, &whole[..cut]).unwrap();
        let is_whole = cut == whole.len();
        let is_torn = cut != start && !ends.contains(&cut);
        let glance = ProjectFolder::glance(&path).unwrap();
        assert_eq!(glance.is_damaged, is_torn, "{cut}");
        assert_eq!(glance.project.tracks.len(), usize::from(is_whole), "{cut}");
        match ProjectFolder::is_confirmed(&path) {
            Ok(is_confirmed) => assert_eq!((is_confirmed, is_torn), (Some(true), false), "{cut}"),
            Err(_) => assert!(is_torn, "{cut}"),
        }
        let (mut e, repaired) = Editor::open(&path, person(0)).unwrap();
        assert_eq!(*e.project(), glance.project, "{cut}");
        assert_eq!(e.unsent().count(), 0, "{cut}");
        assert_eq!(repaired.is_some(), is_torn, "{cut}");
        if let Some(text) = repaired {
            let kept = PathBuf::from(text.split("into ").last().unwrap());
            assert_eq!(fs::read(&kept).unwrap(), &whole[start..cut]);
            fs::remove_file(kept).unwrap();
        }
        let left = if is_whole { cut } else { start };
        assert_eq!(fs::read(&log).unwrap(), &whole[..left], "{cut}");
        e.rename_project("After").unwrap();
        let project = e.project().clone();
        drop(e);
        assert_eq!(*open(&path).project(), project, "{cut}");
    }
}

/// One change in a group costs 17 bytes, and each further one 8. The disk takes all or none.
#[test]
fn what_arrives_together_is_one_group() {
    let scratch = Scratch::new("group-of-many");
    let path = scratch.project();
    let mut e = Editor::create(&path, person(0)).unwrap();
    let mine = e.take_outgoing();
    let mut ben = editor(1);
    ben.audio_track();
    let of_ben = ben.take_outgoing();
    // The server tells Anna about her own ones, too, and after a break it can repeat itself.
    let all: Vec<_> = [&mine[..], &of_ben, &of_ben[..1]].concat();
    let numbers = (1..=(mine.len() + of_ben.len()) as u64).chain([mine.len() as u64 + 1]);
    let all: Vec<_> = numbers.zip(all).collect();

    let start = e.folder().unwrap().log_length() as usize;
    let (project, seen) = (e.project().clone(), e.seen());
    e.folder_mut().unwrap().break_log();
    let refused = e.receive(all.clone());
    assert!(matches!(refused, Err(EditError::Disk(_))), "{refused:?}");
    assert_eq!((e.project(), e.seen()), (&project, seen));
    e.folder_mut().unwrap().mend_log();
    assert_eq!(e.folder().unwrap().log_length() as usize, start);

    e.receive(all.clone()).unwrap();
    assert_eq!(e.project().tracks.len(), 1);
    assert_eq!(e.seen(), all.len() as u64 - 1);
    let log = fs::read(path.join("changes.log")).unwrap();
    let ends = ends_of_records(&log, start);
    let starts = [start].into_iter().chain(ends.iter().copied());
    let kinds: Vec<_> = starts.zip(&ends).map(|(start, _)| log[start + 8]).collect();
    let of_mine = mine.iter().map(|_| 1);
    let of_ben = of_ben.iter().flat_map(|_| [0, 1]);
    let wanted: Vec<_> = [8]
        .into_iter()
        .chain(of_mine)
        .chain(of_ben)
        .chain([1])
        .collect();
    assert_eq!(kinds, wanted);
    assert_eq!(ends[0] - start, 9 + 4 * (kinds.len() - 1));
    let project = e.project().clone();
    drop(e);
    assert_eq!(*open(&path).project(), project);
}

/// A whole song can arrive at once. If the log is damaged later, what came before that place still
/// opens, but for a few changes.
#[test]
fn damage_does_not_cost_all_that_arrived_with_it() {
    let scratch = Scratch::new("damaged-arrival");
    let path = scratch.project();
    let mut ben = editor(1);
    for _ in 0..500 {
        ben.audio_track();
    }
    let mut e = Editor::create(&path, person(0)).unwrap();
    let of_all = [e.take_outgoing(), ben.take_outgoing()].concat();
    e.receive((1..).zip(of_all)).unwrap();
    let project = e.project().clone();
    drop(e);
    assert_eq!(*open(&path).project(), project);
    let log = path.join("changes.log");
    let whole = fs::read(&log).unwrap();
    for percent in [25, 50, 75, 99] {
        let mut damaged = whole.clone();
        damaged[whole.len() * percent / 100] ^= 1;
        fs::write(&log, damaged).unwrap();
        let count = Editor::open(&path, person(0))
            .unwrap()
            .0
            .project()
            .tracks
            .len();
        let before = 5 * percent;
        assert!(count > before - 70, "{percent} %: {count} of {before}");
    }
}

/// Moss has crashed within a group, and then an older version has opened the project, which knows
/// nothing of groups. It has read what was there and worked on.
#[test]
fn records_behind_an_unfinished_group_still_count() {
    let scratch = Scratch::new("group-and-older");
    let path = scratch.project();
    let log = path.join("changes.log");
    let (whole, start, ends) = with_track_of_ben(&path);
    for (records, tracks) in [(1, 0), (2, 1)] {
        let left = &whole[..ends[records - 1]];
        let read_there = without_records(left, &[8]);
        fs::write(&log, &read_there).unwrap();
        let mut older = open(&path);
        older.rename_project("Older").unwrap();
        drop(older);
        let written_there = fs::read(&log).unwrap().split_off(read_there.len());
        let all = [left, &written_there].concat();
        fs::write(&log, &all).unwrap();
        assert!(!ProjectFolder::glance(&path).unwrap().is_damaged);
        let e = open(&path);
        assert_eq!(e.project().name(), "Older");
        assert_eq!(e.project().tracks.len(), tracks);
        assert_eq!(fs::read(&log).unwrap(), all, "from {start} on");
    }
}

#[test]
fn what_a_group_says_does_not_hide_damage() {
    let scratch = Scratch::new("damaged-group");
    let path = scratch.project();
    let log = path.join("changes.log");
    let (group, start, _) = with_track_of_ben(&path);
    let mut e = open(&path);
    e.rename_project("Behind").unwrap();
    drop(e);
    let whole = fs::read(&log).unwrap();
    for place in start..group.len() {
        let mut damaged = whole.clone();
        damaged[place] ^= 1;
        fs::write(&log, &damaged).unwrap();
        assert!(ProjectFolder::glance(&path).unwrap().is_damaged, "{place}");
        let (e, repaired) = Editor::open(&path, person(0)).unwrap();
        assert!(e.project().tracks.is_empty(), "{place}");
        assert_ne!(e.project().name(), "Behind", "{place}");
        let text = repaired.unwrap();
        let kept = PathBuf::from(text.split("into ").last().unwrap());
        assert_eq!(fs::read(&kept).unwrap(), &damaged[start..], "{place}");
        fs::remove_file(kept).unwrap();
        assert_eq!(fs::read(&log).unwrap(), &whole[..start], "{place}");
    }
}

/// Names, lengths and times.
fn listing(folder: &Path) -> Vec<(std::ffi::OsString, u64, std::time::SystemTime)> {
    let entry = |entry: std::io::Result<fs::DirEntry>| {
        let entry = entry.unwrap();
        let meta = entry.metadata().unwrap();
        (entry.file_name(), meta.len(), meta.modified().unwrap())
    };
    let mut all: Vec<_> = fs::read_dir(folder).unwrap().map(entry).collect();
    all.sort();
    all
}

#[test]
fn a_glance_leaves_a_project_as_it_is() {
    let scratch = Scratch::new("glance");
    let path = scratch.project();
    let mut e = Editor::create(&path, person(0)).unwrap();
    let track = e.synth_track("Organ");
    e.chords(track, BAR, BAR);
    e.save().unwrap();
    // While somebody has it open.
    let glance = ProjectFolder::glance(&path).unwrap();
    assert_eq!(&glance.project, e.project());
    assert_eq!(glance.local.unwrap().person, person(0).id);
    assert!(!glance.is_damaged);
    let project = e.project().clone();
    drop(e);
    fs::remove_file(path.join("lock")).unwrap();
    let before = listing(&path);
    assert_eq!(ProjectFolder::glance(&path).unwrap().project, project);
    assert_eq!(
        listing(&path),
        before,
        "nothing is written, not even a lock"
    );

    let local = path.join("local");
    let bytes = fs::read(&local).unwrap();
    REFUSED_LOCAL_READ.set(Some(ErrorKind::PermissionDenied));
    let glance = ProjectFolder::glance(&path).unwrap();
    assert_eq!(glance.project, project);
    assert!(glance.local.is_none() && !glance.is_damaged);
    assert_eq!(fs::read(&local).unwrap(), bytes);

    // As after a crash. What comes before it is what opening it would keep.
    let log = path.join("changes.log");
    let whole = fs::read(&log).unwrap();
    fs::write(&log, &whole[..whole.len() - 5]).unwrap();
    let before = listing(&path);
    let glance = ProjectFolder::glance(&path).unwrap();
    assert_eq!(listing(&path), before, "it is not repaired");
    assert!(glance.is_damaged);
    let refused = Snapshot::read(&path, person(1).id).map(drop);
    assert!(matches!(refused, Err(FolderError::Damaged(_))));
    let (e, repaired) = Editor::open(&path, person(0)).unwrap();
    assert!(repaired.is_some());
    assert_eq!(&glance.project, e.project());
    drop(e);

    // Settings that cannot be read say nothing about the song.
    fs::write(path.join("local"), b"?").unwrap();
    let glance = ProjectFolder::glance(&path).unwrap();
    assert!(glance.local.is_none() && !glance.is_damaged);

    // A Moss that does not exist yet has written the last change.
    let (mut e, _) = Editor::open(&path, person(0)).unwrap();
    e.folder_mut()
        .unwrap()
        .append_raw(0, &[crate::NEWEST_FORMAT + 1, 1]);
    let newer = ProjectFolder::glance(&path).map(drop);
    assert!(matches!(newer, Err(FolderError::TooNew)));
    let nothing = ProjectFolder::glance(&scratch.0).map(drop);
    assert!(matches!(nothing, Err(FolderError::NotAProject(_))));
}

#[test]
fn a_failed_local_read_leaves_the_settings_for_the_next_open() {
    let scratch = Scratch::new("local-read");
    let path = scratch.project();
    let mut e = Editor::create(&path, person(0)).unwrap();
    e.folder_mut()
        .unwrap()
        .update_local(|local| {
            local.window = vec![1, 2, 3];
            local.invite = Some("the way to the others".to_owned());
        })
        .unwrap();
    let mut expected = e.folder().unwrap().local().clone();
    drop(e);

    let local = path.join("local");
    let bytes = fs::read(&local).unwrap();
    for kind in [ErrorKind::PermissionDenied, ErrorKind::NotFound] {
        REFUSED_LOCAL_READ.set(Some(kind));
        let opened = Editor::open(&path, person(1)).map(drop);
        assert_eq!(fs::read(&local).unwrap(), bytes, "{kind:?}");
        assert!(
            matches!(&opened, Err(FolderError::Io(found, error))
                if found == &local && error.kind() == kind),
            "{opened:?}"
        );
    }

    let e = open(&path);
    assert_eq!(e.me(), person(0).id);
    expected.sessions += 1;
    assert_eq!(e.folder().unwrap().local(), &expected);
}

#[test]
fn a_failed_local_read_leaves_log_repair_for_the_next_open() {
    let scratch = Scratch::new("local-read-damaged-log");
    let path = scratch.project();
    drop(Editor::create(&path, person(0)).unwrap());
    let log = path.join("changes.log");
    let backup = path.join("changes.damaged-1");
    let whole = fs::read(&log).unwrap();
    let damaged = [whole.as_slice(), b"tail"].concat();
    fs::write(&log, &damaged).unwrap();

    REFUSED_LOCAL_READ.set(Some(ErrorKind::PermissionDenied));
    let opened = Editor::open(&path, person(1)).map(drop);
    assert_eq!(fs::read(&log).unwrap(), damaged);
    assert!(!backup.exists());
    assert!(matches!(
        opened,
        Err(FolderError::Io(_, error)) if error.kind() == ErrorKind::PermissionDenied
    ));

    let (_, repaired) = Editor::open(&path, person(1)).unwrap();
    assert!(repaired.is_some());
    assert_eq!(fs::read(&log).unwrap(), whole);
    assert_eq!(fs::read(&backup).unwrap(), b"tail");
}

#[test]
fn missing_local_settings_use_the_person_who_opens_the_song() {
    let scratch = Scratch::new("no-local");
    let path = scratch.project();
    let mut e = Editor::create(&path, person(0)).unwrap();
    e.folder_mut()
        .unwrap()
        .update_local(|local| local.window_extra.push(1))
        .unwrap();
    drop(e);
    let local = path.join("local");
    fs::remove_file(&local).unwrap();

    let e = open(&path);
    assert_eq!(e.me(), person(1).id);
    let settings = e.folder().unwrap().local();
    assert_eq!(settings.sessions, 1);
    assert!(settings.window.is_empty() && settings.invite.is_none());
    assert_eq!(settings.window_extra, [1]);
    assert!(local.is_file());
}

#[test]
fn damaged_local_settings_do_not_lock_anybody_out() {
    let scratch = Scratch::new("local");
    let path = scratch.project();
    let mut e = Editor::create(&path, person(0)).unwrap();
    e.rename_project("Song").unwrap();
    drop(e);
    for bytes in [b"nonsense".as_slice(), b"MOSSLOC\x01"] {
        fs::write(path.join("local"), bytes).unwrap();
        let e = open(&path);
        assert_eq!(e.me(), person(1).id);
        assert_eq!(e.project().name(), "Song");
        assert_eq!(e.project().people().len(), 2);
        let settings = e.folder().unwrap().local();
        assert_eq!(settings.sessions, 1);
        assert!(settings.window.is_empty() && settings.invite.is_none());
    }
}

#[test]
fn only_the_first_incompatible_gesture_makes_0_2_1_stop_reading() {
    use crate::{Automated, BuiltIn, FlexMode};

    let scratch = Scratch::new("change-format");
    let path = scratch.project();
    let mut e = Editor::create(&path, person(0)).unwrap();
    let track = e.audio_track();
    e.set_track_flex(track, Some(FlexMode::Polyphonic)).unwrap();
    e.set_pan(track, -0.5).unwrap();
    e.save().unwrap();
    let old = e.take_outgoing();
    assert!(old.iter().all(|change| change.to_bytes()[0] == 1));
    let prefix = fs::read(path.join("changes.log")).unwrap();

    // Any of these could be the first new feature. Some use only old
    // fields and value types, including a plain number for Stereo Out.
    let folder = e.add_track(TrackKind::Folder, "", None).unwrap();
    e.move_tracks_to(&[track], Some(folder), None).unwrap();
    let bus = e.add_track(TrackKind::Bus, "Room", None).unwrap();
    e.add_send(track, bus).unwrap();
    e.set_output(&[track], None).unwrap();
    e.set_volume(TrackId::OUTPUT, -3.).unwrap();
    e.set_track_flex(track, Some(FlexMode::Pitch)).unwrap();
    e.add_points(Automated::Pan(track), &[(0, 0.5)]).unwrap();
    let gain = Device::BuiltIn(BuiltIn {
        effect: 0,
        name: "Gain".into(),
    });
    e.add_slot(track, gain, None, None).unwrap();
    let changes = e.take_outgoing();
    assert_eq!(changes.len(), 9);
    for change in changes {
        let bytes = change.to_bytes();
        assert_eq!(bytes[0], 2, "{}", change.label);
        assert_eq!(Change::from_bytes(&bytes).unwrap(), change);
    }

    let project = e.project().clone();
    drop(e);
    let bytes = fs::read(path.join("changes.log")).unwrap();
    assert!(bytes.starts_with(&prefix));
    // Length, checksum and record kind stay the same. 0.2.1 checks
    // the change version before reading any part of the gesture.
    assert_eq!(&bytes[prefix.len() + 8..][..2], &[0, 2]);
    assert_eq!(open(&path).project(), &project);
}

#[test]
fn a_project_from_the_future_is_not_touched() {
    let scratch = Scratch::new("future");
    let path = scratch.project();
    drop(Editor::create(&path, person(0)).unwrap());
    let log = path.join("changes.log");
    let mut bytes = fs::read(&log).unwrap();
    let start = bytes.len();
    // One record with an unknown format number.
    bytes.extend(3u32.to_le_bytes());
    let payload = [0, 200, 1];
    use sha2::Digest;
    bytes.extend(&sha2::Sha256::digest(payload)[..4]);
    bytes.extend(payload);
    fs::write(&log, &bytes).unwrap();
    let error = Editor::open(&path, person(0)).err().unwrap();
    assert!(error.to_string().contains("update Moss"), "{error}");
    assert_eq!(fs::read(&log).unwrap().len(), start + 11);
}

#[test]
fn what_was_sent_is_still_known_after_a_restart() {
    let scratch = Scratch::new("numbers");
    let path = scratch.project();
    let mut band = Band::new(1);
    band.editors.push(Editor::create(&path, person(1)).unwrap());
    let track = band.editors[0].audio_track();
    band.editors[1].rename_project("Shared").unwrap();
    band.sync_all();
    band.editors[1].rename_track(track, "Later").unwrap();
    band.editors.pop();

    let e = open(&path);
    assert_eq!(e.seen(), band.server.len() as u64);
    let unsent: Vec<_> = e.unsent().map(|c| c.label.clone()).collect();
    assert_eq!(unsent, ["Rename Track"]);
}

#[test]
fn copying_refuses_a_link_at_the_destination() {
    let scratch = Scratch::new("copy-link");
    let source = scratch.0.join("recording");
    let target = scratch.0.join("unrelated");
    let dest = scratch.0.join("copy");
    fs::write(&source, b"music").unwrap();
    fs::write(&target, b"private").unwrap();
    if symlink(&target, &dest) {
        assert!(crate::project_file::copy(&source, &dest).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"private");
        assert!(dest.is_symlink());
        assert_eq!(dest.canonicalize().unwrap(), target.canonicalize().unwrap());
        fs::remove_file(&dest).unwrap();
    }
    fs::hard_link(&target, &dest).unwrap();
    assert!(crate::project_file::copy(&source, &dest).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"private");
}

#[cfg(target_os = "macos")]
#[test]
fn save_as_keeps_a_sparse_recording_sparse() {
    use std::os::unix::fs::{FileExt, MetadataExt};
    let scratch = Scratch::new("sparse");
    let mut editor = Editor::create(&scratch.project(), person(0)).unwrap();
    let original = editor.folder().unwrap().files().join("take.caf");
    let file = fs::File::create(&original).unwrap();
    file.write_all_at(b"end", 1024 * 1024 * 1024).unwrap();
    let before = file.metadata().unwrap();
    let start = std::time::Instant::now();
    editor.save_as(&scratch.0.join("Copy.moss")).unwrap();
    eprintln!(
        "Save As with a sparse 1 GiB recording took {:?}",
        start.elapsed()
    );
    let copy = editor.folder().unwrap().files().join("take.caf");
    let after = copy.metadata().unwrap();
    assert_eq!(after.len(), before.len());
    assert_ne!(after.ino(), before.ino());
    assert_eq!(after.blocks(), before.blocks());
    file.write_all_at(b"new", before.len() - 3).unwrap();
    let mut end = [0; 3];
    fs::File::open(copy)
        .unwrap()
        .read_exact_at(&mut end, before.len() - 3)
        .unwrap();
    assert_eq!(&end, b"end");
}

#[test]
fn the_folder_says_what_no_server_has_confirmed() {
    let scratch = Scratch::new("confirmed");
    let path = scratch.project();
    let confirmed = || ProjectFolder::is_confirmed(&path);
    let mut e = Editor::create(&path, person(0)).unwrap();
    e.rename_project("Song").unwrap();
    assert_eq!(confirmed().unwrap(), None, "nobody has shared it");

    let ids: Vec<_> = e.unsent().map(|change| change.id).collect();
    for (number, id) in (1..).zip(ids) {
        assert_ne!(confirmed().unwrap(), Some(true));
        e.acknowledged(id, number).unwrap();
    }
    assert_eq!(confirmed().unwrap(), Some(true));
    let log = path.join("changes.log");
    let whole = fs::read(&log).unwrap();
    e.rename_project("Other").unwrap();
    assert_eq!(confirmed().unwrap(), Some(false));

    // What a crash has cut off can be a change that nobody has.
    let more = fs::read(&log).unwrap();
    fs::write(&log, &more[..whole.len() + 3]).unwrap();
    assert!(matches!(confirmed(), Err(FolderError::Damaged(_))));
    fs::write(&log, &whole).unwrap();
    drop(e);
    let mut e = open(&path);
    assert_eq!(confirmed().unwrap(), Some(true));
    e.leave_server().unwrap();
    assert_eq!(
        confirmed().unwrap(),
        Some(false),
        "the next one has nothing"
    );
}

#[test]
fn only_a_real_folder_with_a_log_is_a_project() {
    let scratch = Scratch::new("check");
    let path = scratch.project();
    let is_none = |path: &Path| {
        let is_none = matches!(ProjectFolder::check(path), Err(FolderError::NotAProject(_)));
        assert!(is_none, "{}", path.display());
    };
    is_none(&path);
    drop(Editor::create(&path, person(0)).unwrap());
    let before = listing(&path);
    ProjectFolder::check(&path).unwrap();
    assert_eq!(listing(&path), before, "nothing is written");

    let link = scratch.0.join("Link.moss");
    if symlink(&path, &link) {
        is_none(&link);
    }
    let other = scratch.0.join("Other.moss");
    fs::create_dir(&other).unwrap();
    is_none(&other);
    if symlink(&path.join("changes.log"), &other.join("changes.log")) {
        is_none(&other);
        fs::remove_file(other.join("changes.log")).unwrap();
    }
    for text in ["", "MOSS", "a diary of changes"] {
        fs::write(other.join("changes.log"), text).unwrap();
        is_none(&other);
    }
}

#[test]
fn another_project_in_the_same_place_has_another_id() {
    let scratch = Scratch::new("place");
    let path = scratch.project();
    assert!(ProjectFolder::local_id_at(&path).is_err());
    let mut e = Editor::create(&path, person(0)).unwrap();
    let id = e.folder().unwrap().local_id().unwrap();
    e.rename_project("Song").unwrap();
    drop(e);
    assert_eq!(ProjectFolder::local_id_at(&path).unwrap(), id);
    let moved = scratch.0.join("Moved.moss");
    fs::rename(&path, &moved).unwrap();
    assert_eq!(ProjectFolder::local_id_at(&moved).unwrap(), id);
    drop(Editor::create(&path, person(0)).unwrap());
    assert_ne!(ProjectFolder::local_id_at(&path).unwrap(), id);
}

#[test]
fn save_as_makes_a_project_of_its_own() {
    let scratch = Scratch::new("save-as");
    let path = scratch.project();
    let mut e = Editor::create(&path, person(0)).unwrap();
    e.rename_project("Song").unwrap();
    let files = e.folder().unwrap().files();
    fs::create_dir(files.join("sub")).unwrap();
    fs::write(files.join("sub/a.caf"), b"sound").unwrap();
    let folder = e.folder_mut().unwrap();
    folder
        .update_local(|local| local.invite = Some("moss://…".into()))
        .unwrap();
    let ids: Vec<_> = e.unsent().map(|change| change.id).collect();
    e.acknowledged(ids[0], 1).unwrap();

    let copy = scratch.0.join("Copy.moss");
    assert!(e.save_as(&path).is_err());
    let undo = e.undo_label(UndoScope::Edits).map(str::to_owned);
    e.save_as(&copy).unwrap();
    assert_eq!(e.project().name(), "Copy");
    assert_eq!(e.undo_label(UndoScope::Edits), undo.as_deref());
    assert_eq!(e.folder().unwrap().path(), copy);
    assert_eq!(e.folder().unwrap().local().invite, None);
    assert_eq!(e.seen(), 0);
    drop(e);
    assert_eq!(open(&path).project().name(), "Song");
    let e = open(&copy);
    assert_eq!(e.project().name(), "Copy");
    let sound = e.folder().unwrap().files().join("sub/a.caf");
    assert_eq!(fs::read(sound).unwrap(), b"sound");
}

/// Otherwise a power cut could take it, although Moss has said that it is there.
#[test]
fn save_as_asks_the_disk_for_all_of_the_copy() {
    let scratch = Scratch::new("save-as-and-the-disk");
    let mut e = Editor::create(&scratch.project(), person(0)).unwrap();
    let files = e.folder().unwrap().files();
    fs::create_dir(files.join("sub")).unwrap();
    for name in ["a.caf", "sub/b.caf"] {
        fs::write(files.join(name), b"sound").unwrap();
    }
    e.save().unwrap();
    let copy = scratch.0.join("Copy.moss");
    let count = (1..).find(|nth| {
        REFUSED.set(Some(*nth));
        let saved = e.save_as(&copy);
        if REFUSED.take().is_some() {
            saved.unwrap();
            return true;
        }
        assert!(matches!(saved, Err(FolderError::Io(..))), "{saved:?}");
        assert!(!copy.exists(), "{nth}");
        assert_eq!(e.folder().unwrap().path(), scratch.project());
        e.rename_project(&format!("Song {nth}")).unwrap();
        let there = ProjectFolder::glance(&scratch.project()).unwrap();
        assert_eq!(there.project.name(), format!("Song {nth}"));
        false
    });
    assert_eq!(e.folder().unwrap().path(), copy);
    // The folders are that of the copy, `files`, the one in there and, except on a Mac, the one
    // around the copy.
    let folders = match () {
        () if cfg!(windows) => 0,
        () if cfg!(target_os = "macos") => 3,
        () => 4,
    };
    assert_eq!(count, Some(2 + folders + 1 + 1));
}

/// The title is the last that goes into the copy.
#[test]
fn the_copy_has_its_title_on_the_disk() {
    let scratch = Scratch::new("save-as-title");
    let mut e = Editor::create(&scratch.project(), person(0)).unwrap();
    e.audio_track();
    let copy = scratch.0.join("Copy.moss");
    e.save_as(&copy).unwrap();
    let confirmed = e.folder().unwrap().confirmed();
    drop(e);
    let log = fs::File::options()
        .write(true)
        .open(copy.join("changes.log"));
    log.unwrap().set_len(confirmed.max(8)).unwrap();
    let mut copy = open(&copy);
    assert_eq!(copy.project().name(), "Copy");
    // One that has the name already gets it only once.
    let count = copy.history().len();
    let folder = scratch.0.join("Other");
    fs::create_dir(&folder).unwrap();
    copy.save_as(&folder.join("Copy.moss")).unwrap();
    assert_eq!(copy.history().len(), count);
    copy.save_as(&folder.join("Another.moss")).unwrap();
    assert_eq!(copy.history().len(), count + 1);
}

#[test]
fn save_as_leaves_out_what_somebody_is_just_writing() {
    let scratch = Scratch::new("save-as-while-writing");
    let mut e = Editor::create(&scratch.project(), person(0)).unwrap();
    let files = e.folder().unwrap().files();
    for name in ["take.caf", ".moss-1-2.tmp", ".moss-lock"] {
        fs::write(files.join(name), b"sound").unwrap();
    }
    e.save_as(&scratch.0.join("Copy.moss")).unwrap();
    let copied = fs::read_dir(e.folder().unwrap().files()).unwrap();
    let copied: Vec<_> = copied.map(|file| file.unwrap().file_name()).collect();
    assert_eq!(copied, ["take.caf"]);
}

#[test]
fn what_cannot_be_written_does_not_happen() {
    let scratch = Scratch::new("full-disk");
    let path = scratch.project();
    let mut e = Editor::create(&path, person(0)).unwrap();
    let track = e.audio_track();
    e.rename_track(track, "A").unwrap();
    let mut ben = editor(1);
    ben.rename_project("Ben's").unwrap();
    let (project, document) = (e.project().clone(), e.document().clone());
    let count = e.take_outgoing().len();
    e.folder_mut().unwrap().break_log();

    let renamed = e.rename_track(track, "B");
    assert!(matches!(renamed, Err(EditError::Disk(_))));
    assert!(matches!(e.undo(UndoScope::Edits), Err(EditError::Disk(_))));
    let received = e.receive((1..).zip(ben.take_outgoing()));
    assert!(matches!(received, Err(EditError::Disk(_))));
    assert_eq!((e.project(), e.document()), (&project, &document));
    assert_eq!((e.seen(), e.take_outgoing().len()), (0, 0));
    assert_eq!(e.unsent().count(), count);
    assert_eq!(e.undo_label(UndoScope::Edits), Some("Rename Track"));
    drop(e);
    assert_eq!(*open(&path).project(), project);
}

/// As a cloud drive or a backup does it. Windows lets nobody replace a file that is open.
#[cfg(unix)]
#[test]
fn a_song_whose_log_was_replaced_asks_for_save_as() {
    let scratch = Scratch::new("replaced");
    let path = scratch.project();
    let mut e = Editor::create(&path, person(0)).unwrap();
    e.rename_project("Older").unwrap();
    e.save().unwrap();
    let older = scratch.0.join("older.log");
    fs::copy(path.join("changes.log"), &older).unwrap();
    e.rename_project("Newer").unwrap();
    fs::rename(&older, path.join("changes.log")).unwrap();

    let error = e.save().unwrap_err();
    assert!(matches!(error, EditError::Unreadable(_)), "{error}");
    assert!(e.folder().unwrap().has_lost());
    assert_eq!(e.project().name(), "Newer");
    let copy = scratch.0.join("Copy.moss");
    e.save_as(&copy).unwrap();
    e.rename_project("After").unwrap();
    e.save().unwrap();
    drop(e);
    assert_eq!(open(&copy).project().name(), "After");
    assert_eq!(open(&path).project().name(), "Older");
}

#[cfg(unix)]
#[test]
fn a_failed_save_as_setup_leaves_the_name_free() {
    let scratch = Scratch::new("long-save-as");
    let original = scratch.project();
    let mut editor = Editor::create(&original, person(0)).unwrap();
    let copy = long_destination(&scratch, 0);
    fs::create_dir(&copy).unwrap();
    let too_long = fs::File::create(copy.join("lock")).unwrap_err();
    fs::remove_dir(&copy).unwrap();

    let Err(FolderError::Io(there, error)) = editor.save_as(&copy) else {
        panic!("expected an I/O error creating the copy's lock");
    };
    assert_eq!(there, copy);
    assert_eq!(error.raw_os_error(), too_long.raw_os_error());
    assert_eq!(
        copy.symlink_metadata().unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(editor.folder().unwrap().path(), original);
}

#[test]
fn a_failed_first_save_leaves_the_name_free() {
    use crate::project_folder::REFUSED;

    let scratch = Scratch::new("failed-first-save");
    let path = scratch.project();
    let mut editor = Editor::in_memory(person(0));
    let track = editor.audio_track();
    REFUSED.set(Some(0));
    let result = editor.save_as(&path);
    REFUSED.set(None);

    assert!(matches!(
        result,
        Err(FolderError::Io(_, error)) if error.kind() == ErrorKind::StorageFull
    ));
    assert_eq!(
        path.symlink_metadata().unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert!(editor.folder().is_none());
    editor.save_as(&path).unwrap();
    drop(editor);
    assert!(open(&path).project().track(track).is_some());
}

#[cfg(unix)]
#[test]
fn a_failed_save_as_leaves_a_replaced_log_in_place() {
    use crate::project_folder::{REFUSED, REPLACE_LOG_ON_REFUSAL};

    let scratch = Scratch::new("save-as-replaced-log");
    let path = scratch.project();
    let mut e = Editor::create(&path, person(0)).unwrap();
    let track = e.audio_track();
    e.rename_track(track, "Before").unwrap();
    e.save().unwrap();
    let earlier = fs::read(path.join("changes.log")).unwrap();
    e.rename_track(track, "Kept").unwrap();

    let copy = scratch.0.join("Copy.moss");
    let log = copy.join("changes.log");
    let replacement = scratch.0.join("Replacement.log");
    fs::write(&replacement, &earlier).unwrap();
    REPLACE_LOG_ON_REFUSAL.set(Some((replacement, log.clone())));
    REFUSED.set(Some(0));

    let result = e.save_as(&copy);
    REFUSED.set(None);
    assert!(matches!(
        result,
        Err(FolderError::Io(_, error)) if error.kind() == ErrorKind::StorageFull
    ));
    assert_eq!(fs::read(&log).unwrap(), earlier);
    assert_eq!(e.folder().unwrap().path(), path);
    assert_eq!(e.project().track(track).unwrap().name, "Kept");
}

#[cfg(unix)]
#[test]
fn a_song_whose_folder_was_renamed_is_still_saved() {
    let scratch = Scratch::new("renamed");
    let mut e = Editor::create(&scratch.project(), person(0)).unwrap();
    let new = scratch.0.join("New.moss");
    fs::rename(scratch.project(), &new).unwrap();
    e.rename_project("Kept").unwrap();
    e.save().unwrap();
    drop(e);
    assert_eq!(open(&new).project().name(), "Kept");
}

/// After an error, the system can have thrown away what it could not write, and the next flush
/// says nothing about that.
#[test]
fn a_flush_after_a_failed_one_writes_the_end_again() {
    use std::io::{Seek, SeekFrom, Write};

    let scratch = Scratch::new("flush");
    let path = scratch.project();
    let mut e = Editor::create(&path, person(0)).unwrap();
    let track = e.audio_track();
    e.save().unwrap();
    let confirmed = e.folder().unwrap().log_length();
    e.rename_track(track, "A").unwrap();
    e.folder_mut().unwrap().fail_next_flush();

    // What it reads back is not what was written.
    let log = path.join("changes.log");
    let written = fs::read(&log).unwrap();
    let put = |bytes: &[u8]| {
        let mut file = fs::File::options().write(true).open(&log).unwrap();
        file.seek(SeekFrom::Start(confirmed)).unwrap();
        file.write_all(bytes).unwrap();
    };
    let end = &written[confirmed as usize..];
    put(&vec![0; end.len()]);
    for _ in 0..2 {
        assert!(e.folder_mut().unwrap().flush().is_err());
    }
    put(end);
    e.folder_mut().unwrap().flush().unwrap();
    // From now on, the end that was damaged is not looked at any more.
    put(&vec![0; end.len()]);
    e.folder_mut().unwrap().flush().unwrap();
    put(end);

    // Also what an earlier Moss has written, if nobody knows what the disk said to that.
    drop(e);
    let mut e = open(&path);
    e.folder().unwrap().doubt_the_disk();
    put(&vec![0; end.len()]);
    assert!(e.folder_mut().unwrap().flush().is_err());
    put(end);
    e.rename_track(track, "B").unwrap();
    let later = e.folder().unwrap().flush_later();
    e.rename_track(track, "C").unwrap();
    std::thread::spawn(move || later.run())
        .join()
        .unwrap()
        .unwrap();
    let (project, length) = (e.project().clone(), e.folder().unwrap().log_length());
    drop(e);
    assert_eq!(fs::metadata(&log).unwrap().len(), length);
    assert_eq!(*open(&path).project(), project);
}

/// It covers less, so it says nothing about the rest that the failed one has tried.
#[test]
fn a_flush_that_was_planned_before_a_failed_one_writes_the_end_again() {
    let scratch = Scratch::new("early-flush");
    let mut e = Editor::create(&scratch.project(), person(0)).unwrap();
    let track = e.audio_track();
    let early = e.folder().unwrap().flush_later();
    let covered = e.folder().unwrap().log_length() as usize;
    e.rename_track(track, "A").unwrap();
    e.folder_mut().unwrap().fail_next_flush();
    let log = scratch.project().join("changes.log");
    let mut damaged = fs::read(&log).unwrap();
    damaged[covered..].fill(0);
    fs::write(&log, damaged).unwrap();
    assert!(early.run().is_err());
}

#[test]
#[ignore = "measures a large project on demand"]
fn automation_timings() {
    use std::time::Instant;
    for n in [100_000, 200_000] {
        let scratch = Scratch::new("automation-timings");
        let path = scratch.project();
        let mut e = Editor::create(&path, person(0)).unwrap();
        let track = e.audio_track();
        let of = crate::Automated::Volume(track);
        let points: Vec<_> = (0..n).map(|i| (i * 10, -(i % 24) as f64)).collect();
        e.add_points(of, &points).unwrap();
        let bytes = e.unsent().last().unwrap().to_bytes().len();
        e.save().unwrap();
        drop(e);
        let start = Instant::now();
        let mut e = open(&path);
        let load = start.elapsed();
        assert_eq!(e.project().points(of).len(), n as usize);
        let start = Instant::now();
        e.add_points(of, &[(n * 5 + 1, 1.0)]).unwrap();
        let add = start.elapsed();
        let start = Instant::now();
        for i in 1..=100 {
            e.set_volume(track, -f64::from(i) / 10.0).unwrap();
        }
        let fader = start.elapsed() / 100;
        eprintln!("{n} points, {bytes} bytes, open {load:?}, insert {add:?}, fader {fader:?}");
        assert_eq!(e.project().points(of).len(), n as usize + 1);
    }
}

#[test]
fn a_remote_clock_at_the_limit_cannot_make_the_next_edit_unreadable() {
    let scratch = Scratch::new("last-clock");
    let path = scratch.project();
    let mut e = Editor::create(&path, person(0)).unwrap();
    let mut remote = editor(1);
    remote
        .add_points(crate::Automated::Pan(TrackId::OUTPUT), &[(0, 0.25)])
        .unwrap();
    let mut last = remote.take_outgoing().pop().unwrap();
    last.id.time = 1 << 62;
    let incoming = Change::from_bytes(&last.to_bytes()).unwrap();
    e.receive([(1, incoming)]).unwrap();
    e.set_pan(TrackId::OUTPUT, 0.5).unwrap();
    let before = e.project().clone();
    drop(e);
    let e = open(&path);
    assert_eq!(e.project(), &before);
}

#[test]
#[ignore = "measures a large arrangement on demand"]
fn arrangement_timings() {
    use std::time::Instant;
    let scratch = Scratch::new("arrangement-timing");
    let mut e = Editor::create(&scratch.project(), person(0)).unwrap();
    let ids: Vec<_> = (0..20)
        .map(|_| e.add_song_section("", BAR).unwrap())
        .collect();
    let points: Vec<_> = (0..500).map(|i| (i * BAR / 25, -(i % 24) as f64)).collect();
    for _ in 0..100 {
        let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
        for i in 0..20 {
            e.add_midi_clip(track, i * BAR, BAR, "").unwrap();
        }
        e.add_points(crate::Automated::Volume(track), &points)
            .unwrap();
    }
    for i in [1, 19] {
        let start = Instant::now();
        e.group_within(4 * 1024 * 1024, "Move Section", |e| {
            e.move_song_sections(&[ids[i]], Some(ids[0]))
        })
        .unwrap();
        let elapsed = start.elapsed();
        let change = e.unsent().last().unwrap();
        eprintln!(
            "Moved section {} to position {}: {elapsed:?}, {} writes, {} bytes",
            i + 1,
            e.project()
                .song_sections()
                .iter()
                .position(|s| s.id == ids[i])
                .unwrap()
                + 1,
            change.writes.len(),
            change.to_bytes().len()
        );
        assert_eq!(e.project().clips().len(), 2000);
        assert!(change.writes.len() <= (i + 1) * 2600 + 401);
    }
}

#[test]
fn a_shared_arrangement_survives_reopening_and_an_older_reader() {
    use crate::{Document, Field, Value};
    let scratch = Scratch::new("arrangement");
    let path = scratch.project();
    let mut e = Editor::create(&path, person(0)).unwrap();
    let first = e.add_song_section("Verse", BAR).unwrap();
    let second = e.add_song_section("Chorus", BAR).unwrap();
    e.add_marker(BAR, "Vocal").unwrap();
    let before = e.project().clone();
    e.move_song_sections(&[second], Some(first)).unwrap();
    let after = e.project().clone();
    let mut old = Document::default();
    let mut forwarded = Document::default();
    for change in e.unsent() {
        let mut older = change.clone();
        for w in &mut older.writes {
            if w.field == Field::BIRTH
                && matches!(
                    w.value,
                    Value::Birth(
                        crate::project::value::Birth::Marker { .. }
                            | crate::project::value::Birth::SongSection { .. }
                    )
                )
            {
                let bytes = w.value.to_bytes();
                // Birth::Print had tag 16. Older readers keep later tags opaque.
                assert!(matches!(bytes[1], 17 | 18));
                w.value = Value::Raw(bytes.into());
            }
        }
        old.merge(&older);
        forwarded.merge(&Change::from_bytes(&older.to_bytes()).unwrap());
    }
    let p = Project::of(&old);
    assert!(p.markers().is_empty() && p.song_sections().is_empty());
    assert_eq!(Project::of(&forwarded), after);
    drop(e);
    let mut e = open(&path);
    assert_eq!(e.project(), &after);
    e.undo(UndoScope::Edits).unwrap();
    assert_eq!(e.project(), &before);
}

#[test]
fn opening_never_writes_through_metadata_links() {
    let scratch = Scratch::new("metadata-links");
    let path = scratch.project();
    drop(Editor::create(&path, person(0)).unwrap());
    let victim = scratch.0.join("private");
    fs::write(&victim, "untouched").unwrap();
    for name in ["local.new", "local-extra.new", "local-extra"] {
        if !symlink(&victim, &path.join(name)) {
            return;
        }
    }
    let mut editor = open(&path);
    editor
        .folder_mut()
        .unwrap()
        .update_local(|local| local.window_extra.push(1))
        .unwrap();
    assert_eq!(fs::read(&victim).unwrap(), b"untouched");
    for name in ["local", "local-extra"] {
        let meta = path.join(name).symlink_metadata().unwrap();
        assert!(meta.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        }
    }
}

/// Windows marks a folder that has an icon of its own as read-only, and writes into it all the
/// same.
#[cfg(windows)]
#[test]
fn a_song_in_a_folder_with_an_icon_is_edited_like_any_other() {
    let scratch = Scratch::new("read-only-folder");
    let path = scratch.project();
    let e = Editor::create(&path, person(0)).unwrap();
    let mark = |path: &Path, read_only| {
        let mut rights = path.metadata().unwrap().permissions();
        rights.set_readonly(read_only);
        fs::set_permissions(path, rights).unwrap();
    };
    mark(&path, true);
    let in_marked_folder = e.can_edit_by_itself();
    mark(&path, false);
    mark(&path.join("changes.log"), true);
    let with_marked_log = e.can_edit_by_itself();
    mark(&path.join("changes.log"), false);
    assert_eq!((in_marked_folder, with_marked_log), (true, false));
}

#[test]
fn opening_never_repairs_a_linked_log() {
    let scratch = Scratch::new("log-link");
    let path = scratch.project();
    drop(Editor::create(&path, person(0)).unwrap());
    let log = path.join("changes.log");
    let victim = scratch.0.join("outside");
    fs::rename(&log, &victim).unwrap();
    let mut bytes = fs::read(&victim).unwrap();
    bytes.extend(b"broken");
    fs::write(&victim, &bytes).unwrap();
    if !symlink(&victim, &log) {
        return;
    }
    assert!(Editor::open(&path, person(1)).is_err());
    assert_eq!(fs::read(victim).unwrap(), bytes);
}

#[test]
fn previewing_an_edit_leaves_the_document_history_and_pending_changes_alone() {
    let scratch = Scratch::new("preview");
    let path = scratch.project();
    let mut e = Editor::create(&path, person(0)).unwrap();
    let track = e.synth_track("Keys");
    let before = e.project().clone();
    let document = e.document().clone();
    let history = e.history().len();
    e.take_dirty();
    e.take_outgoing();
    for fails in [false, true] {
        let result = e.preview(|editor| {
            editor.chords(track, 0, BAR);
            if fails {
                return Err(EditError::Impossible("no room"));
            }
            Ok(())
        });
        if fails {
            assert!(result.is_err());
        } else {
            let (project, dirty) = result.unwrap();
            assert_eq!(project.performance(track).notes.len(), 4);
            assert_eq!(dirty.tracks, [track].into());
        }
        assert_eq!(e.history().len(), history);
        assert_eq!(e.project(), &before);
        assert_eq!(e.document(), &document);
        assert!(e.take_dirty().is_empty());
        assert!(e.take_outgoing().is_empty());
    }
    drop(e);
    assert_eq!(open(&path).document(), &document);
}
