//! Part B: what a person plays or sings becomes part of the project.
//!
//! ```text
//! keyboards ──┬──► engine (heard at once)
//!             └──► NoteTake ───────────────────────────────► region of notes
//! microphone ────► Writer (a thread) ──► file ──► store ──► regions of audio
//! ```
//!
//! * `api.rs`: what the window calls.
//! * `keyboards.rs`: MIDI input, for as long as Moss runs.
//! * `notes.rs`: keys and controllers, from being pressed to being a region. Its
//!   `diary.rs` writes them down meanwhile.
//! * `take.rs`: a file from the microphone, from the first sample to its regions.
//! * `place.rs`: which part of such a file belongs where.
//! * `recovery.rs`: files that a crash has left.
//!
//! All positions are those that were heard at the moment when something was played.
//! The engine knows them for a moment in the past, whatever the latencies are.

mod api;
mod keyboards;
mod notes;
mod place;
mod recovery;
mod take;

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use moss_engine::{
    AudioInput, EngineError, Heard, LiveInput, NoteKind, OfflineInput, host_time_from_nanos,
};
use moss_media::MediaError;
use moss_model::{EditError, NewControl, NewNote, Ticks, TrackId, TrackKind, UndoScope};

pub use api::{InterruptedRecording, LiveEvent, RecordingPreview};
pub use keyboards::Keyboards;

use crate::plan::{Overlay, note_kind};
use crate::state::{Core, key_of};
use crate::{Preferences, SAMPLE_RATE, SessionError};
use keyboards::Played;
use moss_engine::{PlanControl, PlanNote};
use notes::{Beginning, Hands, NoteTake};
use place::Facts;
use recovery::Unfinished;
use take::{AudioTake, Written};

/// How long closing a project waits for the last samples, and then for the disk.
const LAST_SAMPLES: Duration = Duration::from_millis(300);
const LAST_FILE: Duration = Duration::from_millis(700);

/// How long to wait before notes are put into the project again, if the disk has
/// refused them.
const RETRY_NANOS: u64 = 1_000_000_000;

const KEPT: &str = " It is kept as an interrupted recording, so you can try again.";
const NO_INPUT: &str = "Nothing comes from the input, so nothing is recorded. Check whether the \
                        microphone is switched on, or choose another input in the settings.";

#[derive(Default)]
pub(crate) struct Recording {
    live: Option<LiveInput>,
    played: Option<mpsc::Receiver<Played>>,
    /// The track that the engine plays live.
    live_track: Option<TrackId>,
    hands: Hands,
    was_playing: bool,

    input: Option<AudioInput>,
    /// A test feeds it. No microphone may take its place.
    input_is_fed: bool,
    /// Why there is none, as the user was told.
    input_problem: Option<String>,
    is_testing: bool,

    /// Runs while `transport.recording` is true.
    take: Option<Running>,
    /// Has been stopped, but its file is not complete.
    finishing: Option<AudioTake>,
    /// The user has undone that one already.
    is_undone: bool,
    /// Thrown away, but their files are still being closed.
    unwanted: Vec<AudioTake>,
    /// Notes that the disk has refused, and when to try again, in host time.
    unsaved: Vec<NoteTake>,
    retry_at: u64,
    /// For tests: the disk refuses everything.
    #[cfg(test)]
    disk_is_full: bool,
    /// Files of earlier sessions, on their way into the project.
    recovering: Vec<AudioTake>,
    interrupted: Vec<InterruptedRecording>,

    preview: Option<RecordingPreview>,
    repeated: Option<Repeated>,
    overlay: Option<Option<Overlay>>,
}

enum Running {
    Notes(NoteTake),
    Audio(AudioTake),
}

/// See [`NoteTake::repeated`].
type Repeated = (Vec<NewNote>, Vec<NewControl>);

impl Recording {
    /// Once, when the project is there: connects the MIDI keyboards to the engine,
    /// and looks for interrupted recordings.
    pub fn open(&mut self, core: &mut Core) {
        let live = core.engine.live_input();
        self.played = Some(core.keyboards.connect(live.clone()));
        self.live = Some(live);
        if let Some(folder) = core.unfinished_folder() {
            self.interrupted = recovery::find(&folder, core.editor.project());
        }
    }

    /// Takes what was played since the last tick, updates the preview, and puts
    /// recordings into the project whose files are complete.
    pub fn tick(&mut self, core: &mut Core) {
        self.hear(core);
        if let Some(Running::Audio(take)) = &mut self.take
            && let Some(done) = take.look()
        {
            self.end_by_itself(core, done);
        }
        self.listen_for_silence(core);
        if let Some(take) = &mut self.finishing
            && let Some(done) = take.look()
        {
            self.complete(core, done);
        }
        let mut recovering = std::mem::take(&mut self.recovering);
        recovering.retain_mut(|take| match take.look() {
            Some(done) => {
                self.arrive(core, &take.path, done);
                false
            }
            None => true,
        });
        self.recovering = recovering;
        self.unwanted.retain(|take| !take.is_put_away());
        self.land_unsaved(core);
        self.look_at_input(core);
        self.update_overlay();
        self.update_preview(core);
    }

    /// Hands what was played since the last time to the recording. Call it before the
    /// transport stops: what is down then is let go.
    pub fn hear(&mut self, core: &Core) {
        let was_playing = std::mem::replace(&mut self.was_playing, core.transport.playing);
        if was_playing && !core.transport.playing {
            self.hands.let_go();
        }
        if let Some(Running::Notes(take)) = &mut self.take {
            let heard = core.engine.heard_at(core.engine.host_time());
            let cycle = core.transport.active_cycle();
            take.look(heard, core.engine.playhead(), cycle);
        }
        while let Some(played) = self.played.as_ref().and_then(|p| p.try_recv().ok()) {
            self.play(&played);
        }
        if let Some(Running::Notes(take)) = &mut self.take {
            take.write_down(core.engine.host_time());
        }
    }

    fn play(&mut self, played: &Played) {
        self.hands.play(played);
        if let Some(Running::Notes(take)) = &mut self.take {
            take.play(played);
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
            self.play(&played);
        }
    }

    /// Another track is selected, armed or gone: `core.mix` says which. Releases
    /// the keys that are held, and tells the engine the live track.
    pub fn track_changed(&mut self, core: &mut Core) {
        // A recording stays on its track, whatever is selected meanwhile.
        let track = match &self.take {
            Some(Running::Notes(take)) => Some(take.track),
            _ => (core.mix.selected)
                .filter(|track| core.track_kind(*track) == Some(TrackKind::Instrument)),
        };
        if track != self.live_track {
            self.hear(core);
            self.live_track = track;
            // The engine lets go of everything that is held on the old track. Keys
            // that are still down mean nothing to the new one.
            self.hands = Hands::default();
            core.engine.set_live_track(track.map(key_of));
        }
        // Without a device, a test brings its input after it has armed the track.
        let problem = self.fit_input(core).err().filter(|_| !core.is_offline);
        let problem = problem.map(|error| error.to_string());
        if let Some(problem) = &problem
            && self.input_problem.as_ref() != Some(problem)
        {
            core.notice(problem);
        }
        self.input_problem = problem;
    }

    /// Records from `from` on, with a count-in if nothing plays yet. Sets
    /// `core.transport` and tells the engine.
    pub fn start(&mut self, core: &mut Core, from: Ticks) -> Result<(), SessionError> {
        let track = check_track(core)?;
        self.hear(core);
        let project = core.editor.project();
        let name = (project.track(track)).map_or(String::new(), |track| track.name.clone());
        let bars = project.bars().clone();
        let is_playing = core.transport.playing;
        let count_in = core.preferences.count_in_bars;
        let heard = core.engine.heard_at(core.engine.host_time());

        let take = if core.track_kind(track) == Some(TrackKind::Audio) {
            self.fit_input(core)?;
            let heard = heard.filter(|heard| heard.playing && is_playing);
            let facts = Facts {
                track,
                track_name: name,
                from,
                bpm: core.editor.project().bpm(),
                cycle: core.transport.active_cycle(),
                first_pass: heard.map_or(0, |heard| heard.pass),
                rate: SAMPLE_RATE,
                segments: Vec::new(),
                until: None,
            };
            Running::Audio(self.start_audio(core, facts)?)
        } else {
            // The engine counts in the bars of the signature at `from`.
            let bar = bars.at(from).signature.bar_length();
            let beginning = Beginning {
                track,
                track_name: name,
                from,
                starts_at: (!is_playing).then_some(from - Ticks::from(count_in) * bar),
                heard,
                grid: core.preferences.input_quantize,
            };
            let mut take = NoteTake::new(beginning, bars, &self.hands);
            // Without its file, a crash would take it along. That is no reason not to
            // record.
            let _ = take.write_to(&unfinished_folder(core));
            Running::Notes(take)
        };
        if let Running::Audio(_) = take {
            core.mix.recorded = Some(track);
            core.mix.is_new = true;
        }
        self.take = Some(take);
        self.track_changed(core);
        if !is_playing {
            core.engine.record(from, count_in);
        }
        core.transport.playing = true;
        core.transport.recording = true;
        core.changed.transport = true;
        core.update_metronome();
        self.update_preview(core);
        Ok(())
    }

    fn start_audio(&mut self, core: &Core, facts: Facts) -> Result<AudioTake, SessionError> {
        let input = self.input.as_mut().ok_or(EngineError::NoInputDevice)?;
        let facts = Facts {
            rate: input.info().sample_rate,
            ..facts
        };
        let folder = unfinished_folder(core);
        AudioTake::start(&folder, facts, core.store.clone(), || input.start_take())
    }

    /// Ends the recording, but not the playing. Notes are in the project when this
    /// returns; audio follows in one of the next ticks.
    pub fn stop(&mut self, core: &mut Core) {
        self.hear(core);
        let heard = core.engine.heard_at(core.engine.host_time());
        match self.take.take() {
            Some(Running::Notes(take)) => self.arrive_with_notes(core, take),
            Some(Running::Audio(mut take)) => {
                take.stop(heard.filter(|h| h.playing).map(|h| (h.tick, h.pass)));
                self.finishing = Some(take);
            }
            None => {}
        }
        self.after_end(core);
    }

    /// Nothing records any more.
    fn after_end(&mut self, core: &mut Core) {
        core.transport.recording = false;
        core.changed.transport = true;
        core.mix.is_new |= core.mix.recorded.take().is_some();
        core.update_metronome();
        self.track_changed(core);
        self.update_overlay();
        self.update_preview(core);
    }

    /// The microphone was unplugged, or the disk is full.
    fn end_by_itself(&mut self, core: &mut Core, done: Result<Written, MediaError>) {
        if let Some(Running::Audio(take)) = self.take.take() {
            self.finishing = Some(take);
            self.complete(core, done);
            self.after_end(core);
        }
    }

    /// Ends the recording and throws it away, also one whose file is being
    /// completed. Its file goes to where that of [`discard`](Self::discard) does.
    pub fn cancel(&mut self, core: &mut Core) {
        match self.take.take() {
            Some(Running::Audio(take)) => self.throw_away(take),
            Some(Running::Notes(mut take)) => {
                let is_there = !take.is_empty() && take.save().is_ok();
                match take.path().filter(|_| is_there) {
                    Some(path) => drop(recovery::discard(path)),
                    None => take.remove_file(),
                }
            }
            None => {}
        }
        if let Some(take) = self.finishing.take() {
            self.throw_away(take);
        }
        self.is_undone = false;
        self.after_end(core);
    }

    fn throw_away(&mut self, take: AudioTake) {
        take.throw_away();
        self.unwanted.push(take);
    }

    /// Undoes a recording that was stopped, but is not in the project yet: it gets
    /// there, and is undone then. So it can be done again. `false` if there is none.
    pub fn undo(&mut self, core: &mut Core) -> bool {
        // The step before it is meant now. If this one came later, that one could
        // not be done again.
        self.forget_undone();
        self.is_undone = self.is_finishing();
        self.update_preview(core);
        self.is_undone
    }

    /// Takes the last [`undo`](Self::undo) back, as long as that has not happened.
    pub fn redo(&mut self, core: &mut Core) -> bool {
        let was_undone = std::mem::take(&mut self.is_undone);
        self.update_preview(core);
        was_undone
    }

    /// Puts a recording away that was undone and is still not in the project.
    pub fn forget_undone(&mut self) {
        if std::mem::take(&mut self.is_undone)
            && let Some(take) = self.finishing.take()
        {
            self.throw_away(take);
        }
    }

    /// Audio that was stopped is not in the project yet.
    pub fn is_finishing(&self) -> bool {
        self.finishing.is_some()
    }

    /// Somebody has asked for an interrupted recording, and its file is on the way.
    pub fn is_recovering(&self) -> bool {
        !self.recovering.is_empty()
    }

    /// The file of the last recording is in the store.
    fn complete(&mut self, core: &mut Core, done: Result<Written, MediaError>) {
        if let Some(take) = self.finishing.take() {
            let has_begun = (take.facts.until).is_some_and(|until| take.facts.has_begun(until));
            let is_silent = done.as_ref().is_ok_and(|written| written.frames == 0);
            if is_silent && has_begun && !take.is_known_to_be_silent {
                core.notice(NO_INPUT);
            }
            let is_there = self.arrive(core, &take.path, done);
            if std::mem::take(&mut self.is_undone)
                && is_there
                && let Err(error) = core.editor.undo(UndoScope::Edits)
            {
                core.notice(SessionError::from(error).to_string());
            }
        }
        self.update_preview(core);
        // The input was kept open for this, also if the track is not armed any more.
        self.track_changed(core);
    }

    /// Says it if the input delivers nothing. Some need a moment until they do.
    fn listen_for_silence(&mut self, core: &mut Core) {
        let now = core.engine.host_time();
        let heard = core.engine.heard_at(now).filter(|heard| heard.playing);
        if let Some(Running::Audio(take)) = &mut self.take
            && take.is_silent(now)
            && !take.is_known_to_be_silent
            && heard.is_some_and(|heard| take.facts.has_begun((heard.tick, heard.pass)))
        {
            take.is_known_to_be_silent = true;
            core.notice(NO_INPUT);
        }
    }

    /// Puts notes into the project. If that is not possible, they are kept until it
    /// is.
    fn arrive_with_notes(&mut self, core: &mut Core, mut take: NoteTake) {
        let Err(error) = self.land(core, &take) else {
            return take.remove_file();
        };
        let is_disk = matches!(error, EditError::Disk(_));
        let error = SessionError::from(error);
        let mut text = format!("The recording could not be put into the project. {error}");
        // Perhaps there is room for this file, or there was until now.
        let _ = take.save();
        let kept = take.path();
        let kept = kept.and_then(|path| recovery::look_at(path, core.editor.project()));
        if is_disk {
            text += " Moss keeps it and tries again, so do not close the project before.";
            self.unsaved.push(take);
        } else if let Some(kept) = kept {
            text += KEPT;
            self.interrupted.push(kept);
            core.changed.recording = true;
        }
        core.notice(text);
    }

    fn land(&self, core: &mut Core, take: &NoteTake) -> Result<bool, EditError> {
        #[cfg(test)]
        if self.disk_is_full {
            return Err(EditError::Disk(std::io::ErrorKind::StorageFull.into()));
        }
        take.land(&mut core.editor)
    }

    /// Tries again what the disk has refused, from time to time.
    fn land_unsaved(&mut self, core: &mut Core) {
        let now = core.engine.host_time();
        if self.unsaved.is_empty() || now < self.retry_at {
            return;
        }
        self.retry_at = now + host_time_from_nanos(RETRY_NANOS);
        let unsaved = std::mem::take(&mut self.unsaved);
        for take in unsaved {
            match self.land(core, &take) {
                Ok(_) => {
                    take.remove_file();
                    core.notice("The last recording is in the project now.");
                }
                Err(_) => self.unsaved.push(take),
            }
        }
    }

    /// Puts a file into the project that is in the store, or tells the user why
    /// not, and how to get it back. Returns whether there is something new in the
    /// project.
    fn arrive(&mut self, core: &mut Core, path: &Path, done: Result<Written, MediaError>) -> bool {
        let error = match done {
            Ok(written) => {
                if written.was_unplugged {
                    core.notice(
                        "The input was disconnected. What was recorded until then is in the \
                         project.",
                    );
                } else if written.lost > 0 {
                    let seconds = written.lost as f64 / written.facts.rate;
                    core.notice(format!(
                        "{seconds:.2} seconds of the recording are silent, because the Mac was \
                         too busy. Close other apps or choose a larger buffer."
                    ));
                }
                match take::land(&mut core.editor, &written) {
                    Ok(is_there) => {
                        let place = written.facts.without_place(written.frames);
                        match place.filter(|_| !is_there) {
                            Some(facts) => self.keep_without_place(core, path, &facts),
                            None => take::remove(path),
                        }
                        return is_there;
                    }
                    Err(error) => SessionError::from(error),
                }
            }
            Err(error) => SessionError::from(error),
        };
        let text = format!("The recording could not be put into the project. {error}");
        self.keep(core, path, text);
        false
    }

    /// Nothing was playing, so nobody knows where it belongs.
    fn keep_without_place(&mut self, core: &mut Core, path: &Path, facts: &Facts) {
        let text = "Nothing was playing while this was recorded. Check the output in the settings.";
        // If this fails, it is offered from the start of the song on.
        let _ = take::write_note(path, facts);
        self.keep(core, path, text.into());
    }

    fn keep(&mut self, core: &mut Core, path: &Path, mut text: String) {
        if let Some(kept) = recovery::look_at(path, core.editor.project()) {
            text += KEPT;
            self.interrupted.push(kept);
            core.changed.recording = true;
        }
        core.notice(text);
    }

    /// What the plan must add to the project while recording with the cycle on.
    /// `None` unless it is different from the last time.
    pub fn take_overlay(&mut self) -> Option<Option<Overlay>> {
        self.overlay.take()
    }

    fn update_overlay(&mut self) {
        let (track, new) = match &self.take {
            Some(Running::Notes(take)) => (take.track, take.repeated()),
            _ => (TrackId::from_raw(0), None),
        };
        if new == self.repeated {
            return;
        }
        self.overlay = Some(new.as_ref().map(|(notes, controls)| {
            Overlay {
                track,
                notes: PlanNote::sorted(notes.iter().map(|note| PlanNote {
                    start: note.start,
                    end: note.start + note.length,
                    key: note.key,
                    velocity: f32::from(note.velocity) / 127.0,
                })),
                controls: (controls.iter())
                    .map(|control| PlanControl {
                        tick: control.tick,
                        kind: note_kind(control.kind, control.amount),
                    })
                    .collect(),
            }
        }));
        self.repeated = new;
    }

    pub fn preview(&self) -> Option<&RecordingPreview> {
        self.preview.as_ref()
    }

    fn update_preview(&mut self, core: &mut Core) {
        let heard = core.engine.heard_at(core.engine.host_time());
        let new = match (&self.take, &self.finishing) {
            (Some(Running::Notes(take)), _) => Some(preview_of_notes(core, take)),
            (Some(Running::Audio(take)), _) => {
                Some(preview_of_audio(take, heard.filter(|heard| heard.playing)))
            }
            (None, Some(take)) if !self.is_undone => Some(preview_of_audio(take, None)),
            _ => None,
        };
        // Comparing waveforms would take longer than drawing them.
        core.changed.recording |= new.is_some() || self.preview.is_some();
        self.preview = new;
    }

    // ---- the input ---------------------------------------------------------

    /// The input device, its channel or the delay are different.
    pub fn preferences_changed(
        &mut self,
        core: &mut Core,
        old: &Preferences,
    ) -> Result<(), SessionError> {
        let input = |p: &Preferences| (p.input.clone(), p.input_channel, p.input_is_stereo);
        let is_other = input(old) != input(&core.preferences);
        if let Some(input) = &mut self.input {
            correct(input, &core.preferences);
        }
        if is_other && self.is_recording_audio() {
            return Err(SessionError::say(
                "Stop recording first, and then choose another input.",
            ));
        }
        if is_other && self.needs_input(core) && !core.is_offline && !self.input_is_fed {
            // If it fails, the old one stays.
            self.input = Some(open_input(core)?);
            self.input_problem = None;
        }
        Ok(())
    }

    /// Opens the input for its level only, or closes it unless it is needed.
    pub fn test_input(&mut self, core: &mut Core, on: bool) -> Result<(), SessionError> {
        self.is_testing = on;
        let result = self.fit_input(core);
        self.is_testing &= result.is_ok();
        result
    }

    /// 0 while no input is open.
    pub fn input_level(&self) -> [f32; 2] {
        self.input.as_ref().map_or([0.0; 2], AudioInput::take_level)
    }

    /// Opens the input if somebody needs it, and closes it when nobody does, so
    /// that macOS does not show that the microphone is in use.
    fn fit_input(&mut self, core: &Core) -> Result<(), SessionError> {
        if self.input_is_fed && !core.is_offline {
            return Ok(());
        }
        if !self.needs_input(core) {
            if !core.is_offline {
                self.input = None;
            }
            return Ok(());
        }
        if self.input.as_ref().is_some_and(AudioInput::is_connected) {
            return Ok(());
        }
        self.input = None;
        self.input = Some(open_input(core)?);
        Ok(())
    }

    fn needs_input(&self, core: &Core) -> bool {
        core.mix.armed.is_some() || self.is_testing || self.is_recording_audio()
    }

    /// Also while the last samples are on their way.
    fn is_recording_audio(&self) -> bool {
        matches!(self.take, Some(Running::Audio(_))) || self.is_finishing()
    }

    /// An input that was unplugged is opened again for the next recording.
    fn look_at_input(&mut self, core: &mut Core) {
        let is_lost = self
            .input
            .as_ref()
            .is_some_and(|input| !input.is_connected());
        // The writer says it if something was being recorded.
        if !is_lost || self.is_recording_audio() {
            return;
        }
        self.input = None;
        self.is_testing = false;
        core.changed.devices = true;
    }

    /// For tests: from now on, recordings use an input that the test feeds.
    pub fn use_offline_input(&mut self, core: &mut Core, stereo: bool) -> OfflineInput {
        let (input, feed) =
            (core.engine).open_offline_input(SAMPLE_RATE, stereo, Duration::default());
        self.use_input(core, input);
        self.input_is_fed = true;
        feed
    }

    fn use_input(&mut self, core: &Core, mut input: AudioInput) {
        correct(&mut input, &core.preferences);
        self.input = Some(input);
    }

    // ---- after a crash -------------------------------------------------------

    pub fn interrupted(&self) -> &[InterruptedRecording] {
        &self.interrupted
    }

    /// The project is a copy now. What was interrupted goes with it, and the old one
    /// keeps its own.
    pub fn project_moved(&mut self, core: &Core) {
        let Some(folder) = core.unfinished_folder() else {
            return;
        };
        for recording in &mut self.interrupted {
            // If this fails, the old place is still right.
            if let Ok(path) = recovery::copy(&recording.path, &folder) {
                recording.path = path;
            }
        }
    }

    /// Puts an interrupted recording into the project where it was recorded, on
    /// its track or on a new one.
    pub fn recover(&mut self, core: &mut Core, path: &Path) -> Result<(), SessionError> {
        let place = self.place_of(path)?;
        let failed = |error| SessionError::Io("The recording could not be recovered", error);
        if recovery::has_notes(path) {
            let take = notes::read(path, core.editor.project().bars()).map_err(failed)?;
            self.land(core, &take)?;
            // What cannot be removed is offered after the next start.
            let _ = std::fs::remove_file(path);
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

    pub fn discard(&mut self, _core: &mut Core, path: &Path) -> Result<(), SessionError> {
        let place = self.place_of(path)?;
        recovery::discard(path)
            .map_err(|error| SessionError::Io("The recording could not be put away", error))?;
        self.interrupted.remove(place);
        Ok(())
    }

    fn place_of(&self, path: &Path) -> Result<usize, SessionError> {
        let place = self.interrupted.iter().position(|r| r.path == path);
        place.ok_or_else(|| SessionError::say("This recording is not there any more."))
    }

    /// The project closes. Ends a recording and waits for its file, a second at
    /// most, so that it is in the project.
    pub fn close(&mut self, core: &mut Core) {
        if self.take.is_some() {
            self.stop(core);
        }
        let mut done = None;
        if let Some(take) = &mut self.finishing {
            done = take.wait(LAST_SAMPLES);
            if done.is_none() {
                // This ends all takes with what has arrived.
                self.input = None;
                done = take.wait(LAST_FILE);
            }
        }
        // Without an answer, the file is found when the project is opened again.
        if let Some(done) = done {
            self.complete(core, done);
        }
        for mut take in std::mem::take(&mut self.recovering) {
            if let Some(done) = take.wait(LAST_FILE) {
                self.arrive(core, &take.path, done);
            }
        }
        for mut take in std::mem::take(&mut self.unwanted) {
            if !take.is_put_away() && take.wait(LAST_FILE).is_some() {
                // See `is_put_away`.
                let _ = recovery::discard(&take.path);
            }
        }
        self.retry_at = 0;
        self.land_unsaved(core);
        self.input = None;
        self.played = None;
    }

    /// What the disk has refused until the end, with the names of the tracks. It is
    /// offered after the next start if at least its file could be written.
    pub fn lost(&mut self) -> Vec<String> {
        let mut unsaved = std::mem::take(&mut self.unsaved);
        unsaved.retain_mut(|take| take.save().is_err());
        let names = unsaved.into_iter().map(|take| take.track_name);
        names
            .map(|name| format!("the recording on “{name}”"))
            .collect()
    }
}

/// The track to record on, if that is possible.
fn check_track(core: &Core) -> Result<TrackId, SessionError> {
    let project = core.editor.project();
    if let Some(track) = core.mix.armed {
        return Ok(track);
    }
    let Some(track) = core.mix.selected.and_then(|track| project.track(track)) else {
        return Err(SessionError::say(
            "Select a software instrument track to record notes, or arm an audio track.",
        ));
    };
    let name = &track.name;
    if track.kind == TrackKind::Audio {
        return Err(SessionError::say(format!(
            "Arm “{name}” with its R button first, and then record."
        )));
    }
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
    Ok(track.id)
}

/// A project that is not on disk keeps its recordings with the files that are
/// nowhere else, either.
fn unfinished_folder(core: &Core) -> PathBuf {
    core.unfinished_folder().unwrap_or_else(|| {
        let name = format!("moss-unfinished-{}", std::process::id());
        std::env::temp_dir().join(name)
    })
}

/// Opens the one from the settings. The window has asked for the permission.
fn open_input(core: &Core) -> Result<AudioInput, SessionError> {
    let Preferences {
        input,
        input_channel,
        input_is_stereo,
        ..
    } = &core.preferences;
    let opened = (core.engine).open_input(input.as_deref(), *input_channel, *input_is_stereo);
    let mut input = opened?;
    correct(&mut input, &core.preferences);
    Ok(input)
}

/// The delay of the settings moves recordings later, the correction of the engine
/// moves them earlier.
fn correct(input: &mut AudioInput, preferences: &Preferences) {
    input.set_correction(-f64::from(preferences.recording_delay) / SAMPLE_RATE);
}

fn preview_of_notes(core: &Core, take: &NoteTake) -> RecordingPreview {
    let (start, end) = take.range();
    let bars = core.editor.project().bars();
    // A region that is there already does not become longer at its beginning.
    let start = match take.region(&core.editor) {
        Some(_) => start,
        None => bars.at(start).start,
    };
    RecordingPreview {
        track: take.track,
        start,
        // Equal until it begins.
        end: if end > take.from { end } else { start },
        notes: take.notes(),
        peaks: None,
        first_frame: 0,
        frames: 0,
        pass: take.pass(),
    }
}

/// `heard` is `None` after it was stopped.
fn preview_of_audio(take: &AudioTake, heard: Option<Heard>) -> RecordingPreview {
    let AudioTake { facts, peaks, .. } = take;
    let frames = peaks.as_ref().map_or(0, |peaks| peaks.frames() as u64);
    let last = facts.stretches(frames).pop();
    // Without any sound, no region grows.
    let heard = heard.filter(|_| take.frames() > 0);
    let heard = heard.map(|heard| (heard.tick, heard.pass)).or(facts.until);
    let pass = heard.map_or(0, |(_, pass)| pass.saturating_sub(facts.first_pass));
    let start = match facts.cycle {
        Some((start, _)) if pass > 0 => start,
        _ => facts.from,
    };
    let end = heard.map_or(start, |(tick, _)| (tick.round() as Ticks).max(start));
    let mut preview = RecordingPreview {
        track: facts.track,
        start,
        end,
        notes: Vec::new(),
        peaks: peaks.clone(),
        first_frame: 0,
        frames: 0,
        pass,
    };
    // The file is a moment behind what is heard, also when the cycle jumps.
    if let Some(last) = last.filter(|last| last.pass == pass) {
        let per_tick = facts.bpm.samples_per_tick(facts.rate);
        preview.start = last.start;
        preview.end = end.max(last.start);
        preview.first_frame = last.frame.max(0.0).round() as u64;
        preview.frames = ((preview.end - preview.start) as f64 * per_tick).round() as u64;
    }
    preview
}

#[cfg(test)]
mod tests;
