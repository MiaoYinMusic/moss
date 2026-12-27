//! What is left of a recording when the power goes: at every moment the next start has it in
//! the song or offers it, and never both.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io;
use std::sync::{Arc, Condvar, Mutex};

use moss_audio_engine::host_time_from_nanos;
use moss_midi_input::Message;
use moss_project_model::{OverlappingMidi, Project, TICKS_PER_QUARTER as BEAT, Ticks, TrackKind};

use super::capture_tests::send;
use super::*;
use crate::state::media_hash;
use crate::support::{Rig, TICK, TempFolder, until};
use crate::test_server::TestServer;
use crate::{AutomationMode, ParameterEdit, Session};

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
    is_waiting: bool,
    answers: VecDeque<bool>,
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

    fn answer(&self, is_done: bool) {
        self.state.lock().unwrap().answers.push_back(is_done);
        self.has_news.notify_all();
    }

    fn asked(&self) -> usize {
        self.state.lock().unwrap().asked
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
        self.0.state.lock().unwrap().is_free = true;
        self.0.has_news.notify_all();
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
        rig.tick();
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

    /// Two bars and a half, with a key and a turn of the knob in each beat.
    fn record(&mut self) {
        self.rig.record().unwrap();
        for beat in 0..10 {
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
        self.rig.until("the disk is asked", |_| is_waiting());
        let asked = disk.asked();
        disk.answer(is_done);
        (self.rig).until("Moss knows", |s| {
            !s.recording.copies.is_flushing() || disk.asked() > asked
        });
    }

    /// Until the take is in the song.
    fn stop(&mut self) {
        self.rig.stop();
        self.wait(5);
        (self.rig).until("the take is there", |s| !s.has_pending_recording());
        assert_ne!(music(self.rig.project()), self.before);
    }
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
    let log = rig.song().join("changes.log");
    fs::metadata(log).unwrap().len()
}

fn copy_folder(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        match entry.file_type().unwrap().is_dir() {
            true => copy_folder(&entry.path(), &to),
            false => drop(fs::copy(entry.path(), to).unwrap()),
        }
    }
}

/// Starts Moss again after the power has gone at this moment. The disk has all the files as
/// they are, but only so much of the log.
fn after_a_cut(rig: &Rig, log: u64) -> Rig {
    let folder = TempFolder::new("cut");
    copy_folder(rig.folder(), folder.path());
    let mut next = Rig::left_by_another(folder);
    let path = next.song().join("changes.log");
    let file = File::options().write(true).open(path).unwrap();
    file.set_len(log).unwrap();
    // A log that ends inside a record is repaired first.
    let (session, _) = Session::open(&next.song(), next.setup()).unwrap();
    session.close().unwrap();
    next.open();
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
    assert_eq!(next.notices(), Vec::<String>::new(), "{case}");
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
        check(&player.rig, whole - 3, Left::Offered, &take, &case);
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
        (0..2).for_each(|_| player.disk.answer(false));
        let session = &mut *player.rig;
        session.recording.close(&mut session.core);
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
    }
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
        let files = player.rig.song().join("files");
        for file in fs::read_dir(&files).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_some_and(|it| it == "caf") {
                fs::remove_file(path).unwrap();
            }
        }
        check(&player.rig, whole, Left::InSong, &take, &case);
    }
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
        for again in 0..3 {
            player.answer(false);
            assert_eq!(copies(&player.rig).len(), count, "{case}");
            let told = "The disk did not confirm the last recording. Moss keeps a safety copy \
                        and tries again. Check the disk.";
            assert_eq!(player.rig.notices(), [told], "{case}");
            let on_disk = player.on_disk;
            check(&player.rig, on_disk, Left::Offered, &take, &case);
            player.rig.advance(Duration::from_secs(9));
            player.rig.tick();
            assert_eq!(player.disk.asked(), again + 1, "{case}");
            player.rig.advance(Duration::from_secs(2));
            player.rig.tick();
        }
        player.answer(true);
        assert!(copies(&player.rig).is_empty(), "{case}");
        assert_eq!(player.disk.asked(), 4, "{case}");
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
    assert_eq!(copies(&player.rig).len(), 4);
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

/// If the power goes before the disk has the take, it is offered here. Then nobody else may
/// have it already.
#[test]
fn the_others_get_a_take_when_the_disk_has_it_or_takes_too_long() {
    let mut player = Player::new(What::Notes, How::Straight);
    let server = TestServer::start();
    player.rig.use_server(&server);
    player.rig.share().unwrap();
    let invite = player.rig.sharing().invite.clone().unwrap();
    let mut partner = Rig::without_project("Carla");
    partner.use_server(&server);
    partner.join(&invite);
    let all = |rigs: &mut [&mut Rig; 2]| {
        let [here, there] = rigs.each_ref().map(|rig| music(rig.project()));
        here == there && !there.is_empty()
    };
    let track = player.rig.project().tracks_in_order()[0].id;
    let add = |e: &mut moss_project_model::Editor| e.add_midi_clip(track, 8 * BAR, BAR, "");
    player.rig.edit(add).unwrap();
    until([&mut player.rig, &mut partner], "connected", all);
    let before = music(partner.project());

    player.record();
    player.stop();
    for _ in 0..50 {
        player.rig.tick();
        partner.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(music(partner.project()), before);
    player.answer(true);
    until([&mut player.rig, &mut partner], "the first take", all);

    player.record();
    player.stop();
    until([&mut player.rig, &mut partner], "the second take", all);
    assert!(player.rig.recording.copies.is_flushing());
}

#[test]
fn a_new_song_keeps_its_temporary_files_until_the_disk_has_it() {
    for (is_done, notices) in [(true, 0), (false, 1)] {
        let mut rig = Rig::untitled("Anna");
        rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
            .unwrap();
        let temporary = rig.core.temporary.clone().unwrap();
        let disk = Held::by(&mut rig);
        disk.answer(is_done);
        let song = rig.song();
        rig.save_as(&song).unwrap();
        rig.tick();
        assert_eq!(temporary.exists(), !is_done);
        assert_eq!(rig.notices().len(), notices, "{:?}", rig.notices());
        if !is_done {
            fs::remove_dir_all(temporary).unwrap();
        }
    }
}
