//! Check edit and undo limits.

use std::fs;

use super::project_folder::Scratch;
use super::*;
use crate::{ChangeId, ChangeKind, EditError};

#[test]
fn an_existing_large_local_step_can_still_be_undone() {
    let mut e = editor(0);
    let name = "A".repeat(900);
    let track = e.add_track(TrackKind::Audio, &name, None).unwrap();
    e.rename_track(track, "Kick").unwrap();
    e.set_combined_undo_limit(800);
    // A single old edit cannot be split into smaller undo requests.
    e.undo(crate::UndoScope::Edits).unwrap();
    assert_eq!(e.project().track(track).unwrap().name, name);
}

#[test]
fn an_oversized_agent_undo_can_be_retried_one_step_at_a_time() {
    let path = Scratch::new("undo-size");
    let song = path.project();
    let log = song.join("changes.log");
    let mut e = Editor::create(&song, person(0)).unwrap();
    const LIMIT: usize = 800;
    e.set_combined_undo_limit(LIMIT);
    let agent = |task| crate::Agent {
        task,
        name: "Band".into(),
    };
    let mut ids = Vec::new();
    for task in 1..=2 {
        let track = e
            .add_track(TrackKind::Audio, &"A".repeat(450), None)
            .unwrap();
        e.set_agent(Some(agent(task)));
        e.group_within(LIMIT, "Short name", |e| e.rename_track(track, "Kick"))
            .unwrap();
        e.set_agent(None);
        ids.push(e.unsent().last().unwrap().id);
    }
    let before = fs::read(&log).unwrap();
    let project = e.project().clone();
    e.take_outgoing();
    let result = e.undo_agent_changes_checked(&ids, agent(3), &[1, 2], |_| Ok(()));
    assert!(matches!(result, Err(EditError::Impossible(_))));
    assert_eq!(e.project(), &project);
    assert!(e.take_outgoing().is_empty());
    assert_eq!(fs::read(&log).unwrap(), before);
    e.undo_agent_changes(&ids[1..], agent(4), 2).unwrap();
    e.undo_agent_changes(&ids[..1], agent(5), 1).unwrap();
    assert!(e.unsent().all(|c| c.to_bytes().len() <= LIMIT));
    let project = e.project().clone();
    drop(e);
    assert_eq!(
        Editor::open(&song, person(0)).unwrap().0.project(),
        &project
    );
}

#[test]
fn the_share_limit_includes_the_final_byte_of_an_arrangement_edit() {
    // Make the forward edit larger than its undo.
    let name = "A".repeat(256);
    let add = |e: &mut Editor| e.add_song_section(&name, BAR);
    let mut reference = editor(0);
    reference.group("Verse", add).unwrap();
    let bytes = reference.unsent().last().unwrap().to_bytes();

    let mut e = editor(0);
    let before = e.document().clone();
    let count = e.history_len();
    let result = e.group_within(bytes.len() - 1, "Verse", add);
    assert!(matches!(result, Err(EditError::Impossible(_))));
    assert_eq!(e.document(), &before);
    assert_eq!(e.history_len(), count);
    let mut e = editor(0);
    e.group_within(bytes.len(), "Verse", add).unwrap();
    assert_eq!(e.unsent().last().unwrap().to_bytes(), bytes);
}

#[test]
fn interrupted_local_and_keep_records_preserve_the_last_complete_edit() {
    let scratch = Scratch::new("crossing-log");
    let path = scratch.project();
    let log = path.join("changes.log");
    let mut e = Editor::create(&path, person(0)).unwrap();
    e.rename_project("Before").unwrap();
    let ids = e.unsent().map(|c| c.id).collect::<Vec<_>>();
    drop(e);

    // Reopening starts another writing session. Keep and Told have no music
    // of their own, but losing one must not hide the next edit.
    let mut e = Editor::open(&path, person(0)).unwrap().0;
    let mut ends = vec![fs::metadata(&log).unwrap().len() as usize];
    e.edit(ChangeKind::Kept(ids), "Keep Verse", |_| Ok(()))
        .unwrap();
    let last = e.unsent().last().unwrap().id;
    ends.push(fs::metadata(&log).unwrap().len() as usize);
    e.folder_mut().unwrap().told(ChangeId::MAIN, last).unwrap();
    drop(e);
    let bytes = fs::read(&log).unwrap();
    ends.push(bytes.len());
    // Here has an eight-byte session number, one tag and eight header bytes.
    ends.insert(1, ends[0] + 17);
    for (i, pair) in ends.windows(2).enumerate() {
        let (start, cut) = (pair[0], pair[1] - 1);
        assert_eq!(bytes[start + 8], [2, 0, 3][i]);
        fs::write(&log, &bytes[..cut]).unwrap();
        let (mut opened, repair) = Editor::open(&path, person(0)).unwrap();
        assert!(repair.is_some());
        assert_eq!(opened.project().name(), "Before");
        assert_eq!(opened.unsent().any(|c| c.id == last), i == 2);
        assert_eq!(fs::read(&log).unwrap(), &bytes[..start]);
        let backup = path.join(format!("changes.damaged-{}", i + 1));
        assert_eq!(fs::read(backup).unwrap(), &bytes[start..cut]);
        opened.rename_project("After").unwrap();
        drop(opened);
        let (opened, repair) = Editor::open(&path, person(0)).unwrap();
        assert!(repair.is_none());
        assert_eq!(opened.project().name(), "After");
    }
}

/// The change also has what its actions have written over. That counts before it is made.
#[test]
fn the_share_limit_includes_the_actions_of_a_request() {
    // Each action adds a track and renames so many of the last ones, so what is in the change
    // in the end belongs to many actions. The names are longer than their undo.
    let make = |limit: usize, renamed: &[usize]| {
        let mut e = editor(0);
        e.set_agent(Some(crate::Agent {
            task: 1,
            name: "Band".into(),
        }));
        let done = e.group_within(limit, "Tracks", |e| {
            let mut tracks = Vec::new();
            for (action, renamed) in renamed.iter().enumerate() {
                e.begin_action("add_track");
                let name = format!("{action:02}{}", "A".repeat(150));
                tracks.push(e.add_track(TrackKind::Audio, &name, None)?);
                for track in tracks.iter().rev().skip(1).step_by(2).take(*renamed) {
                    e.rename_track(*track, &name)?;
                }
            }
            Ok(())
        });
        done.map(|()| {
            let change = e.unsent().last().unwrap();
            assert_eq!(change.actions().len(), renamed.len());
            change.to_bytes().len()
        })
    };
    for renamed in [&[0; 40][..], &[1; 40], &[0, 3, 1, 5].repeat(10)] {
        let size = make(usize::MAX, renamed).unwrap();
        // The smallest limit that is enough.
        let (mut below, mut limit) = (0, 4 * size);
        while limit - below > 1 {
            let middle = (below + limit) / 2;
            match make(middle, renamed) {
                Ok(_) => limit = middle,
                Err(_) => below = middle,
            }
        }
        assert!(
            size <= limit,
            "{size} bytes with a limit of {limit}: {renamed:?}"
        );
    }
}

#[test]
fn the_combined_undo_limit_counts_which_actions_went() {
    let undo = |limit, together: bool| {
        let mut e = editor(0);
        let agent = |task| crate::Agent {
            task,
            name: "Band".into(),
        };
        let add = |e: &mut Editor, name| e.add_track(TrackKind::Audio, name, None).map(drop);
        e.set_agent(Some(agent(1)));
        add(&mut e, "L").unwrap();
        let first = e.unsent().last().unwrap().id;
        if !together {
            e.set_agent(Some(agent(2)));
            add(&mut e, "M").unwrap();
        }
        e.set_agent(Some(agent(3)));
        e.group_within(1024, "Tracks", |e| {
            if together {
                e.begin_action("add_track");
                add(e, "M")?;
                e.begin_action("add_track");
            }
            add(e, "R")
        })
        .unwrap();
        let ids = [e.unsent().last().unwrap().id, first];
        let before = e.project().clone();
        e.set_combined_undo_limit(limit);
        let result = if together {
            e.undo_agent_actions(&ids, agent(4), &[1, 3], &[2], |_| Ok(()))
        } else {
            e.undo_agent_changes_checked(&ids, agent(4), &[1, 3], |_| Ok(()))
        };
        if result.is_err() {
            assert_eq!(e.project(), &before);
        }
        result.map(|_| {
            let tracks = e.project().tracks_in_order();
            assert_eq!(tracks.len(), 1);
            assert_eq!(tracks[0].name, "M");
            let receipt = e.unsent().last().unwrap();
            assert_eq!(receipt.undone_actions().len(), usize::from(together));
            receipt.to_bytes().len()
        })
    };
    for together in [false, true] {
        let size = undo(usize::MAX, together).unwrap();
        assert!(matches!(
            undo(size - 1, together),
            Err(EditError::Impossible(_))
        ));
        assert_eq!(undo(size, together).unwrap(), size);
    }
}
