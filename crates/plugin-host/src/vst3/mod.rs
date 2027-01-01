//! A plugin's component and controller, from creation to termination.

#[cfg_attr(not(target_os = "macos"), path = "bundle_linux.rs")]
pub(super) mod bundle;
pub(super) mod com;
#[cfg(target_os = "macos")]
pub(super) mod controller;
#[cfg(target_os = "macos")]
pub(super) mod editor;
pub(super) mod factory;
pub(super) mod processor;
pub(super) mod strings;
#[cfg(test)]
pub(super) mod test_plugin;

use std::ops::Deref;
use std::sync::atomic::{AtomicU32, Ordering};
use std::{mem, ptr};

use moss_audio_engine::MAX_BLOCK;
use vst3::Steinberg::Vst::BusDirections_::{kInput, kOutput};
use vst3::Steinberg::Vst::BusTypes_::kMain;
use vst3::Steinberg::Vst::MediaTypes_::{kAudio, kEvent};
use vst3::Steinberg::Vst::ProcessModes_::{kOffline, kRealtime};
use vst3::Steinberg::Vst::SymbolicSampleSizes_::kSample32;
use vst3::Steinberg::Vst::{
    BusDirection, BusInfo, IAudioProcessor, IAudioProcessorTrait, IComponent, IComponentHandler,
    IComponentTrait, IConnectionPoint, IConnectionPointTrait, IEditController,
    IEditControllerTrait, MediaType, ProcessSetup, SpeakerArr, SpeakerArrangement,
};
use vst3::Steinberg::{IPluginBase, IPluginBaseTrait, TUID, int32, kResultOk};
use vst3::com_scrape_types::Inherits;
use vst3::{ComPtr, ComWrapper, Interface};

use crate::HostError;
use crate::midi::MidiMapping;
use crate::state::State;
use crate::vst3::com::{ComponentHandler, MemoryStream, interface};
use crate::vst3::factory::Factory;

const AUDIO: MediaType = kAudio as MediaType;
const EVENT: MediaType = kEvent as MediaType;
const INPUT: BusDirection = kInput as BusDirection;
const OUTPUT: BusDirection = kOutput as BusDirection;

/// More than any plugin has in one bus, and in one direction. Guards against
/// nonsense values.
const MAX_CHANNELS: i32 = 64;
const MAX_BUSES: i32 = 256;

/// Everything both halves of a plugin share.
///
/// Create and drop on the main thread. Of the methods called through it,
/// `IAudioProcessor::process` belongs to the audio thread and all others to the
/// main thread. The compiler does not check this, since the bindings declare
/// every interface pointer `Send` and `Sync`.
///
/// Dropping it runs the VST3 shutdown sequence. The fields are declared in the
/// order in which they have to go.
pub struct Instance {
    connection: Option<Connection>,
    controller: Option<Controller>,
    pub processor: ComPtr<IAudioProcessor>,
    component: Initialized<IComponent>,
    pub handler: ComWrapper<ComponentHandler>,
    states_loaded: AtomicU32,
    active: bool,
    pub midi: MidiMapping,
    pub playback: crate::parameters::playback_values::Playback,
    pub process_mode: i32,
    /// Whether it has an input and an output for events.
    event_buses: [bool; 2],
    has_sound: bool,
    _factory: Factory,
}

impl Instance {
    /// Creates and connects the plugin. It still has to be activated.
    pub fn new(factory: Factory, class_id: &[u8; 16]) -> Result<Self, HostError> {
        let component = factory.create::<IComponent>(class_id)?;
        // Only legal before the component is initialised.
        let controller_id = controller_class(&component);
        let component = Initialized::new(component, &factory)?;
        let processor = component
            .cast::<IAudioProcessor>()
            .ok_or(HostError::Unsupported("audio processor"))?;
        let controller = match (component.cast::<IEditController>(), controller_id) {
            (Some(controller), _) => Some(Controller::PartOfComponent(controller)),
            (None, Some(id)) => {
                let controller = factory.create::<IEditController>(&id)?;
                let controller = Initialized::new(controller, &factory)?;
                Some(Controller::Separate(controller))
            }
            (None, None) => None,
        };
        let mut instance = Self {
            connection: None,
            controller,
            processor,
            component,
            handler: ComWrapper::new(ComponentHandler::default()),
            states_loaded: AtomicU32::new(0),
            active: false,
            midi: MidiMapping::default(),
            playback: crate::parameters::playback_values::Playback::default(),
            process_mode: kRealtime as int32,
            event_buses: [false; 2],
            has_sound: true,
            _factory: factory,
        };
        instance.connect();
        Ok(instance)
    }

    fn connect(&mut self) {
        let Some(controller) = &self.controller else {
            return;
        };
        let handler = interface::<_, IComponentHandler>(&self.handler);
        // SAFETY: main thread; `handler` lives until `drop` has withdrawn it.
        unsafe { controller.setComponentHandler(handler) };
        if let Controller::Separate(controller) = controller {
            self.connection = Connection::new(&self.component, controller);
        }
        // A separate controller does not know the component's defaults yet.
        if let Ok(state) = self.component_state() {
            self.show_component_state(&state);
        }
    }

    /// Prepares for processing and returns the buses to process. Call once.
    #[cfg(test)]
    pub fn activate(&mut self, sample_rate: f64, offline: bool) -> Result<Buses, HostError> {
        self.activate_with(sample_rate, offline, false, 0)
    }

    pub fn activate_with(
        &mut self,
        sample_rate: f64,
        offline: bool,
        side_chain: bool,
        outputs: u16,
    ) -> Result<Buses, HostError> {
        self.set_up_buses(side_chain, outputs);
        self.process_mode = if offline { kOffline } else { kRealtime } as int32;
        let mut setup = ProcessSetup {
            processMode: self.process_mode,
            symbolicSampleSize: kSample32 as int32,
            maxSamplesPerBlock: MAX_BLOCK as i32,
            sampleRate: sample_rate,
        };
        // SAFETY: main thread, on an inactive component.
        unsafe {
            if self.processor.canProcessSampleSize(kSample32 as int32) != kResultOk {
                return Err(HostError::Unsupported("32-bit processing"));
            }
            HostError::check(
                "setupProcessing",
                self.processor.setupProcessing(&mut setup),
            )?;
            HostError::check("setActive", self.component.setActive(1))?;
        }
        self.active = true;
        // The buses and the latency are only read from here on, which meets any
        // request that the plugin made so far.
        self.handler.take_restart_flags();
        self.midi.refresh(self.controller());
        self.event_buses = [INPUT, OUTPUT].map(|direction| self.bus_count(EVENT, direction) > 0);
        self.has_sound = self.bus_count(AUDIO, OUTPUT) > 0;
        Ok(Buses {
            inputs: self.bus_layout(INPUT),
            outputs: self.bus_layout(OUTPUT),
        })
    }

    fn auxiliary(&self) -> Option<i32> {
        (0..self.bus_count(AUDIO, INPUT)).find(|&i| {
            self.bus_info(INPUT, i).busType == vst3::Steinberg::Vst::BusTypes_::kAux as int32
        })
    }

    fn output_order(&self) -> Vec<i32> {
        let main = self.main_bus(OUTPUT);
        main.into_iter()
            .chain((0..self.bus_count(AUDIO, OUTPUT)).filter(|&i| Some(i) != main))
            .take(16)
            .collect()
    }

    pub fn output_names(&self) -> Vec<String> {
        self.output_order()
            .into_iter()
            .enumerate()
            .map(|(i, index)| {
                let name = self.bus_info(OUTPUT, index).name;
                let name =
                    String::from_utf16_lossy(name.split(|c| *c == 0).next().unwrap_or_default());
                let text: String = name.chars().filter(|c| !c.is_control()).collect();
                if text.trim().is_empty() {
                    format!("Output {}", i + 1)
                } else {
                    text.trim().to_owned()
                }
            })
            .collect()
    }

    fn set_up_buses(&self, side_chain: bool, mask: u16) {
        let mut inputs = self.wanted_arrangements(INPUT);
        let mut outputs = self.wanted_arrangements(OUTPUT);
        // SAFETY: main thread; the arrays have the stated lengths. The plugin may
        // refuse and still change something, so instead of looking at the result,
        // `activate` reads the layout back.
        unsafe {
            self.processor.setBusArrangements(
                inputs.as_mut_ptr(),
                inputs.len() as i32,
                outputs.as_mut_ptr(),
                outputs.len() as i32,
            );
        }
        let order = self.output_order();
        for direction in [INPUT, OUTPUT] {
            let main = self.main_bus(direction);
            for index in 0..self.bus_count(AUDIO, direction) {
                let aux = side_chain && direction == INPUT && self.auxiliary() == Some(index);
                let extra = direction == OUTPUT
                    && order
                        .iter()
                        .position(|i| *i == index)
                        .is_some_and(|i| mask & (1 << i) != 0);
                self.activate_bus(AUDIO, direction, index, Some(index) == main || aux || extra);
            }
            for index in 0..self.bus_count(EVENT, direction) {
                self.activate_bus(EVENT, direction, index, true);
            }
        }
    }

    /// Stereo for the main bus. The others keep what the plugin proposes, since
    /// it has to accept or refuse all of them together.
    fn wanted_arrangements(&self, direction: BusDirection) -> Vec<SpeakerArrangement> {
        let main = self.main_bus(direction);
        (0..self.bus_count(AUDIO, direction))
            .map(|index| {
                if Some(index) == main {
                    SpeakerArr::kStereo
                } else {
                    self.arrangement(direction, index)
                }
            })
            .collect()
    }

    fn bus_layout(&self, direction: BusDirection) -> BusLayout {
        let channels: Vec<usize> = (0..self.bus_count(AUDIO, direction))
            .map(|index| {
                // The two should agree. If they do not, a spare channel is
                // harmless and a missing one is not.
                let speakers = self.arrangement(direction, index).count_ones() as usize;
                let declared = self.bus_info(direction, index).channelCount;
                speakers.max(declared.clamp(0, MAX_CHANNELS) as usize)
            })
            .collect();
        let main = self.main_bus(direction).map(|index| index as usize);
        BusLayout {
            // The plugin was asked twice and may have changed its mind.
            main: main.filter(|index| *index < channels.len()),
            auxiliary: (direction == INPUT)
                .then(|| self.auxiliary())
                .flatten()
                .map(|i| i as usize)
                .filter(|i| *i < channels.len()),
            channels,
        }
    }

    /// The first main bus, which is not always bus 0. Some instruments have
    /// nothing but a sidechain input, which must not get the track's signal.
    fn main_bus(&self, direction: BusDirection) -> Option<i32> {
        (0..self.bus_count(AUDIO, direction))
            .find(|index| self.bus_info(direction, *index).busType == kMain as int32)
    }

    fn bus_count(&self, media: MediaType, direction: BusDirection) -> i32 {
        // SAFETY: main thread, no pointers.
        let count = unsafe { self.component.getBusCount(media, direction) };
        count.clamp(0, MAX_BUSES)
    }

    fn bus_info(&self, direction: BusDirection, index: i32) -> BusInfo {
        // SAFETY: main thread; all-zero is valid for this plain C struct.
        unsafe {
            let mut info: BusInfo = mem::zeroed();
            self.component
                .getBusInfo(AUDIO, direction, index, &mut info);
            info
        }
    }

    fn arrangement(&self, direction: BusDirection, index: i32) -> SpeakerArrangement {
        let mut arrangement = 0;
        // SAFETY: main thread; the pointer is to a local.
        unsafe {
            self.processor
                .getBusArrangement(direction, index, &mut arrangement)
        };
        arrangement
    }

    fn activate_bus(&self, media: MediaType, direction: BusDirection, index: i32, active: bool) {
        // SAFETY: main thread, no pointers.
        unsafe {
            self.component
                .activateBus(media, direction, index, active.into())
        };
    }

    /// Once active. Any thread, as the next two.
    pub fn takes_notes(&self) -> bool {
        self.event_buses[0]
    }

    pub fn sends_notes(&self) -> bool {
        self.event_buses[1]
    }

    /// Whether it has a note output, but none for sound.
    pub fn only_makes_notes(&self) -> bool {
        self.sends_notes() && !self.has_sound
    }

    /// Delay the plugin adds, in frames. Valid once active.
    pub fn latency(&self) -> u32 {
        // SAFETY: main thread, no pointers.
        unsafe { self.processor.getLatencySamples() }
    }

    pub fn tail(&self) -> u32 {
        // SAFETY: main thread, the processor is active.
        unsafe { self.processor.getTailSamples() }
    }

    pub fn controller(&self) -> Option<&ComPtr<IEditController>> {
        self.controller.as_deref()
    }

    pub fn save_state(&self, class_id: &[u8; 16]) -> Result<Vec<u8>, HostError> {
        if self.handler.edits.has_pending_native() {
            return Err(HostError::PendingParameterEdits);
        }
        let state = State {
            component: &self.component_state()?,
            controller: &self.controller_state(),
        };
        Ok(state.encode(class_id))
    }

    /// How many states have been loaded. Any thread. Parameter values that the
    /// processor reported when the number was lower describe an older state.
    pub fn states_loaded(&self) -> u32 {
        self.states_loaded.load(Ordering::Acquire)
    }

    pub fn load_state(&self, state: &State) -> Result<(), HostError> {
        // Both the older edits and the state describe the same parameters. The
        // plugin may make new edits from here on.
        self.handler.edits.discard();
        let stream = MemoryStream::new(state.component.to_vec());
        // SAFETY: main thread; the stream outlives the call.
        let result = unsafe { self.component.setState(interface(&stream)) };
        HostError::check("setState", result)?;
        self.show_component_state(state.component);
        if let (Some(controller), false) = (&self.controller, state.controller.is_empty()) {
            let stream = MemoryStream::new(state.controller.to_vec());
            // SAFETY: as above. The controller's state is cosmetic, so a refusal
            // is not worth failing for.
            unsafe { controller.setState(interface(&stream)) };
        }
        // Only now: a block that is being processed may still have seen the old
        // values.
        self.states_loaded.fetch_add(1, Ordering::Release);
        Ok(())
    }

    fn component_state(&self) -> Result<Vec<u8>, HostError> {
        let stream = MemoryStream::new(Vec::new());
        // SAFETY: main thread; the stream outlives the call.
        let result = unsafe { self.component.getState(interface(&stream)) };
        HostError::check("getState", result)?;
        Ok(stream.take_bytes())
    }

    /// Empty if the controller has no state of its own.
    fn controller_state(&self) -> Vec<u8> {
        let Some(controller) = &self.controller else {
            return Vec::new();
        };
        let stream = MemoryStream::new(Vec::new());
        // SAFETY: main thread; the stream outlives the call.
        let result = unsafe { controller.getState(interface(&stream)) };
        if result == kResultOk {
            stream.take_bytes()
        } else {
            Vec::new()
        }
    }

    /// Makes the controller show the parameters in the component's state.
    fn show_component_state(&self, state: &[u8]) {
        if let Some(controller) = &self.controller {
            let stream = MemoryStream::new(state.to_vec());
            // SAFETY: main thread; the stream outlives the call. JUCE plugins
            // answer "not implemented", because their halves share the state.
            unsafe { controller.setComponentState(interface(&stream)) };
        }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: main thread, and the processor no longer calls `process`,
        // because this is the last owner of the instance.
        unsafe {
            if self.active {
                self.component.setActive(0);
            }
            if let Some(controller) = &self.controller {
                controller.setComponentHandler(ptr::null_mut());
            }
        }
        // Dropping the fields disconnects and terminates both objects.
    }
}

/// The audio buses of an active plugin.
pub struct Buses {
    pub inputs: BusLayout,
    pub outputs: BusLayout,
}

pub struct BusLayout {
    /// Channels of each bus.
    pub channels: Vec<usize>,
    /// Index of the bus that carries the track's signal.
    pub main: Option<usize>,
    pub auxiliary: Option<usize>,
}

enum Controller {
    /// The component implements both interfaces. Initialising, connecting or
    /// terminating the controller as well would do it twice.
    PartOfComponent(ComPtr<IEditController>),
    Separate(Initialized<IEditController>),
}

impl Deref for Controller {
    type Target = ComPtr<IEditController>;

    fn deref(&self) -> &Self::Target {
        match self {
            Controller::PartOfComponent(controller) => controller,
            Controller::Separate(controller) => controller,
        }
    }
}

/// An initialised object. Dropping it terminates it.
struct Initialized<I: Interface + Inherits<IPluginBase>>(ComPtr<I>);

impl<I: Interface + Inherits<IPluginBase>> Initialized<I> {
    fn new(object: ComPtr<I>, factory: &Factory) -> Result<Self, HostError> {
        // SAFETY: main thread, on a new object. The factory outlives it, and
        // with it the host context. An object that fails to initialise must be
        // released without `terminate`, which the early return does.
        HostError::check("initialize", unsafe {
            object.initialize(factory.host_context())
        })?;
        Ok(Self(object))
    }
}

impl<I: Interface + Inherits<IPluginBase>> Deref for Initialized<I> {
    type Target = ComPtr<I>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<I: Interface + Inherits<IPluginBase>> Drop for Initialized<I> {
    fn drop(&mut self) {
        // SAFETY: main thread; `initialize` succeeded, and this runs once.
        unsafe { self.0.terminate() };
    }
}

/// Lets a component and its separate controller send each other messages.
struct Connection {
    component: ComPtr<IConnectionPoint>,
    controller: ComPtr<IConnectionPoint>,
}

impl Connection {
    /// Returns `None` if the plugin does not use messages.
    fn new(
        component: &ComPtr<IComponent>,
        controller: &ComPtr<IEditController>,
    ) -> Option<Connection> {
        let component = component.cast::<IConnectionPoint>()?;
        let controller = controller.cast::<IConnectionPoint>()?;
        // SAFETY: main thread; both objects live until `drop` disconnects them.
        unsafe {
            component.connect(controller.as_ptr());
            controller.connect(component.as_ptr());
        }
        Some(Self {
            component,
            controller,
        })
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // SAFETY: main thread; undoes `new`.
        unsafe {
            self.component.disconnect(self.controller.as_ptr());
            self.controller.disconnect(self.component.as_ptr());
        }
    }
}

fn controller_class(component: &ComPtr<IComponent>) -> Option<[u8; 16]> {
    let mut id: TUID = [0; 16];
    // SAFETY: main thread; the pointer is to a local.
    let result = unsafe { component.getControllerClassId(&mut id) };
    (result == kResultOk && id != [0; 16]).then(|| id.map(|c| c as u8))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vst3::test_plugin::{Bus, COMPONENT_ID, TestPlugin};

    const SAMPLE_RATE: f64 = 48_000.0;

    fn bus(channels: usize, main: bool) -> Bus {
        Bus { channels, main }
    }

    #[test]
    fn runs_the_whole_lifecycle_in_order() {
        let plugin = TestPlugin::new(&[bus(2, true)], &[bus(2, true)]);
        let mut instance = Instance::new(plugin.factory(), &COMPONENT_ID).unwrap();
        instance.activate(SAMPLE_RATE, false).unwrap();
        drop(instance);
        assert_eq!(
            plugin.script().calls,
            [
                "component.initialize",
                "controller.initialize",
                "handler set",
                "component.connect",
                "controller.connect",
                "controller.setComponentState",
                "setupProcessing",
                "activate",
                "deactivate",
                "handler withdrawn",
                "component.disconnect",
                "controller.disconnect",
                "controller.terminate",
                "component.terminate",
            ]
        );
    }

    #[test]
    fn a_failed_load_undoes_what_succeeded() {
        for (failing_call, undone) in [
            ("component.initialize", &[][..]),
            ("controller.initialize", &["component.terminate"]),
            (
                "activate",
                &[
                    "handler withdrawn",
                    "component.disconnect",
                    "controller.disconnect",
                    "controller.terminate",
                    "component.terminate",
                ],
            ),
        ] {
            let plugin = TestPlugin::new(&[], &[bus(2, true)]);
            plugin.script().failing_call = Some(failing_call);
            let result = Instance::new(plugin.factory(), &COMPONENT_ID)
                .and_then(|mut instance| instance.activate(SAMPLE_RATE, false));
            assert!(matches!(result, Err(HostError::Call { .. })));

            let calls = &plugin.script().calls;
            let failed_at = calls.iter().position(|c| *c == failing_call).unwrap();
            assert_eq!(calls[failed_at + 1..], *undone, "{failing_call}");
        }
    }

    #[test]
    fn unknown_classes_are_an_error() {
        let plugin = TestPlugin::default();
        assert!(Instance::new(plugin.factory(), &[9; 16]).is_err());
    }

    #[test]
    fn side_chain_activates_the_first_auxiliary_only_on_request() {
        for connected in [false, true] {
            let plugin = TestPlugin::new(
                &[bus(1, false), bus(2, true), bus(2, false)],
                &[bus(2, true)],
            );
            let mut instance = Instance::new(plugin.factory(), &COMPONENT_ID).unwrap();
            let buses = instance
                .activate_with(SAMPLE_RATE, false, connected, 0)
                .unwrap();
            assert_eq!(buses.inputs.auxiliary, Some(0));
            let log = plugin.script();
            assert_eq!(log.active.contains(&(INPUT, 0)), connected);
            assert!(log.active.contains(&(INPUT, 1)));
            assert!(!log.active.contains(&(INPUT, 2)));
        }
    }

    #[test]
    fn connected_outputs_are_numbered_from_the_main_bus() {
        let plugin = TestPlugin::new(&[], &[bus(1, false), bus(2, true), bus(2, false)]);
        let mut instance = Instance::new(plugin.factory(), &COMPONENT_ID).unwrap();
        instance
            .activate_with(SAMPLE_RATE, false, false, 4)
            .unwrap();
        assert_eq!(instance.output_names().len(), 3);
        let log = plugin.script();
        assert!(!log.active.contains(&(OUTPUT, 0)));
        assert!(log.active.contains(&(OUTPUT, 1)));
        assert!(log.active.contains(&(OUTPUT, 2)));
    }

    #[test]
    fn finds_the_main_bus_wherever_it_is() {
        let plugin = TestPlugin::new(&[bus(2, false)], &[bus(1, false), bus(6, true)]);
        let mut instance = Instance::new(plugin.factory(), &COMPONENT_ID).unwrap();
        let buses = instance.activate(SAMPLE_RATE, false).unwrap();
        assert_eq!(buses.inputs.main, None);
        assert_eq!(buses.outputs.main, Some(1));
        assert_eq!(buses.outputs.channels, [1, 6]);
    }

    #[test]
    fn nonsensical_bus_counts_are_limited() {
        let plugin = TestPlugin::new(&[], &[bus(100, true); 1000]);
        let mut instance = Instance::new(plugin.factory(), &COMPONENT_ID).unwrap();
        let buses = instance.activate(SAMPLE_RATE, false).unwrap();
        assert_eq!(
            buses.outputs.channels,
            [MAX_CHANNELS as usize; MAX_BUSES as usize]
        );
    }

    #[test]
    fn loading_a_state_reaches_both_halves() {
        let plugin = TestPlugin::new(&[], &[]);
        let instance = Instance::new(plugin.factory(), &COMPONENT_ID).unwrap();
        let saved = instance.save_state(&COMPONENT_ID).unwrap();
        let state = State::decode(&saved, &COMPONENT_ID).unwrap();
        assert_eq!((state.component, state.controller), (&b"abc"[..], &b""[..]));

        plugin.script().calls.clear();
        instance.load_state(&state).unwrap();
        // The controller saved nothing, so it is not bothered with that.
        assert_eq!(
            plugin.script().calls,
            ["component.setState", "controller.setComponentState"]
        );
    }
}
