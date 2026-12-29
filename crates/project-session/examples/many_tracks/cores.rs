//! How busy the cores of a Mac are, and which ones Moss gets.

use std::ffi::{CStr, c_int};
use std::time::{Duration, Instant};
use std::{mem, ptr};

/// Counters at one moment.
pub struct Usage {
    at: Instant,
    /// Busy and all ticks of each core.
    cores: Vec<[u64; 2]>,
    /// Computing time of this process and its plug-ins, and the part on fast cores.
    ours: [Duration; 2],
    audio_thread: Duration,
}

/// What happened between two moments.
pub struct Used {
    pub time: Duration,
    /// How busy all fast and all slow cores were, with everything that runs on this Mac.
    pub fast_cores: f64,
    pub slow_cores: f64,
    /// What was computed besides, in cores: by other programs and by macOS itself.
    pub others: f64,
    /// The part of the work of Moss and its plug-ins that fast cores did.
    pub on_fast_cores: f64,
    /// How long the audio thread computed.
    pub audio_thread: Duration,
}

impl Usage {
    pub fn now() -> Self {
        let mut ours = [Duration::ZERO; 2];
        for process in processes() {
            let times = times_of(process);
            ours = [0, 1].map(|i| ours[i] + times[i]);
        }
        Self {
            at: Instant::now(),
            cores: ticks(),
            ours,
            audio_thread: time_of_audio_thread(),
        }
    }

    pub fn since(&self, before: &Self) -> Option<Used> {
        let (slow, count) = (slow_cores()?, self.cores.len());
        let share = |range: std::ops::Range<usize>| {
            let mut sum = [0; 2];
            for (now, before) in self.cores[range.clone()].iter().zip(&before.cores[range]) {
                sum = [0, 1].map(|i| sum[i] + now[i].saturating_sub(before[i]));
            }
            sum[0] as f64 / sum[1].max(1) as f64
        };
        let [all, fast] = [0, 1].map(|i| self.ours[i].saturating_sub(before.ours[i]));
        let time = self.at - before.at;
        let ours = all.as_secs_f64() / time.as_secs_f64();
        Some(Used {
            time,
            fast_cores: share(slow..count),
            slow_cores: share(0..slow),
            others: (count as f64 * share(0..count) - ours).max(0.0),
            on_fast_cores: fast.as_secs_f64() / all.as_secs_f64().max(1e-9),
            audio_thread: self.audio_thread.saturating_sub(before.audio_thread),
        })
    }
}

/// The slow cores come first in all lists. Seen on M1 Max and M4, with
/// `ioreg -p IODeviceTree -l | grep cluster-type`. `None` if there is only one kind.
pub fn slow_cores() -> Option<usize> {
    let mut count: c_int = 0;
    let mut size = size_of::<c_int>();
    // SAFETY: reads one integer into a buffer of that size.
    let result = unsafe {
        libc::sysctlbyname(
            c"hw.perflevel1.logicalcpu".as_ptr(),
            (&raw mut count).cast(),
            &mut size,
            ptr::null_mut(),
            0,
        )
    };
    (result == 0 && count > 0).then_some(count as usize)
}

/// macOS gives an app in front other cores than one behind, and its plug-ins with it. A program
/// from a shell is neither of them, so this one says which it wants to be.
pub fn pretend_to_be_an_app(is_behind: bool) {
    unsafe extern "C" {
        fn task_policy_set(task: u32, flavor: u32, policy: *const c_int, count: u32) -> c_int;
    }
    // <mach/task_policy.h>
    const TASK_CATEGORY_POLICY: u32 = 1;
    const TASK_FOREGROUND_APPLICATION: c_int = 1;
    const TASK_BACKGROUND_APPLICATION: c_int = 2;
    let role = if is_behind {
        TASK_BACKGROUND_APPLICATION
    } else {
        TASK_FOREGROUND_APPLICATION
    };
    #[expect(deprecated, reason = "a crate only for this would be excessive")]
    // SAFETY: the policy is one integer, and the task is this process.
    let result = unsafe { task_policy_set(libc::mach_task_self(), TASK_CATEGORY_POLICY, &role, 1) };
    if result != 0 {
        eprintln!("macOS does not take this program for an app: {result}");
    }
}

fn ticks() -> Vec<[u64; 2]> {
    let (mut cores, mut count) = (0, 0);
    let mut info: *mut c_int = ptr::null_mut();
    // SAFETY: the system fills the locals, and the list has four numbers for each core. It is
    // given back after it was copied.
    unsafe {
        #[expect(deprecated, reason = "a crate only for this would be excessive")]
        let (host, task) = (libc::mach_host_self(), libc::mach_task_self());
        let what = libc::PROCESSOR_CPU_LOAD_INFO;
        if libc::host_processor_info(host, what, &mut cores, &mut info, &mut count) != 0 {
            return Vec::new();
        }
        let all = std::slice::from_raw_parts(info.cast::<u32>(), count as usize);
        let each = all.as_chunks::<4>().0.iter().map(|core| {
            let all: u64 = core.iter().map(|ticks| u64::from(*ticks)).sum();
            [all - u64::from(core[libc::CPU_STATE_IDLE as usize]), all]
        });
        let each = each.collect();
        libc::vm_deallocate(task, info as usize, count as usize * size_of::<c_int>());
        each
    }
}

/// This one and its children.
fn processes() -> Vec<c_int> {
    let this = std::process::id() as c_int;
    let mut children = vec![0; 4096];
    let size = (children.len() * size_of::<c_int>()) as c_int;
    // SAFETY: the list has this size.
    let count = unsafe { libc::proc_listchildpids(this, children.as_mut_ptr().cast(), size) };
    children.truncate(count.max(0) as usize);
    children.push(this);
    children
}

/// All computing time of a process, and that on fast cores.
fn times_of(process: c_int) -> [Duration; 2] {
    // `rusage_info_v6` of <sys/resource.h>: 16 bytes, and then only numbers of 64 bits.
    const VERSION: c_int = 6;
    const ALL: usize = 2;
    const FAST: usize = 38;
    let mut numbers = [0u64; 64];
    // SAFETY: the buffer is larger than the structure of this version.
    let result = unsafe { libc::proc_pid_rusage(process, VERSION, numbers.as_mut_ptr().cast()) };
    if result != 0 {
        return [Duration::ZERO; 2];
    }
    // Each time is followed by that of the system.
    [ALL, FAST].map(|i| from_ticks(numbers[i] + numbers[i + 1]))
}

#[expect(deprecated, reason = "a crate only for this would be excessive")]
fn from_ticks(ticks: u64) -> Duration {
    // SAFETY: the pointer is to a local.
    let base = unsafe {
        let mut base = libc::mach_timebase_info { numer: 0, denom: 1 };
        libc::mach_timebase_info(&mut base);
        base
    };
    let nanos = u128::from(ticks) * u128::from(base.numer) / u128::from(base.denom);
    Duration::from_nanos(nanos as u64)
}

/// Of the thread in which the sound card calls Moss, or zero if there is none.
fn time_of_audio_thread() -> Duration {
    // <sys/proc_info.h>
    const PROC_PIDLISTTHREADS: c_int = 6;
    let this = std::process::id() as c_int;
    let ask = |what, thread, into: *mut libc::c_void, size: usize| {
        // SAFETY: both callers give memory of this size.
        unsafe { libc::proc_pidinfo(this, what, thread, into, size as c_int) }
    };
    let mut threads = [0u64; 256];
    let size = size_of_val(&threads);
    let length = ask(PROC_PIDLISTTHREADS, 0, threads.as_mut_ptr().cast(), size);
    let count = length.max(0) as usize / size_of::<u64>();
    for thread in &threads[..count] {
        // SAFETY: a plain structure of numbers.
        let mut info: libc::proc_threadinfo = unsafe { mem::zeroed() };
        let size = size_of_val(&info);
        let into = (&raw mut info).cast();
        if ask(libc::PROC_PIDTHREADINFO, *thread, into, size) != size as c_int {
            continue;
        }
        // SAFETY: the system ends the name with a zero.
        let name = unsafe { CStr::from_ptr(info.pth_name.as_ptr()) };
        if name.to_bytes().starts_with(b"com.apple.audio.IOThread") {
            return Duration::from_nanos(info.pth_user_time + info.pth_system_time);
        }
    }
    Duration::ZERO
}
