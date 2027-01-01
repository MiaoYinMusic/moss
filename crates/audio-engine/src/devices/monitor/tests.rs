//! Test monitoring across independent clocks.

use std::time::{Duration, Instant};

use super::*;
use crate::{
    AudioProcessor, Engine, NoteEvent, Plan, PlanSend, PlanTrack, Tap, Transport,
    host_time_from_nanos,
};

const RATE: f64 = 48_000.;
const BLOCK: Duration = Duration::from_millis(5);

#[test]
fn ten_minutes_of_independent_clocks() {
    for drift in [0.0003, -0.0003] {
        run_clocks(drift);
    }
}

fn run_clocks(drift: f64) {
    let rate = 44100.;
    let clock = rate * (1. + drift);
    let (mut writer, mut reader) = connect(rate, 1);
    let (mut written, mut played, mut count) = (0usize, 0usize, 0usize);
    let mut last = None::<f32>;
    let mut loud = 0f32;
    let mut samples = [0.; 160];
    let frequency = 440.;
    let turn = std::f64::consts::TAU * frequency;
    let mut first = 0;
    while played < 600 * RATE as usize {
        // Independent patterns of callback sizes and scheduling jitter.
        let now = (played as f64 + (count * 13 % 17) as f64) / RATE;
        let frames = [128, 120, 144, 119][count % 4];
        loop {
            let n = 117 + written % 29;
            if (written + n + written % 19) as f64 / clock > now {
                break;
            }
            for (i, sample) in samples[..n].iter_mut().enumerate() {
                *sample = ((written + i) as f64 * turn / clock).sin() as f32;
            }
            writer.push(
                &samples[..n],
                n,
                (written as f64 * 1e9 / clock) as u64,
                rate,
            );
            written += n;
        }
        reader.begin(frames, RATE, (now * 1e9) as u64, true);
        reader.render(frames, RATE);
        if reader.valid {
            if first == 0 {
                first = played;
            }
            for &sample in &reader.block[..frames] {
                if let Some(prev) = last {
                    assert!(
                        (sample - prev).abs() <= (turn / rate) as f32,
                        "jump at {played}"
                    );
                }
                loud = loud.max(sample.abs());
                last = Some(sample);
            }
            let delay = now - reader.first as f64 / clock;
            assert!((0.0..0.014).contains(&delay), "{delay} at {played}");
            if count.is_multiple_of(10) {
                assert!(loud > 0.99);
                loud = 0.;
            }
        } else {
            assert!(last.is_none() && played < 1000, "dropout at {played}");
        }
        played += frames;
        count += 1;
    }
    assert!(first > 0 && first < 1000);
}

struct Effect(f32, u32);
impl AudioProcessor for Effect {
    fn process(
        &mut self,
        _: &Transport,
        _: &[NoteEvent],
        _: Instant,
        l: &mut [f32],
        r: &mut [f32],
    ) {
        for sample in l.iter_mut().chain(r) {
            *sample *= self.0;
        }
    }
    fn latency(&self) -> u32 {
        self.1
    }
}

fn studio() -> (Engine, crate::AudioInput, crate::OfflineInput) {
    let track = PlanTrack {
        key: 1,
        gain: 0.5,
        pan: -1.,
        sends: vec![PlanSend {
            to: 2,
            gain: 0.25,
            curve: None,
            tap: Tap::PreFader,
            is_off: false,
        }]
        .into(),
        output: Some(3),
        ..Default::default()
    };
    let bus = PlanTrack {
        key: 2,
        output: Some(3),
        ..Default::default()
    };
    let out = PlanTrack {
        key: 3,
        ..Default::default()
    };
    let other = PlanTrack {
        key: 4,
        output: Some(3),
        ..Default::default()
    };
    let mut engine = Engine::offline(
        Plan {
            tracks: vec![track, bus, out, other],
            ..Default::default()
        },
        RATE,
    );
    let (mut input, feed) = engine.open_offline_input(RATE, 2, Duration::ZERO);
    engine.listen_to(&mut input);
    engine.set_processor(1, 1, Some(Box::new(Effect(2., 0))));
    engine.set_processor(4, 1, Some(Box::new(Effect(1., 4096))));
    (engine, input, feed)
}

fn send(engine: &mut Engine, feed: &mut crate::OfflineInput, value: f32) -> Vec<f32> {
    feed.feed(&[value; 512], engine.host_time());
    engine.advance(BLOCK)
}

struct DetectorProbe(rtrb::Producer<[f32; 2]>);

impl AudioProcessor for DetectorProbe {
    fn side_chain(&mut self, l: &[f32], r: &[f32]) {
        for (&left, &right) in l.iter().zip(r) {
            self.0.push([left, right]).unwrap();
        }
    }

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

#[test]
fn delayed_detectors_hear_the_full_monitored_signal() {
    for (delay, insert) in [(97, false), (700, false), (700, true)] {
        let source = PlanTrack {
            key: 1,
            output_is_off: true,
            gain: 0.5,
            pan: 1.,
            clips: if insert {
                // The delayed probe must still hear the region from before monitoring began.
                vec![crate::PlanClip {
                    reversed: false,
                    start: 0,
                    end: moss_project_model::TICKS_PER_QUARTER,
                    samples: vec![0.125; 48000].into(),
                    first_frame: 0,
                    gain: 1.,
                    fade_in: Default::default(),
                    fade_out: Default::default(),
                }]
                .into()
            } else {
                [].into()
            },
            ..Default::default()
        };
        let detector = |key, slot| {
            let mut track = PlanTrack {
                key,
                ..Default::default()
            };
            track.side_chains[slot] = Some(1);
            track
        };
        let mut engine = Engine::offline(
            Plan {
                tracks: vec![source, detector(2, 1), detector(3, 2)],
                ..Default::default()
            },
            RATE,
        );
        let (mut input, mut feed) = engine.open_offline_input(RATE, 2, Duration::ZERO);
        engine.listen_to(&mut input);
        let probes = [(2, 1), (3, 2)].map(|(key, slot)| {
            let (write, read) = rtrb::RingBuffer::new(8192);
            engine.set_processor(key, slot, Some(Box::new(DetectorProbe(write))));
            read
        });
        engine.set_processor(3, 1, Some(Box::new(Effect(1., delay as u32))));
        if insert {
            engine.set_processor(1, 1, Some(Box::new(Effect(0.5, 0))));
            engine.play();
        }
        let channels = InputChannels {
            first: 0,
            stereo: true,
        };
        let before = crate::engine::realtime::violations_on_this_thread();
        let tone: Vec<_> = (0..256)
            .flat_map(|i| {
                let sample = 0.25 * (i as f32 * std::f32::consts::TAU / 32.).sin();
                [sample, -0.5 * sample]
            })
            .collect();
        for block in 0..18 {
            if block == 4 {
                engine.monitor(1, Some((&input, channels)), false);
            }
            let packet = if block == 12 { &tone[..] } else { &[0.; 512] };
            feed.feed(packet, engine.host_time());
            assert!(engine.advance(BLOCK).iter().all(|&sample| sample == 0.));
        }
        assert_eq!(engine.plugin_latency(), delay as u32);
        let [early, late] =
            probes.map(|mut probe| std::iter::from_fn(|| probe.pop().ok()).collect::<Vec<_>>());
        assert_eq!(early.len(), 18 * 256);
        assert_eq!(late.len(), early.len());
        if insert {
            assert!(
                early[3 * 256..4 * 256]
                    .iter()
                    .all(|&frame| frame == [0.0625; 2])
            );
        }
        let peak = if insert { 0.125 } else { 0.25 };
        assert!(
            early
                .iter()
                .any(|&[l, r]| (l - peak).abs() < 1e-5 && (r + peak / 2.).abs() < 1e-5)
        );
        assert!(late[..delay].iter().all(|&frame| frame == [0.; 2]));
        for (i, (&late, &early)) in late[delay..].iter().zip(&early).enumerate() {
            assert_eq!(
                late, early,
                "frame {i} with delay {delay} and insert {insert}"
            );
        }
        assert_eq!(before, crate::engine::realtime::violations_on_this_thread());
    }
}

#[test]
fn ending_monitoring_plays_the_fade_only_once() {
    const DELAY: usize = 700;
    for move_input in [false, true] {
        let source = PlanTrack {
            key: 1,
            ..Default::default()
        };
        let mut detector = PlanTrack {
            key: 2,
            ..Default::default()
        };
        detector.side_chains[1] = Some(1);
        detector.side_chains[3] = Some(1);
        let other = PlanTrack {
            key: 3,
            output_is_off: true,
            ..Default::default()
        };
        let mut engine = Engine::offline(
            Plan {
                tracks: vec![source, detector, other],
                ..Default::default()
            },
            RATE,
        );
        let (mut input, mut feed) = engine.open_offline_input(RATE, 2, Duration::ZERO);
        engine.listen_to(&mut input);
        let (write, mut read) = rtrb::RingBuffer::new(8192);
        engine.set_processor(2, 1, Some(Box::new(Effect(1., 0))));
        engine.set_processor(2, 2, Some(Box::new(Effect(1., DELAY as u32))));
        engine.set_processor(2, 3, Some(Box::new(DetectorProbe(write))));
        let before = crate::engine::realtime::violations_on_this_thread();
        let selection = Some((&input, InputChannels::default()));
        engine.monitor(1, selection, false);
        for _ in 0..8 {
            send(&mut engine, &mut feed, 0.25);
        }
        assert_eq!(engine.plugin_latency(), DELAY as u32);
        assert_eq!(send(&mut engine, &mut feed, 0.25)[0], 0.25);
        while read.pop().is_ok() {}
        engine.monitor(1, None, false);
        if move_input {
            engine.monitor(3, selection, false);
        }
        let fade = send(&mut engine, &mut feed, 0.25);
        assert!(fade[0] > 0.24);
        assert_eq!(fade.last(), Some(&0.));
        for _ in 0..4 {
            assert!(
                send(&mut engine, &mut feed, 0.25)
                    .iter()
                    .all(|&sample| sample == 0.)
            );
        }
        let heard: Vec<_> = std::iter::from_fn(|| read.pop().ok()).collect();
        let (fade, _) = fade.as_chunks::<2>();
        assert_eq!(heard.len(), 5 * fade.len());
        let (delayed_fade, after) = heard[DELAY..].split_at(fade.len());
        assert_eq!(delayed_fade, fade);
        assert!(after.iter().all(|&frame| frame == [0.; 2]));
        assert_eq!(before, crate::engine::realtime::violations_on_this_thread());
    }
}

#[test]
fn stopped_input_goes_through_inserts_pan_and_send_without_the_songs_wait() {
    let (mut engine, input, mut feed) = studio();
    let before = crate::engine::realtime::violations_on_this_thread();
    engine.monitor(1, Some((&input, InputChannels::default())), false);
    for _ in 0..4 {
        send(&mut engine, &mut feed, 0.25);
    }
    let audio = send(&mut engine, &mut feed, 0.25);
    assert_eq!(engine.plugin_latency(), 4096);
    assert!(
        (audio[0] - (0.25 * 2f32.sqrt() + 0.125)).abs() < 1e-5,
        "{}",
        audio[0]
    );
    assert_eq!(audio[1], 0.125);
    feed.disconnect();
    engine.advance(BLOCK);
    // No second copy of the fade from the compensation line.
    for _ in 0..20 {
        assert!(engine.advance(BLOCK).iter().all(|&s| s == 0.));
    }
    assert!(engine.advance(BLOCK).iter().all(|&s| s == 0.));
    assert_eq!(before, crate::engine::realtime::violations_on_this_thread());
}

#[test]
fn the_guard_hears_monitors_but_never_the_song() {
    let (mut engine, input, mut feed) = studio();
    // A processor on an unrelated strip plays full scale.
    struct Loud;
    impl AudioProcessor for Loud {
        fn process(
            &mut self,
            _: &Transport,
            _: &[NoteEvent],
            _: Instant,
            l: &mut [f32],
            _: &mut [f32],
        ) {
            l.fill(1.);
        }
    }
    engine.set_processor(4, 1, Some(Box::new(Loud)));
    engine.monitor(1, Some((&input, InputChannels::default())), false);
    for _ in 0..220 {
        send(&mut engine, &mut feed, 0.1);
    }
    assert!(!input.monitoring_tripped());
    for _ in 0..175 {
        send(&mut engine, &mut feed, 0.8);
    }
    assert!(!input.monitoring_tripped());
    for _ in 0..25 {
        send(&mut engine, &mut feed, 0.8);
    }
    assert!(input.monitoring_tripped());
    assert!(
        send(&mut engine, &mut feed, 0.8)
            .as_chunks::<2>()
            .0
            .iter()
            .all(|s| *s == [1., 0.])
    );
}

#[test]
fn monitoring_changes_neither_the_take_nor_its_place() {
    let record = |on| {
        let (mut engine, mut input, mut feed) = studio();
        let mut take = input
            .start_takes(&[InputChannels::default()])
            .unwrap()
            .pop()
            .unwrap();
        if on {
            engine.monitor(1, Some((&input, InputChannels::default())), false);
        }
        engine.set_loop(Some((0, 480)));
        engine.play();
        let mut heard = 0f32;
        for i in 0..120 {
            let at = host_time_from_nanos((i * 256 * 1_000_000_000) / 48_000);
            feed.feed(&[i as f32 / 600.; 512], at);
            for s in engine.advance(BLOCK) {
                heard = heard.max(s.abs());
            }
        }
        assert_eq!(heard > 0.1, on);
        let mut data = vec![0.; 256 * 120];
        let n = take.read(&mut data);
        assert_eq!(n, data.len());
        let places = take.segments().to_vec();
        assert!(places.len() > 2);
        (
            data.into_iter().map(f32::to_bits).collect::<Vec<_>>(),
            places,
        )
    };
    assert_eq!(record(false), record(true));
}

#[test]
fn input_replaces_both_regions_and_prints_until_playback_resumes() {
    let clip = crate::PlanClip {
        reversed: false,
        start: 0,
        end: moss_project_model::TICKS_PER_QUARTER,
        samples: vec![0.125; 48000].into(),
        first_frame: 0,
        gain: 1.,
        fade_in: Default::default(),
        fade_out: Default::default(),
    };
    let track = PlanTrack {
        key: 1,
        clips: vec![clip.clone()].into(),
        prints: vec![crate::PlanPrints {
            before: crate::MAX_SLOTS,
            clips: vec![clip].into(),
        }],
        ..Default::default()
    };
    let mut engine = Engine::offline(
        Plan {
            tracks: vec![track],
            ..Default::default()
        },
        RATE,
    );
    let (mut input, mut feed) = engine.open_offline_input(RATE, 2, Duration::ZERO);
    engine.listen_to(&mut input);
    engine.play();
    let mut check = |engine: &mut Engine, expected: f32| {
        for _ in 0..6 {
            send(engine, &mut feed, 0.5);
        }
        let audio = send(engine, &mut feed, 0.5);
        assert!(
            audio.iter().all(|s| (s - expected).abs() < 1e-5),
            "{}",
            audio[0]
        );
    };
    let source = Some((&input, InputChannels::default()));
    engine.monitor(1, source, true);
    check(&mut engine, 0.25);
    engine.monitor(1, source, false);
    check(&mut engine, 0.5);
    engine.monitor(1, source, true);
    check(&mut engine, 0.25);
}

#[test]
fn a_channel_change_and_a_stall_fade_without_replaying_the_queue() {
    let mut engine = Engine::offline(
        Plan {
            tracks: vec![PlanTrack {
                key: 1,
                ..Default::default()
            }],
            ..Default::default()
        },
        RATE,
    );
    let (mut input, mut feed) = engine.open_offline_input(RATE, 2, Duration::ZERO);
    engine.listen_to(&mut input);
    let mut last = 0f32;
    let mut run = |engine: &mut Engine, packets: usize, blocks: usize| {
        for _ in 0..blocks {
            for _ in 0..packets {
                feed.feed(&[0.25, -0.5].repeat(256), engine.host_time());
            }
            for &s in engine.advance(BLOCK).iter().step_by(2) {
                assert!((s - last).abs() < 0.01, "jump from {last} to {s}");
                last = s;
            }
        }
        last
    };
    let channel = |first| {
        Some((
            &input,
            InputChannels {
                first,
                stereo: false,
            },
        ))
    };
    engine.monitor(1, channel(0), false);
    assert_eq!(run(&mut engine, 1, 8), 0.25);
    engine.monitor(1, channel(1), false);
    assert_eq!(run(&mut engine, 1, 8), -0.5);
    assert_eq!(run(&mut engine, 0, 6), 0.);
    assert_eq!(run(&mut engine, 1, 8), -0.5);
    assert_eq!(run(&mut engine, 80, 1), 0.);
    assert_eq!(run(&mut engine, 1, 8), -0.5);
    engine.monitor(1, None, false);
    assert_eq!(run(&mut engine, 1, 4), 0.);
}

/// Lead (1) and Backing (5) go through a bus (2), Drums (4) are slow, and with
/// `send` Lead also goes to an effect (6) that is slow itself.
fn band(send: bool, has_lead: bool) -> (Engine, crate::AudioInput, crate::OfflineInput) {
    let clip = |start: i64, hz: f32| crate::PlanClip {
        reversed: false,
        start,
        end: 40 * moss_project_model::TICKS_PER_QUARTER,
        // It begins at full level, like a drum.
        samples: (0..48_000 * 20)
            .flat_map(|i| [0.25 * (i as f32 * hz / RATE as f32 * std::f32::consts::TAU).cos(); 2])
            .collect::<Vec<_>>()
            .into(),
        first_frame: 0,
        gain: 1.,
        fade_in: Default::default(),
        fade_out: Default::default(),
    };
    let track = |key, to, clips: Vec<crate::PlanClip>| PlanTrack {
        key,
        output: to,
        clips: clips.into(),
        ..Default::default()
    };
    let lead = PlanTrack {
        sends: if send {
            vec![PlanSend {
                to: 6,
                gain: 1.,
                curve: None,
                tap: Tap::PreFader,
                is_off: false,
            }]
            .into()
        } else {
            Default::default()
        },
        ..track(1, Some(2), Vec::from_iter(has_lead.then(|| clip(0, 110.))))
    };
    let tracks = vec![
        lead,
        track(2, Some(3), vec![]),
        track(3, None, vec![]),
        track(4, Some(3), vec![]),
        track(5, Some(2), vec![clip(0, 70.)]),
        track(6, Some(3), vec![]),
    ];
    let mut engine = Engine::offline(
        Plan {
            tracks,
            ..Default::default()
        },
        RATE,
    );
    let (mut input, feed) = engine.open_offline_input(RATE, 2, Duration::ZERO);
    engine.listen_to(&mut input);
    engine.set_processor(4, 1, Some(Box::new(Effect(1., SLOW as u32))));
    if send {
        engine.set_processor(6, 1, Some(Box::new(Effect(0., 1000))));
    }
    (engine, input, feed)
}

const SLOW: usize = 4096;

fn left(audio: &[f32]) -> impl Iterator<Item = f32> {
    audio.iter().step_by(2).copied()
}

/// What the band plays if nobody ever touches an input.
fn undisturbed(blocks: usize, has_lead: bool) -> Vec<f32> {
    let (mut engine, _input, mut feed) = band(false, has_lead);
    engine.play();
    (0..blocks)
        .flat_map(|_| left(&send(&mut engine, &mut feed, 0.)).collect::<Vec<_>>())
        .collect()
}

#[test]
fn the_others_on_a_bus_play_on_while_an_input_comes_and_goes() {
    const N: usize = 120;
    let expected = undisturbed(N, true);
    let backing = undisturbed(N, false);
    for send_to_effect in [false, true] {
        let (mut engine, input, mut feed) = band(send_to_effect, true);
        engine.play();
        let source = Some((&input, InputChannels::default()));
        let mut heard = Vec::new();
        for i in 0..N {
            match i {
                30 => engine.monitor(1, source, false),
                60 => engine.monitor(1, source, true),
                80 => engine.monitor(1, source, false),
                90 => engine.monitor(1, None, false),
                _ => {}
            }
            heard.extend(left(&send(&mut engine, &mut feed, 0.)));
        }
        // With a slow effect on the way, the lead itself may leave a gap when it
        // comes back, but nobody else.
        let gap = if send_to_effect { 1000 } else { 0 };
        for (i, sample) in heard.iter().enumerate() {
            let block = i / 256;
            let is_settled = ![30, 31, 60, 61, 80, 81, 90, 91].contains(&block)
                && !(60..60 + gap / 256 + 2).contains(&block)
                && !(90..90 + gap / 256 + 2).contains(&block);
            let muted = (30..60).contains(&block) || (80..90).contains(&block);
            let aim = if muted { backing[i] } else { expected[i] };
            if is_settled {
                assert!((sample - aim).abs() < 1e-4, "{i}: {sample} for {aim}");
            }
            if send_to_effect {
                // Only the lead may be elsewhere, and without a click.
                assert!((sample - backing[i]).abs() < 0.2501, "{i}: {sample}");
                let step = sample - heard[i.saturating_sub(1)];
                assert!(step.abs() < 0.02 || i == SLOW, "{i}: a step of {step}");
            } else {
                let (low, high) = (backing[i].min(expected[i]), backing[i].max(expected[i]));
                assert!(
                    (low - 1e-3..high + 1e-3).contains(sample),
                    "{i} in block {block}: {sample} for {low} to {high}"
                );
            }
        }
    }
}

#[test]
fn a_region_begins_complete_when_the_input_steps_aside() {
    let expected = undisturbed(40, true);
    for (latency, inserts) in [(SLOW, false), (0, false), (SLOW, true)] {
        let (mut engine, input, mut feed) = band(false, true);
        engine.set_processor(4, 1, Some(Box::new(Effect(1., latency as u32))));
        if inserts {
            engine.set_processor(1, 1, Some(Box::new(Effect(1., 0))));
        }
        engine.monitor(1, Some((&input, InputChannels::default())), true);
        for _ in 0..40 {
            send(&mut engine, &mut feed, 0.5);
        }
        engine.play();
        let heard: Vec<_> = (0..40)
            .flat_map(|_| left(&send(&mut engine, &mut feed, 0.5)).collect::<Vec<_>>())
            .collect();
        let fade = (0.005 * RATE) as usize;
        for (i, sample) in heard.iter().enumerate().take(expected.len() - SLOW) {
            let aim = expected[i + SLOW - latency];
            if i >= fade + 2 {
                assert!(
                    (sample - aim).abs() < 1e-5,
                    "{latency} {i}: {sample} for {aim}"
                );
            } else {
                let tail = 0.5 * (1. - i as f32 / fade as f32);
                let off = sample - aim - tail;
                assert!(
                    off.abs() < 0.01,
                    "{latency} {i}: {sample} for {aim} and {tail}"
                );
            }
        }
    }
}
