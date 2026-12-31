//! Parse server options and start sharing.

#[cfg_attr(windows, path = "network_process_windows.rs")]
mod network_process;
use moss_sharing_network::Lookup;
use std::ffi::OsString;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::ExitCode;
use std::{env, fs, io, panic};

#[cfg(target_os = "linux")]
mod isolation;

const GB: u64 = 1_000_000_000;
const USAGE: &str = "Usage: moss-server <folder> <port or IP:port> [--direct [--direct-lookup none|iroh]] [--key-file <file>] [--max-gb <n>] [--reserve-gb <n>] [--project-gb <n>] [--project-changes <n>] [--project-connections <n>]
       moss-server --check <IP:port>
       moss-server --history <folder> <project> [--cut-before <change>]
Defaults are 50 GB for the folder, 5 GB kept free, and 10 GB, 1,000,000 changes and 8 connections (1–31) per project.
The check waits up to 5 seconds for a protocol 2 reply.
The history of a project can only be read or cut while the server is stopped.";

struct Options {
    direct: Option<Lookup>,
    folder: PathBuf,
    address: String,
    key: Option<PathBuf>,
    max: u64,
    reserve: u64,
    project: u64,
    project_connections: usize,
    project_changes: u64,
}

fn options(mut args: impl Iterator<Item = OsString>) -> io::Result<Options> {
    let usage = || {
        let mut message = USAGE.to_owned();
        if cfg!(target_os = "linux") {
            message.push_str("\nOn Linux, Moss isolates the server with Landlock and seccomp before starting any threads.");
        }
        io::Error::other(message)
    };
    let folder = args.next().ok_or_else(usage)?.into();
    let address = args
        .next()
        .and_then(|s| s.into_string().ok())
        .ok_or_else(usage)?;
    let (mut key, mut max, mut reserve, mut project) = (None, None, None, None);
    let mut connections = None;
    let mut changes = None;
    let mut direct = false;
    let mut lookup = None;
    while let Some(flag) = args.next() {
        if flag == "--direct" && !direct {
            direct = true;
            continue;
        }
        let value = args.next().ok_or_else(usage)?;
        let bytes = || value.to_str()?.parse::<u64>().ok()?.checked_mul(GB);
        match flag.to_str() {
            Some("--direct-lookup") if lookup.is_none() => {
                lookup = Some(match value.to_str() {
                    Some("none") => Lookup::None,
                    Some("iroh") => Lookup::Iroh,
                    _ => return Err(usage()),
                });
            }
            Some("--project-changes") if changes.is_none() => {
                changes = Some(
                    value
                        .to_str()
                        .and_then(|s| s.parse().ok())
                        .ok_or_else(usage)?,
                );
            }
            Some("--project-connections") if connections.is_none() => {
                connections = Some(
                    value
                        .to_str()
                        .and_then(|s| s.parse().ok())
                        .ok_or_else(usage)?,
                );
            }
            Some("--key-file") if key.is_none() => key = Some(value.into()),
            Some("--max-gb") if max.is_none() => max = Some(bytes().ok_or_else(usage)?),
            Some("--project-gb") if project.is_none() => project = Some(bytes().ok_or_else(usage)?),
            Some("--reserve-gb") if reserve.is_none() => reserve = Some(bytes().ok_or_else(usage)?),
            _ => return Err(usage()),
        }
    }
    if !direct && lookup.is_some() {
        return Err(usage());
    }
    Ok(Options {
        direct: direct.then(|| lookup.unwrap_or_default()),
        folder,
        address,
        key,
        max: max.unwrap_or(50 * GB),
        project: project.unwrap_or(10 * GB),
        project_changes: changes.unwrap_or(moss_sharing::Server::DEFAULT_PROJECT_CHANGES),
        project_connections: connections
            .unwrap_or(moss_sharing::Server::DEFAULT_PROJECT_CONNECTIONS),
        reserve: reserve.unwrap_or(5 * GB),
    })
}

/// Says what is in the history of a project, or cuts it. A project has the name of its folder,
/// or how that begins.
fn history(args: &[OsString]) -> io::Result<String> {
    let usage = || {
        io::Error::other("Usage: moss-server --history <folder> <project> [--cut-before <change>]")
    };
    let (folder, project, cut) = match args {
        [folder, project] => (folder, project, None),
        [folder, project, flag, number] if flag == "--cut-before" => {
            let number = number.to_str().and_then(|it| it.parse::<u64>().ok());
            (folder, project, Some(number.ok_or_else(usage)?))
        }
        _ => return Err(usage()),
    };
    let project = project.to_str().ok_or_else(usage)?;
    let mut history = moss_sharing::History::open(folder.as_ref(), project)?;
    let count = history.count();
    if let Some(number) = cut {
        let rest = history.cut_before(number)?;
        return Ok(format!(
            "Kept {} of {count} changes. The others are in {rest}.",
            number - 1
        ));
    }
    Ok(match history.first_unreadable()? {
        None => format!("This version can read the whole history. Changes: {count}."),
        Some(number) => format!(
            "This version cannot read change {number} of {count}. If somebody uses a newer Moss, update the server and look again."
        ),
    })
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

// A scoped worker can panic while its siblings wait for it or a lock it
// holds. Do not wait for scope cleanup or take the logger's stderr lock.
fn exit_on_panic() {
    panic::set_hook(Box::new(|info| {
        let message = format!("Moss server {info}\n");
        // Windows has no way to write only if there is room, so another thread may wait for it.
        #[cfg(windows)]
        {
            let (tell, written) = std::sync::mpsc::channel();
            let _ = std::thread::Builder::new().spawn(move || {
                // SAFETY: the buffer lives through the call.
                unsafe { libc::write(2, message.as_ptr().cast(), message.len() as _) };
                let _ = tell.send(());
            });
            let _ = written.recv_timeout(std::time::Duration::from_secs(1));
            // SAFETY: the call has no conditions.
            unsafe { libc::_exit(1) };
        }
        // SAFETY: Use the live buffer for one best-effort write. A full log
        // pipe must not prevent a restart. Restore shared descriptor flags.
        #[cfg(unix)]
        unsafe {
            let fd = libc::STDERR_FILENO;
            let flags = libc::fcntl(fd, libc::F_GETFL);
            if flags >= 0 && libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) == 0 {
                libc::write(fd, message.as_ptr().cast(), message.len());
                libc::fcntl(fd, libc::F_SETFL, flags);
            }
            libc::_exit(1);
        }
    }));
}

fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|s| s == "--moss-door") {
        exit_on_panic();
        return network_process::run();
    }
    if args.peek().is_some_and(|s| s == "--check") {
        args.next();
        let address = args
            .next()
            .filter(|_| args.next().is_none())
            .and_then(|s| s.to_str()?.parse().ok())
            .ok_or_else(|| io::Error::other("Usage: moss-server --check <IP:port>"))?;
        moss_sharing::check_listener(address).map_err(|_| {
            io::Error::other(format!(
                "No protocol 2 answer from {address}. Check the sharing server and port."
            ))
        })?;
        println!("Moss sharing server ready at {address}.");
        return Ok(());
    }
    if args.peek().is_some_and(|s| s == "--history") {
        println!("{}", history(&args.skip(1).collect::<Vec<_>>())?);
        return Ok(());
    }
    let args = options(args)?;
    exit_on_panic();
    let key = if let Some(path) = &args.key {
        let text = fs::read_to_string(path)
            .map_err(|e| io::Error::other(format!("Check the server key file. {e}")))?;
        Some(moss_sharing::parse_key(&text).map_err(io::Error::other)?)
    } else {
        None
    };
    fs::create_dir_all(&args.folder)?;
    let address = moss_sharing::Server::parse_address(args.address)?;
    if args.direct.is_some() && !address.ip().is_loopback() {
        return Err(io::Error::other(
            "Use a loopback address such as 127.0.0.1:18795 with --direct.",
        ));
    }
    let listener = TcpListener::bind(address)?;
    let public = listener.local_addr()?;
    let (listener, pipe) = if let Some(lookup) = args.direct {
        #[cfg(target_os = "linux")]
        {
            let mut private = vec![args.folder.as_path()];
            private.extend(args.key.as_deref());
            isolation::keep_out_of_name_folder(&private)?;
        }
        let songs = TcpListener::bind("127.0.0.1:0")?;
        let pipe =
            network_process::spawn(&args.folder, listener, songs.local_addr()?.port(), lookup)?;
        (songs, Some(pipe))
    } else {
        (listener, None)
    };
    #[cfg(target_os = "linux")]
    {
        isolation::restrict_files(&args.folder).map_err(|e| {
            io::Error::other(format!("Cannot apply Landlock to the server folder. {e}"))
        })?;
        isolation::restrict_calls().map_err(|e| {
            io::Error::other(format!("Cannot apply the server's seccomp filter. {e}"))
        })?;
    }
    let ready = pipe.map(network_process::monitor).transpose()?;
    let server = moss_sharing::Server::serve(
        args.folder,
        listener,
        key,
        args.max,
        args.reserve,
        moss_sharing::ProjectLimits {
            bytes: args.project,
            connections: args.project_connections,
            changes: args.project_changes,
        },
    )?;
    if let Some(ready) = ready {
        network_process::wait_ready(ready)?;
    }
    println!("Moss listening on {public}");
    let _ = server.wait();
    Err(io::Error::other(
        "The Moss server stopped unexpectedly. Check the server log.",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs one of these tests in a process of its own that panics, and reads nothing before
    /// that has ended.
    fn ends(test: &str, child: &str) -> std::process::Output {
        let mut child = std::process::Command::new(env::current_exe().unwrap())
            .args(["--exact", "--test-threads=1", &format!("tests::{test}")])
            .env(child, "1")
            .stderr(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while child.try_wait().unwrap().is_none() {
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the server hung after a worker panic");
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        output
    }

    #[test]
    fn a_panic_ends_the_server_although_nobody_reads_its_log() {
        const CHILD: &str = "MOSS_FULL_LOG_TEST";
        if env::var_os(CHILD).is_none() {
            ends(
                "a_panic_ends_the_server_although_nobody_reads_its_log",
                CHILD,
            );
            return;
        }
        exit_on_panic();
        let (told, written) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            while io::Write::write_all(&mut io::stderr(), &[b'.'; 1024]).is_ok() {
                let _ = told.send(());
            }
        });
        let wait = std::time::Duration::from_millis(500);
        while written.recv_timeout(wait).is_ok() {}
        panic!("the log is full");
    }

    #[test]
    fn worker_panic_exits_without_waiting_for_the_logger() {
        const CHILD: &str = "MOSS_PANIC_TEST";
        if env::var_os(CHILD).is_some() {
            exit_on_panic();
            #[cfg(target_os = "linux")]
            {
                isolation::restrict_files(&env::current_dir().unwrap()).unwrap();
                isolation::restrict_calls().unwrap();
            }
            let _lock = io::stderr().lock();
            std::thread::scope(|scope| {
                scope.spawn(|| panic!("failed in a worker"));
            });
            return;
        }
        let output = ends("worker_panic_exits_without_waiting_for_the_logger", CHILD);
        assert!(String::from_utf8_lossy(&output.stderr).contains("failed in a worker"));
    }

    #[test]
    fn disk_options_are_whole_decimal_gb_in_any_order() {
        let parse = |text: &str| options(text.split_whitespace().map(OsString::from));
        let defaults = parse("folder 0").unwrap();
        assert_eq!((defaults.max, defaults.reserve), (50 * GB, 5 * GB));
        assert_eq!(defaults.project, 10 * GB);
        assert_eq!(defaults.project_changes, 1_000_000);
        assert_eq!(
            parse("folder 0 --project-changes 2000000")
                .unwrap()
                .project_changes,
            2_000_000
        );
        assert_eq!(defaults.project_connections, 8);
        assert_eq!(
            parse("folder 0 --project-connections 3")
                .unwrap()
                .project_connections,
            3
        );
        let custom =
            parse("folder 0 --project-gb 3 --reserve-gb 0 --key-file secret --max-gb 7").unwrap();
        assert_eq!((custom.max, custom.reserve), (7 * GB, 0));
        assert_eq!(custom.project, 3 * GB);
        assert_eq!(custom.key, Some("secret".into()));
        for bad in [
            "--direct --direct",
            "--direct-lookup none",
            "--direct --direct-lookup unknown",
            "--direct --direct-lookup none --direct-lookup iroh",
            "--max-gb -1",
            "--reserve-gb",
            "--max-gb 18446744074",
            "--reserve-gb 1 --reserve-gb 2",
            "--project-gb 1 --project-gb 3",
            "--project-gb 1.2",
            "--project-connections -1",
            "--project-connections 1 --project-connections 2",
            "--project-changes -1",
            "--project-changes 1 --project-changes 2",
            "--wrong 1",
        ] {
            assert!(parse(&format!("folder 0 {bad}")).is_err());
        }
    }
}
