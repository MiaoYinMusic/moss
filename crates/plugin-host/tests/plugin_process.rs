//! Loads our own test components and selected Apple units into real plug-in processes.
//!
//! Not a normal test binary: it starts itself as a plugin process, which must
//! happen first in `main`. The timing tests run before the other children start.

#[path = "../../test-support/timing.rs"]
mod timing;

use std::io::{BufRead, BufReader};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant, SystemTime};
use std::{env, fs, thread};

use moss_audio_engine::{
    AudioProcessor, AudioThreadGuard, CheckedAllocator, NoteEvent, NoteKind, Transport,
    allocation_violations,
};

use moss_plugin_host::{AudioConfig, Health, PluginError, PluginInfo, PluginProcess, wait_for};
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication};

#[global_allocator]
static ALLOCATOR: CheckedAllocator = CheckedAllocator;

const CONFIG: AudioConfig = AudioConfig {
    sample_rate: 48_000.0,
    buffer_frames: 256,
};
const FRAMES: usize = 256;
/// What the engine would allow for a block of 256 frames.
const BLOCK_TIME: Duration = Duration::from_millis(4);
/// More than any step takes on a busy machine.
const LONG: Duration = Duration::from_secs(30);

// See `examples/misbehaving.rs`.
const OBEDIENT: usize = 0;
const HANGS_WHILE_LOADING: usize = 1;
const DIES_WHILE_LOADING: usize = 2;
const REFUSES_TO_LOAD: usize = 3;
const LOADS_LATER: usize = 4;
const OCTAVE: usize = 5;
const HEARS_NOTES: usize = 6;
const DRAWS_TEXT: usize = 7;
const WANTS_A_DOCK_ICON: usize = 8;
const WORK_IN_SET_STATE: u8 = b'w';
const WAIT_WITHOUT_BLOCK: u8 = b'i';
const DIE_IN_PROCESS: u8 = 0;
const HANG_IN_PROCESS: u8 = 1;
const STALL_IN_PROCESS: u8 = 2;
const WAIT_FOR_RELEASE: u8 = 3;
const REFUSE_IN_PROCESS: u8 = 4;

const APP_FLAG: &str = "--app-that-gets-killed";
const UPDATED_APP_FLAG: &str = "--app-that-gets-updated";

/// A name, and what to run.
type Test = (&'static str, fn(&Plugins));

mod audio_units;

fn main() -> ExitCode {
    if env::var_os("MOSS_PLUGIN_PROCESS").as_deref() == Some(std::ffi::OsStr::new("au")) {
        audio_units::register();
    }
    moss_plugin_host::run_child_if_requested();
    let mut arguments = env::args().skip(1);
    match arguments.next().as_deref() {
        Some(APP_FLAG) => be_an_app_that_gets_killed(Path::new(&arguments.next().unwrap())),
        Some(UPDATED_APP_FLAG) => {
            be_an_app_that_gets_updated(Path::new(&arguments.next().unwrap()));
            return ExitCode::SUCCESS;
        }
        _ => {}
    }

    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let bundle = create_bundle(folder);
    let log = folder.join("plugin.log");
    fs::write(&log, "").unwrap();
    // SAFETY: no other thread is running yet.
    unsafe {
        env::set_var("MOSS_TEST_LOG", &log);
        env::set_var("MOSS_TEST_HIDDEN_EDITOR", "1");
    }
    let scanned = moss_plugin_host::scan_bundle(&bundle, LONG).unwrap();
    assert_eq!(scanned.len(), 9);
    let plugins = Arc::new(Plugins {
        infos: scanned,
        log,
    });

    // Run cancellation alone so every new child belongs to this load.
    // The next two tests infer background loading from the child's CPU
    // time. Starting all other children at once can starve its worker.
    let first: [Test; _] = [
        ("loading can be cancelled", loading_can_be_cancelled),
        ("a render waits for sounds", a_render_waits_for_sounds),
        (
            "settings wait until sounds are loaded",
            settings_wait_until_sounds_are_loaded,
        ),
    ];
    let tests: [Test; _] = [
        ("in-process AU registration", audio_units::fixture),
        ("Apple Audio Units", audio_units::apple),
        ("plug-ins speak English", audio_units::plugins_speak_english),
        (
            "a plug-in that plays is in a workgroup",
            audio_units::a_playing_plugin_is_in_a_workgroup,
        ),
        (
            "a wrapped view fills its window",
            audio_units::a_wrapped_view_fills_its_window,
        ),
        ("parameter requests and edits", parameter_requests),
        ("sample accurate automation", automation),
        ("window gestures", gestures),
        (
            "a knob of the window needs no blocks",
            a_knob_of_the_window_needs_no_blocks,
        ),
        ("mapped controllers and reset", controllers_and_reset),
        ("offline rendering and failure", offline_rendering),
        ("a note effect sends notes", a_note_effect_sends_notes),
        (
            "a refused release comes again",
            a_refused_release_comes_again,
        ),
        (
            "notes of a late or dead note effect end",
            notes_of_a_late_or_dead_effect_end,
        ),
        ("a render passes notes on", a_render_passes_notes_on),
        ("a busy unit passes notes on", a_busy_unit_passes_notes_on),
        (
            "settings do not wait for ever",
            settings_do_not_wait_for_ever,
        ),
        ("sound and state go through", sound_and_state_go_through),
        ("the editor opens and closes", the_editor_opens_and_closes),
        (
            "Space in a drawn text box only types",
            space_in_a_drawn_text_box_only_types,
        ),
        (
            "a plug-in gets no Dock icon of its own",
            a_plugin_gets_no_dock_icon,
        ),
        ("Qt takes no Dock icon", qt_takes_no_dock_icon),
        (
            "a dying plugin only falls silent",
            a_dying_plugin_falls_silent,
        ),
        (
            "a hanging audio thread is left",
            a_hanging_audio_thread_is_left,
        ),
        (
            "a knob that hangs without a block is noticed",
            a_knob_that_hangs_without_a_block_is_noticed,
        ),
        (
            "a copy of a dead plugin changes nothing",
            a_copy_of_a_dead_plugin_changes_nothing,
        ),
        ("a late plugin catches up", a_late_plugin_catches_up),
        (
            "a sound that is fetched late is heard",
            a_sound_that_is_fetched_late_is_heard,
        ),
        (
            "a plugin without time is left alone",
            a_plugin_without_time_is_left_alone,
        ),
        ("a pause is not hanging", a_pause_is_not_hanging),
        (
            "a hanging main thread keeps sounding",
            a_hanging_main_thread,
        ),
        ("a dialog is not hanging", a_dialog_is_not_hanging),
        ("failed loads say why", failed_loads_say_why),
        ("dropping closes the plugin", dropping_closes_the_plugin),
        ("plugins end with the app", plugins_end_with_the_app),
        ("an updated app is refused", an_updated_app_is_refused),
    ];
    let mut all_passed = true;
    let mut report = |name: &str, passed: bool| {
        println!("test {name} ... {}", if passed { "ok" } else { "FAILED" });
        all_passed &= passed;
    };
    for (name, test) in first {
        report(
            name,
            catch_unwind(AssertUnwindSafe(|| test(&plugins))).is_ok(),
        );
    }
    let running = tests.map(|(name, test)| {
        let plugins = plugins.clone();
        let run = move || catch_unwind(AssertUnwindSafe(|| test(&plugins))).is_ok();
        (name, thread::Builder::new().name(name.into()).spawn(run))
    });
    for (name, thread) in running {
        report(name, thread.unwrap().join().unwrap());
    }
    assert_eq!(allocation_violations(), 0);
    if all_passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Wraps the plugin that cargo built from the example into a VST3 bundle.
fn create_bundle(folder: &Path) -> PathBuf {
    // Cargo only tells where binaries are. Examples are next to them.
    let binary = Path::new(env!("CARGO_BIN_EXE_plugin-probe"));
    let library = binary.with_file_name("examples/libmisbehaving.dylib");
    let bundle = folder.join("Misbehaving.vst3");
    let code = bundle.join("Contents/MacOS");
    fs::create_dir_all(&code).unwrap();
    // Replaced as a whole, because macOS remembers the signature of a file.
    let _ = fs::remove_file(code.join("Misbehaving"));
    fs::copy(&library, code.join("Misbehaving"))
        .unwrap_or_else(|e| panic!("{}: {e}; run the whole `cargo test`", library.display()));
    let info = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Misbehaving</string>
<key>CFBundleIdentifier</key><string>org.moss.misbehaving</string>
<key>CFBundlePackageType</key><string>BNDL</string>
</dict></plist>"#;
    fs::write(bundle.join("Contents/Info.plist"), info).unwrap();
    bundle
}

struct Plugins {
    infos: Vec<PluginInfo>,
    log: PathBuf,
}

impl Plugins {
    fn load(&self, class: usize) -> Result<Rig, PluginError> {
        let load = PluginProcess::load(&self.infos[class], CONFIG);
        let (process, processor) = wait_for(load, LONG).expect("loading takes too long")?;
        Ok(Rig {
            process,
            processor,
            input: 0.0,
        })
    }

    /// What the plugin in process `id` has logged about being closed.
    fn log_of(&self, id: u32) -> Vec<String> {
        let log = fs::read_to_string(&self.log).unwrap();
        let prefix = format!("{id} ");
        let lines = log.lines().filter_map(|line| line.strip_prefix(&prefix));
        lines.map(String::from).collect()
    }
}

const TRANSPORT: Transport = Transport {
    time_signature: (4, 4),
    bar_start_beats: 0.0,
    bar: 0,
    playing: true,
    bpm: 120.0,
    position_beats: 0.0,
    position_samples: 0,
    continuous_samples: 0,
    loop_beats: None,
};

/// A loaded plugin, played by this thread instead of an audio thread.
struct Rig {
    process: PluginProcess,
    processor: Box<dyn AudioProcessor>,
    input: f32,
}

impl Rig {
    /// Plays one block and returns a sample of each side, and the time it took.
    fn play(&mut self, notes: &[NoteEvent]) -> ((f32, f32), Duration) {
        self.play_within(BLOCK_TIME, notes)
    }

    fn play_within(&mut self, time: Duration, notes: &[NoteEvent]) -> ((f32, f32), Duration) {
        let start = Instant::now();
        (self.play_until(start + time, notes), start.elapsed())
    }

    fn play_until(&mut self, deadline: Instant, notes: &[NoteEvent]) -> (f32, f32) {
        let (left, right) = self.block(deadline, notes);
        (left[FRAMES - 1], right[FRAMES - 1])
    }

    fn block(&mut self, deadline: Instant, notes: &[NoteEvent]) -> ([f32; FRAMES], [f32; FRAMES]) {
        let (mut left, mut right) = ([self.input; FRAMES], [self.input; FRAMES]);
        let _guard = AudioThreadGuard::enter();
        self.processor
            .process(&TRANSPORT, notes, deadline, &mut left, &mut right);
        (left, right)
    }

    fn hear(&mut self, notes: &[NoteEvent]) -> (f32, f32) {
        let before = self.process.timing().blocks;
        let mut sound = self.play_until(Instant::now() + LONG, notes);
        wait_until("a block in time", || {
            if self.process.timing().blocks > before {
                return true;
            }
            sound = self.play_until(Instant::now() + LONG, &[]);
            false
        });
        sound
    }

    fn wait_for_health(&self, wanted: fn(&Health) -> bool) -> Health {
        wait_until("the health", || wanted(&self.process.health()));
        self.process.health()
    }
}

fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + LONG;
    while !condition() {
        assert!(Instant::now() < deadline, "waited too long for {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn note(key: u8, on: bool) -> NoteEvent {
    let kind = if on {
        NoteKind::On { velocity: 1.0 }
    } else {
        NoteKind::Off
    };
    NoteEvent {
        offset: 0,
        key,
        kind,
    }
}

fn is_running(id: u32) -> bool {
    // SAFETY: signal 0 only asks whether the process exists.
    unsafe { libc::kill(id as i32, 0) == 0 }
}

fn control(offset: u32, controller: u8, value: f32) -> NoteEvent {
    NoteEvent {
        offset,
        key: 0,
        kind: NoteKind::Control { controller, value },
    }
}

fn point(offset: u32, id: u32, value: f32) -> NoteEvent {
    NoteEvent {
        offset,
        key: 0,
        kind: NoteKind::Parameter { id, value },
    }
}

fn parameter_requests(plugins: &Plugins) {
    let rig = plugins.load(OBEDIENT).unwrap();
    let plugin = &rig.process;
    let list = wait_for(plugin.parameters(), LONG).unwrap().unwrap();
    assert_eq!(list.len(), 20_000);
    assert_eq!(list.last().unwrap().id, 21000);
    let level = &list[0];
    assert_eq!(level.id, 1001);
    assert_eq!(level.title, "Level");
    assert_eq!(level.short_title, "Lvl");
    assert_eq!(level.units, "dB");
    assert_eq!(level.default_normalized, 0.75);
    assert!(level.can_automate && !level.is_read_only && !level.is_hidden);
    assert!(list[1].is_list && list[1].step_count == 3);
    assert!(list[2].is_read_only && list[2].is_hidden && !list[2].can_automate);
    assert!(list[3].is_bypass && list[3].step_count == 1);
    assert_eq!(list[4].title, "Parameter 1005");
    assert_eq!(list[4].short_title.chars().count(), 128);
    assert_eq!(list[4].units, "");
    assert_eq!(list[4].default_normalized, 0.0);
    assert_eq!(list[4].step_count, 0);
    assert_eq!(list[5].title, "Parameter 1006");
    let text = plugin.text_of(1001, 0.5);
    let value = plugin.value_of(1001, "-6.0 dB");
    assert_eq!(wait_for(value, LONG).unwrap(), Ok(0.5));
    assert_eq!(wait_for(text, LONG).unwrap().unwrap(), "-6.0 dB");
    assert!(
        wait_for(plugin.value_of(1001, "NaN dB"), LONG)
            .unwrap()
            .is_err()
    );
    assert!(
        wait_for(plugin.value_of(1001, &"a".repeat(128)), LONG)
            .unwrap()
            .is_err()
    );
    assert!(wait_for(plugin.text_of(1002, 0.5), LONG).unwrap().is_err());
    assert!(
        wait_for(plugin.parameter_values(&[0]), LONG)
            .unwrap()
            .is_err()
    );
    let before = plugin.changes();
    for (id, v) in [(1003, 0.1), (0, 0.2), (1009, 0.7), (1001, f64::NAN)] {
        assert!(matches!(
            wait_for(plugin.set_parameter(id, v), LONG),
            Some(Err(PluginError::Refused(_)))
        ));
    }
    assert_eq!(before, plugin.changes());
    // No real blocks. 1007 reads the component and 1010 the controller.
    drop(plugin.set_parameter(1001, 0.625));
    assert_eq!(
        wait_for(plugin.parameter_values(&[1007, 1010, 1001]), LONG)
            .unwrap()
            .unwrap(),
        [0.625; 3]
    );
    assert_eq!(plugin.changes(), before + 1);
    let old = plugin.parameter_revision();
    wait_for(plugin.set_parameter(1004, 2.0), LONG)
        .unwrap()
        .unwrap();
    wait_until("a parameter restart", || plugin.parameter_revision() != old);
    assert_eq!(
        wait_for(plugin.parameters(), LONG).unwrap().unwrap()[0].title,
        "Trim"
    );
    assert_eq!(
        wait_for(plugin.parameter_values(&[1004]), LONG)
            .unwrap()
            .unwrap(),
        [1.0]
    );
    assert_eq!(plugin.changes(), before + 2);
    let crash = plugin.text_of(1008, 0.5);
    let pending = plugin.parameters();
    assert!(matches!(
        wait_for(crash, LONG),
        Some(Err(PluginError::Ended(_)))
    ));
    assert!(matches!(
        wait_for(pending, LONG),
        Some(Err(PluginError::Ended(_)))
    ));
}

fn automation(plugins: &Plugins) {
    let mut rig = plugins.load(OBEDIENT).unwrap();
    let values = |plugin: &PluginProcess| {
        wait_for(plugin.parameter_values(&[1010, 1003]), LONG)
            .unwrap()
            .unwrap()
    };
    // Drain the change the test plugin reports during initialization.
    values(&rig.process);
    rig.process.take_edits();
    let before = rig.process.changes();
    let (_, right) = rig.block(
        Instant::now() + LONG,
        &[
            point(0, 1001, -2.0),
            point(1, 1001, 0.25),
            control(1, 1, 0.5),
            point(2, 1002, 3.0),
            point(3, 1001, f32::NAN),
            point(4, 1001, 0.75),
        ],
    );
    assert_eq!(&right[..5], &[1.0, 1.25, 3.0, 0.0, 1.75]);
    let start = Instant::now();
    for _ in 0..64 {
        rig.block(Instant::now() + LONG, &[point(0, 1001, 0.25)]);
    }
    rig.block(Instant::now() + LONG, &[point(8, 1001, 0.5)]);
    wait_until("last value on controller", || {
        values(&rig.process)[0] == 0.5
    });
    let displays = values(&rig.process)[1] * 1000.0;
    assert!(displays >= 1.0 && displays <= 2.0 + start.elapsed().as_secs_f64() * 31.0);
    assert_eq!(rig.process.changes(), before);
    assert!(rig.process.take_edits().is_empty());
    // A complete live block must still fit after a missed block.
    let full = std::array::from_fn::<_, { moss_audio_engine::MAX_EVENTS }, _>(|i| {
        point(1, 2000 + i as u32, 0.5)
    });
    rig.play_within(Duration::ZERO, &[point(7, 1001, 0.25)]);
    let (_, right) = rig.block(Instant::now() + LONG, &full);
    assert_eq!(right[0], 1.25);
    assert_eq!(
        right[1],
        (0..full.len()).map(|i| 1000.5 + i as f32).sum::<f32>()
    );
}

fn gestures(plugins: &Plugins) {
    use moss_plugin_host::ParameterEdit::*;
    let mut rig = plugins.load(OBEDIENT).unwrap();
    let plugin = &rig.process;
    wait_for(plugin.parameter_values(&[1001]), LONG)
        .unwrap()
        .unwrap();
    plugin.take_edits();
    let start = moss_audio_engine::host_time();
    wait_for(plugin.open_editor(), LONG).unwrap().unwrap();
    let mut edits = Vec::new();
    wait_until("worker edit", || {
        edits.extend(plugin.take_edits());
        edits.last().is_some_and(|e| e.edit == Moved(1002, 0.75))
    });
    let end = moss_audio_engine::host_time();
    assert_eq!(
        edits.iter().map(|e| e.edit).collect::<Vec<_>>(),
        [
            Touched(1001),
            Moved(1001, 0.5),
            Released(1001),
            Moved(1002, 0.75)
        ]
    );
    assert!(edits.windows(2).all(|p| p[0].host_nanos <= p[1].host_nanos));
    for e in edits {
        assert!((start..=end).contains(&moss_audio_engine::host_time_from_nanos(e.host_nanos)));
    }
    assert!(plugin.is_editor_open());
    // The component gets them with the next block, or before it if that takes long.
    rig.block(Instant::now() + LONG, &[]);
    component_gets(&rig, 0.5);
}

/// A bypassed plug-in gets none, and its window stays open.
fn a_knob_of_the_window_needs_no_blocks(plugins: &Plugins) {
    let rig = plugins.load(OBEDIENT).unwrap();
    // It turns 1001 to 0.5 when it opens.
    wait_for(rig.process.open_editor(), LONG).unwrap().unwrap();
    component_gets(&rig, 0.5);
}

/// Waits until the half that makes the sound has this value of 1001.
fn component_gets(rig: &Rig, value: f64) {
    wait_until("the component has the value", || {
        // 1007 reads it there.
        let read = wait_for(rig.process.parameter_values(&[1007]), LONG);
        read.unwrap().unwrap() == [value]
    });
}

fn controllers_and_reset(plugins: &Plugins) {
    let mut rig = plugins.load(OBEDIENT).unwrap();
    let bend = |offset, value| NoteEvent {
        offset,
        key: 0,
        kind: NoteKind::PitchBend(value),
    };
    let pressure = NoteEvent {
        offset: 7,
        key: 0,
        kind: NoteKind::Pressure(0.25),
    };
    let notes = [
        note(60, true),
        control(2, 1, 0.25),
        control(3, 1, 0.75),
        control(4, 2, 1.0),
        bend(5, -1.0),
        bend(6, 1.0),
        pressure,
        control(9, 64, 1.0),
    ];
    let (left, right) = rig.block(Instant::now() + LONG, &notes);
    assert_eq!(left, [0.125; FRAMES]);
    assert_eq!(
        &right[..10],
        &[0.0, 0.0, 1.25, 1.75, 0.0, 129.0, 130.0, 128.25, 0.0, 65.0]
    );

    rig.play_within(
        Duration::ZERO,
        &[note(65, true), control(1, 1, 0.5), pressure],
    );
    {
        let _guard = AudioThreadGuard::enter();
        rig.processor.reset();
    }
    let (left, right) = rig.block(Instant::now() + LONG, &[]);
    assert_eq!(left, [0.0; FRAMES]);
    assert_eq!(right[0], 64.0 + 129.5);
    assert_eq!(right[1..], [0.0; FRAMES - 1]);

    // A preset can change both the controller assignments and the latency.
    let mut state = wait_for(rig.process.save_state(), LONG).unwrap().unwrap();
    let setting = state.len() - 9;
    state[setting] = 5;
    wait_for(rig.process.load_state(state), LONG)
        .unwrap()
        .unwrap();
    assert_eq!(rig.process.latency(), 47);
    let (_, right) = rig.block(
        Instant::now() + LONG,
        &[control(0, 1, 0.75), control(1, 2, 0.25)],
    );
    assert_eq!(&right[..2], &[5.0, 7.25]);
}

fn offline_rendering(plugins: &Plugins) {
    let render = || {
        let loading = PluginProcess::load_offline(&plugins.infos[OBEDIENT], CONFIG);
        let (process, processor) = wait_for(loading, LONG).unwrap().unwrap();
        let mut rig = Rig {
            process,
            processor,
            input: 0.25,
        };
        // Even an expired engine deadline must allow the stalled block to finish.
        let deadline = Instant::now();
        let first = rig.block(
            deadline,
            &[
                note(STALL_IN_PROCESS, true),
                note(60, true),
                control(9, 1, 0.5),
            ],
        );
        let second = rig.block(deadline, &[note(60, false)]);
        assert_eq!(first.0, [0.375; FRAMES]);
        assert_eq!((first.1[0], first.1[9]), (512.0, 1.5));
        assert_eq!(second.0, [0.25; FRAMES]);
        let timing = rig.process.timing();
        assert_eq!((timing.blocks, timing.late), (2, 0));
        (rig, [first, second])
    };
    let (rig, first) = render();
    drop(rig);
    let (mut rig, second) = render();
    assert_eq!(first, second);

    // Nobody could tell it from a rest in the music.
    let deadline = Instant::now();
    let (left, _) = rig.block(deadline, &[note(REFUSE_IN_PROCESS, true)]);
    assert_eq!(left, [0.0; FRAMES]);
    assert_eq!(rig.block(deadline, &[]).0, [0.25; FRAMES]);
    let timing = rig.process.timing();
    assert_eq!((timing.refused, timing.late), (1, 0));

    let deadline = Instant::now();
    assert_eq!(
        rig.play_until(deadline, &[note(DIE_IN_PROCESS, true)]),
        (0.0, 0.0)
    );
    assert_eq!(rig.process.timing().late, 1);
    assert_eq!(rig.play_until(deadline, &[]), (0.0, 0.0));
    assert_eq!(rig.process.timing().late, 2);
}

fn at(offset: u32, event: NoteEvent) -> NoteEvent {
    NoteEvent { offset, ..event }
}

fn a_note_effect_sends_notes(plugins: &Plugins) {
    for (class, ports) in [
        (OBEDIENT, (false, false)),
        (HEARS_NOTES, (true, false)),
        (OCTAVE, (true, true)),
    ] {
        let mut rig = plugins.load(class).unwrap();
        let process = (rig.process.takes_notes(), rig.process.sends_notes());
        let processor = (rig.processor.takes_notes(), rig.processor.sends_notes());
        assert_eq!((process, processor), (ports, ports));
        assert_eq!(rig.processor.only_makes_notes(), class == OCTAVE);
        rig.block(Instant::now() + LONG, &[note(60, true)]);
        assert_eq!(rig.processor.sent_notes().is_empty(), class != OCTAVE);
    }
    let mut rig = plugins.load(OCTAVE).unwrap();
    rig.input = 0.5;
    let notes = [
        at(3, note(60, true)),
        control(5, 64, 1.0),
        at(9, note(60, false)),
        at(9, note(61, true)),
        control(200, 64, 0.0),
    ];
    // It makes no sound, so that of the track passes.
    let (left, right) = rig.block(Instant::now() + LONG, &notes);
    assert_eq!((left, right), ([0.5; FRAMES], [0.5; FRAMES]));
    // It has sent them in another order.
    let sent = [
        at(3, note(72, true)),
        control(5, 64, 1.0),
        at(9, note(73, true)),
        at(9, note(72, false)),
        control(200, 64, 0.0),
    ];
    assert_eq!(rig.processor.sent_notes(), sent);
    rig.block(Instant::now() + LONG, &[]);
    assert_eq!(rig.processor.sent_notes(), []);
}

fn a_refused_release_comes_again(plugins: &Plugins) {
    let mut rig = plugins.load(OCTAVE).unwrap();
    rig.block(Instant::now() + LONG, &[note(60, true)]);
    assert_eq!(rig.processor.sent_notes(), [note(72, true)]);
    let refused = [note(REFUSE_IN_PROCESS, true), at(7, note(60, false))];
    rig.block(Instant::now() + LONG, &refused);
    assert_eq!(rig.processor.sent_notes(), []);
    rig.block(Instant::now() + LONG, &[]);
    assert_eq!(rig.processor.sent_notes(), [note(72, false)]);
}

fn notes_of_a_late_or_dead_effect_end(plugins: &Plugins) {
    let mut rig = plugins.load(OCTAVE).unwrap();
    rig.block(Instant::now() + LONG, &[note(60, true)]);
    assert_eq!(rig.processor.sent_notes(), [note(72, true)]);
    // Nobody waits any more when it lets go of one key and presses another.
    let hold = plugins.log.with_extension(rig.process.id().to_string());
    fs::write(&hold, "").unwrap();
    let missed = [note(60, false), at(7, note(WAIT_FOR_RELEASE, true))];
    rig.play_within(Duration::from_millis(20), &missed);
    assert_eq!(rig.processor.sent_notes(), []);
    fs::remove_file(hold).unwrap();
    let mut sent = Vec::new();
    wait_until("the late notes", || {
        // Without a result for a second of sound, its notes would end by themselves.
        thread::sleep(Duration::from_millis(50));
        rig.block(Instant::now() + LONG, &[]);
        sent.extend_from_slice(rig.processor.sent_notes());
        !sent.is_empty()
    });
    let pressed = note(WAIT_FOR_RELEASE + 12, true);
    assert_eq!(sent, [note(72, false), pressed]);

    let die = note(DIE_IN_PROCESS, true);
    let mut sent = Vec::new();
    rig.play_within(Duration::from_millis(20), &[die]);
    sent.extend_from_slice(rig.processor.sent_notes());
    rig.wait_for_health(|health| matches!(health, Health::Ended(_)));
    for _ in 0..3 {
        rig.play(&[]);
        sent.extend_from_slice(rig.processor.sent_notes());
    }
    assert_eq!(sent, [note(WAIT_FOR_RELEASE + 12, false)]);
}

// A quarter note is 24 000 frames at 120 BPM.
const QUARTER: i64 = 15_360;
type Heard = (i64, u8, bool);
struct Listener(Arc<std::sync::Mutex<Vec<Heard>>>);

impl AudioProcessor for Listener {
    fn takes_notes(&self) -> bool {
        true
    }
    fn process(
        &mut self,
        t: &Transport,
        notes: &[NoteEvent],
        _: Instant,
        _: &mut [f32],
        _: &mut [f32],
    ) {
        let mut heard = self.0.lock().unwrap();
        for note in notes {
            let is_on = match note.kind {
                NoteKind::On { .. } => true,
                NoteKind::Off => false,
                _ => continue,
            };
            let frame = t.continuous_samples + i64::from(note.offset);
            if heard.len() < heard.capacity() {
                heard.push((frame, note.key, is_on));
            }
        }
    }
}

/// An instrument, a note effect and two effects that hear what that sends, the first of
/// them in this process.
fn render_notes(
    plugins: &Plugins,
    middle: &PluginInfo,
    notes: &[(i64, i64, u8)],
) -> (Vec<Heard>, Vec<f32>) {
    let load = |info| {
        wait_for(PluginProcess::load_offline(info, CONFIG), LONG)
            .unwrap()
            .unwrap()
    };
    let instrument = load(&plugins.infos[OBEDIENT]);
    let octave = load(middle);
    let effect = load(&plugins.infos[HEARS_NOTES]);
    let heard = Arc::new(std::sync::Mutex::new(Vec::new()));
    // The first lock allocates, too.
    heard.lock().unwrap().reserve(64);
    let processors = vec![
        (1, 0, instrument.1),
        (1, 1, octave.1),
        (1, 2, Box::new(Listener(heard.clone())) as Box<_>),
        (1, 3, effect.1),
    ];
    let notes = notes
        .iter()
        .map(|&(start, end, key)| moss_audio_engine::PlanNote {
            start,
            end,
            key,
            velocity: 1.0,
        });
    let plan = moss_audio_engine::Plan {
        tracks: vec![moss_audio_engine::PlanTrack {
            key: 1,
            is_instrument: true,
            notes: moss_audio_engine::PlanNote::sorted(notes),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rendered = moss_audio_engine::render_offline(
        &plan,
        processors,
        0..3 * QUARTER,
        CONFIG.sample_rate,
        |_| true,
    );
    for process in [&instrument.0, &octave.0, &effect.0] {
        let timing = process.timing();
        assert_eq!((timing.late, timing.refused), (0, 0));
    }
    let heard = std::mem::take(&mut *heard.lock().unwrap());
    (heard, rendered.samples)
}

fn a_render_passes_notes_on(plugins: &Plugins) {
    let notes = [(0, QUARTER / 2, 60), (QUARTER, 2 * QUARTER, 64)];
    let (heard, samples) = render_notes(plugins, &plugins.infos[OCTAVE], &notes);
    // Before the first note they have some time to get ready. Every plug-in says that it
    // is 42 frames late, so the sound of the instrument comes to the note effect then.
    let start = heard[0].0;
    let heard = heard.iter().map(|&(at, key, on)| (at - start, key, on));
    let heard: Vec<_> = heard.collect();
    assert_eq!(
        heard,
        [
            (0, 72, true),
            (12_000, 72, false),
            (24_000, 76, true),
            (48_000, 76, false)
        ]
    );
    // Each of the two adds an eighth while it holds a key, and neither really is late.
    let left = |frame: usize| samples[2 * frame];
    for (frame, level) in [(6_000, 0.25), (18_000, 0.0), (36_000, 0.25), (60_000, 0.0)] {
        assert_eq!(left(frame), level, "frame {frame}");
    }
}

fn a_busy_unit_passes_notes_on(plugins: &Plugins) {
    // At 25 frames per 16 ticks, the third block has an end, a whole note
    // and a start, even with the instrument's 42 frames of latency.
    let notes = [(0, 672, 60), (736, 800, 62), (864, 6_000, 64)];
    let render = |code| render_notes(plugins, &audio_units::fixture_unit(code), &notes);
    let (heard, samples) = render(*b"octv");
    let start = heard[0].0;
    assert_eq!(
        heard,
        [
            (start, 72, true),
            (start + 1_050, 72, false),
            (start + 1_150, 74, true),
            (start + 1_250, 74, false),
            (start + 1_350, 76, true),
            (start + 9_375, 76, false),
        ]
    );
    for code in [*b"boct", *b"fwrd"] {
        let (busy, sound) = render(code);
        assert_eq!(busy, heard);
        assert!(sound == samples);
    }
}

/// Settings for the plugin, which are one byte.
fn settings_of(rig: &Rig, setting: u8) -> Vec<u8> {
    let mut state = wait_for(rig.process.save_state(), LONG).unwrap().unwrap();
    let place = state.len() - 9;
    state[place] = setting;
    state
}

/// Many plugins load their sounds in the background and say nothing about it. What
/// is rendered meanwhile would be silent.
fn a_render_waits_for_sounds(plugins: &Plugins) {
    let loading = PluginProcess::load_offline(&plugins.infos[LOADS_LATER], CONFIG);
    let (process, processor) = wait_for(loading, LONG).unwrap().unwrap();
    assert!(processor.lead_in() > Duration::ZERO);
    let input = 0.0;
    let mut rig = Rig {
        process,
        processor,
        input,
    };
    let (left, _) = rig.block(Instant::now(), &[note(60, true)]);
    assert_eq!(left, [0.125; FRAMES]);
    let settings = settings_of(&rig, 5);
    let loaded = wait_for(rig.process.load_state(settings), LONG).unwrap();
    assert_eq!(loaded, Ok(()));
    let (left, right) = rig.block(Instant::now(), &[]);
    assert_eq!((left[0], right[1]), (0.125, 5.0));
}

fn settings_wait_until_sounds_are_loaded(plugins: &Plugins) {
    let mut rig = plugins.load(LOADS_LATER).unwrap();
    let settings = [3, 4, 5].map(|setting| settings_of(&rig, setting));
    // At once, and one after the other.
    let loaded = settings.map(|settings| rig.process.load_state(settings));
    for loaded in loaded {
        assert_eq!(wait_for(loaded, LONG).unwrap(), Ok(()));
    }
    wait_until("the sounds", || rig.hear(&[]).1 == 5.0);
    assert_eq!(rig.process.health(), Health::Running);
}

fn settings_do_not_wait_for_ever(plugins: &Plugins) {
    let mut rig = plugins.load(OBEDIENT).unwrap();
    let settings = [WORK_IN_SET_STATE, 5].map(|setting| settings_of(&rig, setting));
    for settings in settings {
        let loaded = wait_for(rig.process.load_state(settings), LONG).unwrap();
        assert_eq!(loaded, Ok(()));
    }
    assert_eq!(rig.hear(&[]).1, 5.0);
}

fn sound_and_state_go_through(plugins: &Plugins) {
    let mut rig = plugins.load(OBEDIENT).unwrap();
    assert_eq!(rig.process.latency(), 42);
    assert_eq!(rig.process.health(), Health::Running);
    rig.input = 0.5;
    assert_eq!(rig.hear(&[]), (0.5, 0.0));
    assert_eq!(rig.hear(&[note(60, true), note(64, true)]), (0.75, 0.0));
    assert_eq!(rig.hear(&[note(60, false)]), (0.625, 0.0));
    wait_until("a change", || rig.process.changes() > 0);

    let mut state = wait_for(rig.process.save_state(), LONG).unwrap().unwrap();
    // Its one byte is the last but the length of the controller's empty state.
    let setting = state.len() - 9;
    assert_eq!(state[setting], 0);
    state[setting] = 5;
    wait_for(rig.process.load_state(state.clone()), LONG)
        .unwrap()
        .unwrap();
    assert_eq!(rig.hear(&[]), (0.625, 5.0));
    let saved = wait_for(rig.process.save_state(), LONG).unwrap();
    assert_eq!(saved, Ok(state));

    let refused = wait_for(rig.process.load_state(b"nonsense".into()), LONG).unwrap();
    assert!(matches!(refused, Err(PluginError::Refused(_))));
    assert_eq!(rig.hear(&[]), (0.625, 5.0));
}

fn the_editor_opens_and_closes(plugins: &Plugins) {
    let rig = plugins.load(OBEDIENT).unwrap();
    assert!(!rig.process.is_editor_open());
    let before = rig.process.changes();
    for _ in 0..2 {
        wait_for(rig.process.open_editor(), LONG).unwrap().unwrap();
        assert!(rig.process.is_editor_open());
    }
    let keys = rig.process.take_keys();
    let keys: Vec<_> = keys
        .iter()
        .map(|k| (k.key_code, k.characters.as_str(), k.modifiers))
        .collect();
    assert_eq!(
        keys,
        [(36, "\r", 0), (15, "r", 0), (49, " ", 0), (1, "s", 1 << 20)]
    );
    assert!(rig.process.take_keys().is_empty());
    wait_for(rig.process.close_editor(), LONG).unwrap().unwrap();
    assert!(!rig.process.is_editor_open());
    assert_ne!(rig.process.changes(), before);
}

/// A box that the plug-in draws itself is no text field of macOS.
fn space_in_a_drawn_text_box_only_types(plugins: &Plugins) {
    let rig = plugins.load(DRAWS_TEXT).unwrap();
    wait_for(rig.process.open_editor(), LONG).unwrap().unwrap();
    let keys = rig.process.take_keys();
    let shift = 0x2;
    let keys = keys
        .iter()
        .map(|k| (k.characters.as_str(), k.modifiers >> 16 & shift));
    let keys: Vec<_> = keys.collect();
    // In a view as JUCE has it now, and then in one as in its older versions. After R,
    // Space was pressed without a caret, so it starts and stops the song.
    assert_eq!(keys[..4], [("r", 0), (" ", 0), ("r", 0), (" ", 0)]);
    // A view that names a caret, but does not use Space, and not ⇧Space either.
    assert_eq!(keys[4..], [(" ", 0), (" ", shift)]);
}

/// Moss is there already, and a second icon looks as if it ran twice.
fn a_plugin_gets_no_dock_icon(plugins: &Plugins) {
    let rig = plugins.load(WANTS_A_DOCK_ICON).unwrap();
    let id = rig.process.id();
    let loses_its_icon = |time: usize| {
        // Otherwise the plugin has not done what this is about.
        let log = plugins.log_of(id);
        let taken = log.iter().filter(|line| *line == "is an ordinary app");
        assert_eq!(taken.count(), time);
        wait_until("a program without a Dock icon", || {
            NSRunningApplication::runningApplicationWithProcessIdentifier(id as i32).is_some_and(
                |app| app.activationPolicy() == NSApplicationActivationPolicy::Accessory,
            )
        });
    };
    loses_its_icon(1);
    let opened = Instant::now();
    wait_for(rig.process.open_editor(), LONG).unwrap().unwrap();
    loses_its_icon(2);
    // Sooner, the window may not have the keyboard yet, and such icons can pile up in the Dock.
    let time = opened.elapsed();
    assert!(time > Duration::from_millis(900), "{time:?}");
}

/// Neither in the scan, which has run before the tests, nor in a plug-in.
fn qt_takes_no_dock_icon(plugins: &Plugins) {
    let _rig = plugins.load(OBEDIENT).unwrap();
    let log = fs::read_to_string(&plugins.log).unwrap();
    assert!(!log.contains("Qt takes a Dock icon"), "{log}");
}

fn a_dying_plugin_falls_silent(plugins: &Plugins) {
    timing::check(|| die_during_playback(plugins));
}

fn die_during_playback(plugins: &Plugins) -> bool {
    let mut rig = plugins.load(OBEDIENT).unwrap();
    rig.input = 0.5;
    rig.hear(&[]);
    let (sound, time) = rig.play(&[note(DIE_IN_PROCESS, true)]);
    assert_eq!(sound, (0.0, 0.0));
    if time >= 10 * BLOCK_TIME {
        return false;
    }

    // Asked for before and after its death is known.
    let first = wait_for(rig.process.save_state(), LONG).unwrap();
    // On a busy computer it may still answer before it dies.
    assert!(
        matches!(first, Ok(_) | Err(PluginError::Ended(_))),
        "{first:?}"
    );
    let health = rig.wait_for_health(|health| matches!(health, Health::Ended(_)));
    let how = String::from("crashed (signal: 9 (SIGKILL))");
    assert_eq!(health, Health::Ended(how.clone()));
    let second = wait_for(rig.process.save_state(), LONG).unwrap();
    assert_eq!(second, Err(PluginError::Ended(how)));

    let late = rig.process.timing().late;
    assert_eq!(rig.play(&[]).0, (0.0, 0.0));
    assert_eq!(rig.process.timing().late, late, "it is dead, not late");
    true
}

fn a_copy_of_a_dead_plugin_changes_nothing(plugins: &Plugins) {
    let rig = plugins.load(OBEDIENT).unwrap();
    let mut state = wait_for(rig.process.save_state(), LONG).unwrap().unwrap();
    let setting = state.len() - 9;
    state[setting] = b'f';
    let start = Instant::now();
    let loading = wait_for(rig.process.load_state(state), LONG).unwrap();
    assert!(matches!(loading, Err(PluginError::Ended(_))), "{loading:?}");
    assert!(matches!(rig.process.health(), Health::Ended(_)));
    // The copy lives for 10 seconds.
    assert!(start.elapsed() < Duration::from_secs(5));
}

fn a_hanging_audio_thread_is_left(plugins: &Plugins) {
    let mut rig = plugins.load(OBEDIENT).unwrap();
    rig.input = 0.5;
    rig.hear(&[]);
    let (sound, time) = rig.play_within(Duration::from_secs(1), &[note(HANG_IN_PROCESS, true)]);
    assert_eq!(sound, (0.0, 0.0));
    assert!(time >= Duration::from_secs(1), "{time:?}");
    // From now on nobody waits for it.
    let fastest = (0..20).map(|_| rig.play(&[]).1).min().unwrap();
    assert!(fastest < BLOCK_TIME / 4, "{fastest:?}");

    assert_eq!(rig.process.health(), Health::Running);
    rig.wait_for_health(|health| *health == Health::NotResponding);
    // Its main thread still works, but a snapshot owes the knob in the stalled call.
    wait_for(rig.process.parameters(), LONG).unwrap().unwrap();
    let save = wait_for(rig.process.save_state(), LONG).unwrap();
    assert!(matches!(
        save,
        Err(PluginError::Refused(reason)) if reason == "the plug-in still has pending parameter changes"
    ));
    rig.process.kill();
    let health = rig.wait_for_health(|health| matches!(health, Health::Ended(_)));
    assert_eq!(health, Health::Ended("was stopped".into()));
}

/// A bypassed plug-in gets no blocks, and its window stays open.
fn a_knob_that_hangs_without_a_block_is_noticed(plugins: &Plugins) {
    let mut rig = plugins.load(OBEDIENT).unwrap();
    rig.input = 0.5;
    rig.hear(&[]);
    let state = settings_of(&rig, WAIT_WITHOUT_BLOCK);
    wait_for(rig.process.load_state(state), LONG)
        .unwrap()
        .unwrap();
    let hold = plugins.log.with_extension(rig.process.id().to_string());
    fs::write(&hold, "").unwrap();
    // It turns a knob when its window opens.
    wait_for(rig.process.open_editor(), LONG).unwrap().unwrap();
    assert_eq!(rig.process.health(), Health::Running);
    rig.wait_for_health(|health| *health == Health::NotResponding);
    // Its main thread still works, but the settings would lack the knob.
    wait_for(rig.process.parameters(), LONG).unwrap().unwrap();
    let save = wait_for(rig.process.save_state(), LONG).unwrap();
    assert!(matches!(save, Err(PluginError::Refused(_))), "{save:?}");
    assert_eq!(rig.process.health(), Health::NotResponding);
    fs::remove_file(hold).unwrap();
    rig.wait_for_health(|health| *health == Health::Running);
    component_gets(&rig, 0.5);
    wait_for(rig.process.save_state(), LONG).unwrap().unwrap();
}

fn hold_block(plugins: &Plugins, rig: &mut Rig) -> (PathBuf, Instant) {
    let hold = plugins.log.with_extension(rig.process.id().to_string());
    fs::write(&hold, "").unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    rig.play_until(deadline, &[note(WAIT_FOR_RELEASE, true)]);
    (hold, deadline)
}

fn a_late_plugin_catches_up(plugins: &Plugins) {
    let mut rig = plugins.load(OBEDIENT).unwrap();
    let first_track = Arc::new(AtomicU64::new(0));
    rig.processor.count_late_blocks_in(first_track.clone());
    assert_eq!(rig.hear(&[note(60, true)]).0, 0.125);
    rig.play_within(Duration::ZERO, &[note(64, true)]);
    rig.play_within(
        Duration::ZERO,
        &[note(64, false), note(60, false), note(60, true)],
    );
    assert_eq!(rig.hear(&[]).0, 0.125);
    let before = rig.process.timing();
    let late = before.late;
    // A callback of several blocks is late once.
    let (hold, deadline) = hold_block(plugins, &mut rig);
    rig.play_until(deadline, &[]);
    assert_eq!(rig.process.timing().late, late + 1);
    assert_eq!(rig.process.timing().silent, before.silent + 2);
    assert_eq!(first_track.load(Relaxed), late + 1);
    // It misses this, and is told later.
    let second_track = Arc::new(AtomicU64::new(0));
    rig.processor.count_late_blocks_in(second_track.clone());
    let missed = [note(60, false), note(64, true), note(67, true)];
    assert_eq!(rig.play_until(Instant::now() + LONG, &missed), (0.0, 0.0));
    assert_eq!(rig.process.timing().late, late + 2);
    assert_eq!(first_track.load(Relaxed), late + 1);
    assert_eq!(second_track.load(Relaxed), 1);
    rig.play_until(
        Instant::now() + LONG,
        &[point(3, 1001, 0.125), point(5, 1002, 0.25)],
    );
    rig.play_until(
        Instant::now() + LONG,
        &[point(6, 1001, 0.5), point(7, 1002, f32::NAN)],
    );
    fs::remove_file(hold).unwrap();
    rig.input = 0.5;
    let mut block = None;
    wait_until("the stalled block", || {
        let result = rig.block(Instant::now() + LONG, &[]);
        if result.0[0] == 0.0 {
            return false;
        }
        block = Some(result);
        true
    });
    let (left, right) = block.unwrap();
    assert_eq!(left[0], 0.75);
    assert_eq!(right[0], 1.5 + 2.25);
    let timing = rig.process.timing();
    assert_eq!(timing.finished_late, 1, "the stalled block");
    assert!(timing.lateness > Duration::ZERO);
}

fn a_sound_that_is_fetched_late_is_heard(plugins: &Plugins) {
    let mut rig = plugins.load(OBEDIENT).unwrap();
    rig.hear(&[note(60, true)]);
    // The first time, a busy computer stops the thread until the time is over.
    let mut pause = BLOCK_TIME;
    wait_until("a sound that waits", || {
        let before = rig.process.timing();
        let (mut left, mut right) = ([0.0; FRAMES], [0.0; FRAMES]);
        let deadline = Instant::now() + BLOCK_TIME;
        thread::sleep(std::mem::take(&mut pause));
        rig.processor
            .begin(&TRANSPORT, &[], deadline, &left, &right);
        let had_time = Instant::now() < deadline;
        // The audio thread has something else to do.
        thread::sleep(2 * BLOCK_TIME);
        rig.processor.finish(deadline, &mut left, &mut right);
        let now = rig.process.timing();
        let is_heard = left[FRAMES - 1] == 0.125;
        // Without time to begin with, the plug-in gets nothing and is not late.
        if had_time || is_heard {
            assert_eq!(now.late, before.late + 1);
        }
        assert_eq!(now.silent - before.silent, u64::from(!is_heard));
        is_heard
    });
}

fn a_plugin_without_time_is_left_alone(plugins: &Plugins) {
    let mut rig = plugins.load(OBEDIENT).unwrap();
    rig.hear(&[]);
    let (id, late) = (rig.process.id(), rig.process.timing().late);
    // It would be busy with this in the next callback.
    rig.play_within(Duration::ZERO, &[note(STALL_IN_PROCESS, true)]);
    thread::sleep(Duration::from_millis(50));
    assert!(plugins.log_of(id).is_empty());
    assert_eq!(rig.process.timing().late, late);
    // Now there is time, and it gets the note.
    rig.play_until(Instant::now() + LONG, &[]);
    wait_until("the note", || plugins.log_of(id) == ["stalls"]);
}

fn a_pause_is_not_hanging(plugins: &Plugins) {
    let mut rig = plugins.load(OBEDIENT).unwrap();
    // Longer than a plugin may hang, and nobody asks for its health.
    thread::sleep(Duration::from_millis(3_300));
    let (hold, _) = hold_block(plugins, &mut rig);
    assert_eq!(rig.process.health(), Health::Running);

    // It is not late if there was no time to begin with, whether it is busy or not.
    let late = rig.process.timing().late;
    rig.play_within(Duration::ZERO, &[]);
    assert_eq!(rig.process.timing().late, late);
    fs::remove_file(hold).unwrap();
    rig.hear(&[]);
    let late = rig.process.timing().late;
    rig.play_within(Duration::ZERO, &[]);
    assert_eq!(rig.process.timing().late, late);
}

fn a_hanging_main_thread(plugins: &Plugins) {
    let mut rig = plugins.load(OBEDIENT).unwrap();
    rig.input = 0.5;
    let mut state = wait_for(rig.process.save_state(), LONG).unwrap().unwrap();
    let setting = state.len() - 9;
    state[setting] = b'h';
    let loading = rig.process.load_state(state);
    assert_eq!(wait_for(loading, Duration::from_millis(100)), None);
    rig.wait_for_health(|health| *health == Health::NotResponding);
    assert_eq!(rig.hear(&[]).0, 0.5);

    let id = rig.process.id();
    let start = Instant::now();
    drop(rig);
    wait_until("the end", || !is_running(id));
    assert!(start.elapsed() < Duration::from_secs(2), "it is killed");
}

fn a_dialog_is_not_hanging(plugins: &Plugins) {
    let rig = plugins.load(OBEDIENT).unwrap();
    let mut state = wait_for(rig.process.save_state(), LONG).unwrap().unwrap();
    let setting = state.len() - 9;
    state[setting] = b'a';
    let start = Instant::now();
    let mut loading = Box::pin(rig.process.load_state(state));
    while wait_for(&mut loading, Duration::from_millis(50)).is_none() {
        assert!(start.elapsed() < LONG, "dialog did not close");
        assert_eq!(rig.process.health(), Health::Running);
    }
    // Longer than a plugin may hang.
    assert!(start.elapsed() > Duration::from_secs(3));
}

fn failed_loads_say_why(plugins: &Plugins) {
    let error = plugins.load(DIES_WHILE_LOADING).err().unwrap();
    assert_eq!(
        error.to_string(),
        "the plugin crashed (signal: 9 (SIGKILL))"
    );
    let error = plugins.load(REFUSES_TO_LOAD).err().unwrap();
    assert!(error.to_string().contains("initialize"), "{error}");
}

fn loading_can_be_cancelled(plugins: &Plugins) {
    let children = || {
        let output = Command::new("/usr/bin/pgrep")
            .args(["-P", &std::process::id().to_string()])
            .output();
        let text = String::from_utf8(output.unwrap().stdout).unwrap();
        let ids: Vec<u32> = text.lines().map(|id| id.parse().unwrap()).collect();
        ids
    };
    let before = children();
    let mut load = Box::pin(PluginProcess::load(
        &plugins.infos[HANGS_WHILE_LOADING],
        CONFIG,
    ));
    let mut started = Vec::new();
    wait_until("the loading child", || {
        assert!(wait_for(&mut load, Duration::from_millis(20)).is_none());
        started = children()
            .into_iter()
            .filter(|id| !before.contains(id))
            .collect();
        !started.is_empty()
    });
    drop(load);
    wait_until("the end", || !started.iter().any(|id| is_running(*id)));
}

fn dropping_closes_the_plugin(plugins: &Plugins) {
    let mut rig = plugins.load(OBEDIENT).unwrap();
    rig.hear(&[]);
    wait_for(rig.process.open_editor(), LONG).unwrap().unwrap();
    let id = rig.process.id();
    let save = rig.process.save_state();
    let Rig {
        process, processor, ..
    } = rig;
    drop(process);
    wait_until("the window", || plugins.log_of(id) == ["removed"]);
    thread::sleep(Duration::from_millis(300));
    assert!(is_running(id), "the engine may still use it");
    drop(processor);
    wait_until("the end", || !is_running(id));
    assert_eq!(plugins.log_of(id), ["removed", "terminate", "bundleExit"]);
    assert!(wait_for(save, LONG).unwrap().is_ok());
}

fn plugins_end_with_the_app(plugins: &Plugins) {
    let mut app = Command::new(env::current_exe().unwrap())
        .arg(APP_FLAG)
        .arg(&plugins.infos[OBEDIENT].path)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = app.stdout.take().unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let line = BufReader::new(stdout).lines().next();
        let _ = send.send(line);
    });
    let line = receive.recv_timeout(LONG);
    let id = line
        .ok()
        .flatten()
        .and_then(Result::ok)
        .and_then(|line| line.parse().ok());
    let running = id.is_some_and(is_running);
    let _ = app.kill();
    app.wait().unwrap();
    let id = id.expect("app did not report its child");
    assert!(running, "child ended before the app");
    wait_until("the end", || !is_running(id));
    assert_eq!(plugins.log_of(id), ["terminate", "bundleExit"]);
}

fn an_updated_app_is_refused(plugins: &Plugins) {
    let app = plugins.log.with_file_name("updated-app");
    let _ = fs::remove_file(&app);
    fs::copy(env::current_exe().unwrap(), &app).unwrap();
    let mut child = Command::new(&app)
        .arg(UPDATED_APP_FLAG)
        .arg(&plugins.infos[OBEDIENT].path)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let end = Instant::now() + LONG;
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= end {
            let _ = child.kill();
            child.wait().unwrap();
            panic!("updated app did not exit");
        }
        thread::sleep(Duration::from_millis(5));
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("was updated"), "{text}");
}

/// Loads a plugin, updates its own program file, and prints why it cannot load
/// another one.
fn be_an_app_that_gets_updated(bundle: &Path) {
    let info = &moss_plugin_host::scan_bundle(bundle, LONG).unwrap()[OBEDIENT];
    let load = || wait_for(PluginProcess::load(info, CONFIG), LONG).unwrap();
    assert!(load().is_ok());
    let program = env::current_exe().unwrap();
    let update = program.with_extension("new");
    fs::copy(&program, &update).unwrap();
    fs::rename(&update, &program).unwrap();
    // A new file with the same contents, as after a build that changed nothing.
    assert!(load().is_ok());
    let file = fs::File::options().write(true).open(&program).unwrap();
    file.set_modified(SystemTime::now()).unwrap();
    println!("{}", load().err().unwrap());
}

/// Loads a plugin, prints its process id, and waits for the end.
fn be_an_app_that_gets_killed(bundle: &Path) -> ! {
    let info = &moss_plugin_host::scan_bundle(bundle, LONG).unwrap()[OBEDIENT];
    let load = PluginProcess::load(info, CONFIG);
    let (process, _processor) = wait_for(load, LONG).unwrap().unwrap();
    println!("{}", process.id());
    thread::sleep(2 * LONG);
    panic!("parent did not stop this app");
}
