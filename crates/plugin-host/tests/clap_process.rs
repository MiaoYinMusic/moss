//! Check how a CLAP plug-in communicates with Moss across processes.
//!
//! Run after building the clap_fixture example. No audio device or visible editor.
use moss_audio_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use moss_plugin_host::{AudioConfig, Health, PluginError, PluginId, PluginProcess, wait_for};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

const LONG: Duration = Duration::from_secs(30);
const CONFIG: AudioConfig = AudioConfig {
    sample_rate: 48000.,
    buffer_frames: 128,
};
const CLOCK: Transport = Transport {
    playing: true,
    bpm: 120.,
    position_samples: 0,
    continuous_samples: 0,
    position_beats: 0.,
    bar_start_beats: 0.,
    bar: 0,
    loop_beats: None,
    time_signature: (4, 4),
};

fn bundle() -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("Fixture.clap");
    let library = Path::new(env!("CARGO_BIN_EXE_plugin-probe"))
        .with_file_name("examples/libclap_fixture.dylib");
    let code = path.join("Contents/MacOS");
    fs::create_dir_all(&code).unwrap();
    let _ = fs::remove_file(code.join("Fixture"));
    fs::copy(library, code.join("Fixture")).unwrap();
    fs::write(
        path.join("Contents/Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Fixture</string>
<key>CFBundleIdentifier</key><string>org.moss.clap-fixture</string>
<key>CFBundlePackageType</key><string>BNDL</string>
</dict></plist>"#,
    )
    .unwrap();
    path
}

fn request<T>(future: impl Future<Output = Result<T, PluginError>>) -> T {
    wait_for(future, LONG).expect("timeout").unwrap()
}

fn until(mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + LONG;
    while !ready() {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(10))
    }
}

fn play(a: &mut dyn AudioProcessor, notes: &[NoteEvent]) -> [f32; 128] {
    let mut l = [0.25; 128];
    let mut r = [0.75; 128];
    a.process(&CLOCK, notes, Instant::now() + LONG, &mut l, &mut r);
    assert_eq!(l, r);
    l
}
fn on(key: u8) -> NoteEvent {
    NoteEvent {
        key,
        offset: 0,
        kind: NoteKind::On { velocity: 0.75 },
    }
}

fn main() {
    moss_plugin_host::run_child_if_requested();
    // SAFETY: set before launching threads or children.
    unsafe { env::set_var("MOSS_TEST_HIDDEN_EDITOR", "1") }
    let path = bundle();
    let au = path.with_extension("component");
    fs::create_dir_all(au.join("Contents/MacOS")).unwrap();
    fs::copy(
        path.join("Contents/MacOS/Fixture"),
        au.join("Contents/MacOS/Fixture"),
    )
    .unwrap();
    fs::write(
        au.join("Contents/Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Fixture</string>
<key>CFBundleIdentifier</key><string>org.moss.au-fixture</string>
<key>CFBundlePackageType</key><string>BNDL</string>
<key>AudioComponents</key><array><dict>
<key>type</key><string>aufx</string><key>subtype</key><string>gain</string>
<key>manufacturer</key><string>MssT</string><key>version</key><integer>65536</integer>
<key>name</key><string>Moss: Path Gain</string>
<key>factoryFunction</key><string>MossTestFactory</string>
</dict></array></dict></plist>"#,
    )
    .unwrap();
    let units = moss_plugin_host::scan_build(&au, LONG).unwrap();
    assert_eq!(units[0].id, PluginId::audio_unit(*b"aufxgainMssT\0\0\0\0"));
    assert_eq!(units[0].name, "Path Gain");
    let fault = path.join("fault");
    fs::write(&fault, []).unwrap();
    let infos = moss_plugin_host::scan_build(&path, LONG).unwrap();
    assert_eq!(infos.len(), 3);
    let (fx, synth, octave) = (&infos[0], &infos[1], &infos[2]);
    assert_eq!(fx.id, PluginId::clap("org.moss.gain"));
    assert_eq!(fx.categories, "Fx|Dynamics");
    assert_eq!(synth.clap_id, "org.moss.synth");
    assert_eq!(synth.categories, "Instrument|Synth");
    assert_eq!(octave.categories, "Fx|MIDI");
    fs::write(&fault, [5]).unwrap();
    let (_, stderr) = moss_plugin_host::scan_build(&path, LONG).unwrap_err();
    assert_eq!(stderr.last().unwrap(), "scan stopped");
    assert!(stderr.iter().map(String::len).sum::<usize>() <= 4096);
    fs::write(&fault, []).unwrap();
    if env::args().any(|s| s == "--scan-only") {
        return;
    }
    let (unit, audio) = request(PluginProcess::load_offline(&units[0], CONFIG));
    assert!(!request(unit.parameters()).is_empty());
    drop((unit, audio));
    for mode in 1..=4 {
        fs::write(&fault, [mode]).unwrap();
        let check = moss_plugin_host::check(fx, None);
        assert!(!check.problems.is_empty(), "{check:?}");
        match mode {
            1 => {
                assert!(check.ended.unwrap().contains("77"));
                assert_eq!(check.stderr.last().unwrap(), "fixture stopped");
            }
            2 => assert_eq!(check.ended.as_deref(), Some("Timed out")),
            3 => {
                assert!(check.problems[0].contains("non-finite"));
                assert!(!check.remarks.iter().any(|r| r.contains("audible")));
            }
            _ => assert!(check.problems[0].contains("parameter")),
        }
    }
    // Only with a save its values become known. That is no fault.
    fs::write(&fault, [6]).unwrap();
    let check = moss_plugin_host::check(fx, None);
    assert!(
        check.problems.is_empty() && check.settings_match,
        "{check:?}"
    );
    // Looks at the former build only when all of the new one is tried. It may have
    // changed by then.
    fs::write(&fault, []).unwrap();
    let mut asked = 0;
    let break_it = || {
        asked += 1;
        fs::write(&fault, [1]).unwrap();
        None
    };
    let check = moss_plugin_host::check_until_cancelled(fx, break_it, &AtomicBool::new(false));
    assert!(
        check.problems.is_empty() && check.settings_match,
        "{check:?}"
    );
    assert_eq!(asked, 1);
    fs::write(fault, []).unwrap();
    for info in [fx, synth] {
        let check = moss_plugin_host::check(info, Some(info));
        assert!(check.problems.is_empty(), "{check:?}");
        assert!(check.heard && check.repeatable && check.settings_match);
        assert!(!check.quiet && check.peak > 1. && check.blocks > 512);
        assert_eq!(check.parameters.len(), 3);
        assert_eq!(check.parameters[0].text, ["0", "2", "1"]);
        assert!(check.takes_notes && !check.sends_notes);
    }
    let check = moss_plugin_host::check(octave, None);
    assert!(check.problems.is_empty(), "{check:?}");
    assert!(check.takes_notes && check.sends_notes && check.heard);
    let (p, mut a) = request(PluginProcess::load(octave, CONFIG));
    assert!(p.takes_notes() && p.sends_notes() && a.sends_notes());
    assert!(a.only_makes_notes());
    let pass = |a: &mut dyn AudioProcessor, notes: &[NoteEvent]| {
        let (mut l, mut r) = ([0.25; 128], [0.75; 128]);
        a.process(&CLOCK, notes, Instant::now() + LONG, &mut l, &mut r);
        (l, r)
    };
    let sound = pass(&mut *a, &[on(60)]);
    assert_eq!(sound, ([0.25; 128], [0.75; 128]));
    assert_eq!(a.sent_notes(), [on(72)]);
    // The restart for a new setting ends the note.
    request(p.set_parameter(1, 0.5));
    let mut sent = Vec::new();
    until(|| {
        pass(&mut *a, &[]);
        sent.extend_from_slice(a.sent_notes());
        !sent.is_empty()
    });
    let off = NoteKind::Off;
    assert_eq!(
        sent[0],
        NoteEvent {
            kind: off,
            ..on(72)
        }
    );
    drop((p, a));
    let (p, mut a) = request(PluginProcess::load_routed(fx, CONFIG, false, true));
    assert!(p.has_side_chain());
    assert_eq!(request(p.parameters()).len(), 3);
    assert_eq!(request(p.text_of(0, 0.75)), "1.5");
    assert_eq!(request(p.value_of(1, "3")), 0.75);
    request(p.set_parameter(0, 0.25));
    let state = request(p.save_state());
    a.side_chain(&[0.5; 128], &[0.5; 128]);
    let samples = play(
        &mut *a,
        &[NoteEvent {
            key: 0,
            offset: 64,
            kind: NoteKind::Parameter { id: 0, value: 0.75 },
        }],
    );
    assert_eq!(&samples[..64], &[0.5; 64]);
    assert_eq!(&samples[64..], &[1.5; 64]);
    request(p.load_state(state.clone()));
    assert_eq!(request(p.parameter_values(&[0])), [0.25]);
    assert_eq!(play(&mut *a, &[]), [0.25; 128]);
    assert!(p.take_edits().is_empty());
    request(p.open_editor());
    assert!(p.is_editor_open());
    request(p.close_editor());
    assert!(!p.is_editor_open());
    request(p.set_parameter(1, 0.5));
    until(|| p.latency() == 32);
    assert_eq!(play(&mut *a, &[]), [0.25; 128]);
    drop((p, a));

    let (p, mut a) = request(PluginProcess::load_offline(fx, CONFIG));
    request(p.load_state(state));
    assert_eq!(play(&mut *a, &[]), [1.25; 128]);
    assert!(a.has_pending_echo());
    assert_eq!(p.timing().late, 0);
    drop((p, a));

    let (p, mut a) = request(PluginProcess::load_with_outputs(
        synth, CONFIG, false, false, 2,
    ));
    assert_eq!(p.output_names(), ["Main", "Extra"]);
    assert_eq!(play(&mut *a, &[on(60)]), [0.75; 128]);
    let mut l = [0.; 128];
    let mut r = [0.; 128];
    a.output_pair(1, &mut l, &mut r);
    assert_eq!((l[0], r[0]), (1.75, 2.75));
    assert_eq!(play(&mut *a, &[on(0)]), [0.; 128]);
    until(|| matches!(p.health(), Health::Ended(_)));
    assert!(matches!(
        wait_for(p.save_state(), LONG),
        Some(Err(PluginError::Ended(_)))
    ));
    let (p, mut a) = request(PluginProcess::load(synth, CONFIG));
    assert_eq!(play(&mut *a, &[on(1)]), [0.; 128]);
    until(|| p.health() == Health::NotResponding);
    p.kill();
    until(|| matches!(p.health(), Health::Ended(_)));
}
