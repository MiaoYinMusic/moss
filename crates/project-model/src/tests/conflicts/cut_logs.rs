//! Moss stops while it writes `changes.log`. What the log has then must end as the same song,
//! once everything has arrived again.

use super::nothing_is_lost::on_disk;
use super::*;
use crate::Clock;
use crate::project_folder::{Logged, REFUSED, read_log};

/// How a story goes on when Moss has stopped. It gets the log and where its last part begins,
/// and says how much of the log is left. If that is `None`, the story ends there.
type Cut<'a> = &'a dyn Fn(&[u8], usize) -> Option<usize>;

fn log_of(scratch: &Scratch) -> Vec<u8> {
    std::fs::read(scratch.project().join("changes.log")).unwrap()
}

/// Anna's Moss stops, and its log is cut.
fn cut_and_open(band: &mut Band, scratch: &Scratch, start: usize, cut: Cut) -> Option<()> {
    band.editors[0] = editor(0);
    let log = log_of(scratch);
    let end = cut(&log, start)?;
    std::fs::write(scratch.project().join("changes.log"), &log[..end]).unwrap();
    let clock = Clock::fixed(1_000_000);
    let opened = Editor::open_with(&scratch.project(), person(0), 1000 << 40, clock);
    band.editors[0] = opened.unwrap().0;
    Some(())
}

/// Until nobody has anything more to say. Returns the regions and what Anna hears, without ids,
/// because those can be others after a crash.
fn everything_arrives(band: &mut Band, way: &Way, track: TrackId) -> (Vec<(Ticks, Ticks)>, String) {
    everything_arrives_and_is_told(band, way);
    let anna = &band.editors[0];
    (regions(anna), heard(anna, track))
}

/// The same, with what each of them is told.
fn everything_arrives_and_is_told(band: &mut Band, way: &Way) -> Vec<Vec<EditConflict>> {
    let is_new = |change: &&Change| band.server.iter().all(|other| other.id != change.id);
    let unsent = band.editors[0].unsent().filter(is_new).cloned();
    let unsent: Vec<_> = unsent.collect();
    band.server.extend(unsent);
    band.editors[0].take_outgoing();
    way.settle(band)
}

/// The log ends at each byte behind `start`.
fn at_each_byte(n: usize) -> impl Fn(&[u8], usize) -> Option<usize> {
    move |log, start| (start..=log.len()).nth(n)
}

/// Ben cuts a region while Anna cuts it at another place and Carla moves it. Anna also writes a
/// note into a region that Ben joins with another one. She is the last whom the server hears, so
/// her Moss takes back her cut, and makes the note and the cut again. Not yet: it has only got
/// everything.
fn before_making_again(scratch: &Scratch) -> (Band, Way, TrackId) {
    let mut band = Band::new(3);
    on_disk(&mut band, 0, scratch);
    let anna = &mut band.editors[0];
    let keys = anna.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let long = anna.chords(keys, 0, 4 * BAR);
    let pair = [5, 6].map(|bar| anna.chords(keys, bar * BAR, BAR));
    let way = Way {
        order: vec![1, 2, 0],
        late: 0,
    };
    way.part(&mut band);
    let ben = &mut band.editors[1];
    ben.split_clips(&[long], BAR).unwrap();
    ben.join_clips(&pair).unwrap();
    let carla = &mut band.editors[2];
    let target = ClipTarget {
        clip: long,
        track: keys,
        start: 8 * BAR,
    };
    carla.move_clips(&[target]).unwrap();
    let anna = &mut band.editors[0];
    anna.split_clips(&[long], 3 * BAR).unwrap();
    let source = anna.project().clip(pair[1]).unwrap().source;
    anna.add_notes(source, &[note(BEAT, BEAT, 99)]).unwrap();
    for who in [1, 2, 0] {
        band.sync(who);
    }
    (band, way, keys)
}

/// `is_sent` is whether the others have got it before the crash. Then the power was gone, and the
/// disk did not have it yet.
fn made_again(scratch: &Scratch, is_sent: bool, cut: Cut) -> Option<(Vec<(Ticks, Ticks)>, String)> {
    let (mut band, way, keys) = before_making_again(scratch);
    let start = log_of(scratch).len();
    assert_eq!(band.editors[0].settle_crossings().unwrap(), []);
    if is_sent {
        band.server.extend(band.editors[0].take_outgoing());
    }
    cut_and_open(&mut band, scratch, start, cut)?;
    Some(everything_arrives(&mut band, &way, keys))
}

/// The same without a crash.
fn made_again_at_once(name: &str) -> (Vec<(Ticks, Ticks)>, String) {
    let whole = made_again(&Scratch::new(name), false, &|log, _| Some(log.len())).unwrap();
    let cuts = whole.0.iter().filter(|(start, _)| *start >= 8 * BAR);
    assert_eq!(cuts.count(), 3, "{whole:?}");
    assert!(whole.1.contains("key: 99"), "{whole:?}");
    whole
}

#[test]
fn a_split_that_is_made_again_survives_a_crash() {
    let name = "cut-while-settling";
    let whole = made_again_at_once(name);
    for is_sent in [false, true] {
        let all = (0..).map_while(|n| made_again(&Scratch::new(name), is_sent, &at_each_byte(n)));
        let all: Vec<_> = all.collect();
        assert!(all.len() > 200);
        for (n, left) in all.into_iter().enumerate() {
            assert_eq!(left, whole, "{is_sent} {n}");
        }
    }
}

/// The kind of each record that the log has behind `start`.
fn kinds_behind(log: &[u8], start: usize) -> Vec<u8> {
    let ends = ends_of_records(log, start);
    let starts = [start].into_iter().chain(ends.clone());
    let kinds = starts.zip(ends).map(|(start, _)| log[start + 8]);
    kinds.collect()
}

/// Versions up to 0.2.13 skip what they do not know: see the end of the `match` in `read_log` of
/// `project_folder.rs` at the tag v0.2.10. The other records are the same as before.
#[test]
fn an_older_moss_skips_what_belongs_together() {
    let scratch = Scratch::new("groups-and-older");
    let (mut band, ..) = before_making_again(&scratch);
    band.editors[0].settle_crossings().unwrap();
    let log = log_of(&scratch);
    let old = without_records(&log, &[8]);
    let groups = kinds_behind(&log, 8)
        .into_iter()
        .filter(|kind| *kind == 8)
        .count();
    assert!(groups > 1, "{groups}");
    let (new, old) = (read_log(&log).unwrap(), read_log(&old).unwrap());
    assert!(!new.is_damaged && !old.is_damaged);
    assert_eq!(new.records, old.records);
}

/// The song shows it already. So it goes to the disk in front of what Anna does next. If she
/// closes the song before that, the next start makes it again.
#[test]
fn a_full_disk_while_settling_loses_no_split() {
    let name = "full-while-settling";
    let whole = made_again_at_once(name);
    let nothing: fn(&mut Editor, TrackId) = |_, _| {};
    let rename: fn(&mut Editor, TrackId) = |e, track| e.rename_track(track, "Piano").unwrap();
    let open_again: fn(&mut Editor, TrackId) = |e, _| {
        let there = e.read_alternative(e.alternative()).unwrap();
        e.go_to(there).unwrap();
    };
    for (does, act) in [("closes", nothing), ("edits", rename), ("goes", open_again)] {
        for is_sent in [false, true] {
            let scratch = Scratch::new(name);
            let (mut band, way, keys) = before_making_again(&scratch);
            let before = log_of(&scratch);
            let anna = &mut band.editors[0];
            anna.folder_mut().unwrap().break_log();
            let settled = anna.settle_crossings();
            assert!(matches!(settled, Err(EditError::Disk(_))), "{settled:?}");
            let project = anna.project().clone();
            let renamed = anna.rename_track(keys, "Piano");
            assert!(matches!(renamed, Err(EditError::Disk(_))), "{renamed:?}");
            assert!(matches!(anna.check_disk(), Err(EditError::Disk(_))));
            assert!(anna.folder_mut().unwrap().flush().is_err());
            assert_eq!(anna.project(), &project);
            assert_eq!(log_of(&scratch), before);

            anna.folder_mut().unwrap().mend_log();
            act(anna, keys);
            let project = anna.project().clone();
            let length = anna.folder().unwrap().log_length() as usize;
            if is_sent {
                band.server.extend(anna.take_outgoing());
            }
            cut_and_open(&mut band, &scratch, 0, &|log, _| Some(log.len())).unwrap();
            let written = log_of(&scratch).len();
            assert_eq!(written > before.len(), does != "closes");
            if written > before.len() {
                assert_eq!(written, length, "{does}: only once");
                assert_eq!(band.editors[0].project(), &project, "{does}");
            }
            let heard = everything_arrives(&mut band, &way, keys);
            assert_eq!(heard, whole, "{does} {is_sent}");
        }
    }
}

/// Anna removes a section while Ben makes it shorter. He is first, so her Moss takes hers back, but
/// it cannot save that. Returns what `settle_crossings` said.
fn taken_back_on_a_full_disk(
    scratch: &Scratch,
) -> (Band, Way, Result<Vec<EditConflict>, EditError>) {
    let mut band = Band::new(2);
    on_disk(&mut band, 0, scratch);
    let song = song(&mut band.editors[0]);
    let way = Way {
        order: vec![1, 0],
        late: 0,
    };
    way.part(&mut band);
    let verse = song.sections[1];
    band.editors[1].resize_song_section(verse, 3 * BAR).unwrap();
    band.editors[0].remove_song_sections(&[verse]).unwrap();
    band.sync(1);
    band.sync(0);
    let anna = &mut band.editors[0];
    anna.folder_mut().unwrap().break_log();
    let settled = anna.settle_crossings();
    (band, way, settled)
}

#[test]
fn a_full_disk_while_settling_does_not_hide_what_was_taken_back() {
    for more_comes in [false, true] {
        let scratch = Scratch::new("full-and-told");
        let (mut band, way, settled) = taken_back_on_a_full_disk(&scratch);
        assert!(matches!(settled, Err(EditError::Disk(_))), "{settled:?}");
        let anna = &mut band.editors[0];
        assert_eq!(anna.project().song_sections().len(), 4, "it is taken back");
        if more_comes {
            anna.folder_mut().unwrap().mend_log();
            band.editors[1].audio_track();
            band.sync(1);
            band.sync(0);
        }
        // The next tick.
        let anna = &mut band.editors[0];
        let told = anna.settle_crossings().unwrap();
        assert_eq!(outcomes(&told), [Outcome::TakenBack]);
        assert_eq!(anna.settle_crossings().unwrap(), []);
        anna.folder_mut().unwrap().mend_log();
        anna.rename_project("After").unwrap();
        assert_eq!(way.settle(&mut band), [[], []], "only once");
    }
}

/// If they did, and Moss crashed, the next start could decide something else.
#[test]
fn the_others_get_only_what_the_disk_has() {
    let scratch = Scratch::new("full-and-sent");
    let (mut band, way, _) = taken_back_on_a_full_disk(&scratch);
    let anna = &mut band.editors[0];
    assert_eq!(anna.take_outgoing(), []);
    anna.folder_mut().unwrap().mend_log();
    assert_eq!(anna.take_outgoing(), []);
    anna.rename_project("After").unwrap();
    let sent = anna.take_outgoing();
    assert_eq!(sent.len(), 2, "{sent:?}");
    let log = read_log(&log_of(&scratch)).unwrap().records;
    for change in &sent {
        assert!(log.contains(&Logged::Change(change.clone())), "{change:?}");
    }
    band.server.extend(sent);
    way.settle(&mut band);
    assert_eq!(band.editors[1].project().name(), "After");
}

/// Save As leaves the original behind, and with it all that the disk has refused. This does what
/// `Session::save_as_confirmed` does.
#[test]
fn save_as_sends_only_what_the_original_has() {
    // Nobody hears that a note is there twice, until somebody moves one of the two.
    let notes = |editor: &Editor| {
        let project = editor.project();
        let clips = project.clips().map(|clip| {
            let notes = project.notes(clip.source);
            let notes = notes.iter().map(|n| (n.start, n.length, n.key));
            let mut notes: Vec<_> = notes.collect();
            notes.sort_unstable();
            (clip.start, notes)
        });
        let mut clips: Vec<_> = clips.collect();
        clips.sort_unstable();
        clips
    };
    let mut wrong = Vec::new();
    let mut whole = None;
    for (disk, is_full, has_room) in [
        ("never full", false, true),
        ("full", true, false),
        ("with room again", true, true),
    ] {
        let scratch = Scratch::new("full-and-saved-as");
        let (mut band, way, keys) = before_making_again(&scratch);
        let anna = &mut band.editors[0];
        if is_full {
            anna.folder_mut().unwrap().break_log();
            assert!(matches!(anna.settle_crossings(), Err(EditError::Disk(_))));
            assert_eq!(anna.take_outgoing(), [], "the tick sends nothing");
            if has_room {
                anna.folder_mut().unwrap().mend_log();
            }
        } else {
            anna.settle_crossings().unwrap();
        }
        let sent = anna.last_outgoing();
        let other_disk = Scratch::new("saved-as");
        anna.save_as(&other_disk.project()).unwrap();
        let log = read_log(&log_of(&scratch)).unwrap().records;
        let is_there = |change: &&Change| log.contains(&Logged::Change((*change).clone()));
        let written = sent.iter().filter(is_there).count();
        if written != sent.len() || sent.is_empty() == has_room {
            let n = sent.len();
            wrong.push(format!(
                "{disk}: {n} sent, {written} of them in the original"
            ));
        }
        // Later she goes on with the original.
        band.server.extend(sent);
        cut_and_open(&mut band, &scratch, 0, &|log, _| Some(log.len())).unwrap();
        // The first tick is there before the server has answered.
        band.editors[0].settle_crossings().unwrap();
        let heard = everything_arrives(&mut band, &way, keys);
        let [anna, ben] = [0, 1].map(|who| notes(&band.editors[who]));
        assert_eq!(anna, ben, "{disk}: everybody has the same");
        let now = (heard, anna);
        let whole = whole.get_or_insert_with(|| now.clone());
        if now != *whole {
            let hers = now.1.iter().flat_map(|(_, notes)| notes);
            let n = hers.filter(|(_, _, key)| *key == 99).count();
            wrong.push(format!("{disk}: another song, with her note {n} times"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A recording that the song has already, or one of nothing, changes nothing. What waits for its
/// safety copy is then the last change before it, and the disk can have refused that and more in
/// front of it.
#[test]
fn a_take_lets_nothing_go_that_the_disk_has_refused() {
    let scratch = Scratch::new("full-and-held-back");
    let (mut band, way, keys) = before_making_again(&scratch);
    let anna = &mut band.editors[0];
    anna.folder_mut().unwrap().break_log();
    assert!(matches!(anna.settle_crossings(), Err(EditError::Disk(_))));
    let made: Vec<_> = anna.outgoing().iter().map(|it| it.id).collect();
    let (last, front) = made.split_last().unwrap();
    assert!(!front.is_empty());
    assert_eq!(anna.take_outgoing_before(*last), []);
    anna.folder_mut().unwrap().mend_log();
    assert_eq!(anna.take_outgoing_before(*last), []);
    anna.rename_track(keys, "Piano").unwrap();
    let sent = anna.take_outgoing_before(*last);
    assert!(sent.iter().map(|it| &it.id).eq(front));
    band.server.extend(sent);
    way.settle(&mut band);
    assert_eq!(regions(&band.editors[1]), regions(&band.editors[0]));
}

/// Then only what says how far Anna's Moss has looked is not on the disk.
#[test]
fn a_full_disk_does_not_hold_back_what_it_has() {
    let scratch = Scratch::new("full-and-noted");
    let mut band = Band::new(2);
    on_disk(&mut band, 0, &scratch);
    band.sync_all();
    band.editors[1].audio_track();
    band.sync(1);
    band.sync(0);
    let anna = &mut band.editors[0];
    anna.rename_project("Saved").unwrap();
    anna.folder_mut().unwrap().break_log();
    assert_eq!(anna.settle_crossings().unwrap(), []);
    assert_eq!(anna.take_outgoing().len(), 1);
}

/// Ben joins the first two of three regions, and Anna the last two. She gets his join, and works
/// on before the server sends it once more.
fn joined_by_two(cut: Cut) -> Option<(Vec<(Ticks, Ticks)>, String)> {
    let scratch = Scratch::new("cut-while-receiving");
    let mut band = Band::new(2);
    on_disk(&mut band, 0, &scratch);
    let anna = &mut band.editors[0];
    let keys = anna.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let clips = [0, 1, 2].map(|bar| anna.chords(keys, bar * BAR, BAR));
    let way = Way {
        order: vec![1, 0],
        late: 0,
    };
    way.part(&mut band);
    band.editors[1].join_clips(&clips[..2]).unwrap();
    band.editors[0].join_clips(&clips[1..]).unwrap();
    band.sync(1);
    let start = log_of(&scratch).len();
    band.sync(0);
    cut_and_open(&mut band, &scratch, start, cut)?;
    band.editors[0].rename_track(keys, "Piano").unwrap();
    Some(everything_arrives(&mut band, &way, keys))
}

#[test]
fn a_change_cut_off_from_its_number_is_received_again() {
    let whole = joined_by_two(&|log, _| Some(log.len())).unwrap();
    assert_eq!(whole.0, [(0, 2 * BAR), (2 * BAR, 3 * BAR)]);
    let all = (0..).map_while(|n| joined_by_two(&at_each_byte(n)));
    let all: Vec<_> = all.collect();
    assert!(all.len() > 3);
    for (n, left) in all.into_iter().enumerate() {
        assert_eq!(left, whole, "{n}");
    }
}

/// Anna has played key 99 into a region that Ben deletes. She gets that while she plays key 98
/// somewhere else, so her Moss has not looked at it yet when that lands. All of it can be in
/// another alternative than Main.
fn before_a_take_lands(folders: &[Scratch; 2], is_in_main: bool) -> (Band, Way, TrackId) {
    let mut band = Band::new(2);
    for (who, folder) in folders.iter().enumerate() {
        on_disk(&mut band, who, folder);
    }
    let anna = &mut band.editors[0];
    let keys = anna.synth_track("Serum");
    let region = anna.chords(keys, 0, 4 * BAR);
    if !is_in_main {
        let slow = anna.new_alternative("Slow").unwrap();
        band.sync(0);
        band.sync(1);
        band.editors[1].open_alternative(slow).unwrap();
    }
    let way = Way {
        order: vec![1, 0],
        late: 0,
    };
    way.part(&mut band);
    let played = [note(3 * BAR + BEAT, BEAT, 99)];
    band.editors[0]
        .record_midi(keys, Some(region), 3 * BAR, 4 * BAR, &played, &[])
        .unwrap();
    band.editors[1].delete_clips(&[region]).unwrap();
    band.sync(1);
    band.sync(0);
    (band, way, keys)
}

fn land(anna: &mut Editor, keys: TrackId) -> Result<(), EditError> {
    let played = [note(8 * BAR + BEAT, BEAT, 98)];
    let landed = anna.record_midi(keys, None, 8 * BAR, 9 * BAR, &played, &[]);
    landed.map(|_| ())
}

/// The take says that Moss has looked at all before it, unless the note behind it says something
/// else. Without the note, Anna would lose the first take and not hear of it.
#[test]
fn an_edit_and_its_note_are_both_there_or_neither() {
    let run = |is_in_main: bool, cut: Cut| {
        let folders = ["anna", "ben"].map(|who| Scratch::new(&format!("cut-behind-a-take-{who}")));
        let (mut band, way, keys) = before_a_take_lands(&folders, is_in_main);
        let start = log_of(&folders[0]).len();
        land(&mut band.editors[0], keys).unwrap();
        cut_and_open(&mut band, &folders[0], start, cut)?;
        let told = everything_arrives_and_is_told(&mut band, &way);
        let anna = &band.editors[0];
        Some((outcomes(&told[0]), regions(anna), heard(anna, keys)))
    };
    for is_in_main in [true, false] {
        let whole = run(is_in_main, &|log, _| Some(log.len())).unwrap();
        let none = run(is_in_main, &|_, start| Some(start)).unwrap();
        assert_eq!(whole.0, none.0);
        assert!(!whole.0.is_empty());
        assert!(whole.2.contains("key: 98") && !none.2.contains("key: 98"));
        assert!([&whole, &none].iter().all(|it| it.2.contains("key: 99")));
        let all = (0..).map_while(|n| run(is_in_main, &at_each_byte(n)));
        let all: Vec<_> = all.collect();
        assert!(all.len() > 200);
        let (last, all) = all.split_last().unwrap();
        assert_eq!(last, &whole);
        for (n, left) in all.iter().enumerate() {
            assert_eq!(left, &none, "{is_in_main} {n}");
        }
    }
}

/// A copy of a closed alternative has no folder. It collects what it would have written there, and
/// the open song writes that down.
#[test]
fn a_copy_collects_the_note_with_the_edit() {
    for is_in_main in [true, false] {
        let folders = ["anna", "ben"].map(|who| Scratch::new(&format!("collected-note-{who}")));
        let (mut band, _, keys) = before_a_take_lands(&folders, is_in_main);
        let read = || read_log(&log_of(&folders[0])).unwrap().records;
        let count = read().len();
        let anna = &mut band.editors[0];
        anna.records = Some(Vec::new());
        land(anna, keys).unwrap();
        let mut written = read().split_off(count);
        // Whoever writes them down adds whose session it is.
        written.retain(|it| !matches!(it, Logged::Here(_)));
        assert!(matches!(written[..], [Logged::Change(_), Logged::Told(..)]));
        assert_eq!(anna.records.take().unwrap(), written);
    }
}

/// Then the log and the others have nothing of it, and the next try writes both.
#[test]
fn a_refused_note_refuses_the_edit() {
    for (is_in_main, kind) in [(true, 3), (false, 6)] {
        let folders = ["anna", "ben"].map(|who| Scratch::new(&format!("refused-note-{who}")));
        let (mut band, way, keys) = before_a_take_lands(&folders, is_in_main);
        let before = log_of(&folders[0]);
        let anna = &mut band.editors[0];
        let (project, steps) = (anna.project().clone(), anna.history_len());
        REFUSED.set(Some(kind));
        let landed = land(anna, keys);
        REFUSED.set(None);
        assert!(matches!(landed, Err(EditError::Disk(_))), "{landed:?}");
        assert_eq!((anna.project(), anna.history_len()), (&project, steps));
        assert_eq!(anna.outgoing(), []);
        assert!(log_of(&folders[0]) == before);

        land(anna, keys).unwrap();
        let log = log_of(&folders[0]);
        assert_eq!(kinds_behind(&log, before.len()), [8, 0, kind]);
        assert_eq!(way.settle(&mut band)[0].len(), 1);
    }
}

/// That is nearly every edit, and the log would grow for nothing.
#[test]
fn an_edit_without_news_is_written_as_before() {
    let scratch = Scratch::new("without-news");
    let mut band = Band::new(2);
    on_disk(&mut band, 0, &scratch);
    band.editors[0].audio_track();
    band.sync_all();
    let anna = &mut band.editors[0];
    assert_eq!(anna.settle_crossings().unwrap(), []);
    let start = log_of(&scratch).len();
    anna.rename_project("After").unwrap();
    let change = anna.take_outgoing().pop().unwrap().to_bytes();
    let log = log_of(&scratch);
    assert_eq!(kinds_behind(&log, start), [0]);
    assert_eq!(
        log[start..start + 4],
        (change.len() as u32 + 1).to_le_bytes()
    );
    assert!(log[start + 9..] == change);
}
