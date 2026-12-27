//! A track is frozen in one alternative of the song. In the others it plays what it played
//! there, and nothing that happens to it in one takes the file of another away.

// See scripts/windows-skips.txt.
#![cfg(unix)]

#[path = "support/freezing.rs"]
mod freezing;
mod support;

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use freezing::*;
use moss_project_model::demo::SplitMix64;
use moss_project_model::{ChangeId, FreezeKey, TrackId};
use moss_project_session::FreezeState::{self, Changed, Frozen, Live};
use support::{Rig, peak};

const MAIN: ChangeId = ChangeId::MAIN;

/// Its file is in memory, or its plug-ins run.
fn settle(rig: &mut Rig, track: TrackId) {
    rig.until("nothing is on its way", |rig| rig.jobs().is_empty());
    match rig.freeze_state(track) {
        Frozen => until_unloaded(rig),
        _ => until_all_play(rig, track),
    }
}

#[track_caller]
fn go_to(rig: &mut Rig, to: ChangeId, track: TrackId, expected: FreezeState) {
    let before = rig.notices().len();
    rig.open_alternative(to).unwrap();
    assert_eq!(rig.freeze_state(track), expected);
    settle(rig, track);
    assert_eq!(rig.freeze_state(track), expected);
    assert_eq!(rig.notices()[before..], [""; 0]);
}

#[test]
fn a_track_is_frozen_in_each_alternative_for_itself() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    let loads = rig.plugins.loads.get();
    let slow = rig.new_alternative("Slow").unwrap();
    assert_eq!(rig.freeze_state(track), Frozen);
    settle(&mut rig, track);
    assert_same("the new one", &heard, &listen(&mut rig, 2));
    assert_eq!(rig.plugins.loads.get(), loads);

    unfreeze(&mut rig, track);
    go_to(&mut rig, MAIN, track, Frozen);
    assert_same("Main", &heard, &listen(&mut rig, 2));
    go_to(&mut rig, slow, track, Live);
    assert_same("Slow", &heard, &listen(&mut rig, 2));
    rig.open();
    assert_eq!(rig.freeze_state(track), Live);
    go_to(&mut rig, MAIN, track, Frozen);
    rig.open();
    assert_eq!(rig.freeze_state(track), Frozen);
    assert_eq!(rig.notices(), [""; 0]);
}

#[test]
fn nothing_in_one_alternative_takes_the_file_of_another_away() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    let slow = rig.new_alternative("Slow").unwrap();
    tempo(&mut rig, 90.);
    settle(&mut rig, track);
    assert_eq!(rig.notices().len(), 1);
    go_to(&mut rig, MAIN, track, Frozen);
    assert_same("another tempo", &heard, &listen(&mut rig, 2));
    // Nobody has to hear of it twice.
    go_to(&mut rig, slow, track, Changed);

    play_notes(&mut rig, track, BAR, BAR);
    // At once, before Moss has looked at it.
    go_to(&mut rig, MAIN, track, Frozen);
    assert_same("an edit", &heard, &listen(&mut rig, 2));
    go_to(&mut rig, slow, track, Live);
    freeze(&mut rig, track).unwrap();
    go_to(&mut rig, MAIN, track, Frozen);
    assert_same("a file of its own", &heard, &listen(&mut rig, 2));
    go_to(&mut rig, slow, track, Frozen);

    rig.edit(|e| e.delete_tracks(&[track])).unwrap();
    // Now it tidies up.
    rig.open();
    rig.open_alternative(MAIN).unwrap();
    settle(&mut rig, track);
    assert_eq!(rig.freeze_state(track), Frozen);
    assert_same("no track any more", &heard, &listen(&mut rig, 2));
}

/// What both have in memory does not have to be read again.
#[test]
fn a_frozen_track_plays_on() {
    let mut rig = Rig::new("Anna");
    let (track, _) = frozen_bass(&mut rig);
    rig.new_alternative("Slow").unwrap();
    let moment = Duration::from_millis(100);
    rig.play_from(0);
    rig.play_for(Duration::from_millis(600));
    assert!(peak(&rig.play_for(moment)) > 0.02);
    rig.open_alternative(MAIN).unwrap();
    assert!(peak(&rig.play_for(moment)) > 0.02);
    assert_eq!(rig.freeze_state(track), Frozen);
}

#[test]
fn a_freeze_that_runs_has_to_end_first() {
    let mut rig = Rig::new("Anna");
    let (track, _) = bass(&mut rig);
    let slow = rig.new_alternative("Slow").unwrap();
    let job = rig.freeze_track(track).unwrap();
    let why = "Moss is still working on “Bass”. Wait until it is finished, or cancel it.";
    let refused = rig.open_alternative(MAIN).unwrap_err().to_string();
    assert_eq!(refused, why);
    let refused = rig.new_alternative("Short").unwrap_err().to_string();
    assert_eq!(refused, why);
    finish(&mut rig, job).unwrap();
    go_to(&mut rig, MAIN, track, Live);
    go_to(&mut rig, slow, track, Frozen);
}

/// Record Enable stays on when somebody goes to another alternative.
#[test]
fn an_armed_track_plays_live_until_nobody_records_it() {
    let mut rig = Rig::new("Anna");
    let (track, _) = frozen_bass(&mut rig);
    rig.new_alternative("Slow").unwrap();
    unfreeze(&mut rig, track);
    rig.arm_track(track, true);
    go_to(&mut rig, MAIN, track, Changed);
    rig.arm_track(track, false);
    until_unloaded(&mut rig);
    assert_eq!(rig.freeze_state(track), Frozen);
}

#[test]
fn a_copy_has_the_frozen_tracks_of_all_alternatives() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    let slow = rig.new_alternative("Slow").unwrap();
    tempo(&mut rig, 90.);
    settle(&mut rig, track);
    freeze(&mut rig, track).unwrap();
    let copy = rig.folder().join("Copy.moss");
    rig.save_as(&copy).unwrap();
    fs::remove_dir_all(rig.song()).unwrap();
    assert_eq!(rig.freeze_state(track), Frozen);
    go_to(&mut rig, MAIN, track, Frozen);
    assert_same("the bass", &heard, &listen(&mut rig, 2));
    rig.open_song(&copy);
    settle(&mut rig, track);
    assert_eq!(rig.freeze_state(track), Frozen);
    go_to(&mut rig, slow, track, Frozen);
}

#[test]
fn what_cannot_be_copied_plays_live_in_a_new_alternative() {
    let mut rig = Rig::new("Anna");
    let (track, heard) = frozen_bass(&mut rig);
    let folder = rig.song().join("freeze");
    let may = |bits| fs::set_permissions(&folder, fs::Permissions::from_mode(bits)).unwrap();
    may(0o500);
    let made = rig.new_alternative("Slow");
    may(0o700);
    made.unwrap();
    let text = "Some tracks are not frozen in the new alternative, because their files could not \
                be copied: Permission denied (os error 13).";
    settle(&mut rig, track);
    assert_eq!(rig.notices(), [text]);
    assert_eq!(rig.freeze_state(track), Live);
    assert_same("live", &heard, &listen(&mut rig, 2));
    go_to(&mut rig, MAIN, track, Frozen);
}

/// The file that a track has in each alternative, and what it has to say about that.
#[test]
fn whatever_happens_each_alternative_keeps_its_file() {
    for seed in 0..12 {
        let mut random = SplitMix64(seed);
        let mut rig = Rig::new("Anna");
        let (track, _) = bass(&mut rig);
        let mut files: BTreeMap<ChangeId, Option<FreezeKey>> = BTreeMap::from([(MAIN, None)]);
        let mut steps = Vec::new();
        for step in 0..16 {
            let here = rig.editor().alternative();
            let key = |rig: &Rig| rig.project().freeze_key(track).unwrap();
            let state = rig.freeze_state(track);
            let what = random.below(10);
            steps.push(what);
            match what {
                0 | 1 if state != Frozen => {
                    freeze(&mut rig, track).unwrap();
                    files.insert(here, Some(key(&rig)));
                }
                2 if state != Live => {
                    unfreeze(&mut rig, track);
                    files.insert(here, None);
                }
                // It can also be the one from before.
                3 | 4 => tempo(&mut rig, 100. + 10. * random.below(3) as f64),
                5 if state != Frozen => {
                    play_notes(&mut rig, track, BAR * (1 + step), BAR);
                    files.insert(here, None);
                }
                6 if files.len() < 4 => {
                    let new = rig.new_alternative(&format!("Try {step}")).unwrap();
                    files.insert(new, files[&here]);
                }
                7 => rig.open(),
                _ => {
                    let place = random.below(files.len() as u64) as usize;
                    let to = *files.keys().nth(place).unwrap();
                    rig.open_alternative(to).unwrap();
                }
            }
            settle(&mut rig, track);
            let expected = match files[&rig.editor().alternative()] {
                None => Live,
                Some(file) if file == key(&rig) => Frozen,
                Some(_) => Changed,
            };
            let state = rig.freeze_state(track);
            assert_eq!(state, expected, "song {seed} after {steps:?}");
        }
    }
}
