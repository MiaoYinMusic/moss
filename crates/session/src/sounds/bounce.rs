//! One offline render at a time. Keep completed files private until the
//! session accepts the whole job, so cancellation cannot publish late work.

use std::path::Path;
use std::time::{Duration, Instant};

use moss_engine::{Plan, Rendered, render_offline};
use moss_media::{Format, write_wav};
use moss_model::{NewRecording, Ticks};

use super::Sounds;
use super::bounce_plan::Snapshot;
use super::export::{BounceResult, JobId, Normalize, Purpose, Request};
use super::in_place;
use super::offline::{Ensemble, Problem};
use super::render::silence_nonsense;
use super::task::Task;
use super::temporary::TemporaryFile;
use crate::plan::Need;
use crate::state::{Core, file_hash};
use crate::{Job, JobKind, SAMPLE_RATE, SessionError};

const PATIENCE: Duration = Duration::from_secs(60);

pub(super) struct Bouncing {
    pub id: JobId,
    request: Request,
    snapshot: Snapshot,
    since: Instant,
    step: Step,
    written: Vec<Written>,
    result: BounceResult,
}

enum Step {
    Settling,
    Reading(Vec<Need>),
    Preparing(Plan, Ensemble, Ticks),
    Rendering(Ensemble, Task<Rendered>),
    Writing(Task<Written>),
}

struct Written {
    file: TemporaryFile,
    recording: Option<NewRecording>,
    peak: f32,
}

impl Bouncing {
    pub fn new(id: JobId, core: &Core, sounds: &Sounds, request: Request) -> Self {
        let snapshot = Snapshot::new(core, sounds, matches!(request.purpose, Purpose::Mix));
        Self {
            id,
            request,
            snapshot,
            since: Instant::now(),
            step: Step::Settling,
            written: Vec::new(),
            result: BounceResult::default(),
        }
    }

    /// Save As can finish while the worker is still adding a recording
    /// to the original store. Restart from the same snapshot in the new one.
    pub fn store_changed(&mut self) {
        if matches!(self.request.purpose, Purpose::Place(..)) {
            self.written.clear();
            self.result = BounceResult::default();
            self.step = Step::Settling;
        }
    }

    /// Pick up the last requested state even while another export is running.
    pub fn settled(&mut self, core: &Core) {
        self.snapshot.settle(core);
    }

    pub fn reserved(&self, path: &Path) -> bool {
        self.request
            .pieces
            .iter()
            .any(|p| p.path.as_deref() == Some(path))
    }

    pub fn job(&self) -> Job {
        let fraction = match &self.step {
            Step::Rendering(_, task) => Some(0.95 * task.progress()),
            Step::Writing(_) => Some(0.95),
            _ if !self.written.is_empty() => Some(0.0),
            _ => None,
        };
        let done = self.written.len();
        let pieces = &self.request.pieces;
        Job {
            kind: JobKind::Bouncing,
            name: pieces[done].name.clone(),
            fraction: fraction.map(|f| (done as f32 + f) / pieces.len() as f32),
        }
    }

    pub fn needs(&self) -> &[Need] {
        match &self.step {
            Step::Reading(needs) => needs,
            _ => &[],
        }
    }

    pub fn tick(
        &mut self,
        core: &mut Core,
        sounds: &Sounds,
    ) -> Option<Result<BounceResult, String>> {
        match self.go_on(core, sounds) {
            Ok(false) => None,
            Ok(true) => {
                let text = match self.request.purpose {
                    Purpose::Mix => self.report(self.written[0].peak),
                    Purpose::Export => {
                        let count = self.written.len();
                        let what = if count == 1 {
                            let name = self.result.files[0].file_name().unwrap_or_default();
                            format!("“{}”", name.to_string_lossy())
                        } else {
                            format!("{count} audio files")
                        };
                        format!("Exported {what}. {}", self.result.remarks.join(" "))
                    }
                    Purpose::Place(..) => {
                        format!("Bounced in place. {}", self.result.remarks.join(" "))
                    }
                };
                core.notice(text.trim_end());
                Some(Ok(std::mem::take(&mut self.result)))
            }
            Err(error) => {
                core.notice(format!(
                    "“{}” was not bounced. {error}",
                    self.request.pieces[0].name
                ));
                Some(Err(error.to_string()))
            }
        }
    }

    fn go_on(&mut self, core: &mut Core, sounds: &Sounds) -> Result<bool, SessionError> {
        let piece = &self.request.pieces[self.written.len()];
        let options = self.request.render;
        self.step = match &mut self.step {
            Step::Settling => {
                if !sounds.slots.is_settled() && self.since.elapsed() < PATIENCE {
                    return Ok(false);
                }
                self.snapshot.settle(core);
                Step::Reading(self.snapshot.needs(sounds, piece, options))
            }
            Step::Reading(needs) => {
                if !sounds.files.is_settled(needs)? {
                    return Ok(false);
                }
                // Loading a print can change which fallback files are needed.
                *needs = self.snapshot.needs(sounds, piece, options);
                if !sounds.files.is_settled(needs)? {
                    return Ok(false);
                }
                let (plan, parts, end) =
                    self.snapshot
                        .plan(sounds, piece, options, &mut self.result.remarks);
                Step::Preparing(plan, Ensemble::new(parts), end)
            }
            Step::Preparing(plan, ensemble, end) => {
                match ensemble.prepare(core) {
                    Ok(true) => {}
                    Ok(false) => return Ok(false),
                    Err(Problem::Failed(why)) => return Err(SessionError::Say(why)),
                    Err(Problem::Missing(_)) => {
                        return Err(SessionError::say(
                            "The settings of a plug-in have not arrived yet. Wait a moment and bounce again.",
                        ));
                    }
                }
                let plan = std::mem::take(plan);
                let mut ensemble = std::mem::replace(ensemble, Ensemble::new(Vec::new()));
                let processors = ensemble.take_processors();
                let range = piece.range.0..*end;
                let task = Task::start(move |signals| {
                    Ok(render_offline(
                        &plan,
                        processors,
                        range,
                        SAMPLE_RATE,
                        |progress| signals.report(progress),
                    ))
                });
                Step::Rendering(ensemble, task)
            }
            Step::Rendering(ensemble, task) => {
                let Some(rendered) = task.poll().transpose()? else {
                    return Ok(false);
                };
                if let Some(problem) = ensemble.problem() {
                    return Err(SessionError::Say(format!("{problem} Try again.")));
                }
                let path = piece.path.clone();
                let format = self.request.format;
                let store = core.store.clone();
                let bpm = self.snapshot.project.bpm();
                let mut samples = rendered.samples;
                if !options.include_tail {
                    samples.truncate(2 * rendered.tail_start);
                }
                Step::Writing(Task::start(move |signals| {
                    let peak = normalize(&mut samples, options.normalize);
                    if !signals.report(0.0) {
                        return Err(SessionError::say("It was cancelled."));
                    }
                    let file = match &path {
                        Some(path) => TemporaryFile::beside(path)
                            .map_err(|e| SessionError::Io("Choose a writable folder", e))?,
                        None => TemporaryFile::new("wav"),
                    };
                    write_wav(file.path(), &samples, SAMPLE_RATE, 2, format)?;
                    let recording = if path.is_none() {
                        Some(NewRecording {
                            file: file_hash(store.put_file(file.path())?),
                            frames: (samples.len() / 2) as u64,
                            beat_zero: 0,
                            bpm: Some(bpm),
                            follow_tempo: true,
                        })
                    } else {
                        None
                    };
                    Ok(Written {
                        file,
                        recording,
                        peak,
                    })
                }))
            }
            Step::Writing(task) => {
                let Some(written) = task.poll().transpose()? else {
                    return Ok(false);
                };
                if written.peak > 1.0
                    && self.request.format == Format::Pcm24
                    && matches!(self.request.purpose, Purpose::Export)
                {
                    self.result.remarks.push(format!(
                        "“{}” clipped. Try Overload Protection Only.",
                        piece.name
                    ));
                }
                self.written.push(written);
                if self.written.len() == self.request.pieces.len() {
                    self.finish(core)?;
                    return Ok(true);
                }
                let next = &self.request.pieces[self.written.len()];
                Step::Reading(self.snapshot.needs(sounds, next, options))
            }
        };
        Ok(false)
    }

    fn finish(&mut self, core: &mut Core) -> Result<(), SessionError> {
        if let Purpose::Place(options, tracks) = &self.request.purpose {
            let recordings = self.written.iter_mut().filter_map(|w| w.recording.take());
            return in_place::place(
                core,
                &self.snapshot.project,
                &self.request.pieces,
                recordings,
                options,
                *tracks,
                &mut self.result,
            );
        }
        if matches!(self.request.purpose, Purpose::Export)
            && self
                .request
                .pieces
                .iter()
                .filter_map(|p| p.path.as_ref())
                .any(|path| path.symlink_metadata().is_ok())
        {
            return Err(SessionError::say(
                "A file with the same name appeared during export. Export again to choose a free name.",
            ));
        }
        for (piece, written) in self.request.pieces.iter().zip(&self.written) {
            let Some(path) = &piece.path else { continue };
            let temp = written.file.path();
            // A hard link fails if somebody has created the file in the meantime. Disks
            // of other systems, such as those of many USB sticks, have none.
            let result = match self.request.purpose {
                Purpose::Mix => std::fs::rename(temp, path),
                _ => {
                    std::fs::hard_link(temp, path).or_else(|error| match path.symlink_metadata() {
                        Ok(_) => Err(error),
                        Err(_) => std::fs::rename(temp, path),
                    })
                }
            };
            result.map_err(|e| {
                SessionError::Io("Could not save the audio. Choose another folder", e)
            })?;
            self.result.files.push(path.clone());
        }
        Ok(())
    }

    fn report(&self, peak: f32) -> String {
        let mut report = format!("Bounced to “{}”.", self.request.pieces[0].name);
        if peak > 1.0 {
            let over = 20.0 * peak.log10();
            report += &format!(" It is too loud: {over:.1} dB over 0 dB.");
            report += match self.request.format {
                Format::Pcm24 => {
                    " The peaks are cut off. Turn Stereo Out down by that much, and bounce again."
                }
                // Nothing is lost, but nobody can play it like that.
                Format::Float32 => " The file keeps the peaks, but most players cut them off.",
            };
        }
        if peak == 0.0 {
            report += " There is no sound in it.";
        }
        for remark in &self.result.remarks {
            report += " ";
            report += remark;
        }
        report
    }
}

fn normalize(samples: &mut [f32], mode: Normalize) -> f32 {
    let peak = silence_nonsense(samples);
    let adjust = match mode {
        Normalize::Off => false,
        Normalize::OverloadProtection => peak > 1.0,
        Normalize::On => peak > 0.0,
    };
    if adjust {
        for sample in samples {
            *sample /= peak;
        }
        1.0
    } else {
        peak
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overload_protection_only_turns_down_and_silence_stays_silent() {
        let mut quiet = [-0.5, 0.25];
        normalize(&mut quiet, Normalize::OverloadProtection);
        assert_eq!(quiet, [-0.5, 0.25]);
        normalize(&mut quiet, Normalize::On);
        assert_eq!(quiet, [-1., 0.5]);
        let mut loud = [-2., 0.25];
        normalize(&mut loud, Normalize::Off);
        assert_eq!(loud, [-2., 0.25]);
        normalize(&mut loud, Normalize::OverloadProtection);
        assert_eq!(loud, [-1., 0.125]);
        let mut silence = [0., f32::NAN];
        normalize(&mut silence, Normalize::On);
        assert_eq!(silence, [0., 0.]);
    }
}
