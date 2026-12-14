//! Requests belong to one running instance. A restart discards even replies
//! that are still on their way from the previous process.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

use moss_engine::host_time_from_nanos;
use moss_host::{ParameterEdit, ParameterInfo};
use moss_model::{SlotId, Ticks, TrackKind};

use super::Sounds;
use super::live::{Phase, Running, reason};
use super::plugins::{LoadedPlugin, Reply, answer};
use super::rides::Hands;
use crate::state::Core;
use crate::{Session, SessionError};

const MAX_TEXT: usize = 256;
const IN_FLIGHT: usize = 16;

type TextKey = (u32, u64);

#[derive(Default)]
pub(super) struct Parameters {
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
    // Match confirmations to the exact revision the keeper saved. A later
    // manual turn must never inherit a pending agent's identity.
    pub(super) authors: BTreeMap<u32, crate::AgentEdit>,
    pub hurry_when_set: bool,
    pub(super) hands: Hands,
}

struct Setting {
    by: Option<crate::AgentEdit>,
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

    fn poll(&mut self, plugin: &dyn LoadedPlugin, core: &mut Core, slot: SlotId) {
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
        self.poll_settings(core, slot, plugin);
    }

    fn poll_values(&mut self, plugin: &dyn LoadedPlugin, core: &mut Core, slot: SlotId) {
        let now = core.engine.host_time();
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

    fn poll_settings(&mut self, core: &mut Core, slot: SlotId, plugin: &dyn LoadedPlugin) {
        // Keep requests in order and use the time of the request. A refusal
        // must leave the document as it was.
        while let Some(setting) = self.setting.front_mut() {
            let Some(result) = answer(&mut setting.reply) else {
                break;
            };
            match result {
                Ok(()) => {
                    if let Some((time, fixed)) = setting.gesture {
                        let edit = ParameterEdit::Moved(setting.id, setting.value);
                        self.hands.edit(core, slot, time, edit, Some(fixed));
                    }
                    if let Some(by) = setting.by.take() {
                        self.authors.insert(plugin.changes(), by);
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
            by: None,
            id,
            value,
            gesture,
            release: None,
            reply,
        });
        Ok(false)
    }

    pub fn is_setting(&self) -> bool {
        !self.setting.is_empty()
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
        if let Some(take) = &core.note_rides {
            self.poll_parameters(core, false, Some(take.track));
        }
    }

    pub(super) fn tick_parameters(&mut self, core: &mut Core, closing: bool) {
        self.poll_parameters(core, closing, None);
    }

    fn poll_parameters(
        &mut self,
        core: &mut Core,
        closing: bool,
        ending: Option<moss_model::TrackId>,
    ) {
        let mut held = BTreeSet::new();
        let mut touched = None;
        let playing = &self.slots.playing;
        for live in &mut self.slots.live {
            if live.device.plugin().is_none() || live.keeper().is_none() {
                continue;
            }
            let Phase::Running(running) = &mut live.phase else {
                continue;
            };
            let (slot, plugin, p) = (live.slot, &*running.plugin, &mut running.parameters);
            p.poll(plugin, core, slot);
            let closing = closing || ending == Some(live.track);
            if ending == Some(live.track) {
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
                live.hurry(std::time::Instant::now());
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

    pub(crate) fn held_plugin_tracks(&self) -> impl Iterator<Item = moss_model::TrackId> + '_ {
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

    /// The saved plug-in state is the edit. Do not start a local automation ride.
    pub fn set_plugin_parameter_for(
        &mut self,
        slot: SlotId,
        id: u32,
        value: f64,
        by: crate::AgentEdit,
    ) -> Result<(), SessionError> {
        self.turn_parameter(slot, id, value, false, Some(by))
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
        let accepted = p.send(&*running.plugin, id, value, gesture)?;
        if let Some(by) = by {
            if accepted {
                p.authors.insert(running.plugin.changes(), by);
                p.hurry_when_set = true;
            } else if let Some(request) = p.setting.back_mut() {
                request.by = Some(by);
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

    pub fn last_touched(&self) -> Option<(SlotId, u32)> {
        self.sounds.last_touched
    }
}
