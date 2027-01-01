//! The main-thread half of a plugin. Only used in plugin processes.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use rtrb::{Consumer, Producer, RingBuffer};
use vst3::ComPtr;
use vst3::Steinberg::Vst::RestartFlags_::{
    kIoChanged, kLatencyChanged, kMidiCCAssignmentChanged, kParamTitlesChanged,
    kParamValuesChanged, kReloadComponent,
};
use vst3::Steinberg::Vst::{IEditController, IEditControllerTrait};
use vst3::Steinberg::kResultOk;

use crate::main_thread::MainThreadDrop;
use crate::parameters::edits::Edit;
use crate::parameters::gestures::{EditQueue, ParameterEdit, TimedEdit};
use crate::parameters::{self, Catalog};
use crate::process::note_ports;
use crate::state::State;
use crate::vst3::Instance;
use crate::vst3::editor::Editor;
use crate::vst3::processor::{OutputValue, Processor};
use crate::{AudioConfig, HostError, PluginInfo, vst3::bundle};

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
    has_side_chain: bool,
    output_names: Vec<String>,
    // Declared before `instance`, because it has to go first. Shared, so that no
    // borrow is held while the editor calls into the plugin.
    editor: RefCell<Option<Rc<Editor>>>,
    instance: Arc<MainThreadDrop<Instance>>,
    latency: Cell<u32>,
    tail: Cell<u32>,
    sample_rate: f64,
    edits: RefCell<Producer<Edit>>,
    output_values: RefCell<Consumer<OutputValue>>,
    main_thread: MainThreadMarker,
    catalog: RefCell<Option<Rc<Catalog>>>,
    pub parameter_revision: Cell<u32>,
    pending: RefCell<HashMap<u32, f64>>,
    last_display: Cell<Option<Instant>>,
    outgoing: RefCell<VecDeque<TimedEdit>>,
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
        side_chain: bool,
        outputs: u16,
    ) -> Result<(Plugin, Box<Processor>), HostError> {
        let main_thread = MainThreadMarker::new().ok_or(HostError::NotMainThread)?;
        let factory = bundle::load(&info.path)?;
        let mut instance = Instance::new(factory, &info.id.class)?;
        let buses = instance.activate_with(config.sample_rate, offline, side_chain, outputs)?;
        let output_names = instance.output_names();
        let has_side_chain = buses.inputs.auxiliary.is_some();
        let latency = instance.latency();
        let tail = instance.tail();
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
            has_side_chain,
            output_names,
            editor: RefCell::default(),
            instance,
            latency: Cell::new(latency),
            tail: Cell::new(tail),
            sample_rate: config.sample_rate,
            edits: RefCell::new(edits),
            output_values: RefCell::new(output_values),
            main_thread,
            catalog: RefCell::default(),
            parameter_revision: Cell::default(),
            pending: RefCell::default(),
            last_display: Cell::default(),
            outgoing: RefCell::default(),
        };
        Ok((plugin, Box::new(processor)))
    }

    fn collect_values(&self) {
        let state = self.instance.states_loaded();
        let mut pending = self.pending.borrow_mut();
        let mut outputs = self.output_values.borrow_mut();
        for _ in 0..PARAMETER_RING {
            let Ok(output) = outputs.pop() else { break };
            if output.states_loaded == state {
                pending.insert(output.id, output.value);
            }
        }
        self.instance.playback.collect(state, &mut pending);
    }

    fn show_values(&self) {
        if self.pending.borrow().is_empty()
            || self
                .last_display
                .get()
                .is_some_and(|time| time.elapsed() < Duration::from_millis(33))
        {
            return;
        }
        self.last_display.set(Some(Instant::now()));
        let pending = self.pending.take();
        if let Some(controller) = self.instance.controller() {
            for (id, value) in pending {
                self.show(controller, id, value);
            }
        }
    }

    fn show(&self, controller: &ComPtr<IEditController>, id: u32, value: f64) -> bool {
        self.instance.handler.setting(id, || {
            // SAFETY: main thread, no pointers.
            unsafe { controller.setParamNormalized(id, value) == kResultOk }
        })
    }

    /// Drain even when the app is behind, so playing the instrument keeps
    /// responding to the window. Merge per tick without crossing boundaries.
    fn forward_edits(&self, queue: &EditQueue) {
        let handler = &self.instance.handler;
        let mut outgoing = self.outgoing.borrow_mut();
        let events = handler.gestures.take();
        for event in &events {
            if let ParameterEdit::Moved(id, value) = event.edit {
                handler.edits.record(id, value);
                self.pending.borrow_mut().remove(&id);
            }
        }
        handler.edits.send(&mut self.edits.borrow_mut());
        if !events.is_empty() {
            outgoing.extend(events);
            let mut seen = HashSet::new();
            // Keep the original timestamp and position of each last move.
            let slice = outgoing.make_contiguous();
            slice.reverse();
            outgoing.retain(|event| match event.edit {
                ParameterEdit::Moved(id, _) => seen.insert(id),
                ParameterEdit::Touched(id) | ParameterEdit::Released(id) => {
                    seen.remove(&id);
                    true
                }
            });
            outgoing.make_contiguous().reverse();
            outgoing.truncate(4096);
        }
        while let Some(&event) = outgoing.front() {
            if !queue.push(event) {
                break;
            }
            outgoing.pop_front();
        }
    }

    fn controller(&self) -> Result<&ComPtr<IEditController>, String> {
        self.instance
            .controller()
            .ok_or_else(|| "This plug-in has no parameter controller.".into())
    }

    fn invalidate_parameters(&self) {
        self.catalog.take();
        self.parameter_revision
            .set(self.parameter_revision.get().wrapping_add(1));
    }

    /// Reloading and changing buses would require taking back the processor.
    fn handle_restart_requests(&self) {
        let flags = self.instance.handler.take_restart_flags();
        if flags & (kParamTitlesChanged | kParamValuesChanged | kReloadComponent) != 0 {
            self.invalidate_parameters();
        }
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

    /// The editor, unless it is closed or waits for [`idle`](Self::idle) to
    /// close it.
    fn current_editor(&self) -> Option<Rc<Editor>> {
        let editor = self.editor.borrow().clone();
        editor.filter(|editor| !editor.close_requested())
    }
}

fn tail_frames(frames: u32, sample_rate: f64) -> u32 {
    match frames {
        u32::MAX => (30. * sample_rate) as u32,
        _ => frames,
    }
}

#[test]
fn vst_tail_preserves_frames_and_limits_infinity_to_thirty_seconds() {
    assert_eq!(tail_frames(144000, 48000.), 144000);
    assert_eq!(tail_frames(u32::MAX, 44100.), 1323000);
}

impl crate::hosted::Hosted for Plugin {
    fn parameter_revision(&self) -> u32 {
        self.parameter_revision.get()
    }
    fn has_side_chain(&self) -> bool {
        self.has_side_chain
    }
    fn note_ports(&self) -> u32 {
        let it = &self.instance;
        note_ports(it.takes_notes(), it.sends_notes(), !it.only_makes_notes())
    }
    fn output_names(&self) -> &[String] {
        &self.output_names
    }
    fn tail_frames(&self) -> u32 {
        tail_frames(self.tail.get(), self.sample_rate)
    }

    /// The delay last reported by the plugin, in frames.
    fn latency(&self) -> u32 {
        self.latency.get()
    }

    /// Counts the changes to the settings that the plugin has reported.
    fn changes(&self) -> u32 {
        self.instance.handler.changes()
    }

    /// Does the periodic work. Call about 60 times a second.
    ///
    /// Passes parameter edits from the editor to the audio thread and values
    /// reported by the audio thread to the editor, and completes closing or
    /// resizing the editor window by the user.
    fn idle(&self, queue: &EditQueue) {
        self.handle_restart_requests();
        self.collect_values();
        self.forward_edits(queue);
        self.show_values();

        if let Some(editor) = self.current_editor() {
            editor.follow_window();
        } else {
            self.close_editor();
        }
    }

    fn catalog(&self) -> Rc<Catalog> {
        self.handle_restart_requests();
        if let Some(catalog) = self.catalog.borrow().clone() {
            return catalog;
        }
        let catalog = Rc::new(
            self.instance
                .controller()
                .map(Catalog::read)
                .unwrap_or_default(),
        );
        self.catalog.replace(Some(catalog.clone()));
        catalog
    }

    fn values(&self, ids: &[u32]) -> Result<Vec<f64>, String> {
        let catalog = self.catalog();
        self.collect_values();
        let mut values = Vec::with_capacity(ids.len());
        for &id in ids {
            catalog.get(id)?;
            let value = self.pending.borrow().get(&id).copied();
            let value = match value {
                Some(value) => value,
                // SAFETY: main thread, the id was returned by the controller.
                None => unsafe { self.controller()?.getParamNormalized(id) },
            };
            values.push(
                parameters::normalized(value).ok_or("The plug-in returned an invalid value.")?,
            );
        }
        Ok(values)
    }

    fn text_of(&self, id: u32, value: f64) -> Result<String, String> {
        self.catalog().get(id)?;
        parameters::text_of(self.controller()?, id, value)
    }

    fn value_of(&self, id: u32, text: &str) -> Result<f64, String> {
        self.catalog().get(id)?;
        parameters::value_of(self.controller()?, id, text)
    }

    fn setting(&self) -> bool {
        self.instance.handler.edits.waiting()
    }

    fn take_refusal(&self) -> bool {
        self.instance.handler.edits.take_refusal()
    }

    fn set_parameter(&self, id: u32, value: f64) -> Result<(), String> {
        if self.catalog().get(id)?.is_read_only {
            return Err("This parameter is read-only. Choose another parameter.".into());
        }
        if self.edits.borrow().is_full() {
            return Err("The plug-in is busy. Try again.".into());
        }
        if !self.show(self.controller()?, id, value) {
            return Err("The plug-in refused this parameter value. Try another value.".into());
        }
        self.collect_values();
        self.pending.borrow_mut().remove(&id);
        let handler = &self.instance.handler;
        let edit = handler.edits.app_edit(id, value);
        // Only this thread pushes, and the server prevents nested requests.
        let _ = self.edits.borrow_mut().push(edit);
        handler.count_change();
        Ok(())
    }

    /// Opens the editor in a window of its own, or brings it to the front.
    fn open_editor(&self, keys: &'static crate::process::KeyQueue) -> Result<(), HostError> {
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
    fn close_editor(&self) {
        // The borrow has ended when the editor is dropped, which runs plugin
        // code.
        let editor = self.editor.take();
        drop(editor);
    }

    /// Whether the editor window is open. `false` as soon as the user closed it.
    fn is_editor_open(&self) -> bool {
        self.current_editor().is_some()
    }

    fn prepare_save(&self, queue: &EditQueue) -> bool {
        self.forward_edits(queue);
        !self.instance.handler.edits.has_pending_native()
    }

    /// Returns the plugin's settings for [`load_state`](Self::load_state).
    fn save_state(&self) -> Result<Vec<u8>, HostError> {
        self.instance.save_state(&self.info.id.class)
    }

    fn prepare_load(&self) -> bool {
        self.instance.handler.edits.try_begin_state_or_edits()
    }

    /// Restores settings saved by the same plugin, on any machine.
    ///
    /// Damaged data and data of other plugins is rejected.
    fn load_state(&self, state: &[u8], queue: &EditQueue) -> Result<(), HostError> {
        let result = State::decode(state, &self.info.id.class).map(|state| {
            // Preserve gesture boundaries even when the state supersedes the edits.
            self.forward_edits(queue);
            self.instance.load_state(&state)
        });
        self.instance.handler.edits.end_state_or_edits();
        let result = result?;
        self.tail.set(self.instance.tail());
        self.pending.borrow_mut().clear();
        self.invalidate_parameters();
        // The next block may follow the reply immediately, especially offline.
        self.handle_restart_requests();
        result
    }
}
