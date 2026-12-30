//! One of two crossed steps waits for its author, and the others see that.

use moss_project_model::{
    ChangeId, ControlKind, EditError, NewControl, NewNote, PersonId, SongSectionId,
};

use super::super::take_backs::PATIENCE;
use super::*;
use crate::support::{LIMIT, TempFolder};

/// Anna, who shares, and Ben, with three sections. Anna has looked at them.
fn together() -> (Rig, Rig, Vec<SongSectionId>) {
    let mut anna = shared();
    let mut ben = Rig::without_project("Ben");
    ben.join(&anna.sharing().invite.clone().unwrap());
    let parts = anna.edit(|e| {
        let names = ["Intro", "Verse", "Chorus"];
        (names.iter())
            .map(|name| e.add_song_section(name, 4 * TICKS_PER_QUARTER))
            .collect::<Result<Vec<_>, _>>()
    });
    until([&mut anna, &mut ben], "the same", |[anna, ben]| {
        let [a, b] = [&anna.editor(), &ben.editor()].map(|e| e.document());
        ben.sharing().unsent == 0 && a == b && anna.sharing.take_backs.steps.is_some()
    });
    (anna, ben, parts.unwrap())
}

/// Ben's Moss cannot take anything back before this is over.
fn is_busy(ben: &mut Rig, is_busy: bool) {
    ben.core.transport.recording = is_busy;
}

/// Both do something at the same moment, and hers is first at the server.
fn cross(
    [anna, ben]: [&mut Rig; 2],
    hers: impl FnOnce(&mut Editor) -> Result<(), EditError>,
    his: impl FnOnce(&mut Editor) -> Result<(), EditError>,
) {
    anna.edit(hers).unwrap();
    anna.until("the server has hers", |s| s.sharing().unsent == 0);
    ben.edit(his).unwrap();
    until([anna, ben], "both are there", |[anna, ben]| {
        let him = ben.editor().me();
        ben.sharing().unsent == 0 && anna.editor().awaited().contains(&him)
    });
}

fn move_sections([anna, ben]: [&mut Rig; 2], parts: &[SongSectionId]) {
    let hers = |e: &mut Editor| e.move_song_sections(&[parts[2]], Some(parts[0]));
    cross([anna, ben], hers, |e| {
        e.move_song_sections(&[parts[0]], None)
    });
}

fn leaves(ben: &mut Rig, anna: &mut Rig) {
    ben.close();
    anna.until("he is gone", |s| s.sharing.people.online().is_empty());
    anna.tick();
}

/// As if it had been longer than anybody needs who is there. Returns what Anna is told.
fn wait(anna: &mut Rig) -> Vec<String> {
    for (_, wait) in anna.sharing.take_backs.steps.iter_mut().flatten() {
        wait.since -= PATIENCE;
    }
    anna.sharing.heard_at = Instant::now().checked_sub(super::super::QUIET);
    let before = anna.notices().len();
    for _ in 0..3 {
        anna.tick();
    }
    let told = anna.notices().split_off(before);
    let about = told.into_iter().filter(|it| it.contains("taken back"));
    about.collect()
}

fn is_shown(anna: &Rig, him: PersonId) -> bool {
    let people = anna.people();
    people.iter().any(|it| it.id == him && it.has_to_take_back)
}

fn settle(mut anna: Rig, mut ben: Rig, him: PersonId) {
    until([&mut anna, &mut ben], "settled", |[anna, ben]| {
        anna.editor().document() == ben.editor().document()
            && ben.sharing().unsent == 0
            && !is_shown(anna, him)
            // He is there again before his Moss has decided. If the step stays, the songs are the
            // same all the time, and only this says that he has.
            && anna.editor().awaited().is_empty()
    });
    assert_eq!(wait(&mut anna), [""; 0]);
}

#[test]
fn a_step_that_is_not_taken_back_is_told_until_it_is() {
    for records in [false, true] {
        let (mut anna, mut ben, parts) = together();
        let him = ben.editor().me();
        if records {
            let (track, _) = ben.add_instrument("Keys");
            ben.core.preferences.count_in_bars = 0;
            ben.select_track(Some(track));
            ben.record().unwrap();
        } else {
            is_busy(&mut ben, true);
        }
        move_sections([&mut anna, &mut ben], &parts);
        if records {
            until([&mut anna, &mut ben], "she sees it", |[anna, _]| {
                anna.sharing.people.is_recording(him)
            });
        } else {
            leaves(&mut ben, &mut anna);
        }
        anna.tick();
        assert!(!is_shown(&anna, him), "he can still do it at once");
        let told = wait(&mut anna);
        assert!(
            told.len() == 1 && told[0].starts_with("One of Ben’s"),
            "{told:?}"
        );
        assert!(is_shown(&anna, him));
        assert_eq!(wait(&mut anna), [""; 0], "once is enough");
        // Also if he has come back for a moment and is gone again.
        for (_, wait) in anna.sharing.take_backs.steps.iter_mut().flatten() {
            wait.is_away = false;
        }
        assert!(anna.tick().sharing);
        assert!(!is_shown(&anna, him));
        assert_eq!(wait(&mut anna), [""; 0]);
        assert!(is_shown(&anna, him));

        // Whoever opens the song sees it, too, but has heard it before.
        anna.open();
        assert!(!is_shown(&anna, him));
        until_looked(&mut anna);
        assert_eq!(wait(&mut anna), [""; 0]);
        assert!(is_shown(&anna, him));

        if records {
            ben.cancel_recording();
        } else {
            ben.open();
        }
        settle(anna, ben, him);
    }
}

fn until_looked(anna: &mut Rig) {
    // What takes his step back could still be on its way.
    assert!(anna.sharing.take_backs.steps.is_none() && !anna.sharing.is_quiet());
    anna.until("she has looked", |s| s.sharing.take_backs.steps.is_some());
    assert!(anna.sharing.is_quiet());
}

/// His notes differ from those that she has joined, so his copy puts both together.
#[test]
fn nobody_waits_for_a_step_that_stays() {
    let (mut anna, mut ben, _) = together();
    let him = ben.editor().me();
    let bar = 4 * TICKS_PER_QUARTER;
    let note = |start, key| NewNote {
        start,
        length: TICKS_PER_QUARTER,
        key,
        velocity: 90,
        hold: Default::default(),
    };
    let made = anna.edit(|e| {
        let keys = e.add_track(TrackKind::Instrument, "Keys", None)?;
        let clips = [0, bar, 2 * bar].map(|start| e.add_midi_clip(keys, start, bar, "Chords"));
        let clips = clips.into_iter().collect::<Result<Vec<_>, _>>()?;
        for clip in &clips {
            let source = e.project().clip(*clip).unwrap().source;
            e.add_notes(source, &[note(0, 60), note(TICKS_PER_QUARTER, 64)])?;
        }
        Ok::<_, EditError>(clips)
    });
    let clips = made.unwrap();
    until([&mut anna, &mut ben], "the same", |[anna, ben]| {
        anna.editor().document() == ben.editor().document()
    });
    is_busy(&mut ben, true);
    let hers = |e: &mut Editor| {
        let source = e.project().clip(clips[2]).unwrap().source;
        e.join_clips(&clips[..2])?;
        let bend = NewControl::new(TICKS_PER_QUARTER, ControlKind::PitchBend, 0.5);
        e.add_controls(source, &[bend])?;
        let first = e.project().notes(source)[0].id;
        e.delete_notes(source, &[first])?;
        e.add_notes(source, &[note(TICKS_PER_QUARTER, 99)])?;
        Ok(())
    };
    cross([&mut anna, &mut ben], hers, |e| {
        let joined = e.join_clips(&clips[1..])?;
        e.rename_clips(&[joined], "Mine")
    });
    leaves(&mut ben, &mut anna);
    assert_eq!(wait(&mut anna).len(), 1);
    ben.open();
    settle(anna, ben, him);
}

/// Whoever is there decides at once. But his window can hang, and the server only finds out after
/// a while that a connection is gone. So that he has been there means nothing once he is not.
#[test]
fn whoever_is_there_is_only_waited_for_after_they_go() {
    let (mut anna, mut ben, parts) = together();
    let him = ben.editor().me();
    // The others see no recording.
    is_busy(&mut ben, true);
    move_sections([&mut anna, &mut ben], &parts);
    assert_eq!(wait(&mut anna), [""; 0]);
    assert!(!is_shown(&anna, him));
    leaves(&mut ben, &mut anna);
    assert!(!is_shown(&anna, him));
    assert_eq!(wait(&mut anna).len(), 1);
    assert!(is_shown(&anna, him));
    ben.open();
    settle(anna, ben, him);
}

/// Both are in Main and know of “Slow”. Ben's Moss does not look at a closed one by itself.
fn with_slow([anna, ben]: [&mut Rig; 2]) -> ChangeId {
    let slow = anna.core.editor.new_alternative("Slow").unwrap();
    anna.core.editor.open_alternative(ChangeId::MAIN).unwrap();
    let pace = &mut ben.sharing.settling.pace;
    (pace.quiet, pace.latest) = (2 * LIMIT, 2 * LIMIT);
    until([anna, ben], "he knows of it", |[anna, ben]| {
        anna.sharing().unsent == 0 && ben.editor().alternatives().len() == 2
    });
    slow
}

/// His Moss looks at Main some seconds later then, and he does not have to go back.
#[test]
fn whoever_has_another_alternative_open_is_not_waited_for() {
    let (mut anna, mut ben, parts) = together();
    let him = ben.editor().me();
    let slow = with_slow([&mut anna, &mut ben]);
    is_busy(&mut ben, true);
    move_sections([&mut anna, &mut ben], &parts);
    ben.core.editor.open_alternative(slow).unwrap();
    is_busy(&mut ben, false);
    until(
        [&mut anna, &mut ben],
        "she sees where he is",
        |[anna, _]| {
            let elsewhere = anna.sharing.people.elsewhere(ChangeId::MAIN);
            elsewhere.get(&him) == Some(&slow)
        },
    );
    assert_eq!(wait(&mut anna), [""; 0]);
    assert!(!is_shown(&anna, him));

    ben.sharing.settling.pace.quiet = Duration::ZERO;
    until([&mut anna, &mut ben], "he takes it back", |[anna, _]| {
        anna.editor().awaited().is_empty()
    });
    assert_eq!(ben.editor().alternative(), slow);
    assert_eq!(wait(&mut anna), [""; 0]);
}

/// Up to 0.2.14, Moss looks only at Main. So Ben's step stays in “Slow”, although he is there.
#[test]
fn an_older_moss_takes_nothing_back_in_another_alternative() {
    let (mut anna, mut ben, parts) = together();
    let him = ben.editor().me();
    ben.core.is_older = true;
    // He only tells what is new.
    ben.seek(TICKS_PER_QUARTER);
    is_busy(&mut ben, true);
    move_sections([&mut anna, &mut ben], &parts);
    anna.core.editor.new_alternative("Slow").unwrap();
    until(
        [&mut anna, &mut ben],
        "she sees his version",
        |[anna, _]| anna.sharing.people.knows_only_main(him),
    );
    assert_eq!(wait(&mut anna).len(), 1);
    assert!(is_shown(&anna, him));
}

/// What Ben's Moss takes back never comes to a copy of the song.
#[test]
fn a_song_that_is_not_shared_any_more_waits_for_nobody() {
    let (mut anna, mut ben, parts) = together();
    let him = ben.editor().me();
    is_busy(&mut ben, true);
    move_sections([&mut anna, &mut ben], &parts);
    leaves(&mut ben, &mut anna);
    assert_eq!(wait(&mut anna).len(), 1);
    assert!(is_shown(&anna, him));
    let (copy, song) = (anna.folder().join("Copy.moss"), anna.song());
    anna.save_as(&copy).unwrap();
    anna.tick();
    assert_eq!(wait(&mut anna), [""; 0]);
    assert!(!is_shown(&anna, him));
    assert!(anna.editor().awaited().contains(&him), "it has both");

    anna.open_song(&song);
    until_looked(&mut anna);
    wait(&mut anna);
    assert!(is_shown(&anna, him));
    anna.stop_sharing().unwrap();
    assert!(anna.tick().sharing);
    wait(&mut anna);
    assert!(!is_shown(&anna, him));
}

/// There can always be somebody who changes something, so she does not wait until it is quiet.
#[test]
fn the_line_comes_while_others_work_on() {
    let (mut anna, mut ben, parts) = together();
    let him = ben.editor().me();
    is_busy(&mut ben, true);
    move_sections([&mut anna, &mut ben], &parts);
    leaves(&mut ben, &mut anna);
    for (_, wait) in anna.sharing.take_backs.steps.iter_mut().flatten() {
        wait.since -= PATIENCE;
    }
    anna.sharing.heard_at = Some(Instant::now() + Duration::from_secs(600));
    anna.tick();
    assert!(!anna.sharing.is_quiet());
    assert!(is_shown(&anna, him));
}

/// While she records, Moss does not look at what comes. It does not know then that his step is
/// taken back already.
#[test]
fn nobody_is_waited_for_because_she_records() {
    let (mut anna, mut ben, parts) = together();
    let him = ben.editor().me();
    is_busy(&mut ben, true);
    move_sections([&mut anna, &mut ben], &parts);
    is_busy(&mut anna, true);
    let both = ben.editor().history_len();
    is_busy(&mut ben, false);
    until([&mut anna, &mut ben], "he takes it back", |[anna, ben]| {
        ben.editor().history_len() > both
            && ben.sharing().unsent == 0
            && anna.editor().document() == ben.editor().document()
    });
    leaves(&mut ben, &mut anna);
    assert!(anna.editor().awaited().contains(&him), "she has not looked");
    assert_eq!(wait(&mut anna), [""; 0]);
    assert!(!is_shown(&anna, him));
    is_busy(&mut anna, false);
    anna.tick();
    assert!(anna.editor().awaited().is_empty());
}

/// Nothing more comes then, so she need not wait for it before the first look.
#[test]
fn whoever_has_no_connection_sees_it_too() {
    let (mut anna, mut ben, parts) = together();
    let him = ben.editor().me();
    is_busy(&mut ben, true);
    move_sections([&mut anna, &mut ben], &parts);
    leaves(&mut ben, &mut anna);
    for status in [SharingStatus::Offline, SharingStatus::Refused] {
        anna.open();
        anna.until("connected", |s| {
            s.sharing().status == SharingStatus::Connected
        });
        anna.sharing.take_backs = Default::default();
        anna.sharing.state.status = status(String::new());
        anna.tick();
        assert_eq!(wait(&mut anna), [""; 0]);
        assert!(is_shown(&anna, him));
    }
}

/// They come one after the other, but the message and the line are about the person.
#[test]
fn two_steps_of_the_same_person_are_told_once() {
    let (mut anna, mut ben, parts) = together();
    let him = ben.editor().me();
    let bar = 4 * TICKS_PER_QUARTER;
    let made = anna.edit(|e| {
        let bass = e.add_track(TrackKind::Instrument, "Bass", None)?;
        let clips = [0, bar, 2 * bar].map(|start| e.add_midi_clip(bass, start, bar, "Line"));
        let clips = clips.into_iter().collect::<Result<Vec<_>, _>>()?;
        let source = e.project().clip(clips[1]).unwrap().source;
        let note = NewNote {
            start: 0,
            length: TICKS_PER_QUARTER,
            key: 40,
            velocity: 90,
            hold: Default::default(),
        };
        e.add_notes(source, &[note])?;
        Ok::<_, EditError>(clips)
    });
    let clips = made.unwrap();
    until([&mut anna, &mut ben], "the same", |[anna, ben]| {
        anna.editor().document() == ben.editor().document()
    });
    is_busy(&mut ben, true);
    let hers = |e: &mut Editor| {
        e.move_song_sections(&[parts[2]], Some(parts[0]))?;
        e.join_clips(&clips[..2]).map(drop)
    };
    cross([&mut anna, &mut ben], hers, |e| {
        e.move_song_sections(&[parts[0]], None)?;
        e.join_clips(&clips[1..]).map(drop)
    });
    anna.until("she waits for both", |s| {
        s.editor().awaited_steps().len() == 2
    });
    leaves(&mut ben, &mut anna);
    let before = anna.notices().len();
    let steps = anna.sharing.take_backs.steps.as_mut().unwrap();
    steps.values_mut().next().unwrap().since -= PATIENCE;
    anna.tick();
    assert_eq!(anna.notices().len(), before + 1);
    assert_eq!(wait(&mut anna), [""; 0]);
    assert!(is_shown(&anna, him));
}

/// Moss would say to Ben that it waits for Ben.
#[test]
fn nobody_waits_for_their_own_other_computer() {
    let (mut anna, mut ben, parts) = together();
    let folder = TempFolder::new("Ben");
    let profile = folder.path().join("profile");
    std::fs::create_dir(&profile).unwrap();
    let file = "profile.txt";
    std::fs::copy(ben.profile.folder().join(file), profile.join(file)).unwrap();
    let mut other = Rig::left_by_another(folder);
    other.join(&anna.sharing().invite.clone().unwrap());
    let him = ben.editor().me();
    assert_eq!(other.editor().me(), him);
    until([&mut anna, &mut other], "the same", |[anna, other]| {
        anna.editor().document() == other.editor().document()
    });
    is_busy(&mut other, true);
    move_sections([&mut anna, &mut other], &parts);
    ben.until("he has both", |s| s.editor().awaited().contains(&him));
    other.close();
    assert_eq!(wait(&mut ben), [""; 0]);
    assert!(!is_shown(&ben, him));
}

/// Another song is open then. What waits in it is no news.
#[test]
fn going_to_another_alternative_begins_anew() {
    let (mut anna, mut ben, parts) = together();
    let him = ben.editor().me();
    is_busy(&mut ben, true);
    move_sections([&mut anna, &mut ben], &parts);
    leaves(&mut ben, &mut anna);
    assert_eq!(wait(&mut anna).len(), 1);
    // Only the way back to Main is there in a shared song.
    anna.core.editor.new_alternative("Slow").unwrap();
    anna.open_alternative(ChangeId::MAIN).unwrap();
    assert!(anna.tick().sharing);
    assert!(!is_shown(&anna, him));
    assert_eq!(wait(&mut anna), [""; 0]);
    assert!(is_shown(&anna, him));
}
