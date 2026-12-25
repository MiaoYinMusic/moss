//! One plugin, or one of Moss's own effects, that runs here for a slot of the
//! project.

use std::time::{Duration, Instant};

use moss_audio_engine::{AudioProcessor, MAX_LATENCY};
use moss_media_files::Store;
use moss_plugin_host::{Health, PluginError};
use moss_project_model::{Device, FileHash, SlotId, TrackId};

use super::built_in_effects::{self, BuiltInEffect};
use super::processor_connection::{ProcessorConnection, ProcessorSlot};
use super::state_saver::{PluginStateSaver, read_settings};
use super::{LoadedPlugin, Reply, answer};
use crate::sounds::background_task::Task;
use crate::sounds::{SlotState, SlotStatus};

/// How long a slot says that its plugin was late.
const LATE: Duration = Duration::from_secs(3);
/// How often to look whether missing settings are there now.
const LOOK_AGAIN: Duration = Duration::from_secs(1);

/// For this long, a plug-in has to rest before another build takes over.
const RESTLESS: Duration = Duration::from_secs(3);

pub(in crate::sounds) struct Live {
    // What the project wants.
    pub slot: SlotId,
    pub build: Option<([u8; 16], u64)>,
    /// The build that I have entered in the project. Once is enough: another Mac of
    /// mine can have another one, and both would go on for ever.
    pub told_build: Option<Option<[u8; 16]>>,
    /// Since when it hands over its settings for another build.
    pub saving_build: Option<Instant>,
    pub counted: moss_plugin_host::Timing,
    pub hang_is_counted: bool,
    pub side_chain: bool,
    pub outputs: u16,
    pub device: Device,
    pub track: TrackId,
    pub track_name: String,
    /// Otherwise it only follows the settings of its owner.
    pub is_mine: bool,
    /// `None` if the track has too many effects.
    pub place: Option<usize>,
    pub bypassed: bool,
    /// Bypassed when playing the instrument file. See `Project::first_segment`.
    pub is_in_files: bool,
    pub settings: Option<FileHash>,
    /// The project has no settings and needs them now. Others of an older project
    /// stay away as long as all its renders are right: they would be made again.
    pub first_is_due: bool,
    /// Of one of Moss's own effects.
    pub zones: Vec<moss_instruments::Sample>,
    pub knobs: Vec<(u16, f64)>,

    // What there is.
    pub phase: Phase,
    pub seat: ProcessorConnection,
    /// While one of Moss's own effects runs.
    pub own: Option<BuiltInEffect>,
}

pub(in crate::sounds) enum Phase {
    /// For its turn to start.
    Waiting,
    Starting(Reply<Loaded>, Instant),
    Running(Box<Running>),
    /// Contains a sentence that says why.
    Failed(String),
}

pub(in crate::sounds) type Loaded = (Box<dyn LoadedPlugin>, Box<dyn AudioProcessor>);

/// It has no slot any more, but is still in the engine.
pub(in crate::sounds) type Leaving = (ProcessorConnection, Box<dyn LoadedPlugin>);

pub(in crate::sounds) struct Running {
    pub plugin: Box<dyn LoadedPlugin>,
    pub parameters: super::parameters::Parameters,
    /// The settings of the project that it has.
    pub(in crate::sounds) settings: Option<FileHash>,
    restore: Option<Restore>,
    /// `None` until it has its first settings.
    pub(in crate::sounds) keeper: Option<PluginStateSaver>,
    opening: Option<Reply<()>>,
    late_blocks: u64,
    late_at: Option<Instant>,
}

/// Settings from the project are on their way to the plugin.
struct Restore {
    settings: FileHash,
    step: RestoreStep,
}

enum RestoreStep {
    Reading(Task<Option<Vec<u8>>>),
    /// The store does not have them. Contains when to look again.
    Missing(Instant),
    Loading(Reply<()>),
}

/// What comes after a colon.
pub(in crate::sounds) fn reason(error: PluginError) -> String {
    let why = match error {
        PluginError::NotStarted(why) | PluginError::NotAllowed(why) | PluginError::Refused(why) => {
            why
        }
        PluginError::Ended(how) => format!("it {how}"),
    };
    why.trim_end_matches('.').to_owned()
}

/// What has to be known elsewhere.
pub(in crate::sounds) enum Event {
    /// The project had none, and this is the file with those that it started with.
    First(FileHash),
    /// The user has changed the settings, and this is the file with them.
    Changed(FileHash, Option<crate::AgentEdit>),
    /// The plugin does not run any more.
    Failed {
        /// A sentence for the slot.
        why: String,
        notice: String,
        /// Not if Moss kept it from starting.
        is_crash: bool,
    },
    /// A sentence for the user.
    Notice(String),
}

impl Live {
    /// The caller says where it belongs.
    pub fn new(slot: SlotId, device: &Device, track: TrackId) -> Self {
        Self {
            slot,
            build: None,
            told_build: None,
            saving_build: None,
            counted: Default::default(),
            hang_is_counted: false,
            device: device.clone(),
            track,
            track_name: String::new(),
            side_chain: false,
            outputs: 0,
            is_mine: true,
            place: None,
            bypassed: false,
            is_in_files: false,
            settings: None,
            first_is_due: false,
            zones: Vec::new(),
            knobs: Vec::new(),
            phase: Phase::Waiting,
            seat: ProcessorConnection::Nowhere,
            own: None,
        }
    }

    /// Closes the plugin. `next` is what comes instead.
    pub fn stop(&mut self, next: Phase) -> Option<Leaving> {
        self.counted = Default::default();
        self.saving_build = None;
        self.hang_is_counted = false;
        let seat = std::mem::replace(&mut self.seat, ProcessorConnection::Nowhere);
        let phase = std::mem::replace(&mut self.phase, next);
        self.own = None;
        match phase {
            Phase::Running(running) if seat.place().is_some() => Some((seat, running.plugin)),
            _ => None,
        }
    }

    pub fn running(&self) -> Option<&Running> {
        match &self.phase {
            Phase::Running(running) => Some(running),
            _ => None,
        }
    }

    /// Whether it has got its first settings, so that it may be heard.
    fn is_loaded(&self) -> bool {
        (self.running()).is_some_and(|running| running.keeper.is_some())
    }

    /// Whether it is heard, or would be if something played.
    pub fn is_playing(&self) -> bool {
        self.seat.is_playing() && self.is_loaded()
    }

    /// Where its processor belongs now.
    pub fn wanted_place(&self) -> Option<ProcessorSlot> {
        let track = self.track;
        let index = self.place.filter(|_| self.is_loaded())?;
        Some(ProcessorSlot { track, index })
    }

    /// Whether nothing is under way here.
    pub fn is_settled(&self) -> bool {
        match &self.phase {
            _ if self.place.is_none() => true,
            Phase::Waiting | Phase::Starting(..) => false,
            Phase::Running(running) => self.is_playing() && running.settings == self.settings,
            Phase::Failed(_) => true,
        }
    }

    /// Settings that the project has and the store has not.
    pub fn missing(&self) -> Option<FileHash> {
        let restore = self.running()?.restore.as_ref()?;
        matches!(restore.step, RestoreStep::Missing(_)).then_some(restore.settings)
    }

    /// Before its first change, a plugin was as it starts. Only a new one is like
    /// that again.
    pub fn has_to_start_again(&self) -> bool {
        let has = self.running().and_then(|running| running.settings);
        self.settings.is_none() && has.is_some()
    }

    pub fn state(&self) -> SlotState {
        let no_room = || {
            SlotStatus::Crashed(
                "A track has room for 8 effects. Remove one, or use another track.".to_owned(),
            )
        };
        let status = match &self.phase {
            _ if self.place.is_none() => no_room(),
            Phase::Waiting | Phase::Starting(..) => SlotStatus::Loading,
            Phase::Failed(why) => SlotStatus::Crashed(why.clone()),
            Phase::Running(running) => match running.plugin.health() {
                // `Session::restart_plugin` closes it. It may also recover.
                Health::NotResponding => SlotStatus::Crashed(
                    "It does not respond. Wait, or start it again with its last settings."
                        .to_owned(),
                ),
                _ if !self.is_loaded() || matches!(self.seat, ProcessorConnection::Waiting(_)) => {
                    SlotStatus::Loading
                }
                _ if running.late_at.is_some() => SlotStatus::Late,
                _ => SlotStatus::Ready,
            },
        };
        let running = self.running();
        SlotState {
            status,
            has_side_chain: running.is_some_and(|r| r.plugin.has_side_chain()),
            takes_notes: running.is_some_and(|r| r.plugin.takes_notes()),
            sends_notes: running.is_some_and(|r| r.plugin.sends_notes()),
            window_is_open: running.is_some_and(|running| running.plugin.is_editor_open()),
            latency: running.map_or(0, |running| {
                running.plugin.latency().min(MAX_LATENCY as u32)
            }),
        }
    }

    /// Whether its present settings are in the project. Asks for them if need be.
    pub fn is_saved_for_build(&mut self, now: Instant, give_up: bool) -> bool {
        self.first_is_due = true;
        let has_settings = self.settings.is_some();
        let Phase::Running(running) = &mut self.phase else {
            return true;
        };
        let hangs = running.plugin.health() == Health::NotResponding;
        let failed = running
            .keeper
            .as_ref()
            .is_some_and(PluginStateSaver::has_failed);
        if give_up && (hangs || failed) {
            return true;
        }
        if running.parameters.is_setting() || running.parameters.hands.is_auditioned() {
            return false;
        }
        let Some(keeper) = running.keeper.as_mut().filter(|keeper| keeper.is_idle()) else {
            return false;
        };
        if let Some(since) = self.saving_build {
            if failed || !keeper.is_settled() {
                return false;
            }
            // Some move a knob of their own all the time.
            let is_enough = keeper.is_saved(&*running.plugin) || now > since + RESTLESS;
            if has_settings && is_enough {
                return true;
            }
        }
        self.saving_build.get_or_insert(now);
        keeper.save_for_rebuild(&*running.plugin);
        false
    }

    /// Goes on with loading, with the settings from the project, and with those of
    /// the user.
    pub fn tick(
        &mut self,
        store: &Store,
        is_shared: bool,
        arrived: &[FileHash],
        now: Instant,
    ) -> Vec<Event> {
        if let Phase::Starting(reply, _) = &mut self.phase {
            match answer(reply) {
                None => return Vec::new(),
                Some(Err(error)) => {
                    let is_crash = !matches!(error, PluginError::NotAllowed(_));
                    let why = reason(error);
                    return vec![self.failure(format!("It did not start: {why}."), is_crash)];
                }
                Some(Ok(loaded)) => self.run(loaded),
            }
        }
        let Phase::Running(running) = &mut self.phase else {
            return Vec::new();
        };
        if let Health::Ended(how) = running.plugin.health() {
            return vec![Event::Failed {
                why: format!("It {how}. Start it again; its settings are kept."),
                notice: format!(
                    "“{}” on “{}” {how}. Its settings are kept: start it again in its slot.",
                    self.device.name(),
                    self.track_name
                ),
                is_crash: true,
            }];
        }
        let late_blocks = running.plugin.timing().late;
        if late_blocks != running.late_blocks {
            running.late_blocks = late_blocks;
            running.late_at = Some(now);
        }
        running.late_at = running.late_at.filter(|at| now < *at + LATE);

        match running.restore(self.settings, store, is_shared, arrived, now) {
            Ok(()) => {}
            Err(why) if running.keeper.is_none() => {
                let why =
                    format!("{why}. Try again, or choose the plug-in again to start without them.");
                return vec![self.failure(why, true)];
            }
            Err(why) => {
                // It goes on with what it has.
                running.settings = self.settings;
                return vec![Event::Notice(format!(
                    "“{}” on “{}” keeps the sound that it had. {why}.",
                    self.device.name(),
                    self.track_name
                ))];
            }
        }
        self.keep(store, now).into_iter().collect()
    }

    fn run(&mut self, (plugin, processor): Loaded) {
        self.seat = ProcessorConnection::Waiting(processor);
        self.phase = Phase::Running(Box::new(Running {
            plugin,
            parameters: Default::default(),
            settings: None,
            restore: None,
            keeper: None,
            opening: None,
            late_blocks: 0,
            late_at: None,
        }));
    }

    /// One of Moss's own effects does not have to wait for its turn.
    pub fn start_own(&mut self) {
        if !matches!(self.phase, Phase::Waiting) || !self.device.has_knobs() {
            return;
        };
        match built_in_effects::load(&self.device, &self.knobs, self.zones.clone()) {
            Ok((loaded, own)) => {
                self.run(loaded);
                self.own = Some(own);
            }
            Err(why) => self.phase = Phase::Failed(why),
        }
    }

    fn failure(&self, why: String, is_crash: bool) -> Event {
        let (plugin, track) = (self.device.name(), &self.track_name);
        Event::Failed {
            notice: format!("“{plugin}” on “{track}” does not run. {why}"),
            why,
            is_crash,
        }
    }

    /// Looks whether the user has changed something.
    pub fn keep(&mut self, store: &Store, now: Instant) -> Option<Event> {
        let Phase::Running(running) = &mut self.phase else {
            return None;
        };
        let keeper = running.keeper.as_mut().filter(|_| self.is_mine)?;
        let is_due =
            self.first_is_due || running.parameters.is_setting() || keeper.is_changed_by_hand();
        if is_due
            && self.settings.is_none()
            && self.device.plugin().is_some()
            && let Some(settings) = keeper.first(store)
        {
            return Some(Event::First(settings));
        }
        if running.parameters.hands.is_auditioned() {
            // Wait until the take has given back what it moves.
            keeper.look(&*running.plugin, now);
            return None;
        }
        if running.parameters.waiting_for_agent() && keeper.is_settled() {
            // The ordered state request behind the set owns this revision.
            // A background save would consume it under the wrong name.
            return None;
        }
        match keeper.tick(&*running.plugin, store, now)? {
            // What has come from the project meanwhile counts.
            Ok(_) if running.settings != self.settings => {
                keeper.take_author();
                None
            }
            Ok(settings) => Some(Event::Changed(settings, keeper.take_author())),
            Err(why) => Some(Event::Notice(format!(
                "The settings of “{}” on “{}” cannot be saved: {why}. Moss tries again. \
                 Until then, a bounce sounds as before the last changes.",
                self.device.name(),
                self.track_name
            ))),
        }
    }

    /// These settings of the user are in the project now.
    pub fn saved(&mut self, settings: FileHash) {
        self.settings = Some(settings);
        if let Phase::Running(running) = &mut self.phase {
            running.settings = Some(settings);
        }
    }

    /// `None` if nothing has to be saved.
    pub fn keeper(&self) -> Option<&PluginStateSaver> {
        let running = self.running().filter(|_| self.is_mine)?;
        running.keeper.as_ref()
    }

    /// Whether the project does not say how it sounds, and will. Some plugins start
    /// with another sound every time, so nothing can be rendered before.
    pub fn waits_for_first(&self) -> bool {
        self.is_mine
            && self.settings.is_none()
            && self.place.is_some()
            && self.device.plugin().is_some()
            && match &self.phase {
                Phase::Waiting | Phase::Starting(..) => true,
                Phase::Running(running) => {
                    (running.keeper.as_ref()).is_none_or(PluginStateSaver::waits_for_first)
                }
                Phase::Failed(_) => false,
            }
    }

    /// Whether it sounds in another way than the project says, or is about to: its
    /// window is open, or what the user has changed is not saved yet.
    pub fn is_in_hand(&self) -> bool {
        self.keeper().is_some_and(PluginStateSaver::is_unsaved)
            || self.running().is_some_and(|running| {
                running.plugin.is_editor_open() || running.parameters.is_setting()
            })
    }

    /// See [`PluginStateSaver::hurry`].
    pub fn hurry(&mut self, now: Instant) {
        if let Phase::Running(running) = &mut self.phase
            && let Some(keeper) = &mut running.keeper
            && self.is_mine
        {
            running.parameters.hurry_when_set = running.parameters.is_setting();
            if !running.parameters.waiting_for_agent() {
                keeper.hurry(&*running.plugin, now);
            }
        }
    }

    /// What is being read or written goes on with another store.
    pub fn store_changed(&mut self) {
        let Phase::Running(running) = &mut self.phase else {
            return;
        };
        let step = running.restore.as_ref().map(|restore| &restore.step);
        if let Some(RestoreStep::Reading(_)) = step {
            running.restore = None;
        }
        if let Some(keeper) = &mut running.keeper {
            keeper.store_changed();
        }
    }

    /// Opens the window if it can. Returns whether it was tried.
    pub fn open_window(&mut self) -> bool {
        let is_loaded = self.is_loaded();
        match &mut self.phase {
            Phase::Running(running) if is_loaded => {
                running.opening = Some(running.plugin.open_editor());
                true
            }
            Phase::Failed(_) => true,
            _ => false,
        }
    }

    /// Why the window did not open.
    pub fn window_problem(&mut self) -> Option<String> {
        let Phase::Running(running) = &mut self.phase else {
            return None;
        };
        let result = answer(running.opening.as_mut()?)?;
        running.opening = None;
        let why = reason(result.err()?);
        Some(format!("“{}” has no window: {why}.", self.device.name()))
    }

    pub fn close_window(&mut self) {
        if let Phase::Running(running) = &mut self.phase {
            running.opening = None;
            // The answer does not matter, but the request may begin with the first
            // question.
            let _ = answer(&mut running.plugin.close_editor());
        }
    }
}

impl Running {
    /// Gives the plugin the settings of the project, if it has others. The error is
    /// the beginning of a sentence.
    fn restore(
        &mut self,
        wanted: Option<FileHash>,
        store: &Store,
        is_shared: bool,
        arrived: &[FileHash],
        now: Instant,
    ) -> Result<(), String> {
        let is_first = self.keeper.is_none();
        let Some(wanted) = wanted else {
            if is_first {
                self.keeper = Some(PluginStateSaver::new(&*self.plugin, false, now));
            }
            return Ok(());
        };
        if self.settings == Some(wanted) {
            self.restore = None;
            return Ok(());
        }
        if self.parameters.hands.is_auditioned() {
            // What the take gives back must not count more than these.
            return Ok(());
        }
        let read = || RestoreStep::Reading(read_settings(store, wanted));
        // Something newer takes the place of what was on its way.
        let mut step = match self.restore.take() {
            Some(restore) if restore.settings == wanted => restore.step,
            _ => read(),
        };
        loop {
            let next = match &mut step {
                RestoreStep::Reading(task) => match task.poll() {
                    None => None,
                    Some(Ok(Some(bytes))) => {
                        Some(RestoreStep::Loading(self.plugin.load_state(bytes)))
                    }
                    Some(Ok(None)) if is_shared => {
                        step = RestoreStep::Missing(now + LOOK_AGAIN);
                        None
                    }
                    Some(Ok(None)) => {
                        let why = "Its settings are missing in the folder of the project";
                        return Err(why.to_owned());
                    }
                    Some(Err(error)) => {
                        return Err(error.to_string().trim_end_matches('.').to_owned());
                    }
                },
                RestoreStep::Missing(at) => (now >= *at || arrived.contains(&wanted)).then(read),
                RestoreStep::Loading(reply) => match answer(reply) {
                    None => None,
                    Some(Ok(())) => {
                        self.settings = Some(wanted);
                        self.keeper = Some(PluginStateSaver::new(&*self.plugin, true, now));
                        return Ok(());
                    }
                    Some(Err(error)) => {
                        let why = reason(error);
                        return Err(format!("It does not take its settings: {why}"));
                    }
                },
            };
            match next {
                Some(next) => step = next,
                None => break,
            }
        }
        self.restore = Some(Restore {
            settings: wanted,
            step,
        });
        Ok(())
    }
}
