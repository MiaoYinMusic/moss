//! Requests belong to one running instance. A restart discards even replies
//! that are still on their way from the previous process.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;
use std::time::Instant;

use moss_audio_engine::host_time_from_nanos;
use moss_plugin_host::{ParameterEdit, ParameterInfo};
use moss_project_model::{SlotId, Ticks, TrackKind};

use super::live_instance::{Phase, Running, reason};
use super::parameter_recording::PluginAutomation;
use super::state_saver::PluginStateSaver;
use super::{LoadedPlugin, Reply, answer};
use crate::sounds::Sounds;
use crate::state::Core;
use crate::{Session, SessionError};

const MAX_TEXT: usize = 256;
const IN_FLIGHT: usize = 16;

type TextKey = (u32, u64);

#[derive(Default)]
pub(in crate::sounds) struct Parameters {
    revision: Option<u32>,
    list: Option<Rc<[ParameterInfo]>>,
    asking: Option<Reply<Vec<ParameterInfo>>>,
    values: BTreeMap<u32, f64>,
    watching: RefCell<BTreeMap<u32, u64>>,
    next: u64,
    reading: Option<(Vec<u32>, Reply<Vec<f64>>)>,
    text: VecDeque<(TextKey, Option<String>)>,
    formatting: RefCell<BTreeMap<TextKey, Reply<String>>>,
    setting: VecDeque<Setting>,
    /// What an agent has asked for together. Each of them goes to the plug-in when the
    /// one before is in the project.
    rest: VecDeque<(u32, f64, crate::AgentEdit)>,
    pub hurry_when_set: bool,
    /// Its settings have moved the knobs since the values were read.
    pub has_new_settings: bool,
    /// When somebody has last put a hand on a knob or let go of one.
    pub touched_at: Option<Instant>,
    pub(in crate::sounds) hands: PluginAutomation,
}

struct AgentTurn {
    by: crate::AgentEdit,
    revision: u32,
    /// The host processes the set and this save in order. A local implementation
    /// may finish a save before it has even accepted the set.
    state: Option<Reply<Vec<u8>>>,
}

impl AgentTurn {
    /// Some plug-ins apply the value only when polled. A save that already
    /// returned the old state cannot describe that future change.
    fn ready(&mut self, keeper: &mut PluginStateSaver, plugin: &dyn LoadedPlugin) -> bool {
        if let Some(result) = self.state.as_mut().and_then(answer) {
            let unchanged = plugin.changes() == self.revision.wrapping_sub(1)
                || result.as_ref().is_ok_and(|bytes| keeper.is_baseline(bytes));
            self.state = (!unchanged).then(|| Box::pin(std::future::ready(result)) as Reply<_>);
        }
        if self.state.is_some() {
            return true;
        }
        if !keeper.ready(plugin) {
            keeper.hurry(plugin, Instant::now());
            return false;
        }
        self.revision = plugin.changes().wrapping_add(1);
        true
    }
}

struct Setting {
    agent: Option<AgentTurn>,
    id: u32,
    value: f64,
    /// Only changes from our own window start gestures. Returning to the
    /// curve after a release must never start another one.
    gesture: Option<(u64, f64)>,
    /// A mouse-up may arrive before the plug-in answers the last move.
    release: Option<(u64, bool)>,
    reply: Reply<()>,
}

impl Parameters {
    fn info(&self, id: u32) -> Option<&ParameterInfo> {
        self.list.as_ref()?.iter().find(|p| p.id == id)
    }

    fn poll(
        &mut self,
        plugin: &dyn LoadedPlugin,
        core: &mut Core,
        slot: SlotId,
        keeper: &mut PluginStateSaver,
    ) {
        let revision = plugin.parameter_revision();
        if self.revision != Some(revision) {
            self.revision = Some(revision);
            self.list = None;
            self.asking = Some(plugin.parameters());
            self.text.clear();
            self.formatting.get_mut().clear();
            self.values.clear();
            self.reading = None;
            self.next = 0;
            core.changed.parameters.insert(slot);
        }
        if let Some(reply) = self.asking.as_mut().and_then(answer) {
            self.asking = None;
            match reply {
                Ok(list) => {
                    self.watching
                        .get_mut()
                        .retain(|id, _| list.iter().any(|p| p.id == *id));
                    self.list = Some(list.into());
                }
                Err(error) => core.notice(reason(error)),
            }
            core.changed.parameters.insert(slot);
        }

        self.poll_values(plugin, core, slot);
        self.poll_settings(core, slot, plugin, keeper);
    }

    fn poll_values(&mut self, plugin: &dyn LoadedPlugin, core: &mut Core, slot: SlotId) {
        let now = core.engine.host_time();
        if self.list.is_some() && std::mem::take(&mut self.has_new_settings) {
            // The next ride goes back to them.
            let until = now.saturating_add(host_time_from_nanos(1_000_000_000));
            let known = self.values.keys().filter(|id| self.info(**id).is_some());
            let known: Vec<_> = known.map(|id| (*id, until)).collect();
            self.watching.get_mut().extend(known);
        }
        self.watching.get_mut().retain(|_, until| *until >= now);
        if self.reading.is_none()
            && self.list.is_some()
            && !self.watching.get_mut().is_empty()
            && now >= self.next
        {
            let ids: Vec<_> = self.watching.get_mut().keys().copied().collect();
            let reply = plugin.parameter_values(&ids);
            self.reading = Some((ids, reply));
            self.next = now.saturating_add(host_time_from_nanos(50_000_000));
        }
        if let Some((ids, reply)) = &mut self.reading
            && let Some(result) = answer(reply)
        {
            if let Ok(values) = result {
                for (&id, value) in ids.iter().zip(values) {
                    if !self.hands.held(id) && self.values.insert(id, value) != Some(value) {
                        core.changed.parameters.insert(slot);
                    }
                }
            }
            self.reading = None;
        }
        self.formatting.get_mut().retain(|key, reply| {
            let Some(result) = answer(reply) else {
                return true;
            };
            if self.text.len() == MAX_TEXT {
                self.text.pop_front();
            }
            // Some controllers cannot format a value. Remember that too.
            self.text.push_back((*key, result.ok()));
            core.changed.parameters.insert(slot);
            false
        });
    }

    fn poll_settings(
        &mut self,
        core: &mut Core,
        slot: SlotId,
        plugin: &dyn LoadedPlugin,
        keeper: &mut PluginStateSaver,
    ) {
        // Keep requests in order and use the time of the request. A refusal
        // must leave the document as it was.
        while let Some(setting) = self.setting.front_mut() {
            if let Some(turn) = &mut setting.agent
                && !turn.ready(keeper, plugin)
            {
                break;
            }
            let before = plugin.changes();
            let Some(result) = answer(&mut setting.reply) else {
                break;
            };
            match result {
                Ok(()) => {
                    if let Some((time, fixed)) = setting.gesture {
                        let edit = ParameterEdit::Moved(setting.id, setting.value);
                        self.hands.edit(core, slot, time, edit, Some(fixed));
                    }
                    if let Some(turn) = setting.agent.take() {
                        let state = if before != plugin.changes() {
                            plugin.save_state()
                        } else {
                            turn.state.unwrap_or_else(|| plugin.save_state())
                        };
                        keeper.capture(turn.revision, state, turn.by);
                        self.hurry_when_set = true;
                    }
                    self.values.insert(setting.id, setting.value);
                }
                Err(error) => core.notice(reason(error)),
            }
            if let Some((time, cancel)) = setting.release {
                self.hands.let_go(core, slot, setting.id, time, cancel);
            }
            self.setting.pop_front();
            core.changed.parameters.insert(slot);
        }
    }

    fn send(
        &mut self,
        plugin: &dyn LoadedPlugin,
        id: u32,
        value: f64,
        gesture: Option<(u64, f64)>,
    ) -> Result<bool, SessionError> {
        let mut reply = plugin.set_parameter(id, value);
        if self.setting.is_empty()
            && let Some(result) = answer(&mut reply)
        {
            result.map_err(|error| SessionError::say(reason(error)))?;
            self.values.insert(id, value);
            return Ok(true);
        }
        self.setting.push_back(Setting {
            agent: None,
            id,
            value,
            gesture,
            release: None,
            reply,
        });
        Ok(false)
    }

    /// Returns whether there were any. The plug-in can still turn those that it has got.
    pub fn forget_requests(&mut self) -> bool {
        let is_setting = self.is_setting();
        self.rest.clear();
        self.setting.clear();
        is_setting
    }

    pub(super) fn forget_agent_requests(&mut self) {
        self.rest.clear();
        self.setting.retain(|setting| setting.agent.is_none());
    }

    pub fn waiting_for_agent(&self) -> bool {
        self.setting.front().is_some_and(|s| s.agent.is_some())
    }

    pub fn is_setting(&self) -> bool {
        self.left() != [0, 0]
    }

    /// Knobs that wait for their turn, and those that the plug-in is turning.
    pub fn left(&self) -> [usize; 2] {
        [self.rest.len(), self.setting.len()]
    }
}

impl Sounds {
    fn running_mut(&mut self, slot: SlotId) -> Option<&mut Running> {
        let live = self.slots.live.iter_mut().find(|live| live.slot == slot)?;
        if live.device.plugin().is_none() || live.keeper().is_none() {
            return None;
        }
        match &mut live.phase {
            Phase::Running(running) => Some(running),
            _ => None,
        }
    }

    /// Drain edits before the take lands or is discarded. A late answer
    /// must not start another ride after the recording has gone away.
    pub(crate) fn end_note_rides(&mut self, core: &mut Core) {
        if !core.note_rides.is_empty() {
            self.poll_parameters(core, false, true);
        }
    }

    pub(in crate::sounds) fn share_parameter_names(
        &self,
        core: &mut Core,
        dirty: &moss_project_model::Dirty,
    ) {
        for live in &self.slots.live {
            if self.renders.is_shared
                && !dirty.tracks.contains(&live.track)
                && !core.changed.parameters.contains(&live.slot)
            {
                continue;
            }
            if let Some(list) = live.running().and_then(|r| r.parameters.list.as_ref())
                && core.editor.slot_locked_by(live.slot).is_none()
                && core.editor.project().slot(live.slot).is_some()
                && let Err(error) = core.editor.set_parameter_names(live.slot, |id| {
                    list.iter()
                        .find(|p| p.id == id)
                        .map(crate::automation::parameter_title)
                })
            {
                core.notice(error.to_string());
            }
        }
    }

    pub(in crate::sounds) fn tick_parameters(&mut self, core: &mut Core, closing: bool) {
        self.poll_parameters(core, closing, false);
    }

    fn poll_parameters(&mut self, core: &mut Core, closing: bool, ending_notes: bool) {
        let mut held = BTreeSet::new();
        let mut touched = None;
        let playing = &self.slots.playing;
        for live in &mut self.slots.live {
            if !live.is_mine
                && let Phase::Running(running) = &mut live.phase
            {
                // Somebody has taken it over, so nobody here can let go of its knobs.
                running.parameters.hands.tick(core, live.slot, true);
                running.parameters.hands.take_returns();
            }
            if live.device.plugin().is_none() || live.keeper().is_none() {
                continue;
            }
            let Phase::Running(running) = &mut live.phase else {
                continue;
            };
            let (slot, plugin, p) = (live.slot, &*running.plugin, &mut running.parameters);
            let Some(keeper) = running.keeper.as_mut() else {
                continue;
            };
            p.poll(plugin, core, slot, keeper);
            let ending = ending_notes && core.note_rides.contains_key(&live.track);
            let closing = closing || ending;
            if ending {
                for request in &mut p.setting {
                    request.gesture = None;
                    request.release = None;
                }
            }
            if !closing {
                p.hands.begin_write(core, slot, live.track);
            }
            for event in plugin.take_edits() {
                let time = host_time_from_nanos(event.host_nanos);
                if !matches!(event.edit, ParameterEdit::Moved(..)) {
                    p.touched_at = Some(Instant::now());
                }
                let id = match event.edit {
                    ParameterEdit::Moved(id, _) | ParameterEdit::Touched(id) => {
                        if touched.is_none_or(|(when, _)| when <= time) {
                            touched = Some((time, (slot, id)));
                        }
                        id
                    }
                    ParameterEdit::Released(id) => id,
                };
                let fixed = p
                    .values
                    .get(&id)
                    .copied()
                    .or_else(|| p.info(id).map(|info| info.default_normalized));
                if p.info(id)
                    .is_none_or(|info| info.can_automate && !info.is_read_only)
                    || p.hands.held(id)
                {
                    p.hands.edit(core, slot, time, event.edit, fixed);
                }
                if let ParameterEdit::Moved(id, value) = event.edit {
                    p.values.insert(id, value);
                }
                core.changed.parameters.insert(slot);
            }
            p.hands.tick(core, slot, closing);
            for (id, value) in p.hands.take_returns() {
                if core
                    .editor
                    .project()
                    .track(live.track)
                    .is_some_and(|t| t.kind == TrackKind::Instrument)
                    && !playing.contains(&live.track)
                {
                    continue;
                }
                if let Err(error) = p.send(plugin, id, value, None) {
                    core.notice(error.to_string());
                }
                core.changed.parameters.insert(slot);
            }
            held.extend(p.hands.ids().map(|id| (slot, id)));
            held.extend(
                p.setting
                    .iter()
                    .filter(|s| s.gesture.is_some())
                    .map(|s| (slot, s.id)),
            );
            if p.hurry_when_set && !p.is_setting() {
                live.hurry(Instant::now());
            }
        }
        if let Some((_, key)) = touched {
            self.last_touched = Some(key);
        }
        self.last_touched = self
            .last_touched
            .filter(|(slot, _)| core.editor.project().slot(*slot).is_some());
        if held != core.mix.held_parameters {
            core.mix.held_parameters = held;
            core.mix.is_new = true;
        }
    }
}

impl Session {
    fn running_plugin(&self, slot: SlotId) -> Option<&Running> {
        self.sounds
            .slots
            .live
            .iter()
            .find(|l| l.slot == slot)?
            .running()
    }

    pub(crate) fn parameter_overridden(&self, slot: SlotId, id: u32) -> bool {
        self.running_plugin(slot).is_some_and(|r| {
            r.parameters.hands.held(id)
                || r.parameters
                    .setting
                    .iter()
                    .any(|s| s.id == id && s.gesture.is_some())
        })
    }

    pub(crate) fn held_plugin_tracks(
        &self,
    ) -> impl Iterator<Item = moss_project_model::TrackId> + '_ {
        self.sounds.slots.live.iter().filter_map(|live| {
            let p = &live.running()?.parameters;
            (p.hands.ids().next().is_some() || p.setting.iter().any(|s| s.gesture.is_some()))
                .then_some(live.track)
        })
    }

    pub(crate) fn parameter_held(&self, slot: SlotId, id: u32) -> bool {
        self.running_plugin(slot)
            .is_some_and(|r| r.parameters.hands.in_hand(id))
    }

    pub(crate) fn parameter_writing(&self, slot: SlotId, id: u32) -> Option<&[(Ticks, f64)]> {
        self.running_plugin(slot)?.parameters.hands.writing(id)
    }

    pub(crate) fn hold_parameter(
        &mut self,
        slot: SlotId,
        id: u32,
        value: f64,
    ) -> Result<(), SessionError> {
        self.turn_parameter(slot, id, value, true, None)
    }

    pub(crate) fn release_parameter(&mut self, slot: SlotId, id: u32, cancel: bool) {
        let Some(running) = self.sounds.running_mut(slot) else {
            return;
        };
        let p = &mut running.parameters;
        let time = self.core.engine.host_time();
        if let Some(setting) = p
            .setting
            .iter_mut()
            .rfind(|s| s.id == id && s.gesture.is_some())
        {
            setting.release = Some((time, cancel));
        } else {
            p.hands.let_go(&mut self.core, slot, id, time, cancel);
        }
        self.core.changed.parameters.insert(slot);
    }

    /// The current catalog. Its order may change. Use parameter ids for edits.
    pub fn plugin_parameters(&self, slot: SlotId) -> Option<Rc<[ParameterInfo]>> {
        self.running_plugin(slot)?.parameters.list.clone()
    }

    /// Latest known normalized value, without requesting a read.
    pub fn cached_parameter(&self, slot: SlotId, id: u32) -> Option<f64> {
        self.running_plugin(slot)?
            .parameters
            .values
            .get(&id)
            .copied()
    }

    /// Asking keeps this value in the next second's batched reads.
    pub fn plugin_parameter(&self, slot: SlotId, id: u32) -> Option<f64> {
        let p = &self.running_plugin(slot)?.parameters;
        if p.info(id).is_none() {
            return p.values.get(&id).copied();
        }
        let now = self.core.engine.host_time();
        p.watching
            .borrow_mut()
            .insert(id, now.saturating_add(host_time_from_nanos(1_000_000_000)));
        p.values.get(&id).copied()
    }

    /// Like turning the knob without a touch switch. A refusal after the
    /// request was sent is reported in the next tick that sees it.
    pub fn set_plugin_parameter(
        &mut self,
        slot: SlotId,
        id: u32,
        value: f64,
    ) -> Result<(), SessionError> {
        self.turn_parameter(slot, id, value, false, None)
    }

    /// Pending includes the gap between a successful reply and the file
    /// reaching the project. A stopped instance can no longer commit.
    pub fn parameter_edit_pending(&self, slot: SlotId, task: u64) -> bool {
        self.running_plugin(slot).is_some_and(|r| {
            r.keeper.as_ref().and_then(PluginStateSaver::pending_task) == Some(task)
                || (r.parameters.rest.iter()).any(|(.., by)| by.agent.task == task)
                || r.parameters.setting.iter().any(|set| {
                    set.agent
                        .as_ref()
                        .is_some_and(|turn| turn.by.agent.task == task)
                })
        })
    }

    /// A state is opaque. The previous author's whole edit must be in
    /// history before the next author can change a single parameter.
    pub fn prepare_parameter_edit(&mut self, slot: SlotId) -> Result<bool, SessionError> {
        super::slots::check_is_mine(&self.core, slot)?;
        let state = self.project().slot(slot).and_then(|s| s.state);
        if self
            .sounds
            .slots
            .live
            .iter()
            .any(|live| live.slot == slot && !live.request_is_current(&self.core.editor))
        {
            return Ok(false);
        }
        self.sounds.slots.want_first(slot);
        let running = self
            .sounds
            .running_mut(slot)
            .ok_or_else(|| SessionError::say("Wait for the plug-in to start."))?;
        if !running.follows(state)
            || running.parameters.is_setting()
            || running.parameters.hands.ids().next().is_some()
        {
            return Ok(false);
        }
        let Some(keeper) = &mut running.keeper else {
            return Ok(false);
        };
        if !keeper.ready(&*running.plugin) {
            keeper.hurry(&*running.plugin, Instant::now());
            return Ok(false);
        }
        Ok(true)
    }

    /// The saved plug-in state is the edit. Do not start a local automation ride.
    /// Several are turned one after the other, each in an edit of the same task.
    pub fn set_plugin_parameters_for(
        &mut self,
        slot: SlotId,
        values: &[(u32, f64)],
        by: crate::AgentEdit,
    ) -> Result<(), SessionError> {
        if !self.prepare_parameter_edit(slot)? {
            return Err(SessionError::say(
                "Wait for the previous plug-in settings to be saved and try again.",
            ));
        }
        let Some(((id, value), rest)) = values.split_first() else {
            return Ok(());
        };
        self.turn_parameter(slot, *id, *value, false, Some(by.clone()))?;
        if let Some(running) = self.sounds.running_mut(slot) {
            let rest = rest.iter().map(|(id, value)| (*id, *value, by.clone()));
            running.parameters.rest.extend(rest);
        }
        Ok(())
    }

    /// Goes on with what [`set_plugin_parameters_for`](Self::set_plugin_parameters_for)
    /// has begun.
    pub(crate) fn turn_waiting_parameters(&mut self) {
        let running = self.sounds.slots.live.iter().filter_map(|live| {
            let waits = !live.running()?.parameters.rest.is_empty();
            waits.then_some(live.slot)
        });
        for slot in running.collect::<Vec<_>>() {
            let Some(running) = self.sounds.running_mut(slot) else {
                continue;
            };
            let mut rest = std::mem::take(&mut running.parameters.rest);
            let turned = self.prepare_parameter_edit(slot).and_then(|is_ready| {
                match is_ready.then(|| rest.pop_front()).flatten() {
                    Some((id, value, by)) => self.turn_parameter(slot, id, value, false, Some(by)),
                    None => Ok(()),
                }
            });
            if let Err(why) = turned {
                self.core.notice(why);
            }
            if let Some(running) = self.sounds.running_mut(slot) {
                running.parameters.rest = rest;
            }
        }
    }

    fn turn_parameter(
        &mut self,
        slot: SlotId,
        id: u32,
        value: f64,
        hold: bool,
        by: Option<crate::AgentEdit>,
    ) -> Result<(), SessionError> {
        if !(0.0..=1.0).contains(&value) {
            return Err(SessionError::say("Enter a parameter value from 0 to 1."));
        }
        super::slots::check_is_mine(&self.core, slot)?;
        let running = self
            .sounds
            .running_mut(slot)
            .ok_or_else(|| SessionError::say("Wait for the plug-in to start."))?;
        let p = &mut running.parameters;
        let info = p.info(id).ok_or_else(|| {
            SessionError::say(
                "Refresh the plug-in's parameter list and choose an available parameter.",
            )
        })?;
        if info.is_read_only {
            return Err(SessionError::say(
                "This parameter is read-only. Choose another parameter.",
            ));
        }
        let fixed = p
            .values
            .get(&id)
            .copied()
            .unwrap_or(info.default_normalized);
        if p.setting.len() >= IN_FLIGHT {
            return Err(SessionError::say(
                "The plug-in is busy. Try again in a moment.",
            ));
        }
        let time = self.core.engine.host_time();
        let gesture = (by.is_none() && info.can_automate).then_some((time, fixed));
        p.touched_at = Some(Instant::now());
        let plugin = &*running.plugin;
        let revision = plugin.changes().wrapping_add(1);
        let accepted = p.send(plugin, id, value, gesture)?;
        if let Some(by) = by {
            // Queue the save before returning to the caller. In particular
            // another turn before the next tick must not enter this snapshot.
            let state = plugin.save_state();
            if accepted {
                if let Some(keeper) = &mut running.keeper {
                    keeper.capture(revision, state, by);
                }
            } else if let Some(request) = p.setting.back_mut() {
                let mut turn = AgentTurn {
                    by,
                    revision,
                    state: Some(state),
                };
                if let Some(keeper) = &mut running.keeper {
                    turn.ready(keeper, plugin);
                }
                request.agent = Some(turn);
            }
        }
        if hold && gesture.is_some() {
            p.hands.edit(
                &mut self.core,
                slot,
                time,
                ParameterEdit::Touched(id),
                Some(fixed),
            );
        }
        if accepted && gesture.is_some() {
            p.hands.edit(
                &mut self.core,
                slot,
                time,
                ParameterEdit::Moved(id, value),
                Some(fixed),
            );
        }
        self.sounds.last_touched = Some((slot, id));
        self.core.changed.parameters.insert(slot);
        Ok(())
    }

    /// A display string in the plug-in's units. Watch Changed::parameters
    /// for the answer. Only a bounded number of requests can be outstanding.
    pub fn parameter_text(&self, slot: SlotId, id: u32, value: f64) -> Option<String> {
        if !(0.0..=1.0).contains(&value) {
            return None;
        }
        let running = self.running_plugin(slot)?;
        let p = &running.parameters;
        p.info(id)?;
        let key = (id, value.to_bits());
        if let Some((_, text)) = p.text.iter().find(|(k, _)| *k == key) {
            return text.clone();
        }
        let mut formatting = p.formatting.borrow_mut();
        if formatting.len() < IN_FLIGHT {
            formatting
                .entry(key)
                .or_insert_with(|| running.plugin.text_of(id, value));
        }
        None
    }

    /// Whether texts that [`parameter_text`](Self::parameter_text) was asked for are
    /// still on their way. Afterwards a missing one is one that the plug-in cannot say.
    pub fn parameter_texts_pending(&self, slot: SlotId) -> bool {
        (self.running_plugin(slot)).is_some_and(|r| !r.parameters.formatting.borrow().is_empty())
    }

    pub fn last_touched(&self) -> Option<(SlotId, u32)> {
        self.sounds.last_touched
    }
}
