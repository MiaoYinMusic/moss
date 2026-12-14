//! Requests belong to one running instance. A restart discards even replies
//! that are still on their way from the previous process.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

use moss_engine::host_time_from_nanos;
use moss_host::{ParameterEdit, ParameterInfo};
use moss_model::SlotId;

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
    watching: BTreeMap<u32, u64>,
    next: u64,
    reading: Option<(Vec<u32>, Reply<Vec<f64>>)>,
    text: VecDeque<(TextKey, Option<String>)>,
    formatting: BTreeMap<TextKey, Reply<String>>,
    setting: VecDeque<Setting>,
    pub hurry_when_set: bool,
    hands: Hands,
}

struct Setting {
    id: u32,
    value: f64,
    /// Only changes from our own window start gestures. Returning to the
    /// curve after a release must never start another one.
    gesture: Option<(u64, f64)>,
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
            self.formatting.clear();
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
                        .retain(|id, _| list.iter().any(|p| p.id == *id));
                    self.list = Some(list.into());
                }
                Err(error) => core.notice(reason(error)),
            }
            core.changed.parameters.insert(slot);
        }

        self.poll_values(plugin, core, slot);
        self.poll_settings(core, slot);
    }

    fn poll_values(&mut self, plugin: &dyn LoadedPlugin, core: &mut Core, slot: SlotId) {
        let now = core.engine.host_time();
        self.watching.retain(|_, until| *until >= now);
        if self.reading.is_none()
            && self.list.is_some()
            && !self.watching.is_empty()
            && now >= self.next
        {
            let ids: Vec<_> = self.watching.keys().copied().collect();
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
        self.formatting.retain(|key, reply| {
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

    fn poll_settings(&mut self, core: &mut Core, slot: SlotId) {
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
                    self.values.insert(setting.id, setting.value);
                }
                Err(error) => core.notice(reason(error)),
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
            id,
            value,
            gesture,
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
        if live.device.vst3().is_none() || live.keeper().is_none() {
            return None;
        }
        match &mut live.phase {
            Phase::Running(running) => Some(running),
            _ => None,
        }
    }

    pub(super) fn tick_parameters(&mut self, core: &mut Core, closing: bool) {
        let mut held = BTreeSet::new();
        let mut touched = None;
        let playing = &self.slots.playing;
        for live in &mut self.slots.live {
            if live.device.vst3().is_none() || live.keeper().is_none() {
                continue;
            }
            let Phase::Running(running) = &mut live.phase else {
                continue;
            };
            let (slot, plugin, p) = (live.slot, &*running.plugin, &mut running.parameters);
            p.poll(plugin, core, slot);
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
                p.hands.edit(core, slot, time, event.edit, fixed);
                if let ParameterEdit::Moved(id, value) = event.edit {
                    p.values.insert(id, value);
                }
                core.changed.parameters.insert(slot);
            }
            p.hands.tick(core, slot, closing);
            for (id, value) in p.hands.take_returns() {
                if !playing.contains(&live.track) {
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
    /// The current catalog. Its order may change. Use parameter ids for edits.
    pub fn plugin_parameters(&self, slot: SlotId) -> Option<Rc<[ParameterInfo]>> {
        let live = self
            .sounds
            .slots
            .live
            .iter()
            .find(|live| live.slot == slot)?;
        live.running()?.parameters.list.clone()
    }

    /// Asking keeps this value in the next second's batched reads.
    pub fn plugin_parameter(&mut self, slot: SlotId, id: u32) -> Option<f64> {
        let p = &mut self.sounds.running_mut(slot)?.parameters;
        p.info(id)?;
        let now = self.core.engine.host_time();
        p.watching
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
        if !(0.0..=1.0).contains(&value) {
            return Err(SessionError::say("Enter a parameter value from 0 to 1."));
        }
        if let Some(why) = super::slots::why_not_here(&self.core, slot) {
            return Err(why.into());
        }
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
        if p.send(&*running.plugin, id, value, Some((time, fixed)))? {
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
    pub fn parameter_text(&mut self, slot: SlotId, id: u32, value: f64) -> Option<String> {
        if !(0.0..=1.0).contains(&value) {
            return None;
        }
        let running = self.sounds.running_mut(slot)?;
        let p = &mut running.parameters;
        p.info(id)?;
        let key = (id, value.to_bits());
        if let Some((_, text)) = p.text.iter().find(|(k, _)| *k == key) {
            return text.clone();
        }
        if p.formatting.len() < IN_FLIGHT {
            p.formatting
                .entry(key)
                .or_insert_with(|| running.plugin.text_of(id, value));
        }
        None
    }

    pub fn last_touched(&self) -> Option<(SlotId, u32)> {
        self.sounds.last_touched
    }
}
