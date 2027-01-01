//! Listening together. The server passes on one command at a time: what is played,
//! from which beat, and since when. Every computer works out from that and from the
//! clock of the server where it has to be, and plays by itself.
//!
//! ```text
//!  play ──► command, at least 0.3 s ahead ──► server ──► everybody, also me ──► start
//! ```

use std::time::{Duration, Instant};

use moss_project_model::{
    ChangeId, MAX_TIME, PersonId, Project, TICKS_PER_QUARTER, TempoMap, Ticks,
};
use moss_sharing::{Client, PlaybackCommand as Command};

use super::presence::People;
use crate::SAMPLE_RATE;
use crate::state::Core;
use crate::transport::Cycle;

/// Time for a command to reach everybody, in microseconds.
const AHEAD: i64 = 300_000;
/// Half of the time between two ticks of the session.
const NOW: i64 = 5_000;
/// Allow a slightly late start so nobody misses the first note.
const LIMIT: f64 = 30_000.0;
/// Two listeners can drift in opposite directions. Keep each within 10 ms.
const DRIFT: f64 = 10_000.0;
/// With more than this, people talk about different places. That cannot wait for a
/// good moment.
const FAR: f64 = 250_000.0;
/// A gap has to last so long. One measurement can be wrong.
const PATIENCE: Duration = Duration::from_millis(200);
/// Where somebody plays is known so late at most: they tell it every 0.25 s, and then it is on
/// its way to the server and here.
const TOLD: f64 = 2_000_000.0;
/// Minimum wait for a Play echo before starting alone.
const NO_ANSWER: Duration = Duration::from_secs(1);
/// Who returns with another tempo, or does not play yet, waits so long for those who play to tell
/// it to the room. They do that after 1.5 s, and it is on its way for up to two.
const NOBODY_TELLS: Duration = Duration::from_secs(5);

fn lead_time(client: &Client) -> i64 {
    if !client.is_remote() {
        return AHEAD;
    }
    // Leave some time for a listener with a longer route than the leader.
    (2 * client.answer_time_us() + 100_000).clamp(400_000, 2_000_000)
}

/// Who records is out of the room until the recording ends. See [`super::Sharing::come_back`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum AfterRecording {
    #[default]
    StaysOut,
    ComesBack,
    /// Was out before, and somebody has pressed Play Together meanwhile.
    BroughtInBy(PersonId),
}

#[derive(Default)]
pub(super) struct SharedPlayback {
    is_following: bool,
    pub after_recording: AfterRecording,
    /// Listeners may still be reconnecting. This run can join their Play or wait at Stop.
    pub keep_playback_private: bool,
    /// The last one, also if nobody follows it here.
    pub command: Option<Command>,
    /// A replacement Play received before the clock on a new connection.
    waiting_for_clock: Option<Command>,
    /// This computer does what the command says.
    is_in_step: bool,
    start: Option<Start>,
    /// Only the latest command matters. The server can drop earlier echoes.
    pending: Option<Pending>,
    /// An echo of a cancelled Play can still arrive after Stop times out.
    cancelled_play: Option<i64>,
    /// Since when the position or the tempo here is another one.
    wrong_since: Option<Instant>,
    /// The tempo that somebody else has set. They tell the room about it.
    tempo_of_others: Option<TempoMap>,
    playing_tempo: Option<TempoMap>,
    needs_anchor: bool,
    /// I have yet to catch up with the room or bring my playback in. See [`Self::decide`].
    is_undecided: bool,
    /// The others do not have the tempo of this computer yet, because this edit still waits for
    /// the disk here.
    pub waits_for: Option<ChangeId>,
    /// A listener waiting at rest gets one notice until the wait ends.
    has_told_disk_wait: bool,
}

struct Pending {
    server_time_us: i64,
    until: Instant,
    /// Somebody here has pressed Play or jumped, and wants to begin there.
    play: Option<Ticks>,
}

/// Playing begins at `tick` when the clock of the server is at `at`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Start {
    tick: Ticks,
    at: i64,
    /// Plays already, and has drifted away.
    is_correction: bool,
    /// Plays already, and goes on where it is if this does not come.
    plays_on: bool,
    /// The others have begun long ago, and nobody goes back to that place.
    is_late: bool,
}

impl SharedPlayback {
    pub fn is_following(&self) -> bool {
        self.is_following
    }

    /// Whether Play or a jump is on its way to the room, or comes from there in a moment.
    pub fn begins(&self) -> bool {
        self.asked().is_some() || self.start.is_some_and(|start| !start.is_correction)
    }

    /// Where I want to play, if the server has not answered to that yet.
    pub fn asked(&self) -> Option<Ticks> {
        self.pending.as_ref().and_then(|pending| pending.play)
    }

    /// The room plays, and this computer does not do that.
    pub fn plays_without_me(&self) -> bool {
        self.command.is_some_and(|it| it.playing) && !self.is_in_step
    }

    /// Whether somebody plays in the room. The command stays on the server when everybody
    /// who played is gone. Whether somebody plays is only known a moment after it.
    /// A recent Play usually arrives ahead of the first playing report. If a status is
    /// missing, wait for evidence that somebody plays, unless I pressed Play myself.
    pub fn plays(&self, client: &Client, people: &People, others: bool) -> bool {
        self.command.is_some_and(|it| {
            let age = client.server_time_us().saturating_sub(it.server_time_us);
            it.playing
                && (others
                    || age < 1_000_000 && (self.asked().is_some() || !people.has_unknown_status()))
        })
    }

    /// Whether somebody who says that they are at `tick` does what the last command says. If they
    /// have pressed Play without a line, they do not.
    pub fn leads_to(&self, core: &Core, client: &Client, tick: f64) -> bool {
        let (now, tempo) = (client.server_time_us(), core.editor.project().tempo());
        self.command
            .is_some_and(|it| ahead(&it, tick, now, tempo).abs() <= TOLD)
    }

    /// Who has given the last command.
    pub fn leader(&self) -> Option<PersonId> {
        let command = self.waiting_for_clock.or(self.command)?;
        Some(PersonId::from_bytes(command.controller))
    }

    /// Enters or leaves the room. `others` is whether somebody else plays there, and `None`
    /// until the server has said so.
    pub fn follow(
        &mut self,
        core: &mut Core,
        client: Option<&Client>,
        people: &People,
        others: Option<bool>,
        on: bool,
    ) {
        if !on {
            if self.is_following {
                if let Some(client) = client {
                    client.set_in_room(false);
                }
                self.leave(core);
            }
            core.restore_own_cycle();
            return;
        }
        if self.is_following || core.transport.recording {
            return;
        }
        core.changed.sharing = true;
        (self.is_following, self.is_undecided) = (true, true);
        let Some(client) = client else { return };
        if let Some(others) = others {
            self.decide(core, client, people, others);
        }
        client.set_in_room(self.needs_priority());
    }

    /// If somebody plays in the room, so does this computer now; otherwise what I play goes
    /// there. Until the server has said who is there and what time it is, this has to wait. If
    /// nobody plays, it goes on waiting: their lines may have broken, too, and they come back. So
    /// does what I play while the others do not have its tempo yet. With another tempo than the
    /// room, I wait for those who play there. If they have returned like me, nobody would say it.
    pub fn decide(&mut self, core: &mut Core, client: &Client, people: &People, others: bool) {
        if !self.is_undecided || self.waiting_for_clock.is_some() {
            return;
        }
        if self.plays(client, people, others) {
            if self.start.is_none_or(|start| !start.plays_on) {
                self.obey(core, client.server_time_us(), None);
            }
            let catches_up = self.start.is_some_and(|start| start.plays_on);
            if !self.is_undecided || catches_up || self.waits_for.is_some() {
                self.wrong_since = None;
                return;
            }
            if self.wrong_since.get_or_insert_with(Instant::now).elapsed() <= NOBODY_TELLS {
                return;
            }
        } else if !core.transport.playing
            || self.waits_for.is_some()
            || self.command.is_some_and(|it| it.playing) && people.has_unknown_status()
        {
            return;
        }
        // Until the answer comes, the last command says nothing about this place.
        self.is_in_step = false;
        self.go_on(core, client);
    }

    fn needs_priority(&self) -> bool {
        self.pending.is_some()
            || (self.is_in_step && self.command.is_some_and(|command| command.playing))
    }

    /// Enters the room, but does nothing until somebody gives the next command.
    pub fn wait(&mut self, core: &mut Core) {
        self.is_following = true;
        core.changed.sharing = true;
    }

    /// Plays on alone. The cycle stays as it is on the screen, because a recording
    /// that begins now uses it.
    pub fn leave(&mut self, core: &mut Core) {
        let start = self.start.filter(|start| !start.plays_on);
        let start = start.map(|start| start.tick);
        if let Some(tick) = start.or(self.asked()) {
            core.play_from(tick);
        }
        if self.is_following {
            core.changed.sharing = true;
        }
        *self = Self {
            command: self.command,
            tempo_of_others: self.tempo_of_others.clone(),
            // The edit goes on waiting.
            waits_for: self.waits_for,
            ..Self::default()
        };
    }

    // ---- what I do ----------------------------------------------------------

    /// These return `false` if this computer has to do it alone.
    pub fn play(&mut self, core: &Core, client: Option<&Client>, from: Ticks) -> bool {
        self.tell(core, client, true, from)
    }

    pub fn stop(&mut self, core: &mut Core, client: Option<&Client>) -> bool {
        if let Some(pending) = &self.pending
            && pending.play.is_some()
        {
            self.cancelled_play = Some(pending.server_time_us);
        }
        let here = core.engine.playhead().max(0.0).round() as Ticks;
        let is_told = self.tell(core, client, false, here);
        if is_told {
            // There is no reason to wait.
            self.start = None;
            core.stop_playing();
        } else if self.asked().is_some() {
            // Without an answer, this computer would begin alone in a moment.
            self.pending = None;
        }
        is_told
    }

    pub fn seek(
        &mut self,
        core: &mut Core,
        client: Option<&Client>,
        people: &People,
        tick: Ticks,
    ) -> bool {
        let playing = core.transport.playing;
        // Keep the jump here while the room may still be playing. A pending Play of mine can
        // still start everybody, so the jump has to follow it.
        if !playing
            && self.plays_without_me()
            && self.pending.is_none()
            && client
                .filter(|client| client.knows_time())
                .is_none_or(|client| {
                    let others = people.may_be_playing(core.editor.alternative(), Instant::now());
                    self.plays(client, people, others)
                })
        {
            return false;
        }
        let is_told = self.tell(core, client, playing, tick);
        if is_told && !playing {
            core.seek(tick);
        }
        is_told
    }

    fn tell(&mut self, core: &Core, client: Option<&Client>, playing: bool, tick: Ticks) -> bool {
        self.waiting_for_clock = None;
        self.is_undecided = false;
        let client = client.filter(|_| self.is_following && !core.transport.recording);
        if let Some(client) = client {
            let wait = if playing { lead_time(client) } else { 0 };
            let at = client.server_time_us().saturating_add(wait);
            if client.set_room(command(core, playing, tick, at)).is_ok() {
                let timeout = if playing {
                    NO_ANSWER.max(Duration::from_micros(wait as u64) + Duration::from_millis(100))
                } else {
                    2 * NO_ANSWER
                };
                self.pending = Some(Pending {
                    server_time_us: at,
                    until: Instant::now() + timeout,
                    play: playing.then_some(tick),
                });
                return true;
            }
        }
        (self.start, self.is_in_step) = (None, false);
        false
    }

    /// The tempo or the cycle are different. Whoever has changed them tells the room.
    /// Otherwise everybody would count on from the old start with the new tempo.
    pub fn song_changed(&mut self, core: &mut Core, client: Option<&Client>) {
        let Some(command) = self.command.filter(|_| self.is_in_step) else {
            return;
        };
        let tempo = core.editor.project().tempo();
        let has_tempo = self.playing_tempo.as_ref() == Some(tempo)
            || self.tempo_of_others.as_ref() == Some(tempo);
        let has_cycle = core.transport.active_cycle() == cycle_of(&command);
        if has_tempo && has_cycle || self.is_undecided || self.waiting_for_clock.is_some() {
            return;
        }
        match client {
            Some(client) if self.waits_for.is_none() => self.go_on(core, client),
            // Nobody can be told, and whoever plays there must not be taken away later.
            None if core.transport.playing => {
                self.is_undecided = true;
                self.start = self.start.filter(|start| !start.plays_on);
            }
            _ => {}
        }
    }

    /// Changes of others have arrived, and with them this tempo.
    pub fn others_have_set(&mut self, old: &TempoMap, tempo: TempoMap, now: Option<i64>) {
        // A change ahead of us is harmless. An edit behind us can move
        // the room clock even when the command's opening BPM still fits.
        // If it has not fitted before, whoever gave the command had this tempo already.
        if let (Some(command), Some(now)) = (self.command, now)
            && self.is_in_step
            && command.playing
            && now > command.server_time_us
            && has_tempo(&command, old)
            && ahead(&command, position(&command, now, old), now, &tempo).abs() > NOW as f64
        {
            self.needs_anchor = true;
        }
        self.tempo_of_others = Some(tempo);
    }

    /// Makes what this computer does the command of the room, without a jump here.
    fn go_on(&mut self, core: &Core, client: &Client) {
        if let Some(tick) = self.asked() {
            // It does not play there yet.
            self.tell(core, Some(client), true, tick);
            return;
        }
        let playing = core.transport.playing;
        let here = core.shared_playhead().max(0.0);
        let (lead, tempo) = (lead_time(client), core.editor.project().tempo());
        let tick = match (self.start, &self.command) {
            (Some(start), Some(room)) if start.is_late && !start.plays_on => {
                position(room, client.server_time_us().saturating_add(lead), tempo).round() as Ticks
            }
            (Some(start), _) if !start.plays_on => start.tick,
            _ if playing => {
                let now = command(core, true, here as Ticks, 0);
                position(&now, lead, tempo).round() as Ticks
            }
            _ => here.round() as Ticks,
        };
        self.tell(core, Some(client), playing, tick);
        if let Some(pending) = &mut self.pending {
            // Nobody has pressed Play. Until the answer comes, the song goes on from there.
            pending.play = None;
        }
    }

    // ---- what the room does -------------------------------------------------

    pub fn play_to_restore(&self, core: &Core) -> Option<Command> {
        self.command.filter(|command| {
            self.is_in_step
                && !self.is_undecided
                && self.pending.is_none()
                && self.waiting_for_clock.is_none()
                && core.transport.playing
                && command.playing
        })
    }

    /// The last command, however old, which the server repeats to whoever connects before it says
    /// who is there. Nobody starts for it before [`Self::decide`].
    pub fn handle_repeated(&mut self, core: &mut Core, client: &Client, command: Command) {
        if self.is_cancelled_play(core, &command) {
            return;
        }
        let has_to_wait = match core.transport.playing {
            // Who has been in the room before goes where it has gone meanwhile.
            true => self.is_undecided && !self.is_in_step,
            false => self.is_following && command.playing,
        };
        if self.command == Some(command) || !has_to_wait {
            return self.handle(core, client, command);
        }
        (self.command, self.is_in_step) = (Some(command), false);
        // What I have pressed meanwhile is newer, until the server answers to it.
        let is_answer = |it: &Pending| it.server_time_us == command.server_time_us;
        self.is_undecided |= self.pending.as_ref().is_none_or(is_answer);
        core.restore_own_cycle();
        core.changed.sharing = true;
    }

    /// A command from the server, also each of mine.
    pub fn handle(&mut self, core: &mut Core, client: &Client, command: Command) {
        // After an interruption, the server repeats the last one. Meanwhile I may
        // have stopped, for example.
        if self.command == Some(command) || self.is_cancelled_play(core, &command) {
            return;
        }
        if command.playing
            && self.is_in_step
            && self.is_following
            && core.transport.playing
            && !core.transport.recording
            && self.pending.is_none()
            && !client.knows_time()
        {
            self.waiting_for_clock = Some(command);
            core.changed.sharing = true;
            return;
        }
        self.waiting_for_clock = None;
        let is_mine = PersonId::from_bytes(command.controller) == core.editor.me();
        let old = self.command.replace(command).filter(|_| self.is_in_step);
        core.changed.sharing = true;
        if is_mine
            && self
                .pending
                .as_ref()
                .is_some_and(|p| p.server_time_us != command.server_time_us)
        {
            // An earlier echo may still be on its way when I press Stop.
            return;
        }
        if self.is_following && !core.transport.recording {
            self.obey(core, client.server_time_us(), old);
        }
    }

    fn is_cancelled_play(&self, core: &Core, command: &Command) -> bool {
        command.playing
            && self.cancelled_play == Some(command.server_time_us)
            && PersonId::from_bytes(command.controller) == core.editor.me()
    }

    /// `old` is the command that was followed until now.
    fn obey(&mut self, core: &mut Core, now: i64, old: Option<Command>) {
        let Some(command) = self.command else { return };
        let is_returning = self.is_undecided && core.transport.playing && command.playing;
        if is_returning && !has_tempo(&command, core.editor.project().tempo()) {
            // Only those already following this playback can tell the room where it is.
            self.start = self.start.filter(|start| !start.plays_on);
            self.is_in_step = false;
            return;
        }
        // It is the answer to what I have sent, or comes instead of it.
        self.pending = None;
        (self.needs_anchor, self.is_undecided) = (false, false);
        self.playing_tempo = Some(core.editor.project().tempo().clone());
        (self.is_in_step, self.wrong_since) = (true, None);
        let cycle = cycle_of(&command);
        if core.transport.active_cycle() != cycle {
            // The range stays in the ruler if it is only switched off.
            let range = core.transport.cycle;
            core.own_cycle
                .get_or_insert((range, core.transport.cycle_is_on));
            core.set_cycle(cycle.or(range), cycle.is_some());
        }
        if !command.playing {
            self.start = None;
            self.has_told_disk_wait = false;
            if core.transport.playing || core.playing_from_rest() {
                core.stop_playing();
            }
            core.seek(ticks(command.beat));
            return;
        }
        let start = self.start.take();
        let plays = core.transport.playing && start.is_none_or(|start| start.plays_on);
        let here = core.engine.playhead();
        let tempo = core.editor.project().tempo();
        let is_near = ahead(&command, here, now, tempo).abs() <= LIMIT;
        if plays && is_near && has_tempo(&command, tempo) {
            return;
        }
        // Whoever is near, but does not have the tempo of the command yet, moves away until it comes.
        let is_correction = plays
            && (is_near
                || old.is_some_and(|old| {
                    let here = (here, tempo.bpm_at(here).get());
                    goes_on(&old, &command, here, now)
                }));
        let is_late = now.saturating_sub(command.server_time_us) as f64 > LIMIT;
        self.is_undecided = is_returning && plays;
        self.start = Some(Start {
            tick: match is_late {
                true => position(&command, now, tempo).round() as Ticks,
                false => ticks(command.beat),
            },
            at: command.server_time_us,
            is_correction,
            plays_on: self.is_undecided || is_correction || plays && is_late,
            is_late,
        });
        core.stop_file();
        core.transport.playing = true;
        core.changed.transport = true;
    }

    /// In every tick, also without a connection: the clock goes on, and nobody has
    /// pressed stop. Report a shared start even if this tick plays it already.
    pub fn tick(&mut self, core: &mut Core, client: Option<&Client>, can_tell_tempo: bool) -> bool {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| Instant::now() >= p.until)
        {
            self.connection_lost(core);
        }
        let Some(client) = client else {
            self.has_told_disk_wait = false;
            if let Some(start) = self.start.take().filter(|start| !start.plays_on) {
                core.play_from(start.tick);
            }
            return false;
        };
        if let Some(command) = self.waiting_for_clock {
            if !client.knows_time() {
                return false;
            }
            self.handle(core, client, command);
        }
        // Also covers leaving to record, waiting and a replacement client.
        client.set_in_room(self.needs_priority());
        let starts = self.start.is_some_and(|start| !start.is_correction);
        self.tick_at(
            core,
            client.server_time_us(),
            can_tell_tempo.then_some(client),
        );
        starts
    }

    fn tick_at(&mut self, core: &mut Core, now: i64, tempo_client: Option<&Client>) {
        // After Stop, correcting against the old Play would start us again. Wait for the
        // answer, also if I have pressed Play since.
        if self.pending.is_some() && !core.transport.playing {
            return;
        }
        let Some(command) = self.command.filter(|it| self.is_in_step && it.playing) else {
            self.has_told_disk_wait = false;
            return;
        };
        let heard = now + lead(core);
        let has_tempo = !self.needs_anchor && has_tempo(&command, core.editor.project().tempo());
        let disk_wait = !has_tempo
            && self.waits_for.is_some()
            && self
                .start
                .is_some_and(|start| !start.plays_on && heard >= start.at - NOW)
            && !core.editor.is_written();
        if disk_wait && !self.has_told_disk_wait {
            core.notice(
                "Play Together is waiting to share the tempo change. Check that the disk is \
                 connected and has free space.",
            );
        }
        self.has_told_disk_wait = disk_wait;
        let tempo = core.editor.project().tempo();
        if let Some(start) = self.start
            && has_tempo
        {
            if heard < start.at - NOW {
                // The room has set the time of its own commands. Only the wait for a good moment
                // can end early.
                if start.is_correction && start.at != command.server_time_us {
                    self.catch_up_early(core, &command, now);
                }
                return;
            }
            self.start = None;
            if start.plays_on {
                self.is_undecided = false;
            }
            let here = core.engine.playhead();
            if start.is_correction && ahead(&command, here, now, tempo).abs() <= DRIFT {
                return;
            }
            // A late correction must catch up, or it can leave a permanent gap.
            // Keep the longer grace period for the first note of a song.
            let grace = if start.is_correction {
                NOW as f64
            } else {
                LIMIT
            };
            let is_late = (heard - start.at) as f64 > grace;
            let tick = match is_late {
                true => position(&command, heard, core.editor.project().tempo()).round() as Ticks,
                false => start.tick,
            };
            if start.is_correction {
                core.correct_playback(tick);
            } else {
                core.play_from(tick);
            }
            return;
        }
        if self.waits_for.is_some() || self.is_undecided {
            // The room goes on in the old tempo. It comes here when the others have the new one, or
            // this computer goes there when the line is back.
            self.wrong_since = None;
            return;
        }
        let error = ahead(
            &command,
            core.engine.playhead(),
            now,
            core.editor.project().tempo(),
        )
        .abs();
        if has_tempo && error <= DRIFT {
            self.wrong_since = None;
            return;
        }
        let since = self.wrong_since.get_or_insert_with(Instant::now).elapsed();
        if !has_tempo {
            // Somebody who is not in the room has changed it. The leader has to say
            // so, or if there is none any more, anybody.
            let is_mine = self.leader() == Some(core.editor.me());
            // Whoever comes late and does not play yet knows the place least.
            let waits_at_rest = self.start.is_some_and(|it| it.is_late && !it.plays_on);
            let patience = match is_mine {
                _ if waits_at_rest => NOBODY_TELLS,
                true => Duration::from_millis(500),
                false => Duration::from_millis(1_500),
            };
            // Far from the server, its answer to that takes longer.
            if let Some(client) = tempo_client
                && self.pending.is_none()
                && since > patience
            {
                self.wrong_since = None;
                self.go_on(core, client);
            }
        } else if since > PATIENCE {
            if error > FAR {
                core.correct_playback(
                    position(&command, heard, core.editor.project().tempo()).round() as Ticks,
                );
            } else {
                self.start = Some(next_seam(&command, core.editor.project(), now));
            }
            // The wait for a bar line is not the patience with the leader.
            self.wrong_since = None;
        }
    }

    /// A small gap waits for a moment where the correction is not heard, which can take a whole
    /// cycle. Meanwhile the sound device can fall far behind, and that cannot wait.
    fn catch_up_early(&mut self, core: &mut Core, command: &Command, now: i64) {
        let is_settled = self.pending.is_none() && self.waits_for.is_none() && !self.is_undecided;
        let tempo = core.editor.project().tempo();
        if !is_settled || ahead(command, core.engine.playhead(), now, tempo).abs() <= FAR {
            self.wrong_since = None;
            return;
        }
        if self.wrong_since.get_or_insert_with(Instant::now).elapsed() > PATIENCE {
            let tick = position(command, now + lead(core), tempo).round() as Ticks;
            (self.start, self.wrong_since) = (None, None);
            core.correct_playback(tick);
        }
    }

    /// What was sent last may be lost. Then this computer does it alone.
    pub fn connection_lost(&mut self, core: &mut Core) {
        (self.waiting_for_clock, self.wrong_since) = (None, None);
        if self.is_undecided && self.start.is_some_and(|start| start.plays_on) {
            (self.start, self.is_in_step) = (None, false);
        }
        if let Some(pending) = self.pending.take() {
            let start = self.start.take().filter(|start| !start.plays_on);
            self.is_in_step = false;
            if let Some(tick) = pending.play.or(start.map(|start| start.tick)) {
                core.play_from(tick);
            }
        }
    }
}

/// From `play` until it is heard, in microseconds.
pub(crate) fn lead(core: &Core) -> i64 {
    let output = core.engine.output();
    // The next callback comes after half a buffer, on average.
    let wait = 0.5 * f64::from(output.buffer_frames) / output.device_rate;
    let plugins = f64::from(core.engine.plugin_latency()) / SAMPLE_RATE;
    ((output.latency.as_secs_f64() + plugins + wait) * 1e6) as i64
}

fn command(core: &Core, playing: bool, tick: Ticks, at: i64) -> Command {
    let beat = |tick: Ticks| tick as f64 / TICKS_PER_QUARTER as f64;
    let cycle = core.transport.active_cycle();
    Command {
        controller: core.editor.me().to_bytes(),
        playing,
        beat: beat(tick),
        server_time_us: at,
        bpm: core.editor.project().tempo().bpm_at(tick as f64).get(),
        cycle: cycle.map(|(start, end)| (beat(start), beat(end))),
        // The server counts.
        number: 0,
    }
}

// ---- where the room is --------------------------------------------------------

fn ticks(beat: f64) -> Ticks {
    let tick = (beat * TICKS_PER_QUARTER as f64).round();
    tick.clamp(0.0, MAX_TIME as f64) as Ticks
}

/// Whoever sends nonsense does not stop the others.
fn cycle_of(command: &Command) -> Cycle {
    let (start, end) = command.cycle?;
    let (start, end) = (ticks(start), ticks(end));
    (start < end).then_some((start, end))
}

/// The position in ticks that everybody hears `at` a time. Before the start, as if
/// it had been playing already.
fn position(command: &Command, at: i64, tempo: &TempoMap) -> f64 {
    let start = tempo.frames_at(ticks(command.beat) as f64);
    let elapsed = at.saturating_sub(command.server_time_us) as f64;
    let tick = start + elapsed * SAMPLE_RATE / 1e6;
    let tick = match cycle_of(command) {
        // As in the engine: what starts behind the cycle plays on.
        Some((from, to))
            if start < tempo.frames_at(to as f64) && tick >= tempo.frames_at(to as f64) =>
        {
            let from = tempo.frames_at(from as f64);
            from + (tick - from) % (tempo.frames_at(to as f64) - from)
        }
        _ => tick,
    };
    tempo.tick_at(tick).clamp(0.0, MAX_TIME as f64)
}

/// Whether `tempo` is the one in which the command was given, as far as it says.
fn has_tempo(command: &Command, tempo: &TempoMap) -> bool {
    tempo.bpm_at(ticks(command.beat) as f64).get() == command.bpm
}

/// How far somebody who hears `tick` is ahead of the room, in microseconds.
fn ahead(command: &Command, tick: f64, at: i64, tempo: &TempoMap) -> f64 {
    let here = position(command, at, tempo);
    let mut difference = tempo.frames_at(tick) - tempo.frames_at(here);
    if let Some((from, to)) = cycle_of(command) {
        let range = from as f64..to as f64;
        let start = command.beat * TICKS_PER_QUARTER as f64;
        // One of the two has jumped back already and the other one will.
        if range.contains(&tick) && (range.contains(&here) || range.contains(&start)) {
            let length = tempo.frames_between(from, to);
            difference -= length * (difference / length).round();
        }
    }
    difference * 1e6 / SAMPLE_RATE
}

/// Whether only the tempo or the cycle is new, and somebody who hears `tick` plays on. The
/// new tempo may not have reached the project yet, and the command is for a moment ahead.
/// If it comes late, `tick` has gone on with the tempo `bpm` and the old cycle.
fn goes_on(old: &Command, new: &Command, (tick, bpm): (f64, f64), now: i64) -> bool {
    if !old.playing || (old.bpm, old.cycle) == (new.bpm, new.cycle) {
        return false;
    }
    let beats = tick / TICKS_PER_QUARTER as f64 - new.beat;
    [(bpm, old.cycle), (new.bpm, new.cycle)]
        .iter()
        .any(|(bpm, cycle)| {
            let micros = |beats: f64| beats * 60e6 / bpm;
            let mut ahead = micros(beats) + (new.server_time_us - now) as f64;
            if let Some((start, end)) = cycle {
                let length = micros(end - start);
                ahead -= length * (ahead / length).round();
            }
            ahead.abs() <= FAR
        })
}

/// The next place where a correction is heard least: where the cycle jumps anyway, or
/// else a bar line.
fn next_seam(command: &Command, project: &Project, now: i64) -> Start {
    // Look past the scheduling margin first. Otherwise a cycle shorter than
    // the margin would always be too close to its next jump.
    let earliest = now.saturating_add(100_000);
    let here = position(command, earliest, project.tempo());
    let (seam, tick) = match cycle_of(command) {
        Some((from, to)) if here < to as f64 => (to, from),
        _ => {
            let line = project.bars().at(here as Ticks).end;
            (line, line)
        }
    };
    let wait = (project.tempo().frames_at(seam as f64) - project.tempo().frames_at(here)) * 1e6
        / SAMPLE_RATE;
    Start {
        tick,
        at: earliest.saturating_add(wait.round() as i64),
        is_correction: true,
        plays_on: true,
        is_late: false,
    }
}

#[cfg(test)]
mod tests {
    use moss_project_model::UndoScope;
    use moss_sharing::Event;

    use super::super::COMING_BACK;
    use super::*;

    const BEAT: f64 = TICKS_PER_QUARTER as f64;
    const SECOND: i64 = 1_000_000;

    /// 120 BPM, so two beats a second, from beat 4 on at 10 s.
    fn playing(cycle: Option<(f64, f64)>) -> Command {
        Command {
            controller: [1; 16],
            playing: true,
            beat: 4.0,
            server_time_us: 10 * SECOND,
            bpm: 120.0,
            cycle,
            number: 1,
        }
    }

    fn playing_at(beat: f64) -> Command {
        Command {
            beat,
            ..playing(None)
        }
    }

    fn beat_at(command: &Command, second: f64) -> f64 {
        position(command, (second * 1e6) as i64, &TempoMap::default()) / BEAT
    }

    #[test]
    fn the_room_ends_a_file_before_the_scheduled_start() {
        use moss_media_files::{Format, write_wav};

        let mut rig = crate::support::Rig::new("Test");
        let path = rig.folder().join("Take.wav");
        write_wav(&path, &[0.25; 4800], SAMPLE_RATE, 1, Format::Float32).unwrap();
        let file = crate::state::file_hash(rig.core.store.put_file(path).unwrap());
        rig.open();
        rig.follow(true);
        rig.play_file(file, 0).unwrap();
        rig.until("the file", |s| s.listening().unwrap().frame.is_some());
        let session: &mut crate::Session = &mut rig;
        let room = &mut session.sharing.room;
        room.command = Some(playing(None));
        room.obey(&mut session.core, 9 * SECOND, None);
        assert!(room.start.is_some());
        assert!(session.listening().is_none());
        assert!(session.play_file(file, 0).is_err());
        assert!(session.transport().playing);
    }

    #[test]
    fn a_play_echo_after_stop_times_out_does_not_restart_playback() {
        let mut rig = connected();
        rig.follow(true);
        let session: &mut crate::Session = &mut rig;
        session.play_from(ticks(8.));
        let play = my_answer(session, true);
        session.stop();
        let room = &mut session.sharing.room;
        room.pending.as_mut().unwrap().until = Instant::now();
        room.tick(&mut session.core, None, false);
        assert!(room.pending.is_none());
        hear(session, Event::Room(play));
        assert!(!session.transport().playing);
    }

    #[test]
    fn a_missing_seek_echo_cannot_keep_transfers_slow() {
        let mut rig = crate::support::Rig::new("Ben");
        rig.share().unwrap();
        let session: &mut crate::Session = &mut rig;
        let client = session.sharing.client.as_ref().unwrap();
        let mut room = SharedPlayback::default();
        room.wait(&mut session.core);
        let people = &session.sharing.people;
        assert!(room.seek(&mut session.core, Some(client), people, ticks(2.)));
        // The server dropped our echo in favour of the next person's Stop.
        room.handle(
            &mut session.core,
            client,
            Command {
                playing: false,
                ..playing(None)
            },
        );
        assert!(room.pending.is_none());
        assert!(room.seek(&mut session.core, Some(client), people, ticks(3.)));
        let pending = room.pending.as_mut().unwrap();
        assert!(pending.until <= Instant::now() + 2 * NO_ANSWER);
        pending.until = Instant::now();
        room.tick(&mut session.core, Some(client), true);
        assert!(room.pending.is_none());
    }

    /// The answer to what this computer has told the room, which everybody gets.
    fn what_is_told(client: &Client) -> Command {
        let answer = |()| {
            std::thread::sleep(Duration::from_millis(1));
            let mut events = client.poll().into_iter();
            events.find_map(|event| match event {
                Event::Room(command) => Some(command),
                _ => None,
            })
        };
        let mut attempts = crate::support::attempts();
        attempts.find_map(answer).expect("the server has answered")
    }

    /// Ben has shared a song, and the server has said who is there and what time it is.
    fn connected() -> crate::support::Rig {
        let mut rig = crate::support::Rig::new("Ben");
        rig.share().unwrap();
        rig.until("the server has answered", |session| {
            // Before it has joined, a copy takes the tempo of others without telling the room.
            session.sharing.others_play(&session.core).is_some() && session.editor().has_joined()
        });
        rig
    }

    /// Ben is in step with a Play of Anna that is 32 seconds old, so at beat 64.
    fn far_into_the_song() -> (crate::support::Rig, Command) {
        let mut rig = connected();
        rig.follow(true);
        let session: &mut crate::Session = &mut rig;
        let client = session.sharing.client.as_ref().unwrap();
        let play = Command {
            server_time_us: client.server_time_us() - 32 * SECOND,
            ..playing_at(0.)
        };
        hear(session, Event::Room(play));
        hear_who_is_there(session, Some(HER_BEAT));
        assert!(session.sharing.room.is_in_step && session.playhead() >= 64. * BEAT);
        (rig, play)
    }

    /// Somebody else has pressed Play at this beat, ten seconds ago.
    fn an_old_play(session: &crate::Session, beat: f64) -> Command {
        let now = session.sharing.client.as_ref().unwrap().server_time_us();
        Command {
            server_time_us: now - 10 * SECOND,
            ..playing_at(beat)
        }
    }

    #[test]
    fn stop_replaces_a_play_waiting_for_the_clock() {
        let (mut rig, play) = far_into_the_song();
        let session: &mut crate::Session = &mut rig;
        let client = session.sharing.client.as_ref().unwrap();
        let room = &mut session.sharing.room;
        let next = Command {
            beat: 100.,
            number: play.number + 1,
            ..play
        };
        room.waiting_for_clock = Some(next);
        assert!(room.play_to_restore(&session.core).is_none());
        let stop = Command {
            playing: false,
            number: next.number + 1,
            ..next
        };
        room.handle(&mut session.core, client, stop);
        room.tick(&mut session.core, Some(client), false);
        assert!(!session.core.transport.playing);
        assert_eq!(room.command, Some(stop));
    }

    fn hear(session: &mut crate::Session, event: Event) {
        session.sharing.handle(&mut session.core, event);
    }

    fn hear_at(session: &mut crate::Session, event: Event, now: Instant) {
        session.sharing.handle_at(&mut session.core, event, now);
    }

    fn lose_the_line(session: &mut crate::Session) {
        let reason = "cut".into();
        hear(session, Event::Disconnected { reason });
    }

    /// The line breaks, and the server does not know yet who is there.
    fn come_back(session: &mut crate::Session) {
        lose_the_line(session);
        hear(session, Event::Connected);
    }

    /// What the server makes of the last press.
    fn my_answer(session: &crate::Session, playing: bool) -> Command {
        let asked = session.sharing.room.pending.as_ref().unwrap();
        Command {
            controller: session.core.editor.me().to_bytes(),
            playing,
            server_time_us: asked.server_time_us,
            ..playing_at(8.)
        }
    }

    /// Where Anna was a second ago if she does what [`an_old_play`] from beat 100 says.
    const HER_BEAT: f64 = 118.;

    /// Where her status says when she has pressed Play Together. With 0 she has not.
    const CALLED_AT: usize = 12;

    fn anna(playing: bool, beat: f64) -> moss_sharing::Person {
        // In Main. See `Status` in `presence.rs`.
        let mut status = vec![0, 0, u8::from(playing), 1];
        status.extend((beat * BEAT).to_le_bytes());
        status.extend([0, 0, 4, 0]);
        moss_sharing::Person {
            id: [1; 16],
            name: "Anna".into(),
            colour: 0,
            status,
        }
    }

    /// The server says that Anna plays at this beat with Together on, or that nobody else is
    /// there.
    fn hear_who_is_there(session: &mut crate::Session, her_beat: Option<f64>) {
        let people = her_beat.map(|beat| anna(true, beat));
        hear(session, Event::People(people.into_iter().collect()));
        let (sharing, core) = (&mut session.sharing, &mut session.core);
        let others_play = sharing.others_play(core).expect("the server has answered");
        let client = sharing.client.as_ref().unwrap();
        sharing
            .room
            .decide(core, client, &sharing.people, others_play);
        sharing.room.tick(core, Some(client), true);
    }

    #[test]
    fn a_jump_reaches_the_room_after_an_old_play_is_repeated() {
        for listener in [None, Some(anna(false, 4.))] {
            let mut rig = connected();
            rig.follow(true);
            let session: &mut crate::Session = &mut rig;
            let play = an_old_play(session, 100.);
            come_back(session);
            hear(session, Event::Room(play));
            hear(session, Event::People(listener.into_iter().collect()));
            assert!(!session.transport().playing);

            session.seek(ticks(8.));
            assert!(session.sharing.room.pending.is_some());
            let told = what_is_told(session.sharing.client.as_ref().unwrap());
            assert!(!told.playing);
            assert_eq!(told.beat, 8.);
        }
    }

    #[test]
    fn a_waiting_listener_jumps_without_stopping_a_play() {
        let greeting = moss_sharing::Person {
            status: vec![],
            ..anna(false, 0.)
        };
        for (case, age, listener) in [
            ("in step", 10 * SECOND, Some(anna(true, HER_BEAT))),
            ("out of step", 10 * SECOND, Some(anna(true, 8.))),
            ("status missing", 10 * SECOND, Some(greeting)),
            ("recent Play", 0, None),
        ] {
            let mut rig = connected();
            let _clock = moss_sharing::test_relay::Clock::start();
            let session: &mut crate::Session = &mut rig;
            let client = session.sharing.client.as_ref().unwrap();
            let play = Command {
                server_time_us: client.server_time_us() - age,
                ..playing_at(100.)
            };
            hear(session, Event::Room(play));
            session.sharing.room.wait(&mut session.core);
            hear(session, Event::People(listener.into_iter().collect()));
            assert!(!session.transport().playing);

            session.seek(ticks(8.));
            assert_eq!(session.playhead(), 8. * BEAT);
            assert!(session.sharing.room.pending.is_none(), "{case}");
        }
    }

    #[test]
    fn a_jump_does_not_stop_a_listener_whose_line_just_broke() {
        let mut rig = connected();
        let session: &mut crate::Session = &mut rig;
        let play = an_old_play(session, 100.);
        hear(session, Event::Room(play));
        session.sharing.room.wait(&mut session.core);
        hear(session, Event::People(vec![anna(true, HER_BEAT)]));
        hear(session, Event::People(vec![]));

        session.seek(ticks(8.));
        assert_eq!(session.playhead(), 8. * BEAT);
        assert!(session.sharing.room.pending.is_none());
    }

    #[test]
    fn a_listener_plays_through_a_gap_in_status() {
        let (mut rig, play) = far_into_the_song();
        let session: &mut crate::Session = &mut rig;
        let starts = session.core.starts;
        let mut quiet = anna(true, HER_BEAT);
        quiet.status.clear();
        hear(session, Event::People(vec![quiet]));
        let (sharing, core) = (&mut session.sharing, &mut session.core);
        let client = sharing.client.as_ref().unwrap();
        assert_eq!(sharing.others_play(core), Some(false));
        sharing.room.decide(core, client, &sharing.people, false);
        sharing.room.tick(core, Some(client), true);
        assert!(core.transport.playing);
        assert_eq!(sharing.room.command, Some(play));
        hear_who_is_there(session, Some(HER_BEAT));
        assert!(session.transport().playing);
        assert_eq!(session.core.starts, starts);
    }

    #[test]
    fn a_late_listener_waits_for_a_fresh_playing_status() {
        for (age, beat, controller) in [
            (10 * SECOND, HER_BEAT, [1; 16]),
            (0, 100., [1; 16]),
            (0, 100., [2; 16]),
        ] {
            let mut rig = connected();
            let _clock = moss_sharing::test_relay::Clock::start();
            let session: &mut crate::Session = &mut rig;
            let now = session.sharing.client.as_ref().unwrap().server_time_us();
            let play = Command {
                server_time_us: now - age,
                controller,
                ..playing_at(100.)
            };
            come_back(session);
            session.follow(true);
            hear(session, Event::Room(play));
            let mut quiet = anna(true, beat);
            quiet.status.clear();
            hear(session, Event::People(vec![quiet]));
            let (sharing, core) = (&mut session.sharing, &mut session.core);
            let client = sharing.client.as_ref().unwrap();
            let others = sharing.others_play(core).unwrap();
            sharing.room.decide(core, client, &sharing.people, others);
            sharing.room.tick(core, Some(client), true);
            assert!(!core.transport.playing);

            hear_who_is_there(session, Some(beat));
            assert!(session.transport().playing);
            assert_eq!(session.sharing.room.command, Some(play));
        }
    }

    #[test]
    fn who_plays_alone_waits_for_a_quiet_listener_before_leading() {
        let (mut rig, _) = far_into_the_song();
        let session: &mut crate::Session = &mut rig;
        session.follow(false);
        session.play_from(ticks(100.));
        let mut quiet = anna(true, HER_BEAT);
        quiet.status.clear();
        hear(session, Event::People(vec![quiet]));

        session.follow(true);
        assert!(session.transport().playing);
        assert!(session.sharing.room.pending.is_none());

        hear_who_is_there(session, Some(HER_BEAT));
        assert!(session.sharing.room.is_in_step);
        assert!(session.sharing.room.pending.is_none());
    }

    fn plays_on_after_recording(listener: Option<moss_sharing::Person>) -> crate::support::Rig {
        let mut rig = connected();
        let (track, _) = rig.add_instrument("Keys");
        rig.select_track(Some(track));
        rig.core.preferences.count_in_bars = 0;
        rig.follow(true);
        rig.record().unwrap();
        rig.advance(Duration::from_millis(100));
        hear(&mut rig, Event::People(listener.into_iter().collect()));
        rig.record().unwrap();
        assert!(rig.transport().playing && !rig.transport().recording);
        assert!(rig.follow_state().comes_back && !rig.follow_state().is_following);
        rig
    }

    #[test]
    fn a_recorder_who_reconnects_first_does_not_start_the_room() {
        for hears_departure in [false, true] {
            let mut rig = plays_on_after_recording(Some(anna(false, 0.)));
            let session: &mut crate::Session = &mut rig;
            let now = Instant::now();
            session.sharing.come_back(&mut session.core, now);
            assert!(session.follow_state().comes_back);
            if hears_departure {
                hear_at(session, Event::People(vec![]), now);
                session.sharing.come_back(&mut session.core, now);
                assert!(session.follow_state().comes_back, "Anna's line broke first");
            }

            let cut = Event::Disconnected {
                reason: "cut".into(),
            };
            hear_at(session, cut, now);
            hear_at(session, Event::Connected, now);
            hear_at(session, Event::People(vec![]), now);
            let later = now + COMING_BACK;
            for now in [now, later] {
                session.sharing.come_back(&mut session.core, now);
                assert!(session.follow_state().comes_back && !session.follow_state().is_following);
                assert!(session.transport().playing && session.sharing.room.pending.is_none());
            }

            hear_at(session, Event::People(vec![anna(false, 0.)]), later);
            session.sharing.come_back(&mut session.core, later);
            assert!(session.follow_state().comes_back && session.sharing.room.pending.is_none());

            let play = an_old_play(session, 8.);
            hear_at(session, Event::Room(play), later);
            hear_at(session, Event::People(vec![anna(true, 28.)]), later);
            session.sharing.come_back(&mut session.core, later);
            assert!(session.follow_state().is_following);
            assert!(session.sharing.room.pending.is_none());
        }
    }

    #[test]
    fn a_recorder_who_was_alone_brings_playback_in_after_reconnecting() {
        let mut rig = plays_on_after_recording(None);
        let session: &mut crate::Session = &mut rig;
        come_back(session);
        let now = Instant::now();
        session.sharing.come_back(&mut session.core, now);
        assert!(session.follow_state().comes_back);
        hear_at(session, Event::People(vec![]), now);
        session.sharing.come_back(&mut session.core, now);
        assert!(session.follow_state().is_following && !session.follow_state().comes_back);
        assert!(session.transport().playing && session.sharing.room.pending.is_some());
        assert!(what_is_told(session.sharing.client.as_ref().unwrap()).playing);
    }

    /// Anna plays and presses Play Together, and that comes before the next tick.
    #[test]
    fn who_comes_back_after_a_recording_is_not_brought_in_by_a_press_at_that_moment() {
        let mut rig = connected();
        let (track, _) = rig.add_instrument("Keys");
        rig.select_track(Some(track));
        rig.follow(true);
        let session: &mut crate::Session = &mut rig;
        let play = an_old_play(session, 100.);
        session.record().unwrap();
        hear(session, Event::Room(play));
        session.cancel_recording();
        let mut calls = anna(true, HER_BEAT);
        calls.status[CALLED_AT] = 2;
        hear(session, Event::People(vec![calls]));
        session.sharing.come_back(&mut session.core, Instant::now());
        assert!(session.follow_state().is_following && !session.follow_state().comes_back);
        assert_eq!(session.core.changed.brought_in, None);
        assert!(!session.transport().playing, "Ben has just stopped");
    }

    #[test]
    fn a_recorder_waiting_for_the_disk_does_not_start_a_listener_who_arrives() {
        let mut rig = plays_on_after_recording(None);
        let session: &mut crate::Session = &mut rig;
        come_back(session);
        let now = Instant::now();
        hear_at(session, Event::People(vec![]), now);
        session.sharing.room.waits_for = Some(ChangeId::MAIN);
        session.sharing.come_back(&mut session.core, now);
        assert!(session.sharing.room.pending.is_none());

        hear_at(session, Event::People(vec![anna(false, 0.)]), now);
        let (sharing, core) = (&mut session.sharing, &mut session.core);
        sharing.room.waits_for = None;
        sharing.come_back(core, now);
        let client = sharing.client.as_ref().unwrap();
        let others = sharing.others_play(core).unwrap();
        sharing.room.decide(core, client, &sharing.people, others);
        assert!(sharing.room.pending.is_none());
        assert!(session.transport().playing && session.follow_state().comes_back);
    }

    #[test]
    fn what_happens_before_the_server_says_who_is_there_counts() {
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Then {
            Nothing,
            LosesTheLineAgain,
            ChoosesTogetherAgain,
            ChoosesTogetherWithoutALine,
            ChoosesAlone,
            JumpsHere,
            PressesPlay,
            StopComes,
            NewPlayComes,
        }
        use Then::*;
        for (then, starts) in [
            (Nothing, [false, true]),
            (LosesTheLineAgain, [false, true]),
            (ChoosesTogetherAgain, [false, true]),
            (ChoosesTogetherWithoutALine, [false, true]),
            (ChoosesAlone, [false, false]),
            (JumpsHere, [false, true]),
            // The server has not answered yet.
            (PressesPlay, [false, false]),
            (StopComes, [false, false]),
            (NewPlayComes, [true, true]),
        ] {
            for anna_plays in [false, true] {
                let case = (then, anna_plays);
                let mut rig = connected();
                rig.follow(true);
                let session: &mut crate::Session = &mut rig;
                let play = an_old_play(session, 100.);
                come_back(session);
                hear(session, Event::Room(play));
                match then {
                    Nothing => {}
                    LosesTheLineAgain => {
                        come_back(session);
                        hear(session, Event::Room(play));
                    }
                    ChoosesTogetherAgain => {
                        session.follow(false);
                        session.follow(true);
                    }
                    ChoosesTogetherWithoutALine => {
                        session.follow(false);
                        lose_the_line(session);
                        session.follow(true);
                        hear(session, Event::Connected);
                        hear(session, Event::Room(play));
                    }
                    ChoosesAlone => session.follow(false),
                    JumpsHere => session.seek(ticks(8.)),
                    PressesPlay => session.play_from(ticks(8.)),
                    StopComes => {
                        let playing = false;
                        hear(session, Event::Room(Command { playing, ..play }));
                    }
                    NewPlayComes => {
                        let server_time_us = play.server_time_us + 11 * SECOND;
                        let next = Command {
                            server_time_us,
                            ..playing_at(200.)
                        };
                        hear(session, Event::Room(next));
                    }
                }
                let state = session.follow_state();
                assert!(!session.transport().playing && !state.waits, "{case:?}");
                assert_eq!(state.leader, Some(PersonId::from_bytes([1; 16])));

                hear_who_is_there(session, anna_plays.then_some(HER_BEAT));
                let starts = starts[usize::from(anna_plays)];
                assert_eq!(session.transport().playing, starts, "{case:?}");
                let is_told = session.sharing.room.pending.is_some();
                assert_eq!(is_told, then == PressesPlay, "{case:?}");
                let beat = session.playhead() / BEAT;
                match then {
                    NewPlayComes => assert_eq!(beat, 0., "not yet"),
                    // Ten seconds behind beat 100.
                    _ if starts => assert!((119.0..125.0).contains(&beat), "{case:?}: {beat}"),
                    JumpsHere => assert_eq!(beat, 8.),
                    StopComes => assert_eq!(beat, 100.),
                    _ => assert_eq!(beat, 0., "{case:?}"),
                }
            }
        }
    }

    #[test]
    fn a_delayed_room_answer_restores_nothing_after_leaving_or_stopping() {
        for stops in [false, true] {
            let (mut rig, _) = far_into_the_song();
            let session: &mut crate::Session = &mut rig;
            come_back(session);
            let client = session.sharing.client.as_ref().unwrap();
            let answer = crate::support::attempts()
                .find_map(|()| {
                    std::thread::sleep(Duration::from_millis(1));
                    client
                        .poll()
                        .into_iter()
                        .find(|event| matches!(event, Event::RoomEmpty { .. } | Event::Room(_)))
                })
                .expect("the server answered the probe");
            assert!(matches!(answer, Event::RoomEmpty { .. }), "{answer:?}");
            if stops {
                lose_the_line(session);
                session.stop();
                hear(session, Event::Connected);
            } else {
                session.follow(false);
            }
            hear(session, answer);

            let client = session.sharing.client.as_ref().unwrap();
            // This Stop follows any restore in the same queue.
            let stop = command(&session.core, false, 0, client.server_time_us());
            client.set_room(stop).unwrap();
            assert!(!what_is_told(client).playing);
        }
    }

    /// The server says what time it is before it answers to Play. But that does not count if
    /// somebody has set the clock of this computer meanwhile, and the next time comes later.
    #[test]
    fn an_early_answer_to_play_starts_only_once() {
        for is_told in [true, false] {
            let mut rig = connected();
            rig.follow(true);
            let session: &mut crate::Session = &mut rig;
            let play = an_old_play(session, 100.);
            come_back(session);
            hear(session, Event::Room(play));
            session.play_from(ticks(8.));
            let answer = my_answer(session, true);
            hear(session, Event::Room(answer));
            assert!(!session.transport().playing, "the time is not known");
            if is_told {
                hear_who_is_there(session, None);
                assert!(session.transport().playing);
            }
            // The answer has not come later than it may.
            if let Some(pending) = &mut session.sharing.room.pending {
                pending.until = Instant::now();
            }
            let (sharing, core) = (&mut session.sharing, &mut session.core);
            let starts = core.starts;
            sharing.room.tick(core, sharing.client.as_ref(), true);
            assert!(core.transport.playing);
            // Nobody waits for ever: without the time, he plays alone.
            assert_eq!(core.starts == starts, is_told, "he starts again");
            assert_eq!(sharing.room.plays_without_me(), !is_told);
        }
    }

    /// Anna has jumped while the line was broken. What Ben presses as soon as it is back reaches the
    /// server only when it has repeated that already.
    #[test]
    fn what_was_pressed_before_the_server_repeats_a_play_counts() {
        for plays in [true, false] {
            let mut rig = connected();
            rig.follow(true);
            if !plays {
                rig.play();
                rig.until("Ben plays", |session| session.playhead() > 0.);
            }
            let session: &mut crate::Session = &mut rig;
            let play = an_old_play(session, 100.);
            come_back(session);
            match plays {
                true => session.play_from(ticks(8.)),
                false => session.stop(),
            }
            let answer = my_answer(session, plays);
            hear(session, Event::Room(play));
            hear_who_is_there(session, Some(HER_BEAT));
            assert!(!session.transport().playing, "no answer yet, {plays}");
            assert!(session.sharing.room.pending.is_some(), "{plays}");
            hear(session, Event::Room(answer));
            assert_eq!(session.transport().playing, plays);
            assert!(session.sharing.room.pending.is_none(), "{plays}");
        }
    }

    /// Anna plays, and Ben waits for the next command, as after a recording. Until the server has
    /// answered to his Play, he still stands, but his Stop goes to the room all the same.
    #[test]
    fn stop_right_after_play_counts_while_others_play() {
        for presses_play in [true, false] {
            let mut rig = connected();
            let session: &mut crate::Session = &mut rig;
            let play = an_old_play(session, 100.);
            hear(session, Event::Room(play));
            session.sharing.room.wait(&mut session.core);
            hear_who_is_there(session, Some(HER_BEAT));
            assert!(session.follow_state().waits);
            if presses_play {
                session.play_from(ticks(8.));
                let answer = my_answer(session, true);
                session.stop();
                hear(session, Event::Room(answer));
                assert!(!session.transport().playing, "he has pressed Stop since");
                let answer = my_answer(session, false);
                hear(session, Event::Room(answer));
            } else {
                session.stop();
            }
            assert!(!session.transport().playing);
            assert!(session.sharing.room.pending.is_none(), "{presses_play}");
            // Without a Play of his own, he does not stop her.
            assert_eq!(session.follow_state().waits, !presses_play);
        }
    }

    #[test]
    fn a_second_press_of_space_takes_a_play_back_before_the_room_answers() {
        let mut rig = connected();
        rig.follow(true);
        let told = |rig: &crate::support::Rig| what_is_told(rig.sharing.client.as_ref().unwrap());
        rig.seek(ticks(8.0));
        assert!(!told(&rig).playing);
        rig.play_or_stop();
        let play = told(&rig);
        assert!(play.playing && !rig.transport().playing);

        rig.play_or_stop();
        let stop = told(&rig);
        assert_eq!((stop.playing, stop.beat), (false, 8.0));
        for command in [play, stop] {
            hear(&mut rig, Event::Room(command));
            assert!(!rig.transport().playing);
        }
        assert!(rig.sharing.room.pending.is_none());
        assert_eq!((rig.core.starts, rig.playhead()), (0, 8.0 * BEAT));
    }

    #[test]
    fn a_play_that_was_taken_back_does_not_begin_when_the_line_breaks() {
        let mut rig = connected();
        rig.follow(true);
        rig.play_or_stop();
        assert!(what_is_told(rig.sharing.client.as_ref().unwrap()).playing);
        // The line is gone, but this computer has not lost it for good yet.
        rig.sharing.state.status = super::super::SharingStatus::Offline("cut".into());
        rig.play_or_stop();
        lose_the_line(&mut rig);
        assert!(!rig.transport().playing);
        assert_eq!(rig.core.starts, 0);
    }

    /// Ben has pressed Play and then Anna, and both come before the server says who is there.
    #[test]
    fn who_has_pressed_play_last_counts() {
        let mut rig = connected();
        rig.follow(true);
        let session: &mut crate::Session = &mut rig;
        come_back(session);
        session.play_from(ticks(8.));
        let answer = my_answer(session, true);
        let next = Command {
            server_time_us: answer.server_time_us + 1,
            ..playing_at(200.)
        };
        for command in [answer, next] {
            hear(session, Event::Room(command));
        }
        hear_who_is_there(session, None);
        let room = &session.sharing.room;
        assert!(room.is_in_step && room.pending.is_none());
        assert_eq!(room.start.map(|start| start.tick), Some(ticks(200.)));
    }

    /// Ben has always been in the room and goes where it has gone meanwhile, as if the line had not
    /// been broken. Or he plays alone and chooses Together now, or already without a line. Then an
    /// old command does not count, and he brings in what he plays.
    #[test]
    fn who_plays_when_the_server_repeats_a_command_goes_on() {
        // What she has told last is old if her line stands still.
        let long_ago = Some(8.);
        for (was_in, playing, anna) in [
            (true, true, None),
            (true, true, Some(HER_BEAT)),
            (true, false, None),
            (false, true, None),
            (false, true, Some(HER_BEAT)),
            (false, true, long_ago),
            (false, false, None),
        ] {
            for has_a_line in [true, false] {
                let case = (was_in, playing, anna, has_a_line);
                let mut rig = connected();
                rig.follow(was_in);
                rig.play();
                rig.until("Ben plays", |session| session.playhead() > 0.);
                let session: &mut crate::Session = &mut rig;
                let play = an_old_play(session, 100.);
                lose_the_line(session);
                session.follow(was_in || !has_a_line);
                hear(session, Event::Connected);
                session.follow(true);
                hear(session, Event::Room(Command { playing, ..play }));
                hear_who_is_there(session, anna);

                let obeys = was_in || anna.is_some();
                assert_eq!(session.transport().playing, playing || !obeys, "{case:?}");
                let is_told = session.sharing.room.pending.is_some();
                assert_eq!(is_told, !obeys, "{case:?}");
                let beat = session.playhead() / BEAT;
                assert_eq!(beat >= 100., obeys, "{case:?}: {beat}");
            }
        }
    }

    /// Ben changes the tempo, and the disk has not confirmed that yet. The others would count on
    /// with the old one, see `a_new_tempo_waits_for_the_disk_without_a_jump`.
    #[test]
    fn who_brings_in_a_new_tempo_waits_until_the_others_have_it() {
        let mut rig = connected();
        rig.play();
        rig.until("Ben plays", |session| session.playhead() > 0.);
        let session: &mut crate::Session = &mut rig;
        come_back(session);
        session.follow(true);
        for waits_for in [Some(ChangeId::MAIN), None] {
            session.sharing.room.waits_for = waits_for;
            hear_who_is_there(session, None);
            let is_told = session.sharing.room.pending.is_some();
            assert_eq!(is_told, waits_for.is_none());
            assert!(session.transport().playing);
        }
    }

    /// Ben has just chosen Together, and what the server says arrives all at once. Its last command
    /// was Stop, but then Anna has pressed Play, and that was long on its way.
    #[test]
    fn who_follows_a_late_play_takes_nobody_away() {
        let mut rig = connected();
        let session: &mut crate::Session = &mut rig;
        let play = an_old_play(session, 100.);
        come_back(session);
        session.follow(true);
        let stop = Command {
            playing: false,
            ..playing_at(8.)
        };
        hear(session, Event::Room(stop));
        hear(session, Event::People(vec![]));
        hear(session, Event::Room(play));
        hear_who_is_there(session, None);
        assert!(session.transport().playing);
        assert!(session.sharing.room.pending.is_none(), "a new command");
    }

    fn alone_with_another_tempo(bpm: f64, ben_led: bool) -> crate::support::Rig {
        let (mut rig, play) = far_into_the_song();
        let session: &mut crate::Session = &mut rig;
        if ben_led {
            let mine = Command {
                controller: session.editor().me().to_bytes(),
                number: play.number + 1,
                ..play
            };
            hear(session, Event::Room(mine));
        }
        session.follow(false);
        session.play_from(ticks(100.));
        let bpm = moss_project_model::Bpm::new(bpm).unwrap();
        session.edit(|e| e.set_bpm(bpm)).unwrap();
        hear_who_is_there(session, Some(62.));
        rig
    }

    #[test]
    fn who_returns_with_another_tempo_goes_to_the_listener() {
        for bpm in [130., 90.] {
            for ben_led in [true, false] {
                let mut rig = alone_with_another_tempo(bpm, ben_led);
                let mut clock = moss_sharing::test_relay::Clock::start();
                let session: &mut crate::Session = &mut rig;
                session.follow(true);
                let (sharing, core) = (&mut session.sharing, &mut session.core);
                let client = sharing.client.as_ref().unwrap();
                let room = &mut sharing.room;
                let now = client.server_time_us();
                for elapsed in [0, SECOND, 2 * SECOND] {
                    if elapsed != 0 {
                        clock.advance(Duration::from_secs(1));
                        room.wrong_since =
                            room.wrong_since.map(|since| since - Duration::from_secs(1));
                    }
                    room.decide(core, client, &sharing.people, true);
                    room.tick_at(core, now + elapsed, Some(client));
                    assert!(room.pending.is_none(), "Ben tells the room at {elapsed} us");
                    assert!(core.transport.playing);
                    assert_eq!(core.engine.playhead(), ticks(100.) as f64);
                }

                let anchor = Command {
                    beat: 69.,
                    bpm,
                    server_time_us: now + 2 * SECOND + AHEAD,
                    number: room.command.unwrap().number + 1,
                    ..playing(None)
                };
                room.handle(core, client, anchor);
                room.decide(core, client, &sharing.people, true);
                let due = anchor.server_time_us - lead(core);
                room.tick_at(core, due, Some(client));
                assert!(room.pending.is_none());
                assert_eq!(core.engine.playhead(), ticks(anchor.beat) as f64);
            }
        }
    }

    /// Anna has returned with another tempo at the same moment, and waits for Ben.
    #[test]
    fn who_returns_with_another_tempo_says_it_if_nobody_else_does() {
        let mut rig = alone_with_another_tempo(130., false);
        let _clock = moss_sharing::test_relay::Clock::start();
        let session: &mut crate::Session = &mut rig;
        session.follow(true);
        for is_over in [false, true] {
            let room = &mut session.sharing.room;
            let waited = if is_over {
                NOBODY_TELLS
            } else {
                NOBODY_TELLS / 2
            };
            room.wrong_since = Some(Instant::now() - waited);
            hear_who_is_there(session, Some(62.));
            assert_eq!(session.sharing.room.pending.is_some(), is_over);
            assert!(session.transport().playing);
        }
        let told = what_is_told(session.sharing.client.as_ref().unwrap());
        assert_eq!((told.playing, told.bpm), (true, 130.));
    }

    #[test]
    fn a_play_in_the_old_tempo_does_not_make_a_returning_listener_lead() {
        let mut rig = alone_with_another_tempo(130., true);
        let mut clock = moss_sharing::test_relay::Clock::start();
        let session: &mut crate::Session = &mut rig;
        session.follow(true);
        let (sharing, core) = (&mut session.sharing, &mut session.core);
        let client = sharing.client.as_ref().unwrap();
        let room = &mut sharing.room;
        let now = client.server_time_us();
        let anchor = Command {
            beat: 69.,
            bpm: 130.,
            server_time_us: now + AHEAD,
            number: room.command.unwrap().number + 1,
            ..playing(None)
        };
        room.handle(core, client, anchor);
        let play = Command {
            beat: 72.,
            server_time_us: now + 3 * SECOND,
            number: anchor.number + 1,
            ..playing(None)
        };
        room.handle(core, client, play);
        room.tick_at(core, now, Some(client));
        room.wrong_since = room.wrong_since.map(|since| since - Duration::from_secs(2));
        clock.advance(Duration::from_secs(2));
        room.tick_at(core, now + 2 * SECOND, Some(client));
        assert!(room.pending.is_none());
        assert_eq!(core.engine.playhead(), ticks(100.) as f64);

        session.undo(UndoScope::Edits).unwrap();
        let (sharing, core) = (&mut session.sharing, &mut session.core);
        let client = sharing.client.as_ref().unwrap();
        let room = &mut sharing.room;
        room.decide(core, client, &sharing.people, true);
        assert_eq!(room.start.map(|start| start.tick), Some(ticks(play.beat)));

        let stop = Command {
            playing: false,
            beat: 76.,
            number: play.number + 1,
            ..play
        };
        room.handle(core, client, stop);
        assert!(!core.transport.playing);
        assert_eq!(core.engine.playhead(), ticks(stop.beat) as f64);
    }

    #[test]
    fn a_tempo_redo_before_catching_up_moves_only_the_returning_listener() {
        let mut rig = alone_with_another_tempo(130., true);
        let mut clock = moss_sharing::test_relay::Clock::start();
        let session: &mut crate::Session = &mut rig;
        session.undo(UndoScope::Edits).unwrap();
        session.follow(true);
        assert_eq!(session.playhead(), ticks(100.) as f64);
        assert!(session.sharing.room.start.is_some());
        session.redo(UndoScope::Edits).unwrap();

        let (sharing, core) = (&mut session.sharing, &mut session.core);
        sharing.look_at_time(core, None, true);
        let client = sharing.client.as_ref().unwrap();
        let room = &mut sharing.room;
        assert!(room.pending.is_none(), "Ben offers his private position");
        let now = client.server_time_us();
        room.tick_at(core, now, Some(client));
        room.wrong_since = room.wrong_since.map(|since| since - Duration::from_secs(2));
        clock.advance(Duration::from_secs(2));
        room.tick_at(core, now + 2 * SECOND, Some(client));
        assert!(room.pending.is_none());
        assert_eq!(core.engine.playhead(), ticks(100.) as f64);

        let anchor = Command {
            beat: 69.,
            bpm: 130.,
            server_time_us: now + 2 * SECOND + AHEAD,
            number: room.command.unwrap().number + 1,
            ..playing(None)
        };
        room.handle(core, client, anchor);
        let due = anchor.server_time_us - lead(core);
        room.tick_at(core, due, Some(client));
        assert_eq!(core.engine.playhead(), ticks(anchor.beat) as f64);
        assert!(room.pending.is_none());
    }

    #[test]
    fn leaving_before_catching_up_keeps_the_private_playhead() {
        for disconnected in [false, true] {
            let mut rig = alone_with_another_tempo(130., true);
            let _clock = moss_sharing::test_relay::Clock::start();
            let session: &mut crate::Session = &mut rig;
            session.follow(true);
            let now = session.sharing.client.as_ref().unwrap().server_time_us();
            let anchor = Command {
                beat: 69.,
                bpm: 130.,
                server_time_us: now + AHEAD,
                number: session.sharing.room.command.unwrap().number + 1,
                ..playing(None)
            };
            hear(session, Event::Room(anchor));
            assert!(session.sharing.room.start.is_some());
            if disconnected {
                lose_the_line(session);
            } else {
                session.follow(false);
            }
            let due = anchor.server_time_us - lead(&session.core);
            session.sharing.room.tick_at(&mut session.core, due, None);
            assert!(session.transport().playing);
            assert_eq!(session.playhead(), ticks(100.) as f64);
        }
    }

    #[test]
    fn who_returns_with_another_tempo_brings_playback_to_a_room_that_rests() {
        for anna_plays in [false, true] {
            let mut rig = alone_with_another_tempo(130., true);
            let _clock = moss_sharing::test_relay::Clock::start();
            let session: &mut crate::Session = &mut rig;
            if !anna_plays {
                hear_who_is_there(session, None);
            }
            session.follow(true);
            if anna_plays {
                session.sharing.room.waits_for = Some(ChangeId::MAIN);
                hear_who_is_there(session, None);
                assert!(session.sharing.room.pending.is_none());
                session.sharing.room.waits_for = None;
                hear_who_is_there(session, None);
            }
            let room = &session.sharing.room;
            assert!(room.pending.is_some(), "the room has no other playback");
            let told = what_is_told(session.sharing.client.as_ref().unwrap());
            assert!(told.playing);
            assert_eq!(told.bpm, 130.);
            assert!((100.0..101.0).contains(&told.beat), "{told:?}");
            assert_eq!(session.playhead(), ticks(100.) as f64);
        }
    }

    /// Ben was in the room, and does not follow what the server repeats.
    #[test]
    fn who_waits_has_a_cycle_of_their_own_again() {
        let mut rig = connected();
        rig.set_cycle(Some((0, ticks(4.))), true);
        rig.follow(true);
        let session: &mut crate::Session = &mut rig;
        let play = an_old_play(session, 100.);
        let stop = Command {
            playing: false,
            ..playing_at(8.)
        };
        hear(session, Event::Room(stop));
        assert_eq!(session.transport().active_cycle(), None);
        come_back(session);
        hear(session, Event::Room(play));
        hear_who_is_there(session, None);
        assert_eq!(session.transport().active_cycle(), Some((0, ticks(4.))));
        let next = Some((ticks(8.), ticks(12.)));
        session.set_cycle(next, true);
        session.follow(false);
        assert_eq!(session.transport().active_cycle(), next);
    }

    /// In a shared song that rests, somebody listens to a take.
    fn listening() -> crate::support::Rig {
        use moss_project_model::{NewMidiTake, NewNote};
        let mut rig = crate::support::Rig::new("Ben");
        let (track, _) = rig.add_instrument("Keys");
        let pass = NewMidiTake {
            start: 0,
            end: ticks(4.),
            notes: vec![NewNote {
                start: 0,
                length: ticks(4.),
                key: 60,
                velocity: 100,
                hold: Default::default(),
            }],
            ..Default::default()
        };
        let clip = rig
            .edit(|e| e.record_midi_takes(track, None, &[pass.clone(), pass], Some(1)))
            .unwrap();
        rig.select_track(Some(track));
        rig.share().unwrap();
        rig.follow(true);
        rig.tick();
        let project = rig.project();
        let folder = project.takes_of(project.clip(clip).unwrap()).unwrap();
        let first = folder.takes[0].id;
        rig.audition_take(clip, first, None, true).unwrap();
        rig.play_for(Duration::from_millis(100));
        assert!(rig.playhead() > 0.);
        rig
    }

    #[test]
    fn a_standing_room_moves_to_its_exact_place_during_an_audition() {
        let mut rig = listening();
        let session: &mut crate::Session = &mut rig;
        let command = Command {
            playing: false,
            beat: 8.,
            ..playing(None)
        };
        let client = session.sharing.client.as_ref().unwrap();
        (session.sharing.room).handle(&mut session.core, client, command);
        // The sound goes on before this tick looks after the audition.
        session.advance(Duration::from_millis(10));
        session.tick();
        assert!(session.auditioned_take().is_none());
        session.advance(Duration::from_millis(10));
        assert_eq!(session.playhead(), ticks(8.) as f64);
    }

    #[test]
    fn a_key_pressed_to_a_take_just_before_the_room_plays_is_not_captured() {
        use moss_midi_input::{Message, MidiEvent};
        let mut rig = listening();
        let (key, velocity) = (72, 90);
        rig.keyboards.inject(MidiEvent {
            source: 1,
            host_time: rig.host_time(),
            channel: 0,
            message: Message::NoteOn { key, velocity },
        });
        let session: &mut crate::Session = &mut rig;
        let client = session.sharing.client.as_ref().unwrap();
        let command = Command {
            server_time_us: client.server_time_us() + SECOND,
            ..playing(None)
        };
        (session.sharing.room).handle(&mut session.core, client, command);
        session.tick();
        assert_eq!(session.recording.held(), 1 << key);
        assert!(session.auditioned_take().is_none() && session.transport().playing);
        let error = session.capture_midi().unwrap_err().to_string();
        assert!(error.starts_with("Nothing to capture."), "{error}");
    }

    #[test]
    fn a_punch_is_the_same_whatever_the_room_does() {
        use crate::LiveEvent;
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Before {
            Rest,
            /// R comes before the room has answered to Play.
            Asked,
            /// R comes when everybody is to begin in a moment.
            Soon,
        }
        let performed = |before: Before, shared: bool| {
            let mut rig = crate::support::Rig::new("Ben");
            let (track, _) = rig.add_instrument("Keys");
            rig.select_track(Some(track));
            rig.core.preferences.count_in_bars = 0;
            rig.set_punch(Some((ticks(2.), ticks(4.))), true).unwrap();
            if shared {
                rig.share().unwrap();
                rig.follow(true);
            }
            rig.tick();
            rig.advance(Duration::from_millis(10));
            let tell = |session: &mut crate::Session, command| {
                let client = session.sharing.client.as_ref().unwrap();
                let command = Command {
                    server_time_us: client.server_time_us() + AHEAD,
                    ..command
                };
                (session.sharing.room).handle(&mut session.core, client, command);
                assert_eq!(session.sharing.room.command, Some(command));
            };
            match before {
                Before::Rest => {}
                Before::Soon if shared => {
                    tell(&mut rig, playing_at(0.));
                    assert!(rig.sharing.room.start.is_some());
                }
                _ => {
                    rig.play();
                    assert_eq!(rig.sharing.room.pending.is_some(), shared);
                }
            }
            rig.record().unwrap();
            let mut heard = Vec::new();
            let mut strokes = [0.5, 1.5, 2.5, 3.5, 4.5].into_iter().peekable();
            // While it waits, in the range and behind it.
            let mut told = [0.25, 1., 2.25, 3., 4.25].into_iter().peekable();
            while rig.playhead() < 5. * BEAT {
                let beat = rig.playhead() / BEAT;
                if told.next_if(|at| beat >= *at).is_some() && shared {
                    let count = told.clone().count();
                    let beat = 30. + count as f64;
                    let command = Command {
                        playing: count % 2 == 0,
                        bpm: 90.,
                        cycle: Some((beat, beat + 1.)),
                        ..playing_at(beat)
                    };
                    tell(&mut rig, command);
                }
                let stroke = strokes.next_if(|at| beat >= *at).is_some();
                let key = 60 + strokes.clone().count() as u8;
                if stroke {
                    rig.play_live(LiveEvent::NoteOn { key, velocity: 90 });
                }
                rig.tick();
                heard.extend(rig.advance(Duration::from_millis(10)));
                if stroke {
                    rig.play_live(LiveEvent::NoteOff { key });
                }
                assert!(rig.transport().recording && !rig.sharing.room.is_following());
            }
            rig.stop();
            rig.advance(Duration::from_millis(10));
            rig.until("the recording is over", |s| !s.has_pending_recording());
            assert!(!rig.transport().playing);
            assert_eq!(rig.sharing.room.is_following(), shared);
            let recorded = rig.project().performance(track);
            rig.capture_midi().unwrap();
            let with_the_rest = rig.project().performance(track);
            (heard, recorded, with_the_rest, rig.transport().cycle)
        };
        let keys = |played: &moss_project_model::Performance| {
            played.notes.iter().map(|n| n.key).collect::<Vec<_>>()
        };
        for before in [Before::Rest, Before::Asked, Before::Soon] {
            let alone = performed(before, false);
            assert_eq!(keys(&alone.1), [62, 61]);
            assert_eq!(keys(&alone.2), [64, 63, 62, 61, 60]);
            assert!(performed(before, true) == alone, "{before:?}");
        }
    }

    #[test]
    fn the_position_follows_from_the_clock() {
        let command = playing(None);
        assert_eq!(beat_at(&command, 10.0), 4.0);
        assert_eq!(beat_at(&command, 11.5), 7.0);
        assert_eq!(beat_at(&command, 9.5), 3.0);
        assert_eq!(beat_at(&command, 0.0), 0.0);
    }

    #[test]
    fn the_cycle_jumps_as_in_the_engine() {
        let inside = playing(Some((3.0, 6.0)));
        assert_eq!(beat_at(&inside, 10.5), 5.0);
        assert_eq!(beat_at(&inside, 11.0), 3.0);
        assert_eq!(beat_at(&inside, 13.0), 4.0);
        let before = playing(Some((8.0, 10.0)));
        assert_eq!(beat_at(&before, 11.0), 6.0);
        assert_eq!(beat_at(&before, 13.25), 8.5);
        let behind = playing(Some((0.0, 4.0)));
        assert_eq!(beat_at(&behind, 12.0), 8.0);
    }

    #[test]
    fn cycles_repeat_in_seconds_across_a_tempo_change() {
        let command = playing(Some((4., 6.)));
        let tempo = TempoMap::new(
            moss_project_model::Bpm::default(),
            [(
                5 * TICKS_PER_QUARTER,
                moss_project_model::Bpm::new(60.).unwrap(),
                None,
            )],
        );
        let at = |us| position(&command, command.server_time_us + us, &tempo) / BEAT;
        assert_eq!(at(SECOND), 5.5);
        assert_eq!(at(1_500_000), 4.);
        assert_eq!(at(4_000_000), 5.5);
    }

    #[test]
    fn a_distance_knows_the_jump() {
        let command = playing(Some((3.0, 6.0)));
        let ahead = |beat: f64, second: f64| {
            let at = (second * 1e6) as i64;
            (ahead(&command, beat * BEAT, at, &TempoMap::default()) / 1e3).round()
        };
        assert_eq!(ahead(5.1, 10.5), 50.0);
        // The room has jumped to 3.0, and this one is still at 5.9.
        assert_eq!(ahead(5.9, 11.0), -50.0);
        assert_eq!(ahead(3.1, 10.99), 60.0);
        // A command that goes on right behind the jump, 0.3 s ahead of time.
        let command = Command {
            beat: 3.2,
            ..command
        };
        let before = super::ahead(
            &command,
            5.6 * BEAT,
            10 * SECOND - 300_000,
            &TempoMap::default(),
        );
        assert!(before.abs() < 1.0, "{before}");
    }

    #[test]
    fn corrections_wait_for_the_jump_or_a_bar_line() {
        let project = Project::default();
        let at = |second: f64| (second * 1e6) as i64;
        let seam = |command: &Command, second| next_seam(command, &project, at(second));
        let start = |beat: f64, second| Start {
            tick: ticks(beat),
            at: at(second),
            is_correction: true,
            plays_on: true,
            is_late: false,
        };
        assert_eq!(seam(&playing(None), 10.5), start(8.0, 12.0));
        assert_eq!(seam(&playing(Some((3.0, 6.0))), 10.5), start(3.0, 11.0));
        assert_eq!(seam(&playing(Some((3.0, 6.0))), 10.95), start(3.0, 12.5));
    }

    #[test]
    fn an_outside_tempo_edit_behind_the_playhead_waits_for_the_leader() {
        let mut rig = crate::support::Rig::new("Ben");
        let command = Command {
            beat: 0.,
            ..playing(None)
        };
        let mut room = SharedPlayback {
            command: Some(command),
            is_in_step: true,
            ..SharedPlayback::default()
        };
        let now = command.server_time_us + 32 * SECOND;
        rig.core.play_from(ticks(64.));
        rig.edit(|e| e.add_points(moss_project_model::Automated::Tempo, &[(ticks(16.), 60.)]))
            .unwrap();
        room.others_have_set(
            &TempoMap::default(),
            rig.project().tempo().clone(),
            Some(now),
        );
        room.wrong_since = Some(Instant::now() - Duration::from_millis(300));
        room.tick_at(&mut rig.core, now, None);
        assert_eq!(rig.playhead(), 64. * BEAT);
        assert!(room.needs_anchor);
        room.obey(&mut rig.core, command.server_time_us, None);
        assert!(!room.needs_anchor);
        for elapsed in [-AHEAD, SECOND] {
            room.others_have_set(
                &TempoMap::default(),
                rig.project().tempo().clone(),
                Some(command.server_time_us + elapsed),
            );
            assert!(!room.needs_anchor);
        }
    }

    /// Ben plays in the room and changes this without a line.
    const WITHOUT_A_LINE: [fn(&mut crate::Session); 2] = [
        |session| {
            let bpm = moss_project_model::Bpm::new(200.);
            session
                .edit(|e| e.add_tempo_point(ticks(16.), bpm))
                .unwrap();
            session.sharing.song_changed(&mut session.core);
        },
        |session| {
            let end = session.playhead() as Ticks + ticks(4.);
            session.set_cycle(Some((0, end)), true);
        },
    ];

    /// Without a line nobody can be told, and the old command says nothing about where the song is
    /// now. When the line is back, Ben goes where Anna is. If she is gone, he tells the room where he
    /// is.
    #[test]
    fn a_new_tempo_or_cycle_without_a_line_moves_nobody() {
        for change in WITHOUT_A_LINE {
            // The disk may need so long for a new tempo that the line is back before that.
            for (anna_plays, is_slow) in [(true, false), (true, true), (false, false)] {
                let (mut rig, play) = far_into_the_song();
                let session: &mut crate::Session = &mut rig;
                let look_after_the_room = |session: &mut crate::Session, is_connected| {
                    let (sharing, core) = (&mut session.sharing, &mut session.core);
                    sharing.room.wrong_since = Some(Instant::now() - Duration::from_secs(2));
                    let client = sharing.client.as_ref();
                    sharing.room.tick(core, client, is_connected);
                    core.engine.playhead() / BEAT
                };
                lose_the_line(session);
                session.sharing.room.waits_for = is_slow.then_some(ChangeId::MAIN);
                change(session);
                // In the cycle, he is back at an earlier beat.
                session.advance(Duration::from_secs(3));
                let here = session.playhead() / BEAT;
                assert_eq!(look_after_the_room(session, false), here);
                hear(session, Event::Connected);
                hear(session, Event::Room(play));
                assert_eq!(look_after_the_room(session, true), here);
                // Also if he changes something once more, or when the disk has answered.
                session.sharing.room.waits_for = None;
                session.sharing.song_changed(&mut session.core);
                assert!(session.sharing.room.pending.is_none(), "who is there?");

                let cycle = session.transport().active_cycle();
                hear_who_is_there(session, anna_plays.then_some(HER_BEAT));
                let beat = session.playhead() / BEAT;
                if anna_plays {
                    assert!(session.sharing.room.pending.is_none(), "she goes on");
                    assert!(beat >= 64. && (beat - here).abs() > 1., "{here}, {beat}");
                    assert_eq!(session.transport().active_cycle(), None);
                } else {
                    assert_eq!(beat, here);
                    assert_eq!(look_after_the_room(session, true), here, "no answer yet");
                    let told = what_is_told(session.sharing.client.as_ref().unwrap());
                    assert!((here..here + 3.).contains(&told.beat), "{here}, {told:?}");
                    assert_eq!(cycle_of(&told), cycle);
                }
            }
        }
    }

    /// Anna has pressed Stop while Ben had no line.
    #[test]
    fn who_has_changed_something_without_a_line_still_stops_with_the_others() {
        for change in WITHOUT_A_LINE {
            let (mut rig, play) = far_into_the_song();
            let session: &mut crate::Session = &mut rig;
            lose_the_line(session);
            change(session);
            hear(session, Event::Connected);
            let stop = Command {
                playing: false,
                number: play.number + 1,
                ..play
            };
            hear(session, Event::Room(stop));
            hear_who_is_there(session, None);
            assert!(!session.transport().playing);
            assert!(session.sharing.room.pending.is_none(), "he starts nobody");
        }
    }

    /// Anna plays where he is, and has just set this tempo, or presses Play in it.
    fn hear_of_a_tempo(session: &mut crate::Session, play: &Command, bpm: f64) -> Command {
        let now = session.sharing.client.as_ref().unwrap().server_time_us();
        let command = Command {
            beat: session.playhead() / BEAT + bpm / 60. * AHEAD as f64 / 1e6,
            bpm,
            server_time_us: now + AHEAD,
            ..*play
        };
        hear(session, Event::Room(command));
        command
    }

    /// Now her edit arrives, too.
    fn hear_a_tempo(session: &mut crate::Session, bpm: f64) {
        let bpm = moss_project_model::Bpm::new(bpm).unwrap();
        let mut anna = crate::support::Rig::new("Anna");
        anna.core.editor.take_outgoing();
        anna.edit(|e| e.set_bpm(bpm)).unwrap();
        let changes = anna.core.editor.take_outgoing().into_iter();
        let changes = changes.map(|change| moss_sharing::Change {
            id: change.id.to_bytes(),
            author: change.author.person.to_bytes(),
            bytes: change.to_bytes(),
        });
        let next = session.editor().seen() + 1;
        hear(session, Event::Changes((next..).zip(changes).collect()));
        assert_eq!(session.project().bpm(), bpm);
    }

    /// Anna sets another tempo, or presses Play in it. The room hears of it at once, but the edit has
    /// to wait for the disk of the server, and comes when both should have begun already. Then Ben
    /// goes where she is, and not she where he has waited.
    #[test]
    fn who_gets_a_new_tempo_late_goes_to_who_has_set_it() {
        // At first, a small step leads to nearly the same place in both tempos.
        for (plays_on, bpm) in [(true, 200.), (true, 125.), (false, 200.)] {
            let (mut rig, play) = far_into_the_song();
            let mut clock = moss_sharing::test_relay::Clock::start();
            let session: &mut crate::Session = &mut rig;
            if !plays_on {
                let stop = Command {
                    playing: false,
                    ..play
                };
                hear(session, Event::Room(stop));
            }
            let command = hear_of_a_tempo(session, &play, bpm);
            let late = Duration::from_millis(500);
            clock.advance(late);
            session.advance(late);

            hear_a_tempo(session, bpm);
            let (sharing, core) = (&mut session.sharing, &mut session.core);
            // Whoever waits for a tempo takes the lead after 1.5 s.
            sharing.room.wrong_since = Some(Instant::now() - Duration::from_secs(2));
            let client = sharing.client.as_ref().unwrap();
            sharing.room.tick(core, Some(client), true);
            assert!(sharing.room.pending.is_none(), "Ben takes the lead");
            let (here, tempo) = (core.engine.playhead(), core.editor.project().tempo());
            let heard = client.server_time_us() + lead(core);
            let apart = ahead(&command, here, heard, tempo) / 1e3;
            assert!(
                apart.abs() < 1.,
                "{apart} ms apart, {bpm} BPM, she plays on: {plays_on}"
            );
        }
    }

    /// The edit comes before the common start, and until then a small step has not moved Ben away.
    #[test]
    fn a_small_new_tempo_that_comes_in_time_makes_nobody_jump() {
        let (mut rig, play) = far_into_the_song();
        let mut clock = moss_sharing::test_relay::Clock::start();
        let session: &mut crate::Session = &mut rig;
        hear_of_a_tempo(session, &play, 125.);
        hear_a_tempo(session, 125.);
        let jumps = session.core.jumps;
        let until = Duration::from_micros(AHEAD as u64);
        clock.advance(until);
        session.advance(until);
        let (sharing, core) = (&mut session.sharing, &mut session.core);
        assert!(sharing.room.start.is_some());
        sharing.room.tick(core, sharing.client.as_ref(), true);
        assert!(sharing.room.start.is_none());
        assert_eq!(core.jumps, jumps, "he jumps");
    }

    /// Ben leads, and Anna, who is not in the room, sets another tempo. The server takes longer to
    /// answer than he waits before he tells the room where he is. If he told it once more meanwhile,
    /// each answer would be an old one for him, and he would go on telling it for ever.
    #[test]
    fn who_tells_the_room_of_a_tempo_waits_for_the_answer() {
        let (mut rig, play) = far_into_the_song();
        let mut clock = moss_sharing::test_relay::Clock::start();
        let session: &mut crate::Session = &mut rig;
        let mine = Command {
            controller: session.editor().me().to_bytes(),
            number: play.number + 1,
            ..play
        };
        hear(session, Event::Room(mine));
        hear_a_tempo(session, 200.);
        let mut told = Vec::new();
        for _ in 0..2 {
            let late = Duration::from_millis(600);
            clock.advance(late);
            session.advance(late);
            let (sharing, core) = (&mut session.sharing, &mut session.core);
            sharing.room.wrong_since = Some(Instant::now() - late);
            sharing.room.tick(core, sharing.client.as_ref(), true);
            told.push(sharing.room.pending.as_ref().unwrap().server_time_us);
        }
        assert_eq!(told[0], told[1], "he tells it once more");
    }

    /// Ben is 50 ms away, and waits for the next bar line. Then somebody outside the room sets a tempo.
    /// He has waited long, but not for whoever leads to tell it.
    #[test]
    fn who_waits_for_a_bar_line_still_lets_the_leader_tell_a_tempo() {
        let (mut rig, _) = far_into_the_song();
        let _clock = moss_sharing::test_relay::Clock::start();
        let session: &mut crate::Session = &mut rig;
        let away = session.playhead() + 0.1 * BEAT;
        session.core.correct_playback(away as Ticks);
        let (sharing, core) = (&mut session.sharing, &mut session.core);
        sharing.room.wrong_since = Some(Instant::now() - Duration::from_millis(300));
        sharing.room.tick(core, sharing.client.as_ref(), true);
        assert!(sharing.room.start.is_some());
        let long = Duration::from_secs(2);
        sharing.room.wrong_since = sharing.room.wrong_since.map(|since| since - long);
        hear_a_tempo(session, 200.);
        let (sharing, core) = (&mut session.sharing, &mut session.core);
        sharing.room.tick(core, sharing.client.as_ref(), true);
        assert!(sharing.room.needs_anchor);
        assert!(sharing.room.pending.is_none(), "he takes the lead at once");
    }

    /// Nobody plays, and Ben has chosen another cycle without a line. The next one is for all again.
    #[test]
    fn a_cycle_without_a_line_does_not_leave_a_room_that_rests() {
        let mut rig = connected();
        rig.follow(true);
        let session: &mut crate::Session = &mut rig;
        let stop = Command {
            playing: false,
            ..playing_at(8.)
        };
        hear(session, Event::Room(stop));
        lose_the_line(session);
        session.set_cycle(Some((0, ticks(4.))), true);
        hear(session, Event::Connected);
        hear(session, Event::Room(stop));
        hear_who_is_there(session, None);
        assert!(session.sharing.room.pending.is_none());
        session.set_cycle(Some((0, ticks(8.))), true);
        let told = what_is_told(session.sharing.client.as_ref().unwrap());
        assert_eq!((told.playing, told.cycle), (false, Some((0., 8.))));
    }

    /// Anna has told the room about a new tempo, and the line breaks before the answer. She plays on
    /// where she is, or begins if she still waits for the tempo of the others.
    #[test]
    fn a_lost_answer_about_a_new_tempo_moves_nobody() {
        for plays in [true, false] {
            let mut rig = connected();
            let session: &mut crate::Session = &mut rig;
            let command = Command {
                bpm: 60.,
                ..an_old_play(session, 100.)
            };
            let mut room = SharedPlayback {
                command: Some(command),
                is_following: true,
                ..SharedPlayback::default()
            };
            let (core, client) = (&mut session.core, session.sharing.client.as_ref().unwrap());
            if plays {
                core.play_from(ticks(64.));
            }
            room.obey(core, client.server_time_us(), None);
            let starts = core.starts;
            room.go_on(core, client);
            room.connection_lost(core);
            assert_eq!(core.starts - starts, u64::from(!plays));
            let beat = core.engine.playhead() / BEAT;
            match plays {
                true => assert_eq!(beat, 64.),
                false => assert!((119.0..125.).contains(&beat), "{beat}"),
            }
        }
    }

    #[test]
    fn only_commands_begin_another_playback() {
        let mut rig = crate::support::Rig::new("Keys");
        let core = &mut rig.core;
        let command = playing(None);
        let mut room = SharedPlayback {
            command: Some(command),
            ..SharedPlayback::default()
        };
        let now = command.server_time_us;
        room.obey(core, now, None);
        room.tick_at(core, now, None);
        assert_eq!(core.starts, 1);
        let jumps = core.jumps;
        let seam = next_seam(&command, core.editor.project(), now);
        room.start = Some(seam);
        room.tick_at(core, seam.at, None);
        room.wrong_since = Some(Instant::now() - Duration::from_secs(1));
        room.tick_at(core, seam.at + SECOND, None);
        assert_eq!(core.jumps, jumps + 2);
        assert_eq!(core.starts, 1);
        core.seek(0);
        assert_eq!(core.starts, 2);
        core.stop_playing();
        core.seek(0);
        assert_eq!(core.starts, 2);
    }

    /// On a slow line, a correction would come before the answer. That is no new start, so
    /// Capture would miss what is played after it.
    #[test]
    fn play_right_after_stop_waits_for_its_answer() {
        let mut rig = crate::support::Rig::new("Ben");
        rig.share().unwrap();
        let session: &mut crate::Session = &mut rig;
        let client = session.sharing.client.as_ref().unwrap();
        let core = &mut session.core;
        let now = client.server_time_us();
        let old = Command {
            server_time_us: now - SECOND,
            ..playing(None)
        };
        let mut room = SharedPlayback::default();
        room.wait(core);
        room.handle(core, client, old);
        room.tick_at(core, now, None);
        let starts = core.starts;
        assert!(room.stop(core, Some(client)));
        assert!(room.play(core, Some(client), 0));
        room.wrong_since = Some(Instant::now() - Duration::from_secs(1));
        room.tick_at(core, now + SECOND, None);
        assert!(!core.transport.playing);

        // The music from before Stop would be at the very same place.
        let at = room.pending.as_ref().unwrap().server_time_us;
        let answer = Command {
            controller: core.editor.me().to_bytes(),
            beat: position(&old, at, &TempoMap::default()) / BEAT,
            server_time_us: at,
            ..old
        };
        room.handle(core, client, answer);
        room.tick_at(core, at, None);
        assert!(core.transport.playing);
        assert_eq!(core.starts, starts + 1);
    }

    /// Each command is for 300 ms ahead. The tempo of the song arrives after it.
    #[test]
    fn another_tempo_or_cycle_is_no_new_playback_but_a_seek_is() {
        let on = Some((0., 4.));
        for (from, before, bpm, cycle, beat, wait, is_new) in [
            (4., None, 200., None, 5., AHEAD, false),
            (4., None, 60., None, 4.3, AHEAD, false),
            (3.44, None, 125., on, 0.065, AHEAD, false),
            // Late, and played on with the old tempo.
            (4.8, None, 60., None, 4.3, -100_000, false),
            // The old cycle has jumped once more.
            (0.1, on, 120., None, 4.5, 200_000, false),
            (4., None, 120., None, 4.4, AHEAD, true),
            (4., None, 120., None, 12., AHEAD, true),
            (4., None, 200., None, 12., AHEAD, true),
        ] {
            for corrects in [false, true] {
                let mut rig = crate::support::Rig::new("Keys");
                let old = Command {
                    beat: from,
                    ..playing(before)
                };
                let now = old.server_time_us;
                rig.core.play_from(ticks(from));
                let mut room = SharedPlayback {
                    command: Some(Command {
                        beat,
                        bpm,
                        cycle,
                        server_time_us: now + wait,
                        ..old
                    }),
                    start: corrects.then(|| next_seam(&old, rig.project(), now)),
                    ..SharedPlayback::default()
                };
                let starts = rig.core.starts;
                room.obey(&mut rig.core, now, Some(old));
                let bpm = moss_project_model::Bpm::new(bpm).unwrap();
                rig.edit(|e| e.set_bpm(bpm)).unwrap();
                room.tick_at(&mut rig.core, now + AHEAD, None);
                assert_eq!(rig.core.starts > starts, is_new, "{from} {bpm:?} {beat}");
                assert_eq!(room.start, None);
            }
        }
    }

    #[test]
    fn a_short_seek_behind_a_tempo_change_of_the_song_is_a_new_playback() {
        let mut rig = crate::support::Rig::new("Keys");
        rig.edit(|e| e.add_tempo_point(ticks(4.), moss_project_model::Bpm::new(60.)))
            .unwrap();
        let old = Command {
            beat: 0.,
            ..playing(None)
        };
        let now = old.server_time_us + 2_250_000;
        rig.core.play_from(ticks(4.25));
        let mut room = SharedPlayback {
            command: Some(Command {
                beat: 5.,
                bpm: 60.,
                server_time_us: now + AHEAD,
                ..old
            }),
            ..SharedPlayback::default()
        };
        room.obey(&mut rig.core, now, Some(old));
        assert!(!room.start.unwrap().is_correction);
    }

    #[test]
    fn a_late_correction_does_not_leave_a_permanent_gap() {
        let mut rig = crate::support::Rig::new("Ben");
        let command = playing(Some((4.0, 5.0)));
        let mut room = SharedPlayback {
            command: Some(command),
            is_in_step: true,
            ..SharedPlayback::default()
        };
        let now = command.server_time_us;
        rig.core.set_cycle(cycle_of(&command), true);
        rig.core.play_from(ticks(4.05)); // 25 ms ahead.
        room.wrong_since = Some(Instant::now() - Duration::from_secs(1));
        room.tick_at(&mut rig.core, now, None);
        let seam = room.start.unwrap();
        // A busy main thread misses the scheduled jump by 25 ms.
        let heard = seam.at + 25_000;
        let at = heard - lead(&rig.core);
        room.tick_at(&mut rig.core, at, None);
        let gap = ahead(&command, rig.playhead(), heard, &TempoMap::default());
        assert!(gap.abs() < 1_000.0, "{gap} us");
    }

    /// 25 ms ahead of the room, in a cycle of half a minute.
    fn waits_for_the_cycle_to_wrap() -> (crate::support::Rig, SharedPlayback, Command) {
        let mut rig = crate::support::Rig::new("Ben");
        let command = playing(Some((4.0, 68.0)));
        let mut room = SharedPlayback {
            command: Some(command),
            ..SharedPlayback::default()
        };
        rig.core.play_from(ticks(4.05));
        room.obey(&mut rig.core, command.server_time_us, None);
        room.wrong_since = Some(Instant::now() - Duration::from_secs(1));
        room.tick_at(&mut rig.core, command.server_time_us, None);
        assert!(room.start.unwrap().is_correction);
        assert_eq!(room.wrong_since, None);
        (rig, room, command)
    }

    /// The room has gone on for five seconds and this computer has not. `last` is what happens
    /// while the gap lasts. Returns how far this computer is ahead then.
    fn after_a_long_dropout(last: impl FnOnce(&mut SharedPlayback)) -> (SharedPlayback, f64) {
        let (mut rig, mut room, command) = waits_for_the_cycle_to_wrap();
        let (start, now) = (room.start, command.server_time_us + 5 * SECOND);
        room.tick_at(&mut rig.core, now, None);
        // One measurement is not enough.
        assert_eq!((room.start, rig.playhead()), (start, ticks(4.05) as f64));
        room.wrong_since = Some(Instant::now() - Duration::from_secs(1));
        last(&mut room);
        room.tick_at(&mut rig.core, now, None);
        let heard = now + lead(&rig.core);
        let gap = ahead(&command, rig.playhead(), heard, &TempoMap::default());
        (room, gap)
    }

    #[test]
    fn who_falls_far_behind_catches_up_before_the_cycle_wraps() {
        let (room, gap) = after_a_long_dropout(|_| {});
        assert!(gap.abs() < 1_000.0, "{gap} us");
        assert_eq!(room.start, None);
    }

    #[test]
    fn a_play_on_its_way_to_the_room_comes_before_catching_up() {
        let (room, gap) = after_a_long_dropout(|room| {
            room.pending = Some(Pending {
                server_time_us: 0,
                until: Instant::now() + NO_ANSWER,
                play: Some(ticks(8.0)),
            });
        });
        assert!(gap < -4_000_000.0, "{gap} us");
        assert!(room.start.is_some());
    }

    #[test]
    fn a_small_gap_still_waits_for_the_cycle_to_wrap() {
        let (mut rig, mut room, _) = waits_for_the_cycle_to_wrap();
        let seam = room.start.unwrap();
        room.wrong_since = Some(Instant::now() - Duration::from_secs(1));
        let here = ticks(67.75) as f64;
        rig.core.correct_playback(here as Ticks);
        room.tick_at(&mut rig.core, seam.at - 100_000, None);
        assert_eq!((room.start, rig.playhead()), (Some(seam), here));
    }

    #[test]
    fn even_a_short_cycle_has_a_correction_point() {
        let project = Project::default();
        // At 120 bpm this loop takes 80 ms. A listener can be 40 ms out.
        let command = playing(Some((4.0, 4.16)));
        let now = command.server_time_us;
        let start = next_seam(&command, &project, now);
        assert_eq!(start.tick, ticks(4.0));
        assert!((100_000..=180_000).contains(&(start.at - now)));
    }

    #[test]
    fn nonsense_from_others_is_harmless() {
        let command = Command {
            beat: -1e300,
            server_time_us: i64::MIN,
            bpm: 1e-300,
            cycle: Some((f64::MAX, f64::INFINITY)),
            ..playing(None)
        };
        assert_eq!(cycle_of(&command), None);
        assert!((0.0..=MAX_TIME as f64).contains(&position(
            &command,
            i64::MAX,
            &TempoMap::default()
        )));
        assert_eq!(ticks(command.beat), 0);
    }
}
