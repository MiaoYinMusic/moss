//! The generated bindings omit AudioUnitEvent because of its C union.
//! Its property and parameter arms share the same layout.
use objc2_audio_toolbox::{AudioUnitEventType as Kind, *};
use objc2_core_foundation::{CFRunLoop, CFString, kCFRunLoopCommonModes};
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use super::parameters::Ranges;
use crate::parameters::gestures::{EditQueue, ParameterEdit, TimedEdit};

#[repr(C)]
struct Event {
    kind: Kind,
    unit: AudioUnit,
    id: u32,
    scope: u32,
    element: u32,
}

type Notify = unsafe extern "C" fn(*mut c_void, *mut c_void, *const Event, u64, f32);
unsafe extern "C" {
    fn AUEventListenerCreate(
        callback: Notify,
        data: *mut c_void,
        run_loop: *const CFRunLoop,
        mode: Option<&CFString>,
        interval: f32,
        granularity: f32,
        out: *mut AUEventListenerRef,
    ) -> i32;
    fn AUEventListenerAddEventType(
        listener: AUEventListenerRef,
        object: *mut c_void,
        event: *const Event,
    ) -> i32;
}

#[derive(Default)]
pub(super) struct Changes {
    pub revision: AtomicBool,
    pub timing: AtomicBool,
    pub dirty: AtomicU32,
    pub edits: EditQueue,
}

struct Context {
    ranges: Ranges,
    changes: std::sync::Arc<Changes>,
}

unsafe extern "C" fn notify(
    data: *mut c_void,
    _: *mut c_void,
    event: *const Event,
    time: u64,
    value: f32,
) {
    // SAFETY: the listener owns the stable context until disposal and the
    // event is borrowed for this call only.
    let (ctx, event) = unsafe { (&*data.cast::<Context>(), &*event) };
    let changes = &ctx.changes;
    let id = event.id;
    if event.kind == Kind::PropertyChange {
        if id == kAudioUnitProperty_Latency || id == kAudioUnitProperty_TailTime {
            changes.timing.store(true, Relaxed);
        } else {
            changes.dirty.fetch_add(1, Relaxed);
            changes.revision.store(true, Relaxed);
        }
        return;
    }
    let Some(range) = ctx.ranges.get(&id) else {
        return;
    };
    let edit = match event.kind {
        Kind::BeginParameterChangeGesture => ParameterEdit::Touched(id),
        Kind::EndParameterChangeGesture => ParameterEdit::Released(id),
        Kind::ParameterValueChange if value.is_finite() => {
            changes.dirty.fetch_add(1, Relaxed);
            ParameterEdit::Moved(id, range.normalized(value))
        }
        _ => return,
    };
    if time == 0 {
        changes.edits.record(edit);
    } else {
        changes.edits.push(TimedEdit {
            host_nanos: crate::parameters::gestures::nanos_of(time),
            edit,
        });
    }
}

pub(super) struct Listener {
    raw: AUEventListenerRef,
    _context: Box<Context>,
}

impl Listener {
    pub fn new(unit: AudioUnit, ranges: Ranges, changes: std::sync::Arc<Changes>) -> Self {
        let mut raw = ptr::null_mut();
        let run_loop = CFRunLoop::main().expect("the child has a main run loop");
        let context = Box::new(Context { ranges, changes });
        let data = ptr::from_ref(&*context).cast_mut().cast();
        // SAFETY: use the current main run loop and keep the callback data boxed.
        let status = unsafe {
            AUEventListenerCreate(
                notify,
                data,
                &*run_loop,
                kCFRunLoopCommonModes,
                0.01,
                0.01,
                &mut raw,
            )
        };
        if status == 0 && !raw.is_null() {
            let watch = |kind, id| {
                let event = Event {
                    kind,
                    unit,
                    id,
                    scope: 0,
                    element: 0,
                };
                // SAFETY: the listener copies each event description.
                unsafe { AUEventListenerAddEventType(raw, data, &event) };
            };
            for &id in context.ranges.keys() {
                for kind in [
                    Kind::ParameterValueChange,
                    Kind::BeginParameterChangeGesture,
                    Kind::EndParameterChangeGesture,
                ] {
                    watch(kind, id)
                }
            }
            for id in [
                kAudioUnitProperty_Latency,
                kAudioUnitProperty_TailTime,
                kAudioUnitProperty_ParameterList,
                kAudioUnitProperty_ParameterInfo,
                kAudioUnitProperty_PresentPreset,
                kAudioUnitProperty_ClassInfo,
            ] {
                watch(Kind::PropertyChange, id)
            }
        }
        Self {
            raw,
            _context: context,
        }
    }

    pub fn set(&self, unit: AudioUnit, id: u32, value: f32) -> Result<(), String> {
        let mut parameter = AudioUnitParameter {
            mAudioUnit: unit,
            mParameterID: id,
            mScope: 0,
            mElement: 0,
        };
        // SAFETY: exclude this listener from the notification to avoid feedback.
        let status = unsafe {
            AUParameterSet(
                self.raw,
                ptr::from_ref(&*self._context).cast_mut().cast(),
                NonNull::from(&mut parameter),
                value,
                0,
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err(format!(
                "The Audio Unit refused the value ({status}). Choose another value."
            ))
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: disposal on the delivery thread precedes dropping the context and unit.
            unsafe { AUListenerDispose(self.raw) };
        }
    }
}
