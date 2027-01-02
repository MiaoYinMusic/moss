//! Templates, and projects that begin from one.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::project_folder::Scratch;
use super::*;
use crate::project_file::REFUSED;
use crate::{
    Automated, BuiltIn, ChangeKind, Choice, ClipTarget, EditError, Field, Fit, FolderError,
    InputChannels, NewMidiTake, NewPrint, NewTake, NewTakes, ProjectFolder, Snapshot, StackKind,
    UndoScope, Value, newest_format, offer_stack_regions,
};

const LABEL: &str = "New from Template";

/// Its settings, so that they have files.
fn put_files(folder: &Path, numbers: impl IntoIterator<Item = u8>) {
    fs::create_dir_all(folder).unwrap();
    for number in numbers {
        fs::write(folder.join(format!("{}.bin", hash(number))), [number]).unwrap();
    }
}

fn names(folder: &Path) -> BTreeSet<String> {
    let entries = fs::read_dir(folder).unwrap();
    entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

/// Everything that lies in a folder, one after the other.
fn bytes(folder: &Path) -> Vec<u8> {
    let mut all = Vec::new();
    for name in names(folder) {
        let path = folder.join(name);
        all.extend(match path.is_dir() {
            true => bytes(&path),
            false => fs::read(path).unwrap(),
        });
    }
    all
}

/// As a crash an hour ago has left it.
fn make_old(project: &Path) {
    let log = fs::File::options()
        .write(true)
        .open(project.join("changes.log"));
    let hour = std::time::Duration::from_secs(3600);
    let time = std::time::SystemTime::now() - hour;
    log.unwrap().set_modified(time).unwrap();
}

fn contains(bytes: &[u8], text: &str) -> bool {
    bytes
        .windows(text.len())
        .any(|part| part == text.as_bytes())
}

/// As the author of something, or as its owner.
fn is_in(person: PersonId, changes: &[Change]) -> bool {
    let text = format!("{changes:?}");
    let forms = [format!("{person:?}"), format!("Object({:?})", person.0)];
    forms.iter().any(|form| text.contains(form))
}

struct Rack {
    scratch: Scratch,
}

impl Rack {
    fn new(name: &str) -> Self {
        Self {
            scratch: Scratch::new(name),
        }
    }

    fn files(&self) -> PathBuf {
        self.scratch.0.join("files")
    }

    fn template(&self) -> PathBuf {
        self.scratch.0.join("Rock.moss")
    }

    fn save(&self, e: &Editor) {
        fs::create_dir_all(self.files()).unwrap();
        let snapshot = e.snapshot().unwrap();
        let files = self.files();
        snapshot
            .write(&self.template(), "Rock", "Save as Template", &files, true)
            .unwrap();
    }

    fn begin(&self, name: &str, who: usize) -> Editor {
        let editor = self.open_song(name, who);
        check(&editor);
        editor
    }

    fn open_song(&self, name: &str, who: usize) -> Editor {
        let path = self.scratch.0.join(format!("{name}.moss"));
        let snapshot = Snapshot::read(&self.template(), person(who).id).unwrap();
        let files = self.template().join("files");
        snapshot.write(&path, name, LABEL, &files, false).unwrap();
        let (editor, repaired) = Editor::open(&path, person(who)).unwrap();
        assert_eq!(repaired, None);
        editor
    }
}

/// Anna sings, Ben plays, and some of it did not stay.
fn duet() -> (Band, TrackId, TrackId) {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    anna.rename_project("Secret Working Title").unwrap();
    let voice = anna.audio_track();
    let passes = [0.0, 384_000.0].map(|frame| NewTake {
        start: 0,
        end: 4 * BAR,
        frame,
    });
    let new = NewTakes {
        file: hash(1),
        frames: 768_000,
        bpm: anna.project().bpm(),
        takes: passes.into(),
    };
    anna.record_takes(voice, &new, "Voice").unwrap();
    anna.add_recording(voice, two_bars(2), 8 * BAR, 0, "Whistling")
        .unwrap();
    band.sync_all();
    let ben = &mut band.editors[1];
    let keys = ben.synth_track("Organ");
    let organ = ben.project().slots(keys)[0].id;
    ben.set_first_state(organ, hash(3)).unwrap();
    ben.set_slot_state(organ, hash(4)).unwrap();
    let part = ben.chords(keys, 0, 2 * BAR);
    ben.render(part).unwrap();
    ben.add_marker(BAR, "Verse").unwrap();
    ben.add_points(Automated::Volume(keys), &[(0, -6.0), (BAR, 0.0)])
        .unwrap();
    let gone = ben.synth_track("Kazoo");
    ben.rename_track(gone, "Embarrassing Idea").unwrap();
    ben.chords(gone, 0, BAR);
    ben.delete_tracks(&[gone]).unwrap();
    band.sync_all();
    let anna = &mut band.editors[0];
    let clip = anna
        .project()
        .clips_on(voice)
        .max_by_key(|c| c.start)
        .unwrap()
        .id;
    anna.delete_clips(&[clip]).unwrap();
    let compressor = anna
        .add_slot(keys, plugin("Squash", false), None, None)
        .unwrap();
    anna.set_slot_state(compressor, hash(5)).unwrap();
    band.sync_all();
    (band, voice, keys)
}

#[test]
fn a_new_project_has_the_song_but_not_its_past() {
    let rack = Rack::new("template-song");
    put_files(&rack.files(), 1..=9);
    let (band, voice, keys) = duet();
    let anna = &band.editors[0];
    let render = anna.project().clips_on(keys).next().unwrap();
    let render = anna.project().version_for(render).unwrap().0.file;
    fs::write(rack.files().join(format!("{render}.caf")), "organ").unwrap();
    let before = anna.document().clone();
    rack.save(anna);
    assert_eq!(anna.document(), &before, "the song stays as it is");

    let e = rack.begin("Song", 2);
    let project = e.project();
    assert_eq!(project.name(), "Song");
    assert_eq!(project.tracks.len(), 2);
    assert_eq!(project.slots(keys).len(), 2);
    assert_eq!(project.slots(keys)[0].state, Some(hash(4)));
    assert_eq!(project.markers()[0].name, "Verse");
    assert_eq!(project.points(Automated::Volume(keys)).len(), 2);
    let folder = project.takes_of(project.clips_on(voice).next().unwrap());
    assert_eq!(folder.unwrap().takes.len(), 2);
    let part = project.clips_on(keys).next().unwrap();
    assert_eq!(project.version_for(part).unwrap(), {
        let project = anna.project();
        project
            .version_for(project.clips_on(keys).next().unwrap())
            .unwrap()
    });

    // Only the files that it needs.
    let needed: BTreeSet<_> = [1, 4, 5].map(|n| format!("{}.bin", hash(n))).into();
    let needed: BTreeSet<_> = needed
        .into_iter()
        .chain([format!("{render}.caf")])
        .collect();
    assert_eq!(names(&rack.template().join("files")), needed);
    assert_eq!(names(&e.folder().unwrap().files()), needed);

    // Nobody can undo it, and the history has nothing else.
    for scope in [UndoScope::Edits, UndoScope::Everything] {
        assert_eq!((e.undo_label(scope), e.redo_label(scope)), (None, None));
    }
    let history = e.history();
    let labels: Vec<_> = history.iter().map(|step| &*step.label).collect();
    assert_eq!(labels, [LABEL, "Introduce"]);
    assert!(
        history
            .iter()
            .all(|step| step.kind == ChangeKind::Automatic)
    );
    for folder in [rack.template(), rack.scratch.0.join("Song.moss")] {
        let bytes = bytes(&folder);
        for past in [
            "Secret Working Title",
            "Embarrassing Idea",
            "Whistling",
            "Kazoo",
            "Anna",
            "Ben",
        ] {
            assert!(!contains(&bytes, past), "{past} in {}", folder.display());
        }
        let contents = ProjectFolder::read(&folder).unwrap();
        let local = contents.local.unwrap();
        for who in [0, 1].map(|who| person(who).id) {
            assert!(!is_in(who, &contents.changes) && local.person != who);
            assert!(is_in(who, &band.server), "or this finds nobody");
        }
        assert!(contains(&bytes, "Verse"));
    }
    assert_eq!(names(&rack.scratch.0).len(), 3, "nothing else is left");
}

#[test]
fn everything_in_it_belongs_to_whoever_begins_it() {
    let rack = Rack::new("template-owner");
    let (band, voice, keys) = duet();
    rack.save(&band.editors[0]);
    let mut e = rack.begin("Song", 2);
    let me = e.me();
    assert_eq!(
        e.project().people().map(|it| it.id).collect::<Vec<_>>(),
        [me]
    );
    // Ben's organ is there for everybody, and what Anna had is Carla's.
    let owners: Vec<_> = e
        .project()
        .slots(keys)
        .iter()
        .map(|slot| slot.owner)
        .collect();
    assert_eq!(owners, [None, Some(me)]);
    let organ = e.project().slots(keys)[0].id;
    e.set_slot_state(organ, hash(8)).unwrap();
    let part = e.project().clips_on(keys).next().unwrap().source;
    e.add_notes(part, &[note(0, BEAT, 72)]).unwrap();
    let clip = e.project().clips_on(voice).next().unwrap();
    let takes = e.project().takes_of(clip).unwrap().takes.clone();
    assert!(
        takes
            .iter()
            .all(|take| take.author == me && e.take_locked_by(take).is_none())
    );
    e.delete_take(Choice::Take(takes[0].id)).unwrap();
    let marker = e.project().markers()[0].clone();
    assert_eq!(marker.author, me);
    // The recordings are as old as the project.
    let file = e.audio_files().remove(0);
    assert_eq!(file.author, me);
    assert!(file.made.unix_ms() > 1_000_000);
    check(&e);
}

#[test]
fn a_guest_who_records_does_not_become_the_player_of_what_was_there() {
    let rack = Rack::new("template-guest");
    let mut e = editor(0);
    let keys = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let clip = e.chords(keys, 0, BAR);
    rack.save(&e);
    let anna = rack.begin("Song", 0);
    let mut band = Band {
        server: anna.unsent().cloned().collect(),
        editors: vec![anna, editor(1)],
    };
    band.sync_all();
    let ben = &mut band.editors[1];
    let new = NewMidiTake {
        start: 0,
        end: BAR,
        notes: vec![note(0, BEAT, 72)],
        ..Default::default()
    };
    ben.record_midi_takes(keys, Some(clip), &[new], Some(0))
        .unwrap();
    band.sync_all();
    let anna = &mut band.editors[0];
    let clip = anna.project().clip(clip).unwrap();
    let takes = anna.project().takes_of(clip).unwrap().takes.clone();
    let players: Vec<_> = takes.iter().map(|take| take.author).collect();
    assert_eq!(players, [0, 1].map(|who| person(who).id));
    anna.delete_take(Choice::Take(takes[0].id)).unwrap();
}

#[test]
fn two_projects_from_one_template_have_only_their_beginning_in_common() {
    let rack = Rack::new("template-twice");
    let mut anna = editor(0);
    let track = anna.synth_track("Organ");
    let clip = anna.chords(track, 0, BAR);
    rack.save(&anna);
    let before = bytes(&rack.template());
    let mut projects = [rack.begin("One", 0), rack.begin("Two", 0)];
    let changes = projects.each_ref().map(|e| {
        let ids = e.unsent().map(|change| change.id);
        ids.collect::<BTreeSet<_>>()
    });
    assert!(changes[0].is_disjoint(&changes[1]));
    assert!(
        changes.iter().all(|ids| ids.len() == 2),
        "all of it is mine to send"
    );
    projects[0].delete_clips(&[clip]).unwrap();
    projects[0].rename_track(track, "Pipes").unwrap();
    assert!(projects[1].project().clip(clip).is_some());
    drop(projects);
    assert_eq!(bytes(&rack.template()), before);
}

#[test]
fn what_cannot_be_read_leaves_no_project_behind() {
    let rack = Rack::new("template-damage");
    let mut e = editor(0);
    e.synth_track("Organ");
    rack.save(&e);
    let read = || Snapshot::read(&rack.template(), person(1).id).map(drop);
    let log = rack.template().join("changes.log");
    let whole = fs::read(&log).unwrap();
    for length in [whole.len() - 1, 20, 0] {
        fs::write(&log, &whole[..length]).unwrap();
        let before = bytes(&rack.template());
        assert!(matches!(
            read(),
            Err(FolderError::Damaged(_) | FolderError::NotAProject(_))
        ));
        assert_eq!(bytes(&rack.template()), before, "it is not repaired");
    }
    fs::write(&log, &whole).unwrap();
    read().unwrap();
    // As a Moss that does not exist yet would write it.
    let mut change = e.unsent().next().unwrap().to_bytes();
    change[0] = crate::NEWEST_FORMAT + 1;
    let folder = ProjectFolder::create(&rack.scratch.0.join("New.moss"), person(0).id);
    folder.unwrap().append_raw(0, &change);
    let newer = Snapshot::read(&rack.scratch.0.join("New.moss"), person(1).id);
    assert!(matches!(newer, Err(FolderError::TooNew)));

    // The disk is full, or somebody has taken the files away.
    let snapshot = Snapshot::read(&rack.template(), person(1).id).unwrap();
    let nowhere = rack.scratch.0.join("nowhere");
    let song = rack.scratch.0.join("Song.moss");
    let error = snapshot.write(&song, "Song", LABEL, &nowhere, false);
    assert!(matches!(error, Err(FolderError::Io(path, _)) if path == song));
    assert_eq!(
        names(&rack.scratch.0),
        ["New.moss", "Rock.moss", "files"].map(String::from).into()
    );
}

#[test]
fn a_template_is_replaced_as_a_whole() {
    let rack = Rack::new("template-replace");
    let mut e = editor(0);
    let track = e.synth_track("Organ");
    rack.save(&e);
    // One crash has left something, and another Moss is just writing.
    let left = rack.scratch.0.join(".moss-unfinished-1");
    fs::create_dir(&left).unwrap();
    fs::write(left.join("changes.log"), "half").unwrap();
    make_old(&left);
    let busy = rack.scratch.0.join(".moss-unfinished-2");
    let writing = Editor::create(&busy, person(1)).unwrap();
    make_old(&busy);
    e.rename_track(track, "Pipes").unwrap();
    let files = rack.files();
    let again = e.snapshot().unwrap();
    let refused = again.write(&rack.template(), "Rock", "", &files, false);
    assert!(matches!(refused, Err(FolderError::AlreadyExists(_))));
    assert_eq!(
        rack.begin("Before", 0).project().track(track).unwrap().name,
        "Inst 1"
    );
    rack.save(&e);
    assert_eq!(
        rack.begin("After", 0).project().track(track).unwrap().name,
        "Pipes"
    );
    assert!(!left.exists() && busy.exists());
    drop(writing);

    // A window that shows it would go on writing into nothing.
    let (open, _) = Editor::open(&rack.template(), person(1)).unwrap();
    let again = e.snapshot().unwrap();
    let refused = again.write(&rack.template(), "Rock", "", &files, true);
    assert!(matches!(refused, Err(FolderError::InUse(_))));
    drop(open);
    rack.begin("Open", 0);
}

/// The old one goes away right after that, so a power cut must not take the new one.
#[test]
fn a_template_is_only_replaced_when_the_disk_has_the_new_one() {
    let rack = Rack::new("template-and-the-disk");
    put_files(&rack.files(), [2]);
    let mut e = editor(0);
    let voice = e.audio_track();
    e.add_recording(voice, two_bars(2), 0, 0, "Whistling")
        .unwrap();
    rack.save(&e);
    e.rename_track(voice, "Lead").unwrap();
    let before = bytes(&rack.template());
    let count = (1..).find(|nth| {
        REFUSED.set(Some(*nth));
        let snapshot = e.snapshot().unwrap();
        let written = snapshot.write(&rack.template(), "Rock", "", &rack.files(), true);
        if REFUSED.take().is_some() {
            written.unwrap();
            return true;
        }
        assert!(matches!(written, Err(FolderError::Io(..))), "{written:?}");
        assert!(bytes(&rack.template()) == before, "{nth}");
        assert_eq!(names(&rack.scratch.0).len(), 2, "{nth}");
        false
    });
    let after = Snapshot::read(&rack.template(), person(0).id).unwrap();
    assert_eq!(after.files().len(), 1);
    assert!(bytes(&rack.template()) != before);
    // The recording, the folder `files`, and what is asked for with each new project.
    let of_a_new_one = match () {
        () if cfg!(windows) => 1,
        () if cfg!(target_os = "macos") => 2,
        () => 3,
    };
    let folder = usize::from(cfg!(unix));
    assert_eq!(count, Some(1 + folder + of_a_new_one + 1));
}

/// Windows renames no folder with an open file.
#[cfg(unix)]
#[test]
fn a_lock_is_that_of_the_folder_which_has_the_name_now() {
    let rack = Rack::new("template-lock");
    rack.save(&editor(0));
    let (path, other) = (rack.template(), rack.scratch.0.join("Other.moss"));
    drop(Editor::create(&other, person(0)).unwrap());
    for _ in 0..3 {
        let old = ProjectFolder::keep_closed(&path).unwrap();
        let lock = std::thread::scope(|scope| {
            let waiting = scope.spawn(|| ProjectFolder::keep_closed(&path));
            std::thread::sleep(std::time::Duration::from_millis(20));
            crate::project_file::exchange(&other, &path).unwrap();
            drop(old);
            waiting.join().unwrap()
        });
        // On a slow day it has given up before.
        let Ok(_lock) = lock else { continue };
        let again = ProjectFolder::keep_closed(&path);
        assert!(matches!(again, Err(FolderError::InUse(_))));
    }
}

#[cfg(unix)]
#[test]
fn what_is_left_of_a_deleted_folder_can_be_found_again() {
    use std::os::unix::fs::PermissionsExt;
    let rack = Rack::new("template-half");
    let left = rack.scratch.0.join(".moss-unfinished-1");
    drop(Editor::create(&left, person(0)).unwrap());
    put_files(&left.join("files"), [1]);
    let allow = |mode| {
        let mode = fs::Permissions::from_mode(mode);
        fs::set_permissions(left.join("files"), mode).unwrap();
    };
    // Moss ends, or the disk refuses, before the recordings are gone.
    allow(0o500);
    ProjectFolder::remove(&left);
    if left.exists() {
        assert!(left.join("changes.log").exists());
        allow(0o700);
    }
    rack.save(&editor(0));
    assert!(!left.exists());
}

#[test]
fn what_comes_to_its_place_while_it_is_written_stays() {
    let rack = Rack::new("template-taken");
    let folder = &rack.scratch.0;
    put_files(&rack.files(), 0..=255);
    let mut e = editor(0);
    let track = e.audio_track();
    for file in 0..=255 {
        let start = Ticks::from(file) * BAR;
        e.add_recording(track, two_bars(file), start, 0, "")
            .unwrap();
    }
    for (name, replace) in [("One", false), ("Two", true)] {
        let path = folder.join(format!("{name}.moss"));
        let song = e.snapshot().unwrap();
        let (written, other) = std::thread::scope(|scope| {
            let written = scope.spawn(|| song.write(&path, name, "", &rack.files(), replace));
            let is_writing = || names(folder).iter().any(|it| it.starts_with(".moss-un"));
            while !is_writing() && !written.is_finished() {
                std::thread::yield_now();
            }
            // Another Moss makes a project there, and has it open.
            let other = Editor::create(&path, person(1));
            (written.join().unwrap(), other)
        });
        let Ok(mut other) = other else {
            // It came too late, on a slow day.
            written.unwrap();
            continue;
        };
        assert!(matches!(written, Err(FolderError::AlreadyExists(_))));
        other.audio_track();
        drop(other);
        let (other, repaired) = Editor::open(&path, person(1)).unwrap();
        assert_eq!((other.project().track_count(), repaired), (1, None));
    }
    let left = names(folder);
    assert!(left.iter().all(|it| !it.starts_with('.')), "{left:?}");
}

#[test]
fn many_are_written_at_the_same_time() {
    let rack = Rack::new("template-many");
    rack.save(&editor(0));
    let write = |name: &str| {
        let path = rack.scratch.0.join(name);
        let song = Snapshot::read(&rack.template(), person(1).id).unwrap();
        song.write(&path, "", "", &rack.files(), false)?;
        Snapshot::read(&path, person(1).id).map(drop)
    };
    std::thread::scope(|scope| {
        for thread in 0..4 {
            let write = &write;
            scope.spawn(move || {
                (0..60).for_each(|i| write(&format!("{thread} {i}.moss")).unwrap());
            });
        }
    });
    // Of the same name, there is only one.
    for i in 0..20 {
        let name = format!("Same {i}.moss");
        let results = std::thread::scope(|scope| {
            let both = [scope.spawn(|| write(&name)), scope.spawn(|| write(&name))];
            both.map(|it| it.join().unwrap().is_ok())
        });
        assert!(results[0] != results[1], "{results:?}");
    }
}

#[test]
fn a_large_song_goes_into_several_steps_of_which_one_is_shown() {
    let rack = Rack::new("template-large");
    let mut e = editor(0);
    let track = e.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let clip = e.add_midi_clip(track, 0, 4_000 * BAR, "Long").unwrap();
    let source = e.project().clip(clip).unwrap().source;
    for part in 0..5 {
        let notes = (0..12_000).map(|i| note((part * 12_000 + i) * 60, 50, 60));
        e.add_notes(source, &notes.collect::<Vec<_>>()).unwrap();
    }
    rack.save(&e);
    let again = rack.begin("Song", 1);
    assert_eq!(again.project().notes(source), e.project().notes(source));
    let sizes: Vec<_> = again
        .unsent()
        .map(|change| change.to_bytes().len())
        .collect();
    assert!(
        sizes.len() > 3 && sizes.iter().all(|size| *size < 3 << 20),
        "{sizes:?}"
    );
    let history = again.history();
    assert_eq!(history.iter().filter(|step| step.label == LABEL).count(), 1);
    assert_eq!(history.len(), 2);
    let mut again = again;
    again.delete_clips(&[clip]).unwrap();
    again.go_back_to(history[0].id).unwrap();
    assert_eq!(again.project().notes(source).len(), 60_000);
}

#[test]
fn a_template_takes_the_files_of_every_player() {
    offer_stack_regions();
    let rack = Rack::new("template-players");
    put_files(&rack.files(), 1..=4);
    let mut anna = editor(0);
    let players = ["Keys", "Pad", "Strings"].map(|name| anna.synth_track(name));
    let main = anna
        .create_track_stack(&players, StackKind::Summing, "Band")
        .unwrap();
    let region = anna.chords(main, 0, BAR);
    let source = anna.project().clip(region).unwrap().source;
    let render = |anna: &mut Editor, track, file| {
        let p = anna.project();
        let clip = p.played(region, track).unwrap();
        let version = NewVersion {
            is_cut: false,
            source,
            slots: p.first_segment(track).iter().map(|slot| slot.id).collect(),
            recipe: p.recipe_for(clip).unwrap(),
            file: hash(file),
            gain: 1.0,
            bpm: p.bpm(),
            beat_zero: 0,
            frames: 1_000,
            length: p.source(source).unwrap().end,
        };
        anna.publish_version(version).unwrap();
    };
    render(&mut anna, players[0], 1);
    anna.add_notes(source, &[note(0, BEAT, 48)]).unwrap();
    render(&mut anna, players[1], 2);
    render(&mut anna, players[2], 3);
    let old = anna.project().instrument(players[1]).unwrap().id;
    anna.replace_slot(old, plugin("Organ", true), None).unwrap();

    let sound = |p: &Project| {
        players.map(|track| {
            let clip = p.played(region, track).unwrap();
            let (version, fit) = p.version_for(clip).unwrap();
            (version.file, fit)
        })
    };
    let expected = [
        (hash(1), Fit::Outdated),
        (hash(2), Fit::Outdated),
        (hash(3), Fit::Exact),
    ];
    assert_eq!(sound(anna.project()), expected);
    let files = BTreeSet::from([1, 2, 3].map(hash));
    assert_eq!(anna.snapshot().unwrap().files(), &files);
    rack.save(&anna);
    let ben = rack.open_song("Song", 1);
    assert_eq!(sound(ben.project()), expected);
    assert!(ben.document().record(old.0).unwrap().is_deleted());
    assert_eq!(ben.project().removed.0.get(&old), Some(&players[1]));
    assert_eq!(*ben.project(), Project::of(ben.document()));
    let needed: BTreeSet<_> = [1, 2, 3].map(|n| format!("{}.bin", hash(n))).into();
    assert_eq!(names(&rack.template().join("files")), needed);
    assert_eq!(names(&ben.folder().unwrap().files()), needed);

    anna.move_tracks_to(&players, None, None).unwrap();
    assert!(anna.snapshot().unwrap().files().is_empty());
    rack.save(&anna);
    let silent = rack.open_song("Without players", 1);
    let p = silent.project();
    assert_eq!(p.clip(region).unwrap().track, main);
    assert_eq!(p.notes(source), anna.project().notes(source));
    assert_eq!(p.all_played().filter(|clip| clip.id == region).count(), 0);
}

#[test]
fn a_large_template_still_needs_the_newest_moss() {
    offer_stack_regions();
    let rack = Rack::new("template-large-stack");
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let keys = anna.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let region = anna.add_midi_clip(keys, 0, 4_000 * BAR, "Long").unwrap();
    let source = anna.project().clip(region).unwrap().source;
    for part in 0..3 {
        let notes = (0..12_000).map(|i| note((part * 12_000 + i) * 60, 50, 60));
        anna.add_notes(source, &notes.collect::<Vec<_>>()).unwrap();
    }
    band.sync_all();
    // Anna's region sorts before her notes and before every object Ben makes.
    let main = band.editors[1]
        .create_track_stack(&[keys], StackKind::Summing, "Band")
        .unwrap();
    band.sync_all();
    let anna = &mut band.editors[0];
    anna.move_clips(&[ClipTarget {
        clip: region,
        track: main,
        start: 0,
    }])
    .unwrap();
    rack.save(anna);

    let path = rack.template();
    let changes = ProjectFolder::read(&path).unwrap().changes;
    let placement = changes
        .iter()
        .position(|c| {
            c.writes.iter().any(|w| {
                w.object == region.0 && matches!(&w.value, Value::Placement(p) if p.track == main)
            })
        })
        .unwrap();
    let birth = changes
        .iter()
        .position(|c| {
            c.writes
                .iter()
                .any(|w| w.object == main.0 && w.field == Field::BIRTH)
        })
        .unwrap();
    assert!(placement < birth, "the bus must be in a later part");
    assert_eq!(changes[placement].to_bytes()[0], 5);
    let ben = rack.open_song("Song", 1);
    assert_eq!(ben.project().clip(region).unwrap().track, main);
    assert_eq!(ben.project().notes(source), anna.project().notes(source));

    std::thread::spawn(move || {
        // This reader has not been offered the new format.
        assert_eq!(newest_format(), 4);
        assert!(matches!(
            Snapshot::read(&path, person(1).id),
            Err(FolderError::TooNew)
        ));
    })
    .join()
    .unwrap();
}

#[test]
fn what_only_a_newer_moss_knows_is_never_left_out_in_silence() {
    let rack = Rack::new("template-newer");
    let mut e = editor(0);
    let track = e.audio_track();
    let slot = e
        .add_slot(
            track,
            Device::BuiltIn(BuiltIn {
                effect: 1,
                name: "EQ".into(),
            }),
            None,
            None,
        )
        .unwrap();
    // Such as a new kind of effect.
    let id = e.unsent().last().unwrap().id;
    let mut change = Change::new(
        crate::ChangeId {
            time: id.time + 1,
            session: 77,
        },
        crate::Author {
            person: person(1).id,
            agent: None,
        },
        ChangeKind::Plugin,
        "Add",
    );
    change.writes = vec![crate::change::Write {
        object: slot.into(),
        field: crate::Field::BIRTH,
        value: crate::Value::Raw([200, 1, 2].into()),
        origin: None,
    }];
    e.receive([(1, change)]).unwrap();
    assert!(matches!(e.snapshot(), Err(EditError::Impossible(why)) if why.contains("update Moss")));
    e.delete_tracks(&[track]).unwrap();
    rack.save(&e);
}

#[test]
fn the_window_and_the_inputs_come_with_it() {
    let rack = Rack::new("template-window");
    let mut e = Editor::create(&rack.scratch.project(), person(0)).unwrap();
    let (voice, gone) = (e.audio_track(), e.audio_track());
    let input = InputChannels {
        first: 2,
        stereo: true,
    };
    let folder = e.folder_mut().unwrap();
    folder
        .update_local(|local| {
            local.window = vec![1, 2];
            local.window_extra = vec![3];
            local.inputs = [voice, gone].map(|track| (track, input)).into();
            local.invite = Some("moss://secret".to_owned());
        })
        .unwrap();
    e.delete_tracks(&[gone]).unwrap();
    rack.save(&e);
    assert!(!contains(&bytes(&rack.template()), "secret"));
    let again = rack.begin("Again", 1);
    let local = again.folder().unwrap().local();
    assert_eq!(
        (&*local.window, &*local.window_extra),
        (&[1, 2][..], &[3][..])
    );
    assert_eq!(local.inputs, [(voice, input)].into());
    assert_eq!((local.invite.as_ref(), local.person), (None, person(1).id));
}

/// Ben lets the alias play the second take while Anna deletes that. It still plays there, but the
/// other region does not have it any more.
#[test]
fn a_region_keeps_its_takes_if_it_plays_one_that_is_deleted() {
    let mut band = Band::new(2);
    let anna = &mut band.editors[0];
    let keys = anna.add_track(TrackKind::Instrument, "Keys", None).unwrap();
    let takes = [60, 64].map(|key| NewMidiTake {
        end: BAR,
        notes: vec![note(0, BEAT, key)],
        ..Default::default()
    });
    let clip = anna.record_midi_takes(keys, None, &takes, Some(0)).unwrap();
    let target = ClipTarget {
        clip,
        track: keys,
        start: BAR,
    };
    let alias = anna.copy_clips(&[target], true).unwrap()[0];
    let takes_of = |e: &Editor, clip| {
        let clip = e.project().clip(clip).unwrap();
        e.project().takes_of(clip).cloned()
    };
    let second = takes_of(anna, clip).unwrap().takes[1].id;
    band.sync_all();
    band.editors[1]
        .choose_take(alias, Choice::Take(second))
        .unwrap();
    band.editors[0].delete_take(Choice::Take(second)).unwrap();
    band.sync_all();
    let e = &band.editors[0];
    let [before, after] = [clip, alias].map(|clip| takes_of(e, clip).unwrap().takes);
    assert_eq!((before.len(), after.len()), (1, 2));
    let rack = Rack::new("deleted-take");
    rack.save(e);
    let again = rack.begin("Song", 1);
    let names = |folder: Option<crate::TakeFolder>| {
        let takes = folder.into_iter().flat_map(|it| it.takes);
        takes.map(|take| take.name).collect::<Vec<_>>()
    };
    assert_eq!(names(takes_of(&again, clip)), ["Take 1"]);
    assert_eq!(names(takes_of(&again, alias)), ["Take 1", "Take 2"]);
}

/// The recipe of a print that hears a side chain names the newest file of that strip, also while an
/// older one is right again.
#[test]
fn a_steered_print_finds_its_recipe_in_the_new_project() {
    let mut e = editor(0);
    let synth = || Device::Instrument {
        number: 0,
        name: "Synth".into(),
    };
    let [(key, level, _), (pad, _, gate)] = [0, 0].map(|start| {
        let track = e.add_track(TrackKind::Instrument, "", None).unwrap();
        let synth = e.add_slot(track, synth(), None, None).unwrap();
        e.chords(track, start, BAR);
        let gate = e.add_slot(track, plugin("Gate", false), None, None);
        (track, Automated::Knob(synth, 2014), gate.unwrap())
    });
    e.set_side_chain(&[gate], Some(key)).unwrap();
    let mut print = |track, value: f64| {
        e.delete_automation(&[level]).unwrap();
        let points = [(0, 0.5), (BAR + BEAT / 40, 0.5), (BAR + BEAT / 20, value)];
        e.add_points(level, &points).unwrap();
        let jobs = e
            .project()
            .print_jobs(e.me(), |_| true, |_| true, |_, _| false);
        let job = jobs.into_iter().find(|job| job.passage.track == track);
        let job = job.unwrap();
        e.publish_print(&NewPrint {
            file: FileHash(job.recipe),
            job,
            gain: 1.0,
            bpm: e.project().bpm(),
            frames: 100_000,
        })
        .unwrap();
    };
    print(key, 0.2);
    print(key, 0.9);
    // The first one is right again.
    print(pad, 0.2);
    let rack = Rack::new("steered");
    rack.save(&e);
    let again = rack.begin("Song", 1);
    let p = again.project();
    let found = p.exact_print(&p.passages(pad)[0], &p.segments(pad)[0]);
    assert!(found.is_some());
}
