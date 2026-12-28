//! Kill a real process after a known milestone, then reopen the same profile and song.
//! The parent owns all temporary files. Nothing in the child needs to run on exit.

#[path = "../../test-support/links.rs"]
mod links;
mod support;

use moss_media_files::{Hash, Store, read_chunks, write_wav};
use moss_project_model::{
    Automated, ChangeId, Editor, FileHash, NewNote, NewRecording, Project,
    TICKS_PER_QUARTER as BEAT, TrackKind,
};
use moss_project_session::{
    AutomationMode, BounceRange, FileState, Format, Instrument, Keyboards, LiveEvent, Output,
    Preferences, Profile, SAMPLE_RATE, Session, Setup, SlotStatus,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};
use support::{FakePlugins, Rig, TICK, TempFolder, instrument};

const LIMIT: Duration = Duration::from_secs(60);

fn setup(dir: &Path) -> Setup {
    let (profile, repaired) = Profile::open(&dir.join("profile")).unwrap();
    assert_eq!(repaired, None);
    Setup {
        profile: Rc::new(profile),
        plugins: Rc::new(FakePlugins::default()),
        keyboards: Rc::new(Keyboards::none()),
        preferences: Preferences {
            count_in_bars: 0,
            ..Default::default()
        },
        output: Output::Offline,
        only_main: false,
    }
}

fn open(dir: &Path) -> Session {
    let (session, _) = Session::open(&dir.join("Song.moss"), setup(dir)).unwrap();
    assert!(
        session
            .project()
            .tracks_in_order()
            .iter()
            .any(|t| t.name == "Voice")
    );
    session
}

fn until(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < LIMIT, "timed out");
        thread::sleep(Duration::from_millis(1));
    }
}

fn crash(dir: &Path, during: &str, host: Option<&mut Rig>) -> Session {
    kill(dir, during, host, Duration::ZERO);
    open(dir)
}

/// Kills the child as soon as it is ready, and then as much later.
fn kill(dir: &Path, during: &str, mut host: Option<&mut Rig>, later: Duration) {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "session_child", "--ignored", "--nocapture"])
        .env("MOSS_CRASH_TEST", during)
        // Not as its working directory, whose name has at most 258 characters on Windows.
        .env("MOSS_CRASH_FOLDER", dir);
    if let Some(h) = host.as_ref() {
        let invite = h.sharing().invite.as_ref().unwrap();
        assert!(invite.starts_with("moss://127.0.0.1:"));
        command.env("MOSS_CRASH_INVITE", invite);
    }
    let mut child = command.spawn().unwrap();
    let start = Instant::now();
    while !dir.join("ready").exists() && start.elapsed() < LIMIT {
        if let Some(h) = host.as_mut() {
            h.tick();
        }
        assert_eq!(
            child.try_wait().unwrap(),
            None,
            "child stopped during {during}"
        );
        thread::sleep(Duration::from_millis(1));
    }
    thread::sleep(later);
    // Child::kill sends SIGKILL to this child alone, or on Windows ends it with 1.
    child.kill().unwrap();
    let status = child.wait().unwrap();
    #[cfg(unix)]
    assert_eq!(
        std::os::unix::process::ExitStatusExt::signal(&status),
        Some(9)
    );
    #[cfg(windows)]
    assert_eq!(status.code(), Some(1));
    assert!(dir.join("ready").is_file(), "timed out during {during}");
}

#[test]
#[ignore = "helper process for the crash tests"]
fn session_child() {
    let Ok(during) = std::env::var("MOSS_CRASH_TEST") else {
        return;
    };
    let dir = &PathBuf::from(std::env::var_os("MOSS_CRASH_FOLDER").unwrap());
    let setup = setup(dir);
    if during == "switch" {
        return go_there_and_back(dir, setup);
    }
    let path = &dir.join("Song.moss");
    if during == "download" {
        let invite = std::env::var("MOSS_CRASH_INVITE").unwrap();
        let mut s = Session::join(&invite, path, setup).unwrap();
        until(|| {
            s.tick();
            fs::read_dir(path.join("incoming"))
                .into_iter()
                .flatten()
                .flatten()
                .any(|entry| {
                    entry.path().extension().is_some_and(|ext| ext == "part")
                        && entry.metadata().is_ok_and(|m| m.len() > 0)
                })
        });
        ready(dir);
        return;
    }
    let mut s = Session::create(path, setup).unwrap();
    let voice = s
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    let keys = s
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    s.insert_instrument(keys, Instrument::Synth).unwrap();
    match during.as_str() {
        "edit" => {
            for i in 0..10_000 {
                s.edit(|e| {
                    e.group("Verse", |e| {
                        e.add_marker(i * BEAT, "First")?;
                        e.add_marker(i * BEAT, "Second")?;
                        Ok(())
                    })
                })
                .unwrap();
                if i == 49 {
                    fs::write(dir.join("ready"), []).unwrap();
                }
            }
            panic!("parent did not stop the editor");
        }
        "record" => {
            let mut input = s.use_offline_input(1);
            s.arm_track(voice, true);
            s.arm_track(keys, true);
            s.record().unwrap();
            let mut block = 0;
            until(|| {
                match block {
                    5 => s.play_live(LiveEvent::NoteOn {
                        key: 64,
                        velocity: 85,
                    }),
                    25 => s.play_live(LiveEvent::NoteOff { key: 64 }),
                    _ => {}
                }
                block += 1;
                let at = s.host_time();
                let frames = s.advance(Duration::from_millis(10)).len() / 2;
                input.feed(&vec![0.25; frames], at);
                s.tick();
                // MIDI is journalled once per second of the offline clock.
                s.recording().iter().any(|take| take.frames > 60_000)
            });
            ready(dir);
        }
        "render" => {
            s.edit(|e| {
                let clip = e.add_midi_clip(keys, 0, BEAT, "Keys")?;
                let source = e.project().clip(clip).unwrap().source;
                e.add_notes(
                    source,
                    &[NewNote {
                        hold: Default::default(),
                        start: 0,
                        length: BEAT,
                        key: 60,
                        velocity: 80,
                    }],
                )
            })
            .unwrap();
            let mix = &dir.join("Mix.wav");
            let first = s
                .bounce(mix, BounceRange::Ticks(0, BEAT), Format::Float32)
                .unwrap();
            until(|| {
                s.tick();
                s.take_finished_job(first).map(Result::unwrap).is_some()
            });
            fs::copy(mix, dir.join("finished.wav")).unwrap();
            s.bounce(mix, BounceRange::Ticks(0, 240 * BEAT), Format::Float32)
                .unwrap();
            until(|| {
                s.tick();
                s.bounce_jobs()
                    .any(|(_, job)| job.fraction.is_some_and(|f| f > 0. && f < 0.95))
            });
            ready(dir);
        }
        _ => panic!("unknown operation"),
    }
}

/// What an alternative leaves in the song is of its own kind, so that nothing can be in the
/// wrong one: the names of markers, the place of a knob and the level of a fader.
fn go_there_and_back(dir: &Path, mut setup: Setup) {
    let plugins = Rc::new(FakePlugins::default());
    setup.plugins = plugins.clone();
    let mut s = Session::create(&dir.join("Song.moss"), setup).unwrap();
    let keys = s
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let organ = s.insert_plugin(keys, instrument(), None).unwrap();
    let mut other = ChangeId::MAIN;
    until(|| {
        s.tick();
        s.project().instrument(keys).unwrap().state.is_some()
    });
    s.new_alternative("Slow").unwrap();
    let mut round = 0;
    loop {
        until(|| {
            s.tick();
            s.slot_state(organ).status == SlotStatus::Ready
        });
        let here = s.editor().alternative();
        let name = s.editor().alternative_name();
        s.edit(|e| e.add_marker(round * BEAT, &name)).unwrap();
        fs::write(dir.join("done.new"), round.to_string()).unwrap();
        fs::rename(dir.join("done.new"), dir.join("done")).unwrap();
        if round == 20 {
            fs::write(dir.join("ready"), []).unwrap();
        }
        plugins.running()[0].turn_knob(knob_of(here, round));
        s.set_automation_mode(&[keys], AutomationMode::Latch);
        s.play_from(round * BEAT);
        s.advance(TICK);
        s.hold(Automated::Volume(keys), level_of(here));
        s.advance(TICK);
        s.open_alternative(other).unwrap();
        other = here;
        round += 1;
    }
}

fn knob_of(alternative: ChangeId, round: i64) -> u8 {
    let first = if alternative == ChangeId::MAIN {
        1
    } else {
        101
    };
    first + (round % 100) as u8
}

fn level_of(alternative: ChangeId) -> f64 {
    if alternative == ChangeId::MAIN {
        -10.0
    } else {
        -30.0
    }
}

fn ready(dir: &Path) {
    fs::write(dir.join("ready"), []).unwrap();
    thread::sleep(LIMIT);
    panic!("child was not stopped");
}

#[test]
fn completed_edits_and_only_whole_groups_survive() {
    let temp = TempFolder::new("kill-edit");
    let s = crash(temp.path(), "edit", None);
    let markers = s.project().markers();
    assert!(markers.len() >= 100);
    let (pairs, leftover) = markers.as_chunks::<2>();
    assert!(leftover.is_empty());
    for (i, pair) in pairs.iter().enumerate() {
        assert!(pair.iter().all(|m| m.tick == i as i64 * BEAT));
        assert_ne!(pair[0].name, pair[1].name);
    }
}

#[test]
fn interrupted_audio_and_midi_can_both_be_recovered_once() {
    let temp = TempFolder::new("kill-record");
    let mut s = crash(temp.path(), "record", None);
    let takes = s.interrupted_recordings().to_vec();
    assert_eq!(takes.len(), 2, "{takes:?}");
    assert!(takes.iter().any(|t| t.track == "Voice" && t.seconds > 1.));
    assert!(takes.iter().any(|t| t.track == "Keys"));
    for take in takes {
        s.recover_recording(&take.path).unwrap();
    }
    until(|| {
        s.tick();
        s.project().clips().len() == 2
    });
    s.close().unwrap();
    let mut s = open(temp.path());
    assert!(s.interrupted_recordings().is_empty());
    let source = |kind| s.project().clips().find(|c| c.kind == kind).unwrap().source;
    let notes = s.project().notes(source(TrackKind::Instrument));
    assert_eq!(notes.len(), 1);
    assert_eq!((notes[0].key, notes[0].velocity), (64, 85));
    let file = s
        .project()
        .recording(source(TrackKind::Audio))
        .unwrap()
        .file;
    until(|| {
        s.tick();
        s.frames(file).is_some()
    });
    assert!(
        s.frames(file)
            .unwrap()
            .iter()
            .filter(|v| **v == 0.25)
            .count()
            > 8000
    );
}

#[test]
fn unfinished_mix_is_reported_and_the_last_mix_survives() {
    let temp = TempFolder::new("kill-render");
    let dir = temp.path();
    let mut s = crash(dir, "render", None);
    assert!(fs::read(dir.join("Mix.wav")).unwrap() == fs::read(dir.join("finished.wav")).unwrap());
    let mut audible = false;
    read_chunks(dir.join("Mix.wav"), SAMPLE_RATE, |chunk, _| {
        audible |= chunk.iter().any(|sample| sample.abs() > 0.01);
        true
    })
    .unwrap();
    assert!(audible);
    let notices = s.tick().notices;
    assert!(
        notices
            .iter()
            .any(|it| it.text.contains("Mix.wav") && it.text.contains("interrupted")),
        "{notices:?}"
    );
    s.close().unwrap();
    assert!(open(dir).tick().notices.is_empty());
}

#[test]
fn cancelling_after_save_as_leaves_no_interruption_in_either_project() {
    let mut rig = Rig::new("Anna");
    let original = rig.song();
    let copy = rig.folder().join("Copy.moss");
    let mix = rig.folder().join("Mix.wav");
    let job = rig
        .bounce(&mix, BounceRange::Ticks(0, BEAT), Format::Float32)
        .unwrap();
    rig.save_as(&copy).unwrap();
    assert!(rig.cancel(job));
    rig.close();
    let unrelated = copy.join("unfinished/.moss-test.bounce");
    fs::write(&unrelated, "Other data").unwrap();
    for path in [original, copy] {
        let (mut session, _) = Session::open(&path, rig.setup()).unwrap();
        assert!(session.tick().notices.is_empty());
    }
    assert_eq!(fs::read_to_string(unrelated).unwrap(), "Other data");
}

#[test]
fn opening_removes_what_measurements_of_older_versions_have_left() {
    let mut rig = Rig::new("Anna");
    let song = rig.song().to_owned();
    let names = ["4711 1", "4711 2", "notes"].map(|name| format!("moss-measure-{name}"));
    let [left, mixed, other] = names.map(|name| song.join(name));
    for folder in [&left, &mixed, &other] {
        fs::create_dir(folder).unwrap();
        fs::write(folder.join("Pad.wav"), "Old").unwrap();
        fs::write(folder.join(".moss-4711-3.part"), "Old").unwrap();
    }
    fs::write(mixed.join("Words.txt"), "Mine").unwrap();
    let outside = rig.folder().join("Outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("Pad.wav"), "Mine").unwrap();
    links::symlink(&outside, &song.join("moss-measure-4711 3"));

    // Not while somebody has it open.
    assert!(Session::open(&song, rig.setup()).is_err());
    assert!(left.join("Pad.wav").exists());
    rig.close();
    Session::open(&song, rig.setup()).unwrap();
    assert!(!left.exists());
    let kept: Vec<_> = fs::read_dir(mixed).unwrap().flatten().collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].file_name(), "Words.txt");
    assert!(other.join("Pad.wav").exists() && outside.join("Pad.wav").exists());
}

#[test]
fn the_download_starts_again_and_arrives_intact() {
    let mut host = Rig::new("Alex");
    let frames = 2_000_000;
    let path = host.folder().join("voice.wav");
    write_wav(&path, &vec![0.25; frames * 2], 48000., 2, Format::Float32).unwrap();
    let store = Store::open(host.song().join("files")).unwrap();
    let hash = store.put_file(&path).unwrap();
    let file = FileHash(hash.0);
    let recording = NewRecording {
        file,
        frames: frames as u64,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    host.edit(|e| {
        let track = e.add_track(TrackKind::Audio, "Voice", None)?;
        e.add_recording(track, recording, 0, 0, "Take")
    })
    .unwrap();
    host.share().unwrap();
    host.until("the project is shared", |s| s.sharing().unsent == 0);
    let temp = TempFolder::new("kill-download");
    let mut s = crash(temp.path(), "download", Some(&mut host));
    let incoming = temp.path().join("Song.moss/incoming");
    assert!(
        fs::read_dir(&incoming)
            .unwrap()
            .flatten()
            .any(|entry| entry.path().extension().is_some_and(|ext| ext == "part"))
    );
    assert_eq!(s.files_on_their_way(), 1);
    until(|| {
        host.tick();
        s.tick();
        s.file_state(file) == FileState::Ready && host.editor().document() == s.editor().document()
    });
    let store = Store::open(temp.path().join("Song.moss/files")).unwrap();
    assert!(fs::read(store.path(&hash).unwrap()).unwrap() == fs::read(path).unwrap());
    assert_eq!(s.files_on_their_way(), 0);
    assert_eq!(fs::read_dir(incoming).unwrap().count(), 0);
}

/// Many moments, because nobody can see from outside how far a switch has come.
/// `MOSS_KILLS=500` tries that many.
#[test]
fn a_switch_that_is_killed_leaves_everything_in_its_own_alternative() {
    let kills = std::env::var("MOSS_KILLS").map_or(8, |it| it.parse().unwrap());
    let mut seen = [0; 3];
    for attempt in 0..kills {
        let temp = TempFolder::new("kill-switch");
        // Over several switches, also on a slow computer.
        let later = Duration::from_micros(attempt * 7919 % 60_000);
        kill(temp.path(), "switch", None, later);
        let song = temp.path().join("Song.moss");
        let (mut s, repaired) = Session::open(&song, setup(temp.path())).unwrap();
        let done: i64 = (fs::read_to_string(temp.path().join("done")).unwrap())
            .parse()
            .unwrap();
        let open = s.editor().alternative();
        let all: Vec<_> = s.editor().alternatives().iter().map(|it| it.id).collect();
        let mut rounds = Vec::new();
        for &id in &all {
            s.open_alternative(id).unwrap();
            rounds.push(what_is_only_here(&s, &song));
        }
        // The last one that somebody has worked in, and the one before it.
        let last = usize::from(rounds[1].0 > rounds[0].0);
        let (round, knob) = rounds[last];
        assert!(round == done || round == done + 1, "{round} {done}");
        assert_eq!(
            rounds[1 - last],
            (round - 1, knob_of(all[1 - last], round - 1))
        );
        let has_left = open != all[last];
        let is_saved = knob == knob_of(all[last], round);
        assert!(is_saved || !has_left && knob == knob_of(all[last], round - 2));
        seen[usize::from(is_saved) + usize::from(has_left)] += 1;
        assert!(repaired.is_none() || !has_left, "{repaired:?}");
        s.close().unwrap();
    }
    let [before, between, after] = seen;
    println!("killed {before} times before, {between} within and {after} after a switch");
}

/// The last round in this alternative, and its knob.
fn what_is_only_here(s: &Session, song: &Path) -> (i64, u8) {
    let id = s.editor().alternative();
    let name = s.editor().alternative_name();
    let project = s.project();
    let markers = project.markers();
    assert!(markers.iter().all(|it| it.name == name), "{markers:?}");
    let rounds: Vec<_> = markers.iter().map(|it| it.tick / BEAT).collect();
    let first = i64::from(id == ChangeId::MAIN);
    let all: Vec<_> = (0..rounds.len() as i64).map(|n| first + 2 * n).collect();
    assert_eq!(rounds, all);
    let keys = project.tracks_in_order()[0].id;
    let points = project.points(Automated::Volume(keys));
    let other = if id == ChangeId::MAIN { -30.0 } else { -10.0 };
    assert!(!points.is_empty());
    assert!(
        points.iter().all(|it| (it.value - other).abs() > 1.0),
        "{points:?}"
    );
    let state = project.instrument(keys).unwrap().state.unwrap();
    let store = Store::open(song.join("files")).unwrap();
    let settings = fs::read(store.path(&Hash(state.0)).unwrap()).unwrap();
    (*rounds.last().unwrap(), settings[1])
}

/// The power goes at any byte of what a switch writes.
#[test]
fn each_part_of_a_switch_on_the_disk_is_a_whole_song() {
    let mut rig = Rig::new("Anna");
    let (keys, _) = rig.add_instrument("Keys");
    rig.until("the first settings", |s| {
        s.project().instrument(keys).unwrap().state.is_some()
    });
    let slow = rig.new_alternative("Slow").unwrap();
    let me = rig.project().person(rig.editor().me()).unwrap().clone();
    let log = |rig: &Rig| fs::read(rig.song().join("changes.log")).unwrap();
    let copy = rig.folder().join("Copy.moss");
    fs::create_dir_all(copy.join("files")).unwrap();
    let mut main = None;
    for is_new in [false, true] {
        rig.open_alternative(slow).unwrap();
        rig.edit(|e| e.add_marker(0, "Slow")).unwrap();
        rig.until("the plug-in", |s| {
            let slot = s.project().instrument(keys).unwrap().id;
            s.slot_state(slot).status == SlotStatus::Ready
        });
        rig.set_automation_mode(&[keys], AutomationMode::Latch);
        rig.play_from(0);
        rig.play_for(3 * TICK);
        rig.hold(Automated::Volume(keys), -20.0);
        rig.play_for(3 * TICK);
        rig.plugin().turn_knob(77 + u8::from(is_new));
        let before = (rig.project().clone(), log(&rig));
        match is_new {
            true => drop(rig.new_alternative("Fast").unwrap()),
            false => rig.open_alternative(ChangeId::MAIN).unwrap(),
        }
        let now = (rig.editor().alternative(), log(&rig));
        assert!(now.1.starts_with(&before.1) && now.1.len() > before.1.len() + 100);
        let mut seen: Vec<(ChangeId, Project)> = Vec::new();
        for length in before.1.len()..=now.1.len() {
            fs::write(copy.join("changes.log"), &now.1[..length]).unwrap();
            let (mut editor, _) = Editor::open(&copy, me.clone()).unwrap();
            let open = editor.alternative();
            assert!(open == now.0 || open == slow);
            editor.open_alternative(ChangeId::MAIN).unwrap();
            let main = main.get_or_insert_with(|| editor.project().clone());
            assert_eq!(editor.project(), main);
            editor.open_alternative(slow).unwrap();
            let slow = editor.project().clone();
            if seen.last() != Some(&(open, slow.clone())) {
                seen.push((open, slow));
            }
        }
        // The song as it was, then the knob and the ride, and then the switch.
        assert_eq!(seen.len(), 4);
        assert_eq!(seen[0], (slow, before.0));
        assert_eq!(seen[2].1, seen[3].1);
        assert_eq!(&seen[3], &(now.0, seen[3].1.clone()));
        if is_new {
            assert_eq!(*rig.project(), seen[3].1);
        }
    }
}
