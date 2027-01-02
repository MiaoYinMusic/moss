//! Tells macOS when a plug-in's audio thread needs to finish an active block.
//!
//! An urgent thread stays on the slow cores until it has very much to do, unless macOS knows
//! its deadline. Moss's own audio thread is in the audio workgroup of the sound card, which
//! has one. A plug-in process makes a workgroup of its own. So there is nothing to do when the
//! output changes, and an output without a workgroup is as good as any other.
//!
//! macOS ends the process if a thread ends while it is in a workgroup, or if another thread
//! takes it out. So only [`Membership`] can leave, on the thread that has joined.

use std::ffi::{c_char, c_int, c_void};
use std::io;
use std::marker::PhantomData;
use std::ptr;
use std::time::{Duration, Instant};

use moss_audio_engine::{host_time, host_time_from_nanos};

/// macOS gives fast cores only to a thread that has to be done soon. A callback of 1024 frames
/// has 16 ms, and when macOS knew that, it kept plug-ins on slow cores until blocks were late.
/// This is what 128 frames have at 48 kHz.
const NEAR: Duration = Duration::from_millis(2);

/// `os_workgroup_join_token_s`. Only macOS knows what is in it.
#[repr(C)]
struct Token([u32; 10]);

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioWorkIntervalCreate(
        name: *const c_char,
        clock: u32,
        attributes: *mut c_void,
    ) -> *mut c_void;
}

// Part of the system library, which every program on macOS is linked with.
unsafe extern "C" {
    fn os_release(object: *mut c_void);
    fn os_workgroup_join(group: *mut c_void, token: *mut Token) -> c_int;
    fn os_workgroup_leave(group: *mut c_void, token: *mut Token);
    fn os_workgroup_interval_start(
        group: *mut c_void,
        start: u64,
        deadline: u64,
        data: *mut c_void,
    ) -> c_int;
    fn os_workgroup_interval_finish(group: *mut c_void, data: *mut c_void) -> c_int;
}

/// An audio workgroup of this process.
pub struct Workgroup(*mut c_void);

// SAFETY: a counted object of the system, whose functions any thread may call.
unsafe impl Send for Workgroup {}
unsafe impl Sync for Workgroup {}

impl Workgroup {
    pub fn new() -> io::Result<Self> {
        // SAFETY: the name is a constant, and there are no attributes.
        let group = unsafe {
            AudioWorkIntervalCreate(
                c"Moss plug-in".as_ptr(),
                libc::OS_CLOCK_MACH_ABSOLUTE_TIME,
                ptr::null_mut(),
            )
        };
        if group.is_null() {
            return Err(io::Error::from_raw_os_error(libc::ENOTSUP));
        }
        Ok(Self(group))
    }

    /// Takes the calling thread in, until the result is dropped. If it fails, the thread is
    /// outside, as before. Fit for the audio thread.
    pub fn join(&self) -> io::Result<Membership<'_>> {
        let mut token = Token([0; 10]);
        // SAFETY: the group lives as long as `self`, and the token has the size of macOS's.
        check(unsafe { os_workgroup_join(self.0, &mut token) })?;
        let mut member = Membership {
            group: self,
            token,
            this_thread: PhantomData,
        };
        // A member that cannot begin a block does all its work on the slow cores, which is
        // worse than no workgroup. So this finds out before the first sound.
        drop(member.begin(Instant::now())?);
        #[cfg(test)]
        JOINED.set(self.0);
        Ok(member)
    }
}

impl Drop for Workgroup {
    fn drop(&mut self) {
        // SAFETY: gives back what `new` has got.
        unsafe { os_release(self.0) };
    }
}

/// The calling thread is in the workgroup. It must drop this before it ends.
pub struct Membership<'a> {
    group: &'a Workgroup,
    token: Token,
    /// Another thread must not leave for this one.
    this_thread: PhantomData<*mut ()>,
}

impl Membership<'_> {
    /// Says that the thread begins with a block, and until when it has time. It is done when
    /// the result is dropped. Fit for the audio thread.
    pub fn begin(&mut self, deadline: Instant) -> io::Result<OpenBlock<'_>> {
        let left = time_to_tell(deadline, Instant::now());
        let start = host_time();
        let deadline = start + host_time_from_nanos(left.as_nanos() as u64);
        // SAFETY: this thread is in the group, or macOS would end the process.
        check(unsafe {
            os_workgroup_interval_start(self.group.0, start, deadline, ptr::null_mut())
        })?;
        #[cfg(test)]
        TOLD.set(deadline - start);
        Ok(OpenBlock(self))
    }
}

impl Drop for Membership<'_> {
    fn drop(&mut self) {
        // SAFETY: the same thread has joined with this token, and leaves once.
        unsafe { os_workgroup_leave(self.group.0, &mut self.token) };
    }
}

/// The thread computes a block.
#[must_use = "the block ends when this is dropped"]
pub struct OpenBlock<'a>(&'a Membership<'a>);

impl Drop for OpenBlock<'_> {
    fn drop(&mut self) {
        // SAFETY: this thread is in the group and has begun the block. Without a block it
        // would only be refused.
        unsafe { os_workgroup_interval_finish(self.0.group.0, ptr::null_mut()) };
        #[cfg(test)]
        TOLD.set(u64::MAX);
    }
}

/// How long macOS hears that a block has. Nothing is left of one that arrives too late: macOS
/// refuses a deadline before the start, and the thread would compute that block on a slow core.
fn time_to_tell(deadline: Instant, now: Instant) -> Duration {
    deadline.saturating_duration_since(now).min(NEAR)
}

fn check(result: c_int) -> io::Result<()> {
    match result {
        0 => Ok(()),
        error => Err(io::Error::from_raw_os_error(error)),
    }
}

#[cfg(test)]
thread_local! {
    static JOINED: std::cell::Cell<*mut c_void> = const { std::cell::Cell::new(ptr::null_mut()) };
    static TOLD: std::cell::Cell<u64> = const { std::cell::Cell::new(u64::MAX) };
}

/// The current interval's duration in [`host_time`] units, or `u64::MAX` between intervals.
#[cfg(test)]
pub fn told() -> u64 {
    TOLD.get()
}

/// Whether the calling thread is in a workgroup, because then no other one takes it.
#[cfg(test)]
pub fn is_in_one() -> bool {
    let other = Workgroup::new().unwrap();
    let mut token = Token([0; 10]);
    // SAFETY: as in `join`. The thread leaves at once if it was in none.
    unsafe {
        let result = os_workgroup_join(other.0, &mut token);
        if result == 0 {
            os_workgroup_leave(other.0, &mut token);
        }
        result == libc::EALREADY
    }
}

/// Whether the calling thread, which has not left its workgroup, computes a block in it,
/// because then no other block can begin.
#[cfg(test)]
pub fn has_begun() -> bool {
    let (group, now) = (JOINED.get(), host_time());
    assert!(!group.is_null());
    // SAFETY: only a member may ask, see above. A block that begins here also ends here.
    unsafe {
        let result = os_workgroup_interval_start(group, now, now, ptr::null_mut());
        if result == 0 {
            os_workgroup_interval_finish(group, ptr::null_mut());
        }
        result == libc::EINVAL
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use super::*;
    use crate::process::realtime::make_realtime;

    const PERIOD: Duration = Duration::from_millis(3);

    #[test]
    fn a_thread_leaves_its_workgroup_before_it_ends() {
        let group = Workgroup::new().unwrap();
        for (in_a_block, panics) in [(false, false), (true, false), (true, true)] {
            let ended = thread::scope(|threads| {
                let member = threads.spawn(|| {
                    make_realtime(PERIOD);
                    let mut member = group.join().unwrap();
                    assert!(is_in_one());
                    let _block = in_a_block.then(|| member.begin(Instant::now() + PERIOD).unwrap());
                    // Unlike `panic!`, this prints nothing.
                    if panics {
                        std::panic::resume_unwind(Box::new(()));
                    }
                });
                member.join()
            });
            // If the thread is still in, macOS has ended this process by now. If its block is
            // still open, the next thread cannot join.
            assert_eq!(ended.is_err(), panics);
        }
        assert!(group.join().is_ok());
        assert!(!is_in_one());
    }

    #[test]
    fn macos_hears_the_deadline_of_a_block_or_a_nearer_one() {
        let now = Instant::now();
        let hears = |left| time_to_tell(now + left, now);
        // 75 % of 32, 128 and 1024 frames at 48 kHz.
        assert_eq!(
            hears(Duration::from_micros(500)),
            Duration::from_micros(500)
        );
        assert_eq!(hears(Duration::from_micros(2_000)), NEAR);
        assert_eq!(hears(Duration::from_micros(16_000)), NEAR);
        assert_eq!(time_to_tell(now, now + PERIOD), Duration::ZERO);
    }

    #[test]
    fn a_block_begins_also_after_its_deadline() {
        let group = Workgroup::new().unwrap();
        let mut member = group.join().unwrap();
        let past = Instant::now() - PERIOD;
        assert!(member.begin(past).is_ok());
        assert!(member.begin(Instant::now() + PERIOD).is_ok());
    }

    #[test]
    fn a_thread_that_may_not_begin_stays_outside() {
        let group = Workgroup::new().unwrap();
        let (begun, has_begun) = mpsc::channel();
        let (finish, may_finish) = mpsc::channel::<()>();
        thread::scope(|threads| {
            let group = &group;
            threads.spawn(move || {
                let mut member = group.join().unwrap();
                let _block = member.begin(Instant::now() + PERIOD).unwrap();
                begun.send(()).unwrap();
                // Ends when the other side is dropped.
                let _ = may_finish.recv();
            });
            has_begun.recv().unwrap();
            // A workgroup computes one block at a time.
            let result = group.join().map(drop);
            let is_in_one = is_in_one();
            drop(finish);
            assert!(result.is_err());
            assert!(!is_in_one);
        });
    }
}
