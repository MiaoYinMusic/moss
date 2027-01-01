//! Verify send routing and feedback handling.

use super::*;
use crate::{MAX_EVENTS, PlanParameter, PlanSend, Tap};
use moss_project_model::{Curve, Motion, gain_of};

fn send(to: TrackKey, gain: f32, tap: Tap) -> PlanSend {
    PlanSend {
        to,
        gain,
        tap,
        curve: None,
        is_off: false,
    }
}

fn steady() -> PlanTrack {
    audio(TRACK, vec![clip(0, BEAT * 4, &vec![0.25; 160_000].into())])
}

fn bus(key: TrackKey, output: Option<TrackKey>, gain: f32) -> PlanTrack {
    PlanTrack {
        key,
        output,
        gain,
        ..PlanTrack::default()
    }
}

#[test]
fn taps_leave_after_effects_and_meet_before_effects() {
    let mut source = steady();
    source.gain = 0.5;
    source.pan = 1.0;
    source.output = Some(2);
    source.sends = [
        send(2, 0.2, Tap::PostPan),
        send(3, 0.4, Tap::PostFader),
        send(3, 0.8, Tap::PreFader),
        send(404, 1.0, Tap::PostPan),
    ]
    .into();
    let mut rig = Rig::new(plan(
        125.0,
        vec![bus(3, Some(404), 0.5), bus(2, Some(3), 0.5), source.clone()],
    ));
    rig.insert(
        1,
        effect(|l, r| {
            l.fill(0.5);
            r.fill(0.5);
        }),
    );
    rig.send(Message::Insert(
        2,
        1,
        effect(|_, r| r.iter_mut().for_each(|s| *s *= 2.0)),
    ));
    rig.send(Message::Play);
    let out = rig.run(1, 1);
    let both = (0.4 * 0.25 + 0.8 * 0.5) * 0.5;
    assert!((out[0] - both).abs() < 1e-6);
    assert!((out[1] - both - 0.25 * 1.2 * 2f32.sqrt() * 0.5).abs() < 1e-6);
    source.muted = true;
    rig.set_plan(plan(
        125.0,
        vec![source, bus(2, Some(3), 0.5), bus(3, None, 0.5)],
    ));
    assert_eq!(rig.run(1000, 256)[1998..], [0.0; 2]);
}

#[test]
fn cycle_breaks_at_the_same_key_even_after_reordering() {
    let mut a = steady();
    a.sends = [send(2, 0.5, Tap::PostPan)].into();
    let mut b = bus(2, None, 0.5);
    b.sends = [send(1, 0.8, Tap::PreFader), send(2, 0.8, Tap::PostPan)].into();
    for tracks in [vec![a.clone(), b.clone()], vec![b, a]] {
        let mut rig = Rig::new(plan(125.0, tracks));
        rig.send(Message::Play);
        assert_eq!(rig.run_left(500, 128), vec![0.3125; 500]);
    }
}

#[test]
fn every_edit_glides_including_removing_or_redirecting_an_edge() {
    let mut a = steady();
    let song = |a: &PlanTrack| {
        plan(
            125.0,
            vec![a.clone(), bus(2, None, 0.5), bus(3, None, 0.25)],
        )
    };
    let mut rig = Rig::new(song(&a));
    rig.send(Message::Play);
    let mut out = rig.run_left(900, 91);
    let mut change = |a: &PlanTrack, expected: f32| {
        rig.set_plan(song(a));
        let start = out.len() - 1;
        out.extend(rig.run_left(900, 91));
        let jump = steepest(&out[start..]);
        assert!(jump < 0.001, "step {jump}, change at {start}");
        assert!(
            (out.last().unwrap() - expected).abs() < 1e-5,
            "change at {start}: {:?}",
            out.last()
        );
    };
    a.output = Some(2);
    change(&a, 0.125);
    a.output = Some(3);
    change(&a, 0.0625);
    a.sends = [send(2, 1.0, Tap::PreFader)].into();
    change(&a, 0.1875);
    a.output_is_off = true;
    change(&a, 0.125);
    Arc::make_mut(&mut a.sends)[0].is_off = true;
    change(&a, 0.0);
    Arc::make_mut(&mut a.sends)[0].is_off = false;
    Arc::make_mut(&mut a.sends)[0].gain = 0.5;
    change(&a, 0.0625);
    Arc::make_mut(&mut a.sends)[0].curve = Curve::new(Motion::Straight, [(0, 0.0)]);
    change(&a, 0.125);
    a.muted = true;
    change(&a, 0.0);
    a.muted = false;
    change(&a, 0.125);
    a.sends = [].into();
    change(&a, 0.0);
    a.output = None;
    a.output_is_off = false;
    change(&a, 0.25);
    a.automation.volume = Curve::new(Motion::Fader, [(0, -20.0)]);
    change(&a, 0.025);
    a.automation.volume = None;
    change(&a, 0.25);
    a.automation.pan = Curve::new(Motion::Straight, [(0, 1.0)]);
    change(&a, 0.0);
}

#[test]
fn paths_and_local_clips_arrive_together_even_after_a_latency_change() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let clicks: Vec<_> = [100, 300].map(|i| clip(i * T, BEAT, &impulse(5))).into();
    let mut a = audio(1, clicks.clone());
    a.output = Some(2);
    a.sends = [send(3, 0.5, Tap::PostFader)].into();
    let mut c = audio(3, clicks);
    c.gain = 0.5;
    c.output = Some(4);
    let mut rig = Rig::new(plan(
        125.0,
        vec![a, bus(2, Some(3), 0.5), c, bus(4, None, 1.0)],
    ));
    let delay = Arc::new(AtomicUsize::new(701));
    rig.insert(1, Some(Box::new(Late::new(73))));
    rig.send(Message::Insert(
        2,
        1,
        Some(Box::new(Variable(delay.clone(), DelayLine::new()))),
    ));
    rig.send(Message::Insert(4, 1, Some(Box::new(Late::new(97)))));
    rig.send(Message::Play);
    let mut out = rig.run_left(4600, 113);
    assert_eq!(rig.renderer.latency(), 871);
    delay.store(43, Ordering::Relaxed);
    out.extend(rig.run_left(4600, 113));
    assert_eq!(rig.renderer.latency(), 213);
    assert_eq!(sounding(&out), [2400 + 871, 7200 + 213]);
    assert_eq!((out[3271], out[7413]), (0.5, 0.5));
}

#[test]
fn closed_routes_keep_their_latency_and_path_sums_are_bounded() {
    let mut a = steady();
    a.output_is_off = true;
    a.output = Some(2);
    let mut s = send(3, 1.0, Tap::PostFader);
    s.is_off = true;
    a.sends = [s].into();
    let mut rig = Rig::new(plan(125.0, vec![a, bus(2, None, 1.0), bus(3, None, 1.0)]));
    rig.insert(1, Some(Box::new(Late::new(31000))));
    rig.send(Message::Insert(3, 1, Some(Box::new(Late::new(32000)))));
    rig.run(10, 10);
    assert_eq!(rig.renderer.latency(), 63000);
    rig.send(Message::Insert(2, 1, Some(Box::new(Late::new(40000)))));
    rig.run(10, 10);
    assert_eq!(rig.renderer.latency(), MAX_LATENCY);
}

#[test]
fn volume_uses_the_song_time_of_delayed_audio_through_loops_seek_and_stop() {
    let mut a = audio(1, vec![]);
    let curve = Curve::new(Motion::Fader, [(0, -16.0), (400 * T, 0.0)]).unwrap();
    a.automation.volume = Some(curve.clone());
    a.output = Some(2);
    let mut rig = Rig::new(plan(125.0, vec![a, bus(2, None, 1.0)]));
    rig.insert(
        1,
        effect(|l, r| {
            l.fill(0.5);
            r.fill(0.5);
        }),
    );
    let delay = 301;
    rig.insert(2, Some(Box::new(Late::new(delay))));
    rig.send(Message::Loop(Some((0, 100 * T))));
    rig.send(Message::Play);
    let mut out = rig.run_left(5500, 211);
    rig.send(Message::Loop(None));
    rig.send(Message::Seek(250 * T));
    out.extend(rig.run_left(1240, 179));
    rig.send(Message::Stop(0));
    out.extend(rig.run_left(1000, 139));
    assert_eq!(&out[..delay], vec![0.0; delay]);
    for (i, x) in out[delay..].iter().enumerate() {
        let at = if i < 5500 {
            i % 2400
        } else {
            6000 + (i - 5500).min(1240)
        };
        let expected = 0.5 * gain_of(curve.at(at as f64 * T as f64 / 24.0));
        assert!((x - expected).abs() < 0.00002, "{i}: {x} vs {expected}");
    }
}

#[test]
fn a_mute_step_also_ramps_the_pre_fader_send() {
    let mut a = steady();
    a.output_is_off = true;
    a.automation.mute = Curve::new(Motion::Step, [(0, 0.0), (10 * T, 1.0), (30 * T, 0.0)]);
    a.sends = [send(2, 1.0, Tap::PreFader)].into();
    let mut rig = Rig::new(plan(125.0, vec![a, bus(2, None, 1.0)]));
    rig.send(Message::Play);
    let out = rig.run_left(1200, 125);
    assert_eq!(out[239], 0.25);
    assert_eq!(out[500], 0.0);
    assert_eq!(out[1000], 0.25);
    assert!(steepest(&out) < 0.002);
}

fn knob(slot: usize, id: u32, curve: &Curve) -> PlanParameter {
    PlanParameter {
        slot,
        parameter: id,
        curve: curve.clone(),
    }
}

fn parameter(value: f32) -> NoteKind {
    NoteKind::Parameter { id: 33, value }
}

#[test]
fn parameters_merge_with_notes_and_chase_only_changes() {
    let curve = Curve::new(Motion::Straight, [(0, 0.0), (8 * T, 1.0)]).unwrap();
    let mut a = instrument(&[(2 * T, 7 * T, 60)]);
    a.automation.parameters = [knob(0, 33, &curve), knob(1, 77, &curve)].into();
    let mut rig = Rig::new(plan(125.0, vec![a.clone()]));
    rig.insert(0, Some(rig.recorder()));
    rig.send(Message::Play);
    rig.run(512, 256);
    assert_eq!(
        rig.take_events(),
        [
            (0, 0, parameter(0.0)),
            (48, 60, NoteKind::On { velocity: 1.0 }),
            (64, 0, parameter(1.0 / 3.0)),
            (128, 0, parameter(2.0 / 3.0)),
            (168, 60, NoteKind::Off),
            (192, 0, parameter(1.0))
        ]
    );
    rig.set_plan(plan(125.0, vec![a.clone()]));
    rig.run(100, 100);
    assert!(rig.take_events().is_empty());
    rig.send(Message::Seek(4 * T));
    rig.run(48, 48);
    rig.send(Message::Stop(0));
    rig.run(500, 100);
    assert_eq!(
        rig.take_events(),
        [
            (612, 60, NoteKind::On { velocity: 1. }),
            (612, 0, parameter(0.5)),
            (660, 60, NoteKind::Off),
            (660, 0, parameter(0.75))
        ]
    );
    rig.insert(0, Some(rig.recorder()));
    rig.run(100, 100);
    assert_eq!(rig.take_events(), [(1160, 0, parameter(0.75))]);
    let curve = Curve::new(Motion::Straight, [(0, 0.2)]).unwrap();
    a.automation.parameters = [knob(0, 33, &curve)].into();
    rig.set_plan(plan(125.0, vec![a]));
    rig.run(100, 100);
    assert_eq!(rig.take_events(), [(1260, 0, parameter(0.2))]);
}

#[test]
fn a_parameter_jump_shares_the_frame_of_a_note() {
    // At 140 bpm these ticks fall at frames 32 + 1/7 and 64 + 2/7.
    let note = (32, 60, NoteKind::On { velocity: 1. });
    let off = (64, 60, NoteKind::Off);
    let run = |curve: Curve, block| {
        let mut track = instrument(&[(24, 48, 60)]);
        track.automation.parameters = [knob(0, 33, &curve)].into();
        let mut rig = Rig::new(plan(140., vec![track]));
        rig.insert(0, Some(rig.recorder()));
        rig.send(Message::Play);
        rig.run(512, block);
        rig.take_events()
    };
    for block in [1, 33, 64, 512] {
        for (motion, points) in [
            (Motion::Step, vec![(0, 0.), (24, 1.)]),
            (Motion::Straight, vec![(0, 0.), (24, 0.), (24, 1.)]),
        ] {
            let curve = Curve::new(motion, points).unwrap();
            assert_eq!(
                run(curve, block),
                [(0, 0, parameter(0.)), note, (32, 0, parameter(1.)), off],
                "{motion:?}, {block} frames"
            );
        }
        let line = Curve::new(Motion::Straight, [(0, 0.), (24, 0.25), (96, 1.)]).unwrap();
        // The point is first seen at frame 33. The line is at 7/900 of its rise per frame.
        assert_eq!(
            run(line, block),
            [
                (0, 0, parameter(0.)),
                note,
                (33, 0, parameter(77. / 300.)),
                off,
                (64, 0, parameter(112. / 225.)),
                (128, 0, parameter(224. / 225.)),
                (129, 0, parameter(1.)),
            ],
            "{block} frames"
        );
    }
}

#[test]
fn parameters_follow_the_slot_input_across_the_loop() {
    let curve = Curve::new(Motion::Step, [(0, 0.0), (8 * T, 1.0)]).unwrap();
    let mut b = bus(2, None, 1.0);
    b.automation.parameters = [knob(2, 33, &curve)].into();
    let mut rig = Rig::new(plan(125.0, vec![bus(1, Some(2), 1.0), b]));
    rig.insert(1, Some(Box::new(Late::new(113))));
    rig.send(Message::Insert(2, 1, Some(Box::new(Late::new(76)))));
    rig.send(Message::Insert(2, 2, Some(rig.recorder())));
    rig.send(Message::Loop(Some((0, 16 * T))));
    rig.send(Message::Play);
    rig.run(950, 512);
    assert_eq!(
        rig.take_events(),
        [
            (0, 0, parameter(0.0)),
            (381, 0, parameter(1.0)),
            (573, 0, parameter(0.0)),
            (765, 0, parameter(1.0))
        ]
    );
}

#[test]
fn delayed_parameter_jumps_stay_inside_the_loop() {
    let curve = Curve::new(Motion::Step, [(0, 0.), (24, 1.), (48, 0.5), (49, 0.75)]).unwrap();
    let mut b = bus(2, None, 1.);
    b.automation.parameters = [knob(1, 33, &curve)].into();
    let mut rig = Rig::new(plan(140., vec![bus(1, Some(2), 1.), b]));
    rig.insert(1, Some(Box::new(Late::new(189))));
    rig.send(Message::Insert(2, 1, Some(rig.recorder())));
    rig.send(Message::Loop(Some((0, 48))));
    rig.send(Message::Play);
    rig.run(335, 33);
    assert_eq!(
        rig.take_events(),
        [
            (0, 0, parameter(0.)),
            (221, 0, parameter(1.)),
            (253, 0, parameter(0.)),
            (285, 0, parameter(1.)),
            (317, 0, parameter(0.)),
        ]
    );
}

#[test]
fn notes_keep_their_places_and_every_knob_reaches_its_end() {
    let curve = Curve::new(Motion::Straight, [(0, 0.0), (64 * T, 1.0)]).unwrap();
    let count = 2 * MAX_EVENTS + 9;
    let mut a = instrument(&[(2 * T, 3 * T, 65)]);
    a.automation.parameters = (0..count).map(|i| knob(0, i as u32, &curve)).collect();
    let mut rig = Rig::new(plan(125.0, vec![a]));
    rig.insert(0, Some(rig.recorder()));
    rig.send(Message::Play);
    let mut last = vec![None; count];
    let mut notes = Vec::new();
    for i in 0..10 {
        rig.run(256, 256);
        let events = rig.take_events();
        assert!(events.len() <= MAX_EVENTS);
        for (at, key, kind) in events {
            match kind {
                NoteKind::Parameter { id, value } => last[id as usize] = Some(value),
                _ => notes.push((at, key, kind)),
            }
        }
        if i == 2 {
            assert!(last.iter().all(Option::is_some));
        }
    }
    assert_eq!(
        notes,
        [
            (48, 65, NoteKind::On { velocity: 1.0 }),
            (72, 65, NoteKind::Off)
        ]
    );
    assert!(last.iter().all(|v| *v == Some(1.0)));
}

#[test]
fn replacing_random_graphs_neither_allocates_nor_splits_a_click() {
    let mut seed = 42u64;
    let mut roll = |bound: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) % bound
    };
    let curve = Curve::new(Motion::Straight, [(0, 0.25), (BEAT, 1.0)]).unwrap();
    let clicks = (0..64)
        .map(|n| clip((n * 64 + 48) * T, 10 * BEAT, &impulse(2)))
        .collect();
    let mut source = audio(1, clicks);
    source.gain = 0.125;
    let mut tracks = vec![source];
    tracks.extend((2..=8).map(|key| bus(key, None, 0.8)));
    let mut rig = Rig::new(plan(125.0, tracks.clone()));
    for key in 1..=8 {
        rig.send(Message::Insert(
            key,
            1,
            Some(Box::new(Late::new(7 * key as usize))),
        ));
    }
    rig.send(Message::Play);
    let before = crate::engine::realtime::violations_on_this_thread();
    for _ in 0..64 {
        for t in &mut tracks {
            let key = t.key;
            t.output = (key < 8).then(|| key + 1 + roll(8 - key as u64) as u128);
            let mut s = send(key + 1 + roll(10 - key as u64) as u128, 0.25, Tap::PostPan);
            s.is_off = roll(3) == 1;
            if roll(2) == 0 {
                s.curve = Some(curve.clone());
            }
            t.sends = [s].into();
            t.automation.parameters = [knob(1, 33, &curve)].into();
            t.automation.pan = (roll(2) == 1).then(|| curve.clone());
        }
        tracks.rotate_left(roll(8) as usize);
        rig.send(Message::Plan(Compiled::new(
            plan(125.0, tracks.clone()),
            RATE,
        )));
        let mut out = [0.0; 3072];
        {
            let _guard = crate::AudioThreadGuard::enter();
            for chunk in out.chunks_mut(256) {
                rig.render(chunk, 2);
            }
        }
        assert!(out.iter().all(|s| s.is_finite()));
        let right: Vec<_> = out.iter().skip(1).step_by(2).copied().collect();
        assert_eq!(sounding(&right), [1152 + rig.renderer.latency()]);
        drop(rig.garbage.pop());
    }
    assert_eq!(crate::engine::realtime::violations_on_this_thread(), before);
}

#[test]
fn live_notes_and_meters_follow_the_path_through_the_main_output() {
    let mut a = instrument(&[]);
    a.output = Some(2);
    let mut engine = crate::Engine::offline(
        plan(125.0, vec![a, bus(2, Some(3), 0.5), bus(3, None, 0.25)]),
        RATE,
    );
    engine.set_live_track(Some(1));
    engine.set_processor(1, 0, Some(Box::new(TestSynth::new(RATE))));
    engine.set_processor(2, 1, Some(Box::new(Late::new(150))));
    engine.set_processor(3, 1, Some(Box::new(Late::new(220))));
    engine.advance(Duration::from_millis(100));
    assert!(engine.live_input().push(engine.host_time(), HIT, 64));
    let out = engine.advance(Duration::from_millis(200));
    let first = out.iter().position(|x| *x != 0.0).unwrap() / 2;
    assert_eq!(engine.plugin_latency(), 370);
    assert!((engine.live_latency().as_secs_f64() * RATE - first as f64).abs() < 2.0);
    let level = engine.take_track_levels(2)[0];
    assert!(level > 0.0);
    assert_eq!(engine.take_track_levels(2), [0.0; 2]);
    assert_eq!(engine.take_track_levels(3)[0], 0.25 * level);
}

#[test]
fn a_delayed_fader_uses_the_same_interpolation_across_callback_boundaries() {
    let mut source = steady();
    source.automation.volume = Curve::new(Motion::Fader, [(0, -36.0), (12 * T, 3.0)]);
    let render = |delay| {
        let mut rig = Rig::new(plan(125.0, vec![source.clone()]));
        rig.insert(1, Some(Box::new(Late::new(delay))));
        rig.send(Message::Loop(Some((0, 13 * T))));
        rig.send(Message::Play);
        rig.run_left(6000, 127)
    };
    assert_eq!(render(311)[311..], render(0)[..5689]);
}

#[test]
fn removing_a_bus_or_reversing_a_route_does_not_cut_the_last_sample() {
    let mut a = steady();
    a.output = Some(2);
    for reverse in [false, true] {
        let mut rig = Rig::new(plan(125.0, vec![a.clone(), bus(2, None, 0.5)]));
        rig.send(Message::Play);
        let mut out = rig.run_left(512, 128);
        let mut next = vec![steady()];
        if reverse {
            next.push(bus(2, Some(1), 0.5));
        }
        rig.set_plan(plan(125.0, next));
        if !reverse {
            rig.send(Message::RemoveTrack(2));
        }
        out.extend(rig.run_left(1024, 128));
        assert!(steepest(&out) < 0.002);
        assert_eq!(out.last(), Some(&0.25));
    }
}

#[test]
fn a_ready_bus_runs_while_an_unrelated_processor_waits_and_after_a_timeout() {
    use std::sync::atomic::{AtomicBool, Ordering};
    struct Waiting(Arc<AtomicBool>);
    impl AudioProcessor for Waiting {
        fn begin(
            &mut self,
            _: &Transport,
            _: &[NoteEvent],
            _: Instant,
            _: &[f32],
            _: &[f32],
        ) -> bool {
            true
        }
        fn finish(&mut self, _: Instant, l: &mut [f32], _: &mut [f32]) -> bool {
            l.fill(0.25);
            self.0.load(Ordering::Relaxed)
        }
        fn process(
            &mut self,
            _: &Transport,
            _: &[NoteEvent],
            _: Instant,
            _: &mut [f32],
            _: &mut [f32],
        ) {
            unreachable!()
        }
    }
    let mut source = steady();
    source.output = Some(2);
    let mut rig = Rig::new(plan(
        125.0,
        vec![
            source,
            bus(2, None, 1.0),
            bus(3, Some(4), 1.0),
            bus(4, None, 1.0),
        ],
    ));
    let ready = Arc::new(AtomicBool::new(false));
    let flag = ready.clone();
    rig.send(Message::Insert(
        2,
        1,
        effect(move |_, _| flag.store(true, Ordering::Relaxed)),
    ));
    rig.send(Message::Insert(3, 1, Some(Box::new(Waiting(ready)))));
    rig.send(Message::Insert(
        4,
        1,
        effect(|l, _| l.iter_mut().for_each(|x| *x += 0.125)),
    ));
    rig.send(Message::Play);
    let mut out = [0.0; 64];
    for (late, expected) in [(false, 0.625), (true, 0.375)] {
        if late {
            rig.send(Message::Insert(
                3,
                1,
                Some(Box::new(Waiting(Arc::default()))),
            ));
        }
        let deadline = Instant::now()
            + if late {
                Duration::ZERO
            } else {
                Duration::from_millis(100)
            };
        let timing = Timing {
            now: 0,
            heard_at: 0,
            deadline,
        };
        rig.renderer.render(&mut out, 2, timing, &rig.playhead);
        assert_eq!(out[0], expected);
    }
}

#[test]
fn rerouting_all_sends_faster_than_a_glide_keeps_the_strip_level_and_never_clicks() {
    let song = |group: TrackKey| {
        let mut a = steady();
        a.output_is_off = true;
        a.sends = (2..10)
            .map(|k| send(k + group * 8, 0.125, Tap::PostPan))
            .collect();
        let mut tracks = vec![a];
        tracks.extend((2..34).map(|k| bus(k, None, 1.0)));
        plan(125.0, tracks)
    };
    let mut engine = crate::Engine::offline(song(0), RATE);
    engine.play();
    let mut out = engine.advance(Duration::from_millis(10));
    for group in [1, 2, 3, 0, 1] {
        engine.set_plan(song(group));
        out.extend(engine.advance(Duration::from_millis(5)));
        assert_eq!(engine.take_track_levels(1), [0.25; 2]);
    }
    out.extend(engine.advance(Duration::from_millis(40)));
    assert!(steepest(&out) < 0.002, "{}", steepest(&out));
    assert_eq!(out.last(), Some(&0.25));
}

#[test]
fn automated_pan_and_send_gain_override_the_fixed_values_while_stopped() {
    let mut track = audio(1, vec![]);
    track.output_is_off = true;
    track.pan = 1.0;
    track.automation.pan = Curve::new(Motion::Straight, [(0, 1.0), (BEAT, -1.0)]);
    let mut s = send(2, 0.0, Tap::PostPan);
    s.curve = Curve::new(Motion::Fader, [(0, 0.0), (BEAT, -20.0)]);
    track.sends = [s].into();
    let mut rig = Rig::new(plan(125.0, vec![track, bus(2, None, 1.0)]));
    rig.insert(
        1,
        effect(|l, r| {
            l.fill(0.5);
            r.fill(0.5);
        }),
    );
    rig.send(Message::Seek(BEAT));
    let out = rig.run(400, 200);
    for pair in out.as_chunks::<2>().0 {
        assert!((pair[0] - 0.05 * 2f32.sqrt()).abs() < 1e-6);
        assert_eq!(pair[1], 0.0);
    }
}

#[test]
fn a_bus_sums_in_the_same_order_after_different_edit_histories() {
    let source = |key, value| {
        let mut track = audio(key, vec![clip(0, BEAT, &vec![value; 4].into())]);
        track.output = Some(4);
        track
    };
    let mut tracks = vec![
        source(1, 524288.),
        source(2, -524288.),
        source(3, 0.01),
        bus(4, None, 1.),
    ];
    let song = plan(125., tracks.clone());
    let expected = crate::render_offline(&song, vec![], 0..10, RATE, |_| true);
    tracks.swap(1, 2);
    let mut rig = Rig::new(plan(125., tracks));
    rig.set_plan(song);
    rig.send(Message::Play);
    assert_eq!(rig.run(1, 1), expected.samples[..2]);
}

#[test]
fn a_short_pan_move_between_two_blocks_sounds_at_every_buffer_size() {
    let mut track = audio(1, vec![]);
    track.automation.pan = Curve::new(Motion::Straight, [(14, 0.), (16, 1.), (18, 0.)]);
    let mut rig = Rig::new(plan(125., vec![track]));
    rig.send(Message::Play);
    rig.insert(
        1,
        effect(|l, r| {
            l.fill(0.25);
            r.fill(0.25);
        }),
    );
    for size in 1..=MAX_BLOCK {
        rig.send(Message::Seek(0));
        let out = rig.run_left(512, size);
        assert_eq!(out[24], 0., "block {size}");
        assert_eq!(out[27], 0.25, "block {size}");
    }
}

#[test]
fn parameter_points_inside_a_step_reach_a_delayed_bus() {
    let mut b = bus(2, None, 1.);
    let curve = Curve::new(Motion::Straight, [(14, 0.), (16, 1.), (18, 0.)]).unwrap();
    b.automation.parameters = [knob(1, 33, &curve)].into();
    let mut rig = Rig::new(plan(125., vec![bus(1, Some(2), 1.), b]));
    rig.insert(1, Some(Box::new(Late::new(37))));
    rig.send(Message::Insert(2, 1, Some(rig.recorder())));
    rig.send(Message::Play);
    rig.run(512, 512);
    let events = rig.take_events();
    assert!(events.contains(&(61, 0, parameter(1.))), "{events:?}");
    assert!(events.contains(&(64, 0, parameter(0.))), "{events:?}");
}

#[test]
fn knob_moves_across_a_cycle_do_not_depend_on_the_callback_size() {
    let curve = Curve::new(Motion::Straight, [(0, 0.), (BEAT, 1.)]).unwrap();
    let mut a = bus(1, None, 1.);
    a.automation.parameters = [knob(1, 33, &curve)].into();
    let render = |size| {
        let mut rig = Rig::new(plan(125., vec![a.clone()]));
        rig.insert(1, Some(rig.recorder()));
        rig.send(Message::Seek(10 * T));
        rig.send(Message::Loop(Some((5 * T, 25 * T))));
        rig.send(Message::Play);
        rig.run(1000, size);
        rig.take_events()
    };
    assert_eq!(render(512), render(113));
}

#[test]
fn a_fractional_loop_never_reads_the_knob_before_its_start() {
    // 101 ticks take 151.5 samples. The first sample after the turn
    // belongs to the loop even when its clock is half a sample early.
    let curve = Curve::new(Motion::Step, [(0, 0.), (16, 1.)]).unwrap();
    let mut a = bus(1, None, 1.);
    a.automation.parameters = [knob(1, 33, &curve)].into();
    let mut rig = Rig::new(plan(125., vec![a]));
    rig.insert(1, Some(rig.recorder()));
    rig.send(Message::Seek(16));
    rig.send(Message::Loop(Some((16, 117))));
    rig.send(Message::Play);
    rig.run(720, 113);
    assert_eq!(rig.take_events(), [(0, 0, parameter(1.))]);
}

#[test]
fn a_stopped_seek_lands_on_the_mute_step() {
    // This tick rounds down when converted to quarter notes and back.
    let mut a = audio(1, vec![]);
    a.automation.mute = Curve::new(Motion::Step, [(0, 0.), (123, 1.)]);
    let mut rig = Rig::new(plan(125., vec![a]));
    rig.insert(
        1,
        effect(|l, r| {
            l.fill(0.25);
            r.fill(0.25);
        }),
    );
    rig.send(Message::Seek(123));
    assert_eq!(rig.run(1, 1), [0., 0.]);
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn offline_playback_flushes_tiny_samples_like_a_bounce() {
    let song = plan(125., vec![bus(1, Some(2), 0.5), bus(2, None, 1.)]);
    let bad = || {
        effect(|l, _| {
            l[0] = f32::NAN;
            l[1] = f32::from_bits(20);
            l[2] = f32::MIN_POSITIVE;
            l[3] = 0.5;
        })
        .unwrap()
    };
    let bounce = crate::render_offline(
        &song,
        vec![(1, 1, bad()), (2, 1, Box::new(Late::new(20)))],
        0..BEAT,
        RATE,
        |_| true,
    );
    let mut engine = crate::Engine::offline(song, RATE);
    engine.set_processor(1, 1, Some(bad()));
    engine.set_processor(2, 1, Some(Box::new(Late::new(20))));
    engine.play();
    let live = engine.advance(Duration::from_millis(5));
    assert_eq!(bounce.samples[..8], [0., 0., 0., 0., 0., 0., 0.25, 0.]);
    for (played, bounced) in live[40..48].iter().zip(&bounce.samples[..8]) {
        assert_eq!(played.to_bits(), bounced.to_bits());
    }
}

#[test]
fn moving_the_fader_does_not_slow_an_automated_pre_fader_send() {
    let mut a = steady();
    a.output_is_off = true;
    let mut s = send(2, 1., Tap::PreFader);
    s.curve = Curve::new(Motion::Fader, [(0, 0.), (20 * T, -60.)]);
    a.sends = [s].into();
    let mut song = plan(125., vec![a, bus(2, None, 1.)]);
    let mut rig = Rig::new(song.clone());
    rig.send(Message::Play);
    rig.run(64, 64);
    song.tracks[0].gain = 0.;
    rig.set_plan(song);
    let out = rig.run_left(512, 128);
    assert!((out[416] - 0.00025).abs() < 1e-7, "{}", out[416]);
}

#[test]
fn remote_curves_follow_song_time_and_leave_pre_fader_sends_alone() {
    let mut a = steady();
    a.automation.volume = Curve::new(Motion::Fader, [(0, -8.), (BEAT, -2.)]);
    let render = |a: PlanTrack| {
        let mut rig = Rig::new(plan(120., vec![a, bus(2, None, 1.)]));
        rig.send(Message::Play);
        rig.run_left(26000, 113)
    };
    let dry = render(a.clone());
    let remote = crate::RemoteFader {
        deferred: Default::default(),
        gain: 1.,
        volume: Curve::new(Motion::Fader, [(0, -3.), (BEAT, -7.)]),
        muted: false,
        mute: None,
    };
    a.remotes = [remote].into();
    let mut sum = steady();
    sum.automation.volume = Curve::new(Motion::Fader, [(0, -11.), (BEAT, -9.)]);
    let expected = render(sum);
    let heard = render(a.clone());
    assert!(
        heard
            .iter()
            .zip(&expected)
            .all(|(x, y)| (x - y).abs() < 1e-6)
    );
    a.sends = [send(2, 1., Tap::PreFader)].into();
    let sent = render(a.clone());
    assert!(
        sent.iter()
            .zip(&heard)
            .all(|(x, y)| (x - y - 0.25).abs() < 1e-6)
    );
    Arc::make_mut(&mut a.remotes)[0].mute = Curve::new(Motion::Step, [(0, 0.), (BEAT / 2, 1.)]);
    assert!(render(a.clone())[13000..].iter().all(|&x| x == 0.));
    a.remotes = [].into();
    a.sends = [].into();
    assert_eq!(render(a), dry);
}

#[test]
fn remote_edits_and_reparenting_glide_through_automation() {
    let mut a = steady();
    a.automation.volume = Curve::new(Motion::Fader, [(0, 0.)]);
    let mut rig = Rig::new(plan(120., vec![a.clone()]));
    rig.send(Message::Play);
    let mut out = rig.run_left(400, 64);
    for gain in [Some(0.5), Some(0.2), None] {
        a.remotes = gain
            .into_iter()
            .map(|gain| crate::RemoteFader {
                deferred: Default::default(),
                gain,
                volume: None,
                muted: false,
                mute: None,
            })
            .collect();
        rig.send(Message::Plan(Compiled::new(
            plan(120., vec![a.clone()]),
            RATE,
        )));
        let mut samples = [0.; 1600];
        let before = crate::engine::realtime::violations_on_this_thread();
        {
            let _guard = crate::AudioThreadGuard::enter();
            for chunk in samples.chunks_mut(102) {
                rig.render(chunk, 2);
            }
        }
        assert_eq!(crate::engine::realtime::violations_on_this_thread(), before);
        out.extend(samples.into_iter().step_by(2));
        assert!((out.last().unwrap() - 0.25 * gain.unwrap_or(1.)).abs() < 1e-6);
    }
    assert!(steepest(&out) < 0.001);
}
