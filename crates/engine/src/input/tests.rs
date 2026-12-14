use moss_model::{TICKS_PER_QUARTER as BEAT, Ticks};

use super::*;
use crate::clock::host_time_from_nanos;
use crate::{Engine, Plan, PlanClip, PlanTrack};

const RATE: f64 = 48_000.0;
/// At 120 bpm.
const FRAMES_PER_BEAT: usize = 24_000;

/// Somebody who plays a click at the very moment when one is heard, in a room with a
/// sound card that has a latency in both directions.
struct Studio {
    engine: Engine,
    input: AudioInput,
    feed: OfflineInput,
    output_latency: u64,
    input_latency: u64,
    input_rate: f64,
    /// All that was played so far, the left channel.
    played: Vec<f32>,
    /// Frames that the input has recorded so far.
    recorded: usize,
}

impl Studio {
    /// Clicks at these positions are heard over and over.
    fn new(clicks: &[Ticks], latencies_ms: (f64, f64), input_rate: f64) -> Self {
        let (output_latency, input_latency) = latencies_ms;
        let nanos = |ms: f64| (ms * 1e6) as u64;
        let mut samples = vec![0.0; 200];
        (samples[0], samples[1]) = (0.5, 0.5);
        let samples: Arc<[f32]> = samples.into();
        let clips: Arc<[_]> = (clicks.iter())
            .map(|start| PlanClip {
                start: *start,
                end: start + BEAT,
                samples: samples.clone(),
                first_frame: 0,
                gain: 1.0,
                fade_in: 0,
                fade_out: 0,
            })
            .collect();
        let track = PlanTrack {
            key: 1,
            clips,
            ..PlanTrack::default()
        };
        let plan = Plan {
            tracks: vec![track],
            ..Plan::default()
        };
        let engine = Engine::offline(plan, RATE);
        engine.set_output_latency(nanos(output_latency));
        let latency = Duration::from_nanos(nanos(input_latency));
        let (input, feed) = engine.open_offline_input(input_rate, false, latency);
        Self {
            engine,
            input,
            feed,
            output_latency: nanos(output_latency),
            input_latency: nanos(input_latency),
            input_rate,
            played: Vec::new(),
            recorded: 0,
        }
    }

    /// Lets time pass: the engine plays, and the input records what is heard.
    fn run(&mut self, millis: u64) {
        let audio = self.engine.advance(Duration::from_millis(millis));
        self.played.extend(audio.iter().step_by(2));
        let now = self.played.len() as f64 / RATE * 1e9;
        // Buffers of an odd size. They can only hold what was captured by now.
        let frames = 331;
        while (self.recorded + frames) as f64 / self.input_rate * 1e9 < now {
            let captured_at = self.recorded as f64 / self.input_rate * 1e9;
            let buffer: Vec<_> = (0..frames)
                .map(|frame| {
                    let time = captured_at + frame as f64 / self.input_rate * 1e9;
                    self.heard_between(time, time + 1e9 / self.input_rate)
                })
                .collect();
            (self.feed).feed(&buffer, host_time_from_nanos(captured_at as u64));
            self.recorded += frames;
        }
    }

    /// The sound that came out of the hardware of the input in this time.
    fn heard_between(&self, from: f64, until: f64) -> f32 {
        let late = (self.output_latency + self.input_latency) as f64;
        let frame = |time: f64| ((time - late) * 1e-9 * RATE - 1e-3).ceil().max(0.0) as usize;
        let range = frame(from)..frame(until).min(self.played.len());
        self.played
            .get(range)
            .map_or(0.0, |played| played.iter().copied().fold(0.0, f32::max))
    }
}

fn read_all(take: &mut Take) -> Vec<f32> {
    let mut samples = vec![0.0; 2_000_000];
    let count = take.read(&mut samples);
    samples.truncate(count);
    samples
}

/// The recorded clicks, as position and pass.
fn clicks_in(take: &mut Take) -> Vec<(f64, u32)> {
    let samples = read_all(take);
    let segments = take.segments().to_vec();
    (samples.iter().enumerate())
        .filter(|(_, sample)| **sample > 0.1)
        .map(|(frame, _)| {
            let frame = frame as u64;
            let segment = segments.iter().rfind(|segment| segment.frame <= frame);
            let segment = segment.expect("something was heard");
            (segment.tick_at(frame), segment.pass)
        })
        .collect()
}

#[test]
fn a_recording_lands_where_it_was_heard_over_the_cycle_jump() {
    // A frame of the slowest input takes 0.12 of a 960th.
    let close = BEAT as f64 / 960.0 * 0.13;
    for rate in [48_000.0, 44_100.0, 16_000.0] {
        for latencies in [(0.0, 0.0), (12.34, 7.89), (180.0, 35.0)] {
            // Right before the jump, right after it, and in between.
            let clicks = [4 * BEAT, 6 * BEAT, 7 * BEAT + BEAT * 99 / 100];
            let mut studio = Studio::new(&clicks, latencies, rate);
            studio.engine.set_loop(Some((4 * BEAT, 8 * BEAT)));
            studio.engine.seek(4 * BEAT);
            studio.run(100);
            let mut take = studio.input.start_take();
            studio.run(50);
            studio.engine.play();
            studio.run(6_500);
            take.handle().stop();
            studio.run(500);
            assert_eq!(take.handle().status(), TakeStatus::Stopped);
            let recorded = clicks_in(&mut take);
            assert_eq!(recorded.len(), 10, "{latencies:?} {recorded:?}");
            for (i, (tick, pass)) in recorded.iter().enumerate() {
                let expected = clicks[i % 3] as f64;
                assert!(
                    (tick - expected).abs() <= close,
                    "{tick} {expected} {latencies:?}"
                );
                assert_eq!(*pass as usize, i / 3);
            }
        }
    }
}

#[test]
fn a_recording_can_be_put_into_the_plan_exactly_under_the_original() {
    let mut studio = Studio::new(&[5 * BEAT], (12.0, 3.0), RATE);
    let mut take = studio.input.start_take();
    studio.engine.record(4 * BEAT, 1);
    studio.run(8_000);
    let samples = read_all(&mut take);
    // The count-in and the music are one segment, after a first one while stopped.
    let segments = take.segments();
    let segment = segments.last().unwrap();
    assert!(segments.len() <= 2, "{segments:?}");
    assert_eq!(segment.pass, 0);
    assert!(segment.tick.abs() < 0.5, "{segment:?}");
    let first = segment.frame_at((4 * BEAT) as f64).unwrap().round() as usize;
    // Before that, the metronome is in the recording too.
    let click = samples[first..].iter().position(|sample| *sample > 0.1);
    assert_eq!(click, Some(FRAMES_PER_BEAT));
}

#[test]
fn a_dropout_while_counting_in_does_not_move_the_recording() {
    let from = 4 * BEAT;
    let mut studio = Studio::new(&[5 * BEAT], (12.0, 3.0), RATE);
    let mut take = studio.input.start_take();
    studio.engine.record(from, 1);
    studio.run(1_000);
    // From now on, everything is heard 30 ms later.
    studio.output_latency += 30_000_000;
    (studio.engine).set_output_latency(studio.output_latency);
    studio.run(4_000);
    let samples = read_all(&mut take);
    // The count-in has two segments then, and only the second one leads to the music.
    let mut counting = take.segments().iter().filter(|s| s.ticks_per_frame > 0.0);
    assert_eq!(counting.clone().count(), 2);
    let segment = counting.rfind(|s| s.pass == 0 && s.tick <= from as f64);
    let first = segment.unwrap().frame_at(from as f64).unwrap().round() as usize;
    let click = samples[first..].iter().position(|sample| *sample > 0.1);
    assert_eq!(click, Some(FRAMES_PER_BEAT));
}

#[test]
fn what_is_heard_tells_the_position_of_live_notes_over_the_cycle_jump() {
    let mut studio = Studio::new(&[], (50.0, 0.0), RATE);
    studio.engine.set_loop(Some((4 * BEAT, 8 * BEAT)));
    studio.engine.record(4 * BEAT, 1);
    let live = studio.engine.live_input();
    // Heard 50 ms later, after two seconds of counting in and two per lap.
    studio.run(10_000);
    for (ms, beat, pass) in [
        (50, 0.0, 0),
        (1_050, 2.0, 0),
        (2_050, 4.0, 0),
        (4_049, 7.998, 0),
        (4_050, 4.0, 1),
        (5_050, 6.0, 1),
        (6_100, 4.1, 2),
    ] {
        let host_time = host_time_from_nanos(ms * 1_000_000 + 100);
        let heard = live.heard_at(host_time).unwrap();
        let beats = heard.tick / BEAT as f64;
        assert!((beats - beat).abs() < 1e-4, "{ms} ms: {heard:?}");
        assert_eq!((heard.pass, heard.playing), (pass, true), "{ms} ms");
        assert_eq!(live.tick_at(host_time), heard.tick);
    }
    assert_eq!(live.heard_at(0), None);
    assert_eq!(live.tick_at(0), 0.0);
}

#[test]
fn the_correction_moves_a_recording() {
    let mut studio = Studio::new(&[2 * BEAT], (10.0, 0.0), RATE);
    // The device needs 6 ms that it does not talk about.
    studio.input_latency = 6_000_000;
    studio.input.set_correction(0.006);
    let mut take = studio.input.start_take();
    studio.engine.play();
    studio.run(2_000);
    let recorded = clicks_in(&mut take);
    assert!(
        (recorded[0].0 - (2 * BEAT) as f64).abs() < 0.5,
        "{recorded:?}"
    );
}

#[test]
fn unplugging_ends_a_take_with_all_that_was_recorded() {
    let mut studio = Studio::new(&[BEAT], (1.0, 1.0), RATE);
    let mut take = studio.input.start_take();
    let handle = take.handle();
    studio.engine.play();
    studio.run(1_000);
    assert_eq!(handle.status(), TakeStatus::Recording);
    let frames = handle.frames();
    studio.feed.disconnect();
    studio.run(1_000);
    assert_eq!(handle.status(), TakeStatus::Disconnected);
    assert!(!studio.input.is_connected());
    let samples = read_all(&mut take);
    assert_eq!(samples.len() as u64, frames);
    assert!(samples.iter().any(|sample| *sample > 0.1));
    assert_eq!(take.read(&mut [0.0; 10]), 0);
}

#[test]
fn closing_the_input_ends_its_takes() {
    let mut studio = Studio::new(&[], (1.0, 1.0), RATE);
    let take = studio.input.start_take();
    studio.run(100);
    drop(studio.input);
    assert_eq!(take.handle().status(), TakeStatus::Stopped);
}

/// An input by itself, with buffers of 100 frames at 10 kHz, which take 10 ms.
fn bare_input(stereo: bool) -> (AudioInput, OfflineInput) {
    Engine::offline(Plan::default(), RATE).open_offline_input(10_000.0, stereo, Duration::ZERO)
}

fn ms(millis: u64) -> u64 {
    host_time_from_nanos(millis * 1_000_000)
}

#[test]
fn lost_buffers_become_silence_of_the_same_length() {
    let (mut input, mut feed) = bare_input(false);
    let mut take = input.start_take();
    feed.feed(&[1.0; 100], ms(1_000));
    // A bit of jitter is no gap.
    feed.feed(&[2.0; 100], ms(1_012));
    feed.feed(&[3.0; 100], ms(1_052));
    feed.feed(&[4.0; 100], ms(1_062));
    let samples = read_all(&mut take);
    assert_eq!(samples.len(), 700);
    assert_eq!(samples[150], 2.0);
    assert!(samples[200..500].iter().all(|sample| *sample == 0.0));
    assert_eq!((samples[500], samples[600]), (3.0, 4.0));
    assert_eq!(take.handle().lost_frames(), 300);
    assert_eq!(take.handle().frames(), 700);
}

#[test]
fn a_reader_that_is_too_slow_loses_sound_but_not_its_place() {
    let (mut input, mut feed) = bare_input(true);
    let mut take = input.start_take();
    // 12 seconds, and the ring has room for 10.
    for n in 0..1_200 {
        feed.feed(&[n as f32; 200], ms(10 * n));
    }
    let mut samples = read_all(&mut take);
    for n in 1_200..1_210 {
        feed.feed(&[n as f32; 200], ms(10 * n));
    }
    samples.extend(read_all(&mut take));
    assert_eq!(samples.len(), 1_210 * 200);
    assert_eq!(samples[999 * 200], 999.0);
    assert!(
        samples[1_000 * 200..1_200 * 200]
            .iter()
            .all(|sample| *sample == 0.0)
    );
    assert_eq!(samples[1_205 * 200], 1_205.0);
    // And one buffer came while the silence was not finished yet.
    assert_eq!(take.handle().lost_frames(), 201 * 100);
}

#[test]
fn several_takes_overlap_and_stop_where_they_were_told_to() {
    let (mut input, mut feed) = bare_input(true);
    let mut first = input.start_take();
    feed.feed(&[0.25, -0.5].repeat(100), ms(0));
    assert_eq!(input.take_level(), [0.25, 0.5]);
    assert_eq!(input.take_level(), [0.0, 0.0]);
    let mut second = input.start_take();
    first.handle().stop();
    feed.feed(&[2.0; 200], ms(10));
    feed.feed(&[3.0; 200], ms(20));
    let read = read_all(&mut first);
    assert_eq!((read.len(), read[0], read[1]), (400, 0.25, -0.5));
    assert_eq!(read_all(&mut second).len(), 400);
    assert_eq!(first.handle().status(), TakeStatus::Stopped);
    assert_eq!(second.handle().status(), TakeStatus::Recording);
    // Too many at once.
    let takes: Vec<_> = (0..20).map(|_| input.start_take()).collect();
    assert_eq!(takes[19].handle().status(), TakeStatus::Stopped);
}

#[test]
fn a_take_that_nobody_has_any_more_makes_room_for_another() {
    let (mut input, mut feed) = bare_input(false);
    for n in 0..20 {
        drop(input.start_take());
        feed.feed(&[1.0; 100], ms(10 * n));
    }
    let mut takes: Vec<_> = (0..8).map(|_| input.start_take()).collect();
    feed.feed(&[2.0; 100], ms(200));
    // It says that there are too many, instead of recording nothing.
    let ninth = input.start_take();
    feed.feed(&[3.0; 100], ms(210));
    assert_eq!(ninth.handle().status(), TakeStatus::Stopped);
    for take in &mut takes {
        assert_eq!(take.handle().status(), TakeStatus::Recording);
        assert_eq!(read_all(take).len(), 200);
    }
}

#[test]
fn the_true_rate_is_measured() {
    let (mut input, mut feed) = bare_input(false);
    let mut take = input.start_take();
    for n in 0..1_500u64 {
        // One part in a thousand too slow.
        feed.feed(&[0.0; 100], host_time_from_nanos(n * 10_010_000));
        if n == 500 {
            assert_eq!(take.measured_rate(), None);
        }
        read_all(&mut take);
    }
    let measured = take.measured_rate().unwrap();
    assert!((measured - 10_000.0 / 1.001).abs() < 0.1, "{measured}");
    assert_eq!(take.handle().lost_frames(), 0);
}

#[test]
fn channels_are_chosen_and_checked() {
    assert_eq!(chosen_channels(0, false, 1).unwrap(), [0, 0]);
    assert_eq!(chosen_channels(6, true, 8).unwrap(), [6, 7]);
    assert!(chosen_channels(7, true, 8).is_err());
    assert!(chosen_channels(1, false, 1).is_err());
    let buffer = Buffer {
        samples: &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
        channels: 3,
        chosen: [1, 2],
    };
    assert!(buffer.samples(2).eq([2.0, 3.0, 5.0, 6.0]));
    assert!(buffer.samples(1).eq([2.0, 5.0]));
}

#[test]
fn an_offline_engine_never_opens_a_microphone() {
    let engine = Engine::offline(Plan::default(), RATE);
    assert!(engine.open_input(None, 0, false).is_err());
}

#[test]
fn the_callback_does_not_allocate() {
    let before = crate::realtime::violations_on_this_thread();
    let mut studio = Studio::new(&[BEAT], (5.0, 5.0), RATE);
    studio.engine.set_loop(Some((0, BEAT / 16)));
    let take = studio.input.start_take();
    studio.engine.play();
    studio.run(500);
    take.handle().stop();
    studio.run(500);
    assert_eq!(take.handle().status(), TakeStatus::Stopped);
    assert_eq!(crate::realtime::violations_on_this_thread(), before);
}
