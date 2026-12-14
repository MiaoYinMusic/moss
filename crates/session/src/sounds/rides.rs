//! The plug-in supplies times on the host clock. Keep the ride on the song
//! clock until the hand lets go, then cut it into the source windows it crossed.

use std::collections::{BTreeMap, BTreeSet};

use moss_engine::{Heard, host_time_from_nanos};
use moss_host::ParameterEdit;
use moss_model::{
    Clip, ControlKind, Curve, EditError, Editor, Motion, NewControl, PersonId, Project, SlotId,
    SourceId, TICKS_PER_QUARTER, Ticks, TrackId, TrackKind, thinned,
};

use crate::automation::{Pass, RAMP, TOLERANCE};
use crate::state::Core;
use crate::{AutomationMode, SessionError};

#[derive(Default)]
pub(super) struct Hands {
    rides: BTreeMap<u32, Ride>,
    returns: Vec<(u32, f64)>,
}

struct Ride {
    track: TrackId,
    kind: ControlKind,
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
}

fn mode(core: &Core, track: TrackId) -> AutomationMode {
    core.mix.modes.get(&track).copied().unwrap_or_default()
}

fn position(core: &Core, time: u64) -> Heard {
    core.engine.heard_at(time).unwrap_or_else(|| Heard {
        tick: core.engine.playhead(),
        pass: 0,
        playing: core.transport.playing,
    })
}

impl Hands {
    pub fn held(&self, id: u32) -> bool {
        self.rides.contains_key(&id)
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
        let project = core.editor.project();
        let Some((device, nth)) = project.parameter_device(slot) else {
            return;
        };
        let Some(track) = project.slot(slot).and_then(|s| project.track(s.track)) else {
            return;
        };
        if track.kind != TrackKind::Instrument || track.ignores_automation {
            return;
        }
        self.returns.retain(|(parameter, _)| *parameter != id);
        let implicit = moved.is_some()
            && self
                .rides
                .get(&id)
                .is_none_or(|r| r.deadline.is_some() || r.latched_until.is_some());
        let ride = self.rides.entry(id).or_insert_with(|| Ride {
            track: track.id,
            kind: ControlKind::Parameter {
                device,
                nth,
                parameter: id,
            },
            mode: mode(core, track.id),
            jumps: core.jumps,
            fixed,
            value: None,
            deadline: None,
            latched_until: None,
            pass: at.pass,
            passes: Vec::new(),
            stopped: None,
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
        if let Some(value) = ride.value {
            ride.note(core, at, value);
        }
        if !ride.passes.is_empty()
            && matches!(ride.mode, AutomationMode::Latch | AutomationMode::Write)
            && let Some(clip) = region_at(core.editor.project(), ride.track, at.tick as Ticks)
        {
            ride.deadline = None;
            ride.latched_until = Some(clip.repeats_until);
            return;
        }
        self.finish(core, id);
    }

    fn finish(&mut self, core: &mut Core, id: u32) {
        let Some(ride) = self.rides.remove(&id) else {
            return;
        };
        let project = core.editor.project();
        if project
            .track(ride.track)
            .is_none_or(|t| t.ignores_automation)
        {
            return;
        }
        if ride.mode == AutomationMode::Read {
            let clips = project
                .clips_on(ride.track)
                .filter(|c| !c.muted && c.pinned.is_none() && c.sound_from == ride.track);
            let played = project.performance_of(clips);
            if let Some(curve) = played.parameters.get(&ride.kind) {
                self.returns.push((id, curve.at(core.engine.playhead())));
            }
        } else if let Err(error) = ride.write(core) {
            core.notice(SessionError::from(error).to_string());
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
                || ride.mode != mode(core, ride.track)
                || (!core.transport.playing && !ride.passes.is_empty())
            {
                self.finish(core, id);
                core.changed.parameters.insert(slot);
            }
        }
    }
}

fn region_at(project: &Project, track: TrackId, tick: Ticks) -> Option<&Clip> {
    project
        .clips_on(track)
        .filter(|c| !c.muted && c.pinned.is_none() && c.start <= tick && tick < c.repeats_until)
        .max_by_key(|c| c.height())
}

impl Ride {
    fn note(&mut self, core: &Core, at: Heard, value: f64) {
        if !at.playing || self.mode == AutomationMode::Read || at.tick < 0.0 {
            return;
        }
        let mut tick = at.tick.round() as Ticks;
        if let Some((_, end)) = core.transport.active_cycle()
            && at.tick <= end as f64
        {
            tick = tick.min(end - 1);
        }
        if let Some(end) = self.latched_until {
            tick = tick.min(end - 1);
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
                    index += 1;
                    keep
                });
            }
            // If a tick missed several complete cycles, they all held the
            // same value. Only the last of those complete passes matters.
            if at.pass - self.pass > 1 {
                let mut whole = Pass::new(start, last);
                whole.note(end - 1, last);
                self.passes.push(whole);
            }
            self.passes.push(Pass::new(start, last));
        }
        self.pass = at.pass;
        match self.passes.last_mut() {
            Some(pass) => pass.note(tick, value),
            None => self.passes.push(Pass::new(tick, value)),
        }
    }

    fn write(self, core: &mut Core) -> Result<(), EditError> {
        let Some(value) = self.value else {
            return Ok(());
        };
        let mut owner = None;
        let result = core.editor.group("Write Automation", |editor| {
            let Some(first) = self.passes.first() else {
                return self.put_stopped(editor, value as f32, &mut owner);
            };
            let fixed = self.fixed.unwrap_or(first.points[0].1);
            let ramp =
                (RAMP * editor.project().bpm().get() / 60.0 * TICKS_PER_QUARTER as f64) as Ticks;
            for (i, pass) in self.passes.iter().enumerate() {
                let return_time = match self.mode {
                    AutomationMode::Touch if i + 1 == self.passes.len() => ramp,
                    _ => 1,
                };
                let points = thinned(&pass.points, Motion::Straight, |v| v, TOLERANCE);
                let Some(curve) = Curve::new(Motion::Straight, points) else {
                    continue;
                };
                for window in windows(editor, self.track, pass, &mut owner) {
                    let points = window.points(&curve);
                    let after = (window.last + return_time).min(window.end);
                    let range = window.first - window.zero..after - window.zero;
                    editor.write_controls(window.source, self.kind, range, &points, fixed)?;
                }
            }
            Ok(())
        });
        if let Some(who) = owner {
            let name = core.editor.name_of(who);
            core.notice(format!(
                "This region belongs to {name}. Choose Take Over or write automation in a region of your own."
            ));
        }
        result
    }

    fn put_stopped(
        &self,
        editor: &mut Editor,
        amount: f32,
        owner: &mut Option<PersonId>,
    ) -> Result<(), EditError> {
        let Some(tick) = self.stopped else {
            return Ok(());
        };
        let Some(clip) = region_at(editor.project(), self.track, tick) else {
            return Ok(());
        };
        let source = clip.source;
        let tick = clip.source_start + (tick - clip.start) % clip.length;
        let controls = editor.project().controls(source);
        let mut lane = controls.iter().filter(|c| c.kind == self.kind).peekable();
        if lane.peek().is_none() {
            return Ok(());
        }
        *owner = editor.notes_locked_by(source);
        if owner.is_some() || clip.sound_from != self.track {
            return Ok(());
        }
        if let Some(c) = lane.rfind(|c| c.tick == tick) {
            let point = moss_model::Control { amount, ..*c };
            editor.change_controls(source, &[point], "Write Automation")?;
        } else {
            editor.add_controls(
                source,
                &[NewControl {
                    tick,
                    kind: self.kind,
                    amount,
                }],
            )?;
        }
        Ok(())
    }
}

/// The intersection of one ride and one pass of a region. The two samples
/// belong to this pass. Only the return ramp can extend past the last one.
struct Window {
    source: SourceId,
    zero: Ticks,
    first: Ticks,
    last: Ticks,
    end: Ticks,
}

impl Window {
    fn points(&self, curve: &Curve) -> Vec<(Ticks, f64)> {
        let sample = |tick: Ticks| (tick - self.zero, curve.at(tick as f64));
        let mut points = vec![sample(self.first)];
        if self.last > self.first {
            let all = curve.points();
            let first = all.partition_point(|p| p.0 <= self.first);
            let last = all.partition_point(|p| p.0 < self.last);
            points.extend(all[first..last].iter().map(|p| (p.0 - self.zero, p.1)));
            points.push(sample(self.last));
        }
        points
    }
}

fn windows(
    editor: &Editor,
    track: TrackId,
    pass: &Pass,
    owner: &mut Option<PersonId>,
) -> Vec<Window> {
    let mut played = Vec::new();
    let last = pass.last();
    for clip in editor.project().clips_on(track) {
        if clip.muted
            || clip.pinned.is_some()
            || clip.repeats_until <= pass.start
            || clip.start > last
        {
            continue;
        }
        for (start, end) in clip.passes().take_while(|(start, _)| *start <= last) {
            if end > pass.start {
                played.push((start, clip, end));
            }
        }
    }
    played.sort_by_key(|(start, clip, _)| (*start, clip.height()));
    let mut windows = Vec::new();
    for (i, &(start, clip, end)) in played.iter().enumerate() {
        let end = played.get(i + 1).map_or(end, |w| end.min(w.0));
        let first = start.max(pass.start);
        if first >= end {
            continue;
        }
        if let Some(who) = editor.notes_locked_by(clip.source) {
            owner.get_or_insert(who);
            continue;
        }
        if clip.sound_from == track {
            windows.push(Window {
                source: clip.source,
                zero: start - clip.source_start,
                first,
                last: last.min(end - 1),
                end,
            });
        }
    }
    // Thousands of short repeats need at most the last full pass and
    // the partial one that follows it for each source window.
    let mut covered = BTreeSet::new();
    windows.reverse();
    windows.retain(|w| covered.insert((w.source, w.first - w.zero, w.last - w.zero)));
    windows.reverse();
    windows
}
