use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::{env, fs, io, thread};

#[cfg(target_os = "linux")]
#[path = "../isolation.rs"]
mod isolation;

const GB: u64 = 1_000_000_000;
const USAGE: &str = "Usage: moss-server <folder> <port or IP:port> [--key-file <file>] [--max-gb <n>] [--reserve-gb <n>] [--project-gb <n>] [--project-changes <n>] [--project-connections <n>]
       moss-server --check <IP:port>
Defaults are 50 GB for the folder, 5 GB kept free, and 10 GB, 1,000,000 changes and 8 connections (1–31) per project.
The check waits up to 5 seconds for a protocol 2 reply.";

struct Options {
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
    let usage = || io::Error::other(USAGE);
    let folder = args.next().ok_or_else(usage)?.into();
    let address = args
        .next()
        .and_then(|s| s.into_string().ok())
        .ok_or_else(usage)?;
    let (mut key, mut max, mut reserve, mut project) = (None, None, None, None);
    let mut connections = None;
    let mut changes = None;
    while let Some(flag) = args.next() {
        let value = args.next().ok_or_else(usage)?;
        let bytes = || value.to_str()?.parse::<u64>().ok()?.checked_mul(GB);
        match flag.to_str() {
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
    Ok(Options {
        folder,
        address,
        key,
        max: max.unwrap_or(50 * GB),
        project: project.unwrap_or(10 * GB),
        project_changes: changes.unwrap_or(moss_sync::Server::DEFAULT_PROJECT_CHANGES),
        project_connections: connections.unwrap_or(moss_sync::Server::DEFAULT_PROJECT_CONNECTIONS),
        reserve: reserve.unwrap_or(5 * GB),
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

fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|s| s == "--check") {
        args.next();
        let address = args
            .next()
            .filter(|_| args.next().is_none())
            .and_then(|s| s.to_str()?.parse().ok())
            .ok_or_else(|| io::Error::other("Usage: moss-server --check <IP:port>"))?;
        moss_sync::check_listener(address).map_err(|_| {
            io::Error::other(format!(
                "No protocol 2 answer from {address}. Check the sharing server and port."
            ))
        })?;
        println!("Moss sharing server ready at {address}.");
        return Ok(());
    }
    let args = options(args)?;
    let key = if let Some(path) = args.key {
        let text = fs::read_to_string(path)
            .map_err(|e| io::Error::other(format!("Check the server key file. {e}")))?;
        Some(moss_sync::parse_key(&text).map_err(io::Error::other)?)
    } else {
        None
    };
    #[cfg(target_os = "linux")]
    {
        fs::create_dir_all(&args.folder)?;
        isolation::restrict_files(&args.folder).map_err(|e| {
            io::Error::other(format!("Cannot apply Landlock to the server folder. {e}"))
        })?;
    }
    let server = moss_sync::Server::start_with_quotas(
        args.folder,
        args.address,
        key,
        args.max,
        args.reserve,
        moss_sync::ProjectLimits {
            bytes: args.project,
            connections: args.project_connections,
            changes: args.project_changes,
        },
    )?;
    #[cfg(target_os = "linux")]
    isolation::restrict_calls()
        .map_err(|e| io::Error::other(format!("Cannot apply the server's seccomp filter. {e}")))?;
    println!("Moss listening on {}", server.address());
    loop {
        thread::park();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
