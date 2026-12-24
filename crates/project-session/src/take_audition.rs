//! Hearing a take without choosing it, on this computer only.
//!
//! The song is planned as if the take were chosen, and nothing in the project changes. If
//! nothing plays, the engine plays the take once while the transport goes on saying that it
//! stands. So nothing is written, and nobody else is told.

use std::time::{Duration, Instant};

use moss_project_model::{
    Automated, Choice, Clip, ClipId, Dirty, Loop, Project, TakeId, Ticks, TrackId, TrackKind,
};

use crate::session::STILL_WRITING;
use crate::state::Core;
use crate::{Session, SessionError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuditionedTake {
    pub clip: ClipId,
    pub take: TakeId,
    /// The end is exclusive.
    pub range: (Ticks, Ticks),
    pub is_held: bool,
    /// False while the files are being prepared.
    pub is_playing: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct TakeAudition {
    info: AuditionedTake,
    place: (TrackId, Ticks, Ticks, Loop, Ticks),
    since: Instant,
    /// Where the playhead stood if nothing played.
    rest: Option<Ticks>,
    /// Those of [`Core`]. If there are more, somebody has moved the transport.
    jumps: u64,
    pass: u32,
}

fn place(clip: &Clip) -> (TrackId, Ticks, Ticks, Loop, Ticks) {
    (
        clip.track,
        clip.start,
        clip.end(),
        clip.looped,
        clip.repeats_until,
    )
}

fn take_range(project: &Project, clip: &Clip) -> (Ticks, Ticks) {
    // A take of notes includes the parts copied from the previous pass.
    if clip.kind == TrackKind::Instrument {
        return (clip.start, clip.repeats_until);
    }
    let Some(section) = project.sections(clip).into_iter().next() else {
        return (clip.start, clip.start);
    };
    let a = clip.to_timeline(section.start);
    let b = clip.to_timeline(section.end);
    let end = if clip.repeats_until > clip.end() {
        clip.repeats_until
    } else {
        a.max(b)
    };
    (a.min(b), end)
}

impl Core {
    pub fn rest_position(&self) -> Option<Ticks> {
        self.audition.filter(|run| run.jumps == self.jumps)?.rest
    }

    pub fn shared_playhead(&self) -> f64 {
        self.rest_position()
            .map_or_else(|| self.engine.playhead(), |at| at as f64)
    }

    pub fn private_at(&self, time: u64) -> bool {
        self.private_until.is_some_and(|end| time <= end)
    }

    fn pass(&self) -> u32 {
        self.engine
            .heard_at(self.engine.host_time())
            .filter(|at| at.playing)
            .map_or(0, |at| at.pass)
    }
}

impl Session {
    pub fn auditioned_take(&self) -> Option<AuditionedTake> {
        Some(self.core.audition?.info)
    }

    /// Listen in the current mix. From rest, play the range once and return.
    /// During playback a held take stays on until release, even across a cycle.
    pub fn audition_take(
        &mut self,
        clip: ClipId,
        take: TakeId,
        range: Option<(Ticks, Ticks)>,
        is_held: bool,
    ) -> Result<(), SessionError> {
        self.end_audition();
        if self.has_pending_recording() {
            let message = if !self.transport().recording && !self.recording.is_recovering() {
                STILL_WRITING
            } else {
                "Stop recording to listen to a take."
            };
            return Err(SessionError::say(message));
        }
        let (project, dirty) = self.try_take(clip, take)?;
        let region = project.clip(clip).expect("just chose its take");
        let here = self.playhead();
        let rest = (!self.transport().playing).then_some(here.round() as Ticks);
        let range = self.audition_range(&project, region, range);
        let at = if rest.is_some() { range.0 as f64 } else { here };
        self.check_mix(region, at)?;
        self.sounds.check_take(&project, region, take)?;
        if range.0 >= range.1 {
            return Err(SessionError::say(
                "There is no take in this range. Choose a range inside the region.",
            ));
        }
        if !(range.0 as f64..range.1 as f64).contains(&at) {
            return Err(SessionError::say(
                "Playback is outside this take. Stop it, or move the playhead into the take.",
            ));
        }
        self.planner.try_take(&project, &dirty, &self.sounds);
        let run = TakeAudition {
            info: AuditionedTake {
                clip,
                take,
                range,
                is_held,
                is_playing: false,
            },
            place: place(region),
            since: Instant::now(),
            rest,
            jumps: self.core.jumps,
            pass: self.core.pass(),
        };
        self.core.audition = Some(run);
        self.core.changed.transport = true;
        self.prepare_take(run);
        if !self.planner.hearing_take {
            self.update_needs();
        }
        Ok(())
    }

    fn try_take(&mut self, clip: ClipId, take: TakeId) -> Result<(Project, Dirty), SessionError> {
        self.edit(|e| e.preview(|e| e.choose_take(clip, Choice::Take(take))))
            .map_err(SessionError::from)
    }

    fn audition_range(
        &self,
        project: &Project,
        clip: &Clip,
        range: Option<(Ticks, Ticks)>,
    ) -> (Ticks, Ticks) {
        if let Some((start, end)) = range {
            return (start.max(clip.start), end.min(clip.repeats_until));
        }
        let (start, end) = take_range(project, clip);
        if !self.transport().playing
            && let Some((from, to)) = self.transport().active_cycle()
            && from < end
            && to > start
        {
            return (start.max(from), end.min(to));
        }
        (start, end)
    }

    fn check_mix(&self, clip: &Clip, at: f64) -> Result<(), SessionError> {
        let project = self.project();
        let mix = &self.core.mix;
        for id in std::iter::once(clip.track).chain(project.ancestors(clip.track)) {
            let Some(track) = project.track(id) else {
                continue;
            };
            let mute = Automated::Mute(id);
            let value = mix
                .held
                .get(&mute)
                .copied()
                .or_else(|| project.heard_curve(mute).map(|curve| curve.at(at)));
            if value.map_or(track.muted, |v| v >= 0.5) {
                return Err(SessionError::say(format!(
                    "“{}” is muted. Unmute it to hear the take.",
                    track.name
                )));
            }
        }
        if clip.muted {
            return Err(SessionError::say(
                "This region is muted. Unmute it to hear the take.",
            ));
        }
        if mix.solo.silences(clip.track)
            && let Some(track) = project.track(clip.track)
        {
            return Err(SessionError::say(format!(
                "“{}” is silent because another track is soloed. End solo to hear the take.",
                track.name
            )));
        }
        Ok(())
    }

    /// Restore the real plan before another command can start the engine.
    pub fn end_audition(&mut self) {
        let Some(run) = self.core.audition.take() else {
            return;
        };
        let core = &mut self.core;
        let moved = core.jumps != run.jumps;
        if run.info.is_playing && run.rest.is_some() {
            // The room can announce Play before it actually starts the engine.
            if !core.transport.playing || !moved {
                core.engine.stop();
            }
            core.engine.set_loop(core.transport.active_cycle());
            core.private_until = Some(core.engine.host_time());
        }
        self.planner.end_audition();
        core.changed.transport = true;
        if !run.info.is_playing {
            return self.update_needs();
        }
        core.mix.is_new = true;
        self.update_plan();
        if !moved
            && !self.transport().playing
            && let Some(rest) = run.rest
        {
            self.core.engine.seek(rest);
        }
    }

    pub(crate) fn check_audition(&mut self, changed: bool) {
        let Some(run) = self.core.audition else {
            return;
        };
        let (start, end) = run.info.range;
        let outside = || !(start as f64..end as f64).contains(&self.playhead());
        let moved = self.core.jumps != run.jumps;
        let ended = if run.rest.is_some() {
            self.transport().playing || moved || (run.info.is_playing && outside())
        } else {
            !self.transport().playing
                || (!run.info.is_held && (moved || outside() || self.core.pass() > run.pass))
        };
        if ended {
            return self.end_audition();
        }
        if changed && let Err(error) = self.replan_take(run) {
            if !run.info.is_playing {
                self.core.notice(error.to_string());
            }
            return self.end_audition();
        }
        if !run.info.is_playing {
            self.prepare_take(run);
        }
    }

    fn replan_take(&mut self, run: TakeAudition) -> Result<(), SessionError> {
        let (project, dirty) = self.try_take(run.info.clip, run.info.take)?;
        let clip = project.clip(run.info.clip).expect("just chose its take");
        if place(clip) != run.place {
            return Err(SessionError::say(
                "The region moved. Listen to it in its new place.",
            ));
        }
        self.sounds.check_take(&project, clip, run.info.take)?;
        self.planner.try_take(&project, &dirty, &self.sounds);
        Ok(())
    }

    fn prepare_take(&mut self, mut run: TakeAudition) {
        let ready = self
            .sounds
            .is_settled(self.planner.audition_needs(run.info.range));
        if ready.is_err() || run.since.elapsed() >= Duration::from_secs(30) {
            let project = self.project();
            let name = project
                .clip(run.info.clip)
                .and_then(|clip| project.takes_of(clip))
                .map_or("Take", |folder| folder.name_of(Choice::Take(run.info.take)));
            let message = format!("“{name}” could not be prepared in time. Try again.");
            self.core.notice(message);
            return self.end_audition();
        }
        if !matches!(ready, Ok(true)) {
            return;
        }
        run.info.is_playing = true;
        self.core.audition = Some(run);
        self.core.changed.transport = true;
        self.planner.hearing_take = true;
        self.core.mix.is_new = true;
        self.update_plan();
        if run.rest.is_some() {
            let core = &mut self.core;
            core.private_until = Some(u64::MAX);
            core.engine.set_loop(None);
            core.engine.seek(run.info.range.0);
            core.engine.play();
        }
    }
}
