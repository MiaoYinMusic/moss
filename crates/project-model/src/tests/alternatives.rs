//! Several versions of a song beside each other, alone and together.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::Path;

use super::project_folder::{Scratch, without_records};
use super::*;
use crate::alternatives::with_largest;
use crate::change::MixEdit;
use crate::project_folder::{ProjectFolder, read_log};
use crate::{
    Agent, AllSongs, Alternative, ChangeId, ChangeKind, ClipTarget, ControlKind, Document,
    EditError, FolderError, NEWEST_FORMAT, NewControl, Outcome, UndoScope,
};

pub(super) fn session(index: usize) -> u64 {
    (100 + index as u64) << 40
}

fn create(path: &Path, index: usize) -> Editor {
    Editor::create_with(path, person(index), session(index), Clock::fixed(1_000_000)).unwrap()
}

/// Closes the project and opens it again, as `Editor::open` does with another session.
fn reopen(e: Editor, times: u64) -> (Editor, Option<String>) {
    let path = e.folder().unwrap().path().to_owned();
    let (me, session) = (e.project().person(e.me()).unwrap().clone(), e.session());
    drop(e);
    let session = session + ((10 * times) << 40);
    Editor::open_with(&path, me, session, Clock::fixed(1_000_000)).unwrap()
}

fn labels(e: &Editor) -> Vec<String> {
    e.history().into_iter().map(|line| line.label).collect()
}

/// Ben saves a copy of the song that Anna shares with him, goes on in it another day, and shares
/// that one, too.
#[test]
fn the_history_of_a_copy_says_who_knew_what() {
    let scratch = Scratch::new("copy-mixer-edits");
    let mut band = band(&scratch, 2);
    let track = plain_track(&mut band.editors[0]);
    band.sync_all();
    for (who, db) in [(0, -6.0), (1, -3.0), (0, -4.0)] {
        band.editors[who].set_volume(track, db).unwrap();
        band.sync_all();
    }
    let check = |e: &Editor| {
        let edits = e.mixer_edits();
        let history = e.history();
        let moved = history.iter().filter_map(|step| edits.get(&step.id));
        let moved: Vec<_> = moved.flatten().map(|it| (it.from, it.to)).collect();
        assert_eq!(
            moved,
            [(0.0, -6.0), (-6.0, -3.0), (-3.0, -4.0), (-4.0, -1.0)]
        );
        assert!(e.conflicts().is_empty());
    };
    let mut ben = band.editors.remove(1);
    ben.save_as(&scratch.0.join("Copy.moss")).unwrap();
    let (mut ben, _) = reopen(ben, 1);
    ben.set_volume(track, -1.0).unwrap();
    check(&ben);
    // The new server has got only a part of it at first.
    let mut band = Band::new(2);
    for change in ben.unsent().cloned().collect::<Vec<_>>() {
        band.server.push(change);
        let news = (1..).zip(band.server.iter().cloned());
        ben.receive(news.skip(ben.seen() as usize)).unwrap();
        check(&ben);
    }
    band.sync(0);
    check(&band.editors[0]);
}

/// One on which everybody can play.
pub(super) fn plain_track(e: &mut Editor) -> TrackId {
    e.add_track(TrackKind::Instrument, "", None).unwrap()
}

/// People with folders, so that they can have alternatives.
pub(super) fn band(scratch: &Scratch, size: usize) -> Band {
    let create = |i| create(&scratch.0.join(format!("{i}.moss")), i);
    Band {
        editors: (0..size).map(create).collect(),
        server: Vec::new(),
    }
}

#[test]
fn an_alternative_begins_with_the_song_and_goes_its_own_way() {
    let scratch = Scratch::new("alternative");
    let mut e = create(&scratch.project(), 0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    let before = e.document().clone();

    let slow = e.new_alternative(" Slow ").unwrap();
    assert_eq!(e.alternative(), slow);
    assert_eq!(e.document(), &before);
    e.delete_clips(&[clip]).unwrap();
    e.rename_track(track, "Lead").unwrap();
    let in_slow = (e.document().clone(), labels(&e));

    e.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(e.document(), &before);
    assert_eq!(e.project().tracks_in_order()[0].name, "Inst 1");
    assert_eq!(labels(&e).last().unwrap(), "New Alternative “Slow”");
    e.rename_clips(&[clip], "Verse").unwrap();
    let in_main = e.document().clone();

    let names: Vec<_> = e.alternatives().into_iter().map(|it| it.name).collect();
    assert_eq!(names, ["Main", "Slow"]);
    e.open_alternative(slow).unwrap();
    assert_eq!((e.document(), &labels(&e)), (&in_slow.0, &in_slow.1));
    assert_eq!(e.look_into(ChangeId::MAIN).unwrap().document(), &in_main);
    check(&e);
}

#[test]
fn undo_and_redo_are_about_the_open_alternative() {
    let scratch = Scratch::new("alternative-undo");
    let mut e = create(&scratch.project(), 0);
    let track = e.synth_track("Serum");
    let clip = e.chords(track, 0, BAR);
    e.rename_clips(&[clip], "Verse").unwrap();
    let slow = e.new_alternative("Slow").unwrap();
    e.rename_track(track, "Lead").unwrap();
    e.open_alternative(ChangeId::MAIN).unwrap();
    // What was done before belongs to both, and each takes it back for itself.
    assert_eq!(e.undo(UndoScope::Edits).unwrap(), "Rename Region");
    assert_eq!(e.project().clip(clip).unwrap().name, "Chords");

    e.open_alternative(slow).unwrap();
    assert_eq!(e.project().clip(clip).unwrap().name, "Verse");
    assert!(e.redo(UndoScope::Edits).is_err());
    assert_eq!(e.undo(UndoScope::Edits).unwrap(), "Rename Track");
    assert_eq!(e.undo(UndoScope::Edits).unwrap(), "Rename Region");
    assert_eq!(e.redo(UndoScope::Edits).unwrap(), "Rename Region");
    e.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(e.redo(UndoScope::Edits).unwrap(), "Rename Region");
    check(&e);
}

#[test]
fn an_alternative_inherits_only_the_skips_before_its_beginning() {
    let scratch = Scratch::new("alternative-skip-undo");
    let mut e = create(&scratch.project(), 0);
    let scope = UndoScope::Edits;
    let track = plain_track(&mut e);
    let added = e.next_undo(scope).unwrap();
    e.rename_track(track, "Lead").unwrap();
    let renamed = e.next_undo(scope).unwrap();
    let slow = e.new_alternative("Slow").unwrap();

    e.open_alternative(ChangeId::MAIN).unwrap();
    e.skip_undo(scope).unwrap();
    let fast = e.new_alternative("Fast").unwrap();
    assert_eq!(e.next_undo(scope), Some(added));

    e.open_alternative(slow).unwrap();
    assert_eq!(e.next_undo(scope), Some(renamed));
    e.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(e.next_undo(scope), Some(added));
    e.open_alternative(fast).unwrap();
    assert_eq!(e.next_undo(scope), Some(added));

    e.save_as(&scratch.0.join("Copy.moss")).unwrap();
    let before_skip = e.read_alternative(fast).unwrap();
    e.skip_undo(scope).unwrap();
    e.go_to(before_skip).unwrap();
    assert_eq!(e.next_undo(scope), None);
    let (e, repaired) = reopen(e, 1);
    assert_eq!(repaired, None);
    assert_eq!((e.alternative(), e.next_undo(scope)), (fast, None));
}

#[test]
fn a_fork_received_late_does_not_inherit_a_local_skip() {
    let scratch = Scratch::new("received-alternative-skip-undo");
    let mut band = band(&scratch, 2);
    let scope = UndoScope::Edits;
    let anna = &mut band.editors[0];
    let track = plain_track(anna);
    let added = anna.next_undo(scope).unwrap();
    anna.rename_track(track, "Lead").unwrap();
    let renamed = anna.next_undo(scope).unwrap();
    band.sync_all();

    let slow = band.editors[1].new_alternative("Slow").unwrap();
    band.editors[0].skip_undo(scope).unwrap();
    band.sync_all_in_main();

    let anna = &mut band.editors[0];
    assert_eq!(anna.next_undo(scope), Some(added));
    anna.open_alternative(slow).unwrap();
    assert_eq!(anna.next_undo(scope), Some(renamed));
    let fast = anna.new_alternative("Fast").unwrap();
    let (anna, repaired) = reopen(band.editors.remove(0), 1);
    assert_eq!(repaired, None);
    assert_eq!(anna.alternative(), fast);
    assert_eq!(anna.next_undo(scope), Some(renamed));
}

#[test]
fn the_same_alternative_is_open_after_a_restart() {
    let scratch = Scratch::new("alternative-restart");
    let mut e = create(&scratch.project(), 0);
    let track = e.synth_track("Serum");
    let slow = e.new_alternative("Slow").unwrap();
    e.rename_track(track, "Lead").unwrap();
    let is_same = |e: &Editor, other: &Editor| {
        assert_eq!(e.alternative(), other.alternative());
        assert_eq!(e.alternatives(), other.alternatives());
        assert_eq!(e.document(), other.document());
        assert_eq!(e.project(), other.project());
        assert_eq!(e.history(), other.history());
        assert!(e.unsent().eq(other.unsent()));
    };
    let as_it_was = e.look_into(slow).unwrap();
    is_same(&e, &as_it_was);
    let (mut e, repaired) = reopen(e, 1);
    assert_eq!(repaired, None);
    is_same(&e, &as_it_was);
    assert_eq!(e.undo(UndoScope::Edits).unwrap(), "Rename Track");

    e.open_alternative(ChangeId::MAIN).unwrap();
    let as_it_was = e.look_into(ChangeId::MAIN).unwrap();
    is_same(&reopen(e, 2).0, &as_it_was);
}

#[test]
fn alternatives_are_renamed_deleted_and_restored() {
    let scratch = Scratch::new("alternative-list");
    let mut e = create(&scratch.project(), 0);
    let slow = e.new_alternative("Slow").unwrap();
    e.rename_alternative(slow, "Slower").unwrap();
    e.rename_alternative(slow, "Slower ").unwrap();
    e.restore_alternative(slow).unwrap();
    e.delete_alternative(slow).unwrap();
    e.delete_alternative(slow).unwrap();
    assert_eq!(e.alternative(), slow, "whoever is there can stay");
    let gone = e.alternatives().pop().unwrap();
    assert_eq!((gone.name.as_str(), gone.is_gone), ("Slower", true));
    assert_eq!(e.alternative_deleted_by(slow), Some(e.me()));
    let in_main = e.look_into(ChangeId::MAIN).unwrap();
    assert_eq!(in_main.alternative_deleted_by(slow), Some(e.me()));
    e.audio_track();
    e.restore_alternative(slow).unwrap();
    assert_eq!(e.alternative_deleted_by(slow), None);
    e.open_alternative(ChangeId::MAIN).unwrap();
    assert!(!e.alternatives().pop().unwrap().is_gone);
    assert_eq!(e.alternative_deleted_by(slow), None);
    // This is all that an older Moss shows of it.
    assert_eq!(
        labels(&e)[1..],
        [
            "New Alternative “Slow”",
            "Rename Alternative “Slow” to “Slower”",
            "Delete Alternative “Slower”",
            "Restore Alternative “Slower”",
        ]
    );
    assert!(e.undo(UndoScope::Everything).is_err());
}

/// Ben has joined later, and was never in it.
#[test]
fn somebody_has_a_name_in_an_alternative_that_began_before_they_came() {
    let scratch = Scratch::new("name-of-main");
    let mut band = band(&scratch, 2);
    let slow = band.editors[0].new_alternative("Slow").unwrap();
    let ben = person(1).id;
    let name = |band: &Band| band.editors[0].name_of(ben);
    assert_eq!(name(&band), "somebody else", "nobody knows him yet");
    (0..2).for_each(|_| (0..2).for_each(|who| band.sync(who)));
    assert_eq!(band.editors[0].alternative(), slow);
    assert!(band.editors[0].project().person(ben).is_none());
    assert_eq!(name(&band), "Ben");
    let me = Person {
        name: "Benjamin".into(),
        ..person(1)
    };
    band.editors[1].introduce(&me).unwrap();
    (0..2).rev().for_each(|who| band.sync(who));
    assert_eq!(name(&band), "Benjamin");
}

/// Whoever joins introduces themselves before anything comes, and the server numbers that last.
#[test]
fn a_copy_is_whole_when_its_first_change_has_a_number() {
    let scratch = Scratch::new("whole");
    let mut band = band(&scratch, 2);
    band.editors[0].audio_track();
    band.sync(0);
    assert!(band.editors[0].has_joined());
    let [anna, ben] = &mut band.editors[..] else {
        unreachable!()
    };
    let song = (1..).zip(band.server.iter().cloned());
    ben.receive(song.clone().take(1)).unwrap();
    assert!(!ben.has_joined());
    let (mut ben, _) = reopen(std::mem::replace(ben, editor(1)), 1);
    ben.receive(song.skip(1)).unwrap();
    assert!(!ben.has_joined(), "others can have done more before");
    let mine: Vec<_> = ben.unsent().cloned().collect();
    ben.receive((3..).zip(mine)).unwrap();
    assert!(ben.has_joined());

    // The next server gives out other numbers, but nothing is missing.
    anna.leave_server().unwrap();
    assert!(anna.seen() == 0 && anna.has_joined());
}

#[test]
fn a_copy_with_an_acknowledged_introduction_still_needs_the_earlier_history() {
    let scratch = Scratch::new("join-with-a-gap");
    let mut band = band(&scratch, 2);
    band.editors[0].audio_track();
    band.sync(0);

    let ben = &mut band.editors[1];
    let introduction = ben.unsent().next().unwrap().id;
    ben.acknowledged(introduction, 3).unwrap();
    let (mut ben, _) = reopen(std::mem::replace(ben, editor(1)), 1);
    assert_eq!(ben.seen(), 0);
    assert!(!ben.has_joined());
    ben.receive((1..).zip(band.server.iter().cloned())).unwrap();
    assert_eq!(ben.seen(), 3);
    assert!(ben.has_joined());
}

#[test]
fn what_is_not_possible_leaves_no_trace() {
    let mut e = editor(0);
    let error = e.new_alternative("Slow").unwrap_err();
    assert!(error.to_string().starts_with("save the project first"));
    assert_eq!((e.alternatives().len(), e.unsent().count()), (1, 1));

    let scratch = Scratch::new("alternative-refused");
    let mut e = create(&scratch.project(), 0);
    let slow = e.new_alternative("Slow").unwrap();
    let count = e.unsent().count();
    assert!(e.new_alternative("  ").is_err());
    assert!(e.rename_alternative(slow, "").is_err());
    assert!(e.rename_alternative(ChangeId::MAIN, "First").is_err());
    assert!(e.delete_alternative(ChangeId::MAIN).is_err());
    let nowhere = ChangeId::from_bytes([7; 16]);
    assert!(e.open_alternative(nowhere).is_err());
    assert!(e.rename_alternative(nowhere, "A").is_err());
    e.group("Edit", |e| {
        assert!(e.new_alternative("A").is_err());
        assert!(e.open_alternative(ChangeId::MAIN).is_err());
        assert!(e.rename_alternative(slow, "A").is_err());
        Ok(())
    })
    .unwrap();
    assert_eq!(e.unsent().count(), count);

    let log = || std::fs::read(scratch.project().join("changes.log")).unwrap();
    let before = log();
    e.check_disk().unwrap();
    assert_eq!(log(), before);
    e.folder_mut().unwrap().break_log();
    assert!(matches!(e.check_disk(), Err(EditError::Disk(_))));
    assert!(matches!(e.new_alternative("A"), Err(EditError::Disk(_))));
    assert!(matches!(
        e.open_alternative(ChangeId::MAIN),
        Err(EditError::Disk(_))
    ));
    assert_eq!(e.alternative(), slow);
    assert_eq!((e.alternatives().len(), e.unsent().count()), (2, count));
    let (e, _) = reopen(e, 1);
    assert_eq!((e.alternative(), e.unsent().count()), (slow, count));
}

#[test]
fn an_older_moss_does_not_show_what_was_done_elsewhere() {
    let scratch = Scratch::new("alternative-old");
    let mut e = create(&scratch.project(), 0);
    let track = e.synth_track("Serum");
    e.new_alternative("Slow").unwrap();
    e.chords(track, 0, BAR);
    e.undo(UndoScope::Edits).unwrap();
    e.save().unwrap();
    let main = e.look_into(ChangeId::MAIN).unwrap();

    // It takes every change as it comes.
    let mut old = Editor::empty(person(0).id, 1, Clock::fixed(1_000_000));
    for change in e.unsent() {
        let bytes = change.to_bytes();
        let read = Change::from_bytes(&bytes).unwrap();
        assert_eq!(read.to_bytes(), bytes);
        let is_in_main = main.history.step(change.id).is_some();
        if !is_in_main {
            assert_eq!(bytes[0], 1);
            assert!(read.is_empty() && !read.is_looked_after() && read.author.agent.is_none());
            assert_eq!(read.kind, ChangeKind::Automatic);
        }
        // Or it would think that I have looked at Main since what came before.
        let says_who = read.author.person != PersonId::from_raw(0);
        assert_eq!(says_who, is_in_main && !read.is_of_list());
        old.merge(read, &mut Vec::new());
    }
    assert_eq!(old.document(), main.document());
    // Only this Moss knows who has changed the list.
    let mut shown = main.history();
    let of_list = shown.last_mut().unwrap();
    assert_eq!(of_list.label, "New Alternative “Slow”");
    assert_eq!(of_list.author.person, person(0).id);
    of_list.author.person = PersonId::from_raw(0);
    assert_eq!(old.history(), shown);
    assert!(old.history.steps.len() > main.history.steps.len());
}

#[test]
fn what_comes_later_belongs_only_to_the_alternative_where_it_was_made() {
    let scratch = Scratch::new("alternative-late");
    let mut band = band(&scratch, 2);
    let track = plain_track(&mut band.editors[0]);
    band.sync_all();
    // The second one works on without a connection.
    let clip = band.editors[1].chords(track, 0, BAR);
    let slow = band.editors[0].new_alternative("Slow").unwrap();
    let other = band.editors[0].chords(track, BAR, BAR);
    let before = band.editors[0].document().clone();
    band.sync(1);
    band.sync(0);
    band.sync(1);
    assert_eq!(band.editors[0].document(), &before);
    assert!(band.editors[1].project().clip(clip).is_some());
    assert!(band.editors[1].project().clip(other).is_none());

    for e in &mut band.editors {
        e.open_alternative(slow).unwrap();
    }
    band.sync_all();
    assert!(band.editors[1].project().clip(clip).is_none());
    assert!(band.editors[1].project().clip(other).is_some());
    for e in &mut band.editors {
        e.open_alternative(ChangeId::MAIN).unwrap();
    }
    band.sync_all();
    assert!(band.editors[0].project().clip(clip).is_some());
}

#[test]
fn everybody_there_has_a_name_in_the_alternative() {
    let scratch = Scratch::new("alternative-person");
    let mut band = band(&scratch, 2);
    let slow = band.editors[0].new_alternative("Slow").unwrap();
    band.sync_all_in_main();
    let ben = person(1);
    assert_eq!(band.editors[0].project().person(ben.id), None);
    band.editors[1].open_alternative(slow).unwrap();
    assert_eq!(band.editors[1].project().person(ben.id), Some(&ben));
    band.sync_all();
    assert_eq!(band.editors[0].project().person(ben.id), Some(&ben));
}

#[test]
fn an_agent_does_not_introduce_me_in_an_alternative() {
    let scratch = Scratch::new("alternative-introduced");
    let mut band = band(&scratch, 2);
    let slow = band.editors[0].new_alternative("Slow").unwrap();
    band.sync_all_in_main();
    let ben = &mut band.editors[1];
    let agent = Agent {
        name: "Band".into(),
        task: 5,
    };
    ben.set_agent(Some(agent.clone()));
    ben.open_alternative(slow).unwrap();
    let introduced = ben.history.steps.last().unwrap();
    assert_eq!(introduced.change.label, "Introduce");
    assert_eq!(introduced.change.author.agent, None);
    assert_eq!(ben.agent, Some(agent));
}

impl Band {
    /// Without comparing them: they are in different alternatives.
    fn sync_all_in_main(&mut self) {
        for _ in 0..2 {
            (0..self.editors.len()).for_each(|index| self.sync(index));
        }
    }
}

#[test]
fn an_alternative_of_an_alternative_has_what_its_maker_heard() {
    let scratch = Scratch::new("alternative-nested");
    let mut e = create(&scratch.project(), 0);
    let track = e.synth_track("Serum");
    let slow = e.new_alternative("Slow").unwrap();
    let a = e.chords(track, 0, BAR);
    let slower = e.new_alternative("Slower").unwrap();
    let b = e.chords(track, BAR, BAR);
    e.open_alternative(slow).unwrap();
    let c = e.chords(track, 2 * BAR, BAR);
    let there = |e: &Editor| [a, b, c].map(|clip| e.project().clip(clip).is_some());
    assert_eq!(there(&e), [true, false, true]);
    e.open_alternative(slower).unwrap();
    assert_eq!(there(&e), [true, true, false]);
    e.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(there(&e), [false, false, false]);
}

#[test]
fn a_copy_has_all_alternatives_and_the_new_name_in_each() {
    let scratch = Scratch::new("alternative-copy");
    let mut e = create(&scratch.project(), 0);
    e.rename_project("First").unwrap();
    let track = e.synth_track("Serum");
    let slow = e.new_alternative("Slow").unwrap();
    let gone = e.new_alternative("Gone").unwrap();
    e.delete_alternative(gone).unwrap();
    e.open_alternative(slow).unwrap();
    e.chords(track, 0, BAR);
    let count = e.unsent().count();
    let copy = scratch.0.join("Copy.moss");

    // If it fails, the original goes on as if nothing had been tried.
    fs::create_dir(&copy).unwrap();
    assert!(e.save_as(&copy).is_err());
    fs::remove_dir(&copy).unwrap();
    assert_eq!(e.unsent().count(), count);

    e.save_as(&copy).unwrap();
    assert_eq!(e.alternative(), slow);
    assert_eq!(e.unsent().count(), count + 3);
    let unsent: Vec<_> = e.unsent().cloned().collect();
    let as_it_was = e.look_into(slow).unwrap();
    assert_eq!(e.document(), as_it_was.document());
    let (mut e, _) = reopen(e, 1);
    assert_eq!(e.alternative(), slow);
    assert!(e.unsent().eq(&unsent));
    for id in [slow, gone, ChangeId::MAIN] {
        e.open_alternative(id).unwrap();
        assert_eq!(e.project().name(), "Copy");
        assert!(e.undo(UndoScope::Everything).is_ok());
    }
    let (original, _) = Editor::open(&scratch.project(), person(0)).unwrap();
    assert_eq!(original.unsent().count(), count);
    assert_eq!(original.project().name(), "First");
}

/// Otherwise it would have changes that the original has taken back again, and later ones would
/// get the same ids.
#[test]
fn a_copy_is_not_made_within_a_gesture() {
    let scratch = Scratch::new("alternative-copy-within");
    let mut e = create(&scratch.project(), 0);
    e.new_alternative("Slow").unwrap();
    // It has this name already, so nothing else refuses it.
    e.rename_project("Song").unwrap();
    fs::create_dir(scratch.0.join("Other")).unwrap();
    let copy = scratch.0.join("Other/Song.moss");
    let before = e.unsent().count();
    let tried = e.preview(|e| match e.save_as(&copy) {
        Ok(()) => Ok(()),
        Err(_) => Err(EditError::Impossible("refused")),
    });
    assert_eq!(tried.unwrap_err().to_string(), "refused");
    let within = e.with_groups(true, &Default::default(), |e| e.save_as(&copy));
    assert!(within.is_err() && !copy.exists());
    assert_eq!(e.unsent().count(), before);
    e.save_as(&copy).unwrap();
}

/// What is half done would end in the other song.
#[test]
fn nobody_goes_to_another_one_within_a_gesture() {
    let scratch = Scratch::new("alternative-within");
    let mut e = create(&scratch.project(), 0);
    let slow = e.new_alternative("Slow").unwrap();
    let mut there = Some(e.read_alternative(ChangeId::MAIN).unwrap());
    let log = || fs::read(scratch.project().join("changes.log")).unwrap();
    let before = (e.project().clone(), log());
    let within = "finish what you are doing first";
    let mut refused = 0;
    e.preview(|e| {
        e.rename_project("Other")?;
        for tried in [
            e.go_to(there.take().unwrap()),
            e.open_alternative(ChangeId::MAIN),
            e.open_alternative(slow),
            e.new_alternative("Another").map(|_| ()),
            e.rename_alternative(slow, "Fast"),
        ] {
            assert!(tried.unwrap_err().to_string().contains(within));
            refused += 1;
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(refused, 5);
    assert_eq!((e.project().clone(), log()), before);
    assert_eq!(e.alternative(), slow);
}

#[test]
fn a_template_has_only_the_alternative_that_is_open() {
    let scratch = Scratch::new("alternative-template");
    let mut e = create(&scratch.project(), 0);
    let track = plain_track(&mut e);
    e.new_alternative("Slow").unwrap();
    e.rename_track(track, "Lead").unwrap();
    e.open_alternative(ChangeId::MAIN).unwrap();
    e.rename_track(track, "Pad").unwrap();
    let slow = e.alternatives()[1].id;
    e.open_alternative(slow).unwrap();

    let path = scratch.0.join("Rock.moss");
    let files = e.folder().unwrap().files();
    let snapshot = e.snapshot().unwrap();
    snapshot
        .write(&path, "Rock", "Save as Template", &files, false)
        .unwrap();
    let (new, repaired) = Editor::open(&path, person(1)).unwrap();
    assert_eq!(repaired, None);
    assert_eq!(new.project().tracks_in_order()[0].name, "Lead");
    assert_eq!(new.alternatives().len(), 1);
    let log = fs::read(path.join("changes.log")).unwrap();
    let has = |text: &str| log.windows(text.len()).any(|it| it == text.as_bytes());
    assert!(has("Lead") && !has("Slow") && !has("Pad"));
}

#[test]
fn a_new_server_gets_all_alternatives_in_the_order_of_the_old_one() {
    let scratch = Scratch::new("alternative-server");
    let mut band = band(&scratch, 2);
    let track = plain_track(&mut band.editors[0]);
    let slow = band.editors[0].new_alternative("Slow").unwrap();
    band.editors[0].chords(track, 0, BAR);
    band.sync_all_in_main();
    band.editors[1].chords(track, 0, BAR);
    band.editors[1].open_alternative(slow).unwrap();
    band.sync_all();
    let old = std::mem::take(&mut band.server);
    for e in &mut band.editors {
        assert_eq!((e.seen(), e.unsent().count()), (old.len() as u64, 0));
        e.leave_server().unwrap();
        assert!(e.unsent().eq(&old));
    }
    band.editors[0].audio_track();
    let (e, _) = reopen(band.editors.remove(0), 1);
    assert!(e.awaits_numbers() && e.unsent().take(old.len()).eq(&old));
    band.editors.insert(0, e);
    let all: Vec<_> = band.editors[0].unsent().cloned().collect();
    for (id, number) in all.iter().map(|change| change.id).zip(1..) {
        band.editors[0].acknowledged(id, number).unwrap();
    }
    band.server = all;
    assert!(!band.editors[0].awaits_numbers());
    band.sync_all();
}

/// Anna shares a song in which only Ben works in “Slow”.
fn slow_of_ben(scratch: &Scratch) -> (Band, ChangeId) {
    let mut band = band(scratch, 2);
    let track = plain_track(&mut band.editors[0]);
    band.sync_all();
    let ben = &mut band.editors[1];
    let slow = ben.new_alternative("Slow").unwrap();
    ben.open_alternative(ChangeId::MAIN).unwrap();
    ben.rename_alternative(slow, "Slower").unwrap();
    ben.open_alternative(slow).unwrap();
    ben.rename_track(track, "Lead").unwrap();
    (band, slow)
}

/// Moss has written a change of Ben's, and then the disk was full or the power was gone.
#[test]
fn what_has_lost_its_number_gets_it_again() {
    let scratch = Scratch::new("alternative-number-lost");
    let (mut band, _) = slow_of_ben(&scratch);
    band.sync_all_in_main();
    let anna = band.editors.remove(0);
    let log = anna.folder().unwrap().path().join("changes.log");
    // Since 0.2.15, the two are written together.
    let mut bytes = without_records(&fs::read(&log).unwrap(), &[8]);
    let ends = (8..bytes.len()).map(|cut| read_log(&bytes[..cut]).unwrap().length);
    let end = ends.max().unwrap();
    bytes.truncate(end);
    fs::write(&log, bytes).unwrap();
    let (anna, _) = reopen(anna, 1);
    assert_eq!(anna.unsent().count(), 1);
    band.editors.insert(0, anna);
    band.sync(0);
    let anna = &band.editors[0];
    assert_eq!(
        (anna.unsent().count(), anna.seen()),
        (0, band.server.len() as u64)
    );
}

/// Two people move sections at the same time, and somebody makes an alternative of that before
/// the later one is taken back.
fn crossed(scratch: &Scratch) -> (Band, ChangeId, ChangeId) {
    let mut band = band(scratch, 2);
    let e = &mut band.editors[0];
    for name in ["Intro", "Verse", "Chorus"] {
        e.add_song_section(name, BAR).unwrap();
    }
    band.sync_all();
    for e in &mut band.editors {
        e.settle_crossings().unwrap();
        let sections: Vec<_> = e.project().song_sections().iter().map(|s| s.id).collect();
        let who = usize::from(e.me() == person(1).id);
        e.move_song_sections(&sections[2 - who..][..1], Some(sections[0]))
            .unwrap();
    }
    let loser = band.editors[1].unsent().last().unwrap().id;
    (0..2).for_each(|who| band.sync(who));
    band.sync(0);
    let slow = band.editors[0].new_alternative("Slow").unwrap();
    band.sync(0);
    band.sync(1);
    (band, loser, slow)
}

/// Each in the alternative that they have open.
fn settle(band: &mut Band) -> Vec<Vec<String>> {
    let mut told = vec![Vec::new(); band.editors.len()];
    let is_settled = |e: &Editor| e.is_settled() && e.awaited().is_empty();
    for _ in 0..20 {
        for (who, told) in told.iter_mut().enumerate() {
            let met = band.editors[who].settle_crossings().unwrap().into_iter();
            told.extend(met.map(|met| met.text));
            band.sync(who);
        }
        if band.editors.iter().all(is_settled) {
            let ids: HashSet<_> = band.server.iter().map(|change| change.id).collect();
            assert_eq!(ids.len(), band.server.len(), "an id was given twice");
            return told;
        }
    }
    panic!("they never come to an end");
}

/// By which change this one is taken back there.
fn taken_back_by(e: &Editor, id: ChangeId, there: ChangeId) -> Option<ChangeId> {
    let there = e.look_into(there).unwrap();
    assert!(there.history.step(id).is_some());
    let place = there.history.taken_back.get(&id)?;
    Some(there.history.steps[*place].change.id)
}

fn go_to(band: &mut Band, id: ChangeId) {
    for e in &mut band.editors {
        e.open_alternative(id).unwrap();
    }
}

/// The server drops a change whose id it has already.
#[test]
fn an_edit_is_taken_back_in_each_alternative_with_an_id_of_its_own() {
    for slow_first in [false, true] {
        let scratch = Scratch::new("alternative-crossed");
        let (mut band, loser, slow) = crossed(&scratch);
        let mut order = [ChangeId::MAIN, slow];
        if slow_first {
            order.reverse();
        }
        for id in order {
            assert_eq!(taken_back_by(&band.editors[1], loser, id), None);
            go_to(&mut band, id);
            settle(&mut band);
            band.sync_all();
        }
        let back = band.server.iter().filter(|c| c.id.is_behind(loser));
        assert_eq!(back.count(), 2);
        // In Main, 0.2.10 takes the first id without looking whether it is free.
        let session = band.editors[1].session();
        for e in &band.editors {
            let by = |id| taken_back_by(e, loser, id);
            assert_eq!(by(ChangeId::MAIN), loser.behind(0, session));
            assert_eq!(by(slow), loser.behind(1, session));
        }
        // Nobody does it again later.
        let count = band.server.len();
        for id in order {
            for who in 0..2 {
                let (e, _) = reopen(band.editors.remove(who), 1);
                band.editors.insert(who, e);
            }
            go_to(&mut band, id);
            settle(&mut band);
            band.sync_all();
        }
        assert_eq!(band.server.len(), count);
    }
}

/// There are 4,095 ids for that. After these, both stay and both are told.
#[test]
fn what_cannot_be_taken_back_any_more_stays() {
    let scratch = Scratch::new("alternative-no-id");
    let (mut band, slow) = joined(&scratch);
    band.sync(1);
    let ben = &mut band.editors[1];
    let mut joins = ben.history.steps.iter().map(|step| &step.change);
    let loser = joins.rfind(|it| it.label == "Join Regions" && it.author.person == ben.me());
    let loser = loser.unwrap().clone();
    // In one that has not come yet.
    let nowhere = ben.new_change(ChangeKind::Edit, "").unwrap().id;
    let back = |nth| {
        let id = loser.id.behind(nth, 7).unwrap();
        let kind = ChangeKind::Undo(vec![loser.id]);
        Change::new(id, loser.author.clone(), kind, "Take Back").pack(nowhere)
    };
    let seen = ben.seen();
    ben.receive((seen + 1..).zip((1..4095).map(back))).unwrap();
    ben.open_alternative(slow).unwrap();
    assert_eq!(outcomes(ben), [Outcome::Both]);
    assert!(ben.history.is_settled(loser.id));
    // The first one is for Main.
    ben.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(outcomes(ben), [Outcome::TakenBack]);
}

/// Some numbers can be missing, as in a song that is exported from an alternative.
#[test]
fn a_take_back_is_newer_than_all_that_are_there() {
    let scratch = Scratch::new("alternative-gap");
    let (mut band, slow) = joined(&scratch);
    band.sync(1);
    let ben = &mut band.editors[1];
    let mut joins = ben.history.steps.iter().map(|step| &step.change);
    let loser = joins.rfind(|it| it.label == "Join Regions" && it.author.person == ben.me());
    let loser = loser.unwrap().clone();
    let nowhere = ben.new_change(ChangeKind::Edit, "").unwrap().id;
    let kind = ChangeKind::Undo(vec![loser.id]);
    let third = loser.id.behind(2, ben.session()).unwrap();
    let third = Change::new(third, loser.author.clone(), kind, "Take Back").pack(nowhere);
    let seen = ben.seen();
    ben.receive([(seen + 1, third)]).unwrap();
    ben.open_alternative(slow).unwrap();
    assert_eq!(ben.settle_crossings().unwrap().len(), 1);
    let fourth = loser.id.behind(3, ben.session());
    assert_eq!(taken_back_by(ben, loser.id, slow), fourth);
}

/// Ben has gone back to a backup, so his edit is taken back twice, both times for the first time.
/// Moss 0.2.11 counts them, and a song without alternatives has to get the same ids as there.
#[test]
fn the_third_take_back_has_the_same_id_as_in_an_older_moss() {
    let scratch = Scratch::new("alternative-none-backup");
    let mut band = band(&scratch, 3);
    let track = plain_track(&mut band.editors[0]);
    let clips = [0, 1, 2].map(|bar| band.editors[0].chords(track, bar * BAR, BAR));
    band.sync_all();
    settle(&mut band);
    // It comes last, but is the oldest.
    band.editors[2].delete_clips(&clips[2..]).unwrap();
    band.editors[1].add_marker(0, "Here").unwrap();
    band.editors[0].join_clips(&clips[..2]).unwrap();
    band.editors[1].join_clips(&clips[1..]).unwrap();
    let loser = band.editors[1].history.steps.last().unwrap().change.id;
    band.sync(0);
    band.sync(1);
    let [path, backup] = ["1.moss", "Backup.moss"].map(|name| scratch.0.join(name));
    fs::create_dir(&backup).unwrap();
    for file in ["changes.log", "local"] {
        fs::copy(path.join(file), backup.join(file)).unwrap();
    }
    let clock = Clock::fixed(1_000_000);
    let (again, _) = Editor::open_with(&backup, person(1), session(9) + 9, clock).unwrap();
    band.editors.push(again);
    for ben in [1, 3] {
        assert_eq!(band.editors[ben].settle_crossings().unwrap().len(), 1);
    }
    [1, 3, 2, 1].into_iter().for_each(|who| band.sync(who));
    let ben = &mut band.editors[1];
    ben.settle_crossings().unwrap();
    let nth = |step: &crate::history::Step| step.change.id.nth_behind(loser);
    let there: Vec<_> = ben.history.steps.iter().filter_map(nth).collect();
    assert_eq!(there, [0, 0, 2]);
    assert!(ben.is_deleted(clips[2].into()));
}

#[test]
fn a_take_back_belongs_only_to_the_alternatives_that_knew_it() {
    let scratch = Scratch::new("alternative-take-back");
    let (mut band, loser, slow) = crossed(&scratch);
    go_to(&mut band, slow);
    settle(&mut band);
    go_to(&mut band, ChangeId::MAIN);
    settle(&mut band);
    let later = band.editors[0].new_alternative("Later").unwrap();
    let by = |id| taken_back_by(&band.editors[0], loser, id).unwrap();
    assert_eq!(by(later), by(ChangeId::MAIN));
    assert_ne!(by(slow), by(ChangeId::MAIN), "it has begun before");
}

/// Two people join two regions each at the same time, so one of them is in both. The first one
/// makes an alternative of that before the second one has seen it, and goes back to Main.
fn joined(scratch: &Scratch) -> (Band, ChangeId) {
    let mut band = band(scratch, 2);
    let track = plain_track(&mut band.editors[0]);
    let clips = [0, 1, 2].map(|bar| band.editors[0].chords(track, bar * BAR, BAR));
    band.sync_all();
    settle(&mut band);
    for (e, clips) in band.editors.iter_mut().zip([&clips[..2], &clips[1..]]) {
        e.join_clips(clips).unwrap();
    }
    band.sync(0);
    let ben = band.editors[1].take_outgoing();
    band.server.extend(ben);
    band.sync(0);
    let slow = band.editors[0].new_alternative("Slow").unwrap();
    band.editors[0].open_alternative(ChangeId::MAIN).unwrap();
    band.sync(0);
    (band, slow)
}

/// Where regions begin and end.
pub(super) fn spans(e: &Editor, id: ChangeId) -> Vec<(Ticks, Ticks)> {
    let there = e.look_into(id).unwrap();
    let clips = there.project().clips();
    let mut spans: Vec<_> = clips.map(|clip| (clip.start, clip.end())).collect();
    spans.sort_unstable();
    spans
}

const TWICE: [(Ticks, Ticks); 2] = [(0, 2 * BAR), (BAR, 3 * BAR)];
const ONCE: [(Ticks, Ticks); 2] = [(0, 2 * BAR), (2 * BAR, 3 * BAR)];

#[test]
fn crossed_edits_are_settled_as_soon_as_their_author_opens_the_alternative() {
    for is_new_start in [false, true] {
        let scratch = Scratch::new("alternative-opened");
        let (mut band, slow) = joined(&scratch);
        band.sync(1);
        let ben = &mut band.editors[1];
        assert_eq!(ben.settle_crossings().unwrap().len(), 1);
        assert!(ben.is_settled());
        assert_eq!(
            [ChangeId::MAIN, slow].map(|id| spans(ben, id)),
            [ONCE, TWICE]
        );
        // She waits for him where she is.
        band.sync(1);
        band.sync(0);
        let anna = &mut band.editors[0];
        for (id, awaited) in [(ChangeId::MAIN, vec![]), (slow, vec![person(1).id])] {
            anna.open_alternative(id).unwrap();
            assert_eq!(anna.settle_crossings().unwrap(), []);
            assert!(anna.is_settled() && anna.awaited().into_iter().eq(awaited));
        }
        if is_new_start {
            let (ben, _) = reopen(band.editors.remove(1), 1);
            band.editors.push(ben);
        }
        band.editors[1].open_alternative(slow).unwrap();
        let told = settle(&mut band);
        assert_eq!([told[0].len(), told[1].len()], [0, 1], "{told:?}");
        for e in &band.editors {
            assert_eq!([ChangeId::MAIN, slow].map(|id| spans(e, id)), [ONCE; 2]);
        }
    }
}

/// Where the note is heard that Anna has recorded, see [`cut_off`].
fn recorded(e: &Editor, track: TrackId) -> Vec<Ticks> {
    let notes = e.project().performance(track).notes.into_iter();
    let notes = notes.filter(|note| note.key == 99);
    notes.map(|note| note.start / BAR).collect()
}

/// Anna has recorded a note at bar 3 of a region, and Ben has cut off that part without knowing
/// it.
fn cut_off(scratch: &Scratch) -> (Band, TrackId, ClipId) {
    let mut band = band(scratch, 2);
    let track = plain_track(&mut band.editors[0]);
    let region = band.editors[0].chords(track, 0, 4 * BAR);
    band.sync_all();
    settle(&mut band);
    let played = [note(3 * BAR, BEAT, 99)];
    let anna = &mut band.editors[0];
    anna.record_midi(track, Some(region), 3 * BAR, 4 * BAR, &played, &[])
        .unwrap();
    band.sync(0);
    let ben = &mut band.editors[1];
    ben.trim_right(&[(region, 2 * BAR)]).unwrap();
    (band, track, region)
}

/// Does something that nobody else gets, because it is too large.
fn alone(e: &mut Editor, track: TrackId) {
    let name = "x".repeat(4 * 1024 * 1024);
    e.rename_track(track, &name).unwrap();
    assert_eq!(e.take_outgoing().len(), 1);
}

fn outcomes(e: &mut Editor) -> Vec<Outcome> {
    let met = e.settle_crossings().unwrap().into_iter();
    met.map(|met| met.outcome).collect()
}

/// Anna records something else when Ben's edit comes, so her Moss waits with it, and the log says
/// so. A marker that she sets meanwhile is no sign that she knows it, wherever she goes. Also if
/// Main is another song for her, because nobody else gets one of her steps.
#[test]
fn a_recording_is_heard_in_an_alternative_that_i_open_for_the_first_time() {
    for (has_edited, is_alone, is_new_start) in [
        (false, false, false),
        (true, false, false),
        (true, false, true),
        (true, true, false),
        (true, true, true),
    ] {
        let scratch = Scratch::new("alternative-first-visit");
        let (mut band, track, _) = cut_off(&scratch);
        band.sync(1);
        band.sync(0);
        if is_alone {
            alone(&mut band.editors[0], track);
        }
        if has_edited {
            band.editors[0].add_marker(0, "Here").unwrap();
        }
        band.sync(0);
        band.sync(1);
        let slow = band.editors[1].new_alternative("Slow").unwrap();
        let slower = band.editors[1].new_alternative("Slower").unwrap();
        band.sync(1);
        band.sync(0);
        let anna = &mut band.editors[0];
        assert_eq!(outcomes(anna), [Outcome::Recovered]);
        assert_eq!(recorded(anna, track), [3]);
        for id in [slow, slower] {
            if is_new_start {
                let mut anna = band.editors.remove(0);
                anna.folder_mut().unwrap().append_open(id).unwrap();
                band.editors.insert(0, reopen(anna, 1).0);
            }
            let anna = &mut band.editors[0];
            anna.open_alternative(id).unwrap();
            assert_eq!(outcomes(anna), [Outcome::Recovered]);
            assert_eq!(recorded(anna, track), [3]);
            anna.open_alternative(ChangeId::MAIN).unwrap();
            assert_eq!(outcomes(anna), []);
        }
    }
}

/// Ben has joined two regions while Anna has bent the pitch in one of them, and her Moss has put
/// that into the new one. The same if Main is another song for her, before that or since then.
#[test]
fn what_was_done_again_before_they_went_apart_is_not_done_twice() {
    for (is_alone_before, is_alone_since) in [(false, false), (true, false), (false, true)] {
        let scratch = Scratch::new("alternative-done-again");
        let mut band = band(&scratch, 2);
        let track = plain_track(&mut band.editors[0]);
        let clips = [0, BAR].map(|start| band.editors[0].chords(track, start, BAR));
        band.sync_all();
        settle(&mut band);
        if is_alone_before {
            alone(&mut band.editors[0], track);
        }
        let [anna, ben] = band.editors.as_mut_slice() else {
            unreachable!()
        };
        let source = anna.project().clip(clips[1]).unwrap().source;
        let bend = NewControl::new(BEAT, ControlKind::PitchBend, 0.5);
        anna.add_controls(source, &[bend]).unwrap();
        let joined = ben.join_clips(&clips).unwrap();
        band.sync(1);
        band.sync(0);
        assert_eq!(outcomes(&mut band.editors[0]), []);
        let bends = |e: &Editor| {
            let source = e.project().clip(joined).unwrap().source;
            let controls = e.project().controls(source);
            let controls = controls.iter().map(|c| (c.tick, c.amount));
            controls.collect::<Vec<_>>()
        };
        let once = bends(&band.editors[0]);
        assert!(once.contains(&(BAR + BEAT, 0.5)), "{once:?}");
        band.sync(0);
        if is_alone_since {
            alone(&mut band.editors[0], track);
        }
        band.editors[0].add_marker(0, "Here").unwrap();
        band.sync(0);
        band.sync(1);
        let slow = band.editors[1].new_alternative("Slow").unwrap();
        band.sync(1);
        band.sync(0);
        let anna = &mut band.editors[0];
        anna.open_alternative(slow).unwrap();
        assert_eq!(outcomes(anna), []);
        assert_eq!(bends(anna), once);
    }
}

/// Anna expects that Ben's join goes, because she has joined one of its regions first, so the bend
/// is not put into it. But he has worked on it, and it stays. She has opened the alternative
/// meanwhile where that is decided, also after a step that nobody else gets.
#[test]
fn what_i_expect_to_go_can_still_stay_where_i_go() {
    type Way = fn(&mut Band, TrackId) -> ChangeId;
    let stay = |_: &mut Band, _| ChangeId::MAIN;
    let go = |band: &mut Band, _| band.editors[0].new_alternative("Slow").unwrap();
    let come_back = |band: &mut Band, _| {
        band.editors[0].new_alternative("Slow").unwrap();
        go_to(band, ChangeId::MAIN);
        ChangeId::MAIN
    };
    let go_after_a_large_step = |band: &mut Band, track| {
        let slow = band.editors[0].new_alternative("Slow").unwrap();
        go_to(band, ChangeId::MAIN);
        band.sync(0);
        alone(&mut band.editors[0], track);
        band.editors[0].open_alternative(slow).unwrap();
        slow
    };
    // What becomes of it in Main says nothing about the other one.
    let go_after_he_has_decided = |band: &mut Band, _| {
        let slow = band.editors[0].new_alternative("Slow").unwrap();
        go_to(band, ChangeId::MAIN);
        for who in [0, 1, 0] {
            band.sync(who);
            outcomes(&mut band.editors[who]);
            band.sync(who);
        }
        band.editors[0].open_alternative(slow).unwrap();
        slow
    };
    let ways: [(&str, Way); 5] = [
        ("stay", stay),
        ("go", go),
        ("come back", come_back),
        ("go after a large step", go_after_a_large_step),
        ("go after he has decided", go_after_he_has_decided),
    ];
    let bends = ways.map(|(name, way)| {
        let scratch = Scratch::new("alternative-expected-to-go");
        let mut band = band(&scratch, 2);
        let track = plain_track(&mut band.editors[0]);
        let clips = [0, BAR, 2 * BAR].map(|start| band.editors[0].chords(track, start, BAR));
        band.sync_all();
        settle(&mut band);
        let anna = &mut band.editors[0];
        anna.join_clips(&clips[..2]).unwrap();
        let source = anna.project().clip(clips[2]).unwrap().source;
        let bend = NewControl::new(BEAT, ControlKind::PitchBend, 0.5);
        anna.add_controls(source, &[bend]).unwrap();
        let ben = &mut band.editors[1];
        let joined = ben.join_clips(&clips[1..]).unwrap();
        ben.rename_clips(&[joined], "Mine").unwrap();
        for who in [0, 1, 0] {
            band.sync(who);
        }
        assert_eq!(outcomes(&mut band.editors[0]), []);
        band.editors[0].rename_track(track, "Piano").unwrap();
        let here = way(&mut band, track);
        assert_eq!(outcomes(&mut band.editors[0]), []);
        band.sync(0);
        band.sync(1);
        band.editors[1].open_alternative(here).unwrap();
        assert_eq!(outcomes(&mut band.editors[1]), [Outcome::Both], "{name}");
        band.sync(1);
        band.sync(0);
        outcomes(&mut band.editors[0]);
        let project = band.editors[0].project();
        let source = project.clip(joined).unwrap().source;
        let controls = project.controls(source);
        let bends = controls.iter().map(|c| (c.tick, c.amount));
        let bends: Vec<_> = bends.filter(|(_, amount)| *amount != 0.0).collect();
        (name, bends)
    });
    let once = || vec![(BAR + BEAT, 0.5)];
    assert_eq!(bends, ways.map(|(name, _)| (name, once())));
}

/// Ben draws the region out again in Main. So Anna's Moss has nothing to do for her note there, and
/// writes down that she has heard of all. That says nothing about the alternative.
#[test]
fn what_i_have_heard_in_another_song_does_not_count() {
    let scratch = Scratch::new("alternative-other-song");
    let (mut band, track, region) = cut_off(&scratch);
    band.sync(1);
    let ben = &mut band.editors[1];
    let slow = ben.new_alternative("Slow").unwrap();
    ben.open_alternative(ChangeId::MAIN).unwrap();
    ben.trim_right(&[(region, 4 * BAR)]).unwrap();
    band.sync(1);
    band.sync(0);
    let anna = &mut band.editors[0];
    assert_eq!(outcomes(anna), []);
    assert_eq!(recorded(anna, track), [3]);
    // As it does if there is something else to tell.
    anna.write_told();
    anna.open_alternative(slow).unwrap();
    assert_eq!(outcomes(anna), [Outcome::Recovered]);
    assert_eq!(recorded(anna, track), [3]);
}

/// It is the same edit in the same song, and only the list of alternatives has changed.
#[test]
fn what_i_have_heard_before_they_went_apart_is_not_told_again() {
    let scratch = Scratch::new("alternative-told-before");
    let mut band = band(&scratch, 2);
    let track = plain_track(&mut band.editors[0]);
    let clips = [0, BAR].map(|start| band.editors[0].chords(track, start, BAR));
    band.sync_all();
    settle(&mut band);
    band.editors[0].set_clip_gain(&clips[..1], -3.0).unwrap();
    band.sync(0);
    let ben = &mut band.editors[1];
    ben.join_clips(&clips).unwrap();
    band.sync(1);
    let slow = band.editors[1].new_alternative("Slow").unwrap();
    band.sync(1);
    band.sync(0);
    let anna = &mut band.editors[0];
    assert_eq!(outcomes(anna).len(), 1);
    anna.open_alternative(slow).unwrap();
    assert_eq!(outcomes(anna), []);
}

/// Ben is recording, so his Moss takes his edit back only later. Anna is away for a moment, before
/// hers has looked at it, or when it already expects that his edit goes. But he goes on with it, and
/// it stays.
#[test]
fn a_short_visit_does_not_hide_a_crossing() {
    for (has_looked, is_away) in [(false, false), (false, true), (true, true)] {
        let scratch = Scratch::new("alternative-short-visit");
        let mut band = band(&scratch, 2);
        let track = plain_track(&mut band.editors[0]);
        let clips = [0, 2].map(|bar| band.editors[0].chords(track, bar * BAR, 2 * BAR));
        let slow = band.editors[0].new_alternative("Slow").unwrap();
        band.sync_all_in_main();
        go_to(&mut band, slow);
        settle(&mut band);
        let joined = band.editors[1].join_clips(&clips).unwrap();
        let played = [note(2 * BAR, BEAT, 99)];
        let into = Some(clips[1]);
        let anna = &mut band.editors[0];
        anna.record_midi(track, into, 2 * BAR, 3 * BAR, &played, &[])
            .unwrap();
        let ben = band.editors[1].take_outgoing();
        band.server.extend(ben);
        band.sync(0);
        if has_looked {
            band.editors[0].settle_crossings().unwrap();
        }
        if is_away {
            for id in [ChangeId::MAIN, slow] {
                band.editors[0].open_alternative(id).unwrap();
            }
        }
        band.editors[1].trim_right(&[(joined, 3 * BAR)]).unwrap();
        settle(&mut band);
        for e in &band.editors {
            let notes = e.project().performance(track).notes;
            assert_eq!(notes.iter().filter(|note| note.key == 99).count(), 1);
            assert_eq!(spans(e, slow), [(0, 3 * BAR), (2 * BAR, 4 * BAR)]);
        }
    }
}

/// The server has not numbered yet what her Moss has done, and Ben has gone home.
#[test]
fn visits_make_and_tell_nothing_again() {
    let scratch = Scratch::new("alternative-visits");
    let mut band = band(&scratch, 2);
    let track = plain_track(&mut band.editors[0]);
    let region = band.editors[0].chords(track, 0, 8 * BAR);
    let clips = [8, 9].map(|bar| band.editors[0].chords(track, bar * BAR, BAR));
    let slow = band.editors[0].new_alternative("Slow").unwrap();
    band.sync_all_in_main();
    go_to(&mut band, slow);
    settle(&mut band);
    let ben = &mut band.editors[1];
    ben.trim_right(&[(region, 2 * BAR)]).unwrap();
    ben.join_clips(&clips).unwrap();
    let played = [note(3 * BAR, BEAT, 99)];
    let anna = &mut band.editors[0];
    anna.record_midi(track, Some(region), 3 * BAR, 4 * BAR, &played, &[])
        .unwrap();
    anna.set_clip_gain(&clips[..1], -3.0).unwrap();
    band.sync(1);
    band.sync(0);
    let anna = &mut band.editors[0];
    assert_eq!(anna.settle_crossings().unwrap().len(), 2);
    let (there, labels) = (spans(anna, slow), labels(anna));
    assert_eq!(anna.unsent().count(), 1, "a region for her notes");
    for id in [ChangeId::MAIN, slow, ChangeId::MAIN, slow] {
        anna.open_alternative(id).unwrap();
        assert_eq!(anna.settle_crossings().unwrap(), []);
    }
    assert_eq!((spans(anna, slow), self::labels(anna)), (there, labels));
}

/// The server numbers it only when both are somewhere else.
#[test]
fn what_i_leave_behind_is_settled_when_i_come_back() {
    let scratch = Scratch::new("alternative-left");
    let mut band = band(&scratch, 2);
    let track = plain_track(&mut band.editors[0]);
    let clips = [0, 1, 2].map(|bar| band.editors[0].chords(track, bar * BAR, BAR));
    let slow = band.editors[0].new_alternative("Slow").unwrap();
    band.sync_all_in_main();
    go_to(&mut band, slow);
    settle(&mut band);
    for (e, clips) in band.editors.iter_mut().zip([&clips[..2], &clips[1..]]) {
        e.join_clips(clips).unwrap();
        e.open_alternative(ChangeId::MAIN).unwrap();
    }
    assert!(settle(&mut band).concat().is_empty());
    for (id, count) in [(slow, 1), (ChangeId::MAIN, 0), (slow, 0)] {
        go_to(&mut band, id);
        let told = settle(&mut band);
        assert_eq!([told[0].len(), told[1].len()], [0, count], "{told:?}");
    }
    for e in &band.editors {
        assert_eq!(spans(e, slow), ONCE);
        assert_eq!(spans(e, ChangeId::MAIN).len(), 3);
    }
}

/// The server takes what its author does next, so the others know that session until later.
#[test]
fn what_nobody_else_can_get_is_not_in_the_alternatives_of_others() {
    let scratch = Scratch::new("alternative-large");
    let mut band = band(&scratch, 2);
    let ben = &mut band.editors[1];
    let name = "x".repeat(4 * 1024 * 1024);
    ben.add_track(TrackKind::Audio, &name, None).unwrap();
    let large = ben.unsent().last().unwrap().id;
    ben.add_marker(0, "Start").unwrap();
    let made = ben.take_outgoing().into_iter();
    band.server.extend(made.filter(|change| change.id != large));
    band.sync(1);
    band.sync(0);
    let slow = band.editors[0].new_alternative("Slow").unwrap();
    band.sync(0);
    band.sync(1);

    let ben = &mut band.editors[1];
    let error = ben.check_new_alternative("Fast").unwrap_err().to_string();
    assert!(error.contains("too large to be shared"), "{error}");
    for _ in 0..2 {
        ben.undo(UndoScope::Edits).unwrap();
    }
    // Only he would get the track again.
    let error = ben.check_new_alternative("Fast").unwrap_err().to_string();
    assert!(error.contains("Redo would bring it back"), "{error}");
    assert!(ben.new_alternative("Fast").is_err());
    ben.add_marker(0, "Verse").unwrap();
    let fast = ben.new_alternative("Fast").unwrap();
    band.sync_all_in_main();
    for e in &band.editors {
        for id in [ChangeId::MAIN, slow, fast] {
            let there = e.look_into(id).unwrap();
            assert_eq!(there.project().tracks_in_order().len(), 0);
            let is_there = there.history.step(large).is_some();
            assert_eq!(is_there, e.me() == person(1).id && id != slow);
        }
    }
}

/// If nobody shares the song, there is nobody who would miss it.
#[test]
fn what_is_too_large_is_in_my_own_alternatives() {
    let scratch = Scratch::new("alternative-large-alone");
    let mut e = create(&scratch.project(), 0);
    let name = "x".repeat(4 * 1024 * 1024);
    e.add_track(TrackKind::Audio, &name, None).unwrap();
    let slow = e.new_alternative("Slow").unwrap();
    assert_eq!(e.project().tracks_in_order().len(), 1);
    let (e, _) = reopen(e, 1);
    assert_eq!(e.alternative(), slow);
    assert_eq!(e.project().tracks_in_order().len(), 1);
}

/// The project on another server is still the one that the others have, but a copy is only mine.
#[test]
fn what_is_too_large_is_in_the_alternatives_of_my_copy() {
    let scratch = Scratch::new("alternative-large-copy");
    let mut band = band(&scratch, 2);
    band.sync_all();
    let name = "x".repeat(4 * 1024 * 1024);
    let anna = &mut band.editors[0];
    anna.add_track(TrackKind::Audio, &name, None).unwrap();
    assert!(anna.new_alternative("Slow").is_err());
    anna.leave_server().unwrap();
    assert!(anna.new_alternative("Slow").is_err());
    let (mut anna, _) = reopen(band.editors.remove(0), 1);
    assert!(anna.new_alternative("Slow").is_err());
    anna.save_as(&scratch.0.join("Copy.moss")).unwrap();
    anna.new_alternative("Slow").unwrap();
    assert_eq!(anna.project().tracks_in_order().len(), 1);
}

#[test]
fn an_alternative_whose_beginning_nobody_could_get_is_refused() {
    let scratch = Scratch::new("alternative-long");
    let mut e = create(&scratch.project(), 0);
    let count = e.unsent().count();
    let error = with_largest(60, || e.new_alternative("Slow").unwrap_err());
    assert!(
        error
            .to_string()
            .contains("history of this project is too long")
    );
    assert_eq!(
        (e.unsent().count(), e.alternative()),
        (count, ChangeId::MAIN)
    );
}

/// The start window draws a song without opening it.
#[test]
fn a_glance_shows_the_alternative_that_opens() {
    let scratch = Scratch::new("alternative-glance");
    let mut e = create(&scratch.project(), 0);
    let track = plain_track(&mut e);
    let glance = || ProjectFolder::glance(&scratch.project()).unwrap().project;
    let slow = e.new_alternative("Slow").unwrap();
    e.rename_track(track, "Lead").unwrap();
    assert_eq!(&glance(), e.project());
    e.open_alternative(ChangeId::MAIN).unwrap();
    e.rename_track(track, "Pad").unwrap();
    assert_eq!(&glance(), e.project());

    // One that this Moss cannot open is not shown either.
    e.open_alternative(slow).unwrap();
    let main = e.look_into(ChangeId::MAIN).unwrap().project().clone();
    let newer = from_a_newer_moss(&mut e, slow);
    e.folder_mut().unwrap().append_raw(0, &newer.to_bytes());
    assert_eq!(glance(), main);
    let (e, told) = reopen(e, 1);
    assert_eq!(e.alternative(), ChangeId::MAIN);
    assert!(
        told.unwrap()
            .starts_with("Moss opened Main instead of “Slow”")
    );
}

/// The window draws them without opening them.
#[test]
fn all_songs_are_read_at_once_while_the_project_is_open() {
    let scratch = Scratch::new("alternative-all");
    let path = scratch.project();
    let mut e = create(&path, 0);
    let track = plain_track(&mut e);
    let slow = e.new_alternative("Slow").unwrap();
    e.rename_track(track, "Lead").unwrap();
    let changed = e.last_change(slow);
    let gone = e.new_alternative("Gone").unwrap();
    e.open_alternative(ChangeId::MAIN).unwrap();
    e.delete_alternative(gone).unwrap();
    let log = || fs::read(path.join("changes.log")).unwrap();
    let before = log();

    let all = AllSongs::read(&path).unwrap();
    let last = [
        (ChangeId::MAIN, e.last_change(ChangeId::MAIN)),
        (slow, changed),
        // Nothing was done in there.
        (gone, gone),
    ];
    assert!(all.last_changes().eq(last));
    assert!(e.last_changes().into_iter().eq(last));
    let name = |id| all.song(id).unwrap().track(track).unwrap().name.clone();
    assert_eq!(
        [ChangeId::MAIN, slow, gone].map(name),
        ["Inst 1", "Lead", "Lead"]
    );
    assert_eq!(log(), before);

    // One that this Moss cannot open has no song, but the others do.
    let newer = from_a_newer_moss(&mut e, slow);
    e.folder_mut().unwrap().append_raw(0, &newer.to_bytes());
    let all = AllSongs::read(&path).unwrap();
    assert!(all.last_changes().any(|it| it == (slow, newer.id)));
    assert_eq!(all.song(slow), None);
    assert_eq!(
        all.song(gone).as_ref(),
        Some(e.look_into(gone).unwrap().project())
    );
}

/// The settings of plug-ins and rides of faders come at the last moment.
#[test]
fn what_is_done_after_the_other_one_was_read_is_kept() {
    let scratch = Scratch::new("alternative-read-late");
    let mut e = create(&scratch.project(), 0);
    let track = plain_track(&mut e);
    let slow = e.new_alternative("Slow").unwrap();
    let main = e.read_alternative(ChangeId::MAIN).unwrap();
    e.rename_track(track, "Lead").unwrap();
    let renamed = e.last_change(slow);
    e.go_to(main).unwrap();
    assert_eq!(e.alternative(), ChangeId::MAIN);
    assert_ne!(e.project().track(track).unwrap().name, "Lead");
    // Not only after the next start.
    assert_eq!(e.last_change(slow), renamed);
    e.open_alternative(slow).unwrap();
    assert_eq!(e.project().track(track).unwrap().name, "Lead");
    assert_eq!(e.undo(UndoScope::Edits).unwrap(), "Rename Track");
}

#[test]
fn a_file_that_a_closed_alternative_plays_is_used() {
    let scratch = Scratch::new("alternative-files");
    let mut e = create(&scratch.project(), 0);
    let track = e.audio_track();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "Verse").unwrap();
    let slow = e.new_alternative("Slow").unwrap();
    e.delete_clips(&[clip]).unwrap();
    let used_by = |e: &Editor| {
        let file = e.audio_files().remove(0);
        assert_eq!(
            file.is_used(),
            file.uses() > 0 || !file.alternatives.is_empty()
        );
        (file.uses(), file.alternatives)
    };
    assert_eq!(used_by(&e), (0, vec![ChangeId::MAIN]));
    e.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(used_by(&e), (1, vec![]));
    e.delete_clips(&[clip]).unwrap();
    assert_eq!(used_by(&e), (0, vec![]));

    // Also in one that is deleted, because that can come back.
    e.open_alternative(slow).unwrap();
    e.undo(UndoScope::Edits).unwrap();
    e.open_alternative(ChangeId::MAIN).unwrap();
    e.delete_alternative(slow).unwrap();
    assert_eq!(used_by(&e), (0, vec![slow]));
}

fn needed_elsewhere(editor: &Editor) -> BTreeSet<FileHash> {
    let songs = editor.closed_songs().filter_map(|(_, song)| song);
    songs.flat_map(|song| song.files_needed()).collect()
}

#[test]
fn a_closed_alternative_needs_its_recordings_and_the_settings_of_its_plugins() {
    let scratch = Scratch::new("alternative-needs");
    let mut e = create(&scratch.project(), 0);
    let track = e.audio_track();
    assert_eq!(needed_elsewhere(&e), BTreeSet::new());
    let slow = e.new_alternative("Slow").unwrap();
    e.add_recording(track, two_bars(1), 0, 0, "Verse").unwrap();
    let tape = plugin("Tape", false);
    e.add_slot(track, tape, None, Some(hash(3))).unwrap();
    assert_eq!(needed_elsewhere(&e), BTreeSet::new(), "it is open");
    e.open_alternative(ChangeId::MAIN).unwrap();
    let needed = BTreeSet::from([hash(1), hash(3)]);
    assert_eq!(needed_elsewhere(&e), needed);
    e.delete_alternative(slow).unwrap();
    assert_eq!(needed_elsewhere(&e), needed, "it can come back");
}

/// A shared song asks for the name of each file that arrives, on the thread of the window.
#[test]
fn the_name_of_a_file_does_not_need_the_other_alternatives() {
    let scratch = Scratch::new("alternative-names");
    let mut e = create(&scratch.project(), 0);
    let track = e.audio_track();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "Verse").unwrap();
    e.new_alternative("Slow").unwrap();
    e.open_alternative(ChangeId::MAIN).unwrap();
    e.delete_clips(&[clip]).unwrap();
    let rows = e.named_audio_files();
    assert_eq!((rows[0].name.as_str(), rows[0].uses()), ("Verse", 0));
    assert!(e.alternatives.files.borrow().is_none(), "it has read them");
}

/// Anna moves a region to an empty track, and Ben's instrument goes on playing it, also when his
/// track is gone.
#[test]
fn a_closed_alternative_needs_the_settings_of_a_borrowed_instrument() {
    let scratch = Scratch::new("alternative-borrows");
    let mut band = band(&scratch, 2);
    let ben = &mut band.editors[1];
    let keys = ben.synth_track("Keys");
    let slot = ben.project().instrument(keys).unwrap().id;
    ben.set_slot_state(slot, hash(3)).unwrap();
    let clip = ben.chords(keys, 0, BAR);
    band.sync_all();
    let anna = &mut band.editors[0];
    let track = plain_track(anna);
    let slow = anna.new_alternative("Slow").unwrap();
    let start = 0;
    (anna.move_clips(&[ClipTarget { clip, track, start }])).unwrap();
    anna.delete_tracks(&[keys]).unwrap();
    assert_eq!(anna.project().clip(clip).unwrap().sound_from, keys);
    anna.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(needed_elsewhere(anna), BTreeSet::from([hash(3)]));

    anna.open_alternative(slow).unwrap();
    anna.delete_clips(&[clip]).unwrap();
    anna.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(needed_elsewhere(anna), BTreeSet::new(), "nothing plays it");
}

/// Ben has not heard yet that Anna has deleted a region, and makes an alternative that has it.
#[test]
fn a_file_is_used_by_an_alternative_that_has_just_come() {
    let scratch = Scratch::new("alternative-files-shared");
    let mut band = band(&scratch, 2);
    let anna = &mut band.editors[0];
    let track = anna.audio_track();
    let clip = anna.add_recording(track, two_bars(1), 0, 0, "Verse");
    band.sync_all();
    let anna = &mut band.editors[0];
    anna.delete_clips(&[clip.unwrap()]).unwrap();
    assert!(!anna.audio_files()[0].is_used());
    let slow = band.editors[1].new_alternative("Slow").unwrap();
    band.sync_all_in_main();
    assert_eq!(band.editors[0].audio_files()[0].alternatives, [slow]);
}

/// Nobody can say what plays in one that a newer Moss has edited. So no file is unused.
#[test]
fn a_file_may_play_in_an_alternative_that_this_moss_cannot_read() {
    let scratch = Scratch::new("alternative-files-new");
    let mut e = create(&scratch.project(), 0);
    let track = e.audio_track();
    let clip = e.add_recording(track, two_bars(1), 0, 0, "Verse").unwrap();
    let slow = e.new_alternative("Slow").unwrap();
    e.open_alternative(ChangeId::MAIN).unwrap();
    e.delete_clips(&[clip]).unwrap();
    let newer = from_a_newer_moss(&mut e, slow);
    e.folder_mut().unwrap().append_raw(0, &newer.to_bytes());
    let (e, _) = reopen(e, 1);
    assert!(e.alternatives()[1].needs_update);
    let file = e.audio_files().remove(0);
    assert_eq!((file.uses(), file.alternatives), (0, vec![slow]));
}

#[test]
fn an_alternative_knows_when_it_was_changed_last() {
    let scratch = Scratch::new("alternative-dates");
    let mut e = create(&scratch.project(), 0);
    let track = plain_track(&mut e);
    let in_main = e.last_change(ChangeId::MAIN);
    let slow = e.new_alternative("Slow").unwrap();
    assert_eq!(e.last_change(slow), slow);
    e.rename_track(track, "Lead").unwrap();
    let in_slow = e.last_change(slow);
    assert!(in_slow > slow);
    e.rename_alternative(slow, "Slower").unwrap();
    e.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(e.last_change(slow), in_slow);
    assert_eq!(e.last_change(ChangeId::MAIN), in_main);
}

/// The disk is full right after the others can get it.
#[test]
fn an_alternative_that_is_there_opens_also_if_the_log_cannot_say_so() {
    let scratch = Scratch::new("alternative-full");
    let mut e = create(&scratch.project(), 0);
    let slow = e.new_alternative("Slow").unwrap();
    e.open_alternative(ChangeId::MAIN).unwrap();
    e.folder_mut().unwrap().break_log();
    e.go_on_in(slow);
    assert_eq!(e.alternative(), slow);
    let (e, told) = reopen(e, 1);
    assert_eq!((e.alternative(), told), (ChangeId::MAIN, None));
}

#[test]
fn save_as_confirms_the_open_alternative_before_preparing_the_copy() {
    use crate::project_file::REFUSED;

    let scratch = Scratch::new("alternative-copy-confirm");
    let original = scratch.project();
    let mut e = create(&original, 0);
    let slow = e.new_alternative("Slow").unwrap();
    let copy = original.with_file_name("Copy.moss");

    // The empty media folder and the project folder are synced before the log on Unix.
    let syncs_before_log = if cfg!(windows) {
        0
    } else if cfg!(target_os = "macos") {
        2
    } else {
        3
    };
    REFUSED.set(Some(syncs_before_log + 1));
    let refused: Result<(), FolderError> =
        e.save_as_with(&copy, |_| panic!("the log has not been confirmed"));
    assert_eq!(REFUSED.take(), None);
    assert!(matches!(
        refused,
        Err(FolderError::Io(_, error)) if error.kind() == std::io::ErrorKind::Other
    ));
    assert!(!copy.exists());
    assert_eq!(e.folder().unwrap().path(), original);

    e.save_as_with(&copy, |folder| {
        assert_eq!(folder.confirmed(), folder.log_length());
        Ok::<_, FolderError>(())
    })
    .unwrap();
    let (e, told) = reopen(e, 1);
    assert_eq!((e.alternative(), told), (slow, None));
}

/// Renaming an alternative is a step of mine in Main, but I was not there to look at it.
#[test]
fn what_has_come_where_i_am_not_is_told_once() {
    let scratch = Scratch::new("alternative-news");
    let mut band = band(&scratch, 2);
    let track = plain_track(&mut band.editors[0]);
    let clips = [0, BAR].map(|start| band.editors[0].chords(track, start, BAR));
    band.sync_all();
    settle(&mut band);
    band.editors[1].join_clips(&clips).unwrap();
    let anna = &mut band.editors[0];
    anna.set_clip_gain(&clips[..1], -3.0).unwrap();
    let slow = anna.new_alternative("Slow").unwrap();
    band.sync(1);
    band.sync(0);
    band.editors[0].rename_alternative(slow, "Slower").unwrap();
    band.sync(0);
    let (mut anna, _) = reopen(band.editors.remove(0), 1);
    let mut told = |id| {
        anna.open_alternative(id).unwrap();
        anna.settle_crossings().unwrap().len()
    };
    let main = ChangeId::MAIN;
    assert_eq!([slow, main, slow, main].map(&mut told), [0, 1, 0, 0]);
}

/// Changes this byte in the project on the disk.
fn damage(e: &Editor, at: usize) {
    let log = e.folder().unwrap().path().join("changes.log");
    let mut bytes = fs::read(&log).unwrap();
    bytes[at] ^= 1;
    fs::write(&log, bytes).unwrap();
}

#[test]
fn a_switch_that_cannot_read_the_project_changes_nothing() {
    // Without its first bytes, it is no project for the next start.
    for at in [0, 40] {
        let scratch = Scratch::new("alternative-unreadable");
        let (mut band, slow) = joined(&scratch);
        band.sync(1);
        let ben = &mut band.editors[1];
        ben.add_marker(0, "Here").unwrap();
        damage(ben, at);
        let (document, history) = (ben.document().clone(), ben.history());
        let log = fs::read(scratch.0.join("1.moss/changes.log")).unwrap();
        let error = ben.open_alternative(slow).unwrap_err().to_string();
        assert!(
            error.starts_with("the project on the disk is damaged"),
            "{error}"
        );
        assert!(error.ends_with("Use Save As to keep it, before you close the project"));
        assert_eq!(ben.alternative(), ChangeId::MAIN);
        assert_eq!((ben.document(), ben.history()), (&document, history));
        assert_eq!(fs::read(scratch.0.join("1.moss/changes.log")).unwrap(), log);
        // It has not forgotten what it still has to do and to send.
        assert_eq!(ben.settle_crossings().unwrap().len(), 1);
        assert_eq!(ben.take_outgoing().len(), 2);
        damage(ben, at);
        ben.open_alternative(slow).unwrap();
    }
}

/// After a new start, only what comes before the damage would be there.
#[test]
fn a_copy_keeps_all_if_the_project_on_the_disk_is_damaged() {
    let scratch = Scratch::new("alternative-rescued");
    let mut e = create(&scratch.project(), 0);
    let track = plain_track(&mut e);
    let slow = e.new_alternative("Slow").unwrap();
    for bar in 0..3 {
        e.chords(track, bar * BAR, BAR);
    }
    e.open_alternative(ChangeId::MAIN).unwrap();
    e.chords(track, 0, BAR);
    damage(&e, 40);
    assert!(e.open_alternative(slow).is_err());
    e.save_as(&scratch.0.join("Copy.moss")).unwrap();
    let (mut e, repaired) = reopen(e, 1);
    assert_eq!(repaired, None);
    for (id, count) in [(slow, 3), (ChangeId::MAIN, 1)] {
        e.open_alternative(id).unwrap();
        assert_eq!(e.project().clips().count(), count);
    }
}

/// Moss 0.2.10 sees what was done elsewhere as a harmless change of Main, and can write down that
/// it has told all before that one.
#[test]
fn what_an_older_moss_has_told_is_not_told_again() {
    for is_told in [false, true] {
        let scratch = Scratch::new("alternative-told-by-old");
        let mut band = band(&scratch, 2);
        let track = plain_track(&mut band.editors[0]);
        let clips = [0, BAR].map(|start| band.editors[0].chords(track, start, BAR));
        let slow = band.editors[0].new_alternative("Slow").unwrap();
        band.editors[0].open_alternative(ChangeId::MAIN).unwrap();
        band.sync_all();
        settle(&mut band);
        band.editors[0].set_clip_gain(&clips[..1], -3.0).unwrap();
        let ben = &mut band.editors[1];
        ben.join_clips(&clips).unwrap();
        ben.open_alternative(slow).unwrap();
        plain_track(ben);
        let last = ben.unsent().last().unwrap().id;
        band.sync(1);
        band.sync(0);
        let mut anna = band.editors.remove(0);
        if is_told {
            let folder = anna.folder_mut().unwrap();
            folder.told(ChangeId::MAIN, last).unwrap();
        }
        let (mut anna, _) = reopen(anna, 1);
        let told = anna.settle_crossings().unwrap();
        assert_eq!(told.len(), usize::from(!is_told));
    }
}

/// For 0.2.10, what was done elsewhere has come to Main, too, and has its place there.
#[test]
fn what_was_told_in_main_is_written_as_0_2_10_does_it() {
    let scratch = Scratch::new("alternative-told-as-old");
    let mut band = band(&scratch, 2);
    band.editors[0].new_alternative("Slow").unwrap();
    let work_elsewhere = |band: &mut Band| {
        plain_track(&mut band.editors[0]);
        band.sync(0);
        let id = band.server.last().unwrap().id;
        band.sync(1);
        id
    };
    let told = work_elsewhere(&mut band);
    assert_eq!(band.editors[1].settle_crossings().unwrap(), []);
    work_elsewhere(&mut band);
    let ben = &mut band.editors[1];
    let start = fs::read(scratch.0.join("1.moss/changes.log"))
        .unwrap()
        .len();
    ben.add_marker(0, "Here").unwrap();
    let record = [&[3][..], &told.to_bytes()].concat();
    assert_eq!(notes_since(ben, start), [record]);
}

/// Carla has worked in an alternative without a connection. If what she did there said how little
/// of Main she knew, Ben's Moss would compare old edits of Main again. It would say that a deletion
/// that Anna undid at once does not fit together with his edit, because she has deleted the same
/// region much later.
#[test]
fn work_elsewhere_without_a_connection_changes_nothing_in_main() {
    for is_older_moss in [false, true] {
        let scratch = Scratch::new("alternative-offline-elsewhere");
        let mut band = band(&scratch, 3);
        let track = plain_track(&mut band.editors[0]);
        let first = band.editors[0].chords(track, 0, 2 * BAR);
        band.editors[0].split_clips(&[first], BAR).unwrap();
        let slow = band.editors[0].new_alternative("Slow").unwrap();
        band.editors[0].open_alternative(ChangeId::MAIN).unwrap();
        band.sync_all();
        let carla = &mut band.editors[2];
        carla.open_alternative(slow).unwrap();
        plain_track(carla);
        carla.rename_alternative(slow, "Slower").unwrap();

        // One half gets the music of the other one again.
        let halves: Vec<_> = band.editors[1].project().clips().map(|it| it.id).collect();
        band.editors[1].join_clips(&halves).unwrap();
        band.editors[0].delete_clips(&[first]).unwrap();
        band.sync(1);
        band.sync(0);
        band.editors[0].undo(UndoScope::Edits).unwrap();
        band.sync(0);
        band.sync(1);
        // They fit together now.
        assert_eq!(band.editors[1].settle_crossings().unwrap(), []);
        band.editors[0].delete_clips(&[first]).unwrap();
        band.sync(0);

        for mut change in band.editors[2].take_outgoing() {
            if is_older_moss && change.made_in() != ChangeId::MAIN {
                // Without the rest, this Moss takes it for one of Main, too.
                change.rest.truncate(2);
                assert_eq!(change.made_in(), ChangeId::MAIN);
            }
            band.server.push(change);
            band.sync(1);
            let ben = &mut band.editors[1];
            assert_eq!(ben.settle_crossings().unwrap(), []);
            assert_eq!(ben.unsent().count(), 0);
            assert_eq!(ben.project().clips().count(), 0);
        }
    }
}

/// The server keeps the order, but nothing is lost if somebody does not.
#[test]
fn an_alternative_is_there_when_its_parent_has_come() {
    let scratch = Scratch::new("alternative-child-first");
    let (mut band, slow) = joined(&scratch);
    band.editors[0].open_alternative(slow).unwrap();
    let slower = band.editors[0].new_alternative("Slower").unwrap();
    let begins = band.editors[0].take_outgoing();
    band.server.extend(begins);
    let ben = &mut band.editors[1];
    let missed = (1..).zip(band.server.iter().cloned());
    let missed = missed.skip(ben.seen() as usize);
    let (parent, others): (Vec<_>, Vec<_>) = missed.partition(|(_, it)| it.id == slow);
    for missed in [others, parent] {
        assert_eq!(ben.alternatives().len(), 1);
        assert!(ben.open_alternative(slower).is_err());
        ben.receive(missed).unwrap();
    }
    ben.open_alternative(slower).unwrap();
    assert_eq!(ben.settle_crossings().unwrap().len(), 1);
    assert_eq!(spans(ben, slower), ONCE);
}

/// The records in the log from this byte on that only this computer needs, without the numbers
/// of changes, who writes, and what belongs together.
fn notes_since(e: &Editor, start: usize) -> Vec<Vec<u8>> {
    let bytes = fs::read(e.folder().unwrap().path().join("changes.log")).unwrap();
    let (mut rest, mut notes) = (&bytes[start..], Vec::new());
    while let Some((length, behind)) = rest.split_first_chunk::<4>() {
        // Behind the length comes a sum of four bytes.
        let (record, behind) = behind[4..].split_at(u32::from_le_bytes(*length) as usize);
        if (3..8).contains(&record[0]) {
            notes.push(record.to_vec());
        }
        rest = behind;
    }
    notes
}

/// Up to 0.2.11, record 3 says that I have heard of all before this change in Main. So it must
/// not be written where I have not looked at Main.
#[test]
fn what_was_told_elsewhere_says_nothing_about_main() {
    let scratch = Scratch::new("alternative-told");
    let (mut band, slow) = joined(&scratch);
    band.sync(1);
    let log = scratch.0.join("1.moss/changes.log");
    let before = fs::read(&log).unwrap().len();
    let ben = &mut band.editors[1];
    // Nothing is written about an alternative because somebody leaves it.
    let visits = [slow, ChangeId::MAIN, slow];
    for id in visits {
        ben.open_alternative(id).unwrap();
    }
    let opened = visits.map(|id| [&[5][..], &id.to_bytes()].concat());
    assert_eq!(notes_since(ben, before), opened);

    let before = fs::read(&log).unwrap().len();
    assert_eq!(ben.settle_crossings().unwrap().len(), 1);
    let told = ben.looked.told;
    let last = ben.history.steps[told - 1].change.id;
    // Nothing is expected to go. Then the next start does not have to look for it.
    let going = [&[7][..], &slow.to_bytes()].concat();
    let record = [&[6][..], &slow.to_bytes(), &last.to_bytes()].concat();
    assert_eq!(notes_since(ben, before), [going, record]);
    // What was told in Main says nothing about this one, either.
    let first = ben.history.steps[0].change.id;
    let folder = ben.folder_mut().unwrap();
    folder.told(ChangeId::MAIN, first).unwrap();
    ben.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(ben.settle_crossings().unwrap().len(), 1);
    ben.open_alternative(slow).unwrap();
    assert_eq!(ben.looked.told, told);
    assert_eq!(ben.settle_crossings().unwrap(), []);
}

/// As if a later Moss had made it in this alternative.
fn from_a_newer_moss(e: &mut Editor, made_in: ChangeId) -> Change {
    let made = e.new_change(ChangeKind::Edit, "Sing").unwrap();
    let mut bytes = made.to_bytes();
    bytes[0] = NEWEST_FORMAT + 1;
    packed(&made, made_in, bytes)
}

fn packed(made: &Change, made_in: ChangeId, bytes: Vec<u8>) -> Change {
    let kind = ChangeKind::Automatic;
    let mut packed = Change::new(made.id, made.author.clone(), kind, "Plug-in Settings");
    packed.note(&MixEdit::Packed(made_in, bytes));
    packed
}

#[test]
fn a_change_that_is_too_new_locks_only_its_alternative() {
    let scratch = Scratch::new("alternative-new");
    let mut band = band(&scratch, 2);
    let track = plain_track(&mut band.editors[0]);
    let slow = band.editors[0].new_alternative("Slow").unwrap();
    let slower = band.editors[0].new_alternative("Slower").unwrap();
    band.editors[0].open_alternative(slow).unwrap();
    band.sync_all_in_main();
    let new = from_a_newer_moss(&mut editor(2), slow);
    band.server.push(new.clone());
    let before = band.editors[0].document().clone();
    band.sync_all_in_main();

    let needs_update = |e: &Editor| {
        let all = e.alternatives().into_iter();
        all.map(|it| it.needs_update).collect::<Vec<_>>()
    };
    let [anna, ben] = &mut band.editors[..] else {
        unreachable!()
    };
    for e in [&*anna, &*ben] {
        assert_eq!(needs_update(e), [false, true, false]);
        check(e);
    }
    // Who is not there goes on, and can also use what was made of it before.
    let log = scratch.0.join("1.moss/changes.log");
    let end = fs::read(&log).unwrap().len();
    let error = ben.open_alternative(slow).unwrap_err();
    assert!(error.to_string().contains("newer version of Moss"));
    assert_eq!(ben.alternative(), ChangeId::MAIN);
    // Or it would not be looked at after an update.
    assert_eq!(fs::read(&log).unwrap().len(), end);
    ben.rename_alternative(slow, "Slow Song").unwrap();
    ben.chords(track, 0, BAR);
    ben.open_alternative(slower).unwrap();
    ben.chords(track, 0, BAR);
    // Who is there cannot, or they would work on something else than the others.
    assert_eq!(anna.document(), &before);
    let count = anna.unsent().count();
    let refused = [
        anna.rename_track(track, "Lead").unwrap_err(),
        anna.undo(UndoScope::Edits).unwrap_err(),
        anna.save().unwrap_err(),
        anna.new_alternative("Again").unwrap_err(),
    ];
    for error in refused {
        assert!(error.to_string().contains("newer version of Moss"));
    }
    assert!(anna.settle_crossings().unwrap().is_empty());
    assert_eq!(anna.unsent().count(), count);
    // A copy is no edit of the song, and gets its name in there as well.
    let original = anna.folder().unwrap().path().to_owned();
    anna.save_as(&scratch.0.join("Copy.moss")).unwrap();
    assert_eq!(anna.project().name(), "Copy");
    check(anna);
    assert!(anna.save().is_err());
    for id in [ChangeId::MAIN, slower] {
        anna.open_alternative(id).unwrap();
        assert_eq!(anna.project().name(), "Copy");
    }
    drop(band.editors.remove(0));
    let clock = Clock::fixed(1_000_000);
    let (mut anna, told) = Editor::open_with(&original, person(0), session(10), clock).unwrap();
    let told = told.unwrap();
    assert!(told.starts_with("Moss opened Main instead of “Slow”: this alternative was edited"));
    assert_eq!(anna.alternative(), ChangeId::MAIN);
    anna.leave_server().unwrap();
    assert!(anna.unsent().any(|change| change == &new), "it is kept");
    let (mut anna, told) = reopen(anna, 2);
    assert_eq!((anna.alternative(), told), (ChangeId::MAIN, None));
    anna.chords(track, 0, BAR);
}

#[test]
fn a_damaged_change_locks_only_its_alternative() {
    let scratch = Scratch::new("alternative-damaged");
    let mut e = create(&scratch.project(), 0);
    let slow = e.new_alternative("Slow").unwrap();
    let made = editor(1).new_change(ChangeKind::Edit, "Sing").unwrap();
    let other = editor(2).new_change(ChangeKind::Edit, "Sing").unwrap();
    let half = made.to_bytes()[..5].to_vec();
    // It says that it is another one, or has only a part.
    let damaged = [
        packed(&made, slow, half),
        packed(&made, slow, other.to_bytes()),
    ];
    for (i, damaged) in (1..).zip(damaged) {
        e.open_alternative(slow).unwrap();
        let copy = scratch.0.join(format!("{i}.moss"));
        e.save_as(&copy).unwrap();
        e.receive([(1, damaged)]).unwrap();
        let error = e.audio_track_or_why();
        assert!(error.contains("is damaged"), "{error}");
        assert!(!e.alternatives()[1].needs_update);
        e.open_alternative(ChangeId::MAIN).unwrap();
        assert!(e.open_alternative(slow).is_err());
        e.audio_track();
        e = Editor::open(&scratch.project(), person(0)).unwrap().0;
    }
}

impl Editor {
    fn audio_track_or_why(&mut self) -> String {
        let made = self.add_track(TrackKind::Audio, "", None);
        made.map_or_else(|error| error.to_string(), |_| String::new())
    }
}

/// Others get the packed change, so that has to fit.
#[test]
fn the_share_limit_includes_the_packing() {
    let scratch = Scratch::new("alternative-limit");
    let mut e = create(&scratch.project(), 0);
    let name = "A".repeat(256);
    let add = |e: &mut Editor| e.add_song_section(&name, BAR);
    e.new_alternative("Slow").unwrap();
    // As large as it may be, and a little more: the packing is not always the same.
    let limit = (300..1_000).find(|limit| e.group_within(*limit, "Verse", add).is_ok());
    let size = e.unsent().last().unwrap().to_bytes().len();
    assert!((size..size + 60).contains(&limit.unwrap()), "{size}");
    // An undo of several steps is refused before it is too large.
    let agent = |task| Agent {
        task,
        name: "Band".into(),
    };
    let mut ids = Vec::new();
    for task in 1..=2 {
        let track = e.add_track(TrackKind::Audio, &name, None).unwrap();
        e.set_agent(Some(agent(task)));
        e.rename_track(track, "Kick").unwrap();
        e.set_agent(None);
        ids.push(e.history.steps.last().unwrap().change.id);
    }
    let mut size = None;
    for limit in 500..5_000 {
        e.set_combined_undo_limit(limit);
        if e.undo_agent_changes_checked(&ids, agent(3), &[1, 2], |_| Ok(()))
            .is_ok()
        {
            size = Some((limit, e.unsent().last().unwrap().to_bytes().len()));
            break;
        }
    }
    let (limit, size) = size.unwrap();
    assert_eq!(limit, size);
}

/// What is in each alternative after a gesture, and how long the log was then.
struct Moment {
    length: usize,
    open: ChangeId,
    list: Vec<Alternative>,
    documents: BTreeMap<ChangeId, Document>,
}

impl Moment {
    fn of(e: &Editor) -> Self {
        let log = e.folder().unwrap().path().join("changes.log");
        let all = e.alternatives().into_iter();
        Self {
            length: fs::metadata(log).unwrap().len() as usize,
            open: e.alternative(),
            list: e.alternatives(),
            documents: all
                .map(|it| (it.id, e.look_into(it.id).unwrap().document().clone()))
                .collect(),
        }
    }
}

/// The first one gets one change after the other.
fn sync_slowly(band: &mut Band, moments: &mut Vec<Moment>) {
    band.sync(1);
    let e = &mut band.editors[0];
    band.server.extend(e.take_outgoing());
    let missed = (1..).zip(&band.server).skip(e.seen() as usize);
    for (number, change) in missed {
        e.receive([(number, change.clone())]).unwrap();
        moments.push(Moment::of(e));
    }
    band.sync(1);
}

/// A crash can cut off the log anywhere.
#[test]
fn a_log_that_is_cut_off_anywhere_is_an_earlier_state() {
    let scratch = Scratch::new("alternative-cut");
    let mut band = band(&scratch, 2);
    let mut moments = vec![Moment::of(&band.editors[0])];
    let mut slow = ChangeId::MAIN;
    let mut track = TrackId::from_raw(0);
    for step in 0..18 {
        let e = &mut band.editors[0];
        match step {
            0 => track = plain_track(e),
            1 => slow = e.new_alternative("Slow").unwrap(),
            2 => drop(e.add_midi_clip(track, 0, BAR, "Verse").unwrap()),
            3 | 7 | 12 => sync_slowly(&mut band, &mut moments),
            4 => drop(e.undo(UndoScope::Edits).unwrap()),
            5 => e.open_alternative(ChangeId::MAIN).unwrap(),
            6 => drop(band.editors[1].chords(track, BAR, BAR)),
            8 => e.rename_alternative(slow, "Slower").unwrap(),
            9 => drop(e.new_alternative("Fast").unwrap()),
            10 => e.rename_track(track, "Lead").unwrap(),
            11 => band.editors[1].open_alternative(slow).unwrap(),
            13 => e.delete_alternative(slow).unwrap(),
            14 => e.open_alternative(slow).unwrap(),
            15 => e.leave_server().unwrap(),
            16 => drop(e.redo(UndoScope::Edits).unwrap()),
            _ => e.rename_track(track, "Bass").unwrap(),
        }
        moments.push(Moment::of(&band.editors[0]));
    }
    let path = band.editors[0].folder().unwrap().path().to_owned();
    let bytes = fs::read(path.join("changes.log")).unwrap();
    assert_eq!(bytes.len(), moments.last().unwrap().length);
    drop(band);

    let is_between = |e: &Editor, end: usize| {
        let later = moments.partition_point(|moment| moment.length <= end);
        // Only the very beginning has no moment before it.
        let around = &moments[later.saturating_sub(1)..(later + 1).min(moments.len())];
        assert!(around.iter().any(|it| it.open == e.alternative()), "{end}");
        let is_so = |it: &Moment| it.list == e.alternatives();
        assert!(later == 0 || around.iter().any(is_so), "{end}");
        for id in e.alternatives().into_iter().map(|it| it.id) {
            let mut then = around.iter().filter_map(|it| it.documents.get(&id));
            let is_so = |there: &Document| then.any(|then| then == there);
            let there = match id == e.alternative() {
                true => e.document().clone(),
                false => e.look_into(id).unwrap().document().clone(),
            };
            assert!(later == 0 || { is_so }(&there), "{id:?} at {end}");
        }
    };
    let mut ends = vec![8];
    for cut in 8..=bytes.len() {
        let end = read_log(&bytes[..cut]).unwrap().length;
        assert!(end <= cut);
        if end != *ends.last().unwrap() {
            assert_eq!(end, cut, "a record is there as soon as it is complete");
            ends.push(end);
        }
    }
    assert_eq!(ends.last(), Some(&bytes.len()));
    assert!(ends.len() > 30, "{}", ends.len());
    for pair in ends.windows(2) {
        for cut in [pair[0], pair[1] - 1] {
            fs::write(path.join("changes.log"), &bytes[..cut]).unwrap();
            let clock = Clock::fixed(1_000_000);
            let (mut e, repaired) = Editor::open_with(&path, person(0), 1, clock).unwrap();
            assert_eq!(repaired.is_some(), cut > pair[0]);
            is_between(&e, pair[0]);
            e.rename_project("After").unwrap();
            let open = e.alternative();
            drop(e);
            let (e, repaired) = Editor::open(&path, person(0)).unwrap();
            assert_eq!((e.alternative(), repaired), (open, None));
            assert_eq!(e.project().name(), "After");
            drop(e);
            if cut > pair[0] {
                fs::remove_file(path.join("changes.damaged-1")).unwrap();
            }
        }
    }
}
