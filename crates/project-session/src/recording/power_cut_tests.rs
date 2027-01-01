//! What is left of a recording when the power goes: at every moment the next start has it in
//! the song or offers it, and never both.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Seek, SeekFrom, Write};
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};

use moss_audio_engine::host_time_from_nanos;
use moss_midi_input::Message;
use moss_project_model::{
    AllSongs, Automated, Bpm, ChangeId, ChangeKind, ClipId, OverlappingMidi, PersonId, Project,
    ProjectFolder, TICKS_PER_QUARTER as BEAT, Ticks, TimeSignature, TrackKind,
};

use super::capture_tests::send;
use super::*;
use crate::state::media_hash;
use crate::support::{Rig, TICK, TempFolder, hold, peak, wait_for_message};
use crate::test_server::TestServer;
use crate::{AutomationMode, FileState, ParameterEdit, Session, SharingStatus};

const BAR: Ticks = 4 * BEAT;

/// A disk that takes its time: a flush ends when the test says how.
#[derive(Default)]
pub(super) struct SlowDisk {
    state: Mutex<DiskState>,
    has_news: Condvar,
}

#[derive(Default)]
struct DiskState {
    /// How many flushes there were.
    asked: usize,
    /// How long the log was when Moss began each of them.
    lengths: Vec<u64>,
    is_waiting: bool,
    answers: VecDeque<bool>,
    /// How much of each safety copy it was given while the recording ran.
    copies: BTreeMap<PathBuf, u64>,
    /// The files and folders whose names it was given meanwhile.
    names: BTreeSet<PathBuf>,
    /// How many folders it still refuses, and how often it was asked for one.
    refused_folders: usize,
    asked_for_folders: usize,
    /// The test is over.
    is_free: bool,
}

impl SlowDisk {
    /// On the thread that flushes, before it does so.
    pub fn wait(&self) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        state.asked += 1;
        state.is_waiting = true;
        while state.answers.is_empty() && !state.is_free {
            state = self.has_news.wait(state).unwrap();
        }
        state.is_waiting = false;
        match state.answers.pop_front().unwrap_or(true) {
            true => Ok(()),
            false => Err(io::Error::other("The disk is broken.")),
        }
    }

    /// Before that thread begins.
    pub fn is_asked(&self, song: &Path) {
        self.state.lock().unwrap().lengths.push(length_in(song));
    }

    pub fn has(&self, copy: &Path, length: u64) {
        let mut state = self.state.lock().unwrap();
        state.copies.insert(copy.to_owned(), length);
    }

    pub fn has_names_in(&self, folder: &Path) -> io::Result<()> {
        let files = fs::read_dir(folder).unwrap();
        let names = files.map(|file| file.unwrap().path());
        let mut state = self.state.lock().unwrap();
        state.asked_for_folders += 1;
        if state.refused_folders > 0 {
            state.refused_folders -= 1;
            return Err(io::Error::other("The disk is broken."));
        }
        state.names.extend(names);
        Ok(())
    }

    fn has_name_of(&self, path: &Path) -> bool {
        self.state.lock().unwrap().names.contains(path)
    }

    fn length_of(&self, copy: &Path) -> u64 {
        *self.state.lock().unwrap().copies.get(copy).unwrap_or(&0)
    }

    fn answer(&self, is_done: bool) {
        self.state.lock().unwrap().answers.push_back(is_done);
        self.has_news.notify_all();
    }

    /// From now on it says yes to everything.
    fn let_go(&self) {
        self.state.lock().unwrap().is_free = true;
        self.has_news.notify_all();
    }

    /// The test has not said yet how the flush ends.
    fn waits_for_an_answer(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.is_waiting && state.answers.is_empty()
    }

    fn asked(&self) -> usize {
        self.state.lock().unwrap().asked
    }

    fn lengths(&self) -> Vec<u64> {
        self.state.lock().unwrap().lengths.clone()
    }
}

/// Lets the disk go before the song closes, also after a panic.
struct Held(Arc<SlowDisk>);

impl Held {
    fn by(rig: &mut Rig) -> Self {
        let disk = Arc::<SlowDisk>::default();
        rig.recording.copies.disk = Some(disk.clone());
        Self(disk)
    }
}

impl std::ops::Deref for Held {
    type Target = SlowDisk;

    fn deref(&self) -> &SlowDisk {
        &self.0
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.0.let_go();
    }
}

#[derive(Clone, Copy, Debug)]
enum What {
    Notes,
    /// Only a knob of the instrument, over an empty region.
    Knob,
    Voice,
    /// Two instruments and a voice.
    Band,
}

#[derive(Clone, Copy, Debug)]
enum How {
    Straight,
    Cycle,
    Punch,
}

/// Every kind of recording.
fn all_kinds() -> impl Iterator<Item = (What, How)> {
    let whats = [What::Notes, What::Knob, What::Voice, What::Band];
    let hows = [How::Straight, How::Cycle, How::Punch];
    whats
        .into_iter()
        .flat_map(move |what| hows.map(|how| (what, how)))
}

/// The disk has all that was there before the recording, and nothing of what comes.
struct Player {
    disk: Held,
    rig: Rig,
    microphone: Option<OfflineInput>,
    what: What,
    /// How much of the log is surely on the disk.
    on_disk: u64,
    before: Vec<String>,
}

impl Player {
    fn new(what: What, how: How) -> Self {
        let mut rig = Rig::new("Ben");
        rig.set_preferences(Preferences {
            count_in_bars: 0,
            metronome_while_recording: false,
            overlapping_midi: OverlappingMidi::TakeFolder,
            ..Preferences::default()
        })
        .unwrap();
        let instruments: &[&str] = match what {
            What::Notes | What::Knob => &["Keys"],
            What::Voice => &[],
            What::Band => &["Keys", "Pad"],
        };
        for name in instruments {
            let (track, _) = rig.add_instrument(name);
            rig.set_automation_mode(&[track], AutomationMode::Touch);
            if matches!(what, What::Knob) {
                rig.edit(|e| e.add_midi_clip(track, 0, 4 * BAR, ""))
                    .unwrap();
            }
            rig.arm_track(track, true);
        }
        let microphone = matches!(what, What::Voice | What::Band).then(|| {
            let add = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
            let microphone = rig.use_offline_input(1);
            rig.arm_track(add.unwrap(), true);
            microphone
        });
        match how {
            How::Straight => {}
            How::Cycle => rig.set_cycle(Some((0, BAR)), true),
            How::Punch => rig.set_punch(Some((BEAT, 7 * BEAT)), true).unwrap(),
        }
        wait_for_first_settings(&mut rig);
        rig.save().unwrap();
        Self {
            before: music(rig.project()),
            on_disk: log_length(&rig),
            disk: Held::by(&mut rig),
            rig,
            microphone,
            what,
        }
    }

    /// Two bars and a half.
    fn record(&mut self) {
        self.rig.record().unwrap();
        self.perform(10);
    }

    /// A key and a turn of the knob in each beat, which lasts half a second.
    fn perform(&mut self, beats: u8) {
        for beat in 0..beats {
            let key = 60 + beat;
            self.wait(10);
            match self.what {
                What::Notes | What::Band => {
                    let velocity = 90;
                    send(
                        &self.rig,
                        1,
                        self.rig.host_time(),
                        Message::NoteOn { key, velocity },
                    );
                }
                What::Knob => self.turn_knob(f64::from(beat) / 16.),
                What::Voice => {}
            }
            self.wait(30);
            if matches!(self.what, What::Notes | What::Band) {
                let off = Message::NoteOff { key, velocity: 0 };
                send(&self.rig, 1, self.rig.host_time(), off);
            }
            self.wait(10);
            if self.microphone.is_some() {
                // The thread that writes the file reads the real clock.
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn turn_knob(&mut self, value: f64) {
        let second = host_time_from_nanos(1_000_000_000);
        let now = u128::from(self.rig.host_time()) * 1_000_000_000 / u128::from(second);
        let plugin = self.rig.plugin();
        plugin.gesture(now as u64, ParameterEdit::Moved(7, value));
    }

    fn wait(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.rig.tick();
            let at = self.rig.host_time();
            let frames = self.rig.let_pass(TICK).len() / 2;
            if let Some(microphone) = &mut self.microphone {
                microphone.feed(&vec![0.2; frames], at);
            }
        }
    }

    /// Tells the disk what to say to the flush that runs, and waits until Moss knows.
    fn answer(&mut self, is_done: bool) {
        let disk = self.disk.0.clone();
        let is_waiting = || disk.state.lock().unwrap().is_waiting;
        self.until("the disk is asked", |_| is_waiting());
        let asked = disk.asked();
        disk.answer(is_done);
        self.until("Moss knows", |s| {
            !s.recording.copies.is_flushing() || disk.asked() > asked
        });
    }

    /// No time passes for the devices, however busy the computer is.
    fn until(&mut self, what: &str, done: impl Fn(&Session) -> bool) {
        wait_for_message([&mut self.rig], what, |[rig]| done(rig));
    }

    /// Until the take is in the song.
    fn stop(&mut self) {
        self.rig.stop();
        self.wait(5);
        self.until("the take is there", |s| !s.has_pending_recording());
        let told = told(&self.rig);
        assert_ne!(music(self.rig.project()), self.before, "{told:?}");
    }
}

/// Moss writes into the song how a plug-in sounds at first, as soon as a thread has put that on the
/// disk. Later, it would be an edit that the test does not know of.
fn wait_for_first_settings(rig: &mut Rig) {
    wait_for_message([rig], "the song has the first settings", |[rig]| {
        let project = rig.project();
        let tracks = project.tracks_in_order().into_iter();
        let mut slots = tracks.flat_map(|track| project.slots(track.id));
        slots.all(|slot| slot.state.is_some())
    });
}

/// All that was played, without the numbers of the objects. A recovered region of audio lasts
/// as long as its file, so its end can be a little later.
fn music(project: &Project) -> Vec<String> {
    let mut all = Vec::new();
    for clip in project.clips() {
        let track = &project.track(clip.track).unwrap().name;
        let start = clip.start;
        let folder = project.takes_of(clip);
        let sources = folder.map_or(vec![clip.source], |folder| {
            folder.takes.iter().map(|take| take.source).collect()
        });
        for source in sources {
            if let Some(recording) = project.recording(source) {
                all.push(format!("{track} at {start}: {:?}", recording.file));
                continue;
            }
            let notes = project.notes(source);
            let notes: Vec<_> = (notes.iter())
                .map(|n| (n.start, n.length, n.key, n.velocity))
                .collect();
            let controls = project.controls(source);
            let controls: Vec<_> = (controls.iter())
                .map(|c| (c.tick, c.kind, c.amount))
                .collect();
            let end = clip.end();
            all.push(format!(
                "{track} at {start} to {end}: {notes:?} {controls:?}"
            ));
        }
    }
    all.sort();
    all
}

/// The safety copies, with the facts about those of audio.
fn copies(rig: &Rig) -> Vec<PathBuf> {
    let files = fs::read_dir(rig.song().join("unfinished")).unwrap();
    let files = files.map(|file| file.unwrap().path());
    files.filter(|path| path.is_file()).collect()
}

fn log_length(rig: &Rig) -> u64 {
    length_in(&rig.song())
}

/// The same up to the last edit. On a busy computer, what Moss writes by itself follows at any
/// moment: the settings of a plug-in that has been at rest for a second, and a finished render.
fn length_of_edits(rig: &Rig) -> u64 {
    let is_by_itself =
        |kind: &ChangeKind| matches!(kind, ChangeKind::Plugin | ChangeKind::Automatic);
    let changes: Vec<_> = rig.editor().unsent().collect();
    let last = changes.iter().rev().take_while(|it| is_by_itself(&it.kind));
    // Before each one stand its length, its checksum and its sort.
    let lengths = last.map(|it| it.to_bytes().len() as u64 + 9);
    log_length(rig) - lengths.sum::<u64>()
}

/// One flush has begun, and it covers the last edit.
fn asks_for_all(player: &Player) {
    let [asked] = player.disk.lengths()[..] else {
        panic!("{:?}", player.disk.lengths());
    };
    assert!(asked >= length_of_edits(&player.rig));
}

fn length_in(song: &Path) -> u64 {
    fs::metadata(song.join("changes.log")).unwrap().len()
}

const REFUSED: &str =
    "The disk did not confirm the last recording. Moss tries again. Check the disk.";
const EDITS_REFUSED: &str =
    "The disk did not confirm the latest edits. Check the disk, then save the project again.";
const LOST: &str = "Use Save As to keep it";

/// What Moss has told the person. Where it cannot read audio files yet, it says that of each of
/// them, which is not about the disk.
fn told(rig: &Rig) -> Vec<String> {
    let mut told = rig.notices();
    told.retain(|it| cfg!(target_os = "macos") || !it.contains(" is silent. "));
    told
}

fn copy_folder(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        // On Windows, nobody else can read this file while a thread of Moss puts one there.
        if entry.file_name() == ".moss-lock" {
            continue;
        }
        let to = to.join(entry.file_name());
        match entry.file_type().unwrap().is_dir() {
            true => copy_folder(&entry.path(), &to),
            // A thread of Moss can rename a file that it has just written.
            false => match fs::copy(entry.path(), to) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => panic!("{:?}: {error}", entry.path()),
                Ok(_) => {}
            },
        }
    }
}

fn remove_audio(rig: &Rig) {
    for file in fs::read_dir(rig.song().join("files")).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_some_and(|it| it == "caf") {
            fs::remove_file(path).unwrap();
        }
    }
}

/// Starts Moss again after the power has gone at this moment. The disk has all the files as
/// they are, but only so much of the log.
fn after_a_cut(rig: &Rig, log: u64) -> Rig {
    let mut next = left_by_a_cut(rig, log);
    next.open();
    next
}

fn left_by_a_cut(rig: &Rig, log: u64) -> Rig {
    let folder = TempFolder::new("cut");
    copy_folder(rig.folder(), folder.path());
    let next = Rig::left_by_another(folder);
    let path = next.song().join("changes.log");
    let file = File::options().write(true).open(path).unwrap();
    file.set_len(log).unwrap();
    // A log that ends inside a record is repaired first.
    let (session, _) = Session::open(&next.song(), next.setup()).unwrap();
    session.close().unwrap();
    next
}

/// Where the take is after the next start.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Left {
    InSong,
    Offered,
    /// It is in the history.
    UndoneAndOffered,
}

fn check(rig: &Rig, log: u64, left: Left, take: &[String], case: &str) {
    let mut next = after_a_cut(rig, log);
    let found = next.interrupted_recordings().to_vec();
    let case = format!("{case}, {left:?}");
    let song = music(next.project());
    if left == Left::InSong {
        assert_eq!(song, take, "{case}");
        assert!(found.is_empty(), "{case}: it is there twice");
    } else {
        assert_ne!(song, take, "{case}");
        assert!(!found.is_empty(), "{case}: the recording is gone");
    }
    for take in found {
        next.recover_recording(&take.path).unwrap();
    }
    next.until("it is recovered", |s| !s.has_pending_recording());
    assert_eq!(music(next.project()), take, "{case}");
    assert!(copies(&next).is_empty(), "{case}");
    for clip in next.project().clips() {
        if let Some(recording) = next.project().recording(clip.source) {
            let store = &next.core.store;
            assert!(store.contains(&media_hash(recording.file)), "{case}");
        }
    }
    next.open();
    assert_eq!(music(next.project()), take, "{case}");
    assert!(next.interrupted_recordings().is_empty(), "{case}");
    assert_eq!(told(&next), Vec::<String>::new(), "{case}");
}

#[test]
fn a_take_that_the_disk_has_not_confirmed_is_offered() {
    for (what, how) in all_kinds() {
        let case = format!("{what:?} {how:?}");
        let mut player = Player::new(what, how);
        player.record();
        player.stop();
        let take = music(player.rig.project());
        let whole = log_length(&player.rig);
        check(&player.rig, whole, Left::InSong, &take, &case);
        check(
            &player.rig,
            length_of_edits(&player.rig) - 3,
            Left::Offered,
            &take,
            &case,
        );
        check(&player.rig, player.on_disk, Left::Offered, &take, &case);
    }
}

#[test]
fn a_take_that_was_undone_at_once_is_not_gone_after_a_cut() {
    for (what, how) in all_kinds() {
        let case = format!("{what:?} {how:?}");
        let mut player = Player::new(what, how);
        player.record();
        player.stop();
        let take = music(player.rig.project());
        let landed = log_length(&player.rig);
        player.rig.undo(UndoScope::Edits).unwrap();
        assert_eq!(music(player.rig.project()), player.before, "{case}");
        let undone = log_length(&player.rig);
        check(&player.rig, undone, Left::UndoneAndOffered, &take, &case);
        check(&player.rig, landed, Left::InSong, &take, &case);
        check(&player.rig, player.on_disk, Left::Offered, &take, &case);
    }
}

#[test]
fn a_cut_right_after_recover_leaves_the_take() {
    for (what, how) in all_kinds() {
        let case = format!("{what:?} {how:?}");
        let mut player = Player::new(what, how);
        player.record();
        player.rig.recording.disk_is_full = true;
        player.rig.stop();
        player.wait(5);
        // Of audio alone, the log takes nothing either, and the file is kept.
        (player.rig).until("it is refused or kept", |s| {
            s.recording.is_refused() || !s.interrupted_recordings().is_empty()
        });
        let mut next = after_a_cut(&player.rig, player.on_disk);
        let _disk = Held::by(&mut next);
        for take in next.interrupted_recordings().to_vec() {
            next.recover_recording(&take.path).unwrap();
        }
        next.until("it is recovered", |s| !s.has_pending_recording());
        let take = music(next.project());
        assert_ne!(take, player.before, "{case}");
        check(&next, log_length(&next), Left::InSong, &take, &case);
        check(&next, player.on_disk, Left::Offered, &take, &case);
    }
}

#[test]
fn a_cut_while_the_song_closes_leaves_the_take() {
    for (what, how) in all_kinds() {
        let case = format!("{what:?} {how:?}");
        let mut player = Player::new(what, how);
        player.record();
        // Before the disk has answered, it is as if it had refused.
        player.disk.answer(false);
        let close = |rig: &mut Rig| {
            let session = &mut **rig;
            session.sounds.end_note_rides(&mut session.core);
            session.recording.close(&mut session.core);
        };
        close(&mut player.rig);
        let take = music(player.rig.project());
        assert_ne!(take, player.before, "{case}");
        check(
            &player.rig,
            log_length(&player.rig),
            Left::InSong,
            &take,
            &case,
        );
        check(&player.rig, player.on_disk, Left::Offered, &take, &case);
        // Closing waits for the answer, and then the copies go.
        player.disk.answer(true);
        close(&mut player.rig);
        assert!(copies(&player.rig).is_empty(), "{case}");
    }
}

#[test]
fn closing_tells_of_a_take_that_is_only_offered_at_the_next_start() {
    let mut player = Player::new(What::Voice, How::Straight);
    player.disk.let_go();
    player.record();
    player.rig.recording.disk_is_full = true;
    let told = player.rig.try_to_close().unwrap_err().to_string();
    assert!(told.contains("could not be put into the project"), "{told}");
    assert!(told.contains(KEPT), "{told}");
    player.rig.open();
    assert_eq!(music(player.rig.project()), player.before);
    assert_eq!(player.rig.interrupted_recordings().len(), 1);

    // Whoever has read it already does not have to read it again.
    player.rig.close();
}

/// A slow disk can take many seconds for the file of a voice, and nobody can stop the music
/// meanwhile.
#[test]
fn closing_stops_the_music_before_it_waits_for_a_file() {
    let mut player = Player::new(What::Voice, How::Straight);
    player.record();
    let files = hold(&player.rig.song().join("files"));
    let session = &mut *player.rig;
    session.recording.end(&mut session.core);
    assert!(session.recording.is_being_written());
    let after = session.playhead();
    player.rig.let_pass(Duration::from_millis(100));
    let moved = player.rig.playhead() - after;
    assert!(moved.abs() < 1., "the music goes on for {moved} ticks");

    drop(files);
    player.disk.answer(true);
    let session = &mut *player.rig;
    session.recording.close(&mut session.core);
    assert_ne!(music(player.rig.project()), player.before);
}

#[test]
fn a_cut_right_after_save_as_leaves_the_take_in_the_old_song() {
    for (what, how) in all_kinds() {
        let case = format!("{what:?} {how:?}");
        let mut player = Player::new(what, how);
        player.record();
        player.stop();
        (0..2).for_each(|_| player.disk.answer(false));
        let copy = player.rig.folder().join("Copy.moss");
        player.rig.save_as(&copy).unwrap();
        let take = music(player.rig.project());
        check(
            &player.rig,
            log_length(&player.rig),
            Left::InSong,
            &take,
            &case,
        );
        check(&player.rig, player.on_disk, Left::Offered, &take, &case);
    }
}

/// The new disk can have room for the song and not for this file, too.
#[test]
fn what_save_as_cannot_copy_can_be_recovered_and_stays_in_the_old_song() {
    for discards in [false, true] {
        let mut player = Player::new(What::Notes, How::Straight);
        player.record();
        player.stop();
        let mut rig = after_a_cut(&player.rig, player.on_disk);
        let old = rig.song();
        let path = rig.interrupted_recordings()[0].path.clone();
        // Moss copies no file that has two names.
        let name = rig.folder().join("second.notes");
        fs::hard_link(&path, &name).unwrap();
        let copy = rig.folder().join("Copy.moss");
        rig.save_as(&copy).unwrap();
        fs::remove_file(name).unwrap();

        if discards {
            rig.discard_recording(&path).unwrap();
        } else {
            rig.recover_recording(&path).unwrap();
            assert_ne!(music(rig.project()), player.before);
        }
        rig.tick();
        assert!(rig.interrupted_recordings().is_empty());
        let (old, _) = Session::open(&old, rig.setup()).unwrap();
        assert_eq!(old.interrupted_recordings().len(), 1, "{discards}");
    }
}

#[test]
fn save_as_that_cannot_open_the_media_folder_keeps_the_original() {
    let mut player = Player::new(What::Notes, How::Straight);
    player.record();
    player.stop();
    let mut next = after_a_cut(&player.rig, player.on_disk);
    let original = next.song();
    let [take] = next.interrupted_recordings() else {
        panic!("expected one interrupted MIDI take");
    };
    let diary = take.path.clone();
    let bytes = fs::read(&diary).unwrap();
    let copy = next.folder().join("Copy.moss");
    crate::session::REPLACE_DIR_BEFORE_OPEN_STORE.set(Some(copy.join("files")));

    let error = next.save_as(&copy).unwrap_err();
    assert!(matches!(error, SessionError::Media(_)), "{error}");
    assert_eq!(next.core.place(), Some(original.as_path()));
    assert_eq!(next.interrupted_recordings()[0].path, diary);
    assert_eq!(fs::read(&diary).unwrap(), bytes);
    assert!(!copy.exists());

    next.save_as(&copy).unwrap();
    assert_eq!(next.core.place(), Some(copy.as_path()));
}

#[test]
fn save_as_waits_for_the_disk_and_leaves_no_copies_behind() {
    let mut player = Player::new(What::Band, How::Straight);
    player.record();
    player.stop();
    player.disk.answer(true);
    let copy = player.rig.folder().join("Copy.moss");
    player.rig.save_as(&copy).unwrap();
    assert!(copies(&player.rig).is_empty());
}

#[test]
fn save_as_keeps_the_original_while_a_disk_retry_is_pending() {
    let mut player = Player::new(What::Notes, How::Straight);
    player.record();
    player.stop();
    player.disk.answer(false);
    player.disk.answer(false);
    let original = player.rig.song();
    let path = player.rig.folder().join("Copy.moss");
    let write = player.rig.prepare_save_as(&path, &BTreeSet::new()).unwrap();
    let mut copy = write().unwrap();

    let session = &mut *player.rig;
    session.recording.copies.disk_is_well(&mut session.core);
    session.recording.look_at_copies(&mut session.core, false);
    assert!(session.recording.copies.is_flushing());
    let result = session.finish_save_as(&mut copy);
    player.disk.let_go();

    assert_eq!(
        result.unwrap_err().to_string(),
        "Moss is still waiting for the original disk. Choose Save As again."
    );
    drop(copy);
    assert_eq!(player.rig.path(), Some(original));
    assert!(!path.exists());
}

#[test]
fn what_the_disk_says_to_the_new_song_is_not_about_the_old_one() {
    let mut player = Player::new(What::Band, How::Straight);
    player.record();
    player.stop();
    let count = copies(&player.rig).len();
    (0..2).for_each(|_| player.disk.answer(false));
    let copy = player.rig.folder().join("Copy.moss");
    player.rig.save_as(&copy).unwrap();
    player.disk.answer(true);
    for _ in 0..8 {
        player.rig.advance(Duration::from_secs(10));
        player.rig.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(copies(&player.rig).len(), count);
}

#[test]
fn a_cut_after_a_full_disk_had_room_again_leaves_the_take() {
    for what in [What::Notes, What::Knob, What::Band] {
        let case = format!("{what:?} after a full disk");
        let mut player = Player::new(what, How::Straight);
        player.record();
        player.rig.recording.disk_is_full = true;
        player.rig.stop();
        player.wait(5);
        for _ in 0..3 {
            player.until("it is refused", |s| s.recording.is_refused());
            player.rig.advance(Duration::from_secs(2));
            player.rig.tick();
        }
        assert_eq!(music(player.rig.project()), player.before, "{case}");
        assert_eq!(player.disk.asked(), 0, "{case}");
        player.rig.recording.disk_is_full = false;
        player.rig.advance(Duration::from_secs(2));
        player.stop();
        let take = music(player.rig.project());
        let whole = log_length(&player.rig);
        check(&player.rig, whole, Left::InSong, &take, &case);
        check(&player.rig, player.on_disk, Left::Offered, &take, &case);
    }
}

/// The song that is opened next is another alternative, and it does not have the take.
#[test]
fn a_take_in_another_alternative_is_not_offered_after_a_cut() {
    let mut player = Player::new(What::Voice, How::Straight);
    let main = player.rig.editor().alternative();
    let slow = player.rig.new_alternative("Slow").unwrap();
    player.rig.open_alternative(main).unwrap();
    player.record();
    player.stop();
    let take = music(player.rig.project());
    player.rig.open_alternative(slow).unwrap();
    assert!(!copies(&player.rig).is_empty());
    let mut next = after_a_cut(&player.rig, log_length(&player.rig));
    assert_eq!(music(next.project()), player.before);
    assert!(next.interrupted_recordings().is_empty());
    next.tick();
    assert!(copies(&next).is_empty());
    next.open_alternative(main).unwrap();
    assert_eq!(music(next.project()), take);
}

/// What an edit writes while the disk is asked waits for the rest of that. So Moss asks when
/// all is written that ends with the take.
#[test]
fn a_flush_begins_after_all_that_stop_writes() {
    let mut player = Player::new(What::Notes, How::Straight);
    let track = player.rig.project().tracks_in_order()[0].id;
    player.rig.hold(Automated::Volume(track), -6.);
    player.record();
    player.stop();
    assert!(
        player
            .rig
            .project()
            .curve(Automated::Volume(track))
            .is_some()
    );
    asks_for_all(&player);

    // A take that was undone while its file was still being finished.
    let mut player = Player::new(What::Voice, How::Straight);
    player.record();
    player.rig.stop();
    player.rig.undo(UndoScope::Edits).unwrap();
    player.wait(5);
    player.until("it is in the history", |s| !s.has_pending_recording());
    player.rig.tick();
    assert_eq!(music(player.rig.project()), player.before);
    asks_for_all(&player);
}

/// What was played without R, and a recording whose copy could not be made. Nothing else has
/// them, so Moss asks at once.
#[test]
fn the_disk_is_also_asked_for_a_take_without_a_safety_copy() {
    for is_captured in [true, false] {
        let mut player = Player::new(What::Notes, How::Straight);
        match is_captured {
            true => {
                player.rig.play();
                player.perform(2);
                player.rig.capture_midi().unwrap();
            }
            false => {
                let unfinished = player.rig.song().join("unfinished");
                if unfinished.exists() {
                    fs::remove_dir_all(&unfinished).unwrap();
                }
                fs::write(unfinished, "in the way").unwrap();
                player.record();
                player.stop();
            }
        }
        player.rig.tick();
        asks_for_all(&player);
        player.answer(false);
        assert_eq!(told(&player.rig), [REFUSED]);
        player.rig.advance(Duration::from_secs(11));
        player.rig.tick();
        player.answer(true);
        player.rig.advance(Duration::from_secs(100));
        player.rig.tick();
        assert_eq!(player.disk.lengths().len(), 2);
    }
}

/// Moss may have crashed after a flush that failed, and the next one says nothing about that. So
/// the next start writes the log again before the last copy of a take goes.
#[test]
fn a_copy_that_is_found_stays_until_the_log_is_written_again() {
    let mut player = Player::new(What::Notes, How::Straight);
    player.record();
    player.stop();
    let left = player.rig.folder().join("left");
    let unfinished = player.rig.song().join("unfinished");
    copy_folder(&unfinished, &left);
    player.answer(true);
    let confirmed = log_length(&player.rig);
    let track = player.rig.project().tracks_in_order()[0].id;
    player.rig.edit(|e| e.rename_track(track, "Organ")).unwrap();
    copy_folder(&left, &unfinished);

    // The system has thrown away what the disk had refused.
    let log = player.rig.song().join("changes.log");
    let whole = fs::read(&log).unwrap();
    let put = |bytes: &[u8]| {
        let mut file = File::options().write(true).open(&log).unwrap();
        file.seek(SeekFrom::Start(confirmed)).unwrap();
        file.write_all(bytes).unwrap();
    };
    let end = &whole[confirmed as usize..];
    put(&vec![0; end.len()]);
    let session = &mut *player.rig;
    session.recording.open(&mut session.core);
    player.answer(true);
    assert_eq!(copies(&player.rig).len(), 1);
    let told = told(&player.rig);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains(LOST), "{told:?}");
    put(end);
    player.rig.advance(Duration::from_secs(11));
    player.rig.tick();
    player.answer(true);
    assert!(copies(&player.rig).is_empty());
}

#[test]
fn a_copy_that_outlives_the_flush_goes_without_a_word() {
    for (what, how) in all_kinds() {
        let case = format!("{what:?} {how:?}");
        let mut player = Player::new(what, how);
        player.record();
        player.stop();
        let take = music(player.rig.project());
        let left = player.rig.folder().join("left");
        let unfinished = player.rig.song().join("unfinished");
        copy_folder(&unfinished, &left);
        player.answer(true);
        assert!(copies(&player.rig).is_empty(), "{case}");
        let whole = log_length(&player.rig);
        check(&player.rig, whole, Left::InSong, &take, &case);
        // The disk had not written yet that it is gone.
        copy_folder(&left, &unfinished);
        check(&player.rig, whole, Left::InSong, &take, &case);
        // Nor that the audio file has its name.
        remove_audio(&player.rig);
        check(&player.rig, whole, Left::InSong, &take, &case);
    }
}

/// The power has gone just after a voice has landed. The song has only the first half of its
/// audio file, and the safety copy is whole. Returns both files.
fn left_with_half_a_voice() -> (Rig, FileHash, PathBuf, PathBuf) {
    let mut player = Player::new(What::Voice, How::Straight);
    player.record();
    player.stop();
    let project = player.rig.project();
    let clip = project.clips().next().unwrap();
    let file = project.recording(clip.source).unwrap().file;
    let audio = player.rig.core.store.path(&media_hash(file)).unwrap();
    let next = left_by_a_cut(&player.rig, log_length(&player.rig));
    // That has asked the disk already and removed the copy.
    let unfinished = Path::new("Song.moss/unfinished");
    let copies_of_player = player.rig.folder().join(unfinished);
    copy_folder(&copies_of_player, &next.folder().join(unfinished));
    let audio = next.song().join("files").join(audio.file_name().unwrap());
    let half = File::options().write(true).open(&audio).unwrap();
    half.set_len(half.metadata().unwrap().len() / 2).unwrap();
    let mut copies = copies(&next).into_iter();
    let copy = copies.find(|it| it.extension().is_some_and(|it| it == "caf"));
    (next, file, audio, copy.unwrap())
}

#[test]
fn half_an_audio_file_in_the_song_is_replaced_before_its_copy_goes() {
    let (mut next, file, ..) = left_with_half_a_voice();
    next.open();
    let disk = Held::by(&mut next);
    wait_for_message([&mut next], "the disk is asked", |_| {
        disk.waits_for_an_answer()
    });
    assert!(!next.core.store.verify(&media_hash(file)).unwrap());
    disk.answer(true);
    wait_for_message([&mut next], "Moss knows", |[rig]| {
        !rig.recording.copies.is_flushing()
    });
    assert!(next.core.store.verify(&media_hash(file)).unwrap());
    assert!(copies(&next).is_empty());
    assert_eq!(next.project().clips().count(), 1);
    assert!(next.interrupted_recordings().is_empty());
}

#[test]
fn a_take_with_half_its_audio_file_plays_again() {
    let (mut next, file, ..) = left_with_half_a_voice();
    next.open();
    let disk = Held::by(&mut next);
    wait_for_message([&mut next], "Moss cannot read half a file", |[rig]| {
        rig.file_state(file) == FileState::Damaged && disk.waits_for_an_answer()
    });
    disk.answer(true);
    wait_for_message([&mut next], "the whole file is there", |[rig]| {
        rig.file_state(file) == FileState::Ready
    });
    next.play_from(BAR + BEAT + BEAT / 2);
    assert!(peak(&next.play_for(Duration::from_millis(250))) > 0.01);
}

#[cfg(unix)]
#[test]
fn the_copy_stays_if_half_an_audio_file_cannot_be_replaced() {
    use std::os::unix::fs::PermissionsExt;

    let (mut next, file, audio, copy) = left_with_half_a_voice();
    let whole = fs::read(&copy).unwrap();
    let files = audio.parent().unwrap();
    let allow = |mode| fs::set_permissions(files, fs::Permissions::from_mode(mode)).unwrap();
    next.open();
    let disk = Held::by(&mut next);
    allow(0o555);
    disk.answer(true);
    wait_for_message([&mut next], "the disk refuses", |[rig]| {
        told(rig) == [REFUSED]
    });
    allow(0o755);
    assert_eq!(fs::read(&copy).unwrap(), whole);

    next.advance(Duration::from_secs(11));
    disk.answer(true);
    wait_for_message([&mut next], "Moss has tried again", |[rig]| {
        copies(rig).is_empty()
    });
    assert!(next.core.store.verify(&media_hash(file)).unwrap());
}

/// Before Save As, Moss waits for the disk, and that can bring back an audio file whose name a
/// power cut has taken. If the song stays here after all, it must hear of it.
#[test]
fn a_file_that_comes_back_before_save_as_fails_is_there_at_once() {
    let mut player = Player::new(What::Voice, How::Straight);
    player.record();
    player.stop();
    let project = player.rig.project();
    let mut files = project
        .clips()
        .filter_map(|clip| project.recording(clip.source));
    let file = files.next().unwrap().file;
    let mut next = left_by_a_cut(&player.rig, log_length(&player.rig));
    let unfinished = Path::new("Song.moss/unfinished");
    let copies = player.rig.folder().join(unfinished);
    copy_folder(&copies, &next.folder().join(unfinished));
    remove_audio(&next);
    next.open();
    let disk = Held::by(&mut next);
    wait_for_message([&mut next], "Moss has looked for the voice", |[rig]| {
        let has_looked = rig.changes.iter().any(|it| it.files.contains(&file));
        has_looked && rig.file_state(file) == FileState::Missing
    });
    disk.answer(true);
    let is_taken = next.song();
    next.save_as(&is_taken).unwrap_err();
    assert!(next.core.store.contains(&media_hash(file)));
    assert!(next.tick().files.contains(&file));
    assert_ne!(next.file_state(file), FileState::Missing);
}

#[test]
fn a_disk_that_refuses_costs_no_copy_and_moss_says_it_once() {
    for (what, how) in all_kinds() {
        let case = format!("{what:?} {how:?}");
        let mut player = Player::new(what, how);
        player.record();
        player.stop();
        let take = music(player.rig.project());
        let count = copies(&player.rig).len();
        // Each try writes the end of the log once more, so there are fewer and fewer.
        for (nth, pause) in (1..).zip([10, 20]) {
            player.answer(false);
            assert_eq!(copies(&player.rig).len(), count, "{case}");
            assert_eq!(told(&player.rig), [REFUSED], "{case}");
            let on_disk = player.on_disk;
            check(&player.rig, on_disk, Left::Offered, &take, &case);
            player.rig.advance(Duration::from_secs(pause - 1));
            player.rig.tick();
            assert_eq!(player.disk.lengths().len(), nth, "{case}");
            player.rig.advance(Duration::from_secs(2));
            player.rig.tick();
        }
        player.answer(true);
        assert!(copies(&player.rig).is_empty(), "{case}");
        assert_eq!(player.disk.asked(), 3, "{case}");
        check(
            &player.rig,
            log_length(&player.rig),
            Left::InSong,
            &take,
            &case,
        );
    }
}

#[test]
fn many_takes_in_a_row_ask_for_two_flushes() {
    let mut player = Player::new(What::Notes, How::Straight);
    let mut lengths = Vec::new();
    for nth in 1..=5 {
        player.record();
        player.stop();
        lengths.push(log_length(&player.rig));
        assert_eq!(copies(&player.rig).len(), nth);
    }
    let all = music(player.rig.project());
    // The first flush is only about the first take.
    player.answer(true);
    assert!(!copies(&player.rig).is_empty());
    let mut next = after_a_cut(&player.rig, lengths[0]);
    assert_eq!(next.interrupted_recordings().len(), 4);
    for take in next.interrupted_recordings().to_vec() {
        next.recover_recording(&take.path).unwrap();
    }
    let notes = |rig: &Rig| {
        let track = rig.project().tracks_in_order()[0].id;
        rig.project().performance(track).notes.len()
    };
    assert_eq!(notes(&next), notes(&player.rig));
    player.answer(true);
    assert!(copies(&player.rig).is_empty());
    assert_eq!(player.disk.asked(), 2);
    let whole = log_length(&player.rig);
    check(&player.rig, whole, Left::InSong, &all, "five takes");
}

/// Of a file without its last lines, the rest is offered.
#[test]
fn a_safety_copy_that_is_not_whole_is_still_offered() {
    let mut player = Player::new(What::Notes, How::Straight);
    player.record();
    player.stop();
    for path in copies(&player.rig) {
        let file = File::options().write(true).open(&path).unwrap();
        let length = file.metadata().unwrap().len();
        file.set_len(length * 2 / 3).unwrap();
    }
    let mut next = after_a_cut(&player.rig, player.on_disk);
    let path = next.interrupted_recordings()[0].path.clone();
    next.recover_recording(&path).unwrap();
    let track = next.project().tracks_in_order()[0].id;
    let notes = next.project().performance(track).notes.len();
    assert!((3..10).contains(&notes), "{notes}");
    // With the whole log, the short copy does not count.
    let take = music(player.rig.project());
    let whole = log_length(&player.rig);
    check(&player.rig, whole, Left::InSong, &take, "a short copy");
}

/// The system can keep all of a safety copy in memory, too, and the note beside a voice, which
/// says where it belongs. So Moss asks the disk for them while the recording runs.
#[test]
fn a_cut_costs_a_recording_only_its_end() {
    for (what, count) in [(What::Notes, 1), (What::Voice, 1), (What::Band, 3)] {
        let mut player = Player::new(what, How::Straight);
        player.rig.seek(BAR);
        player.record();
        let is = |path: &Path, kind: &str| path.extension().is_some_and(|it| it == kind);
        let mut files = copies(&player.rig);
        files.retain(|path| ["notes", "caf", "txt"].iter().any(|kind| is(path, kind)));
        // The thread that writes the audio file reads the real clock.
        player.until("half a megabyte of voice is written", |_| {
            let mut voices = files.iter().filter(|path| is(path, "caf"));
            voices.all(|path| fs::metadata(path).unwrap().len() > 500_000)
        });
        // The disk may be busy with less. After that, a second passes.
        for ticks in [110, 0] {
            player.until("the disk has it", |s| !s.recording.copies.is_syncing());
            player.wait(ticks);
        }
        player.stop();
        let unfinished = player.rig.song().join("unfinished");
        assert!(player.disk.has_name_of(&unfinished), "{what:?}");
        for path in files {
            assert!(player.disk.has_name_of(&path), "{path:?}");
            let synced = player.disk.length_of(&path);
            let file = File::options().write(true).open(path).unwrap();
            file.set_len(synced).unwrap();
        }
        let mut next = after_a_cut(&player.rig, player.on_disk);
        let offered = next.interrupted_recordings().to_vec();
        assert_eq!(offered.len(), count, "{what:?}");
        for take in offered {
            next.recover_recording(&take.path).unwrap();
        }
        next.until("it is recovered", |s| !s.has_pending_recording());
        let tracks = player.rig.project().tracks_in_order().len();
        assert_eq!(next.project().tracks_in_order().len(), tracks, "{what:?}");
        for track in next.project().tracks_in_order() {
            match track.kind {
                TrackKind::Audio => {
                    let clip = next.project().clips_on(track.id).next().unwrap();
                    assert_eq!(clip.start, BAR, "{what:?}");
                    assert!(clip.length >= 5 * BEAT, "{what:?}");
                }
                _ => {
                    let notes = next.project().performance(track.id).notes.len();
                    assert!(notes >= 5, "{what:?}: {notes}");
                }
            }
        }
    }
}

/// The system can also keep in memory for long that another alternative was opened.
#[test]
fn an_interrupted_recording_comes_back_in_the_alternative_where_it_was_played() {
    let mut player = Player::new(What::Notes, How::Straight);
    let main = player.rig.editor().alternative();
    let slow = player.rig.new_alternative("Slow").unwrap();
    player.rig.open_alternative(main).unwrap();
    player.rig.save().unwrap();
    player.rig.open_alternative(slow).unwrap();
    player.record();
    player.until("the disk has it", |s| !s.recording.copies.is_syncing());

    let mut next = after_a_cut(&player.rig, confirmed(&player.rig));
    assert_eq!(next.editor().alternative(), slow);
    let path = next.interrupted_recordings()[0].path.clone();
    next.recover_recording(&path).unwrap();
    assert_ne!(music(next.project()), player.before);
    next.open_alternative(main).unwrap();
    assert_eq!(music(next.project()), player.before);
}

/// Nobody finds a file whose name is gone, whatever is in it.
#[test]
fn a_disk_that_refuses_the_names_once_is_asked_again() {
    // The first folder has the files, and the second one the name of the first.
    for (refused, asked) in [(0, 2), (1, 4), (2, 4), (3, 6)] {
        let mut player = Player::new(What::Notes, How::Straight);
        let disk = player.disk.0.clone();
        disk.state.lock().unwrap().refused_folders = refused;
        player.record();
        for _ in 0..4 {
            player.until("the disk has it", |s| !s.recording.copies.is_syncing());
            player.wait(110);
        }
        player.until("the disk has it", |s| !s.recording.copies.is_syncing());
        let unfinished = player.rig.song().join("unfinished");
        let files = copies(&player.rig);
        assert_eq!(files.len(), 1);
        assert!(disk.has_name_of(&unfinished), "{refused}");
        assert!(disk.has_name_of(&files[0]), "{refused}");
        // Once it has them, only what is in the files is new.
        assert_eq!(disk.state.lock().unwrap().asked_for_folders, asked);
    }
}

/// Notes get into the song together with the voices that were recorded with them. Until these
/// have arrived, only the safety copies have what was played last.
#[test]
fn the_disk_is_asked_again_for_notes_that_wait_for_a_voice() {
    let mut player = Player::new(What::Band, How::Straight);
    player.record();
    let mut files = copies(&player.rig);
    files.retain(|path| path.extension().is_some_and(|it| it == "notes"));
    assert_eq!(files.len(), 2);
    // The microphone keeps its last samples for now, and no second passes.
    player.rig.stop();
    let disk = player.disk.0.clone();
    player.until("the disk has all notes", |s| {
        assert!(s.has_pending_recording());
        let length = |path: &Path| fs::metadata(path).unwrap().len();
        files
            .iter()
            .all(|path| disk.length_of(path) == length(path))
    });
}

/// Shares the song with somebody else, who has all of it then. The disk has it, too, and only
/// later takes its time.
fn share(player: &mut Player) -> (Rc<TestServer>, Rig) {
    let disk = player.rig.recording.copies.disk.take();
    let server = TestServer::start();
    player.rig.use_server(&server);
    player.rig.share().unwrap();
    let invite = player.rig.sharing().invite.clone().unwrap();
    let mut partner = Rig::without_project("Carla");
    partner.use_server(&server);
    partner.join(&invite);
    let track = player.rig.project().tracks_in_order()[0].id;
    let add = |e: &mut moss_project_model::Editor| e.add_midi_clip(track, 8 * BAR, BAR, "");
    player.rig.edit(add).unwrap();
    player.before = music(player.rig.project());
    send_to(player, &mut partner, &player.before.clone());
    player.until("the server has all", |s| {
        s.editor().unsent().next().is_none()
    });
    player.on_disk = log_length(&player.rig);
    // The next edit does not wait for the pause after the last flush.
    player.rig.advance(Duration::from_millis(300));
    player.rig.recording.copies.disk = disk;
    (server, partner)
}

/// Waits until the partner has this. No time passes for the devices.
fn send_to(player: &mut Player, partner: &mut Rig, song: &[String]) {
    wait_for_message([&mut player.rig, partner], "the song", |[_, partner]| {
        music(partner.project()) == song
    });
}

/// The partner has this, and gets nothing else.
fn stays(player: &mut Player, partner: &mut Rig, song: &[String]) {
    stays_in(&mut player.rig, partner, song);
}

fn stays_in(rig: &mut Rig, partner: &mut Rig, song: &[String]) {
    for _ in 0..20 {
        rig.tick();
        partner.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(music(partner.project()), song);
}

/// If the power goes before the disk has the take, it is offered here. Then nobody else may
/// have it already.
#[test]
fn the_others_get_a_take_when_the_disk_has_it_or_takes_too_long() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut partner) = share(&mut player);
    let second = Duration::from_secs(1);
    let mut songs = Vec::new();
    // The first flush is only about the first take. The second one follows a second later.
    for _ in 0..2 {
        player.rig.record().unwrap();
        player.perform(2);
        player.stop();
        songs.push(music(player.rig.project()));
    }
    let before = player.before.clone();
    stays(&mut player, &mut partner, &before);
    player.rig.advance(second);
    send_to(&mut player, &mut partner, &songs[0]);
    stays(&mut player, &mut partner, &songs[0]);
    player.rig.advance(second);
    send_to(&mut player, &mut partner, &songs[1]);
    // The thread can begin late on a busy computer.
    let disk = player.disk.0.clone();
    player.until("the disk is asked", |_| disk.asked() == 1);

    // As soon as the disk has one, it does not wait for the next.
    player.answer(true);
    player.answer(true);
    let take = |player: &mut Player| {
        player.rig.record().unwrap();
        player.perform(1);
        player.stop();
        music(player.rig.project())
    };
    let first = take(&mut player);
    // The disk can still be busy with what Moss has written by itself, see `length_of_edits`.
    while !player.rig.recording.copies.has_asked_for_takes() {
        player.answer(true);
    }
    let second = take(&mut player);
    player.answer(true);
    send_to(&mut player, &mut partner, &first);
    stays(&mut player, &mut partner, &first);
    player.disk.let_go();
    send_to(&mut player, &mut partner, &second);
}

#[test]
fn the_others_get_a_take_from_somebody_who_leaves_right_after_it() {
    for saves_a_copy in [false, true] {
        let mut player = Player::new(What::Notes, How::Straight);
        let (_server, mut partner) = share(&mut player);
        player.rig.record().unwrap();
        player.perform(2);
        player.stop();
        let take = music(player.rig.project());
        player.disk.let_go();
        if saves_a_copy {
            let copy = player.rig.folder().join("Copy.moss");
            player.rig.save_as_confirmed(&copy, true).unwrap();
        } else {
            player.rig.stop_sharing().unwrap();
        }
        send_to(&mut player, &mut partner, &take);
    }
}

/// How much of the log the disk has.
fn confirmed(rig: &Rig) -> u64 {
    rig.editor().folder().unwrap().confirmed()
}

/// Whoever starts again after a power cut decides about crossed edits once more. The others must
/// not have an answer that this computer has lost, nor an edit of its own that it takes for one
/// of somebody else when it comes back.
#[test]
fn the_server_never_has_more_than_the_disk() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (server, mut carla) = share(&mut player);
    let disk = player.disk.0.clone();
    let split = |rig: &mut Rig, at: Ticks| {
        let clips: Vec<_> = rig.project().clips().map(|clip| clip.id).collect();
        rig.edit(|e| e.split_clips(&clips, at)).unwrap();
    };
    let has_all = |rig: &Rig| rig.editor().unsent().next().is_none();
    // How long the log was when it had each change that was made here.
    let mut ends = BTreeMap::new();
    for round in 1..12 {
        // Neither knows of the other, and the later cut has to be made again.
        let at = 8 * BAR + round * BAR / 12;
        match round % 2 {
            0 => split(&mut player.rig, at),
            _ => split(&mut carla, at),
        }
        std::thread::sleep(Duration::from_millis(2));
        match round % 2 {
            0 => split(&mut carla, at + BAR / 24),
            _ => split(&mut player.rig, at + BAR / 24),
        }
        let mut step = 0;
        let both = [&mut player.rig, &mut carla];
        wait_for_message(both, "both cuts are there", |[anna, carla]| {
            let length = log_length(anna);
            for change in anna.editor().unsent() {
                ends.entry(change.id).or_insert(length);
            }
            for entry in carla.editor().history() {
                if let Some(end) = ends.get(&entry.id) {
                    let on_disk = confirmed(anna);
                    assert!(*end <= on_disk, "{round} {step} {entry:?}: {end} {on_disk}");
                }
            }
            // It takes its time, but answers within two seconds. While its thread is busy, no
            // time passes for Moss, or a slow computer would make a slow disk of it.
            if !anna.recording.copies.is_flushing() || disk.waits_for_an_answer() {
                anna.advance(Duration::from_millis(1));
                if disk.waits_for_an_answer() && (round + step) % 7 == 0 {
                    disk.answer(true);
                }
            }
            step += 1;
            let is_same = music(anna.project()) == music(carla.project());
            step >= 20 && has_all(anna) && has_all(carla) && is_same
        });
        player.rig.advance(Duration::from_millis(300));
    }
    let history = player.rig.editor().history();
    let mut settled = history.iter().filter(|entry| entry.is_take_back());
    assert!(
        settled.any(|entry| ends.contains_key(&entry.id)),
        "Moss has settled nothing here"
    );

    // Everybody has all of it. The disk does not get the last edit.
    let song = music(carla.project());
    let track = player.rig.project().tracks_in_order()[0].id;
    player.rig.edit(|e| e.rename_track(track, "Organ")).unwrap();
    stays(&mut player, &mut carla, &song);
    let mut next = left_by_a_cut(&player.rig, confirmed(&player.rig));
    // A computer without power says nothing more.
    player.rig.sharing.close(None);
    drop(player);
    next.use_server(&server);
    next.open();
    wait_for_message([&mut next, &mut carla], "both have the same", |[a, b]| {
        a.sharing().status == SharingStatus::Connected && has_all(a) && has_all(b)
    });
    stays_in(&mut next, &mut carla, &song);
    assert_ne!(carla.project().track(track).unwrap().name, "Organ");
}

/// Adds an empty region, and gives the song with it.
fn edit(player: &mut Player, bar: Ticks) -> Vec<String> {
    let track = player.rig.project().tracks_in_order()[0].id;
    let add = |e: &mut moss_project_model::Editor| e.add_midi_clip(track, bar * BAR, BAR, "");
    player.rig.edit(add).unwrap();
    music(player.rig.project())
}

/// It counts once, and so does each render that Moss has made meanwhile: a region gets one when
/// nobody has changed it for a second.
#[track_caller]
fn one_edit_is_unsent(rig: &Rig) {
    let unsent: Vec<_> = rig.editor().unsent().map(|it| it.label.as_str()).collect();
    let edits = unsent.iter().filter(|label| !label.starts_with("Render "));
    assert_eq!(edits.count(), 1, "{unsent:?}");
    assert_eq!(rig.sharing().unsent, unsent.len(), "{unsent:?}");
}

/// A render that is ready during a flush is for the next one. That comes after a pause, so the
/// clock has to go on here.
fn until_all_is_sent(player: &mut Player, partner: &mut Rig) {
    let both = [&mut player.rig, partner];
    crate::support::until(both, "both have all", |[rig, partner]| {
        rig.sharing().unsent == 0 && rig.editor().document() == partner.editor().document()
    });
}

/// The built-in instrument makes no background edits for plug-in settings or renders.
fn share_with_synth() -> (Player, Rc<TestServer>, Rig) {
    let mut player = Player::new(What::Notes, How::Straight);
    let track = player.rig.project().tracks_in_order()[0].id;
    let slot = player.rig.project().instrument(track).unwrap().id;
    player.rig.edit(|e| e.remove_slot(slot)).unwrap();
    player
        .rig
        .insert_instrument(track, crate::Instrument::Synth)
        .unwrap();
    let (server, partner) = share(&mut player);
    (player, server, partner)
}

#[test]
fn the_others_get_an_edit_from_a_slow_disk_after_two_seconds() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut partner) = share(&mut player);
    let before = player.before.clone();
    let song = edit(&mut player, 9);
    stays(&mut player, &mut partner, &before);
    player.rig.advance(Duration::from_millis(1900));
    stays(&mut player, &mut partner, &before);
    // Later ones have their own two seconds.
    let next = edit(&mut player, 10);
    player.rig.tick();
    player.rig.advance(Duration::from_millis(200));
    send_to(&mut player, &mut partner, &song);
    stays(&mut player, &mut partner, &song);
    player.rig.advance(Duration::from_millis(1900));
    send_to(&mut player, &mut partner, &next);
    // It was asked for nothing else meanwhile, and nobody has recorded anything.
    player.answer(false);
    assert_eq!(told(&player.rig), Vec::<String>::new());
    player.rig.advance(Duration::from_secs(11));
    player.rig.tick();
    player.answer(true);
    assert_eq!(player.disk.asked(), 2);
}

#[test]
fn a_disk_that_keeps_refusing_shared_edits_is_reported_once() {
    let (mut player, _server, _partner) = share_with_synth();
    edit(&mut player, 9);
    player.answer(false);
    assert!(told(&player.rig).is_empty());

    player.rig.core.editor.folder_mut().unwrap().break_log();
    assert!(player.rig.save().is_err());
    player.rig.core.editor.folder_mut().unwrap().mend_log();

    for (bar, pause) in [(10, 11), (11, 21)] {
        edit(&mut player, bar);
        player.rig.advance(Duration::from_secs(pause));
        player.answer(false);
        assert_eq!(told(&player.rig), [EDITS_REFUSED]);
    }
}

#[test]
fn shared_edits_can_warn_again_after_the_disk_has_recovered() {
    for saves in [true, false] {
        let (mut player, _server, _partner) = share_with_synth();
        edit(&mut player, 9);
        player.answer(false);
        player.rig.advance(Duration::from_secs(11));
        player.answer(false);
        assert_eq!(told(&player.rig), [EDITS_REFUSED]);

        if saves {
            player.rig.save().unwrap();
        } else {
            player.rig.advance(Duration::from_secs(21));
            player.answer(true);
        }
        player.rig.advance(Duration::from_millis(300));
        player.rig.tick();
        assert!(!player.rig.recording.copies.is_flushing());
        assert_eq!(told(&player.rig), [EDITS_REFUSED]);

        edit(&mut player, 10);
        player.answer(false);
        assert_eq!(told(&player.rig), [EDITS_REFUSED]);
        player.rig.advance(Duration::from_secs(11));
        player.answer(false);
        assert_eq!(told(&player.rig), [EDITS_REFUSED, EDITS_REFUSED]);
    }
}

/// While its log is damaged, the server says no to everybody. When its owner has put it back,
/// the disk here still decides whether the others can have the edit already.
#[test]
fn an_edit_that_waits_for_the_disk_outlasts_a_server_that_says_no() {
    #[derive(Clone, Copy, Debug)]
    enum Disk {
        SaysYesMeanwhile,
        TakesTooLongMeanwhile,
        SaysYesAfterwards,
    }
    for disk in [
        Disk::SaysYesMeanwhile,
        Disk::TakesTooLongMeanwhile,
        Disk::SaysYesAfterwards,
    ] {
        let mut player = Player::new(What::Notes, How::Straight);
        let (server, mut partner) = share(&mut player);
        let before = player.before.clone();
        let song = edit(&mut player, 9);
        stays(&mut player, &mut partner, &before);

        let mut whole = Vec::new();
        server.meanwhile(|project| {
            let log = project.join("changes");
            whole = fs::read(&log).unwrap();
            let mut damaged = whole.clone();
            damaged[20] ^= 1;
            fs::write(log, damaged).unwrap();
        });
        let both = [&mut player.rig, &mut partner];
        wait_for_message(both, "the server says no", |rigs| {
            let is_no = |rig: &Rig| matches!(rig.sharing().status, SharingStatus::Refused(_));
            rigs.iter().all(|rig| is_no(rig))
        });
        match disk {
            Disk::SaysYesMeanwhile => player.answer(true),
            Disk::TakesTooLongMeanwhile => drop(player.rig.advance(Duration::from_secs(3))),
            Disk::SaysYesAfterwards => {}
        }
        player.rig.tick();
        one_edit_is_unsent(&player.rig);

        server.meanwhile(|project| fs::write(project.join("changes"), whole).unwrap());
        for rig in [&mut player.rig, &mut partner] {
            rig.begin_share().unwrap();
        }
        let both = [&mut player.rig, &mut partner];
        wait_for_message(both, "both are there again", |rigs| {
            let is_there = |rig: &Rig| rig.sharing().status == SharingStatus::Connected;
            rigs.iter().all(|rig| is_there(rig))
        });
        if matches!(disk, Disk::SaysYesAfterwards) {
            stays(&mut player, &mut partner, &before);
            player.answer(true);
        }
        send_to(&mut player, &mut partner, &song);
        until_all_is_sent(&mut player, &mut partner);
    }
}

/// Until Moss has asked it again, the others get each edit late, and have it before the disk.
#[test]
fn a_disk_that_is_well_again_is_soon_asked_for_edits() {
    for saves in [false, true] {
        let mut player = Player::new(What::Notes, How::Straight);
        let (_server, mut partner) = share(&mut player);
        edit(&mut player, 9);
        // For more than ten minutes it refuses.
        for nth in 1..=20 {
            player.rig.tick();
            assert_eq!(player.disk.lengths().len(), nth);
            player.answer(false);
            player.rig.advance(Duration::from_secs(41));
        }
        player.rig.tick();
        player.answer(false);
        player.disk.let_go();
        match saves {
            true => player.rig.save().unwrap(),
            false => drop(player.rig.advance(Duration::from_secs(41))),
        }
        player.rig.tick();
        player.until("it has said yes", |s| !s.recording.copies.is_flushing());
        player.rig.advance(Duration::from_millis(300));
        let song = edit(&mut player, 10);
        let length = log_length(&player.rig);
        // No time passes, so nothing goes out without its word.
        send_to(&mut player, &mut partner, &song);
        assert!(confirmed(&player.rig) >= length);
    }
}

/// What the disk has just done for Command-S is newer than that.
#[test]
fn a_refusal_from_before_command_s_is_no_reason_to_wait() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut partner) = share(&mut player);
    edit(&mut player, 9);
    player.rig.tick();
    let disk = player.disk.0.clone();
    player.until("the disk is asked", |_| disk.waits_for_an_answer());
    disk.answer(false);
    disk.let_go();
    player.rig.save().unwrap();
    player.until("Moss knows", |s| !s.recording.copies.is_flushing());
    let song = edit(&mut player, 10);
    player.rig.advance(Duration::from_millis(300));
    // No time passes, so nothing goes out without its word.
    send_to(&mut player, &mut partner, &song);
}

#[test]
fn command_s_releases_edits_while_an_older_flush_is_pending() {
    for confirms in [false, true] {
        let (mut player, _server, mut partner) = share_with_synth();
        let first = edit(&mut player, 9);
        player.answer(false);
        player.rig.advance(Duration::from_secs(11));
        let song = edit(&mut player, 10);
        let disk = player.disk.0.clone();
        player.until("the disk is asked", |_| disk.waits_for_an_answer());
        send_to(&mut player, &mut partner, &first);
        assert!(player.rig.recording.held_back(&player.rig.core).is_some());

        player.rig.save().unwrap();
        send_to(&mut player, &mut partner, &song);
        assert!(disk.waits_for_an_answer());

        player.answer(confirms);
        player.rig.advance(Duration::from_millis(300));
        player.rig.tick();
        assert!(!player.rig.recording.copies.is_flushing());
        assert!(told(&player.rig).is_empty());

        let song = edit(&mut player, 11);
        player.answer(true);
        send_to(&mut player, &mut partner, &song);
    }
}

#[test]
fn command_s_leaves_a_take_waiting_for_its_own_flush() {
    let (mut player, _server, mut partner) = share_with_synth();
    let before = player.before.clone();
    player.rig.record().unwrap();
    player.perform(2);
    player.stop();
    let song = music(player.rig.project());
    let disk = player.disk.0.clone();
    player.until("the disk is asked", |_| disk.waits_for_an_answer());

    player.rig.save().unwrap();
    player.rig.tick();
    assert!(player.rig.recording.held_back(&player.rig.core).is_some());
    assert_eq!(copies(&player.rig).len(), 1);
    stays(&mut player, &mut partner, &before);
    player.answer(true);
    player.rig.advance(Duration::from_millis(300));
    player.rig.tick();
    assert!(!player.rig.recording.copies.is_flushing());
    send_to(&mut player, &mut partner, &song);
}

/// While the disk writes, the window waits with the next edit. So a slow one gets more rest.
#[test]
fn a_slow_disk_is_asked_less_often() {
    let millis = Duration::from_millis;
    for (takes, pause) in [(0, 250), (60, 600), (500, 1000)] {
        let mut player = Player::new(What::Notes, How::Straight);
        let (_server, _partner) = share(&mut player);
        edit(&mut player, 9);
        player.rig.tick();
        player.rig.advance(millis(takes));
        player.answer(true);
        edit(&mut player, 10);
        // The clock moves in steps of ten milliseconds.
        player.rig.advance(millis(pause - takes - 50));
        player.rig.tick();
        assert_eq!(player.disk.lengths().len(), 1, "{takes}");
        player.rig.advance(millis(100));
        player.rig.tick();
        assert_eq!(player.disk.lengths().len(), 2, "{takes}");
    }
}

/// Whether Moss has taken back an edit by itself.
fn is_settled(rig: &Rig) -> bool {
    let history = rig.editor().history();
    history.iter().any(|entry| entry.is_take_back())
}

/// Both cut the same region, and neither knows of the other. The server has Carla’s cut first,
/// so Moss here makes the other one again with the next tick. The disk has both cuts.
fn cross(player: &mut Player, carla: &mut Rig) {
    let clip = player.rig.project().clips().next().unwrap().id;
    let split = |rig: &mut Rig, at: Ticks| rig.edit(|e| e.split_clips(&[clip], at)).unwrap();
    split(carla, 8 * BAR + BEAT);
    std::thread::sleep(Duration::from_millis(2));
    split(&mut player.rig, 8 * BAR + 2 * BEAT);
    let has_all = |rig: &Rig| rig.editor().unsent().next().is_none();
    wait_for_message([carla], "the server has hers", |[carla]| has_all(carla));
    player.rig.tick();
    player.answer(true);
    wait_for_message([carla], "both know both", |[carla]| {
        let session = &mut *player.rig;
        session.sharing.receive(&mut session.core);
        has_all(&player.rig) && carla.editor().seen() == player.rig.editor().seen()
    });
    assert!(!is_settled(&player.rig));
    player.rig.advance(Duration::from_millis(300));
}

/// The next start knows nothing of it, and neither do the others.
#[test]
fn crossed_edits_end_in_the_same_song_after_a_cut() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (server, mut carla) = share(&mut player);
    cross(&mut player, &mut carla);
    let before = music(carla.project());
    player.rig.tick();
    let song = music(player.rig.project());
    assert!(is_settled(&player.rig));
    assert_ne!(song, before);
    stays(&mut player, &mut carla, &before);
    let mut next = left_by_a_cut(&player.rig, confirmed(&player.rig));
    // A computer without power says nothing more.
    player.rig.sharing.close(None);
    drop(player);
    next.use_server(&server);
    next.open();
    wait_for_message([&mut next, &mut carla], "both have it", |rigs| {
        rigs.iter().all(|rig| music(rig.project()) == song)
    });
    assert!(is_settled(&carla));
}

/// What Moss has settled is in the song, but a full disk does not take it. Then a flush says
/// nothing about it.
#[test]
fn a_flush_does_not_confirm_what_a_full_disk_has_refused() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut carla) = share(&mut player);
    cross(&mut player, &mut carla);
    let before = music(carla.project());
    player.rig.core.editor.folder_mut().unwrap().break_log();
    player.rig.tick();
    assert!(is_settled(&player.rig) && !player.rig.editor().is_written());
    player.disk.let_go();
    player.until("nobody asks", |s| !s.recording.copies.is_flushing());

    // There is room again, but the disk does not answer.
    player.rig.core.editor.folder_mut().unwrap().mend_log();
    let disk = Held::by(&mut player.rig);
    player.rig.advance(Duration::from_millis(300));
    let track = player.rig.project().tracks_in_order()[0].id;
    player.rig.edit(|e| e.rename_track(track, "Organ")).unwrap();
    assert!(player.rig.editor().is_written());
    stays(&mut player, &mut carla, &before);
    assert!(!is_settled(&carla));
    disk.answer(true);
    let song = music(player.rig.project());
    send_to(&mut player, &mut carla, &song);
}

#[test]
fn crossed_edits_go_out_when_the_disk_has_room_again() {
    for is_flushing in [false, true] {
        let (mut player, _server, mut carla) = share_with_synth();
        cross(&mut player, &mut carla);
        let before = music(carla.project());
        if is_flushing {
            edit(&mut player, 9);
            // Start the earlier flush without ticking and settling the crossing yet.
            let session = &mut *player.rig;
            session.recording.look_at_copies(&mut session.core, true);
            assert!(session.recording.copies.is_flushing());
        }
        player.rig.core.editor.folder_mut().unwrap().break_log();
        player.rig.tick();
        assert!(is_settled(&player.rig) && !player.rig.editor().is_written());
        let song = music(player.rig.project());
        assert_ne!(song, before);

        player.rig.core.editor.folder_mut().unwrap().mend_log();
        let elapsed = if is_flushing { 39 } else { 11 };
        player.rig.advance(Duration::from_secs(elapsed));
        if is_flushing {
            player.rig.tick();
            assert!(!player.rig.editor().is_written());
        }
        player.disk.let_go();
        send_to(&mut player, &mut carla, &song);
        assert!(player.rig.editor().is_written());
        assert!(is_settled(&carla));
        assert!(
            told(&player.rig)
                .iter()
                .any(|it| it.contains("Moss will try again."))
        );
    }
}

#[test]
fn a_full_log_is_retried_after_ten_then_twenty_then_forty_seconds() {
    let pauses = [10, 20, 40, 40];
    for last in 0..pauses.len() {
        let (mut player, _server, mut carla) = share_with_synth();
        cross(&mut player, &mut carla);
        player.rig.core.editor.folder_mut().unwrap().break_log();
        player.rig.tick();
        assert!(is_settled(&player.rig) && !player.rig.editor().is_written());
        player.disk.let_go();

        for (nth, pause) in pauses[..=last].iter().copied().enumerate() {
            player.rig.advance(Duration::from_secs(pause - 1));
            player.rig.core.editor.folder_mut().unwrap().mend_log();
            player.rig.tick();
            assert!(
                !player.rig.editor().is_written(),
                "before retry {}",
                nth + 1
            );
            if nth < last {
                player.rig.core.editor.folder_mut().unwrap().break_log();
            }
            player.rig.advance(Duration::from_secs(1));
            player.rig.tick();
            assert_eq!(
                player.rig.editor().is_written(),
                nth == last,
                "retry {}",
                nth + 1
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn an_idle_retry_leaves_crossed_edits_waiting_if_the_log_was_replaced() {
    let (mut player, _server, mut carla) = share_with_synth();
    cross(&mut player, &mut carla);
    player.rig.core.editor.folder_mut().unwrap().break_log();
    player.rig.tick();
    assert!(is_settled(&player.rig) && !player.rig.editor().is_written());

    player.rig.core.editor.folder_mut().unwrap().mend_log();
    let log = player.rig.song().join("changes.log");
    let replacement = player.rig.folder().join("replacement.log");
    fs::copy(&log, &replacement).unwrap();
    fs::rename(replacement, log).unwrap();
    player.disk.let_go();
    player.rig.advance(Duration::from_secs(11));
    player.rig.tick();
    assert!(!player.rig.editor().is_written());
    assert!(told(&player.rig).iter().any(|it| it.contains(LOST)));
}

/// There is room again, and Save As is the first to write what Moss has settled.
#[test]
fn save_as_asks_the_disk_for_what_a_full_one_has_refused() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut carla) = share(&mut player);
    cross(&mut player, &mut carla);
    player.rig.core.editor.folder_mut().unwrap().break_log();
    player.rig.tick();
    assert!(is_settled(&player.rig) && !player.rig.editor().is_written());
    player.disk.let_go();
    player.until("nobody asks", |s| !s.recording.copies.is_flushing());
    player.rig.core.editor.folder_mut().unwrap().mend_log();
    let song = music(player.rig.project());
    let original = player.rig.song();
    let copy = player.rig.folder().join("Copy.moss");
    player.rig.save_as_confirmed(&copy, true).unwrap();
    let asked_for = *player.disk.lengths().last().unwrap();
    assert_eq!(asked_for, length_in(&original));
    wait_for_message([&mut carla], "she has it", |[carla]| {
        music(carla.project()) == song
    });
}

#[test]
fn save_as_keeps_what_the_original_disk_refuses_in_the_copy() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut carla) = share(&mut player);
    cross(&mut player, &mut carla);
    let before = music(carla.project());
    let ben = player.rig.editor().me();
    let log = player.rig.song().join("changes.log");
    let original = fs::read(&log).unwrap();
    let copy = player.rig.folder().join("Copy.moss");
    player.rig.core.editor.folder_mut().unwrap().break_log();
    player.rig.tick();
    assert!(is_settled(&player.rig) && !player.rig.editor().is_written());
    let refused: Vec<_> = player
        .rig
        .editor()
        .outgoing()
        .iter()
        .map(|c| c.id)
        .collect();
    assert!(!refused.is_empty());
    let settled = music(player.rig.project());
    assert_ne!(settled, before);
    player.disk.let_go();
    player.rig.save_as_confirmed(&copy, true).unwrap();

    let saved = ProjectFolder::glance(&copy).unwrap();
    assert!(!saved.is_damaged);
    assert_eq!(music(&saved.project), settled);
    assert_eq!(fs::read(log).unwrap(), original);

    wait_for_message([&mut carla], "Ben has left the original", |[carla]| {
        carla
            .people()
            .iter()
            .any(|person| person.id == ben && !person.is_online)
    });
    // The server can announce that Ben left before Carla has read all his edits.
    carla.edit(|e| e.rename_project("Carla's Song")).unwrap();
    wait_for_message([&mut carla], "the rename has come back", |[carla]| {
        carla.editor().unsent().next().is_none()
    });
    let leaked = carla
        .editor()
        .history()
        .into_iter()
        .find(|entry| refused.contains(&entry.id));
    assert_eq!(leaked, None, "Carla got a change the original disk refused");
    assert_eq!(music(carla.project()), before);
}

/// Both join regions in “Slow”, one of them in both joins, and go back to Main. The server has
/// Carla’s join first, so Moss here has to take the other one back. The disk has both.
fn cross_in_slow(player: &mut Player, carla: &mut Rig) -> ChangeId {
    let disk = player.rig.recording.copies.disk.take();
    let has_all = |rig: &Rig| rig.editor().unsent().next().is_none();
    let editor = &mut player.rig.core.editor;
    let track = editor.add_track(TrackKind::Instrument, "Line", None);
    let track = track.unwrap();
    let clips = [20, 21, 22].map(|bar| {
        let clip = editor.add_midi_clip(track, bar * BAR, BAR, "Line");
        clip.unwrap()
    });
    let slow = editor.new_alternative("Slow").unwrap();
    editor.open_alternative(ChangeId::MAIN).unwrap();
    let both = [&mut player.rig, &mut *carla];
    wait_for_message(both, "she has it", |[rig, carla]| {
        has_all(rig) && carla.editor().seen() == rig.editor().seen()
    });
    // Nothing is settled before the recording ends.
    player.rig.core.transport.recording = true;
    let join = |rig: &mut Rig, clips: &[ClipId]| {
        let editor = &mut rig.core.editor;
        editor.open_alternative(slow).unwrap();
        editor.join_clips(clips).unwrap();
        editor.open_alternative(ChangeId::MAIN).unwrap();
    };
    join(carla, &clips[..2]);
    join(&mut player.rig, &clips[1..]);
    wait_for_message([carla], "the server has hers", |[carla]| has_all(carla));
    let both = [&mut player.rig, &mut *carla];
    wait_for_message(both, "both know both", |[rig, carla]| {
        has_all(rig) && carla.editor().seen() == rig.editor().seen()
    });
    player.rig.core.transport.recording = false;
    for song in [player.rig.song(), carla.song()] {
        assert!(!is_settled_in(&song, slow));
    }
    player.rig.advance(Duration::from_millis(300));
    player.rig.recording.copies.disk = disk;
    slow
}

/// Whether only Carla’s join is there.
fn is_settled_in(song: &Path, slow: ChangeId) -> bool {
    let songs = AllSongs::read(song).unwrap();
    let project = songs.song(slow).unwrap();
    let clips = project.clips().filter(|clip| clip.start >= 20 * BAR);
    let mut spans: Vec<_> = clips
        .map(|clip| (clip.start / BAR, clip.end() / BAR))
        .collect();
    spans.sort_unstable();
    match spans[..] {
        [(20, 22), (22, 23)] => true,
        [(20, 22), (21, 23)] => false,
        _ => panic!("{spans:?}"),
    }
}

/// Moss here takes it back. What a thread does some seconds later comes in the same way.
fn settle_elsewhere(player: &mut Player) {
    let session = &mut *player.rig;
    // The open one comes first, as in every tick.
    assert_eq!(session.core.editor.settle_crossings().unwrap(), []);
    let told = session.sharing.settle_all_elsewhere(&mut session.core);
    assert!(matches!(&told[..], [(_, Ok(told))] if told.len() == 1));
}

/// After a power cut, Moss settles a closed alternative once more, too.
#[test]
fn what_is_settled_in_a_closed_alternative_waits_for_the_disk() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut carla) = share(&mut player);
    let slow = cross_in_slow(&mut player, &mut carla);
    settle_elsewhere(&mut player);
    let length = log_length(&player.rig);
    assert!(is_settled_in(&player.rig.song(), slow));
    let song = music(carla.project());
    stays(&mut player, &mut carla, &song);
    assert!(!is_settled_in(&carla.song(), slow));
    one_edit_is_unsent(&player.rig);
    assert!(confirmed(&player.rig) < length);
    player.answer(true);
    let both = [&mut player.rig, &mut carla];
    wait_for_message(both, "she has it", |[_, carla]| {
        is_settled_in(&carla.song(), slow)
    });
    assert!(confirmed(&player.rig) >= length);
}

/// In the copy, nobody would settle it any more, and she gets only what the disk has.
#[test]
fn whoever_leaves_settles_closed_alternatives_before_the_disk_is_asked() {
    for way in ["Save As", "Close", "Stop Sharing"] {
        let mut player = Player::new(What::Notes, How::Straight);
        let (_server, mut carla) = share(&mut player);
        let slow = cross_in_slow(&mut player, &mut carla);
        player.disk.let_go();
        let original = player.rig.song();
        match way {
            "Save As" => {
                let copy = player.rig.folder().join("Copy.moss");
                player.rig.save_as_confirmed(&copy, true).unwrap();
                assert!(is_settled_in(&copy, slow));
            }
            "Close" => {
                settle_elsewhere(&mut player);
                player.rig.close();
            }
            _ => {
                settle_elsewhere(&mut player);
                player.rig.stop_sharing().unwrap();
            }
        }
        let confirmed = *player.disk.lengths().last().expect(way);
        wait_for_message([&mut carla], way, |[carla]| {
            is_settled_in(&carla.song(), slow)
        });
        let folder = TempFolder::new("cut");
        let after_a_cut = folder.path().join("Song.moss");
        copy_folder(&original, &after_a_cut);
        let log = File::options()
            .write(true)
            .open(after_a_cut.join("changes.log"));
        log.unwrap().set_len(confirmed).unwrap();
        assert!(is_settled_in(&after_a_cut, slow), "{way}");
    }
}

/// The level in a hand is a change of its own, and what Moss has settled waits for the next one.
#[test]
fn closing_says_all_that_a_full_disk_has_refused() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut carla) = share(&mut player);
    cross(&mut player, &mut carla);
    player.rig.core.editor.folder_mut().unwrap().break_log();
    player.rig.tick();
    assert!(is_settled(&player.rig) && !player.rig.editor().is_written());
    player.disk.let_go();
    let track = player.rig.project().tracks_in_order()[0].id;
    player.rig.hold(Automated::Volume(track), -20.0);
    let why = player.rig.try_to_close().unwrap_err().to_string();
    let told = [
        "The change could not be saved",
        "The project could not be saved",
    ];
    assert!(told.iter().all(|it| why.contains(it)), "{why}");
}

/// The Share window, agents and whoever leaves ask for this number.
#[test]
fn an_edit_that_waits_for_the_disk_is_not_sent() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut partner) = share(&mut player);
    let song = edit(&mut player, 9);
    player.rig.tick();
    one_edit_is_unsent(&player.rig);
    player.disk.let_go();
    send_to(&mut player, &mut partner, &song);
    until_all_is_sent(&mut player, &mut partner);
}

/// Everybody counts the beats with the tempo of the song. If the room had the new one before
/// the song of the others, one of them would take the lead with the old one, and whoever has
/// changed it would jump back.
#[test]
fn a_new_tempo_waits_for_the_disk_without_a_jump() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut carla) = share(&mut player);
    follow_each_other(&mut player.rig, &mut carla);
    player.rig.play_from(0);
    let both = [&mut player.rig, &mut carla];
    crate::support::until(both, "both play", |rigs| {
        rigs.iter().all(|rig| rig.playhead() > BEAT as f64)
    });
    let bpm = Bpm::new(200.0).unwrap();
    player.rig.edit(|e| e.set_bpm(bpm)).unwrap();
    let me = player.rig.editor().me();
    let mut last = 0.0;
    let mut steps_together = 0;
    let both = [&mut player.rig, &mut carla];
    crate::support::until(both, "they are together again", |[here, there]| {
        assert!(here.playhead() >= last, "{} {last}", here.playhead());
        last = here.playhead();
        assert_eq!(here.follow_state().leader, Some(me));
        let is_near = (here.playhead() - there.playhead()).abs() < BEAT as f64 / 4.0;
        steps_together = match is_near && there.project().bpm() == bpm {
            true => steps_together + 1,
            false => 0,
        };
        steps_together > 100
    });
}

fn follow_each_other(ben: &mut Rig, carla: &mut Rig) {
    // If a tick takes long, the clock of the server waits as the sound cards do.
    crate::support::GOES_ON.set(moss_sharing::test_relay::pass);
    ben.follow(true);
    carla.follow(true);
    wait_for_message([ben, carla], "both know who is in the room", |rigs| {
        rigs.iter().all(|rig| {
            rig.follow_state().is_following
                && rig
                    .people()
                    .iter()
                    .any(|it| !it.is_me && it.is_online && it.is_following)
        })
    });
}

#[test]
fn a_listener_knows_when_a_full_disk_holds_back_the_tempo() {
    const WAITING: &str = "Play Together is waiting to share the tempo change. Check that the \
         disk is connected and has free space.";

    for tempo_was_saved in [false, true] {
        let (mut player, _server, mut carla) = share_with_synth();
        follow_each_other(&mut player.rig, &mut carla);
        for rig in [&mut player.rig, &mut carla] {
            wait_for_message([rig], "the clock has answered", |_| {
                moss_sharing::test_relay::clock_error().is_some()
            });
        }
        let old = carla.project().bpm();
        let bpm = Bpm::new(200.).unwrap();
        if tempo_was_saved {
            // The tempo is written, but the failed settlement holds back the whole queue.
            cross(&mut player, &mut carla);
            player.rig.edit(|e| e.set_bpm(bpm)).unwrap();
        }
        let ben = &mut player.rig;
        ben.core.editor.folder_mut().unwrap().break_log();
        if !tempo_was_saved {
            assert!(matches!(
                ben.edit(|e| e.set_bpm(bpm)),
                Err(EditError::Disk(_))
            ));
        }
        ben.tick();
        assert_eq!(ben.project().bpm(), if tempo_was_saved { bpm } else { old });
        assert_eq!(ben.editor().is_written(), !tempo_was_saved);

        let disk_notices = |rig: &Rig| {
            rig.notices()
                .iter()
                .filter(|it| it.as_str() == WAITING)
                .count()
        };
        let leader = carla.editor().me();
        let mut clock = moss_sharing::test_relay::Clock::start();
        for attempt in 1..=if tempo_was_saved { 2 } else { 1 } {
            let stopped_at = ben.playhead();
            carla.play_from(0);
            wait_for_message([&mut carla], "Carla has the Play command", |[carla]| {
                carla.transport().playing && carla.follow_state().leader == Some(leader)
            });
            // Ben first hears Play after its start time, even on a busy machine.
            clock.advance(Duration::from_secs(3));
            wait_for_message(
                [&mut *ben, &mut carla],
                "both have heard Play",
                |[ben, carla]| ben.transport().playing && carla.playhead() > BEAT as f64,
            );
            assert_eq!(carla.project().bpm(), old);
            if tempo_was_saved {
                assert_eq!(ben.playhead(), stopped_at);
                assert_eq!(disk_notices(ben), attempt);
                if attempt == 1 {
                    carla.stop();
                    wait_for_message([&mut *ben, &mut carla], "both have heard Stop", |rigs| {
                        rigs.iter().all(|rig| !rig.transport().playing)
                    });
                }
            } else {
                assert!(ben.playhead() > BEAT as f64);
                assert_eq!(disk_notices(ben), 0);
            }
        }
        if tempo_was_saved {
            let stopped_at = ben.playhead();
            ben.core.editor.folder_mut().unwrap().mend_log();
            player.disk.let_go();
            ben.advance(Duration::from_secs(11));
            let mut last = Instant::now();
            crate::support::until(
                [&mut *ben, &mut carla],
                "both play at the new tempo",
                |[ben, carla]| {
                    let now = Instant::now();
                    clock.advance(now - last);
                    last = now;
                    carla.project().bpm() == bpm && ben.playhead() != stopped_at
                },
            );
        }
    }
}

fn play_with_edits_still_waiting(ben: &mut Rig, carla: &mut Rig, waiting: &[ChangeId]) {
    let leader = ben.editor().me();
    ben.play_from(0);
    assert!(ben.sharing.has_asked_to_play());
    wait_for_message([ben, carla], "Ben plays", |[ben, _]| {
        let outgoing = ben.editor().outgoing();
        assert!(
            waiting
                .iter()
                .all(|id| outgoing.iter().any(|it| it.id == *id))
        );
        ben.transport().playing && ben.follow_state().leader == Some(leader)
    });
}

#[test]
fn a_new_signature_and_play_together_wait_for_the_disk() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut carla) = share(&mut player);
    follow_each_other(&mut player.rig, &mut carla);
    let song = edit(&mut player, 9);
    let waiting = player.rig.editor().outgoing().last().unwrap().id;
    let before = carla.project().bars().signature_at(0);
    let signature = TimeSignature::new(3, 4);
    player.rig.edit(|e| e.set_signature(0, signature)).unwrap();
    let meter = player.rig.editor().outgoing().last().unwrap().id;
    play_with_edits_still_waiting(&mut player.rig, &mut carla, &[waiting, meter]);
    assert_eq!(carla.project().bars().signature_at(0), before);
    player.disk.let_go();
    player.rig.advance(Duration::from_secs(1));
    wait_for_message(
        [&mut player.rig, &mut carla],
        "Carla has both edits",
        |[_, carla]| {
            music(carla.project()) == song && carla.project().bars().signature_at(0) == signature
        },
    );
}

#[test]
fn a_new_tempo_and_play_wait_for_the_disk_when_the_others_are_alone() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut carla) = share(&mut player);
    follow_each_other(&mut player.rig, &mut carla);
    carla.follow(false);
    wait_for_message(
        [&mut player.rig, &mut carla],
        "Ben knows Carla is Alone",
        |[ben, carla]| {
            ben.people()
                .iter()
                .any(|it| it.id == carla.editor().me() && it.is_online && !it.is_following)
        },
    );
    let song = edit(&mut player, 9);
    let waiting = player.rig.editor().outgoing().last().unwrap().id;
    let before = carla.project().bpm();
    let bpm = Bpm::new(200.).unwrap();
    player.rig.edit(|e| e.set_bpm(bpm)).unwrap();
    let tempo = player.rig.editor().outgoing().last().unwrap().id;
    player.rig.tick();
    play_with_edits_still_waiting(&mut player.rig, &mut carla, &[waiting, tempo]);
    assert_eq!(carla.project().bpm(), before);
    assert!(!carla.transport().playing);
    player.disk.let_go();
    player.rig.advance(Duration::from_secs(1));
    wait_for_message(
        [&mut player.rig, &mut carla],
        "Carla has both edits",
        |[_, carla]| music(carla.project()) == song && carla.project().bpm() == bpm,
    );
}

#[test]
fn a_tempo_that_came_from_somebody_else_leaves_our_edits_waiting() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut carla) = share(&mut player);
    follow_each_other(&mut player.rig, &mut carla);
    let song = edit(&mut player, 9);
    let waiting = player.rig.editor().outgoing().last().unwrap().id;
    let bpm = Bpm::new(200.).unwrap();
    carla.edit(|e| e.set_bpm(bpm)).unwrap();
    wait_for_message(
        [&mut player.rig, &mut carla],
        "Ben has Carla's tempo",
        |[ben, _]| ben.project().bpm() == bpm,
    );
    play_with_edits_still_waiting(&mut player.rig, &mut carla, &[waiting]);
    player.disk.let_go();
    player.rig.advance(Duration::from_secs(1));
    send_to(&mut player, &mut carla, &song);
}

#[test]
fn a_tempo_undone_before_play_leaves_our_edits_waiting() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut carla) = share(&mut player);
    follow_each_other(&mut player.rig, &mut carla);
    let song = edit(&mut player, 9);
    let waiting = player.rig.editor().outgoing().last().unwrap().id;
    let bpm = Bpm::new(200.).unwrap();
    player.rig.edit(|e| e.set_bpm(bpm)).unwrap();
    player.rig.tick();
    player.rig.undo(UndoScope::Edits).unwrap();
    assert_eq!(player.rig.project().tempo(), carla.project().tempo());
    play_with_edits_still_waiting(&mut player.rig, &mut carla, &[waiting]);
    player.rig.redo(UndoScope::Edits).unwrap();
    player.rig.play_from(0);
    wait_for_message(
        [&mut player.rig, &mut carla],
        "Carla gets the redone tempo before the disk answers",
        |[_, carla]| carla.project().bpm() == bpm && music(carla.project()) == song,
    );
}

#[test]
fn a_tempo_the_others_already_have_leaves_our_edits_waiting() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut carla) = share(&mut player);
    follow_each_other(&mut player.rig, &mut carla);
    let song = edit(&mut player, 9);
    let waiting = player.rig.editor().outgoing().last().unwrap().id;
    let bpm = Bpm::new(200.).unwrap();
    // Carla's write must count for her even though it loses in Ben's document.
    player.rig.core.editor.set_clock_correction(3_600_000);
    player.rig.edit(|e| e.set_bpm(bpm)).unwrap();
    let bens_tempo = player.rig.editor().outgoing().last().unwrap().id;
    player.rig.tick();
    carla.edit(|e| e.set_bpm(bpm)).unwrap();
    let carlas_tempo = carla.editor().outgoing().last().unwrap().id;
    assert!(carlas_tempo < bens_tempo);
    wait_for_message(
        [&mut player.rig, &mut carla],
        "Ben has Carla's edit",
        |[ben, _]| {
            ben.editor()
                .history()
                .iter()
                .any(|it| it.id == carlas_tempo)
        },
    );
    play_with_edits_still_waiting(&mut player.rig, &mut carla, &[waiting, bens_tempo]);
    player.disk.let_go();
    send_to(&mut player, &mut carla, &song);
}

#[test]
fn play_sends_the_held_tempo_and_leaves_a_later_edit_in_the_same_batch_waiting() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut carla) = share(&mut player);
    follow_each_other(&mut player.rig, &mut carla);
    let bpm = Bpm::new(200.).unwrap();
    player.rig.edit(|e| e.set_bpm(bpm)).unwrap();
    let song = edit(&mut player, 9);
    let waiting = player.rig.editor().outgoing().last().unwrap().id;
    play_with_edits_still_waiting(&mut player.rig, &mut carla, &[waiting]);
    wait_for_message(
        [&mut player.rig, &mut carla],
        "Carla has the tempo while the later edit waits",
        |[ben, carla]| {
            assert!(ben.editor().outgoing().iter().any(|it| it.id == waiting));
            carla.project().bpm() == bpm
        },
    );
    assert_eq!(music(carla.project()), player.before);
    player.disk.let_go();
    send_to(&mut player, &mut carla, &song);
}

#[test]
fn a_late_play_still_sends_a_held_tempo_point() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut carla) = share(&mut player);
    follow_each_other(&mut player.rig, &mut carla);
    wait_for_message([&mut player.rig], "Ben knows the clock", |_| {
        moss_sharing::test_relay::clock_error().is_some()
    });
    let bpm = Bpm::new(200.).unwrap();
    player
        .rig
        .edit(|e| e.add_tempo_point(BAR, Some(bpm)))
        .unwrap();
    let disk = player.disk.0.clone();
    player.until("the disk still waits to answer", |_| {
        disk.waits_for_an_answer()
    });
    assert_ne!(player.rig.project().tempo(), carla.project().tempo());

    let mut clock = moss_sharing::test_relay::Clock::start();
    let leader = carla.editor().me();
    carla.play_from(0);
    wait_for_message([&mut carla], "Carla has the Play command", |[carla]| {
        carla.transport().playing && carla.follow_state().leader == Some(leader)
    });
    clock.advance(Duration::from_secs(3));
    wait_for_message(
        [&mut player.rig, &mut carla],
        "Carla has the tempo point before the disk answers",
        |[ben, carla]| carla.project().tempo() == ben.project().tempo(),
    );
    assert!(player.disk.waits_for_an_answer());
}

#[test]
fn play_leaves_later_edits_waiting_if_the_tempo_can_already_go_out() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut carla) = share(&mut player);
    follow_each_other(&mut player.rig, &mut carla);
    let bpm = Bpm::new(200.).unwrap();
    player.rig.edit(|e| e.set_bpm(bpm)).unwrap();
    player.rig.tick();
    player.rig.advance(Duration::from_secs(1));
    let song = edit(&mut player, 9);
    let waiting = player.rig.editor().outgoing().last().unwrap().id;
    player.rig.tick();
    player.rig.advance(Duration::from_millis(1100));
    play_with_edits_still_waiting(&mut player.rig, &mut carla, &[waiting]);
    wait_for_message(
        [&mut player.rig, &mut carla],
        "Carla gets the tempo after its two seconds",
        |[_, carla]| carla.project().bpm() == bpm,
    );
    assert_eq!(music(carla.project()), player.before);
    player.disk.let_go();
    send_to(&mut player, &mut carla, &song);
}

/// Nobody goes back. With `carla_before_rejoining` she plays on without a jump, and only Ben may
/// go back to her.
fn go_on_together(
    ben: &mut Rig,
    carla: &mut Rig,
    bpm: Bpm,
    (mut current, leader): (PersonId, PersonId),
    carla_before_rejoining: Option<(f64, u64)>,
    case: &str,
) {
    let mut last = [
        ben.playhead(),
        carla_before_rejoining.map_or_else(|| carla.playhead(), |(tick, _)| tick),
    ];
    let mut last_together = last;
    let mut steps_together = 0;
    crate::support::until([ben, carla], case, |rigs| {
        let now = [rigs[0].playhead(), rigs[1].playhead()];
        // Where the clock hands over, a place can be rounded in another way.
        assert!(now[1] >= last[1] - 1., "{case}: {last:?}, {now:?}");
        if let Some((_, jumps)) = carla_before_rejoining {
            assert_eq!(rigs[1].core.jumps, jumps, "Carla jumped in {case}");
        } else {
            assert!(now[0] >= last[0] - 1., "{case}: {last:?}, {now:?}");
        }
        last = now;
        let heard = rigs[1].follow_state().leader;
        if heard == Some(leader) {
            current = leader;
        }
        assert_eq!(heard, Some(current), "{case}");
        let is_near = now[0] > 0. && (now[0] - now[1]).abs() < BEAT as f64 / 4.0;
        let agrees = current == leader
            && rigs
                .iter()
                .all(|rig| rig.transport().playing && rig.project().bpm() == bpm);
        if !is_near || !agrees {
            steps_together = 0;
            last_together = now;
        } else if now[0] > last_together[0] && now[1] > last_together[1] {
            steps_together += 1;
            last_together = now;
        }
        steps_together > 100
    });
}

/// Who gets Play for a tempo that they do not have waits for it, and then takes the lead with the
/// old one.
#[test]
fn everybody_gets_a_new_tempo_as_soon_as_somebody_begins_to_play() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Then {
        Plays,
        PlaysInBar3,
        Jumps,
        CarlaPlays,
    }
    for then in [
        Then::Plays,
        Then::PlaysInBar3,
        Then::Jumps,
        Then::CarlaPlays,
    ] {
        // An agent does both at once.
        for at_once in [false, true] {
            let mut player = Player::new(What::Notes, How::Straight);
            let (_server, mut carla) = share(&mut player);
            let ben = &mut player.rig;
            follow_each_other(ben, &mut carla);
            if then == Then::Jumps {
                ben.play_from(0);
                crate::support::until([&mut *ben, &mut carla], "both play", |rigs| {
                    rigs.iter().all(|rig| rig.playhead() > BEAT as f64)
                });
            }
            let bpm = Bpm::new(200.).unwrap();
            ben.edit(|e| e.set_bpm(bpm)).unwrap();
            if !at_once {
                ben.tick();
            }
            let leader = match then {
                Then::CarlaPlays => carla.editor().me(),
                _ => ben.editor().me(),
            };
            match then {
                Then::Plays => ben.play_from(0),
                Then::PlaysInBar3 => ben.play_from(2 * BAR),
                Then::Jumps => ben.seek(20 * BAR),
                Then::CarlaPlays => carla.play_from(0),
            }
            wait_for_message(
                [&mut *ben, &mut carla],
                "Carla has the command and the tempo while the disk waits",
                |[_, carla]| {
                    carla.follow_state().leader == Some(leader) && carla.project().bpm() == bpm
                },
            );
            go_on_together(
                ben,
                &mut carla,
                bpm,
                (leader, leader),
                None,
                &format!("{then:?}, {at_once}"),
            );
            let disk = player.disk.0.clone();
            player.until("the disk still waits to answer", |_| {
                disk.waits_for_an_answer()
            });
            assert_eq!(player.disk.asked(), 1, "the disk has not answered");
        }
    }
}

/// The last command is that of the old tempo, and the song has gone on since.
#[test]
fn who_comes_back_with_a_new_tempo_takes_nobody_back() {
    for is_slow in [false, true] {
        for (stands, seeks, changes_mind) in [
            (false, false, false),
            (false, true, false),
            (false, true, true),
            (true, false, false),
        ] {
            let mut player = Player::new(What::Notes, How::Straight);
            let (_server, mut carla) = share(&mut player);
            if !is_slow {
                player.disk.let_go();
            }
            let ben = &mut player.rig;
            let (ben_id, carla_id) = (ben.editor().me(), carla.editor().me());
            follow_each_other(ben, &mut carla);
            let start = if seeks { 8 * BAR } else { 0 };
            ben.play_from(start);
            crate::support::until([&mut *ben, &mut carla], "both play", |rigs| {
                rigs.iter()
                    .all(|rig| rig.playhead() > (start + 2 * BEAT) as f64)
                    && rigs[0].people().iter().any(|person| {
                        person.id == carla_id && person.is_playing && person.is_following
                    })
            });
            let bpm = Bpm::new(200.).unwrap();
            ben.follow(false);
            if stands {
                ben.stop();
            } else if seeks {
                ben.seek(0);
            }
            ben.edit(|e| e.set_bpm(bpm)).unwrap();
            ben.tick();
            // If Ben stands, he still names the place, and Carla can go forward to it.
            let carla_before_rejoining = (!stands).then(|| (carla.playhead(), carla.core.jumps));
            ben.follow(true);
            ben.tick();
            if changes_mind {
                let here = ben.playhead();
                ben.follow(false);
                assert!(ben.playhead() >= here, "{here}, {}", ben.playhead());
                ben.follow(true);
            }
            let case =
                format!("slow {is_slow}, stands {stands}, seeks {seeks}, changes {changes_mind}");
            let leader = if stands { ben_id } else { carla_id };
            go_on_together(
                ben,
                &mut carla,
                bpm,
                (ben_id, leader),
                carla_before_rejoining,
                &case,
            );
        }
    }
}

/// A message about an edit must not hide the one about a take.
#[test]
fn a_disk_that_has_refused_an_edit_still_says_so_of_a_take() {
    for refusals in [1, 2] {
        let (mut player, _server, _partner) = share_with_synth();
        edit(&mut player, 9);
        player.answer(false);
        let mut notices = Vec::new();
        if refusals == 2 {
            player.rig.advance(Duration::from_secs(11));
            player.answer(false);
            notices.push(EDITS_REFUSED);
        }
        assert_eq!(told(&player.rig), notices);
        player.record();
        player.stop();
        player.answer(false);
        notices.push(REFUSED);
        assert_eq!(told(&player.rig), notices);
    }
}

/// A knob or an agent makes many edits, and while the disk is asked, the next one waits.
#[test]
fn many_edits_ask_the_disk_only_now_and_then() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut partner) = share(&mut player);
    player.disk.let_go();
    let track = player.rig.project().tracks_in_order()[0].id;
    for nth in 1..=100 {
        let volume = -f64::from(nth) / 10.;
        player.rig.edit(|e| e.set_volume(track, volume)).unwrap();
        player.rig.tick();
        partner.tick();
        player.rig.advance(Duration::from_millis(10));
        std::thread::sleep(Duration::from_millis(1));
    }
    let asked = player.disk.lengths().len();
    assert!((1..=5).contains(&asked), "{asked}");
    // On a busy computer the last answer comes late, and then the pause behind it is longer.
    player.until("the disk has answered", |s| {
        !s.recording.copies.is_flushing()
    });
    let song = edit(&mut player, 9);
    player.rig.tick();
    player.rig.advance(Duration::from_secs(1));
    send_to(&mut player, &mut partner, &song);
    assert_eq!(partner.project().track(track).unwrap().volume_db, -10.);
}

/// Only the others make it worth asking the disk for each edit. ⌘S and closing ask for the rest.
#[test]
fn a_song_of_one_person_asks_the_disk_only_for_takes() {
    let mut player = Player::new(What::Notes, How::Straight);
    for bar in 1..5 {
        edit(&mut player, bar);
        player.rig.tick();
        player.rig.advance(Duration::from_secs(1));
    }
    assert_eq!(player.disk.lengths().len(), 0);
}

/// While nobody else had the song, the disk was not asked for each edit.
#[test]
fn what_was_made_alone_is_on_the_disk_before_the_others_get_it() {
    let mut player = Player::new(What::Notes, How::Straight);
    edit(&mut player, 9);
    player.rig.tick();
    let length = log_length(&player.rig);
    assert!(confirmed(&player.rig) < length);
    let server = TestServer::start();
    player.rig.use_server(&server);
    player.rig.share().unwrap();
    assert!(confirmed(&player.rig) >= length);
}

/// Moss asks the plug-ins for their settings only when the song closes.
#[test]
fn the_last_edits_are_on_the_disk_before_the_others_get_them() {
    for closes in [true, false] {
        let mut player = Player::new(What::Notes, How::Straight);
        let (server, mut partner) = share(&mut player);
        let track = player.rig.project().tracks_in_order()[0].id;
        let settings = |rig: &Rig| rig.project().slots(track)[0].state;
        let before = settings(&partner);
        player.disk.let_go();
        let song = edit(&mut player, 9);
        player.rig.plugin().turn_knob(99);
        match closes {
            true => player.rig.close(),
            false => player.rig.stop_sharing().unwrap(),
        }
        wait_for_message([&mut partner], "the last edits are there", |[partner]| {
            music(partner.project()) == song && (settings(partner) != before || !closes)
        });
        let lengths = player.disk.lengths();
        let next = left_by_a_cut(&player.rig, *lengths.last().unwrap());
        let (next, _) = Session::open(&next.song(), next.setup()).unwrap();
        assert_eq!(music(next.project()), song);
        assert_eq!(next.project().slots(track)[0].state, settings(&partner));
        drop(server);
    }
}

/// What the disk has refused in the old song says nothing about the copy.
#[test]
fn a_copy_says_again_that_the_disk_refuses_a_take() {
    let mut player = Player::new(What::Notes, How::Straight);
    for nth in 1..=2 {
        player.record();
        player.stop();
        player.answer(false);
        assert_eq!(told(&player.rig), vec![REFUSED; nth]);
        player.disk.answer(false);
        let copy = player.rig.folder().join(format!("Copy {nth}.moss"));
        player.rig.save_as(&copy).unwrap();
    }
}

/// The song stays here then, so a power cut can still take the take.
#[test]
fn save_as_that_fails_sends_no_take_that_the_disk_does_not_have() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut partner) = share(&mut player);
    player.rig.record().unwrap();
    player.perform(2);
    player.stop();
    let take = music(player.rig.project());
    (0..2).for_each(|_| player.disk.answer(false));
    let is_taken = player.rig.song();
    player.rig.save_as_confirmed(&is_taken, true).unwrap_err();
    let before = player.before.clone();
    stays(&mut player, &mut partner, &before);
    player.rig.advance(Duration::from_secs(2));
    send_to(&mut player, &mut partner, &take);
}

/// It has everything that waits, but not a take that the disk does not have yet.
#[test]
fn a_new_connection_does_not_send_a_take_that_waits_for_the_disk() {
    let mut player = Player::new(What::Notes, How::Straight);
    let (_server, mut partner) = share(&mut player);
    player.rig.record().unwrap();
    player.perform(2);
    player.stop();
    let take = music(player.rig.project());
    let session = &mut *player.rig;
    session.sharing.connect(&mut session.core);
    player.until("it is connected again", |s| {
        s.sharing().status == SharingStatus::Connected
    });
    let before = player.before.clone();
    stays(&mut player, &mut partner, &before);
    // The first flush can be about something that Moss has written by itself before the take.
    player.disk.let_go();
    send_to(&mut player, &mut partner, &take);
}

/// The disk was so slow that the others have the take, and then the power went. So it is offered,
/// and the server sends it back.
#[test]
fn a_take_that_comes_back_while_somebody_recovers_it_is_there_once() {
    let mut player = Player::new(What::Band, How::Straight);
    let (server, mut partner) = share(&mut player);
    player.record();
    player.stop();
    let take = music(player.rig.project());
    player.rig.advance(Duration::from_secs(2));
    send_to(&mut player, &mut partner, &take);
    let mut next = left_by_a_cut(&player.rig, player.on_disk);
    drop(player);
    next.use_server(&server);
    next.open();
    let offered = next.interrupted_recordings().iter();
    let offered: Vec<_> = offered.map(|it| it.path.clone()).collect();
    let is_audio = |path: &PathBuf| path.extension().is_some_and(|it| it == "caf");
    let (audio, notes): (Vec<_>, Vec<_>) = offered.into_iter().partition(is_audio);
    assert_eq!((audio.len(), notes.len()), (1, 2));
    next.recover_recording(&audio[0]).unwrap();
    // Copying it takes a while.
    let copying = std::mem::take(&mut next.recording.recovering);
    assert_eq!(copying.len(), 1);
    wait_for_message([&mut next], "the server sends it back", |[next]| {
        music(next.project()) == take
    });
    next.recording.recovering = copying;
    for path in &notes {
        next.recover_recording(path).unwrap();
    }
    next.until("it is recovered", |s| !s.has_pending_recording());
    next.tick();
    assert_eq!(music(next.project()), take);
    assert!(copies(&next).is_empty());
    assert!(next.interrupted_recordings().is_empty());
}

#[test]
fn a_new_song_keeps_its_temporary_files_until_the_disk_has_it() {
    for (is_done, notices) in [(true, 0), (false, 1)] {
        let mut rig = Rig::untitled("Anna");
        rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
            .unwrap();
        let temporary = rig.core.temporary.as_ref().unwrap().path.clone();
        let disk = Held::by(&mut rig);
        disk.answer(is_done);
        let song = rig.song();
        rig.save_as(&song).unwrap();
        rig.tick();
        assert_eq!(temporary.exists(), !is_done);
        assert_eq!(rig.notices().len(), notices, "{:?}", rig.notices());
        if !is_done {
            // That is what Moss has asked for.
            disk.answer(false);
            assert!(rig.save().is_err());
            assert!(temporary.exists());
            disk.answer(true);
            rig.save().unwrap();
            assert!(!temporary.exists());
        }
    }
}

/// The disk can refuse one of the audio files, too, for example because it is full.
#[cfg(unix)]
#[test]
fn a_file_that_the_first_save_has_missed_comes_with_the_next_one() {
    use std::os::unix::fs::PermissionsExt;

    use moss_media_files::Store;

    #[derive(Clone, Copy, Debug)]
    enum Next {
        Save,
        SaveAs,
        Close,
    }
    for next in [Next::Save, Next::SaveAs, Next::Close] {
        let mut rig = Rig::untitled("Anna");
        let temporary = rig.core.temporary.as_ref().unwrap().path.clone();
        let files = [&b"a voice"[..], b"a guitar", b"a drum"];
        let files = files.map(|file| rig.core.store.put_bytes(file, "caf").unwrap());
        let refused = rig.core.store.path(&files[1]).unwrap();
        let allow = |mode| {
            let mode = fs::Permissions::from_mode(mode);
            fs::set_permissions(&refused, mode).unwrap();
        };
        allow(0o000);
        let mut song = rig.song();
        let has_failed = rig.save_as(&song).is_err();
        rig.tick();
        assert!(has_failed || rig.notices().len() == 1, "nobody hears of it");
        assert!(rig.save().is_err(), "Moss says that it has saved the song");
        assert!(temporary.exists());
        let are_there = |song: &Path| {
            let store = Store::open(song.join("files")).unwrap();
            files.map(|file| store.verify(&file).unwrap())
        };
        assert_eq!(are_there(&song), [true, false, true], "{next:?}");
        allow(0o600);
        match next {
            Next::Save => rig.save().unwrap(),
            Next::SaveAs => {
                song = rig.folder().join("Copy.moss");
                rig.save_as(&song).unwrap();
            }
            Next::Close => rig.close(),
        }
        assert_eq!(are_there(&song), [true; 3], "{next:?}");
        assert!(!temporary.exists(), "{next:?}");
    }
}

/// The model hears of it, too, as from a real disk.
fn refuse(player: &mut Player) {
    player.answer(false);
    player.rig.editor().folder().unwrap().doubt_the_disk();
}

#[test]
fn a_shared_edit_that_the_disk_has_lost_calls_for_save_as() {
    let (mut player, _server, _partner) = share_with_synth();
    edit(&mut player, 9);
    refuse(&mut player);
    let log = player.rig.song().join("changes.log");
    let file = File::options().write(true).open(&log).unwrap();
    file.set_len(player.on_disk).unwrap();

    player.rig.advance(Duration::from_secs(11));
    player.answer(true);
    let notices = told(&player.rig);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains(LOST), "{notices:?}");
}

/// The system can throw away what the disk has refused. Then nothing can write the end of the
/// log again, and what comes after it is lost with the next start. But all of it is still open
/// here, so Moss says how to keep it.
#[test]
fn a_song_that_the_disk_has_damaged_can_be_kept_with_save_as() {
    let mut player = Player::new(What::Notes, How::Straight);
    player.record();
    player.stop();
    refuse(&mut player);
    assert_eq!(told(&player.rig), [REFUSED]);
    let log = player.rig.song().join("changes.log");
    let mut damaged = fs::read(&log).unwrap();
    damaged[player.on_disk as usize..].fill(0);
    let mut file = File::options().write(true).open(&log).unwrap();
    file.write_all(&damaged).unwrap();
    for _ in 0..2 {
        // This one is written behind the damage.
        player.record();
        player.stop();
        player.answer(true);
    }
    let told = told(&player.rig);
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[1].contains(LOST), "{told:?}");
    assert_eq!(copies(&player.rig).len(), 3);
    let error = player.rig.save().unwrap_err().to_string();
    assert!(error.contains(LOST), "{error}");

    let takes = music(player.rig.project());
    let copy = player.rig.folder().join("Copy.moss");
    (0..2).for_each(|_| player.disk.answer(true));
    player.rig.save_as(&copy).unwrap();
    player.rig.save().unwrap();
    assert_eq!(music(player.rig.project()), takes);
    let old = player.rig.song();
    player.rig.open_song(&copy);
    assert_eq!(music(player.rig.project()), takes);
    assert!(player.rig.interrupted_recordings().is_empty());
    // Whoever only closes it still finds the takes in the old one.
    let (old, repaired) = Session::open(&old, player.rig.setup()).unwrap();
    assert!(repaired.is_some());
    assert_eq!(music(old.project()), player.before);
    assert_eq!(old.interrupted_recordings().len(), 3);
}

/// As a cloud drive or a backup does it. Whoever only closes the song would lose all since then.
#[cfg(unix)]
#[test]
fn a_song_whose_log_was_replaced_says_so_with_the_next_edit() {
    let mut rig = Rig::new("Ben");
    let (track, _) = rig.add_instrument("Keys");
    wait_for_first_settings(&mut rig);
    let log = rig.song().join("changes.log");
    let older = rig.folder().join("older.log");
    fs::copy(&log, &older).unwrap();
    fs::rename(older, log).unwrap();
    rig.tick();
    assert!(told(&rig).is_empty());
    for name in ["Lead", "Pad"] {
        rig.edit(|e| e.rename_track(track, name)).unwrap();
        rig.tick();
        let told = told(&rig);
        assert!(told.len() == 1 && told[0].contains(LOST), "{told:?}");
    }
}

/// It asks the disk once more, and then the window can go.
#[test]
fn a_song_that_the_disk_has_damaged_still_closes() {
    let mut player = Player::new(What::Notes, How::Straight);
    player.record();
    player.stop();
    refuse(&mut player);
    let log = player.rig.song().join("changes.log");
    let file = File::options().write(true).open(&log).unwrap();
    file.set_len(player.on_disk).unwrap();
    player.disk.answer(true);
    let other = player.rig.folder().join("Other.moss");
    let other = Session::create(&other, player.rig.setup()).unwrap();
    let damaged = std::mem::replace(&mut *player.rig, other);
    assert!(damaged.close().is_err());
    // Closing can have written something behind the damage.
    let (song, _) = Session::open(&player.rig.song(), player.rig.setup()).unwrap();
    assert_eq!(music(song.project()), player.before);
    assert_eq!(song.interrupted_recordings().len(), 1);
}
