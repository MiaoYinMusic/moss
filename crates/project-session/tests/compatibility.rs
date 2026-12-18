//! Made with the libraries at v0.2.1 (76820a5), using this crate's fake
//! organ and gain, a synthetic mono wave, and demo::editor(32, 11).
//! The guest's log ends with an offline edit. No invitation is stored.

mod support;

use std::fs;
use std::path::Path;
use std::rc::Rc;

use moss_media_files::{Sound, Store};
use moss_project_model::{ChangeKind, ControlKind, Fit, FlexMode, FlexPoint, UndoScope};
use moss_project_session::{BounceRange, Format, Profile, SAMPLE_RATE, Session, SlotStatus};
use support::Rig;

const FIXTURES: &str = "tests/fixtures/0.2.1";

fn open(log: &str) -> Rig {
    let src = Path::new(FIXTURES);
    let guest = log == "shared.log";
    let mut rig = Rig::without_project("upgrade");
    let profile = rig.folder().join("old");
    fs::create_dir(&profile).unwrap();
    let file = if guest { "guest.txt" } else { "profile.txt" };
    fs::copy(src.join(file), profile.join("profile.txt")).unwrap();
    let (profile, repaired) = Profile::open(&profile).unwrap();
    assert_eq!(repaired, None);
    rig.profile = Rc::new(profile);

    let folder = rig.song();
    fs::create_dir_all(folder.join("files")).unwrap();
    if !guest {
        fs::copy(src.join("local"), folder.join("local")).unwrap();
    }
    let files = fs::read_dir(src.join("files")).unwrap();
    let render = fs::read_dir(src.join("render")).unwrap();
    for entry in files.chain(render.filter(|_| guest)) {
        let file = entry.unwrap();
        fs::copy(file.path(), folder.join("files").join(file.file_name())).unwrap();
    }
    let bytes = fs::read(src.join(log)).unwrap();
    fs::write(folder.join("changes.log"), &bytes).unwrap();
    rig.open();
    assert_eq!(rig.editor().me(), rig.profile.me().id);
    assert_eq!(fs::read(folder.join("changes.log")).unwrap(), bytes);
    rig
}

/// Hash just the interleaved float samples. The guest used the 24-bit
/// instrument render, so compare each with its own bounce from 0.2.1.
fn check_bounce(rig: &mut Rig, expected: &str) {
    let path = rig.folder().join("mix.wav");
    let job = rig
        .bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    rig.until("the old song has bounced", |s| {
        s.bounce_jobs().next().is_none()
    });
    rig.take_finished_job(job).unwrap().unwrap();
    let sound = Sound::load(path, SAMPLE_RATE, |_| true).unwrap();
    assert_eq!(sound.samples.len(), 48_000);
    let bytes: Vec<_> = sound.samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    let store = Store::open(rig.folder().join("samples")).unwrap();
    assert_eq!(
        store.put_bytes(&bytes, "raw").unwrap().to_string(),
        expected
    );
}

#[test]
fn old_recording_notes_and_history() {
    let mut rig = open("changes.log");
    assert_eq!(rig.profile.me().name, "Nova");
    let project = rig.project();
    let tracks = project.tracks_in_order();
    let [keys, tap] = tracks[..] else {
        panic!("two tracks")
    };
    assert_eq!((keys.volume_db, keys.pan), (-4., 0.25));
    let source = project.clips_on(keys.id).next().unwrap().source;
    assert_eq!(project.notes(source).len(), 2);
    let events = project.controls(source);
    assert_eq!(events.len(), 4);
    assert_eq!(events[1].kind, ControlKind::PitchBend);
    assert_eq!(events[1].amount, -0.25);
    assert_eq!(events[2].kind, ControlKind::Pressure);
    let audio = project.clips_on(tap.id).next().unwrap();
    let id = audio.id;
    assert_eq!(audio.name, "Clap");
    assert_eq!(tap.flex, Some(FlexMode::Slicing));
    assert!(
        project
            .flex(audio.source)
            .points()
            .contains(&FlexPoint::new(1600, 1920))
    );
    let history = rig.history();
    assert_eq!(history.len(), 16);
    assert_eq!(history[9].kind, ChangeKind::Save);
    assert!(
        rig.editor()
            .unsent()
            .all(|change| change.to_bytes()[0] == 1)
    );
    let track = keys.id;
    rig.until("the old settings are loaded", |s| {
        let slots = s.project().slots(track);
        slots.len() == 2
            && slots
                .iter()
                .all(|slot| s.slot_state(slot.id).status == SlotStatus::Ready)
    });
    check_bounce(
        &mut rig,
        "fa601d7bffd1fdd8c2a11b9762515a14eb9e792a06b6e2fd39cdd26ffcfacce3",
    );

    assert_eq!(rig.undo(UndoScope::Edits).unwrap(), "Rename Region");
    assert_eq!(rig.project().clip(id).unwrap().name, "Pulse");
    rig.edit(|e| e.go_back_to(history[9].id)).unwrap();
    assert_eq!(rig.project().track_count(), 1);
    assert!(rig.project().clip(id).is_none());
    rig.open();
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(rig.project().clip(id).unwrap().name, "Pulse");
}

#[test]
fn old_guest_keeps_the_render_and_the_offline_edit() {
    let mut rig = open("shared.log");
    assert_eq!(rig.profile.me().name, "Lee");
    assert_eq!(rig.editor().seen(), 19);
    // The render is still there, but it is no longer an edit in the list.
    assert_eq!(rig.history().len(), 19);
    let pending: Vec<_> = rig.editor().unsent().map(|c| c.id).collect();
    assert_eq!(pending, [rig.history().last().unwrap().id]);
    let tracks = rig.project().tracks_in_order();
    assert_eq!(tracks.last().unwrap().name, "Waiting");
    let clip = rig.project().clips_on(tracks[0].id).next().unwrap();
    assert_eq!(rig.project().version_for(clip).unwrap().1, Fit::Exact);
    check_bounce(
        &mut rig,
        "4fc88d09fca8758bdbb3dd00b08e812276d9e4230f09a171d36c203835340540",
    );
    rig.open();
    assert_eq!(rig.editor().unsent().next().unwrap().id, pending[0]);
    rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(
        rig.project().tracks_in_order().last().unwrap().name,
        "Harmony"
    );
}

#[test]
fn old_demo_keeps_all_regions() {
    let rig = Rig::without_project("demo-upgrade");
    fs::create_dir(rig.song()).unwrap();
    fs::copy(
        Path::new(FIXTURES).join("demo.log"),
        rig.song().join("changes.log"),
    )
    .unwrap();
    let (session, repaired) = Session::open(&rig.song(), rig.setup()).unwrap();
    assert_eq!(repaired, None);
    assert_eq!(session.project().track_count(), 8);
    assert_eq!(session.project().clips().len(), 32);
}

/// 0.2.1 recorded three passes from synthetic OfflineInput as stacked clips.
/// Only the log and local identity are needed to pack and undo the recording.
#[test]
fn cycle_passes_can_be_packed_and_undone_as_one_recording() {
    let rig = Rig::without_project("cycle-upgrade");
    let src = Path::new(FIXTURES);
    let song = rig.song();
    fs::create_dir(&song).unwrap();
    fs::copy(src.join("cycle.log"), song.join("changes.log")).unwrap();
    fs::copy(src.join("cycle.local"), song.join("local")).unwrap();
    let (mut e, repaired) =
        moss_project_model::Editor::open(&song, rig.profile.me().clone()).unwrap();
    assert_eq!(repaired, None);
    let before = e.project().clone();
    let clips: Vec<_> = before.clips().map(|clip| clip.id).collect();
    assert_eq!(clips.len(), 3);
    assert_eq!(before.clips().filter(|clip| clip.muted).count(), 2);
    let packed = e.pack_takes(&clips).unwrap();
    let project = e.project();
    let folder = project.takes_of(project.clip(packed).unwrap()).unwrap();
    assert_eq!(folder.takes.len(), 3);
    assert_eq!(e.unsent().last().unwrap().to_bytes()[0], 2);
    e.undo(UndoScope::Edits).unwrap();
    // Deleted takes stay in history for redo. Check the actual regions and sound.
    assert!(e.project().clips().eq(before.clips()));
    let track = before.tracks_in_order()[0].id;
    assert_eq!(e.project().audio_spans(track), before.audio_spans(track));
    assert_eq!(e.undo(UndoScope::Edits).unwrap(), "Record");
    assert_eq!(e.project().clips().len(), 0);
}
