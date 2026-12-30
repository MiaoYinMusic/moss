//! Copies of plugins that render on another thread, while the ones in the slots go
//! on playing.

use std::time::{Duration, Instant};

use moss_audio_engine::{AudioProcessor, TrackKey};
use moss_media_files::Store;
use moss_plugin_host::Health;
use moss_project_model::{Device, FileHash};

use crate::SAMPLE_RATE;
use crate::sounds::background_task::Task;
use crate::sounds::plugins::built_in_effects::{self, TableCurve};
use crate::sounds::plugins::live_instance::{Loaded, reason};
use crate::sounds::plugins::slots::{STARTING, config};
use crate::sounds::plugins::state_saver::read_settings;
use crate::sounds::plugins::{LoadedPlugin, Reply, answer};
use crate::state::Core;

/// How long a plugin may take until it can render.
const PATIENCE: Duration = Duration::from_secs(60);

/// In frames. The ear notices gaps from 2 or 3 ms on.
const AUDIBLE_GAP: u64 = 128;

/// A plugin as it is to be rendered.
pub(in crate::sounds) struct Part {
    pub track: TrackKey,
    pub place: usize,
    pub side_chain: bool,
    pub outputs: u16,
    pub device: Device,
    /// `None` is how it starts.
    pub settings: Option<FileHash>,
    /// Frozen along with the knobs when a bounce is queued.
    pub sounds: Vec<moss_project_model::Sound>,
    pub knobs: Vec<(u16, f64)>,
    pub tables: Vec<TableCurve>,
}

/// Why a render cannot go on.
pub(in crate::sounds) enum Problem {
    /// The store does not have these settings.
    Missing(FileHash),
    /// A sentence.
    Failed(String),
}

pub(in crate::sounds) struct Ensemble {
    members: Vec<Member>,
}

struct Member {
    part: Part,
    step: Step,
    since: Instant,
    plugin: Option<Box<dyn LoadedPlugin>>,
    processor: Option<Box<dyn AudioProcessor>>,
}

enum Step {
    Waiting,
    Building(Task<()>),
    Starting(Reply<Loaded>),
    Reading(Task<Option<Vec<u8>>>),
    Loading(Reply<()>),
    Ready,
}

impl Ensemble {
    pub fn new(parts: Vec<Part>) -> Self {
        let member = |part| Member {
            part,
            step: Step::Waiting,
            since: Instant::now(),
            plugin: None,
            processor: None,
        };
        Self {
            members: parts.into_iter().map(member).collect(),
        }
    }

    /// Goes on with loading. Returns whether all are ready.
    pub fn prepare(&mut self, core: &Core, files: &crate::sounds::Files) -> Result<bool, Problem> {
        let is_under_way = |m: &&Member| !matches!(m.step, Step::Waiting | Step::Ready);
        let busy = self.members.iter().filter(is_under_way).count();
        let is_waiting = |m: &&mut Member| matches!(m.step, Step::Waiting);
        // One in each tick, because that takes a few milliseconds.
        if busy < STARTING
            && let Some(member) = self.members.iter_mut().find(is_waiting)
        {
            member.start(core, files)?;
        }
        for member in &mut self.members {
            member.prepare(&core.store)?;
        }
        Ok(self.members.iter().all(|m| matches!(m.step, Step::Ready)))
    }

    /// As [`render_offline`](moss_audio_engine::render_offline) wants them.
    pub fn take_processors(&mut self) -> Vec<(TrackKey, usize, Box<dyn AudioProcessor>)> {
        let members = self.members.iter_mut();
        let take = |m: &mut Member| Some((m.part.track, m.part.place, m.processor.take()?));
        members.filter_map(take).collect()
    }

    /// Why what they have rendered cannot be used.
    pub fn problem(
        &self,
        core: &Core,
        slots: &crate::sounds::plugins::slots::Slots,
    ) -> Option<String> {
        self.members.iter().find_map(|member| {
            let (name, plugin) = (member.part.device.name(), member.plugin.as_ref()?);
            let ended = match plugin.health() {
                Health::Ended(how) => Some(how),
                Health::NotResponding => Some("does not respond".to_owned()),
                Health::Running => None,
            };
            if let Some(how) = ended {
                slots.note_crash(core, &member.part.device, format!("It {how} in a render."));
                return Some(format!("“{name}” {how}."));
            }
            // A block without its result is silent, and nobody would notice.
            let timing = plugin.timing();
            if timing.late > 0 {
                return Some(format!("“{name}” did not keep up."));
            }
            (timing.refused > 0).then(|| format!("“{name}” left out a part of the sound."))
        })
    }

    /// Which plugin has put values into the sound that no file can hold, and for how long.
    /// That can happen in a rest, too, where nobody misses anything. So it is only said.
    pub fn gap(&self) -> Option<String> {
        self.members.iter().find_map(|member| {
            let frames = member.plugin.as_ref()?.timing().unusable;
            let name = member.part.device.name();
            let ms = (frames as f64 / SAMPLE_RATE * 1000.0).round();
            (frames >= AUDIBLE_GAP).then(|| format!("“{name}” gave no usable sound for {ms} ms"))
        })
    }
}

impl Member {
    fn start(&mut self, core: &Core, files: &crate::sounds::Files) -> Result<(), Problem> {
        self.since = Instant::now();
        self.step = match &self.part.device {
            device if device.needs_update() => {
                return Err(Problem::Failed("This slot needs a newer Moss.".into()));
            }
            device @ Device::Plugin(_) => Step::Starting(core.plugins.load_routed(
                device,
                config(core),
                true,
                self.part.side_chain,
                self.part.outputs,
            )),
            device => {
                let loaded = built_in_effects::load(
                    device,
                    &self.part.knobs,
                    files.samples_for(self.part.sounds.iter().copied()),
                );
                let ((plugin, processor), _) = loaded.map_err(Problem::Failed)?;
                (self.plugin, self.processor) = (Some(plugin), Some(processor));
                match self.part.tables.as_slice() {
                    [] => Step::Ready,
                    tables => Step::Building(built_in_effects::build_tables(tables.to_vec())),
                }
            }
        };
        Ok(())
    }

    fn prepare(&mut self, store: &Store) -> Result<(), Problem> {
        let name = self.part.device.name().to_owned();
        loop {
            self.step = match &mut self.step {
                Step::Waiting | Step::Ready => return Ok(()),
                _ if self.since.elapsed() > PATIENCE => {
                    let why = format!("“{name}” takes too long to start.");
                    return Err(Problem::Failed(why));
                }
                Step::Building(task) => match task.poll() {
                    None => return Ok(()),
                    Some(Ok(())) => Step::Ready,
                    Some(Err(why)) => return Err(Problem::Failed(why.to_string())),
                },
                Step::Starting(reply) => match answer(reply) {
                    None => return Ok(()),
                    Some(Err(error)) => {
                        let why = format!("“{name}” did not start: {}.", reason(error));
                        return Err(Problem::Failed(why));
                    }
                    Some(Ok((plugin, processor))) => {
                        self.plugin = Some(plugin);
                        self.processor = Some(processor);
                        match self.part.settings {
                            Some(settings) => Step::Reading(read_settings(store, settings)),
                            None => Step::Ready,
                        }
                    }
                },
                Step::Reading(task) => match (task.poll(), &self.plugin, self.part.settings) {
                    (None, ..) => return Ok(()),
                    (Some(Ok(Some(bytes))), Some(plugin), _) => {
                        Step::Loading(plugin.load_state(bytes))
                    }
                    (Some(Ok(None)), _, Some(settings)) => return Err(Problem::Missing(settings)),
                    (Some(Err(error)), ..) => {
                        let why = error.to_string();
                        let why = why.trim_end_matches('.');
                        let why = format!("“{name}” did not get its settings: {why}.");
                        return Err(Problem::Failed(why));
                    }
                    // There are no settings to read without a plugin.
                    _ => Step::Ready,
                },
                Step::Loading(reply) => match answer(reply) {
                    None => return Ok(()),
                    Some(Ok(())) => Step::Ready,
                    Some(Err(error)) => {
                        let why = reason(error);
                        let why = format!("“{name}” does not take its settings: {why}.");
                        return Err(Problem::Failed(why));
                    }
                },
            };
        }
    }
}
