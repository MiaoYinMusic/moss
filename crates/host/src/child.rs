//! Runs this program again as a child process and collects what it reports.
//!
//! The child loads plugins, and plugins print to stdout, crash, hang, and start
//! helper processes that inherit the child's file descriptors. Reports are
//! therefore marked and escaped, and the parent never waits for anything but
//! the child itself.

use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::parent_id;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// Starts every line that is a report rather than plugin chatter.
const MARKER: &str = "@moss-child";

const POLL_INTERVAL: Duration = Duration::from_millis(20);

const PARENT_CHECK_INTERVAL: Duration = Duration::from_millis(500);
/// The process that adopts orphans.
const LAUNCHD: u32 = 1;

/// Chatter without a line break is discarded beyond this many bytes.
const MAX_LINE: usize = 1 << 20;

/// In the child: ends this process soon after the parent is gone. Call it before
/// loading a plugin. If the app quits or crashes during a scan, nobody is left
/// to enforce the timeout, and a plugin that hangs would stay behind for good.
pub fn exit_with_parent() {
    unsafe extern "C" {
        fn _exit(status: i32) -> !;
    }
    thread::spawn(|| {
        while parent_id() != LAUNCHD {
            thread::sleep(PARENT_CHECK_INTERVAL);
        }
        // SAFETY: always allowed. `exit` would run the plugin's destructors,
        // which can hang as well.
        unsafe { _exit(1) }
    });
}

/// In the child: sends one record to the parent.
pub fn report(fields: &[&str]) {
    // A plugin may have left stdout in the middle of a line.
    let line = format!("\n{}\n", encode(fields));
    let mut stdout = io::stdout().lock();
    // Failure means that the parent is gone, and with it the need to report.
    let _ = stdout
        .write_all(line.as_bytes())
        .and_then(|()| stdout.flush());
}

#[derive(Debug)]
pub struct Outcome {
    /// What the child sent with [`report`], also if it crashed or was killed
    /// afterwards.
    pub records: Vec<Vec<String>>,
    /// `None` if the child ran out of time and was killed.
    pub status: Option<ExitStatus>,
}

/// In the parent: runs `command` until it exits or `timeout` has passed. Blocks.
/// Either way the child is gone and reaped afterwards.
pub fn run(command: Command, timeout: Duration) -> io::Result<Outcome> {
    run_with_stderr(command, timeout, Stdio::null(), &AtomicBool::new(false))
}
pub fn run_with_stderr(
    mut command: Command,
    timeout: Duration,
    stderr: Stdio,
    cancelled: &AtomicBool,
) -> io::Result<Outcome> {
    // A socket pair rather than a pipe, because it supports read timeouts.
    // Waiting for end-of-file would not do: a helper process started by a plugin
    // can keep the other end open forever.
    let (mut reader, writer) = UnixStream::pair()?;
    reader.set_read_timeout(Some(POLL_INTERVAL))?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(OwnedFd::from(writer))
        .stderr(stderr)
        .spawn()?;
    // `command` still owns our copy of the child's end.
    drop(command);

    let deadline = Instant::now() + timeout;
    let mut lines = LineReader::default();
    let mut chunk = vec![0; 64 * 1024];
    loop {
        // Asked before reading, so that "exited and nothing left to read" means
        // that everything the child wrote has arrived.
        let status = child.try_wait()?;
        let received = match reader.read(&mut chunk) {
            Ok(0) => {
                // The child closed stdout but may still be running.
                thread::sleep(POLL_INTERVAL);
                0
            }
            Ok(count) => count,
            Err(_) => 0,
        };
        lines.push(&chunk[..received]);

        let out_of_time = Instant::now() >= deadline || cancelled.load(Ordering::Relaxed);
        if status.is_some() && (received == 0 || out_of_time) {
            return Ok(Outcome {
                records: lines.records,
                status,
            });
        }
        if out_of_time {
            child.kill()?;
            child.wait()?;
            return Ok(Outcome {
                records: lines.records,
                status: None,
            });
        }
    }
}

/// Picks the records out of a stream of arbitrary bytes.
#[derive(Default)]
struct LineReader {
    records: Vec<Vec<String>>,
    partial: Vec<u8>,
}

impl LineReader {
    fn push(&mut self, bytes: &[u8]) {
        for piece in bytes.split_inclusive(|b| *b == b'\n') {
            self.partial.extend_from_slice(piece);
            if let Some(line) = self.partial.strip_suffix(b"\n") {
                self.records.extend(decode(line));
                self.partial.clear();
            } else if self.partial.len() > MAX_LINE {
                self.partial.clear();
            }
        }
    }
}

fn encode(fields: &[&str]) -> String {
    let mut line = MARKER.to_owned();
    for field in fields {
        line.push('\t');
        for c in field.chars() {
            match c {
                '\\' => line.push_str("\\\\"),
                '\t' => line.push_str("\\t"),
                '\n' => line.push_str("\\n"),
                _ => line.push(c),
            }
        }
    }
    line
}

/// Returns `None` if `line` is not a record.
fn decode(line: &[u8]) -> Option<Vec<String>> {
    let fields = std::str::from_utf8(line).ok()?.strip_prefix(MARKER)?;
    fields
        .strip_prefix('\t')?
        .split('\t')
        .map(unescape)
        .collect()
}

fn unescape(field: &str) -> Option<String> {
    let mut text = String::with_capacity(field.len());
    let mut chars = field.chars();
    while let Some(c) = chars.next() {
        text.push(match c {
            '\\' => match chars.next()? {
                '\\' => '\\',
                't' => '\t',
                'n' => '\n',
                _ => return None,
            },
            _ => c,
        });
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn records_survive_special_characters() {
        let fields = ["a\tb", "c\nd\r", "\\t \\\\", "Überhall 音源", ""];
        let line = encode(&fields);
        assert!(!line.contains('\n'));
        assert_eq!(decode(line.as_bytes()).unwrap(), fields);
    }

    #[test]
    fn chatter_is_ignored() {
        let mut lines = LineReader::default();
        let record = encode(&["x"]);
        lines.push(b"hello\n\xff\xfe\n");
        lines.push(format!("not {record}\n{MARKER}\n{MARKER}\tbad \\escape\n").as_bytes());
        assert!(lines.records.is_empty());
        // A record split across two reads.
        let (start, end) = record.split_at(5);
        lines.push(start.as_bytes());
        lines.push(format!("{end}\n").as_bytes());
        assert_eq!(lines.records, [["x"]]);
    }

    #[test]
    fn large_output_does_not_block_the_child() {
        let script = format!("head -c 3000000 /dev/zero; printf '\\n{MARKER}\\tend\\n'");
        let outcome = run(shell(&script), Duration::from_secs(20)).unwrap();
        assert!(outcome.status.unwrap().success());
        assert_eq!(outcome.records, [["end"]]);
    }

    #[test]
    fn a_grandchild_holding_stdout_does_not_block_the_parent() {
        let start = Instant::now();
        let script = format!("sleep 5 & printf '{MARKER}\\tend\\n'");
        let outcome = run(shell(&script), Duration::from_secs(20)).unwrap();
        assert!(outcome.status.unwrap().success());
        assert_eq!(outcome.records, [["end"]]);
        assert!(start.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn cancelling_a_scan_reaps_the_child_before_the_timeout() {
        let start = Instant::now();
        let outcome = run_with_stderr(
            shell("exec sleep 15"),
            Duration::from_secs(10),
            Stdio::null(),
            &AtomicBool::new(true),
        )
        .unwrap();
        assert!(outcome.status.is_none());
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_hanging_child_is_killed() {
        let start = Instant::now();
        let script = format!("printf '{MARKER}\\tstart\\n'; exec sleep 30");
        let outcome = run(shell(&script), Duration::from_millis(300)).unwrap();
        assert!(outcome.status.is_none());
        assert_eq!(outcome.records, [["start"]]);
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
