//! When a plugin has finished what it does in the background.
//!
//! Many plugins load their sounds on threads of their own, and neither say so nor
//! when they are done. Until then they are silent, and some crash if they get new
//! settings. What can be seen from outside is that the process is busy.

use std::mem;
use std::time::{Duration, Instant};

/// How often to look.
const INTERVAL: Duration = Duration::from_millis(50);
/// So often in a row there has to be nothing going on.
const QUIET: u32 = 3;
/// An idle plugin with its timers takes less of a processor, and less from the disk.
const IDLE_LOAD: f64 = 0.15;
const IDLE_BYTES_PER_SECOND: f64 = 1_000_000.0;

/// Begins when a plugin has been loaded or has got settings.
pub struct Settling {
    until: Instant,
    last: Usage,
    quiet: u32,
}

/// What the process has used so far.
pub struct Usage {
    at: Instant,
    /// Without the audio thread, which is as busy as the music wants it.
    processor: Duration,
    bytes_read: u64,
}

impl Settling {
    /// Some plugins never rest, for example while they go through their library.
    pub fn new(patience: Duration, now: Usage) -> Self {
        Self {
            until: now.at + patience,
            last: now,
            quiet: 0,
        }
    }

    /// Whether it is over. Call it often, and not any more after that.
    pub fn is_over(&mut self, now: impl FnOnce() -> Usage) -> bool {
        if self.last.at.elapsed() < INTERVAL {
            return false;
        }
        let now = now();
        let time = (now.at - self.last.at).as_secs_f64();
        let load = now.processor.saturating_sub(self.last.processor);
        let bytes = now.bytes_read.saturating_sub(self.last.bytes_read);
        let is_idle =
            load.as_secs_f64() < IDLE_LOAD * time && (bytes as f64) < IDLE_BYTES_PER_SECOND * time;
        self.quiet = if is_idle { self.quiet + 1 } else { 0 };
        self.last = now;
        self.quiet >= QUIET || self.last.at >= self.until
    }
}

impl Usage {
    /// Of this process.
    pub fn now(audio_thread: Option<libc::pthread_t>) -> Self {
        let audio = audio_thread.map_or(Duration::ZERO, time_of);
        Self {
            at: Instant::now(),
            processor: time_of_process().saturating_sub(audio),
            bytes_read: bytes_read(),
        }
    }
}

fn time_of_process() -> Duration {
    // SAFETY: zeros are valid, and the call fills it in.
    let time = unsafe {
        let mut time: libc::timespec = mem::zeroed();
        libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut time);
        time
    };
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

/// Zero if the thread has ended.
fn time_of(thread: libc::pthread_t) -> Duration {
    // SAFETY: the caller has not joined the thread. Zeros are valid, and the size
    // belongs to what is asked for.
    let info = unsafe {
        let mut info: libc::thread_basic_info = mem::zeroed();
        let mut size = libc::THREAD_BASIC_INFO_COUNT;
        libc::thread_info(
            libc::pthread_mach_thread_np(thread),
            libc::THREAD_BASIC_INFO as libc::thread_flavor_t,
            (&raw mut info).cast(),
            &mut size,
        );
        info
    };
    let time = |time: libc::time_value_t| {
        Duration::from_secs(time.seconds as u64) + Duration::from_micros(time.microseconds as u64)
    };
    time(info.user_time) + time(info.system_time)
}

fn bytes_read() -> u64 {
    // SAFETY: zeros are valid, and the size belongs to what is asked for.
    unsafe {
        let mut usage: libc::rusage_info_v4 = mem::zeroed();
        libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V4,
            (&raw mut usage).cast(),
        );
        usage.ri_diskio_bytesread
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// Runs through looks of `(processor, kilobytes read)` every 60 ms. Returns how
    /// many it took.
    fn looks(patience: Duration, work: &[(u32, u64)]) -> Option<usize> {
        // `is_over` compares the time with now, so all of this has been.
        let start = Instant::now() - Duration::from_secs(60);
        let usage = |at, processor, bytes_read| Usage {
            at,
            processor,
            bytes_read,
        };
        let mut settling = Settling::new(patience, usage(start, Duration::ZERO, 0));
        let (mut at, mut processor, mut bytes) = (start, Duration::ZERO, 0);
        work.iter().position(|(load, kilobytes)| {
            at += 60 * MS;
            processor += *load * MS;
            bytes += kilobytes * 1024;
            settling.is_over(|| usage(at, processor, bytes))
        })
    }

    #[test]
    fn it_takes_a_moment_without_work() {
        let long = Duration::from_secs(10);
        assert_eq!(looks(long, &[(1, 0); 5]), Some(2));
        // Vapor Keys loads for a third of a second.
        let vapor = [(35, 0), (107, 0), (102, 0), (50, 0), (0, 0), (1, 0), (0, 0)];
        assert_eq!(looks(long, &vapor), Some(6));
        // Waits for the disk, or between two parts.
        let disk = [(2, 9000), (1, 0), (2, 500), (1, 0), (1, 10), (1, 0)];
        assert_eq!(looks(long, &disk), Some(5));
    }

    #[test]
    fn patience_has_an_end() {
        assert_eq!(looks(600 * MS, &[(60, 0); 30]), Some(9));
        assert_eq!(looks(600 * MS, &[(60, 0); 9]), None);
    }

    #[test]
    fn the_time_of_one_thread_is_a_part_of_the_whole() {
        use std::os::unix::thread::JoinHandleExt;
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            let is_open = |result| result == Err(std::sync::mpsc::TryRecvError::Empty);
            while is_open(stopped.try_recv()) {}
        });
        let id = thread.as_pthread_t();
        while time_of(id) < 50 * MS {
            std::thread::sleep(MS);
        }
        let (part, whole) = (time_of(id), time_of_process());
        assert!(whole >= part, "{whole:?} {part:?}");
        drop(stop);
        thread.join().unwrap();
    }
}
