//! Test playback of rendered track segments.

use super::*;
use crate::{AudioThreadGuard, MAX_SLOTS, PlanPrints, PlanSend, Tap};

fn group(before: usize, clip: PlanClip) -> PlanPrints {
    PlanPrints {
        before,
        clips: [clip].into(),
    }
}

/// A half-volume effect with latency, or a live instrument in slot zero.
struct Half(Late);

impl AudioProcessor for Half {
    fn latency(&self) -> u32 {
        self.0.latency()
    }

    fn process(
        &mut self,
        transport: &Transport,
        notes: &[NoteEvent],
        deadline: Instant,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        for note in notes {
            if let NoteKind::On { .. } = note.kind {
                left[note.offset as usize] = 1.0;
                right[note.offset as usize] = 1.0;
            }
        }
        self.0.process(transport, notes, deadline, left, right);
        for sample in left.iter_mut().chain(right) {
            *sample *= 0.5;
        }
    }
}

fn half(delay: usize) -> Option<Box<dyn AudioProcessor>> {
    Some(Box::new(Half(Late::new(delay))))
}

#[test]
fn each_entry_skips_exactly_its_prefix_and_keeps_the_same_time() {
    let click = clip(0, BEAT, &impulse(1));
    for before in 1..=MAX_SLOTS {
        let mut track = audio(TRACK, vec![click.clone()]);
        track.prints.push(group(before, click.clone()));
        let mut rig = Rig::new(plan(125.0, vec![track]));
        let mut latency = 0;
        for slot in 1..MAX_SLOTS {
            rig.insert(slot, half(slot * 51));
            latency += slot * 51;
        }
        rig.send(Message::Play);
        let out = rig.run_left(latency + 600, 113);
        assert_eq!(sounding(&out), [latency], "entry {before}");
        let expected = |effects| 0.5 / (1 << effects) as f32;
        assert_eq!(
            out[latency],
            expected(MAX_SLOTS - 1) + expected(MAX_SLOTS - before)
        );
    }
}

#[test]
fn a_bus_live_key_clips_and_prints_meet_on_the_instrument_track() {
    // The live note waits one callback plus a millisecond, 144 frames.
    let click = clip(6 * T, BEAT, &impulse(1));
    let mut source = audio(2, vec![click.clone()]);
    source.output = Some(3);
    let mut bus = audio(3, vec![]);
    bus.output = Some(TRACK);
    let mut track = instrument(&[]);
    track.clips = [click.clone()].into();
    track.prints = vec![group(1, click.clone()), group(3, click)];
    let mut rig = Rig::new(plan(125.0, vec![track, bus, source]));
    rig.send(Message::Insert(2, 1, Some(Box::new(Late::new(131)))));
    rig.send(Message::Insert(3, 1, Some(Box::new(Late::new(79)))));
    rig.insert(0, half(63));
    rig.insert(1, half(153));
    rig.insert(5, half(19));
    rig.listen(&[TRACK]);
    rig.play_live(HIT, 62);
    rig.send(Message::Play);
    let out = rig.run_left(1200, 96);
    let frame = 144 + 131 + 79 + 63 + 153 + 19;
    assert_eq!(sounding(&out), [frame]);
    assert_eq!(out[frame], (4.0 * 0.5 * 0.5 + 0.5) * 0.5);
}

#[test]
fn moving_between_entries_every_block_keeps_the_signal_and_never_allocates() {
    let samples: Arc<[f32]> = vec![0.5; 40_000].into();
    let song = |before| {
        let mut c = clip(0, BEAT, &samples);
        let mut track = audio(TRACK, vec![]);
        if before == 0 {
            track.clips = [c].into();
        } else {
            // The level already includes the effects the print skips.
            c.gain = if before <= 3 { 0.5 } else { 0.25 };
            track.prints.push(group(before, c));
        }
        plan(125.0, vec![track])
    };
    let mut rig = Rig::new(song(0));
    rig.insert(1, half(71));
    rig.insert(3, half(277));
    rig.send(Message::Play);
    rig.run(800, 50);
    let before = crate::engine::realtime::violations_on_this_thread();
    for n in 0..160 {
        let place = [2, MAX_SLOTS, 0, 3, 4][n % 5];
        let next = if n < 120 { song(place) } else { song(0) };
        rig.send(Message::Plan(Compiled::new(next, RATE)));
        let mut block = [0.0; 74];
        {
            let _guard = AudioThreadGuard::enter();
            rig.render(&mut block, 2);
        }
        assert!(
            block.iter().all(|s| (*s - 0.125).abs() < 1e-6),
            "{n}: {block:?}"
        );
        while rig.garbage.pop().is_ok() {}
    }
    assert_eq!(crate::engine::realtime::violations_on_this_thread(), before);
}

#[test]
fn a_change_of_entry_crossfades_in_five_ms_after_the_full_latency() {
    let c = clip(0, BEAT, &vec![0.5; 20_000].into());
    let song = |before| {
        let mut track = audio(TRACK, vec![]);
        track.prints.push(group(before, c.clone()));
        plan(125.0, vec![track])
    };
    let mut rig = Rig::new(song(1));
    rig.insert(1, half(301));
    rig.insert(4, half(59));
    rig.send(Message::Play);
    rig.run(1000, 100);
    rig.set_plan(song(2));
    let out = rig.run_left(1000, 41);
    for (i, sample) in out.iter().enumerate() {
        let wet = (i + 1).saturating_sub(360).min(241) as f32 / 241.0;
        assert!(
            (sample - (0.125 + 0.125 * wet)).abs() < 1e-6,
            "{i}: {sample}"
        );
    }
    rig.set_plan(plan(125.0, vec![]));
    rig.send(Message::RemoveTrack(TRACK));
    let out = rig.run_left(1200, 71);
    assert!(out[0] > 0.24 && steepest(&out) < 0.005);
    assert!(out[720..].iter().all(|s| *s == 0.0));
    assert!(rig.renderer.tracks.is_empty());
}

#[test]
fn prints_follow_clips_through_seams_the_cycle_a_seek_and_a_stop() {
    let samples = (0..24_000).map(|i| (i as f32 * 0.02).sin() * 0.2).collect();
    let mut a = clip(0, 50 * T, &samples);
    a.fade_in = Fade::over(400);
    a.fade_out.is_seam = true;
    let mut b = clip(a.end, BEAT, &samples);
    b.fade_in.is_seam = true;
    b.first_frame = 600;
    let play = |printed| {
        let mut track = audio(TRACK, vec![a.clone(), b.clone()]);
        if printed {
            track.prints.push(PlanPrints {
                before: 4,
                clips: std::mem::take(&mut track.clips),
            });
        }
        let mut rig = Rig::new(plan(125.0, vec![track]));
        rig.insert(1, Some(Box::new(Late::new(333))));
        rig.send(Message::Loop(Some((10 * T, 90 * T))));
        rig.send(Message::Play);
        let mut out = rig.run(6000, 127);
        for command in [Message::Seek(40 * T), Message::Stop(0), Message::Play] {
            rig.send(command);
            out.extend(rig.run(1300, 91));
        }
        out
    };
    assert_eq!(play(true), play(false));
}

#[test]
fn invalid_places_are_ignored_and_only_the_first_at_a_place_counts() {
    let mut track = audio(TRACK, vec![]);
    for before in [MAX_SLOTS, 0, 2, usize::MAX, 2, MAX_SLOTS + 1] {
        let mut c = clip(0, BEAT, &impulse(1));
        c.gain = if track.prints.len() < 3 { 0.25 } else { 1.0 };
        track.prints.push(group(before, c));
    }
    track.sends = [PlanSend {
        to: 2,
        gain: 0.5,
        curve: None,
        tap: Tap::PreFader,
        is_off: false,
    }]
    .into();
    let song = plan(125.0, vec![track, audio(2, vec![])]);
    let mut engine = crate::Engine::offline(song.clone(), RATE);
    engine.play();
    let out = engine.advance(Duration::from_millis(50));
    assert_eq!(out[0], 0.375);
    assert_eq!(engine.take_track_levels(TRACK), [0.25; 2]);
    assert_eq!(engine.take_track_levels(2), [0.125; 2]);
    let mut muted = song;
    muted.tracks[0].muted = true;
    engine.set_plan(muted);
    engine.advance(Duration::from_millis(50));
    engine.seek(0);
    assert!(
        engine
            .advance(Duration::from_millis(50))
            .iter()
            .all(|s| *s == 0.0)
    );
}

#[test]
fn prints_follow_latency_changes_bypass_and_replacement_while_playing() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let clicks = (0..5)
        .map(|i| clip((50 + 100 * i) * T, BEAT, &impulse(1)))
        .collect();
    let mut track = audio(TRACK, clicks);
    track.prints.push(PlanPrints {
        before: 7,
        clips: track.clips.clone(),
    });
    let mut rig = Rig::new(plan(125.0, vec![track]));
    let delay = Arc::new(AtomicUsize::new(533));
    rig.insert(2, Some(Box::new(Variable(delay.clone(), DelayLine::new()))));
    rig.insert(8, half(31));
    rig.send(Message::Play);
    for (n, latency) in [533, 83, 0, 291, 0].into_iter().enumerate() {
        match n {
            1 => delay.store(latency, Ordering::Relaxed),
            2 => rig.send(Message::Bypass(TRACK, 2, true)),
            3 => {
                rig.insert(2, Some(Box::new(Late::new(latency))));
                rig.send(Message::Bypass(TRACK, 2, false));
            }
            4 => rig.insert(2, None),
            _ => {}
        }
        let out = rig.run_left(2400, 71);
        assert_eq!(rig.renderer.latency(), latency + 31);
        assert_eq!(sounding(&out), [1200 + latency + 31]);
        assert_eq!(out[1200 + latency + 31], 0.5);
    }
}

#[test]
fn the_offline_reverb_tail_is_the_same_behind_a_print() {
    // Parallel feedback combs. Reset would cut off the decay.
    struct Reverb([Vec<f32>; 3], usize);
    impl AudioProcessor for Reverb {
        fn reset(&mut self) {
            for line in &mut self.0 {
                line.fill(0.0);
            }
        }
        fn process(
            &mut self,
            _: &Transport,
            _: &[NoteEvent],
            _: Instant,
            left: &mut [f32],
            right: &mut [f32],
        ) {
            for (l, r) in left.iter_mut().zip(right) {
                let mut wet = 0.0;
                for line in &mut self.0 {
                    let i = self.1 % line.len();
                    wet += line[i];
                    line[i] = *l + line[i] * 0.75;
                }
                self.1 += 1;
                *l += wet * 0.25;
                *r = *l;
            }
        }
    }
    let render = |printed| {
        let mut track = audio(TRACK, vec![clip(0, BEAT, &impulse(1))]);
        let reverb = Reverb([149, 173, 197].map(|n| vec![0.0; n]), 0);
        let mut processors: Vec<(_, _, Box<dyn AudioProcessor>)> =
            vec![(TRACK, 4, Box::new(reverb))];
        if printed {
            track.prints.push(PlanPrints {
                before: 4,
                clips: std::mem::take(&mut track.clips),
            });
            processors.push((TRACK, 1, Box::new(Half(Late::new(777)))));
        }
        crate::render_offline(
            &plan(125.0, vec![track]),
            processors,
            0..10 * T,
            RATE,
            |_| true,
        )
    };
    let plain = render(false);
    let printed = render(true);
    assert_eq!(printed.tail_start, 240);
    assert!(printed.samples.len() > 2 * (printed.tail_start + 4000));
    assert_eq!(printed.samples[2 * 298], 0.125 * 0.75);
    assert!(printed.samples == plain.samples);
}

#[test]
fn reusing_an_entry_after_silence_never_replays_its_old_delay_line() {
    let mut track = audio(TRACK, vec![]);
    track
        .prints
        .push(group(2, clip(0, BEAT, &vec![0.5; 20000].into())));
    let song = plan(125.0, vec![track]);
    let mut rig = Rig::new(song.clone());
    rig.insert(1, half(10));
    rig.send(Message::Play);
    rig.run(1200, 60);
    rig.set_plan(plan(125.0, vec![audio(TRACK, vec![])]));
    rig.run(2000, 60);
    rig.insert(1, half(800));
    rig.set_plan(song);
    let out = rig.run_left(1200, 60);
    assert!(out[..800].iter().all(|s| *s == 0.0));
    assert_eq!(out[1100], 0.5);
}
