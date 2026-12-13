//! Owns the engine and the loaded plugins.
//!
//! Plugin code may open menus or dialogs that spin the main run loop, and GPUI
//! draws frames from inside such a nested loop. Two rules follow:
//!
//! * Call anything here that reaches a plugin from a spawned task, never from
//!   inside an entity update or a render, where GPUI's state is borrowed.
//! * Never hold a borrow of the rack's own cells across a call into a plugin.
//!
//! Quitting is the one exception to the first rule, see [`Rack::is_closing`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use loindaw_engine::{AudioProcessor, Engine, Slot};
use loindaw_host::Plugin;

pub struct Rack {
    /// `None` without a sound card, and once the app is quitting.
    engine: RefCell<Option<Engine>>,
    instrument: RefCell<Option<Rc<Plugin>>>,
    effect: RefCell<Option<Rc<Plugin>>>,
    closing: Cell<bool>,
}

impl Rack {
    pub fn new(engine: Option<Engine>) -> Rc<Self> {
        Rc::new(Self {
            engine: RefCell::new(engine),
            instrument: RefCell::default(),
            effect: RefCell::default(),
            closing: Cell::new(false),
        })
    }

    /// Runs `f` with the engine, or returns the default if there is none.
    /// Safe to call from anywhere on the main thread, because no engine method
    /// runs plugin code.
    pub fn engine<R: Default>(&self, f: impl FnOnce(&mut Engine) -> R) -> R {
        self.engine.borrow_mut().as_mut().map(f).unwrap_or_default()
    }

    fn cell(&self, slot: Slot) -> &RefCell<Option<Rc<Plugin>>> {
        match slot {
            Slot::Instrument => &self.instrument,
            Slot::Effect => &self.effect,
        }
    }

    pub fn plugin(&self, slot: Slot) -> Option<Rc<Plugin>> {
        self.cell(slot).borrow().clone()
    }

    /// Puts a plugin into `slot`, replacing the current one. Calls plugins.
    pub fn insert(&self, slot: Slot, plugin: Plugin, processor: Box<dyn AudioProcessor>) {
        self.engine(|engine| engine.set_plugin(slot, Some(processor)));
        let old = self.cell(slot).replace(Some(Rc::new(plugin)));
        drop(old);
    }

    /// Empties `slot`. Calls the plugin.
    pub fn remove(&self, slot: Slot) {
        self.engine(|engine| engine.set_plugin(slot, None));
        let old = self.cell(slot).take();
        drop(old);
    }

    /// Housekeeping, about 100 times a second. Calls plugins.
    pub fn tick(&self) {
        let retired = self.engine(Engine::poll);
        drop(retired);
        for slot in [Slot::Instrument, Slot::Effect] {
            if let Some(plugin) = self.plugin(slot) {
                plugin.idle();
            }
        }
    }

    /// True from the moment the app quits. GPUI's state stays borrowed while
    /// [`close`](Self::close) runs plugin code, and that code may let other
    /// tasks run. They must not update an entity then, or the app aborts.
    pub fn is_closing(&self) -> bool {
        self.closing.get()
    }

    /// Stops audio, then closes the plugins. The order matters: stopping the
    /// stream hands the processors back, and only then may a plugin be closed.
    pub fn close(&self) {
        self.closing.set(true);
        let engine = self.engine.take();
        drop(engine);
        for slot in [Slot::Instrument, Slot::Effect] {
            let plugin = self.cell(slot).take();
            drop(plugin);
        }
        loindaw_host::shutdown();
    }
}
