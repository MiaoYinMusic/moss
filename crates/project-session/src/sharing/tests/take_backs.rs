//! One of two crossed steps waits for its author, and the others see that.

use moss_project_model::{ControlKind, EditError, NewControl, NewNote, PersonId, SongSectionId};

use super::super::take_backs::PATIENCE;
use super::*;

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
    });
    assert!(anna.editor().awaited().is_empty());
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
            ben.close();
            anna.until("he is gone", |s| s.sharing.people.online().is_empty());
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
    ben.close();
    anna.until("he is gone", |s| s.sharing.people.online().is_empty());
    anna.tick();
    assert_eq!(wait(&mut anna).len(), 1);
    ben.open();
    settle(anna, ben, him);
}

/// If Ben is there and does nothing, his Moss has decided. What it has not taken back by then
/// it never will, and that does not change when he goes.
#[test]
fn whoever_is_there_with_nothing_to_do_is_not_waited_for() {
    let (mut anna, mut ben, parts) = together();
    let him = ben.editor().me();
    // The others see no recording.
    is_busy(&mut ben, true);
    move_sections([&mut anna, &mut ben], &parts);
    assert_eq!(wait(&mut anna), [""; 0]);
    assert!(!is_shown(&anna, him));
    ben.close();
    anna.until("he is gone", |s| s.sharing.people.online().is_empty());
    anna.tick();
    assert_eq!(wait(&mut anna), [""; 0]);
    assert!(!is_shown(&anna, him));
}

/// Neither does a copy of it. What Ben's Moss takes back never comes there.
#[test]
fn a_song_that_is_not_shared_any_more_waits_for_nobody() {
    let (mut anna, mut ben, parts) = together();
    let him = ben.editor().me();
    is_busy(&mut ben, true);
    move_sections([&mut anna, &mut ben], &parts);
    ben.close();
    anna.until("he is gone", |s| s.sharing.people.online().is_empty());
    anna.tick();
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
