//! Loads plugins the way the app does and prints one line about each.
//!
//! Every plugin gets its own child process, so one that crashes or hangs only
//! costs its own line. Nothing is audible: no audio device is opened.

use std::collections::HashMap;
use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use std::{env, io};

use loindaw_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use loindaw_host::{AudioConfig, Plugin, PluginKind, child, scan_bundle};
use objc2::MainThreadMarker;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSEventMask, NSWindow};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSThread};

const USAGE: &str = "usage: plugin-probe [--editor] <bundle.vst3>...";

/// Marks the child processes of this program.
const CHILD_FLAG: &str = "--child";
const CHILD_TIMEOUT: Duration = Duration::from_secs(60);
const SCAN_TIMEOUT: Duration = Duration::from_secs(30);

const SAMPLE_RATE: f64 = 48_000.0;
const MIDDLE_C: u8 = 60;
const BLOCK: usize = 256;
const BLOCK_DURATION: Duration = Duration::from_nanos(BLOCK as u64 * 1_000_000_000 / 48_000);
const BPM: f64 = 120.0;
/// What an effect gets to process: 440 Hz at -12 dBFS.
const SINE_HZ: f64 = 440.0;
const SINE_AMPLITUDE: f64 = 0.251_189;
/// When an instrument gets a note, and how long it is measured, in seconds.
/// Some load their sound in the background, so the note does not come at once.
const NOTE_ON: f64 = 0.5;
const NOTE_OFF: f64 = 1.5;
const MEASURED: f64 = 2.5;

/// Name and width of the columns after the plugin's name.
const COLUMNS: [(&str, usize); 7] = [
    ("kind", 10),
    ("latency", 7),
    ("peak dBFS", 9),
    ("avg load", 8),
    ("max load", 8),
    ("state bytes", 17),
    ("editor", 18),
];
const NAME_WIDTH: usize = 24;

fn main() -> ExitCode {
    loindaw_host::run_scan_child_if_requested();

    let (mut is_child, mut with_editor, mut bundles) = (false, false, Vec::new());
    for argument in env::args_os().skip(1) {
        match argument.to_str() {
            Some(CHILD_FLAG) => is_child = true,
            Some("--editor") => with_editor = true,
            Some(flag) if flag.starts_with('-') => return misuse(),
            _ => bundles.push(PathBuf::from(argument)),
        }
    }
    let Some(first) = bundles.first() else {
        return misuse();
    };
    if is_child {
        child::exit_with_parent();
        if let Err(error) = probe(first, with_editor) {
            child::report(&["error", &error]);
        }
        return ExitCode::SUCCESS;
    }
    print!("{:NAME_WIDTH$}", "plugin");
    for (name, width) in COLUMNS {
        print!("  {name:width$}");
    }
    println!("  result");
    for bundle in &bundles {
        print_row(bundle, with_editor);
    }
    ExitCode::SUCCESS
}

fn misuse() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn print_row(bundle: &Path, with_editor: bool) {
    let name = bundle.file_stem().unwrap_or_default().to_string_lossy();
    let (values, result) = match run_child(bundle, with_editor) {
        Ok(outcome) => {
            let values: HashMap<String, String> = outcome
                .records
                .into_iter()
                .filter_map(|record| <[String; 2]>::try_from(record).ok())
                .map(|[column, value]| (column, value))
                .collect();
            let stage = values.get("stage").map_or("start", String::as_str);
            let result = match (values.get("error"), outcome.status) {
                (Some(error), _) => error.clone(),
                (None, None) => format!("timed out during {stage}"),
                (None, Some(status)) if status.success() => "ok".into(),
                (None, Some(status)) => format!("crashed during {stage}: {status}"),
            };
            (values, result)
        }
        Err(error) => (HashMap::new(), format!("could not be started: {error}")),
    };
    print!("{name:NAME_WIDTH$.NAME_WIDTH$}");
    for (column, width) in COLUMNS {
        let value = values.get(column).map_or("-", String::as_str);
        print!("  {value:width$}");
    }
    println!("  {result}");
}

fn run_child(bundle: &Path, with_editor: bool) -> io::Result<child::Outcome> {
    let mut command = Command::new(env::current_exe()?);
    command.arg(CHILD_FLAG).arg(bundle);
    if with_editor {
        command.arg("--editor");
    }
    child::run(command, CHILD_TIMEOUT)
}

/// Runs in the child. Reports the values of the columns as they become known.
fn probe(bundle: &Path, with_editor: bool) -> Result<(), String> {
    child::report(&["stage", "scan"]);
    let plugins = scan_bundle(bundle, SCAN_TIMEOUT).map_err(|e| e.to_string())?;
    let info = plugins.first().ok_or("the bundle contains no plugin")?;
    child::report(&["kind", &format!("{:?}", info.kind())]);

    let main_loop = MainLoop::new();
    child::report(&["stage", "loading"]);
    let config = AudioConfig {
        sample_rate: SAMPLE_RATE,
    };
    let (plugin, processor) = Plugin::load(info, config).map_err(|e| e.to_string())?;
    child::report(&["latency", &plugin.latency().to_string()]);

    child::report(&["stage", "processing"]);
    let audio = AudioThread::start(processor, info.kind());
    let measurement = loop {
        main_loop.run_once(Some(&plugin));
        if let Some(measurement) = audio.measurement.get() {
            break *measurement;
        }
        if audio.thread.is_finished() {
            return Err("the audio thread panicked".into());
        }
    };
    let average = measurement.total / block_at(MEASURED) as u32;
    let peak = 20.0 * measurement.peak.log10();
    child::report(&["peak dBFS", &format!("{peak:.1}")]);
    child::report(&["avg load", &percent_of_real_time(average)]);
    child::report(&["max load", &percent_of_real_time(measurement.slowest)]);

    child::report(&["stage", "saving and loading state"]);
    let state = check_state(&plugin, &main_loop).unwrap_or_else(|e| e.to_string());
    child::report(&["state bytes", &state]);

    if with_editor {
        child::report(&["stage", "showing the editor"]);
        let editor = check_editor(&plugin, &main_loop).unwrap_or_else(|e| e);
        child::report(&["editor", &editor]);
    }

    child::report(&["stage", "teardown"]);
    let processor = audio.stop()?;
    drop(plugin);
    drop(processor);
    // Lets the plugin finish what it queued on the main thread.
    main_loop.run_for(Duration::from_millis(100), None);
    loindaw_host::shutdown();
    Ok(())
}

fn percent_of_real_time(time: Duration) -> String {
    format!("{:.2} %", time.div_duration_f64(BLOCK_DURATION) * 100.0)
}

/// Saves, loads and saves again. The audio thread keeps running, as in the app.
fn check_state(plugin: &Plugin, main_loop: &MainLoop) -> Result<String, loindaw_host::HostError> {
    let first = plugin.save_state()?;
    plugin.load_state(&first)?;
    main_loop.run_for(Duration::from_millis(300), Some(plugin));
    let second = plugin.save_state()?;
    Ok(format!("{} > {}", first.len(), second.len()))
}

/// Opens the editor twice: once to close it like the user does, and once to
/// close it like the app does.
fn check_editor(plugin: &Plugin, main_loop: &MainLoop) -> Result<String, String> {
    plugin.open_editor().map_err(|e| e.to_string())?;
    main_loop.run_for(Duration::from_secs(1), Some(plugin));
    let window = main_loop
        .window(&plugin.info().name)
        .ok_or("no visible window")?;
    let size = window.contentRectForFrameRect(window.frame()).size;
    window.performClose(None);
    main_loop.run_for(Duration::from_millis(200), Some(plugin));
    if plugin.is_editor_open() || window.isVisible() {
        return Err("did not close".into());
    }
    plugin
        .open_editor()
        .map_err(|e| format!("reopening: {e}"))?;
    main_loop.run_for(Duration::from_millis(300), Some(plugin));
    plugin.close_editor();
    main_loop.run_for(Duration::from_millis(100), Some(plugin));
    let resizable = if window.isResizable() {
        ", resizable"
    } else {
        ""
    };
    Ok(format!("{}x{}{resizable}", size.width, size.height))
}

/// The AppKit event loop, which some plugins need to finish loading.
struct MainLoop {
    app: Retained<NSApplication>,
}

impl MainLoop {
    fn new() -> Self {
        let main_thread = MainThreadMarker::new().expect("main() runs on the main thread");
        let app = NSApplication::sharedApplication(main_thread);
        // Shows windows, but no Dock icon.
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();
        Self { app }
    }

    /// Handles events for one sixtieth of a second, then lets the plugin work.
    fn run_once(&self, plugin: Option<&Plugin>) {
        autoreleasepool(|_| {
            let until = NSDate::dateWithTimeIntervalSinceNow(1.0 / 60.0);
            // SAFETY: the run loop mode is a constant.
            let mode = unsafe { NSDefaultRunLoopMode };
            while let Some(event) = self.app.nextEventMatchingMask_untilDate_inMode_dequeue(
                NSEventMask::Any,
                Some(&until),
                mode,
                true,
            ) {
                self.app.sendEvent(&event);
            }
            if let Some(plugin) = plugin {
                plugin.idle();
            }
        });
    }

    fn run_for(&self, duration: Duration, plugin: Option<&Plugin>) {
        let end = Instant::now() + duration;
        while Instant::now() < end {
            self.run_once(plugin);
        }
    }

    fn window(&self, title: &str) -> Option<Retained<NSWindow>> {
        let windows = self.app.windows();
        windows
            .iter()
            .find(|w| w.isVisible() && w.title().to_string() == title)
    }
}

/// Calls a processor in real time, as a sound card would.
struct AudioThread {
    thread: JoinHandle<Box<dyn AudioProcessor>>,
    /// Set after [`MEASURED`] seconds. The thread keeps running.
    measurement: Arc<OnceLock<Measurement>>,
    stop: Arc<AtomicBool>,
}

#[derive(Clone, Copy, Default)]
struct Measurement {
    /// Highest absolute sample value. Infinite if there was an invalid one.
    peak: f32,
    /// Time spent in `process`, in total and for the slowest block.
    total: Duration,
    slowest: Duration,
}

impl AudioThread {
    fn start(mut processor: Box<dyn AudioProcessor>, kind: PluginKind) -> Self {
        let published = Arc::new(OnceLock::new());
        let stop = Arc::new(AtomicBool::new(false));
        let thread = thread::spawn({
            let (published, stop) = (published.clone(), stop.clone());
            move || {
                // Not a real-time thread, but enough to measure the plugin rather
                // than the other programs on this Mac.
                NSThread::setThreadPriority_class(1.0);
                let mut measurement = Measurement::default();
                let mut next_block = Instant::now();
                for index in 0.. {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    if index == block_at(MEASURED) {
                        let _ = published.set(measurement);
                    }
                    render(&mut *processor, kind, index, &mut measurement);
                    next_block += BLOCK_DURATION;
                    thread::sleep(next_block.saturating_duration_since(Instant::now()));
                }
                processor
            }
        });
        Self {
            thread,
            measurement: published,
            stop,
        }
    }

    fn stop(self) -> Result<Box<dyn AudioProcessor>, String> {
        self.stop.store(true, Ordering::Relaxed);
        self.thread
            .join()
            .map_err(|_| "the audio thread panicked".into())
    }
}

fn block_at(seconds: f64) -> usize {
    (seconds * SAMPLE_RATE) as usize / BLOCK
}

/// Renders block number `index` of the test signal.
fn render(
    processor: &mut dyn AudioProcessor,
    kind: PluginKind,
    index: usize,
    measurement: &mut Measurement,
) {
    let start = index * BLOCK;
    let seconds = start as f64 / SAMPLE_RATE;
    let transport = Transport {
        playing: true,
        bpm: BPM,
        position_beats: seconds * BPM / 60.0,
        position_samples: start as i64,
        continuous_samples: start as i64,
        loop_beats: None,
    };
    let mut left = [0.0; BLOCK];
    let mut note = None;
    match kind {
        PluginKind::Instrument if index == block_at(NOTE_ON) => {
            note = Some(NoteKind::On { velocity: 0.8 });
        }
        PluginKind::Instrument if index == block_at(NOTE_OFF) => note = Some(NoteKind::Off),
        PluginKind::Instrument => {}
        PluginKind::Effect => {
            for (i, sample) in left.iter_mut().enumerate() {
                let phase = (start + i) as f64 / SAMPLE_RATE * SINE_HZ * TAU;
                *sample = (phase.sin() * SINE_AMPLITUDE) as f32;
            }
        }
    }
    let mut right = left;
    let notes = note.map(|kind| NoteEvent {
        offset: 0,
        key: MIDDLE_C,
        kind,
    });

    let before = Instant::now();
    processor.process(&transport, notes.as_slice(), &mut left, &mut right);
    let elapsed = before.elapsed();

    measurement.total += elapsed;
    measurement.slowest = measurement.slowest.max(elapsed);
    for sample in left.iter().chain(&right) {
        // `max` ignores NaN, which is as bad as an infinite sample.
        let level = if sample.is_nan() {
            f32::INFINITY
        } else {
            sample.abs()
        };
        measurement.peak = measurement.peak.max(level);
    }
}
