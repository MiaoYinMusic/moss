//! Extensions must be instantiated asynchronously. Keep servicing the child
//! run loop (including its heartbeat) while macOS starts the extension.

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicI32, AtomicPtr, Ordering};
use std::time::{Duration, Instant};

use objc2_audio_toolbox::*;
use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};

use super::registry;
use crate::HostError;

// Clang's global block ABI. No captures, copies or destructors. Each child
// loads exactly one instance and requests at most one view at a time.
#[repr(C)]
struct Descriptor {
    reserved: usize,
    size: usize,
}

#[repr(C)]
pub(super) struct GlobalBlock<F> {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: F,
    descriptor: &'static Descriptor,
}

// SAFETY: immutable global blocks contain only function and static pointers.
unsafe impl<F: Sync> Sync for GlobalBlock<F> {}

unsafe extern "C" {
    static _NSConcreteGlobalBlock: u8;
}

impl<F> GlobalBlock<F> {
    pub(super) const fn new(invoke: F) -> Self {
        Self {
            isa: (&raw const _NSConcreteGlobalBlock).cast(),
            flags: 1 << 28,
            reserved: 0,
            invoke,
            descriptor: &Descriptor {
                reserved: 0,
                size: size_of::<Self>(),
            },
        }
    }
}

pub(super) fn wait(ready: impl Fn() -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(15);
    while !ready() {
        if Instant::now() >= until {
            return false;
        }
        // SAFETY: a system constant. Server::busy prevents a second request.
        CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 0.01, true);
    }
    true
}

static INSTANCE: AtomicPtr<OpaqueAudioComponentInstance> = AtomicPtr::new(ptr::null_mut());
static RESULT: AtomicI32 = AtomicI32::new(i32::MIN);

extern "C" fn completed(_: *const c_void, unit: AudioUnit, status: i32) {
    INSTANCE.store(unit, Ordering::Relaxed);
    RESULT.store(status, Ordering::Release);
}

pub(super) fn create(info: &crate::PluginInfo) -> Result<(AudioUnit, bool), HostError> {
    let (component, desc) = if info.path.is_absolute() {
        registry::bundle_units(&info.path)?
            .into_iter()
            .find(|u| u.info.id == info.id)
            .ok_or_else(|| HostError::Load("Check the Audio Unit codes.".into()))?
            .register()?
    } else {
        registry::find(info.id.class)?
    };
    let flags = AudioComponentFlags::from_bits_retain(desc.componentFlags);
    let v3 = flags.contains(AudioComponentFlags::IsV3AudioUnit);
    let mut unit = ptr::null_mut();
    if v3 || flags.contains(AudioComponentFlags::RequiresAsyncInstantiation) {
        static CALLBACK: GlobalBlock<extern "C" fn(*const c_void, AudioUnit, i32)> =
            GlobalBlock::new(completed);
        let options = if v3 {
            AudioComponentInstantiationOptions::LoadOutOfProcess
        } else {
            AudioComponentInstantiationOptions::empty()
        };
        // SAFETY: CALLBACK is a global block with the exact completion ABI.
        unsafe { AudioComponentInstantiate(component, options, &*ptr::from_ref(&CALLBACK).cast()) };
        if !wait(|| RESULT.load(Ordering::Acquire) != i32::MIN) {
            return Err(HostError::Load(
                "The Audio Unit did not start in time. Try again.".into(),
            ));
        }
        HostError::check("AudioComponentInstantiate", RESULT.load(Ordering::Acquire))?;
        unit = INSTANCE.load(Ordering::Relaxed);
    } else {
        // SAFETY: registry::find verified all three codes. The output is writable.
        HostError::check("AudioComponentInstanceNew", unsafe {
            AudioComponentInstanceNew(component, NonNull::from(&mut unit))
        })?;
    }
    if unit.is_null() {
        return Err(HostError::Load(
            "The Audio Unit could not start. Try again.".into(),
        ));
    }
    Ok((unit, v3))
}
