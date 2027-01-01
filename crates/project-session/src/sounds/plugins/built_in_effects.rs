//! The effects that Moss brings along. They run in this process, start at once and
//! cannot crash it. For everything around them they look like a plugin whose
//! settings never change: their knobs are in the project, one by one.

use std::collections::{BTreeMap, BTreeSet};
use std::future;
use std::time::{Duration, Instant};

use moss_effects::Parameter;
use moss_plugin_host::{Health, KeyPress, Timing};
use moss_project_model::{Automated, Device, Project, Slot, SlotId};

use super::live_instance::Loaded;
use super::{LoadedPlugin, Reply};
use crate::effects::{effect_of, instrument_of, moving_curve, parameter, parameters};
use crate::sounds::background_task::Task;
use crate::state::Core;
use crate::{Instrument, SAMPLE_RATE};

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

    fn set_all(&self, knobs: &[(u16, f64)]) {
        match self {
            Self::Effect(c) => knobs.iter().for_each(|(id, v)| c.set(*id, *v)),
            Self::Instrument(c) => c.set_all(knobs),
        }
    }

    fn tick(&self) {
        if let Self::Instrument(c) = self {
            c.tick();
        }
    }

    pub fn set_samples(&self, samples: Vec<moss_instruments::Sample>) {
        if let Self::Instrument(c) = self {
            c.set_samples(samples);
        }
    }
}

/// What to say if this version cannot play one of Moss's own devices as the song wants it: it
/// does not know the device, or for a Wave Synth, Drums or a Sampler one of its knobs or an item
/// of a list. What it knows alone would be a wrong sound, so then the slot is silent.
pub(in crate::sounds) fn unknown_in(slot: &Slot, project: &Project) -> Option<String> {
    let has_knobs = slot.device.has_knobs() && slot.device.midi_effect().is_none();
    let knows = |id, value| parameter(slot, id).is_some_and(|it| it.knows(value));
    let knows_curve = |of| match (of, project.heard_curve(of)) {
        (Automated::Knob(_, id), Some(curve)) => parameter(slot, id).is_some_and(|it| {
            let mut points = curve.points().iter();
            it.items().is_none() || points.all(|point| it.knows(heard(it, point.1)))
        }),
        _ => true,
    };
    // Songs can have other knobs of the older devices, and nobody has ever minded them. Those
    // of a Sampler are up to 2040.
    let counts = |id| match instrument_of(&slot.device) {
        Some(Instrument::WaveSynth) => true,
        Some(Instrument::Drums) => moss_instruments::drums::is_newer(id),
        Some(Instrument::Sampler) => id > 2040,
        _ => false,
    };
    let mut knobs = slot.knobs.iter().filter(|(id, _)| counts(**id));
    let mut curves = (project.automated_knobs(slot.id))
        .filter(|of| matches!(of, Automated::Knob(_, id) if counts(*id)));
    let knows_all = knobs.all(|(id, value)| knows(*id, *value)) && curves.all(knows_curve);
    let is_known = parameters(&slot.device).is_some() && knows_all;
    (has_knobs && !is_known).then(|| update_to_use(&slot.device))
}

/// What the device hears of a point. The engine sends it in single precision, and that can put it
/// on the other side of the border between two items.
fn heard(knob: &Parameter, value: f64) -> f64 {
    knob.from_unit(f64::from(value as f32))
}

/// The lowest and the highest table that a knob chooses, by its id.
pub(in crate::sounds) type TableCurve = (u16, u16, u16);

/// Those of all curves. A Wave Synth begins with the ones where its knobs are. The Drums have only
/// two, which take so long that both come here, before anybody chooses a sound that needs one.
pub(in crate::sounds) fn table_curves(slot: &Slot, project: &Project) -> Vec<TableCurve> {
    match instrument_of(&slot.device) {
        Some(Instrument::WaveSynth) => {}
        Some(Instrument::Drums) => {
            let values = moss_instruments::drums::values_with_tables();
            return values.map(|(id, value)| (id, value, value)).collect();
        }
        _ => return Vec::new(),
    }
    let curves = moss_instruments::wave::TABLES.iter().filter_map(|&id| {
        let knob = parameter(slot, id)?;
        let curve = project.heard_curve(Automated::Knob(slot.id, id))?;
        let table = |value| heard(knob, value) as u16;
        let tables = curve.points().iter().map(|p| table(p.1));
        Some((id, tables.clone().min()?, tables.max()?))
    });
    curves.collect()
}

/// On a thread of its own, because each takes some milliseconds. The audio thread does not
/// build any: until a table is there, it plays the one before it.
pub(in crate::sounds) fn build_tables(curves: Vec<TableCurve>) -> Task<()> {
    Task::start(move |_| {
        for (id, first, last) in curves {
            (first..=last).for_each(|table| moss_instruments::prepare(id, table.into()));
        }
        Ok(())
    })
}

fn update_to_use(device: &Device) -> String {
    format!("Update Moss to use “{}”.", device.name())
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
        return Err(update_to_use(device));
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
    /// Puts the knobs where the heard slot or a hand wants them.
    pub fn follow(&mut self, core: &Core, slot: &Slot, now: Instant) {
        let project = core.editor.project();
        let has_curve: BTreeSet<_> = (project.automated(slot.track).into_iter())
            .filter(|of| moving_curve(project, *of).is_some())
            .collect();
        // An amount of a modulation counts as soon as it is or was in use.
        let mut ids: BTreeSet<_> = self.parameters.iter().map(|it| it.id).collect();
        ids.extend(self.set.keys());
        ids.extend(slot.knobs.keys());
        let moved = has_curve.iter().chain(core.mix.held.keys());
        ids.extend(moved.filter_map(|of| match of {
            Automated::Knob(of, id) if *of == slot.id => Some(*id),
            _ => None,
        }));
        let mut turned = Vec::new();
        for parameter in ids.into_iter().filter_map(|id| parameter(slot, id)) {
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
                Some(value) => turned.push((parameter.id, value)),
                None => drop(self.taken.remove(&parameter.id)),
            }
            if old == Some(None) {
                self.taken.insert(parameter.id, now + OLD_PLAN);
            }
        }
        self.controls.set_all(&turned);
    }

    pub fn tick(&mut self, now: Instant) {
        self.controls.tick();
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
