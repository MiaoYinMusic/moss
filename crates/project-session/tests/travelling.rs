//! A song that began on a Mac, went on under Windows and came back.
//!
//! `fixtures/travelled` is that song. Its first changes, its sounds and the settings of its
//! instrument were written on a Mac, the changes after them on Windows, and then it was opened
//! on the Mac again. `outline.txt` is what the Mac saw then.

mod support;

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use moss_media_files::{Store, write_wav};
use moss_project_model::{
    Automated, Bend, Choice, Chord, ControlKind, EditError, Editor, FileHash, NewControl,
    NewMidiTake, NewNote, NewTake, NewTakes, Point, Project, StackKind, Stroke,
    TICKS_PER_WHOLE as BAR, TrackKind, UndoScope,
};
use moss_project_session::{Format, SAMPLE_RATE};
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

// ---- the trip ------------------------------------------------------------------

fn note(start: i64, key: u8) -> NewNote {
    NewNote {
        start,
        length: BAR / 8,
        key,
        velocity: 90,
        hold: Default::default(),
    }
}

fn bend(e: &mut Editor, of: Automated, index: usize, bend: f64) -> Result<(), EditError> {
    let bend = Bend::new(bend).unwrap();
    let point = Point {
        bend,
        ..e.project().points(of)[index]
    };
    e.change_points(of, &[point], "Bend Automation")
}

/// A sound of a tenth of a second.
fn sound(rig: &Rig, hz: f64) -> FileHash {
    let samples = (0..4_800).flat_map(|i| {
        let phase = std::f64::consts::TAU * hz * f64::from(i) / SAMPLE_RATE;
        [(0.25 * phase.sin()) as f32; 2]
    });
    let path = rig.folder().join("sound.wav");
    write_wav(
        &path,
        &samples.collect::<Vec<_>>(),
        SAMPLE_RATE,
        2,
        Format::Pcm24,
    )
    .unwrap();
    let store = Store::open(rig.song().join("files")).unwrap();
    FileHash(store.put_file(path).unwrap().0)
}

/// On the Mac.
fn begin(rig: &mut Rig) -> Result<(), EditError> {
    let (keys, slot) = rig.add_instrument("Keys: \u{201c}Für Élise\u{201d}?");
    rig.until("the settings of the instrument are kept", |s| {
        s.project().slot(slot).unwrap().state.is_some()
    });
    let files = [440.0, 313.0].map(|hz| sound(rig, hz));
    rig.edit(|e| {
        let pass = |key| NewMidiTake {
            end: 2 * BAR,
            notes: vec![note(0, key), note(BAR, key + 7)],
            controls: vec![NewControl {
                tick: BAR / 2,
                kind: ControlKind::PitchBend,
                amount: -0.3,
                hold: Default::default(),
                bend: Bend::default(),
            }],
            ..Default::default()
        };
        e.record_midi_takes(keys, None, &[pass(60), pass(64)], Some(1))?;
        let riff = e.add_midi_clip(keys, 4 * BAR, 2 * BAR, "Riff")?;
        let source = e.project().clip(riff).unwrap().source;
        e.add_notes(source, &[note(0, 48), note(BAR, 50)])?;
        let voice = e.add_track(TrackKind::Audio, "声", None)?;
        for file in files {
            let recording = NewTakes {
                file,
                frames: 4_800,
                bpm: e.project().bpm(),
                takes: vec![NewTake {
                    start: 0,
                    end: BAR / 32,
                    frame: 0.0,
                }],
            };
            e.record_takes(voice, &recording, "Voice")?;
        }
        let fader = Automated::Volume(voice);
        e.add_points(fader, &[(0, -60.0), (BAR, 0.1), (3 * BAR, -7.3)])?;
        bend(e, fader, 0, 0.5)?;
        bend(e, fader, 1, -0.7)?;
        let pan = Automated::Pan(voice);
        e.add_points(pan, &[(0, -1.0), (BAR / 3, 0.3)])?;
        let band = e.create_track_stack(&[keys, voice], StackKind::Summing, "Band")?;
        e.set_volume(band, -3.3)?;
        let drums = e.add_track(TrackKind::Audio, "Drums", None)?;
        e.create_track_stack(&[drums], StackKind::Folder, "Rhythm")?;
        e.add_send_to_new_bus(voice, "Room")?;
        e.add_marker(2 * BAR, "Chorus")?;
        e.add_chord(0, Some(BAR), Chord::parse("F#m7").unwrap())?;
        Ok(())
    })
}

/// On Windows, by another person.
fn go_on(rig: &mut Rig) -> Result<(), EditError> {
    rig.edit(|e| {
        let track = |e: &Editor, name: &str| {
            let tracks = e.project().tracks_in_order();
            tracks.iter().find(|t| t.name == name).unwrap().id
        };
        let voice = track(e, "声");
        let folder = e.project().clips_on(voice).next().unwrap().clone();
        let takes = &e.project().takes_of(&folder).unwrap().takes;
        let (first, second) = (takes[0].id, takes[1].id);
        e.choose_take(folder.id, Choice::Take(first))?;
        e.comp(
            folder.id,
            &[Stroke {
                start: 0,
                end: BAR / 64,
                take: Some(second),
            }],
        )?;
        bend(e, Automated::Volume(voice), 1, 0.9)?;
        e.add_points(Automated::Volume(voice), &[(4 * BAR, 0.1 + 0.2)])?;
        let bass = e.add_track(TrackKind::Instrument, "Bass", None)?;
        let line = e.add_midi_clip(bass, BAR, BAR, "Line")?;
        let source = e.project().clip(line).unwrap().source;
        e.add_notes(source, &[note(0, 36), note(BAR / 3, 38)])?;
        let rhythm = track(e, "Rhythm");
        e.convert_folder_stack(rhythm)?;
        e.create_track_stack(&[bass], StackKind::Folder, "Low")?;
        e.add_marker(3 * BAR, "Gone")?;
        e.undo(UndoScope::Edits)?;
        Ok(())
    })
}

/// `MOSS_TRAVEL=begin|continue|back MOSS_TRAVEL_FOLDER=…`: the three stations.
#[test]
#[ignore = "makes the fixture"]
fn travel() {
    let station = std::env::var("MOSS_TRAVEL").unwrap();
    let folder = std::env::var("MOSS_TRAVEL_FOLDER").unwrap();
    let folder = Path::new(&folder);
    let kept = folder.join("song");
    let value = |rig: &Rig| format!("{:#?}", rig.project());
    let expected = |name: &str| fs::read_to_string(folder.join(name)).unwrap();
    let mut rig;
    match station.as_str() {
        "begin" => {
            rig = Rig::new("Anna");
            begin(&mut rig).unwrap();
            rig.open();
            fs::write(folder.join("mac.txt"), value(&rig)).unwrap();
        }
        "continue" => {
            rig = Rig::without_project("Ben");
            copy(&kept, &rig.song());
            rig.open();
            assert!(value(&rig) == expected("mac.txt"), "another song");
            go_on(&mut rig).unwrap();
            rig.tick();
            rig.open();
            fs::write(folder.join("windows.txt"), value(&rig)).unwrap();
        }
        _ => {
            rig = Rig::without_project("Anna");
            copy(&kept, &rig.song());
            rig.open();
            assert!(value(&rig) == expected("windows.txt"), "another song");
            fs::write(folder.join("outline.txt"), outline(rig.project())).unwrap();
        }
    }
    println!("{}\n{:?}", outline(rig.project()), rig.notices());
    rig.close();
    let _ = fs::remove_dir_all(&kept);
    copy(&rig.song(), &kept);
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
