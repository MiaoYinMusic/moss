//! Edits that have crossed in an alternative that nobody has open. Whoever has made the one that
//! goes settles it there, and goes on in the song that is open.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use super::alternatives::{band, plain_track, session, spans};
use super::project_folder::Scratch;
use super::*;
use crate::project_folder::{Logged, REFUSED};
use crate::{ChangeId, ChangeKind, EditError, Kept, Look, Outcome, Settled, UndoScope};

/// As Moss does it: a copy works on a thread of its own, and nothing happens here meanwhile.
pub(super) fn settle_beside(e: &mut Editor, id: ChangeId) -> Result<Kept, EditError> {
    let settled = settle_a_copy(e, id)?;
    let has_made = (settled.records.iter()).any(|it| matches!(it, Logged::Change(_)));
    let kept = e.keep_settled(settled)?.expect("nothing has happened here");
    if has_made {
        let mut next = None;
        e.preview(|e| {
            next = Some(e.new_id());
            Ok(())
        })?;
        let next = next.unwrap();
        let there = e.look_into(id)?;
        let writes = there
            .history
            .steps
            .iter()
            .flat_map(|step| &step.change.writes);
        let mut mine = writes.filter(|it| it.object.session == next.session);
        assert!(
            mine.all(|it| it.object.number < next.number),
            "an id would be given twice"
        );
    }
    Ok(kept)
}

pub(super) fn settle_a_copy(e: &Editor, id: ChangeId) -> Result<Settled, EditError> {
    let plan = e.plan_settling(id)?;
    std::thread::spawn(|| plan.settle()).join().unwrap()
}

fn log_length(e: &Editor) -> u64 {
    e.folder().unwrap().log_length()
}

/// Both have joined regions in “Slow” without knowing of the other, one of them in both joins. Then
/// they went to Main, and only after that the server has got it.
fn crossed_in_slow(scratch: &Scratch) -> (Band, ChangeId) {
    let (mut band, slow) = joined_in_slow(scratch);
    exchange(&mut band);
    (band, slow)
}

/// The same before the server has got it.
fn joined_in_slow(scratch: &Scratch) -> (Band, ChangeId) {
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

/// Anna joins two regions, and Ben writes a note into one of them at the same moment. Only his
/// Moss writes it again into the new one, so she has to know that this still comes.
#[test]
fn a_note_that_is_still_to_be_made_again_is_awaited() {
    let scratch = Scratch::new("closed-note");
    let mut band = band(&scratch, 2);
    let track = plain_track(&mut band.editors[0]);
    let clips = [0, 1].map(|bar| band.editors[0].chords(track, bar * BAR, BAR));
    let slow = band.editors[0].new_alternative("Slow").unwrap();
    band.editors[0].open_alternative(ChangeId::MAIN).unwrap();
    exchange(&mut band);
    let source = band.editors[1].project().clip(clips[1]).unwrap().source;
    let in_slow = |e: &mut Editor, edit: &dyn Fn(&mut Editor)| {
        e.open_alternative(slow).unwrap();
        edit(e);
        e.open_alternative(ChangeId::MAIN).unwrap();
    };
    in_slow(&mut band.editors[0], &|e| {
        e.join_clips(&clips).unwrap();
    });
    let new = note(0, BAR, 99);
    in_slow(&mut band.editors[1], &|e| {
        e.add_notes(source, &[new]).unwrap();
    });
    exchange(&mut band);
    let is_heard = |e: &Editor| {
        let there = e.look_into(slow).unwrap();
        let project = there.project();
        let mut clips = project.clips().map(|clip| project.notes(clip.source));
        clips.any(|notes| notes.iter().any(|note| note.key == 99))
    };
    let ben = BTreeSet::from([person(1).id]);
    let look = |band: &mut Band, who: usize| {
        let awaited = settle_beside(&mut band.editors[who], slow).unwrap().awaited;
        (awaited, is_heard(&band.editors[who]))
    };
    assert_eq!(look(&mut band, 0), (ben, false));
    assert_eq!(look(&mut band, 1), (BTreeSet::new(), true));
    exchange(&mut band);
    assert_eq!(look(&mut band, 0), (BTreeSet::new(), true));
}

/// Ben has made an alternative just before, without having got what Anna had done. An alternative
/// does not say what he knew then, so his note must not seem to be older than it.
#[test]
fn who_has_made_an_alternative_before_a_note_is_awaited_as_well() {
    let scratch = Scratch::new("closed-note-after-list");
    let mut band = band(&scratch, 2);
    let track = plain_track(&mut band.editors[0]);
    let clips = [0, 1].map(|bar| band.editors[0].chords(track, bar * BAR, BAR));
    exchange(&mut band);
    let [anna, ben] = &mut band.editors[..] else {
        unreachable!()
    };
    anna.add_marker(0, "Verse").unwrap();
    let source = ben.project().clip(clips[1]).unwrap().source;
    ben.new_alternative("Slow").unwrap();
    ben.open_alternative(ChangeId::MAIN).unwrap();
    let made = ben.take_outgoing();
    ben.add_notes(source, &[note(0, BAR, 99)]).unwrap();
    band.sync(0);
    band.server.extend(made);
    band.sync(0);
    // The server gets his note first, but she does not know it yet.
    band.editors[0].join_clips(&clips).unwrap();
    band.sync(1);
    band.sync(0);
    let settled = settle_a_copy(&band.editors[0], ChangeId::MAIN).unwrap();
    assert_eq!(settled.kept.awaited, [person(1).id].into());
    band.sync(1);
    let count = band.editors[1].history_len();
    band.editors[1].settle_crossings().unwrap();
    assert!(band.editors[1].history_len() > count);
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
    e.skip_undo(UndoScope::Edits).unwrap();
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
    let length = log_length(ben);
    settle_beside(ben, slow).unwrap();
    assert_eq!(log_length(ben), length);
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

/// Both have joined in Main, and only Anna has looked at that. Each of these begins with both joins.
fn crossed_before(scratch: &Scratch, names: &[&str]) -> (Band, Vec<ChangeId>) {
    let mut band = band(scratch, 2);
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
    let new = names.iter().map(|name| {
        let id = anna.new_alternative(name).unwrap();
        anna.open_alternative(ChangeId::MAIN).unwrap();
        id
    });
    let ids = new.collect();
    (0..2).for_each(|who| band.sync(who));
    (band, ids)
}

/// Ben has the doubled regions in Main open, and Anna has them in “Slow” open.
#[test]
fn each_settles_what_the_other_one_has_open() {
    let scratch = Scratch::new("closed-both");
    let (mut band, ids) = crossed_before(&scratch, &["Slow"]);
    let slow = ids[0];
    let ben = &mut band.editors[1];
    ben.open_alternative(slow).unwrap();
    assert_eq!(ben.settle_crossings().unwrap().len(), 1);
    let settled = settle_beside(ben, ChangeId::MAIN).unwrap();
    let told: Vec<_> = settled.told.iter().map(|it| it.outcome).collect();
    assert_eq!(told, [Outcome::TakenBack]);
    let mut lengths = Vec::new();
    for _ in 0..3 {
        exchange(&mut band);
        for (e, closed) in band.editors.iter_mut().zip([slow, ChangeId::MAIN]) {
            assert_eq!(settle_beside(e, closed).unwrap().told, []);
        }
        lengths.push(band.editors.iter().map(log_length).collect::<Vec<_>>());
    }
    assert_eq!(lengths[1], lengths[2], "each look writes something");
    for e in &band.editors {
        assert_eq!([spans(e, slow), spans(e, ChangeId::MAIN)], [ONCE, ONCE]);
    }
}

/// The disk has room for less than all of it.
#[test]
fn a_refused_group_is_told_all_the_same() {
    let scratch = Scratch::new("closed-refused");
    let (mut band, ids) = crossed_before(&scratch, &["Slow"]);
    let ben = &mut band.editors[1];
    ben.settle_crossings().unwrap();
    let (length, unsent) = (log_length(ben), ben.unsent().count());
    REFUSED.set(Some(8));
    let refused = settle_beside(ben, ids[0]);
    REFUSED.set(None);
    assert!(matches!(refused, Err(EditError::Disk(_))));
    // If some of it waited for the next record, nobody would ever be told.
    let now = (log_length(ben), ben.unsent().count());
    assert_eq!(now, (length, unsent));
    assert_eq!(settle_beside(ben, ids[0]).unwrap().told.len(), 1);
    assert_eq!(spans(ben, ids[0]), ONCE);
}

/// Both copies take the same join back, each in its own alternative.
#[test]
fn two_from_one_reading_never_give_an_id_twice() {
    let scratch = Scratch::new("closed-two");
    let (mut band, ids) = crossed_before(&scratch, &["Slow", "Fast"]);
    let ben = &mut band.editors[1];
    ben.settle_crossings().unwrap();
    let [slow, fast] = [ids[0], ids[1]].map(|id| settle_a_copy(ben, id).unwrap());
    let made = |it: &Settled| {
        let changes = it.records.iter().filter_map(|it| match it {
            Logged::Change(change) => Some(change.id),
            _ => None,
        });
        changes.collect::<Vec<_>>()
    };
    assert_eq!(made(&slow).len(), 1);
    assert_eq!(made(&slow), made(&fast), "the server would drop the second");
    assert!(ben.keep_settled(slow).unwrap().is_some());
    assert!(ben.keep_settled(fast).unwrap().is_none());
    assert_eq!(settle_beside(ben, ids[1]).unwrap().told.len(), 1);
    exchange(&mut band);
    for e in &band.editors {
        assert_eq!([spans(e, ids[0]), spans(e, ids[1])], [ONCE, ONCE]);
    }
}

/// Ben has something to settle in “Slow”, and does this while the copy works.
#[test]
fn what_happens_while_a_copy_works_is_never_lost() {
    type Does = fn(&mut Band, ChangeId);
    let cases: [(&str, bool, Does); 7] = [
        ("nothing", true, |_, _| {}),
        ("edits", false, |band, _| {
            band.editors[1].audio_track();
        }),
        ("tries something", true, |band, _| {
            for _ in 0..3 {
                band.editors[1].new_id();
                band.editors[1].new_change(ChangeKind::Edit, "").unwrap();
            }
        }),
        ("lands a recording", false, |band, _| {
            let take = Path::new("1.notes");
            band.editors[1].land_as(Some(take), |_| Ok(())).unwrap();
        }),
        ("goes there", false, |band, slow| {
            band.editors[1].open_alternative(slow).unwrap()
        }),
        ("goes there and back", false, |band, slow| {
            band.editors[1].open_alternative(slow).unwrap();
            band.editors[1].open_alternative(ChangeId::MAIN).unwrap();
        }),
        ("gets something", false, |band, _| {
            band.editors[0].audio_track();
            (0..2).for_each(|who| band.sync(who));
        }),
    ];
    for (name, is_kept, does) in cases {
        let scratch = Scratch::new("closed-meanwhile");
        let (mut band, ids) = crossed_before(&scratch, &["Slow"]);
        let slow = ids[0];
        band.editors[1].settle_crossings().unwrap();
        let settled = settle_a_copy(&band.editors[1], slow).unwrap();
        does(&mut band, slow);
        let ben = &mut band.editors[1];
        let (length, project) = (log_length(ben), ben.project().clone());
        assert_eq!(
            ben.keep_settled(settled).unwrap().is_some(),
            is_kept,
            "{name}"
        );
        assert_eq!(log_length(ben) > length, is_kept, "{name}");
        assert_eq!(ben.project(), &project, "{name}");
        // He goes on, and settles it there if that has not happened yet.
        ben.audio_track();
        ben.open_alternative(slow).unwrap();
        assert_eq!(ben.settle_crossings().unwrap().len(), usize::from(!is_kept));
        ben.audio_track();
        ben.open_alternative(ChangeId::MAIN).unwrap();
        exchange(&mut band);
        let all = band.server.iter().map(|change| change.id);
        let different: BTreeSet<_> = all.collect();
        assert_eq!(different.len(), band.server.len(), "{name}: an id twice");
        for e in &band.editors {
            let both = [slow, ChangeId::MAIN].map(|id| spans(e, id));
            assert_eq!(both, [ONCE, ONCE], "{name}");
        }
    }
}

/// The log of the copy can be as long as that of the original was.
#[test]
fn what_was_read_before_save_as_does_not_get_into_the_new_project() {
    // The numbers of the server make the log of the original longer, and the name that of the
    // copy, once for each alternative.
    let names = ["A", "B", "C", "D", "E", "F", "G", "H"];
    let name = "x".repeat(200);
    let file = format!("{name}.moss");
    let scratch = Scratch::new("closed-save-as-length");
    let (mut band, _) = crossed_before(&scratch, &names);
    let ben = &mut band.editors[1];
    ben.save_as(&scratch.0.join(&file)).unwrap();
    let length = log_length(ben);

    let scratch = Scratch::new("closed-save-as");
    let (mut band, ids) = crossed_before(&scratch, &names);
    let ben = &mut band.editors[1];
    let empty = 4 + 4 + 1;
    let missing = length - log_length(ben) - empty;
    let folder = ben.folder_mut().unwrap();
    folder.append_raw(99, &vec![0; missing as usize]);
    let settled = settle_a_copy(ben, ids[0]).unwrap();
    let there = ben.read_alternative(ids[1]).unwrap();
    ben.save_as(&scratch.0.join(&file)).unwrap();
    assert_eq!(log_length(ben), length, "this has to be the case here");
    assert!(ben.keep_settled(settled).unwrap().is_none());
    ben.go_to(there).unwrap();
    assert_eq!(ben.project().name(), name);
}

/// The open song would not show it. It only says whose Moss has something to do there.
#[test]
fn a_copy_never_settles_the_open_alternative() {
    let scratch = Scratch::new("closed-open");
    let (mut band, _) = crossed_before(&scratch, &["Slow"]);
    let ben = &mut band.editors[1];
    let length = log_length(ben);
    let settled = settle_a_copy(ben, ChangeId::MAIN).unwrap();
    assert_eq!(ben.keep_settled(settled).unwrap().unwrap().told, []);
    assert_eq!(log_length(ben), length);
    assert_eq!(ben.settle_crossings().unwrap().len(), 1);
}

/// Neither within a gesture nor in a project that is only to be read. The copy knows of neither.
#[test]
fn nothing_is_settled_while_nobody_can_edit() {
    let scratch = Scratch::new("closed-gesture");
    let (mut band, slow) = crossed_in_slow(&scratch);
    let ben = &mut band.editors[1];
    let length = log_length(ben);
    let settled = settle_a_copy(ben, slow).unwrap();
    let kept = ben.with_groups(true, &Default::default(), |e| {
        assert!(e.plan_settling(slow).is_err());
        e.keep_settled(settled)
    });
    assert!(kept.unwrap().is_none());

    let log = ben.folder().unwrap().path().join("changes.log");
    let settled = settle_a_copy(ben, slow).unwrap();
    let mark = |read_only| {
        let mut rights = log.metadata().unwrap().permissions();
        rights.set_readonly(read_only);
        fs::set_permissions(&log, rights).unwrap();
    };
    mark(true);
    let kept = ben.keep_settled(settled);
    mark(false);
    assert!(kept.unwrap().is_none());
    assert_eq!(log_length(ben), length);
    assert_eq!(settle_beside(ben, slow).unwrap().told.len(), 1);
}

/// Ben has just started Moss, so the log does not say yet who writes. The disk refuses it once.
/// Then the server confirms what he has taken back, and he starts again.
#[test]
fn a_new_start_knows_that_the_take_back_is_his() {
    let scratch = Scratch::new("closed-here");
    let (mut band, ids) = crossed_before(&scratch, &["Slow"]);
    let path = band.editors[1].folder().unwrap().path().to_owned();
    let start_again = |band: &mut Band, index: usize| {
        // The folder is free only when nobody has it open.
        band.editors[1] = editor(1);
        let clock = Clock::fixed(1_000_000);
        let opened = Editor::open_with(&path, person(1), session(index), clock);
        band.editors[1] = opened.unwrap().0;
    };
    band.editors[1].settle_crossings().unwrap();
    start_again(&mut band, 20);
    REFUSED.set(Some(8));
    let refused = settle_beside(&mut band.editors[1], ids[0]);
    REFUSED.set(None);
    assert!(refused.is_err());
    let settled = settle_beside(&mut band.editors[1], ids[0]).unwrap();
    assert_eq!(settled.told.len(), 1);
    band.sync(1);
    start_again(&mut band, 21);
    let ben = &mut band.editors[1];
    ben.open_alternative(ids[0]).unwrap();
    let mine = ben.history.steps.iter().filter(|step| {
        let author = step.change.author.person;
        author == person(1).id && step.has_arrived
    });
    let from_elsewhere: Vec<_> = mine.map(|step| &step.change.label).collect();
    assert_eq!(from_elsewhere, [] as [&str; 0], "from another computer");
}

/// As Moss does it: looks at those that need it, and remembers what was there before that.
fn look(e: &mut Editor, looks: &mut BTreeMap<ChangeId, Look>) -> Vec<(ChangeId, usize)> {
    let mut told = Vec::new();
    while let Some(id) = e.to_settle(looks, false).first().copied() {
        let look = e.plan_settling(id).unwrap().look;
        told.push((id, settle_beside(e, id).unwrap().told.len()));
        looks.insert(id, look);
    }
    told
}

/// Ben looks at “Slow” before the server has got his join. When it has, nothing has come that
/// would be new there, but only then does he know that he was too late.
#[test]
fn an_edit_that_gets_its_number_later_is_looked_at_again() {
    let scratch = Scratch::new("closed-number");
    let (mut band, slow) = joined_in_slow(&scratch);
    band.sync(0);
    let mut looks = BTreeMap::new();
    let Band { editors, server } = &mut band;
    let ben = &mut editors[1];
    let missed = (1..).zip(server.iter().cloned()).skip(ben.seen() as usize);
    ben.receive(missed).unwrap();
    assert_eq!(look(ben, &mut looks), [(slow, 0)]);
    band.sync(1);
    // The second time is for what he has taken back, when that has its number.
    let ben = &mut band.editors[1];
    assert_eq!(look(ben, &mut looks), [(slow, 1)]);
    assert_eq!(spans(ben, slow), ONCE);
    band.sync(1);
    assert_eq!(look(&mut band.editors[1], &mut looks), [(slow, 0)]);
}

#[test]
fn only_what_is_done_there_asks_for_another_look_at_a_closed_alternative() {
    let scratch = Scratch::new("closed-again");
    let (mut band, slow) = crossed_in_slow(&scratch);
    let mut looks = [BTreeMap::new(), BTreeMap::new()];
    for _ in 0..3 {
        for (who, looks) in looks.iter_mut().enumerate() {
            look(&mut band.editors[who], looks);
            band.sync(who);
        }
    }
    let track = band.editors[0].audio_track();
    exchange(&mut band);
    band.editors[1].rename_track(track, "Voice").unwrap();
    exchange(&mut band);
    for (e, looks) in band.editors.iter().zip(&looks) {
        assert_eq!(e.to_settle(looks, false), []);
    }
    let anna = &mut band.editors[0];
    anna.open_alternative(slow).unwrap();
    anna.audio_track();
    exchange(&mut band);
    assert_eq!(band.editors[1].to_settle(&looks[1], false), [slow]);
}

/// The server never takes it, so it never gets a number. Nobody waits for that.
#[test]
fn a_step_that_is_too_large_for_the_server_does_not_ask_for_look_after_look() {
    let scratch = Scratch::new("closed-large");
    let mut band = band(&scratch, 1);
    let e = &mut band.editors[0];
    let name = "x".repeat(4 * 1024 * 1024);
    e.add_track(TrackKind::Audio, &name, None).unwrap();
    let slow = e.new_alternative("Slow").unwrap();
    assert_eq!(e.project().tracks_in_order().len(), 1);
    e.open_alternative(ChangeId::MAIN).unwrap();
    let send = |band: &mut Band| {
        let changes = band.editors[0].take_outgoing().into_iter();
        let taken = changes.filter(|change| !change.is_too_large());
        band.server.extend(taken);
        band.sync(0);
    };
    send(&mut band);
    let mut looks = BTreeMap::new();
    assert_eq!(look(&mut band.editors[0], &mut looks), [(slow, 0)]);
    band.editors[0].audio_track();
    send(&mut band);
    assert_eq!(band.editors[0].to_settle(&looks, false), []);
}

#[test]
fn without_a_server_nothing_is_ever_to_be_settled() {
    let scratch = Scratch::new("closed-alone");
    let mut band = band(&scratch, 1);
    let e = &mut band.editors[0];
    let slow = e.new_alternative("Slow").unwrap();
    e.audio_track();
    e.open_alternative(ChangeId::MAIN).unwrap();
    assert_eq!(e.to_settle(&BTreeMap::new(), false), []);
    band.sync(0);
    assert_eq!(band.editors[0].to_settle(&BTreeMap::new(), false), [slow]);
}
