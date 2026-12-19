//! Verify call mixing and allocation limits.

use std::f64::consts::TAU;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use moss_project_model::{InputChannels, TICKS_PER_QUARTER as BEAT};

use super::*;
use crate::devices::host_clock::host_time_from_nanos;
use crate::engine::realtime::{AudioThreadGuard, violations_on_this_thread};
use crate::{
    AudioInput, Engine, Meters, OfflineInput, Plan, PlanNote, PlanTrack, Segment, TestSynth,
    render_offline,
};

const RATE: f64 = SAMPLE_RATE;
/// One block of an engine without a sound card.
const BLOCK: usize = 256;

const LEFT: InputChannels = InputChannels {
    first: 0,
    stereo: false,
};
const PAIR: InputChannels = InputChannels {
    first: 0,
    stereo: true,
};

fn sine(hz: f64, frame: usize, rate: f64) -> f32 {
    (TAU * hz * frame as f64 / rate).sin() as f32
}

/// Says a tone into the call, as much of it as is wanted.
struct Talker {
    voice: VoiceOut,
    said: usize,
}

impl Talker {
    const HZ: f64 = 440.0;
    const LEVEL: f32 = 0.25;

    fn new(voice: VoiceOut) -> Self {
        Self { voice, said: 0 }
    }

    fn go_on(&mut self) {
        let samples: Vec<_> = (self.said..self.said + self.voice.wanted())
            .map(|frame| Self::LEVEL * sine(Self::HZ, frame, RATE))
            .collect();
        assert_eq!(self.voice.push(&samples), samples.len());
        self.said += samples.len();
    }
}

/// One block of the engine, the left and the right channel.
fn play(engine: &mut Engine) -> [Vec<f32>; 2] {
    let audio = engine.advance(Duration::from_secs_f64(BLOCK as f64 / RATE));
    assert_eq!(audio.len(), 2 * BLOCK);
    [0, 1].map(|side| audio.iter().skip(side).step_by(2).copied().collect())
}

fn highest(samples: &[f32]) -> f32 {
    samples
        .iter()
        .fold(0.0, |peak, sample| peak.max(sample.abs()))
}

/// The largest jump from one sample to the next.
fn steepest(samples: &[f32]) -> f32 {
    let steps = samples.windows(2).map(|pair| (pair[1] - pair[0]).abs());
    steps.fold(0.0, f32::max)
}

#[test]
fn the_others_are_heard_in_both_channels_and_on_no_meter() {
    let mut engine = Engine::offline(Plan::default(), RATE);
    let mut talker = Talker::new(engine.take_voice_output().unwrap());
    assert!(engine.take_voice_output().is_none());
    let mut heard = Vec::new();
    for _ in 0..20 {
        talker.go_on();
        let [left, right] = play(&mut engine);
        assert_eq!(left, right);
        heard.extend(left);
    }
    // After the fade it is what was said, and nothing is missing.
    for (frame, sample) in heard.iter().enumerate().skip(240) {
        assert_eq!(*sample, Talker::LEVEL * sine(Talker::HZ, frame, RATE));
    }
    assert_eq!(engine.take_meters().levels, [0.0; 2]);

    engine.set_muted(true);
    talker.go_on();
    assert_eq!(play(&mut engine), [vec![0.0; BLOCK], vec![0.0; BLOCK]]);
    // It goes on meanwhile, instead of being heard later.
    assert_eq!(talker.voice.wanted(), BLOCK);

    engine.return_voice_output(talker.voice);
    assert!(engine.take_voice_output().is_some());
}

#[test]
fn there_is_no_call_at_another_rate_than_its_own() {
    let mut engine = Engine::offline(Plan::default(), 44_100.0);
    assert!(engine.take_voice_output().is_none());
}

fn song() -> Plan {
    let notes = [0, 1, 2].map(|beat| PlanNote {
        start: beat * BEAT,
        end: (beat + 1) * BEAT,
        key: 60 + beat as u8,
        velocity: 1.0,
    });
    Plan {
        tracks: vec![PlanTrack {
            key: 1,
            is_instrument: true,
            notes: PlanNote::sorted(notes),
            ..PlanTrack::default()
        }],
        ..Plan::default()
    }
}

/// What is left of two seconds in which the song plays and somebody sings to it.
struct Session {
    bounced: Vec<f32>,
    recorded: Vec<f32>,
    segments: Vec<Segment>,
    meters: Meters,
    heard: Vec<f32>,
    sent: Vec<f32>,
}

fn record_and_bounce(in_a_call: bool) -> Session {
    let mut engine = Engine::offline(song(), RATE);
    engine.set_processor(1, 0, Some(Box::new(TestSynth::new(RATE))));
    let (mut input, mut microphone) = engine.open_offline_input(44_100.0, 2, Duration::ZERO);
    let mut talker = in_a_call.then(|| Talker::new(engine.take_voice_output().unwrap()));
    let mut voice = in_a_call.then(|| input.start_voice(LEFT).unwrap());
    let mut take = input.start_takes(&[PAIR]).unwrap().remove(0);
    engine.set_loop(Some((0, BEAT)));
    engine.play();

    let (mut heard, mut sent) = (Vec::new(), Vec::new());
    let mut sung = 0;
    for block in 0..375 {
        if let Some(talker) = &mut talker {
            talker.go_on();
        }
        heard.extend(play(&mut engine).concat());
        let end = ((block + 1) * BLOCK) as f64 / RATE * 44_100.0;
        while sung + 100 <= end as usize {
            microphone.feed(&sung_into(sung, 100), at(sung, 44_100.0));
            sung += 100;
        }
        if let Some(voice) = &mut voice {
            voice.read(&mut sent);
        }
    }
    let synth = Box::new(TestSynth::new(RATE));
    let bounced = render_offline(&song(), vec![(1, 0, synth)], 0..3 * BEAT, RATE, |_| true);
    let mut recorded = vec![0.0; 200_000];
    let count = take.read(&mut recorded);
    recorded.truncate(count);
    Session {
        bounced: bounced.samples,
        recorded,
        segments: take.segments().to_vec(),
        meters: engine.take_meters(),
        heard,
        sent,
    }
}

/// Frames of a tone in the left channel and another one in the right.
fn sung_into(first: usize, frames: usize) -> Vec<f32> {
    (first..first + frames)
        .flat_map(|frame| [300.0, 500.0].map(|hz| 0.5 * sine(hz, frame, 44_100.0)))
        .collect()
}

fn at(frame: usize, rate: f64) -> u64 {
    host_time_from_nanos((frame as f64 / rate * 1e9) as u64)
}

#[test]
fn a_call_changes_neither_the_bounce_nor_the_recording_nor_the_meters() {
    let bits = |samples: &[f32]| -> Vec<u32> { samples.iter().map(|s| s.to_bits()).collect() };
    let alone = record_and_bounce(false);
    let called = record_and_bounce(true);
    assert!(highest(&alone.bounced) > 0.1 && highest(&alone.recorded) > 0.4);
    assert!(bits(&alone.bounced) == bits(&called.bounced));
    assert!(bits(&alone.recorded) == bits(&called.recorded));
    assert_eq!(alone.segments, called.segments);
    assert!(alone.segments.len() > 2);
    assert_eq!(alone.meters.levels, called.meters.levels);
    // There really was one.
    let added: Vec<_> = (called.heard.iter().zip(&alone.heard))
        .map(|(with, without)| with - without)
        .collect();
    assert!((highest(&added) - Talker::LEVEL).abs() < 1e-3);
    assert!((highest(&called.sent) - 0.5).abs() < 0.01);
    assert!(called.sent.len() > 95_000);
}

#[test]
fn nothing_clicks_where_a_voice_begins_ends_or_skips() {
    let mut engine = Engine::offline(Plan::default(), RATE);
    let mut voice = engine.take_voice_output().unwrap();
    let mut heard = Vec::new();
    // The worst case: it begins and ends at full level.
    for (level, frames, blocks) in [
        (0.5, 1_000, 6),
        // The next one comes while the last one fades out.
        (-0.5, 500, 2),
        (0.5, 1, 1),
        // Far too much comes in the middle of it, and the rest is skipped.
        (-0.5, 700, 1),
        (0.5, 5_000, 6),
    ] {
        assert_eq!(voice.push(&vec![level; frames]), frames);
        for _ in 0..blocks {
            heard.extend(play(&mut engine)[0].iter());
        }
    }
    assert!(heard.contains(&0.5) && heard.contains(&-0.5));
    // From one full level to the other within 5 ms.
    let steepest = steepest(&heard);
    assert!(steepest < 0.005, "{steepest}");
    assert!(heard.ends_with(&[0.0; 2 * BLOCK]));
}

#[test]
fn silence_leaves_the_mix_as_it_is() {
    let (_voice, mut reader) = connect();
    // No sample that is changed here could stay beyond the limit.
    let mut output = [1.5, -2.0, -0.0, 0.25];
    reader.add_to(&mut output, 2, 1);
    let bits = output.map(f32::to_bits);
    assert_eq!(bits, [1.5, -2.0, -0.0, 0.25].map(f32::to_bits));
}

#[test]
fn every_output_gets_the_voice_within_its_limits() {
    for (channels, with_voice) in [(1, 1), (2, 2), (6, 2)] {
        let (mut voice, mut reader) = connect();
        voice.push(&[0.75; 700]);
        voice.push(&[f32::NAN, f32::INFINITY, -0.75]);
        let mut output = vec![0.5; 703 * channels];
        reader.add_to(&mut output, channels, 1);
        let frames: Vec<_> = output.chunks_exact(channels).collect();
        for sample in &frames[300][..with_voice] {
            assert_eq!(*sample, 1.0);
        }
        for (frame, expected) in [(700, 0.5), (701, 0.5), (702, -0.25)] {
            assert_eq!(frames[frame][..with_voice], vec![expected; with_voice]);
        }
        for frame in frames {
            assert!(frame[with_voice..].iter().all(|sample| *sample == 0.5));
        }
    }
}

/// Lets a device ask for sound while the writer looks every 10 ms. Returns what is
/// heard, the left channel.
fn heard_on(device_rate: f64, channels: usize, frames: usize) -> Vec<f32> {
    let (voice, mut reader) = connect();
    let mut talker = Talker::new(voice);
    let mut converter = (device_rate != RATE).then(|| Converter::new(RATE, device_rate));
    let mut output = vec![0.0; frames * channels];
    let mut heard = Vec::new();
    let mut looks = 0;
    for callback in 0..(device_rate as usize / frames).max(20) {
        let now = (callback * frames) as f64 / device_rate;
        while looks as f64 * 0.01 <= now {
            talker.go_on();
            looks += 1;
        }
        output.fill(0.0);
        let now = (now * 1e9) as u64 + 1;
        match &mut converter {
            None => reader.add_to(&mut output, channels, now),
            Some(converter) => converter.fill(&mut output, channels, |source, _| {
                source.fill(0.0);
                reader.add_to(source, 2, now);
            }),
        }
        heard.extend(output.iter().step_by(channels));
        // No later than needed.
        let waiting = CAPACITY - talker.voice.samples.slots();
        let longest = (frames as f64 * RATE / device_rate) as usize + 64;
        assert!(waiting <= longest + RESERVE, "{waiting} of {longest}");
    }
    heard
}

#[test]
fn a_voice_has_no_gaps_whatever_the_output_asks_for() {
    for (rate, channels) in [
        (48_000.0, 2),
        (44_100.0, 2),
        (96_000.0, 4),
        (16_000.0, 1),
        (24_000.0, 2),
    ] {
        for frames in [32, 480, 1_024, 4_096] {
            let heard = heard_on(rate, channels, frames);
            // The first callbacks tell how long they are.
            let heard = &heard[4 * frames.max(1_024)..];
            let (level, rest) = tone(heard, Talker::HZ, rate);
            let name = format!("{frames} at {rate}: {level}, {rest}");
            assert!((level - f64::from(Talker::LEVEL)).abs() < 1e-3, "{name}");
            assert!(rest < 1e-3, "{name}");
        }
    }
}

#[test]
fn a_smaller_buffer_makes_the_voice_come_sooner_again() {
    let (mut voice, mut reader) = connect();
    assert_eq!(voice.wanted(), RESERVE);
    let mut output = [0.0; 2 * 1_024];
    let mut now = 0;
    let mut ask = |reader: &mut VoiceReader, frames: usize| {
        now += 1;
        reader.add_to(&mut output[..2 * frames], 2, now);
    };
    ask(&mut reader, 1_024);
    assert_eq!(voice.wanted(), 1_024 + RESERVE);
    for _ in 0..1_600 {
        ask(&mut reader, 64);
    }
    assert_eq!(voice.wanted(), 64 + RESERVE);
    // There is never more than fits.
    assert_eq!(voice.push(&[0.1; CAPACITY + 1]), CAPACITY);
    assert_eq!((voice.wanted(), voice.push(&[0.1; 10])), (0, 0));
    ask(&mut reader, 64);
    assert_eq!(voice.wanted(), 64);
}

#[test]
fn both_ends_can_go_to_another_thread() {
    fn check<T: Send + 'static>() {}
    check::<VoiceOut>();
    check::<VoiceIn>();
}

// ---- the microphone ---------------------------------------------------------

/// The level of a tone in `samples`, and the level of everything else.
fn tone(samples: &[f32], hz: f64, rate: f64) -> (f64, f64) {
    // Whole periods, so that the two parts have nothing in common.
    let periods = (samples.len() as f64 * hz / rate).floor();
    let count = (periods * rate / hz).round() as usize;
    let part = |shift: f64| {
        let parts = samples[..count]
            .iter()
            .enumerate()
            .map(|(i, sample)| f64::from(*sample) * (TAU * hz * i as f64 / rate + shift).sin());
        parts.sum::<f64>() * 2.0 / count as f64
    };
    let (sin, cos) = (part(0.0), part(TAU / 4.0));
    let rest = samples[..count].iter().enumerate().map(|(i, sample)| {
        let phase = TAU * hz * i as f64 / rate;
        (f64::from(*sample) - sin * phase.sin() - cos * phase.cos()).abs()
    });
    (sin.hypot(cos), rest.fold(0.0, f64::max))
}

fn open(rate: f64, channels: u16) -> (AudioInput, OfflineInput) {
    Engine::offline(Plan::default(), RATE).open_offline_input(rate, channels, Duration::ZERO)
}

#[test]
fn every_microphone_arrives_in_mono_at_48_khz_with_its_pitch_and_level() {
    for rate in [16_000.0, 24_000.0, 44_100.0, 48_000.0, 96_000.0] {
        for (frames, channels) in [(128, LEFT), (331, PAIR), (1_024, LEFT), (2_048, PAIR)] {
            let record = |in_a_call: bool| {
                let (mut input, mut microphone) = open(rate, 2);
                let mut voice = in_a_call.then(|| input.start_voice(channels).unwrap());
                let mut take = input.start_takes(&[PAIR]).unwrap().remove(0);
                let mut sent = Vec::new();
                let buffers = rate as usize / frames;
                for n in 0..buffers {
                    let samples: Vec<_> = (n * frames..(n + 1) * frames)
                        .flat_map(|frame| [0.6, 0.2].map(|level| level * sine(440.0, frame, rate)))
                        .collect();
                    microphone.feed(&samples, at(n * frames, rate));
                    if let Some(voice) = &mut voice {
                        voice.read(&mut sent);
                    }
                }
                let mut recorded = vec![0.0; 2 * rate as usize];
                let count = take.read(&mut recorded);
                assert_eq!(count, 2 * buffers * frames);
                recorded.truncate(count);
                (recorded, sent, buffers * frames)
            };
            let (recorded, sent, count) = record(true);
            assert!(recorded == record(false).0);

            let name = format!("{frames} at {rate}");
            // Nothing is missing but what the filter still looks at.
            let missing = count as f64 * RATE / rate - sent.len() as f64;
            assert!((0.0..=50.0).contains(&missing), "{name}: {missing}");
            let expected = if channels.stereo { 0.4 } else { 0.6 };
            let (level, rest) = tone(&sent[100..], 440.0, RATE);
            assert!((level - expected).abs() < 2e-3, "{name}: {level}");
            assert!(rest < 2e-3, "{name}: {rest}");
        }
    }
}

#[test]
fn what_has_piled_up_is_skipped() {
    let (mut input, mut microphone) = open(RATE, 1);
    let mut voice = input.start_voice(LEFT).unwrap();
    let mut buffers = 0;
    // 10 ms each, with their number as the level.
    let mut feed = |count: usize| {
        for _ in 0..count {
            microphone.feed(&[buffers as f32; 480], at(buffers * 480, RATE));
            buffers += 1;
        }
    };
    let mut samples = Vec::new();
    feed(7);
    voice.read(&mut samples);
    // That is not too much yet.
    assert!(samples.len() > 6 * 480, "{}", samples.len());
    for pause in [8, 100, 6_000] {
        feed(pause);
        samples.clear();
        voice.read(&mut samples);
        assert!(samples.len() <= 480, "{}", samples.len());
        // After a minute, the ring still has to be emptied of old sound.
        feed(2);
        voice.read(&mut samples);
        samples.clear();
        feed(3);
        voice.read(&mut samples);
        assert_eq!(samples.len(), 3 * 480);
        let last = samples[samples.len() - 100];
        assert!((last - (buffers_of(&voice) - 1) as f32).abs() < 1e-2);
    }
}

/// How many buffers of 10 ms have come so far.
fn buffers_of(voice: &VoiceIn) -> u64 {
    voice.take.handle().frames() / 480
}

#[test]
fn a_long_first_buffer_is_no_backlog_also_when_it_is_read_at_once() {
    // 64 ms. They must not be seen before it is known that they came together.
    let (mut input, mut microphone) = open(16_000.0, 1);
    for n in 0..1_500 {
        let mut voice = input.start_voice(LEFT).unwrap();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let is_waiting = AtomicBool::new(false);
        let count = std::thread::scope(|scope| {
            let reader = scope.spawn(|| {
                is_waiting.store(true, Relaxed);
                while voice.take.waiting() == 0 {
                    assert!(std::time::Instant::now() < end, "voice input stalled");
                    std::thread::yield_now();
                }
                let mut samples = Vec::new();
                voice.read(&mut samples);
                samples.len()
            });
            while !is_waiting.load(Relaxed) {
                assert!(std::time::Instant::now() < end, "voice input stalled");
                std::thread::yield_now();
            }
            microphone.feed(&[0.5; 1_024], at(n * 1_024, 16_000.0));
            reader.join().unwrap()
        });
        assert!(count > 3_000, "{count} in round {n}");
    }
}

#[test]
fn a_microphone_that_is_gone_says_so() {
    let (mut input, mut microphone) = open(RATE, 1);
    let mut voice = input.start_voice(LEFT).unwrap();
    assert!(voice.is_connected());
    microphone.feed(&[0.5; 480], at(0, RATE));
    microphone.disconnect();
    assert!(!voice.is_connected());
    // What was said before still arrives, and then nothing, also no silence.
    let mut samples = Vec::new();
    voice.read(&mut samples);
    assert!(samples.len() > 400);
    let count = samples.len();
    voice.read(&mut samples);
    assert_eq!(samples.len(), count);

    // Another input takes its place.
    let (mut input, _microphone) = open(44_100.0, 2);
    let old = input.start_voice(PAIR).unwrap();
    let mut next = open(16_000.0, 1);
    let new = next.0.start_voice(LEFT).unwrap();
    assert!(old.is_connected());
    drop(input);
    assert!(!old.is_connected() && new.is_connected());
}

#[test]
fn a_call_has_a_place_of_its_own_beside_64_takes() {
    let (mut input, mut microphone) = open(RATE, 2);
    let mut feed = {
        let mut buffers = 0;
        move |level: f32| {
            microphone.feed(&[level; 2 * 100], at(buffers * 100, RATE));
            buffers += 1;
        }
    };
    let violations = violations_on_this_thread();
    let none = InputChannels {
        first: 1,
        stereo: true,
    };
    assert!(input.start_voice(none).is_none());
    let first = input.start_voice(LEFT).unwrap();
    assert_eq!(input.available_takes(), 64);
    let mut takes = input.start_takes(&[LEFT; 64]).unwrap();
    assert_eq!(input.available_takes(), 0);
    feed(0.1);
    // It moves to other channels, before the callback knows that the first has ended.
    drop(first);
    let mut second = input.start_voice(PAIR).unwrap();
    assert!(input.start_voice(PAIR).is_none());
    for _ in 0..10 {
        feed(0.2);
    }
    let mut samples = Vec::new();
    second.read(&mut samples);
    assert!(samples.len() > 900 && (samples[500] - 0.2).abs() < 1e-4);
    for take in &mut takes {
        assert_eq!(take.handle().status(), TakeStatus::Recording);
        let mut recorded = [0.0; 2_000];
        assert_eq!(take.read(&mut recorded), 1_100);
    }
    drop(takes);
    feed(0.3);
    assert_eq!(input.available_takes(), 64);
    assert!(second.is_connected());
    // Over and over, with a buffer in between.
    for _ in 0..100 {
        second = input.start_voice(LEFT).unwrap();
        feed(0.4);
    }
    samples.clear();
    second.read(&mut samples);
    assert!(!samples.is_empty());
    assert_eq!(violations_on_this_thread(), violations);
}

#[test]
fn a_call_never_allocates_in_a_callback() {
    let violations = violations_on_this_thread();
    let mut engine = Engine::offline(song(), RATE);
    let mut talker = Talker::new(engine.take_voice_output().unwrap());
    let (mut input, mut microphone) = engine.open_offline_input(8_000.0, 2, Duration::ZERO);
    let _takes = input.start_takes(&[PAIR; 64]).unwrap();
    let mut voice = input.start_voice(PAIR).unwrap();
    engine.play();
    let mut samples = Vec::new();
    let mut fed = 0;
    for block in 0..2_500 {
        match block / 100 % 4 {
            // It goes on.
            0 => talker.go_on(),
            // It comes to an end.
            1 => {}
            // It is too much.
            2 => assert!(talker.voice.push(&[0.5; CAPACITY]) > 0),
            // It is too little.
            _ => assert_eq!(talker.voice.push(&[0.5; 100]), 100),
        }
        play(&mut engine);
        // 32 ms. So the takes, which nobody reads, get full, and sometimes the voice.
        microphone.feed(&[0.1; 2 * 256], at(fed, 8_000.0));
        fed += 256;
        if block % 1_000 < 500 && block < 2_000 {
            samples.clear();
            voice.read(&mut samples);
        }
    }
    assert!(voice.take.handle().lost_frames() > 0);
    // Both ends go while the callbacks run.
    drop(talker);
    drop(voice);
    play(&mut engine);
    microphone.feed(&[0.1; 2 * 256], at(fed, 8_000.0));

    // The same on a device that has another rate.
    let (mut voice, mut reader) = connect();
    let mut converter = Converter::new(RATE, 16_000.0);
    let mut output = [0.0; 2 * 1_024];
    for callback in 0..20 {
        voice.push(&[0.5; 5_000]);
        let _guard = AudioThreadGuard::enter();
        converter.fill(&mut output, 2, |source, _| {
            reader.add_to(source, 2, callback);
        });
    }
    assert_eq!(violations_on_this_thread(), violations);
}
