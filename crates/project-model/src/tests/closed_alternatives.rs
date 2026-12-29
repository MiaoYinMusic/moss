//! Edits that have crossed in an alternative that nobody has open. Whoever has made the one that
//! goes settles it there, and goes on in the song that is open.

use std::collections::BTreeSet;
use std::fs;

use super::alternatives::{band, plain_track, session, spans};
use super::project_folder::Scratch;
use super::*;
use crate::project_folder::Logged;
use crate::{ChangeId, ChangeKind, EditConflict, EditError, ObjectId, Outcome, UndoScope};

/// What is known of one that was settled.
pub(super) struct Settled {
    pub told: Vec<EditConflict>,
    pub is_settled: bool,
    pub awaited: BTreeSet<PersonId>,
}

/// Settles a closed alternative while the open song stays as it is. A copy does the work, and what
/// has come of it is written down behind the open song, all or nothing.
///
/// Moss cannot do this yet. This shows only that it is possible: the copy has a folder of its own,
/// so that no code of Moss has to change for it.
pub(super) fn settle_beside(e: &mut Editor, id: ChangeId) -> Result<Settled, EditError> {
    e.check_disk()?;
    let path = e.folder().unwrap().path().to_owned();
    let beside = path.with_file_name("Beside.moss");
    fs::create_dir(&beside).unwrap();
    for name in ["changes.log", "local"] {
        fs::copy(path.join(name), beside.join(name)).unwrap();
    }
    let me = Person {
        id: e.me(),
        name: String::new(),
        colour: None,
    };
    let opened = Editor::open_with(&beside, me, e.session(), Clock::fixed(0));
    let mut copy = opened.unwrap().0;
    // It goes on with the clock and the numbers of the open one, and gives both back.
    let there = e.read_alternative(id)?;
    let length = |e: &Editor| e.folder().unwrap().log_length();
    assert_eq!(length(&copy), length(e));
    count_on(&mut copy, e);
    copy.go_to(there)?;
    let log = |copy: &Editor| copy.folder().unwrap().read_again().unwrap();
    let (before, steps) = (log(&copy), copy.history.steps.len());
    // The copy has introduced somebody who has never been there. Nobody gets that, so nothing that
    // is written down may name it.
    let introduced = match before.last() {
        Some(Logged::Change(change)) => Some(change.id),
        _ => None,
    };
    let settled = Settled {
        told: copy.settle_crossings()?,
        is_settled: copy.is_settled(),
        awaited: copy.awaited(),
    };
    let new = log(&copy).split_off(before.len());
    count_on(e, &mut copy);
    let new_steps = &copy.history.steps[steps..];
    if !new_steps.is_empty() {
        let next = next_ids(e).0;
        let objects = new_steps.iter().flat_map(|step| &step.change.writes);
        let mut mine = objects.filter(|it| it.object.session == next.session);
        let is_new = mine.all(|it| it.object.number < next.number);
        assert!(is_new, "an id would be given twice");
    }
    drop(copy);
    fs::remove_dir_all(beside).unwrap();

    e.folder_mut().unwrap().hold();
    let mut changes = Vec::new();
    for record in new {
        match record {
            Logged::Change(change) => {
                e.store_in_main(&change)?;
                changes.push(change);
            }
            Logged::Told(at, until) => {
                let is_known = Some(until) != introduced;
                let until = if is_known { until } else { e.last_change(at) };
                e.folder_mut().unwrap().told(at, until).unwrap()
            }
            Logged::Going(at, going) => e.folder_mut().unwrap().going(at, &going).unwrap(),
            Logged::Here(_) => {}
            _ => panic!("settling writes nothing else"),
        }
    }
    let written = e.folder_mut().unwrap().release();
    let mut touched = Vec::new();
    for change in changes {
        assert!(!e.add(change, &mut touched));
    }
    assert!(touched.is_empty(), "it was for another alternative");
    written.map_err(EditError::Disk)?;
    Ok(settled)
}

/// The ids that the next object and the next change would get.
fn next_ids(e: &mut Editor) -> (ObjectId, ChangeId) {
    let mut next = None;
    let look = |e: &mut Editor| {
        let change = e.new_change(ChangeKind::Edit, "")?;
        next = Some((e.new_id(), change.id));
        Ok(())
    };
    e.preview(look).unwrap();
    next.unwrap()
}

/// The next object and the next change of `e` get the ids that they would have in `other`.
fn count_on(e: &mut Editor, other: &mut Editor) {
    let (there, here) = (next_ids(other), next_ids(e));
    assert_eq!(here.0.session, there.0.session);
    for _ in here.0.number..there.0.number {
        e.new_id();
    }
    // Tries that came to nothing have used up times. Who wins depends on them.
    let mut time = here.1.time;
    while time < there.1.time {
        time = e.new_change(ChangeKind::Edit, "").unwrap().id.time + 1;
    }
}

/// Both have joined regions in “Slow” without knowing of the other, one of them in both joins. Then
/// they went to Main, and only after that the server has got it.
fn crossed_in_slow(scratch: &Scratch) -> (Band, ChangeId) {
    let mut band = band(scratch, 2);
    let track = plain_track(&mut band.editors[0]);
    let clips = [0, 1, 2].map(|bar| band.editors[0].chords(track, bar * BAR, BAR));
    let slow = band.editors[0].new_alternative("Slow").unwrap();
    (0..2).for_each(|who| band.sync(who));
    band.sync(0);
    for (e, clips) in band.editors.iter_mut().zip([&clips[..2], &clips[1..]]) {
        e.open_alternative(slow).unwrap();
        e.settle_crossings().unwrap();
        e.join_clips(clips).unwrap();
        e.open_alternative(ChangeId::MAIN).unwrap();
    }
    exchange(&mut band);
    (band, slow)
}

fn exchange(band: &mut Band) {
    for _ in 0..3 {
        for who in 0..band.editors.len() {
            band.sync(who);
            band.editors[who].settle_crossings().unwrap();
        }
    }
}

const TWICE: [(Ticks, Ticks); 2] = [(0, 2 * BAR), (BAR, 3 * BAR)];
const ONCE: [(Ticks, Ticks); 2] = [(0, 2 * BAR), (2 * BAR, 3 * BAR)];

#[test]
fn a_crossing_in_a_closed_alternative_is_settled_while_main_is_open() {
    let scratch = Scratch::new("closed-crossing");
    let (mut band, slow) = crossed_in_slow(&scratch);
    for e in &band.editors {
        assert_eq!(e.alternative(), ChangeId::MAIN);
        assert_eq!(spans(e, slow), TWICE);
    }
    let main: Vec<_> = band.editors.iter().map(|e| e.project().clone()).collect();
    // Only the author of the one that goes can do something about it.
    for (who, outcomes) in [(0, vec![]), (1, vec![Outcome::TakenBack])] {
        let settled = settle_beside(&mut band.editors[who], slow).unwrap();
        let told = settled.told.iter().map(|it| it.outcome);
        assert!(told.eq(outcomes));
        assert!(settled.is_settled);
        let awaited: Vec<_> = settled.awaited.iter().copied().collect();
        // She knows that he still has to do it.
        assert_eq!(awaited, if who == 0 { vec![person(1).id] } else { vec![] });
    }
    exchange(&mut band);
    for (e, main) in band.editors.iter_mut().zip(&main) {
        assert_eq!((e.alternative(), e.project()), (ChangeId::MAIN, main));
        assert_eq!(spans(e, slow), ONCE);
        assert_eq!(settle_beside(e, slow).unwrap().told, []);
        assert_eq!(e.unsent().count(), 0);
        e.open_alternative(slow).unwrap();
        assert_eq!(e.settle_crossings().unwrap(), [], "it is told only once");
    }
}

/// Both have joined regions in Main. Anna has got both joins and makes “Slow” before Ben has taken
/// his back. So it is in there, too, although Ben has never done anything in “Slow”.
#[test]
fn what_has_crossed_before_the_split_is_settled_in_both() {
    let scratch = Scratch::new("closed-split");
    let mut band = band(&scratch, 2);
    let track = plain_track(&mut band.editors[0]);
    let clips = [0, 1, 2].map(|bar| band.editors[0].chords(track, bar * BAR, BAR));
    exchange(&mut band);
    for (e, clips) in band.editors.iter_mut().zip([&clips[..2], &clips[1..]]) {
        e.join_clips(clips).unwrap();
    }
    (0..2).for_each(|who| band.sync(who));
    band.sync(0);
    let anna = &mut band.editors[0];
    assert_eq!(anna.settle_crossings().unwrap(), []);
    assert!(anna.is_settled() && anna.unsent().count() == 0);
    let awaited: Vec<_> = anna.awaited().into_iter().collect();
    assert_eq!(awaited, [person(1).id], "she could wait for him");
    let slow = anna.new_alternative("Slow").unwrap();
    anna.open_alternative(ChangeId::MAIN).unwrap();
    exchange(&mut band);
    for e in &band.editors {
        assert_eq!(spans(e, ChangeId::MAIN), ONCE);
        assert_eq!(spans(e, slow), TWICE);
    }
    let settled = settle_beside(&mut band.editors[1], slow).unwrap();
    assert_eq!(settled.told.len(), 1);
    exchange(&mut band);
    for e in &band.editors {
        assert_eq!(spans(e, slow), ONCE);
    }
}

/// Somebody else has built on the last step, and Cmd-Z has gone past it.
#[test]
fn settling_a_closed_alternative_leaves_undo_where_it_was() {
    let scratch = Scratch::new("closed-undo");
    let mut band = band(&scratch, 1);
    let e = &mut band.editors[0];
    let track = plain_track(e);
    e.rename_track(track, "Lead").unwrap();
    let slow = e.new_alternative("Slow").unwrap();
    e.open_alternative(ChangeId::MAIN).unwrap();
    e.skip_undo(UndoScope::Edits);
    let before = e.history.undo_and_redo();
    settle_beside(e, slow).unwrap();
    assert_eq!(e.history.undo_and_redo(), before);
}

/// The plug-in has not said its settings yet, so the copy still has to get them.
#[test]
fn settling_a_closed_alternative_keeps_copies_that_wait_for_settings() {
    let scratch = Scratch::new("closed-copy");
    let mut band = band(&scratch, 1);
    let e = &mut band.editors[0];
    let track = e.synth_track("Serum");
    let slow = e.new_alternative("Slow").unwrap();
    e.open_alternative(ChangeId::MAIN).unwrap();
    let copy = e.duplicate_track(track, |_| true).unwrap();
    let slot = |e: &Editor, track| e.project().instrument(track).unwrap().clone();
    let (first, second) = (slot(e, track).id, slot(e, copy).id);
    assert_eq!(e.unset_original(second), Some(first));
    settle_beside(e, slow).unwrap();
    assert_eq!(e.unset_original(second), Some(first));
    e.set_first_state(first, hash(1)).unwrap();
    assert_eq!(slot(e, copy).state, Some(hash(1)));
}

/// The disk was full when Moss has taken an edit back in Main, and has room again.
#[test]
fn settling_a_closed_alternative_keeps_what_nobody_knows_yet() {
    let scratch = Scratch::new("closed-untold");
    let mut band = band(&scratch, 2);
    let track = plain_track(&mut band.editors[0]);
    let clips = [0, 1, 2].map(|bar| band.editors[0].chords(track, bar * BAR, BAR));
    let slow = band.editors[0].new_alternative("Slow").unwrap();
    band.editors[0].open_alternative(ChangeId::MAIN).unwrap();
    exchange(&mut band);
    for (e, clips) in band.editors.iter_mut().zip([&clips[..2], &clips[1..]]) {
        e.join_clips(clips).unwrap();
    }
    band.sync(0);
    band.sync(1);
    let ben = &mut band.editors[1];
    ben.folder_mut().unwrap().break_log();
    assert!(matches!(ben.settle_crossings(), Err(EditError::Disk(_))));
    ben.folder_mut().unwrap().mend_log();
    settle_beside(ben, slow).unwrap();
    assert_eq!(ben.settle_crossings().unwrap().len(), 1);
}

/// The disk is full, and has room again later.
#[test]
fn a_full_disk_leaves_a_closed_alternative_for_later() {
    let scratch = Scratch::new("closed-full");
    let (mut band, slow) = crossed_in_slow(&scratch);
    let ben = &mut band.editors[1];
    let main = ben.project().clone();
    ben.folder_mut().unwrap().break_log();
    assert!(matches!(settle_beside(ben, slow), Err(EditError::Disk(_))));
    assert_eq!((ben.alternative(), ben.project()), (ChangeId::MAIN, &main));
    assert_eq!(spans(ben, slow), TWICE);
    ben.folder_mut().unwrap().mend_log();
    assert_eq!(settle_beside(ben, slow).unwrap().told.len(), 1);
    assert_eq!(spans(ben, slow), ONCE);
}

/// I have only seen that there is one.
#[test]
fn settling_says_nothing_in_an_alternative_where_i_have_never_been() {
    let scratch = Scratch::new("closed-stranger");
    let mut band = band(&scratch, 2);
    let slow = band.editors[0].new_alternative("Slow").unwrap();
    band.editors[0].open_alternative(ChangeId::MAIN).unwrap();
    // His name is not in there.
    exchange(&mut band);
    let ben = &mut band.editors[1];
    let last = ben.last_change(slow);
    settle_beside(ben, slow).unwrap();
    // The log says once how far he has looked.
    let length = ben.folder().unwrap().log_length();
    settle_beside(ben, slow).unwrap();
    assert_eq!(ben.folder().unwrap().log_length(), length);
    assert_eq!(ben.last_change(slow), last);
    assert_eq!(ben.unsent().count(), 0);
}

/// Moss stops at any moment while Ben settles “Slow”. Main opens again, and either nothing has
/// happened yet or all of it.
#[test]
fn a_crash_while_a_closed_alternative_is_settled_loses_nothing() {
    let scratch = Scratch::new("closed-cut");
    let (mut band, slow) = crossed_in_slow(&scratch);
    let ben = &mut band.editors[1];
    let main = ben.project().clone();
    let path = ben.folder().unwrap().path().to_owned();
    let log = || fs::read(path.join("changes.log")).unwrap();
    let start = log().len();
    settle_beside(ben, slow).unwrap();
    let bytes = log();
    let ben = band.editors.remove(1);
    drop(ben);
    for cut in start..=bytes.len() {
        fs::write(path.join("changes.log"), &bytes[..cut]).unwrap();
        let clock = Clock::fixed(1_000_000);
        let (mut e, _) = Editor::open_with(&path, person(1), session(7), clock).unwrap();
        assert_eq!((e.alternative(), e.project()), (ChangeId::MAIN, &main));
        e.open_alternative(slow).unwrap();
        let told = e.settle_crossings().unwrap();
        assert_eq!(spans(&e, slow), ONCE, "{cut}");
        assert_eq!(told.is_empty(), cut == bytes.len(), "{cut}");
        drop(e);
        for file in fs::read_dir(&path).unwrap() {
            let file = file.unwrap();
            if file.file_name().to_string_lossy().contains("damaged") {
                fs::remove_file(file.path()).unwrap();
            }
        }
    }
}

/// Reading takes too long for the thread of the window in a song with a long history.
#[test]
fn another_thread_can_read_an_alternative() {
    fn check<T: Send>() {}
    check::<crate::ReadAlternative>();
}
