//! Hearing a take without choosing it, on this computer only.
//!
//! The song is planned as if the take were chosen, and nothing in the project changes. If
//! nothing plays, the engine plays the take once while the transport goes on saying that it
//! stands. So nothing is written, and nobody else is told.

use std::time::{Duration, Instant};

use moss_audio_engine::host_time_from_nanos;
use moss_project_model::{
    Automated, Choice, Clip, ClipId, Dirty, Loop, Project, TakeId, Ticks, TrackId, TrackKind,
};

use crate::automation::TINY;
use crate::session::DISK_FULL;
use crate::sharing::lead;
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
    /// That of [`Core`]. If there are more, somebody has moved the transport.
    jumps: u64,
    /// The last place that was heard. If playback is before it, the cycle has jumped.
    here: f64,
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

    /// Something is auditioned from rest.
    pub fn is_heard_alone(&self) -> bool {
        self.audition.is_some_and(|run| run.rest.is_some())
    }

    pub fn playing_from_rest(&self) -> bool {
        self.audition
            .is_some_and(|run| run.rest.is_some() && run.info.is_playing)
    }

    pub fn shared_playhead(&self) -> f64 {
        self.rest_position()
            .map_or_else(|| self.engine.playhead(), |at| at as f64)
    }

    pub fn private_at(&self, time: u64) -> bool {
        self.private.contains(&time)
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
        if self.transport().recording {
            return Err(SessionError::say("Stop recording to listen to a take."));
        }
        self.check_recordings()?;
        if self.recording.is_refused() {
            return Err(SessionError::say(DISK_FULL));
        }
        let (project, dirty) = self.try_take(clip, take)?;
        let region = project.clip(clip).expect("just chose its take");
        let here = self.playhead();
        let rest = (!self.transport().playing).then_some(here.round() as Ticks);
        let range = self.audition_range(&project, region, range);
        let at = if rest.is_some() { range.0 as f64 } else { here };
        self.check_mix(region, at)?;
        self.check_takes(&project, &dirty, region, take)?;
        if range.0 >= range.1 {
            return Err(SessionError::say(
                "The take is not in this range. Choose a range inside the take.",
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
            here,
        };
        self.core.audition = Some(run);
        self.core.changed.transport = true;
        if let Err(error) = self.prepare_take(run) {
            self.end_audition();
            return Err(error);
        }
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
        let (start, end) = take_range(project, clip);
        let cycle = self.transport().active_cycle();
        let cycle =
            cycle.filter(|(from, to)| !self.transport().playing && *from < end && *to > start);
        let (from, to) = range.or(cycle).unwrap_or((start, end));
        (start.max(from), end.min(to))
    }

    /// The other microphones that change with it must be there too.
    fn check_takes(
        &self,
        project: &Project,
        dirty: &Dirty,
        clip: &Clip,
        take: TakeId,
    ) -> Result<(), SessionError> {
        self.sounds.check_take(project, clip, take)?;
        for other in dirty.tracks.iter().flat_map(|id| project.clips_on(*id)) {
            let before = self.project().clip(other.id).and_then(|c| c.chosen);
            if let Some(Choice::Take(take)) = other.chosen.map(|c| c.choice)
                && before != other.chosen
            {
                self.sounds.check_take(project, other, take)?;
            }
        }
        Ok(())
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
        if self.recording.replaces_regions(clip.track)
            && let Some(track) = project.track(clip.track)
        {
            return Err(SessionError::say(format!(
                "“{}” plays its input. Turn off its input monitoring to hear the take.",
                track.name
            )));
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
        let moved = self.core.jumps != run.jumps;
        if run.info.is_playing && run.rest.is_some() {
            // The room can announce Play before it actually starts the engine.
            if !self.core.transport.playing || !moved {
                self.recording.hear(&self.core);
                self.recording.release_keys();
                self.core.engine.stop();
            }
            let core = &mut self.core;
            core.engine.set_loop(core.transport.active_cycle());
        }
        let core = &mut self.core;
        self.planner.end_audition();
        core.changed.transport = true;
        if !run.info.is_playing {
            self.sounds.end_take_parameters(None);
            return self.update_needs();
        }
        core.mix.is_new = true;
        self.update_plan();
        if !moved && let Some(rest) = run.rest {
            self.core.engine.seek(rest);
        }
        let core = &mut self.core;
        let output = core.engine.output();
        // Allow a whole buffer for the new plan to reach the callback.
        let half = 0.5 * f64::from(output.buffer_frames) / output.device_rate;
        let wait = (lead(core) as u64 + 1) * 1000 + (half * 1e9).ceil() as u64;
        let end = core.engine.host_time() + host_time_from_nanos(wait);
        if run.rest.is_some() {
            core.private.end = end;
        }
        self.sounds.end_take_parameters(Some(end));
    }

    pub(crate) fn check_audition(&mut self, changed: bool) {
        let Some(mut run) = self.core.audition else {
            return;
        };
        let (start, end) = run.info.range;
        let here = self.playhead();
        let outside = !(start as f64..end as f64).contains(&here);
        let cycle = self.transport().active_cycle();
        let threshold = cycle.map_or(TINY as f64, |(a, b)| (TINY as f64).min((b - a) as f64 / 2.));
        let back = here < run.here - threshold;
        run.here = here;
        self.core.audition = Some(run);
        let moved = self.core.jumps != run.jumps;
        let ended = if run.rest.is_some() {
            self.transport().playing || moved || (run.info.is_playing && outside)
        } else {
            !self.transport().playing || (!run.info.is_held && (moved || outside || back))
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
        if !run.info.is_playing
            && let Err(error) = self.prepare_take(run)
        {
            self.core.notice(error.to_string());
            self.end_audition();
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
        self.check_takes(&project, &dirty, clip, run.info.take)?;
        self.planner.try_take(&project, &dirty, &self.sounds);
        Ok(())
    }

    fn prepare_take(&mut self, mut run: TakeAudition) -> Result<(), SessionError> {
        let needs = self.planner.audition_needs(run.place.0, run.info.range);
        if !self.sounds.is_settled(&needs)?
            || !self
                .sounds
                .prepare_take_parameters(self.planner.audition_parameters())
        {
            if run.since.elapsed() < Duration::from_secs(30) {
                return Ok(());
            }
            let project = self.project();
            let name = project
                .clip(run.info.clip)
                .and_then(|clip| project.takes_of(clip))
                .map_or("Take", |folder| folder.name_of(Choice::Take(run.info.take)));
            return Err(SessionError::say(format!(
                "“{name}” could not be prepared in time. Try again."
            )));
        }
        run.info.is_playing = true;
        self.core.audition = Some(run);
        self.core.changed.transport = true;
        self.planner.hearing_take = true;
        self.core.mix.is_new = true;
        self.update_plan();
        if run.rest.is_some() {
            let core = &mut self.core;
            let now = core.engine.host_time();
            if !core.private.contains(&now) {
                core.private.start = now;
            }
            core.private.end = u64::MAX;
            core.engine.set_loop(None);
            core.engine.seek(run.info.range.0);
            core.engine.play();
        }
        Ok(())
    }
}
