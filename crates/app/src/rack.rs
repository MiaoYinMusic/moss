//! Owns the engine and the loaded plugins.
//!
//! Plugins run in processes of their own, so nothing here runs plugin code or
//! waits for it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use moss_engine::{AudioProcessor, Engine, TestSynth};
use moss_host::{PluginProcess, RetiredPlugin};

use crate::plan;

pub struct Rack {
    /// `None` in measurements of the window, and once the app is quitting.
    engine: RefCell<Option<Engine>>,
    instrument: RefCell<Option<Rc<LoadedPlugin>>>,
    effect: RefCell<Option<Rc<LoadedPlugin>>>,
    retired: RefCell<Vec<RetiredPlugin>>,
}

/// A plugin in a slot. It stays there after a crash, until the user decides.
pub struct LoadedPlugin {
    pub process: PluginProcess,
    /// The newest known settings, to bring the plugin back after a crash.
    pub snapshot: RefCell<Option<Vec<u8>>>,
    /// The settings are being saved to a file, or restored from it.
    pub is_transferring: Cell<bool>,
    /// Why the last attempt to restart it has failed.
    pub restart_error: RefCell<Option<String>>,
}

/// A place in the one chain of plugins that there is until every track has its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Instrument,
    Effect,
}

pub const SLOTS: [Slot; 2] = [Slot::Instrument, Slot::Effect];

impl Rack {
    pub fn new(engine: Option<Engine>) -> Rc<Self> {
        let rack = Rc::new(Self {
            engine: RefCell::new(engine),
            instrument: RefCell::default(),
            effect: RefCell::default(),
            retired: RefCell::default(),
        });
        rack.remove(Slot::Instrument);
        rack
    }

    /// Runs `f` with the engine, or returns the default if there is none.
    pub fn engine<R: Default>(&self, f: impl FnOnce(&mut Engine) -> R) -> R {
        self.engine.borrow_mut().as_mut().map(f).unwrap_or_default()
    }

    fn cell(&self, slot: Slot) -> &RefCell<Option<Rc<LoadedPlugin>>> {
        match slot {
            Slot::Instrument => &self.instrument,
            Slot::Effect => &self.effect,
        }
    }

    pub fn plugin(&self, slot: Slot) -> Option<Rc<LoadedPlugin>> {
        self.cell(slot).borrow().clone()
    }

    /// Puts a plugin into `slot`, replacing the current one.
    pub fn insert(&self, slot: Slot, plugin: Rc<LoadedPlugin>, processor: Box<dyn AudioProcessor>) {
        self.replace(slot, Some(plugin), Some(processor));
    }

    /// Empties the slot. A built-in synth takes the place of an instrument.
    pub fn remove(&self, slot: Slot) {
        let synth = || Box::new(TestSynth::new(plan::SAMPLE_RATE)) as Box<_>;
        self.replace(slot, None, (slot == Slot::Instrument).then(synth));
    }

    fn replace(
        &self,
        slot: Slot,
        plugin: Option<Rc<LoadedPlugin>>,
        processor: Option<Box<dyn AudioProcessor>>,
    ) {
        self.engine(|engine| engine.set_processor(plan::INSTRUMENTS, slot as usize, processor));
        if let Some(old) = self.cell(slot).replace(plugin) {
            self.retired.borrow_mut().push(old.process.retirement());
        }
    }

    /// Housekeeping, about 100 times a second.
    pub fn tick(&self) {
        // Closes plugins that were replaced, once the audio thread lets go.
        drop(self.engine(Engine::poll));
        self.retired
            .borrow_mut()
            .retain(RetiredPlugin::still_in_use);
    }

    /// Whether the user pressed Cmd-Q in a plugin window.
    pub fn take_quit_request(&self) -> bool {
        SLOTS
            .into_iter()
            .filter_map(|slot| self.plugin(slot))
            .any(|plugin| plugin.process.take_quit_request())
    }

    /// Stops audio and closes the plugins. Their processes end by themselves,
    /// soon after the app.
    pub fn close(&self) {
        self.engine.take();
        for slot in SLOTS {
            let Some(plugin) = self.cell(slot).take() else {
                continue;
            };
            let timing = plugin.process.timing();
            println!(
                "{}: {} blocks, {} late, {:.0?} each, plus {:.0?} for the other process \
                 (at most {:.0?})",
                plugin.process.info().name,
                timing.blocks,
                timing.late,
                timing.plugin,
                timing.overhead,
                timing.worst_overhead,
            );
        }
    }
}
