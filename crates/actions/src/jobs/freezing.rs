//! Several tracks that one request freezes. The session renders one after the other.

use moss_project_model::TrackId;
use moss_project_session::{JobId, Session};
use serde_json::{Value, json};

use crate::Problem;
use crate::short_ids::{ShortIds, Thing};

pub(super) struct Freezing {
    /// Those that are not done.
    jobs: Vec<(TrackId, JobId)>,
    count: usize,
    frozen: Vec<String>,
    /// Why others could not be frozen.
    remarks: Vec<String>,
}

impl Freezing {
    /// One that cannot be frozen does not keep the others from it.
    pub fn start(
        s: &mut Session,
        tracks: &[TrackId],
        names: &mut ShortIds,
    ) -> Result<Self, Problem> {
        let mut wanted = s.freeze_targets(tracks);
        if wanted.is_empty() {
            // It says why.
            wanted.extend(tracks.first());
        }
        let mut new = Self {
            jobs: Vec::new(),
            count: 0,
            frozen: Vec::new(),
            remarks: Vec::new(),
        };
        for track in wanted {
            match s.freeze_track(track) {
                Ok(job) => new.jobs.push((track, job)),
                Err(error) => new.remark(track, &error.to_string(), names),
            }
        }
        new.count = new.jobs.len();
        match new.count {
            0 => Err(Problem::new(new.remarks.join(" "))),
            _ => Ok(new),
        }
    }

    fn remark(&mut self, track: TrackId, error: &str, names: &mut ShortIds) {
        let track = names.of(Thing::Track(track));
        self.remarks.push(format!("{track} — {error}"));
    }

    /// The result, as soon as there is nothing left to render.
    pub fn poll(&mut self, s: &mut Session, names: &mut ShortIds) -> Option<Result<Value, String>> {
        for (track, job) in std::mem::take(&mut self.jobs) {
            if s.bounce_jobs().any(|(running, _)| running == job) {
                self.jobs.push((track, job));
                continue;
            }
            match s.take_finished_job(job) {
                Some(Ok(_)) => self.frozen.push(names.of(Thing::Track(track))),
                Some(Err(error)) => self.remark(track, &error, names),
                None => self.remark(track, "Its result is gone.", names),
            }
        }
        if !self.jobs.is_empty() {
            return None;
        }
        Some(match self.frozen.is_empty() {
            true => Err(self.remarks.join(" ")),
            false => Ok(json!({"tracks":self.frozen, "remarks":self.remarks})),
        })
    }

    /// Of all of them together. `None` if the first one still waits.
    pub fn progress(&self, s: &Session) -> Option<f32> {
        let mine = |id| self.jobs.iter().any(|(_, job)| *job == id);
        let running = s.bounce_jobs().filter(|(id, _)| mine(*id));
        let running: Option<f32> = running.filter_map(|(_, job)| job.fraction).reduce(f32::max);
        let done = self.count - self.jobs.len();
        if done == 0 && running.is_none() {
            return None;
        }
        Some((done as f32 + running.unwrap_or_default()) / self.count as f32)
    }

    pub fn cancel(&self, s: &mut Session) -> bool {
        let cancelled = self.jobs.iter().filter(|(_, job)| s.cancel(*job));
        cancelled.count() > 0
    }
}

/// Reports those that were frozen, and why others still are.
pub(super) fn unfreeze(
    s: &mut Session,
    tracks: &[TrackId],
    names: &mut ShortIds,
    report: &mut Value,
) -> Result<(), Problem> {
    let mut wanted = s.can_unfreeze(tracks);
    if wanted.is_empty() {
        // It says why.
        wanted.extend(tracks.first());
    }
    let (mut thawed, mut remarks) = (Vec::new(), Vec::new());
    for track in wanted {
        let name = names.of(Thing::Track(track));
        match s.unfreeze_track(track) {
            Ok(()) => thawed.push(name),
            Err(error) => remarks.push(format!("{name} — {error}")),
        }
    }
    if thawed.is_empty() {
        return Err(Problem::new(remarks.join(" ")));
    }
    report["tracks"] = json!(thawed);
    if !remarks.is_empty() {
        report["remarks"] = json!(remarks);
    }
    Ok(())
}
