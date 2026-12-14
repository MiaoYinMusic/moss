//! Faders and knobs in somebody's hand, and how their moves become automation.
//!
//! What is held is heard at once, instead of its curve and of the value in the
//! project. Only letting go makes an edit, so that others get one change and not a
//! hundred. While something plays, a track in one of the writing modes keeps the
//! whole ride as points.

use std::collections::{BTreeMap, BTreeSet};

use moss_model::{Automated, Bpm, MAX_TIME, Motion, Project, Ticks, TrackId};

use crate::effects::{set, standing_at};
use crate::state::Core;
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
const TOLERANCE: f64 = 0.002;
/// The way back to the old curve takes this many seconds, as in Logic.
const RAMP: f64 = 0.2;

#[derive(Default)]
pub(crate) struct Automation {
    rides: BTreeMap<Automated, Ride>,
    /// The last of [`Core::jumps`] that was seen.
    jumps: u64,
}

struct Ride {
    /// Otherwise it goes on with its last value.
    is_held: bool,
    /// `None` while nothing is written.
    pass: Option<Pass>,
}

/// A ride over a part of the song, without a jump.
struct Pass {
    start: Ticks,
    points: Vec<(Ticks, f64)>,
}

/// How a pass ends.
#[derive(Clone, Copy)]
enum End {
    /// Goes back to what was there before.
    At(Ticks),
    /// The song goes on at the beginning of the cycle.
    OfCycle(Ticks),
}

impl Pass {
    fn new(tick: Ticks, value: f64) -> Self {
        Self {
            start: tick,
            points: vec![(tick, value)],
        }
    }

    fn last(&self) -> Ticks {
        self.points.last().map_or(self.start, |(tick, _)| *tick)
    }

    fn note(&mut self, tick: Ticks, value: f64) {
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
    fn finish(mut self, of: Automated, end: End, bpm: Bpm) -> (std::ops::Range<Ticks>, Self) {
        let last = self.points.last().map_or(0.0, |(_, value)| *value);
        let after = match end {
            End::At(tick) if of.motion() != Motion::Step => {
                let tick = tick.max(self.start);
                self.note(tick, last);
                tick + (RAMP * bpm.get() / 60.0 * moss_model::TICKS_PER_QUARTER as f64) as Ticks
            }
            End::At(tick) | End::OfCycle(tick) => {
                // The end itself belongs to what comes after it.
                let before = (tick - 1).max(self.start);
                self.points.retain(|(tick, _)| *tick <= before);
                self.note(before, last);
                tick
            }
        };
        self.points = of.thinned(&self.points, TOLERANCE);
        (self.start..after.clamp(self.start + 1, MAX_TIME), self)
    }
}

impl Automation {
    /// Goes on with what is being written. The edits are in the project
    /// afterwards.
    pub fn tick(&mut self, core: &mut Core) {
        let has_jumped = std::mem::replace(&mut self.jumps, core.jumps) != core.jumps;
        let project = core.editor.project();
        self.rides.retain(|of, _| is_there(project, *of));
        if has_jumped || !core.transport.playing {
            self.finish(core, |_, _| true);
        }
        let here = core.engine.playhead();
        if core.transport.playing && here >= 0.0 {
            let here = here as Ticks;
            self.begin(core, here);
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

    /// Everything that has to be written from here on.
    fn begin(&mut self, core: &mut Core, here: Ticks) {
        let project = core.editor.project();
        for (track, mode) in &core.mix.modes {
            if *mode != AutomationMode::Write {
                continue;
            }
            for of in project.automated(*track) {
                if project.heard_curve(of).is_none() || self.rides.contains_key(&of) {
                    continue;
                }
                let value = project.curve(of).map(|curve| curve.at(here as f64));
                core.mix.held.insert(of, value.unwrap_or_default());
                core.mix.is_new = true;
                let ride = Ride {
                    is_held: false,
                    pass: None,
                };
                self.rides.insert(of, ride);
            }
        }
        for (of, ride) in &mut self.rides {
            if let (None, Some(value)) = (&ride.pass, core.mix.held.get(of))
                && core.mix.writes(project, *of)
            {
                ride.pass = Some(Pass::new(here, *value));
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
            let next = Pass::new(start.min(here), *value);
            let done = std::mem::replace(pass, next);
            pass.note(here, *value);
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
            if let Some(pass) = ride.pass.take() {
                let last = pass.last();
                finished.push((*of, pass, End::At(last)));
            }
            ride.is_held
        });
        write(core, finished);
    }

    /// Writes everything, because the project closes.
    pub fn close(&mut self, core: &mut Core) {
        self.finish(core, |_, _| true);
        self.rides.clear();
    }

    fn hold(&mut self, core: &mut Core, of: Automated, value: f64, is_held: bool) {
        let here = core.engine.playhead();
        let ride = self.rides.entry(of).or_insert(Ride {
            is_held,
            pass: None,
        });
        ride.is_held = is_held;
        let value = of.limit(value);
        let is_playing = core.transport.playing && self.jumps == core.jumps;
        // What goes on is noted in every tick.
        if ride.pass.is_none()
            && is_playing
            && here >= 0.0
            && core.mix.writes(core.editor.project(), of)
        {
            ride.pass = Some(Pass::new(here as Ticks, value));
        }
        core.mix.is_new |= core.mix.held.insert(of, value) != Some(value);
    }

    /// Returns what was in the hand, and its pass if it ends here.
    fn release(&mut self, core: &mut Core, of: Automated) -> Option<(f64, Option<Pass>)> {
        let ride = self.rides.get_mut(&of)?;
        ride.is_held = false;
        let mode = core.mix.mode_of(core.editor.project(), of);
        if ride.pass.is_some() && mode != AutomationMode::Touch {
            return None;
        }
        let pass = self.rides.remove(&of)?.pass;
        core.mix.is_new = true;
        Some((core.mix.held.remove(&of)?, pass))
    }
}

/// 10 ms at a usual tempo.
const TINY: Ticks = 200;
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
    let bpm = core.editor.project().bpm();
    let result = core.editor.group("Write Automation", |editor| {
        for (of, pass, end) in finished {
            let Some(fixed) = standing_at(editor.project(), of) else {
                continue;
            };
            let (range, pass) = pass.finish(of, end, bpm);
            editor.write_automation(of, range, &pass.points, fixed)?;
        }
        Ok(())
    });
    if let Err(error) = result {
        core.notice(SessionError::from(error).to_string());
    }
}

impl Session {
    /// Moves a fader, a knob or a send that somebody holds. It is heard at once, for
    /// this person only, and is in no project until [`release`](Self::release).
    /// `value` is in the units of [`Automated`].
    pub fn hold(&mut self, of: Automated, value: f64) {
        if value.is_finite() && is_there(self.core.editor.project(), of) {
            self.automation.hold(&mut self.core, of, value, true);
        }
    }

    /// Lets go of it. What that does is up to the curve and the mode of the track:
    ///
    /// * Without a curve, it stays where it is, for everybody.
    /// * While something plays, Touch, Latch and Write make a curve of its moves.
    /// * Otherwise they put one point at the playhead.
    /// * In Read, it goes back to the curve.
    pub fn release(&mut self, of: Automated) -> Result<(), SessionError> {
        let Some((value, pass)) = self.automation.release(&mut self.core, of) else {
            return Ok(());
        };
        if let Some(pass) = pass {
            let here = self.core.engine.playhead().max(0.0) as Ticks;
            let end = End::At(here.max(pass.last()));
            write(&mut self.core, vec![(of, pass, end)]);
            return Ok(());
        }
        self.put(of, value)
    }

    /// Lets go of it as if nobody had touched it. What it has written stays.
    pub fn cancel_hold(&mut self, of: Automated) {
        if let Some((_, Some(pass))) = self.automation.release(&mut self.core, of) {
            let end = End::At(pass.last());
            write(&mut self.core, vec![(of, pass, end)]);
        }
    }

    /// A click on a switch, or a value that was typed in: like
    /// [`hold`](Self::hold) and [`release`](Self::release) in one. A switch stays as
    /// it is until the next click, also in Touch.
    pub fn set_value(&mut self, of: Automated, value: f64) -> Result<(), SessionError> {
        let project = self.core.editor.project();
        if !value.is_finite() || !is_there(project, of) {
            return Err(SessionError::say("This has been removed."));
        }
        if self.core.transport.playing && self.core.mix.writes(project, of) {
            self.automation.hold(&mut self.core, of, value, false);
            return Ok(());
        }
        self.put(of, of.limit(value))
    }

    /// While nothing is being written.
    fn put(&mut self, of: Automated, value: f64) -> Result<(), SessionError> {
        let project = self.core.editor.project();
        if project.heard_curve(of).is_none() {
            return Ok(set(&mut self.core.editor, of, value)?);
        }
        if !self.core.mix.writes(project, of) {
            return Ok(());
        }
        let here = self.core.engine.playhead().max(0.0) as Ticks;
        let points = project.points(of);
        let there = points.iter().rev().find(|point| point.tick == here);
        let editor = &mut self.core.editor;
        match there {
            Some(point) => {
                let point = moss_model::Point { value, ..*point };
                editor.change_points(of, &[point], "Change Automation")?;
            }
            None => drop(editor.add_points(of, &[(here, value)])?),
        }
        Ok(())
    }

    /// Where it is heard now: in the hand, on its curve at the playhead, or where it
    /// stands. In the units of [`Automated`]. `None` for what is not there.
    pub fn value_of(&self, of: Automated) -> Option<f64> {
        self.moved_to(of)
            .or_else(|| standing_at(self.project(), of))
    }

    /// Where a hand or a curve has moved it.
    pub(crate) fn moved_to(&self, of: Automated) -> Option<f64> {
        if let Some(value) = self.core.mix.held.get(&of) {
            return Some(*value);
        }
        let curve = self.project().heard_curve(of)?;
        Some(curve.at(self.core.engine.playhead().max(0.0)))
    }

    /// The tracks on which something is in a hand, or goes on as a hand has left it.
    pub fn held_tracks(&self) -> BTreeSet<TrackId> {
        let held = self.core.mix.held.keys();
        held.filter_map(|of| self.project().track_of(*of)).collect()
    }

    /// Whether somebody here has it in their hand, after [`hold`](Self::hold).
    pub fn is_held(&self, of: Automated) -> bool {
        let ride = self.automation.rides.get(&of);
        ride.is_some_and(|ride| ride.is_held)
    }

    /// Whether its moves are being written.
    pub fn is_writing(&self, of: Automated) -> bool {
        let ride = self.automation.rides.get(&of);
        ride.is_some_and(|ride| ride.pass.is_some())
    }

    pub fn automation_mode(&self, track: TrackId) -> AutomationMode {
        self.core.mix.modes.get(&track).copied().unwrap_or_default()
    }

    /// Only for this computer. What was being written on these tracks ends.
    pub fn set_automation_mode(&mut self, tracks: &[TrackId], mode: AutomationMode) {
        let tracks: BTreeSet<_> = tracks.iter().copied().collect();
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
