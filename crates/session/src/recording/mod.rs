//! Part B: what a person plays or sings becomes part of the project.
//!
//! ```text
//! keyboards ──┬──► engine (heard at once)
//!             └──► NoteTake ───────────────────────────────► region of notes
//! inputs ────────► Writer (a thread each) ► file ► store ──► regions of audio
//! ```
//!
//! * `api.rs`: what the window calls.
//! * `keyboards.rs`: MIDI input, for as long as Moss runs.
//! * `notes.rs`: keys and controllers, from being pressed to being a region. Its
//!   `diary.rs` writes them down meanwhile.
//! * `take.rs`: a file from an input, from the first sample to its regions. Each armed
//!   track has one of its own, and all of them get into the project as one step.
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

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::{BitAnd, BitOr};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use moss_engine::{
    AudioInput, EngineError, Heard, LiveInput, NoteKind, OfflineInput, host_time_from_nanos,
};
use moss_model::{
    EditError, InputChannels, NewControl, NewNote, Ticks, TrackId, TrackKind, UndoScope,
};

pub use api::{InterruptedRecording, LiveEvent, PreviousPass, RecordingPreview};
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
    /// The highest levels of the armed tracks, until somebody asks for them.
    levels: RefCell<BTreeMap<TrackId, [f32; 2]>>,
    /// The same for each channel of the input.
    tested: RefCell<Vec<f32>>,

    /// Runs while `transport.recording` is true.
    take: Option<Running>,
    /// The takes of a recording that has been stopped, as long as one of their files
    /// is not complete.
    finishing: Vec<AudioTake>,
    /// The user has undone that recording already.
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

    previews: Vec<RecordingPreview>,
    repeated: Option<Repeated>,
    overlay: Option<Option<Overlay>>,
}

enum Running {
    Notes(Box<NoteTake>),
    /// One for each track, all started at the same time.
    Audio(Vec<AudioTake>),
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
        if let Some(Running::Audio(takes)) = &mut self.take {
            let done = takes.iter_mut().map(AudioTake::look);
            if done.fold(false, BitOr::bitor) {
                self.end_by_itself(core);
            }
        }
        self.listen_for_silence(core);
        self.look_at_finishing(core);
        let mut recovering = std::mem::take(&mut self.recovering);
        for mut take in recovering.extract_if(.., AudioTake::look) {
            self.arrive(core, std::slice::from_mut(&mut take));
        }
        self.recovering = recovering;
        self.unwanted.retain_mut(|take| !take.is_put_away());
        self.land_unsaved(core);
        self.look_at_input(core);
        self.update_overlay();
        self.update_previews(core);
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
        let problem = problem.or_else(|| self.missing_channel(core, &core.mix.armed));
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
        let what = what_to_record(core)?;
        self.hear(core);
        let project = core.editor.project();
        let name = |track| (project.track(track)).map_or(String::new(), |track| track.name.clone());
        let bars = project.bars().clone();
        let is_playing = core.transport.playing;
        let count_in = core.preferences.count_in_bars;
        let heard = core.engine.heard_at(core.engine.host_time());

        let take = match what {
            Target::Audio(tracks) => {
                let heard = heard.filter(|heard| heard.playing && is_playing);
                let facts = (tracks.iter()).map(|track| Facts {
                    track: *track,
                    track_name: name(*track),
                    from,
                    bpm: project.bpm(),
                    cycle: core.transport.active_cycle(),
                    first_pass: heard.map_or(0, |heard| heard.pass),
                    rate: SAMPLE_RATE,
                    segments: Vec::new(),
                    until: None,
                });
                let takes = self.start_audio(core, facts.collect())?;
                core.mix.recorded = tracks;
                core.mix.is_new = true;
                Running::Audio(takes)
            }
            Target::Notes(track) => {
                // The engine counts in the bars of the signature at `from`.
                let bar = bars.at(from).signature.bar_length();
                let beginning = Beginning {
                    track,
                    track_name: name(track),
                    from,
                    starts_at: (!is_playing).then_some(from - Ticks::from(count_in) * bar),
                    heard,
                    grid: core.preferences.input_quantize,
                };
                let mut take = NoteTake::new(beginning, bars, &self.hands);
                // Without its file, a crash would take it along. That is no reason not
                // to record.
                let _ = take.write_to(&unfinished_folder(core));
                core.note_rides = Some(crate::sounds::RecordedRides::new(track));
                Running::Notes(Box::new(take))
            }
        };
        self.take = Some(take);
        self.track_changed(core);
        if !is_playing {
            core.engine.record(from, count_in);
        }
        core.transport.playing = true;
        core.transport.recording = true;
        core.changed.transport = true;
        core.update_metronome();
        self.update_previews(core);
        Ok(())
    }

    fn start_audio(
        &mut self,
        core: &Core,
        mut facts: Vec<Facts>,
    ) -> Result<Vec<AudioTake>, SessionError> {
        self.fit_input(core)?;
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

    /// Ends the recording, but not the playing. Notes are in the project when this
    /// returns; audio follows in one of the next ticks.
    pub fn stop(&mut self, core: &mut Core) {
        self.hear(core);
        let heard = core.engine.heard_at(core.engine.host_time());
        match self.take.take() {
            Some(Running::Notes(mut take)) => {
                take.rides = core.note_rides.take();
                self.arrive_with_notes(core, *take);
            }
            Some(Running::Audio(mut takes)) => {
                for take in &mut takes {
                    take.stop(place_of(heard));
                }
                self.finishing = takes;
            }
            None => {}
        }
        self.after_end(core);
    }

    /// Nothing records any more.
    fn after_end(&mut self, core: &mut Core) {
        core.transport.recording = false;
        core.changed.transport = true;
        core.mix.is_new |= !std::mem::take(&mut core.mix.recorded).is_empty();
        core.update_metronome();
        self.track_changed(core);
        self.update_overlay();
        self.update_previews(core);
    }

    /// The input was unplugged, or the disk is full. Ends the other takes, too.
    fn end_by_itself(&mut self, core: &mut Core) {
        let heard = core.engine.heard_at(core.engine.host_time());
        let Some(Running::Audio(mut takes)) = self.take.take() else {
            return;
        };
        for take in &mut takes {
            if !take.look() && !take.is_unplugged() {
                take.stop(place_of(heard));
            }
        }
        self.finishing = takes;
        self.look_at_finishing(core);
        self.after_end(core);
    }

    /// Ends the recording and throws it away, also one whose file is being
    /// completed. Its file goes to where that of [`discard`](Self::discard) does.
    pub fn cancel(&mut self, core: &mut Core) {
        core.note_rides = None;
        match self.take.take() {
            Some(Running::Audio(takes)) => self.throw_away(takes),
            Some(Running::Notes(mut take)) => {
                let is_there = !take.is_empty() && take.save().is_ok();
                match take.path().filter(|_| is_there) {
                    Some(path) => drop(recovery::discard(path)),
                    None => take.remove_file(),
                }
            }
            None => {}
        }
        let finishing = std::mem::take(&mut self.finishing);
        self.throw_away(finishing);
        self.is_undone = false;
        self.after_end(core);
    }

    fn throw_away(&mut self, takes: Vec<AudioTake>) {
        takes.iter().for_each(AudioTake::throw_away);
        self.unwanted.extend(takes);
    }

    /// Undoes a recording that was stopped, but is not in the project yet: it gets
    /// there, and is undone then. So it can be done again. `false` if there is none.
    pub fn undo(&mut self, core: &mut Core) -> bool {
        // The step before it is meant now. If this one came later, that one could
        // not be done again.
        self.forget_undone();
        self.is_undone = self.is_finishing();
        self.update_previews(core);
        self.is_undone
    }

    /// Takes the last [`undo`](Self::undo) back, as long as that has not happened.
    pub fn redo(&mut self, core: &mut Core) -> bool {
        let was_undone = std::mem::take(&mut self.is_undone);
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

    /// Audio that was stopped is not in the project yet.
    pub fn is_finishing(&self) -> bool {
        !self.finishing.is_empty()
    }

    /// Somebody has asked for an interrupted recording, and its file is on the way.
    pub fn is_recovering(&self) -> bool {
        !self.recovering.is_empty()
    }

    /// Puts the last recording into the project when all its files are complete.
    fn look_at_finishing(&mut self, core: &mut Core) {
        let done = self.finishing.iter_mut().map(AudioTake::look);
        if done.fold(true, BitAnd::bitand) && self.is_finishing() {
            self.complete(core);
        }
    }

    /// All files of the last recording are in the store.
    fn complete(&mut self, core: &mut Core) {
        let mut takes = std::mem::take(&mut self.finishing);
        for take in &takes {
            let has_begun = (take.facts.until).is_some_and(|until| take.facts.has_begun(until));
            if take.is_empty() && has_begun && !take.is_known_to_be_silent {
                core.notice(NO_INPUT);
            }
        }
        let landed = self.arrive(core, &mut takes);
        if std::mem::take(&mut self.is_undone)
            && landed
            && let Err(error) = core.editor.undo(UndoScope::Edits)
        {
            core.notice(SessionError::from(error).to_string());
        }
        self.update_previews(core);
        // The input was kept open for this, also if no track is armed any more.
        self.track_changed(core);
    }

    /// Says it if the input delivers nothing. Some need a moment until they do.
    fn listen_for_silence(&mut self, core: &mut Core) {
        let now = core.engine.host_time();
        let heard = core.engine.heard_at(now).filter(|heard| heard.playing);
        let Some(Running::Audio(takes)) = &mut self.take else {
            return;
        };
        for take in takes {
            if take.is_silent(now)
                && !take.is_known_to_be_silent
                && heard.is_some_and(|heard| take.facts.has_begun((heard.tick, heard.pass)))
            {
                take.is_known_to_be_silent = true;
                core.notice(NO_INPUT);
            }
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
        let (landed, notices) = core.editor.group("Record", |editor| {
            let landed = take.land(editor)?;
            let notices = take
                .rides
                .as_ref()
                .map(|rides| rides.land(editor))
                .unwrap_or_default();
            Ok((landed, notices))
        })?;
        for message in notices {
            core.notice(message);
        }
        Ok(landed)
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

    /// Puts files into the project that are in the store, as one step, or tells the
    /// user why not, and how to get them back. Returns whether there is a step.
    fn arrive(&mut self, core: &mut Core, takes: &mut [AudioTake]) -> bool {
        let mut files = Vec::with_capacity(takes.len());
        for take in takes {
            match take.take_result() {
                Some(Ok(written)) => files.push((&take.path, written)),
                Some(Err(error)) => self.keep_after(core, &take.path, &error.into()),
                None => {}
            }
        }
        if files.iter().any(|(_, written)| written.was_unplugged) {
            core.notice(
                "The input was disconnected. What was recorded until then is in the project.",
            );
        } else {
            let seconds = |written: &Written| written.lost as f64 / written.facts.rate;
            let lost = files.iter().map(|(_, written)| seconds(written));
            let lost = lost.fold(0.0, f64::max);
            if lost > 0.0 {
                core.notice(format!(
                    "{lost:.2} seconds of the recording are silent, because the Mac was too busy. \
                     Close other apps or choose a larger buffer."
                ));
            }
        }

        // Each nested group rolls back its own failed placement. Commit all the
        // successful ones together, even if a track could not be restored.
        let together = core.editor.group("Record", |editor| {
            Ok(files
                .iter()
                .map(|(_, written)| take::land(editor, written))
                .collect::<Vec<_>>())
        });
        let landed = match together {
            Ok(landed) => landed,
            Err(error) => {
                let error = SessionError::from(error);
                for (path, _) in files {
                    self.keep_after(core, path, &error);
                }
                return false;
            }
        };
        let mut recorded = false;
        for ((path, written), landed) in files.into_iter().zip(landed) {
            let is_there = match landed {
                Ok(is_there) => is_there,
                Err(error) => {
                    self.keep_after(core, path, &error.into());
                    continue;
                }
            };
            recorded |= is_there;
            let place = written.facts.without_place(written.frames);
            match place.filter(|_| !is_there) {
                Some(facts) => self.keep_without_place(core, path, &facts),
                None => take::remove(path),
            }
        }
        recorded
    }

    fn keep_after(&mut self, core: &mut Core, path: &Path, error: &SessionError) {
        let text = format!("The recording could not be put into the project. {error}");
        self.keep(core, path, text);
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
                    .filter_map(|control| {
                        Some(PlanControl {
                            tick: control.tick,
                            kind: note_kind(control.kind, control.amount)?,
                        })
                    })
                    .collect(),
            }
        }));
        self.repeated = new;
    }

    pub fn previews(&self) -> &[RecordingPreview] {
        &self.previews
    }

    fn update_previews(&mut self, core: &mut Core) {
        let heard = core.engine.heard_at(core.engine.host_time());
        let heard = heard.filter(|heard| heard.playing);
        let audio = |takes: &[AudioTake], heard| {
            let previews = takes.iter().map(|take| preview_of_audio(take, heard));
            previews.collect()
        };
        let new = match &self.take {
            Some(Running::Notes(take)) => vec![preview_of_notes(core, take)],
            Some(Running::Audio(takes)) => audio(takes, heard),
            None if !self.is_undone => audio(&self.finishing, None),
            None => Vec::new(),
        };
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
            return Err(SessionError::say(
                "Stop recording first, and then choose another input.",
            ));
        }
        Ok(())
    }

    /// The input device, its channel or the delay are different.
    pub fn preferences_changed(
        &mut self,
        core: &mut Core,
        old: &Preferences,
    ) -> Result<(), SessionError> {
        if old.input != core.preferences.input
            && self.needs_input(core)
            && !core.is_offline
            && !self.input_is_fed
        {
            let input = open_input(core)?;
            self.use_input(core, input);
            self.input_problem = None;
        } else if let Some(input) = &mut self.input {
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
        Ok(())
    }

    /// Opens the input for its level only, or closes it unless it is needed.
    pub fn test_input(&mut self, core: &mut Core, on: bool) -> Result<(), SessionError> {
        self.is_testing = on;
        let result = self.fit_input(core);
        self.is_testing &= result.is_ok();
        result
    }

    pub fn input_channels(&self, core: &Core) -> u16 {
        if let Some(input) = &self.input {
            return input.info().channels;
        }
        if self.input_is_fed || core.is_offline {
            return 0;
        }
        let wanted = core.preferences.input.as_ref();
        let devices = moss_engine::input_devices();
        let found = devices.iter().find(|device| match wanted {
            Some(id) => device.id == *id,
            None => device.is_default,
        });
        found.map_or(0, |device| device.channels)
    }

    /// The highest level of each channel of the input since the last call. Empty while
    /// none is open.
    pub fn input_levels(&self) -> Vec<f32> {
        let mut tested = self.tested.borrow_mut();
        let silence = vec![0.0; tested.len()];
        std::mem::replace(&mut tested, silence)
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
        let inputs = match available {
            1 => "only one input".to_owned(),
            _ => format!("only {available} inputs"),
        };
        Some(SessionError::Say(format!(
            "“{name}” records from input {number}, and the device has {inputs}. Choose another \
             input in its channel strip."
        )))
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
        !core.mix.armed.is_empty() || self.is_testing || self.is_recording_audio()
    }

    /// Also while the last samples are on their way.
    fn is_recording_audio(&self) -> bool {
        matches!(self.take, Some(Running::Audio(_))) || self.is_finishing()
    }

    /// An input that was unplugged is opened again for the next recording.
    fn look_at_input(&mut self, core: &mut Core) {
        self.measure_input(core);
        let is_lost = self
            .input
            .as_ref()
            .is_some_and(|input| !input.is_connected());
        // The writer says it if something was being recorded.
        if !is_lost || self.is_recording_audio() {
            return;
        }
        if self.is_testing || !core.mix.armed.is_empty() {
            core.notice(
                "The input was disconnected. Reconnect it or choose another input in the settings.",
            );
        }
        self.clear_levels();
        self.input = None;
        self.is_testing = false;
        core.changed.devices = true;
    }

    /// For tests: from now on, recordings use an input that the test feeds.
    pub fn use_offline_input(&mut self, core: &mut Core, channels: u16) -> OfflineInput {
        let (input, feed) =
            (core.engine).open_offline_input(SAMPLE_RATE, channels, Duration::default());
        self.use_input(core, input);
        core.changed.devices = true;
        self.input_is_fed = true;
        feed
    }

    fn clear_levels(&mut self) {
        self.levels.get_mut().clear();
        self.tested.get_mut().clear();
    }

    fn use_input(&mut self, core: &Core, mut input: AudioInput) {
        self.clear_levels();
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
        let until = |time| Instant::now() + time;
        let wait = |takes: &mut Vec<AudioTake>, end| {
            let done = takes.iter_mut().map(|take| take.wait(end));
            done.fold(true, BitAnd::bitand)
        };
        if !wait(&mut self.finishing, until(LAST_SAMPLES)) {
            // This ends all takes with what has arrived.
            self.input = None;
            wait(&mut self.finishing, until(LAST_FILE));
        }
        if self.is_finishing() {
            // A file that is not complete is found when the project is opened again.
            self.complete(core);
        }
        let mut recovering = std::mem::take(&mut self.recovering);
        wait(&mut recovering, until(LAST_FILE));
        for take in &mut recovering {
            self.arrive(core, std::slice::from_mut(take));
        }
        let mut unwanted = std::mem::take(&mut self.unwanted);
        unwanted.retain_mut(|take| !take.is_put_away());
        wait(&mut unwanted, until(LAST_FILE));
        for take in &mut unwanted {
            take.is_put_away();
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

enum Target {
    Audio(BTreeSet<TrackId>),
    Notes(TrackId),
}

/// The tracks to record on, if that is possible.
fn what_to_record(core: &Core) -> Result<Target, SessionError> {
    let project = core.editor.project();
    if !core.mix.armed.is_empty() {
        return Ok(Target::Audio(core.mix.armed.clone()));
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
    Ok(Target::Notes(track.id))
}

/// A position for [`AudioTake::stop`].
fn place_of(heard: Option<Heard>) -> Option<(f64, u32)> {
    heard.filter(|h| h.playing).map(|h| (h.tick, h.pass))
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
    let mut input = (core.engine).open_input(core.preferences.input.as_deref())?;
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
        previous: None,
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
        previous: None,
    };
    let per_tick = facts.bpm.samples_per_tick(facts.rate);
    stretches.retain(|stretch| stretch.pass + 1 == pass);
    preview.previous = stretches.pop().map(|stretch| {
        // Also what is not in the file yet.
        let end = facts.cycle.map_or(stretch.end, |(_, end)| end);
        PreviousPass {
            start: stretch.start,
            end,
            first_frame: stretch.frame.max(0.0).round() as u64,
            frames: ((end - stretch.start) as f64 * per_tick).round() as u64,
        }
    });
    // The file is a moment behind what is heard, also when the cycle jumps.
    if let Some(last) = last.filter(|last| last.pass == pass) {
        preview.start = last.start;
        preview.end = end.max(last.start);
        preview.first_frame = last.frame.max(0.0).round() as u64;
        preview.frames = ((preview.end - preview.start) as f64 * per_tick).round() as u64;
    }
    preview
}

#[cfg(test)]
mod tests;
