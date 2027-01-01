//! Hearing a take without choosing it, on this computer only.
//!
//! The song is planned as if the take were chosen, but the comp goes on moving the knobs of
//! the plug-ins. Nothing in the project changes. If nothing plays, the engine plays the take
//! once while the transport goes on saying that it stands. So nothing is written, and nobody
//! else is told.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use moss_audio_engine::host_time_from_nanos;
use moss_project_model::{
    Automated, Choice, Clip, ClipId, Dirty, Loop, Project, TakeId, Ticks, TrackId, TrackKind,
};

use crate::automation::TINY;
use crate::playback_plan::{Need, Planner, TakePlan};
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

pub(crate) struct ReplacementTake {
    run: TakeAudition,
    pub needs: Vec<Need>,
}

struct PreparedTake {
    run: TakeAudition,
    tracks: BTreeSet<TrackId>,
    plan: TakePlan,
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

    /// A take on this track is played instead of the chosen one.
    pub fn auditions_on(&self, track: TrackId) -> bool {
        self.audition.is_some() && self.audition_tracks.contains(&track)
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
        self.private.iter().any(|run| run.contains(&time))
    }
}

impl Session {
    pub fn auditioned_take(&self) -> Option<AuditionedTake> {
        Some(self.core.audition?.info)
    }

    /// The playhead, or the place to which it returns after an audition from rest.
    pub fn resting_playhead(&self) -> f64 {
        self.core.shared_playhead()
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
        let prepared = self.prepare_take(clip, take, range, is_held)?;
        let needs = self.preparation_needs(&prepared);
        let ready = self.sounds.is_settled(&needs)?;
        if !is_held && !ready && self.core.audition.is_some_and(|run| run.info.is_playing) {
            self.replacement_take = Some(ReplacementTake {
                run: prepared.run,
                needs,
            });
            self.update_needs();
        } else {
            self.install_take(prepared, ready);
        }
        Ok(())
    }

    fn prepare_take(
        &mut self,
        clip: ClipId,
        take: TakeId,
        range: Option<(Ticks, Ticks)>,
        is_held: bool,
    ) -> Result<PreparedTake, SessionError> {
        if self.transport().recording {
            return Err(SessionError::say("Stop recording to listen to a take."));
        }
        self.check_recordings()?;
        if self.recording.is_refused() {
            return Err(SessionError::say(DISK_FULL));
        }
        let (project, dirty) = self.try_take(clip, take)?;
        let region = project.clip(clip).expect("just chose its take");
        let here = self.resting_playhead();
        let rest = (!self.transport().playing).then_some(here.round() as Ticks);
        let range = self.audition_range(&project, region, range);
        let at = if rest.is_some() { range.0 as f64 } else { here };
        self.check_mix(region, at)?;
        let tracks = self.check_takes(&project, &dirty, region, take)?;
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
        let plan = Planner::prepare_take(&project, &dirty, &self.sounds);
        Ok(PreparedTake { run, tracks, plan })
    }

    fn preparation_needs(&self, take: &PreparedTake) -> Vec<Need> {
        self.planner
            .audition_needs(take.run.place.0, take.run.info.range, Some(&take.plan))
    }

    fn install_take(&mut self, PreparedTake { run, tracks, plan }: PreparedTake, ready: bool) {
        self.end_audition();
        self.stop_file();
        self.planner.set_take_plan(plan);
        self.core.audition = Some(run);
        self.core.audition_tracks = tracks;
        self.core.changed.transport = true;
        if ready {
            self.start_take(run);
        } else {
            self.update_needs();
        }
    }

    fn try_take(&mut self, clip: ClipId, take: TakeId) -> Result<(Project, Dirty), SessionError> {
        let (project, dirty) =
            self.edit(|e| e.preview(|e| e.choose_take(clip, Choice::Take(take))))?;
        let project = self.playback_project(std::borrow::Cow::Owned(project), true);
        Ok((project.into_owned(), dirty))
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

    /// The other microphones that change with it must be there too, and none may play a file.
    /// Returns the tracks of all of them.
    fn check_takes(
        &self,
        project: &Project,
        dirty: &Dirty,
        clip: &Clip,
        take: TakeId,
    ) -> Result<BTreeSet<TrackId>, SessionError> {
        // Not the tracks that only hear these.
        let others = dirty.tracks.iter().flat_map(|id| project.clips_on(*id));
        let is_new = |other: &&Clip| {
            let before = self.project().clip(other.id).and_then(|c| c.chosen);
            before != other.chosen
        };
        let others: Vec<_> = others.filter(is_new).collect();
        let tracks = others.iter().map(|other| other.track);
        let tracks: BTreeSet<_> = tracks.chain([clip.track]).collect();
        self.core.editor.check_not_frozen(tracks.iter().copied())?;
        self.core.check_thawed(tracks.iter().copied())?;
        self.sounds.check_take(project, clip, take)?;
        for other in &others {
            if let Some(Choice::Take(take)) = other.chosen.map(|c| c.choice) {
                self.sounds.check_take(project, other, take)?;
            }
        }
        Ok(tracks)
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
        let had_replacement = self.replacement_take.take().is_some();
        if had_replacement && self.core.audition.is_none() {
            return self.update_needs();
        }
        self.end_current_take();
    }

    fn end_current_take(&mut self) {
        let Some(run) = self.core.audition.take() else {
            return;
        };
        self.planner.end_audition();
        let core = &mut self.core;
        core.changed.transport = true;
        if !run.info.is_playing {
            return self.update_needs();
        }
        let moved = core.jumps != run.jumps;
        if run.rest.is_some() {
            // The room can announce Play before it actually starts the engine.
            if !core.transport.playing || !moved {
                self.recording.hear(core);
                core.stop_engine();
            }
            core.engine.set_loop(core.transport.active_cycle());
        }
        core.mix.is_new = true;
        self.update_plan();
        if let Some(rest) = run.rest {
            let core = &mut self.core;
            if !moved {
                core.engine.seek(rest);
            }
            // Plug-in moves stay private through the last output buffer.
            let output = core.engine.output();
            let half = 0.5 * f64::from(output.buffer_frames) / output.device_rate;
            let wait = (lead(core) as u64 + 1) * 1000 + (half * 1e9).ceil() as u64;
            let end = core.engine.host_time() + host_time_from_nanos(wait);
            if let Some(run) = core.private.last_mut() {
                run.end = end;
            }
        }
    }

    pub(crate) fn check_audition(&mut self, changed: bool) {
        self.check_current_take(changed);
        if let Some(replacement) = self.replacement_take.take()
            && let Err(error) = self.check_replacement(replacement, changed)
        {
            self.core.notice(error);
            self.update_needs();
        }
    }

    fn check_current_take(&mut self, changed: bool) {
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
        let from_rest = run.rest.is_some();
        let changed_transport =
            from_rest == self.transport().playing || moved && (from_rest || !run.info.is_held);
        if changed_transport {
            return self.end_audition();
        }
        let finished = if from_rest {
            run.info.is_playing && outside
        } else {
            !run.info.is_held && (outside || back)
        };
        if finished {
            return self.end_current_take();
        }
        if changed && let Err(error) = self.replan_take(run) {
            if !run.info.is_playing {
                self.core.notice(error);
            }
            return self.end_current_take();
        }
        if !run.info.is_playing
            && let Err(error) = self.start_when_ready(run)
        {
            self.core.notice(error);
            self.end_audition();
        }
    }

    fn check_replacement(
        &mut self,
        take: ReplacementTake,
        changed: bool,
    ) -> Result<(), SessionError> {
        if !changed && self.core.audition.is_some() && !self.sounds.is_settled(&take.needs)? {
            self.check_wait(take.run)?;
            self.replacement_take = Some(take);
            return Ok(());
        }

        let info = take.run.info;
        let mut prepared = self.prepare_take(info.clip, info.take, Some(info.range), false)?;
        Self::check_place(take.run, prepared.run.place)?;
        prepared.run.since = take.run.since;
        let needs = self.preparation_needs(&prepared);
        let ready = self.sounds.is_settled(&needs)?;
        if !ready {
            self.check_wait(prepared.run)?;
        }
        if !ready && self.core.audition.is_some() {
            self.replacement_take = Some(ReplacementTake {
                run: prepared.run,
                needs,
            });
            self.update_needs();
        } else {
            self.install_take(prepared, ready);
        }
        Ok(())
    }

    fn replan_take(&mut self, run: TakeAudition) -> Result<(), SessionError> {
        let (project, dirty) = self.try_take(run.info.clip, run.info.take)?;
        let clip = project.clip(run.info.clip).expect("just chose its take");
        Self::check_place(run, place(clip))?;
        self.core.audition_tracks = self.check_takes(&project, &dirty, clip, run.info.take)?;
        let plan = Planner::prepare_take(&project, &dirty, &self.sounds);
        self.planner.set_take_plan(plan);
        Ok(())
    }

    fn check_place(
        run: TakeAudition,
        place: (TrackId, Ticks, Ticks, Loop, Ticks),
    ) -> Result<(), SessionError> {
        if place != run.place {
            return Err(SessionError::say(
                "The region moved. Listen to it in its new place.",
            ));
        }
        Ok(())
    }

    fn start_when_ready(&mut self, run: TakeAudition) -> Result<(), SessionError> {
        let needs = self
            .planner
            .audition_needs(run.place.0, run.info.range, None);
        if !self.sounds.is_settled(&needs)? {
            return self.check_wait(run);
        }
        self.start_take(run);
        Ok(())
    }

    fn check_wait(&self, run: TakeAudition) -> Result<(), SessionError> {
        if run.since.elapsed() < Duration::from_secs(30) {
            return Ok(());
        }
        let project = self.project();
        let name = project
            .clip(run.info.clip)
            .and_then(|clip| project.takes_of(clip))
            .map_or("Take", |folder| folder.name_of(Choice::Take(run.info.take)));
        Err(SessionError::say(format!(
            "“{name}” could not be prepared in time. Try again."
        )))
    }

    fn start_take(&mut self, mut run: TakeAudition) {
        run.info.is_playing = true;
        self.core.audition = Some(run);
        self.core.changed.transport = true;
        self.planner.hearing_take = true;
        self.core.mix.is_new = true;
        self.update_plan();
        if run.rest.is_some() {
            let core = &mut self.core;
            core.private.push(core.engine.host_time()..u64::MAX);
            core.engine.set_loop(None);
            core.engine.seek(run.info.range.0);
            core.engine.play();
        }
    }
}
