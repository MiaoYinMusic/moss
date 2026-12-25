//! How long edits take in a large project.
//!
//! `cargo run --release --offline -p moss-project-model --example speed`

use std::time::{Duration, Instant};

use moss_project_model::{
    Bpm, ClipId, ClipTarget, Clock, Device, Editor, FileHash, NewNote, NewRecording, NoteId,
    Person, PersonId, Plugin, Project, TICKS_PER_QUARTER, TICKS_PER_WHOLE, TrackId, TrackKind,
    UndoScope,
};

const CLIPS: i64 = 2_000;

fn main() {
    measure(50, true);
    measure(90, false);
    measure_audio_files();
}

fn measure_audio_files() {
    // Every eighth region, starting with the first, has notes. The other 500 have audio.
    let mut editor = moss_project_model::demo::editor(572, 1);
    let project = editor.project();
    let copies: Vec<_> = (1..)
        .flat_map(|pass| {
            project.clips().map(move |clip| ClipTarget {
                clip: clip.id,
                track: clip.track,
                start: clip.start + pass * project.end(),
            })
        })
        .take(5_000 - project.clips().len())
        .collect();
    editor.copy_clips(&copies, false).expect("room for copies");
    assert_eq!(editor.project().clips().len(), 5_000);
    let (files, time) = timed(|| editor.audio_files());
    assert_eq!(files.len(), 500);
    println!(
        "{:40} {time:>10.1?}",
        "list 500 audio files in 5,000 regions"
    );
}

fn measure(notes_per_clip: i64, with_edits: bool) {
    let person = Person {
        id: PersonId::from_raw(7),
        name: "Anna".into(),
        colour: None,
    };
    let path = std::env::temp_dir().join(format!("moss-speed-{}.moss", std::process::id()));
    let mut editor = Editor::create(&path, person.clone()).expect("a new folder");
    let (tracks, clips) = fill(&mut editor, notes_per_clip);
    println!(
        "\n{} tracks, {} clips, {} notes, {} values",
        editor.project().track_count(),
        editor.project().clips().len(),
        CLIPS / 2 * notes_per_clip,
        editor.document().len(),
    );
    if with_edits {
        measure_edits(&mut editor, &tracks, &clips);
    }

    drop(editor);
    let (editor, time) = timed(|| {
        Editor::open(&path, person.clone())
            .expect("it was just made")
            .0
    });
    println!("{:40} {time:>10.1?}", "open the folder");
    let (_, time) = timed(|| Project::of(editor.document()));
    println!("{:40} {time:>10.1?}", "compute the whole view");
    let (_, time) = timed(|| editor.audio_files());
    println!(
        "{:40} {time:>10.1?}",
        "list the audio files among the notes"
    );
    let changes: Vec<_> = (1..).zip(editor.unsent().cloned()).collect();
    let mut other = Editor::with_session(person, 5, Clock::system());
    let ((), time) = timed(|| other.receive(changes).expect("nothing to write"));
    println!("{:40} {time:>10.1?}", "get everything from the server");
    drop(editor);
    std::fs::remove_dir_all(path).expect("it was just made");
}

/// Half of the clips have notes, on eight tracks, the others are recordings.
fn fill(editor: &mut Editor, notes_per_clip: i64) -> (Vec<TrackId>, Vec<ClipId>) {
    let result = editor.group("Fill", |editor| {
        let mut tracks = Vec::new();
        for i in 0..16 {
            let kind = match i % 2 {
                0 => TrackKind::Instrument,
                _ => TrackKind::Audio,
            };
            let track = editor.add_track(kind, "", tracks.last().copied())?;
            if i % 2 == 0 {
                let device = Device::Plugin(Plugin {
                    format: moss_project_model::PluginFormat::Vst3,
                    id: String::new(),
                    class_id: [i; 16],
                    name: "Synth".into(),
                    vendor: "Vendor".into(),
                    version: "1".into(),
                    is_instrument: true,
                });
                editor.add_slot(track, device, None, None)?;
            }
            tracks.push(track);
        }
        Ok(tracks)
    });
    let tracks = result.expect("the edits are valid");
    let mut clips = Vec::new();
    for n in 0..CLIPS {
        let track = tracks[(n % 16) as usize];
        let start = n / 16 * 4 * TICKS_PER_WHOLE;
        let clip = if n % 2 == 0 {
            let clip = editor.add_midi_clip(track, start, 4 * TICKS_PER_WHOLE, "");
            let clip = clip.expect("the track has room");
            let source = editor.project().clip(clip).expect("it is new").source;
            let notes: Vec<_> = (0..notes_per_clip)
                .map(|i| NewNote {
                    hold: Default::default(),
                    start: i * TICKS_PER_QUARTER / 4,
                    length: TICKS_PER_QUARTER / 4,
                    key: 40 + (i % 40) as u8,
                    velocity: 100,
                })
                .collect();
            editor
                .add_notes(source, &notes)
                .expect("the notes are valid");
            clip
        } else {
            let recording = NewRecording {
                file: FileHash([n as u8; 32]),
                frames: 4 * 96_000,
                beat_zero: 0,
                bpm: None,
                follow_tempo: true,
            };
            let clip = editor.add_recording(track, recording, start, start, "");
            clip.expect("the track has room")
        };
        clips.push(clip);
    }
    (tracks, clips)
}

fn measure_edits(editor: &mut Editor, tracks: &[TrackId], clips: &[ClipId]) {
    let mut report = |name: &str, edit: &mut dyn FnMut(&mut Editor, usize)| {
        let mut times: Vec<_> = (0..200)
            .map(|round| timed(|| edit(editor, round)).1)
            .collect();
        times.sort_unstable();
        println!(
            "{name:40} {:>10.1?} median {:>10.1?} slowest",
            times[times.len() / 2],
            times[times.len() - 1],
        );
    };
    let first_notes = |editor: &Editor, clip: ClipId| {
        let source = editor.project().clip(clip).expect("not deleted").source;
        let notes = editor.project().notes(source);
        let notes: Vec<NoteId> = notes.iter().take(8).map(|note| note.id).collect();
        (source, notes)
    };
    report("move a region", &mut |editor, round| {
        let clip = editor.project().clip(clips[round]).expect("not deleted");
        let target = ClipTarget {
            clip: clip.id,
            track: clip.track,
            start: clip.start + TICKS_PER_QUARTER,
        };
        editor.move_clips(&[target]).expect("a valid place");
    });
    report("trim a region", &mut |editor, round| {
        let end = editor.project().clip(clips[round]).expect("there").end();
        let edge = (clips[round], end - TICKS_PER_QUARTER);
        editor.trim_right(&[edge]).expect("a valid place");
    });
    report("move 8 notes", &mut |editor, round| {
        let (source, notes) = first_notes(editor, clips[2 * round]);
        editor.move_notes(source, &notes, 1_000, 1).expect("valid");
    });
    report("undo it", &mut |editor, _| {
        editor.undo(UndoScope::Edits).expect("it was mine");
    });
    report("turn a fader", &mut |editor, round| {
        let volume = -(round as f64) / 10.0 - 0.05;
        editor.set_volume(tracks[0], volume).expect("valid");
    });
    report("split a region", &mut |editor, round| {
        let clip = clips[round];
        let at = editor.project().clip(clip).expect("there").start + TICKS_PER_WHOLE;
        editor.split_clips(&[clip], at).expect("within the region");
    });
    report("change the tempo", &mut |editor, round| {
        let bpm = Bpm::new(100.0 + round as f64).expect("valid");
        editor.set_bpm(bpm).expect("valid");
    });
    report("what a track plays", &mut |editor, round| {
        let track = tracks[round % tracks.len()];
        std::hint::black_box(editor.project().performance(track));
        std::hint::black_box(editor.project().audio_spans(track));
    });
    report("which regions to render", &mut |editor, _| {
        let project = editor.project();
        std::hint::black_box(project.render_jobs(editor.me(), |_| true, |_| true));
    });
    report("conflicts in the history", &mut |editor, _| {
        std::hint::black_box(editor.conflicts());
    });
    report("the history", &mut |editor, _| {
        std::hint::black_box(editor.history());
    });
}

fn timed<R>(work: impl FnOnce() -> R) -> (R, Duration) {
    let start = Instant::now();
    let result = work();
    (result, start.elapsed())
}
