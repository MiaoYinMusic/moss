//! One person who works in several alternatives of a song, in an order that nobody has thought
//! of. What is closed has to stay as it was left, and what is open has to be what the disk has.
//! `MOSS_RANDOM_SONGS=20000` tries that many, and `MOSS_FIRST_SONG=17` begins with that one.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use moss_project_model::demo::SplitMix64;
use moss_project_model::{AllSongs, Bpm, Editor, Person};
use moss_project_session::{OfflineInput, SessionError};
use support::TICK;

/// What somebody finds in an alternative.
#[derive(Clone, PartialEq)]
struct Found {
    project: Project,
    /// With whether they are undone.
    history: Vec<(ChangeId, String, bool)>,
    undo: Option<String>,
    redo: Option<String>,
}

impl Found {
    fn of(editor: &Editor) -> Self {
        // The list of alternatives is no part of a song, but each history shows its edits.
        let is_of_list = |label: &str| label.contains(" Alternative “");
        let history = editor.history().into_iter();
        let history = history.filter(|it| !is_of_list(&it.label));
        Self {
            project: editor.project().clone(),
            history: history.map(|it| (it.id, it.label, it.is_undone)).collect(),
            undo: editor.undo_label(UndoScope::Edits).map(Into::into),
            redo: editor.redo_label(UndoScope::Edits).map(Into::into),
        }
    }

    /// Where the regions are, and with what in them.
    fn regions(&self) -> String {
        let clips = self.project.clips().map(|clip| {
            let notes = self.project.notes(clip.source);
            format!("{clip:?} {notes:?}")
        });
        clips.collect()
    }

    #[track_caller]
    fn assert_is(&self, other: &Self, why: &str) {
        assert_eq!(self.history, other.history, "{why}");
        assert_eq!(self.project, other.project, "{why}");
        assert!(self == other, "{why}: Undo or Redo is different");
    }
}

/// All alternatives as they are after a restart, and which one is open then.
fn on_disk(song: &Path, copy: &Path, me: Person) -> (ChangeId, BTreeMap<ChangeId, Found>) {
    std::fs::create_dir_all(copy.join("files")).unwrap();
    std::fs::copy(song.join("changes.log"), copy.join("changes.log")).unwrap();
    let (mut editor, repaired) = Editor::open(copy, me).unwrap();
    assert_eq!(repaired, None);
    let open = editor.alternative();
    let mut all = BTreeMap::from([(open, Found::of(&editor))]);
    for it in editor.alternatives() {
        if it.id != open {
            let there = editor.read_alternative(it.id).unwrap();
            editor.go_to(there).unwrap();
            all.insert(it.id, Found::of(&editor));
        }
    }
    let songs = AllSongs::read(copy).unwrap();
    for (id, last) in songs.last_changes() {
        assert_eq!(last, editor.last_change(id));
        assert!(songs.song(id).as_ref() == Some(&all[&id].project), "{id:?}");
    }
    assert_eq!(songs.last_changes().count(), all.len());
    drop(editor);
    std::fs::remove_dir_all(copy).unwrap();
    (open, all)
}

/// What has not landed yet when somebody leaves the song.
#[derive(Default)]
struct OnItsWay {
    knob: Option<u8>,
    ride: bool,
}

struct Work<'a> {
    rig: Rig,
    song: PathBuf,
    random: SplitMix64,
    steps: &'a mut Vec<String>,
    keys: TrackId,
    organ: SlotId,
    voice: TrackId,
    microphone: OfflineInput,
    /// The knob of the organ has had a curve since the song was opened. It stays where the
    /// curve has left it, also when Undo takes the curve away.
    had_curve: bool,
    /// As they were left.
    closed: BTreeMap<ChangeId, Found>,
    /// The songs that Save As has left, with their logs.
    former: Vec<(PathBuf, Vec<u8>)>,
}

impl<'a> Work<'a> {
    fn new(seed: u64, steps: &'a mut Vec<String>) -> Self {
        let mut rig = Rig::new("Anna");
        let (keys, organ) = rig.add_instrument("Keys");
        let voice = |e: &mut Editor| e.add_track(TrackKind::Audio, "Voice", None);
        let voice = rig.edit(voice).unwrap();
        let mut work = Self {
            song: rig.song(),
            microphone: rig.use_offline_input(1),
            rig,
            random: SplitMix64(seed),
            steps,
            keys,
            organ,
            voice,
            had_curve: false,
            closed: BTreeMap::new(),
            former: Vec::new(),
        };
        work.prepare();
        work.make_another();
        work
    }

    /// What Moss does not remember.
    fn prepare(&mut self) {
        let preferences = Preferences {
            count_in_bars: 0,
            ..self.rig.preferences().clone()
        };
        self.rig.set_preferences(preferences).unwrap();
        self.rig.set_software_monitoring(false);
        self.microphone = self.rig.use_offline_input(1);
        self.settle();
        self.had_curve = self.has_curve();
    }

    fn has_curve(&self) -> bool {
        let curve = Automated::Parameter(self.organ, 7);
        !self.rig.project().points(curve).is_empty()
    }

    /// Also until the song knows how each plug-in has started.
    fn settle(&mut self) {
        wait(&mut self.rig);
        self.rig.until("the first settings", |session| {
            let project = session.project();
            let strips = project.strips_in_order();
            let mut slots = strips.iter().flat_map(|track| project.slots(track.id));
            slots.all(|slot| slot.device.plugin().is_none() || slot.state.is_some())
        });
    }

    fn below(&mut self, n: u64) -> u64 {
        self.random.below(n)
    }

    fn beat(&mut self) -> Ticks {
        self.below(12) as Ticks * BEAT
    }

    fn found(&self) -> Found {
        Found::of(self.rig.editor())
    }

    fn step(&mut self) {
        match self.below(20) {
            0..=9 => self.edit(),
            10 => self.record_notes(),
            11 => self.record_voice(),
            12 => self.capture(),
            13 => self.import(),
            14 => self.change_list(),
            15 => self.save_as(),
            16 => self.close_and_open(),
            17 if self.rig.editor().alternatives().len() < 6 => self.make_another(),
            _ => self.open_another(),
        }
        self.settle();
    }

    /// An edit that needs no time.
    fn edit(&mut self) {
        let (keys, voice, beat) = (self.keys, self.voice, self.beat());
        let what = self.below(12);
        let value = self.below(100);
        let of_organ = Automated::Parameter(self.organ, 7);
        let of = [Automated::Volume(keys), of_organ][value as usize % 2];
        let clips: Vec<_> = self.rig.project().clips().map(|it| it.id).collect();
        let clip = clips.get(value as usize % clips.len().max(1)).copied();
        self.steps.push(format!("edit {what}"));
        let has_curve = |rig: &Rig| !rig.project().points(of_organ).is_empty();
        let rig = &mut self.rig;
        match what {
            0 | 1 => play_note(rig, keys, beat, BEAT, 40 + value as u8 / 2),
            2 => rig
                .edit(|e| e.rename_track(voice, &format!("Voice {value}")))
                .unwrap(),
            3 => {
                let bpm = Bpm::new(80.0 + value as f64).unwrap();
                rig.edit(|e| e.set_bpm(bpm)).unwrap();
            }
            4 => {
                let slots = rig.project().slots(keys).to_vec();
                match slots.iter().find(|slot| !slot.device.is_instrument()) {
                    Some(slot) => rig.remove_plugin(slot.id).unwrap(),
                    None => drop(rig.insert_plugin(keys, effect(), None).unwrap()),
                }
            }
            // Only where a region is.
            5 => drop(rig.edit(|e| e.add_points(of, &[(beat, value as f64 / 100.0)]))),
            6 => drop(rig.edit(|e| e.delete_clips(clip.as_slice()))),
            7 => drop(rig.edit(|e| e.split_clips(clip.as_slice(), beat + BEAT / 2))),
            8 => rig.save().unwrap(),
            9 => {
                let history = rig.editor().history();
                let place = history.len() - 1 - value as usize % history.len().min(8);
                rig.edit(|e| e.go_back_to(history[place].id)).ok();
                rig.tick();
                self.had_curve |= has_curve(rig);
                if !self.is_whole() {
                    self.rig.undo(UndoScope::Edits).unwrap();
                }
            }
            10 => {
                rig.redo(UndoScope::Edits).ok();
                rig.tick();
                self.had_curve |= has_curve(rig);
                if !self.is_whole() {
                    self.rig.undo(UndoScope::Edits).unwrap();
                }
            }
            _ => {
                rig.undo(UndoScope::Edits).ok();
                rig.tick();
                self.had_curve |= has_curve(rig);
                if !self.is_whole() {
                    self.rig.redo(UndoScope::Edits).unwrap();
                }
            }
        }
        self.had_curve |= self.has_curve();
        assert!(self.is_whole());
    }

    /// Undo can take away what the other steps need.
    fn is_whole(&self) -> bool {
        let project = self.rig.project();
        let organ = project.instrument(self.keys).map(|slot| slot.id);
        organ == Some(self.organ) && project.track(self.voice).is_some()
    }

    fn play_key(&mut self) {
        let key = 40 + self.below(50) as u8;
        let on = Message::NoteOn { key, velocity: 100 };
        send(&self.rig, on);
        self.rig.play_for(MOMENT);
        send(&self.rig, Message::NoteOff { key, velocity: 0 });
        self.rig.play_for(MOMENT / 2);
    }

    /// So many times 10 ms.
    fn sing(&mut self, times: u64) {
        for _ in 0..times {
            let time = self.rig.host_time();
            self.rig.tick();
            let frames = self.rig.let_pass(TICK).len() / 2;
            self.microphone.feed(&vec![0.25; frames], time);
        }
        self.rig.tick();
    }

    fn another(&mut self) -> Option<ChangeId> {
        let open = self.rig.editor().alternative();
        let all = self.rig.editor().alternatives().into_iter();
        let all: Vec<_> = all.filter(|it| it.id != open && !it.is_gone).collect();
        let place = self.below(all.len().max(1) as u64) as usize;
        all.get(place).map(|it| it.id)
    }

    /// Nobody can leave as long as this returns the reason.
    fn try_to_leave(&mut self) -> Result<(), SessionError> {
        let result = self.rig.check_leaving();
        if let (Err(why), Some(to)) = (&result, self.another()) {
            let refused = self.rig.open_alternative(to).unwrap_err();
            assert_eq!(refused.to_string(), why.to_string());
        }
        result
    }

    fn record(&mut self, track: TrackId, perform: impl FnOnce(&mut Self)) {
        self.rig.stop();
        let beat = self.beat();
        self.rig.seek(beat);
        self.rig.select_track(Some(track));
        self.rig.tick();
        let before = self.found();
        self.rig.record().unwrap();
        perform(self);
        assert!(self.try_to_leave().is_err());
        self.rig.stop();
        let is_undone = self.below(3) == 0;
        if is_undone {
            self.try_to_leave().ok();
            assert_eq!(self.rig.undo(UndoScope::Edits).unwrap(), "Record");
        }
        self.try_to_leave().ok();
        // The last samples are still on their way.
        self.sing(3);
        (self.rig).until("the recording has landed", |s| !s.has_pending_recording());
        assert_eq!(self.found().regions() == before.regions(), is_undone);
    }

    fn record_notes(&mut self) {
        self.steps.push("record notes".into());
        self.record(self.keys, |work| {
            work.play_key();
            work.play_key();
        });
    }

    fn record_voice(&mut self) {
        self.steps.push("record a voice".into());
        self.rig.arm_track(self.voice, true);
        let times = 10 + self.below(10);
        self.record(self.voice, |work| work.sing(times));
        self.rig.arm_track(self.voice, false);
    }

    /// What was played over the song that is open.
    fn capture(&mut self) {
        self.steps.push("capture".into());
        self.rig.select_track(Some(self.keys));
        let beat = self.beat();
        self.rig.play_from(beat);
        self.rig.play_for(MOMENT);
        self.play_key();
        if self.below(2) == 0 {
            self.rig.stop();
        }
        let before = self.found();
        self.rig.capture_midi().unwrap();
        assert!(self.found().project != before.project);
    }

    fn import(&mut self) {
        self.steps.push("import".into());
        let name = format!("Hit {}.wav", self.below(5));
        let path = self.rig.folder().join(&name);
        if !path.exists() {
            let level = self.below(100) as f32 / 100.0;
            write_wav(&path, &[level; 4_800], SAMPLE_RATE, 1, Format::Float32).unwrap();
        }
        let (voice, beat) = (self.voice, self.beat());
        let count = |rig: &Rig| rig.project().clips_on(voice).count();
        let before = count(&self.rig);
        self.rig.import_audio(&path, Some(voice), beat).unwrap();
        self.try_to_leave().ok();
        self.rig
            .until("it is imported", |s| s.check_leaving().is_ok());
        assert!(count(&self.rig) > before);
    }

    fn change_list(&mut self) {
        let id = self.another().filter(|id| *id != ChangeId::MAIN);
        let Some(id) = id else { return };
        self.steps.push("list".into());
        let before = self.found();
        let name = format!("Try {}", self.below(1_000_000));
        self.rig.rename_alternative(id, &name).unwrap();
        self.rig.delete_alternative(id).unwrap();
        // The others are of no more use here.
        if self.closed.len() < 4 || self.below(2) == 0 {
            self.rig.restore_alternative(id).unwrap();
        }
        self.rig.tick();
        self.found().assert_is(&before, "the list is in no song");
        self.look_everywhere();
    }

    // ---- leaving ----------------------------------------------------------

    /// Leaves something in the hands, or nothing.
    fn begin_something(&mut self) -> OnItsWay {
        let mut begun = OnItsWay::default();
        if self.below(3) == 0 {
            let volume = Automated::Volume(self.keys);
            (self.rig).set_automation_mode(&[self.keys], AutomationMode::Latch);
            let beat = self.beat();
            self.rig.play_from(beat);
            self.rig.play_for(MOMENT);
            self.rig.hold(volume, -20.0 - self.random.below(20) as f64);
            self.rig.play_for(MOMENT);
            if self.below(2) == 0 {
                self.rig.release(volume).unwrap();
                self.rig.play_for(MOMENT);
            }
            begun.ride = true;
        }
        if self.below(3) == 0 && !self.had_curve {
            // Undo can have given it others a moment ago.
            let saved = self.settings(self.rig.project()).unwrap()[1];
            let what = "the plug-in has the settings of the song";
            support::until([&mut self.rig], what, |[rig]| organ(rig).knob() == saved);
            let knob = organ(&self.rig).knob();
            let knob = knob.wrapping_add(1 + self.below(255) as u8);
            organ(&self.rig).turn_knob(knob);
            begun.knob = Some(knob);
        }
        if self.below(3) == 0 {
            self.rig.select_track(Some(self.keys));
            self.play_key();
        }
        let text = format!("with ride {} knob {}", begun.ride, begun.knob.is_some());
        self.steps.push(text);
        begun
    }

    fn settings(&self, project: &Project) -> Option<Vec<u8>> {
        let hash = project.instrument(self.keys).unwrap().state?;
        let store = Store::open(self.song.join("files")).unwrap();
        let path = store.path(&moss_media_files::Hash(hash.0)).unwrap();
        Some(std::fs::read(path).unwrap())
    }

    /// What was in the hands is there now, and nothing else has changed.
    #[track_caller]
    fn assert_landed(&self, before: &Found, begun: &OnItsWay, now: &Found) {
        if begun.knob.is_none() && !begun.ride {
            return now.assert_is(before, "nothing was on its way");
        }
        let volume = Automated::Volume(self.keys);
        let points = |it: &Found| it.project.points(volume).to_vec();
        assert_eq!(points(now) != points(before), begun.ride, "the ride");
        assert_eq!(now.regions(), before.regions());
        let [old, new] = [before, now].map(|it| self.settings(&it.project));
        match begun.knob {
            Some(knob) => assert_eq!(new, Some(vec![1, knob, 1])),
            None => assert_eq!(new, old),
        }
        let count = now.history.len() - before.history.len();
        assert!(count <= 3, "{:?}", now.history);
    }

    /// Reads everything again. Returns what the disk has, without the one that is open.
    #[track_caller]
    fn look_everywhere(&mut self) -> BTreeMap<ChangeId, Found> {
        let editor = self.rig.editor();
        let me = editor.project().person(editor.me()).unwrap().clone();
        let copy = self.rig.folder().join("Fresh.moss");
        let (open, mut all) = on_disk(&self.song, &copy, me);
        assert_eq!(open, editor.alternative());
        let opened = all.remove(&open).unwrap();
        self.found()
            .assert_is(&opened, "the open one, as the disk has it");
        for (id, kept) in &self.closed {
            all[id].assert_is(kept, "a closed one");
        }
        all
    }

    /// The knob is where the open song has it.
    fn look_at_knob(&self) {
        if !self.had_curve {
            let saved = self.settings(self.rig.project()).map_or(0, |it| it[1]);
            assert_eq!(organ(&self.rig).knob(), saved);
        }
    }

    fn open_another(&mut self) {
        let Some(to) = self.another() else { return };
        self.steps.push("open another".into());
        let begun = self.begin_something();
        let here = self.rig.editor().alternative();
        let before = self.found();
        self.rig.open_alternative(to).unwrap();
        // What has forgotten to stop lands now.
        self.settle();
        self.had_curve = self.has_curve();
        self.rig.play_for(MOMENT);
        self.rig.release(Automated::Volume(self.keys)).unwrap();
        assert!(self.rig.capture_midi().is_err());
        if self.below(2) == 0 {
            self.rig.stop();
        }
        self.rig.tick();
        let kept = self.closed.remove(&to).unwrap();
        self.found().assert_is(&kept, "it was closed all the time");
        let all = self.look_everywhere();
        self.assert_landed(&before, &begun, &all[&here]);
        self.closed.insert(here, all[&here].clone());
        self.look_at_knob();
    }

    fn make_another(&mut self) {
        self.steps.push("new alternative".into());
        let begun = self.begin_something();
        let here = self.rig.editor().alternative();
        let before = self.found();
        let name = format!("Try {}", self.below(1_000_000));
        self.rig.new_alternative(&name).unwrap();
        self.settle();
        self.rig.play_for(MOMENT);
        self.rig.release(Automated::Volume(self.keys)).unwrap();
        self.rig.tick();
        let all = self.look_everywhere();
        self.assert_landed(&before, &begun, &all[&here]);
        assert_eq!(all[&here].project, *self.rig.project());
        self.closed.insert(here, all[&here].clone());
        self.look_at_knob();
    }

    fn close_and_open(&mut self) {
        self.steps.push("close and open".into());
        let begun = self.begin_something();
        let before = self.found();
        self.rig.open_song(&self.song);
        self.prepare();
        self.rig.play_for(MOMENT);
        self.look_everywhere();
        self.assert_landed(&before, &begun, &self.found());
        self.look_at_knob();
    }

    fn save_as(&mut self) {
        self.steps.push("save as".into());
        let name = format!("Copy {}.moss", self.former.len());
        let song = self.rig.folder().join(name);
        let whole = std::fs::read(self.song.join("changes.log")).unwrap();
        self.rig.save_as(&song).unwrap();
        let former = std::mem::replace(&mut self.song, song);
        self.former.push((former, whole));
        self.settle();
        // Each alternative has the new name now, and nothing else is different.
        let me = self.rig.project().person(self.rig.editor().me()).unwrap();
        let copy = self.rig.folder().join("Fresh.moss");
        let (_, all) = on_disk(&self.song, &copy, me.clone());
        for (id, kept) in &mut self.closed {
            let mut now = all[id].clone();
            assert_eq!(now.history.pop().unwrap().1, "Save As");
            assert_eq!(now.history, kept.history);
            assert_eq!(now.regions(), kept.regions());
            assert_eq!(now.undo, kept.undo);
            *kept = all[id].clone();
        }
        self.look_everywhere();
    }

    fn end(mut self) {
        self.look_everywhere();
        for (song, log) in &self.former {
            let now = std::fs::read(song.join("changes.log")).unwrap();
            assert!(now == *log, "the song before Save As has changed");
        }
        // Nothing went wrong on the way. Undo may say what it had to leave out.
        let mut notices = self.rig.notices();
        notices.retain(|it| !it.starts_with("Undo "));
        assert!(notices.is_empty(), "{notices:?}");
        self.rig.close();
    }
}

fn try_song(seed: u64) -> Result<(), String> {
    let mut steps = Vec::new();
    let song = || {
        let mut work = Work::new(seed, &mut steps);
        for _ in 0..12 {
            work.step();
        }
        work.end();
    };
    catch_unwind(AssertUnwindSafe(song)).map_err(|why| {
        let why = why.downcast_ref::<String>().cloned();
        let why: String = why.unwrap_or_default().chars().take(600).collect();
        format!("song {seed} after {steps:?}: {why}")
    })
}

#[test]
fn whatever_one_person_does_stays_in_its_alternative() {
    let number = |name| {
        std::env::var(name)
            .ok()
            .map(|it| it.parse::<u64>().unwrap())
    };
    let first = number("MOSS_FIRST_SONG").unwrap_or(0);
    let end = first + number("MOSS_RANDOM_SONGS").unwrap_or(40);
    let next = AtomicU64::new(first);
    let failed = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..number("MOSS_THREADS").unwrap_or(4) {
            scope.spawn(|| {
                loop {
                    let seed = next.fetch_add(1, Ordering::Relaxed);
                    if seed >= end {
                        return;
                    }
                    if let Err(why) = try_song(seed) {
                        failed.lock().unwrap().push(why);
                    }
                }
            });
        }
    });
    let failed = failed.into_inner().unwrap();
    assert!(failed.is_empty(), "{} songs: {failed:#?}", failed.len());
}
