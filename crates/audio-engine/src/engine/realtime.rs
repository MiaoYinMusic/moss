//! Guards held for the duration of an audio callback.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

thread_local! {
    static FORBIDDEN: Cell<bool> = const { Cell::new(false) };
}
static VIOLATIONS: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
thread_local! {
    static OF_THIS_THREAD: Cell<u64> = const { Cell::new(0) };
}

/// Tests run side by side, and one of them allocates on purpose.
#[cfg(test)]
pub(crate) fn violations_on_this_thread() -> u64 {
    OF_THIS_THREAD.get()
}

/// How many times the audio thread has allocated or freed memory. Only counted
/// when [`CheckedAllocator`] is installed.
pub fn allocation_violations() -> u64 {
    VIOLATIONS.load(Relaxed)
}

/// A global allocator that catches our own code allocating in the audio
/// callback, and reports where. Install it in debug builds:
///
/// ```ignore
/// #[cfg(debug_assertions)]
/// #[global_allocator]
/// static ALLOCATOR: CheckedAllocator = CheckedAllocator;
/// ```
///
/// Plugins call the system `malloc` directly, so what they do is not seen.
pub struct CheckedAllocator;

fn check(operation: &str, size: usize) {
    // A panic allocates while it prints its message, with a lock in the hand that a report needs,
    // too. The report would wait for ever.
    if !FORBIDDEN.get() || std::thread::panicking() {
        return;
    }
    // Building the report allocates, so lift the ban meanwhile.
    FORBIDDEN.set(false);
    #[cfg(test)]
    OF_THIS_THREAD.set(OF_THIS_THREAD.get() + 1);
    if VIOLATIONS.fetch_add(1, Relaxed) < 4 {
        let trace = std::backtrace::Backtrace::force_capture();
        eprintln!("audio thread: {operation} of {size} bytes\n{trace}");
    }
    FORBIDDEN.set(true);
}

// SAFETY: every method forwards to `System` with the caller's own arguments.
unsafe impl GlobalAlloc for CheckedAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        check("allocation", layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        check("allocation", layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        check("free", layout.size());
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        check("reallocation", size);
        unsafe { System.realloc(pointer, layout, size) }
    }
}

/// While this lives, the current thread is an audio thread:
///
/// * [`CheckedAllocator`] reports any use of the heap.
/// * Subnormal floats are flushed to zero. A decaying reverb tail otherwise
///   drifts into them, and arithmetic on them can be many times slower.
pub struct AudioThreadGuard {
    saved_fpcr: u64,
    /// Restoring must happen on the thread that was changed.
    _not_send: PhantomData<*mut ()>,
}

impl AudioThreadGuard {
    pub fn enter() -> Self {
        FORBIDDEN.set(true);
        Self {
            saved_fpcr: set_fpcr(|fpcr| fpcr | FLUSH_TO_ZERO),
            _not_send: PhantomData,
        }
    }
}

impl Drop for AudioThreadGuard {
    fn drop(&mut self) {
        set_fpcr(|_| self.saved_fpcr);
        FORBIDDEN.set(false);
    }
}

/// The FZ bit of the AArch64 floating-point control register.
const FLUSH_TO_ZERO: u64 = 1 << 24;

/// Changes the floating-point control register and returns its old value.
#[cfg(target_arch = "aarch64")]
fn set_fpcr(change: impl FnOnce(u64) -> u64) -> u64 {
    use std::arch::asm;
    let old: u64;
    // SAFETY: reads and writes only this thread's FPCR. The caller restores it
    // before returning to code that expects the default environment.
    unsafe {
        asm!("mrs {}, fpcr", out(reg) old, options(nomem, nostack, preserves_flags));
        asm!("msr fpcr, {}", in(reg) change(old), options(nostack, preserves_flags));
    }
    old
}

#[cfg(not(target_arch = "aarch64"))]
fn set_fpcr(_: impl FnOnce(u64) -> u64) -> u64 {
    0
}

#[cfg(test)]
mod tests {
    use std::hint::black_box;

    use super::*;

    #[global_allocator]
    static ALLOCATOR: CheckedAllocator = CheckedAllocator;

    #[test]
    fn guard_catches_allocations_and_then_lifts() {
        // Another test may allocate in its own callback at the same time.
        let before = violations_on_this_thread();
        let of_all = allocation_violations();
        drop(black_box(vec![0u8; 64]));
        assert_eq!(violations_on_this_thread(), before);
        {
            let _guard = AudioThreadGuard::enter();
            drop(black_box(vec![0u8; 64]));
        }
        assert_eq!(violations_on_this_thread(), before + 2);
        assert!(allocation_violations() >= of_all + 2);
        drop(black_box(vec![0u8; 64]));
        assert_eq!(violations_on_this_thread(), before + 2);
    }

    #[test]
    fn a_panic_under_the_guard_prints_its_message_and_is_no_violation() {
        let before = violations_on_this_thread();
        let panic = std::panic::catch_unwind(|| {
            let _guard = AudioThreadGuard::enter();
            panic!("it fails, as the test wants");
        });
        assert!(panic.is_err());
        assert_eq!(violations_on_this_thread(), before);
    }

    #[cfg(target_arch = "aarch64")]
    #[test]
    fn guard_flushes_subnormals_and_then_stops() {
        let halve = |x: f32| black_box(black_box(x) * black_box(0.5));
        assert!(halve(f32::MIN_POSITIVE) > 0.0);
        {
            let _guard = AudioThreadGuard::enter();
            assert_eq!(halve(f32::MIN_POSITIVE), 0.0);
        }
        assert!(halve(f32::MIN_POSITIVE) > 0.0);
    }
}
