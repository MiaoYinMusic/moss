//! One plugin, or one of Moss's own effects, that runs here for a slot of the
//! project.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use moss_audio_engine::{AudioProcessor, MAX_LATENCY};
use moss_media_files::Store;
use moss_plugin_host::{Health, PluginError};
use moss_project_model::{ChangeId, Device, Editor, FileHash, SlotId, TrackId};

use super::built_in_effects::{self, BuiltInEffect, TableCurve};
use super::processor_connection::{ProcessorConnection, ProcessorSlot};
use super::state_saver::{LONGEST, PluginStateSaver, REST, read_settings};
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
    /// Since when it waits to start again for another side chain or output, and when its
    /// settings were last asked for without waiting for a rest.
    pub saving_route: Option<(Instant, Option<Instant>)>,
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
    settings_revision: Option<ChangeId>,
    /// The project has no settings and needs them now. Others of an older project
    /// stay away as long as all its renders are right: they would be made again.
    pub first_is_due: bool,
    /// Of one of Moss's own effects.
    pub samples: Vec<moss_instruments::Sample>,
    pub knobs: Vec<(u16, f64)>,
    /// Why this version cannot play it, see [`built_in_effects::unknown_in`].
    pub unknown: Option<String>,
    tables: Vec<TableCurve>,
    building: Option<Task<()>>,
    /// The parameters of a plug-in that the project moves.
    curves: BTreeSet<u32>,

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
    /// The last settings loaded or saved.
    settings: Option<FileHash>,
    /// The requested settings that it could not take.
    refused: Option<FileHash>,
    /// It has to get its settings again, or start again if there are none.
    is_moved: bool,
    /// The parameters that curves have moved since it got them, also curves that are gone.
    moved: BTreeSet<u32>,
    /// Another song is open, and it does not have the settings of that one yet.
    is_of_other_song: bool,
    /// Its settings have moved knobs that also have curves.
    curves_are_due: bool,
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
            saving_route: None,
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
            settings_revision: None,
            first_is_due: false,
            samples: Vec::new(),
            knobs: Vec::new(),
            unknown: None,
            tables: Vec::new(),
            building: None,
            curves: BTreeSet::new(),
            phase: Phase::Waiting,
            seat: ProcessorConnection::Nowhere,
            own: None,
        }
    }

    /// Closes the plugin. `next` is what comes instead.
    pub fn stop(&mut self, next: Phase) -> Option<Leaving> {
        self.counted = Default::default();
        self.saving_build = None;
        self.saving_route = None;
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
            Phase::Running(running) => self.is_playing() && running.follows(self.settings),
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
        let has = |running: &Running| running.settings.is_some() || running.is_moved;
        self.settings.is_none() && self.running().is_some_and(has)
    }

    pub fn set_curves(&mut self, curves: BTreeSet<u32>) {
        if let Phase::Running(running) = &mut self.phase {
            running.moved.extend(&curves);
        }
        self.curves = curves;
    }

    /// Another song is open, with these curves. This is as after opening it, but what runs goes
    /// on. `is_moved` says that the former song has moved something here with a controller.
    pub fn song_changed(&mut self, curves: &BTreeSet<u32>, is_moved: bool) {
        self.first_is_due = false;
        self.told_build = None;
        match &mut self.phase {
            Phase::Failed(_) => self.phase = Phase::Waiting,
            Phase::Running(running) if self.device.plugin().is_some() => {
                let keeper = running.keeper.as_ref();
                let is_touched = keeper.is_some_and(|it| it.is_touched(&*running.plugin));
                running.is_moved |= is_moved || is_touched || !running.moved.is_subset(curves);
                running.is_of_other_song = true;
                running.refused = None;
            }
            _ => {}
        }
    }

    /// Where the engine has to send the curves again, once.
    pub fn take_curves_to_send(&mut self) -> Option<ProcessorSlot> {
        let Phase::Running(running) = &mut self.phase else {
            return None;
        };
        std::mem::take(&mut running.curves_are_due).then_some(())?;
        running.moved.clone_from(&self.curves);
        self.seat.place()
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
                _ if !self.is_loaded()
                    || running.is_of_other_song
                    || matches!(self.seat, ProcessorConnection::Waiting(_)) =>
                {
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
        if has_settings && running.keeper.is_some() && !running.follows(self.settings) {
            return true;
        }
        let hangs = running.plugin.health() == Health::NotResponding;
        let failed = running
            .keeper
            .as_ref()
            .is_some_and(PluginStateSaver::has_failed);
        if give_up && (hangs || failed) {
            return true;
        }
        if running.parameters.is_setting() {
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

    /// Whether it can start again for another side chain or output. The next one gets the
    /// settings of the project, so whatever somebody has turned has to be there before.
    pub fn is_saved_for_route(&mut self, now: Instant) -> bool {
        let Phase::Running(running) = &mut self.phase else {
            return true;
        };
        let is_right = self.is_mine && !running.is_of_other_song && running.follows(self.settings);
        let Some(keeper) = running.keeper.as_mut().filter(|_| is_right) else {
            return true;
        };
        let (plugin, parameters) = (&*running.plugin, &running.parameters);
        if parameters.is_setting() || !keeper.is_settled() {
            return false;
        }
        let (is_touched, has_failed) = (keeper.is_touched(plugin), keeper.has_failed());
        let is_first = self.saving_route.is_none();
        let (since, asked) = self.saving_route.get_or_insert((now, None));
        if is_first && is_touched {
            keeper.complain_again();
        }
        if is_first && keeper.is_saved(plugin) && plugin.is_editor_open() {
            keeper.look(plugin);
            return false;
        }
        let end = *since + LONGEST;
        if parameters.hands.is_holding() && now < end {
            return false;
        }
        if keeper.is_saved(plugin) || has_failed && !is_touched {
            return true;
        }
        // One that rests is saved by itself. From here on it reports changes all the time, or a
        // hand does not rest. If the last answer had nothing new in it, nobody is turning it.
        let is_restless = keeper.is_restless() || keeper.is_busy(RESTLESS, now);
        let is_due = match *asked {
            None => has_failed || is_restless && now > *since + RESTLESS,
            Some(_) if has_failed => false,
            Some(at) => {
                let is_touched = parameters.touched_at.is_some_and(|it| it >= at);
                if keeper.is_restless() && !is_touched || at >= end {
                    return true;
                }
                is_restless && now > at + REST
            }
        };
        if is_due {
            *asked = Some(now);
            keeper.hurry(plugin, now);
        }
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
            // It must not go on with the sound of another song.
            Err(why) if running.keeper.is_none() || running.is_of_other_song => {
                let why =
                    format!("{why}. Try again, or choose the plug-in again to start without them.");
                return vec![self.failure(why, true)];
            }
            Err(why) => {
                running.refused = self.settings;
                running.keeper = Some(PluginStateSaver::after_refusal(&*running.plugin, now));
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
        let moved = self.curves.clone();
        self.seat = ProcessorConnection::Waiting(processor);
        self.phase = Phase::Running(Box::new(Running {
            plugin,
            parameters: Default::default(),
            settings: None,
            refused: None,
            is_moved: false,
            is_of_other_song: false,
            moved,
            curves_are_due: false,
            restore: None,
            keeper: None,
            opening: None,
            late_blocks: 0,
            late_at: None,
        }));
    }

    /// An instrument that starts waits for its tables. One that plays gets them when they are
    /// there.
    pub fn build_tables(&mut self, tables: Vec<TableCurve>) {
        if tables != self.tables {
            self.building = Some(built_in_effects::build_tables(tables.clone()));
            self.tables = tables;
        }
    }

    /// One of Moss's own effects does not have to wait for its turn.
    pub fn start_own(&mut self) {
        if !matches!(self.phase, Phase::Waiting) || !self.device.has_knobs() {
            return;
        };
        if let Some(why) = self.unknown.clone() {
            self.phase = Phase::Failed(why);
            return;
        }
        if self.building.as_ref().is_some_and(|it| it.poll().is_none()) {
            return;
        }
        self.building = None;
        match built_in_effects::load(&self.device, &self.knobs, self.samples.clone()) {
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
        if !running.follows(self.settings) {
            return None;
        }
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
        if running.parameters.waiting_for_agent() && !keeper.is_hurrying() {
            // The ordered state request behind the set owns this revision.
            // A background save would consume it under the wrong name.
            return None;
        }
        let parameters_are_set = !running.parameters.is_setting();
        match keeper.tick(&*running.plugin, store, now, parameters_are_set)? {
            Ok(settings) => Some(Event::Changed(settings, keeper.take_author())),
            Err(why) if self.saving_route.is_some() && keeper.is_touched(&*running.plugin) => {
                Some(Event::Notice(format!(
                    "The settings of “{}” on “{}” cannot be saved: {why}. Moss tries again. \
                     Until then, the new side chain or output has no effect, and a bounce sounds \
                     as before the last changes.",
                    self.device.name(),
                    self.track_name
                )))
            }
            Err(why) => Some(Event::Notice(format!(
                "The settings of “{}” on “{}” cannot be saved: {why}. Moss tries again. \
                 Until then, a bounce sounds as before the last changes.",
                self.device.name(),
                self.track_name
            ))),
        }
    }

    pub(super) fn request_settings(
        &mut self,
        settings: Option<FileHash>,
        revision: Option<ChangeId>,
        now: Instant,
    ) {
        if (self.settings, self.settings_revision) != (settings, revision) {
            self.discard_save(now);
            self.settings = settings;
            self.settings_revision = revision;
        }
    }

    pub(super) fn request_is_current(&self, editor: &Editor) -> bool {
        editor.project().slot(self.slot).is_some_and(|slot| {
            slot.state == self.settings
                && editor.slot_state_revision(self.slot) == self.settings_revision
                && slot.owner.is_none_or(|owner| owner == editor.me())
        })
    }

    pub(super) fn discard_save(&mut self, now: Instant) {
        if let Phase::Running(running) = &mut self.phase
            && let Some(keeper) = &mut running.keeper
        {
            running.is_moved = true;
            running.refused = None;
            running.parameters.forget_agent_requests();
            running.parameters.hurry_when_set = false;
            keeper.discard_pending(&*running.plugin, now);
        }
    }

    /// These settings of the user are in the project now.
    pub(super) fn saved(&mut self, settings: FileHash, editor: &Editor) {
        self.settings = Some(settings);
        self.settings_revision = editor.slot_state_revision(self.slot);
        if let Phase::Running(running) = &mut self.phase {
            running.settings = Some(settings);
            if running.refused.take().is_some() {
                running.is_moved = false;
            }
        }
    }

    /// They are in the store, but the project could not write them down. Returns whether the
    /// user has to know.
    pub fn not_saved(&mut self, now: Instant) -> bool {
        match &mut self.phase {
            Phase::Running(running) => {
                (running.keeper.as_mut()).is_some_and(|keeper| keeper.not_saved(now))
            }
            _ => false,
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

    /// The project needs the first settings, and has to get them.
    pub fn owes_first(&self) -> bool {
        self.first_is_due && self.keeper().is_some() && self.waits_for_first()
    }

    /// Whether the last changes are not in the project, although they were asked for.
    pub fn owes_settings(&self) -> bool {
        let is_unsaved = |keeper: &PluginStateSaver| !keeper.is_settled() || keeper.has_failed();
        self.keeper().is_some_and(is_unsaved)
            || (self.running()).is_some_and(|running| running.parameters.is_setting())
            || self.owes_first()
    }

    pub fn look_in_open_editor(&mut self) {
        if self.is_mine
            && self.device.plugin().is_some()
            && let Phase::Running(running) = &mut self.phase
            && running.follows(self.settings)
            && running.plugin.is_editor_open()
            && let Some(keeper) = &mut running.keeper
        {
            keeper.look_after_pending();
        }
    }

    /// See [`PluginStateSaver::hurry`].
    pub fn hurry(&mut self, now: Instant) {
        if let Phase::Running(running) = &mut self.phase
            && running.follows(self.settings)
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

    /// Somebody else says from now on how it sounds. Knobs that Moss was still turning, for a
    /// person or an agent, cannot be saved any more. So it gets the settings of the project
    /// again: otherwise it would hand over those knobs once it is mine again.
    pub fn give_away(&mut self) {
        self.close_window();
        if let Phase::Running(running) = &mut self.phase {
            let keeper = running.keeper.as_mut();
            let author = keeper.and_then(PluginStateSaver::take_author);
            if running.parameters.forget_requests() || author.is_some() {
                running.is_moved = true;
                running.refused = None;
            }
        }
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
    /// Whether the request is settled and the next save may build on it.
    pub(super) fn follows(&self, settings: Option<FileHash>) -> bool {
        match self.refused {
            Some(refused) => settings == Some(refused),
            None => self.settings == settings && !self.is_moved,
        }
    }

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
            self.is_of_other_song = false;
            return Ok(());
        };
        if self.follows(Some(wanted)) {
            self.restore = None;
            self.is_of_other_song = false;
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
                        // Whoever wants the former ones now has to send them again.
                        self.is_moved = true;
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
                        self.is_moved = false;
                        self.is_of_other_song = false;
                        self.curves_are_due = true;
                        self.parameters.has_new_settings = true;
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
