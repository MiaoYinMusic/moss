//! Play, stop, cycle and metronome, with Logic's rules.
//!
//! When listening together, the room decides when it starts. `sharing` then does
//! what the engine would be told here.

use moss_project_model::{ClipId, TakeId, Ticks};

use crate::session::{DISK_FULL, STILL_WRITING};
use crate::state::Core;
use crate::{AgentEdit, Session, SessionError};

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
    pub metronome: bool,
}

impl Transport {
    /// The range that repeats now.
    pub fn active_cycle(&self) -> Option<(Ticks, Ticks)> {
        self.cycle.filter(|_| self.cycle_is_on)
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
        self.started_at = tick.clamp(0, moss_project_model::MAX_TIME);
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
        self.engine.stop();
        self.transport.playing = false;
        self.changed.transport = true;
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
    Take(ClipId, TakeId, Option<(Ticks, Ticks)>),
    StopAudition,
}

impl Session {
    pub fn transport(&self) -> &Transport {
        &self.core.transport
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
        self.end_audition();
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

    /// Stops where it is, and ends a recording. If nothing plays, goes back to the
    /// start of the cycle or of the project.
    pub fn stop(&mut self) {
        let private = self.core.rest_position().is_some();
        self.end_audition();
        if self.core.stop_file() || private {
            return;
        }
        self.stop_sample(None);
        if self.core.transport.recording {
            self.punch_out();
        } else if !self.core.transport.playing {
            self.recording.hear(&self.core);
            self.recording.release_keys();
            self.core.engine.stop();
            let cycle = self.core.transport.active_cycle();
            return self.seek(cycle.map_or(0, |(start, _)| start));
        }
        self.recording.hear(&self.core);
        if !self.sharing.stop(&mut self.core) {
            self.core.stop_playing();
        }
    }

    /// The space bar.
    pub fn play_or_stop(&mut self) {
        if self.core.transport.playing || self.core.rest_position().is_some() {
            self.stop();
        } else {
            self.play();
        }
    }

    /// Moves the playhead, and goes on playing from there. A recording ends before
    /// that, and is kept.
    pub fn seek(&mut self, tick: Ticks) {
        self.end_audition();
        let tick = tick.clamp(0, moss_project_model::MAX_TIME);
        self.punch_out();
        if !self.sharing.seek(&mut self.core, tick) {
            self.core.seek(tick);
        }
    }

    /// Sets the range that repeats and switches it on or off. The range stays when
    /// it is off.
    pub fn set_cycle(&mut self, cycle: Option<(Ticks, Ticks)>, is_on: bool) {
        self.end_audition();
        self.core.set_cycle(cycle, is_on);
        if self.recording.records_midi_takes() {
            self.recording.hear(&self.core);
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
        // Recording is for oneself: what others do with the transport must not
        // touch it.
        self.sharing.leave_for_recording(&mut self.core);
        let start = self.core.transport.active_cycle().map(|(start, _)| start);
        let here = self.core.engine.playhead().max(0.0) as Ticks;
        let from = match self.core.transport.playing {
            true => here,
            false => start.unwrap_or(here),
        };
        match self.recording.prepare(&mut self.core, from) {
            Err(error) => {
                self.sharing.come_back(&mut self.core);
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
        let takes = self.recording.records_midi_takes();
        self.sounds.end_note_rides(&mut self.core);
        if cancel {
            self.recording.cancel(&mut self.core);
        } else {
            self.recording.stop(&mut self.core);
        }
        if takes {
            self.update_plan();
        }
    }
}
