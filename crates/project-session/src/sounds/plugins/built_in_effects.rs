//! The effects that Moss brings along. They run in this process, start at once and
//! cannot crash it. For everything around them they look like a plugin whose
//! settings never change: their knobs are in the project, one by one.

use std::collections::{BTreeMap, BTreeSet};
use std::future;
use std::time::{Duration, Instant};

use moss_effects::Parameter;
use moss_plugin_host::{Health, KeyPress, Timing};
use moss_project_model::{Automated, Device, Slot, SlotId};

use super::live_instance::Loaded;
use super::{LoadedPlugin, Reply};
use crate::SAMPLE_RATE;
use crate::effects::{effect_of, instrument_of, moving_curve};
use crate::state::Core;

/// The engine may play by an old plan for this long.
const OLD_PLAN: Duration = Duration::from_millis(200);

pub(in crate::sounds) enum Controls {
    Effect(moss_effects::Controls),
    Instrument(moss_instruments::Controls),
}

impl Controls {
    fn set(&self, id: u16, v: f64) {
        match self {
            Self::Effect(c) => c.set(id, v),
            Self::Instrument(c) => c.set(id, v),
        }
    }
}

pub(in crate::sounds) fn load(
    device: &Device,
    knobs: &[(u16, f64)],
    samples: Vec<moss_instruments::Sample>,
) -> Result<(Loaded, BuiltInEffect), String> {
    let (processor, controls, parameters) = if let Some(kind) = instrument_of(device) {
        let (processor, c) = moss_instruments::create(kind, SAMPLE_RATE, knobs, samples);
        (processor, Controls::Instrument(c), kind.parameters())
    } else if let Some(effect) = device.built_in().and_then(effect_of) {
        let (processor, c) = moss_effects::create(effect, SAMPLE_RATE, knobs);
        (processor, Controls::Effect(c), effect.parameters())
    } else {
        return Err(format!("Update Moss to use “{}”.", device.name()));
    };
    let plugin = Own {
        effect: match &controls {
            Controls::Effect(c) => Some(c.clone()),
            Controls::Instrument(_) => None,
        },
    };
    let own = BuiltInEffect {
        parameters,
        controls,
        set: BTreeMap::new(),
        taken: BTreeMap::new(),
    };
    Ok(((Box::new(plugin), processor), own))
}

/// The main thread's half of an effect.
pub(in crate::sounds) struct BuiltInEffect {
    parameters: &'static [Parameter],
    pub controls: Controls,
    /// Where the knobs were put. `None` is for those that a curve moves.
    set: BTreeMap<u16, Option<f64>>,
    /// Knobs that a curve has just let go of. Until the engine knows that, it may
    /// turn them once more.
    taken: BTreeMap<u16, Instant>,
}

impl BuiltInEffect {
    /// Puts the knobs to where the project or a hand wants them.
    pub fn follow(&mut self, core: &Core, slot: &Slot, now: Instant) {
        let project = core.editor.project();
        let has_curve: BTreeSet<_> = (project.automated(slot.track).into_iter())
            .filter(|of| moving_curve(project, *of).is_some())
            .collect();
        for parameter in self.parameters {
            let of = Automated::Knob(slot.id, parameter.id);
            let held = core.mix.held.get(&of);
            let wanted = match held {
                Some(position) => Some(parameter.from_unit(*position)),
                None if has_curve.contains(&of) => None,
                None => Some(slot.knobs.get(&parameter.id).copied())
                    .map(|value| parameter.clamp(value.unwrap_or(parameter.default))),
            };
            let old = self.set.insert(parameter.id, wanted);
            if old == Some(wanted) {
                continue;
            }
            match wanted {
                Some(value) => self.controls.set(parameter.id, value),
                None => drop(self.taken.remove(&parameter.id)),
            }
            if old == Some(None) {
                self.taken.insert(parameter.id, now + OLD_PLAN);
            }
        }
    }

    pub fn tick(&mut self, now: Instant) {
        for id in self.taken.keys() {
            if let Some(Some(value)) = self.set.get(id) {
                self.controls.set(*id, *value);
            }
        }
        self.taken.retain(|_, until| now < *until);
    }
}

/// Instruments are never late, and some effects are late by one of their knobs.
struct Own {
    effect: Option<moss_effects::Controls>,
}

fn reply<T: 'static>(value: T) -> Reply<T> {
    Box::pin(future::ready(Ok(value)))
}

impl LoadedPlugin for Own {
    fn health(&self) -> Health {
        Health::Running
    }

    fn changes(&self) -> u32 {
        0
    }

    fn save_state(&self) -> Reply<Vec<u8>> {
        reply(Vec::new())
    }

    fn load_state(&self, _: Vec<u8>) -> Reply<()> {
        reply(())
    }

    /// The window of Moss shows its knobs.
    fn open_editor(&self) -> Reply<()> {
        reply(())
    }

    fn close_editor(&self) -> Reply<()> {
        reply(())
    }

    fn is_editor_open(&self) -> bool {
        false
    }

    fn take_keys(&self) -> Vec<KeyPress> {
        Vec::new()
    }

    fn take_quit_request(&self) -> bool {
        false
    }

    fn latency(&self) -> u32 {
        self.effect.as_ref().map_or(0, |effect| effect.latency())
    }

    fn timing(&self) -> Timing {
        Timing::default()
    }
}

/// Where the effects are in the engine, for the curves of their knobs.
pub(in crate::sounds) type SlotIndices = BTreeMap<SlotId, usize>;
