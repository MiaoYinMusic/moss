//! Loads plugins the way the app does and prints one line about each.
//!
//! A plugin that crashes or hangs only costs its own line. Nothing is audible: no
//! audio device is opened.

use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use std::{env, fmt, thread};

use moss_audio_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use moss_plugin_host::{
    AudioConfig, PluginError, PluginKind, PluginProcess, Timing, make_realtime, scan_bundle,
    wait_for,
};

const USAGE: &str = "usage: plugin-probe [--editor] <bundle.vst3|bundle.clap>...";

const SCAN_TIMEOUT: Duration = Duration::from_secs(30);
const LOADING_TIMEOUT: Duration = Duration::from_secs(60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

const CONFIG: AudioConfig = AudioConfig {
    sample_rate: 48_000.0,
    buffer_frames: BLOCK as u32,
};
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

const NAME_WIDTH: usize = 24;

/// What is known about a plugin so far. Every field is a column of the output.
#[derive(Default)]
struct Row {
    kind: Option<PluginKind>,
    latency: Option<u32>,
    peak: Option<f32>,
    timing: Option<Timing>,
    /// Size of the state before and after loading it.
    state: Option<(usize, usize)>,
    editor: bool,
}

fn main() -> ExitCode {
    moss_plugin_host::run_child_if_requested();

    let (mut with_editor, mut bundles) = (false, Vec::new());
    for argument in env::args_os().skip(1) {
        match argument.to_str() {
            Some("--editor") => with_editor = true,
            Some(flag) if flag.starts_with('-') => return misuse(),
            _ => bundles.push(PathBuf::from(argument)),
        }
    }
    if bundles.is_empty() {
        return misuse();
    }
    println!(
        "{:NAME_WIDTH$}  kind        latency  peak dBFS  plugin load  overhead mean/max us  \
         late  state bytes        editor  result",
        "plugin"
    );
    for bundle in &bundles {
        let mut row = Row::default();
        let result = probe(bundle, with_editor, &mut row);
        let name = bundle.file_stem().unwrap_or_default().to_string_lossy();
        let result = result.map_or_else(|error| error, |()| "ok".to_owned());
        println!("{name:NAME_WIDTH$.NAME_WIDTH$}  {row}  {result}");
    }
    ExitCode::SUCCESS
}

fn misuse() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

impl fmt::Display for Row {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn text<T>(value: Option<T>, show: impl Fn(T) -> String) -> String {
            value.map_or("-".to_owned(), show)
        }
        let load = |timing: Timing| {
            let load = timing.plugin.div_duration_f64(BLOCK_DURATION);
            format!("{:.2} %", load * 100.0)
        };
        let overhead = |timing: Timing| {
            let micros = |time: Duration| time.as_secs_f64() * 1e6;
            let (mean, worst) = (timing.overhead, timing.worst_overhead);
            format!("{:.0} / {:.0}", micros(mean), micros(worst))
        };
        write!(
            f,
            "{:10}  {:7}  {:9}  {:11}  {:21}  {:4}  {:17}  {:6}",
            text(self.kind, |kind| format!("{kind:?}")),
            text(self.latency, |latency| latency.to_string()),
            text(self.peak, |peak| format!("{:.1}", 20.0 * peak.log10())),
            text(self.timing, load),
            text(self.timing, overhead),
            text(self.timing, |timing| timing.late.to_string()),
            text(self.state, |(first, second)| format!("{first} > {second}")),
            if self.editor { "ok" } else { "-" },
        )
    }
}

fn probe(bundle: &Path, with_editor: bool, row: &mut Row) -> Result<(), String> {
    let plugins = scan_bundle(bundle, SCAN_TIMEOUT).map_err(|e| e.to_string())?;
    let info = plugins.first().ok_or("the bundle contains no plugin")?;
    row.kind = Some(info.kind());

    let loading = PluginProcess::load(info, CONFIG);
    let (plugin, mut processor) = request("loading", loading, LOADING_TIMEOUT)?;
    row.latency = Some(plugin.latency());

    // The audio keeps running during the rest, as in the app.
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        let audio = scope.spawn(|| play(&mut *processor, info.kind(), &stop));
        thread::sleep(Duration::from_secs_f64(MEASURED));
        row.timing = Some(plugin.timing());
        let result = check_requests(&plugin, with_editor, row);
        stop.store(true, Ordering::Relaxed);
        row.peak = audio.join().ok();
        result
    })
}

fn check_requests(plugin: &PluginProcess, with_editor: bool, row: &mut Row) -> Result<(), String> {
    let save = || request("saving", plugin.save_state(), REQUEST_TIMEOUT);
    let first = save()?;
    let size = first.len();
    request("restoring", plugin.load_state(first), REQUEST_TIMEOUT)?;
    thread::sleep(Duration::from_millis(300));
    row.state = Some((size, save()?.len()));
    if !with_editor {
        return Ok(());
    }
    // Twice, because some plugins do not survive that.
    for _ in 0..2 {
        request("the editor", plugin.open_editor(), REQUEST_TIMEOUT)?;
        thread::sleep(Duration::from_secs(1));
        request("closing", plugin.close_editor(), REQUEST_TIMEOUT)?;
    }
    // Some crash only now.
    request("the end", plugin.save_state(), REQUEST_TIMEOUT)?;
    row.editor = true;
    Ok(())
}

fn request<T>(
    name: &str,
    future: impl Future<Output = Result<T, PluginError>>,
    timeout: Duration,
) -> Result<T, String> {
    match wait_for(future, timeout) {
        Some(result) => result.map_err(|error| format!("{name}: {error}")),
        None => Err(format!("{name}: no answer in {timeout:?}")),
    }
}

/// Calls the processor in real time, as a sound card would, and returns the
/// highest level. Infinite if there was an invalid sample.
fn play(processor: &mut dyn AudioProcessor, kind: PluginKind, stop: &AtomicBool) -> f32 {
    make_realtime(BLOCK_DURATION);
    let mut peak = 0.0f32;
    let mut next_block = Instant::now();
    for index in 0.. {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        for sample in render(processor, kind, index, next_block + BLOCK_DURATION) {
            // `max` ignores NaN, which is as bad as an infinite sample.
            peak = peak.max(if sample.is_nan() {
                f32::INFINITY
            } else {
                sample.abs()
            });
        }
        next_block += BLOCK_DURATION;
        thread::sleep(next_block.saturating_duration_since(Instant::now()));
    }
    peak
}

fn block_at(seconds: f64) -> usize {
    (seconds * CONFIG.sample_rate) as usize / BLOCK
}

/// Renders block number `index` of the test signal. Returns both channels.
fn render(
    processor: &mut dyn AudioProcessor,
    kind: PluginKind,
    index: usize,
    deadline: Instant,
) -> impl Iterator<Item = f32> {
    let start = index * BLOCK;
    let seconds = start as f64 / CONFIG.sample_rate;
    let transport = Transport {
        playing: true,
        bpm: BPM,
        position_beats: seconds * BPM / 60.0,
        time_signature: (4, 4),
        bar_start_beats: (seconds * BPM / 240.0).floor() * 4.0,
        bar: (seconds * BPM / 240.0) as i32,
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
                let phase = (start + i) as f64 / CONFIG.sample_rate * SINE_HZ * TAU;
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
    processor.process(
        &transport,
        notes.as_slice(),
        deadline,
        &mut left,
        &mut right,
    );
    left.into_iter().chain(right)
}
