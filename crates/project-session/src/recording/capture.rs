//! The last playback, kept only here. At capture it goes through the same takes as Record.
//!
//! It begins anew at R, and with Autopunch it goes on during the recording. A capture afterwards
//! makes one take of each stretch that the punch has left out.

use std::cmp::Ordering;
use std::collections::{BTreeMap, VecDeque};

use moss_audio_engine::{Heard, NoteKind};
use moss_project_model::{ClipId, EditError, Editor, Ticks, TrackId};

use super::notes::{EARLY, SHORTEST};
use super::punch::Punch;
use super::{Beginning, HeldMidiInput, NoteTake, Played, Recording, notes};
use crate::session::job_edit;
use crate::state::Core;
use crate::wording::CAPTURE_KEY;
use crate::{AgentEdit, SessionError};

/// In a shared song one track of this must fit into [`moss_sharing::MAX_CHANGE`], also if
/// it is all pitch bend.
pub(super) const LIMIT: usize = 100_000;

type Cycle = Option<(Ticks, Ticks)>;

/// A pass and a tick.
pub(super) type Spot = (u32, f64);

fn spot(heard: Heard) -> Spot {
    (heard.pass, heard.tick)
}

#[derive(Clone)]
enum Entry {
    Played {
        played: Played,
        /// Empty for releases, which go to every track.
        tracks: Vec<TrackId>,
    },
    Looked {
        heard: Heard,
        cycle: Cycle,
    },
}

impl Entry {
    fn heard(&self) -> Heard {
        match self {
            Self::Played { played, .. } => played.heard.unwrap_or_default(),
            Self::Looked { heard, .. } => *heard,
        }
    }

    fn is_attack(&self) -> bool {
        matches!(self, Self::Played { played, .. } if matches!(played.kind, NoteKind::On { .. }))
    }
}

/// What a punch has recorded in one pass.
struct Taken {
    /// Attacks a little before the range belong to it as well.
    early: Spot,
    from: Spot,
    to: Spot,
}

#[derive(Default)]
pub(super) struct Capture {
    log: VecDeque<Entry>,
    before: BTreeMap<TrackId, HeldMidiInput>,
    names: BTreeMap<TrackId, String>,
    starts: u64,
    seeks: u64,
    starts_at: Heard,
    ends_at: Heard,
    first_cycle: Cycle,
    cycle: Cycle,
    /// Jumps made by the room instead of by the cycle.
    extra: u32,
    last_jump: u64,
    /// Only a new start goes on after Stop. Until then, a take can be heard from rest, also
    /// while the transport waits for the room to start.
    is_over: bool,
    is_cut: bool,
    /// The range in which instruments were recorded since R, the entry that R has found, and
    /// where the recording ended.
    pub(super) punch: Option<(Punch, Spot, Heard)>,
    /// What a punch had left out when the room stepped back into its range.
    done: Vec<Self>,
    /// The edges of what the punch has recorded before and after this stretch.
    room: [Option<Spot>; 2],
    /// Whether a recording has begun this playback, so that it can still count in.
    pub(super) after_count_in: bool,
    #[cfg(test)]
    pub(super) limit: Option<usize>,
}

impl Capture {
    fn begin(&mut self, core: &Core, hands: &BTreeMap<TrackId, HeldMidiInput>) {
        self.log.clear();
        self.names.clear();
        self.before.clone_from(hands);
        self.before.retain(|&track, _| has_instrument(core, track));
        self.starts = core.starts;
        self.seeks = core.engine.seeks();
        self.starts_at = Heard::default();
        self.ends_at = Heard::default();
        self.first_cycle = core.transport.active_cycle();
        self.cycle = self.first_cycle;
        self.extra = 0;
        self.last_jump = 0;
        self.is_over = false;
        self.is_cut = false;
        if !core.transport.recording {
            self.punch = None;
        }
        self.done.clear();
    }

    /// Whether what is played now gets into the log.
    pub(super) fn runs(core: &Core) -> bool {
        core.transport.playing && (!core.transport.recording || core.mix.punch.is_some())
    }

    pub(super) fn punch_out(&mut self) {
        if let Some((.., end)) = &mut self.punch {
            *end = self.ends_at;
        }
    }

    /// The next capture inherits controllers, but no key that was recorded already.
    pub(super) fn reset(&mut self, core: &Core, hands: &BTreeMap<TrackId, HeldMidiInput>) {
        self.begin(core, hands);
        self.before.values_mut().for_each(HeldMidiInput::clear_keys);
        if core.transport.playing
            && let Some(heard) = core.engine.heard_at(core.engine.host_time())
            && heard.playing
            && heard.seeks == self.seeks
            && !self.in_count_in(core, heard)
        {
            self.starts_at = heard;
            self.ends_at = heard;
        }
    }

    pub(super) fn look(
        &mut self,
        core: &Core,
        hands: &BTreeMap<TrackId, HeldMidiInput>,
        live_tracks: &[TrackId],
        auditioned: Option<TrackId>,
    ) {
        if core.transport.recording && core.mix.punch.is_none() {
            return;
        }
        if self.starts != core.starts {
            self.after_count_in &= core.transport.recording;
            self.begin(core, hands);
            for (&track, held) in &mut self.before {
                if auditioned == Some(track) || !live_tracks.contains(&track) {
                    held.clear_keys();
                }
                if held.has_keys()
                    && let Some(t) = core.editor.project().track(track)
                {
                    self.names.insert(track, t.name.clone());
                }
            }
        }
        self.is_over |= !core.transport.playing;
        if self.is_over {
            return;
        }
        let Some(heard) = core.engine.heard_at(core.engine.host_time()) else {
            return;
        };
        if !heard.playing || heard.seeks < self.seeks || self.in_count_in(core, heard) {
            return;
        }
        self.position(core, heard);
    }

    /// The count-in goes on when a recording ends during it. What was played there is
    /// treated like what came before Play.
    fn in_count_in(&self, core: &Core, heard: Heard) -> bool {
        self.after_count_in
            && heard.seeks == self.seeks
            && heard.pass == 0
            && heard.tick < core.started_at as f64
    }

    fn position(&mut self, core: &Core, mut heard: Heard) {
        let cycle = core.transport.active_cycle();
        self.count_pass(&mut heard, cycle);
        if spot(heard) < spot(self.ends_at)
            && let Some((punch, _, end)) = self.punch
            && end.playing
            && heard.seeks > end.seeks
            && heard.tick < punch.right as f64
        {
            self.step_back();
        }
        let idle = self.log.is_empty() && !self.before.values().any(HeldMidiInput::has_keys);
        if !self.ends_at.playing || idle {
            self.starts_at = heard;
            if !idle {
                self.starts_at.tick = core.started_at as f64;
            }
            self.first_cycle = cycle;
        } else if heard.pass != self.ends_at.pass || cycle != self.cycle {
            self.push(Entry::Looked { heard, cycle });
        }
        self.ends_at = heard;
        self.cycle = cycle;
    }

    /// The room has gone back into the range after the recording. What is played there now is
    /// another performance.
    fn step_back(&mut self) {
        if let Some(parts) = self.split() {
            self.done = parts;
            for entry in self.log.drain(..) {
                if let Entry::Played { played, tracks } = entry {
                    fold(&mut self.before, &played, &tracks);
                }
            }
            self.before.values_mut().for_each(HeldMidiInput::clear_keys);
            self.ends_at = Heard::default();
        }
        self.punch = None;
    }

    fn count_pass(&mut self, heard: &mut Heard, cycle: Cycle) {
        let last = self.ends_at;
        heard.pass += self.extra;
        if heard.seeks > last.seeks
            && last.playing
            && heard.pass == last.pass
            && let Some((start, end)) = cycle
            && last.tick - heard.tick > (end - start) as f64 / 2.
        {
            self.extra += 1;
            self.last_jump = heard.seeks;
            heard.pass += 1;
        }
    }

    /// A release has no destination of its own.
    pub(super) fn play(&mut self, core: &Core, played: &Played, tracks: Option<&[TrackId]>) {
        if self.is_over {
            return;
        }
        if let NoteKind::Control { controller, .. } = played.kind
            && controller >= 120
        {
            return;
        }
        let mut played = *played;
        let old = played
            .heard
            .is_some_and(|h| h.seeks < self.seeks || self.in_count_in(core, h));
        let mut heard_by = Vec::new();
        if let Some(tracks) = tracks {
            if !old && played.heard.is_none_or(|h| !h.playing) {
                return;
            }
            for &track in tracks {
                if has_instrument(core, track)
                    && let Some(t) = core.editor.project().track(track)
                {
                    self.names.entry(track).or_insert_with(|| t.name.clone());
                    heard_by.push(track);
                }
            }
            if heard_by.is_empty() {
                return;
            }
        }
        if old || self.names.is_empty() {
            fold(&mut self.before, &played, &heard_by);
            if self.log.is_empty() && self.before.values().any(HeldMidiInput::has_keys) {
                self.starts_at.tick = core.started_at as f64;
            }
            return;
        }
        if let Some(heard) = played.heard.as_mut().filter(|h| h.playing) {
            if !self.ends_at.playing || heard.seeks > self.ends_at.seeks {
                self.position(core, *heard);
            }
            heard.pass += self.extra - u32::from(heard.seeks < self.last_jump);
            // A key can have waited in the queue across a jump or behind another keyboard,
            // and the room can step back.
            if (heard.pass, heard.tick) < (self.starts_at.pass, self.starts_at.tick) {
                self.starts_at = *heard;
            }
        } else if self.ends_at.playing {
            // On a stalled output a take uses its last look. We skip most looks.
            played.heard = Some(self.ends_at);
        }
        self.push(Entry::Played {
            played,
            tracks: heard_by,
        });
    }

    fn push(&mut self, entry: Entry) {
        let limit = LIMIT;
        #[cfg(test)]
        let limit = self.limit.unwrap_or(limit);
        self.log.push_back(entry);
        if self.log.len() <= limit {
            return;
        }
        self.is_cut = true;
        match self.log.pop_front().unwrap() {
            Entry::Played { played, tracks } => {
                fold(&mut self.before, &played, &tracks);
                if let Some(heard) = played.heard.filter(|h| h.playing) {
                    self.starts_at = heard;
                }
            }
            Entry::Looked { heard, cycle } => {
                self.starts_at = heard;
                self.first_cycle = cycle;
            }
        }
    }

    fn takes(&self, core: &Core) -> Vec<NoteTake> {
        if !self.ends_at.playing {
            return Vec::new();
        }
        let parts = self.split();
        let last = parts.as_deref().unwrap_or(std::slice::from_ref(self));
        let takes = self.done.iter().chain(last).flat_map(|part| {
            let tracks = part.names.iter();
            tracks.filter_map(|(&track, name)| part.take(core, track, name))
        });
        takes.collect()
    }

    /// What the punch has recorded, pass by pass.
    fn taken(&self) -> Vec<Taken> {
        let Some((Punch { left, right }, entry, stopped)) = self.punch else {
            return Vec::new();
        };
        let first = self.starts_at.pass;
        // The log begins with what is played first. The punch has recorded since its entry, or
        // since this pass has begun. The cycle can have moved since then.
        let start = match first.cmp(&entry.0) {
            Ordering::Less => self.starts_at.tick,
            Ordering::Equal => entry.1,
            Ordering::Greater => {
                let start = self.first_cycle.map_or(0., |(start, _)| start as f64);
                start.min(self.starts_at.tick)
            }
        };
        let mut passes = vec![(start, f64::INFINITY)];
        let mut last = self.first_cycle;
        for looked in &self.log {
            let Entry::Looked { heard, cycle } = looked else {
                continue;
            };
            if spot(stopped) < spot(*heard) {
                break;
            }
            last = cycle.or(last);
            let Some((start, end)) = last else { continue };
            while first + (passes.len() as u32) <= heard.pass {
                passes.last_mut().unwrap().1 = end as f64;
                passes.push((start as f64, f64::INFINITY));
            }
        }
        let mut taken = Vec::new();
        for (i, &(start, end)) in passes.iter().enumerate() {
            let pass = first + i as u32;
            let mut from = start.max(left as f64);
            let to = (pass, end.min(right as f64));
            if pass == entry.0 {
                // The take keeps it when the cycle moves.
                from = from.max(entry.1);
            }
            let to = if spot(stopped) < to {
                spot(stopped)
            } else {
                to
            };
            // Rounded as in `NoteTake::place`, so that both agree.
            let has_room = (pass, from + SHORTEST as f64) <= (to.0, to.1.round());
            // So much before the range, also across the jump.
            let before = |by: f64| match i.checked_sub(1).filter(|_| from - start <= by) {
                Some(last) => (pass - 1, passes[last].1 - (by - (from - start))),
                None => (pass, from - by),
            };
            let (early, from) = (before(EARLY as f64), before(0.));
            if has_room {
                taken.push(Taken { early, from, to });
            }
        }
        taken
    }

    /// One performance for each stretch that the punch has left out. `None` if it has recorded
    /// nothing.
    fn split(&self) -> Option<Vec<Self>> {
        let taken = self.taken();
        if taken.is_empty() {
            return None;
        }
        let mut entries = Vec::new();
        entries.resize_with(taken.len() + 1, Vec::new);
        for entry in &self.log {
            let at = spot(entry.heard());
            let i = taken.partition_point(|t| t.to <= at);
            let is_taken = taken.get(i).is_some_and(|t| match entry.is_attack() {
                true => t.early <= at,
                false => t.from <= at,
            });
            entries[i].push((entry, is_taken));
        }
        let place = |(pass, tick)| Heard {
            pass,
            tick,
            ..self.ends_at
        };
        let mut before = self.before.clone();
        let mut cycle = self.first_cycle;
        let mut stretches = Vec::new();
        for (i, entries) in entries.into_iter().enumerate() {
            let last = i.checked_sub(1).map(|i| taken[i].to);
            let next = taken.get(i).map(|t| t.from);
            let mut part = Self {
                before: before.clone(),
                names: self.names.clone(),
                starts_at: last.map_or(self.starts_at, place),
                ends_at: next.map_or(self.ends_at, place),
                first_cycle: cycle,
                cycle,
                room: [last, next],
                ..Self::default()
            };
            let mut pass = part.starts_at.pass;
            for (entry, is_taken) in entries {
                match entry {
                    Entry::Played { played, tracks } => fold(&mut before, played, tracks),
                    Entry::Looked { heard, cycle: now } => {
                        cycle = *now;
                        // The jump into the range ends this stretch.
                        if !is_taken || heard.pass > pass {
                            part.cycle = cycle;
                        }
                        pass = heard.pass;
                    }
                }
                if !is_taken {
                    part.log.push_back(entry.clone());
                }
            }
            before.values_mut().for_each(HeldMidiInput::clear_keys);
            if spot(part.starts_at) < spot(part.ends_at) {
                stretches.push(part);
            }
        }
        Some(stretches)
    }

    fn take(&self, core: &Core, track: TrackId, name: &str) -> Option<NoteTake> {
        let project = core.editor.project();
        let hands = self.before.get(&track).cloned().unwrap_or_default();
        let new = |heard: Heard| {
            let beginning = Beginning {
                track,
                track_name: project.track(track).map_or(name, |t| &t.name).to_owned(),
                from: heard.tick.round() as Ticks,
                punch: None,
                starts_at: None,
                first_pass: heard.pass,
                waits_for_old: false,
                grid: core.preferences.input_quantize,
                overlapping: core.preferences.overlapping_midi,
            };
            NoteTake::new(beginning, project.bars().clone(), &hands)
        };
        let mut all = new(self.starts_at);
        let through = self.replay(&mut all, self.starts_at.pass, self.log.len());
        let (pass, from) = all.first_played()?;
        drop(all);
        let mut take = new(Heard {
            pass,
            tick: from as f64,
            ..self.starts_at
        });
        self.replay(&mut take, pass, through);
        // The cycle at the end of this pass decides where the grid puts the last note.
        let last = through.checked_sub(1).map(|i| self.log[i].heard().pass);
        let rest = self.log.iter().skip(through);
        for entry in rest.take_while(|entry| Some(entry.heard().pass) == last) {
            if let Entry::Looked { cycle, .. } = entry {
                take.look(None, 0., *cycle);
            }
        }
        // A pass that a punch ends was not cut off by Stop.
        let cycling = self.cycle.is_some() && self.room[1].is_none();
        take.ended_at(spot(self.ends_at), cycling, self.room);
        (!take.is_empty()).then_some(take)
    }

    /// Returns how much of the log this track needs. Releases for other instruments
    /// and empty passes at the end must not cover up any of the old take.
    fn replay(&self, take: &mut NoteTake, pass: u32, through: usize) -> usize {
        let mut held = self.before.get(&take.track).cloned().unwrap_or_default();
        let mut last = 0;
        take.look(None, 0., self.first_cycle);
        for (i, entry) in self.log.iter().take(through).enumerate() {
            match entry {
                Entry::Looked { heard, cycle } => {
                    let now = (heard.pass >= pass).then_some(*heard);
                    take.look(now, heard.tick, *cycle);
                }
                Entry::Played { played, tracks } => {
                    if tracks.contains(&take.track) || tracks.is_empty() && held.releases(played) {
                        take.play(played);
                        held.play(played);
                        last = i + 1;
                    }
                }
            }
        }
        if held.held() {
            take.look(Some(self.ends_at), self.ends_at.tick, self.cycle);
            self.log.len()
        } else {
            last
        }
    }
}

fn fold(before: &mut BTreeMap<TrackId, HeldMidiInput>, played: &Played, tracks: &[TrackId]) {
    if tracks.is_empty() {
        for held in before.values_mut() {
            held.play(played);
        }
    } else {
        for &track in tracks {
            before.entry(track).or_default().play(played);
        }
    }
}

fn has_instrument(core: &Core, track: TrackId) -> bool {
    core.editor
        .project()
        .instrument(track)
        .is_some_and(|slot| core.editor.slot_locked_by(slot.id).is_none())
}

impl Recording {
    pub(crate) fn capture_midi(
        &mut self,
        core: &mut Core,
        by: Option<AgentEdit>,
    ) -> Result<Vec<ClipId>, SessionError> {
        let mut takes = self.capture.takes(core);
        if takes.is_empty() {
            return Err(SessionError::say(format!(
                "Nothing to capture. Play a software instrument while the song plays, \
                 then press {CAPTURE_KEY}.",
            )));
        }
        let mut tracks: Vec<_> = takes.iter().map(|take| take.track).collect();
        tracks.sort_unstable();
        tracks.dedup();
        let shared = notes::shared_sources(
            core.editor.project(),
            &tracks,
            core.preferences.overlapping_midi,
        );
        for take in &mut takes {
            take.shared = shared.get(&take.track).cloned().unwrap_or_default();
        }
        let land = |editor: &mut Editor| -> Result<_, EditError> {
            let mut clips = Vec::new();
            // Of a track that is gone all takes go to the same new one.
            let mut usable = BTreeMap::new();
            for take in &mut takes {
                let track = match usable.get(&take.track) {
                    Some(track) => *track,
                    None => take.usable_track(editor)?,
                };
                usable.insert(take.track, track);
                take.track = track;
                clips.extend(take.land(editor)?);
            }
            #[cfg(test)]
            if self.disk_is_full {
                return Err(EditError::Disk(std::io::ErrorKind::StorageFull.into()));
            }
            Ok(clips)
        };
        let clips = match by {
            Some(mut by) => {
                // The model uses the label to rescue notes after a concurrent deletion.
                by.label = "Record".into();
                job_edit(&mut core.editor, Some(&by), &by.label, land)
            }
            None => core.editor.group("Record", land),
        }?;
        // There is no safety copy, so the disk should have it soon.
        self.copies.landed(core, None, None);
        // The player may have switched instruments since the last note.
        let is_live = |id| self.live_tracks.contains(&id);
        let project = core.editor.project();
        let stack = (core.mix.selected).filter(|&id| project.descendants(id).any(is_live));
        for track in self.live_tracks.iter().copied().chain(stack) {
            if !tracks.contains(&track) {
                tracks.push(track);
            }
        }
        Self::recorded(core, tracks, &clips);
        if self.capture.is_cut {
            core.notice("You played for so long that only the newest part was captured.");
        }
        self.capture.after_count_in = false;
        self.capture.reset(core, &self.hands);
        Ok(clips)
    }
}
