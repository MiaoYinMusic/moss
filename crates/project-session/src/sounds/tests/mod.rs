//! What a window cannot cause: other people, files that arrive, and plugins that
//! behave strangely. The rest is in `tests/sounds.rs`.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::Sender;

use moss_audio_engine::AudioProcessor;
use moss_media_files::{Format, Hash, write_wav};
use moss_plugin_host::{
    AudioConfig, Health, KeyPress,
    ParameterEdit::{Moved, Released, Touched},
    TimedEdit, Timing,
};
use moss_project_model::{
    ChangeId, Device, NewNote, SourceId, TICKS_PER_QUARTER, Ticks, TrackKind, project_file,
};

use super::plugins::live_instance::Phase;
use super::plugins::state_saver::PluginStateSaver;
use super::*;
use crate::links::symlink;
use crate::state::{file_hash, media_hash};
use crate::support::{FakePlugins, LIMIT, Rig, Saving, TICK, difference, effect, instrument, peak};
use crate::{BounceRange, JobKind, SAMPLE_RATE, Session, SlotStatus};

const BAR: Ticks = 4 * TICKS_PER_QUARTER;

/// The session without its other parts, so that a test says what comes from there.
struct Stage {
    rig: Rig,
    is_shared: bool,
    online: BTreeSet<PersonId>,
    elsewhere: BTreeMap<PersonId, ChangeId>,
    needs: Vec<Need>,
}

impl Stage {
    fn new() -> Self {
        Self::of(Rig::new("Anna"))
    }

    fn of(rig: Rig) -> Self {
        Self {
            rig,
            is_shared: false,
            online: BTreeSet::new(),
            elsewhere: BTreeMap::new(),
            needs: Vec::new(),
        }
    }

    fn tick(&mut self, arrived: &[FileHash]) -> News {
        let session: &mut Session = &mut self.rig;
        let dirty = session.core.editor.take_dirty();
        let around = Surroundings {
            dirty: &dirty,
            needs: &self.needs,
            arrived,
            is_shared: self.is_shared,
            sharing: &session.sharing,
            here: &self.online,
            elsewhere: &self.elsewhere,
            is_recording: false,
        };
        let news = session.sounds.tick(&mut session.core, &around);
        drop(session.core.engine.poll());
        self.rig.let_pass(TICK);
        news
    }

    fn until(&mut self, what: &str, mut done: impl FnMut(&Session) -> bool) {
        let start = Instant::now();
        while !done(&self.rig) {
            let notices = &self.rig.core.changed.notices;
            assert!(start.elapsed() < LIMIT, "{what}. Notices: {notices:?}");
            self.tick(&[]);
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn rest(&mut self, milliseconds: u64) {
        let start = Instant::now();
        let time = Duration::from_millis(milliseconds);
        self.until("a rest", |_| start.elapsed() > time);
    }

    /// An instrument track with a region of some bars that has a note in it.
    fn add_song(&mut self, name: &str, bars: Ticks) -> (TrackId, SlotId, SourceId) {
        let (track, slot) = self.rig.add_instrument(name);
        let clip = self
            .rig
            .edit(|editor| editor.add_midi_clip(track, 0, bars * BAR, name));
        let source = self.rig.project().clip(clip.unwrap()).unwrap().source;
        self.add_note(source, 60);
        (track, slot, source)
    }

    fn add_note(&mut self, source: SourceId, key: u8) {
        let note = NewNote {
            hold: Default::default(),
            start: 0,
            length: TICKS_PER_QUARTER,
            key,
            velocity: 100,
        };
        (self.rig.edit(|editor| editor.add_notes(source, &[note]))).unwrap();
    }

    fn versions(&self, source: SourceId) -> usize {
        self.rig.project().versions_of(source).count()
    }

    /// Puts bytes into the store and takes the file away again. Returns where it was
    /// and where it is.
    fn hide(&self, bytes: &[u8], extension: &str) -> (FileHash, PathBuf, PathBuf) {
        let store = &self.rig.core.store;
        let hash = store.put_bytes(bytes, extension).unwrap();
        let path = store.path(&hash).unwrap();
        let hidden = self.rig.folder().join(hash.to_string());
        std::fs::rename(&path, &hidden).unwrap();
        (file_hash(hash), path, hidden)
    }
}

fn is_ready(session: &Session, slot: SlotId) -> bool {
    session.slot_state(slot).status == SlotStatus::Ready
}

fn state(session: &Session, slot: SlotId) -> Option<FileHash> {
    session.project().slot(slot)?.state
}

fn ben(stage: &mut Stage) -> PersonId {
    let ben = Rig::without_project("Ben").profile.me().clone();
    (stage.rig.edit(|editor| editor.introduce(&ben))).unwrap();
    ben.id
}

// ---- renders ----------------------------------------------------------------------

#[test]
fn what_is_shared_is_rendered_after_a_rest() {
    let mut stage = Stage::new();
    let (.., source) = stage.add_song("Keys", 1);
    stage.rest(1_300);
    assert_eq!(stage.versions(source), 0, "nobody needs it");

    stage.is_shared = true;
    stage.until("it is rendered", |session| {
        session.project().versions_of(source).count() == 1
    });
    let mut now = Instant::now();
    for key in 64..69 {
        stage.add_note(source, key);
        for _ in 0..30 {
            stage.rig.sounds.renders.now = Some(now);
            stage.tick(&[]);
            now += TICK;
        }
        assert_eq!(stage.versions(source), 1, "somebody works");
        assert!(!stage.rig.sounds.renders.is_rendering());
    }
    stage.rig.sounds.renders.now = Some(now + Duration::from_secs(1));
    let is_new = |session: &Session| {
        let project = session.project();
        let clip = project.clips().next().unwrap();
        let version = project.version_for(clip);
        version.is_some_and(|(_, fit)| fit == moss_project_model::Fit::Exact)
    };
    stage.until("it is rendered again", is_new);
    stage.rig.sounds.renders.now = None;
    let count = stage.versions(source);
    stage.rest(1_300);
    assert_eq!(stage.versions(source), count, "once is enough");
}

/// The first time that a song is shared, all of it has to be rendered. Only the first region
/// waits until nobody has changed anything for a second.
#[test]
fn one_region_after_the_other_is_rendered_without_a_pause() {
    let mut anna = Rig::new("Anna");
    let (track, _) = anna.add_instrument("Organ");
    for region in 0..9 {
        let added = anna.edit(|editor| editor.add_midi_clip(track, region * BAR, BAR, ""));
        let source = anna.project().clip(added.unwrap()).unwrap().source;
        let note = NewNote {
            hold: Default::default(),
            start: 0,
            length: TICKS_PER_QUARTER,
            key: 50 + region as u8,
            velocity: 100,
        };
        (anna.edit(|editor| editor.add_notes(source, &[note]))).unwrap();
    }
    anna.share().unwrap();
    let rendered = |session: &Session| {
        let project = session.project();
        let versions = project.clips().map(|c| project.versions_of(c.source));
        versions.map(Iterator::count).sum::<usize>()
    };
    anna.until("the first one is rendered", |s| rendered(s) > 0);
    assert!(rendered(&anna) < 9);
    anna.until("all are rendered", |s| {
        let count = rendered(s);
        // Whoever waits between two of them, does nothing in at least one tick.
        assert!(
            count == 9 || s.sounds.renders.is_rendering(),
            "a pause after {count}"
        );
        count == 9
    });
}

#[test]
fn the_newest_edit_is_rendered_first() {
    let mut stage = Stage::new();
    stage.is_shared = true;
    let songs = ["A", "B", "C"].map(|name| stage.add_song(name, 1));
    let sources = songs.map(|song| song.2);
    // That is no edit, but it changes the tracks.
    stage.until("it is known how they have started", |session| {
        (songs.iter()).all(|song| state(session, song.1).is_some())
    });
    // One file would be enough for equal ones.
    for (source, key) in sources.iter().zip(70..) {
        stage.add_note(*source, key);
    }
    stage.tick(&[]);
    stage.add_note(sources[1], 64);
    // A recording is not disturbed.
    stage.rig.core.transport.recording = true;
    stage.rest(1_300);
    assert_eq!(stage.rig.jobs().len(), 3);
    assert!(!stage.rig.sounds.renders.is_rendering());
    stage.rig.core.transport.recording = false;
    let mut order = Vec::new();
    while order.len() < 3 {
        stage.until("another one", |session| {
            let versions = |s: &SourceId| session.project().versions_of(*s).count();
            sources.iter().map(versions).sum::<usize>() > order.len()
        });
        let is_new = |i: &usize| stage.versions(sources[*i]) == 1 && !order.contains(i);
        let new: Vec<_> = (0..3).filter(is_new).collect();
        assert!(!new.is_empty(), "no new version");
        order.extend(new);
    }
    assert_eq!(order, [1, 0, 2]);
}

#[test]
fn opening_an_old_project_without_renders_does_not_write_settings() {
    let mut stage = Stage::new();
    let (_, slot, _) = stage.add_song("Keys", 1);
    // Close before the plug-in can start, as if written by 0.2.3.
    stage.rig.open();
    assert_eq!(state(&stage.rig, slot), None);
    let before = stage.rig.editor().document().clone();
    stage.rig.until("it is ready", |session| {
        is_ready(session, slot) && session.sounds.slots.is_saved()
    });
    assert_eq!(state(&stage.rig, slot), None);
    assert_eq!(*stage.rig.editor().document(), before);
    assert!(!stage.rig.prepare_parameter_edit(slot).unwrap());
    stage.until("the first settings are saved", |session| {
        state(session, slot).is_some()
    });
}

/// Opening a project must not change it, and its files are right as they are.
#[test]
fn an_older_project_gets_the_first_settings_when_it_changes() {
    older_project(|stage, source, _| stage.add_note(source, 64));
    // Who turns a knob comes back to what it was.
    older_project(|stage, _, slot| {
        assert!(!stage.rig.prepare_parameter_edit(slot).unwrap());
        stage.until("it is known", |session| state(session, slot).is_some());
        assert!(stage.rig.prepare_parameter_edit(slot).unwrap());
    });
}

fn older_project(change: impl Fn(&mut Stage, SourceId, SlotId)) {
    let mut stage = Stage::new();
    stage.rig.plugins.starts_at_random.set(true);
    let (_, slot, source) = stage.add_song("Keys", 1);
    let project = stage.rig.project();
    let job = project.render_job(project.clips().next().unwrap()).unwrap();
    let version = moss_project_model::NewVersion {
        is_cut: false,
        source,
        slots: job.slots,
        recipe: job.recipe,
        file: FileHash([7; 32]),
        gain: 1.0,
        bpm: moss_project_model::Bpm::default(),
        beat_zero: 0,
        frames: 1,
        length: job.length,
    };
    let published = stage.rig.edit(|editor| editor.publish_version(version));
    published.unwrap();
    stage.is_shared = true;
    stage.until("it is ready", |session| is_ready(session, slot));
    stage.rest(1_500);
    assert_eq!(state(&stage.rig, slot), None);
    assert_eq!(stage.versions(source), 1);

    change(&mut stage, source, slot);
    stage.until("it is rendered", |session| {
        session.project().versions_of(source).count() == 2
    });
    assert!(state(&stage.rig, slot).is_some());
    let project = stage.rig.project();
    let version = project.version_for(project.clips().next().unwrap());
    assert_eq!(version.unwrap().1, moss_project_model::Fit::Exact);
}

#[test]
fn an_edit_stops_the_render_of_the_old_notes() {
    let mut stage = Stage::new();
    stage.is_shared = true;
    let (track, _, source) = stage.add_song("Keys", 3_000);
    stage.until("it is rendering", |session| {
        (session.jobs().iter()).any(|job| job.fraction.is_some_and(|share| share > 0.0))
    });
    // Others can do what they want.
    stage.rig.add_instrument("Other");
    stage.tick(&[]);
    assert!(stage.rig.sounds.renders.is_rendering());
    stage.add_note(source, 64);
    stage.tick(&[]);
    assert!(!stage.rig.sounds.renders.is_rendering());
    (stage.rig.edit(|editor| editor.delete_tracks(&[track]))).unwrap();
    stage.rest(1_200);
    assert!(stage.rig.jobs().is_empty());
    assert_eq!(stage.versions(source), 0);
}

#[test]
fn who_is_away_is_rendered_by_somebody_else() {
    let mut stage = Stage::new();
    stage.is_shared = true;
    let ben = ben(&mut stage);
    let (track, slot, source) = stage.add_song("Keys", 1);
    (stage.rig.edit(|editor| editor.hand_over_slot(slot, ben))).unwrap();
    stage.online = [ben].into();
    stage.rest(1_300);
    assert_eq!(stage.versions(source), 0, "he does it himself");
    let status = stage.rig.slot_state(slot).status;
    assert_eq!(status, SlotStatus::SomebodyElses("Ben".into()));
    let error = stage.rig.render_track(track).unwrap_err().to_string();
    assert!(error.contains("Ben"), "{error}");

    stage.online.clear();
    stage.until("it is rendered", |session| {
        session.project().versions_of(source).count() == 1
    });
    assert!(stage.rig.render_track(track).is_ok());
}

#[test]
fn another_version_of_a_plugin_does_not_stand_in() {
    let mut stage = Stage::new();
    stage.is_shared = true;
    stage.rig.plugins.update(&instrument());
    let ben = ben(&mut stage);
    let (track, slot, of_ben) = stage.add_song("Ben's Keys", 1);
    (stage.rig.edit(|editor| editor.hand_over_slot(slot, ben))).unwrap();
    let (.., mine) = stage.add_song("My Keys", 1);
    stage.add_note(mine, 72);
    // I know that I have a new version, and have heard it.
    stage.until("mine is rendered", |session| {
        session.project().versions_of(mine).count() == 1
    });
    stage.rest(1_300);
    assert_eq!(stage.versions(of_ben), 0, "it would count as his sound");
    let error = stage.rig.render_track(track).unwrap_err().to_string();
    assert!(error.contains("Ben"), "{error}");
}

#[test]
fn clap_side_chain_changes_do_not_restart_the_plugin() {
    let mut rig = Rig::new("Anna");
    let voice = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Voice", None))
        .unwrap();
    let key = rig
        .edit(|e| e.add_track(TrackKind::Audio, "Key", None))
        .unwrap();
    let p = moss_project_model::Plugin {
        format: moss_project_model::PluginFormat::Clap,
        id: "test.gain".into(),
        ..effect()
    };
    let slot = rig.insert_plugin(voice, p, None).unwrap();
    rig.until("ready", |s| is_ready(s, slot) && state(s, slot).is_some());
    let first = rig.plugin();
    for from in [Some(key), None] {
        rig.edit(|e| e.set_side_chain(&[slot], from)).unwrap();
        rig.tick();
        assert_eq!(rig.project().slot(slot).unwrap().side_chain, from);
        assert!(Rc::ptr_eq(&first, &rig.plugin()));
        assert_eq!(rig.plugins.loads.get(), 1);
    }
}

#[test]
fn the_version_of_an_installed_plugin_is_compared() {
    let plugins = SystemPlugins::default();
    let plugin = instrument();
    let device = Device::Plugin(plugin.clone());
    assert!(!plugins.has_same_version(&device));
    let info = |version: &str| moss_plugin_host::PluginInfo {
        path: PathBuf::new(),
        id: plugin.class_id.into(),
        clap_id: String::new(),
        name: plugin.name.clone(),
        vendor: plugin.vendor.clone(),
        version: version.into(),
        categories: "Instrument".into(),
    };
    plugins.add([info("1.1")]);
    assert!(plugins.is_installed(&device) && !plugins.has_same_version(&device));
    plugins.add([info(&plugin.version)]);
    assert!(
        !plugins.is_installed(&Device::Plugin(moss_project_model::Plugin {
            format: moss_project_model::PluginFormat::AudioUnit,
            ..plugin.clone()
        }))
    );
    assert!(plugins.has_same_version(&device));
}

#[test]
fn a_track_is_rendered_again_only_once_for_each_wish() {
    let mut stage = Stage::new();
    stage.is_shared = true;
    let (track, _, source) = stage.add_song("Keys", 1);
    let (other, _, same) = stage.add_song("Same Keys", 1);
    let versions = |session: &Session| {
        let count = |source| session.project().versions_of(source).count();
        count(source) + count(same)
    };
    // One file is enough for both.
    stage.until("it is rendered", |session| versions(session) == 1);
    for (count, wishes) in [(2, &[track][..]), (3, &[track, other])] {
        for track in wishes {
            stage.rig.render_track(*track).unwrap();
        }
        stage.until("it is rendered again", |session| versions(session) == count);
        stage.rest(1_300);
        assert_eq!(versions(&stage.rig), count);
        let notices = std::mem::take(&mut stage.rig.core.changed.notices);
        assert_eq!(notices.len(), wishes.len(), "{notices:?}");
        assert!(notices.iter().all(|it| it.text.contains("is rendered")));
        assert!(stage.rig.jobs().is_empty());
    }
}

#[test]
fn a_render_waits_for_settings_that_are_on_their_way() {
    let mut stage = Stage::new();
    stage.is_shared = true;
    let ben = ben(&mut stage);
    let (_, slot, source) = stage.add_song("Keys", 1);
    let (settings, path, hidden) = stage.hide(&[1, 50, 1], "state");
    (stage.rig)
        .edit(|editor| {
            editor.set_slot_state(slot, settings)?;
            editor.hand_over_slot(slot, ben)
        })
        .unwrap();
    stage.until("the settings are missing", |session| {
        session.sounds.missing() == [settings]
    });
    std::fs::rename(hidden, path).unwrap();
    stage.tick(&[settings]);
    assert!(stage.rig.sounds.missing().is_empty());
    stage.until("it is rendered", |session| {
        session.project().versions_of(source).count() == 1
    });
}

#[test]
fn a_render_has_the_effects_that_are_heard() {
    let mut stage = Stage::new();
    let (track, slot, source) = stage.add_song("Keys", 1);
    for _ in 0..9 {
        stage.rig.insert_plugin(track, effect(), None).unwrap();
    }
    stage.until("it is ready", |session| is_ready(session, slot));
    stage.rig.render_track(track).unwrap();
    stage.until("it is rendered", |session| session.jobs().is_empty());
    let notices = &stage.rig.core.changed.notices;
    assert_eq!(stage.versions(source), 1, "{notices:?}");
    // The instrument, and eight each time.
    assert_eq!(stage.rig.plugins.loads.get(), 2 * 9);
}

#[test]
fn the_effects_of_a_file_are_heard_once() {
    let mut rig = Rig::new("Anna");
    let (track, slot) = rig.add_instrument("Keys");
    let clip = rig.edit(|editor| editor.add_midi_clip(track, 0, BAR, ""));
    let source = rig.project().clip(clip.unwrap()).unwrap().source;
    let note = NewNote {
        hold: Default::default(),
        start: 0,
        length: BAR / 2,
        key: 60,
        velocity: 100,
    };
    rig.edit(|editor| editor.add_notes(source, &[note]))
        .unwrap();
    let gain = rig.insert_plugin(track, effect(), None).unwrap();
    rig.until("both are ready", |session| {
        is_ready(session, slot) && is_ready(session, gain)
    });
    rig.plugin().turn_knob(128);
    let bounce = |rig: &mut Rig, name: &str| {
        let path = rig.folder().join(name);
        (rig.bounce(&path, BounceRange::Song, Format::Float32)).unwrap();
        rig.until("the bounce is done", |session| session.jobs().is_empty());
        let sound = moss_media_files::Sound::load(&path, SAMPLE_RATE, |_| true).unwrap();
        sound.samples[..96_000].to_vec()
    };
    let live = bounce(&mut rig, "Live.wav");
    assert!(peak(&live) > 0.01);
    rig.render_track(track).unwrap();
    rig.until("it is rendered", |session| session.jobs().is_empty());

    // Now its file plays, and the effect still runs.
    rig.plugins.running()[0].crash();
    rig.until("the file is loaded", |session| {
        let mut versions = session.project().versions_of(source);
        session.file_state(versions.next().unwrap().file) == FileState::Ready
            && !is_ready(session, slot)
    });
    assert!(is_ready(&rig, gain));
    rig.play_for(Duration::from_millis(100));
    rig.play_from(0);
    let mut heard = rig.play_for(Duration::from_millis(1_050));
    heard.truncate(96_000);
    assert!(difference(&live, &heard) < 1e-5);
    let file = bounce(&mut rig, "File.wav");
    assert!(difference(&live, &file) < 1e-5);
}

// ---- files --------------------------------------------------------------------------

/// Six files of 20 seconds in the store, and the need for one of them.
fn six_files(stage: &Stage) -> [Need; 6] {
    [0, 1, 2, 3, 4, 5].map(|i| {
        let path = stage.rig.folder().join(format!("{i}.wav"));
        let samples = vec![0.1 * i as f32; 2_000_000];
        write_wav(&path, &samples, SAMPLE_RATE, 2, Format::Pcm24).unwrap();
        Need {
            file: file_hash(stage.rig.core.store.put_file(&path).unwrap()),
            shape: Shape::faster(1.0),
            start: 0,
            end: BAR,
        }
    })
}

#[test]
fn files_come_in_the_order_in_which_they_are_heard() {
    let mut stage = Stage::new();
    let needs = six_files(&stage);
    stage.needs = needs.to_vec();
    let mut count = 0;
    let start = Instant::now();
    while count < 6 {
        assert!(start.elapsed() < LIMIT, "files did not arrive");
        let news = stage.tick(&[]).files;
        for file in &news {
            let index = needs.iter().position(|need| need.file == *file);
            // Three are read at the same time, and the next one when one is done.
            assert!(index.unwrap() < count + 3, "{index:?} after {count}");
        }
        count += news.len();
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn what_is_not_needed_any_more_makes_room() {
    let mut stage = Stage::new();
    let needs = six_files(&stage);
    stage.needs = needs.to_vec();
    let files = needs.each_ref().map(|need| need.file);
    stage.tick(&[]);
    let state = |stage: &Stage, i: usize| stage.rig.sounds.file_state(files[i]);
    let jobs = |stage: &Stage| stage.rig.sounds.files.jobs().count();
    assert_eq!(jobs(&stage), 3, "not all at once");
    assert_eq!(state(&stage, 5), FileState::Loading(0.0), "it waits");

    // The playhead jumps to the end.
    stage.needs = [5, 4, 5].map(|i| needs[i].clone()).into();
    stage.tick(&[]);
    assert_eq!(jobs(&stage), 2, "the others can wait");
    let news = Cell::new(0);
    let start = Instant::now();
    while news.get() < 2 {
        assert!(start.elapsed() < LIMIT, "files did not arrive");
        news.set(news.get() + stage.tick(&[]).files.len());
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(state(&stage, 5), FileState::Ready);
    let samples = stage
        .rig
        .sounds
        .samples(files[5], &Shape::faster(1.0))
        .unwrap();
    assert!((samples.data[0] - 0.5).abs() < 1e-5);

    // What is not needed any more stays for a while: undo may bring it back.
    stage.needs.clear();
    stage.tick(&[]);
    assert_eq!(state(&stage, 4), FileState::Ready);
}

#[test]
fn sampler_uses_the_recording_available_at_render_time() {
    let mut stage = Stage::new();
    let path = stage.rig.folder().join("Tone.wav");
    write_wav(&path, &[0.5; 96_000], SAMPLE_RATE, 2, Format::Pcm24).unwrap();
    let (file, stored, hidden) = stage.hide(&std::fs::read(path).unwrap(), "wav");
    std::fs::rename(&hidden, &stored).unwrap();
    stage.rig.sounds.files.add_to_store(file);
    let clip = stage
        .rig
        .edit(|e| {
            let track = e.add_track(TrackKind::Audio, "Voice", None)?;
            let recording = moss_project_model::NewRecording {
                file,
                frames: 48_000,
                beat_zero: 0,
                bpm: None,
                follow_tempo: false,
            };
            e.add_recording(track, recording, 0, 0, "Tone")
        })
        .unwrap();
    let job = stage.rig.slice_region(clip, SliceAt::Flex).unwrap();
    std::fs::rename(&stored, &hidden).unwrap();
    stage.until("file lost", |s| s.bounce_jobs().next().is_none());
    let why = stage.rig.take_finished_job(job).unwrap().unwrap_err();
    assert!(why.contains("Recording “Tone” is missing"), "{why}");
    assert!(!stage.rig.project().clip(clip).unwrap().muted);

    let job = stage.rig.slice_region(clip, SliceAt::Flex).unwrap();
    stage.tick(&[]);
    std::fs::rename(hidden, stored).unwrap();
    stage.tick(&[file]);
    stage.until("file received", |s| s.bounce_jobs().next().is_none());
    let result = stage.rig.take_finished_job(job).unwrap().unwrap();
    let sample = stage
        .rig
        .core
        .store
        .path(&media_hash(result.recordings[0]))
        .unwrap();
    let sound = moss_media_files::Sound::load(&sample, SAMPLE_RATE, |_| true).unwrap();
    assert!(peak(&sound.samples) > 0.4);
    assert_eq!(result.tracks.len(), 1);
    assert!(stage.rig.project().clip(clip).unwrap().muted);
}

#[test]
fn what_is_missing_is_asked_for_and_comes() {
    let mut stage = Stage::new();
    stage.is_shared = true;
    let (track, slot, _) = stage.add_song("Keys", 1);
    let (settings, settings_path, settings_hidden) = stage.hide(&[1, 50, 1], "state");
    (stage
        .rig
        .edit(|editor| editor.set_slot_state(slot, settings)))
    .unwrap();
    let path = stage.rig.folder().join("Tone.wav");
    write_wav(&path, &[0.5; 9_600], SAMPLE_RATE, 2, Format::Pcm24).unwrap();
    let (file, file_path, file_hidden) = stage.hide(&std::fs::read(path).unwrap(), "wav");
    stage.needs = vec![Need {
        file,
        shape: Shape::faster(1.0),
        start: 0,
        end: BAR,
    }];
    stage.until("both are missing", |session| {
        session.sounds.missing() == [settings, file]
    });
    assert_eq!(stage.rig.slot_state(slot).status, SlotStatus::Loading);
    assert_eq!(stage.rig.sounds.file_state(file), FileState::Missing);

    std::fs::rename(settings_hidden, settings_path).unwrap();
    std::fs::rename(file_hidden, file_path).unwrap();
    stage.tick(&[settings, file]);
    stage.until("both are there", |session| {
        is_ready(session, slot) && session.sounds.file_state(file) == FileState::Ready
    });
    assert!(stage.rig.sounds.missing().is_empty());
    assert!(stage.rig.sounds.plays_live(track));
    assert_eq!(stage.rig.plugin().knob(), 50);
}

#[test]
fn settings_that_nobody_can_send_are_a_failure() {
    let mut stage = Stage::new();
    let (_, slot, _) = stage.add_song("Keys", 1);
    let (settings, path, hidden) = stage.hide(&[1, 50, 1], "state");
    (stage
        .rig
        .edit(|editor| editor.set_slot_state(slot, settings)))
    .unwrap();
    stage.until("it says so", |session| {
        let status = session.slot_state(slot).status;
        matches!(status, SlotStatus::Crashed(why) if why.contains("missing"))
    });
    std::fs::rename(hidden, path).unwrap();
    stage.rig.restart_plugin(slot).unwrap();
    stage.until("it is ready", |session| is_ready(session, slot));
    assert_eq!(stage.rig.plugin().knob(), 50);
}

// ---- strange plugins --------------------------------------------------------------------

/// Plugins with moods that the test decides on.
#[derive(Default)]
struct MoodyHost {
    fakes: FakePlugins,
    mood: Rc<Mood>,
}

#[derive(Default)]
struct Mood {
    is_stuck: Cell<bool>,
    late: Cell<u64>,
    /// It says that something has changed whenever it is asked.
    is_restless: Cell<bool>,
    /// Its settings contain the time, so to say.
    is_forgetful: Cell<bool>,
    count: Cell<u32>,
}

struct Moody(Box<dyn LoadedPlugin>, Rc<Mood>);

impl Moody {
    fn count(&self) -> u32 {
        self.1.count.update(|count| count + 1);
        self.1.count.get()
    }
}

impl PluginHost for MoodyHost {
    fn build(&self, plugin: &moss_project_model::Device) -> Option<([u8; 16], u64)> {
        self.fakes.build(plugin)
    }

    fn revision(&self) -> u64 {
        self.fakes.revision()
    }

    fn installed(&self) -> Vec<moss_project_model::Device> {
        self.fakes.installed()
    }

    fn is_installed(&self, plugin: &moss_project_model::Device) -> bool {
        self.fakes.is_installed(plugin)
    }

    fn load(
        &self,
        plugin: &moss_project_model::Device,
        config: AudioConfig,
        offline: bool,
    ) -> Reply<(Box<dyn LoadedPlugin>, Box<dyn AudioProcessor>)> {
        let reply = self.fakes.load(plugin, config, offline);
        let mood = self.mood.clone();
        Box::pin(async move {
            let (plugin, processor) = reply.await?;
            let plugin: Box<dyn LoadedPlugin> = match offline {
                true => plugin,
                false => Box::new(Moody(plugin, mood)),
            };
            Ok((plugin, processor))
        })
    }
}

impl LoadedPlugin for Moody {
    fn output_names(&self) -> &[String] {
        self.0.output_names()
    }

    fn health(&self) -> Health {
        match self.1.is_stuck.get() {
            true => Health::NotResponding,
            false => self.0.health(),
        }
    }

    fn changes(&self) -> u32 {
        match self.1.is_restless.get() {
            true => self.count(),
            false => self.0.changes(),
        }
    }

    fn save_state(&self) -> Reply<Vec<u8>> {
        let reply = self.0.save_state();
        let count = self.1.is_forgetful.get().then(|| self.count() as u8);
        let mood = self.1.clone();
        Box::pin(async move {
            std::future::poll_fn(|_| match mood.is_stuck.get() {
                true => std::task::Poll::Pending,
                false => std::task::Poll::Ready(()),
            })
            .await;
            let mut state = reply.await?;
            state.extend(count);
            Ok(state)
        })
    }

    fn load_state(&self, mut state: Vec<u8>) -> Reply<()> {
        if self.1.is_forgetful.get() {
            state.pop();
        }
        self.0.load_state(state)
    }

    fn open_editor(&self) -> Reply<()> {
        self.0.open_editor()
    }

    fn close_editor(&self) -> Reply<()> {
        self.0.close_editor()
    }

    fn is_editor_open(&self) -> bool {
        self.0.is_editor_open()
    }

    fn take_keys(&self) -> Vec<KeyPress> {
        self.0.take_keys()
    }

    fn take_quit_request(&self) -> bool {
        self.0.take_quit_request()
    }

    fn take_edits(&self) -> Vec<TimedEdit> {
        self.0.take_edits()
    }

    fn latency(&self) -> u32 {
        self.0.latency()
    }

    fn timing(&self) -> Timing {
        Timing {
            late: self.1.late.get(),
            ..self.0.timing()
        }
    }
}

fn moody() -> (Rc<MoodyHost>, Stage) {
    let host = Rc::new(MoodyHost::default());
    let rig = Rig::with_plugins("Anna", host.clone());
    (host, Stage::of(rig))
}

#[test]
fn unchanged_reports_from_an_open_plugin_do_not_stop_shared_renders() {
    let (host, mut stage) = moody();
    let (track, slot, source) = stage.add_song("Keys", 1);
    stage.rig.open_plugin_window(slot).unwrap();
    stage.until(
        "the window is open and the starting settings are saved",
        |s| s.slot_state(slot).window_is_open && state(s, slot).is_some(),
    );
    let started = state(&stage.rig, slot);
    host.mood.is_restless.set(true);
    stage.rig.sounds.slots.hurry();
    stage.tick(&[]);
    assert!(stage.rig.sounds.slots.is_saved());
    assert!(stage.rig.sounds.slots.is_unsaved(track));

    stage.is_shared = true;
    let now = Instant::now();
    stage.rig.sounds.renders.now = Some(now);
    stage.tick(&[]);
    stage.rig.sounds.renders.now = Some(now + Duration::from_secs(2));
    stage.tick(&[]);
    assert!(stage.rig.sounds.renders.is_rendering());
    stage.until("the region is rendered", |s| {
        s.project().versions_of(source).next().is_some()
    });
    assert_eq!(state(&stage.rig, slot), started);
}

#[test]
fn who_is_late_or_stuck_is_marked() {
    let (host, mut stage) = moody();
    let (track, slot, _) = stage.add_song("Keys", 1);
    stage.until("it is ready", |session| is_ready(session, slot));
    host.mood.late.set(5);
    stage.tick(&[]);
    assert_eq!(stage.rig.slot_state(slot).status, SlotStatus::Late);
    stage.until("it has caught up", |session| is_ready(session, slot));

    host.mood.is_stuck.set(true);
    stage.tick(&[]);
    let status = stage.rig.slot_state(slot).status;
    assert!(matches!(status, SlotStatus::Crashed(_)), "{status:?}");
    assert!(stage.rig.sounds.plays_live(track), "it may come back");
    host.mood.is_stuck.set(false);
    stage.tick(&[]);
    assert!(is_ready(&stage.rig, slot));
    assert_eq!(host.fakes.loads.get(), 1);

    host.mood.is_stuck.set(true);
    stage.tick(&[]);
    stage.rig.restart_plugin(slot).unwrap();
    host.mood.is_stuck.set(false);
    stage.until("another one is there", |session| is_ready(session, slot));
    assert_eq!(host.fakes.loads.get(), 2);
    stage.rig.restart_plugin(slot).unwrap();
    stage.tick(&[]);
    assert_eq!(host.fakes.loads.get(), 2, "nothing is wrong with it");
}

#[test]
fn a_restless_plugin_is_rendered_and_bounced_all_the_same() {
    let (host, mut stage) = moody();
    let (_, slot, source) = stage.add_song("Keys", 1);
    host.mood.is_restless.set(true);
    stage.until("it is ready", |session| is_ready(session, slot));
    stage.until("it has started", |session| state(session, slot).is_some());
    let started = state(&stage.rig, slot);
    let path = stage.rig.folder().join("Song.wav");
    (stage.rig)
        .bounce(&path, BounceRange::Song, Format::Pcm24)
        .unwrap();
    let start = Instant::now();
    stage.until("it is bounced", |session| session.jobs().is_empty());
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(path.exists());
    stage.is_shared = true;
    stage.until("it is rendered", |session| {
        session.project().versions_of(source).count() == 1
    });
    assert_eq!(state(&stage.rig, slot), started);
}

#[test]
fn settings_that_are_never_the_same_are_saved_if_the_user_was_there() {
    let (host, mut stage) = moody();
    let (_, slot, _) = stage.add_song("Keys", 1);
    host.mood.is_forgetful.set(true);
    stage.until("it has started", |session| state(session, slot).is_some());
    let started = state(&stage.rig, slot);
    let plugin = host.fakes.running().remove(0);
    // As many plugins do some time after they were loaded.
    plugin.turn_knob(0);
    stage.rest(1_300);
    assert_eq!(state(&stage.rig, slot), started);
    stage.rig.open_plugin_window(slot).unwrap();
    stage.tick(&[]);
    plugin.turn_knob(9);
    stage.until("it is saved", |session| state(session, slot) != started);
    let saved = state(&stage.rig, slot).unwrap();
    let path = stage.rig.core.store.path(&media_hash(saved)).unwrap();
    assert_eq!(std::fs::read(path).unwrap()[..3], [1, 9, 1]);
}

#[test]
fn a_plugin_that_cannot_save_says_so_once() {
    let mut stage = Stage::new();
    let (_, slot, _) = stage.add_song("Keys", 1);
    stage.until("it is ready", |session| is_ready(session, slot));
    let seen = RefCell::new(Vec::new());
    let plugin = stage.rig.plugin();
    plugin.turn_knob(9);
    // The folder of the project is gone, for example with a disk.
    let files = stage.rig.song().join("files");
    std::fs::rename(&files, stage.rig.folder().join("gone")).unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(4_500) {
        stage.tick(&[]);
        let notices = std::mem::take(&mut stage.rig.core.changed.notices);
        seen.borrow_mut()
            .extend(notices.into_iter().map(|it| it.text));
        thread::sleep(Duration::from_millis(5));
    }
    let seen = seen.into_inner();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(seen[0].contains("Fake Organ"), "{seen:?}");
    assert!(!seen[0].contains(".."), "{seen:?}");
    assert_eq!(plugin.knob(), 9, "it goes on");
    std::fs::rename(stage.rig.folder().join("gone"), files).unwrap();
    stage.until("it is saved after all", |session| {
        session.project().slot(slot).unwrap().state.is_some()
    });
    assert_eq!(stage.rig.core.changed.notices, []);
    let jobs = stage.rig.jobs();
    assert!(jobs.iter().all(|job| job.kind != JobKind::Bouncing));
}

/// A VST3 effect on a voice, with its window open, and a track that can be its side chain.
fn effect_with_a_key(stage: &mut Stage) -> (SlotId, TrackId) {
    let [voice, key] = ["Voice", "Key"].map(|name| {
        let track = stage
            .rig
            .edit(|e| e.add_track(TrackKind::Audio, name, None));
        track.unwrap()
    });
    let slot = stage.rig.insert_plugin(voice, effect(), None).unwrap();
    stage.until("it has started", |session| {
        is_ready(session, slot) && state(session, slot).is_some()
    });
    stage.rig.open_plugin_window(slot).unwrap();
    stage.tick(&[]);
    (slot, key)
}

/// A VST3 has to start again for a side chain.
#[test]
fn a_new_side_chain_waits_until_a_knob_is_saved() {
    let (host, mut stage) = moody();
    let (slot, key) = effect_with_a_key(&mut stage);
    host.fakes.running()[0].turn_knob(9);
    stage.tick(&[]);
    (stage.rig.edit(|e| e.set_side_chain(&[slot], Some(key)))).unwrap();
    stage.until("another one is there", |session| {
        host.fakes.loads.get() == 2 && is_ready(session, slot)
    });
    assert_eq!(host.fakes.running()[0].knob(), 9);
}

const ROUTE_WAITS: &str =
    "The side chain or output change will take effect after Moss saves the plug-in settings.";

fn settings_disk_notice(session: &Session) -> Option<&str> {
    session.core.changed.notices.iter().find_map(|notice| {
        notice
            .text
            .starts_with("The change could not be saved and was not made:")
            .then_some(notice.text.as_str())
    })
}

#[test]
fn a_refused_settings_edit_explains_why_the_side_chain_waits() {
    for keep_side_chain in [true, false] {
        let (host, mut stage) = moody();
        let (slot, key) = effect_with_a_key(&mut stage);
        let started = state(&stage.rig, slot);
        host.fakes.running()[0].turn_knob(9);
        stage
            .rig
            .edit(|e| e.set_side_chain(&[slot], Some(key)))
            .unwrap();
        stage.tick(&[]);
        if !keep_side_chain {
            let undone = stage
                .rig
                .undo(moss_project_model::UndoScope::Everything)
                .unwrap();
            assert_eq!(undone, "Change Side Chain");
        }
        stage.rig.core.editor.folder_mut().unwrap().break_log();

        stage.until("the log has refused the settings", |session| {
            settings_disk_notice(session).is_some()
        });
        let notice = settings_disk_notice(&stage.rig).unwrap();
        assert_eq!(notice.contains(ROUTE_WAITS), keep_side_chain, "{notice}");
        assert_eq!(host.fakes.loads.get(), 1);
        assert_eq!(host.fakes.running()[0].knob(), 9);
        assert_eq!(state(&stage.rig, slot), started);

        stage.rig.core.editor.folder_mut().unwrap().mend_log();
        if keep_side_chain {
            assert_eq!(knob_of_the_next_one(&host, &mut stage, slot), 9);
        } else {
            stage.until("the knob is saved", |session| {
                state(session, slot) != started
            });
            assert_eq!(host.fakes.loads.get(), 1);
        }
    }
}

#[test]
fn a_refused_settings_file_explains_why_a_side_chain_added_during_the_save_waits() {
    let mut stage = Stage::new();
    let (slot, key) = effect_with_a_key(&mut stage);
    let started = state(&stage.rig, slot);
    let write = hold_knob_save(&mut stage, slot);
    stage
        .rig
        .edit(|e| e.set_side_chain(&[slot], Some(key)))
        .unwrap();
    let files = stage.rig.song().join("files");
    let put_away = stage.rig.folder().join("gone");
    std::fs::rename(&files, &put_away).unwrap();
    drop(write);

    let refused = |session: &Session| {
        session.core.changed.notices.iter().position(|notice| {
            notice
                .text
                .starts_with("The settings of “Fake Gain” on “Voice” cannot be saved:")
        })
    };
    stage.until("the settings file could not be saved", |session| {
        refused(session).is_some()
    });
    let notice = &stage.rig.core.changed.notices[refused(&stage.rig).unwrap()].text;
    assert!(notice.contains(ROUTE_WAITS), "{notice}");
    assert_eq!(state(&stage.rig, slot), started);
    assert_eq!(stage.rig.plugins.loads.get(), 1);
    assert_eq!(stage.rig.plugin().knob(), 9);

    std::fs::rename(put_away, files).unwrap();
    let loads = stage.rig.plugins.clone();
    stage.until("another one is there", |session| {
        loads.loads.get() == 2 && is_ready(session, slot)
    });
    assert_eq!(stage.rig.plugin().knob(), 9);
}

/// Somebody tries a knob and puts it back, and sets it to 9 later. A plug-in that says all
/// the time that something has changed is saved only every ten seconds.
fn turn_a_knob_to_nine(host: &MoodyHost, stage: &mut Stage, reports_all_the_time: bool) {
    let plugin = host.fakes.running().remove(0);
    plugin.turn_knob(5);
    stage.tick(&[]);
    plugin.turn_knob(0);
    stage.rest(1_300);
    host.mood.is_restless.set(reports_all_the_time);
    plugin.turn_knob(9);
    drop(plugin);
    stage.rest(if reports_all_the_time { 3_000 } else { 300 });
}

/// The knob of the instance that has taken the place of the first one.
fn knob_of_the_next_one(host: &MoodyHost, stage: &mut Stage, slot: SlotId) -> u8 {
    stage.until("another one is there", |session| {
        host.fakes.loads.get() == 2 && is_ready(session, slot)
    });
    host.fakes.running()[0].knob()
}

#[test]
fn a_new_side_chain_does_not_take_back_a_knob() {
    let knobs = [false, true].map(|reports_all_the_time| {
        let (host, mut stage) = moody();
        let (slot, key) = effect_with_a_key(&mut stage);
        turn_a_knob_to_nine(&host, &mut stage, reports_all_the_time);
        (stage.rig.edit(|e| e.set_side_chain(&[slot], Some(key)))).unwrap();
        knob_of_the_next_one(&host, &mut stage, slot)
    });
    assert_eq!(knobs, [9, 9]);
}

/// Everybody can add an output, also to somebody else's instrument.
#[test]
fn a_new_output_does_not_take_back_a_knob() {
    let knobs = [false, true].map(|reports_all_the_time| {
        let (host, mut stage) = moody();
        host.fakes
            .outputs
            .replace(vec!["Main".into(), "Room".into()]);
        let (track, slot, _) = stage.add_song("Keys", 1);
        stage.until("it has started", |session| {
            is_ready(session, slot) && state(session, slot).is_some()
        });
        stage.rig.open_plugin_window(slot).unwrap();
        turn_a_knob_to_nine(&host, &mut stage, reports_all_the_time);
        (stage.rig.edit(|e| e.add_output_bus(track))).unwrap();
        knob_of_the_next_one(&host, &mut stage, slot)
    });
    assert_eq!(knobs, [9, 9]);
}

#[test]
fn a_refused_first_settings_edit_explains_why_the_output_waits() {
    let (host, mut stage) = moody();
    host.fakes.starts_at_random.set(true);
    host.fakes.saving.set(Saving::NoAnswer);
    host.fakes
        .outputs
        .replace(vec!["Main".into(), "Room".into()]);
    let track = stage
        .rig
        .edit(|e| e.add_track(TrackKind::Instrument, "Keys", None))
        .unwrap();
    let plugin = moss_project_model::Plugin {
        format: moss_project_model::PluginFormat::Clap,
        id: "test.organ".into(),
        ..instrument()
    };
    let slot = stage.rig.insert_plugin(track, plugin, None).unwrap();
    stage.until("the instrument has started", |s| {
        is_ready(s, slot) && s.project().slot(slot).unwrap().output_names.len() == 2
    });
    let (started, write) = keeper(&mut stage.rig, slot).unwrap().hold_next_write();
    let first = host.fakes.running().remove(0);
    host.fakes.saving.set(Saving::Works);
    first.saving.set(Saving::Works);
    stage.until("the starting settings are at the disk", |_| {
        started.try_recv().is_ok()
    });
    assert_eq!(state(&stage.rig, slot), None);

    // A knob change, rather than an initial read by itself, holds up a reroute.
    stage.rig.open_plugin_window(slot).unwrap();
    stage.until("the window is open", |s| s.slot_state(slot).window_is_open);
    first.turn_knob(9);
    stage.rig.edit(|e| e.add_output_bus(track)).unwrap();
    stage.rig.core.editor.folder_mut().unwrap().break_log();
    drop(write);

    stage.until("the log has refused the first settings", |session| {
        settings_disk_notice(session).is_some()
    });
    let notice = settings_disk_notice(&stage.rig).unwrap();
    assert!(notice.contains(ROUTE_WAITS), "{notice}");
    assert_eq!(host.fakes.loads.get(), 1);
    assert_eq!(state(&stage.rig, slot), None);
    assert_eq!(first.knob(), 9);

    stage.rig.core.editor.folder_mut().unwrap().mend_log();
    drop(first);
    assert_eq!(knob_of_the_next_one(&host, &mut stage, slot), 9);
    assert!(state(&stage.rig, slot).is_some());
}

#[test]
fn a_refused_first_settings_file_is_reported_again_when_an_output_waits() {
    let mut stage = Stage::new();
    let host = stage.rig.plugins.clone();
    host.saving.set(Saving::Refused);
    host.outputs.replace(vec!["Main".into(), "Room".into()]);
    let (track, slot) = stage.rig.add_instrument("Keys");
    stage.until("the instrument has started without a baseline", |session| {
        is_ready(session, slot)
            && session.project().slot(slot).unwrap().output_names.len() == 2
            && session
                .sounds
                .slots
                .live
                .iter()
                .find(|live| live.slot == slot)
                .and_then(|live| live.keeper())
                .is_some_and(|keeper| !keeper.waits_for_first())
    });
    assert_eq!(state(&stage.rig, slot), None);
    let first = stage.rig.plugin();
    stage.rig.open_plugin_window(slot).unwrap();
    stage.until("the window is open", |s| s.slot_state(slot).window_is_open);
    let files = stage.rig.song().join("files");
    let put_away = stage.rig.folder().join("gone");
    std::fs::rename(&files, &put_away).unwrap();
    host.saving.set(Saving::Works);
    first.saving.set(Saving::Works);
    first.turn_knob(9);
    drop(first);

    let refused = |session: &Session| {
        session.core.changed.notices.iter().position(|notice| {
            notice
                .text
                .starts_with("The settings of “Fake Organ” on “Keys” cannot be saved:")
        })
    };
    stage.until("the first settings file could not be saved", |session| {
        refused(session).is_some()
    });
    let notice = &stage.rig.core.changed.notices[refused(&stage.rig).unwrap()].text;
    assert!(!notice.contains(ROUTE_WAITS), "{notice}");
    stage.rig.core.changed.notices.clear();
    stage.rig.edit(|e| e.add_output_bus(track)).unwrap();
    stage.until(
        "the first settings file still could not be saved",
        |session| refused(session).is_some(),
    );
    let notice = &stage.rig.core.changed.notices[refused(&stage.rig).unwrap()].text;
    assert!(notice.contains(ROUTE_WAITS), "{notice}");
    assert_eq!(host.loads.get(), 1);
    assert_eq!(state(&stage.rig, slot), None);

    std::fs::rename(put_away, files).unwrap();
    stage.until("another one is there", |session| {
        host.loads.get() == 2 && is_ready(session, slot)
    });
    assert_eq!(stage.rig.plugin().knob(), 9);
    assert!(state(&stage.rig, slot).is_some());
}

#[test]
fn a_plugin_that_cannot_be_saved_goes_on_without_a_new_side_chain() {
    let (host, mut stage) = moody();
    let (slot, key) = effect_with_a_key(&mut stage);
    let first = host.fakes.running().remove(0);
    first.saving.set(Saving::Refused);
    first.turn_knob(9);
    stage.until("Moss says so", |session| {
        let notices = &session.core.changed.notices;
        notices.iter().any(|it| it.text.contains("cannot be saved"))
    });
    (stage.rig.edit(|e| e.set_side_chain(&[slot], Some(key)))).unwrap();
    stage.rest(1_300);
    assert_eq!(host.fakes.loads.get(), 1, "its settings are only in there");
    let notices = &stage.rig.core.changed.notices;
    let of_side_chain = notices.iter().filter(|it| it.text.contains("side chain"));
    assert_eq!(of_side_chain.count(), 1, "{notices:?}");
    first.saving.set(Saving::Works);
    drop(first);
    assert_eq!(knob_of_the_next_one(&host, &mut stage, slot), 9);
}

/// Its settings are different at each save, and it reports changes all the time.
#[test]
fn a_new_side_chain_does_not_wait_until_the_window_is_closed() {
    let (host, mut stage) = moody();
    host.mood.is_forgetful.set(true);
    let (slot, key) = effect_with_a_key(&mut stage);
    host.mood.is_restless.set(true);
    host.fakes.running()[0].turn_knob(9);
    stage.tick(&[]);
    (stage.rig.edit(|e| e.set_side_chain(&[slot], Some(key)))).unwrap();
    let start = Instant::now();
    stage.until("another one is there, or nothing happens", |_| {
        host.fakes.loads.get() == 2 || start.elapsed() > Duration::from_secs(15)
    });
    assert_eq!(host.fakes.loads.get(), 2, "the window is still open");
    assert_eq!(knob_of_the_next_one(&host, &mut stage, slot), 9);
}

/// A big sampler can take two seconds to hand over its settings, and somebody goes on with it
/// meanwhile.
#[test]
fn a_new_side_chain_keeps_a_knob_that_is_turned_while_the_settings_are_on_their_way() {
    let ways = [(false, true), (true, true), (true, false)];
    let knobs = ways.map(|(reports_all_the_time, is_turned_before)| {
        let (host, mut stage) = moody();
        let (slot, key) = effect_with_a_key(&mut stage);
        host.mood.is_restless.set(reports_all_the_time);
        let plugin = host.fakes.running().remove(0);
        plugin.takes.set(Duration::from_millis(2_000));
        let turn = |value| {
            // Its window reports the hand, too.
            plugin.gesture(0, Touched(7));
            plugin.turn_knob(value);
            plugin.gesture(0, Released(7));
        };
        if is_turned_before {
            turn(5);
            stage.tick(&[]);
        }
        (stage.rig.edit(|e| e.set_side_chain(&[slot], Some(key)))).unwrap();
        stage.rest(2_500);
        if is_turned_before {
            turn(7);
        }
        stage.rest(1_700);
        turn(9);
        drop(plugin);
        knob_of_the_next_one(&host, &mut stage, slot)
    });
    assert_eq!(knobs, [9, 9, 9]);
}

#[test]
fn a_new_side_chain_waits_for_a_hand_that_does_not_rest() {
    let (host, mut stage) = moody();
    let (slot, key) = effect_with_a_key(&mut stage);
    let plugin = host.fakes.running().remove(0);
    plugin.takes.set(Duration::from_millis(300));
    (stage.rig.edit(|e| e.set_side_chain(&[slot], Some(key)))).unwrap();
    let start = Instant::now();
    let mut last = 0;
    while start.elapsed() < Duration::from_secs(6) {
        last = 1 + (start.elapsed().as_millis() / 25) as u8;
        plugin.turn_knob(last);
        stage.rest(25);
    }
    assert_eq!(host.fakes.loads.get(), 1, "the hand is on it");
    drop(plugin);
    assert_eq!(knob_of_the_next_one(&host, &mut stage, slot), last);
}

#[test]
fn a_new_side_chain_waits_until_a_knob_is_let_go() {
    let (host, mut stage) = moody();
    let (slot, key) = effect_with_a_key(&mut stage);
    let started = state(&stage.rig, slot);
    let plugin = host.fakes.running().remove(0);
    plugin.gesture(0, Touched(7));
    plugin.gesture(0, Moved(7, 0.2));
    stage.until("it is saved", |session| state(session, slot) != started);
    (stage.rig.edit(|e| e.set_side_chain(&[slot], Some(key)))).unwrap();
    stage.rest(1_000);
    assert_eq!(host.fakes.loads.get(), 1, "the hand is on it");
    plugin.gesture(0, Moved(7, 0.4));
    plugin.gesture(0, Released(7));
    drop(plugin);
    assert_eq!(knob_of_the_next_one(&host, &mut stage, slot), 102);
}

/// The first choice has asked for the settings, but the second one needs newer ones.
#[test]
fn a_side_chain_that_is_undone_does_not_hurry_the_next_one() {
    let (host, mut stage) = moody();
    let (slot, key) = effect_with_a_key(&mut stage);
    host.mood.is_restless.set(true);
    let plugin = host.fakes.running().remove(0);
    plugin.takes.set(Duration::from_millis(1_000));
    (stage.rig.edit(|e| e.set_side_chain(&[slot], Some(key)))).unwrap();
    stage.rest(3_300);
    (stage.rig.edit(|e| e.set_side_chain(&[slot], None))).unwrap();
    stage.rest(1_500);
    assert_eq!(host.fakes.loads.get(), 1, "nothing is new");
    plugin.turn_knob(9);
    drop(plugin);
    stage.tick(&[]);
    (stage.rig.edit(|e| e.set_side_chain(&[slot], Some(key)))).unwrap();
    assert_eq!(knob_of_the_next_one(&host, &mut stage, slot), 9);
}

#[test]
fn a_knob_after_an_unchanged_reply_for_a_cancelled_side_chain_is_unsaved() {
    let mut stage = Stage::new();
    let (slot, key) = effect_with_a_key(&mut stage);
    let track = stage.rig.project().slot(slot).unwrap().track;
    let started = state(&stage.rig, slot);
    let plugin = stage.rig.plugin();

    plugin.keeps_settings.set(true);
    stage
        .rig
        .edit(|e| e.set_side_chain(&[slot], Some(key)))
        .unwrap();
    stage.tick(&[]);
    assert!(
        !stage.rig.sounds.slots.is_saved(),
        "the reply is still held"
    );
    stage.rig.edit(|e| e.set_side_chain(&[slot], None)).unwrap();
    stage.tick(&[]);
    plugin.keeps_settings.set(false);
    stage.tick(&[]);
    assert!(stage.rig.sounds.slots.is_saved());
    assert!(!stage.rig.sounds.slots.is_unsaved(track));

    plugin.turn_knob(plugin.knob() ^ 128);
    stage.tick(&[]);
    assert_eq!(state(&stage.rig, slot), started);
    assert!(stage.rig.sounds.slots.is_unsaved(track));
    let live = stage
        .rig
        .sounds
        .slots
        .live
        .iter()
        .find(|live| live.slot == slot)
        .unwrap();
    assert!(!live.keeper().unwrap().is_restless());
}

#[test]
fn a_knob_after_a_turn_that_was_put_back_is_unsaved() {
    let mut stage = Stage::new();
    let (slot, _) = effect_with_a_key(&mut stage);
    let track = stage.rig.project().slot(slot).unwrap().track;
    let plugin = stage.rig.plugin();

    let initial = plugin.knob();
    plugin.turn_knob(initial.wrapping_add(1));
    plugin.turn_knob(initial);
    stage.rig.sounds.slots.hurry();
    stage.tick(&[]);
    assert!(!stage.rig.sounds.slots.is_unsaved(track));

    plugin.turn_knob(initial ^ 128);
    stage.tick(&[]);
    assert!(stage.rig.sounds.slots.is_unsaved(track));
}

#[test]
fn a_pending_read_is_unsaved_even_before_a_change_is_reported() {
    let mut stage = Stage::new();
    let (slot, key) = effect_with_a_key(&mut stage);
    let track = stage.rig.project().slot(slot).unwrap().track;
    let started = state(&stage.rig, slot);
    let plugin = stage.rig.plugin();
    plugin.turn_silently(plugin.knob() ^ 128);
    plugin.keeps_settings.set(true);

    stage
        .rig
        .edit(|e| e.set_side_chain(&[slot], Some(key)))
        .unwrap();
    stage.tick(&[]);
    stage.rig.edit(|e| e.set_side_chain(&[slot], None)).unwrap();
    stage.tick(&[]);
    stage.rig.sounds.slots.hurry();
    assert!(stage.rig.sounds.slots.is_unsaved(track));

    plugin.keeps_settings.set(false);
    stage.until("the earlier request has saved the knob", |s| {
        state(s, slot) != started && s.sounds.slots.is_saved()
    });
}

#[test]
fn a_knob_turned_before_closing_is_saved_after_an_older_reply() {
    let (host, mut stage) = moody();
    let (slot, _) = effect_with_a_key(&mut stage);
    let started = state(&stage.rig, slot);
    let plugin = host.fakes.running().remove(0);
    let initial = plugin.knob();
    plugin.turn_knob(initial.wrapping_add(1));
    plugin.turn_knob(initial);
    plugin.keeps_settings.set(true);
    stage.rig.sounds.slots.hurry();
    stage.tick(&[]);
    assert!(!stage.rig.sounds.slots.is_saved());

    let turned = initial ^ 128;
    plugin.turn_knob(turned);
    plugin.close_window();
    host.mood.is_forgetful.set(true);
    stage.rig.sounds.slots.hurry();
    plugin.keeps_settings.set(false);
    stage.until("both replies have been dealt with", |s| {
        s.sounds.slots.is_saved()
    });

    let saved = state(&stage.rig, slot);
    assert_ne!(saved, started);
    let path = stage
        .rig
        .core
        .store
        .path(&media_hash(saved.unwrap()))
        .unwrap();
    assert_eq!(std::fs::read(path).unwrap()[1], turned);
}

#[test]
fn a_knob_whose_save_is_retried_for_a_bounce_is_unsaved() {
    let mut stage = Stage::new();
    let (slot, _) = effect_with_a_key(&mut stage);
    let track = stage.rig.project().slot(slot).unwrap().track;
    let started = state(&stage.rig, slot);
    let plugin = stage.rig.plugin();
    plugin.saving.set(Saving::Refused);
    plugin.turn_knob(plugin.knob() ^ 128);
    stage.rig.sounds.slots.hurry();
    stage.tick(&[]);
    assert_eq!(state(&stage.rig, slot), started);
    assert!(stage.rig.sounds.slots.is_saved());
    assert!(!stage.rig.sounds.slots.is_unsaved(track));

    plugin.saving.set(Saving::Works);
    stage.rig.sounds.slots.hurry();
    assert!(stage.rig.sounds.slots.is_unsaved(track));
    stage.until("the knob is saved on retry", |session| {
        state(session, slot) != started
    });
    assert!(!stage.rig.sounds.slots.is_unsaved(track));
}

#[test]
fn a_new_side_chain_waits_for_a_knob_of_moss_that_is_still_turning() {
    let mut stage = Stage::new();
    let (slot, key) = effect_with_a_key(&mut stage);
    stage.rig.close_plugin_window(slot);
    stage.until("its knobs are known", |session| {
        session.plugin_parameters(slot).is_some()
    });
    let plugin = stage.rig.plugin();
    plugin.delay_set.set(true);
    stage.rig.set_plugin_parameter(slot, 7, 0.4).unwrap();
    (stage.rig.edit(|e| e.set_side_chain(&[slot], Some(key)))).unwrap();
    stage.rest(500);
    let loads = stage.rig.plugins.clone();
    assert_eq!(loads.loads.get(), 1, "it has not answered yet");
    plugin.delay_set.set(false);
    drop(plugin);
    stage.until("another one is there", |session| {
        loads.loads.get() == 2 && is_ready(session, slot)
    });
    assert_eq!(stage.rig.plugin().knob(), 102);
}

/// It has reported a change of its own, and there is nothing of anybody in it.
#[test]
fn an_untouched_plugin_that_cannot_be_saved_gets_its_side_chain() {
    let (host, mut stage) = moody();
    let (slot, key) = effect_with_a_key(&mut stage);
    stage.rig.close_plugin_window(slot);
    let started = state(&stage.rig, slot);
    let plugin = host.fakes.running().remove(0);
    plugin.turn_knob(9);
    stage.until("it is saved", |session| state(session, slot) != started);
    plugin.saving.set(Saving::Refused);
    plugin.turn_knob(5);
    drop(plugin);
    stage.until("Moss says so", |session| {
        let notices = &session.core.changed.notices;
        notices.iter().any(|it| it.text.contains("cannot be saved"))
    });
    (stage.rig.edit(|e| e.set_side_chain(&[slot], Some(key)))).unwrap();
    assert_eq!(knob_of_the_next_one(&host, &mut stage, slot), 9);
}

/// Many do not tell that somebody has loaded a sample, for example.
#[test]
fn a_new_side_chain_keeps_what_the_plugin_has_not_reported() {
    let (host, mut stage) = moody();
    let (slot, key) = effect_with_a_key(&mut stage);
    host.fakes.running()[0].turn_silently(9);
    (stage.rig.edit(|e| e.set_side_chain(&[slot], Some(key)))).unwrap();
    assert_eq!(knob_of_the_next_one(&host, &mut stage, slot), 9);
}

/// A bounce, a template or Disconnect asks all plug-ins while this one still gives its settings.
#[test]
fn another_question_for_the_settings_does_not_end_the_wait_of_a_side_chain() {
    let ways: [fn(&mut Stage); 2] = [
        |stage| stage.rig.sounds.slots.hurry(),
        |stage| {
            stage.rig.finish_settings(false);
        },
    ];
    let knobs = ways.map(|ask| {
        let (host, mut stage) = moody();
        let (slot, key) = effect_with_a_key(&mut stage);
        let plugin = host.fakes.running().remove(0);
        plugin.takes.set(Duration::from_millis(500));
        plugin.turn_silently(9);
        drop(plugin);
        (stage.rig.edit(|e| e.set_side_chain(&[slot], Some(key)))).unwrap();
        stage.tick(&[]);
        assert!(!stage.rig.sounds.slots.is_saved(), "it has been asked");
        ask(&mut stage);
        knob_of_the_next_one(&host, &mut stage, slot)
    });
    assert_eq!(knobs, [9, 9]);
}

/// Its settings are different at each save. If those became an edit, Redo would be gone.
#[test]
fn a_side_chain_can_be_undone_and_redone_while_the_window_is_open() {
    let (host, mut stage) = moody();
    host.mood.is_forgetful.set(true);
    let (slot, key) = effect_with_a_key(&mut stage);
    let started = state(&stage.rig, slot);
    (stage.rig.edit(|e| e.set_side_chain(&[slot], Some(key)))).unwrap();
    knob_of_the_next_one(&host, &mut stage, slot);
    stage.until("its window is open again", |session| {
        session.slot_state(slot).window_is_open
    });
    let scope = moss_project_model::UndoScope::Everything;
    stage.rig.undo(scope).unwrap();
    stage.until("the third one is there", |session| {
        host.fakes.loads.get() == 3 && is_ready(session, slot)
    });
    stage.rig.redo(scope).unwrap();
    let slot = stage.rig.project().slot(slot).unwrap();
    assert_eq!((slot.side_chain, slot.state), (Some(key), started));
}

mod flex;
mod held_zones;
mod tempo;

// ---- imports ------------------------------------------------------------------------

#[test]
fn imports_go_on_after_the_project_was_closed() {
    let mut rig = Rig::new("Anna");
    let voice = rig.edit(|editor| editor.add_track(TrackKind::Audio, "Voice", None));
    let voice = voice.unwrap();
    for name in ["One", "Two", "Three"] {
        let path = rig.folder().join(format!("{name}.wav"));
        write_wav(&path, &[0.5; 4_800], SAMPLE_RATE, 2, Format::Float32).unwrap();
        let track = (name == "Two").then_some(voice);
        rig.import_audio(&path, track, BAR).unwrap();
    }
    // They take longer than the project waits for them.
    let imports = std::mem::take(&mut rig.sounds.imports);
    assert!(imports.close(&rig.core).is_empty(), "nothing is lost");
    assert!(!rig.song().join("unfinished/imports.txt").exists());
    assert_eq!(
        std::fs::read_dir(rig.profile.folder().join("imports"))
            .unwrap()
            .count(),
        1
    );
    // A remounted disk can have a different device number. Only the inode
    // and creation time of the log stay the same.
    let log = rig.song().join("changes.log").metadata().unwrap();
    let birth = log
        .created()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let (_, number) = project_file::id_at(&rig.song().join("changes.log")).unwrap();
    let list = format!("{number}-{birth}.txt");
    assert!(rig.profile.folder().join("imports").join(list).is_file());
    std::fs::remove_file(rig.folder().join("Three.wav")).unwrap();
    rig.open();
    assert_eq!(rig.jobs().len(), 2);
    rig.until("both are there", |session| {
        session.project().clips().len() == 2
    });
    let clips = rig.project().clips();
    let mut places: Vec<_> = clips
        .map(|clip| (clip.name.clone(), clip.start, clip.track == voice))
        .collect();
    places.sort();
    let expected = [
        ("One".to_owned(), BAR, false),
        ("Two".to_owned(), BAR, true),
    ];
    assert_eq!(places, expected);
    let notices = rig.notices();
    assert!(notices[0].contains("“Three.wav” was not imported"));
    rig.open();
    assert!(rig.jobs().iter().all(|job| job.kind != JobKind::Importing));

    // A disk that refuses the list: at least the user hears of it.
    let path = rig.folder().join("One.wav");
    rig.import_audio(&path, None, 0).unwrap();
    let unfinished = rig.profile.folder().join("imports");
    let _ = std::fs::remove_dir_all(&unfinished);
    std::fs::write(&unfinished, "in the way").unwrap();
    let imports = std::mem::take(&mut rig.sounds.imports);
    assert_eq!(imports.close(&rig.core), ["the file “One.wav”"]);
}

#[test]
fn a_project_import_list_is_ignored_with_one_notice() {
    let mut rig = Rig::new("Anna");
    let path = rig.folder().join("private.wav");
    write_wav(&path, &[0.5; 4800], SAMPLE_RATE, 2, Format::Float32).unwrap();
    let folder = rig.song().join("unfinished");
    std::fs::create_dir_all(&folder).unwrap();
    let list = folder.join("imports.txt");
    let text = format!("0 0 {}\n", path.display());
    std::fs::write(&list, &text).unwrap();
    for _ in 0..2 {
        rig.open();
        assert!(rig.jobs().iter().all(|job| job.kind != JobKind::Importing));
        rig.tick();
        assert!(rig.core.store.list().unwrap().is_empty());
        assert_eq!(std::fs::read_to_string(&list).unwrap(), text);
    }
    assert_eq!(
        rig.notices()
            .iter()
            .filter(|n| n.contains("ignored") && n.contains("imports"))
            .count(),
        1
    );
}

#[test]
fn a_queue_saved_with_a_former_device_number_still_resumes() {
    let mut rig = Rig::new("Anna");
    let path = rig.folder().join("One.wav");
    write_wav(&path, &[0.5; 4800], SAMPLE_RATE, 2, Format::Float32).unwrap();
    let log = rig.song().join("changes.log").metadata().unwrap();
    let birth = log
        .created()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let folder = rig.profile.folder().join("imports");
    std::fs::create_dir_all(&folder).unwrap();
    let (disk, number) = project_file::id_at(&rig.song().join("changes.log")).unwrap();
    let old = folder.join(format!("{}-{number}-{birth}.txt", disk ^ 1));
    std::fs::write(&old, format!("0 0 {}\n", path.display())).unwrap();
    rig.open();
    assert!(rig.jobs().iter().any(|job| job.kind == JobKind::Importing));
    assert!(!old.exists());
}

#[test]
fn an_import_queue_belongs_only_to_its_local_copy() {
    let mut rig = Rig::new("Anna");
    let path = rig.folder().join("private.wav");
    write_wav(&path, &[0.5; 4800], SAMPLE_RATE, 2, Format::Float32).unwrap();
    rig.import_audio(&path, None, BAR).unwrap();
    let imports = std::mem::take(&mut rig.sounds.imports);
    assert!(imports.close(&rig.core).is_empty());
    rig.close();
    let original = rig.folder().join("original.moss");
    std::fs::rename(rig.song(), &original).unwrap();
    std::fs::create_dir(rig.song()).unwrap();
    std::fs::copy(original.join("changes.log"), rig.song().join("changes.log")).unwrap();
    rig.open();
    assert!(rig.jobs().iter().all(|job| job.kind != JobKind::Importing));
    rig.close();
    std::fs::rename(rig.song(), rig.folder().join("other.moss")).unwrap();
    std::fs::rename(original, rig.song()).unwrap();
    rig.open();
    assert!(rig.jobs().iter().any(|job| job.kind == JobKind::Importing));
}

#[test]
fn opening_never_moves_recordings_through_linked_folders() {
    use std::fs;
    let mut rig = Rig::new("Anna");
    let outside = rig.folder().join("private");
    fs::create_dir(&outside).unwrap();
    let path = outside.join("voice.caf");
    fs::write(&path, "untouched").unwrap();
    let unfinished = rig.song().join("unfinished");
    if !symlink(&outside, &unfinished) {
        return;
    }
    rig.open();
    assert_eq!(fs::read(&path).unwrap(), b"untouched");
    match cfg!(windows) {
        true => fs::remove_dir(&unfinished).unwrap(),
        false => fs::remove_file(&unfinished).unwrap(),
    }
    fs::create_dir(&unfinished).unwrap();
    fs::write(unfinished.join("voice.caf"), "damaged").unwrap();
    symlink(&outside, &unfinished.join("discarded"));
    rig.open();
    assert_eq!(fs::read(&path).unwrap(), b"untouched");
}

#[test]
fn the_file_from_before_a_knob_change_is_not_printed_while_the_new_one_is_on_its_way() {
    let mut stage = Stage::new();
    let other = ben(&mut stage);
    let (track, slot, source) = stage.add_song("Keys", 1);
    let clip = stage.rig.project().clips_on(track).next().unwrap().id;
    stage.rig.render_track(track).unwrap();
    stage.until("the first file", |s| {
        s.project().versions_of(source).count() == 1
    });
    let old = stage.rig.project().versions_of(source).next().unwrap().file;
    stage
        .rig
        .edit(|e| {
            e.set_slot_state(slot, FileHash([77; 32]))?;
            e.hand_over_slot(slot, other)
        })
        .unwrap();
    stage.online.insert(other);
    stage.rig.plugins.uninstall(&instrument());
    stage.tick(&[]);
    assert!(stage.rig.core.store.path(&media_hash(old)).is_some());
    let folder = stage.rig.folder().to_owned();
    let options = InPlaceOptions {
        source: SourceAction::Delete,
        ..Default::default()
    };
    let place = stage
        .rig
        .bounce_in_place(BounceSource::Tracks(vec![track]), options)
        .unwrap();
    let export = stage
        .rig
        .export_tracks(&[track], &folder, Default::default())
        .unwrap();
    let meter = stage
        .rig
        .render_measurements(&[track], BounceRange::Song, |_, _| {
            Ok(Some(|_: &[f32], _, _: &dyn Fn(f32) -> bool| Ok(())))
        })
        .unwrap();
    stage.until("all three answers", |s| s.bounce_jobs().next().is_none());
    for job in [place, export] {
        let why = stage.rig.take_finished_job(job).unwrap().unwrap_err();
        assert!(why.contains("on its way"), "{why}");
    }
    assert!(!folder.join("Keys.wav").exists());
    assert!(!stage.rig.project().clip(clip).unwrap().muted);
    let result = stage.rig.take_finished_job(meter).unwrap().unwrap();
    let remarks = result.track_remarks.iter();
    let remarks: Vec<_> = remarks.map(|(_, text)| text.as_str()).collect();
    assert!(
        remarks.concat().contains("before the last changes"),
        "{remarks:?}"
    );

    // Who insists gets what is heard. The notes stay, and do not play twice.
    let options = InPlaceOptions {
        source: SourceAction::Delete,
        destination: Destination::Replace,
        ..Default::default()
    };
    let place = stage
        .rig
        .bounce_in_place(BounceSource::Tracks(vec![track]), options)
        .unwrap();
    stage.rig.set_late(place, Late::GoOn);
    stage.until("the bounce", |s| s.bounce_jobs().next().is_none());
    let result = stage.rig.take_finished_job(place).unwrap().unwrap();
    assert!(result.remarks.concat().contains("Not with the last edits"));
    assert!(stage.rig.project().clip(clip).unwrap().muted);

    // An agent is told how to insist, also while nobody is there to send it.
    let away = (
        stage.rig.edit(|e| e.mute_clips(&[clip], false)),
        stage.online.clear(),
    );
    away.0.unwrap();
    stage.tick(&[]);
    let place = stage
        .rig
        .bounce_in_place(BounceSource::Regions(vec![clip]), Default::default())
        .unwrap();
    stage.rig.set_late(place, Late::Refuse("Do it anyway."));
    stage.until("the bounce", |s| s.bounce_jobs().next().is_none());
    let why = stage.rig.take_finished_job(place).unwrap().unwrap_err();
    assert!(
        why.ends_with("Ben, who is not connected. Do it anyway."),
        "{why}"
    );
}

/// A second bounce goes on without what is late, because somebody asks for the same again. In
/// another alternative, it is another song.
#[test]
fn a_bounce_in_another_alternative_waits_again() {
    let mut stage = Stage::new();
    let other = ben(&mut stage);
    let (track, slot, source) = stage.add_song("Keys", 1);
    stage.rig.render_track(track).unwrap();
    stage.until("the first file", |s| {
        s.project().versions_of(source).count() == 1
    });
    (stage.rig)
        .edit(|e| {
            e.set_slot_state(slot, FileHash([77; 32]))?;
            e.hand_over_slot(slot, other)
        })
        .unwrap();
    let slow = stage.rig.new_alternative("Slow").unwrap();
    stage.rig.open_alternative(ChangeId::MAIN).unwrap();
    stage.online.insert(other);
    stage.rig.plugins.uninstall(&instrument());
    let bounce = |stage: &mut Stage| {
        // Ben is there. The stage knows this, and the session does not.
        stage.tick(&[]);
        let source = BounceSource::Tracks(vec![track]);
        let place = (stage.rig).bounce_in_place(source, Default::default());
        stage.until("the bounce", |s| s.bounce_jobs().next().is_none());
        let result = stage.rig.take_finished_job(place.unwrap()).unwrap();
        result.map(|result| result.remarks.concat())
    };
    let is_refused = |result: Result<String, String>| {
        let why = result.unwrap_err();
        assert!(why.contains("on its way"), "{why}");
    };
    is_refused(bounce(&mut stage));
    stage.rig.open_alternative(slow).unwrap();
    is_refused(bounce(&mut stage));
    stage.rig.new_alternative("Fast").unwrap();
    is_refused(bounce(&mut stage));
    assert!(bounce(&mut stage).is_ok(), "he asks for the same again");
}

#[test]
fn it_says_in_which_alternative_the_owner_of_a_plugin_is() {
    let mut stage = Stage::new();
    let ben = ben(&mut stage);
    let slow = stage.rig.new_alternative("Slow").unwrap();
    stage.rig.open_alternative(ChangeId::MAIN).unwrap();
    let (_, slot, _) = stage.add_song("Keys", 1);
    (stage.rig.edit(|editor| editor.hand_over_slot(slot, ben))).unwrap();
    stage.rig.plugins.uninstall(&instrument());
    let mut whose = |alternative| {
        stage.elsewhere = [(ben, alternative)].into();
        stage.tick(&[]);
        let why = stage.rig.why_not_heard(slot).unwrap();
        why.split_once("comes from ").expect(&why).1.to_owned()
    };
    assert_eq!(whose(slow), "Ben, who is in “Slow” now.");
    // His Moss has told where he is before the alternative itself has come.
    let mut unknown = slow.to_bytes();
    unknown[15] ^= 1;
    let unknown = ChangeId::from_bytes(unknown);
    assert_eq!(whose(unknown), "Ben, who is in another alternative now.");
    assert_eq!(whose(ChangeId::MAIN), "Ben, who is in Main now.");

    stage.elsewhere = [(ben, slow)].into();
    stage.tick(&[]);
    // Nothing is on its way, so a bounce does not wait for it.
    let path = stage.rig.folder().join("Song.wav");
    let job = (stage.rig)
        .bounce(&path, BounceRange::Song, Format::Float32)
        .unwrap();
    stage.until("the bounce", |s| s.bounce_jobs().next().is_none());
    let result = stage.rig.take_finished_job(job).unwrap().unwrap();
    let remarks = result.remarks.concat();
    assert!(remarks.contains("the sound is missing here"), "{remarks}");
}

#[test]
fn exports_name_the_track_without_an_instrument() {
    let mut stage = Stage::new();
    let (track, clip) = stage
        .rig
        .edit(|e| {
            let track = e.add_track(TrackKind::Instrument, "Keys", None)?;
            Ok((track, e.add_midi_clip(track, 0, BAR, "Verse")?))
        })
        .unwrap();
    stage.add_note(stage.rig.project().clip(clip).unwrap().source, 60);
    let folder = stage.rig.folder().to_owned();
    let mix = stage
        .rig
        .bounce(&folder.join("Song.wav"), BounceRange::Song, Format::Float32)
        .unwrap();
    let export = stage
        .rig
        .export_tracks(&[track], &folder, Default::default())
        .unwrap();
    stage.until("both exports", |s| s.bounce_jobs().next().is_none());
    for job in [mix, export] {
        let result = stage.rig.take_finished_job(job).unwrap().unwrap();
        assert!(
            result
                .remarks
                .iter()
                .any(|line| line == "“Keys”: No instrument. Add one to hear the notes.")
        );
        assert!(!result.remarks.join(" ").contains("missing"));
    }
}

#[test]
fn bypass_is_intentional_silence_even_without_the_instrument() {
    let mut stage = Stage::new();
    let other = ben(&mut stage);
    let (track, slot, _) = stage.add_song("Keys", 1);
    stage
        .rig
        .edit(|e| {
            e.bypass_slot(slot, true)?;
            e.hand_over_slot(slot, other)
        })
        .unwrap();
    let folder = stage.rig.folder().to_owned();
    let meter = stage
        .rig
        .render_measurements(&[track], BounceRange::Song, |_, _| {
            Ok(Some(|_: &[f32], _, _: &dyn Fn(f32) -> bool| Ok(())))
        })
        .unwrap();
    let export = stage
        .rig
        .export_tracks(&[track], &folder, Default::default())
        .unwrap();
    stage.until("both answers", |s| s.bounce_jobs().next().is_none());
    let result = stage.rig.take_finished_job(meter).unwrap().unwrap();
    assert_eq!(
        result.track_remarks,
        [(track, "Instrument bypassed.".to_owned())]
    );
    let result = stage.rig.take_finished_job(export).unwrap().unwrap();
    assert!(!result.remarks.join(" ").contains("missing"));
}

#[test]
fn automation_names_survive_without_the_plugin() {
    let mut stage = Stage::new();
    let other = ben(&mut stage);
    let (_, slot, _) = stage.add_song("Keys", 1);
    let lane = moss_project_model::Automated::Parameter(slot, 7);
    stage.rig.edit(|e| e.add_points(lane, &[(1, 0.5)])).unwrap();
    stage.until("local catalog", |s| s.plugin_parameters(slot).is_some());
    stage.tick(&[]);
    stage.rig.core.changed.parameters.clear();
    assert!(stage.rig.editor().parameter_names(slot).next().is_none());
    stage.is_shared = true;
    stage.until("name in the project", |s| {
        s.editor().parameter_names(slot).next().is_some()
    });
    stage.rig.edit(|e| e.hand_over_slot(slot, other)).unwrap();
    stage.tick(&[]);
    assert!(stage.rig.plugin_parameters(slot).is_none());
    assert_eq!(stage.rig.names_of(lane).unwrap().1, "Knob 0");
}

#[test]
fn a_measurement_stops_at_its_first_error_and_when_it_is_cancelled() {
    let mut stage = Stage::new();
    let tracks = ["Keys", "Pad"].map(|name| stage.add_song(name, 1).0);
    let (send, heard) = std::sync::mpsc::channel();
    let sender = send.clone();
    let job = stage
        .rig
        .render_measurements(&tracks, BounceRange::Song, move |_, _| {
            let send = sender.clone();
            Ok(Some(move |audio: &[f32], _, _: &dyn Fn(f32) -> bool| {
                send.send(audio.len()).unwrap();
                Err("No.".into())
            }))
        })
        .unwrap();
    stage.until("the error", |s| s.bounce_jobs().next().is_none());
    let why = stage.rig.take_finished_job(job).unwrap().unwrap_err();
    assert_eq!(why, "“Keys” was not measured. No.");
    assert_eq!(heard.try_iter().count(), 1);
    let notices = &stage.rig.core.changed.notices;
    assert!(notices.is_empty(), "{notices:?}");

    // The next one is not affected. It goes on until it is told to stop.
    let job = stage
        .rig
        .render_measurements(&tracks, BounceRange::Song, move |_, _| {
            let send = send.clone();
            Ok(Some(move |_: &[f32], _, go_on: &dyn Fn(f32) -> bool| {
                send.send(0).unwrap();
                let start = Instant::now();
                while go_on(0.5) {
                    assert!(start.elapsed() < LIMIT, "not cancelled");
                    thread::sleep(Duration::from_millis(1));
                }
                send.send(1).unwrap();
                Err("Cancelled".into())
            }))
        })
        .unwrap();
    stage.until("the first strip", |_| heard.try_recv().is_ok());
    assert!(stage.rig.cancel(job));
    assert_eq!(heard.recv_timeout(LIMIT), Ok(1));
    stage.tick(&[]);
    assert!(stage.rig.bounce_jobs().next().is_none());
    assert!(stage.rig.take_finished_job(job).unwrap().is_err());
    assert!(heard.recv_timeout(LIMIT).is_err(), "no other strip starts");
}

#[test]
fn a_copy_that_hangs_or_never_rests_does_not_keep_a_new_build_out() {
    let (host, mut stage) = moody();
    host.fakes.build.set(1);
    let (_, slot, _) = stage.add_song("Keys", 1);
    stage.until("it is ready", |session| is_ready(session, slot));
    let device = &stage.rig.project().slot(slot).unwrap().device;
    let id = crate::SystemPlugins::id(device).unwrap();
    host.mood.is_restless.set(true);
    let start = Instant::now();
    while stage.rig.prepare_plugin_build(&[id], false) != Ok(1) {
        assert!(start.elapsed() < LIMIT, "it never rests");
        stage.tick(&[]);
    }
    host.mood.is_restless.set(false);
    host.fakes.build.set(2);
    stage.tick(&[]);
    stage.until("the next one is ready", |session| is_ready(session, slot));

    host.mood.is_stuck.set(true);
    for _ in 0..5 {
        let answer = stage.rig.prepare_plugin_build(&[id], false);
        let Err(crate::BuildWait::Settings(which)) = answer else {
            panic!("{answer:?}");
        };
        assert!(which.contains("Keys"), "{which}");
        stage.tick(&[]);
    }
    assert_eq!(stage.rig.prepare_plugin_build(&[id], true), Ok(1));
    let (crashes, ..) = stage.rig.plugin_stats(id, ([2; 16], 2));
    assert_eq!(crashes, ["It did not respond."]);
}

#[test]
fn closing_reads_the_open_plugin_again_after_an_older_snapshot() {
    let mut stage = Stage::new();
    let (_, slot, _) = stage.add_song("Keys", 1);
    stage.rig.open_plugin_window(slot).unwrap();
    stage.until("the settings are saved and the window is open", |session| {
        state(session, slot).is_some() && session.slot_state(slot).window_is_open
    });
    let plugin = stage.rig.plugin();
    plugin.turn_knob(5);
    plugin.keeps_settings.set(true);
    stage.rig.sounds.slots.hurry();
    stage.tick(&[]);
    assert!(!stage.rig.sounds.slots.is_saved());
    plugin.turn_silently(9);
    plugin.keeps_settings.set(false);
    drop(plugin);
    stage.rig.close();

    stage.rig.open();
    stage
        .rig
        .until("it has started again", |session| is_ready(session, slot));
    assert_eq!(stage.rig.plugin().knob(), 9);
}

#[test]
fn closing_can_save_settings_that_an_earlier_pair_did_not_confirm() {
    use super::plugins::live_instance::Phase;

    let mut stage = Stage::new();
    let (_, slot, _) = stage.add_song("Keys", 1);
    stage.rig.open_plugin_window(slot).unwrap();
    stage.until("the settings are saved and the window is open", |session| {
        state(session, slot).is_some() && session.slot_state(slot).window_is_open
    });
    let plugin = stage.rig.plugin();
    plugin.turn_silently(5);
    plugin.keeps_settings.set(true);
    let live = stage
        .rig
        .sounds
        .slots
        .live
        .iter_mut()
        .find(|live| live.slot == slot)
        .unwrap();
    let Phase::Running(running) = &mut live.phase else {
        panic!("the plug-in is running");
    };
    running.keeper.as_mut().unwrap().look(&*running.plugin);
    stage.tick(&[]);
    plugin.turn_silently(9);
    plugin.keeps_settings.set(false);
    drop(plugin);
    stage.rig.close();

    stage.rig.open();
    stage
        .rig
        .until("it has started again", |session| is_ready(session, slot));
    assert_eq!(stage.rig.plugin().knob(), 9);
}

#[test]
fn closing_after_undo_discards_a_pending_snapshot_of_the_previous_state() {
    let mut stage = Stage::new();
    let (_, slot, _) = stage.add_song("Keys", 1);
    stage.rig.open_plugin_window(slot).unwrap();
    stage.until("the settings are saved and the window is open", |session| {
        state(session, slot).is_some() && session.slot_state(slot).window_is_open
    });
    let original = state(&stage.rig, slot);
    let plugin = stage.rig.plugin();
    plugin.turn_knob(5);
    stage.until("the knob is saved", |session| {
        state(session, slot) != original
    });
    plugin.turn_knob(9);
    plugin.keeps_settings.set(true);
    stage.rig.sounds.slots.hurry();
    stage.tick(&[]);
    stage
        .rig
        .undo(moss_project_model::UndoScope::Everything)
        .unwrap();
    assert_eq!(state(&stage.rig, slot), original);
    plugin.keeps_settings.set(false);
    drop(plugin);
    stage.rig.close();

    stage.rig.open();
    assert_eq!(state(&stage.rig, slot), original);
}

fn plugin_with_history() -> (Stage, SlotId, ChangeId, FileHash) {
    let mut stage = Stage::new();
    let (_, slot) = stage.rig.add_instrument("Keys");
    stage.rig.open_plugin_window(slot).unwrap();
    stage.until(
        "the first settings are saved and the window is open",
        |session| state(session, slot).is_some() && session.slot_state(slot).window_is_open,
    );
    let first = state(&stage.rig, slot);
    stage.rig.plugin().turn_knob(5);
    stage.rig.sounds.slots.hurry();
    stage.until("the first sound is saved in History", |session| {
        state(session, slot) != first
    });
    let a = state(&stage.rig, slot).unwrap();
    let at_a = stage.rig.history().last().unwrap().id;
    stage.rig.plugin().turn_knob(7);
    stage.rig.sounds.slots.hurry();
    stage.until("the second sound is saved in History", |session| {
        state(session, slot) != Some(a)
    });
    (stage, slot, at_a, a)
}

/// `None` as long as the plug-in is being loaded.
fn keeper(session: &mut Session, slot: SlotId) -> Option<&mut PluginStateSaver> {
    let mut live = session.sounds.slots.live.iter_mut();
    match &mut live.find(|live| live.slot == slot)?.phase {
        Phase::Running(running) => running.keeper.as_mut(),
        _ => None,
    }
}

fn hold_knob_save(stage: &mut Stage, slot: SlotId) -> Sender<()> {
    let keeper = keeper(&mut stage.rig, slot).expect("the plug-in is running");
    let (snapshot, release) = keeper.hold_next_write();
    stage.rig.plugin().turn_knob(9);
    stage.rig.sounds.slots.hurry();
    stage.until("the snapshot has reached the file task", |_| {
        snapshot.try_recv().is_ok()
    });
    assert!(!stage.rig.sounds.slots.is_saved());
    release
}

fn wait_for_held_save(stage: &mut Stage, files: &[Hash]) {
    stage.until(
        "the held snapshot is written and the slot settles",
        |session| {
            session.core.store.list().unwrap().as_slice() != files
                && session.sounds.slots.is_settled()
                && session.sounds.slots.is_saved()
        },
    );
}

fn refusal_is_reported(session: &Session) -> bool {
    session.core.changed.notices.iter().any(|notice| {
        notice.text.contains("keeps the sound that it had")
            && notice.text.contains("it has no sample")
    })
}

#[test]
fn a_refused_history_restore_keeps_its_choice_after_a_pending_save() {
    let (mut stage, slot, at_a, a) = plugin_with_history();
    let files = stage.rig.core.store.list().unwrap();
    let plugin = stage.rig.plugin();
    let write = hold_knob_save(&mut stage, slot);
    plugin.refuse_load.set(true);
    stage.rig.edit(|e| e.go_back_to(at_a)).unwrap();
    let history = stage.rig.history();
    stage.until("the refusal is reported", refusal_is_reported);
    assert_eq!(plugin.knob(), 9);
    assert_eq!(state(&stage.rig, slot), Some(a));

    drop(write);
    wait_for_held_save(&mut stage, &files);
    stage.rig.finish_open_plugin_settings(false);
    assert_eq!(state(&stage.rig, slot), Some(a));
    assert_eq!(stage.rig.history(), history);

    plugin.turn_knob(11);
    stage.rig.sounds.slots.hurry();
    stage.until("the next deliberate edit is saved", |session| {
        state(session, slot) != Some(a)
    });
    let saved = state(&stage.rig, slot).unwrap();
    let path = stage.rig.core.store.path(&media_hash(saved)).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), [1, 11, 1]);

    plugin.refuse_load.set(false);
    stage.rig.edit(|e| e.go_back_to(at_a)).unwrap();
    stage.until("the plug-in takes the old sound this time", |_| {
        plugin.knob() == 5
    });
    assert_eq!(state(&stage.rig, slot), Some(a));
}

#[test]
fn returning_to_the_last_sound_discards_the_save_from_before_a_restore() {
    let (mut stage, slot, at_a, a) = plugin_with_history();
    let b = state(&stage.rig, slot);
    let at_b = stage.rig.history().last().unwrap().id;
    let path = stage.rig.core.store.path(&media_hash(a)).unwrap();
    std::fs::rename(path, stage.rig.folder().join("A.state")).unwrap();
    let files = stage.rig.core.store.list().unwrap();
    let write = hold_knob_save(&mut stage, slot);
    stage.is_shared = true;
    stage.rig.edit(|e| e.go_back_to(at_a)).unwrap();
    stage.until("the requested settings are missing", |session| {
        session.sounds.missing() == [a]
    });

    stage.rig.edit(|e| e.go_back_to(at_b)).unwrap();
    let history = stage.rig.history();
    drop(write);
    wait_for_held_save(&mut stage, &files);
    assert_eq!(state(&stage.rig, slot), b);
    assert_eq!(stage.rig.history(), history);
    assert_eq!(stage.rig.plugin().knob(), 7);
}

#[test]
fn undoing_a_history_restore_before_the_next_tick_discards_the_older_save() {
    let (mut stage, slot, at_a, a) = plugin_with_history();
    let b = state(&stage.rig, slot);
    let files = stage.rig.core.store.list().unwrap();
    let write = hold_knob_save(&mut stage, slot);
    stage.rig.edit(|e| e.go_back_to(at_a)).unwrap();
    assert_eq!(state(&stage.rig, slot), Some(a));
    let restore = stage.rig.history().last().unwrap().id;
    stage.rig.undo_changes(&[restore]).unwrap();
    assert_eq!(state(&stage.rig, slot), b);
    let history = stage.rig.history();

    drop(write);
    wait_for_held_save(&mut stage, &files);
    assert_eq!(state(&stage.rig, slot), b);
    assert_eq!(stage.rig.history(), history);
    assert_eq!(stage.rig.plugin().knob(), 7);
}

#[test]
fn closing_before_the_next_tick_does_not_wait_for_the_superseded_save() {
    let (mut stage, slot, at_a, a) = plugin_with_history();
    let files = stage.rig.core.store.list().unwrap();
    let write = hold_knob_save(&mut stage, slot);
    stage.rig.edit(|e| e.go_back_to(at_a)).unwrap();
    let history = stage.rig.history();

    stage.rig.close();
    drop(write);
    stage.rig.open();
    wait_for_held_save(&mut stage, &files);
    assert_eq!(state(&stage.rig, slot), Some(a));
    assert_eq!(stage.rig.history(), history);
}

#[test]
fn closing_keeps_the_refused_history_choice_when_the_baseline_could_not_be_read() {
    let (mut stage, slot, at_a, a) = plugin_with_history();
    let plugin = stage.rig.plugin();
    plugin.refuse_load.set(true);
    plugin.saving.set(Saving::Refused);
    stage.rig.edit(|e| e.go_back_to(at_a)).unwrap();
    let history = stage.rig.history();
    stage.until("the refusal is reported", refusal_is_reported);
    assert_eq!(plugin.knob(), 7);
    plugin.saving.set(Saving::Works);
    plugin.refuse_load.set(false);
    stage.rig.close();

    stage.rig.open();
    assert_eq!(state(&stage.rig, slot), Some(a));
    assert_eq!(stage.rig.history(), history);
}

#[test]
fn a_history_restore_discards_an_agent_snapshot_that_still_waits_for_its_turn() {
    let (mut stage, slot, at_a, a) = plugin_with_history();
    stage.until("its knobs are known", |session| {
        session.plugin_parameters(slot).is_some()
    });
    let plugin = stage.rig.plugin();
    plugin.delay_set.set(true);
    let by = stage.rig.agent_edit("Helper", "Turn Knobs");
    let task = by.agent.task;
    stage
        .rig
        .set_plugin_parameters_for(slot, &[(7, 0.4)], by)
        .unwrap();
    assert!(stage.rig.parameter_edit_pending(slot, task));
    plugin.refuse_load.set(true);
    stage.rig.edit(|e| e.go_back_to(at_a)).unwrap();
    let history = stage.rig.history();
    stage.until("the refusal is reported", refusal_is_reported);
    plugin.delay_set.set(false);
    stage.until("the earlier turn is settled", |session| {
        !session.parameter_edit_pending(slot, task)
    });
    assert_eq!(plugin.knob(), 7);
    assert_eq!(state(&stage.rig, slot), Some(a));
    assert_eq!(stage.rig.history(), history);
}

#[test]
fn closing_an_open_plugin_without_a_reported_edit_checks_that_its_settings_match() {
    for reports_late in [false, true] {
        let (host, mut stage) = moody();
        let (_, slot, _) = stage.add_song("Keys", 1);
        stage.rig.open_plugin_window(slot).unwrap();
        stage.until("the settings are saved and the window is open", |session| {
            state(session, slot).is_some() && session.slot_state(slot).window_is_open
        });
        let started = state(&stage.rig, slot);
        let changes = stage.rig.history().len();
        host.mood.is_forgetful.set(true);
        if reports_late {
            let plugin = host.fakes.running().remove(0);
            let weak = Rc::downgrade(&plugin);
            plugin.meanwhile.set(Some(Box::new(move || {
                let plugin = weak.upgrade().unwrap();
                plugin.turn_knob(plugin.knob());
            })));
        }
        let warning = stage.rig.try_to_close().unwrap();
        if reports_late {
            assert!(warning.unwrap().contains("last settings of “Fake Organ”"));
        } else {
            assert_eq!(warning, None);
        }
        assert_eq!(host.mood.count.get(), 2, "two different reads");

        stage.rig.open();
        assert_eq!(state(&stage.rig, slot), started);
        assert_eq!(stage.rig.history().len(), changes);
    }
}

/// The disk is busy for longer than a plug-in may take for an answer.
fn release_late(write: Sender<()>) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        thread::sleep(LAST_WORDS + Duration::from_secs(1));
        drop(write);
    })
}

/// `wait` begins when the plug-in has answered and the disk has not.
fn assert_a_slow_write_is_awaited(wait: impl FnOnce(&mut Stage)) {
    let (mut stage, slot, _, _) = plugin_with_history();
    let disk = release_late(hold_knob_save(&mut stage, slot));
    wait(&mut stage);
    assert_eq!(stage.rig.sounds.unsaved_plugins().next(), None);
    let saved = state(&stage.rig, slot).unwrap();
    let path = stage.rig.core.store.path(&media_hash(saved)).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), [1, 9, 1]);
    disk.join().unwrap();
}

#[test]
fn closing_waits_until_a_busy_disk_has_the_last_settings() {
    assert_a_slow_write_is_awaited(|stage| {
        assert_eq!(stage.rig.try_to_close().unwrap(), None);
        stage.rig.open();
    });
}

/// Another alternative and Disconnect wait in this way.
#[test]
fn whatever_stands_still_for_the_settings_waits_for_a_busy_disk() {
    assert_a_slow_write_is_awaited(|stage| {
        stage.rig.finish_open_plugin_settings(false);
    });
}

#[test]
fn a_template_waits_for_a_busy_disk_while_the_window_goes_on() {
    assert_a_slow_write_is_awaited(|stage| {
        let mut wait = stage.rig.ask_for_settings().unwrap().expect("a wait");
        while stage.rig.awaits_settings(&mut wait) {
            stage.tick(&[]);
            thread::sleep(Duration::from_millis(2));
        }
    });
}

#[test]
fn closing_waits_until_a_busy_disk_has_the_first_settings() {
    let mut stage = Stage::new();
    let (_, slot) = stage.rig.add_instrument("Keys");
    let start = Instant::now();
    let (written, write) = loop {
        assert!(start.elapsed() < LIMIT, "the plug-in runs");
        stage.tick(&[]);
        if let Some(keeper) = keeper(&mut stage.rig, slot) {
            break keeper.hold_next_write();
        }
        thread::sleep(Duration::from_millis(2));
    };
    stage.until("its settings are at the disk", |_| {
        written.try_recv().is_ok()
    });
    assert_eq!(state(&stage.rig, slot), None);
    let disk = release_late(write);
    assert_eq!(stage.rig.try_to_close().unwrap(), None);
    disk.join().unwrap();
    stage.rig.open();
    assert!(state(&stage.rig, slot).is_some());
}

#[test]
fn closing_waits_for_plugins_that_get_on_and_not_for_ever() {
    // How long it waits, in tenths of a second, if so much is missing after each of them and the
    // disk writes for so long.
    let waits_with = |written: usize, left: fn(usize) -> [usize; 3]| {
        let start = Instant::now();
        let at = |tenth: usize| start + Duration::from_millis(100 * tenth as u64);
        let mut patience = Patience::new(left(0), start);
        (1..1000).find(|&t| !patience.lasts(left(t), t < written, at(t)))
    };
    let waits = |left| waits_with(0, left);
    assert_eq!(waits(|_| [0, 1, 3]), Some(20), "it hangs");
    assert_eq!(waits(|t| [0, 0, 2 + t % 2]), Some(20), "it is restless");
    assert_eq!(
        waits(|t| [1 - t.min(15) / 15, 0, 3]),
        Some(35),
        "one answer"
    );
    assert_eq!(waits(|t| [100 - t / 10, 0, 3]), Some(100), "many answers");
    let slow = waits_with(35, |t| [0, 0, 4 - t.min(35) / 35]);
    assert_eq!(slow, Some(55), "a slow disk, and another plug-in hangs");
    assert_eq!(waits_with(1000, |_| [0, 0, 1]), Some(100), "the disk hangs");
}

// ---- Linux and Windows, without decoder or plug-ins --------------------------------------------

#[cfg(not(target_os = "macos"))]
mod linux {
    use std::path::Path;

    use moss_plugin_host::{PluginError, PluginLibrary, default_plugin_dirs};
    use moss_project_model::{NewRecording, NewTake, NewTakes};

    use super::*;
    use crate::support::TempFolder;
    use crate::{FileState, PluginHost};

    const SYSTEM: &str = if cfg!(windows) { "Windows" } else { "Linux" };

    #[test]
    fn export_names_that_differ_only_in_case_share_a_key() {
        let key = |path: &str| export::file_key(Path::new(path));
        assert_eq!(key("/Songs/Take.wav"), key("/Songs/TAKE.wav"));
        assert_eq!(key("/Songs/take.wav"), key("/Songs/Take.WAV"));
        assert_ne!(key("/Songs/Take.wav"), key("/Songs/Take 2.wav"));
        assert_ne!(key("/Songs/Take.wav"), key("/songs/Take.wav"));
    }

    /// A good file in the folder of the project.
    fn store(rig: &Rig, level: f32) -> NewRecording {
        let path = rig.folder().join("Take.wav");
        write_wav(&path, &[level; 96_000], SAMPLE_RATE, 2, Format::Float32).unwrap();
        NewRecording {
            file: file_hash(rig.core.store.put_file(&path).unwrap()),
            frames: 48_000,
            beat_zero: 0,
            bpm: None,
            follow_tempo: false,
        }
    }

    fn cannot_read() -> String {
        format!("Audio files can't be read on {SYSTEM} yet.")
    }

    #[test]
    fn a_region_whose_file_is_here_is_silent_with_one_notice_and_not_called_damaged() {
        let mut rig = Rig::new("Anna");
        let recording = store(&rig, 0.25);
        let file = recording.file;
        let track = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
        let track = track.unwrap();
        let clip = rig.edit(|e| e.add_recording(track, recording, 0, 0, "Take"));
        let clip = clip.unwrap();
        assert!(rig.core.store.contains(&media_hash(file)));

        rig.until("it cannot be read", |s| {
            matches!(s.file_state(file), FileState::Unsupported(_))
        });
        rig.play_from(0);
        let heard = rig.play_for(Duration::from_millis(500));

        assert!(!heard.is_empty());
        assert_eq!(peak(&heard), 0.0);
        let silent = format!("“Take” is silent. {}", cannot_read());
        assert_eq!(rig.notices().join("\n"), silent);
        assert_eq!(rig.file_state(file).state_name(), "unsupported");
        let why = rig.play_file(file, 0).unwrap_err().to_string();
        assert_eq!(why, cannot_read());
        let clip = rig.project().clip(clip).unwrap();
        let [audio] = &rig.unavailable_audio(clip, 0..BAR)[..] else {
            panic!("one file is silent");
        };
        assert_eq!(audio.message(), silent);
    }

    /// Its source would be muted for a print that is silent.
    #[test]
    fn a_bounce_in_place_that_nobody_can_hear_is_refused() {
        let mut rig = Rig::new("Anna");
        let track = rig.edit(|e| e.add_track(TrackKind::Instrument, "Beat", None));
        let track = track.unwrap();
        rig.insert_instrument(track, crate::Instrument::Drums)
            .unwrap();
        let clip = rig.edit(|e| e.add_midi_clip(track, 0, BAR, "Beat"));
        let source = BounceSource::Regions(vec![clip.unwrap()]);
        let why = rig.bounce_in_place(source, Default::default()).unwrap_err();
        assert_eq!(
            why.to_string(),
            format!("Bounce in Place is not available on {SYSTEM} yet. Export to a file instead.")
        );
        assert!(rig.bounce_jobs().next().is_none());
    }

    #[test]
    fn a_bounce_does_not_call_a_file_absent_that_cannot_be_read_here() {
        let mut rig = Rig::new("Anna");
        let recording = store(&rig, 0.25);
        let track = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
        let track = track.unwrap();
        rig.edit(|e| e.add_recording(track, recording, 0, 0, "Take"))
            .unwrap();
        let path = rig.folder().join("Song.wav");
        let job = rig.bounce(&path, BounceRange::Song, Format::Float32);
        let job = job.unwrap();
        rig.until("it is bounced", |s| s.bounce_jobs().next().is_none());
        let result = rig.take_finished_job(job).unwrap().unwrap();
        let remarks = result.remarks.join(" ");
        let why = format!("Not in it: “Take”. {}", cannot_read());
        assert!(remarks.contains(&why), "{remarks}");
        assert!(!remarks.contains("missing"), "{remarks}");
    }

    #[test]
    fn a_take_that_cannot_be_read_here_is_not_called_damaged() {
        let mut rig = Rig::new("Anna");
        let file = store(&rig, 0.25).file;
        let track = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
        let track = track.unwrap();
        let takes = [0., 24_000.].map(|frame| NewTake {
            start: 0,
            end: BAR / 4,
            frame,
        });
        let takes = NewTakes {
            file,
            frames: 48_000,
            bpm: rig.project().bpm(),
            takes: takes.into(),
        };
        rig.edit(|e| e.record_takes(track, &takes, "Take")).unwrap();
        rig.until("Moss has tried to read it", |s| {
            matches!(s.file_state(file), FileState::Unsupported(_))
        });
        let clip = rig.project().clips_on(track).next().unwrap();
        let take = rig.project().takes_of(clip).unwrap().takes[0].id;
        let clip = clip.id;
        let why = rig.audition_take(clip, take, None, true).unwrap_err();
        let silent = format!("is silent. {}", cannot_read());
        assert!(why.to_string().ends_with(&silent), "{why}");
    }

    #[test]
    fn a_file_that_nothing_uses_says_at_once_that_it_cannot_be_read_here() {
        let mut rig = Rig::new("Anna");
        let file = store(&rig, 0.25).file;
        rig.open();
        assert_eq!(rig.file_state(file).state_name(), "unsupported");
        let why = rig.play_file(file, 0).unwrap_err().to_string();
        assert_eq!(why, cannot_read());
        assert!(rig.listening().is_none());
    }

    #[test]
    fn play_ends_for_a_file_that_cannot_be_read_here() {
        let mut rig = Rig::new("Anna");
        let recording = store(&rig, 0.25);
        let file = recording.file;
        let track = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
        let track = track.unwrap();
        rig.edit(|e| e.add_recording(track, recording, 0, 0, "Take"))
            .unwrap();
        rig.until("the song reads it", |s| {
            matches!(s.file_state(file), FileState::Loading(_))
        });
        rig.play_file(file, 0).unwrap();
        rig.until("it ends", |s| s.listening().is_none());
        assert_eq!(rig.file_state(file).state_name(), "unsupported");
        assert_eq!(rig.notices().len(), 1, "{:?}", rig.notices());
    }

    #[test]
    fn a_join_and_a_render_do_not_wait_for_a_file_that_cannot_be_read_here() {
        let mut stage = Stage::new();
        let rig = &mut stage.rig;
        let track = rig.edit(|e| e.add_track(TrackKind::Audio, "Voice", None));
        let track = track.unwrap();
        let mut files = Vec::new();
        let clips = [(0.25, 0), (0.5, 2 * BAR)].map(|(level, at)| {
            let recording = store(rig, level);
            files.push(recording.file);
            let clip = rig.edit(|e| e.add_recording(track, recording, at, at, "Take"));
            clip.unwrap()
        });
        let effect = rig.insert_plugin(track, effect(), None).unwrap();
        stage.tick(&files);
        stage.until("the effect is ready", |s| {
            is_ready(s, effect) && state(s, effect).is_some() && s.jobs().is_empty()
        });

        let why = stage.rig.join_regions(&clips, None).err().unwrap();
        let silent = format!("“Take” is silent. {}", cannot_read());
        assert_eq!(why.to_string(), silent);

        stage.rig.core.changed.notices.clear();
        stage.rig.render_track(track).unwrap();
        stage.until("the render gives up", |s| {
            !s.core.changed.notices.is_empty() && !s.sounds.renders.is_rendering()
        });
        let notices = format!("{:?}", stage.rig.core.changed.notices);
        assert!(notices.contains(&cannot_read()), "{notices}");
    }

    #[test]
    fn a_plugin_load_is_refused_as_not_installed_without_a_process() {
        let folder = TempFolder::new("plugins");
        let library =
            PluginLibrary::open(folder.path().join("plugins.cache"), default_plugin_dirs());
        let library = library.unwrap();
        let system = SystemPlugins::default();
        system.refresh(library.plugins());
        let device = Device::Plugin(instrument());
        let config = AudioConfig {
            sample_rate: SAMPLE_RATE,
            buffer_frames: 512,
        };

        assert!(system.installed().is_empty());
        assert!(!system.is_installed(&device));

        let mut reply = system.load(&device, config, false);
        let answer = plugins::answer(&mut reply);

        let Some(Err(PluginError::NotStarted(why))) = answer else {
            panic!(
                "the first poll must refuse it: {:?}",
                answer.map(|a| a.err())
            );
        };
        assert_eq!(
            why,
            concat!("Fake Organ is not installed on this ", crate::computer!())
        );
    }
}
