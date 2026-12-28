//! Leave room for plug-in sockets, recordings and project files.

use std::process::Command;
use std::sync::OnceLock;
use std::{env, io};

use libc::{rlim_t, rlimit};

// 300 live instances and their bounce copies need 1,800 descriptors.
// This leaves 248 for other files and stays below macOS OPEN_MAX (10,240).
const TARGET: rlim_t = 2048;
const VARIABLE: &str = "MOSS_PLUGIN_FILE_LIMIT";
static ORIGINAL: OnceLock<rlim_t> = OnceLock::new();

fn current() -> Option<rlimit> {
    let mut limit = rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: the result is writable and used only on success.
    (unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } == 0).then_some(limit)
}

fn set(limit: &rlimit) -> bool {
    // SAFETY: the limit is initialized and lives through the call.
    unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, limit) == 0 }
}

#[cfg(target_os = "macos")]
fn system_limit() -> rlim_t {
    let mut maximum: libc::c_int = 0;
    let mut size = size_of::<libc::c_int>();
    // SAFETY: read one integer into a buffer of that size. No new value.
    let result = unsafe {
        libc::sysctlbyname(
            c"kern.maxfilesperproc".as_ptr(),
            (&raw mut maximum).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if result == 0 && maximum > 0 {
        maximum as rlim_t
    } else {
        TARGET
    }
}

#[cfg(target_os = "linux")]
fn system_limit() -> rlim_t {
    TARGET
}

fn requested(soft: rlim_t, hard: rlim_t, system: rlim_t) -> rlim_t {
    soft.max(TARGET.min(hard).min(system))
}

/// Call once at app startup, before any threads start plug-ins. A refusal
/// leaves the app with the limit it inherited.
pub fn raise_file_limit() {
    let Some(mut limit) = current() else { return };
    let original = limit.rlim_cur;
    limit.rlim_cur = requested(original, limit.rlim_max, system_limit());
    if limit.rlim_cur > original && set(&limit) {
        let _ = ORIGINAL.set(original);
    }
}

/// Starting a plug-in and saving a project can run into the same limit.
pub fn file_limit_message(error: &io::Error) -> Option<&'static str> {
    match error.raw_os_error() {
        Some(libc::EMFILE) => Some(
            "Moss has too many files open. Remove unused plug-ins, or wait if a bounce is running. Then try again.",
        ),
        Some(libc::ENFILE) => Some("Too many files are open. Close other apps and try again."),
        _ => None,
    }
}

/// Both scans and instances load third-party code. Some plug-ins walk every
/// descriptor up to the soft limit or use select with a fixed-size set.
pub(crate) fn prepare(command: &mut Command) {
    if let Some(original) = ORIGINAL.get() {
        command.env(VARIABLE, original.to_string());
    } else {
        command.env_remove(VARIABLE);
    }
}

pub(crate) fn restore() {
    if let Ok(value) = env::var(VARIABLE)
        && let Ok(original) = value.parse::<rlim_t>()
        && let Some(mut limit) = current()
        && original < limit.rlim_cur
    {
        limit.rlim_cur = original;
        set(&limit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;
    use std::process::Stdio;

    #[test]
    fn the_limit_only_goes_up_and_stays_within_both_caps() {
        assert_eq!(requested(256, libc::RLIM_INFINITY, 10240), 2048);
        assert_eq!(requested(256, 512, 10240), 512);
        assert_eq!(requested(256, libc::RLIM_INFINITY, 768), 768);
        assert_eq!(requested(256, 256, 10240), 256);
        assert_eq!(requested(4096, 8192, 10240), 4096);
    }

    #[test]
    fn nobody_waits_for_a_bounce_that_does_not_run() {
        // A bounce that fails shows this text, too.
        let error = io::Error::from_raw_os_error(libc::EMFILE);
        let why = file_limit_message(&error).unwrap();
        assert!(why.contains("open. Remove unused plug-ins"), "{why}");
        assert!(why.contains("wait if a bounce is running"), "{why}");
    }

    fn run_copy(role: &str) {
        let mut command = Command::new(env::current_exe().unwrap());
        command
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .env("MOSS_TEST_FILE_LIMIT", role)
            .stdout(Stdio::null());
        let mut child = crate::process::spawn(command).unwrap();
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn room_for_a_large_song() {
        // Only the separate copies of this test change limits.
        let Ok(role) = env::var("MOSS_TEST_FILE_LIMIT") else {
            return run_copy("app");
        };
        assert_eq!(env::args().nth(1).as_deref(), Some("--exact"));
        if role == "plugin" {
            // No sockets from the earlier instances survived exec.
            for fd in 256..450 {
                // SAFETY: F_GETFD only queries the descriptor number.
                assert_eq!(unsafe { libc::fcntl(fd, libc::F_GETFD) }, -1);
            }
            restore();
            assert_eq!(current().unwrap().rlim_cur, 256);
            return;
        }

        assert_eq!(role, "app");
        let mut limit = current().unwrap();
        limit.rlim_cur = 256;
        assert!(set(&limit));
        assert_eq!(current().unwrap().rlim_cur, 256);
        raise_file_limit();
        let raised = current().unwrap();
        assert!(raised.rlim_cur > 450);
        assert_eq!(raised.rlim_max, limit.rlim_max);

        let mut sockets = Vec::new();
        for _ in 0..150 {
            let (socket, _) = crate::process::socket_pair().unwrap();
            sockets.push(socket.try_clone().unwrap());
            sockets.push(socket.try_clone().unwrap());
            sockets.push(socket);
        }
        for socket in &sockets {
            // SAFETY: F_GETFD only reads the flags of the live socket.
            let flags = unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_GETFD) };
            assert_eq!(flags, libc::FD_CLOEXEC);
        }
        run_copy("plugin");
        assert_eq!(current().unwrap().rlim_cur, raised.rlim_cur);
    }
}
