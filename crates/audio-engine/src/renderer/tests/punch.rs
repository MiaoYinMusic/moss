//! The left channel has regions and input. The right has input and backing.

use super::*;
use crate::devices::monitor::{self, Selection};
use crate::{AudioThreadGuard, PlanPrints};
use moss_project_model::InputChannels;

const LEFT: Ticks = 2113 * T;
const RIGHT: Ticks = 2347 * T;
const SLOW: usize = 1537;

fn frame(tick: Ticks) -> usize {
    tick as usize * 3 / 2 // 125 bpm
}

fn song(start: Ticks) -> Plan {
    let samples = [0.5, 0.].repeat(4 * FRAMES_PER_BEAT).into();
    let part = clip(start, 4 * BEAT, &samples);
    let mut lead = audio(TRACK, vec![part.clone()]);
    lead.prints.push(PlanPrints {
        before: 2,
        clips: [part].into(),
    });
    lead.punch = Some((LEFT, RIGHT));
    lead.output = Some(2);
    plan(125., vec![lead, audio(2, vec![]), audio(3, vec![])])
}

fn listen(rig: &mut Rig, stopped_only: bool) -> monitor::Writer {
    rig.renderer.limit = false;
    let (writer, reader) = monitor::connect(RATE, 1);
    rig.send(Message::Input(reader));
    rig.send(Message::Monitor(
        TRACK,
        Some(Selection {
            channels: InputChannels::default(),
            stopped_only,
            since: 0,
        }),
        Some(DelayLine::new()),
    ));
    writer
}

fn play(rig: &mut Rig, writer: &mut monitor::Writer, frames: usize, block: usize) -> Vec<f32> {
    let mut out = vec![0.; frames * 2];
    let input = vec![0.5; block];
    let before = crate::engine::realtime::violations_on_this_thread();
    for chunk in out.chunks_mut(2 * block) {
        let now = (rig.frames as f64 * 1e9 / RATE).round() as u64;
        writer.push(&input[..chunk.len() / 2], chunk.len() / 2, now, RATE);
        let _guard = AudioThreadGuard::enter();
        rig.render(chunk, 2);
    }
    assert_eq!(crate::engine::realtime::violations_on_this_thread(), before);
    out
}

#[test]
fn the_input_is_ready_and_the_two_edges_follow_the_sound() {
    let backing = |i: usize| (i % 37) as f32 / 128.;
    for block in [64, 1024] {
        for (own, other, cycle) in [
            (0, 0, None),
            (SLOW, 0, None),
            (0, 37, None),
            (0, SLOW, None),
            (0, SLOW, Some((LEFT - 100 * T, RIGHT))),
            (0, SLOW, Some((LEFT, RIGHT + 100 * T))),
            // The regions stay silent when it jumps.
            (0, SLOW, Some((LEFT, RIGHT))),
        ] {
            let mut plan = song(0);
            if cycle.is_none() {
                let samples = (0..4 * FRAMES_PER_BEAT).flat_map(|i| [0., backing(i)]);
                let mut other = audio(4, vec![clip(0, 4 * BEAT, &samples.collect())]);
                other.output = Some(2);
                plan.tracks.push(other);
            }
            let mut rig = Rig::new(plan);
            let mut writer = listen(&mut rig, true);
            rig.insert(1, Some(Box::new(Late::new(own))));
            rig.send(Message::Insert(3, 1, Some(Box::new(Late::new(other)))));
            rig.send(Message::Loop(cycle));
            // It is armed before playback starts, and heard until then.
            play(&mut rig, &mut writer, 1024, block);
            rig.send(Message::Play);
            play(&mut rig, &mut writer, 45 * 1024, block);
            assert!(!rig.renderer.track(TRACK).unwrap().carries_input);
            let out = play(&mut rig, &mut writer, 24 * 1024, block);
            let mut input = 0f32;
            let mut last = 1f32;
            let mut stays_silent = false;
            let mut at = 45 * 1024 - own - other;
            for (i, &[sum, right]) in out.as_chunks::<2>().0.iter().enumerate() {
                if let Some((start, end)) = cycle
                    && at == frame(end)
                {
                    at = frame(start);
                    stays_silent = (start, end) == (LEFT, RIGHT);
                }
                let inside = (frame(LEFT)..frame(RIGHT)).contains(&at);
                let heard = right - if cycle.is_none() { backing(at) } else { 0. };
                input = (input + if inside { 0.5 / 240. } else { -0.5 / 240. }).clamp(0., 0.5);
                assert!(
                    (heard - input).abs() < 1e-5,
                    "{block} {i}: {heard} for {input}"
                );
                assert!((sum - last).abs() < 0.014, "{block} {i}: {last} to {sum}");
                last = sum;
                let old = sum - heard;
                if (at == frame(LEFT) || at == frame(RIGHT)) && !stays_silent {
                    assert!((0.001..0.999).contains(&old), "{i}: {old}");
                }
                let jump = cycle
                    .is_some_and(|(start, _)| (frame(start)..frame(start) + 240).contains(&at));
                if stays_silent {
                    assert!(old.abs() < 1e-5, "{i}: {old}");
                } else if !jump
                    && !(frame(LEFT)..frame(LEFT) + 96).contains(&at)
                    && !(frame(RIGHT)..frame(RIGHT) + 96).contains(&at)
                {
                    let expected = if inside { 0. } else { 1. };
                    assert!((old - expected).abs() < 1e-5, "{i}: {old} for {expected}");
                }
                at += 1;
            }
        }
    }
}

#[test]
fn the_input_opens_on_time_after_a_jump_to_a_faster_bar() {
    let mut plan = song(0);
    plan.tempo = moss_project_model::TempoMap::new(
        Bpm::new(240.).unwrap(),
        [(4 * BEAT, Bpm::new(60.).unwrap(), None)],
    );
    plan.tracks[0].punch = Some((48 * T, BEAT));
    let mut rig = Rig::new(plan);
    let mut writer = listen(&mut rig, true);
    rig.send(Message::Loop(Some((0, 8 * BEAT))));
    rig.send(Message::Seek(8 * BEAT - 330 * T));
    rig.send(Message::Play);
    // 16,500 frames to the jump, then 600 to the punch, both in the last callback.
    let out = play(&mut rig, &mut writer, 17 * 1024, 1024);
    assert_eq!(out[2 * 17_099 + 1], 0.);
    assert!(out[2 * 17_100 + 1] > 0.);
    assert_eq!(out.last(), Some(&0.5));
}

#[test]
fn the_input_stays_live_after_a_jump_to_a_slower_bar() {
    let end = 8 * BEAT;
    let mut plan = song(0);
    plan.tempo = moss_project_model::TempoMap::new(
        Bpm::new(60.).unwrap(),
        [(4 * BEAT, Bpm::new(240.).unwrap(), None)],
    );
    plan.tracks[0].punch = Some((end - BEAT, end - 48 * T));
    let mut rig = Rig::new(plan);
    let mut writer = listen(&mut rig, true);
    rig.send(Message::Loop(Some((0, end))));
    rig.send(Message::Seek(end - 1320 * T));
    rig.send(Message::Play);
    // The last callback starts 908 frames after the jump, 1,508 after punch-out.
    play(&mut rig, &mut writer, 18 * 1024, 1024);
    assert!(rig.renderer.track(TRACK).unwrap().carries_input);
}

#[test]
fn starting_in_the_punch_neither_replays_the_regions_nor_interrupts_the_input() {
    for (start, delay) in [(LEFT, 0), (LEFT + T, SLOW), (RIGHT, 0)] {
        for auto in [None, Some(true), Some(false)] {
            let mut rig = Rig::new(song(start));
            rig.send(Message::Insert(3, 1, Some(Box::new(Late::new(delay)))));
            let mut writer = auto.map(|auto| listen(&mut rig, auto));
            if let Some(writer) = &mut writer {
                play(&mut rig, writer, 2048, 64);
            }
            rig.send(Message::Record(start, 0));
            let out = match &mut writer {
                Some(writer) => play(&mut rig, writer, 3072, 64),
                None => rig.run(3072, 64),
            };
            for &[sum, input] in out.as_chunks::<2>().0 {
                if start == RIGHT && auto != Some(false) {
                    assert!((sum - input - 1.).abs() < 1e-5);
                } else {
                    assert_eq!(sum, if auto.is_some() { 0.5 } else { 0. });
                }
            }
        }
    }
}

#[test]
fn a_punch_shorter_than_its_fades_dips_without_a_step() {
    let start = LEFT - 100 * T;
    for length in [T, 3 * T] {
        let mut plan = song(0);
        plan.tracks[0].punch = Some((LEFT, LEFT + length));
        let mut rig = Rig::new(plan);
        let mut writer = listen(&mut rig, true);
        play(&mut rig, &mut writer, 1024, 64);
        rig.send(Message::Seek(start));
        rig.send(Message::Play);
        let out = play(&mut rig, &mut writer, 4096, 64);
        let (old, input): (Vec<_>, Vec<_>) = (out.as_chunks::<2>().0.iter())
            .map(|[sum, input]| (sum - input, *input))
            .unzip();
        let end = frame(LEFT + length) - frame(start);
        assert!(steepest(&old[1024..]) < 0.011);
        assert!(steepest(&input[1024..]) < 0.0025);
        let lowest = old[1024..].iter().copied().fold(1., f32::min);
        let expected = 1. - frame(length) as f32 / 96.;
        assert!((lowest - expected).abs() < 0.02, "{lowest} for {expected}");
        assert!(old[end + 96..].iter().all(|s| (s - 1.).abs() < 1e-5));
        assert!(input[end + 240..].iter().all(|&s| s == 0.));
    }
}

#[test]
fn a_punch_without_an_input_is_silent_and_manual_monitoring_stays_on() {
    for manual in [false, true] {
        let mut rig = Rig::new(song(0));
        let mut writer = manual.then(|| listen(&mut rig, false));
        rig.send(Message::Seek(LEFT - 100 * T));
        rig.send(Message::Play);
        let out = match &mut writer {
            Some(writer) => play(&mut rig, writer, 10_240, 64),
            None => rig.run(10_240, 64),
        };
        for (i, &[sum, input]) in out.as_chunks::<2>().0.iter().enumerate().skip(1024) {
            let at = frame(LEFT - 100 * T) + i;
            if manual {
                assert_eq!([sum, input], [0.5; 2]);
            } else if (frame(LEFT) + 96..frame(RIGHT)).contains(&at) {
                assert_eq!(sum, 0.);
            } else if at < frame(LEFT) || at >= frame(RIGHT) + 96 {
                assert_eq!(sum, 1.);
            }
        }
    }
}

#[test]
fn changing_only_the_punch_crossfades_both_entries() {
    for monitor in [false, true] {
        let mut plan = song(0);
        plan.tracks[0].punch = None;
        let mut rig = Rig::new(plan.clone());
        let mut writer = monitor.then(|| listen(&mut rig, true));
        let slow = if monitor { 3 } else { TRACK };
        rig.send(Message::Insert(slow, 1, Some(Box::new(Late::new(301)))));
        if let Some(writer) = &mut writer {
            play(&mut rig, writer, 1024, 64);
        }
        rig.send(Message::Seek(LEFT));
        rig.send(Message::Play);
        rig.run(1024, 64);
        let mut last = 1f32;
        for (punch, target) in [
            (Some((LEFT, RIGHT)), 0.),
            (Some((RIGHT, RIGHT + BEAT)), 1.),
            (Some((LEFT, RIGHT)), 0.),
            (None, 1.),
        ] {
            plan.tracks[0].punch = punch;
            rig.set_plan(plan.clone());
            let out = match &mut writer {
                Some(writer) => play(&mut rig, writer, 768, 64),
                None => rig.run(768, 64),
            };
            let old: Vec<_> = out.as_chunks::<2>().0.iter().map(|[l, r]| l - r).collect();
            assert!(old[..301].iter().all(|s| (s - last).abs() < 1e-5));
            assert!(steepest(&old) < 0.005);
            assert!(old[542..].iter().all(|&s| s == target));
            last = target;
        }
    }
}
