use std::sync::atomic::{AtomicI32, Ordering};

use vst3::Class;
use vst3::Steinberg::Vst::{IComponentHandler, IComponentHandlerTrait, ParamID, ParamValue};
use vst3::Steinberg::{int32, kResultOk, tresult};

use crate::edits::PendingEdits;

/// Receives what the plugin's controller and editor have to say.
///
/// The methods only take notes, which `Plugin::idle` acts on later. Calling
/// back into the plugin from here would re-enter it.
#[derive(Default)]
pub struct ComponentHandler {
    pub edits: PendingEdits,
    restart_flags: AtomicI32,
}

impl ComponentHandler {
    /// The `RestartFlags` collected since the last call.
    pub fn take_restart_flags(&self) -> i32 {
        self.restart_flags.swap(0, Ordering::Relaxed)
    }
}

impl Class for ComponentHandler {
    type Interfaces = (IComponentHandler,);
}

impl IComponentHandlerTrait for ComponentHandler {
    unsafe fn beginEdit(&self, _id: ParamID) -> tresult {
        kResultOk
    }

    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        self.edits.record(id, value);
        kResultOk
    }

    unsafe fn endEdit(&self, _id: ParamID) -> tresult {
        kResultOk
    }

    unsafe fn restartComponent(&self, flags: int32) -> tresult {
        self.restart_flags.fetch_or(flags, Ordering::Relaxed);
        kResultOk
    }
}
