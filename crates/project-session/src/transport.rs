//! Play, stop, cycle and metronome, with Logic's rules.
//!
//! When listening together, the room decides when it starts. `sharing` then does
//! what the engine would be told here.

use std::time::Instant;

use moss_project_model::{ClipId, MAX_TIME, TICKS_PER_SHOWN_TICK, TakeId, Ticks};

use crate::session::{DISK_FULL, STILL_WRITING};
use crate::state::Core;
use crate::{AgentEdit, Session, SessionError};

pub(crate) type Cycle = Option<(Ticks, Ticks)>;

/// What the control bar shows. The playhead is not in here, because it moves all
/// the time: see [`Session::playhead`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Transport {
    pub playing: bool,
    /// Also during the count-in.
    pub recording: bool,
    /// Stays there while the cycle is off.
    pub cycle: Option<(Ticks, Ticks)>,
    pub cycle_is_on: bool,
    /// Stays there while Autopunch is off.
    pub punch: Option<(Ticks, Ticks)>,
    pub punch_is_on: bool,
    pub metronome: bool,
}

impl Transport {
    /// The range that repeats now.
    pub fn active_cycle(&self) -> Option<(Ticks, Ticks)> {
        self.cycle.filter(|_| self.cycle_is_on)
    }

    /// The range in which to record.
    pub fn active_punch(&self) -> Option<(Ticks, Ticks)> {
        self.punch.filter(|_| self.punch_is_on)
    }
}

impl Core {
    /// Plays from `tick`, on this computer only.
    pub fn play_from(&mut self, tick: Ticks) {
        self.begin_at(tick);
        self.correct_playback(tick);
    }

    pub(crate) fn begin_at(&mut self, tick: Ticks) {
        self.starts += 1;
        self.started_at = tick.clamp(0, MAX_TIME);
    }

    /// Keep playing with the room after drifting away.
    pub fn correct_playback(&mut self, tick: Ticks) {
        self.stop_file();
        self.jumps += 1;
        self.engine.seek(tick);
        self.engine.play();
        self.transport.playing = true;
        self.changed.transport = true;
    }

    pub fn stop_playing(&mut self) {
        self.stop_file();
        self.jumps += 1;
        self.stop_engine();
        self.transport.playing = false;
        self.changed.transport = true;
    }

    pub(crate) fn stop_engine(&mut self) {
        self.stops += 1;
        self.engine.stop();
    }

    /// Moves the playhead, whether it plays or not.
    pub fn seek(&mut self, tick: Ticks) {
        if self.transport.playing {
            self.begin_at(tick);
        }
        self.jumps += 1;
        self.engine.seek(tick);
    }

    /// The cycle of the user, or that of the room while following it.
    pub fn set_cycle(&mut self, cycle: Option<(Ticks, Ticks)>, is_on: bool) {
        let cycle = cycle.filter(|(start, end)| 0 <= *start && start < end);
        self.transport.cycle = cycle;
        self.transport.cycle_is_on = is_on && cycle.is_some();
        self.engine.set_loop(self.transport.active_cycle());
        self.changed.transport = true;
    }

    pub fn restore_own_cycle(&mut self) {
        if let Some((cycle, is_on)) = self.own_cycle.take() {
            self.set_cycle(cycle, is_on);
        }
    }

    /// Call it when a recording begins or ends.
    pub fn update_metronome(&mut self) {
        let recording = self.transport.recording && self.preferences.metronome_while_recording;
        self.engine
            .set_metronome(self.transport.metronome || recording);
    }
}

pub enum Audition {
    Play(Option<Ticks>),
    Stop,
    Seek(Ticks),
    Cycle(Option<(Ticks, Ticks)>),
    Punch((Ticks, Ticks), bool),
    Take(ClipId, TakeId, Option<(Ticks, Ticks)>),
    StopAudition,
}

impl Session {
    pub fn transport(&self) -> &Transport {
        &self.core.transport
    }

    /// The Cycle to remember for this computer, even when the room's Cycle is in use.
    pub fn personal_cycle(&self) -> (Option<(Ticks, Ticks)>, bool) {
        let transport = self.transport();
        self.core
            .own_cycle
            .unwrap_or((transport.cycle, transport.cycle_is_on))
    }

    /// The position that is heard now, in ticks. Negative in a count-in before the
    /// first bar.
    pub fn playhead(&self) -> f64 {
        self.core.engine.playhead()
    }

    /// Local audition never sends room commands or punches out a recording.
    pub fn local_transport(&mut self, command: Audition) -> Result<(), SessionError> {
        if self.transport().recording || self.follow_state().is_following {
            return Err(SessionError::say(
                "Wait for recording or shared playback to end before using local transport.",
            ));
        }
        if matches!(command, Audition::Take(..) | Audition::StopAudition)
            && self.auditioned_take().is_some_and(|a| a.is_held)
        {
            return Err(SessionError::say(
                "Wait for the person to release the speaker button.",
            ));
        }
        if !matches!(command, Audition::Punch(..) | Audition::Take(..)) {
            self.end_audition();
        }
        match command {
            Audition::Play(at) => self.core.play_from(
                at.or_else(|| self.transport().active_cycle().map(|c| c.0))
                    .unwrap_or_else(|| self.playhead().max(0.) as Ticks),
            ),
            Audition::Stop => {
                self.recording.hear(&self.core);
                self.core.stop_playing();
            }
            Audition::Seek(at) => self.core.seek(at),
            Audition::Cycle(range) => self
                .core
                .set_cycle(range.or(self.transport().cycle), range.is_some()),
            Audition::Punch(range, on) => self.set_punch(Some(range), on)?,
            Audition::Take(clip, take, range) => {
                return self.audition_take(clip, take, range, false);
            }
            Audition::StopAudition => {}
        }
        Ok(())
    }

    /// Plays from the playhead, or from the start of the cycle if it is on.
    pub fn play(&mut self) {
        self.end_audition();
        let start = self.core.transport.active_cycle().map(|(start, _)| start);
        let here = self.core.engine.playhead().max(0.0) as Ticks;
        self.play_from(start.unwrap_or(here));
    }

    pub fn play_from(&mut self, tick: Ticks) {
        self.end_audition();
        self.stop_file();
        self.punch_out();
        if !self.sharing.play(&mut self.core, tick) {
            self.core.play_from(tick);
        }
    }

    /// Stops where it is, and ends a recording. Takes a Play back that the room has not answered
    /// yet. If nothing plays, goes back to the start of the cycle or of the project.
    pub fn stop(&mut self) {
        let private = self.core.rest_position().is_some();
        let awaiting_play = self.sharing.has_asked_to_play();
        self.end_audition();
        let preview = self.core.stop_file() || private;
        if preview && !awaiting_play && !self.core.transport.playing {
            return;
        }
        self.stop_sample(None);
        let rewind =
            !self.core.transport.recording && !self.core.transport.playing && !awaiting_play;
        if self.core.transport.recording {
            self.punch_out();
        }
        self.recording.hear(&self.core);
        if rewind {
            self.core.stop_engine();
            let cycle = self.core.transport.active_cycle();
            return self.seek(cycle.map_or(0, |(start, _)| start));
        }
        if !self.sharing.stop(&mut self.core) {
            self.core.stop_playing();
        }
    }

    /// The space bar.
    pub fn play_or_stop(&mut self) {
        let plays = self.core.transport.playing || self.sharing.has_asked_to_play();
        if plays || self.core.rest_position().is_some() {
            self.stop();
        } else {
            self.play();
        }
    }

    /// Moves the playhead, and goes on playing from there. A recording ends before
    /// that, and is kept.
    pub fn seek(&mut self, tick: Ticks) {
        self.end_audition();
        let tick = tick.clamp(0, MAX_TIME);
        self.punch_out();
        if !self.sharing.seek(&mut self.core, tick) {
            self.core.seek(tick);
        }
    }

    /// Sets the range that repeats and switches it on or off. The range stays when
    /// it is off.
    pub fn set_cycle(&mut self, cycle: Option<(Ticks, Ticks)>, is_on: bool) {
        self.end_audition();
        // What was heard until now went by the old one.
        self.recording.hear(&self.core);
        self.core.own_cycle = None;
        self.core.set_cycle(cycle, is_on);
        self.recording.hear(&self.core);
        if self.recording.records_midi_takes() {
            self.recording.update_overlay();
            self.update_plan();
        }
        self.sharing.song_changed(&mut self.core);
    }

    pub fn toggle_cycle(&mut self) {
        let Transport {
            cycle, cycle_is_on, ..
        } = self.core.transport;
        self.set_cycle(cycle, !cycle_is_on);
    }

    /// Sets Autopunch on this computer only. Switching it off keeps the range.
    pub fn set_punch(
        &mut self,
        range: Option<(Ticks, Ticks)>,
        on: bool,
    ) -> Result<(), SessionError> {
        if self.core.transport.recording {
            return Err(SessionError::say(
                "Stop recording first, and then change Autopunch.",
            ));
        }
        if let Some((left, right)) = range {
            if left < 0 || left >= right || right > MAX_TIME {
                return Err(SessionError::say(
                    "Choose a punch range within the project, from left to right.",
                ));
            }
            if right - left < TICKS_PER_SHOWN_TICK {
                return Err(SessionError::say(
                    "Make the punch range at least one tick long.",
                ));
            }
            self.core.transport.punch = range;
        } else if on {
            return Err(SessionError::say(
                "Choose a punch range before turning on Autopunch.",
            ));
        }
        self.core.transport.punch_is_on = on;
        self.core.changed.transport = true;
        Ok(())
    }

    pub fn set_metronome(&mut self, on: bool) {
        self.core.transport.metronome = on;
        self.core.update_metronome();
        self.core.changed.transport = true;
    }

    /// Puts what was played since playback began into the project, as if it had been
    /// recorded. Works also after Stop.
    pub fn capture_midi(&mut self) -> Result<(), SessionError> {
        self.capture_midi_for(None).map(|_| ())
    }

    /// Like [`Self::capture_midi`], with the author of the edit. Returns the regions.
    pub fn capture_midi_for(&mut self, by: Option<AgentEdit>) -> Result<Vec<ClipId>, SessionError> {
        self.recording.hear(&self.core);
        if self.transport().recording {
            return Err(SessionError::say("Recording is on. Press R to end it."));
        }
        self.check_last_recording()?;
        let regions = self.recording.capture_midi(&mut self.core, by)?;
        if self.transport().playing {
            self.plan_capture(&regions);
        }
        Ok(regions)
    }

    fn check_last_recording(&self) -> Result<(), SessionError> {
        if self.recording.is_refused() {
            return Err(SessionError::say(DISK_FULL));
        }
        if self.recording.is_finishing() {
            return Err(SessionError::say(STILL_WRITING));
        }
        Ok(())
    }

    /// The record button, and the key R. Records the armed audio tracks together
    /// with the armed or selected instrument, after the count-in. While something
    /// plays, the recording begins at once. During a recording, it ends that and
    /// goes on playing.
    pub fn record(&mut self) -> Result<(), SessionError> {
        self.end_audition();
        self.stop_file();
        if self.core.transport.recording {
            self.punch_out();
            return Ok(());
        }
        // The plan stands still during a recording, so it must be up to date.
        self.hold_region_gains(Default::default());
        self.core.changed = self.tick();
        self.recording.forget_undone();
        self.check_last_recording()?;
        self.core.editor.check_alternative()?;
        // Recording is for oneself: what others do with the transport must not
        // touch it.
        self.sharing.leave_for_recording(&mut self.core);
        let start = self.core.transport.active_cycle().map(|(start, _)| start);
        let (here, pass) = self.core.engine.playhead_and_pass();
        let here = here.max(0.0) as Ticks;
        let (from, pass) = match self.core.transport.playing {
            true => (here, pass),
            false => (start.unwrap_or(here), 0),
        };
        match self.recording.prepare(&mut self.core, from, pass) {
            Err(error) => {
                self.sharing.come_back(&mut self.core, Instant::now());
                return Err(error);
            }
            // The first block can run before the next tick.
            Ok(true) => self.update_plan(),
            Ok(false) => {}
        }
        self.recording.start(&mut self.core, from);
        if !self.recording.can_audition() {
            self.stop_sample(None);
        }
        Ok(())
    }

    /// Ends a recording without keeping it, and stops.
    pub fn cancel_recording(&mut self) {
        let was_recording = self.core.transport.recording;
        self.end_recording(true);
        if was_recording {
            self.core.stop_playing();
        }
    }

    /// Ends a recording and keeps it, because the playhead goes somewhere else.
    fn punch_out(&mut self) {
        if self.core.transport.recording {
            self.end_recording(false);
        }
    }

    fn end_recording(&mut self, cancel: bool) {
        let needs_plan = self.recording.records_midi_takes() || self.core.mix.punch.is_some();
        self.sounds.end_note_rides(&mut self.core);
        if cancel {
            self.recording.cancel(&mut self.core);
        } else {
            self.recording.stop(&mut self.core);
        }
        self.sharing.recording_ended(&mut self.core);
        if needs_plan {
            self.update_plan();
        }
    }
}
