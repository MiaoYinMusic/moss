//! Two people with a computer each work on one project. The server runs inside the
//! session that shares, and everything goes over 127.0.0.1.

mod support;

use std::fs;
use std::net::TcpListener;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use moss_media::{Store, write_wav};
use moss_model::demo::SplitMix64;
use moss_model::{
    Bpm, Choice, Control, ControlKind, FileHash, NewControl, NewNote, NewRecording, NewTake,
    NewTakes, Section, Stroke, TICKS_PER_QUARTER, TrackId, TrackKind, UndoScope,
};
use moss_session::{
    FileState, Format, JobKind, PersonState, RegionSound, Session, SharingStatus, SlotStatus,
};
use moss_sync::Invite;
use support::{Rig, TempFolder, difference, instrument, peak, until};

const BAR: i64 = 4 * TICKS_PER_QUARTER;

// ---- helpers ------------------------------------------------------------------

/// Anna shares her project, and Ben has joined it.
fn together() -> (Rig, Rig) {
    let mut a = Rig::new("Anna");
    let mut b = Rig::without_project("Ben");
    a.share().unwrap();
    // The Share dialog only lets Anna copy the invitation once the server
    // has opened the project and received its initial changes.
    a.until("Anna can copy the invitation", |a| {
        is_connected(a) && a.sharing().unsent == 0
    });
    b.join(&invite(&a));
    agree(&mut a, &mut b);
    (a, b)
}

fn invite(rig: &Rig) -> String {
    rig.sharing().invite.clone().expect("it is shared")
}

fn is_connected(session: &Session) -> bool {
    session.sharing().status == SharingStatus::Connected
}

fn is_offline(session: &Session) -> bool {
    matches!(session.sharing().status, SharingStatus::Offline(_))
}

/// Waits until both are connected, and have everything of each other.
fn agree(a: &mut Rig, b: &mut Rig) {
    until([a, b], "both have the same project", |rigs| {
        let [a, b] = rigs;
        let is_done = |rig: &Rig| is_connected(rig) && rig.sharing().unsent == 0;
        is_done(a) && is_done(b) && a.editor().document() == b.editor().document()
    });
    assert_eq!(a.project(), b.project());
}

fn add_track(rig: &mut Rig, name: &str) -> TrackId {
    rig.edit(|editor| editor.add_track(TrackKind::Audio, name, None))
        .unwrap()
}

/// Sorted, because two people can add tracks at the same place.
fn track_names(rig: &Rig) -> Vec<String> {
    let tracks = rig.project().tracks_in_order();
    let mut names: Vec<_> = tracks.iter().map(|track| track.name.clone()).collect();
    names.sort();
    names
}

/// Puts noise into the files of the project, as a recording or a render does.
fn add_file(rig: &mut Rig, seed: u64, frames: u64) -> FileHash {
    let mut random = SplitMix64(seed);
    let samples: Vec<f32> = (0..frames * 2)
        .map(|_| (random.next() >> 40) as f32 / (1 << 24) as f32 - 0.5)
        .collect();
    let path = rig.folder().join("take.wav");
    write_wav(&path, &samples, 48_000.0, 2, Format::Float32).unwrap();
    FileHash(store(rig).put_file(&path).unwrap().0)
}

/// A recording on a new track.
fn record(rig: &mut Rig, seed: u64, frames: u64) -> FileHash {
    let file = add_file(rig, seed, frames);
    let recording = NewRecording {
        file,
        frames,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    rig.edit(|editor| {
        editor.group("Record", |editor| {
            let track = editor.add_track(TrackKind::Audio, "Voice", None)?;
            editor.add_recording(track, recording, 0, 0, "Take")
        })
    })
    .unwrap();
    file
}

fn store(rig: &Rig) -> Store {
    Store::open(rig.song().join("files")).unwrap()
}

fn path_of(rig: &Rig, file: FileHash) -> Option<PathBuf> {
    store(rig).path(&moss_media::Hash(file.0))
}

/// What is in there, with the extension without which nobody can read it.
fn assert_same_file(a: &Rig, b: &Rig, file: FileHash) {
    let (a, b) = (path_of(a, file).unwrap(), path_of(b, file).unwrap());
    assert_eq!(a.extension(), b.extension());
    assert!(fs::read(a).unwrap() == fs::read(b).unwrap());
}

fn person(session: &Session, name: &str) -> PersonState {
    let people = session.people();
    let found = people.iter().find(|person| person.name == name);
    found
        .unwrap_or_else(|| panic!("no {name} in {people:?}"))
        .clone()
}

/// How far apart two positions are, in milliseconds. At the jump of the cycle, one
/// of them may still be in front of it.
fn distance(rigs: &[&mut Rig; 2]) -> f64 {
    let [a, b] = rigs;
    let mut ticks = (a.playhead() - b.playhead()).abs();
    if let Some((start, end)) = a.transport().active_cycle() {
        ticks = ticks.min(((end - start) as f64 - ticks).abs());
    }
    ticks / TICKS_PER_QUARTER as f64 * 60_000.0 / a.project().bpm().get()
}

/// Waits until both play at the same place, and checks that it stays so.
fn play_together(a: &mut Rig, b: &mut Rig, from: i64, to: i64) {
    let range = from as f64..to as f64;
    until([a, b], "both play", |rigs| {
        rigs.iter()
            .all(|rig| rig.transport().playing && range.contains(&rig.playhead()))
            && distance(rigs) < 50.0
    });
    let start = Instant::now();
    until([a, b], "they play on", |rigs| {
        assert!(distance(rigs) < 50.0, "{} ms apart", distance(rigs));
        start.elapsed() > Duration::from_millis(400)
    });
}

// ---- one project ----------------------------------------------------------------

#[test]
fn a_project_is_the_same_for_those_who_join() {
    let mut a = Rig::new("Anna");
    let track = add_track(&mut a, "Chords");
    a.share().unwrap();
    assert!(a.sharing().is_host);
    assert!(invite(&a).starts_with("moss://127.0.0.1:"));

    let mut b = Rig::without_project("Ben");
    b.join(&invite(&a));
    agree(&mut a, &mut b);
    assert!(!b.sharing().is_host);
    assert_eq!(b.project().name(), "Song");
    assert_eq!(track_names(&b), ["Chords"]);
    assert_ne!(a.editor().me(), b.editor().me());

    // From now on, every edit is seen by the other one.
    b.edit(|editor| editor.rename_track(track, "Piano"))
        .unwrap();
    add_track(&mut b, "Voice");
    agree(&mut a, &mut b);
    assert_eq!(track_names(&a), ["Piano", "Voice"]);
    b.undo(UndoScope::Edits).unwrap();
    agree(&mut a, &mut b);
    assert_eq!(track_names(&a), ["Piano"]);
}

#[test]
fn two_people_shape_one_controller_at_the_same_time() {
    const BEAT: i64 = TICKS_PER_QUARTER;
    let bend = ControlKind::PitchBend;
    let (mut a, mut b) = together();
    let source = a
        .edit(|editor| {
            let track = editor.add_track(TrackKind::Instrument, "Keys", None)?;
            let clip = editor.add_midi_clip(track, 0, 2 * BAR, "")?;
            let source = editor.project().clip(clip).unwrap().source;
            let events = [(0, 0.5), (BEAT, -0.5), (2 * BEAT, 0.25), (BAR, 0.0)];
            let events = events.map(|(tick, amount)| NewControl {
                tick,
                kind: bend,
                amount,
            });
            editor.add_controls(source, &events)?;
            Ok(source)
        })
        .unwrap();
    agree(&mut a, &mut b);
    let lane = |rig: &Rig| -> Vec<(i64, f32)> {
        let controls = rig.project().controls(source);
        controls.iter().map(|c| (c.tick, c.amount)).collect()
    };
    let before = lane(&a);
    // Neither has heard of the other one yet. Anna drags the second event, and Ben
    // draws behind it and moves the last one.
    let list = a.project().controls(source);
    let dragged = Control {
        tick: BEAT + 100,
        amount: -1.0,
        ..list[1]
    };
    a.edit(|editor| editor.place_controls(source, &[dragged], "Change Pitch Bend"))
        .unwrap();
    let last = Control {
        tick: BAR + BEAT,
        ..list[3]
    };
    b.edit(|editor| {
        editor.group("Draw Pitch Bend", |editor| {
            let steps = [(3 * BEAT, 0.75), (3 * BEAT + 50, 1.0)];
            editor.draw_controls(source, bend, 3 * BEAT..BAR, &steps)?;
            editor.place_controls(source, &[last], "Move Pitch Bend")
        })
    })
    .unwrap();
    agree(&mut a, &mut b);
    let both = [
        (0, 0.5),
        (BEAT + 100, -1.0),
        (2 * BEAT, 0.25),
        (3 * BEAT, 0.75),
        (3 * BEAT + 50, 1.0),
        (BAR + BEAT, 0.0),
    ];
    assert_eq!(lane(&a), both);
    // Each takes back only what is one's own.
    a.undo(UndoScope::Edits).unwrap();
    agree(&mut a, &mut b);
    let mut bens = both;
    bens[1] = before[1];
    assert_eq!(lane(&b), bens);
    b.undo(UndoScope::Edits).unwrap();
    agree(&mut a, &mut b);
    assert_eq!(lane(&a), before);
    // Both take hold of one event. Nobody can win everywhere, but they agree.
    let list = a.project().controls(source);
    for (rig, amount) in [(&mut a, 0.1), (&mut b, 0.2)] {
        let mine = Control { amount, ..list[2] };
        rig.edit(|editor| editor.place_controls(source, &[mine], "Change Pitch Bend"))
            .unwrap();
    }
    agree(&mut a, &mut b);
    assert!([0.1, 0.2].contains(&lane(&a)[2].1));
    assert_eq!(lane(&a).len(), 4);
}

#[test]
fn both_work_on_without_a_connection() {
    let (mut a, mut b) = together();
    let track = add_track(&mut a, "Drums");
    agree(&mut a, &mut b);

    a.close();
    b.until("Ben notices", is_offline);
    b.edit(|editor| editor.rename_track(track, "Beat")).unwrap();
    add_track(&mut b, "Bass");
    b.tick();
    assert!(b.sharing().unsent > 0);

    // Ben closes it, too, and Anna is the first who comes back.
    b.close();
    a.open();
    add_track(&mut a, "Strings");
    a.edit(|editor| editor.set_volume(track, -6.0)).unwrap();
    a.until("the server is there", is_connected);
    a.close();

    b.open();
    add_track(&mut b, "Flute");
    a.open();
    agree(&mut a, &mut b);
    assert_eq!(track_names(&a), ["Bass", "Beat", "Flute", "Strings"]);
    assert_eq!(a.project().track(track).unwrap().volume_db, -6.0);
}

/// Edits, and opening and closing in any order, with fixed seeds.
#[test]
fn any_order_ends_with_the_same_project() {
    std::thread::scope(|scope| {
        for seed in 1..=6 {
            scope.spawn(move || random_session(seed));
        }
    });
}

fn random_session(seed: u64) {
    let mut random = SplitMix64(seed);
    let (mut a, mut b) = together();
    let mut is_open = [true, true];
    for step in 0..25 {
        let who = random.below(2) as usize;
        let rig = [&mut a, &mut b].into_iter().nth(who).unwrap();
        match (random.below(10), is_open[who]) {
            (0, true) => {
                rig.close();
                is_open[who] = false;
            }
            (_, false) => {
                rig.open();
                is_open[who] = true;
            }
            (_, true) => random_edit(rig, &mut random, step),
        }
        for _ in 0..random.below(20) {
            for (rig, is_open) in [&mut a, &mut b].into_iter().zip(is_open) {
                if is_open {
                    rig.tick();
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    for (rig, is_open) in [&mut a, &mut b].into_iter().zip(is_open) {
        if !is_open {
            rig.open();
        }
    }
    agree(&mut a, &mut b);
    // What is on disk is the same as well.
    a.open();
    b.open();
    agree(&mut a, &mut b);
}

fn random_edit(rig: &mut Rig, random: &mut SplitMix64, step: usize) {
    let tracks: Vec<_> = (rig.project().tracks_in_order().iter())
        .map(|track| track.id)
        .collect();
    let number = random.next();
    let track = tracks.get(number as usize % tracks.len().max(1)).copied();
    let name = format!("{} {step}", rig.profile.me().name);
    // Some cannot be done, such as an undo that the other one is in the way of.
    let _ = match (random.below(6), track) {
        (0, Some(track)) => rig.edit(|editor| editor.rename_track(track, &name)),
        (1, Some(track)) => rig.edit(|editor| editor.set_volume(track, -(step as f64))),
        (2, Some(track)) => rig.edit(|editor| editor.delete_tracks(&[track])),
        (3, _) => {
            let bpm = Bpm::new(60.0 + (number % 100) as f64).unwrap();
            rig.edit(|editor| editor.set_bpm(bpm))
        }
        (4, _) => rig.undo(UndoScope::Everything).map(drop),
        _ => rig
            .edit(|editor| editor.add_track(TrackKind::Audio, &name, None))
            .map(drop),
    };
}

#[test]
fn a_joined_project_is_opened_again_and_connects_by_itself() {
    let (mut a, mut b) = together();
    b.close();
    add_track(&mut a, "Later");
    b.open();
    assert_eq!(invite(&b), invite(&a));
    agree(&mut a, &mut b);
    assert_eq!(track_names(&b), ["Later"]);
    let changes = b.history().len();
    b.open();
    agree(&mut a, &mut b);
    assert_eq!(b.history().len(), changes, "nothing is written twice");
}

#[test]
fn the_server_comes_back_on_the_same_port() {
    let (mut a, mut b) = together();
    let invite = invite(&a);
    for name in ["One", "Two"] {
        a.close();
        b.until("Ben notices", is_offline);
        let SharingStatus::Offline(why) = &b.sharing().status else {
            unreachable!()
        };
        assert!(why.contains("go on working"), "{why}");
        add_track(&mut b, name);
        // At once, as when somebody quits Moss and starts it again.
        a.open();
        assert_eq!(a.sharing().invite.as_ref(), Some(&invite));
        assert!(a.sharing().is_host);
        agree(&mut a, &mut b);
    }
    assert_eq!(track_names(&a), ["One", "Two"]);
    assert_eq!(a.notices(), [""; 0]);
}

#[test]
fn a_port_that_is_taken_gives_a_new_invitation() {
    let (mut a, mut b) = together();
    let old = invite(&a);
    let port = old.parse::<Invite>().unwrap().address;
    a.close();
    // The server stops on a thread of its own, so the port is not free at once.
    let soon = Instant::now() + Duration::from_secs(5);
    let other_program = loop {
        match TcpListener::bind(port) {
            Ok(listener) => break listener,
            Err(error) => assert!(Instant::now() < soon, "{error}"),
        }
        thread::sleep(Duration::from_millis(2));
    };
    a.open();
    a.until("the server is there", is_connected);
    let new = invite(&a);
    assert_ne!(new, old);
    let notices = a.notices().concat();
    assert!(notices.contains("new invitation"), "{notices}");
    drop(other_program);

    // It is remembered.
    a.open();
    assert_eq!(invite(&a), new);

    // Ben goes on with his copy, and what he has done meanwhile is not lost.
    add_track(&mut b, "Meanwhile");
    b.close();
    b.join(&new);
    agree(&mut a, &mut b);
    assert_eq!(track_names(&a), ["Meanwhile"]);
}

#[test]
fn two_shared_projects_use_the_same_server() {
    let mut a = Rig::new("Anna");
    a.share().unwrap();
    // The window opens the next project before it closes the one that is open.
    let folder = TempFolder::new("second");
    let path = folder.path().join("Second.moss");
    let mut second = Session::create(&path, a.setup()).unwrap();
    second.share().unwrap();
    let address = |invite: &Option<String>| {
        let invite: Invite = invite.as_ref().unwrap().parse().unwrap();
        invite.address
    };
    assert_eq!(
        address(&second.sharing().invite),
        address(&a.sharing().invite)
    );
    a.close();

    let mut b = Rig::without_project("Ben");
    b.join(second.sharing().invite.as_ref().unwrap());
    b.until("Ben has the second project", |b| {
        second.tick();
        b.project().name() == "Second"
    });
}

#[test]
fn sharing_ends_and_begins_again() {
    let (mut a, mut b) = together();
    let invite = invite(&a);
    a.stop_sharing().unwrap();
    assert_eq!(a.sharing(), &Default::default());
    assert!(a.people().iter().all(|person| !person.is_online));
    b.until("Ben notices", is_offline);
    add_track(&mut a, "Alone");
    add_track(&mut b, "Alone, too");
    a.open();
    a.tick();
    assert_eq!(a.sharing().status, SharingStatus::NotShared);

    a.share().unwrap();
    assert_eq!(a.sharing().invite.as_ref(), Some(&invite));
    agree(&mut a, &mut b);
    assert_eq!(track_names(&a), ["Alone", "Alone, too"]);
}

#[test]
fn a_copy_is_not_shared() {
    let (mut a, mut b) = together();
    add_track(&mut b, "Voice");
    agree(&mut a, &mut b);
    let folder = TempFolder::new("copy");
    b.save_as(&folder.path().join("Copy.moss")).unwrap();
    assert!(b.tick().sharing);
    assert_eq!(b.sharing(), &Default::default());
    add_track(&mut b, "Mine");
    b.tick();
    a.play_for(Duration::from_millis(50));
    assert_eq!(track_names(&a), ["Voice"]);

    // But it can be, with an invitation of its own.
    b.share().unwrap();
    assert_ne!(invite(&b), invite(&a));
    let mut c = Rig::without_project("Cleo");
    c.join(&invite(&b));
    agree(&mut b, &mut c);
    assert_eq!(track_names(&c), ["Mine", "Voice"]);
}

#[test]
fn a_change_that_is_too_large_is_told() {
    let (mut a, mut b) = together();
    let notes: Vec<_> = (0..200_000)
        .map(|i| NewNote {
            start: i * 960,
            length: 900,
            key: (i % 128) as u8,
            velocity: 100,
        })
        .collect();
    a.edit(|editor| {
        let track = editor.add_track(TrackKind::Instrument, "Huge", None)?;
        let clip = editor.add_midi_clip(track, 0, 200_000 * 960, "")?;
        let source = editor.project().clip(clip).unwrap().source;
        editor.add_notes(source, &notes)
    })
    .unwrap();
    a.tick();
    let notices = a.notices().concat();
    assert!(notices.contains("too large"), "{notices}");
    // Everything else goes on.
    add_track(&mut a, "Small");
    until([&mut a, &mut b], "the next change arrives", |[_, b]| {
        track_names(b).contains(&"Small".into())
    });
}

// ---- invitations ------------------------------------------------------------------

#[test]
fn a_wrong_invitation_says_what_is_wrong() {
    let mut a = Rig::new("Anna");
    a.share().unwrap();
    let good = invite(&a);
    let b = Rig::without_project("Ben");
    let refusal = |invite: &str| {
        let Err(error) = Session::join(invite, &b.song(), b.setup()) else {
            panic!("joined with {invite}");
        };
        assert!(!b.song().exists(), "it has left a folder");
        error.to_string()
    };
    for incomplete in ["", "hello", "moss://", &good[..good.len() - 1]] {
        let why = refusal(incomplete);
        assert!(why.contains("not complete"), "{why}");
    }
    // Any digit of the secret and of the project.
    let flip = |place: usize| {
        let digit = if &good[place..=place] == "0" {
            "1"
        } else {
            "0"
        };
        format!("{}{digit}{}", &good[..place], &good[place + 1..])
    };
    for wrong in [flip(good.len() - 1), flip(good.len() - 70)] {
        let why = refusal(&wrong);
        assert!(why.contains("Ask for a new one"), "{why}");
    }
    let far = good.replace("127.0.0.1", "192.168.1.5");
    let why = refusal(&far);
    assert!(why.contains("same Mac"), "{why}");

    a.close();
    let why = refusal(&good);
    assert!(why.contains("Open the project there"), "{why}");

    // With spaces around it, as it comes from a message.
    a.open();
    let mut b = b;
    b.join(&format!("  {good}\n"));
    agree(&mut a, &mut b);
}

#[test]
fn joining_does_not_touch_what_is_there() {
    let (mut a, mut b) = together();
    let mut c = Rig::new("Cleo");
    add_track(&mut c, "Mine");
    c.close();
    let Err(error) = Session::join(&invite(&a), &c.song(), c.setup()) else {
        panic!("joined into another project");
    };
    assert!(error.to_string().contains("exists already"), "{error}");
    c.open();
    assert_eq!(track_names(&c), ["Mine"]);
    assert_eq!(c.sharing().status, SharingStatus::NotShared);
    agree(&mut a, &mut b);
}

#[test]
fn only_a_project_on_disk_can_be_shared() {
    let rig = Rig::without_project("Anna");
    let editor = moss_model::Editor::in_memory(rig.profile.me().clone());
    let mut session = Session::with_editor(editor, rig.setup()).unwrap();
    let error = session.share().unwrap_err().to_string();
    assert!(error.contains("Save"), "{error}");
}

// ---- files ------------------------------------------------------------------------

#[test]
fn files_go_both_ways() {
    let mut a = Rig::new("Anna");
    let before = record(&mut a, 1, 1_000);
    // Deleted, but an undo of Anna brings it back, and Ben has to hear it then.
    let deleted = record(&mut a, 2, 1_000);
    a.edit(|editor| {
        let clips: Vec<_> = editor.project().clips().map(|clip| clip.id).collect();
        editor.delete_clips(&clips[1..])
    })
    .unwrap();
    a.share().unwrap();
    let mut b = Rig::without_project("Ben");
    b.join(&invite(&a));
    let during = record(&mut a, 3, 100_000);
    until([&mut a, &mut b], "Ben has the files", |[_, b]| {
        path_of(b, before).is_some() && path_of(b, during).is_some()
    });
    assert_same_file(&a, &b, before);
    assert_same_file(&a, &b, during);
    assert!(b.changes.iter().any(|it| it.files.contains(&before)));

    a.undo(UndoScope::Edits).unwrap();
    a.undo(UndoScope::Edits).unwrap();
    until([&mut a, &mut b], "and the old one", |[_, b]| {
        path_of(b, deleted).is_some()
    });

    let back = record(&mut b, 4, 1_000);
    until([&mut a, &mut b], "Anna has Ben's", |[a, _]| {
        path_of(a, back).is_some()
    });
    assert_same_file(&a, &b, back);
    let left: Vec<_> = fs::read_dir(b.song().join("incoming")).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
}

/// Anna sings a bar three times, Ben sings the end of it once more, and both put
/// together what they like.
#[test]
fn two_people_make_one_comp_of_their_takes() {
    let (mut a, mut b) = together();
    let track = add_track(&mut a, "Voice");
    agree(&mut a, &mut b);
    let frames_of_bar = 96_000;
    let new = |file, passes: &[(i64, i64)]| NewTakes {
        file,
        frames: frames_of_bar * passes.len() as u64,
        bpm: Bpm::default(),
        takes: (passes.iter().enumerate())
            .map(|(pass, (start, end))| NewTake {
                start: *start,
                end: *end,
                frame: (pass as u64 * frames_of_bar) as f64,
            })
            .collect(),
    };
    let anna = add_file(&mut a, 1, 3 * frames_of_bar);
    let sung = new(anna, &[(0, BAR); 3]);
    let clip = a.edit(|e| e.record_takes(track, &sung, "Voice")).unwrap()[0];
    agree(&mut a, &mut b);
    let ben = add_file(&mut b, 2, frames_of_bar);
    let sung = new(ben, &[(3 * BAR / 4, BAR)]);
    b.edit(|e| e.record_takes(track, &sung, "Voice")).unwrap();
    agree(&mut a, &mut b);
    let is_there = |rig: &Rig, file| rig.file_state(file) == FileState::Ready;
    // Also the takes that nobody has chosen.
    until([&mut a, &mut b], "everybody has all takes", |[a, b]| {
        is_there(a, ben) && is_there(b, anna)
    });

    let takes = {
        let project = a.project();
        let folder = project.takes_of(project.clip(clip).unwrap()).unwrap();
        folder.takes.clone()
    };
    assert_eq!(takes.len(), 4);
    assert!(
        b.edit(|e| e.delete_take(Choice::Take(takes[0].id)))
            .is_err()
    );
    // At the same time, without knowing of each other.
    let stroke = |from, to, take: usize| Stroke {
        start: from,
        end: to,
        take: Some(takes[take].id),
    };
    a.edit(|e| e.comp(clip, &[stroke(0, BAR / 4, 0)])).unwrap();
    b.edit(|e| e.comp(clip, &[stroke(BAR / 4, BAR / 2, 1)]))
        .unwrap();
    agree(&mut a, &mut b);

    let mut heard = Vec::new();
    for rig in [&mut a, &mut b] {
        let section = |it: &Section| (it.start, it.end, it.take.unwrap());
        let project = rig.project();
        let sections = project.sections(project.clip(clip).unwrap());
        let sections: Vec<_> = sections.iter().map(section).collect();
        let quarter = |i: i64, take: usize| (i * BAR / 4, (i + 1) * BAR / 4, takes[take].id);
        assert_eq!(
            sections,
            [quarter(0, 0), quarter(1, 1), quarter(2, 2), quarter(3, 3)]
        );
        rig.until("it can be played", |rig| {
            rig.region_sound(clip) == Some(RegionSound::UpToDate)
        });
        rig.play_from(0);
        heard.push(rig.advance(Duration::from_millis(1_900)));
    }
    assert!(peak(&heard[0]) > 0.1);
    assert!(difference(&heard[0], &heard[1]) < 1e-6);
}

#[test]
fn settings_of_plugins_are_files_too() {
    let (mut a, mut b) = together();
    let state = FileHash(store(&a).put_bytes(b"\x01\x50\x01", "state").unwrap().0);
    let (_, slot) = a.add_instrument("Organ");
    a.edit(|editor| editor.set_slot_state(slot, state)).unwrap();
    until([&mut a, &mut b], "Ben has the settings", |[_, b]| {
        path_of(b, state).is_some()
    });
    assert_same_file(&a, &b, state);
}

#[test]
fn an_instrument_that_only_one_has_is_heard_by_both() {
    let mut a = Rig::new("Anna");
    let (track, _) = a.add_instrument("Organ");
    let note = |start, key| NewNote {
        start,
        length: TICKS_PER_QUARTER,
        key,
        velocity: 100,
    };
    let clip = a
        .edit(|editor| {
            let clip = editor.add_midi_clip(track, 0, BAR, "Chords")?;
            let source = editor.project().clip(clip).unwrap().source;
            editor.add_notes(source, &[note(0, 60), note(2 * TICKS_PER_QUARTER, 64)])?;
            Ok(clip)
        })
        .unwrap();
    a.share().unwrap();
    let mut b = Rig::without_project("Ben");
    b.plugins.uninstall(&instrument());
    b.join(&invite(&a));
    until([&mut a, &mut b], "Ben has the sound", |[_, b]| {
        b.region_sound(clip) == Some(RegionSound::UpToDate)
    });
    b.play();
    let heard = b.play_for(Duration::from_secs(2));
    a.play();
    let expected = a.play_for(Duration::from_secs(2));
    assert!(peak(&heard) > 0.02);
    let difference = difference(&heard, &expected);
    assert!(difference < 1e-4, "{difference}");
}

#[test]
fn a_file_without_its_sender_comes_later() {
    let (mut a, mut b) = together();
    // Nobody has this one yet.
    let mut c = Rig::new("Cleo");
    let file = add_file(&mut c, 7, 50_000);
    let recording = NewRecording {
        file,
        frames: 50_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    b.edit(|editor| {
        let track = editor.add_track(TrackKind::Audio, "Voice", None)?;
        editor.add_recording(track, recording, 0, 0, "")
    })
    .unwrap();
    agree(&mut a, &mut b);
    // Another one is not held up by it.
    let other = record(&mut b, 8, 1_000);
    until([&mut a, &mut b], "the other one is there", |[a, _]| {
        path_of(a, other).is_some()
    });
    assert_eq!(path_of(&a, file), None);

    fs::copy(
        path_of(&c, file).unwrap(),
        b.song().join("files").join(format!("{file}.wav")),
    )
    .unwrap();
    add_track(&mut b, "Something new");
    until([&mut a, &mut b], "now it comes", |[a, _]| {
        path_of(a, file).is_some()
    });
}

#[test]
fn a_copy_waits_for_files_that_are_on_their_way() {
    let (mut a, mut b) = together();
    assert_eq!(b.files_on_their_way(), 0);
    let file = record(&mut a, 6, 1_000_000);
    until([&mut a, &mut b], "Ben has the region", |[_, b]| {
        b.project().clips().len() == 1
    });
    assert_eq!(path_of(&b, file), None);
    assert_eq!(b.files_on_their_way(), 1);
    let folder = TempFolder::new("copy");
    let copy = folder.path().join("Copy.moss");
    let error = b.save_as(&copy).unwrap_err().to_string();
    assert!(error.contains("not arrived"), "{error}");
    assert!(is_connected(&b) && !copy.exists(), "nothing has happened");

    until([&mut a, &mut b], "Ben has the file", |[_, b]| {
        b.files_on_their_way() == 0
    });
    b.save_as(&copy).unwrap();
    let store = Store::open(copy.join("files")).unwrap();
    assert!(store.contains(&moss_media::Hash(file.0)));
}

#[test]
fn a_copy_does_not_wait_forever() {
    let (mut a, mut b) = together();
    // Who has this one is gone.
    let recording = NewRecording {
        file: FileHash([7; 32]),
        frames: 1_000,
        beat_zero: 0,
        bpm: None,
        follow_tempo: false,
    };
    a.edit(|editor| {
        let track = editor.add_track(TrackKind::Audio, "Voice", None)?;
        editor.add_recording(track, recording, 0, 0, "Take")
    })
    .unwrap();
    agree(&mut a, &mut b);
    let folder = TempFolder::new("copy");
    let copy = folder.path().join("Copy.moss");
    assert!(b.save_as(&copy).is_err());
    b.save_as_it_is(&copy).unwrap();
    assert_eq!(b.path(), Some(copy));
    assert_eq!(b.sharing().status, SharingStatus::NotShared);
    // Nobody can be asked for it any more.
    assert_eq!(b.files_on_their_way(), 0);
}

#[test]
fn a_download_survives_the_end_of_the_server() {
    let (mut a, mut b) = together();
    // 24 MB.
    let file = record(&mut a, 5, 3_000_000);
    let receives = |rig: &Rig| {
        let jobs = rig.jobs();
        let job = jobs.iter().find(|job| job.kind == JobKind::Receiving);
        job.is_some_and(|job| job.fraction.is_some_and(|done| done > 0.0) && job.name == "Take")
    };
    until([&mut a, &mut b], "it is on its way", |[_, b]| receives(b));
    assert!(matches!(b.file_state(file), FileState::Downloading(_)));
    a.close();
    b.until("Ben notices", is_offline);
    assert_eq!(path_of(&b, file), None);
    a.open();
    until([&mut a, &mut b], "it has arrived", |[_, b]| {
        path_of(b, file).is_some()
    });
    assert_same_file(&a, &b, file);
    until([&mut a, &mut b], "nothing is left to do", |rigs| {
        let is_transfer = |kind| matches!(kind, JobKind::Sending | JobKind::Receiving);
        (rigs.iter()).all(|rig| !rig.jobs().iter().any(|job| is_transfer(job.kind)))
    });
}

// ---- people ------------------------------------------------------------------------

#[test]
fn people_see_what_the_others_do() {
    let (mut a, mut b) = together();
    let track = add_track(&mut b, "Voice");
    agree(&mut a, &mut b);
    b.select_track(Some(track));
    until([&mut a, &mut b], "Anna sees the selection", |[a, _]| {
        person(a, "Ben").selected_track == Some(track)
    });
    let people = a.people();
    assert_eq!(people.len(), 2);
    assert!(people[0].is_me && people[0].name == "Anna" && people[0].is_online);
    let ben = &people[1];
    assert!(!ben.is_me && ben.is_online && !ben.is_playing);
    assert_eq!(ben.colour, Some(0x33_66_99));

    b.seek(5 * BAR);
    b.play();
    until([&mut a, &mut b], "Anna sees the playhead", |[a, _]| {
        let ben = person(a, "Ben");
        ben.is_playing && ben.playhead.is_some_and(|at| at > 5.1 * BAR as f64)
    });
    assert!(!a.transport().playing, "they do not listen together");

    a.changes.clear();
    b.close();
    a.until("Ben is gone", |a| !person(a, "Ben").is_online);
    assert!(a.changes.iter().any(|changed| changed.sharing));
    assert_eq!(person(&a, "Ben").playhead, None);
}

// ---- listening together -------------------------------------------------------------

#[test]
fn whoever_presses_play_leads() {
    let (mut a, mut b) = together();
    a.follow(true);
    b.follow(true);
    a.play_from(BAR);
    play_together(&mut a, &mut b, BAR, 2 * BAR);
    let (anna, ben) = (a.editor().me(), b.editor().me());
    for rig in [&a, &b] {
        assert!(rig.follow_state().is_following);
        assert_eq!(rig.follow_state().leader, Some(anna));
    }

    // Ben takes over, and plays something else.
    b.play_from(8 * BAR);
    play_together(&mut a, &mut b, 8 * BAR, 9 * BAR);
    assert_eq!(a.follow_state().leader, Some(ben));

    b.seek(20 * BAR);
    play_together(&mut a, &mut b, 20 * BAR, 21 * BAR);

    a.stop();
    assert!(!a.transport().playing, "one's own computer stops at once");
    until([&mut a, &mut b], "both have stopped", |rigs| {
        rigs.iter().all(|rig| !rig.transport().playing) && distance(rigs) < 1.0
    });
    a.stop();
    until([&mut a, &mut b], "both are at the beginning", |rigs| {
        rigs.iter().all(|rig| rig.playhead() == 0.0)
    });
}

/// Nobody looks for a switch on the other computer when they press play here.
#[test]
fn one_switch_is_enough_for_both() {
    let (mut a, mut b) = together();
    a.follow(true);
    until([&mut a, &mut b], "Ben is there too", |[a, b]| {
        b.follow_state().is_following && person(a, "Ben").is_following
    });
    a.play_from(BAR);
    play_together(&mut a, &mut b, BAR, 2 * BAR);
    b.play_from(8 * BAR);
    play_together(&mut a, &mut b, 8 * BAR, 9 * BAR);

    // Ben leaves. Anna goes on, and nothing brings him back.
    b.follow(false);
    b.stop();
    a.stop();
    a.play_from(0);
    let start = Instant::now();
    until([&mut a, &mut b], "some time passes", |_| {
        start.elapsed() > Duration::from_millis(400)
    });
    assert!(!b.follow_state().is_following && !b.transport().playing);
    assert!(!person(&b, "Ben").is_following && person(&b, "Anna").is_following);

    // She asks again, and he comes into the middle of it.
    a.follow(false);
    a.follow(true);
    until([&mut a, &mut b], "Ben is back", |[_, b]| {
        b.follow_state().is_following
    });
    play_together(&mut a, &mut b, 0, 4 * BAR);

    // Who was brought in does not bring the others in again.
    a.follow(false);
    a.stop();
    let start = Instant::now();
    until([&mut a, &mut b], "some time passes", |_| {
        start.elapsed() > Duration::from_millis(400)
    });
    assert!(!a.follow_state().is_following && b.follow_state().is_following);
}

#[test]
fn who_opens_the_project_later_is_brought_in() {
    let (mut a, mut b) = together();
    b.close();
    a.follow(true);
    a.play_from(0);
    b.open();
    until([&mut a, &mut b], "Ben is there", |[_, b]| {
        b.follow_state().is_following
    });
    play_together(&mut a, &mut b, 0, 16 * BAR);
}

/// The server keeps the last command also when the one who gave it is gone.
#[test]
fn an_old_command_does_not_start_anything() {
    let (mut a, mut b) = together();
    b.follow(true);
    until([&mut a, &mut b], "Anna is there too", |[a, _]| {
        a.follow_state().is_following
    });
    a.follow(false);
    b.play_from(BAR);
    until([&mut a, &mut b], "Ben plays", |[a, b]| {
        b.playhead() > 1.1 * BAR as f64 && a.follow_state().leader.is_some()
    });
    b.close();
    a.until("Ben is gone", |a| !person(a, "Ben").is_online);
    std::thread::sleep(Duration::from_millis(1_100));
    a.follow(true);
    b.open();
    until([&mut a, &mut b], "Ben is there", |[_, b]| {
        b.follow_state().is_following
    });
    let start = Instant::now();
    until([&mut a, &mut b], "some time passes", |rigs| {
        assert!(rigs.iter().all(|rig| !rig.transport().playing));
        start.elapsed() > Duration::from_millis(500)
    });
}

#[test]
fn nobody_is_torn_out_of_what_they_play_alone() {
    let (mut a, mut b) = together();
    b.play_from(4 * BAR);
    a.follow(true);
    a.play_from(0);
    until([&mut a, &mut b], "Ben sees it", |[_, b]| {
        person(b, "Anna").is_following && b.playhead() > 4.5 * BAR as f64
    });
    assert!(b.transport().playing && !b.follow_state().is_following);
    b.follow(true);
    play_together(&mut a, &mut b, 0, 4 * BAR);
}

/// An instrument does not play notes that have begun before the playhead, so a start
/// that is a little late has to be at the beat all the same.
#[test]
fn nobody_misses_the_first_note() {
    let (mut a, mut b) = together();
    let (track, slot) = b.add_instrument("Keys");
    b.edit(|editor| {
        let clip = editor.add_midi_clip(track, 0, 2 * BAR, "")?;
        let source = editor.project().clip(clip).unwrap().source;
        let note = NewNote {
            start: BAR,
            length: TICKS_PER_QUARTER,
            key: 60,
            velocity: 100,
        };
        editor.add_notes(source, &[note])
    })
    .unwrap();
    b.until("the instrument is there", |b| {
        b.slot_state(slot).status == SlotStatus::Ready
    });
    agree(&mut a, &mut b);
    a.follow(true);
    b.follow(true);
    let mut tries = 0;
    while tries < 5 {
        a.play_from(BAR);
        b.take_meters();
        // As much time between two ticks as in the window.
        let mut longest = Duration::ZERO;
        while b.playhead() < BAR as f64 + 5_000.0 {
            let start = Instant::now();
            std::thread::sleep(Duration::from_millis(12));
            for rig in [&mut a, &mut b] {
                rig.let_pass(start.elapsed());
                rig.tick();
            }
            longest = longest.max(start.elapsed());
        }
        // Nobody can be on time on a computer that has stopped for a moment.
        if longest < Duration::from_millis(25) {
            assert!(b.take_meters().levels[0] > 0.01, "try {tries}");
            tries += 1;
        }
        a.stop();
        a.stop();
        until([&mut a, &mut b], "both are back", |rigs| {
            rigs.iter().all(|rig| rig.playhead() == 0.0)
        });
    }
}

#[test]
fn who_comes_later_starts_in_the_middle() {
    let (mut a, mut b) = together();
    a.play_from(0);
    until([&mut a, &mut b], "Anna plays alone", |[a, _]| {
        a.playhead() > TICKS_PER_QUARTER as f64 / 2.0
    });
    // Her playing becomes that of the room, without a gap.
    let before = a.playhead();
    a.follow(true);
    a.tick();
    assert!(a.transport().playing && a.playhead() >= before);
    until([&mut a, &mut b], "the room knows it", |[_, b]| {
        b.follow_state().leader.is_some()
    });
    play_together(&mut a, &mut b, 0, 4 * BAR);

    // Ben goes on alone, and hears no one any more.
    b.follow(false);
    assert!(b.transport().playing);
    a.stop();
    a.tick();
    until([&mut a, &mut b], "some time passes", |[_, b]| {
        b.playhead() > 1.5 * BAR as f64
    });
    assert!(b.transport().playing && !b.follow_state().is_following);
}

#[test]
fn the_room_has_one_cycle() {
    let (mut a, mut b) = together();
    b.set_cycle(Some((10 * BAR, 11 * BAR)), true);
    a.set_cycle(Some((BAR, BAR + TICKS_PER_QUARTER)), true);
    a.follow(true);
    b.follow(true);
    a.play();
    // It repeats each half second, so both have jumped when this returns.
    play_together(&mut a, &mut b, BAR, BAR + TICKS_PER_QUARTER);
    assert_eq!(b.transport().cycle, a.transport().cycle);

    // Another one, while it plays.
    b.set_cycle(Some((BAR, 2 * BAR)), true);
    until([&mut a, &mut b], "both have Ben's", |rigs| {
        rigs.iter()
            .all(|rig| rig.transport().active_cycle() == Some((BAR, 2 * BAR)))
            && rigs[0].playhead() > (BAR + TICKS_PER_QUARTER) as f64 + 1.0
    });
    play_together(&mut a, &mut b, BAR, 2 * BAR);

    a.follow(false);
    assert_eq!(
        a.transport().active_cycle(),
        Some((BAR, BAR + TICKS_PER_QUARTER)),
        "Anna has her own one again"
    );
    b.follow(false);
    assert_eq!(b.transport().active_cycle(), Some((BAR, 2 * BAR)));
}

#[test]
fn another_tempo_does_not_separate_them() {
    let (mut a, mut b) = together();
    a.follow(true);
    b.follow(true);
    a.play_from(0);
    play_together(&mut a, &mut b, 0, 4 * BAR);
    b.edit(|editor| editor.set_bpm(Bpm::new(200.0).unwrap()))
        .unwrap();
    until([&mut a, &mut b], "both have the tempo", |rigs| {
        rigs.iter().all(|rig| rig.project().bpm().get() == 200.0)
    });
    play_together(&mut a, &mut b, 0, 8 * BAR);
    assert_eq!(a.follow_state().leader, Some(b.editor().me()));
}

#[test]
fn a_tempo_from_outside_the_room_counts_too() {
    let (mut a, mut b) = together();
    b.follow(true);
    until([&mut a, &mut b], "Anna is there too", |[a, _]| {
        a.follow_state().is_following
    });
    a.follow(false);
    b.play_from(0);
    b.until("Ben plays", |b| b.playhead() > 100.0);
    // Anna does not listen to what Ben plays, but works on the same project.
    a.edit(|editor| editor.set_bpm(Bpm::new(240.0).unwrap()))
        .unwrap();
    until([&mut a, &mut b], "Ben has the tempo", |[_, b]| {
        b.project().bpm().get() == 240.0
    });
    let start = Instant::now();
    until([&mut a, &mut b], "Ben tells the room", |_| {
        start.elapsed() > Duration::from_millis(800)
    });
    a.follow(true);
    play_together(&mut a, &mut b, 0, 16 * BAR);
}

#[test]
fn who_drifts_away_comes_back() {
    let (mut a, mut b) = together();
    a.set_cycle(Some((0, TICKS_PER_QUARTER)), true);
    a.follow(true);
    b.follow(true);
    a.play();
    play_together(&mut a, &mut b, 0, TICKS_PER_QUARTER);
    // The clock of Ben's sound card is faster. A little is corrected at the jump of
    // the cycle, and a lot at once.
    for ahead in [80, 200] {
        b.advance(Duration::from_millis(ahead));
        assert!(distance(&[&mut a, &mut b]) > 60.0);
        until([&mut a, &mut b], "Ben is back", |rigs| {
            distance(rigs) < 20.0
        });
        play_together(&mut a, &mut b, 0, TICKS_PER_QUARTER);
    }
    a.set_cycle(None, false);
    until([&mut a, &mut b], "it goes on", |rigs| {
        rigs.iter()
            .all(|rig| rig.playhead() > TICKS_PER_QUARTER as f64 * 1.2)
    });
    b.advance(Duration::from_millis(600));
    until([&mut a, &mut b], "Ben is back", |rigs| {
        distance(rigs) < 20.0
    });
    let before_the_line = a.playhead() < 3.0 * TICKS_PER_QUARTER as f64;
    assert!(before_the_line, "only at {}", a.playhead());
}

#[test]
fn a_recording_leaves_the_room() {
    let (mut a, mut b) = together();
    let (track, _) = a.add_instrument("Keys");
    agree(&mut a, &mut b);
    a.follow(true);
    b.follow(true);
    a.record().unwrap_err();
    assert!(a.follow_state().is_following, "there is no recording");

    a.select_track(Some(track));
    a.record().unwrap();
    until([&mut a, &mut b], "Ben sees the recording", |[_, b]| {
        person(b, "Anna").recording == Some(track)
    });
    assert!(!a.follow_state().is_following);
    assert!(b.follow_state().is_following);
    // Ben seeks and plays. Anna is in the count-in of the first bar.
    b.play_from(20 * BAR);
    until([&mut a, &mut b], "Ben plays alone", |[_, b]| {
        b.playhead() > 20.1 * BAR as f64
    });
    assert!(a.transport().recording && a.playhead() < BAR as f64);
    a.cancel_recording();
    until([&mut a, &mut b], "Ben sees the end", |[_, b]| {
        let anna = person(b, "Anna");
        anna.recording.is_none() && anna.is_following
    });
    // She has pressed stop, so what Ben plays does not begin here now. Going to the
    // beginning does not stop him either.
    assert!(!a.transport().playing && a.follow_state().is_following);
    a.stop();
    let start = Instant::now();
    until([&mut a, &mut b], "some time passes", |_| {
        start.elapsed() > Duration::from_millis(400)
    });
    assert!(!a.transport().playing && b.transport().playing);
    b.play_from(30 * BAR);
    play_together(&mut a, &mut b, 30 * BAR, 31 * BAR);

    // Anna records, and plays it to both.
    a.seek(0);
    a.record().unwrap();
    until([&mut a, &mut b], "Anna records", |[a, _]| {
        a.playhead() > 0.1 * BAR as f64
    });
    a.stop();
    a.tick();
    a.play_from(BAR);
    play_together(&mut a, &mut b, BAR, 2 * BAR);
}

/// Play together was switched on by somebody else while she recorded.
#[test]
fn after_a_recording_it_is_not_too_late() {
    let (mut a, mut b) = together();
    let (track, _) = a.add_instrument("Keys");
    agree(&mut a, &mut b);
    a.select_track(Some(track));
    a.record().unwrap();
    b.follow(true);
    until([&mut a, &mut b], "Anna sees it", |[a, _]| {
        person(a, "Ben").is_following
    });
    assert!(a.transport().recording && !a.follow_state().is_following);
    a.cancel_recording();
    a.until("Anna is there too", |a| a.follow_state().is_following);
    b.play_from(BAR);
    play_together(&mut a, &mut b, BAR, 2 * BAR);
}

#[test]
fn without_a_connection_everybody_plays_alone() {
    let (mut a, mut b) = together();
    a.follow(true);
    b.follow(true);
    a.play_from(0);
    play_together(&mut a, &mut b, 0, 4 * BAR);
    a.close();
    b.until("Ben notices", is_offline);
    assert!(b.transport().playing, "nobody has stopped it");
    b.stop();
    b.play_from(4 * BAR);
    assert!(b.transport().playing, "nothing to wait for");
    b.stop();

    // Nothing of this comes late.
    a.open();
    a.follow(true);
    agree(&mut a, &mut b);
    a.play_for(Duration::from_millis(100));
    assert!(!a.transport().playing && !b.transport().playing);
    assert!(b.follow_state().is_following);
    b.play_from(BAR);
    play_together(&mut a, &mut b, BAR, 4 * BAR);
}
