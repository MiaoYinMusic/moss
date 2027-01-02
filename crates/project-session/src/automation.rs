//! Faders and knobs in somebody's hand, and how their moves become automation.
//!
//! What is held is heard at once, instead of its curve and of the value in the
//! project. Only letting go makes an edit, so that others get one change and not a
//! hundred. While something plays, a track in one of the writing modes keeps the
//! whole ride as points.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use moss_project_model::{
    Automated, AutomationPass, ChangeId, ClipId, ClipTarget, EditError, Editor, Field, MAX_TIME,
    MIN_VOLUME_DB, Motion, PointId, Project, RegionAutomation, SlotId, TempoMap, Ticks, TrackId,
    TrackKind,
};

use moss_effects::Kind;
use moss_plugin_host::ParameterInfo;

use crate::effects::{modulations, moving_curve, parameter, parameters, set, standing_at};
use crate::eq_bands::write_knobs;
use crate::state::Core;
use crate::wave_synth::{self, Part, pair};
use crate::{Session, SessionError};

/// What happens to the curves of a track when its faders and knobs are moved. Each
/// person has their own choice: the faders of one must not begin to write because
/// somebody else has chosen that.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AutomationMode {
    /// They follow the curves, and nothing is written.
    #[default]
    Read,
    /// Writes while they are held. Then they go back to the curve.
    Touch,
    /// Writes from the first move until playing ends.
    Latch,
    /// Writes as long as something plays, also over curves that nobody touches.
    Write,
}

/// How far a written curve may be from the hand, of the whole travel.
pub(crate) const TOLERANCE: f64 = 0.002;
/// The way back to the old curve takes this many seconds, as in Logic.
pub(crate) const RAMP: f64 = 0.2;

/// The items of a choice can lie very close together, see
/// [`moss_effects::Parameter::grown`]. Keep their changes and those of switches.
fn tolerance(project: &Project, of: Automated, requested: f64) -> f64 {
    let Automated::Knob(slot, id) = of else {
        return requested;
    };
    let parameter = project.slot(slot).and_then(|slot| parameter(slot, id));
    match parameter.map(|parameter| parameter.kind) {
        Some(Kind::Choice(_) | Kind::List { .. } | Kind::Switch) => 0.,
        _ => requested,
    }
}

/// Removes redundant points from these curves in one edit. The requested tolerance is a fraction
/// of full travel.
pub fn thin_automation(
    editor: &mut Editor,
    curves: &[Automated],
    requested: f64,
) -> Result<usize, EditError> {
    if !(0.0..=1.0).contains(&requested) {
        return Err(EditError::OutOfRange(
            "choose a thinning tolerance from 0 to 1",
        ));
    }
    editor.group("Thin Out Automation", |editor| {
        let mut removed = 0;
        for &of in curves {
            let tolerance = tolerance(editor.project(), of, requested);
            removed += editor.thin_automation(&[of], tolerance)?;
        }
        Ok(removed)
    })
}

#[derive(Default)]
pub(crate) struct Automation {
    rides: BTreeMap<Automated, Ride>,
    // Capture both membership and the heard values once, even if the
    // collaborator changes a group or a curve during the drag.
    gestures: BTreeMap<Automated, Vec<(Automated, f64)>>,
    /// The last of [`Core::jumps`] that was seen.
    jumps: u64,
    /// How long the history was when the steps in [`Loads`] were looked up.
    history: usize,
}

struct Ride {
    // Latch can continue after the drag ends. Cancelling the lead should
    // also stop its remaining rides, even if the group has changed.
    lead: Automated,
    /// Otherwise it goes on with its last value.
    is_held: bool,
    /// `None` while nothing is written.
    pass: Option<Pass>,
    loads: Loads,
    /// A ride already in progress when the hand took over.
    before_hold: Option<BeforeHold>,
}

struct BeforeHold {
    pass: Pass,
    value: f64,
    loads: Loads,
}

/// What presets have put over a value that goes on. Each counts as long as its step is in the
/// song, so an undo gives back what was there before, and a redo the preset.
#[derive(Clone, Default)]
struct Loads {
    before: f64,
    /// The oldest first.
    steps: Vec<(ChangeId, f64)>,
}

impl Loads {
    /// `now` is what was there until this step. Without a step nothing can take the value back.
    fn put(&mut self, now: f64, step: Option<ChangeId>, value: f64) {
        match step {
            Some(step) => {
                if self.steps.is_empty() {
                    self.before = now;
                }
                self.steps.push((step, value));
            }
            None if now != value => self.steps.clear(),
            None => {}
        }
    }

    /// `None` if no preset has put anything there.
    fn value(&self, gone: &BTreeSet<ChangeId>) -> Option<f64> {
        let mut newest = self.steps.iter().rev();
        let counts = newest.find(|(step, _)| !gone.contains(step));
        (!self.steps.is_empty()).then(|| counts.map_or(self.before, |(_, value)| *value))
    }
}

/// A ride over a part of the song, without a jump.
#[derive(Clone)]
pub(crate) struct Pass {
    pub(crate) began: AutomationPass,
    pub(crate) start: Ticks,
    pub(crate) points: Vec<(Ticks, f64)>,
}

/// How a pass ends.
#[derive(Clone, Copy)]
enum End {
    /// Goes back to what was there before.
    At(Ticks),
    /// The song goes on at the beginning of the cycle.
    OfCycle(Ticks),
}

#[derive(PartialEq, Eq)]
enum Release {
    Normal,
    Cancelled,
    LeadRemoved,
}

impl Pass {
    pub(crate) fn new(began: AutomationPass, tick: Ticks, value: f64) -> Self {
        Self {
            began,
            start: tick,
            points: vec![(tick, value)],
        }
    }

    pub(crate) fn last(&self) -> Ticks {
        self.points.last().map_or(self.start, |(tick, _)| *tick)
    }

    /// It stood at `old` until now, although nobody may have noted that.
    fn jump(&mut self, tick: Ticks, old: f64, value: f64) {
        if tick >= self.last() {
            self.note(tick, old);
            self.note(tick, value);
        }
    }

    pub(crate) fn note(&mut self, tick: Ticks, value: f64) {
        // Write ranges exclude their far edge, even if playback runs past it.
        let tick = tick.min(MAX_TIME - 1);
        match self.points.as_mut_slice() {
            // It stood still until now, which must not become a slope.
            [.., (from, before), (last, old)]
                if *last >= tick && before == old && *old != value && *from + STILL < tick =>
            {
                *last = tick - 1;
                self.points.push((tick, value));
            }
            [.., (last, old)] if *last >= tick => *old = value,
            // It stands still.
            [.., (_, before), (last, old)] if (*before, *old) == (value, value) => *last = tick,
            _ => self.points.push((tick, value)),
        }
    }

    /// The range and the points to write.
    fn finish(
        mut self,
        of: Automated,
        end: End,
        tempo: &TempoMap,
        tolerance: f64,
    ) -> (std::ops::Range<Ticks>, Self) {
        let last = self.points.last().map_or(0.0, |(_, value)| *value);
        let after = match end {
            End::At(tick) if of.motion() != Motion::Step => {
                let tick = tick.max(self.start);
                self.note(tick, last);
                tick + tempo.ticks_for_seconds(tick, RAMP) as Ticks
            }
            End::At(tick) | End::OfCycle(tick) => {
                // The end itself belongs to what comes after it.
                let before = (tick - 1).max(self.start);
                self.points.retain(|(tick, _)| *tick <= before);
                self.note(before, last);
                tick
            }
        };
        self.points = of.thinned(&self.points, tolerance);
        (self.start..after.clamp(self.start + 1, MAX_TIME), self)
    }
}

impl Automation {
    /// Goes on with what is being written. The edits are in the project
    /// afterwards.
    pub fn tick(&mut self, core: &mut Core) {
        if let Err(error) = self.release_missing(core) {
            core.notice(error);
        }
        self.follow_history(core);
        let has_jumped = std::mem::replace(&mut self.jumps, core.jumps) != core.jumps;
        self.finish(core, |core, of| {
            has_jumped || !core.transport.playing || !core.mix.writes(core.editor.project(), of)
        });
        let here = core.engine.playhead();
        if core.transport.playing && here >= 0.0 {
            let here = here as Ticks;
            if here < MAX_TIME {
                self.begin(core, here);
            }
            self.go_on(core, here);
        }
        let held: BTreeMap<_, _> = (core.mix.held.iter())
            .filter(|(of, _)| self.rides.contains_key(of))
            .map(|(of, value)| (*of, *value))
            .collect();
        if held.len() != core.mix.held.len() {
            core.mix.held = held;
            core.mix.is_new = true;
        }
    }

    /// The only place where a value that goes on hears that the song has changed under it. It asks
    /// for the steps that have put it there, and not for the newest step: an undo can be from the
    /// keys, from the history or from Go Back, also of somebody else, and one of anything else ends
    /// no ride.
    fn follow_history(&mut self, core: &mut Core) {
        let length = core.editor.history_len();
        if std::mem::replace(&mut self.history, length) == length {
            return;
        }
        let of_ride = |ride: &Ride| {
            let before = ride.before_hold.iter().flat_map(|it| &it.loads.steps);
            let steps = ride.loads.steps.iter().chain(before);
            steps.map(|(step, _)| *step).collect::<Vec<_>>()
        };
        let steps: BTreeSet<_> = self.rides.values().flat_map(of_ride).collect();
        if steps.is_empty() {
            return;
        }
        let gone = core.editor.not_in_the_song(steps);
        // After a jump the pass ends where it was.
        let goes_on = core.transport.playing && self.jumps == core.jumps;
        if goes_on {
            self.check_cycle(core);
        }
        // Only now, or the cycle could begin again between the two.
        let here = core.engine.playhead() as Ticks;
        for (of, ride) in &mut self.rides {
            if let Some(before) = &mut ride.before_hold
                && let Some(value) = before.loads.value(&gone)
            {
                let old = std::mem::replace(&mut before.value, value);
                if goes_on && old != value {
                    before.pass.jump(here, old, value);
                }
            }
            let Some(value) = ride.loads.value(&gone) else {
                continue;
            };
            let old = core.mix.held.insert(*of, value);
            if let Some(old) = old.filter(|old| *old != value) {
                core.mix.is_new = true;
                if goes_on && let Some(pass) = &mut ride.pass {
                    pass.jump(here, old, value);
                }
            }
        }
    }

    fn release_missing(&mut self, core: &mut Core) -> Result<(), EditError> {
        let project = core.editor.project();
        self.rides.retain(|of, _| {
            if is_there(project, *of) {
                return true;
            }
            core.mix.is_new |= core.mix.held.remove(of).is_some();
            false
        });
        let removed: Vec<_> = self
            .gestures
            .keys()
            .copied()
            .filter(|&lead| !is_there(project, lead))
            .collect();
        if removed.is_empty() {
            return Ok(());
        }
        self.end_moves(core, &removed, Release::LeadRemoved, None)
    }

    /// Everything that has to be written from here on.
    fn begin(&mut self, core: &mut Core, here: Ticks) {
        let project = core.editor.project();
        for (track, mode) in &core.mix.modes {
            if *mode != AutomationMode::Write {
                continue;
            }
            // The curves of its inserts are in its file.
            let is_frozen = core.editor.is_frozen(*track);
            for of in project.automated(*track) {
                // Plug-in gestures use the host clock in sounds::rides.
                if matches!(of, Automated::Parameter(..))
                    || is_frozen && matches!(of, Automated::Knob(..))
                    || moving_curve(project, of).is_none()
                    || self.rides.contains_key(&of)
                {
                    continue;
                }
                let value = project.curve(of).map(|curve| curve.at(here as f64));
                core.mix.held.insert(of, value.unwrap_or_default());
                core.mix.is_new = true;
                let ride = Ride {
                    lead: of,
                    is_held: false,
                    pass: None,
                    loads: Loads::default(),
                    before_hold: None,
                };
                self.rides.insert(of, ride);
            }
        }
        for (of, ride) in &mut self.rides {
            if let (None, Some(value)) = (&ride.pass, core.mix.held.get(of))
                && core.mix.writes(project, *of)
            {
                ride.pass = Some(Pass::new(core.editor.begin_automation(), here, *value));
            }
        }
    }

    fn go_on(&mut self, core: &mut Core, here: Ticks) {
        let cycle = core.transport.active_cycle();
        let mut finished = Vec::new();
        for (of, ride) in &mut self.rides {
            let (Some(pass), Some(value)) = (&mut ride.pass, core.mix.held.get(of)) else {
                continue;
            };
            let last = pass.last();
            if here >= last {
                pass.note(here, *value);
                continue;
            }
            // The clock of a device may go back by a hair.
            let around = cycle.filter(|(start, end)| here < *end && last <= *end && *start < last);
            let Some((start, end)) = around.filter(|_| last - here > TINY) else {
                continue;
            };
            let start = start.min(here);
            let next = Pass::new(pass.began, start, *value);
            let done = std::mem::replace(pass, next);
            pass.note(here, *value);
            if let Some(before) = &mut ride.before_hold {
                before.pass = Pass::new(before.pass.began, start, before.value);
            }
            finished.push((*of, done, End::OfCycle(end)));
        }
        write(core, finished);
    }

    /// Writes what there is of these rides. Those that nobody holds are over.
    fn finish(&mut self, core: &mut Core, which: impl Fn(&Core, Automated) -> bool) {
        let mut finished = Vec::new();
        self.rides.retain(|of, ride| {
            if !which(core, *of) {
                return true;
            }
            ride.before_hold = None;
            if let Some(pass) = ride.pass.take() {
                let last = pass.last();
                finished.push((*of, pass, End::At(last)));
            }
            ride.is_held
        });
        write(core, finished);
    }

    /// Writes everything, because the song closes. If the disk has no room, all rides go on.
    pub fn close(&mut self, core: &mut Core) -> Result<(), SessionError> {
        let (mut finished, mut held) = (Vec::new(), Vec::new());
        for (of, ride) in &self.rides {
            if let Some(pass) = &ride.pass {
                finished.push((*of, pass.clone(), End::At(pass.last())));
            } else if let Some(value) = core.mix.held.get(of) {
                // The button is still down, and nobody will hear that it comes up.
                held.push((*of, *value));
            }
        }
        match commit(core, finished, held, None) {
            Err(error @ EditError::Disk(_)) => return Err(error.into()),
            // Another try would not help, as with a knob that only somebody else can write.
            Err(error) => core.notice(SessionError::from(error).to_string()),
            Ok(()) => {}
        }
        self.rides.clear();
        self.gestures.clear();
        Ok(())
    }

    fn hold(&mut self, core: &mut Core, lead: Automated, of: Automated, value: f64, is_held: bool) {
        // A click can arrive after Play or Seek but before the next tick.
        if self.jumps != core.jumps {
            self.tick(core);
        }
        let here = core.engine.playhead();
        let ride = self.rides.entry(of).or_insert(Ride {
            lead,
            is_held,
            pass: None,
            loads: Loads::default(),
            before_hold: None,
        });
        // From here on it is the value of this hand.
        let loads = std::mem::take(&mut ride.loads);
        if is_held
            && !ride.is_held
            && let (Some(pass), Some(&value)) = (&ride.pass, core.mix.held.get(&of))
        {
            ride.before_hold = Some(BeforeHold {
                pass: pass.clone(),
                value,
                loads,
            });
        }
        ride.lead = lead;
        ride.is_held = is_held;
        let value = core.editor.limit(of, value);
        if core.transport.playing
            && (0.0..MAX_TIME as f64).contains(&here)
            && core.mix.writes(core.editor.project(), of)
        {
            let tick = here as Ticks;
            match &mut ride.pass {
                Some(pass) if tick >= pass.last() => pass.note(tick, value),
                Some(_) => {} // The next tick splits the ride at the cycle boundary.
                None => ride.pass = Some(Pass::new(core.editor.begin_automation(), tick, value)),
            }
        }
        core.mix.is_new |= core.mix.held.insert(of, value) != Some(value);
    }

    fn check_cycle(&mut self, core: &mut Core) {
        // Letting go or an undo can be the first event after the cycle wraps.
        if self.jumps == core.jumps && core.transport.active_cycle().is_some() {
            let here = core.engine.playhead();
            if here >= 0.0 {
                self.go_on(core, here as Ticks);
            }
        }
    }

    /// Returns what was in the hand, and its pass if it ends here.
    fn release(
        &mut self,
        core: &mut Core,
        of: Automated,
        cancel: bool,
    ) -> Option<(f64, Option<Pass>)> {
        self.check_cycle(core);
        let ride = self.rides.get_mut(&of)?;
        ride.is_held = false;
        ride.before_hold = None;
        let mode = core.mix.mode_of(core.editor.project(), of);
        if !cancel && ride.pass.is_some() && mode != AutomationMode::Touch {
            // The view may still cancel the old drag as it removes the lead.
            if !is_there(core.editor.project(), ride.lead) {
                ride.lead = of;
            }
            return None;
        }
        let pass = self.rides.remove(&of)?.pass;
        core.mix.is_new = true;
        Some((core.mix.held.remove(&of)?, pass))
    }

    fn end_moves(
        &mut self,
        core: &mut Core,
        leads: &[Automated],
        release: Release,
        knobs: Option<PlainKnobs<'_>>,
    ) -> Result<(), EditError> {
        for of in leads {
            self.gestures.remove(of);
        }
        let targets: Vec<_> = self
            .rides
            .iter()
            .filter_map(|(&target, ride)| {
                (leads.contains(&ride.lead) || leads.contains(&target)).then_some(target)
            })
            .collect();
        let cancel = release == Release::Cancelled;
        let mut finished = Vec::new();
        let mut fixed = Vec::new();
        let mut returned_to_automation = false;
        for target in targets {
            let Some((value, pass)) = self.release(core, target, cancel) else {
                continue;
            };
            if let Some(pass) = pass {
                let here = if !cancel && self.jumps == core.jumps {
                    core.engine.playhead() as Ticks
                } else {
                    pass.last()
                };
                let end = End::At(here.max(pass.last()));
                finished.push((target, pass, end));
            } else if !cancel {
                let project = core.editor.project();
                if release == Release::LeadRemoved
                    && moving_curve(project, target).is_some()
                    && (self.jumps != core.jumps
                        || !core.mix.writes(project, target)
                        || core.playing_from_rest())
                {
                    returned_to_automation = true;
                } else {
                    fixed.push((target, value));
                }
            }
        }
        if returned_to_automation {
            core.notice(
                "The dragged control was removed, so some linked controls returned to automation.",
            );
        }
        commit(core, finished, fixed, knobs)
    }
}

/// 10 ms at a usual tempo.
pub(crate) const TINY: Ticks = 200;
/// A hand that moves does not rest for this long.
const STILL: Ticks = 10 * TINY;

fn is_there(project: &Project, of: Automated) -> bool {
    standing_at(project, of).is_some()
}

/// In one step of the history, whatever was moved.
fn write(core: &mut Core, finished: Vec<(Automated, Pass, End)>) {
    if finished.is_empty() {
        return;
    }
    if let Err(error) = commit(core, finished, Vec::new(), None) {
        core.notice(error);
    }
}

pub(crate) type PlainKnobs<'a> = (SlotId, &'a [(u16, Option<f64>)]);

fn commit(
    core: &mut Core,
    finished: Vec<(Automated, Pass, End)>,
    values: Vec<(Automated, f64)>,
    knobs: Option<PlainKnobs<'_>>,
) -> Result<(), EditError> {
    let project = core.editor.project();
    let mut fixed = Vec::new();
    let mut points = Vec::new();
    for (of, value) in values {
        if !is_there(project, of) {
            continue;
        }
        if moving_curve(project, of).is_none() {
            fixed.push((of, value));
        } else if core.mix.writes(project, of) && !core.playing_from_rest() {
            points.push((of, value));
        }
    }
    let here = core.engine.playhead().max(0.0) as Ticks;
    if finished.is_empty() && points.is_empty() {
        if let Some((slot, knobs)) = knobs
            && fixed.is_empty()
        {
            return write_knobs(&mut core.editor, slot, knobs);
        }
        match fixed.as_slice() {
            [] => return Ok(()),
            [(of, value)] if knobs.is_none() => return set(&mut core.editor, *of, *value),
            _ => {}
        }
    }
    let cycle = core.transport.active_cycle();
    let automation = !finished.is_empty() || !points.is_empty();
    let first = fixed.first().map(|(of, _)| *of);
    let change = |editor: &mut Editor| {
        if let Some((slot, knobs)) = knobs {
            write_knobs(editor, slot, knobs)?;
        }
        for (of, value) in fixed {
            set(editor, of, value)?;
        }
        for (of, value) in points {
            editor.write_automation_point(of, here, value)?;
        }
        write_passes(editor, finished, cycle)
    };
    match (automation, first) {
        (true, _) => core.editor.group("Write Automation", change),
        (_, Some(Automated::Level(_))) => core.editor.group("Change Send Levels", change),
        (_, Some(Automated::Pan(_))) => core.editor.group_for_mixer("Change Pan", change),
        (_, Some(Automated::Mute(_))) => core.editor.group_for_mixer("Change Mute", change),
        _ => core.editor.group_for_mixer("Change Volume", change),
    }
}

fn write_passes(
    editor: &mut Editor,
    finished: Vec<(Automated, Pass, End)>,
    cycle: Option<(Ticks, Ticks)>,
) -> Result<(), EditError> {
    let tempo = editor.project().tempo().clone();
    for (of, pass, end) in finished {
        let Some(fixed) = standing_at(editor.project(), of) else {
            continue;
        };
        let tolerance = tolerance(editor.project(), of, TOLERANCE);
        let (mut range, pass) = pass.finish(of, end, &tempo, tolerance);
        if let Some((_, end)) = cycle
            && pass.last() < end
        {
            range.end = range.end.min(end);
        }
        editor.write_automation_since(pass.began, of, range, &pass.points, fixed)?;
    }
    Ok(())
}

/// Faders, knobs and switches that belong together, as a menu shows them.
#[derive(Clone, Debug, PartialEq)]
pub struct Movable {
    /// Such as "Main", "Sends" or the name of an effect.
    pub group: String,
    /// The effect that they belong to.
    pub slot: Option<SlotId>,
    /// What they move, and what they are called within the group.
    pub items: Vec<(Automated, String)>,
}

/// Everything on a strip that can have a curve.
fn movables(session: &Session, track: TrackId) -> Vec<Movable> {
    let project = session.project();
    if project.track(track).is_none() {
        return Vec::new();
    }
    let strip = [
        (Automated::Volume(track), "Volume"),
        (Automated::Pan(track), "Pan"),
        (Automated::Mute(track), "Mute"),
    ];
    let sends = project.sends(track).iter().map(|send| {
        let to = project.track(send.to).map_or("", |track| &track.name);
        (Automated::Level(send.id), to.to_owned())
    });
    let mut found = vec![
        Movable {
            group: "Main".into(),
            slot: None,
            items: strip
                .into_iter()
                .filter(|(of, _)| {
                    !matches!(of, Automated::Pan(_))
                        || project
                            .track(track)
                            .is_some_and(|t| t.kind != moss_project_model::TrackKind::Folder)
                })
                .map(|(of, name)| (of, name.to_owned()))
                .collect(),
        },
        Movable {
            group: "Sends".into(),
            slot: None,
            items: sends.collect(),
        },
    ];
    let automated = project.automated(track);
    for (index, slot) in project
        .slots(track)
        .iter()
        .chain(project.midi_slots(track))
        .enumerate()
    {
        if let Some(plugin) = slot.device.plugin() {
            let items = plugin_items(session, slot.id, &automated);
            found.push(Movable {
                group: format!("{} {}", index + 1, plugin.name),
                slot: Some(slot.id),
                items,
            });
            continue;
        }
        let Some(params) = parameters(&slot.device) else {
            continue;
        };
        // All modulations are too many for a list. In it are the ones that are assigned or have a
        // curve.
        let assigned = wave_synth::modulations(project, slot.id).into_iter();
        let assigned = assigned.map(|it| pair(it.source, it.target, Part::Amount));
        let with_curve = automated.iter().filter_map(|of| match *of {
            Automated::Knob(of, id) if of == slot.id => Some(id),
            _ => None,
        });
        let ids: BTreeSet<_> = assigned.chain(with_curve).collect();
        let modulations = (modulations(&slot.device).iter()).filter(|it| ids.contains(&it.id));
        let knobs = params.iter().filter(|knob| !knob.fixed).chain(modulations);
        found.push(Movable {
            group: format!("{} {}", index + 1, slot.device.name()),
            slot: Some(slot.id),
            items: knobs
                .map(|knob| {
                    let name = wave_synth::name_of(slot, knob);
                    (Automated::Knob(slot.id, knob.id), name)
                })
                .collect(),
        });
    }
    found.retain(|group| !group.items.is_empty());
    found
}

fn plugin_items(
    session: &Session,
    slot: SlotId,
    automated: &[Automated],
) -> Vec<(Automated, String)> {
    let mut items = Vec::new();
    let mut known = BTreeSet::new();
    if let Some(list) = session.plugin_parameters(slot) {
        for info in list.iter() {
            known.insert(info.id);
            if info.can_automate && !info.is_read_only {
                items.push((Automated::Parameter(slot, info.id), parameter_title(info)));
            }
        }
    }
    for &of in automated {
        if let Automated::Parameter(s, id) = of
            && s == slot
            && !known.contains(&id)
        {
            items.push((of, session.parameter_name(slot, id)));
        }
    }
    items
}

/// With its group, unless the plug-in says that already: "Main" and "Main Attack".
pub fn parameter_title(info: &ParameterInfo) -> String {
    let (group, title) = (&info.group, &info.title);
    match title.is_empty() {
        true => format!("Parameter {}", info.id),
        false if group.is_empty() || title.starts_with(group.as_str()) => title.clone(),
        false if group.ends_with(title.as_str()) => group.clone(),
        false => format!("{group} {title}"),
    }
}

fn decibels(value: f64) -> String {
    match value {
        value if value <= MIN_VOLUME_DB => "−∞ dB".into(),
        value if value > 0.0 => format!("+{value:.1} dB"),
        value if value > -0.05 => "0.0 dB".into(),
        value => format!("−{:.1} dB", -value),
    }
}

impl Session {
    /// Whether track automation would change, and where controls getting their
    /// first curve stand. Even if nothing changes, the edit needs these values
    /// to tell a matching value from a missing control.
    pub fn automation_along(
        &self,
        saved: &RegionAutomation,
        targets: &[ClipTarget],
        leaves: bool,
    ) -> (bool, BTreeMap<Automated, f64>) {
        let values = RefCell::new(BTreeMap::new());
        let changes = saved.goes_along(self.editor(), targets, leaves, &|project, of| {
            let value = match of {
                Automated::Parameter(slot, id) => self.cached_parameter(slot, id),
                _ => standing_at(project, of),
            }?;
            values.borrow_mut().insert(of, value);
            Some(value)
        });
        (changes, values.into_inner())
    }

    /// Everything on a strip that can have a curve, with names.
    pub fn movables(&self, track: TrackId) -> Vec<Movable> {
        movables(self, track)
    }

    fn parameter_name(&self, slot: SlotId, id: u32) -> String {
        self.editor()
            .parameter_names(slot)
            .find(|(k, _)| *k == id)
            .map_or_else(|| format!("Parameter {id}"), |(_, name)| name.to_owned())
    }

    /// What it is called on its track. `None` for what is not there.
    pub fn name_of(&self, of: Automated) -> Option<String> {
        let (effect, name) = self.names_of(of)?;
        Some(match effect {
            Some(effect) => format!("{effect} {name}"),
            None => name,
        })
    }

    /// The effect that it belongs to, if any, and what it is called there.
    pub fn names_of(&self, of: Automated) -> Option<(Option<String>, String)> {
        let project = self.project();
        if of == Automated::Tempo {
            return Some((None, "Tempo".into()));
        }
        let track = project.track_of(of)?;
        // A plug-in can have thousands, and lanes ask for each frame.
        if let Automated::Parameter(slot, id) = of {
            let place = project.slots(track).iter().position(|it| it.id == slot)?;
            let plugin = project.slot(slot)?.device.plugin()?;
            let list = self.plugin_parameters(slot);
            let info = (list.as_ref()).and_then(|list| list.iter().find(|info| info.id == id));
            let name = info.map_or_else(|| self.parameter_name(slot, id), parameter_title);
            return Some((Some(format!("{} {}", place + 1, plugin.name)), name));
        }
        self.movables(track).into_iter().find_map(|group| {
            let (_, name) = group.items.into_iter().find(|(item, _)| *item == of)?;
            Some(match of {
                Automated::Level(_) => (None, format!("Send to {name}")),
                Automated::Knob(..) => (Some(group.group), name),
                _ => (None, name),
            })
        })
    }

    /// How a value of it is written, with its unit.
    pub fn text_of(&self, of: Automated, value: f64) -> String {
        match of {
            Automated::Tempo => format!("{value} BPM"),
            Automated::Volume(_) | Automated::Level(_) => decibels(value),
            Automated::Pan(_) => match (value * if value < 0.0 { 64.0 } else { 63.0 }).round() {
                0.0 => "0".into(),
                pan if pan > 0.0 => format!("+{pan}"),
                pan => format!("−{}", -pan),
            },
            Automated::Mute(_) => if value >= 0.5 { "On" } else { "Off" }.into(),
            Automated::Parameter(slot, id) => self
                .parameter_text(slot, id, value)
                .unwrap_or_else(|| format!("{:.0}%", 100.0 * value)),
            Automated::Knob(slot, id) => {
                let slot = self.project().slot(slot);
                let parameter = slot.and_then(|slot| parameter(slot, id));
                parameter.map_or_else(String::new, |it| it.text(it.from_unit(value)))
            }
        }
    }

    /// The points that are being written at the moment, and not yet in the project.
    pub fn being_written(&self, of: Automated) -> Option<&[(Ticks, f64)]> {
        if let Automated::Parameter(slot, id) = of {
            return self.parameter_writing(slot, id);
        }
        let pass = self.automation.rides.get(&of)?.pass.as_ref()?;
        Some(&pass.points)
    }

    fn starting_values(&self, of: Automated, take_along: bool) -> Vec<(Automated, f64)> {
        let Some(start) = self.value_of(of) else {
            return Vec::new();
        };
        let mut values = vec![(of, start)];
        if !take_along {
            return values;
        }
        let project = self.project();
        let Some(lead) = project.track_of(of) else {
            return values;
        };
        let (setting, send_slot) = match of {
            Automated::Volume(_) => (Field::GROUP_VOLUME, None),
            Automated::Pan(_) => (Field::GROUP_PAN, None),
            Automated::Mute(_) => (Field::GROUP_MUTE, None),
            Automated::Level(id) => {
                let Some(index) = project.sends(lead).iter().position(|s| s.id == id) else {
                    return values;
                };
                let Some(&setting) = Field::GROUP_SENDS.get(index) else {
                    return values;
                };
                (setting, Some(index))
            }
            _ => return values,
        };
        for track in self.linked(lead, setting) {
            if track == lead {
                continue;
            }
            if matches!(of, Automated::Pan(_))
                && project
                    .track(track)
                    .is_some_and(|t| t.kind == moss_project_model::TrackKind::Folder)
            {
                continue;
            }
            let other = match of {
                Automated::Volume(_) => Automated::Volume(track),
                Automated::Pan(_) => Automated::Pan(track),
                Automated::Mute(_) => Automated::Mute(track),
                Automated::Level(_) => {
                    let Some(send) = send_slot.and_then(|i| project.sends(track).get(i)) else {
                        continue;
                    };
                    Automated::Level(send.id)
                }
                _ => continue,
            };
            if let Some(value) = self.value_of(other) {
                values.push((other, value));
            }
        }
        values
    }

    /// Apply the lead's travel to one member, for both typed and dragged values.
    pub fn linked_value(
        of: Automated,
        target: Automated,
        start: f64,
        initial: f64,
        value: f64,
    ) -> f64 {
        let is_silent = |value: f64| {
            matches!(of, Automated::Volume(_) | Automated::Level(_)) && value <= MIN_VOLUME_DB
        };
        if target == of
            || matches!(of, Automated::Mute(_))
            || is_silent(value) && !is_silent(start)
            || is_silent(start) && is_silent(initial)
        {
            value
        } else if is_silent(start) || is_silent(initial) {
            // Silence is no number that a way could be measured from.
            initial
        } else {
            target.limit(initial + (value - start))
        }
    }

    /// One move from the mixer or an agent, in the control's own units.
    /// Send finished=false for previews, then true on release. A single true
    /// is a typed value or click. The returned tracks include the lead.
    pub fn move_faders(
        &mut self,
        of: Automated,
        value: f64,
        take_along: bool,
        finished: bool,
    ) -> Result<Vec<TrackId>, SessionError> {
        if finished && let Automated::Parameter(slot, id) = of {
            self.set_plugin_parameter(slot, id, value)?;
            return Ok(self.project().track_of(of).into_iter().collect());
        }
        let value = match of {
            Automated::Volume(_) | Automated::Level(_) if value == f64::NEG_INFINITY => {
                MIN_VOLUME_DB
            }
            _ if !value.is_finite() => return Err(SessionError::say("Enter a finite value.")),
            _ => self.editor().limit(of, value),
        };
        if let Automated::Parameter(slot, id) = of {
            self.hold_parameter(slot, id, value)?;
            return Ok(self.project().track_of(of).into_iter().collect());
        }
        self.end_removed_move(of)?;
        let existing = self.automation.gestures.remove(&of);
        let click = finished && existing.is_none();
        let starts = existing.unwrap_or_else(|| self.starting_values(of, take_along));
        let Some(&(_, start)) = starts.first() else {
            return Err(SessionError::say("This control has been removed."));
        };
        let mut tracks = Vec::new();
        let mut fixed = Vec::new();
        for &(target, initial) in &starts {
            if !is_there(self.project(), target) {
                continue;
            }
            // A member that cannot follow must keep reading its curve, even
            // in Touch mode. Holding its current value would write a flat line.
            if matches!(of, Automated::Volume(_) | Automated::Level(_))
                && (start <= MIN_VOLUME_DB) != (initial <= MIN_VOLUME_DB)
            {
                continue;
            }
            let next = Self::linked_value(of, target, start, initial, value);
            let writing = self.core.mix.writes(self.project(), target);
            if click && !writing && moving_curve(self.project(), target).is_some() {
                continue;
            }
            tracks.extend(self.project().track_of(target));
            if click && !(self.core.transport.playing && writing) {
                fixed.push((target, next));
            } else {
                self.automation
                    .hold(&mut self.core, of, target, next, !click);
            }
        }
        if click {
            commit(&mut self.core, Vec::new(), fixed, None)?;
        } else {
            self.automation.gestures.insert(of, starts);
            if finished {
                self.release(of)?;
            }
        }
        Ok(tracks)
    }

    /// While held, preview locally. Release makes one shared edit.
    pub fn hold(&mut self, of: Automated, value: f64) {
        if (is_there(self.project(), of) || matches!(of, Automated::Parameter(..)))
            && let Err(error) = self.move_faders(of, value, true, false)
        {
            self.core.notice(error);
        }
    }

    pub fn release(&mut self, of: Automated) -> Result<(), SessionError> {
        self.end_move(of, false)
    }

    fn end_move(&mut self, of: Automated, cancel: bool) -> Result<(), SessionError> {
        if let Automated::Parameter(slot, id) = of {
            self.release_parameter(slot, id, cancel);
            return Ok(());
        }
        if self.end_removed_move(of)? {
            return Ok(());
        }
        self.release_automation(&[of], cancel, None)
    }

    fn end_removed_move(&mut self, of: Automated) -> Result<bool, EditError> {
        // The view can end a drag after an edit or Undo, before the next session tick.
        if self.automation.gestures.contains_key(&of) && !is_there(self.project(), of) {
            self.automation.release_missing(&mut self.core)?;
            return Ok(true);
        }
        Ok(false)
    }

    pub(crate) fn release_automation(
        &mut self,
        leads: &[Automated],
        cancel: bool,
        knobs: Option<PlainKnobs<'_>>,
    ) -> Result<(), SessionError> {
        let release = if cancel {
            Release::Cancelled
        } else {
            Release::Normal
        };
        Ok(self
            .automation
            .end_moves(&mut self.core, leads, release, knobs)?)
    }

    /// Loads a sound into a device. A knob that goes on there as a hand has left it, until playback
    /// stops, would hide its new value and write the old one over it. So it ends here, in the same
    /// step, and what it has written stays. In Write it goes on with the new value. A hand that
    /// still holds a knob notices nothing, but what went on before it took the knob ends in the
    /// same way. A knob that the sound leaves alone goes on.
    pub(crate) fn load_over_rides(
        &mut self,
        label: &str,
        slot: SlotId,
        has: impl Fn(u16) -> bool,
        load: impl FnOnce(&mut Editor) -> Result<(), EditError>,
    ) -> Result<(), EditError> {
        let (core, automation) = (&mut self.core, &mut self.automation);
        automation.tick(core);
        let is_set =
            |of: &Automated| matches!(of, Automated::Knob(there, id) if *there == slot && has(*id));
        let left = automation.rides.iter().filter(|(of, _)| is_set(of));
        let left = left.filter_map(|(of, ride)| match (&ride.before_hold, ride.is_held) {
            (_, false) => Some((*of, ride.pass.clone())),
            (Some(before), true) => Some((*of, Some(before.pass.clone()))),
            (None, true) => None,
        });
        let left: Vec<_> = left.collect();
        let is_write = |of| core.mix.mode_of(core.editor.project(), of) == AutomationMode::Write;
        let (going_on, over): (Vec<_>, Vec<_>) =
            left.into_iter().partition(|(of, _)| is_write(*of));
        let finished = over.iter().filter_map(|(of, pass)| {
            let pass = pass.clone()?;
            let end = End::At(pass.last());
            Some((*of, pass, end))
        });
        let finished: Vec<_> = finished.collect();
        let length = core.editor.history_len();
        if finished.is_empty() {
            load(&mut core.editor)?;
        } else {
            let cycle = core.transport.active_cycle();
            core.editor.group(label, |editor| {
                load(editor)?;
                write_passes(editor, finished, cycle)
            })?;
        }
        for (of, _) in over {
            if let Some(ride) = automation.rides.get_mut(&of).filter(|ride| ride.is_held) {
                ride.before_hold = None;
                continue;
            }
            automation.rides.remove(&of);
            core.mix.held.remove(&of);
            core.mix.is_new = true;
        }
        let step = core.editor.changes_since(length).next_back();
        let step = step.map(|change| change.id);
        // The song can have all of it already, while a hand has moved a knob since. What has put it
        // into the song counts then, because its undo takes it out.
        let step_of = |editor: &Editor, of: Automated, now: f64, value: f64| match of {
            Automated::Knob(slot, id) if step.is_none() && now != value => {
                editor.knob_set_by(slot, id)
            }
            _ => step,
        };
        let here = core.engine.playhead() as Ticks;
        for (of, _) in going_on {
            let Some(value) = standing_at(core.editor.project(), of) else {
                continue;
            };
            let Some(ride) = automation.rides.get_mut(&of) else {
                continue;
            };
            if ride.is_held {
                if let Some(before) = &mut ride.before_hold {
                    before.pass.jump(here, before.value, value);
                    let step = step_of(&core.editor, of, before.value, value);
                    before.loads.put(before.value, step, value);
                    before.value = value;
                }
                continue;
            }
            let mut loads = std::mem::take(&mut ride.loads);
            let now = core.mix.held.get(&of).copied().unwrap_or(value);
            automation.hold(core, of, of, value, false);
            if let (Some(ride), Some(&value)) =
                (automation.rides.get_mut(&of), core.mix.held.get(&of))
            {
                loads.put(now, step_of(&core.editor, of, now, value), value);
                ride.loads = loads;
            }
        }
        Ok(())
    }

    /// Lets go as if nobody had touched it. What it has written stays.
    pub fn cancel_hold(&mut self, of: Automated) {
        if let Err(error) = self.end_move(of, true) {
            self.core.notice(error);
        }
    }

    /// Drops the hand's part of an open pass. Passes already closed stay in the song.
    pub fn drop_hold(&mut self, slot: SlotId, knobs: &[u16]) {
        let mut held = false;
        for &id in knobs {
            let of = Automated::Knob(slot, id);
            self.automation.gestures.remove(&of);
            held |= self.is_held(of);
        }
        if !held {
            return;
        }
        let core = &mut self.core;
        let automation = &mut self.automation;
        // The transport can end a pass before the next tick sees it.
        if automation.jumps != core.jumps {
            automation.tick(core);
        } else {
            automation.check_cycle(core);
        }
        let here = core.engine.playhead() as Ticks;
        for &id in knobs {
            let of = Automated::Knob(slot, id);
            let Some(ride) = automation.rides.get_mut(&of).filter(|ride| ride.is_held) else {
                continue;
            };
            if let Some(BeforeHold {
                mut pass,
                value,
                loads,
            }) = ride.before_hold.take()
            {
                if here >= pass.last() {
                    pass.note(here, value);
                }
                ride.pass = Some(pass);
                ride.loads = loads;
                ride.is_held = false;
                core.mix.held.insert(of, value);
            } else {
                automation.rides.remove(&of);
                core.mix.held.remove(&of);
            }
            core.mix.is_new = true;
        }
    }

    /// A click or a typed value. A switch stays as it is until the next click,
    /// also in Touch.
    pub fn set_value(&mut self, of: Automated, value: f64) -> Result<(), SessionError> {
        self.move_faders(of, value, true, true).map(drop)
    }

    /// Where it is heard now: in the hand, on its curve at the playhead, or where it
    /// stands. In the units of [`Automated`]. `None` for what is not there.
    pub fn value_of(&self, of: Automated) -> Option<f64> {
        if let Automated::Parameter(slot, id) = of {
            let project = self.project();
            project.slot(slot)?.device.plugin()?;
            if !self.parameter_overridden(slot, id)
                && let Some(value) = self.moved_to(of)
            {
                return Some(value);
            }
            return self.plugin_parameter(slot, id);
        }
        self.moved_to(of)
            .or_else(|| standing_at(self.project(), of))
    }

    /// Where a hand or a curve has moved it.
    pub(crate) fn moved_to(&self, of: Automated) -> Option<f64> {
        if let Some(value) = self.core.mix.held.get(&of) {
            return Some(*value);
        }
        let curve = moving_curve(self.project(), of)?;
        Some(curve.at(self.core.engine.playhead().max(0.0)))
    }

    /// The tracks on which something is in a hand, or goes on as a hand has left it.
    pub fn held_tracks(&self) -> BTreeSet<TrackId> {
        let held = self.core.mix.held.keys();
        held.filter_map(|of| self.project().track_of(*of))
            .chain(self.held_plugin_tracks())
            .collect()
    }

    /// Whether somebody here has it in their hand, after [`hold`](Self::hold).
    pub fn is_held(&self, of: Automated) -> bool {
        if let Automated::Parameter(slot, id) = of {
            return self.parameter_held(slot, id);
        }
        let ride = self.automation.rides.get(&of);
        ride.is_some_and(|ride| ride.is_held)
    }

    /// Whether its moves are being written.
    pub fn is_writing(&self, of: Automated) -> bool {
        self.being_written(of).is_some()
    }

    /// Points where regions begin and end, with the value that is there, so that the
    /// curve can be changed inside of them. `twice` also puts one just outside of
    /// each border, so that nothing changes there. Region automation ends at
    /// the last tick inside the window and has no outside points.
    pub fn points_at_borders(
        &mut self,
        of: Automated,
        clips: &[ClipId],
        twice: bool,
    ) -> Result<Vec<PointId>, SessionError> {
        let project = self.core.editor.project();
        let curve = project.curve(of);
        let value = |tick: Ticks| {
            if let Some(curve) = curve {
                return Ok(curve.at(tick as f64));
            }
            if let Automated::Parameter(slot, id) = of {
                return self
                    .plugin_parameter(slot, id)
                    .or_else(|| {
                        self.plugin_parameters(slot)?
                            .iter()
                            .find(|p| p.id == id)
                            .map(|p| p.default_normalized)
                    })
                    .ok_or_else(|| {
                        SessionError::say("Wait for a parameter value or draw a point first.")
                    });
            }
            standing_at(project, of).ok_or_else(|| SessionError::say("This has been removed."))
        };
        let region = matches!(of, Automated::Parameter(..))
            && project
                .track_of(of)
                .and_then(|track| project.track(track))
                .is_some_and(|t| t.kind == TrackKind::Instrument);
        let ramp = RAMP / 4.0;
        let mut ticks = BTreeSet::new();
        let mut borders = BTreeSet::new();
        for clip in clips {
            let clip = project.clip(*clip);
            let clip = clip.ok_or_else(|| SessionError::say("This region has been removed."))?;
            if region {
                // The far edge is exclusive and repeats share the first pass.
                let first = clip.start.max(clip.to_timeline(0));
                if first < clip.end() {
                    for tick in [first, clip.end() - 1] {
                        if borders.insert((clip.source, clip.to_source(tick))) {
                            ticks.insert(tick);
                        }
                    }
                }
                continue;
            }
            let (start, end) = (clip.start, clip.repeats_until);
            ticks.extend([start, end]);
            if twice {
                ticks.extend([
                    start + project.tempo().ticks_for_seconds(start, -ramp) as Ticks,
                    end + project.tempo().ticks_for_seconds(end, ramp) as Ticks,
                ]);
            }
        }
        let is_there = |tick: &Ticks| project.points(of).iter().any(|it| it.tick == *tick);
        ticks.retain(|tick| (0..MAX_TIME).contains(tick) && !is_there(tick));
        let points = ticks
            .into_iter()
            .map(|tick| Ok((tick, value(tick)?)))
            .collect::<Result<Vec<_>, SessionError>>()?;
        match points.is_empty() {
            true => Ok(Vec::new()),
            false => Ok(self.core.editor.add_points(of, &points)?),
        }
    }

    pub fn automation_mode(&self, track: TrackId) -> AutomationMode {
        self.core.mix.modes.get(&track).copied().unwrap_or_default()
    }

    /// Only for this computer. What was being written on these tracks ends.
    pub fn set_automation_mode(&mut self, tracks: &[TrackId], mode: AutomationMode) {
        let tracks: BTreeSet<_> = tracks
            .iter()
            .flat_map(|&t| self.linked(t, Field::GROUP_AUTOMATION_MODE))
            .collect();
        let is_of_them = |core: &Core, of: Automated| {
            let track = core.editor.project().track_of(of);
            track.is_some_and(|track| tracks.contains(&track))
        };
        self.automation.finish(&mut self.core, is_of_them);
        for track in &tracks {
            match mode {
                AutomationMode::Read => self.core.mix.modes.remove(track),
                _ => self.core.mix.modes.insert(*track, mode),
            };
        }
        self.core.changed.tracks = true;
    }
}

#[test]
fn a_fader_that_cannot_follow_does_not_write_over_automation() {
    use crate::{AutomationMode, support::Rig};
    use moss_project_model::{Automated::Volume, TrackKind};
    let mut s = Rig::new("Anna");
    let [a, b] = ["Voice", "Room"].map(|name| {
        s.edit(|e| e.add_track(TrackKind::Audio, name, None))
            .unwrap()
    });
    s.edit(|e| e.add_group("Pair", 1, &[a, b])).unwrap();
    s.edit(|e| e.set_volume(a, MIN_VOLUME_DB)).unwrap();
    s.edit(|e| e.add_points(Volume(b), &[(0, -12.), (20000, -2.)]))
        .unwrap();
    s.set_automation_mode(&[b], AutomationMode::Touch);
    let before = s.project().points(Volume(b)).to_vec();
    s.play();
    s.play_for(std::time::Duration::from_millis(100));
    s.hold(Volume(a), -30.);
    s.play_for(std::time::Duration::from_millis(100));
    s.release(Volume(a)).unwrap();
    s.stop();
    assert_eq!(&*s.project().points(Volume(b)), before.as_slice());
}

#[test]
fn a_group_is_named_once() {
    let name = |group: &str, title: &str| {
        parameter_title(&ParameterInfo {
            id: 7,
            group: group.into(),
            title: title.into(),
            short_title: String::new(),
            units: String::new(),
            step_count: 0,
            default_normalized: 0.,
            can_automate: true,
            is_read_only: false,
            is_hidden: false,
            is_list: false,
            is_bypass: false,
        })
    };
    assert_eq!(name("Main", "Attack"), "Main Attack");
    assert_eq!(name("Main", "Main Attack"), "Main Attack");
    assert_eq!(name("", "Attack"), "Attack");
    assert_eq!(name("Main", ""), "Parameter 7");
}
