//! The main-thread half of a plugin. Only used in plugin processes.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use moss_engine::AudioProcessor;
use objc2::MainThreadMarker;
use rtrb::{Consumer, Producer, RingBuffer};
use vst3::Steinberg::Vst::IEditControllerTrait;
use vst3::Steinberg::Vst::RestartFlags_::{
    kIoChanged, kLatencyChanged, kMidiCCAssignmentChanged, kReloadComponent,
};

use crate::editor::Editor;
use crate::edits::Edit;
use crate::instance::Instance;
use crate::main_thread::MainThreadDrop;
use crate::processor::{OutputValue, Processor};
use crate::state::State;
use crate::{AudioConfig, HostError, PluginInfo, module};

/// Capacity of the parameter rings. Larger than what a plugin usually changes
/// at once, such as when it loads a preset.
const PARAMETER_RING: usize = 1024;

/// The main-thread half of a loaded plugin. It is `!Send`.
///
/// Every method may run plugin code, and that may run a nested event loop. So do
/// not call them while holding a borrow that an event handler needs.
///
/// Dropping it closes the editor. The plugin itself is terminated when the
/// audio processor is gone as well.
pub struct Plugin {
    info: PluginInfo,
    // Declared before `instance`, because it has to go first. Shared, so that no
    // borrow is held while the editor calls into the plugin.
    editor: RefCell<Option<Rc<Editor>>>,
    instance: Arc<MainThreadDrop<Instance>>,
    latency: Cell<u32>,
    edits: RefCell<Producer<Edit>>,
    output_values: RefCell<Consumer<OutputValue>>,
    main_thread: MainThreadMarker,
}

impl Plugin {
    /// Loads and activates a plugin. Main thread only.
    ///
    /// The processor must be dropped on the main thread. Dropped elsewhere after
    /// the `Plugin`, it leaks the plugin.
    pub fn load(
        info: &PluginInfo,
        config: AudioConfig,
        offline: bool,
    ) -> Result<(Plugin, Box<dyn AudioProcessor>), HostError> {
        let main_thread = MainThreadMarker::new().ok_or(HostError::NotMainThread)?;
        let factory = module::load(&info.path)?;
        let mut instance = Instance::new(factory, &info.class_id)?;
        let buses = instance.activate(config.sample_rate, offline)?;
        let latency = instance.latency();
        let instance = Arc::new(MainThreadDrop::new(instance));

        let (edits, edits_out) = RingBuffer::new(PARAMETER_RING);
        let (output_values_in, output_values) = RingBuffer::new(PARAMETER_RING);
        let processor = Processor::new(
            instance.clone(),
            buses,
            config.sample_rate,
            edits_out,
            output_values_in,
        );
        let plugin = Plugin {
            info: info.clone(),
            editor: RefCell::default(),
            instance,
            latency: Cell::new(latency),
            edits: RefCell::new(edits),
            output_values: RefCell::new(output_values),
            main_thread,
        };
        Ok((plugin, Box::new(processor)))
    }

    /// The delay last reported by the plugin, in frames.
    pub fn latency(&self) -> u32 {
        self.latency.get()
    }

    /// Counts the changes to the settings that the plugin has reported.
    pub fn changes(&self) -> u32 {
        self.instance.handler.changes()
    }

    /// Does the periodic work. Call about 60 times a second.
    ///
    /// Passes parameter edits from the editor to the audio thread and values
    /// reported by the audio thread to the editor, and completes closing or
    /// resizing the editor window by the user.
    pub fn idle(&self) {
        self.instance
            .handler
            .edits
            .send(&mut self.edits.borrow_mut());
        self.show_output_values();
        self.handle_restart_requests();

        if let Some(editor) = self.current_editor() {
            editor.follow_window();
        } else {
            self.close_editor();
        }
    }

    fn show_output_values(&self) {
        let Some(controller) = self.instance.controller() else {
            return;
        };
        // Bounded, since the audio thread keeps adding values.
        for _ in 0..PARAMETER_RING {
            let output = self.output_values.borrow_mut().pop();
            let Ok(output) = output else {
                return;
            };
            // Many plugins share the values between their halves, so an outdated
            // one would overwrite the state that was just loaded.
            if output.states_loaded == self.instance.states_loaded() {
                // SAFETY: main thread, no pointers.
                unsafe { controller.setParamNormalized(output.id, output.value) };
            }
        }
    }

    /// Reloading and changing buses would require taking back the processor.
    fn handle_restart_requests(&self) {
        let flags = self.instance.handler.take_restart_flags();
        if flags & kMidiCCAssignmentChanged != 0 {
            self.instance.midi.refresh(self.instance.controller());
        }
        if flags & kLatencyChanged != 0 {
            self.latency.set(self.instance.latency());
        }
        for (flag, what) in [(kReloadComponent, "a reload"), (kIoChanged, "new buses")] {
            if flags & flag != 0 {
                eprintln!("moss-host: ignored {what} for {}", self.info.name);
            }
        }
    }

    /// Opens the editor in a window of its own, or brings it to the front.
    pub fn open_editor(&self, keys: &'static crate::process::KeyQueue) -> Result<(), HostError> {
        if let Some(editor) = self.current_editor() {
            editor.show();
            return Ok(());
        }
        self.close_editor();
        let controller = self.instance.controller().ok_or(HostError::NoEditor)?;
        let editor = Editor::open(controller, &self.info.name, self.main_thread, keys)?;
        self.editor.replace(Some(Rc::new(editor)));
        Ok(())
    }

    /// Closes the editor window if it is open.
    pub fn close_editor(&self) {
        // The borrow has ended when the editor is dropped, which runs plugin
        // code.
        let editor = self.editor.take();
        drop(editor);
    }

    /// Whether the editor window is open. `false` as soon as the user closed it.
    pub fn is_editor_open(&self) -> bool {
        self.current_editor().is_some()
    }

    /// The editor, unless it is closed or waits for [`idle`](Self::idle) to
    /// close it.
    fn current_editor(&self) -> Option<Rc<Editor>> {
        let editor = self.editor.borrow().clone();
        editor.filter(|editor| !editor.close_requested())
    }

    /// Returns the plugin's settings for [`load_state`](Self::load_state).
    pub fn save_state(&self) -> Result<Vec<u8>, HostError> {
        self.instance.save_state(&self.info.class_id)
    }

    /// Restores settings saved by the same plugin, on any machine.
    ///
    /// Damaged data and data of other plugins is rejected.
    pub fn load_state(&self, state: &[u8]) -> Result<(), HostError> {
        let state = State::decode(state, &self.info.class_id)?;
        let result = self.instance.load_state(&state);
        // The next block may follow the reply immediately, especially offline.
        self.handle_restart_requests();
        result
    }
}
