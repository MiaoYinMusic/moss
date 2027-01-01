//! Part B: what a person plays or sings becomes part of the project.
//!
//! ```text
//! keyboards ──┬──► engine (heard at once)
//!             └──► NoteTake per track + plug-in rides ────────┐
//! inputs ────────► Writer per track ► file ► store ─┴─► one Record edit
//! ```
//!
//! A pass can have both. At punch-out the notes wait for the writers. The
//! recovery log protects them on disk and the overlay plays them until the same plan
//! update that brings in the finished regions.
//!
//! * `controls.rs`: what the window calls.
//! * `keyboards.rs`: MIDI input, for as long as Moss runs.
//! * `notes/mod.rs`: keys and controllers, from being pressed to being a region. Its
//!   `notes/recovery_log.rs` writes them down meanwhile.
//! * `audio_take/mod.rs`: a file from an input, from the first sample to its regions. Each armed
//!   track has one of its own, and all of them get into the project as one step.
//! * `take_placement.rs`: which part of such a file belongs where.
//! * `recovery.rs`: files that a crash has left.
//!
//! All positions are those that were heard at the moment when something was played.
//! The engine knows them for a moment in the past, whatever the latencies are.

mod audio_take;
mod capture;
mod controls;
mod input_monitoring;
mod keyboards;
mod notes;
pub(crate) use notes::control_of;
mod punch;
mod recovery;
mod safety_copies;
mod take_placement;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::{BitAnd, BitOr};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use moss_audio_engine::{
    AudioInput, EngineError, Heard, LiveInput, NoteKind, OfflineInput, VoiceIn,
    host_time_from_nanos,
};
use moss_midi_input::InputId;
use moss_project_model::{
    Change, ChangeId, ClipId, EditError, Editor, FileHash, InputChannels, OverlappingAudio, Project,
    Ticks, TrackId, TrackKind, UndoScope, project_file,
};

pub use controls::{InterruptedRecording, LiveEvent, PreviousPass, RecordingPreview, TestedInput};
pub use keyboards::Keyboards;

use crate::playback_plan::{Overlay, plan_control};
use crate::session::{DISK_FULL, STILL_WRITING};
use crate::state::{Core, key_of};
use crate::{Preferences, SAMPLE_RATE, SessionError};
use audio_take::{AudioTake, note_of};
use keyboards::Played;
use moss_audio_engine::PlanNote;
use notes::{Beginning, CopiedDiary, DiaryCopy, HeldMidiInput, NoteTake, Unsaved};
use punch::Punch;
use recovery::Unfinished;
pub(crate) use recovery::is_left_in;
use safety_copies::SafetyCopies;
use take_placement::Facts;

/// How long closing a project waits for the last samples, and then for the files of the
/// recording. After that it waits for the disk, however long that takes.
const LAST_SAMPLES: Duration = Duration::from_millis(300);
/// Only a slow disk needs more than a moment. If this is not enough, the recording is offered as
/// an interrupted one the next time, and is not in the song.
const LAST_FILE: Duration = Duration::from_secs(20);
/// For a file that was an interrupted recording before, and will be one again.
const LAST_RECOVERY: Duration = Duration::from_millis(700);

/// How long to wait before notes are put into the project again, if the disk has
/// refused them.
const RETRY_NANOS: u64 = 1_000_000_000;

const KEPT: &str = "It is kept as an interrupted recording. You can try again the next time you \
                    open the project.";
const ONLY_KEPT: &str = "The last recording could not be put into the project, so nothing more was \
                         undone. It is kept as an interrupted recording. You can try again the \
                         next time you open the project.";
const NO_PLUGIN: &str = "This recording has only knob movements, and their plug-in is gone \
                         from the track or belongs to someone else. Put the plug-in back or take \
                         it over, then open the project again to recover the recording.";
const NO_INPUT: &str = "Nothing comes from the input. Check whether the \
                        microphone is switched on, or choose another input in the settings.";
const STOP_FIRST: &str = "Stop recording first, and then choose another input.";
const STOP_BEFORE_SIZE: &str = "Stop recording first, and then choose another buffer size.";
const DISCONNECTED: &str = "The input was disconnected. Reconnect it or choose another input in \
                            the settings.";
/// Elsewhere, Moss cannot read yet what it would record.
const HAS_INPUTS: bool = cfg!(target_os = "macos");
const NO_CALL_INPUT: &str = "The input for calls is not on this device. Choose another one in \
                             Settings → Audio.";

#[derive(Default)]
pub(crate) struct Recording {
    live: Option<LiveInput>,
    played: Option<mpsc::Receiver<Played>>,
    /// The destinations of the next key press.
    live_tracks: Vec<TrackId>,
    /// The track of notes that somebody clicks in an editor, as long as they sound.
    auditioned: Option<TrackId>,
    hands: BTreeMap<TrackId, HeldMidiInput>,
    capture: capture::Capture,
    /// The keys that are down, with the keyboard of each. Fingers stay down when the
    /// transport lets the `hands` go.
    down: BTreeSet<(u8, Option<(InputId, u8)>)>,
    last_held: u128,
    /// Of a key that no instrument has heard.
    is_unheard: bool,
    /// The selected track, if the user was told that it is frozen.
    told_frozen: Option<TrackId>,
    was_playing: bool,

    monitor: input_monitoring::Monitoring,
    input: Option<AudioInput>,
    /// How many inputs were opened until now.
    streams: u64,
    /// A test feeds it. No microphone may take its place.
    input_is_fed: bool,
    /// Why there is none, as the user was told.
    input_problem: Option<String>,
    /// Missing when needed. It is opened again when it comes back. Arming, monitoring, recording
    /// and a test never take another one for it. That is a choice for the settings.
    lost: Option<Lost>,
    is_testing: bool,
    talking: Option<Talking>,
    /// The highest levels of the armed tracks, until somebody asks for them.
    levels: RefCell<BTreeMap<TrackId, [f32; 2]>>,
    /// The same for each channel of the input.
    tested: RefCell<Vec<f32>>,

    running: Takes,
    /// The first tick and pass to keep with Autopunch, until playback gets there.
    punch_in: Option<(f64, u32)>,
    /// Frozen at stop, until every writer has answered and the edit is on disk.
    finishing: Takes,
    /// Files added to the store, even if Undo came before the first read.
    pub written: Vec<FileHash>,
    /// The user has undone that recording already.
    is_undone: bool,
    /// Thrown away, but their files are still being closed.
    unwanted: Vec<AudioTake>,
    /// The disk refused the edit. Retry the whole recording in host time.
    retry_at: Option<u64>,
    /// For tests: the disk refuses everything.
    #[cfg(test)]
    disk_is_full: bool,
    /// Files of earlier sessions, on their way into the project.
    recovering: Vec<AudioTake>,
    interrupted: Vec<InterruptedRecording>,
    copies: SafetyCopies,

    previews: Vec<RecordingPreview>,
    /// The tracks of takes of notes that wait for the audio files of the same recording.
    waiting: Vec<TrackId>,
    /// The project as it will be with them. That is what plays until then.
    landed: Option<Project>,
    unsaved: BTreeMap<TrackId, Unsaved>,
    overlay: Option<BTreeMap<TrackId, Overlay>>,
}

#[derive(Default)]
struct Takes {
    notes: Vec<NoteTake>,
    audio: Vec<AudioTake>,
}

/// The microphone of the call is on.
#[derive(Default)]
struct Talking {
    channels: InputChannels,
    /// The device that the person has agreed to. A call never moves to another one.
    device: Option<String>,
    input: CallInput,
    /// For the thread of the call, until it takes it.
    voice: Option<VoiceIn>,
}

#[derive(Default)]
enum CallInput {
    #[default]
    Shared,
    /// Opened for the call while the recording input is away. Empty during a buffer size change.
    Separate(Option<AudioInput>),
}

impl Talking {
    fn shares_input(&self) -> bool {
        matches!(self.input, CallInput::Shared)
    }
}

impl NoteTake {
    /// Also what the hands have done to plug-ins. Returns the regions with either of it, and
    /// what to tell about the plug-ins.
    fn land_with_rides(
        &self,
        editor: &mut Editor,
    ) -> Result<(Vec<ClipId>, Vec<String>), EditError> {
        let mut clips = self.land(editor)?;
        let rides = self.rides.as_ref().map(|rides| rides.land(editor));
        let (with_rides, notices) = rides.unwrap_or_default();
        clips.extend(with_rides);
        Ok((clips, notices))
    }
}

impl Recording {
    /// Once, when the project is there: connects the MIDI keyboards to the engine,
    /// and looks for interrupted recordings.
    pub fn open(&mut self, core: &mut Core) {
        let live = core.engine.live_input();
        self.played = Some(core.keyboards.connect(live.clone()));
        self.live = Some(live);
        (core.keyboards).set_transpose(core.preferences.keyboard_transpose);
        if let Some(folder) = core.unfinished_folder() {
            let scan = recovery::find(&folder, &core.editor);
            self.interrupted = scan.recordings;
            if scan.unreadable {
                core.notice(
                    "Moss could not read all interrupted recordings. The files stay in the project. \
                     Reopen the project to try again.",
                );
            }
            if !scan.landed.is_empty()
                && let Some(folder) = core.editor.folder()
            {
                folder.doubt_the_disk();
            }
            for (path, take) in scan.landed {
                self.copies.landed(core, Some(&path), take.file);
            }
        }
    }

    /// Lets the safety copies go that nobody needs any more. See [`SafetyCopies::look`].
    pub fn look_at_copies(&mut self, core: &mut Core, is_shared: bool) {
        self.written.extend(self.copies.look(core, is_shared));
    }

    /// The same, where nobody waits for a tick.
    fn look_at_copies_offline(&mut self, core: &mut Core) {
        if self.copies.answers_at_once(core) {
            self.finish_copies(core, false);
        }
    }

    /// See [`SafetyCopies::held_back`].
    pub fn held_back(&self, core: &Core) -> Option<ChangeId> {
        self.copies.held_back(core)
    }

    /// See [`SafetyCopies::release_through`].
    pub fn release_through(&mut self, core: &mut Core, tempo: ChangeId) -> Vec<Change> {
        self.copies.release_through(core, tempo)
    }

    /// Takes what was played since the last tick, updates the preview, and puts
    /// recordings into the project whose files are complete.
    pub fn tick(&mut self, core: &mut Core, sounds: &mut crate::sounds::Sounds) {
        self.hear(core);
        self.say_if_frozen(core);
        let done = self.running.audio.iter_mut().map(AudioTake::look);
        if done.fold(false, BitOr::bitor) {
            // An unplugged device or a failed writer ends the whole performance.
            sounds.end_note_rides(core);
            self.stop(core);
        }
        self.listen_for_silence(core);
        self.look_at_finishing(core);
        let mut recovering = std::mem::take(&mut self.recovering);
        for take in recovering.extract_if(.., AudioTake::look) {
            self.recovered(core, take);
        }
        self.recovering = recovering;
        self.unwanted.retain_mut(|take| !take.is_put_away());
        self.look_at_input(core, find_input);
        self.look_at_output(core);
        self.check_monitor(core);
        self.tell_what_is_missing(core);
        self.update_overlay();
        self.update_previews(core);
    }

    /// Hands what was played since the last time to the recording. Call it before the
    /// transport stops: what is down then is let go.
    pub fn hear(&mut self, core: &Core) {
        let was_playing = std::mem::replace(&mut self.was_playing, core.transport.playing);
        if was_playing && !core.transport.playing {
            self.release_keys();
        }
        let heard = core.engine.heard_at(core.engine.host_time());
        if !self.waits_for_punch(core, heard) {
            self.punch_in = None;
        }
        (self.capture).look(core, &self.hands, &self.live_tracks, self.auditioned);
        if !self.running.notes.is_empty() {
            let playhead = core.engine.playhead();
            let cycle = core.transport.active_cycle();
            for take in &mut self.running.notes {
                take.look(heard, playhead, cycle);
            }
        }
        while let Some(played) = self.played.as_ref().and_then(|p| p.try_recv().ok()) {
            self.play(core, &played);
        }
    }

    /// Once both the keyboard and the plug-ins have reported this tick. Writes down what is new
    /// from time to time, also while notes wait for a voice after Stop.
    pub fn write_down(&mut self, core: &mut Core, sounds: &mut crate::sounds::Sounds) {
        let Takes { notes, audio } = match self.is_being_written() {
            true => &mut self.finishing,
            false => &mut self.running,
        };
        if notes.is_empty() && audio.is_empty() || !self.copies.is_due(core) {
            return;
        }
        for take in notes.iter_mut() {
            take.write_down(core.note_rides.get_mut(&take.track), sounds);
        }
        let notes = notes.iter().filter_map(NoteTake::path).map(Path::to_owned);
        // The note beside a voice is written again whenever the music jumps.
        let audio = (audio.iter()).flat_map(|take| [note_of(&take.path), take.path.clone()]);
        self.copies.sync(core, notes.chain(audio).collect());
    }

    pub fn release_keys(&mut self) {
        self.hands.values_mut().for_each(HeldMidiInput::let_go);
    }

    /// One bit for each key.
    pub fn held(&self) -> u128 {
        (self.down.iter()).fold(0, |bits, (key, _)| bits | (1 << key))
    }

    pub fn held_changed(&mut self) -> bool {
        let held = self.held();
        std::mem::replace(&mut self.last_held, held) != held
    }

    fn play(&mut self, core: &Core, played: &Played) {
        match played.kind {
            NoteKind::On { .. } => {
                self.down.insert((played.key, played.from));
            }
            NoteKind::Off => {
                self.down.remove(&(played.key, played.from));
            }
            // All notes off, in its different forms.
            NoteKind::Control {
                controller: 120 | 123..=127,
                ..
            } => {
                let mut gone = self.down.clone();
                gone.retain(|(_, from)| *from == played.from);
                self.down.retain(|(_, from)| *from != played.from);
                for (key, _) in gone {
                    // Another keyboard may hold the same key.
                    if self.down.iter().all(|(other, _)| *other != key) {
                        let kind = NoteKind::Off;
                        let up = Played {
                            kind,
                            key,
                            ..*played
                        };
                        self.play(core, &up);
                    }
                }
                return;
            }
            _ => {}
        }

        let tracks = self
            .auditioned
            .as_ref()
            .map_or(self.live_tracks.as_slice(), std::slice::from_ref);
        self.is_unheard |= tracks.is_empty() && matches!(played.kind, NoteKind::On { .. });
        let release = matches!(
            played.kind,
            NoteKind::Off
                | NoteKind::Control {
                    controller: 64,
                    value: 0.
                }
        );
        // What the mouse plays is no performance, but a keyboard can play meanwhile.
        let is_clicked = self.auditioned.is_some() && played.from.is_none();
        if capture::Capture::runs(core) && (release || !is_clicked) {
            let tracks = (!release).then_some(self.live_tracks.as_slice());
            self.capture.play(core, played, tracks);
        }
        if release {
            // As in the renderer, the old tracks still get their releases.
            self.hands.retain(|track, hands| {
                hands.play(played);
                hands.held() || self.live_tracks.binary_search(track).is_ok()
            });
        } else {
            for track in tracks {
                self.hands.entry(*track).or_default().play(played);
            }
        }
        // It can have waited in the queue since before R, when something else was heard.
        let is_old = (played.heard).is_some_and(|h| h.seeks < core.engine.seeks());
        for take in &mut self.running.notes {
            if is_old {
                take.play_before(played);
            } else {
                take.play(played);
            }
        }
    }

    /// From the keyboard of the computer or one on the screen.
    pub fn play_live(&mut self, core: &mut Core, event: LiveEvent) {
        let control = |controller, value| (NoteKind::Control { controller, value }, 0);
        let (kind, key) = match event {
            LiveEvent::NoteOn { key, velocity } => {
                let velocity = f32::from(velocity.clamp(1, 127)) / 127.0;
                (NoteKind::On { velocity }, key)
            }
            LiveEvent::NoteOff { key } => (NoteKind::Off, key),
            LiveEvent::Sustain(is_down) => control(64, f32::from(u8::from(is_down))),
            LiveEvent::Modulation(value) => control(1, value.clamp(0.0, 1.0)),
            LiveEvent::Bend(value) => (NoteKind::PitchBend(value.clamp(-1.0, 1.0)), 0),
        };
        if key > 127 {
            return;
        }
        // What came before from a keyboard goes first.
        self.hear(core);
        if let Some(live) = &self.live {
            let played = Played::now(live, core.engine.host_time(), kind, key);
            self.play(core, &played);
        }
    }

    /// Once, and not at every key.
    fn say_if_frozen(&mut self, core: &mut Core) {
        let selected = core.mix.selected;
        if std::mem::take(&mut self.is_unheard)
            && self.told_frozen != selected
            && let Err(error) = core.editor.check_not_frozen(Self::instruments(core))
        {
            self.told_frozen = selected;
            core.notice(error);
        }
    }

    pub(crate) fn can_audition(&self) -> bool {
        self.running.notes.is_empty()
    }

    /// Plays `track` live until it is called with `None`, whatever is armed or selected.
    /// `false` while notes are recorded: they must not get there. Or if it is frozen.
    pub fn audition(&mut self, core: &mut Core, track: Option<TrackId>) -> bool {
        let is_frozen = track.is_some_and(|track| core.editor.is_frozen(track));
        let is_allowed = self.can_audition() && !is_frozen;
        let track = track.filter(|_| is_allowed);
        if self.auditioned != track {
            self.hear(core);
            self.auditioned = track;
            self.route_keyboard(core);
        }
        is_allowed
    }

    /// With no instrument armed, the keyboard follows selection.
    fn instruments(core: &Core) -> Vec<TrackId> {
        if !core.mix.armed_instruments.is_empty() {
            return core.mix.armed_instruments.iter().copied().collect();
        }
        let project = core.editor.project();
        if let Some(id) = core.mix.selected
            && project.stack_kind(id) == Some(moss_project_model::StackKind::Summing)
        {
            if !core.mix.armed.is_empty() {
                return Vec::new();
            }
            let mut tracks: Vec<_> = project
                .descendants(id)
                .filter(|&t| {
                    core.track_kind(t) == Some(TrackKind::Instrument)
                        && project
                            .instrument(t)
                            .is_none_or(|slot| core.editor.slot_locked_by(slot.id).is_none())
                })
                .collect();
            // Performance looks up held notes by binary search.
            tracks.sort_unstable();
            return tracks;
        }
        core.mix
            .selected
            .filter(|&id| core.track_kind(id) == Some(TrackKind::Instrument))
            .into_iter()
            .collect()
    }

    fn route_keyboard(&self, core: &mut Core) {
        if let Some(track) = self.auditioned {
            core.engine.set_live_track(Some(key_of(track)));
        } else {
            let keys: Vec<_> = self.live_tracks.iter().copied().map(key_of).collect();
            core.engine.set_live_tracks(&keys);
        }
    }

    pub fn update_keyboard(&mut self, core: &mut Core) {
        let mut tracks = if self.running.notes.is_empty() {
            Self::instruments(core)
        } else {
            self.running.notes.iter().map(|take| take.track).collect()
        };
        tracks.retain(|&id| {
            let slot = core.editor.project().instrument(id);
            core.track_kind(id) == Some(TrackKind::Instrument)
                && slot.is_none_or(|s| core.editor.slot_locked_by(s.id).is_none())
                && !core.editor.is_frozen(id)
        });
        if tracks != self.live_tracks {
            self.hear(core);
            self.hands
                .retain(|id, hands| hands.held() || tracks.binary_search(id).is_ok());
            self.live_tracks = tracks;
            self.route_keyboard(core);
            core.changed.tracks = true;
        }
    }

    pub fn track_changed(&mut self, core: &mut Core) {
        self.update_keyboard(core);
        // Without a device, a test brings its input after it has armed the track.
        self.check_connection(core);
        let problem = if self.lost.is_some() {
            None
        } else {
            self.fit_input(core).err().filter(|_| !core.is_offline)
        };
        let problem = problem
            .or_else(|| self.missing_channel(core, &core.mix.armed))
            .or_else(|| self.missing_monitored(core));
        let problem = problem.map(|error| error.to_string());
        if let Some(problem) = &problem
            && self.input_problem.as_ref() != Some(problem)
        {
            core.notice(problem);
        }
        self.input_problem = problem;
        self.route(core);
    }

    /// Gets the files and plan ready. The engine needs the plan before [`Self::start`]
    /// if old regions must be silent or the punch gate must be in place.
    pub fn prepare(
        &mut self,
        core: &mut Core,
        from: Ticks,
        pass: u32,
    ) -> Result<bool, SessionError> {
        let cycle = core.transport.active_cycle();
        let (punch, jumps, entry) = if let Some((left, right)) = core.transport.active_punch() {
            let punch = Punch { left, right };
            let Some((jumps, entry)) = punch.first_entry(from, cycle) else {
                return Err(SessionError::say(
                    "Playback can't reach the punch range from here. Start before it, \
                     or turn off Cycle or Autopunch.",
                ));
            };
            (Some(punch), jumps, entry)
        } else {
            (None, 0, from)
        };
        self.audition(core, None);
        self.remind_of_overload();
        core.check_thawed(core.mix.armed.iter().copied())?;
        if !core.mix.armed.is_empty() {
            self.fit_input(core)?;
        }
        let mut instruments = Self::instruments(core);
        let mut problem = None;
        instruments.retain(|&track| match check_instrument(core, track) {
            Ok(()) => true,
            Err(error) => {
                problem = Some(error);
                false
            }
        });
        if instruments.is_empty() && core.mix.armed.is_empty() {
            return Err(problem.unwrap_or_else(|| no_track(core)));
        }
        if !core.mix.armed_instruments.is_empty()
            && let Some(problem) = problem
        {
            core.notice(problem.to_string());
        }
        self.hear(core);
        let project = core.editor.project();
        let name = |track| {
            project
                .track(track)
                .map_or(String::new(), |track| track.name.clone())
        };
        let is_playing = core.transport.playing;
        let count_in = core.preferences.count_in_bars;
        let first_pass = pass.saturating_add(jumps);
        let waits_for_old = !is_playing
            && core
                .engine
                .heard_at(core.engine.host_time())
                .is_some_and(|h| h.playing);

        // Start the fallible writers before opening a recovery log or changing the mixer.
        let tracks = &core.mix.armed;
        if !tracks.is_empty() {
            let cycle = match punch {
                Some(punch) => cycle.and_then(|c| punch.in_cycle(c)),
                None => cycle,
            };
            let facts = tracks.iter().map(|track| Facts {
                track: *track,
                track_name: name(*track),
                from: entry,
                tempo: project.tempo().clone(),
                cycle,
                punch,
                overlapping: core.preferences.overlapping_audio,
                first_pass,
                rate: SAMPLE_RATE,
                segments: Vec::new(),
                until: None,
            });
            self.running.audio = self.start_audio(core, facts.collect())?;
            core.mix.recorded.clone_from(tracks);
        }
        core.mix.punch = punch.map(|p| (p.left, p.right));
        core.mix.is_new |= !tracks.is_empty() || punch.is_some();
        let mut shared =
            notes::shared_sources(project, &instruments, core.preferences.overlapping_midi);
        for track in instruments {
            let bars = project.bars().clone();
            let bar = bars.at(from).signature.bar_length();
            let beginning = Beginning {
                track,
                track_name: name(track),
                from: entry,
                punch: punch.map(|p| (p, jumps)),
                starts_at: (!is_playing).then_some(from - Ticks::from(count_in) * bar),
                first_pass: pass,
                waits_for_old,
                grid: core.preferences.input_quantize,
                overlapping: core.preferences.overlapping_midi,
            };
            let mut take = NoteTake::new(beginning, bars, self.hands.entry(track).or_default());
            if take.makes_takes() || punch.is_some() {
                take.look(None, from as f64, cycle);
            }
            take.shared = shared.remove(&track).unwrap_or_default();
            // Without its file a crash would take it along. Still record.
            let _ = take.write_to(&unfinished_folder(core));
            core.note_rides
                .insert(track, crate::sounds::RecordedAutomation::new(track));
            self.running.notes.push(take);
        }
        self.copies.begin();
        self.track_changed(core);
        self.punch_in = punch.map(|_| (entry as f64, first_pass));
        let silences = self.records_midi_takes();
        if silences {
            self.update_overlay();
        }
        Ok(silences || punch.is_some())
    }

    /// Records from `from` on, with a count-in if nothing plays yet. Sets
    /// `core.transport` and tells the engine.
    pub fn start(&mut self, core: &mut Core, from: Ticks) {
        let counts_in = !core.transport.playing || self.capture.after_count_in;
        self.capture = capture::Capture::default();
        self.capture.after_count_in = counts_in;
        if core.transport.playing {
            self.capture.reset(core, &self.hands);
        } else {
            core.begin_at(from);
            core.engine.record(from, core.preferences.count_in_bars);
        }
        let punch = self.running.notes.first().and_then(|take| take.punch);
        self.capture.punch = (punch.zip(self.punch_in))
            .map(|(punch, (tick, pass))| (punch, (pass, tick), Heard::default()));
        core.transport.playing = true;
        core.transport.recording = true;
        core.changed.transport = true;
        core.update_metronome();
        self.update_previews(core);
    }

    fn start_audio(
        &mut self,
        core: &Core,
        mut facts: Vec<Facts>,
    ) -> Result<Vec<AudioTake>, SessionError> {
        let tracks: BTreeSet<_> = facts.iter().map(|facts| facts.track).collect();
        if let Some(problem) = self.missing_channel(core, &tracks) {
            return Err(problem);
        }
        let input = self.input.as_mut().ok_or(EngineError::NoInputDevice)?;
        let available = input.available_takes();
        if facts.len() > available {
            return Err(SessionError::say(format!(
                "There is room for {available} takes now. Disarm some tracks or wait for the previous recording to finish."
            )));
        }
        for facts in &mut facts {
            facts.rate = input.info().sample_rate;
        }
        let channels: Vec<_> = (facts.iter())
            .map(|facts| core.input_of(facts.track))
            .collect();
        let folder = unfinished_folder(core);
        AudioTake::start(&folder, facts, &core.store, || input.start_takes(&channels))
    }

    /// Whether playback has not come into the punch range yet.
    fn waits_for_punch(&mut self, core: &Core, heard: Option<Heard>) -> bool {
        let Some((from, first)) = &mut self.punch_in else {
            return false;
        };
        // What played before R can still be heard, also a take, and anywhere in the song.
        let heard = heard.filter(|h| h.seeks == core.engine.seeks());
        let Some((tick, pass)) = place_of(heard) else {
            return true;
        };
        // Cycle can turn back before the entry any number of times.
        let cycle = core.transport.active_cycle();
        if cycle.is_none_or(|(_, end)| end as f64 <= *from) {
            *first = (*first).max(pass);
        }
        (pass, tick) <= (*first, *from)
    }

    /// Freeze both at the same stop. Without audio, the edit can land at once.
    pub fn stop(&mut self, core: &mut Core) {
        self.hear(core);
        self.capture.punch_out();
        let heard = core.engine.heard_at(core.engine.host_time());
        if self.waits_for_punch(core, heard) {
            let takes = &mut self.running.audio;
            if !takes.iter_mut().any(|t| t.look() || t.is_unplugged()) {
                takes.iter_mut().for_each(|t| t.facts.until = self.punch_in);
                core.notice(
                    "Nothing was recorded, because playback did not reach the punch range.",
                );
                return self.cancel(core);
            }
            core.note_rides.clear();
        }
        for take in &mut self.running.audio {
            if !take.look() && !take.is_unplugged() {
                take.stop(place_of(heard));
            }
        }
        for notes in &mut self.running.notes {
            notes.rides = core.note_rides.remove(&notes.track);
            notes.finish_rides();
            notes.drop_short_pass();
            // Until the disk has the take, this is the only copy that is surely complete.
            let _ = notes.save();
        }
        self.copies.hurry();
        self.finishing = std::mem::take(&mut self.running);
        if self.finishing.audio.is_empty() {
            self.complete(core);
        }
        self.after_end(core);
    }

    /// Nothing records any more.
    fn after_end(&mut self, core: &mut Core) {
        if core.transport.recording && core.mix.punch.is_none() {
            self.capture.reset(core, &self.hands);
        }
        self.punch_in = None;
        core.transport.recording = false;
        core.changed.transport = true;
        core.mix.is_new |= !std::mem::take(&mut core.mix.recorded).is_empty();
        core.mix.is_new |= core.mix.punch.take().is_some();
        core.update_metronome();
        self.track_changed(core);
        self.update_overlay();
        self.update_previews(core);
    }

    /// Ends a recording and throws it away, including files still being closed.
    pub fn cancel(&mut self, core: &mut Core) {
        if core.transport.recording {
            self.hear(core);
            self.capture.punch_out();
        }
        core.note_rides.clear();
        let running = std::mem::take(&mut self.running);
        self.throw_away(running);
        let finishing = std::mem::take(&mut self.finishing);
        self.throw_away(finishing);
        self.is_undone = false;
        self.after_end(core);
    }

    fn throw_away(&mut self, takes: Takes) {
        self.retry_at = None;
        for mut take in takes.notes {
            // On a full disk the file still has nearly everything.
            let _ = take.save();
            match take.path().filter(|_| !take.is_empty()) {
                Some(path) => drop(recovery::discard(path)),
                None => take.remove_file(),
            }
        }
        takes.audio.iter().for_each(AudioTake::throw_away);
        self.unwanted.extend(takes.audio);
    }

    /// Undoes a recording that was stopped, but is not in the project yet: it gets
    /// there, and is undone then. So it can be done again. `false` if there is none.
    pub fn undo(&mut self, core: &mut Core) -> Result<bool, EditError> {
        if self.is_undone {
            // The step before it is meant now. Redo needs the recording behind that one, so it
            // has to be in the project first.
            if !wait_for(&mut self.finishing.audio, LAST_SAMPLES) {
                return Err(EditError::Impossible(STILL_WRITING));
            }
            let kept_before = self.interrupted.len();
            self.complete(core);
            if self.is_finishing() {
                return Err(EditError::Impossible(DISK_FULL));
            }
            // Audio alone is not tried again. Redo could not bring it back either.
            if self.interrupted.len() > kept_before {
                return Err(EditError::Impossible(ONLY_KEPT));
            }
            return Ok(false);
        }
        self.is_undone = self.is_finishing();
        self.update_overlay();
        self.update_previews(core);
        Ok(self.is_undone)
    }

    /// Takes the last [`undo`](Self::undo) back, as long as that has not happened.
    pub fn redo(&mut self, core: &mut Core) -> bool {
        let was_undone = std::mem::take(&mut self.is_undone);
        self.update_overlay();
        self.update_previews(core);
        was_undone
    }

    /// Puts a recording away that was undone and is still not in the project.
    pub fn forget_undone(&mut self) {
        if std::mem::take(&mut self.is_undone) {
            let finishing = std::mem::take(&mut self.finishing);
            self.throw_away(finishing);
        }
    }

    /// It was played over another song. Keys that are down go on.
    pub fn forget_what_was_played(&mut self, core: &Core) {
        self.capture.reset(core, &self.hands);
    }

    /// The presence protocol has room for two tracks. Show both kinds if possible.
    pub fn main_tracks(&self) -> [Option<TrackId>; 2] {
        let takes = match self.is_being_written() {
            true => &self.finishing,
            false => &self.running,
        };
        [
            takes.notes.first().map(|take| take.track),
            takes
                .audio
                .first()
                .map(|take| take.facts.track)
                .or_else(|| takes.notes.get(1).map(|take| take.track)),
        ]
    }

    /// A stopped recording is not in the project yet.
    pub fn is_finishing(&self) -> bool {
        !self.finishing.audio.is_empty() || !self.finishing.notes.is_empty()
    }

    /// Its files are not complete yet.
    pub fn is_being_written(&self) -> bool {
        self.is_finishing() && !self.is_refused()
    }

    /// Its files are complete, but the disk has no room for the edit. It is tried again
    /// and again, also in a copy of the project on another disk.
    pub fn is_refused(&self) -> bool {
        self.retry_at.is_some()
    }

    /// Somebody has asked for an interrupted recording, and its file is on the way.
    pub fn is_recovering(&self) -> bool {
        !self.recovering.is_empty()
    }

    /// Puts the last recording into the project when all its files are complete.
    fn look_at_finishing(&mut self, core: &mut Core) {
        if !self.is_finishing() || self.retry_at.is_some_and(|at| core.engine.host_time() < at) {
            return;
        }
        let done = self.finishing.audio.iter_mut().map(AudioTake::look);
        if done.fold(true, BitAnd::bitand) {
            self.complete(core);
        }
    }

    fn complete(&mut self, core: &mut Core) {
        let takes = std::mem::take(&mut self.finishing);
        // A ride alone can make a step, and empty inputs may make none. Never
        // undo the edit before this one. New local edits are unsent until tick.
        let last_change = |core: &Core| core.editor.unsent().last().map(|change| change.id);
        let before = self.is_undone.then(|| last_change(core));
        let had_audio = !takes.audio.is_empty();
        let tracks = takes.notes.iter().map(|take| take.track);
        let tracks = tracks.chain(takes.audio.iter().map(|take| take.facts.track));
        let tracks: Vec<_> = tracks.collect();
        let regions = self.arrive(core, takes);
        self.look_at_copies_offline(core);
        if !self.is_undone {
            Self::recorded(core, tracks, &regions);
        }
        // Keep the input open until the last samples arrived.
        if had_audio {
            self.track_changed(core);
        }
        if self.is_finishing() {
            return;
        }
        self.is_undone = false;
        if before.is_some_and(|id| id != last_change(core))
            && let Err(error) = core.editor.undo(UndoScope::Edits)
        {
            core.notice(SessionError::from(error).to_string());
        }
    }

    fn recorded(core: &mut Core, tracks: Vec<TrackId>, regions: &[ClipId]) {
        if regions.is_empty() {
            return;
        }
        let recorded = &mut core.changed.recorded;
        recorded.tracks.extend(tracks);
        for &region in regions {
            if !recorded.regions.contains(&region) {
                recorded.regions.push(region);
            }
        }
    }

    /// Says it if the input delivers nothing. Some need a moment until they do.
    fn listen_for_silence(&mut self, core: &mut Core) {
        let now = core.engine.host_time();
        let heard = core.engine.heard_at(now).filter(|heard| heard.playing);
        for take in &mut self.running.audio {
            if take.is_silent(now)
                && !take.is_known_to_be_silent
                && heard.is_some_and(|heard| take.facts.has_begun((heard.tick, heard.pass)))
            {
                take.is_known_to_be_silent = true;
                core.notice(NO_INPUT);
            }
        }
    }

    /// A failed placement rolls back only its own nested group. A failed log
    /// append rolls back the entire edit, so keep all its inputs for the retry.
    /// Returns the regions that have the recording now.
    fn arrive(&mut self, core: &mut Core, mut takes: Takes) -> Vec<ClipId> {
        let together = core.editor.land(|editor| {
            let notes = takes
                .notes
                .iter()
                .map(|take| editor.land_as(take.path(), |editor| take.land_with_rides(editor)))
                .collect::<Vec<_>>();
            let audio = takes
                .audio
                .iter_mut()
                .map(|take| {
                    let path = take.path.clone();
                    editor.land_as(Some(&path), |editor| take.place(editor))
                })
                .collect::<Vec<_>>();
            #[cfg(test)]
            if self.disk_is_full {
                return Err(EditError::Disk(std::io::ErrorKind::StorageFull.into()));
            }
            Ok((notes, audio))
        });
        let (notes, audio) = match together {
            Ok(landed) => landed,
            Err(error) => {
                self.refused(core, takes, error);
                return Vec::new();
            }
        };
        let mut clips = Vec::new();
        let mut retried = !takes.notes.is_empty() && self.retry_at.take().is_some();
        for (mut take, result) in takes.notes.into_iter().zip(notes) {
            match result {
                Err(error) => self.keep_notes(core, &mut take, &error.into()),
                Ok((with_notes, notices)) => {
                    clips.extend(with_notes);
                    if std::mem::take(&mut retried) && !self.is_undone {
                        core.notice("The last recording is in the project now.");
                    }
                    self.copies.landed(core, take.path(), None);
                    for message in notices {
                        core.notice(message);
                    }
                }
            }
        }
        clips.extend(audio.iter().flatten().flatten());
        self.finish_audio(core, takes.audio, audio, !clips.is_empty());
        clips
    }

    fn refused(&mut self, core: &mut Core, mut takes: Takes, error: EditError) {
        if matches!(error, EditError::Disk(_)) && !takes.notes.is_empty() {
            for take in &mut takes.notes {
                let _ = take.save();
            }
            if self.retry_at.is_none() {
                let error = SessionError::from(error);
                core.notice(format!(
                    "The recording could not be put into the project. {error} Moss keeps it and \
                     tries again. Keep the project open and free some disk space."
                ));
            }
            self.retry_at = Some(core.engine.host_time() + host_time_from_nanos(RETRY_NANOS));
            self.finishing = takes;
            return;
        }
        let error = SessionError::from(error);
        for mut take in takes.notes {
            self.retry_at = None;
            self.keep_notes(core, &mut take, &error);
        }
        for take in takes.audio {
            self.keep_after(core, &take.path, &error);
        }
    }

    fn keep_notes(&mut self, core: &mut Core, take: &mut NoteTake, error: &SessionError) {
        let _ = take.save();
        match take.path() {
            Some(path) => self.keep_after(core, path, error),
            None => core.notice(error.to_string()),
        }
    }

    fn finish_audio(
        &mut self,
        core: &mut Core,
        takes: Vec<AudioTake>,
        placements: Vec<Result<Vec<ClipId>, EditError>>,
        recorded: bool,
    ) {
        let mut unplugged = false;
        let mut lost = 0.0_f64;
        for (mut take, placed) in takes.into_iter().zip(placements) {
            let has_begun = take
                .facts
                .until
                .is_some_and(|until| take.facts.has_begun(until));
            if take.is_empty() && has_begun && !take.is_known_to_be_silent {
                core.notice(NO_INPUT);
            }
            let result = take.take_result();
            if let Some(Ok(written)) = &result {
                self.written.push(written.file);
            }
            match (placed, result) {
                (Err(error), _) => self.keep_after(core, &take.path, &error.into()),
                (_, Some(Err(error))) => self.keep_after(core, &take.path, &error.into()),
                (Ok(placed), Some(Ok(written))) => {
                    lost = lost.max(written.lost as f64 / written.facts.rate);
                    let place = written.facts.without_place(written.frames);
                    match place.filter(|_| placed.is_empty()) {
                        Some(facts) => self.keep_without_place(core, &take.path, &facts),
                        None => {
                            unplugged |= written.was_unplugged;
                            self.copies
                                .landed(core, Some(&take.path), Some(written.file));
                        }
                    }
                }
                // On close a writer may still be working. Leave its file for recovery.
                (_, None) => {}
            }
        }
        if unplugged {
            core.notice(if recorded {
                "The input was disconnected. What was recorded until then is in the project."
            } else {
                "The input was disconnected before anything was recorded. Connect it again, \
                 then press R."
            });
        } else if lost > 0.0 {
            // A short one would round to nothing.
            let lost = lost.max(0.01);
            core.notice(format!(
                "{lost:.2} seconds of the recording are silent, because the {computer} was too busy. \
                 Close other apps or choose a larger buffer.",
                computer = crate::computer!()
            ));
        }
    }

    fn keep_after(&mut self, core: &mut Core, path: &Path, error: &SessionError) {
        let text = format!("The recording could not be put into the project. {error}");
        self.keep(core, path, text);
    }

    /// Nothing was playing, so nobody knows where it belongs.
    fn keep_without_place(&mut self, core: &mut Core, path: &Path, facts: &Facts) {
        let text = "Nothing was playing while this was recorded. Check the output in the settings.";
        // If this fails, it is offered from the start of the song on.
        let _ = audio_take::write_note(path, facts);
        self.keep(core, path, text.into());
    }

    fn keep(&mut self, core: &mut Core, path: &Path, mut text: String) {
        // It is offered although its note cannot be read now. To recover it, that has to work.
        let look = |read| recovery::look_at(path, &core.editor, read);
        if let Ok(Some(kept)) = look(Unfinished::read).or_else(|_| look(Unfinished::without_note)) {
            text = format!("{text} {KEPT}");
            self.interrupted.push(kept);
            core.changed.recording = true;
        }
        core.notice(text);
    }

    /// While takes of notes wait for the audio files, tries how the project will be with them.
    /// `changed` says that somebody has edited it. The planner has to `forget` their tracks
    /// when that begins, changes or ends.
    pub fn preview_takes(&mut self, editor: &mut Editor, changed: bool, forget: &mut Vec<TrackId>) {
        let notes = &self.finishing.notes;
        let waiting = !self.is_undone && notes.iter().any(NoteTake::makes_takes);
        if !waiting {
            forget.append(&mut self.waiting);
            self.landed = None;
            return;
        }
        if !changed && !self.waiting.is_empty() {
            return;
        }
        if changed && !self.waiting.is_empty() {
            for preview in &mut self.previews {
                if let Some(take) = notes.iter().find(|take| take.track == preview.track) {
                    (preview.notes, preview.midi_take) = take.shown(editor, true);
                }
            }
        }
        self.waiting = notes.iter().map(|take| take.track).collect();
        forget.extend(&self.waiting);
        self.landed = editor
            .preview(|editor| {
                for take in notes {
                    if !take.is_empty() && !take.can_use_track(editor) {
                        continue;
                    }
                    take.land_with_rides(editor)?;
                }
                Ok(())
            })
            .ok()
            .map(|(project, _)| project);
    }

    /// What the playback plan is made of.
    pub fn project_for_playback<'a>(&'a self, editor: &'a Editor) -> &'a Project {
        self.landed.as_ref().unwrap_or_else(|| editor.project())
    }

    /// What the plan must add during cycles and while the files are being completed.
    /// `None` unless it is different from the last time.
    pub fn take_overlay(&mut self) -> Option<BTreeMap<TrackId, Overlay>> {
        self.overlay.take()
    }

    pub fn records_midi_takes(&self) -> bool {
        self.running.notes.iter().any(NoteTake::makes_takes)
    }

    pub fn update_overlay(&mut self) {
        let new: BTreeMap<_, _> = if self.is_undone {
            BTreeMap::new()
        } else if self.is_finishing() {
            self.finishing
                .notes
                .iter()
                .filter(|take| !take.makes_takes())
                .map(|take| (take.track, take.finished()))
                .collect()
        } else {
            self.running
                .notes
                .iter()
                .filter_map(|take| {
                    let mut music = take.repeated()?;
                    if let Some((start, _)) = music.silences
                        && let Some(hands) = self.hands.get(&take.track)
                    {
                        music.controls = hands.held_at(start);
                    }
                    Some((take.track, music))
                })
                .collect()
        };
        if new == self.unsaved {
            return;
        }
        self.overlay = Some(
            new.iter()
                .map(|(&track, unsaved)| {
                    (
                        track,
                        Overlay {
                            silences: unsaved.silences,
                            notes: PlanNote::sorted(unsaved.notes.iter().map(|note| PlanNote {
                                start: note.start,
                                end: note.start + note.length,
                                key: note.key,
                                velocity: f32::from(note.velocity) / 127.0,
                            })),
                            controls: (unsaved.controls.iter()).filter_map(plan_control).collect(),
                        },
                    )
                })
                .collect(),
        );
        self.unsaved = new;
    }

    pub fn previews(&self) -> &[RecordingPreview] {
        &self.previews
    }

    fn update_previews(&mut self, core: &mut Core) {
        let heard = core.engine.heard_at(core.engine.host_time());
        let heard = heard.filter(|heard| heard.playing);
        let (takes, heard) = if self.is_finishing() {
            (&self.finishing, None)
        } else {
            (&self.running, heard)
        };
        let mut new = Vec::new();
        if !self.is_undone && self.punch_in.is_none() {
            if self.is_finishing() && !self.waiting.is_empty() && !self.previews.is_empty() {
                new = std::mem::take(&mut self.previews);
                new.retain(|preview| takes.notes.iter().any(|take| take.track == preview.track));
            } else {
                for notes in &takes.notes {
                    let preview = preview_of_notes(core, notes, self.is_finishing());
                    if notes.punch.is_none() || preview.end > preview.start {
                        new.push(preview);
                    }
                }
            }
            for take in &takes.audio {
                let preview = preview_of_audio(take, heard);
                if take.facts.punch.is_none() || preview.end > preview.start {
                    new.push(preview);
                }
            }
        }
        // Comparing waveforms would take longer than drawing them.
        core.changed.recording |= !new.is_empty() || !self.previews.is_empty();
        self.previews = new;
    }

    // ---- the input ---------------------------------------------------------

    /// Check before changing the output, the delay or which tracks are armed.
    pub fn check_preferences(&self, core: &Core, new: &Preferences) -> Result<(), SessionError> {
        let changes_input = core.preferences.input != new.input && self.is_recording_audio();
        let uses_default = core
            .mix
            .recorded
            .iter()
            .any(|id| !core.mix.inputs.contains_key(id));
        if changes_input || (uses_default && core.preferences.default_input != new.default_input) {
            return Err(SessionError::say(STOP_FIRST));
        }
        if core.preferences.buffer_frames != new.buffer_frames && self.is_recording_audio() {
            return Err(SessionError::say(STOP_BEFORE_SIZE));
        }
        Ok(())
    }

    /// Closes both inputs before anything opens with another buffer size. Returns the recording
    /// input's ID if it was open.
    ///
    /// On a Mac, an open input would get a buffer of the new size, and then its callback in
    /// coreaudio-rs asks Core Audio for the format. That waits for whoever changes the size, who
    /// waits for the callback, so Moss would stand still for good.
    ///
    /// Until it is open again, it counts as lost: no other one takes its place.
    pub fn close_for_new_size(&mut self, core: &mut Core) -> Option<String> {
        if core.is_offline || self.input_is_fed {
            return None;
        }
        if let Some(talking) = &mut self.talking
            && let CallInput::Separate(input) = &mut talking.input
        {
            *input = None;
            talking.voice = None;
        }
        // It may have failed since the last tick.
        if self.check_connection(core) {
            self.route(core);
        }
        let input = self.input.take()?;
        let id = input.info().id.clone();
        self.lost = Some(Lost {
            id: id.clone(),
            looked: Instant::now(),
        });
        Some(id)
    }

    /// The new buffer size has failed, and the old one is back.
    pub fn reopen_closed(&mut self, core: &mut Core) {
        self.remind_of_lost(core);
        self.route(core);
    }

    /// Once the output size is settled, reopen the call's separate input by its own ID.
    pub fn reopen_call_input(&mut self, core: &Core) {
        if let Some(talking) = &mut self.talking
            && let CallInput::Separate(input) = &mut talking.input
            && input.is_none()
            && let Some(id) = &talking.device
        {
            *input = find_input(core, id);
            self.listen_to_talk();
        }
    }

    /// The input device, its channel, the buffer size or the delay are different. `closed` is
    /// the input that was closed for that.
    pub fn preferences_changed(
        &mut self,
        core: &mut Core,
        old: &Preferences,
        closed: Option<&str>,
    ) -> Result<(), SessionError> {
        if let Some(id) = input_to_open(&core.preferences, old, closed) {
            let id = id.map(str::to_owned);
            self.change_input(core, id.as_deref())?;
            self.lost = None;
        }
        if let Some(input) = &mut self.input {
            correct(input, &core.preferences);
        }
        if old.default_input != core.preferences.default_input {
            self.levels
                .get_mut()
                .retain(|id, _| core.mix.inputs.contains_key(id));
            // Now two armed tracks may have the same input.
            let mut taken = Vec::new();
            for track in std::mem::take(&mut core.mix.armed) {
                let input = core.input_of(track);
                if !taken.contains(&input) {
                    taken.push(input);
                    core.mix.armed.insert(track);
                }
            }
            core.changed.tracks = true;
        }
        self.route(core);
        Ok(())
    }

    /// Takes this one instead of the one that is open, unless nobody needs any.
    fn change_input(&mut self, core: &mut Core, id: Option<&str>) -> Result<(), SessionError> {
        if self.needs_input(core) && HAS_INPUTS && !core.is_offline && !self.input_is_fed {
            let input = core.engine.open_input(id)?;
            self.use_input(core, input);
            self.input_problem = None;
        }
        Ok(())
    }

    /// The input of the settings, chosen once more.
    pub fn input_chosen_again(&mut self, core: &mut Core) -> Result<(), SessionError> {
        if self.is_recording_audio() {
            return Err(SessionError::say(STOP_FIRST));
        }
        let id = core.preferences.input.clone();
        self.change_input(core, id.as_deref())?;
        self.lost = None;
        self.route(core);
        core.changed.devices = true;
        Ok(())
    }

    /// Opens the input for its level only, or closes it unless it is needed.
    pub fn test_input(&mut self, core: &mut Core, on: bool) -> Result<(), SessionError> {
        if on {
            // It can have gone since the last tick.
            self.look_at_input(core, find_input);
            // An armed track has used it until now.
            self.tested.get_mut().fill(0.0);
        }
        self.is_testing = on;
        if !on {
            self.close_unused_input(core);
            return Ok(());
        }
        let result = self.fit_input(core);
        self.is_testing &= result.is_ok();
        result
    }

    pub fn find_input_device(
        &self,
        core: &Core,
    ) -> impl FnOnce() -> Option<(String, u16)> + Send + use<> {
        let open = (self.input.as_ref()).map(AudioInput::info);
        let open = open.map(|info| (info.device.clone(), info.channels));
        let may_ask = open.is_none() && !self.input_is_fed && !core.is_offline;
        let wanted = match &self.lost {
            Some(lost) => Some(lost.id.clone()),
            None => core.preferences.input.clone(),
        };
        move || {
            if !may_ask {
                return open;
            }
            let mut devices = moss_audio_engine::input_devices().into_iter();
            let found = devices.find(|device| match &wanted {
                Some(id) => device.id == *id,
                None => device.is_default,
            })?;
            Some((found.name, found.channels))
        }
    }

    /// The highest level of each channel of the input since the last call. Empty while
    /// none is open.
    pub fn input_levels(&self) -> Vec<f32> {
        let mut tested = self.tested.borrow_mut();
        let silence = vec![0.0; tested.len()];
        std::mem::replace(&mut tested, silence)
    }

    pub fn tested_input(&self) -> Option<TestedInput> {
        let tested = self.input.as_ref().map(|input| TestedInput {
            stream: self.streams,
            buffers: input.buffers(),
        });
        self.is_testing.then(|| tested.unwrap_or_default())
    }

    /// The highest level that an armed track got from its input since the last call, left
    /// and right.
    pub fn take_input_level(&self, core: &Core, track: TrackId) -> Option<[f32; 2]> {
        let is_armed = core.mix.armed.contains(&track);
        let level = self.levels.borrow_mut().remove(&track);
        is_armed.then(|| level.unwrap_or_default())
    }

    fn measure_input(&mut self, core: &Core) {
        let levels = (self.input.as_ref()).map_or(Vec::new(), AudioInput::take_levels);
        let of_tracks = self.levels.get_mut();
        of_tracks.retain(|track, _| core.mix.armed.contains(track));
        for track in &core.mix.armed {
            let InputChannels { first, stereo } = core.input_of(*track);
            let left = usize::from(first);
            let highest = of_tracks.entry(*track).or_default();
            for (highest, place) in highest.iter_mut().zip([left, left + usize::from(stereo)]) {
                *highest = highest.max(levels.get(place).copied().unwrap_or_default());
            }
        }
        let tested = self.tested.get_mut();
        tested.resize(levels.len(), 0.0);
        for (highest, level) in tested.iter_mut().zip(&levels) {
            *highest = highest.max(*level);
        }
    }

    /// Says it if the device does not have the channels of one of these tracks.
    fn missing_channel(&self, core: &Core, tracks: &BTreeSet<TrackId>) -> Option<SessionError> {
        let available = self.input.as_ref()?.info().channels;
        let mut tracks = tracks.iter().map(|track| (track, core.input_of(*track)));
        let last = |input: InputChannels| u32::from(input.first) + u32::from(input.count());
        let (track, input) = tracks.find(|(_, input)| last(*input) > u32::from(available))?;
        let name = &core.editor.project().track(*track)?.name;
        let number = last(input);
        Some(SessionError::Say(match available {
            1 => format!(
                "“{name}” records from input {number}, and the device has only one input. Choose \
                 another input in its channel strip."
            ),
            _ => format!(
                "“{name}” records from input {number}, and the device has only {available} \
                 inputs. Choose another input in its channel strip."
            ),
        }))
    }

    /// Opens the input if somebody needs it, and closes it when nobody does, so
    /// that macOS does not show that the microphone is in use.
    fn fit_input(&mut self, core: &mut Core) -> Result<(), SessionError> {
        self.fit_input_with(core, open_input)
    }

    fn fit_input_with(
        &mut self,
        core: &mut Core,
        open: impl FnOnce(&Core) -> Result<AudioInput, SessionError>,
    ) -> Result<(), SessionError> {
        if self.input_is_fed && !core.is_offline {
            return Ok(());
        }
        if !self.needs_input(core) {
            self.close_unused_input(core);
            return Ok(());
        }
        if self.check_connection(core) && self.input.is_none() {
            self.route(core);
            return Err(SessionError::say(DISCONNECTED));
        }
        if self.input.is_some() {
            return Ok(());
        }
        if self.lost.is_some() {
            return match self.bring_back(core, find_input) {
                true => Ok(()),
                false => Err(SessionError::say(DISCONNECTED)),
            };
        }
        let result = open(core);
        if let Err(SessionError::Engine(EngineError::NotConnected)) = &result
            && let Some(id) = &core.preferences.input
        {
            self.lost = Some(Lost {
                id: id.clone(),
                looked: Instant::now(),
            });
        }
        self.use_input(core, result?);
        Ok(())
    }

    /// Before somebody arms or monitors a track, because the first notice may be long gone, and
    /// after another buffer size has failed.
    fn remind_of_lost(&mut self, core: &mut Core) {
        if self.lost.is_some() && !self.is_recording_audio() && !self.bring_back(core, find_input) {
            core.notice(DISCONNECTED);
        }
    }

    fn needs_input(&self, core: &Core) -> bool {
        self.tracks_need_input(core)
            || self.is_testing
            || self.talking.as_ref().is_some_and(Talking::shares_input)
    }

    fn tracks_need_input(&self, core: &Core) -> bool {
        self.has_input_tracks(core) || self.is_recording_audio()
    }

    /// Also while the last samples are on their way.
    fn is_recording_audio(&self) -> bool {
        !self.running.audio.is_empty()
            || (!self.finishing.audio.is_empty() && self.is_being_written())
    }

    /// The chosen output comes back, too, but not into a performance that is being recorded.
    fn look_at_output(&self, core: &mut Core) {
        if !core.transport.recording && !self.is_recording_audio() {
            core.changed.devices |= core.engine.look_for_output();
        }
    }

    /// Opens a missing input when it comes back and is needed.
    fn look_at_input(
        &mut self,
        core: &mut Core,
        find: impl FnOnce(&Core, &str) -> Option<AudioInput>,
    ) {
        self.measure_input(core);
        if self.check_connection(core) {
            self.route(core);
        }
        let is_due = (self.lost.as_ref()).is_some_and(|lost| lost.looked.elapsed() >= LOOK_AGAIN);
        if is_due && self.needs_input(core) && !self.is_recording_audio() {
            self.bring_back(core, find);
        }
    }

    /// Opens the input that was lost, if it is there. It can have changed its rate.
    fn bring_back(
        &mut self,
        core: &mut Core,
        find: impl FnOnce(&Core, &str) -> Option<AudioInput>,
    ) -> bool {
        let Some(lost) = &mut self.lost else {
            return false;
        };
        lost.looked = Instant::now();
        let Some(input) = find(core, &lost.id) else {
            return false;
        };
        self.use_input(core, input);
        self.input_problem = None;
        self.route(core);
        core.changed.devices = true;
        true
    }

    fn check_connection(&mut self, core: &mut Core) -> bool {
        let lost = self.input.take_if(|input| !input.is_connected());
        let Some(lost) = lost else {
            return false;
        };
        self.clear_levels();
        self.lost = Some(Lost {
            id: lost.info().id.clone(),
            looked: Instant::now(),
        });
        drop(lost);
        core.changed.devices = true;
        let is_recording = !self.running.audio.is_empty() || !self.finishing.audio.is_empty();
        let is_needed = self.is_testing || self.has_input_tracks(core);
        let is_wanted = self.needs_input(core);
        // With another sample rate, a device is lost for a moment only. The call says by
        // itself when it has ended.
        if is_recording || (is_wanted && self.bring_back(core, find_input)) {
            // The writer says it if something was being recorded.
            return true;
        }
        if is_needed {
            core.notice(DISCONNECTED);
        }
        true
    }

    /// For tests: from now on, recordings use an input that the test feeds.
    pub fn use_offline_input(&mut self, core: &mut Core, channels: u16) -> OfflineInput {
        let (input, feed) =
            (core.engine).open_offline_input(SAMPLE_RATE, channels, Duration::default());
        self.use_input(core, input);
        core.changed.devices = true;
        self.input_is_fed = true;
        self.route(core);
        feed
    }

    fn clear_levels(&mut self) {
        self.levels.get_mut().clear();
        self.tested.get_mut().clear();
    }

    fn use_input(&mut self, core: &mut Core, mut input: AudioInput) {
        self.lost = None;
        core.engine.listen_to(&mut input);
        self.forget_routes();
        self.clear_levels();
        correct(&mut input, &core.preferences);
        self.input = Some(input);
        self.streams += 1;
        if self.talking.as_ref().is_some_and(Talking::shares_input) {
            self.listen_to_talk();
        }
    }

    /// Opens the input for the call, or ends that. A recording goes on either way.
    pub fn set_talking(
        &mut self,
        core: &mut Core,
        channels: Option<InputChannels>,
    ) -> Result<(), SessionError> {
        self.set_talking_with(core, channels, open_input)
    }

    fn set_talking_with(
        &mut self,
        core: &mut Core,
        channels: Option<InputChannels>,
        open: impl FnOnce(&Core) -> Result<AudioInput, SessionError>,
    ) -> Result<(), SessionError> {
        if channels.is_some() {
            // It can have gone since the last tick.
            self.look_at_input(core, find_input);
        }
        let previous = self.talking.take();
        if let Some(channels) = channels {
            let mut talking = previous.unwrap_or_default();
            talking.channels = channels;
            talking.voice = None;
            // A test waiting for the lost device can continue while the call uses another one.
            if talking.device.is_none()
                && !self.tracks_need_input(core)
                && (!self.input_is_fed || core.is_offline)
                && let Some(lost) = &self.lost
            {
                let input = open(core)?;
                if !lost.id.is_empty() && input.info().id == lost.id {
                    self.use_input(core, input);
                } else {
                    talking.input = CallInput::Separate(Some(input));
                }
            }
            let shares_input = talking.shares_input();
            self.talking = Some(talking);
            if shares_input && let Err(error) = self.fit_input(core) {
                self.talking = None;
                return Err(error);
            }
            // Unless the input has just been opened.
            if self.talking.as_ref().is_some_and(|it| it.voice.is_none()) {
                self.listen_to_talk();
            }
            if self.talking.as_ref().is_some_and(|it| it.voice.is_none()) {
                self.talking = None;
                self.close_unused_input(core);
                return Err(SessionError::say(NO_CALL_INPUT));
            }
        } else {
            self.close_unused_input(core);
        }
        core.changed.devices = true;
        Ok(())
    }

    fn close_unused_input(&mut self, core: &mut Core) {
        if !self.needs_input(core) && !core.is_offline && !self.input_is_fed {
            if self.check_connection(core) {
                self.route(core);
            }
            self.input = None;
        }
    }

    fn listen_to_talk(&mut self) {
        let Some(talking) = &mut self.talking else {
            return;
        };
        let input = match &mut talking.input {
            CallInput::Shared => self.input.as_mut(),
            CallInput::Separate(input) => input.as_mut(),
        };
        let Some(input) = input.filter(|input| input.is_connected()) else {
            return;
        };
        let id = &input.info().id;
        talking.voice = None;
        if *talking.device.get_or_insert_with(|| id.clone()) == *id {
            talking.voice = input.start_voice(talking.channels);
        }
    }

    pub fn talks_on(&self) -> Option<InputChannels> {
        self.talking.as_ref().map(|talking| talking.channels)
    }

    pub fn take_voice(&mut self) -> Option<VoiceIn> {
        self.talking.as_mut()?.voice.take()
    }

    // ---- after a crash -------------------------------------------------------

    pub fn interrupted(&self) -> &[InterruptedRecording] {
        &self.interrupted
    }

    pub(crate) fn recovery_copy(&self) -> RecoveryCopy {
        RecoveryCopy {
            interrupted: self
                .interrupted
                .iter()
                .map(|take| take.path.clone())
                .collect(),
            finishing: self
                .finishing
                .audio
                .iter()
                .map(|take| take.path.clone())
                .collect(),
            diaries: self.finishing.notes.iter().map(NoteTake::diary_copy).collect(),
        }
    }

    /// Keep the old paths for interrupted recordings that could not be copied.
    pub(crate) fn project_moved(&mut self, path: &Path, copied: CopiedRecovery) {
        self.copies.song_moved();
        for (take, copied) in self.interrupted.iter_mut().zip(copied.interrupted) {
            if let Some(path) = copied {
                take.path = path;
            }
        }
        let folder = path.join(UNFINISHED);
        for take in &mut self.finishing.audio {
            take.path = folder.join(take.path.file_name().unwrap_or_default());
        }
        for (take, diary) in self.finishing.notes.iter_mut().zip(copied.diaries) {
            if let Some(diary) = diary {
                take.use_diary(diary);
            }
        }
    }

    /// Puts an interrupted recording into the project where it was recorded, on
    /// its track or on a new one.
    pub fn recover(&mut self, core: &mut Core, path: &Path) -> Result<(), SessionError> {
        let place = self.place_of(path)?;
        let failed = |error| SessionError::Io("The recording could not be recovered", error);
        if self.has_landed(core, path) {
            self.interrupted.remove(place);
            return Ok(());
        }
        if recovery::has_notes(path) {
            let mut take = notes::read(path, &core.editor).map_err(failed)?;
            // It may fit later, and there is no other copy.
            let only_rides = take.is_empty() && take.rides.is_some();
            if let Some(rides) = &mut take.rides
                && !rides.keep_usable(&core.editor)
                && only_rides
            {
                return Err(SessionError::say(NO_PLUGIN));
            }
            let (clips, notices) = core
                .editor
                .land(|editor| editor.land_as(Some(path), |editor| take.land_with_rides(editor)))?;
            if only_rides && clips.is_empty() {
                return Err(SessionError::Say(format!("{} {KEPT}", notices.join(" "))));
            }
            for message in notices {
                core.notice(message);
            }
            self.copies.landed(core, Some(path), None);
            self.look_at_copies_offline(core);
            self.interrupted.remove(place);
            return Ok(());
        }
        let bpm = core.editor.project().bpm();
        let Unfinished { facts, frames } = Unfinished::read(path, bpm).map_err(failed)?;
        let take = AudioTake::of_file(path, facts, frames, core.store.clone())?;
        self.recovering.push(take);
        self.interrupted.remove(place);
        Ok(())
    }

    fn recovered(&mut self, core: &mut Core, take: AudioTake) {
        if !self.has_landed(core, &take.path) {
            let audio = vec![take];
            let notes = Vec::new();
            self.arrive(core, Takes { notes, audio });
        }
    }

    /// Somebody else can have had it, and has sent it back meanwhile. Then only the safety copy
    /// is left to do.
    fn has_landed(&mut self, core: &mut Core, path: &Path) -> bool {
        let landed = core.editor.landed(path);
        if let Some(take) = landed {
            self.copies.landed(core, Some(path), take.file);
            self.look_at_copies_offline(core);
        }
        landed.is_some()
    }

    pub fn discard(&mut self, core: &mut Core, path: &Path) -> Result<(), SessionError> {
        let place = self.place_of(path)?;
        if is_here(core, path) {
            recovery::discard(path)
                .map_err(|error| SessionError::Io("The recording could not be put away", error))?;
        }
        self.interrupted.remove(place);
        Ok(())
    }

    fn place_of(&self, path: &Path) -> Result<usize, SessionError> {
        let place = self.interrupted.iter().position(|r| r.path == path);
        place.ok_or_else(|| SessionError::say("This recording is not there any more."))
    }

    /// The project closes. Ends a recording with its last samples, and then the music.
    fn end(&mut self, core: &mut Core) {
        if core.transport.recording {
            self.stop(core);
        }
        if !wait_for(&mut self.finishing.audio, LAST_SAMPLES) {
            // This ends all takes with what has arrived.
            self.input = None;
        }
        // From here on it can take long, and nobody could stop the music.
        core.engine.stop();
    }

    /// The project closes. Ends the recording and the music, and waits for the file of the
    /// recording, so that it is in the project. Then waits until the disk has it.
    pub fn close(&mut self, core: &mut Core) {
        self.end(core);
        wait_for(&mut self.finishing.audio, LAST_FILE);
        if self.is_finishing() {
            // A file that is not complete is found when the project is opened again.
            self.complete(core);
        }
        let mut recovering = std::mem::take(&mut self.recovering);
        wait_for(&mut recovering, LAST_RECOVERY);
        for take in recovering {
            self.recovered(core, take);
        }
        self.finish_copies(core, false);
        let mut unwanted = std::mem::take(&mut self.unwanted);
        unwanted.retain_mut(|take| !take.is_put_away());
        wait_for(&mut unwanted, LAST_RECOVERY);
        for take in &mut unwanted {
            take.is_put_away();
        }
        self.input = None;
        self.played = None;
    }

    #[cfg(test)]
    pub fn wait_for_disk(&self) -> std::io::Result<()> {
        self.copies.disk.as_ref().map_or(Ok(()), |disk| disk.wait())
    }

    /// Before the song closes or goes to another folder, waits until the disk has all takes, or
    /// all edits, which only the others in a shared song wait for.
    pub fn finish_copies(&mut self, core: &mut Core, for_edits: bool) {
        self.written.extend(self.copies.finish(core, for_edits));
    }

    pub(crate) fn check_copies_before_moving(&mut self, core: &mut Core) -> Result<(), SessionError> {
        self.written.extend(self.copies.poll_flush(core));
        if self.copies.is_flushing() {
            return Err(SessionError::say(
                "Moss is still waiting for the original disk. Choose Save As again.",
            ));
        }
        Ok(())
    }

    pub(crate) fn unconfirmed_audio(&self) -> Vec<FileHash> {
        self.copies.unconfirmed_audio().collect()
    }

    /// ⌘S has worked.
    pub fn disk_is_well(&mut self, core: &mut Core) {
        self.copies.disk_is_well(core);
    }

    /// What the disk has refused until the end, with the names of the tracks. It is
    /// offered after the next start if at least its file could be written.
    pub fn lost(&mut self) -> Vec<String> {
        self.finishing
            .notes
            .iter_mut()
            .filter_map(|take| {
                take.save()
                    .err()
                    .map(|_| format!("the recording on “{}”", take.track_name))
            })
            .collect()
    }
}

#[derive(PartialEq, Eq)]
pub(crate) struct RecoveryCopy {
    interrupted: Vec<PathBuf>,
    finishing: Vec<PathBuf>,
    diaries: Vec<Option<DiaryCopy>>,
}

pub(crate) struct CopiedRecovery {
    interrupted: Vec<Option<PathBuf>>,
    diaries: Vec<Option<CopiedDiary>>,
}

impl RecoveryCopy {
    pub fn has_files(&self) -> bool {
        !self.interrupted.is_empty()
            || !self.finishing.is_empty()
            || self.diaries.iter().any(Option::is_some)
    }

    pub fn write(&self, path: &Path) -> std::io::Result<CopiedRecovery> {
        let folder = path.join(UNFINISHED);
        if !self.finishing.is_empty() || self.diaries.iter().any(Option::is_some) {
            project_file::directory(&folder)?;
        }
        for from in &self.finishing {
            recovery::copy(from, &folder)?;
        }
        let diaries = self
            .diaries
            .iter()
            .map(|diary| diary.as_ref().map(|diary| diary.write(&folder)).transpose())
            .collect::<std::io::Result<_>>()?;
        let interrupted: Vec<_> = self
            .interrupted
            .iter()
            .map(|from| recovery::copy(from, &folder).ok())
            .collect();
        if !self.finishing.is_empty()
            || self.diaries.iter().any(Option::is_some)
            || interrupted.iter().any(Option::is_some)
        {
            project_file::if_possible(project_file::sync_folder(&folder))?;
        }
        Ok(CopiedRecovery { interrupted, diaries })
    }
}

/// Whether all their files are complete within this time.
fn wait_for(takes: &mut [AudioTake], time: Duration) -> bool {
    let end = Instant::now() + time;
    let done = takes.iter_mut().map(|take| take.wait(end));
    done.fold(true, BitAnd::bitand)
}

fn no_track(core: &Core) -> SessionError {
    if let Some(track) = core
        .mix
        .selected
        .and_then(|id| core.editor.project().track(id))
        && track.kind == TrackKind::Audio
    {
        return SessionError::say(format!(
            "Arm “{}” with its R button first, and then record.",
            track.name
        ));
    }
    SessionError::say("Select a software instrument track to record notes, or arm an audio track.")
}

fn check_instrument(core: &Core, track: TrackId) -> Result<(), SessionError> {
    let project = core.editor.project();
    let track = project.track(track).ok_or_else(|| no_track(core))?;
    core.editor.check_not_frozen([track.id])?;
    core.check_thawed([track.id])?;
    let name = &track.name;
    let Some(slot) = project.instrument(track.id) else {
        return Err(SessionError::say(format!(
            "“{name}” has no instrument. Choose one for it, and then record."
        )));
    };
    if let Some(owner) = core.editor.slot_locked_by(slot.id) {
        let person = project.person(owner);
        return Err(SessionError::from(EditError::Locked {
            owner,
            owner_name: person.map_or("somebody else".into(), |person| person.name.clone()),
            what: format!("“{}” on “{name}”", slot.device.name()),
            advice: "record on an instrument track of your own, or choose Take Over if you have \
                     the plug-in",
        }));
    }
    Ok(())
}

/// A position for [`AudioTake::stop`].
fn place_of(heard: Option<Heard>) -> Option<(f64, u32)> {
    heard.filter(|h| h.playing).map(|h| (h.tick, h.pass))
}

/// Whether this project has the file. What Save As could not copy is still in the old one, which
/// keeps it.
fn is_here(core: &Core, path: &Path) -> bool {
    path.parent() == Some(unfinished_folder(core).as_path())
}

/// A project that is not on disk keeps its recordings with the files that are
/// nowhere else, either.
fn unfinished_folder(core: &Core) -> PathBuf {
    core.unfinished_folder().unwrap_or_else(|| {
        let name = format!("moss-unfinished-{}", std::process::id());
        std::env::temp_dir().join(name)
    })
}

/// An input that is away or was closed for a buffer size change.
struct Lost {
    id: String,
    /// The last time that somebody looked whether it is back.
    looked: Instant,
}

const LOOK_AGAIN: Duration = Duration::from_secs(1);

/// The input for the `new` preferences: its ID, or `None` for what the system uses. No answer if
/// the open one stays. `closed` is the one that was closed for another buffer size.
fn input_to_open<'a>(
    new: &'a Preferences,
    old: &Preferences,
    closed: Option<&'a str>,
) -> Option<Option<&'a str>> {
    match old.input == new.input {
        // The system can use another one by now, and nobody has chosen that.
        true => closed.map(Some),
        false => Some(new.input.as_deref()),
    }
}

/// Only this one. Tests never open a device.
fn find_input(core: &Core, id: &str) -> Option<AudioInput> {
    let is_there = !core.is_offline && !id.is_empty() && moss_audio_engine::has_input(id);
    let input = is_there.then(|| core.engine.open_input(Some(id)))?;
    input.ok()
}

/// Opens the one from the settings. The window has asked for permission.
fn open_input(core: &Core) -> Result<AudioInput, SessionError> {
    if !HAS_INPUTS {
        return Err(SessionError::say(match cfg!(windows) {
            true => "Recording audio is not available on Windows yet.",
            false => "Recording audio is not available on Linux yet.",
        }));
    }
    Ok(core.engine.open_input(core.preferences.input.as_deref())?)
}

/// The delay of the settings moves recordings later, the correction of the engine
/// moves them earlier.
fn correct(input: &mut AudioInput, preferences: &Preferences) {
    input.set_correction(-f64::from(preferences.recording_delay) / SAMPLE_RATE);
}

fn preview_of_notes(core: &mut Core, take: &NoteTake, is_over: bool) -> RecordingPreview {
    let (start, end) = take.range();
    let bars = core.editor.project().bars();
    // A region that is there already does not become longer at its beginning.
    let start = if take.punch.is_none() && take.region(&core.editor).is_none() {
        bars.at(start).start
    } else {
        start
    };
    let (notes, midi_take) = take.shown(&mut core.editor, is_over);
    RecordingPreview {
        track: take.track,
        start,
        // Equal until it begins.
        end: if end > take.from { end } else { start },
        notes,
        peaks: None,
        first_frame: 0,
        frames: 0,
        pass: take.pass(),
        midi_take,
        new_region: false,
        previous: None,
        passes: Vec::new(),
        complete_until: None,
    }
}

/// `heard` is `None` after it was stopped.
fn preview_of_audio(take: &AudioTake, heard: Option<Heard>) -> RecordingPreview {
    let AudioTake { facts, peaks, .. } = take;
    let frames = peaks.as_ref().map_or(0, |peaks| peaks.frames() as u64);
    let mut stretches = facts.stretches(frames);
    let last = stretches.last().copied();
    // Without any sound, no region grows.
    let heard = heard.filter(|_| take.frames() > 0);
    let heard = heard.map(|heard| (heard.tick, heard.pass)).or(facts.until);
    let heard = heard.filter(|&place| facts.punch.is_none() || facts.has_begun(place));
    let mut pass = heard.map_or(0, |(_, pass)| pass.saturating_sub(facts.first_pass));
    let start = match facts.cycle {
        Some((start, _)) if pass > 0 => start,
        _ => facts.from,
    };
    let mut end = heard.map_or(start, |(tick, _)| (tick.round() as Ticks).max(start));
    if let Some(punch) = facts.punch {
        end = end.min(punch.right);
        // Keep the completed pass in sight until the next punch-in.
        if end <= start
            && let Some(last) = last.filter(|s| s.pass < pass)
        {
            pass = last.pass;
            end = last.end;
        }
    }
    let mut preview = RecordingPreview {
        track: facts.track,
        start,
        end,
        notes: Vec::new(),
        peaks: peaks.clone(),
        first_frame: 0,
        frames: 0,
        pass,
        midi_take: None,
        new_region: facts.overlapping == OverlappingAudio::NewRegion,
        previous: None,
        passes: Vec::new(),
        complete_until: None,
    };
    let frames =
        |a, b| (facts.tempo.frames_between(a, b) * facts.rate / SAMPLE_RATE).round() as u64;
    stretches.retain(|stretch| stretch.pass <= pass);
    // The file is a moment behind what is heard, also when the cycle jumps.
    let last = stretches.last_mut().map(|last| {
        last.end = match last.pass < pass {
            true => facts.cycle.map_or(last.end, |(_, end)| end),
            false => end.max(last.start),
        };
        *last
    });
    let previous = stretches.iter().rfind(|stretch| stretch.pass + 1 == pass);
    preview.previous = previous.map(|stretch| PreviousPass {
        start: stretch.start,
        end: stretch.end,
        first_frame: stretch.frame.max(0.0).round() as u64,
        frames: frames(stretch.start, stretch.end),
    });
    preview.complete_until = facts.complete_until(stretches.iter().map(|it| (it, it.end)));
    preview.passes = stretches.iter().map(|it| (it.start, it.end)).collect();
    if let Some(last) = last.filter(|last| last.pass == pass) {
        preview.start = last.start;
        preview.end = last.end;
        preview.first_frame = last.frame.max(0.0).round() as u64;
        preview.frames = frames(last.start, last.end);
    } else {
        preview.passes.push((start, end));
    }
    preview
}

#[cfg(test)]
mod capture_random_tests;
#[cfg(test)]
mod capture_tests;
#[cfg(test)]
mod power_cut_tests;
#[cfg(test)]
mod punch_capture_tests;
#[cfg(test)]
mod tests;
