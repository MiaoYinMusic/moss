//! Test engine setup and device changes.

use std::sync::Mutex;

use moss_project_model::TICKS_PER_QUARTER as BEAT;

use super::*;
use crate::engine::playback_plan::{Fade, PlanNote, PlanTrack};
use crate::processor::{NoteEvent, NoteKind, Transport};
use crate::renderer::track::MAX_SLOTS;
use crate::test_synth::TestSynth;

const RATE: f64 = 48_000.0;

fn millis(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

/// Instrument tracks that hold a note for eight beats.
fn song(keys: &[TrackKey]) -> Plan {
    let tracks = keys.iter().map(|key| PlanTrack {
        key: *key,
        is_instrument: true,
        notes: PlanNote::sorted([PlanNote {
            start: 0,
            end: 8 * BEAT,
            key: 60,
            velocity: 1.0,
        }]),
        ..PlanTrack::default()
    });
    Plan {
        tracks: tracks.collect(),
        ..Plan::default()
    }
}

fn synth() -> Option<Box<dyn AudioProcessor>> {
    Some(Box::new(TestSynth::new(RATE)))
}

/// Counts how many of them are alive, and checks where they are dropped.
struct Counted(Arc<Mutex<i32>>, std::thread::ThreadId);

impl Counted {
    fn boxed(alive: &Arc<Mutex<i32>>) -> Option<Box<dyn AudioProcessor>> {
        *alive.lock().unwrap() += 1;
        let here = std::thread::current().id();
        Some(Box::new(Self(alive.clone(), here)))
    }
}

impl AudioProcessor for Counted {
    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        _: &mut [f32],
        _: &mut [f32],
    ) {
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        assert_eq!(std::thread::current().id(), self.1);
        *self.0.lock().unwrap() -= 1;
    }
}

#[test]
fn tracks_have_their_own_processors_and_meters() {
    let mut engine = Engine::offline(song(&[1, 2]), RATE);
    engine.set_processor(1, 0, synth());
    engine.play();
    let audio = engine.advance(millis(200));
    assert!(audio.iter().any(|sample| sample.abs() > 0.1));
    assert!(engine.take_track_levels(1)[0] > 0.1);
    // No instrument, no sound.
    assert_eq!(engine.take_track_levels(2), [0.0; 2]);
    assert_eq!(engine.take_track_levels(99), [0.0; 2]);
    assert!(engine.take_meters().levels[1] > 0.1);
    engine.set_bypass(1, 0, true);
    engine.advance(millis(100));
    engine.take_track_levels(1);
    engine.advance(millis(100));
    assert_eq!(engine.take_track_levels(1), [0.0; 2]);
}

#[test]
fn processors_come_back_when_they_are_replaced_or_their_track_is_gone() {
    let alive = Arc::default();
    let mut engine = Engine::offline(song(&[1]), RATE);
    engine.set_processor(1, 0, Counted::boxed(&alive));
    engine.set_processor(1, MAX_SLOTS - 1, Counted::boxed(&alive));
    // Before the plan knows the track.
    engine.set_processor(2, 0, Counted::boxed(&alive));
    engine.advance(millis(50));
    assert!(engine.poll().is_empty());
    engine.set_processor(1, 0, None);
    engine.set_processor(1, MAX_SLOTS, Counted::boxed(&alive));
    engine.advance(millis(50));
    let returned = engine.poll();
    assert_eq!((returned.len(), *alive.lock().unwrap()), (2, 4));
    drop(returned);

    engine.set_plan(song(&[2]));
    engine.advance(millis(50));
    assert_eq!(engine.poll().len(), 1);
    engine.set_plan(song(&[]));
    engine.advance(millis(50));
    assert_eq!(engine.poll().len(), 1);
    assert_eq!(*alive.lock().unwrap(), 0);

    engine.set_processor(3, 0, Counted::boxed(&alive));
    engine.advance(millis(50));
    drop(engine);
    assert_eq!(*alive.lock().unwrap(), 0);
}

#[test]
fn plans_do_not_pile_up_when_audio_has_stopped() {
    let mut engine = Engine::offline(song(&[1]), RATE);
    engine.set_processor(1, 0, synth());
    for _ in 0..5_000 {
        engine.set_plan(song(&[1]));
    }
    assert!(engine.outbox.len() <= 1);
    // The last one wins once it goes on.
    engine.set_plan(song(&[]));
    engine.play();
    for _ in 0..20 {
        engine.advance(millis(20));
        drop(engine.poll());
    }
    let audio = engine.advance(millis(20));
    assert!(audio.iter().all(|sample| *sample == 0.0));
}

#[test]
fn clips_that_stay_the_same_are_recognised_although_they_were_built_again() {
    let samples: Arc<[f32]> = [0.5; 200_000].into();
    let build = |gain: f32| {
        let clip = PlanClip {
            reversed: false,
            start: 0,
            end: 4 * BEAT,
            samples: samples.clone(),
            first_frame: 0,
            gain,
            fade_in: Fade::default(),
            fade_out: Fade::default(),
        };
        let mut plan = song(&[1]);
        plan.tracks[0].clips = [clip].into();
        plan
    };
    let mut engine = Engine::offline(build(1.0), RATE);
    let first = engine.tracks[&1].clips.clone();
    engine.play();
    engine.set_plan(build(1.0));
    assert!(Arc::ptr_eq(&engine.tracks[&1].clips, &first));
    assert_eq!(engine.advance(millis(50)).last(), Some(&0.5));
    engine.set_plan(build(0.5));
    assert!(!Arc::ptr_eq(&engine.tracks[&1].clips, &first));
    assert_eq!(engine.advance(millis(50)).last(), Some(&0.25));
}

/// What happens while there is no device to play on.
fn without_device(plan: Plan) -> Engine {
    let mut engine = Engine::new(plan, RATE, Arc::default(), Driver::None);
    engine.problem = Some("There is no audio output.".to_owned());
    engine.retry_at = Instant::now() + Duration::from_secs(3_600);
    engine
}

#[test]
fn without_a_device_processors_still_come_back() {
    let alive = Arc::default();
    let mut engine = without_device(song(&[1]));
    assert!(engine.has_failed());
    engine.set_processor(1, 0, Counted::boxed(&alive));
    engine.set_processor(1, 0, Counted::boxed(&alive));
    let returned = engine.poll();
    assert_eq!(returned.len(), 1);
    drop(returned);
    engine.set_plan(song(&[]));
    drop(engine.poll());
    assert_eq!(*alive.lock().unwrap(), 0);
    engine.seek(3 * BEAT);
    assert_eq!(engine.playhead(), (3 * BEAT) as f64);
    assert!(engine.advance(millis(10)).is_empty());
}

#[test]
fn an_unresponsive_output_refuses_a_new_buffer_size() {
    let mut engine = without_device(Plan::default());
    engine.driver = Driver::Changing;

    let result = engine.set_output(None, 64);

    assert!(matches!(result, Err(EngineError::Unresponsive)));
    assert_eq!(engine.wanted_frames, 256);
    assert!(engine.has_failed());
}

#[test]
fn the_renderer_survives_its_stream() {
    let alive = Arc::default();
    let mut engine = without_device(song(&[1]));
    engine.set_processor(1, 0, Counted::boxed(&alive));
    drop(engine.poll());
    let Driver::None(renderer) = std::mem::replace(&mut engine.driver, Driver::Changing) else {
        panic!("there is no device");
    };
    // A callback that is at work when the stream has to go.
    let cell = RendererCell::new(renderer);
    std::thread::scope(|scope| {
        let (started, wait) = std::sync::mpsc::channel();
        let cell = &cell;
        scope.spawn(move || {
            cell.borrow(|_| {
                started.send(()).unwrap();
                std::thread::sleep(millis(30));
            });
        });
        wait.recv_timeout(Duration::from_secs(30)).unwrap();
        engine.driver = Driver::None(cell.take().unwrap());
    });
    // A late one finds nothing.
    cell.borrow(|_| panic!("the renderer was taken"));
    assert_eq!(*alive.lock().unwrap(), 1);
    drop(engine);
    assert_eq!(*alive.lock().unwrap(), 0);
}

#[test]
fn a_call_goes_on_at_another_output() {
    let mut engine = Engine::offline(Plan::default(), RATE);
    let mut voice = engine.take_voice_output().unwrap();
    engine.advance(millis(5));
    voice.push(&vec![0.5; voice.wanted()]);
    let Driver::Offline { renderer, .. } = std::mem::replace(&mut engine.driver, Driver::Changing)
    else {
        panic!("it is offline");
    };
    // The old output closes, there is none for a while, and then another one opens.
    engine.driver = Driver::None(RendererCell::new(renderer).take().unwrap());
    engine.retry_at = Instant::now() + Duration::from_secs(3_600);
    drop(engine.poll());
    // It stays full meanwhile, and nothing waits.
    assert_eq!(voice.wanted(), 0);
    let Driver::None(renderer) = std::mem::replace(&mut engine.driver, Driver::Changing) else {
        panic!("there is no device");
    };
    let cell = RendererCell::new(renderer);
    let mut output = [0.0; 2 * 512];
    cell.borrow(|renderer| {
        (engine.shared).callback(renderer, &mut output, 2, RATE, 1, 1);
    });
    assert_eq!(output[2 * 300..], [0.5; 2 * 212]);
    assert!(voice.wanted() > 0);
    assert!(voice.push(&[0.5; 100]) == 100);
}

#[test]
fn seeking_to_the_same_tick_separates_what_was_heard() {
    let mut engine = Engine::offline(Plan::default(), RATE);
    engine.play();
    engine.advance(millis(100));
    let mut times = Vec::new();
    for _ in 0..2 {
        times.push(engine.host_time());
        engine.advance(millis(32));
        engine.seek(engine.playhead().round() as Ticks);
        engine.advance(millis(20));
    }
    times.push(engine.host_time());
    let heard: Vec<_> = (times.into_iter())
        .map(|time| engine.heard_at(time).unwrap())
        .collect();
    assert!(heard.iter().all(|heard| heard.playing));
    assert!(heard.is_sorted_by(|a, b| a.seeks < b.seeks));
    assert_eq!(heard[2].seeks, engine.seeks());
}

#[test]
fn a_seek_goes_on_in_the_pass_that_is_heard_but_a_start_after_a_stop_does_not() {
    let mut engine = Engine::offline(Plan::default(), RATE);
    engine.set_loop(Some((0, BEAT)));
    engine.play();
    // Two beats per second.
    engine.advance(millis(1_250));
    engine.seek(0);
    assert_eq!(engine.playhead_and_pass(), (0., 2));
    engine.stop();
    engine.seek(0);
    engine.play();
    // Nothing of it is rendered yet, and the third pass is still heard.
    assert_eq!(engine.playhead_and_pass(), (0., 0));
    engine.advance(millis(750));
    assert_eq!(engine.playhead_and_pass().1, 1);
}

#[test]
fn the_playhead_shows_the_count_in_and_then_the_destination_of_a_seek() {
    let mut engine = Engine::offline(Plan::default(), RATE);
    let beats = |engine: &Engine| engine.playhead() / BEAT as f64;
    engine.record(0, 2);
    assert_eq!(beats(&engine), -8.0);
    // Two beats per second.
    engine.advance(millis(1_000));
    assert!((beats(&engine) + 6.0).abs() < 0.02);
    engine.advance(millis(3_500));
    assert!((beats(&engine) - 1.0).abs() < 0.02);
    engine.seek(BEAT);
    engine.seek(2 * BEAT);
    // At once, although nothing was rendered.
    assert_eq!(beats(&engine), 2.0);
}

#[test]
fn a_live_note_is_heard_after_the_latency_that_is_reported() {
    let mut engine = Engine::offline(Plan::default(), RATE);
    engine.set_processor(7, 0, synth());
    engine.set_plan(song(&[7]));
    engine.set_live_track(Some(7));
    engine.advance(millis(100));
    let on = NoteKind::On { velocity: 1.0 };
    assert!(engine.live_input().push(engine.host_time(), on, 64));
    let audio = engine.advance(millis(100));
    let first = audio.iter().position(|sample| *sample != 0.0).unwrap() / 2;
    let expected = engine.live_latency().as_secs_f64() * RATE;
    // The sine starts at zero, so its second sample is the first to be seen.
    assert!((first as f64 - expected).abs() < 2.0, "{first} {expected}");
}

#[test]
fn muting_silences_the_speakers_but_not_the_meters() {
    let mut engine = Engine::offline(song(&[1]), RATE);
    engine.set_processor(1, 0, synth());
    engine.set_muted(true);
    engine.play();
    let audio = engine.advance(millis(100));
    assert!(audio.iter().all(|sample| *sample == 0.0));
    let meters = engine.take_meters();
    assert!(meters.levels[0] > 0.1 && meters.load > 0.0);
}

/// Only the Mac tells the latency of an output before it plays.
#[test]
fn the_latency_that_the_callback_measures_is_that_of_the_output() {
    let mut engine = Engine::offline(song(&[1]), 48_000.0);
    // Micros, and what is known then.
    for (measured, known) in [(0, 0), (3_000, 3_000), (32_000, 32_000), (32_900, 32_000)] {
        let after = Duration::from_micros(measured);
        engine.shared.set_heard_after(after);
        assert!(engine.poll().is_empty());
        assert_eq!(engine.output().latency, Duration::from_micros(known));
    }
}

/// Opens the real output, muted. Run it with
/// `cargo test -p moss-audio-engine -- --ignored --nocapture real_output`.
#[test]
#[ignore = "needs a sound card"]
fn the_real_output_plays_at_the_right_speed_and_can_be_changed() {
    println!("{:#?}", crate::output_devices());
    for (rate, buffer_frames) in [(48_000.0, 256), (44_100.0, 128)] {
        let options = EngineOptions {
            sample_rate: rate,
            buffer_frames,
            output: None,
            muted: true,
        };
        let mut engine = Engine::start(song(&[1]), options);
        assert_eq!(engine.problem(), None);
        engine.set_processor(1, 0, synth());
        engine.play();
        for (change, id) in [(512, None), (64, Some(engine.output().id.clone()))] {
            std::thread::sleep(millis(500));
            let (before, at) = (engine.playhead(), crate::host_time());
            let heard = engine.heard_at(at).unwrap();
            std::thread::sleep(millis(500));
            let beats = (engine.playhead() - before) / BEAT as f64;
            println!(
                "{}, live {:.1?}, {beats:.3} beats in half a second, {heard:?}, {:?}",
                engine.output(),
                engine.live_latency(),
                engine.take_meters(),
            );
            assert!((beats - 1.0).abs() < 0.05);
            assert!(engine.poll().is_empty());
            engine.set_output(id, change).unwrap();
        }
        let error = engine.set_output(Some("nonsense".to_owned()), 256);
        println!("{}", error.unwrap_err());
        // The old one goes on.
        assert!(!engine.has_failed());
        assert_eq!(engine.output().buffer_frames, 64);
        // What a device does that is unplugged.
        let before = engine.playhead();
        engine.shared.failed.store(true, Relaxed);
        assert!(engine.poll().is_empty());
        std::thread::sleep(millis(300));
        assert!(!engine.has_failed() && engine.playhead() > before + BEAT as f64 / 4.0);
    }
    assert_eq!(crate::allocation_violations(), 0);
}

#[test]
fn rebuilt_mixer_curves_reach_the_audio_thread_with_the_same_points() {
    use moss_project_model::{Curve, Motion};
    let build = || {
        let mut plan = song(&[1, 2]);
        let curve = Curve::new(Motion::Fader, [(0, -6.), (BEAT, 0.)]);
        plan.tracks[0].automation.volume = curve.clone();
        plan.tracks[0].sends = [crate::PlanSend {
            to: 2,
            tap: crate::Tap::PostPan,
            gain: 1.,
            curve,
            is_off: false,
        }]
        .into();
        plan
    };
    let plan = build();
    let first = plan.tracks[0].automation.volume.clone().unwrap();
    let mut engine = Engine::offline(plan, RATE);
    engine.set_plan(build());
    engine.advance(millis(10));
    drop(engine.poll());
    engine.set_plan(song(&[1, 2]));
    engine.advance(millis(10));
    let Ok(Garbage::Plan(old)) = engine.garbage.pop() else {
        panic!("missing old plan")
    };
    let t = &old.plan.tracks[0];
    for curve in [&t.automation.volume, &t.sends[0].curve] {
        assert!(std::ptr::eq(
            curve.as_ref().unwrap().points(),
            first.points()
        ));
    }
}

#[test]
fn refused_realtime_priority_shows_until_the_engine_is_gone() {
    let mut engine = Engine::offline(Plan::default(), RATE);
    assert!(!engine.realtime_denied());
    engine.shared.realtime_denied.store(true, Relaxed);
    assert!(engine.realtime_denied());
    drop(engine.poll());
    assert!(engine.realtime_denied());
}

#[cfg(target_os = "linux")]
mod without_a_sink {
    use cpal::DeviceDirection::{Duplex, Input};

    use super::*;
    use crate::devices::test_host;

    const MIC: (&str, cpal::DeviceDirection) = ("alsa_input.usb-mic.mono-fallback", Input);
    const SINK: (&str, cpal::DeviceDirection) =
        ("alsa_output.pci-0000_01_00.1.hdmi-stereo", Duplex);
    const INTERFACE: (&str, cpal::DeviceDirection) =
        ("alsa_output.usb-interface.analog-stereo", Duplex);

    fn start(output: Option<&str>) -> Engine {
        let options = EngineOptions {
            sample_rate: RATE,
            buffer_frames: 256,
            output: output.map(str::to_owned),
            muted: true,
        };
        Engine::start(song(&[1]), options)
    }

    fn plays_frames(engine: &Engine, frames: u32) {
        let Driver::Device { renderer, .. } = &engine.driver else {
            panic!("no output stream");
        };
        let position = || {
            let mut tick = f64::NAN;
            renderer.borrow(|renderer| tick = renderer.position());
            tick
        };
        let before = position();
        test_host::play_a_buffer(crate::now_nanos(), 0);
        let samples_per_tick = moss_project_model::Bpm::default().samples_per_tick(RATE);
        let played = (position() - before) * samples_per_tick;
        assert!(
            (played - f64::from(frames)).abs() < 1e-6,
            "played {played} frames, expected {frames}"
        );
    }

    fn no_output() -> String {
        EngineError::NoOutputDevice.to_string()
    }

    #[test]
    fn the_default_output_warns() {
        let _host = test_host::install(&[MIC]);
        let engine = start(None);
        assert_eq!(engine.problem(), Some(no_output().as_str()));
    }

    #[test]
    fn a_saved_stand_in_warns_and_cannot_be_chosen() {
        let _host = test_host::install(&[MIC]);
        for id in ["sink_default", "output_default"] {
            let mut engine = start(Some(id));
            assert_eq!(engine.problem(), Some(no_output().as_str()), "{id}");
            let chosen = engine.set_output(Some(id.to_owned()), 256);
            assert!(matches!(chosen, Err(EngineError::NoOutputDevice)), "{id}");
            assert_eq!(engine.problem(), Some(no_output().as_str()), "{id}");
        }
    }

    #[test]
    fn a_saved_stand_in_opens_the_default_once_there_is_a_sink() {
        let _host = test_host::install(&[MIC, SINK]);
        let engine = start(Some("sink_default"));
        assert_eq!(engine.problem(), None);
    }

    /// Unplugged while it plays, or not switched on yet when the song opens.
    #[test]
    fn a_chosen_output_that_comes_back_is_used_again() {
        let mut played = Vec::new();
        for is_there_at_first in [true, false] {
            let all = [SINK, INTERFACE];
            let first = test_host::install(&all[..1 + usize::from(is_there_at_first)]);
            let mut engine = start(Some(INTERFACE.0));
            assert_eq!(engine.output().id == INTERFACE.0, is_there_at_first);
            drop(first);
            let without = test_host::install(&[SINK]);
            if is_there_at_first {
                engine.shared.failed.store(true, Relaxed);
            }
            drop(engine.poll());
            assert_eq!(engine.output().id, "output_default");
            assert_eq!(engine.problem(), None);
            drop(without);
            let _host = test_host::install(&all);
            let limit = Instant::now() + 5 * RETRY;
            while engine.output().id != INTERFACE.0 && Instant::now() < limit {
                std::thread::sleep(millis(20));
                drop(engine.poll());
                engine.look_for_output();
            }
            played.push(engine.output().id.clone());
        }
        assert_eq!(played, [INTERFACE.0; 2]);
    }

    /// Each try is a gap in the sound.
    #[test]
    fn a_chosen_output_that_cannot_be_opened_is_tried_once() {
        const BUSY: (&str, cpal::DeviceDirection) = (test_host::BUSY, Duplex);
        let look = |engine: &mut Engine| {
            engine.retry_at = Instant::now();
            let has_tried = engine.look_for_output();
            assert_eq!(engine.output().id, "output_default");
            has_tried
        };
        let with = test_host::install(&[SINK, BUSY]);
        let mut engine = start(Some(BUSY.0));
        assert_eq!([(); 3].map(|()| look(&mut engine)), [true, false, false]);
        drop(with);
        let without = test_host::install(&[SINK]);
        assert!(!look(&mut engine));
        drop(without);
        let _with = test_host::install(&[SINK, BUSY]);
        assert_eq!([(); 3].map(|()| look(&mut engine)), [true, false, false]);
        assert_eq!(engine.problem(), None);
    }

    /// Nobody has to choose another one in between, or to wait.
    #[test]
    fn the_same_output_can_be_chosen_again_while_another_one_plays() {
        let without = test_host::install(&[SINK]);
        let mut engine = start(Some(INTERFACE.0));
        assert!(engine.choose_output_again().is_err());
        assert_eq!(engine.output().id, "output_default");
        drop(without);
        let with = test_host::install(&[SINK, INTERFACE]);
        engine.choose_output_again().unwrap();
        assert_eq!(engine.output().id, INTERFACE.0);
        // It plays, so nothing is opened. That would fail now.
        drop(with);
        let _without = test_host::install(&[SINK]);
        engine.choose_output_again().unwrap();
        assert_eq!(engine.output().id, INTERFACE.0);
    }

    #[test]
    fn losing_the_last_sink_while_playing_warns() {
        let host = test_host::install(&[MIC, SINK]);
        let mut engine = start(None);
        assert_eq!(engine.problem(), None);
        drop(host);
        let _host = test_host::install(&[MIC]);
        engine.shared.device_changed.store(true, Relaxed);
        drop(engine.poll());
        drop(engine.poll());
        assert_eq!(engine.problem(), Some(no_output().as_str()));
    }

    #[test]
    fn an_input_beside_any_output_is_a_risk() {
        let _host = test_host::install(&[MIC, SINK]);
        let engine = start(None);
        let input = engine.open_input(None).unwrap();
        assert!(engine.feedback_risk(&input));
    }

    #[test]
    fn the_output_keeps_its_buffer_when_the_open_input_refuses_the_change() {
        let mic = test_host::REFUSES_64;
        let _host = test_host::install(&[(mic, Input), SINK]);
        let mut engine = start(Some(SINK.0));
        drop(engine.open_input(Some(mic)).unwrap());
        engine.play();

        engine.set_output(Some(SINK.0.to_owned()), 64).unwrap();
        assert_eq!(engine.output().buffer_frames, 64);
        plays_frames(&engine, 64);
        let refused = engine.open_input(Some(mic));
        assert!(matches!(
            refused,
            Err(EngineError::Stream(error))
                if matches!(error.kind(), cpal::ErrorKind::UnsupportedOperation)
        ));
        engine.restore_output(Some(SINK.0.to_owned()), 256);
        assert_eq!(engine.output().id, SINK.0);
        assert_eq!(engine.output().buffer_frames, 256);
        assert_eq!(engine.problem(), None);
        plays_frames(&engine, 256);
        let restored = engine.open_input(Some(mic)).unwrap();
        assert!(restored.is_connected());

        drop(restored);
        engine.set_output(Some(SINK.0.to_owned()), 128).unwrap();
        let replacement = engine.open_input(Some(mic)).unwrap();
        assert_eq!(replacement.info().id, mic);
        assert_eq!(engine.output().buffer_frames, 128);
        plays_frames(&engine, 128);
    }

    #[test]
    fn the_fallback_output_uses_the_old_buffer_after_the_input_refuses() {
        let mic = test_host::REFUSES_64;
        let devices = [(mic, Input), SINK, INTERFACE];
        let host = test_host::install(&devices);
        let mut engine = start(Some(INTERFACE.0));
        drop(engine.open_input(Some(mic)).unwrap());
        engine.play();
        drop(host);
        let without_interface = test_host::install(&devices[..2]);

        engine.set_output(Some(SINK.0.to_owned()), 64).unwrap();
        assert_eq!(engine.output().buffer_frames, 64);
        plays_frames(&engine, 64);
        let refused = engine.open_input(Some(mic));
        assert!(matches!(
            refused,
            Err(EngineError::Stream(error))
                if matches!(error.kind(), cpal::ErrorKind::UnsupportedOperation)
        ));
        engine.restore_output(Some(INTERFACE.0.to_owned()), 256);
        assert_eq!(engine.output().id, "output_default");
        assert_eq!(engine.output().buffer_frames, 256);
        assert_eq!(engine.problem(), None);
        plays_frames(&engine, 256);
        let input = engine.open_input(Some(mic)).unwrap();
        assert!(input.is_connected());

        drop(without_interface);
        let _host = test_host::install(&devices);
        engine.choose_output_again().unwrap();
        assert_eq!(engine.output().id, INTERFACE.0);
        assert_eq!(engine.output().buffer_frames, 256);
        plays_frames(&engine, 256);
    }

    /// PipeWire says when a cycle begins, and how long the sound then takes to the device.
    #[test]
    fn the_way_to_the_device_counts() {
        const WAY: u64 = 20_000_000;
        let _host = test_host::install(&[MIC, SINK]);
        let mut engine = start(None);
        engine.play();
        let start = crate::now_nanos();
        for buffer in 0..4 {
            test_host::play_a_buffer(start + nanos_of(256 * buffer, RATE), WAY);
        }
        drop(engine.poll());
        assert_eq!(engine.output().latency, Duration::from_nanos(WAY));
        let tick = |after: u64| {
            let at = crate::host_time_from_nanos(start + after);
            engine.heard_at(at).map_or(0.0, |heard| heard.tick)
        };
        assert_eq!(tick(WAY / 2), 0.0, "it is still on its way");
        assert!(tick(WAY + 10_000_000) > 0.0);
    }

    /// PipeWire moves a stream from Bluetooth to an output that takes no time at all.
    #[test]
    fn the_way_to_the_last_device_does_not_count_for_the_next() {
        const WAY: u64 = 200_000_000;
        let _host = test_host::install(&[MIC, SINK]);
        let mut engine = start(None);
        let start = crate::now_nanos();
        for (buffer, way) in [WAY, 0].into_iter().enumerate() {
            test_host::play_a_buffer(start + nanos_of(256 * buffer as u64, RATE), way);
            drop(engine.poll());
            assert_eq!(engine.output().latency, Duration::from_nanos(way));
        }
    }
}
