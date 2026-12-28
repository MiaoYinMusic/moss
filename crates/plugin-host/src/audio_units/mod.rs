//! One Audio Unit per child. Keep all discovery of parameter ranges and
//! all object ownership on the main thread.
mod callbacks;
mod events;
mod instantiate;
mod midi_output;
mod parameters;
mod property;
pub(crate) mod registry;
mod render;
mod state;
mod view;

use objc2::MainThreadMarker;
use objc2_audio_toolbox::*;
use std::cell::{Cell, RefCell, UnsafeCell};
use std::rc::Rc;
use std::sync::{Arc, atomic::Ordering::Relaxed};

use crate::{
    AudioConfig, HostError, PluginInfo,
    hosted::Hosted,
    main_thread::MainThreadDrop,
    parameters::Catalog,
    parameters::gestures::EditQueue,
    process::{KeyQueue, note_ports},
};
use callbacks::Block;
use events::{Changes, Listener};
use parameters::{Parameters, Ranges};
use property::{GLOBAL, get, set};
use render::Processor;

struct Instance {
    unit: AudioUnit,
    block: Box<UnsafeCell<Block>>,
    initialized: bool,
}

impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: the last half owns this instance. Its callbacks remain
        // valid through uninitialization and disposal.
        unsafe {
            if self.initialized {
                AudioUnitUninitialize(self.unit);
            }
            AudioComponentInstanceDispose(self.unit);
        }
    }
}

pub(crate) struct Plugin {
    editor: RefCell<Option<view::Editor>>,
    listener: RefCell<Listener>,
    parameters: RefCell<Parameters>,
    changes: Arc<Changes>,
    revision: Cell<u32>,
    updates: RefCell<rtrb::Producer<Ranges>>,
    retired: RefCell<rtrb::Consumer<Ranges>>,
    pending: RefCell<Option<Ranges>>,
    latency: Cell<u32>,
    tail: Cell<u32>,
    rate: f64,
    info: PluginInfo,
    v3: bool,
    note_ports: u32,
    main: MainThreadMarker,
    instance: Arc<MainThreadDrop<Instance>>,
}

impl Plugin {
    pub fn load(
        info: &PluginInfo,
        config: AudioConfig,
        offline: bool,
    ) -> Result<(Self, Box<Processor>), HostError> {
        let main = MainThreadMarker::new().ok_or(HostError::NotMainThread)?;
        let (unit, v3) = instantiate::create(info)?;
        let rate = config.sample_rate;
        let mut instance = Instance {
            unit,
            block: Box::new(UnsafeCell::new(Block::new(rate))),
            initialized: false,
        };
        let kind = u32::from_be_bytes(*info.id.class.first_chunk().expect("16-byte class"));
        let effect = kind != registry::INSTRUMENT;
        let channels = render::format(unit, rate, effect)?;
        Block::install(instance.block.get(), unit, effect)?;
        let sends_notes = midi_output::install(instance.block.get(), unit);
        if offline {
            set(unit, kAudioUnitProperty_OfflineRender, GLOBAL, 1u32);
        }
        // SAFETY: the stream and callback addresses are set and remain valid.
        HostError::check("AudioUnitInitialize", unsafe { AudioUnitInitialize(unit) })?;
        instance.initialized = true;
        // Only Processor can cross threads. The unit itself stays main-thread owned.
        #[allow(clippy::arc_with_non_send_sync)]
        let instance = Arc::new(MainThreadDrop::new(instance));
        let parameters = Parameters::read(unit);
        let changes = Arc::new(Changes::default());
        let listener = Listener::new(unit, parameters.ranges.clone(), changes.clone());
        let (updates, rx) = rtrb::RingBuffer::new(2);
        let (tx, retired) = rtrb::RingBuffer::new(2);
        let midi = !effect || kind == registry::MUSIC_EFFECT;
        let processor = Processor::new(
            instance.clone(),
            channels,
            midi,
            offline,
            parameters.ranges.clone(),
            rx,
            tx,
        );
        let plugin = Self {
            instance,
            main,
            info: info.clone(),
            v3,
            // Moss lists none without sound.
            note_ports: note_ports(midi, sends_notes, true),
            rate,
            editor: RefCell::default(),
            changes,
            listener: RefCell::new(listener),
            parameters: RefCell::new(parameters),
            updates: RefCell::new(updates),
            retired: RefCell::new(retired),
            pending: RefCell::default(),
            revision: Cell::default(),
            latency: Cell::default(),
            tail: Cell::default(),
        };
        plugin.timing();
        Ok((plugin, Box::new(processor)))
    }

    fn timing(&self) {
        let frames = |property| {
            (get(self.instance.unit, property, 0, 0f64).unwrap_or_default() * self.rate).round()
                as u32
        };
        self.latency.set(frames(kAudioUnitProperty_Latency));
        self.tail.set(frames(kAudioUnitProperty_TailTime));
    }

    fn refresh(&self) {
        let unit = self.instance.unit;
        let parameters = Parameters::read(unit);
        self.listener.replace(Listener::new(
            unit,
            parameters.ranges.clone(),
            self.changes.clone(),
        ));
        self.pending.replace(Some(parameters.ranges.clone()));
        self.parameters.replace(parameters);
        self.revision.set(self.revision.get().wrapping_add(1));
        self.publish_ranges();
    }

    fn publish_ranges(&self) {
        while self.retired.borrow_mut().pop().is_ok() {}
        let mut updates = self.updates.borrow_mut();
        if !updates.is_full()
            && let Some(ranges) = self.pending.take()
        {
            let _ = updates.push(ranges);
        }
    }
}

impl Hosted for Plugin {
    fn note_ports(&self) -> u32 {
        self.note_ports
    }
    fn latency(&self) -> u32 {
        self.latency.get()
    }
    fn tail_frames(&self) -> u32 {
        self.tail.get()
    }
    fn changes(&self) -> u32 {
        self.changes.dirty.load(Relaxed)
    }
    fn parameter_revision(&self) -> u32 {
        self.revision.get()
    }
    fn catalog(&self) -> Rc<Catalog> {
        self.parameters.borrow().catalog.clone()
    }

    fn idle(&self, queue: &EditQueue) {
        if self.changes.revision.swap(false, Relaxed) {
            self.refresh();
        }
        if self.changes.timing.swap(false, Relaxed) {
            self.timing();
        }
        self.publish_ranges();
        for event in self.changes.edits.take() {
            queue.push(event);
        }
        if self.is_editor_open() {
            if let Some(editor) = self.editor.borrow().as_ref() {
                editor.follow();
            }
        } else {
            self.close_editor();
        }
    }

    fn values(&self, ids: &[u32]) -> Result<Vec<f64>, String> {
        self.parameters.borrow().values(self.instance.unit, ids)
    }
    fn text_of(&self, id: u32, value: f64) -> Result<String, String> {
        self.parameters.borrow().text(self.instance.unit, id, value)
    }
    fn value_of(&self, id: u32, text: &str) -> Result<f64, String> {
        self.parameters.borrow().parse(self.instance.unit, id, text)
    }
    fn set_parameter(&self, id: u32, value: f64) -> Result<(), String> {
        let range = self.parameters.borrow().range(id)?;
        self.listener
            .borrow()
            .set(self.instance.unit, id, range.plain(value))?;
        self.changes.dirty.fetch_add(1, Relaxed);
        self.timing();
        Ok(())
    }
    fn save_state(&self) -> Result<Vec<u8>, HostError> {
        state::save(self.instance.unit, &self.info.id.class)
    }
    fn load_state(&self, bytes: &[u8], queue: &EditQueue) -> Result<(), HostError> {
        self.idle(queue);
        state::restore(self.instance.unit, self.info.id, bytes)?;
        self.refresh();
        self.timing();
        Ok(())
    }

    fn open_editor(&self, keys: &'static KeyQueue) -> Result<(), HostError> {
        if let Some(editor) = self
            .editor
            .borrow()
            .as_ref()
            .filter(|e| !e.window.close_requested())
        {
            editor.window.show();
            return Ok(());
        }
        self.close_editor();
        let editor = view::Editor::open(
            self.instance.unit,
            self.v3,
            &self.info.name,
            self.main,
            keys,
        )?;
        self.editor.replace(Some(editor));
        Ok(())
    }
    fn is_editor_open(&self) -> bool {
        self.editor
            .borrow()
            .as_ref()
            .is_some_and(|e| !e.window.close_requested())
    }
    fn close_editor(&self) {
        self.editor.take();
    }
}
