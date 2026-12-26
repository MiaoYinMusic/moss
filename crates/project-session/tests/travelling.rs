//! A song that began on a Mac, went on under Windows and came back.
//!
//! `fixtures/travelled` is that song. Its first changes, its sounds and the settings of its
//! instrument were written on a Mac, the changes after them on Windows, and then it was opened
//! on the Mac again. `outline.txt` is what the Mac saw then. So do not make these files again.

mod support;

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use moss_media_files::Store;
use moss_project_model::{Automated, Project, TICKS_PER_WHOLE as BAR};
use support::Rig;

/// All that is heard of a song, and nothing that depends on how Moss keeps it.
fn outline(project: &Project) -> String {
    let mut text = String::new();
    let t = &mut text;
    writeln!(t, "{:?} {:?}", project.name(), project.bpm()).unwrap();
    for marker in project.markers() {
        writeln!(t, "marker {} {:?}", marker.tick, marker.name).unwrap();
    }
    for span in project.chords() {
        writeln!(t, "chord {} {} {}", span.start, span.length, span.chord).unwrap();
    }
    for track in project.tracks_in_order() {
        let stack = track.stack.map(|id| &project.track(id).unwrap().name);
        let (kind, volume, pan) = (track.kind, track.volume_db, track.pan);
        writeln!(t, "{:?} {kind:?} {volume} {pan} {stack:?}", track.name).unwrap();
        for send in project.sends(track.id) {
            let to = &project.track(send.to).unwrap().name;
            writeln!(t, "  send {} to {to:?}", send.level_db).unwrap();
        }
        for (what, of) in [
            ("volume", Automated::Volume(track.id)),
            ("pan", Automated::Pan(track.id)),
        ] {
            for point in project.points(of).iter() {
                let (tick, value, bend) = (point.tick, point.value, point.bend.get());
                writeln!(t, "  {what} {tick} {value} {bend}").unwrap();
            }
        }
        for clip in project.clips_on(track.id) {
            let (start, length) = (clip.start, clip.length);
            writeln!(t, "  region {:?} {start} {length}", clip.name).unwrap();
            for note in project.notes(clip.source).iter() {
                let (start, length, key) = (note.start, note.length, note.key);
                writeln!(t, "    note {start} {length} {key} {}", note.velocity).unwrap();
            }
            for control in project.controls(clip.source).iter() {
                let (tick, kind, amount) = (control.tick, control.kind, control.amount);
                writeln!(t, "    control {tick} {kind:?} {amount}").unwrap();
            }
            let takes = project.takes_of(clip).map_or(&[][..], |f| &f.takes);
            for take in takes {
                let notes = project.notes(take.source).len();
                writeln!(t, "    take {:?} with {notes} notes", take.name).unwrap();
            }
            for part in project.sections(clip) {
                let take = takes.iter().position(|take| Some(take.id) == part.take);
                writeln!(t, "    plays {take:?} {} {}", part.start, part.end).unwrap();
            }
        }
    }
    text
}

#[test]
fn a_song_from_a_mac_goes_on_under_windows_and_comes_back() {
    let fixture = Path::new("tests/fixtures/travelled");
    let mut rig = Rig::without_project("Anna");
    let song = rig.song();
    copy(&fixture.join("song"), &song);
    // What the two systems put beside the files of a song.
    let media = fs::read_dir(song.join("files")).unwrap();
    let media: Vec<_> = media.map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(media.len(), 3);
    for name in &media {
        let shadow = format!("._{}", name.to_str().unwrap());
        fs::write(song.join("files").join(shadow), "Mac OS X").unwrap();
    }
    for name in [".DS_Store", "._changes.log", "desktop.ini", "Thumbs.db"] {
        fs::write(song.join(name), "no music").unwrap();
    }

    let log = fs::read(song.join("changes.log")).unwrap();
    rig.open();
    rig.tick();
    let expected = fs::read_to_string(fixture.join("outline.txt")).unwrap();
    assert_eq!(outline(rig.project()), expected);
    assert_eq!(fs::read(song.join("changes.log")).unwrap(), log);
    let store = Store::open(song.join("files")).unwrap();
    for name in &media {
        let (hash, _) = name.to_str().unwrap().split_once('.').unwrap();
        assert!(store.verify(&hash.parse().unwrap()).unwrap(), "{name:?}");
    }

    // It goes on here, and is the same song after that.
    rig.edit(|e| e.add_marker(3 * BAR, "Home")).unwrap();
    let project = rig.project().clone();
    rig.open();
    assert!(*rig.project() == project);
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), to).unwrap();
        }
    }
}
