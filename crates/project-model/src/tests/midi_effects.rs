//! MIDI effects in a song: what an older version has saved, and what the rack changes.

use std::fmt::Write;
use std::path::Path;

use super::project_folder::Scratch;
use super::*;
use crate::PlayNote;

/// 0.2.13 has saved the song in `fixtures/0.2.13` and has written down the notes that it plays
/// itself, so do not make these files again.
const HEARD: &str = include_str!("fixtures/0.2.13/midi-effects.txt");

fn song_of_0_2_13(scratch: &Scratch) -> Editor {
    std::fs::create_dir(scratch.project()).unwrap();
    let old = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tests/fixtures/0.2.13");
    let old = Path::new(old).join("midi-effects.log");
    std::fs::copy(old, scratch.project().join("changes.log")).unwrap();
    let (e, repaired) = Editor::open(&scratch.project(), person(0)).unwrap();
    assert_eq!(repaired, None);
    check(&e);
    e
}

/// As in the file: a line for each note with its start, end, key and velocity.
fn written(notes: &[PlayNote]) -> String {
    let mut text = String::new();
    for n in notes {
        writeln!(text, "{} {} {} {}", n.start, n.end, n.key, n.velocity).unwrap();
    }
    text
}

/// The notes of each track in such a file, by the name of the track.
fn tracks(text: &'static str) -> impl Iterator<Item = (&'static str, &'static str)> {
    let tracks = text.split('[').skip(1);
    tracks.map(|track| track.split_once("]\n").unwrap())
}

#[test]
fn a_song_of_0_2_13_plays_the_same_notes() {
    let scratch = Scratch::new("midi-effects-0.2.13");
    let e = song_of_0_2_13(&scratch);
    let mut count = 0;
    for (name, old) in tracks(HEARD) {
        let mut all = e.project().tracks_in_order().into_iter();
        let track = all.find(|t| t.name == name).unwrap().id;
        let now = written(&e.project().performance(track).notes);
        assert_eq!(now, old, "{name}");
        count += 1;
    }
    assert_eq!(count, 27);
}
