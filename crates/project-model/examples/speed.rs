//! How long edits take in a large project.
//!
//! `cargo run --release --offline -p moss-project-model --example speed`
//!
//! With `closed` behind `--`, only how long it takes to settle closed alternatives.

use std::ops::Range;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use moss_project_model::{
    AllSongs, Bpm, Change, ChangeId, ClipId, ClipTarget, Clock, Device, Editor, FileHash, NewNote,
    NewRecording, NoteId, Person, PersonId, Plugin, Project, TICKS_PER_QUARTER, TICKS_PER_WHOLE,
    TrackId, TrackKind, UndoScope,
};

const CLIPS: i64 = 2_000;

fn main() {
    let closed = || [1, 10].into_iter().for_each(measure_closed);
    if std::env::args().nth(1).as_deref() == Some("closed") {
        return closed();
    }
    measure(50, true);
    measure(90, false);
    measure_audio_files();
    measure_long_log(0);
    measure_long_log(10);
    measure_received();
    closed();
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

/// The same number of changes, but somebody else has made all of them. While two people work,
/// they come one by one, and in a song that is new here, the server sends 64 at once.
fn measure_received() {
    const CHANGES: usize = 100_000;
    let [anna, ben] = [(7, "Anna"), (8, "Ben")].map(|(id, name)| Person {
        id: PersonId::from_raw(id),
        name: name.into(),
        colour: None,
    });
    let mut maker = Editor::in_memory(ben);
    let (tracks, _) = fill(&mut maker, 10);
    for i in maker.history_len()..CHANGES {
        let volume = (i % 5_000 + 1) as f64 / -100.0;
        let done = maker.set_volume(tracks[i % tracks.len()], volume);
        done.expect("a valid edit");
    }
    let changes = maker.take_outgoing();
    for at_once in [1, 64] {
        let count = changes.len();
        println!("\n{count} changes of somebody else, {at_once} at once");
        measure_arrival(&anna, &changes, at_once);
    }
}

fn measure_arrival(anna: &Person, changes: &[Change], at_once: usize) {
    let path = std::env::temp_dir().join(format!("moss-received-{}.moss", std::process::id()));
    let mut editor = Editor::create(&path, anna.clone()).expect("a new folder");
    let (done, time) = timed(|| {
        let mut changes = (1..).zip(changes.iter().cloned()).peekable();
        while changes.peek().is_some() {
            editor.receive(changes.by_ref().take(at_once))?;
        }
        editor.settle_crossings()
    });
    done.expect("the disk has room");
    println!("{:40} {time:>10.1?}", "receive all");
    drop(editor);
    let length = std::fs::metadata(path.join("changes.log")).expect("it is there");
    println!("{:40} {:>10}", "bytes of the log", length.len());
    let open = || Editor::open(&path, anna.clone()).expect("it was just made");
    let mut times: Vec<_> = (0..15).map(|_| timed(open).1).collect();
    times.sort_unstable();
    println!("{:40} {:>10.1?} median", "open the folder", times[7]);
    std::fs::remove_dir_all(path).expect("it was just made");
}

/// A shared song with 100 000 changes, half of them in Main and the others spread over so many
/// alternatives.
fn measure_long_log(alternatives: usize) {
    const CHANGES: usize = 100_000;
    let person = Person {
        id: PersonId::from_raw(7),
        name: "Anna".into(),
        colour: None,
    };
    let path = std::env::temp_dir().join(format!("moss-speed-{}.moss", std::process::id()));
    let mut editor = Editor::create(&path, person.clone()).expect("a new folder");
    let (tracks, clips) = fill(&mut editor, 10);
    // Each of them changes something, or it would not be stored.
    let edit = |editor: &mut Editor, numbers: Range<usize>| {
        for i in numbers {
            let clip = clips[i % clips.len()];
            let done = match i % 4 {
                0 => editor.rename_clips(&[clip], &format!("Take {i}")),
                1 => editor.set_volume(tracks[i % tracks.len()], (i % 5_000 + 1) as f64 / -100.0),
                2 => {
                    let clip = editor.project().clip(clip).expect("not deleted");
                    let target = ClipTarget {
                        clip: clip.id,
                        track: clip.track,
                        start: clip.start + TICKS_PER_QUARTER,
                    };
                    editor.move_clips(&[target])
                }
                _ => editor.set_clip_fades(&[clip], i as f64 / 1_000.0, 0.0),
            };
            done.expect("a valid edit");
        }
    };
    let there = editor.history_len();
    let in_main = if alternatives == 0 {
        CHANGES
    } else {
        CHANGES / 2
    };
    edit(&mut editor, there..in_main);
    for i in 0..alternatives {
        editor
            .open_alternative(ChangeId::MAIN)
            .expect("it is there");
        let name = format!("Version {i}");
        editor.new_alternative(&name).expect("the disk has room");
        let count = CHANGES / 2 / alternatives;
        edit(&mut editor, in_main + i * count..in_main + (i + 1) * count);
    }
    let ids: Vec<_> = editor.unsent().map(|change| change.id).collect();
    for (id, number) in ids.iter().zip(1..) {
        editor.acknowledged(*id, number).expect("the disk has room");
    }
    println!("\n{} changes, {alternatives} alternatives", ids.len());
    drop(editor);

    let open = || Editor::open(&path, person.clone()).expect("it was just made");
    let mut times: Vec<_> = (0..15).map(|_| timed(open).1).collect();
    times.sort_unstable();
    println!("{:40} {:>10.1?} median", "open the folder", times[7]);
    let mut editor = open().0;
    let ids: Vec<_> = editor.alternatives().iter().map(|it| it.id).collect();
    if alternatives > 0 {
        let mut switch = |name, ids: &[ChangeId]| {
            let open = |id: &ChangeId| {
                let (done, time) = timed(|| editor.open_alternative(*id));
                done.expect("it is there");
                time
            };
            let mut times: Vec<_> = ids.iter().map(open).collect();
            times.sort_unstable();
            println!("{name:40} {:>10.1?} median", times[times.len() / 2]);
        };
        switch("open another alternative", &ids[1..]);
        switch("open Main", &ids[..1]);
        let look_at = |id: &ChangeId| {
            let there = editor.read_alternative(*id).expect("it is there");
            (editor.last_change(*id), there)
        };
        let (_, time) = timed(|| ids.iter().map(look_at).count());
        println!("{:40} {time:>10.1?}", "read all, one after the other");
        let (_, time) = timed(|| {
            let all = AllSongs::read(&path).expect("it is there");
            all.last_changes()
                .filter_map(|(id, _)| all.song(id))
                .count()
        });
        println!("{:40} {time:>10.1?}", "look at all, reading the log once");
        let (_, time) = timed(|| editor.last_changes());
        println!("{:40} {time:>10.1?}", "when each was changed last");
        let file = NewRecording {
            file: FileHash(std::array::from_fn(|i| i as u8)),
            frames: 48_000,
            beat_zero: 0,
            bpm: None,
            follow_tempo: false,
        };
        let track = editor
            .add_track(TrackKind::Audio, "Voice", None)
            .expect("a valid edit");
        let clip = editor
            .add_recording(track, file, 0, 0, "Take")
            .expect("a valid edit");
        editor.delete_clips(&[clip]).expect("it is there");
        for name in ["look for a file in all others", "and again"] {
            let (files, time) = timed(|| editor.audio_files());
            assert!(files.iter().any(|row| row.uses() == 0));
            println!("{name:40} {time:>10.1?}");
        }
        let (done, time) = timed(|| editor.new_alternative("Another"));
        done.expect("the disk has room");
        println!("{:40} {time:>10.1?}", "begin an alternative");
        let last = editor.unsent().last().expect("it was just made");
        println!(
            "{:40} {:>10}",
            "bytes of its beginning",
            last.to_bytes().len()
        );
    }
    let (_, time) = timed(|| editor.unsent().count());
    println!("{:40} {time:>10.1?}", "look for what is not sent");
    drop(editor);
    std::fs::remove_dir_all(path).expect("it was just made");
}

/// Two people have made 100 000 changes, half of them in Main and the others spread over so many
/// alternatives. In each of these, two of their edits have crossed at the end, and nobody has
/// looked at that. One of them has Main open and settles all others.
fn measure_closed(alternatives: usize) {
    const CHANGES: usize = 100_000;
    /// So many from each before they meet.
    const AT_ONCE: usize = 50;
    let people = [(7, "Anna"), (8, "Ben")].map(|(id, name)| Person {
        id: PersonId::from_raw(id),
        name: name.into(),
        colour: None,
    });
    let place = |person: &Person| {
        let name = format!("moss-closed-{}-{}.moss", std::process::id(), person.name);
        std::env::temp_dir().join(name)
    };
    let paths: [PathBuf; 2] = [place(&people[0]), place(&people[1])];
    let create = |i: usize| Editor::create(&paths[i], people[i].clone()).expect("a new folder");
    let mut both = [create(0), create(1)];
    let (tracks, clips) = fill(&mut both[0], 10);
    let mut server: Vec<Change> = Vec::new();
    let meet = |both: &mut [Editor; 2], server: &mut Vec<Change>| {
        for i in [0, 1, 0] {
            server.extend(both[i].take_outgoing());
            let seen = both[i].seen();
            let missed = (1..).zip(server.iter().cloned()).skip(seen as usize);
            both[i].receive(missed).expect("the disk has room");
        }
    };
    let settle = |editor: &mut Editor| {
        let mut told = editor.settle_crossings().expect("the disk has room").len();
        while !editor.is_settled() {
            told += editor.settle_crossings().expect("the disk has room").len();
        }
        told
    };
    // Nobody edits the regions of the last two tracks, so that they can be joined in the end.
    let edited: Vec<_> = (0..clips.len()).filter(|i| i % 16 < 14).collect();
    let work = |both: &mut [Editor; 2], server: &mut Vec<Change>, until: usize| {
        meet(both, server);
        while server.len() < until {
            for (who, editor) in both.iter_mut().enumerate() {
                for i in (server.len()..).take(AT_ONCE) {
                    let clip = clips[edited[(i + who * 900) % edited.len()]];
                    let volume = (i % 5_000 + 1) as f64 / -100.0;
                    let done = match i % 4 {
                        0 => editor.rename_clips(&[clip], &format!("Take {i} {who}")),
                        1 => editor.set_volume(tracks[i % tracks.len()], volume),
                        2 => {
                            let clip = editor.project().clip(clip).expect("not deleted");
                            let target = ClipTarget {
                                clip: clip.id,
                                track: clip.track,
                                start: clip.start + TICKS_PER_QUARTER,
                            };
                            editor.move_clips(&[target])
                        }
                        _ => editor.set_clip_fades(&[clip], i as f64 / 1_000.0, 0.0),
                    };
                    done.expect("a valid edit");
                }
            }
            meet(both, server);
            both.iter_mut().for_each(|editor| _ = settle(editor));
        }
    };
    work(&mut both, &mut server, CHANGES / 2);
    let mut ids = Vec::new();
    for i in 0..alternatives {
        let name = format!("Version {i}");
        let id = both[0].new_alternative(&name).expect("the disk has room");
        ids.push(id);
        meet(&mut both, &mut server);
        both[1].open_alternative(id).expect("it is there");
        let until = CHANGES / 2 + (i + 1) * CHANGES / 2 / alternatives;
        work(&mut both, &mut server, until);
        for (who, editor) in both.iter_mut().enumerate() {
            let place = |bar: usize| clips[(3 * i + who + bar) * 16 + 14];
            let joined = editor.join_clips(&[place(0), place(1)]);
            joined.expect("they are beside each other");
            editor
                .open_alternative(ChangeId::MAIN)
                .expect("it is there");
        }
        meet(&mut both, &mut server);
        both.iter_mut().for_each(|editor| _ = settle(editor));
    }
    println!(
        "\n{} changes of two people, {alternatives} alternatives to settle",
        server.len()
    );
    let ben = &mut both[1];
    for name in ["where edits have crossed", "with nothing to do"] {
        println!("{name}");
        let mut times = [const { Vec::new() }; 3];
        let mut told = 0;
        let mut visit = |id: ChangeId| {
            let (there, time) = timed(|| ben.read_alternative(id).expect("it is there"));
            times[0].push(time);
            let (done, time) = timed(|| ben.go_to(there));
            done.expect("the disk has room");
            times[1].push(time);
            let (count, time) = timed(|| settle(ben));
            times[2].push(time);
            told += count;
        };
        ids.iter().for_each(|id| visit(*id));
        visit(ChangeId::MAIN);
        for (name, times) in ["read it", "go there", "settle it"].iter().zip(&mut times) {
            let back = times.pop().expect("Main was the last");
            let sum: Duration = times.iter().sum();
            times.sort_unstable();
            let [median, longest] = [times[times.len() / 2], times[times.len() - 1]];
            println!(
                "{name:20} {median:>10.1?} median {longest:>10.1?} longest {sum:>10.1?} all \
                 {back:>10.1?} back in Main"
            );
        }
        println!("{:20} {told:>10}", "told");
    }
    drop(both);
    for path in paths {
        std::fs::remove_dir_all(path).expect("it was just made");
    }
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
