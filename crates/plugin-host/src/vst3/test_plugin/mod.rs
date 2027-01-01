//! A VST3 plugin for tests. It keeps a log of the calls it receives.

use std::ffi::c_void;
use std::sync::{Arc, Mutex, MutexGuard};
use std::{mem, ptr};

use vst3::Steinberg::Vst::BusDirections_::kInput;
use vst3::Steinberg::Vst::BusTypes_::{kAux, kMain};
use vst3::Steinberg::Vst::MediaTypes_::kAudio;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper, Interface};

use crate::vst3::factory::Factory;

mod parameters;

pub const COMPONENT_ID: [u8; 16] = [1; 16];
const CONTROLLER_ID: [u8; 16] = [2; 16];

/// Added to the id of each parameter that the component reports back.
pub const ECHO: ParamID = 1000;
/// A knob that tests can ask the component to save.
pub const LEVEL: ParamID = 1001;

#[derive(Clone, Copy)]
pub struct Bus {
    pub channels: usize,
    pub main: bool,
}

/// How the plugin behaves and what it has seen.
#[derive(Default)]
pub struct Script {
    pub inputs: Vec<Bus>,
    pub active: Vec<(BusDirection, int32)>,
    pub outputs: Vec<Bus>,
    /// How many inputs and outputs it has for events.
    pub event_buses: [int32; 2],
    /// The call that returns an error.
    pub failing_call: Option<&'static str>,
    pub component_level: Option<ParamValue>,
    pub calls: Vec<&'static str>,
    /// Of the last block: the first sample of every input channel, the number of
    /// notes, and the parameter changes.
    pub seen_inputs: Vec<f32>,
    pub seen_notes: i32,
    pub seen_points: Vec<(ParamID, i32, ParamValue)>,
    pub seen_edits: Vec<(ParamID, ParamValue)>,
}

#[derive(Clone, Default)]
pub struct TestPlugin(Arc<Mutex<Script>>);

impl TestPlugin {
    pub fn new(inputs: &[Bus], outputs: &[Bus]) -> Self {
        Self(Arc::new(Mutex::new(Script {
            inputs: inputs.to_vec(),
            outputs: outputs.to_vec(),
            // Enough for `process` to work without allocating.
            seen_inputs: Vec::with_capacity(64),
            seen_edits: Vec::with_capacity(4096),
            seen_points: Vec::with_capacity(4096),
            ..Script::default()
        })))
    }

    pub fn script(&self) -> MutexGuard<'_, Script> {
        // A failed assertion may have held the guard. Let teardown finish
        // without a second panic across the plugin's C interface.
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn factory(&self) -> Factory {
        let factory = ComWrapper::new(TestFactory(self.clone()));
        Factory::new(factory.to_com_ptr().unwrap())
    }

    fn call(&self, name: &'static str) -> tresult {
        let mut script = self.script();
        script.calls.push(name);
        if script.failing_call == Some(name) {
            kResultFalse
        } else {
            kResultOk
        }
    }

    fn bus(&self, direction: BusDirection, index: int32) -> Bus {
        let script = self.script();
        if direction == kInput as BusDirection {
            script.inputs[index as usize]
        } else {
            script.outputs[index as usize]
        }
    }
}

struct TestFactory(TestPlugin);

impl Class for TestFactory {
    type Interfaces = (IPluginFactory,);
}

impl IPluginFactoryTrait for TestFactory {
    unsafe fn getFactoryInfo(&self, _info: *mut PFactoryInfo) -> tresult {
        kNotImplemented
    }

    unsafe fn countClasses(&self) -> int32 {
        0
    }

    unsafe fn getClassInfo(&self, _index: int32, _info: *mut PClassInfo) -> tresult {
        kNotImplemented
    }

    unsafe fn createInstance(
        &self,
        class_id: FIDString,
        _interface_id: FIDString,
        object: *mut *mut c_void,
    ) -> tresult {
        // SAFETY: the host passes 16 bytes and a valid pointer.
        unsafe {
            *object = match *class_id.cast::<[u8; 16]>() {
                COMPONENT_ID => {
                    into_raw(ComWrapper::new(Component(self.0.clone())).to_com_ptr::<IComponent>())
                }
                CONTROLLER_ID => into_raw(
                    ComWrapper::new(Controller(self.0.clone())).to_com_ptr::<IEditController>(),
                ),
                _ => return kInvalidArgument,
            };
        }
        kResultOk
    }
}

fn into_raw<I: Interface>(object: Option<ComPtr<I>>) -> *mut c_void {
    object.unwrap().into_raw().cast()
}

struct Component(TestPlugin);

impl Class for Component {
    type Interfaces = (IComponent, IAudioProcessor, IConnectionPoint);
}

impl IPluginBaseTrait for Component {
    unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult {
        self.0.call("component.initialize")
    }

    unsafe fn terminate(&self) -> tresult {
        self.0.call("component.terminate")
    }
}

impl IComponentTrait for Component {
    unsafe fn getControllerClassId(&self, id: *mut TUID) -> tresult {
        // SAFETY: the host passes a valid pointer.
        unsafe { *id = CONTROLLER_ID.map(|b| b as i8) };
        kResultOk
    }

    unsafe fn setIoMode(&self, _mode: IoMode) -> tresult {
        kNotImplemented
    }

    unsafe fn getBusCount(&self, media: MediaType, direction: BusDirection) -> int32 {
        let script = self.0.script();
        if media != kAudio as MediaType {
            script.event_buses[usize::from(direction != kInput as BusDirection)]
        } else if direction == kInput as BusDirection {
            script.inputs.len() as int32
        } else {
            script.outputs.len() as int32
        }
    }

    unsafe fn getBusInfo(
        &self,
        _media: MediaType,
        direction: BusDirection,
        index: int32,
        info: *mut BusInfo,
    ) -> tresult {
        let bus = self.0.bus(direction, index);
        // SAFETY: the host passes a valid pointer.
        unsafe {
            (*info).channelCount = bus.channels as int32;
            (*info).busType = if bus.main { kMain } else { kAux } as BusType;
        }
        kResultOk
    }

    unsafe fn getRoutingInfo(&self, _in: *mut RoutingInfo, _out: *mut RoutingInfo) -> tresult {
        kNotImplemented
    }

    unsafe fn activateBus(
        &self,
        media: MediaType,
        direction: BusDirection,
        index: int32,
        state: TBool,
    ) -> tresult {
        if media == kAudio as MediaType && state != 0 {
            self.0.script().active.push((direction, index));
        }
        kResultOk
    }

    unsafe fn setActive(&self, state: TBool) -> tresult {
        self.0
            .call(if state != 0 { "activate" } else { "deactivate" })
    }

    unsafe fn setState(&self, _state: *mut IBStream) -> tresult {
        self.0.call("component.setState")
    }

    unsafe fn getState(&self, state: *mut IBStream) -> tresult {
        let level = self.0.script().component_level.map(ParamValue::to_le_bytes);
        let bytes = level.as_ref().map_or(&b"abc"[..], |bytes| bytes.as_slice());
        // SAFETY: the host passes a valid stream.
        unsafe {
            let stream = ComRef::from_raw(state).unwrap();
            stream.write(
                bytes.as_ptr().cast_mut().cast(),
                bytes.len() as int32,
                ptr::null_mut(),
            )
        }
    }
}

impl IAudioProcessorTrait for Component {
    /// Insists on its own layout.
    unsafe fn setBusArrangements(
        &self,
        _inputs: *mut SpeakerArrangement,
        _input_count: int32,
        _outputs: *mut SpeakerArrangement,
        _output_count: int32,
    ) -> tresult {
        kResultFalse
    }

    unsafe fn getBusArrangement(
        &self,
        direction: BusDirection,
        index: int32,
        arrangement: *mut SpeakerArrangement,
    ) -> tresult {
        let channels = self.0.bus(direction, index).channels;
        // SAFETY: the host passes a valid pointer.
        unsafe {
            *arrangement = 1u64
                .checked_shl(channels as u32)
                .unwrap_or(0)
                .wrapping_sub(1)
        };
        kResultOk
    }

    unsafe fn canProcessSampleSize(&self, _size: int32) -> tresult {
        kResultOk
    }

    unsafe fn getLatencySamples(&self) -> uint32 {
        0
    }

    unsafe fn setupProcessing(&self, _setup: *mut ProcessSetup) -> tresult {
        self.0.call("setupProcessing")
    }

    unsafe fn setProcessing(&self, state: TBool) -> tresult {
        let on = state != 0;
        self.0.call(if on { "start" } else { "stop" })
    }

    /// Fills output channel `n` with `n + 1` and echoes notes and parameter
    /// changes.
    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        let mut script = self.0.script();
        script.seen_inputs.clear();
        script.seen_edits.clear();
        script.seen_points.clear();
        // SAFETY: the host passes valid data.
        unsafe {
            let data = &*data;
            for bus in 0..data.numInputs as usize {
                let bus = &*data.inputs.add(bus);
                for channel in 0..bus.numChannels as usize {
                    let first = **bus.__field0.channelBuffers32.add(channel);
                    script.seen_inputs.push(first);
                }
            }
            for bus in 0..data.numOutputs as usize {
                let bus = &*data.outputs.add(bus);
                for channel in 0..bus.numChannels as usize {
                    let samples = *bus.__field0.channelBuffers32.add(channel);
                    for frame in 0..data.numSamples as usize {
                        *samples.add(frame) = (channel + 1) as f32;
                    }
                }
            }
            let notes = ComRef::from_raw(data.inputEvents).unwrap();
            script.seen_notes = notes.getEventCount();
            let echoed_notes = ComRef::from_raw(data.outputEvents).unwrap();
            for index in 0..script.seen_notes {
                let mut event = mem::zeroed();
                notes.getEvent(index, &mut event);
                echoed_notes.addEvent(&mut event);
            }

            let changes = ComRef::from_raw(data.inputParameterChanges).unwrap();
            let echo = ComRef::from_raw(data.outputParameterChanges).unwrap();
            for index in 0..changes.getParameterCount() {
                let queue = ComRef::from_raw(changes.getParameterData(index)).unwrap();
                let (mut offset, mut value) = (0, 0.0);
                let id = queue.getParameterId();
                for i in 0..queue.getPointCount() {
                    queue.getPoint(i, &mut offset, &mut value);
                    script.seen_points.push((id, offset, value));
                }
                script.seen_edits.push((id, value));
                let queue = echo.addParameterData(&id.wrapping_add(ECHO), &mut offset);
                let Some(queue) = ComRef::from_raw(queue) else {
                    continue;
                };
                for offset in 0..data.numSamples {
                    queue.addPoint(offset, value, ptr::null_mut());
                }
            }
        }
        if script.failing_call == Some("process") {
            kResultFalse
        } else {
            if script.component_level.is_some()
                && let Some(&(_, value)) = script.seen_edits.iter().find(|&&(id, _)| id == LEVEL)
            {
                script.component_level = Some(value);
            }
            kResultOk
        }
    }

    unsafe fn getTailSamples(&self) -> uint32 {
        0
    }
}

impl IConnectionPointTrait for Component {
    unsafe fn connect(&self, _other: *mut IConnectionPoint) -> tresult {
        self.0.call("component.connect")
    }

    unsafe fn disconnect(&self, _other: *mut IConnectionPoint) -> tresult {
        self.0.call("component.disconnect")
    }

    unsafe fn notify(&self, _message: *mut IMessage) -> tresult {
        kNotImplemented
    }
}

struct Controller(TestPlugin);

impl Class for Controller {
    type Interfaces = (IEditController, IConnectionPoint, IMidiMapping, IUnitInfo);
}

/// The plug-in itself and a filter in it.
impl IUnitInfoTrait for Controller {
    unsafe fn getUnitCount(&self) -> int32 {
        2
    }

    unsafe fn getUnitInfo(&self, index: int32, info: *mut UnitInfo) -> tresult {
        // SAFETY: the host passes a valid pointer.
        let info = unsafe { &mut *info };
        info.id = index;
        parameters::text(&mut info.name, ["Root", "Filter"][index as usize]);
        kResultOk
    }

    unsafe fn getProgramListCount(&self) -> int32 {
        0
    }

    unsafe fn getProgramListInfo(&self, _: int32, _: *mut ProgramListInfo) -> tresult {
        kNotImplemented
    }

    unsafe fn getProgramName(&self, _: ProgramListID, _: int32, _: *mut String128) -> tresult {
        kNotImplemented
    }

    unsafe fn getProgramInfo(
        &self,
        _: ProgramListID,
        _: int32,
        _: vst3::Steinberg::Vst::CString,
        _: *mut String128,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn hasProgramPitchNames(&self, _: ProgramListID, _: int32) -> tresult {
        kNotImplemented
    }

    unsafe fn getProgramPitchName(
        &self,
        _: ProgramListID,
        _: int32,
        _: int16,
        _: *mut String128,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn getSelectedUnit(&self) -> UnitID {
        0
    }

    unsafe fn selectUnit(&self, _: UnitID) -> tresult {
        kNotImplemented
    }

    unsafe fn getUnitByBus(
        &self,
        _: MediaType,
        _: BusDirection,
        _: int32,
        _: int32,
        _: *mut UnitID,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn setUnitProgramData(&self, _: int32, _: int32, _: *mut IBStream) -> tresult {
        kNotImplemented
    }
}

impl IMidiMappingTrait for Controller {
    unsafe fn getMidiControllerAssignment(
        &self,
        bus: i32,
        channel: i16,
        number: CtrlNumber,
        id: *mut ParamID,
    ) -> tresult {
        if (bus, channel) != (0, 0) || !matches!(number, 64 | 128 | 129) {
            return kResultFalse;
        }
        // SAFETY: the host passes a valid pointer.
        unsafe { *id = number as u32 };
        kResultOk
    }
}

impl IPluginBaseTrait for Controller {
    unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult {
        self.0.call("controller.initialize")
    }

    unsafe fn terminate(&self) -> tresult {
        self.0.call("controller.terminate")
    }
}

impl IEditControllerTrait for Controller {
    unsafe fn setComponentState(&self, _state: *mut IBStream) -> tresult {
        self.0.call("controller.setComponentState")
    }

    unsafe fn setState(&self, _state: *mut IBStream) -> tresult {
        self.0.call("controller.setState")
    }

    unsafe fn getState(&self, _state: *mut IBStream) -> tresult {
        kNotImplemented
    }

    unsafe fn getParameterCount(&self) -> int32 {
        6
    }

    unsafe fn getParameterInfo(&self, index: int32, info: *mut ParameterInfo) -> tresult {
        // SAFETY: the host supplies a zeroed parameter description.
        parameters::describe(unsafe { &mut *info }, index, false);
        kResultOk
    }

    unsafe fn getParamStringByValue(
        &self,
        _id: ParamID,
        _value: ParamValue,
        _string: *mut String128,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn getParamValueByString(
        &self,
        _id: ParamID,
        _string: *mut TChar,
        _value: *mut ParamValue,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn normalizedParamToPlain(&self, _id: ParamID, value: ParamValue) -> ParamValue {
        value
    }

    unsafe fn plainParamToNormalized(&self, _id: ParamID, value: ParamValue) -> ParamValue {
        value
    }

    unsafe fn getParamNormalized(&self, _id: ParamID) -> ParamValue {
        0.0
    }

    unsafe fn setParamNormalized(&self, _id: ParamID, _value: ParamValue) -> tresult {
        kResultOk
    }

    unsafe fn setComponentHandler(&self, handler: *mut IComponentHandler) -> tresult {
        self.0.call(if handler.is_null() {
            "handler withdrawn"
        } else {
            "handler set"
        })
    }

    unsafe fn createView(&self, _name: FIDString) -> *mut IPlugView {
        ptr::null_mut()
    }
}

impl IConnectionPointTrait for Controller {
    unsafe fn connect(&self, _other: *mut IConnectionPoint) -> tresult {
        self.0.call("controller.connect")
    }

    unsafe fn disconnect(&self, _other: *mut IConnectionPoint) -> tresult {
        self.0.call("controller.disconnect")
    }

    unsafe fn notify(&self, _message: *mut IMessage) -> tresult {
        kNotImplemented
    }
}
