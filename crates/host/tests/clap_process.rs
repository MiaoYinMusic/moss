//! Run after building the clap_fixture example. No audio device or visible editor.
use moss_engine::{AudioProcessor, NoteEvent, NoteKind, Transport};
use moss_host::{AudioConfig, Health, PluginError, PluginId, PluginProcess, wait_for};
use std::path::{Path, PathBuf};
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
    a.process(
        &CLOCK,
        notes,
        Instant::now() + Duration::from_secs(1),
        &mut l,
        &mut r,
    );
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
    moss_host::run_child_if_requested();
    // SAFETY: set before launching threads or children.
    unsafe { env::set_var("MOSS_TEST_HIDDEN_EDITOR", "1") }
    let infos = moss_host::scan_bundle(&bundle(), LONG).unwrap();
    assert_eq!(infos.len(), 2);
    let (fx, synth) = (&infos[0], &infos[1]);
    assert_eq!(fx.id, PluginId::clap("org.moss.gain"));
    assert_eq!(fx.categories, "Fx|Dynamics");
    assert_eq!(synth.clap_id, "org.moss.synth");
    assert_eq!(synth.categories, "Instrument|Synth");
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
