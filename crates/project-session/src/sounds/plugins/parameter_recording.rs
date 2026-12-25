//! The plug-in supplies times on the host clock. Keep the ride on the song
//! clock until the hand lets go, then let the model place its points.

use std::collections::BTreeMap;

use moss_audio_engine::{Heard, host_time_from_nanos};
use moss_plugin_host::ParameterEdit;
use moss_project_model::{
    Automated, Clip, ClipId, Editor, MAX_TIME, Project, SlotId, Ticks, TrackId,
};

use super::{LoadedPlugin, Reply, answer};
use crate::automation::{Pass, RAMP, TOLERANCE};
use crate::state::Core;
use crate::{AutomationMode, SessionError};

mod recovery;

#[derive(Default)]
pub(in crate::sounds) struct PluginAutomation {
    rides: BTreeMap<u32, Ride>,
    returns: Vec<(u32, f64)>,
    reading: Option<(Vec<u32>, Reply<Vec<f64>>)>,
    /// A refusal or a hand move leaves no value to put back.
    prepared: BTreeMap<u32, Option<f64>>,
    before_take: BTreeMap<u32, f64>,
    /// What the take that is heard now moves.
    in_take: Vec<u32>,
}

/// Lives with the take, independently of the plug-in processes.
pub(crate) struct RecordedAutomation {
    pub track: TrackId,
    finished: Vec<Ride>,
    saved: usize,
    next: usize,
}

impl RecordedAutomation {
    pub fn new(track: TrackId) -> Self {
        Self {
            track,
            finished: Vec::new(),
            saved: 0,
            next: 0,
        }
    }

    /// Returns the regions that have it now, and what to tell about it.
    pub fn land(&self, editor: &mut Editor) -> (Vec<ClipId>, Vec<String>) {
        let (mut clips, mut notices) = (Vec::new(), Vec::new());
        let mut outside = false;
        for ride in &self.finished {
            let project = editor.project();
            if project.track(self.track).is_none() || project.track_of(ride.of) != Some(self.track)
            {
                outside = true;
                continue;
            }
            let regions: Vec<_> = project
                .clips_on(self.track)
                .filter(|c| !c.muted && c.pinned.is_none() && c.sound_from == self.track)
                .collect();
            outside |= ride.passes.iter().any(|pass| {
                pass.points.iter().any(|(tick, _)| {
                    !(regions.iter()).any(|c| (c.start..c.repeats_until).contains(tick))
                })
            });
            // Which of them the ride gets into depends on what lies on top and on who may
            // change what. See what has changed instead.
            let reached = regions.into_iter().filter(|c| {
                let mut passes = ride.passes.iter();
                passes.any(|pass| c.start <= pass.last() && pass.start < c.repeats_until)
            });
            // The parts of a region that was split share a source, but not what they play of it.
            let played = |project: &Project, clip: &Clip| -> Vec<_> {
                let range = clip.source_start..clip.source_end;
                let controls = project.controls(clip.source);
                let played = controls.iter().filter(|c| range.contains(&c.tick));
                played.copied().collect()
            };
            let reached: Vec<_> = reached.map(|c| (c.clone(), played(project, c))).collect();
            // A removed or locked plug-in must never cost the musician the notes.
            notices.extend(ride.write(editor));
            for (clip, before) in reached {
                if played(editor.project(), &clip) != before {
                    clips.push(clip.id);
                }
            }
        }
        if outside {
            notices.push("Some automation was skipped because there was no MIDI region there. Add a MIDI region or choose a time inside one.".to_owned());
        }
        (clips, notices)
    }
}

struct Ride {
    cycle: Option<(Ticks, Ticks)>,
    began: moss_project_model::AutomationPass,
    track: TrackId,
    of: Automated,
    mode: AutomationMode,
    jumps: u64,
    fixed: Option<f64>,
    value: Option<f64>,
    // Some plug-ins only send moves. Count half a second on the engine's clock.
    deadline: Option<u64>,
    latched_until: Option<Ticks>,
    pass: u32,
    passes: Vec<Pass>,
    stopped: Option<Ticks>,
    logged: Option<recovery::Logged>,
}

fn mode(core: &Core, track: TrackId, time: u64) -> AutomationMode {
    if core.private_at(time)
        || core
            .editor
            .project()
            .track(track)
            .is_none_or(|t| t.ignores_automation)
    {
        return AutomationMode::Read;
    }
    core.mix.modes.get(&track).copied().unwrap_or_default()
}

fn position(core: &Core, time: u64) -> Heard {
    let mut at = core.engine.heard_at(time).unwrap_or_else(|| Heard {
        tick: core.engine.playhead(),
        pass: 0,
        playing: core.transport.playing,
    });
    if core.private_at(time) {
        at.playing = false;
    }
    at
}

impl PluginAutomation {
    pub fn prepare_take(&mut self, plugin: &dyn LoadedPlugin, mut ids: Vec<u32>) -> bool {
        self.in_take.clone_from(&ids);
        ids.retain(|id| !self.before_take.contains_key(id) && !self.prepared.contains_key(id));
        if ids.is_empty() {
            return true;
        }
        if self
            .reading
            .as_ref()
            .is_some_and(|(asked, _)| *asked != ids)
        {
            self.reading = None;
        }
        let (asked, reply) = self.reading.get_or_insert_with(|| {
            let reply = plugin.parameter_values(&ids);
            (ids, reply)
        });
        let Some(result) = answer(reply) else {
            return false;
        };
        let mut values = result.unwrap_or_default().into_iter();
        for &id in asked.iter() {
            self.prepared.entry(id).or_insert(values.next());
        }
        self.reading = None;
        true
    }

    pub fn end_take(&mut self, played: bool) -> bool {
        self.reading = None;
        self.in_take.clear();
        for (id, value) in std::mem::take(&mut self.prepared) {
            if played && let Some(value) = value {
                self.before_take.entry(id).or_insert(value);
            }
        }
        !self.before_take.is_empty()
    }

    pub fn moved(&mut self, id: u32) {
        self.before_take.remove(&id);
        let pending = self
            .reading
            .as_ref()
            .is_some_and(|(ids, _)| ids.contains(&id));
        if pending || self.prepared.contains_key(&id) {
            self.prepared.insert(id, None);
        }
    }

    pub fn return_after_take(&mut self, project: &Project, slot: SlotId) {
        let mut before = std::mem::take(&mut self.before_take);
        for &id in &self.in_take {
            self.before_take.extend(before.remove_entry(&id));
        }
        for (id, value) in before {
            if project.curve(Automated::Parameter(slot, id)).is_none() && !self.held(id) {
                self.returns.push((id, value));
            }
        }
    }

    /// The settings have something of a take that is only listened to.
    pub fn is_auditioned(&self) -> bool {
        !self.prepared.is_empty() || !self.before_take.is_empty()
    }

    pub fn held(&self, id: u32) -> bool {
        self.rides.contains_key(&id)
    }

    pub fn in_hand(&self, id: u32) -> bool {
        self.rides
            .get(&id)
            .is_some_and(|r| r.latched_until.is_none())
    }

    pub fn writing(&self, id: u32) -> Option<&[(Ticks, f64)]> {
        Some(&self.rides.get(&id)?.passes.last()?.points)
    }

    pub fn let_go(&mut self, core: &mut Core, slot: SlotId, id: u32, time: u64, cancel: bool) {
        if !cancel {
            self.edit(core, slot, time, ParameterEdit::Released(id), None);
            return;
        }
        if let Some(ride) = self.rides.get_mut(&id) {
            ride.stopped = None;
            if ride.passes.is_empty() {
                // Cancelling a stopped touch also returns to the curve in writing modes.
                ride.mode = AutomationMode::Read;
                if core.editor.project().heard_curve(ride.of).is_none()
                    && let Some(fixed) = ride.fixed
                {
                    self.returns.push((id, fixed));
                }
            }
        }
        self.finish(core, id);
    }

    pub fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.rides.keys().copied()
    }

    pub fn take_returns(&mut self) -> Vec<(u32, f64)> {
        std::mem::take(&mut self.returns)
    }

    pub fn edit(
        &mut self,
        core: &mut Core,
        slot: SlotId,
        time: u64,
        edit: ParameterEdit,
        fixed: Option<f64>,
    ) {
        let at = position(core, time);
        let (id, moved) = match edit {
            ParameterEdit::Released(id) => return self.release(core, id, at),
            ParameterEdit::Touched(id) => (id, None),
            ParameterEdit::Moved(id, value) => (id, Some(value)),
        };
        // The child may send a whole queue after the UI has been busy.
        // Two isolated moves in that queue are still separate gestures.
        if let Some(deadline) = self
            .rides
            .get(&id)
            .and_then(|r| r.deadline)
            .filter(|t| *t <= time)
        {
            self.release(core, id, position(core, deadline));
        }
        if core.private_at(time)
            && self
                .rides
                .get(&id)
                .is_some_and(|ride| ride.mode != AutomationMode::Read)
        {
            self.finish(core, id);
        }
        let project = core.editor.project();
        let Some(track) = project.slot(slot).and_then(|s| project.track(s.track)) else {
            return;
        };
        self.returns.retain(|(parameter, _)| *parameter != id);
        let implicit = moved.is_some()
            && self
                .rides
                .get(&id)
                .is_none_or(|r| r.deadline.is_some() || r.latched_until.is_some());
        let ride = self.rides.entry(id).or_insert_with(|| Ride {
            cycle: core.transport.active_cycle(),
            jumps: core.jumps,
            pass: at.pass,
            ..Ride::new(
                &core.editor,
                track.id,
                Automated::Parameter(slot, id),
                mode(core, track.id, time),
                fixed,
            )
        });
        ride.latched_until = None;
        ride.deadline = implicit.then(|| time.saturating_add(host_time_from_nanos(500_000_000)));
        if let Some(value) = moved {
            if !at.playing {
                ride.stopped = Some(at.tick.round() as Ticks);
            }
            ride.note(core, at, value);
            ride.value = Some(value);
        }
    }

    fn release(&mut self, core: &mut Core, id: u32, at: Heard) {
        let Some(ride) = self.rides.get_mut(&id) else {
            return;
        };
        let end = core
            .editor
            .project()
            .automation_end(ride.of, at.tick as Ticks, false)
            .or_else(|| {
                core.note_rides
                    .contains_key(&ride.track)
                    .then_some(MAX_TIME)
            });
        if let Some(value) = ride.value {
            // Rounding a release up must not start a ride in the next region.
            let mut release = at;
            if end == Some(at.tick.round() as Ticks) {
                release.tick = at.tick.floor();
            }
            ride.note(core, release, value);
        }
        if !ride.passes.is_empty()
            && matches!(ride.mode, AutomationMode::Latch | AutomationMode::Write)
            && let Some(end) = end
        {
            ride.deadline = None;
            ride.latched_until = Some(end);
            return;
        }
        self.finish(core, id);
    }

    fn finish(&mut self, core: &mut Core, id: u32) {
        let Some(ride) = self.rides.remove(&id) else {
            return;
        };
        let project = core.editor.project();
        if project.track_of(ride.of) != Some(ride.track) {
            return;
        }
        if ride.mode == AutomationMode::Read {
            if let Some(curve) = project.heard_curve(ride.of) {
                self.returns.push((id, curve.at(core.engine.playhead())));
            }
        } else if let Some(take) = core.note_rides.get_mut(&ride.track)
            && !ride.passes.is_empty()
        {
            take.finished.push(ride);
        } else if let Some(message) = ride.write(&mut core.editor) {
            core.notice(message);
        }
    }

    /// Write starts at the current position of every existing curve, even
    /// before the first touch. A region ride stops at that region's edge.
    pub fn begin_write(&mut self, core: &mut Core, slot: SlotId, track: TrackId) {
        let now = core.engine.host_time();
        if !core.transport.playing || mode(core, track, now) != AutomationMode::Write {
            return;
        }
        let here = position(core, now);
        if !here.playing || here.tick < 0.0 {
            return;
        }
        for of in core.editor.project().automated(track) {
            let Automated::Parameter(found, id) = of else {
                continue;
            };
            if found != slot || self.held(id) {
                continue;
            }
            let project = core.editor.project();
            let Some(curve) = project.heard_curve(of) else {
                continue;
            };
            let Some(end) = project.automation_end(of, here.tick as Ticks, true) else {
                continue;
            };
            let value = curve.at(here.tick);
            self.edit(
                core,
                slot,
                now,
                ParameterEdit::Moved(id, value),
                Some(value),
            );
            if let Some(ride) = self.rides.get_mut(&id) {
                ride.deadline = None;
                ride.latched_until = Some(end);
                self.returns.push((id, value));
            }
        }
    }

    pub fn tick(&mut self, core: &mut Core, slot: SlotId, closing: bool) {
        if self.rides.is_empty() {
            return;
        }
        let now = core.engine.host_time();
        let here = position(core, now);
        for id in self.ids().collect::<Vec<_>>() {
            if let Some(deadline) = self.rides[&id].deadline.filter(|t| *t <= now) {
                self.release(core, id, position(core, deadline));
                core.changed.parameters.insert(slot);
            }
            let Some(ride) = self.rides.get_mut(&id) else {
                continue;
            };
            let jumped = ride.jumps != core.jumps;
            let at_end = ride
                .latched_until
                .is_some_and(|end| here.tick >= end as f64);
            if (!jumped || !core.transport.playing)
                && let Some(value) = ride.value
            {
                ride.note(core, here, value);
            }
            if closing
                || at_end
                || (jumped && ride.mode != AutomationMode::Read)
                || ride.mode != mode(core, ride.track, now)
                || (!core.transport.playing && !ride.passes.is_empty())
            {
                self.finish(core, id);
                core.changed.parameters.insert(slot);
            }
        }
    }
}

impl Ride {
    fn new(
        editor: &Editor,
        track: TrackId,
        of: Automated,
        mode: AutomationMode,
        fixed: Option<f64>,
    ) -> Self {
        Self {
            cycle: None,
            began: editor.begin_automation(),
            track,
            of,
            mode,
            jumps: 0,
            fixed,
            value: None,
            deadline: None,
            latched_until: None,
            pass: 0,
            passes: Vec::new(),
            stopped: None,
            logged: None,
        }
    }

    fn note(&mut self, core: &Core, at: Heard, value: f64) {
        if !at.playing
            || self.mode == AutomationMode::Read
            || at.tick < 0.0
            || (self.jumps != core.jumps && core.transport.playing)
        {
            return;
        }
        self.cycle = core.transport.active_cycle();
        let mut tick = at.tick.round() as Ticks;
        if let Some((_, end)) = core.transport.active_cycle()
            && at.tick <= end as f64
        {
            tick = tick.min(end - 1);
        }
        if let Some(end) = self.latched_until {
            tick = tick.min(end - 1);
        }
        if tick >= MAX_TIME && self.passes.is_empty() {
            return;
        }
        if at.pass > self.pass
            && let Some((start, end)) = core.transport.active_cycle()
            && let Some(previous) = self.passes.last_mut()
        {
            let last = self.value.unwrap_or(value);
            previous.note(end - 1, last);
            // An entire cycle overwrites earlier passes of the same cycle.
            if previous.start == start {
                let newest = self.passes.len() - 1;
                let mut index = 0;
                self.passes.retain(|p| {
                    let keep = index == newest || p.start < start || p.last() >= end;
                    if !keep
                        && let Some(log) = &mut self.logged
                        && index <= log.pass
                    {
                        log.pass = index;
                        log.point = 0;
                    }
                    index += 1;
                    keep
                });
            }
            // If a tick missed several complete cycles, they all held the
            // same value. Only the last of those complete passes matters.
            if at.pass - self.pass > 1 {
                let mut whole = Pass::new(self.began, start, last);
                whole.note(end - 1, last);
                self.passes.push(whole);
            }
            self.passes.push(Pass::new(self.began, start, last));
        }
        self.pass = at.pass;
        match self.passes.last_mut() {
            Some(pass) => pass.note(tick, value),
            None => self.passes.push(Pass::new(self.began, tick, value)),
        }
    }

    fn write(&self, editor: &mut Editor) -> Option<String> {
        let value = self.value?;
        let mut owner = None;
        let cycle = self.cycle;
        let result = editor.group("Write Automation", |editor| {
            let Some(first) = self.passes.first() else {
                if let Some(tick) = self.stopped {
                    editor.write_automation_point(self.of, tick, value)?;
                }
                return Ok(());
            };
            let fixed = self.fixed.unwrap_or(first.points[0].1);
            for (i, pass) in self.passes.iter().enumerate() {
                let return_time = match self.mode {
                    AutomationMode::Touch if i + 1 == self.passes.len() => {
                        let last = pass.last();
                        let ramp = editor.project().tempo().ticks_for_seconds(last, RAMP) as Ticks;
                        cycle
                            .filter(|(_, end)| last < *end)
                            .map_or(ramp, |(_, end)| ramp.min(end - last))
                    }
                    _ => 1,
                };
                let points = self.of.thinned(&pass.points, TOLERANCE);
                let skipped =
                    editor.write_ride_since(pass.began, self.of, &points, fixed, return_time)?;
                owner = owner.or(skipped);
            }
            Ok(())
        });
        if let Err(error) = result {
            return Some(SessionError::from(error).to_string());
        }
        let name = editor.name_of(owner?);
        Some(format!(
            "This region belongs to {name}. Choose Take Over or write automation in a region of your own."
        ))
    }
}
