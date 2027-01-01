//! What the tests of sessions share: a session without a sound card, plugins that
//! are only a few lines, and temporary folders.
//!
//! Integration tests say `mod support;`. The unit tests of the crate have it as
//! `crate::support`.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::future;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::task::Poll;
use std::time::{Duration, Instant};

use moss_audio_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use moss_plugin_host::{ParameterEdit, ParameterInfo, TimedEdit};
use moss_project_model::{
    Change, ChangeId, Editor, Person, PersonId, Plugin, SlotId, TrackId, TrackKind,
};
use moss_project_session::{
    AudioConfig, Changed, Effect, Health, KeyPress, Keyboards, LoadedPlugin, MidiEffect, Offer,
    Output, PluginError, PluginHost, Preferences, Profile, Reply, SAMPLE_RATE, Session,
    SessionError, Setup,
};

// ---- folders ----------------------------------------------------------------

/// An empty folder that is gone when this is dropped.
pub struct TempFolder(PathBuf);

impl TempFolder {
    pub fn new(name: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let number = NEXT.fetch_add(1, Relaxed);
        let name = format!("moss-session-{name}-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // An earlier process with the same number may have left one behind.
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    /// Of another process, which was killed and cannot do this any more.
    pub fn take_over(path: PathBuf) -> Self {
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        // A thread of Moss may still be about to delete its own files there.
        for _ in 0..100 {
            match std::fs::remove_dir_all(&self.0) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {}
                _ => return,
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// As long as this lives, no file gets its name in this folder of a project.
#[cfg(unix)]
pub fn hold(files: &Path) -> std::fs::File {
    let folder = std::fs::File::open(files).unwrap();
    folder.lock().unwrap();
    folder
}

#[cfg(windows)]
pub fn hold(files: &Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    let mut options = std::fs::File::options();
    options.write(true).create(true).share_mode(0);
    options.open(files.join(".moss-lock")).unwrap()
}

// ---- a person with a computer -------------------------------------------------

/// How much time passes between two ticks.
pub const TICK: Duration = Duration::from_millis(10);

/// One copy of Moss: a profile, plugins, keyboards, and an open project without a
/// sound card.
pub struct Rig {
    /// `None` only while it is closed.
    session: Option<Session>,
    pub plugins: Rc<FakePlugins>,
    /// Instead of `plugins`, for a test with plugins of its own.
    pub host: Option<Rc<dyn PluginHost>>,
    pub keyboards: Rc<Keyboards>,
    pub profile: Rc<Profile>,
    /// Everything that [`Session::tick`] has said.
    pub changes: Vec<Changed>,
    /// Frames that the engine is behind the clock. Negative if it is ahead: it only
    /// renders whole blocks.
    behind: f64,
    /// The sharing server of the test that this person uses, see `support/server.rs`. It
    /// runs as long as somebody uses it.
    pub server: Option<Rc<dyn std::any::Any>>,
    // Last, so that it goes when nothing uses it any more.
    folder: TempFolder,
}

impl Rig {
    /// Makes a person, and a project `Song.moss`.
    pub fn new(name: &str) -> Self {
        let mut rig = Self::without_project(name);
        rig.session = Some(Session::create(&rig.song(), rig.setup()).unwrap());
        rig
    }

    /// Like [`Self::new`], with plugins that only this test has.
    pub fn with_plugins(name: &str, host: Rc<dyn PluginHost>) -> Self {
        let mut rig = Self::without_project(name);
        rig.host = Some(host);
        rig.session = Some(Session::create(&rig.song(), rig.setup()).unwrap());
        rig
    }

    /// With a song that is on no disk yet.
    pub fn untitled(name: &str) -> Self {
        let mut rig = Self::without_project(name);
        let editor = Editor::in_memory(rig.profile.me().clone());
        rig.session = Some(Session::with_editor(editor, rig.setup()).unwrap());
        rig
    }

    /// For example to join somebody.
    pub fn without_project(name: &str) -> Self {
        let rig = Self::left_by_another(TempFolder::new(name));
        rig.profile.set_me(name, Some(0x33_66_99)).unwrap();
        rig
    }

    /// With the profile and the song of a process that was killed.
    pub fn left_by_another(folder: TempFolder) -> Self {
        let (profile, _) = Profile::open(&folder.path().join("profile")).unwrap();
        Self {
            session: None,
            plugins: Rc::default(),
            host: None,
            keyboards: Rc::new(Keyboards::none()),
            profile: Rc::new(profile),
            changes: Vec::new(),
            behind: 0.0,
            server: None,
            folder,
        }
    }

    pub fn setup(&self) -> Setup {
        Setup {
            profile: self.profile.clone(),
            plugins: match &self.host {
                Some(host) => host.clone(),
                None => self.plugins.clone(),
            },
            keyboards: self.keyboards.clone(),
            preferences: Preferences::default(),
            output: Output::Offline,
        }
    }

    /// For files of the test, and for the project.
    pub fn folder(&self) -> &Path {
        self.folder.path()
    }

    pub fn song(&self) -> PathBuf {
        self.folder().join("Song.moss")
    }

    pub fn is_open(&self) -> bool {
        self.session.is_some()
    }

    pub fn close(&mut self) {
        assert_eq!(self.try_to_close().unwrap(), None);
    }

    /// Returns what the person reads once the song is closed.
    pub fn try_to_close(&mut self) -> Result<Option<String>, SessionError> {
        self.session.take().unwrap().close()
    }

    /// Starts Moss again: it knows only what is on disk. The project must be closed.
    pub fn restart(&mut self) {
        let folder = self.profile.folder().to_owned();
        let nobody = Profile::open(&self.folder().join("nobody")).unwrap().0;
        assert!(Rc::strong_count(&self.profile) == 1, "Moss still runs");
        self.profile = Rc::new(nobody);
        let (profile, repaired) = Profile::open(&folder).unwrap();
        assert_eq!(repaired, None);
        self.profile = Rc::new(profile);
    }

    /// Opens `Song.moss`, after closing it if it is open.
    pub fn open(&mut self) {
        self.open_song(&self.song());
    }

    pub fn open_song(&mut self, song: &Path) {
        if let Some(session) = self.session.take() {
            session.close().unwrap();
        }
        let (session, repaired) = Session::open(song, self.setup()).unwrap();
        assert_eq!(repaired, None);
        self.session = Some(session);
    }

    pub fn join(&mut self, invite: &str) {
        self.session = Some(Session::join(invite, &self.song(), self.setup()).unwrap());
    }

    pub fn tick(&mut self) -> Changed {
        let changed = self.session.as_mut().unwrap().tick();
        self.changes.push(changed.clone());
        changed
    }

    /// Lets time pass in music, and returns what is heard meanwhile. Ticks on the
    /// way. Takes far less real time, so threads may lag behind.
    pub fn play_for(&mut self, time: Duration) -> Vec<f32> {
        let mut heard = Vec::new();
        for _ in 0..time.as_millis() / TICK.as_millis() {
            self.tick();
            heard.extend(self.let_pass(TICK));
        }
        self.tick();
        heard
    }

    /// Lets time pass for the engine only. On average exactly this much.
    pub fn let_pass(&mut self, time: Duration) -> Vec<f32> {
        self.behind += time.as_secs_f64() * SAMPLE_RATE;
        if self.behind <= 0.0 {
            return Vec::new();
        }
        let time = Duration::from_secs_f64(self.behind / SAMPLE_RATE);
        let heard = self.advance(time);
        self.behind -= (heard.len() / 2) as f64;
        heard
    }

    /// Ticks until `done`, in real time. Fails with `what` after `LIMIT`.
    pub fn until(&mut self, what: &str, mut done: impl FnMut(&Session) -> bool) {
        until([self], what, |[rig]| done(rig));
    }

    /// A recording of snare-like hits that grow for 10 ms before they decay.
    pub fn import_growing_hits(
        &mut self,
        starts: &[usize],
    ) -> (
        moss_project_model::ClipId,
        std::sync::Arc<moss_project_session::Analysis>,
    ) {
        const MS: usize = 48;
        let mut seed = 7u32;
        let hit: Vec<_> = (0..80 * MS)
            .map(|i| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = (seed as i32) as f32 / i32::MAX as f32;
                let attack = (i as f32 / (10 * MS) as f32).min(1.);
                let tail = i.saturating_sub(10 * MS) as f32 / MS as f32;
                let strike = 0.7 * noise * (-tail / 2.).exp();
                let body = (std::f64::consts::TAU * 190. * i as f64 / SAMPLE_RATE).sin() as f32;
                attack * (strike + 0.35 * body * (-tail / 12.).exp())
            })
            .collect();
        let mut samples = vec![0.; starts.last().unwrap() + 24_000];
        for &start in starts {
            samples[start..start + hit.len()].copy_from_slice(&hit);
        }
        let path = self.folder().join("Growing Hits.wav");
        moss_media_files::write_wav(
            &path,
            &samples,
            SAMPLE_RATE,
            1,
            moss_project_session::Format::Float32,
        )
        .unwrap();
        self.import_audio(&path, None, 0).unwrap();
        self.until("the growing hits are imported", |s| {
            s.project().clips().len() == 1 && s.jobs().is_empty()
        });
        let clip = self.project().clips().next().unwrap();
        let (id, file) = (clip.id, self.project().recording(clip.source).unwrap().file);
        self.until("the growing hits are analysed", |s| {
            s.analysis(file).is_some()
        });
        let found = self.analysis(file).unwrap();
        assert_eq!(found.transients.len(), starts.len(), "{found:?}");
        (id, found)
    }

    pub fn notices(&self) -> Vec<String> {
        self.changes.iter().flat_map(texts).collect()
    }

    /// What the notices offer to do.
    pub fn offers(&self) -> Vec<Offer> {
        let notices = self.changes.iter().flat_map(|changed| &changed.notices);
        notices.filter_map(|notice| notice.offer.clone()).collect()
    }

    /// A new instrument track that plays the fake instrument. It may still be
    /// loading when this returns.
    pub fn add_instrument(&mut self, name: &str) -> (TrackId, SlotId) {
        let track = self
            .edit(|editor| editor.add_track(TrackKind::Instrument, name, None))
            .unwrap();
        let slot = self.insert_plugin(track, instrument(), None).unwrap();
        (track, slot)
    }

    /// Everything that comes with Moss, on tracks of its own: instruments, MIDI effects, effects.
    /// Also the Wave Synth, which all tests of the same process see from then on.
    pub fn every_device(&mut self) -> Vec<SlotId> {
        moss_project_session::offer_wave_synth();
        let mut slots = Vec::new();
        for kind in moss_project_session::Instrument::ALL {
            let track = self.edit(|e| e.add_track(TrackKind::Instrument, kind.name(), None));
            slots.push(self.insert_instrument(track.unwrap(), kind).unwrap());
        }
        let track = self.edit(|e| e.add_track(TrackKind::Instrument, "MIDI", None));
        let track = track.unwrap();
        for effect in MidiEffect::ALL {
            slots.push(self.insert_midi_effect(track, effect, None).unwrap());
        }
        let track = self.edit(|e| e.add_track(TrackKind::Audio, "Effects", None));
        let track = track.unwrap();
        for effect in Effect::ALL {
            slots.push(self.insert_effect(track, *effect, None).unwrap());
        }
        slots
    }

    /// The newest plugin that this session has started and not closed yet.
    pub fn plugin(&self) -> Rc<FakePlugin> {
        self.plugins.running().pop().expect("no plugin is running")
    }
}

impl std::ops::Deref for Rig {
    type Target = Session;

    fn deref(&self) -> &Session {
        self.session.as_ref().expect("the project is closed")
    }
}

impl std::ops::DerefMut for Rig {
    fn deref_mut(&mut self) -> &mut Session {
        self.session.as_mut().expect("the project is closed")
    }
}

/// How long a test waits for something that should come soon.
pub const LIMIT: Duration = Duration::from_secs(60);

/// The sentences for the user.
pub fn texts(changed: &Changed) -> Vec<String> {
    changed.notices.iter().map(|it| it.text.clone()).collect()
}

/// For jobs which need more than a session tick to poll.
pub fn attempts() -> impl Iterator<Item = ()> {
    let start = Instant::now();
    std::iter::repeat(()).take_while(move |_| start.elapsed() < LIMIT)
}

/// Wait for messages without moving the offline sound cards.
pub fn wait_for_message<const N: usize>(
    mut rigs: [&mut Rig; N],
    what: &str,
    mut done: impl FnMut(&mut [&mut Rig; N]) -> bool,
) {
    for () in attempts() {
        for rig in &mut rigs {
            rig.tick();
        }
        if done(&mut rigs) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("waited for too long: {what}");
}

thread_local! {
    /// What goes on together with the engines in [`until`], such as the clock of the server.
    pub static GOES_ON: Cell<fn(Duration)> = const { Cell::new(|_| {}) };
}

/// Ticks several sessions until `done`. Their engines run in real time. Fails with `what` after
/// [`LIMIT`].
///
/// A real sound card also goes on during a tick, and between two calls of this. Here it stands still
/// and catches up after the tick. So a clock that does not wait for it, see [`GOES_ON`], makes a
/// start come too early or too late in the music, by as long as the test has taken.
pub fn until<const N: usize>(
    mut rigs: [&mut Rig; N],
    what: &str,
    mut done: impl FnMut(&mut [&mut Rig; N]) -> bool,
) {
    let start = Instant::now();
    let mut last = start;
    // A tick can take long while the disk is busy. No sound card waits for that.
    let mut play_on = |rigs: &mut [&mut Rig; N]| {
        let now = Instant::now();
        for rig in rigs {
            rig.let_pass(now - last);
        }
        GOES_ON.get()(now - last);
        last = now;
    };
    loop {
        for i in 0..N {
            play_on(&mut rigs);
            rigs[i].tick();
        }
        play_on(&mut rigs);
        if done(&mut rigs) {
            return;
        }
        if start.elapsed() > LIMIT {
            let notices: Vec<_> = rigs.iter().map(|rig| rig.notices()).collect();
            panic!("waited for too long: {what}. Notices: {notices:?}");
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// What arrives with these numbers when Ben makes the alternatives “Slow” and “Gone” of this
/// song and deletes the second one. His model does it alone, without a session.
/// `folder` is for his copy.
pub fn alternatives_of_ben(editor: &Editor, folder: &Path) -> Vec<(u64, Change)> {
    let person = Person {
        id: PersonId::from_raw(0xBE),
        name: "Ben".into(),
        colour: None,
    };
    let (song, copy) = (editor.folder().unwrap().path(), folder.join("Ben.moss"));
    std::fs::create_dir_all(copy.join("files")).unwrap();
    std::fs::copy(song.join("changes.log"), copy.join("changes.log")).unwrap();
    let (mut ben, _) = Editor::open(&copy, person).unwrap();
    for name in ["Slow", "Gone"] {
        ben.new_alternative(name).unwrap();
        ben.add_track(TrackKind::Audio, "Only There", None).unwrap();
        ben.open_alternative(ChangeId::MAIN).unwrap();
    }
    let gone = ben.alternatives()[2].id;
    ben.delete_alternative(gone).unwrap();
    (editor.seen() + 1..).zip(ben.take_outgoing()).collect()
}

// ---- plugins ------------------------------------------------------------------

/// Notes become tones that depend on the key, the velocity and the settings.
pub fn instrument() -> Plugin {
    plugin(1, "Fake Organ", true)
}

/// Turns the volume down, by as much as its settings say.
pub fn effect() -> Plugin {
    plugin(2, "Fake Gain", false)
}

pub fn insert_preset_device(rig: &mut Rig, device: moss_project_session::FactoryDevice) -> SlotId {
    use moss_project_session::FactoryDevice;

    moss_project_session::offer_wave_synth();
    let kind = match device {
        FactoryDevice::Fx(_) => TrackKind::Audio,
        FactoryDevice::Midi(_) | FactoryDevice::Instrument(_) => TrackKind::Instrument,
    };
    let track = rig
        .edit(|e| e.add_track(kind, device.name(), None))
        .unwrap();
    match device {
        FactoryDevice::Fx(effect) => rig.insert_effect(track, effect, None).unwrap(),
        FactoryDevice::Midi(effect) => rig.insert_midi_effect(track, effect, None).unwrap(),
        FactoryDevice::Instrument(instrument) => rig.insert_instrument(track, instrument).unwrap(),
    }
}

fn plugin(id: u8, name: &str, is_instrument: bool) -> Plugin {
    Plugin {
        format: moss_project_model::PluginFormat::Vst3,
        id: String::new(),
        class_id: [id; 16],
        name: name.into(),
        vendor: "Moss".into(),
        version: "1".into(),
        is_instrument,
    }
}

/// A computer on which the fake plugins are installed, at first.
#[derive(Default)]
pub struct FakePlugins {
    pub build: Cell<u64>,
    pub stats: RefCell<Option<PathBuf>>,
    removed: RefCell<BTreeSet<moss_project_model::PluginKey>>,
    updated: RefCell<BTreeSet<moss_project_model::PluginKey>>,
    /// The search goes on, so what is not installed can still be found.
    pub is_searching: Cell<bool>,
    started: RefCell<Vec<Weak<FakePlugin>>>,
    /// How many have been started, also offline ones.
    pub loads: Cell<usize>,
    pub outputs: RefCell<Vec<String>>,
    /// The next instruments play a hit per note on their extra pair.
    pub plays_hits: Cell<bool>,
    /// The next ones do not start.
    pub is_broken: Cell<bool>,
    /// Moss does not let the next ones start.
    pub is_kept_out: Cell<bool>,
    /// As Repro-5: the next ones start with another sound each, also offline.
    pub starts_at_random: Cell<bool>,
    /// The next ones are not there before this is false again.
    pub is_slow: Rc<Cell<bool>>,
    /// Whether the next ones say that they take notes, and that they send some.
    pub note_ports: Cell<[bool; 2]>,
    /// The next ones play every note for ever.
    pub are_endless: Cell<bool>,
    /// The next ones do this when they are asked for their settings.
    pub saving: Cell<Saving>,
    /// What the next ones say about their blocks.
    pub timing: Cell<moss_plugin_host::Timing>,
    /// The next instruments that render wait in a block as long as this is true.
    pub holds_renders: Arc<AtomicBool>,
}

impl FakePlugins {
    pub fn uninstall(&self, plugin: &Plugin) {
        self.removed.borrow_mut().insert(plugin.key());
    }

    #[allow(dead_code)]
    pub fn install(&self, plugin: &Plugin) {
        self.removed.borrow_mut().remove(&plugin.key());
    }

    /// Installs another version than the projects name.
    #[allow(dead_code)]
    pub fn update(&self, plugin: &Plugin) {
        self.updated.borrow_mut().insert(plugin.key());
    }

    /// Those in slots that are still there, also crashed ones. Not those that
    /// render.
    pub fn running(&self) -> Vec<Rc<FakePlugin>> {
        self.started
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .collect()
    }
}

impl PluginHost for FakePlugins {
    fn stats_path(
        &self,
        _id: moss_plugin_host::PluginId,
        _build: ([u8; 16], u64),
    ) -> Option<PathBuf> {
        self.stats.borrow().clone()
    }
    fn revision(&self) -> u64 {
        self.build.get()
    }
    fn build(&self, p: &moss_project_model::Device) -> Option<([u8; 16], u64)> {
        let n = self.build.get();
        (p.plugin().is_some() && n != 0).then_some(([n as u8; 16], n))
    }

    fn installed(&self) -> Vec<moss_project_model::Device> {
        Vec::new()
    }

    fn is_installed(&self, plugin: &moss_project_model::Device) -> bool {
        !plugin.needs_update()
            && !self
                .removed
                .borrow()
                .contains(&plugin.plugin_key().unwrap())
    }

    fn is_searching(&self, _plugin: &moss_project_model::Device) -> bool {
        self.is_searching.get()
    }

    fn has_same_version(&self, plugin: &moss_project_model::Device) -> bool {
        self.is_installed(plugin)
            && !self
                .updated
                .borrow()
                .contains(&plugin.plugin_key().unwrap())
    }

    fn load(
        &self,
        plugin: &moss_project_model::Device,
        config: AudioConfig,
        offline: bool,
    ) -> Reply<(Box<dyn LoadedPlugin>, Box<dyn AudioProcessor>)> {
        self.load_routed(plugin, config, offline, false, 0)
    }

    fn load_routed(
        &self,
        plugin: &moss_project_model::Device,
        config: AudioConfig,
        offline: bool,
        _side_chain: bool,
        outputs: u16,
    ) -> Reply<(Box<dyn LoadedPlugin>, Box<dyn AudioProcessor>)> {
        if self.is_broken.get() || !self.is_installed(plugin) {
            let error = PluginError::NotStarted("it is broken".into());
            return Box::pin(future::ready(Err(error)));
        }
        if self.is_kept_out.get() {
            let error = PluginError::NotAllowed("it changed".into());
            return Box::pin(future::ready(Err(error)));
        }
        let plugin = plugin.plugin().unwrap();
        self.loads.set(self.loads.get() + 1);
        let settings = Arc::new(Settings::default());
        if self.starts_at_random.get() {
            // The same in every run of a test.
            let knob = (self.loads.get() * 89 % 251) as u8;
            settings.knob.store(knob, Relaxed);
        }
        let fake = Rc::new(FakePlugin {
            outputs: self.outputs.borrow().clone(),
            plugin: plugin.clone(),
            settings: settings.clone(),
            editor_is_open: Cell::new(false),
            keys: RefCell::default(),
            edits: RefCell::default(),
            revision: Cell::default(),
            requests: Cell::default(),
            reads: Cell::default(),
            catalog: RefCell::default(),
            delay_list: Cell::default(),
            delay_set: Cell::default(),
            slow: Cell::default(),
            takes: Cell::default(),
            late_snapshot: Cell::default(),
            refuse: Cell::default(),
            keeps_settings: Cell::default(),
            meanwhile: Cell::default(),
            loads_late: RefCell::default(),
            delay_load: Cell::default(),
            refuse_load: Cell::default(),
            sets: RefCell::default(),
            saving: self.saving.clone(),
            timing: self.timing.get(),
            note_ports: self.note_ports.get(),
        });
        if !offline {
            self.started.borrow_mut().push(Rc::downgrade(&fake));
        }
        let processor: Box<dyn AudioProcessor> = match plugin.is_instrument {
            true if self.plays_hits.get() => Box::new(FakeKit([0.; moss_audio_engine::MAX_BLOCK])),
            true => Box::new(FakeOrgan {
                is_endless: self.are_endless.get(),
                holds: offline.then(|| self.holds_renders.clone()),
                ..FakeOrgan::new(settings, config.sample_rate, outputs)
            }),
            false => Box::new(FakeGain {
                settings,
                side_chain: None,
                track_late: None,
            }),
        };
        let loaded: Box<dyn LoadedPlugin> = Box::new(Loaded(fake));
        let mut started = Some((loaded, processor));
        let is_slow = self.is_slow.clone();
        Box::pin(future::poll_fn(move |_| match is_slow.get() {
            true => Poll::Pending,
            false => Poll::Ready(Ok(started.take().expect("it is asked once"))),
        }))
    }
}

/// What the test can do to a plugin that a session has loaded.
pub struct FakePlugin {
    outputs: Vec<String>,
    pub plugin: Plugin,
    settings: Arc<Settings>,
    editor_is_open: Cell<bool>,
    keys: RefCell<Vec<KeyPress>>,
    edits: RefCell<Vec<TimedEdit>>,
    pub revision: Cell<u32>,
    pub requests: Cell<u32>,
    pub reads: Cell<u32>,
    pub catalog: RefCell<Option<Vec<ParameterInfo>>>,
    pub delay_list: Cell<bool>,
    pub delay_set: Cell<bool>,
    pub slow: Cell<bool>,
    /// How long it thinks before it has turned a knob, and before it tells its settings.
    pub takes: Cell<Duration>,
    pub late_snapshot: Cell<bool>,
    pub refuse: Cell<bool>,
    /// It does not answer when it is asked for its settings, or gets some.
    pub keeps_settings: Cell<bool>,
    /// This happens when it has just read its settings, but not told them.
    pub meanwhile: Cell<Option<Box<dyn FnOnce()>>>,
    /// It takes settings only in [`finish_loading`](Self::finish_loading), also those that
    /// nobody waits for any more.
    pub delay_load: Cell<bool>,
    loads_late: RefCell<Vec<(u8, u8)>>,
    pub refuse_load: Cell<bool>,
    pub sets: RefCell<Vec<(u32, f64)>>,
    pub saving: Cell<Saving>,
    timing: moss_plugin_host::Timing,
    note_ports: [bool; 2],
}

/// What becomes of the question for the settings.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Saving {
    #[default]
    Works,
    Refused,
    NoAnswer,
}

#[derive(Default)]
struct Settings {
    knob: AtomicU8,
    other: AtomicU8,
    changes: AtomicU32,
    has_crashed: AtomicBool,
    to_miss: AtomicU64,
    missed: AtomicU64,
}

impl Settings {
    /// This is no change that has to be saved.
    fn load(&self, knob: u8, other: u8) {
        self.knob.store(knob, Relaxed);
        self.other.store(other, Relaxed);
    }

    fn misses_block(&self, track_late: Option<&AtomicU64>) -> bool {
        if self.to_miss.load(Relaxed) == 0 {
            return false;
        }
        self.to_miss.fetch_sub(1, Relaxed);
        self.missed.fetch_add(1, Relaxed);
        if let Some(counter) = track_late {
            counter.fetch_add(1, Relaxed);
        }
        true
    }
}

impl FakePlugin {
    pub fn miss_blocks(&self, blocks: u64) {
        self.settings.to_miss.fetch_add(blocks, Relaxed);
    }

    pub fn missed_blocks(&self) -> u64 {
        self.settings.missed.load(Relaxed)
    }

    /// As if the user had turned the only knob, from 0 to 255.
    pub fn turn_knob(&self, value: u8) {
        self.settings.knob.store(value, Relaxed);
        self.settings.changes.fetch_add(1, Relaxed);
    }

    /// The same, but the plugin does not report it.
    #[allow(dead_code)]
    pub fn turn_silently(&self, value: u8) {
        self.settings.knob.store(value, Relaxed);
    }

    #[allow(dead_code)]
    pub fn finish_loading(&self) {
        self.delay_load.set(false);
        for (knob, other) in self.loads_late.take() {
            self.settings.load(knob, other);
        }
    }

    pub fn gesture(&self, host_nanos: u64, edit: ParameterEdit) {
        if let ParameterEdit::Moved(7, value) = edit {
            self.turn_knob((value * 255.0).round() as u8);
        }
        self.edits.borrow_mut().push(TimedEdit { host_nanos, edit });
    }

    pub fn other(&self) -> u8 {
        self.settings.other.load(Relaxed)
    }

    pub fn turn_other(&self, value: u8) {
        self.settings.other.store(value, Relaxed);
        self.settings.changes.fetch_add(1, Relaxed);
    }

    pub fn is_open(&self) -> bool {
        self.editor_is_open.get()
    }

    pub fn knob(&self) -> u8 {
        self.settings.knob.load(Relaxed)
    }

    pub fn crash(&self) {
        self.settings.has_crashed.store(true, Relaxed);
    }

    /// As if this key had been pressed in its window.
    pub fn press_key(&self, key: KeyPress) {
        self.keys.borrow_mut().push(key);
    }

    /// The only change that the plugin makes by itself.
    pub fn close_window(&self) {
        self.editor_is_open.set(false);
    }
}

struct Loaded(Rc<FakePlugin>);

impl Loaded {
    fn reply<T: 'static>(&self, value: Result<T, &str>) -> Reply<T> {
        let reply = match self.0.settings.has_crashed.load(Relaxed) {
            true => Err(PluginError::Ended("crashed".into())),
            false => value.map_err(|why| PluginError::Refused(why.into())),
        };
        Box::pin(future::ready(reply))
    }
}

impl LoadedPlugin for Loaded {
    fn output_names(&self) -> &[String] {
        &self.0.outputs
    }
    fn takes_notes(&self) -> bool {
        self.0.note_ports[0]
    }
    fn sends_notes(&self) -> bool {
        self.0.note_ports[1]
    }
    fn take_edits(&self) -> Vec<TimedEdit> {
        self.0.edits.take()
    }
    fn parameter_revision(&self) -> u32 {
        self.0.revision.get()
    }
    fn parameters(&self) -> Reply<Vec<ParameterInfo>> {
        let fake = self.0.clone();
        fake.requests.set(fake.requests.get() + 1);
        let revision = fake.revision.get();
        Box::pin(future::poll_fn(move |_| {
            if fake.delay_list.get() {
                return Poll::Pending;
            }
            if let Some(list) = fake.catalog.borrow().as_ref() {
                return Poll::Ready(Ok(list.clone()));
            }
            std::task::Poll::Ready(Ok(vec![ParameterInfo {
                id: 7,
                group: String::new(),
                title: format!("Knob {revision}"),
                short_title: "K".into(),
                units: "%".into(),
                step_count: 255,
                default_normalized: 0.0,
                can_automate: true,
                is_read_only: false,
                is_hidden: false,
                is_list: false,
                is_bypass: false,
            }]))
        }))
    }
    fn parameter_values(&self, ids: &[u32]) -> Reply<Vec<f64>> {
        self.0.reads.set(self.0.reads.get() + 1);
        self.reply(Ok(vec![f64::from(self.0.knob()) / 255.0; ids.len()]))
    }
    fn text_of(&self, id: u32, value: f64) -> Reply<String> {
        let unit = if id == 7 { "%" } else { " Hz" };
        self.reply(Ok(format!("{:.0}{unit}", value * 100.0)))
    }
    fn set_parameter(&self, id: u32, value: f64) -> Reply<()> {
        if id != 7 && id != 8 {
            return self.reply(Err("No such knob"));
        }
        let fake = self.0.clone();
        let mut pending = fake.slow.get();
        let ready = Instant::now() + fake.takes.get();
        Box::pin(future::poll_fn(move |_| {
            if std::mem::take(&mut pending) || fake.delay_set.get() || Instant::now() < ready {
                return Poll::Pending;
            }
            if fake.refuse.get() {
                return Poll::Ready(Err(PluginError::Refused("Choose another value.".into())));
            }
            fake.sets.borrow_mut().push((id, value));
            let value = (value * 255.0).round() as u8;
            match id {
                7 => fake.turn_knob(value),
                _ => fake.turn_other(value),
            }
            std::task::Poll::Ready(Ok(()))
        }))
    }

    fn health(&self) -> Health {
        match self.0.settings.has_crashed.load(Relaxed) {
            true => Health::Ended("crashed".into()),
            false => Health::Running,
        }
    }

    fn changes(&self) -> u32 {
        self.0.settings.changes.load(Relaxed)
    }

    /// The knob, between two bytes that say whose settings they are.
    fn save_state(&self) -> Reply<Vec<u8>> {
        match self.0.saving.get() {
            Saving::Works => {}
            Saving::Refused => return self.reply(Err("it is busy")),
            Saving::NoAnswer => {
                let plugin = self.0.clone();
                return Box::pin(async move {
                    future::poll_fn(|_| match plugin.saving.get() {
                        Saving::NoAnswer => Poll::Pending,
                        _ => Poll::Ready(()),
                    })
                    .await;
                    Loaded(plugin.clone()).save_state().await
                });
            }
        }
        if self.0.late_snapshot.replace(false) {
            let plugin = self.0.clone();
            return Box::pin(async move { Loaded(plugin).save_state().await });
        }
        let id = self.0.plugin.class_id[0];
        let mut bytes = vec![id, self.0.knob()];
        if self.0.other() != 0 {
            bytes.push(self.0.other());
        }
        bytes.push(id);
        let reply = self.reply(Ok(bytes));
        if let Some(happens) = self.0.meanwhile.take() {
            return Box::pin(async move {
                happens();
                reply.await
            });
        }
        if self.0.keeps_settings.get() {
            let plugin = self.0.clone();
            return Box::pin(async move {
                future::poll_fn(|_| match plugin.keeps_settings.get() {
                    true => std::task::Poll::Pending,
                    false => std::task::Poll::Ready(()),
                })
                .await;
                reply.await
            });
        }
        let takes = self.0.takes.get();
        if !self.0.slow.get() && takes.is_zero() {
            return reply;
        }
        let ready = Instant::now() + takes;
        Box::pin(async move {
            let mut pending = true;
            future::poll_fn(|_| {
                if std::mem::take(&mut pending) || Instant::now() < ready {
                    std::task::Poll::Pending
                } else {
                    std::task::Poll::Ready(())
                }
            })
            .await;
            reply.await
        })
    }

    fn load_state(&self, state: Vec<u8>) -> Reply<()> {
        let id = self.0.plugin.class_id[0];
        let (a, knob, other, b) = match state[..] {
            [a, knob, b] => (a, knob, 0, b),
            [a, knob, other, b] => (a, knob, other, b),
            _ => return self.reply(Err("the settings are damaged")),
        };
        if (a, b) != (id, id) {
            return self.reply(Err("the settings are of another plugin"));
        }
        if self.0.refuse_load.get() {
            return self.reply(Err("it has no sample"));
        }
        if !self.0.delay_load.get() {
            self.0.settings.load(knob, other);
            return self.reply(Ok(()));
        }
        self.0.loads_late.borrow_mut().push((knob, other));
        let plugin = self.0.clone();
        Box::pin(future::poll_fn(move |_| match plugin.delay_load.get() {
            true => std::task::Poll::Pending,
            false => std::task::Poll::Ready(Ok(())),
        }))
    }

    fn open_editor(&self) -> Reply<()> {
        self.0.editor_is_open.set(true);
        self.reply(Ok(()))
    }

    fn close_editor(&self) -> Reply<()> {
        self.0.editor_is_open.set(false);
        self.reply(Ok(()))
    }

    fn is_editor_open(&self) -> bool {
        self.0.editor_is_open.get()
    }

    fn take_keys(&self) -> Vec<KeyPress> {
        self.0.keys.take()
    }

    fn take_quit_request(&self) -> bool {
        false
    }

    fn latency(&self) -> u32 {
        0
    }

    fn timing(&self) -> moss_plugin_host::Timing {
        let missed = self.0.missed_blocks();
        moss_plugin_host::Timing {
            late: self.0.timing.late + missed,
            silent: self.0.timing.silent + missed,
            ..self.0.timing
        }
    }
}

/// A tone per key. The knob is how much of its octave sounds along. Its output
/// does not depend on how time is cut into blocks.
struct FakeOrgan {
    output: [f32; moss_audio_engine::MAX_BLOCK],
    output_mask: u16,
    settings: Arc<Settings>,
    rate: f64,
    keys: [Tone; 128],
    sustain: bool,
    bend: f64,
    is_endless: bool,
    holds: Option<Arc<AtomicBool>>,
    track_late: Option<Arc<AtomicU64>>,
}

#[derive(Clone, Copy, Default)]
struct Tone {
    velocity: f32,
    /// Quickly follows `velocity` while the key is down, and then 0.
    level: f32,
    phase: f64,
    is_down: bool,
    is_held: bool,
}

/// How much closer a tone comes to its level with every frame: some 5 ms.
const GLIDE: f32 = 0.004;

impl FakeOrgan {
    fn new(settings: Arc<Settings>, rate: f64, output_mask: u16) -> Self {
        Self {
            settings,
            rate,
            output_mask,
            keys: [Tone::default(); 128],
            output: [0.; moss_audio_engine::MAX_BLOCK],
            sustain: false,
            bend: 0.0,
            is_endless: false,
            holds: None,
            track_late: None,
        }
    }

    fn handle(&mut self, event: &NoteEvent) {
        let tone = &mut self.keys[usize::from(event.key & 127)];
        match event.kind {
            NoteKind::On { velocity } => {
                tone.velocity = velocity;
                (tone.is_down, tone.is_held) = (true, true);
                // Every note begins in the same way.
                tone.phase = 0.0;
            }
            NoteKind::Off if self.is_endless => {}
            NoteKind::Off => {
                tone.is_down = false;
                tone.is_held = self.sustain;
            }
            NoteKind::Control {
                controller: 64,
                value,
            } => {
                self.sustain = value >= 0.5;
                for tone in &mut self.keys {
                    tone.is_held = tone.is_down || (tone.is_held && self.sustain);
                }
            }
            NoteKind::Parameter { id: 7, value }
            | NoteKind::Control {
                controller: 74,
                value,
            } => self
                .settings
                .knob
                .store((value * 255.0).round() as u8, Relaxed),
            NoteKind::PitchBend(value) => self.bend = f64::from(value),
            _ => {}
        }
    }

    fn next_frame(&mut self) -> f32 {
        let octave = f32::from(self.settings.knob.load(Relaxed)) / 255.0;
        let mut sum = 0.0;
        for (key, tone) in self.keys.iter_mut().enumerate() {
            let goal = if tone.is_held { tone.velocity } else { 0.0 };
            tone.level += (goal - tone.level) * GLIDE;
            if tone.level < 1e-6 && goal == 0.0 {
                tone.level = 0.0;
                continue;
            }
            let semitones = key as f64 - 69.0 + 2.0 * self.bend;
            let step = 440.0 * 2f64.powf(semitones / 12.0) / self.rate;
            tone.phase = (tone.phase + step).fract();
            let angle = tone.phase * std::f64::consts::TAU;
            let wave = angle.sin() as f32 + octave * (2.0 * angle).sin() as f32;
            sum += 0.1 * tone.level * wave;
        }
        sum
    }
}

impl AudioProcessor for FakeOrgan {
    fn count_late_blocks_in(&mut self, counter: Arc<AtomicU64>) {
        self.track_late = Some(counter);
    }

    fn output_pair(&self, pair: u8, l: &mut [f32], r: &mut [f32]) {
        if pair >= 16 || self.output_mask & (1 << pair) == 0 {
            return;
        }
        for i in 0..l.len() {
            l[i] = self.output[i] * f32::from(pair) * 0.25;
            r[i] = -l[i];
        }
    }
    fn reset(&mut self) {
        if self.is_endless {
            return;
        }
        for tone in &mut self.keys {
            (tone.is_down, tone.is_held) = (false, false);
        }
        (self.sustain, self.bend) = (false, 0.0);
    }

    fn process(
        &mut self,
        _: &Transport,
        notes: &[NoteEvent],
        _: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        while self.holds.as_ref().is_some_and(|holds| holds.load(Relaxed)) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let is_silent = self.settings.has_crashed.load(Relaxed)
            || self.settings.misses_block(self.track_late.as_deref());
        let mut notes = notes.iter().peekable();
        for frame in 0..left.len() {
            while let Some(note) = notes.next_if(|note| note.offset as usize <= frame) {
                self.handle(note);
            }
            let sample = if is_silent { 0.0 } else { self.next_frame() };
            self.output[frame] = sample;
            (left[frame], right[frame]) = (sample, sample);
        }
    }
}

struct FakeKit([f32; moss_audio_engine::MAX_BLOCK]);

impl AudioProcessor for FakeKit {
    fn process(
        &mut self,
        _: &Transport,
        notes: &[NoteEvent],
        _: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        left.fill(0.);
        right.fill(0.);
        let block = &mut self.0[..left.len()];
        block.fill(0.);
        for note in notes {
            if let NoteKind::On { .. } = note.kind {
                block[note.offset as usize] = 0.5;
            }
        }
    }

    fn output_pair(&self, pair: u8, left: &mut [f32], right: &mut [f32]) {
        if pair == 1 {
            left.copy_from_slice(&self.0[..left.len()]);
            right.iter_mut().zip(&self.0).for_each(|(r, l)| *r = -*l);
        }
    }
}

/// At 0, the sound passes unchanged; at 255, nothing does.
struct FakeGain {
    settings: Arc<Settings>,
    side_chain: Option<[f32; moss_audio_engine::MAX_BLOCK]>,
    track_late: Option<Arc<AtomicU64>>,
}

impl AudioProcessor for FakeGain {
    fn count_late_blocks_in(&mut self, counter: Arc<AtomicU64>) {
        self.track_late = Some(counter);
    }

    fn side_chain(&mut self, l: &[f32], _: &[f32]) {
        let mut key = [0.; moss_audio_engine::MAX_BLOCK];
        key[..l.len()].copy_from_slice(l);
        self.side_chain = Some(key);
    }
    fn process(
        &mut self,
        _: &Transport,
        notes: &[NoteEvent],
        _: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        let is_silent = self.settings.has_crashed.load(Relaxed)
            || self.settings.misses_block(self.track_late.as_deref());
        let mut notes = notes.iter().peekable();
        for (i, (l, r)) in left.iter_mut().zip(right).enumerate() {
            while let Some(note) = notes.next_if(|n| n.offset as usize <= i) {
                if let NoteKind::Parameter { id: 7, value } = note.kind {
                    self.settings
                        .knob
                        .store((value * 255.0).round() as u8, Relaxed);
                }
            }
            let gain = if is_silent || self.settings.has_crashed.load(Relaxed) {
                0.0
            } else {
                1.0 - f32::from(self.settings.knob.load(Relaxed)) / 255.0
            };
            let gain = self
                .side_chain
                .as_ref()
                .map_or(gain, |key| gain * key[i].abs());
            *l *= gain;
            *r *= gain;
        }
        self.side_chain = None;
    }
}

// ---- sound ----------------------------------------------------------------------

/// The loudest sample.
pub fn peak(samples: &[f32]) -> f32 {
    samples
        .iter()
        .fold(0.0, |peak, sample| peak.max(sample.abs()))
}

/// The largest difference between two sounds. They must have the same length.
pub fn difference(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len(), "the sounds are not equally long");
    let pairs = a.iter().zip(b);
    pairs.fold(0.0, |most, (a, b)| most.max((a - b).abs()))
}

/// Receive the same insert with either an unreadable device tag or an unfamiliar format.
pub fn future_slot(session: &mut Session, track: TrackId, unknown: bool) -> SlotId {
    use moss_project_model::{Change, Editor, Person, PluginFormat};
    let mut other = Editor::in_memory(Person {
        id: session.editor().me(),
        name: "Anna".into(),
        colour: None,
    });
    other
        .receive((1..).zip(session.editor().changes_since(0).cloned()))
        .unwrap();
    let plugin = Plugin {
        format: PluginFormat::Clap,
        id: "test.echo".into(),
        ..effect()
    };
    let slot = other.add_slot(track, plugin.into(), None, None).unwrap();
    let mut bytes = other.take_outgoing().pop().unwrap().to_bytes();
    let tag = bytes.windows(6).position(|w| w == b"\x05\x04clap").unwrap();
    if unknown {
        bytes[tag] = 99;
    } else {
        bytes[tag + 2..tag + 6].copy_from_slice(b"next");
    }
    let change = Change::from_bytes(&bytes).unwrap();
    assert_eq!(change.to_bytes(), bytes);
    session
        .edit(|e| e.receive([(e.seen() + 1, change)]))
        .unwrap();
    slot
}
