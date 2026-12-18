//! Receive parameter edits and restart requests from a VST3 plugin.

use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering};

use vst3::Class;
use vst3::Steinberg::Vst::RestartFlags_::kParamValuesChanged;
use vst3::Steinberg::Vst::{
    IComponentHandler, IComponentHandler2, IComponentHandler2Trait, IComponentHandlerTrait,
    ParamID, ParamValue,
};
use vst3::Steinberg::{FIDString, TBool, int32, kNotImplemented, kResultOk, tresult};

use crate::parameters::edits::PendingEdits;
use crate::parameters::gestures::{EditQueue, ParameterEdit};
use crate::parameters::normalized;

/// Receives what the plugin's controller and editor have to say.
///
/// The methods only take notes, which `Plugin::idle` acts on later. Calling
/// back into the plugin from here would re-enter it.
#[derive(Default)]
pub struct ComponentHandler {
    pub edits: PendingEdits,
    pub gestures: EditQueue,
    setting: AtomicU64,
    restart_flags: AtomicI32,
    changes: AtomicU32,
}

impl ComponentHandler {
    /// The `RestartFlags` collected since the last call.
    pub fn take_restart_flags(&self) -> i32 {
        self.restart_flags.swap(0, Ordering::Relaxed)
    }

    /// Counts every sign that the plugin's settings have changed.
    pub fn changes(&self) -> u32 {
        self.changes.load(Ordering::Relaxed)
    }

    /// Some controllers call the handler back from setParamNormalized.
    /// Only the main thread calls this, but echoes can come from another.
    pub fn setting<T>(&self, id: u32, set: impl FnOnce() -> T) -> T {
        self.setting.store(u64::from(id) + 1, Ordering::Release);
        let result = set();
        self.setting.store(0, Ordering::Release);
        result
    }

    fn echo(&self, id: u32) -> bool {
        self.setting.load(Ordering::Acquire) == u64::from(id) + 1
    }

    pub fn count_change(&self) {
        self.changes.fetch_add(1, Ordering::Relaxed);
    }
}

impl Class for ComponentHandler {
    type Interfaces = (IComponentHandler, IComponentHandler2);
}

impl IComponentHandlerTrait for ComponentHandler {
    unsafe fn beginEdit(&self, id: ParamID) -> tresult {
        if !self.echo(id) {
            self.gestures.record(ParameterEdit::Touched(id));
        }
        kResultOk
    }

    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        if !self.echo(id)
            && let Some(value) = normalized(value)
        {
            self.gestures.record(ParameterEdit::Moved(id, value));
            self.count_change();
        }
        kResultOk
    }

    unsafe fn endEdit(&self, id: ParamID) -> tresult {
        if !self.echo(id) {
            self.gestures.record(ParameterEdit::Released(id));
        }
        kResultOk
    }

    unsafe fn restartComponent(&self, flags: int32) -> tresult {
        self.restart_flags.fetch_or(flags, Ordering::Relaxed);
        if flags & kParamValuesChanged != 0 && self.setting.load(Ordering::Acquire) == 0 {
            self.count_change();
        }
        kResultOk
    }
}

impl IComponentHandler2Trait for ComponentHandler {
    /// Some plugins report changes that are not parameters only here.
    unsafe fn setDirty(&self, state: TBool) -> tresult {
        if state != 0 && self.setting.load(Ordering::Acquire) == 0 {
            self.count_change();
        }
        kResultOk
    }

    unsafe fn requestOpenEditor(&self, _name: FIDString) -> tresult {
        kNotImplemented
    }

    unsafe fn startGroupEdit(&self) -> tresult {
        kResultOk
    }

    unsafe fn finishGroupEdit(&self) -> tresult {
        kResultOk
    }
}
